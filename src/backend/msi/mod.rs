//! Read only the small set of MSI database streams needed by explicit info.
//! Do not open a Windows Installer session, resolve transforms or visit cabinets.

mod compat;
mod summary;

use msi_cfb::CompoundFile;
use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const MIB: usize = 1024 * 1024;
const MAX_FILE: u64 = 512 * MIB as u64;
const MAX_ROWS: usize = 4096;
// CLSID 000C1084-0000-0000-C000-000000000046 in COM storage byte order.
const PACKAGE: &[u8; 16] = b"\x84\x10\x0c\x00\x00\x00\x00\x00\xc0\x00\x00\x00\x00\x00\x00\x46";
// MSI table names have a U+4840 prefix and pack pairs of six-bit characters.
const POOL: &str = "\u{4840}\u{3f3f}\u{4577}\u{446c}\u{3e6a}\u{44b2}\u{482f}";
const DATA: &str = "\u{4840}\u{3f3f}\u{4577}\u{446c}\u{3b6a}\u{45e4}\u{4824}";
const TABLES: &str = "\u{4840}\u{3f7f}\u{4164}\u{422f}\u{4836}";
const PROPERTY: &str = "\u{4840}\u{4559}\u{44f2}\u{4568}\u{4737}";
const FIELDS: [(&[u8], &str); 6] = [
    (b"ProductName", "Product"),
    (b"ProductVersion", "Version"),
    (b"Manufacturer", "Manufacturer"),
    (b"ProductLanguage", "Language ID"),
    (b"ProductCode", "Product code"),
    (b"UpgradeCode", "Upgrade code"),
];

// Bound reads across seeks, including CFB allocation tables and directory sectors.
struct Source {
    file: File,
    remaining: usize,
    seeks: u32,
    offset: u64,
    fixes: compat::Fixes,
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.len() > self.remaining {
            return Err(io::Error::other("MSI read limit"));
        }
        let n = self.file.read(buf)?;
        self.remaining -= n;
        self.fixes.apply(self.offset, &mut buf[..n]);
        self.offset += n as u64;
        Ok(n)
    }
}

impl Seek for Source {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.seeks = self
            .seeks
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("MSI seek limit"))?;
        let offset = self.file.seek(pos)?;
        // The CFB reader sizes its allocation table from a seek to EOF.
        if offset > MAX_FILE {
            return Err(io::Error::other("MSI size limit"));
        }
        self.offset = offset;
        Ok(offset)
    }
}

pub(super) fn inspect(
    path: &Path,
    file: File,
    length: u64,
    verify_signature: bool,
) -> Option<String> {
    // Preflight the root entry before building a FAT for unrelated OLE files.
    // Strict mode checks the MiniFAT chain against the header before allocating it.
    if length > MAX_FILE {
        return None;
    }
    let mut source = Source {
        file,
        remaining: 16 * MIB,
        seeks: 65_536,
        offset: 0,
        fixes: compat::Fixes::default(),
    };
    let mut header = [0; 68];
    source.rewind().ok()?;
    source.read_exact(&mut header).ok()?;
    let sector = match (word(&header, 26)?, word(&header, 30)?) {
        (3, 9) => 512u64,
        (4, 12) => 4096,
        _ => return None,
    };
    if u64::from(dword(&header, 64)?) * sector > MIB as u64 {
        return None;
    }
    let dir = (u64::from(dword(&header, 48)?) + 1) * sector;
    if dir + sector > length {
        return None;
    }
    source.seek(SeekFrom::Start(dir + 80)).ok()?;
    let mut clsid = [0; 16];
    source.read_exact(&mut clsid).ok()?;
    if &clsid != PACKAGE {
        return None;
    }
    let options = || msi_cfb::OpenOptions::new().strict().max_buffer_size(MIB);
    let mut db = match options().open_with(&mut source) {
        Ok(db) => db,
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            source.fixes = compat::Fixes::collect(&mut source, sector, length)?;
            options().open_with(&mut source).ok()?
        }
        Err(_) => return None,
    };
    if &db.root_entry().clsid().to_bytes_le() != PACKAGE {
        return None;
    }
    let pool = stream(&mut db, POOL, MIB)?;
    let data = stream(&mut db, DATA, 8 * MIB)?;
    let strings = Strings::parse(&pool, &data)?;
    let tables = stream(&mut db, TABLES, strings.width * MAX_ROWS)?;
    let properties = stream(&mut db, PROPERTY, strings.width * 2 * MAX_ROWS)?;
    let mut report = strings.properties(&tables, &properties)?;
    if let Some(bytes) = stream(&mut db, "\u{5}SummaryInformation", 64 * 1024) {
        summary::append(&bytes, &mut report);
    }
    if verify_signature {
        let status = package_signature(path, db);
        writeln!(report, "{:<13}: {status}", "MSI signature").ok()?;
    }
    Some(report)
}

