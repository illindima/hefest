//! The terminal version of Hefest without its terminal: the state of the whole workspace, and
//! the reducer that changes it.
//!
//! Input becomes an [`Action`]; [`update`] applies it to [`AppState`] and returns [`Effect`]s
//! for the program to run. Nothing here performs I/O or draws.

pub mod action;
pub mod choose;
pub mod command;
pub mod keymap;
pub mod palette;
pub mod prompt;
pub mod state;
pub mod update;

pub use action::{
    Action, Effect, GitCommand, KeepAwake, OfferAnswer, PaneCommand, TicketCommand, TreeCommand,
};
pub use choose::{Choice, Choose};
pub use command::{COMMANDS, Command};
pub use keymap::Keymap;
pub use prompt::{Prompt, PromptKind, PromptOutcome};
pub use state::{AppState, Folder, Mode, RecentList, Status, StatusLevel, Tab};
pub use update::{KeyResult, on_key, update};
