//! Large log reader regression and measurement tests.
#[path = "text_reader/boundary.rs"]
mod boundary;
#[path = "../src/backend/text_reader/scan.rs"]
pub mod scan;
#[cfg(all(target_os = "linux", feature = "text-reader"))]
#[path = "text_reader/terminal.rs"]
mod terminal;

use encoding_rs::{GB18030, UTF_8};
use scan::{BLOCK, Log, Search};
use std::io::{Cursor, ErrorKind};

#[test]
fn offsets_are_seekable_source_positions_in_each_encoding() {
    let text = "中𠀀\r\n\nthird\nĊlast";
    let (gb, _, errors) = GB18030.encode(text);
    assert!(!errors);
    let le = text.encode_utf16().flat_map(u16::to_le_bytes);
    let be = text.encode_utf16().flat_map(u16::to_be_bytes);
    for (bytes, fallback) in [
        ([b"\xef\xbb\xbf", text.as_bytes()].concat(), UTF_8),
        ([0xff, 0xfe].into_iter().chain(le).collect(), UTF_8),
        ([0xfe, 0xff].into_iter().chain(be).collect(), UTF_8),
        (gb.into_owned(), GB18030),
    ] {
        let mut log = Log::open(Cursor::new(&bytes), fallback).unwrap();
        assert_eq!(log.preview().unwrap(), text);
        let dense = log.index(1).unwrap();
        let sparse = log.index(2).unwrap();
        assert_eq!(dense.lines, 4);
        assert_eq!(sparse.offsets, [dense.offsets[0], dense.offsets[2]]);
        assert_eq!(log.whole_preview().unwrap(), text);
        for (i, &offset) in dense.offsets.iter().enumerate() {
            let tail = &bytes[offset as usize..];
            assert_eq!(
                log.page_at(&sparse, i as u64 + 1).unwrap(),
                text.split_inclusive('\n').skip(i).collect::<String>()
            );
            let encoding = encoding_rs::Encoding::for_bom(&bytes).map_or(fallback, |p| p.0);
            let decoded = encoding
                .decode_without_bom_handling_and_without_replacement(tail)
                .unwrap();
            assert_eq!(
                decoded,
                text.split_inclusive('\n').skip(i).collect::<String>()
            );
        }
    }
}

#[test]
fn preview_is_bounded_and_search_survives_split_characters() {
    let utf8 = format!("{}告警\nend", "x".repeat(BLOCK - 1));
    let utf16 = format!("{}𠀀告警\nend", "x".repeat(BLOCK / 2 - 1));
    let gb = format!("{}𠀀告警\nend", "x".repeat(BLOCK - 2));
    let (gb, _, errors) = GB18030.encode(&gb);
    assert!(!errors);
    let le = utf16.encode_utf16().flat_map(u16::to_le_bytes);
    for (bytes, encoding) in [
        (utf8.into_bytes(), UTF_8),
        ([0xff, 0xfe].into_iter().chain(le).collect(), UTF_8),
        (gb.into_owned(), GB18030),
    ] {
        let mut log = Log::open(Cursor::new(bytes), encoding).unwrap();
        assert_eq!(log.preview().unwrap().len(), 16384);
        let mut search = Search::new("告警");
        log.decode(|s| {
            search.feed(s);
            true
        })
        .unwrap();
        assert_eq!(search.results, [1]);
    }
}

#[test]
fn sparse_seeks_skip_whole_lines_across_blocks() {
    let text = format!(
        "{}{}\r\nneedle\nlast",
        "a\n".repeat(1024),
        "𠀀".repeat(BLOCK)
    );
    let mut log = Log::open(Cursor::new(text), UTF_8).unwrap();
    let index = log.index(1024).unwrap();
    assert_eq!(index.offsets, [0, 2048]);
    assert_eq!(log.page_at(&index, 1026).unwrap(), "needle\nlast");
    assert_eq!(log.page_at(&index, 1027).unwrap(), "last");
    assert_eq!(log.page_at(&index, 1025).unwrap(), "𠀀".repeat(4096));
    assert_eq!(log.page_at(&index, 1).unwrap(), "a\n".repeat(24));
    assert!(log.page_at(&index, 0).is_err());
    assert!(log.page_at(&index, 1028).is_err());
}

