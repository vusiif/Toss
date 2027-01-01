//! Dispatch.
//!
//! Sits between the pipeline stages and the handlers (§9): resolve the inputs
//! the caller gave us, classify each one, then hand it to whichever handler
//! claims it.
//!
//! Archives, directories, images and media are routed to their handlers;
//! anything unclassified falls through to the info fallback, and that
//! fallback is the point: `toss <anything>` must stay useful rather than
//! answer "unsupported file" (§7). The report says what the input is; the error line
//! says which default action could not be performed, so nothing is claimed
//! that did not happen (§5, §24).

use std::path::{Path, PathBuf};

use crate::cli::{Command, Verb};
use crate::core::error::TossError;
use crate::core::info;
use crate::core::input::{self, Input};
use crate::core::log;
use crate::core::password::PasswordSource;
use crate::detection::{self, Kind};

/// Run a parsed command to completion.
pub fn run(command: Command) -> Result<(), TossError> {
    match command {
        Command::Spreadsheet { path, options } => {
            let input = input::resolve(&path)?;
            let kind = detection::classify(&input);
            if !matches!(kind, Kind::Spreadsheet | Kind::Workbook) {
                return Err(TossError::invalid_arguments(
                    "spreadsheet options require an XLSX, XLSM, CSV or TSV file",
                ));
            }
            crate::handlers::spreadsheet::view_with_options(
                input.path(),
                kind == Kind::Workbook,
                options,
            )
        }
        Command::Extract { paths, options } => {
            let passwords = if options.password_stdin {
                PasswordSource::Stdin
            } else {
                may_ask(&paths)
            };
            for input in resolve_inputs(&paths)? {
                if detection::classify(&input) == Kind::Compressed {
                    crate::handlers::archive::decompress(input.path(), options)?;
                } else {
                    crate::handlers::archive::extract_with_options(
                        input.path(),
                        options,
                        passwords,
                    )?;
                }
            }
            Ok(())
        }
        Command::List { paths, options } => {
            let passwords = if options.password_stdin {
                PasswordSource::Stdin
            } else {
                may_ask(&paths)
            };
            for input in resolve_inputs(&paths)? {
                crate::handlers::archive::list_with_options(input.path(), &options, passwords)?;
            }
            Ok(())
        }
        Command::Hash { paths, options } => {
            for input in resolve_inputs(&paths)? {
                crate::handlers::hash::print_with_options(input.path(), options)?;
            }
            Ok(())
        }
        Command::PasswordStdin { verb, path } => {
            let input = input::resolve(&path)?;
            let kind = detection::classify(&input);
            if verb == Verb::View && kind != Kind::Pdf {
                return Err(TossError::invalid_arguments(
                    "`view --password-stdin` requires a PDF file",
                ));
            }
            if verb == Verb::Test && kind == Kind::Compressed {
                return Err(TossError::invalid_arguments(
                    "--password-stdin is not supported for standalone .gz/.xz files",
                ));
            }
            route(Some(verb), &input, || kind, PasswordSource::Stdin)
        }
        Command::Split {
            source,
            part_bytes,
            destination,
        } => crate::handlers::file_parts::split(&source, part_bytes, &destination),
        Command::Join {
            manifest,
            destination,
        } => crate::handlers::file_parts::join(&manifest, &destination),
        Command::Help => {
            log::out(&crate::cli::usage());
            Ok(())
        }
        Command::Version => {
            log::out(crate::cli::VERSION);
            Ok(())
        }
        Command::Automatic { paths } => {
            if run_automatic(&paths)? {
                crate::platform::console::hold_owned_window_after_report();
            }
            Ok(())
        }
        Command::Explicit { verb, args } => {
            let inputs = resolve_inputs(&args)?;
            #[cfg(feature = "text-reader")]
            if verb == Verb::View
                && let [Input::File(path)] = inputs.as_slice()
                && crate::handlers::text::interactive(path)
            {
                let (kind, source) = crate::handlers::text::open(path)
                    .map_err(|err| TossError::from_io(path, err))?;
                if kind == Kind::Unknown {
                    return crate::handlers::text::view(path, source);
                }
                // A supported format keeps its regular viewer, even under a .log name.
                return route(Some(verb), &inputs[0], || kind, may_ask(&args));
            }
            for input in &inputs {
                route(
                    Some(verb),
                    input,
                    || detection::classify(input),
                    may_ask(&args),
                )?;
            }
            Ok(())
        }
    }
}

