//! Opening password-protected files from the command line.
//!
//! `7zip-*.zip` and all 7z files were written by 7-Zip and the RAR files by RAR
//! and WinRAR. The others come from `tests/corpus/generate_encrypted.py`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[cfg(feature = "archive")]
const PASSWORD: &str = "pässwörd 密码";

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus")
        .join(name)
}

/// A new directory holding a copy of one sample.
#[cfg(feature = "archive")]
fn sample(name: &str) -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let source = corpus(name);
    let path = scratch.path().join(source.file_name().unwrap());
    std::fs::copy(source, &path).unwrap();
    (scratch, path)
}

/// Run Toss with `input` on standard input, and no display to open a window on.
fn toss(args: &[&str], paths: &[&Path], input: &str) -> Output {
    use std::io::Write;

    let mut command = Command::new(env!("CARGO_BIN_EXE_toss"));
    for name in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"] {
        command.env_remove(name);
    }
    let mut child = command
        .args(args)
        .args(paths)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Toss may refuse the command line and exit before reading this.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[track_caller]
fn assert_code(output: &Output, code: i32) {
    assert_eq!(output.status.code(), Some(code), "{}", stderr(output));
    if code != 0 {
        assert!(output.stdout.is_empty());
    }
}

#[cfg(feature = "archive")]
mod archive {
    use super::*;

    const SAMPLES: [(&str, &str); 4] = [
        ("archive/encrypted/aes.zip", PASSWORD),
        ("archive/encrypted/zipcrypto.zip", PASSWORD),
        ("archive/encrypted/7zip-aes.zip", "pw"),
        ("archive/encrypted/7zip-zipcrypto.zip", "pw"),
    ];

    fn count(scratch: &tempfile::TempDir) -> usize {
        std::fs::read_dir(scratch.path()).unwrap().count()
    }

    #[test]
    fn the_right_password_restores_every_member() {
        let large: String = (0..12000)
            .map(|n| format!("line {n:06} of the large member\n"))
            .collect();
        let expected: [&[(&str, &str)]; 4] = [
            &[
                ("folder/large.txt", &large),
                ("folder/small-192.txt", "AES-192, stored\n"),
                ("folder/small-128.txt", "AES-128, deflated\n"),
                ("empty.txt", ""),
                ("plain.txt", "not encrypted\n"),
            ],
            &[
                ("plain.txt", "not encrypted\n"),
                ("large.txt", &large),
                ("stored.txt", "stored\n"),
                ("streamed.txt", "sizes after the data\n"),
            ],
            &[("a.txt", "hello\n")],
            &[("a.txt", "hello\n")],
        ];
        for ((name, password), members) in SAMPLES.into_iter().zip(expected) {
            let (scratch, path) = sample(name);
            let input = format!("{password}\n");
            let output = toss(&["test", "--password-stdin"], &[&path], &input);
            assert_code(&output, 0);
            assert_eq!(count(&scratch), 1, "{name}: test wrote something");

            let output = toss(&["extract", "--password-stdin"], &[&path], &input);
            assert_code(&output, 0);
            let root = path.with_extension("");
            for (member, content) in members {
                let restored = std::fs::read_to_string(root.join(member)).unwrap();
                assert!(restored == *content, "{name}: {member} differs");
            }
            assert_eq!(count(&scratch), 2, "{name}: something was left behind");
        }
    }

    #[test]
    fn a_missing_or_wrong_password_is_unsupported_and_leaves_nothing() {
        for (name, _) in SAMPLES {
            let (scratch, path) = sample(name);
            assert_code(&toss(&["list"], &[&path], ""), 0);
            for verb in ["test", "extract"] {
                // Standard input is a pipe, so Toss must not wait for a prompt.
                let output = toss(&[verb], &[&path], "");
                assert_code(&output, 3);
                assert!(stderr(&output).contains("password required"), "{name}");

                let output = toss(&[verb, "--password-stdin"], &[&path], "nope\n");
                assert_code(&output, 3);
                assert!(stderr(&output).contains("wrong password"), "{name}");
            }
            assert_code(&toss(&[], &[&path], ""), 3);
            assert_eq!(count(&scratch), 1, "{name}: something was left behind");
        }
    }

