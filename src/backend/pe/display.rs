//! Keep untrusted names on a single terminal line, including redirected output.

use super::{Details, Issue};
use object::pe::*;
use std::fmt::{Display, Write};

impl Issue {
    fn label(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Limit => "inspection limit reached",
        }
    }
}

fn field(out: &mut String, key: &str, value: impl Display) {
    writeln!(out, "{key:<13}: {value}").expect("writing to String");
}

fn text(value: &str) -> String {
    value.escape_debug().to_string()
}

impl Details {
    pub(crate) fn append_to(&self, out: &mut String) {
        field(out, "PE format", if self.is_64 { "PE32+" } else { "PE32" });
        field(out, "Image kind", if self.dll { "DLL" } else { "EXE" });
        let arch = match self.machine {
            IMAGE_FILE_MACHINE_I386 => "x86",
            IMAGE_FILE_MACHINE_AMD64 => "x86-64",
            IMAGE_FILE_MACHINE_ARMNT => "ARM",
            IMAGE_FILE_MACHINE_ARM64 => "ARM64",
            IMAGE_FILE_MACHINE_ARM64EC => "ARM64EC",
            IMAGE_FILE_MACHINE_ARM64X => "ARM64X",
            IMAGE_FILE_MACHINE_IA64 => "IA-64",
            _ => &format!("unknown (0x{:04x})", self.machine.0),
        };
        field(out, "Machine", arch);
        let subsystem = match self.subsystem {
            IMAGE_SUBSYSTEM_WINDOWS_GUI => "Windows GUI",
            IMAGE_SUBSYSTEM_WINDOWS_CUI => "Windows console",
            IMAGE_SUBSYSTEM_NATIVE => "Native",
            IMAGE_SUBSYSTEM_EFI_APPLICATION => "EFI application",
            _ => &format!("unknown ({})", self.subsystem.0),
        };
        field(out, "Subsystem", subsystem);
        match &self.version {
            Ok(Some(v)) => {
                let fixed = v.fixed.map(|[a, b, c, d]| format!("{a}.{b}.{c}.{d}"));
                let file = v.file_version.as_deref().map(text);
                field(
                    out,
                    "File version",
                    fixed.as_deref().or(file.as_deref()).unwrap_or("not found"),
                );
                if let (Some(number), Some(label)) = (&fixed, &file)
                    && number != label
                {
                    field(out, "Version text", label);
                }
                if let Some(name) = &v.product {
                    field(out, "Product", text(name));
                }
                if let Some(company) = &v.company {
                    field(out, "Company", text(company));
                }
            }
            Ok(None) => field(out, "File version", "not found"),
            Err(issue) => field(out, "File version", issue.label()),
        }
        field(
            out,
            "Certificate table",
            match self.certificate {
                Ok(true) if self.signature.is_some() => "present",
                Ok(true) => "present (not verified)",
                Ok(false) => "not found",
                Err(issue) => issue.label(),
            },
        );
        if let Some(status) = &self.signature {
            field(out, "Embedded signature", &status.embedded);
            field(out, "Catalog signature", &status.catalog);
        }
        for (label, imports) in [
            ("Imports", &self.imports),
            ("Delay imports", &self.delay_imports),
        ] {
            match imports {
                Ok(names) if names.is_empty() => field(out, label, "none"),
                Ok(names) => field(
                    out,
                    label,
                    names.iter().map(|s| text(s)).collect::<Vec<_>>().join(", "),
                ),
                Err(issue) => field(out, label, issue.label()),
            }
        }
    }
}
