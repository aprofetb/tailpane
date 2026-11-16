//! Where Tailpane keeps its files.
//!
//! Shared by all profiles: SSH hosts, known hosts, saved layouts, themes.
//! Per profile (`profiles\<name>\`): settings and the open workspace.

use std::path::PathBuf;
use std::sync::RwLock;

static PROFILE: RwLock<Option<String>> = RwLock::new(None);

/// `%APPDATA%\Tailpane`, or `TAILPANE_HOME` when set (portable mode / tests).
pub fn config_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("TAILPANE_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Tailpane")
}

/// Selects the profile whose settings and workspace are used from now on.
pub fn set_profile(name: &str) {
    *PROFILE.write().unwrap() = Some(name.to_string());
}

/// The active profile (`Default` until one is selected).
pub fn profile() -> String {
    PROFILE.read().unwrap().clone().unwrap_or_else(|| crate::profiles::DEFAULT.to_string())
}

pub fn profiles_dir() -> PathBuf {
    config_dir().join("profiles")
}

pub fn profile_dir(name: &str) -> PathBuf {
    profiles_dir().join(crate::store::safe_file_stem(name))
}

pub fn settings_file() -> PathBuf {
    profile_dir(&profile()).join("settings.json")
}
pub fn workspace_file() -> PathBuf {
    profile_dir(&profile()).join("workspace.json")
}
/// Files handed over by a second launch ("Open with") for the active profile.
pub fn inbox_dir() -> PathBuf {
    profile_dir(&profile()).join("inbox")
}
pub fn app_state_file() -> PathBuf {
    config_dir().join("app.json")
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
