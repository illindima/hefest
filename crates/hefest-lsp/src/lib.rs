//! Hefest's language server client. It starts a server (rust-analyzer, pyright, gopls…)
//! for a workspace, keeps it in step with the open documents (full text on every change)
//! and reports the problems the server publishes.
//!
//! Only diagnostics for now: `initialize`, `textDocument/didOpen|didChange|didSave|
//! didClose`, `textDocument/publishDiagnostics`, plus polite answers to the requests
//! servers send back (`workspace/configuration` and friends).

pub mod client;
pub mod fake;
pub mod position;
pub mod transport;
pub mod uri;

pub use client::{Client, Event, RawDiagnostic};
pub use position::{Encoding, Pos};
