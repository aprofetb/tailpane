//! Dialogs: open file / remote / command, SSH hosts, prompts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::credentials;
use tail_app::remote::{AuthMethod, HostProfile, HostsFile, SCRIPT_BLOCK, Snippet, render_template, render_template_readable};
use tail_app::{PaneId, Session, SessionId, SourceSpec};
use tail_ssh::HostKeyStatus;

use crate::app::TailApp;
use crate::live::HostKeyRequest;

fn field_label(text: &'static str, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(text)
}

fn footer(ok_label: &'static str, on_ok: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let on_ok = Rc::new(on_ok);
    h_flex()
        .w_full()
        .justify_end()
        .gap_2()
        .child(Button::new("dlg-cancel").label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
        .child(Button::new("dlg-ok").primary().label(ok_label).on_click(move |_, window, cx| on_ok(window, cx)))
}

/// Focuses `input` once the dialog that contains it is on screen. A dialog
/// takes focus for itself when it opens, so focusing earlier has no effect.
pub fn focus_after_open(input: Entity<InputState>, window: &mut Window) {
    window.on_next_frame(move |window, _cx| {
        window.on_next_frame(move |window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    });
}

// ------------------------------------------------------------------ open file

/// File dialog; the first chosen file opens in `target` if given.
pub fn open_file(target: Option<PaneId>, window: &mut Window, cx: &mut Context<TailApp>) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Open log files".into()) });
    cx.spawn_in(window, async move |this, cx| {
        if let Ok(Ok(Some(paths))) = rx.await {
            let _ = this.update_in(cx, |this, window, cx| this.open_paths(paths, target, window, cx));
        }
    })
    .detach();
}

// ------------------------------------------------------------------ single text prompt

type Submit = Rc<dyn Fn(String, &mut Window, &mut App)>;

struct TextPrompt {
    input: Entity<InputState>,
    hint: Option<SharedString>,
    _sub: Subscription,
}

impl TextPrompt {
    fn new(initial: &str, placeholder: &'static str, hint: Option<&str>, submit: Submit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(initial.to_string()));
        let sub = cx.subscribe_in(&input, window, move |_this, state, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let v = state.read(cx).value().to_string();
                window.close_dialog(cx);
                submit(v, window, cx);
            }
        });
        TextPrompt { input, hint: hint.map(|h| h.to_string().into()), _sub: sub }
    }
}

impl Render for TextPrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_1().child(Input::new(&self.input)).when_some(self.hint.clone(), |d, h| d.child(div().text_xs().text_color(cx.theme().muted_foreground).child(h)))
    }
}

#[allow(clippy::too_many_arguments)]
fn text_prompt<T: 'static>(title: &'static str, ok: &'static str, initial: &str, placeholder: &'static str, hint: Option<&str>, window: &mut Window, cx: &mut Context<T>, on_submit: impl Fn(String, &mut Window, &mut App) + 'static) {
    let submit: Submit = Rc::new(on_submit);
    let s2 = submit.clone();
    let form = cx.new(|cx| TextPrompt::new(initial, placeholder, hint, s2, window, cx));
    let input = form.read(cx).input.clone();
    window.open_dialog(cx, move |d, _, _| {
        let (form2, submit) = (form.clone(), submit.clone());
        d.title(title).w(px(520.)).child(form.clone()).footer(footer(ok, move |window, cx| {
            let v = form2.read(cx).input.read(cx).value().to_string();
            window.close_dialog(cx);
            submit(v, window, cx);
        }))
    });
    focus_after_open(input, window);
}

// ------------------------------------------------------------------ workspaces

#[derive(Clone, Copy, PartialEq)]
pub enum WorkspaceDialog {
    New,
    Duplicate,
    Rename,
}

struct WorkspaceNameForm {
    app: WeakEntity<TailApp>,
    mode: WorkspaceDialog,
    input: Entity<InputState>,
    error: Option<SharedString>,
}

impl WorkspaceNameForm {
    /// Checks the name and does the action; closes the dialog on success.
    fn submit(&mut self, here: bool, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        let current = tail_app::paths::workspace();
        let checked = match self.mode {
            WorkspaceDialog::Rename if raw.trim() == current => {
                window.close_dialog(cx);
                return;
            }
            WorkspaceDialog::Rename => tail_app::workspaces::validate_rename(&current, &raw),
            _ => tail_app::workspaces::validate_name(&raw),
        };
        let name = match checked {
            Ok(n) => n,
            Err(e) => {
                self.error = Some(e.into());
                cx.notify();
                return;
            }
        };
        window.close_dialog(cx);
        let mode = self.mode;
        let _ = self.app.update(cx, |a, cx| match mode {
            WorkspaceDialog::New => a.create_workspace(&name, here, window, cx),
            WorkspaceDialog::Duplicate => a.duplicate_workspace(&name, here, window, cx),
            WorkspaceDialog::Rename => a.rename_workspace(&name, window, cx),
        });
    }
}

impl Render for WorkspaceNameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hint = match self.mode {
            WorkspaceDialog::New => "An empty workspace: its own tabs and grid, saved automatically.",
            WorkspaceDialog::Duplicate => "A copy of this workspace's tabs, grid, floating copies, PiP windows and color.",
            WorkspaceDialog::Rename => "This window reopens under the new name.",
        };
        v_flex()
            .gap_1()
            .child(Input::new(&self.input))
            .child(div().text_xs().text_color(theme.muted_foreground).child(hint))
            .when_some(self.error.clone(), |d, e| d.child(div().text_xs().text_color(theme.danger).child(e)))
    }
}

