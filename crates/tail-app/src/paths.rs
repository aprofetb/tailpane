//! Where Tailpane keeps its files.
//!
//! Shared: settings, SSH hosts, known hosts, themes.
//! Per workspace (`workspaces\<name>\`): its tabs and grid (`workspace.json`)
//! and its name and accent colour (`info.json`).

use std::path::PathBuf;
use std::sync::RwLock;

static WORKSPACE: RwLock<Option<String>> = RwLock::new(None);

/// `%APPDATA%\Tailpane`, or `TAILPANE_HOME` when set (portable mode / tests).
pub fn config_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("TAILPANE_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Tailpane")
}

/// Selects the workspace this process shows (one per process).
pub fn set_workspace(name: &str) {
    *WORKSPACE.write().unwrap() = Some(name.to_string());
}

/// The workspace this process shows (`Default` until one is selected).
pub fn workspace() -> String {
    WORKSPACE.read().unwrap().clone().unwrap_or_else(|| crate::workspaces::DEFAULT.to_string())
}

pub fn workspaces_dir() -> PathBuf {
    config_dir().join("workspaces")
}

pub fn workspace_dir(name: &str) -> PathBuf {
    workspaces_dir().join(crate::store::safe_file_stem(name))
}

/// Settings shared by all workspaces.
pub fn settings_file() -> PathBuf {
    config_dir().join("settings.json")
}
/// Tabs and grid of the workspace this process shows.
pub fn workspace_file() -> PathBuf {
    workspace_dir(&workspace()).join("workspace.json")
}
/// Files handed over by a second launch ("Open with") for this workspace.
pub fn inbox_dir() -> PathBuf {
    workspace_dir(&workspace()).join("inbox")
}
pub fn app_state_file() -> PathBuf {
    config_dir().join("app.json")
}
pub fn themes_dir() -> PathBuf {
    config_dir().join("themes")
}
pub fn hosts_file() -> PathBuf {
    config_dir().join("hosts.json")
}
pub fn known_hosts_file() -> PathBuf {
    config_dir().join("known_hosts")
}
pub fn log_file() -> PathBuf {
    config_dir().join("tailpane.log")
}

/// Folders of versions before 0.5, read once by `workspaces::migrate`.
pub(crate) fn legacy_profiles_dir() -> PathBuf {
    config_dir().join("profiles")
}
pub(crate) fn legacy_layouts_dir() -> PathBuf {
    config_dir().join("layouts")
}
