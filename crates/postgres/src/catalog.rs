//! Queries to the server's catalog: what is inside each explorer node, and the schema
//! summary for autocomplete.
//!
//! Everything goes to `pg_catalog`, which answers the same in every version since 12 and doesn't depend on
//! the permissions on each object like `information_schema` does.

use std::sync::Arc;

use tokio::try_join;
use tokio_postgres::{Client, Row};

use crate::complete::{Catalog, RelKind, Relation};

/// A node that can be expanded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeRef {
    /// The list of databases.
    Databases,
    Database(String),
    Schema {
        database: String,
        schema: String,
    },
    Relation {
        database: String,
        oid: u32,
        kind: ObjectKind,
    },
}

impl NodeRef {
    /// Database to connect to in order to read it. `None`: any.
    pub fn database(&self) -> Option<&str> {
        match self {
            Self::Databases => None,
            Self::Database(database)
            | Self::Schema { database, .. }
            | Self::Relation { database, .. } => Some(database),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    Database,
    Schema,
    /// Groups the objects of one type inside a schema or a table.
    Group,
    Table,
    PartitionedTable,
    ForeignTable,
    View,
    MaterializedView,
    Function,
    Procedure,
    Aggregate,
    Sequence,
    Type,
    Column,
    Index,
    Key,
    Constraint,
    Trigger,
}

impl ObjectKind {
    /// It can be expanded to see what's inside.
    pub fn expands(self) -> bool {
        matches!(
            self,
            Self::Database
                | Self::Schema
                | Self::Group
                | Self::Table
                | Self::PartitionedTable
                | Self::ForeignTable
                | Self::View
                | Self::MaterializedView
        )
    }
}

/// What an `ObjectKind::Group` groups, so the interface can name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKind {
    Tables,
    Views,
    MaterializedViews,
    Functions,
    Sequences,
    Types,
    Columns,
    Indexes,
    Keys,
    Constraints,
    Triggers,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: ObjectKind,
    pub name: String,
    /// Secondary text: a column's type, an index's definition…
    pub detail: String,
    /// What is loaded when it's expanded. Groups already bring their children.
    pub node: Option<NodeRef>,
    pub group: Option<GroupKind>,
    pub children: Vec<Item>,
    /// Approximate rows (server statistics), if known.
    pub rows: Option<f64>,
    /// Total size on disk, with indexes and TOAST.
    pub bytes: Option<i64>,
    /// Schema and name, to copy it or write it in the editor.
    pub qualified: String,
    /// System schemas: drawn dimmed.
    pub system: bool,
    /// To ask for its DDL (tables, views, sequences and functions).
    pub ddl: Option<crate::ddl::DdlRef>,
}

impl Item {
    fn new(kind: ObjectKind, name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            kind,
            qualified: crate::sql::quote_ident(&name),
            name,
            detail: String::new(),
            node: None,
            group: None,
            children: Vec::new(),
            rows: None,
            bytes: None,
            system: false,
            ddl: None,
        }
    }

    fn group(group: GroupKind, children: Vec<Item>) -> Self {
        Self {
            group: Some(group),
            children,
            ..Self::new(ObjectKind::Group, "")
        }
    }
}

/// What was read when a node was expanded.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub children: Vec<Item>,
    /// New data about the node itself (a table's size).
    pub rows: Option<f64>,
    pub bytes: Option<i64>,
}

impl Loaded {
    fn children(children: Vec<Item>) -> Self {
        Self {
            children,
            rows: None,
            bytes: None,
        }
    }
}

pub async fn load(client: &Client, node: &NodeRef) -> Result<Loaded, tokio_postgres::Error> {
    match node {
        NodeRef::Databases => databases(client).await.map(Loaded::children),
        NodeRef::Database(database) => schemas(client, database).await.map(Loaded::children),
        NodeRef::Schema { database, schema } => schema_objects(client, database, schema)
            .await
            .map(Loaded::children),
        NodeRef::Relation { oid, kind, .. } => relation(client, *oid, *kind).await,
    }
}

