//! Bounded decoding of the VS_VERSION_INFO resource. Block lengths are bytes,
//! but a String's value length counts UTF-16 code units including the NUL.

#[derive(Debug, Default)]
pub(super) struct Version {
    pub(super) fixed: Option<[u16; 4]>,
    pub(super) file_version: Option<String>,
    pub(super) product: Option<String>,
    pub(super) company: Option<String>,
}

pub(super) fn parse(blob: &[u8], language: u16) -> Option<Version> {
    let root = blocks(blob, 1).next()?;
    if root.key != "VS_VERSION_INFO" || root.kind != 0 || !matches!(root.size, 0 | 52) {
        return None;
    }
    let (value, children) = root.data.split_at_checked(root.size)?;
    let mut result = localized_strings(children, language).unwrap_or_default();
    result.fixed = fixed_version(value);
    (result.fixed.is_some() || result.has_strings()).then_some(result)
}

fn fixed_version(data: &[u8]) -> Option<[u16; 4]> {
    if data.get(..4)? != 0xfeef04bdu32.to_le_bytes() {
        return None;
    }
    // Read the high WORD first within each little-endian file version DWORD.
    Some([
        word(data, 10)?,
        word(data, 8)?,
        word(data, 14)?,
        word(data, 12)?,
    ])
}

fn localized_strings(children: &[u8], language: u16) -> Option<Version> {
    let mut fallback = None;
    for group in blocks(children, 16) {
        if group.key != "StringFileInfo" || group.size != 0 {
            continue;
        }
        for table in blocks(group.data, 16) {
            // Each key is a four-digit language ID and a four-digit code page.
            if table.size != 0
                || table.key.len() != 8
                || !table.key.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let fields = Version::from_table(table.data);
            if !fields.has_strings() {
                continue;
            }
            // Keep all fields from one translation.
            if u16::from_str_radix(&table.key[..4], 16).ok() == Some(language) {
                return Some(fields);
            }
            fallback.get_or_insert(fields);
        }
    }
    fallback
}

impl Version {
    fn has_strings(&self) -> bool {
        self.file_version.is_some() || self.product.is_some() || self.company.is_some()
    }

    fn from_table(data: &[u8]) -> Self {
        let mut fields = Self::default();
        for entry in blocks(data, 64) {
            let field = match entry.key.as_str() {
                "FileVersion" => &mut fields.file_version,
                "ProductName" => &mut fields.product,
                "CompanyName" => &mut fields.company,
                _ => continue,
            };
            if field.is_none() {
                *field = entry.text();
            }
        }
        fields
    }
}

struct Block<'a> {
    key: String,
    size: usize,
    kind: u16,
    data: &'a [u8],
}

fn blocks(mut siblings: &[u8], limit: usize) -> impl Iterator<Item = Block<'_>> {
    std::iter::from_fn(move || {
        let len = usize::from(word(siblings, 0)?);
        if len < 8 {
            return None;
        }
        let block = siblings.get(..len)?;
        // Each sibling starts on a DWORD boundary. Never read past the parent.
        siblings = siblings.get(len.next_multiple_of(4)..).unwrap_or_default();
        Some(block)
    })
    .take(limit)
    .filter_map(Block::read)
}

impl<'a> Block<'a> {
    fn read(block: &'a [u8]) -> Option<Self> {
        let end = (6..block.len().min(6 + 64 * 2))
            .step_by(2)
            .find(|&i| word(block, i) == Some(0))?;
        Some(Self {
            key: decode(&block[6..end])?,
            size: usize::from(word(block, 2)?),
            kind: word(block, 4)?,
            data: block.get((end + 2).next_multiple_of(4)..)?,
        })
    }

