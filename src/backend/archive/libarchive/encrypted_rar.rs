//! Encrypted RAR archives, decoded by the vendored unrarun library.
//!
//! unrarun only decodes. Reading the file, judging names, writing members and
//! counting what they take all happen here, by the rules for other archives.

mod raw;

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use super::directory_walk::io_failure;
use super::output::OutputTree;
use super::source::Source;
use crate::backend::archive::budget::{
    ArchiveSummary, ExtractionBudget, ExtractionLimits, ListingBudget,
};
use crate::backend::archive::types::{ArchiveEntry, ArchiveError, ExtractRequest, ExtractResult};
use crate::core::password::Password;

/// Followed by 1 for RAR 5 and later, and by 0 for older versions.
const SIGNATURE: &[u8] = b"Rar!\x1a\x07";
/// The largest dictionary WinRAR offered before version 7, which allows more.
const DICTIONARY_BYTES: u64 = 1024 * 1024 * 1024;
/// How much is decoded to try a password.
const TRIAL_BYTES: u64 = 1024 * 1024;

/// `unrarun::ErrorCode::PasswordRequired`.
const PASSWORD_REQUIRED: u32 = 9;

const UNSUPPORTED: &str = "this encrypted RAR archive uses an unsupported feature";
const SPLIT: &str = "the archive is split into volumes, which Toss does not join";

pub(super) struct EncryptedRar {
    // Declared before `input`, whose address it holds.
    archive: Handle,
    input: Box<Input>,
    members: Vec<Member>,
    proof: Proof,
}

struct Member {
    entry: ArchiveEntry,
    encrypted: bool,
    /// The contents continue the compressed stream of the member before.
    solid: bool,
    checked: bool,
}

struct Handle(NonNull<raw::Rar>);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the pointer came from `toss_rar_open` and is closed once.
        unsafe { raw::toss_rar_close(self.0.as_ptr()) }
    }
}

/// The archive file, read by callbacks.
struct Input {
    path: PathBuf,
    source: RefCell<Source>,
    failure: RefCell<Option<io::Error>>,
}

impl Input {
    fn failure(&self) -> Option<ArchiveError> {
        let failure = self.failure.take()?;
        Some(io_failure(&self.path, &failure))
    }
}

/// What is known about the password.
struct Proof {
    given: bool,
    /// RAR 5 stores a check value for the password. In older versions a wrong
    /// password and damaged data look the same until a checksum was right.
    exact: bool,
    confirmed: Cell<bool>,
}

impl Proof {
    fn failure(&self, code: u32, text: String) -> ArchiveError {
        // `unrarun::ErrorCode`, then the additions of `shim.cpp`.
        match code {
            PASSWORD_REQUIRED if !self.given => ArchiveError::PasswordRequired,
            // An empty password counts as none.
            PASSWORD_REQUIRED => ArchiveError::WrongPassword,
            10 if self.exact || !self.confirmed.get() => ArchiveError::WrongPassword,
            10 => ArchiveError::CorruptArchive(
                "a member is damaged or has a different password".to_owned(),
            ),
            4 | 5 => ArchiveError::Encrypted(UNSUPPORTED),
            2 | 3 | 6 | 7 | 8 => ArchiveError::CorruptArchive(text),
            11 => ArchiveError::CorruptArchive(SPLIT.to_owned()),
            12 => ArchiveError::BudgetExceeded(text),
            101 => ArchiveError::BudgetExceeded("not enough memory for the RAR decoder".to_owned()),
            _ => ArchiveError::BackendFailure(text),
        }
    }
}

impl EncryptedRar {
    /// `None` if the file is anything but a RAR archive that needs a password,
    /// or if unrarun cannot read it. libarchive may still be able to.
    pub fn open(path: &Path, password: Option<&Password>) -> Result<Option<Self>, ArchiveError> {
        match Self::open_or_explain(path, password) {
            Err(ArchiveError::CorruptArchive(_) | ArchiveError::Encrypted(_)) => Ok(None),
            outcome => outcome,
        }
    }

