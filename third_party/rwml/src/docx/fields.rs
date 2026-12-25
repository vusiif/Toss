//! `.docx` field marker parsing.

use std::collections::HashMap;

use crate::annotation::{
    accept_field_number_format_switch,
    accept_field_text_format_switch as accept_field_format_switch, accept_general_format_switch,
    advance_field_syntax, apply_field_text_format, document_property_key,
    eq_enclosed_operand as take_eq_enclosed_operand,
    eq_fraction_operands as split_eq_fraction_operands, eq_list_operands as split_eq_list_operands,
    eq_numeric_prefix_option as consume_eq_numeric_prefix_option,
    eq_parenthesized_operand as take_eq_parenthesized_operand,
    eq_prefix_switch_tail as consume_eq_prefix_switch,
    eq_radical_operands as split_eq_radical_operands, field_identifier_token, field_literal_token,
    field_name_operand, field_name_token, field_non_empty_non_switch_literal_token,
    field_quoted_literal_token, instruction_parts, prompt_field_syntax, quote_field_syntax,
    ref_field_syntax, reference_index_category_token, reference_index_literal_operand,
    reference_index_literal_token, reference_index_plain_value_token,
    revision_number_field_text_format, strip_ascii_switch_prefix, style_ref_field_syntax,
    symbol_field_syntax, toc_entry_field_syntax, FieldKind, FieldNumberFormat, FieldTextFormat,
    PromptFieldSyntax, StyleRefFieldSyntax, StyleRefResult,
};

mod display;
mod document_info;
mod formula;
mod page_ref;
mod reference;
mod style_ref;
mod table_formula;
mod toc;

use self::display::unquote_field_text;
pub(crate) use self::display::{
    supports_computed_symbol_field_syntax, supports_context_free_display_field_syntax,
};
#[cfg(test)]
use self::document_info::document_info_instruction;
pub(crate) use self::document_info::{
    supports_preserved_document_info_field_syntax, supports_revision_number_field_syntax,
};
pub(crate) use self::formula::{
    supports_context_free_formula_field_syntax, supports_formula_field_syntax,
};
use self::page_ref::{
    accept_page_field_format_switch_for_tail, format_page_number,
    page_number_format_from_field_format, PageNumberFormat,
};
#[cfg(test)]
use self::page_ref::{cardinal_page_number_text, ordinal_page_number_text};
pub(crate) use self::reference::{
    computed_preserved_note_local_ref_result, preserved_note_local_ref_target,
};
#[cfg(test)]
use self::style_ref::style_ref_instruction;
#[allow(unused_imports)]
pub(crate) use self::style_ref::{
    computed_preserved_note_local_style_ref_result, preserved_note_local_style_ref_target,
};
pub(crate) use self::table_formula::computed_span_free_table_formula_result;
pub(crate) use self::toc::supports_toc_entry_field_syntax;

fn normalize_toc_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FillInInstruction {
    default: Option<String>,
    text_format: Option<FieldTextFormat>,
}

fn accept_field_format_switch_for_tail<'a>(
    part: &'a str,
    parts: &mut impl Iterator<Item = &'a str>,
    text_format: &mut Option<FieldTextFormat>,
) -> Option<bool> {
    accept_general_format_switch(part, parts, |format| {
        accept_field_format_switch(format, text_format)
    })
}

fn accept_field_format_or_number_switch_for_tail<'a>(
    part: &'a str,
    parts: &mut impl Iterator<Item = &'a str>,
    text_format: &mut Option<FieldTextFormat>,
    number_format: &mut Option<FieldNumberFormat>,
) -> Option<bool> {
    accept_general_format_switch(part, parts, |format| {
        accept_field_format_switch(format, text_format)
            || accept_field_number_format_switch(format, number_format)
    })
}

pub(crate) fn supports_quote_field_syntax(instruction: &str) -> bool {
    quote_field_syntax(instruction).is_some()
}

fn computed_fill_in_result(instruction: &str) -> Option<String> {
    let spec = fill_in_instruction(instruction)?;
    let text = spec.default?;
    Some(apply_field_text_format(text, spec.text_format))
}

fn fill_in_instruction(instruction: &str) -> Option<FillInInstruction> {
    match prompt_field_syntax(instruction)? {
        PromptFieldSyntax::FillIn {
            default,
            text_format,
        } => Some(FillInInstruction {
            default,
            text_format,
        }),
        PromptFieldSyntax::Ask { .. } => None,
    }
}

pub(crate) fn supports_context_free_fill_in_field_syntax(instruction: &str) -> bool {
    computed_fill_in_result(instruction).is_some()
}

pub(super) fn quoted_literal_text(token: &str) -> Option<String> {
    let bytes = token.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'"' || *bytes.last()? != b'"' {
        return None;
    }
    let text = &token[1..token.len() - 1];
    (!text.contains('"')).then(|| text.to_string())
}