    fn text(&self) -> Option<String> {
        if self.kind != 1 || self.size > 512 {
            return None;
        }
        let bytes = self.data.get(..self.size * 2)?;
        let text = decode(bytes.strip_suffix(&[0, 0])?)?;
        (!text.trim().is_empty() && !text.contains('\0')).then_some(text)
    }
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn decode(data: &[u8]) -> Option<String> {
    let (pairs, []) = data.as_chunks::<2>() else {
        return None;
    };
    let units = pairs.iter().copied().map(u16::from_le_bytes);
    char::decode_utf16(units).collect::<Result<_, _>>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn block(key: &str, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
        let binary = key == "VS_VERSION_INFO";
        let size = if binary { value.len() } else { value.len() / 2 };
        let mut bytes = vec![0, 0];
        bytes.extend((size as u16).to_le_bytes());
        bytes.extend(u16::from(!binary).to_le_bytes());
        bytes.extend(utf16(key));
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes.extend(value);
        for child in children {
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            bytes.extend(child);
        }
        let length = bytes.len() as u16;
        bytes[..2].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    fn fixed() -> Vec<u8> {
        let mut bytes = vec![0; 52];
        bytes[..4].copy_from_slice(&0xfeef04bdu32.to_le_bytes());
        bytes[8..16].copy_from_slice(&[2, 0, 1, 0, 4, 0, 3, 0]);
        bytes
    }

    #[test]
    fn resource_language_wins_without_mixing_tables() {
        let en = block(
            "040904B0",
            &[],
            &[
                block("CompanyName", &utf16("Sample"), &[]),
                block("ProductName", &utf16("Reader"), &[]),
            ],
        );
        let zh = block(
            "080404b0",
            &[],
            &[
                block("ProductName", &utf16("阅读器 📚"), &[]),
                block("FileVersion", &utf16("1.2 preview"), &[]),
            ],
        );
        let root = block(
            "VS_VERSION_INFO",
            &fixed(),
            &[
                block("VarFileInfo", &[], &[]),
                block("StringFileInfo", &[], &[en, zh]),
            ],
        );
        let matched = parse(&root, 0x0804).unwrap();
        assert_eq!(matched.fixed, Some([1, 2, 3, 4]));
        assert_eq!(matched.file_version.as_deref(), Some("1.2 preview"));
        assert_eq!(matched.product.as_deref(), Some("阅读器 📚"));
        assert_eq!(matched.company, None);
        let fallback = parse(&root, 0).unwrap();
        assert_eq!(fallback.company.as_deref(), Some("Sample"));
        assert_eq!(fallback.product.as_deref(), Some("Reader"));
    }

    #[test]
    fn bad_or_oversized_text_does_not_hide_valid_siblings() {
        let fields = [
            block("CompanyName", &[0, 0xd8, 0, 0], &[]),
            block("CompanyName", &utf16("a\0b"), &[]),
            block("ProductName", &utf16(&"x".repeat(512)), &[]),
            block("FileVersion", &[b'1', 0], &[]),
            block("FileVersion", &utf16("OK"), &[]),
        ];
        let table = block("000004b0", &[], &fields);
        let root = block(
            "VS_VERSION_INFO",
            &[],
            &[block("StringFileInfo", &[], &[table])],
        );
        let parsed = parse(&root, 0).unwrap();
        assert_eq!(parsed.fixed, None);
        assert_eq!(parsed.company, None);
        assert_eq!(parsed.product, None);
        assert_eq!(parsed.file_version.as_deref(), Some("OK"));
    }

    #[test]
    fn malformed_children_leave_valid_fixed_version_intact() {
        for child in [vec![0; 8], vec![255; 8], vec![8, 0, 0, 0, 1, 0, 1, 0]] {
            let root = block("VS_VERSION_INFO", &fixed(), &[child]);
            assert_eq!(parse(&root, 0).unwrap().fixed, Some([1, 2, 3, 4]));
        }
        let root = block("VS_VERSION_INFO", &fixed(), &[]);
        for end in 0..root.len() {
            assert!(parse(&root[..end], 0).is_none());
        }
        assert!(parse(&block("VS_VERSION_INFO", &[0; 52], &[]), 0).is_none());
    }

    #[test]
    fn ignores_fields_beyond_the_table_budget() {
        let mut fields = vec![block("Other", &[], &[]); 64];
        fields.push(block("CompanyName", &utf16("Too late"), &[]));
        let table = block("040904b0", &[], &fields);
        let group = block("StringFileInfo", &[], &[table]);
        assert!(parse(&block("VS_VERSION_INFO", &[], &[group]), 0).is_none());
    }
}
