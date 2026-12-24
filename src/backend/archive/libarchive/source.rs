//! Reading an archive file for the decoders that take a stream.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};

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
}