/// Asks for a workspace name, then creates, duplicates or renames.
pub fn workspace_name(app: &mut TailApp, mode: WorkspaceDialog, window: &mut Window, cx: &mut Context<TailApp>) {
    let _ = app;
    let current = tail_app::paths::workspace();
    let initial = match mode {
        WorkspaceDialog::New => tail_app::workspaces::suggest_name(&tail_app::workspaces::list()),
        WorkspaceDialog::Duplicate => tail_app::workspaces::duplicate_name(&current),
        WorkspaceDialog::Rename => current.clone(),
    };
    let me = cx.entity().downgrade();
    let form = cx.new(|cx| WorkspaceNameForm { app: me, mode, input: cx.new(|cx| InputState::new(window, cx).default_value(initial).placeholder("Workspace name")), error: None });
    let input = form.read(cx).input.clone();
    let title = match mode {
        WorkspaceDialog::New => "New workspace",
        WorkspaceDialog::Duplicate => "Duplicate workspace",
        WorkspaceDialog::Rename => "Rename workspace",
    };
    window.open_dialog(cx, move |d, _, _| {
        let (f1, f2, f3) = (form.clone(), form.clone(), form.clone());
        let mut buttons = h_flex().w_full().justify_end().gap_2().child(Button::new("ws-cancel").label("Cancel").on_click(|_, w, cx| w.close_dialog(cx)));
        if mode == WorkspaceDialog::Rename {
            buttons = buttons.child(Button::new("ws-ok").primary().label("Rename").on_click(move |_, w, cx| f1.update(cx, |f, cx| f.submit(true, w, cx))));
        } else {
            buttons = buttons
                .child(Button::new("ws-new-window").label("Open in a new window").on_click(move |_, w, cx| f1.update(cx, |f, cx| f.submit(false, w, cx))))
                .child(Button::new("ws-here").primary().label("Open here").on_click(move |_, w, cx| f2.update(cx, |f, cx| f.submit(true, w, cx))));
        }
        d.title(title).w(px(480.)).child(form.clone()).footer(buttons).on_ok(move |_, w, cx| {
            f3.update(cx, |f, cx| f.submit(true, w, cx));
            false
        })
    });
    focus_after_open(input, window);
}

pub fn rename_tab(app: &mut TailApp, id: SessionId, window: &mut Window, cx: &mut Context<TailApp>) {
    let me = cx.entity().downgrade();
    let current = app.session_title(&id);
    text_prompt("Rename tab", "Rename", &current, "Tab title (empty = automatic)", None, window, cx, move |t, _, cx| {
        let _ = me.update(cx, |this, cx| this.rename_session(&id, t, cx));
    });
}

pub fn go_to_line(app: &mut TailApp, window: &mut Window, cx: &mut Context<TailApp>) {
    let Some(view) = app.focused_view() else { return };
    text_prompt("Go to line", "Go", "", "Line number", None, window, cx, move |t, window, cx| {
        if let Ok(n) = t.trim().replace([',', '.', ' '], "").parse::<u64>() {
            view.update(cx, |v, cx| {
                let snap = v.source.snapshot();
                let rel = n.saturating_sub(1).saturating_sub(snap.dropped_lines);
                v.reveal_line(rel, cx);
            });
            view.focus_handle(cx).focus(window, cx);
        }
    });
}

pub fn open_command(app: &mut TailApp, target: Option<PaneId>, window: &mut Window, cx: &mut Context<TailApp>) {
    let me = cx.entity().downgrade();
    let _ = app;
    text_prompt(
        "Run local command",
        "Run",
        "",
        r#"e.g. kubectl logs -f deploy/api   or   powershell -c "Get-Content C:\x.log -Wait""#,
        Some("Runs through cmd.exe without a window. Its output (stdout and stderr) becomes a tab."),
        window,
        cx,
        move |cmd, window, cx| {
            if cmd.trim().is_empty() {
                return;
            }
            let _ = me.update(cx, |this, cx| this.add_session(Session::new(SourceSpec::Command { command_line: cmd }), target, window, cx));
        },
    );
}

// ------------------------------------------------------------------ encoding

pub const ENCODINGS: &[(&str, &str)] = &[
    ("auto", "Detect automatically"),
    ("utf-8", "UTF-8"),
    ("utf-16le", "UTF-16 LE"),
    ("utf-16be", "UTF-16 BE"),
    ("windows-1252", "Western (Windows-1252)"),
    ("iso-8859-1", "Latin-1 (ISO-8859-1)"),
    ("windows-1250", "Central European (Windows-1250)"),
    ("windows-1251", "Cyrillic (Windows-1251)"),
    ("shift_jis", "Japanese (Shift-JIS)"),
    ("gbk", "Chinese Simplified (GBK)"),
    ("big5", "Chinese Traditional (Big5)"),
    ("euc-kr", "Korean (EUC-KR)"),
];

