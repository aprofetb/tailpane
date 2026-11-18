//! Session info dialog: what a tab shows and how it is read. Updates live
//! while open (status, size, line count).

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::remote::{AuthMethod, render_template, render_template_readable};
use tail_app::{Session, SessionId, SourceSpec};
use tail_core::Snapshot;

use crate::app::{TailApp, fmt_bytes, fmt_num};

/// Everything the dialog shows, gathered from the app in one read.
pub struct InfoData {
    pub session: Session,
    /// The file shown now (file tabs, and the file a rotating tab follows).
    pub current_file: Option<std::path::PathBuf>,
    pub title: String,
    pub snapshot: Option<Snapshot>,
    pub opened_at: String,
    pub follow: bool,
    pub wrap: bool,
    pub zoom: f32,
    pub filtered_rows: Option<usize>,
    pub host: Option<tail_app::HostProfile>,
    pub spool_cap_mb: u64,
    pub poll_ms: u64,
}

pub struct InfoView {
    app: WeakEntity<TailApp>,
    id: SessionId,
    _sub: Option<Subscription>,
}

impl InfoView {
    fn new(app: Entity<TailApp>, id: SessionId, cx: &mut Context<Self>) -> Self {
        // Re-render whenever the app does (new lines, status changes).
        let sub = cx.observe(&app, |_, _, cx| cx.notify());
        InfoView { app: app.downgrade(), id, _sub: Some(sub) }
    }
}

pub fn open(app: &mut TailApp, id: SessionId, window: &mut Window, cx: &mut Context<TailApp>) {
    let title = app.session_title(&id);
    let me = cx.entity();
    let view = cx.new(|cx| InfoView::new(me.clone(), id.clone(), cx));
    window.open_dialog(cx, move |d, _, _| {
        let (me, id) = (me.clone(), id.clone());
        d.title(format!("Session info — {title}"))
            .w(px(760.))
            .child(view.clone())
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(Button::new("info-edit").icon(Icon::empty().path("icons/pencil.svg")).label("Edit…").on_click(move |_, w, cx| {
                        w.close_dialog(cx);
                        me.update(cx, |a, cx| crate::dialogs::edit_session(a, id.clone(), w, cx));
                    }))
                    .child(Button::new("info-close").primary().label("Close").on_click(|_, w, cx| w.close_dialog(cx))),
            )
    });
}

/// One "label: value" row, with an optional copy button.
fn row(label: &'static str, value: impl Into<SharedString>, copy: bool, mono: bool, cx: &App) -> AnyElement {
    let value: SharedString = value.into();
    row_copying(label, value.clone(), if copy { Some(value) } else { None }, mono, cx)
}

/// A row whose copy button copies `copied` (e.g. the command as sent, while
/// the row shows it readable).
fn row_copying(label: &'static str, value: SharedString, copied: Option<SharedString>, mono: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let copy = copied.is_some();
    let v2 = copied.unwrap_or_default();
    h_flex()
        .w_full()
        .gap_3()
        .py_1()
        .items_start()
        .border_b_1()
        .border_color(theme.border)
        .child(div().w(px(170.)).flex_none().text_sm().text_color(theme.muted_foreground).child(label))
        .child(div().flex_1().min_w_0().text_sm().when(mono, |d| d.font_family("Cascadia Mono")).child(value.clone()))
        .when(copy && !value.is_empty(), |d| {
            d.child(Button::new(SharedString::from(format!("copy-{label}"))).xsmall().ghost().icon(IconName::Copy).tooltip("Copy").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(v2.to_string()))))
        })
        .into_any_element()
}

fn section(title: &'static str, cx: &App) -> AnyElement {
    div().pt_3().pb_1().text_xs().text_color(cx.theme().muted_foreground).child(title.to_uppercase()).into_any_element()
}

fn file_times(path: &std::path::Path) -> (String, String) {
    match std::fs::metadata(path) {
        Ok(m) => {
            let size = fmt_bytes(m.len());
            let modified = m.modified().ok().and_then(|t| t.elapsed().ok()).map(|e| ago(e.as_secs())).unwrap_or_default();
            (size, modified)
        }
        Err(e) => (format!("not available ({e})"), String::new()),
    }
}

fn ago(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s ago"),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h {} min ago", secs / 3600, (secs % 3600) / 60),
        _ => format!("{} days ago", secs / 86_400),
    }
}

