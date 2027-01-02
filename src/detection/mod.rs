//! File classification.
//!
//! The order is fixed by the detection strategy (§6):
//!
//! 1. **Directory first** — a directory is decided before any extension
//!    logic runs, because extensions do not describe directories.
//! 2. **Confirmed content** — the content-detection build checks supported
//!    binary formats before using the extension as a routing hint.
//! 3. **Fallback** — use the extension or a small header probe when content
//!    detection has no conclusive answer.
//!
//! Classification never fails. An unrecognised file becomes [`Kind::Unknown`]
//! rather than an error, because `toss <anything>` must keep defined
//! behaviour (§7).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::core::input::Input;

/// What Toss has decided an input is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Directory,
    Archive,
    Compressed,
    #[cfg(feature = "content-detection")]
    CorruptArchive,
    Image,
    Media,
    Document,
    LegacyDocument,
    Epub,
    Pdf,
    Spreadsheet,
    Workbook,
    Unknown,
}

impl Kind {
    /// The feature that would act on this kind, for diagnostics (§5).
    ///
    /// [`Kind::Unknown`] has none: there is no handler to name, only a file
    /// Toss cannot classify, and the honest reply is about the file itself.
    pub const fn default_action(self) -> Option<&'static str> {
        match self {
            Self::Directory => Some("directory compression"),
            Self::Archive => Some("archive extraction"),
            Self::Compressed => Some("file decompression"),
            #[cfg(feature = "content-detection")]
            Self::CorruptArchive => Some("archive extraction"),
            Self::Image => Some("image viewing"),
            Self::Media => Some("media playback"),
            Self::Document | Self::LegacyDocument => Some("document viewing"),
            Self::Epub => Some("EPUB reading"),
            Self::Pdf => Some("PDF viewing"),
            Self::Spreadsheet | Self::Workbook => Some("spreadsheet viewing"),
            Self::Unknown => None,
        }
    }

    /// The word this kind is reported under (§7).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::Archive => "archive",
            Self::Compressed => "compressed file",
            #[cfg(feature = "content-detection")]
            Self::CorruptArchive => "archive",
            Self::Image => "image",
            Self::Media => "media",
            Self::Document | Self::LegacyDocument => "document",
            Self::Epub => "EPUB",
            Self::Pdf => "PDF",
            Self::Spreadsheet | Self::Workbook => "spreadsheet",
            Self::Unknown => "unknown",
        }
    }
}

/// Bytes a fallback probe may read, whatever the file's size (§35).
///
/// Sixteen covers the longest signature used here — the 12-byte RIFF form
/// type — with room to spare.
pub const SNIFF_LEN: usize = 16;

/// Classify a resolved input. Never returns an error.
pub fn classify(input: &Input) -> Kind {
    match input {
        Input::Directory(_) => Kind::Directory,
        Input::File(path) => classify_file(path),
    }
}

fn classify_file(path: &Path) -> Kind {
    // Check the resolved target before extension routing or any header read.
    // Opening a FIFO, even through a symlink, can block waiting for a writer.
    if !path.is_file() {
        return Kind::Unknown;
    }
    classify_regular_file(path)
}

/// Fast sibling filter for image directory browsing.
///
/// Known image suffixes match without opening the file; known non-image
/// suffixes (archives, media, documents, spreadsheets, common text/binary
/// files) are skipped without touching the disk; only extensionless or
/// unrecognised suffixes fall back to a bounded 16-byte header sniff.
pub(crate) fn is_sibling_image(path: &Path) -> bool {
    if let Some(kind) = kind_from_extension(path) {
        return kind == Kind::Image;
    }
    if let Some(ext) = path.extension().and_then(|s| s.to_str())
        && is_known_non_image_extension(ext)
    {
        return false;
    }
    crate::core::input::open_file(path)
        .and_then(|mut file| sniff(path, &mut file))
        .is_ok_and(|kind| kind == Kind::Image)
}

