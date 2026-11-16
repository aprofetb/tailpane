//! Tailpane application model, independent of the UI toolkit.
//!
//! Everything here is plain data with JSON persistence, so the UI layer can
//! be replaced without touching settings, sessions or saved layouts.

pub mod credentials;
pub mod layout;
pub mod paths;
pub mod remote;
pub mod session;
pub mod settings;
pub mod store;

pub use layout::{Axis, DropZone, LayoutNode, PaneId, SavedLayout};
pub use remote::{AuthMethod, HostProfile, Snippet};
pub use session::{Session, SessionId, SourceSpec, Workspace};
pub use settings::{HighlightRule, InitialLoad, Settings, TabPosition};
