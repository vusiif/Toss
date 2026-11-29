use std::path::Path;

use crate::core::error::TossError;

#[cfg(feature = "epub")]
pub fn view(path: &Path) -> Result<(), TossError> {
    use std::io::IsTerminal;

    crate::platform::console::ensure();
    let images = std::io::stdout().is_terminal() && cfg!(feature = "image");
    let assets = images
        .then(|| tempfile::Builder::new().prefix("toss-epub-").tempdir())
        .transpose()
        .map_err(TossError::Io)?;
    let book = crate::backend::epub::load(path, assets.as_ref().map(|dir| dir.path()))?;
    let options = doxx::AppOptions {
        color: true,
        images,
        epub: true,
        ..doxx::AppOptions::default()
    };
    doxx::ui::run_toss_viewer_with_images(book, &options, |request| {
        crate::platform::image::view(&crate::platform::image::ViewRequest {
            images: request.images.clone(),
            index: request.index,
        })
        .map_err(std::io::Error::other)
    })
    .map_err(|err| TossError::from_io(path, err))
}

#[cfg(not(feature = "epub"))]
pub fn view(path: &Path) -> Result<(), TossError> {
    Err(TossError::UnsupportedFormat(path.to_path_buf()))
}
