//! DDL of an object (CREATE TABLE, CREATE VIEW, CREATE FUNCTION…) from the catalog, to
//! view it or copy it into another database. Uses the server's `pg_get_*def` functions for
//! what it already knows how to write (constraints, indexes, views, functions, triggers).

use tokio_postgres::Client;
use tokio_postgres::types::ToSql;

use crate::catalog::ObjectKind;

/// Object whose DDL can be requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DdlRef {
    pub database: String,
    pub oid: u32,
    pub kind: ObjectKind,
}

/// Object types with DDL.
pub fn supported(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Table
            | ObjectKind::PartitionedTable
            | ObjectKind::ForeignTable
            | ObjectKind::View
            | ObjectKind::MaterializedView
            | ObjectKind::Sequence
            | ObjectKind::Function
            | ObjectKind::Procedure
    )
}

/// SQL literal in single quotes.
fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub async fn ddl(
    client: &Client,
    oid: u32,
    kind: ObjectKind,
) -> Result<String, tokio_postgres::Error> {
    let params: &[&(dyn ToSql + Sync)] = &[&oid];
    match kind {
        ObjectKind::Function | ObjectKind::Procedure => {
            let row = client
                .query_one("SELECT pg_catalog.pg_get_functiondef($1::oid)", params)
                .await?;
            let mut text: String = row.try_get(0)?;
            text = text.trim_end().to_owned();
            if !text.ends_with(';') {
                text.push(';');
            }
            text.push('\n');
            Ok(text)
        }
        _ => relation(client, oid, kind).await,
    }
}

async fn relation(
    client: &Client,
    oid: u32,
    kind: ObjectKind,
) -> Result<String, tokio_postgres::Error> {
    let params: &[&(dyn ToSql + Sync)] = &[&oid];
    let head = client
        .query_one(
            "SELECT pg_catalog.quote_ident(n.nspname) || '.' || pg_catalog.quote_ident(c.relname), \
                    pg_catalog.obj_description(c.oid, 'pg_class') \
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.oid = $1::oid",
            params,
        )
        .await?;
    let name: String = head.try_get(0)?;
    let comment: Option<String> = head.try_get(1)?;
    let mut out = String::new();
    match kind {
        ObjectKind::View | ObjectKind::MaterializedView => {
            let row = client
                .query_one("SELECT pg_catalog.pg_get_viewdef($1::oid, true)", params)
                .await?;
            let body: String = row.try_get(0)?;
            let body = body.trim_end().trim_end_matches(';');
            if kind == ObjectKind::View {
                out.push_str(&format!("CREATE OR REPLACE VIEW {name} AS\n{body};\n"));
            } else {
                out.push_str(&format!(
                    "CREATE MATERIALIZED VIEW {name} AS\n{body}\nWITH DATA;\n"
                ));
            }
        }
        ObjectKind::Sequence => {
            let row = client
                .query_one(
                    "SELECT pg_catalog.format_type(seqtypid, NULL), seqstart, seqincrement, \
                            seqmin, seqmax, seqcache, seqcycle \
                     FROM pg_catalog.pg_sequence WHERE seqrelid = $1::oid",
                    params,
                )
                .await?;
            let ty: String = row.try_get(0)?;
            let (start, step, min, max, cache): (i64, i64, i64, i64, i64) = (
                row.try_get(1)?,
                row.try_get(2)?,
                row.try_get(3)?,
                row.try_get(4)?,
                row.try_get(5)?,
            );
            let cycle: bool = row.try_get(6)?;
            out.push_str(&format!(
                "CREATE SEQUENCE {name}\n  AS {ty}\n  START WITH {start}\n  INCREMENT BY {step}\n  \
                 MINVALUE {min}\n  MAXVALUE {max}\n  CACHE {cache}{};\n",
                if cycle { "\n  CYCLE" } else { "" }
            ));
        }
        _ => table(client, oid, kind, &name, &mut out).await?,
    }
    if let Some(comment) = comment {
        let what = match kind {
            ObjectKind::View => "VIEW",
            ObjectKind::MaterializedView => "MATERIALIZED VIEW",
            ObjectKind::Sequence => "SEQUENCE",
            ObjectKind::ForeignTable => "FOREIGN TABLE",
            _ => "TABLE",
        };
        out.push_str(&format!(
            "\nCOMMENT ON {what} {name} IS {};\n",
            literal(&comment)
        ));
    }
    if matches!(kind, ObjectKind::View | ObjectKind::Sequence) {
        return Ok(out);
    }
    // Indexes that don't come from a constraint (the keys are already in the CREATE TABLE).
    let indexes = client
        .query(
            "SELECT pg_catalog.pg_get_indexdef(i.indexrelid) FROM pg_catalog.pg_index i \
             JOIN pg_catalog.pg_class c ON c.oid = i.indexrelid \
             WHERE i.indrelid = $1::oid AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k \
                                                   WHERE k.conindid = i.indexrelid AND k.conrelid = $1::oid) \
             ORDER BY c.relname",
            params,
        )
        .await?;
    if !indexes.is_empty() {
        out.push('\n');
    }
    for row in &indexes {
        let def: String = row.try_get(0)?;
        out.push_str(&def);
        out.push_str(";\n");
    }
    let triggers = client
        .query(
            "SELECT pg_catalog.pg_get_triggerdef(oid, true) FROM pg_catalog.pg_trigger \
             WHERE tgrelid = $1::oid AND NOT tgisinternal ORDER BY tgname",
            params,
        )
        .await?;
    if !triggers.is_empty() {
        out.push('\n');
    }
    for row in &triggers {
        let def: String = row.try_get(0)?;
        out.push_str(&def);
        out.push_str(";\n");
    }
    Ok(out)
}