#[derive(Debug, Clone, PartialEq)]
enum IfOperand {
    Number(f64),
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IfOperator {
    Eq,
    Ne,
    Gt,
    Lt,
    Ge,
    Le,
}

#[derive(Debug, Clone, PartialEq)]
struct IfInstruction {
    left: IfOperand,
    operator: IfOperator,
    right: IfOperand,
    true_text: String,
    false_text: String,
    text_format: Option<FieldTextFormat>,
}

fn computed_if_result(instruction: &str) -> Option<String> {
    computed_if_result_with_bookmarks(instruction, &HashMap::new())
}

fn computed_if_result_with_bookmarks(
    instruction: &str,
    field_bookmarks: &HashMap<String, String>,
) -> Option<String> {
    let spec = if_instruction(instruction, field_bookmarks)?;
    let selected = if compare_if_operands(&spec.left, spec.operator, &spec.right)? {
        spec.true_text
    } else {
        spec.false_text
    };
    Some(apply_field_text_format(selected, spec.text_format))
}

fn if_instruction(
    instruction: &str,
    field_bookmarks: &HashMap<String, String>,
) -> Option<IfInstruction> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("IF") {
        return None;
    }
    let first = parts.next()?;
    let (left, operator, right) = comparison_operands(first, &mut parts, field_bookmarks)?;
    let true_text = if_result_text(parts.next()?)?;
    let mut false_text = String::new();
    let mut text_format = None;
    if let Some(part) = parts.next() {
        if !accept_if_format_switch(part, &mut parts, &mut text_format)? {
            false_text = if_result_text(part)?;
        }
    }
    while let Some(part) = parts.next() {
        if !accept_if_format_switch(part, &mut parts, &mut text_format)? {
            return None;
        }
    }
    Some(IfInstruction {
        left,
        operator,
        right,
        true_text,
        false_text,
        text_format,
    })
}

fn computed_compare_result(instruction: &str) -> Option<String> {
    computed_compare_result_with_bookmarks(instruction, &HashMap::new())
}

fn computed_compare_result_with_bookmarks(
    instruction: &str,
    field_bookmarks: &HashMap<String, String>,
) -> Option<String> {
    let spec = compare_instruction(instruction, field_bookmarks)?;
    let result = if compare_if_operands(&spec.left, spec.operator, &spec.right)? {
        "1"
    } else {
        "0"
    };
    Some(apply_field_text_format(
        result.to_string(),
        spec.text_format,
    ))
}

pub(crate) fn supports_context_free_if_compare_field_syntax(instruction: &str) -> bool {
    computed_if_result(instruction)
        .or_else(|| computed_compare_result(instruction))
        .is_some()
}

fn compare_instruction(
    instruction: &str,
    field_bookmarks: &HashMap<String, String>,
) -> Option<IfInstruction> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("COMPARE") {
        return None;
    }
    let first = parts.next()?;
    let (left, operator, right) = comparison_operands(first, &mut parts, field_bookmarks)?;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if !accept_if_format_switch(part, &mut parts, &mut text_format)? {
            return None;
        }
    }
    Some(IfInstruction {
        left,
        operator,
        right,
        true_text: "1".to_string(),
        false_text: "0".to_string(),
        text_format,
    })
}

fn comparison_operands<'a, I>(
    first: &str,
    parts: &mut I,
    field_bookmarks: &HashMap<String, String>,
) -> Option<(IfOperand, IfOperator, IfOperand)>
where
    I: Iterator<Item = &'a str>,
{
    if let Some(comparison) = compact_if_comparison(first, field_bookmarks) {
        Some(comparison)
    } else {
        Some((
            if_operand(first, field_bookmarks)?,
            if_operator(parts.next()?)?,
            if_operand(parts.next()?, field_bookmarks)?,
        ))
    }
}

fn if_operand(token: &str, field_bookmarks: &HashMap<String, String>) -> Option<IfOperand> {
    if let Some(text) = quoted_literal_text(token) {
        return Some(IfOperand::Text(text));
    }
    if let Some(value) = token.parse::<f64>().ok().filter(|value| value.is_finite()) {
        return Some(IfOperand::Number(value));
    }
    let name = field_name_token(token)?;
    field_bookmarks
        .get(name)
        .map(|value| bookmark_if_operand(value))
}

fn bookmark_if_operand(value: &str) -> IfOperand {
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(IfOperand::Number)
        .unwrap_or_else(|| IfOperand::Text(value.to_string()))
}

fn compact_if_comparison(
    token: &str,
    field_bookmarks: &HashMap<String, String>,
) -> Option<(IfOperand, IfOperator, IfOperand)> {
    for operator in [">=", "<=", "<>", "=", ">", "<"] {
        let Some(index) = find_unquoted_operator(token, operator) else {
            continue;
        };
        let (left, right_with_operator) = token.split_at(index);
        let right = &right_with_operator[operator.len()..];
        if left.is_empty() || right.is_empty() {
            return None;
        }
        return Some((
            if_operand(left, field_bookmarks)?,
            if_operator(operator)?,
            if_operand(right, field_bookmarks)?,
        ));
    }
    None
}

