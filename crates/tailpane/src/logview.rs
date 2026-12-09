//! The log view: virtual scrolling over any number of lines (u64 top line,
//! no pixel offsets), follow mode, line selection and copy, find, filter.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::SessionId;
use tail_core::{FilterSpec, LineFilter, LogSource, MatchOptions, Matcher, Shortener, Snapshot};

use crate::actions::*;
use crate::clipboard::{self, ClipboardText};
use crate::highlight::{self, SegStyle};
use crate::live::{SharedSearch, UiConfig};
use crate::save_lines::{self, Rows, SaveJob};
use crate::selection::{Pos, Selection, word_at};
use crate::theme::slot_color;

/// Longest part of a line that is laid out (the rest is cut with "…").
const DISPLAY_CAP: usize = 4096;
/// Most lines copied in one go.
const COPY_CAP: u64 = 200_000;
/// Numbers the copies of all panes and windows, in the order they were asked for.
static COPY_NEXT: AtomicU64 = AtomicU64::new(0);
/// The newest copy that has something for the clipboard: an older one still
/// being read in the background stops, and never replaces it.
static COPY_LATEST: AtomicU64 = AtomicU64::new(0);
/// The clipboard sequence number the last copy left when it put its text there.
static COPY_WRITTEN: AtomicU32 = AtomicU32::new(0);

pub struct ThumbDrag(EntityId);
pub struct HThumbDrag(EntityId);
struct EmptyDrag;
impl Render for EmptyDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct FindBar {
    input: Entity<InputState>,
    opts: MatchOptions,
    matcher: Option<Matcher>,
    /// Text and options `matcher` was made from.
    compiled: Option<(String, MatchOptions)>,
    /// Source line of the current hit.
    current: Option<u64>,
    message: Option<SharedString>,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
    _sub: Subscription,
}

struct FilterBar {
    include: Entity<InputState>,
    exclude: Entity<InputState>,
    opts: MatchOptions,
    filter: Option<LineFilter>,
    /// Texts and options `filter` was made from.
    applied: Option<tail_app::FilterState>,
    error: Option<SharedString>,
    debounce: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl FilterBar {
    fn state(&self, disabled: bool, cx: &App) -> tail_app::FilterState {
        tail_app::FilterState {
            include: self.include.read(cx).value().to_string(),
            exclude: self.exclude.read(cx).value().to_string(),
            case_sensitive: self.opts.case_sensitive,
            regex: self.opts.regex,
            disabled,
        }
    }
}

pub enum LogViewEvent {
    /// The user interacted with the view (focus moves to its pane).
    Activated,
    /// The filter changed: text or options (persisted with the session).
    FilterChanged(Option<tail_app::FilterState>),
    /// Per-pane wrap, zoom or "show original lines" changed (persisted with the session).
    PrefsChanged { wrap: Option<bool>, zoom: f32, original: bool },
    /// The view started following the end again (new lines count as seen).
    ReachedEnd,
    /// The find or filter bar opened or closed.
    BarsChanged,
    /// Run was clicked on an imported tab that was held.
    RunHeld,
}

pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 3.0;

impl EventEmitter<LogViewEvent> for LogView {}

pub struct LogView {
    pub session: SessionId,
    pub source: Arc<LogSource>,
    focus: FocusHandle,
    /// First visible row (rows = all lines, filtered lines, or lines after "clear").
    top: u64,
    pub follow: bool,
    wheel_rest: f32,
    scroll_x: f32,
    lines_bounds: Rc<Cell<Bounds<Pixels>>>,
    sel: Option<Selection>,
    /// This pane's wrap choice (`None` = the setting).
    wrap_override: Option<bool>,
    /// Text zoom of this pane.
    pub zoom: f32,
    /// Show the lines as they are in the log, ignoring "Shorten lines" rules.
    show_original: bool,
    /// An imported tab that is held: what starting it will do (shown with a
    /// Run button instead of the log).
    held: Option<SharedString>,
    /// Layout of the last frame, for mouse hit-testing.
    last_cw: f32,
    last_gutter_w: f32,
    last_rh: f32,
    last_wrap: bool,
    /// Longest displayed line (characters) in the last frame.
    last_max_cols: usize,
    /// The horizontal scrollbar was shown last frame (it takes a row's space).
    last_hbar: bool,
    /// The vertical scrollbar was shown last frame.
    last_vbar: bool,
    /// `follow` as last reported to the app.
    reported_follow: bool,
    /// Find/filter bar state as last reported (the pane header shows it).
    reported_bars: (bool, bool),
    /// Filter matches removed by stream drops, as last applied to `top`.
    last_removed: u64,
    selecting: bool,
    /// A mouse press changed the selection; its release copies it when
    /// "Copy on select" is on.
    mouse_selected: bool,
    /// The filter stays in effect but its bar is not drawn (compact PiP).
    filter_bar_hidden: bool,
    find: Option<FindBar>,
    filter: Option<FilterBar>,
    /// Redraws this view shortly, while its filter is still scanning.
    scan_tick: Option<Task<()>>,
    /// Takes part in "All panes" find and filter (panes and floating copies).
    shared: bool,
    /// `SharedSearch` version this view has taken over.
    shared_seen: u64,
    /// The shared find / filter as this view last sent or took it over
    /// (`None` = this view's bar is not shared).
    find_synced: Option<(String, MatchOptions)>,
    filter_synced: Option<tail_app::FilterState>,
    /// The filter as it was when it was closed (or as saved switched off):
    /// opening the filter again starts from it.
    remembered_filter: Option<tail_app::FilterState>,
    /// "Clear" hides lines before this source line.
    clear_from: Option<u64>,
    last_epoch: u64,
    last_dropped: u64,
    /// Rows visible at the last render (for paging).
    visible_rows: u64,
    /// Source line of each drawn row (for mouse hit-testing).
    rendered_lines: Vec<Option<u64>>,
    _subs: Vec<Subscription>,
}

impl Focusable for LogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LogView {
    pub fn new(session: SessionId, source: Arc<LogSource>, follow: bool, wrap_override: Option<bool>, zoom: f32, cx: &mut Context<Self>) -> Self {
        let snap = source.snapshot();
        LogView {
            session,
            source,
            focus: cx.focus_handle(),
            top: 0,
            follow,
            wheel_rest: 0.0,
            scroll_x: 0.0,
            lines_bounds: Rc::new(Cell::new(Bounds::default())),
            sel: None,
            wrap_override,
            zoom: zoom.clamp(ZOOM_MIN, ZOOM_MAX),
            show_original: false,
            held: None,
            last_cw: 8.0,
            last_gutter_w: 0.0,
            last_rh: 18.0,
            last_wrap: false,
            last_max_cols: 0,
            last_hbar: false,
            last_vbar: false,
            reported_follow: follow,
            reported_bars: (false, false),
            last_removed: 0,
            selecting: false,
            mouse_selected: false,
            filter_bar_hidden: false,
            find: None,
            filter: None,
            scan_tick: None,
            shared: false,
            shared_seen: 0,
            find_synced: None,
            filter_synced: None,
            remembered_filter: None,
            clear_from: None,
            last_epoch: snap.reset_epoch,
            last_dropped: snap.dropped_lines,
            visible_rows: 40,
            rendered_lines: Vec::new(),
            _subs: Vec::new(),
        }
    }

    /// Starts with "Show original lines" on or off (as saved with the tab).
    pub fn with_original(mut self, on: bool) -> Self {
        self.show_original = on;
        self
    }

    /// Shows a held imported tab: `what` starting it will do, and Run.
    pub fn with_held(mut self, what: Option<String>) -> Self {
        self.held = what.map(Into::into);
        self
    }

    /// Lets this view take part in "All panes" find and filter.
    pub fn with_shared_search(mut self, cx: &mut Context<Self>) -> Self {
        self.shared = true;
        self._subs.push(cx.observe_global::<SharedSearch>(|_, cx| cx.notify()));
        self
    }

    /// "All panes" is on for (find, filter), as far as this view is concerned.
    fn shared_on(&self, cx: &App) -> (bool, bool) {
        if !self.shared {
            return (false, false);
        }
        let g = cx.global::<SharedSearch>();
        (g.find.is_some(), g.filter.is_some())
    }

    /// Changes the shared search (this view already has the change).
    fn update_shared(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut SharedSearch)) {
        self.shared_seen = cx.update_global::<SharedSearch, _>(|g, _| {
            g.version += 1;
            f(g);
            g.version
        });
    }

    fn find_state(&self, cx: &App) -> Option<(String, MatchOptions)> {
        self.find.as_ref().map(|f| (f.input.read(cx).value().to_string(), f.opts))
    }

