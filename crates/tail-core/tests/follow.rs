//! End-to-end behavior of file following on the real file system.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use tail_core::{Engine, FilterSpec, LineFilter, LogSource, MatchOptions, Matcher, ProcessFeed, ResetReason, SourceOptions, Status};

fn fast_opts() -> SourceOptions {
    SourceOptions { poll_interval: Duration::from_millis(20), identity_interval: Duration::from_millis(50), ..Default::default() }
}

fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < Duration::from_secs(10), "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn lines(s: &LogSource) -> Vec<String> {
    let n = s.snapshot().line_count;
    s.read_lines(0, n as usize).iter().map(|l| l.to_string()).collect()
}

/// Opens like a typical logger: shares read/write/delete so rotation can happen.
fn writer(p: &Path) -> fs::File {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(7);
    }
    o.open(p).unwrap()
}

#[test]
fn follows_appends_while_writer_keeps_handle_open() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("app.log");
    let mut w = writer(&p);
    writeln!(w, "one").unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("first line", || s.snapshot().line_count == 1);
    write!(w, "two\nthr").unwrap();
    wait_for("partial line", || s.snapshot().line_count == 3);
    assert_eq!(lines(&s), ["one", "two", "thr"]);
    writeln!(w, "ee").unwrap();
    wait_for("partial completes", || s.snapshot().complete_lines == 3);
    assert_eq!(lines(&s), ["one", "two", "three"]);
    assert_eq!(s.snapshot().status, Status::Live);
}

#[test]
fn many_lines_cross_blocks_and_cache() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("big.log");
    let mut w = writer(&p);
    for i in 0..10_000 {
        writeln!(w, "line {i:05}\r").unwrap();
    }
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("indexed", || s.snapshot().line_count == 10_000);
    let got = s.read_lines(4990, 20);
    assert_eq!(got.len(), 20);
    assert_eq!(&*got[0], "line 04990");
    assert_eq!(&*got[19], "line 05009");
    // Same range again comes from the cache and must be identical.
    assert_eq!(s.read_lines(4990, 20), got);
    assert!(s.index_heap_bytes() < 64 * 1024);
}

#[test]
fn detects_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.log");
    fs::write(&p, "a\nb\nc\n").unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("3 lines", || s.snapshot().line_count == 3);
    let epoch = s.snapshot().reset_epoch;
    // Truncate in place (same file identity), then write new content.
    let f = OpenOptions::new().write(true).open(&p).unwrap();
    f.set_len(0).unwrap();
    drop(f);
    wait_for("reset", || s.snapshot().reset_epoch > epoch);
    assert_eq!(s.snapshot().last_reset, ResetReason::Truncated);
    fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"x\n").unwrap();
    wait_for("new content", || lines(&s) == ["x"]);
}

#[test]
fn follows_rotation_by_rename() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("r.log");
    let mut w = writer(&p);
    writeln!(w, "old").unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("old", || lines(&s) == ["old"]);
    // Rename while the writer still has it open (allowed thanks to FILE_SHARE_DELETE).
    fs::rename(&p, dir.path().join("r.log.1")).unwrap();
    writeln!(w, "late write to rotated file").unwrap();
    drop(w);
    wait_for("missing", || matches!(s.snapshot().status, Status::Missing(_)));
    let mut w2 = writer(&p);
    writeln!(w2, "new").unwrap();
    wait_for("rotated", || s.snapshot().last_reset == ResetReason::Rotated);
    wait_for("new content", || lines(&s) == ["new"]);
    assert_eq!(s.snapshot().status, Status::Live);
}