fn find_unquoted_operator(token: &str, operator: &str) -> Option<usize> {
    let mut in_quotes = false;
    for (index, ch) in token.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes && token[index..].starts_with(operator) {
            return Some(index);
        }
    }
    None
}

fn if_result_text(token: &str) -> Option<String> {
    (!token.starts_with('\\')).then(|| field_literal_token(token).map(str::to_string))?
}

fn if_operator(token: &str) -> Option<IfOperator> {
    match token {
        "=" => Some(IfOperator::Eq),
        "<>" => Some(IfOperator::Ne),
        ">" => Some(IfOperator::Gt),
        "<" => Some(IfOperator::Lt),
        ">=" => Some(IfOperator::Ge),
        "<=" => Some(IfOperator::Le),
        _ => None,
    }
}

fn compare_if_operands(left: &IfOperand, operator: IfOperator, right: &IfOperand) -> Option<bool> {
    match (left, right) {
        (IfOperand::Number(left), IfOperand::Number(right)) => match operator {
            IfOperator::Eq => Some(left == right),
            IfOperator::Ne => Some(left != right),
            IfOperator::Gt => Some(left > right),
            IfOperator::Lt => Some(left < right),
            IfOperator::Ge => Some(left >= right),
            IfOperator::Le => Some(left <= right),
        },
        (IfOperand::Text(left), IfOperand::Text(right)) => match operator {
            IfOperator::Eq => Some(compare_text_operands(left, right)),
            IfOperator::Ne => Some(!compare_text_operands(left, right)),
            _ => None,
        },
        _ => None,
    }
}

fn compare_text_operands(left: &str, right: &str) -> bool {
    if right.contains(['*', '?']) {
        wildcard_match(left, right)
    } else if left.contains(['*', '?']) {
        wildcard_match(right, left)
    } else {
        left == right
    }
}

pub(crate) fn computed_reference_index_result(instruction: &str) -> Option<String> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if kind.eq_ignore_ascii_case("TA") {
        reference_index_ta_instruction(parts)?;
        return Some(String::new());
    }
    if kind.eq_ignore_ascii_case("XE") {
        reference_index_xe_instruction(parts)?;
        return Some(String::new());
    }
    if kind.eq_ignore_ascii_case("RD") {
        reference_index_rd_instruction(parts)?;
        return Some(String::new());
    }
    None
}

pub(crate) fn supports_reference_index_marker_syntax(instruction: &str) -> bool {
    computed_reference_index_result(instruction).is_some()
}

fn reference_index_rd_instruction<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<()> {
    reference_index_literal_token(parts.next()?)?;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("\\f") {
            continue;
        }
        if accept_reference_index_field_format(part, &mut parts, &mut text_format).is_some() {
            continue;
        }
        return None;
    }
    Some(())
}

fn reference_index_ta_instruction<'a>(parts: impl Iterator<Item = &'a str>) -> Option<()> {
    let mut parts = parts.peekable();
    let mut has_entry_text = false;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("\\l") || part.eq_ignore_ascii_case("\\s") {
            reference_index_literal_operand(parts.next()?, &mut parts)?;
            has_entry_text = true;
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\l")
            .or_else(|| strip_ascii_switch_prefix(part, "\\s"))
        {
            if value.is_empty() {
                return None;
            }
            reference_index_literal_token(value)?;
            has_entry_text = true;
            continue;
        }
        if part.eq_ignore_ascii_case("\\c") {
            reference_index_category_token(parts.next()?)?;
            continue;
        }
        if let Some(category) = strip_ascii_switch_prefix(part, "\\c") {
            if category.is_empty() {
                return None;
            }
            reference_index_category_token(category)?;
            continue;
        }
        if accept_reference_index_field_format(part, &mut parts, &mut text_format).is_some() {
            continue;
        }
        return None;
    }
    has_entry_text.then_some(())
}

fn reference_index_xe_instruction<'a>(parts: impl Iterator<Item = &'a str>) -> Option<()> {
    let mut parts = parts.peekable();
    reference_index_literal_token(parts.next()?)?;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("\\b") || part.eq_ignore_ascii_case("\\i") {
            continue;
        }
        if part.eq_ignore_ascii_case("\\f") || part.eq_ignore_ascii_case("\\r") {
            reference_index_plain_value_token(parts.next()?)?;
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\f")
            .or_else(|| strip_ascii_switch_prefix(part, "\\r"))
        {
            if value.is_empty() {
                return None;
            }
            reference_index_plain_value_token(value)?;
            continue;
        }
        if part.eq_ignore_ascii_case("\\t") {
            reference_index_literal_operand(parts.next()?, &mut parts)?;
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\t") {
            if value.is_empty() {
                return None;
            }
            reference_index_literal_token(value)?;
            continue;
        }
        if accept_reference_index_field_format(part, &mut parts, &mut text_format).is_some() {
            continue;
        }
        return None;
    }
    Some(())
}