    /// "All panes" on: sends this find bar's text and options to the others.
    fn share_find(&mut self, cx: &mut Context<Self>) {
        if !self.shared_on(cx).0 {
            return;
        }
        let Some(st) = self.find_state(cx) else { return };
        if self.find_synced.as_ref() == Some(&st) {
            return;
        }
        self.find_synced = Some(st.clone());
        self.update_shared(cx, |g| {
            g.find = Some(st);
            g.step = None;
        });
    }

    /// The "All panes" button of the find bar.
    fn toggle_shared_find(&mut self, cx: &mut Context<Self>) {
        if !self.shared {
            return;
        }
        if self.shared_on(cx).0 {
            // Off: the bars stay open, each on its own again.
            self.find_synced = None;
            self.update_shared(cx, |g| {
                g.find = None;
                g.step = None;
            });
        } else if let Some(st) = self.find_state(cx) {
            self.find_synced = Some(st.clone());
            self.update_shared(cx, |g| {
                g.find = Some(st);
                g.step = None;
            });
        }
        cx.notify();
    }

    /// "All panes" on: sends this filter bar's texts and options to the others.
    fn share_filter(&mut self, cx: &mut Context<Self>) {
        if !self.shared_on(cx).1 {
            return;
        }
        let Some(st) = self.filter.as_ref().map(|f| f.state(false, cx)) else { return };
        if self.filter_synced.as_ref() == Some(&st) {
            return;
        }
        self.filter_synced = Some(st.clone());
        self.update_shared(cx, |g| g.filter = Some(st));
    }

    /// The "All panes" button of the filter bar.
    fn toggle_shared_filter(&mut self, cx: &mut Context<Self>) {
        if !self.shared {
            return;
        }
        if self.shared_on(cx).1 {
            // Off: every pane keeps the filter it has, on its own again.
            self.filter_synced = None;
            self.update_shared(cx, |g| g.filter = None);
        } else if let Some(st) = self.filter.as_ref().map(|f| f.state(false, cx)) {
            self.filter_synced = Some(st.clone());
            self.update_shared(cx, |g| g.filter = Some(st));
        }
        cx.notify();
    }