fn package_signature(path: &Path, db: CompoundFile<&mut Source>) -> String {
    // Only the root DigitalSignature stream carries the package signature.
    // The extended metadata stream alone cannot authenticate the package.
    match db.entry("\u{5}DigitalSignature") {
        Ok(entry) if entry.is_stream() && !entry.is_empty() => {
            // Return the original read handle to WinTrust without reopening the path.
            crate::platform::signature::verify_msi(path, &db.into_inner().file)
        }
        Err(err)
            if err.kind() == io::ErrorKind::NotFound
                && !db.exists("\u{5}MsiDigitalSignatureEx") =>
        {
            "not found (no embedded MSI signature stream)".into()
        }
        _ => "not checked (invalid MSI signature stream)".into(),
    }
}

fn stream(db: &mut CompoundFile<&mut Source>, name: &str, limit: usize) -> Option<Vec<u8>> {
    let mut stream = db.open_stream(name).ok()?;
    let len = usize::try_from(stream.len()).ok()?;
    if len > limit {
        return None;
    }
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn word(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..)?.get(..2)?.try_into().ok()?,
    ))
}

fn dword(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..)?.get(..4)?.try_into().ok()?,
    ))
}

struct Strings<'a> {
    width: usize,
    page: u16,
    values: Vec<&'a [u8]>,
}

impl<'a> Strings<'a> {
    fn parse(pool: &[u8], mut data: &'a [u8]) -> Option<Self> {
        let flags = dword(pool, 0)?;
        let width = if flags >> 31 == 0 { 2 } else { 3 };
        let page = u16::try_from(flags & 0x7fff_ffff).ok()?;
        let (entries, remainder) = pool[4..].as_chunks::<4>();
        if !remainder.is_empty() {
            return None;
        }
        let mut entries = entries.iter();
        // Index zero is NULL. Unused slots still consume an index.
        let mut values: Vec<&[u8]> = vec![&[]];
        while let Some(entry) = entries.next() {
            let mut len = word(entry, 0)? as usize;
            if len == 0 && word(entry, 2)? != 0 {
                len = u32::from_le_bytes(*entries.next()?) as usize;
            }
            let (value, rest) = data.split_at_checked(len)?;
            values.push(value);
            data = rest;
        }
        data.is_empty().then_some(Self {
            width,
            page,
            values,
        })
    }

    fn get(&self, id: &[u8]) -> Option<&'a [u8]> {
        let mut index = word(id, 0)? as usize;
        if self.width == 3 {
            index |= usize::from(*id.get(2)?) << 16;
        }
        self.values.get(index).copied()
    }

    fn properties(&self, tables: &[u8], rows: &[u8]) -> Option<String> {
        if !tables.len().is_multiple_of(self.width) || !rows.len().is_multiple_of(2 * self.width) {
            return None;
        }
        // Merging a module into a package retains ModuleSignature. A standalone
        // merge module has no Feature table (MSI Merge Module Database).
        let mut has_properties = false;
        let mut has_module = false;
        let mut has_features = false;
        for id in tables.chunks_exact(self.width) {
            match self.get(id)? {
                b"Property" => has_properties = true,
                b"ModuleSignature" => has_module = true,
                b"Feature" => has_features = true,
                b"TargetImages" => return None,
                _ => (),
            }
        }
        if !has_properties || (has_module && !has_features) {
            return None;
        }
        // MSI tables are column-major. The Property table has two string columns.
        let (keys, values) = rows.split_at(rows.len() / 2);
        let mut selected = [None; FIELDS.len()];
        for (key, value) in keys
            .chunks_exact(self.width)
            .zip(values.chunks_exact(self.width))
        {
            let name = self.get(key)?;
            let value = self.get(value)?;
            if let Some(i) = FIELDS.iter().position(|&(key, _)| name == key)
                && selected[i].replace(value).is_some()
            {
                return None;
            }
        }
        // Require both ProductName and ProductCode for an installer identity.
        if selected[0]?.is_empty() || selected[4]?.is_empty() {
            return None;
        }
        let mut out = String::new();
        for ((_, label), bytes) in FIELDS.into_iter().zip(selected) {
            if let Some(value) = bytes.filter(|s| !s.is_empty()) {
                let text = decode(value, self.page);
                writeln!(out, "{label:<13}: {}", text.escape_debug()).ok()?;
            }
        }
        Some(out)
    }
}

fn decode(value: &[u8], page: u16) -> String {
    if value.len() > 1024 {
        return "inspection limit reached".into();
    }
    if value.is_ascii() {
        return String::from_utf8_lossy(value).into_owned();
    }
    let encoding: Option<&encoding_rs::Encoding> = codepage::to_encoding_no_replacement(page);
    encoding
        .and_then(|enc| enc.decode_without_bom_handling_and_without_replacement(value))
        .map_or_else(
            || format!("unreadable (code page {page})"),
            |s| s.into_owned(),
        )
}
