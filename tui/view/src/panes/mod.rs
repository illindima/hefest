//! Built-in panes: editor, previews, file tree, project search, source control, diff, history, help
//! and placeholders.

pub(crate) mod agents;
mod brain;
mod diff;
mod editor;
mod file_tree;
pub(crate) mod git;
mod help;
mod log;
mod preview;
mod scratch;
mod search;
mod terminal;
mod tickets;
mod welcome;
mod worktrees;

pub use agents::AgentsPane;
pub(crate) use agents::status_style;
pub use brain::{BrainPane, BrainRequest, parse_new};
pub use diff::DiffPane;
pub use editor::EditorPane;
pub use file_tree::FileTreePane;
pub use git::GitPane;
pub use help::HelpPane;
pub use log::{LOG_PAGE, LogPane};
pub use preview::{Doc as PreviewDoc, Go, PreviewPane};
pub use scratch::ScratchPane;
pub use search::SearchPane;
pub use terminal::TerminalPane;
pub use tickets::{TicketPage, TicketsPane};
pub use welcome::WelcomePane;
pub use worktrees::{RepoView, WorktreesPane};

use hefest_tui_state::AppState;

/// The first binding of `command`, or `"unbound"`, for showing in hints.
pub(crate) fn binding(state: &AppState, command: &str) -> String {
    state
        .keymap
        .bindings_for(command)
        .into_iter()
        .next()
        .unwrap_or_else(|| "unbound".to_string())
}
