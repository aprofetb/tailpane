//! Settings › Workspaces: list, switch, open, create, duplicate, rename,
//! delete, colour, and the startup workspace.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::workspaces::{self, AppState, DEFAULT};

use crate::app::{TailApp, parse_hex};
use crate::instance;

enum Edit {
    None,
    Rename(String),
    ConfirmDelete(String),
}

pub struct WorkspacesView {
    app: WeakEntity<TailApp>,
    /// Cached so redraws (e.g. typing a name) do no disk or kernel calls.
    names: Vec<String>,
    running: Vec<bool>,
    accents: Vec<Option<String>>,
    state: AppState,
    new_name: Entity<InputState>,
    rename_input: Entity<InputState>,
    edit: Edit,
    message: Option<(SharedString, bool)>,
    _subs: Vec<Subscription>,
    _poll: Task<()>,
}

impl WorkspacesView {
    pub fn new(app: WeakEntity<TailApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let new_name = cx.new(|cx| InputState::new(window, cx).placeholder("New workspace name").default_value(workspaces::suggest_name(&workspaces::list())));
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
        // Other windows open and close on their own; recheck now and then.
        let poll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            if this.update(cx, |this, cx| this.refresh_running(cx)).is_err() {
                break;
            }
        });
        let mut v = WorkspacesView { app, names: vec![], running: vec![], accents: vec![], state: AppState::default(), new_name, rename_input, edit: Edit::None, message: None, _subs: subs, _poll: poll };
        v.refresh(cx);
        v
    }

    /// Re-reads the list, colours and app state (after a change).
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.names = workspaces::list();
        self.state = AppState::load();
        self.running = self.names.iter().map(|n| instance::is_running(n)).collect();
        self.accents = self.names.iter().map(|n| workspaces::accent(n)).collect();
        cx.notify();
    }

    fn refresh_running(&mut self, cx: &mut Context<Self>) {
        let now: Vec<bool> = self.names.iter().map(|n| instance::is_running(n)).collect();
        if now != self.running {
            self.running = now;
            cx.notify();
        }
    }

    fn msg(&mut self, m: impl Into<SharedString>, err: bool, cx: &mut Context<Self>) {
        self.message = Some((m.into(), err));
        self.refresh(cx);
    }

    fn switch_here(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.to_string();
        let _ = self.app.update(cx, |a, cx| a.switch_workspace(&name, window, cx));
    }

    fn open_window(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let running = instance::is_running(name);
        let n = name.to_string();
        let _ = self.app.update(cx, |a, cx| a.open_workspace_window(&n, window, cx));
        self.msg(if running { format!("\"{name}\" is already open; brought it to the front") } else { format!("Opening \"{name}\" in a new window…") }, false, cx);
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.new_name.read(cx).value().to_string();
        match workspaces::validate_name(&raw) {
            Ok(n) => match workspaces::create(&n) {
                Ok(()) => {
                    let s = workspaces::suggest_name(&workspaces::list());
                    self.new_name.update(cx, |st, cx| st.set_value(s, window, cx));
                    self.msg(format!("Created \"{n}\" (empty). Use Switch here or Open to show it."), false, cx);
                }
                Err(e) => self.msg(format!("Cannot create: {e}"), true, cx),
            },
            Err(e) => self.msg(e, true, cx),
        }
    }

    fn duplicate(&mut self, from: &str, cx: &mut Context<Self>) {
        let to = workspaces::duplicate_name(from);
        // This window's latest changes go into the copy too.
        if from == tail_app::paths::workspace() {
            let _ = self.app.update(cx, |a, cx| a.schedule_save(cx));
            let _ = self.app.update(cx, |a, _| a.save_workspace_now());
        }
        match workspaces::duplicate(from, &to) {
            Ok(()) => self.msg(format!("Created \"{to}\" with the tabs and grid of \"{from}\""), false, cx),
            Err(e) => self.msg(format!("Cannot duplicate: {e}"), true, cx),
        }
    }

    fn set_accent(&mut self, name: &str, accent: Option<String>, cx: &mut Context<Self>) {
        if let Err(e) = workspaces::set_accent(name, accent) {
            return self.msg(format!("Cannot save: {e}"), true, cx);
        }
        if name == tail_app::paths::workspace() {
            let _ = self.app.update(cx, |a, cx| a.reload_accent(cx));
        }
        self.refresh(cx);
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

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Edit::Rename(from) = &self.edit else { return };
        let from = from.clone();
        let raw = self.rename_input.read(cx).value().to_string();
        if raw.trim() == from {
            self.edit = Edit::None;
            cx.notify();
            return;
        }
        let to = match workspaces::validate_rename(&from, &raw) {
            Ok(t) => t,
            Err(e) => return self.msg(e, true, cx),
        };
        // This window's workspace: it reopens under the new name.
        if from == tail_app::paths::workspace() {
            self.edit = Edit::None;
            let _ = self.app.update(cx, |a, cx| a.rename_workspace(&to, window, cx));
            return;
        }
        if instance::is_running(&from) {
            return self.msg(format!("\"{from}\" is open in another window; close it or rename it there"), true, cx);
        }
        match workspaces::rename(&from, &to) {
            Ok(()) => {
                self.edit = Edit::None;
                self.msg(format!("Renamed \"{from}\" to \"{to}\""), false, cx);
            }
            Err(e) => self.msg(e.to_string(), true, cx),
        }
    }

    fn delete(&mut self, name: &str, cx: &mut Context<Self>) {
        if instance::is_running(name) || name == tail_app::paths::workspace() {
            return self.msg(format!("Close \"{name}\" before deleting it"), true, cx);
        }
        match workspaces::delete(name) {
            Ok(()) => {
                self.edit = Edit::None;
                self.msg(format!("Deleted \"{name}\""), false, cx);
            }
            Err(e) => self.msg(format!("Cannot delete: {e}"), true, cx),
        }
    }

    fn set_startup(&mut self, v: Option<String>, cx: &mut Context<Self>) {
        let mut st = AppState::load();
        st.startup_workspace = v;
        if let Err(e) = st.save() {
            return self.msg(format!("Cannot save: {e}"), true, cx);
        }
        self.refresh(cx);
    }
}

