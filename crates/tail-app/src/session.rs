//! Sessions (one per tab) and the workspace that is restored on start.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::layout::LayoutNode;

pub type SessionId = String;

/// What a tab shows and how to reopen it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceSpec {
    /// A local file or a network share path.
    File { path: PathBuf },
    /// A rotating log whose name changes (e.g. `catalina.2026-11-18.log`):
    /// the last file, in name order, in `folder` matching `pattern`.
    Rotating { folder: PathBuf, pattern: String },
    /// A command run over SSH; its output is the stream.
    Ssh {
        host_id: String,
        /// Snippet the command came from (for display; the command is stored resolved).
        #[serde(default)]
        snippet_name: Option<String>,
        /// Template with `{placeholders}`.
        template: String,
        #[serde(default)]
        params: HashMap<String, String>,
    },
    /// A local command (`cmd.exe /C ...`).
    Command { command_line: String },
}

impl SourceSpec {
    pub fn is_remote(&self) -> bool {
        matches!(self, SourceSpec::Ssh { .. })
    }

    /// Whether opening this source does more than read a local file: runs a
    /// command, connects over SSH, or opens a network path (Windows then
    /// signs in to that server). Tabs like this start held when imported.
    pub fn needs_trust(&self) -> bool {
        match self {
            SourceSpec::File { path } => is_network_path(path),
            SourceSpec::Rotating { folder, .. } => is_network_path(folder),
            SourceSpec::Ssh { .. } | SourceSpec::Command { .. } => true,
        }
    }

    /// What opening this source does, for the user to check before it runs
    /// (completes "Starting it will: ...").
    pub fn trust_note(&self, hosts: &crate::remote::HostsFile) -> String {
        match self {
            SourceSpec::File { path } => format!("open the network path {}", path.display()),
            SourceSpec::Rotating { folder, pattern } => format!("open the network folder {} (files matching {pattern})", folder.display()),
            SourceSpec::Command { command_line } => format!("run this command on this PC:\n{command_line}"),
            SourceSpec::Ssh { host_id, template, params, .. } => {
                let target = match hosts.host(host_id) {
                    Some(h) => format!("{} ({}@{}:{})", h.name, h.user, h.host, h.port),
                    None => "a host that is not set up here".to_string(),
                };
                format!("connect to {target} and run:\n{}", crate::remote::render_template_readable(template, params))
            }
        }
    }
}

/// A path Windows reaches over the network (`\\server\share\...`): any
/// `\\` path except a local drive written as `\\?\C:\...`.
pub fn is_network_path(p: &std::path::Path) -> bool {
    let s = p.to_string_lossy().replace('/', "\\");
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        return !(b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':');
    }
    s.starts_with(r"\\")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub spec: SourceSpec,
    /// User-chosen tab title; `None` = derived from the source.
    #[serde(default)]
    pub title: Option<String>,
    /// Per-session encoding override (`None` = settings default).
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default = "yes")]
    pub follow: bool,
    /// The line filter (text and options), restored with the session.
    #[serde(default, deserialize_with = "filter_compat")]
    pub filter: Option<FilterState>,
    /// Wrap long lines in this tab (`None` = the setting).
    #[serde(default)]
    pub wrap: Option<bool>,
    /// Text zoom of this tab (1.0 = the font size setting).
    #[serde(default = "one")]
    pub zoom: f32,
    /// Show the lines as they are in the log, ignoring "Shorten lines" rules.
    #[serde(default)]
    pub original_lines: bool,
    /// Color of the bar beside the title (`"accent1"`..`"accent6"`: the
    /// theme's accent colors), so related logs can be told apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// An imported tab that runs a command, connects over SSH or opens a
    /// network path: it does not start until the user has seen what it does
    /// and clicked Run (see [`SourceSpec::needs_trust`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
}

/// A line filter as the user set it: what to show, what to hide, and how
/// to match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterState {
    /// Show lines containing this (`|` separates alternatives in regex mode).
    pub include: String,
    /// Hide lines containing this.
    pub exclude: String,
    pub case_sensitive: bool,
    pub regex: bool,
    /// Keep the values available when the eye filter is switched off.
    pub disabled: bool,
}

