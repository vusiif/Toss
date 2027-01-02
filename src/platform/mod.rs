//! Platform-specific code.
//!
//! This is one of the few places `#[cfg(target_os = ...)]` may appear (§12),
//! alongside `backend/` and the bootstrap. If platform conditionals start
//! showing up in `core/`, `handlers/`, `dispatch/` or `detection/`, the
//! abstraction boundary is wrong and needs rethinking rather than more `cfg`.
//!
//! The architectural invariant this module exists to protect (§10): removing
//! the entire Windows backend must never make the platform-independent core
//! impossible to compile. CI checks that by building on Linux as well.
//!
//! Phases 6 through 8 fill this module.

pub mod image;
#[cfg(feature = "pdf")]
pub(crate) mod limits;
pub mod media;
pub mod pdf;
pub mod portable;

#[cfg(feature = "image")]
pub(crate) mod raster;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(any(feature = "archive", feature = "file-parts"))]
pub mod archive_fs;

pub mod console;

#[cfg(any(feature = "archive", feature = "pdf"))]
pub mod password;

#[cfg(feature = "inspect")]
pub(crate) mod signature;
