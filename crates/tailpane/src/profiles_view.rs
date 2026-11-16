//! Settings › Profiles: list, open, create, duplicate, rename, delete, and
//! the startup profile.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::profiles::{self, AppState, DEFAULT};

use crate::instance;

enum Edit {
    None,
    Rename(String),
    ConfirmDelete(String),
}

pub struct ProfilesView {
    new_name: Entity<InputState>,
    rename_input: Entity<InputState>,
    edit: Edit,
    message: Option<(SharedString, bool)>,
    _subs: Vec<Subscription>,
}

fn suggest(existing: &[String]) -> String {
    (2..).map(|i| format!("Profile {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap()
}

impl ProfilesView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_name = cx.new(|cx| InputState::new(window, cx).placeholder("New profile name").default_value(suggest(&profiles::list())));
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![
            cx.subscribe_in(&new_name, window, |this, _, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.create(w, cx);
                }
            }),
            cx.subscribe_in(&rename_input, window, |this, _, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_rename(w, cx);
                }
            }),
        ];
        ProfilesView { new_name, rename_input, edit: Edit::None, message: None, _subs: subs }
    }

    fn msg(&mut self, m: impl Into<SharedString>, err: bool, cx: &mut Context<Self>) {
        self.message = Some((m.into(), err));
        cx.notify();
    }

    fn open(&mut self, name: &str, cx: &mut Context<Self>) {
        if instance::is_running(name) {
            instance::hand_off(name, &[]);
            self.msg(format!("\"{name}\" is already open; brought it to the front"), false, cx);
        } else {
            match instance::launch_profile(name) {
                Ok(()) => self.msg(format!("Opening \"{name}\" in a new window…"), false, cx),
                Err(e) => self.msg(format!("Cannot start Tailpane: {e}"), true, cx),
            }
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.new_name.read(cx).value().to_string();
        match profiles::validate_name(&raw) {
            Ok(n) => match profiles::create(&n, None) {
                Ok(()) => {
                    let s = suggest(&profiles::list());
                    self.new_name.update(cx, |st, cx| st.set_value(s, window, cx));
                    self.msg(format!("Created \"{n}\" (empty). Use Open to start it."), false, cx);
                }
                Err(e) => self.msg(format!("Cannot create: {e}"), true, cx),
            },
            Err(e) => self.msg(e, true, cx),
        }
    }

    fn duplicate(&mut self, from: &str, cx: &mut Context<Self>) {
        let list = profiles::list();
        let to = (1..).map(|i| if i == 1 { format!("{from} copy") } else { format!("{from} copy {i}") }).find(|n| !list.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap();
        match profiles::duplicate(from, &to) {
            Ok(()) => self.msg(format!("Created \"{to}\" with the settings and tabs of \"{from}\""), false, cx),
            Err(e) => self.msg(format!("Cannot duplicate: {e}"), true, cx),
        }
    }

    fn start_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.rename_input.update(cx, |s, cx| {
            s.set_value(name.to_string(), window, cx);
            s.focus(window, cx);
        });
        self.edit = Edit::Rename(name.to_string());
        self.message = None;
        cx.notify();
    }

    fn commit_rename(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Edit::Rename(from) = &self.edit else { return };
        let from = from.clone();
        if instance::is_running(&from) {
            return self.msg(format!("Close \"{from}\" before renaming it"), true, cx);
        }
        let raw = self.rename_input.read(cx).value().to_string();
        if raw.trim() == from {
            self.edit = Edit::None;
            cx.notify();
            return;
        }
        match profiles::validate_rename(&from, &raw).map_err(anyhow::Error::msg).and_then(|to| profiles::rename(&from, &to).map(|_| to)) {
            Ok(to) => {
                self.edit = Edit::None;
                self.msg(format!("Renamed \"{from}\" to \"{to}\""), false, cx);
            }
            Err(e) => self.msg(e.to_string(), true, cx),
        }
    }

    fn delete(&mut self, name: &str, cx: &mut Context<Self>) {
        if instance::is_running(name) {
            return self.msg(format!("Close \"{name}\" before deleting it"), true, cx);
        }
        match profiles::delete(name) {
            Ok(()) => {
                self.edit = Edit::None;
                self.msg(format!("Deleted \"{name}\""), false, cx);
            }
            Err(e) => self.msg(format!("Cannot delete: {e}"), true, cx),
        }
    }

    fn set_startup(&mut self, v: Option<String>, cx: &mut Context<Self>) {
        let mut st = AppState::load();
        st.startup_profile = v;
        if let Err(e) = st.save() {
            return self.msg(format!("Cannot save: {e}"), true, cx);
        }
        cx.notify();
    }
}

