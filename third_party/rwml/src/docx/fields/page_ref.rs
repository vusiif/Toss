use super::*;

#[cfg(test)]
pub(super) use crate::page_number::{cardinal_page_number_text, ordinal_page_number_text};
pub(super) use crate::page_number::{format_page_number, PageNumberFormat};

fn accept_page_field_format_switch(
    part: &str,
    number_format: &mut Option<PageNumberFormat>,
    text_format: &mut Option<FieldTextFormat>,
) -> bool {
    accept_page_number_format_switch(part, number_format)
        || accept_field_format_switch(part, text_format)
}

pub(super) fn accept_page_field_format_switch_for_tail<'a>(
    part: &'a str,
    parts: &mut impl Iterator<Item = &'a str>,
    number_format: &mut Option<PageNumberFormat>,
    text_format: &mut Option<FieldTextFormat>,
) -> Option<bool> {
    accept_general_format_switch(part, parts, |format| {
        accept_page_field_format_switch(format, number_format, text_format)
    })
}

fn accept_page_number_format_switch(
    part: &str,
    number_format: &mut Option<PageNumberFormat>,
) -> bool {
    let mut format = number_format.map(|_| FieldNumberFormat::Arabic);
    let accepted = accept_field_number_format_switch(part, &mut format);
    if accepted {
        *number_format = format.map(page_number_format_from_field_format);
    }
    accepted
}

pub(super) fn page_number_format_from_field_format(format: FieldNumberFormat) -> PageNumberFormat {
    format.into()
}
