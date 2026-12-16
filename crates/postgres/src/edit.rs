//! A table's data: each page's query and the SQL of the pending changes.
//!
//! Each `UPDATE` and `DELETE` identifies the row by its primary key and also checks that the
//! values that were read are still the same (comparing their text, which works for any type). When
//! applying, each statement must affect exactly one row; otherwise everything is rolled back.

use tokio_postgres::Client;

use crate::analyze::quote_literal;
use crate::query::CELL_LIMIT;
use crate::sql::quote_ident;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetaColumn {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub default: Option<String>,
    /// Generated or identity `ALWAYS`: it can't be written.
    pub generated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableMeta {
    pub schema: String,
    pub name: String,
    /// In the order of `SELECT *`.
    pub columns: Vec<MetaColumn>,
    /// Positions of the primary key in `columns`. Without a key there's no editing.
    pub primary_key: Vec<usize>,
    /// A real table (not a view): it can be edited if it also has a key.
    pub editable: bool,
    /// Rows estimated by the server.
    pub estimate: i64,
}

impl TableMeta {
    pub fn qualified(&self) -> String {
        format!("{}.{}", quote_ident(&self.schema), quote_ident(&self.name))
    }

    pub fn can_edit(&self) -> bool {
        self.editable && !self.primary_key.is_empty()
    }
}

/// Reads the columns, primary key and kind of a table or view.
pub async fn meta(client: &Client, oid: u32) -> Result<TableMeta, tokio_postgres::Error> {
    let head = client
        .query_one(
            "SELECT n.nspname, c.relname, c.relkind::text, c.reltuples::int8 \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = $1",
            &[&oid],
        )
        .await?;
    let columns = client
        .query(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                    pg_get_expr(d.adbin, d.adrelid), \
                    (a.attgenerated <> '' OR a.attidentity = 'a') \
             FROM pg_attribute a \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            &[&oid],
        )
        .await?;
    let key = client
        .query(
            "SELECT a.attname FROM pg_index i \
             JOIN LATERAL unnest(i.indkey) WITH ORDINALITY k(attnum, ord) ON true \
             JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = k.attnum \
             WHERE i.indrelid = $1 AND i.indisprimary ORDER BY k.ord",
            &[&oid],
        )
        .await?;
    let columns: Vec<MetaColumn> = columns
        .iter()
        .map(|r| MetaColumn {
            name: r.get(0),
            type_name: r.get(1),
            nullable: r.get(2),
            default: r.get(3),
            generated: r.get(4),
        })
        .collect();
    let primary_key = key
        .iter()
        .filter_map(|r| {
            let name: &str = r.get(0);
            columns.iter().position(|c| c.name == name)
        })
        .collect();
    let kind: String = head.get(2);
    Ok(TableMeta {
        schema: head.get(0),
        name: head.get(1),
        columns,
        primary_key,
        editable: matches!(kind.as_str(), "r" | "p"),
        estimate: head.get(3),
    })
}

/// What is asked for when viewing a page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageQuery {
    /// Condition written by the user, without `WHERE`.
    pub filter: String,
    /// Column (position) and whether it's descending.
    pub order: Option<(usize, bool)>,
    pub page: usize,
    pub page_size: usize,
}

/// `SELECT` of a page. Without a chosen order it's sorted by the key, so pages don't
/// change between one query and the next. One extra row is asked for to know whether there's a next page.
pub fn page_sql(meta: &TableMeta, query: &PageQuery) -> String {
    let mut sql = format!("SELECT * FROM {}", meta.qualified());
    let filter = query.filter.trim();
    if !filter.is_empty() {
        sql.push_str(&format!(" WHERE {filter}"));
    }
    let order: Vec<String> = match query.order {
        Some((column, descending)) if column < meta.columns.len() => {
            let mut order = vec![format!(
                "{}{}",
                quote_ident(&meta.columns[column].name),
                if descending { " DESC" } else { "" }
            )];
            order.extend(
                meta.primary_key
                    .iter()
                    .filter(|k| **k != column)
                    .map(|k| quote_ident(&meta.columns[*k].name)),
            );
            order
        }
        _ => meta
            .primary_key
            .iter()
            .map(|k| quote_ident(&meta.columns[*k].name))
            .collect(),
    };
    if !order.is_empty() {
        sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
    }
    sql.push_str(&format!(
        " LIMIT {} OFFSET {}",
        query.page_size + 1,
        query.page * query.page_size
    ));
    sql
}

/// `SELECT count(*)` with the same filter.
pub fn count_sql(meta: &TableMeta, filter: &str) -> String {
    let filter = filter.trim();
    if filter.is_empty() {
        format!("SELECT count(*) FROM {}", meta.qualified())
    } else {
        format!("SELECT count(*) FROM {} WHERE {filter}", meta.qualified())
    }
}

/// Value of a cell in a new row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewValue {
    /// Left to the column's default value.
    Default,
    Null,
    Text(String),
}

/// A row that was read and the changes made to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowEdit {
    /// Values as they were read, in the order of `meta.columns`.
    pub original: Vec<Option<String>>,
    /// Column and new value.
    pub changes: Vec<(usize, Option<String>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub updates: Vec<RowEdit>,
    /// Rows being deleted, with the values that were read.
    pub deletes: Vec<Vec<Option<String>>>,
    pub inserts: Vec<Vec<NewValue>>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deletes.is_empty() && self.inserts.is_empty()
    }
}

/// A value cut when it was read can't be compared: its full value isn't known.
pub fn is_cut(value: &str) -> bool {
    value.len() > CELL_LIMIT && value.ends_with('…')
}

fn literal(value: Option<&str>) -> String {
    value.map_or_else(|| "NULL".to_owned(), quote_literal)
}

