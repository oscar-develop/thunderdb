//! Console: runs commands on its own connection, owned by a single task.

use std::time::{Duration, Instant};

use redis::aio::MultiplexedConnection;
use redis::{Cmd, RedisError, Value};
use thunderdb_core::link::{Closed, Emitter, RequestId};
use thunderdb_core::{Text, UiError};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::command::{self, upper};
use crate::conn::{self, ServerInfo, Target};
use crate::resp;
use crate::safety::{self, ReadCommands, Verdict};
use crate::session::{RedisEvt, Reply, ReplyError};

/// After this long without use, the connection is checked to be alive before sending anything: if
/// the failure showed up on send, there would be no knowing whether the command ran.
const IDLE_CHECK: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(3);

pub struct Job {
    pub id: RequestId,
    pub token: CancellationToken,
    pub work: Work,
}

pub enum Work {
    Connect,
    Exec { line: String, confirmed: bool },
}

pub struct Console {
    target: Target,
    out: Emitter<RedisEvt>,
    conn: Option<MultiplexedConnection>,
    last_used: Instant,
    /// Database chosen with `SELECT`; restored on reconnect.
    database: i64,
    in_transaction: bool,
    /// There are keys watched with `WATCH`: losing them silently would break the `EXEC` guarantee.
    watching: bool,
    /// `SELECT` inside a `MULTI`: it has no effect until the `EXEC`.
    queued_database: Option<i64>,
    /// `Some` if the connection is read-only.
    reads: Option<ReadCommands>,
}

impl Console {
    pub fn new(target: Target, out: Emitter<RedisEvt>) -> Self {
        Self {
            database: target.database(),
            reads: target.read_only.then(ReadCommands::default),
            target,
            out,
            conn: None,
            last_used: Instant::now(),
            in_transaction: false,
            watching: false,
            queued_database: None,
        }
    }

    pub async fn run(mut self, mut queue: mpsc::UnboundedReceiver<Job>) {
        while let Some(job) = queue.recv().await {
            let sent = match job.work {
                Work::Connect => self.connect(job.id, &job.token).await,
                Work::Exec { line, confirmed } => {
                    self.exec(job.id, line, confirmed, &job.token).await
                }
            };
            if sent.is_err() {
                return;
            }
        }
    }

    async fn connect(&mut self, id: RequestId, token: &CancellationToken) -> Result<(), Closed> {
        self.disconnect();
        self.database = self.target.database();
        let result = tokio::select! {
            result = self.open() => result,
            () = token.cancelled() => Err(UiError::new(CANCELLED, "")),
        };
        let event = match result {
            Ok(info) => RedisEvt::Connected(info),
            Err(e) => RedisEvt::Failed(e),
        };
        self.out.send(id, event).await
    }

    async fn open(&mut self) -> Result<ServerInfo, UiError> {
        let mut conn = self.target.open(self.database).await?;
        let info = self.target.identify(&mut conn).await?;
        if let Some(reads) = &mut self.reads {
            // If it can't be queried, the basic list stays.
            let list = redis::cmd("COMMAND");
            let commands = conn::call(&mut conn, &list);
            if let Ok(Ok(reply)) = tokio::time::timeout(PING_TIMEOUT, commands).await {
                reads.learn(&reply);
            }
        }
        self.conn = Some(conn);
        self.last_used = Instant::now();
        Ok(info)
    }

    fn disconnect(&mut self) {
        self.conn = None;
        self.in_transaction = false;
        self.watching = false;
        self.queued_database = None;
    }

    async fn exec(
        &mut self,
        id: RequestId,
        line: String,
        confirmed: bool,
        token: &CancellationToken,
    ) -> Result<(), Closed> {
        let start = Instant::now();
        let result = match command::parse(&line) {
            Err(e) => Err(ReplyError::Client(e.text(), String::new())),
            Ok(args) if args.is_empty() => Ok(String::new()),
            Ok(args) => match safety::check(&args, self.reads.as_ref()) {
                Verdict::Blocked(reason) => Err(ReplyError::Client(reason, String::new())),
                Verdict::Confirm(reason) if !confirmed => {
                    let event = RedisEvt::NeedsConfirmation { line, reason };
                    return self.out.send(id, event).await;
                }
                Verdict::Allowed | Verdict::Confirm(_) => self.send(&args, token).await,
            },
        };
        let reply = Reply {
            result,
            elapsed: start.elapsed(),
            database: self.database,
            in_transaction: self.in_transaction,
        };
        self.out.send(id, RedisEvt::Reply(reply)).await
    }

