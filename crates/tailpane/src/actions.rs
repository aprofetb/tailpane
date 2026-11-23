//! Actions, their default key bindings, and the user's changes to them
//! (Settings › Keyboard shortcuts).

use std::rc::Rc;

use gpui_kit::*;

use crate::live::UiConfig;

gpui_kit::actions!(
    tailpane,
    [
        // App level
        OpenFile,
        OpenRemote,
        OpenCommand,
        OpenRotating,
        ManageHosts,
        CloseTab,
        NextTab,
        PrevTab,
        ReopenClosedTab,
        RestartAllTabs,
        RestartTabsOnScreen,
        ToggleTabPosition,
        ToggleTheme,
        LargerInterface,
        SmallerInterface,
        OpenSettings,
        SplitRight,
        SplitDown,
        ClosePane,
        FocusNextPane,
        Quit,
        // Log view
        Find,
        FindNext,
        FindPrev,
        ToggleFilter,
        FindAllPanes,
        FilterAllPanes,
        CloseBars,
        FollowTail,
        GoTop,
        PageUp,
        PageDown,
        LineUp,
        LineDown,
        CopySelection,
        SelectAll,
        GoToLine,
        ClearView,
        ToggleWrap,
        ToggleOriginalLines,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ScrollLineStart,
        ScrollLineEnd,
        SaveSelection,
        SaveShownLines,
        OpenWorkspace,
        SessionInfo,
        ToggleAlwaysOnTop,
        FloatTab,
        PipTab,
    ]
);

pub const LOG_CTX: &str = "LogView";

/// An action that can have keyboard shortcuts.
pub struct Command {
    /// Stable id, used in settings (`keybindings`).
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    /// Key context the shortcut works in (`None` = anywhere in the window).
    pub context: Option<&'static str>,
    pub defaults: &'static [&'static str],
    pub make: fn() -> Box<dyn Action>,
}

macro_rules! cmd {
    ($id:ident, $label:literal, $group:literal, $ctx:expr, [$($k:literal),*]) => {
        Command { id: stringify!($id), label: $label, group: $group, context: $ctx, defaults: &[$($k),*], make: || Box::new($id) }
    };
}

pub const GROUPS: &[&str] = &["General", "Tabs", "Panes and grid", "Log view"];