    /// The same, but report why an archive cannot be read.
    pub fn open_or_explain(
        path: &Path,
        password: Option<&Password>,
    ) -> Result<Option<Self>, ArchiveError> {
        let failure = |err| io_failure(path, &err);
        let file = crate::core::input::open_file(path).map_err(failure)?;
        let size = file.metadata().map_err(failure)?.len();
        let mut source = Source::new(file);
        let mut start = Vec::new();
        source
            .by_ref()
            .take(SIGNATURE.len() as u64 + 1)
            .read_to_end(&mut start)
            .map_err(failure)?;
        let Some(&version) = start.strip_prefix(SIGNATURE).and_then(<[u8]>::first) else {
            return Ok(None);
        };

        let input = Box::new(Input {
            path: path.to_path_buf(),
            source: RefCell::new(source),
            failure: RefCell::new(None),
        });
        let mut proof = Proof {
            given: password.is_some(),
            exact: true,
            confirmed: Cell::new(false),
        };
        let archive = match Handle::open(&input, size, password) {
            Ok(archive) => archive,
            Err((code, text)) => {
                if let Some(failure) = input.failure() {
                    return Err(failure);
                }
                // Older headers decrypted with a wrong password can look like
                // any damage. RAR 5 has checked the password before.
                if password.is_some()
                    && version != 1
                    && matches!(
                        Handle::open(&input, size, None),
                        Err((PASSWORD_REQUIRED, _))
                    )
                {
                    return Err(ArchiveError::WrongPassword);
                }
                return Err(proof.failure(code, text));
            }
        };
        let handle = archive.0.as_ptr();
        // SAFETY: the archive stays open for all of these calls.
        let (needs_password, headers, exact) = unsafe {
            (
                raw::toss_rar_needs_password(handle) != 0,
                raw::toss_rar_has_encrypted_headers(handle) != 0,
                raw::toss_rar_is_version_5(handle) != 0,
            )
        };
        if !needs_password {
            return Ok(None);
        }
        proof.exact = exact;
        // Encrypted headers were read, so the password was right.
        proof.confirmed.set(headers);
        Ok(Some(Self {
            members: archive.members()?,
            archive,
            input,
            proof,
        }))
    }

    pub fn list(&self) -> Result<Vec<ArchiveEntry>, ArchiveError> {
        Ok(self.members.iter().map(|m| m.entry.clone()).collect())
    }

    pub fn preflight(self, limits: ExtractionLimits) -> Result<ArchiveSummary, ArchiveError> {
        let mut summary = ArchiveSummary::default();
        for Member { entry, .. } in &self.members {
            summary.add(entry.is_file, entry.size, limits)?;
        }
        // Notice most wrong passwords before anything is written or the user
        // is asked about disk space.
        self.decode(&mut Trial {
            archive: &self,
            left: TRIAL_BYTES,
        })?;
        Ok(summary)
    }

    pub fn verify(self, limits: ExtractionLimits) -> Result<u64, ArchiveError> {
        let mut check = Check {
            members: &self.members,
            limits,
            declared: ArchiveSummary::default(),
            budget: ExtractionBudget::new(limits),
        };
        self.decode(&mut check)?;
        Ok(check.declared.entries)
    }

    pub fn extract(self, request: &ExtractRequest) -> Result<ExtractResult, ArchiveError> {
        let mut unpack = Unpack {
            check: Check {
                members: &self.members,
                limits: request.limits,
                declared: ArchiveSummary::default(),
                budget: ExtractionBudget::new(request.limits),
            },
            output: OutputTree::open(&request.output_root)?,
            file: None,
            result: ExtractResult {
                entries: 0,
                bytes_written: 0,
                skipped: 0,
            },
        };
        self.decode(&mut unpack)?;
        Ok(unpack.result)
    }

    fn decode(&self, visitor: &mut dyn Visitor) -> Result<(), ArchiveError> {
        let mut decoding = Decoding {
            archive: self,
            visitor,
            stop: None,
        };
        let callbacks = raw::Visitor {
            context: ptr::from_mut(&mut decoding).cast(),
            begin: begin_member,
            write: write_member,
            end: end_member,
        };
        let mut text = [0; 256];
        // SAFETY: the archive is open, and everything it calls back into
        // outlives this call.
        let code = unsafe {
            raw::toss_rar_decode(
                self.archive.0.as_ptr(),
                &callbacks,
                text.as_mut_ptr(),
                text.len(),
            )
        };
        match decoding.stop {
            Some(Stop::Done) => Ok(()),
            Some(Stop::Failed(failure)) => Err(failure),
            None if code == 0 => Ok(()),
            None => Err(self
                .input
                .failure()
                .unwrap_or_else(|| self.proof.failure(code, message(&text)))),
        }
    }
}

