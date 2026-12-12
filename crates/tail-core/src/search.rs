//! Find and include/exclude filtering over a source, without decoding
//! every line when the encoding is ASCII-compatible.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use parking_lot::RwLock;

use crate::encoding::TextEncoding;
use crate::shorten::Shortener;
use crate::source::LogSource;

/// Longest line prefix searched.
const SEARCH_LINE_CAP: usize = 1 << 20;

#[derive(Clone, Debug)]
pub struct Matcher {
    text: regex::Regex,
    bytes: regex::bytes::Regex,
    pub pattern: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MatchOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

impl Matcher {
    pub fn new(pattern: &str, o: MatchOptions) -> Result<Matcher, regex::Error> {
        let mut p = if o.regex { pattern.to_string() } else { regex::escape(pattern) };
        if o.whole_word {
            p = format!(r"\b(?:{p})\b");
        }
        let build_t = regex::RegexBuilder::new(&p).case_insensitive(!o.case_sensitive).size_limit(32 << 20).build()?;
        let build_b = regex::bytes::RegexBuilder::new(&p).case_insensitive(!o.case_sensitive).size_limit(32 << 20).build()?;
        Ok(Matcher { text: build_t, bytes: build_b, pattern: pattern.to_string() })
    }

    pub fn is_match(&self, s: &str) -> bool {
        self.text.is_match(s)
    }

    /// Byte ranges of the non-empty matches in `s` that start before byte `before` (for
    /// highlighting). A match may end past `before`. The cutoff comes ahead of the empty-match
    /// filter so a pattern that matches the empty string does not walk the rest of a long line.
    pub fn find_ranges<'a>(&'a self, s: &'a str, before: usize) -> impl Iterator<Item = (usize, usize)> + 'a {
        self.text.find_iter(s).take_while(move |m| m.start() < before).filter(|m| m.start() < m.end()).map(|m| (m.start(), m.end()))
    }

    pub fn is_match_raw(&self, enc: TextEncoding, raw: &[u8]) -> bool {
        // The bytes regex matches UTF-8. Other encodings (even ASCII-compatible
        // ones like windows-1252 or Shift_JIS) are decoded first, otherwise
        // non-ASCII patterns never match and trail bytes can match falsely.
        if enc == TextEncoding::Utf8 { self.bytes.is_match(raw) } else { self.text.is_match(&enc.decode(raw)) }
    }
}

/// Finds the next line matching `m`, starting after (`forward`) or before
/// `from`, wrapping around once. Returns the line number. With `shorten`,
/// a line matches by its shown (shortened) text, which costs decoding and
/// rewriting every scanned line.
pub fn find(src: &LogSource, m: &Matcher, shorten: Option<&Shortener>, from: Option<u64>, forward: bool, cancel: &AtomicBool) -> Option<u64> {
    // A stream may drop old lines while we scan; then numbers shift and the
    // scan is repeated (a few times at most).
    for _ in 0..3 {
        let generation = src.content_gen();
        let r = find_once(src, m, shorten, from, forward, cancel);
        if src.content_gen() == generation {
            return r;
        }
    }
    None
}

fn find_once(src: &LogSource, m: &Matcher, shorten: Option<&Shortener>, from: Option<u64>, forward: bool, cancel: &AtomicBool) -> Option<u64> {
    let total = src.snapshot().line_count;
    if total == 0 {
        return None;
    }
    let enc = src.encoding();
    let shorten = shorten.filter(|s| !s.is_empty());
    let is_match = |raw: &[u8]| match shorten {
        Some(s) => m.is_match(&s.apply(&enc.decode(raw))),
        None => m.is_match_raw(enc, raw),
    };
    let scan_fwd = |a: u64, b: u64| -> Option<u64> {
        let mut hit = None;
        src.scan_raw(a, b, SEARCH_LINE_CAP, |n, raw| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            if is_match(raw) {
                hit = Some(n);
                return false;
            }
            true
        });
        hit
    };
    if forward {
        let start = from.map(|f| f + 1).unwrap_or(0).min(total);
        scan_fwd(start, total).or_else(|| scan_fwd(0, start))
    } else {
        let start = from.unwrap_or(total).min(total);
        let scan_back = |lo: u64, hi: u64| -> Option<u64> {
            // Scan backwards in windows, keeping the last hit of each window.
            let mut end = hi;
            while end > lo {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let begin = end.saturating_sub(8192).max(lo);
                let mut last = None;
                src.scan_raw(begin, end, SEARCH_LINE_CAP, |n, raw| {
                    if is_match(raw) {
                        last = Some(n);
                    }
                    true
                });
                if last.is_some() {
                    return last;
                }
                end = begin;
            }
            None
        };
        scan_back(0, start).or_else(|| scan_back(start, total))
    }
}

/// Include/exclude rules. A line is shown if it matches any include rule
/// (or there are none) and no exclude rule.
#[derive(Clone, Debug, Default)]
pub struct FilterSpec {
    pub include: Vec<Matcher>,
    pub exclude: Vec<Matcher>,
}

