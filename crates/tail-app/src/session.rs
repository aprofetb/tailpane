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
    /// Last filter text, restored with the session.
    #[serde(default)]
    pub filter: Option<String>,
    /// Wrap long lines in this tab (`None` = the setting).
    #[serde(default)]
    pub wrap: Option<bool>,
    /// Text zoom of this tab (1.0 = the font size setting).
    #[serde(default = "one")]
    pub zoom: f32,
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl Session {
    pub fn new(spec: SourceSpec) -> Session {
        Session { id: new_id(), spec, title: None, encoding: None, follow: true, filter: None, wrap: None, zoom: 1.0 }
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
            SourceSpec::Ssh { template, params, .. } => crate::remote::render_template(template, params),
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
    /// Include text of the line filter.
    pub filter: Option<String>,
    pub wrap: Option<bool>,
    pub zoom: f32,
}

impl Default for ViewPrefs {
    fn default() -> Self {
        ViewPrefs { follow: true, filter: None, wrap: None, zoom: 1.0 }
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
    /// Name of the saved layout this workspace came from, if any.
    pub layout_name: Option<String>,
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

    pub fn to_saved(&self, name: &str) -> crate::layout::SavedLayout {
        crate::layout::SavedLayout { name: name.to_string(), sessions: self.sessions.clone(), layout: self.layout.clone() }
    }

    pub fn from_saved(l: crate::layout::SavedLayout) -> Workspace {
        let active = l.layout.panes().iter().find_map(|p| p.1.cloned());
        let mut w = Workspace { sessions: l.sessions, layout: l.layout, active, layout_name: Some(l.name), ..Default::default() };
        w.repair();
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{DropZone, SavedLayout};

    #[test]
    fn saved_layout_round_trip_keeps_panes_and_sessions() {
        crate::with_test_home(|_| saved_layout_round_trip_body());
    }

    fn saved_layout_round_trip_body() {
        let mut w = Workspace::default();
        let a = w.add(Session::new(SourceSpec::File { path: "C:\\logs\\a.log".into() }));
        let b = w.add(Session::new(SourceSpec::Ssh { host_id: "h1".into(), snippet_name: Some("tail".into()), template: "tail -F {path}".into(), params: [("path".to_string(), "/var/log/x".to_string())].into() }));
        w.layout.set_session(1, Some(a.clone()));
        w.layout.move_session(&b, 1, DropZone::Right, 2);
        w.to_saved("My grid: prod").save().unwrap();
        assert_eq!(SavedLayout::list(), vec!["My grid: prod".to_string()]);
        let back = Workspace::from_saved(SavedLayout::load("My grid: prod").unwrap());
        assert_eq!(back.sessions, w.sessions);
        assert_eq!(back.layout, w.layout);
        assert_eq!(back.session(&b).unwrap().display_title(|_| Some("prod".into())), "prod: x");
        w.save().unwrap();
        assert_eq!(Workspace::load().layout, w.layout);
        SavedLayout::delete("My grid: prod").unwrap();
        assert!(SavedLayout::list().is_empty());
    }

    #[test]
    fn floats_and_pips_follow_their_tab() {
        let mut w = Workspace::default();
        let a = w.add(Session::new(SourceSpec::Command { command_line: "a".into() }));
        let b = w.add(Session::new(SourceSpec::Command { command_line: "b".into() }));
        w.floats.push(FloatPane { id: 1, session: a.clone(), rect: Rect { x: 1.0, y: 2.0, w: 300.0, h: 200.0 }, expanded: true, view: ViewPrefs::default() });
        w.pips.push(PipPane { id: 2, session: a.clone(), rect: None, opacity: 0.8, flash: true, flash_on: FlashOn::Shown, view: ViewPrefs { filter: Some("ERROR".into()), ..Default::default() } });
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
}
