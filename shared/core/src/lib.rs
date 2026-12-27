//! Hefest's core, the centre of the onion: the domain model and the configuration schema, the
//! same for the terminal version and the desktop one.
//!
//! - [`model`]: domain types (layout, keys, agents, git summaries, ...).
//! - [`config`]: settings and the declarative setup, parsed from YAML.
//! - [`plugin`]: what is known about languages and tools, parsed from YAML too.
//!
//! No UI or OS dependencies: everything here is deterministic and unit-tested.

pub mod config;
pub mod model;
pub mod plugin;

pub use config::Config;
pub use model::agent::{AgentInfo, AgentSaved, AgentStatus};
pub use model::find::{FindRequest, FindScope};
pub use model::geometry::Rect;
pub use model::git::{DiffTarget, GitSummary};
pub use model::input::{InputEvent, Mouse, MouseButton, MouseKind};
pub use model::key::{Key, KeyCode, Mods};
pub use model::layout::{Arrange, Axis, Dir, Divider, LayoutSnapshot, Node, PaneId, PaneKind};
pub use model::ticket::TicketAt;
