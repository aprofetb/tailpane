//! Theme editor: start from any theme, change colours with a live preview
//! of the whole app, save as a theme file in the themes folder.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, Theme, ThemeConfig, ThemeRegistry, ThemeSet, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::live::{UiConfig, update_settings};

type Get = fn(&Theme) -> Hsla;

/// Editable colours: (group, JSON key, label, current value).
const TOKENS: &[(&str, &str, &str, Get)] = &[
    ("Window", "background", "Background", |t| t.background),
    ("Window", "foreground", "Text", |t| t.foreground),
    ("Window", "border", "Borders", |t| t.border),
    ("Window", "muted.background", "Muted background", |t| t.muted),
    ("Window", "muted.foreground", "Muted text", |t| t.muted_foreground),
    ("Window", "title_bar.background", "Title bar", |t| t.title_bar),
    ("Window", "status_bar.background", "Status bar", |t| t.status_bar),
    ("Accent", "primary.background", "Accent", |t| t.primary),
    ("Accent", "primary.foreground", "Text on accent", |t| t.primary_foreground),
    ("Accent", "selection.background", "Selection", |t| t.selection),
    ("Accent", "ring", "Focus ring", |t| t.ring),
    ("Accent", "drag.border", "Drop outline", |t| t.drag_border),
    ("Accent", "drop_target.background", "Drop area", |t| t.drop_target),
    ("Tabs", "tab_bar.background", "Tab strip", |t| t.tab_bar),
    ("Tabs", "tab.background", "Tab", |t| t.tab),
    ("Tabs", "tab.active.background", "Active tab", |t| t.tab_active),
    ("Tabs", "tab.foreground", "Tab text", |t| t.tab_foreground),
    ("Tabs", "tab.active.foreground", "Active tab text", |t| t.tab_active_foreground),
    ("Tabs", "sidebar.background", "Vertical tab list", |t| t.sidebar),
    ("Controls", "popover.background", "Menus and dialogs", |t| t.popover),
    ("Controls", "input.border", "Input border", |t| t.input),
    ("Controls", "list.hover.background", "Hover", |t| t.list_hover),
    ("Controls", "scrollbar.thumb.background", "Scrollbar", |t| t.scrollbar_thumb),
    ("Log colours", "base.red", "Error (red)", |t| t.red),
    ("Log colours", "base.yellow", "Warning (yellow)", |t| t.yellow),
    ("Log colours", "base.blue", "Info (blue)", |t| t.blue),
    ("Log colours", "base.green", "Success (green)", |t| t.green),
    ("Log colours", "base.cyan", "Accent 2 (cyan)", |t| t.cyan),
    ("Log colours", "base.magenta", "Accent 1 (magenta)", |t| t.magenta),
];

pub fn to_hex(c: Hsla) -> String {
    let r = Rgba::from(c);
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if r.a >= 0.999 { format!("#{:02x}{:02x}{:02x}", b(r.r), b(r.g), b(r.b)) } else { format!("#{:02x}{:02x}{:02x}{:02x}", b(r.r), b(r.g), b(r.b), b(r.a)) }
}

/// Themes saved as files in the themes folder: (theme name, file).
pub fn user_theme_files() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(tail_app::paths::themes_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "json")
                && let Ok(bytes) = std::fs::read(&p)
                && let Ok(set) = serde_json::from_slice::<ThemeSet>(&bytes)
            {
                for t in set.themes {
                    v.push((t.name.to_string(), p.clone()));
                }
            }
        }
    }
    v.sort_by_key(|x| x.0.to_lowercase());
    v
}

pub struct ThemeEditor {
    base: String,
    base_cfg: Option<Rc<ThemeConfig>>,
    name: Entity<InputState>,
    pickers: Vec<Entity<ColorPickerState>>,
    values: HashMap<&'static str, Hsla>,
    /// Keys changed since the base was loaded.
    changed: std::collections::HashSet<&'static str>,
    message: Option<(SharedString, bool)>,
    _subs: Vec<Subscription>,
}

