//! Supplying a password to an action that turns out to need one.

use std::io::{self, BufRead, IsTerminal};

use crate::core::error::TossError;
use crate::core::log;
use crate::core::password::{Password, PasswordSource};
use crate::platform::password;

const ATTEMPTS: usize = 3;
/// Far beyond any real password; only bounds what a wrong pipe can feed in.
const MAX_LINE: u64 = 64 * 1024;

/// Run `action`, giving it a password if it asks for one.
///
/// The action must leave nothing behind when it fails, since it can run again.
pub fn with_password<T>(
    source: PasswordSource,
    mut action: impl FnMut(Option<&Password>) -> Result<T, TossError>,
) -> Result<T, TossError> {
    match source {
        PasswordSource::Stdin => {
            let stdin = io::stdin();
            if stdin.is_terminal() {
                // Typing here would show the password on screen.
                return Err(TossError::invalid_arguments(
                    "--password-stdin reads redirected input; leave it out to be asked instead",
                ));
            }
            let password = first_line(stdin.lock())?;
            action(Some(&password))
        }
        PasswordSource::Terminal if password::can_ask() => retry(action, password::ask),
        PasswordSource::Terminal | PasswordSource::Never => action(None),
    }
}

fn retry<T>(
    mut action: impl FnMut(Option<&Password>) -> Result<T, TossError>,
    mut ask: impl FnMut(&str) -> io::Result<Option<Password>>,
) -> Result<T, TossError> {
    let mut outcome = action(None);
    for _ in 0..ATTEMPTS {
        match &outcome {
            Err(TossError::PasswordRequired(_)) => {}
            Err(TossError::WrongPassword(_)) => log::diagnostic("Wrong password, try again."),
            _ => break,
        }
        let Some(password) = ask("Password: ").map_err(TossError::Io)? else {
            return Err(TossError::other("cancelled: no password was entered"));
        };
        outcome = action(Some(&password));
    }
    outcome
}

fn first_line(input: impl BufRead) -> Result<Password, TossError> {
    let mut line = Vec::with_capacity(1024);
    input
        .take(MAX_LINE)
        .read_until(b'\n', &mut line)
        .map_err(TossError::Io)?;
    if line.ends_with(b"\n") {
        line.pop();
        if line.ends_with(b"\r") {
            line.pop();
        }
    }
    // Some Windows shells put a byte order mark in front of piped text.
    if line.starts_with(b"\xef\xbb\xbf") {
        line.drain(..3);
    }
    if line.is_empty() {
        return Err(TossError::invalid_arguments(
            "--password-stdin: standard input holds no password",
        ));
    }
    Password::from_utf8(line).ok_or_else(|| {
        TossError::invalid_arguments("--password-stdin: the password is not valid UTF-8")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(text: &str) -> Password {
        Password::from_utf8(text.as_bytes().to_vec()).unwrap()
    }

    /// Stands in for a file protected with the password `right`.
    fn open(given: Option<&Password>) -> Result<(), TossError> {
        match given.map(Password::as_str) {
            None => Err(TossError::PasswordRequired("a.zip".into())),
            Some("right") => Ok(()),
            Some(_) => Err(TossError::WrongPassword("a.zip".into())),
        }
    }

    /// Answer the prompts in order and report how many were shown.
    fn run(answers: &[Option<&str>]) -> (Result<(), TossError>, usize) {
        let mut asked = 0;
        let result = retry(open, |_| {
            asked += 1;
            Ok(answers[asked - 1].map(password))
        });
        (result, asked)
    }

    #[test]
    fn asks_until_the_password_is_right_but_no_more_than_three_times() {
        assert!(matches!(run(&[Some("right")]), (Ok(()), 1)));
        assert!(matches!(run(&[Some("a"), Some("right")]), (Ok(()), 2)));
        assert!(matches!(
            run(&[Some("a"), Some("b"), Some("right")]),
            (Ok(()), 3)
        ));
        assert!(matches!(
            run(&[Some("a"), Some("b"), Some("c")]),
            (Err(TossError::WrongPassword(_)), 3)
        ));
        assert!(matches!(run(&[None]), (Err(TossError::Other(_)), 1)));
    }

    #[test]
    fn does_not_ask_when_no_password_is_needed_or_the_failure_is_unrelated() {
        let never = |_: &str| -> io::Result<Option<Password>> { panic!("asked for a password") };
        assert!(retry(|_| Ok(()), never).is_ok());
        assert!(matches!(
            retry::<()>(|_| Err(TossError::other("disk full")), never),
            Err(TossError::Other(_))
        ));
    }

    #[test]
    fn stdin_supplies_only_its_first_line() {
        for input in [
            "pass word",
            "pass word\n",
            "pass word\r\nnext",
            "\u{feff}pass word\n",
        ] {
            assert_eq!(first_line(input.as_bytes()).unwrap(), password("pass word"));
        }
        for input in [&b""[..], b"\n", b"\r\nnext", b"\xff\xff\n"] {
            assert!(matches!(
                first_line(input),
                Err(TossError::InvalidArguments(_))
            ));
        }
    }
}
