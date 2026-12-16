//! Query tab: a fixed connection that runs the user's SQL.
//!
//! The connection belongs to this tab only, so whatever the user changes in the session (`SET`,
//! temporary tables, an open transaction) is still there for the next query. Each tab
//! runs in its own task: a slow query holds back neither the explorer nor the other tabs.
//!
//! Read queries (`SELECT`, `VALUES`, `WITH` without writes) are read with a server-side
//! cursor, `row_limit` rows at a time: what hasn't been asked for doesn't travel. If the
//! last statement has more rows, the cursor stays open ("paused") until more is asked for,
//! something else runs or the profile's time runs out. Without a user transaction, the cursor
//! runs in a transaction of its own that is committed when it's closed.

use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::TryStreamExt;
use thunderdb_core::link::{Closed, Emitter, RequestId};
use thunderdb_core::{Text, UiError};
use tokio::sync::mpsc;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, SimpleQueryMessage};

use crate::analyze;
use crate::conn::{QUERY_FAILED, Target, connect_error, db_error};
use crate::explain::{self, Plan};
use crate::export::{self, ColumnInfo, Exporter, Format};
use crate::session::PgEvt;
use crate::sql::char_to_byte;

/// Above this, a cell is stored cut and the whole value goes to a temporary file.
pub const CELL_LIMIT: usize = 64 * 1024;
/// Rows per batch sent to the interface.
const BATCH: usize = 1_000;
/// Not even small batches wait longer than this.
const BATCH_AGE: Duration = Duration::from_millis(50);
/// Rows fetched at a time when exporting.
const EXPORT_FETCH: usize = 5_000;
const CURSOR: &str = "thunderdb_cursor";
const DECLARE: &str = "DECLARE thunderdb_cursor NO SCROLL CURSOR FOR ";

pub const CANCELLED: Text = Text::new(
    "Consulta cancelada",
    "Consulta cancel·lada",
    "Query cancelled",
);
pub const TIMED_OUT: Text = Text::new(
    "La consulta ha superado el tiempo máximo",
    "La consulta ha superat el temps màxim",
    "The query timed out",
);
pub const CONNECTION_LOST: Text = Text::new(
    "Se ha perdido la conexión durante la consulta",
    "S'ha perdut la connexió durant la consulta",
    "The connection was lost during the query",
);
pub const EXPORT_FAILED: Text = Text::new(
    "No se ha podido exportar",
    "No s'ha pogut exportar",
    "Could not export",
);
pub const NOT_EXPORTABLE: Text = Text::new(
    "Solo se pueden exportar consultas de lectura (SELECT, VALUES, WITH)",
    "Només es poden exportar consultes de lectura (SELECT, VALUES, WITH)",
    "Only read queries can be exported (SELECT, VALUES, WITH)",
);
pub const APPLY_FAILED: Text = Text::new(
    "No se ha aplicado ningún cambio",
    "No s'ha aplicat cap canvi",
    "No changes were applied",
);
pub const ROW_CHANGED: Text = Text::new(
    "Una fila ha cambiado o ya no existe: no se ha aplicado ningún cambio",
    "Una fila ha canviat o ja no existeix: no s'ha aplicat cap canvi",
    "A row has changed or no longer exists: no changes were applied",
);

/// A statement to run and where it is in the editor, to place its errors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
    /// Position in the editor of the first byte the user wrote.
    pub offset: usize,
    /// Bytes added in front by the interface (`EXPLAIN …`), which aren't in the editor.
    pub prefix: usize,
    /// It's an `EXPLAIN (FORMAT JSON)`: besides the rows, the plan is returned.
    pub explain: bool,
}

