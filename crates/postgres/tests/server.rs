//! Tests against the PostgreSQL in `dev/compose.yaml`:
//! `docker compose -f dev/compose.yaml up -d` and `cargo test -- --ignored`.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code outside a `test` module"
)]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value as Json;
use thunderdb_core::link::UiLink;
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, UiError};
use thunderdb_postgres::PostgresModule;
use thunderdb_postgres::catalog::{GroupKind, Item, Loaded, NodeRef, ObjectKind};
use thunderdb_postgres::conn::{ServerInfo, Target};
use thunderdb_postgres::edit::{self, Changes, NewValue, RowEdit};
use thunderdb_postgres::export::{Format, ValueKind};
use thunderdb_postgres::query::{self, Cells, Statement, TabEvent, TxState};
use thunderdb_postgres::session::{self, Inspect, PgCmd, PgEvt};
use tokio::runtime::Handle;
use tokio::sync::Notify;

const PORT: u16 = 5440;
const PASSWORD: &str = "clave-postgres";

fn target(config: &[(&str, Json)]) -> Target {
    target_with(PASSWORD, config)
}

fn target_with(password: &str, config: &[(&str, Json)]) -> Target {
    let mut profile = Profile::new(&PostgresModule);
    profile.config.insert("port".into(), PORT.into());
    for (key, value) in config {
        profile.config.insert((*key).into(), value.clone());
    }
    let secrets = HashMap::from([("password".to_owned(), Secret::new(password))]);
    Target::new(&profile, &secrets).unwrap()
}

/// Runs setup SQL over a separate connection.
async fn setup(sql: &str) {
    let client = target(&[]).connect("postgres").await.unwrap();
    client.batch_execute(sql).await.unwrap();
}

/// The session's notice wakes the wait up: with `sleep` Windows rounds to 15 ms and skews
/// the measurements.
struct Session(UiLink<PgCmd, PgEvt>, Arc<Notify>);

impl Session {
    async fn open(target: Target) -> (Self, ServerInfo) {
        let notify = Arc::new(Notify::new());
        let waker = Arc::clone(&notify);
        let link = session::start(
            &Handle::current(),
            target,
            Arc::new(move || waker.notify_one()),
        );
        let mut session = Self(link, notify);
        match session.event().await {
            PgEvt::Connected(info) => (session, info),
            other => panic!("{other:?}"),
        }
    }

    async fn event(&mut self) -> PgEvt {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            let mut got = None;
            self.0.poll(Duration::ZERO, |e| got = Some(e.body));
            if let Some(event) = got {
                return event;
            }
            let left = limit.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no answer");
            let _ = tokio::time::timeout(left, self.1.notified()).await;
        }
    }

    async fn load(&mut self, node: NodeRef) -> Result<Loaded, UiError> {
        self.0.send(PgCmd::Load { ticket: 7, node });
        loop {
            if let PgEvt::Loaded { ticket: 7, result } = self.event().await {
                return result;
            }
        }
    }

    async fn tab_event(&mut self) -> TabEvent {
        loop {
            if let PgEvt::Tab { event, .. } = self.event().await {
                return event;
            }
        }
    }

    async fn open_tab(&mut self, database: &str) {
        self.0.send(PgCmd::OpenTab {
            tab: 1,
            database: database.into(),
        });
        assert!(matches!(self.tab_event().await, TabEvent::Connecting(_)));
        match self.tab_event().await {
            TabEvent::Connected(db) => assert_eq!(db, database),
            other => panic!("{other:?}"),
        }
    }

    fn run(&self, run: u64, sql: &str) {
        self.run_with(run, sql, false);
    }

    fn run_with(&self, run: u64, sql: &str, manual: bool) {
        let statements = thunderdb_postgres::sql::split(sql)
            .into_iter()
            .map(|s| Statement::new(&sql[s.range.clone()], s.range.start))
            .collect();
        self.0.send(PgCmd::Run {
            tab: 1,
            run,
            statements,
            manual,
        });
    }

    /// Events of a run until it finishes.
    async fn outcome(&mut self, run: u64) -> Outcome {
        let mut out = Outcome::default();
        loop {
            match self.tab_event().await {
                TabEvent::Columns {
                    run: r, columns, ..
                } if r == run => {
                    out.columns = columns.iter().map(|c| c.name.clone()).collect();
                    out.types = columns.into_iter().map(|c| (c.type_name, c.kind)).collect();
                }
                TabEvent::Rows {
                    run: r, rows, big, ..
                } if r == run => {
                    out.rows.extend(rows);
                    out.big.extend(big.into_iter().map(|b| b.path));
                }
                TabEvent::Done {
                    run: r,
                    count,
                    kept,
                    more,
                    ..
                } if r == run => out.done.push((count, kept, more)),
                TabEvent::Error { run: r, error, .. } if r == run => out.error = Some(error),
                TabEvent::Tx(state) => out.tx = Some(state),
                TabEvent::Plan { run: r, plan, .. } if r == run => out.plan = Some(plan),
                TabEvent::Exported { run: r, result, .. } if r == run => {
                    out.exported = Some(result);
                }
                TabEvent::Applied { run: r, result } if r == run => out.applied = Some(result),
                TabEvent::Finished { run: r, elapsed } if r == run => {
                    out.elapsed = elapsed;
                    return out;
                }
                _ => {}
            }
        }
    }
}