pub fn choose_encoding(app: &mut TailApp, id: SessionId, window: &mut Window, cx: &mut Context<TailApp>) {
    let me = cx.entity().downgrade();
    let current = app.session_encoding(&id).unwrap_or_else(|| "auto".into());
    window.open_dialog(cx, move |d, _, _| {
        let mut list = v_flex().gap_1();
        for (i, (key, label)) in ENCODINGS.iter().enumerate() {
            let me = me.clone();
            let id = id.clone();
            let key = key.to_string();
            let selected = key == current;
            list = list.child(
                Button::new(("enc", i))
                    .w_full()
                    .when(selected, |b| b.primary())
                    .when(!selected, |b| b.ghost())
                    .label(*label)
                    .on_click(move |_, window, cx| {
                        let v = (key != "auto").then(|| key.clone());
                        let _ = me.update(cx, |this, cx| this.set_session_encoding(&id, v, cx));
                        window.close_dialog(cx);
                    }),
            );
        }
        d.title("Encoding").w(px(360.)).child(list)
    });
}

// ------------------------------------------------------------------ host key prompt

pub fn host_key_prompt(req: HostKeyRequest, window: &mut Window, cx: &mut Context<TailApp>) {
    let reply = Rc::new(RefCell::new(Some(req.reply)));
    let answer = {
        let reply = reply.clone();
        move |ok: bool| {
            if let Some(r) = reply.borrow_mut().take() {
                let _ = r.send(ok);
            }
        }
    };
    let answer = Rc::new(answer);
    let (host, port, alg, fp, status) = (req.host, req.port, req.algorithm, req.fingerprint, req.status);
    window.open_dialog(cx, move |d, _, cx| {
        let theme = cx.theme();
        let (a_ok, a_no, a_close) = (answer.clone(), answer.clone(), answer.clone());
        let changed = status == HostKeyStatus::Changed;
        let other = status == HostKeyStatus::OtherType;
        let body = v_flex()
            .gap_2()
            .child(if other {
                div().text_color(theme.warning).child(format!("{host}:{port} is already trusted with another kind of key, and now offers this one. That happens when the server's SSH setup was changed, but it can also mean someone is intercepting the connection. Trust it only if you expected the change, after checking the fingerprint with the server's administrator."))
            } else if changed {
                div().text_color(theme.danger).child(format!("WARNING: the host key of {host}:{port} has CHANGED. This can mean someone is intercepting the connection. Tailpane will not connect. If the server was reinstalled on purpose, remove its line from the known_hosts file in %APPDATA%\\Tailpane and connect again."))
            } else {
                div().child(format!("First connection to {host}:{port}. Check that this fingerprint matches the server before trusting it."))
            })
            .child(div().font_family("Cascadia Mono").text_sm().p_2().rounded(px(4.)).bg(theme.muted).child(format!("{alg}\n{fp}")));
        let d = d.title(if changed {
            "Host key changed"
        } else if other {
            "New kind of host key"
        } else {
            "Trust this host?"
        }).w(px(560.)).child(body).on_close(move |_, _, _| a_close(false));
        if changed {
            d.footer(h_flex().w_full().justify_end().child(Button::new("hk-close").primary().label("Close").on_click(move |_, window, cx| {
                a_no(false);
                window.close_dialog(cx);
            })))
        } else {
            d.footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("hk-no").label("Don't connect").on_click({
                        let a = a_no.clone();
                        move |_, window, cx| {
                            a(false);
                            window.close_dialog(cx);
                        }
                    }))
                    .child(Button::new("hk-yes").primary().label("Trust and connect").on_click(move |_, window, cx| {
                        a_ok(true);
                        window.close_dialog(cx);
                    })),
            )
        }
    });
}

// ------------------------------------------------------------------ open remote

struct RemoteForm {
    app: WeakEntity<TailApp>,
    target: Option<PaneId>,
    hosts: HostsFile,
    host_ix: Option<usize>,
    snippet_ix: usize,
    template: Entity<InputState>,
    params: Vec<(String, Entity<InputState>)>,
    title: Entity<InputState>,
    remembered: HashMap<String, String>,
    /// Editing this tab instead of opening a new one.
    editing: Option<SessionId>,
    _subs: Vec<Subscription>,
}

impl RemoteForm {
    /// The form filled in from an open remote tab, to change it.
    fn for_edit(app: WeakEntity<TailApp>, s: &Session, hosts: HostsFile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let SourceSpec::Ssh { host_id, snippet_name, template, params } = &s.spec else {
            return Self::new(app, None, hosts, None, window, cx);
        };
        let mut f = Self::new(app, None, hosts, Some(host_id), window, cx);
        f.editing = Some(s.id.clone());
        f.snippet_ix = f.hosts.snippets.iter().position(|x| Some(&x.name) == snippet_name.as_ref() && x.template == *template).or_else(|| f.hosts.snippets.iter().position(|x| x.template == *template)).unwrap_or(usize::MAX);
        // Parameter fields are rebuilt from the tab's command, with its values.
        f.params.clear();
        f.remembered = params.clone();
        let t = template.clone();
        f.template.update(cx, |st, cx| st.set_value(t, window, cx));
        f.rebuild_params(window, cx);
        let title = s.title.clone().unwrap_or_default();
        f.title.update(cx, |st, cx| st.set_value(title, window, cx));
        f
    }