impl Statement {
    pub fn new(sql: impl Into<String>, offset: usize) -> Self {
        Self {
            sql: sql.into(),
            offset,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub enum TabCmd {
    /// Connects (or switches) to a database.
    Connect(String),
    Run {
        run: u64,
        statements: Vec<Statement>,
        /// Manual mode: if there's no open transaction, one is opened before running.
        manual: bool,
    },
    /// Next rows of the paused result.
    More {
        run: u64,
    },
    /// Runs a read query again and saves all its rows to a file.
    Export {
        run: u64,
        sql: String,
        path: PathBuf,
        format: Format,
    },
    /// Data changes: all in one transaction, and each must affect exactly one row.
    Apply {
        run: u64,
        statements: Vec<String>,
    },
    Cancel,
}

pub type Cells = Box<[Option<Box<str>>]>;

/// Value that didn't fit in the cell: it's whole in a temporary file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigCell {
    pub row: usize,
    pub column: usize,
    pub path: PathBuf,
}

/// State of the session's transaction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TxState {
    #[default]
    Idle,
    Open,
    /// A statement failed: it can only be rolled back.
    Failed,
}

#[derive(Debug)]
pub enum TabEvent {
    Connecting(String),
    Connected(String),
    Failed(UiError),
    /// The connection dropped and another was opened: whatever was in the session is lost.
    Reconnected,
    Columns {
        run: u64,
        statement: usize,
        columns: Vec<ColumnInfo>,
    },
    Rows {
        run: u64,
        statement: usize,
        rows: Vec<Cells>,
        big: Vec<BigCell>,
    },
    /// End of a statement (or of a stretch, if it stays paused).
    Done {
        run: u64,
        statement: usize,
        /// Rows returned or affected. `None` if there are rows left to read.
        count: Option<u64>,
        /// Rows stored so far.
        kept: usize,
        /// There are more rows: they can be asked for with `More`.
        more: bool,
        elapsed: Duration,
    },
    Plan {
        run: u64,
        statement: usize,
        plan: Arc<Plan>,
    },
    Error {
        run: u64,
        statement: usize,
        error: UiError,
    },
    /// End of the run, whether it went well or not.
    Finished {
        run: u64,
        elapsed: Duration,
    },
    /// The paused result was closed: no more rows can be asked for.
    Unpaused {
        run: u64,
    },
    Tx(TxState),
    Exporting {
        run: u64,
        rows: u64,
    },
    Exported {
        run: u64,
        path: PathBuf,
        result: Result<u64, UiError>,
    },
    /// Result of `Apply`: rows changed in total.
    Applied {
        run: u64,
        result: Result<u64, UiError>,
    },
}

struct Paused {
    run: u64,
    statement: usize,
    /// The transaction is ours: it's committed when the cursor closes.
    own_tx: bool,
    kept: usize,
    deadline: Instant,
}

struct Tab {
    id: u64,
    target: Target,
    emitter: Emitter<PgEvt>,
    request: RequestId,
    database: String,
    client: Option<Client>,
    tx: TxState,
    /// `false` if any statement may have changed the transaction since the last query.
    tx_known: bool,
    paused: Option<Paused>,
    /// Folder for big values; deleted when the tab closes.
    spill: Option<tempfile::TempDir>,
}

type Commands = mpsc::UnboundedReceiver<TabCmd>;

pub async fn run(
    id: u64,
    target: Target,
    database: String,
    emitter: Emitter<PgEvt>,
    request: RequestId,
    mut commands: Commands,
) {
    let spill = tempfile::Builder::new()
        .prefix("thunderdb-")
        .tempdir()
        .inspect_err(|e| log::warn!("no temporary folder for big values: {e}"))
        .ok();
    let mut tab = Tab {
        id,
        target,
        emitter,
        request,
        database,
        client: None,
        tx: TxState::Idle,
        tx_known: true,
        paused: None,
        spill,
    };
    if tab.connect(false).await.is_err() {
        return;
    }
    loop {
        let cmd = match tab.paused.as_ref().map(|p| p.deadline) {
            Some(deadline) => tokio::select! {
                cmd = commands.recv() => cmd,
                () = tokio::time::sleep_until(deadline.into()) => {
                    if tab.unpause().await.is_err() {
                        return;
                    }
                    continue;
                }
            },
            None => commands.recv().await,
        };
        let Some(cmd) = cmd else { return };
        let sent = match cmd {
            TabCmd::Connect(database) => tab.switch(database).await,
            TabCmd::Run {
                run,
                statements,
                manual,
            } => tab.run(run, statements, manual, &mut commands).await,
            TabCmd::More { run } => tab.more(run, &mut commands).await,
            TabCmd::Export {
                run,
                sql,
                path,
                format,
            } => tab.export(run, &sql, path, format, &mut commands).await,
            TabCmd::Apply { run, statements } => tab.apply(run, statements, &mut commands).await,
            TabCmd::Cancel => Ok(()),
        };
        if sent.is_err() {
            return;
        }
    }
}

/// A guarded step: if it's cancelled or the time runs out, the server is asked to stop.
struct Guard<'a> {
    client: &'a Client,
    deadline: Option<Instant>,
    /// Why it stopped, if it stopped.
    stopped: Option<Text>,
}

impl<'a> Guard<'a> {
    fn new(client: &'a Client, target: &Target) -> Self {
        Self {
            client,
            deadline: target.query_timeout.map(|t| Instant::now() + t),
            stopped: None,
        }
    }
}

impl Tab {
    async fn emit(&self, event: TabEvent) -> Result<(), Closed> {
        let event = PgEvt::Tab {
            tab: self.id,
            event,
        };
        self.emitter.send(self.request, event).await
    }

    async fn connect(&mut self, again: bool) -> Result<(), Closed> {
        self.emit(TabEvent::Connecting(self.database.clone()))
            .await?;
        match self.target.connect(&self.database).await {
            Ok(client) => {
                self.client = Some(client);
                self.emit(if again {
                    TabEvent::Reconnected
                } else {
                    TabEvent::Connected(self.database.clone())
                })
                .await
            }
            Err(e) => self.emit(TabEvent::Failed(e)).await,
        }
    }

