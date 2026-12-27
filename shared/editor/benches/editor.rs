//! Editor hot paths. Run with `cargo bench -p hefest-editor`.
//!
//! - open: decode + build the rope for a ~50 MB file (the large-file budget)
//! - type: one keystroke into a 50 MB document (rope edit + undo history)
//! - reparse: incremental tree-sitter reparse of a ~10k-line Rust file after one edit
//! - highlight: highlight queries over one 60-line viewport

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use hefest_editor::syntax::{Lang, highlight, new_parser, parse, parse_now};
use hefest_editor::{ChangeSet, DocId, Document, Selection};
use ropey::Rope;

const RUST_CHUNK: &str = r#"/// Adds numbers, with some strings and comments.
pub fn add(a: i64, b: i64) -> i64 {
    let label = "sum"; // trailing comment
    let values = vec![a, b, 42, 0x2a];
    if values.iter().any(|v| *v < 0) {
        println!("{label}: negative input {}", a);
    }
    values.iter().sum()
}

"#;

fn rust_source(target_bytes: usize) -> String {
    let mut s = String::with_capacity(target_bytes + RUST_CHUNK.len());
    while s.len() < target_bytes {
        s.push_str(RUST_CHUNK);
    }
    s
}

fn bench_open(c: &mut Criterion) {
    let bytes = rust_source(50 * 1024 * 1024).into_bytes();
    let mut g = c.benchmark_group("open");
    g.sample_size(10);
    g.bench_function("decode_50mb", |b| {
        b.iter(|| {
            black_box(
                Document::from_bytes(DocId(1), Some("big.txt".into()), black_box(&bytes)).ok(),
            )
        });
    });
    g.finish();
}

fn bench_type(c: &mut Criterion) {
    let bytes = rust_source(50 * 1024 * 1024).into_bytes();
    let mut doc = Document::from_bytes(DocId(1), Some("big.txt".into()), &bytes).ok();
    let mut pos = 25 * 1024 * 1024;
    c.bench_function("type_char_in_50mb", |b| {
        b.iter(|| {
            if let Some(doc) = doc.as_mut() {
                let sel = Selection::point(pos);
                doc.apply(
                    ChangeSet::single(pos, pos, "x"),
                    sel.clone(),
                    Selection::point(pos + 1),
                    true,
                );
                pos += 1;
            }
        });
    });
}

fn bench_reparse(c: &mut Criterion) {
    let src = rust_source(400 * 1024); // ~10k lines
    let rope = Rope::from_str(&src);
    let Some((config, tree)) = parse_now(Lang::Rust, &rope) else {
        return;
    };
    let Some(mut parser) = new_parser(&config) else {
        return;
    };
    let mid = rope.len_chars() / 2;
    c.bench_function("reparse_after_edit_10k_lines", |b| {
        b.iter_batched(
            || (rope.clone(), tree.clone()),
            |(mut rope, mut tree)| {
                let (_, edits) = ChangeSet::single(mid, mid, "let y = 1;").apply(&mut rope);
                for e in &edits {
                    tree.edit(e);
                }
                black_box(parse(&mut parser, &rope, Some(&tree)))
            },
            BatchSize::SmallInput,
        );
    });
    let first = rope.len_lines() / 2;
    let range = rope.line_to_byte(first)..rope.line_to_byte(first + 60);
    c.bench_function("highlight_viewport_60_lines", |b| {
        b.iter(|| black_box(highlight(&rope, &tree, &config, range.clone())));
    });
}

criterion_group!(benches, bench_open, bench_type, bench_reparse);
criterion_main!(benches);