/// Every action with shortcuts, in the order shown in settings.
pub const COMMANDS: &[Command] = &[
    cmd!(OpenSettings, "Open settings", "General", None, ["ctrl-,"]),
    cmd!(OpenFile, "Open file", "General", None, ["ctrl-o"]),
    cmd!(OpenRemote, "Open remote log (SSH)", "General", None, ["ctrl-shift-o"]),
    cmd!(OpenCommand, "Run local command", "General", None, ["ctrl-shift-r"]),
    cmd!(OpenRotating, "Open rotating log (newest file matching a pattern)", "General", None, []),
    cmd!(ManageHosts, "Manage SSH hosts", "General", None, []),
    cmd!(OpenWorkspace, "Open a workspace in a new window", "General", None, []),
    cmd!(ToggleTheme, "Toggle light / dark", "General", None, []),
    cmd!(LargerInterface, "Larger interface (interface scale one step up)", "General", None, []),
    cmd!(SmallerInterface, "Smaller interface (interface scale one step down)", "General", None, []),
    cmd!(ToggleTabPosition, "Tabs on top / on the left", "General", None, ["ctrl-shift-b"]),
    cmd!(ToggleAlwaysOnTop, "Keep the window on top", "General", None, ["ctrl-shift-a"]),
    cmd!(Quit, "Quit", "General", None, ["ctrl-q"]),
    cmd!(CloseTab, "Close tab", "Tabs", None, ["ctrl-w", "ctrl-f4"]),
    cmd!(ReopenClosedTab, "Reopen closed tab", "Tabs", None, ["ctrl-shift-t"]),
    cmd!(RestartAllTabs, "Restart all tabs (reopen files, rerun commands, reconnect)", "Tabs", None, []),
    cmd!(RestartTabsOnScreen, "Restart the tabs on screen", "Tabs", None, []),
    cmd!(NextTab, "Next tab", "Tabs", None, ["ctrl-tab", "ctrl-pagedown"]),
    cmd!(PrevTab, "Previous tab", "Tabs", None, ["ctrl-shift-tab", "ctrl-pageup"]),
    cmd!(SessionInfo, "Session info", "Tabs", None, ["ctrl-i"]),
    cmd!(FloatTab, "Floating copy", "Tabs", None, ["ctrl-shift-n"]),
    cmd!(PipTab, "Picture in picture", "Tabs", None, ["ctrl-shift-p"]),
    cmd!(SplitRight, "Split right", "Panes and grid", None, ["ctrl-\\"]),
    cmd!(SplitDown, "Split down", "Panes and grid", None, ["ctrl-shift-\\"]),
    cmd!(ClosePane, "Close pane", "Panes and grid", None, ["ctrl-k w"]),
    cmd!(FocusNextPane, "Next pane", "Panes and grid", None, ["f6"]),
    cmd!(Find, "Find", "Log view", Some(LOG_CTX), ["ctrl-f"]),
    cmd!(FindNext, "Find next", "Log view", Some(LOG_CTX), ["f3"]),
    cmd!(FindPrev, "Find previous", "Log view", Some(LOG_CTX), ["shift-f3"]),
    cmd!(ToggleFilter, "Filter", "Log view", Some(LOG_CTX), ["ctrl-shift-f", "ctrl-l"]),
    cmd!(FindAllPanes, "Find in all panes (Find with All panes on)", "Log view", Some(LOG_CTX), []),
    cmd!(FilterAllPanes, "Filter all panes (Filter with All panes on)", "Log view", Some(LOG_CTX), []),
    cmd!(CloseBars, "Close find / filter, clear selection", "Log view", Some(LOG_CTX), ["escape"]),
    cmd!(FollowTail, "Follow the end", "Log view", Some(LOG_CTX), ["end", "ctrl-end"]),
    cmd!(GoTop, "Go to top", "Log view", Some(LOG_CTX), ["home", "ctrl-home"]),
    cmd!(PageUp, "Page up", "Log view", Some(LOG_CTX), ["pageup"]),
    cmd!(PageDown, "Page down", "Log view", Some(LOG_CTX), ["pagedown"]),
    cmd!(LineUp, "Line up", "Log view", Some(LOG_CTX), ["up"]),
    cmd!(LineDown, "Line down", "Log view", Some(LOG_CTX), ["down"]),
    cmd!(GoToLine, "Go to line", "Log view", Some(LOG_CTX), ["ctrl-g"]),
    cmd!(CopySelection, "Copy", "Log view", Some(LOG_CTX), ["ctrl-c"]),
    cmd!(SelectAll, "Select all", "Log view", Some(LOG_CTX), ["ctrl-a"]),
    cmd!(ClearView, "Clear view", "Log view", Some(LOG_CTX), ["ctrl-k ctrl-k"]),
    cmd!(ToggleWrap, "Wrap long lines", "Log view", Some(LOG_CTX), ["alt-z"]),
    cmd!(ToggleOriginalLines, "Show original lines (ignore Shorten lines rules)", "Log view", Some(LOG_CTX), []),
    cmd!(ZoomIn, "Zoom in", "Log view", Some(LOG_CTX), ["ctrl-=", "ctrl-+", "ctrl-shift-="]),
    cmd!(ZoomOut, "Zoom out", "Log view", Some(LOG_CTX), ["ctrl--"]),
    cmd!(ZoomReset, "Reset zoom", "Log view", Some(LOG_CTX), ["ctrl-0"]),
    cmd!(ScrollLineStart, "Scroll to line start", "Log view", Some(LOG_CTX), ["shift-home"]),
    cmd!(ScrollLineEnd, "Scroll to line end", "Log view", Some(LOG_CTX), ["shift-end"]),
    cmd!(SaveSelection, "Save selection to file", "Log view", Some(LOG_CTX), ["ctrl-shift-s"]),
    cmd!(SaveShownLines, "Save shown lines to file", "Log view", Some(LOG_CTX), ["ctrl-s"]),
];