fn is_known_non_image_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt"
            | "text"
            | "log"
            | "md"
            | "markdown"
            | "rst"
            | "tex"
            | "srt"
            | "vtt"
            | "json"
            | "jsonl"
            | "ndjson"
            | "json5"
            | "jsonc"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "svg"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "inf"
            | "cfg"
            | "conf"
            | "config"
            | "properties"
            | "reg"
            | "sh"
            | "bash"
            | "ps1"
            | "psm1"
            | "bat"
            | "cmd"
            | "sql"
            | "py"
            | "js"
            | "ts"
            | "rs"
            | "go"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cs"
            | "java"
            | "kt"
            | "rb"
            | "php"
            | "lua"
            | "diff"
            | "patch"
            | "lock"
            | "exe"
            | "dll"
            | "msi"
            | "iso"
            | "bin"
            | "o"
            | "a"
            | "so"
            | "lib"
            | "obj"
            | "pdb"
            | "d"
            | "rlib"
            | "rmeta"
            | "db"
            | "sqlite"
            | "nef"
            | "cr2"
            | "arw"
            | "dng"
    )
}

/// The caller has already checked the file type, including during directory scans.
pub(crate) fn classify_regular_file(path: &Path) -> Kind {
    #[cfg(not(feature = "content-detection"))]
    {
        // Without content detection, a known suffix needs no file access.
        if let Some(kind) = kind_from_extension(path) {
            return kind;
        }
        crate::core::input::open_file(path)
            .and_then(|mut file| sniff(path, &mut file))
            .unwrap_or(Kind::Unknown)
    }
    #[cfg(feature = "content-detection")]
    {
        let Ok(mut file) = crate::core::input::open_file(path) else {
            return kind_from_extension(path).unwrap_or(Kind::Unknown);
        };
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Kind::Unknown;
        }
        classify_open(path, &mut file).unwrap_or(Kind::Unknown)
    }
}

/// Use the same handle for content detection and fallback, including the text reader.
/// Calling KindProbe's path API as well would link a second set of generic detectors.
#[cfg(any(feature = "content-detection", feature = "text-reader"))]
pub(crate) fn classify_open(path: &Path, file: &mut File) -> std::io::Result<Kind> {
    use std::io::Seek;

    let hint = kind_from_extension(path);
    #[cfg(feature = "content-detection")]
    {
        let options = kindprobe::DetectOptions {
            extension_hint: probe_extension(path).map(str::to_owned),
            ..Default::default()
        };
        if let Ok(result) = kindprobe::detect_reader_core(file, &options)
            && let Some(kind) = probe_kind(result, hint)
        {
            return Ok(kind);
        }
    }
    if let Some(kind) = hint {
        return Ok(kind);
    }
    file.rewind()?;
    sniff(path, file)
}

/// Match KindProbe's path hints without expanding Toss's archive routing policy.
#[cfg(feature = "content-detection")]
fn probe_extension(path: &Path) -> Option<&str> {
    if let Some(name) = path.file_name()?.to_str() {
        for suffix in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
            if name
                .get(name.len().saturating_sub(suffix.len())..)
                .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
            {
                return Some(&suffix[1..]);
            }
        }
    }
    path.extension()?.to_str()
}

