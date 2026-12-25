//! The onion stays an onion: every crate may depend only on the layers inside it.
//!
//! ```text
//! domain    hefest-diff ← hefest-core ← hefest-editor          no I/O
//! adapters  hefest-sys, hefest-fs, hefest-git, hefest-term,       the outside world, behind
//!           hefest-store, hefest-brain, hefest-lsp,            domain types
//!           hefest-update, hefest-agents, hefest-preview,
//!           hefest-tracker
//! ui        hefest-ui                                        domain (+ hefest-term's live grid,
//!                                                            hefest-preview's pictures)
//! root      hefest                                           wires everything
//! ```
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::Path;

/// Each crate and the Hefest crates it may use.
const ALLOWED: &[(&str, &[&str])] = &[
    ("hefest-diff", &[]),
    ("hefest-core", &["hefest-diff"]),
    ("hefest-editor", &["hefest-core", "hefest-diff"]),
    ("hefest-sys", &["hefest-core"]),
    ("hefest-fs", &["hefest-core"]),
    ("hefest-git", &["hefest-core", "hefest-diff", "hefest-sys"]),
    ("hefest-term", &["hefest-core", "hefest-sys"]),
    ("hefest-store", &[]),
    ("hefest-preview", &["hefest-core", "hefest-sys"]),
    ("hefest-brain", &["hefest-core", "hefest-sys"]),
    ("hefest-lsp", &["hefest-core", "hefest-sys"]),
    ("hefest-tracker", &["hefest-core", "hefest-sys"]),
    ("hefest-plugins", &["hefest-core", "hefest-sys"]),
    ("hefest-update", &["hefest-sys"]),
    // Starts agents in terminals and gives them the brain's notes.
    (
        "hefest-agents",
        &[
            "hefest-core",
            "hefest-diff",
            "hefest-sys",
            "hefest-term",
            "hefest-brain",
            // What other worktrees changed, and whether an agent changed anything.
            "hefest-git",
        ],
    ),
    // The terminal pane draws the emulator's grid directly: copying it into a domain type
    // every frame would cost more than the rule is worth. The same goes for the pictures and
    // the Markdown of a preview.
    (
        "hefest-ui",
        &[
            "hefest-core",
            "hefest-editor",
            "hefest-diff",
            "hefest-term",
            "hefest-preview",
        ],
    ),
    (
        "hefest",
        &[
            "hefest-core",
            "hefest-editor",
            "hefest-diff",
            "hefest-sys",
            "hefest-fs",
            "hefest-git",
            "hefest-term",
            "hefest-store",
            "hefest-brain",
            "hefest-lsp",
            "hefest-plugins",
            "hefest-update",
            "hefest-agents",
            "hefest-preview",
            "hefest-tracker",
            "hefest-ui",
        ],
    ),
];

/// The `hefest-*` names in a manifest's `[dependencies]` table.
fn hefest_deps(manifest: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut in_deps = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if in_deps && line.starts_with("hefest") {
            let name: String = line
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            out.insert(name);
        }
    }
    out
}

#[test]
fn every_crate_depends_only_on_inner_layers() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut seen = BTreeSet::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(manifest) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let allowed = ALLOWED
            .iter()
            .find(|(c, _)| *c == name)
            .unwrap_or_else(|| panic!("{name}: a new crate needs a place in ALLOWED"))
            .1;
        for dep in hefest_deps(&manifest) {
            assert!(
                allowed.contains(&dep.as_str()),
                "{name} must not depend on {dep}: it is not an inner layer"
            );
        }
        seen.insert(name);
    }
    for (name, _) in ALLOWED {
        assert!(seen.contains(*name), "{name} is listed but missing");
    }
}