    fn new(app: WeakEntity<TailApp>, target: Option<PaneId>, hosts: HostsFile, host_id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The host chosen elsewhere (e.g. selected in Manage hosts), else the first.
        let host_ix = host_id.and_then(|id| hosts.hosts.iter().position(|h| h.id == id)).or((!hosts.hosts.is_empty()).then_some(0));
        let first = hosts.snippets.first().map(|s| s.template.clone()).unwrap_or_default();
        let template = cx.new(|cx| InputState::new(window, cx).default_value(first).placeholder("Command with {placeholders}"));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Tab title (optional)"));
        let mut f = RemoteForm { app, target, host_ix, hosts, snippet_ix: 0, template: template.clone(), params: vec![], title, remembered: HashMap::new(), editing: None, _subs: vec![] };
        let sub = cx.subscribe_in(&template, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.rebuild_params(window, cx);
            }
        });
        f._subs.push(sub);
        f.rebuild_params(window, cx);
        f
    }

    fn rebuild_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (k, inp) in &self.params {
            self.remembered.insert(k.clone(), inp.read(cx).value().to_string());
        }
        let names = tail_app::remote::placeholders(&self.template.read(cx).value());
        let old: HashMap<String, Entity<InputState>> = self.params.drain(..).collect();
        for n in names {
            let e = match old.get(&n) {
                Some(e) => e.clone(),
                None => {
                    let init = self.remembered.get(&n).cloned().unwrap_or_else(|| if n == "lines" || n == "tail" { "200".into() } else { String::new() });
                    let ph = match n.as_str() {
                        "path" => r"Remote file, e.g. C:\inetpub\logs\app.log or /var/log/app.log".to_string(),
                        "lines" => "Lines of history to load first".to_string(),
                        "folder" => r"Remote folder, e.g. C:\tomee\logs".to_string(),
                        "pattern" => "File name pattern, e.g. catalina.*.log (* = any text, ? = one character)".to_string(),
                        "tail" => "Lines of history to load (also after a reconnect or a switch)".to_string(),
                        other => format!("Value for {{{other}}}"),
                    };
                    let e = cx.new(|cx| InputState::new(window, cx).default_value(init).placeholder(ph));
                    let sub = cx.subscribe_in(&e, window, |_, _, ev: &InputEvent, _, cx| {
                        if matches!(ev, InputEvent::Change) {
                            cx.notify();
                        }
                    });
                    self._subs.push(sub);
                    e
                }
            };
            self.params.push((n, e));
        }
        cx.notify();
    }

    fn pick_snippet(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.snippet_ix = ix;
        if let Some(s) = self.hosts.snippets.get(ix) {
            let t = s.template.clone();
            self.template.update(cx, |st, cx| st.set_value(t, window, cx));
        }
        self.rebuild_params(window, cx);
    }

    fn values(&self, cx: &App) -> HashMap<String, String> {
        self.params.iter().map(|(k, e)| (k.clone(), e.read(cx).value().to_string())).collect()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hix) = self.host_ix else {
            window.push_notification(Notification::warning("Add a host first (Manage hosts)."), cx);
            return;
        };
        let host_id = self.hosts.hosts[hix].id.clone();
        let template = self.template.read(cx).value().to_string();
        if template.trim().is_empty() {
            return;
        }
        let params = self.values(cx);
        if let Some((k, _)) = params.iter().find(|(_, v)| v.trim().is_empty()) {
            window.push_notification(Notification::warning(format!("Fill in {{{k}}}")), cx);
            return;
        }
        let title = self.title.read(cx).value().to_string();
        let snippet_name = self.hosts.snippets.get(self.snippet_ix).filter(|s| s.template == template).map(|s| s.name.clone());
        let spec = SourceSpec::Ssh { host_id, snippet_name, template, params };
        let title = (!title.trim().is_empty()).then_some(title);
        window.close_dialog(cx);
        if let Some(id) = self.editing.clone() {
            let _ = self.app.update(cx, |this, cx| this.update_session_source(&id, spec, Some(title), window, cx));
            return;
        }
        let mut s = Session::new(spec);
        s.title = title;
        let target = self.target;
        let _ = self.app.update(cx, |this, cx| this.add_session(s, target, window, cx));
    }
}