#[cfg(feature = "content-detection")]
fn probe_kind(result: kindprobe::DetectionCore, hint: Option<Kind>) -> Option<Kind> {
    use kindprobe::{Identification, Inspection, Verification};
    if hint == Some(Kind::Archive)
        && result
            .warning
            .is_some_and(|(code, _)| code == "zip.truncated_or_corrupted")
    {
        return Some(Kind::CorruptArchive);
    }
    if matches!(result.container_id, Some("zip" | "cfb"))
        && (result.inspection != Inspection::Complete
            || result.identification == Identification::ContainerOnly)
    {
        // Leave a named ZIP to the archive backend when deeper inspection was
        // inconclusive. Named Office files keep their read-only routes.
        return Some(match hint {
            Some(Kind::Archive) if result.container_id == Some("zip") => Kind::Archive,
            Some(kind @ (Kind::Document | Kind::LegacyDocument | Kind::Workbook | Kind::Epub)) => {
                kind
            }
            _ => Kind::Unknown,
        });
    }
    if result.identification != Identification::Format {
        return None;
    }
    match result.format_id? {
        // Do not turn an explicitly named read-only document into an extraction.
        "zip" | "7z" | "rar" => Some(hint.unwrap_or(Kind::Archive)),
        "docx" if result.verification == Verification::Structure => Some(Kind::Document),
        "doc" if result.verification == Verification::Structure => Some(Kind::LegacyDocument),
        "xlsx" | "xlsm" if result.verification == Verification::Structure => Some(Kind::Workbook),
        "epub" if result.verification == Verification::Structure => Some(Kind::Epub),
        "pdf" => Some(Kind::Pdf),
        "jpeg" | "png" | "bmp" | "gif" | "webp" => Some(Kind::Image),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "mp3" | "flac" | "wav" => Some(Kind::Media),
        // A confirmed ZIP package with an archive suffix can still be extracted.
        // For example, an ordinary ZIP with a JAR manifest often has a .zip name.
        _ if hint == Some(Kind::Archive)
            && result.container_id == Some("zip")
            && result.category == "package"
            && result.verification == Verification::Structure =>
        {
            Some(Kind::Archive)
        }
        // Do not use the old ZIP magic fallback for unsupported Office containers.
        _ if matches!(hint, None | Some(Kind::Archive)) && result.container_id == Some("zip") => {
            Some(Kind::Unknown)
        }
        _ => None,
    }
}

/// Recognize only the compound suffix. Keep the original, possibly non-UTF-8 stem.
pub(crate) fn compressed_tar_stem(path: &Path) -> Option<&std::ffi::OsStr> {
    let ext = path.extension()?;
    if !ext.eq_ignore_ascii_case("gz") && !ext.eq_ignore_ascii_case("xz") {
        return None;
    }
    let inner = Path::new(path.file_stem()?);
    if inner.extension()?.eq_ignore_ascii_case("tar") {
        inner.file_stem()
    } else {
        None
    }
}

fn kind_from_extension(path: &Path) -> Option<Kind> {
    // A non-UTF-8 extension falls through to sniffing rather than being
    // unwrapped or lossily decoded (§22).
    let extension = path.extension()?.to_str()?;

    match extension.to_ascii_lowercase().as_str() {
        // Compound .tar.gz/.tar.xz stay archives; standalone .gz/.xz are single files.
        "zip" | "7z" | "rar" | "tar" | "tgz" | "txz" => Some(Kind::Archive),
        "gz" | "xz" if compressed_tar_stem(path).is_some() => Some(Kind::Archive),
        "gz" | "xz" => Some(Kind::Compressed),
        // v0.1 images (§18.3)
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "ico" => {
            Some(Kind::Image)
        }
        // v0.1 media (§18.4)
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "mp3" | "flac" | "wav" => Some(Kind::Media),
        // Word documents (WORD_VIEWER.md §4.C)
        "docx" => Some(Kind::Document),
        "doc" => Some(Kind::LegacyDocument),
        "epub" => Some(Kind::Epub),
        "pdf" => Some(Kind::Pdf),
        "xlsx" | "xlsm" => Some(Kind::Workbook),
        "csv" | "tsv" => Some(Kind::Spreadsheet),
        _ => None,
    }
}

fn sniff(path: &Path, file: &mut File) -> std::io::Result<Kind> {
    let mut header = [0; SNIFF_LEN];
    let count = fill_header(file, &mut header)?;
    let header = &header[..count];
    let kind = kind_from_magic(header)
        .or_else(|| (path.extension().is_none() && is_tiff_or_icon(header)).then_some(Kind::Image));
    Ok(kind.unwrap_or(Kind::Unknown))
}