    /// Switches database: the previous connection is closed with whatever it had.
    async fn switch(&mut self, database: String) -> Result<(), Closed> {
        if let Some(paused) = self.paused.take() {
            self.emit(TabEvent::Unpaused { run: paused.run }).await?;
        }
        self.database = database;
        self.client = None;
        self.tx = TxState::Idle;
        self.tx_known = true;
        self.emit(TabEvent::Tx(TxState::Idle)).await?;
        self.connect(false).await
    }

    /// Takes the client out for use, reopening the connection first if it dropped: that way
    /// nothing that may have run is ever repeated.
    async fn take_client(&mut self) -> Result<Option<Client>, Closed> {
        if self.client.as_ref().is_none_or(Client::is_closed) {
            let again = self.client.is_some();
            self.client = None;
            if let Some(paused) = self.paused.take() {
                self.emit(TabEvent::Unpaused { run: paused.run }).await?;
            }
            if self.tx != TxState::Idle {
                self.tx = TxState::Idle;
                self.emit(TabEvent::Tx(TxState::Idle)).await?;
            }
            self.tx_known = true;
            self.connect(again).await?;
        }
        Ok(self.client.take())
    }

    fn give_back(&mut self, client: Client) {
        if !client.is_closed() {
            self.client = Some(client);
        }
    }

    /// Waits for `work` while attending to Cancel, the time limit and the tab closing.
    async fn guarded<T>(
        &self,
        guard: &mut Guard<'_>,
        commands: &mut Commands,
        work: impl Future<Output = T>,
    ) -> Result<T, Closed> {
        let mut work = pin!(work);
        loop {
            let wait = if guard.stopped.is_none() {
                guard.deadline
            } else {
                None
            };
            let timeout = async move {
                match wait {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                result = &mut work => return Ok(result),
                cmd = commands.recv(), if guard.stopped.is_none() => {
                    match cmd {
                        Some(TabCmd::Cancel) => {
                            guard.stopped = Some(CANCELLED);
                            self.cancel(guard.client).await;
                        }
                        // The tab was closed: cancel and leave.
                        None => {
                            self.cancel(guard.client).await;
                            return Err(Closed);
                        }
                        Some(other) => log::warn!("command ignored during a query: {other:?}"),
                    }
                }
                () = timeout => {
                    guard.stopped = Some(TIMED_OUT);
                    self.cancel(guard.client).await;
                }
            }
        }
    }

    async fn cancel(&self, client: &Client) {
        if let Err(e) = self.target.cancel(&client.cancel_token()).await {
            log::warn!("the query could not be cancelled: {}", e.detail);
        }
    }

    /// Checks whether there's an open transaction. Inside one, the statement time is no longer
    /// the start of the transaction; if the transaction failed, the query errors.
    async fn refresh_tx(&mut self, client: &Client) {
        let probe = "SELECT statement_timestamp() <> transaction_timestamp()";
        self.tx = match client.simple_query(probe).await {
            Ok(messages) => {
                let open = messages.iter().any(|m| match m {
                    SimpleQueryMessage::Row(row) => row.get(0) == Some("t"),
                    _ => false,
                });
                if open { TxState::Open } else { TxState::Idle }
            }
            Err(e) if e.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) => TxState::Failed,
            Err(_) => TxState::Idle,
        };
        self.tx_known = true;
    }

    /// State at the end: with the cursor paused in a transaction of our own, for the user there's
    /// no transaction.
    async fn report_tx(&mut self, client: &Client) -> Result<(), Closed> {
        if self.paused.as_ref().is_some_and(|p| p.own_tx) {
            self.tx = TxState::Idle;
            self.tx_known = true;
        } else {
            self.refresh_tx(client).await;
        }
        self.emit(TabEvent::Tx(self.tx)).await
    }

    /// Closes the paused result, if there is one.
    async fn unpause(&mut self) -> Result<(), Closed> {
        let Some(paused) = self.paused.take() else {
            return Ok(());
        };
        if let Some(client) = &self.client {
            close_cursor(client, paused.own_tx).await;
        }
        if paused.own_tx {
            self.tx = TxState::Idle;
        }
        self.emit(TabEvent::Unpaused { run: paused.run }).await
    }

    async fn run(
        &mut self,
        run: u64,
        statements: Vec<Statement>,
        manual: bool,
        commands: &mut Commands,
    ) -> Result<(), Closed> {
        let started = Instant::now();
        self.unpause().await?;
        self.clear_spill().await;
        if let Some(client) = self.take_client().await? {
            if manual {
                if !self.tx_known {
                    self.refresh_tx(&client).await;
                }
                if self.tx == TxState::Idle && client.simple_query("BEGIN").await.is_ok() {
                    self.tx = TxState::Open;
                }
            }
            let last = statements.len().saturating_sub(1);
            for (index, statement) in statements.iter().enumerate() {
                let ok = self
                    .statement(&client, run, index, statement, index == last, commands)
                    .await?;
                if !ok {
                    break;
                }
            }
            self.report_tx(&client).await?;
            self.give_back(client);
        }
        let elapsed = started.elapsed();
        self.emit(TabEvent::Finished { run, elapsed }).await
    }

