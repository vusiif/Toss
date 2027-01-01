//! Command-line surface.
//!
//! Two levels, exactly as the CLI model defines them (§4): `toss <path>` asks
//! Toss to work out the safest useful action, and `toss <verb> ...` states the
//! intent outright. Arguments beginning with `-` are read as options so that
//! flags can be added later without re-deciding what a path looks like (§4.3).
//!
//! Paths are carried as `OsString`/`PathBuf` end to end (§22). The only place
//! a conversion to `str` happens is on verbs and options, which are ASCII words
//! by definition — never on a path.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::PathBuf;

use crate::core::error::TossError;

mod spreadsheet;
#[cfg(feature = "spreadsheet")]
pub use spreadsheet::SheetFormat;
pub use spreadsheet::SheetOptions;

/// An explicit verb from the CLI model (§4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Extract,
    List,
    Test,
    Pack,
    Play,
    View,
    Info { verify_signature: bool, json: bool },
    Hash,
}

impl Verb {
    /// Every verb Toss recognises, in the order `--help` lists them.
    pub const ALL: [Verb; 8] = [
        Verb::Extract,
        Verb::List,
        Verb::Test,
        Verb::Pack,
        Verb::Play,
        Verb::View,
        Verb::Info {
            verify_signature: false,
            json: false,
        },
        Verb::Hash,
    ];

    /// Read a verb out of the leading argument, if that is what it is.
    pub fn from_os_str(value: &OsStr) -> Option<Self> {
        value.to_str().and_then(Self::from_str)
    }

    fn from_str(value: &str) -> Option<Self> {
        match value {
            "extract" => Some(Self::Extract),
            "list" => Some(Self::List),
            "test" => Some(Self::Test),
            "pack" => Some(Self::Pack),
            "play" => Some(Self::Play),
            "view" => Some(Self::View),
            "info" => Some(Self::Info {
                verify_signature: false,
                json: false,
            }),
            "hash" => Some(Self::Hash),
            _ => None,
        }
    }

    /// The spelling that appears on the command line and in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Extract => "extract",
            Self::List => "list",
            Self::Test => "test",
            Self::Pack => "pack",
            Self::Play => "play",
            Self::View => "view",
            Self::Info { .. } => "info",
            Self::Hash => "hash",
        }
    }

    const fn description(self) -> &'static str {
        match self {
            Self::Extract => "unpack an archive",
            Self::List => "list archive members without extracting",
            Self::Test => "read archive contents and check available checksums without extracting",
            Self::Pack => "compress a directory",
            Self::Play => "play a video or audio file",
            Self::View => "open an image, document, PDF or spreadsheet",
            Self::Info { .. } => "inspect a file",
            Self::Hash => "print SHA-256 for each file",
        }
    }
}

