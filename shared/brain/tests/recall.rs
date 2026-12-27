#![allow(clippy::unwrap_used)]
//! Retrieval quality: recall@5 on a small labelled set of notes and questions.

use std::path::PathBuf;
use std::sync::Arc;

use hefest_brain::{Brain, HashEmbedder, Query};
use hefest_core::model::note::{Kind, Note, Scope};

const NOTES: &[(&str, &str, &str, &str)] = &[
    (
        "errors",
        "convention",
        "Errors in library crates use thiserror",
        "Library crates define error enums with thiserror; binaries wrap them with anyhow and add context.",
    ),
    (
        "no-unwrap",
        "convention",
        "No unwrap outside tests",
        "Production code never calls unwrap or expect; return an error or handle the None case.",
    ),
    (
        "migrations-lock",
        "gotcha",
        "Database migrations take an advisory lock",
        "Two deploys running migrations at once corrupt the schema table; the migrate command takes pg_advisory_lock first.",
    ),
    (
        "release",
        "howto",
        "How to cut a release",
        "Bump the version in Cargo.toml, update CHANGELOG.md, tag vX.Y.Z and push the tag; CI builds the installers.",
    ),
    (
        "ci-cache",
        "gotcha",
        "Clear the CI cache after a toolchain bump",
        "After changing rust-toolchain.toml, stale caches cause link errors; bump the cache key.",
    ),
    (
        "auth-tokens",
        "decision",
        "Sessions use opaque tokens, not JWTs",
        "We chose opaque session tokens stored in Redis so they can be revoked instantly; JWT revocation was too complex.",
    ),
    (
        "redis",
        "fact",
        "Redis holds sessions and rate limits",
        "The Redis cluster stores session tokens and the per-user rate limit counters; nothing else.",
    ),
    (
        "feature-flags",
        "howto",
        "Adding a feature flag",
        "Declare the flag in flags.toml, read it through Flags::enabled, and remove it within two releases.",
    ),
    (
        "logging",
        "convention",
        "Structured logging with tracing",
        "Use tracing spans and fields, never println; logs go to JSON in production.",
    ),
    (
        "timeouts",
        "gotcha",
        "HTTP client needs explicit timeouts",
        "reqwest has no default timeout; every client sets connect and request timeouts or calls hang forever.",
    ),
    (
        "ports",
        "gotcha",
        "Integration tests must use random ports",
        "Tests that bind a fixed port collide in CI; bind port 0 and read the assigned port.",
    ),
    (
        "monorepo",
        "fact",
        "Where the services live",
        "services/api is the HTTP API, services/worker runs background jobs, web/ is the React frontend.",
    ),
    (
        "queue",
        "decision",
        "Background jobs use a Postgres queue",
        "We use a Postgres table with SKIP LOCKED instead of RabbitMQ to keep one database to operate.",
    ),
    (
        "frontend-state",
        "convention",
        "Frontend state lives in React Query",
        "Server data is cached with React Query; no Redux. Local UI state stays in components.",
    ),
    (
        "i18n",
        "howto",
        "Translating UI strings",
        "Wrap strings with t(), run npm run i18n:extract, and add translations to locales/*.json.",
    ),
    (
        "dates",
        "gotcha",
        "Store timestamps in UTC",
        "Store all timestamps as UTC timestamptz; convert to the user's zone only in the UI.",
    ),
    (
        "retry",
        "convention",
        "Retry network calls with exponential backoff",
        "Outgoing calls retry three times with exponential backoff and jitter; never retry non-idempotent POSTs.",
    ),
    (
        "code-review",
        "convention",
        "Pull requests need one approval",
        "Every pull request needs one approving review and green CI before merge; no direct pushes to main.",
    ),
    (
        "perf-budget",
        "decision",
        "API latency budget",
        "p95 latency of the public API must stay under 200 ms; new endpoints get a load test.",
    ),
    (
        "secrets",
        "howto",
        "Where secrets come from",
        "Secrets are read from the vault at startup through the config crate; never commit .env files.",
    ),
];

const QUESTIONS: &[(&str, &[&str])] = &[
    ("how do I define errors in a library crate?", &["errors"]),
    ("can I use unwrap here?", &["no-unwrap"]),
    (
        "two deploys ran migrations at the same time",
        &["migrations-lock"],
    ),
    ("steps to release a new version", &["release"]),
    (
        "link errors in CI after updating the rust toolchain",
        &["ci-cache"],
    ),
    ("why don't we use JWT for sessions?", &["auth-tokens"]),
    ("what is stored in redis", &["redis", "auth-tokens"]),
    ("add a new feature flag", &["feature-flags"]),
    ("how should I log from the service", &["logging"]),
    (
        "requests hang forever when the server is down",
        &["timeouts"],
    ),
    (
        "tests fail in CI because the port is already in use",
        &["ports"],
    ),
    (
        "where is the background job worker code",
        &["monorepo", "queue"],
    ),
    ("should I add Redux for state?", &["frontend-state"]),
    ("translate a button label", &["i18n"]),
    ("timezone bug in timestamps", &["dates"]),
    ("retrying failed network calls", &["retry"]),
    ("merge my pull request without review", &["code-review"]),
    ("how fast must a new API endpoint be", &["perf-budget"]),
    ("where do I put the database password", &["secrets"]),
];

#[test]
fn recall_at_5() {
    let notes: Vec<Note> = NOTES
        .iter()
        .map(|(id, kind, title, body)| {
            let mut n = Note::new(id, Kind::parse(kind), Scope::Repo, title, body);
            n.path = PathBuf::from(format!("/brain/{id}.md"));
            n
        })
        .collect();
    let brain = Brain::build(notes, Arc::new(HashEmbedder::default())).unwrap();
    let mut found = 0;
    let mut total = 0;
    let mut misses = Vec::new();
    for (q, want) in QUESTIONS {
        let hits = brain.retrieve(&Query {
            text: (*q).into(),
            limit: 5,
            ..Query::default()
        });
        let ids: Vec<&str> = hits.iter().map(|h| brain.notes[h.ix].id.as_str()).collect();
        for w in *want {
            total += 1;
            if ids.contains(w) {
                found += 1;
            } else {
                misses.push(format!("{q} → wanted {w}, got {ids:?}"));
            }
        }
    }
    let recall = f64::from(found) / f64::from(total);
    eprintln!("recall@5 = {recall:.2} ({found}/{total})");
    assert!(
        recall >= 0.9,
        "recall@5 {recall:.2}; misses:\n{}",
        misses.join("\n")
    );
}
