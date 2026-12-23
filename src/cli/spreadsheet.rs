//! Table-specific options live behind the existing view verb.
use super::{Command, PASSWORD_STDIN, Verb, is_option, password_stdin_command};
use crate::core::error::TossError;
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SheetFormat {
    #[default]
    Auto,
    Csv,
    Json,
}
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SheetOptions {
    pub sheet: Option<String>,
    pub no_header: bool,
    pub header: bool,
    pub delimiter: Option<u8>,
    pub encoding: Option<String>,
    pub format: SheetFormat,
}
pub(super) fn parse_view(args: &[OsString]) -> Result<Command, TossError> {
    let mut paths = Vec::new();
    let mut options = SheetOptions::default();
    let mut configured = false;
    let mut password_stdin = false;
    let mut ended = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if ended {
            paths.push(PathBuf::from(arg));
            i += 1;
            continue;
        }
        if arg == "--" {
            ended = true;
            i += 1;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            return Ok(Command::Help);
        }
        let option = arg.to_str().unwrap_or("");
        match option {
            "--no-header" => {
                if options.header {
                    return Err(TossError::invalid_arguments(
                        "--header conflicts with --no-header",
                    ));
                }
                if options.no_header {
                    return Err(TossError::invalid_arguments("duplicate --no-header"));
                }
                options.no_header = true;
                configured = true;
            }
            "--header" => {
                if options.header || options.no_header {
                    return Err(TossError::invalid_arguments(
                        "duplicate or conflicting header option",
                    ));
                }
                options.header = true;
                configured = true;
            }
            "--sheet" | "--delimiter" | "--format" | "--encoding" => {
                i += 1;
                let value = args.get(i).and_then(|v| v.to_str()).ok_or_else(|| {
                    TossError::invalid_arguments(format!("{option} needs a UTF-8 value"))
                })?;
                match option {
                    "--encoding" => {
                        if options.encoding.is_some() {
                            return Err(TossError::invalid_arguments("duplicate --encoding"));
                        }
                        let value = value.to_ascii_lowercase();
                        if !["auto", "utf-8", "utf-16le", "utf-16be", "gb18030", "gbk"]
                            .contains(&value.as_str())
                        {
                            return Err(TossError::invalid_arguments(
                                "encoding must be auto, utf-8, utf-16le, utf-16be, gb18030 or gbk",
                            ));
                        }
                        options.encoding = Some(value);
                    }
                    "--sheet" => {
                        if options.sheet.is_some() {
                            return Err(TossError::invalid_arguments("duplicate --sheet"));
                        }
                        if value.is_empty() {
                            return Err(TossError::invalid_arguments(
                                "worksheet name must not be empty",
                            ));
                        }
                        options.sheet = Some(value.to_owned());
                    }
                    "--delimiter" => {
                        if options.delimiter.is_some() {
                            return Err(TossError::invalid_arguments("duplicate --delimiter"));
                        }
                        if value.len() != 1
                            || !value.is_ascii()
                            || matches!(value.as_bytes()[0], 0 | b'\n' | b'\r' | b'"')
                        {
                            return Err(TossError::invalid_arguments(
                                "delimiter must be one ASCII byte other than NUL, CR, LF or quote",
                            ));
                        }
                        options.delimiter = Some(value.as_bytes()[0]);
                    }
                    _ => {
                        if options.format != SheetFormat::Auto {
                            return Err(TossError::invalid_arguments("duplicate --format"));
                        }
                        options.format = match value {
                            "csv" => SheetFormat::Csv,
                            "json" => SheetFormat::Json,
                            _ => {
                                return Err(TossError::invalid_arguments(
                                    "format must be csv or json",
                                ));
                            }
                        };
                    }
                }
                configured = true;
            }
            PASSWORD_STDIN => {
                if password_stdin {
                    return Err(TossError::invalid_arguments("duplicate --password-stdin"));
                }
                password_stdin = true;
            }
            _ if is_option(arg) => {
                return Err(TossError::invalid_arguments(format!(
                    "unknown option: {}",
                    arg.to_string_lossy()
                )));
            }
            _ => paths.push(PathBuf::from(arg)),
        }
        i += 1;
    }
    if paths.is_empty() {
        return Err(TossError::invalid_arguments(
            "`view` needs at least one input",
        ));
    }
    if password_stdin {
        if configured {
            return Err(TossError::invalid_arguments(
                "--password-stdin cannot be combined with spreadsheet options",
            ));
        }
        return password_stdin_command(Verb::View, paths);
    }
    if configured {
        if paths.len() != 1 {
            return Err(TossError::invalid_arguments(
                "spreadsheet options require exactly one input file",
            ));
        }
        Ok(Command::Spreadsheet {
            path: paths.remove(0),
            options,
        })
    } else {
        Ok(Command::Explicit {
            verb: Verb::View,
            args: paths,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Command, TossError> {
        parse_view(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }
    #[test]
    fn ordinary_view_and_terminated_option_paths_still_work() {
        assert_eq!(
            parse(&["a.png", "b.docx"]).unwrap(),
            Command::Explicit {
                verb: Verb::View,
                args: vec!["a.png".into(), "b.docx".into()]
            }
        );
        assert_eq!(
            parse(&["--", "--sheet"]).unwrap(),
            Command::Explicit {
                verb: Verb::View,
                args: vec!["--sheet".into()]
            }
        );
    }
    #[test]
    fn options_before_and_after_path_have_one_meaning() {
        let a = parse(&[
            "x.xlsx",
            "--sheet",
            "中文",
            "--no-header",
            "--format",
            "json",
        ])
        .unwrap();
        let b = parse(&[
            "--format",
            "json",
            "--sheet",
            "中文",
            "--no-header",
            "x.xlsx",
        ])
        .unwrap();
        assert_eq!(a, b);
        let Command::Spreadsheet { options, .. } = a else {
            panic!("wrong command")
        };
        assert_eq!(options.sheet.as_deref(), Some("中文"));
        assert!(options.no_header);
        assert_eq!(options.format, SheetFormat::Json);
    }
    #[test]
    fn incomplete_duplicate_invalid_and_multi_input_options_fail() {
        for args in [
            vec!["--sheet"],
            vec!["x.xlsx", "--format", "yaml"],
            vec!["a.csv", "b.csv", "--format", "json"],
            vec!["x.csv", "--delimiter", ";;"],
            vec!["x.csv", "--delimiter", "中"],
            vec!["x.csv", "--delimiter", "\n"],
            vec!["x.csv", "--no-header", "--no-header"],
            vec!["x.csv", "--header", "--header"],
            vec!["x.csv", "--header", "--no-header"],
            vec!["x.csv", "--no-header", "--header"],
            vec!["x.csv", "--sheet", "A", "--sheet", "B"],
            vec!["x.csv", "--format", "csv", "--format", "json"],
            vec!["x.csv", "--unknown"],
            vec!["x.csv", "--encoding"],
            vec!["x.csv", "--encoding", "guess"],
            vec!["x.csv", "--encoding", "utf-8", "--encoding", "gbk"],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn header_mode_is_explicit_and_order_independent() {
        let first = parse(&["--header", "x.xlsx"]).unwrap();
        assert_eq!(first, parse(&["x.xlsx", "--header"]).unwrap());
        let Command::Spreadsheet { options, .. } = first else {
            panic!("wrong command")
        };
        assert!(options.header);
        assert!(!options.no_header);
    }
    #[test]
    fn encoding_option_is_case_insensitive_and_does_not_change_other_options() {
        let Command::Spreadsheet { options, .. } =
            parse(&["x.csv", "--encoding", "UTF-16LE", "--no-header"]).unwrap()
        else {
            panic!("wrong command")
        };
        assert_eq!(options.encoding.as_deref(), Some("utf-16le"));
        assert!(options.no_header);
    }
}
