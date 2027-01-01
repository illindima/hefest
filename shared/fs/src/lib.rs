//! Hefest workspace services: the gitignore-aware file index, the debounced file watcher,
//! parallel project search, and file operations (create, delete, move, copy). All of these run off the UI thread.

pub mod index;
pub mod ops;
pub mod scans;
pub mod search;
pub mod watcher;

pub use index::{IgnoreFilter, beside, scan, scan_again};
pub use scans::Scans;
pub use watcher::{FsBatch, FsChange, Watcher};
