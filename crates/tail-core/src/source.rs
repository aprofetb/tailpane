//! A followed source: a file on disk, or a stream spooled to a temp file.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use crate::encoding::{TextEncoding, strip_ansi, system_ansi};
use crate::fsutil::{self, FileId};
use crate::index::{LineIndex, STRIDE};

pub type SourceId = u64;
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// One display line.
pub type Line = Arc<str>;

#[derive(Clone, Debug)]
pub struct SourceOptions {
    /// `None` = detect (BOM, UTF-16 sniffing, UTF-8 validity, else system ANSI).
    pub encoding: Option<TextEncoding>,
    /// Load only the last N bytes of a file when it is opened. `None` = whole file.
    pub initial_tail_bytes: Option<u64>,
    pub strip_ansi: bool,
    /// Longer lines are cut for display (search still sees up to 1 MiB).
    pub max_line_bytes: usize,
    /// How often a file's size is checked.
    pub poll_interval: Duration,
    /// How often the path is checked for rotation/deletion.
    pub identity_interval: Duration,
    /// Streams: spool size at which the oldest half is dropped.
    pub spool_cap_bytes: u64,
}

impl Default for SourceOptions {
    fn default() -> Self {
        SourceOptions {
            encoding: None,
            initial_tail_bytes: None,
            strip_ansi: true,
            max_line_bytes: 16 * 1024,
            poll_interval: Duration::from_millis(250),
            identity_interval: Duration::from_millis(1000),
            spool_cap_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Opening,
    Live,
    /// File path currently does not exist; waiting for it to (re)appear.
    Missing(String),
    Error(String),
    Connecting,
    Reconnecting { attempt: u32, error: String },
    Disconnected(String),
    /// Not started on purpose (an imported tab waiting for the user to click Run).
    Held,
    /// Stream finished (process exited / channel closed for good).
    Ended(String),
}

impl Status {
    pub fn label(&self) -> String {
        match self {
            Status::Opening => "opening".into(),
            Status::Live => "live".into(),
            Status::Missing(m) => format!("missing: {m}"),
            Status::Error(e) => format!("error: {e}"),
            Status::Connecting => "connecting".into(),
            Status::Reconnecting { attempt, error } => format!("reconnecting (attempt {attempt}): {error}"),
            Status::Disconnected(e) => format!("disconnected: {e}"),
            Status::Ended(e) => format!("ended: {e}"),
            Status::Held => "not started (imported)".into(),
        }
    }
    pub fn is_problem(&self) -> bool {
        matches!(self, Status::Missing(_) | Status::Error(_) | Status::Reconnecting { .. } | Status::Disconnected(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    File(PathBuf),
    /// The last file, in name order, in `dir` matching `pattern` (rotating
    /// logs whose name changes). Switches when a later name appears.
    Rotating { dir: PathBuf, pattern: String },
    Stream { label: String },
}

/// Why the content was reset (reported with [`Snapshot::reset_epoch`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetReason {
    None,
    Truncated,
    /// The path now refers to a different file.
    Rotated,
    /// Reopened on request (e.g. encoding changed) or after the file reappeared.
    Reopened,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub line_count: u64,
    /// Lines ending in a newline (the last line may still be growing otherwise).
    pub complete_lines: u64,
    pub bytes: u64,
    /// Increments when content is replaced (truncation, rotation).
    pub reset_epoch: u64,
    pub last_reset: ResetReason,
    /// Lines dropped from the front of a stream spool (cumulative within an epoch).
    pub dropped_lines: u64,
    /// `Some(progress 0..1)` while the initial index is being built.
    pub indexing: Option<f32>,
    pub status: Status,
    pub encoding: TextEncoding,
    /// Line 0 is not the start of the file (initial tail limit).
    pub partial_start: bool,
    /// Increments on every change.
    pub version: u64,
}

struct Inner {
    file: Option<Arc<File>>,
    file_id: Option<FileId>,
    index: LineIndex,
    bom: u64,
    /// Size observed at the last poll.
    known_size: u64,
    /// Bytes to index before the initial load counts as done.
    initial_target: Option<u64>,
    cache: BlockCache,
    status: Status,
    reset_epoch: u64,
    last_reset: ResetReason,
    dropped_lines: u64,
    /// Changes whenever line numbers change meaning (reset or compaction).
    content_gen: u64,
    /// Stream with automatic encoding whose encoding is decided from the
    /// first data written (the spool is empty when it is attached).
    detect_pending: bool,
    next_identity_check: Instant,
    next_poll: Instant,
    opened_once: bool,
    /// The file open now (file and rotating sources).
    current: Option<PathBuf>,
}

pub struct LogSource {
    pub id: SourceId,
    pub origin: Origin,
    opts: Mutex<SourceOptions>,
    inner: Mutex<Inner>,
    version: AtomicU64,
    changed: Condvar,
    changed_lock: Mutex<()>,
    waker: Arc<Mutex<Option<Waker>>>,
    closed: AtomicBool,
    /// For streams: the spool path, deleted on drop.
    spool_path: Option<PathBuf>,
}

impl LogSource {
    pub(crate) fn new(id: SourceId, origin: Origin, opts: SourceOptions, waker: Arc<Mutex<Option<Waker>>>, spool_path: Option<PathBuf>) -> Self {
        let now = Instant::now();
        LogSource {
            id,
            origin,
            opts: Mutex::new(opts),
            inner: Mutex::new(Inner {
                file: None,
                file_id: None,
                index: LineIndex::new(TextEncoding::Utf8, 0),
                bom: 0,
                known_size: 0,
                initial_target: None,
                cache: BlockCache::new(256),
                status: Status::Opening,
                reset_epoch: 0,
                last_reset: ResetReason::None,
                dropped_lines: 0,
                content_gen: 0,
                detect_pending: false,
                next_identity_check: now,
                next_poll: now,
                opened_once: false,
                current: None,
            }),
            version: AtomicU64::new(0),
            changed: Condvar::new(),
            changed_lock: Mutex::new(()),
            waker,
            closed: AtomicBool::new(false),
            spool_path,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::File(p) => Some(p),
            Origin::Rotating { .. } => None,
            Origin::Stream { .. } => self.spool_path.as_deref(),
        }
    }

    /// The file shown now: a file source's path, or the file a rotating
    /// source picked (`None` until one matches).
    pub fn current_file(&self) -> Option<PathBuf> {
        match &self.origin {
            Origin::File(p) => Some(p.clone()),
            Origin::Rotating { .. } => self.inner.lock().current.clone(),
            Origin::Stream { .. } => None,
        }
    }

    pub fn display_name(&self) -> String {
        match &self.origin {
            Origin::File(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string()),
            Origin::Rotating { pattern, .. } => pattern.clone(),
            Origin::Stream { label } => label.clone(),
        }
    }

    pub fn options(&self) -> SourceOptions {
        self.opts.lock().clone()
    }

    /// Changes only how often the file is checked (cheap; keeps caches).
    pub fn set_poll_interval(&self, d: Duration) {
        self.opts.lock().poll_interval = d;
    }

    /// Changes options. Encoding/initial-load changes take effect after [`reload`](Self::reload).
    pub fn set_options(&self, o: SourceOptions) {
        *self.opts.lock() = o;
        self.inner.lock().cache.clear();
        self.bump();
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> Snapshot {
        let i = self.inner.lock();
        let indexing = i.initial_target.map(|t| {
            let done = i.index.scanned().saturating_sub(i.index.base()) as f64;
            let total = t.saturating_sub(i.index.base()).max(1) as f64;
            (done / total).min(1.0) as f32
        });
        Snapshot {
            line_count: i.index.line_count(),
            complete_lines: i.index.complete_lines(),
            bytes: i.index.scanned(),
            reset_epoch: i.reset_epoch,
            last_reset: i.last_reset,
            dropped_lines: i.dropped_lines,
            indexing,
            status: i.status.clone(),
            encoding: i.index.encoding(),
            partial_start: i.index.base() > i.bom,
            version: self.version(),
        }
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::AcqRel);
        {
            let _g = self.changed_lock.lock();
            self.changed.notify_all();
        }
        if let Some(w) = self.waker.lock().clone() {
            w();
        }
    }

    /// Changes whenever line numbers change meaning (reset or compaction).
    pub fn content_gen(&self) -> u64 {
        self.inner.lock().content_gen
    }

    /// Asks the UI to repaint without marking the source as changed.
    pub fn wake_ui(&self) {
        if let Some(w) = self.waker.lock().clone() {
            w();
        }
    }

    /// Blocks until the version differs from `seen` or the timeout passes.
    pub fn wait_change(&self, seen: u64, timeout: Duration) -> u64 {
        let mut g = self.changed_lock.lock();
        if self.version() == seen && !self.is_closed() {
            self.changed.wait_for(&mut g, timeout);
        }
        self.version()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _g = self.changed_lock.lock();
        self.changed.notify_all();
    }

    pub(crate) fn set_status(&self, s: Status) {
        let mut i = self.inner.lock();
        if i.status != s {
            i.status = s;
            drop(i);
            self.bump();
        }
    }

    /// Re-reads the source from scratch (e.g. after changing the encoding).
    pub fn reload(&self) {
        let mut i = self.inner.lock();
        i.file = None;
        i.file_id = None;
        i.next_identity_check = Instant::now();
        i.next_poll = Instant::now();
        drop(i);
        self.bump();
    }

    // ---------------------------------------------------------------- opening

    fn open_into(&self, i: &mut Inner, path: &Path, reason: ResetReason) -> io::Result<()> {
        let opts = self.opts.lock().clone();
        let f = fsutil::open_shared(path)?;
        let size = f.metadata()?.len();
        let mut head = vec![0u8; (64 * 1024).min(size as usize).max(4)];
        let n = fsutil::read_at(&f, 0, &mut head)?;
        head.truncate(n);
        let (enc, bom) = detect_encoding(&head, opts.encoding);
        let mut base = bom;
        let is_stream = matches!(self.origin, Origin::Stream { .. });
        if let (Some(limit), false) = (opts.initial_tail_bytes, is_stream || reason == ResetReason::Rotated)
            && size > bom + limit
        {
            let mut start = size - limit;
            start -= (start - bom) % enc.unit() as u64;
            let mut probe = vec![0u8; 64 * 1024];
            let m = fsutil::read_at(&f, start, &mut probe)?;
            let mut first = None;
            enc.scan_newlines(&probe[..m - m % enc.unit()], start, |s| {
                if first.is_none() {
                    first = Some(s)
                }
            });
            base = first.unwrap_or(start);
        }
        i.file_id = fsutil::file_id(&f);
        i.file = Some(Arc::new(f));
        i.current = Some(path.to_path_buf());
        i.bom = bom;
        i.index = LineIndex::new(enc, base);
        i.known_size = size;
        i.initial_target = if size > base { Some(size) } else { None };
        i.cache.clear();
        i.opened_once = true;
        i.content_gen += 1;
        if reason != ResetReason::None {
            i.reset_epoch += 1;
            i.last_reset = reason;
            i.dropped_lines = 0;
        }
        i.status = Status::Live;
        Ok(())
    }

    /// One unit of background work. Returns true if more indexing is pending.
    /// `budget` bounds the bytes indexed per call so many files share the thread.
    pub(crate) fn poll(&self, scratch: &mut Vec<u8>, budget: usize) -> bool {
        if self.is_closed() {
            return false;
        }
        let now = Instant::now();
        let opts = self.opts.lock().clone();
        let mut changed = false;
        let mut i = self.inner.lock();
        let catching_up = i.index.scanned() < i.known_size;
        if !catching_up && now < i.next_poll && i.file.is_some() {
            return false;
        }
        i.next_poll = now + opts.poll_interval;

        // File identity / existence. A rotating source first picks its file:
        // a different one than the open file counts as a rotation.
        let due = i.file.is_none() || now >= i.next_identity_check;
        let target: Option<Result<PathBuf, Status>> = match &self.origin {
            _ if !due => None,
            Origin::File(path) => Some(Ok(path.clone())),
            Origin::Rotating { dir, pattern } => Some(match crate::rotating::newest_match(dir, pattern) {
                Ok(Some(p)) => Ok(p),
                Ok(None) => Err(Status::Missing(format!("no file matching {pattern} yet"))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Status::Missing(format!("folder not found: {}", dir.display()))),
                Err(e) => Err(Status::Error(format!("cannot list {}: {e}", dir.display()))),
            }),
            Origin::Stream { .. } => None,
        };
        if let Some(Err(s)) = &target {
            // Nothing to follow (yet): keep showing the last file, if any.
            i.next_identity_check = now + opts.identity_interval;
            if i.status != *s {
                i.status = s.clone();
                changed = true;
            }
        }
        if let Some(Ok(path)) = &target {
            i.next_identity_check = now + opts.identity_interval;
            let switched = matches!(self.origin, Origin::Rotating { .. }) && i.file.is_some() && i.current.as_deref() != Some(path.as_path());
            if switched {
                match self.open_into(&mut i, path, ResetReason::Rotated) {
                    Ok(()) => changed = true,
                    Err(e) => {
                        let s = Status::Error(e.to_string());
                        changed |= i.status != s;
                        i.status = s;
                    }
                }
            } else {
            match fsutil::path_id(path) {
                Ok(id) => {
                    let rotated = match (i.file_id, i.file.is_some()) {
                        (_, false) => true,
                        (Some(old), true) => old.is_reliable() && id.is_reliable() && old != id,
                        (None, true) => false,
                    };
                    if rotated {
                        let reason = if i.file.is_some() {
                            ResetReason::Rotated
                        } else if i.opened_once {
                            ResetReason::Reopened
                        } else {
                            ResetReason::None
                        };
                        match self.open_into(&mut i, path, reason) {
                            Ok(()) => changed = true,
                            Err(e) => {
                                let s = Status::Error(e.to_string());
                                changed |= i.status != s;
                                i.status = s;
                            }
                        }
                    } else if matches!(i.status, Status::Missing(_) | Status::Error(_)) {
                        i.status = Status::Live;
                        changed = true;
                    }
                }
                Err(e) => {
                    let s = if e.kind() == io::ErrorKind::NotFound {
                        Status::Missing(if i.file.is_some() { "deleted or renamed; waiting for it to reappear".into() } else { "waiting for file".into() })
                    } else {
                        Status::Error(e.to_string())
                    };
                    if i.status != s {
                        i.status = s;
                        changed = true;
                    }
                }
            }
            }
        }

        let Some(file) = i.file.clone() else {
            drop(i);
            if changed {
                self.bump();
            }
            return false;
        };

        // Size check through our own handle: correct even while the writer keeps
        // its handle open (directory metadata may lag).
        let size = match file.metadata() {
            Ok(m) => m.len(),
            Err(_) => i.known_size,
        };
        if size < i.index.scanned() {
            // Truncated: restart from the beginning of the same file.
            let enc = i.index.encoding();
            i.index = LineIndex::new(enc, i.bom.min(size));
            i.cache.clear();
            i.reset_epoch += 1;
            i.content_gen += 1;
            i.last_reset = ResetReason::Truncated;
            i.dropped_lines = 0;
            changed = true;
        }
        i.known_size = size;

        let mut spent = 0usize;
        let chunk = 1 << 20;
        if scratch.len() < chunk {
            scratch.resize(chunk, 0);
        }
        while i.index.scanned() < size && spent < budget {
            let off = i.index.scanned();
            let want = ((size - off) as usize).min(chunk);
            let n = match fsutil::read_at(&file, off, &mut scratch[..want]) {
                Ok(n) => n,
                Err(e) => {
                    i.status = Status::Error(e.to_string());
                    changed = true;
                    break;
                }
            };
            if n == 0 {
                break;
            }
            let before = i.index.block_count();
            let used = i.index.feed(&scratch[..n]);
            // The last (incomplete) block grew: drop its cached copy.
            let last = before.saturating_sub(1);
            i.cache.remove(last);
            spent += n;
            changed = true;
            if used == 0 {
                break; // only an unaligned half code unit is available
            }
            // Let readers in between chunks.
            parking_lot::MutexGuard::bump(&mut i);
        }
        if let Some(t) = i.initial_target
            && i.index.scanned() >= t.min(size)
        {
            i.initial_target = None;
            changed = true;
        }
        let pending = i.index.scanned() + (i.index.encoding().unit() as u64) <= size;
        drop(i);
        if changed {
            self.bump();
        }
        pending
    }

    // ---------------------------------------------------------------- reading

    /// Returns lines `start .. start+count` (clamped to available lines).
    pub fn read_lines(&self, start: u64, count: usize) -> Vec<Line> {
        let opts = self.opts.lock().clone();
        let mut i = self.inner.lock();
        let total = i.index.line_count();
        let end = (start + count as u64).min(total);
        let mut out = Vec::with_capacity(end.saturating_sub(start) as usize);
        let mut line = start;
        while line < end {
            let block = line / STRIDE;
            let lines = match self.block(&mut i, block, &opts) {
                Some(l) => l,
                None => break,
            };
            let from = (line - block * STRIDE) as usize;
            let to = ((end - block * STRIDE) as usize).min(lines.len());
            if from >= to {
                break;
            }
            out.extend(lines[from..to].iter().cloned());
            line = block * STRIDE + to as u64;
        }
        out
    }

    fn block(&self, i: &mut Inner, block: u64, opts: &SourceOptions) -> Option<Arc<Vec<Line>>> {
        if let Some(b) = i.cache.get(block) {
            return Some(b);
        }
        let (s, e) = i.index.block_range(block)?;
        let file = i.file.clone()?;
        let enc = i.index.encoding();
        let mut lines = Vec::with_capacity(STRIDE as usize);
        scan_lines(&file, enc, s, e, opts.max_line_bytes, STRIDE as usize, |raw, cut| {
            let mut text = enc.decode(raw);
            if opts.strip_ansi {
                if let std::borrow::Cow::Owned(t) = strip_ansi(&text) {
                    text = t;
                }
            }
            if cut > 0 {
                text.push_str(&format!(" … [{cut} more bytes]"));
            }
            lines.push(Line::from(text));
            true
        })
        .ok()?;
        let lines = Arc::new(lines);
        if i.index.block_complete(block) {
            i.cache.put(block, lines.clone());
        }
        Some(lines)
    }

    /// Up to `max_lines` lines from the end of the file, read directly.
    /// Used to show something immediately while a large file is indexed.
    pub fn tail_preview(&self, max_lines: usize) -> Vec<Line> {
        let opts = self.opts.lock().clone();
        let i = self.inner.lock();
        let (Some(file), size, enc) = (i.file.clone(), i.known_size, i.index.encoding()) else {
            return vec![];
        };
        let base = i.index.base();
        drop(i);
        let window = (max_lines as u64 * 512).clamp(64 * 1024, 4 << 20);
        let mut start = size.saturating_sub(window).max(base);
        start -= (start - base) % enc.unit() as u64;
        let mut lines: Vec<Line> = Vec::new();
        let mut first = true;
        let _ = scan_lines(&file, enc, start, size, opts.max_line_bytes, usize::MAX, |raw, _| {
            if first && start > base {
                first = false;
                return true; // probably a cut line
            }
            first = false;
            let t = enc.decode(raw);
            lines.push(Line::from(if opts.strip_ansi { strip_ansi(&t).into_owned() } else { t }));
            true
        });
        let skip = lines.len().saturating_sub(max_lines);
        lines.drain(..skip);
        lines
    }

    /// Calls `f(line_number, raw_bytes)` for lines in `from..to` without
    /// caching, reading outside the lock. `f` returns false to stop.
    /// Returns `None` if the source was reset during the scan.
    pub fn scan_raw(&self, from: u64, to: u64, max_line: usize, mut f: impl FnMut(u64, &[u8]) -> bool) -> Option<TextEncoding> {
        let (file, enc, start_off, end_off, epoch, first_line) = {
            let i = self.inner.lock();
            let to = to.min(i.index.line_count());
            if from >= to {
                return Some(i.index.encoding());
            }
            let block = from / STRIDE;
            let (s, _) = i.index.block_range(block)?;
            let end_block = (to - 1) / STRIDE;
            let (_, e) = i.index.block_range(end_block)?;
            (i.file.clone()?, i.index.encoding(), s, e, i.content_gen, block * STRIDE)
        };
        let mut line = first_line;
        let _ = scan_lines(&file, enc, start_off, end_off, max_line, usize::MAX, |raw, _| {
            let keep = if line >= to {
                false
            } else if line >= from {
                f(line, raw)
            } else {
                true
            };
            line += 1;
            keep
        });
        // Line numbers changed meaning during the scan (reset or compaction).
        if self.inner.lock().content_gen != epoch { None } else { Some(enc) }
    }

    pub fn encoding(&self) -> TextEncoding {
        self.inner.lock().index.encoding()
    }

    pub fn index_heap_bytes(&self) -> usize {
        let i = self.inner.lock();
        i.index.heap_bytes() + i.cache.approx_bytes()
    }

    // ---------------------------------------------------------------- streams

    /// Opens the spool for reading. Streams call this once at creation.
    pub(crate) fn attach_spool(&self, path: &Path) -> io::Result<()> {
        let mut i = self.inner.lock();
        self.open_into(&mut i, path, ResetReason::None)?;
        i.status = Status::Connecting;
        i.detect_pending = self.opts.lock().encoding.is_none();
        Ok(())
    }

    /// Indexes newly appended spool bytes (called by the stream writer).
    /// `data` was written at offset `at`; when the index is exactly there
    /// (the normal case) it is indexed from memory without re-reading.
    pub(crate) fn stream_appended(&self, data: &[u8], at: u64) {
        {
            let mut i = self.inner.lock();
            // First output of an auto-encoding stream: decide the encoding
            // from real data (BOM, UTF-16 pattern, UTF-8 validity).
            if i.detect_pending && !data.is_empty() && at == 0 {
                i.detect_pending = false;
                let (enc, bom) = detect_encoding(data, None);
                if enc != i.index.encoding() || bom > 0 {
                    i.index = LineIndex::new(enc, bom);
                    i.bom = bom;
                    i.cache.clear();
                }
            }
            if i.index.scanned() == at && i.index.encoding().unit() == 1 && i.file.is_some() {
                let before = i.index.block_count();
                i.index.feed(data);
                i.cache.remove(before.saturating_sub(1));
                i.known_size = at + data.len() as u64;
                drop(i);
                self.bump();
                return;
            }
            i.next_poll = Instant::now();
        }
        let mut scratch = Vec::new();
        while self.poll(&mut scratch, usize::MAX) {}
    }

    /// Replaces the spool with its newest part, dropping `dropped` lines.
    pub(crate) fn swap_spool(&self, new_path: &Path, dropped: u64) -> io::Result<()> {
        let mut i = self.inner.lock();
        let status = i.status.clone();
        let epoch = (i.reset_epoch, i.last_reset);
        let prev_dropped = i.dropped_lines;
        // Keep the stream's encoding; the new spool starts mid-stream (no BOM).
        let enc = i.index.encoding();
        self.open_into(&mut i, new_path, ResetReason::None)?;
        i.index = LineIndex::new(enc, 0);
        i.bom = 0;
        i.detect_pending = false;
        i.reset_epoch = epoch.0;
        i.last_reset = epoch.1;
        i.dropped_lines = prev_dropped + dropped;
        i.status = status;
        i.initial_target = None;
        drop(i);
        self.stream_appended(&[], u64::MAX);
        Ok(())
    }

    /// Starts over on an empty spool (the stream asked for a reset, e.g. a
    /// rotating log moved to its next file): reported as a rotation.
    pub(crate) fn restart_spool(&self, new_path: &Path) -> io::Result<()> {
        let mut i = self.inner.lock();
        let status = i.status.clone();
        let enc = i.index.encoding();
        self.open_into(&mut i, new_path, ResetReason::Rotated)?;
        i.index = LineIndex::new(enc, 0);
        i.bom = 0;
        i.detect_pending = false;
        i.status = status;
        i.initial_target = None;
        drop(i);
        self.bump();
        Ok(())
    }

    /// Line number at or after byte offset `off` that starts a block, with its offset.
    pub(crate) fn block_at_or_after(&self, off: u64) -> Option<(u64, u64)> {
        let i = self.inner.lock();
        (0..i.index.block_count()).find_map(|b| {
            let (s, _) = i.index.block_range(b)?;
            (s >= off).then_some((b * STRIDE, s))
        })
    }
}

impl Drop for LogSource {
    fn drop(&mut self) {
        if let Some(p) = &self.spool_path {
            self.inner.get_mut().file = None;
            let _ = std::fs::remove_file(p);
        }
    }
}

fn detect_encoding(head: &[u8], forced: Option<TextEncoding>) -> (TextEncoding, u64) {
    let bom = TextEncoding::detect_bom(head);
    if let Some(f) = forced {
        let skip = match bom {
            Some((e, n)) if e == f => n,
            _ => 0,
        };
        return (f, skip);
    }
    if let Some(b) = bom {
        return b;
    }
    if let Some(e) = TextEncoding::sniff_utf16(head) {
        return (e, 0);
    }
    match std::str::from_utf8(head) {
        Ok(_) => (TextEncoding::Utf8, 0),
        // An error in the last 3 bytes is just a cut multi-byte character.
        Err(e) if e.error_len().is_none() => (TextEncoding::Utf8, 0),
        Err(_) => (system_ansi(), 0),
    }
}

/// Streams lines of `[start, end)` to `f(raw_line_without_terminator, cut_bytes)`.
/// Lines longer than `max_line` are cut; `cut_bytes` reports how much was dropped.
/// Stops after `max_lines` lines or when `f` returns false.
fn scan_lines(file: &File, enc: TextEncoding, start: u64, end: u64, max_line: usize, max_lines: usize, mut f: impl FnMut(&[u8], u64) -> bool) -> io::Result<()> {
    let unit = enc.unit();
    let max_line = (max_line.max(unit)) / unit * unit;
    let mut buf = vec![0u8; 256 * 1024];
    let mut cur: Vec<u8> = Vec::new();
    let mut cut: u64 = 0;
    let mut off = start;
    let mut emitted = 0usize;
    while off < end && emitted < max_lines {
        let want = ((end - off) as usize).min(buf.len());
        let want = want - want % unit;
        if want == 0 {
            break;
        }
        let n = fsutil::read_at(file, off, &mut buf[..want])?;
        if n == 0 {
            break;
        }
        let n = n - n % unit;
        let chunk = &buf[..n];
        let mut pos = 0usize;
        let mut ends = Vec::new();
        enc.scan_newlines(chunk, 0, |s| ends.push(s as usize));
        for e in ends {
            push_capped(&mut cur, &mut cut, &chunk[pos..e], max_line);
            if cut > 0 {
                // The terminator ended up in the cut tail; do not count it.
                let seg = &chunk[pos..e];
                let term = seg.len() - enc.trim_line_end(seg).len();
                cut = cut.saturating_sub(term as u64);
            }
            let line = enc.trim_line_end(&cur);
            if !f(line, cut) {
                return Ok(());
            }
            emitted += 1;
            cur.clear();
            cut = 0;
            pos = e;
            if emitted >= max_lines {
                return Ok(());
            }
        }
        push_capped(&mut cur, &mut cut, &chunk[pos..], max_line);
        off += n as u64;
    }
    if (!cur.is_empty() || cut > 0) && emitted < max_lines {
        let line = enc.trim_line_end(&cur);
        f(line, cut);
    }
    Ok(())
}

fn push_capped(cur: &mut Vec<u8>, cut: &mut u64, add: &[u8], max: usize) {
    let room = max.saturating_sub(cur.len());
    if add.len() <= room {
        cur.extend_from_slice(add);
    } else {
        cur.extend_from_slice(&add[..room]);
        // Keep the terminator so trim_line_end still works on the kept part.
        *cut += (add.len() - room) as u64;
    }
}

/// Small LRU of decoded blocks.
struct BlockCache {
    cap: usize,
    tick: u64,
    map: HashMap<u64, (Arc<Vec<Line>>, u64)>,
}

impl BlockCache {
    fn new(cap: usize) -> Self {
        BlockCache { cap, tick: 0, map: HashMap::new() }
    }
    fn get(&mut self, k: u64) -> Option<Arc<Vec<Line>>> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(&k).map(|(v, stamp)| {
            *stamp = t;
            v.clone()
        })
    }
    fn put(&mut self, k: u64, v: Arc<Vec<Line>>) {
        if self.map.len() >= self.cap
            && let Some((&old, _)) = self.map.iter().min_by_key(|(_, (_, s))| *s)
        {
            self.map.remove(&old);
        }
        self.tick += 1;
        self.map.insert(k, (v, self.tick));
    }
    fn remove(&mut self, k: u64) {
        self.map.remove(&k);
    }
    fn clear(&mut self) {
        self.map.clear();
    }
    fn approx_bytes(&self) -> usize {
        self.map.values().map(|(v, _)| v.iter().map(|l| l.len() + 16).sum::<usize>()).sum()
    }
}

// -------------------------------------------------------------------- streams

/// Feeds a stream source. Thread-safe; lines from concurrent writers are not interleaved
/// as long as each call passes whole lines.
pub struct StreamWriter {
    source: Arc<LogSource>,
    state: Mutex<SpoolState>,
}

struct SpoolState {
    file: File,
    path: PathBuf,
    size: u64,
    /// Last byte written was not a newline.
    mid_line: bool,
    generation: u32,
    /// Start of a control sequence cut off at the end of the last write.
    carry: Vec<u8>,
    /// Prefix of the control sequences this stream obeys (`None`: none,
    /// everything is text). Set by [`StreamWriter::enable_controls`].
    control: Option<Vec<u8>>,
}

/// In-band control sequence a stream can print: `ESC ] tailpane;TOKEN;reset;NAME BEL`
/// clears the tab and starts over (NAME, optional, is shown in a marker line).
/// Used by rotating-log scripts when they move to the next file. Only streams
/// given a TOKEN with [`StreamWriter::enable_controls`] obey it, and only with
/// that token, so a log line cannot clear the tab.
pub const CONTROL_PREFIX: &[u8] = b"\x1b]tailpane;";
const CONTROL_MAX: usize = 1024;

enum Piece {
    Data(Vec<u8>),
    Reset(Option<String>),
}

/// Splits stream output into data and control sequences. `carry` holds an
/// incomplete sequence (or the start of one) for the next call.
fn split_controls(prefix: &[u8], carry: &mut Vec<u8>, data: &[u8]) -> Vec<Piece> {
    let mut buf = std::mem::take(carry);
    buf.extend_from_slice(data);
    let mut out = Vec::new();
    let mut rest: &[u8] = &buf;
    loop {
        let Some(i) = rest.windows(prefix.len()).position(|w| w == prefix) else {
            // Keep a possible start of a sequence for the next write.
            let keep = (1..prefix.len()).rev().find(|&k| rest.ends_with(&prefix[..k])).unwrap_or(0);
            let (data, tail) = rest.split_at(rest.len() - keep);
            if !data.is_empty() {
                out.push(Piece::Data(data.to_vec()));
            }
            carry.extend_from_slice(tail);
            break;
        };
        if i > 0 {
            out.push(Piece::Data(rest[..i].to_vec()));
        }
        let body = &rest[i + prefix.len()..];
        let Some(end) = body.iter().position(|&b| b == 0x07) else {
            if body.len() > CONTROL_MAX {
                // Not one of ours after all: pass it on as text.
                out.push(Piece::Data(rest[i..].to_vec()));
            } else {
                carry.extend_from_slice(&rest[i..]);
            }
            break;
        };
        let cmd = String::from_utf8_lossy(&body[..end]).into_owned();
        if let Some(arg) = cmd.strip_prefix("reset") {
            let name = arg.strip_prefix(';').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
            out.push(Piece::Reset(name));
        }
        // Unknown commands are dropped. A line break right after belongs to the sequence.
        let mut next = &body[end + 1..];
        if next.starts_with(b"\r\n") {
            next = &next[2..];
        } else if next.starts_with(b"\n") {
            next = &next[1..];
        }
        rest = next;
    }
    out
}

impl StreamWriter {
    pub(crate) fn create(source: Arc<LogSource>, path: PathBuf) -> io::Result<Self> {
        let file = create_spool(&path)?;
        source.attach_spool(&path)?;
        Ok(StreamWriter { source, state: Mutex::new(SpoolState { file, path, size: 0, mid_line: false, generation: 0, carry: Vec::new(), control: None }) })
    }

    pub fn source(&self) -> &Arc<LogSource> {
        &self.source
    }

    /// Makes this stream obey control sequences carrying `token` (see
    /// [`CONTROL_PREFIX`]). Without it, all output is text.
    pub fn enable_controls(&self, token: &str) {
        let mut p = CONTROL_PREFIX.to_vec();
        p.extend_from_slice(token.as_bytes());
        p.push(b';');
        self.state.lock().control = Some(p);
    }

    /// Appends output. Control sequences in it (see [`CONTROL_PREFIX`]) are
    /// carried out instead of shown, if the stream obeys them.
    pub fn append(&self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let prefix = self.state.lock().control.clone();
        let Some(prefix) = prefix else { return self.append_raw(data) };
        let pieces = split_controls(&prefix, &mut self.state.lock().carry, data);
        for p in pieces {
            match p {
                Piece::Data(d) => self.append_raw(&d)?,
                Piece::Reset(name) => {
                    self.reset()?;
                    if let Some(n) = name {
                        self.marker(&format!("now {n}"))?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Clears the stream: the tab starts over on an empty buffer.
    pub fn reset(&self) -> io::Result<()> {
        let mut st = self.state.lock();
        st.generation += 1;
        let new_path = st.path.with_extension(format!("{}.spool", st.generation));
        let nf = create_spool(&new_path)?;
        let old = std::mem::replace(&mut st.path, new_path.clone());
        st.file = nf;
        st.size = 0;
        st.mid_line = false;
        self.source.restart_spool(&new_path)?;
        if self.source.spool_path.as_deref() != Some(old.as_path()) {
            let _ = std::fs::remove_file(old);
        }
        Ok(())
    }

    fn append_raw(&self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let mut st = self.state.lock();
        st.file.write_all(data)?;
        let at = st.size;
        st.size += data.len() as u64;
        st.mid_line = data.last() != Some(&b'\n');
        let cap = self.source.opts.lock().spool_cap_bytes;
        self.source.stream_appended(data, at);
        if st.size > cap {
            self.compact(&mut st, cap)?;
        }
        Ok(())
    }

    /// Appends an informational line (e.g. "reconnected"), starting on a new line.
    pub fn marker(&self, text: &str) -> io::Result<()> {
        let mid = self.state.lock().mid_line;
        let ts = crate::time::local_hms();
        let line = format!("{}── {ts} {text} ──\n", if mid { "\n" } else { "" });
        self.append_raw(line.as_bytes())
    }

    pub fn set_status(&self, s: Status) {
        self.source.set_status(s);
    }

    fn compact(&self, st: &mut SpoolState, cap: u64) -> io::Result<()> {
        let keep_from = st.size.saturating_sub(cap / 2);
        let Some((dropped, off)) = self.source.block_at_or_after(keep_from) else {
            return Ok(());
        };
        st.generation += 1;
        let new_path = st.path.with_extension(format!("{}.spool", st.generation));
        let mut nf = create_spool(&new_path)?;
        {
            let src = fsutil::open_shared(&st.path)?;
            let mut buf = vec![0u8; 1 << 20];
            let mut pos = off;
            loop {
                let n = fsutil::read_at(&src, pos, &mut buf)?;
                if n == 0 {
                    break;
                }
                nf.write_all(&buf[..n])?;
                pos += n as u64;
            }
            nf.flush()?;
            st.size = pos - off;
        }
        let old = std::mem::replace(&mut st.path, new_path.clone());
        st.file = nf;
        self.source.swap_spool(&new_path, dropped)?;
        let _ = std::fs::remove_file(old);
        Ok(())
    }
}

impl Drop for StreamWriter {
    fn drop(&mut self) {
        let path = self.state.get_mut().path.clone();
        if self.source.spool_path.as_deref() != Some(path.as_path()) {
            // A compacted spool generation; the source only knows the first name.
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn create_spool(path: &Path) -> io::Result<File> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
        // Share delete so the spool can be removed while handles are still open.
        o.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    o.open(path)
}
