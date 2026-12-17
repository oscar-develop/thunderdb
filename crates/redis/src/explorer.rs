//! Explorer: walks the keys with SCAN and queries the type and expiry of the visible ones.
//!
//! Three independent tasks: the scan and the queries, each with its own connection so they don't
//! get in each other's way, and the index, which computes the views.

use std::sync::Arc;
use std::time::{Duration, Instant};

use redis::aio::MultiplexedConnection;
use redis::{Pipeline, Value};
use thunderdb_core::link::{Closed, Emitter, RequestId};
use thunderdb_core::{Text, UiError};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::conn::{self, Target};
use crate::filter::{Expiry, Narrowing};
use crate::info::Report;
use crate::keys::{Block, Index, ViewMode, Viewpoint};
use crate::lane::{Fault, Lane, TIMED_OUT};
use crate::resp::error_text;
use crate::safety::READ_ONLY;
use crate::session::RedisEvt;

/// Keys Redis is asked to walk on each round.
const COUNT: usize = 1000;
/// How often the view is refreshed while keys arrive.
const REFRESH: Duration = Duration::from_millis(150);

const SCAN_FAILED: Text = Text::new(
    "No se han podido leer las claves",
    "No s'han pogut llegir les claus",
    "Could not read the keys",
);
const META_FAILED: Text = Text::new(
    "No se ha podido leer el tipo de las claves",
    "No s'ha pogut llegir el tipus de les claus",
    "Could not read the key types",
);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScanState {
    #[default]
    Running,
    /// Stopped by hand: it can continue.
    Stopped,
    /// Stopped on reaching the profile's key limit: it can continue.
    Limit,
    Done,
    Failed(UiError),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanStatus {
    pub generation: u64,
    pub state: ScanState,
    /// Keys walked, approximate: whether or not they match the pattern.
    pub visited: u64,
    /// Keys in the database, if it could be found out.
    pub database_size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyType {
    String,
    Hash,
    List,
    Set,
    SortedSet,
    Stream,
    /// From a module, for example `ReJSON-RL`.
    Other(Box<str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ttl {
    Forever,
    Expires(Instant),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Meta {
    Found(KeyType, Ttl),
    /// It no longer exists: deleted or expired since the scan.
    Gone,
    /// The user isn't allowed to query it.
    Denied,
}

#[derive(Debug)]
pub struct MetaReply {
    pub generation: u64,
    pub result: Result<Vec<(u32, Meta)>, UiError>,
}

pub(crate) enum ScanJob {
    Start {
        id: RequestId,
        generation: u64,
        pattern: String,
        narrowing: Narrowing,
        token: CancellationToken,
    },
    Resume {
        id: RequestId,
        token: CancellationToken,
    },
}

pub(crate) enum IndexJob {
    /// `clear` if what is shown is no longer valid; otherwise it stays until new keys arrive.
    Reset {
        generation: u64,
        clear: bool,
    },
    /// The scan has stopped: whatever there is must be shown, even nothing.
    Flush(u64),
    Batch(u64, Block),
    /// Keys the user created or deleted.
    Added(Block),
    Removed(Block),
    Mode(ViewMode),
    Filter(String),
    Toggle(Box<[u8]>),
}

/// Short queries, which share a connection.
pub(crate) enum QuickJob {
    Meta {
        id: RequestId,
        generation: u64,
        keys: Vec<(u32, Box<[u8]>)>,
    },
    Info {
        id: RequestId,
    },
    Publish {
        id: RequestId,
        channel: String,
        message: String,
    },
}

// --- Scan

pub(crate) struct Scanner {
    target: Target,
    out: Emitter<RedisEvt>,
    index: mpsc::Sender<IndexJob>,
    conn: Option<MultiplexedConnection>,
    cursor: Vec<u8>,
    pattern: String,
    narrowing: Narrowing,
    status: ScanStatus,
    found: u64,
    /// Keys at which it stops; it goes up every time it continues.
    limit: u64,
}

impl Scanner {
    pub fn new(target: Target, out: Emitter<RedisEvt>, index: mpsc::Sender<IndexJob>) -> Self {
        Self {
            limit: target.scan_limit,
            target,
            out,
            index,
            conn: None,
            cursor: Vec::new(),
            pattern: String::new(),
            narrowing: Narrowing::default(),
            status: ScanStatus::default(),
            found: 0,
        }
    }

    pub async fn run(mut self, mut jobs: mpsc::UnboundedReceiver<ScanJob>) {
        while let Some(job) = jobs.recv().await {
            let (id, token) = match job {
                ScanJob::Start {
                    id,
                    generation,
                    pattern,
                    narrowing,
                    token,
                } => {
                    self.cursor = b"0".to_vec();
                    let clear = pattern != self.pattern || narrowing != self.narrowing;
                    self.pattern = pattern;
                    self.narrowing = narrowing;
                    self.found = 0;
                    self.limit = self.target.scan_limit;
                    self.status = ScanStatus {
                        generation,
                        ..ScanStatus::default()
                    };
                    if self
                        .index
                        .send(IndexJob::Reset { generation, clear })
                        .await
                        .is_err()
                    {
                        return;
                    }
                    (id, token)
                }
                ScanJob::Resume { id, token } => {
                    if self.status.state == ScanState::Done {
                        continue;
                    }
                    if self.status.state == ScanState::Limit {
                        self.limit += self.target.scan_limit;
                    }
                    (id, token)
                }
            };
            self.status.state = ScanState::Running;
            if self.report(id).await.is_err() {
                return;
            }
            let state = self.scan(id, &token).await;
            let Ok(state) = state else { return };
            let flush = IndexJob::Flush(self.status.generation);
            if self.index.send(flush).await.is_err() {
                return;
            }
            if matches!(state, ScanState::Failed(_)) {
                self.conn = None;
            }
            self.status.state = state;
            if self.report(id).await.is_err() {
                return;
            }
        }
    }

    async fn report(&self, id: RequestId) -> Result<(), Closed> {
        self.out.send(id, RedisEvt::Scan(self.status.clone())).await
    }

    async fn scan(
        &mut self,
        id: RequestId,
        token: &CancellationToken,
    ) -> Result<ScanState, Closed> {
        let mut reported = Instant::now();
        loop {
            if token.is_cancelled() {
                return Ok(ScanState::Stopped);
            }
            if self.found >= self.limit {
                return Ok(ScanState::Limit);
            }
            let step = tokio::select! {
                step = self.step() => step,
                () = token.cancelled() => {
                    // The reply on its way is lost: the cursor is still the previous one, so
                    // on continuing that round is repeated and no key is missed.
                    return Ok(ScanState::Stopped);
                }
            };
            let keys = match step {
                Ok(keys) => keys,
                Err(e) => return Ok(ScanState::Failed(e)),
            };
            if !keys.is_empty() {
                self.found += keys.len() as u64;
                let batch = IndexJob::Batch(self.status.generation, keys);
                self.index.send(batch).await.map_err(|_| Closed)?;
            }
            if self.cursor == b"0" {
                return Ok(ScanState::Done);
            }
            if reported.elapsed() >= REFRESH {
                reported = Instant::now();
                self.report(id).await?;
            }
        }
    }

    /// One SCAN round. The cursor only moves forward if it went well.
    async fn step(&mut self) -> Result<Block, UiError> {
        let mut conn = match &self.conn {
            Some(conn) => conn.clone(),
            None => {
                let mut conn = self.target.open(self.target.database()).await?;
                let size = self.call(&mut conn, &redis::cmd("DBSIZE")).await;
                self.status.database_size = match size {
                    Ok(Value::Int(n)) => u64::try_from(n).ok(),
                    _ => None,
                };
                self.conn.insert(conn).clone()
            }
        };
        let mut keys = Block::default();
        if !is_glob(&self.pattern) {
            // An exact name is checked straight away, without walking the whole database.
            let mut exists = redis::cmd("EXISTS");
            exists.arg(&self.pattern);
            if matches!(self.call(&mut conn, &exists).await?, Value::Int(n) if n > 0) {
                keys.push(self.pattern.as_bytes());
            }
            self.cursor = b"0".to_vec();
            return self.narrow(&mut conn, keys, true).await;
        }
        let mut command = redis::cmd("SCAN");
        command.arg(self.cursor.as_slice());
        if !matches!(self.pattern.as_str(), "" | "*") {
            command.arg("MATCH").arg(&self.pattern);
        }
        command.arg("COUNT").arg(COUNT);
        if let Some(kind) = self.narrowing.kind {
            command.arg("TYPE").arg(kind.name());
        }
        let reply = self.call(&mut conn, &command).await?;
        let Some((cursor, found)) = scan_reply(reply) else {
            return Err(UiError::new(SCAN_FAILED, "SCAN"));
        };
        for key in &found {
            if let Value::BulkString(key) = key {
                keys.push(key);
            }
        }
        self.cursor = cursor;
        self.status.visited += COUNT as u64;
        if let Some(size) = self.status.database_size {
            self.status.visited = self.status.visited.min(size);
        }
        self.narrow(&mut conn, keys, false).await
    }

    /// The keys that have the type and the expiry asked for. `exact`: the name wasn't walked with
    /// SCAN, so its type has to be checked too.
    async fn narrow(
        &self,
        conn: &mut MultiplexedConnection,
        keys: Block,
        exact: bool,
    ) -> Result<Block, UiError> {
        let kind = self.narrowing.kind.filter(|_| exact);
        let expiry = self.narrowing.expiry;
        if keys.is_empty() || (kind.is_none() && expiry == Expiry::Any) {
            return Ok(keys);
        }
        let mut pipe = Pipeline::new();
        for key in keys.iter() {
            if kind.is_some() {
                pipe.cmd("TYPE").arg(key);
            }
            pipe.cmd("PTTL").arg(key);
        }
        let limit = self.target.command_timeout;
        let sending = conn.send_packed_commands(&pipe, 0, pipe.len());
        let replies = match tokio::time::timeout(limit, sending).await {
            Ok(Ok(replies)) => replies,
            Ok(Err(e)) => return Err(UiError::new(SCAN_FAILED, error_text(&e))),
            Err(_) => return Err(UiError::new(TIMED_OUT, format!("{} s", limit.as_secs()))),
        };
        let per_key = if kind.is_some() { 2 } else { 1 };
        let mut kept = Block::default();
        for (key, replies) in keys.iter().zip(replies.chunks(per_key)) {
            let type_ok = match (kind, replies.first()) {
                (None, _) => true,
                (Some(kind), Some(Value::SimpleString(name))) => name == kind.name(),
                (Some(kind), Some(Value::BulkString(name))) => name == kind.name().as_bytes(),
                _ => false,
            };
            let pttl = match replies.last() {
                Some(Value::Int(n)) => *n,
                _ => -2,
            };
            if type_ok && expiry.keeps(pttl) {
                kept.push(key);
            }
        }
        Ok(kept)
    }

    async fn call(
        &self,
        conn: &mut MultiplexedConnection,
        command: &redis::Cmd,
    ) -> Result<Value, UiError> {
        let limit = self.target.command_timeout;
        match tokio::time::timeout(limit, conn::call(conn, command)).await {
            Ok(reply) => reply.map_err(|e| UiError::new(SCAN_FAILED, error_text(&e))),
            Err(_) => Err(UiError::new(TIMED_OUT, format!("{} s", limit.as_secs()))),
        }
    }
}

/// Has some special character of Redis patterns. Empty is the same as `*`.
pub fn is_glob(pattern: &str) -> bool {
    pattern.is_empty() || pattern.contains(['*', '?', '[', '\\'])
}

pub(crate) fn scan_reply(reply: Value) -> Option<(Vec<u8>, Vec<Value>)> {
    let Value::Array(parts) = reply else {
        return None;
    };
    let Ok([cursor, keys]) = <[Value; 2]>::try_from(parts) else {
        return None;
    };
    match (cursor, keys) {
        (Value::BulkString(cursor), Value::Array(keys)) => Some((cursor, keys)),
        _ => None,
    }
}

// --- Index

/// Receives keys and view changes, and publishes new views.
pub(crate) async fn run_index(
    separator: String,
    viewpoint: Arc<Viewpoint>,
    out: Emitter<RedisEvt>,
    mut jobs: mpsc::Receiver<IndexJob>,
    id: RequestId,
) {
    let mut index = Index::new(&separator);
    let mut generation = 0;
    let mut next_refresh = Instant::now();
    // There are keys that haven't been shown yet.
    let mut stale = false;
    loop {
        let job = if stale {
            tokio::select! {
                job = jobs.recv() => job,
                () = tokio::time::sleep_until(next_refresh.into()) => None,
            }
        } else {
            jobs.recv().await
        };
        let mut urgent = false;
        match job {
            None if !stale || jobs.is_closed() && jobs.is_empty() => return,
            None => urgent = true,
            Some(job) => {
                let mut next = Some(job);
                while let Some(job) = next {
                    match job {
                        IndexJob::Reset {
                            generation: new,
                            clear,
                        } => {
                            generation = new;
                            index.reset(new);
                            urgent |= clear;
                            // The first keys are shown as soon as they arrive. Until then the
                            // previous view stays: reloading doesn't flicker.
                            next_refresh = Instant::now();
                            stale = false;
                        }
                        IndexJob::Batch(from, block) => {
                            if from == generation {
                                index.add(&block);
                                stale = true;
                            }
                        }
                        IndexJob::Added(block) => {
                            index.add(&block);
                            urgent = true;
                        }
                        // Deleting many brings many batches: there's no need to show each one.
                        IndexJob::Removed(block) => {
                            index.remove(&block);
                            stale = true;
                        }
                        IndexJob::Flush(from) => urgent |= from == generation,
                        IndexJob::Mode(mode) => {
                            index.set_mode(mode);
                            urgent = true;
                        }
                        IndexJob::Filter(text) => {
                            index.set_filter(text);
                            urgent = true;
                        }
                        IndexJob::Toggle(prefix) => {
                            index.toggle(&prefix);
                            urgent = true;
                        }
                    }
                    next = jobs.try_recv().ok();
                }
            }
        }
        if !urgent && !(stale && Instant::now() >= next_refresh) {
            continue;
        }
        let view = Arc::clone(&viewpoint);
        let built = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let snapshot = index.build(&view);
            (index, snapshot, start.elapsed())
        });
        let Ok((back, snapshot, cost)) = built.await else {
            return;
        };
        index = back;
        stale = false;
        // With a huge number of keys each view costs more: they're spaced out so as not to hog a core.
        next_refresh = Instant::now() + REFRESH.max(cost * 4);
        if out.send(id, RedisEvt::Keys(snapshot)).await.is_err() {
            return;
        }
    }
}

// --- Short queries

const INFO_FAILED: Text = Text::new(
    "No se ha podido leer el estado del servidor",
    "No s'ha pogut llegir l'estat del servidor",
    "Could not read the server status",
);
const PUBLISH_FAILED: Text = Text::new(
    "No se ha podido publicar el mensaje",
    "No s'ha pogut publicar el missatge",
    "Could not publish the message",
);

pub(crate) struct Inspector {
    lane: Lane,
    out: Emitter<RedisEvt>,
}

impl Inspector {
    pub fn new(target: Target, out: Emitter<RedisEvt>) -> Self {
        Self {
            lane: Lane::new(target),
            out,
        }
    }

    pub async fn run(mut self, mut jobs: mpsc::UnboundedReceiver<QuickJob>) {
        while let Some(job) = jobs.recv().await {
            // The connection may have dropped from inactivity. Reads can be retried.
            let reused = self.lane.is_open();
            let (id, event) = match job {
                QuickJob::Meta {
                    id,
                    generation,
                    keys,
                } => {
                    let mut result = self.inspect(&keys).await;
                    if reused && matches!(result, Err(Fault::Broken(_))) {
                        result = self.inspect(&keys).await;
                    }
                    let result = result.map_err(|e| e.titled(META_FAILED));
                    (id, RedisEvt::Meta(MetaReply { generation, result }))
                }
                QuickJob::Info { id } => {
                    let command = redis::cmd("INFO");
                    let mut result = self.lane.call(&command).await;
                    if reused && matches!(result, Err(Fault::Broken(_))) {
                        result = self.lane.call(&command).await;
                    }
                    let result = result
                        .map(|reply| Report::parse(&reply))
                        .map_err(|e| e.titled(INFO_FAILED));
                    (id, RedisEvt::Info(result))
                }
                QuickJob::Publish {
                    id,
                    channel,
                    message,
                } => (
                    id,
                    RedisEvt::Published(self.publish(&channel, &message).await),
                ),
            };
            if self.out.send(id, event).await.is_err() {
                return;
            }
        }
    }

    /// How many clients received it. Not retried on failure: it could arrive twice.
    async fn publish(&mut self, channel: &str, message: &str) -> Result<u64, UiError> {
        if self.lane.target.read_only {
            return Err(UiError::new(READ_ONLY, ""));
        }
        let mut command = redis::cmd("PUBLISH");
        command.arg(channel).arg(message);
        match self.lane.call(&command).await {
            Ok(Value::Int(n)) => Ok(u64::try_from(n).unwrap_or(0)),
            Ok(_) => Ok(0),
            Err(e) => Err(e.titled(PUBLISH_FAILED)),
        }
    }

    async fn inspect(&mut self, keys: &[(u32, Box<[u8]>)]) -> Result<Vec<(u32, Meta)>, Fault> {
        let mut pipe = Pipeline::with_capacity(keys.len() * 2);
        for (_, key) in keys {
            pipe.cmd("TYPE").arg(&**key).cmd("PTTL").arg(&**key);
        }
        let replies = self.lane.pipe(&pipe).await?;
        let now = Instant::now();
        Ok(keys
            .iter()
            .zip(replies.as_chunks::<2>().0)
            .map(|((id, _), [kind, ttl])| (*id, meta(kind, ttl, now)))
            .collect())
    }
}

pub(crate) fn meta(kind: &Value, ttl: &Value, now: Instant) -> Meta {
    let name = match kind {
        Value::SimpleString(name) => name.as_str(),
        _ => return Meta::Denied,
    };
    let kind = match name {
        "none" => return Meta::Gone,
        "string" => KeyType::String,
        "hash" => KeyType::Hash,
        "list" => KeyType::List,
        "set" => KeyType::Set,
        "zset" => KeyType::SortedSet,
        "stream" => KeyType::Stream,
        other => KeyType::Other(other.into()),
    };
    let ttl = match ttl {
        // −1: no expiry. −2: it vanished between the two queries.
        Value::Int(-2) => return Meta::Gone,
        Value::Int(ms) => u64::try_from(*ms)
            .ok()
            .and_then(|ms| now.checked_add(Duration::from_millis(ms)))
            .map_or(Ttl::Forever, Ttl::Expires),
        _ => return Meta::Denied,
    };
    Meta::Found(kind, ttl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        for p in ["", "*", "a:*", "a?", "[ab]", "a\\*"] {
            assert!(is_glob(p), "{p}");
        }
        assert!(!is_glob("usuario:1"));
    }

    #[test]
    fn reads_type_and_expiry() {
        let now = Instant::now();
        let m = |t: &str, ttl| meta(&Value::SimpleString(t.into()), &Value::Int(ttl), now);
        assert_eq!(m("zset", -1), Meta::Found(KeyType::SortedSet, Ttl::Forever));
        let soon = Ttl::Expires(now + Duration::from_secs(5));
        assert_eq!(m("string", 5000), Meta::Found(KeyType::String, soon));
        assert_eq!(
            m("ReJSON-RL", i64::MAX),
            Meta::Found(
                KeyType::Other("ReJSON-RL".into()),
                now.checked_add(Duration::from_millis(i64::MAX as u64))
                    .map_or(Ttl::Forever, Ttl::Expires)
            )
        );
        assert_eq!(m("none", -2), Meta::Gone);
        assert_eq!(m("hash", -2), Meta::Gone);
        assert_eq!(meta(&Value::Nil, &Value::Int(1), now), Meta::Denied);
    }
}
