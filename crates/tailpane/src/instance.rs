//! One process per workspace. A launch for a workspace that is already open
//! hands its file arguments to that process (small files in the workspace's
//! inbox folder plus a named event) and exits.

use std::path::{Path, PathBuf};

use tail_app::paths;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Kernel object names for a workspace (per Windows user session). They
/// include a hash of the settings folder, so an instance using another folder
/// (`TAILPANE_HOME`, e.g. a portable copy or a test) never claims or receives
/// files for a workspace of the same name in the normal folder.
fn names(profile: &str) -> (Vec<u16>, Vec<u16>) {
    let user = std::env::var("USERNAME").unwrap_or_default();
    // Hash the exact (case-insensitive) name: different names must never
    // share an instance, even if they look alike ("a b" vs "a_b").
    let fnv = |text: &str| text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let p = format!("{:016x}", fnv(&profile.to_lowercase()));
    let dir = paths::config_dir().display().to_string().to_lowercase();
    // FNV-1a: stable across runs (the std hasher is randomly seeded).
    let h = dir.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    (wide(&format!("Local\\Tailpane-{user}-{h:016x}-{p}-instance")), wide(&format!("Local\\Tailpane-{user}-{h:016x}-{p}-open")))
}

fn inbox_of(profile: &str) -> PathBuf {
    paths::workspace_dir(profile).join("inbox")
}

/// Is a process showing this workspace?
#[cfg(windows)]
pub fn is_running(profile: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let (m, _) = names(profile);
    let h = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, m.as_ptr()) };
    if h.is_null() {
        return false;
    }
    unsafe { CloseHandle(h) };
    true
}

#[cfg(not(windows))]
pub fn is_running(_: &str) -> bool {
    false
}

pub fn any_running() -> bool {
    tail_app::workspaces::list().iter().any(|p| is_running(p))
}

/// Gives `paths` to the process showing `profile` and brings it forward.
#[cfg(windows)]
pub fn hand_off(profile: &str, paths_to_open: &[PathBuf]) -> bool {
    use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    if write_request(&inbox_of(profile), paths_to_open).is_err() {
        return false;
    }
    let (_, e) = names(profile);
    let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, e.as_ptr()) };
    if ev.is_null() {
        return false;
    }
    unsafe { SetEvent(ev) };
    true
}

#[cfg(not(windows))]
pub fn hand_off(_: &str, _: &[PathBuf]) -> bool {
    false
}

/// Claims workspace `profile` for this process. Returns the channel on which files
/// from later launches arrive, or `None` if another process has it.
#[cfg(windows)]
pub fn acquire(profile: &str) -> Option<flume::Receiver<Vec<PathBuf>>> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, INFINITE, WaitForSingleObject};
    let (m, e) = names(profile);
    let (tx, rx) = flume::unbounded();
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, m.as_ptr());
        if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
        // The mutex handle stays open for the life of the process.
        let inbox = inbox_of(profile);
        // Requests left over from a crashed run are stale.
        if let Ok(rd) = std::fs::read_dir(&inbox) {
            for f in rd.flatten() {
                let _ = std::fs::remove_file(f.path());
            }
        }
        let ev = CreateEventW(std::ptr::null(), 0, 0, e.as_ptr());
        if !ev.is_null() {
            let ev = ev as usize;
            std::thread::Builder::new()
                .name("tail-instance".into())
                .spawn(move || {
                    while WaitForSingleObject(ev as _, INFINITE) == WAIT_OBJECT_0 {
                        if drain(&inbox, &tx).is_err() {
                            break;
                        }
                    }
                })
                .ok();
        }
    }
    Some(rx)
}

#[cfg(not(windows))]
pub fn acquire(_: &str) -> Option<flume::Receiver<Vec<PathBuf>>> {
    let (_tx, rx) = flume::unbounded();
    Some(rx)
}

/// Starts Tailpane for a workspace in a new process (in a new window, or at
/// `bounds`: `x,y,w,h` in logical pixels, prefixed with `max:` if maximized).
pub fn launch_workspace(name: &str, bounds: Option<&str>) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut c = std::process::Command::new(exe);
    c.arg("--workspace").arg(name);
    if let Some(b) = bounds {
        c.arg("--bounds").arg(b);
    }
    c.spawn().map(|_| ())
}

/// Starts another Tailpane process; since this one is running, it asks
/// which workspace to open.
pub fn launch_another() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

fn write_request(dir: &Path, paths_to_open: &[PathBuf]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let abs: Vec<String> = paths_to_open.iter().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()).display().to_string()).collect();
    let name = format!("{}.txt", tail_app::session::new_id());
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, abs.join("\n"))?;
    std::fs::rename(tmp, dir.join(name))
}

/// Sends all pending requests (an empty request just activates the window).
fn drain(dir: &Path, tx: &flume::Sender<Vec<PathBuf>>) -> Result<(), ()> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(()) };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "txt")).collect();
    files.sort();
    for f in files {
        let list: Vec<PathBuf> = std::fs::read_to_string(&f).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect();
        let _ = std::fs::remove_file(&f);
        tx.send(list).map_err(|_| ())?;
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn profile_lock_and_hand_off() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: the only test in this binary that sets TAILPANE_HOME.
        unsafe { std::env::set_var("TAILPANE_HOME", dir.path()) };
        let name = format!("test-{}", tail_app::session::new_id());
        assert!(!super::is_running(&name));
        let rx = super::acquire(&name).expect("first claim succeeds");
        assert!(super::is_running(&name));
        assert!(super::acquire(&name).is_none(), "second claim fails");
        assert!(super::hand_off(&name, &[std::path::PathBuf::from("C:\\x\\a.log")]));
        let got = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(got, vec![std::path::PathBuf::from("C:\\x\\a.log")]);
    }
}