impl Handle {
    fn open(input: &Input, size: u64, password: Option<&Password>) -> Result<Self, (u32, String)> {
        let source = raw::Source {
            context: ptr::from_ref(input).cast_mut().cast(),
            read: read_input,
            size,
        };
        let limits = ExtractionLimits::default();
        let limits = raw::Limits {
            dictionary_bytes: DICTIONARY_BYTES,
            file_bytes: limits.file_bytes,
            total_bytes: limits.total_bytes,
            entries: limits.entries as usize,
        };
        let password = password.map(Password::as_str);
        let mut archive = ptr::null_mut();
        let mut text = [0; 256];
        // SAFETY: all pointers are valid during the call. The archive keeps
        // only `context`, a boxed value that its owner drops after it.
        let code = unsafe {
            raw::toss_rar_open(
                &source,
                password.map_or(ptr::null(), |password| password.as_ptr().cast()),
                password.map_or(0, str::len),
                &limits,
                &mut archive,
                text.as_mut_ptr(),
                text.len(),
            )
        };
        match NonNull::new(archive) {
            Some(archive) if code == 0 => Ok(Self(archive)),
            _ => Err((code, message(&text))),
        }
    }

    fn members(&self) -> Result<Vec<Member>, ArchiveError> {
        let archive = self.0.as_ptr();
        // SAFETY: the archive is open.
        let count = unsafe { raw::toss_rar_count(archive) };
        let mut listing = ListingBudget::default();
        let mut members = Vec::with_capacity(count.min(4096));
        for index in 0..count {
            let mut entry = std::mem::MaybeUninit::uninit();
            // SAFETY: the index is in range and the call fills every field.
            // The name is valid while the archive is open.
            let (entry, name) = unsafe {
                raw::toss_rar_entry_at(archive, index, entry.as_mut_ptr());
                let entry: raw::Entry = entry.assume_init();
                let name = std::slice::from_raw_parts(entry.name.cast::<u8>(), entry.name_length);
                (entry, name)
            };
            listing.member(name.len())?;
            let is_dir = entry.is_directory != 0;
            let size = (entry.has_size != 0).then_some(entry.size);
            members.push(Member {
                entry: ArchiveEntry {
                    path: String::from_utf8_lossy(name).into_owned().into(),
                    is_dir,
                    is_file: !is_dir && entry.is_link == 0,
                    size,
                },
                encrypted: entry.is_encrypted != 0,
                solid: entry.is_solid != 0,
                checked: entry.has_checksum != 0 && size != Some(0),
            });
        }
        Ok(members)
    }
}

/// The text left by a failed call.
fn message(text: &[c_char]) -> String {
    let bytes: Vec<u8> = text
        .iter()
        .map(|&byte| byte as u8)
        .take_while(|&byte| byte != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Why decoding ended early.
enum Stop {
    /// Nothing more is needed.
    Done,
    Failed(ArchiveError),
}

impl From<ArchiveError> for Stop {
    fn from(failure: ArchiveError) -> Self {
        Self::Failed(failure)
    }
}

/// What to do with the members, in the order of the archive.
trait Visitor {
    /// Return whether the contents are wanted. Only files have any.
    fn begin(&mut self, index: usize) -> Result<bool, Stop>;
    fn write(&mut self, data: &[u8]) -> Result<(), Stop>;
    /// The member is complete and its checksum was right.
    fn end(&mut self) -> Result<(), Stop> {
        Ok(())
    }
}

/// Decode just enough to notice a wrong password.
struct Trial<'a> {
    archive: &'a EncryptedRar,
    left: u64,
}

impl Visitor for Trial<'_> {
    fn begin(&mut self, index: usize) -> Result<bool, Stop> {
        if self.archive.proof.confirmed.get() {
            return Err(Stop::Done);
        }
        let member = &self.archive.members[index];
        // A member that others build on is decoded in any case. Taking its
        // contents counts them.
        let needed = self
            .archive
            .members
            .get(index + 1)
            .is_some_and(|next| next.solid);
        Ok(member.entry.is_file && (member.encrypted || needed))
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Stop> {
        self.left = self.left.saturating_sub(data.len() as u64);
        if self.left == 0 {
            return Err(Stop::Done);
        }
        Ok(())
    }
}

/// Decode everything within the limits.
struct Check<'a> {
    members: &'a [Member],
    limits: ExtractionLimits,
    declared: ArchiveSummary,
    budget: ExtractionBudget,
}

