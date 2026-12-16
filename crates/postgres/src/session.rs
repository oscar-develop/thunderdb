//! A profile's session: receives commands from the interface and returns events.
//!
//! The explorer uses a connection pool per database (`deadpool`); each query
//! tab, a connection of its own in its own task. That way a slow query doesn't hold back the tree.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use deadpool_postgres::{Object, Pool};
use thunderdb_core::link::{Slots, UiLink, Waker, WorkerLink, link};
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Text, UiError};
use tokio::runtime::Handle;
use tokio::sync::{OnceCell, mpsc};
use tokio_util::sync::CancellationToken;

use crate::catalog::{self, Loaded, NodeRef};
use crate::complete::Catalog;
use crate::conn::{ServerInfo, Target, connect_error, db_error, pool_error};
use crate::ddl::{self, DdlRef};
use crate::edit::{self, TableMeta};
use crate::export::{Format, decode_bytea};
use crate::query::{self, Statement, TabCmd, TabEvent};

#[derive(Debug)]
pub enum PgCmd {
    /// Connects, or reconnects from scratch.
    Connect,
    /// Stops trying to connect.
    StopConnecting,
    /// Reads what's inside an explorer node.
    Load {
        ticket: u64,
        node: NodeRef,
    },
    /// Summary of a database's schema, for autocomplete.
    Catalog(String),
    OpenTab {
        tab: u64,
        database: String,
    },
    /// Switches a tab's database.
    UseDatabase {
        tab: u64,
        database: String,
    },
    CloseTab(u64),
    Run {
        tab: u64,
        run: u64,
        statements: Vec<Statement>,
        manual: bool,
    },
    /// Next rows of the paused result.
    More {
        tab: u64,
        run: u64,
    },
    Export {
        tab: u64,
        run: u64,
        sql: String,
        path: PathBuf,
        format: Format,
    },
    /// Data changes to a table, in a transaction.
    Apply {
        tab: u64,
        run: u64,
        statements: Vec<String>,
    },
    Cancel(u64),
    /// Prepares a value for the viewer: JSON formatting, hex… off the interface.
    Inspect {
        ticket: u64,
        value: Inspect,
    },
    /// Columns and key of a table, to view and edit its data.
    Meta {
        ticket: u64,
        database: String,
        oid: u32,
    },
    /// DDL of an explorer object.
    Ddl {
        ticket: u64,
        object: DdlRef,
    },
}

#[derive(Debug)]
pub enum Inspect {
    Text {
        text: String,
        bytea: bool,
    },
    /// Big value saved in a temporary file.
    File {
        path: PathBuf,
        bytea: bool,
    },
}

#[derive(Debug)]
pub enum PgEvt {
    Connected(ServerInfo),
    Failed(UiError),
    Loaded {
        ticket: u64,
        result: Result<Loaded, UiError>,
    },
    Catalog {
        database: String,
        result: Result<Arc<Catalog>, UiError>,
    },
    Tab {
        tab: u64,
        event: TabEvent,
    },
    Inspected {
        ticket: u64,
        result: Result<Arc<ValueDoc>, UiError>,
    },
    Meta {
        ticket: u64,
        result: Result<TableMeta, UiError>,
    },
    Ddl {
        ticket: u64,
        result: Result<String, UiError>,
    },
}

pub const LOAD_FAILED: Text = Text::new(
    "No se ha podido leer",
    "No s'ha pogut llegir",
    "Could not read",
);
pub const VALUE_FAILED: Text = Text::new(
    "No se ha podido abrir el valor",
    "No s'ha pogut obrir el valor",
    "Could not open the value",
);

/// Starts the session and asks for the first connection. Dropping the link closes everything.
pub fn start(runtime: &Handle, target: Target, waker: Waker) -> UiLink<PgCmd, PgEvt> {
    let (ui, worker) = link(64, waker);
    ui.send(PgCmd::Connect);
    runtime.spawn(run(worker, target));
    ui
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Connect,
}

/// The explorer's connections, one pool per database, created when used.
#[derive(Clone)]
struct Pools {
    target: Target,
    map: Arc<Mutex<HashMap<String, Arc<OnceCell<Pool>>>>>,
}

impl Pools {
    async fn client(&self, database: &str) -> Result<Object, UiError> {
        // The lock only lasts as long as the lookup: never while waiting on the network.
        let cell = {
            let mut map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(map.entry(database.to_owned()).or_default())
        };
        let pool = cell.get_or_try_init(|| self.target.pool(database)).await?;
        pool.get().await.map_err(|e| pool_error(&e))
    }

