//! Single instance: a second launch passes its file arguments to the first
//! one (through small files in an inbox folder plus a named event) and exits.

use std::path::{Path, PathBuf};

pub enum Instance {
    Primary(flume::Receiver<Vec<PathBuf>>),
    Secondary,
}

fn inbox() -> PathBuf {
    tail_app::paths::config_dir().join("inbox")
}

fn names() -> (Vec<u16>, Vec<u16>) {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let w = |s: String| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    (w(format!("Local\\Tailpane-instance-{user}")), w(format!("Local\\Tailpane-open-{user}")))
}

#[cfg(windows)]
pub fn acquire(paths: &[PathBuf]) -> Instance {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject};

    let (mutex_name, event_name) = names();
    let (tx, rx) = flume::unbounded();
    unsafe {
        let m = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if !m.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            // Another instance owns the window.
            if write_request(paths).is_ok() {
                let ev = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
                if !ev.is_null() {
                    SetEvent(ev);
                    return Instance::Secondary;
                }
            }
            // Could not reach it: fall through and run on our own.
        }
        // Keep the mutex handle for the life of the process (never closed).
        let ev = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
        if !ev.is_null() {
            let ev = ev as usize;
            // Requests left over from a crashed run are stale.
            if let Ok(rd) = std::fs::read_dir(inbox()) {
                for e in rd.flatten() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
            std::thread::Builder::new()
                .name("tail-instance".into())
                .spawn(move || {
                    loop {
                        if WaitForSingleObject(ev as _, INFINITE) != WAIT_OBJECT_0 {
                            break;
                        }
                        if drain(&tx).is_err() {
                            break;
                        }
                    }
                })
                .ok();
        }
    }
    Instance::Primary(rx)
}

#[cfg(not(windows))]
pub fn acquire(_: &[PathBuf]) -> Instance {
    let (_tx, rx) = flume::unbounded();
    Instance::Primary(rx)
}

fn write_request(paths: &[PathBuf]) -> std::io::Result<()> {
    let dir = inbox();
    std::fs::create_dir_all(&dir)?;
    let abs: Vec<String> = paths.iter().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()).display().to_string()).collect();
    let name = format!("{}.txt", tail_app::session::new_id());
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, abs.join("\n"))?;
    std::fs::rename(tmp, dir.join(name))
}

/// Sends all pending requests (an empty request just activates the window).
fn drain(tx: &flume::Sender<Vec<PathBuf>>) -> Result<(), ()> {
    let dir = inbox();
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(()) };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "txt")).collect();
    files.sort();
    for f in files {
        let paths = read_request(&f);
        let _ = std::fs::remove_file(&f);
        tx.send(paths).map_err(|_| ())?;
    }
    Ok(())
}

fn read_request(f: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(f).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect()
}