    #[test]
    fn changed_encrypted_data_is_damage_and_never_published() {
        // AE-2 members carry no CRC, so only the authentication code notices.
        for (name, password) in &SAMPLES[..2] {
            let (scratch, path) = sample(name);
            let mut bytes = std::fs::read(&path).unwrap();
            let middle = bytes.len() / 2;
            bytes[middle] ^= 1;
            std::fs::write(&path, bytes).unwrap();
            for verb in ["test", "extract"] {
                let output = toss(&[verb, "--password-stdin"], &[&path], password);
                assert_code(&output, 6);
                assert!(stderr(&output).contains("password may be wrong"));
            }
            assert_eq!(count(&scratch), 1, "{name}: something was left behind");
        }
    }

    #[test]
    fn a_changed_authentication_code_is_noticed_in_stored_data() {
        let (_scratch, path) = sample("archive/encrypted/aes.zip");
        let mut bytes = std::fs::read(&path).unwrap();
        let name = b"folder/small-192.txt";
        let at = bytes.windows(name.len()).position(|w| w == name).unwrap();
        // Name, AES extra field, salt, password check, then the data.
        let code = at + name.len() + 11 + 12 + 2 + "AES-192, stored\n".len();
        bytes[code] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        let output = toss(&["test", "--password-stdin"], &[&path], PASSWORD);
        assert_code(&output, 6);
    }

    #[test]
    fn a_batch_never_asks_and_counts_protected_files_as_skipped() {
        let (scratch, path) = sample("archive/encrypted/aes.zip");
        let other = scratch.path().join("simple.zip");
        std::fs::copy(corpus("archive/valid/simple.zip"), &other).unwrap();
        let output = toss(&[], &[&path, &other], "");
        assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
        assert!(stderr(&output).contains("1 succeeded, 0 failed, 1 skipped"));
        assert!(scratch.path().join("simple").is_dir());
    }

    #[test]
    fn a_password_that_is_not_needed_is_ignored() {
        let (_scratch, path) = sample("archive/valid/simple.zip");
        assert_code(&toss(&["test", "--password-stdin"], &[&path], "any\n"), 0);
    }

    #[cfg(target_pointer_width = "64")]
    mod seven_zip {
        use super::*;

        const SAMPLES: [(&str, &str); 5] = [
            ("solid", PASSWORD),
            ("names", PASSWORD),
            ("methods", PASSWORD),
            ("payload", "toss"),
            ("headers", "toss"),
        ];

        fn open(name: &str) -> (tempfile::TempDir, PathBuf) {
            sample(&format!("archive/encrypted/{name}.7z"))
        }

        #[test]
        fn the_right_password_restores_every_member() {
            let large: String = (0..12000)
                .map(|n| format!("line {n:06} of the large member\n"))
                .collect();
            let mut code = Vec::new();
            for n in 0..2000_u32 {
                code.extend(b"\x55\x8b\xec\xe8");
                code.extend(0x4000_u32.wrapping_sub(n * 12).to_le_bytes());
                code.extend(b"\x90\x5d\xc3\x90");
            }
            let files: &[(&str, &[u8])] = &[
                ("folder/large.txt", large.as_bytes()),
                ("folder/名字.txt", "内容\n".as_bytes()),
                ("small.txt", b"small\n"),
                ("empty.txt", b""),
            ];
            let note: &[(&str, &[u8])] = &[("note.txt", b"Toss archive fixture\r\n")];
            let methods: &[(&str, &[u8])] = &[
                ("plain.txt", b"not encrypted\n"),
                ("stored.txt", b"stored\n"),
                ("lzma.txt", large.as_bytes()),
                ("ppmd.txt", large.as_bytes()),
                ("bcj2.bin", &code),
            ];
            for ((name, password), members) in
                SAMPLES.into_iter().zip([files, files, methods, note, note])
            {
                let (scratch, path) = open(name);
                for verb in ["list", "test", "extract"] {
                    let output = toss(&[verb, "--password-stdin"], &[&path], password);
                    assert_code(&output, 0);
                    let written = usize::from(verb == "extract");
                    assert_eq!(count(&scratch), 1 + written, "{name}: {verb}");
                }
                let root = path.with_extension("");
                for (member, content) in members {
                    let restored = std::fs::read(root.join(member)).unwrap();
                    assert!(restored == *content, "{name}: {member} differs");
                }
                if members.len() == files.len() {
                    assert!(root.join("empty-folder").is_dir());
                }
            }
        }

