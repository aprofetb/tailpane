//! Export/import of settings as one `.tailpane` file.
//!
//! The file is JSON. SSH passwords and key passphrases are only included
//! when an export password is given; they are then encrypted with
//! XChaCha20-Poly1305 using a key derived from the password with Argon2id.
//! Everything else in the file is plain text.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};

use crate::layout::SavedLayout;
use crate::remote::HostsFile;
use crate::settings::Settings;

pub const FORMAT: &str = "tailpane-export";
pub const VERSION: u32 = 1;
pub const EXTENSION: &str = "tailpane";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bundle {
    pub format: String,
    pub version: u32,
    pub app_version: String,
    /// Settings per profile name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<BTreeMap<String, Settings>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<HostsFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layouts: Option<Vec<SavedLayout>>,
    /// Contents of the known_hosts file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_hosts: Option<String>,
    /// User theme files by file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub themes: Option<BTreeMap<String, serde_json::Value>>,
    /// Encrypted host secrets (host id -> password or passphrase).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<EncryptedSecrets>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EncryptedSecrets {
    pub kdf: String,
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub salt: String,
    pub cipher: String,
    pub nonce: String,
    pub data: String,
}

#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    pub settings: bool,
    pub hosts: bool,
    pub layouts: bool,
    pub known_hosts: bool,
    pub themes: bool,
    /// Include SSH secrets, encrypted with this password.
    pub secrets_password: Option<String>,
}

impl ExportOptions {
    pub fn everything(secrets_password: Option<String>) -> Self {
        ExportOptions { settings: true, hosts: true, layouts: true, known_hosts: true, themes: true, secrets_password }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImportChoices {
    pub settings: bool,
    pub hosts: bool,
    pub layouts: bool,
    pub known_hosts: bool,
    pub themes: bool,
    /// Decrypts and stores SSH secrets when given.
    pub secrets_password: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport {
    pub profiles: Vec<String>,
    pub hosts_added: usize,
    pub hosts_updated: usize,
    pub snippets: usize,
    pub secrets: usize,
    pub layouts: usize,
    pub known_hosts_added: usize,
    pub themes: usize,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.profiles.is_empty() {
            parts.push(format!("settings for {}", self.profiles.join(", ")));
        }
        if self.hosts_added + self.hosts_updated > 0 {
            parts.push(format!("{} hosts ({} new)", self.hosts_added + self.hosts_updated, self.hosts_added));
        }
        if self.snippets > 0 {
            parts.push(format!("{} snippets", self.snippets));
        }
        if self.secrets > 0 {
            parts.push(format!("{} passwords/passphrases", self.secrets));
        }
        if self.layouts > 0 {
            parts.push(format!("{} layouts", self.layouts));
        }
        if self.known_hosts_added > 0 {
            parts.push(format!("{} host keys", self.known_hosts_added));
        }
        if self.themes > 0 {
            parts.push(format!("{} themes", self.themes));
        }
        if parts.is_empty() { "Nothing was imported".into() } else { format!("Imported {}", parts.join(", ")) }
    }
}

// ------------------------------------------------------------------ crypto

const KDF_M_COST: u32 = 64 * 1024; // 64 MiB
const KDF_T_COST: u32 = 3;
const KDF_P_COST: u32 = 1;

fn derive_key(password: &str, salt: &[u8], m: u32, t: u32, p: u32) -> anyhow::Result<[u8; 32]> {
    let params = Params::new(m, t, p, Some(32)).map_err(|e| anyhow::anyhow!("key derivation parameters: {e}"))?;
    let mut key = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(password.as_bytes(), salt, &mut key).map_err(|e| anyhow::anyhow!("key derivation: {e}"))?;
    Ok(key)
}

fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("random numbers unavailable: {e}"))?;
    Ok(b)
}

