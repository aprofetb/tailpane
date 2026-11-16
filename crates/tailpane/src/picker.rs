//! Workspace picker, shown when Tailpane starts while another window runs.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::workspaces;

pub struct WorkspacePicker {
    paths: Vec<PathBuf>,
    workspaces: Vec<(String, bool)>,
    new_name: Entity<InputState>,
    error: Option<SharedString>,
    _sub: Subscription,
}

pub fn open(paths: Vec<PathBuf>, cx: &mut App) {
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(460.), px(560.)), cx))),
        is_resizable: false,
        ..TitleBar::window_options()
    };
    let res = gpui_kit::open_window(opts, cx, move |window, cx| {
        window.set_window_title("Tailpane — choose a workspace");
        cx.new(|cx| WorkspacePicker::new(paths.clone(), window, cx))
    });
    if res.is_err() {
        cx.quit();
    }
}

impl WorkspacePicker {
    fn new(paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspaces: Vec<(String, bool)> = workspaces::list()
            .into_iter()
            .map(|p| {
                let running = crate::instance::is_running(&p);
                (p, running)
            })
            .collect();
        let suggestion = workspaces::suggest_name(&workspaces.iter().map(|p| p.0.clone()).collect::<Vec<_>>());
        let new_name = cx.new(|cx| InputState::new(window, cx).default_value(suggestion).placeholder("Workspace name"));
        let sub = cx.subscribe_in(&new_name, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.create(window, cx);
            }
        });
        new_name.update(cx, |s, cx| s.focus(window, cx));
        WorkspacePicker { paths, workspaces, new_name, error: None, _sub: sub }
    }

    fn choose(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if crate::instance::is_running(&name) {
            crate::instance::hand_off(&name, &self.paths);
            cx.quit();
            return;
        }
        let paths = self.paths.clone();
        if crate::start_workspace(&name, paths, None, cx) {
            window.remove_window();
        } else {
            cx.quit();
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.new_name.read(cx).value().to_string();
        match workspaces::validate_name(&raw) {
            Ok(name) => self.choose(name, window, cx),
            Err(e) => {
                self.error = Some(e.into());
                cx.notify();
            }
        }
    }
}

impl Render for WorkspacePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut list = v_flex().gap_1();
        for (i, (name, running)) in self.workspaces.iter().enumerate() {
            let n = name.clone();
            list = list.child(
                Button::new(("workspace", i))
                    .w_full()
                    .outline()
                    .icon(if *running { IconName::CircleCheck } else { IconName::LayoutDashboard })
                    .label(if *running { format!("{name}   (open — switch to it)") } else { name.clone() })
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(n.clone(), window, cx))),
            );
        }
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(TitleBar::new().bg(theme.title_bar).child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Tailpane — choose a workspace")))
            .child(
                v_flex()
                    .id("picker-body")
                    .flex_1()
                    .p_4()
                    .gap_3()
                    .overflow_y_scroll()
                    .child(div().text_sm().text_color(theme.muted_foreground).child("Tailpane is already running. A workspace is a set of tabs and a grid, saved automatically; each open workspace has its own window."))
                    .when(!self.paths.is_empty(), |d| d.child(div().text_xs().text_color(theme.muted_foreground).child(format!("{} file(s) will open in the chosen workspace.", self.paths.len()))))
                    .child(div().text_xs().text_color(theme.muted_foreground).child("WORKSPACES"))
                    .child(list)
                    .child(div().pt_2().text_xs().text_color(theme.muted_foreground).child("NEW EMPTY WORKSPACE"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.new_name).small()))
                            .child(Button::new("create").primary().small().label("Create and open").on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))),
                    )
                    .when_some(self.error.clone(), |d, e| d.child(div().text_xs().text_color(theme.danger).child(e))),
            )
            .child(h_flex().p_3().justify_end().border_t_1().border_color(theme.border).child(Button::new("cancel").label("Cancel").on_click(|_, _, cx| cx.quit())))
    }
}