    /// Takes over the shared find and filter (called when this view is drawn
    /// and has not seen the latest change).
    fn adopt_shared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let g = cx.global::<SharedSearch>().clone();
        if !self.shared || g.version == self.shared_seen {
            return;
        }
        let seen = std::mem::replace(&mut self.shared_seen, g.version);
        match &g.find {
            Some(st) => {
                self.ensure_find(window, cx);
                if self.find_synced.as_ref() != Some(st) {
                    self.find_synced = Some(st.clone());
                    if let Some(f) = &mut self.find {
                        f.opts = st.1;
                        let input = f.input.clone();
                        if input.read(cx).value().to_string() != st.0 {
                            input.update(cx, |s, cx| s.set_value(st.0.clone(), window, cx));
                        }
                    }
                    self.find_changed(cx);
                }
                if let Some((at, forward)) = g.step
                    && at > seen
                {
                    self.find_step_local(forward, cx);
                }
            }
            None => {
                if self.find_synced.take().is_some() && g.find_closed > seen {
                    self.close_find_quiet(cx);
                }
            }
        }
        match &g.filter {
            Some(st) => {
                if self.filter_synced.as_ref() != Some(st) {
                    self.filter_synced = Some(st.clone());
                    self.filter_bar_hidden = false;
                    if self.filter.is_none() {
                        self.remembered_filter = Some(st.clone());
                        self.open_filter_bar(false, window, cx);
                    } else if let Some(fb) = &mut self.filter {
                        fb.opts.case_sensitive = st.case_sensitive;
                        fb.opts.regex = st.regex;
                        for (input, text) in [(fb.include.clone(), &st.include), (fb.exclude.clone(), &st.exclude)] {
                            if input.read(cx).value().to_string() != *text {
                                input.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
                            }
                        }
                        self.apply_filter(cx);
                    }
                }
            }
            None => {
                if self.filter_synced.take().is_some() && g.filter_closed > seen && self.filter.is_some() {
                    self.close_filter_quiet(cx);
                }
            }
        }
        cx.notify();
    }

    pub fn show_original(&self) -> bool {
        self.show_original
    }

    pub fn toggle_original(&mut self, cx: &mut Context<Self>) {
        self.show_original = !self.show_original;
        // Columns of the two texts differ: a text selection or a horizontal
        // scroll position would point at other characters.
        self.sel = None;
        self.scroll_x = 0.0;
        if let Some(f) = &mut self.find {
            f.current = None;
        }
        cx.emit(LogViewEvent::PrefsChanged { wrap: self.wrap_override, zoom: self.zoom, original: self.show_original });
        cx.notify();
    }

    /// The "Shorten lines" rules this pane applies: `None` when there are
    /// none or the pane shows original lines.
    fn shortener(&self, cx: &App) -> Option<Arc<Shortener>> {
        let s = &cx.global::<UiConfig>().shorten;
        (!self.show_original && !s.is_empty()).then(|| s.clone())
    }

    /// Lines `start..start+count` as this pane shows them (shortened).
    fn shown_lines(&self, start: u64, count: usize, cx: &App) -> Vec<tail_core::Line> {
        let lines = self.source.read_lines(start, count);
        match self.shortener(cx) {
            Some(s) => lines.into_iter().map(|t| shown_line(&s, t)).collect(),
            None => lines,
        }
    }

    /// True when the newest line is on screen.
    pub fn at_end(&self) -> bool {
        self.follow
    }

    pub fn is_filtered(&self) -> bool {
        self.filter.as_ref().is_some_and(|f| f.filter.is_some())
    }

    pub fn filter_progress(&self, snap: &Snapshot) -> Option<(usize, u64, u64)> {
        let f = self.filter.as_ref()?.filter.as_ref()?;
        Some((f.len(), f.evaluated(), snap.complete_lines))
    }

    pub fn visible_rows(&self) -> u64 {
        self.visible_rows
    }

    pub fn selection_len(&self) -> u64 {
        self.sel.filter(|s| !s.is_empty()).map(|s| s.line_count()).unwrap_or(0)
    }

    pub fn set_follow(&mut self, on: bool, cx: &mut Context<Self>) {
        self.follow = on;
        cx.notify();
    }

    // ------------------------------------------------------------- rows

    fn row_count(&self, snap: &Snapshot) -> u64 {
        if let Some(f) = self.filter.as_ref().and_then(|f| f.filter.as_ref()) {
            return f.len() as u64;
        }
        snap.line_count.saturating_sub(self.clear_from.unwrap_or(0))
    }

    /// Source lines for rows `top..top+n`.
    fn lines_for_rows(&self, top: u64, n: usize) -> Vec<u64> {
        if let Some(f) = self.filter.as_ref().and_then(|f| f.filter.as_ref()) {
            return f.rows(top as usize, n);
        }
        let base = self.clear_from.unwrap_or(0);
        (0..n as u64).map(|i| base + top + i).collect()
    }

    fn row_of_line(&self, line: u64) -> u64 {
        if let Some(f) = self.filter.as_ref().and_then(|f| f.filter.as_ref()) {
            return f.row_for_line(line) as u64;
        }
        line.saturating_sub(self.clear_from.unwrap_or(0))
    }

    fn max_top(&self, snap: &Snapshot) -> u64 {
        self.row_count(snap).saturating_sub(self.visible_rows.max(1))
    }

    fn scroll_rows(&mut self, delta: i64, cx: &mut Context<Self>) {
        let snap = self.source.snapshot();
        let max = self.max_top(&snap);
        let cur = if self.follow { max } else { self.top.min(max) };
        let new = (cur as i64 + delta).clamp(0, max as i64) as u64;
        self.top = new;
        self.follow = new >= max;
        cx.notify();
    }

    /// Scrolls so `line` is in view (centered) and stops following.
    pub fn reveal_line(&mut self, line: u64, cx: &mut Context<Self>) {
        let row = self.row_of_line(line);
        self.top = row.saturating_sub(self.visible_rows / 2);
        self.follow = false;
        cx.notify();
    }

    // ------------------------------------------------------------- actions

    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_find(window, cx);
        if let Some(f) = &self.find {
            f.input.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    /// Find with "All panes" on.
    fn on_find_all(&mut self, _: &FindAllPanes, window: &mut Window, cx: &mut Context<Self>) {
        self.on_find(&Find, window, cx);
        if !self.shared_on(cx).0 {
            self.toggle_shared_find(cx);
        }
    }

    /// Filter with "All panes" on.
    fn on_filter_all(&mut self, _: &FilterAllPanes, window: &mut Window, cx: &mut Context<Self>) {
        self.on_toggle_filter(&ToggleFilter, window, cx);
        if !self.shared_on(cx).1 {
            self.toggle_shared_filter(cx);
        }
    }

    /// Opens the find bar if it is not open (the focus stays where it is).
    fn ensure_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find (Enter = next, Shift+Enter = previous)"));
            let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.find_changed(cx),
                InputEvent::PressEnter { shift, .. } => this.find_step(!*shift, window, cx),
                _ => {}
            });
            self.find = Some(FindBar { input, opts: MatchOptions::default(), matcher: None, compiled: None, current: None, message: None, cancel: Arc::new(AtomicBool::new(false)), task: None, _sub: sub });
        }
    }

    fn find_changed(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &mut self.find else { return };
        let q = f.input.read(cx).value().to_string();
        // Nothing new (e.g. the text was set from the shared search).
        if f.compiled.as_ref() == Some(&(q.clone(), f.opts)) {
            return;
        }
        f.compiled = Some((q.clone(), f.opts));
        f.current = None;
        if q.is_empty() {
            f.matcher = None;
            f.message = None;
        } else {
            match Matcher::new(&q, f.opts) {
                Ok(m) => {
                    f.matcher = Some(m);
                    f.message = None;
                }
                Err(e) => {
                    f.matcher = None;
                    f.message = Some(short_regex_error(&e.to_string()).into());
                }
            }
        }
        self.share_find(cx);
        cx.notify();
    }

    /// Next / previous hit; with "All panes" on, in every pane.
    fn find_step(&mut self, forward: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if self.shared_on(cx).0 && self.find.as_ref().is_some_and(|f| f.matcher.is_some()) {
            self.update_shared(cx, |g| g.step = Some((g.version, forward)));
        }
        self.find_step_local(forward, cx);
    }

    fn find_step_local(&mut self, forward: bool, cx: &mut Context<Self>) {
        let first_visible = {
            let snap = self.source.snapshot();
            let rows = self.lines_for_rows(if self.follow { self.max_top(&snap) } else { self.top }, 1);
            // Forward search starts *after* `from`, so start before the first
            // visible line; at line 0 that means "from the beginning" (None).
            rows.first().copied().and_then(|l| if forward { l.checked_sub(1) } else { Some(l) })
        };
        let Some(f) = &mut self.find else { return };
        let Some(m) = f.matcher.clone() else { return };
        f.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        f.cancel = cancel.clone();
        f.message = Some("searching…".into());
        let from = f.current.or(first_visible);
        let src = self.source.clone();
        // Find matches what the pane shows (shortened lines).
        let shorten = cx.global::<UiConfig>().shorten.clone();
        let shorten = (!self.show_original && !shorten.is_empty()).then_some(shorten);
        let task = cx.background_executor().spawn(async move { tail_core::search::find(&src, &m, shorten.as_deref(), from, forward, &cancel) });
        f.task = Some(cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = &mut this.find {
                    match r {
                        Some(line) => {
                            f.current = Some(line);
                            f.message = None;
                            this.reveal_line(line, cx);
                        }
                        None => f.message = Some("no matches".into()),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_find_opt(&mut self, which: u8, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.find {
            match which {
                0 => f.opts.case_sensitive = !f.opts.case_sensitive,
                1 => f.opts.whole_word = !f.opts.whole_word,
                _ => f.opts.regex = !f.opts.regex,
            }
        }
        self.find_changed(cx);
    }

    /// Ctrl+Shift+F: opens the filter, or moves to it if already open
    /// (Esc closes it).
    fn on_toggle_filter(&mut self, _: &ToggleFilter, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_bar_hidden = false;
        match &self.filter {
            Some(f) => f.include.update(cx, |s, cx| s.focus(window, cx)),
            None => self.open_filter(window, cx),
        }
    }

    /// The header's eye button: opens or closes the filter.
    pub fn toggle_filter_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter.is_some() && self.filter_bar_hidden {
            // A hidden (compact) filter: show its bar again.
            self.filter_bar_hidden = false;
            cx.notify();
        } else if self.filter.is_some() {
            self.close_filter(window, cx);
        } else {
            self.open_filter(window, cx);
        }
    }

    /// The header's magnifier button: opens or closes the find bar.
    pub fn toggle_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.close_find(window, cx);
        } else {
            self.on_find(&Find, window, cx);
        }
    }

    /// Closes the find bar (stopping a running search) and refocuses the
    /// view; with "All panes" on, closes the find bar of every pane.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_synced.take().is_some() && self.shared_on(cx).0 {
            self.update_shared(cx, |g| {
                g.find = None;
                g.step = None;
                g.find_closed = g.version;
            });
        }
        self.close_find_quiet(cx);
        self.focus.focus(window, cx);
    }

    /// Closes the find bar; the focus stays where it is.
    fn close_find_quiet(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.find.take() {
            f.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    pub fn find_open(&self) -> bool {
        self.find.is_some()
    }

    pub fn filter_open(&self) -> bool {
        self.filter.is_some()
    }

    /// Applies a saved filter: opens it, or only remembers it if it was
    /// switched off.
    pub fn restore_filter(&mut self, state: &tail_app::FilterState, window: &mut Window, cx: &mut Context<Self>) {
        self.remembered_filter = Some(state.clone());
        if !state.disabled {
            self.open_filter(window, cx);
        }
    }

    /// Opens the filter bar with the remembered texts and options, if any.
    fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_filter_bar(true, window, cx);
    }

    fn open_filter_bar(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let initial = self.remembered_filter.take();
        let include = cx.new(|cx| InputState::new(window, cx).placeholder("Show lines containing… (| separates alternatives in regex mode)"));
        let exclude = cx.new(|cx| InputState::new(window, cx).placeholder("Hide lines containing…"));
        let mut opts = MatchOptions::default();
        if let Some(f) = &initial {
            include.update(cx, |s, cx| s.set_value(f.include.clone(), window, cx));
            exclude.update(cx, |s, cx| s.set_value(f.exclude.clone(), window, cx));
            opts.case_sensitive = f.case_sensitive;
            opts.regex = f.regex;
        }
        let mut subs = Vec::new();
        for inp in [&include, &exclude] {
            subs.push(cx.subscribe_in(inp, window, |this, _, ev: &InputEvent, _w, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.schedule_filter(cx);
                }
            }));
        }
        if focus {
            include.update(cx, |s, cx| s.focus(window, cx));
        }
        self.filter = Some(FilterBar { include, exclude, opts, filter: None, applied: None, error: None, debounce: None, _subs: subs });
        self.last_removed = 0;
        if initial.is_some() {
            self.apply_filter(cx);
        }
        cx.notify();
    }

    /// Removes the filter; with "All panes" on, from every pane.
    fn close_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_synced.take().is_some() && self.shared_on(cx).1 {
            self.update_shared(cx, |g| {
                g.filter = None;
                g.filter_closed = g.version;
            });
        }
        self.close_filter_quiet(cx);
        // The filter input had the focus and is gone: give it back to the view.
        self.focus.focus(window, cx);
    }

    /// Removes the filter; the focus stays where it is.
    fn close_filter_quiet(&mut self, cx: &mut Context<Self>) {
        // Keep the selected/current line in view when the filter goes away.
        let anchor = self.sel.map(|s| s.line_range().1).or_else(|| self.lines_for_rows(self.top, 1).first().copied());
        self.remembered_filter = self.filter.take().map(|fb| fb.state(true, cx));
        self.filter_bar_hidden = false;
        if let Some(l) = anchor
            && !self.follow
        {
            self.reveal_line(l, cx);
        }
        cx.emit(LogViewEvent::FilterChanged(self.remembered_filter.clone()));
        cx.notify();
    }

    fn schedule_filter(&mut self, cx: &mut Context<Self>) {
        let Some(fb) = &mut self.filter else { return };
        fb.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let _ = this.update(cx, |this, cx| this.apply_filter(cx));
        }));
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let Some(fb) = &mut self.filter else { return };
        let state = fb.state(false, cx);
        // Nothing new (e.g. the texts were set from the shared filter): the
        // lines are not scanned again.
        if fb.applied.as_ref() == Some(&state) {
            return;
        }
        fb.applied = Some(state.clone());
        let mut spec = FilterSpec::default();
        fb.error = None;
        let add = |text: &str, out: &mut Vec<Matcher>, err: &mut Option<SharedString>| {
            if text.trim().is_empty() {
                return;
            }
            match Matcher::new(text, fb.opts) {
                Ok(m) => out.push(m),
                Err(e) => *err = Some(short_regex_error(&e.to_string()).into()),
            }
        };
        add(&state.include, &mut spec.include, &mut fb.error);
        add(&state.exclude, &mut spec.exclude, &mut fb.error);
        fb.filter = if spec.is_empty() || fb.error.is_some() { None } else { Some(LineFilter::start(self.source.clone(), spec)) };
        self.top = 0;
        // A bar with no text filters nothing: saved as switched off (keeping
        // Aa and regex), so it does not reopen empty at the next start.
        let saved = tail_app::FilterState { disabled: state.is_empty(), ..state };
        cx.emit(LogViewEvent::FilterChanged((saved != tail_app::FilterState { disabled: true, ..Default::default() }).then_some(saved)));
        self.share_filter(cx);
        cx.notify();
    }

    fn toggle_filter_opt(&mut self, which: u8, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.filter {
            match which {
                0 => f.opts.case_sensitive = !f.opts.case_sensitive,
                _ => f.opts.regex = !f.opts.regex,
            }
        }
        self.apply_filter(cx);
    }

    fn on_close_bars(&mut self, _: &CloseBars, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.close_find(window, cx);
        } else if self.sel.is_some() {
            self.sel = None;
        } else if self.filter.is_some() && !self.filter_bar_hidden {
            self.close_filter(window, cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn on_copy(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        if !self.copy_selection(false, cx) {
            cx.propagate();
        }
    }

    /// Puts the selection on the clipboard, as shown (shortened; text
    /// selections with tabs as spaces), at most `COPY_CAP` lines. The lines
    /// are read on a background thread (a few lines can be megabytes, and a
    /// filtered selection many separate reads) so the window stays responsive.
    /// The text is not put on the clipboard if anything else was copied
    /// meanwhile. `auto` (copy on select): a selection with no text leaves the
    /// clipboard alone. `false` when nothing is selected.
    fn copy_selection(&mut self, auto: bool, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.save_job(true, COPY_CAP, cx) else {
            return false;
        };
        // A newer copy from any pane cancels an older one still being read,
        // once it is known to have something for the clipboard: right away for
        // Ctrl+C, at its first text for copy on select (a blank selection
        // must not cancel a copy it will not replace).
        let number = COPY_NEXT.fetch_add(1, Ordering::Relaxed) + 1;
        let claim = move || {
            COPY_LATEST.fetch_max(number, Ordering::Relaxed);
        };
        let superseded = move || COPY_LATEST.load(Ordering::Relaxed) > number;
        if !auto {
            claim();
        }
        let clipboard_at_start = clipboard::sequence();
        let rect = matches!(job.cut, Some((Selection::Text { rect: true, .. }, _)));
        let keep = move |text: &str| {
            // Empty, or a rectangle entirely past the line ends (only line
            // breaks). Line breaks of whole lines or across a text range are
            // real content.
            !auto || !(text.is_empty() || (rect && text.bytes().all(|b| b == b'\r' || b == b'\n')))
        };
        // Not tied to this view: the copy completes even if the pane closes.
        cx.spawn(async move |_, cx| {
            let text = cx
                .background_executor()
                .spawn(async move {
                    let text = job.text(&superseded, &claim).ok().filter(|text| keep(text))?;
                    claim();
                    ClipboardText::new(&text)
                })
                .await;
            let _ = cx.update(|_| {
                // Anything else put on the clipboard meanwhile (Copy path,
                // another app) wins; an older copy of ours does not. Checked
                // and written while holding the clipboard, so no other app
                // can copy in between.
                let unchanged = |now: u32| now == clipboard_at_start || now == COPY_WRITTEN.load(Ordering::Relaxed);
                if let Some(text) = text
                    && !superseded()
                    && let Some(written) = text.write_if(unchanged)
                {
                    COPY_WRITTEN.store(written, Ordering::Relaxed);
                }
            });
        })
        .detach();
        true
    }

    /// The left button was released, in or outside the view: ends a mouse
    /// selection and, with "Copy on select" on, copies it.
    fn end_mouse_selection(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        if std::mem::take(&mut self.mouse_selected) && cx.global::<UiConfig>().settings.copy_on_select {
            self.copy_selection(true, cx);
        }
    }

    /// The lines "Save selection to file…" (`selection`) or "Save shown lines
    /// to file…" would write now, at most `max` of the selection. `None`
    /// without a selection.
    fn save_job(&self, selection: bool, max: u64, cx: &App) -> Option<SaveJob> {
        let snap = self.source.snapshot();
        let filter = self.filter.as_ref().and_then(|f| f.filter.as_ref());
        let (rows, cut) = if selection {
            let sel = self.sel.filter(|s| !s.is_empty())?;
            let (lo, hi) = sel.line_range();
            let rows = match filter {
                Some(f) => {
                    let (a, b) = (f.row_for_line(lo), f.row_for_line(hi + 1));
                    Rows::List(f.rows(a, b.saturating_sub(a).min(usize::try_from(max).unwrap_or(usize::MAX))))
                }
                None => Rows::Range(lo, (hi + 1).min(snap.line_count).min(lo.saturating_add(max))),
            };
            let cut = matches!(sel, Selection::Text { .. }).then(|| (sel, cx.global::<UiConfig>().settings.tab_width as usize));
            (rows, cut)
        } else {
            let rows = match filter {
                Some(f) => Rows::List(f.rows(0, f.len())),
                None => Rows::Range(self.clear_from.unwrap_or(0), snap.line_count),
            };
            (rows, None)
        };
        Some(SaveJob { source: self.source.clone(), rows, epoch: snap.reset_epoch, dropped: snap.dropped_lines, cut, shorten: self.shortener(cx) })
    }

    /// Asks for a file and writes the selection or all shown lines to it.
    fn save_lines(&mut self, selection: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.save_job(selection, u64::MAX, cx).filter(|j| !j.is_empty()) else {
            window.push_notification(Notification::info(if selection { "Nothing is selected" } else { "There are no lines to save" }), cx);
            return;
        };
        let suggested = save_lines::suggested_name(&self.source.display_name());
        let rx = cx.prompt_for_new_path(&save_lines::start_dir(), Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = rx.await else { return };
            if path.extension().is_none() {
                path.set_extension("log");
            }
            save_lines::remember_dir(&path);
            let res = cx.background_executor().spawn({
                let path = path.clone();
                async move { job.write(&path) }
            });
            let res = res.await;
            let _ = this.update_in(cx, |_, window, cx| {
                let note = match res {
                    Ok(n) => Notification::success(format!("Saved {n} {} to {}", if n == 1 { "line" } else { "lines" }, path.display())),
                    Err(e) => Notification::error(format!("Cannot save to {}: {e}", path.display())),
                };
                window.push_notification(note, cx);
            });
        })
        .detach();
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let snap = self.source.snapshot();
        let rows = self.row_count(&snap);
        if rows == 0 {
            return;
        }
        let first = self.lines_for_rows(0, 1)[0];
        let last = self.lines_for_rows(rows - 1, 1)[0];
        self.sel = Some(Selection::Lines { anchor: first, head: last });
        // Select all is never copied on select, even with the button held.
        self.mouse_selected = false;
        self.selecting = false;
        cx.notify();
    }

    pub fn clear_view(&mut self, cx: &mut Context<Self>) {
        let snap = self.source.snapshot();
        self.clear_from = Some(snap.line_count);
        self.top = 0;
        self.sel = None;
        self.follow = true;
        cx.notify();
    }

    pub fn unclear_view(&mut self, cx: &mut Context<Self>) {
        self.clear_from = None;
        cx.notify();
    }

    pub fn is_cleared(&self) -> bool {
        self.clear_from.is_some()
    }

    // ------------------------------------------------------------- render

    fn sync_with_source(&mut self, snap: &Snapshot) {
        if let Some(f) = self.filter.as_ref().and_then(|f| f.filter.as_ref()) {
            let removed = f.removed_by_drop();
            if removed > self.last_removed {
                self.top = self.top.saturating_sub(removed - self.last_removed);
                self.last_removed = removed;
            }
        }
        if snap.reset_epoch != self.last_epoch {
            self.last_epoch = snap.reset_epoch;
            self.last_dropped = snap.dropped_lines;
            self.top = 0;
            self.sel = None;
            self.clear_from = None;
            if let Some(f) = &mut self.find {
                f.current = None;
            }
        } else if snap.dropped_lines > self.last_dropped {
            let d = snap.dropped_lines - self.last_dropped;
            self.last_dropped = snap.dropped_lines;
            // Rows are source lines (shift by d), lines after "clear" (rows do
            // not change: clear_from shifts too), or filter matches (shifted
            // below, by the number of matches the filter removed).
            if !self.is_filtered() && self.clear_from.is_none() {
                self.top = self.top.saturating_sub(d);
            }
            self.sel = self.sel.and_then(|s| s.shifted(d));
            self.clear_from = self.clear_from.map(|c| c.saturating_sub(d));
            if let Some(f) = &mut self.find {
                f.current = f.current.and_then(|c| c.checked_sub(d));
            }
        }
    }
}

