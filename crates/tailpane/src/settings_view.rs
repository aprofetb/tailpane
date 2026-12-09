//! Settings screen. Changes apply immediately and are saved to settings.json.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::remote::Snippet;
use tail_app::{FlashOn, HighlightRule, InitialLoad, Settings, ShortenRule, TabPosition};

use crate::app::TailApp;
use crate::live::{UiConfig, update_settings};

const SECTIONS: [&str; 10] = ["Appearance", "Themes", "Reading", "Behavior", "Keyboard shortcuts", "Workspaces", "Highlighting", "Remote", "Import / Export", "About"];
const COLORS: [&str; 11] = ["error", "warning", "info", "success", "muted", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6"];

struct RuleInputs {
    name: Entity<InputState>,
    pattern: Entity<InputState>,
    color: Entity<InputState>,
}

struct ShortenInputs {
    pattern: Entity<InputState>,
    show_as: Entity<InputState>,
}

struct SnippetInputs {
    name: Entity<InputState>,
    template: Entity<InputState>,
    description: Entity<InputState>,
}

pub struct SettingsView {
    app: WeakEntity<TailApp>,
    section: usize,
    theme_editor: Option<Entity<crate::theme_editor::ThemeEditor>>,
    backup: Option<Entity<crate::backup_view::BackupView>>,
    workspaces: Option<Entity<crate::workspaces_view::WorkspacesView>>,
    shortcuts: Option<Entity<crate::shortcuts_view::ShortcutsView>>,
    font: Entity<InputState>,
    font_size: Entity<InputState>,
    line_height: Entity<InputState>,
    tab_width: Entity<InputState>,
    sidebar_width: Entity<InputState>,
    poll: Entity<InputState>,
    hidden_poll: Entity<InputState>,
    refresh: Entity<InputState>,
    busy: Entity<InputState>,
    initial_mb: Entity<InputState>,
    max_line: Entity<InputState>,
    stream_mb: Entity<InputState>,
    recent_limit: Entity<InputState>,
    rules: Vec<RuleInputs>,
    shorten: Vec<ShortenInputs>,
    /// A line to try the "Shorten lines" rules on.
    shorten_sample: Entity<InputState>,
    snippets: Vec<SnippetInputs>,
    _subs: Vec<Subscription>,
}

fn num<T: std::str::FromStr>(e: &Entity<InputState>, cx: &App) -> Option<T> {
    e.read(cx).value().trim().parse().ok()
}

impl SettingsView {
    pub fn new(app: WeakEntity<TailApp>, snippets: Vec<Snippet>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = cx.global::<UiConfig>().settings.clone();
        let mk = |v: String, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).default_value(v));
        let mb = match s.initial_load {
            InitialLoad::LastMegabytes(m) => m,
            InitialLoad::WholeFile => 64,
        };
        let mut v = SettingsView {
            app,
            section: 0,
            theme_editor: None,
            backup: None,
            workspaces: None,
            shortcuts: None,
            font: mk(s.font_family.clone(), window, cx),
            font_size: mk(s.font_size.to_string(), window, cx),
            line_height: mk(s.line_height.to_string(), window, cx),
            tab_width: mk(s.tab_width.to_string(), window, cx),
            sidebar_width: mk(s.sidebar_width.to_string(), window, cx),
            poll: mk(s.poll_interval_ms.to_string(), window, cx),
            hidden_poll: mk(s.hidden_poll_interval_ms.to_string(), window, cx),
            refresh: mk(s.ui_refresh_ms.to_string(), window, cx),
            busy: mk(s.busy_lines_per_sec.to_string(), window, cx),
            initial_mb: mk(mb.to_string(), window, cx),
            max_line: mk(s.max_line_length.to_string(), window, cx),
            stream_mb: mk(s.stream_buffer_mb.to_string(), window, cx),
            recent_limit: mk(s.recent_limit.to_string(), window, cx),
            rules: vec![],
            shorten: vec![],
            shorten_sample: cx.new(|cx| InputState::new(window, cx).placeholder("Paste a log line here to try the rules")),
            snippets: vec![],
            _subs: vec![],
        };
        let wire = |v: &mut SettingsView, e: Entity<InputState>, apply: fn(&mut Settings, &Entity<InputState>, &App), window: &mut Window, cx: &mut Context<SettingsView>| {
            let e2 = e.clone();
            let sub = cx.subscribe_in(&e, window, move |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change | InputEvent::Blur) {
                    let e3 = e2.clone();
                    let snapshot = cx.global::<UiConfig>().settings.clone();
                    let mut s = snapshot.clone();
                    apply(&mut s, &e3, cx);
                    if s != snapshot {
                        update_settings(cx, |x| *x = s);
                    }
                }
            });
            v._subs.push(sub);
        };
        let e = v.font.clone();
        wire(&mut v, e, |s, e, cx| {
            let t = e.read(cx).value().trim().to_string();
            if !t.is_empty() {
                s.font_family = t;
            }
        }, window, cx);
        let e = v.font_size.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<f32>(e, cx) { s.font_size = n }, window, cx);
        let e = v.line_height.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<f32>(e, cx) { s.line_height = n }, window, cx);
        let e = v.tab_width.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<u8>(e, cx) { s.tab_width = n }, window, cx);
        let e = v.sidebar_width.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<f32>(e, cx) { s.sidebar_width = n }, window, cx);
        let e = v.poll.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<u64>(e, cx) { s.poll_interval_ms = n }, window, cx);
        let e = v.hidden_poll.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<u64>(e, cx) { s.hidden_poll_interval_ms = n }, window, cx);
        let e = v.refresh.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<u64>(e, cx) { s.ui_refresh_ms = n }, window, cx);
        let e = v.busy.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<u64>(e, cx) { s.busy_lines_per_sec = n }, window, cx);
        let e = v.initial_mb.clone();
        wire(&mut v, e, |s, e, cx| {
            if let (Some(n), InitialLoad::LastMegabytes(_)) = (num::<u64>(e, cx), s.initial_load) {
                s.initial_load = InitialLoad::LastMegabytes(n.max(1));
            }
        }, window, cx);
        let e = v.max_line.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<usize>(e, cx) { s.max_line_length = n }, window, cx);
        let e = v.stream_mb.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<u64>(e, cx) { s.stream_buffer_mb = n }, window, cx);
        let e = v.recent_limit.clone();
        wire(&mut v, e, |s, e, cx| if let Some(n) = num::<usize>(e, cx) { s.recent_limit = n }, window, cx);
        v.rebuild_rules(window, cx);
        v.rebuild_shorten(window, cx);
        let sample = v.shorten_sample.clone();
        let sub = cx.subscribe_in(&sample, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        v._subs.push(sub);
        v.rebuild_snippets(Some(snippets), window, cx);
        v
    }

    /// Inputs for the "Shorten lines" rules (again after adding or deleting one).
    fn rebuild_shorten(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rules = cx.global::<UiConfig>().settings.shorten_rules.clone();
        self.shorten.clear();
        for (i, r) in rules.iter().enumerate() {
            let mk = |v: String, ph: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).default_value(v).placeholder(ph));
            let si = ShortenInputs { pattern: mk(r.pattern.clone(), "Pattern (regex), e.g. ^(\\S+ \\S+) \\[.*?\\] (.*)$", window, cx), show_as: mk(r.show_as.clone(), "Show as, e.g. $1 $2 (empty = remove the match)", window, cx) };
            for (is_pattern, e) in [(true, si.pattern.clone()), (false, si.show_as.clone())] {
                let sub = cx.subscribe_in(&e, window, move |_, st, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let val = st.read(cx).value().to_string();
                        update_settings(cx, |s| {
                            if let Some(r) = s.shorten_rules.get_mut(i) {
                                if is_pattern { r.pattern = val } else { r.show_as = val }
                            }
                        });
                    }
                });
                self._subs.push(sub);
            }
            self.shorten.push(si);
        }
    }

    fn rebuild_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rules = cx.global::<UiConfig>().settings.highlight_rules.clone();
        self.rules.clear();
        for (i, r) in rules.iter().enumerate() {
            let mk = |v: String, ph: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).default_value(v).placeholder(ph));
            let ri = RuleInputs { name: mk(r.name.clone(), "Name", window, cx), pattern: mk(r.pattern.clone(), "Text or regex", window, cx), color: mk(r.color.clone(), "error / accent1 / #rrggbb", window, cx) };
            for (which, e) in [(0u8, ri.name.clone()), (1, ri.pattern.clone()), (2, ri.color.clone())] {
                let sub = cx.subscribe_in(&e, window, move |_, st, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        let val = st.read(cx).value().to_string();
                        update_settings(cx, |s| {
                            if let Some(r) = s.highlight_rules.get_mut(i) {
                                match which {
                                    0 => r.name = val,
                                    1 => r.pattern = val,
                                    _ => r.color = val,
                                }
                            }
                        });
                    }
                });
                self._subs.push(sub);
            }
            self.rules.push(ri);
        }
        cx.notify();
    }

    /// `snippets` must be given when called while the app entity is being updated.
    fn rebuild_snippets(&mut self, snippets: Option<Vec<Snippet>>, window: &mut Window, cx: &mut Context<Self>) {
        let snippets = match snippets {
            Some(s) => s,
            None => match self.app.upgrade() {
                Some(app) => app.read(cx).hosts().snippets.clone(),
                None => return,
            },
        };
        self.snippets.clear();
        for (i, sn) in snippets.iter().enumerate() {
            let mk = |v: String, ph: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).default_value(v).placeholder(ph));
            let si = SnippetInputs { name: mk(sn.name.clone(), "Name", window, cx), template: mk(sn.template.clone(), "Command with {path} {lines} …", window, cx), description: mk(sn.description.clone(), "Description", window, cx) };
            for (which, e) in [(0u8, si.name.clone()), (1, si.template.clone()), (2, si.description.clone())] {
                let app = self.app.clone();
                let sub = cx.subscribe_in(&e, window, move |_, st, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        let val = st.read(cx).value().to_string();
                        let _ = app.update(cx, |a, cx| {
                            let mut h = a.hosts().clone();
                            if let Some(s) = h.snippets.get_mut(i) {
                                match which {
                                    0 => s.name = val,
                                    1 => s.template = val,
                                    _ => s.description = val,
                                }
                            }
                            a.set_hosts(h, window, cx);
                        });
                    }
                });
                self._subs.push(sub);
            }
            self.snippets.push(si);
        }
        cx.notify();
    }
}

