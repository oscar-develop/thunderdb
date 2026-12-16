//! Connection owned by a task: opened when used and opened again if lost.

use std::time::Duration;

use redis::aio::MultiplexedConnection;
use redis::{Cmd, Pipeline, RedisError, RedisResult, ServerError, Value};
use thunderdb_core::{Text, UiError};

use crate::conn::{self, Target};
use crate::resp::error_text;

pub(crate) const TIMED_OUT: Text = Text::new(
    "El servidor no responde",
    "El servidor no respon",
    "The server is not responding",
);
pub(crate) const LOST: Text = Text::new(
    "Se ha perdido la conexión",
    "S'ha perdut la connexió",
    "The connection was lost",
);

#[derive(Debug)]
pub(crate) enum Fault {
    /// The server said no. The connection is fine.
    Refused(String),
    /// There was no reply: there's no knowing whether the last thing ran.
    Broken(UiError),
}

impl Fault {
    /// Error for display; `title` explains what was being attempted.
    pub fn titled(self, title: Text) -> UiError {
        match self {
            Self::Refused(detail) => UiError::new(title, detail),
            Self::Broken(e) => e,
        }
    }
}

pub(crate) struct Lane {
    pub target: Target,
    conn: Option<MultiplexedConnection>,
}

impl Lane {
    pub fn new(target: Target) -> Self {
        Self { target, conn: None }
    }

    pub fn is_open(&self) -> bool {
        self.conn.is_some()
    }

    /// Drops the connection: frees the server from a long reply that's no longer wanted.
    pub fn close(&mut self) {
        self.conn = None;
    }

    async fn get(&mut self) -> Result<MultiplexedConnection, Fault> {
        if let Some(conn) = &self.conn {
            return Ok(conn.clone());
        }
        let database = self.target.database();
        let conn = self.target.open(database).await.map_err(Fault::Broken)?;
        Ok(self.conn.insert(conn).clone())
    }

    pub async fn call(&mut self, command: &Cmd) -> Result<Value, Fault> {
        let limit = self.target.command_timeout;
        self.call_within(command, limit).await
    }

    pub async fn call_within(&mut self, command: &Cmd, limit: Duration) -> Result<Value, Fault> {
        let mut conn = self.get().await?;
        let reply = tokio::time::timeout(limit, conn::call(&mut conn, command)).await;
        self.settle(reply.ok(), limit)
    }

    /// Sends several commands in a single round trip. Server errors come inside the list.
    pub async fn pipe(&mut self, commands: &Pipeline) -> Result<Vec<Value>, Fault> {
        let limit = self.target.command_timeout;
        let mut conn = self.get().await?;
        let sending = conn.send_packed_commands(commands, 0, commands.len());
        let reply = tokio::time::timeout(limit, sending).await;
        self.settle(reply.ok(), limit)
    }

    fn settle<T>(&mut self, reply: Option<RedisResult<T>>, limit: Duration) -> Result<T, Fault> {
        let fault = match reply {
            Some(Ok(value)) => return Ok(value),
            Some(Err(e)) if e.code().is_some() => return Err(Fault::Refused(error_text(&e))),
            Some(Err(e)) => UiError::new(LOST, e),
            None => UiError::new(TIMED_OUT, format!("{} s", limit.as_secs())),
        };
        self.conn = None;
        Err(Fault::Broken(fault))
    }
}

pub(crate) fn server_text(error: ServerError) -> String {
    error_text(&RedisError::from(error))
}
