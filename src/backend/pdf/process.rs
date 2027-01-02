//! PDF pages drawn by a child process.
//!
//! A damaged or hostile PDF can make the renderer ask for many gigabytes or
//! draw almost forever, and a failed allocation ends the process it happens
//! in. So the same executable does that work in a child, which limits its own
//! memory and the time of every request. Losing the child costs one page.
//!
//! The child gets the document over its standard input and opens no files.
//! It answers, for the document and then for every page number it is sent:
//! one status byte, and the page count, a picture, or an error.

use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
#[cfg(any(test, feature = "word-pdf"))]
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use super::{MAX_DIMENSION, MAX_INPUT_BYTES, MAX_PIXELS, PageImage, Raster};
use crate::core::error::TossError;
use crate::core::password::Password;

pub const ARGUMENT: &str = "--internal-pdf";
/// Sent first, so that nothing else printed at startup is taken for an answer.
const MARK: &[u8; 8] = b"\0TossPDF";
const TIMED_OUT: i32 = 124;
const MAX_MESSAGE: u32 = 64 * 1024;
const LIMITS: Limits = Limits {
    seconds: 60,
    mebibytes: 2048,
};

#[derive(Clone, Copy)]
struct Limits {
    seconds: u64,
    mebibytes: u64,
}

enum Source {
    File,
    #[cfg(any(test, feature = "word-pdf"))]
    Bytes(Arc<Vec<u8>>),
}

/// An open PDF. The child stays for the next page, and is started again if a
/// page took it down.
pub struct Document {
    path: PathBuf,
    source: Source,
    password: Option<Password>,
    limits: Limits,
    pages: usize,
    renderer: RefCell<Option<Renderer>>,
}

impl Document {
    pub fn open(path: &Path, password: Option<&Password>) -> Result<Self, TossError> {
        Self::start(path, Source::File, password, LIMITS)
    }

    #[cfg(any(test, feature = "word-pdf"))]
    pub(crate) fn from_bytes(
        bytes: impl Into<Arc<Vec<u8>>>,
        path: &Path,
    ) -> Result<Self, TossError> {
        Self::start(path, Source::Bytes(bytes.into()), None, LIMITS)
    }

    fn start(
        path: &Path,
        source: Source,
        password: Option<&Password>,
        limits: Limits,
    ) -> Result<Self, TossError> {
        let mut document = Self {
            path: path.to_path_buf(),
            source,
            password: password.cloned(),
            limits,
            pages: 0,
            renderer: RefCell::new(None),
        };
        let (renderer, pages) = document.launch()?;
        document.pages = pages;
        document.renderer = RefCell::new(Some(renderer));
        Ok(document)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> usize {
        self.pages
    }

    pub fn render(&self, index: usize) -> Result<PageImage, TossError> {
        if index >= self.pages {
            return Err(TossError::other("PDF page index is out of range"));
        }
        let mut slot = self.renderer.borrow_mut();
        let mut renderer = match slot.take() {
            Some(renderer) => renderer,
            None => {
                let (renderer, pages) = self.launch()?;
                if pages != self.pages {
                    return Err(TossError::other(
                        "the PDF changed while it was open; open it again",
                    ));
                }
                renderer
            }
        };
        let page = renderer.page(index, &self.path, self.limits);
        // After an answer, even a refusal, the child can do the next page.
        if !renderer.lost {
            *slot = Some(renderer);
        }
        page
    }

    fn launch(&self) -> Result<(Renderer, usize), TossError> {
        let failed = |err| TossError::from_io(&self.path, err);
        let too_large = || TossError::other("PDF exceeds the 128 MiB input limit");
        let file;
        let (length, mut input): (u64, Box<dyn Read + '_>) = match &self.source {
            Source::File => {
                file = crate::core::input::open_file(&self.path).map_err(failed)?;
                (file.metadata().map_err(failed)?.len(), Box::new(&file))
            }
            #[cfg(any(test, feature = "word-pdf"))]
            Source::Bytes(bytes) => (bytes.len() as u64, Box::new(bytes.as_slice())),
        };
        if length > MAX_INPUT_BYTES {
            return Err(too_large());
        }

        let mut child = command(self.limits)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| TossError::other(format!("could not start the PDF renderer: {err}")))?;
        let mut renderer = Renderer {
            requests: child.stdin.take(),
            answers: child.stdout.take().expect("piped stdout"),
            child,
            lost: false,
        };
        // A failed write means the child is gone; its answer says why.
        let requests = renderer.requests.as_mut().expect("piped stdin");
        let text = self.password.as_ref().map(Password::as_str);
        let mut alive = send_header(requests, text, length).is_ok();
        let mut left = length;
        let mut block = vec![0; 64 * 1024];
        while alive && left > 0 {
            let want = block.len().min(left as usize);
            let count = input.read(&mut block[..want]).map_err(failed)?;
            if count == 0 {
                return Err(TossError::other("the PDF changed while it was being read"));
            }
            alive = requests.write_all(&block[..count]).is_ok();
            left -= count as u64;
        }
        if alive {
            let _ = requests.flush();
        }
        renderer.find_mark(self.limits)?;
        let pages = renderer.answer(&self.path, self.limits, read_u32)?;
        Ok((renderer, pages as usize))
    }
}