fn row(label: &'static str, help: Option<&'static str>, control: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .py_2()
        .gap_4()
        .items_center()
        .border_b_1()
        .border_color(theme.border)
        .child(v_flex().flex_1().min_w(px(200.)).gap_0p5().child(div().text_sm().child(label)).when_some(help, |d, h| d.child(div().text_xs().text_color(theme.muted_foreground).child(h))))
        // Shrinks when space is short (a narrow window or a large interface
        // scale), so rows of choices wrap instead of running off the edge.
        .child(div().flex_shrink(1.).min_w_0().child(control))
}

fn chips<T: Clone + PartialEq + 'static>(id: &'static str, options: Vec<(T, SharedString)>, current: &T, set: fn(&mut Settings, T)) -> impl IntoElement {
    let mut r = h_flex().gap_1().flex_wrap().justify_end().max_w(px(520.));
    for (i, (v, label)) in options.into_iter().enumerate() {
        let sel = &v == current;
        r = r.child(Button::new((id, i)).small().when(sel, |b| b.primary()).when(!sel, |b| b.outline()).label(label).on_click(move |_, _, cx| {
            let v = v.clone();
            update_settings(cx, |s| set(s, v));
        }));
    }
    r
}

fn check(id: &'static str, value: bool, set: fn(&mut Settings, bool)) -> impl IntoElement {
    Checkbox::new(id).checked(value).on_change(move |v: &bool, _, cx| {
        let v = *v;
        update_settings(cx, |s| set(s, v));
    })
}