impl ThemeEditor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name for the new theme"));
        let mut pickers = Vec::new();
        let mut subs = Vec::new();
        for (i, _) in TOKENS.iter().enumerate() {
            let st = cx.new(|cx| ColorPickerState::new(window, cx));
            subs.push(cx.subscribe_in(&st, window, move |this, _, ev: &ColorPickerEvent, _, cx| {
                let ColorPickerEvent::Change(Some(c)) = ev else { return };
                let key = TOKENS[i].1;
                if this.values.get(key) != Some(c) {
                    this.values.insert(key, *c);
                    this.changed.insert(key);
                    this.preview(cx);
                }
            }));
            pickers.push(st);
        }
        let current = cx.theme().theme_name().to_string();
        let mut e = ThemeEditor { base: String::new(), base_cfg: None, name, pickers, values: HashMap::new(), changed: Default::default(), message: None, _subs: subs };
        e.load_base(&current, window, cx);
        e
    }

    /// Starts editing from `base`: applies it and copies its colours.
    fn load_base(&mut self, base: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = ThemeRegistry::global(cx).themes().get(&SharedString::from(base.to_string())).cloned() else { return };
        Theme::update(cx, |t| t.apply_config(&cfg));
        self.base = base.to_string();
        self.base_cfg = Some(cfg);
        self.changed.clear();
        let theme = cx.theme().clone();
        for (i, (_, key, _, get)) in TOKENS.iter().enumerate() {
            let c = get(&theme);
            self.values.insert(key, c);
            self.pickers[i].update(cx, |p, cx| p.set_value(c, window, cx));
        }
        let is_user = user_theme_files().iter().any(|(n, _)| n == base);
        let suggestion = if is_user { base.to_string() } else { format!("{base} (custom)").replace("Tailpane ", "My ") };
        self.name.update(cx, |s, cx| s.set_value(suggestion, window, cx));
        self.message = None;
        cx.notify();
    }

    /// The edited theme as a config named `name`.
    fn build(&self, name: &str) -> Option<ThemeConfig> {
        let base = self.base_cfg.as_ref()?;
        let mut v = serde_json::to_value(&**base).ok()?;
        v["name"] = serde_json::Value::String(name.to_string());
        v["is_default"] = serde_json::Value::Bool(false);
        if !v["colors"].is_object() {
            v["colors"] = serde_json::json!({});
        }
        // Write every token so the theme does not depend on the base later.
        for (_, key, _, _) in TOKENS {
            if let Some(c) = self.values.get(key) {
                v["colors"][*key] = serde_json::Value::String(to_hex(*c));
            }
        }
        // Hover/pressed shades of the accent (buttons, selected items).
        if let Some(a) = self.values.get("primary.background") {
            let dark = base.mode.is_dark();
            let shade = |d: f32| {
                let mut c = *a;
                c.l = (c.l + if dark { d } else { -d }).clamp(0.0, 1.0);
                to_hex(c)
            };
            v["colors"]["primary.hover.background"] = serde_json::Value::String(shade(0.06));
            v["colors"]["primary.active.background"] = serde_json::Value::String(shade(0.12));
            v["colors"]["list.active.border"] = serde_json::Value::String(to_hex(*a));
        }
        serde_json::from_value(v).ok()
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        if let Some(cfg) = self.build("Tailpane preview") {
            let cfg = Rc::new(cfg);
            Theme::update(cx, |t| t.apply_config(&cfg));
        }
        self.message = Some(("Previewing — save to keep these colours".into(), false));
        cx.notify();
    }

    /// Puts back the theme chosen in settings (discarding the preview).
    pub fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setting = cx.global::<UiConfig>().settings.theme.clone();
        crate::theme::apply(&setting, Some(window), cx);
        let base = self.base.clone();
        let current = cx.theme().theme_name().to_string();
        let _ = base;
        self.load_base(&current, window, cx);
        self.message = Some(("Preview discarded".into(), false));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let builtin = [crate::theme::LIGHT, crate::theme::DARK, crate::theme::DIM, "Default Light", "Default Dark", "Tailpane preview"];
        if name.is_empty() {
            self.message = Some(("Enter a name".into(), true));
            cx.notify();
            return;
        }
        if builtin.iter().any(|b| b.eq_ignore_ascii_case(&name)) {
            self.message = Some((format!("\"{name}\" is a built-in theme; choose another name").into(), true));
            cx.notify();
            return;
        }
        let Some(cfg) = self.build(&name) else { return };
        let mut set = ThemeSet::default();
        set.name = name.clone().into();
        set.themes = vec![cfg];
        let existing = user_theme_files().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(&name)).map(|x| x.1);
        let dir = tail_app::paths::themes_dir();
        let path = existing.unwrap_or_else(|| dir.join(format!("{}.json", tail_app::store::safe_file_stem(&name))));
        let json = match serde_json::to_string_pretty(&set) {
            Ok(j) => j,
            Err(e) => {
                self.message = Some((format!("Cannot save: {e}").into(), true));
                cx.notify();
                return;
            }
        };
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &json)) {
            self.message = Some((format!("Cannot save: {e}").into(), true));
            cx.notify();
            return;
        }
        // Make a new name available at once (the folder watcher reloads too).
        let _ = ThemeRegistry::global_mut(cx).load_themes_from_str(&json);
        update_settings(cx, |s| s.theme = name.clone());
        self.base = name.clone();
        self.changed.clear();
        self.message = Some((format!("Saved \"{name}\" to {} and selected it", path.display()).into(), false));
        cx.notify();
    }

    fn delete(&mut self, path: PathBuf, name: String, window: &mut Window, cx: &mut Context<Self>) {
        match std::fs::remove_file(&path) {
            Ok(()) => {
                if cx.global::<UiConfig>().settings.theme == name {
                    update_settings(cx, |s| s.theme = "system".into());
                }
                crate::theme::apply(&cx.global::<UiConfig>().settings.theme.clone(), Some(window), cx);
                let current = cx.theme().theme_name().to_string();
                self.load_base(&current, window, cx);
                self.message = Some((format!("Deleted \"{name}\"").into(), false));
            }
            Err(e) => self.message = Some((format!("Cannot delete: {e}").into(), true)),
        }
        cx.notify();
    }
}

