//! Field helpers shared by the DOCX writer. The DOCX reader is not part of this copy.

use std::collections::HashMap;

use crate::model::Block;
use crate::text;
pub(crate) mod fields;

pub(crate) fn supports_computed_symbol_field_syntax(instruction: &str) -> bool {
    fields::supports_computed_symbol_field_syntax(instruction)
}

pub(crate) fn supports_reference_index_marker_syntax(instruction: &str) -> bool {
    fields::supports_reference_index_marker_syntax(instruction)
}

pub(crate) fn supports_toc_entry_field_syntax(instruction: &str) -> bool {
    fields::supports_toc_entry_field_syntax(instruction)
}

pub(crate) fn supports_context_free_if_compare_field_syntax(instruction: &str) -> bool {
    fields::supports_context_free_if_compare_field_syntax(instruction)
}

pub(crate) fn supports_context_free_formula_field_syntax(instruction: &str) -> bool {
    fields::supports_context_free_formula_field_syntax(instruction)
}

pub(crate) fn supports_context_free_fill_in_field_syntax(instruction: &str) -> bool {
    fields::supports_context_free_fill_in_field_syntax(instruction)
}

pub(crate) fn supports_context_free_display_field_syntax(instruction: &str) -> bool {
    fields::supports_context_free_display_field_syntax(instruction)
}

pub(crate) fn supports_quote_field_syntax(instruction: &str) -> bool {
    fields::supports_quote_field_syntax(instruction)
}

pub(crate) fn supports_preserved_document_info_field_syntax(instruction: &str) -> bool {
    fields::supports_preserved_document_info_field_syntax(instruction)
}

pub(crate) fn supports_revision_number_field_syntax(instruction: &str) -> bool {
    fields::supports_revision_number_field_syntax(instruction)
}

pub(crate) fn preserved_note_local_ref_target(instruction: &str) -> Option<String> {
    fields::preserved_note_local_ref_target(instruction)
}

pub(crate) fn computed_preserved_note_local_ref_result(
    instruction: &str,
    bookmarks: &HashMap<String, String>,
) -> Option<String> {
    fields::computed_preserved_note_local_ref_result(instruction, bookmarks)
}

pub(crate) fn supports_formula_field_syntax(instruction: &str) -> bool {
    fields::supports_formula_field_syntax(instruction)
}

pub(crate) fn computed_span_free_table_formula_result(
    instruction: &str,
    rows: &[Vec<String>],
    row: usize,
    col: usize,
) -> Option<String> {
    fields::computed_span_free_table_formula_result(instruction, rows, row, col)
}

pub(crate) fn computed_preserved_sequence_reset_result(instruction: &str) -> Option<String> {
    fields::computed_preserved_sequence_reset_result(instruction)
}

pub(crate) fn computed_preserved_listnum_start_result(instruction: &str) -> Option<String> {
    fields::computed_preserved_listnum_start_result(instruction)
}

pub(crate) fn preserved_note_local_style_ref_target(instruction: &str) -> Option<String> {
    fields::preserved_note_local_style_ref_target(instruction)
}

pub(crate) fn computed_preserved_note_local_style_ref_result(
    instruction: &str,
    source_text: &str,
    source_before_field: bool,
) -> Option<String> {
    fields::computed_preserved_note_local_style_ref_result(
        instruction,
        source_text,
        source_before_field,
    )
}

pub(crate) fn note_write_chart_supported(chart: &crate::model::Chart) -> bool {
    !chart.series.is_empty()
        && chart.series.iter().all(|series| {
            !series.values.is_empty()
                && series.values.iter().all(|value| value.is_finite())
                && series.bubble_sizes.iter().all(|value| value.is_finite())
        })
}

pub(crate) fn blocks_text(blocks: &[Block]) -> String {
    let mut raw = String::new();
    flatten(blocks, &mut raw);
    text::finalize(&raw)
}

fn flatten(blocks: &[Block], out: &mut String) {
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                out.push_str(&p.text());
                out.push('\n');
            }
            Block::PageBreak | Block::SectionBreak(_) => out.push('\n'),
            Block::Image(_) | Block::Chart(_) => {}
            Block::Table(t) => {
                for row in &t.rows {
                    for (i, cell) in row.cells.iter().enumerate() {
                        if i > 0 {
                            out.push('\t');
                        }
                        flatten_inline(&cell.blocks, out);
                    }
                    out.push('\n');
                }
            }
        }
    }
}

/// Flatten a cell's content to a single line (paragraphs and nested-table cells
/// space-joined) so a table row stays one tab-separated line.
fn flatten_inline(blocks: &[Block], out: &mut String) {
    let mut first = true;
    for b in blocks {
        match b {
            Block::Paragraph(p) => {
                let t = p.text();
                if !t.is_empty() {
                    if !first {
                        out.push(' ');
                    }
                    out.push_str(&t);
                    first = false;
                }
            }
            Block::Table(t) => {
                for row in &t.rows {
                    for cell in &row.cells {
                        if !first {
                            out.push(' ');
                        }
                        flatten_inline(&cell.blocks, out);
                        first = false;
                    }
                }
            }
            Block::Image(_) | Block::Chart(_) | Block::PageBreak | Block::SectionBreak(_) => {}
        }
    }
}

// --- shared XML helpers (namespace-prefix-agnostic, like the rxls .xlsx path) ---