impl LogView {
    /// Source line and column under a window point (no-wrap layout), and
    /// whether the point is over the line-number gutter.
    fn pos_at(&self, p: Point<Pixels>) -> Option<(Pos, bool)> {
        let b = self.lines_bounds.get();
        let row = (f32::from(p.y - b.origin.y) / self.last_rh).floor().clamp(0.0, self.rendered_lines.len().saturating_sub(1) as f32);
        let line = self.rendered_lines.get(row as usize).copied().flatten()?;
        let x = f32::from(p.x - b.origin.x);
        let in_gutter = x < self.last_gutter_w;
        let col = ((x - self.last_gutter_w + self.scroll_x) / self.last_cw).round().max(0.0) as usize;
        Some((Pos { line, col }, in_gutter))
    }

    fn line_text(&self, line: u64, cx: &App) -> String {
        let tab = cx.global::<UiConfig>().settings.tab_width as usize;
        self.shown_lines(line, 1, cx).pop().map(|t| highlight::expand(&t, tab).into_owned()).unwrap_or_default()
    }

    pub fn wrap(&self, cx: &App) -> bool {
        self.wrap_override.unwrap_or(cx.global::<UiConfig>().settings.wrap_lines)
    }

    /// This view's own wrap choice (`None` = the setting).
    pub fn wrap_override(&self) -> Option<bool> {
        self.wrap_override
    }