/// What the command line asked Toss to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `toss --help`
    Help,
    /// `toss --version`
    Version,
    Spreadsheet {
        path: PathBuf,
        options: SheetOptions,
    },
    Extract {
        paths: Vec<PathBuf>,
        options: ExtractOptions,
    },
    List {
        paths: Vec<PathBuf>,
        options: ListOptions,
    },
    Hash {
        paths: Vec<PathBuf>,
        options: HashOptions,
    },
    /// `toss list|test|view --password-stdin <path>`
    PasswordStdin { verb: Verb, path: PathBuf },
    Split {
        source: PathBuf,
        part_bytes: u64,
        destination: PathBuf,
    },
    Join {
        manifest: PathBuf,
        destination: PathBuf,
    },
    /// `toss <path> ...` — Toss decides.
    Automatic { paths: Vec<PathBuf> },
    /// `toss <verb> <path> ...` — the caller decides.
    Explicit { verb: Verb, args: Vec<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExtractOptions {
    pub limits: crate::backend::archive::budget::ExtractionLimits,
    pub accept_space_risk: bool,
    pub reserve_bytes: u64,
    pub password_stdin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListOptions {
    pub json: bool,
    pub filter: Option<String>,
    pub password_stdin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HashOptions {
    pub sha256: bool,
    pub sha1: bool,
    pub crc32: bool,
}

impl HashOptions {
    /// No explicit algorithm flags were passed: default bare SHA-256 output.
    pub const fn is_default(self) -> bool {
        !self.sha256 && !self.sha1 && !self.crc32
    }
}

/// Read a command line. `args` must already exclude the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, TossError> {
    let args: Vec<OsString> = args.into_iter().collect();

    if args.is_empty() {
        return Err(TossError::invalid_arguments("no input given"));
    }

    // Only the leading argument: after a verb or a path it stays an error.
    if args[0] == "--version" || args[0] == "-V" {
        if args.len() > 1 {
            return Err(TossError::invalid_arguments(format!(
                "{} takes no other arguments",
                args[0].to_string_lossy()
            )));
        }
        return Ok(Command::Version);
    }

    if args.first().is_some_and(|arg| arg == "view") {
        return spreadsheet::parse_view(&args[1..]);
    }

    if args.first().is_some_and(|arg| arg == "extract") {
        return parse_extract(&args[1..]);
    }

    if args.first().is_some_and(|arg| arg == "list") {
        return parse_list(&args[1..]);
    }

    if args.first().is_some_and(|arg| arg == "hash") {
        return parse_hash(&args[1..]);
    }

    if args.first().is_some_and(|arg| arg == "info") {
        return parse_info(&args[1..]);
    }

    let allow_verb = args[0] != "--";
    let mut password_stdin = false;
    let mut positionals: Vec<OsString> = Vec::new();
    let mut options_ended = false;

    for arg in args {
        if options_ended {
            positionals.push(arg);
            continue;
        }
        if arg == "--" {
            options_ended = true;
            continue;
        }
        if is_option(&arg) {
            if arg == "--help" || arg == "-h" {
                return Ok(Command::Help);
            }
            if arg == PASSWORD_STDIN
                && positionals
                    .first()
                    .is_some_and(|v| v == "list" || v == "test")
            {
                if password_stdin {
                    return Err(TossError::invalid_arguments("duplicate --password-stdin"));
                }
                password_stdin = true;
                continue;
            }
            return Err(TossError::invalid_arguments(format!(
                "unknown option: {}",
                arg.to_string_lossy()
            )));
        }
        positionals.push(arg);
    }

    let Some(leading) = positionals.first() else {
        return Err(TossError::invalid_arguments("no input given"));
    };
    if !allow_verb {
        return Ok(Command::Automatic {
            paths: to_paths(&positionals),
        });
    }

    if leading == "split" {
        let [source, size, destination] = &positionals[1..] else {
            return Err(TossError::invalid_arguments(
                "usage: toss split <input> <part-bytes> <output-directory>",
            ));
        };
        let part_bytes = size
            .to_str()
            .and_then(|value| value.parse().ok())
            .filter(|&bytes| bytes > 0)
            .ok_or_else(|| {
                TossError::invalid_arguments("part size must be positive decimal bytes")
            })?;
        return Ok(Command::Split {
            source: PathBuf::from(source),
            part_bytes,
            destination: PathBuf::from(destination),
        });
    }
    if leading == "join" {
        let [manifest, destination] = &positionals[1..] else {
            return Err(TossError::invalid_arguments(
                "usage: toss join <manifest> <output-file>",
            ));
        };
        return Ok(Command::Join {
            manifest: PathBuf::from(manifest),
            destination: PathBuf::from(destination),
        });
    }

    let Some(verb) = Verb::from_os_str(leading) else {
        return Ok(Command::Automatic {
            paths: to_paths(&positionals),
        });
    };

    let inputs = to_paths(&positionals[1..]);
    if inputs.is_empty() {
        return Err(TossError::invalid_arguments(format!(
            "`{}` needs at least one input",
            verb.as_str()
        )));
    }
    if password_stdin {
        return password_stdin_command(verb, inputs);
    }

    Ok(Command::Explicit { verb, args: inputs })
}

const PASSWORD_STDIN: &str = "--password-stdin";

/// One line of input can only serve one file, so more is a mistake.
fn password_stdin_command(verb: Verb, mut paths: Vec<PathBuf>) -> Result<Command, TossError> {
    if paths.len() != 1 {
        return Err(TossError::invalid_arguments(
            "--password-stdin requires exactly one input file",
        ));
    }
    Ok(Command::PasswordStdin {
        verb,
        path: paths.remove(0),
    })
}

/// An argument that starts with `-` but is not simply `-`.
fn is_option(arg: &OsStr) -> bool {
    let Some(text) = arg.to_str() else {
        // Not valid UTF-8, so it cannot be one of our ASCII options; it can
        // only be a path, and must be read as one (§22).
        return false;
    };

    text.starts_with('-') && text.len() > 1
}

fn to_paths(values: &[OsString]) -> Vec<PathBuf> {
    // Deliberately no validation here: an empty or unreadable path is an
    // input problem, and the input resolver reports it with exit code 2 or 4.
    values.iter().map(PathBuf::from).collect()
}

const USAGE_HEAD: &str = "\
Toss - drop a file on it, Toss figures out what to do

Usage:
  toss <path> ...         choose the safest useful default action
  toss <verb> <path> ...  do exactly that

Verbs:
";

const USAGE_TAIL: &str = "
Options:
  -h, --help     show this help
  -V, --version  print the Toss version
  --             treat every following argument as a path

Extraction options (after extract; sizes are decimal bytes):
  --max-total-bytes N   total output cap (default 64 GiB)
  --max-file-bytes N    single-file cap (default 32 GiB)
  --max-entries N       member cap including directories/skips (default 100000)
  --reserve-bytes N     additional free-space reserve (trial default 0)
  --accept-space-risk  accept uncertain/insufficient space estimates; caps remain

Listing options (after list):
  --json               write archive members as JSON
  --filter TEXT        only show members whose path contains TEXT

Info options (after info):
  --json               write file facts and format summary as JSON

Hash options (after hash; default prints bare SHA-256):
  --sha256             include labelled sha256:<hex>
  --sha1               include labelled sha1:<hex>
  --crc32              include labelled crc32:<hex>

Passwords (encrypted ZIP, 7z, RAR and PDF; Toss asks when it runs in a terminal):
  --password-stdin     after extract, list, test or view: read the password
                       from the first line of standard input, for one file

File parts:
  split <input> <part-bytes> <output-directory>  split into checksummed parts
  join <manifest> <output-file>                  verify and join parts

Spreadsheet options (after view; options require exactly one table file):
  --sheet NAME        select a worksheet by its exact name
  --header            explicitly use the first row as a fixed table header
  --no-header         keep the first row as data (interactive default)
  --encoding NAME     CSV/TSV: auto, utf-8, utf-16le, utf-16be, gb18030 or gbk
  --delimiter CHAR    one ASCII delimiter, CSV/TSV only
  --format csv|json   write data to stdout, even when attached to a terminal

Not every verb has an implementation yet; Toss reports which ones are missing.
";

/// One line for `--version`, on stdout.
pub const VERSION: &str = concat!("toss ", env!("CARGO_PKG_VERSION"));

/// The full help text. Written to stdout for `--help` (§25).
pub fn usage() -> String {
    fmt::from_fn(|f| {
        f.write_str(USAGE_HEAD)?;
        for verb in Verb::ALL {
            writeln!(f, "  {:<8} {}", verb.as_str(), verb.description())?;
        }
        if cfg!(feature = "inspect") {
            writeln!(f, "\n  info --verify-signature <path> ...  check PE and MSI signatures offline (Windows only)")?;
        }
        if cfg!(feature = "text-reader") {
            writeln!(f, "  view <text-file>  read one log, JSON, Markdown, INI, source or other text file in an interactive terminal")?;
        }
        f.write_str(USAGE_TAIL)
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::{Command, Verb, parse, usage};
    use crate::core::error::TossError;
    use crate::core::exit_code::ExitCode;
    use crate::core::input::resolve;

    fn parse_args(list: &[&str]) -> Result<Command, TossError> {
        parse(list.iter().map(OsString::from))
    }

    fn automatic(list: &[&str]) -> Vec<PathBuf> {
        match parse_args(list).expect("parses as a command") {
            Command::Automatic { paths } => paths,
            other => panic!("expected automatic mode, got {other:?}"),
        }
    }

    #[test]
    fn no_arguments_is_an_invalid_command_line() {
        let err = parse(std::iter::empty::<OsString>()).expect_err("nothing to do");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
    }

    #[test]
    fn help_is_recognised_in_both_spellings() {
        for flag in ["-h", "--help"] {
            assert_eq!(parse_args(&[flag]).expect("help parses"), Command::Help);
        }
    }

    #[test]
    fn version_is_only_a_leading_argument_on_its_own() {
        for flag in ["-V", "--version"] {
            assert_eq!(parse_args(&[flag]).unwrap(), Command::Version);
            assert_eq!(automatic(&["--", flag]), vec![PathBuf::from(flag)]);
            for args in [
                [flag, "a.jpg"],
                ["a.jpg", flag],
                ["info", flag],
                ["view", flag],
            ] {
                let err = parse_args(&args).unwrap_err();
                assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
            }
        }
        assert!(usage().contains("-V, --version"));
    }

    #[test]
    fn signature_verification_is_explicit_and_scoped_to_info() {
        let flag = "--verify-signature";
        assert!(parse_args(&[flag, "a"]).is_err());
        assert!(parse_args(&["hash", flag, "a"]).is_err());
        assert!(parse_args(&["info", flag]).is_err());
        assert!(parse_args(&["info", flag, flag, "a"]).is_err());
        assert_eq!(
            parse_args(&["info", "--", flag]).unwrap(),
            Command::Explicit {
                verb: Verb::Info {
                    verify_signature: false,
                    json: false,
                },
                args: vec![PathBuf::from(flag)]
            }
        );
        let parsed = parse_args(&["info", flag, "a", "--", "-b"]);
        if cfg!(feature = "inspect") {
            assert_eq!(
                parsed.unwrap(),
                Command::Explicit {
                    verb: Verb::Info {
                        verify_signature: true,
                        json: false,
                    },
                    args: vec!["a".into(), "-b".into()]
                }
            );
        } else {
            assert!(parsed.is_err());
        }
        assert_eq!(usage().contains(flag), cfg!(feature = "inspect"));
    }

    #[test]
    fn info_json_flag_is_scoped_to_info_and_rejects_duplicates() {
        assert_eq!(
            parse_args(&["info", "--json", "a.png", "b.pdf"]).unwrap(),
            Command::Explicit {
                verb: Verb::Info {
                    verify_signature: false,
                    json: true,
                },
                args: vec!["a.png".into(), "b.pdf".into()],
            }
        );
        assert_eq!(
            parse_args(&["info", "--", "--json"]).unwrap(),
            Command::Explicit {
                verb: Verb::Info {
                    verify_signature: false,
                    json: false,
                },
                args: vec!["--json".into()],
            }
        );
        assert!(parse_args(&["info", "--json"]).is_err());
        assert!(parse_args(&["info", "--json", "--json", "a.png"]).is_err());
        assert!(parse_args(&["info", "--bogus", "a.png"]).is_err());
        if cfg!(feature = "inspect") {
            assert_eq!(
                parse_args(&["info", "--json", "--verify-signature", "a.exe"]).unwrap(),
                Command::Explicit {
                    verb: Verb::Info {
                        verify_signature: true,
                        json: true,
                    },
                    args: vec!["a.exe".into()],
                }
            );
        }
    }

    #[test]
    fn an_unknown_option_is_rejected_rather_than_read_as_a_path() {
        let err = parse_args(&["--json"]).expect_err("not implemented");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        assert!(err.to_string().contains("--json"));
    }

    #[test]
    fn a_single_path_enters_automatic_mode() {
        assert_eq!(automatic(&["photo.jpg"]), vec![PathBuf::from("photo.jpg")]);
    }

    #[test]
    fn a_leading_verb_enters_explicit_mode() {
        assert_eq!(
            parse_args(&["extract", "archive.7z"]).expect("parses"),
            Command::Explicit {
                verb: Verb::Extract,
                args: vec![PathBuf::from("archive.7z")],
            }
        );
    }

    #[test]
    fn a_verb_alone_is_not_a_complete_command() {
        let err = parse_args(&["pack"]).expect_err("pack needs an input");

        assert_eq!(err.exit_code(), ExitCode::InvalidArguments);
        assert!(err.to_string().contains("pack"));
    }

    #[test]
    fn spaces_unicode_emoji_long_absolute_and_unc_paths_all_survive() {
        let long = format!("nested/{}/file.txt", "deep/".repeat(60));

        let cases = [
            "a file with spaces.jpg".to_owned(),
            "中文目录/测试 图片 😊.png".to_owned(),
            "/home/张三/文档/report.pdf".to_owned(),
            r"C:\Users\张三\Desktop\照片 001.bmp".to_owned(),
            r"\\server\share\目录\file.zip".to_owned(),
            long,
            "./relative/../toward/file.mkv".to_owned(),
        ];

        for case in cases {
            assert_eq!(
                automatic(&[case.as_str()]),
                vec![PathBuf::from(case.as_str())]
            );
        }
    }

    #[test]
    fn double_dash_protects_paths_that_look_like_options() {
        assert_eq!(automatic(&["--", "--help"]), vec![PathBuf::from("--help")]);
        assert_eq!(automatic(&["--", "-h"]), vec![PathBuf::from("-h")]);
        assert_eq!(automatic(&["--", "list"]), vec![PathBuf::from("list")]);
        assert_eq!(automatic(&["--", "test"]), vec![PathBuf::from("test")]);
    }

    #[test]
    fn a_lone_dash_is_a_path_not_an_option() {
        assert_eq!(automatic(&["-"]), vec![PathBuf::from("-")]);
    }

    #[test]
    fn several_paths_are_all_kept() {
        assert_eq!(
            automatic(&["a.jpg", "b.jpg", "c.jpg"]),
            vec![
                PathBuf::from("a.jpg"),
                PathBuf::from("b.jpg"),
                PathBuf::from("c.jpg"),
            ]
        );
    }

    #[test]
    fn help_lists_every_verb() {
        let text = usage();

        for verb in Verb::ALL {
            assert!(text.contains(verb.as_str()), "help omits {}", verb.as_str());
        }
        assert!(text.contains("-h, --help"));
        assert!(text.contains("toss <path>"));
    }

    /// Build an argument that starts with `-` but is not valid UTF-8.
    ///
    /// Each platform needs its own constructor, so the `cfg` sits here in
    /// test code: everything under test stays portable, and a binary-only
    /// crate cannot be reached from an integration test, so this is the only
    /// door the check fits through (§12, §22).
    #[cfg(unix)]
    fn dash_but_not_utf8() -> OsString {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![b'-', 0xff])
    }

    #[cfg(windows)]
    fn dash_but_not_utf8() -> OsString {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0x2d, 0xd800])
    }

    #[test]
    fn a_path_that_is_not_valid_utf8_is_never_read_as_an_option() {
        let arg = dash_but_not_utf8();
        assert!(
            arg.to_str().is_none(),
            "the fixture must not be valid UTF-8"
        );

        let command = parse([arg.clone()]).expect("a non-UTF-8 argument is still a command");
        let paths = match command {
            Command::Automatic { paths } => paths,
            other => panic!("expected automatic mode, got {other:?}"),
        };
        assert_eq!(paths, vec![PathBuf::from(&arg)]);

        let err = resolve(Path::new(&arg)).expect_err("this path does not exist");
        assert_eq!(err.exit_code(), ExitCode::NotFound);
    }
}

fn parse_extract(args: &[OsString]) -> Result<Command, TossError> {
    let mut options = ExtractOptions::default();
    let mut paths = Vec::new();
    let mut index = 0;
    let mut ended = false;
    let mut configured = false;
    let mut seen = std::collections::HashSet::new();
    while let Some(arg) = args.get(index) {
        index += 1;
        if ended {
            paths.push(PathBuf::from(arg));
            continue;
        }
        if arg == "--" {
            ended = true;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        if !is_option(arg) {
            paths.push(PathBuf::from(arg));
            continue;
        }
        let name = arg.to_str().unwrap_or_default();
        if !seen.insert(name) {
            return Err(TossError::invalid_arguments(format!(
                "duplicate option: {name}"
            )));
        }
        configured = true;
        if name == "--accept-space-risk" {
            options.accept_space_risk = true;
            continue;
        }
        if name == PASSWORD_STDIN {
            options.password_stdin = true;
            continue;
        }
        let destination = match name {
            "--max-total-bytes" => &mut options.limits.total_bytes,
            "--max-file-bytes" => &mut options.limits.file_bytes,
            "--max-entries" => &mut options.limits.entries,
            "--reserve-bytes" => &mut options.reserve_bytes,
            _ => {
                return Err(TossError::invalid_arguments(format!(
                    "unknown option: {name}"
                )));
            }
        };
        let value = args
            .get(index)
            .and_then(|a| a.to_str())
            .and_then(|a| a.parse::<u64>().ok())
            .filter(|&n| n > 0 || name == "--reserve-bytes")
            .ok_or_else(|| {
                TossError::invalid_arguments(format!(
                    "{name} requires a decimal integer (positive for hard limits)"
                ))
            })?;
        *destination = value;
        index += 1;
    }
    if paths.is_empty() {
        return Err(TossError::invalid_arguments(
            "`extract` needs at least one input",
        ));
    }
    if options.password_stdin && paths.len() != 1 {
        return Err(TossError::invalid_arguments(
            "--password-stdin requires exactly one input file",
        ));
    }
    if configured {
        Ok(Command::Extract { paths, options })
    } else {
        Ok(Command::Explicit {
            verb: Verb::Extract,
            args: paths,
        })
    }
}

fn parse_list(args: &[OsString]) -> Result<Command, TossError> {
    let mut options = ListOptions::default();
    let mut paths = Vec::new();
    let mut index = 0;
    let mut ended = false;
    let mut has_list_flags = false;
    let mut seen = std::collections::HashSet::new();
    while let Some(arg) = args.get(index) {
        index += 1;
        if ended {
            paths.push(PathBuf::from(arg));
            continue;
        }
        if arg == "--" {
            ended = true;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        if !is_option(arg) {
            paths.push(PathBuf::from(arg));
            continue;
        }
        let name = arg.to_str().unwrap_or_default();
        if !seen.insert(name) {
            return Err(TossError::invalid_arguments(format!(
                "duplicate option: {name}"
            )));
        }
        match name {
            "--json" => {
                options.json = true;
                has_list_flags = true;
            }
            "--filter" => {
                let value = args
                    .get(index)
                    .and_then(|a| a.to_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        TossError::invalid_arguments("--filter requires a non-empty substring")
                    })?;
                options.filter = Some(value.to_owned());
                has_list_flags = true;
                index += 1;
            }
            PASSWORD_STDIN => {
                options.password_stdin = true;
            }
            _ => {
                return Err(TossError::invalid_arguments(format!(
                    "unknown option: {name}"
                )));
            }
        }
    }
    if paths.is_empty() {
        return Err(TossError::invalid_arguments(
            "`list` needs at least one input",
        ));
    }
    if options.password_stdin && paths.len() != 1 {
        return Err(TossError::invalid_arguments(
            "--password-stdin requires exactly one input file",
        ));
    }
    if has_list_flags {
        Ok(Command::List { paths, options })
    } else if options.password_stdin {
        password_stdin_command(Verb::List, paths)
    } else {
        Ok(Command::Explicit {
            verb: Verb::List,
            args: paths,
        })
    }
}

fn parse_hash(args: &[OsString]) -> Result<Command, TossError> {
    let mut options = HashOptions::default();
    let mut paths = Vec::new();
    let mut ended = false;
    let mut seen = std::collections::HashSet::new();
    for arg in args {
        if ended {
            paths.push(PathBuf::from(arg));
            continue;
        }
        if arg == "--" {
            ended = true;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        if !is_option(arg) {
            paths.push(PathBuf::from(arg));
            continue;
        }
        let name = arg.to_str().unwrap_or_default();
        if !seen.insert(name) {
            return Err(TossError::invalid_arguments(format!(
                "duplicate option: {name}"
            )));
        }
        match name {
            "--sha256" => options.sha256 = true,
            "--sha1" => options.sha1 = true,
            "--crc32" => options.crc32 = true,
            _ => {
                return Err(TossError::invalid_arguments(format!(
                    "unknown option: {name}"
                )));
            }
        }
    }
    if paths.is_empty() {
        return Err(TossError::invalid_arguments(
            "`hash` needs at least one input",
        ));
    }
    if options.is_default() {
        Ok(Command::Explicit {
            verb: Verb::Hash,
            args: paths,
        })
    } else {
        Ok(Command::Hash { paths, options })
    }
}

fn parse_info(args: &[OsString]) -> Result<Command, TossError> {
    let mut verify_signature = false;
    let mut json = false;
    let mut paths = Vec::new();
    let mut ended = false;
    for arg in args {
        if ended {
            paths.push(PathBuf::from(arg));
            continue;
        }
        if arg == "--" {
            ended = true;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        if !is_option(arg) {
            paths.push(PathBuf::from(arg));
            continue;
        }
        let name = arg.to_str().unwrap_or_default();
        match name {
            "--json" => {
                if json {
                    return Err(TossError::invalid_arguments("duplicate --json"));
                }
                json = true;
            }
            "--verify-signature" => {
                if !cfg!(feature = "inspect") {
                    return Err(TossError::invalid_arguments(
                        "--verify-signature requires the inspect feature",
                    ));
                }
                if verify_signature {
                    return Err(TossError::invalid_arguments("duplicate --verify-signature"));
                }
                verify_signature = true;
            }
            _ => {
                return Err(TossError::invalid_arguments(format!(
                    "unknown option: {name}"
                )));
            }
        }
    }
    if paths.is_empty() {
        return Err(TossError::invalid_arguments(
            "`info` needs at least one input",
        ));
    }
    Ok(Command::Explicit {
        verb: Verb::Info {
            verify_signature,
            json,
        },
        args: paths,
    })
}

#[cfg(test)]
mod extraction_options_tests {
    use super::*;
    #[test]
    fn limits_require_explicit_valid_values_and_risk_acceptance_does_not_disable_them() {
        let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));
        let Command::Extract { paths, options } = parse_args(&[
            "extract",
            "--max-total-bytes",
            "12",
            "--max-file-bytes",
            "8",
            "--max-entries",
            "3",
            "--accept-space-risk",
            "sample.zip",
        ])
        .unwrap() else {
            panic!("extraction options");
        };
        assert_eq!(paths, [PathBuf::from("sample.zip")]);
        assert_eq!(
            options.limits,
            crate::backend::archive::budget::ExtractionLimits {
                total_bytes: 12,
                file_bytes: 8,
                entries: 3
            }
        );
        assert!(options.accept_space_risk);
        for args in [
            vec!["extract", "--max-entries", "0", "x.zip"],
            vec!["extract", "--max-total-bytes", "-1", "x.zip"],
            vec!["extract", "--max-file-bytes"],
            vec![
                "extract",
                "--max-entries",
                "2",
                "--max-entries",
                "3",
                "x.zip",
            ],
        ] {
            assert!(parse_args(&args).is_err());
        }
    }

    #[test]
    fn list_and_hash_options_parse_and_reject_invalid_combinations() {
        let parse_args = |args: &[&str]| parse(args.iter().map(OsString::from));

        let Command::List { paths, options } =
            parse_args(&["list", "--json", "--filter", ".txt", "a.zip"]).unwrap()
        else {
            panic!("expected Command::List");
        };
        assert_eq!(paths, [PathBuf::from("a.zip")]);
        assert!(options.json);
        assert_eq!(options.filter.as_deref(), Some(".txt"));
        assert!(!options.password_stdin);

        let Command::Hash { paths, options } =
            parse_args(&["hash", "--sha1", "--crc32", "a.bin", "b.bin"]).unwrap()
        else {
            panic!("expected Command::Hash");
        };
        assert_eq!(paths, [PathBuf::from("a.bin"), PathBuf::from("b.bin")]);
        assert!(!options.sha256 && options.sha1 && options.crc32);

        assert_eq!(
            parse_args(&["hash", "a.bin"]).unwrap(),
            Command::Explicit {
                verb: Verb::Hash,
                args: vec![PathBuf::from("a.bin")],
            }
        );

        for bad in [
            vec!["list", "--json", "--json", "a.zip"],
            vec!["list", "--filter", "", "a.zip"],
            vec!["list", "--filter"],
            vec!["list", "--json", "--password-stdin", "a.zip", "b.zip"],
            vec!["hash", "--sha1", "--sha1", "a.bin"],
            vec!["hash", "--md5", "a.bin"],
            vec!["hash", "--crc32"],
        ] {
            assert!(parse_args(&bad).is_err(), "should fail: {bad:?}");
        }
    }
}