impl FilterSpec {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }
    pub fn accepts(&self, enc: TextEncoding, raw: &[u8]) -> bool {
        (self.include.is_empty() || self.include.iter().any(|m| m.is_match_raw(enc, raw))) && !self.exclude.iter().any(|m| m.is_match_raw(enc, raw))
    }
}

/// A live filtered view: line numbers of matching lines, kept up to date
/// by a background thread as the source grows.
pub struct LineFilter {
    shared: Arc<FilterShared>,
}

struct FilterShared {
    matches: RwLock<Vec<u64>>,
    /// Matches removed because the stream dropped its oldest lines (cumulative).
    removed_by_drop: AtomicU64,
    evaluated: AtomicU64,
    stop: AtomicBool,
    version: AtomicU64,
}

impl LineFilter {
    pub fn start(src: Arc<LogSource>, spec: FilterSpec) -> LineFilter {
        let shared = Arc::new(FilterShared { matches: RwLock::new(Vec::new()), removed_by_drop: AtomicU64::new(0), evaluated: AtomicU64::new(0), stop: AtomicBool::new(false), version: AtomicU64::new(0) });
        let sh = shared.clone();
        thread::Builder::new().name("tail-filter".into()).spawn(move || filter_loop(src, spec, sh)).expect("spawn filter");
        LineFilter { shared }
    }

    /// Number of matching lines found so far.
    pub fn len(&self) -> usize {
        self.shared.matches.read().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Source line numbers for filtered rows `start..start+count`.
    pub fn rows(&self, start: usize, count: usize) -> Vec<u64> {
        let m = self.shared.matches.read();
        let end = (start + count).min(m.len());
        if start >= end { vec![] } else { m[start..end].to_vec() }
    }
    /// Filtered row of the first match at or after source line `line`.
    pub fn row_for_line(&self, line: u64) -> usize {
        self.shared.matches.read().partition_point(|&l| l < line)
    }
    /// Lines evaluated so far (for progress display).
    pub fn evaluated(&self) -> u64 {
        self.shared.evaluated.load(Ordering::Acquire)
    }
    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Acquire)
    }
    /// Matches removed so far because old stream lines were dropped; the
    /// view uses the change to keep its scroll position on the same rows.
    pub fn removed_by_drop(&self) -> u64 {
        self.shared.removed_by_drop.load(Ordering::Acquire)
    }
}

impl Drop for LineFilter {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

fn filter_loop(src: Arc<LogSource>, spec: FilterSpec, sh: Arc<FilterShared>) {
    let mut epoch = u64::MAX;
    let mut dropped = 0u64;
    let mut seen = 0u64;
    while !sh.stop.load(Ordering::Acquire) && !src.is_closed() {
        let snap = src.snapshot();
        if snap.reset_epoch != epoch {
            epoch = snap.reset_epoch;
            dropped = snap.dropped_lines;
            sh.matches.write().clear();
            sh.evaluated.store(0, Ordering::Release);
        } else if snap.dropped_lines > dropped {
            let d = snap.dropped_lines - dropped;
            dropped = snap.dropped_lines;
            let mut m = sh.matches.write();
            let before = m.len();
            m.retain(|&l| l >= d);
            sh.removed_by_drop.fetch_add((before - m.len()) as u64, Ordering::AcqRel);
            m.iter_mut().for_each(|l| *l -= d);
            let ev = sh.evaluated.load(Ordering::Acquire);
            sh.evaluated.store(ev.saturating_sub(d), Ordering::Release);
        }
        let complete = snap.complete_lines;
        let mut from = sh.evaluated.load(Ordering::Acquire);
        while from < complete && !sh.stop.load(Ordering::Acquire) {
            let to = (from + 50_000).min(complete);
            let mut batch = Vec::new();
            let mut enc_used = None;
            let ok = src.scan_raw(from, to, SEARCH_LINE_CAP, |n, raw| {
                let enc = *enc_used.get_or_insert_with(|| src.encoding());
                if spec.accepts(enc, raw) {
                    batch.push(n);
                }
                !sh.stop.load(Ordering::Relaxed)
            });
            if ok.is_none() {
                break; // reset during scan; restart from the top
            }
            sh.matches.write().extend(batch);
            sh.evaluated.store(to, Ordering::Release);
            sh.version.fetch_add(1, Ordering::AcqRel);
            src.wake_ui();
            from = to;
        }
        seen = src.wait_change(seen.max(snap.version), Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_and_regex() {
        let m = Matcher::new("a.b", MatchOptions::default()).unwrap();
        assert!(m.is_match("xxA.Byy"));
        assert!(!m.is_match("axb"));
        let r = Matcher::new("a.b", MatchOptions { regex: true, case_sensitive: true, ..Default::default() }).unwrap();
        assert!(r.is_match("axb"));
        assert!(!r.is_match("AXB"));
        let w = Matcher::new("err", MatchOptions { whole_word: true, ..Default::default() }).unwrap();
        assert!(w.is_match("an ERR here"));
        assert!(!w.is_match("error"));
    }

    #[test]
    fn utf16_raw_match() {
        let m = Matcher::new("héllo", MatchOptions::default()).unwrap();
        let raw: Vec<u8> = "say héllo".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(m.is_match_raw(TextEncoding::Utf16Le, &raw));
    }
}
