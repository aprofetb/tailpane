//! JSON load/save with atomic replace, so a crash never leaves a half-written file.

use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Runs a file operation again while it fails with something other than
/// "not found", for up to about 2 s. On Windows another program (antivirus,
/// backup, search indexer) can hold a file open for a moment; giving up at
/// once would make a load look like a missing file (and the next save would
/// then overwrite the real one).
fn retry<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut attempt = 0u64;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if e.kind() == ErrorKind::NotFound || attempt >= 20 => return Err(e),
            Err(_) => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(25 * attempt.min(4)));
            }
        }
    }
}

/// Loads `path`, returning `T::default()` if it does not exist.
/// A corrupt file is kept as `*.corrupt` and defaults are returned.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match retry(|| std::fs::read(path)) {
        // Editors such as Notepad may add a UTF-8 byte-order mark.
        Ok(bytes) => match serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)) {
            Ok(v) => v,
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
                T::default()
            }
        },
        Err(e) if e.kind() == ErrorKind::NotFound => T::default(),
        Err(e) => {
            eprintln!("cannot read {}: {e}", path.display());
            T::default()
        }
    }
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value)?;
    retry(|| std::fs::write(&tmp, &bytes))?;
    // Replacing fails while another program has the old file open.
    retry(|| std::fs::rename(&tmp, path))?;
    Ok(())
}

/// File-name-safe version of a user-provided name.
pub fn safe_file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect();
    let s = s.trim().to_string();
    // Names Windows reserves for devices cannot be file or folder names.
    const RESERVED: [&str; 22] = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];
    if s.is_empty() {
        "untitled".into()
    } else if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&s)) {
        format!("{s}_")
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    /// Keeps `path` open without sharing for `ms`, like a virus scanner can.
    #[cfg(windows)]
    fn lock_for(path: &std::path::Path, ms: u64) -> std::thread::JoinHandle<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            drop(f);
        })
    }

    #[cfg(windows)]
    #[test]
    fn a_briefly_locked_file_is_read_and_replaced_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        std::fs::write(&p, br#"{"theme":"dark"}"#).unwrap();
        // Reading waits for the lock instead of returning the defaults.
        let h = lock_for(&p, 300);
        let s: crate::Settings = super::load_or_default(&p);
        h.join().unwrap();
        assert_eq!(s.theme, "dark");
        // Saving waits too instead of failing.
        let h = lock_for(&p, 300);
        super::save(&p, &crate::Settings { theme: "light".into(), ..Default::default() }).unwrap();
        h.join().unwrap();
        let s: crate::Settings = super::load_or_default(&p);
        assert_eq!(s.theme, "light");
        // A missing file is not retried.
        let t = std::time::Instant::now();
        let s: crate::Settings = super::load_or_default(&dir.path().join("missing.json"));
        assert_eq!(s.theme, "system");
        assert!(t.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn accepts_utf8_bom_and_keeps_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        std::fs::write(&p, b"\xEF\xBB\xBF{\"theme\": \"dark\"}").unwrap();
        let s: crate::Settings = super::load_or_default(&p);
        assert_eq!(s.theme, "dark");
        std::fs::write(&p, b"{not json").unwrap();
        let s: crate::Settings = super::load_or_default(&p);
        assert_eq!(s.theme, "system");
        assert!(p.with_extension("json.corrupt").exists());
    }
}
