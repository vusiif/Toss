//! A second strict CFB open for two quirks seen in Windows Installer caches.
//! Permissive CFB parsing would also skip the MiniFAT chain length check
//! before allocation. Keep the original read/seek limits across both opens.

use super::{Source, dword};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};

const END: u32 = 0xffff_fffe;

#[derive(Default)]
pub(super) struct Fixes(BTreeMap<u64, u8>);

impl Fixes {
    pub(super) fn collect(source: &mut Source, sector: u64, length: u64) -> Option<Self> {
        let mut read = |offset: u64, buf: &mut [u8]| {
            source.seek(SeekFrom::Start(offset)).ok()?;
            source.read_exact(buf).ok()
        };
        // Limit this compatibility path to FAT sectors listed in the header.
        let mut header = [0; 512];
        read(0, &mut header)?;
        let count = dword(&header, 44)? as usize;
        if !(1..=109).contains(&count) || dword(&header, 72)? != 0 {
            return None;
        }
        let offset = |id: u32| (u64::from(id) + 1) * sector;
        let mut used = BTreeSet::new();
        let mut fat = vec![0; count * sector as usize];
        for (i, chunk) in fat.chunks_exact_mut(sector as usize).enumerate() {
            let id = dword(&header, 76 + 4 * i)?;
            if offset(id) + sector > length || !used.insert(id) {
                return None;
            }
            read(offset(id), chunk)?;
        }

        let mut fixes = BTreeMap::new();
        let mut id = dword(&header, 48)?;
        let mut buf = vec![0; sector as usize];
        let mut root_len = 0;
        // Colour is a balancing hint. Preserve names, links and stream extents.
        for i in 0..(256 * 1024 / sector) {
            if offset(id) + sector > length || !used.insert(id) {
                return None;
            }
            read(offset(id), &mut buf)?;
            if i == 0 {
                root_len = u64::from_le_bytes(buf[120..128].try_into().ok()?);
            }
            for (index, entry) in buf.as_chunks::<128>().0.iter().enumerate() {
                if matches!(entry[66], 1 | 2) && entry[67] == 0 {
                    fixes.insert(offset(id) + index as u64 * 128 + 67, 0);
                }
            }
            id = dword(&fat, (id as usize).checked_mul(4)?)?;
            if id == END {
                break;
            }
        }
        if id != END {
            return None;
        }
        // One orphan end marker immediately beyond the root mini stream.
        // A longer tail or a live pointer to that slot still fails validation.
        if dword(&header, 64)? == 1 && root_len.is_multiple_of(64) {
            let mini = dword(&header, 60)?;
            let slot = root_len / 64 * 4;
            if offset(mini) + sector > length || !used.insert(mini) {
                return None;
            }
            if slot < sector {
                read(offset(mini), &mut buf)?;
                if dword(&buf, slot as usize)? == END {
                    fixes.insert(offset(mini) + slot, 0xfe);
                }
            }
        }
        (!fixes.is_empty()).then_some(Self(fixes))
    }

    // Consume each correction once, while CFB loads its allocation metadata.
    // Neither subsequent stream reads nor the file handed to WinTrust change.
    pub(super) fn apply(&mut self, offset: u64, bytes: &mut [u8]) {
        if self.0.is_empty() {
            return;
        }
        let range = offset..offset + bytes.len() as u64;
        while let Some((&at, &expected)) = self.0.range(range.clone()).next() {
            self.0.remove(&at);
            let byte = &mut bytes[(at - offset) as usize];
            if *byte == expected {
                // Red (0) to black (1), or ENDOFCHAIN to FREESECT (low byte).
                *byte |= 1;
            }
        }
    }
}
