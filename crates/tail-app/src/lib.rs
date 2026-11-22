//! Tailpane application model, independent of the UI toolkit.
//!
//! Everything here is plain data with JSON persistence, so the UI layer can
//! be replaced without touching settings, sessions or workspaces.

pub mod bundle;
pub mod credentials;
pub mod layout;
pub mod paths;
pub mod remote;
pub mod session;
pub mod settings;
pub mod store;
pub mod workspaces;

pub use layout::{Axis, DropZone, LayoutNode, PaneId, SavedLayout};
pub use remote::{AuthMethod, HostProfile, Snippet};
pub use session::{FilterState, FlashOn, FloatPane, PipPane, Rect, Session, SessionId, SourceSpec, ViewPrefs, Workspace};
pub use settings::{HighlightRule, InitialLoad, Settings, ShortenRule, TabPosition, UI_SCALE_STEPS, ui_scale_step};

/// Tests that change `TAILPANE_HOME` run one at a time.
#[cfg(test)]
pub(crate) fn with_test_home(f: impl FnOnce(&std::path::Path)) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: serialized by LOCK.
    unsafe { std::env::set_var("TAILPANE_HOME", dir.path()) };
    f(dir.path());
}
