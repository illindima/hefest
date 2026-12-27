//! Hefest UI: ratatui rendering of [`hefest_tui_state::AppState`], the [`Pane`] trait and the
//! built-in panes. This crate never performs I/O.

pub mod find;
pub mod finder;
pub mod pane;
pub mod panes;
pub mod theme;
pub mod view;

pub use find::{FindOutcome, FindPopup, FindSearch};
pub use finder::{Finder, FinderOutcome};
pub use pane::{
    Attachment, DiffContent, GitInfo, GitRequest, LineMarks, Pane, PaneMsg, PaneOutcome,
    PaneStatus, Panes, PreviewMsg, RenderCtx, RepoTab, Request, SharedClipboard, Wish,
};
pub use panes::{BrainRequest, Go, PreviewDoc, RepoView, TicketPage};
pub use theme::{Glyphs, Theme};
pub use view::{FrameLayout, Overlay, chrome_areas, render, render_with};
