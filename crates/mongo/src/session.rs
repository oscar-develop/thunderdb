//! Session of a MongoDB connection: receives commands from the interface and returns events.
//!
//! The driver's client carries its own connection pool, so each command runs in its
//! own task. A tab's commands share a slot: starting one cancels the previous one.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::TryStreamExt;
use mongodb::Client;
use mongodb::bson::{Bson, Document, doc};
use mongodb::results::CollectionType;
use thunderdb_core::link::{Emitter, RequestId, Slots, UiLink, Waker, WorkerLink, link};
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Text, UiError};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::admin::{self, AdminOp, AdminReply};
use crate::conn::{self, COMMAND_FAILED, CONNECT_FAILED, ServerInfo, TIMED_OUT, Target};
use crate::docs::{self, Page};
use crate::safety;
use crate::tree::{Item, ItemKind, NodeRef};

pub const READ_ONLY: Text = Text::new(
    "La conexión es de solo lectura",
    "La connexió és de només lectura",
    "The connection is read-only",
);
pub const CANCELLED: Text = Text::new("Cancelado", "Cancel·lat", "Cancelled");
pub const DOC_CHANGED: Text = Text::new(
    "El documento ha cambiado o ya no existe",
    "El document ha canviat o ja no existeix",
    "The document has changed or no longer exists",
);
pub const ID_CHANGED: Text = Text::new(
    "No se puede cambiar el _id de un documento",
    "No es pot canviar l'_id d'un document",
    "A document's _id cannot be changed",
);
pub const EXPORT_FAILED: Text = Text::new(
    "No se ha podido exportar",
    "No s'ha pogut exportar",
    "Could not export",
);
pub const BAD_COLLATION: Text = Text::new(
    "La collation no es válida (hace falta \"locale\")",
    "La collation no és vàlida (cal \"locale\")",
    "The collation is not valid (\"locale\" is required)",
);
pub const LOAD_FAILED: Text = Text::new(
    "No se ha podido leer",
    "No s'ha pogut llegir",
    "Could not read",
);

/// `find` query of a page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Find {
    pub database: String,
    pub collection: String,
    pub filter: Document,
    pub projection: Document,
    pub sort: Document,
    pub skip: u64,
    /// Documents per page. One more is asked for to know whether there are more.
    pub limit: usize,
    /// Search options (as in Compass). They apply to counting and exporting too.
    pub options: FindOptions,
}

/// Search options the user chooses. `skip` and `limit` come before paging:
/// the page counts from `skip` and doesn't go past `limit`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FindOptions {
    /// Empty: the server's.
    pub collation: Document,
    /// Name of the index (text) or its fields (document).
    pub hint: Option<Bson>,
    pub max_time: Option<Duration>,
    pub skip: u64,
    /// 0: no limit.
    pub limit: u64,
}

/// Collation written as JSON: `{ "locale": "en", "strength": 2 }`.
pub fn collation(doc: &Document) -> Result<mongodb::options::Collation, UiError> {
    use mongodb::options::{Collation, CollationStrength};
    let bad = |field: &str| UiError::new(BAD_COLLATION, field.to_owned());
    let text = |key: &str| doc.get_str(key).map_err(|_| bad(key));
    let mut c = Collation::default();
    c.locale = text("locale")?.to_owned();
    for (key, value) in doc {
        match key.as_str() {
            "locale" => {}
            "strength" => {
                let level = value
                    .as_i32()
                    .map(i64::from)
                    .or(value.as_i64())
                    .ok_or_else(|| bad(key))?;
                let level = u32::try_from(level).map_err(|_| bad(key))?;
                c.strength = Some(CollationStrength::try_from(level).map_err(|_| bad(key))?);
            }
            "caseLevel" => c.case_level = Some(value.as_bool().ok_or_else(|| bad(key))?),
            "numericOrdering" => {
                c.numeric_ordering = Some(value.as_bool().ok_or_else(|| bad(key))?)
            }
            "normalization" => c.normalization = Some(value.as_bool().ok_or_else(|| bad(key))?),
            "backwards" => c.backwards = Some(value.as_bool().ok_or_else(|| bad(key))?),
            "caseFirst" => c.case_first = Some(text(key)?.parse().map_err(|_| bad(key))?),
            "alternate" => c.alternate = Some(text(key)?.parse().map_err(|_| bad(key))?),
            "maxVariable" => c.max_variable = Some(text(key)?.parse().map_err(|_| bad(key))?),
            _ => return Err(bad(key)),
        }
    }
    Ok(c)
}

