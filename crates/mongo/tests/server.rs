//! Tests against the MongoDBs in `dev/compose.yaml`: 27040 without authentication, 27041 with user
//! `admin` / `clave-mongo`, 27042 and 27044 to 27046, old ones (4.0.0, 3.6.0, 4.2.0 and 4.4.0)
//! without authentication, and 27043, a MongoDB 4.0.0 with user `admin` / `clave%12,mongo`.
//!
//! `cargo test -p thunderdb-mongo --test server -- --ignored`

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code outside a `test` module"
)]

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mongodb::bson::{Bson, Document, doc};
use serde_json::Value as Json;
use thunderdb_core::link::UiLink;
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Profile, UiError};
use thunderdb_mongo::MongoModule;
use thunderdb_mongo::admin::{AdminOp, AdminReply};
use thunderdb_mongo::conn::{ServerInfo, TIMED_OUT, Target};
use thunderdb_mongo::docs::{self, Page};
use thunderdb_mongo::session::{
    self, CANCELLED, DOC_CHANGED, Find, FindOptions, ID_CHANGED, MongoCmd, MongoEvt, READ_ONLY,
    Source, Written,
};
use thunderdb_mongo::tree::{Item, ItemKind, NodeRef};
use tokio::runtime::Handle;
use tokio::sync::Notify;

const OPEN: u16 = 27040;
const AUTH: u16 = 27041;
/// The first release of each old branch.
const OLD: [(u16, &str); 4] = [
    (27044, "3.6.0"),
    (27042, "4.0.0"),
    (27045, "4.2.0"),
    (27046, "4.4.0"),
];
const MONGO_4_AUTH: u16 = 27043;

fn target(port: u16, config: &[(&str, Json)], password: &str) -> Target {
    let mut profile = Profile::new(&MongoModule);
    profile.config.insert("port".into(), port.into());
    for (key, value) in config {
        profile.config.insert((*key).into(), value.clone());
    }
    let secrets = HashMap::from([("password".to_owned(), Secret::new(password))]);
    Target::new(&profile, &secrets).unwrap()
}

fn open(config: &[(&str, Json)]) -> Target {
    target(OPEN, config, "")
}

/// Prepares a database with the driver, apart from the session.
async fn setup(database: &str) -> mongodb::Database {
    setup_on(OPEN, database).await
}

async fn setup_on(port: u16, database: &str) -> mongodb::Database {
    let client = target(port, &[], "").client().await.unwrap();
    let db = client.database(database);
    db.drop().await.unwrap();
    let gente = db.collection::<Document>("gente");
    let docs: Vec<Document> = (0..250)
        .map(|i| {
            doc! {
                "_id": i,
                "nombre": format!("persona {i}"),
                "edad": i % 90,
                "ciudad": if i % 2 == 0 { "Lleida" } else { "Girona" },
                "datos": { "nivel": i % 5, "tags": ["a", "b"] },
            }
        })
        .collect();
    gente.insert_many(docs).await.unwrap();
    gente
        .create_index(
            mongodb::IndexModel::builder()
                .keys(doc! { "nombre": 1 })
                .options(
                    mongodb::options::IndexOptions::builder()
                        .unique(true)
                        .name("por_nombre".to_owned())
                        .build(),
                )
                .build(),
        )
        .await
        .unwrap();
    db.run_command(doc! {
        "create": "mayores",
        "viewOn": "gente",
        "pipeline": [{ "$match": { "edad": { "$gte": 65 } } }],
    })
    .await
    .unwrap();
    db
}

struct Session(UiLink<MongoCmd, MongoEvt>, Arc<Notify>, VecDeque<MongoEvt>);

impl Session {
    async fn open(target: Target) -> (Self, ServerInfo) {
        let notify = Arc::new(Notify::new());
        let waker = Arc::clone(&notify);
        let link = session::start(
            &Handle::current(),
            target,
            Arc::new(move || waker.notify_one()),
        );
        let mut session = Self(link, notify, VecDeque::new());
        match session.event().await {
            MongoEvt::Connected(info) => (session, info),
            other => panic!("{other:?}"),
        }
    }

