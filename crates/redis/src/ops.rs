//! User operations on keys: open, keep reading, change and delete.

use std::sync::Arc;
use std::time::{Duration, Instant};

use redis::{Value, cmd};
use thunderdb_core::link::{Closed, Emitter, RequestId};
use thunderdb_core::{Text, UiError};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::conn::Target;
use crate::detail::{self, Bytes, Detail, Head, Next};
use crate::edit::{self, Change};
use crate::explorer::IndexJob;
use crate::keys::{Block, Snapshot};
use crate::lane::{Fault, Lane};
use crate::safety::READ_ONLY;
use crate::session::RedisEvt;

const DELETE_BATCH: usize = 1000;
const PROGRESS: Duration = Duration::from_millis(100);
const DELETE_FAILED: Text = Text::new(
    "No se han podido borrar las claves",
    "No s'han pogut esborrar les claus",
    "Could not delete the keys",
);

pub(crate) struct OpsJob {
    pub id: RequestId,
    pub key: Bytes,
    pub work: Work,
}

pub(crate) enum Work {
    Open {
        filter: String,
        token: CancellationToken,
    },
    More {
        next: Next,
        filter: String,
        loaded: u64,
        token: CancellationToken,
    },
    Full {
        token: CancellationToken,
    },
    Edit(Change),
}

/// How the key ended up after a change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    Found(Head),
    Gone,
    /// The change is done, but it couldn't be queried again.
    Unknown,
}

pub(crate) struct Operator {
    lane: Lane,
    out: Emitter<RedisEvt>,
    index: mpsc::Sender<IndexJob>,
}

impl Operator {
    pub fn new(target: Target, out: Emitter<RedisEvt>, index: mpsc::Sender<IndexJob>) -> Self {
        Self {
            lane: Lane::new(target),
            out,
            index,
        }
    }

    pub async fn run(mut self, mut jobs: mpsc::UnboundedReceiver<OpsJob>) {
        while let Some(job) = jobs.recv().await {
            let Some(event) = self.work(job.key, job.work).await else {
                continue;
            };
            if self.out.send(job.id, event).await.is_err() {
                return;
            }
        }
    }

    /// `None` if it was cancelled: nobody wants it any more.
    async fn work(&mut self, key: Bytes, work: Work) -> Option<RedisEvt> {
        match work {
            Work::Open { filter, token } => {
                let reply = cancellable(&token, self.open(&key, &filter)).await?;
                if matches!(reply, Ok(Detail::Gone)) {
                    self.forget(&key).await;
                }
                Some(RedisEvt::Detail(reply.map_err(Fault::reading)))
            }
            Work::More {
                next,
                filter,
                loaded,
                token,
            } => {
                let more = detail::more(&mut self.lane, &key, next, &filter, loaded);
                let reply = cancellable(&token, more).await?;
                Some(RedisEvt::Page(reply.map_err(Fault::reading)))
            }
            Work::Full { token } => {
                let reply = cancellable(&token, detail::full(&mut self.lane, &key)).await;
                if reply.is_none() {
                    // Keeping on receiving hundreds of megabytes would delay what comes next.
                    self.lane.close();
                }
                Some(RedisEvt::Full(reply?.map_err(Fault::reading)))
            }
            Work::Edit(change) => Some(RedisEvt::Edited(self.edit(&key, &change).await)),
        }
    }

    async fn open(&mut self, key: &[u8], filter: &str) -> Result<Detail, Fault> {
        let reused = self.lane.is_open();
        match detail::open(&mut self.lane, key, filter).await {
            // The connection had dropped from lack of use.
            Err(Fault::Broken(_)) if reused && !self.lane.is_open() => {
                detail::open(&mut self.lane, key, filter).await
            }
            other => other,
        }
    }

    async fn edit(&mut self, key: &[u8], change: &Change) -> Result<After, UiError> {
        edit::apply(&mut self.lane, key, change).await?;
        let current = match change {
            Change::Rename(new) => new,
            _ => key,
        };
        let after = if matches!(change, Change::Delete) {
            After::Gone
        } else {
            match detail::head(&mut self.lane, current).await {
                Ok(Some(head)) => After::Found(head),
                // When the last item is removed Redis deletes the key.
                Ok(None) => After::Gone,
                Err(_) => After::Unknown,
            }
        };
        if after == After::Gone || current != key {
            self.forget(key).await;
        }
        if after != After::Gone && matches!(change, Change::Rename(_) | Change::Create { .. }) {
            let mut block = Block::default();
            block.push(current);
            // If the index no longer exists the connection is closing.
            let _ = self.index.send(IndexJob::Added(block)).await;
        }
        Ok(after)
    }

    async fn forget(&self, key: &[u8]) {
        let mut block = Block::default();
        block.push(key);
        let _ = self.index.send(IndexJob::Removed(block)).await;
    }
}

async fn cancellable<T>(token: &CancellationToken, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        () = token.cancelled() => None,
        reply = work => Some(reply),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeleteStatus {
    pub visited: usize,
    pub total: usize,
    /// The ones that really existed: some may have expired before.
    pub deleted: usize,
    /// `None` while it's still running. If it stops, what was deleted stays deleted.
    pub end: Option<Result<(), UiError>>,
}

/// Deletes a branch's keys: exactly the ones being shown, not the ones that arrived
/// later.
pub(crate) async fn delete_branch(
    target: Target,
    snapshot: Arc<Snapshot>,
    row: usize,
    out: Emitter<RedisEvt>,
    index: mpsc::Sender<IndexJob>,
    id: RequestId,
    token: CancellationToken,
) -> Result<(), Closed> {
    let mut status = DeleteStatus {
        total: snapshot.keys_in(row).len(),
        ..DeleteStatus::default()
    };
    let mut lane = Lane::new(target);
    let mut result = Ok(());
    if lane.target.read_only {
        result = Err(UiError::new(READ_ONLY, ""));
    }
    let mut reported = Instant::now();
    while result.is_ok() && status.visited < status.total && !token.is_cancelled() {
        let mut batch = Block::default();
        let mut unlink = cmd("UNLINK");
        let keys = snapshot.keys_in(row).skip(status.visited);
        for key in keys.take(DELETE_BATCH) {
            batch.push(key);
            unlink.arg(key);
        }
        match lane.call(&unlink).await {
            Ok(reply) => {
                status.visited += batch.len();
                if let Value::Int(n) = reply {
                    status.deleted += usize::try_from(n).unwrap_or(0);
                }
                let gone = IndexJob::Removed(batch);
                index.send(gone).await.map_err(|_| Closed)?;
            }
            Err(e) => result = Err(e.titled(DELETE_FAILED)),
        }
        if reported.elapsed() >= PROGRESS {
            reported = Instant::now();
            out.send(id, RedisEvt::Deleting(status.clone())).await?;
        }
    }
    status.end = Some(result);
    out.send(id, RedisEvt::Deleting(status)).await
}