impl FindOptions {
    fn collation(&self) -> Result<Option<mongodb::options::Collation>, UiError> {
        if self.collation.is_empty() {
            return Ok(None);
        }
        collation(&self.collation).map(Some)
    }

    fn hint(&self) -> Option<mongodb::options::Hint> {
        match &self.hint {
            Some(Bson::String(name)) => Some(mongodb::options::Hint::Name(name.clone())),
            Some(Bson::Document(keys)) => Some(mongodb::options::Hint::Keys(keys.clone())),
            _ => None,
        }
    }

    /// Documents that can be read in a page that starts at `page_skip`.
    fn remaining(&self, page_skip: u64) -> Option<u64> {
        (self.limit > 0).then(|| self.limit.saturating_sub(page_skip))
    }
}

/// Where the documents of a page or an export come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Find(Box<Find>),
    Aggregate {
        database: String,
        collection: String,
        pipeline: Vec<Document>,
        skip: u64,
        limit: usize,
    },
}

impl Source {
    fn without_limits(self) -> Self {
        match self {
            Source::Find(find) => Source::Find(Box::new(Find {
                skip: 0,
                limit: 0,
                ..*find
            })),
            Source::Aggregate {
                database,
                collection,
                pipeline,
                ..
            } => Source::Aggregate {
                database,
                collection,
                pipeline,
                skip: 0,
                limit: 0,
            },
        }
    }
}

