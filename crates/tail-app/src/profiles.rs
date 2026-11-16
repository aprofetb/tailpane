//! Named profiles: separate settings and workspaces (e.g. "Test", "Prod")
//! that can run side by side, one process per profile.

use serde::{Deserialize, Serialize};

pub const DEFAULT: &str = "Default";

/// App-wide state shared by all profiles (`app.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// Profile used most recently.
    pub last_profile: Option<String>,
    /// Profile opened when no instance is running (`None` = last used).
    pub startup_profile: Option<String>,
}

impl AppState {
    pub fn load() -> AppState {
        crate::store::load_or_default(&crate::paths::app_state_file())
    }
    pub fn save(&self) -> anyhow::Result<()> {
        crate::store::save(&crate::paths::app_state_file(), self)
    }
    /// Profile to open when nothing else decides.
    pub fn initial_profile(&self) -> String {
        self.startup_profile.clone().or_else(|| self.last_profile.clone()).filter(|p| exists(p)).unwrap_or_else(|| DEFAULT.to_string())
    }
}

/// Profile names, `Default` first, then alphabetical.
pub fn list() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(crate::paths::profiles_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            // The display name is stored in profile.json; fall back to the folder name.
            let p = e.path().join("profile.json");
            let name = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<ProfileInfo>(&b).ok()).map(|i| i.name);
            name.or_else(|| Some(e.file_name().to_string_lossy().into_owned()))
        })
        .collect();
    v.sort_by_key(|n| (n != DEFAULT, n.to_lowercase()));
    v.dedup();
    if !v.iter().any(|n| n == DEFAULT) {
        v.insert(0, DEFAULT.to_string());
    }
    v
}

pub fn exists(name: &str) -> bool {
    name == DEFAULT || crate::paths::profile_dir(name).is_dir()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ProfileInfo {
    name: String,
}

/// A free name like "Profile 2" for a new profile.
pub fn suggest_name(existing: &[String]) -> String {
    (2..).map(|i| format!("Profile {i}")).find(|n| validate_name_in(n, existing).is_ok()).unwrap_or_else(|| "Profile".into())
}

/// A free name like "Prod copy" (or "Prod copy 2") for a duplicate,
/// within the 40-character limit.
pub fn duplicate_name(from: &str) -> String {
    let list = list();
    (1..)
        .map(|i| {
            let suffix = if i == 1 { " copy".to_string() } else { format!(" copy {i}") };
            let room = 40usize.saturating_sub(suffix.chars().count());
            let base: String = from.chars().take(room).collect();
            format!("{}{suffix}", base.trim_end())
        })
        .find(|n| validate_name_in(n, &list).is_ok())
        .unwrap()
}

/// Checks a new profile name. Returns the trimmed name or a reason.
pub fn validate_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Enter a name".into());
    }
    if n.chars().count() > 40 {
        return Err("Use at most 40 characters".into());
    }
    validate_name_in(n, &list())
}

fn validate_name_in(name: &str, existing: &[String]) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Enter a name".into());
    }
    if n.chars().count() > 40 {
        return Err("Use at most 40 characters".into());
    }
    // exists() also catches different names that map to the same folder
    // (e.g. "QA?" and "QA_").
    if exists(n) || existing.iter().any(|x| x.to_lowercase() == n.to_lowercase()) {
        return Err(format!("A profile named \"{n}\" already exists"));
    }
    Ok(n.to_string())
}

/// Creates the profile folder. New profiles start with the settings of
/// `copy_settings_from` (if given) and an empty workspace.
pub fn create(name: &str, copy_settings_from: Option<&str>) -> anyhow::Result<()> {
    let dir = crate::paths::profile_dir(name);
    std::fs::create_dir_all(&dir)?;
    crate::store::save(&dir.join("profile.json"), &ProfileInfo { name: name.to_string() })?;
    if let Some(src) = copy_settings_from {
        let from = crate::paths::profile_dir(src).join("settings.json");
        if from.exists() {
            std::fs::copy(from, dir.join("settings.json"))?;
        }
    }
    Ok(())
}

/// Copies a profile's settings and open tabs into a new profile.
pub fn duplicate(from: &str, to: &str) -> anyhow::Result<()> {
    create(to, Some(from))?;
    let src = crate::paths::profile_dir(from).join("workspace.json");
    if src.exists() {
        std::fs::copy(src, crate::paths::profile_dir(to).join("workspace.json"))?;
    }
    Ok(())
}

/// Renames a profile (its folder and display name). The caller must make
/// sure it is not running.
pub fn rename(from: &str, to: &str) -> anyhow::Result<()> {
    if from == DEFAULT {
        anyhow::bail!("the Default profile cannot be renamed");
    }
    let old = crate::paths::profile_dir(from);
    let new = crate::paths::profile_dir(to);
    if !old.is_dir() {
        anyhow::bail!("profile \"{from}\" not found");
    }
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
            anyhow::bail!("a profile named \"{to}\" already exists");
        }
        std::fs::rename(&old, &new)?;
    }
    crate::store::save(&new.join("profile.json"), &ProfileInfo { name: to.to_string() })?;
    let mut st = AppState::load();
    let fix = |v: &mut Option<String>| {
        if v.as_deref() == Some(from) {
            *v = Some(to.to_string());
        }
    };
    fix(&mut st.last_profile);
    fix(&mut st.startup_profile);
    st.save()
}

