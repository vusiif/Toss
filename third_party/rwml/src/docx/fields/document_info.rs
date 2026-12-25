use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DocumentInfoInstruction {
    property: DocumentInfoProperty,
    text_format: Option<FieldTextFormat>,
    number_format: Option<FieldNumberFormat>,
    date_format: Option<String>,
    file_size_unit: FileSizeUnit,
    user_override: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DocumentInfoProperty {
    Title,
    Subject,
    Creator,
    Description,
    Keywords,
    Category,
    ContentStatus,
    LastModifiedBy,
    CreatedDate,
    SavedDate,
    PrintDate,
    Version,
    Revision,
    Custom(String),
    Variable(String),
    Extended(String),
    FileSize,
    UserName,
    UserInitials,
    UserAddress,
    DisplayOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileSizeUnit {
    Bytes,
    Kilobytes,
    Megabytes,
}

fn is_numeric_document_info_property(property: &DocumentInfoProperty) -> bool {
    match property {
        DocumentInfoProperty::FileSize => true,
        DocumentInfoProperty::Extended(key) => matches!(
            key.as_str(),
            "PAGES"
                | "WORDS"
                | "CHARACTERS"
                | "CHARACTERSWITHSPACES"
                | "LINES"
                | "PARAGRAPHS"
                | "TOTALTIME"
        ),
        _ => false,
    }
}

pub(crate) fn supports_preserved_document_info_field_syntax(instruction: &str) -> bool {
    document_info_instruction(instruction)
        .is_some_and(|spec| is_preserved_document_info_property(&spec.property))
}

fn is_preserved_document_info_property(property: &DocumentInfoProperty) -> bool {
    is_core_document_info_property(property) || matches!(property, DocumentInfoProperty::Custom(_))
}

fn is_core_document_info_property(property: &DocumentInfoProperty) -> bool {
    matches!(
        property,
        DocumentInfoProperty::Title
            | DocumentInfoProperty::Subject
            | DocumentInfoProperty::Creator
            | DocumentInfoProperty::Description
            | DocumentInfoProperty::Keywords
            | DocumentInfoProperty::Category
            | DocumentInfoProperty::ContentStatus
            | DocumentInfoProperty::LastModifiedBy
            | DocumentInfoProperty::CreatedDate
            | DocumentInfoProperty::SavedDate
            | DocumentInfoProperty::PrintDate
            | DocumentInfoProperty::Version
            | DocumentInfoProperty::Revision
    )
}

pub(super) fn document_info_instruction(instruction: &str) -> Option<DocumentInfoInstruction> {
    let tokens = instruction_parts(instruction);
    let mut parts = tokens.iter().map(String::as_str).peekable();
    let kind = parts.next()?;
    let mut text_format = None;
    let mut number_format = None;
    let mut date_format = None;
    let mut file_size_unit = FileSizeUnit::Bytes;
    let mut file_size_unit_seen = false;
    let mut user_override = None;
    let property = if kind.eq_ignore_ascii_case("DOCPROPERTY") {
        let name = field_name_operand(parts.next()?, &mut parts)?;
        doc_property_instruction_property(&name)?
    } else if kind.eq_ignore_ascii_case("DOCVARIABLE") {
        let name = field_name_operand(parts.next()?, &mut parts)?;
        (!name.is_empty()).then(|| DocumentInfoProperty::Variable(document_property_key(&name)))?
    } else if kind.eq_ignore_ascii_case("INFO") {
        document_info_property(field_name_token(parts.next()?)?)
            .unwrap_or(DocumentInfoProperty::DisplayOnly)
    } else if let Some(property) = user_info_property(kind) {
        property
    } else if kind.eq_ignore_ascii_case("DATE") || kind.eq_ignore_ascii_case("TIME") {
        DocumentInfoProperty::DisplayOnly
    } else {
        document_info_property(kind)?
    };
    let numeric = is_numeric_document_info_property(&property);
    while let Some(part) = parts.next() {
        // Numeric document-info properties accept `\*` number-format switches like
        // their PAGE/SECTION/SEQ siblings; string properties keep rejecting them.
        let switch = if numeric {
            accept_field_format_or_number_switch_for_tail(
                part,
                &mut parts,
                &mut text_format,
                &mut number_format,
            )
        } else {
            accept_field_format_switch_for_tail(part, &mut parts, &mut text_format)
        };
        match switch {
            Some(true) => continue,
            None => return None,
            Some(false) => {}
        }
        if part.eq_ignore_ascii_case("\\@") {
            if date_format.is_some() {
                return None;
            }
            date_format = Some(document_info_date_format_literal(
                parts.next()?,
                &mut parts,
            )?);
            continue;
        }
        if let Some(format) = strip_ascii_switch_prefix(part, "\\@") {
            if date_format.is_some() {
                return None;
            }
            date_format = Some(document_info_date_format_literal(format, &mut parts)?);
            continue;
        }
        if let Some(unit) = file_size_unit_switch(part) {
            if !matches!(&property, DocumentInfoProperty::FileSize) || file_size_unit_seen {
                return None;
            }
            file_size_unit = unit;
            file_size_unit_seen = true;
            continue;
        }
        if is_user_info_property(&property) && !part.starts_with('\\') {
            let value = document_info_literal_operand(part, &mut parts)?;
            if user_override.replace(value).is_some() {
                return None;
            }
            continue;
        }
        return None;
    }
    Some(DocumentInfoInstruction {
        property,
        text_format,
        number_format,
        date_format,
        file_size_unit,
        user_override,
    })
}

fn file_size_unit_switch(part: &str) -> Option<FileSizeUnit> {
    if part.eq_ignore_ascii_case("\\k") {
        return Some(FileSizeUnit::Kilobytes);
    }
    if part.eq_ignore_ascii_case("\\m") {
        return Some(FileSizeUnit::Megabytes);
    }
    None
}

fn user_info_property(value: &str) -> Option<DocumentInfoProperty> {
    Some(match value.to_ascii_uppercase().as_str() {
        "USERNAME" => DocumentInfoProperty::UserName,
        "USERINITIALS" => DocumentInfoProperty::UserInitials,
        "USERADDRESS" => DocumentInfoProperty::UserAddress,
        _ => return None,
    })
}

fn is_user_info_property(property: &DocumentInfoProperty) -> bool {
    matches!(
        property,
        DocumentInfoProperty::UserName
            | DocumentInfoProperty::UserInitials
            | DocumentInfoProperty::UserAddress
    )
}

fn doc_property_instruction_property(value: &str) -> Option<DocumentInfoProperty> {
    document_info_property(value).or_else(|| {
        (!value.is_empty()).then(|| DocumentInfoProperty::Custom(document_property_key(value)))
    })
}

fn document_info_property(value: &str) -> Option<DocumentInfoProperty> {
    Some(match document_property_key(value).as_str() {
        "TITLE" => DocumentInfoProperty::Title,
        "SUBJECT" => DocumentInfoProperty::Subject,
        "AUTHOR" | "CREATOR" => DocumentInfoProperty::Creator,
        "COMMENTS" | "COMMENT" | "DESCRIPTION" => DocumentInfoProperty::Description,
        "KEYWORDS" | "KEYWORD" => DocumentInfoProperty::Keywords,
        "CATEGORY" => DocumentInfoProperty::Category,
        "CONTENTSTATUS" => DocumentInfoProperty::ContentStatus,
        "LASTSAVEDBY" | "LASTMODIFIEDBY" | "LASTAUTHOR" => DocumentInfoProperty::LastModifiedBy,
        "CREATEDATE" => DocumentInfoProperty::CreatedDate,
        "SAVEDATE" => DocumentInfoProperty::SavedDate,
        "PRINTDATE" => DocumentInfoProperty::PrintDate,
        "VERSION" => DocumentInfoProperty::Version,
        "REVISIONNUMBER" => DocumentInfoProperty::Revision,
        "FILESIZE" => DocumentInfoProperty::FileSize,
        "APPLICATION" => DocumentInfoProperty::Extended(document_property_key("Application")),
        "APPVERSION" => DocumentInfoProperty::Extended(document_property_key("AppVersion")),
        "COMPANY" => DocumentInfoProperty::Extended(document_property_key("Company")),
        "DOCSECURITY" => DocumentInfoProperty::Extended(document_property_key("DocSecurity")),
        "HIDDENSLIDES" => DocumentInfoProperty::Extended(document_property_key("HiddenSlides")),
        "HYPERLINKBASE" => DocumentInfoProperty::Extended(document_property_key("HyperlinkBase")),
        "HYPERLINKSCHANGED" => {
            DocumentInfoProperty::Extended(document_property_key("HyperlinksChanged"))
        }
        "LINES" => DocumentInfoProperty::Extended(document_property_key("Lines")),
        "LINKSUPTODATE" => DocumentInfoProperty::Extended(document_property_key("LinksUpToDate")),
        "MANAGER" => DocumentInfoProperty::Extended(document_property_key("Manager")),
        "MMCLIPS" => DocumentInfoProperty::Extended(document_property_key("MMClips")),
        "NOTES" => DocumentInfoProperty::Extended(document_property_key("Notes")),
        "PAGES" | "NUMPAGES" => DocumentInfoProperty::Extended(document_property_key("Pages")),
        "PARAGRAPHS" => DocumentInfoProperty::Extended(document_property_key("Paragraphs")),
        "PRESENTATIONFORMAT" => {
            DocumentInfoProperty::Extended(document_property_key("PresentationFormat"))
        }
        "SCALECROP" => DocumentInfoProperty::Extended(document_property_key("ScaleCrop")),
        "SHAREDDOC" => DocumentInfoProperty::Extended(document_property_key("SharedDoc")),
        "SLIDES" => DocumentInfoProperty::Extended(document_property_key("Slides")),
        "WORDS" | "NUMWORDS" => DocumentInfoProperty::Extended(document_property_key("Words")),
        "CHARACTERS" | "NUMCHARS" => {
            DocumentInfoProperty::Extended(document_property_key("Characters"))
        }
        "CHARACTERSWITHSPACES" => {
            DocumentInfoProperty::Extended(document_property_key("CharactersWithSpaces"))
        }
        "TOTALTIME" | "EDITTIME" => {
            DocumentInfoProperty::Extended(document_property_key("TotalTime"))
        }
        "TEMPLATE" => DocumentInfoProperty::Extended(document_property_key("Template")),
        _ => return None,
    })
}

fn document_info_date_format_literal<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    document_info_literal_operand(first, parts)
}

fn document_info_literal_operand<'a>(
    first: &'a str,
    parts: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
) -> Option<String> {
    if let Some(format) = field_quoted_literal_token(first) {
        return (!format.is_empty()).then(|| format.to_string());
    }
    let mut values = vec![field_non_empty_non_switch_literal_token(first)?];
    while let Some(part) = parts.peek().copied() {
        if part.starts_with('\\') {
            break;
        }
        values.push(field_non_empty_non_switch_literal_token(parts.next()?)?);
    }
    Some(values.join(" "))
}

pub(crate) fn supports_revision_number_field_syntax(instruction: &str) -> bool {
    revision_number_field_text_format(instruction).is_some()
}