#[test]
fn rotating_source_follows_the_last_name_matching_the_pattern() {
    let dir = tempfile::tempdir().unwrap();
    let eng = Engine::new();
    let s = eng.open_rotating(dir.path(), "catalina.*.log", fast_opts());
    // Nothing matches yet: waits.
    wait_for("waiting", || matches!(s.snapshot().status, Status::Missing(_)));
    assert_eq!(s.current_file(), None);
    fs::write(dir.path().join("catalina.2026-11-17.log"), "day 17
").unwrap();
    wait_for("first file", || lines(&s) == ["day 17"]);
    assert_eq!(s.current_file(), Some(dir.path().join("catalina.2026-11-17.log")));
    assert_eq!(s.snapshot().status, Status::Live);
    // Files that do not match, or sort earlier, are ignored.
    fs::write(dir.path().join("catalina.out"), "other
").unwrap();
    fs::write(dir.path().join("catalina.2026-11-16.log"), "older
").unwrap();
    let mut w = writer(&dir.path().join("catalina.2026-11-17.log"));
    writeln!(w, "more 17").unwrap();
    wait_for("appended", || lines(&s) == ["day 17", "more 17"]);
    let epoch = s.snapshot().reset_epoch;
    // A later name appears (midnight, or while the PC slept): the tab switches and starts over.
    fs::write(dir.path().join("catalina.2026-11-18.log"), "day 18
").unwrap();
    wait_for("switched", || lines(&s) == ["day 18"]);
    let snap = s.snapshot();
    assert_eq!(snap.last_reset, ResetReason::Rotated);
    assert!(snap.reset_epoch > epoch);
    assert_eq!(s.current_file(), Some(dir.path().join("catalina.2026-11-18.log")));
    // Writes to yesterday's file no longer show.
    writeln!(w, "late 17").unwrap();
    let mut w18 = writer(&dir.path().join("catalina.2026-11-18.log"));
    writeln!(w18, "more 18").unwrap();
    wait_for("follows the new file", || lines(&s) == ["day 18", "more 18"]);
}

#[test]
fn rotating_source_orders_numbers_naturally() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("app.9.log"), "nine
").unwrap();
    fs::write(dir.path().join("app.10.log"), "ten
").unwrap();
    let eng = Engine::new();
    let s = eng.open_rotating(dir.path(), "app.*.log", fast_opts());
    wait_for("ten", || lines(&s) == ["ten"]);
}

#[test]
fn waits_for_file_that_does_not_exist_yet() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("later.log");
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("missing", || matches!(s.snapshot().status, Status::Missing(_)));
    fs::write(&p, "hello\n").unwrap();
    wait_for("appears", || lines(&s) == ["hello"]);
}

#[test]
fn deleted_file_does_not_block_writer_recreation() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("d.log");
    fs::write(&p, "1\n").unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("1", || lines(&s) == ["1"]);
    // While we hold the file open, the writer must be able to delete and recreate it.
    fs::remove_file(&p).unwrap();
    fs::write(&p, "2\n").unwrap();
    wait_for("recreated", || lines(&s) == ["2"]);
}

#[test]
fn utf16_with_bom() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("u16.log");
    let mut b = vec![0xFF, 0xFE];
    for u in "première\r\nzweite ✓\r\n".encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    fs::write(&p, &b).unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("2 lines", || s.snapshot().line_count == 2);
    assert_eq!(lines(&s), ["première", "zweite ✓"]);
    assert_eq!(s.snapshot().encoding.name(), "utf-16le");
}

#[test]
fn initial_tail_limit_skips_to_a_line_start() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("lim.log");
    let mut text = String::new();
    for i in 0..1000 {
        text.push_str(&format!("row {i:04}\n"));
    }
    fs::write(&p, &text).unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, SourceOptions { initial_tail_bytes: Some(95), ..fast_opts() });
    wait_for("indexed", || s.snapshot().indexing.is_none() && s.snapshot().line_count > 0);
    let l = lines(&s);
    assert!(s.snapshot().partial_start);
    assert_eq!(l.last().unwrap(), "row 0999");
    assert!(l.len() <= 10, "{l:?}");
    assert!(l[0].starts_with("row "), "first line must be whole: {:?}", l[0]);
}

#[test]
fn long_lines_are_cut_for_display() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("long.log");
    fs::write(&p, format!("{}\nshort\n", "x".repeat(100_000))).unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, SourceOptions { max_line_bytes: 1000, ..fast_opts() });
    wait_for("2 lines", || s.snapshot().line_count == 2);
    let l = lines(&s);
    assert!(l[0].starts_with(&"x".repeat(1000)));
    assert!(l[0].contains("99000 more bytes"), "{}", &l[0][1000..]);
    assert_eq!(l[1], "short");
}

#[test]
fn ansi_codes_are_stripped() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("c.log");
    fs::write(&p, "\x1b[32mINFO\x1b[0m ready\n").unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, fast_opts());
    wait_for("1", || lines(&s) == ["INFO ready"]);
}

#[test]
fn stream_spool_compacts_and_keeps_newest() {
    let eng = Engine::new();
    let w = eng.open_stream("test stream", SourceOptions { spool_cap_bytes: 64 * 1024, ..fast_opts() }).unwrap();
    let s = w.source().clone();
    let spool = s.path().unwrap().to_path_buf();
    for i in 0..20_000 {
        w.append(format!("event {i:06}\n").as_bytes()).unwrap();
    }
    let snap = s.snapshot();
    assert!(snap.dropped_lines > 0, "compaction should have dropped lines");
    assert!(snap.bytes <= 64 * 1024, "spool stays under cap: {}", snap.bytes);
    let l = lines(&s);
    assert_eq!(l.last().unwrap(), "event 019999");
    // Absolute numbering: dropped + relative index gives the original line number.
    let first_no: u64 = l[0]["event ".len()..].parse().unwrap();
    assert_eq!(first_no, snap.dropped_lines);
    drop(w);
    drop(s);
    assert!(!spool.exists(), "spool removed when the source goes away");
}

