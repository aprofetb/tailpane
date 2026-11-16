//! Actions and default key bindings.

use gpui_kit::*;

gpui_kit::actions!(
    tailpane,
    [
        // App level
        OpenFile,
        OpenRemote,
        OpenCommand,
        ManageHosts,
        CloseTab,
        NextTab,
        PrevTab,
        ReopenClosedTab,
        ToggleTabPosition,
        ToggleTheme,
        OpenSettings,
        SaveLayoutAs,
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
    ]
);

pub const LOG_CTX: &str = "LogView";

pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-o", OpenFile, None),
        KeyBinding::new("ctrl-shift-o", OpenRemote, None),
        KeyBinding::new("ctrl-shift-r", OpenCommand, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-f4", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-pagedown", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-pageup", PrevTab, None),
        KeyBinding::new("ctrl-shift-t", ReopenClosedTab, None),
        KeyBinding::new("ctrl-shift-b", ToggleTabPosition, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-\\", SplitRight, None),
        KeyBinding::new("ctrl-shift-\\", SplitDown, None),
        KeyBinding::new("ctrl-k w", ClosePane, None),
        KeyBinding::new("f6", FocusNextPane, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-f", Find, Some(LOG_CTX)),
        KeyBinding::new("f3", FindNext, Some(LOG_CTX)),
        KeyBinding::new("shift-f3", FindPrev, Some(LOG_CTX)),
        KeyBinding::new("ctrl-shift-f", ToggleFilter, Some(LOG_CTX)),
        KeyBinding::new("ctrl-l", ToggleFilter, Some(LOG_CTX)),
        KeyBinding::new("escape", CloseBars, Some(LOG_CTX)),
        KeyBinding::new("end", FollowTail, Some(LOG_CTX)),
        KeyBinding::new("ctrl-end", FollowTail, Some(LOG_CTX)),
        KeyBinding::new("home", GoTop, Some(LOG_CTX)),
        KeyBinding::new("ctrl-home", GoTop, Some(LOG_CTX)),
        KeyBinding::new("pageup", PageUp, Some(LOG_CTX)),
        KeyBinding::new("pagedown", PageDown, Some(LOG_CTX)),
        KeyBinding::new("up", LineUp, Some(LOG_CTX)),
        KeyBinding::new("down", LineDown, Some(LOG_CTX)),
        KeyBinding::new("ctrl-c", CopySelection, Some(LOG_CTX)),
        KeyBinding::new("ctrl-a", SelectAll, Some(LOG_CTX)),
        KeyBinding::new("ctrl-g", GoToLine, Some(LOG_CTX)),
        KeyBinding::new("ctrl-k ctrl-k", ClearView, Some(LOG_CTX)),
    ]);
}
