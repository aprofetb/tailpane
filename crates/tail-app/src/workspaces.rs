//! Named workspaces: each holds its own tabs, grid, floating copies and
//! picture-in-picture windows, saved automatically. Each open workspace has
//! its own window (one process per workspace); settings are shared.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::paths;

pub const DEFAULT: &str = "Default";

/// Longest workspace name.
pub const MAX_NAME: usize = 40;

/// Accent colours a workspace can use to tell its window apart.
pub const ACCENTS: &[(&str, &str)] = &[
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Amber", "#e2a400"),
    ("Green", "#30a46c"),
    ("Teal", "#12a594"),
    ("Blue", "#0090ff"),
    ("Purple", "#8e4ec6"),
    ("Pink", "#d6409f"),
];

/// App-wide state (`app.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// Workspace used most recently.
    #[serde(alias = "last_profile")]
    pub last_workspace: Option<String>,
    /// Workspace opened when no window is running (`None` = last used).
    #[serde(alias = "startup_profile")]
    pub startup_workspace: Option<String>,
}

impl AppState {
    pub fn load() -> AppState {
        crate::store::load_or_default(&paths::app_state_file())
    }
    pub fn save(&self) -> anyhow::Result<()> {
        crate::store::save(&paths::app_state_file(), self)
    }
    /// Workspace to open when nothing else decides.
    pub fn initial_workspace(&self) -> String {
        self.startup_workspace.clone().or_else(|| self.last_workspace.clone()).filter(|p| exists(p)).unwrap_or_else(|| DEFAULT.to_string())
    }
}

/// `info.json` in a workspace folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Info {
    name: String,
    #[serde(default)]
    accent: Option<String>,
}

fn read_info(dir: &Path) -> Option<Info> {
    let bytes = std::fs::read(dir.join("info.json")).ok()?;
    serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).ok()
}

/// Workspace names, `Default` first, then alphabetical.
pub fn list() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(paths::workspaces_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| read_info(&e.path()).map(|i| i.name).unwrap_or_else(|| e.file_name().to_string_lossy().into_owned()))
        .collect();
    v.sort_by_key(|n| (n != DEFAULT, n.to_lowercase()));
    v.dedup();
    if !v.iter().any(|n| n == DEFAULT) {
        v.insert(0, DEFAULT.to_string());
    }
    v
}

pub fn exists(name: &str) -> bool {
    name == DEFAULT || paths::workspace_dir(name).is_dir()
}

/// The workspace's accent colour (`#rrggbb`), if it has one.
pub fn accent(name: &str) -> Option<String> {
    read_info(&paths::workspace_dir(name)).and_then(|i| i.accent)
}

pub fn set_accent(name: &str, accent: Option<String>) -> anyhow::Result<()> {
    let dir = paths::workspace_dir(name);
    let mut info = read_info(&dir).unwrap_or_else(|| Info { name: name.to_string(), accent: None });
    info.accent = accent;
    crate::store::save(&dir.join("info.json"), &info)
}

/// A free name like "Workspace 2" for a new workspace.
pub fn suggest_name(existing: &[String]) -> String {
    (2..).map(|i| format!("Workspace {i}")).find(|n| validate_name_in(n, existing).is_ok()).unwrap_or_else(|| "Workspace".into())
}

/// `base`, or `base (tag)`, `base (tag 2)`… whichever is free, within the
/// length limit.
fn free_name(base: &str, tag: &str) -> String {
    let list = list();
    let base = base.trim();
    let fit = |suffix: &str| {
        let room = MAX_NAME.saturating_sub(suffix.chars().count());
        let b: String = base.chars().take(room).collect();
        format!("{}{suffix}", b.trim_end())
    };
    if validate_name_in(&fit(""), &list).is_ok() {
        return fit("");
    }
    (1..).map(|i| if i == 1 { fit(&format!(" ({tag})")) } else { fit(&format!(" ({tag} {i})")) }).find(|n| validate_name_in(n, &list).is_ok()).unwrap()
}

/// A free name like "Prod copy" (or "Prod copy 2") for a duplicate.
pub fn duplicate_name(from: &str) -> String {
    let list = list();
    (1..)
        .map(|i| {
            let suffix = if i == 1 { " copy".to_string() } else { format!(" copy {i}") };
            let room = MAX_NAME.saturating_sub(suffix.chars().count());
            let base: String = from.chars().take(room).collect();
            format!("{}{suffix}", base.trim_end())
        })
        .find(|n| validate_name_in(n, &list).is_ok())
        .unwrap()
}

