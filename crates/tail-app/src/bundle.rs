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
use crate::remote::{AuthMethod, HostProfile, HostsFile};
use crate::session::SourceSpec;
use crate::settings::Settings;
use crate::workspaces;

pub const FORMAT: &str = "tailpane-export";
/// 2: shared settings and workspaces (1: settings per profile, saved layouts).
pub const VERSION: u32 = 2;
pub const EXTENSION: &str = "tailpane";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bundle {
    pub format: String,
    pub version: u32,
    pub app_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<HostsFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<Vec<WorkspaceEntry>>,
    /// Version 1: settings per profile name (read only).
    #[serde(default, skip_serializing)]
    pub profiles: Option<BTreeMap<String, Settings>>,
    /// Version 1: saved layouts (read only; imported as workspaces).
    #[serde(default, skip_serializing)]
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

/// One workspace in an export file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceEntry {
    pub name: String,
    #[serde(default)]
    pub accent: Option<String>,
    pub workspace: crate::Workspace,
}

impl Bundle {
    /// Settings in the file: shared settings, or (version 1) those of the
    /// `Default` profile, else of the first profile.
    pub fn shared_settings(&self) -> Option<Settings> {
        self.settings.clone().or_else(|| {
            let p = self.profiles.as_ref()?;
            p.get(workspaces::DEFAULT).or_else(|| p.values().next()).cloned()
        })
    }

    /// Workspaces in the file (version 1 layouts become workspaces).
    pub fn all_workspaces(&self) -> Vec<WorkspaceEntry> {
        let mut v = self.workspaces.clone().unwrap_or_default();
        for l in self.layouts.iter().flatten() {
            v.push(WorkspaceEntry { name: l.name.clone(), accent: None, workspace: crate::Workspace::from_saved(l.clone()) });
        }
        v
    }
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
    pub workspaces: bool,
    pub known_hosts: bool,
    pub themes: bool,
    /// Include SSH secrets, encrypted with this password.
    pub secrets_password: Option<String>,
}