/// Condition that identifies the row: the key, and the read values from `check`.
fn condition(meta: &TableMeta, original: &[Option<String>], check: &[usize]) -> String {
    let mut parts: Vec<String> = meta
        .primary_key
        .iter()
        .map(|k| {
            format!(
                "{} = {}",
                quote_ident(&meta.columns[*k].name),
                literal(original.get(*k).and_then(|v| v.as_deref()))
            )
        })
        .collect();
    for column in check {
        if meta.primary_key.contains(column) {
            continue;
        }
        let name = quote_ident(&meta.columns[*column].name);
        match original.get(*column).and_then(|v| v.as_deref()) {
            None => parts.push(format!("{name} IS NULL")),
            Some(value) if is_cut(value) => {}
            // As text: that way it also works for types without equality (json, point…).
            Some(value) => parts.push(format!("{name}::text = {}", quote_literal(value))),
        }
    }
    parts.join(" AND ")
}

/// SQL of the changes, in the order they're applied: deletes, changes and inserts.
pub fn statements(meta: &TableMeta, changes: &Changes) -> Vec<String> {
    let table = meta.qualified();
    let mut out = Vec::new();
    for original in &changes.deletes {
        let all: Vec<usize> = (0..meta.columns.len()).collect();
        out.push(format!(
            "DELETE FROM {table} WHERE {}",
            condition(meta, original, &all)
        ));
    }
    for edit in &changes.updates {
        if edit.changes.is_empty() {
            continue;
        }
        let set: Vec<String> = edit
            .changes
            .iter()
            .map(|(column, value)| {
                format!(
                    "{} = {}",
                    quote_ident(&meta.columns[*column].name),
                    literal(value.as_deref())
                )
            })
            .collect();
        let check: Vec<usize> = edit.changes.iter().map(|(c, _)| *c).collect();
        out.push(format!(
            "UPDATE {table} SET {} WHERE {}",
            set.join(", "),
            condition(meta, &edit.original, &check)
        ));
    }
    for row in &changes.inserts {
        let given: Vec<(usize, String)> = row
            .iter()
            .enumerate()
            .filter_map(|(column, value)| match value {
                NewValue::Default => None,
                NewValue::Null => Some((column, "NULL".to_owned())),
                NewValue::Text(text) => Some((column, quote_literal(text))),
            })
            .collect();
        if given.is_empty() {
            out.push(format!("INSERT INTO {table} DEFAULT VALUES"));
        } else {
            let names: Vec<String> = given
                .iter()
                .map(|(c, _)| quote_ident(&meta.columns[*c].name))
                .collect();
            let values: Vec<&str> = given.iter().map(|(_, v)| v.as_str()).collect();
            out.push(format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                names.join(", "),
                values.join(", ")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> TableMeta {
        let column = |name: &str| MetaColumn {
            name: name.into(),
            type_name: "text".into(),
            nullable: true,
            ..MetaColumn::default()
        };
        TableMeta {
            schema: "public".into(),
            name: "Clientes".into(),
            columns: vec![column("id"), column("nombre"), column("datos")],
            primary_key: vec![0],
            editable: true,
            estimate: 10,
        }
    }

    #[test]
    fn pages() {
        let m = meta();
        let q = PageQuery {
            filter: " nombre like 'a%' ".into(),
            order: Some((1, true)),
            page: 2,
            page_size: 100,
        };
        assert_eq!(
            page_sql(&m, &q),
            "SELECT * FROM public.\"Clientes\" WHERE nombre like 'a%' ORDER BY nombre DESC, id LIMIT 101 OFFSET 200"
        );
        let q = PageQuery {
            page_size: 50,
            ..PageQuery::default()
        };
        assert_eq!(
            page_sql(&m, &q),
            "SELECT * FROM public.\"Clientes\" ORDER BY id LIMIT 51 OFFSET 0"
        );
        assert_eq!(
            count_sql(&m, "id > 3"),
            "SELECT count(*) FROM public.\"Clientes\" WHERE id > 3"
        );
    }

    #[test]
    fn change_statements() {
        let m = meta();
        let original = vec![Some("1".into()), Some("O'Neil".into()), None];
        let changes = Changes {
            updates: vec![RowEdit {
                original: original.clone(),
                changes: vec![(1, Some("Ana".into())), (2, None)],
            }],
            deletes: vec![original],
            inserts: vec![
                vec![
                    NewValue::Default,
                    NewValue::Text("Luis".into()),
                    NewValue::Null,
                ],
                vec![NewValue::Default, NewValue::Default, NewValue::Default],
            ],
        };
        assert_eq!(
            statements(&m, &changes),
            vec![
                "DELETE FROM public.\"Clientes\" WHERE id = '1' AND nombre::text = 'O''Neil' AND datos IS NULL",
                "UPDATE public.\"Clientes\" SET nombre = 'Ana', datos = NULL WHERE id = '1' AND nombre::text = 'O''Neil' AND datos IS NULL",
                "INSERT INTO public.\"Clientes\" (nombre, datos) VALUES ('Luis', NULL)",
                "INSERT INTO public.\"Clientes\" DEFAULT VALUES",
            ]
        );
        assert!(!changes.is_empty());
        assert!(Changes::default().is_empty());
    }

    #[test]
    fn cut_values_are_not_compared() {
        let m = meta();
        let long = format!("{}…", "x".repeat(CELL_LIMIT + 1));
        let original = vec![Some("1".into()), Some(long), None];
        let sql = statements(
            &m,
            &Changes {
                deletes: vec![original],
                ..Changes::default()
            },
        );
        assert_eq!(
            sql,
            vec!["DELETE FROM public.\"Clientes\" WHERE id = '1' AND datos IS NULL"]
        );
    }
}
