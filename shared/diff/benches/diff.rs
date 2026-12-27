//! Diff throughput: a 10k-line source file with scattered edits, and gutter marks.
#![allow(missing_docs)]

use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn source(lines: usize) -> String {
    (0..lines)
        .map(|i| format!("    let value_{i} = compute({i}, \"item {i}\") + offset;\n"))
        .collect()
}

fn edited(old: &str) -> String {
    old.lines()
        .enumerate()
        .filter(|(i, _)| i % 997 != 0)
        .map(|(i, l)| {
            if i % 101 == 0 {
                format!("{l} // changed\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect()
}

fn bench(c: &mut Criterion) {
    let old = source(10_000);
    let new = edited(&old);
    let mb = old.len() as f64 / 1e6;
    eprintln!("input: {mb:.2} MB, 10k lines, ~110 edits");
    c.bench_function("diff 10k lines, 110 hunks, context 3", |b| {
        b.iter(|| hefest_diff::diff(black_box(&old), black_box(&new), 3))
    });
    c.bench_function("gutter marks 10k lines", |b| {
        b.iter(|| hefest_diff::line_marks(black_box(&old), black_box(&new)))
    });
    let d = hefest_diff::diff(&old, &new, 3);
    c.bench_function("apply every other hunk, 10k lines", |b| {
        b.iter(|| hefest_diff::apply_selected(black_box(&old), &d, |h, _| h % 2 == 0))
    });
    c.bench_function("word diff of one 60-char line", |b| {
        b.iter(|| {
            hefest_diff::word_diff(
                black_box("    let value_1 = compute(1, \"item 1\") + offset;"),
                black_box("    let value_1 = compute(1, \"item one\") + offset * 2;"),
            )
        })
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
