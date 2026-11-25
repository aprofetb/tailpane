//! Settings › Import / Export.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::bundle::{self, Bundle, ExportOptions, ImportChoices};
use tail_app::remote::HostsFile;

use crate::app::TailApp;
use crate::live::update_settings;

pub struct BackupView {
    app: WeakEntity<TailApp>,
    // export
    ex: [bool; 5],
    ex_secrets: bool,
    ex_pw: Entity<InputState>,
    ex_pw2: Entity<InputState>,
    // import
    loaded: Option<(PathBuf, Bundle)>,
    /// For the loaded file: what its tabs and hosts would run or open, and
    /// the hosts its trusted keys are for.
    notes: Vec<String>,
    key_hosts: Vec<String>,
    im: [bool; 5],
    im_secrets: bool,
    im_pw: Entity<InputState>,
    message: Option<(SharedString, bool)>,
}

const PARTS: [&str; 5] = ["Settings", "SSH hosts and snippets", "Workspaces", "Trusted host keys", "Themes"];

impl BackupView {
    pub fn new(app: WeakEntity<TailApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pw = |ph: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(ph));
        BackupView {
            app,
            ex: [true; 5],
            ex_secrets: false,
            ex_pw: pw("Export password", window, cx),
            ex_pw2: pw("Repeat the password", window, cx),
            loaded: None,
            notes: Vec::new(),
            key_hosts: Vec::new(),
            im: [true; 5],
            im_secrets: true,
            im_pw: pw("Password used when exporting", window, cx),
            message: None,
        }
    }

    fn msg(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.message = Some((text.into(), error));
        cx.notify();
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut secrets = None;
        if self.ex_secrets {
            let (a, b) = (self.ex_pw.read(cx).value().to_string(), self.ex_pw2.read(cx).value().to_string());
            if a.len() < 8 {
                return self.msg("Use an export password of at least 8 characters", true, cx);
            }
            if a != b {
                return self.msg("The two passwords differ", true, cx);
            }
            secrets = Some(a);
        }
        let opts = ExportOptions { settings: self.ex[0], hosts: self.ex[1], workspaces: self.ex[2], known_hosts: self.ex[3], themes: self.ex[4], secrets_password: secrets };
        let dir = std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Documents")).filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir);
        let suggested = format!("tailpane-settings.{}", bundle::EXTENSION);
        let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = rx.await else { return };
            if path.extension().is_none() {
                path.set_extension(bundle::EXTENSION);
            }
            let res = cx.background_executor().spawn({
                let path = path.clone();
                async move { bundle::export(&path, &opts) }
            });
            let res = res.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => this.msg(format!("Exported to {}", path.display()), false, cx),
                Err(e) => this.msg(format!("Export failed: {e}"), true, cx),
            });
        })
        .detach();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import Tailpane settings".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| match bundle::read(&path) {
                Ok(b) => {
                    this.im = [b.shared_settings().is_some(), b.hosts.is_some(), !b.all_workspaces().is_empty(), b.known_hosts.is_some(), b.themes.is_some()];
                    this.im_secrets = b.secrets.is_some();
                    this.notes = bundle::import_notes(&b);
                    this.key_hosts = bundle::known_host_names(&b);
                    this.loaded = Some((path, b));
                    this.message = None;
                    cx.notify();
                }
                Err(e) => this.msg(format!("Cannot read {}: {e}", path.display()), true, cx),
            });
        })
        .detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, b)) = self.loaded.clone() else { return };
        let pw = self.im_pw.read(cx).value().to_string();
        let use_secrets = self.im_secrets && b.secrets.is_some();
        if use_secrets && pw.is_empty() {
            return self.msg("Enter the export password, or untick passwords", true, cx);
        }
        let choices = ImportChoices { settings: self.im[0], hosts: self.im[1], workspaces: self.im[2], known_hosts: self.im[3], themes: self.im[4], secrets_password: use_secrets.then_some(pw) };
        self.msg("Importing…", false, cx);
        let task = cx.background_executor().spawn(async move { bundle::apply(&b, &choices) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(report) => {
                    // Pick up what changed in the running window.
                    let hosts = HostsFile::load();
                    let _ = this.app.update(cx, |a, cx| a.set_hosts(hosts, window, cx));
                    if report.settings {
                        let s = tail_app::Settings::load();
                        update_settings(cx, |x| *x = s);
                    }
                    this.im_pw.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    this.msg(report.summary(), false, cx);
                }
                Err(e) => this.msg(format!("Import failed: {e}"), true, cx),
            });
        })
        .detach();
    }
}

