//! Owns all sources and the single background thread that follows files.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;

use crate::source::{LogSource, Origin, SourceOptions, StreamWriter, Waker};

/// Bytes indexed per source per scheduling round, so one big file
/// cannot starve the others.
const ROUND_BUDGET: usize = 32 << 20;

pub struct Engine {
    shared: Arc<Shared>,
    thread: Option<thread::JoinHandle<()>>,
}

struct Shared {
    sources: Mutex<Vec<Weak<LogSource>>>,
    waker: Arc<Mutex<Option<Waker>>>,
    stop: AtomicBool,
    spool_dir: PathBuf,
}

impl Engine {
    pub fn new() -> Engine {
        let spool_dir = std::env::temp_dir().join("tailpane-spool");
        cleanup_spools(&spool_dir);
        let shared = Arc::new(Shared {
            sources: Mutex::new(Vec::new()),
            waker: Arc::new(Mutex::new(None)),
            stop: AtomicBool::new(false),
            spool_dir,
        });
        let s2 = shared.clone();
        let thread = thread::Builder::new().name("tail-watch".into()).spawn(move || watch_loop(s2)).expect("spawn watcher");
        Engine { shared, thread: Some(thread) }
    }

    /// Called whenever any source changes (from background threads).
    pub fn set_waker(&self, w: Waker) {
        *self.shared.waker.lock() = Some(w);
    }

    fn next_id(&self) -> u64 {
        // Process-wide so spool names never collide between engines.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    pub fn open_file(&self, path: impl AsRef<Path>, opts: SourceOptions) -> Arc<LogSource> {
        let path = std::path::absolute(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf());
        let src = Arc::new(LogSource::new(self.next_id(), Origin::File(path), opts, self.shared.waker.clone(), None));
        self.shared.sources.lock().push(Arc::downgrade(&src));
        self.kick();
        src
    }

    /// Follows the last file, in name order, in `dir` matching `pattern`
    /// (`*`, `?`), switching when a later one appears.
    pub fn open_rotating(&self, dir: impl AsRef<Path>, pattern: impl Into<String>, opts: SourceOptions) -> Arc<LogSource> {
        let dir = std::path::absolute(dir.as_ref()).unwrap_or_else(|_| dir.as_ref().to_path_buf());
        let src = Arc::new(LogSource::new(self.next_id(), Origin::Rotating { dir, pattern: pattern.into() }, opts, self.shared.waker.clone(), None));
        self.shared.sources.lock().push(Arc::downgrade(&src));
        self.kick();
        src
    }

    /// Creates a stream source backed by a temp spool file.
    pub fn open_stream(&self, label: impl Into<String>, opts: SourceOptions) -> std::io::Result<Arc<StreamWriter>> {
        let id = self.next_id();
        let path = self.shared.spool_dir.join(format!("{}-{id}.spool", std::process::id()));
        let src = Arc::new(LogSource::new(id, Origin::Stream { label: label.into() }, opts, self.shared.waker.clone(), Some(path.clone())));
        Ok(Arc::new(StreamWriter::create(src, path)?))
    }

    /// Stops following a source. Remaining `Arc`s can still read it.
    pub fn close(&self, src: &LogSource) {
        src.close();
        self.shared.sources.lock().retain(|w| w.upgrade().is_some_and(|s| s.id != src.id));
    }

    /// Wakes the watcher now (e.g. after opening a file).
    pub fn kick(&self) {
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }

    pub fn source_count(&self) -> usize {
        self.shared.sources.lock().iter().filter(|w| w.strong_count() > 0).count()
    }
}

impl Default for Engine {
    fn default() -> Self {
        Engine::new()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

fn watch_loop(sh: Arc<Shared>) {
    let mut scratch = Vec::new();
    while !sh.stop.load(Ordering::Acquire) {
        let live: Vec<Arc<LogSource>> = {
            let mut v = sh.sources.lock();
            v.retain(|w| w.strong_count() > 0);
            v.iter().filter_map(|w| w.upgrade()).collect()
        };
        let mut pending = false;
        let mut min_interval = Duration::from_secs(1);
        for s in &live {
            pending |= s.poll(&mut scratch, ROUND_BUDGET);
            min_interval = min_interval.min(s.options().poll_interval);
        }
        drop(live);
        if scratch.capacity() > (4 << 20) {
            scratch = Vec::new();
        }
        if !pending {
            // Sleep until the next poll is due; opening a file unparks early.
            thread::park_timeout(min_interval.max(Duration::from_millis(20)));
        }
    }
}

/// True if another process has the file open. Spools are opened with
/// delete sharing, so a delete would succeed even while in use; an exclusive
/// open (no sharing at all) fails instead.
fn in_use(path: &Path) -> bool {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    o.open(path).is_err()
}

/// Removes spool files left behind by earlier runs (not open by anyone).
fn cleanup_spools(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let me = format!("{}-", std::process::id());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".spool") && !name.starts_with(&me) && !in_use(&e.path()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