#[derive(Default)]
struct Outcome {
    columns: Vec<String>,
    types: Vec<(String, ValueKind)>,
    rows: Vec<Cells>,
    big: Vec<std::path::PathBuf>,
    /// Rows returned, stored and whether there are more.
    done: Vec<(Option<u64>, usize, bool)>,
    error: Option<UiError>,
    tx: Option<TxState>,
    plan: Option<Arc<thunderdb_postgres::explain::Plan>>,
    exported: Option<Result<u64, UiError>>,
    applied: Option<Result<u64, UiError>>,
    elapsed: Duration,
}

fn cell(rows: &[Cells], row: usize, column: usize) -> Option<&str> {
    rows[row][column].as_deref()
}

fn child<'a>(items: &'a [Item], name: &str) -> &'a Item {
    items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("{name} missing"))
}

fn group(items: &[Item], kind: GroupKind) -> &Item {
    items
        .iter()
        .find(|i| i.group == Some(kind))
        .unwrap_or_else(|| panic!("group {kind:?} missing"))
}

#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn every_ssl_mode_and_login_error() {
    for ssl in ["disable", "prefer", "require"] {
        let info = target(&[("ssl_mode", ssl.into())]).probe().await;
        let info = info.unwrap_or_else(|e| panic!("{ssl}: {e:?}"));
        assert!(info.version.starts_with("17"), "{info:?}");
        assert_eq!(info.user, "postgres");
    }
    // Without trusting the test authority, verify-full has to fail.
    if std::env::var_os("SSL_CERT_FILE").is_none() {
        let e = target(&[("ssl_mode", "verify-full".into())])
            .probe()
            .await
            .unwrap_err();
        assert!(e.title.es.contains("certificado"), "{e:?}");
    }

    let e = target_with("mala", &[]).probe().await.unwrap_err();
    assert!(e.title.en.contains("password"), "{e:?}");
    let e = target(&[("database", "no_existe".into())])
        .probe()
        .await
        .unwrap_err();
    assert!(e.title.es.contains("no existe"), "{e:?}");
    let e = target(&[("port", 1.into()), ("connect_timeout", 2.into())])
        .probe()
        .await
        .unwrap_err();
    assert!(!e.detail.is_empty(), "{e:?}");
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml and SSL_CERT_FILE"]
async fn verify_full_with_the_test_authority() {
    assert!(std::env::var_os("SSL_CERT_FILE").is_some());
    for ssl in ["verify-full", "verify-ca"] {
        let info = target(&[("ssl_mode", ssl.into())]).probe().await;
        assert!(info.is_ok(), "{ssl}: {info:?}");
    }
    // The certificate is for `localhost`: with the IP the name doesn't match, except in verify-ca.
    let by_ip = |ssl: &str| target(&[("ssl_mode", ssl.into()), ("host", "127.0.0.1".into())]);
    assert!(by_ip("verify-full").probe().await.is_err());
    assert!(by_ip("verify-ca").probe().await.is_ok());
}

