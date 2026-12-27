//! Retrieval at 10k notes (budget: < 50 ms p95) and a 1500-token context pack
//! (budget: < 150 ms).

use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use hefest_brain::{Brain, HashEmbedder, Query};
use hefest_core::model::note::{Kind, Note, Scope};

const WORDS: &[&str] = &[
    "database",
    "migration",
    "lock",
    "release",
    "cache",
    "token",
    "session",
    "redis",
    "flag",
    "logging",
    "timeout",
    "port",
    "worker",
    "queue",
    "frontend",
    "state",
    "translate",
    "utc",
    "retry",
    "review",
    "latency",
    "secret",
    "vault",
    "config",
    "parser",
    "index",
    "schema",
    "deploy",
    "rollback",
    "metrics",
    "alert",
    "error",
    "panic",
    "thread",
    "async",
    "build",
];

fn notes(n: usize) -> Vec<Note> {
    let mut seed: u64 = 42;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    (0..n)
        .map(|i| {
            let mut pick = |k: usize| -> String {
                (0..k)
                    .map(|_| WORDS[(next() % WORDS.len() as u64) as usize])
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let title = pick(5);
            let body = pick(60);
            let mut note = Note::new(&format!("n{i}"), Kind::Fact, Scope::Repo, &title, &body);
            note.path = PathBuf::from(format!("/b/n{i}.md"));
            note
        })
        .collect()
}

fn bench(c: &mut Criterion) {
    let brain = Brain::build(notes(10_000), Arc::new(HashEmbedder::default()))
        .unwrap_or_else(|e| panic!("{e}"));
    let q = Query {
        text: "database migration lock during deploy rollback".into(),
        limit: 8,
        ..Query::default()
    };
    c.bench_function("retrieve 10k notes", |b| {
        b.iter(|| black_box(brain.retrieve(&q)))
    });
    c.bench_function("pack 1500 tokens, 10k notes", |b| {
        b.iter(|| black_box(brain.pack(&q, 1500)))
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
