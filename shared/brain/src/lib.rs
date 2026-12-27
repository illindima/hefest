//! Hefest's second brain: what a project's people and agents learned, kept as Markdown
//! notes and given back to agents when it is relevant.
//!
//! - [`note`]: the note format (Markdown with YAML front-matter) and dates.
//! - [`store`]: where notes live (the project's `.hefest/brain/`, the global folder),
//!   saving and capturing.
//! - [`secrets`]: credentials are redacted before anything is captured.
//! - [`embed`]: text to vectors (hashing by default, a local model with `fastembed`).
//! - [`brain`]: the index of one project; hybrid retrieval, context packs, duplicates,
//!   staleness.
//! - [`mcp`]: the brain as an MCP server (`hefest mcp`), for any agent that speaks MCP.

pub mod brain;
pub mod clock;
pub mod embed;
pub mod mcp;
pub mod secrets;
pub mod store;

pub use brain::{Brain, Hit, Pack, Query, tokens};
pub use embed::{Embedder, HashEmbedder};
use hefest_core::model::note;
pub use store::{Captured, Dirs, Draft};

use std::sync::Arc;

/// `text`'s first non-empty line, cut to `max` characters (`…` when anything was cut).
pub fn one_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let more = text.trim().lines().count() > 1;
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max || more {
        out.push('…');
    }
    out
}

/// The embedder to use: the local model with the `fastembed` feature (when it loads),
/// else hashing.
pub fn default_embedder(_data_dir: &std::path::Path) -> Arc<dyn Embedder> {
    #[cfg(feature = "fastembed")]
    match embed::FastEmbedder::new(&_data_dir.join("models")) {
        Ok(e) => return Arc::new(e),
        Err(e) => tracing::warn!("brain: the embedding model did not load ({e}); using hashing"),
    }
    Arc::new(HashEmbedder::default())
}

/// Loads and indexes every note of a project.
pub fn load(dirs: &Dirs, embedder: Arc<dyn Embedder>) -> Result<Brain, String> {
    Brain::build(store::load_all(dirs), embedder)
}
