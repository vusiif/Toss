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
// Import I/O functions
use super::io::{merge_display_equations, validate_docx_file};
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
use super::parsing::equation::{
    extract_equations_from_xml, extract_inline_equation_positions_from_xml, ParagraphContent,
};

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
    let document = parse_part(&document_xml).map_err(failure)?;

    let mut docx = docx_rs::Docx::new().document(document);

    if let Some(ref bytes) = package.numbering_xml {
        if let Ok(numberings) = part_text(bytes).and_then(|xml| parse_part(&xml)) {
            docx = docx.numberings(numberings);
        }
    }

    if let Some(ref bytes) = package.styles_xml {
        if let Ok(styles) = part_text(bytes).and_then(|xml| parse_part(&xml)) {
            docx = docx.styles(styles);
        }
    }

    let title = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled Document")
        .to_string();

    let mut elements = Vec::new();
    let mut word_count = 0;
    let mut numbering_resolver = NumberingResolver::build_from_docx(&docx.numberings);
    let mut heading_tracker = HeadingNumberTracker::new();

    // Analyze document structure to determine if auto-numbering should be enabled
    let should_auto_number = analyze_heading_structure(&docx.document);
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
    for child in docx.document.children {
        match &child {
            docx_rs::DocumentChild::Paragraph(para) => {
                // Check for heading with potential numbering first
                let heading_info = detect_heading_with_numbering(para);

                // Check for list numbering properties (Word's automatic lists)
                let list_info = detect_list_from_paragraph_numbering(para);

                // Check for images in this paragraph with stable relationship ID lookup
                for child in &para.children {
                    if let docx_rs::ParagraphChild::Run(run) = child {
                        for run_child in &run.children {
                            if let docx_rs::RunChild::Drawing(drawing) = run_child {
                                if image_options.enabled {
                                    let (rel_id, width, height) = match &drawing.data {
                                        Some(docx_rs::DrawingData::Pic(ref pic)) => {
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
                                        .and_then(|rid| {
                                            image_extractor.as_ref()?.get_image_path(rid)
                                        })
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
                }

                // Detect paragraph style (used for code blocks, block quotes, etc.)
                let para_style = para
                    .property
                    .style
                    .as_ref()
                    .map(|s| s.val.as_str())
                    .unwrap_or("");
                let is_code_block = para_style == "SourceCode" || para_style == "VerbatimChar";

                // Extract runs with individual formatting, preserving line breaks.
                // Text box shapes (DrawingData::TextBox) are collected separately so they
                // are always emitted as plain paragraphs regardless of the parent style.
                let mut formatted_runs = Vec::new();
                let mut textbox_groups: Vec<Vec<String>> = Vec::new();

                for child in &para.children {
                    if let docx_rs::ParagraphChild::Run(run) = child {
                        let run_formatting = extract_run_formatting(run);
                        let mut run_text = String::new();

                        for child in &run.children {
                            match child {
                                docx_rs::RunChild::Text(text_elem) => {
                                    run_text.push_str(&text_elem.text);
                                }
                                docx_rs::RunChild::Break(_) => {
                                    run_text.push('\n');
                                }
                                docx_rs::RunChild::Tab(_) => {
                                    run_text.push('\t');
                                }
                                docx_rs::RunChild::Drawing(drawing) => {
                                    if let Some(docx_rs::DrawingData::TextBox(text_box)) =
                                        &drawing.data
                                    {
                                        let mut group = Vec::new();
                                        for tb_child in &text_box.children {
                                            if let docx_rs::TextBoxContentChild::Paragraph(para) =
                                                tb_child
                                            {
                                                let text = extract_paragraph_text(para);
                                                if !text.is_empty() {
                                                    group.push(text);
                                                }
                                            }
                                        }
                                        if !group.is_empty() {
                                            textbox_groups.push(group);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }

                        if !run_text.is_empty() {
                            formatted_runs.push(FormattedRun {
                                text: run_text,
                                formatting: run_formatting,
                            });
                        }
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

                            let level = detect_heading_from_text(&total_text, first_formatting);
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

                // Emit each text box as a distinct TextBox element (one per shape)
                for group in textbox_groups {
                    word_count += group
                        .iter()
                        .map(|s| s.split_whitespace().count())
                        .sum::<usize>();
                    elements.push(DocumentElement::TextBox { lines: group });
                }
            }
            docx_rs::DocumentChild::Table(table) => {
                // Extract table data
                if let Some(table_element) = extract_table_data(table) {
                    elements.push(table_element);
                }
            }
            _ => {
                // Handle other document elements (images, etc.) in future
            }
        }
    }

    // Reuse the bounded, validated package bytes. Avoid reopening/decompressing
    // the ZIP, and skip both full XML equation passes when no OMML is present.
    let equation_xml = Some(document_xml.as_ref()).filter(|xml| xml.contains("<m:oMath"));
    let inline_paragraphs = equation_xml
        .map(|xml| extract_inline_equation_positions_from_xml(xml).unwrap_or_default())
        .unwrap_or_default();
    let equation_infos = equation_xml
        .map(|xml| extract_equations_from_xml(xml).unwrap_or_default())
        .unwrap_or_default();

    // Create a map of paragraph index -> display equations
    let mut display_equations_by_para: std::collections::HashMap<usize, Vec<DocumentElement>> =
        std::collections::HashMap::new();

    for eq in equation_infos.iter() {
        if !eq.is_inline {
            display_equations_by_para
                .entry(eq.paragraph_index)
                .or_default()
                .push(DocumentElement::Equation {
                    latex: eq.latex.clone(),
                    fallback: eq.fallback.clone(),
                });
        }
    }

    // Integrate inline equations into paragraphs and insert display equations at correct positions
    let mut elements_with_equations = Vec::new();
    let mut para_index = 0;

    for element in elements {
        match element {
            DocumentElement::Paragraph { runs } => {
                para_index += 1;

                // Check if this paragraph has inline equations
                if let Some(content_items) = inline_paragraphs.get(&para_index) {
                    // Check if there are actually any inline equations in this paragraph
                    let has_actual_equations = content_items
                        .iter()
                        .any(|item| matches!(item, ParagraphContent::InlineEquation { .. }));

                    if has_actual_equations {
                        // Reconstruct paragraph with inline equations in correct positions
                        let mut new_runs = Vec::new();
                        let mut accumulated_text = String::new();

                        for content in content_items {
                            match content {
                                ParagraphContent::Text(text) => {
                                    accumulated_text.push_str(text);
                                }
                                ParagraphContent::InlineEquation { latex, fallback: _ } => {
                                    // Flush accumulated text before equation
                                    if !accumulated_text.is_empty() {
                                        new_runs.push(FormattedRun {
                                            text: accumulated_text.clone(),
                                            formatting: TextFormatting::default(),
                                        });
                                        accumulated_text.clear();
                                    }
                                    // Add inline equation with $ delimiters
                                    new_runs.push(FormattedRun {
                                        text: format!("${latex}$"),
                                        formatting: TextFormatting::default(),
                                    });
                                }
                            }
                        }

                        // Flush any remaining text
                        if !accumulated_text.is_empty() {
                            new_runs.push(FormattedRun {
                                text: accumulated_text,
                                formatting: TextFormatting::default(),
                            });
                        }

                        elements_with_equations.push(DocumentElement::Paragraph { runs: new_runs });
                    } else {
                        // No actual equations, preserve original runs with formatting
                        elements_with_equations.push(DocumentElement::Paragraph { runs });
                    }
                } else {
                    // Check if this paragraph is actually a display equation
                    if let Some(display_eqs) = display_equations_by_para.get(&para_index) {
                        // This paragraph contains display equation(s)
                        for eq in display_eqs {
                            elements_with_equations.push(eq.clone());
                        }
                    } else {
                        // Regular paragraph without equations
                        elements_with_equations.push(DocumentElement::Paragraph { runs });
                    }
                }
            }
            _ => {
                elements_with_equations.push(element);
            }
        }
    }

    // Post-process to group consecutive list items (only for text-based lists)
    // Word numbering-based lists are already properly formatted
    let elements = group_list_items(elements_with_equations);

    // Clean up Word list markers
    let elements = clean_word_list_markers(elements);

    // Merge display equations into the final element list at correct positions
    let elements = merge_display_equations(elements, display_equations_by_para);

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

/// Internal structure for tracking Word list information
#[derive(Debug, Clone)]
struct ListInfo {
    level: u8,
    num_id: Option<i32>, // Word's numbering definition ID
}

fn parse_part<T: docx_rs::FromXML>(xml: &str) -> Result<T> {
    check_well_formed(xml)?;
    Ok(T::from_xml(xml.as_bytes())?)
}

/// docx-rs ignores errors and the end of the input while it skips an element,
/// so it never returns from a document that is cut off or damaged there.
fn check_well_formed(xml: &str) -> Result<()> {
    use quick_xml::{events::Event, name::ResolveResult};

    let mut reader = quick_xml::NsReader::from_str(xml);
    let (mut depth, mut roots) = (0usize, 0usize);
    loop {
        let event = reader.read_event()?;
        let known = |namespace| !matches!(namespace, ResolveResult::Unknown(_));
        match &event {
            Event::Start(element) | Event::Empty(element) => {
                let mut bound = known(reader.resolver().resolve_element(element.name()).0);
                for attribute in element.attributes() {
                    let attribute = attribute?;
                    bound &= known(reader.resolver().resolve_attribute(attribute.key).0);
                    let value = attribute.value;
                    if value.contains('&') {
                        quick_xml::escape::unescape(&value)?;
                    }
                }
                anyhow::ensure!(bound, "undeclared namespace prefix");
                roots += usize::from(depth == 0);
                depth += usize::from(matches!(event, Event::Start(_)));
            }
            // The reader has already compared the names.
            Event::End(_) => depth -= 1,
            Event::GeneralRef(name) => {
                quick_xml::escape::unescape(&format!("&{};", name.as_ref()))?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    anyhow::ensure!(depth == 0 && roots == 1, "unexpected end of the document");
    Ok(())
}

/// Detect list properties from paragraph numbering metadata
fn detect_list_from_paragraph_numbering(para: &docx_rs::Paragraph) -> Option<ListInfo> {
    if let Some(num_pr) = &para.property.numbering_property {
        let level = num_pr.level.as_ref().map(|l| l.val as u8).unwrap_or(0);
        let num_id = num_pr.id.as_ref().map(|id| id.id as i32);
        return Some(ListInfo { level, num_id });
    }
    None
}

/// Word parts may be UTF-8 or UTF-16.
fn part_text(xml: &[u8]) -> Result<Cow<'_, str>> {
    let unit = match xml {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        [0xef, 0xbb, 0xbf, text @ ..] => return Ok(Cow::Borrowed(std::str::from_utf8(text)?)),
        _ => return Ok(Cow::Borrowed(std::str::from_utf8(xml)?)),
    };
    anyhow::ensure!(xml.len() % 2 == 0, "incomplete UTF-16 text");
    let units: Vec<u16> = xml[2..]
        .chunks_exact(2)
        .map(|pair| unit([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units)?;
    // The declaration still names UTF-16.
    let body = match text.split_once("?>") {
        Some((start, body)) if start.starts_with("<?xml ") => body.to_owned(),
        _ => text,
    };
    Ok(Cow::Owned(body))
}