pub enum MongoCmd {
    Connect,
    StopConnecting,
    Load {
        ticket: u64,
        node: NodeRef,
    },
    Page {
        tab: u64,
        run: u64,
        source: Source,
    },
    Count {
        tab: u64,
        run: u64,
        find: Box<Find>,
    },
    Command {
        tab: u64,
        run: u64,
        database: String,
        command: Document,
    },
    Insert {
        tab: u64,
        run: u64,
        database: String,
        collection: String,
        document: Document,
    },
    Replace {
        tab: u64,
        run: u64,
        database: String,
        collection: String,
        original: Arc<Document>,
        document: Document,
    },
    Delete {
        tab: u64,
        run: u64,
        database: String,
        collection: String,
        original: Arc<Document>,
    },
    Export {
        tab: u64,
        run: u64,
        source: Source,
        path: PathBuf,
    },
    /// Schema, indexes or validation of a collection.
    Admin {
        tab: u64,
        run: u64,
        database: String,
        collection: String,
        op: AdminOp,
    },
    /// Prepares a document for the viewer, off the interface.
    Inspect {
        ticket: u64,
        document: Arc<Document>,
    },
    Cancel(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Written {
    Inserted(Bson),
    Replaced,
    Deleted,
}

#[derive(Debug)]
pub enum MongoEvt {
    Connected(ServerInfo),
    Failed(UiError),
    Loaded {
        ticket: u64,
        result: Result<Vec<Item>, UiError>,
    },
    Page {
        tab: u64,
        run: u64,
        result: Result<Page, UiError>,
    },
    Counted {
        tab: u64,
        run: u64,
        result: Result<u64, UiError>,
    },
    Reply {
        tab: u64,
        run: u64,
        result: Result<(Arc<ValueDoc>, Duration), UiError>,
    },
    Written {
        tab: u64,
        run: u64,
        result: Result<Written, UiError>,
    },
    Exporting {
        tab: u64,
        run: u64,
        docs: u64,
    },
    Exported {
        tab: u64,
        run: u64,
        path: PathBuf,
        result: Result<u64, UiError>,
    },
    Inspected {
        ticket: u64,
        document: Arc<ValueDoc>,
    },
    Admin {
        tab: u64,
        run: u64,
        result: Result<AdminReply, UiError>,
    },
    /// A tab's command was cancelled or ran past the time limit.
    Stopped {
        tab: u64,
        run: u64,
        error: UiError,
    },
}

pub fn start(runtime: &Handle, target: Target, waker: Waker) -> UiLink<MongoCmd, MongoEvt> {
    let (ui, worker) = link(64, waker);
    ui.send(MongoCmd::Connect);
    runtime.spawn(run(worker, target));
    ui
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Connect,
    Tab(u64),
}

/// What the tasks share.
#[derive(Clone)]
struct Shared {
    client: Client,
    /// Comment on a tab's operations, so they can be killed on the server.
    tag: String,
    target: Arc<Target>,
    emitter: Emitter<MongoEvt>,
    id: RequestId,
}

async fn run(mut worker: WorkerLink<MongoCmd, MongoEvt>, target: Target) {
    let emitter = worker.emitter();
    let target = Arc::new(target);
    let mut client: Option<Client> = None;
    let mut slots = Slots::default();
    let alive = CancellationToken::new();
    let _guard = alive.clone().drop_guard();
    let (connected_tx, mut connected_rx) = mpsc::unbounded_channel::<Client>();

    loop {
        let request = tokio::select! {
            // The new client first: it is handed over before `Connected` is sent, so whatever
            // the interface asks for after that must already find it.
            biased;
            Some(new) = connected_rx.recv() => {
                if let Some(old) = client.replace(new) {
                    tokio::spawn(async move { old.shutdown().await });
                }
                continue;
            }
            request = worker.recv() => request,
        };
        let Some(request) = request else { break };
        let id = request.id;
        if let MongoCmd::Connect = request.cmd {
            let token = slots.begin(Slot::Connect);
            let (target, emitter, connected) =
                (Arc::clone(&target), emitter.clone(), connected_tx.clone());
            spawn(&alive, async move {
                let connect = async {
                    let client = target.client().await?;
                    let info = target.identify(&client).await?;
                    Ok::<_, UiError>((client, info))
                };
                let event = tokio::select! {
                    result = connect => match result {
                        Ok((client, info)) => {
                            let _ = connected.send(client);
                            MongoEvt::Connected(info)
                        }
                        Err(e) => MongoEvt::Failed(e),
                    },
                    () = token.cancelled() => MongoEvt::Failed(UiError::new(CONNECT_FAILED, "")),
                };
                let _ = emitter.send(id, event).await;
            });
            continue;
        }
        match request.cmd {
            MongoCmd::StopConnecting => {
                slots.cancel(&Slot::Connect);
                continue;
            }
            MongoCmd::Cancel(tab) => {
                slots.cancel(&Slot::Tab(tab));
                continue;
            }
            MongoCmd::Inspect { ticket, document } => {
                let emitter = emitter.clone();
                tokio::task::spawn_blocking(move || {
                    let text = docs::pretty(&document);
                    let document = Arc::new(ValueDoc::new(text.into_bytes().into()));
                    let _ = emitter.blocking_send(id, MongoEvt::Inspected { ticket, document });
                });
                continue;
            }
            _ => {}
        }
        let Some(client) = client.clone() else {
            let _ = emitter
                .send(id, MongoEvt::Failed(UiError::new(CONNECT_FAILED, "")))
                .await;
            continue;
        };
        let shared = Shared {
            tag: String::new(),
            client,
            target: Arc::clone(&target),
            emitter: emitter.clone(),
            id,
        };
        match request.cmd {
            MongoCmd::Load { ticket, node } => {
                spawn(&alive, async move {
                    let result = load(&shared, &node).await;
                    let _ = shared
                        .emitter
                        .send(shared.id, MongoEvt::Loaded { ticket, result })
                        .await;
                });
            }
            cmd => {
                let Some((tab, run)) = tab_of(&cmd) else {
                    continue;
                };
                let token = slots.begin(Slot::Tab(tab));
                let timeout = target.query_timeout;
                let mut shared = shared;
                shared.tag = format!("thunderdb {} {tab}:{run}", std::process::id());
                spawn(&alive, async move {
                    let work = tab_work(shared.clone(), cmd);
                    let limited = async {
                        match timeout {
                            Some(t) => tokio::time::timeout(t, work).await.ok(),
                            None => {
                                work.await;
                                Some(())
                            }
                        }
                    };
                    let stopped = tokio::select! {
                        done = limited => match done {
                            Some(()) => None,
                            None => Some(UiError::new(TIMED_OUT, "")),
                        },
                        () = token.cancelled() => Some(UiError::new(CANCELLED, "")),
                    };
                    if let Some(error) = stopped {
                        // Dropping the cursor doesn't stop what the server is already doing.
                        tokio::spawn(kill(shared.client.clone(), shared.tag.clone()));
                        let event = MongoEvt::Stopped { tab, run, error };
                        let _ = shared.emitter.send(shared.id, event).await;
                    }
                });
            }
        }
    }
    if let Some(client) = client {
        client.shutdown().await;
    }
}

/// Kills our own operations with that comment on the server.
async fn kill(client: Client, tag: String) {
    let admin = client.database("admin");
    let filter = doc! { "currentOp": 1, "$ownOps": true, "command.comment": &tag };
    let Ok(reply) = admin.run_command(filter).await else {
        return;
    };
    let Ok(ops) = reply.get_array("inprog") else {
        return;
    };
    for op in ops {
        if let Some(id) = op.as_document().and_then(|d| d.get("opid")) {
            let _ = admin
                .run_command(doc! { "killOp": 1, "op": id.clone() })
                .await;
        }
    }
}

fn tab_of(cmd: &MongoCmd) -> Option<(u64, u64)> {
    match cmd {
        MongoCmd::Page { tab, run, .. }
        | MongoCmd::Count { tab, run, .. }
        | MongoCmd::Command { tab, run, .. }
        | MongoCmd::Insert { tab, run, .. }
        | MongoCmd::Replace { tab, run, .. }
        | MongoCmd::Delete { tab, run, .. }
        | MongoCmd::Export { tab, run, .. }
        | MongoCmd::Admin { tab, run, .. } => Some((*tab, *run)),
        _ => None,
    }
}

fn spawn(alive: &CancellationToken, work: impl Future<Output = ()> + Send + 'static) {
    let alive = alive.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = work => {}
            () = alive.cancelled() => {}
        }
    });
}

