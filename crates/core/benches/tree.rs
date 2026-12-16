//! Cost of expanding and collapsing huge branches (must fit easily in a 16 ms frame).

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use thunderdb_core::tree::FlatTree;

fn big_tree() -> (FlatTree<u32>, thunderdb_core::tree::NodeId) {
    let mut tree = FlatTree::default();
    let roots = tree.extend(None, 0..1000);
    tree.extend(Some(roots[500]), 0..1_000_000);
    (tree, roots[500])
}

fn bench(c: &mut Criterion) {
    let (mut tree, branch) = big_tree();
    c.bench_function("expand and collapse 1M children", |b| {
        b.iter(|| {
            tree.set_expanded(branch, true);
            tree.set_expanded(branch, false);
        });
    });
    tree.set_expanded(branch, true);
    c.bench_function("append a batch of 1000 to an open branch of 1M", |b| {
        b.iter_batched(
            || (),
            |()| tree.extend(Some(branch), 0..1000),
            BatchSize::PerIteration,
        );
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
