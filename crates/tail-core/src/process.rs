//! Local command sources: a process whose stdout/stderr is the stream.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;

use parking_lot::Mutex;

use crate::source::{Status, StreamWriter};

/// A running local command feeding a stream source. Killed on drop.
pub struct ProcessFeed {
    child: Arc<Mutex<Option<Child>>>,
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
        let mut child = cmd.spawn()?;
        writer.set_status(Status::Live);
        let out = child.stdout.take().expect("stdout piped");
        let err = child.stderr.take().expect("stderr piped");
        let child = Arc::new(Mutex::new(Some(child)));
        let w1 = writer.clone();
        let w2 = writer.clone();
        let t1 = thread::spawn(move || pump(out, &w1));
        let t2 = thread::spawn(move || pump(err, &w2));
        let c2 = child.clone();
        thread::spawn(move || {
            let _ = t1.join();
            let _ = t2.join();
            let code = c2.lock().as_mut().and_then(|c| c.wait().ok()).and_then(|s| s.code());
            let msg = match code {
                Some(c) => format!("process exited with code {c}"),
                None => "process ended".to_string(),
            };
            let _ = writer.marker(&msg);
            writer.set_status(Status::Ended(msg));
        });
        Ok(ProcessFeed { child })
    }

    pub fn kill(&self) {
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
