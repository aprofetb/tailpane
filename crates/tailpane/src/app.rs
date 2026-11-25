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
use tail_app::remote::HostsFile;
use tail_app::workspaces;
use tail_app::{Axis, DropZone, FloatPane, LayoutNode, PaneId, PipPane, Rect, Session, SessionId, Settings, SourceSpec, TabPosition, ViewPrefs, Workspace};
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

/// Dragging a floating card's header (move) or its corner (resize).
#[derive(Clone)]
pub struct FloatDrag {
    id: u64,
    resize: bool,
}

/// Where a floating-card drag started: mouse position and the card's rect then.
#[derive(Clone, Copy)]
struct FloatGrab {
    id: u64,
    mouse: Point<Pixels>,
    rect: Rect,
}

struct EmptyGhost;
impl Render for EmptyGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A floating copy of a tab: its own view of the same source.
struct FloatLive {
    id: u64,
    session: SessionId,
    view: Entity<LogView>,
    _sub: Subscription,
}

/// A picture-in-picture window.
struct PipLive {
    id: u64,
    session: SessionId,
    window: AnyWindowHandle,
    /// Only for pushing changes to the PiP (never read it from app code
    /// the PiP can trigger).
    pip: Entity<crate::pip::PipView>,
    /// The PiP's log view (read this, not `pip`: the PiP may be mid-update
    /// when it calls back into the app).
    view: Entity<LogView>,
}

/// What a divider merge does: two cells of one split, or two cells facing
/// each other across the divider from two splits the other way (cell `k`).
#[derive(Clone, Copy)]
enum MergeOp {
    Cells,
    Across(usize),
}

const FLOAT_MIN_W: f32 = 260.0;
/// Thickness of a grid divider.
const DIVIDER: f32 = 5.0;
/// A dragged divider snaps to a parallel divider this close (pixels).
const SNAP: f32 = 8.0;
const FLOAT_MIN_H: f32 = 120.0;

/// A junction where horizontal and vertical dividers meet: dragging it moves
/// all of them (the vertical ones sideways, the horizontal ones up/down).
#[derive(Clone)]
pub struct JunctionDrag {
    vs: Vec<DividerDrag>,
    hs: Vec<DividerDrag>,
}

/// Element key of a divider (as recorded in `divider_bounds`).
fn divider_key(d: &DividerDrag) -> String {
    format!("div-{:?}-{}", d.path, d.ix + 1)
}

