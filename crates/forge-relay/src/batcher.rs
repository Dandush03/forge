//! Ingress group commit: many verified requests, one durable insert.
//!
//! Every verified request is handed to the process's [`Batcher`] and waits
//! for its answer. The batcher takes the first waiting request, gathers the
//! ones that arrive with it, writes them all in **one** statement (one
//! round trip, one commit: [`forge_jobs::JobQueue::enqueue_bulk`]) and then
//! answers each of them. A request is answered `Ok` only once the statement
//! that holds its row has committed, so a `200` still means "this request is
//! durably stored"; a batch that fails answers every one of its requests
//! with the error, and nothing of it is stored.
//!
//! How a batch forms:
//!
//! - **Idle**: a request that arrives while a flush slot is free is written
//!   at once, alone or with whatever is already waiting. No timer delays a
//!   quiet request (with the default `window` of zero).
//! - **Busy**: up to `max_in_flight` batches are written at a time (the
//!   ingress pool's connections). While every slot is busy, arriving
//!   requests queue up and leave together in the next batch, so the batch
//!   size follows the load, bounded by `max_requests` and `max_bytes`.
//! - **Window**: a non-zero `window` makes the first request of a batch
//!   wait up to that long for company even when a slot is free: fewer,
//!   larger commits for a little latency.
//!
//! A request that gives up (its `enqueue_timeout` passed) before its batch
//! is written is dropped from the batch rather than stored after its `503`.
//! One that gives up while its batch is being written may still be stored:
//! the sender's retry is then a duplicate, as at-least-once allows.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use forge_jobs::{EnqueueRequest, Storage};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::time::Instant;

use crate::metrics::IngressCommits;

/// How batches are formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchLimits {
    /// How long the first request of a batch waits for others while a flush
    /// slot is free. Zero: it never waits.
    pub window: Duration,
    /// Most requests in one batch.
    pub max_requests: usize,
    /// A batch stops taking requests once its bodies add up to this many
    /// bytes (a single larger request still goes, alone).
    pub max_bytes: usize,
    /// Batches being written at once.
    pub max_in_flight: usize,
}

/// Why a request was not acknowledged. Each one is answered `503`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SubmitError {
    /// The batch holding the request was not committed; nothing of it was
    /// stored.
    #[error("batch not committed: {0}")]
    Failed(String),
    /// The request was not committed within its deadline.
    #[error("not committed within the enqueue deadline")]
    Timeout,
    /// The batcher is no longer running.
    #[error("the batcher has stopped")]
    Stopped,
}

/// What a flush returns.
pub type FlushFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// Writes one batch durably, all or nothing.
pub type FlushFn = Arc<dyn Fn(Vec<EnqueueRequest>) -> FlushFuture + Send + Sync>;

struct Pending {
    req: EnqueueRequest,
    bytes: usize,
    done: oneshot::Sender<Result<(), SubmitError>>,
}

/// The handle every ingress handler submits through. Cheap to clone.
#[derive(Clone)]
pub struct Batcher {
    tx: mpsc::Sender<Pending>,
    deadline: Duration,
}

impl std::fmt::Debug for Batcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Batcher")
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

impl Batcher {
    /// A batcher that writes through `storage` (one `enqueue_bulk` per
    /// batch), counting its commits in `commits`. Each request waits at
    /// most `deadline` for its answer.
    #[must_use]
    pub fn for_storage(
        storage: Storage,
        limits: BatchLimits,
        deadline: Duration,
        commits: Arc<IngressCommits>,
    ) -> Self {
        let flush: FlushFn = Arc::new(move |reqs: Vec<EnqueueRequest>| {
            let storage = storage.clone();
            let commits = commits.clone();
            Box::pin(async move {
                let n = reqs.len();
                let outcomes = storage
                    .jobs
                    .enqueue_bulk(reqs)
                    .await
                    .map_err(|e| e.to_string())?;
                if outcomes.len() != n {
                    return Err(format!("{} outcomes for {n} requests", outcomes.len()));
                }
                commits.record(n);
                Ok(())
            })
        });
        Self::start(limits, deadline, deadline, flush)
    }

    /// A batcher that writes each batch with `flush`, abandoning a flush
    /// after `flush_timeout`. Spawns the batching task, which runs until
    /// every clone of the handle is dropped and the last batch is answered.
    #[must_use]
    pub fn start(
        limits: BatchLimits,
        deadline: Duration,
        flush_timeout: Duration,
        flush: FlushFn,
    ) -> Self {
        let capacity = limits
            .max_requests
            .max(1)
            .saturating_mul(limits.max_in_flight.max(1))
            .saturating_mul(4)
            .min(65_536);
        let (tx, rx) = mpsc::channel(capacity);
        tokio::spawn(run(rx, limits, flush_timeout, flush));
        Self { tx, deadline }
    }