impl Visitor for Check<'_> {
    fn begin(&mut self, index: usize) -> Result<bool, Stop> {
        let entry = &self.members[index].entry;
        self.budget.member()?;
        self.declared.add(entry.is_file, entry.size, self.limits)?;
        Ok(entry.is_file)
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Stop> {
        Ok(self.budget.output(data.len() as u64)?)
    }
}

/// Write everything within the limits.
struct Unpack<'a> {
    check: Check<'a>,
    output: OutputTree<'a>,
    file: Option<(File, PathBuf)>,
    result: ExtractResult,
}

impl Visitor for Unpack<'_> {
    fn begin(&mut self, index: usize) -> Result<bool, Stop> {
        let wanted = self.check.begin(index)?;
        let entry = &self.check.members[index].entry;
        if entry.is_file {
            self.file = Some(self.output.create_file(&entry.path)?);
        } else if entry.is_dir {
            self.output.create_dir(&entry.path)?;
            self.result.entries += 1;
        } else {
            self.output.resolve(&entry.path)?;
            self.result.skipped += 1;
        }
        Ok(wanted)
    }

    fn write(&mut self, data: &[u8]) -> Result<(), Stop> {
        self.check.write(data)?;
        if let Some((file, destination)) = &mut self.file {
            file.write_all(data)
                .map_err(|err| io_failure(destination, &err))?;
            self.result.bytes_written += data.len() as u64;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), Stop> {
        if self.file.take().is_some() {
            self.result.entries += 1;
        }
        Ok(())
    }
}

/// The context of the callbacks while decoding.
struct Decoding<'a> {
    archive: &'a EncryptedRar,
    visitor: &'a mut dyn Visitor,
    stop: Option<Stop>,
}

impl Decoding<'_> {
    /// Remember why to stop, which C++ only passes on as a number.
    fn step<T>(&mut self, outcome: Result<T, Stop>) -> Option<T> {
        outcome.map_err(|stop| self.stop = Some(stop)).ok()
    }
}

// A panic in one of these ends the process instead of unwinding into C++.

extern "C" fn read_input(
    context: *mut c_void,
    offset: u64,
    buffer: *mut c_void,
    capacity: usize,
) -> isize {
    if capacity == 0 {
        return 0;
    }
    // SAFETY: the context is the input that belongs to the open archive, and
    // the buffer is writable for its whole capacity. It may hold no values
    // yet, so it is cleared before it becomes a slice.
    let (input, buffer) = unsafe {
        ptr::write_bytes(buffer.cast::<u8>(), 0, capacity);
        (
            &*context.cast::<Input>(),
            std::slice::from_raw_parts_mut(buffer.cast::<u8>(), capacity),
        )
    };
    let mut source = input.source.borrow_mut();
    let outcome = source.seek(SeekFrom::Start(offset)).and_then(|_| {
        loop {
            match source.read(buffer) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                outcome => return outcome,
            }
        }
    });
    match outcome {
        Ok(count) => count as isize,
        Err(err) => {
            input.failure.replace(Some(err));
            -1
        }
    }
}

extern "C" fn begin_member(context: *mut c_void, index: usize) -> c_int {
    // SAFETY: `decode` passes a live `Decoding` that nothing else uses.
    let decoding = unsafe { &mut *context.cast::<Decoding>() };
    let outcome = decoding.visitor.begin(index);
    decoding.step(outcome).map_or(-1, c_int::from)
}

extern "C" fn write_member(context: *mut c_void, data: *const c_void, size: usize) -> c_int {
    if size == 0 {
        return 0;
    }
    // SAFETY: as in `begin_member`, and the data is readable for its size.
    let (decoding, data) = unsafe {
        (
            &mut *context.cast::<Decoding>(),
            std::slice::from_raw_parts(data.cast::<u8>(), size),
        )
    };
    let outcome = decoding.visitor.write(data);
    decoding.step(outcome).map_or(-1, |()| 0)
}

