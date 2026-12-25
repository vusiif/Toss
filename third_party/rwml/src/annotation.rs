//! Annotation types extracted from Word documents.

/// Kind of note recovered from a Word document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    /// Footnote content.
    Footnote,
    /// Endnote content.
    Endnote,
}

/// Known Word field instruction classes rwml distinguishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    /// `HYPERLINK`.
    Hyperlink,
    /// Current-page field. Trusted structural/rendered `.docx` body contexts
    /// compute a current page value; broader layout-derived cases preserve
    /// cached display text.
    Page,
    /// `TOC`.
    Toc,
    /// `FILENAME`.
    Filename,
    /// `MERGEFIELD`.
    MergeField,
    /// `REF`.
    Ref,
    /// `PAGEREF`.
    PageRef,
    /// `NOTEREF` (and legacy `FTNREF`).
    NoteRef,
    /// `TC` table-of-contents entry markers. Supported literal marker fields
    /// compute as hidden output and feed matching `TOC \f` fields; unsupported
    /// marker syntax preserves cached text with no computed result.
    TocEntry,
    /// `SEQ`. Deterministic source-order forms compute; unsupported sequence
    /// syntax preserves cached text without mutating later counters.
    Sequence,
    /// Cached display fields for document information, date/time, and document
    /// statistics such as `DATE`, `AUTHOR`, `DOCPROPERTY`, or `NUMPAGES`.
    DocumentInfo(String),
    /// Named dynamic/control fields, including deterministic literal
    /// expression fields (`=`, `IF`, `QUOTE`, `COMPARE`), explicit-default
    /// prompt fields (`FILLIN`, `ASK`), literal bookmark assignment (`SET`),
    /// and merge-control fields (`NEXT`, `NEXTIF`, `SKIPIF`) where rwml can
    /// compute a side-effect-free result.
    Dynamic(String),
    /// Fields that insert or link external/package/application content that rwml
    /// does not evaluate yet, such as `INCLUDETEXT`, `INCLUDEPICTURE`, `LINK`,
    /// `EMBED`, `DATABASE`, `DDE`, `DDEAUTO`, `IMPORT`, `INCLUDE`, `AUTOTEXT`,
    /// or `AUTOTEXTLIST`.
    InsertedContent(String),
    /// Mail-merge helper fields beyond `MERGEFIELD`, such as `ADDRESSBLOCK`,
    /// `GREETINGLINE`, `MERGEREC`, or `MERGESEQ`.
    MailMerge(String),
    /// Bibliography, citation, index, reference-document, and table-of-authorities
    /// fields. Simple literal `RD`, `TA`, and `XE` marker fields, including
    /// quoted or switch-bounded unquoted `TA`/`XE` marker operands, compute as
    /// hidden output; generated bibliography, index, and table-of-authorities
    /// fields preserve cached display text until native generation is broader.
    ReferenceIndex(String),
    /// Automatic numbering and list-number fields. Plain `AUTONUM` computes
    /// source-order values with common number-format switches and the
    /// documented separator switch, including unquoted or quoted one-character
    /// separators; standalone plain/neutral `AUTONUMLGL`, `AUTONUMOUT`, and
    /// `BIDIOUTLINE` compute on the same source-order counter; level-1 bare
    /// `LISTNUM` and quoted or unquoted `LISTNUM NumberDefault`/`LegalDefault`
    /// compute source-order values with common
    /// number-format switches, neutral field-format switches, and starts/resets;
    /// richer outline/list fields preserve cached display text until native
    /// automatic-numbering evaluation is broader.
    Numbering(String),
    /// Document-structure fields such as `REVNUM`, `SECTION`, `SECTIONPAGES`,
    /// or `STYLEREF`. Deterministic structural/style-reference subsets compute;
    /// broader layout-derived cases preserve cached display text.
    DocumentStructure(String),
    /// Display and layout fields such as `ADVANCE`, `EQ`, or `SYMBOL`.
    /// Deterministic hidden-output or plain-text subsets compute; remaining
    /// visual/layout cases preserve cached display text.
    Display(String),
    /// Action and automation fields such as `GOTOBUTTON`, `MACROBUTTON`, or
    /// `PRINT`. Display-text or hidden-output subsets compute without executing
    /// navigation, macros, printer, or PostScript side effects.
    Action(String),
    /// Opaque compatibility/private fields whose cached text is preserved but
    /// whose payload is not interpreted, such as `PRIVATE`, `ADDIN`, `DATA`,
    /// `GLOSSARY`, or `HTMLACTIVEX`.
    Compatibility(String),
    /// Barcode-generation fields whose cached visible text is preserved but
    /// whose barcode image generation is not evaluated, such as
    /// `BARCODE`, `DISPLAYBARCODE`, or `MERGEBARCODE`.
    Barcode(String),
    /// Legacy Word form fields such as `FORMTEXT`, `FORMCHECKBOX`, or
    /// `FORMDROPDOWN`. Deterministic `w:ffData` current/default values compute;
    /// broader protected-form behavior preserves cached display text.
    FormField(String),
    /// Any field instruction whose first token is not one of rwml's named
    /// classes yet.
    Unknown(String),
}

impl FieldKind {
    /// Classify a normalized or raw Word field instruction by its first token.
    pub fn from_instruction(instruction: &str) -> Self {
        let token = instruction
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches('"')
            .to_ascii_uppercase();
        match token.as_str() {
            "HYPERLINK" => FieldKind::Hyperlink,
            "PAGE" => FieldKind::Page,
            "TOC" => FieldKind::Toc,
            "FILENAME" => FieldKind::Filename,
            "MERGEFIELD" => FieldKind::MergeField,
            "REF" => FieldKind::Ref,
            "PAGEREF" => FieldKind::PageRef,
            "NOTEREF" | "FTNREF" => FieldKind::NoteRef,
            "TC" => FieldKind::TocEntry,
            "SEQ" => FieldKind::Sequence,
            _ if is_document_info_field(&token) => FieldKind::DocumentInfo(token),
            _ if is_dynamic_field(&token) => FieldKind::Dynamic(token),
            _ if is_inserted_content_field(&token) => FieldKind::InsertedContent(token),
            _ if is_mail_merge_field(&token) => FieldKind::MailMerge(token),
            _ if is_reference_index_field(&token) => FieldKind::ReferenceIndex(token),
            _ if is_numbering_field(&token) => FieldKind::Numbering(token),
            _ if is_document_structure_field(&token) => FieldKind::DocumentStructure(token),
            _ if is_display_field(&token) => FieldKind::Display(token),
            _ if is_action_field(&token) => FieldKind::Action(token),
            _ if is_compatibility_field(&token) => FieldKind::Compatibility(token),
            _ if is_barcode_field(&token) => FieldKind::Barcode(token),
            _ if is_legacy_form_field(&token) => FieldKind::FormField(token),
            _ => FieldKind::Unknown(token),
        }
    }
}

pub(crate) fn is_neutral_field_format_switch(part: &str) -> bool {
    part.eq_ignore_ascii_case("MERGEFORMAT")
        || part.eq_ignore_ascii_case("MERGEFORMATINET")
        || part.eq_ignore_ascii_case("CHARFORMAT")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldTextFormat {
    Upper,
    Lower,
    Caps,
    FirstCap,
}
pub(crate) fn apply_field_text_format(text: String, format: Option<FieldTextFormat>) -> String {
    match format {
        Some(FieldTextFormat::Upper) => text.to_uppercase(),
        Some(FieldTextFormat::Lower) => text.to_lowercase(),
        Some(FieldTextFormat::Caps) => capitalize_words(&text),
        Some(FieldTextFormat::FirstCap) => capitalize_first_word(&text),
        None => text,
    }
}
fn capitalize_first_word(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for ch in text.chars() {
        if !changed && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
            changed = true;
        } else {
            out.push(ch);
        }
    }
    out
}
fn capitalize_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_word_start = true;
    for ch in text.chars() {
        if ch.is_alphabetic() {
            if at_word_start {
                out.extend(ch.to_uppercase());
            } else {
                out.push(ch);
            }
            at_word_start = false;
        } else {
            out.push(ch);
            at_word_start = !ch.is_alphanumeric();
        }
    }
    out
}