    /// `false` if the following ones must not run.
    async fn statement(
        &mut self,
        client: &Client,
        run: u64,
        index: usize,
        statement: &Statement,
        last: bool,
        commands: &mut Commands,
    ) -> Result<bool, Closed> {
        let started = Instant::now();
        let mut guard = Guard::new(client, &self.target);
        let read = !statement.explain && analyze::is_read_query(&statement.sql);
        if read && !self.tx_known {
            self.refresh_tx(client).await;
        }
        // A cursor can't be opened in a failed transaction: it's sent as is and the
        // server explains the error.
        if read && self.tx != TxState::Failed {
            let step = Step {
                run,
                index,
                statement,
                last,
            };
            return self.read(client, step, &mut guard, commands).await;
        }
        self.tx_known = false;
        let limit = self.target.row_limit;
        let mut plan = statement.explain.then(String::new);
        let work = execute(
            client,
            &statement.sql,
            limit,
            0,
            None,
            plan.as_mut(),
            |event| self.progress(run, index, event),
        );
        let result = self.guarded(&mut guard, commands, work).await?;
        match result? {
            Ok(done) => {
                if let Some(plan) = plan.as_deref().and_then(explain::parse) {
                    self.emit(TabEvent::Plan {
                        run,
                        statement: index,
                        plan: Arc::new(plan),
                    })
                    .await?;
                }
                self.emit(TabEvent::Done {
                    run,
                    statement: index,
                    count: Some(done.count),
                    kept: done.rows.min(limit),
                    more: false,
                    elapsed: started.elapsed(),
                })
                .await?;
                Ok(true)
            }
            Err(e) => {
                let error = self.error(&e, statement, 0, guard.stopped);
                self.emit(TabEvent::Error {
                    run,
                    statement: index,
                    error,
                })
                .await?;
                Ok(false)
            }
        }
    }

    /// Error of a read step: our own transaction is rolled back and it's reported.
    async fn read_failed(
        &mut self,
        client: &Client,
        step: &Step<'_>,
        own_tx: bool,
        failure: (&tokio_postgres::Error, usize, Option<Text>),
    ) -> Result<bool, Closed> {
        if own_tx {
            let _ = client.simple_query("ROLLBACK").await;
        } else {
            self.tx_known = false;
        }
        let (e, extra, stopped) = failure;
        let error = self.error(e, step.statement, extra, stopped);
        self.emit(TabEvent::Error {
            run: step.run,
            statement: step.index,
            error,
        })
        .await?;
        Ok(false)
    }

    /// Read query with a cursor.
    async fn read(
        &mut self,
        client: &Client,
        step: Step<'_>,
        guard: &mut Guard<'_>,
        commands: &mut Commands,
    ) -> Result<bool, Closed> {
        let started = Instant::now();
        let (run, index) = (step.run, step.index);
        let limit = self.target.row_limit;
        let own_tx = self.tx == TxState::Idle;
        // The column types, without running anything.
        let types = self
            .guarded(guard, commands, column_types(client, &step.statement.sql))
            .await?;
        if own_tx && let Err(e) = client.simple_query("BEGIN").await {
            return self.read_failed(client, &step, false, (&e, 0, None)).await;
        }
        let declare = format!("{DECLARE}{}", step.statement.sql);
        let declared = self
            .guarded(guard, commands, client.simple_query(&declare))
            .await?;
        if let Err(e) = declared {
            let failure = (&e, DECLARE.len(), guard.stopped);
            return self.read_failed(client, &step, own_tx, failure).await;
        }
        let fetch = format!("FETCH FORWARD {limit} FROM {CURSOR}");
        let work = execute(client, &fetch, limit, 0, types, None, |event| {
            self.progress(run, index, event)
        });
        let fetched = match self.guarded(guard, commands, work).await?? {
            Ok(done) => done.rows,
            Err(e) => {
                let failure = (&e, 0, guard.stopped);
                return self.read_failed(client, &step, own_tx, failure).await;
            }
        };
        let (count, more) = if fetched < limit {
            close_cursor(client, own_tx).await;
            (Some(fetched as u64), false)
        } else if step.last {
            self.paused = Some(Paused {
                run,
                statement: index,
                own_tx,
                kept: fetched,
                deadline: Instant::now() + self.target.pause_timeout,
            });
            (None, true)
        } else {
            // The missing ones are counted on the server, without fetching them.
            let move_all = format!("MOVE FORWARD ALL FROM {CURSOR}");
            let moved = self
                .guarded(guard, commands, client.simple_query(&move_all))
                .await?;
            let moved = match moved {
                Ok(messages) => command_count(&messages),
                Err(e) => {
                    let failure = (&e, 0, guard.stopped);
                    return self.read_failed(client, &step, own_tx, failure).await;
                }
            };
            close_cursor(client, own_tx).await;
            (Some(fetched as u64 + moved), false)
        };
        self.emit(TabEvent::Done {
            run,
            statement: index,
            count,
            kept: fetched,
            more,
            elapsed: started.elapsed(),
        })
        .await?;
        Ok(true)
    }