    async fn event(&mut self) -> MongoEvt {
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            let queue = &mut self.2;
            self.0.poll(Duration::ZERO, |e| queue.push_back(e.body));
            if let Some(event) = self.2.pop_front() {
                return event;
            }
            let left = limit.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no answer");
            let _ = tokio::time::timeout(left, self.1.notified()).await;
        }
    }

    async fn load(&mut self, node: NodeRef) -> Result<Vec<Item>, UiError> {
        self.0.send(MongoCmd::Load { ticket: 7, node });
        loop {
            if let MongoEvt::Loaded { ticket: 7, result } = self.event().await {
                return result;
            }
        }
    }

    async fn page(&mut self, run: u64, source: Source) -> Result<Page, UiError> {
        self.0.send(MongoCmd::Page {
            tab: 1,
            run,
            source,
        });
        loop {
            match self.event().await {
                MongoEvt::Page { run: r, result, .. } if r == run => return result,
                MongoEvt::Stopped { run: r, error, .. } if r == run => return Err(error),
                _ => {}
            }
        }
    }

    async fn written(&mut self, run: u64, cmd: MongoCmd) -> Result<Written, UiError> {
        self.0.send(cmd);
        loop {
            if let MongoEvt::Written { run: r, result, .. } = self.event().await
                && r == run
            {
                return result;
            }
        }
    }

    async fn admin(
        &mut self,
        run: u64,
        database: &str,
        op: AdminOp,
    ) -> Result<AdminReply, UiError> {
        self.0.send(MongoCmd::Admin {
            tab: 1,
            run,
            database: database.into(),
            collection: "gente".into(),
            op,
        });
        loop {
            match self.event().await {
                MongoEvt::Admin { run: r, result, .. } if r == run => return result,
                MongoEvt::Stopped { run: r, error, .. } if r == run => return Err(error),
                _ => {}
            }
        }
    }

    async fn command(
        &mut self,
        run: u64,
        database: &str,
        command: Document,
    ) -> Result<String, UiError> {
        self.0.send(MongoCmd::Command {
            tab: 1,
            run,
            database: database.into(),
            command,
        });
        loop {
            if let MongoEvt::Reply { run: r, result, .. } = self.event().await
                && r == run
            {
                return result.map(|(doc, _)| String::from_utf8_lossy(doc.bytes()).into_owned());
            }
        }
    }
}

fn find(database: &str, filter: Document, limit: usize) -> Find {
    Find {
        database: database.into(),
        collection: "gente".into(),
        filter,
        limit,
        ..Find::default()
    }
}

#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn probe_with_and_without_authentication() {
    let info = open(&[]).probe().await.unwrap();
    assert!(info.version.starts_with('8'), "{info:?}");
    assert_eq!(info.topology, "standalone");
    let user = [("username", "admin".into())];
    assert!(target(AUTH, &user, "clave-mongo").probe().await.is_ok());
    let error = target(AUTH, &user, "mala").probe().await.unwrap_err();
    assert!(error.title.en.contains("password"), "{error:?}");
    // Without a user, the server with authentication doesn't even allow identifying it.
    let error = target(AUTH, &[], "").probe().await.unwrap_err();
    assert_eq!(error.title, thunderdb_mongo::conn::UNAUTHORIZED);
    let unreachable = target(1, &[("connect_timeout", 1.into())], "");
    assert!(unreachable.probe().await.is_err());
}

/// Before 4.4 the server wants one more empty SCRAM round, which the official driver no longer
/// sends (patched, see `vendor/PATCHES.md`). The password has `%` and `,`, pasted raw or encoded.
#[tokio::test]
#[ignore = "needs dev/compose.yaml"]
async fn old_server_with_password() {
    let user = [("username", "admin".into())];
    let info = target(MONGO_4_AUTH, &user, "clave%12,mongo")
        .probe()
        .await
        .unwrap();
    assert!(info.version.starts_with("4.0"), "{info:?}");
    let error = target(MONGO_4_AUTH, &user, "mala")
        .probe()
        .await
        .unwrap_err();
    assert!(error.title.en.contains("password"), "{error:?}");
    for url in [
        "mongodb://admin:clave%12,mongo@127.0.0.1:27043/",
        "mongodb://admin:clave%2512%2Cmongo@127.0.0.1:27043/?authSource=admin",
    ] {
        let mut profile = Profile::new(&MongoModule);
        profile.config.insert("mode".into(), "url".into());
        let secrets = HashMap::from([("url".to_owned(), Secret::new(url))]);
        let target = Target::new(&profile, &secrets).unwrap();
        assert!(target.probe().await.is_ok(), "{url}");
    }
}

