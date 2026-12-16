//! Pub/Sub: listens to channels and patterns on its own connection and delivers messages in batches.

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::{Duration, Instant, SystemTime};

use futures_util::StreamExt;
use redis::Msg;
use redis::aio::{PubSubSink, PubSubStream};
use thunderdb_core::link::{Closed, Emitter, RequestId};
use thunderdb_core::{Text, UiError};
use tokio::sync::mpsc;

use crate::conn::Target;
use crate::detail::Bytes;
use crate::lane::{LOST, TIMED_OUT};
use crate::resp::error_text;
use crate::session::RedisEvt;

/// How often messages are delivered: more often wouldn't be noticeable on screen.
const FLUSH: Duration = Duration::from_millis(50);
/// Messages waiting for the interface to pick them up. If more arrive, the oldest are lost.
const PENDING: usize = 10_000;
const PENDING_BYTES: usize = 32 * 1024 * 1024;
/// Seconds between reconnect attempts.
const RETRY: [u64; 4] = [1, 2, 5, 10];

const SUBSCRIBE_FAILED: Text = Text::new(
    "No se ha podido suscribir",
    "No s'ha pogut subscriure",
    "Could not subscribe",
);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Topic {
    pub name: String,
    pub pattern: bool,
}

#[derive(Clone, Debug)]
pub struct Message {
    pub at: SystemTime,
    pub channel: Bytes,
    pub payload: Bytes,
}

#[derive(Debug)]
pub struct Batch {
    pub messages: Vec<Message>,
    /// Lost because they arrived faster than they could be shown.
    pub dropped: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Listening {
    pub topics: Vec<Topic>,
    /// With topics and no connection it is trying to reconnect.
    pub connected: bool,
    pub error: Option<UiError>,
}

pub(crate) enum PubSubJob {
    Subscribe(Topic),
    Unsubscribe(Topic),
}

type Sending = Pin<Box<dyn Future<Output = Result<(), Closed>> + Send>>;

pub(crate) struct Listener {
    target: Target,
    out: Emitter<RedisEvt>,
    id: RequestId,
    conn: Option<(PubSubSink, PubSubStream)>,
    topics: Vec<Topic>,
    pending: VecDeque<Message>,
    pending_bytes: usize,
    dropped: u64,
    failures: usize,
}

impl Listener {
    pub fn new(target: Target, out: Emitter<RedisEvt>, id: RequestId) -> Self {
        Self {
            target,
            out,
            id,
            conn: None,
            topics: Vec::new(),
            pending: VecDeque::new(),
            pending_bytes: 0,
            dropped: 0,
            failures: 0,
        }
    }

    pub async fn run(mut self, mut jobs: mpsc::UnboundedReceiver<PubSubJob>) {
        let mut sending: Option<Sending> = None;
        let mut flush_at = Instant::now();
        let mut retry_at: Option<Instant> = None;
        loop {
            let retry = retry_at.unwrap_or(flush_at);
            let ready = sending.is_none() && !self.pending.is_empty();
            let done = tokio::select! {
                job = jobs.recv() => {
                    let Some(job) = job else { return };
                    let done = self.change(job).await;
                    if self.topics.is_empty() || self.conn.is_some() {
                        retry_at = None;
                    }
                    done
                }
                message = next(&mut self.conn) => {
                    if let Some(message) = message {
                        self.keep(&message);
                        Ok(())
                    } else {
                        self.conn = None;
                        self.failures = 0;
                        retry_at = Some(Instant::now() + Duration::from_secs(RETRY[0]));
                        self.report(Some(UiError::new(LOST, ""))).await
                    }
                }
                () = tokio::time::sleep_until(retry.into()), if retry_at.is_some() => {
                    let error = self.connect().await.err();
                    retry_at = error.as_ref().map(|_| {
                        self.failures += 1;
                        let wait = RETRY[self.failures.min(RETRY.len() - 1)];
                        Instant::now() + Duration::from_secs(wait)
                    });
                    self.report(error).await
                }
                // While the interface hasn't picked up a batch, messages stay here, with a limit.
                () = tokio::time::sleep_until(flush_at.into()), if ready => {
                    flush_at = Instant::now() + FLUSH;
                    sending = Some(self.flush());
                    Ok(())
                }
                done = wait(&mut sending) => {
                    sending = None;
                    done
                }
            };
            if done.is_err() {
                return;
            }
        }
    }