/// Ask this same executable, even if its file was replaced meanwhile.
fn command(limits: Limits) -> Command {
    #[cfg(target_os = "linux")]
    let executable = PathBuf::from("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let executable = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("toss"));
    let mut command = Command::new(executable);
    #[cfg(not(test))]
    command.arg(ARGUMENT);
    // The test program stands in for Toss, with one test as the child.
    #[cfg(test)]
    command
        .args([
            "--exact",
            "backend::pdf::process::tests::child",
            "--nocapture",
        ])
        .env("TOSS_TEST_PDF_CHILD", "1")
        .env("TOSS_TEST_PDF_SECONDS", limits.seconds.to_string())
        .env("TOSS_TEST_PDF_MIB", limits.mebibytes.to_string());
    #[cfg(not(test))]
    command
        .arg(limits.seconds.to_string())
        .arg(limits.mebibytes.to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

struct Renderer {
    child: Child,
    requests: Option<ChildStdin>,
    answers: ChildStdout,
    lost: bool,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Renderer {
    fn page(&mut self, index: usize, path: &Path, limits: Limits) -> Result<PageImage, TossError> {
        let requests = self.requests.as_mut().expect("kept until drop");
        let _ = requests
            .write_all(&(index as u32).to_le_bytes())
            .and_then(|()| requests.flush());
        self.answer(path, limits, |from| {
            let (width, height) = (read_u32(from)?, read_u32(from)?);
            if !(1..=MAX_DIMENSION).contains(&width)
                || !(1..=MAX_DIMENSION).contains(&height)
                || u64::from(width) * u64::from(height) > MAX_PIXELS
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut pixels = vec![0; width as usize * height as usize * 4];
            from.read_exact(&mut pixels)?;
            Ok(PageImage {
                width,
                height,
                pixels,
            })
        })
    }

    fn find_mark(&mut self, limits: Limits) -> Result<(), TossError> {
        let mut seen = [0; MARK.len()];
        for _ in 0..4096 {
            let mut next = [0];
            if self.answers.read_exact(&mut next).is_err() {
                return Err(self.gone(limits));
            }
            seen.rotate_left(1);
            seen[MARK.len() - 1] = next[0];
            if seen == *MARK {
                return Ok(());
            }
        }
        self.lost = true;
        Err(TossError::other("the PDF renderer gave no valid answer"))
    }

    /// Read one answer; `success` reads what follows a good status.
    fn answer<T>(
        &mut self,
        path: &Path,
        limits: Limits,
        success: impl FnOnce(&mut ChildStdout) -> io::Result<T>,
    ) -> Result<T, TossError> {
        let from = &mut self.answers;
        let result = (|| {
            let mut status = [0];
            from.read_exact(&mut status)?;
            if status[0] == 0 {
                return success(from).map(Ok);
            }
            let length = read_u32(from)?;
            if length > MAX_MESSAGE {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut message = vec![0; length as usize];
            from.read_exact(&mut message)?;
            let context = String::from_utf8_lossy(&message).into_owned();
            let path = path.to_path_buf();
            Ok(Err(match status[0] {
                1 => TossError::PasswordRequired(path),
                2 => TossError::WrongPassword(path),
                3 => TossError::Encrypted { path, context },
                4 => TossError::CorruptInput { path, context },
                _ => TossError::other(context),
            }))
        })();
        match result {
            Ok(answer) => answer,
            Err(err) if err.kind() == io::ErrorKind::InvalidData => {
                self.lost = true;
                Err(TossError::other("the PDF renderer gave no valid answer"))
            }
            Err(_) => Err(self.gone(limits)),
        }
    }

    /// The child closed its output, so it has ended or is about to.
    fn gone(&mut self, limits: Limits) -> TossError {
        self.lost = true;
        let code = self.child.wait().ok().and_then(|status| status.code());
        TossError::other(if code == Some(TIMED_OUT) {
            format!(
                "this PDF took longer than {} seconds to draw",
                limits.seconds
            )
        } else {
            format!(
                "this PDF could not be drawn: it is damaged or needs more than {} MiB of memory",
                limits.mebibytes
            )
        })
    }
}

fn read_u32(from: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn send_header(to: &mut impl Write, password: Option<&str>, length: u64) -> io::Result<()> {
    to.write_all(&[u8::from(password.is_some())])?;
    let text = password.unwrap_or_default();
    to.write_all(&(text.len() as u32).to_le_bytes())?;
    to.write_all(text.as_bytes())?;
    to.write_all(&length.to_le_bytes())
}

/// The child: `toss --internal-pdf SECONDS MEBIBYTES`.
pub fn worker(mut arguments: impl Iterator<Item = std::ffi::OsString>) -> Result<(), TossError> {
    let mut number = || arguments.next()?.to_str()?.parse::<u64>().ok();
    let (Some(seconds), Some(mebibytes)) = (number(), number()) else {
        return Err(TossError::invalid_arguments(
            "unexpected PDF renderer arguments",
        ));
    };
    serve(Limits { seconds, mebibytes }).map_err(TossError::Io)
}

fn serve(limits: Limits) -> io::Result<()> {
    crate::platform::limits::confine(limits.mebibytes << 20);
    let clock = Clock::start(Duration::from_secs(limits.seconds))?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    output.write_all(MARK)?;
    output.flush()?;

    let mut protected = [0];
    input.read_exact(&mut protected)?;
    let length = read_u32(&mut input)?;
    if length > MAX_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Large enough at once, so that no copy is left behind by growing.
    let mut text = Vec::with_capacity(length as usize + 32);
    input.by_ref().take(length.into()).read_to_end(&mut text)?;
    let password = Password::from_utf8(text).filter(|_| protected[0] == 1);
    let mut length = [0; 8];
    input.read_exact(&mut length)?;
    let length = u64::from_le_bytes(length);
    if length > MAX_INPUT_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length as usize)?;
    if input.by_ref().take(length).read_to_end(&mut bytes)? as u64 != length {
        return Ok(());
    }

    let name = Path::new("PDF");
    let raster = match clock.time(|| Raster::load(bytes.into(), name, password.as_ref())) {
        Ok(raster) => raster,
        Err(err) => return refuse(&mut output, err),
    };
    drop(password);
    output.write_all(&[0])?;
    output.write_all(&(raster.len() as u32).to_le_bytes())?;
    output.flush()?;

    loop {
        let index = match read_u32(&mut input) {
            Ok(index) => index as usize,
            // The parent closed the document, or is gone.
            Err(_) => return Ok(()),
        };
        match clock.time(|| raster.render(index)) {
            Ok(page) => {
                output.write_all(&[0])?;
                output.write_all(&page.width.to_le_bytes())?;
                output.write_all(&page.height.to_le_bytes())?;
                output.write_all(&page.pixels)?;
                output.flush()?;
            }
            Err(err) => refuse(&mut output, err)?,
        }
    }
}

fn refuse(output: &mut impl Write, err: TossError) -> io::Result<()> {
    let (status, mut message) = match err {
        TossError::PasswordRequired(_) => (1, String::new()),
        TossError::WrongPassword(_) => (2, String::new()),
        TossError::Encrypted { context, .. } => (3, context),
        TossError::CorruptInput { context, .. } => (4, context),
        other => (5, other.to_string()),
    };
    message.truncate(message.floor_char_boundary(MAX_MESSAGE as usize));
    output.write_all(&[status])?;
    output.write_all(&(message.len() as u32).to_le_bytes())?;
    output.write_all(message.as_bytes())?;
    output.flush()
}

/// Ends this process when one piece of work takes too long. Nothing else can
/// interrupt the renderer.
struct Clock(mpsc::Sender<()>);

impl Clock {
    fn start(limit: Duration) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new().spawn(move || {
            // One message starts the clock, the next one stops it.
            while receiver.recv().is_ok() {
                if receiver.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    std::process::exit(TIMED_OUT);
                }
            }
        })?;
        Ok(Self(sender))
    }

    fn time<T>(&self, work: impl FnOnce() -> T) -> T {
        let _ = self.0.send(());
        let result = work();
        let _ = self.0.send(());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{Page, document};
    use super::*;

    const RED: &str = "1 0 0 rg 0 0 40 20 re f";

    /// Not a test of its own: the child the other tests start.
    #[test]
    fn child() {
        if std::env::var_os("TOSS_TEST_PDF_CHILD").is_some() {
            let number = |name| std::env::var_os(name).unwrap();
            let arguments = [number("TOSS_TEST_PDF_SECONDS"), number("TOSS_TEST_PDF_MIB")];
            let _ = worker(arguments.into_iter());
            std::process::exit(0);
        }
    }

    fn page<'a>(options: &'a str, content: &'a str) -> Page<'a> {
        Page {
            width: 40,
            height: 20,
            options,
            content,
        }
    }

    fn open(bytes: Vec<u8>, limits: Limits) -> Document {
        let source = Source::Bytes(Arc::new(bytes));
        Document::start(Path::new("synthetic.pdf"), source, None, limits).unwrap()
    }

    /// The second page has a pattern cell so wide that it overlaps itself two
    /// hundred million times, and the renderer draws every copy.
    fn endless() -> Vec<u8> {
        let plain = String::from_utf8(document(&[
            page("", RED),
            page("", "/Pattern cs /P1 scn 0 0 40 20 re f"),
            page("", RED),
        ]))
        .unwrap();
        let pattern = "/Pattern << /P1 9 0 R >> /ExtGState";
        let object = "9 0 obj\n<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
            /BBox [0 0 2147483647 10] /XStep 12 /YStep 12 /Resources << >> /Length 27 >>\n\
            stream\n1 0 0 rg 0 0 5 5 re f      \nendstream\nendobj\n";
        // With a wrong start offset the reader looks for the objects itself.
        plain
            .replace("/ExtGState", pattern)
            .replace("9 0 obj\n", "99 0 obj\n")
            .replace("/Contents 9 0 R", "/Contents 99 0 R")
            .replace("\nxref\n0 ", &format!("\n{object}xref\n0 "))
            .replace("startxref\n", "startxref\n9")
            .into_bytes()
    }

    #[test]
    fn pages_from_the_child_match_the_renderer() {
        let bytes = document(&[page("", RED), page("/Rotate 90", "0 0 1 rg 0 0 40 9 re f")]);
        let local = Raster::load(bytes.clone().into(), Path::new("x"), None).unwrap();
        let remote = open(bytes, LIMITS);
        assert_eq!(remote.len(), 2);
        for index in [0, 1, 0] {
            let (a, b) = (local.render(index).unwrap(), remote.render(index).unwrap());
            assert_eq!((a.width, a.height), (b.width, b.height));
            assert_eq!(a.pixels, b.pixels);
        }
        assert!(remote.render(2).is_err());
    }

    #[test]
    fn a_page_that_never_finishes_costs_only_that_page() {
        let limits = Limits {
            seconds: 2,
            mebibytes: 2048,
        };
        let document = open(endless(), limits);
        assert_eq!(document.len(), 3);
        assert!(document.render(0).is_ok());
        let err = document.render(1).map(|_| ()).unwrap_err().to_string();
        assert!(err.contains("2 seconds"), "{err}");
        let after = document.render(2).unwrap();
        assert_eq!(&after.pixels[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn a_page_over_the_memory_limit_costs_only_that_page() {
        let limits = Limits {
            seconds: 60,
            mebibytes: 200,
        };
        // A dashed curve four billion points long.
        let dashes = "2 w [3 2] 0 d 10 10 m 100 200 200 20 4294967295 100 c S";
        let document = open(
            document(&[page("", RED), page("", dashes), page("", RED)]),
            limits,
        );
        assert!(document.render(0).is_ok());
        let err = document.render(1).map(|_| ()).unwrap_err().to_string();
        assert!(err.contains("200 MiB"), "{err}");
        assert!(document.render(2).is_ok());
    }

    #[test]
    fn refusals_keep_their_kind_and_the_child() {
        let open = |bytes: &[u8]| {
            let source = Source::Bytes(Arc::new(bytes.to_vec()));
            Document::start(Path::new("x.pdf"), source, None, LIMITS).map(|_| ())
        };
        assert!(matches!(
            open(b"garbage"),
            Err(TossError::CorruptInput { .. })
        ));
        assert!(open(b"").is_err());

        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/pdf/rc4-128.pdf");
        let password = |text: &str| Password::from_utf8(text.as_bytes().to_vec()).unwrap();
        assert!(matches!(
            Document::open(&corpus, None),
            Err(TossError::PasswordRequired(_))
        ));
        assert!(matches!(
            Document::open(&corpus, Some(&password("nope"))),
            Err(TossError::WrongPassword(_))
        ));
        let document = Document::open(&corpus, Some(&password("toss"))).unwrap();
        assert_eq!(&document.render(0).unwrap().pixels[..4], &[0, 0, 255, 255]);
        // A lost child comes back with the same password.
        *document.renderer.borrow_mut() = None;
        assert!(document.render(0).is_ok());
    }

    #[test]
    fn repeated_previews_share_the_original_pdf_bytes() {
        let bytes = Arc::new(document(&[page("", RED)]));
        for _ in 0..2 {
            let preview = Document::from_bytes(Arc::clone(&bytes), Path::new("x.pdf")).unwrap();
            assert_eq!(Arc::strong_count(&bytes), 2);
            assert!(preview.render(0).is_ok());
            drop(preview);
            assert_eq!(Arc::strong_count(&bytes), 1);
        }
    }
}
