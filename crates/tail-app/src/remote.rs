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
        let len = after.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(after.len());
        let name = &after[..len];
        if !name.is_empty() && after[len..].starts_with('}') && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
        rest = after;
    }
    out
}

/// Start of a template block holding a PowerShell script: `{script: ...}`.
/// The script (placeholders filled in) is sent base64-encoded and decoded on
/// the server, so whatever shell the SSH server runs commands with (cmd,
/// PowerShell, a POSIX shell) passes it unchanged: `$` and quotes in it need
/// no escaping. Its braces must balance.
pub const SCRIPT_BLOCK: &str = "{script:";

/// Length of the `{...}` block at the start of `s`, if its braces balance.
fn block_len(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The argument that runs `script` in `powershell.exe -Command`: only
/// base64 inside, nothing a shell would expand or unquote.
fn encoded_script(script: &str) -> String {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(script.as_bytes());
    format!(r#""Invoke-Expression ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{b64}')))""#)
}

/// Replaces `{name}` with values in one pass (a value containing `{x}` is
/// not expanded again). Unknown placeholders are left as typed. A value that
/// sits inside single quotes in the template has its own single quotes
/// escaped for the shell: `''` for PowerShell, `'\''` for POSIX shells.
/// `{script: ...}` blocks are encoded (see [`SCRIPT_BLOCK`]).
pub fn render_template(template: &str, params: &HashMap<String, String>) -> String {
    let lower = template.to_ascii_lowercase();
    render(template, params, lower.contains("powershell") || lower.contains("pwsh"), true)
}

/// Like [`render_template`], but `{script: ...}` blocks show their script
/// (placeholders filled in) instead of the encoded form: for previews.
pub fn render_template_readable(template: &str, params: &HashMap<String, String>) -> String {
    let lower = template.to_ascii_lowercase();
    render(template, params, lower.contains("powershell") || lower.contains("pwsh"), false)
}

fn render(template: &str, params: &HashMap<String, String>, powershell: bool, encode: bool) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut in_single = false;
    let mut rest = template;
    while let Some(c) = rest.chars().next() {
        if !in_single
            && rest.starts_with(SCRIPT_BLOCK)
            && let Some(len) = block_len(rest)
        {
            let script = render(rest[SCRIPT_BLOCK.len()..len - 1].trim(), params, true, encode);
            if encode {
                out.push_str(&encoded_script(&script));
            } else {
                out.push_str(SCRIPT_BLOCK);
                out.push(' ');
                out.push_str(&script);
                out.push('}');
            }
            rest = &rest[len..];
            continue;
        }
        if c == '{'
            && let Some(end) = rest[1..].find('}')
        {
            let name = &rest[1..1 + end];
            if let Some(v) = params.get(name) {
                if in_single {
                    out.push_str(&if powershell { ps_quote(v) } else { v.replace('\'', "'\\''") });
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

/// Escapes a value for a PowerShell single-quoted string: doubles every
/// character PowerShell treats as a single quote (', and the typographic
/// ‘ ’ ‚ ‛, which it accepts too).
fn ps_quote(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    for c in v.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out
}

/// The in-band reset sequence as the rotating preset prints it (see
/// `tail_core::CONTROL_PREFIX`).
const RESET_MARK: &str = "]tailpane;reset;";

/// If the template prints the in-band reset sequence, returns it with
/// `token` in the sequence. The tab then obeys only sequences carrying the
/// token, which the lines of a log cannot know.
pub fn bind_controls(template: &str, token: &str) -> Option<String> {
    template.contains(RESET_MARK).then(|| template.replace(RESET_MARK, &format!("]tailpane;{token};reset;")))
}

/// A random hex token for [`bind_controls`].
pub fn random_token() -> String {
    let mut b = [0u8; 12];
    if getrandom::fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b.copy_from_slice(&t.to_le_bytes()[..12]);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Id of the preset that follows rotating logs on a Windows host.
pub const ROTATING_PS: &str = "ps-rotating";

/// The rotating preset as first shipped: it broke when the SSH server runs
/// commands with PowerShell (which expanded the script's `$` variables).
const ROTATING_PS_V1: &str = r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $d='{folder}'; $p='{pattern}'; $n=[int]'{tail}'; $o=[Console]::Out; $cur=''; $fs=$null; $rd=$null; $part=''; $k=0; $said=$false; while($true){ if($k % 2 -eq 0){ $f=Get-ChildItem -LiteralPath $d -Filter $p -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -like $p } | Sort-Object { [regex]::Replace($_.Name.ToLower(),'\d+',{ $args[0].Value.PadLeft(20,'0') }) } | Select-Object -Last 1; if($f -and $f.FullName -ne $cur){ if($rd){ $rd.Dispose() }; $first=($cur -eq ''); $cur=$f.FullName; $o.Write([char]27+']tailpane;reset;'+$f.Name+[char]7+[char]10); $fs=[IO.File]::Open($cur,'Open','Read','ReadWrite,Delete'); $len=$fs.Length; $rd=New-Object IO.StreamReader($fs,[Text.Encoding]::Default,$true); $part=''; if($first){ if($n -gt 0){ Get-Content -LiteralPath $cur -Tail $n | ForEach-Object { $o.WriteLine($_) } }; $fs.Position=$len; $rd.DiscardBufferedData() } } elseif(-not $f -and -not $cur -and -not $said){ $o.WriteLine('waiting for a file matching '+$p+' in '+$d); $said=$true } }; $k++; if($rd){ if($fs.Length -lt $fs.Position){ $fs.Position=0; $rd.DiscardBufferedData(); $part='' }; $t=$rd.ReadToEnd(); if($t){ $t=$part+$t; $i=$t.LastIndexOf([char]10); if($i -ge 0){ $o.Write($t.Substring(0,$i+1)); $part=$t.Substring($i+1) } else { $part=$t } } }; Start-Sleep -Milliseconds 500 }""#;

/// Earlier texts of presets: (preset id, old template). The first rotating
/// preset broke under PowerShell; the others left numbers and names
/// unquoted, or (Get-Content) let a path break out of its quotes.
const OLD_PRESETS: [(&str, &str); 5] = [
    (ROTATING_PS, ROTATING_PS_V1),
    ("ps-get-content", r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Content -LiteralPath '{path}' -Tail {lines} -Wait""#),
    ("posix-tail", "tail -n {lines} -F '{path}'"),
    ("journalctl", "journalctl -f -n {lines} -u {unit}"),
    ("docker-logs", "docker logs -f --tail {lines} {container}"),
];

/// Upgrades a template that is an earlier version of a preset (in a
/// snippet list or a saved tab) to the current one. Returns whether it changed.
pub fn upgrade_template(t: &mut String) -> bool {
    if let Some((id, _)) = OLD_PRESETS.iter().find(|(_, old)| t.as_str() == *old)
        && let Some(s) = preset_snippets().into_iter().find(|s| s.id == *id)
    {
        *t = s.template;
        return true;
    }
    false
}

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
            r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command {script: [Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Content -LiteralPath '{path}' -Tail ([int]'{lines}') -Wait}"#,
            "Windows host (e.g. Bitvise SSH Server). Forces UTF-8 output.",
        ),
        s(
            ROTATING_PS,
            "PowerShell: newest file matching a pattern (follows rotation)",
            r#"powershell.exe -NoLogo -NoProfile -NonInteractive -Command {script: [Console]::OutputEncoding=[Text.Encoding]::UTF8; $ErrorActionPreference='Stop'; $d='{folder}'; $p='{pattern}'; $n=[int]'{tail}'; $o=[Console]::Out; $cur=''; $fs=$null; $rd=$null; $part=''; $k=0; $said=''; while($true){ try { if($k % 2 -eq 0){ $f=Get-ChildItem -LiteralPath $d -Filter $p -File -ErrorAction SilentlyContinue | Where-Object { $_.Name -like $p } | Sort-Object { [regex]::Replace($_.Name.ToLower(),'\d+',{ $args[0].Value.PadLeft(20,'0') }) } | Select-Object -Last 1; if($f -and $f.FullName -ne $cur){ if($rd){ $rd.Dispose(); $rd=$null }; $first=($cur -eq ''); $cur=$f.FullName; $fs=[IO.File]::Open($cur,'Open','Read','ReadWrite,Delete'); $len=$fs.Length; $rd=New-Object IO.StreamReader($fs,[Text.Encoding]::Default,$true); $part=''; $said=''; $o.Write([char]27+']tailpane;reset;'+$f.Name+[char]7+[char]10); if($first -and $n -gt 0){ Get-Content -LiteralPath $cur -Tail $n | ForEach-Object { $o.WriteLine($_) } }; if($first){ $fs.Position=$len; $rd.DiscardBufferedData() } } elseif(-not $f -and -not $cur -and -not $said){ $said='waiting for a file matching '+$p+' in '+$d; $o.WriteLine($said) } }; if($rd){ if($fs.Length -lt $fs.Position){ $fs.Position=0; $rd.DiscardBufferedData(); $part='' }; $t=$rd.ReadToEnd(); if($t){ $t=$part+$t; $i=$t.LastIndexOf([char]10); if($i -ge 0){ $o.Write($t.Substring(0,$i+1)); $part=$t.Substring($i+1) } else { $part=$t } } } } catch { $m='error: '+$_.Exception.Message; if($m -ne $said){ $o.WriteLine($m); $said=$m }; if($rd){ $rd.Dispose() }; $rd=$null; $cur='' }; $k++; Start-Sleep -Milliseconds 500 }}"#,
            "Windows host. For logs whose name changes (catalina.2026-11-18.log): follows the last file, in name order, \
             matching {pattern} in {folder}, and switches to the next one when it appears (the tab starts over). \
             After a reconnect (e.g. the PC woke up) the tab also starts over with the last {tail} lines of the newest file.",
        ),
        s("posix-tail", "POSIX: tail -F", "tail -n '{lines}' -F '{path}'", "Linux/macOS host. Follows across rotation."),
        s("journalctl", "journalctl -f", "journalctl -f -n '{lines}' -u '{unit}'", "systemd unit logs."),
        s("docker-logs", "docker logs -f", "docker logs -f --tail '{lines}' '{container}'", "Container output."),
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

    /// Adds presets that came with a newer version (once each) and upgrades
    /// known broken versions of presets.
    pub fn add_new_presets(&mut self) {
        for s in &mut self.snippets {
            upgrade_template(&mut s.template);
        }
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
    fn values_cannot_break_out_of_their_quotes() {
        let p = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
        // PowerShell also closes a string at typographic quotes: all are doubled.
        let t = "powershell.exe -Command Get-Content -LiteralPath '{path}'";
        assert_eq!(render_template(t, &p("path", "C:\\John’s logs\\a.log")), "powershell.exe -Command Get-Content -LiteralPath 'C:\\John’’s logs\\a.log'");
        assert_eq!(render_template(t, &p("path", "a'; calc; '")), "powershell.exe -Command Get-Content -LiteralPath 'a''; calc; '''");
        // POSIX presets quote numbers and names too.
        let tail = preset_snippets().into_iter().find(|s| s.id == "posix-tail").unwrap();
        let mut ps = p("path", "/var/log/a.log");
        ps.insert("lines".into(), "10; reboot".into());
        assert_eq!(render_template(&tail.template, &ps), "tail -n '10; reboot' -F '/var/log/a.log'");
        // Get-Content runs as an encoded script: nothing in a value reaches the outer shell.
        let gc = preset_snippets().into_iter().find(|s| s.id == "ps-get-content").unwrap();
        let mut ps = p("path", "C:\\$(calc)\\\"&calc&\"\\a.log");
        ps.insert("lines".into(), "100".into());
        let cmd = render_template(&gc.template, &ps);
        assert!(!cmd.contains("calc") && !cmd.contains("$("), "{cmd}");
        assert!(render_template_readable(&gc.template, &ps).contains("-LiteralPath 'C:\\$(calc)\\\"&calc&\"\\a.log' -Tail ([int]'100')"));
    }

    #[test]
    fn old_preset_texts_are_upgraded() {
        for (id, old) in OLD_PRESETS {
            let mut t = old.to_string();
            assert!(upgrade_template(&mut t), "{id}");
            assert_eq!(t, preset_snippets().into_iter().find(|s| s.id == id).unwrap().template);
            assert!(!upgrade_template(&mut t), "current text stays");
        }
        let mut own = "tail -n {lines} -F '{path}' | grep x".to_string();
        assert!(!upgrade_template(&mut own), "the user's own templates are left alone");
    }

    #[test]
    fn reset_sequence_gets_the_tab_token() {
        let rot = preset_snippets().into_iter().find(|s| s.id == ROTATING_PS).unwrap();
        let t = bind_controls(&rot.template, "abc123").unwrap();
        assert!(t.contains("]tailpane;abc123;reset;") && !t.contains("]tailpane;reset;"));
        assert!(bind_controls("tail -F '{path}'", "abc123").is_none());
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 24);
        assert_ne!(a, b);
    }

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
        let shown = render_template_readable(&s.template, &p);
        assert!(shown.contains(r"$d='C:\tomee''s logs'; $p='catalina.*.log'; $n=[int]'300';"), "{shown}");
        // Sent encoded: nothing a cmd or PowerShell login shell would expand.
        let cmd = render_template(&s.template, &p);
        assert!(!cmd.contains('$') && cmd.matches('"').count() == 2, "{cmd}");
    }

    #[test]
    fn script_blocks_are_sent_encoded() {
        use base64::Engine as _;
        let t = r#"powershell.exe -Command {script: $d='{folder}'; if($d){ "in $d" }} # {folder}"#;
        assert_eq!(placeholders(t), ["folder"]);
        let p: HashMap<String, String> = [("folder".into(), r"C:\it's".into())].into();
        let script = r#"$d='C:\it''s'; if($d){ "in $d" }"#;
        assert_eq!(render_template_readable(t, &p), format!("powershell.exe -Command {{script: {script}}} # C:\\it's"));
        let cmd = render_template(t, &p);
        let b64 = cmd.split('\'').nth(1).unwrap();
        assert_eq!(String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap(), script);
        assert!(cmd.starts_with(r#"powershell.exe -Command "Invoke-Expression ("#) && cmd.ends_with(r#"')))" # C:\it's"#), "{cmd}");
        // Unbalanced braces: left as typed.
        assert_eq!(render_template("x {script: {", &p), "x {script: {");
    }

    #[test]
    fn broken_rotating_preset_is_upgraded() {
        let mut old: HostsFile = serde_json::from_str(r#"{"hosts":[],"snippets":[],"seen_presets":[]}"#).unwrap();
        old.snippets.push(Snippet { id: ROTATING_PS.into(), name: "mine".into(), template: ROTATING_PS_V1.into(), description: String::new() });
        old.snippets.push(Snippet { id: "x".into(), name: "x".into(), template: "edited".into(), description: String::new() });
        old.add_new_presets();
        assert_eq!(old.snippet(ROTATING_PS).unwrap().name, "mine");
        assert!(old.snippet(ROTATING_PS).unwrap().template.contains(SCRIPT_BLOCK));
        assert_eq!(old.snippet("x").unwrap().template, "edited");
        let mut t = "edited".to_string();
        assert!(!upgrade_template(&mut t));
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
