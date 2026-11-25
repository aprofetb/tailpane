//! Runtime side of a session: the source, whatever feeds it, and the
//! settings snapshot the views read.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::*;
use tail_app::credentials;
use tail_app::remote::{AuthMethod, HostsFile, render_template};
use tail_app::{Session, Settings, SourceSpec};
use tail_core::{Engine, LogSource, ProcessFeed, Shortener};
use tail_ssh::{FeedConfig, HostKeyStatus, HostKeyVerifier, SshAuth, SshFeed, SshTarget};

use crate::highlight::{self, CompiledRule};

/// Settings plus derived values every view needs while rendering.
pub struct UiConfig {
    pub settings: Settings,
    pub rules: Arc<Vec<CompiledRule>>,
    pub rule_errors: Vec<String>,
    /// The enabled "Shorten lines" rules (empty when there are none).
    pub shorten: Arc<Shortener>,
    pub shorten_errors: Vec<String>,
    /// Verified monospace family (falls back if the configured one is missing).
    pub mono_family: SharedString,
}

impl Global for UiConfig {}

/// "All panes" find and filter: the text and options the panes and floating
/// copies of the main window share while the toggle in a find or filter bar
/// is on. A view takes a change over when it is next drawn, so hidden tabs
/// do no work and pick the search up when they come into view.
#[derive(Clone, Default)]
pub struct SharedSearch {
    /// Goes up with every change.
    pub version: u64,
    /// Find text and options (`None` = each pane finds on its own).
    pub find: Option<(String, tail_core::MatchOptions)>,
    /// Version at which the shared find was closed together with its bars.
    pub find_closed: u64,
    /// The last "next / previous" (version it was asked at, forward).
    pub step: Option<(u64, bool)>,
    /// Filter texts and options (`None` = each pane filters on its own).
    pub filter: Option<tail_app::FilterState>,
    /// Version at which the shared filter was removed from every pane.
    pub filter_closed: u64,
}

impl Global for SharedSearch {}

impl UiConfig {
    pub fn new(settings: Settings, cx: &App) -> UiConfig {
        let (rules, rule_errors) = highlight::compile(&settings.highlight_rules);
        let (shorten, shorten_errors) = Shortener::new(settings.shorten_rules.iter().filter(|r| r.enabled).map(|r| (r.pattern.as_str(), r.show_as.as_str())));
        let mono_family = pick_font(&settings.font_family, cx);
        UiConfig { settings, rules: Arc::new(rules), rule_errors, shorten: Arc::new(shorten), shorten_errors, mono_family }
    }
    pub fn row_height(&self) -> f32 {
        (self.settings.font_size * self.settings.line_height).round().max(8.0)
    }
    /// Approximate advance of one monospace character.
    pub fn char_width(&self) -> f32 {
        self.settings.font_size * 0.6
    }
}

/// GPUI panics on a font family that is not installed, so check first.
pub fn pick_font(wanted: &str, cx: &App) -> SharedString {
    let names = cx.text_system().all_font_names();
    for cand in [wanted, "Cascadia Mono", "Cascadia Code", "Consolas", "Courier New"] {
        if names.iter().any(|n| n.eq_ignore_ascii_case(cand)) {
            return cand.to_string().into();
        }
    }
    names.first().cloned().unwrap_or_else(|| "Courier New".into()).into()
}

pub enum Feed {
    None,
    Process(ProcessFeed),
    Ssh(SshFeed),
}

/// Coalesces wake-ups from background threads into at most one pending message.
pub struct UiWaker {
    pending: AtomicBool,
    tx: flume::Sender<()>,
}

impl UiWaker {
    pub fn new() -> (Arc<UiWaker>, flume::Receiver<()>) {
        let (tx, rx) = flume::bounded(1);
        (Arc::new(UiWaker { pending: AtomicBool::new(false), tx }), rx)
    }
    pub fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            let _ = self.tx.try_send(());
        }
    }
    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

/// A host key question for the UI; the SSH thread waits for the answer.
pub struct HostKeyRequest {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub status: HostKeyStatus,
    pub reply: std::sync::mpsc::Sender<bool>,
}

pub struct UiVerifier {
    pub tx: flume::Sender<HostKeyRequest>,
}