async fn databases(client: &Client) -> Result<Vec<Item>, tokio_postgres::Error> {
    let rows = client
        .query(
            "SELECT datname::text FROM pg_catalog.pg_database \
             WHERE datallowconn AND NOT datistemplate ORDER BY datname",
            &[],
        )
        .await?;
    rows.iter()
        .map(|row| {
            let name: String = row.try_get(0)?;
            Ok(Item {
                node: Some(NodeRef::Database(name.clone())),
                ..Item::new(ObjectKind::Database, name)
            })
        })
        .collect()
}

async fn schemas(client: &Client, database: &str) -> Result<Vec<Item>, tokio_postgres::Error> {
    // System ones go last; temporary and TOAST ones are of no interest.
    let rows = client
        .query(
            "SELECT nspname::text, nspname IN ('pg_catalog', 'information_schema') AS system \
             FROM pg_catalog.pg_namespace \
             WHERE nspname !~ '^pg_(toast|temp_|toast_temp_)' \
             ORDER BY 2, 1",
            &[],
        )
        .await?;
    rows.iter()
        .map(|row| {
            let name: String = row.try_get(0)?;
            Ok(Item {
                node: Some(NodeRef::Schema {
                    database: database.to_owned(),
                    schema: name.clone(),
                }),
                system: row.try_get(1)?,
                ..Item::new(ObjectKind::Schema, name)
            })
        })
        .collect()
}

async fn schema_objects(
    client: &Client,
    database: &str,
    schema: &str,
) -> Result<Vec<Item>, tokio_postgres::Error> {
    // Three queries at once on the same connection: a single round trip.
    let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&schema];
    let relations = client.query(
        "SELECT c.oid, c.relname::text, c.relkind::text, c.reltuples::float8 \
         FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'f', 'v', 'm', 'S') \
         ORDER BY c.relname",
        params,
    );
    let functions = client.query(
        "SELECT p.proname::text, pg_catalog.pg_get_function_identity_arguments(p.oid), \
                coalesce(pg_catalog.pg_get_function_result(p.oid), ''), p.prokind::text, p.oid \
         FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = $1 ORDER BY 1, 2",
        params,
    );
    // Without the tables' row types or the array types PostgreSQL creates by itself.
    let types = client.query(
        "SELECT t.typname::text, t.typtype::text \
         FROM pg_catalog.pg_type t JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace \
         WHERE n.nspname = $1 \
           AND (t.typrelid = 0 OR (SELECT c.relkind = 'c' FROM pg_catalog.pg_class c \
                                   WHERE c.oid = t.typrelid)) \
           AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_type e \
                           WHERE e.oid = t.typelem AND e.typarray = t.oid) \
         ORDER BY 1",
        params,
    );
    let (relations, functions, types) = try_join!(relations, functions, types)?;
    let qualify = |name: &str| {
        format!(
            "{}.{}",
            crate::sql::quote_ident(schema),
            crate::sql::quote_ident(name)
        )
    };

    let mut tables = Vec::new();
    let mut views = Vec::new();
    let mut materialized = Vec::new();
    let mut sequences = Vec::new();
    for row in &relations {
        let oid: u32 = row.try_get(0)?;
        let name: String = row.try_get(1)?;
        let relkind: String = row.try_get(2)?;
        let rows: f64 = row.try_get(3)?;
        let kind = match relkind.as_str() {
            "r" => ObjectKind::Table,
            "p" => ObjectKind::PartitionedTable,
            "f" => ObjectKind::ForeignTable,
            "v" => ObjectKind::View,
            "m" => ObjectKind::MaterializedView,
            _ => ObjectKind::Sequence,
        };
        let mut item = Item {
            qualified: qualify(&name),
            // -1: never analyzed.
            rows: (rows >= 0.0 && kind != ObjectKind::View && kind != ObjectKind::Sequence)
                .then_some(rows),
            ..Item::new(kind, name)
        };
        item.ddl = Some(crate::ddl::DdlRef {
            database: database.to_owned(),
            oid,
            kind,
        });
        if kind != ObjectKind::Sequence {
            item.node = Some(NodeRef::Relation {
                database: database.to_owned(),
                oid,
                kind,
            });
        }
        match kind {
            ObjectKind::View => views.push(item),
            ObjectKind::MaterializedView => materialized.push(item),
            ObjectKind::Sequence => sequences.push(item),
            _ => tables.push(item),
        }
    }

    let mut routines = Vec::new();
    for row in &functions {
        let name: String = row.try_get(0)?;
        let arguments: String = row.try_get(1)?;
        let result: String = row.try_get(2)?;
        let kind = match row.try_get::<_, String>(3)?.as_str() {
            "p" => ObjectKind::Procedure,
            "a" => ObjectKind::Aggregate,
            _ => ObjectKind::Function,
        };
        let oid: u32 = row.try_get(4)?;
        routines.push(Item {
            qualified: qualify(&name),
            detail: result,
            ddl: crate::ddl::supported(kind).then(|| crate::ddl::DdlRef {
                database: database.to_owned(),
                oid,
                kind,
            }),
            ..Item::new(kind, format!("{name}({arguments})"))
        });
    }

    let mut user_types = Vec::new();
    for row in &types {
        let name: String = row.try_get(0)?;
        let detail = match row.try_get::<_, String>(1)?.as_str() {
            "e" => "enum",
            "c" => "composite",
            "d" => "domain",
            "r" => "range",
            "m" => "multirange",
            "p" => "pseudo",
            _ => "base",
        };
        user_types.push(Item {
            qualified: qualify(&name),
            detail: detail.to_owned(),
            ..Item::new(ObjectKind::Type, name)
        });
    }

    Ok([
        (GroupKind::Tables, tables),
        (GroupKind::Views, views),
        (GroupKind::MaterializedViews, materialized),
        (GroupKind::Functions, routines),
        (GroupKind::Sequences, sequences),
        (GroupKind::Types, user_types),
    ]
    .into_iter()
    .map(|(group, children)| Item::group(group, children))
    .collect())
}