impl SettingsView {
    fn set_section(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let leaving_themes = SECTIONS[self.section] == "Themes" && SECTIONS[i] != "Themes";
        self.section = i;
        match SECTIONS[i] {
            "Themes" if self.theme_editor.is_none() => self.theme_editor = Some(cx.new(|cx| crate::theme_editor::ThemeEditor::new(window, cx))),
            "Keyboard shortcuts" if self.shortcuts.is_none() => self.shortcuts = Some(cx.new(|cx| crate::shortcuts_view::ShortcutsView::new(window, cx))),
            "Workspaces" if self.workspaces.is_none() => {
                let app = self.app.clone();
                self.workspaces = Some(cx.new(|cx| crate::workspaces_view::WorkspacesView::new(app, window, cx)));
            }
            "Import / Export" if self.backup.is_none() => {
                let app = self.app.clone();
                self.backup = Some(cx.new(|cx| crate::backup_view::BackupView::new(app, window, cx)));
            }
            _ => {}
        }
        if leaving_themes {
            self.leave_theme_editor(window, cx);
        }
        cx.notify();
    }

    /// Shows a section by name (e.g. from the title bar's workspace menu).
    pub fn show_section(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = SECTIONS.iter().position(|s| *s == name) {
            self.set_section(i, window, cx);
        }
    }

