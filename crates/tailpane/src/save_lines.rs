//! Writing lines of a log view to a file ("Save selection to file…",
//! "Save shown lines to file…") or to clipboard text (Copy). The lines are
//! chosen on the UI thread and read on a background thread, a block at a
//! time, so a large log neither freezes the window nor (when saving) is held
//! in memory.

use std::fs::File;
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tail_core::LogSource;

use crate::highlight;
use crate::selection::Selection;

/// Lines read from the source in one go.
const BLOCK: usize = 4096;

/// Which source lines to write, in order.
pub enum Rows {
    /// Lines `start..end`.
    Range(u64, u64),
    /// These lines (the matches of a filter), ascending.
    List(Vec<u64>),
}

pub struct SaveJob {
    pub source: Arc<LogSource>,
    pub rows: Rows,
    /// The source's `reset_epoch` and `dropped_lines` the line numbers refer to.
    pub epoch: u64,
    pub dropped: u64,
    /// A text selection and the tab width: only the selected columns of each
    /// line's displayed text are written (as Copy does). `None` = whole lines.
    pub cut: Option<(Selection, usize)>,
    /// The pane's "Shorten lines" rules: lines are written as the pane shows them.
    pub shorten: Option<Arc<tail_core::Shortener>>,
}

impl SaveJob {
    pub fn is_empty(&self) -> bool {
        match &self.rows {
            Rows::Range(a, b) => a >= b,
            Rows::List(l) => l.is_empty(),
        }
    }

    /// Runs of consecutive lines `(first, count)`, at most [`BLOCK`] long.
    fn runs(&self) -> Vec<(u64, usize)> {
        let mut out = Vec::new();
        match &self.rows {
            Rows::Range(a, b) => {
                let mut at = *a;
                while at < *b {
                    let n = ((*b - at) as usize).min(BLOCK);
                    out.push((at, n));
                    at += n as u64;
                }
            }
            Rows::List(lines) => {
                for &l in lines {
                    match out.last_mut() {
                        Some((first, n)) if *first + *n as u64 == l && *n < BLOCK => *n += 1,
                        _ => out.push((l, 1)),
                    }
                }
            }
        }
        out
    }

    /// Writes the lines to `path` as UTF-8, each followed by CR LF. Returns
    /// the number of lines written.
    pub fn write(&self, path: &Path) -> io::Result<u64> {
        if self.source.current_file().is_some_and(|f| same_file(&f, path)) {
            return Err(io::Error::other("that is the log itself; choose another file"));
        }
        let mut out = BufWriter::with_capacity(1 << 16, File::create(path)?);
        let written = self.emit(&mut out, &|| false)?;
        out.flush()?;
        Ok(written)
    }

    /// The lines as clipboard text: joined by CR LF, no line end after the last.
    /// Stops with an `Interrupted` error as soon as `cancelled` returns true
    /// (checked between blocks), so a copy nobody wants any more frees its text.
    /// Calls `on_text` once, at the first character that is not a line break.
    pub fn text(&self, cancelled: &dyn Fn() -> bool, on_text: &dyn Fn()) -> io::Result<String> {
        let mut out = TextBuf { buf: Vec::new(), on_text: Some(on_text) };
        self.emit(&mut out, cancelled)?;
        let mut buf = out.buf;
        if buf.ends_with(b"\r\n") {
            buf.truncate(buf.len() - 2);
        }
        String::from_utf8(buf).map_err(io::Error::other)
    }

    /// Writes each line followed by CR LF to `out`; returns the line count.
    fn emit(&self, out: &mut impl io::Write, cancelled: &dyn Fn() -> bool) -> io::Result<u64> {
        let mut written = 0u64;
        for (first, count) in self.runs() {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let snap = self.source.snapshot();
            if snap.reset_epoch != self.epoch {
                out.flush()?;
                return Err(io::Error::other(format!("the log started over while saving; only {written} lines were written")));
            }
            // A stream may have dropped its oldest lines since the lines were
            // chosen: the remaining ones moved up by that many.
            let shift = snap.dropped_lines.saturating_sub(self.dropped);
            let skip = shift.saturating_sub(first).min(count as u64);
            let (first, count) = (first + skip, count - skip as usize);
            if count == 0 {
                continue;
            }
            for (i, text) in self.source.read_lines(first - shift, count).iter().enumerate() {
                let text = match &self.shorten {
                    Some(s) => s.apply(text),
                    None => std::borrow::Cow::Borrowed(text.as_ref()),
                };
                match &self.cut {
                    None => out.write_all(text.as_bytes())?,
                    Some((sel, tab)) => match sel.extract(first + i as u64, &highlight::expand(&text, *tab)) {
                        Some(piece) => out.write_all(piece.as_bytes())?,
                        None => continue,
                    },
                }
                out.write_all(b"\r\n")?;
                written += 1;
            }
        }
        Ok(written)
    }
}