impl Render for ProfilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let me = tail_app::paths::profile();
        let state = AppState::load();
        let names = profiles::list();
        let mut rows = v_flex().gap_1();
        for (i, name) in names.iter().enumerate() {
            let this_window = *name == me;
            let running = this_window || instance::is_running(name);
            let is_default = name == DEFAULT;
            let startup = state.startup_profile.as_deref() == Some(name.as_str());
            let badge = |text: &'static str, strong: bool| {
                div().px_1p5().rounded(px(4.)).text_xs().when(strong, |d| d.bg(theme.primary.opacity(0.15)).text_color(theme.primary)).when(!strong, |d| d.bg(theme.muted).text_color(theme.muted_foreground)).child(text)
            };
            let editing = matches!(&self.edit, Edit::Rename(n) if n == name);
            let confirming = matches!(&self.edit, Edit::ConfirmDelete(n) if n == name);
            let (n1, n2, n3, n4, n5) = (name.clone(), name.clone(), name.clone(), name.clone(), name.clone());
            let row = h_flex()
                .gap_2()
                .p_2()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(if this_window { theme.primary } else { theme.border })
                .child(gpui_kit::component::Icon::new(if running { IconName::CircleCheck } else { IconName::User }).small().text_color(if running { theme.primary } else { theme.muted_foreground }))
                .when(!editing, |d| d.child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name.clone())))
                .when(editing, |d| d.child(div().w(px(240.)).child(Input::new(&self.rename_input).small())))
                .when(this_window, |d| d.child(badge("this window", true)))
                .when(running && !this_window, |d| d.child(badge("open", false)))
                .when(startup, |d| d.child(badge("startup", false)))
                .child(div().flex_1())
                .when(editing, |d| {
                    d.child(Button::new(("ren-ok", i)).xsmall().primary().label("Save").on_click(cx.listener(|this, _, w, cx| this.commit_rename(w, cx))))
                        .child(Button::new(("ren-cancel", i)).xsmall().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.edit = Edit::None;
                            cx.notify();
                        })))
                })
                .when(confirming, |d| {
                    d.child(div().text_xs().text_color(theme.danger).child("Delete its settings and tabs?"))
                        .child(Button::new(("del-ok", i)).xsmall().danger().label("Delete").on_click(cx.listener(move |this, _, _, cx| this.delete(&n5, cx))))
                        .child(Button::new(("del-cancel", i)).xsmall().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.edit = Edit::None;
                            cx.notify();
                        })))
                })
                .when(!editing && !confirming, |d| {
                    d.when(!this_window, |d| d.child(Button::new(("open", i)).xsmall().outline().label(if running { "Switch to" } else { "Open" }).on_click(cx.listener(move |this, _, _, cx| this.open(&n1, cx)))))
                        .child(Button::new(("dup", i)).xsmall().ghost().icon(IconName::Copy).tooltip("Duplicate (settings and tabs)").on_click(cx.listener(move |this, _, _, cx| this.duplicate(&n2, cx))))
                        .when(!is_default, |d| {
                            d.child(Button::new(("ren", i)).xsmall().ghost().label("Rename").when(running, |b| b.tooltip("Close it first")).on_click(cx.listener(move |this, _, w, cx| {
                                if instance::is_running(&n3) || n3 == tail_app::paths::profile() {
                                    this.msg(format!("Close \"{n3}\" before renaming it"), true, cx);
                                } else {
                                    this.start_rename(&n3, w, cx);
                                }
                            })))
                            .child(Button::new(("del", i)).xsmall().ghost().icon(IconName::Delete).tooltip(if running { "Close it first" } else { "Delete" }).on_click(cx.listener(move |this, _, _, cx| {
                                if instance::is_running(&n4) || n4 == tail_app::paths::profile() {
                                    this.msg(format!("Close \"{n4}\" before deleting it"), true, cx);
                                } else {
                                    this.edit = Edit::ConfirmDelete(n4.clone());
                                    cx.notify();
                                }
                            })))
                        })
                });
            rows = rows.child(row);
        }

        let mut startup = h_flex().gap_1().flex_wrap();
        let mut opts: Vec<(Option<String>, String)> = vec![(None, "Last used".into())];
        opts.extend(names.iter().map(|n| (Some(n.clone()), n.clone())));
        for (i, (v, label)) in opts.into_iter().enumerate() {
            let sel = v == state.startup_profile;
            startup = startup.child(Button::new(("sp", i)).small().when(sel, |b| b.primary()).when(!sel, |b| b.outline()).label(label).on_click(cx.listener(move |this, _, _, cx| this.set_startup(v.clone(), cx))));
        }

        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(theme.muted_foreground).child("Each profile has its own settings, tabs and grid, and runs in its own window. SSH hosts, saved layouts and themes are shared by all profiles."))
            .child(rows)
            .child(h_flex().gap_2().child(div().w(px(280.)).child(Input::new(&self.new_name).small())).child(Button::new("create").small().primary().icon(IconName::Plus).label("Create empty profile").on_click(cx.listener(|this, _, w, cx| this.create(w, cx)))))
            .child(v_flex().gap_1().pt_2().child(div().text_sm().child("Startup profile")).child(div().text_xs().text_color(theme.muted_foreground).child("Opened when no Tailpane window is running. With one running, a new launch shows the profile picker.")).child(startup))
            .child(div().text_xs().text_color(theme.muted_foreground).child("Command line: tailpane.exe --profile NAME [files…] opens a profile directly."))
            .when_some(self.message.clone(), |d, (m, err)| d.child(div().text_sm().text_color(if err { theme.danger } else { theme.foreground }).child(m)))
    }
}
