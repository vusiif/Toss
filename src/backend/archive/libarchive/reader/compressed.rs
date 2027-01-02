//! Supply one checked gzip or XZ stream to the TAR reader. Neither native
//! libarchive filters nor external programs participate in decoding.

mod xz;

use std::cell::RefCell;
use std::ffi::c_void;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::rc::Rc;

use flate2::bufread::{GzDecoder, MultiGzDecoder};

use super::{ArchiveError, raw};
use crate::backend::archive::types::CompressionMethod;

// 100,000 ordinary 512-byte headers plus worst-case per-entry padding
// consume just under 98 MiB. Count metadata, skipped bodies and padding
// against a separate stream limit even when none of it reaches disk.
const TAR_OVERHEAD: u64 = 128 * 1024 * 1024;
const MAX_END_PADDING: u64 = 1024 * 1024;

enum Decoder {
    Gzip(GzDecoder<BufReader<File>>),
    Xz(xz::Xz),
}

pub(super) struct Stream {
    decoder: Decoder,
    buffer: Box<[u8]>,
    limit: u64,
    delivered: u64,
    last_nonzero_end: u64,
    pub(super) error: Option<ArchiveError>,
}

fn gzip_error(err: io::Error) -> ArchiveError {
    ArchiveError::CorruptArchive(format!("gzip: {err}"))
}

impl Stream {
    pub(super) fn detect(
        mut input: BufReader<File>,
        total_bytes: u64,
    ) -> Result<Option<Self>, ArchiveError> {
        let prefix = input
            .fill_buf()
            .map_err(|err| ArchiveError::BackendFailure(err.to_string()))?;
        let decoder = if prefix.starts_with(&[0x1f, 0x8b]) {
            Decoder::Gzip(GzDecoder::new(input))
        } else if prefix.starts_with(b"\xfd7zXZ\0") {
            Decoder::Xz(xz::Xz::new(input, false)?)
        } else {
            return Ok(None);
        };
        Ok(Some(Self::new(decoder, total_bytes)))
    }

    pub(super) fn method(&self) -> CompressionMethod {
        match self.decoder {
            Decoder::Gzip(_) => CompressionMethod::Gzip,
            Decoder::Xz(_) => CompressionMethod::Xz,
        }
    }

    fn new(decoder: Decoder, total_bytes: u64) -> Self {
        Self {
            decoder,
            buffer: vec![0; 64 * 1024].into_boxed_slice(),
            limit: total_bytes.saturating_add(TAR_OVERHEAD),
            delivered: 0,
            last_nonzero_end: 0,
            error: None,
        }
    }

    fn read_chunk(&mut self) -> Result<usize, ArchiveError> {
        let remaining = self.limit - self.delivered;
        // Read one byte past the limit to distinguish exact EOF from excess.
        let size = remaining.saturating_add(1).min(self.buffer.len() as u64) as usize;
        let block = &mut self.buffer[..size];
        let n = match &mut self.decoder {
            Decoder::Gzip(decoder) => decoder.read(block).map_err(gzip_error)?,
            Decoder::Xz(decoder) => decoder.read(block)?,
        };
        if n as u64 > remaining {
            return Err(ArchiveError::BudgetExceeded(format!(
                "expanded TAR stream exceeds {} bytes",
                self.limit
            )));
        }
        // libarchive can read ahead beyond the TAR end marker. Remember
        // enough to check those bytes even if the next read reuses the buffer.
        if let Some(i) = self.buffer[..n].iter().rposition(|&byte| byte != 0) {
            self.last_nonzero_end = self.delivered + i as u64 + 1;
        }
        self.delivered += n as u64;
        Ok(n)
    }

    /// TAR EOF may precede the compression trailer. Verify the whole stream
    /// before a listing is printed or the staging directory is published.
    pub(super) fn finish(&mut self, consumed: i64) -> Result<(), ArchiveError> {
        let consumed = u64::try_from(consumed)
            .map_err(|_| ArchiveError::BackendFailure("invalid TAR stream position".into()))?;
        loop {
            if self.last_nonzero_end > consumed
                || self.delivered.saturating_sub(consumed) > MAX_END_PADDING
            {
                return Err(ArchiveError::CorruptArchive(
                    "invalid padding after TAR end".into(),
                ));
            }
            if self.read_chunk()? == 0 {
                break;
            }
        }
        if let Decoder::Gzip(decoder) = &mut self.decoder
            && !decoder.get_mut().fill_buf().map_err(gzip_error)?.is_empty()
        {
            return Err(ArchiveError::CorruptArchive(
                "unexpected data after gzip member".into(),
            ));
        }
        Ok(())
    }
}

type ReadBlock = dyn FnMut(&mut [u8]) -> Result<usize, ArchiveError>;