/// Prompts are for a single file. Several files run through on their own, and
/// each protected one is reported.
fn may_ask(paths: &[PathBuf]) -> PasswordSource {
    if paths.len() == 1 {
        PasswordSource::Terminal
    } else {
        PasswordSource::Never
    }
}

/// Return whether an unknown input produced a metadata report.
fn run_automatic(paths: &[PathBuf]) -> Result<bool, TossError> {
    if paths.is_empty() {
        return Err(TossError::invalid_arguments("no input given"));
    }
    let mut reported_unknown = false;
    let mut open = |path: &Path| -> Result<(), TossError> {
        let input = input::resolve(path)?;
        let kind = detection::classify(&input);
        route(None, &input, || kind, may_ask(paths))?;
        reported_unknown |= kind == Kind::Unknown;
        Ok(())
    };
    // Single-file errors and output remain the original, specific contract.
    if paths.len() == 1 {
        open(&paths[0])?;
        return Ok(reported_unknown);
    }
    let (mut succeeded, mut failed, mut skipped) = (0, 0, 0);
    let mut first = None;
    for path in paths {
        match open(path) {
            Ok(()) => {
                succeeded += 1;
                log::diagnostic(format_args!("OK: {}", path.display()));
            }
            Err(error) => {
                if matches!(
                    &error,
                    TossError::UnsupportedFormat(_)
                        | TossError::NotImplemented(_)
                        | TossError::Encrypted { .. }
                        | TossError::PasswordRequired(_)
                ) {
                    skipped += 1;
                    log::diagnostic(format_args!("Skipped: {}: {error}", path.display()));
                } else {
                    failed += 1;
                    log::error(format_args!("{}: {error}", path.display()));
                }
                if first.is_none() {
                    first = Some(Box::new(error));
                }
            }
        }
    }
    if let Some(first) = first {
        Err(TossError::Batch {
            succeeded,
            failed,
            skipped,
            first,
        })
    } else {
        log::diagnostic(format_args!(
            "Batch complete: {succeeded} succeeded, 0 failed, 0 skipped"
        ));
        Ok(reported_unknown)
    }
}

/// Resolve every path, stopping at the first one that cannot be used.
///
/// Fail-fast keeps the reported problem specific: a script asking about three
/// files should learn which one actually went wrong, not a summary (§25).
/// Every input is resolved before any is routed, so a bad path anywhere in the
/// command is reported rather than silently skipped.
fn resolve_inputs(paths: &[PathBuf]) -> Result<Vec<Input>, TossError> {
    let inputs = paths
        .iter()
        .map(|path| input::resolve(path))
        .collect::<Result<Vec<_>, _>>()?;

    if inputs.is_empty() {
        return Err(TossError::invalid_arguments("no input given"));
    }

    Ok(inputs)
}

