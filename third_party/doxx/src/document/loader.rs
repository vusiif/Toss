//! Document loading and orchestration
//!
//! This module contains the main `load_document()` function that orchestrates
//! the entire document parsing process, coordinating all the specialized parsing
//! modules to transform a DOCX file into our internal Document representation.

use anyhow::Result;
use std::borrow::Cow;
use std::path::Path;

// Import types from the models module
use super::models::*;
use super::wordml;
// Import I/O functions
use super::io::validate_docx_file;
// Import cleanup functions
use super::cleanup::{clean_word_list_markers, estimate_page_count};
// Import numbering management
use super::parsing::numbering::{
    analyze_heading_structure, HeadingNumberTracker, NumberingResolver,
};
// Import list processing
use super::parsing::list::group_list_items;
// Import formatting and text extraction
use super::parsing::formatting::{extract_paragraph_text, extract_run_formatting};
// Import heading detection
use super::parsing::heading::{detect_heading_from_text, detect_heading_with_numbering};
// Import table extraction
use super::parsing::table::extract_table_data;
// Import equation processing
use super::parsing::equation::extract_equations_from_xml;

/// Main document loading function that orchestrates the entire parsing process
///
/// This function:
/// 1. Validates the DOCX file
/// 2. Extracts metadata (title, file size, etc.)
/// 3. Optionally extracts images
/// 4. Processes document structure (paragraphs, tables, headings, lists)
/// 5. Integrates equations (both inline and display)
/// 6. Post-processes elements (grouping lists, cleaning markers)
/// 7. Returns a fully parsed Document
pub fn load_document(file_path: &Path, image_options: ImageOptions) -> Result<Document> {
    let materialize_images = image_options.enabled;
    let package = validate_docx_file(file_path, materialize_images)?;
    load_document_inner(file_path, image_options, materialize_images, package)
}

/// Preserve image markers and drawing metadata for text export without storing
/// image payloads or creating a temporary image session.
pub fn load_document_for_text(file_path: &Path) -> Result<Document> {
    load_document_inner(
        file_path,
        ImageOptions {
            enabled: true,
            ..Default::default()
        },
        false,
        validate_docx_file(file_path, false)?,
    )
}

/// Load an input already classified as DOCX, using the bounded package reader.
pub fn load_classified_docx(
    file_path: &Path,
    image_options: ImageOptions,
    interactive: bool,
) -> Result<Document> {
    let materialize_images = interactive && image_options.enabled;
    let package = super::DocxPackage::open_for_document(file_path, materialize_images)?;
    load_document_inner(file_path, image_options, materialize_images, package)
}