    /// Store `req` (whose body is `bytes` long) with the next batch and wait
    /// until that batch has committed, failed, or the deadline passed.
    pub async fn submit(&self, req: EnqueueRequest, bytes: usize) -> Result<(), SubmitError> {
        let (done, answer) = oneshot::channel();
        let wait = async {
            self.tx
                .send(Pending { req, bytes, done })
                .await
                .map_err(|_| SubmitError::Stopped)?;
            answer.await.map_err(|_| SubmitError::Stopped)?
        };
        tokio::time::timeout(self.deadline, wait)
            .await
            .unwrap_or(Err(SubmitError::Timeout))
    }
}

struct Batch {
    pending: Vec<Pending>,
    bytes: usize,
}

impl Batch {
    fn push(&mut self, p: Pending) {
        self.bytes = self.bytes.saturating_add(p.bytes);
        self.pending.push(p);
    }

    fn full(&self, limits: &BatchLimits) -> bool {
        self.pending.len() >= limits.max_requests.max(1) || self.bytes >= limits.max_bytes
    }
}

async fn run(
    mut rx: mpsc::Receiver<Pending>,
    limits: BatchLimits,
    flush_timeout: Duration,
    flush: FlushFn,
) {
    let slots = Arc::new(Semaphore::new(limits.max_in_flight.max(1)));
    while let Some(first) = rx.recv().await {
        let mut batch = Batch {
            pending: Vec::new(),
            bytes: 0,
        };
        batch.push(first);
        let mut open = true;
        if !limits.window.is_zero() {
            let until = Instant::now() + limits.window;
            while open && !batch.full(&limits) {
                tokio::select! {
                    item = rx.recv() => match item {
                        Some(p) => batch.push(p),
                        None => open = false,
                    },
                    () = tokio::time::sleep_until(until) => break,
                }
            }
        }
        let Some(permit) = take_slot(&slots, &mut rx, &mut batch, &limits, open).await else {
            return;
        };
        while !batch.full(&limits) {
            match rx.try_recv() {
                Ok(p) => batch.push(p),
                Err(_) => break,
            }
        }
        // Requests that already gave up are not stored after their 503.
        batch.pending.retain(|p| !p.done.is_closed());
        if batch.pending.is_empty() {
            continue;
        }
        tokio::spawn(write(batch.pending, flush.clone(), flush_timeout, permit));
    }
}

/// Wait for a free flush slot, adding the requests that arrive meanwhile.
async fn take_slot(
    slots: &Arc<Semaphore>,
    rx: &mut mpsc::Receiver<Pending>,
    batch: &mut Batch,
    limits: &BatchLimits,
    mut open: bool,
) -> Option<OwnedSemaphorePermit> {
    loop {
        if !open || batch.full(limits) {
            return slots.clone().acquire_owned().await.ok();
        }
        tokio::select! {
            biased;
            permit = slots.clone().acquire_owned() => return permit.ok(),
            item = rx.recv() => match item {
                Some(p) => batch.push(p),
                None => open = false,
            },
        }
    }
}