fn accept_reference_index_field_format<'a>(
    part: &'a str,
    parts: &mut impl Iterator<Item = &'a str>,
    text_format: &mut Option<FieldTextFormat>,
) -> Option<()> {
    accept_field_format_switch_for_tail(part, parts, text_format)
        .and_then(|accepted| accepted.then_some(()))
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let mut matches = vec![vec![false; pattern.len() + 1]; text.len() + 1];
    matches[0][0] = true;
    for pattern_index in 1..=pattern.len() {
        if pattern[pattern_index - 1] == '*' {
            matches[0][pattern_index] = matches[0][pattern_index - 1];
        }
    }
    for text_index in 1..=text.len() {
        for pattern_index in 1..=pattern.len() {
            matches[text_index][pattern_index] = match pattern[pattern_index - 1] {
                '*' => {
                    matches[text_index][pattern_index - 1] || matches[text_index - 1][pattern_index]
                }
                '?' => matches[text_index - 1][pattern_index - 1],
                ch => matches[text_index - 1][pattern_index - 1] && text[text_index - 1] == ch,
            };
        }
    }
    matches[text.len()][pattern.len()]
}

pub(super) fn is_field_format_start(part: &str) -> bool {
    part == "\\*" || part.starts_with("\\*")
}

fn accept_if_format_switch<'a, I>(
    part: &'a str,
    parts: &mut I,
    text_format: &mut Option<FieldTextFormat>,
) -> Option<bool>
where
    I: Iterator<Item = &'a str>,
{
    accept_field_format_switch_for_tail(part, parts, text_format)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SequenceAction {
    Next,
    Current,
    Reset(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SequenceInstruction {
    identifier: String,
    action: SequenceAction,
    heading_reset: Option<u8>,
    hidden: bool,
    number_format: Option<PageNumberFormat>,
    text_format: Option<FieldTextFormat>,
}

fn sequence_instruction(instruction: &str) -> Option<SequenceInstruction> {
    sequence_instruction_with_reset_policy(instruction, false, false)
}

fn sequence_instruction_with_reset_policy(
    instruction: &str,
    allow_negative_reset: bool,
    allow_heading_reset: bool,
) -> Option<SequenceInstruction> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("SEQ") {
        return None;
    }
    let identifier = field_identifier_token(parts.next()?)?.to_string();
    let mut action = SequenceAction::Next;
    let mut action_seen = false;
    let mut heading_reset_seen = false;
    let mut heading_reset = None;
    let mut hidden = false;
    let mut number_format = None;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if accept_page_field_format_switch_for_tail(
            part,
            &mut parts,
            &mut number_format,
            &mut text_format,
        )? {
            continue;
        }
        if part.eq_ignore_ascii_case("\\n") {
            if action_seen {
                return None;
            }
            action_seen = true;
            action = SequenceAction::Next;
            continue;
        }
        if part.eq_ignore_ascii_case("\\c") {
            if action_seen {
                return None;
            }
            action_seen = true;
            action = SequenceAction::Current;
            continue;
        }
        if part.eq_ignore_ascii_case("\\h") {
            if hidden {
                return None;
            }
            hidden = true;
            continue;
        }
        if part.eq_ignore_ascii_case("\\s") {
            let level = parts.next()?;
            heading_reset = Some(accept_sequence_heading_reset(
                level,
                &mut heading_reset_seen,
                allow_heading_reset,
            )?);
            continue;
        }
        if let Some(level) = strip_ascii_switch_prefix(part, "\\s") {
            if level.is_empty() {
                return None;
            }
            heading_reset = Some(accept_sequence_heading_reset(
                level,
                &mut heading_reset_seen,
                allow_heading_reset,
            )?);
            continue;
        }
        if part.eq_ignore_ascii_case("\\r") {
            if action_seen {
                return None;
            }
            let reset = field_name_token(parts.next()?)?.parse::<i64>().ok()?;
            action_seen = true;
            action = SequenceAction::Reset(sequence_reset_value(reset, allow_negative_reset)?);
            continue;
        }
        if let Some(reset) = strip_ascii_switch_prefix(part, "\\r") {
            if reset.is_empty() || action_seen {
                return None;
            }
            action_seen = true;
            let reset = field_name_token(reset)?.parse::<i64>().ok()?;
            action = SequenceAction::Reset(sequence_reset_value(reset, allow_negative_reset)?);
            continue;
        }
        return None;
    }
    Some(SequenceInstruction {
        identifier,
        action,
        heading_reset,
        hidden,
        number_format,
        text_format,
    })
}

fn accept_sequence_heading_reset(
    value: &str,
    heading_reset_seen: &mut bool,
    allow_heading_reset: bool,
) -> Option<u8> {
    if !allow_heading_reset || *heading_reset_seen {
        return None;
    }
    let level = field_name_token(value)?.parse::<u8>().ok()?;
    if !(1..=9).contains(&level) {
        return None;
    }
    *heading_reset_seen = true;
    Some(level)
}

fn sequence_reset_value(value: i64, allow_negative: bool) -> Option<i64> {
    (allow_negative || value >= 0).then_some(value)
}

pub(crate) fn computed_preserved_sequence_reset_result(instruction: &str) -> Option<String> {
    let instruction = sequence_instruction(instruction)?;
    if instruction.heading_reset.is_some()
        || instruction.hidden
        || !matches!(instruction.action, SequenceAction::Reset(_))
    {
        return None;
    }
    computed_sequence_instruction_result(instruction, &mut HashMap::new())
}

fn computed_sequence_instruction_result(
    instruction: SequenceInstruction,
    counters: &mut HashMap<String, i64>,
) -> Option<String> {
    let value = match instruction.action {
        SequenceAction::Next => counters.get(&instruction.identifier).copied().unwrap_or(0) + 1,
        SequenceAction::Current => counters.get(&instruction.identifier).copied()?,
        SequenceAction::Reset(value) => value,
    };
    let text = if instruction.hidden {
        if value < 0 {
            return None;
        }
        String::new()
    } else {
        format_sequence_number(value, instruction.number_format)?
    };
    if !matches!(instruction.action, SequenceAction::Current) {
        counters.insert(instruction.identifier, value);
    }
    Some(apply_field_text_format(text, instruction.text_format))
}

fn format_sequence_number(value: i64, format: Option<PageNumberFormat>) -> Option<String> {
    let value = usize::try_from(value).ok()?;
    format_page_number(value, format)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListNumInstruction {
    reset_start: Option<i64>,
    number_format: Option<PageNumberFormat>,
    text_format: Option<FieldTextFormat>,
}

fn listnum_instruction(instruction: &str) -> Option<ListNumInstruction> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("LISTNUM") {
        return None;
    }
    let mut list_name_seen = false;
    let mut level_seen = false;
    let mut reset_start = None;
    let mut number_format = None;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if accept_page_field_format_switch_for_tail(
            part,
            &mut parts,
            &mut number_format,
            &mut text_format,
        )? {
            continue;
        }
        if part.eq_ignore_ascii_case("\\l") {
            accept_listnum_level_switch(parts.next()?, &mut level_seen)?;
            continue;
        }
        if let Some(level) = strip_ascii_switch_prefix(part, "\\l") {
            if level.is_empty() {
                return None;
            }
            accept_listnum_level_switch(level, &mut level_seen)?;
            continue;
        }
        if part.eq_ignore_ascii_case("\\s") {
            accept_listnum_start_switch(parts.next()?, &mut reset_start)?;
            continue;
        }
        if let Some(start) = strip_ascii_switch_prefix(part, "\\s") {
            if start.is_empty() {
                return None;
            }
            accept_listnum_start_switch(start, &mut reset_start)?;
            continue;
        }
        if part.starts_with('\\') || list_name_seen {
            return None;
        }
        let list_name = unquote_field_text(part);
        if !list_name.eq_ignore_ascii_case("NumberDefault")
            && !list_name.eq_ignore_ascii_case("LegalDefault")
        {
            return None;
        }
        list_name_seen = true;
    }
    Some(ListNumInstruction {
        reset_start,
        number_format,
        text_format,
    })
}