    /// Next stretch of the paused result.
    async fn more(&mut self, run: u64, commands: &mut Commands) -> Result<(), Closed> {
        let started = Instant::now();
        let paused = self.paused.take_if(|p| p.run == run);
        match (paused, self.client.take()) {
            (Some(paused), Some(client)) if !client.is_closed() => {
                self.more_rows(&client, paused, commands).await?;
                self.report_tx(&client).await?;
                self.give_back(client);
            }
            (paused, client) => {
                if let Some(client) = client {
                    self.give_back(client);
                }
                if let Some(paused) = paused {
                    self.emit(TabEvent::Unpaused { run: paused.run }).await?;
                }
            }
        }
        let elapsed = started.elapsed();
        self.emit(TabEvent::Finished { run, elapsed }).await
    }

    async fn more_rows(
        &mut self,
        client: &Client,
        paused: Paused,
        commands: &mut Commands,
    ) -> Result<(), Closed> {
        let started = Instant::now();
        let limit = self.target.row_limit;
        let (run, index) = (paused.run, paused.statement);
        let mut guard = Guard::new(client, &self.target);
        let fetch = format!("FETCH FORWARD {limit} FROM {CURSOR}");
        let work = execute(client, &fetch, limit, paused.kept, None, None, |event| {
            self.progress(run, index, event)
        });
        match self.guarded(&mut guard, commands, work).await?? {
            Ok(done) => {
                let kept = paused.kept + done.rows;
                let more = done.rows >= limit;
                if more {
                    self.paused = Some(Paused {
                        kept,
                        deadline: Instant::now() + self.target.pause_timeout,
                        ..paused
                    });
                } else {
                    close_cursor(client, paused.own_tx).await;
                    self.emit(TabEvent::Unpaused { run }).await?;
                }
                self.emit(TabEvent::Done {
                    run,
                    statement: index,
                    count: (!more).then_some(kept as u64),
                    kept,
                    more,
                    elapsed: started.elapsed(),
                })
                .await
            }
            Err(e) => {
                if paused.own_tx {
                    let _ = client.simple_query("ROLLBACK").await;
                }
                self.emit(TabEvent::Unpaused { run }).await?;
                let error = self.error(&e, &Statement::default(), 0, guard.stopped);
                self.emit(TabEvent::Error {
                    run,
                    statement: index,
                    error,
                })
                .await
            }
        }
    }

    /// Forwards a query's progress to the interface, storing the big values first.
    async fn progress(&self, run: u64, statement: usize, event: Progress) -> Result<(), Closed> {
        match event {
            Progress::Columns(columns) => {
                self.emit(TabEvent::Columns {
                    run,
                    statement,
                    columns,
                })
                .await
            }
            Progress::Rows(rows, big) => {
                let big = match &self.spill {
                    Some(dir) if !big.is_empty() => {
                        spill(dir.path().to_owned(), run, statement, big).await
                    }
                    _ => Vec::new(),
                };
                self.emit(TabEvent::Rows {
                    run,
                    statement,
                    rows,
                    big,
                })
                .await
            }
        }
    }