/// Signatures believed only of a file without a suffix: camera raw files and
/// others are TIFF inside, and an icon opens with little more than zeroes.
fn is_tiff_or_icon(header: &[u8]) -> bool {
    header.starts_with(b"II\x2a\0")
        || header.starts_with(b"MM\0\x2a")
        // One picture or more, and the byte its first entry keeps at zero.
        || (header.starts_with(&[0, 0, 1, 0])
            && header.get(4..6).is_some_and(|count| count != [0, 0])
            && header.get(9) == Some(&0))
}

/// Fill the fixed header buffer without reading past the sniff budget.
fn fill_header(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }

    Ok(filled)
}

fn kind_from_magic(header: &[u8]) -> Option<Kind> {
    if header.starts_with(b"%PDF-") {
        return Some(Kind::Pdf);
    }
    // Archives
    if header.starts_with(b"PK\x03\x04")
        || header.starts_with(b"PK\x05\x06")
        || header.starts_with(b"PK\x07\x08")
    {
        return Some(Kind::Archive);
    }
    if header.starts_with(b"7z\xBC\xAF\x27\x1C") {
        return Some(Kind::Archive);
    }
    // Both RAR4 (`Rar!\x1A\x07\x00`) and RAR5 (`Rar!\x1A\x07\x01\x00`)
    // share this six-byte prefix.
    if header.starts_with(b"Rar!\x1A\x07") {
        return Some(Kind::Archive);
    }

    // Images
    if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(Kind::Image);
    }
    if header.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(Kind::Image);
    }
    if header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a") {
        return Some(Kind::Image);
    }
    if header.starts_with(b"BM") {
        return Some(Kind::Image);
    }

    // RIFF carries its form type at offset 8, so WebP, AVI and WAVE share a
    // prefix and must be told apart by those four bytes.
    if header.starts_with(b"RIFF") && header.get(8..12) == Some(&b"WEBP"[..]) {
        return Some(Kind::Image);
    }

    // Media
    if header.get(8..12) == Some(&b"AVI "[..]) || header.get(8..12) == Some(&b"WAVE"[..]) {
        return Some(Kind::Media);
    }
    // ISO base media: `....ftyp` identifies MP4, MOV and friends.
    if header.get(4..8) == Some(&b"ftyp"[..]) {
        return Some(Kind::Media);
    }
    if header.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(Kind::Media); // Matroska / WebM
    }
    if header.starts_with(b"fLaC") || header.starts_with(b"ID3") {
        return Some(Kind::Media);
    }

    None
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Kind, SNIFF_LEN, classify, fill_header, kind_from_extension, kind_from_magic};
    use crate::core::input::Input;

    fn manifest(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
    }

    #[test]
    fn a_directory_is_decided_before_any_extension_logic() {
        assert_eq!(
            classify(&Input::Directory(manifest("src"))),
            Kind::Directory
        );
    }

    #[test]
    fn every_v001_family_maps_from_its_extension() {
        let cases = [
            ("a.zip", Kind::Archive),
            ("a.7z", Kind::Archive),
            ("a.rar", Kind::Archive),
            ("a.TAR", Kind::Archive),
            ("a.TgZ", Kind::Archive),
            ("a.TXZ", Kind::Archive),
            ("a.Tar.Xz", Kind::Archive),
            ("a.Tar.GZ", Kind::Archive),
            ("server.log.gz", Kind::Compressed),
            ("dump.sql.XZ", Kind::Compressed),
            ("a.jpg", Kind::Image),
            ("a.jpeg", Kind::Image),
            ("a.png", Kind::Image),
            ("a.bmp", Kind::Image),
            ("a.gif", Kind::Image),
            ("a.WebP", Kind::Image),
            ("a.tif", Kind::Image),
            ("a.TIFF", Kind::Image),
            ("a.ico", Kind::Image),
            ("a.mp4", Kind::Media),
            ("a.mkv", Kind::Media),
            ("a.webm", Kind::Media),
            ("a.avi", Kind::Media),
            ("a.mov", Kind::Media),
            ("a.mp3", Kind::Media),
            ("a.flac", Kind::Media),
            ("a.wav", Kind::Media),
            ("a.docx", Kind::Document),
            ("a.doc", Kind::LegacyDocument),
            ("a.DOC", Kind::LegacyDocument),
            ("a.PDF", Kind::Pdf),
            ("a.XLSX", Kind::Workbook),
            ("a.xlsm", Kind::Workbook),
            ("a.csv", Kind::Spreadsheet),
            ("a.TSV", Kind::Spreadsheet),
        ];

        for (name, expected) in cases {
            assert_eq!(
                kind_from_extension(Path::new(name)),
                Some(expected),
                "wrong kind for {name}"
            );
        }
    }

    #[test]
    fn extensions_are_case_insensitive() {
        for name in ["A.JPG", "Archive.7Z", "clip.MKV", "report.DOCX"] {
            assert!(
                kind_from_extension(Path::new(name)).is_some(),
                "{name} was not recognised"
            );
        }
    }

    #[test]
    fn an_unusable_extension_falls_through_rather_than_deciding() {
        // No extension, an unknown one, and a dotfile with no extension at all.
        for name in ["README", "notes.dat", ".gitignore"] {
            assert_eq!(kind_from_extension(Path::new(name)), None, "for {name}");
        }
    }

    #[cfg(feature = "content-detection")]
    #[test]
    fn probe_hints_preserve_compound_suffixes_without_adding_archive_routes() {
        for (name, expected, archive) in [
            ("日志.TAR.Gz", Some("tar.gz"), true),
            ("a.b.Tar.XZ", Some("tar.xz"), true),
            ("a.tar.BZ2", Some("tar.bz2"), false),
            ("a.tar.zst", Some("tar.zst"), false),
            (".tar.gz", Some("tar.gz"), false),
            ("tar.gz", Some("gz"), false),
            ("notar.GZ", Some("GZ"), false),
            ("x.tar.gz.log", Some("log"), false),
            ("文档.txt", Some("txt"), false),
            ("README", None, false),
        ] {
            let path = Path::new(name);
            assert_eq!(super::probe_extension(path), expected, "{name}");
            assert_eq!(
                kind_from_extension(path) == Some(Kind::Archive),
                archive,
                "{name}"
            );
        }
    }

    #[cfg(all(unix, feature = "content-detection"))]
    #[test]
    fn invalid_utf8_stems_keep_the_last_extension_hint() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"\xff.tar.XZ"));
        assert_eq!(super::probe_extension(path), Some("XZ"));
        assert_eq!(kind_from_extension(path), Some(Kind::Archive));
    }

    #[cfg(feature = "content-detection")]
    #[test]
    fn office_detection_stays_on_the_open_file_after_path_replacement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("renamed.log");
        for (fixture, kind) in [
            (
                "tests/fixtures/word-legacy/nested_tables.doc",
                Kind::LegacyDocument,
            ),
            (
                "third_party/toss-sheet/tests/fixtures/basic.xlsx",
                Kind::Workbook,
            ),
        ] {
            std::fs::copy(manifest(fixture), &path).unwrap();
            assert_eq!(super::classify_regular_file(&path), kind);
            let mut file = std::fs::File::open(&path).unwrap();
            std::fs::rename(&path, root.path().join(kind.label())).unwrap();
            std::fs::write(&path, b"%PDF-1.7\n").unwrap();
            assert_eq!(super::classify_open(&path, &mut file).unwrap(), kind);
            assert_eq!(super::classify_regular_file(&path), Kind::Pdf);
        }
    }

    #[test]
    fn tiff_and_icon_contents_do_not_overrule_another_suffix() {
        let root = tempfile::tempdir().unwrap();
        for sample in ["odd.tif", "sizes.ico"] {
            let source = manifest("tests/corpus/image").join(sample);
            for (name, kind) in [
                ("scan", Kind::Image),
                ("scan.jpg", Kind::Image),
                ("scan.nef", Kind::Unknown),
                ("scan.dat", Kind::Unknown),
            ] {
                let path = root.path().join(name);
                std::fs::copy(&source, &path).unwrap();
                assert_eq!(super::classify_regular_file(&path), kind, "{sample} {name}");
            }
        }
    }

    #[test]
    fn magic_bytes_identify_each_family_without_a_usable_extension() {
        let cases: [(&[u8], Kind); 17] = [
            (b"RIFF\x00\x00\x00\x00WEBPVP8 ", Kind::Image),
            (b"PK\x03\x04rest", Kind::Archive),
            (b"%PDF-1.7", Kind::Pdf),
            (b"PK\x05\x06", Kind::Archive),
            (b"7z\xBC\xAF\x27\x1C", Kind::Archive),
            (b"Rar!\x1A\x07\x00", Kind::Archive),
            (b"Rar!\x1A\x07\x01\x00", Kind::Archive),
            (&[0xFF, 0xD8, 0xFF, 0xE0], Kind::Image),
            (
                &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0],
                Kind::Image,
            ),
            (b"GIF89a...", Kind::Image),
            (b"BM\x36\x00", Kind::Image),
            (b"RIFF\x00\x00\x00\x00AVI LIST", Kind::Media),
            (b"RIFF\x00\x00\x00\x00WAVEfmt ", Kind::Media),
            (b"\x00\x00\x00\x18ftypisom", Kind::Media),
            (&[0x1A, 0x45, 0xDF, 0xA3, 0x01], Kind::Media),
            (b"fLaC\x00\x00", Kind::Media),
            (b"ID3\x04\x00", Kind::Media),
        ];

        for (header, expected) in cases {
            assert_eq!(kind_from_magic(header), Some(expected), "for {header:?}");
        }
    }

    #[test]
    fn an_unrecognised_header_is_left_unanswered_rather_than_guessed_at() {
        // `None` means "no signature matched"; the caller turns that into
        // `Kind::Unknown`, which is what lets the info fallback speak about
        // the file instead of pretending to know its type (§7).
        assert_eq!(kind_from_magic(b"not a known format at all"), None);
        assert_eq!(kind_from_magic(&[0x00, 0x01, 0x02, 0x03]), None);
    }

    #[test]
    fn a_header_shorter_than_a_signature_is_not_guessed_at() {
        // `ftyp` sits at offset 4, so a two-byte file cannot contain it.
        assert_eq!(kind_from_magic(b"\x00\x00"), None);
        assert_eq!(kind_from_magic(b""), None);
    }

    #[test]
    fn a_file_with_no_extension_is_identified_by_its_contents() {
        let path = std::env::temp_dir().join(format!("toss-detect-{}.bin", std::process::id()));
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.resize(4096, 0);
        std::fs::write(&path, &bytes).expect("temp file written");

        let kind = classify(&Input::File(path.clone()));

        let _ = std::fs::remove_file(&path);
        assert_eq!(kind, Kind::Image);
    }

    #[test]
    fn sniffing_reads_a_header_only_never_the_whole_file() {
        // One megabyte, far larger than the sniff budget.
        let path = std::env::temp_dir().join(format!("toss-bounded-{}.bin", std::process::id()));
        std::fs::write(&path, vec![0u8; 1024 * 1024]).expect("temp file written");

        let mut buf = [0u8; SNIFF_LEN];
        let read = fill_header(&mut std::fs::File::open(&path).unwrap(), &mut buf).unwrap();

        let _ = std::fs::remove_file(&path);
        assert!(
            read <= SNIFF_LEN,
            "read {read} bytes, budget is {SNIFF_LEN}"
        );
    }

    #[test]
    fn an_unreadable_or_missing_file_degrades_to_unknown_rather_than_failing() {
        let missing = manifest("definitely-not-here-for-detection");
        assert_eq!(classify(&Input::File(missing)), Kind::Unknown);
    }

    #[test]
    fn unknown_inputs_name_no_action_so_the_report_can_be_about_the_file() {
        assert_eq!(Kind::Unknown.default_action(), None);
        assert_eq!(Kind::Archive.default_action(), Some("archive extraction"));
        assert_eq!(
            Kind::Directory.default_action(),
            Some("directory compression")
        );
    }
}
