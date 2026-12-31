use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fd::OwnedFd;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, mkdirat, open, openat, statat};
use rustix::io::Errno;

use super::{MemberKind, MemberMetadata, invalid_member, validate_name};

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Clone)]
pub struct ArchiveDir(Arc<OwnedFd>);

impl ArchiveDir {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self(Arc::new(directory_fd(open(
            path,
            DIRECTORY,
            Mode::empty(),
        ))?)))
    }

    pub fn names(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>> + '_> {
        Ok(Dir::read_from(&*self.0)?.filter_map(|entry| match entry {
            Ok(entry) => {
                let name = entry.file_name().to_bytes();
                (!matches!(name, b"." | b"..")).then(|| Ok(OsStr::from_bytes(name).to_owned()))
            }
            Err(err) => Some(Err(err.into())),
        }))
    }

    pub fn entries(
        &self,
    ) -> io::Result<impl Iterator<Item = io::Result<(OsString, MemberMetadata)>> + '_> {
        let names = self.names()?;
        Ok(names.map(|item| {
            let name = item?;
            let metadata = self.member_metadata(&name)?;
            Ok((name, metadata))
        }))
    }

    pub fn child(&self, name: &OsStr, create: bool) -> io::Result<Self> {
        validate_name(name)?;
        let at = || openat(&*self.0, name, DIRECTORY, Mode::empty());
        let fd = match at() {
            Err(Errno::NOENT) if create => {
                match mkdirat(&*self.0, name, Mode::from_bits_truncate(0o777)) {
                    Ok(()) | Err(Errno::EXIST) => (),
                    Err(err) => return Err(err.into()),
                }
                directory_fd(at())?
            }
            result => directory_fd(result)?,
        };
        Ok(Self(Arc::new(fd)))
    }

    pub fn member_metadata(&self, name: &OsStr) -> io::Result<MemberMetadata> {
        validate_name(name)?;
        let stat = statat(&*self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let kind = match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => MemberKind::File,
            FileType::Directory => MemberKind::Directory,
            _ => MemberKind::Other,
        };
        Ok(MemberMetadata {
            kind,
            len: u64::try_from(stat.st_size).unwrap_or(0),
            modified: modification_time(i128::from(stat.st_mtime), i128::from(stat.st_mtime_nsec)),
        })
    }

    pub(super) fn open_read_handle(&self, name: &OsStr) -> io::Result<File> {
        validate_name(name)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        Ok(File::from(openat(&*self.0, name, flags, Mode::empty())?))
    }

    pub fn create_file(&self, name: &OsStr) -> io::Result<File> {
        validate_name(name)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(File::from(openat(
            &*self.0,
            name,
            flags,
            Mode::from_bits_truncate(0o666),
        )?))
    }
}

fn directory_fd(result: rustix::io::Result<OwnedFd>) -> io::Result<OwnedFd> {
    match result {
        Err(Errno::LOOP | Errno::NOTDIR) => Err(invalid_member()),
        result => Ok(result?),
    }
}

fn modification_time(seconds: i128, nanos: i128) -> Option<SystemTime> {
    const SECOND: u128 = 1_000_000_000;
    let total = seconds * SECOND as i128 + nanos;
    let magnitude = total.unsigned_abs();
    let duration = Duration::new(
        u64::try_from(magnitude / SECOND).ok()?,
        (magnitude % SECOND) as u32,
    );
    if total < 0 {
        UNIX_EPOCH.checked_sub(duration)
    } else {
        UNIX_EPOCH.checked_add(duration)
    }
}