pub fn encrypt_secrets(secrets: &HashMap<String, String>, password: &str) -> anyhow::Result<EncryptedSecrets> {
    if password.is_empty() {
        anyhow::bail!("an export password is required to include passwords");
    }
    let salt: [u8; 16] = random()?;
    let nonce: [u8; 24] = random()?;
    let key = derive_key(password, &salt, KDF_M_COST, KDF_T_COST, KDF_P_COST)?;
    let plain = serde_json::to_vec(secrets)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let data = cipher.encrypt(XNonce::from_slice(&nonce), plain.as_slice()).map_err(|_| anyhow::anyhow!("encryption failed"))?;
    Ok(EncryptedSecrets {
        kdf: "argon2id".into(),
        m_cost: KDF_M_COST,
        t_cost: KDF_T_COST,
        p_cost: KDF_P_COST,
        salt: B64.encode(salt),
        cipher: "xchacha20poly1305".into(),
        nonce: B64.encode(nonce),
        data: B64.encode(data),
    })
}

pub fn decrypt_secrets(e: &EncryptedSecrets, password: &str) -> anyhow::Result<HashMap<String, String>> {
    if e.kdf != "argon2id" || e.cipher != "xchacha20poly1305" {
        anyhow::bail!("unsupported encryption ({} / {})", e.kdf, e.cipher);
    }
    // Refuse absurd parameters from a tampered file (memory exhaustion).
    if e.m_cost > 1024 * 1024 || e.t_cost > 20 || e.p_cost > 16 {
        anyhow::bail!("unsupported key derivation parameters");
    }
    let salt = B64.decode(&e.salt)?;
    let nonce = B64.decode(&e.nonce)?;
    let data = B64.decode(&e.data)?;
    if nonce.len() != 24 {
        anyhow::bail!("corrupt file (nonce)");
    }
    let key = derive_key(password, &salt, e.m_cost, e.t_cost, e.p_cost)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let plain = cipher.decrypt(XNonce::from_slice(&nonce), data.as_slice()).map_err(|_| anyhow::anyhow!("wrong password, or the file was modified"))?;
    Ok(serde_json::from_slice(&plain)?)
}

// ------------------------------------------------------------------ export

/// Collects the selected data. Secrets are read from Credential Manager.
pub fn build(opts: &ExportOptions) -> anyhow::Result<Bundle> {
    let mut b = Bundle {
        format: FORMAT.into(),
        version: VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        profiles: None,
        hosts: None,
        layouts: None,
        known_hosts: None,
        themes: None,
        secrets: None,
    };
    if opts.settings {
        let mut m = BTreeMap::new();
        for p in crate::profiles::list() {
            let f = crate::paths::profile_dir(&p).join("settings.json");
            if f.exists() {
                m.insert(p, crate::store::load_or_default::<Settings>(&f));
            }
        }
        b.profiles = Some(m);
    }
    let hosts = HostsFile::load();
    if opts.hosts {
        b.hosts = Some(hosts.clone());
    }
    if let Some(pw) = &opts.secrets_password {
        let mut secrets = HashMap::new();
        for h in &hosts.hosts {
            if let Ok(Some(s)) = crate::credentials::load(&h.credential_target()) {
                secrets.insert(h.id.clone(), s);
            }
        }
        b.secrets = Some(encrypt_secrets(&secrets, pw)?);
    }
    if opts.layouts {
        b.layouts = Some(SavedLayout::list().iter().filter_map(|n| SavedLayout::load(n).ok()).collect());
    }
    if opts.known_hosts {
        b.known_hosts = std::fs::read_to_string(crate::paths::known_hosts_file()).ok();
    }
    if opts.themes {
        let mut m = BTreeMap::new();
        if let Ok(rd) = std::fs::read_dir(crate::paths::themes_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "json")
                    && let Ok(bytes) = std::fs::read(&p)
                    && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
                {
                    m.insert(e.file_name().to_string_lossy().into_owned(), v);
                }
            }
        }
        b.themes = Some(m);
    }
    Ok(b)
}

