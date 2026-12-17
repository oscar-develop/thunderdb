//! A profile's session: receives commands from the interface and returns events.
//!
//! Each connection to the server belongs to a single task, so there are no locks: one for the
//! console, another for the scan and another to query the keys' type and expiry.

use std::sync::Arc;
use std::time::Duration;

use thunderdb_core::link::{RequestId, Slots, UiLink, Waker, WorkerLink, link};
use thunderdb_core::value::ValueDoc;
use thunderdb_core::{Text, UiError};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use crate::conn::{ServerInfo, Target};
use crate::console::{Console, Job, Work};
use crate::detail::{self, Bytes, Detail, Next, Page};
use crate::edit::Change;
use crate::explorer::{
    IndexJob, Inspector, MetaReply, QuickJob, ScanJob, ScanStatus, Scanner, run_index,
};
use crate::filter::Narrowing;
use crate::info::Report;
use crate::keys::{Snapshot, ViewMode, Viewpoint};
use crate::memory::{self, MemoryReport, SlowEntry};
use crate::ops::{self, After, DeleteStatus, Operator, OpsJob, Work as OpsWork};
use crate::pubsub::{Batch, Listener, Listening, PubSubJob, Topic};

#[derive(Debug)]
pub enum RedisCmd {
    /// Connects, or reconnects from scratch.
    Connect,
    /// Runs a console line. `confirmed` if the user already accepted the risk.
    Exec {
        line: String,
        confirmed: bool,
    },
    /// Stops waiting for the running command.
    Cancel,
    /// Walks the keys from the start. `generation` tells one scan from another.
    Scan {
        generation: u64,
        pattern: String,
        /// Type and expiry the keys must have, besides matching the pattern.
        narrowing: Narrowing,
    },
    StopScan,
    ResumeScan,
    SetMode(ViewMode),
    /// Local filter, over the keys already read.
    SetFilter(String),
    /// Expands or collapses a branch, by its full prefix.
    Toggle(Box<[u8]>),
    Inspect {
        generation: u64,
        keys: Vec<(u32, Box<[u8]>)>,
    },
    /// Opens a key. Cancels the previous read, if it's still running.
    Open {
        key: Bytes,
        filter: String,
    },
    /// Next page of the open key.
    More {
        key: Bytes,
        next: Next,
        filter: String,
        loaded: u64,
    },
    /// The whole string of the open key.
    LoadFull(Bytes),
    CancelLoad,
    Edit {
        key: Bytes,
        change: Change,
    },
    /// Deletes the keys of a branch of this view.
    DeleteBranch {
        snapshot: Arc<Snapshot>,
        row: usize,
    },
    StopDelete,
    /// Prepares a value for the viewer.
    View(Bytes),
    Info,
    /// Walks every key to see which take up the most. Cancels the previous one.
    Analyze,
    StopAnalyze,
    /// Reads the slow log; with `reset`, it empties it first.
    SlowLog {
        reset: bool,
    },
    Subscribe(Topic),
    Unsubscribe(Topic),
    Publish {
        channel: String,
        message: String,
    },
}

#[derive(Debug)]
pub enum RedisEvt {
    Connected(ServerInfo),
    Failed(UiError),
    Reply(Reply),
    NeedsConfirmation {
        line: String,
        reason: Text,
    },
    Scan(ScanStatus),
    Keys(Arc<Snapshot>),
    Meta(MetaReply),
    Detail(Result<Detail, UiError>),
    Page(Result<Page, UiError>),
    Full(Result<Arc<ValueDoc>, UiError>),
    Edited(Result<After, UiError>),
    Deleting(DeleteStatus),
    Viewed(Arc<ValueDoc>),
    Info(Result<Report, UiError>),
    Memory(Result<MemoryReport, UiError>),
    SlowLog(Result<Vec<SlowEntry>, UiError>),
    Listening(Listening),
    Messages(Batch),
    /// How many clients received the message.
    Published(Result<u64, UiError>),
}

