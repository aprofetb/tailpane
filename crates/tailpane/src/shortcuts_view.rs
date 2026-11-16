//! Settings › Keyboard shortcuts: every action with its keys; change, add,
//! remove or reset them. Changes apply immediately.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::actions::{self, COMMANDS, GROUPS, command, contexts_overlap, effective, key_caps, shortcut_text};
use crate::live::{UiConfig, update_settings};

/// After the first key, a second one within this time makes a chord
/// (e.g. Ctrl+K then W).
const CHORD_WAIT: Duration = Duration::from_millis(1000);

struct Recording {
    id: &'static str,
    /// Add another shortcut instead of replacing the existing ones.
    add: bool,
    first: Option<String>,
    _intercept: Subscription,
    _chord_timer: Option<Task<()>>,
}

pub struct ShortcutsView {
    search: Entity<InputState>,
    changed_only: bool,
    recording: Option<Recording>,
    message: Option<(SharedString, bool)>,
    _subs: Vec<Subscription>,
}

impl ShortcutsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts"));
        let subs = vec![
            cx.subscribe_in(&search, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            // Shortcuts may change elsewhere (import, another section).
            cx.observe_global::<UiConfig>(|_, cx| cx.notify()),
        ];
        ShortcutsView { search, changed_only: false, recording: None, message: None, _subs: subs }
    }

    fn start(&mut self, id: &'static str, add: bool, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        // Runs before key bindings: the keys being recorded do nothing else.
        let intercept = cx.intercept_keystrokes(move |ev, _window, cx| {
            let ks = ev.keystroke.clone();
            if me.update(cx, |v, cx| v.on_key(&ks, cx)).is_ok() {
                cx.stop_propagation();
            }
        });
        self.recording = Some(Recording { id, add, first: None, _intercept: intercept, _chord_timer: None });
        self.message = None;
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        cx.notify();
    }

    fn on_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let Some(rec) = self.recording.as_mut() else { return };
        if k.is_modifier_key() {
            return; // wait for the actual key
        }
        let plain = !k.modifiers.modified();
        // Keep-awake tools press F13–F24 (often F15) in the background; a
        // shortcut needs a modifier to use those keys.
        if plain && k.key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (13..=24).contains(&n)) {
            return;
        }
        if plain && k.key == "escape" && rec.first.is_none() {
            return self.cancel(cx);
        }
        if plain && (k.key == "backspace" || k.key == "delete") && rec.first.is_none() {
            let id = rec.id;
            self.recording = None;
            return self.set(id, Vec::new(), &[], cx);
        }
        let stroke = k.unparse(cx.platform_info().os);
        match rec.first.take() {
            Some(first) => {
                let binding = format!("{first} {stroke}");
                self.commit(binding, cx);
            }
            None => {
                rec.first = Some(stroke.clone());
                rec._chord_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(CHORD_WAIT).await;
                    let _ = this.update(cx, |v, cx| {
                        if let Some(first) = v.recording.as_mut().and_then(|r| r.first.take()) {
                            v.commit(first, cx);
                        }
                    });
                }));
                cx.notify();
            }
        }
    }

    /// Assigns the recorded keys; other actions that used them lose them.
    fn commit(&mut self, binding: String, cx: &mut Context<Self>) {
        let Some(rec) = self.recording.take() else { return };
        let Some(me) = command(rec.id) else { return };
        let mut mine = if rec.add { effective(rec.id, cx) } else { Vec::new() };
        if !mine.contains(&binding) {
            mine.push(binding.clone());
        }
        let taken: Vec<&'static str> = COMMANDS.iter().filter(|c| c.id != rec.id && contexts_overlap(c.context, me.context) && effective(c.id, cx).contains(&binding)).map(|c| c.id).collect();
        self.set(rec.id, mine, &taken, cx);
        if !taken.is_empty() {
            let names: Vec<&str> = taken.iter().filter_map(|id| command(id)).map(|c| c.label).collect();
            self.message = Some((format!("{} now runs \"{}\"; it was removed from {}.", shortcut_text(&binding), me.label, names.join(", ")).into(), false));
        }
        cx.notify();
    }

    /// Saves `keys` for `id`, removes `binding`s of the `taken` commands,
    /// and rebinds. Entries equal to the defaults are dropped, so "Changed
    /// only" shows real changes.
    fn set(&mut self, id: &'static str, keys: Vec<String>, taken: &[&'static str], cx: &mut Context<Self>) {
        let mut map: BTreeMap<String, Vec<String>> = cx.global::<UiConfig>().settings.keybindings.clone();
        let new_key = keys.last().cloned();
        let put = |map: &mut BTreeMap<String, Vec<String>>, id: &str, v: Vec<String>| {
            let defaults: Vec<String> = command(id).map(|c| c.defaults.iter().map(|s| s.to_string()).collect()).unwrap_or_default();
            if v == defaults {
                map.remove(id);
            } else {
                map.insert(id.to_string(), v);
            }
        };
        for other in taken {
            let left: Vec<String> = effective(other, cx).into_iter().filter(|k| Some(k) != new_key.as_ref()).collect();
            put(&mut map, other, left);
        }
        put(&mut map, id, keys);
        update_settings(cx, |s| s.keybindings = map);
        actions::apply(cx);
        cx.notify();
    }

    fn reset(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let mut map = cx.global::<UiConfig>().settings.keybindings.clone();
        map.remove(id);
        update_settings(cx, |s| s.keybindings = map);
        actions::apply(cx);
        self.message = None;
        cx.notify();
    }

    fn reset_all(&mut self, cx: &mut Context<Self>) {
        update_settings(cx, |s| s.keybindings.clear());
        actions::apply(cx);
        self.recording = None;
        self.message = Some(("All shortcuts are back to their defaults.".into(), false));
        cx.notify();
    }
}