impl Render for ThemeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let users = user_theme_files();
        let mut bases: Vec<String> = ThemeRegistry::global(cx).sorted_themes().iter().map(|t| t.name.to_string()).filter(|n| n != "Tailpane preview").collect();
        bases.sort_by_key(|n| (!n.starts_with("Tailpane"), n.to_lowercase()));

        let mut base_row = h_flex().gap_1().flex_wrap();
        for (i, b) in bases.iter().enumerate() {
            let sel = *b == self.base;
            let name = b.clone();
            base_row = base_row.child(Button::new(("tbase", i)).small().when(sel, |x| x.primary()).when(!sel, |x| x.outline()).label(b.replace("Tailpane ", "")).on_click(cx.listener(move |this, _, w, cx| this.load_base(&name, w, cx))));
        }

        // Colour grid, grouped.
        let mut groups: Vec<AnyElement> = Vec::new();
        let mut last = "";
        let mut grid = h_flex().flex_wrap().gap_2();
        for (i, (group, key, label, _)) in TOKENS.iter().enumerate() {
            if *group != last {
                if !last.is_empty() {
                    groups.push(std::mem::replace(&mut grid, h_flex().flex_wrap().gap_2()).into_any_element());
                }
                groups.push(div().pt_2().text_xs().text_color(theme.muted_foreground).child(group.to_uppercase()).into_any_element());
                last = group;
            }
            let hex = self.values.get(key).map(|c| to_hex(*c)).unwrap_or_default();
            let changed = self.changed.contains(key);
            grid = grid.child(
                h_flex()
                    .w(px(250.))
                    .gap_2()
                    .p_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if changed { theme.primary } else { theme.border })
                    .child(ColorPicker::new(&self.pickers[i]).small())
                    .child(v_flex().min_w_0().child(div().text_sm().truncate().child(*label)).child(div().text_xs().font_family("Cascadia Mono").text_color(theme.muted_foreground).child(hex))),
            );
        }
        groups.push(grid.into_any_element());

        // Sample of log colours on the current background.
        let sample = v_flex()
            .p_2()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .font_family("Cascadia Mono")
            .text_sm()
            .child(h_flex().child(div().w(px(28.)).text_color(theme.muted_foreground).child("12")).child(div().text_color(theme.foreground).child("10:00:01 [")).child(div().text_color(theme.red).child("ERROR")).child(div().text_color(theme.foreground).child("] connection refused")))
            .child(h_flex().child(div().w(px(28.)).text_color(theme.muted_foreground).child("13")).child(div().text_color(theme.foreground).child("10:00:02 [")).child(div().text_color(theme.yellow).child("WARN")).child(div().text_color(theme.foreground).child("] retrying in 5s")))
            .child(h_flex().child(div().w(px(28.)).text_color(theme.muted_foreground).child("14")).child(div().text_color(theme.foreground).child("10:00:07 [")).child(div().text_color(theme.blue).child("INFO")).child(div().text_color(theme.foreground).child("] connected")))
            .child(h_flex().bg(theme.selection).child(div().w(px(28.)).text_color(theme.muted_foreground).child("15")).child(div().text_color(theme.foreground).child("10:00:08 [")).child(div().text_color(theme.muted_foreground).child("DEBUG")).child(div().text_color(theme.foreground).child("] selected line")));

        let editing_user = users.iter().find(|(n, _)| *n == self.base).cloned();
        v_flex()
            .gap_2()
            .child(div().text_sm().text_color(theme.muted_foreground).child("Pick a theme to start from, change colours (the whole window previews them), then save under a name. Saved themes are JSON files in the themes folder and appear in Appearance › Theme."))
            .child(v_flex().gap_1().child(div().text_xs().text_color(theme.muted_foreground).child("START FROM")).child(base_row))
            .children(groups)
            .child(div().pt_2().text_xs().text_color(theme.muted_foreground).child("SAMPLE"))
            .child(sample)
            .child(
                h_flex()
                    .pt_3()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(280.)).child(Input::new(&self.name).small()))
                    .child(Button::new("theme-save").primary().small().icon(IconName::Check).label("Save theme").on_click(cx.listener(|this, _, _, cx| this.save(cx))))
                    .child(Button::new("theme-discard").small().outline().label("Discard preview").on_click(cx.listener(|this, _, w, cx| this.discard(w, cx))))
                    .when_some(editing_user, |d, (name, path)| {
                        d.child(Button::new("theme-delete").small().danger().icon(IconName::Delete).label("Delete this theme").on_click(cx.listener(move |this, _, w, cx| this.delete(path.clone(), name.clone(), w, cx))))
                    }),
            )
            .when_some(self.message.clone(), |d, (m, err)| d.child(div().text_sm().text_color(if err { theme.danger } else { theme.muted_foreground }).child(m)))
    }
}
