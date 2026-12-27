//! Run the shipped view command on a private PTY, never the caller's terminal.
use rustix::{
    io::ioctl_fionbio,
    pty::{self, OpenptFlags},
    termios::{Winsize, tcgetattr, tcsetwinsize},
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

fn view(data: &[u8], keys: Option<&[u8]>, expected: i32) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.LOG");
    fs::write(&path, data).unwrap();

    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let mut master = File::from(pty::openpt(flags).unwrap());
    pty::grantpt(&master).unwrap();
    pty::unlockpt(&master).unwrap();
    let terminal = File::from(pty::ioctl_tiocgptpeer(&master, flags).unwrap());
    ioctl_fionbio(&master, true).unwrap();
    tcsetwinsize(
        &terminal,
        Winsize {
            ws_row: 24,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    let before = tcgetattr(&terminal).unwrap();

    let mut child = Command::new("timeout")
        .args(["8", env!("CARGO_BIN_EXE_toss"), "view"])
        .arg(path)
        .stdin(terminal.try_clone().unwrap())
        .stdout(terminal.try_clone().unwrap())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut displayed = false;
    let mut output = Vec::new();
    let mut buffer = [0; 4096];
    while child.try_wait().unwrap().is_none() {
        match master.read(&mut buffer) {
            Ok(n) if !displayed => {
                output.extend_from_slice(&buffer[..n]);
                if output.windows(5).any(|s| s == b"ALPHA") {
                    displayed = true;
                    if let Some(keys) = keys {
                        master.write_all(keys).unwrap();
                    }
                }
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => panic!("PTY read failed: {err}"),
        }
    }
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(expected), "{result:?}");
    if !displayed {
        match master.read_to_end(&mut output) {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(err) => panic!("PTY read failed: {err}"),
        }
        displayed = output.windows(5).any(|s| s == b"ALPHA");
    }
    assert_eq!(displayed, keys.is_some(), "unexpected first data paint");
    if expected == 6 {
        assert!(String::from_utf8_lossy(&result.stderr).contains("invalid text encoding"));
    }
    let after = tcgetattr(&terminal).unwrap();
    assert_eq!(after.local_modes, before.local_modes);
    assert_eq!(after.input_modes, before.input_modes);
    assert_eq!(after.output_modes, before.output_modes);
}

#[test]
fn interactive_view_restores_the_terminal_on_quit() {
    view(b"ALPHA\n", Some(b"q"), 0);
}

#[test]
fn gbk_text_can_be_viewed_and_searched() {
    // Two GBK lines, then a search for the ASCII word before quitting.
    view(
        b"ALPHA \xc8\xd5\xd6\xbe\n\xb4\xed\xce\xf3\n",
        Some(b"/ALPHA\rq"),
        0,
    );
}

#[test]
fn decode_error_before_first_frame_restores_the_terminal() {
    let mut data = b"\xef\xbb\xbfALPHA\n".to_vec();
    // The sample ends at BLOCK; the first viewport read starts after the BOM.
    data.resize(super::BLOCK, b'x');
    data.push(0xff);
    view(&data, None, 6);
}

#[test]
fn search_reports_a_late_decode_error_and_restores_the_terminal() {
    let mut data = b"ALPHA\n".to_vec();
    data.resize(super::BLOCK + 1, b'\n');
    data.push(0xff);
    view(&data, Some(b"/missing\r"), 6);
}

#[test]
fn odd_length_large_utf16_is_refused_before_entering_the_viewer() {
    for bom in [[0xff_u8, 0xfe], [0xfe, 0xff]] {
        let le = bom[0] == 0xff;
        let mut data = bom.to_vec();
        for unit in "ALPHA\n".repeat(super::BLOCK / 8).encode_utf16() {
            data.extend(if le {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        data.push(b'x');
        assert!(data.len() > super::BLOCK && !data.len().is_multiple_of(2));
        view(&data, None, 3);
    }
}
