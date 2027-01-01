use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, MutexGuard};

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NAMES_INFORMATION, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
    FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, FileNamesInformation,
    NtCreateFile, NtQueryDirectoryFile,
};
use windows_sys::Win32::Foundation::{
    INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, STATUS_NO_MORE_FILES,
    STATUS_NO_SUCH_FILE, STATUS_NOT_A_DIRECTORY, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use super::{MemberKind, MemberMetadata, invalid_member, validate_name};

const DIRECTORY_ACCESS: u32 = FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES;
const SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const DIRECTORY_FLAGS: u32 = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;

#[derive(Clone)]
pub struct ArchiveDir(Arc<DirectoryHandle>);

struct DirectoryHandle {
    file: File,
    enumeration: Mutex<()>,
}

impl ArchiveDir {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .access_mode(DIRECTORY_ACCESS | SYNCHRONIZE)
            .share_mode(SHARING)
            .custom_flags(DIRECTORY_FLAGS)
            .open(path)?;
        Self::from_directory(file)
    }

    fn from_directory(file: File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if !metadata.is_dir() || is_reparse(&metadata) {
            return Err(invalid_member());
        }
        Ok(Self(Arc::new(DirectoryHandle {
            file,
            enumeration: Mutex::new(()),
        })))
    }

    pub fn names(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>> + '_> {
        let cursor = self
            .0
            .enumeration
            .lock()
            .map_err(|_| io::Error::other("directory enumeration was interrupted"))?;
        Ok(DirectoryNames {
            file: &self.0.file,
            _cursor: cursor,
            buffer: Box::new(DirectoryBuffer([0; 16 * 1024])),
            position: 0,
            filled: 0,
            restart: true,
            finished: false,
        })
    }

    pub fn child(&self, name: &OsStr, create: bool) -> io::Result<Self> {
        let disposition = if create { FILE_OPEN_IF } else { FILE_OPEN };
        Self::from_directory(self.open_member(
            name,
            DIRECTORY_ACCESS,
            disposition,
            FILE_DIRECTORY_FILE,
        )?)
    }

    pub fn member_metadata(&self, name: &OsStr) -> io::Result<MemberMetadata> {
        let metadata = self
            .open_member(name, FILE_READ_ATTRIBUTES, FILE_OPEN, 0)?
            .metadata()?;
        let kind = if is_reparse(&metadata) {
            MemberKind::Other
        } else if metadata.is_dir() {
            MemberKind::Directory
        } else if metadata.is_file() {
            MemberKind::File
        } else {
            MemberKind::Other
        };
        Ok(MemberMetadata {
            kind,
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    pub(super) fn open_read_handle(&self, name: &OsStr) -> io::Result<File> {
        self.open_member(name, FILE_GENERIC_READ, FILE_OPEN, FILE_NON_DIRECTORY_FILE)
    }

    pub fn create_file(&self, name: &OsStr) -> io::Result<File> {
        self.open_member(
            name,
            FILE_GENERIC_WRITE,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
        )
    }

    fn open_member(
        &self,
        name: &OsStr,
        access: u32,
        disposition: u32,
        options: u32,
    ) -> io::Result<File> {
        validate_name(name)?;
        let mut wide: Vec<u16> = name.encode_wide().collect();
        let length = u16::try_from(wide.len() * size_of::<u16>()).map_err(|_| invalid_member())?;
        if wide.contains(&0) {
            return Err(invalid_member());
        }
        let name = UNICODE_STRING {
            Length: length,
            MaximumLength: length,
            Buffer: wide.as_mut_ptr(),
        };
        let attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: self.0.file.as_raw_handle(),
            ObjectName: &name,
            Attributes: OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: null(),
            SecurityQualityOfService: null(),
        };
        let mut handle = null_mut();
        let mut status_block = IO_STATUS_BLOCK::default();
        // SAFETY: The single UTF-16 component and both parameter blocks
        // outlive the synchronous call. The root is an open directory.
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                access | SYNCHRONIZE,
                &attributes,
                &mut status_block,
                null(),
                FILE_ATTRIBUTE_NORMAL,
                SHARING,
                disposition,
                options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
                null(),
                0,
            )
        };
        if status < 0 {
            return Err(status_error(status));
        }
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::other("Windows did not return a member handle"));
        }
        // SAFETY: NtCreateFile returned a new owned handle.
        Ok(unsafe { File::from_raw_handle(handle) })
    }
}