    /// The filter's include text, if a filter bar is open.
    pub fn filter_text(&self, cx: &App) -> Option<String> {
        let f = self.filter.as_ref()?;
        let inc = f.include.read(cx).value().to_string();
        let exc = f.exclude.read(cx).value().to_string();
        if !inc.trim().is_empty() {
            Some(inc)
        } else if !exc.trim().is_empty() {
            Some(format!("not {exc}"))
        } else {
            None
        }
    }

    /// Rows this view can show: matching lines when filtered, else all lines
    /// ever read (including dropped ones), so it only grows with new output.
    pub fn shown_count(&self, snap: &Snapshot) -> u64 {
        match self.filter.as_ref().and_then(|f| f.filter.as_ref()) {
            Some(f) => f.len() as u64 + f.removed_by_drop(),
            None => snap.dropped_lines + snap.line_count,
        }
    }

    /// Hides the filter bar while keeping the filter in effect (compact PiP).
    pub fn set_filter_bar_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.filter_bar_hidden != hidden {
            self.filter_bar_hidden = hidden;
            cx.notify();
        }
    }

    pub fn filter_bar_hidden(&self) -> bool {
        self.filter_bar_hidden
    }

    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let now = self.wrap(cx);
        self.wrap_override = Some(!now);
        self.scroll_x = 0.0;
        cx.emit(LogViewEvent::PrefsChanged { wrap: self.wrap_override, zoom: self.zoom, original: self.show_original });
        cx.notify();
    }

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        let z = ((z * 10.0).round() / 10.0).clamp(ZOOM_MIN, ZOOM_MAX);
        if (z - self.zoom).abs() > f32::EPSILON {
            self.zoom = z;
            cx.emit(LogViewEvent::PrefsChanged { wrap: self.wrap_override, zoom: self.zoom, original: self.show_original });
            cx.notify();
        }
    }

    /// Is `p` on a scrollbar (the strip along the right or bottom edge)?
    /// Pressing there drags the bar; it must not select text.
    fn on_scrollbar(&self, p: Point<Pixels>) -> bool {
        let b = self.lines_bounds.get();
        let right = b.origin.x + b.size.width;
        let bottom = b.origin.y + b.size.height;
        (self.last_vbar && p.x >= right - px(10.) && p.x <= right) || (self.last_hbar && p.y >= bottom - px(10.) && p.y <= bottom)
    }

    fn mouse_down_text(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.emit(LogViewEvent::Activated);
        if self.on_scrollbar(ev.position) {
            return;
        }
        let Some((pos, gutter)) = self.pos_at(ev.position) else { return };
        let rect = ev.modifiers.alt;
        self.sel = Some(match (self.sel, ev.modifiers.shift) {
            // Shift+click extends whatever is selected.
            (Some(Selection::Lines { anchor, .. }), true) => Selection::Lines { anchor, head: pos.line },
            (Some(Selection::Text { anchor, rect, .. }), true) => Selection::Text { anchor, head: pos, rect },
            _ if gutter || ev.click_count >= 3 => Selection::Lines { anchor: pos.line, head: pos.line },
            _ if ev.click_count == 2 => {
                let (a, b) = word_at(&self.line_text(pos.line, cx), pos.col);
                Selection::Text { anchor: Pos { line: pos.line, col: a }, head: Pos { line: pos.line, col: b }, rect: false }
            }
            _ => Selection::Text { anchor: pos, head: pos, rect },
        });
        self.selecting = ev.click_count < 2 || gutter;
        self.mouse_selected = true;
        cx.notify();
    }

    fn mouse_move_text(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting || ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        // Dragging past the top or bottom edge scrolls.
        let b = self.lines_bounds.get();
        if ev.position.y < b.origin.y {
            self.scroll_rows(-1, cx);
        } else if ev.position.y > b.origin.y + b.size.height {
            self.scroll_rows(1, cx);
        }
        let Some((pos, _)) = self.pos_at(ev.position) else { return };
        let new = match self.sel {
            Some(Selection::Lines { anchor, .. }) => Some(Selection::Lines { anchor, head: pos.line }),
            Some(Selection::Text { anchor, rect, .. }) => Some(Selection::Text { anchor, head: pos, rect }),
            None => None,
        };
        if new != self.sel {
            self.sel = new;
            cx.notify();
        }
    }

    fn mouse_up_text(&mut self, cx: &mut Context<Self>) {
        self.end_mouse_selection(cx);
        if self.sel.is_some_and(|s| s.is_empty()) {
            self.sel = None; // a plain click clears the selection
        }
    }
}

/// `line` as shown with the "Shorten lines" rules `s` (the same `Arc` when
/// no rule matches).
fn shown_line(s: &Shortener, line: tail_core::Line) -> tail_core::Line {
    let shorter = match s.apply(&line) {
        std::borrow::Cow::Owned(t) => Some(t),
        std::borrow::Cow::Borrowed(_) => None,
    };
    shorter.map(Into::into).unwrap_or(line)
}

fn short_regex_error(e: &str) -> String {
    e.lines().last().unwrap_or(e).trim().chars().take(120).collect()
}

