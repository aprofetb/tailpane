//! JSON load/save with atomic replace, so a crash never leaves a half-written file.

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Loads `path`, returning `T::default()` if it does not exist.
/// A corrupt file is kept as `*.corrupt` and defaults are returned.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read(path) {
        // Editors such as Notepad may add a UTF-8 byte-order mark.
        Ok(bytes) => match serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)) {
            Ok(v) => v,
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
                T::default()
            }
        },
        Err(_) => T::default(),
    }
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// File-name-safe version of a user-provided name.
pub fn safe_file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' }).collect();
    let s = s.trim().to_string();
    if s.is_empty() { "untitled".into() } else { s }
}

#[cfg(test)]
mod tests {
    #[test]
    fn accepts_utf8_bom_and_keeps_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("s.json");
        std::fs::write(&p, b"\xEF\xBB\xBF{\"theme\": \"dark\"}").unwrap();
        let s: crate::Settings = super::load_or_default(&p);
        assert_eq!(s.theme, "dark");
        std::fs::write(&p, b"{not json").unwrap();
        let s: crate::Settings = super::load_or_default(&p);
        assert_eq!(s.theme, "system");
        assert!(p.with_extension("json.corrupt").exists());
    }
}
