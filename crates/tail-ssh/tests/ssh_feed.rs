//! SSH feed against an in-process russh server: password and key auth,
//! host-key trust, streaming, reconnect after a dropped connection, and
//! remote exit. This exercises the client logic; compatibility with a
//! specific server product (e.g. Bitvise) still needs a real host.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use russh::keys::PublicKey;
use russh::server::{self, Auth, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use tail_core::{Engine, LogSource, SourceOptions, Status};
use tail_ssh::{FeedConfig, HostKeyStatus, HostKeyVerifier, SshAuth, SshFeed, SshTarget};

/// Keys made fresh for each run (none are kept in the repository): the
/// server's host key, and a client key saved in `dir`, encrypted with the
/// passphrase "secret".
fn test_keys(dir: &std::path::Path) -> (russh::keys::PrivateKey, PublicKey, PathBuf) {
    use russh::keys::ssh_key::LineEnding;
    use russh::keys::{Algorithm, PrivateKey};
    let mut rng = getrandom::rand_core::UnwrapErr(getrandom::SysRng);
    let host = PrivateKey::random(&mut rng, Algorithm::Ed25519).unwrap();
    let client = PrivateKey::random(&mut rng, Algorithm::Ed25519).unwrap();
    let public = client.public_key().clone();
    let file = dir.join("client_ed25519");
    let encrypted = client.encrypt(&mut getrandom::SysRng, "secret").unwrap();
    std::fs::write(&file, encrypted.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
    (host, public, file)
}

#[derive(Clone)]
struct TestServer {
    client_key: PublicKey,
    commands: Arc<Mutex<Vec<String>>>,
    handles: Arc<Mutex<Vec<server::Handle>>>,
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "tester" && password == "pw" { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        Ok(if user == "tester" && key.public_key.key_data() == self.client_key.key_data() { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, _c: Channel<Msg>, reply: server::ChannelOpenHandle, session: &mut Session) -> Result<(), Self::Error> {
        self.handles.lock().push(session.handle());
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).into_owned();
        self.commands.lock().push(cmd.clone());
        session.channel_success(channel)?;
        let h = session.handle();
        tokio::spawn(async move {
            if let Some(code) = cmd.strip_prefix("exit ") {
                let _ = h.data(channel, b"last words\n".to_vec()).await;
                let _ = h.exit_status_request(channel, code.trim().parse().unwrap_or(1)).await;
                let _ = h.eof(channel).await;
                let _ = h.close(channel).await;
                return;
            }
            // "lines N": print the tail, then keep printing like a growing log.
            for i in 0.. {
                if h.data(channel, format!("[{cmd}] line {i}\n").into_bytes()).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        Ok(())
    }
}

struct Server {
    port: u16,
    commands: Arc<Mutex<Vec<String>>>,
    handles: Arc<Mutex<Vec<server::Handle>>>,
    /// Client key file (passphrase "secret").
    client_key_file: PathBuf,
    _keys: tempfile::TempDir,
    _rt: tokio::runtime::Runtime,
}

fn start_server() -> Server {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (host_key, client_key, client_key_file) = test_keys(keys.path());
    let commands = Arc::new(Mutex::new(Vec::new()));
    let handles = Arc::new(Mutex::new(Vec::new()));
    let mut srv = TestServer { client_key, commands: commands.clone(), handles: handles.clone() };
    let config = Arc::new(server::Config { keys: vec![host_key], auth_rejection_time: Duration::from_millis(10), auth_rejection_time_initial: Some(Duration::ZERO), ..Default::default() });
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    rt.spawn(async move {
        let _ = srv.run_on_socket(config, &listener).await;
    });
    Server { port, commands, handles, client_key_file, _keys: keys, _rt: rt }
}

struct CountingVerifier {
    calls: AtomicUsize,
    accept: bool,
}
impl HostKeyVerifier for CountingVerifier {
    fn verify(&self, _: &str, _: u16, alg: &str, fp: &str, status: HostKeyStatus) -> bool {
        assert_eq!(status, HostKeyStatus::Unknown);
        assert!(alg.contains("ed25519"), "{alg}");
        assert!(fp.starts_with("SHA256:"), "{fp}");
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.accept
    }
}

fn wait_for(what: &str, secs: u64, mut cond: impl FnMut() -> bool) {
    let t = Instant::now();
    while !cond() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn text(s: &LogSource) -> Vec<String> {
    let n = s.snapshot().line_count;
    s.read_lines(0, n as usize).iter().map(|l| l.to_string()).collect()
}

fn config(port: u16, auth: SshAuth, known: PathBuf, verifier: Arc<dyn HostKeyVerifier>, cmd: &str) -> FeedConfig {
    FeedConfig {
        target: SshTarget { host: "127.0.0.1".into(), port, user: "tester".into(), auth, keepalive: Some(Duration::from_secs(5)), connect_timeout: Duration::from_secs(5) },
        command: cmd.into(),
        reconnect_command: format!("{cmd} (reconnect)"),
        known_hosts: known,
        verifier,
        max_backoff: Duration::from_secs(1),
    }
}

#[test]
fn password_auth_streams_and_reconnects_after_drop() {
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    let known = dir.path().join("known_hosts");
    let v = Arc::new(CountingVerifier { calls: AtomicUsize::new(0), accept: true });
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let feed = SshFeed::start(w, config(srv.port, SshAuth::Password("pw".into()), known.clone(), v.clone(), "tail"));

    wait_for("live + lines", 10, || src.snapshot().status == Status::Live && src.snapshot().line_count >= 5);
    assert!(text(&src)[0].starts_with("[tail] line 0"));
    assert_eq!(v.calls.load(Ordering::SeqCst), 1, "unknown host asked once");
    assert!(std::fs::read_to_string(&known).unwrap().contains("ssh-ed25519"), "host key learned");

    // Server drops every connection: the feed must reconnect by itself and
    // use the reconnect command, with a marker line in between.
    let hs: Vec<_> = srv.handles.lock().drain(..).collect();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for h in hs {
        let _ = rt.block_on(h.disconnect(russh::Disconnect::ByApplication, "test drop".into(), "en".into()));
    }
    wait_for("reconnected output", 15, || text(&src).iter().any(|l| l.starts_with("[tail (reconnect)] line")));
    let t = text(&src);
    assert!(t.iter().any(|l| l.contains("connection lost")), "{t:?}");
    assert!(t.iter().any(|l| l.contains("reconnected")), "{t:?}");
    assert_eq!(v.calls.load(Ordering::SeqCst), 1, "known host is not asked again");
    assert_eq!(srv.commands.lock().clone(), vec!["tail".to_string(), "tail (reconnect)".to_string()]);
    wait_for("live again", 10, || src.snapshot().status == Status::Live);

    drop(feed);
    wait_for("ended", 5, || matches!(src.snapshot().status, Status::Ended(_)));
}

#[test]
fn key_file_with_passphrase() {
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(CountingVerifier { calls: AtomicUsize::new(0), accept: true });
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let auth = SshAuth::Key { path: srv.client_key_file.clone(), passphrase: Some("secret".into()) };
    let _feed = SshFeed::start(w, config(srv.port, auth, dir.path().join("kh"), v, "tail"));
    wait_for("lines", 10, || src.snapshot().line_count >= 3);
}

#[test]
fn wrong_password_is_fatal_not_retried() {
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(CountingVerifier { calls: AtomicUsize::new(0), accept: true });
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let _feed = SshFeed::start(w, config(srv.port, SshAuth::Password("nope".into()), dir.path().join("kh"), v, "tail"));
    wait_for("error", 10, || matches!(src.snapshot().status, Status::Error(_)));
    let Status::Error(e) = src.snapshot().status else { unreachable!() };
    assert!(e.contains("authentication failed"), "{e}");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(srv.commands.lock().is_empty());
    assert!(matches!(src.snapshot().status, Status::Error(_)), "no retry loop");
}

#[test]
fn untrusted_host_key_refuses_connection() {
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(CountingVerifier { calls: AtomicUsize::new(0), accept: false });
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let _feed = SshFeed::start(w, config(srv.port, SshAuth::Password("pw".into()), dir.path().join("kh"), v, "tail"));
    wait_for("error", 10, || matches!(src.snapshot().status, Status::Error(_)));
    let Status::Error(e) = src.snapshot().status else { unreachable!() };
    assert!(e.contains("host key not trusted"), "{e}");
    assert!(srv.commands.lock().is_empty(), "nothing executed on an untrusted host");
}

/// Records what it was asked about, and refuses.
struct StatusVerifier(Mutex<Vec<HostKeyStatus>>);
impl HostKeyVerifier for StatusVerifier {
    fn verify(&self, _: &str, _: u16, _: &str, _: &str, status: HostKeyStatus) -> bool {
        self.0.lock().push(status);
        false
    }
}

#[test]
fn a_known_host_offering_another_kind_of_key_is_flagged() {
    use russh::keys::PrivateKey;
    use russh::keys::ssh_key::{Algorithm, EcdsaCurve};
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    // The host is trusted with an ECDSA key; the server offers its Ed25519 key.
    let mut rng = getrandom::rand_core::UnwrapErr(getrandom::SysRng);
    let other = PrivateKey::random(&mut rng, Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }).unwrap();
    let known = dir.path().join("kh");
    std::fs::write(&known, format!("[127.0.0.1]:{} {}\n", srv.port, other.public_key().to_openssh().unwrap())).unwrap();
    let v = Arc::new(StatusVerifier(Mutex::new(Vec::new())));
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let _feed = SshFeed::start(w, config(srv.port, SshAuth::Password("pw".into()), known.clone(), v.clone(), "tail"));
    wait_for("error", 10, || matches!(src.snapshot().status, Status::Error(_)));
    assert_eq!(*v.0.lock(), vec![HostKeyStatus::OtherType]);
    let Status::Error(e) = src.snapshot().status else { unreachable!() };
    assert!(e.contains("new kind of host key not trusted"), "{e}");
    assert!(srv.commands.lock().is_empty(), "nothing executed");
    assert_eq!(std::fs::read_to_string(&known).unwrap().lines().count(), 1, "nothing learned");
}

#[test]
fn remote_exit_ends_the_stream() {
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(CountingVerifier { calls: AtomicUsize::new(0), accept: true });
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let _feed = SshFeed::start(w, config(srv.port, SshAuth::Password("pw".into()), dir.path().join("kh"), v, "exit 4"));
    wait_for("ended", 10, || matches!(src.snapshot().status, Status::Ended(_)));
    let t = text(&src);
    assert_eq!(t[0], "last words");
    assert!(t.last().unwrap().contains("exited with code 4"), "{t:?}");
}

#[test]
fn unreachable_host_keeps_retrying() {
    // Port 9 on localhost: connection refused.
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(CountingVerifier { calls: AtomicUsize::new(0), accept: true });
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let _feed = SshFeed::start(w, config(9, SshAuth::Password("pw".into()), dir.path().join("kh"), v, "tail"));
    wait_for("reconnecting attempt 2", 10, || matches!(src.snapshot().status, Status::Reconnecting { attempt, .. } if attempt >= 2));
}

struct SlowVerifier;
impl HostKeyVerifier for SlowVerifier {
    fn verify(&self, _: &str, _: u16, _: &str, _: &str, _: HostKeyStatus) -> bool {
        std::thread::sleep(Duration::from_secs(3));
        true
    }
}

#[test]
fn connect_timeout_pauses_while_user_decides_on_host_key() {
    let srv = start_server();
    let dir = tempfile::tempdir().unwrap();
    let eng = Engine::new();
    let w = eng.open_stream("remote", SourceOptions::default()).unwrap();
    let src = w.source().clone();
    let mut cfg = config(srv.port, SshAuth::Password("pw".into()), dir.path().join("kh"), Arc::new(SlowVerifier), "tail");
    cfg.target.connect_timeout = Duration::from_secs(1);
    let _feed = SshFeed::start(w, cfg);
    wait_for("live after a slow answer", 10, || src.snapshot().status == Status::Live);
    assert_eq!(srv.commands.lock().len(), 1, "no reconnect happened while waiting");
}