impl FilterState {
    /// No text to filter by.
    pub fn is_empty(&self) -> bool {
        self.include.trim().is_empty() && self.exclude.trim().is_empty()
    }

    /// Short description, e.g. `"ERROR" (regex, match case), not "health"`.
    pub fn summary(&self) -> String {
        let mut opts = Vec::new();
        if self.regex {
            opts.push("regex");
        }
        if self.case_sensitive {
            opts.push("match case");
        }
        let opts = if opts.is_empty() { String::new() } else { format!(" ({})", opts.join(", ")) };
        match (self.include.trim().is_empty(), self.exclude.trim().is_empty()) {
            (false, true) => format!("\"{}\"{opts}", self.include),
            (true, false) => format!("not \"{}\"{opts}", self.exclude),
            _ => format!("\"{}\", not \"{}\"{opts}", self.include, self.exclude),
        }
    }
}

/// Reads a saved filter: an object, or (files from 0.5.1 and older) just the
/// text to show.
fn filter_compat<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<FilterState>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Text(String),
        Full(FilterState),
    }
    Ok(match Option::<Saved>::deserialize(d)? {
        Some(Saved::Text(t)) if !t.trim().is_empty() => Some(FilterState { include: t, ..Default::default() }),
        Some(Saved::Full(f)) => Some(f),
        _ => None,
    })
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl Session {
    pub fn new(spec: SourceSpec) -> Session {
        Session { id: new_id(), spec, title: None, encoding: None, follow: true, filter: None, wrap: None, zoom: 1.0, original_lines: false, color: None, held: false }
    }

    /// Tab title: the custom title, the file name, or the snippet/command.
    pub fn display_title(&self, host_name: impl Fn(&str) -> Option<String>) -> String {
        if let Some(t) = &self.title
            && !t.trim().is_empty()
        {
            return t.clone();
        }
        match &self.spec {
            SourceSpec::File { path } => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string()),
            SourceSpec::Rotating { pattern, .. } => pattern.clone(),
            SourceSpec::Ssh { host_id, params, snippet_name, .. } => {
                let host = host_name(host_id).unwrap_or_else(|| host_id.clone());
                let what = params
                    .get("path")
                    .and_then(|p| p.rsplit(['/', '\\']).next().map(str::to_string))
                    .or_else(|| snippet_name.clone())
                    .unwrap_or_else(|| "ssh".into());
                format!("{host}: {what}")
            }
            SourceSpec::Command { command_line } => {
                let c: String = command_line.chars().take(30).collect();
                format!("$ {c}")
            }
        }
    }

    /// Full description for tooltips.
    pub fn describe(&self) -> String {
        match &self.spec {
            SourceSpec::File { path } => path.display().to_string(),
            SourceSpec::Rotating { folder, pattern } => format!("{} (newest file in name order)", folder.join(pattern).display()),
            SourceSpec::Ssh { template, params, .. } => crate::remote::render_template_readable(template, params),
            SourceSpec::Command { command_line } => command_line.clone(),
        }
    }
}

/// Unique enough for local use: time-based with a process counter.
pub fn new_id() -> SessionId {
    static C: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    format!("{:x}{:04x}", t, C.fetch_add(1, Ordering::Relaxed) & 0xffff)
}

/// Per-view state of a floating card or PiP window (a second view of a tab).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPrefs {
    pub follow: bool,
    /// The line filter.
    #[serde(deserialize_with = "filter_compat")]
    pub filter: Option<FilterState>,
    pub wrap: Option<bool>,
    pub zoom: f32,
    /// Show the lines as they are in the log, ignoring "Shorten lines" rules.
    pub original_lines: bool,
}

impl Default for ViewPrefs {
    fn default() -> Self {
        ViewPrefs { follow: true, filter: None, wrap: None, zoom: 1.0, original_lines: false }
    }
}

/// Position and size in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A floating copy of a tab, drawn over the grid (position relative to the grid area).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloatPane {
    pub id: u64,
    pub session: SessionId,
    /// Position and size when not expanded.
    pub rect: Rect,
    /// Fills the grid area (with a small margin) instead of `rect`.
    #[serde(default)]
    pub expanded: bool,
    #[serde(default)]
    pub view: ViewPrefs,
}