impl Render for RemoteForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut hosts_row = h_flex().gap_1().flex_wrap();
        for (i, h) in self.hosts.hosts.iter().enumerate() {
            let sel = self.host_ix == Some(i);
            hosts_row = hosts_row.child(
                Button::new(("host", i))
                    .small()
                    .when(sel, |b| b.primary())
                    .when(!sel, |b| b.outline())
                    .label(format!("{} ({}@{})", h.name, h.user, h.host))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.host_ix = Some(i);
                        cx.notify();
                    })),
            );
        }
        let app = self.app.clone();
        hosts_row = hosts_row.child(Button::new("manage-hosts").small().ghost().icon(IconName::Settings).label("Manage hosts…").on_click(move |_, window, cx| {
            window.close_dialog(cx);
            let _ = app.update(cx, |this, cx| manage_hosts(this, window, cx));
        }));

        let mut snippets_row = h_flex().gap_1().flex_wrap();
        for (i, s) in self.hosts.snippets.iter().enumerate() {
            let sel = self.snippet_ix == i;
            snippets_row = snippets_row.child(
                Button::new(("snip", i))
                    .small()
                    .when(sel, |b| b.primary())
                    .when(!sel, |b| b.outline())
                    .label(s.name.clone())
                    .tooltip(s.description.clone())
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_snippet(i, window, cx))),
            );
        }
        let template = self.template.read(cx).value();
        let encoded = template.contains(SCRIPT_BLOCK);
        let preview = render_template_readable(&template, &self.values(cx));
        let sent = render_template(&template, &self.values(cx));
        let params = self.params.iter().map(|(k, e)| v_flex().gap_0p5().child(div().text_xs().text_color(theme.muted_foreground).child(format!("{{{k}}}"))).child(Input::new(e).small()));
        v_flex()
            .gap_3()
            .child(v_flex().gap_1().child(field_label("Host", cx)).child(if self.hosts.hosts.is_empty() { div().text_sm().text_color(theme.muted_foreground).child("No hosts yet.").into_any_element() } else { div().into_any_element() }).child(hosts_row))
            .child(v_flex().gap_1().child(field_label("Snippet", cx)).child(snippets_row))
            .child(v_flex().gap_1().child(field_label("Command (sent to the server as is)", cx)).child(Input::new(&self.template).small()))
            .children(params)
            .child(v_flex().gap_1().child(field_label("Tab title", cx)).child(Input::new(&self.title).small()))
            .child(
                v_flex().gap_1().child(field_label("Will run", cx)).child(
                    h_flex()
                        .items_start()
                        .gap_1()
                        .p_2()
                        .rounded(px(4.))
                        .bg(theme.muted)
                        .child(div().flex_1().min_w_0().font_family("Cascadia Mono").text_xs().child(preview))
                        .child(
                            Button::new("copy-will-run")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Copy)
                                .tooltip(if encoded { "Copy the command as sent (script base64-encoded)" } else { "Copy" })
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(sent.clone()))),
                        ),
                ),
            )
            .when(encoded, |d| d.child(div().text_xs().text_color(theme.muted_foreground).child("The {script: …} part is sent base64-encoded and decoded on the server, so the server's shell (cmd or PowerShell) passes it unchanged.")))
            .child(div().text_xs().text_color(theme.muted_foreground).child("Output only: the command runs without a terminal. After a dropped connection Tailpane reconnects and runs it again with {lines} = 0."))
    }
}

pub fn open_remote(app: &mut TailApp, target: Option<PaneId>, window: &mut Window, cx: &mut Context<TailApp>) {
    open_remote_for(app, target, None, window, cx);
}

/// The remote-log dialog with `host_id` preselected (if it exists).
pub fn open_remote_for(app: &mut TailApp, target: Option<PaneId>, host_id: Option<&str>, window: &mut Window, cx: &mut Context<TailApp>) {
    let hosts = app.hosts().clone();
    if hosts.hosts.is_empty() {
        manage_hosts(app, window, cx);
        return;
    }
    let me = cx.entity().downgrade();
    let form = cx.new(|cx| RemoteForm::new(me, target, hosts, host_id, window, cx));
    // Focus the first placeholder field (usually {path}).
    let first_input = form.read(cx).params.first().map(|p| p.1.clone()).unwrap_or_else(|| form.read(cx).template.clone());
    window.open_dialog(cx, move |d, _, _| {
        let (f, f2) = (form.clone(), form.clone());
        d.title("Open remote log (SSH)")
            .w(px(720.))
            .child(form.clone())
            .footer(footer("Open", move |window, cx| f.update(cx, |f, cx| f.submit(window, cx))))
            // Enter in any field opens the log (submit closes the dialog when
            // the form is valid; otherwise it stays open with a message).
            .on_ok(move |_, window, cx| {
                f2.update(cx, |f, cx| f.submit(window, cx));
                false
            })
    });
    focus_after_open(first_input, window);
}

// ------------------------------------------------------------------ rotating log

/// Folder + file name pattern for a rotating log whose name changes
/// (`catalina.2026-11-18.log`). The tab follows the last match in name order.
struct RotatingForm {
    app: WeakEntity<TailApp>,
    target: Option<PaneId>,
    /// Editing this tab instead of opening a new one.
    editing: Option<SessionId>,
    folder: Entity<InputState>,
    pattern: Entity<InputState>,
    /// What the tab would follow now, and whether that is a warning.
    preview: (SharedString, bool),
    error: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl RotatingForm {
    fn new(app: WeakEntity<TailApp>, target: Option<PaneId>, editing: Option<SessionId>, folder: &str, pattern: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(r"e.g. C:\tomee\logs").default_value(folder.to_string()));
        let pattern = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. catalina.*.log").default_value(pattern.to_string()));
        let subs = [&folder, &pattern]
            .into_iter()
            .map(|i| {
                cx.subscribe_in(i, window, |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Change => {
                        this.error = None;
                        this.refresh_preview(cx);
                    }
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                })
            })
            .collect();
        let mut f = RotatingForm { app, target, editing, folder, pattern, preview: (SharedString::default(), false), error: None, _subs: subs };
        f.refresh_preview(cx);
        f
    }

    fn values(&self, cx: &App) -> (String, String) {
        (self.folder.read(cx).value().trim().trim_matches('"').to_string(), self.pattern.read(cx).value().trim().to_string())
    }

    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        let (folder, pattern) = self.values(cx);
        self.preview = if folder.is_empty() || pattern.is_empty() {
            ("".into(), false)
        } else {
            match tail_core::rotating::matching_files(std::path::Path::new(&folder), &pattern) {
                Ok(names) if names.is_empty() => ("No file matches yet: the tab will wait for one.".into(), true),
                Ok(names) => {
                    let n = names.len();
                    let of = if n > 1 { format!(" (the last of {n} matching files)") } else { String::new() };
                    (format!("Follows {} now{of}.", names[n - 1]).into(), false)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => ("Folder not found: the tab will wait for it.".into(), true),
                Err(e) => (format!("Cannot list the folder: {e}").into(), true),
            }
        };
        cx.notify();
    }

    /// Picks a file: its folder, and a pattern made from its name.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pick one of the log files (the pattern is made from its name)".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let folder = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
                let pattern = p.file_name().map(|n| tail_core::rotating::suggest_pattern(&n.to_string_lossy())).unwrap_or_default();
                let _ = this.update_in(cx, |f, window, cx| {
                    f.folder.update(cx, |s, cx| s.set_value(folder, window, cx));
                    f.pattern.update(cx, |s, cx| s.set_value(pattern, window, cx));
                    f.refresh_preview(cx);
                });
            }
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (folder, pattern) = self.values(cx);
        let problem = if folder.is_empty() {
            Some("Enter the folder of the log files.")
        } else if pattern.is_empty() {
            Some("Enter a file name pattern, e.g. catalina.*.log.")
        } else if pattern.contains(['/', '\\']) {
            Some("The pattern is a file name only; put the folder in the field above.")
        } else {
            None
        };
        if let Some(p) = problem {
            self.error = Some(p.into());
            cx.notify();
            return;
        }
        window.close_dialog(cx);
        let spec = SourceSpec::Rotating { folder: folder.into(), pattern };
        let (target, editing) = (self.target, self.editing.clone());
        let _ = self.app.update(cx, |this, cx| match editing {
            Some(id) => this.update_session_source(&id, spec, None, window, cx),
            None => this.add_session(Session::new(spec), target, window, cx),
        });
    }
}