#[test]
fn long_gaps_add_line_starts_without_displacing_regular_offsets() {
    let long = "x".repeat(1024 * 1024);
    let mut log = Log::open(Cursor::new(format!("{long}\ny\n{long}\nz\na\nb")), UTF_8).unwrap();
    let index = log.index(4).unwrap();
    assert_eq!(index.locate(0), (0, 0));
    assert_eq!(index.locate(1), (1048577, 0));
    assert_eq!(index.locate(2), (1048577, 1));
    assert_eq!(index.locate(3), (2097156, 0));
    assert_eq!(index.locate(5), (2097158, 1));
    assert_eq!(log.page_at(&index, 4).unwrap(), "z\na\nb");
    assert_eq!(log.page_at(&index, 6).unwrap(), "b");
}

#[test]
fn incremental_search_and_result_limit_match_line_semantics() {
    let mut search = Search::new("告警");
    for s in ["告", "警告警\r", "\n告\n", "警\n告", "警"] {
        search.feed(s);
    }
    assert_eq!(search.results, [1, 4]);
    search.feed(&"\n告警".repeat(5000));
    assert_eq!(search.count, 5002);
    assert_eq!(search.results.len(), 4096);
}

#[test]
fn cancellation_and_preview_do_not_decode_the_remaining_file() {
    let mut bytes = vec![b'\n'; BLOCK];
    bytes.push(0xe4);
    let mut log = Log::open(Cursor::new(bytes), UTF_8).unwrap();
    assert_eq!(log.preview().unwrap(), "\n".repeat(24));
    let mut visited = 0;
    log.decode(|s| {
        visited += s.len();
        false
    })
    .unwrap();
    assert_eq!(visited, BLOCK);
    assert_eq!(
        log.decode(|_| true).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
}

#[test]
fn empty_files_trailing_lf_and_malformed_input() {
    for (bytes, lines) in [
        (b"".as_slice(), 0),
        (b"\xff\xfe", 0),
        (b"\n", 1),
        (b"x\n\n", 2),
        (b"x\nz", 2),
    ] {
        let mut log = Log::open(Cursor::new(bytes), UTF_8).unwrap();
        assert_eq!(log.index(1).unwrap().lines, lines);
    }
    for (bytes, encoding) in [
        (b"\xff\xfeX".as_slice(), UTF_8),
        (b"\x81", GB18030),
        (b"\xf0\x90", UTF_8),
    ] {
        let mut log = Log::open(Cursor::new(bytes), encoding).unwrap();
        assert_eq!(log.preview().unwrap_err().kind(), ErrorKind::InvalidData);
    }
}

/// Run one phase per release test process so the OS peak belongs to that phase.
#[test]
#[ignore = "manual memory probe, see TESTING.md"]
fn measure_log() {
    use std::{env, fs::File, time::Instant};
    let Some(path) = env::var_os("TOSS_PROBE_FILE") else {
        return;
    };
    let fallback = if env::var_os("TOSS_PROBE_GB18030").is_some() {
        GB18030
    } else {
        UTF_8
    };
    let phase = env::var("TOSS_PROBE_PHASE").unwrap();
    let start = Instant::now();
    let mut log = Log::open(File::open(path).unwrap(), fallback).unwrap();
    let (count, retained) = match phase.as_str() {
        "whole" | "preview" => {
            let page = if phase == "whole" {
                log.whole_preview()
            } else {
                log.preview()
            }
            .unwrap();
            (page.len() as u64, page.capacity())
        }
        "dense" | "sparse" => {
            let stride = if phase == "dense" { 1 } else { 1024 };
            let index = log.index(stride).unwrap();
            (index.lines, index.capacity_bytes())
        }
        "jump" => {
            let index = log.index(1024).unwrap();
            let begin = Instant::now();
            let mut read = 0;
            for step in 1u128..=32 {
                let line = (u128::from(index.lines) * step).div_ceil(32) as u64;
                if line != 0 {
                    read += log.page_at(&index, line).unwrap().len();
                }
            }
            println!("jumps {}", begin.elapsed().as_micros());
            (read as u64, index.capacity_bytes())
        }
        "search" => {
            let mut search = Search::new("告警");
            log.decode(|s| {
                search.feed(s);
                true
            })
            .unwrap();
            (
                search.count,
                search.results.capacity() * 8 + search.columns.capacity() * size_of::<usize>(),
            )
        }
        _ => panic!("unknown phase"),
    };
    println!(
        "probe {phase} {count} {retained} {}",
        start.elapsed().as_micros()
    );
}
