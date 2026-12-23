//! Reading a password from the terminal without showing it.

use std::io::{self, IsTerminal, Write};

use crate::core::password::Password;

/// Whether someone is there to answer. With any stream redirected Toss is
/// running in a script, where waiting for input would hang.
pub fn can_ask() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
}

/// Ask once. `None` means the user cancelled, with Ctrl+C for example.
pub fn ask(prompt: &str) -> io::Result<Option<Password>> {
    let mut stderr = io::stderr();
    write!(stderr, "{prompt}")?;
    stderr.flush()?;
    let answer = read_hidden();
    // The Enter key was not echoed either.
    writeln!(stderr)?;
    let Some(bytes) = answer? else {
        return Ok(None);
    };
    Password::from_utf8(bytes)
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the password is not valid text"))
}

#[cfg(windows)]
fn read_hidden() -> io::Result<Option<Vec<u8>>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use crate::core::password::wipe;

    type Handle = *mut std::ffi::c_void;
    type Handler = unsafe extern "system" fn(u32) -> i32;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(kind: u32) -> Handle;
        fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: Handle, mode: u32) -> i32;
        fn SetConsoleCtrlHandler(handler: Option<Handler>, add: i32) -> i32;
        fn ReadConsoleW(
            handle: Handle,
            buffer: *mut u16,
            length: u32,
            read: *mut u32,
            control: *const std::ffi::c_void,
        ) -> i32;
    }
    const STD_INPUT: u32 = -10i32 as u32;
    const PROCESSED_INPUT: u32 = 1;
    const LINE_INPUT: u32 = 2;
    const ECHO_INPUT: u32 = 4;

    /// Swallow Ctrl+C and Ctrl+Break. They still end the read, and the
    /// console mode is restored before Toss exits.
    unsafe extern "system" fn keep_running(event: u32) -> i32 {
        let interrupt = event <= 1;
        if interrupt {
            INTERRUPTED.store(true, Ordering::SeqCst);
        }
        i32::from(interrupt)
    }
    static INTERRUPTED: AtomicBool = AtomicBool::new(false);

    struct Restore(Handle, u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the console handle belongs to this process for its
            // whole life, and the handler was registered by `read_hidden`.
            unsafe {
                SetConsoleMode(self.0, self.1);
                SetConsoleCtrlHandler(Some(keep_running), 0);
            }
        }
    }

    let mut mode = 0;
    // SAFETY: `mode` is a valid local, and the handler is a static function.
    let input = unsafe {
        let input = GetStdHandle(STD_INPUT);
        if GetConsoleMode(input, &mut mode) == 0 {
            return Err(io::Error::last_os_error());
        }
        input
    };
    let _restore = Restore(input, mode);
    // SAFETY: as above. The guard undoes both changes on every path.
    unsafe {
        SetConsoleCtrlHandler(Some(keep_running), 1);
        if SetConsoleMode(input, (mode & !ECHO_INPUT) | LINE_INPUT | PROCESSED_INPUT) == 0 {
            return Err(io::Error::last_os_error());
        }
    }

    // Reserved up front so that growing rarely leaves a stale copy behind.
    let mut line: Vec<u16> = Vec::with_capacity(1024);
    let mut buffer = [0_u16; 128];
    let ended = loop {
        let mut read = 0;
        // SAFETY: `buffer` is writable for the length passed.
        let ok = unsafe {
            ReadConsoleW(
                input,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut read,
                std::ptr::null(),
            )
        };
        if ok == 0 || read == 0 {
            break false;
        }
        line.extend_from_slice(&buffer[..read as usize]);
        if line.last() == Some(&u16::from(b'\n')) {
            break true;
        }
    };
    wipe(&mut buffer);
    if !ended {
        // Windows runs the handler on its own thread, often after the read has
        // returned. Removing it too early would let the signal end Toss.
        let deadline = Instant::now() + Duration::from_millis(500);
        while !INTERRUPTED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    while matches!(line.last(), Some(0x0a | 0x0d)) {
        line.pop();
    }
    let answer = if ended {
        String::from_utf16(&line)
            .map(|text| Some(text.into_bytes()))
            .map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "the password is not valid text")
            })
    } else {
        Ok(None)
    };
    wipe(&mut line);
    answer
}

#[cfg(unix)]
fn read_hidden() -> io::Result<Option<Vec<u8>>> {
    use crate::core::password::wipe;

    struct Restore(libc::termios);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the settings were read from this descriptor.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.0) };
        }
    }

    // SAFETY: termios is plain data for which all zeroes is a valid value.
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `old` is a valid, writable local.
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut old) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // Byte by byte, and with Ctrl+C delivered as a byte. A signal would end
    // Toss here and leave the user's shell without echo.
    let mut hidden = old;
    hidden.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ISIG);
    hidden.c_cc[libc::VMIN] = 1;
    hidden.c_cc[libc::VTIME] = 0;
    let _restore = Restore(old);
    // SAFETY: `hidden` is a modified copy of the current settings.
    if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &hidden) } != 0 {
        return Err(io::Error::last_os_error());
    }

    // Reserved up front so that growing rarely leaves a stale copy behind.
    let mut line = Vec::with_capacity(1024);
    loop {
        let mut byte = 0_u8;
        // SAFETY: `byte` is a writable buffer of the length passed.
        let read = unsafe { libc::read(libc::STDIN_FILENO, (&raw mut byte).cast(), 1) };
        if read < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            wipe(&mut line);
            return Err(err);
        }
        if read == 0 || !edit(&mut line, byte) {
            let entered = read != 0 && matches!(byte, b'\n' | b'\r');
            if !entered {
                wipe(&mut line);
            }
            return Ok(entered.then_some(line));
        }
    }
}

/// Apply one key. Returns false once the line is finished or cancelled.
#[cfg(unix)]
fn edit(line: &mut Vec<u8>, byte: u8) -> bool {
    match byte {
        // Ctrl+C, Ctrl+D and Ctrl+\ cancel.
        b'\n' | b'\r' | 0x03 | 0x04 | 0x1c => return false,
        // Backspace removes a whole UTF-8 character.
        0x08 | 0x7f => while line.pop().is_some_and(|last| last & 0xc0 == 0x80) {},
        // Ctrl+U clears the line.
        0x15 => line.clear(),
        _ => line.push(byte),
    }
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::edit;

    #[test]
    fn editing_keys_work_on_whole_characters() {
        let mut line = Vec::new();
        for &byte in "wrong\u{15}密x\u{7f}\u{7f}码a".as_bytes() {
            assert!(edit(&mut line, byte));
        }
        assert_eq!(line, "码a".as_bytes());
        for end in [b'\n', b'\r', 0x03, 0x04, 0x1c] {
            assert!(!edit(&mut line, end));
        }
        line.clear();
        assert!(edit(&mut line, 0x7f) && line.is_empty());
    }
}