/// Write one batch and answer each of its requests with the result.
async fn write(
    pending: Vec<Pending>,
    flush: FlushFn,
    flush_timeout: Duration,
    permit: OwnedSemaphorePermit,
) {
    let (reqs, waiters): (Vec<_>, Vec<_>) = pending.into_iter().map(|p| (p.req, p.done)).unzip();
    let result = match tokio::time::timeout(flush_timeout, flush(reqs)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(SubmitError::Failed(e)),
        Err(_) => Err(SubmitError::Timeout),
    };
    drop(permit);
    for waiter in waiters {
        let _ = waiter.send(result.clone());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test assertions")]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    const SECS_5: Duration = Duration::from_secs(5);

    const LIMITS: BatchLimits = BatchLimits {
        window: Duration::ZERO,
        max_requests: 64,
        max_bytes: 1 << 20,
        max_in_flight: 1,
    };

    /// Records every batch it is given; fails when `fail` is set; each
    /// flush takes `delay`.
    #[derive(Default)]
    struct Sink {
        batches: Mutex<Vec<Vec<u64>>>,
        fail: AtomicBool,
    }

    fn sink_flush(sink: &Arc<Sink>, delay: Duration) -> FlushFn {
        let sink = sink.clone();
        Arc::new(move |reqs: Vec<EnqueueRequest>| {
            let sink = sink.clone();
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                if sink.fail.load(Ordering::SeqCst) {
                    return Err("storage refused the batch".to_owned());
                }
                let ns = reqs
                    .iter()
                    .map(|r| r.payload["n"].as_u64().unwrap())
                    .collect();
                sink.batches.lock().unwrap().push(ns);
                Ok(())
            })
        })
    }

    fn req(n: u64) -> EnqueueRequest {
        EnqueueRequest::new("k", serde_json::json!({ "n": n })).on_queue("q")
    }

    async fn submit_all(b: &Batcher, ns: std::ops::Range<u64>) -> Vec<Result<(), SubmitError>> {
        let tasks: Vec<_> = ns
            .map(|n| {
                let b = b.clone();
                tokio::spawn(async move { b.submit(req(n), 10).await })
            })
            .collect();
        let mut out = Vec::new();
        for t in tasks {
            out.push(t.await.unwrap());
        }
        out
    }

    #[tokio::test]
    async fn a_quiet_request_is_written_at_once_and_alone() {
        let sink = Arc::new(Sink::default());
        let b = Batcher::start(LIMITS, SECS_5, SECS_5, sink_flush(&sink, Duration::ZERO));
        let started = std::time::Instant::now();
        assert_eq!(b.submit(req(1), 10).await, Ok(()));
        assert!(started.elapsed() < Duration::from_millis(200));
        assert_eq!(*sink.batches.lock().unwrap(), vec![vec![1]]);
    }

    #[tokio::test]
    async fn requests_arriving_while_the_slot_is_busy_share_the_next_commit() {
        let sink = Arc::new(Sink::default());
        let b = Batcher::start(
            LIMITS,
            SECS_5,
            SECS_5,
            sink_flush(&sink, Duration::from_millis(100)),
        );
        let results = submit_all(&b, 0..20).await;
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        let batches = sink.batches.lock().unwrap().clone();
        let mut all: Vec<u64> = batches.iter().flatten().copied().collect();
        all.sort_unstable();
        assert_eq!(all, (0..20).collect::<Vec<_>>(), "each exactly once");
        assert!(batches.len() < 20, "batched: {batches:?}");
    }

    #[tokio::test]
    async fn a_failed_batch_fails_every_request_in_it_and_claims_none() {
        let sink = Arc::new(Sink::default());
        sink.fail.store(true, Ordering::SeqCst);
        let limits = BatchLimits {
            window: Duration::from_millis(200),
            ..LIMITS
        };
        let b = Batcher::start(limits, SECS_5, SECS_5, sink_flush(&sink, Duration::ZERO));
        let results = submit_all(&b, 0..10).await;
        assert_eq!(results.len(), 10);
        for r in &results {
            assert!(matches!(r, Err(SubmitError::Failed(_))), "{r:?}");
        }
        assert!(sink.batches.lock().unwrap().is_empty());
        // The batcher keeps serving once storage recovers.
        sink.fail.store(false, Ordering::SeqCst);
        assert_eq!(b.submit(req(99), 10).await, Ok(()));
    }

    #[tokio::test]
    async fn the_deadline_is_honoured_and_a_request_that_gave_up_is_not_written() {
        let sink = Arc::new(Sink::default());
        // One slot, held 600 ms by the first batch; the deadline is 300 ms.
        let b = Batcher::start(
            LIMITS,
            Duration::from_millis(300),
            SECS_5,
            sink_flush(&sink, Duration::from_millis(600)),
        );
        let first = {
            let b = b.clone();
            tokio::spawn(async move { b.submit(req(1), 10).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = std::time::Instant::now();
        assert_eq!(b.submit(req(2), 10).await, Err(SubmitError::Timeout));
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_millis(250) && waited < Duration::from_millis(500),
            "{waited:?}"
        );
        // Request 1 gave up while being written: it may still be stored.
        assert_eq!(first.await.unwrap(), Err(SubmitError::Timeout));
        // Let the slow first flush finish; request 2 gave up before its
        // batch was written, so it must never be.
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(*sink.batches.lock().unwrap(), vec![vec![1]]);
    }

    #[tokio::test]
    async fn batches_respect_the_request_and_byte_limits() {
        let sink = Arc::new(Sink::default());
        let limits = BatchLimits {
            window: Duration::from_millis(200),
            max_requests: 4,
            max_bytes: 25,
            max_in_flight: 4,
        };
        let b = Batcher::start(limits, SECS_5, SECS_5, sink_flush(&sink, Duration::ZERO));
        // 10 bytes each: a batch is full at 3 requests (30 >= 25).
        let results = submit_all(&b, 0..9).await;
        assert!(results.iter().all(Result::is_ok));
        let batches = sink.batches.lock().unwrap().clone();
        assert!(batches.iter().all(|b| b.len() <= 3), "{batches:?}");
        assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 9);
    }
}
