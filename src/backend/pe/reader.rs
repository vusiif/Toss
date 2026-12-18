//! Bound both the requests and the memory retained by object::ReadCache.
//! The cache keeps every distinct (offset, length) until inspection ends.
//! Small reads in the same page must therefore use the same cache key.

use object::read::{ReadCache, ReadCacheOps, ReadRef};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

const PAGE: u64 = 16 * 1024;
const MAX_READ: u64 = 1024 * 1024;
const MAX_BYTES: u64 = 2 * MAX_READ;
const MAX_CALLS: u32 = 512;

// Keep object on its read_core feature set, without requiring its std adapter.
struct Source {
    file: File,
    length: u64,
}

impl ReadCacheOps for Source {
    fn len(&mut self) -> Result<u64, ()> {
        Ok(self.length)
    }

    fn seek(&mut self, offset: u64) -> Result<u64, ()> {
        self.file.seek(SeekFrom::Start(offset)).map_err(|_| ())
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        self.file.read(buf).map_err(|_| ())
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), ()> {
        self.file.read_exact(buf).map_err(|_| ())
    }
}

pub(super) struct Reader {
    cache: ReadCache<Source>,
    ranges: RefCell<BTreeSet<(u64, u64)>>,
    remaining: Cell<u64>,
    calls: Cell<u32>,
    limited: Cell<bool>,
}

impl Reader {
    pub(super) fn new(file: File, length: u64) -> Self {
        Self {
            cache: ReadCache::new(Source { file, length }),
            ranges: RefCell::default(),
            remaining: Cell::new(MAX_BYTES),
            calls: Cell::new(MAX_CALLS),
            limited: Cell::new(false),
        }
    }

    pub(super) fn limited(&self) -> bool {
        self.limited.get()
    }

    pub(super) fn into_file(self) -> File {
        self.cache.into_inner().file
    }
}

impl<'a> ReadRef<'a> for &'a Reader {
    fn len(self) -> Result<u64, ()> {
        (&self.cache).len()
    }

    fn read_bytes_at(self, offset: u64, size: u64) -> Result<&'a [u8], ()> {
        if self.limited() || self.calls.get() == 0 || size > MAX_READ {
            self.limited.set(true);
            return Err(());
        }
        self.calls.set(self.calls.get() - 1);
        let length = self.len()?;
        if offset.checked_add(size).is_none_or(|end| end > length) {
            return Err(());
        }
        if size == 0 {
            return Ok(&[]);
        }

        let page = offset / PAGE * PAGE;
        let (start, span) = if offset - page + size <= PAGE {
            (page, PAGE.min(length - page))
        } else {
            (offset, size)
        };
        if self.ranges.borrow_mut().insert((start, span)) {
            let Some(remaining) = self.remaining.get().checked_sub(span) else {
                self.limited.set(true);
                return Err(());
            };
            self.remaining.set(remaining);
        }
        let block = (&self.cache).read_bytes_at(start, span)?;
        let shift = (offset - start) as usize;
        block.get(shift..shift + size as usize).ok_or(())
    }

    fn read_bytes_at_until(self, range: Range<u64>, delimiter: u8) -> Result<&'a [u8], ()> {
        let size = range.end.checked_sub(range.start).ok_or(())?;
        let bytes = self.read_bytes_at(range.start, size)?;
        let end = bytes.iter().position(|&c| c == delimiter).ok_or(())?;
        Ok(&bytes[..end])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader() -> Reader {
        let file = File::open(std::env::current_exe().unwrap()).unwrap();
        let len = file.metadata().unwrap().len();
        Reader::new(file, len)
    }

    #[test]
    fn cache_charges_pages_once_and_checks_spanning_reads() {
        let r = reader();
        r.read_bytes_at(2, 4).unwrap();
        r.read_bytes_at(1, 5).unwrap();
        assert_eq!(r.remaining.get(), MAX_BYTES - PAGE);
        r.read_bytes_at(PAGE - 2, 4).unwrap();
        assert_eq!(r.remaining.get(), MAX_BYTES - PAGE - 4);
        assert!(r.read_bytes_at(u64::MAX, 2).is_err());
        assert!(r.read_bytes_at(r.len().unwrap(), 1).is_err());
        r.remaining.set(PAGE - 1);
        assert!(r.read_bytes_at(PAGE, 2).is_err());
        assert!(r.limited());
        assert!(r.read_bytes_at(PAGE, 2).is_err());
    }

    #[test]
    fn repeated_cache_hits_still_count_against_the_request_limit() {
        let r = reader();
        for _ in 0..MAX_CALLS {
            r.read_bytes_at(0, 2).unwrap();
        }
        assert!(r.read_bytes_at(0, 2).is_err());
        assert!(r.limited());
    }
}