#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn explorer_reads_every_kind_of_object() {
    setup(
        "DROP SCHEMA IF EXISTS prueba_arbol CASCADE;
         CREATE SCHEMA prueba_arbol;
         SET search_path = prueba_arbol;
         CREATE TYPE estado AS ENUM ('nuevo', 'hecho');
         CREATE TABLE clientes (id int PRIMARY KEY, nombre text NOT NULL DEFAULT 'x');
         CREATE TABLE \"Pedidos\" (
             id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
             cliente int REFERENCES clientes(id),
             total numeric(10, 2) CHECK (total >= 0),
             estado estado,
             doble numeric GENERATED ALWAYS AS (total * 2) STORED);
         CREATE INDEX pedidos_cliente ON \"Pedidos\" (cliente);
         CREATE VIEW grandes AS SELECT * FROM \"Pedidos\" WHERE total > 100;
         CREATE MATERIALIZED VIEW resumen AS SELECT cliente, sum(total) FROM \"Pedidos\" GROUP BY 1;
         CREATE SEQUENCE contador;
         CREATE FUNCTION doble(a int) RETURNS int LANGUAGE sql RETURN a * 2;
         CREATE PROCEDURE nada() LANGUAGE sql BEGIN ATOMIC SELECT 1; END;
         CREATE FUNCTION avisar() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
         CREATE TRIGGER aviso BEFORE INSERT ON clientes FOR EACH ROW EXECUTE FUNCTION avisar();
         INSERT INTO clientes SELECT g, 'c' || g FROM generate_series(1, 1000) g;
         ANALYZE clientes;",
    )
    .await;
    let (mut s, _) = Session::open(target(&[])).await;

    let databases = s.load(NodeRef::Databases).await.unwrap().children;
    assert!(databases.iter().any(|d| d.name == "postgres"));
    assert!(!databases.iter().any(|d| d.name.starts_with("template")));

    let schemas = s
        .load(NodeRef::Database("postgres".into()))
        .await
        .unwrap()
        .children;
    let schema = child(&schemas, "prueba_arbol");
    assert!(!schema.system && child(&schemas, "pg_catalog").system);
    // System ones, last.
    assert_eq!(schemas.last().map(|s| s.system), Some(true));

    let groups = s.load(schema.node.clone().unwrap()).await.unwrap().children;
    let tables = &group(&groups, GroupKind::Tables).children;
    let clientes = child(tables, "clientes");
    assert_eq!(clientes.qualified, "prueba_arbol.clientes");
    assert_eq!(clientes.rows, Some(1000.0));
    assert_eq!(
        child(tables, "Pedidos").qualified,
        "prueba_arbol.\"Pedidos\""
    );
    assert_eq!(group(&groups, GroupKind::Views).children[0].name, "grandes");
    assert_eq!(
        group(&groups, GroupKind::MaterializedViews).children[0].name,
        "resumen"
    );
    // The identity column's one too.
    let sequences = &group(&groups, GroupKind::Sequences).children;
    assert_eq!(sequences.len(), 2);
    child(sequences, "contador");
    let functions = &group(&groups, GroupKind::Functions).children;
    assert_eq!(child(functions, "doble(a integer)").detail, "integer");
    assert_eq!(child(functions, "nada()").kind, ObjectKind::Procedure);
    let types = &group(&groups, GroupKind::Types).children;
    assert_eq!(types.len(), 1, "{types:?}");
    assert_eq!(
        (types[0].name.as_str(), types[0].detail.as_str()),
        ("estado", "enum")
    );

    let pedidos = s
        .load(child(tables, "Pedidos").node.clone().unwrap())
        .await
        .unwrap();
    assert!(pedidos.bytes.is_some_and(|b| b > 0));
    let columns = &group(&pedidos.children, GroupKind::Columns).children;
    let detail = |name: &str| child(columns, name).detail.clone();
    assert_eq!(detail("id"), "bigint not null generated always as identity");
    assert_eq!(detail("total"), "numeric(10,2)");
    assert_eq!(detail("estado"), "prueba_arbol.estado");
    assert!(detail("doble").contains("generated always as ((total * (2)::numeric)) stored"));
    let indexes = &group(&pedidos.children, GroupKind::Indexes).children;
    assert_eq!(indexes.len(), 2);
    assert!(
        indexes[0].name.ends_with("_pkey"),
        "the primary key comes first"
    );
    let keys = &group(&pedidos.children, GroupKind::Keys).children;
    assert!(keys[0].detail.starts_with("PRIMARY KEY"));
    assert!(
        keys[1]
            .detail
            .starts_with("FOREIGN KEY (cliente) REFERENCES")
    );
    let checks = &group(&pedidos.children, GroupKind::Constraints).children;
    assert!(checks[0].detail.starts_with("CHECK"));

    let clientes = s.load(clientes.node.clone().unwrap()).await.unwrap();
    let columns = &group(&clientes.children, GroupKind::Columns).children;
    assert_eq!(
        child(columns, "nombre").detail,
        "text not null default 'x'::text"
    );
    let triggers = &group(&clientes.children, GroupKind::Triggers).children;
    assert_eq!(triggers[0].name, "aviso");

    // A view only has columns.
    let view = &group(&groups, GroupKind::Views).children[0];
    let view = s.load(view.node.clone().unwrap()).await.unwrap();
    assert_eq!(view.children.len(), 1);

    // Summary for autocomplete.
    s.0.send(PgCmd::Catalog("postgres".into()));
    let catalog = loop {
        if let PgEvt::Catalog { result, .. } = s.event().await {
            break result.unwrap();
        }
    };
    let pedidos = catalog
        .relations
        .iter()
        .find(|r| r.schema == "prueba_arbol" && r.name == "Pedidos")
        .unwrap();
    assert_eq!(
        pedidos.columns,
        ["id", "cliente", "total", "estado", "doble"]
    );
    assert!(catalog.search_path.contains(&"public".to_owned()));
}