impl HostKeyVerifier for UiVerifier {
    fn verify(&self, host: &str, port: u16, algorithm: &str, fingerprint: &str, status: HostKeyStatus) -> bool {
        let (rtx, rrx) = std::sync::mpsc::channel();
        let req = HostKeyRequest { host: host.into(), port, algorithm: algorithm.into(), fingerprint: fingerprint.into(), status, reply: rtx };
        if self.tx.send(req).is_err() {
            return false;
        }
        rrx.recv_timeout(Duration::from_secs(600)).unwrap_or(false)
    }
}

/// Opens the source for a session and starts whatever feeds it.
pub fn open(session: &Session, settings: &Settings, hosts: &HostsFile, engine: &Engine, verifier: Arc<dyn HostKeyVerifier>) -> Result<(Arc<LogSource>, Feed), String> {
    let opts = settings.source_options(session.encoding.as_deref());
    if session.held {
        // An imported tab that runs something: not started until Run.
        let label = session.display_title(|id| hosts.host(id).map(|h| h.name.clone()));
        let w = engine.open_stream(label, opts).map_err(|e| format!("cannot create stream buffer: {e}"))?;
        w.set_status(tail_core::Status::Held);
        return Ok((w.source().clone(), Feed::None));
    }
    match &session.spec {
        SourceSpec::File { path } => Ok((engine.open_file(path, opts), Feed::None)),
        SourceSpec::Rotating { folder, pattern } => Ok((engine.open_rotating(folder, pattern.clone(), opts), Feed::None)),
        SourceSpec::Command { command_line } => {
            let label = session.display_title(|_| None);
            let w = engine.open_stream(label, opts).map_err(|e| format!("cannot create stream buffer: {e}"))?;
            let src = w.source().clone();
            match ProcessFeed::spawn(w.clone(), command_line) {
                Ok(f) => Ok((src, Feed::Process(f))),
                Err(e) => {
                    w.set_status(tail_core::Status::Error(format!("cannot start command: {e}")));
                    Ok((src, Feed::None))
                }
            }
        }
        SourceSpec::Ssh { host_id, template, params, .. } => {
            let label = session.display_title(|id| hosts.host(id).map(|h| h.name.clone()));
            let w = engine.open_stream(label, opts).map_err(|e| format!("cannot create stream buffer: {e}"))?;
            let src = w.source().clone();
            let Some(host) = hosts.host(host_id) else {
                w.set_status(tail_core::Status::Error("host profile was deleted".into()));
                return Ok((src, Feed::None));
            };
            let secret = credentials::load(&host.credential_target()).ok().flatten();
            let auth = match &host.auth {
                AuthMethod::Password => match secret {
                    Some(p) => SshAuth::Password(p),
                    None => {
                        w.set_status(tail_core::Status::Error(format!("no password saved for {}; edit the host to set one", host.name)));
                        return Ok((src, Feed::None));
                    }
                },
                AuthMethod::KeyFile { path } => SshAuth::Key { path: path.clone(), passphrase: secret },
            };
            // The rotating preset's reset sequence: only with this tab's token.
            let token = tail_app::remote::random_token();
            let bound = tail_app::remote::bind_controls(template, &token);
            if bound.is_some() {
                w.enable_controls(&token);
            }
            let template = bound.as_deref().unwrap_or(template);
            let cfg = FeedConfig {
                target: SshTarget {
                    host: host.host.clone(),
                    port: host.port,
                    user: host.user.clone(),
                    auth,
                    keepalive: (host.keepalive_secs > 0).then(|| Duration::from_secs(host.keepalive_secs)),
                    connect_timeout: Duration::from_secs(15),
                },
                command: render_template(template, params),
                reconnect_command: render_template(template, &tail_ssh::reconnect_params(params)),
                known_hosts: tail_app::paths::known_hosts_file(),
                verifier,
                max_backoff: Duration::from_secs(30),
            };
            Ok((src, Feed::Ssh(SshFeed::start(w, cfg))))
        }
    }
}

/// Changes settings, recomputing derived values; observers save and apply them.
pub fn update_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let mut s = cx.global::<UiConfig>().settings.clone();
    f(&mut s);
    s.sanitize();
    let cfg = UiConfig::new(s, cx);
    cx.set_global(cfg);
}