/// Decompress a single standalone gzip or XZ file into `sink`, enforcing a
/// hard uncompressed output cap and verifying every stream trailer before
/// returning. Files made by joining several compressed files decompress to
/// the joined contents, as `zcat` and `xzcat` do; the cap covers them all.
pub fn decode_single_file(
    path: &Path,
    mut sink: impl Write,
    limit: u64,
) -> Result<u64, ArchiveError> {
    let file = crate::core::input::open_file(path)
        .map_err(|err| ArchiveError::BackendFailure(err.to_string()))?;
    let mut input = BufReader::new(file);
    let prefix = input
        .fill_buf()
        .map_err(|err| ArchiveError::BackendFailure(err.to_string()))?;
    let mut read: Box<ReadBlock> = if prefix.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = MultiGzDecoder::new(input);
        Box::new(move |block| decoder.read(block).map_err(gzip_error))
    } else if prefix.starts_with(b"\xfd7zXZ\0") {
        let mut decoder = xz::Xz::new(input, true)?;
        Box::new(move |block| decoder.read(block))
    } else {
        return Err(ArchiveError::CorruptArchive(
            "not a valid gzip or XZ stream".into(),
        ));
    };

    let mut buffer = vec![0_u8; 64 * 1024];
    let mut written: u64 = 0;
    loop {
        let remaining = limit - written;
        // Read one byte past the limit to distinguish exact EOF from excess.
        let want = remaining.saturating_add(1).min(buffer.len() as u64) as usize;
        let n = read(&mut buffer[..want])?;
        if n == 0 {
            break;
        }
        if n as u64 > remaining {
            return Err(ArchiveError::BudgetExceeded(format!(
                "decompressed file exceeds {limit} bytes"
            )));
        }
        sink.write_all(&buffer[..n])
            .map_err(|err| ArchiveError::BackendFailure(err.to_string()))?;
        written += n as u64;
    }

    sink.flush()
        .map_err(|err| ArchiveError::BackendFailure(err.to_string()))?;
    Ok(written)
}

/// The reader retains the Rc through archive_read_free. The C side borrows
/// its stable allocation and calls back synchronously on the same thread.
pub(super) fn open(archive: *mut raw::Archive, input: &Rc<RefCell<Stream>>) -> i32 {
    let client = Rc::as_ptr(input).cast_mut().cast();
    // SAFETY: the owning Reader keeps input alive until the native handle
    // closes. No seek/skip callback can bypass decompression or accounting.
    unsafe { raw::archive_read_open(archive, client, None, read, None) }
}

unsafe extern "C" fn read(
    _: *mut raw::Archive,
    client: *mut c_void,
    out: *mut *const c_void,
) -> isize {
    // SAFETY: open passes this exact pointer. The buffer stays allocated
    // until the reader closes and is reused only on the next read.
    let input = unsafe { &*client.cast::<RefCell<Stream>>() };
    let Ok(mut input) = input.try_borrow_mut() else {
        return -1;
    };
    if input.error.is_some() {
        return -1;
    }
    match catch_unwind(AssertUnwindSafe(|| input.read_chunk())) {
        Ok(Ok(n)) => {
            // SAFETY: libarchive supplies a writable pointer for the block.
            unsafe { *out = input.buffer.as_ptr().cast() };
            n as isize
        }
        Ok(Err(err)) => {
            input.error = Some(err);
            -1
        }
        Err(_) => {
            input.error = Some(ArchiveError::BackendFailure(
                "TAR stream decoder failed".into(),
            ));
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, Write};

    fn stream(bytes: &[u8]) -> Stream {
        let mut encoder = flate2::write::GzEncoder::new(
            tempfile::tempfile().unwrap(),
            flate2::Compression::fast(),
        );
        encoder.write_all(bytes).unwrap();
        let mut file = encoder.finish().unwrap();
        file.rewind().unwrap();
        Stream::detect(BufReader::new(file), 0).unwrap().unwrap()
    }

    #[test]
    fn stream_budget_checks_exact_eof_and_charges_skipped_bytes() {
        let mut exact = stream(b"abc");
        assert_eq!(exact.limit, TAR_OVERHEAD);
        exact.limit = 3;
        assert_eq!(exact.read_chunk().unwrap(), 3);
        exact.finish(3).unwrap();

        let mut excess = stream(b"abc");
        excess.limit = 2;
        assert!(matches!(
            excess.read_chunk(),
            Err(ArchiveError::BudgetExceeded(_))
        ));
    }

    #[test]
    fn padding_is_bounded_even_after_tar_stops_reading() {
        let mut input = stream(&vec![0; MAX_END_PADDING as usize + 1]);
        assert!(matches!(
            input.finish(0),
            Err(ArchiveError::CorruptArchive(_))
        ));
    }
}