impl Render for RotatingForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pick = Button::new("rot-browse").label("Pick a file…").tooltip("Choose one of the log files: fills in its folder and a pattern made from its name").on_click(cx.listener(|f, _, w, cx| f.browse(w, cx)));
        v_flex()
            .gap_2()
            .child(field_label("Folder", cx))
            .child(h_flex().gap_2().child(div().flex_1().child(Input::new(&self.folder))).child(pick))
            .child(field_label("File name pattern (* = any text, ? = one character)", cx))
            .child(Input::new(&self.pattern))
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "The tab shows the last matching file in name order (numbers compare as numbers, so dates and 9 → 10 sort right). \
                 When a later one appears, e.g. at midnight or while the PC slept, the tab switches to it and starts over.",
            ))
            .when(!self.preview.0.is_empty(), |d| d.child(div().text_sm().text_color(if self.preview.1 { theme.warning } else { theme.foreground }).child(self.preview.0.clone())))
            .when_some(self.error.clone(), |d, e| d.child(div().text_xs().text_color(theme.danger).child(e)))
    }
}

fn rotating_dialog(form: Entity<RotatingForm>, title: String, ok: &'static str, window: &mut Window, cx: &mut App) {
    let first = form.read(cx).folder.clone();
    window.open_dialog(cx, move |d, _, _| {
        let (f, f2) = (form.clone(), form.clone());
        d.title(title.clone()).w(px(640.)).child(form.clone()).footer(footer(ok, move |window, cx| f.update(cx, |f, cx| f.submit(window, cx)))).on_ok(move |_, window, cx| {
            f2.update(cx, |f, cx| f.submit(window, cx));
            false
        })
    });
    focus_after_open(first, window);
}

/// Asks for a folder and a file name pattern; opens a rotating log tab.
pub fn open_rotating(app: &mut TailApp, target: Option<PaneId>, window: &mut Window, cx: &mut Context<TailApp>) {
    let _ = app;
    let me = cx.entity().downgrade();
    let form = cx.new(|cx| RotatingForm::new(me, target, None, "", "", window, cx));
    rotating_dialog(form, "Open rotating log".into(), "Open", window, cx);
}

// ------------------------------------------------------------------ edit a tab

/// Changes an open tab's source with the form that opened it, filled in:
/// remote log (host, snippet, command, parameters, title), command line, or
/// file (chosen again). The tab keeps its place, filter, wrap and zoom.
pub fn edit_session(app: &mut TailApp, id: SessionId, window: &mut Window, cx: &mut Context<TailApp>) {
    let Some(s) = app.session(&id).cloned() else { return };
    let me = cx.entity().downgrade();
    match &s.spec {
        SourceSpec::Ssh { .. } => {
            let hosts = app.hosts().clone();
            if hosts.hosts.is_empty() {
                manage_hosts(app, window, cx);
                return;
            }
            let form = cx.new(|cx| RemoteForm::for_edit(me, &s, hosts, window, cx));
            let first_input = form.read(cx).params.first().map(|p| p.1.clone()).unwrap_or_else(|| form.read(cx).template.clone());
            let name = app.session_title(&id);
            window.open_dialog(cx, move |d, _, _| {
                let (f, f2) = (form.clone(), form.clone());
                d.title(format!("Edit remote log — {name}"))
                    .w(px(720.))
                    .child(form.clone())
                    .footer(footer("Save", move |window, cx| f.update(cx, |f, cx| f.submit(window, cx))))
                    .on_ok(move |_, window, cx| {
                        f2.update(cx, |f, cx| f.submit(window, cx));
                        false
                    })
            });
            focus_after_open(first_input, window);
        }
        SourceSpec::Command { command_line } => {
            text_prompt("Edit command", "Save", command_line, "Command line", Some("Runs through cmd.exe without a window; the tab restarts with the new command."), window, cx, move |cmd, window, cx| {
                if cmd.trim().is_empty() {
                    return;
                }
                let _ = me.update(cx, |this, cx| this.update_session_source(&id, SourceSpec::Command { command_line: cmd }, None, window, cx));
            });
        }
        SourceSpec::Rotating { folder, pattern } => {
            let title = format!("Edit rotating log — {}", app.session_title(&id));
            let form = cx.new(|cx| RotatingForm::new(me, None, Some(id.clone()), &folder.display().to_string(), pattern, window, cx));
            rotating_dialog(form, title, "Save", window, cx);
        }
        SourceSpec::File { .. } => {
            let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Show another file in this tab".into()) });
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(paths))) = rx.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = this.update_in(cx, |this, window, cx| this.update_session_source(&id, SourceSpec::File { path }, None, window, cx));
                }
            })
            .detach();
        }
    }
}