pub(crate) fn field_text_format_switch(part: &str) -> Option<FieldTextFormat> {
    if part.eq_ignore_ascii_case("Upper") {
        Some(FieldTextFormat::Upper)
    } else if part.eq_ignore_ascii_case("Lower") {
        Some(FieldTextFormat::Lower)
    } else if part.eq_ignore_ascii_case("Caps") {
        Some(FieldTextFormat::Caps)
    } else if part.eq_ignore_ascii_case("FirstCap") {
        Some(FieldTextFormat::FirstCap)
    } else {
        None
    }
}

pub(crate) fn accept_field_text_format_switch(
    part: &str,
    text_format: &mut Option<FieldTextFormat>,
) -> bool {
    if is_neutral_field_format_switch(part) {
        return true;
    }
    field_text_format_switch(part).is_some_and(|format| text_format.replace(format).is_none())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldNumberFormat {
    Arabic,
    ArabicDash,
    AlphabeticLower,
    AlphabeticUpper,
    RomanLower,
    RomanUpper,
    Ordinal,
    CardText,
    OrdText,
    Hex,
    DollarText,
}

pub(crate) fn field_number_format_switch(part: &str) -> Option<FieldNumberFormat> {
    match part {
        _ if part.eq_ignore_ascii_case("Arabic") => Some(FieldNumberFormat::Arabic),
        "alphabetic" => Some(FieldNumberFormat::AlphabeticLower),
        "ALPHABETIC" => Some(FieldNumberFormat::AlphabeticUpper),
        "roman" => Some(FieldNumberFormat::RomanLower),
        "ROMAN" => Some(FieldNumberFormat::RomanUpper),
        _ if part.eq_ignore_ascii_case("Ordinal") => Some(FieldNumberFormat::Ordinal),
        _ if part.eq_ignore_ascii_case("CardText") => Some(FieldNumberFormat::CardText),
        _ if part.eq_ignore_ascii_case("OrdText") => Some(FieldNumberFormat::OrdText),
        _ if part.eq_ignore_ascii_case("ArabicDash") => Some(FieldNumberFormat::ArabicDash),
        _ if part.eq_ignore_ascii_case("Hex") => Some(FieldNumberFormat::Hex),
        _ if part.eq_ignore_ascii_case("DollarText") => Some(FieldNumberFormat::DollarText),
        _ => None,
    }
}

pub(crate) fn accept_field_number_format_switch(
    part: &str,
    number_format: &mut Option<FieldNumberFormat>,
) -> bool {
    if is_neutral_field_format_switch(part) {
        return true;
    }
    field_number_format_switch(part).is_some_and(|format| number_format.replace(format).is_none())
}

pub(crate) fn accept_general_format_switch<'a, I>(
    part: &'a str,
    parts: &mut I,
    accept: impl FnOnce(&str) -> bool,
) -> Option<bool>
where
    I: Iterator<Item = &'a str>,
{
    if part == "\\*" {
        return accept(parts.next()?).then_some(true);
    }
    if let Some(format) = part.strip_prefix("\\*") {
        return accept(format).then_some(true);
    }
    Some(false)
}

pub(crate) fn strip_ascii_switch_prefix<'a>(part: &'a str, switch: &str) -> Option<&'a str> {
    let prefix = part.get(..switch.len())?;
    prefix
        .eq_ignore_ascii_case(switch)
        .then_some(&part[switch.len()..])
}

pub(crate) fn field_name_token(value: &str) -> Option<&str> {
    let value = value.trim();
    let value = match (value.starts_with('"'), value.ends_with('"')) {
        (true, true) if value.len() >= 2 => &value[1..value.len() - 1],
        (true, _) | (_, true) => return None,
        (false, false) => value,
    }
    .trim();
    if value.is_empty() || value.starts_with('\\') || value.contains('"') {
        return None;
    }
    Some(value)
}

pub(crate) fn field_identifier_token(value: &str) -> Option<&str> {
    let value = field_name_token(value)?;
    (!value.chars().any(char::is_whitespace)).then_some(value)
}

pub(crate) fn field_name_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    if first.starts_with('\\') {
        return None;
    }
    let first_name = field_name_token(first)?;
    if field_quoted_literal_token(first).is_some() {
        return Some(first_name.to_string());
    }

    let mut name = first_name.to_string();
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        let part = parts.next()?;
        if part.contains('"') {
            return None;
        }
        let part = field_name_token(part)?;
        name.push(' ');
        name.push_str(part);
    }
    Some(name)
}

pub(crate) fn field_literal_token(value: &str) -> Option<&str> {
    let value = value.trim();
    let value = match (value.starts_with('"'), value.ends_with('"')) {
        (true, true) if value.len() >= 2 => &value[1..value.len() - 1],
        (true, _) | (_, true) => return None,
        (false, false) => value,
    };
    (!value.contains('"')).then_some(value)
}

pub(crate) fn field_quoted_literal_token(value: &str) -> Option<&str> {
    let value = value.trim();
    value.starts_with('"').then(|| field_literal_token(value))?
}

pub(crate) fn field_non_empty_quoted_literal_token(value: &str) -> Option<&str> {
    let value = field_quoted_literal_token(value)?;
    (!value.is_empty()).then_some(value)
}

pub(crate) fn field_non_switch_literal_token(value: &str) -> Option<&str> {
    let value = field_literal_token(value)?;
    (!value.starts_with('\\')).then_some(value)
}

pub(crate) fn field_non_empty_non_switch_literal_token(value: &str) -> Option<&str> {
    let value = field_non_switch_literal_token(value)?;
    (!value.is_empty()).then_some(value)
}

pub(crate) fn hyperlink_field_target(instruction: &str) -> Option<String> {
    let text = instruction.trim_start();
    let field_name_len = "HYPERLINK".len();
    let field_name = text.get(..field_name_len)?;
    if !field_name.eq_ignore_ascii_case("HYPERLINK") {
        return None;
    }
    let after_name = text.get(field_name_len..)?;
    if matches!(after_name.chars().next(), Some(ch) if !ch.is_whitespace()) {
        return None;
    }
    let after_name = after_name.trim_start();
    if after_name.starts_with('\\')
        && !after_name
            .get(..2)
            .is_some_and(|switch| switch.eq_ignore_ascii_case("\\l"))
    {
        return None;
    }
    let target_start = after_name.find('"')?;
    let rest = &after_name[target_start + 1..];
    let target_end = rest.find('"')?;
    let tail = &rest[target_end + 1..];
    if !hyperlink_tail_syntax(tail) {
        return None;
    }
    let target = rest[..target_end].trim();
    (!target.is_empty()).then(|| target.to_string())
}

fn hyperlink_tail_syntax(tail: &str) -> bool {
    let tokens = instruction_parts(tail);
    let mut parts = tokens.iter().map(String::as_str).peekable();
    while let Some(part) = parts.next() {
        if !part.starts_with('\\') || part.contains('"') {
            return false;
        }
        let lower = part.to_ascii_lowercase();
        if matches!(lower.as_str(), "\\m" | "\\n") {
            continue;
        }
        if part.len() > 2 && matches!(lower.get(..2), Some("\\l") | Some("\\o") | Some("\\t")) {
            if field_non_empty_non_switch_literal_token(&part[2..]).is_none() {
                return false;
            }
            continue;
        }
        if matches!(lower.as_str(), "\\l" | "\\o" | "\\t") {
            if !hyperlink_tail_value_syntax(&mut parts) {
                return false;
            }
            continue;
        }
        return false;
    }
    true
}

fn hyperlink_tail_value_syntax<'a>(
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> bool {
    let Some(value) = parts.next() else {
        return false;
    };
    if field_non_empty_non_switch_literal_token(value).is_none() {
        return false;
    }
    if field_quoted_literal_token(value).is_some() {
        return true;
    }
    while let Some(value) = parts.peek().copied() {
        if value.starts_with('\\') {
            break;
        }
        let Some(value) = parts.next() else {
            return false;
        };
        if field_quoted_literal_token(value).is_some()
            || field_non_empty_non_switch_literal_token(value).is_none()
        {
            return false;
        }
    }
    true
}