#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn tab_runs_statements_and_reports_errors() {
    let (mut s, _) = Session::open(target(&[("row_limit", 1000.into())])).await;
    s.open_tab("postgres").await;

    s.run(
        1,
        "SELECT 1 AS uno, NULL AS nada, '' AS vacio, 'ñ'::text AS texto",
    );
    let out = s.outcome(1).await;
    assert_eq!(out.columns, ["uno", "nada", "vacio", "texto"]);
    assert_eq!(cell(&out.rows, 0, 0), Some("1"));
    // NULL and the empty string aren't confused.
    assert_eq!(cell(&out.rows, 0, 1), None);
    assert_eq!(cell(&out.rows, 0, 2), Some(""));
    assert_eq!(out.done, [(Some(1), 1, false)]);
    assert_eq!(out.types[0], ("int4".to_owned(), ValueKind::Number));
    assert_eq!(out.types[3].0, "text");

    // The last statement pauses on reaching the limit, and loading continues.
    s.run(2, "SELECT g FROM generate_series(1, 2500) g");
    let out = s.outcome(2).await;
    assert_eq!((out.rows.len(), out.done[0]), (1000, (None, 1000, true)));
    assert_eq!(out.tx, Some(TxState::Idle), "the cursor isn't the user's");
    s.0.send(PgCmd::More { tab: 1, run: 2 });
    let out = s.outcome(2).await;
    assert_eq!(cell(&out.rows, 0, 0), Some("1001"));
    assert_eq!(out.done[0], (None, 2000, true));
    s.0.send(PgCmd::More { tab: 1, run: 2 });
    let out = s.outcome(2).await;
    assert_eq!(out.rows.len(), 500);
    assert_eq!(out.done[0], (Some(2500), 2500, false));
    // If it isn't the last one, the missing ones are counted on the server, without fetching them.
    s.run(22, "SELECT g FROM generate_series(1, 2500) g; SELECT 1");
    let out = s.outcome(22).await;
    assert_eq!(out.done[0], (Some(2500), 1000, false));
    // What isn't a read goes as is: the ones past the limit are counted.
    s.run(23, "INSERT INTO pg_temp.nada SELECT 1 WHERE false");
    assert!(s.outcome(23).await.error.is_some());

    // The session is kept between runs and statements go one by one.
    s.run(
        3,
        "CREATE TEMP TABLE t (a int); INSERT INTO t VALUES (1), (2);\nSELECT nada FROM t; SELECT 3",
    );
    let out = s.outcome(3).await;
    assert_eq!(out.done, [(Some(0), 0, false), (Some(2), 0, false)]);
    let error = out.error.unwrap();
    assert!(error.detail.contains("nada"), "{error:?}");
    // Position in the whole text, not in the statement.
    let text =
        "CREATE TEMP TABLE t (a int); INSERT INTO t VALUES (1), (2);\nSELECT nada FROM t; SELECT 3";
    assert_eq!(error.position, Some(text.find("nada").unwrap()));

    s.run(4, "SELECT count(*) FROM t");
    assert_eq!(cell(&s.outcome(4).await.rows, 0, 0), Some("2"));

    // Huge values: stored cut, and whole in a file the viewer opens.
    s.run(5, "SELECT repeat('x', 100000), '\\x00ff'::bytea");
    let out = s.outcome(5).await;
    assert!(cell(&out.rows, 0, 0).unwrap().len() <= query::CELL_LIMIT + 3);
    assert_eq!(out.big.len(), 1);
    s.0.send(PgCmd::Inspect {
        ticket: 3,
        value: Inspect::File {
            path: out.big[0].clone(),
            bytea: false,
        },
    });
    let doc = loop {
        if let PgEvt::Inspected { ticket: 3, result } = s.event().await {
            break result.unwrap();
        }
    };
    assert_eq!(doc.bytes().len(), 100_000);
    s.0.send(PgCmd::Inspect {
        ticket: 4,
        value: Inspect::Text {
            text: cell(&out.rows, 0, 1).unwrap().to_owned(),
            bytea: true,
        },
    });
    let doc = loop {
        if let PgEvt::Inspected { ticket: 4, result } = s.event().await {
            break result.unwrap();
        }
    };
    assert_eq!(doc.bytes(), [0, 255]);

    // Switching database within the same connection.
    setup("SELECT 1").await;
    let client = target(&[]).connect("postgres").await.unwrap();
    let exists = client
        .query_opt(
            "SELECT 1 FROM pg_database WHERE datname = 'thunder_otra'",
            &[],
        )
        .await
        .unwrap();
    if exists.is_none() {
        // Another test may create it at the same time: the duplicate error is ignored.
        let _ = client.batch_execute("CREATE DATABASE thunder_otra").await;
    }
    s.0.send(PgCmd::UseDatabase {
        tab: 1,
        database: "thunder_otra".into(),
    });
    assert!(matches!(s.tab_event().await, TabEvent::Tx(TxState::Idle)));
    assert!(matches!(s.tab_event().await, TabEvent::Connecting(_)));
    assert!(matches!(s.tab_event().await, TabEvent::Connected(db) if db == "thunder_otra"));
    s.run(6, "SELECT current_database()");
    assert_eq!(cell(&s.outcome(6).await.rows, 0, 0), Some("thunder_otra"));
}

