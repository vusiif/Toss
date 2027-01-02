//! Word document viewer handler.
//!
//! Handles `.docx` document viewing using vendored doxx (WORD_VIEWER.md §4.C).
//!
//! Automatic mode and `view` verb both route here (§9).
//! TTY: interactive terminal viewer with TerminalGuard.
//! Redirected stdout: clean plain text output without ANSI codes, exits immediately.
//! Missing console on Windows (e.g. explorer drag-and-drop): attaches or allocates console.
//! Zero disk configuration files created, zero history files, no clipboard touches.

use std::path::Path;
#[cfg(all(any(windows, target_os = "linux"), feature = "word-pdf"))]
use std::sync::Arc;

use crate::core::error::TossError;

#[cfg(feature = "word")]
#[path = "word_legacy.rs"]
mod legacy;

/// View `path` as a Word document, or report why it cannot be viewed.
pub fn view(path: &Path, legacy_input: bool) -> Result<(), TossError> {
    if !crate::core::input::metadata(path)?.is_file() {
        return Err(TossError::invalid_arguments(format!(
            "{} is not a document file",
            path.display()
        )));
    }

    #[cfg(not(feature = "word"))]
    {
        let _ = legacy_input;
        Err(TossError::UnsupportedFormat(path.to_path_buf()))
    }

    #[cfg(feature = "word")]
    {
        crate::platform::console::ensure();

        use std::io::IsTerminal;
        let interactive = std::io::stdout().is_terminal();
        let image_options = doxx::document::ImageOptions {
            enabled: true,
            ..doxx::document::ImageOptions::default()
        };

        let document = if legacy_input {
            if interactive {
                legacy::load(path, image_options)?
            } else {
                legacy::load_for_text(path, image_options)?
            }
        } else {
            doxx::document::load_classified_docx(path, image_options, interactive)
                .map_err(|err| translate_doxx_error(err, path))?
        };

        let app_options = doxx::AppOptions {
            color: true,
            images: true,
            ..doxx::AppOptions::default()
        };

        let open_image = |request: &doxx::ui::DocumentImageRequest| {
            crate::platform::image::view(&crate::platform::image::ViewRequest {
                images: request.images.clone(),
                index: request.index,
            })
            .map_err(std::io::Error::other)
        };
        #[cfg(all(any(windows, target_os = "linux"), feature = "word-pdf"))]
        let mut cached_pdf = None;
        #[cfg(all(any(windows, target_os = "linux"), feature = "word-pdf"))]
        let source_metadata =
            std::fs::metadata(path).map_err(|err| TossError::from_io(path, err))?;
        #[cfg(all(any(windows, target_os = "linux"), feature = "word-pdf"))]
        let mut open_pdf = || {
            let current = std::fs::metadata(path)?;
            if current.len() != source_metadata.len()
                || current.modified().ok() != source_metadata.modified().ok()
            {
                return Err(std::io::Error::other(
                    "Document changed; reopen it before previewing PDF",
                ));
            }
            if cached_pdf.is_none() {
                let bytes =
                    crate::backend::word_pdf::convert(path).map_err(std::io::Error::other)?;
                cached_pdf = Some(Arc::new(bytes));
            }
            crate::platform::pdf::view_bytes(Arc::clone(cached_pdf.as_ref().unwrap()), path)
                .map_err(std::io::Error::other)
        };
        #[cfg(all(any(windows, target_os = "linux"), feature = "word-pdf"))]
        let pdf_callback: Option<&mut dyn FnMut() -> std::io::Result<()>> =
            interactive.then_some(&mut open_pdf);
        #[cfg(not(all(any(windows, target_os = "linux"), feature = "word-pdf")))]
        let pdf_callback = None;
        doxx::ui::run_toss_viewer_with_previews(document, &app_options, open_image, pdf_callback)
            .map_err(|err| TossError::from_io(path, err))
    }
}

#[cfg(feature = "word")]
fn translate_doxx_error(err: doxx::document::DocumentError, path: &Path) -> TossError {
    use doxx::document::package::PackageError;

    if let Some(pkg_err) = err.downcast_ref::<PackageError>() {
        let encrypted = || TossError::Encrypted {
            path: path.to_path_buf(),
            context: "encrypted DOCX; password entry is not supported".to_string(),
        };
        return match pkg_err {
            // Word encrypts the whole package into a compound file, not a ZIP.
            PackageError::ZipError(_) if crate::backend::word_cfb::is_encrypted_package(path) => {
                encrypted()
            }
            PackageError::ZipError(msg) => TossError::CorruptInput {
                path: path.to_path_buf(),
                context: msg.clone(),
            },
            PackageError::EncryptedPackage => encrypted(),
            PackageError::PathTraversal(entry) => TossError::CorruptInput {
                path: path.to_path_buf(),
                context: format!("security violation: path traversal entry '{entry}'"),
            },
            PackageError::MissingMainDocument => TossError::CorruptInput {
                path: path.to_path_buf(),
                context: "missing main document part".to_string(),
            },
            PackageError::DuplicateMainDocument(entry) => TossError::CorruptInput {
                path: path.to_path_buf(),
                context: format!("duplicate main document part '{entry}'"),
            },
            // Too large for Toss says nothing about damage.
            PackageError::BudgetExceeded(msg) => TossError::other(format!(
                "{}: resource budget exceeded: {msg}",
                path.display()
            )),
            PackageError::IoError(io_err) => match io_err.kind() {
                std::io::ErrorKind::NotFound => TossError::InputNotFound(path.to_path_buf()),
                std::io::ErrorKind::PermissionDenied => {
                    TossError::PermissionDenied(path.to_path_buf())
                }
                _ => TossError::other(format!("IO error reading package: {io_err}")),
            },
        };
    }

    if let Some(io_err) = err.downcast_ref::<std::io::Error>() {
        return match io_err.kind() {
            std::io::ErrorKind::NotFound => TossError::InputNotFound(path.to_path_buf()),
            std::io::ErrorKind::PermissionDenied => TossError::PermissionDenied(path.to_path_buf()),
            _ => TossError::other(format!("IO error: {io_err}")),
        };
    }

    TossError::CorruptInput {
        path: path.to_path_buf(),
        context: err.to_string(),
    }
}

#[cfg(all(test, feature = "word"))]
#[test]
fn documents_over_a_limit_are_not_reported_as_damaged() {
    use crate::core::exit_code::ExitCode;
    use doxx::document::package::PackageError;

    let path = Path::new("big.docx");
    let error = PackageError::BudgetExceeded("too many entries".into());
    let error = translate_doxx_error(error.into(), path);
    assert_eq!(error.exit_code(), ExitCode::Failure);
    assert!(error.to_string().contains("budget exceeded"));

    let error = PackageError::MissingMainDocument;
    let error = translate_doxx_error(error.into(), path);
    assert_eq!(error.exit_code(), ExitCode::CorruptInput);

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("big.doc");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(crate::backend::word_cfb::MAX_FILE_BYTES + 1)
        .unwrap();
    let error = view(&path, true).unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Failure);
    assert!(error.to_string().contains("64 MiB"));
}
