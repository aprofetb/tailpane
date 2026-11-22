//! Tailpane engine: follows files and streams with a sparse line index.
//!
//! No UI dependency. A UI asks a [`LogSource`] for a [`Snapshot`] and for
//! the lines it needs to draw, and gets woken through [`Engine::set_waker`].

pub mod encoding;
pub mod engine;
pub mod fsutil;
pub mod index;
pub mod process;
pub mod rotating;
pub mod search;
pub mod shorten;
pub mod source;
pub mod time;

pub use encoding::TextEncoding;
pub use engine::Engine;
pub use process::ProcessFeed;
pub use search::{FilterSpec, LineFilter, MatchOptions, Matcher};
pub use shorten::Shortener;
pub use source::{Line, LogSource, Origin, ResetReason, Snapshot, SourceId, SourceOptions, Status, StreamWriter, Waker};
