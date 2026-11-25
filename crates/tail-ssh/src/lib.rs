//! SSH command streams: runs a command on a remote host over an exec
//! channel (no terminal) and feeds its output into a stream source.
//!
//! One background thread with its own small Tokio runtime per feed.
//! Connection-level failures reconnect with backoff; a remote command that
//! exits on its own ends the stream (the user can restart it).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect, client};
use tail_core::{Status, StreamWriter};
use tokio::sync::Notify;

#[derive(Clone, Debug)]
pub enum SshAuth {
    Password(String),
    Key { path: PathBuf, passphrase: Option<String> },
}

#[derive(Clone, Debug)]
pub struct SshTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// Keepalive interval; the connection is considered dead after 3 missed replies.
    pub keepalive: Option<Duration>,
    pub connect_timeout: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// Not in known_hosts yet.
    Unknown,
    /// Differs from the recorded key: possible man-in-the-middle.
    Changed,
    /// The host is known with a key of another type, and now offers this
    /// one: a changed server setup, or someone intercepting.
    OtherType,
}

/// Decides whether to trust a host key. May block (e.g. waiting for a dialog).
pub trait HostKeyVerifier: Send + Sync {
    fn verify(&self, host: &str, port: u16, algorithm: &str, fingerprint: &str, status: HostKeyStatus) -> bool;
}

/// Trusts nothing that is not already recorded.
pub struct RejectUnknown;
impl HostKeyVerifier for RejectUnknown {
    fn verify(&self, _: &str, _: u16, _: &str, _: &str, _: HostKeyStatus) -> bool {
        false
    }
}

#[derive(Clone)]
pub struct FeedConfig {
    pub target: SshTarget,
    /// Command for the first run.
    pub command: String,
    /// Command after a reconnect (e.g. with `-Tail 0` so old lines are not repeated).
    pub reconnect_command: String,
    pub known_hosts: PathBuf,
    pub verifier: Arc<dyn HostKeyVerifier>,
    pub max_backoff: Duration,
}

/// A running SSH stream. Dropping it closes the channel and the connection.
pub struct SshFeed {
    stop: Arc<AtomicBool>,
    notify: Arc<Notify>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SshFeed {
    pub fn start(writer: Arc<StreamWriter>, cfg: FeedConfig) -> SshFeed {
        let stop = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let (s2, n2) = (stop.clone(), notify.clone());
        let thread = std::thread::Builder::new()
            .name("tail-ssh".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
                rt.block_on(run(writer, cfg, s2, n2));
            })
            .expect("spawn ssh thread");
        SshFeed { stop, notify, thread: Some(thread) }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.notify.notify_waiters();
        self.notify.notify_one();
    }
}

impl Drop for SshFeed {
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            // Do not block the UI thread for long on a hung network.
            let deadline = Instant::now() + Duration::from_secs(2);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

enum Outcome {
    /// Stop requested.
    Stopped,
    /// The remote command exited by itself.
    Exited(Option<u32>),
    /// Connection or channel failure; retry.
    Lost(String),
    /// Authentication or host key problem; retrying will not help.
    Fatal(String),
}

async fn run(writer: Arc<StreamWriter>, cfg: FeedConfig, stop: Arc<AtomicBool>, notify: Arc<Notify>) {
    let mut attempt: u32 = 0;
    let mut ever_connected = false;
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        writer.set_status(if attempt == 0 { Status::Connecting } else { Status::Reconnecting { attempt, error: String::new() } });
        let command = if ever_connected { &cfg.reconnect_command } else { &cfg.command };
        let started = Instant::now();
        let outcome = session(&writer, &cfg, command, &stop, &notify, &mut ever_connected).await;
        match outcome {
            Outcome::Stopped => {
                writer.set_status(Status::Ended("closed".into()));
                break;
            }
            Outcome::Exited(code) => {
                let msg = match code {
                    Some(c) => format!("remote command exited with code {c}"),
                    None => "remote command ended".into(),
                };
                let _ = writer.marker(&msg);
                writer.set_status(Status::Ended(msg));
                break;
            }
            Outcome::Fatal(e) => {
                let _ = writer.marker(&e);
                writer.set_status(Status::Error(e));
                break;
            }
            Outcome::Lost(e) => {
                if started.elapsed() > Duration::from_secs(30) {
                    attempt = 0; // it worked for a while: restart the backoff
                }
                attempt += 1;
                let wait = backoff(attempt, cfg.max_backoff);
                let _ = writer.marker(&format!("connection lost: {e}; reconnecting in {}s", wait.as_secs()));
                writer.set_status(Status::Reconnecting { attempt, error: e });
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = notify.notified() => {}
                }
            }
        }
    }
}