// ------------------------------------------------------------------ hosts

struct HostsForm {
    app: WeakEntity<TailApp>,
    hosts: HostsFile,
    sel: Option<usize>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    use_key: bool,
    key_path: Entity<InputState>,
    secret: Entity<InputState>,
    secret_dirty: bool,
    has_secret: bool,
    message: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl HostsForm {
    fn new(app: WeakEntity<TailApp>, hosts: HostsFile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mk = |ph: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(ph));
        let secret = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Password"));
        let mut f = HostsForm {
            app,
            sel: None,
            name: mk("Display name, e.g. Prod web 1", window, cx),
            host: mk("Host name or IP", window, cx),
            port: mk("22", window, cx),
            user: mk("User name", window, cx),
            use_key: false,
            key_path: mk(r"C:\Users\me\.ssh\id_ed25519", window, cx),
            secret: secret.clone(),
            secret_dirty: false,
            has_secret: false,
            message: None,
            hosts,
            _subs: vec![],
        };
        let sub = cx.subscribe_in(&secret, window, |this, _, ev: &InputEvent, _, _| {
            if matches!(ev, InputEvent::Change) {
                this.secret_dirty = true;
            }
        });
        f._subs.push(sub);
        let first = (!f.hosts.hosts.is_empty()).then_some(0);
        f.select(first, window, cx);
        f
    }

    fn select(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.sel = ix;
        let h = ix.and_then(|i| self.hosts.hosts.get(i)).cloned().unwrap_or_else(|| HostProfile::new("", "", ""));
        let set = |e: &Entity<InputState>, v: String, window: &mut Window, cx: &mut Context<Self>| e.update(cx, |s, cx| s.set_value(v, window, cx));
        set(&self.name, h.name.clone(), window, cx);
        set(&self.host, h.host.clone(), window, cx);
        set(&self.port, h.port.to_string(), window, cx);
        set(&self.user, h.user.clone(), window, cx);
        match &h.auth {
            AuthMethod::Password => {
                self.use_key = false;
                set(&self.key_path, String::new(), window, cx);
            }
            AuthMethod::KeyFile { path } => {
                self.use_key = true;
                set(&self.key_path, path.display().to_string(), window, cx);
            }
        }
        set(&self.secret, String::new(), window, cx);
        self.secret_dirty = false;
        self.has_secret = ix.is_some() && credentials::load(&h.credential_target()).ok().flatten().is_some();
        self.message = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let v = |e: &Entity<InputState>, cx: &App| e.read(cx).value().trim().to_string();
        let (name, host, user) = (v(&self.name, cx), v(&self.host, cx), v(&self.user, cx));
        if host.is_empty() || user.is_empty() {
            self.message = Some("Host and user are required.".into());
            cx.notify();
            return;
        }
        let port: u16 = v(&self.port, cx).parse().unwrap_or(22);
        let mut prof = match self.sel.and_then(|i| self.hosts.hosts.get(i)) {
            Some(p) => p.clone(),
            None => HostProfile::new(&name, &host, &user),
        };
        prof.name = if name.is_empty() { host.clone() } else { name };
        prof.host = host;
        prof.port = port;
        prof.user = user.clone();
        prof.auth = if self.use_key {
            let p = v(&self.key_path, cx);
            if p.is_empty() {
                self.message = Some("Choose a key file.".into());
                cx.notify();
                return;
            }
            AuthMethod::KeyFile { path: p.into() }
        } else {
            AuthMethod::Password
        };
        if self.secret_dirty {
            let secret = self.secret.read(cx).value().to_string();
            let r = if secret.is_empty() { credentials::delete(&prof.credential_target()) } else { credentials::store(&prof.credential_target(), &user, &secret) };
            if let Err(e) = r {
                self.message = Some(format!("Could not store the secret: {e}").into());
                cx.notify();
                return;
            }
        }
        match self.sel {
            Some(i) => self.hosts.hosts[i] = prof,
            None => {
                self.hosts.hosts.push(prof);
                self.sel = Some(self.hosts.hosts.len() - 1);
            }
        }
        let h = self.hosts.clone();
        let _ = self.app.update(cx, |this, cx| this.set_hosts(h, window, cx));
        let sel = self.sel;
        self.select(sel, window, cx);
        self.message = Some("Saved.".into());
        cx.notify();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.sel {
            let p = self.hosts.hosts.remove(i);
            let _ = credentials::delete(&p.credential_target());
            let h = self.hosts.clone();
            let _ = self.app.update(cx, |this, cx| this.set_hosts(h, window, cx));
            let next = (!self.hosts.hosts.is_empty()).then_some(0);
            self.select(next, window, cx);
        }
    }