pub(crate) fn merge_field_syntax(instruction: &str) -> bool {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str).peekable();
    let Some(kind) = parts.next() else {
        return false;
    };
    if !kind.eq_ignore_ascii_case("MERGEFIELD") {
        return false;
    }
    let Some(first) = parts.next() else {
        return false;
    };
    if field_name_operand(first, &mut parts).is_none() {
        return false;
    }
    merge_field_tail_syntax(&mut parts)
}

fn merge_field_tail_syntax<'a, I>(parts: &mut std::iter::Peekable<I>) -> bool
where
    I: Iterator<Item = &'a str>,
{
    while let Some(part) = parts.next() {
        let Some(accepted) = accept_field_diagnostic_format_switch_syntax(part, parts) else {
            return false;
        };
        if accepted {
            continue;
        }
        if part.eq_ignore_ascii_case("\\b") || part.eq_ignore_ascii_case("\\f") {
            if !merge_field_text_switch_operand_syntax(parts) {
                return false;
            }
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\b")
            .or_else(|| strip_ascii_switch_prefix(part, "\\f"))
        {
            if value.is_empty() || field_non_empty_non_switch_literal_token(value).is_none() {
                return false;
            }
            continue;
        }
        return false;
    }
    true
}

fn merge_field_text_switch_operand_syntax<'a, I>(parts: &mut std::iter::Peekable<I>) -> bool
where
    I: Iterator<Item = &'a str>,
{
    let Some(first) = parts.next() else {
        return false;
    };
    if field_non_empty_quoted_literal_token(first).is_some() {
        return true;
    }
    if field_non_empty_non_switch_literal_token(first).is_none() {
        return false;
    }
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        if field_quoted_literal_token(part).is_some()
            || field_non_empty_non_switch_literal_token(part).is_none()
        {
            return false;
        }
        parts.next();
    }
    true
}

/// Whether a legacy form field carries only the format switches it allows.
pub(crate) fn is_legacy_form_field_instruction(instruction: &str) -> bool {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let Some(kind) = parts.next() else {
        return false;
    };
    if !["FORMCHECKBOX", "FORMDROPDOWN", "FORMTEXT"]
        .iter()
        .any(|known| kind.eq_ignore_ascii_case(known))
    {
        return false;
    }
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if accept_field_text_format_syntax(part, &mut parts, &mut text_format) != Some(true) {
            return false;
        }
    }
    true
}

fn accept_field_text_format_syntax<'a, I>(
    part: &'a str,
    parts: &mut I,
    text_format: &mut Option<FieldTextFormat>,
) -> Option<bool>
where
    I: Iterator<Item = &'a str>,
{
    accept_general_format_switch(part, parts, |format| {
        accept_field_text_format_switch(format, text_format)
    })
}

fn accept_field_diagnostic_format_switch_syntax<'a, I>(part: &'a str, parts: &mut I) -> Option<bool>
where
    I: Iterator<Item = &'a str>,
{
    accept_general_format_switch(part, parts, |format| {
        field_diagnostic_format_switch_syntax(format)
    })
}

fn field_diagnostic_format_switch_syntax(part: &str) -> bool {
    let mut text_format = None;
    let mut number_format = None;
    accept_field_text_format_switch(part.trim(), &mut text_format)
        || accept_field_number_format_switch(part.trim(), &mut number_format)
}

pub(crate) fn formula_field_expression_syntax(instruction: &str) -> bool {
    formula_field_expression(instruction)
        .as_deref()
        .is_some_and(formula_expression_shape_syntax)
}

fn formula_field_expression(instruction: &str) -> Option<String> {
    let body = instruction.trim().strip_prefix('=')?;
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    let tokens = instruction_parts(body);
    let Some(format_switch) = formula_field_number_format_switch(&tokens) else {
        if let Some(tail_index) = tokens.iter().position(|part| is_field_format_start(part)) {
            if tail_index == 0 {
                return None;
            }
            let mut tail = tokens[tail_index..].iter().map(String::as_str);
            return formula_field_general_format_tail(&mut tail)
                .then(|| tokens[..tail_index].join(" "));
        }
        return Some(body.to_string());
    };
    let (format_index, tail_start) = match format_switch {
        FormulaFieldNumberFormatSwitch::Separate(format_index) => {
            let tail_start =
                formula_field_number_format_picture_operand(&tokens, format_index + 1)?;
            (format_index, tail_start)
        }
        FormulaFieldNumberFormatSwitch::Compact { index, picture } => {
            if !formula_field_number_format_picture(&picture) {
                return None;
            }
            (index, index + 1)
        }
    };
    if format_index == 0 {
        return None;
    }
    let mut tail = tokens[tail_start..].iter().map(String::as_str);
    formula_field_format_tail(&mut tail).then(|| tokens[..format_index].join(" "))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormulaParenKind {
    Group,
    Function,
}

#[derive(Debug, Clone, Copy)]
struct FormulaParenFrame {
    kind: FormulaParenKind,
    saw_operand: bool,
}

fn formula_expression_shape_syntax(expression: &str) -> bool {
    let chars = expression.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    let mut expecting_operand = true;
    let mut frames = Vec::<FormulaParenFrame>::new();

    while index < chars.len() {
        if chars[index].is_whitespace() {
            index += 1;
            continue;
        }
        let ch = chars[index];
        if expecting_operand {
            match ch {
                '+' | '-' => {
                    index += 1;
                }
                '(' => {
                    frames.push(FormulaParenFrame {
                        kind: FormulaParenKind::Group,
                        saw_operand: false,
                    });
                    index += 1;
                }
                ')' => {
                    if !close_formula_expression_frame(&mut frames, true, &mut expecting_operand) {
                        return false;
                    }
                    index += 1;
                }
                _ if ch.is_ascii_digit() || ch == '.' => {
                    let Some(next) = formula_expression_number_end(&chars, index) else {
                        return false;
                    };
                    index = next;
                    formula_expression_mark_operand(&mut frames, &mut expecting_operand);
                }
                _ if is_formula_shape_identifier_start(ch) => {
                    let (next, identifier_only) = formula_expression_operand_end(&chars, index);
                    index = skip_formula_expression_ws(&chars, next);
                    if identifier_only && chars.get(index) == Some(&'(') {
                        frames.push(FormulaParenFrame {
                            kind: FormulaParenKind::Function,
                            saw_operand: false,
                        });
                        index += 1;
                        expecting_operand = true;
                    } else {
                        formula_expression_mark_operand(&mut frames, &mut expecting_operand);
                    }
                }
                _ => return false,
            }
            continue;
        }

        match ch {
            '+' | '-' | '*' | '/' | '^' => {
                expecting_operand = true;
                index += 1;
            }
            '<' | '>' | '=' => {
                expecting_operand = true;
                index += formula_expression_comparison_operator_len(&chars, index);
            }
            ',' | ';' => {
                if !matches!(
                    frames.last(),
                    Some(FormulaParenFrame {
                        kind: FormulaParenKind::Function,
                        ..
                    })
                ) {
                    return false;
                }
                expecting_operand = true;
                index += 1;
            }
            ')' => {
                if !close_formula_expression_frame(&mut frames, false, &mut expecting_operand) {
                    return false;
                }
                index += 1;
            }
            _ => return false,
        }
    }

    !expecting_operand && frames.is_empty()
}

fn formula_expression_mark_operand(frames: &mut [FormulaParenFrame], expecting_operand: &mut bool) {
    if let Some(frame) = frames.last_mut() {
        frame.saw_operand = true;
    }
    *expecting_operand = false;
}

fn close_formula_expression_frame(
    frames: &mut Vec<FormulaParenFrame>,
    empty_operand: bool,
    expecting_operand: &mut bool,
) -> bool {
    let Some(frame) = frames.pop() else {
        return false;
    };
    if empty_operand && (frame.kind != FormulaParenKind::Function || frame.saw_operand) {
        return false;
    }
    formula_expression_mark_operand(frames, expecting_operand);
    true
}

fn formula_expression_number_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    let mut saw_digit = false;
    let mut saw_dot = false;
    while let Some(ch) = chars.get(index).copied() {
        if ch.is_ascii_digit() {
            saw_digit = true;
            index += 1;
        } else if ch == '.' && !saw_dot {
            saw_dot = true;
            index += 1;
        } else {
            break;
        }
    }
    if !saw_digit {
        return None;
    }
    if chars.get(index).is_some_and(|ch| matches!(ch, 'e' | 'E')) {
        index += 1;
        if chars.get(index).is_some_and(|ch| matches!(ch, '+' | '-')) {
            index += 1;
        }
        let exponent_start = index;
        while chars.get(index).is_some_and(|ch| ch.is_ascii_digit()) {
            index += 1;
        }
        if index == exponent_start {
            return None;
        }
    }
    Some(index)
}

