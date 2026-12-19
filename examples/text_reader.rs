//! Independent large-file reader. Run with cargo run --example text_reader -- FILE
#[path = "text_reader/model.rs"]
mod model;
#[path = "text_reader/scan.rs"]
pub mod scan;
#[path = "text_reader/window.rs"]
mod window;

use encoding_rs::{GB18030, UTF_8};
use model::Reader;
use ratatui::{
    DefaultTerminal,
    crossterm::event::{self, Event, KeyEventKind},
    text::Line,
    widgets::Paragraph,
};
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    time::{Duration, Instant},
};

type Page = Vec<Line<'static>>;

// One worker owns the file and interleaves independent 64 KiB cursors.
// Only one frame can wait for the terminal. Never queue whole file chunks.
fn worker(mut app: Reader, input: Receiver<Event>, frames: SyncSender<Page>) -> io::Result<()> {
    let mut check = Instant::now();
    let mut paint = Instant::now();
    let mut dirty = true;
    loop {
        let busy = app.busy();
        let event = if busy {
            match input.try_recv() {
                Ok(e) => Some(e),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => break,
            }
        } else if dirty {
            None
        } else {
            match input.recv_timeout(Duration::from_millis(250)) {
                Ok(e) => Some(e),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        };
        if check.elapsed() >= Duration::from_millis(250) {
            dirty |= app.check_file();
            check = Instant::now();
        }
        let interactive = event.is_some();
        if let Some(event) = event {
            match event {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if !app.key(key) {
                        break;
                    }
                }
                Event::Resize(w, h) => app.resize((w, h)),
                _ => continue,
            }
            dirty = true;
        }
        if app.busy() {
            if let Err(e) = app.step() {
                if e.kind() != io::ErrorKind::UnexpectedEof {
                    return Err(e);
                }
                app.check_file();
                if app.busy() {
                    return Err(e);
                }
            }
            dirty = true;
        }
        if dirty && (!app.busy() || interactive || Instant::now() >= paint) {
            if frames.send(app.frame()).is_err() {
                break;
            }
            paint = Instant::now() + Duration::from_millis(40);
            dirty = false;
        }
    }
    Ok(())
}

fn run(terminal: &mut DefaultTerminal, app: Reader) -> io::Result<()> {
    let (tx, input) = mpsc::sync_channel(32);
    let mut pending = None;
    let (frames, rx) = mpsc::sync_channel(1);
    let job = std::thread::spawn(move || worker(app, input, frames));
    let result = (|| -> io::Result<()> {
        loop {
            match rx.try_recv() {
                Ok(page) => {
                    terminal
                        .draw(|frame| frame.render_widget(Paragraph::new(page), frame.area()))?;
                }
                Err(TryRecvError::Disconnected) => break,
                Err(TryRecvError::Empty) => {}
            }
            // During key repeat or a paste, keep draining frames even when
            // the worker's input queue is full. Never block both channels.
            let event = if let Some(key) = pending.take() {
                key
            } else if event::poll(Duration::from_millis(12))? {
                event::read()?
            } else {
                continue;
            };
            match tx.try_send(event) {
                Ok(()) => {}
                Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(key)) => {
                    pending = Some(key);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        Ok(())
    })();
    drop((rx, tx));
    let finished = job
        .join()
        .map_err(|_| io::Error::other("reader thread failed"))?;
    result.and(finished)
}

fn main() -> io::Result<()> {
    let mut args = env::args_os().skip(1).peekable();
    let encoding = if args.peek().is_some_and(|s| s == "--gb18030") {
        args.next();
        GB18030
    } else {
        UTF_8
    };
    let Some(path) = args
        .next()
        .map(PathBuf::from)
        .filter(|_| args.next().is_none())
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: text_reader [--gb18030] FILE",
        ));
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("Interactive reading requires a terminal"));
    }
    let app = Reader::open(&path, encoding, ratatui::crossterm::terminal::size()?)?;
    let result = ratatui::try_init().and_then(|mut terminal| run(&mut terminal, app));
    result.and(ratatui::try_restore())
}