impl Render for InfoView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else { return div().child("The window is closing.").into_any_element() };
        let Some(d) = app.read(cx).info_data(&self.id, cx) else {
            return div().text_sm().child("This tab has been closed.").into_any_element();
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        let kind = match &d.session.spec {
            SourceSpec::File { .. } => "Local or network file",
            SourceSpec::Rotating { .. } => "Rotating log (newest file matching a pattern)",
            SourceSpec::Ssh { .. } => "Remote command over SSH",
            SourceSpec::Command { .. } => "Local command",
        };
        rows.push(section("Session", cx));
        rows.push(row("Tab title", d.title.clone(), false, false, cx));
        rows.push(row("Type", kind, false, false, cx));
        if let Some(s) = &d.snapshot {
            rows.push(row("Status", s.status.label(), false, false, cx));
        }
        rows.push(row("Opened", d.opened_at.clone(), false, false, cx));

        match &d.session.spec {
            SourceSpec::File { path } => {
                rows.push(section("File", cx));
                rows.push(row("Path", path.display().to_string(), true, true, cx));
                let (size, modified) = file_times(path);
                rows.push(row("Size on disk", size, false, false, cx));
                if !modified.is_empty() {
                    rows.push(row("Last changed", modified, false, false, cx));
                }
                rows.push(row("Checked every", format!("{} ms while on screen", d.poll_ms), false, false, cx));
            }
            SourceSpec::Rotating { folder, pattern } => {
                rows.push(section("Rotating log", cx));
                rows.push(row("Folder", folder.display().to_string(), true, true, cx));
                rows.push(row("Pattern", pattern.clone(), true, true, cx));
                rows.push(row("Picks", "the last matching file in name order; switches when a later one appears", false, false, cx));
                match &d.current_file {
                    Some(path) => {
                        rows.push(row("Following now", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), true, true, cx));
                        let (size, modified) = file_times(path);
                        rows.push(row("Size on disk", size, false, false, cx));
                        if !modified.is_empty() {
                            rows.push(row("Last changed", modified, false, false, cx));
                        }
                    }
                    None => rows.push(row("Following now", "no matching file yet", false, false, cx)),
                }
                rows.push(row("Checked every", format!("{} ms while on screen; the folder once a second", d.poll_ms), false, false, cx));
            }
            SourceSpec::Ssh { host_id, snippet_name, template, params } => {
                rows.push(section("Remote", cx));
                match &d.host {
                    Some(h) => {
                        rows.push(row("Host profile", h.name.clone(), false, false, cx));
                        rows.push(row("Address", format!("{}:{}", h.host, h.port), true, true, cx));
                        rows.push(row("User", h.user.clone(), true, true, cx));
                        rows.push(row(
                            "Authentication",
                            match &h.auth {
                                AuthMethod::Password => "Password (Windows Credential Manager)".to_string(),
                                AuthMethod::KeyFile { path } => format!("Key file {}", path.display()),
                            },
                            false,
                            false,
                            cx,
                        ));
                        rows.push(row("Keepalive", if h.keepalive_secs == 0 { "off".to_string() } else { format!("every {} s", h.keepalive_secs) }, false, false, cx));
                    }
                    None => rows.push(row("Host profile", format!("deleted ({host_id})"), false, false, cx)),
                }
                rows.push(row("Snippet", snippet_name.clone().unwrap_or_else(|| "(custom command)".into()), false, false, cx));
                rows.push(row("Template", template.clone(), true, true, cx));
                let mut ps: Vec<String> = params.iter().map(|(k, v)| format!("{k} = {v}")).collect();
                ps.sort();
                if !ps.is_empty() {
                    rows.push(row("Parameters", ps.join("\n"), true, true, cx));
                }
                // Shown readable; the copy button copies the command as sent.
                let again = tail_ssh::reconnect_params(params);
                rows.push(row_copying("Command run", render_template_readable(template, params).into(), Some(render_template(template, params).into()), true, cx));
                rows.push(row_copying("On reconnect", render_template_readable(template, &again).into(), Some(render_template(template, &again).into()), true, cx));
                rows.push(row("Output buffer", format!("up to {} MB on disk (oldest half dropped when full)", d.spool_cap_mb), false, false, cx));
            }
            SourceSpec::Command { command_line } => {
                rows.push(section("Command", cx));
                rows.push(row("Command line", command_line.clone(), true, true, cx));
                rows.push(row("Runs as", format!("cmd.exe /D /S /C \"{command_line}\" (no window)"), true, true, cx));
                rows.push(row("Output buffer", format!("up to {} MB on disk (oldest half dropped when full)", d.spool_cap_mb), false, false, cx));
            }
        }

        if let Some(s) = &d.snapshot {
            rows.push(section("Content", cx));
            let mut lines = fmt_num(s.dropped_lines + s.line_count);
            if s.dropped_lines > 0 {
                lines.push_str(&format!(" ({} older lines dropped from the buffer)", fmt_num(s.dropped_lines)));
            }
            rows.push(row("Lines", lines, false, false, cx));
            rows.push(row("Read", fmt_bytes(s.bytes), false, false, cx));
            rows.push(row("Encoding", format!("{}{}", s.encoding.name().to_uppercase(), if d.session.encoding.is_some() { " (set for this tab)" } else { " (detected / default)" }), false, false, cx));
            if s.partial_start {
                rows.push(row("Loaded from", "the end of the file (setting: load only the last N MB)", false, false, cx));
            }
            if s.reset_epoch > 0 {
                rows.push(row("Reloads", format!("{} (last: {:?})", s.reset_epoch, s.last_reset), false, false, cx));
            }
            if let Some(p) = s.indexing {
                rows.push(row("Indexing", format!("{:.0}%", p * 100.0), false, false, cx));
            }
        }

        rows.push(section("View", cx));
        rows.push(row("Following", if d.follow { "yes" } else { "paused" }, false, false, cx));
        rows.push(row("Wrap / zoom", format!("{} · {:.0}%", if d.wrap { "wrapping" } else { "no wrap" }, d.zoom * 100.0), false, false, cx));
        if let Some(n) = d.filtered_rows {
            rows.push(row("Filter", format!("{} — {} lines shown", d.session.filter.as_ref().map(|f| f.summary()).unwrap_or_default(), fmt_num(n as u64)), false, false, cx));
        }

        let reveal = d.current_file.clone();
        v_flex()
            .id("info-body")
            .max_h(px(560.))
            .overflow_y_scroll()
            .children(rows)
            .when_some(reveal, |el, p| {
                el.child(h_flex().pt_3().child(Button::new("reveal").small().outline().icon(IconName::FolderOpen).label("Reveal in Explorer").on_click(move |_, _, cx| cx.reveal_path(&p))))
            })
            .into_any_element()
    }
}