fn formula_expression_operand_end(chars: &[char], start: usize) -> (usize, bool) {
    let mut index = start;
    let mut identifier_only = true;
    while let Some(ch) = chars.get(index).copied() {
        if ch.is_whitespace()
            || matches!(
                ch,
                '+' | '-' | '*' | '/' | '^' | '<' | '>' | '=' | '(' | ')' | ',' | ';'
            )
        {
            break;
        }
        if !is_formula_shape_identifier_continue(ch) {
            identifier_only = false;
        }
        index += 1;
    }
    (index, identifier_only)
}

fn skip_formula_expression_ws(chars: &[char], mut index: usize) -> usize {
    while chars.get(index).is_some_and(|ch| ch.is_whitespace()) {
        index += 1;
    }
    index
}

fn formula_expression_comparison_operator_len(chars: &[char], index: usize) -> usize {
    match (chars.get(index).copied(), chars.get(index + 1).copied()) {
        (Some('<'), Some('=' | '>')) | (Some('>'), Some('=')) => 2,
        _ => 1,
    }
}

fn is_formula_shape_identifier_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_formula_shape_identifier_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

enum FormulaFieldNumberFormatSwitch {
    Separate(usize),
    Compact { index: usize, picture: String },
}

fn formula_field_number_format_switch(tokens: &[String]) -> Option<FormulaFieldNumberFormatSwitch> {
    tokens.iter().enumerate().find_map(|(index, part)| {
        if part == "\\#" {
            return Some(FormulaFieldNumberFormatSwitch::Separate(index));
        }
        let picture = strip_ascii_switch_prefix(part, "\\#")?;
        (!picture.is_empty()).then(|| FormulaFieldNumberFormatSwitch::Compact {
            index,
            picture: picture.to_string(),
        })
    })
}

fn formula_field_number_format_picture(token: &str) -> bool {
    field_quoted_literal_token(token).is_some() || field_non_switch_literal_token(token).is_some()
}

fn formula_field_number_format_picture_operand(
    tokens: &[String],
    picture_index: usize,
) -> Option<usize> {
    let first = tokens.get(picture_index)?;
    if field_quoted_literal_token(first).is_some() {
        return Some(picture_index + 1);
    }
    field_non_switch_literal_token(first)?;
    let mut index = picture_index + 1;
    while let Some(part) = tokens.get(index) {
        if part.starts_with('\\') {
            break;
        }
        field_non_switch_literal_token(part)?;
        index += 1;
    }
    Some(index)
}

fn formula_field_format_tail<'a>(parts: &mut impl Iterator<Item = &'a str>) -> bool {
    let mut text_format = None;
    while let Some(part) = parts.next() {
        let Some(accepted) = accept_general_format_switch(part, parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        }) else {
            return false;
        };
        if !accepted {
            return false;
        }
    }
    true
}

fn formula_field_general_format_tail<'a>(parts: &mut impl Iterator<Item = &'a str>) -> bool {
    let mut number_format = None;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        let Some(accepted) = accept_general_format_switch(part, parts, |format| {
            accept_field_number_format_switch(format, &mut number_format)
                || accept_field_text_format_switch(format, &mut text_format)
        }) else {
            return false;
        };
        if !accepted {
            return false;
        }
    }
    true
}

fn is_field_format_start(part: &str) -> bool {
    part == "\\*" || part.starts_with("\\*")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TocEntryFieldSyntax {
    pub(crate) text: String,
    pub(crate) entry_type: Option<String>,
    pub(crate) level: u8,
    pub(crate) text_format: Option<FieldTextFormat>,
}

pub(crate) fn toc_entry_field_syntax(instruction: &str) -> Option<TocEntryFieldSyntax> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str).peekable();
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("TC") {
        return None;
    }
    let text = toc_entry_text_operand(parts.next()?, &mut parts)?;
    if text.is_empty() {
        return None;
    }
    let mut entry_type = None;
    let mut level = 1u8;
    let mut saw_level = false;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("\\f") {
            let value = parts.next_if(|next| !next.starts_with('\\'))?;
            set_toc_entry_type(&mut entry_type, value)?;
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\f") {
            if value.is_empty() || set_toc_entry_type(&mut entry_type, value).is_none() {
                return None;
            }
            continue;
        }
        if part.eq_ignore_ascii_case("\\l") {
            let value = parts.next_if(|next| !next.starts_with('\\'))?;
            if saw_level {
                return None;
            }
            level = field_level_token(value)?;
            saw_level = true;
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\l") {
            if value.is_empty() || saw_level {
                return None;
            }
            level = field_level_token(value)?;
            saw_level = true;
            continue;
        }
        if part.eq_ignore_ascii_case("\\n") {
            continue;
        }
        if accept_field_text_format_syntax(part, &mut parts, &mut text_format)? {
            continue;
        }
        return None;
    }
    Some(TocEntryFieldSyntax {
        text,
        entry_type,
        level,
        text_format,
    })
}

fn toc_entry_text_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    let quoted = first.trim().starts_with('"');
    let mut values = vec![field_name_token(first)?];
    if quoted {
        return Some(values.join(" "));
    }
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        if part.trim().starts_with('"') || part.trim().ends_with('"') {
            return None;
        }
        values.push(field_name_token(parts.next()?)?);
    }
    Some(values.join(" "))
}

fn set_toc_entry_type(slot: &mut Option<String>, value: &str) -> Option<()> {
    let value = field_identifier_token(value)?.to_string();
    if slot.replace(value).is_some() {
        return None;
    }
    Some(())
}

pub(crate) fn filename_field_syntax(instruction: &str) -> bool {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let Some(kind) = parts.next() else {
        return false;
    };
    if !kind.eq_ignore_ascii_case("FILENAME") {
        return false;
    }
    let mut path = false;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("\\p") {
            if path {
                return false;
            }
            path = true;
            continue;
        }
        let Some(accepted) = accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        }) else {
            return false;
        };
        if !accepted {
            return false;
        }
    }
    true
}

pub(crate) fn revision_number_field_text_format(
    instruction: &str,
) -> Option<Option<FieldTextFormat>> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("REVNUM") {
        return None;
    }
    let mut text_format = None;
    while let Some(part) = parts.next() {
        let accepted = accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        })?;
        if !accepted {
            return None;
        }
    }
    Some(text_format)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StyleRefFieldSyntax {
    pub(crate) style_identifier: String,
    pub(crate) text_format: Option<FieldTextFormat>,
    pub(crate) result: StyleRefResult,
    pub(crate) suppress_non_numeric: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StyleRefResult {
    Text,
    ParagraphNumber,
    RelativeContextNumber,
    FullContextNumber,
    RelativePosition,
}

pub(crate) fn style_ref_field_syntax(instruction: &str) -> Option<StyleRefFieldSyntax> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str).peekable();
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("STYLEREF") {
        return None;
    }
    let mut text_format = None;
    let mut result = StyleRefResult::Text;
    let mut suppress_non_numeric = false;
    let mut style_identifier = None;
    while let Some(part) = parts.next() {
        if style_identifier.is_some() {
            let accepted = accept_general_format_switch(part, &mut parts, |format| {
                accept_field_text_format_switch(format, &mut text_format)
            })?;
            if accepted {
                continue;
            }
        }
        if part.starts_with('\\') {
            if let Some(switches) = compact_style_ref_flag_switches(part) {
                for switch in switches {
                    apply_style_ref_flag_switch(switch, &mut result, &mut suppress_non_numeric)?;
                }
                continue;
            }
            return None;
        }
        if style_identifier.is_none() {
            style_identifier = Some(style_ref_identifier_operand(part, &mut parts)?);
            continue;
        }
        return None;
    }
    let style_identifier = style_identifier?;
    if suppress_non_numeric
        && !matches!(
            result,
            StyleRefResult::ParagraphNumber
                | StyleRefResult::RelativeContextNumber
                | StyleRefResult::FullContextNumber
        )
    {
        return None;
    }
    Some(StyleRefFieldSyntax {
        style_identifier,
        text_format,
        result,
        suppress_non_numeric,
    })
}

