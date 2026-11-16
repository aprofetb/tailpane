//! Root view: the global tab list (top or left), the grid of panes, the
//! title bar and status bar. Owns sessions and their runtime state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::layout::SavedLayout;
use tail_app::remote::HostsFile;
use tail_app::{Axis, DropZone, LayoutNode, PaneId, Session, SessionId, Settings, SourceSpec, TabPosition, Workspace};
use tail_core::{Engine, LogSource, Status};

use crate::actions::*;
use crate::live::{self, Feed, HostKeyRequest, UiConfig, UiVerifier, UiWaker};
use crate::logview::{LogView, LogViewEvent};

/// A tab being dragged (from the tab list or a pane header).
#[derive(Clone)]
pub struct DraggedTab {
    pub id: SessionId,
    pub title: SharedString,
}

struct DragGhost(SharedString);
impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div().px_3().py_1().rounded(px(6.)).bg(t.popover).border_1().border_color(t.drag_border).text_sm().text_color(t.popover_foreground).shadow_md().child(self.0.clone())
    }
}

/// A divider between two children of a split.
#[derive(Clone)]
pub struct DividerDrag {
    path: Vec<usize>,
    ix: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum DropTarget {
    Pane(PaneId),
    /// A whole edge of the grid.
    Root,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct DropHint {
    target: DropTarget,
    zone: DropZone,
}

struct Live {
    source: Arc<LogSource>,
    _feed: Feed,
    view: Entity<LogView>,
    /// Absolute line count already seen.
    seen: u64,
    /// The initial load has finished; growth after this counts as new lines.
    ready: bool,
    unread: u64,
    epoch: u64,
    /// Source version at the last screen update.
    version: u64,
    /// Absolute line count at the last screen update.
    last_abs: u64,
    /// Whether the source currently polls at the on-screen rate.
    fast_poll: Option<bool>,
    /// Local time the tab was opened (or last restarted).
    opened_at: String,
    _sub: Subscription,
}

pub struct TailApp {
    engine: Arc<Engine>,
    hosts: HostsFile,
    ws: Workspace,
    live: HashMap<SessionId, Live>,
    focused_pane: PaneId,
    drop_hint: Option<DropHint>,
    closed: Vec<Session>,
    verifier: Arc<UiVerifier>,
    show_settings: bool,
    settings_view: Option<Entity<crate::settings_view::SettingsView>>,
    save_task: Option<Task<()>>,
    last_update: std::time::Instant,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl TailApp {
    pub fn new(initial_paths: Vec<PathBuf>, open_rx: flume::Receiver<Vec<PathBuf>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let engine = Arc::new(Engine::new());
        let (waker, wake_rx) = UiWaker::new();
        {
            let w = waker.clone();
            engine.set_waker(Arc::new(move || w.wake()));
        }
        let (key_tx, key_rx) = flume::unbounded::<HostKeyRequest>();
        let verifier = Arc::new(UiVerifier { tx: key_tx });

        let settings = cx.global::<UiConfig>().settings.clone();
        let mut ws = match (&settings.startup_layout, settings.restore_session) {
            (Some(name), _) => SavedLayout::load(name).map(Workspace::from_saved).unwrap_or_else(|_| Workspace::load()),
            (None, true) => Workspace::load(),
            (None, false) => Workspace::default(),
        };
        ws.repair();
        let focused_pane = ws.active.as_ref().and_then(|a| ws.layout.pane_of(a)).unwrap_or_else(|| ws.layout.panes()[0].0);

        let mut tasks = Vec::new();
        // Background changes -> at most ~30 UI updates per second.
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            while wake_rx.recv_async().await.is_ok() {
                waker.clear();
                let Ok(ms) = this.update(cx, |this, cx| this.on_sources_changed(cx)) else {
                    break;
                };
                // Coalesce: whatever arrives during this pause is shown in one update.
                cx.background_executor().timer(Duration::from_millis(ms)).await;
            }
        }));
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Ok(req) = key_rx.recv_async().await {
                if this.update_in(cx, |_, window, cx| crate::dialogs::host_key_prompt(req, window, cx)).is_err() {
                    break;
                }
            }
        }));
        tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Ok(paths) = open_rx.recv_async().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.open_paths(paths, None, window, cx);
                        window.activate_window();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));

        let subs = vec![
            cx.observe_window_appearance(window, |_, window, cx| {
                if cx.global::<UiConfig>().settings.theme == "system" {
                    crate::theme::apply("system", Some(window), cx);
                }
            }),
            cx.observe_global_in::<UiConfig>(window, |this, window, cx| this.on_settings_changed(window, cx)),
        ];

        let mut app = TailApp {
            engine,
            hosts: HostsFile::load(),
            ws,
            live: HashMap::new(),
            focused_pane,
            drop_hint: None,
            closed: Vec::new(),
            verifier,
            show_settings: false,
            settings_view: None,
            save_task: None,
            last_update: std::time::Instant::now(),
            _tasks: tasks,
            _subs: subs,
        };
        let sessions = app.ws.sessions.clone();
        for s in &sessions {
            app.start_live(s, window, cx);
        }
        if !initial_paths.is_empty() {
            app.open_paths(initial_paths, None, window, cx);
        }
        cx.on_app_quit(|this, _cx| {
            this.save_now();
            async {}
        })
        .detach();
        app
    }

    // ------------------------------------------------------------ sessions

    fn settings<'a>(&self, cx: &'a App) -> &'a Settings {
        &cx.global::<UiConfig>().settings
    }

    fn start_live(&mut self, s: &Session, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx).clone();
        let (source, feed) = match live::open(s, &settings, &self.hosts, &self.engine, self.verifier.clone()) {
            Ok(x) => x,
            Err(e) => {
                window.push_notification(Notification::error(e).title(s.display_title(|_| None)), cx);
                return;
            }
        };
        let follow = s.follow && settings.follow_on_open;
        let id = s.id.clone();
        let view = cx.new(|cx| LogView::new(id.clone(), source.clone(), follow, s.wrap, s.zoom, cx));
        if let Some(f) = &s.filter {
            view.update(cx, |v, cx| v.open_filter(Some(f), window, cx));
        }
        let sid = id.clone();
        let sub = cx.subscribe_in(&view, window, move |this, _, ev: &LogViewEvent, _w, cx| match ev {
            LogViewEvent::Activated => {
                if let Some(p) = this.ws.layout.pane_of(&sid) {
                    this.focus_pane(p, cx);
                }
                this.refresh_unread(&sid, cx);
            }
            LogViewEvent::ReachedEnd => this.refresh_unread(&sid, cx),
            LogViewEvent::BarsChanged => cx.notify(),
            LogViewEvent::FilterChanged(f) => {
                if let Some(s) = this.ws.session_mut(&sid) {
                    s.filter = f.clone();
                }
                this.schedule_save(cx);
            }
            LogViewEvent::PrefsChanged { wrap, zoom } => {
                if let Some(s) = this.ws.session_mut(&sid) {
                    s.wrap = *wrap;
                    s.zoom = *zoom;
                }
                this.schedule_save(cx);
                cx.notify(); // pane header shows the zoom level
            }
        });
        let epoch = source.snapshot().reset_epoch;
        self.live.insert(id, Live { source, _feed: feed, view, seen: 0, ready: false, unread: 0, epoch, version: u64::MAX, last_abs: 0, fast_poll: None, opened_at: tail_core::time::local_hms(), _sub: sub });
        self.engine.kick();
    }

    /// Adds a session as a tab and shows it: in `target` if given, otherwise
    /// in an empty pane if there is one, otherwise in the focused pane.
    pub fn add_session(&mut self, s: Session, target: Option<PaneId>, window: &mut Window, cx: &mut Context<Self>) {
        // Opening a log brings the grid back if settings were showing.
        self.show_settings = false;
        let target = target.filter(|p| self.ws.layout.contains_pane(*p));
        // Re-opening the same source just shows the existing tab.
        if let Some(existing) = self.ws.sessions.iter().find(|x| x.spec == s.spec).map(|x| x.id.clone()) {
            if let Some(p) = target {
                let nid = self.next_pane_id();
                self.ws.layout.move_session(&existing, p, DropZone::Center, nid);
            }
            self.show_session(&existing, window, cx);
            return;
        }
        self.start_live(&s, window, cx);
        let id = self.ws.add(s);
        let target = target.unwrap_or_else(|| self.ws.layout.panes().into_iter().find(|p| p.1.is_none()).map(|p| p.0).unwrap_or(self.focused_pane));
        self.ws.layout.set_session(target, Some(id.clone()));
        self.focus_pane(target, cx);
        if let Some(l) = self.live.get(&id) {
            l.view.focus_handle(cx).focus(window, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Opens files as tabs; the first one goes into `target` if given.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>, target: Option<PaneId>, window: &mut Window, cx: &mut Context<Self>) {
        let mut target = target;
        for p in paths {
            if p.is_dir() {
                continue;
            }
            cx.update_global::<UiConfig, _>(|c, _| c.settings.remember_recent(p.clone()));
            self.add_session(Session::new(SourceSpec::File { path: p }), target.take(), window, cx);
        }
        let _ = self.settings(cx).save();
    }

    /// Shows an existing tab in `pane` (swapping if it is visible elsewhere).
    pub fn show_in_pane(&mut self, id: &SessionId, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let nid = self.next_pane_id();
        self.ws.layout.move_session(id, pane, DropZone::Center, nid);
        self.show_session(id, window, cx);
    }

    fn show_session(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let id_for_unread = id.clone();
        cx.defer_in(window, move |this, _, cx| this.refresh_unread(&id_for_unread, cx));
        let pane = match self.ws.layout.pane_of(id) {
            Some(p) => p,
            None => {
                self.ws.layout.set_session(self.focused_pane, Some(id.clone()));
                self.focused_pane
            }
        };
        self.focus_pane(pane, cx);
        if let Some(l) = self.live.get(id) {
            l.view.focus_handle(cx).focus(window, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn focus_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.focused_pane != pane {
            self.focused_pane = pane;
            self.ws.active = self.ws.layout.session_in(pane).cloned();
            cx.notify();
        } else {
            self.ws.active = self.ws.layout.session_in(pane).cloned();
        }
    }

    pub fn close_session(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let remote = self.ws.session(id).is_some_and(|s| s.spec.is_remote());
        let _ = (remote, window);
        if let Some(l) = self.live.remove(id) {
            self.engine.close(&l.source);
        }
        if let Some(s) = self.ws.session(id).cloned() {
            self.closed.push(s);
            if self.closed.len() > 20 {
                self.closed.remove(0);
            }
        }
        self.ws.remove(id);
        self.schedule_save(cx);
        cx.notify();
    }

    fn active_session(&self) -> Option<SessionId> {
        self.ws.layout.session_in(self.focused_pane).cloned()
    }

    fn cycle_tab(&mut self, dir: i64, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.ws.sessions.len() as i64;
        if n == 0 {
            return;
        }
        let cur = self.active_session().and_then(|a| self.ws.sessions.iter().position(|s| s.id == a)).map(|i| i as i64).unwrap_or(-1);
        let next = ((cur + dir).rem_euclid(n)) as usize;
        let id = self.ws.sessions[next].id.clone();
        self.show_session(&id, window, cx);
    }

    // ------------------------------------------------------------ updates

    /// Clears a tab's new-line count if it is on screen and at the end. Runs
    /// immediately on focus or scroll, not only when new lines arrive.
    fn refresh_unread(&mut self, id: &SessionId, cx: &mut Context<Self>) {
        let shown = self.ws.layout.pane_of(id).is_some();
        if let Some(l) = self.live.get_mut(id)
            && shown
            && l.unread > 0
            && l.view.read(cx).at_end()
        {
            let snap = l.source.snapshot();
            l.seen = snap.dropped_lines + snap.line_count;
            l.unread = 0;
            cx.notify();
        }
    }

    /// Updates unread counts and repaints changed panes. Returns how long to
    /// wait before the next update (adaptive when visible logs are very busy).
    fn on_sources_changed(&mut self, cx: &mut Context<Self>) -> u64 {
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(self.last_update).as_secs_f64().max(0.001);
        self.last_update = now;
        let mut new_visible: u64 = 0;
        let mut visible_rows: u64 = 0;
        let visible: Vec<SessionId> = self.ws.layout.panes().into_iter().filter_map(|p| p.1.cloned()).collect();
        let (fast_ms, slow_ms) = {
            let s = &cx.global::<UiConfig>().settings;
            (s.poll_interval_ms, s.hidden_poll_interval_ms)
        };
        let mut tabs_changed = false;
        let active = if cx.global::<UiConfig>().settings.show_status_bar { self.active_session() } else { None };
        for (id, l) in self.live.iter_mut() {
            let shown = visible.contains(id);
            if l.fast_poll != Some(shown) {
                l.fast_poll = Some(shown);
                l.source.set_poll_interval(Duration::from_millis(if shown { fast_ms } else { slow_ms }));
            }
            let version = l.source.version();
            // Also revisit tabs that still show a count while on screen.
            if version == l.version && !(shown && l.unread > 0) {
                continue;
            }
            l.version = version;
            let snap = l.source.snapshot();
            let abs = snap.dropped_lines + snap.line_count;
            let at_end = shown && l.view.read(cx).at_end();
            // Until the first full index is done, everything counts as existing content.
            let loading = snap.indexing.is_some() || matches!(snap.status, Status::Opening);
            let initialising = !l.ready || loading;
            if !loading {
                l.ready = true;
            }
            if snap.reset_epoch != l.epoch {
                l.epoch = snap.reset_epoch;
                l.seen = if at_end { abs } else { 0 };
            }
            if initialising || at_end {
                l.seen = abs;
            }
            if shown {
                new_visible += abs.saturating_sub(l.last_abs).min(10_000);
                visible_rows += l.view.read(cx).visible_rows();
            }
            l.last_abs = abs;
            let unread = abs.saturating_sub(l.seen.min(abs));
            if unread != l.unread || active.as_ref() == Some(id) {
                tabs_changed = true;
            }
            l.unread = unread;
            if shown {
                l.view.update(cx, |_, cx| cx.notify());
            }
        }
        // The root (tabs, status bar) only re-renders when something it shows changed.
        if tabs_changed {
            cx.notify();
        }
        // Drawing a new line costs text layout. Above the budget, show a new
        // screenful per update instead of every line (nobody can read that fast).
        let (base, budget) = {
            let s = &cx.global::<UiConfig>().settings;
            (s.ui_refresh_ms, s.busy_lines_per_sec as f64)
        };
        let rate = new_visible as f64 / elapsed;
        if rate > budget && visible_rows > 0 {
            ((visible_rows as f64 / budget) * 1000.0).clamp(base as f64, 1500.0) as u64
        } else {
            base
        }
    }

    fn on_settings_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.settings(cx).clone();
        crate::theme::apply(&s.theme, Some(window), cx);
        for (id, l) in &self.live {
            let enc = self.ws.session(id).and_then(|x| x.encoding.clone());
            let new = s.source_options(enc.as_deref());
            let old = l.source.options();
            let reload = old.encoding != new.encoding || old.strip_ansi != new.strip_ansi || old.max_line_bytes != new.max_line_bytes;
            l.source.set_options(new);
            if reload {
                l.source.reload();
            }
        }
        for l in self.live.values_mut() {
            l.fast_poll = None; // re-apply poll intervals
            l.view.update(cx, |_, cx| cx.notify());
        }
        self.engine.kick();
        let _ = s.save();
        cx.notify();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let _ = this.update(cx, |this, _| this.save_now());
        }));
    }

    fn save_now(&self) {
        if let Err(e) = self.ws.save() {
            eprintln!("saving workspace failed: {e}");
        }
    }

    // ------------------------------------------------------------ grid edits

    fn next_pane_id(&self) -> PaneId {
        self.ws.layout.max_id() + 1
    }

    fn split_focused(&mut self, zone: DropZone, cx: &mut Context<Self>) {
        let id = self.next_pane_id();
        self.ws.layout.split_pane(self.focused_pane, zone, id, None);
        self.focused_pane = id;
        self.ws.active = None;
        self.schedule_save(cx);
        cx.notify();
    }

    fn close_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        self.ws.layout.remove_pane(pane);
        if !self.ws.layout.contains_pane(self.focused_pane) {
            self.focused_pane = self.ws.layout.panes()[0].0;
        }
        self.ws.active = self.active_session();
        self.schedule_save(cx);
        cx.notify();
    }

    fn apply_preset(&mut self, mut layout: LayoutNode, cx: &mut Context<Self>) {
        // Keep what is on screen first, then other tabs in order.
        let mut order: Vec<SessionId> = self.ws.layout.panes().into_iter().filter_map(|p| p.1.cloned()).collect();
        for s in &self.ws.sessions {
            if !order.contains(&s.id) {
                order.push(s.id.clone());
            }
        }
        layout.fill_empty(order);
        self.ws.layout = layout;
        self.ws.layout_name = None;
        self.focused_pane = self.ws.layout.panes()[0].0;
        self.ws.active = self.active_session();
        self.schedule_save(cx);
        cx.notify();
    }

    fn drop_tab(&mut self, tab: &DraggedTab, hint: DropHint, window: &mut Window, cx: &mut Context<Self>) {
        let new_id = self.next_pane_id();
        match hint.target {
            DropTarget::Pane(p) => self.ws.layout.move_session(&tab.id, p, hint.zone, new_id),
            DropTarget::Root => self.ws.layout.split_root(hint.zone, new_id, Some(tab.id.clone())),
        }
        self.drop_hint = None;
        if let Some(p) = self.ws.layout.pane_of(&tab.id) {
            self.focused_pane = p;
        }
        self.ws.active = Some(tab.id.clone());
        if let Some(l) = self.live.get(&tab.id) {
            l.view.focus_handle(cx).focus(window, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn load_layout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match SavedLayout::load(name) {
            Ok(l) => {
                let new_ws = Workspace::from_saved(l);
                // Stop sessions that are not part of the layout; start the new ones.
                let keep: Vec<SessionId> = new_ws.sessions.iter().map(|s| s.id.clone()).collect();
                let gone: Vec<SessionId> = self.live.keys().filter(|k| !keep.contains(k)).cloned().collect();
                for id in gone {
                    if let Some(l) = self.live.remove(&id) {
                        self.engine.close(&l.source);
                    }
                }
                self.ws = new_ws;
                let sessions = self.ws.sessions.clone();
                for s in &sessions {
                    if !self.live.contains_key(&s.id) {
                        self.start_live(s, window, cx);
                    }
                }
                self.focused_pane = self.ws.layout.panes()[0].0;
                self.schedule_save(cx);
                cx.notify();
            }
            Err(e) => window.push_notification(Notification::error(format!("Cannot open layout: {e}")), cx),
        }
    }

    pub fn save_layout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        match self.ws.to_saved(name).save() {
            Ok(()) => {
                self.ws.layout_name = Some(name.to_string());
                window.push_notification(Notification::success(format!("Layout \"{name}\" saved")), cx);
            }
            Err(e) => window.push_notification(Notification::error(format!("Cannot save layout: {e}")), cx),
        }
        cx.notify();
    }

    pub fn hosts(&self) -> &HostsFile {
        &self.hosts
    }

    pub fn set_hosts(&mut self, h: HostsFile, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = h.save() {
            window.push_notification(Notification::error(format!("Cannot save hosts: {e}")), cx);
        }
        self.hosts = h;
        cx.notify();
    }

    pub fn rename_session(&mut self, id: &SessionId, title: String, cx: &mut Context<Self>) {
        if let Some(s) = self.ws.session_mut(id) {
            s.title = (!title.trim().is_empty()).then_some(title);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn set_session_encoding(&mut self, id: &SessionId, enc: Option<String>, cx: &mut Context<Self>) {
        let settings = self.settings(cx).clone();
        if let Some(s) = self.ws.session_mut(id) {
            s.encoding = enc.clone();
        }
        if let Some(l) = self.live.get(id) {
            l.source.set_options(settings.source_options(enc.as_deref()));
            l.source.reload();
            self.engine.kick();
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Restarts a session's feed (reconnect a remote, re-run a command, reopen a file).
    pub fn restart_session(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.ws.session(id).cloned() else { return };
        if let Some(l) = self.live.remove(id) {
            self.engine.close(&l.source);
        }
        self.start_live(&s, window, cx);
        cx.notify();
    }

    fn title_of(&self, s: &Session) -> String {
        s.display_title(|id| self.hosts.host(id).map(|h| h.name.clone()))
    }

    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        if !self.show_settings
            && let Some(sv) = &self.settings_view
        {
            sv.update(cx, |sv, cx| sv.leave_theme_editor(window, cx));
        }
        if self.show_settings && self.settings_view.is_none() {
            let me = cx.entity().downgrade();
            let snippets = self.hosts.snippets.clone();
            self.settings_view = Some(cx.new(|cx| crate::settings_view::SettingsView::new(me, snippets, window, cx)));
        }
        cx.notify();
    }
}

// ---------------------------------------------------------------- rendering

impl TailApp {
    fn kind_icon(spec: &SourceSpec) -> IconName {
        match spec {
            SourceSpec::File { .. } => IconName::FileText,
            SourceSpec::Ssh { .. } => IconName::Globe,
            SourceSpec::Command { .. } => IconName::SquareTerminal,
        }
    }

    fn render_tab(&self, ix: usize, s: &Session, vertical: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let id = s.id.clone();
        let title: SharedString = self.title_of(s).into();
        let active = self.active_session().as_ref() == Some(&s.id);
        let on_screen = self.ws.layout.pane_of(&s.id).is_some();
        let live = self.live.get(&s.id);
        let unread = live.map(|l| l.unread).unwrap_or(0);
        let status = live.map(|l| l.source.snapshot().status);
        let problem = status.as_ref().is_some_and(|st| st.is_problem());
        let connecting = matches!(status, Some(Status::Connecting | Status::Reconnecting { .. }));
        let tip = format!("{}\n{}", s.describe(), status.as_ref().map(|s| s.label()).unwrap_or_default());

        let dot_color = if problem { theme.danger } else { theme.primary };
        let badge = (unread > 0).then(|| {
            h_flex()
                .flex_none()
                .gap_1()
                .items_center()
                .child(div().size(px(7.)).rounded_full().bg(dot_color))
                .child(div().text_xs().text_color(theme.muted_foreground).child(if unread > 99_999 { "99k+".to_string() } else { unread.to_string() }))
        });
        let close_id = id.clone();
        let drag = DraggedTab { id: id.clone(), title: title.clone() };
        let ctx_id = id.clone();
        let me = cx.entity().downgrade();
        let path_for_menu = match &s.spec {
            SourceSpec::File { path } => Some(path.clone()),
            _ => None,
        };

        h_flex()
            .id(SharedString::from(format!("tab-{}", s.id)))
            .occlude()
            .group("tab")
            .flex_none()
            .gap_1p5()
            .items_center()
            .px_2()
            .h(px(if vertical { 30. } else { 30. }))
            .when(vertical, |d| d.w_full().rounded(px(6.)))
            .when(!vertical, |d| d.max_w(px(240.)).min_w(px(90.)).rounded_t(px(6.)))
            .cursor_pointer()
            .text_sm()
            .text_color(if active { theme.tab_active_foreground } else { theme.tab_foreground })
            .when(active, |d| d.bg(theme.tab_active).when(!vertical, |d| d.border_t_2().border_color(theme.primary)).when(vertical, |d| d.border_l_2().border_color(theme.primary)))
            .when(!active, |d| d.hover(|d| d.bg(theme.list_hover)))
            .child(
                Icon::new(Self::kind_icon(&s.spec))
                    .xsmall()
                    .text_color(if problem { theme.danger } else if connecting { theme.warning } else if on_screen { theme.primary } else { theme.muted_foreground }),
            )
            .child(div().flex_1().min_w_0().truncate().child(title.clone()))
            .children(badge)
            .child(
                Button::new(SharedString::from(format!("close-{}", s.id)))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Close tab (Ctrl+W)")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_session(&close_id, window, cx);
                    })),
            )
            .tooltip({
                let tip: SharedString = tip.into();
                move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| this.show_session(&id, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener({
                    let id = id.clone();
                    move |this, _, window, cx| this.close_session(&id, window, cx)
                }),
            )
            .on_drag(drag, |d: &DraggedTab, _, _, cx| cx.new(|_| DragGhost(d.title.clone())))
            .drag_over::<DraggedTab>(move |st, _, _, cx| if vertical { st.border_t_2().border_color(cx.theme().drag_border) } else { st.border_l_2().border_color(cx.theme().drag_border) })
            .on_drop(cx.listener(move |this, d: &DraggedTab, _, cx| {
                this.ws.reorder(&d.id, ix);
                this.drop_hint = None;
                this.schedule_save(cx);
                cx.notify();
            }))
            .context_menu(move |menu: PopupMenu, _, _| {
                let me = me.clone();
                let mk = |label: &'static str, f: fn(&mut TailApp, &SessionId, &mut Window, &mut Context<TailApp>)| {
                    let me = me.clone();
                    let id = ctx_id.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = me.update(cx, |this, cx| f(this, &id, window, cx));
                    })
                };
                let mut m = menu
                    .item(mk("Show in focused pane", |this, id, w, cx| {
                        this.ws.layout.set_session(this.focused_pane, Some(id.clone()));
                        this.show_session(id, w, cx);
                    }))
                    .item(mk("Open in new pane to the right", |this, id, w, cx| {
                        let nid = this.next_pane_id();
                        let target = this.focused_pane;
                        this.ws.layout.move_session(id, target, DropZone::Right, nid);
                        this.show_session(id, w, cx);
                    }))
                    .item(mk("Open in new pane below", |this, id, w, cx| {
                        let nid = this.next_pane_id();
                        let target = this.focused_pane;
                        this.ws.layout.move_session(id, target, DropZone::Bottom, nid);
                        this.show_session(id, w, cx);
                    }))
                    .separator()
                    .item(mk("Rename…", |this, id, w, cx| crate::dialogs::rename_tab(this, id.clone(), w, cx)))
                    .item(mk("Encoding…", |this, id, w, cx| crate::dialogs::choose_encoding(this, id.clone(), w, cx)))
                    .item(mk("Restart / reconnect", |this, id, w, cx| this.restart_session(id, w, cx)))
                    .item(mk("Info…", |this, id, w, cx| crate::info::open(this, id.clone(), w, cx)));
                if path_for_menu.is_some() {
                    m = m
                        .item(mk("Copy path", |this, id, _, cx| {
                            if let Some(Session { spec: SourceSpec::File { path }, .. }) = this.ws.session(id) {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                            }
                        }))
                        .item(mk("Reveal in Explorer", |this, id, _, cx| {
                            if let Some(Session { spec: SourceSpec::File { path }, .. }) = this.ws.session(id) {
                                cx.reveal_path(path);
                            }
                        }));
                }
                m.separator()
                    .item(mk("Close", |this, id, w, cx| this.close_session(id, w, cx)))
                    .item(mk("Close others", |this, id, w, cx| {
                        let others: Vec<SessionId> = this.ws.sessions.iter().filter(|s| &s.id != id).map(|s| s.id.clone()).collect();
                        for o in others {
                            this.close_session(&o, w, cx);
                        }
                    }))
                    .item(mk("Close tabs not on screen", |this, _, w, cx| {
                        let hidden: Vec<SessionId> = this.ws.sessions.iter().filter(|s| this.ws.layout.pane_of(&s.id).is_none()).map(|s| s.id.clone()).collect();
                        for o in hidden {
                            this.close_session(&o, w, cx);
                        }
                    }))
            })
            .into_any_element()
    }

    fn add_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let recent: Vec<PathBuf> = self.settings(cx).recent_files.iter().take(10).cloned().collect();
        Button::new("add").ghost().small().icon(IconName::Plus).tooltip("Open…").dropdown_menu(move |menu, _, _| {
            let mut m = menu
                .menu("Open file…", Box::new(OpenFile))
                .menu("Open remote log (SSH)…", Box::new(OpenRemote))
                .menu("Run local command…", Box::new(OpenCommand))
                .menu("Reopen closed tab", Box::new(ReopenClosedTab))
                .separator()
                .menu("Open another profile…", Box::new(OpenProfile));
            if !recent.is_empty() {
                m = m.separator().label("Recent files");
                for p in &recent {
                    let me = me.clone();
                    let p2 = p.clone();
                    m = m.item(PopupMenuItem::new(p.display().to_string()).on_click(move |_, window, cx| {
                        let _ = me.update(cx, |this, cx| this.open_paths(vec![p2.clone()], None, window, cx));
                    }));
                }
            }
            m
        })
    }

    fn layout_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let saved = SavedLayout::list();
        let current = self.ws.layout_name.clone();
        let startup = self.settings(cx).startup_layout.clone();
        Button::new("layouts")
            .ghost()
            .small()
            .icon(IconName::LayoutDashboard)
            .label(current.clone().unwrap_or_else(|| "Layout".into()))
            .tooltip("Grid layouts")
            .dropdown_menu(move |menu, window, cx| {
                let preset = |label: &'static str, mk: fn() -> LayoutNode| {
                    let me = me.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| this.apply_preset(mk(), cx));
                    })
                };
                let mut m = menu
                    .label("Arrange")
                    .item(preset("Single pane", || LayoutNode::pane(1, None)))
                    .item(preset("2 columns", || LayoutNode::columns(2)))
                    .item(preset("3 columns", || LayoutNode::columns(3)))
                    .item(preset("2 rows", || LayoutNode::rows(2)))
                    .item(preset("2 × 2 grid", || LayoutNode::grid(2, 2)))
                    .item(preset("3 × 2 grid", || LayoutNode::grid(2, 3)))
                    .item(preset("1 large + 2 stacked", LayoutNode::one_plus_two))
                    .separator()
                    .menu("Split focused pane right", Box::new(SplitRight))
                    .menu("Split focused pane down", Box::new(SplitDown))
                    .menu("Close focused pane", Box::new(ClosePane))
                    .separator()
                    .menu("Save layout as…", Box::new(SaveLayoutAs));
                if let Some(cur) = current.clone() {
                    let me = me.clone();
                    m = m.item(PopupMenuItem::new(format!("Save \"{cur}\"")).on_click(move |_, window, cx| {
                        let _ = me.update(cx, |this, cx| this.save_layout(&cur, window, cx));
                    }));
                }
                if !saved.is_empty() {
                    let me2 = me.clone();
                    let saved2 = saved.clone();
                    let startup2 = startup.clone();
                    m = m.separator().label("Saved layouts");
                    for name in &saved {
                        let me = me.clone();
                        let n = name.clone();
                        let mark = if startup.as_deref() == Some(name.as_str()) { "  (startup)" } else { "" };
                        m = m.item(PopupMenuItem::new(format!("{name}{mark}")).on_click(move |_, window, cx| {
                            let _ = me.update(cx, |this, cx| this.load_layout(&n, window, cx));
                        }));
                    }
                    m = m.submenu("Manage saved layouts", window, cx, move |sub, _, _| {
                        let mut sub = sub;
                        for name in &saved2 {
                            let me = me2.clone();
                            let n = name.clone();
                            let is_startup = startup2.as_deref() == Some(name.as_str());
                            sub = sub.item(PopupMenuItem::new(if is_startup { format!("Don't open \"{name}\" at startup") } else { format!("Open \"{name}\" at startup") }).on_click(move |_, _, cx| {
                                let v = if is_startup { None } else { Some(n.clone()) };
                                cx.update_global::<UiConfig, _>(|c, _| c.settings.startup_layout = v.clone());
                                let _ = me.update(cx, |_, cx| cx.notify());
                            }));
                            let me = me2.clone();
                            let n = name.clone();
                            sub = sub.item(PopupMenuItem::new(format!("Delete \"{name}\"")).on_click(move |_, window, cx| {
                                let _ = SavedLayout::delete(&n);
                                let _ = me.update(cx, |this, cx| {
                                    if this.ws.layout_name.as_deref() == Some(n.as_str()) {
                                        this.ws.layout_name = None;
                                    }
                                    window.push_notification(Notification::info(format!("Layout \"{n}\" deleted")), cx);
                                    cx.notify();
                                });
                            }));
                        }
                        sub
                    });
                }
                m
            })
    }

    fn render_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let top_tabs = self.settings(cx).tab_position == TabPosition::Top;
        let dark = crate::theme::is_dark(cx);
        let tabs: Vec<AnyElement> = if top_tabs { self.ws.sessions.iter().enumerate().map(|(i, s)| self.render_tab(i, s, false, cx)).collect() } else { vec![] };
        let _ = window;
        TitleBar::new()
            .bg(theme.title_bar)
            .border_color(theme.title_bar_border)
            .child(
                h_flex()
                    .size_full()
                    .min_w_0()
                    .items_end()
                    .gap_1()
                    .child(h_flex().flex_none().h_full().items_center().gap_1().px_2().child(img(app_icon()).size(px(18.))).child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Tailpane")).when(tail_app::paths::profile() != tail_app::profiles::DEFAULT, |d| d.child(div().px_1p5().rounded(px(4.)).bg(theme.primary.opacity(0.15)).text_xs().text_color(theme.primary).child(tail_app::paths::profile()))))
                    .when(top_tabs, |d| {
                        d.child(
                            h_flex()
                                .id("tabstrip")
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .items_end()
                                .gap_0p5()
                                .overflow_x_scroll()
                                .children(tabs)
                                .child(div().id("add-wrap").occlude().flex_none().h_full().flex().items_center().child(self.add_menu(cx)))
                                // Dropping at the end of the strip moves the tab last.
                                .child(
                                    div()
                                        .id("tab-end")
                                        .flex_1()
                                        .min_w(px(24.))
                                        .h_full()
                                        .drag_over::<DraggedTab>(|st, _, _, cx| st.border_l_2().border_color(cx.theme().drag_border))
                                        .on_drop(cx.listener(|this, d: &DraggedTab, _, cx| {
                                            let n = this.ws.sessions.len();
                                            this.ws.reorder(&d.id, n);
                                            this.schedule_save(cx);
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .when(!top_tabs, |d| d.child(div().flex_1()))
                    .child(
                        h_flex()
                            .id("title-buttons")
                            .occlude()
                            .flex_none()
                            .h_full()
                            .items_center()
                            .gap_0p5()
                            .pr_2()
                            .child(self.layout_menu(cx))
                            .child(Button::new("tabpos").ghost().small().icon(if top_tabs { IconName::PanelLeft } else { IconName::PanelBottom }).tooltip(if top_tabs { "Show tabs on the left (Ctrl+Shift+B)" } else { "Show tabs on top (Ctrl+Shift+B)" }).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(ToggleTabPosition), cx))))
                            .child(Button::new("theme").ghost().small().icon(if dark { IconName::Sun } else { IconName::Moon }).tooltip("Toggle light/dark").on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(ToggleTheme), cx))))
                            .child(Button::new("settings").ghost().small().icon(IconName::Settings).tooltip("Settings (Ctrl+,)").on_click(cx.listener(|this, _, w, cx| this.toggle_settings(w, cx)))),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let width = self.settings(cx).sidebar_width;
        let tabs: Vec<AnyElement> = self.ws.sessions.iter().enumerate().map(|(i, s)| self.render_tab(i, s, true, cx)).collect();
        v_flex()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(h_flex().px_2().py_1().items_center().justify_between().child(div().text_xs().text_color(theme.muted_foreground).child(format!("LOGS · {}", self.ws.sessions.len()))).child(self.add_menu(cx)))
            .child(
                v_flex()
                    .id("vtabs")
                    .flex_1()
                    .min_h_0()
                    .px_1()
                    .gap_0p5()
                    .overflow_y_scroll()
                    .children(tabs)
                    .child(
                        div()
                            .id("vtab-end")
                            .flex_1()
                            .min_h(px(40.))
                            .drag_over::<DraggedTab>(|st, _, _, cx| st.border_t_2().border_color(cx.theme().drag_border))
                            .on_drop(cx.listener(|this, d: &DraggedTab, _, cx| {
                                let n = this.ws.sessions.len();
                                this.ws.reorder(&d.id, n);
                                this.schedule_save(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_node(&self, node: &LayoutNode, path: Vec<usize>, cx: &mut Context<Self>) -> AnyElement {
        match node {
            LayoutNode::Pane { id, session } => self.render_pane(*id, session.as_ref(), cx),
            LayoutNode::Split { axis, children, sizes } => {
                let row = *axis == Axis::Row;
                let theme = cx.theme().clone();
                let mut items: Vec<AnyElement> = Vec::new();
                for (i, (c, f)) in children.iter().zip(sizes.iter()).enumerate() {
                    if i > 0 {
                        let drag = DividerDrag { path: path.clone(), ix: i - 1 };
                        items.push(
                            div()
                                .id(SharedString::from(format!("div-{path:?}-{i}")))
                                .flex_none()
                                .when(row, |d| d.w(px(5.)).h_full().cursor_col_resize())
                                .when(!row, |d| d.h(px(5.)).w_full().cursor_row_resize())
                                .bg(theme.border)
                                .hover(|d| d.bg(theme.primary))
                                .on_drag(drag, |_, _, _, cx| cx.new(|_| DragGhost("".into())))
                                .into_any_element(),
                        );
                    }
                    let mut p = path.clone();
                    p.push(i);
                    let child = self.render_node(c, p, cx);
                    items.push(div().when(row, |d| d.w(relative(*f)).h_full()).when(!row, |d| d.h(relative(*f)).w_full()).flex_shrink_1().min_w_0().min_h_0().overflow_hidden().child(child).into_any_element());
                }
                let my_path = path.clone();
                let n = sizes.len();
                div()
                    .id(SharedString::from(format!("split-{path:?}")))
                    .size_full()
                    .flex()
                    .when(row, |d| d.flex_row())
                    .when(!row, |d| d.flex_col())
                    .children(items)
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DividerDrag>, _, cx| {
                        let d = ev.drag(cx).clone();
                        if d.path != my_path {
                            return;
                        }
                        let (pos, origin, len) = if row {
                            (ev.event.position.x, ev.bounds.origin.x, ev.bounds.size.width)
                        } else {
                            (ev.event.position.y, ev.bounds.origin.y, ev.bounds.size.height)
                        };
                        let frac = (f32::from(pos - origin) / f32::from(len).max(1.0)).clamp(0.0, 1.0);
                        if let Some(LayoutNode::Split { sizes, .. }) = node_at(&this.ws.layout, &my_path) {
                            let mut s = sizes.clone();
                            if s.len() != n {
                                return;
                            }
                            let before: f32 = s[..d.ix].iter().sum();
                            let pair = s[d.ix] + s[d.ix + 1];
                            // Keep both panes at least 5% (or half the pair if it is smaller).
                            let min = 0.05f32.min(pair / 2.0);
                            let a = (frac - before).clamp(min, (pair - min).max(min));
                            s[d.ix] = a;
                            s[d.ix + 1] = pair - a;
                            this.ws.layout.set_sizes_at(&my_path, &s);
                            this.schedule_save(cx);
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    fn render_pane(&self, pane: PaneId, session: Option<&SessionId>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let focused = pane == self.focused_pane;
        let hint = self.drop_hint.filter(|h| h.target == DropTarget::Pane(pane));
        let multi = self.ws.layout.pane_count() > 1;
        let s = session.and_then(|id| self.ws.session(id));
        let live = session.and_then(|id| self.live.get(id));

        let header = {
            let title: SharedString = s.map(|s| self.title_of(s)).unwrap_or_else(|| "Empty pane".into()).into();
            let snap = live.map(|l| l.source.snapshot());
            let status = snap.as_ref().map(|s| s.status.clone());
            let follow = live.map(|l| l.view.read(cx).follow).unwrap_or(false);
            let wrap_on = live.map(|l| l.view.read(cx).wrap(cx)).unwrap_or(false);
            let zoom = live.map(|l| l.view.read(cx).zoom).unwrap_or(1.0);
            let find_on = live.map(|l| l.view.read(cx).find_open()).unwrap_or(false);
            let filter_on = live.map(|l| l.view.read(cx).filter_open()).unwrap_or(false);
            let labels = cx.global::<UiConfig>().settings.pane_button_labels;
            // Icon button that optionally shows its label too.
            let lb = move |b: Button, text: &'static str| if labels { b.label(text) } else { b };
            let view = live.map(|l| l.view.clone());
            let drag = session.map(|id| DraggedTab { id: id.clone(), title: title.clone() });
            h_flex()
                .id(("pane-header", pane as usize))
                .flex_none()
                .h(px(28.))
                .px_2()
                .gap_1()
                .items_center()
                .bg(if focused { theme.tab_active } else { theme.muted })
                .border_b_1()
                .border_color(theme.border)
                .text_xs()
                .when_some(s, |d, s| d.child(Icon::new(Self::kind_icon(&s.spec)).xsmall().text_color(theme.muted_foreground)))
                .child(div().flex_1().min_w_0().truncate().text_color(if focused { theme.foreground } else { theme.muted_foreground }).font_weight(if focused { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(title))
                .when_some(status.filter(|st| *st != Status::Live), |d, st| d.child(div().text_color(if st.is_problem() { theme.danger } else { theme.muted_foreground }).truncate().max_w(px(260.)).child(st.label())))
                .when_some(view.clone(), |d, v| {
                    let v1 = v.clone();
                    let v2 = v.clone();
                    let v3 = v.clone();
                    d.child(lb(Button::new(("follow", pane as usize)).xsmall().when(follow, |b| b.primary()).when(!follow, |b| b.ghost()).icon(IconName::ArrowDown), "Follow").tooltip(if follow { "Following new lines (click to pause)" } else { "Paused — click to follow (End)" }).on_click(cx.listener(move |_, _, _, cx| {
                        v1.update(cx, |v, cx| {
                            let f = !v.follow;
                            v.set_follow(f, cx)
                        });
                    })))
                    .child(lb(Button::new(("find", pane as usize)).xsmall().when(find_on, |b| b.primary()).when(!find_on, |b| b.ghost()).icon(IconName::Search), "Find").tooltip("Find (Ctrl+F, F3 next, Esc closes)").on_click(cx.listener(move |_, _, w, cx| {
                        v2.update(cx, |v, cx| v.toggle_find_bar(w, cx));
                    })))
                    .child(lb(Button::new(("filter", pane as usize)).xsmall().when(filter_on, |b| b.primary()).when(!filter_on, |b| b.ghost()).icon(IconName::Eye), "Filter").tooltip("Show or hide lines matching text or a regex (Ctrl+Shift+F, Esc closes)").on_click(cx.listener(move |_, _, w, cx| {
                        v3.update(cx, |v, cx| v.toggle_filter_bar(w, cx));
                    })))
                    .child({
                        let v4 = v.clone();
                        lb(Button::new(("wrap", pane as usize)).xsmall().when(wrap_on, |b| b.primary()).when(!wrap_on, |b| b.ghost()).icon(Icon::empty().path("icons/wrap-text.svg")), "Wrap").tooltip("Wrap long lines in this pane (Alt+Z)").on_click(cx.listener(move |_, _, _, cx| {
                            v4.update(cx, |v, cx| v.toggle_wrap(cx));
                        }))
                    })
                    .child({
                        let v5 = v.clone();
                        Button::new(("zoom-out", pane as usize)).xsmall().ghost().icon(IconName::Minus).tooltip("Smaller text in this pane (Ctrl+-)").on_click(cx.listener(move |_, _, _, cx| {
                            v5.update(cx, |v, cx| v.set_zoom(v.zoom - 0.1, cx));
                        }))
                    })
                    .child({
                        let v6 = v.clone();
                        Button::new(("zoom-reset", pane as usize)).xsmall().ghost().label(format!("{:.0}%", zoom * 100.0)).tooltip("Reset text size (Ctrl+0)").on_click(cx.listener(move |_, _, _, cx| {
                            v6.update(cx, |v, cx| v.set_zoom(1.0, cx));
                        }))
                    })
                    .child({
                        let v7 = v.clone();
                        Button::new(("zoom-in", pane as usize)).xsmall().ghost().icon(IconName::Plus).tooltip("Larger text in this pane (Ctrl+=, Ctrl+wheel)").on_click(cx.listener(move |_, _, _, cx| {
                            v7.update(cx, |v, cx| v.set_zoom(v.zoom + 0.1, cx));
                        }))
                    })
                })
                .when_some(session.cloned(), |d, id| {
                    d.child(lb(Button::new(("info", pane as usize)).xsmall().ghost().icon(IconName::Info), "Info").tooltip("Session info: host, command, file… (Ctrl+I)").on_click(cx.listener(move |this, _, w, cx| crate::info::open(this, id.clone(), w, cx))))
                })
                .when(session.is_some(), |d| d.child(self.pane_open_menu(pane, true, cx)))
                .child(lb(Button::new(("split-r", pane as usize)).xsmall().ghost().icon(IconName::PanelRight), "Split right").tooltip("Split right").on_click(cx.listener(move |this, _, _, cx| {
                    this.focused_pane = pane;
                    this.split_focused(DropZone::Right, cx);
                })))
                .child(lb(Button::new(("split-d", pane as usize)).xsmall().ghost().icon(IconName::PanelBottom), "Split down").tooltip("Split down").on_click(cx.listener(move |this, _, _, cx| {
                    this.focused_pane = pane;
                    this.split_focused(DropZone::Bottom, cx);
                })))
                .when(multi, |d| d.child(Button::new(("close-pane", pane as usize)).xsmall().ghost().icon(IconName::Close).tooltip("Close pane (the tab stays open)").on_click(cx.listener(move |this, _, _, cx| this.close_pane(pane, cx)))))
                .when_some(drag, |d, drag| d.on_drag(drag, |d: &DraggedTab, _, _, cx| cx.new(|_| DragGhost(d.title.clone()))))
                .on_click(cx.listener(move |this, _, _, cx| this.focus_pane(pane, cx)))
        };

        let body: AnyElement = match live {
            // Cached: a pane re-renders only when its own log changed.
            Some(l) => div().flex_1().min_h_0().child(l.view.clone().cached(StyleRefinement::default().size_full())).into_any_element(),
            None => {
                let me = cx.entity().downgrade();
                v_flex()
                    .id(("empty", pane as usize))
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_color(theme.muted_foreground)
                    .text_sm()
                    .child(Icon::new(IconName::Inbox).large())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Button::new(("e-file", pane as usize)).small().outline().icon(IconName::FileText).label("Open file…").on_click(cx.listener(move |_, _, w, cx| crate::dialogs::open_file(Some(pane), w, cx))))
                            .child(Button::new(("e-remote", pane as usize)).small().outline().icon(IconName::Globe).label("Remote log…").on_click(cx.listener(move |this, _, w, cx| crate::dialogs::open_remote(this, Some(pane), w, cx))))
                            .child(Button::new(("e-cmd", pane as usize)).small().outline().icon(IconName::SquareTerminal).label("Command…").on_click(cx.listener(move |this, _, w, cx| crate::dialogs::open_command(this, Some(pane), w, cx))))
                            .when(!self.ws.sessions.is_empty(), |d| d.child(self.pane_open_menu(pane, false, cx))),
                    )
                    .child("or click a tab, or drag one here")
                    .child(div().text_xs().child("Drop on an edge to split, in the middle to replace"))
                    .context_menu(move |menu, _, _| pane_menu_items(menu, me.clone(), pane))
                    .into_any_element()
            }
        };

        let overlay = hint.map(|h| zone_overlay(h.zone, theme.drop_target, theme.drag_border));
        v_flex()
            .id(("pane", pane as usize))
            .relative()
            .size_full()
            .border_1()
            .border_color(if focused && multi { theme.primary.opacity(0.6) } else { theme.border })
            .child(header)
            .child(body)
            .children(overlay)
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.focus_pane(pane, cx)))
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DraggedTab>, _, cx| {
                let b = ev.bounds;
                let p = ev.event.position;
                if !b.contains(&p) {
                    if this.drop_hint.is_some_and(|h| h.target == DropTarget::Pane(pane)) {
                        this.drop_hint = None;
                        cx.notify();
                    }
                    return;
                }
                let zone = DropZone::from_point(f32::from(p.x - b.origin.x), f32::from(p.y - b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
                let h = Some(DropHint { target: DropTarget::Pane(pane), zone });
                if this.drop_hint != h && !this.drop_hint.is_some_and(|x| x.target == DropTarget::Root) {
                    this.drop_hint = h;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                let hint = this.drop_hint.filter(|h| h.target == DropTarget::Pane(pane)).unwrap_or(DropHint { target: DropTarget::Pane(pane), zone: DropZone::Center });
                this.drop_tab(d, hint, window, cx);
            }))
            .into_any_element()
    }

    fn render_edge_zones(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let hint = self.drop_hint.filter(|h| h.target == DropTarget::Root);
        [DropZone::Left, DropZone::Right, DropZone::Top, DropZone::Bottom]
            .into_iter()
            .map(|zone| {
                let active = hint.is_some_and(|h| h.zone == zone);
                let edge = 18.0;
                div()
                    .id(SharedString::from(format!("edge-{zone:?}")))
                    .absolute()
                    .map(|d| match zone {
                        DropZone::Left => d.left_0().top_0().bottom_0().w(px(edge)),
                        DropZone::Right => d.right_0().top_0().bottom_0().w(px(edge)),
                        DropZone::Top => d.top_0().left_0().right_0().h(px(edge)),
                        _ => d.bottom_0().left_0().right_0().h(px(edge)),
                    })
                    .when(active, |d| d.bg(theme.drop_target).border_2().border_color(theme.drag_border))
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DraggedTab>, _, cx| {
                        let inside = ev.bounds.contains(&ev.event.position);
                        let h = DropHint { target: DropTarget::Root, zone };
                        if inside && this.drop_hint != Some(h) {
                            this.drop_hint = Some(h);
                            cx.notify();
                        } else if !inside && this.drop_hint == Some(h) {
                            this.drop_hint = None;
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| this.drop_tab(d, DropHint { target: DropTarget::Root, zone }, window, cx)))
                    .into_any_element()
            })
            .collect()
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut left: Vec<String> = Vec::new();
        let mut right: Vec<String> = Vec::new();
        if let Some(id) = self.active_session()
            && let (Some(s), Some(l)) = (self.ws.session(&id), self.live.get(&id))
        {
            let snap = l.source.snapshot();
            left.push(s.describe());
            left.push(snap.status.label());
            right.push(format!("{} lines", fmt_num(snap.dropped_lines + snap.line_count)));
            right.push(fmt_bytes(snap.bytes));
            right.push(snap.encoding.name().to_uppercase());
            let v = l.view.read(cx);
            if let Some((m, _, _)) = v.filter_progress(&snap) {
                right.push(format!("filter: {} lines", fmt_num(m as u64)));
            }
            let sel = v.selection_len();
            if sel > 0 {
                right.push(format!("{} selected", fmt_num(sel)));
            }
            if v.is_cleared() {
                right.push("cleared".into());
            }
            right.push(if v.follow { "following".into() } else { "paused".into() });
            if snap.partial_start {
                right.push("partial load".into());
            }
            if snap.dropped_lines > 0 {
                right.push(format!("{} older lines dropped", fmt_num(snap.dropped_lines)));
            }
        }
        let unread_total: u64 = self.live.values().map(|l| l.unread).sum();
        let tabs_with_new = self.live.values().filter(|l| l.unread > 0).count();
        if tabs_with_new > 0 {
            right.insert(0, format!("● {tabs_with_new} tab(s) with {} new lines", fmt_num(unread_total)));
        }
        let errs = &cx.global::<UiConfig>().rule_errors;
        if !errs.is_empty() {
            right.insert(0, format!("highlight rule error: {}", errs[0]));
        }
        h_flex()
            .flex_none()
            .h(px(24.))
            .px_2()
            .gap_3()
            .items_center()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(left.join("  ·  ")))
            .child(div().flex_none().child(right.join("  ·  ")))
    }
}

impl TailApp {
    /// "Open here / show a tab here" menu for a pane. `replace` = the pane is busy.
    fn pane_open_menu(&self, pane: PaneId, replace: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let tabs: Vec<(SessionId, String)> = self
            .ws
            .sessions
            .iter()
            .filter(|s| self.ws.layout.session_in(pane) != Some(&s.id))
            .map(|s| (s.id.clone(), self.title_of(s)))
            .collect();
        let b = Button::new(("open-here", pane as usize)).xsmall();
        let labels = cx.global::<UiConfig>().settings.pane_button_labels;
        let b = if replace { b.ghost().icon(IconName::Replace).when(labels, |b| b.label("Replace")).tooltip("Show something else in this pane") } else { b.outline().label("Show a tab").icon(IconName::ChevronDown) };
        b.dropdown_menu(move |menu, _, _| {
            let mut m = pane_menu_items(menu, me.clone(), pane);
            if !tabs.is_empty() {
                m = m.separator().label("Show tab here");
                for (id, title) in &tabs {
                    let me = me.clone();
                    let id = id.clone();
                    m = m.item(PopupMenuItem::new(title.clone()).on_click(move |_, window, cx| {
                        let _ = me.update(cx, |this, cx| this.show_in_pane(&id, pane, window, cx));
                    }));
                }
            }
            m
        })
    }
}

/// Open-file / remote / command items that target one pane.
fn pane_menu_items(menu: PopupMenu, me: WeakEntity<TailApp>, pane: PaneId) -> PopupMenu {
    let (m1, m2, m3) = (me.clone(), me.clone(), me);
    menu.item(PopupMenuItem::new("Open file here…").on_click(move |_, window, cx| {
        let _ = m1.update(cx, |_, cx| crate::dialogs::open_file(Some(pane), window, cx));
    }))
    .item(PopupMenuItem::new("Open remote log here…").on_click(move |_, window, cx| {
        let _ = m2.update(cx, |this, cx| crate::dialogs::open_remote(this, Some(pane), window, cx));
    }))
    .item(PopupMenuItem::new("Run command here…").on_click(move |_, window, cx| {
        let _ = m3.update(cx, |this, cx| crate::dialogs::open_command(this, Some(pane), window, cx));
    }))
}

/// The app icon (same artwork as the exe icon).
pub fn app_icon() -> Arc<Image> {
    static ICON: std::sync::OnceLock<Arc<Image>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../assets/tailpane.png").to_vec()))).clone()
}

fn node_at<'a>(n: &'a LayoutNode, path: &[usize]) -> Option<&'a LayoutNode> {
    let mut n = n;
    for &i in path {
        match n {
            LayoutNode::Split { children, .. } => n = children.get(i)?,
            _ => return None,
        }
    }
    Some(n)
}

fn zone_overlay(zone: DropZone, fill: Hsla, border: Hsla) -> AnyElement {
    div()
        .absolute()
        .map(|d| match zone {
            DropZone::Left => d.top_0().bottom_0().left_0().w(relative(0.5)),
            DropZone::Right => d.top_0().bottom_0().right_0().w(relative(0.5)),
            DropZone::Top => d.left_0().right_0().top_0().h(relative(0.5)),
            DropZone::Bottom => d.left_0().right_0().bottom_0().h(relative(0.5)),
            DropZone::Center => d.inset_0(),
        })
        .bg(fill)
        .border_2()
        .border_color(border)
        .rounded(px(4.))
        .into_any_element()
}

pub fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn fmt_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

impl Render for TailApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| crate::trace("first render"));
        crate::RENDERS_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _t0 = std::time::Instant::now();
        struct Took(std::time::Instant);
        impl Drop for Took { fn drop(&mut self) { crate::RENDER_US.fetch_add(self.0.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed); } }
        let _took = Took(_t0);
        if !cx.has_active_drag() && self.drop_hint.is_some() {
            self.drop_hint = None;
        }
        let theme = cx.theme().clone();
        let left_tabs = self.settings(cx).tab_position == TabPosition::Left;
        let show_status = self.settings(cx).show_status_bar;
        let dragging_tab = cx.has_active_drag();
        let layout = self.ws.layout.clone();
        let grid = self.render_node(&layout, vec![], cx);
        let edges = if dragging_tab { self.render_edge_zones(cx) } else { vec![] };

        let content: AnyElement = if self.show_settings && let Some(sv) = &self.settings_view {
            div().flex_1().min_w_0().h_full().child(sv.clone()).into_any_element()
        } else {
            div().relative().flex_1().min_w_0().h_full().p_1().child(grid).children(edges).into_any_element()
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_action(cx.listener(|_, _: &OpenFile, window, cx| crate::dialogs::open_file(None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenRemote, window, cx| crate::dialogs::open_remote(this, None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenCommand, window, cx| crate::dialogs::open_command(this, None, window, cx)))
            .on_action(cx.listener(|_, _: &OpenProfile, _, _| crate::instance::launch_another()))
            .on_action(cx.listener(|this, _: &ManageHosts, window, cx| crate::dialogs::manage_hosts(this, window, cx)))
            .on_action(cx.listener(|this, _: &SaveLayoutAs, window, cx| crate::dialogs::save_layout_as(this, window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(id) = this.active_session() {
                    this.close_session(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| this.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|this, _: &ReopenClosedTab, w, cx| {
                if let Some(s) = this.closed.pop() {
                    this.add_session(s, None, w, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &ToggleTabPosition, _, cx| {
                cx.update_global::<UiConfig, _>(|c, _| {
                    c.settings.tab_position = if c.settings.tab_position == TabPosition::Top { TabPosition::Left } else { TabPosition::Top };
                });
            }))
            .on_action(cx.listener(|_, _: &ToggleTheme, _, cx| {
                let dark = crate::theme::is_dark(cx);
                cx.update_global::<UiConfig, _>(|c, _| c.settings.theme = if dark { "light".into() } else { "dark".into() });
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, w, cx| this.toggle_settings(w, cx)))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| this.split_focused(DropZone::Right, cx)))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| this.split_focused(DropZone::Bottom, cx)))
            .on_action(cx.listener(|this, _: &ClosePane, _, cx| {
                let p = this.focused_pane;
                this.close_pane(p, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusNextPane, w, cx| {
                let panes = this.ws.layout.panes();
                let i = panes.iter().position(|p| p.0 == this.focused_pane).unwrap_or(0);
                let next = panes[(i + 1) % panes.len()].0;
                this.focus_pane(next, cx);
                if let Some(id) = this.active_session()
                    && let Some(l) = this.live.get(&id)
                {
                    l.view.focus_handle(cx).focus(w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &GoToLine, w, cx| crate::dialogs::go_to_line(this, w, cx)))
            .on_action(cx.listener(|this, _: &SessionInfo, w, cx| {
                if let Some(id) = this.active_session() {
                    crate::info::open(this, id, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Quit, _, cx| {
                this.save_now();
                cx.quit();
            }))
            .child(self.render_title_bar(window, cx))
            .child(
                div()
                    .id("drop-files")
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .when(left_tabs, |d| d.child(self.render_sidebar(cx)))
                    .child(content)
                    .drag_over::<ExternalPaths>(|st, _, _, cx| st.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(|this, p: &ExternalPaths, window, cx| this.open_paths(p.paths().to_vec(), None, window, cx))),
            )
            .when(show_status, |d| d.child(self.render_status_bar(cx)))
    }
}

impl TailApp {
    pub fn focused_view(&self) -> Option<Entity<LogView>> {
        self.active_session().and_then(|id| self.live.get(&id).map(|l| l.view.clone()))
    }
    /// Data for the session info dialog.
    pub fn info_data(&self, id: &SessionId, cx: &App) -> Option<crate::info::InfoData> {
        let s = self.ws.session(id)?.clone();
        let l = self.live.get(id);
        let settings = &cx.global::<UiConfig>().settings;
        let (follow, wrap, zoom, filtered_rows) = match l {
            Some(l) => {
                let v = l.view.read(cx);
                let snap = l.source.snapshot();
                (v.follow, v.wrap(cx), v.zoom, v.filter_progress(&snap).map(|f| f.0))
            }
            None => (false, false, 1.0, None),
        };
        let host = match &s.spec {
            SourceSpec::Ssh { host_id, .. } => self.hosts.host(host_id).cloned(),
            _ => None,
        };
        Some(crate::info::InfoData {
            title: self.title_of(&s),
            snapshot: l.map(|l| l.source.snapshot()),
            opened_at: l.map(|l| l.opened_at.clone()).unwrap_or_else(|| "not running".into()),
            follow,
            wrap,
            zoom,
            filtered_rows,
            host,
            spool_cap_mb: settings.stream_buffer_mb,
            poll_ms: settings.poll_interval_ms,
            session: s,
        })
    }

    pub fn session_title(&self, id: &SessionId) -> String {
        self.ws.session(id).map(|s| self.title_of(s)).unwrap_or_default()
    }
    pub fn session_encoding(&self, id: &SessionId) -> Option<String> {
        self.ws.session(id).and_then(|s| s.encoding.clone())
    }
}

#[allow(dead_code)]
fn _unused(_: DropdownButton) {}
