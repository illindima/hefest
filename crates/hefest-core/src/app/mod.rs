//! The application: the state of the whole workspace and the reducer that changes it.
//!
//! Input becomes an [`Action`](action::Action); [`update`](update::update) applies it to
//! [`AppState`](state::AppState) and returns [`Effect`](action::Effect)s for the outer
//! layers to run. Nothing here performs I/O.

pub mod action;
pub mod choose;
pub mod command;
pub mod keymap;
pub mod palette;
pub mod prompt;
pub mod state;
pub mod update;