/// Checks a new workspace name. Returns the trimmed name or a reason.
pub fn validate_name(name: &str) -> Result<String, String> {
    validate_name_in(name, &list())
}

fn validate_name_in(name: &str, existing: &[String]) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Enter a name".into());
    }
    if n.chars().count() > MAX_NAME {
        return Err(format!("Use at most {MAX_NAME} characters"));
    }
    // exists() also catches different names that map to the same folder
    // (e.g. "QA?" and "QA_").
    if exists(n) || existing.iter().any(|x| x.to_lowercase() == n.to_lowercase()) {
        return Err(format!("A workspace named \"{n}\" already exists"));
    }
    Ok(n.to_string())
}

/// Creates an empty workspace.
pub fn create(name: &str) -> anyhow::Result<()> {
    let dir = paths::workspace_dir(name);
    std::fs::create_dir_all(&dir)?;
    if read_info(&dir).is_none() {
        crate::store::save(&dir.join("info.json"), &Info { name: name.to_string(), accent: None })?;
    }
    Ok(())
}

/// Writes a workspace's tabs and grid (used by migration and import).
pub fn write(name: &str, ws: &crate::Workspace) -> anyhow::Result<()> {
    create(name)?;
    crate::store::save(&paths::workspace_dir(name).join("workspace.json"), ws)
}

/// Copies a workspace's tabs, grid and accent into a new workspace.
pub fn duplicate(from: &str, to: &str) -> anyhow::Result<()> {
    create(to)?;
    let src = paths::workspace_dir(from).join("workspace.json");
    if src.exists() {
        std::fs::copy(src, paths::workspace_dir(to).join("workspace.json"))?;
    }
    set_accent(to, accent(from))
}

/// Renames a workspace (its folder and display name). The caller must make
/// sure no window shows it.
pub fn rename(from: &str, to: &str) -> anyhow::Result<()> {
    if from == DEFAULT {
        anyhow::bail!("the Default workspace cannot be renamed");
    }
    let old = paths::workspace_dir(from);
    let new = paths::workspace_dir(to);
    if !old.is_dir() {
        anyhow::bail!("workspace \"{from}\" not found");
    }
    let accent = accent(from);
    // Case-only renames map to the same folder on Windows.
    let same = old.to_string_lossy().to_lowercase() == new.to_string_lossy().to_lowercase();
    if same && old != new {
        // Go through a temporary name so the folder's case changes too; put
        // it back if the second step fails (e.g. a file in it is open).
        let tmp = old.with_extension("renaming");
        std::fs::rename(&old, &tmp)?;
        if let Err(e) = std::fs::rename(&tmp, &new) {
            let _ = std::fs::rename(&tmp, &old);
            return Err(e.into());
        }
    } else if !same {
        if new.exists() {
            anyhow::bail!("a workspace named \"{to}\" already exists");
        }
        std::fs::rename(&old, &new)?;
    }
    crate::store::save(&new.join("info.json"), &Info { name: to.to_string(), accent })?;
    let mut st = AppState::load();
    let fix = |v: &mut Option<String>| {
        if v.as_deref() == Some(from) {
            *v = Some(to.to_string());
        }
    };
    fix(&mut st.last_workspace);
    fix(&mut st.startup_workspace);
    st.save()
}

/// Deletes a workspace. The caller must make sure no window shows it.
pub fn delete(name: &str) -> anyhow::Result<()> {
    if name == DEFAULT {
        anyhow::bail!("the Default workspace cannot be deleted");
    }
    let dir = paths::workspace_dir(name);
    if dir.is_dir() {
        std::fs::remove_dir_all(dir)?;
    }
    let mut st = AppState::load();
    if st.last_workspace.as_deref() == Some(name) {
        st.last_workspace = Some(DEFAULT.into());
    }
    if st.startup_workspace.as_deref() == Some(name) {
        st.startup_workspace = None;
    }
    st.save()
}

/// Checks a new name for an existing workspace (allows a case-only change).
pub fn validate_rename(from: &str, to: &str) -> Result<String, String> {
    let n = to.trim();
    if n.to_lowercase() == from.to_lowercase() && n != from && !n.is_empty() {
        return Ok(n.to_string());
    }
    validate_name(n)
}

