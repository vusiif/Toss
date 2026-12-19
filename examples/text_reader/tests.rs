use super::*;
use encoding_rs::UTF_8;
use ratatui::crossterm::event::{KeyCode::*, KeyModifiers};
use std::io::Write;
use tempfile::NamedTempFile;

fn open(bytes: &[u8]) -> (NamedTempFile, Reader) {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    let reader = Reader::open(file.path(), UTF_8, (60, 9)).unwrap();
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