async fn relation(
    client: &Client,
    oid: u32,
    kind: ObjectKind,
) -> Result<Loaded, tokio_postgres::Error> {
    let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&oid];
    let columns = client.query(
        "SELECT a.attname::text, pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull, \
                pg_catalog.pg_get_expr(d.adbin, d.adrelid), a.attidentity::text, \
                a.attgenerated::text \
         FROM pg_catalog.pg_attribute a \
         LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
        params,
    );
    let indexes = client.query(
        "SELECT i.relname::text, pg_catalog.pg_get_indexdef(x.indexrelid) \
         FROM pg_catalog.pg_index x JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid \
         WHERE x.indrelid = $1 ORDER BY x.indisprimary DESC, i.relname",
        params,
    );
    // The NOT NULL ones (contype 'n', since version 18) already show in the columns.
    let constraints = client.query(
        "SELECT conname::text, contype::text, pg_catalog.pg_get_constraintdef(oid) \
         FROM pg_catalog.pg_constraint WHERE conrelid = $1 AND contype <> 'n' \
         ORDER BY CASE contype WHEN 'p' THEN 0 WHEN 'u' THEN 1 WHEN 'f' THEN 2 ELSE 3 END, conname",
        params,
    );
    let triggers = client.query(
        "SELECT tgname::text, pg_catalog.pg_get_triggerdef(oid) \
         FROM pg_catalog.pg_trigger WHERE tgrelid = $1 AND NOT tgisinternal ORDER BY tgname",
        params,
    );
    let size = client.query_opt(
        "SELECT pg_catalog.pg_total_relation_size(c.oid), c.reltuples::float8 \
         FROM pg_catalog.pg_class c WHERE c.oid = $1",
        params,
    );
    let (columns, indexes, constraints, triggers, size) =
        try_join!(columns, indexes, constraints, triggers, size)?;

    let columns = columns.iter().map(column).collect::<Result<Vec<_>, _>>()?;
    let mut children = vec![Item::group(GroupKind::Columns, columns)];
    if kind == ObjectKind::View {
        return Ok(Loaded::children(children));
    }
    let named = |row: &Row, kind: ObjectKind| -> Result<Item, tokio_postgres::Error> {
        Ok(Item {
            detail: row.try_get(1)?,
            ..Item::new(kind, row.try_get::<_, String>(0)?)
        })
    };
    let indexes = indexes
        .iter()
        .map(|r| named(r, ObjectKind::Index))
        .collect::<Result<Vec<_>, _>>()?;
    let mut keys = Vec::new();
    let mut checks = Vec::new();
    for row in &constraints {
        let item = Item {
            detail: row.try_get(2)?,
            ..Item::new(ObjectKind::Key, row.try_get::<_, String>(0)?)
        };
        match row.try_get::<_, String>(1)?.as_str() {
            "p" | "u" | "f" => keys.push(item),
            _ => checks.push(Item {
                kind: ObjectKind::Constraint,
                ..item
            }),
        }
    }
    let triggers = triggers
        .iter()
        .map(|r| named(r, ObjectKind::Trigger))
        .collect::<Result<Vec<_>, _>>()?;
    children.extend([
        Item::group(GroupKind::Indexes, indexes),
        Item::group(GroupKind::Keys, keys),
        Item::group(GroupKind::Constraints, checks),
        Item::group(GroupKind::Triggers, triggers),
    ]);
    let (bytes, rows) = match &size {
        Some(row) => (
            row.try_get::<_, Option<i64>>(0)?,
            Some(row.try_get::<_, f64>(1)?).filter(|r| *r >= 0.0),
        ),
        None => (None, None),
    };
    Ok(Loaded {
        children,
        rows,
        bytes,
    })
}

