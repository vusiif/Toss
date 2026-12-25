//! File I/O operations and validation
//!
//! This module handles file validation.

use anyhow::{bail, Result};
use std::path::Path;

/// Validates that the file is a legitimate .docx file
pub(crate) fn validate_docx_file(
    file_path: &Path,
    images: bool,
) -> Result<crate::document::package::DocxPackage> {
    // Check file extension (case-insensitive)
    let extension = file_path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");

    if !extension.eq_ignore_ascii_case("docx") {
        bail!(
            "Invalid file format. Expected .docx file, got .{}\n\
            Note: doxx only supports Word .docx files (not .doc, .xlsx, .zip, etc.)",
            extension
        );
    }

    // Full validation using bounded PackageReader
    Ok(crate::document::package::DocxPackage::open_for_document(
        file_path, images,
    )?)
}