/// Deletes a profile's settings and workspace. The caller must make sure it
/// is not running.
pub fn delete(name: &str) -> anyhow::Result<()> {
    if name == DEFAULT {
        anyhow::bail!("the Default profile cannot be deleted");
    }
    let dir = crate::paths::profile_dir(name);
    if dir.is_dir() {
        std::fs::remove_dir_all(dir)?;
    }
    let mut st = AppState::load();
    if st.last_profile.as_deref() == Some(name) {
        st.last_profile = Some(DEFAULT.into());
    }
    if st.startup_profile.as_deref() == Some(name) {
        st.startup_profile = None;
    }
    st.save()
}

/// Checks a new name for an existing profile (allows a case-only change).
pub fn validate_rename(from: &str, to: &str) -> Result<String, String> {
    let n = to.trim();
    if n.to_lowercase() == from.to_lowercase() && n != from && !n.is_empty() {
        return Ok(n.to_string());
    }
    validate_name(n)
}

/// Moves settings and workspace from the pre-profiles layout (files at the
/// top of the config folder) into the `Default` profile, once.
pub fn migrate_legacy() {
    let root = crate::paths::config_dir();
    let dir = crate::paths::profile_dir(DEFAULT);
    if dir.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = crate::store::save(&dir.join("profile.json"), &ProfileInfo { name: DEFAULT.to_string() });
    for f in ["settings.json", "workspace.json"] {
        let old = root.join(f);
        if old.exists() {
            let _ = std::fs::rename(&old, dir.join(f));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::with_test_home as with_home;

    #[test]
    fn legacy_files_move_into_default_and_profiles_are_listed() {
        with_home(|home| {
            std::fs::write(home.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
            std::fs::write(home.join("workspace.json"), "{}").unwrap();
            migrate_legacy();
            assert!(home.join("profiles/Default/settings.json").exists());
            assert!(!home.join("settings.json").exists());
            create("Prod", Some(DEFAULT)).unwrap();
            create("api test", None).unwrap();
            assert_eq!(list(), vec!["Default", "api test", "Prod"]);
            let copied = std::fs::read_to_string(home.join("profiles/Prod/settings.json")).unwrap();
            assert!(copied.contains("dark"), "new profile starts from the copied settings");
            assert!(validate_name("prod").is_err(), "names are unique ignoring case");
            assert!(validate_name("  ").is_err());
            assert_eq!(validate_name(" Staging ").unwrap(), "Staging");
        });
    }

    #[test]
    fn duplicate_rename_delete() {
        with_home(|home| {
            migrate_legacy();
            create("Test", None).unwrap();
            std::fs::write(home.join("profiles/Test/workspace.json"), r#"{"sessions":[]}"#).unwrap();
            std::fs::write(home.join("profiles/Test/settings.json"), r#"{"theme":"dark"}"#).unwrap();
            AppState { last_profile: Some("Test".into()), startup_profile: Some("Test".into()) }.save().unwrap();

            duplicate("Test", "Test copy").unwrap();
            assert!(home.join("profiles/Test copy/workspace.json").exists());
            assert!(std::fs::read_to_string(home.join("profiles/Test copy/settings.json")).unwrap().contains("dark"));

            rename("Test", "QA").unwrap();
            assert!(list().contains(&"QA".to_string()) && !list().contains(&"Test".to_string()));
            let st = AppState::load();
            assert_eq!((st.last_profile.as_deref(), st.startup_profile.as_deref()), (Some("QA"), Some("QA")));
            rename("QA", "qa").unwrap();
            assert!(list().contains(&"qa".to_string()), "case-only rename");
            assert_eq!(validate_rename("qa", "QA").unwrap(), "QA");
            assert!(validate_rename("qa", "Test copy").is_err());
            // Non-ASCII case-only rename is allowed too.
            create("émile", None).unwrap();
            assert_eq!(validate_rename("émile", "Émile").unwrap(), "Émile");
            // Different names that map to the same folder are rejected.
            create("QA?", None).unwrap();
            assert!(validate_name("QA_").is_err());
            assert_eq!(duplicate_name("QA?"), "QA? copy");
            create("QA_ copy", None).ok();
            assert_ne!(duplicate_name("QA?"), "QA? copy", "folder QA_ copy is taken");
            let long = "x".repeat(40);
            create(&long, None).unwrap();
            assert!(duplicate_name(&long).chars().count() <= 40);
            assert_eq!(suggest_name(&list()), "Profile 2");

            delete("qa").unwrap();
            assert!(!list().contains(&"qa".to_string()));
            let st = AppState::load();
            assert_eq!((st.last_profile.as_deref(), st.startup_profile.as_deref()), (Some(DEFAULT), None));
            assert!(delete(DEFAULT).is_err() && rename(DEFAULT, "x").is_err());
        });
    }

    #[test]
    fn initial_profile_prefers_startup_then_last() {
        with_home(|_| {
            create("Prod", None).unwrap();
            let s = AppState { last_profile: Some("Prod".into()), startup_profile: None };
            assert_eq!(s.initial_profile(), "Prod");
            let s = AppState { last_profile: Some("Prod".into()), startup_profile: Some("Gone".into()) };
            assert_eq!(s.initial_profile(), DEFAULT, "a deleted startup profile falls back");
        });
    }
}