/// What makes a PiP window flash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlashOn {
    /// Any new line in the log, shown or not.
    AnyLine,
    /// Only new lines the PiP shows (lines matching its filter; all new
    /// lines when it has no filter).
    #[default]
    Shown,
}

/// A picture-in-picture window: a tab in a small always-on-top window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipPane {
    pub id: u64,
    pub session: SessionId,
    /// Screen position and size (`None` = default corner).
    #[serde(default)]
    pub rect: Option<Rect>,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default = "yes")]
    pub flash: bool,
    #[serde(default)]
    pub flash_on: FlashOn,
    #[serde(default)]
    pub view: ViewPrefs,
}

/// What is open right now: tab order, grid, and which tab is active.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Workspace {
    /// Tab order.
    pub sessions: Vec<Session>,
    pub layout: LayoutNode,
    pub active: Option<SessionId>,
    /// Floating copies of tabs over the grid.
    pub floats: Vec<FloatPane>,
    /// Picture-in-picture windows.
    pub pips: Vec<PipPane>,
}

impl Workspace {
    /// A free id for a new floating card or PiP window.
    pub fn next_extra_id(&self) -> u64 {
        self.floats.iter().map(|f| f.id).chain(self.pips.iter().map(|p| p.id)).max().unwrap_or(0) + 1
    }
}

impl Workspace {
    pub fn load() -> Workspace {
        let mut w: Workspace = crate::store::load_or_default(&crate::paths::workspace_file());
        w.repair();
        w
    }

    pub fn save(&self) -> anyhow::Result<()> {
        crate::store::save(&crate::paths::workspace_file(), self)
    }

