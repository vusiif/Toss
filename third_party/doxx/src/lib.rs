//! doxx: Terminal document viewer for .docx files
//!
//! This library provides functionality for parsing Microsoft Word documents
//! and displaying them in terminal environments with rich formatting support.

pub mod document;
pub mod equation;
pub mod image_budget;
pub mod image_extractor;
pub mod keymap;
pub mod picker;
pub mod ui;
pub mod widgets;

pub use image_budget::{ImageBudgetPolicy, ImageBudgetTracker, ImageRejectionReason};

// Re-export commonly used types
pub use crossterm;
pub use document::{Document, DocumentElement};
pub use equation::Equation;
pub use image;
pub use image_extractor::ImageExtractor;
pub use ratatui;
pub use tempfile;
pub use ui::{print_document_plain, App, AppOptions, TerminalGuard, ViewMode};
pub use zip;