    fn browse_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Private key".into()) });
        let key = self.key_path.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(p))) = rx.await
                && let Some(first) = p.first()
            {
                let s = first.display().to_string();
                let _ = cx.update(|window, cx| key.update(cx, |st, cx| st.set_value(s, window, cx)));
            }
        })
        .detach();
    }
}

impl Render for HostsForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let _ = window;
        let mut list = v_flex().gap_0p5().w(px(200.)).flex_none();
        for (i, h) in self.hosts.hosts.iter().enumerate() {
            let sel = self.sel == Some(i);
            list = list.child(Button::new(("h", i)).w_full().small().when(sel, |b| b.primary()).when(!sel, |b| b.ghost()).label(h.name.clone()).on_click(cx.listener(move |this, _, w, cx| this.select(Some(i), w, cx))));
        }
        list = list.child(Button::new("new-host").w_full().small().outline().icon(IconName::Plus).label("New host").on_click(cx.listener(|this, _, w, cx| this.select(None, w, cx))));
        let secret_label: &'static str = if self.use_key { "Key passphrase (leave empty if none)" } else { "Password" };
        let secret_note = if self.has_secret && !self.secret_dirty { "A secret is saved in Windows Credential Manager. Type to replace it." } else { "Stored in Windows Credential Manager, never in Tailpane's files." };
        let form = v_flex()
            .flex_1()
            .gap_2()
            .child(v_flex().gap_0p5().child(field_label("Name", cx)).child(Input::new(&self.name).small()))
            .child(h_flex().gap_2().child(v_flex().flex_1().gap_0p5().child(field_label("Host", cx)).child(Input::new(&self.host).small())).child(v_flex().w(px(90.)).gap_0p5().child(field_label("Port", cx)).child(Input::new(&self.port).small())))
            .child(v_flex().gap_0p5().child(field_label("User", cx)).child(Input::new(&self.user).small()))
            .child(Checkbox::new("use-key").label("Authenticate with a private key file").checked(self.use_key).on_change(cx.listener(|this, v: &bool, w, cx| {
                this.use_key = *v;
                this.secret.update(cx, |s, cx| s.set_placeholder(if *v { "Passphrase" } else { "Password" }, w, cx));
                cx.notify();
            })))
            .when(self.use_key, |d| d.child(v_flex().gap_0p5().child(field_label("Key file (OpenSSH or PEM)", cx)).child(h_flex().gap_1().child(div().flex_1().child(Input::new(&self.key_path).small())).child(Button::new("browse").small().label("Browse…").on_click(cx.listener(|this, _, w, cx| this.browse_key(w, cx)))))))
            .child(v_flex().gap_0p5().child(div().text_xs().text_color(theme.muted_foreground).child(secret_label)).child(Input::new(&self.secret).small()).child(div().text_xs().text_color(theme.muted_foreground).child(secret_note)))
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("save-host").primary().small().label(if self.sel.is_some() { "Save changes" } else { "Add host" }).on_click(cx.listener(|this, _, w, cx| this.save(w, cx))))
                    .when(self.sel.is_some(), |d| d.child(Button::new("del-host").danger().small().label("Delete").on_click(cx.listener(|this, _, w, cx| this.delete(w, cx)))))
                    .when_some(self.message.clone(), |d, m| d.child(div().text_xs().text_color(theme.muted_foreground).child(m))),
            );
        h_flex().gap_4().items_start().child(list).child(form)
    }
}

pub fn manage_hosts(app: &mut TailApp, window: &mut Window, cx: &mut Context<TailApp>) {
    let me = cx.entity().downgrade();
    let form = cx.new(|cx| HostsForm::new(me.clone(), app.hosts().clone(), window, cx));
    let first = form.read(cx).name.clone();
    window.open_dialog(cx, move |d, _, _| {
        let me = me.clone();
        let (f_ok, f_open) = (form.clone(), form.clone());
        d.title("SSH hosts")
            .w(px(760.))
            .child(form.clone())
            // Enter in a field saves the host (and keeps the dialog open).
            .on_ok(move |_, window, cx| {
                f_ok.update(cx, |f, cx| f.save(window, cx));
                false
            })
            .footer(
            h_flex()
                .w_full()
                .justify_between()
                .child(div().text_xs().child(format!("Trusted host keys: {}", tail_app::paths::known_hosts_file().display())))
                .child(
                    h_flex()
                        .gap_2()
                        .child(Button::new("hosts-close").label("Close").on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(Button::new("hosts-open").primary().label("Open remote log…").on_click(move |_, window, cx| {
                            // Preselect the host selected in this dialog.
                            let host_id = {
                                let f = f_open.read(cx);
                                f.sel.and_then(|i| f.hosts.hosts.get(i)).map(|h| h.id.clone())
                            };
                            window.close_dialog(cx);
                            let _ = me.update(cx, |this, cx| {
                                if !this.hosts().hosts.is_empty() {
                                    open_remote_for(this, None, host_id.as_deref(), window, cx)
                                }
                            });
                        })),
                ),
        )
    });
    focus_after_open(first, window);
}

#[allow(dead_code)]
fn _snippet(_: Snippet) {}
