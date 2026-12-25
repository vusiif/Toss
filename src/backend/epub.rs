//! Read bounded EPUB OCF packages in their declared spine order.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use doxx::document::DocumentMetadata;
use doxx::{Document, DocumentElement};
use serde::Deserialize;
use zip::ZipArchive;
use zip::result::ZipError;

use crate::core::error::TossError;

mod xhtml;

const BOOK_BYTES: u64 = 128 * 1024 * 1024;
const ENTRY_COUNT: usize = 10_000;
const INDEX_BYTES: u64 = 4 * 1024 * 1024;
const CHAPTER_COUNT: usize = 1024;
const CHAPTER_BYTES: u64 = 2 * 1024 * 1024;
const TEXT_BYTES: u64 = 16 * 1024 * 1024;
const BLOCK_COUNT: usize = 65_536;
const IMAGE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct Container {
    rootfiles: RootFiles,
}

#[derive(Deserialize)]
struct RootFiles {
    #[serde(rename = "rootfile")]
    files: Vec<RootFile>,
}

#[derive(Deserialize)]
struct RootFile {
    #[serde(rename = "@full-path")]
    path: String,
    #[serde(rename = "@media-type")]
    mime: Option<String>,
}

#[derive(Deserialize)]
struct Package {
    #[serde(rename = "@version")]
    version: String,
    metadata: Metadata,
    manifest: Manifest,
    spine: Spine,
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(default, rename = "title")]
    titles: Vec<String>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(rename = "item")]
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "@id")]
    id: String,
    #[serde(rename = "@href")]
    href: String,
    #[serde(rename = "@media-type")]
    mime: String,
}

#[derive(Deserialize)]
struct Spine {
    #[serde(rename = "itemref")]
    items: Vec<SpineRef>,
}

#[derive(Deserialize)]
struct SpineRef {
    #[serde(rename = "@idref")]
    id: String,
    #[serde(rename = "@linear")]
    linear: Option<String>,
}

pub fn load(path: &Path, image_dir: Option<&Path>) -> Result<Document, TossError> {
    let metadata = fs::metadata(path).map_err(|err| TossError::from_io(path, err))?;
    if !metadata.is_file() {
        return Err(TossError::invalid_arguments(format!(
            "not a regular EPUB file: {}",
            path.display()
        )));
    }
    let file = crate::core::input::open_file(path).map_err(|err| TossError::from_io(path, err))?;
    read_book(path, file, metadata.len(), image_dir).map_err(|err| {
        let path = path.to_path_buf();
        match err {
            BookError::Encrypted(context) => TossError::Encrypted { path, context },
            BookError::Invalid(context) => TossError::CorruptInput { path, context },
        }
    })
}

enum BookError {
    Encrypted(String),
    Invalid(String),
}

impl From<String> for BookError {
    fn from(context: String) -> Self {
        Self::Invalid(context)
    }
}

impl From<&str> for BookError {
    fn from(context: &str) -> Self {
        Self::Invalid(context.into())
    }
}