#[repr(align(8))]
struct DirectoryBuffer([u8; 16 * 1024]);

struct DirectoryNames<'a> {
    file: &'a File,
    _cursor: MutexGuard<'a, ()>,
    // On the heap: the packing walk recurses, and a buffer per level on the
    // stack overflowed the 1 MiB main thread below a few dozen folders.
    buffer: Box<DirectoryBuffer>,
    position: usize,
    filled: usize,
    restart: bool,
    finished: bool,
}

impl DirectoryNames<'_> {
    fn refill(&mut self) -> io::Result<bool> {
        let mut status_block = IO_STATUS_BLOCK::default();
        // SAFETY: The directory was opened synchronously and the aligned
        // output buffer and status block are live for the duration of the call.
        let status = unsafe {
            NtQueryDirectoryFile(
                self.file.as_raw_handle(),
                null_mut(),
                None,
                null(),
                &mut status_block,
                self.buffer.0.as_mut_ptr().cast(),
                self.buffer.0.len() as u32,
                FileNamesInformation,
                0,
                null(),
                self.restart.into(),
            )
        };
        self.restart = false;
        if matches!(status, STATUS_NO_MORE_FILES | STATUS_NO_SUCH_FILE) {
            return Ok(false);
        }
        if status < 0 {
            return Err(status_error(status));
        }
        if status_block.Information == 0 || status_block.Information > self.buffer.0.len() {
            return Err(invalid_directory_data());
        }
        self.position = 0;
        self.filled = status_block.Information;
        Ok(true)
    }

    fn take_name(&mut self) -> Option<OsString> {
        let entry = &self.buffer.0[self.position..self.filled];
        let next = integer(entry, offset_of!(FILE_NAMES_INFORMATION, NextEntryOffset))?;
        let length = integer(entry, offset_of!(FILE_NAMES_INFORMATION, FileNameLength))?;
        let start = offset_of!(FILE_NAMES_INFORMATION, FileName);
        let end = start.checked_add(length)?;
        if length == 0
            || !length.is_multiple_of(2)
            || (next != 0 && (next < end || next >= entry.len()))
        {
            return None;
        }
        let name: Vec<_> = entry
            .get(start..end)?
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        self.position = if next == 0 {
            self.filled
        } else {
            self.position + next
        };
        Some(OsString::from_wide(&name))
    }
}

impl Iterator for DirectoryNames<'_> {
    type Item = io::Result<OsString>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.finished {
            if self.position == self.filled {
                match self.refill() {
                    Ok(true) => (),
                    Ok(false) => {
                        self.finished = true;
                        return None;
                    }
                    Err(err) => {
                        self.finished = true;
                        return Some(Err(err));
                    }
                }
            }
            match self.take_name() {
                Some(name) if name == "." || name == ".." => (),
                Some(name) => return Some(Ok(name)),
                None => {
                    self.finished = true;
                    return Some(Err(invalid_directory_data()));
                }
            }
        }
        None
    }
}

fn integer(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize)
}

fn invalid_directory_data() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid directory data from Windows",
    )
}

pub(super) fn is_reparse(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn status_error(status: i32) -> io::Error {
    if status == STATUS_NOT_A_DIRECTORY {
        return invalid_member();
    }
    // SAFETY: The conversion takes an NTSTATUS value and accesses no caller memory.
    io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
}