#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn cancel_timeout_and_read_only() {
    let (mut s, _) = Session::open(target(&[])).await;
    s.open_tab("postgres").await;
    s.run(1, "SELECT pg_sleep(30); SELECT 'no debe llegar'");
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.0.send(PgCmd::Cancel(1));
    let out = s.outcome(1).await;
    assert_eq!(out.error.unwrap().title, query::CANCELLED);
    assert!(out.elapsed < Duration::from_secs(5));
    assert!(out.done.is_empty());
    // The connection still works.
    s.run(2, "SELECT 1");
    assert_eq!(s.outcome(2).await.done, [(Some(1), 1, false)]);

    let (mut s, _) = Session::open(target(&[("query_timeout", 1.into())])).await;
    s.open_tab("postgres").await;
    s.run(1, "SELECT pg_sleep(10)");
    let out = s.outcome(1).await;
    assert_eq!(out.error.unwrap().title, query::TIMED_OUT);
    assert!(out.elapsed < Duration::from_secs(4));

    let (mut s, _) = Session::open(target(&[("read_only", true.into())])).await;
    s.open_tab("postgres").await;
    s.run(1, "CREATE TABLE no_debe_existir (a int)");
    let error = s.outcome(1).await.error.unwrap();
    assert!(error.detail.contains("read-only"), "{error:?}");

    // Closing the tab cancels whatever is running.
    let (mut s, _) = Session::open(target(&[])).await;
    s.open_tab("postgres").await;
    s.run(1, "SELECT pg_sleep(30), 'cerrar-pestana'");
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.0.send(PgCmd::CloseTab(1));
    let client = target(&[]).connect("postgres").await.unwrap();
    let started = Instant::now();
    loop {
        let row = client
            .query_one(
                "SELECT count(*) FROM pg_stat_activity \
                 WHERE query LIKE '%cerrar-pestana%' AND state = 'active' AND pid <> pg_backend_pid()",
                &[],
            )
            .await
            .unwrap();
        if row.get::<_, i64>(0) == 0 {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(5), "still running");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Measurement, not a check: `cargo test --release -- --ignored --nocapture timing`.
#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn timing_of_the_explorer_and_queries() {
    // 300 tables of 12 columns in a schema.
    let mut sql =
        String::from("DROP SCHEMA IF EXISTS prueba_medida CASCADE; CREATE SCHEMA prueba_medida;");
    for i in 0..300 {
        sql.push_str(&format!(
            "CREATE TABLE prueba_medida.t{i} (id int PRIMARY KEY, a text, b int, c date, d jsonb, \
             e numeric, f bool, g uuid, h bytea, i timestamptz, j text, k int REFERENCES prueba_medida.t0(id));"
        ));
    }
    setup(&sql).await;

    let started = Instant::now();
    let (mut s, _) = Session::open(target(&[])).await;
    println!("conectar e identificar: {:?}", started.elapsed());

    let started = Instant::now();
    s.load(NodeRef::Databases).await.unwrap();
    println!("lista de bases de datos: {:?}", started.elapsed());
    let started = Instant::now();
    let schema = NodeRef::Schema {
        database: "postgres".into(),
        schema: "prueba_medida".into(),
    };
    let groups = s.load(schema).await.unwrap().children;
    println!("schema with 300 tables: {:?}", started.elapsed());
    let table = group(&groups, GroupKind::Tables).children[5]
        .node
        .clone()
        .unwrap();
    let started = Instant::now();
    s.load(table).await.unwrap();
    println!(
        "table (columns, indexes, keys, triggers, size): {:?}",
        started.elapsed()
    );
    let started = Instant::now();
    s.load(NodeRef::Schema {
        database: "postgres".into(),
        schema: "pg_catalog".into(),
    })
    .await
    .unwrap();
    println!("pg_catalog (unas 3.000 funciones): {:?}", started.elapsed());

    let started = Instant::now();
    s.0.send(PgCmd::Catalog("postgres".into()));
    loop {
        if let PgEvt::Catalog { result, .. } = s.event().await {
            println!(
                "summary for autocomplete ({} tables): {:?}",
                result.unwrap().relations.len(),
                started.elapsed()
            );
            break;
        }
    }

    s.open_tab("postgres").await;
    let started = Instant::now();
    s.run(1, "SELECT 1");
    s.outcome(1).await;
    println!("SELECT 1, round trip: {:?}", started.elapsed());

    let started = Instant::now();
    s.run(
        2,
        "SELECT g, md5(g::text), now() FROM generate_series(1, 10000) g",
    );
    let mut first = None;
    loop {
        match s.tab_event().await {
            TabEvent::Rows { .. } if first.is_none() => first = Some(started.elapsed()),
            TabEvent::Finished { .. } => break,
            _ => {}
        }
    }
    println!(
        "10,000 rows: first in {:?}, all in {:?}",
        first.unwrap(),
        started.elapsed()
    );
}

