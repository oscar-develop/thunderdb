//! Messaging between the interface and the logic.
//!
//! The interface sends commands without blocking and reads events with a time budget per frame.
//! The event channel is bounded: if the interface can't keep up, the producer waits, and with it
//! the network reads, instead of piling up memory.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Tells the interface there is data. The logic doesn't know what is behind it (in the app, a repaint).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(u64);

#[derive(Debug)]
pub struct Request<C> {
    pub id: RequestId,
    pub cmd: C,
}

#[derive(Debug)]
pub struct Event<E> {
    pub id: RequestId,
    pub body: E,
}

/// The other end no longer exists.
#[derive(Debug, thiserror::Error)]
#[error("the channel is closed")]
pub struct Closed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    /// Nothing left to read.
    Idle,
    /// Time ran out: another frame must be requested.
    More,
    /// The logic has finished (or failed).
    Closed,
}

pub fn link<C, E>(capacity: usize, waker: Waker) -> (UiLink<C, E>, WorkerLink<C, E>) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, evt_rx) = mpsc::channel(capacity);
    (
        UiLink {
            commands: cmd_tx,
            events: evt_rx,
            next: AtomicU64::new(0),
        },
        WorkerLink {
            commands: cmd_rx,
            emitter: Emitter {
                events: evt_tx,
                waker,
            },
        },
    )
}

pub struct UiLink<C, E> {
    commands: mpsc::UnboundedSender<Request<C>>,
    events: mpsc::Receiver<Event<E>>,
    next: AtomicU64,
}

impl<C, E> UiLink<C, E> {
    /// Never blocks. If the logic no longer exists, the command is dropped and `poll` reflects it.
    pub fn send(&self, cmd: C) -> RequestId {
        let id = RequestId(self.next.fetch_add(1, Ordering::Relaxed));
        if self.commands.send(Request { id, cmd }).is_err() {
            log::warn!("command dropped: the target task has finished");
        }
        id
    }

    /// Delivers the pending events until there are none left or the budget is spent.
    pub fn poll(&mut self, budget: Duration, mut handle: impl FnMut(Event<E>)) -> Poll {
        let start = Instant::now();
        loop {
            match self.events.try_recv() {
                Ok(event) => handle(event),
                Err(mpsc::error::TryRecvError::Empty) => return Poll::Idle,
                Err(mpsc::error::TryRecvError::Disconnected) => return Poll::Closed,
            }
            if start.elapsed() >= budget {
                return Poll::More;
            }
        }
    }
}

pub struct WorkerLink<C, E> {
    commands: mpsc::UnboundedReceiver<Request<C>>,
    emitter: Emitter<E>,
}

impl<C, E> WorkerLink<C, E> {
    /// `None` when the interface has closed the connection.
    pub async fn recv(&mut self) -> Option<Request<C>> {
        self.commands.recv().await
    }

    pub fn blocking_recv(&mut self) -> Option<Request<C>> {
        self.commands.blocking_recv()
    }

    /// The next command if one has already arrived, without waiting.
    pub fn try_recv(&mut self) -> Option<Request<C>> {
        self.commands.try_recv().ok()
    }

    pub fn emitter(&self) -> Emitter<E> {
        self.emitter.clone()
    }
}

pub struct Emitter<E> {
    events: mpsc::Sender<Event<E>>,
    waker: Waker,
}

impl<E> Clone for Emitter<E> {
    fn clone(&self) -> Self {
        Self {
            events: self.events.clone(),
            waker: Arc::clone(&self.waker),
        }
    }
}

impl<E> Emitter<E> {
    pub async fn send(&self, id: RequestId, body: E) -> Result<(), Closed> {
        let result = self.events.send(Event { id, body }).await;
        (self.waker)();
        result.map_err(|_| Closed)
    }

    /// For our own threads, outside tokio.
    pub fn blocking_send(&self, id: RequestId, body: E) -> Result<(), Closed> {
        let result = self.events.blocking_send(Event { id, body });
        (self.waker)();
        result.map_err(|_| Closed)
    }
}

/// Cancellable operations grouped by slot: starting one cancels the previous one in the same slot.
/// Dropping it (closing the connection) cancels everything.
#[derive(Debug)]
pub struct Slots<K> {
    running: HashMap<K, CancellationToken>,
}

impl<K> Default for Slots<K> {
    fn default() -> Self {
        Self {
            running: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash> Slots<K> {
    pub fn begin(&mut self, slot: K) -> CancellationToken {
        let token = CancellationToken::new();
        if let Some(previous) = self.running.insert(slot, token.clone()) {
            previous.cancel();
        }
        token
    }

    pub fn cancel(&mut self, slot: &K) {
        if let Some(token) = self.running.remove(slot) {
            token.cancel();
        }
    }
}

impl<K> Drop for Slots<K> {
    fn drop(&mut self) {
        for token in self.running.values() {
            token.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test]
    async fn roundtrip_wakes_the_ui() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let waker: Waker = {
            let wakes = Arc::clone(&wakes);
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };
        let (mut ui, mut worker) = link::<u32, u32>(8, waker);
        let id = ui.send(20);
        let request = worker.recv().await.unwrap();
        assert_eq!(request.id, id);
        worker
            .emitter()
            .send(request.id, request.cmd + 1)
            .await
            .unwrap();
        let mut got = Vec::new();
        let state = ui.poll(Duration::from_secs(1), |e| got.push((e.id, e.body)));
        assert_eq!((state, got), (Poll::Idle, vec![(id, 21)]));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        drop(worker);
        assert_eq!(ui.poll(Duration::from_secs(1), |_| {}), Poll::Closed);
    }

    #[tokio::test]
    async fn full_channel_applies_backpressure() {
        let (mut ui, worker) = link::<(), u32>(2, Arc::new(|| {}));
        let id = ui.send(());
        let emitter = worker.emitter();
        emitter.send(id, 1).await.unwrap();
        emitter.send(id, 2).await.unwrap();
        let blocked = tokio::time::timeout(Duration::from_millis(20), emitter.send(id, 3)).await;
        assert!(blocked.is_err());
        // With a zero budget a single event is read and it reports that there are more.
        assert_eq!(ui.poll(Duration::ZERO, |_| {}), Poll::More);
        emitter.send(id, 3).await.unwrap();
    }

    #[test]
    fn a_new_operation_cancels_the_previous_one() {
        let mut slots = Slots::default();
        let a = slots.begin("scan");
        let other = slots.begin("value");
        let b = slots.begin("scan");
        assert!(a.is_cancelled() && !b.is_cancelled() && !other.is_cancelled());
        slots.cancel(&"scan");
        assert!(b.is_cancelled());
        drop(slots);
        assert!(other.is_cancelled());
    }
}
