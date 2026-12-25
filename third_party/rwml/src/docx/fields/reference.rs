use super::*;

fn preserved_note_local_ref_instruction(instruction: &str) -> Option<RefInstruction> {
    let spec = ref_instruction(instruction)?;
    (!spec.note_reference
        && !spec.sequence_separator
        && !spec.relative
        && !spec.paragraph_number
        && !spec.full_context_number
        && !spec.relative_context_number
        && !spec.suppress_non_numeric)
        .then_some(spec)
}

pub(crate) fn preserved_note_local_ref_target(instruction: &str) -> Option<String> {
    Some(preserved_note_local_ref_instruction(instruction)?.target)
}

pub(crate) fn computed_preserved_note_local_ref_result(
    instruction: &str,
    bookmarks: &HashMap<String, String>,
) -> Option<String> {
    let spec = preserved_note_local_ref_instruction(instruction)?;
    let text = bookmarks.get(&spec.target)?;
    let result = computed_ref_bookmark_text_result(
        text,
        spec.number_format,
        spec.number_picture.as_deref(),
    )?;
    Some(apply_field_text_format(result, spec.text_format))
}

pub(super) fn computed_ref_bookmark_text_result(
    text: &str,
    number_format: Option<PageNumberFormat>,
    number_picture: Option<&str>,
) -> Option<String> {
    if let Some(picture) = number_picture {
        let value = text.trim().parse::<f64>().ok()?;
        return super::formula::format_formula_number(value, picture);
    }
    if let Some(format) = number_format {
        let number = text.trim().parse::<usize>().ok()?;
        return format_page_number(number, Some(format));
    }
    Some(text.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RefInstruction {
    pub(super) target: String,
    pub(super) number_format: Option<PageNumberFormat>,
    pub(super) number_picture: Option<String>,
    pub(super) text_format: Option<FieldTextFormat>,
    pub(super) note_reference: bool,
    pub(super) sequence_separator: bool,
    pub(super) sequence_separator_value: Option<String>,
    pub(super) relative: bool,
    pub(super) paragraph_number: bool,
    pub(super) full_context_number: bool,
    pub(super) relative_context_number: bool,
    pub(super) suppress_non_numeric: bool,
}

pub(super) fn ref_instruction(instruction: &str) -> Option<RefInstruction> {
    ref_instruction_from_syntax(ref_field_syntax(instruction)?)
}

fn ref_instruction_from_syntax(
    syntax: crate::annotation::RefFieldSyntax,
) -> Option<RefInstruction> {
    Some(RefInstruction {
        target: syntax.target,
        number_format: syntax
            .number_format
            .map(page_number_format_from_field_format),
        number_picture: syntax.number_picture,
        text_format: syntax.text_format,
        note_reference: syntax.note_reference,
        sequence_separator: syntax.sequence_separator,
        sequence_separator_value: syntax.sequence_separator_value,
        relative: syntax.relative,
        paragraph_number: syntax.paragraph_number,
        full_context_number: syntax.full_context_number,
        relative_context_number: syntax.relative_context_number,
        suppress_non_numeric: syntax.suppress_non_numeric,
    })
}