        #[test]
        fn a_missing_or_wrong_password_is_unsupported_and_leaves_nothing() {
            for (name, _) in SAMPLES {
                let (scratch, path) = open(name);
                let hidden = ["names", "headers"].contains(&name);
                for verb in ["list", "test", "extract"] {
                    let code = if verb == "list" && !hidden { 0 } else { 3 };
                    let output = toss(&[verb], &[&path], "");
                    assert_code(&output, code);
                    if code != 0 {
                        assert!(stderr(&output).contains("password required"), "{name}");
                    }
                    let output = toss(&[verb, "--password-stdin"], &[&path], "nope\n");
                    assert_code(&output, code);
                    if code != 0 {
                        assert!(stderr(&output).contains("wrong password"), "{name}");
                    }
                }
                assert_code(&toss(&[], &[&path], ""), 3);
                assert_eq!(count(&scratch), 1, "{name}: something was left behind");
            }
        }

        #[test]
        fn names_are_listed_the_same_way_with_and_without_a_password() {
            for name in ["solid", "methods", "payload"] {
                let (_scratch, path) = open(name);
                let without = toss(&["list"], &[&path], "");
                let with = toss(&["list", "--password-stdin"], &[&path], "any\n");
                assert_eq!(without.stdout, with.stdout, "{name}");
            }
        }

        #[test]
        fn damage_is_told_from_a_wrong_password_once_the_password_is_proven() {
            // `names` proves the password with its header, `methods` with an
            // earlier member. `solid` has nothing to prove it with.
            for (name, code) in [("names", 6), ("methods", 6), ("solid", 3)] {
                let (scratch, path) = open(name);
                let mut bytes = std::fs::read(&path).unwrap();
                // Inside the contents: the PPMd member for `methods`.
                let at = if name == "methods" {
                    bytes.len() / 2
                } else {
                    1000
                };
                bytes[at] ^= 1;
                std::fs::write(&path, bytes).unwrap();
                for verb in ["test", "extract"] {
                    let output = toss(&[verb, "--password-stdin"], &[&path], PASSWORD);
                    assert_code(&output, code);
                }
                assert_eq!(count(&scratch), 1, "{name}: something was left behind");
            }
        }

        #[test]
        fn output_limits_apply_to_decrypted_data() {
            for name in ["solid", "names", "methods"] {
                for limit in [
                    ["--max-total-bytes", "100000"],
                    ["--max-file-bytes", "100000"],
                    ["--max-entries", "2"],
                ] {
                    let (scratch, path) = open(name);
                    let args = ["extract", "--password-stdin", limit[0], limit[1]];
                    let output = toss(&args, &[&path], PASSWORD);
                    assert_code(&output, 1);
                    assert!(stderr(&output).contains("limit"), "{}", stderr(&output));
                    assert_eq!(count(&scratch), 1);
                }
            }
        }

        #[test]
        fn a_password_that_is_not_needed_is_ignored() {
            let (_scratch, path) = sample("archive/valid/simple.7z");
            assert_code(&toss(&["test", "--password-stdin"], &[&path], "any\n"), 0);
        }
    }

    #[cfg(target_pointer_width = "64")]
    mod rar {
        use super::*;