fn failed(e: &mongodb::error::Error) -> UiError {
    conn::error(COMMAND_FAILED, e)
}

async fn tab_work(s: Shared, cmd: MongoCmd) {
    let read_only = s.target.read_only;
    let event = match cmd {
        MongoCmd::Page { tab, run, source } => {
            let result = page(&s, source).await;
            MongoEvt::Page { tab, run, result }
        }
        MongoCmd::Count { tab, run, find } => {
            let result = count(&s, *find).await;
            MongoEvt::Counted { tab, run, result }
        }
        MongoCmd::Command {
            tab,
            run,
            database,
            command,
        } => {
            let result = if read_only && !safety::is_read_only(&command) {
                Err(UiError::new(READ_ONLY, ""))
            } else {
                let started = Instant::now();
                match s.client.database(&database).run_command(command).await {
                    Ok(reply) => {
                        let elapsed = started.elapsed();
                        tokio::task::spawn_blocking(move || {
                            let text = docs::pretty(&reply);
                            (Arc::new(ValueDoc::new(text.into_bytes().into())), elapsed)
                        })
                        .await
                        .map_err(|e| UiError::new(COMMAND_FAILED, e))
                    }
                    Err(e) => Err(failed(&e)),
                }
            };
            MongoEvt::Reply { tab, run, result }
        }
        MongoCmd::Insert {
            tab,
            run,
            database,
            collection,
            document,
        } => {
            let result = if read_only {
                Err(UiError::new(READ_ONLY, ""))
            } else {
                let coll = s
                    .client
                    .database(&database)
                    .collection::<Document>(&collection);
                coll.insert_one(document)
                    .await
                    .map(|r| Written::Inserted(r.inserted_id))
                    .map_err(|e| failed(&e))
            };
            MongoEvt::Written { tab, run, result }
        }
        MongoCmd::Replace {
            tab,
            run,
            database,
            collection,
            original,
            document,
        } => {
            let result = if read_only {
                Err(UiError::new(READ_ONLY, ""))
            } else {
                replace(&s, &database, &collection, &original, document).await
            };
            MongoEvt::Written { tab, run, result }
        }
        MongoCmd::Delete {
            tab,
            run,
            database,
            collection,
            original,
        } => {
            let result = if read_only {
                Err(UiError::new(READ_ONLY, ""))
            } else {
                let coll = s
                    .client
                    .database(&database)
                    .collection::<Document>(&collection);
                // The whole document as the filter: if it changed since it was read, it isn't deleted.
                match coll.delete_one((*original).clone()).await {
                    Ok(r) if r.deleted_count == 1 => Ok(Written::Deleted),
                    Ok(_) => Err(UiError::new(DOC_CHANGED, "")),
                    Err(e) => Err(failed(&e)),
                }
            };
            MongoEvt::Written { tab, run, result }
        }
        MongoCmd::Export {
            tab,
            run,
            source,
            path,
        } => {
            let result = export(&s, tab, run, source, &path).await;
            MongoEvt::Exported {
                tab,
                run,
                path,
                result,
            }
        }
        MongoCmd::Admin {
            tab,
            run,
            database,
            collection,
            op,
        } => {
            let result = if read_only && op.writes() {
                Err(UiError::new(READ_ONLY, ""))
            } else {
                admin(&s, &database, &collection, op).await
            };
            MongoEvt::Admin { tab, run, result }
        }
        _ => return,
    };
    let _ = s.emitter.send(s.id, event).await;
}