/// Key caps for one shortcut ("Ctrl" "K" then "W").
fn caps_element(binding: &str, theme: &gpui_kit::component::Theme) -> impl IntoElement {
    let mut row = h_flex().gap_1().items_center();
    for (i, stroke) in key_caps(binding).into_iter().enumerate() {
        if i > 0 {
            row = row.child(div().px_0p5().text_xs().text_color(theme.muted_foreground).child("then"));
        }
        for cap in stroke {
            row = row.child(div().px_1p5().py_0p5().min_w(px(22.)).flex().justify_center().rounded(px(4.)).border_1().border_color(theme.border).bg(theme.muted).text_xs().child(cap));
        }
    }
    row
}

impl Render for ShortcutsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.search.read(cx).value().to_lowercase();
        let changed: BTreeMap<String, Vec<String>> = cx.global::<UiConfig>().settings.keybindings.clone();
        let recording = self.recording.as_ref().map(|r| (r.id, r.first.clone()));

        let mut groups = v_flex().w_full().gap_4();
        let mut shown_any = false;
        for group in GROUPS {
            let mut rows = v_flex().w_full();
            let mut count = 0;
            for (i, c) in COMMANDS.iter().enumerate().filter(|(_, c)| c.group == *group) {
                let keys = effective(c.id, cx);
                let is_changed = changed.contains_key(c.id);
                if self.changed_only && !is_changed {
                    continue;
                }
                if !query.is_empty() {
                    let hay = format!("{} {} {}", c.label, c.group, keys.iter().map(|k| shortcut_text(k)).collect::<Vec<_>>().join(" ")).to_lowercase();
                    if !hay.contains(&query) {
                        continue;
                    }
                }
                count += 1;
                let id = c.id;
                let is_recording = recording.as_ref().is_some_and(|(r, _)| *r == id);
                let keys_el: AnyElement = if is_recording {
                    let first = recording.as_ref().and_then(|(_, f)| f.clone());
                    h_flex()
                        .gap_2()
                        .items_center()
                        .px_2()
                        .py_0p5()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.primary)
                        .when_some(first.clone(), |d, f| d.child(caps_element(&f, &theme)).child(div().text_xs().text_color(theme.muted_foreground).child("… another key for a chord")))
                        .when(first.is_none(), |d| d.child(div().text_xs().text_color(theme.primary).child("Press keys  ·  Esc cancels  ·  Backspace removes")))
                        .into_any_element()
                } else if keys.is_empty() {
                    div().text_sm().text_color(theme.muted_foreground).child("None").into_any_element()
                } else {
                    let mut r = h_flex().gap_2().items_center().flex_wrap().justify_end();
                    for (j, k) in keys.iter().enumerate() {
                        if j > 0 {
                            r = r.child(div().text_xs().text_color(theme.muted_foreground).child("or"));
                        }
                        r = r.child(caps_element(k, &theme));
                    }
                    r.into_any_element()
                };
                let row = h_flex()
                    .w_full()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .items_center()
                    .when(count > 1, |d| d.border_t_1().border_color(theme.border))
                    .child(div().flex_1().min_w_0().text_sm().child(c.label).when(c.context.is_some(), |d| d))
                    .when(is_changed, |d| d.child(div().px_1p5().rounded(px(4.)).text_xs().bg(theme.primary.opacity(0.15)).text_color(theme.primary).child("changed")))
                    .child(keys_el)
                    .when(is_recording, |d| d.child(Button::new(("sc-cancel", i)).xsmall().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))))
                    .when(!is_recording, |d| {
                        d.child(Button::new(("sc-edit", i)).xsmall().ghost().icon(Icon::empty().path("icons/pencil.svg")).tooltip("Change (replaces the shortcuts)").on_click(cx.listener(move |this, _, _, cx| this.start(id, false, cx))))
                            .child(Button::new(("sc-add", i)).xsmall().ghost().icon(IconName::Plus).tooltip("Add another shortcut").on_click(cx.listener(move |this, _, _, cx| this.start(id, true, cx))))
                            .child(Button::new(("sc-reset", i)).xsmall().ghost().icon(Icon::empty().path("icons/rotate-ccw.svg")).tooltip("Reset to default").disabled(!is_changed).on_click(cx.listener(move |this, _, _, cx| this.reset(id, cx))))
                    });
                rows = rows.child(row);
            }
            if count > 0 {
                shown_any = true;
                groups = groups.child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(*group))
                        .child(div().w_full().rounded(px(8.)).border_1().border_color(theme.border).child(rows)),
                );
            }
        }
        let any_changed = !changed.is_empty();

        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(div().text_sm().text_color(theme.muted_foreground).child("Choose the keys for the actions you use most. Shortcuts in \"Log view\" work while a log pane has the focus."))
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .items_center()
                    .child(div().w(px(320.)).child(Input::new(&self.search).small().prefix(Icon::new(IconName::Search).xsmall()).cleanable(true)))
                    .child(Checkbox::new("sc-changed").label("Changed only").checked(self.changed_only).on_change(cx.listener(|this, v: &bool, _, cx| {
                        this.changed_only = *v;
                        cx.notify();
                    })))
                    .child(div().flex_1())
                    .child(Button::new("sc-reset-all").small().ghost().label("Reset all shortcuts").disabled(!any_changed).on_click(cx.listener(|this, _, _, cx| this.reset_all(cx)))),
            )
            .when_some(self.message.clone(), |d, (m, err)| d.child(div().text_sm().text_color(if err { theme.danger } else { theme.foreground }).child(m)))
            .child(groups)
            .when(!shown_any, |d| d.child(div().text_sm().text_color(theme.muted_foreground).child(if self.changed_only { "No changed shortcuts." } else { "No shortcuts match." })))
    }
}