        /// The samples with their passwords, and whether names are hidden.
        const SAMPLES: [(&str, &str, bool); 6] = [
            ("solid", PASSWORD, false),
            ("names", PASSWORD, true),
            ("mixed", PASSWORD, false),
            ("rar3", "password", false),
            ("rar4-names", "password", true),
            ("rar4-mixed", "known-pass", false),
        ];

        fn open(name: &str) -> (tempfile::TempDir, PathBuf) {
            sample(&format!("archive/encrypted/{name}.rar"))
        }

        #[test]
        fn the_right_password_restores_every_member() {
            let large: String = (0..12000)
                .map(|n| format!("line {n:06} of the large member\n"))
                .collect();
            let files: &[(&str, &[u8])] = &[
                ("folder/large.txt", large.as_bytes()),
                ("folder/名字.txt", "内容\n".as_bytes()),
                ("small.txt", b"small\n"),
                ("empty.txt", b""),
            ];
            let mixed: &[(&str, &[u8])] = &[
                ("plain.txt", b"not encrypted\n"),
                ("stored.txt", b"stored\n"),
                ("folder/large.txt", large.as_bytes()),
            ];
            // Compared with what UnRAR extracts.
            let rar3: &[(&str, &[u8])] = &[("hello.txt", b"Hello, RAR 3.x fixture world.\n")];
            let rar4_names: &[(&str, &[u8])] = &[("hello.txt", b"Hello, RAR 3.x fixture world.\n")];
            let rar4_mixed: &[(&str, &[u8])] = &[
                ("1File.txt", b"1File"),
                ("2中文.txt", b"known encrypted unicode payload\n"),
                ("3Sec.txt", b"known encrypted ascii payload\n"),
            ];
            for ((name, password, _), members) in SAMPLES
                .into_iter()
                .zip([files, files, mixed, rar3, rar4_names, rar4_mixed])
            {
                let (scratch, path) = open(name);
                for verb in ["list", "test", "extract"] {
                    let output = toss(&[verb, "--password-stdin"], &[&path], password);
                    assert_code(&output, 0);
                    let written = usize::from(verb == "extract");
                    assert_eq!(count(&scratch), 1 + written, "{name}: {verb}");
                }
                let root = path.with_extension("");
                for (member, content) in members {
                    let restored = std::fs::read(root.join(member)).unwrap();
                    assert!(restored == *content, "{name}: {member} differs");
                }
                if members.len() == files.len() {
                    assert!(root.join("empty-folder").is_dir());
                }
            }
        }

        #[test]
        fn a_missing_or_wrong_password_is_unsupported_and_leaves_nothing() {
            for (name, _, hidden) in SAMPLES {
                let (scratch, path) = open(name);
                for verb in ["list", "test", "extract"] {
                    let code = if verb == "list" && !hidden { 0 } else { 3 };
                    let output = toss(&[verb], &[&path], "");
                    assert_code(&output, code);
                    if code != 0 {
                        assert!(stderr(&output).contains("password required"), "{name}");
                    }
                    let output = toss(&[verb, "--password-stdin"], &[&path], "nope\n");
                    assert_code(&output, code);
                    if code != 0 {
                        assert!(stderr(&output).contains("wrong password"), "{name}");
                    }
                }
                assert_code(&toss(&[], &[&path], ""), 3);
                assert_eq!(count(&scratch), 1, "{name}: something was left behind");
            }
        }

        #[test]
        fn names_are_listed_the_same_way_with_and_without_a_password() {
            for (name, _, hidden) in SAMPLES {
                if !hidden {
                    let (_scratch, path) = open(name);
                    let without = toss(&["list"], &[&path], "");
                    let with = toss(&["list", "--password-stdin"], &[&path], "any\n");
                    assert_eq!(without.stdout, with.stdout, "{name}");
                }
            }
        }

