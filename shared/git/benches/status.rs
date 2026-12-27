//! Status on a large work tree. Set HEFEST_BENCH_FILES to change the size (default 20k;
//! the roadmap target is 100k).
#![allow(missing_docs, clippy::unwrap_used)]

use criterion::{Criterion, criterion_group, criterion_main};
use std::process::Command;

fn bench(c: &mut Criterion) {
    let n: usize = std::env::var("HEFEST_BENCH_FILES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            ok.status.success(),
            "{}",
            String::from_utf8_lossy(&ok.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "b@e"]);
    git(&["config", "user.name", "b"]);
    for i in 0..n {
        let d = root.join(format!("d{}/e{}", i % 100, i % 7));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("f{i}.txt")), format!("file {i}\n")).unwrap();
    }
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    for i in (0..n).step_by(997) {
        let p = root.join(format!("d{}/e{}/f{i}.txt", i % 100, i % 7));
        std::fs::write(p, "changed\n").unwrap();
    }
    std::fs::write(root.join("untracked.txt"), "u").unwrap();
    let repo = hefest_git::Repo::discover(root).unwrap().unwrap();
    // Warm the index stat cache like a real session would.
    let _ = repo.status().unwrap();
    let mut g = c.benchmark_group("status");
    g.sample_size(20);
    g.bench_function(
        format!("gix status, {n} files, ~{} changed", n / 997 + 1),
        |b| b.iter(|| repo.status().unwrap()),
    );
    g.bench_function(format!("git status (CLI), {n} files"), |b| {
        b.iter(|| repo.status_cli().unwrap())
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