#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn transactions_explain_export_and_edits() {
    setup(
        "DROP SCHEMA IF EXISTS prueba_datos CASCADE;
         CREATE SCHEMA prueba_datos;
         CREATE TABLE prueba_datos.gente (id int PRIMARY KEY, nombre text, datos json, alta date DEFAULT '2024-01-01');
         INSERT INTO prueba_datos.gente SELECT g, 'n' || g, '{\"a\": 1}', '2020-01-01' FROM generate_series(1, 20) g;",
    )
    .await;
    let other = target(&[]).connect("postgres").await.unwrap();
    let count = async |sql: &str| -> i64 { other.query_one(sql, &[]).await.unwrap().get(0) };
    let (mut s, _) = Session::open(target(&[])).await;
    s.open_tab("postgres").await;

    // Manual mode: a transaction is opened that the others don't see until it's committed.
    s.run_with(1, "INSERT INTO prueba_datos.gente (id) VALUES (100)", true);
    assert_eq!(s.outcome(1).await.tx, Some(TxState::Open));
    assert_eq!(
        count("SELECT count(*) FROM prueba_datos.gente WHERE id = 100").await,
        0
    );
    // A read inside the user's transaction uses that transaction.
    s.run(2, "SELECT count(*) FROM prueba_datos.gente");
    let out = s.outcome(2).await;
    assert_eq!(cell(&out.rows, 0, 0), Some("21"));
    assert_eq!(out.tx, Some(TxState::Open));
    s.run(3, "COMMIT");
    assert_eq!(s.outcome(3).await.tx, Some(TxState::Idle));
    assert_eq!(
        count("SELECT count(*) FROM prueba_datos.gente WHERE id = 100").await,
        1
    );
    // An error leaves the transaction failed, until it's rolled back.
    s.run(4, "BEGIN; SELECT 1/0");
    assert_eq!(s.outcome(4).await.tx, Some(TxState::Failed));
    s.run(5, "SELECT 1");
    assert!(s.outcome(5).await.error.is_some());
    s.run(6, "ROLLBACK");
    assert_eq!(s.outcome(6).await.tx, Some(TxState::Idle));

    // EXPLAIN as a tree; with ANALYZE of a write, inside a transaction that is rolled back.
    let prefix = thunderdb_postgres::explain::prefix(true);
    let sql = format!("{prefix}DELETE FROM prueba_datos.gente WHERE id > 10");
    s.0.send(PgCmd::Run {
        tab: 1,
        run: 7,
        statements: vec![
            Statement::new("BEGIN", 0),
            Statement {
                sql,
                offset: 0,
                prefix: prefix.len(),
                explain: true,
            },
            Statement::new("ROLLBACK", 0),
        ],
        manual: false,
    });
    let out = s.outcome(7).await;
    let plan = out.plan.unwrap();
    assert_eq!(plan.root.title, "Delete on gente", "{plan:?}");
    assert!(
        plan.root
            .details
            .iter()
            .all(|(k, _)| k != "Temp Read Blocks")
    );
    assert!(plan.execution_ms.is_some());
    assert_eq!(count("SELECT count(*) FROM prueba_datos.gente").await, 21);

    // Export all the rows, without a limit.
    let dir = tempfile::tempdir().unwrap();
    for (run, format) in [(8, Format::Csv), (9, Format::Json)] {
        let path = dir.path().join(format!("gente.{}", format.extension()));
        s.0.send(PgCmd::Export {
            tab: 1,
            run,
            sql: "SELECT id, nombre, datos FROM prueba_datos.gente ORDER BY id".into(),
            path: path.clone(),
            format,
        });
        assert_eq!(s.outcome(run).await.exported.unwrap().unwrap(), 21);
        let text = std::fs::read_to_string(&path).unwrap();
        match format {
            Format::Csv => {
                assert_eq!(text.lines().count(), 22);
                assert!(text.starts_with("id,nombre,datos\r\n1,n1,\"{\"\"a\"\": 1}\"\r\n"));
            }
            Format::Json => {
                let rows: Json = serde_json::from_str(&text).unwrap();
                assert_eq!(rows[0]["id"], 1);
                assert_eq!(rows[0]["datos"]["a"], 1);
                assert_eq!(rows[20]["nombre"], Json::Null);
            }
            Format::Insert => unreachable!(),
        }
    }
    s.0.send(PgCmd::Export {
        tab: 1,
        run: 10,
        sql: "DELETE FROM prueba_datos.gente".into(),
        path: dir.path().join("no.csv"),
        format: Format::Csv,
    });
    assert!(s.outcome(10).await.exported.unwrap().is_err());
    assert_eq!(count("SELECT count(*) FROM prueba_datos.gente").await, 21);

    // Editing: all in one transaction, and nothing if a row has changed.
    let oid: u32 = other
        .query_one("SELECT 'prueba_datos.gente'::regclass::oid", &[])
        .await
        .unwrap()
        .get(0);
    s.0.send(PgCmd::Meta {
        ticket: 9,
        database: "postgres".into(),
        oid,
    });
    let meta = loop {
        if let PgEvt::Meta { ticket: 9, result } = s.event().await {
            break result.unwrap();
        }
    };
    assert_eq!(meta.primary_key, [0]);
    assert!(meta.can_edit());
    assert_eq!(
        meta.columns[3].default.as_deref(),
        Some("'2024-01-01'::date")
    );
    let row = |id: &str| {
        vec![
            Some(id.to_owned()),
            Some(format!("n{id}")),
            Some("{\"a\": 1}".to_owned()),
            Some("2020-01-01".to_owned()),
        ]
    };
    let changes = Changes {
        updates: vec![RowEdit {
            original: row("1"),
            changes: vec![(1, Some("Ana".into())), (2, None)],
        }],
        deletes: vec![row("2")],
        inserts: vec![vec![
            NewValue::Text("50".into()),
            NewValue::Text("nuevo".into()),
            NewValue::Null,
            NewValue::Default,
        ]],
    };
    s.0.send(PgCmd::Apply {
        tab: 1,
        run: 11,
        statements: edit::statements(&meta, &changes),
    });
    let out = s.outcome(11).await;
    assert_eq!(out.applied.unwrap().unwrap(), 3);
    assert_eq!(
        count("SELECT count(*) FROM prueba_datos.gente WHERE nombre = 'Ana' AND datos IS NULL")
            .await,
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM prueba_datos.gente WHERE id = 50 AND alta = '2024-01-01'")
            .await,
        1
    );
    // Someone else changes row 3 meanwhile: nothing is applied, not even the delete of row 4.
    other
        .batch_execute("UPDATE prueba_datos.gente SET nombre = 'otro' WHERE id = 3")
        .await
        .unwrap();
    let stale = Changes {
        deletes: vec![row("4")],
        updates: vec![RowEdit {
            original: row("3"),
            changes: vec![(1, Some("mio".into()))],
        }],
        ..Changes::default()
    };
    s.0.send(PgCmd::Apply {
        tab: 1,
        run: 12,
        statements: edit::statements(&meta, &stale),
    });
    let error = s.outcome(12).await.applied.unwrap().unwrap_err();
    assert_eq!(error.title, query::ROW_CHANGED);
    assert_eq!(
        count("SELECT count(*) FROM prueba_datos.gente WHERE id = 4").await,
        1
    );
}