/// Moves data from older versions into workspaces, once:
/// - 0.2 – 0.4 "profiles" become workspaces (tabs, grid, floating copies,
///   PiP windows); the settings of the profile used last become the shared
///   settings, and each profile's own settings file is kept as a backup;
/// - saved layouts become workspaces (named after the layout);
/// - before 0.2, the single workspace becomes `Default`.
pub fn migrate() {
    let root = paths::config_dir();
    let wdir = paths::workspaces_dir();
    if !wdir.is_dir() {
        let old = paths::legacy_profiles_dir();
        if old.is_dir() {
            let global = paths::settings_file();
            if !global.exists() {
                let last = AppState::load().last_workspace.unwrap_or_else(|| DEFAULT.to_string());
                for name in [last.as_str(), DEFAULT] {
                    let f = old.join(crate::store::safe_file_stem(name)).join("settings.json");
                    if f.exists() {
                        let _ = std::fs::copy(&f, &global);
                        break;
                    }
                }
            }
            if std::fs::rename(&old, &wdir).is_err() {
                // Folder in use: copy what workspaces need instead.
                for e in std::fs::read_dir(&old).into_iter().flatten().flatten() {
                    let to = wdir.join(e.file_name());
                    let _ = std::fs::create_dir_all(&to);
                    for f in ["workspace.json", "profile.json"] {
                        let _ = std::fs::copy(e.path().join(f), to.join(f));
                    }
                }
            }
            for e in std::fs::read_dir(&wdir).into_iter().flatten().flatten() {
                let d = e.path();
                if d.join("profile.json").exists() && !d.join("info.json").exists() {
                    let _ = std::fs::rename(d.join("profile.json"), d.join("info.json"));
                }
                if d.join("settings.json").exists() {
                    let _ = std::fs::rename(d.join("settings.json"), d.join("settings-before-0.5.json"));
                }
            }
        } else {
            // Before profiles: one workspace file at the top of the folder.
            let _ = create(DEFAULT);
            let legacy = root.join("workspace.json");
            if legacy.exists() {
                let _ = std::fs::rename(&legacy, paths::workspace_dir(DEFAULT).join("workspace.json"));
            }
        }
    }
    let _ = create(DEFAULT);

    let ldir = paths::legacy_layouts_dir();
    if ldir.is_dir() {
        for e in std::fs::read_dir(&ldir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&p) else { continue };
            let Ok(l) = serde_json::from_slice::<crate::layout::SavedLayout>(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)) else { continue };
            let name = free_name(&l.name, "layout");
            let _ = write(&name, &crate::Workspace::from_saved(l));
        }
        let _ = std::fs::rename(&ldir, root.join("layouts-before-0.5"));
    }
}