extern "C" fn end_member(context: *mut c_void, index: usize) -> c_int {
    // SAFETY: as in `begin_member`.
    let decoding = unsafe { &mut *context.cast::<Decoding>() };
    let member = &decoding.archive.members[index];
    if member.entry.is_file && member.encrypted && member.checked {
        decoding.archive.proof.confirmed.set(true);
    }
    let outcome = decoding.visitor.end();
    decoding.step(outcome).map_or(-1, |()| 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/archive/encrypted")
            .join(name);
        std::fs::read(path).unwrap()
    }

    fn password() -> Password {
        Password::from_utf8("pässwörd 密码".into()).unwrap()
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut sum = flate2::Crc::new();
        sum.update(bytes);
        sum.sum()
    }

    /// The headers of a small RAR 5 archive, each without its checksum. The
    /// four bytes before it hold that.
    fn headers(archive: &[u8]) -> Vec<std::ops::Range<usize>> {
        let mut found = Vec::new();
        let mut at = 8;
        while at + 5 < archive.len() {
            let end = at + 5 + usize::from(archive[at + 4]);
            let sum = u32::from_le_bytes(archive[at..at + 4].try_into().unwrap());
            if end <= archive.len() && crc32(&archive[at + 4..end]) == sum {
                found.push(at + 4..end);
                at = end;
            } else {
                at += 1;
            }
        }
        found
    }

    /// Correct the checksum of a changed header.
    fn sign(archive: &mut [u8], header: &std::ops::Range<usize>) {
        let sum = crc32(&archive[header.clone()]);
        archive[header.start - 4..header.start].copy_from_slice(&sum.to_le_bytes());
    }

    #[test]
    fn names_that_leave_the_output_directory_are_refused() {
        for name in ["../in.txt", "a/../../b", "/lain.txt"] {
            let mut bytes = sample("mixed.rar");
            let at = bytes.windows(9).position(|w| w == b"plain.txt").unwrap();
            let header = headers(&bytes)
                .into_iter()
                .find(|header| header.contains(&at))
                .unwrap();
            bytes[at..at + 9].copy_from_slice(name.as_bytes());
            sign(&mut bytes, &header);
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("a.rar");
            std::fs::write(&path, bytes).unwrap();
            let root = scratch.path().join("out");
            std::fs::create_dir(&root).unwrap();
            let request = ExtractRequest {
                input: crate::backend::archive::ArchiveInput::single(&path),
                output_root: root.clone(),
                limits: ExtractionLimits::default(),
                password: Some(password()),
            };
            let archive = EncryptedRar::open(&path, Some(&password())).unwrap();
            let error = archive.unwrap().extract(&request).unwrap_err();
            assert!(
                matches!(error, ArchiveError::UnsafePath(_)),
                "{name}: {error}"
            );
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 2);
        }
    }

    #[test]
    fn changed_headers_never_crash() {
        let good = sample("mixed.rar");
        let headers = headers(&good);
        assert!(headers.len() >= 5);
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("a.rar");
        for header in &headers {
            for at in header.clone() {
                for change in [0x01, 0x80] {
                    let mut bytes = good.clone();
                    bytes[at] ^= change;
                    sign(&mut bytes, header);
                    std::fs::write(&path, bytes).unwrap();
                    if let Ok(Some(archive)) = EncryptedRar::open(&path, Some(&password())) {
                        let _ = archive.verify(ExtractionLimits::default());
                    }
                }
            }
        }
    }

    #[test]
    fn wrong_passwords_for_old_hidden_names_never_pass_for_damage() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("a.rar");
        std::fs::write(&path, sample("rar4-names.rar")).unwrap();
        for n in 0..300 {
            let wrong = Password::from_utf8(format!("no{n}").into_bytes()).unwrap();
            let outcome = EncryptedRar::open(&path, Some(&wrong));
            assert!(matches!(outcome, Err(ArchiveError::WrongPassword)), "{n}");
        }
    }

    #[test]
    fn a_failure_to_read_the_archive_is_reported_as_such() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("a.rar");
        std::fs::write(&path, sample("mixed.rar")).unwrap();
        let archive = EncryptedRar::open(&path, Some(&password()))
            .unwrap()
            .unwrap();
        // A handle that cannot be read, as if the medium had failed.
        let unreadable = File::create(scratch.path().join("b")).unwrap();
        archive.input.source.replace(Source::new(unreadable));
        let error = archive.verify(ExtractionLimits::default()).unwrap_err();
        assert!(
            matches!(
                error,
                ArchiveError::PermissionDenied(_) | ArchiveError::BackendFailure(_)
            ),
            "{error}"
        );
    }
}
