//! Read-only PDF page viewing; platform capabilities own the window.

use std::path::Path;

use crate::core::error::TossError;
use crate::core::password::PasswordSource;

pub fn view(path: &Path, passwords: PasswordSource) -> Result<(), TossError> {
    let metadata = std::fs::metadata(path).map_err(|err| TossError::from_io(path, err))?;
    if !metadata.is_file() {
        return Err(TossError::invalid_arguments(format!(
            "{} is not a PDF file",
            path.display()
        )));
    }
    #[cfg(not(feature = "pdf"))]
    {
        let _ = passwords;
        Err(TossError::not_implemented("PDF viewing on this build"))
    }
    #[cfg(feature = "pdf")]
    {
        use crate::backend::pdf::Document;

        let document =
            super::password::with_password(passwords, |password| Document::open(path, password))?;
        crate::platform::pdf::view(document)
    }
}