/// A free name for an imported workspace: its own, or "Name (imported)".
pub fn import_name(name: &str) -> String {
    free_name(name, "imported")
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::with_test_home as with_home;

    #[test]
    fn profiles_and_layouts_become_workspaces() {
        with_home(|home| {
            // A 0.4 folder: two profiles with their own settings, a saved layout.
            for (name, theme) in [("Default", "light"), ("Prod", "dark")] {
                let d = home.join("profiles").join(name);
                std::fs::create_dir_all(&d).unwrap();
                std::fs::write(d.join("profile.json"), format!(r#"{{"name":"{name}"}}"#)).unwrap();
                std::fs::write(d.join("settings.json"), format!(r#"{{"theme":"{theme}"}}"#)).unwrap();
                std::fs::write(d.join("workspace.json"), r#"{"sessions":[{"id":"s1","spec":{"kind":"command","command_line":"x"}}],"pips":[{"id":1,"session":"s1"}]}"#).unwrap();
            }
            std::fs::write(home.join("app.json"), r#"{"last_profile":"Prod","startup_profile":"Prod"}"#).unwrap();
            std::fs::create_dir_all(home.join("layouts")).unwrap();
            std::fs::write(home.join("layouts/Prod.json"), r#"{"name":"Prod","sessions":[{"id":"a","spec":{"kind":"command","command_line":"y"}}],"layout":{"type":"pane","id":1,"session":"a"}}"#).unwrap();

            migrate();

            assert_eq!(list(), vec!["Default", "Prod", "Prod (layout)"]);
            // The last-used profile's settings are now shared.
            assert!(std::fs::read_to_string(home.join("settings.json")).unwrap().contains("dark"));
            assert!(home.join("workspaces/Prod/settings-before-0.5.json").exists());
            assert!(!home.join("profiles").exists() && !home.join("layouts").exists());
            // Tabs and PiP windows came along; the layout became a workspace.
            let prod: crate::Workspace = crate::store::load_or_default(&home.join("workspaces/Prod/workspace.json"));
            assert_eq!((prod.sessions.len(), prod.pips.len()), (1, 1));
            let from_layout: crate::Workspace = crate::store::load_or_default(&paths::workspace_dir("Prod (layout)").join("workspace.json"));
            assert_eq!(from_layout.layout.panes()[0].1.map(|s| s.as_str()), Some("a"));
            // Old app.json field names still work.
            let st = AppState::load();
            assert_eq!(st.initial_workspace(), "Prod");
            // Running it again changes nothing.
            migrate();
            assert_eq!(list().len(), 3);
        });
    }

    #[test]
    fn single_workspace_from_before_profiles() {
        with_home(|home| {
            std::fs::write(home.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
            std::fs::write(home.join("workspace.json"), r#"{"sessions":[]}"#).unwrap();
            migrate();
            assert!(home.join("workspaces/Default/workspace.json").exists());
            assert!(home.join("settings.json").exists(), "settings stay shared at the top");
            assert_eq!(list(), vec!["Default"]);
        });
    }

    #[test]
    fn create_duplicate_rename_delete_and_accent() {
        with_home(|home| {
            migrate();
            create("Test").unwrap();
            std::fs::write(home.join("workspaces/Test/workspace.json"), r#"{"sessions":[]}"#).unwrap();
            set_accent("Test", Some("#e5484d".into())).unwrap();
            AppState { last_workspace: Some("Test".into()), startup_workspace: Some("Test".into()) }.save().unwrap();

            duplicate("Test", "Test copy").unwrap();
            assert!(home.join("workspaces/Test copy/workspace.json").exists());
            assert_eq!(accent("Test copy").as_deref(), Some("#e5484d"), "the copy keeps the accent");

            rename("Test", "QA").unwrap();
            assert!(list().contains(&"QA".to_string()) && !list().contains(&"Test".to_string()));
            assert_eq!(accent("QA").as_deref(), Some("#e5484d"), "rename keeps the accent");
            let st = AppState::load();
            assert_eq!((st.last_workspace.as_deref(), st.startup_workspace.as_deref()), (Some("QA"), Some("QA")));
            rename("QA", "qa").unwrap();
            assert!(list().contains(&"qa".to_string()), "case-only rename");
            assert_eq!(validate_rename("qa", "QA").unwrap(), "QA");
            assert!(validate_rename("qa", "Test copy").is_err());
            create("émile").unwrap();
            assert_eq!(validate_rename("émile", "Émile").unwrap(), "Émile");
            // Different names that map to the same folder are rejected.
            create("QA?").unwrap();
            assert!(validate_name("QA_").is_err());
            assert_eq!(duplicate_name("QA?"), "QA? copy");
            let long = "x".repeat(MAX_NAME);
            create(&long).unwrap();
            assert!(duplicate_name(&long).chars().count() <= MAX_NAME);
            assert!(import_name(&long).chars().count() <= MAX_NAME && import_name(&long) != long);
            assert_eq!(suggest_name(&list()), "Workspace 2");
            set_accent("qa", None).unwrap();
            assert_eq!(accent("qa"), None);

            delete("qa").unwrap();
            assert!(!list().contains(&"qa".to_string()));
            let st = AppState::load();
            assert_eq!((st.last_workspace.as_deref(), st.startup_workspace.as_deref()), (Some(DEFAULT), None));
            assert!(delete(DEFAULT).is_err() && rename(DEFAULT, "x").is_err());
            assert!(validate_name("prod ").is_ok() && validate_name("  ").is_err());
        });
    }

    #[test]
    fn initial_workspace_prefers_startup_then_last() {
        with_home(|_| {
            create("Prod").unwrap();
            let s = AppState { last_workspace: Some("Prod".into()), startup_workspace: None };
            assert_eq!(s.initial_workspace(), "Prod");
            let s = AppState { last_workspace: Some("Prod".into()), startup_workspace: Some("Gone".into()) };
            assert_eq!(s.initial_workspace(), DEFAULT, "a deleted startup workspace falls back");
        });
    }
}