fn load_document_inner(
    file_path: &Path,
    image_options: ImageOptions,
    materialize_images: bool,
    package: super::DocxPackage,
) -> Result<Document> {
    let file_size = std::fs::metadata(file_path).map(|m| m.len()).unwrap_or(0);

    // Parse DOCX XML directly from safe, bounded in-memory package parts
    let failure = |e| anyhow::anyhow!("Failed to parse document XML: {e}");
    let document_xml = part_text(&package.document_xml).map_err(failure)?;
    // Skip the extra pass when there are no equations.
    let equations = if document_xml.contains("<m:oMath") {
        extract_equations_from_xml(&document_xml).unwrap_or_default()
    } else {
        Vec::new()
    };
    let document = wordml::Document::parse(&document_xml, equations).map_err(failure)?;
    let numberings = package
        .numbering_xml
        .as_deref()
        .and_then(|xml| wordml::Numberings::parse(&part_text(xml).ok()?).ok())
        .unwrap_or_default();

    let title = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled Document")
        .to_string();

    let mut elements = Vec::new();
    let mut word_count = 0;
    let mut numbering_resolver = NumberingResolver::build_from_docx(&numberings);
    let mut heading_tracker = HeadingNumberTracker::new();

    // Analyze document structure to determine if auto-numbering should be enabled
    let should_auto_number = analyze_heading_structure(&document);
    if should_auto_number {
        heading_tracker.enable_auto_numbering();
    }

    // Extract images if enabled, backed by isolated RAII temporary session
    let image_extractor = if materialize_images {
        Some(std::sync::Arc::new(
            crate::image_extractor::ImageExtractor::for_document(&package)?,
        ))
    } else {
        None
    };

    // Release each parsed block as its viewer representation is built.
    for child in document.children {
        match &child {
            wordml::DocumentChild::Paragraph(para) => {
                // Check for heading with potential numbering first
                let heading_info = detect_heading_with_numbering(para);

                // Check for list numbering properties (Word's automatic lists)
                let list_info = detect_list_from_paragraph_numbering(para);

                // Check for images in this paragraph with stable relationship ID lookup
                for run in &para.runs {
                    for run_child in &run.children {
                        if let wordml::RunChild::Drawing(drawing) = run_child {
                            if image_options.enabled {
                                let (rel_id, width, height) = match drawing {
                                    Some(wordml::DrawingData::Pic(pic)) => {
                                        let w = if pic.size.0 > 0 {
                                            Some(pic.size.0 / 9525)
                                        } else {
                                            None
                                        };
                                        let h = if pic.size.1 > 0 {
                                            Some(pic.size.1 / 9525)
                                        } else {
                                            None
                                        };
                                        (Some(pic.id.clone()), w, h)
                                    }
                                    _ => (None, None, None),
                                };

                                let image_path = rel_id
                                    .as_ref()
                                    .and_then(|rid| image_extractor.as_ref()?.get_image_path(rid))
                                    .cloned();
                                let has_media = image_path.is_some()
                                    || (!materialize_images
                                        && rel_id
                                            .as_ref()
                                            .and_then(|rid| package.document_rels.get(rid))
                                            .is_some_and(|rel| {
                                                !rel.is_external
                                                    && package.media_names.contains(&rel.target)
                                            }));
                                if has_media {
                                    elements.push(DocumentElement::Image {
                                        description: format!(
                                            "Image ({})",
                                            rel_id.as_deref().unwrap_or("inline")
                                        ),
                                        width,
                                        height,
                                        relationship_id: rel_id,
                                        image_path,
                                    });
                                }
                            }
                        }
                    }
                }

                // Detect paragraph style (used for code blocks, block quotes, etc.)
                let para_style = para.style.as_deref().unwrap_or("");
                let is_code_block = para_style == "SourceCode" || para_style == "VerbatimChar";

                // Extract runs with individual formatting, preserving line breaks.
                // Text box shapes (DrawingData::TextBox) are collected separately so they
                // are always emitted as plain paragraphs regardless of the parent style.
                let mut formatted_runs = Vec::new();
                let mut textbox_groups: Vec<Vec<String>> = Vec::new();
                let mut display_equations = Vec::new();
                let mut has_inline_equation = false;

                for run in &para.runs {
                    let run_formatting = extract_run_formatting(run);
                    let mut run_text = String::new();

                    for child in &run.children {
                        match child {
                            wordml::RunChild::Text(text_elem) => {
                                run_text.push_str(text_elem);
                            }
                            wordml::RunChild::Break => {
                                run_text.push('\n');
                            }
                            wordml::RunChild::Tab => {
                                run_text.push('\t');
                            }
                            wordml::RunChild::Equation(equation) if equation.is_inline => {
                                has_inline_equation = true;
                                run_text.push_str(&format!("${}$", equation.latex));
                            }
                            wordml::RunChild::Equation(equation) => {
                                display_equations.push(DocumentElement::Equation {
                                    latex: equation.latex.clone(),
                                    fallback: equation.fallback.clone(),
                                });
                            }
                            wordml::RunChild::Drawing(drawing) => {
                                if let Some(wordml::DrawingData::TextBox(paragraphs)) = drawing {
                                    let mut group = Vec::new();
                                    for para in paragraphs {
                                        let text = extract_paragraph_text(para);
                                        if !text.is_empty() {
                                            group.push(text);
                                        }
                                    }
                                    if !group.is_empty() {
                                        textbox_groups.push(group);
                                    }
                                }
                            }
                        }
                    }

                    if !run_text.is_empty() {
                        formatted_runs.push(FormattedRun {
                            text: run_text,
                            formatting: run_formatting,
                        });
                    }
                }

                // Calculate total text for word count and processing
                let total_text: String =
                    formatted_runs.iter().map(|run| run.text.as_str()).collect();

                if !total_text.trim().is_empty() {
                    word_count += total_text.split_whitespace().count();

                    // Priority: code block > list numbering > heading style > text heuristics
                    if is_code_block {
                        elements.push(DocumentElement::CodeBlock { text: total_text });
                    } else if let Some(list_info) = list_info {
                        // This is an automatic Word list item - format with proper indentation
                        let indent = "  ".repeat(list_info.level as usize);
                        let prefix = if let Some(num_id) = list_info.num_id {
                            if numbering_resolver.is_ordered(num_id, list_info.level) {
                                numbering_resolver.generate_number(num_id, list_info.level)
                            } else {
                                "* ".to_string()
                            }
                        } else {
                            "* ".to_string()
                        };

                        // For list items, preserve individual run formatting by creating separate prefix run
                        // This maintains formatting fidelity while keeping bullets/numbers unformatted
                        if !formatted_runs.is_empty() {
                            // Create a prefix run with default formatting (no color, bold, etc.)
                            let prefix_text = format!("__WORD_LIST__{indent}{prefix}");
                            let prefix_run = FormattedRun {
                                text: prefix_text,
                                formatting: TextFormatting::default(),
                            };

                            // Insert prefix run at the beginning, preserving text formatting
                            let mut updated_runs = vec![prefix_run];
                            updated_runs.extend(formatted_runs);

                            elements.push(DocumentElement::Paragraph { runs: updated_runs });
                        } else {
                            // Fallback for empty runs
                            let list_text = format!("__WORD_LIST__{indent}{prefix}");
                            elements.push(DocumentElement::Paragraph {
                                runs: vec![FormattedRun {
                                    text: list_text,
                                    formatting: TextFormatting::default(),
                                }],
                            });
                        }
                    } else {
                        // Check for headings (with or without numbering)
                        if let Some(heading_info) = heading_info {
                            let heading_text = heading_info.clean_text.unwrap_or(total_text);

                            let number = if heading_info.number.is_some() {
                                heading_info.number
                            } else {
                                // Generate automatic numbering if enabled for this document
                                let auto_number = heading_tracker.get_number(heading_info.level);
                                if auto_number.is_empty() {
                                    None
                                } else {
                                    Some(auto_number)
                                }
                            };

                            elements.push(DocumentElement::Heading {
                                level: heading_info.level,
                                text: heading_text,
                                number,
                            });
                        } else {
                            // Fallback to text-based heading detection using first run's formatting
                            let first_formatting = if !formatted_runs.is_empty() {
                                &formatted_runs[0].formatting
                            } else {
                                &TextFormatting::default()
                            };

                            let level = if has_inline_equation
                                || is_contents_entry(para_style, &total_text)
                            {
                                None
                            } else {
                                detect_heading_from_text(&total_text, first_formatting)
                            };
                            if let Some(level) = level {
                                elements.push(DocumentElement::Heading {
                                    level,
                                    text: total_text,
                                    number: None,
                                });
                            } else {
                                // This is a regular paragraph - consolidate runs and preserve formatting
                                let consolidated_runs =
                                    FormattedRun::consolidate_runs(formatted_runs);
                                elements.push(DocumentElement::Paragraph {
                                    runs: consolidated_runs,
                                });
                            }
                        }
                    }
                }

                elements.extend(display_equations);

                // Emit each text box as a distinct TextBox element (one per shape)
                for group in textbox_groups {
                    word_count += group
                        .iter()
                        .map(|s| s.split_whitespace().count())
                        .sum::<usize>();
                    elements.push(DocumentElement::TextBox { lines: group });
                }
            }
            wordml::DocumentChild::Table(table) => {
                // Extract table data
                if let Some(table_element) = extract_table_data(table) {
                    elements.push(table_element);
                }
            }
        }
    }

    // Post-process to group consecutive list items (only for text-based lists)
    // Word numbering-based lists are already properly formatted
    let elements = group_list_items(elements);

    // Clean up Word list markers
    let elements = clean_word_list_markers(elements);

    let metadata = DocumentMetadata {
        file_path: file_path.to_string_lossy().to_string(),
        file_size,
        word_count,
        page_count: estimate_page_count(word_count),
        created: None, // Simplified for now
        modified: None,
        author: None,
    };

    Ok(Document {
        title,
        metadata,
        elements,
        image_options,
        image_session: image_extractor,
    })
}