    async fn report(&self, error: Option<UiError>) -> Result<(), Closed> {
        let state = Listening {
            topics: self.topics.clone(),
            connected: self.conn.is_some(),
            error,
        };
        self.out.send(self.id, RedisEvt::Listening(state)).await
    }

    async fn change(&mut self, job: PubSubJob) -> Result<(), Closed> {
        let result = match job {
            PubSubJob::Subscribe(topic) if self.topics.contains(&topic) => Ok(()),
            PubSubJob::Subscribe(topic) => {
                let limit = self.target.command_timeout;
                if let Some((sink, _)) = &mut self.conn {
                    let result = subscribe(sink, &topic, limit).await;
                    if result.is_ok() {
                        self.topics.push(topic);
                    }
                    result
                } else {
                    self.topics.push(topic);
                    let result = self.connect().await;
                    if result.is_err() {
                        self.topics.pop();
                    }
                    result
                }
            }
            PubSubJob::Unsubscribe(topic) => {
                self.topics.retain(|t| *t != topic);
                if self.topics.is_empty() {
                    self.conn = None;
                } else if let Some((sink, _)) = &mut self.conn {
                    // If it fails the connection has been lost, and on reconnecting it won't be there.
                    let _ = if topic.pattern {
                        sink.punsubscribe(&topic.name).await
                    } else {
                        sink.unsubscribe(&topic.name).await
                    };
                }
                Ok(())
            }
        };
        self.report(result.err()).await
    }

    /// Opens the connection and subscribes to everything.
    async fn connect(&mut self) -> Result<(), UiError> {
        let (mut sink, stream) = self.target.pubsub().await?.split();
        for topic in &self.topics {
            subscribe(&mut sink, topic, self.target.command_timeout).await?;
        }
        self.conn = Some((sink, stream));
        self.failures = 0;
        Ok(())
    }

    fn keep(&mut self, message: &Msg) {
        let payload = message.get_payload_bytes();
        self.pending_bytes += payload.len();
        self.pending.push_back(Message {
            at: SystemTime::now(),
            channel: message.get_channel_name().as_bytes().into(),
            payload: payload.into(),
        });
        while self.pending.len() > PENDING
            || self.pending_bytes > PENDING_BYTES && self.pending.len() > 1
        {
            if let Some(old) = self.pending.pop_front() {
                self.pending_bytes -= old.payload.len();
                self.dropped += 1;
            }
        }
    }

    fn flush(&mut self) -> Sending {
        let batch = Batch {
            messages: std::mem::take(&mut self.pending).into(),
            dropped: std::mem::take(&mut self.dropped),
        };
        self.pending_bytes = 0;
        let (out, id) = (self.out.clone(), self.id);
        Box::pin(async move { out.send(id, RedisEvt::Messages(batch)).await })
    }
}

async fn subscribe(sink: &mut PubSubSink, topic: &Topic, limit: Duration) -> Result<(), UiError> {
    let work = async {
        if topic.pattern {
            sink.psubscribe(&topic.name).await
        } else {
            sink.subscribe(&topic.name).await
        }
    };
    match tokio::time::timeout(limit, work).await {
        Ok(result) => result.map_err(|e| UiError::new(SUBSCRIBE_FAILED, error_text(&e))),
        Err(_) => Err(UiError::new(TIMED_OUT, format!("{} s", limit.as_secs()))),
    }
}

/// Next message; `None` if the connection was lost. Without a connection it never ends.
async fn next(conn: &mut Option<(PubSubSink, PubSubStream)>) -> Option<Msg> {
    match conn {
        Some((_, stream)) => stream.next().await,
        None => std::future::pending().await,
    }
}

async fn wait(sending: &mut Option<Sending>) -> Result<(), Closed> {
    match sending {
        Some(sending) => sending.await,
        None => std::future::pending().await,
    }
}
