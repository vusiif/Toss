use super::*;

pub(crate) fn supports_toc_entry_field_syntax(instruction: &str) -> bool {
    toc_entry_field_syntax(instruction).is_some()
}

// Plain document/field bookmark REF only, mirroring computed_style_ref_source_ref_result:
// note/relative/paragraph-number/context REFs stay cached (return None) because
// those are layout-derived and out of scope for source-text splicing.