pub fn export(path: &Path, opts: &ExportOptions) -> anyhow::Result<()> {
    let b = build(opts)?;
    std::fs::write(path, serde_json::to_vec_pretty(&b)?)?;
    Ok(())
}

// ------------------------------------------------------------------ import

pub fn read(path: &Path) -> anyhow::Result<Bundle> {
    let bytes = std::fs::read(path)?;
    let b: Bundle = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).map_err(|e| anyhow::anyhow!("not a Tailpane export file: {e}"))?;
    if b.format != FORMAT {
        anyhow::bail!("not a Tailpane export file");
    }
    if b.version > VERSION {
        anyhow::bail!("made by a newer Tailpane ({}); update to import it", b.app_version);
    }
    Ok(b)
}

/// Applies the chosen parts. Settings overwrite the profile's settings;
/// hosts, snippets, layouts and themes with the same id/name are replaced
/// and others added; host keys are added if missing.
pub fn apply(b: &Bundle, c: &ImportChoices) -> anyhow::Result<ImportReport> {
    let mut r = ImportReport::default();
    // Decrypt first, so a wrong password changes nothing.
    let secrets = match (&b.secrets, &c.secrets_password) {
        (Some(e), Some(pw)) => Some(decrypt_secrets(e, pw)?),
        _ => None,
    };
    if c.settings
        && let Some(profiles) = &b.profiles
    {
        for (name, s) in profiles {
            if !crate::profiles::exists(name) {
                crate::profiles::create(name, None)?;
            }
            let mut s = s.clone();
            s.sanitize();
            crate::store::save(&crate::paths::profile_dir(name).join("settings.json"), &s)?;
            r.profiles.push(name.clone());
        }
    }
    if c.hosts
        && let Some(h) = &b.hosts
    {
        let mut cur = HostsFile::load();
        for host in &h.hosts {
            match cur.hosts.iter_mut().find(|x| x.id == host.id) {
                Some(x) => {
                    *x = host.clone();
                    r.hosts_updated += 1;
                }
                None => {
                    cur.hosts.push(host.clone());
                    r.hosts_added += 1;
                }
            }
        }
        for sn in &h.snippets {
            match cur.snippets.iter_mut().find(|x| x.id == sn.id) {
                Some(x) => *x = sn.clone(),
                None => cur.snippets.push(sn.clone()),
            }
            r.snippets += 1;
        }
        cur.save()?;
    }
    if let Some(secrets) = secrets {
        let hosts = HostsFile::load();
        for (id, secret) in secrets {
            if let Some(h) = hosts.host(&id) {
                crate::credentials::store(&h.credential_target(), &h.user, &secret)?;
                r.secrets += 1;
            }
        }
    }
    if c.layouts
        && let Some(ls) = &b.layouts
    {
        for l in ls {
            l.save()?;
            r.layouts += 1;
        }
    }
    if c.known_hosts
        && let Some(k) = &b.known_hosts
    {
        let path = crate::paths::known_hosts_file();
        let mut cur = std::fs::read_to_string(&path).unwrap_or_default();
        for line in k.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if !cur.lines().any(|x| x.trim() == line) {
                if !cur.is_empty() && !cur.ends_with('\n') {
                    cur.push('\n');
                }
                cur.push_str(line);
                cur.push('\n');
                r.known_hosts_added += 1;
            }
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&path, cur)?;
    }
    if c.themes
        && let Some(t) = &b.themes
    {
        let dir = crate::paths::themes_dir();
        std::fs::create_dir_all(&dir)?;
        for (file, v) in t {
            // Only plain file names inside the themes folder.
            let name = Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !name.ends_with(".json") || name != *file {
                continue;
            }
            std::fs::write(dir.join(&name), serde_json::to_vec_pretty(v)?)?;
            r.themes += 1;
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::HostProfile;

    #[test]
    fn secrets_round_trip_and_wrong_password() {
        let mut s = HashMap::new();
        s.insert("h1".to_string(), "pä$$".to_string());
        let e = encrypt_secrets(&s, "correct horse").unwrap();
        assert!(!e.data.contains("pä$$"));
        assert_eq!(decrypt_secrets(&e, "correct horse").unwrap(), s);
        let err = decrypt_secrets(&e, "wrong").unwrap_err().to_string();
        assert!(err.contains("wrong password"), "{err}");
        assert!(encrypt_secrets(&s, "").is_err());
    }

    #[test]
    fn export_then_import_into_a_fresh_home() {
        let file = tempfile::NamedTempFile::with_suffix(".tailpane").unwrap();
        let host_id = format!("bundletest{}", crate::session::new_id());
        crate::with_test_home(|home| {
            crate::profiles::migrate_legacy();
            crate::profiles::create("Prod", None).unwrap();
            crate::store::save(&crate::paths::profile_dir("Prod").join("settings.json"), &Settings { theme: "dark".into(), ..Default::default() }).unwrap();
            let mut hf = HostsFile::default();
            let mut h = HostProfile::new("web", "10.0.0.5", "svc");
            h.id = host_id.clone();
            hf.hosts.push(h.clone());
            hf.save().unwrap();
            crate::credentials::store(&h.credential_target(), "svc", "s3cret").unwrap();
            std::fs::write(home.join("known_hosts"), "[10.0.0.5]:22 ssh-ed25519 AAAA\n").unwrap();
            std::fs::create_dir_all(home.join("themes")).unwrap();
            std::fs::write(home.join("themes/mine.json"), r#"{"name":"Mine","themes":[]}"#).unwrap();
            export(file.path(), &ExportOptions::everything(Some("pw123".into()))).unwrap();
            // The secret must not be readable in the file.
            let text = std::fs::read_to_string(file.path()).unwrap();
            assert!(!text.contains("s3cret"));
            crate::credentials::delete(&h.credential_target()).unwrap();
        });
        crate::with_test_home(|home| {
            let b = read(file.path()).unwrap();
            let wrong = ImportChoices { hosts: true, secrets_password: Some("nope".into()), ..Default::default() };
            assert!(apply(&b, &wrong).is_err());
            assert!(HostsFile::load().hosts.is_empty(), "a wrong password changes nothing");
            let all = ImportChoices { settings: true, hosts: true, layouts: true, known_hosts: true, themes: true, secrets_password: Some("pw123".into()) };
            let r = apply(&b, &all).unwrap();
            assert!(r.profiles.contains(&"Prod".to_string()));
            assert_eq!((r.hosts_added, r.secrets, r.known_hosts_added, r.themes), (1, 1, 1, 1));
            let target = HostsFile::load().host(&host_id).unwrap().credential_target();
            assert_eq!(crate::credentials::load(&target).unwrap().as_deref(), Some("s3cret"));
            assert!(std::fs::read_to_string(home.join("profiles/Prod/settings.json")).unwrap().contains("dark"));
            assert!(home.join("themes/mine.json").exists());
            // Importing again adds no duplicate host keys and updates the host.
            let r2 = apply(&b, &all).unwrap();
            assert_eq!((r2.hosts_added, r2.hosts_updated, r2.known_hosts_added), (0, 1, 0));
            crate::credentials::delete(&target).unwrap();
        });
    }

    #[test]
    fn rejects_other_files_and_unsafe_theme_names() {
        crate::with_test_home(|home| {
            let f = home.join("x.tailpane");
            std::fs::write(&f, r#"{"format":"something","version":1,"app_version":"0"}"#).unwrap();
            assert!(read(&f).is_err());
            std::fs::write(&f, r#"{"format":"tailpane-export","version":1,"app_version":"0","themes":{"..\\evil.json":{},"ok.json":{}}}"#).unwrap();
            let b = read(&f).unwrap();
            let r = apply(&b, &ImportChoices { themes: true, ..Default::default() }).unwrap();
            assert_eq!(r.themes, 1);
            assert!(!home.join("evil.json").exists());
        });
    }
}