    pub fn repair(&mut self) {
        for s in &mut self.sessions {
            if let SourceSpec::Ssh { template, .. } = &mut s.spec {
                crate::remote::upgrade_template(template);
            }
        }
        let mut seen = std::collections::HashSet::new();
        self.sessions.retain(|s| seen.insert(s.id.clone()));
        self.layout.repair(&self.sessions);
        let ids: std::collections::HashSet<&str> = self.sessions.iter().map(|s| s.id.as_str()).collect();
        self.floats.retain(|f| ids.contains(f.session.as_str()));
        self.pips.retain(|p| ids.contains(p.session.as_str()));
        if self.active.as_ref().is_some_and(|a| !self.sessions.iter().any(|s| &s.id == a)) {
            self.active = None;
        }
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn session_mut(&mut self, id: &str) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// Adds a session at the end of the tab list.
    pub fn add(&mut self, s: Session) -> SessionId {
        let id = s.id.clone();
        self.sessions.push(s);
        id
    }

    /// Closes a tab: removes it from the list and from the grid.
    pub fn remove(&mut self, id: &str) {
        self.sessions.retain(|s| s.id != id);
        self.layout.clear_session(id);
        self.floats.retain(|f| f.session != id);
        self.pips.retain(|p| p.session != id);
        if self.active.as_deref() == Some(id) {
            self.active = None;
        }
    }

    /// Moves a tab to a new position in the tab list.
    pub fn reorder(&mut self, id: &str, to: usize) {
        if let Some(from) = self.sessions.iter().position(|s| s.id == id) {
            let s = self.sessions.remove(from);
            let to = to.min(self.sessions.len());
            self.sessions.insert(to, s);
        }
    }

    /// A workspace made from a layout saved by versions before 0.5.
    pub fn from_saved(l: crate::layout::SavedLayout) -> Workspace {
        let active = l.layout.panes().iter().find_map(|p| p.1.cloned());
        let mut w = Workspace { sessions: l.sessions, layout: l.layout, active, ..Default::default() };
        w.repair();
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{DropZone, SavedLayout};

    #[test]
    fn workspace_round_trip_and_old_saved_layouts() {
        crate::with_test_home(|_| workspace_round_trip_body());
    }

    fn workspace_round_trip_body() {
        let mut w = Workspace::default();
        let a = w.add(Session::new(SourceSpec::File { path: "C:\\logs\\a.log".into() }));
        let b = w.add(Session::new(SourceSpec::Ssh { host_id: "h1".into(), snippet_name: Some("tail".into()), template: "tail -F {path}".into(), params: [("path".to_string(), "/var/log/x".to_string())].into() }));
        w.layout.set_session(1, Some(a.clone()));
        w.layout.move_session(&b, 1, DropZone::Right, 2);
        w.save().unwrap();
        assert_eq!(Workspace::load().layout, w.layout);
        // A layout saved by an older version becomes a workspace with the same grid.
        let old = SavedLayout { name: "My grid: prod".into(), sessions: w.sessions.clone(), layout: w.layout.clone() };
        let back = Workspace::from_saved(serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap());
        assert_eq!(back.sessions, w.sessions);
        assert_eq!(back.layout, w.layout);
        assert_eq!(back.session(&b).unwrap().display_title(|_| Some("prod".into())), "prod: x");
        // Old workspace files with a layout name still load.
        let with_old_field: Workspace = serde_json::from_str(r#"{"sessions":[],"layout_name":"x"}"#).unwrap();
        assert!(with_old_field.sessions.is_empty());
    }

    #[test]
    fn floats_and_pips_follow_their_tab() {
        let mut w = Workspace::default();
        let a = w.add(Session::new(SourceSpec::Command { command_line: "a".into() }));
        let b = w.add(Session::new(SourceSpec::Command { command_line: "b".into() }));
        w.floats.push(FloatPane { id: 1, session: a.clone(), rect: Rect { x: 1.0, y: 2.0, w: 300.0, h: 200.0 }, expanded: true, view: ViewPrefs::default() });
        w.pips.push(PipPane { id: 2, session: a.clone(), rect: None, opacity: 0.8, flash: true, flash_on: FlashOn::Shown, view: ViewPrefs { filter: Some(FilterState { include: "ERROR|WARN".into(), exclude: "health".into(), case_sensitive: true, regex: true, ..Default::default() }), ..Default::default() } });
        w.pips.push(PipPane { id: 3, session: b.clone(), rect: None, opacity: 1.0, flash: false, flash_on: FlashOn::AnyLine, view: ViewPrefs::default() });
        assert_eq!(w.next_extra_id(), 4);
        // Saved and loaded unchanged; older files without these fields load too.
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&json).unwrap(), w);
        let old: Workspace = serde_json::from_str(r#"{"sessions":[],"pips":[{"id":1,"session":"x"}]}"#).unwrap();
        assert_eq!(old.pips[0].opacity, 1.0);
        assert!(old.pips[0].flash && old.pips[0].view.follow);
        // Closing a tab closes its floating copies and PiP windows.
        w.remove(&a);
        assert!(w.floats.is_empty());
        assert_eq!(w.pips.len(), 1);
        // Repair drops entries for tabs that no longer exist.
        w.sessions.clear();
        w.repair();
        assert!(w.pips.is_empty());
    }

    #[test]
    fn network_paths_and_what_needs_trust() {
        use std::path::Path;
        assert!(is_network_path(Path::new(r"\\srv\share\a.log")));
        assert!(is_network_path(Path::new("//srv/share/a.log")));
        assert!(is_network_path(Path::new(r"\\?\UNC\srv\share\a.log")));
        assert!(!is_network_path(Path::new(r"\\?\C:\logs\a.log")));
        assert!(!is_network_path(Path::new(r"C:\logs\a.log")));
        assert!(!is_network_path(Path::new(r"Z:\logs\a.log")));
        assert!(!SourceSpec::File { path: r"C:\a.log".into() }.needs_trust());
        assert!(SourceSpec::File { path: r"\\srv\s\a.log".into() }.needs_trust());
        assert!(SourceSpec::Rotating { folder: r"\\srv\s".into(), pattern: "*.log".into() }.needs_trust());
        assert!(SourceSpec::Command { command_line: "x".into() }.needs_trust());
        // Held is saved only when set; old files load as not held.
        let mut s = Session::new(SourceSpec::Command { command_line: "x".into() });
        assert!(!serde_json::to_string(&s).unwrap().contains("held"));
        s.held = true;
        let back: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back.held);
    }

    #[test]
    fn tab_color_is_saved_and_old_files_have_none() {
        crate::with_test_home(|_| {
            let mut w = Workspace::default();
            let a = w.add(Session::new(SourceSpec::Command { command_line: "api-1".into() }));
            let b = w.add(Session::new(SourceSpec::Command { command_line: "api-2".into() }));
            let c = w.add(Session::new(SourceSpec::Command { command_line: "worker".into() }));
            w.session_mut(&a).unwrap().color = Some("accent3".into());
            w.session_mut(&b).unwrap().color = Some("accent3".into());
            w.session_mut(&c).unwrap().color = Some("accent1".into());
            w.save().unwrap();
            let back = Workspace::load();
            assert_eq!(back.session(&a).unwrap().color.as_deref(), Some("accent3"));
            assert_eq!(back.session(&b).unwrap().color.as_deref(), Some("accent3"));
            assert_eq!(back.session(&c).unwrap().color.as_deref(), Some("accent1"));
            // Clearing one leaves the other.
            let mut w = back;
            w.session_mut(&a).unwrap().color = None;
            w.save().unwrap();
            let back = Workspace::load();
            assert_eq!(back.session(&a).unwrap().color, None);
            assert_eq!(back.session(&b).unwrap().color.as_deref(), Some("accent3"));
            // No color is not written; files without the field load with none.
            assert!(!serde_json::to_string(back.session(&a).unwrap()).unwrap().contains("color"));
            let old: Session = serde_json::from_str(r#"{"id":"a","spec":{"kind":"command","command_line":"x"}}"#).unwrap();
            assert_eq!(old.color, None);
        });
    }

    #[test]
    fn filters_keep_their_options_and_old_files_still_load() {
        let f = FilterState { include: "err(or)?".into(), exclude: "health".into(), case_sensitive: true, regex: true, ..Default::default() };
        let mut s = Session::new(SourceSpec::Command { command_line: "x".into() });
        s.filter = Some(f.clone());
        let back: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.filter, Some(f));
        // 0.5.1 and older saved only the text to show.
        let old: Session = serde_json::from_str(r#"{"id":"a","spec":{"kind":"command","command_line":"x"},"filter":"ERROR"}"#).unwrap();
        assert_eq!(old.filter, Some(FilterState { include: "ERROR".into(), ..Default::default() }));
        let none: Session = serde_json::from_str(r#"{"id":"a","spec":{"kind":"command","command_line":"x"},"filter":null}"#).unwrap();
        assert_eq!(none.filter, None);
        let prefs: ViewPrefs = serde_json::from_str(r#"{"filter":"WARN"}"#).unwrap();
        assert_eq!(prefs.filter.unwrap().include, "WARN");
        assert_eq!(FilterState { include: "a".into(), exclude: "b".into(), case_sensitive: false, regex: true, ..Default::default() }.summary(), "\"a\", not \"b\" (regex)");
    }

    #[test]
    fn disabled_filters_survive_workspace_save_even_with_only_options() {
        for include in ["", "WARN|ERROR"] {
            let filter = FilterState {
                include: include.into(),
                exclude: if include.is_empty() { String::new() } else { "heartbeat".into() },
                case_sensitive: true,
                regex: true,
                disabled: true,
            };
            let prefs = ViewPrefs { filter: Some(filter.clone()), ..Default::default() };
            let restored: ViewPrefs = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
            assert_eq!(restored.filter, Some(filter));
        }
    }

    #[test]
    fn remove_and_reorder() {
        let mut w = Workspace::default();
        let ids: Vec<_> = (0..3).map(|i| w.add(Session::new(SourceSpec::Command { command_line: format!("c{i}") }))).collect();
        w.layout.set_session(1, Some(ids[1].clone()));
        w.reorder(&ids[2], 0);
        assert_eq!(w.sessions[0].id, ids[2]);
        w.remove(&ids[1]);
        assert_eq!(w.layout.session_in(1), None);
        assert_eq!(w.sessions.len(), 2);
    }

    #[test]
    fn rotating_spec_is_saved_and_titled_by_its_pattern() {
        let s = Session::new(SourceSpec::Rotating { folder: r"C:\tomee\logs".into(), pattern: "catalina.*.log".into() });
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""kind":"rotating""#), "{json}");
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert_eq!(s.display_title(|_| None), "catalina.*.log");
    }
}