fn read_book(
    path: &Path,
    mut file: File,
    length: u64,
    image_dir: Option<&Path>,
) -> Result<Document, BookError> {
    check_directory(&mut file, length)?;
    let mut zip = ZipArchive::new(file).map_err(|err| format!("invalid EPUB archive: {err}"))?;
    if zip.len() > ENTRY_COUNT {
        return Err("too many EPUB archive entries".into());
    }
    if read_part(&mut zip, "mimetype", 32)? != b"application/epub+zip" {
        return Err("invalid EPUB mimetype".into());
    }
    if zip.file_names().any(|name| {
        matches!(
            name.as_deref(),
            Ok("META-INF/encryption.xml" | "META-INF/rights.xml")
        )
    }) {
        return Err(BookError::Encrypted(
            "encrypted, obfuscated or DRM-protected EPUBs are not supported".into(),
        ));
    }
    let container: Container = parse_xml(&mut zip, "META-INF/container.xml")?;
    let root = container
        .rootfiles
        .files
        .into_iter()
        .find(|root| {
            root.mime
                .as_deref()
                .is_none_or(|mime| mime == "application/oebps-package+xml")
        })
        .ok_or("EPUB container has no supported package")?;
    let package_path = resolve_member("", &root.path).ok_or("invalid EPUB package path")?;
    let package: Package = parse_xml(&mut zip, &package_path)?;
    if !matches!(
        package.version.as_str(),
        "2.0" | "3.0" | "3.1" | "3.2" | "3.3"
    ) {
        return Err("only EPUB 2 and EPUB 3 packages are supported".into());
    }
    if package.spine.items.len() > CHAPTER_COUNT {
        return Err("too many EPUB spine entries".into());
    }
    let mut resources = HashMap::new();
    for item in package.manifest.items {
        if resources.insert(item.id.clone(), item).is_some() {
            return Err("duplicate EPUB manifest item ID".into());
        }
    }
    let mut images = Images {
        directory: image_dir,
        remaining: 32 * 1024 * 1024,
        files: HashMap::new(),
    };
    let mut elements = Vec::new();
    let mut remaining = TEXT_BYTES;
    let mut chapters = 0;
    for entry in package.spine.items {
        if entry.linear.as_deref() == Some("no") {
            continue;
        }
        let item = resources.get(&entry.id).ok_or("unknown EPUB spine item")?;
        if item.mime != "application/xhtml+xml" {
            return Err("the EPUB spine contains a non-XHTML chapter".into());
        }
        let name = resolve_member(&package_path, &item.href).ok_or("invalid EPUB chapter path")?;
        let bytes = read_part(&mut zip, &name, remaining.min(CHAPTER_BYTES))?;
        remaining -= bytes.len() as u64;
        let available_blocks = BLOCK_COUNT
            .checked_sub(elements.len() + 1)
            .ok_or("EPUB exceeds its content block budget")?;
        let chapter = xhtml::read(&bytes, available_blocks, |source| {
            let member = resolve_member(&name, source)?;
            images.stage(&mut zip, member)
        })
        .map_err(|err| format!("invalid EPUB chapter {name}: {err}"))?;
        chapters += 1;
        let title = chapter
            .title
            .unwrap_or_else(|| format!("Chapter {chapters}"));
        elements.push(DocumentElement::Heading {
            level: 1,
            text: title,
            number: None,
        });
        elements.extend(chapter.elements);
    }
    if chapters == 0 {
        return Err("EPUB contains no readable chapters".into());
    }
    let title = package
        .metadata
        .titles
        .iter()
        .map(|title| xhtml::clean(title))
        .find(|title| !title.is_empty())
        .or_else(|| {
            path.file_stem()
                .map(|name| xhtml::clean(&name.to_string_lossy()))
        })
        .unwrap_or_else(|| "EPUB".into());
    let word_count = elements
        .iter()
        .map(|element| match element {
            DocumentElement::Heading { text, .. } => text.split_whitespace().count(),
            DocumentElement::Paragraph { runs } => runs
                .iter()
                .map(|run| run.text.split_whitespace().count())
                .sum(),
            _ => 0,
        })
        .sum();
    Ok(Document {
        title,
        metadata: DocumentMetadata {
            file_path: path.to_string_lossy().into_owned(),
            file_size: length,
            word_count,
            page_count: chapters,
            created: None,
            modified: None,
            author: None,
        },
        elements,
        image_options: Default::default(),
        image_session: None,
    })
}