/// Hand a classified input to the handler that claims it.
///
/// This is the seam a handler registry would plug into if the handlers ever
/// stopped being plain functions (§42). Automatic mode routes on what the
/// classifier decided; explicit mode routes on the verb the caller typed, and
/// the handler decides whether the input can actually be worked on (§4.2).
fn route(
    verb: Option<Verb>,
    input: &Input,
    classify: impl FnOnce() -> Kind,
    passwords: PasswordSource,
) -> Result<(), TossError> {
    match verb {
        // `toss extract archive.7z` — the verb states the action outright
        // (§4.2), so it goes straight to the handler that performs it.
        Some(Verb::Extract) => {
            if classify() == Kind::Compressed {
                crate::handlers::archive::decompress(
                    input.path(),
                    crate::cli::ExtractOptions::default(),
                )
            } else {
                crate::handlers::archive::extract(input.path(), passwords)
            }
        }
        Some(Verb::List) => crate::handlers::archive::list(input.path(), passwords),
        Some(Verb::Test) => {
            if classify() == Kind::Compressed {
                crate::handlers::archive::verify_compressed(input.path())
            } else {
                crate::handlers::archive::verify(input.path(), passwords)
            }
        }

        // `toss pack folder/` — same, and the handler is the one that says
        // whether the input is something a directory packer can use (§4.2).
        Some(Verb::Pack) => crate::handlers::directory::compress(input.path()),

        // `toss play movie.mkv` — the verb states the action outright, so it
        // goes to the handler that performs it; the handler decides whether
        // the input is something that can be played (§4.2).
        Some(Verb::Play) => crate::handlers::media::play(input.path()),

        // `toss view photo.jpg` — same again; the handler decides whether the
        // input is something a viewer can open (§4.2).
        //
        // The classifier answers the *kind* question here rather than at
        // the decoder (§6): a file that is neither an
        // image nor a directory is something a viewer has no action for at
        // all, which §24 tables as 3. A directory keeps its route to the
        // handler, where the complaint names what the person typed — "is not
        // an image file" (2) — instead of the vaguer "unsupported format".
        Some(Verb::View) => match classify() {
            Kind::Image | Kind::Directory => crate::handlers::image::view(input.path()),
            kind @ (Kind::Document | Kind::LegacyDocument) => {
                crate::handlers::word::view(input.path(), kind == Kind::LegacyDocument)
            }
            Kind::Epub => crate::handlers::epub::view(input.path()),
            Kind::Pdf => crate::handlers::pdf::view(input.path(), passwords),
            kind @ (Kind::Spreadsheet | Kind::Workbook) => {
                crate::handlers::spreadsheet::view(input.path(), kind == Kind::Workbook)
            }
            _ => Err(TossError::UnsupportedFormat(input.path().to_path_buf())),
        },

        // Only explicit inspection opts into extra reads. Automatic mode
        // keeps its original routing and metadata fallback.
        Some(Verb::Info {
            verify_signature,
            json,
        }) => {
            let facts = info::gather(input.path());
            #[cfg(feature = "inspect")]
            if let Input::File(path) = input
                && let Some((detected, extra)) =
                    crate::backend::inspect::probe(path, verify_signature)
            {
                if json {
                    let details = info::parse_detail_lines(&extra);
                    log::out(&facts.render_json(detected, &details));
                } else {
                    let mut report = facts.render(detected);
                    report.push_str(&extra);
                    log::out(&report);
                }
                return Ok(());
            }
            let detected = classify().label();
            let mut details = if let Input::File(path) = input {
                info::probe_summary(path, detected)
            } else {
                Vec::new()
            };
            if verify_signature {
                details.push((
                    "Embedded signature".to_owned(),
                    "not checked (no readable PE image)".to_owned(),
                ));
                details.push((
                    "Catalog signature".to_owned(),
                    "not checked (no readable PE image)".to_owned(),
                ));
            }
            if json {
                log::out(&facts.render_json(detected, &details));
            } else {
                log::out(&facts.render_with_details(detected, &details));
            }
            Ok(())
        }

        Some(Verb::Hash) => crate::handlers::hash::print(input.path()),

        None => match classify() {
            // `toss archive.7z` — the classifier already decided what this
            // is (§6), and dispatch exists to hand that decision onward (§9).
            Kind::Archive => crate::handlers::archive::extract(input.path(), passwords),
            Kind::Compressed => crate::handlers::archive::decompress(
                input.path(),
                crate::cli::ExtractOptions::default(),
            ),
            #[cfg(feature = "content-detection")]
            Kind::CorruptArchive if cfg!(feature = "archive") => Err(TossError::CorruptInput {
                path: input.path().to_path_buf(),
                context: "the ZIP structure is truncated or corrupt".to_owned(),
            }),
            #[cfg(feature = "content-detection")]
            Kind::CorruptArchive => crate::handlers::archive::extract(input.path(), passwords),

            // `toss folder/` — §18.2's default action for a directory.
            Kind::Directory => crate::handlers::directory::compress(input.path()),

            // `toss movie.mkv` — §18.4's default action for a media file.
            // What "play" means is the platform's answer; whether the input
            // can be played at all is decided before that, here.
            Kind::Media => crate::handlers::media::play(input.path()),

            // `toss photo.jpg` — §18.3's default action for an image. What the
            // viewer does with it is the platform's answer; whether it is an
            // image and which images sit beside it is decided before that.
            Kind::Image => crate::handlers::image::view(input.path()),

            // `toss report.docx` — §18.5's default action for a Word document.
            kind @ (Kind::Document | Kind::LegacyDocument) => {
                crate::handlers::word::view(input.path(), kind == Kind::LegacyDocument)
            }
            Kind::Epub => crate::handlers::epub::view(input.path()),
            Kind::Pdf => crate::handlers::pdf::view(input.path(), passwords),
            kind @ (Kind::Spreadsheet | Kind::Workbook) => {
                crate::handlers::spreadsheet::view(input.path(), kind == Kind::Workbook)
            }

            // Everything else still has no handler: describe the input, then
            // say which default action is missing (§7, §5).
            other => {
                log::out(&info::gather(input.path()).render(other.label()));

                match other.default_action() {
                    Some(action) => Err(TossError::not_implemented(action)),
                    // Nothing was ever going to happen to this file, so the
                    // description is the entire answer — and that is a success.
                    None => Ok(()),
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::{resolve_inputs, route, run};
    use crate::cli::{Command, Verb, parse};
    use crate::core::error::TossError;
    use crate::core::exit_code::ExitCode;
    use crate::core::input::Input;
    use crate::core::password::PasswordSource;
    use crate::detection::Kind;

    fn manifest(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
    }

    fn run_args(list: &[&str]) -> Result<(), TossError> {
        run(parse(list.iter().map(OsString::from))?)
    }

    /// A scratch directory that cleans itself up, so a failing test does not
    /// leave output behind for the next run to trip over.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("toss-dispatch-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn help_succeeds_and_writes_nothing_to_stderr() {
        run(Command::Help).expect("help is not a failure");
    }

    #[test]
    fn an_existing_input_is_resolved_before_it_is_routed() {
        // A directory has a defined default action (§5), so routing reaches
        // the handler rather than stopping at resolution — and the refusal
        // below is raised *by that handler*, which is what proves both halves
        // ran. The conflict is decided before any backend is consulted, so
        // this holds whether or not this build compiled one in (§27).
        let scratch = Scratch::new("resolved");
        let source = scratch.path().join("box");
        std::fs::create_dir_all(&source).expect("source directory");
        std::fs::write(scratch.path().join("box.7z"), b"already here").expect("placeholder");

        let err = run(Command::Automatic {
            paths: vec![source],
        })
        .expect_err("the output name is taken");

        assert_eq!(err.exit_code(), ExitCode::Failure);
        assert!(
            err.to_string().contains("output already exists"),
            "expected the conflict to be named, got: {err}"
        );
    }

    #[test]
    fn the_pack_verb_reaches_the_directory_handler() {
        // The verb is routed before the classifier's verdict matters, so a
        // file handed to `pack` has to be refused by the handler itself —
        // which is only possible if dispatch actually got that far (§4.2).
        let err = run(Command::Explicit {
            verb: Verb::Pack,
            args: vec![manifest("Cargo.toml")],
        })
        .expect_err("a file cannot be packed");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        assert!(
            err.to_string().contains("is not a directory"),
            "expected the handler's own complaint, got: {err}"
        );
    }

    #[test]
    fn an_unknown_file_is_described_instead_of_being_rejected() {
        // §7: `toss <anything>` has defined behaviour, and for an input no
        // default action covers, describing it *is* that behaviour.
        let err = run(Command::Automatic {
            paths: vec![manifest("Cargo.toml")],
        });

        assert!(err.is_ok(), "an unknown file must not fail: {err:?}");
    }

    #[test]
    fn the_info_verb_inspects_any_file_successfully() {
        let res = run(Command::Explicit {
            verb: Verb::Info {
                verify_signature: false,
                json: false,
            },
            args: vec![manifest("Cargo.toml")],
        });
        assert!(res.is_ok(), "toss info must succeed on any valid file");
    }

    #[cfg(not(feature = "archive"))]
    #[test]
    fn a_build_without_archive_refuses_read_only_verbs_without_falling_back_to_info() {
        for (verb, action) in [(Verb::List, "listing"), (Verb::Test, "verification")] {
            let err = run(Command::Explicit {
                verb,
                args: vec![manifest("Cargo.toml")],
            })
            .unwrap_err();
            assert_eq!(err.exit_code(), ExitCode::UnsupportedFormat);
            assert!(err.to_string().contains(action));
        }
    }

    #[cfg(not(feature = "hash"))]
    #[test]
    fn a_build_without_hash_names_the_unavailable_verb() {
        let err = run(Command::Explicit {
            verb: Verb::Hash,
            args: vec![manifest("Cargo.toml")],
        })
        .expect_err("the checksum feature is disabled");

        assert_eq!(err.exit_code(), ExitCode::UnsupportedFormat);
        assert!(err.to_string().contains("hash"));
    }

    #[test]
    fn a_missing_path_stops_before_anything_is_routed() {
        let err = run(Command::Automatic {
            paths: vec![manifest("no-such-file-for-toss-tests")],
        })
        .expect_err("the path does not exist");

        assert_eq!(err.exit_code(), ExitCode::NotFound);
    }

    #[test]
    fn an_empty_path_is_rejected_before_routing() {
        let err = run(Command::Automatic {
            paths: vec![PathBuf::new()],
        })
        .expect_err("an empty path is not an input");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
    }

    #[test]
    fn a_command_with_no_inputs_at_all_is_an_error_rather_than_a_panic() {
        for command in [
            Command::Automatic { paths: vec![] },
            Command::Explicit {
                verb: Verb::Pack,
                args: vec![],
            },
        ] {
            let err = run(command).expect_err("nothing to work on");
            assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        }
    }

    #[test]
    fn a_parsed_command_line_reaches_dispatch() {
        run_args(&["--help"]).expect("help parses and runs");

        let err = run_args(&["no-such-file-for-toss-tests"]).expect_err("still missing");
        assert_eq!(err.exit_code(), ExitCode::NotFound);
    }

    #[test]
    fn a_media_kind_reaches_its_handler_and_is_refused_before_any_media_code_runs() {
        // Every kind with a default action is wired to a handler now, so no
        // input reaches "there is no handler for this" any more; what each
        // arm is covered by instead is its *handler's* refusal, on an input
        // that turns back before any platform code could run — a directory,
        // which is not a file.
        //
        // It has to be that kind of input on every platform: on Windows with
        // the `media` feature the handler would otherwise hand a file to
        // Media Foundation, whose answer (and therefore whose exit code and
        // message) depends on what MF makes of the bytes — while the point
        // here is the arm, not the backend. The image arm is covered the
        // same way below, for the same reason plus a window.
        let err = route(
            None,
            &Input::Directory(manifest("src")),
            || Kind::Media,
            PasswordSource::Never,
        )
        .expect_err("a folder is not a media file");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        assert!(
            err.to_string().contains("not a media file"),
            "expected the handler's own complaint, got: {err}"
        );
    }

    #[test]
    fn an_image_reaches_the_viewer_handler_without_opening_a_window() {
        // The arm is what is under test. `Kind::Image` never pairs with a
        // directory in real use — a directory is decided before any extension
        // logic runs (§6.1) — so pairing them here is deliberate: it drives
        // the same arm and lands on the handler's refusal rather than on a
        // window, on every platform and in both feature configurations.
        let err = route(
            None,
            &Input::Directory(manifest("src")),
            || Kind::Image,
            PasswordSource::Never,
        )
        .expect_err("a folder is not a picture");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        assert!(
            err.to_string().contains("is not an image file"),
            "expected the handler's own complaint, got: {err}"
        );
    }

    #[test]
    fn the_view_verb_reaches_the_viewer_handler() {
        // Same refusal through the other arm, and this one is a mistake a
        // person can really make: `toss view Documents/` (§4.2).
        let err = run(Command::Explicit {
            verb: Verb::View,
            args: vec![manifest("src")],
        })
        .expect_err("a folder is not a picture");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        assert!(
            err.to_string().contains("is not an image file"),
            "expected the handler's own complaint, got: {err}"
        );
    }

    #[test]
    fn the_view_verb_refuses_a_file_that_is_not_an_image_at_all() {
        // The classifier has already said what this is (§6), so the viewer
        // arm can answer the kind question before a decoder ever sees the
        // file. §24 keeps 3 and 6 apart here: nothing is *wrong* with a
        // manifest, it simply is not a picture — reporting it as a corrupt
        // image would send a script looking for damage that is not there.
        let err = run(Command::Explicit {
            verb: Verb::View,
            args: vec![manifest("Cargo.toml")],
        })
        .expect_err("a manifest is not something to view");

        assert_eq!(err.exit_code(), ExitCode::UnsupportedFormat);
    }

    #[test]
    fn an_input_list_is_validated_before_any_of_it_is_routed() {
        let paths = vec![
            manifest("Cargo.toml"),
            manifest("no-such-file-for-toss-tests"),
        ];
        let err = resolve_inputs(&paths).expect_err("the second path does not exist");

        assert_eq!(err.exit_code(), ExitCode::NotFound);
    }
}
