//! Where Tailpane keeps its files.

use std::path::PathBuf;

/// `%APPDATA%\Tailpane`, or `TAILPANE_HOME` when set (portable mode / tests).
pub fn config_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("TAILPANE_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir());
    base.join("Tailpane")
}

pub fn settings_file() -> PathBuf {
    config_dir().join("settings.json")
}
pub fn workspace_file() -> PathBuf {
    config_dir().join("workspace.json")
}
pub fn layouts_dir() -> PathBuf {
    config_dir().join("layouts")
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