fn style_ref_identifier_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    let quoted = first.trim().starts_with('"');
    let mut values = vec![field_name_token(first)?];
    if quoted {
        return Some(values.join(" "));
    }
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        values.push(field_name_token(parts.next()?)?);
    }
    Some(values.join(" "))
}

fn compact_style_ref_flag_switches(part: &str) -> Option<Vec<char>> {
    compact_flag_switches(part, |switch| matches!(switch, 't' | 'n' | 'r' | 'w' | 'p'))
}

fn apply_style_ref_flag_switch(
    switch: char,
    result: &mut StyleRefResult,
    suppress_non_numeric: &mut bool,
) -> Option<()> {
    match switch {
        't' => {
            if *suppress_non_numeric {
                return None;
            }
            *suppress_non_numeric = true;
            Some(())
        }
        'n' | 'r' | 'w' | 'p' => {
            if *result != StyleRefResult::Text {
                return None;
            }
            *result = match switch {
                'n' => StyleRefResult::ParagraphNumber,
                'r' => StyleRefResult::RelativeContextNumber,
                'w' => StyleRefResult::FullContextNumber,
                'p' => StyleRefResult::RelativePosition,
                _ => return None,
            };
            Some(())
        }
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefFieldSyntax {
    pub(crate) target: String,
    pub(crate) number_format: Option<FieldNumberFormat>,
    pub(crate) number_picture: Option<String>,
    pub(crate) text_format: Option<FieldTextFormat>,
    pub(crate) note_reference: bool,
    pub(crate) sequence_separator: bool,
    pub(crate) sequence_separator_value: Option<String>,
    pub(crate) relative: bool,
    pub(crate) paragraph_number: bool,
    pub(crate) full_context_number: bool,
    pub(crate) relative_context_number: bool,
    pub(crate) suppress_non_numeric: bool,
}

pub(crate) fn ref_field_syntax(instruction: &str) -> Option<RefFieldSyntax> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("REF") {
        return None;
    }
    ref_field_syntax_parts(parts)
}

fn ref_field_syntax_parts<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<RefFieldSyntax> {
    let target = field_identifier_token(parts.next()?)?.to_string();
    let mut number_format = None;
    let mut number_picture = None;
    let mut text_format = None;
    let mut note_reference = false;
    let mut sequence_separator = false;
    let mut sequence_separator_value = None;
    let mut relative = false;
    let mut paragraph_number = false;
    let mut full_context_number = false;
    let mut relative_context_number = false;
    let mut suppress_non_numeric = false;
    while let Some(part) = parts.next() {
        if accept_general_format_switch(part, &mut parts, |format| {
            accept_page_field_format_switch(format, &mut number_format, &mut text_format)
        })? {
            continue;
        }
        if part.starts_with('\\') {
            if let Some(switches) = compact_ref_flag_switches(part) {
                for switch in switches {
                    apply_ref_flag_switch(
                        switch,
                        &mut note_reference,
                        &mut relative,
                        &mut paragraph_number,
                        &mut full_context_number,
                        &mut relative_context_number,
                        &mut suppress_non_numeric,
                    )?;
                }
                continue;
            }
            if part.eq_ignore_ascii_case("\\!") {
                // Lock-result switch: prevents field update but does not change
                // the displayed value. Accept as neutral.
                continue;
            }
            if part.eq_ignore_ascii_case("\\#") {
                if number_picture.is_some() {
                    return None;
                }
                let picture = field_literal_token(parts.next()?)?;
                if picture.is_empty() || picture.starts_with('\\') {
                    return None;
                }
                number_picture = Some(picture.to_string());
                continue;
            }
            if let Some(picture) = strip_ascii_switch_prefix(part, "\\#") {
                if number_picture.is_some() {
                    return None;
                }
                let picture = field_literal_token(picture)?;
                if picture.is_empty() || picture.starts_with('\\') {
                    return None;
                }
                number_picture = Some(picture.to_string());
                continue;
            }
            if part.eq_ignore_ascii_case("\\d") {
                if sequence_separator {
                    return None;
                }
                let separator = field_literal_token(parts.next()?)?;
                if separator.is_empty() || separator.starts_with('\\') {
                    return None;
                }
                sequence_separator = true;
                sequence_separator_value = Some(separator.to_string());
                continue;
            }
            if let Some(separator) = strip_ascii_switch_prefix(part, "\\d") {
                if sequence_separator {
                    return None;
                }
                let separator = field_literal_token(separator)?;
                if separator.is_empty() || separator.starts_with('\\') {
                    return None;
                }
                sequence_separator = true;
                sequence_separator_value = Some(separator.to_string());
                continue;
            }
            return None;
        }
        return None;
    }
    if suppress_non_numeric && !(paragraph_number || full_context_number || relative_context_number)
    {
        return None;
    }
    if note_reference
        && (relative
            || paragraph_number
            || full_context_number
            || relative_context_number
            || suppress_non_numeric
            || sequence_separator)
    {
        return None;
    }
    if number_format.is_some()
        && !note_reference
        && (relative
            || paragraph_number
            || full_context_number
            || relative_context_number
            || suppress_non_numeric
            || sequence_separator)
    {
        return None;
    }
    if number_picture.is_some()
        && (number_format.is_some()
            || note_reference
            || relative
            || paragraph_number
            || full_context_number
            || relative_context_number
            || suppress_non_numeric
            || sequence_separator)
    {
        return None;
    }
    Some(RefFieldSyntax {
        target,
        number_format,
        number_picture,
        text_format,
        note_reference,
        sequence_separator,
        sequence_separator_value,
        relative,
        paragraph_number,
        full_context_number,
        relative_context_number,
        suppress_non_numeric,
    })
}

fn compact_ref_flag_switches(part: &str) -> Option<Vec<char>> {
    compact_flag_switches(part, |switch| {
        matches!(switch, 't' | 'f' | 'n' | 'w' | 'r' | 'p' | 'h')
    })
}

fn compact_flag_switches(part: &str, mut allowed: impl FnMut(char) -> bool) -> Option<Vec<char>> {
    let mut rest = part;
    let mut switches = Vec::new();
    while !rest.is_empty() {
        let mut chars = rest.chars();
        if chars.next()? != '\\' {
            return None;
        }
        let switch = chars.next()?.to_ascii_lowercase();
        if !allowed(switch) {
            return None;
        }
        switches.push(switch);
        rest = chars.as_str();
    }
    (!switches.is_empty()).then_some(switches)
}

fn apply_ref_flag_switch(
    switch: char,
    note_reference: &mut bool,
    relative: &mut bool,
    paragraph_number: &mut bool,
    full_context_number: &mut bool,
    relative_context_number: &mut bool,
    suppress_non_numeric: &mut bool,
) -> Option<()> {
    match switch {
        'h' => Some(()),
        't' => {
            if *suppress_non_numeric {
                return None;
            }
            *suppress_non_numeric = true;
            Some(())
        }
        'f' => {
            if *note_reference {
                return None;
            }
            *note_reference = true;
            Some(())
        }
        'n' => {
            if *paragraph_number || *full_context_number || *relative_context_number {
                return None;
            }
            *paragraph_number = true;
            Some(())
        }
        'w' => {
            if *full_context_number || *paragraph_number || *relative_context_number {
                return None;
            }
            *full_context_number = true;
            Some(())
        }
        'r' => {
            if *relative_context_number || *paragraph_number || *full_context_number {
                return None;
            }
            *relative_context_number = true;
            Some(())
        }
        'p' => {
            if *relative {
                return None;
            }
            *relative = true;
            Some(())
        }
        _ => None,
    }
}

fn accept_page_field_format_switch(
    part: &str,
    number_format: &mut Option<FieldNumberFormat>,
    text_format: &mut Option<FieldTextFormat>,
) -> bool {
    accept_field_number_format_switch(part, number_format)
        || accept_field_text_format_switch(part, text_format)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptFieldSyntax {
    FillIn {
        default: Option<String>,
        text_format: Option<FieldTextFormat>,
    },
    Ask {
        bookmark: String,
        default: Option<String>,
    },
}

pub(crate) fn prompt_field_syntax(instruction: &str) -> Option<PromptFieldSyntax> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if kind.eq_ignore_ascii_case("FILLIN") {
        return fill_in_field_syntax(parts);
    }
    if kind.eq_ignore_ascii_case("ASK") {
        return ask_field_syntax(parts);
    }
    None
}

fn fill_in_field_syntax<'a>(parts: impl Iterator<Item = &'a str>) -> Option<PromptFieldSyntax> {
    let mut parts = parts.peekable();
    let mut default = None;
    let mut text_format = None;
    let mut ask_once = false;
    let mut prompt_seen = false;
    while let Some(part) = parts.next() {
        if prompt_default_switch(part, &mut parts, &mut default) {
            continue;
        }
        if part.eq_ignore_ascii_case("\\o") {
            if ask_once {
                return None;
            }
            ask_once = true;
            continue;
        }
        let accepted = accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        })?;
        if accepted {
            continue;
        }
        if prompt_seen {
            return None;
        }
        prompt_text_operand(part, &mut parts)?;
        prompt_seen = true;
    }
    Some(PromptFieldSyntax::FillIn {
        default,
        text_format,
    })
}