impl Render for BackupView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut ex_list = v_flex().gap_1();
        for (i, label) in PARTS.iter().enumerate() {
            ex_list = ex_list.child(Checkbox::new(("ex", i)).label(*label).checked(self.ex[i]).on_change(cx.listener(move |this, v: &bool, _, cx| {
                this.ex[i] = *v;
                cx.notify();
            })));
        }
        let export = v_flex()
            .gap_2()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Export"))
            .child(ex_list)
            .child(Checkbox::new("ex-secrets").label("Include SSH passwords and key passphrases (encrypted)").checked(self.ex_secrets).on_change(cx.listener(|this, v: &bool, _, cx| {
                this.ex_secrets = *v;
                cx.notify();
            })))
            .when(self.ex_secrets, |d| {
                d.child(h_flex().gap_2().child(div().w(px(240.)).child(Input::new(&self.ex_pw).small())).child(div().w(px(240.)).child(Input::new(&self.ex_pw2).small())))
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Secrets are encrypted with this password (Argon2id + XChaCha20-Poly1305). It cannot be recovered; without it the passwords cannot be imported. Other settings in the file are not encrypted."))
            })
            .child(h_flex().child(Button::new("do-export").primary().small().icon(IconName::ArrowDown).label("Export to file…").on_click(cx.listener(|this, _, w, cx| this.export(w, cx)))));

        let import = {
            let mut v = v_flex().gap_2().p_3().rounded(px(8.)).border_1().border_color(theme.border).child(div().font_weight(FontWeight::SEMIBOLD).child("Import"));
            v = v.child(h_flex().gap_2().items_center().child(Button::new("choose").small().outline().icon(IconName::FolderOpen).label("Choose file…").on_click(cx.listener(|this, _, w, cx| this.choose(w, cx)))).when_some(self.loaded.as_ref(), |d, (p, b)| {
                d.child(div().text_sm().text_color(theme.muted_foreground).child(format!("{} (from Tailpane {})", p.display(), b.app_version)))
            }));
            if let Some((_, b)) = &self.loaded {
                let present = [
                    b.shared_settings().map(|_| if b.settings.is_some() { "shared settings".to_string() } else { "from an older version".to_string() }),
                    b.hosts.as_ref().map(|h| format!("{} hosts, {} snippets", h.hosts.len(), h.snippets.len())),
                    Some(b.all_workspaces()).filter(|w| !w.is_empty()).map(|w| w.iter().map(|e| e.name.clone()).collect::<Vec<_>>().join(", ")),
                    b.known_hosts.as_ref().map(|k| format!("{} keys", k.lines().filter(|l| !l.trim().is_empty()).count())),
                    b.themes.as_ref().map(|t| format!("{} theme files", t.len())),
                ];
                for (i, label) in PARTS.iter().enumerate() {
                    if let Some(detail) = &present[i] {
                        v = v.child(Checkbox::new(("im", i)).label(format!("{label} — {detail}")).checked(self.im[i]).on_change(cx.listener(move |this, val: &bool, _, cx| {
                            this.im[i] = *val;
                            cx.notify();
                        })));
                    }
                }
                if (self.im[1] || self.im[2]) && !self.notes.is_empty() {
                    const SHOWN: usize = 12;
                    let mut list = v_flex()
                        .gap_1()
                        .p_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.warning)
                        .text_sm()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child("Check before importing: these tabs and hosts run commands, connect to servers or open network paths"))
                        .child(div().text_xs().text_color(theme.muted_foreground).child("Imported tabs like these do not start by themselves: each shows what it does and a Run button."));
                    for n in self.notes.iter().take(SHOWN) {
                        list = list.child(div().font_family("Cascadia Mono").text_xs().child(n.clone()));
                    }
                    if self.notes.len() > SHOWN {
                        list = list.child(div().text_xs().text_color(theme.muted_foreground).child(format!("and {} more", self.notes.len() - SHOWN)));
                    }
                    v = v.child(list);
                }
                if self.im[3] && !self.key_hosts.is_empty() {
                    v = v.child(div().text_xs().text_color(theme.muted_foreground).child(format!(
                        "Trusted host keys for: {}. Only import keys from a file you made or trust: Tailpane then connects to these hosts without asking. Keys for hosts that already have one here are skipped.",
                        self.key_hosts.join(", ")
                    )));
                }
                if b.secrets.is_some() {
                    v = v
                        .child(Checkbox::new("im-secrets").label("Passwords and passphrases (encrypted)").checked(self.im_secrets).on_change(cx.listener(|this, val: &bool, _, cx| {
                            this.im_secrets = *val;
                            cx.notify();
                        })))
                        .when(self.im_secrets, |d| d.child(div().w(px(300.)).child(Input::new(&self.im_pw).small())));
                }
                v = v
                    .child(div().text_xs().text_color(theme.muted_foreground).child("Settings replace the current settings. Hosts and snippets that match yours are updated; one with the same name but another server, user, sign-in or command is added as \"(imported)\", so your saved passwords stay with your hosts. Passwords are imported with their hosts. Workspaces are added (\"Name (imported)\" if the name is taken). Themes with the same name are replaced."))
                    .child(h_flex().child(Button::new("do-import").primary().small().label("Import").on_click(cx.listener(|this, _, w, cx| this.import(w, cx)))));
            }
            v
        };

        v_flex()
            .gap_3()
            .child(div().text_sm().text_color(theme.muted_foreground).child("Move Tailpane to another PC or keep a backup: one .tailpane file with your settings, hosts, workspaces and themes."))
            .child(export)
            .child(import)
            .when_some(self.message.clone(), |d, (m, err)| d.child(div().text_sm().text_color(if err { theme.danger } else { theme.foreground }).child(m)))
    }
}