async fn admin(
    s: &Shared,
    database: &str,
    collection: &str,
    op: AdminOp,
) -> Result<AdminReply, UiError> {
    let db = s.client.database(database);
    let coll = db.collection::<Document>(collection);
    let comment = Bson::String(s.tag.clone());
    let run = |command: Document| async { db.run_command(command).await.map_err(|e| failed(&e)) };
    match op {
        AdminOp::Schema { sample } => {
            let pipeline = [doc! { "$sample": { "size": i64::from(sample.max(1)) } }];
            let docs: Vec<Document> = coll
                .aggregate(pipeline)
                .comment(comment)
                .await
                .map_err(|e| failed(&e))?
                .try_collect()
                .await
                .map_err(|e| failed(&e))?;
            tokio::task::spawn_blocking(move || AdminReply::Schema(admin::analyze(&docs)))
                .await
                .map_err(|e| UiError::new(COMMAND_FAILED, e))
        }
        AdminOp::Indexes => {
            // A collection has at most 64 indexes: they fit in the first batch.
            let reply = run(doc! { "listIndexes": collection }).await?;
            let specs: Vec<Document> = reply
                .get_document("cursor")
                .ok()
                .and_then(|c| c.get_array("firstBatch").ok())
                .map(|batch| {
                    batch
                        .iter()
                        .filter_map(Bson::as_document)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            // Sizes and usage are extras: if the server doesn't give them (permissions), they're left out.
            let sizes = async {
                let mut cursor = coll
                    .aggregate([doc! { "$collStats": { "storageStats": {} } }])
                    .await
                    .ok()?;
                let first = cursor.try_next().await.ok()??;
                first
                    .get_document("storageStats")
                    .ok()?
                    .get_document("indexSizes")
                    .ok()
                    .cloned()
            };
            let usage = async {
                let cursor = coll.aggregate([doc! { "$indexStats": {} }]).await.ok()?;
                cursor.try_collect::<Vec<_>>().await.ok()
            };
            let (sizes, usage) = tokio::join!(sizes, usage);
            Ok(AdminReply::Indexes(admin::indexes(
                &specs,
                &sizes.unwrap_or_default(),
                &usage.unwrap_or_default(),
            )))
        }
        AdminOp::CreateIndex { keys, options } => {
            run(admin::create_index(collection, keys, options)).await?;
            Ok(AdminReply::Done)
        }
        AdminOp::DropIndex(name) => {
            run(doc! { "dropIndexes": collection, "index": name }).await?;
            Ok(AdminReply::Done)
        }
        AdminOp::Validation => {
            let reply =
                run(doc! { "listCollections": 1, "filter": { "name": collection } }).await?;
            let info = reply
                .get_document("cursor")
                .ok()
                .and_then(|c| c.get_array("firstBatch").ok())
                .and_then(|b| b.first())
                .and_then(Bson::as_document)
                .cloned()
                .unwrap_or_default();
            Ok(AdminReply::Validation(admin::validation(&info)))
        }
        AdminOp::SetValidation {
            validator,
            level,
            action,
        } => {
            run(admin::coll_mod(collection, validator, &level, &action)).await?;
            Ok(AdminReply::Done)
        }
    }
}

async fn count(s: &Shared, q: Find) -> Result<u64, UiError> {
    let coll = s
        .client
        .database(&q.database)
        .collection::<Document>(&q.collection);
    let o = &q.options;
    let mut count = coll
        .count_documents(q.filter.clone())
        .comment(Bson::String(s.tag.clone()));
    if let Some(t) = o.max_time.or(s.target.query_timeout) {
        count = count.max_time(t);
    }
    if let Some(collation) = o.collation()? {
        count = count.collation(collation);
    }
    if let Some(hint) = o.hint() {
        count = count.hint(hint);
    }
    if o.skip > 0 {
        count = count.skip(o.skip);
    }
    if o.limit > 0 {
        count = count.limit(o.limit);
    }
    count.await.map_err(|e| failed(&e))
}

/// Replaces a document if it's still the same as when it was read. The `_id` can't change.
async fn replace(
    s: &Shared,
    database: &str,
    collection: &str,
    original: &Document,
    mut document: Document,
) -> Result<Written, UiError> {
    let id = original.get("_id").cloned();
    match (document.get("_id"), &id) {
        (Some(new), Some(old)) if new != old => return Err(UiError::new(ID_CHANGED, "")),
        (None, Some(old)) => {
            // Without an `_id` in the text the previous one is kept, at the start as always.
            let mut with_id = doc! { "_id": old.clone() };
            with_id.extend(document);
            document = with_id;
        }
        _ => {}
    }
    let coll = s
        .client
        .database(database)
        .collection::<Document>(collection);
    match coll.replace_one(original.clone(), document).await {
        Ok(r) if r.matched_count == 1 => Ok(Written::Replaced),
        Ok(_) => Err(UiError::new(DOC_CHANGED, "")),
        Err(e) => Err(failed(&e)),
    }
}

/// `None` if the options leave the page empty (past the user's limit).
async fn cursor(s: &Shared, source: Source) -> Result<Option<mongodb::Cursor<Document>>, UiError> {
    let timeout = s.target.query_timeout;
    let found = match source {
        Source::Find(q) => {
            let q = *q;
            let o = &q.options;
            let remaining = o.remaining(q.skip);
            if remaining == Some(0) {
                return Ok(None);
            }
            let coll = s
                .client
                .database(&q.database)
                .collection::<Document>(&q.collection);
            let mut find = coll
                .find(q.filter.clone())
                .comment(Bson::String(s.tag.clone()));
            if !q.projection.is_empty() {
                find = find.projection(q.projection.clone());
            }
            if !q.sort.is_empty() {
                find = find.sort(q.sort.clone());
            }
            let skip = o.skip + q.skip;
            if skip > 0 {
                find = find.skip(skip);
            }
            let page = (q.limit > 0).then(|| q.limit as u64 + 1);
            let limit = match (page, remaining) {
                (Some(p), Some(r)) => Some(p.min(r)),
                (p, r) => p.or(r),
            };
            if let Some(limit) = limit {
                find = find.limit(i64::try_from(limit).unwrap_or(i64::MAX));
            }
            if let Some(t) = o.max_time.or(timeout) {
                find = find.max_time(t);
            }
            if let Some(collation) = o.collation()? {
                find = find.collation(collation);
            }
            if let Some(hint) = o.hint() {
                find = find.hint(hint);
            }
            find.await
        }
        Source::Aggregate {
            database,
            collection,
            mut pipeline,
            skip,
            limit,
        } => {
            if skip > 0 {
                pipeline.push(doc! { "$skip": i64::try_from(skip).unwrap_or(i64::MAX) });
            }
            if limit > 0 {
                pipeline.push(doc! { "$limit": i64::try_from(limit + 1).unwrap_or(i64::MAX) });
            }
            let coll = s
                .client
                .database(&database)
                .collection::<Document>(&collection);
            let mut aggregate = coll
                .aggregate(pipeline)
                .comment(Bson::String(s.tag.clone()));
            if let Some(t) = timeout {
                aggregate = aggregate.max_time(t);
            }
            aggregate.await
        }
    };
    found.map(Some).map_err(|e| failed(&e))
}

async fn page(s: &Shared, source: Source) -> Result<Page, UiError> {
    let limit = match &source {
        Source::Find(q) => q.limit,
        Source::Aggregate {
            pipeline, limit, ..
        } => {
            if s.target.read_only && safety::pipeline_writes(pipeline) {
                return Err(UiError::new(READ_ONLY, "$out / $merge"));
            }
            *limit
        }
    };
    let started = Instant::now();
    let mut docs = Vec::new();
    if let Some(mut cursor) = cursor(s, source).await? {
        while let Some(doc) = cursor.try_next().await.map_err(|e| failed(&e))? {
            docs.push(doc);
            if limit > 0 && docs.len() > limit {
                break;
            }
        }
    }
    let more = limit > 0 && docs.len() > limit;
    if limit > 0 {
        docs.truncate(limit);
    }
    let elapsed = started.elapsed();
    tokio::task::spawn_blocking(move || Page::new(docs, more, elapsed))
        .await
        .map_err(|e| UiError::new(COMMAND_FAILED, e))
}

/// Exports to JSON with one document per line inside an array. It's written to a temporary file
/// next to the target, which is only renamed when it finishes well.
async fn export(
    s: &Shared,
    tab: u64,
    run: u64,
    source: Source,
    path: &std::path::Path,
) -> Result<u64, UiError> {
    let fail = |e: &dyn std::fmt::Display| UiError::new(EXPORT_FAILED, e.to_string());
    if let Source::Aggregate { pipeline, .. } = &source
        && s.target.read_only
        && safety::pipeline_writes(pipeline)
    {
        return Err(UiError::new(READ_ONLY, "$out / $merge"));
    }
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .to_owned();
    let file = tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(dir))
        .await
        .map_err(|e| fail(&e))?
        .map_err(|e| fail(&e))?;
    let (tx, mut rx) = mpsc::channel::<Vec<String>>(4);
    let target = path.to_owned();
    let writer = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let mut out = std::io::BufWriter::new(file.as_file().try_clone()?);
        out.write_all(b"[")?;
        let mut first = true;
        while let Some(batch) = rx.blocking_recv() {
            for line in batch {
                out.write_all(if first { b"\n" } else { b",\n" })?;
                out.write_all(line.as_bytes())?;
                first = false;
            }
        }
        out.write_all(if first { b"]\n" } else { b"\n]\n" })?;
        out.flush()?;
        drop(out);
        file.persist(&target).map_err(|e| e.error)?;
        Ok(())
    });
    let mut cursor = cursor(s, source.without_limits()).await?;
    let mut total = 0u64;
    let mut batch = Vec::with_capacity(1000);
    let mut last_report = Instant::now();
    while let Some(doc) = match &mut cursor {
        Some(c) => c.try_next().await.map_err(|e| failed(&e))?,
        None => None,
    } {
        batch.push(docs::compact(&doc));
        total += 1;
        if batch.len() == 1000 {
            if tx.send(std::mem::take(&mut batch)).await.is_err() {
                break;
            }
            if last_report.elapsed() > Duration::from_millis(200) {
                last_report = Instant::now();
                let event = MongoEvt::Exporting {
                    tab,
                    run,
                    docs: total,
                };
                let _ = s.emitter.send(s.id, event).await;
            }
        }
    }
    if !batch.is_empty() {
        let _ = tx.send(batch).await;
    }
    drop(tx);
    writer.await.map_err(|e| fail(&e))?.map_err(|e| fail(&e))?;
    Ok(total)
}

