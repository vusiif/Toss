//! Reading an archive file for the decoders that take a stream.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::ptr;

/// A buffered file that keeps its buffer across short seeks. The decoders
/// read in small pieces and may seek before each one.
pub(super) struct Source {
    file: BufReader<File>,
    position: u64,
}

impl Source {
    pub fn new(file: File) -> Self {
        Self {
            file: BufReader::with_capacity(64 * 1024, file),
            position: 0,
        }
    }

    /// Read up to `capacity` bytes at `offset` straight into an uninitialized
    /// caller buffer without zeroing it or allocating a scratch buffer.
    ///
    /// # Safety
    ///
    /// `dst` must be writable for at least `capacity` bytes.
    pub unsafe fn read_at_raw(
        &mut self,
        offset: u64,
        dst: *mut u8,
        capacity: usize,
    ) -> io::Result<usize> {
        if capacity == 0 {
            return Ok(0);
        }
        if self.position != offset {
            self.seek(SeekFrom::Start(offset))?;
        }
        let available = loop {
            match self.file.fill_buf() {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                outcome => break outcome?,
            }
        };
        let count = available.len().min(capacity);
        if count > 0 {
            // SAFETY: `dst` is writable for `capacity >= count` bytes and does
            // not overlap the private `BufReader` buffer.
            unsafe { ptr::copy_nonoverlapping(available.as_ptr(), dst, count) };
            self.file.consume(count);
            self.position += count as u64;
        }
        Ok(count)
    }
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(buffer)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if let SeekFrom::Start(target) = to
            && let Ok(offset) = i64::try_from(i128::from(target) - i128::from(self.position))
        {
            self.file.seek_relative(offset)?;
            self.position = target;
        } else {
            self.position = self.file.seek(to)?;
        }
        Ok(self.position)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn seeking_the_source_matches_the_file() {
        let bytes: Vec<u8> = (0..300_000u32).map(|n| (n / 7) as u8).collect();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        file.rewind().unwrap();
        let mut source = Source::new(file);
        for start in [0, 100, 70_000, 69_000, 299_990, 5, 65_536, 65_535] {
            assert_eq!(source.seek(SeekFrom::Start(start)).unwrap(), start);
            let mut piece = [0; 10];
            source.read_exact(&mut piece).unwrap();
            assert_eq!(piece, bytes[start as usize..][..10]);
            assert_eq!(source.stream_position().unwrap(), start + 10);
        }
        assert_eq!(source.seek(SeekFrom::End(0)).unwrap(), 300_000);
        assert_eq!(source.seek(SeekFrom::Current(-3)).unwrap(), 299_997);
        assert_eq!(source.read(&mut [0; 10]).unwrap(), 3);
    }

    #[test]
    fn raw_reads_match_sequential_and_random_offsets() {
        let bytes: Vec<u8> = (0..150_000u32)
            .map(|n| (n.wrapping_mul(31) >> 3) as u8)
            .collect();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        file.rewind().unwrap();
        let mut source = Source::new(file);

        let mut sequential = Vec::new();
        let mut offset = 0u64;
        let mut chunk = [std::mem::MaybeUninit::<u8>::uninit(); 10_000];
        loop {
            // SAFETY: `chunk` is writable for `chunk.len()` bytes.
            let count = unsafe {
                source
                    .read_at_raw(offset, chunk.as_mut_ptr().cast::<u8>(), chunk.len())
                    .unwrap()
            };
            if count == 0 {
                break;
            }
            for byte in &chunk[..count] {
                // SAFETY: `read_at_raw` initialized the first `count` bytes.
                sequential.push(unsafe { byte.assume_init() });
            }
            offset += count as u64;
        }
        assert_eq!(sequential, bytes);

        let mut tail = [std::mem::MaybeUninit::<u8>::uninit(); 16];
        // SAFETY: `tail` is writable for 16 bytes.
        let count = unsafe {
            source
                .read_at_raw(149_995, tail.as_mut_ptr().cast::<u8>(), 16)
                .unwrap()
        };
        assert_eq!(count, 5);
        for (i, byte) in tail[..count].iter().enumerate() {
            // SAFETY: initialized by `read_at_raw`.
            assert_eq!(unsafe { byte.assume_init() }, bytes[149_995 + i]);
        }
    }
}