/// Stable id of a junction: the dividers that meet there.
fn junction_id(j: &JunctionDrag) -> String {
    j.vs.iter().chain(j.hs.iter()).map(divider_key).collect::<Vec<_>>().join("|")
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
    floats: Vec<FloatLive>,
    float_grab: Option<FloatGrab>,
    pips: Vec<PipLive>,
    main_window: AnyWindowHandle,
    /// Always-on-top state last applied to the main window.
    applied_on_top: bool,
    /// The main window is minimized (or hidden).
    main_hidden: bool,
    /// Efficiency mode as last applied to the process.
    applied_efficiency: bool,
    /// Keyboard shortcut changes last applied to the keymap.
    applied_keys: std::collections::BTreeMap<String, Vec<String>>,
    /// This workspace's accent color (title bar tint and name).
    accent: Option<Hsla>,
    /// Handed over to another window (switch or rename): stop saving here.
    leaving: bool,
    /// Screen bounds of each split divider (last frame), so a click on a
    /// divider knows how far along it was.
    divider_bounds: std::rc::Rc<std::cell::RefCell<HashMap<String, (Bounds<Pixels>, Vec<usize>, usize)>>>,
    /// Screen bounds of each split (by tree path), for moving its dividers.
    split_bounds: std::rc::Rc<std::cell::RefCell<HashMap<Vec<usize>, Bounds<Pixels>>>>,
    /// Dividers lit because the junction where they meet is hovered or dragged.
    hot_dividers: Vec<String>,
    /// Scroll positions of the tab strip (top) and the tab list (left).
    top_tab_scroll: ScrollHandle,
    side_tab_scroll: ScrollHandle,
    /// The active tab (and tab position) last asked to be scrolled into view.
    revealed_tab: Option<(SessionId, bool)>,
    /// Tab to scroll into view once its list has been laid out.
    pending_reveal: Option<usize>,
    /// Tab position of the last frame (`true` = left), if any.
    tabs_drawn_left: Option<bool>,
    /// Top-left of the grid area (junction handles are placed relative to it).
    grid_origin: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
    /// Focus of the whole view: keyboard shortcuts and menu actions reach
    /// the app's handlers only from inside it (see `keep_focus`).
    focus: FocusHandle,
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
        let _ = &settings;
        let mut ws = Workspace::load();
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
            // On Windows "hidden" means minimized (a covered window stays visible).
            cx.observe_window_visibility(window, |this, visibility, _, cx| {
                this.main_hidden = !visibility.is_visible();
                this.apply_efficiency(cx);
            }),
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
            floats: Vec::new(),
            float_grab: None,
            pips: Vec::new(),
            main_window: window.window_handle(),
            applied_on_top: false,
            main_hidden: false,
            applied_efficiency: false,
            applied_keys: cx.global::<UiConfig>().settings.keybindings.clone(),
            accent: workspaces::accent(&tail_app::paths::workspace()).as_deref().and_then(parse_hex),
            leaving: false,
            focus: cx.focus_handle(),
            divider_bounds: Default::default(),
            split_bounds: Default::default(),
            grid_origin: Default::default(),
            hot_dividers: Vec::new(),
            top_tab_scroll: ScrollHandle::new(),
            side_tab_scroll: ScrollHandle::new(),
            revealed_tab: None,
            pending_reveal: None,
            tabs_drawn_left: None,
            _tasks: tasks,
            _subs: subs,
        };
        let sessions = app.ws.sessions.clone();
        for s in &sessions {
            app.start_live(s, window, cx);
        }
        for f in app.ws.floats.clone() {
            app.start_float(&f, window, cx);
        }
        // Windows are opened once this one is fully set up.
        cx.defer_in(window, |this, window, cx| {
            for p in this.ws.pips.clone() {
                this.start_pip(&p, cx);
            }
            this.apply_on_top(window, cx);
        });
        if !initial_paths.is_empty() {
            app.open_paths(initial_paths, None, window, cx);
        }
        cx.on_app_quit(|this, cx| {
            this.sync_extra_prefs(cx);
            this.save_now();
            async {}
        })
        .detach();
        // Closing the main window ends the app, PiP windows included.
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            true
        });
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
        let held = s.held.then(|| s.spec.trust_note(&self.hosts));
        let view = cx.new(|cx| LogView::new(id.clone(), source.clone(), follow, s.wrap, s.zoom, cx).with_original(s.original_lines).with_held(held).with_shared_search(cx));
        if let Some(f) = &s.filter {
            view.update(cx, |v, cx| v.restore_filter(f, window, cx));
        }
        let sid = id.clone();
        let sub = cx.subscribe_in(&view, window, move |this, _, ev: &LogViewEvent, w, cx| match ev {
            LogViewEvent::Activated => {
                if let Some(p) = this.ws.layout.pane_of(&sid) {
                    this.focus_pane(p, cx);
                }
                this.refresh_unread(&sid, cx);
            }
            LogViewEvent::RunHeld => {
                if let Some(s) = this.ws.session_mut(&sid) {
                    s.held = false;
                }
                this.schedule_save(cx);
                this.restart_session(&sid, w, cx);
            }
            LogViewEvent::ReachedEnd => this.refresh_unread(&sid, cx),
            LogViewEvent::BarsChanged => cx.notify(),
            LogViewEvent::FilterChanged(f) => {
                if let Some(s) = this.ws.session_mut(&sid) {
                    s.filter = f.clone();
                }
                this.schedule_save(cx);
            }
            LogViewEvent::PrefsChanged { wrap, zoom, original } => {
                if let Some(s) = this.ws.session_mut(&sid) {
                    s.wrap = *wrap;
                    s.zoom = *zoom;
                    s.original_lines = *original;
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

    pub fn show_session(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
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
        self.drop_extras(|s| s == id, cx);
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

    /// Scrolls the tab list by a wheel event: the left list vertically, the
    /// top strip horizontally (by the vertical wheel too).
    fn scroll_tabs(&mut self, e: &ScrollEvent, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(window.line_height());
        let h = if vertical { &self.side_tab_scroll } else { &self.top_tab_scroll };
        let mut o = h.offset();
        let max = h.max_offset();
        if vertical {
            o.y = (o.y + d.y).clamp(-max.y, px(0.));
        } else {
            let amount = if d.x != px(0.) { d.x } else { d.y };
            o.x = (o.x + amount).clamp(-max.x, px(0.));
        }
        h.set_offset(o);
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
        let in_grid = self.ws.layout.pane_of(id).is_some();
        let extra_at_end = self.extra_views(id, cx).iter().any(|v| v.read(cx).at_end());
        if let Some(l) = self.live.get_mut(id)
            && l.unread > 0
            && ((in_grid && l.view.read(cx).at_end()) || extra_at_end)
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
        // Floating copies and PiP windows of each tab.
        let mut extras: HashMap<SessionId, Vec<Entity<LogView>>> = HashMap::new();
        for f in &self.floats {
            extras.entry(f.session.clone()).or_default().push(f.view.clone());
        }
        for p in &self.pips {
            extras.entry(p.session.clone()).or_default().push(p.view.clone());
        }
        for (id, l) in self.live.iter_mut() {
            let in_grid = visible.contains(id);
            let extra = extras.get(id);
            let shown = in_grid || extra.is_some();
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
            let at_end = (in_grid && l.view.read(cx).at_end()) || extra.is_some_and(|v| v.iter().any(|v| v.read(cx).at_end()));
            // Until the first full index is done, everything counts as existing content.
            let loading = snap.indexing.is_some() || matches!(snap.status, Status::Opening);
            let initializing = !l.ready || loading;
            if !loading {
                l.ready = true;
            }
            if snap.reset_epoch != l.epoch {
                l.epoch = snap.reset_epoch;
                l.seen = if at_end { abs } else { 0 };
            }
            if initializing || at_end {
                l.seen = abs;
            }
            if in_grid {
                new_visible += abs.saturating_sub(l.last_abs).min(10_000);
                visible_rows += l.view.read(cx).visible_rows();
            }
            l.last_abs = abs;
            let unread = abs.saturating_sub(l.seen.min(abs));
            if unread != l.unread || active.as_ref() == Some(id) {
                tabs_changed = true;
            }
            l.unread = unread;
            if in_grid {
                l.view.update(cx, |_, cx| cx.notify());
            }
            for v in extra.into_iter().flatten() {
                v.update(cx, |_, cx| cx.notify());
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
        crate::winutil::set_ui_scale(s.ui_scale_percent);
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
        for f in &self.floats {
            f.view.update(cx, |_, cx| cx.notify());
        }
        for p in &self.pips {
            p.view.update(cx, |_, cx| cx.notify());
        }
        self.apply_on_top(window, cx);
        self.apply_efficiency(cx);
        // Shortcuts changed outside Settings › Keyboard shortcuts (e.g. import).
        if s.keybindings != self.applied_keys {
            self.applied_keys = s.keybindings.clone();
            crate::actions::apply(cx);
        }
        self.engine.kick();
        let _ = s.save();
        cx.notify();
    }

    /// Efficiency mode while nothing of Tailpane is on screen: the main window
    /// minimized and no picture-in-picture window open (if the setting is on).
    fn apply_efficiency(&mut self, cx: &mut Context<Self>) {
        let on = self.main_hidden && self.pips.is_empty() && self.settings(cx).efficiency_when_minimized;
        if on != self.applied_efficiency {
            self.applied_efficiency = on;
            crate::winutil::set_efficiency_mode(on);
        }
    }

    /// Pins the main window on top (or not), as the setting says.
    fn apply_on_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = self.settings(cx).always_on_top;
        if on != self.applied_on_top {
            self.applied_on_top = on;
            crate::winutil::set_topmost(window, on);
        }
    }

    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.sync_extra_prefs(cx);
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let _ = this.update(cx, |this, _| this.save_now());
        }));
    }

    /// Saves the workspace file right away (e.g. before it is copied).
    pub fn save_workspace_now(&mut self) {
        self.save_now();
    }

    fn save_now(&self) {
        if self.leaving {
            return;
        }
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

    /// Merges the two grid cells on both sides of divider `ix` of the split
    /// at `path`: an empty pane gives its space to its neighbor; two panes
    /// that both show a log ask which one to keep (the other tab stays open).
    /// The center of the nearest parallel divider within `SNAP` of `pos`
    /// (window coordinates), ignoring the dragged one and the dividers that
    /// move with it (inside the two panes being resized).
    fn snap_target(&self, dragged: &[DividerDrag], pos: f32, row: bool) -> Option<f32> {
        let mine: Vec<String> = dragged.iter().map(|d| format!("div-{:?}-{}", d.path, d.ix + 1)).collect();
        let moving = |owner: &[usize]| dragged.iter().any(|d| owner.len() > d.path.len() && owner.starts_with(&d.path) && (owner[d.path.len()] == d.ix || owner[d.path.len()] == d.ix + 1));
        let map = self.divider_bounds.borrow();
        let mut best: Option<(f32, f32)> = None;
        for (key, (b, owner, _)) in map.iter() {
            // Dividers of a row split are vertical (taller than wide).
            let vertical = b.size.height > b.size.width;
            if mine.contains(key) || vertical != row || moving(owner) {
                continue;
            }
            let c = if row { f32::from(b.origin.x) + f32::from(b.size.width) / 2.0 } else { f32::from(b.origin.y) + f32::from(b.size.height) / 2.0 };
            let dist = (c - pos).abs();
            if dist <= SNAP && best.is_none_or(|(bd, _)| dist < bd) {
                best = Some((dist, c));
            }
        }
        best.map(|(_, c)| c)
    }

    /// Puts divider `d`'s center at `target` (window coordinate along the
    /// split's axis), keeping both neighbors at least 5% (or half the pair).
    /// Returns whether the sizes changed.
    fn move_divider(&mut self, d: &DividerDrag, target: f32, row: bool) -> bool {
        let Some(b) = self.split_bounds.borrow().get(&d.path).copied() else { return false };
        let Some(LayoutNode::Split { sizes, .. }) = node_at(&self.ws.layout, &d.path) else { return false };
        let n = sizes.len();
        if d.ix + 1 >= n {
            return false;
        }
        let (origin, len) = if row { (b.origin.x, b.size.width) } else { (b.origin.y, b.size.height) };
        // Panes get `fraction x (length - dividers)`; this divider's center is
        // after panes 0..=ix and ix dividers, plus half its width.
        let avail = (f32::from(len) - (n - 1) as f32 * DIVIDER).max(1.0);
        let frac = ((target - f32::from(origin) - d.ix as f32 * DIVIDER - DIVIDER / 2.0) / avail).clamp(0.0, 1.0);
        let mut s = sizes.clone();
        let before: f32 = s[..d.ix].iter().sum();
        let pair = s[d.ix] + s[d.ix + 1];
        let min = 0.05f32.min(pair / 2.0);
        let a = (frac - before).clamp(min, (pair - min).max(min));
        if (a - s[d.ix]).abs() < 1e-6 {
            return false;
        }
        s[d.ix] = a;
        s[d.ix + 1] = pair - a;
        self.ws.layout.set_sizes_at(&d.path, &s);
        true
    }

    /// Points where vertical and horizontal dividers meet (T or cross), with
    /// the dividers at each, from the last drawn frame.
    fn junctions(&self) -> Vec<(Point<Pixels>, JunctionDrag)> {
        let map = self.divider_bounds.borrow();
        let tol = px(2.);
        let mut out: Vec<(Point<Pixels>, JunctionDrag)> = Vec::new();
        let vertical: Vec<_> = map.values().filter(|e| e.0.size.height > e.0.size.width).collect();
        let horizontal: Vec<_> = map.values().filter(|e| e.0.size.height <= e.0.size.width).collect();
        for (vb, vpath, vix) in &vertical {
            for (hb, hpath, hix) in &horizontal {
                let touch = hb.origin.x <= vb.origin.x + vb.size.width + tol
                    && hb.origin.x + hb.size.width >= vb.origin.x - tol
                    && vb.origin.y <= hb.origin.y + hb.size.height + tol
                    && vb.origin.y + vb.size.height >= hb.origin.y - tol;
                if !touch {
                    continue;
                }
                let p = point(vb.origin.x + vb.size.width / 2.0, hb.origin.y + hb.size.height / 2.0);
                let v = DividerDrag { path: vpath.clone(), ix: *vix };
                let h = DividerDrag { path: hpath.clone(), ix: *hix };
                let near = |q: Point<Pixels>| (q.x - p.x).abs() < px(4.) && (q.y - p.y).abs() < px(4.);
                match out.iter_mut().find(|(q, _)| near(*q)) {
                    Some((_, j)) => {
                        if !j.vs.iter().any(|x| x.path == v.path && x.ix == v.ix) {
                            j.vs.push(v);
                        }
                        if !j.hs.iter().any(|x| x.path == h.path && x.ix == h.ix) {
                            j.hs.push(h);
                        }
                    }
                    None => out.push((p, JunctionDrag { vs: vec![v], hs: vec![h] })),
                }
            }
        }
        // Stable order and ids from frame to frame (the map has none).
        for (_, j) in out.iter_mut() {
            j.vs.sort_by(|a, b| (&a.path, a.ix).cmp(&(&b.path, b.ix)));
            j.hs.sort_by(|a, b| (&a.path, a.ix).cmp(&(&b.path, b.ix)));
        }
        out.sort_by_key(|(_, j)| junction_id(j));
        out
    }

    /// Moves all dividers of a junction with the mouse (snapping like single
    /// dividers; Alt places freely).
    fn drag_junction(&mut self, ev: &DragMoveEvent<JunctionDrag>, cx: &mut Context<Self>) {
        let j = ev.drag(cx).clone();
        let all: Vec<DividerDrag> = j.vs.iter().chain(j.hs.iter()).cloned().collect();
        let mut x = f32::from(ev.event.position.x);
        let mut y = f32::from(ev.event.position.y);
        if !ev.event.modifiers.alt {
            x = self.snap_target(&all, x, true).unwrap_or(x);
            y = self.snap_target(&all, y, false).unwrap_or(y);
        }
        // Keep the borders lit for the whole drag (the mouse leaves the small
        // handle before the drag starts, which clears the hover highlight).
        let keys: Vec<String> = all.iter().map(divider_key).collect();
        let mut changed = self.hot_dividers != keys;
        if changed {
            self.hot_dividers = keys;
        }
        for v in &j.vs {
            changed |= self.move_divider(v, x, true);
        }
        for h in &j.hs {
            changed |= self.move_divider(h, y, false);
        }
        if changed {
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// How far along a divider (0..1) a point is; the dividers of a row
    /// split run vertically.
    fn along_divider(&self, key: &str, p: Point<Pixels>, row: bool) -> f32 {
        match self.divider_bounds.borrow().get(key).map(|e| e.0) {
            Some(b) if row => (f32::from(p.y - b.origin.y) / f32::from(b.size.height).max(1.0)).clamp(0.0, 1.0),
            Some(b) => (f32::from(p.x - b.origin.x) / f32::from(b.size.width).max(1.0)).clamp(0.0, 1.0),
            None => 0.5,
        }
    }

    /// `along`: where the divider was clicked (0..1), to pick the pair of
    /// cells when both sides are split the other way.
    fn merge_at(&mut self, path: &[usize], ix: usize, along: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(LayoutNode::Split { axis, children, .. }) = node_at(&self.ws.layout, path) else { return };
        let pane = |n: Option<&LayoutNode>| match n {
            Some(LayoutNode::Pane { id, session }) => Some((*id, session.clone())),
            _ => None,
        };
        // Both sides split the other way into the same number of cells (e.g.
        // two rows of two columns): merge the two cells at the click.
        let across = match (children.get(ix), children.get(ix + 1)) {
            (Some(LayoutNode::Split { axis: ta, children: tc, sizes: ts }), Some(LayoutNode::Split { axis: ba, children: bc, sizes: bs })) if ta == ba && ta != axis && tc.len() == bc.len() => {
                let k = LayoutNode::child_at_fraction(ts, along);
                if LayoutNode::child_at_fraction(bs, along) != k {
                    window.push_notification(Notification::info("The panes on both sides of the divider do not line up there."), cx);
                    return;
                }
                Some((k, pane(tc.get(k)), pane(bc.get(k))))
            }
            _ => None,
        };
        let (op, a, b) = match across {
            Some((k, a, b)) => (MergeOp::Across(k), a, b),
            None => (MergeOp::Cells, pane(children.get(ix)), pane(children.get(ix + 1))),
        };
        let row = *axis == Axis::Row;
        match (a, b) {
            // An empty pane gives its space to the other side.
            (Some((_, None)), _) => self.apply_merge(path, ix, op, false, cx),
            (_, Some((_, None))) => self.apply_merge(path, ix, op, true, cx),
            (Some((_, Some(sa))), Some((_, Some(sb)))) => {
                let title = |id: &SessionId| self.ws.session(id).map(|s| self.title_of(s)).unwrap_or_default();
                let (ta, tb) = (title(&sa), title(&sb));
                let (la, lb) = if row { ("left", "right") } else { ("top", "bottom") };
                let me = cx.entity().downgrade();
                let path = path.to_vec();
                window.open_dialog(cx, move |d, _, _| {
                    let (m1, m2) = (me.clone(), me.clone());
                    let (p1, p2) = (path.clone(), path.clone());
                    d.title("Merge panes")
                        .w(px(520.))
                        .child(div().text_sm().child(format!("Both panes show a log. Which one should fill the merged pane? The other one stays open in the tab list.

{la}: {ta}
{lb}: {tb}")))
                        .footer(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .gap_2()
                                .child(Button::new("merge-cancel").label("Cancel").on_click(|_, w, cx| w.close_dialog(cx)))
                                .child(Button::new("merge-a").label(format!("Keep {la}")).on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = m1.update(cx, |this, cx| this.apply_merge(&p1, ix, op, true, cx));
                                }))
                                .child(Button::new("merge-b").primary().label(format!("Keep {lb}")).on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = m2.update(cx, |this, cx| this.apply_merge(&p2, ix, op, false, cx));
                                })),
                        )
                });
            }
            _ => window.push_notification(Notification::info("These two parts of the grid cannot become one pane. Merge the panes inside them first."), cx),
        }
    }

    fn apply_merge(&mut self, path: &[usize], ix: usize, op: MergeOp, keep_first: bool, cx: &mut Context<Self>) {
        let done = match op {
            MergeOp::Cells => self.ws.layout.merge_at(path, ix, keep_first),
            MergeOp::Across(k) => self.ws.layout.merge_across(path, ix, k, keep_first),
        };
        if done {
            if !self.ws.layout.contains_pane(self.focused_pane) {
                self.focused_pane = self.ws.layout.panes()[0].0;
            }
            self.ws.active = self.active_session();
            self.schedule_save(cx);
            cx.notify();
        }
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
        self.focused_pane = self.ws.layout.panes()[0].0;
        self.ws.active = self.active_session();
        self.schedule_save(cx);
        cx.notify();
    }

    /// Rearranges the existing panes (Grid menu); each keeps its tab.
    fn rearrange(&mut self, f: fn(&mut LayoutNode), cx: &mut Context<Self>) {
        f(&mut self.ws.layout);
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

    pub fn hosts(&self) -> &HostsFile {
        &self.hosts
    }

    pub fn set_hosts(&mut self, h: HostsFile, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = h.save() {
            window.push_notification(Notification::error(format!("Cannot save hosts: {e}")), cx);
        }
        self.hosts = h;
        self.refresh_pip_titles(cx);
        cx.notify();
    }

    pub fn session(&self, id: &SessionId) -> Option<&Session> {
        self.ws.session(id)
    }

    /// Points an open tab at a new source (and optionally a new title), and
    /// restarts it if the source changed. The tab keeps its place in the
    /// grid, its filter, wrap and zoom, and its floating copies and PiP windows.
    /// A source that is already open in another tab is shown there instead.
    pub fn update_session_source(&mut self, id: &SessionId, spec: SourceSpec, title: Option<Option<String>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cur) = self.ws.session(id).cloned() else { return };
        if let Some(other) = self.ws.sessions.iter().find(|s| s.id != *id && s.spec == spec).map(|s| s.id.clone()) {
            let name = self.session_title(&other);
            window.push_notification(Notification::info(format!("That log is already open in the tab \"{name}\"")), cx);
            self.show_session(&other, window, cx);
            return;
        }
        let source_changed = cur.spec != spec;
        if let SourceSpec::File { path } = &spec {
            let p = path.clone();
            cx.update_global::<UiConfig, _>(|c, _| c.settings.remember_recent(p));
        }
        if let Some(s) = self.ws.session_mut(id) {
            s.spec = spec;
            if let Some(t) = title {
                s.title = t;
            }
            // Saved in the Edit form: the user has seen what it runs.
            s.held = false;
        }
        if source_changed || cur.held {
            self.restart_session(id, window, cx);
        }
        self.refresh_pip_titles(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Sets or clears a tab's color (the bar beside its title).
    pub fn set_session_color(&mut self, id: &SessionId, color: Option<String>, cx: &mut Context<Self>) {
        if let Some(s) = self.ws.session_mut(id) {
            s.color = crate::theme::tab_color_key(color.as_deref()).map(str::to_string);
        }
        self.refresh_pip_titles(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn rename_session(&mut self, id: &SessionId, title: String, cx: &mut Context<Self>) {
        if let Some(s) = self.ws.session_mut(id) {
            s.title = (!title.trim().is_empty()).then_some(title);
        }
        self.refresh_pip_titles(cx);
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
    /// Restarts every tab (or only those shown in a pane): files are reopened,
    /// commands run again, SSH logs reconnect.
    pub fn restart_tabs(&mut self, on_screen_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<SessionId> = self.ws.sessions.iter().filter(|s| !on_screen_only || self.ws.layout.pane_of(&s.id).is_some()).map(|s| s.id.clone()).collect();
        let n = ids.len();
        for id in &ids {
            self.restart_session(id, window, cx);
        }
        let what = if on_screen_only { "on screen" } else { "in this workspace" };
        window.push_notification(Notification::info(match n {
            0 => format!("No tabs {what} to restart"),
            1 => format!("Restarted 1 tab {what}"),
            _ => format!("Restarted {n} tabs {what}"),
        }), cx);
    }

    pub fn restart_session(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.ws.session(id).cloned() else { return };
        if let Some(l) = self.live.remove(id) {
            self.engine.close(&l.source);
        }
        self.start_live(&s, window, cx);
        // Floating copies and PiP windows read the old source: rebuild them.
        self.sync_extra_prefs(cx);
        let floats: Vec<FloatPane> = self.ws.floats.iter().filter(|f| &f.session == id).cloned().collect();
        let pips: Vec<PipPane> = self.ws.pips.iter().filter(|p| &p.session == id).cloned().collect();
        self.close_extra_windows(|s| s == id, cx);
        for f in &floats {
            self.start_float(f, window, cx);
        }
        for p in &pips {
            self.start_pip(p, cx);
        }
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

// ------------------------------------------------------------ workspaces

/// `#rrggbb` as a color.
pub fn parse_hex(s: &str) -> Option<Hsla> {
    let v = u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok()?;
    Some(rgb(v).into())
}

impl TailApp {
    /// Shows workspace `name` in place of this one: the other workspace
    /// opens where this window is, then this one closes (one process per
    /// workspace). If it is already open elsewhere, that window comes forward.
    pub fn switch_workspace(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if name == tail_app::paths::workspace() {
            return;
        }
        if crate::instance::is_running(name) {
            crate::instance::hand_off(name, &[]);
            return;
        }
        self.sync_extra_prefs(cx);
        self.save_now();
        let bounds = crate::format_bounds(window.window_bounds());
        match crate::instance::launch_workspace(name, Some(&bounds)) {
            Ok(()) => self.close_when_running(name, cx),
            Err(e) => window.push_notification(Notification::error(format!("Cannot open \"{name}\": {e}")), cx),
        }
    }

    /// Quits once workspace `name` has a window (or after a few seconds),
    /// so the screen is never empty in between.
    fn close_when_running(&mut self, name: &str, cx: &mut Context<Self>) {
        self.leaving = true;
        let target = name.to_string();
        cx.spawn(async move |_, cx| {
            for _ in 0..60 {
                if crate::instance::is_running(&target) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            // Give the new window a moment to draw.
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// Opens workspace `name` in its own window (or brings it forward).
    pub fn open_workspace_window(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if crate::instance::is_running(name) {
            crate::instance::hand_off(name, &[]);
        } else if let Err(e) = crate::instance::launch_workspace(name, None) {
            window.push_notification(Notification::error(format!("Cannot open \"{name}\": {e}")), cx);
        }
    }

    /// Creates an empty workspace and opens it here or in a new window.
    pub fn create_workspace(&mut self, name: &str, here: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = workspaces::create(name) {
            return window.push_notification(Notification::error(format!("Cannot create \"{name}\": {e}")), cx);
        }
        if here { self.switch_workspace(name, window, cx) } else { self.open_workspace_window(name, window, cx) }
    }

    /// Copies this workspace (tabs, grid, floating copies, PiP windows,
    /// color) and opens the copy here or in a new window.
    pub fn duplicate_workspace(&mut self, name: &str, here: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_extra_prefs(cx);
        self.save_now();
        if let Err(e) = workspaces::duplicate(&tail_app::paths::workspace(), name) {
            return window.push_notification(Notification::error(format!("Cannot duplicate: {e}")), cx);
        }
        if here { self.switch_workspace(name, window, cx) } else { self.open_workspace_window(name, window, cx) }
    }

    /// Renames this workspace: saves, renames its folder, and reopens it
    /// under the new name in this window's place.
    pub fn rename_workspace(&mut self, to: &str, window: &mut Window, cx: &mut Context<Self>) {
        let from = tail_app::paths::workspace();
        self.sync_extra_prefs(cx);
        self.save_now();
        if let Err(e) = workspaces::rename(&from, to) {
            return window.push_notification(Notification::error(format!("Cannot rename: {e}")), cx);
        }
        let bounds = crate::format_bounds(window.window_bounds());
        match crate::instance::launch_workspace(to, Some(&bounds)) {
            Ok(()) => self.close_when_running(to, cx),
            Err(e) => window.push_notification(Notification::error(format!("Renamed, but cannot reopen: {e}")), cx),
        }
    }

    pub fn set_accent(&mut self, hex: Option<String>, cx: &mut Context<Self>) {
        let _ = workspaces::set_accent(&tail_app::paths::workspace(), hex.clone());
        self.accent = hex.as_deref().and_then(parse_hex);
        cx.notify();
    }

    /// Opens settings at a section (e.g. "Workspaces").
    pub fn open_settings_section(&mut self, section: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_settings {
            self.toggle_settings(window, cx);
        }
        if let Some(sv) = &self.settings_view {
            let section = section.to_string();
            sv.update(cx, |sv, cx| sv.show_section(&section, window, cx));
        }
    }

    /// The accent may have been changed in Settings › Workspaces.
    pub fn reload_accent(&mut self, cx: &mut Context<Self>) {
        self.accent = workspaces::accent(&tail_app::paths::workspace()).as_deref().and_then(parse_hex);
        cx.notify();
    }
}

// ------------------------------------------------- floating copies and PiP

impl TailApp {
    /// Floating and PiP views of a tab.
    fn extra_views(&self, id: &SessionId, _cx: &App) -> Vec<Entity<LogView>> {
        self.floats.iter().filter(|f| &f.session == id).map(|f| f.view.clone()).chain(self.pips.iter().filter(|p| &p.session == id).map(|p| p.view.clone())).collect()
    }

    /// Copies follow state from floating/PiP views into the workspace (the
    /// other preferences are copied when they change).
    fn sync_extra_prefs(&mut self, cx: &App) {
        for f in &self.floats {
            let follow = f.view.read(cx).follow;
            if let Some(x) = self.ws.floats.iter_mut().find(|x| x.id == f.id) {
                x.view.follow = follow;
            }
        }
        for p in &self.pips {
            let follow = p.view.read(cx).follow;
            if let Some(x) = self.ws.pips.iter_mut().find(|x| x.id == p.id) {
                x.view.follow = follow;
            }
        }
    }

    /// Closes floating views and PiP windows of matching tabs (the saved
    /// entries stay; see `drop_extras`).
    fn close_extra_windows(&mut self, matches: impl Fn(&SessionId) -> bool, cx: &mut Context<Self>) {
        self.floats.retain(|f| !matches(&f.session));
        let (gone, keep): (Vec<PipLive>, Vec<PipLive>) = std::mem::take(&mut self.pips).into_iter().partition(|p| matches(&p.session));
        self.pips = keep;
        for p in gone {
            let _ = p.window.update(cx, |_, window, _| window.remove_window());
        }
        self.apply_efficiency(cx);
    }

    /// Closes floating views and PiP windows of matching tabs for good.
    fn drop_extras(&mut self, matches: impl Fn(&SessionId) -> bool, cx: &mut Context<Self>) {
        self.close_extra_windows(&matches, cx);
        self.ws.floats.retain(|f| !matches(&f.session));
        self.ws.pips.retain(|p| !matches(&p.session));
    }

    /// Wrap, zoom and "show original lines" of the tab's grid view, for a new copy.
    fn copy_prefs(&self, id: &SessionId, cx: &App) -> ViewPrefs {
        let (wrap, zoom, original_lines) = match self.live.get(id) {
            Some(l) => {
                let v = l.view.read(cx);
                (v.wrap_override(), v.zoom, v.show_original())
            }
            None => (None, 1.0, false),
        };
        ViewPrefs { follow: true, filter: None, wrap, zoom, original_lines }
    }

    /// Opens a floating copy of a tab over the grid.
    pub fn open_float(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.live.contains_key(id) {
            return;
        }
        self.show_settings = false;
        let n = self.ws.floats.len() as f32;
        let rect = Rect { x: 48.0 + 28.0 * (n % 8.0), y: 36.0 + 28.0 * (n % 8.0), w: 680.0, h: 380.0 };
        // Opens expanded (for a good look right now); the button in its header
        // shrinks it to `rect`, a movable and resizable card.
        let fp = FloatPane { id: self.ws.next_extra_id(), session: id.clone(), rect, expanded: true, view: self.copy_prefs(id, cx) };
        self.start_float(&fp, window, cx);
        if let Some(f) = self.floats.last() {
            f.view.focus_handle(cx).focus(window, cx);
        }
        self.ws.floats.push(fp);
        self.schedule_save(cx);
        cx.notify();
    }

    fn start_float(&mut self, fp: &FloatPane, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live.get(&fp.session) else { return };
        let source = l.source.clone();
        let view = cx.new(|cx| LogView::new(fp.session.clone(), source, fp.view.follow, fp.view.wrap, fp.view.zoom, cx).with_original(fp.view.original_lines).with_shared_search(cx));
        if let Some(f) = &fp.view.filter {
            view.update(cx, |v, cx| v.restore_filter(f, window, cx));
        }
        let fid = fp.id;
        let sid = fp.session.clone();
        let sub = cx.subscribe_in(&view, window, move |this, _, ev: &LogViewEvent, _w, cx| match ev {
            LogViewEvent::Activated => this.raise_float(fid, cx),
            LogViewEvent::RunHeld => {}
            LogViewEvent::ReachedEnd => this.refresh_unread(&sid, cx),
            LogViewEvent::BarsChanged => cx.notify(),
            LogViewEvent::FilterChanged(f) => {
                if let Some(x) = this.ws.floats.iter_mut().find(|x| x.id == fid) {
                    x.view.filter = f.clone();
                }
                this.schedule_save(cx);
            }
            LogViewEvent::PrefsChanged { wrap, zoom, original } => {
                if let Some(x) = this.ws.floats.iter_mut().find(|x| x.id == fid) {
                    x.view.wrap = *wrap;
                    x.view.zoom = *zoom;
                    x.view.original_lines = *original;
                }
                this.schedule_save(cx);
                cx.notify();
            }
        });
        self.floats.push(FloatLive { id: fid, session: fp.session.clone(), view, _sub: sub });
        self.engine.kick();
    }

    fn close_float(&mut self, fid: u64, cx: &mut Context<Self>) {
        self.floats.retain(|f| f.id != fid);
        self.ws.floats.retain(|f| f.id != fid);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Expanded (fills the grid area) or the movable card size.
    fn toggle_float_expanded(&mut self, fid: u64, cx: &mut Context<Self>) {
        if let Some(f) = self.ws.floats.iter_mut().find(|f| f.id == fid) {
            f.expanded = !f.expanded;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Draws a floating card above the others.
    fn raise_float(&mut self, fid: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.ws.floats.iter().position(|f| f.id == fid)
            && i + 1 != self.ws.floats.len()
        {
            let f = self.ws.floats.remove(i);
            self.ws.floats.push(f);
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Turns a floating card into a PiP window with the same view settings.
    fn float_to_pip(&mut self, fid: u64, cx: &mut Context<Self>) {
        self.sync_extra_prefs(cx);
        let Some(fp) = self.ws.floats.iter().find(|f| f.id == fid).cloned() else { return };
        self.close_float(fid, cx);
        self.open_pip_with(&fp.session, fp.view, cx);
    }

    /// Opens a tab in a picture-in-picture window.
    pub fn open_pip(&mut self, id: &SessionId, cx: &mut Context<Self>) {
        let prefs = self.copy_prefs(id, cx);
        self.open_pip_with(id, prefs, cx);
    }

    fn open_pip_with(&mut self, id: &SessionId, view: ViewPrefs, cx: &mut Context<Self>) {
        if !self.live.contains_key(id) {
            return;
        }
        let s = self.settings(cx);
        let pp = PipPane { id: self.ws.next_extra_id(), session: id.clone(), rect: None, opacity: s.pip_opacity, flash: s.pip_flash, flash_on: s.pip_flash_on, view };
        self.start_pip(&pp, cx);
        self.ws.pips.push(pp);
        self.schedule_save(cx);
        cx.notify();
    }

    fn start_pip(&mut self, pp: &PipPane, cx: &mut Context<Self>) {
        let Some(l) = self.live.get(&pp.session) else { return };
        let source = l.source.clone();
        let app = cx.entity().downgrade();
        let main = self.main_window;
        // Stagger new windows so they do not hide each other.
        let n = self.pips.len() as f32;
        let pp2 = pp.clone();
        let title: SharedString = self.session_title(&pp.session).into();
        let color = self.ws.session(&pp.session).and_then(|s| s.color.clone());
        match crate::pip::open(pp2, title, color, source, app, main, n, cx) {
            Ok((window, pip)) => {
                let view = pip.read(cx).view.clone();
                self.pips.push(PipLive { id: pp.id, session: pp.session.clone(), window, pip, view });
                self.engine.kick();
                self.apply_efficiency(cx);
            }
            Err(e) => eprintln!("cannot open PiP window: {e}"),
        }
    }

    /// Tab titles or colors changed (rename, host name, color): tell the
    /// PiP windows.
    fn refresh_pip_titles(&self, cx: &mut Context<Self>) {
        for p in &self.pips {
            let t: SharedString = self.session_title(&p.session).into();
            let color = self.ws.session(&p.session).and_then(|s| s.color.clone());
            p.pip.update(cx, |v, cx| {
                if v.title != t || v.color != color {
                    v.title = t;
                    v.color = color;
                    cx.notify();
                }
            });
        }
    }

    /// A PiP window closed itself.
    pub fn forget_pip(&mut self, pid: u64, cx: &mut Context<Self>) {
        self.pips.retain(|p| p.id != pid);
        self.ws.pips.retain(|p| p.id != pid);
        self.apply_efficiency(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// Changes a PiP window's saved state.
    pub fn update_pip(&mut self, pid: u64, f: impl FnOnce(&mut PipPane), cx: &mut Context<Self>) {
        if let Some(p) = self.ws.pips.iter_mut().find(|p| p.id == pid) {
            f(p);
            self.schedule_save(cx);
        }
    }
}

// ---------------------------------------------------------------- rendering

impl TailApp {
    fn kind_icon(spec: &SourceSpec) -> Icon {
        match spec {
            SourceSpec::File { .. } => Icon::new(IconName::FileText),
            SourceSpec::Rotating { .. } => Icon::empty().path("icons/file-clock.svg"),
            SourceSpec::Ssh { .. } => Icon::new(IconName::Globe),
            SourceSpec::Command { .. } => Icon::new(IconName::SquareTerminal),
        }
    }

    /// Full description for the tab tooltip and the status bar; a rotating
    /// tab names the file it follows now.
    fn describe(&self, s: &Session) -> String {
        match (&s.spec, self.shown_file(&s.id)) {
            (SourceSpec::Rotating { pattern, .. }, Some(f)) => format!("{} (newest of {pattern})", f.display()),
            _ => s.describe(),
        }
    }

    /// The file a tab shows now: a file tab's path, or the file a rotating
    /// tab follows at the moment.
    pub fn shown_file(&self, id: &SessionId) -> Option<PathBuf> {
        match &self.ws.session(id)?.spec {
            SourceSpec::File { path } => Some(path.clone()),
            SourceSpec::Rotating { .. } => self.live.get(id).and_then(|l| l.source.current_file()),
            _ => None,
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
        let tip = format!("{}\n{}", self.describe(s), status.as_ref().map(|s| s.label()).unwrap_or_default());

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
        let path_for_menu = matches!(s.spec, SourceSpec::File { .. } | SourceSpec::Rotating { .. }).then_some(());
        let color_for_menu = s.color.clone();

        h_flex()
            .id(SharedString::from(format!("tab-{}", s.id)))
            .occlude()
            // The tab blocks the mouse for the list behind it, so it passes the
            // wheel on: the tab strip and the tab list scroll from over a tab.
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| this.scroll_tabs(e, vertical, window, cx)))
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
            .children(crate::theme::color_bar(s.color.as_deref(), cx))
            .child(
                Self::kind_icon(&s.spec)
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
                    .tooltip(crate::actions::tip("Close tab", "CloseTab", cx))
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
            .context_menu(move |menu: PopupMenu, window, cx| {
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
                    .separator();
                m = session_menu_items(m, me.clone(), ctx_id.clone(), path_for_menu.is_some(), color_for_menu.clone(), window, cx);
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
                .menu("Open rotating log (newest matching file)…", Box::new(OpenRotating))
                .menu("Reopen closed tab", Box::new(ReopenClosedTab))
                .separator()
                .menu("Restart tabs on screen", Box::new(RestartTabsOnScreen))
                .menu("Restart all tabs", Box::new(RestartAllTabs))
                .separator()
                .menu("Open a workspace in a new window…", Box::new(OpenWorkspace));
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

    /// Grid arrangements (the tabs stay; only the panes change).
    fn grid_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let single = self.ws.layout.pane_count() < 2;
        Button::new("grid").ghost().small().icon(IconName::LayoutDashboard).tooltip("Grid: arrange the panes").dropdown_menu(move |menu, _, _| {
            let existing = |label: &'static str, f: fn(&mut LayoutNode)| {
                let me = me.clone();
                PopupMenuItem::new(label).disabled(single).on_click(move |_, _, cx| {
                    let _ = me.update(cx, |this, cx| this.rearrange(f, cx));
                })
            };
            let preset = |label: &'static str, mk: fn() -> LayoutNode| {
                let me = me.clone();
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let _ = me.update(cx, |this, cx| this.apply_preset(mk(), cx));
                })
            };
            menu.label("Arrange")
                .item(preset("Single pane", || LayoutNode::pane(1, None)))
                .item(preset("2 columns", || LayoutNode::columns(2)))
                .item(preset("3 columns", || LayoutNode::columns(3)))
                .item(preset("2 rows", || LayoutNode::rows(2)))
                .item(preset("2 × 2 grid", || LayoutNode::grid(2, 2)))
                .item(preset("3 × 2 grid", || LayoutNode::grid(2, 3)))
                .item(preset("1 large + 2 stacked", LayoutNode::one_plus_two))
                .separator()
                .label("Rearrange the panes you have")
                .item(existing("Tile evenly", LayoutNode::retile_even))
                .item(existing("All in columns", LayoutNode::retile_columns))
                .item(existing("All in rows", LayoutNode::retile_rows))
                .item(existing("Equal sizes (keep the arrangement)", LayoutNode::equalize))
                .separator()
                .menu("Split focused pane right", Box::new(SplitRight))
                .menu("Split focused pane down", Box::new(SplitDown))
                .menu("Close focused pane", Box::new(ClosePane))
        })
    }

    /// The workspace name in the title bar, with its menu.
    fn workspace_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let current = tail_app::paths::workspace();
        let theme = cx.theme().clone();
        let accent = self.accent;
        // Long names are shortened so the title bar buttons keep their room.
        let label = if current.chars().count() > 24 { format!("{}…", current.chars().take(23).collect::<String>().trim_end()) } else { current.clone() };
        let tip = format!("Workspace \"{current}\": switch, open another in a new window, new, duplicate, rename, color");
        h_flex()
            .id("ws-menu-wrap")
            .occlude()
            .flex_none()
            // Space between "Tailpane" and the workspace dot.
            .ml_3()
            .items_center()
            .gap_1()
            .child(div().size(px(8.)).rounded_full().bg(accent.unwrap_or(theme.muted_foreground.opacity(0.5))))
            .child(
                Button::new("workspace")
                    .ghost()
                    .small()
                    .label(label)
                    .tooltip(tip)
                    .dropdown_menu(move |menu, window, cx| {
                        let names = workspaces::list();
                        let others: Vec<(String, bool)> = names.iter().filter(|n| **n != current).map(|n| (n.clone(), crate::instance::is_running(n))).collect();
                        let mut m = menu.label(format!("Workspace: {current}"));
                        if !others.is_empty() {
                            let (me1, me2, o1, o2) = (me.clone(), me.clone(), others.clone(), others.clone());
                            m = m
                                .submenu("Switch to (this window)", window, cx, move |sub, _, _| {
                                    let mut sub = sub;
                                    for (n, open) in &o1 {
                                        let me = me1.clone();
                                        let name = n.clone();
                                        let label = if *open { format!("{n}   (open in another window)") } else { n.clone() };
                                        sub = sub.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                            let _ = me.update(cx, |this, cx| this.switch_workspace(&name, window, cx));
                                        }));
                                    }
                                    sub
                                })
                                .submenu("Open in a new window", window, cx, move |sub, _, _| {
                                    let mut sub = sub;
                                    for (n, open) in &o2 {
                                        let me = me2.clone();
                                        let name = n.clone();
                                        let label = if *open { format!("{n}   (bring to front)") } else { n.clone() };
                                        sub = sub.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                            let _ = me.update(cx, |this, cx| this.open_workspace_window(&name, window, cx));
                                        }));
                                    }
                                    sub
                                });
                        }
                        let (me3, me4, me5, me6, me7) = (me.clone(), me.clone(), me.clone(), me.clone(), me.clone());
                        let can_rename = current != workspaces::DEFAULT;
                        m = m
                            .separator()
                            .item(PopupMenuItem::new("New workspace…").on_click(move |_, window, cx| {
                                let _ = me3.update(cx, |this, cx| crate::dialogs::workspace_name(this, crate::dialogs::WorkspaceDialog::New, window, cx));
                            }))
                            .item(PopupMenuItem::new("Duplicate this workspace…").on_click(move |_, window, cx| {
                                let _ = me4.update(cx, |this, cx| crate::dialogs::workspace_name(this, crate::dialogs::WorkspaceDialog::Duplicate, window, cx));
                            }));
                        if can_rename {
                            m = m.item(PopupMenuItem::new("Rename this workspace…").on_click(move |_, window, cx| {
                                let _ = me5.update(cx, |this, cx| crate::dialogs::workspace_name(this, crate::dialogs::WorkspaceDialog::Rename, window, cx));
                            }));
                        }
                        m.submenu("Color", window, cx, move |sub, _, _| {
                            let mut sub = sub;
                            let me = me6.clone();
                            sub = sub.item(PopupMenuItem::new("None").on_click(move |_, _, cx| {
                                let _ = me.update(cx, |this, cx| this.set_accent(None, cx));
                            }));
                            for (label, hex) in workspaces::ACCENTS {
                                let me = me6.clone();
                                sub = sub.item(PopupMenuItem::new(*label).on_click(move |_, _, cx| {
                                    let _ = me.update(cx, |this, cx| this.set_accent(Some(hex.to_string()), cx));
                                }));
                            }
                            sub
                        })
                        .separator()
                        .item(PopupMenuItem::new("Manage workspaces…").on_click(move |_, window, cx| {
                            let _ = me7.update(cx, |this, cx| this.open_settings_section("Workspaces", window, cx));
                        }))
                    }),
            )
    }

    fn render_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let top_tabs = self.settings(cx).tab_position == TabPosition::Top;
        let dark = crate::theme::is_dark(cx);
        let tabs: Vec<AnyElement> = if top_tabs { self.ws.sessions.iter().enumerate().map(|(i, s)| self.render_tab(i, s, false, cx)).collect() } else { vec![] };
        let _ = window;
        let title_bg = match self.accent {
            Some(a) => theme.title_bar.blend(a.opacity(0.16)),
            None => theme.title_bar,
        };
        TitleBar::new()
            .bg(title_bg)
            .border_color(theme.title_bar_border)
            .child(
                // Absolutely placed, so it adds nothing to the kit's title bar
                // width: that box never shrinks below its content, and a long
                // tab strip pushed the buttons and the window controls
                // (minimize, maximize, close) out of the window. This way the
                // controls and buttons keep their room and the tabs scroll.
                h_flex()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .min_w_0()
                    .items_end()
                    .gap_1()
                    .child(h_flex().flex_none().h_full().items_center().gap_1().px_2().child(img(app_icon()).size(px(18.))).child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Tailpane")).child(self.workspace_menu(cx)))
                    .when(top_tabs, |d| {
                        // The strip is as wide as its tabs, up to the room the name, the
                        // "+" button and the title bar buttons leave; then it scrolls.
                        // "+" follows it, so it stays visible however many tabs there are.
                        d.child(
                            h_flex()
                                .id("tabstrip")
                                .min_w_0()
                                .h_full()
                                .items_end()
                                .gap_0p5()
                                .overflow_x_scroll()
                                .track_scroll(&self.top_tab_scroll)
                                .children(tabs),
                        )
                        .child(div().id("add-wrap").occlude().flex_none().h_full().flex().items_center().child(self.add_menu(cx)))
                        // Dropping after the last tab moves the tab last.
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
                            .child(self.grid_menu(cx))
                            .child({
                                let on_top = self.settings(cx).always_on_top;
                                Button::new("on-top")
                                    .small()
                                    .when(on_top, |b| b.primary())
                                    .when(!on_top, |b| b.ghost())
                                    .icon(Icon::empty().path(if on_top { "icons/pin.svg" } else { "icons/pin-off.svg" }))
                                    .tooltip(if on_top { crate::actions::tip("Always on top: on", "ToggleAlwaysOnTop", cx) } else { crate::actions::tip("Keep this window on top of other apps", "ToggleAlwaysOnTop", cx) })
                                    .on_click(cx.listener(|_, _, _, cx| toggle_on_top(cx)))
                            })
                            .child(Button::new("tabpos").ghost().small().icon(if top_tabs { Icon::new(IconName::PanelLeft) } else { Icon::empty().path("icons/panel-top.svg") }).tooltip(if top_tabs { crate::actions::tip("Show tabs on the left", "ToggleTabPosition", cx) } else { crate::actions::tip("Show tabs on top", "ToggleTabPosition", cx) }).on_click(cx.listener(|_, _, _, cx| toggle_tab_position(cx))))
                            .child({
                                // A dropdown like the Grid menu: every installed theme,
                                // and the interface scale.
                                let me = cx.entity().downgrade();
                                Button::new("theme").ghost().small().icon(if dark { IconName::Sun } else { IconName::Moon }).tooltip("Theme and interface scale").dropdown_menu(move |menu, window, cx| {
                                    let current = cx.global::<UiConfig>().settings.theme.clone();
                                    let scale = cx.global::<UiConfig>().settings.ui_scale_percent;
                                    let mut m = menu.label("Theme");
                                    for (key, label) in crate::theme::choices(cx) {
                                        let k = key.to_string();
                                        m = m.item(PopupMenuItem::new(label).checked(current == k).on_click(move |_, _, cx| {
                                            let k = k.clone();
                                            cx.update_global::<UiConfig, _>(|c, _| c.settings.theme = k);
                                        }));
                                    }
                                    let me = me.clone();
                                    m.separator()
                                        .submenu("Interface scale", window, cx, move |sub, _, _| {
                                            let mut sub = sub;
                                            for p in tail_app::UI_SCALE_STEPS {
                                                sub = sub.item(PopupMenuItem::new(format!("{p} %")).checked(scale == p).on_click(move |_, _, cx| {
                                                    cx.update_global::<UiConfig, _>(|c, _| c.settings.ui_scale_percent = p);
                                                }));
                                            }
                                            sub.separator().menu("Larger interface", Box::new(LargerInterface)).menu("Smaller interface", Box::new(SmallerInterface))
                                        })
                                        .separator()
                                        .item(PopupMenuItem::new("Theme editor…").on_click(move |_, window, cx| {
                                        let _ = me.update(cx, |this, cx| this.open_settings_section("Themes", window, cx));
                                    }))
                                })
                            })
                            .child(Button::new("settings").ghost().small().icon(IconName::Settings).tooltip(crate::actions::tip("Settings", "OpenSettings", cx)).on_click(cx.listener(|this, _, w, cx| this.toggle_settings(w, cx)))),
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
                    .track_scroll(&self.side_tab_scroll)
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
                        let (p1, p2) = (path.clone(), path.clone());
                        let ix = i - 1;
                        let key = format!("div-{path:?}-{i}");
                        let hot = self.hot_dividers.contains(&key);
                        let (k1, k2) = (key.clone(), key.clone());
                        let record = self.divider_bounds.clone();
                        let owner = path.clone();
                        items.push(
                            div()
                                .id(SharedString::from(key.clone()))
                                .relative()
                                .child(
                                    canvas(
                                        move |bounds, _, _| {
                                            record.borrow_mut().insert(key.clone(), (bounds, owner.clone(), ix));
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full(),
                                )
                                .flex_none()
                                .when(row, |d| d.w(px(DIVIDER)).h_full().cursor_col_resize())
                                .when(!row, |d| d.h(px(DIVIDER)).w_full().cursor_row_resize())
                                .bg(if hot { theme.primary } else { theme.border })
                                .hover(|d| d.bg(theme.primary))
                                .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Drag to resize · Middle-click or Ctrl+click to merge these two panes").build(window, cx))
                                // Merge the panes on both sides: middle-click, or Ctrl+click.
                                .on_mouse_up(MouseButton::Middle, cx.listener(move |this, ev: &MouseUpEvent, w, cx| {
                                    let along = this.along_divider(&k1, ev.position, row);
                                    this.merge_at(&p1, ix, along, w, cx);
                                }))
                                .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                                    if ev.standard_click() && ev.modifiers().control {
                                        let along = this.along_divider(&k2, ev.position(), row);
                                        this.merge_at(&p2, ix, along, w, cx);
                                    }
                                }))
                                .on_drag(drag, |_, _, _, cx| cx.new(|_| EmptyGhost))
                                .into_any_element(),
                        );
                    }
                    let mut p = path.clone();
                    p.push(i);
                    let child = self.render_node(c, p, cx);
                    items.push(div().when(row, |d| d.w(relative(*f)).h_full()).when(!row, |d| d.h(relative(*f)).w_full()).flex_shrink_1().min_w_0().min_h_0().overflow_hidden().child(child).into_any_element());
                }
                let my_path = path.clone();
                let record = self.split_bounds.clone();
                let rec_path = path.clone();
                div()
                    .id(SharedString::from(format!("split-{path:?}")))
                    .relative()
                    .size_full()
                    .flex()
                    .when(row, |d| d.flex_row())
                    .when(!row, |d| d.flex_col())
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                record.borrow_mut().insert(rec_path.clone(), bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(items)
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DividerDrag>, _, cx| {
                        let d = ev.drag(cx).clone();
                        if d.path != my_path {
                            return;
                        }
                        let pos = if row { ev.event.position.x } else { ev.event.position.y };
                        // The divider's center follows the mouse, or snaps to a
                        // parallel divider nearby (hold Alt to place freely).
                        let mut target = f32::from(pos);
                        if !ev.event.modifiers.alt
                            && let Some(c) = this.snap_target(std::slice::from_ref(&d), target, row)
                        {
                            target = c;
                        }
                        if this.move_divider(&d, target, row) {
                            this.schedule_save(cx);
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    /// A floating copy of a tab: header (drag to move), log, resize corner.
    fn render_float(&self, f: &FloatPane, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let live = self.floats.iter().find(|x| x.id == f.id)?;
        let s = self.ws.session(&f.session)?;
        let theme = cx.theme().clone();
        let fid = f.id;
        let title: SharedString = self.title_of(s).into();
        let status = self.live.get(&f.session).map(|l| l.source.snapshot().status).filter(|st| *st != Status::Live);
        // Keep the card reachable if the window got smaller since it was placed.
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let x = f.rect.x.min((vw - 120.0).max(0.0)).max(0.0);
        let y = f.rect.y.min((vh - 120.0).max(0.0)).max(0.0);
        let rect = Rect { x, y, ..f.rect };
        let grab = move |this: &mut TailApp, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<TailApp>| {
            this.float_grab = Some(FloatGrab { id: fid, mouse: ev.position, rect });
            this.raise_float(fid, cx);
        };
        let n = 1_000_000 + fid as usize;
        let expanded = f.expanded;
        let header = h_flex()
            .id(("float-header", fid as usize))
            .flex_none()
            .h(px(28.))
            .px_2()
            .gap_1()
            .items_center()
            .bg(theme.tab_active)
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .when(!expanded, |d| d.cursor_move())
            .children(crate::theme::color_bar(s.color.as_deref(), cx))
            .child(Icon::empty().path("icons/app-window.svg").xsmall().text_color(theme.primary))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
            .when_some(status, |d, st| d.child(div().text_color(if st.is_problem() { theme.danger } else { theme.muted_foreground }).truncate().max_w(px(200.)).child(st.label())))
            .children(self.view_buttons(n, &live.view, &f.session, cx))
            .child(
                Button::new(("float-expand", fid as usize))
                    .xsmall()
                    .ghost()
                    .icon(Icon::empty().path(if expanded { "icons/minimize-2.svg" } else { "icons/maximize-2.svg" }))
                    .tooltip(if expanded { "Smaller card you can move and resize (double-click the header)" } else { "Expand over the whole grid (double-click the header)" })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_float_expanded(fid, cx))),
            )
            .child(Button::new(("float-pip", fid as usize)).xsmall().ghost().icon(Icon::empty().path("icons/picture-in-picture-2.svg")).tooltip("Pop out to a picture-in-picture window").on_click(cx.listener(move |this, _, _, cx| this.float_to_pip(fid, cx))))
            .child(Button::new(("float-close", fid as usize)).xsmall().ghost().icon(IconName::Close).tooltip("Close this floating copy (the tab stays open)").on_click(cx.listener(move |this, _, _, cx| this.close_float(fid, cx))))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.standard_click() && ev.click_count() == 2 {
                    this.toggle_float_expanded(fid, cx);
                }
            }))
            .when(!expanded, |d| d.on_mouse_down(MouseButton::Left, cx.listener(grab)).on_drag(FloatDrag { id: fid, resize: false }, |_, _, _, cx| cx.new(|_| EmptyGhost)));
        let corner = div()
            .id(("float-resize", fid as usize))
            .absolute()
            .right_0()
            .bottom_0()
            .size(px(14.))
            .cursor_nwse_resize()
            .child(div().absolute().right(px(3.)).bottom(px(3.)).size(px(6.)).border_r_2().border_b_2().border_color(theme.muted_foreground))
            .on_mouse_down(MouseButton::Left, cx.listener(grab))
            .on_drag(FloatDrag { id: fid, resize: true }, |_, _, _, cx| cx.new(|_| EmptyGhost));
        // Expanded: a margin shows the grid behind, so it reads as a copy.
        const MARGIN: f32 = 18.0;
        Some(
            v_flex()
                .id(("float", fid as usize))
                .occlude()
                .absolute()
                .when(expanded, |d| d.top(px(MARGIN)).left(px(MARGIN)).right(px(MARGIN)).bottom(px(MARGIN)))
                .when(!expanded, |d| d.left(px(rect.x)).top(px(rect.y)).w(px(rect.w)).h(px(rect.h)))
                .bg(theme.background)
                .border_1()
                .border_color(theme.primary.opacity(0.6))
                .rounded(px(6.))
                .shadow_lg()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.raise_float(fid, cx)))
                .child(header)
                .child(div().flex_1().min_h_0().child(live.view.clone().cached(StyleRefinement::default().size_full())))
                .when(!expanded, |d| d.child(corner))
                .into_any_element(),
        )
    }

    /// Moves or resizes the dragged floating card, kept inside the grid area.
    fn drag_float(&mut self, ev: &DragMoveEvent<FloatDrag>, cx: &mut Context<Self>) {
        let d = ev.drag(cx).clone();
        let Some(g) = self.float_grab.filter(|g| g.id == d.id) else { return };
        let dx = f32::from(ev.event.position.x - g.mouse.x);
        let dy = f32::from(ev.event.position.y - g.mouse.y);
        let (cw, ch) = (f32::from(ev.bounds.size.width), f32::from(ev.bounds.size.height));
        let Some(f) = self.ws.floats.iter_mut().find(|f| f.id == d.id) else { return };
        let mut r = g.rect;
        if d.resize {
            r.w = (g.rect.w + dx).min(cw - r.x).max(FLOAT_MIN_W);
            r.h = (g.rect.h + dy).min(ch - r.y).max(FLOAT_MIN_H);
        } else {
            r.x = (g.rect.x + dx).min(cw - 120.0).max(0.0);
            r.y = (g.rect.y + dy).min(ch - 28.0).max(0.0);
        }
        if r != f.rect {
            f.rect = r;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Follow, Find, Filter, Wrap, zoom and Info buttons for a log view
    /// (pane headers and floating cards). `n` keeps element ids apart.
    fn view_buttons(&self, n: usize, v: &Entity<LogView>, id: &SessionId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let lv = v.read(cx);
        let (follow, wrap_on, zoom, find_on, filter_on) = (lv.follow, lv.wrap(cx), lv.zoom, lv.find_open(), lv.filter_open());
        let labels = cx.global::<UiConfig>().settings.pane_button_labels;
        let lb = move |b: Button, text: &'static str| if labels { b.label(text) } else { b };
        let toggle = |b: Button, on: bool| if on { b.primary() } else { b.ghost() };
        let (v1, v2, v3, v4, v5, v6, v7) = (v.clone(), v.clone(), v.clone(), v.clone(), v.clone(), v.clone(), v.clone());
        let id = id.clone();
        vec![
            lb(toggle(Button::new(("follow", n)).xsmall(), follow).icon(IconName::ArrowDown), "Follow")
                .tooltip(if follow { "Following new lines (click to pause)".to_string() } else { crate::actions::tip("Paused — click to follow", "FollowTail", cx) })
                .on_click(cx.listener(move |_, _, _, cx| {
                    v1.update(cx, |v, cx| {
                        let f = !v.follow;
                        v.set_follow(f, cx)
                    });
                }))
                .into_any_element(),
            lb(toggle(Button::new(("find", n)).xsmall(), find_on).icon(IconName::Search), "Find").tooltip(crate::actions::tip("Find", "Find", cx)).on_click(cx.listener(move |_, _, w, cx| v2.update(cx, |v, cx| v.toggle_find_bar(w, cx)))).into_any_element(),
            lb(toggle(Button::new(("filter", n)).xsmall(), filter_on).icon(IconName::Eye), "Filter")
                .tooltip(crate::actions::tip("Filter: show or hide lines matching text or a regex", "ToggleFilter", cx))
                .on_click(cx.listener(move |_, _, w, cx| v3.update(cx, |v, cx| v.toggle_filter_bar(w, cx))))
                .into_any_element(),
            lb(toggle(Button::new(("wrap", n)).xsmall(), wrap_on).icon(Icon::empty().path("icons/wrap-text.svg")), "Wrap").tooltip(crate::actions::tip("Wrap long lines in this view", "ToggleWrap", cx)).on_click(cx.listener(move |_, _, _, cx| v4.update(cx, |v, cx| v.toggle_wrap(cx)))).into_any_element(),
            Button::new(("zoom-out", n)).xsmall().ghost().icon(IconName::Minus).tooltip(crate::actions::tip("Smaller text in this view", "ZoomOut", cx)).on_click(cx.listener(move |_, _, _, cx| v5.update(cx, |v, cx| v.set_zoom(v.zoom - 0.1, cx)))).into_any_element(),
            Button::new(("zoom-reset", n)).xsmall().ghost().label(format!("{:.0}%", zoom * 100.0)).tooltip(crate::actions::tip("Reset text size", "ZoomReset", cx)).on_click(cx.listener(move |_, _, _, cx| v6.update(cx, |v, cx| v.set_zoom(1.0, cx)))).into_any_element(),
            Button::new(("zoom-in", n)).xsmall().ghost().icon(IconName::Plus).tooltip(crate::actions::tip("Larger text in this view (also Ctrl+wheel)", "ZoomIn", cx)).on_click(cx.listener(move |_, _, _, cx| v7.update(cx, |v, cx| v.set_zoom(v.zoom + 0.1, cx)))).into_any_element(),
            lb(Button::new(("info", n)).xsmall().ghost().icon(IconName::Info), "Info").tooltip(crate::actions::tip("Session info: host, command, file…", "SessionInfo", cx)).on_click(cx.listener(move |this, _, w, cx| crate::info::open(this, id.clone(), w, cx))).into_any_element(),
        ]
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
                .when_some(s.and_then(|s| crate::theme::color_bar(s.color.as_deref(), cx)), |d, bar| d.child(bar))
                .when_some(s, |d, s| d.child(Self::kind_icon(&s.spec).xsmall().text_color(theme.muted_foreground)))
                .child(div().flex_1().min_w_0().truncate().text_color(if focused { theme.foreground } else { theme.muted_foreground }).font_weight(if focused { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(title))
                .when_some(status.filter(|st| *st != Status::Live), |d, st| d.child(div().text_color(if st.is_problem() { theme.danger } else { theme.muted_foreground }).truncate().max_w(px(260.)).child(st.label())))
                .when_some(view.clone().zip(session.cloned()), |d, (v, id)| d.children(self.view_buttons(pane as usize, &v, &id, cx)))
                .when_some(session.cloned(), |d, id| {
                    let id2 = id.clone();
                    d.child(lb(Button::new(("float", pane as usize)).xsmall().ghost().icon(Icon::empty().path("icons/app-window.svg")), "Float").tooltip(crate::actions::tip("Floating copy over the grid", "FloatTab", cx)).on_click(cx.listener(move |this, _, w, cx| this.open_float(&id, w, cx))))
                        .child(lb(Button::new(("pip", pane as usize)).xsmall().ghost().icon(Icon::empty().path("icons/picture-in-picture-2.svg")), "PiP").tooltip(crate::actions::tip("Picture in picture: a small window on top of other apps", "PipTab", cx)).on_click(cx.listener(move |this, _, _, cx| this.open_pip(&id2, cx))))
                })
                .when(session.is_some(), |d| d.child(self.pane_open_menu(pane, true, cx)))
                .child(lb(Button::new(("split-r", pane as usize)).xsmall().ghost().icon(IconName::PanelRight), "Split right").tooltip("Split right").on_click(cx.listener(move |this, _, _, cx| {
                    // The header's own click would focus this pane again.
                    cx.stop_propagation();
                    this.focused_pane = pane;
                    this.split_focused(DropZone::Right, cx);
                })))
                .child(lb(Button::new(("split-d", pane as usize)).xsmall().ghost().icon(IconName::PanelBottom), "Split down").tooltip("Split down").on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.focused_pane = pane;
                    this.split_focused(DropZone::Bottom, cx);
                })))
                .when(multi, |d| d.child(Button::new(("close-pane", pane as usize)).xsmall().ghost().icon(IconName::Close).tooltip("Close pane (the tab stays open)").on_click(cx.listener(move |this, _, _, cx| {
                    // Otherwise the header's click focuses the pane just removed.
                    cx.stop_propagation();
                    this.close_pane(pane, cx);
                }))))
                .when_some(drag, |d, drag| d.on_drag(drag, |d: &DraggedTab, _, _, cx| cx.new(|_| DragGhost(d.title.clone()))))
                .on_click(cx.listener(move |this, _, _, cx| this.focus_pane(pane, cx)))
                .context_menu({
                    let me = cx.entity().downgrade();
                    let id = session.cloned();
                    let is_file = matches!(s.map(|s| &s.spec), Some(SourceSpec::File { .. } | SourceSpec::Rotating { .. }));
                    let color = s.and_then(|s| s.color.clone());
                    move |menu: PopupMenu, window, cx| pane_header_menu(menu, me.clone(), pane, id.clone(), is_file, multi, color.clone(), window, cx)
                })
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
                            .child(Button::new(("e-rot", pane as usize)).small().outline().icon(Icon::empty().path("icons/file-clock.svg")).label("Rotating log…").tooltip("The newest file matching a pattern, e.g. catalina.*.log: switches when a new one appears").on_click(cx.listener(move |this, _, w, cx| crate::dialogs::open_rotating(this, Some(pane), w, cx))))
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
            left.push(self.describe(s));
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

fn toggle_on_top(cx: &mut App) {
    cx.update_global::<UiConfig, _>(|c, _| c.settings.always_on_top = !c.settings.always_on_top);
}

fn toggle_theme(cx: &mut App) {
    let dark = crate::theme::is_dark(cx);
    cx.update_global::<UiConfig, _>(|c, _| c.settings.theme = if dark { "light".into() } else { "dark".into() });
}

/// Interface scale one step up or down (Theme menu, keyboard shortcuts).
fn step_ui_scale(up: bool, cx: &mut App) {
    cx.update_global::<UiConfig, _>(|c, _| c.settings.ui_scale_percent = tail_app::ui_scale_step(c.settings.ui_scale_percent, up));
}

fn toggle_tab_position(cx: &mut App) {
    cx.update_global::<UiConfig, _>(|c, _| {
        c.settings.tab_position = if c.settings.tab_position == TabPosition::Top { TabPosition::Left } else { TabPosition::Top };
    });
}

/// Open-file / remote / command items that target one pane.
fn pane_menu_items(menu: PopupMenu, me: WeakEntity<TailApp>, pane: PaneId) -> PopupMenu {
    let (m1, m2, m3, m4) = (me.clone(), me.clone(), me.clone(), me);
    menu.item(PopupMenuItem::new("Open file here…").on_click(move |_, window, cx| {
        let _ = m1.update(cx, |_, cx| crate::dialogs::open_file(Some(pane), window, cx));
    }))
    .item(PopupMenuItem::new("Open remote log here…").on_click(move |_, window, cx| {
        let _ = m2.update(cx, |this, cx| crate::dialogs::open_remote(this, Some(pane), window, cx));
    }))
    .item(PopupMenuItem::new("Run command here…").on_click(move |_, window, cx| {
        let _ = m3.update(cx, |this, cx| crate::dialogs::open_command(this, Some(pane), window, cx));
    }))
    .item(PopupMenuItem::new("Open rotating log here…").on_click(move |_, window, cx| {
        let _ = m4.update(cx, |this, cx| crate::dialogs::open_rotating(this, Some(pane), window, cx));
    }))
}

/// Items for one tab's source, shared by the tab menu and the pane header
/// menu: edit, rename, encoding, restart, info, floating copy, PiP, and for
/// files copy path and reveal.
fn session_menu_items(menu: PopupMenu, me: WeakEntity<TailApp>, id: SessionId, is_file: bool, color: Option<String>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let mk = |label: &'static str, f: fn(&mut TailApp, &SessionId, &mut Window, &mut Context<TailApp>)| {
        let (me, id) = (me.clone(), id.clone());
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = me.update(cx, |this, cx| f(this, &id, window, cx));
        })
    };
    let m = menu
        .item(mk("Edit…", |this, id, w, cx| crate::dialogs::edit_session(this, id.clone(), w, cx)))
        .item(mk("Rename…", |this, id, w, cx| crate::dialogs::rename_tab(this, id.clone(), w, cx)))
        .submenu("Color", window, cx, {
            let (me, id) = (me.clone(), id.clone());
            move |sub, _, _| {
                let set = |c: Option<&'static str>| {
                    let (me, id) = (me.clone(), id.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = me.update(cx, |this, cx| this.set_session_color(&id, c.map(str::to_string), cx));
                    }
                };
                // A value the menu does not offer (e.g. edited in a file) shows as None.
                let current = crate::theme::tab_color_key(color.as_deref());
                let mut sub = sub.item(PopupMenuItem::new("None").checked(current.is_none()).on_click(set(None)));
                for (key, label) in crate::theme::TAB_COLORS {
                    sub = sub.item(
                        PopupMenuItem::element(move |_, cx| {
                            h_flex()
                                .gap_2()
                                .items_center()
                                .children(crate::theme::tab_color(Some(key), cx).map(|c| div().flex_none().size(px(12.)).rounded(px(3.)).bg(c)))
                                .child(label)
                        })
                        .checked(current == Some(key))
                        .on_click(set(Some(key))),
                    );
                }
                sub
            }
        })
        .item(mk("Encoding…", |this, id, w, cx| crate::dialogs::choose_encoding(this, id.clone(), w, cx)))
        .item(mk("Restart / reconnect", |this, id, w, cx| this.restart_session(id, w, cx)))
        .item(mk("Info…", |this, id, w, cx| crate::info::open(this, id.clone(), w, cx)))
        .separator()
        // The action only shows its shortcut; the click handler opens this tab.
        .item(mk("Floating copy", |this, id, w, cx| this.open_float(id, w, cx)).action(Box::new(FloatTab)))
        .item(mk("Picture in picture", |this, id, _, cx| this.open_pip(id, cx)).action(Box::new(PipTab)));
    if !is_file {
        return m;
    }
    m.item(mk("Copy path", |this, id, _, cx| {
        if let Some(path) = this.shown_file(id) {
            cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        }
    }))
    .item(mk("Reveal in Explorer", |this, id, _, cx| {
        if let Some(path) = this.shown_file(id) {
            cx.reveal_path(&path);
        }
    }))
}

/// Right-click menu of a pane header: the shown tab's items (as in the tab
/// menu, without the tab strip ones), then what to open in this pane, split,
/// close the pane, close the tab.
#[allow(clippy::too_many_arguments)]
fn pane_header_menu(menu: PopupMenu, me: WeakEntity<TailApp>, pane: PaneId, id: Option<SessionId>, is_file: bool, multi: bool, color: Option<String>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let mut m = menu;
    if let Some(id) = &id {
        m = session_menu_items(m, me.clone(), id.clone(), is_file, color, window, cx).separator();
    }
    m = pane_menu_items(m, me.clone(), pane).separator();
    let pane_item = |label: &'static str, f: fn(&mut TailApp, PaneId, &mut Window, &mut Context<TailApp>)| {
        let me = me.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = me.update(cx, |this, cx| f(this, pane, window, cx));
        })
    };
    m = m
        .item(pane_item("Split right", |this, pane, _, cx| {
            this.focused_pane = pane;
            this.split_focused(DropZone::Right, cx);
        }))
        .item(pane_item("Split down", |this, pane, _, cx| {
            this.focused_pane = pane;
            this.split_focused(DropZone::Bottom, cx);
        }));
    if multi {
        let label = if id.is_some() { "Close pane (the tab stays open)" } else { "Close pane" };
        m = m.item(pane_item(label, |this, pane, _, cx| this.close_pane(pane, cx)));
    }
    if let Some(id) = id {
        let me = me.clone();
        m = m.separator().item(PopupMenuItem::new("Close tab").on_click(move |_, window, cx| {
            let _ = me.update(cx, |this, cx| this.close_session(&id, window, cx));
        }));
    }
    m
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
        // Bring the active tab into view when it changes (or the tabs move). The
        // list must have been laid out in an earlier frame (a scroll handle
        // measures against its last bounds), so a list shown just now waits a frame.
        let revealed = self.active_session().map(|a| (a, left_tabs));
        if revealed != self.revealed_tab {
            self.pending_reveal = revealed.as_ref().and_then(|(a, _)| self.ws.sessions.iter().position(|s| &s.id == a));
            self.revealed_tab = revealed;
        }
        if let Some(ix) = self.pending_reveal {
            if self.tabs_drawn_left == Some(left_tabs) {
                if left_tabs { &self.side_tab_scroll } else { &self.top_tab_scroll }.scroll_to_item(ix);
                self.pending_reveal = None;
            } else {
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            }
        }
        self.tabs_drawn_left = Some(left_tabs);
        let dragging_tab = cx.has_active_drag();
        let layout = self.ws.layout.clone();
        // Junction handles come from the last frame's divider positions.
        let junctions = if self.show_settings { Vec::new() } else { self.junctions() };
        // Dividers and splits record their bounds while drawing; drop the old layout's.
        self.divider_bounds.borrow_mut().clear();
        self.split_bounds.borrow_mut().clear();
        let grid = self.render_node(&layout, vec![], cx);
        let edges = if dragging_tab { self.render_edge_zones(cx) } else { vec![] };

        let content: AnyElement = if self.show_settings && let Some(sv) = &self.settings_view {
            div().flex_1().min_w_0().h_full().child(sv.clone()).into_any_element()
        } else {
            let viewport = window.viewport_size();
            let floats: Vec<AnyElement> = self.ws.floats.clone().iter().filter_map(|f| self.render_float(f, viewport, cx)).collect();
            let origin = self.grid_origin.get();
            let handles: Vec<AnyElement> = junctions
                .into_iter()
                .enumerate()
                .map(|(_, (p, j))| {
                    const HANDLE: f32 = 13.0;
                    let keys: Vec<String> = j.vs.iter().chain(j.hs.iter()).map(divider_key).collect();
                    div()
                        .id(SharedString::from(format!("junction-{}", junction_id(&j))))
                        .absolute()
                        .left(p.x - origin.x - px(HANDLE / 2.0))
                        .top(p.y - origin.y - px(HANDLE / 2.0))
                        .size(px(HANDLE))
                        .occlude()
                        .cursor_move()
                        // No mark of its own: the borders that meet here light up.
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.hot_dividers = keys.clone();
                                cx.notify();
                            } else if !cx.has_active_drag() && !this.hot_dividers.is_empty() {
                                this.hot_dividers.clear();
                                cx.notify();
                            }
                        }))
                        .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Drag to move the borders that meet here").build(window, cx))
                        .on_drag(j, |_, _, _, cx| cx.new(|_| EmptyGhost))
                        .into_any_element()
                })
                .collect();
            let record_origin = self.grid_origin.clone();
            div()
                .id("grid-area")
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .p_1()
                .child(canvas(move |bounds, _, _| record_origin.set(bounds.origin), |_, _, _, _| {}).absolute().size_full())
                .child(grid)
                .children(handles)
                .children(edges)
                .children(floats)
                .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<FloatDrag>, _, cx| this.drag_float(ev, cx)))
                .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<JunctionDrag>, _, cx| this.drag_junction(ev, cx)))
                // The lit borders go dark when the drag ends (the mouse may be elsewhere by then).
                .on_drop(cx.listener(|this, _: &JunctionDrag, _, cx| {
                    this.hot_dividers.clear();
                    cx.notify();
                }))
                .into_any_element()
        };

        self.keep_focus(window, cx);
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_action(cx.listener(|_, _: &OpenFile, window, cx| crate::dialogs::open_file(None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenRemote, window, cx| crate::dialogs::open_remote(this, None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenCommand, window, cx| crate::dialogs::open_command(this, None, window, cx)))
            .on_action(cx.listener(|this, _: &OpenRotating, window, cx| crate::dialogs::open_rotating(this, None, window, cx)))
            .on_action(cx.listener(|_, _: &OpenWorkspace, _, _| crate::instance::launch_another()))
            .on_action(cx.listener(|this, _: &ManageHosts, window, cx| crate::dialogs::manage_hosts(this, window, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(id) = this.active_session() {
                    this.close_session(&id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| this.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|this, _: &RestartAllTabs, w, cx| this.restart_tabs(false, w, cx)))
            .on_action(cx.listener(|this, _: &RestartTabsOnScreen, w, cx| this.restart_tabs(true, w, cx)))
            .on_action(cx.listener(|this, _: &ReopenClosedTab, w, cx| {
                if let Some(s) = this.closed.pop() {
                    this.add_session(s, None, w, cx);
                }
            }))
            .on_action(cx.listener(|_, _: &ToggleTabPosition, _, cx| toggle_tab_position(cx)))
            .on_action(cx.listener(|_, _: &ToggleTheme, _, cx| toggle_theme(cx)))
            .on_action(cx.listener(|_, _: &LargerInterface, _, cx| step_ui_scale(true, cx)))
            .on_action(cx.listener(|_, _: &SmallerInterface, _, cx| step_ui_scale(false, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, w, cx| this.toggle_settings(w, cx)))
            .on_action(cx.listener(|_, _: &ToggleAlwaysOnTop, _, cx| toggle_on_top(cx)))
            .on_action(cx.listener(|this, _: &FloatTab, w, cx| {
                if let Some(id) = this.active_session() {
                    this.open_float(&id, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PipTab, _, cx| {
                if let Some(id) = this.active_session() {
                    this.open_pip(&id, cx);
                }
            }))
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
    /// Actions (shortcuts, menu items) start at the focused element and
    /// bubble up; with the focus nowhere (e.g. after a dialog or a PiP window
    /// took it) they would start at the window root and miss every handler
    /// here. So when the focus is outside this view and no dialog is open,
    /// take it back.
    fn keep_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let f = self.focus.clone();
        if f.contains_focused(window, cx) {
            return;
        }
        window.defer(cx, move |window, cx| {
            if !f.contains_focused(window, cx) && !window.has_active_dialog(cx) && !window.has_active_sheet(cx) {
                f.focus(window, cx);
            }
        });
    }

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
            current_file: self.shown_file(id),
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