        #[test]
        fn damaged_contents_are_damage_when_the_format_can_check_the_password() {
            // Only RAR 5 stores something to check the password with.
            for (name, password, code) in [
                ("solid", PASSWORD, 6),
                ("names", PASSWORD, 6),
                ("mixed", PASSWORD, 6),
                ("rar3", "password", 3),
                ("rar4-names", "password", 6),
            ] {
                let (scratch, path) = open(name);
                let mut bytes = std::fs::read(&path).unwrap();
                let at = match name {
                    "rar3" => bytes.len() - 20,
                    "rar4-names" => bytes.len() - 50,
                    _ => bytes.len() / 2,
                };
                bytes[at] ^= 1;
                std::fs::write(&path, bytes).unwrap();
                for verb in ["test", "extract"] {
                    let output = toss(&[verb, "--password-stdin"], &[&path], password);
                    assert_eq!(
                        output.status.code(),
                        Some(code),
                        "{name}: {}",
                        stderr(&output)
                    );
                }
                assert_eq!(count(&scratch), 1, "{name}: something was left behind");
            }
        }

        #[test]
        fn output_limits_apply_to_decrypted_data() {
            for name in ["solid", "names", "mixed"] {
                for limit in [
                    ["--max-total-bytes", "100000"],
                    ["--max-file-bytes", "100000"],
                    ["--max-entries", "2"],
                ] {
                    let (scratch, path) = open(name);
                    let args = ["extract", "--password-stdin", limit[0], limit[1]];
                    let output = toss(&args, &[&path], PASSWORD);
                    assert_code(&output, 1);
                    assert!(stderr(&output).contains("limit"), "{}", stderr(&output));
                    assert_eq!(count(&scratch), 1);
                }
            }
        }

        #[test]
        fn archives_cut_short_are_damaged() {
            for name in ["solid", "names", "mixed"] {
                for keep in [2, 5, 9] {
                    let (scratch, path) = open(name);
                    let mut bytes = std::fs::read(&path).unwrap();
                    bytes.truncate(bytes.len() * keep / 10);
                    std::fs::write(&path, bytes).unwrap();
                    for verb in ["list", "test", "extract"] {
                        let output = toss(&[verb, "--password-stdin"], &[&path], PASSWORD);
                        let code = output.status.code();
                        // Listing may have shown all names before the cut.
                        assert!(
                            code == Some(6) || verb == "list" && code == Some(0),
                            "{name} {keep} {verb}: {}",
                            stderr(&output)
                        );
                    }
                    assert_eq!(count(&scratch), 1);
                }
            }
        }

        #[test]
        fn one_volume_of_several_is_refused() {
            let (scratch, path) = open("split");
            for verb in ["test", "extract"] {
                let output = toss(&[verb, "--password-stdin"], &[&path], PASSWORD);
                assert_code(&output, 6);
                assert!(stderr(&output).contains("volumes"), "{}", stderr(&output));
            }
            assert_eq!(count(&scratch), 1);
        }

        #[test]
        fn a_password_that_is_not_needed_is_ignored() {
            for name in ["simple-rar4", "simple-rar5"] {
                let (_scratch, path) = sample(&format!("archive/valid/{name}.rar"));
                assert_code(&toss(&["test", "--password-stdin"], &[&path], "any\n"), 0);
            }
        }
    }
}

#[cfg(feature = "pdf")]
#[test]
fn a_protected_pdf_without_the_right_password_is_unsupported() {
    for name in ["pdf/rc4-128.pdf", "pdf/aes-256.pdf"] {
        let path = corpus(name);
        for args in [&[][..], &["view"]] {
            let output = toss(args, &[&path], "");
            assert_code(&output, 3);
            assert!(stderr(&output).contains("password required"), "{name}");
        }
        let output = toss(&["view", "--password-stdin"], &[&path], "nope\n");
        assert_code(&output, 3);
        assert!(stderr(&output).contains("wrong password"), "{name}");
    }
}