    /// Drops an unsaved theme preview (back to the theme chosen in settings).
    pub fn leave_theme_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.theme_editor.take() {
            let _ = e;
            let setting = cx.global::<UiConfig>().settings.theme.clone();
            crate::theme::apply(&setting, Some(window), cx);
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let cfg = cx.global::<UiConfig>();
        let s = cfg.settings.clone();
        let mono_used = cfg.mono_family.clone();
        let rule_errors = cfg.rule_errors.clone();
        let shorten_errors = cfg.shorten_errors.clone();
        let shortener = cfg.shorten.clone();
        let _ = window;

        let mut nav = v_flex().w(px(180.)).flex_none().gap_0p5().p_2().border_r_1().border_color(theme.border).h_full();
        for (i, name) in SECTIONS.iter().enumerate() {
            let sel = i == self.section;
            nav = nav.child(Button::new(("sec", i)).w_full().small().when(sel, |b| b.primary()).when(!sel, |b| b.ghost()).label(*name).on_click(cx.listener(move |this, _, w, cx| {
                this.set_section(i, w, cx);
                cx.notify();
            })));
        }
        let app = self.app.clone();
        nav = nav.child(div().flex_1()).child(Button::new("close-settings").w_full().small().outline().icon(IconName::Close).label("Close settings").on_click(move |_, w, cx| {
            let _ = app.update(cx, |a, cx| a.toggle_settings(w, cx));
        }));

        let body: AnyElement = match SECTIONS[self.section] {
            "Appearance" => {
                let themes = crate::theme::choices(cx);
                let theme_opts: Vec<(String, SharedString)> = themes.into_iter().map(|(k, l)| (k.to_string(), l)).collect();
                v_flex()
                    .child(row("Theme", Some("Extra themes: put *.json files in the themes folder (see About)."), chips("theme", theme_opts, &s.theme, |s, v| s.theme = v), cx))
                    .child(row(
                        "Interface scale",
                        Some("Size of everything in Tailpane, log text included, on top of Windows' display scaling."),
                        chips("uiscale", tail_app::UI_SCALE_STEPS.into_iter().map(|p| (p, format!("{p} %").into())).collect(), &s.ui_scale_percent, |s, v| s.ui_scale_percent = v),
                        cx,
                    ))
                    .child(row("Tab position", Some("Top tab strip, or a vertical list on the left (Ctrl+Shift+B)."), chips("tabpos", vec![(TabPosition::Top, "Top".into()), (TabPosition::Left, "Left (vertical)".into())], &s.tab_position, |s, v| s.tab_position = v), cx))
                    .child(row("Log font", Some(if mono_used.as_ref() == s.font_family { "Monospace font family." } else { "Not installed; using a fallback." }), div().w(px(240.)).child(Input::new(&self.font).small()), cx))
                    .child(row("Font size", None, div().w(px(90.)).child(Input::new(&self.font_size).small()), cx))
                    .child(row("Line height", Some("Multiple of the font size (1.0 – 3.0)."), div().w(px(90.)).child(Input::new(&self.line_height).small()), cx))
                    .child(row("Line numbers", None, check("lnum", s.show_line_numbers, |s, v| s.show_line_numbers = v), cx))
                    .child(row("Wrap long lines", None, check("wrap", s.wrap_lines, |s, v| s.wrap_lines = v), cx))
                    .child(row("Tab width", None, div().w(px(90.)).child(Input::new(&self.tab_width).small()), cx))
                    .child(row("Vertical tab list width", None, div().w(px(90.)).child(Input::new(&self.sidebar_width).small()), cx))
                    .child(row("Status bar", None, check("status", s.show_status_bar, |s, v| s.show_status_bar = v), cx))
                    .child(row("Labels on pane buttons", Some("Show text next to the icons in pane headers (Follow, Find, Filter, Wrap…)."), check("btnlabels", s.pane_button_labels, |s, v| s.pane_button_labels = v), cx))
                    .into_any_element()
            }
            "Themes" => match &self.theme_editor {
                Some(e) => e.clone().into_any_element(),
                None => div().into_any_element(),
            },
            "Reading" => {
                let enc_opts: Vec<(String, SharedString)> = crate::dialogs::ENCODINGS.iter().map(|(k, l)| (k.to_string(), SharedString::from(*l))).collect();
                let whole = s.initial_load == InitialLoad::WholeFile;
                v_flex()
                    .child(row("Check files every (ms)", Some("How often file sizes are checked. Lower = faster updates, more wake-ups."), div().w(px(110.)).child(Input::new(&self.poll).small()), cx))
                    .child(row("Check tabs not on screen every (ms)", Some("Background tabs only need to update their new-line indicator."), div().w(px(110.)).child(Input::new(&self.hidden_poll).small()), cx))
                    .child(row("Screen updates while tailing (ms)", Some("New lines are shown in batches at most this often. 100 ms = 10 updates per second."), div().w(px(110.)).child(Input::new(&self.refresh).small()), cx))
                    .child(row("Busy log threshold (lines/s)", Some("Above this many new visible lines per second, the screen updates less often and shows a fresh screenful each time. Lower = less CPU."), div().w(px(110.)).child(Input::new(&self.busy).small()), cx))
                    .child(row("Default encoding", Some("Per tab: right-click the tab > Encoding."), chips("enc", enc_opts, &s.default_encoding, |s, v| s.default_encoding = v), cx))
                    .child(row("When opening a file", None, h_flex().gap_2().child(chips("load", vec![(true, "Load the whole file".into()), (false, "Load only the last".into())], &whole, |s, v| {
                        s.initial_load = if v { InitialLoad::WholeFile } else { InitialLoad::LastMegabytes(64) }
                    })).when(!whole, |d| d.child(div().w(px(80.)).child(Input::new(&self.initial_mb).small())).child("MB")), cx))
                    .child(row("Longest line shown (bytes)", Some("Longer lines are cut for display; search still sees 1 MB."), div().w(px(110.)).child(Input::new(&self.max_line).small()), cx))
                    .child(row("Remove color codes (ANSI)", None, check("ansi", s.strip_ansi, |s, v| s.strip_ansi = v), cx))
                    .child(row("Stream buffer per tab (MB)", Some("SSH and command output kept on disk; the oldest half is dropped when full."), div().w(px(110.)).child(Input::new(&self.stream_mb).small()), cx))
                    .into_any_element()
            }
            "Behavior" => {
                v_flex()
                    .child(row("Follow new lines when opening", Some("Scroll stays at the end until you scroll up."), check("follow", s.follow_on_open, |s, v| s.follow_on_open = v), cx))
                    .child(row("Copy on select", Some("Text selected with the mouse is copied when you release the button, without Ctrl+C."), check("copy-on-select", s.copy_on_select, |s, v| s.copy_on_select = v), cx))
                    .child(row("Recent files kept", None, div().w(px(90.)).child(Input::new(&self.recent_limit).small()), cx))
                    .child(row("Clear recent files", None, Button::new("clear-recent").small().outline().label("Clear").on_click(|_, _, cx| update_settings(cx, |s| s.recent_files.clear())), cx))
                    .child(row("Keep window on top", Some("Stay above other apps (title bar pin, Ctrl+Shift+A)."), check("ontop", s.always_on_top, |s, v| s.always_on_top = v), cx))
                    .child(row(
                        "Efficiency mode while minimized",
                        Some("Windows runs Tailpane at low priority and saves power while its window is minimized and no picture-in-picture window is open. Logs are still followed."),
                        check("eco", s.efficiency_when_minimized, |s, v| s.efficiency_when_minimized = v),
                        cx,
                    ))
                    .child(div().pt_4().pb_1().text_xs().text_color(theme.muted_foreground).child("PICTURE IN PICTURE (defaults for new PiP windows; each window has its own in its ⚙ options)"))
                    .child(row(
                        "Opacity",
                        Some("Lower lets you see what is behind the PiP window."),
                        chips("pip-opacity", [100u8, 90, 80, 70, 60, 50, 40].into_iter().map(|p| (p, SharedString::from(format!("{p}%")))).collect(), &((s.pip_opacity * 100.0).round() as u8), |s, v| s.pip_opacity = v as f32 / 100.0),
                        cx,
                    ))
                    .child(row("Flash on new lines", Some("The PiP border lights up briefly when new lines arrive."), check("pip-flash", s.pip_flash, |s, v| s.pip_flash = v), cx))
                    .child(row(
                        "Flash for",
                        Some("“Lines shown” ignores lines the PiP filter hides; without a filter both are the same."),
                        chips("pip-flash-on", vec![(FlashOn::Shown, "Lines shown in the PiP".into()), (FlashOn::AnyLine, "Any new line".into())], &s.pip_flash_on, |s, v| s.pip_flash_on = v),
                        cx,
                    ))
                    .into_any_element()
            }
            "Highlighting" => {
                let mut list = v_flex().gap_2();
                for (i, (r, ri)) in s.highlight_rules.iter().zip(self.rules.iter()).enumerate() {
                    let r = r.clone();
                    let swatch = crate::theme::slot_color(crate::highlight::Slot::parse(&r.color), cx);
                    list = list.child(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(Checkbox::new(("rule-on", i)).checked(r.enabled).on_change(move |v: &bool, _, cx| {
                                        let v = *v;
                                        update_settings(cx, |s| s.highlight_rules[i].enabled = v)
                                    }))
                                    .child(div().w(px(160.)).child(Input::new(&ri.name).small()))
                                    .child(div().flex_1().child(Input::new(&ri.pattern).small()))
                                    .child(div().size(px(14.)).rounded(px(3.)).bg(swatch))
                                    .child(div().w(px(150.)).child(Input::new(&ri.color).small()))
                                    .child(Button::new(("rule-del", i)).xsmall().ghost().icon(IconName::Delete).tooltip("Delete rule").on_click(cx.listener(move |this, _, w, cx| {
                                        update_settings(cx, |s| {
                                            if i < s.highlight_rules.len() {
                                                s.highlight_rules.remove(i);
                                            }
                                        });
                                        this.rebuild_rules(w, cx);
                                    }))),
                            )
                            .child(
                                h_flex()
                                    .gap_3()
                                    .pl(px(28.))
                                    .child(Checkbox::new(("rule-re", i)).label("Regex").checked(r.regex).on_change(move |v: &bool, _, cx| {
                                        let v = *v;
                                        update_settings(cx, |s| s.highlight_rules[i].regex = v)
                                    }))
                                    .child(Checkbox::new(("rule-case", i)).label("Match case").checked(r.case_sensitive).on_change(move |v: &bool, _, cx| {
                                        let v = *v;
                                        update_settings(cx, |s| s.highlight_rules[i].case_sensitive = v)
                                    }))
                                    .child(Checkbox::new(("rule-line", i)).label("Color whole line").checked(r.whole_line).on_change(move |v: &bool, _, cx| {
                                        let v = *v;
                                        update_settings(cx, |s| s.highlight_rules[i].whole_line = v)
                                    }))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child(format!("Colors: {}", COLORS.join(", ")))),
                            ),
                    );
                }
                v_flex()
                    .gap_2()
                    .child(div().text_sm().text_color(theme.muted_foreground).child("Rules are applied top to bottom; the first match colors the text. Colors come from the theme, so they suit light and dark."))
                    .children(rule_errors.iter().map(|e| div().text_sm().text_color(theme.danger).child(e.clone())))
                    .child(list)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Button::new("rule-add").small().outline().icon(IconName::Plus).label("Add rule").on_click(cx.listener(|this, _, w, cx| {
                                update_settings(cx, |s| s.highlight_rules.push(HighlightRule { name: "New rule".into(), ..Default::default() }));
                                this.rebuild_rules(w, cx);
                            })))
                            .child(Button::new("rule-reset").small().ghost().label("Restore defaults").on_click(cx.listener(|this, _, w, cx| {
                                update_settings(cx, |s| s.highlight_rules = tail_app::settings::default_highlight_rules());
                                this.rebuild_rules(w, cx);
                            }))),
                    )
                    .child(div().pt_4().pb_1().text_xs().text_color(theme.muted_foreground).child("SHORTEN LINES (show a shorter text for lines a pattern matches; the log itself is not changed)"))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                        "Each rule replaces what its pattern (a regex) matches with the \"Show as\" text, where $1, $2… are the pattern's groups; \
                         write ${1} when a letter or digit follows. Rules run top to bottom; lines no pattern matches stay as they are. \
                         Find, Copy and Save use the shortened text. Filters still match the whole line. Highlight colors apply to the shortened text. \
                         Right-click a log › Show original lines turns the rules off for that pane.",
                    ))
                    .children(shorten_errors.iter().map(|e| div().text_sm().text_color(theme.danger).child(e.clone())))
                    .child({
                        let mut list = v_flex().gap_2();
                        for (i, (r, si)) in s.shorten_rules.iter().zip(self.shorten.iter()).enumerate() {
                            list = list.child(
                                h_flex()
                                    .gap_2()
                                    .p_2()
                                    .items_center()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .child(Checkbox::new(("shorten-on", i)).checked(r.enabled).on_change(move |v: &bool, _, cx| {
                                        let v = *v;
                                        update_settings(cx, |s| s.shorten_rules[i].enabled = v)
                                    }))
                                    .child(div().flex_1().min_w_0().font_family(mono_used.clone()).child(Input::new(&si.pattern).small()))
                                    .child(div().text_sm().text_color(theme.muted_foreground).child("show as"))
                                    .child(div().w(px(260.)).font_family(mono_used.clone()).child(Input::new(&si.show_as).small()))
                                    .child(Button::new(("shorten-del", i)).xsmall().ghost().icon(IconName::Delete).tooltip("Delete rule").on_click(cx.listener(move |this, _, w, cx| {
                                        update_settings(cx, |s| {
                                            if i < s.shorten_rules.len() {
                                                s.shorten_rules.remove(i);
                                            }
                                        });
                                        this.rebuild_shorten(w, cx);
                                    }))),
                            );
                        }
                        list
                    })
                    .child(h_flex().child(Button::new("shorten-add").small().outline().icon(IconName::Plus).label("Add rule").on_click(cx.listener(|this, _, w, cx| {
                        update_settings(cx, |s| s.shorten_rules.push(ShortenRule::default()));
                        this.rebuild_shorten(w, cx);
                    }))))
                    .child({
                        // Try the rules on a pasted line.
                        let sample = self.shorten_sample.read(cx).value().to_string();
                        let shown = shortener.apply(&sample).into_owned();
                        let note: SharedString = if sample.is_empty() {
                            "".into()
                        } else if shown == sample {
                            "No rule matches this line: it is shown as it is.".into()
                        } else {
                            format!("Shown as ({} of {} characters):", shown.chars().count(), sample.chars().count()).into()
                        };
                        v_flex()
                            .gap_1()
                            .pt_2()
                            .child(div().text_sm().child("Try it"))
                            .child(div().font_family(mono_used.clone()).child(Input::new(&self.shorten_sample).small()))
                            .when(!sample.is_empty(), |d| d.child(div().text_xs().text_color(theme.muted_foreground).child(note)))
                            .when(!sample.is_empty() && shown != sample, |d| d.child(div().p_2().rounded(px(6.)).bg(theme.muted).font_family(mono_used.clone()).text_sm().child(SharedString::from(shown.clone()))))
                    })
                    .into_any_element()
            }
            "Remote" => {
                let app = self.app.clone();
                let app2 = self.app.clone();
                let mut list = v_flex().gap_2();
                for (i, si) in self.snippets.iter().enumerate() {
                    let app = self.app.clone();
                    list = list.child(
                        v_flex()
                            .gap_1()
                            .p_2()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.border)
                            .child(h_flex().gap_2().child(div().w(px(220.)).child(Input::new(&si.name).small())).child(div().flex_1().child(Input::new(&si.description).small())).child(Button::new(("snip-del", i)).xsmall().ghost().icon(IconName::Delete).tooltip("Delete snippet").on_click(cx.listener(move |this, _, w, cx| {
                                let _ = app.update(cx, |a, cx| {
                                    let mut h = a.hosts().clone();
                                    if i < h.snippets.len() {
                                        h.snippets.remove(i);
                                    }
                                    a.set_hosts(h, w, cx);
                                });
                                this.rebuild_snippets(None, w, cx);
                            }))))
                            .child(Input::new(&si.template).small()),
                    );
                }
                v_flex()
                    .gap_2()
                    .child(row("SSH hosts", Some("Host, user and password or key file. Secrets go to Windows Credential Manager."), Button::new("hosts").small().outline().label("Manage hosts…").on_click(move |_, w, cx| {
                        let _ = app.update(cx, |a, cx| crate::dialogs::manage_hosts(a, w, cx));
                    }), cx))
                    .child(div().pt_2().text_sm().child("Command snippets"))
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Placeholders in {braces} become fields when opening a remote log. {lines} is set to 0 on reconnect so old lines are not repeated. Changes save when a field loses focus."))
                    .child(list)
                    .child(Button::new("snip-add").small().outline().icon(IconName::Plus).label("Add snippet").on_click(cx.listener(move |this, _, w, cx| {
                        let _ = app2.update(cx, |a, cx| {
                            let mut h = a.hosts().clone();
                            h.snippets.push(Snippet { id: tail_app::session::new_id(), name: "New snippet".into(), template: "tail -n {lines} -F '{path}'".into(), description: String::new() });
                            a.set_hosts(h, w, cx);
                        });
                        this.rebuild_snippets(None, w, cx);
                    })))
                    .into_any_element()
            }
            "Keyboard shortcuts" => match &self.shortcuts {
                Some(v) => v.clone().into_any_element(),
                None => div().into_any_element(),
            },
            "Workspaces" => match &self.workspaces {
                Some(p) => p.clone().into_any_element(),
                None => div().into_any_element(),
            },
            "Import / Export" => match &self.backup {
                Some(b) => b.clone().into_any_element(),
                None => div().into_any_element(),
            },
            _ => {
                let dir = tail_app::paths::config_dir();
                let themes = tail_app::paths::themes_dir();
                v_flex()
                    .gap_2()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(format!("Tailpane {}", env!("CARGO_PKG_VERSION"))))
                    .child(div().text_sm().text_color(theme.muted_foreground).child("Fast log tail viewer for Windows. Engine: sparse line index (every 64th line offset), shared-access reads, rotation/truncation detection."))
                    .child(row("Settings folder", None, Button::new("open-cfg").small().outline().label(dir.display().to_string()).on_click(move |_, _, cx| cx.open_with_system(&dir)), cx))
                    .child(row("Themes folder", Some("Drop *.json theme files here; they load immediately."), Button::new("open-themes").small().outline().label(themes.display().to_string()).on_click(move |_, _, cx| cx.open_with_system(&themes)), cx))
                    .into_any_element()
            }
        };

        h_flex()
            .size_full()
            .bg(theme.background)
            .child(nav)
            .child(v_flex().id("settings-body").flex_1().min_w_0().h_full().overflow_y_scroll().p_4().gap_2().child(div().text_xl().font_weight(FontWeight::SEMIBOLD).pb_2().child(SECTIONS[self.section])).child(body))
    }
}
