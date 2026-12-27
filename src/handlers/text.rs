//! Explicit, single-file terminal viewing only. Automatic mode keeps its info fallback.
use crate::backend::text_reader::{self, Source, sample};
use crate::core::error::TossError;
use crate::detection::{self, Kind};
use std::io::{self, IsTerminal, Seek};
use std::path::Path;

pub fn interactive(path: &Path) -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && sample::eligible(path)
}

pub fn open(path: &Path) -> io::Result<(Kind, Source)> {
    let mut source = Source::open(path)?;
    let kind = detection::classify_open(path, &mut source.file)?;
    Ok((kind, source))
}

/// Sample the open file and record the encoding to read it with.
fn accepts(source: &mut Source) -> io::Result<bool> {
    source.file.rewind()?;
    let len = source.byte_len();
    let Some(encoding) = sample::sample_sized(&mut source.file, len)? else {
        return Ok(false);
    };
    source.encoding = encoding;
    Ok(true)
}

// Reload is explicit but may now point at a different format. Never bypass
// the original classification and sample checks or start another viewer here.
fn reload(path: &Path) -> io::Result<Source> {
    let (kind, mut source) = open(path)?;
    if kind != Kind::Unknown || !accepts(&mut source)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a text file",
        ));
    }
    Ok(source)
}

pub fn view(path: &Path, mut source: Source) -> Result<(), TossError> {
    if !accepts(&mut source).map_err(|err| TossError::from_io(path, err))? {
        return Err(TossError::UnsupportedFormat(path.to_owned()));
    }
    text_reader::view(path, source, reload).map_err(|err| {
        if err.kind() == io::ErrorKind::InvalidData {
            TossError::CorruptInput {
                path: path.to_owned(),
                context: err.to_string(),
            }
        } else {
            TossError::from_io(path, err)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{GB18030, UTF_8};
    use std::fs;

    #[test]
    fn reload_rechecks_the_format_and_sample() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("changed.log");
        for data in [b"%PDF-1.7\n".as_slice(), b"\x00log", b"", b"bad\xff"] {
            fs::write(&path, data).unwrap();
            assert!(reload(&path).is_err());
        }
        fs::write(&path, b"plain log\n").unwrap();
        assert_eq!(reload(&path).unwrap().encoding, UTF_8);
        fs::write(&path, b"\xc8\xd5\xd6\xbe\n").unwrap();
        assert_eq!(reload(&path).unwrap().encoding, GB18030);
    }

    #[test]
    fn pinned_classification_matches_normal_routing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("changed.txt");
        for data in [
            b"plain log\n".as_slice(),
            b"%PDF-1.7\n",
            include_bytes!("../../tests/corpus/image/odd.png"),
            include_bytes!("../../tests/corpus/archive/valid/simple.zip"),
        ] {
            fs::write(&path, data).unwrap();
            assert_eq!(
                open(&path).unwrap().0,
                detection::classify_regular_file(&path)
            );
        }
    }
}
