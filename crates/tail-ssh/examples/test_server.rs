//! Local SSH server for manual UI testing (NOT for real use).
//! Listens on 127.0.0.1:<port> (default 2299; pass a port as the first argument),
//! user "tester", password "pw" (or the test key).
//! Any command prints "[command] line N" every 200 ms; "exit N" exits with N.
//! Run: cargo run -p tail-ssh --example test_server [port]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use russh::keys::PublicKey;
use russh::server::{self, Auth, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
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
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
        Ok(())
    }
}


#[tokio::main]
async fn main() {
    let host_key = russh::keys::load_secret_key(fixture("host_ed25519"), None).unwrap();
    let client_key = russh::keys::load_public_key(fixture("client_ed25519.pub")).unwrap();
    let mut srv = TestServer { client_key, commands: Arc::new(Mutex::new(Vec::new())), handles: Arc::new(Mutex::new(Vec::new())) };
    let config = Arc::new(server::Config { keys: vec![host_key], ..Default::default() });
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(2299);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap_or_else(|e| panic!("cannot listen on 127.0.0.1:{port}: {e}"));
    println!("test SSH server on 127.0.0.1:{port} (user tester / password pw)");
    srv.run_on_socket(config, &listener).await.unwrap();
}
