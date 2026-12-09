//! User settings (persisted to `settings.json`).

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tail_core::{SourceOptions, TextEncoding};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TabPosition {
    #[default]
    Top,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "mb")]
pub enum InitialLoad {
    WholeFile,
    LastMegabytes(u64),
}

impl Default for InitialLoad {
    fn default() -> Self {
        InitialLoad::WholeFile
    }
}

/// Colors a line or the matched text when a pattern matches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightRule {
    pub enabled: bool,
    pub name: String,
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    /// Theme palette slot (`"error"`, `"warning"`, `"info"`, `"success"`,
    /// `"muted"`, `"accent1"`..`"accent6"`) or a `#rrggbb` color.
    pub color: String,
    /// Color the whole line instead of only the matched text.
    pub whole_line: bool,
}

impl Default for HighlightRule {
    fn default() -> Self {
        HighlightRule { enabled: true, name: String::new(), pattern: String::new(), regex: false, case_sensitive: false, color: "accent1".into(), whole_line: false }
    }
}

/// Shows a shorter text for the lines a pattern matches. Display only: the
/// log is not changed, and filters still see the whole line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortenRule {
    pub enabled: bool,
    /// A regex. Every match is replaced by `show_as`.
    pub pattern: String,
    /// What to show instead of the match: text with `$1`, `${name}` for the
    /// pattern's groups (`$0` = the whole match). Empty removes the match.
    pub show_as: String,
}

impl Default for ShortenRule {
    fn default() -> Self {
        ShortenRule { enabled: true, pattern: String::new(), show_as: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Appearance
    /// `"system"`, `"light"`, `"dark"`, or the name of an installed theme.
    pub theme: String,
    /// Size of everything in Tailpane, log text included, in percent of
    /// Windows' display scaling (100 = as Windows draws other apps).
    pub ui_scale_percent: u16,
    pub tab_position: TabPosition,
    pub sidebar_width: f32,
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub show_line_numbers: bool,
    pub wrap_lines: bool,
    pub tab_width: u8,
    pub show_status_bar: bool,
    /// Text next to the icons in pane headers.
    pub pane_button_labels: bool,

    // Reading
    pub poll_interval_ms: u64,
    /// Tabs that are not on screen are checked this often (unread indicators).
    pub hidden_poll_interval_ms: u64,
    /// Fastest screen refresh while logs are growing.
    pub ui_refresh_ms: u64,
    /// When visible logs grow faster than this (lines/s), screen updates slow
    /// down so each update shows a fresh screenful instead of every line.
    pub busy_lines_per_sec: u64,
    /// `"auto"` or an encoding name (utf-8, utf-16le, windows-1252, ...).
    pub default_encoding: String,
    pub initial_load: InitialLoad,
    pub max_line_length: usize,
    pub strip_ansi: bool,
    /// Streams keep at most this much output on disk.
    pub stream_buffer_mb: u64,

    // Behavior
    pub follow_on_open: bool,
    /// Copy text to the clipboard as soon as it is selected with the mouse
    /// (no Ctrl+C needed).
    pub copy_on_select: bool,
    pub confirm_close_remote: bool,
    /// Keep the main window above other apps (title bar pin).
    pub always_on_top: bool,
    /// Run in Windows' Efficiency mode while the main window is minimized
    /// (and no picture-in-picture window is open).
    pub efficiency_when_minimized: bool,
    /// Defaults for new picture-in-picture windows.
    pub pip_opacity: f32,
    pub pip_flash: bool,
    pub pip_flash_on: crate::session::FlashOn,
    pub highlight_rules: Vec<HighlightRule>,
    /// "Shorten lines" rules, applied top to bottom.
    pub shorten_rules: Vec<ShortenRule>,
    pub recent_files: Vec<PathBuf>,
    pub recent_limit: usize,
    /// Changed keyboard shortcuts: action id -> shortcuts (an empty list
    /// removes the default ones). Actions not listed use their defaults.
    pub keybindings: std::collections::BTreeMap<String, Vec<String>>,
}

/// The interface scales offered in Settings and the Theme menu, in percent.
pub const UI_SCALE_STEPS: [u16; 8] = [80, 90, 100, 110, 125, 150, 175, 200];

/// The next step of `UI_SCALE_STEPS` above (`up`) or below `current`, or
/// `current` at either end. A value between steps goes to the nearest one in
/// that direction.
pub fn ui_scale_step(current: u16, up: bool) -> u16 {
    let next = if up { UI_SCALE_STEPS.iter().find(|&&s| s > current) } else { UI_SCALE_STEPS.iter().rev().find(|&&s| s < current) };
    next.copied().unwrap_or(current)
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "system".into(),
            ui_scale_percent: 100,
            tab_position: TabPosition::Top,
            sidebar_width: 240.0,
            font_family: "Cascadia Mono".into(),
            font_size: 13.0,
            line_height: 1.35,
            show_line_numbers: true,
            wrap_lines: false,
            tab_width: 4,
            show_status_bar: true,
            pane_button_labels: false,
            poll_interval_ms: 250,
            hidden_poll_interval_ms: 1000,
            ui_refresh_ms: 100,
            busy_lines_per_sec: 100,
            default_encoding: "auto".into(),
            initial_load: InitialLoad::WholeFile,
            max_line_length: 16 * 1024,
            strip_ansi: true,
            stream_buffer_mb: 256,
            follow_on_open: true,
            copy_on_select: false,
            confirm_close_remote: true,
            always_on_top: false,
            efficiency_when_minimized: true,
            pip_opacity: 1.0,
            pip_flash: true,
            pip_flash_on: crate::session::FlashOn::Shown,
            highlight_rules: default_highlight_rules(),
            shorten_rules: Vec::new(),
            recent_files: Vec::new(),
            recent_limit: 20,
            keybindings: Default::default(),
        }
    }
}