/// Collects clipboard text, telling `on_text` when the first character that
/// is not a line break arrives.
struct TextBuf<'a> {
    buf: Vec<u8>,
    on_text: Option<&'a dyn Fn()>,
}

impl io::Write for TextBuf<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.iter().any(|b| !matches!(b, b'\r' | b'\n'))
            && let Some(on_text) = self.on_text.take()
        {
            on_text();
        }
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// File name offered in the save dialog for a log called `name`:
/// `app.log` → `app-lines.log`, `ssh web1: tail -f x` → `ssh web1_ tail -f x-lines.log`.
pub fn suggested_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_end_matches('.');
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) => (s, e),
        _ => (clean, "log"),
    };
    let stem: String = stem.chars().take(80).collect();
    let stem = stem.trim();
    if stem.is_empty() { format!("lines.{ext}") } else { format!("{stem}-lines.{ext}") }
}

/// Folder the save dialog opens in: the one used last in this run, else Documents.
pub fn start_dir() -> PathBuf {
    if let Some(d) = LAST_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|d| d.is_dir()) {
        return d;
    }
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Documents")).filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir)
}

pub fn remember_dir(file: &Path) {
    if let Some(d) = file.parent() {
        *LAST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(d.to_path_buf());
    }
}

static LAST_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    use tail_core::{Engine, SourceOptions};

    use super::{Rows, SaveJob, suggested_name};
    use crate::selection::{Pos, Selection};

    fn source(lines: usize) -> (tempfile::TempDir, Engine, std::sync::Arc<tail_core::LogSource>) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("app.log");
        let mut f = std::fs::File::create(&p).unwrap();
        for i in 0..lines {
            writeln!(f, "line {i}\tend").unwrap();
        }
        drop(f);
        let eng = Engine::new();
        let s = eng.open_file(&p, SourceOptions::default());
        let t = Instant::now();
        while s.snapshot().line_count != lines as u64 || s.snapshot().indexing.is_some() {
            assert!(t.elapsed() < Duration::from_secs(10), "file not indexed");
            std::thread::sleep(Duration::from_millis(10));
        }
        (dir, eng, s)
    }

    fn job(s: &std::sync::Arc<tail_core::LogSource>, rows: Rows, cut: Option<(Selection, usize)>) -> SaveJob {
        let snap = s.snapshot();
        SaveJob { source: s.clone(), rows, epoch: snap.reset_epoch, dropped: snap.dropped_lines, cut, shorten: None }
    }

    #[test]
    fn writes_a_range_across_blocks() {
        let (dir, _eng, s) = source(10_000);
        let out = dir.path().join("out.txt");
        assert_eq!(job(&s, Rows::Range(2, 9_999), None).write(&out).unwrap(), 9_997);
        let text = std::fs::read_to_string(&out).unwrap();
        let got: Vec<&str> = text.split_terminator("\r\n").collect();
        assert_eq!(got.len(), 9_997);
        assert_eq!(got[0], "line 2\tend");
        assert_eq!(got[9_996], "line 9998\tend");
        assert!(text.ends_with("\r\n"));
    }

    #[test]
    fn writes_lines_as_the_pane_shows_them() {
        let (dir, _eng, s) = source(20);
        let out = dir.path().join("out.txt");
        // Shorten rule: "line 7<TAB>end" is shown as "7<TAB>end"; only lines 10.. keep "line".
        let (rules, errors) = tail_core::Shortener::new([(r"^line (\d)\t", "$1\t")]);
        assert!(errors.is_empty());
        let mut j = job(&s, Rows::Range(8, 11), None);
        j.shorten = Some(std::sync::Arc::new(rules));
        assert_eq!(j.write(&out).unwrap(), 3);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "8\tend\r\n9\tend\r\nline 10\tend\r\n");
        // A text selection cuts the shown text (tab expanded to column 4).
        j.cut = Some((Selection::Text { anchor: Pos { line: 8, col: 0 }, head: Pos { line: 8, col: 5 }, rect: false }, 4));
        j.rows = Rows::Range(8, 9);
        assert_eq!(j.write(&out).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "8   e\r\n");
    }

    #[test]
    fn writes_listed_lines_only() {
        let (dir, _eng, s) = source(6_000);
        let out = dir.path().join("out.txt");
        assert_eq!(job(&s, Rows::List(vec![0, 1, 2, 7, 5_000, 5_001]), None).write(&out).unwrap(), 6);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "line 0\tend\r\nline 1\tend\r\nline 2\tend\r\nline 7\tend\r\nline 5000\tend\r\nline 5001\tend\r\n");
    }

    #[test]
    fn text_selection_writes_the_selected_columns() {
        let (dir, _eng, s) = source(5);
        let out = dir.path().join("out.txt");
        let sel = Selection::Text { anchor: Pos { line: 1, col: 5 }, head: Pos { line: 3, col: 4 }, rect: false };
        assert_eq!(job(&s, Rows::Range(1, 4), Some((sel, 4))).write(&out).unwrap(), 3);
        // Tabs are expanded as displayed ("line 2" + 2 spaces to the next stop).
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "1  end\r\nline 2  end\r\nline\r\n");
    }

    #[test]
    fn clipboard_text_has_no_line_end_after_the_last_line() {
        let (_dir, _eng, s) = source(5);
        assert_eq!(job(&s, Rows::Range(1, 4), None).text(&|| false, &|| ()).unwrap(), "line 1\tend\r\nline 2\tend\r\nline 3\tend");
        let sel = Selection::Text { anchor: Pos { line: 1, col: 5 }, head: Pos { line: 3, col: 4 }, rect: false };
        assert_eq!(job(&s, Rows::Range(1, 4), Some((sel, 4))).text(&|| false, &|| ()).unwrap(), "1  end\r\nline 2  end\r\nline");
        // A rectangle past the line ends: one empty piece per line.
        let rect = Selection::Text { anchor: Pos { line: 0, col: 50 }, head: Pos { line: 1, col: 60 }, rect: true };
        assert_eq!(job(&s, Rows::Range(0, 2), Some((rect, 4))).text(&|| false, &|| ()).unwrap(), "\r\n");
        assert_eq!(job(&s, Rows::List(vec![]), None).text(&|| false, &|| ()).unwrap(), "");
        // Only a selection with text in it reports text.
        let found = std::cell::Cell::new(0);
        job(&s, Rows::Range(0, 2), Some((rect, 4))).text(&|| false, &|| found.set(found.get() + 1)).unwrap();
        assert_eq!(found.get(), 0);
        job(&s, Rows::Range(1, 4), None).text(&|| false, &|| found.set(found.get() + 1)).unwrap();
        assert_eq!(found.get(), 1);
    }

    #[test]
    fn clipboard_text_stops_when_cancelled() {
        let (_dir, _eng, s) = source(10_000);
        // Cancelled after the first block (4096 lines) was read.
        let blocks = std::cell::Cell::new(0);
        let cancelled = || {
            blocks.set(blocks.get() + 1);
            blocks.get() > 1
        };
        let err = job(&s, Rows::Range(0, 10_000), None).text(&cancelled, &|| ()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
        assert_eq!(blocks.get(), 2);
    }

    #[test]
    fn refuses_to_overwrite_the_log_and_stops_when_it_starts_over() {
        let (dir, _eng, s) = source(3);
        assert!(job(&s, Rows::Range(0, 3), None).write(&dir.path().join("app.log")).is_err());
        assert_eq!(std::fs::read_to_string(dir.path().join("app.log")).unwrap().lines().count(), 3);
        let mut j = job(&s, Rows::Range(0, 3), None);
        j.epoch += 1;
        assert!(j.write(&dir.path().join("out.txt")).is_err());
    }

    #[test]
    fn suggested_names() {
        assert_eq!(suggested_name("app.log"), "app-lines.log");
        assert_eq!(suggested_name("catalina.2026-11-18.log"), "catalina.2026-11-18-lines.log");
        assert_eq!(suggested_name("ssh web1: tail -f /var/log/x"), "ssh web1_ tail -f _var_log_x-lines.log");
        assert_eq!(suggested_name("catalina.*.log"), "catalina._-lines.log");
        assert_eq!(suggested_name(""), "lines.log");
    }
}