fn ask_field_syntax<'a>(parts: impl Iterator<Item = &'a str>) -> Option<PromptFieldSyntax> {
    let mut parts = parts.peekable();
    let bookmark = field_identifier_token(parts.next()?)?.to_string();
    prompt_text_operand(parts.next()?, &mut parts)?;
    let mut default = None;
    let mut text_format = None;
    let mut ask_once = false;
    while let Some(part) = parts.next() {
        if prompt_default_switch(part, &mut parts, &mut default) {
            continue;
        }
        if part.eq_ignore_ascii_case("\\o") {
            if ask_once {
                return None;
            }
            ask_once = true;
            continue;
        }
        let accepted = accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        })?;
        if !accepted {
            return None;
        }
    }
    Some(PromptFieldSyntax::Ask { bookmark, default })
}

fn prompt_text_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<()> {
    if field_non_empty_quoted_literal_token(first).is_some() {
        return Some(());
    }
    field_non_empty_non_switch_literal_token(first)?;
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            return Some(());
        }
        if part.trim().starts_with('"') || part.trim().ends_with('"') {
            return None;
        }
        field_non_empty_non_switch_literal_token(parts.next()?)?;
    }
    Some(())
}

fn prompt_default_switch<'a>(
    part: &str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
    default: &mut Option<String>,
) -> bool {
    let value = if part.eq_ignore_ascii_case("\\d") {
        prompt_default_literal(parts)
    } else {
        strip_ascii_switch_prefix(part, "\\d")
            .and_then(field_non_switch_literal_token)
            .map(str::to_string)
    };
    let Some(value) = value else {
        return false;
    };
    default.replace(value).is_none()
}

fn prompt_default_literal<'a>(
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    let first = parts.next()?;
    if let Some(value) = field_quoted_literal_token(first) {
        return Some(value.to_string());
    }
    let mut values = vec![field_non_switch_literal_token(first)?];
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        values.push(field_non_switch_literal_token(parts.next()?)?);
    }
    Some(values.join(" "))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuoteFieldSyntax {
    pub(crate) text: String,
    pub(crate) text_format: Option<FieldTextFormat>,
}

pub(crate) fn quote_field_syntax(instruction: &str) -> Option<QuoteFieldSyntax> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("QUOTE") {
        return None;
    }
    let mut text_parts = Vec::new();
    let mut text_format = None;
    let mut saw_format = false;
    while let Some(part) = parts.next() {
        let accepted = accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        })?;
        if accepted {
            saw_format = true;
            continue;
        }
        if saw_format || part.starts_with('\\') {
            return None;
        }
        text_parts.push(part);
    }
    let text = text_parts.join(" ");
    let text = field_literal_token(&text)?;
    if text.is_empty() {
        return None;
    }
    Some(QuoteFieldSyntax {
        text: text.to_string(),
        text_format,
    })
}

pub(crate) fn advance_field_syntax(instruction: &str) -> bool {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str);
    let Some(kind) = parts.next() else {
        return false;
    };
    if !kind.eq_ignore_ascii_case("ADVANCE") {
        return false;
    }
    let mut text_format = None;
    while let Some(part) = parts.next() {
        let Some(accepted) = accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        }) else {
            return false;
        };
        if accepted {
            continue;
        }
        if accept_advance_switch(part, &mut parts).is_none() {
            return false;
        }
    }
    true
}

fn accept_advance_switch<'a>(part: &str, parts: &mut impl Iterator<Item = &'a str>) -> Option<()> {
    for switch in ["\\d", "\\u", "\\l", "\\r", "\\x", "\\y"] {
        if part.eq_ignore_ascii_case(switch) {
            field_points_token(parts.next()?)?;
            return Some(());
        }
        if let Some(value) = strip_ascii_switch_prefix(part, switch) {
            if value.is_empty() {
                return None;
            }
            field_points_token(value)?;
            return Some(());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SymbolFieldSyntax {
    pub(crate) code: u32,
    pub(crate) unicode: bool,
    pub(crate) font: Option<String>,
    pub(crate) text_format: Option<FieldTextFormat>,
}

pub(crate) fn symbol_field_syntax(instruction: &str) -> Option<SymbolFieldSyntax> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str).peekable();
    let kind = parts.next()?;
    if !kind.eq_ignore_ascii_case("SYMBOL") {
        return None;
    }
    let code = field_symbol_code_token(parts.next()?)?;
    let mut unicode = false;
    let mut font = None;
    let mut text_format = None;
    while let Some(part) = parts.next() {
        if part.eq_ignore_ascii_case("\\a") || part.eq_ignore_ascii_case("\\h") {
            continue;
        }
        if part.eq_ignore_ascii_case("\\u") {
            unicode = true;
            continue;
        }
        if part.eq_ignore_ascii_case("\\j") {
            return None;
        }
        if part.eq_ignore_ascii_case("\\f") {
            font = Some(symbol_font_operand(parts.next()?, &mut parts)?);
            continue;
        }
        if let Some(value) = strip_ascii_switch_prefix(part, "\\f") {
            if value.is_empty() {
                return None;
            }
            font = Some(symbol_font_operand(value, &mut parts)?);
            continue;
        }
        if part.eq_ignore_ascii_case("\\s") {
            field_positive_points_token(parts.next()?)?;
            continue;
        }
        if let Some(size) = strip_ascii_switch_prefix(part, "\\s") {
            if size.is_empty() {
                return None;
            }
            field_positive_points_token(size)?;
            continue;
        }
        if accept_general_format_switch(part, &mut parts, |format| {
            accept_field_text_format_switch(format, &mut text_format)
        })? {
            continue;
        }
        return None;
    }
    Some(SymbolFieldSyntax {
        code,
        unicode,
        font,
        text_format,
    })
}

fn symbol_font_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    if let Some(font) = field_quoted_literal_token(first) {
        return (!font.is_empty()).then(|| font.to_string());
    }
    let mut values = vec![field_name_token(first)?];
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        values.push(field_name_token(parts.next()?)?);
    }
    Some(values.join(" "))
}

pub(crate) fn eq_prefix_switch_tail<'a>(value: &'a str, switch: &str) -> Option<&'a str> {
    let rest = strip_ascii_switch_prefix(value, switch)?;
    if matches!(
        rest.chars().next(),
        Some(ch) if ch.is_ascii_alphabetic()
    ) {
        return None;
    }
    Some(rest)
}

pub(crate) fn eq_numeric_prefix_option<'a>(value: &'a str, option: &str) -> Option<(f32, &'a str)> {
    let rest = strip_ascii_switch_prefix(value, option)?;
    if matches!(
        rest.chars().next(),
        Some(ch) if ch.is_ascii_alphabetic()
    ) {
        return None;
    }
    let rest = rest.trim_start();
    let mut end = 0usize;
    for (index, ch) in rest.char_indices() {
        if index == 0 && (ch == '-' || ch == '+') {
            end = ch.len_utf8();
            continue;
        }
        if !ch.is_ascii_digit() && ch != '.' && ch != 'e' && ch != 'E' && ch != '-' && ch != '+' {
            break;
        }
        end = index + ch.len_utf8();
    }
    if end == 0 || matches!(rest.get(..end), Some("+") | Some("-")) {
        return None;
    }
    let value = field_points_token(&rest[..end])?;
    Some((value, &rest[end..]))
}