#[test]
fn password_stdin_takes_one_file_and_only_where_it_has_a_meaning() {
    let zip = corpus("archive/encrypted/aes.zip");
    let text = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let flag = "--password-stdin";
    for (args, paths) in [
        (&["test", flag][..], &[&*zip, &*zip][..]),
        (&["extract", flag], &[&zip, &zip]),
        (&["view", flag], &[&zip, &zip]),
        (&["test", flag, flag], &[&zip]),
        (&["view", flag, flag], &[&zip]),
        (&["view", flag, "--header"], &[&zip]),
        (&["view", flag], &[&text]),
        (&["list", flag], &[&zip, &zip]),
        (&["list", flag, flag], &[&zip]),
        (&["hash", flag], &[&zip]),
        (&[flag], &[&zip]),
    ] {
        assert_code(&toss(args, paths, "pw\n"), 2);
    }
    if cfg!(feature = "archive") {
        assert_code(&toss(&["test", flag], &[&zip], ""), 2);
        assert_code(&toss(&["test", flag], &[&zip], "\n"), 2);
    }
}

/// The prompt itself, on a real pseudoterminal.
#[cfg(all(target_os = "linux", feature = "archive"))]
mod terminal {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::process::ExitStatus;
    use std::time::{Duration, Instant};

    use rustix::io::ioctl_fionbio;
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use rustix::termios::{LocalModes, tcgetattr};

    use super::*;

    /// Collect what is waiting and return how much that was.
    fn drain(terminal: &mut File, shown: &mut Vec<u8>) -> usize {
        let before = shown.len();
        // Ends with `WouldBlock`, or with an error once nobody is left.
        let _ = terminal.read_to_end(shown);
        shown.len() - before
    }

    /// Answer each prompt in turn and return what was shown on the terminal.
    fn session(path: &Path, answers: &[&str]) -> (ExitStatus, String) {
        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let slave: OwnedFd = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(ptsname(&master, Vec::new()).unwrap().to_str().unwrap())
            .unwrap()
            .into();
        let mut child = Command::new(env!("CARGO_BIN_EXE_toss"))
            .arg(path)
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap())
            .spawn()
            .unwrap();
        ioctl_fionbio(&master, true).unwrap();
        let mut terminal = File::from(master);
        let mut shown = Vec::new();
        // Never block: a child that exits early must fail the test, not hang it.
        let deadline = Instant::now() + Duration::from_secs(30);
        let pause = || {
            assert!(Instant::now() < deadline, "no progress on the terminal");
            std::thread::sleep(Duration::from_millis(5));
        };
        let echo = || {
            let modes = tcgetattr(&slave).unwrap().local_modes;
            modes.contains(LocalModes::ECHO)
        };
        for (index, answer) in answers.iter().enumerate() {
            while String::from_utf8_lossy(&shown)
                .matches("Password: ")
                .count()
                <= index
            {
                if drain(&mut terminal, &mut shown) == 0 {
                    pause();
                }
            }
            // The prompt appears just before echo is switched off.
            while echo() {
                pause();
            }
            terminal.write_all(answer.as_bytes()).unwrap();
        }
        let status = loop {
            drain(&mut terminal, &mut shown);
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            pause();
        };
        drain(&mut terminal, &mut shown);
        assert!(echo(), "the terminal was left without echo");
        (status, String::from_utf8_lossy(&shown).into_owned())
    }

    #[test]
    fn the_prompt_hides_the_password_and_allows_another_try() {
        let (scratch, path) = sample("archive/encrypted/aes.zip");
        let (status, shown) = session(&path, &["nope\r", &format!("{PASSWORD}x\u{7f}\r")]);
        assert_eq!(status.code(), Some(0), "{shown}");
        assert!(shown.contains("Wrong password"), "{shown}");
        assert!(
            !shown.contains("nope") && !shown.contains("密码"),
            "{shown}"
        );
        assert!(scratch.path().join("aes/folder/large.txt").is_file());
    }

    #[test]
    fn three_wrong_passwords_or_ctrl_c_end_the_prompt_cleanly() {
        for (answers, code) in [(&["a\r", "b\r", "c\r"][..], 3), (&["abc\u{3}"], 1)] {
            let (scratch, path) = sample("archive/encrypted/aes.zip");
            let (status, shown) = session(&path, answers);
            assert_eq!(status.code(), Some(code), "{shown}");
            assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
        }
    }
}
