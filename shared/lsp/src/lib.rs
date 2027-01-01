//! Hefest's language server client. It starts a server (rust-analyzer, pyright, gopls…)
//! for a workspace, keeps it in step with the open documents (full text on every change)
//! and reports the problems the server publishes.
//!
//! Problems come as the server publishes them, or are asked for when the server only
//! answers (`textDocument/diagnostic`: TypeScript 7, ruby-lsp). Besides: completion, hover,
//! formatting, going to definitions, and polite answers to the requests servers send back
//! (`workspace/configuration` and friends).

mod answers;
pub mod client;
pub mod edits;
pub mod fake;
pub mod make;
pub mod missing;
pub mod needs;
pub mod position;
pub mod servers;
mod sources;
pub mod suggest;
pub mod transport;
pub mod uri;

pub use answers::{Rewrite, places, problems, rewrite};
pub use client::{Answer, Client, Event, RawDiagnostic, RawEdit};
pub use position::{Encoding, Pos};
pub use suggest::RawSuggestion;
