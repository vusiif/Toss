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
    // The path may have been replaced since the check above.
    let len = file
        .metadata()
        .map_err(|err| TossError::from_io(path, err))?
        .len();
    read_book(path, file, len, image_dir).map_err(|err| {
        let path = path.to_path_buf();
        match err {
            BookError::Encrypted(context) => TossError::Encrypted { path, context },
            BookError::Limit(context) => TossError::other(format!("{}: {context}", path.display())),
            BookError::Invalid(context) => TossError::CorruptInput { path, context },
        }
    })
}

#[derive(Debug)]
enum BookError {
    Encrypted(String),
    /// Larger than Toss accepts, which says nothing about damage.
    Limit(String),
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
            .ok_or_else(|| BookError::Limit("EPUB exceeds its content block budget".into()))?;
        let chapter = xhtml::read(&bytes, available_blocks, |source| {
            let member = resolve_member(&name, source)?;
            images.stage(&mut zip, member)
        })
        .map_err(|err| match err {
            BookError::Invalid(context) => {
                BookError::Invalid(format!("invalid EPUB chapter {name}: {context}"))
            }
            BookError::Limit(context) => {
                BookError::Limit(format!("EPUB chapter {name}: {context}"))
            }
            other => other,
        })?;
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
    if !entry.is_file() || entry.encrypted() {
        return Err(format!("EPUB entry {name} is not a readable file").into());
    }
    let too_large = || {
        BookError::Limit(format!(
            "EPUB entry {name} exceeds its expanded size budget"
        ))
    };
    if entry.size() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("cannot read EPUB entry {name}: {err}"))?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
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
        if !matches!(
            extension.as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp"
        ) {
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

#[cfg(test)]
mod tests {
    use std::io::Write;

    use doxx::image_budget::ImageBudgetPolicy;
    use doxx::ratatui::Terminal;
    use doxx::ratatui::backend::TestBackend;
    use doxx::ratatui::style::Color;
    use doxx::ui::{App, AppOptions};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn corpus_webp(name: &str) -> Vec<u8> {
        fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/corpus/image")
                .join(name),
        )
        .unwrap()
    }

    fn write_epub(path: &Path, body: &str, assets: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        zip.start_file(
            "mimetype",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let container = r#"<?xml version="1.0"?>
            <container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0">
              <rootfiles><rootfile full-path="OPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles>
            </container>"#;
        let package = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
              <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>WebP EPUB</dc:title></metadata>
              <manifest><item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
              <spine><itemref idref="ch1"/></spine>
            </package>"#;
        let chapter = format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Pictures</title></head><body>{body}</body></html>"#
        );
        for (name, bytes) in [
            ("META-INF/container.xml", container.as_bytes()),
            ("OPS/package.opf", package.as_bytes()),
            ("OPS/text/ch1.xhtml", chapter.as_bytes()),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        for (name, bytes) in assets {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    fn render_page(app: &mut App, terminal: &mut Terminal<TestBackend>) -> String {
        terminal
            .draw(|frame| doxx::ui::render_document(frame, frame.area(), app))
            .unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn has_image_cell(terminal: &Terminal<TestBackend>, pred: impl Fn(Color) -> bool) -> bool {
        terminal.backend().buffer().content.iter().any(|cell| {
            matches!(cell.symbol(), "▀" | "▄" | " ") && (pred(cell.fg) || pred(cell.bg))
        })
    }

    #[test]
    fn stages_previews_and_admits_webp_including_uppercase_and_animated_first_frame() {
        let dir = tempfile::tempdir().unwrap();
        let epub_path = dir.path().join("pictures.epub");
        let staging = dir.path().join("staged");
        fs::create_dir(&staging).unwrap();

        let odd = corpus_webp("odd.webp");
        let alpha = corpus_webp("alpha.webp");
        let animated = corpus_webp("animated.webp");
        let panel = corpus_webp("panel.webp");

        let body = r#"
            <img src="../images/odd.webp" alt="Lossless"/>
            <img src="../images/UPPER.WEBP" alt="Uppercase"/>
            <img src="../images/animated.webp" alt="Animated"/>
            <img src="../images/panel.webp" alt="Lossy"/>
        "#;
        write_epub(
            &epub_path,
            body,
            &[
                ("OPS/images/odd.webp", &odd),
                ("OPS/images/UPPER.WEBP", &alpha),
                ("OPS/images/animated.webp", &animated),
                ("OPS/images/panel.webp", &panel),
            ],
        );

        let doc = load(&epub_path, Some(&staging)).unwrap();
        let staged: Vec<PathBuf> = doc
            .elements
            .iter()
            .filter_map(|el| match el {
                DocumentElement::Image { image_path, .. } => image_path.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(staged.len(), 4);
        assert!(
            staged
                .iter()
                .all(|p| p.extension().and_then(|e| e.to_str()) == Some("webp"))
        );
        assert_eq!(fs::read(&staged[0]).unwrap(), odd);
        assert_eq!(fs::read(&staged[1]).unwrap(), alpha);
        assert_eq!(fs::read(&staged[2]).unwrap(), animated);
        assert_eq!(fs::read(&staged[3]).unwrap(), panel);

        #[cfg(feature = "image")]
        {
            // Verify Toss's original-image WebP decoder opens the staged files,
            // including the one from an uppercase .WEBP member and animated first frame.
            let decoded_upper = crate::platform::raster::webp::decode(&staged[1])
                .unwrap()
                .expect("WebP header");
            assert_eq!((decoded_upper.width, decoded_upper.height), (3, 1));
            let decoded_anim = crate::platform::raster::webp::decode(&staged[2])
                .unwrap()
                .expect("WebP header");
            assert_eq!((decoded_anim.width, decoded_anim.height), (6, 4));
            assert_eq!(decoded_anim.pixels, [10, 60, 200, 255].repeat(24));
        }

        let mut app = App::new_lazy(
            doc,
            &AppOptions {
                images: true,
                epub: true,
                ..AppOptions::default()
            },
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();

        // Scroll to each image (element 0 is the chapter heading).
        for idx in 1..=4 {
            app.scroll_offset = idx;
            render_page(&mut app, &mut terminal);
            assert!(
                app.image_protocols.contains_key(&idx),
                "WebP element {idx} should decode for terminal preview"
            );
            assert!(!app.image_placeholders.contains_key(&idx));
        }

        // Animated WebP (element 3): first frame is (200, 60, 10), second frame is (30, 90, 200).
        // Verify exact first-frame pixels through doxx's decoder and in the rendered preview cell.
        let mut tracker = doxx::image_budget::ImageBudgetTracker::default();
        let decoded_preview = tracker.load_and_decode_element(0, &staged[2]).unwrap();
        assert_eq!((decoded_preview.width(), decoded_preview.height()), (6, 4));
        assert_eq!(decoded_preview.to_rgb8().get_pixel(0, 0).0, [200, 60, 10]);

        app.scroll_offset = 3;
        render_page(&mut app, &mut terminal);
        assert!(has_image_cell(&terminal, |c| {
            matches!(c, Color::Rgb(r, g, b) if r > g && r > b && r >= 20)
        }));
        assert!(!has_image_cell(&terminal, |c| {
            matches!(c, Color::Rgb(r, g, b) if b > r && b > g && b >= 20)
        }));

        // Pressing Enter admits all four WebPs in reading order for original viewing.
        app.scroll_offset = 2;
        app.image_open_requested = true;
        let request = app.take_image_request().unwrap();
        assert_eq!(request.images, staged);
        assert_eq!(request.index, 1);
    }

    #[test]
    fn damaged_and_oversized_webp_show_placeholders_and_never_crash() {
        let dir = tempfile::tempdir().unwrap();
        let epub_path = dir.path().join("bad-webp.epub");
        let staging = dir.path().join("staged");
        fs::create_dir(&staging).unwrap();

        let odd = corpus_webp("odd.webp");
        let truncated = &odd[..16];
        let mut corrupt = odd.clone();
        for b in &mut corrupt[24..] {
            *b ^= 0xff;
        }
        // VP8X canvas 40_000 x 1 exceeds the default 8192 width limit before pixel allocation.
        let mut oversized_dims = corpus_webp("animated.webp");
        assert_eq!(&oversized_dims[12..16], b"VP8X");
        oversized_dims[24..27].copy_from_slice(&39_999_u32.to_le_bytes()[..3]);

        // Over EPUB's per-image 8 MiB staging limit (compressible zeros keep the test fast).
        let mut over_stage_bytes = vec![0u8; IMAGE_BYTES as usize + 1];
        over_stage_bytes[..odd.len()].copy_from_slice(&odd);

        let body = r#"
            <img src="../images/truncated.webp" alt="Truncated"/>
            <img src="../images/corrupt.webp" alt="Corrupt"/>
            <img src="../images/oversized.webp" alt="Oversized"/>
            <img src="../images/huge.webp" alt="OverStage"/>
            <img src="../images/good.webp" alt="Good"/>
        "#;
        write_epub(
            &epub_path,
            body,
            &[
                ("OPS/images/truncated.webp", truncated),
                ("OPS/images/corrupt.webp", &corrupt),
                ("OPS/images/oversized.webp", &oversized_dims),
                ("OPS/images/huge.webp", &over_stage_bytes),
                ("OPS/images/good.webp", &odd),
            ],
        );

        let doc = load(&epub_path, Some(&staging)).unwrap();
        // Element 4 (huge.webp) must not be staged at all.
        assert!(matches!(
            &doc.elements[4],
            DocumentElement::Image {
                image_path: None,
                ..
            }
        ));
        let good_path = match &doc.elements[5] {
            DocumentElement::Image {
                image_path: Some(p),
                ..
            } => p.clone(),
            other => panic!("expected staged good.webp, got {other:?}"),
        };

        let mut app = App::new_lazy(
            doc,
            &AppOptions {
                images: true,
                epub: true,
                image_budget: Some(ImageBudgetPolicy::default()),
                ..AppOptions::default()
            },
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

        for idx in 1..=4 {
            app.scroll_offset = idx;
            let text = render_page(&mut app, &mut terminal);
            assert!(
                !app.image_protocols.contains_key(&idx),
                "bad/oversized WebP {idx} must not enter protocols"
            );
            assert!(
                text.contains("[Image: "),
                "element {idx} must render placeholder, got:\n{text}"
            );
            app.image_open_requested = true;
            assert!(
                app.take_image_request().is_none(),
                "element {idx} must not open as original"
            );
        }
        assert!(
            app.image_placeholders
                .get(&3)
                .unwrap()
                .contains("dimensions 40000x4 exceed limit 8192x8192")
        );
        // Only the valid 7x5 RGB good.webp (element 5, already visible below the 4 placeholders)
        // may charge the budget; none of the 4 rejected WebPs may consume bytes.
        assert_eq!(app.budget_tracker.cumulative_bytes_used(), 7 * 5 * 3);

        // Valid WebP after the rejected ones decodes and opens cleanly.
        app.scroll_offset = 5;
        render_page(&mut app, &mut terminal);
        assert!(app.image_protocols.contains_key(&5));
        assert_eq!(app.budget_tracker.cumulative_bytes_used(), 7 * 5 * 3);
        app.image_open_requested = true;
        let request = app.take_image_request().unwrap();
        assert_eq!(request.images, vec![good_path]);
        assert_eq!(request.index, 0);
    }

    #[test]
    fn webp_respects_epub_staged_image_count_limit() {
        let dir = tempfile::tempdir().unwrap();
        let epub_path = dir.path().join("many-webp.epub");
        let staging = dir.path().join("staged");
        fs::create_dir(&staging).unwrap();

        let odd = corpus_webp("odd.webp");
        let mut body = String::new();
        let mut names = Vec::with_capacity(129);
        for i in 0..129 {
            body.push_str(&format!(r#"<img src="../images/img-{i:03}.webp"/>"#));
            names.push(format!("OPS/images/img-{i:03}.webp"));
        }
        let assets: Vec<(&str, &[u8])> =
            names.iter().map(|n| (n.as_str(), odd.as_slice())).collect();
        write_epub(&epub_path, &body, &assets);

        let doc = load(&epub_path, Some(&staging)).unwrap();
        let staged_count = doc
            .elements
            .iter()
            .filter(|el| {
                matches!(
                    el,
                    DocumentElement::Image {
                        image_path: Some(_),
                        ..
                    }
                )
            })
            .count();
        assert_eq!(staged_count, 128);
        assert!(matches!(
            doc.elements.last(),
            Some(DocumentElement::Image {
                image_path: None,
                ..
            })
        ));
    }
}