/// Whether a paragraph is a line of a table of contents. Style names differ
/// between languages, so a page number after a tab counts too.
fn is_contents_entry(style: &str, text: &str) -> bool {
    let toc = style.split_at_checked(3).is_some_and(|(name, level)| {
        name.eq_ignore_ascii_case("toc")
            && level.trim_start().starts_with(|c: char| c.is_ascii_digit())
    });
    toc || text.trim_end().rsplit_once('\t').is_some_and(|(_, page)| {
        !page.is_empty()
            && page
                .chars()
                .all(|c| c.is_ascii_digit() || "ivxlcIVXLC".contains(c))
    })
}

/// Internal structure for tracking Word list information
#[derive(Debug, Clone)]
struct ListInfo {
    level: u8,
    num_id: Option<i32>, // Word's numbering definition ID
}

/// Detect list properties from paragraph numbering metadata
fn detect_list_from_paragraph_numbering(para: &wordml::Paragraph) -> Option<ListInfo> {
    if let Some(num_pr) = &para.numbering {
        let level = num_pr.level.map(|level| level as u8).unwrap_or(0);
        let num_id = num_pr.id.map(|id| id as i32);
        return Some(ListInfo { level, num_id });
    }
    None
}

/// Word parts may be UTF-8 or UTF-16.
fn part_text(xml: &[u8]) -> Result<Cow<'_, str>> {
    let text = match xml {
        [0xff, 0xfe, text @ ..] => String::from_utf16le(text)?,
        [0xfe, 0xff, text @ ..] => String::from_utf16be(text)?,
        [0xef, 0xbb, 0xbf, text @ ..] => return Ok(Cow::Borrowed(std::str::from_utf8(text)?)),
        _ => return Ok(Cow::Borrowed(std::str::from_utf8(xml)?)),
    };
    // The declaration still names UTF-16.
    let body = match text.split_once("?>") {
        Some((start, body)) if start.starts_with("<?xml ") => body.to_owned(),
        _ => text,
    };
    Ok(Cow::Owned(body))
}
