//! Cost of the views with a million keys. All of this happens off the interface.

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use thunderdb_redis::keys::{Block, Index, ViewMode, Viewpoint};

const TOTAL: u64 = 1_000_000;

/// Keys in a scattered order, the way SCAN returns them.
fn keys(flat: bool) -> Vec<Block> {
    let mut blocks = Vec::new();
    for start in (0..TOTAL).step_by(1000) {
        let mut block = Block::default();
        for n in start..start + 1000 {
            let n = n * 700_001 % TOTAL;
            let key = if flat {
                format!("key-{n:07}")
            } else {
                format!("app{}:usuario:{}:campo:{n}", n % 10, n % 1000)
            };
            block.push(key.as_bytes());
        }
        blocks.push(block);
    }
    blocks
}

fn load(blocks: &[Block]) -> Index {
    let mut index = Index::new(":");
    for block in blocks {
        index.add(block);
    }
    index
}

fn bench(c: &mut Criterion) {
    let view = Viewpoint::default();
    let blocks = keys(false);
    let mut group = c.benchmark_group("1M keys");
    group.sample_size(10);
    group.bench_function("sort everything at once", |b| {
        b.iter_batched(
            || load(&blocks),
            |mut index| index.build(&view),
            BatchSize::PerIteration,
        );
    });
    let mut index = load(&blocks[1..]);
    index.build(&view);
    index.add(&blocks[0]);
    group.bench_function("expand and collapse a branch", |b| {
        index.toggle(b"app5:");
        index.toggle(b"app5:usuario:");
        b.iter(|| {
            index.toggle(b"app5:usuario:");
            index.build(&view)
        });
    });
    group.bench_function("filtrar", |b| {
        let mut n = 0;
        b.iter(|| {
            n += 1;
            index.set_filter(format!("usuario:{}", n % 1000));
            index.build(&view)
        });
    });
    group.bench_function("filter, as a list", |b| {
        index.set_mode(ViewMode::List);
        let mut n = 0;
        b.iter(|| {
            n += 1;
            index.set_filter(format!("campo {}", n % 1000));
            index.build(&view)
        });
    });
    let flat = keys(true);
    let mut index = load(&flat);
    index.build(&view);
    group.bench_function("tree without any branch", |b| b.iter(|| index.build(&view)));
    group.finish();

    let mut group = c.benchmark_group("escaneo");
    group.sample_size(10);
    group.bench_function("1000 more keys over 999,000", |b| {
        b.iter_batched(
            || {
                let mut index = load(&blocks[1..]);
                index.build(&view);
                index.add(&blocks[0]);
                index
            },
            |mut index| index.build(&view),
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
