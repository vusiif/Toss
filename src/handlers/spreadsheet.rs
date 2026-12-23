//! Read-only table viewing: terminal UI, or first-sheet CSV on redirected stdout.
#[cfg(feature = "spreadsheet")]
use crate::cli::SheetFormat;
use crate::cli::SheetOptions;
use crate::core::error::TossError;
use std::path::Path;

pub fn view(path: &Path, xlsx: bool) -> Result<(), TossError> {
    view_with_options(path, xlsx, SheetOptions::default())
}
pub fn view_with_options(path: &Path, xlsx: bool, options: SheetOptions) -> Result<(), TossError> {
    #[cfg(not(feature = "spreadsheet"))]
    {
        let _ = (xlsx, options);
        Err(TossError::UnsupportedFormat(path.to_path_buf()))
    }
    #[cfg(feature = "spreadsheet")]
    {
        use std::io::{BufWriter, IsTerminal};
        use toss_sheet::{config::Config, workbook::Workbook};
        if xlsx && options.encoding.is_some() {
            return Err(TossError::invalid_arguments(
                "an encoding applies only to CSV/TSV",
            ));
        }
        if xlsx && options.delimiter.is_some() {
            return Err(TossError::invalid_arguments(
                "a delimiter applies only to CSV/TSV",
            ));
        }
        if options.format == SheetFormat::Auto {
            crate::platform::console::ensure();
        }
        let interactive = options.format == SheetFormat::Auto && std::io::stdout().is_terminal();
        let no_header = options.no_header || (interactive && !options.header);
        let mut workbook = if xlsx {
            Workbook::open_xlsx(path, no_header)
        } else {
            Workbook::open_with_encoding(
                path,
                no_header,
                options.delimiter,
                options.encoding.as_deref(),
            )
        }
        .map_err(|error| {
            use std::io::{Error, ErrorKind};
            if toss_sheet::workbook::is_encrypted(&error) {
                return TossError::Encrypted {
                    path: path.to_path_buf(),
                    context: "encrypted workbook; password entry is not supported".into(),
                };
            }
            match error.downcast_ref::<Error>().map(Error::kind) {
                Some(ErrorKind::NotFound) => TossError::InputNotFound(path.to_path_buf()),
                Some(ErrorKind::PermissionDenied) => {
                    TossError::PermissionDenied(path.to_path_buf())
                }
                _ => TossError::CorruptInput {
                    path: path.to_path_buf(),
                    context: format!("{error:#}"),
                },
            }
        })?;
        let names = workbook.sheet_names();
        let sheet = if let Some(name) = options.sheet {
            if !names.contains(&name) {
                return Err(TossError::invalid_arguments(format!(
                    "worksheet {name:?} not found; available: {names:?}"
                )));
            }
            name
        } else {
            names
                .into_iter()
                .next()
                .ok_or_else(|| TossError::CorruptInput {
                    path: path.to_path_buf(),
                    context: "workbook has no sheets".into(),
                })?
        };
        if let Some(warning) = workbook.csv_warning() {
            eprintln!("Warning: {warning}");
        }
        if interactive {
            toss_sheet::tui::run_tui(workbook, &sheet, &Config::default(), true)
                .map_err(|error| TossError::other(format!("spreadsheet viewer failed: {error:#}")))
        } else {
            let data =
                workbook
                    .load_sheet_lazy(&sheet)
                    .map_err(|error| TossError::CorruptInput {
                        path: path.to_path_buf(),
                        context: format!("{error:#}"),
                    })?;
            drop(workbook);
            let result = match options.format {
                SheetFormat::Json => {
                    let stdout = BufWriter::with_capacity(64 * 1024, std::io::stdout().lock());
                    toss_sheet::export::json_parsed(stdout, &data, &sheet)
                }
                SheetFormat::Auto | SheetFormat::Csv => {
                    toss_sheet::export::csv_parsed(std::io::stdout().lock(), &data)
                }
            };
            result.map_err(|error| {
                TossError::other(format!("cannot write spreadsheet output: {error:#}"))
            })
        }
    }
}