fn column(row: &Row) -> Result<Item, tokio_postgres::Error> {
    let name: String = row.try_get(0)?;
    let data_type: String = row.try_get(1)?;
    let not_null: bool = row.try_get(2)?;
    let default: Option<String> = row.try_get(3)?;
    let identity: String = row.try_get(4)?;
    let generated: String = row.try_get(5)?;
    let mut detail = data_type;
    if not_null {
        detail.push_str(" not null");
    }
    match (identity.as_str(), generated.as_str(), default) {
        ("a", ..) => detail.push_str(" generated always as identity"),
        ("d", ..) => detail.push_str(" generated by default as identity"),
        (_, "s", Some(expr)) => detail.push_str(&format!(" generated always as ({expr}) stored")),
        (_, "v", Some(expr)) => detail.push_str(&format!(" generated always as ({expr}) virtual")),
        (_, _, Some(expr)) => detail.push_str(&format!(" default {expr}")),
        _ => {}
    }
    Ok(Item {
        detail,
        ..Item::new(ObjectKind::Column, name)
    })
}

/// At most this many tables in autocomplete: more can't be picked from a list.
const CATALOG_LIMIT: i64 = 20_000;

/// Tables, views and columns of a database, for autocomplete.
pub async fn catalog(client: &Client) -> Result<Arc<Catalog>, tokio_postgres::Error> {
    let relations = client.query(
        "SELECT n.nspname::text, c.relname::text, c.relkind::text, \
                coalesce(array_agg(a.attname::text ORDER BY a.attnum) \
                         FILTER (WHERE a.attnum > 0 AND NOT a.attisdropped), '{}') \
         FROM pg_catalog.pg_class c \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
         WHERE c.relkind IN ('r', 'p', 'f', 'v', 'm') \
           AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
           AND n.nspname !~ '^pg_(toast|temp_|toast_temp_)' \
         GROUP BY n.nspname, c.relname, c.relkind ORDER BY 1, 2 LIMIT $1",
        &[&CATALOG_LIMIT],
    );
    let schemas = client.query(
        "SELECT nspname::text FROM pg_catalog.pg_namespace \
         WHERE nspname !~ '^pg_(toast|temp_|toast_temp_)' ORDER BY 1",
        &[],
    );
    let path = client.query_one("SELECT pg_catalog.current_schemas(false)::text[]", &[]);
    let (relations, schemas, path) = try_join!(relations, schemas, path)?;
    let relations = relations
        .iter()
        .map(|row| {
            Ok(Relation {
                schema: row.try_get(0)?,
                name: row.try_get(1)?,
                kind: match row.try_get::<_, String>(2)?.as_str() {
                    "v" | "m" => RelKind::View,
                    _ => RelKind::Table,
                },
                columns: row.try_get(3)?,
            })
        })
        .collect::<Result<Vec<_>, tokio_postgres::Error>>()?;
    Ok(Arc::new(Catalog {
        relations,
        schemas: schemas
            .iter()
            .map(|r| r.try_get(0))
            .collect::<Result<_, _>>()?,
        search_path: path.try_get(0)?,
    }))
}
