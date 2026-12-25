//! Text extraction and formatting utilities
//!
//! This module handles extraction of text and formatting information
//! from paragraph and run elements.

use super::super::models::*;
use super::super::wordml;

/// Extract plain text from a paragraph, handling various child elements
pub(crate) fn extract_paragraph_text(para: &wordml::Paragraph) -> String {
    let mut text = String::new();

    for child in &para.children {
        match child {
            wordml::ParagraphChild::Run(run) => {
                text.push_str(&extract_run_text(run));
            }
            wordml::ParagraphChild::Insert(insert) => {
                // Handle insertions (track changes) - simplified approach
                for run in insert {
                    text.push_str(&extract_run_text(run));
                }
            }
        }
    }

    text.trim().to_string()
}

/// Extract text from a run
pub(crate) fn extract_run_text(run: &wordml::Run) -> String {
    let mut text = String::new();

    for child in &run.children {
        match child {
            wordml::RunChild::Text(text_elem) => {
                text.push_str(text_elem);
            }
            wordml::RunChild::Tab => {
                text.push('\t');
            }
            wordml::RunChild::Break => {
                text.push('\n');
            }
            wordml::RunChild::Drawing(_) => {
                text.push_str("[Image]");
            }
        }
    }

    text
}

/// Extract formatting information from a run
pub(crate) fn extract_run_formatting(run: &wordml::Run) -> TextFormatting {
    let mut formatting = TextFormatting::default();

    // Access run properties directly (they're not optional in current API)
    let props = &run.property;
    formatting.bold = props.bold;
    formatting.italic = props.italic;
    formatting.underline = props.underline;
    formatting.strikethrough = props.strike;
    formatting.color = props.color.clone();
    formatting
}

/// Extract numbering information from numbering properties
pub(crate) fn extract_numbering_info(num_pr: &wordml::NumberingProperty) -> Option<NumberingInfo> {
    let num_id = num_pr.id? as i32;
    let level = num_pr.level.map(|level| level as u8).unwrap_or(0);
    Some((num_id, level))
}

/// Reconstruct heading number from Word's numbering system
pub(crate) fn reconstruct_heading_number(num_id: i32, level: u8, heading_level: u8) -> String {
    // This is a simplified reconstruction
    // In a full implementation, we'd need to access the numbering definitions
    // and track the current state across the document
    match (num_id, level, heading_level) {
        // Standard heading numbering schemes
        (_, 0, 1) => "1".to_string(),
        (_, 1, 2) => "1.1".to_string(),
        (_, 2, 3) => "1.1.1".to_string(),
        (_, 3, 4) => "1.1.1.1".to_string(),
        _ => {
            // Fallback based on heading level
            match heading_level {
                1 => "1".to_string(),
                2 => "1.1".to_string(),
                3 => "1.1.1".to_string(),
                _ => "1.1.1.1".to_string(),
            }
        }
    }
}