fn backoff(attempt: u32, max: Duration) -> Duration {
    let secs = 1u64 << attempt.saturating_sub(1).min(5);
    Duration::from_secs(secs).min(max.max(Duration::from_secs(1)))
}

struct Handler {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    verifier: Arc<dyn HostKeyVerifier>,
    /// Why the key was refused (read after `connect` fails).
    rejected: Arc<parking_lot::Mutex<Option<String>>>,
    /// True while the user is being asked about the host key; the connect
    /// timeout does not run during that time.
    prompting: Arc<AtomicBool>,
}

impl client::Handler for Handler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let pk: &PublicKey = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key,
            PublicKeyOrCertificate::Certificate(_) => {
                *self.rejected.lock() = Some("host certificates are not supported".into());
                return Ok(false);
            }
        };
        let fp = pk.fingerprint(HashAlg::Sha256).to_string();
        let alg = pk.algorithm().to_string();
        let status = match russh::keys::check_known_hosts_path(&self.host, self.port, pk, &self.known_hosts) {
            Ok(true) => return Ok(true),
            // russh reports a recorded key of another type as "not known":
            // say so, rather than asking as if it were a first connection.
            Ok(false) if russh::keys::known_hosts::known_host_keys_path(&self.host, self.port, &self.known_hosts).is_ok_and(|k| !k.is_empty()) => HostKeyStatus::OtherType,
            Ok(false) => HostKeyStatus::Unknown,
            Err(russh::keys::Error::KeyChanged { .. }) => HostKeyStatus::Changed,
            Err(e) => {
                *self.rejected.lock() = Some(format!("cannot read known_hosts: {e}"));
                return Ok(false);
            }
        };
        let (h, p, v) = (self.host.clone(), self.port, self.verifier.clone());
        let (a2, f2) = (alg.clone(), fp.clone());
        self.prompting.store(true, Ordering::Release);
        let ok = tokio::task::spawn_blocking(move || v.verify(&h, p, &a2, &f2, status)).await.unwrap_or(false);
        self.prompting.store(false, Ordering::Release);
        if !ok {
            *self.rejected.lock() = Some(match status {
                HostKeyStatus::Unknown => format!("host key not trusted ({alg} {fp})"),
                HostKeyStatus::OtherType => format!("new kind of host key not trusted ({alg} {fp})"),
                HostKeyStatus::Changed => format!("HOST KEY CHANGED for {}:{} ({alg} {fp}); refusing to connect", self.host, self.port),
            });
            return Ok(false);
        }
        if status != HostKeyStatus::Changed
            && let Err(e) = russh::keys::known_hosts::learn_known_hosts_path(&self.host, self.port, pk, &self.known_hosts)
        {
            *self.rejected.lock() = Some(format!("cannot save known_hosts: {e}"));
            return Ok(false);
        }
        Ok(true)
    }
}