    async fn send(
        &mut self,
        args: &[Vec<u8>],
        token: &CancellationToken,
    ) -> Result<String, ReplyError> {
        let name = upper(args, 0);
        // They close or reset the connection: dropping it is enough, the next command opens another.
        if matches!(name.as_str(), "QUIT" | "RESET") {
            self.disconnect();
            self.database = self.target.database();
            return Ok("OK".into());
        }
        let mut conn = tokio::select! {
            conn = self.ready() => conn?,
            () = token.cancelled() => return Err(ReplyError::Client(CANCELLED, String::new())),
        };
        let mut command = Cmd::new();
        for arg in args {
            command.arg(arg.as_slice());
        }
        let limit = async {
            if command::is_blocking(args) {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(self.target.command_timeout).await;
        };
        let reply = tokio::select! {
            reply = conn::call(&mut conn, &command) => reply,
            // The server may keep working. Closing the connection frees a BLPOP and keeps a
            // late reply from being mistaken for the next command's.
            () = token.cancelled() => {
                self.disconnect();
                return Err(ReplyError::Client(CANCELLED_RUNNING, String::new()));
            }
            () = limit => {
                self.disconnect();
                return Err(ReplyError::Client(TIMED_OUT, String::new()));
            }
        };
        self.last_used = Instant::now();
        self.track(&name, args, &reply);
        match reply {
            Ok(value) if command::replies_with_report(args) => Ok(resp::format_report(&value)),
            Ok(value) => Ok(resp::format(&value)),
            Err(e) if e.code().is_some() => Err(ReplyError::Server(resp::error_text(&e))),
            Err(e) => {
                self.disconnect();
                Err(ReplyError::Client(CONNECTION_LOST, e.to_string()))
            }
        }
    }

    /// Connection ready to use, reopened if it had dropped.
    async fn ready(&mut self) -> Result<MultiplexedConnection, ReplyError> {
        if let Some(conn) = &mut self.conn {
            if self.last_used.elapsed() < IDLE_CHECK {
                return Ok(conn.clone());
            }
            // Any reply, even an error, proves it's still alive.
            let ping = redis::cmd("PING");
            let alive = match tokio::time::timeout(PING_TIMEOUT, conn::call(conn, &ping)).await {
                Ok(Ok(_)) => true,
                Ok(Err(e)) => e.code().is_some(),
                Err(_) => false,
            };
            if alive {
                return Ok(conn.clone());
            }
        }
        let lost_transaction = self.in_transaction || self.watching;
        self.disconnect();
        if lost_transaction {
            // Carrying on as if nothing happened would run, on its own, a command meant for the transaction.
            return Err(ReplyError::Client(TRANSACTION_LOST, String::new()));
        }
        self.open().await?;
        self.conn
            .clone()
            .ok_or_else(|| ReplyError::Client(CONNECTION_LOST, String::new()))
    }

    /// Tracks the commands that change the connection's state.
    fn track(&mut self, name: &str, args: &[Vec<u8>], reply: &Result<Value, RedisError>) {
        let queued = matches!(reply, Ok(Value::SimpleString(s)) if s == "QUEUED");
        let ok = reply.is_ok();
        match name {
            "SELECT" if ok => {
                let database = std::str::from_utf8(args.get(1).map_or(&[][..], |a| a))
                    .ok()
                    .and_then(|s| s.parse().ok());
                if queued {
                    self.queued_database = database.or(self.queued_database);
                } else if let Some(database) = database {
                    self.database = database;
                }
            }
            "MULTI" if ok => self.in_transaction = true,
            "WATCH" if ok => self.watching = true,
            "UNWATCH" if ok && !queued => self.watching = false,
            "EXEC" | "DISCARD" => {
                self.in_transaction = false;
                self.watching = false;
                let queued = self.queued_database.take();
                if name == "EXEC"
                    && matches!(reply, Ok(Value::Array(_)))
                    && let Some(database) = queued
                {
                    self.database = database;
                }
            }
            _ => {}
        }
    }
}

pub const CANCELLED: Text = Text::new("Cancelado", "Cancel·lat", "Cancelled");
const CANCELLED_RUNNING: Text = Text::new(
    "Cancelado. El servidor puede seguir ejecutándolo. Se ha cerrado la conexión y, con ella, cualquier transacción abierta.",
    "Cancel·lat. El servidor pot continuar executant-la. S'ha tancat la connexió i, amb ella, qualsevol transacció oberta.",
    "Cancelled. The server may still be running it. The connection was closed, and any open transaction with it.",
);
const TIMED_OUT: Text = Text::new(
    "El comando ha superado el tiempo máximo. El servidor puede seguir ejecutándolo. Se ha cerrado la conexión y, con ella, cualquier transacción abierta.",
    "L'ordre ha superat el temps màxim. El servidor pot continuar executant-la. S'ha tancat la connexió i, amb ella, qualsevol transacció oberta.",
    "The command timed out. The server may still be running it. The connection was closed, and any open transaction with it.",
);
const CONNECTION_LOST: Text = Text::new(
    "Se ha perdido la conexión. El comando puede haberse ejecutado; el siguiente volverá a conectar.",
    "S'ha perdut la connexió. L'ordre es pot haver executat; la següent tornarà a connectar.",
    "The connection was lost. The command may have run; the next one will reconnect.",
);
const TRANSACTION_LOST: Text = Text::new(
    "Se ha perdido la conexión y, con ella, la transacción abierta. No se ha ejecutado nada.",
    "S'ha perdut la connexió i, amb ella, la transacció oberta. No s'ha executat res.",
    "The connection was lost, and the open transaction with it. Nothing was run.",
);