pub(crate) fn eq_parenthesized_operand(value: &str) -> Option<(&str, &str)> {
    let value = value.trim_start();
    if !value.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (index, ch) in value.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            '(' if !in_quotes => depth += 1,
            ')' if !in_quotes && depth == 0 => {
                return Some((&value[1..index], &value[index + 1..]));
            }
            ')' if !in_quotes => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    None
}

pub(crate) fn eq_enclosed_operand(value: &str) -> Option<&str> {
    let (inner, rest) = eq_parenthesized_operand(value)?;
    rest.trim().is_empty().then_some(inner)
}

pub(crate) fn eq_fraction_operands(inner: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut separator = None;
    let mut in_quotes = false;
    let mut escaped = false;
    for (index, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            '(' if !in_quotes => depth += 1,
            ')' if !in_quotes => depth = depth.checked_sub(1)?,
            ',' | ';' if !in_quotes && depth == 0 && separator.replace(index).is_some() => {
                return None;
            }
            _ => {}
        }
    }
    if in_quotes || escaped || depth != 0 {
        return None;
    }
    let index = separator?;
    Some((&inner[..index], &inner[index + 1..]))
}

pub(crate) fn eq_radical_operands(inner: &str) -> Option<(&str, Option<&str>)> {
    let mut depth = 0usize;
    let mut separator = None;
    let mut in_quotes = false;
    let mut escaped = false;
    for (index, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            '(' if !in_quotes => depth += 1,
            ')' if !in_quotes => depth = depth.checked_sub(1)?,
            ',' | ';' if !in_quotes && depth == 0 && separator.replace(index).is_some() => {
                return None;
            }
            _ => {}
        }
    }
    if in_quotes || escaped || depth != 0 {
        return None;
    }
    match separator {
        Some(index) => Some((&inner[..index], Some(&inner[index + 1..]))),
        None => Some((inner, None)),
    }
}

pub(crate) fn eq_list_operands(inner: &str) -> Option<Vec<&str>> {
    let mut depth = 0usize;
    let mut operands = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    for (index, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => in_quotes = !in_quotes,
            '(' if !in_quotes => depth += 1,
            ')' if !in_quotes => depth = depth.checked_sub(1)?,
            ',' | ';' if !in_quotes && depth == 0 => {
                let operand = &inner[start..index];
                if operand.trim().is_empty() {
                    return None;
                }
                operands.push(operand);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if in_quotes || escaped || depth != 0 {
        return None;
    }
    let operand = &inner[start..];
    if operand.trim().is_empty() {
        return None;
    }
    operands.push(operand);
    Some(operands)
}

pub(crate) fn document_property_key(value: &str) -> String {
    value
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-' && !ch.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
}

pub(crate) fn reference_index_literal_token(value: &str) -> Option<&str> {
    let token = value.trim();
    let quoted = token.starts_with('"') && token.ends_with('"') && token.len() >= 2;
    let text = field_literal_token(token)?;
    if text.is_empty() || (!quoted && text.starts_with('\\')) {
        return None;
    }
    Some(text)
}

pub(crate) fn reference_index_literal_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    let quoted = first.trim().starts_with('"');
    let mut values = vec![reference_index_literal_token(first)?];
    if quoted {
        return Some(values.join(" "));
    }
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        values.push(reference_index_literal_token(parts.next()?)?);
    }
    Some(values.join(" "))
}

pub(crate) fn reference_index_plain_value_token(value: &str) -> Option<&str> {
    (!value.is_empty() && !value.starts_with('\\') && !value.contains('"')).then_some(value)
}

pub(crate) fn reference_index_category_token(value: &str) -> Option<u8> {
    let value = field_name_token(value)?.parse::<u8>().ok()?;
    (1..=16).contains(&value).then_some(value)
}

pub(crate) fn field_level_token(value: &str) -> Option<u8> {
    let level = field_name_token(value)?.parse::<u8>().ok()?;
    (1..=9).contains(&level).then_some(level)
}

pub(crate) fn field_points_token(value: &str) -> Option<f32> {
    field_name_token(value)?
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
}

pub(crate) fn field_positive_points_token(value: &str) -> Option<f32> {
    field_points_token(value).filter(|value| *value > 0.0)
}

pub(crate) fn field_symbol_code_token(value: &str) -> Option<u32> {
    let value = field_name_token(value)?;
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return u32::from_str_radix(hex, 16).ok();
    }
    if let Ok(code) = value.parse::<u32>() {
        return Some(code);
    }
    let mut chars = value.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch as u32)
}

pub(crate) fn instruction_parts(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
        } else if ch.is_whitespace() && !in_quotes {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

fn is_document_info_field(token: &str) -> bool {
    matches!(
        token,
        "APPLICATION"
            | "APPVERSION"
            | "AUTHOR"
            | "CATEGORY"
            | "CHARACTERS"
            | "CHARACTERSWITHSPACES"
            | "COMMENT"
            | "COMMENTS"
            | "COMPANY"
            | "CONTENTSTATUS"
            | "CREATOR"
            | "CREATEDATE"
            | "DATE"
            | "DESCRIPTION"
            | "DOCPROPERTY"
            | "DOCVARIABLE"
            | "DOCSECURITY"
            | "EDITTIME"
            | "FILESIZE"
            | "HIDDENSLIDES"
            | "HYPERLINKBASE"
            | "HYPERLINKSCHANGED"
            | "INFO"
            | "KEYWORD"
            | "KEYWORDS"
            | "LASTMODIFIEDBY"
            | "LASTSAVEDBY"
            | "LINES"
            | "LINKSUPTODATE"
            | "MANAGER"
            | "MMCLIPS"
            | "NOTES"
            | "NUMCHARS"
            | "NUMPAGES"
            | "NUMWORDS"
            | "PAGES"
            | "PARAGRAPHS"
            | "PRINTDATE"
            | "PRESENTATIONFORMAT"
            | "SCALECROP"
            | "SAVEDATE"
            | "SHAREDDOC"
            | "SLIDES"
            | "SUBJECT"
            | "TEMPLATE"
            | "TIME"
            | "TITLE"
            | "TOTALTIME"
            | "USERADDRESS"
            | "USERINITIALS"
            | "USERNAME"
            | "VERSION"
            | "WORDS"
    )
}

fn is_dynamic_field(token: &str) -> bool {
    matches!(
        token,
        "=" | "ASK" | "COMPARE" | "FILLIN" | "IF" | "NEXT" | "NEXTIF" | "QUOTE" | "SET" | "SKIPIF"
    )
}

fn is_inserted_content_field(token: &str) -> bool {
    matches!(
        token,
        "AUTOTEXT"
            | "AUTOTEXTLIST"
            | "DATABASE"
            | "DDE"
            | "DDEAUTO"
            | "EMBED"
            | "IMPORT"
            | "INCLUDE"
            | "INCLUDEPICTURE"
            | "INCLUDETEXT"
            | "LINK"
    )
}

fn is_mail_merge_field(token: &str) -> bool {
    matches!(
        token,
        "ADDRESSBLOCK" | "GREETINGLINE" | "MERGEREC" | "MERGESEQ"
    )
}

fn is_reference_index_field(token: &str) -> bool {
    matches!(
        token,
        "BIBLIOGRAPHY" | "CITATION" | "INDEX" | "RD" | "TA" | "TOA" | "XE"
    )
}

fn is_numbering_field(token: &str) -> bool {
    matches!(
        token,
        "AUTONUM" | "AUTONUMLGL" | "AUTONUMOUT" | "BIDIOUTLINE" | "LISTNUM"
    )
}

fn is_document_structure_field(token: &str) -> bool {
    matches!(token, "REVNUM" | "SECTION" | "SECTIONPAGES" | "STYLEREF")
}

fn is_display_field(token: &str) -> bool {
    matches!(token, "ADVANCE" | "EQ" | "SYMBOL")
}

fn is_action_field(token: &str) -> bool {
    matches!(token, "GOTOBUTTON" | "MACROBUTTON" | "PRINT")
}

fn is_compatibility_field(token: &str) -> bool {
    matches!(
        token,
        "ADDIN" | "DATA" | "GLOSSARY" | "HTMLACTIVEX" | "PRIVATE"
    )
}

fn is_barcode_field(token: &str) -> bool {
    matches!(token, "BARCODE" | "DISPLAYBARCODE" | "MERGEBARCODE")
}

fn is_legacy_form_field(token: &str) -> bool {
    matches!(token, "FORMTEXT" | "FORMCHECKBOX" | "FORMDROPDOWN")
}

impl Default for FieldKind {
    fn default() -> Self {
        FieldKind::Unknown(String::new())
    }
}

/// Kind of tracked revision marker observed in a `.docx` body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionKind {
    /// `w:ins`.
    Insertion,
    /// `w:del`.
    Deletion,
    /// `w:moveFrom`.
    MoveFrom,
    /// `w:moveTo`.
    MoveTo,
}

