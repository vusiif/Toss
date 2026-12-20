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

fn view(data: &[u8], keys: &[u8], expected: i32) {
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
    let mut sent = false;
    let mut output = Vec::new();
    let mut buffer = [0; 4096];
    while child.try_wait().unwrap().is_none() {
        match master.read(&mut buffer) {
            Ok(n) if !sent => {
                output.extend_from_slice(&buffer[..n]);
                if output.windows(5).any(|s| s == b"ALPHA") {
                    master.write_all(keys).unwrap();
                    sent = true;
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
    assert!(sent, "reader never displayed the first line");
    let after = tcgetattr(&terminal).unwrap();
    assert_eq!(after.local_modes, before.local_modes);
    assert_eq!(after.input_modes, before.input_modes);
    assert_eq!(after.output_modes, before.output_modes);
}

#[test]
fn interactive_view_restores_the_terminal_on_quit() {
    view(b"ALPHA\n", b"q", 0);
}

#[test]
fn search_reports_a_late_decode_error_and_restores_the_terminal() {
    let mut data = b"ALPHA\n".to_vec();
    data.resize(super::BLOCK + 1, b'\n');
    data.push(0xff);
    view(&data, b"/missing\r", 6);
}
