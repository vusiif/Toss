//! Read-only PE metadata for explicit inspection. An unreadable primary
//! header falls back to normal file facts. Each optional directory can fail
//! independently, without hiding the rest of the report.

mod display;
mod reader;
mod resources;
mod version;

use object::LittleEndian as LE;
use object::pe::*;
use object::read::ReadRef;
use object::read::pe::{DataDirectories, ImageNtHeaders, ImageOptionalHeader, SectionTable};
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

use reader::Reader;
use version::Version;

#[derive(Debug, Clone, Copy)]
enum Issue {
    Invalid,
    Limit,
}

type Result<T> = std::result::Result<T, Issue>;

pub(crate) struct Details {
    is_64: bool,
    dll: bool,
    machine: u16,
    subsystem: u16,
    imports: Result<Vec<String>>,
    delay_imports: Result<Vec<String>>,
    certificate: Result<bool>,
    signature: Option<String>,
    version: Result<Option<Version>>,
}

struct Image<'a> {
    data: &'a Reader,
    sections: SectionTable<'a>,
    directories: DataDirectories<'a>,
}

pub(crate) fn inspect(path: &Path, verify_signature: bool) -> Option<Details> {
    // Skip special files before opening (a pipe could block), and check
    // the actual handle as well. Avoid allocating a page for non-MZ inputs.
    if !path.is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    if verify_signature {
        use std::os::windows::fs::OpenOptionsExt;
        // Deny concurrent writes and replacement throughout both reads.
        options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
    }
    let mut file = options.read(true).open(path).ok()?;
    let initial = file.metadata().ok()?;
    if !initial.is_file() || initial.len() < size_of::<ImageDosHeader>() as u64 {
        return None;
    }
    let mut magic = [0; 2];
    file.read_exact(&mut magic).ok()?;
    if &magic != b"MZ" {
        return None;
    }

    let data = Reader::new(file, initial.len());
    let offset = u64::from(ImageDosHeader::parse(&data).ok()?.nt_headers_offset());
    if offset < size_of::<ImageDosHeader>() as u64 {
        return None;
    }
    let mut details = match object::read::pe::optional_header_magic(&data).ok()? {
        IMAGE_NT_OPTIONAL_HDR32_MAGIC => headers::<ImageNtHeaders32>(&data, offset)?,
        IMAGE_NT_OPTIONAL_HDR64_MAGIC => headers::<ImageNtHeaders64>(&data, offset)?,
        _ => return None,
    };
    let file = data.into_file();
    if verify_signature {
        details.signature = Some(match details.certificate {
            Ok(true) => crate::platform::signature::verify(path, &file),
            Ok(false) => "not found (no embedded certificate table)".into(),
            Err(_) => "not checked (unreadable certificate table)".into(),
        });
    }
    let end = path.metadata().ok()?;
    (initial.len() == end.len() && initial.modified().ok() == end.modified().ok())
        .then_some(details)
}

fn headers<Pe: ImageNtHeaders>(data: &Reader, mut offset: u64) -> Option<Details> {
    // Parse only the image headers. The COFF symbol table is unnecessary.
    let (nt, directories) = Pe::parse(data, &mut offset).ok()?;
    let file = nt.file_header();
    let flags = file.characteristics.get(LE);
    let count = file.number_of_sections.get(LE);
    if flags & IMAGE_FILE_EXECUTABLE_IMAGE == 0 || !(1..=96).contains(&count) {
        return None;
    }
    let sections = nt.sections(data, offset).ok()?;
    let header_size = u64::from(nt.optional_header().size_of_headers());
    let length = data.len().ok()?;
    if header_size < offset + u64::from(count) * size_of::<ImageSectionHeader>() as u64
        || header_size > length
    {
        return None;
    }
    let mut image_end = header_size;
    for section in sections.iter() {
        let size = section.size_of_raw_data.get(LE);
        if size != 0 {
            let start = u64::from(section.pointer_to_raw_data.get(LE));
            let end = start + u64::from(size);
            if start < header_size || end > length {
                return None;
            }
            image_end = image_end.max(end);
        }
    }
    let image = Image {
        data,
        sections,
        directories,
    };
    Some(Details {
        is_64: nt.is_type_64(),
        dll: flags & IMAGE_FILE_DLL != 0,
        machine: file.machine.get(LE),
        subsystem: nt.optional_header().subsystem(),
        certificate: image.certificate(image_end, length),
        signature: None,
        version: image.version(),
        imports: image.import_names(IMAGE_DIRECTORY_ENTRY_IMPORT, |d: &ImageImportDescriptor| {
            Ok((!d.is_null()).then(|| d.name.get(LE)))
        }),
        delay_imports: image.delay_imports(nt.is_type_64(), nt.optional_header().image_base()),
    })
}

