//! Pin reads to a regular file and detect replacement without reading the new contents.
use encoding_rs::{Encoding, UTF_8};
use std::{
    fs::{File, Metadata, OpenOptions},
    io,
    path::Path,
    time::SystemTime,
};

pub struct Source {
    pub file: File,
    /// Used when the file has no BOM. UTF-8 until the caller knows better.
    pub encoding: &'static Encoding,
    pub(super) stamp: Stamp,
}

#[derive(PartialEq)]
pub(super) struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(any(unix, windows))]
    identity: (u64, u64),
}

impl Source {
    pub fn open(path: &Path) -> io::Result<Self> {
        if !path.symlink_metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular file",
            ));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        // The final component can change after the metadata check.
        #[cfg(unix)]
        {
            use rustix::fs::OFlags;
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a regular file",
            ));
        }
        #[cfg(windows)]
        let stamp = Stamp::new(&metadata, identity(&file)?);
        #[cfg(not(windows))]
        let stamp = Stamp::new(&metadata);
        Ok(Self {
            file,
            encoding: UTF_8,
            stamp,
        })
    }

    pub fn byte_len(&self) -> u64 {
        self.stamp.len
    }
}

impl Stamp {
    fn new(metadata: &Metadata, #[cfg(windows)] identity: (u64, u64)) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
            #[cfg(windows)]
            identity,
        }
    }

    #[cfg(not(windows))]
    pub(super) fn matches(&self, path: &Path) -> bool {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && Self::new(&m) == *self)
    }

    #[cfg(windows)]
    pub(super) fn matches(&self, path: &Path) -> bool {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        // Query identity through a metadata-only handle. Never reopen the path for reading.
        OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .and_then(|file| Ok(Self::new(&file.metadata()?, identity(&file)?)))
            .is_ok_and(|current| current == *self)
    }
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns a live handle throughout the call and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}