/// PiP opacity range: never fully invisible.
pub const OPACITY_MIN: f32 = 0.2;

pub fn clamp_opacity(v: f32) -> f32 {
    if v.is_finite() { v.clamp(OPACITY_MIN, 1.0) } else { 1.0 }
}

pub fn default_highlight_rules() -> Vec<HighlightRule> {
    let rule = |name: &str, pattern: &str, color: &str| HighlightRule {
        name: name.into(),
        pattern: pattern.into(),
        regex: true,
        case_sensitive: true,
        color: color.into(),
        whole_line: false,
        enabled: true,
    };
    vec![
        rule("Errors", r"\b(ERROR|ERR|FATAL|CRITICAL|Exception|Error)\b", "error"),
        rule("Warnings", r"\b(WARN|WARNING|Warning)\b", "warning"),
        rule("Info", r"\b(INFO|Information)\b", "info"),
        rule("Debug/trace", r"\b(DEBUG|TRACE|VERBOSE)\b", "muted"),
    ]
}

impl Settings {
    pub fn load() -> Settings {
        let mut s: Settings = crate::store::load_or_default(&crate::paths::settings_file());
        s.sanitize();
        s
    }

    pub fn save(&self) -> anyhow::Result<()> {
        crate::store::save(&crate::paths::settings_file(), self)
    }

    /// Clamps values a hand-edited file could break.
    pub fn sanitize(&mut self) {
        self.font_size = self.font_size.clamp(6.0, 48.0);
        self.ui_scale_percent = self.ui_scale_percent.clamp(50, 300);
        self.line_height = self.line_height.clamp(1.0, 3.0);
        self.poll_interval_ms = self.poll_interval_ms.clamp(20, 10_000);
        self.hidden_poll_interval_ms = self.hidden_poll_interval_ms.clamp(self.poll_interval_ms, 60_000);
        self.ui_refresh_ms = self.ui_refresh_ms.clamp(16, 1000);
        self.busy_lines_per_sec = self.busy_lines_per_sec.clamp(20, 100_000);
        self.max_line_length = self.max_line_length.clamp(256, 4 << 20);
        self.stream_buffer_mb = self.stream_buffer_mb.clamp(1, 16 * 1024);
        self.sidebar_width = self.sidebar_width.clamp(120.0, 600.0);
        self.tab_width = self.tab_width.clamp(1, 16);
        self.recent_limit = self.recent_limit.clamp(0, 100);
        self.pip_opacity = clamp_opacity(self.pip_opacity);
        if self.font_family.trim().is_empty() {
            self.font_family = "Cascadia Mono".into();
        }
    }

    pub fn remember_recent(&mut self, p: PathBuf) {
        self.recent_files.retain(|x| x != &p);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(self.recent_limit);
    }

    /// Engine options for a file or stream, after per-session overrides.
    pub fn source_options(&self, encoding_override: Option<&str>) -> SourceOptions {
        let enc_name = encoding_override.unwrap_or(&self.default_encoding);
        SourceOptions {
            encoding: if enc_name == "auto" { None } else { TextEncoding::from_name(enc_name) },
            initial_tail_bytes: match self.initial_load {
                InitialLoad::WholeFile => None,
                InitialLoad::LastMegabytes(mb) => Some(mb.max(1) << 20),
            },
            strip_ansi: self.strip_ansi,
            max_line_bytes: self.max_line_length,
            poll_interval: Duration::from_millis(self.poll_interval_ms),
            identity_interval: Duration::from_millis(self.poll_interval_ms.max(1000)),
            spool_cap_bytes: self.stream_buffer_mb << 20,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let s: Settings = serde_json::from_str(r#"{"font_size": 99, "theme": "dark"}"#).unwrap();
        assert_eq!(s.theme, "dark");
        assert_eq!(s.font_family, "Cascadia Mono");
        assert_eq!(s.ui_scale_percent, 100);
        assert!(!s.copy_on_select);
        let mut s = s;
        s.sanitize();
        assert_eq!(s.font_size, 48.0);
        let mut s: Settings = serde_json::from_str(r#"{"ui_scale_percent": 1000}"#).unwrap();
        s.sanitize();
        assert_eq!(s.ui_scale_percent, 300);
    }

    #[test]
    fn ui_scale_steps_up_and_down_and_stop_at_the_ends() {
        assert_eq!(ui_scale_step(100, true), 110);
        assert_eq!(ui_scale_step(100, false), 90);
        assert_eq!(ui_scale_step(200, true), 200);
        assert_eq!(ui_scale_step(80, false), 80);
        // Hand-edited values between steps, or outside them.
        assert_eq!(ui_scale_step(130, true), 150);
        assert_eq!(ui_scale_step(130, false), 125);
        assert_eq!(ui_scale_step(300, false), 200);
        assert_eq!(ui_scale_step(50, true), 80);
    }

    #[test]
    fn default_rules_compile() {
        for r in default_highlight_rules() {
            regex::Regex::new(&r.pattern).unwrap();
        }
    }

    #[test]
    fn recent_files_dedupe_and_cap() {
        let mut s = Settings { recent_limit: 2, ..Default::default() };
        s.remember_recent("a".into());
        s.remember_recent("b".into());
        s.remember_recent("a".into());
        s.remember_recent("c".into());
        assert_eq!(s.recent_files, vec![PathBuf::from("c"), PathBuf::from("a")]);
    }
}