impl Image<'_> {
    fn error(&self) -> Issue {
        if self.data.limited() {
            Issue::Limit
        } else {
            Issue::Invalid
        }
    }

    // A half-empty directory is malformed. DataDirectories::get alone
    // treats all entries with a zero address as absent.
    fn directory(&self, index: usize) -> Result<Option<(u32, u32)>> {
        match self
            .directories
            .iter()
            .nth(index)
            .map(ImageDataDirectory::address_range)
        {
            None | Some((0, 0)) => Ok(None),
            Some((0, _) | (_, 0)) => Err(Issue::Invalid),
            pair => Ok(pair),
        }
    }

    fn range(&self, rva: u32, size: u32) -> Result<u64> {
        let (start, left) = self.sections.pe_file_range_at(rva).ok_or(Issue::Invalid)?;
        if size > left || rva.checked_add(size).is_none() {
            return Err(Issue::Invalid);
        }
        Ok(u64::from(start))
    }

    fn delay_imports(&self, is_64: bool, image_base: u64) -> Result<Vec<String>> {
        // MSVC delayimp.h defines dlattrRva as bit 0. object 0.39.1's
        // IMAGE_DELAYLOAD_RVA_BASED instead names the high bit.
        const DLATTR_RVA: u32 = 1;
        self.import_names(
            IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT,
            |d: &ImageDelayloadDescriptor| {
                if d.is_null() {
                    return Ok(None);
                }
                let name = d.dll_name_rva.get(LE);
                let rva = match d.attributes.get(LE) {
                    DLATTR_RVA => name,
                    // Legacy PE32 descriptors store a VA instead of an RVA.
                    0 if !is_64 => name.checked_sub(image_base as u32).ok_or(Issue::Invalid)?,
                    _ => return Err(Issue::Invalid),
                };
                Ok(Some(rva))
            },
        )
    }

    fn import_names<D: object::pod::Pod>(
        &self,
        directory: usize,
        name_rva: impl Fn(&D) -> Result<Option<u32>>,
    ) -> Result<Vec<String>> {
        const MAX_LIBRARIES: usize = 128;
        let Some((rva, size)) = self.directory(directory)? else {
            return Ok(Vec::new());
        };
        let start = self.range(rva, size)?;
        // Read at most one extra descriptor for the required null terminator.
        let count = (size as usize / size_of::<D>()).min(MAX_LIBRARIES + 1);
        let descriptors = self
            .data
            .read_slice_at::<D>(start, count)
            .map_err(|_| self.error())?;
        let mut names = Vec::new();
        for desc in descriptors {
            let Some(rva) = name_rva(desc)? else {
                return Ok(names);
            };
            if names.len() == MAX_LIBRARIES {
                return Err(Issue::Limit);
            }
            if rva == 0 {
                return Err(Issue::Invalid);
            }
            let (pos, available) = self.sections.pe_file_range_at(rva).ok_or(Issue::Invalid)?;
            let offset = u64::from(pos);
            let name = self
                .data
                .read_bytes_at_until(offset..offset + u64::from(available.min(256)), 0)
                .map_err(|_| self.error())?;
            if name.is_empty() {
                return Err(Issue::Invalid);
            }
            names.push(String::from_utf8_lossy(name).into_owned());
        }
        Err(Issue::Invalid)
    }

    // The certificate directory uses a file offset, unlike RVA directories.
    // Check only record framing. No trust decision or catalog lookup is made.
    fn certificate(&self, image_end: u64, length: u64) -> Result<bool> {
        let Some((offset, size)) = self.directory(IMAGE_DIRECTORY_ENTRY_SECURITY)? else {
            return Ok(false);
        };
        let mut pos = u64::from(offset);
        let end = pos + u64::from(size);
        if !pos.is_multiple_of(8) || pos < image_end || end > length {
            return Err(Issue::Invalid);
        }
        for _ in 0..32 {
            if end - pos < 8 {
                return Err(Issue::Invalid);
            }
            let len = self
                .data
                .read_at::<object::U32<LE>>(pos)
                .map_err(|_| self.error())?
                .get(LE);
            if len < 8 {
                return Err(Issue::Invalid);
            }
            pos += u64::from(len).next_multiple_of(8);
            if pos > end {
                return Err(Issue::Invalid);
            }
            if pos == end {
                return Ok(true);
            }
        }
        Err(Issue::Limit)
    }
}