async fn table(
    client: &Client,
    oid: u32,
    kind: ObjectKind,
    name: &str,
    out: &mut String,
) -> Result<(), tokio_postgres::Error> {
    let params: &[&(dyn ToSql + Sync)] = &[&oid];
    let columns = client
        .query(
            "SELECT pg_catalog.quote_ident(a.attname), pg_catalog.format_type(a.atttypid, a.atttypmod), \
                    a.attnotnull, pg_catalog.pg_get_expr(d.adbin, d.adrelid), a.attidentity::text, \
                    a.attgenerated::text, pg_catalog.col_description(a.attrelid, a.attnum), \
                    CASE WHEN a.attcollation <> t.typcollation \
                         THEN (SELECT pg_catalog.quote_ident(collname) FROM pg_catalog.pg_collation \
                               WHERE oid = a.attcollation) END \
             FROM pg_catalog.pg_attribute a \
             JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = $1::oid AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            params,
        )
        .await?;
    let constraints = client
        .query(
            "SELECT pg_catalog.quote_ident(conname), pg_catalog.pg_get_constraintdef(oid, true) \
             FROM pg_catalog.pg_constraint WHERE conrelid = $1::oid AND contype <> 'n' \
             ORDER BY CASE contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'f' THEN 2 ELSE 3 END, conname",
            params,
        )
        .await?;
    let partition = if kind == ObjectKind::PartitionedTable {
        let row = client
            .query_one("SELECT pg_catalog.pg_get_partkeydef($1::oid)", params)
            .await?;
        row.try_get::<_, Option<String>>(0)?
    } else {
        None
    };
    let mut lines = Vec::new();
    let mut comments = Vec::new();
    for row in &columns {
        let column: String = row.try_get(0)?;
        let ty: String = row.try_get(1)?;
        let not_null: bool = row.try_get(2)?;
        let default: Option<String> = row.try_get(3)?;
        let identity: String = row.try_get(4)?;
        let generated: String = row.try_get(5)?;
        let comment: Option<String> = row.try_get(6)?;
        let collation: Option<String> = row.try_get(7)?;
        let mut line = format!("  {column} {ty}");
        if let Some(collation) = collation {
            line.push_str(&format!(" COLLATE {collation}"));
        }
        match (identity.as_str(), generated.as_str(), &default) {
            ("a", ..) => line.push_str(" GENERATED ALWAYS AS IDENTITY"),
            ("d", ..) => line.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
            (_, "s", Some(expr)) => line.push_str(&format!(" GENERATED ALWAYS AS ({expr}) STORED")),
            (_, "v", Some(expr)) => {
                line.push_str(&format!(" GENERATED ALWAYS AS ({expr}) VIRTUAL"))
            }
            (_, _, Some(expr)) => line.push_str(&format!(" DEFAULT {expr}")),
            _ => {}
        }
        if not_null && identity.is_empty() {
            line.push_str(" NOT NULL");
        }
        lines.push(line);
        if let Some(comment) = comment {
            comments.push(format!(
                "COMMENT ON COLUMN {name}.{column} IS {};",
                literal(&comment)
            ));
        }
    }
    for row in &constraints {
        let constraint: String = row.try_get(0)?;
        let def: String = row.try_get(1)?;
        lines.push(format!("  CONSTRAINT {constraint} {def}"));
    }
    let create = if kind == ObjectKind::ForeignTable {
        "CREATE FOREIGN TABLE"
    } else {
        "CREATE TABLE"
    };
    out.push_str(&format!("{create} {name} (\n{}\n)", lines.join(",\n")));
    if let Some(key) = partition {
        out.push_str(&format!(" PARTITION BY {key}"));
    }
    out.push_str(";\n");
    if !comments.is_empty() {
        out.push('\n');
        for comment in comments {
            out.push_str(&comment);
            out.push('\n');
        }
    }
    Ok(())
}