#[derive(Debug)]
pub struct Reply {
    pub result: Result<String, ReplyError>,
    pub elapsed: Duration,
    /// Console state after the command.
    pub database: i64,
    pub in_transaction: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReplyError {
    /// Redis error, as the server sends it.
    Server(String),
    /// ThunderDB notice, with technical detail if there is any.
    Client(Text, String),
}

impl From<UiError> for ReplyError {
    fn from(e: UiError) -> Self {
        Self::Client(e.title, e.detail)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Console,
    Scan,
    Detail,
    Delete,
    View,
    Memory,
}

/// What the interface needs to use the session. Dropping it closes everything.
pub struct Session {
    pub link: UiLink<RedisCmd, RedisEvt>,
    pub viewpoint: Arc<Viewpoint>,
}

/// Starts the session and asks for the first connection.
pub fn start(runtime: &Handle, target: Target, waker: Waker) -> Session {
    let (ui, worker) = link(64, waker);
    let viewpoint = Arc::new(Viewpoint::default());
    let first = ui.send(RedisCmd::Connect);
    runtime.spawn(run(worker, target, Arc::clone(&viewpoint), first));
    Session {
        link: ui,
        viewpoint,
    }
}

async fn run(
    mut worker: WorkerLink<RedisCmd, RedisEvt>,
    target: Target,
    viewpoint: Arc<Viewpoint>,
    first: RequestId,
) {
    let (console, queue) = mpsc::unbounded_channel();
    tokio::spawn(Console::new(target.clone(), worker.emitter()).run(queue));
    // Bounded: if the index can't keep up, the scan waits.
    let (index, queue) = mpsc::channel(32);
    let separator = target.separator.clone();
    tokio::spawn(run_index(
        separator,
        viewpoint,
        worker.emitter(),
        queue,
        first,
    ));
    let (scans, queue) = mpsc::unbounded_channel();
    tokio::spawn(Scanner::new(target.clone(), worker.emitter(), index.clone()).run(queue));
    let (metas, queue) = mpsc::unbounded_channel();
    tokio::spawn(Inspector::new(target.clone(), worker.emitter()).run(queue));
    let (ops, queue) = mpsc::unbounded_channel();
    tokio::spawn(Operator::new(target.clone(), worker.emitter(), index.clone()).run(queue));
    let (pubsub, queue) = mpsc::unbounded_channel();
    tokio::spawn(Listener::new(target.clone(), worker.emitter(), first).run(queue));

    // When this function ends, whatever is running is cancelled and the tasks are closed.
    let mut slots = Slots::default();
    while let Some(request) = worker.recv().await {
        let id = request.id;
        let mut run = |work| {
            let token = slots.begin(Slot::Console);
            console.send(Job { id, token, work }).is_ok()
        };
        let alive = match request.cmd {
            RedisCmd::Connect => run(Work::Connect),
            RedisCmd::Exec { line, confirmed } => run(Work::Exec { line, confirmed }),
            RedisCmd::Cancel => {
                slots.cancel(&Slot::Console);
                true
            }
            RedisCmd::Scan {
                generation,
                pattern,
                narrowing,
            } => {
                let token = slots.begin(Slot::Scan);
                let job = ScanJob::Start {
                    id,
                    generation,
                    pattern,
                    narrowing,
                    token,
                };
                scans.send(job).is_ok()
            }
            RedisCmd::ResumeScan => {
                let token = slots.begin(Slot::Scan);
                scans.send(ScanJob::Resume { id, token }).is_ok()
            }
            RedisCmd::StopScan => {
                slots.cancel(&Slot::Scan);
                true
            }
            RedisCmd::SetMode(mode) => index.send(IndexJob::Mode(mode)).await.is_ok(),
            RedisCmd::SetFilter(text) => index.send(IndexJob::Filter(text)).await.is_ok(),
            RedisCmd::Toggle(prefix) => index.send(IndexJob::Toggle(prefix)).await.is_ok(),
            RedisCmd::Inspect { generation, keys } => metas
                .send(QuickJob::Meta {
                    id,
                    generation,
                    keys,
                })
                .is_ok(),
            RedisCmd::Info => metas.send(QuickJob::Info { id }).is_ok(),
            RedisCmd::Publish { channel, message } => metas
                .send(QuickJob::Publish {
                    id,
                    channel,
                    message,
                })
                .is_ok(),
            RedisCmd::Open { key, filter } => {
                let token = slots.begin(Slot::Detail);
                let work = OpsWork::Open { filter, token };
                ops.send(OpsJob { id, key, work }).is_ok()
            }
            RedisCmd::More {
                key,
                next,
                filter,
                loaded,
            } => {
                let token = slots.begin(Slot::Detail);
                let work = OpsWork::More {
                    next,
                    filter,
                    loaded,
                    token,
                };
                ops.send(OpsJob { id, key, work }).is_ok()
            }
            RedisCmd::LoadFull(key) => {
                let token = slots.begin(Slot::Detail);
                let work = OpsWork::Full { token };
                ops.send(OpsJob { id, key, work }).is_ok()
            }
            RedisCmd::CancelLoad => {
                slots.cancel(&Slot::Detail);
                true
            }
            RedisCmd::Edit { key, change } => {
                let work = OpsWork::Edit(change);
                ops.send(OpsJob { id, key, work }).is_ok()
            }
            RedisCmd::DeleteBranch { snapshot, row } => {
                let token = slots.begin(Slot::Delete);
                let (target, out) = (target.clone(), worker.emitter());
                let index = index.clone();
                tokio::spawn(ops::delete_branch(
                    target, snapshot, row, out, index, id, token,
                ));
                true
            }
            RedisCmd::StopDelete => {
                slots.cancel(&Slot::Delete);
                true
            }
            RedisCmd::View(value) => {
                let token = slots.begin(Slot::View);
                let out = worker.emitter();
                tokio::spawn(async move {
                    if let Ok(doc) = detail::document(value).await
                        && !token.is_cancelled()
                    {
                        let _ = out.send(id, RedisEvt::Viewed(doc)).await;
                    }
                });
                true
            }
            RedisCmd::Analyze => {
                let token = slots.begin(Slot::Memory);
                let (target, out) = (target.clone(), worker.emitter());
                tokio::spawn(memory::analyze(target, out, id, token));
                true
            }
            RedisCmd::StopAnalyze => {
                slots.cancel(&Slot::Memory);
                true
            }
            RedisCmd::SlowLog { reset } => {
                let (target, out) = (target.clone(), worker.emitter());
                tokio::spawn(async move {
                    let result = memory::slowlog(target, 128, reset).await;
                    let _ = out.send(id, RedisEvt::SlowLog(result)).await;
                });
                true
            }
            RedisCmd::Subscribe(topic) => pubsub.send(PubSubJob::Subscribe(topic)).is_ok(),
            RedisCmd::Unsubscribe(topic) => pubsub.send(PubSubJob::Unsubscribe(topic)).is_ok(),
        };
        if !alive {
            return;
        }
    }
}