    /// Deletes the big values of the previous result.
    async fn clear_spill(&self) {
        let Some(dir) = &self.spill else { return };
        let dir = dir.path().to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        })
        .await;
    }

    async fn export(
        &mut self,
        run: u64,
        sql: &str,
        path: PathBuf,
        format: Format,
        commands: &mut Commands,
    ) -> Result<(), Closed> {
        let started = Instant::now();
        self.unpause().await?;
        let result = if !analyze::is_read_query(sql) {
            Err(UiError::new(NOT_EXPORTABLE, ""))
        } else {
            match self.take_client().await? {
                Some(client) => {
                    let result = self
                        .export_rows(&client, run, sql, (&path, format), commands)
                        .await?;
                    self.report_tx(&client).await?;
                    self.give_back(client);
                    result
                }
                None => Err(UiError::new(EXPORT_FAILED, "")),
            }
        };
        self.emit(TabEvent::Exported { run, path, result }).await?;
        let elapsed = started.elapsed();
        self.emit(TabEvent::Finished { run, elapsed }).await
    }

    /// Error of an export step.
    fn export_failed(
        &mut self,
        own_tx: bool,
        e: &tokio_postgres::Error,
        stopped: Option<Text>,
    ) -> UiError {
        if !own_tx {
            self.tx_known = false;
        }
        let mut error = self.error(e, &Statement::default(), 0, stopped);
        error.position = None;
        error
    }

    async fn export_rows(
        &mut self,
        client: &Client,
        run: u64,
        sql: &str,
        (path, format): (&Path, Format),
        commands: &mut Commands,
    ) -> Result<Result<u64, UiError>, Closed> {
        let mut guard = Guard::new(client, &self.target);
        if !self.tx_known {
            self.refresh_tx(client).await;
        }
        let own_tx = self.tx == TxState::Idle;
        let types = self
            .guarded(&mut guard, commands, column_types(client, sql))
            .await?;
        if own_tx && let Err(e) = client.simple_query("BEGIN").await {
            return Ok(Err(self.export_failed(false, &e, None)));
        }
        let declared = self
            .guarded(
                &mut guard,
                commands,
                client.simple_query(&format!("{DECLARE}{sql}")),
            )
            .await?;
        if let Err(e) = declared {
            if own_tx {
                let _ = client.simple_query("ROLLBACK").await;
            }
            return Ok(Err(self.export_failed(own_tx, &e, guard.stopped)));
        }
        let (tx, writer) = start_writer(path.to_owned(), format, export::insert_table(sql));
        let fetch = format!("FETCH FORWARD {EXPORT_FETCH} FROM {CURSOR}");
        let mut total = 0u64;
        let mut reported = Instant::now();
        let mut columns_sent = false;
        loop {
            let batch = self
                .guarded(&mut guard, commands, fetch_all(client, &fetch))
                .await?;
            let (columns, rows) = match batch {
                Ok(batch) => batch,
                Err(e) => {
                    drop(tx);
                    let _ = writer.await;
                    if own_tx {
                        let _ = client.simple_query("ROLLBACK").await;
                    }
                    return Ok(Err(self.export_failed(own_tx, &e, guard.stopped)));
                }
            };
            if !columns_sent {
                columns_sent = true;
                let columns = merge_types(&columns, types.clone());
                if tx.send(Chunk::Columns(columns)).await.is_err() {
                    break;
                }
            }
            let n = rows.len();
            total += n as u64;
            if n > 0 && tx.send(Chunk::Rows(rows)).await.is_err() {
                break;
            }
            if reported.elapsed() >= Duration::from_millis(200) {
                reported = Instant::now();
                self.emit(TabEvent::Exporting { run, rows: total }).await?;
            }
            if n < EXPORT_FETCH {
                let _ = tx.send(Chunk::Finish).await;
                break;
            }
        }
        drop(tx);
        close_cursor(client, own_tx).await;
        let written = writer.await.unwrap_or_else(|e| Err(e.to_string()));
        Ok(written.map_err(|detail| UiError::new(EXPORT_FAILED, detail)))
    }

    async fn apply(
        &mut self,
        run: u64,
        statements: Vec<String>,
        commands: &mut Commands,
    ) -> Result<(), Closed> {
        let started = Instant::now();
        self.unpause().await?;
        let result = match self.take_client().await? {
            Some(client) => {
                let result = self.apply_all(&client, &statements, commands).await?;
                self.report_tx(&client).await?;
                self.give_back(client);
                result
            }
            None => Err(UiError::new(APPLY_FAILED, "")),
        };
        self.emit(TabEvent::Applied { run, result }).await?;
        let elapsed = started.elapsed();
        self.emit(TabEvent::Finished { run, elapsed }).await
    }

    async fn apply_all(
        &mut self,
        client: &Client,
        statements: &[String],
        commands: &mut Commands,
    ) -> Result<Result<u64, UiError>, Closed> {
        let mut guard = Guard::new(client, &self.target);
        if let Err(e) = client.simple_query("BEGIN").await {
            return Ok(Err(db_error(APPLY_FAILED, &e)));
        }
        let mut total = 0;
        for (i, sql) in statements.iter().enumerate() {
            let result = self
                .guarded(&mut guard, commands, client.simple_query(sql))
                .await?;
            let failure = match result {
                Ok(messages) if command_count(&messages) == 1 => {
                    total += 1;
                    continue;
                }
                Ok(messages) => UiError::new(
                    ROW_CHANGED,
                    format!("#{}: {} != 1\n\n{sql}", i + 1, command_count(&messages)),
                ),
                Err(e) => {
                    let mut error = self.error(&e, &Statement::default(), 0, guard.stopped);
                    error.title = APPLY_FAILED;
                    error.position = None;
                    error.detail = format!("{}\n\n{sql}", error.detail);
                    error
                }
            };
            let _ = client.simple_query("ROLLBACK").await;
            return Ok(Err(failure));
        }
        match client.simple_query("COMMIT").await {
            Ok(_) => Ok(Ok(total)),
            Err(e) => {
                let _ = client.simple_query("ROLLBACK").await;
                Ok(Err(db_error(APPLY_FAILED, &e)))
            }
        }
    }

    /// Error for display. `extra` is the bytes that were added in front when it was sent.
    fn error(
        &self,
        e: &tokio_postgres::Error,
        statement: &Statement,
        extra: usize,
        stopped: Option<Text>,
    ) -> UiError {
        if let Some(reason) = stopped
            && e.code() == Some(&SqlState::QUERY_CANCELED)
        {
            return UiError::new(reason, "");
        }
        if e.as_db_error().is_none() {
            let mut error = connect_error(e);
            if e.is_closed() {
                error.title = CONNECTION_LOST;
            }
            return error;
        }
        let mut error = db_error(QUERY_FAILED, e);
        // From a character inside what was sent to a byte inside the editor.
        error.position = error.position.and_then(|at| {
            let at = at.checked_sub(extra)?;
            let byte = char_to_byte(&statement.sql, at);
            Some(statement.offset + byte.saturating_sub(statement.prefix))
        });
        error
    }
}

