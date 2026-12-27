//! VT throughput: how fast output is parsed into the grid (the `cat` of a big file budget).

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use hefest_term::alacritty_terminal::vte::ansi::Processor;

fn sample(bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes);
    let mut i = 0u64;
    while out.len() < bytes {
        let line = format!(
            "\x1b[3{}m{i:>8}\x1b[0m  the quick brown fox jumps over the lazy dog {}\r\n",
            i % 8,
            "·".repeat((i % 40) as usize)
        );
        out.extend_from_slice(line.as_bytes());
        i += 1;
    }
    out
}

fn vt(c: &mut Criterion) {
    let data = sample(10 * 1024 * 1024);
    let mut g = c.benchmark_group("vt");
    g.throughput(Throughput::Bytes(data.len() as u64));
    g.sample_size(10);
    g.bench_function("parse 10 MB of colored output", |b| {
        b.iter(|| {
            let (mut term, _) = hefest_term::detached(200, 50);
            let mut p: Processor = Processor::new();
            for chunk in data.chunks(64 * 1024) {
                hefest_term::feed(&mut term, &mut p, chunk);
            }
        })
    });
    g.finish();
}

criterion_group!(benches, vt);
criterion_main!(benches);
