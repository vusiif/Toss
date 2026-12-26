//! Minimal OLE2/CFB access: open the container and read named streams.

use std::io::{Cursor, Read};

use crate::error::{Error, Result};

/// `.doc` magic — OLE2/CFB compound file header.
pub(crate) fn is_ole2(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes[0..8] == [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]
}

/// An opened compound file backed by an owned byte buffer.
pub(crate) struct Container {
    inner: cfb::CompoundFile<Cursor<Vec<u8>>>,
}

impl Container {
    pub(crate) fn open(bytes: &[u8]) -> Result<Self> {
        if !is_ole2(bytes) {
            return Err(Error::NotOle2);
        }
        let inner = cfb::CompoundFile::open(Cursor::new(bytes.to_vec()))?;
        Ok(Self { inner })
    }

    /// Read a root-level stream by name, e.g. `"WordDocument"`. Returns `None`
    /// when the stream does not exist (so callers can try alternates).
    pub(crate) fn stream(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = format!("/{name}");
        if !self.inner.exists(&path) || !self.inner.is_stream(&path) {
            return Ok(None);
        }
        let mut s = self.inner.open_stream(&path)?;
        let mut buf = Vec::new();
        s.read_to_end(&mut buf)?;
        Ok(Some(buf))
    }

    /// Read a required stream, erroring if absent.
    pub(crate) fn required(&mut self, name: &'static str) -> Result<Vec<u8>> {
        self.stream(name)?.ok_or(Error::MissingStream(name))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// A stream whose sector chain is cut short by a damaged FAT entry must not
    /// be read as if it were complete.
    #[test]
    fn a_cut_stream_is_an_error() {
        let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        file.create_stream("/WordDocument")
            .unwrap()
            .write_all(&[7; 40_000])
            .unwrap();
        let mut bytes = file.into_inner().into_inner();
        let mut whole = Container::open(&bytes).unwrap();
        assert_eq!(whole.required("WordDocument").unwrap().len(), 40_000);

        // The FAT is the sector named first in the header's list. Point the
        // fifth sector of the stream past the end of the file.
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let sector = 1usize << u16::from_le_bytes([bytes[30], bytes[31]]);
        let fat = (word(76) + 1) * sector;
        let link = (0..sector / 4)
            .map(|entry| fat + entry * 4)
            .filter(|&at| word(at) == (at - fat) / 4 + 1)
            .nth(4)
            .unwrap();
        bytes[link..link + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());

        let cut = Container::open(&bytes).and_then(|mut c| c.required("WordDocument"));
        assert!(cut.is_err(), "read {} bytes", cut.unwrap().len());
    }
}