/// What identifies a statement inside a run.
struct Step<'a> {
    run: u64,
    index: usize,
    statement: &'a Statement,
    last: bool,
}

/// Closes the cursor and, if the transaction was ours, commits it.
async fn close_cursor(client: &Client, own_tx: bool) {
    let _ = client.simple_query(&format!("CLOSE {CURSOR}")).await;
    if own_tx && client.simple_query("COMMIT").await.is_err() {
        let _ = client.simple_query("ROLLBACK").await;
    }
}

/// Column types with `prepare`, which parses the statement without running it.
async fn column_types(client: &Client, sql: &str) -> Option<Vec<ColumnInfo>> {
    let prepared = client.prepare(sql).await.ok()?;
    Some(
        prepared
            .columns()
            .iter()
            .map(|c| ColumnInfo::typed(c.name(), c.type_()))
            .collect(),
    )
}

/// Server names with the types from `prepare`, if they match.
fn merge_types(names: &[String], types: Option<Vec<ColumnInfo>>) -> Vec<ColumnInfo> {
    match types {
        Some(types) if types.len() == names.len() => types
            .into_iter()
            .zip(names)
            .map(|(info, name)| ColumnInfo {
                name: name.clone(),
                ..info
            })
            .collect(),
        _ => names.iter().map(|n| ColumnInfo::untyped(n)).collect(),
    }
}

fn command_count(messages: &[SimpleQueryMessage]) -> u64 {
    messages
        .iter()
        .rev()
        .find_map(|m| match m {
            SimpleQueryMessage::CommandComplete(n) => Some(*n),
            _ => None,
        })
        .unwrap_or(0)
}

type RawRows = Vec<Vec<Option<String>>>;

/// A stretch of rows, whole and uncut.
async fn fetch_all(
    client: &Client,
    sql: &str,
) -> Result<(Vec<String>, RawRows), tokio_postgres::Error> {
    let stream = client.simple_query_raw(sql).await?;
    let mut stream = pin!(stream);
    let mut names = Vec::new();
    let mut rows = Vec::new();
    while let Some(message) = stream.try_next().await? {
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                names = columns.iter().map(|c| c.name().to_owned()).collect();
            }
            SimpleQueryMessage::Row(row) => rows.push(
                (0..row.len())
                    .map(|i| row.try_get(i).ok().flatten().map(str::to_owned))
                    .collect(),
            ),
            _ => {}
        }
    }
    Ok((names, rows))
}

enum Chunk {
    Columns(Vec<ColumnInfo>),
    Rows(RawRows),
    Finish,
}

type Writer = tokio::task::JoinHandle<Result<u64, String>>;

/// Writes on a separate thread, to a temporary file next to the target that only takes its place
/// if it finishes well. The channel is bounded: if the disk is slow, reading slows down.
fn start_writer(path: PathBuf, format: Format, table: String) -> (mpsc::Sender<Chunk>, Writer) {
    let (tx, mut rx) = mpsc::channel::<Chunk>(4);
    let handle = tokio::task::spawn_blocking(move || {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        let mut exporter = None;
        while let Some(chunk) = rx.blocking_recv() {
            match chunk {
                Chunk::Columns(columns) => {
                    let handle = file.as_file().try_clone().map_err(|e| e.to_string())?;
                    let out = std::io::BufWriter::with_capacity(256 * 1024, handle);
                    let mut new = Exporter::new(format, out, columns).map_err(|e| e.to_string())?;
                    new.set_table(&table);
                    exporter = Some(new);
                }
                Chunk::Rows(rows) => {
                    let Some(exporter) = exporter.as_mut() else {
                        continue;
                    };
                    for row in &rows {
                        let values: Vec<Option<&str>> = row.iter().map(Option::as_deref).collect();
                        exporter.row(&values).map_err(|e| e.to_string())?;
                    }
                }
                Chunk::Finish => {
                    let rows = match exporter.take() {
                        Some(exporter) => exporter.finish().map_err(|e| e.to_string())?,
                        None => 0,
                    };
                    file.as_file().sync_all().map_err(|e| e.to_string())?;
                    file.persist(&path).map_err(|e| e.to_string())?;
                    return Ok(rows);
                }
            }
        }
        // Cancelled or failed: the temporary file deletes itself.
        Err(String::new())
    });
    (tx, handle)
}

