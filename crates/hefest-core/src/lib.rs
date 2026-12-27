//! Hefest's core, the centre of the onion: the domain model, the application state and its
//! reducer, and the configuration schema.
//!
//! - [`model`]: domain types (layout, keys, agents, git summaries, ...).
//! - [`app`]: [`AppState`], [`Action`] in, [`update`], [`Effect`] out.
//! - [`config`]: settings and the declarative setup, parsed from YAML.
//! - [`plugin`]: what is known about languages and tools, parsed from YAML too.
//!
//! No terminal, UI or OS dependencies: everything here is deterministic and unit-tested.

pub mod app;
pub mod config;
pub mod model;
pub mod plugin;

pub use app::action::{
    Action, Effect, GitCommand, KeepAwake, PaneCommand, TicketAt, TicketCommand, TreeCommand,
};
pub use app::choose::{Choice, Choose};
pub use app::command::{COMMANDS, Command};
pub use app::keymap::Keymap;
pub use app::prompt::{Prompt, PromptKind, PromptOutcome};
pub use app::state::{AppState, Folder, Mode, RecentList, Status, StatusLevel, Tab};
pub use app::update::{KeyResult, on_key, update};
pub use config::Config;
pub use model::agent::{AgentInfo, AgentSaved, AgentStatus};
pub use model::find::{FindRequest, FindScope};
pub use model::geometry::Rect;
pub use model::git::{DiffTarget, GitSummary};
pub use model::input::{InputEvent, Mouse, MouseButton, MouseKind};
pub use model::key::{Key, KeyCode, Mods};
pub use model::layout::{Arrange, Axis, Dir, Divider, LayoutSnapshot, Node, PaneId, PaneKind};