#[cfg(test)]
mod tests {
    use super::is_legacy_form_field_instruction;
    use super::{
        advance_field_syntax, eq_enclosed_operand, eq_fraction_operands, eq_list_operands,
        eq_numeric_prefix_option, eq_parenthesized_operand, eq_prefix_switch_tail,
        eq_radical_operands, hyperlink_field_target, merge_field_syntax, style_ref_field_syntax,
        symbol_field_syntax, FieldTextFormat, StyleRefResult,
    };

    #[test]
    fn style_ref_field_syntax_accepts_compact_number_switches() {
        let compact = style_ref_field_syntax(r#"STYLEREF NumberedTarget \n\t"#)
            .expect("valid compact numbered style ref syntax");
        assert_eq!(compact.style_identifier, "NumberedTarget");
        assert_eq!(compact.result, StyleRefResult::ParagraphNumber);
        assert!(compact.suppress_non_numeric);

        let compact_context = style_ref_field_syntax(r#"STYLEREF NumberedTarget \t\w"#)
            .expect("valid compact full-context style ref syntax");
        assert_eq!(compact_context.result, StyleRefResult::FullContextNumber);
        assert!(compact_context.suppress_non_numeric);

        let switch_first = style_ref_field_syntax(r#"STYLEREF \p "Heading 1""#)
            .expect("valid switch-first relative style ref syntax");
        assert_eq!(switch_first.style_identifier, "Heading 1");
        assert_eq!(switch_first.result, StyleRefResult::RelativePosition);
        assert!(!switch_first.suppress_non_numeric);

        assert!(style_ref_field_syntax(r#"STYLEREF NumberedTarget \n\r"#).is_none());
        assert!(style_ref_field_syntax(r#"STYLEREF NumberedTarget \t\t"#).is_none());
        assert!(style_ref_field_syntax(r#"STYLEREF NumberedTarget \p\t"#).is_none());
        assert!(style_ref_field_syntax(r#"STYLEREF NumberedTarget \x"#).is_none());
    }

    #[test]
    fn display_field_syntax_accepts_advance_and_symbol_forms() {
        assert!(advance_field_syntax(r#"ADVANCE \r 2 \d4 \* MERGEFORMAT"#));
        assert!(advance_field_syntax(r#"ADVANCE \r"2" \* Upper"#));
        assert!(!advance_field_syntax(r#"ADVANCE \z 2"#));
        assert!(!advance_field_syntax(r#"ADVANCE \r "2"#));

        let symbol = symbol_field_syntax(r#"SYMBOL 0x0063 \u \f "Symbol" \s12 \* Upper"#)
            .expect("valid symbol syntax");
        assert_eq!(symbol.code, 0x0063);
        assert!(symbol.unicode);
        assert_eq!(symbol.font.as_deref(), Some("Symbol"));
        assert_eq!(symbol.text_format, Some(FieldTextFormat::Upper));

        assert!(symbol_field_syntax(r#"SYMBOL "65""#).is_some());
        assert!(symbol_field_syntax(r#"SYMBOL 65 \f"Symbol"#).is_none());
        assert!(symbol_field_syntax(r#"SYMBOL 65 \s "12"#).is_none());
        assert!(symbol_field_syntax(r#"SYMBOL 65 \j"#).is_none());
    }

    #[test]
    fn eq_scanners_handle_nested_quotes_and_prefix_options() {
        assert_eq!(
            eq_prefix_switch_tail(r"\li(Title)", r"\li"),
            Some("(Title)")
        );
        assert_eq!(eq_prefix_switch_tail(r"\left", r"\li"), None);

        let (points, rest) = eq_numeric_prefix_option(r"\fo10.5(A)", r"\fo").unwrap();
        assert_eq!(points, 10.5);
        assert_eq!(rest, "(A)");
        assert!(eq_numeric_prefix_option(r"\foe10(A)", r"\fo").is_none());

        assert_eq!(
            eq_parenthesized_operand(r#"(A,\f(1,2),"B,C")tail"#),
            Some((r#"A,\f(1,2),"B,C""#, "tail"))
        );
        assert_eq!(
            eq_enclosed_operand(r#"(A,\f(1,2),"B,C")"#),
            Some(r#"A,\f(1,2),"B,C""#)
        );
        assert!(eq_enclosed_operand(r#"(A) tail"#).is_none());

        assert_eq!(
            eq_fraction_operands(r#"A,\f(1,2)"#),
            Some(("A", r"\f(1,2)"))
        );
        assert_eq!(eq_radical_operands(r#"3,27"#), Some(("3", Some("27"))));
        assert_eq!(eq_radical_operands("27"), Some(("27", None)));
        assert_eq!(eq_list_operands(r#"A,"B,C",\f(1,2)"#).unwrap().len(), 3);
        assert!(eq_list_operands(r#"A,"B,C"#).is_none());
    }

    #[test]
    fn hyperlink_field_target_accepts_target_and_anchor_forms() {
        assert_eq!(
            hyperlink_field_target(r#" HYPERLINK "https://example.com" \o "tip" "#).as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            hyperlink_field_target(
                r#"HYPERLINK "https://example.com" \o Client portal tooltip \t NewWindow"#
            )
            .as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            hyperlink_field_target(
                r#"HYPERLINK "https://example.com" \m \n \o "tip" \t NewWindow"#
            )
            .as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            hyperlink_field_target(r#"HYPERLINK \l "AnchorName""#).as_deref(),
            Some("AnchorName")
        );
        assert!(hyperlink_field_target(r#"HYPERLINK "https://example.com" extra"#).is_none());
        assert!(hyperlink_field_target(r#"HYPERLINK "https://example.com" \x bad"#).is_none());
        assert!(hyperlink_field_target(r#"HYPERLINK "https://example.com" \n "extra""#).is_none());
        assert!(hyperlink_field_target(r#"HYPERLINK \o "tip""#).is_none());
        assert!(hyperlink_field_target(r#"HYPERLINKBASE "https://example.com""#).is_none());
    }

    #[test]
    fn merge_field_syntax_validates_common_switch_tails() {
        assert!(merge_field_syntax(
            r#"MERGEFIELD ClientName \b "Before " \f " After" \* MERGEFORMAT"#
        ));
        assert!(merge_field_syntax(
            r#"MERGEFIELD Client Name \f suffix text"#
        ));
        assert!(merge_field_syntax(
            r#"MERGEFIELD ClientName \bPrefix \fSuffix"#
        ));
        assert!(!merge_field_syntax(r#"MERGEFIELD ClientName \b"#));
        assert!(!merge_field_syntax(r#"MERGEFIELD ClientName \x"#));
        assert!(!merge_field_syntax(
            r#"MERGEFIELD ClientName \b "Before " trailing"#
        ));
    }

    #[test]
    fn legacy_form_field_accepts_text_format_tails() {
        for valid in [
            r#"FORMDROPDOWN \* Upper"#,
            r#"FORMTEXT \*Upper"#,
            r#"FORMTEXT \* MERGEFORMAT"#,
            "FORMCHECKBOX",
        ] {
            assert!(is_legacy_form_field_instruction(valid), "{valid}");
        }
        for invalid in [
            r#"FORMTEXT \x"#,
            r#"FORMTEXT \* BadFormat"#,
            "FORMFIELD",
            "",
        ] {
            assert!(!is_legacy_form_field_instruction(invalid), "{invalid}");
        }
    }
}
