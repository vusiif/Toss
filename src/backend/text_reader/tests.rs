use super::*;
use encoding_rs::{GB18030, UTF_8};
use ratatui::crossterm::event::{KeyCode::*, KeyModifiers};
use std::io::Write;
use tempfile::NamedTempFile;

fn open(bytes: &[u8]) -> (NamedTempFile, Reader) {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    let reader = Reader::new(
        file.path(),
        Source::open(file.path()).unwrap(),
        (60, 9),
        Source::open,
    )
    .unwrap();
    (file, reader)
}

fn press(app: &mut Reader, code: KeyCode) {
    assert!(app.key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn finish(app: &mut Reader) {
    for _ in 0..200 {
        if !app.busy() {
            return;
        }
        app.step().unwrap();
    }
    panic!("worker did not finish");
}

#[test]
fn first_frame_precedes_index_completion_and_escape_cancels_search() {
    let (_file, mut app) = open("alpha\n".repeat(BLOCK).as_bytes());
    app.step().unwrap();
    assert_eq!(app.window.rows.len(), 6);
    assert!(!app.index.done());
    let indexed = app.index.offset;
    press(&mut app, Char('p'));
    app.step().unwrap();
    assert_eq!(app.index.offset, indexed);
    press(&mut app, Char('p'));
    app.submit('/', "absent".into());
    app.step().unwrap();
    assert!(app.searching());
    press(&mut app, Esc);
    assert!(app.find.is_none());
    press(&mut app, End);
    finish(&mut app);
    assert_eq!(app.window.top, BLOCK as u64 - 5);
    assert_eq!(app.window.rows.len(), 6);
    press(&mut app, Home);
    finish(&mut app);
    assert_eq!(app.window.top, 1);
}

#[test]
fn search_returns_to_wide_cross_block_hit_and_cycles() {
    let text = format!("中\t{}needle\r\nsecond needle\nlast", "x".repeat(BLOCK - 6));
    let (_file, mut app) = open(text.as_bytes());
    app.submit('/', "needle".into());
    finish(&mut app);
    assert!(app.window.rows[0].contains("needle"));
    let hits = &app.find.as_ref().unwrap().hits;
    assert_eq!(hits.results, [1, 2]);
    assert_eq!(hits.columns, [BLOCK - 2, 7]);
    press(&mut app, Char('n'));
    finish(&mut app);
    assert_eq!(app.window.top, 2);
    assert_eq!(app.window.left, 0);
    assert_eq!(app.window.rows[0], "second needle");
    press(&mut app, Char('N'));
    finish(&mut app);
    assert_eq!(app.window.top, 1);
}

#[test]
fn long_line_and_combining_marks_stay_bounded() {
    let text = format!(
        "{}\r\n{}marker\nnext",
        "\u{301}".repeat(BLOCK),
        "x".repeat(BLOCK * 2)
    );
    let (_file, mut app) = open(text.as_bytes());
    finish(&mut app);
    assert!(app.window.rows[0].len() <= app.window.width * 8 + 3);
    app.submit('g', "2".into());
    app.submit('c', (BLOCK * 2 + 1).to_string());
    finish(&mut app);
    assert_eq!(app.window.rows[0], "marker");
    app.resize((1, 1));
    finish(&mut app);
    assert_eq!(app.window.rows[0], "m");
}

#[test]
fn scrolling_beside_a_huge_line_does_not_read_it_again() {
    let huge = "x".repeat(BLOCK * 48);
    for (text, rows) in [
        (huge.clone(), vec![0]),
        (
            format!("{huge}\nnext line\n{huge}\nlast line"),
            vec![0, 1, 2, 3],
        ),
    ] {
        let (_file, mut app) = open(text.as_bytes());
        finish(&mut app);
        let shown = app.window.rows.clone();
        assert_eq!(shown.len(), rows.len());
        for code in [Right, Left] {
            press(&mut app, code);
            let mut steps = 0;
            while app.busy() {
                app.step().unwrap();
                steps += 1;
            }
            assert!(steps <= rows.len(), "{steps} blocks for one key press");
        }
        assert_eq!(app.window.rows, shown);
    }
}

#[test]
fn terminal_sequences_and_bidi_controls_cannot_escape_a_row() {
    let (_file, mut app) = open("a\tb\u{1b}]0;title\u{7}\u{9b}\u{202e}\r\nnext".as_bytes());
    finish(&mut app);
    assert_eq!(app.window.rows, ["a   b�]0;title���", "next"]);
    assert!(
        app.frame()
            .iter()
            .all(|s| !s.to_string().contains(char::is_control))
    );
}

#[test]
fn reload_discards_old_index_search_and_pending_navigation() {
    let (mut file, mut app) = open("alpha\n".repeat(BLOCK).as_bytes());
    app.submit('/', "alpha".into());
    press(&mut app, End);
    file.write_all(b"appended\n").unwrap();
    press(&mut app, Char('/'));
    assert!(app.check_file());
    assert!(app.prompt.is_none());
    assert!(app.stale && !app.busy());
    press(&mut app, Char('r'));
    finish(&mut app);
    assert_eq!(app.index.lines, BLOCK as u64 + 1);
    assert!(app.find.is_none() && app.pending.is_none());
    file.as_file().set_len(0).unwrap();
    app.check_file();
    assert!(app.stale);
    press(&mut app, Char('r'));
    assert_eq!(app.index.lines, 0);
    assert!(app.window.rows.is_empty());
}

#[test]
fn reload_uses_the_encoding_of_the_reopened_source() {
    fn reopen(path: &Path) -> io::Result<Source> {
        let mut source = Source::open(path)?;
        source.encoding = GB18030;
        Ok(source)
    }
    let mut file = NamedTempFile::new().unwrap();
    file.write_all("日志\n".as_bytes()).unwrap();
    let source = Source::open(file.path()).unwrap();
    let mut app = Reader::new(file.path(), source, (60, 9), reopen).unwrap();
    finish(&mut app);
    assert_eq!(app.log.encoding(), UTF_8);
    assert_eq!(app.window.rows, ["日志"]);
    // GBK bytes for the two lines, longer than the UTF-8 original.
    let (gbk, _, _) = GB18030.encode("中文日志\n第二行告警\n");
    std::fs::write(file.path(), &gbk).unwrap();
    assert!(app.check_file());
    press(&mut app, Char('r'));
    finish(&mut app);
    assert_eq!(app.log.encoding(), GB18030);
    assert_eq!(app.window.rows, ["中文日志", "第二行告警"]);
    app.submit('/', "告警".into());
    finish(&mut app);
    assert_eq!(app.find.as_ref().unwrap().hits.results, [2]);
}

#[test]
fn replacement_with_the_same_length_and_timestamp_invalidates_the_index() {
    use std::fs::{self, File};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.log");
    fs::write(&path, "first\n").unwrap();
    let modified = path.metadata().unwrap().modified().unwrap();
    let source = Source::open(&path).unwrap();
    let mut app = Reader::new(&path, source, (60, 9), Source::open).unwrap();
    finish(&mut app);
    assert!(!app.check_file());
    fs::rename(&path, dir.path().join("old.log")).unwrap();
    fs::write(&path, "other\n").unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(path.metadata().unwrap().modified().unwrap(), modified);
    assert!(app.check_file());
    assert!(app.stale && !app.busy());
    assert_eq!(app.window.rows[0], "first");
    press(&mut app, Char('r'));
    finish(&mut app);
    assert_eq!(app.window.rows[0], "other");
}

#[test]
fn replacement_between_sampling_and_view_does_not_switch_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.log");
    std::fs::write(&path, "one").unwrap();
    let source = Source::open(&path).unwrap();
    std::fs::rename(&path, dir.path().join("old")).unwrap();
    std::fs::write(&path, "two").unwrap();
    assert!(Reader::new(&path, source, (60, 9), Source::open).is_err());
}

#[test]
fn delayed_invalid_encoding_is_reported_when_search_reaches_it() {
    let mut data = vec![b'\n'; BLOCK];
    data.push(0xff);
    let (_file, mut app) = open(&data);
    finish(&mut app);
    app.submit('/', "missing".into());
    app.step().unwrap();
    assert_eq!(app.step().unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn incremental_vertical_scrolling_preserves_order_and_line_contents() {
    let mut text = String::new();
    for line in 1..=200 {
        text.push_str(&format!("line-{line:04}-payload\n"));
    }
    // Leave a trailing line without a newline.
    text.push_str("line-0201-eof");
    let (_file, mut app) = open(text.as_bytes());
    finish(&mut app);
    let height = app.window.height;
    assert_eq!(app.window.top, 1);
    assert_eq!(app.window.rows[0], "line-0001-payload");

    // Step down 25 lines, up 10, down 12, then page down and up across cached bounds.
    for _ in 0..25 {
        press(&mut app, Down);
        finish(&mut app);
    }
    assert_eq!(app.window.top, 26);
    assert_eq!(app.window.rows[0], "line-0026-payload");
    assert_eq!(
        app.window.rows[height - 1],
        format!("line-{:04}-payload", 25 + height)
    );

    for _ in 0..10 {
        press(&mut app, Up);
        finish(&mut app);
    }
    assert_eq!(app.window.top, 16);
    assert_eq!(app.window.rows[0], "line-0016-payload");

    press(&mut app, PageDown);
    finish(&mut app);
    assert_eq!(app.window.top, 16 + height as u64);
    assert_eq!(
        app.window.rows[0],
        format!("line-{:04}-payload", 16 + height)
    );

    press(&mut app, PageUp);
    finish(&mut app);
    assert_eq!(app.window.top, 16);
    assert_eq!(app.window.rows[0], "line-0016-payload");

    // Jump to end and step back up.
    press(&mut app, End);
    finish(&mut app);
    assert_eq!(app.window.rows.last().unwrap(), "line-0201-eof");
    press(&mut app, Up);
    finish(&mut app);
    assert_eq!(
        app.window.rows[0],
        format!("line-{:04}-payload", app.window.top)
    );
}

/// The rows a window shows when nothing is cached.
fn fresh_rows(file: &NamedTempFile, app: &Reader) -> Vec<String> {
    let mut log = Log::open(File::open(file.path()).unwrap(), UTF_8).unwrap();
    let (top, left) = (app.window.top, app.window.left);
    let mut window = Window::new(&log, &app.index, top, left, app.size);
    let mut buffer = vec![0; BLOCK];
    while !window.done() {
        window.step(&mut log, &app.index, &mut buffer).unwrap();
    }
    window.rows
}

#[test]
fn a_jump_back_longer_than_the_window_keeps_every_line() {
    let text: String = (1..=500).map(|n| format!("line {n}\n")).collect();
    let (_file, mut app) = open(text.as_bytes());
    finish(&mut app);
    for code in [PageDown, PageDown, PageDown, Home] {
        press(&mut app, code);
        finish(&mut app);
    }
    for top in 1..60 {
        let expected: Vec<_> = (top..top + 6).map(|n| format!("line {n}")).collect();
        assert_eq!(app.window.rows, expected);
        press(&mut app, Down);
        finish(&mut app);
    }
}

#[test]
fn scrolling_up_does_not_show_the_rest_of_a_long_last_line() {
    // Longer than one block, so that its end is not decoded with its start.
    let text = format!("{}{}", "short\n".repeat(20), "x".repeat(3 * BLOCK));
    let (file, mut app) = open(text.as_bytes());
    finish(&mut app);
    for code in [PageDown, PageDown, PageDown, Up, Up] {
        press(&mut app, code);
        finish(&mut app);
        assert_eq!(app.window.rows, fresh_rows(&file, &app), "{code:?}");
    }
}

#[test]
fn any_order_of_scrolling_shows_what_a_fresh_window_shows() {
    let mut seed = 88_172_645_463_325_252_u64;
    let mut random = move |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % limit as u64) as usize
    };
    for case in 0..20 {
        let mut text = String::new();
        let lines = 1 + random(300);
        for line in 1..=lines {
            text.push_str(&format!("{line} "));
            let longest = if random(12) == 0 { 4000 } else { 90 };
            for _ in 0..random(longest) {
                text.push(['a', '\u{597d}', ' ', '\t', 'z', '\u{e9}'][random(6)]);
            }
            if line < lines || random(2) == 0 {
                text.push_str(if random(5) == 0 { "\r\n" } else { "\n" });
            }
        }
        let (file, mut app) = open(text.as_bytes());
        for step in 0..120 {
            let choices = if random(4) == 0 { 12 } else { 8 };
            let code = [
                Down, Down, Down, Up, Up, Up, PageDown, PageUp, Left, Right, Home, End,
            ][random(choices)];
            press(&mut app, code);
            if random(3) == 0 {
                // The next key arrives before the window is complete.
                app.step().unwrap();
                continue;
            }
            finish(&mut app);
            assert_eq!(
                app.window.rows,
                fresh_rows(&file, &app),
                "case {case}, step {step}, {code:?}"
            );
        }
    }
}

#[test]
fn only_newlines_are_counted_as_line_ends() {
    // Every value right after a newline, at every place in an 8-byte word.
    for shift in 0..8 {
        let mut bytes = vec![b'a'; shift];
        for value in 0..=255 {
            bytes.extend([b'\n', value, value, b'a', b'a']);
        }
        let (_file, mut app) = open(&bytes);
        finish_index(&mut app);
        let newlines = bytes.iter().filter(|&&byte| byte == b'\n').count();
        assert_eq!(app.index.lines, newlines as u64 + 1, "shift {shift}");
    }
}

/// The index reads bytes, so it can finish on data that is not valid text.
fn finish_index(app: &mut Reader) {
    let mut buffer = vec![0; BLOCK];
    while !app.index.done() {
        app.log.index_step(&mut app.index, &mut buffer).unwrap();
    }
}