#[test]
fn stream_reset_sequence_clears_and_names_the_new_file() {
    let eng = Engine::new();
    let w = eng.open_stream("rotating", SourceOptions { strip_ansi: false, ..fast_opts() }).unwrap();
    w.enable_controls("t0k");
    let s = w.source().clone();
    w.append(b"old 1\nold 2\n").unwrap();
    wait_for("old", || lines(&s) == ["old 1", "old 2"]);
    let epoch = s.snapshot().reset_epoch;
    // The sequence is cut across two writes, with text before and after it.
    w.append(b"old 3\n\x1b]tailpane;t0k;re").unwrap();
    w.append(b"set;catalina.2026-11-19.log\x07\nnew 1\n").unwrap();
    wait_for("reset", || s.snapshot().reset_epoch > epoch);
    wait_for("new content", || lines(&s).len() == 2);
    let l = lines(&s);
    assert!(l[0].starts_with("── ") && l[0].ends_with(" now catalina.2026-11-19.log ──"), "{l:?}");
    assert_eq!(l[1], "new 1");
    assert_eq!(s.snapshot().last_reset, ResetReason::Rotated);
    // Something that only looks like the start of a sequence is kept as text.
    w.append(b"a \x1b]tail").unwrap();
    w.append(b"x b\n").unwrap();
    wait_for("text kept", || lines(&s).len() == 3);
    assert_eq!(lines(&s)[2].as_str(), "a \u{1b}]tailx b");
    // Unknown commands are dropped; text goes on.
    w.append(b"\x1b]tailpane;t0k;other\x07\nnew 2\n").unwrap();
    wait_for("new 2", || lines(&s).last().map(String::as_str) == Some("new 2"));
}

#[test]
fn reset_sequence_needs_the_stream_token() {
    let eng = Engine::new();
    let w = eng.open_stream("plain", SourceOptions { strip_ansi: false, ..fast_opts() }).unwrap();
    let s = w.source().clone();
    let epoch = s.snapshot().reset_epoch;
    // A stream without a token (a local command, tail -F) shows it as text.
    w.append(b"one\n\x1b]tailpane;reset;x\x07\ntwo\n").unwrap();
    wait_for("two", || lines(&s).last().map(String::as_str) == Some("two"));
    assert_eq!(lines(&s).len(), 3);
    // With a token, a sequence with another token is text too.
    w.enable_controls("abc");
    w.append(b"\x1b]tailpane;zzz;reset;y\x07\nthree\n").unwrap();
    wait_for("three", || lines(&s).last().map(String::as_str) == Some("three"));
    assert_eq!(lines(&s).len(), 5);
    assert_eq!(s.snapshot().reset_epoch, epoch, "nothing was cleared");
}

#[test]
fn local_command_stream() {
    let eng = Engine::new();
    let w = eng.open_stream("cmd", fast_opts()).unwrap();
    let s = w.source().clone();
    let _feed = ProcessFeed::spawn(w, "echo alpha& echo beta 1>&2& exit /b 3").unwrap();
    wait_for("ended", || matches!(s.snapshot().status, Status::Ended(_)));
    let l = lines(&s);
    assert!(l.contains(&"alpha".to_string()), "{l:?}");
    assert!(l.iter().any(|x| x.trim() == "beta"), "{l:?}");
    assert!(l.last().unwrap().contains("exited with code 3"), "{l:?}");
}