async fn load(s: &Shared, node: &NodeRef) -> Result<Vec<Item>, UiError> {
    let fail = |e: &mongodb::error::Error| conn::error(LOAD_FAILED, e);
    match node {
        NodeRef::Databases => {
            let home = (!s.target.database.is_empty())
                .then(|| s.target.database.clone())
                .or_else(|| s.target.url_database());
            let mut items: Vec<Item> = match s.client.list_databases().await {
                Ok(list) => list
                    .into_iter()
                    .map(|d| database_item(d.name, Some(d.size_on_disk)))
                    .collect(),
                // Without permission to see the list: the profile's, if there is one.
                Err(e) => match &home {
                    Some(home) => vec![database_item(home.clone(), None)],
                    None => return Err(fail(&e)),
                },
            };
            if let Some(home) = home
                && !items.iter().any(|i| i.name == home)
            {
                items.push(database_item(home, None));
            }
            items.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(items)
        }
        NodeRef::Database(database) => {
            let db = s.client.database(database);
            let specs: Vec<_> = db
                .list_collections()
                .await
                .map_err(|e| fail(&e))?
                .try_collect()
                .await
                .map_err(|e| fail(&e))?;
            // The estimated counts come at the same time: they read metadata, not documents.
            let counts = futures_util::future::join_all(specs.iter().map(|spec| {
                let coll = db.collection::<Document>(&spec.name);
                let view = matches!(spec.collection_type, CollectionType::View);
                async move {
                    if view {
                        None
                    } else {
                        coll.estimated_document_count().await.ok()
                    }
                }
            }))
            .await;
            let mut items: Vec<Item> = specs
                .into_iter()
                .zip(counts)
                .map(|(spec, count)| {
                    let kind = match spec.collection_type {
                        CollectionType::View => ItemKind::View,
                        CollectionType::Timeseries => ItemKind::TimeSeries,
                        _ => ItemKind::Collection,
                    };
                    Item {
                        detail: count.map(|c| c.to_string()).unwrap_or_default(),
                        kind,
                        node: Some(NodeRef::Collection {
                            database: database.clone(),
                            name: spec.name.clone(),
                        }),
                        name: spec.name,
                    }
                })
                .collect();
            items.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(items)
        }
        NodeRef::Collection { database, name } => {
            let coll = s.client.database(database).collection::<Document>(name);
            let indexes: Vec<_> = match coll.list_indexes().await {
                Ok(cursor) => cursor.try_collect().await.map_err(|e| fail(&e))?,
                // Views have no indexes (CommandNotSupportedOnView).
                Err(e) if is_code(&e, 166) => Vec::new(),
                Err(e) => return Err(fail(&e)),
            };
            Ok(indexes
                .into_iter()
                .map(|index| {
                    let keys = docs::compact(&index.keys);
                    let options = index.options.unwrap_or_default();
                    let unique = if options.unique == Some(true) {
                        " · unique"
                    } else {
                        ""
                    };
                    Item {
                        name: options.name.unwrap_or_else(|| keys.clone()),
                        kind: ItemKind::Index,
                        detail: format!("{keys}{unique}"),
                        node: None,
                    }
                })
                .collect())
        }
    }
}

fn is_code(e: &mongodb::error::Error, code: i32) -> bool {
    matches!(e.kind.as_ref(), mongodb::error::ErrorKind::Command(c) if c.code == code)
}

fn database_item(name: String, bytes: Option<u64>) -> Item {
    Item {
        detail: bytes.map(size).unwrap_or_default(),
        kind: ItemKind::Database,
        node: Some(NodeRef::Database(name.clone())),
        name,
    }
}

/// `1.5 MB`: the size shown next to a database. The view puts the decimal
/// comma according to the language.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(10 * 1024 * 1024), "10.0 MB");
    }

    #[test]
    fn exports_without_limits() {
        let source = Source::Find(Box::new(Find {
            skip: 200,
            limit: 100,
            ..Find::default()
        }));
        let Source::Find(find) = source.without_limits() else {
            unreachable!()
        };
        assert_eq!((find.skip, find.limit), (0, 0));
    }
}
