//! XZ decoding with the liblzma already linked for 7z.
//! The native libarchive XZ filter does not set a usable memory limit.

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::io::{BufRead, BufReader};

use super::ArchiveError;

// Includes the LZMA2 dictionary and decoder overhead. The standard -9
// preset uses a 64 MiB dictionary. Output bytes have a separate budget.
const MEMORY_LIMIT: u64 = 96 * 1024 * 1024;
const TELL_NO_CHECK: u32 = 0x01;
const TELL_UNSUPPORTED_CHECK: u32 = 0x02;
const CONCATENATED: u32 = 0x08;
const RUN: c_int = 0;
const FINISH: c_int = 3;
const OK: c_int = 0;
const STREAM_END: c_int = 1;
const NO_CHECK: c_int = 2;
const UNSUPPORTED_CHECK: c_int = 3;
const MEM_ERROR: c_int = 5;
const MEMLIMIT_ERROR: c_int = 6;
const OPTIONS_ERROR: c_int = 8;
const PROG_ERROR: c_int = 11;

/// Mirrors lzma_stream in third_party/xz/src/liblzma/api/lzma/base.h.
/// Default is LZMA_STREAM_INIT, including all reserved fields.
#[repr(C)]
#[derive(Default)]
struct Stream {
    next_in: *const u8,
    avail_in: usize,
    total_in: u64,
    next_out: *mut u8,
    avail_out: usize,
    total_out: u64,
    allocator: *const c_void,
    internal: *mut c_void,
    reserved_ptrs: [*mut c_void; 4],
    seek_pos: u64,
    reserved_int2: u64,
    reserved_sizes: [usize; 2],
    reserved_enums: [c_int; 2],
}

unsafe extern "C" {
    fn lzma_stream_decoder(stream: *mut Stream, memlimit: u64, flags: u32) -> c_int;
    fn lzma_code(stream: *mut Stream, action: c_int) -> c_int;
    fn lzma_end(stream: *mut Stream);
}

pub(super) struct Xz {
    input: BufReader<File>,
    stream: Stream,
    finished: bool,
}

impl Xz {
    /// With `concatenated`, liblzma goes on to any further streams and checks
    /// the padding between them. Otherwise a second stream is refused.
    pub(super) fn new(input: BufReader<File>, concatenated: bool) -> Result<Self, ArchiveError> {
        let mut stream = Stream::default();
        let mut flags = TELL_NO_CHECK | TELL_UNSUPPORTED_CHECK;
        if concatenated {
            flags |= CONCATENATED;
        }
        // SAFETY: initialized as LZMA_STREAM_INIT. The single-threaded
        // decoder checks each block's memory usage before allocating it.
        let code = unsafe { lzma_stream_decoder(&mut stream, MEMORY_LIMIT, flags) };
        if code != OK {
            return Err(ArchiveError::BackendFailure(format!(
                "XZ decoder initialization failed ({code})"
            )));
        }
        Ok(Self {
            input,
            stream,
            finished: false,
        })
    }

    pub(super) fn read(&mut self, output: &mut [u8]) -> Result<usize, ArchiveError> {
        if self.finished {
            return Ok(0);
        }
        loop {
            let input = self.input.fill_buf().map_err(io_error)?;
            let action = if input.is_empty() { FINISH } else { RUN };
            let stream = &mut self.stream;
            stream.next_in = input.as_ptr();
            stream.avail_in = input.len();
            stream.next_out = output.as_mut_ptr();
            stream.avail_out = output.len();
            // SAFETY: both slices remain live and disjoint for the call.
            // liblzma advances the pointers and decrements the counts.
            let code = unsafe { lzma_code(stream, action) };
            let consumed = input.len() - stream.avail_in;
            let written = output.len() - stream.avail_out;
            self.input.consume(consumed);
            match code {
                STREAM_END => {
                    self.finished = true;
                    self.check_padding()?;
                    return Ok(written);
                }
                OK if written != 0 => return Ok(written),
                OK if consumed != 0 => continue,
                MEMLIMIT_ERROR => {
                    return Err(ArchiveError::BudgetExceeded(
                        "XZ decoder memory exceeds 96 MiB".into(),
                    ));
                }
                NO_CHECK | UNSUPPORTED_CHECK | OPTIONS_ERROR => {
                    return Err(ArchiveError::UnsupportedFormat);
                }
                MEM_ERROR | PROG_ERROR => {
                    return Err(ArchiveError::BackendFailure(format!(
                        "XZ decoder failed ({code})"
                    )));
                }
                _ => {
                    return Err(ArchiveError::CorruptArchive(format!(
                        "invalid or truncated XZ stream ({code})"
                    )));
                }
            }
        }
    }

    // XZ stream padding consists of groups of four zero bytes. No second
    // stream may follow the TAR that was just verified.
    fn check_padding(&mut self) -> Result<(), ArchiveError> {
        let mut len = 0;
        loop {
            let bytes = self.input.fill_buf().map_err(io_error)?;
            if bytes.is_empty() && len % 4 == 0 {
                return Ok(());
            }
            let n = bytes.len();
            len += n;
            if n == 0 || len > 1024 * 1024 || bytes.iter().any(|&byte| byte != 0) {
                return Err(ArchiveError::CorruptArchive(
                    "invalid XZ stream padding".into(),
                ));
            }
            self.input.consume(n);
        }
    }
}

fn io_error(err: std::io::Error) -> ArchiveError {
    ArchiveError::BackendFailure(format!("XZ input: {err}"))
}

impl Drop for Xz {
    fn drop(&mut self) {
        // SAFETY: the stream was initialized successfully and has one owner.
        unsafe { lzma_end(&mut self.stream) };
    }
}