fn computed_listnum_instruction_result(
    instruction: ListNumInstruction,
    listnum_counter: &mut i64,
) -> Option<String> {
    let value = match instruction.reset_start {
        Some(value) => value,
        None => listnum_counter.checked_add(1)?,
    };
    let text = format_sequence_number(value, instruction.number_format)?;
    *listnum_counter = value;
    Some(apply_field_text_format(text, instruction.text_format))
}

pub(crate) fn computed_preserved_listnum_start_result(instruction: &str) -> Option<String> {
    let instruction = listnum_instruction(instruction)?;
    instruction.reset_start?;
    computed_listnum_instruction_result(instruction, &mut 0)
}

fn accept_listnum_level_switch(part: &str, level_seen: &mut bool) -> Option<()> {
    if *level_seen {
        return None;
    }
    let level = field_name_token(part)?.parse::<u8>().ok()?;
    if level != 1 {
        return None;
    }
    *level_seen = true;
    Some(())
}

fn accept_listnum_start_switch(part: &str, reset_start: &mut Option<i64>) -> Option<()> {
    let start = field_name_token(part)?.parse::<i64>().ok()?;
    if start < 0 || reset_start.replace(start).is_some() {
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{
        cardinal_page_number_text, computed_preserved_listnum_start_result,
        computed_preserved_note_local_ref_result, computed_preserved_note_local_style_ref_result,
        computed_preserved_sequence_reset_result, computed_reference_index_result,
        document_info_instruction, format_page_number, ordinal_page_number_text,
        preserved_note_local_ref_target, preserved_note_local_style_ref_target,
        style_ref_instruction, supports_context_free_display_field_syntax,
        supports_context_free_fill_in_field_syntax, supports_context_free_formula_field_syntax,
        supports_context_free_if_compare_field_syntax, supports_formula_field_syntax,
        supports_reference_index_marker_syntax, supports_toc_entry_field_syntax, PageNumberFormat,
    };
    use std::collections::HashMap;

    #[test]
    fn page_number_text_formats_cover_compound_values() {
        assert_eq!(
            cardinal_page_number_text(342).as_deref(),
            Some("three hundred forty-two")
        );
        assert_eq!(
            ordinal_page_number_text(321).as_deref(),
            Some("three hundred twenty-first")
        );
        assert_eq!(
            format_page_number(21, Some(PageNumberFormat::OrdText)).as_deref(),
            Some("twenty-first")
        );
        assert_eq!(
            format_page_number(21, Some(PageNumberFormat::ArabicDash)).as_deref(),
            Some("- 21 -")
        );
        assert_eq!(
            format_page_number(4, Some(PageNumberFormat::DecimalZero)).as_deref(),
            Some("04")
        );
        assert_eq!(
            format_page_number(1_005, Some(PageNumberFormat::CardText)).as_deref(),
            Some("one thousand five")
        );
    }

    #[test]
    fn formula_syntax_accepts_data_identifiers_and_rejects_malformed_bodies() {
        assert!(supports_formula_field_syntax(
            r#"= CustomerTotal \# "0.00""#
        ));
        assert!(supports_formula_field_syntax("= CustomerTotal + TaxTotal"));
        assert!(!supports_formula_field_syntax("= 1 +"));
        assert!(!supports_formula_field_syntax("= (1 + 2"));
        assert!(!supports_formula_field_syntax("= 1e+"));
    }

    #[test]
    fn context_free_formula_ownership_requires_context_independent_finite_results() {
        for instruction in [
            r#"= 10 / 4 \# "0.00""#,
            r#"= ROUND(AVERAGE(2; 4; 7); 1) \# "0.0""#,
            "= IF(1, 7, Missing + 1)",
        ] {
            assert!(supports_context_free_formula_field_syntax(instruction));
        }
        for instruction in [
            "= Amount + 1",
            "= SUM(LEFT)",
            "= A1 + 1",
            "= DEFINED(Known)",
            "= defined (Known)",
            "= IF(1, 7, DEFINED(Known))",
            "= 1 / 0",
            "= 1e309 + 1",
            "= 1 +",
            r#"QUOTE "not a formula""#,
        ] {
            assert!(!supports_context_free_formula_field_syntax(instruction));
        }
    }

    #[test]
    fn context_free_fill_in_ownership_requires_an_explicit_literal_default() {
        for instruction in [
            r#"FILLIN "Client?" \d "Acme""#,
            r#"FILLIN "Department?" \dops \* Upper"#,
            r#"FILLIN Project display prompt \d Client 42 \o \* Caps"#,
        ] {
            assert!(supports_context_free_fill_in_field_syntax(instruction));
        }
        for instruction in [
            r#"FILLIN "Client?""#,
            r#"FILLIN "Client?" \d \o"#,
            r#"FILLIN "broken prompt \d Acme"#,
            r#"ASK ClientCode "Client code?" \d "ac-42""#,
            r#"QUOTE "not a prompt""#,
        ] {
            assert!(!supports_context_free_fill_in_field_syntax(instruction));
        }
    }

    #[test]
    fn context_free_display_ownership_requires_computed_eq_or_advance_syntax() {
        for instruction in [
            r#"EQ \f(1,2)"#,
            r#"EQ \d \fo10 \li()"#,
            r#"ADVANCE \r"2" \d4 \* MERGEFORMAT"#,
        ] {
            assert!(supports_context_free_display_field_syntax(instruction));
        }
        for instruction in [
            r#"EQ \f(1,"#,
            "EQ plain text",
            r#"ADVANCE \z 2"#,
            r#"SYMBOL 183 \f Symbol"#,
            r#"MACROBUTTON RunReport "Run""#,
        ] {
            assert!(!supports_context_free_display_field_syntax(instruction));
        }
    }

    #[test]
    fn document_info_names_reject_malformed_quotes() {
        assert!(document_info_instruction(r#"DOCPROPERTY "Client Name""#).is_some());
        assert!(document_info_instruction(r#"DOCPROPERTY Client Name \* Caps"#).is_some());
        assert!(document_info_instruction(r#"DOCVARIABLE Client Code \* Upper"#).is_some());
        assert!(document_info_instruction(r#"DOCPROPERTY "Client Name"#).is_none());
        assert!(document_info_instruction(r#"INFO "Title"#).is_none());
        assert!(document_info_instruction(r#"DOCVARIABLE Client"Code""#).is_none());
    }

    #[test]
    fn document_info_date_formats_reject_malformed_quotes() {
        assert!(document_info_instruction(r#"CREATEDATE \@ "yyyy-MM-dd""#).is_some());
        assert!(document_info_instruction(r#"CREATEDATE \@"yyyy-MM-dd""#).is_some());
        assert!(document_info_instruction(r#"CREATEDATE \@ yyyy-MM-dd"#).is_some());
        assert!(document_info_instruction(r#"CREATEDATE \@ "yyyy-MM-dd"#).is_none());
        assert!(document_info_instruction(r#"CREATEDATE \@ yyyy-MM-dd""#).is_none());
        assert!(document_info_instruction(r#"CREATEDATE \@"yyyy-MM-dd"#).is_none());
    }

    #[test]
    fn preserved_note_local_ref_fields_use_only_bookmark_text() {
        let bookmarks = HashMap::from([
            ("FootLocal".to_string(), "alpha launch".to_string()),
            ("Count".to_string(), "12".to_string()),
            ("Amount".to_string(), "1250.5".to_string()),
        ]);
        for (instruction, target, expected) in [
            ("REF FootLocal", "FootLocal", "alpha launch"),
            (
                r#"REF FootLocal \h \! \* Caps"#,
                "FootLocal",
                "Alpha Launch",
            ),
            (r#"REF Count \* ROMAN"#, "Count", "XII"),
            (r##"REF Amount \# "$#,##0.00""##, "Amount", "$1,250.50"),
        ] {
            assert_eq!(
                preserved_note_local_ref_target(instruction).as_deref(),
                Some(target),
                "{instruction}"
            );
            assert_eq!(
                computed_preserved_note_local_ref_result(instruction, &bookmarks).as_deref(),
                Some(expected),
                "{instruction}"
            );
        }

        for instruction in [
            r#"REF FootLocal \f"#,
            r#"REF FootLocal \p"#,
            r#"REF FootLocal \n"#,
            r#"REF FootLocal \w"#,
            r#"REF FootLocal \r"#,
            r#"REF FootLocal \d ".""#,
            r#"REF FootLocal \x"#,
            "FootLocal",
        ] {
            assert_eq!(preserved_note_local_ref_target(instruction), None);
            assert_eq!(
                computed_preserved_note_local_ref_result(instruction, &bookmarks),
                None
            );
        }
        assert_eq!(
            computed_preserved_note_local_ref_result("REF Missing", &bookmarks),
            None
        );
        assert_eq!(
            computed_preserved_note_local_ref_result(r#"REF FootLocal \# "0.00""#, &bookmarks,),
            None
        );
    }

    #[test]
    fn style_ref_names_reject_malformed_quotes() {
        assert!(style_ref_instruction(r#"STYLEREF "Heading 1""#).is_some());
        assert!(style_ref_instruction(r#"STYLEREF "Heading 1"#).is_none());
        assert!(style_ref_instruction(r#"STYLEREF Heading"1""#).is_none());
        assert!(style_ref_instruction(r#"STYLEREF "\Heading 1""#).is_none());
    }

    #[test]
    fn preserved_note_local_style_refs_use_plain_paragraph_text_or_position() {
        for (instruction, target, before, expected) in [
            ("STYLEREF Heading1", "Heading1", true, "Alpha heading"),
            (
                r#"STYLEREF "Heading 1" \* Upper"#,
                "Heading 1",
                true,
                "ALPHA HEADING",
            ),
            (r#"STYLEREF \p Callout \* Caps"#, "Callout", false, "Below"),
            (r#"STYLEREF Callout \p"#, "Callout", true, "above"),
        ] {
            assert_eq!(
                preserved_note_local_style_ref_target(instruction).as_deref(),
                Some(target),
                "{instruction}"
            );
            assert_eq!(
                computed_preserved_note_local_style_ref_result(
                    instruction,
                    "  Alpha\t heading  ",
                    before,
                )
                .as_deref(),
                Some(expected),
                "{instruction}"
            );
        }

        for instruction in [
            r#"STYLEREF NumberedBody \n"#,
            r#"STYLEREF NumberedBody \r"#,
            r#"STYLEREF NumberedBody \w"#,
            r#"STYLEREF NumberedBody \n\t"#,
            r#"STYLEREF "Broken Style"#,
            r#"STYLEREF Heading1 \x"#,
            "Heading1",
        ] {
            assert_eq!(
                preserved_note_local_style_ref_target(instruction),
                None,
                "{instruction}"
            );
            assert_eq!(
                computed_preserved_note_local_style_ref_result(instruction, "Alpha heading", true,),
                None,
                "{instruction}"
            );
        }
        assert_eq!(
            computed_preserved_note_local_style_ref_result("STYLEREF Heading1", " \t\n ", true,),
            None
        );
    }

    #[test]
    fn preserved_sequence_resets_are_visible_and_context_free() {
        for (instruction, result) in [
            (r#"SEQ Figure \r 7"#, "7"),
            (r#"SEQ Appendix \r31 \* Hex"#, "1F"),
            (
                r#"SEQ Invoice \r "21" \* DollarText \* Upper"#,
                "TWENTY-ONE AND 00/100",
            ),
        ] {
            assert_eq!(
                computed_preserved_sequence_reset_result(instruction).as_deref(),
                Some(result),
                "{instruction}"
            );
        }

        for instruction in [
            "SEQ Figure",
            r#"SEQ Figure \n"#,
            r#"SEQ Figure \c"#,
            r#"SEQ Figure \s 1"#,
            r#"SEQ Figure \r 7 \s 1"#,
            r#"SEQ Figure \r 7 \h"#,
            r#"SEQ Figure \r -1"#,
            r#"SEQ Figure \r"#,
            r#"SEQ Figure \r 7 \x"#,
        ] {
            assert_eq!(
                computed_preserved_sequence_reset_result(instruction),
                None,
                "{instruction}"
            );
        }
    }

    #[test]
    fn preserved_listnum_starts_are_explicit_and_context_free() {
        for (instruction, result) in [
            (r#"LISTNUM \s 7"#, "7"),
            (r#"LISTNUM NumberDefault \s "4""#, "4"),
            (r#"LISTNUM NumberDefault \s4 \* ROMAN"#, "IV"),
            (
                r#"LISTNUM NumberDefault \l "1" \s 21 \* DollarText \* Upper"#,
                "TWENTY-ONE AND 00/100",
            ),
            (r#"LISTNUM LegalDefault \l1 \s31 \* Hex"#, "1F"),
        ] {
            assert_eq!(
                computed_preserved_listnum_start_result(instruction).as_deref(),
                Some(result),
                "{instruction}"
            );
        }

        for instruction in [
            "LISTNUM",
            "LISTNUM NumberDefault",
            "AUTONUM",
            r#"LISTNUM CustomList \s 4"#,
            r#"LISTNUM NumberDefault \l 2 \s 4"#,
            r#"LISTNUM NumberDefault \s 4 \s 5"#,
            r#"LISTNUM NumberDefault \s -1"#,
            r#"LISTNUM NumberDefault \s"#,
            r#"LISTNUM NumberDefault \s 4 \x"#,
        ] {
            assert_eq!(
                computed_preserved_listnum_start_result(instruction),
                None,
                "{instruction}"
            );
        }
    }

    #[test]
    fn reference_index_categories_reject_malformed_quotes() {
        assert!(computed_reference_index_result(r#"TA \l "Case" \c "1""#).is_some());
        assert!(computed_reference_index_result(r#"TA \l "Case" \c "1"#).is_none());
        assert!(computed_reference_index_result(r#"TA \l "Case" \c"1"#).is_none());
    }

    #[test]
    fn reference_index_markers_accept_field_text_format_switches() {
        assert_eq!(
            computed_reference_index_result(r#"RD "chapter2.docx" \* Upper"#).as_deref(),
            Some("")
        );
        assert_eq!(
            computed_reference_index_result(r#"TA \l "Case" \*Lower"#).as_deref(),
            Some("")
        );
        assert_eq!(
            computed_reference_index_result(r#"XE "Mercury" \t "See planets" \* FirstCap"#)
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn reference_index_syntax_support_matches_marker_forms() {
        assert!(supports_reference_index_marker_syntax(
            r#"RD "chapter2.docx" \* Upper"#
        ));
        assert!(supports_reference_index_marker_syntax(
            r#"TA \l "Case" \*Lower"#
        ));
        assert!(supports_reference_index_marker_syntax(
            r#"XE "Mercury" \t "See planets" \* FirstCap"#
        ));
        assert!(!supports_reference_index_marker_syntax(
            r#"TA \l "Case" \c"1"#
        ));
    }

    #[test]
    fn toc_entry_syntax_support_matches_tc_forms() {
        assert!(supports_toc_entry_field_syntax(r#"TC "Entry" \f A \l 2"#));
        assert!(supports_toc_entry_field_syntax(
            r#"TC "Entry" \f A \l 2 \* Upper"#
        ));
        assert!(supports_toc_entry_field_syntax(r#"TC Entry \n"#));
        assert!(!supports_toc_entry_field_syntax(r#"TC "Entry" \l "2"#));
    }

    #[test]
    fn context_free_if_compare_ownership_requires_literal_operands() {
        for instruction in [
            r#"IF 1 = 1 "ship" "hold" \* Upper"#,
            r#"IF "A=B"="A=B" yes no"#,
            r#"COMPARE "A*" = "AB" \* MERGEFORMAT"#,
            "COMPARE 5 > 3",
        ] {
            assert!(supports_context_free_if_compare_field_syntax(instruction));
        }
        for instruction in [
            r#"IF Gate = "Ready" "ship" "hold""#,
            r#"COMPARE CustomerTier = "Gold""#,
            "COMPARE 1e309 > 0",
            r#"IF 1 = 1 "broken"#,
            r#"QUOTE "not a comparison""#,
        ] {
            assert!(!supports_context_free_if_compare_field_syntax(instruction));
        }
    }
}
