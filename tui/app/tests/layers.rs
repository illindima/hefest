//! The onion stays an onion: every crate may depend only on the layers inside it.
//!
//! ```text
//! shared/   what both versions are built from
//!   domain    diff ← core ← editor                              no I/O
//!   adapters  sys, fs, git, term, brain, lsp, plugins, preview,    the outside world, behind
//!             tracker, update, agents, nav                    domain types
//! tui/      the terminal version: state ← view (+ store) ← app
//! desktop/  the one with its own window: a workspace of its own
//! ```
//!
//! Nothing shared knows either version, and neither version knows the other.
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
    ("hefest-preview", &["hefest-core", "hefest-sys"]),
    ("hefest-brain", &["hefest-core", "hefest-sys"]),
    ("hefest-lsp", &["hefest-core", "hefest-diff", "hefest-sys"]),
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
    // Definitions without a language server: finds files, reads them, and parses them.
    (
        "hefest-nav",
        &["hefest-core", "hefest-editor", "hefest-sys", "hefest-fs"],
    ),
    ("hefest-tui-state", &["hefest-core"]),
    ("hefest-tui-store", &[]),
    // The terminal pane draws the emulator's grid directly: copying it into a domain type
    // every frame would cost more than the rule is worth. The same goes for the pictures and
    // the Markdown of a preview.
    (
        "hefest-tui-view",
        &[
            "hefest-core",
            "hefest-editor",
            "hefest-diff",
            "hefest-term",
            "hefest-preview",
            "hefest-tui-state",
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
            "hefest-tui-store",
            "hefest-brain",
            "hefest-lsp",
            "hefest-nav",
            "hefest-plugins",
            "hefest-update",
            "hefest-agents",
            "hefest-preview",
            "hefest-tracker",
            "hefest-tui-state",
            "hefest-tui-view",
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

/// The crates of a folder: each one's name and its manifest.
fn crates(folder: &str) -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2);
    let entries = std::fs::read_dir(root.unwrap().join(folder)).unwrap();
    let manifests = entries.filter_map(|e| {
        let manifest = std::fs::read_to_string(e.unwrap().path().join("Cargo.toml")).ok()?;
        let name = manifest.lines().find_map(|l| l.strip_prefix("name = "));
        Some((name.unwrap().trim_matches('"').to_string(), manifest))
    });
    manifests.collect()
}

#[test]
fn every_crate_depends_only_on_inner_layers() {
    let mut seen = BTreeSet::new();
    for (name, manifest) in crates("shared").into_iter().chain(crates("tui")) {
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

/// What both versions need is in `shared/`; what is there needs neither of them.
#[test]
fn the_two_versions_meet_only_in_what_is_shared() {
    let shared: BTreeSet<_> = crates("shared").into_iter().map(|(name, _)| name).collect();
    for (name, manifest) in crates("shared") {
        let outside: Vec<_> = hefest_deps(&manifest)
            .difference(&shared)
            .cloned()
            .collect();
        assert!(
            outside.is_empty(),
            "{name} is shared, and needs {outside:?}"
        );
    }
    let desktop = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop");
    for part in ["Cargo.toml", "web/Cargo.toml"] {
        let mut needs = hefest_deps(&std::fs::read_to_string(desktop.join(part)).unwrap());
        // The app's own.
        needs.remove("hefest-web");
        let outside: Vec<_> = needs.difference(&shared).collect();
        assert!(outside.is_empty(), "desktop/{part} needs {outside:?}");
    }
}