impl Render for LogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::RENDERS_VIEW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        struct Took(std::time::Instant);
        impl Drop for Took { fn drop(&mut self) { crate::VIEW_US.fetch_add(self.0.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed); } }
        let _took = Took(std::time::Instant::now());
        let snap = self.source.snapshot();
        self.sync_with_source(&snap);
        // A filter scanning a log that does not grow: nothing else redraws
        // the view (a pane the mouse and keyboard are not in), so its
        // progress and matches would not show.
        if self.scan_tick.is_none() && self.filter_progress(&snap).is_some_and(|(_, done, total)| done < total) {
            self.scan_tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let _ = this.update(cx, |this, cx| {
                    this.scan_tick = None;
                    cx.notify();
                });
            }));
        }
        // "All panes" find or filter changed since this view was last drawn.
        if self.shared && cx.global::<SharedSearch>().version != self.shared_seen {
            cx.defer_in(window, |this, window, cx| this.adopt_shared(window, cx));
        }
        let bars = (self.find.is_some(), self.filter.is_some());
        if bars != self.reported_bars {
            self.reported_bars = bars;
            cx.emit(LogViewEvent::BarsChanged);
        }
        if self.follow != self.reported_follow {
            self.reported_follow = self.follow;
            if self.follow {
                cx.emit(LogViewEvent::ReachedEnd);
            }
        }
        let cfg = cx.global::<UiConfig>();
        let s = &cfg.settings;
        let font_size = (s.font_size * self.zoom).max(4.0);
        // A whole number of *device* pixels per row: text lines snap to device
        // pixels, so a fractional row height (e.g. 21 px at 150% = 31.5)
        // makes selection and highlight bands drift away from the text.
        let scale = window.scale_factor().max(0.5);
        let rh = ((font_size * s.line_height * scale).round() / scale).max(6.0);
        let mono = cfg.mono_family.clone();
        let wrap = self.wrap_override.unwrap_or(s.wrap_lines);
        // Real advance of the monospace font, for columns and selection.
        let cw = {
            let ts = window.text_system();
            let id = ts.resolve_font(&font(mono.clone()));
            ts.advance(id, px(font_size), 'm').map(|sz| f32::from(sz.width)).unwrap_or(font_size * 0.6).max(1.0)
        };
        let show_numbers = s.show_line_numbers;
        let tab_width = s.tab_width as usize;
        let rules = cfg.rules.clone();
        let theme = cx.theme();
        let (fg, muted, sel_bg, border, bg) = (theme.foreground, theme.muted_foreground, theme.selection, theme.border, theme.background);
        let find_bg = theme.yellow.opacity(0.35);
        let find_cur_bg = theme.yellow.opacity(0.7);
        let cur_line_bg = theme.yellow.opacity(0.12);

        // Viewport rows (from the last measured size, or the window as a first guess).
        let lb = self.lines_bounds.get();
        let h = if lb.size.height > px(0.) { f32::from(lb.size.height) } else { f32::from(window.viewport_size().height) * 0.8 };
        let w = f32::from(lb.size.width);
        let h = if !wrap && self.last_hbar { (h - 10.0).max(rh) } else { h };
        self.visible_rows = ((h / rh).floor() as u64).max(1);
        let rows_total = self.row_count(&snap);
        let max_top = rows_total.saturating_sub(self.visible_rows);
        if self.follow {
            self.top = max_top;
        }
        self.top = self.top.min(max_top);

        // While a big file is still being indexed, show its tail directly.
        let preview = snap.indexing.is_some() && self.follow && !self.is_filtered() && self.clear_from.is_none();
        let n_render = (self.visible_rows + 1) as usize;
        let (line_nos, texts): (Vec<Option<u64>>, Vec<tail_core::Line>) = if preview {
            let t = self.source.tail_preview(n_render);
            (vec![None; t.len()], t)
        } else {
            let nos = self.lines_for_rows(self.top, n_render);
            let texts: Vec<tail_core::Line> = if self.is_filtered() {
                nos.iter().filter_map(|l| self.source.read_lines(*l, 1).pop()).collect()
            } else {
                match nos.first() {
                    Some(&first) => self.source.read_lines(first, nos.len()),
                    None => vec![],
                }
            };
            (nos.into_iter().take(texts.len()).map(Some).collect(), texts)
        };
        // "Shorten lines" rules: from here on a line is its shown text.
        let shortener = (!self.show_original && !cfg.shorten.is_empty()).then(|| cfg.shorten.clone());
        let texts: Vec<tail_core::Line> = match &shortener {
            Some(s) => texts.into_iter().map(|t| shown_line(s, t)).collect(),
            None => texts,
        };

        let max_no = snap.dropped_lines + snap.line_count;
        let digits = max_no.max(1).to_string().len().max(3);
        let gutter_w = if show_numbers { digits as f32 * cw + 14.0 } else { 6.0 };
        let find_m = self.find.as_ref().and_then(|f| f.matcher.clone());
        let find_cur = self.find.as_ref().and_then(|f| f.current);
        let sel = self.sel;
        let sel_lines = sel.map(|s| s.line_range());
        // Horizontal scroll range from the longest line seen last frame.
        let text_w = (w - gutter_w - 10.0).max(1.0);
        let content_w = self.last_max_cols as f32 * cw + 2.0 * cw;
        let max_scroll_x = if wrap { 0.0 } else { (content_w - text_w).max(0.0) };
        self.scroll_x = self.scroll_x.clamp(0.0, max_scroll_x);
        let scroll_x = self.scroll_x;
        self.last_cw = cw;
        self.last_gutter_w = gutter_w;
        self.last_rh = rh;
        self.last_wrap = wrap;
        let weak = cx.entity().downgrade();
        let visible_cols = if w > 0.0 { (((w + scroll_x) / cw).ceil() as usize + 4).max(16) } else { DISPLAY_CAP };

        self.rendered_lines = line_nos.clone();
        let body: AnyElement = if wrap {
            // Wrapped lines have different heights: one element per row.
            let mut rows: Vec<AnyElement> = Vec::with_capacity(texts.len());
            for (i, (no, text)) in line_nos.iter().zip(texts.iter()).enumerate() {
                let shown = highlight::expand(highlight::clip(text, DISPLAY_CAP), tab_width).into_owned();
                let cut = text.len() > DISPLAY_CAP;
                let is_cur = no.is_some() && *no == find_cur;
                let (line_slot, segs) = highlight::segments(&shown, &rules, find_m.as_ref(), is_cur);
                let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::with_capacity(segs.len());
                for (a, b, st) in segs {
                    hl.push((a..b, seg_style(st, find_bg, find_cur_bg, cx)));
                }
                let text_color = line_slot.map(|sl| slot_color(sl, cx)).unwrap_or(fg);
                let mut label: SharedString = shown.into();
                if cut {
                    label = format!("{label} …").into();
                }
                let selected = matches!((no, sel_lines), (Some(n), Some((a, b))) if *n >= a && *n <= b);
                let line = *no;
                let row = h_flex()
                    .id(("row", i))
                    .w_full()
                    // Never squeeze a wrapped row (the column may be bottom-aligned).
                    .flex_none()
                    .when(!wrap, |d| d.h(px(rh)))
                    .when(wrap, |d| d.min_h(px(rh)).items_start())
                    .when(selected, |d| d.bg(sel_bg))
                    .when(is_cur && !selected, |d| d.bg(cur_line_bg))
                    .child(
                        div()
                            .flex_none()
                            .w(px(gutter_w))
                            .pr(px(8.))
                            .text_right()
                            .text_color(muted)
                            .when_some(line.filter(|_| show_numbers), |d, n| d.child(SharedString::from((snap.dropped_lines + n + 1).to_string()))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(text_color)
                            .when(!wrap, |d| d.whitespace_nowrap())
                            .child(div().ml(px(-scroll_x)).child(StyledText::new(label).with_highlights(hl))),
                    )
                    .when_some(line, |d, n| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                this.focus.focus(window, cx);
                                cx.emit(LogViewEvent::Activated);
                                if this.on_scrollbar(ev.position) {
                                    return;
                                }
                                // Wrapped lines: selection is by whole lines.
                                let anchor = match this.sel {
                                    Some(s) if ev.modifiers.shift => s.line_range().0,
                                    _ => n,
                                };
                                this.sel = Some(Selection::Lines { anchor, head: n });
                                this.selecting = true;
                                this.mouse_selected = true;
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if this.selecting && ev.pressed_button == Some(MouseButton::Left)
                                && let Some(s) = this.sel
                            {
                                let anchor = match s {
                                    Selection::Lines { anchor, .. } => anchor,
                                    Selection::Text { anchor, .. } => anchor.line,
                                };
                                this.sel = Some(Selection::Lines { anchor, head: n });
                                cx.notify();
                            }
                        }))
                    });
                rows.push(row.into_any_element());
            }

            // Wrapped rows are taller than one line; when following, align to
            // the bottom so the newest lines stay visible (older ones clip at the top).
            v_flex().w_full().when(self.follow, |d| d.h_full().justify_end()).children(rows).into_any_element()
        } else {
            // One multi-line text for all rows plus one for the gutter: far fewer
            // elements to lay out per frame than a row per line.
            let mut content = String::with_capacity(texts.len() * 128);
            let mut gutter = String::with_capacity(texts.len() * 8);
            let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
            let mut overlays: Vec<AnyElement> = Vec::new();
            let mut max_cols = 0usize;
            for (i, (no, text)) in line_nos.iter().zip(texts.iter()).enumerate() {
                if i > 0 {
                    content.push('\n');
                    gutter.push('\n');
                }
                let base = content.len();
                let shown = highlight::expand(highlight::clip(text, DISPLAY_CAP), tab_width);
                let full_cols = shown.chars().count();
                max_cols = max_cols.max(full_cols);
                // Lay out only the columns that can be on screen.
                let shown: std::borrow::Cow<'_, str> = match shown {
                    std::borrow::Cow::Borrowed(t) => std::borrow::Cow::Borrowed(highlight::clip_chars(t, visible_cols)),
                    std::borrow::Cow::Owned(t) => std::borrow::Cow::Owned(highlight::clip_chars(&t, visible_cols).to_string()),
                };
                let is_cur = no.is_some() && *no == find_cur;
                let (line_slot, segs) = highlight::segments(&shown, &rules, find_m.as_ref(), is_cur);
                content.push_str(&shown);
                if text.len() > DISPLAY_CAP {
                    content.push_str(" …");
                }
                let end = content.len();
                match line_slot {
                    Some(sl) => {
                        let color = slot_color(sl, cx);
                        let mut pos = base;
                        for (a, b, st) in segs {
                            if base + a > pos {
                                hl.push((pos..base + a, HighlightStyle { color: Some(color), ..Default::default() }));
                            }
                            let mut style = seg_style(st, find_bg, find_cur_bg, cx);
                            style.color = style.color.or(Some(color));
                            hl.push((base + a..base + b, style));
                            pos = base + b;
                        }
                        if end > pos {
                            hl.push((pos..end, HighlightStyle { color: Some(color), ..Default::default() }));
                        }
                    }
                    None => {
                        for (a, b, st) in segs {
                            hl.push((base + a..base + b, seg_style(st, find_bg, find_cur_bg, cx)));
                        }
                    }
                }
                if show_numbers && let Some(n) = no {
                    gutter.push_str(&(snap.dropped_lines + n + 1).to_string());
                }
                if is_cur {
                    overlays.push(div().absolute().left_0().right_0().top(px(i as f32 * rh)).h(px(rh)).bg(cur_line_bg).into_any_element());
                }
                if let (Some(n), Some(sel)) = (no, sel)
                    && let Some((a, b)) = sel.cols_on(*n)
                {
                    let y = px(i as f32 * rh);
                    if matches!(sel, Selection::Lines { .. }) {
                        overlays.push(div().absolute().left_0().right_0().top(y).h(px(rh)).bg(sel_bg).into_any_element());
                    } else {
                        // Columns to the end of the line include one cell for the line break.
                        let b = if b == usize::MAX { full_cols + 1 } else { b };
                        let x0 = gutter_w + a as f32 * cw - scroll_x;
                        let x1 = gutter_w + b as f32 * cw - scroll_x;
                        let (x0, x1) = (x0.max(gutter_w), x1.max(gutter_w));
                        if x1 > x0 {
                            overlays.push(div().absolute().top(y).h(px(rh)).left(px(x0)).w(px(x1 - x0)).bg(sel_bg).into_any_element());
                        }
                    }
                }
            }
            self.last_max_cols = max_cols;
            div()
                .relative()
                .size_full()
                .children(overlays)
                .child(
                    h_flex()
                        .items_start()
                        .w_full()
                        .child(div().flex_none().w(px(gutter_w)).pr(px(8.)).text_right().text_color(muted).whitespace_nowrap().child(SharedString::from(gutter)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(fg)
                                .child(div().ml(px(-scroll_x)).child(StyledText::new(SharedString::from(content)).with_highlights(hl))),
                        ),
                )
                .into_any_element()
        };

        // Scrollbar.
        let track_h = h.max(1.0);
        let thumb_h = if rows_total == 0 { track_h } else { (track_h * self.visible_rows as f32 / rows_total as f32).clamp(24.0_f32.min(track_h), track_h) };
        let thumb_y = if max_top == 0 { 0.0 } else { (track_h - thumb_h) * (self.top as f32 / max_top as f32) };
        let show_bar = rows_total > self.visible_rows;
        self.last_vbar = show_bar;
        let show_hbar = max_scroll_x > 0.0;
        if show_hbar != self.last_hbar {
            self.last_hbar = show_hbar;
            window.refresh(); // the row count changes with the bar (rare)
        }
        let hthumb_w = if show_hbar { (text_w * text_w / content_w).clamp(24.0_f32.min(text_w), text_w) } else { text_w };
        let hthumb_x = if show_hbar { gutter_w + (text_w - hthumb_w) * (scroll_x / max_scroll_x) } else { gutter_w };
        let my_id = cx.entity_id();
        let thumb_color = theme.scrollbar_thumb;

        let bounds_cell = self.lines_bounds.clone();
        let measure = canvas(
            move |bounds, _w, cx| {
                if bounds_cell.get() != bounds {
                    bounds_cell.set(bounds);
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        let indexing_banner = snap.indexing.map(|p| format!("Indexing {:.0}% — showing the end of the file", p * 100.0));
        let held_panel = self.held.clone().map(|what| {
            let t = cx.theme();
            let (warn, bg, fg, muted_fg, muted_bg, ui_font) = (t.warning, t.background, t.foreground, t.muted_foreground, t.muted, t.font_family.clone());
            // Sized with the pane's zoom, like the log text.
            let z = self.zoom;
            let sz = |v: f32| px((v * z).max(4.0));
            let run = Button::new("run-held").primary().label("Run").on_click(cx.listener(|_, _, _, cx| cx.emit(LogViewEvent::RunHeld)));
            let run = match z {
                z if z < 0.8 => run.xsmall(),
                z if z < 1.3 => run.small(),
                z if z < 1.8 => run,
                _ => run.large(),
            };
            // Scrolls when the pane is too small to show it all, so Run stays reachable.
            div().id("held-scroll").absolute().top(px(12.)).left(px(12.)).right(px(24.)).bottom(px(12.)).overflow_y_scroll().child(
                v_flex()
                    .gap(sz(8.))
                    .p(sz(12.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(warn)
                    .bg(bg)
                    .font_family(ui_font)
                    .text_size(sz(14.))
                    .line_height(relative(1.4))
                    .text_color(fg)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Imported tab, not started"))
                    .child(div().text_color(muted_fg).child("This tab came from an imported .tailpane file. Starting it will:"))
                    .child(div().font_family(mono.clone()).text_size(px(font_size)).p(sz(8.)).rounded(px(4.)).bg(muted_bg).child(what))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(sz(12.))
                            .items_center()
                            .child(run)
                            .child(div().flex_1().min_w(sz(120.)).text_size(sz(12.)).text_color(muted_fg).child("To change it first: right-click the tab › Edit…")),
                    ),
            )
        });
        let empty_note = (rows_total == 0 && !preview && self.held.is_none()).then(|| {
            if self.is_filtered() {
                "No lines match the filter".to_string()
            } else if self.clear_from.is_some() {
                "View cleared — new lines will appear here".to_string()
            } else {
                match &snap.status {
                    tail_core::Status::Missing(m) => format!("File not found ({m})"),
                    tail_core::Status::Error(e) => e.clone(),
                    tail_core::Status::Connecting => "Connecting…".into(),
                    _ => "Empty".to_string(),
                }
            }
        });

        let lines_area = div()
            .id("lines")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .font_family(mono)
            .text_size(px(font_size))
            .line_height(px(rh))
            .child(measure)
            .child(body)
            .when_some(empty_note, |d, n| d.child(div().absolute().top(px(12.)).left(px(gutter_w)).text_color(muted).child(n)))
            .when_some(held_panel, |d, p| d.child(p))
            .when(show_bar, |d| {
                d.child(
                    div().absolute().top_0().right_0().bottom_0().w(px(10.)).child(
                        div()
                            .id("thumb")
                            .absolute()
                            .top(px(thumb_y))
                            .right(px(1.))
                            .w(px(7.))
                            .h(px(thumb_h))
                            .rounded(px(4.))
                            .bg(thumb_color)
                            .on_drag(ThumbDrag(my_id), |_, _, _, cx| cx.new(|_| EmptyDrag)),
                    ),
                )
            })
            .when(show_hbar, |d| {
                d.child(
                    div().absolute().left_0().right(px(10.)).bottom_0().h(px(10.)).child(
                        div()
                            .id("hthumb")
                            .absolute()
                            .bottom(px(1.))
                            .left(px(hthumb_x))
                            .h(px(7.))
                            .w(px(hthumb_w))
                            .rounded(px(4.))
                            .bg(thumb_color)
                            .on_drag(HThumbDrag(my_id), |_, _, _, cx| cx.new(|_| EmptyDrag)),
                    ),
                )
            })
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<HThumbDrag>, _, cx| {
                if ev.drag(cx).0 != my_id {
                    return;
                }
                let x = f32::from(ev.event.position.x - ev.bounds.origin.x) - gutter_w;
                let frac = ((x - hthumb_w / 2.0) / (text_w - hthumb_w).max(1.0)).clamp(0.0, 1.0);
                this.scroll_x = frac * max_scroll_x;
                cx.notify();
            }))
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<ThumbDrag>, _, cx| {
                if ev.drag(cx).0 != my_id {
                    return;
                }
                let y = f32::from(ev.event.position.y - ev.bounds.origin.y);
                let hh = f32::from(ev.bounds.size.height).max(1.0);
                let snap = this.source.snapshot();
                let max = this.max_top(&snap);
                let frac = ((y - thumb_h / 2.0) / (hh - thumb_h).max(1.0)).clamp(0.0, 1.0);
                this.top = (frac as f64 * max as f64).round() as u64;
                this.follow = this.top >= max;
                cx.notify();
            }))
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let d = ev.delta.pixel_delta(px(rh));
                let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                if ev.modifiers.control {
                    if dy != 0.0 {
                        let z = this.zoom + if dy > 0.0 { 0.1 } else { -0.1 };
                        this.set_zoom(z, cx);
                    }
                    return;
                }
                if ev.modifiers.shift || dx.abs() > dy.abs() {
                    let amount = if ev.modifiers.shift && dx == 0.0 { -dy } else { -dx };
                    this.scroll_x = (this.scroll_x + amount).max(0.0);
                    cx.notify();
                    return;
                }
                this.wheel_rest += -dy / rh;
                let whole = this.wheel_rest.trunc();
                this.wheel_rest -= whole;
                if whole != 0.0 {
                    this.scroll_rows(whole as i64, cx);
                }
            }))
            .when(!wrap, |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| this.mouse_down_text(ev, window, cx)))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.mouse_move_text(ev, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.mouse_up_text(cx);
                        cx.notify();
                    }))
                    .cursor_text()
            })
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_mouse_selection(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_mouse_selection(cx)))
            .context_menu({
                let focus = self.focus.clone();
                let me = cx.entity().downgrade();
                move |menu, _, cx| {
                    // (has a selection, shows any line), as the menu opens.
                    let (has_sel, has_rows, original) = me
                        .read_with(cx, |v, _| (v.sel.is_some_and(|s| !s.is_empty()), v.row_count(&v.source.snapshot()) > 0, v.show_original))
                        .unwrap_or((false, false, false));
                    let no_rules = cx.global::<UiConfig>().shorten.is_empty();
                    menu.action_context(focus.clone())
                        .menu("Copy", Box::new(CopySelection))
                        .menu("Select all", Box::new(SelectAll))
                        .separator()
                        .menu_with_disabled("Save selection to file…", Box::new(SaveSelection), !has_sel)
                        .menu_with_disabled("Save shown lines to file…", Box::new(SaveShownLines), !has_rows)
                        .separator()
                        .menu("Wrap long lines (this pane)", Box::new(ToggleWrap))
                        .menu_with_check_and_disabled("Show original lines (this pane)", original, Box::new(ToggleOriginalLines), no_rules)
                        .menu("Zoom in", Box::new(ZoomIn))
                        .menu("Zoom out", Box::new(ZoomOut))
                        .menu("Reset zoom", Box::new(ZoomReset))
                        .menu("Scroll to line start", Box::new(ScrollLineStart))
                        .menu("Scroll to line end", Box::new(ScrollLineEnd))
                        .separator()
                        .menu("Find…", Box::new(Find))
                        .menu("Filter…", Box::new(ToggleFilter))
                        .menu("Go to line…", Box::new(GoToLine))
                        .separator()
                        .menu("Go to top", Box::new(GoTop))
                        .menu("Follow end", Box::new(FollowTail))
                        .menu("Clear view", Box::new(ClearView))
                }
            });

        let _ = (w, border);
        v_flex()
            .key_context(LOG_CTX)
            .track_focus(&self.focus)
            .size_full()
            .bg(bg)
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(|this, _: &FindNext, w, cx| this.find_step(true, w, cx)))
            .on_action(cx.listener(|this, _: &FindPrev, w, cx| this.find_step(false, w, cx)))
            .on_action(cx.listener(Self::on_toggle_filter))
            .on_action(cx.listener(Self::on_find_all))
            .on_action(cx.listener(Self::on_filter_all))
            .on_action(cx.listener(Self::on_close_bars))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(|this, _: &FollowTail, _, cx| this.set_follow(true, cx)))
            .on_action(cx.listener(|this, _: &GoTop, _, cx| {
                this.top = 0;
                this.follow = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll_rows(-(this.visible_rows.max(2) as i64 - 1), cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll_rows(this.visible_rows.max(2) as i64 - 1, cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll_rows(-1, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll_rows(1, cx)))
            .on_action(cx.listener(|this, _: &ClearView, _, cx| this.clear_view(cx)))
            .on_action(cx.listener(|this, _: &ToggleWrap, _, cx| this.toggle_wrap(cx)))
            .on_action(cx.listener(|this, _: &ToggleOriginalLines, _, cx| this.toggle_original(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(this.zoom + 0.1, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(this.zoom - 0.1, cx)))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.set_zoom(1.0, cx)))
            .on_action(cx.listener(|this, _: &ScrollLineStart, _, cx| {
                this.scroll_x = 0.0;
                cx.notify();
            }))
            // The next frame clamps this to the end of the longest line on screen.
            .on_action(cx.listener(|this, _: &ScrollLineEnd, _, cx| {
                this.scroll_x = f32::MAX;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SaveSelection, w, cx| this.save_lines(true, w, cx)))
            .on_action(cx.listener(|this, _: &SaveShownLines, w, cx| this.save_lines(false, w, cx)))
            .when_some(indexing_banner, |d, t| d.child(div().px_2().py_0p5().text_xs().text_color(muted).bg(theme.muted).child(t)))
            .when_some(self.find.as_ref(), |d, f| d.child(self.render_find_bar(f, cx)))
            .when_some(self.filter.as_ref().filter(|_| !self.filter_bar_hidden), |d, f| d.child(self.render_filter_bar(f, &snap, cx)))
            .child(lines_area)
    }
}

fn seg_style(st: SegStyle, find_bg: Hsla, find_cur_bg: Hsla, cx: &App) -> HighlightStyle {
    HighlightStyle {
        color: st.fg.map(|s| slot_color(s, cx)),
        background_color: if st.find_current {
            Some(find_cur_bg)
        } else if st.find {
            Some(find_bg)
        } else {
            None
        },
        font_weight: st.bold.then_some(FontWeight::BOLD),
        ..Default::default()
    }
}

fn toggle_button(id: &'static str, label: &'static str, tip: &'static str, on: bool, cx: &App) -> Button {
    let b = Button::new(id).xsmall().label(label).tooltip(tip);
    let _ = cx;
    if on { b.primary() } else { b.ghost() }
}

impl LogView {
    fn render_find_bar(&self, f: &FindBar, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(div().flex_1().child(Input::new(&f.input).small().cleanable(true)))
            .child(toggle_button("find-case", "Aa", "Match case", f.opts.case_sensitive, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_find_opt(0, cx))))
            .child(toggle_button("find-word", "W", "Whole word", f.opts.whole_word, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_find_opt(1, cx))))
            .child(toggle_button("find-re", ".*", "Regular expression", f.opts.regex, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_find_opt(2, cx))))
            .when(self.shared, |d| d.child(toggle_button("find-all", "All panes", "All panes: every visible pane finds this text, and next / previous / close act on all of them", self.shared_on(cx).0, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_shared_find(cx)))))
            .when_some(f.message.clone(), |d, m| d.child(div().px_1().text_xs().text_color(theme.muted_foreground).child(m)))
            .child(Button::new("find-prev").xsmall().ghost().icon(IconName::ChevronUp).tooltip("Previous (Shift+F3)").on_click(cx.listener(|this, _, w, cx| this.find_step(false, w, cx))))
            .child(Button::new("find-next").xsmall().ghost().icon(IconName::ChevronDown).tooltip("Next (F3)").on_click(cx.listener(|this, _, w, cx| this.find_step(true, w, cx))))
            .child(Button::new("find-close").xsmall().ghost().icon(IconName::Close).tooltip("Close (Esc)").on_click(cx.listener(|this, _, w, cx| this.close_find(w, cx))))
    }

    fn render_filter_bar(&self, f: &FilterBar, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let progress = f.filter.as_ref().map(|lf| {
            let done = lf.evaluated();
            if done < snap.complete_lines {
                format!("{} matches · scanning {:.0}%", lf.len(), 100.0 * done as f64 / snap.complete_lines.max(1) as f64)
            } else {
                format!("{} of {} lines", lf.len(), snap.line_count)
            }
        });
        h_flex()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(div().flex_1().child(Input::new(&f.include).small().cleanable(true).prefix(gpui_kit::component::Icon::new(IconName::Eye).xsmall())))
            .child(div().flex_1().child(Input::new(&f.exclude).small().cleanable(true).prefix(gpui_kit::component::Icon::new(IconName::EyeOff).xsmall())))
            .child(toggle_button("flt-case", "Aa", "Match case", f.opts.case_sensitive, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_filter_opt(0, cx))))
            .child(toggle_button("flt-re", ".*", "Regular expression", f.opts.regex, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_filter_opt(1, cx))))
            .when(self.shared, |d| d.child(toggle_button("flt-all", "All panes", "All panes: every visible pane gets this filter, and removing it removes it from all of them", self.shared_on(cx).1, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_shared_filter(cx)))))
            .when_some(f.error.clone().map(|e| e.to_string()).or(progress), |d, m| d.child(div().px_1().text_xs().text_color(theme.muted_foreground).child(m)))
            .child(Button::new("flt-close").xsmall().ghost().icon(IconName::Close).tooltip("Remove filter").on_click(cx.listener(|this, _, w, cx| this.close_filter(w, cx))))
    }
}