/// Saves the whole values to files.
async fn spill(
    dir: PathBuf,
    run: u64,
    statement: usize,
    big: Vec<(usize, usize, String)>,
) -> Vec<BigCell> {
    tokio::task::spawn_blocking(move || {
        big.into_iter()
            .filter_map(|(row, column, value)| {
                let path = dir.join(format!("{run}-{statement}-{row}-{column}.txt"));
                match std::fs::write(&path, value) {
                    Ok(()) => Some(BigCell { row, column, path }),
                    Err(e) => {
                        log::warn!("a big value could not be saved: {e}");
                        None
                    }
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

enum Progress {
    Columns(Vec<ColumnInfo>),
    /// Rows and the whole values of the cut cells (row, column, value).
    Rows(Vec<Cells>, Vec<(usize, usize, String)>),
}

struct Done {
    count: u64,
    /// Rows received, stored or not.
    rows: usize,
}

/// Runs a statement with the simple protocol: the server sends each value as text, which
/// works for any type. Past the limit rows are still counted, but not stored.
/// `base` is the number of the first row (for a following stretch) and `capture` collects the whole
/// text of the first column (the plan from `EXPLAIN`).
///
/// The outer error is that the interface has gone; the inner one, the server's.
async fn execute<F, Fut>(
    client: &Client,
    sql: &str,
    limit: usize,
    base: usize,
    types: Option<Vec<ColumnInfo>>,
    mut capture: Option<&mut String>,
    mut progress: F,
) -> Result<Result<Done, tokio_postgres::Error>, Closed>
where
    F: FnMut(Progress) -> Fut,
    Fut: Future<Output = Result<(), Closed>>,
{
    let stream = match client.simple_query_raw(sql).await {
        Ok(stream) => stream,
        Err(e) => return Ok(Err(e)),
    };
    let mut stream = pin!(stream);
    let mut types = types;
    let mut batch: Vec<Cells> = Vec::new();
    let mut big = Vec::new();
    let mut since = Instant::now();
    let mut rows = 0usize;
    let mut count = 0;
    loop {
        let message = match stream.try_next().await {
            Ok(Some(message)) => message,
            Ok(None) => break,
            Err(e) => {
                if !batch.is_empty() {
                    progress(Progress::Rows(batch, big)).await?;
                }
                return Ok(Err(e));
            }
        };
        match message {
            SimpleQueryMessage::RowDescription(columns) => {
                let names: Vec<String> = columns.iter().map(|c| c.name().to_owned()).collect();
                progress(Progress::Columns(merge_types(&names, types.take()))).await?;
            }
            SimpleQueryMessage::Row(row) => {
                if let Some(capture) = capture.as_deref_mut()
                    && let Ok(Some(text)) = row.try_get(0)
                {
                    if !capture.is_empty() {
                        capture.push('\n');
                    }
                    capture.push_str(text);
                }
                if rows < limit {
                    batch.push(cells(
                        (0..row.len()).map(|i| row.try_get(i).ok().flatten()),
                        base + rows,
                        &mut big,
                    ));
                }
                rows += 1;
                if !batch.is_empty() && (batch.len() >= BATCH || since.elapsed() >= BATCH_AGE) {
                    progress(Progress::Rows(
                        std::mem::take(&mut batch),
                        std::mem::take(&mut big),
                    ))
                    .await?;
                    since = Instant::now();
                }
            }
            SimpleQueryMessage::CommandComplete(n) => count = n,
            _ => {}
        }
    }
    if !batch.is_empty() {
        progress(Progress::Rows(batch, big)).await?;
    }
    Ok(Ok(Done { count, rows }))
}

/// Cells of a row. Huge values are cut and recorded whole in `big`.
pub fn cells<'a>(
    values: impl Iterator<Item = Option<&'a str>>,
    row: usize,
    big: &mut Vec<(usize, usize, String)>,
) -> Cells {
    values
        .enumerate()
        .map(|(column, value)| {
            let value = value?;
            if value.len() > CELL_LIMIT {
                big.push((row, column, value.to_owned()));
            }
            Some(cut(value))
        })
        .collect()
}

/// Cuts a huge value without splitting a character.
pub fn cut(value: &str) -> Box<str> {
    if value.len() <= CELL_LIMIT {
        return value.into();
    }
    let mut end = CELL_LIMIT;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end]).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_on_char_boundaries() {
        let long = "ñ".repeat(CELL_LIMIT);
        let cut = cut(&long);
        assert!(cut.len() <= CELL_LIMIT + "…".len());
        assert!(cut.ends_with('…'));
        assert_eq!(&*super::cut("corto"), "corto");

        let mut big = Vec::new();
        let row = cells(
            [Some("a"), None, Some(long.as_str())].into_iter(),
            7,
            &mut big,
        );
        assert_eq!(row.len(), 3);
        assert_eq!(row[1], None);
        assert_eq!(big.len(), 1);
        assert_eq!((big[0].0, big[0].1), (7, 2));
    }

    #[test]
    fn server_names_with_prepared_types() {
        use tokio_postgres::types::Type;
        let names = vec!["a".to_owned(), "a".to_owned()];
        let typed = merge_types(
            &names,
            Some(vec![
                ColumnInfo::typed("x", &Type::INT8),
                ColumnInfo::typed("y", &Type::TEXT),
            ]),
        );
        assert_eq!(typed[0].type_name, "int8");
        assert_eq!(typed[1].name, "a");
        let untyped = merge_types(&names, Some(vec![ColumnInfo::typed("x", &Type::INT8)]));
        assert_eq!(untyped[0].type_name, "");
    }
}
