//! Locate RT_VERSION by following exactly the type, name and language levels.
//! Read directory records by offset. Unrelated resources can be very large.

use super::{Image, Issue, Result, Version, version};
use object::LittleEndian as LE;
use object::pe::*;
use object::read::ReadRef;

impl Image<'_> {
    pub(super) fn version(&self) -> Result<Option<Version>> {
        let Some((address, size)) = self.directory(IMAGE_DIRECTORY_ENTRY_RESOURCE)? else {
            return Ok(None);
        };
        let start = self.range(address, size)?;
        let checked = |offset: u64, bytes: u64| {
            if offset + bytes > u64::from(size) {
                return Err(Issue::Invalid);
            }
            Ok(start + offset)
        };
        let entries = |offset: u64| -> Result<&[ImageResourceDirectoryEntry]> {
            let header = size_of::<ImageResourceDirectory>() as u64;
            let table = self
                .data
                .read_at::<ImageResourceDirectory>(checked(offset, header)?)
                .map_err(|_| self.error())?;
            let count = usize::from(table.number_of_named_entries.get(LE))
                + usize::from(table.number_of_id_entries.get(LE));
            if count > 256 {
                return Err(Issue::Limit);
            }
            let bytes = (count * size_of::<ImageResourceDirectoryEntry>()) as u64;
            self.data
                .read_slice_at(checked(offset + header, bytes)?, count)
                .map_err(|_| self.error())
        };
        let Some(kind) = entries(0)?
            .iter()
            .find(|e| e.name_or_id().id() == Some(RT_VERSION))
        else {
            return Ok(None);
        };
        let names = entries(subdirectory(kind)?)?;
        let name = names
            .iter()
            .find(|e| e.name_or_id().id() == Some(1))
            .or_else(|| names.first())
            .ok_or(Issue::Invalid)?;
        let languages = entries(subdirectory(name)?)?;
        let mut failure = Issue::Invalid;
        for language in languages.iter().take(8) {
            let offset = language.offset_to_data_or_directory.get(LE);
            if offset & IMAGE_RESOURCE_DATA_IS_DIRECTORY != 0 {
                continue;
            }
            let Ok(pos) = checked(
                u64::from(offset),
                size_of::<ImageResourceDataEntry>() as u64,
            ) else {
                continue;
            };
            match self.version_at(pos, language.name_or_id().id().unwrap_or(0)) {
                Ok(version) => return Ok(Some(version)),
                Err(Issue::Limit) => failure = Issue::Limit,
                Err(Issue::Invalid) => {}
            }
        }
        Err(if languages.len() > 8 {
            Issue::Limit
        } else {
            failure
        })
    }

    fn version_at(&self, pos: u64, language: u16) -> Result<Version> {
        let entry = self
            .data
            .read_at::<ImageResourceDataEntry>(pos)
            .map_err(|_| self.error())?;
        let len = entry.size.get(LE);
        if len > u32::from(u16::MAX) {
            return Err(Issue::Limit);
        }
        let offset = self.range(entry.offset_to_data.get(LE), len)?;
        let block = self
            .data
            .read_bytes_at(offset, u64::from(len))
            .map_err(|_| self.error())?;
        version::parse(block, language).ok_or(Issue::Invalid)
    }
}

fn subdirectory(entry: &ImageResourceDirectoryEntry) -> Result<u64> {
    let offset = entry.offset_to_data_or_directory.get(LE);
    if offset & IMAGE_RESOURCE_DATA_IS_DIRECTORY == 0 {
        return Err(Issue::Invalid);
    }
    Ok(u64::from(offset & !IMAGE_RESOURCE_DATA_IS_DIRECTORY))
}
