//! A password the user supplied for one input.

// Builds without a format that takes passwords still name these types.
#![cfg_attr(not(any(feature = "archive", feature = "pdf")), allow(dead_code))]

use std::fmt;

/// Where a password may come from. There is no command-line form, because
/// arguments are visible to other processes and kept in shell history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordSource {
    /// Never ask. A protected input is reported as such.
    Never,
    /// Ask on the terminal if the input needs one, when there is a terminal.
    Terminal,
    /// Use the first line of standard input.
    Stdin,
}

/// UTF-8 text that is overwritten when dropped and never printed.
///
/// Overwriting is best effort: the libraries that use the password keep
/// copies of their own until the process ends.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// `None` if the bytes are not UTF-8. They are overwritten in that case.
    pub fn from_utf8(bytes: Vec<u8>) -> Option<Self> {
        match String::from_utf8(bytes) {
            Ok(text) => Some(Self(text)),
            Err(err) => {
                wipe(&mut err.into_bytes());
                None
            }
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        wipe(&mut std::mem::take(&mut self.0).into_bytes());
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

/// Overwrite a buffer in a way the optimizer may not remove.
pub fn wipe<T: Copy + Default>(buffer: &mut [T]) {
    for item in buffer {
        // SAFETY: `item` is a valid, aligned and exclusive reference.
        unsafe { std::ptr::write_volatile(item, T::default()) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_contains_the_password() {
        let password = Password::from_utf8(b"hunter2".to_vec()).unwrap();
        assert_eq!(password.as_str(), "hunter2");
        assert!(!format!("{password:?}").contains("hunter2"));
        assert!(Password::from_utf8(vec![0xff, 0xfe]).is_none());
    }

    #[test]
    fn wiping_clears_the_whole_buffer() {
        let mut buffer = *b"secret";
        wipe(&mut buffer);
        assert_eq!(buffer, [0; 6]);
    }
}
