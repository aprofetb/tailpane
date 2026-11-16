//! SSH host profiles and command snippets (persisted to `hosts.json`).
//! Secrets are never stored here; see [`crate::credentials`].

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum AuthMethod {
    /// Password stored in Windows Credential Manager.
    Password,
    /// Private key file; an optional passphrase is stored in Credential Manager.
    KeyFile { path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostProfile {
    pub id: String,
    pub name: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub user: String,
    pub auth: AuthMethod,
    /// Seconds between keepalives (0 = off). Detects dead connections.
    #[serde(default = "default_keepalive")]
    pub keepalive_secs: u64,
}

fn default_port() -> u16 {
    22
}
fn default_keepalive() -> u64 {
    15
}

impl HostProfile {
    pub fn new(name: &str, host: &str, user: &str) -> HostProfile {
        HostProfile { id: crate::session::new_id(), name: name.into(), host: host.into(), port: 22, user: user.into(), auth: AuthMethod::Password, keepalive_secs: 15 }
    }

    /// Credential Manager target for this host's password or key passphrase.
    pub fn credential_target(&self) -> String {
        format!("Tailpane/ssh/{}", self.id)
    }
}

/// A named command template, e.g. `Get-Content -Path "{path}" -Wait -Tail {lines}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub template: String,
    #[serde(default)]
    pub description: String,
}

impl Snippet {
    /// Placeholder names in order of first appearance.
    pub fn placeholders(&self) -> Vec<String> {
        placeholders(&self.template)
    }
}

pub fn placeholders(template: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

/// Replaces `{name}` with values in one pass (a value containing `{x}` is
/// not expanded again). Unknown placeholders are left as typed. A value that
/// sits inside single quotes in the template has its own single quotes
/// escaped for the shell: `''` for PowerShell, `'\''` for POSIX shells.
pub fn render_template(template: &str, params: &HashMap<String, String>) -> String {
    let lower = template.to_ascii_lowercase();
    let powershell = lower.contains("powershell") || lower.contains("pwsh");
    let mut out = String::with_capacity(template.len() + 32);
    let mut in_single = false;
    let mut rest = template;
    while let Some(c) = rest.chars().next() {
        if c == '{'
            && let Some(end) = rest[1..].find('}')
        {
            let name = &rest[1..1 + end];
            if let Some(v) = params.get(name) {
                if in_single {
                    out.push_str(&if powershell { v.replace('\'', "''") } else { v.replace('\'', "'\\''") });
                } else {
                    out.push_str(v);
                }
                rest = &rest[end + 2..];
                continue;
            }
        }
        if c == '\'' {
            in_single = !in_single;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Snippets offered on first run.
pub fn preset_snippets() -> Vec<Snippet> {
    let s = |id: &str, name: &str, template: &str, description: &str| Snippet { id: id.into(), name: name.into(), template: template.into(), description: description.into() };
    vec![
        s(
            "ps-get-content",
            "PowerShell: Get-Content -Wait",
            r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Content -LiteralPath '{path}' -Tail {lines} -Wait""#,
            "Windows host (e.g. Bitvise SSH Server). Forces UTF-8 output.",
        ),
        s("posix-tail", "POSIX: tail -F", "tail -n {lines} -F '{path}'", "Linux/macOS host. Follows across rotation."),
        s("journalctl", "journalctl -f", "journalctl -f -n {lines} -u {unit}", "systemd unit logs."),
        s("docker-logs", "docker logs -f", "docker logs -f --tail {lines} {container}", "Container output."),
    ]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostsFile {
    pub hosts: Vec<HostProfile>,
    pub snippets: Vec<Snippet>,
}

impl Default for HostsFile {
    fn default() -> Self {
        HostsFile { hosts: Vec::new(), snippets: preset_snippets() }
    }
}

impl HostsFile {
    pub fn load() -> HostsFile {
        crate::store::load_or_default(&crate::paths::hosts_file())
    }
    pub fn save(&self) -> anyhow::Result<()> {
        crate::store::save(&crate::paths::hosts_file(), self)
    }
    pub fn host(&self, id: &str) -> Option<&HostProfile> {
        self.hosts.iter().find(|h| h.id == id)
    }
    pub fn snippet(&self, id: &str) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_placeholders_and_render() {
        let t = r#"Get-Content '{path}' -Tail {lines} -Wait # {path} {not a name} {}"#;
        assert_eq!(placeholders(t), vec!["path", "lines"]);
        let p: HashMap<String, String> = [("path".into(), r"C:\logs\a.log".into()), ("lines".into(), "200".into())].into();
        assert_eq!(render_template(t, &p), r#"Get-Content 'C:\logs\a.log' -Tail 200 -Wait # C:\logs\a.log {not a name} {}"#);
    }

    #[test]
    fn values_are_not_expanded_twice_and_quotes_are_escaped() {
        let p: HashMap<String, String> = [("path".into(), "/var/log/o'neil {lines}.log".into()), ("lines".into(), "50".into())].into();
        // POSIX: '...' cannot contain ', so close, escape, reopen.
        assert_eq!(render_template("tail -n {lines} -F '{path}'", &p), "tail -n 50 -F '/var/log/o'\\''neil {lines}.log'");
        // PowerShell: '' inside a single-quoted string.
        let ps = r#"powershell -Command "Get-Content -LiteralPath '{path}' -Tail {lines}""#;
        assert_eq!(render_template(ps, &p), r#"powershell -Command "Get-Content -LiteralPath '/var/log/o''neil {lines}.log' -Tail 50""#);
        // Outside quotes the value is used as is.
        assert_eq!(render_template("echo {path}", &p), "echo /var/log/o'neil {lines}.log");
    }

    #[test]
    fn presets_have_unique_ids() {
        let p = preset_snippets();
        let ids: std::collections::HashSet<_> = p.iter().map(|s| &s.id).collect();
        assert_eq!(ids.len(), p.len());
    }
}