/// The official driver refuses servers older than 4.4; the vendored one is patched (see
/// `vendor/PATCHES.md`) and must do everything on them. These are the first releases of each
/// branch, which don't have the `hello` command.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn old_servers() {
    for (port, version) in OLD {
        old_server(port, version).await;
    }
}

#[allow(clippy::too_many_lines)]
async fn old_server(port: u16, version: &str) {
    const DB: &str = "thunderdb_antiguo";
    let info = target(port, &[], "").probe().await.unwrap();
    assert_eq!(info.version, version);
    assert_eq!(info.topology, "standalone");
    setup_on(port, DB).await;
    let (mut s, _) = Session::open(target(port, &[], "")).await;

    let databases = s.load(NodeRef::Databases).await.unwrap();
    assert!(databases.iter().any(|d| d.name == DB));
    let collections = s.load(NodeRef::Database(DB.into())).await.unwrap();
    let gente = collections.iter().find(|c| c.name == "gente").unwrap();
    assert_eq!(gente.detail, "250");
    let indexes = s.load(gente.node.clone().unwrap()).await.unwrap();
    assert!(indexes.iter().any(|i| i.name == "por_nombre"));

    let mut query = find(DB, doc! { "ciudad": "Lleida" }, 50);
    query.sort = doc! { "edad": -1, "_id": 1 };
    let page = s.page(1, Source::Find(Box::new(query))).await.unwrap();
    assert_eq!(page.docs.len(), 50);
    assert!(page.more);

    s.0.send(MongoCmd::Count {
        tab: 1,
        run: 2,
        find: Box::new(find(DB, doc! { "edad": { "$lt": 10 } }, 0)),
    });
    loop {
        if let MongoEvt::Counted { result, .. } = s.event().await {
            assert_eq!(result.unwrap(), 30);
            break;
        }
    }
    let pipeline = docs::parse_pipeline(r#"[{"$group": {"_id": "$ciudad"}}]"#).unwrap();
    let grouped = s
        .page(
            3,
            Source::Aggregate {
                database: DB.into(),
                collection: "gente".into(),
                pipeline,
                skip: 0,
                limit: 100,
            },
        )
        .await
        .unwrap();
    assert_eq!(grouped.cells.len(), 2);
    let reply = s.command(4, DB, doc! { "buildInfo": 1 }).await.unwrap();
    assert!(reply.contains(&format!("\"{version}\"")), "{reply}");

    // Schema, indexes and validation.
    let schema = s.admin(5, DB, AdminOp::Schema { sample: 1000 }).await;
    assert!(
        matches!(schema, Ok(AdminReply::Schema(_))),
        "{version}: {schema:?}"
    );
    let create = AdminOp::CreateIndex {
        keys: doc! { "edad": -1 },
        options: doc! {},
    };
    s.admin(6, DB, create).await.unwrap();
    let Ok(AdminReply::Indexes(list)) = s.admin(7, DB, AdminOp::Indexes).await else {
        panic!("indexes on {version}");
    };
    assert_eq!(list.len(), 3, "{version}");
    let drop = AdminOp::DropIndex("edad_-1".into());
    s.admin(8, DB, drop).await.unwrap();
    let set = AdminOp::SetValidation {
        validator: doc! { "$jsonSchema": { "required": ["nombre"] } },
        level: "moderate".into(),
        action: "error".into(),
    };
    s.admin(9, DB, set).await.unwrap();
    let Ok(AdminReply::Validation(v)) = s.admin(10, DB, AdminOp::Validation).await else {
        panic!("validation on {version}");
    };
    assert!(v.validator.contains("nombre"), "{version}");

    // Insert, replace, delete and export.
    let (database, collection) = (DB.to_owned(), "gente".to_owned());
    let new = doc! { "_id": 1000, "nombre": "nueva" };
    let insert = MongoCmd::Insert {
        tab: 1,
        run: 11,
        database: database.clone(),
        collection: collection.clone(),
        document: new.clone(),
    };
    let inserted = s.written(11, insert).await.unwrap();
    assert_eq!(inserted, Written::Inserted(Bson::Int32(1000)));
    let changed = doc! { "_id": 1000, "nombre": "cambiada" };
    let replace = MongoCmd::Replace {
        tab: 1,
        run: 12,
        database: database.clone(),
        collection: collection.clone(),
        original: Arc::new(new),
        document: changed.clone(),
    };
    assert_eq!(s.written(12, replace).await.unwrap(), Written::Replaced);
    let delete = MongoCmd::Delete {
        tab: 1,
        run: 13,
        database,
        collection,
        original: Arc::new(changed),
    };
    assert_eq!(s.written(13, delete).await.unwrap(), Written::Deleted);
    let dir = tempfile::tempdir().unwrap();
    s.0.send(MongoCmd::Export {
        tab: 1,
        run: 14,
        source: Source::Find(Box::new(find(DB, doc! {}, 0))),
        path: dir.path().join("gente.json"),
    });
    loop {
        if let MongoEvt::Exported { result, .. } = s.event().await {
            assert_eq!(result.unwrap(), 250, "{version}");
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn explorer_pages_and_commands() {
    const DB: &str = "thunderdb_explorador";
    setup(DB).await;
    let (mut s, _) = Session::open(open(&[])).await;

    let databases = s.load(NodeRef::Databases).await.unwrap();
    assert!(
        databases
            .iter()
            .any(|d| d.name == DB && d.kind == ItemKind::Database)
    );
    let collections = s.load(NodeRef::Database(DB.into())).await.unwrap();
    let gente = collections.iter().find(|c| c.name == "gente").unwrap();
    assert_eq!(
        (gente.kind, gente.detail.as_str()),
        (ItemKind::Collection, "250")
    );
    let view = collections.iter().find(|c| c.name == "mayores").unwrap();
    assert_eq!(view.kind, ItemKind::View);
    let indexes = s.load(gente.node.clone().unwrap()).await.unwrap();
    let by_name = indexes.iter().find(|i| i.name == "por_nombre").unwrap();
    assert_eq!(by_name.detail, r#"{"nombre":1} · unique"#);
    assert!(s.load(view.node.clone().unwrap()).await.unwrap().is_empty());

    // Page with filter, projection and sort; the next one with skip.
    let mut query = find(DB, doc! { "ciudad": "Lleida" }, 50);
    query.projection = doc! { "nombre": 1, "edad": 1 };
    query.sort = doc! { "edad": -1, "_id": 1 };
    let first = s
        .page(1, Source::Find(Box::new(query.clone())))
        .await
        .unwrap();
    assert_eq!(first.docs.len(), 50);
    assert!(first.more);
    assert_eq!(first.columns, ["_id", "nombre", "edad"]);
    assert_eq!(first.cells[0][2].as_deref(), Some("88"));
    assert!(first.numeric[2]);
    query.skip = 100;
    let last = s.page(2, Source::Find(Box::new(query))).await.unwrap();
    assert_eq!(last.docs.len(), 25);
    assert!(!last.more);

    // Exact count and aggregation.
    s.0.send(MongoCmd::Count {
        tab: 1,
        run: 3,
        find: Box::new(find(DB, doc! { "edad": { "$lt": 10 } }, 0)),
    });
    loop {
        if let MongoEvt::Counted { result, .. } = s.event().await {
            assert_eq!(result.unwrap(), 30);
            break;
        }
    }
    let pipeline = docs::parse_pipeline(
        r#"[{"$group": {"_id": "$ciudad", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}]"#,
    )
    .unwrap();
    let grouped = s
        .page(
            4,
            Source::Aggregate {
                database: DB.into(),
                collection: "gente".into(),
                pipeline,
                skip: 0,
                limit: 100,
            },
        )
        .await
        .unwrap();
    assert_eq!(grouped.cells.len(), 2);
    assert_eq!(grouped.cells[0][0].as_deref(), Some("Girona"));
    assert_eq!(grouped.cells[0][1].as_deref(), Some("125"));

    // Command console.
    let reply = s
        .command(5, DB, doc! { "listCollections": 1, "nameOnly": true })
        .await
        .unwrap();
    assert!(reply.contains("\"mayores\""), "{reply}");
    let error = s
        .command(6, DB, doc! { "comandoInventado": 1 })
        .await
        .unwrap_err();
    assert!(error.detail.contains("CommandNotFound"), "{error:?}");

    // Document for the viewer, off the interface.
    s.0.send(MongoCmd::Inspect {
        ticket: 9,
        document: Arc::clone(&first.docs[0]),
    });
    loop {
        if let MongoEvt::Inspected { ticket, document } = s.event().await {
            assert_eq!(ticket, 9);
            assert!(document.json().is_some());
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn find_options_skip_limit_hint_and_collation() {
    const DB: &str = "thunderdb_opciones";
    setup(DB).await;
    let (mut s, _) = Session::open(open(&[])).await;
    let with = |options: FindOptions, skip: u64, limit: usize| {
        let mut q = find(DB, doc! {}, limit);
        q.sort = doc! { "_id": 1 };
        q.skip = skip;
        q.options = options;
        Source::Find(Box::new(q))
    };
    // skip 10 and limit 25, in pages of 10: 10-19, 20-29 and 30-34, and no more.
    let options = FindOptions {
        skip: 10,
        limit: 25,
        ..FindOptions::default()
    };
    let first = s.page(1, with(options.clone(), 0, 10)).await.unwrap();
    assert_eq!(first.docs[0].get_i32("_id").unwrap(), 10);
    assert!(first.more);
    let last = s.page(2, with(options.clone(), 20, 10)).await.unwrap();
    assert_eq!(last.docs.len(), 5);
    assert_eq!(last.docs[4].get_i32("_id").unwrap(), 34);
    assert!(!last.more);
    let past = s.page(3, with(options.clone(), 30, 10)).await.unwrap();
    assert!(past.docs.is_empty());

    // Counting respects skip and limit.
    let mut q = find(DB, doc! {}, 0);
    q.options = options;
    s.0.send(MongoCmd::Count {
        tab: 1,
        run: 4,
        find: Box::new(q),
    });
    loop {
        if let MongoEvt::Counted { result, .. } = s.event().await {
            assert_eq!(result.unwrap(), 25);
            break;
        }
    }

    // An index that exists works; one that doesn't gives the server's error.
    let hint = |name: &str| FindOptions {
        hint: Some(name.into()),
        ..FindOptions::default()
    };
    assert_eq!(
        s.page(5, with(hint("por_nombre"), 0, 5))
            .await
            .unwrap()
            .docs
            .len(),
        5
    );
    assert!(s.page(6, with(hint("no_existe"), 0, 5)).await.is_err());

    // Collation: case-insensitive, "PERSONA 3" finds "persona 3".
    let mut q = find(DB, doc! { "nombre": "PERSONA 3" }, 10);
    q.options.collation = doc! { "locale": "es", "strength": 2 };
    let page = s.page(7, Source::Find(Box::new(q))).await.unwrap();
    assert_eq!(page.docs.len(), 1);
    let mut q = find(DB, doc! {}, 10);
    q.options.collation = doc! { "strength": 2 };
    assert!(s.page(8, Source::Find(Box::new(q))).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn schema_indexes_and_validation() {
    const DB: &str = "thunderdb_admin";
    setup(DB).await;
    let (mut s, _) = Session::open(open(&[])).await;

    // Schema of the whole collection (250 < 1000).
    let Ok(AdminReply::Schema(schema)) = s.admin(1, DB, AdminOp::Schema { sample: 1000 }).await
    else {
        panic!("esquema");
    };
    assert_eq!(schema.sampled, 250);
    let nivel = schema
        .fields
        .iter()
        .find(|f| f.path == "datos.nivel")
        .unwrap();
    assert_eq!(nivel.count, 250);
    assert_eq!(nivel.range, Some(("0".into(), "4".into())));

    // Indexes: create, list (with size) and drop.
    let create = AdminOp::CreateIndex {
        keys: doc! { "edad": -1 },
        options: doc! { "sparse": true },
    };
    assert_eq!(s.admin(2, DB, create).await.unwrap(), AdminReply::Done);
    let Ok(AdminReply::Indexes(list)) = s.admin(3, DB, AdminOp::Indexes).await else {
        panic!("indexes");
    };
    let names: Vec<_> = list.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["_id_", "por_nombre", "edad_-1"]);
    assert!(list[1].unique && list[2].sparse);
    assert!(list[0].size.is_some());
    let drop = AdminOp::DropIndex("edad_-1".into());
    assert_eq!(s.admin(4, DB, drop).await.unwrap(), AdminReply::Done);
    let Ok(AdminReply::Indexes(list)) = s.admin(5, DB, AdminOp::Indexes).await else {
        panic!("indexes");
    };
    assert_eq!(list.len(), 2);

    // Validation: without rules, save some and read them again.
    let Ok(AdminReply::Validation(v)) = s.admin(6, DB, AdminOp::Validation).await else {
        panic!("validation");
    };
    assert!(v.validator.is_empty());
    let set = AdminOp::SetValidation {
        validator: doc! { "$jsonSchema": { "required": ["nombre"] } },
        level: "moderate".into(),
        action: "warn".into(),
    };
    assert_eq!(s.admin(7, DB, set).await.unwrap(), AdminReply::Done);
    let Ok(AdminReply::Validation(v)) = s.admin(8, DB, AdminOp::Validation).await else {
        panic!("validation");
    };
    assert!(v.validator.contains("nombre"));
    assert_eq!((v.level.as_str(), v.action.as_str()), ("moderate", "warn"));

    // When read-only nothing changes, but it can be read.
    let (mut ro, _) = Session::open(open(&[("read_only", true.into())])).await;
    assert!(ro.admin(9, DB, AdminOp::Indexes).await.is_ok());
    let err = ro
        .admin(10, DB, AdminOp::DropIndex("por_nombre".into()))
        .await
        .unwrap_err();
    assert_eq!(err.title, session::READ_ONLY);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn edits_check_that_nothing_changed() {
    const DB: &str = "thunderdb_edicion";
    let db = setup(DB).await;
    let (mut s, _) = Session::open(open(&[])).await;
    let read = s
        .page(1, Source::Find(Box::new(find(DB, doc! { "_id": 7 }, 10))))
        .await
        .unwrap();
    let original = Arc::clone(&read.docs[0]);

    let insert = MongoCmd::Insert {
        tab: 1,
        run: 2,
        database: DB.into(),
        collection: "gente".into(),
        document: doc! { "nombre": "nueva" },
    };
    assert!(matches!(
        s.written(2, insert).await.unwrap(),
        Written::Inserted(Bson::ObjectId(_))
    ));

    // Without _id in the text the previous one is kept.
    let replace = |run, original: &Arc<Document>, document| MongoCmd::Replace {
        tab: 1,
        run,
        database: DB.into(),
        collection: "gente".into(),
        original: Arc::clone(original),
        document,
    };
    let changed = doc! { "nombre": "siete", "edad": 70 };
    assert_eq!(
        s.written(3, replace(3, &original, changed)).await.unwrap(),
        Written::Replaced
    );
    let stored = db
        .collection::<Document>("gente")
        .find_one(doc! { "_id": 7 })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored, doc! { "_id": 7, "nombre": "siete", "edad": 70 });
    // It no longer matches what was read before: it isn't touched.
    let again = s
        .written(4, replace(4, &original, doc! { "nombre": "otra" }))
        .await
        .unwrap_err();
    assert_eq!(again.title, DOC_CHANGED);
    let id = s
        .written(5, replace(5, &Arc::new(stored.clone()), doc! { "_id": 8 }))
        .await
        .unwrap_err();
    assert_eq!(id.title, ID_CHANGED);

    let delete = |run, original: Document| MongoCmd::Delete {
        tab: 1,
        run,
        database: DB.into(),
        collection: "gente".into(),
        original: Arc::new(original),
    };
    assert_eq!(
        s.written(6, delete(6, (*original).clone()))
            .await
            .unwrap_err()
            .title,
        DOC_CHANGED
    );
    assert_eq!(
        s.written(7, delete(7, stored)).await.unwrap(),
        Written::Deleted
    );

    // Export what's filtered, without pages.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gente.json");
    s.0.send(MongoCmd::Export {
        tab: 1,
        run: 8,
        source: Source::Find(Box::new(find(DB, doc! { "ciudad": "Girona" }, 10))),
        path: path.clone(),
    });
    loop {
        if let MongoEvt::Exported { result, .. } = s.event().await {
            // 125 from Girona minus number 7, which was deleted.
            assert_eq!(result.unwrap(), 124);
            break;
        }
    }
    let exported: Vec<Json> =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(exported.len(), 124);
    assert_eq!(exported[0]["datos"]["tags"][1], "b");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn read_only_cancel_and_timeout() {
    const DB: &str = "thunderdb_seguridad";
    setup(DB).await;
    let (mut s, _) = Session::open(open(&[("read_only", true.into())])).await;
    let insert = MongoCmd::Insert {
        tab: 1,
        run: 1,
        database: DB.into(),
        collection: "gente".into(),
        document: doc! {},
    };
    assert_eq!(s.written(1, insert).await.unwrap_err().title, READ_ONLY);
    let drop = s
        .command(2, DB, doc! { "drop": "gente" })
        .await
        .unwrap_err();
    assert_eq!(drop.title, READ_ONLY);
    assert!(s.command(3, DB, doc! { "count": "gente" }).await.is_ok());
    let out = Source::Aggregate {
        database: DB.into(),
        collection: "gente".into(),
        pipeline: vec![doc! { "$out": "copia" }],
        skip: 0,
        limit: 10,
    };
    assert_eq!(s.page(4, out).await.unwrap_err().title, READ_ONLY);

    // A slow query (each document waits 100 ms) is cancelled.
    let slow = find(DB, doc! { "$where": "sleep(100) || true" }, 1000);
    s.0.send(MongoCmd::Page {
        tab: 1,
        run: 5,
        source: Source::Find(Box::new(slow.clone())),
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let started = Instant::now();
    s.0.send(MongoCmd::Cancel(1));
    loop {
        if let MongoEvt::Stopped { run: 5, error, .. } = s.event().await {
            assert_eq!(error.title, CANCELLED);
            break;
        }
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    // And it also stops on the server.
    let client = open(&[]).client().await.unwrap();
    let admin = client.database("admin");
    let running = || async {
        let reply = admin
            .run_command(doc! { "currentOp": 1, "ns": format!("{DB}.gente") })
            .await
            .unwrap();
        reply.get_array("inprog").unwrap().len()
    };
    let limit = Instant::now() + Duration::from_secs(5);
    while running().await > 0 {
        assert!(Instant::now() < limit, "the query is still on the server");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // And with a time limit, it stops by itself.
    let (mut s, _) = Session::open(open(&[("query_timeout", 1.into())])).await;
    let error = s.page(6, Source::Find(Box::new(slow))).await.unwrap_err();
    assert_eq!(error.title, TIMED_OUT, "{error:?}");
}

/// Measurement with 200,000 documents (created the first time in `thunderdb_medida`).
/// `cargo test --release -p thunderdb-mongo --test server -- --ignored --nocapture timing`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs dev/compose.yaml"]
async fn timing_with_200k_documents() {
    const DB: &str = "thunderdb_medida";
    const TOTAL: u64 = 200_000;
    let client = open(&[]).client().await.unwrap();
    let coll = client.database(DB).collection::<Document>("eventos");
    if coll.estimated_document_count().await.unwrap() != TOTAL {
        coll.drop().await.unwrap();
        let started = Instant::now();
        for chunk in 0..TOTAL / 10_000 {
            let docs: Vec<Document> = (chunk * 10_000..(chunk + 1) * 10_000)
                .map(|i| {
                    let tipo = ["alta", "baja", "compra", "visita"][(i % 4) as usize];
                    doc! {
                        "n": i as i64,
                        "tipo": tipo,
                        "importe": (i % 10_000) as f64 / 7.0,
                        "usuario": { "id": (i % 5_000) as i64, "nombre": format!("usuario {}", i % 5_000) },
                        "etiquetas": ["a", "b", "c"],
                    }
                })
                .collect();
            coll.insert_many(docs).await.unwrap();
        }
        println!("crear {TOTAL} documentos: {:?}", started.elapsed());
    }
    let (mut s, _) = Session::open(open(&[])).await;
    let query = |filter: Document, skip: u64| {
        Source::Find(Box::new(Find {
            database: DB.into(),
            collection: "eventos".into(),
            filter,
            skip,
            limit: 100,
            ..Find::default()
        }))
    };
    for (run, (label, source)) in [
        ("first page of 100", query(doc! {}, 0)),
        ("middle page (skip 100,000)", query(doc! {}, 100_000)),
        (
            "filter without an index",
            query(doc! { "tipo": "compra", "importe": { "$gt": 1000.0 } }, 0),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let started = Instant::now();
        let page = s.page(run as u64, source).await.unwrap();
        println!(
            "{label}: {} documents in {:?}",
            page.docs.len(),
            started.elapsed()
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("eventos.json");
    let started = Instant::now();
    s.0.send(MongoCmd::Export {
        tab: 1,
        run: 9,
        source: query(doc! {}, 0),
        path: path.clone(),
    });
    loop {
        if let MongoEvt::Exported { result, .. } = s.event().await {
            let size = std::fs::metadata(&path).unwrap().len();
            println!(
                "exportar {} documentos: {:?} ({} MB)",
                result.unwrap(),
                started.elapsed(),
                size >> 20
            );
            break;
        }
    }
}
