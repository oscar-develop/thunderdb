//! Cost of converting and exporting rows, and of splitting a big script. It all happens off the
//! interface, but it shows how many rows per second can be received.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use thunderdb_postgres::export::{ColumnInfo, Exporter, Format, ValueKind};
use thunderdb_postgres::query::cells;
use thunderdb_postgres::sql;

const ROWS: usize = 10_000;

/// Rows of 12 columns as the server gives them: text, with the odd NULL.
fn rows() -> Vec<Vec<Option<String>>> {
    (0..ROWS)
        .map(|r| {
            (0..12)
                .map(|c| match c {
                    3 if r % 7 == 0 => None,
                    0 => Some(r.to_string()),
                    5 => Some(format!("{}.{:02}", r * 13, r % 100)),
                    7 => Some(if r % 2 == 0 { "t" } else { "f" }.to_owned()),
                    9 => Some(format!(
                        r#"{{"id": {r}, "nombre": "cliente {r}", "tags": ["a", "b"]}}"#
                    )),
                    _ => Some(format!("value of row {r} in column {c}, with \"quotes\"")),
                })
                .collect()
        })
        .collect()
}

fn columns() -> Vec<ColumnInfo> {
    (0..12)
        .map(|c| ColumnInfo {
            name: format!("columna_{c}"),
            type_name: "text".into(),
            kind: match c {
                0 | 5 => ValueKind::Number,
                7 => ValueKind::Bool,
                9 => ValueKind::Json,
                _ => ValueKind::Text,
            },
        })
        .collect()
}

fn convert(c: &mut Criterion) {
    let rows = rows();
    let mut group = c.benchmark_group("rows");
    group.throughput(Throughput::Elements(ROWS as u64));
    group.bench_function("convertir 10.000 × 12", |b| {
        b.iter(|| {
            let mut big = Vec::new();
            let out: Vec<_> = rows
                .iter()
                .enumerate()
                .map(|(i, row)| cells(row.iter().map(|v| v.as_deref()), i, &mut big))
                .collect();
            black_box(out)
        });
    });
    for format in [Format::Csv, Format::Json] {
        let name = format!("exportar 10.000 × 12 a {}", format.extension());
        group.bench_function(name, |b| {
            b.iter(|| {
                let mut out = Vec::with_capacity(4 << 20);
                let mut exporter = Exporter::new(format, &mut out, columns()).unwrap_or_else(|e| {
                    unreachable!("{e}");
                });
                for row in &rows {
                    let values: Vec<Option<&str>> = row.iter().map(|v| v.as_deref()).collect();
                    let _ = exporter.row(&values);
                }
                let _ = exporter.finish();
                black_box(out.len())
            });
        });
    }
    group.finish();
}

fn split(c: &mut Criterion) {
    let line =
        "select columna_1, 'texto; con punto y coma' from tabla_7 t where t.columna_3 = $$x;y$$;\n";
    let script = line.repeat(150_000 / line.len());
    let mut group = c.benchmark_group("sql");
    group.throughput(Throughput::Bytes(script.len() as u64));
    group.bench_function("split a 150 KB script", |b| {
        b.iter(|| black_box(sql::split(&script).len()));
    });
    group.bench_function("colour a 150 KB script", |b| {
        b.iter(|| black_box(sql::highlight(&script).len()));
    });
    group.finish();
}

criterion_group!(benches, convert, split);
criterion_main!(benches);