async fn session(writer: &StreamWriter, cfg: &FeedConfig, command: &str, stop: &AtomicBool, notify: &Notify, ever_connected: &mut bool) -> Outcome {
    let t = &cfg.target;
    let config = Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: t.keepalive,
        keepalive_max: 3,
        ..Default::default()
    });
    let rejected = Arc::new(parking_lot::Mutex::new(None::<String>));
    let prompting = Arc::new(AtomicBool::new(false));
    let handler = Handler { host: t.host.clone(), port: t.port, known_hosts: cfg.known_hosts.clone(), verifier: cfg.verifier.clone(), rejected: rejected.clone(), prompting: prompting.clone() };
    let mut connect = Box::pin(client::connect(config, (t.host.as_str(), t.port), handler));
    // Connect timeout that pauses while a host key question is open.
    let tick = Duration::from_millis(250);
    let mut waited = Duration::ZERO;
    let result = loop {
        tokio::select! {
            r = &mut connect => break r,
            _ = tokio::time::sleep(tick) => {
                if !prompting.load(Ordering::Acquire) {
                    waited += tick;
                    if waited >= t.connect_timeout {
                        return Outcome::Lost(format!("connect timed out after {}s", t.connect_timeout.as_secs()));
                    }
                }
            }
            _ = notify.notified() => return Outcome::Stopped,
        }
    };
    let mut handle = match result {
        Err(russh::Error::UnknownKey) => {
            return Outcome::Fatal(rejected.lock().clone().unwrap_or_else(|| "host key rejected".into()));
        }
        Err(e) => {
            if let Some(r) = rejected.lock().clone() {
                return Outcome::Fatal(r);
            }
            return classify(e);
        }
        Ok(h) => h,
    };
    if stop.load(Ordering::Acquire) {
        return Outcome::Stopped;
    }

    let auth = match &t.auth {
        SshAuth::Password(pw) => handle.authenticate_password(&t.user, pw).await,
        SshAuth::Key { path, passphrase } => {
            let key = match russh::keys::load_secret_key(path, passphrase.as_deref()) {
                Ok(k) => k,
                Err(e) => return Outcome::Fatal(format!("cannot load key {}: {e}", path.display())),
            };
            let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
            handle.authenticate_publickey(&t.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await
        }
    };
    match auth {
        Ok(r) if r.success() => {}
        Ok(_) => return Outcome::Fatal(format!("authentication failed for {}@{}", t.user, t.host)),
        Err(e) => return classify(e),
    }

    let mut channel = match handle.channel_open_session().await {
        Ok(c) => c,
        Err(e) => return classify(e),
    };
    if let Err(e) = channel.exec(true, command).await {
        return classify(e);
    }
    if *ever_connected {
        let _ = writer.marker("reconnected");
    }
    *ever_connected = true;
    writer.set_status(Status::Live);

    let mut exit: Option<u32> = None;
    let outcome = loop {
        tokio::select! {
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    if writer.append(&data).is_err() {
                        break Outcome::Fatal("cannot write stream buffer".into());
                    }
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    let _ = writer.append(&data);
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                    let _ = writer.marker(&format!("remote command killed by signal {signal_name:?}"));
                    exit = Some(255);
                }
                Some(ChannelMsg::Eof) => {}
                Some(ChannelMsg::Close) | None => {
                    break match exit {
                        Some(c) => Outcome::Exited(Some(c)),
                        None if handle.is_closed() => Outcome::Lost("connection closed".into()),
                        None => Outcome::Exited(None),
                    };
                }
                Some(_) => {}
            },
            _ = notify.notified() => {
                if stop.load(Ordering::Acquire) {
                    break Outcome::Stopped;
                }
            }
        }
    };
    // Closing the channel ends the remote command on servers that tie the
    // process to the channel; disconnect either way.
    let _ = channel.close().await;
    let _ = handle.disconnect(Disconnect::ByApplication, "closed by Tailpane", "en").await;
    outcome
}

fn classify(e: russh::Error) -> Outcome {
    use russh::Error as E;
    match e {
        E::NotAuthenticated | E::NoAuthMethod | E::UnknownKey | E::KeyChanged { .. } => Outcome::Fatal(e.to_string()),
        other => Outcome::Lost(other.to_string()),
    }
}

/// Replaces the `lines` parameter for reconnects so old output is not repeated.
pub fn reconnect_params(params: &std::collections::HashMap<String, String>) -> std::collections::HashMap<String, String> {
    let mut p = params.clone();
    if p.contains_key("lines") {
        p.insert("lines".into(), "0".into());
    }
    p
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    #[test]
    fn reconnect_zeroes_lines_but_keeps_tail() {
        // `lines`: the plain snippets skip old output after a reconnect.
        // `tail`: the rotating-log snippet starts over with the last lines.
        let p: HashMap<String, String> = [("lines".into(), "200".into()), ("tail".into(), "300".into()), ("path".into(), "x".into())].into();
        let r = super::reconnect_params(&p);
        assert_eq!(r["lines"], "0");
        assert_eq!(r["tail"], "300");
        assert_eq!(r["path"], "x");
    }
}