/// Measurement with the 5,000,000-row table from `dev/seed-postgres.sql`. If it hasn't been
/// loaded, it measures nothing.
/// `cargo test --release -p thunderdb-postgres --test server -- --ignored --nocapture five_million`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml and dev/seed-postgres.sql"]
async fn timing_with_five_million_rows() {
    let (mut s, _) = Session::open(target(&[])).await;
    s.open_tab("postgres").await;
    s.run(1, "SELECT 1 FROM pg_database WHERE datname = 'pruebas'");
    if s.outcome(1).await.rows.is_empty() {
        println!("the \"pruebas\" database is missing: load dev/seed-postgres.sql");
        return;
    }
    s.0.send(PgCmd::UseDatabase {
        tab: 1,
        database: "pruebas".into(),
    });
    loop {
        if let TabEvent::Connected(_) = s.tab_event().await {
            break;
        }
    }
    let timed = async |s: &mut Session, run: u64, label: &str| {
        let started = Instant::now();
        let mut first = None;
        let mut rows = 0;
        loop {
            match s.tab_event().await {
                TabEvent::Rows {
                    run: r, rows: got, ..
                } if r == run => {
                    first.get_or_insert(started.elapsed());
                    rows += got.len();
                }
                TabEvent::Error { run: r, error, .. } if r == run => panic!("{error:?}"),
                TabEvent::Finished { run: r, .. } if r == run => break,
                _ => {}
            }
        }
        println!(
            "{label}: {rows} rows, first in {:?}, all in {:?}",
            first.unwrap_or_default(),
            started.elapsed()
        );
    };
    s.run(2, "SELECT * FROM registros.eventos");
    timed(&mut s, 2, "SELECT * of 5,000,000 (up to the limit)").await;
    s.0.send(PgCmd::More { tab: 1, run: 2 });
    timed(&mut s, 2, "Seguir cargando").await;
    s.run(
        3,
        "SELECT * FROM registros.eventos ORDER BY id LIMIT 501 OFFSET 2500000",
    );
    timed(&mut s, 3, "middle page, by key").await;
    s.run(
        4,
        "SELECT * FROM registros.eventos ORDER BY importe, id LIMIT 501",
    );
    timed(&mut s, 4, "first page sorted by a column without an index").await;
    s.run(5, "SELECT count(*) FROM registros.eventos");
    timed(&mut s, 5, "contar").await;

    let dir = tempfile::tempdir().unwrap();
    for format in [Format::Csv, Format::Json] {
        let path = dir.path().join(format!("eventos.{}", format.extension()));
        let started = Instant::now();
        s.0.send(PgCmd::Export {
            tab: 1,
            run: 6,
            sql: "SELECT * FROM registros.eventos WHERE id <= 1000000".into(),
            path: path.clone(),
            format,
        });
        let rows = s.outcome(6).await.exported.unwrap().unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        println!(
            "export {rows} rows to {}: {:?} ({} MB)",
            format.extension(),
            started.elapsed(),
            size >> 20
        );
    }
}

