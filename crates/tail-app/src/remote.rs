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

/// Id of the preset that follows rotating logs on a Windows host.
pub const ROTATING_PS: &str = "ps-rotating";

/// Presets of the first versions: hosts files without `seen_presets` have seen these.
fn first_presets() -> Vec<String> {
    ["ps-get-content", "posix-tail", "journalctl", "docker-logs"].map(String::from).to_vec()
}

/// Snippets offered on first run (later additions are added once to existing lists).
pub fn preset_snippets() -> Vec<Snippet> {
    let s = |id: &str, name: &str, template: &str, description: &str| Snippet { id: id.into(), name: name.into(), template: template.into(), description: description.into() };
    vec![
        s(
            "ps-get-content",
            "PowerShell: Get-Content -Wait",
            r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Content -LiteralPath '{path}' -Tail {lines} -Wait""#,
            "Windows host (e.g. Bitvise SSH Server). Forces UTF-8 output.",
        ),
        s(
            ROTATING_PS,
            "PowerShell: newest file matching a pattern (follows rotation)",
            r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $d='{folder}'; $p='{pattern}'; $n=[int]'{tail}'; $o=[Console]::Out; $cur=''; $fs=$null; $rd=$null; $part=''; $k=0; $said=$false; while($true){ if($k % 2 -eq 0){ $f=Get-ChildItem -LiteralPath $d -Filter $p -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -like $p } | Sort-Object { [regex]::Replace($_.Name.ToLower(),'\d+',{ $args[0].Value.PadLeft(20,'0') }) } | Select-Object -Last 1; if($f -and $f.FullName -ne $cur){ if($rd){ $rd.Dispose() }; $first=($cur -eq ''); $cur=$f.FullName; $o.Write([char]27+']tailpane;reset;'+$f.Name+[char]7+[char]10); $fs=[IO.File]::Open($cur,'Open','Read','ReadWrite,Delete'); $len=$fs.Length; $rd=New-Object IO.StreamReader($fs,[Text.Encoding]::Default,$true); $part=''; if($first){ if($n -gt 0){ Get-Content -LiteralPath $cur -Tail $n | ForEach-Object { $o.WriteLine($_) } }; $fs.Position=$len; $rd.DiscardBufferedData() } } elseif(-not $f -and -not $cur -and -not $said){ $o.WriteLine('waiting for a file matching '+$p+' in '+$d); $said=$true } }; $k++; if($rd){ if($fs.Length -lt $fs.Position){ $fs.Position=0; $rd.DiscardBufferedData(); $part='' }; $t=$rd.ReadToEnd(); if($t){ $t=$part+$t; $i=$t.LastIndexOf([char]10); if($i -ge 0){ $o.Write($t.Substring(0,$i+1)); $part=$t.Substring($i+1) } else { $part=$t } } }; Start-Sleep -Milliseconds 500 }""#,
            "Windows host. For logs whose name changes (catalina.2026-11-18.log): follows the last file, in name order, \
             matching {pattern} in {folder}, and switches to the next one when it appears (the tab starts over). \
             After a reconnect (e.g. the PC woke up) the tab also starts over with the last {tail} lines of the newest file.",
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
    /// Presets already offered: a new preset is added to the list once, and
    /// one the user deleted does not come back.
    #[serde(default = "first_presets")]
    pub seen_presets: Vec<String>,
}

impl Default for HostsFile {
    fn default() -> Self {
        let snippets = preset_snippets();
        let seen_presets = snippets.iter().map(|s| s.id.clone()).collect();
        HostsFile { hosts: Vec::new(), snippets, seen_presets }
    }
}

impl HostsFile {
    pub fn load() -> HostsFile {
        let mut h: HostsFile = crate::store::load_or_default(&crate::paths::hosts_file());
        h.add_new_presets();
        h
    }

    /// Adds presets that came with a newer version (once each).
    pub fn add_new_presets(&mut self) {
        for p in preset_snippets() {
            if self.seen_presets.contains(&p.id) {
                continue;
            }
            self.seen_presets.push(p.id.clone());
            if !self.snippets.iter().any(|s| s.id == p.id) {
                self.snippets.push(p);
            }
        }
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
    fn new_presets_are_added_once_and_deleted_ones_stay_deleted() {
        // A hosts file from an older version: the first presets, one deleted.
        let mut old: HostsFile = serde_json::from_str(r#"{"hosts":[],"snippets":[{"id":"posix-tail","name":"x","template":"tail -F '{path}'"}]}"#).unwrap();
        old.add_new_presets();
        assert!(old.snippet(ROTATING_PS).is_some());
        assert!(old.snippet("ps-get-content").is_none(), "deleted before: stays deleted");
        let n = old.snippets.len();
        // Deleting the new one is remembered too.
        old.snippets.retain(|s| s.id != ROTATING_PS);
        let mut back: HostsFile = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        back.add_new_presets();
        assert_eq!(back.snippets.len(), n - 1);
        // A first run has them all.
        assert!(HostsFile::default().snippet(ROTATING_PS).is_some());
    }

    #[test]
    fn rotating_preset_has_folder_pattern_and_tail() {
        let s = preset_snippets().into_iter().find(|s| s.id == ROTATING_PS).unwrap();
        assert_eq!(s.placeholders(), ["folder", "pattern", "tail"]);
        let p: HashMap<String, String> = [("folder".into(), r"C:\tomee's logs".into()), ("pattern".into(), "catalina.*.log".into()), ("tail".into(), "300".into())].into();
        let cmd = render_template(&s.template, &p);
        assert!(cmd.contains(r"$d='C:\tomee''s logs'; $p='catalina.*.log'; $n=[int]'300';"), "{cmd}");
    }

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