impl Render for WorkspacesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let me = tail_app::paths::workspace();
        let state = self.state.clone();
        let names = self.names.clone();
        let weak = cx.entity().downgrade();
        let mut rows = v_flex().w_full().gap_1();
        for (i, name) in names.iter().enumerate() {
            let this_window = *name == me;
            let running = this_window || self.running.get(i).copied().unwrap_or(false);
            let is_default = name == DEFAULT;
            let startup = state.startup_workspace.as_deref() == Some(name.as_str());
            let accent = self.accents.get(i).cloned().flatten().as_deref().and_then(parse_hex);
            let badge = |text: &'static str, strong: bool| {
                div().px_1p5().rounded(px(4.)).text_xs().when(strong, |d| d.bg(theme.primary.opacity(0.15)).text_color(theme.primary)).when(!strong, |d| d.bg(theme.muted).text_color(theme.muted_foreground)).child(text)
            };
            let editing = matches!(&self.edit, Edit::Rename(n) if n == name);
            let confirming = matches!(&self.edit, Edit::ConfirmDelete(n) if n == name);
            let (n1, n2, n3, n4, n5, n6) = (name.clone(), name.clone(), name.clone(), name.clone(), name.clone(), name.clone());
            let colour_menu = {
                let weak = weak.clone();
                let n = name.clone();
                Button::new(("colour", i)).xsmall().ghost().icon(IconName::Palette).tooltip("Colour of this workspace's window").dropdown_menu(move |menu, _, _| {
                    let mut m = menu;
                    let (w0, n0) = (weak.clone(), n.clone());
                    m = m.item(PopupMenuItem::new("None").on_click(move |_, _, cx| {
                        let _ = w0.update(cx, |v, cx| v.set_accent(&n0, None, cx));
                    }));
                    for (label, hex) in workspaces::ACCENTS {
                        let (w, nn) = (weak.clone(), n.clone());
                        m = m.item(PopupMenuItem::new(*label).on_click(move |_, _, cx| {
                            let _ = w.update(cx, |v, cx| v.set_accent(&nn, Some(hex.to_string()), cx));
                        }));
                    }
                    m
                })
            };
            let row = h_flex()
                .w_full()
                .flex_wrap()
                .gap_2()
                .p_2()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(if this_window { theme.primary } else { theme.border })
                .child(div().size(px(10.)).rounded_full().bg(accent.unwrap_or(theme.muted_foreground.opacity(0.35))))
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
                    d.child(div().text_xs().text_color(theme.danger).child("Delete its tabs and grid?"))
                        .child(Button::new(("del-ok", i)).xsmall().danger().label("Delete").on_click(cx.listener(move |this, _, _, cx| this.delete(&n5, cx))))
                        .child(Button::new(("del-cancel", i)).xsmall().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.edit = Edit::None;
                            cx.notify();
                        })))
                })
                .when(!editing && !confirming, |d| {
                    d.when(!this_window && !running, |d| d.child(Button::new(("here", i)).xsmall().outline().label("Switch here").tooltip("Show it in this window instead").on_click(cx.listener(move |this, _, w, cx| this.switch_here(&n6, w, cx)))))
                        .when(!this_window, |d| d.child(Button::new(("open", i)).xsmall().outline().label(if running { "Bring to front" } else { "Open in new window" }).on_click(cx.listener(move |this, _, w, cx| this.open_window(&n1, w, cx)))))
                        .child(colour_menu)
                        .child(Button::new(("dup", i)).xsmall().ghost().icon(IconName::Copy).tooltip("Duplicate (tabs, grid, colour)").on_click(cx.listener(move |this, _, _, cx| this.duplicate(&n2, cx))))
                        .when(!is_default, |d| {
                            d.child(Button::new(("ren", i)).xsmall().ghost().label("Rename").on_click(cx.listener(move |this, _, w, cx| {
                                if instance::is_running(&n3) && n3 != tail_app::paths::workspace() {
                                    this.msg(format!("\"{n3}\" is open in another window; close it or rename it there"), true, cx);
                                } else {
                                    this.start_rename(&n3, w, cx);
                                }
                            })))
                            .child(Button::new(("del", i)).xsmall().ghost().icon(IconName::Delete).tooltip(if running { "Close it first" } else { "Delete" }).on_click(cx.listener(move |this, _, _, cx| {
                                if instance::is_running(&n4) || n4 == tail_app::paths::workspace() {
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
            let sel = v == state.startup_workspace;
            startup = startup.child(Button::new(("sp", i)).small().when(sel, |b| b.primary()).when(!sel, |b| b.outline()).label(label).on_click(cx.listener(move |this, _, _, cx| this.set_startup(v.clone(), cx))));
        }

        // Width-bound so long text wraps instead of pushing the buttons out of view.
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(div().w_full().text_sm().text_color(theme.muted_foreground).child("A workspace is a set of tabs and a grid (with floating copies and PiP windows), saved automatically. Each open workspace has its own window, so you can keep e.g. Test and Prod side by side. Settings, SSH hosts and themes are shared. The workspace menu in the title bar does the same things."))
            .child(rows)
            .child(h_flex().gap_2().child(div().w(px(280.)).child(Input::new(&self.new_name).small())).child(Button::new("create").small().primary().icon(IconName::Plus).label("Create empty workspace").on_click(cx.listener(|this, _, w, cx| this.create(w, cx)))))
            .child(v_flex().gap_1().pt_2().child(div().text_sm().child("Startup workspace")).child(div().text_xs().text_color(theme.muted_foreground).child("Opened when no Tailpane window is running. With one running, a new launch asks which workspace to open.")).child(startup))
            .child(div().text_xs().text_color(theme.muted_foreground).child("Command line: tailpane.exe --workspace NAME [files…] opens a workspace directly."))
            .when_some(self.message.clone(), |d, (m, err)| d.child(div().text_sm().text_color(if err { theme.danger } else { theme.foreground }).child(m)))
    }
}