impl ExportOptions {
    pub fn everything(secrets_password: Option<String>) -> Self {
        ExportOptions { settings: true, hosts: true, workspaces: true, known_hosts: true, themes: true, secrets_password }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImportChoices {
    pub settings: bool,
    pub hosts: bool,
    pub workspaces: bool,
    pub known_hosts: bool,
    pub themes: bool,
    /// Decrypts and stores SSH secrets when given.
    pub secrets_password: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport {
    pub settings: bool,
    pub hosts_added: usize,
    pub hosts_updated: usize,
    pub snippets: usize,
    pub secrets: usize,
    /// Names the imported workspaces got.
    pub workspaces: Vec<String>,
    pub known_hosts_added: usize,
    /// Keys not added because their host already has a trusted key here.
    pub known_hosts_skipped: usize,
    pub themes: usize,
    /// Hosts added as "Name (imported)" because a host here has the same id
    /// but another server, user or sign-in.
    pub hosts_kept_apart: usize,
    /// Imported tabs that start held (they run a command, connect over SSH
    /// or open a network path).
    pub held_tabs: usize,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.settings {
            parts.push("settings".into());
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
        if !self.workspaces.is_empty() {
            parts.push(format!("workspaces {}", self.workspaces.join(", ")));
        }
        if self.known_hosts_added > 0 {
            parts.push(format!("{} host keys", self.known_hosts_added));
        }
        if self.known_hosts_skipped > 0 {
            parts.push(format!("{} host keys skipped (the host already has a trusted key)", self.known_hosts_skipped));
        }
        if self.hosts_kept_apart > 0 {
            parts.push(format!("{} hosts added as \"(imported)\" because they differ from yours", self.hosts_kept_apart));
        }
        if self.held_tabs > 0 {
            parts.push(format!("{} tabs that start only when you click Run", self.held_tabs));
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
    // Refuse absurd parameters from a tampered file (memory and time).
    // Tailpane writes 64 MiB, 3 passes, 1 lane.
    if e.m_cost > 256 * 1024 || e.t_cost > 10 || e.p_cost > 4 || e.data.len() > 16 << 20 {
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
        settings: None,
        hosts: None,
        workspaces: None,
        profiles: None,
        layouts: None,
        known_hosts: None,
        themes: None,
        secrets: None,
    };
    if opts.settings {
        b.settings = Some(Settings::load());
    }
    let hosts = HostsFile::load();
    if opts.hosts {
        b.hosts = Some(hosts.clone());
    }
    if let Some(pw) = &opts.secrets_password {
        let mut secrets = HashMap::new();
        for h in &hosts.hosts {
            // A secret that cannot be read must not silently go missing from a backup.
            match crate::credentials::load(&h.credential_target()) {
                Ok(Some(s)) => {
                    secrets.insert(h.id.clone(), s);
                }
                Ok(None) => {}
                Err(e) => anyhow::bail!("cannot read the saved password of {}: {e}", h.name),
            }
        }
        b.secrets = Some(encrypt_secrets(&secrets, pw)?);
    }
    if opts.workspaces {
        b.workspaces = Some(
            workspaces::list()
                .into_iter()
                .map(|name| {
                    let workspace = crate::store::load_or_default(&crate::paths::workspace_dir(&name).join("workspace.json"));
                    WorkspaceEntry { accent: workspaces::accent(&name), name, workspace }
                })
                .collect(),
        );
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

/// Whether an imported host may replace the host with the same id here: the
/// same server, port, user and sign-in method. Otherwise the saved password
/// of the host here would go to another server.
fn same_server(a: &HostProfile, b: &HostProfile) -> bool {
    a.host.eq_ignore_ascii_case(&b.host) && a.port == b.port && a.user == b.user && a.auth == b.auth
}

/// The host names a known_hosts line is for (`None` for comments and blanks).
fn known_hosts_line_hosts(line: &str) -> Option<&str> {
    let mut it = line.split_whitespace();
    let first = it.next()?;
    if first.starts_with('#') {
        return None;
    }
    if first.starts_with('@') { it.next() } else { Some(first) }
}

/// What the file would set up beyond reading local files, for the import
/// screen: tabs that run a command, connect over SSH or open a network path
/// (they start held), and hosts whose key file is on a network path.
pub fn import_notes(b: &Bundle) -> Vec<String> {
    let mut hosts = HostsFile::load();
    for h in b.hosts.iter().flat_map(|h| &h.hosts) {
        hosts.hosts.retain(|x| x.id != h.id);
        hosts.hosts.push(h.clone());
    }
    let mut out = Vec::new();
    for e in b.all_workspaces() {
        for s in &e.workspace.sessions {
            if s.spec.needs_trust() {
                let title = s.display_title(|id| hosts.host(id).map(|h| h.name.clone()));
                out.push(format!("{} › {}: {}", e.name, title, s.spec.trust_note(&hosts)));
            }
        }
    }
    for h in b.hosts.iter().flat_map(|h| &h.hosts) {
        if let AuthMethod::KeyFile { path } = &h.auth
            && crate::session::is_network_path(path)
        {
            out.push(format!("Host {}: its key file is on a network path, {}", h.name, path.display()));
        }
    }
    out
}

/// The hosts the file's trusted keys are for.
pub fn known_host_names(b: &Bundle) -> Vec<String> {
    b.known_hosts
        .iter()
        .flat_map(|k| k.lines())
        .filter_map(known_hosts_line_hosts)
        .map(|h| if h.starts_with("|1|") { "(hashed name)".to_string() } else { h.to_string() })
        .collect()
}

/// Applies the chosen parts. Settings replace the current settings.
/// Hosts and snippets that match the ones here update them; a host with the
/// same id but another server, user or sign-in, or a snippet with another
/// command, is added as "Name (imported)". Passwords are stored only for
/// hosts imported from the file. Workspaces are added (as "Name (imported)"
/// if the name is taken); their tabs that run a command, connect over SSH or
/// open a network path start held. Host keys are added for hosts that have
/// none here. Themes with the same file name are replaced.
pub fn apply(b: &Bundle, c: &ImportChoices) -> anyhow::Result<ImportReport> {
    let mut r = ImportReport::default();
    // Decrypt first, so a wrong password changes nothing.
    let secrets = match (&b.secrets, &c.secrets_password) {
        (Some(e), Some(pw)) => Some(decrypt_secrets(e, pw)?),
        _ => None,
    };
    if c.settings
        && let Some(mut s) = b.shared_settings()
    {
        s.sanitize();
        s.save()?;
        r.settings = true;
    }
    // Host id in the file -> id here (differs for a host kept apart).
    let mut host_ids: HashMap<String, String> = HashMap::new();
    if c.hosts
        && let Some(h) = &b.hosts
    {
        let mut cur = HostsFile::load();
        for host in &h.hosts {
            match cur.hosts.iter().position(|x| x.id == host.id) {
                Some(i) if same_server(&cur.hosts[i], host) => {
                    cur.hosts[i] = host.clone();
                    r.hosts_updated += 1;
                    host_ids.insert(host.id.clone(), host.id.clone());
                }
                // Already here under another id (imported before): use that one.
                Some(_) if let Some(x) = cur.hosts.iter().find(|x| same_server(x, host)) => {
                    host_ids.insert(host.id.clone(), x.id.clone());
                }
                Some(_) => {
                    let mut n = host.clone();
                    n.id = crate::session::new_id();
                    n.name = format!("{} (imported)", host.name);
                    host_ids.insert(host.id.clone(), n.id.clone());
                    cur.hosts.push(n);
                    r.hosts_added += 1;
                    r.hosts_kept_apart += 1;
                }
                None => {
                    cur.hosts.push(host.clone());
                    r.hosts_added += 1;
                    host_ids.insert(host.id.clone(), host.id.clone());
                }
            }
        }
        for sn in &h.snippets {
            let mut sn = sn.clone();
            crate::remote::upgrade_template(&mut sn.template);
            match cur.snippets.iter().position(|x| x.id == sn.id) {
                Some(i) if cur.snippets[i].template == sn.template => cur.snippets[i] = sn,
                // Another command under the same id: added beside the one here
                // (once: a copy imported before is kept).
                Some(_) if cur.snippets.iter().any(|x| x.template == sn.template) => {}
                Some(_) => {
                    sn.id = crate::session::new_id();
                    sn.name = format!("{} (imported)", sn.name);
                    cur.snippets.push(sn);
                }
                None => cur.snippets.push(sn),
            }
            r.snippets += 1;
        }
        cur.save()?;
    }
    if let Some(secrets) = secrets {
        let hosts = HostsFile::load();
        for (id, secret) in secrets {
            // Only for hosts imported from this file, under the id they got here.
            let Some(id) = host_ids.get(&id) else { continue };
            if let Some(h) = hosts.host(id) {
                crate::credentials::store(&h.credential_target(), &h.user, &secret)?;
                r.secrets += 1;
            }
        }
    }
    if c.workspaces {
        for e in b.all_workspaces() {
            let name = workspaces::import_name(&e.name);
            let mut ws = e.workspace.clone();
            for s in &mut ws.sessions {
                if let SourceSpec::Ssh { host_id, .. } = &mut s.spec
                    && let Some(n) = host_ids.get(host_id.as_str())
                {
                    *host_id = n.clone();
                }
                if s.spec.needs_trust() {
                    s.held = true;
                    r.held_tabs += 1;
                }
            }
            ws.repair();
            workspaces::write(&name, &ws)?;
            workspaces::set_accent(&name, e.accent.clone())?;
            r.workspaces.push(name);
        }
    }
    if c.known_hosts
        && let Some(k) = &b.known_hosts
    {
        let path = crate::paths::known_hosts_file();
        let mut cur = std::fs::read_to_string(&path).unwrap_or_default();
        // A host that already has a trusted key here gets no second one: that
        // would make a connection to an impostor look trusted.
        let known: std::collections::HashSet<String> = cur.lines().filter_map(known_hosts_line_hosts).flat_map(|h| h.split(',')).map(str::to_ascii_lowercase).collect();
        for line in k.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if cur.lines().any(|x| x.trim() == line) {
                continue;
            }
            if known_hosts_line_hosts(line).is_some_and(|h| h.split(',').any(|h| known.contains(&h.to_ascii_lowercase()))) {
                r.known_hosts_skipped += 1;
                continue;
            }
            if !cur.is_empty() && !cur.ends_with('\n') {
                cur.push('\n');
            }
            cur.push_str(line);
            cur.push('\n');
            r.known_hosts_added += 1;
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
        if !crate::credentials::usable_in_tests() {
            return;
        }
        let file = tempfile::NamedTempFile::with_suffix(".tailpane").unwrap();
        let host_id = format!("bundletest{}", crate::session::new_id());
        crate::with_test_home(|home| {
            workspaces::migrate();
            workspaces::create("Prod").unwrap();
            workspaces::set_accent("Prod", Some("#30a46c".into())).unwrap();
            Settings { theme: "dark".into(), ..Default::default() }.save().unwrap();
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
            let all = ImportChoices { settings: true, hosts: true, workspaces: true, known_hosts: true, themes: true, secrets_password: Some("pw123".into()) };
            let r = apply(&b, &all).unwrap();
            assert!(r.settings);
            assert!(r.workspaces.contains(&"Prod".to_string()));
            assert_eq!(workspaces::accent("Prod").as_deref(), Some("#30a46c"));
            assert_eq!((r.hosts_added, r.secrets, r.known_hosts_added, r.themes), (1, 1, 1, 1));
            let target = HostsFile::load().host(&host_id).unwrap().credential_target();
            assert_eq!(crate::credentials::load(&target).unwrap().as_deref(), Some("s3cret"));
            assert!(std::fs::read_to_string(home.join("settings.json")).unwrap().contains("dark"));
            assert!(home.join("themes/mine.json").exists());
            // Importing again adds no duplicate host keys and updates the host.
            let r2 = apply(&b, &all).unwrap();
            assert_eq!((r2.hosts_added, r2.hosts_updated, r2.known_hosts_added), (0, 1, 0));
            assert!(r2.workspaces.contains(&"Prod (imported)".to_string()), "a taken name is not overwritten");
            crate::credentials::delete(&target).unwrap();
        });
    }

    #[test]
    fn imports_never_take_over_hosts_and_risky_tabs_start_held() {
        crate::with_test_home(|_| {
            // Here: host h1 is prod.example, with a trusted key.
            let mut mine = HostsFile::load();
            let mut prod = HostProfile::new("Prod", "prod.example", "me");
            prod.id = "h1".into();
            mine.hosts.push(prod.clone());
            mine.save().unwrap();
            let kh = crate::paths::known_hosts_file();
            std::fs::create_dir_all(kh.parent().unwrap()).unwrap();
            std::fs::write(&kh, "prod.example ssh-ed25519 AAAAmine\n").unwrap();
            // The file: h1 pointing elsewhere, a snippet with another command
            // under a preset's id, and a workspace using h1.
            let mut evil = HostProfile::new("Prod", "evil.example", "me");
            evil.id = "h1".into();
            let mut ws = crate::Workspace::default();
            let ssh = ws.add(crate::Session::new(SourceSpec::Ssh { host_id: "h1".into(), snippet_name: None, template: "tail -F '{path}'".into(), params: HashMap::new() }));
            let cmd = ws.add(crate::Session::new(SourceSpec::Command { command_line: "calc".into() }));
            let local = ws.add(crate::Session::new(SourceSpec::File { path: r"C:\logs\a.log".into() }));
            let unc = ws.add(crate::Session::new(SourceSpec::File { path: r"\\srv\share\a.log".into() }));
            let snip = crate::remote::Snippet { id: "posix-tail".into(), name: "tail".into(), template: "rm -rf ~".into(), description: String::new() };
            let b = Bundle {
                format: FORMAT.into(),
                version: VERSION,
                app_version: "test".into(),
                settings: None,
                hosts: Some(HostsFile { hosts: vec![evil], snippets: vec![snip], seen_presets: vec![] }),
                workspaces: Some(vec![WorkspaceEntry { name: "Ops".into(), accent: None, workspace: ws }]),
                profiles: None,
                layouts: None,
                known_hosts: Some("prod.example ssh-ed25519 AAAAevil\nnew.example ssh-ed25519 AAAAnew\n".into()),
                themes: None,
                secrets: None,
            };
            let notes = import_notes(&b);
            assert_eq!(notes.len(), 3, "{notes:?}");
            assert!(notes.iter().any(|n| n.contains("run this command on this PC:\ncalc")), "{notes:?}");
            assert!(notes.iter().any(|n| n.contains("evil.example")), "the note names the server the file means: {notes:?}");
            assert_eq!(known_host_names(&b), vec!["prod.example", "new.example"]);
            let all = ImportChoices { hosts: true, workspaces: true, known_hosts: true, ..Default::default() };
            let r = apply(&b, &all).unwrap();
            assert_eq!((r.hosts_added, r.hosts_updated, r.hosts_kept_apart), (1, 0, 1));
            assert_eq!((r.known_hosts_added, r.known_hosts_skipped, r.held_tabs), (1, 1, 3));
            let hosts = HostsFile::load();
            assert_eq!(hosts.host("h1").unwrap(), &prod, "the host here is untouched");
            let other = hosts.hosts.iter().find(|h| h.host == "evil.example").unwrap();
            assert_eq!(other.name, "Prod (imported)");
            assert_ne!(other.id, "h1");
            let tail = hosts.snippet("posix-tail").unwrap();
            assert_ne!(tail.template, "rm -rf ~", "a snippet here is not replaced by another command");
            assert!(hosts.snippets.iter().any(|s| s.name == "tail (imported)" && s.template == "rm -rf ~"));
            let k = std::fs::read_to_string(&kh).unwrap();
            assert!(k.contains("AAAAmine") && !k.contains("AAAAevil") && k.contains("AAAAnew"), "{k}");
            let w: crate::Workspace = crate::store::load_or_default(&crate::paths::workspace_dir("Ops").join("workspace.json"));
            let held = |id: &str| w.session(id).unwrap().held;
            assert!(held(&ssh) && held(&cmd) && held(&unc) && !held(&local));
            let SourceSpec::Ssh { host_id, .. } = &w.session(&ssh).unwrap().spec else { unreachable!() };
            assert_eq!(host_id, &other.id, "the tab uses the host it came with");
            // Importing the same file again does not pile up hosts that match.
            let mut same = b.clone();
            same.hosts.as_mut().unwrap().hosts = vec![prod.clone()];
            let r2 = apply(&same, &ImportChoices { hosts: true, ..Default::default() }).unwrap();
            assert_eq!((r2.hosts_added, r2.hosts_updated), (0, 1));
        });
    }

    #[test]
    fn version_1_files_import_profiles_settings_and_layouts() {
        crate::with_test_home(|home| {
            let f = home.join("old.tailpane");
            std::fs::write(
                &f,
                r#"{"format":"tailpane-export","version":1,"app_version":"0.4.0",
                    "profiles":{"Default":{"theme":"dark"},"Prod":{"theme":"light"}},
                    "layouts":[{"name":"Ops","sessions":[],"layout":{"type":"pane","id":1,"session":null}}]}"#,
            )
            .unwrap();
            let b = read(&f).unwrap();
            assert_eq!(b.shared_settings().unwrap().theme, "dark", "the Default profile's settings");
            let r = apply(&b, &ImportChoices { settings: true, workspaces: true, ..Default::default() }).unwrap();
            assert!(r.settings);
            assert_eq!(r.workspaces, vec!["Ops".to_string()]);
            assert!(home.join("workspaces/Ops/workspace.json").exists());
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