pub fn command(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// The shortcuts in effect for a command: the user's, else the defaults.
pub fn effective(id: &str, cx: &App) -> Vec<String> {
    let overrides = cx.try_global::<UiConfig>().map(|c| &c.settings.keybindings);
    match overrides.and_then(|o| o.get(id)) {
        Some(v) => v.clone(),
        None => command(id).map(|c| c.defaults.iter().map(|s| s.to_string()).collect()).unwrap_or_default(),
    }
}

/// Whether two commands' shortcuts can clash (a shortcut that works
/// everywhere clashes with every context).
pub fn contexts_overlap(a: Option<&str>, b: Option<&str>) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// (Re)binds all keys: the toolkit's own bindings stay, Tailpane's come from
/// the defaults plus the user's changes. Call after changing `keybindings`.
pub fn apply(cx: &mut App) {
    let keymap = cx.key_bindings();
    let others: Vec<KeyBinding> = keymap.borrow().bindings().filter(|b| !b.action().name().starts_with("tailpane::")).cloned().collect();
    let mut ours = Vec::new();
    for c in COMMANDS {
        let predicate = c.context.and_then(|ctx| KeyBindingContextPredicate::parse(ctx).ok()).map(Rc::new);
        for keys in effective(c.id, cx) {
            match KeyBinding::load(&keys, (c.make)(), predicate.clone(), false, None, cx) {
                Ok(b) => ours.push(b),
                Err(e) => eprintln!("ignoring shortcut \"{keys}\" for {}: {e:?}", c.id),
            }
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(others);
    cx.bind_keys(ours);
}

/// Display parts of a shortcut: one group of key caps per keystroke
/// ("ctrl-k w" -> [[Ctrl, K], [W]]).
pub fn key_caps(binding: &str) -> Vec<Vec<String>> {
    binding.split_whitespace().map(stroke_caps).collect()
}

fn stroke_caps(stroke: &str) -> Vec<String> {
    let mut caps = Vec::new();
    let mut rest = stroke;
    loop {
        let mut found = false;
        for (prefix, name) in [("ctrl-", "Ctrl"), ("alt-", "Alt"), ("shift-", "Shift"), ("cmd-", "Win"), ("win-", "Win"), ("super-", "Win"), ("secondary-", "Ctrl"), ("fn-", "Fn")] {
            // A lone "-" key is the key itself, not a separator.
            if rest.len() > prefix.len() && rest.starts_with(prefix) {
                caps.push(name.to_string());
                rest = &rest[prefix.len()..];
                found = true;
                break;
            }
        }
        if !found {
            break;
        }
    }
    let key = match rest {
        "escape" => "Esc".to_string(),
        "pageup" => "PgUp".to_string(),
        "pagedown" => "PgDn".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Del".to_string(),
        "enter" => "Enter".to_string(),
        "space" => "Space".to_string(),
        "tab" => "Tab".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    };
    caps.push(key);
    caps
}

/// "Ctrl+Shift+F" (chords as "Ctrl+K W").
pub fn shortcut_text(binding: &str) -> String {
    key_caps(binding).iter().map(|s| s.join("+")).collect::<Vec<_>>().join(" ")
}

/// A tooltip with the command's current first shortcut, e.g. "Find (Ctrl+F)".
pub fn tip(text: &str, id: &str, cx: &App) -> String {
    match effective(id, cx).first() {
        Some(k) => format!("{text} ({})", shortcut_text(k)),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would bring in gpui's `test` macro instead of the standard one.
    use super::{COMMANDS, GROUPS, key_caps, shortcut_text};
    use gpui_kit::Keystroke;

    #[test]
    fn key_caps_for_display() {
        assert_eq!(key_caps("ctrl-shift-f"), vec![vec!["Ctrl", "Shift", "F"]]);
        assert_eq!(key_caps("ctrl-k w"), vec![vec!["Ctrl", "K"], vec!["W"]]);
        assert_eq!(key_caps("ctrl--"), vec![vec!["Ctrl", "-"]]);
        assert_eq!(key_caps("shift-f3"), vec![vec!["Shift", "F3"]]);
        assert_eq!(key_caps("escape"), vec![vec!["Esc"]]);
        assert_eq!(shortcut_text("ctrl-pagedown"), "Ctrl+PgDn");
        assert_eq!(shortcut_text("ctrl-k ctrl-k"), "Ctrl+K Ctrl+K");
    }

    #[test]
    fn commands_have_unique_ids_and_known_groups() {
        let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), COMMANDS.len());
        assert!(COMMANDS.iter().all(|c| GROUPS.contains(&c.group)));
        // Every default parses as a keystroke sequence.
        for c in COMMANDS {
            for k in c.defaults {
                for stroke in k.split_whitespace() {
                    assert!(Keystroke::parse(Box::leak(stroke.to_string().into_boxed_str())).is_ok(), "{} {k}", c.id);
                }
            }
        }
    }
}