#[test]
fn filter_tracks_growth_and_find_wraps() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("f.log");
    let mut w = writer(&p);
    for i in 0..300 {
        writeln!(w, "{} item {i}", if i % 3 == 0 { "ERROR" } else { "info" }).unwrap();
    }
    let eng = Engine::new();
    let s: Arc<LogSource> = eng.open_file(&p, fast_opts());
    wait_for("indexed", || s.snapshot().line_count == 300);
    let spec = FilterSpec { include: vec![Matcher::new("error", MatchOptions::default()).unwrap()], exclude: vec![Matcher::new("item 3$", MatchOptions { regex: true, ..Default::default() }).unwrap()] };
    let f = LineFilter::start(s.clone(), spec);
    wait_for("filtered", || f.evaluated() == 300);
    assert_eq!(f.len(), 99); // 100 errors minus "item 3"
    writeln!(w, "ERROR late").unwrap();
    wait_for("late match", || f.len() == 100);
    assert_eq!(f.rows(99, 1), vec![300]);

    let m = Matcher::new("item 150", MatchOptions::default()).unwrap();
    let no = AtomicBool::new(false);
    assert_eq!(tail_core::search::find(&s, &m, None, Some(10), true, &no), Some(150));
    assert_eq!(tail_core::search::find(&s, &m, None, Some(200), true, &no), Some(150), "wraps");
    assert_eq!(tail_core::search::find(&s, &m, None, Some(200), false, &no), Some(150));

    // With "Shorten lines" rules, find matches the shown text: here "item "
    // is shown as "#", so "item 150" is gone and "#150" is there.
    let (short, errors) = tail_core::Shortener::new([("item ", "#")]);
    assert!(errors.is_empty());
    assert_eq!(tail_core::search::find(&s, &m, Some(&short), Some(10), true, &no), None);
    let shown = Matcher::new("#150", MatchOptions::default()).unwrap();
    assert_eq!(tail_core::search::find(&s, &shown, Some(&short), Some(10), true, &no), Some(150));
    assert_eq!(tail_core::search::find(&s, &shown, Some(&short), Some(200), false, &no), Some(150));
    assert_eq!(tail_core::search::find(&s, &shown, None, Some(10), true, &no), None);
}

#[test]
fn closing_a_command_tab_ends_the_whole_process_tree() {
    // `ping` is started by cmd.exe and keeps the output pipes open. If only
    // cmd.exe were killed, the stream would never end.
    let eng = Engine::new();
    let w = eng.open_stream("cmd", fast_opts()).unwrap();
    let s = w.source().clone();
    let feed = ProcessFeed::spawn(w, "ping -n 60 127.0.0.1").unwrap();
    wait_for("first output", || s.snapshot().line_count >= 2);
    let t = Instant::now();
    drop(feed);
    wait_for("ended after kill", || matches!(s.snapshot().status, Status::Ended(_)));
    assert!(t.elapsed() < Duration::from_secs(5), "kill took {:?}", t.elapsed());
}

#[test]
fn legacy_encoding_search_matches_non_ascii_text() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("w1252.log");
    // "Fehler: Überlauf" in windows-1252 (Ü = 0xDC), then an ASCII line.
    let mut bytes = b"Fehler: \xDCberlauf\nok line\n".to_vec();
    bytes.truncate(bytes.len());
    std::fs::write(&p, &bytes).unwrap();
    let eng = Engine::new();
    let s = eng.open_file(&p, SourceOptions { encoding: tail_core::TextEncoding::from_name("windows-1252"), ..fast_opts() });
    wait_for("indexed", || s.snapshot().line_count == 2);
    let m = Matcher::new("überlauf", MatchOptions::default()).unwrap();
    let no = AtomicBool::new(false);
    assert_eq!(tail_core::search::find(&s, &m, None, None, true, &no), Some(0));
    let f = LineFilter::start(s.clone(), FilterSpec { include: vec![m], exclude: vec![] });
    wait_for("filtered", || f.evaluated() == 2);
    assert_eq!(f.rows(0, 10), vec![0]);
}

#[test]
fn stream_encoding_is_detected_from_first_output_and_kept_after_compaction() {
    let eng = Engine::new();
    let w = eng.open_stream("utf16 tool", SourceOptions { spool_cap_bytes: 8 * 1024, ..fast_opts() }).unwrap();
    let s = w.source().clone();
    let enc = |t: &str| -> Vec<u8> { t.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
    let mut first = vec![0xFF, 0xFE];
    first.extend(enc("héllo\n"));
    w.append(&first).unwrap();
    assert_eq!(s.snapshot().encoding.name(), "utf-16le");
    for i in 0..1000 {
        w.append(&enc(&format!("line {i:04}\n"))).unwrap();
    }
    let snap = s.snapshot();
    assert!(snap.dropped_lines > 0, "compacted: {snap:?}");
    assert_eq!(snap.encoding.name(), "utf-16le", "encoding kept after compaction");
    let n = snap.line_count;
    assert_eq!(&*s.read_lines(n - 1, 1)[0], "line 0999");
}

#[test]
fn spool_cleanup_skips_spools_that_are_open() {
    let dir = std::env::temp_dir().join("tailpane-spool");
    std::fs::create_dir_all(&dir).unwrap();
    // A spool from "another process" that is still open.
    let live = dir.join("999999-1.spool");
    let mut o = OpenOptions::new();
    o.write(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(7);
    }
    let held = o.open(&live).unwrap();
    let stale = dir.join("999999-2.spool");
    std::fs::write(&stale, b"x").unwrap();
    let _eng = Engine::new(); // runs the cleanup
    assert!(live.exists(), "open spool kept");
    assert!(!stale.exists(), "unused spool removed");
    drop(held);
    let _ = std::fs::remove_file(&live);
}
