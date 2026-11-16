//! Local command sources: a process whose stdout/stderr is the stream.
//!
//! On Windows the command runs inside a job object that kills every process
//! in it when the job handle closes, so closing a tab also ends whatever
//! `cmd.exe` started (e.g. `ping -t`), not just the shell.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;

use crate::source::{Status, StreamWriter};

/// Kill-on-close job object holding a process tree.
#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for Job {}
#[cfg(windows)]
unsafe impl Sync for Job {}

#[cfg(windows)]
impl Job {
    fn new() -> Option<Job> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(h, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
            if ok == 0 {
                windows_sys::Win32::Foundation::CloseHandle(h);
                return None;
            }
            Some(Job(h))
        }
    }

    fn assign(&self, child: &Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(self.0, child.as_raw_handle() as _) != 0 }
    }

    fn terminate(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// A running local command feeding a stream source. Killed (with everything
/// it started) on drop.
pub struct ProcessFeed {
    child: Arc<Mutex<Option<Child>>>,
    stop: Arc<AtomicBool>,
    #[cfg(windows)]
    job: Option<Arc<Job>>,
}

impl ProcessFeed {
    /// Runs `command_line` through `cmd.exe /C` (or `sh -c`), without a console window.
    pub fn spawn(writer: Arc<StreamWriter>, command_line: &str) -> std::io::Result<ProcessFeed> {
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            let mut c = Command::new("cmd.exe");
            // raw_arg keeps quoting exactly as typed.
            c.arg("/D").arg("/S").arg("/C").raw_arg(format!("\"{command_line}\""));
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.arg("-c").arg(command_line);
            c
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        let job = Job::new().map(Arc::new);
        let mut child = cmd.spawn()?;
        #[cfg(windows)]
        let job = job.filter(|j| j.assign(&child));
        writer.set_status(Status::Live);
        let out = child.stdout.take().expect("stdout piped");
        let err = child.stderr.take().expect("stderr piped");
        let child = Arc::new(Mutex::new(Some(child)));
        let stop = Arc::new(AtomicBool::new(false));
        let w1 = writer.clone();
        let w2 = writer.clone();
        let t1 = thread::spawn(move || pump(out, &w1));
        let t2 = thread::spawn(move || pump(err, &w2));
        let (c2, s2) = (child.clone(), stop.clone());
        thread::spawn(move || {
            let _ = t1.join();
            let _ = t2.join();
            // Poll for the exit code without holding the lock while waiting,
            // so kill() never blocks behind this thread.
            let code = loop {
                let r = c2.lock().as_mut().map(|c| c.try_wait());
                match r {
                    Some(Ok(Some(st))) => break st.code(),
                    Some(Ok(None)) if !s2.load(Ordering::Acquire) => thread::sleep(Duration::from_millis(50)),
                    _ => break None,
                }
            };
            let msg = match code {
                Some(c) => format!("process exited with code {c}"),
                None => "process ended".to_string(),
            };
            let _ = writer.marker(&msg);
            writer.set_status(Status::Ended(msg));
        });
        Ok(ProcessFeed {
            child,
            stop,
            #[cfg(windows)]
            job,
        })
    }

    pub fn kill(&self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(windows)]
        if let Some(j) = &self.job {
            // Ends the whole tree (cmd.exe and everything it started).
            j.terminate();
        }
        if let Some(c) = self.child.lock().as_mut() {
            let _ = c.kill();
        }
    }
}

impl Drop for ProcessFeed {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Copies whole lines so stdout and stderr do not interleave mid-line.
pub(crate) fn pump(r: impl Read, w: &StreamWriter) {
    let mut r = BufReader::with_capacity(64 * 1024, r);
    let mut line = Vec::with_capacity(1024);
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                // Batch whatever else is already buffered and complete.
                let buffered = r.buffer();
                if let Some(last_nl) = memchr::memrchr(b'\n', buffered) {
                    line.extend_from_slice(&buffered[..=last_nl]);
                    r.consume(last_nl + 1);
                }
                if w.append(&line).is_err() {
                    break;
                }
            }
        }
    }
}