/// Check the ordinary ZIP end record before the ZIP reader allocates its index.
/// ZIP64 and multi-disk archives are outside the book and entry limits.
fn check_directory(file: &mut File, length: u64) -> Result<(), String> {
    const END_BYTES: usize = 22;
    const LOCATOR_BYTES: usize = 20;
    if length > BOOK_BYTES || length < END_BYTES as u64 {
        return Err("EPUB archive size is outside the supported range".into());
    }
    let tail_size = length.min((END_BYTES + LOCATOR_BYTES + u16::MAX as usize) as u64);
    file.seek(SeekFrom::End(-(tail_size as i64)))
        .map_err(|err| format!("cannot seek EPUB archive: {err}"))?;
    let mut tail = vec![0; tail_size as usize];
    file.read_exact(&mut tail)
        .map_err(|err| format!("cannot read EPUB archive index: {err}"))?;
    let offset = (0..=tail.len() - END_BYTES)
        .rev()
        .find(|&offset| {
            let record = &tail[offset..];
            record.starts_with(b"PK\x05\x06")
                && record.len()
                    == END_BYTES + usize::from(u16::from_le_bytes([record[20], record[21]]))
        })
        .ok_or("missing EPUB ZIP end record")?;
    let end = &tail[offset..offset + END_BYTES];
    let entries = u16::from_le_bytes([end[10], end[11]]) as usize;
    let index_bytes = u32::from_le_bytes([end[12], end[13], end[14], end[15]]) as u64;
    let index_offset = u32::from_le_bytes([end[16], end[17], end[18], end[19]]) as u64;
    let eocd_offset = length - tail_size + offset as u64;
    let zip64 =
        offset >= LOCATOR_BYTES && tail[offset - LOCATOR_BYTES..].starts_with(b"PK\x06\x07");
    if zip64
        || end[4..8] != [0; 4]
        || end[8..10] != end[10..12]
        || entries > ENTRY_COUNT
        || index_bytes > INDEX_BYTES
        || index_offset + index_bytes != eocd_offset
    {
        return Err("unsupported or oversized EPUB ZIP index".into());
    }
    Ok(())
}

fn parse_xml<T: serde::de::DeserializeOwned>(
    zip: &mut ZipArchive<File>,
    name: &str,
) -> Result<T, BookError> {
    let data = read_part(zip, name, INDEX_BYTES)?;
    quick_xml::de::from_reader(data.as_slice())
        .map_err(|err| format!("invalid EPUB metadata {name}: {err}").into())
}

fn read_part(zip: &mut ZipArchive<File>, name: &str, limit: u64) -> Result<Vec<u8>, BookError> {
    let entry = zip.by_name(name).map_err(|err| {
        let context = format!("EPUB entry {name}: {err}");
        match err {
            ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => {
                BookError::Encrypted(context)
            }
            _ => BookError::Invalid(context),
        }
    })?;
    if !entry.is_file() || entry.encrypted() || entry.size() > limit {
        return Err(
            format!("EPUB entry {name} is not a readable file within its size budget").into(),
        );
    }
    let mut bytes = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("cannot read EPUB entry {name}: {err}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("EPUB entry {name} exceeds its expanded size budget").into());
    }
    Ok(bytes)
}

/// Resolve only archive-relative URI paths. Never produce a host path.
fn resolve_member(base: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next()?;
    let decoded = percent_encoding::percent_decode_str(href)
        .decode_utf8()
        .ok()?;
    if decoded.is_empty()
        || decoded.starts_with('/')
        || decoded.contains([':', '\\'])
        || decoded.chars().any(char::is_control)
    {
        return None;
    }
    let mut parts: Vec<_> = base
        .rsplit_once('/')
        .map_or(Vec::new(), |(directory, _)| directory.split('/').collect());
    for segment in decoded.split('/') {
        match segment {
            ".." => {
                parts.pop()?;
            }
            "" | "." => {}
            _ => parts.push(segment),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

struct Images<'a> {
    directory: Option<&'a Path>,
    remaining: u64,
    files: HashMap<String, PathBuf>,
}

impl Images<'_> {
    fn stage(&mut self, zip: &mut ZipArchive<File>, member: String) -> Option<PathBuf> {
        let directory = self.directory?;
        if let Some(path) = self.files.get(&member) {
            return Some(path.clone());
        }
        if self.files.len() >= 128 || self.remaining == 0 {
            return None;
        }
        let extension = member.rsplit_once('.')?.1.to_ascii_lowercase();
        if !matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "gif" | "bmp") {
            return None;
        }
        let bytes = read_part(zip, &member, IMAGE_BYTES.min(self.remaining)).ok()?;
        self.remaining -= bytes.len() as u64;
        let output = directory.join(format!("image-{:03}.{extension}", self.files.len() + 1));
        fs::write(&output, bytes).ok()?;
        self.files.insert(member, output.clone());
        Some(output)
    }
}
