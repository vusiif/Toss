use std::cell::Cell;
use std::path::{Path, PathBuf};

use super::*;
use crate::core::exit_code::ExitCode;

fn capability() -> TossError {
    TossError::UnsupportedFormat(PathBuf::from("clip.mkv"))
}

/// The table the retry rule turns on: only the typed capability refusal
/// may degrade. `NotImplemented` is the trap — it projects to exit 3 too,
/// and the rule must be written on the variant, never the number.
#[test]
fn only_unsupported_format_is_a_capability_refusal() {
    let terminal = [
        TossError::InputNotFound(PathBuf::from("gone.mkv")),
        TossError::PermissionDenied(PathBuf::from("locked.mkv")),
        TossError::CorruptInput {
            path: PathBuf::from("broken.mkv"),
            context: "damaged header".to_owned(),
        },
        TossError::invalid_arguments("not media"),
        TossError::other("media foundation would not start"),
    ];

    for err in &terminal {
        assert!(!is_capability_refusal(err), "must stay terminal: {err:?}");
    }

    // The same exit code, a different verdict: missing capability is not
    // the same fact as "this build has no player at all".
    let not_implemented = TossError::not_implemented("media playback");
    assert_eq!(not_implemented.exit_code(), ExitCode::UnsupportedFormat);
    assert!(
        !is_capability_refusal(&not_implemented),
        "exit 3 is not the capability signal, the typed variant is"
    );

    assert!(is_capability_refusal(&capability()));
}

#[test]
fn the_software_runner_is_reached_only_for_a_capability_refusal() {
    let ran = Cell::new(0);
    let outcome = software_after(Path::new("clip.mkv"), capability(), |_| {
        ran.set(ran.get() + 1);
        Ok(())
    });
    assert!(outcome.is_ok());
    assert_eq!(
        ran.get(),
        1,
        "a capability refusal must run the software link"
    );

    let ran = Cell::new(0);
    let outcome = software_after(
        Path::new("broken.mkv"),
        TossError::CorruptInput {
            path: PathBuf::from("broken.mkv"),
            context: "damaged".to_owned(),
        },
        |_| {
            ran.set(ran.get() + 1);
            Ok(())
        },
    );
    assert!(matches!(outcome, Err(TossError::CorruptInput { .. })));
    assert_eq!(
        ran.get(),
        0,
        "a corrupt file must not reach the software link"
    );
}

#[test]
fn the_attempts_tail_routes_capability_refusals_and_keeps_the_rest() {
    let ran = Cell::new(0);
    let outcome = after_attempts(Path::new("clip.mkv"), Some(capability()), |_| {
        ran.set(ran.get() + 1);
        Ok(())
    });
    assert!(outcome.is_ok());
    assert_eq!(ran.get(), 1);

    let ran = Cell::new(0);
    let outcome = after_attempts(
        Path::new("clip.mkv"),
        Some(TossError::other("session would not start")),
        |_| {
            ran.set(ran.get() + 1);
            Ok(())
        },
    );
    assert!(matches!(outcome, Err(TossError::Other(_))));
    assert_eq!(ran.get(), 0, "a systemic failure is terminal");

    let ran = Cell::new(0);
    let outcome = after_attempts(Path::new("clip.mkv"), None, |_| {
        ran.set(ran.get() + 1);
        Ok(())
    });
    assert!(matches!(outcome, Err(TossError::Other(_))));
    assert_eq!(
        ran.get(),
        0,
        "no recorded failure is not a capability refusal"
    );
}

#[test]
fn audio_only_files_have_no_software_second_opinion() {
    assert!(carries_video(&[PlannedStream {
        index: 0,
        video: true
    }]));
    assert!(carries_video(&[
        PlannedStream {
            index: 0,
            video: false
        },
        PlannedStream {
            index: 1,
            video: true
        },
    ]));
    assert!(!carries_video(&[PlannedStream {
        index: 0,
        video: false
    }]));
    assert!(!carries_video(&[]));
}