/// The generated DDL creates the same thing again: the schema is dropped, the DDL is run and it comes out the same.
/// The exported INSERTs load the rows again as they were.
#[tokio::test]
#[ignore = "necesita dev/compose.yaml"]
async fn ddl_and_insert_export_round_trip() {
    let schema_sql = "DROP SCHEMA IF EXISTS prueba_ddl CASCADE;
         CREATE SCHEMA prueba_ddl;";
    setup(&format!(
        "{schema_sql}
         CREATE TABLE prueba_ddl.\"Clientes\" (
             id int GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
             nombre text NOT NULL DEFAULT 'x' COLLATE \"C\",
             email text UNIQUE,
             saldo numeric(10, 2) CHECK (saldo >= 0),
             doble numeric GENERATED ALWAYS AS (saldo * 2) STORED,
             activo boolean,
             datos jsonb,
             bin bytea);
         COMMENT ON TABLE prueba_ddl.\"Clientes\" IS 'Los de O''Brien';
         COMMENT ON COLUMN prueba_ddl.\"Clientes\".email IS 'correo';
         CREATE INDEX clientes_saldo ON prueba_ddl.\"Clientes\" (saldo DESC) WHERE activo;
         CREATE VIEW prueba_ddl.ricos AS SELECT id, nombre FROM prueba_ddl.\"Clientes\" WHERE saldo > 100;
         CREATE SEQUENCE prueba_ddl.contador START 5 INCREMENT 2 MAXVALUE 99 CYCLE;
         CREATE FUNCTION prueba_ddl.doble(a int) RETURNS int LANGUAGE sql RETURN a * 2;
         INSERT INTO prueba_ddl.\"Clientes\" (nombre, email, saldo, activo, datos, bin) VALUES
             ('Ana', 'ana@x', 150, true, '{{\"a\": [1, \"b''c\"]}}', '\\x00ff'),
             ('O''Brien', NULL, 0, false, NULL, NULL),
             (E'línea\\nnueva \\\\', 'b@x', NULL, NULL, '[]', '');"
    ))
    .await;
    let (mut s, _) = Session::open(target(&[])).await;
    let schemas = s
        .load(NodeRef::Database("postgres".into()))
        .await
        .unwrap()
        .children;
    let groups = s
        .load(child(&schemas, "prueba_ddl").node.clone().unwrap())
        .await
        .unwrap()
        .children;
    // The identity's sequence comes out too, but it belongs to the table: it isn't created again.
    let objects: Vec<_> = [
        (GroupKind::Tables, "Clientes"),
        (GroupKind::Views, "ricos"),
        (GroupKind::Sequences, "contador"),
        (GroupKind::Functions, "doble(a integer)"),
    ]
    .into_iter()
    .map(|(kind, name)| {
        child(&group(&groups, kind).children, name)
            .ddl
            .clone()
            .unwrap()
    })
    .collect();
    let mut texts = Vec::new();
    for (ticket, object) in objects.iter().enumerate() {
        s.0.send(PgCmd::Ddl {
            ticket: ticket as u64,
            object: object.clone(),
        });
        let text = loop {
            if let PgEvt::Ddl { ticket: t, result } = s.event().await
                && t == ticket as u64
            {
                break result.unwrap();
            }
        };
        texts.push(text);
    }
    assert!(
        texts[0].starts_with("CREATE TABLE prueba_ddl.\"Clientes\" (\n"),
        "{}",
        texts[0]
    );
    assert!(texts[0].contains("GENERATED BY DEFAULT AS IDENTITY"));
    assert!(texts[0].contains("COMMENT ON TABLE prueba_ddl.\"Clientes\" IS 'Los de O''Brien';"));
    assert!(texts[1].starts_with("CREATE OR REPLACE VIEW prueba_ddl.ricos AS"));
    assert!(texts[2].contains("CYCLE"));
    assert!(texts[3].contains("FUNCTION prueba_ddl.doble"));

    // The INSERTs of all the rows.
    s.open_tab("postgres").await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clientes.sql");
    s.0.send(PgCmd::Export {
        tab: 1,
        run: 1,
        sql: "SELECT id, nombre, email, saldo, activo, datos, bin FROM prueba_ddl.\"Clientes\" ORDER BY id".into(),
        path: path.clone(),
        format: Format::Insert,
    });
    assert_eq!(s.outcome(1).await.exported.unwrap().unwrap(), 3);
    let inserts = std::fs::read_to_string(&path).unwrap();
    assert!(inserts.starts_with("INSERT INTO prueba_ddl.\"Clientes\" (id, nombre"));

    let client = target(&[]).connect("postgres").await.unwrap();
    let dump = "SELECT id, nombre, email, saldo, doble, activo, datos::text, encode(bin, 'hex') \
                FROM prueba_ddl.\"Clientes\" ORDER BY id";
    let before: Vec<String> = client
        .simple_query(dump)
        .await
        .unwrap()
        .iter()
        .filter_map(|m| match m {
            tokio_postgres::SimpleQueryMessage::Row(r) => {
                Some((0..r.len()).map(|i| format!("{:?}", r.get(i))).collect())
            }
            _ => None,
        })
        .collect();

    client
        .batch_execute(&format!("{schema_sql}\n{}", texts.join("\n")))
        .await
        .unwrap();
    for (object, text) in objects.iter().zip(&texts) {
        let oid: u32 = client
            .query_one(
                match object.kind {
                    ObjectKind::Function => "SELECT 'prueba_ddl.doble(int)'::regprocedure::oid",
                    ObjectKind::View => "SELECT 'prueba_ddl.ricos'::regclass::oid",
                    ObjectKind::Sequence => "SELECT 'prueba_ddl.contador'::regclass::oid",
                    _ => "SELECT 'prueba_ddl.\"Clientes\"'::regclass::oid",
                },
                &[],
            )
            .await
            .unwrap()
            .get(0);
        let again = thunderdb_postgres::ddl::ddl(&client, oid, object.kind)
            .await
            .unwrap();
        assert_eq!(&again, text);
    }
    client.batch_execute(&inserts).await.unwrap();
    let after: Vec<String> = client
        .simple_query(dump)
        .await
        .unwrap()
        .iter()
        .filter_map(|m| match m {
            tokio_postgres::SimpleQueryMessage::Row(r) => {
                Some((0..r.len()).map(|i| format!("{:?}", r.get(i))).collect())
            }
            _ => None,
        })
        .collect();
    assert_eq!(before, after);
    client
        .batch_execute("DROP SCHEMA prueba_ddl CASCADE")
        .await
        .unwrap();
}
