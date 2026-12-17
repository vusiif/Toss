//! Split and reassemble regular files without publishing incomplete output.

#[cfg(feature = "file-parts")]
pub use enabled::{join, split};

#[cfg(not(feature = "file-parts"))]
use std::path::Path;

#[cfg(not(feature = "file-parts"))]
use crate::core::error::TossError;

#[cfg(not(feature = "file-parts"))]
pub fn split(_: &Path, _: u64, _: &Path) -> Result<(), TossError> {
    Err(TossError::not_implemented("split"))
}

#[cfg(not(feature = "file-parts"))]
pub fn join(_: &Path, _: &Path) -> Result<(), TossError> {
    Err(TossError::not_implemented("join"))
}

#[cfg(feature = "file-parts")]
mod enabled {
    use std::fmt::NumBuffer;
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, BufWriter, Read, Write};
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Serialize};

    use crate::core::{error::TossError, log, sha256};
    use crate::handlers::{canonical_parent, check_output_absent, publish_no_replace};

    const MAX_PARTS: u64 = 10_000;
    const PART_NUMBER_WIDTH: usize = 6;
    const _: () = assert!(MAX_PARTS < 10_u64.pow(PART_NUMBER_WIDTH as u32));
    const MANIFEST_LIMIT: u64 = 768 * 1024;
    const MANIFEST_NAME: &str = "manifest.json";
    const VERSION: u32 = 1;

    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Manifest {
        version: u32,
        total_bytes: u64,
        part_bytes: u64,
        sha256: Vec<String>,
    }

    pub fn split(source: &Path, part_bytes: u64, destination: &Path) -> Result<(), TossError> {
        let mut input = open_regular(source)?;
        let before = input
            .metadata()
            .map_err(|err| TossError::from_io(source, err))?;
        let total_bytes = before.len();
        let count = part_count(total_bytes, part_bytes).ok_or_else(|| {
            TossError::invalid_arguments(format!(
                "part size must be positive and produce at most {MAX_PARTS} parts"
            ))
        })?;
        let target = new_target(destination)?;
        let staging = tempfile::Builder::new()
            .prefix(".toss-split-")
            .tempdir_in(parent(&target))
            .map_err(|err| TossError::from_io(destination, err))?;
        let mut manifest = Manifest {
            version: VERSION,
            total_bytes,
            part_bytes,
            sha256: Vec::with_capacity(count),
        };
        let mut buffer = vec![0; 64 * 1024];
        let prefix = staging.path().join("part-");
        let mut path = PathBuf::new();
        for index in 0..count {
            set_part_path(&mut path, &prefix, index);
            let file = File::create(&path).map_err(|err| TossError::from_io(&path, err))?;
            let expected = manifest.expected_len(index);
            let (written, digest) = sha256::copy((&mut input).take(expected), file, &mut buffer)
                .map_err(|err| copy_error(source, &path, err))?;
            if written != expected {
                return Err(corrupt(source, "source ended while splitting"));
            }
            manifest.sha256.push(digest);
        }
        let after = input
            .metadata()
            .map_err(|err| TossError::from_io(source, err))?;
        if after.len() != total_bytes || after.modified().ok() != before.modified().ok() {
            return Err(corrupt(source, "source changed while splitting"));
        }

        let manifest_path = staging.path().join(MANIFEST_NAME);
        let file =
            File::create(&manifest_path).map_err(|err| TossError::from_io(&manifest_path, err))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, &manifest).map_err(|err| {
            TossError::other(format!(
                "cannot write manifest {}: {err}",
                manifest_path.display()
            ))
        })?;
        writer
            .flush()
            .map_err(|err| TossError::from_io(&manifest_path, err))?;
        drop(writer);
        publish_no_replace(staging.path(), &target)?;
        let _ = staging.keep();
        log::out(&format!(
            "Wrote {count} parts and {}",
            destination.join(MANIFEST_NAME).display()
        ));
        Ok(())
    }

    pub fn join(manifest_path: &Path, destination: &Path) -> Result<(), TossError> {
        let manifest = read_manifest(manifest_path)?;
        let target = new_target(destination)?;
        let staging = tempfile::Builder::new()
            .prefix(".toss-join-")
            .tempdir_in(parent(&target))
            .map_err(|err| TossError::from_io(destination, err))?;
        let temporary = staging.path().join("joined");
        let mut output =
            File::create(&temporary).map_err(|err| TossError::from_io(destination, err))?;
        let mut buffer = vec![0; 64 * 1024];
        let prefix = parent(manifest_path).join("part-");
        let mut path = PathBuf::new();
        for (index, expected_hash) in manifest.sha256.iter().enumerate() {
            set_part_path(&mut path, &prefix, index);
            let mut file = open_regular(&path)?;
            let expected_len = manifest.expected_len(index);
            let (written, actual_hash) =
                sha256::copy((&mut file).take(expected_len), &mut output, &mut buffer)
                    .map_err(|err| copy_error(&path, destination, err))?;
            if written != expected_len
                || file
                    .metadata()
                    .map_err(|err| TossError::from_io(&path, err))?
                    .len()
                    != expected_len
            {
                return Err(corrupt(&path, "part size differs from the manifest"));
            }
            if actual_hash != *expected_hash {
                return Err(corrupt(&path, "part SHA-256 differs from the manifest"));
            }
        }
        drop(output);
        publish_no_replace(&temporary, &target)?;
        log::out(&format!(
            "Joined {} parts to {}",
            manifest.sha256.len(),
            destination.display()
        ));
        Ok(())
    }

    impl Manifest {
        fn expected_len(&self, index: usize) -> u64 {
            (self.total_bytes - index as u64 * self.part_bytes).min(self.part_bytes)
        }
    }

    fn part_count(total_bytes: u64, part_bytes: u64) -> Option<usize> {
        if part_bytes == 0 {
            return None;
        }
        let count = total_bytes.div_ceil(part_bytes);
        (count <= MAX_PARTS).then_some(count as usize)
    }

    fn set_part_path(path: &mut PathBuf, prefix: &Path, index: usize) {
        let mut buffer = NumBuffer::new();
        let number = (index + 1).format_into(&mut buffer);
        let mut suffix = [b'0'; PART_NUMBER_WIDTH];
        let start = suffix.len() - number.len();
        suffix[start..].copy_from_slice(number.as_bytes());

        // The directory and separator are already in the prefix. Append the
        // digits as text to avoid rebuilding verbatim Windows paths.
        let path = path.as_mut_os_string();
        path.clear();
        path.push(prefix);
        path.push(str::from_utf8(&suffix).expect("part numbers are ASCII"));
    }

    #[cfg(test)]
    #[test]
    fn reused_part_path_preserves_every_supported_name() {
        let directory = Path::new(".");
        let prefix = directory.join("part-");
        let mut path = PathBuf::new();
        for index in 0..MAX_PARTS as usize {
            set_part_path(&mut path, &prefix, index);
            let expected = directory.join(format!("part-{:06}", index + 1));
            assert_eq!(path.as_os_str(), expected.as_os_str());
        }
    }

    fn read_manifest(path: &Path) -> Result<Manifest, TossError> {
        let mut bytes = Vec::new();
        open_regular(path)?
            .take(MANIFEST_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| TossError::from_io(path, err))?;
        if bytes.len() as u64 > MANIFEST_LIMIT {
            return Err(corrupt(path, "part manifest exceeds its size limit"));
        }
        let manifest: Manifest = serde_json::from_slice(&bytes)
            .map_err(|err| corrupt(path, format!("invalid part manifest: {err}")))?;
        if manifest.version != VERSION
            || part_count(manifest.total_bytes, manifest.part_bytes) != Some(manifest.sha256.len())
            || manifest.sha256.iter().any(|value| {
                value.len() != 64
                    || !value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
        {
            return Err(corrupt(path, "unsupported or inconsistent part manifest"));
        }
        Ok(manifest)
    }

    fn open_regular(path: &Path) -> Result<File, TossError> {
        let not_file =
            || TossError::invalid_arguments(format!("not a regular file: {}", path.display()));
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Refuse links atomically, and avoid blocking before we can reject a FIFO.
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let before = fs::symlink_metadata(path).map_err(|err| TossError::from_io(path, err))?;
        if !is_regular(&before) {
            return Err(not_file());
        }
        let file = options
            .open(path)
            .map_err(|err| TossError::from_io(path, err))?;
        let after = file
            .metadata()
            .map_err(|err| TossError::from_io(path, err))?;
        if !is_regular(&after) {
            return Err(not_file());
        }
        Ok(file)
    }

    fn is_regular(metadata: &fs::Metadata) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
        metadata.is_file()
    }

    fn parent(path: &Path) -> &Path {
        path.parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }

    fn new_target(path: &Path) -> Result<PathBuf, TossError> {
        let name = path
            .file_name()
            .ok_or_else(|| TossError::invalid_arguments("output must have a name"))?;
        let target = canonical_parent(path)?.join(name);
        check_output_absent(&target)?;
        Ok(target)
    }

    fn copy_error(source: &Path, destination: &Path, error: sha256::CopyError) -> TossError {
        let (action, path, err) = match error {
            sha256::CopyError::Read(err) if err.kind() == io::ErrorKind::NotFound => {
                return TossError::InputNotFound(source.to_path_buf());
            }
            sha256::CopyError::Read(err) => ("read", source, err),
            sha256::CopyError::Write(err) => ("write", destination, err),
        };
        if err.kind() == io::ErrorKind::PermissionDenied {
            return TossError::PermissionDenied(path.to_path_buf());
        }
        TossError::other(format!("cannot {action} {}: {err}", path.display()))
    }

    #[cfg(test)]
    #[test]
    fn copy_failures_identify_the_failing_side() {
        let source = Path::new("input");
        let destination = Path::new("output");
        let mut buffer = [0; 8];
        struct BrokenReader;
        impl Read for BrokenReader {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::PermissionDenied.into())
            }
        }
        let read = sha256::copy(BrokenReader, io::sink(), &mut buffer).unwrap_err();
        assert!(
            matches!(copy_error(source, destination, read), TossError::PermissionDenied(path) if path == source)
        );
        let write = sha256::copy(&b"x"[..], &mut [][..], &mut buffer).unwrap_err();
        let error = copy_error(source, destination, write);
        assert!(
            error.to_string().contains("cannot write output:"),
            "{error}"
        );
    }

    fn corrupt(path: &Path, message: impl Into<String>) -> TossError {
        TossError::CorruptInput {
            path: path.to_path_buf(),
            context: message.into(),
        }
    }
}