    fn clear(&self) {
        self.map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

async fn run(mut worker: WorkerLink<PgCmd, PgEvt>, target: Target) {
    let emitter = worker.emitter();
    let pools = Pools {
        target: target.clone(),
        map: Arc::default(),
    };
    let home = target.database().to_owned();
    let mut slots = Slots::default();
    // Cancels whatever is still running when the session closes.
    let alive = CancellationToken::new();
    let _guard = alive.clone().drop_guard();
    let mut tabs: HashMap<u64, mpsc::UnboundedSender<TabCmd>> = HashMap::new();

    while let Some(request) = worker.recv().await {
        let id = request.id;
        match request.cmd {
            PgCmd::Connect => {
                pools.clear();
                let token = slots.begin(Slot::Connect);
                let (pools, emitter, home) = (pools.clone(), emitter.clone(), home.clone());
                spawn(&alive, async move {
                    let connected = async {
                        let client = pools.client(&home).await?;
                        pools.target.identify(&client).await
                    };
                    let event = tokio::select! {
                        result = connected => match result {
                            Ok(info) => PgEvt::Connected(info),
                            Err(e) => PgEvt::Failed(e),
                        },
                        () = token.cancelled() => PgEvt::Failed(UiError::new(
                            crate::conn::CONNECT_FAILED,
                            "",
                        )),
                    };
                    let _ = emitter.send(id, event).await;
                });
            }
            PgCmd::StopConnecting => slots.cancel(&Slot::Connect),
            PgCmd::Load { ticket, node } => {
                let database = node.database().unwrap_or(&home).to_owned();
                let (pools, emitter) = (pools.clone(), emitter.clone());
                spawn(&alive, async move {
                    let result = match pools.client(&database).await {
                        Ok(client) => catalog::load(&client, &node)
                            .await
                            .map_err(|e| query_error(LOAD_FAILED, &e)),
                        Err(e) => Err(e),
                    };
                    let _ = emitter.send(id, PgEvt::Loaded { ticket, result }).await;
                });
            }
            PgCmd::Catalog(database) => {
                let (pools, emitter) = (pools.clone(), emitter.clone());
                spawn(&alive, async move {
                    let result = match pools.client(&database).await {
                        Ok(client) => catalog::catalog(&client)
                            .await
                            .map_err(|e| query_error(LOAD_FAILED, &e)),
                        Err(e) => Err(e),
                    };
                    let _ = emitter.send(id, PgEvt::Catalog { database, result }).await;
                });
            }
            PgCmd::OpenTab { tab, database } => {
                let (tx, rx) = mpsc::unbounded_channel();
                tabs.insert(tab, tx);
                // Outside `alive`: when closing, the tab must be able to cancel its query.
                tokio::spawn(query::run(
                    tab,
                    target.clone(),
                    database,
                    emitter.clone(),
                    id,
                    rx,
                ));
            }
            PgCmd::UseDatabase { tab, database } => send(&tabs, tab, TabCmd::Connect(database)),
            PgCmd::CloseTab(tab) => {
                // The task ends by itself when it sees the channel closed, and cancels whatever it had.
                tabs.remove(&tab);
            }
            PgCmd::Run {
                tab,
                run,
                statements,
                manual,
            } => send(
                &tabs,
                tab,
                TabCmd::Run {
                    run,
                    statements,
                    manual,
                },
            ),
            PgCmd::More { tab, run } => send(&tabs, tab, TabCmd::More { run }),
            PgCmd::Export {
                tab,
                run,
                sql,
                path,
                format,
            } => send(
                &tabs,
                tab,
                TabCmd::Export {
                    run,
                    sql,
                    path,
                    format,
                },
            ),
            PgCmd::Apply {
                tab,
                run,
                statements,
            } => send(&tabs, tab, TabCmd::Apply { run, statements }),
            PgCmd::Cancel(tab) => send(&tabs, tab, TabCmd::Cancel),
            PgCmd::Inspect { ticket, value } => {
                let emitter = emitter.clone();
                spawn(&alive, async move {
                    let result = tokio::task::spawn_blocking(move || inspect(value))
                        .await
                        .unwrap_or_else(|e| Err(UiError::new(VALUE_FAILED, e)));
                    let _ = emitter.send(id, PgEvt::Inspected { ticket, result }).await;
                });
            }
            PgCmd::Meta {
                ticket,
                database,
                oid,
            } => {
                let (pools, emitter) = (pools.clone(), emitter.clone());
                spawn(&alive, async move {
                    let result = match pools.client(&database).await {
                        Ok(client) => edit::meta(&client, oid)
                            .await
                            .map_err(|e| query_error(LOAD_FAILED, &e)),
                        Err(e) => Err(e),
                    };
                    let _ = emitter.send(id, PgEvt::Meta { ticket, result }).await;
                });
            }
            PgCmd::Ddl { ticket, object } => {
                let (pools, emitter) = (pools.clone(), emitter.clone());
                spawn(&alive, async move {
                    let result = match pools.client(&object.database).await {
                        Ok(client) => ddl::ddl(&client, object.oid, object.kind)
                            .await
                            .map_err(|e| query_error(LOAD_FAILED, &e)),
                        Err(e) => Err(e),
                    };
                    let _ = emitter.send(id, PgEvt::Ddl { ticket, result }).await;
                });
            }
        }
    }
}

fn send(tabs: &HashMap<u64, mpsc::UnboundedSender<TabCmd>>, tab: u64, cmd: TabCmd) {
    if let Some(tx) = tabs.get(&tab)
        && tx.send(cmd).is_err()
    {
        log::warn!("tab {tab} no longer exists");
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

/// Document for the viewer. A `bytea` (`\x…`) is turned into its bytes.
fn inspect(value: Inspect) -> Result<Arc<ValueDoc>, UiError> {
    let (text, bytea) = match value {
        Inspect::Text { text, bytea } => (text, bytea),
        Inspect::File { path, bytea } => (
            std::fs::read_to_string(&path).map_err(|e| UiError::new(VALUE_FAILED, e))?,
            bytea,
        ),
    };
    let bytes: Arc<[u8]> = match bytea.then(|| decode_bytea(&text)).flatten() {
        Some(bytes) => bytes.into(),
        None => text.into_bytes().into(),
    };
    Ok(Arc::new(ValueDoc::new(bytes)))
}

/// Network errors are explained as such; server ones, with their detail.
fn query_error(title: Text, e: &tokio_postgres::Error) -> UiError {
    if e.as_db_error().is_some() {
        db_error(title, e)
    } else {
        connect_error(e)
    }
}
