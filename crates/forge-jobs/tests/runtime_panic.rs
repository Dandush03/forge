//! A handler that panics is finalized as a failure (and retried), on a per-slot worker
//! and on the batched worker, instead of leaving its row `in_progress`
//! with a heartbeat that never stops.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests crash loudly on setup/assert failures; that's the point"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use forge_jobs::SqliteStorage;
use forge_jobs::storage::{EnqueueRequest, JobStatus};
use forge_jobs::{
    DefaultRouter, HandlerRegistry, JobCtx, JobHandler, JobOutcome, QueueRuntime,
    Storage as JobStorage,
};
use serde_json::json;

const KIND: &str = "test_panics_once";

/// Panics on its first run, succeeds after.
#[derive(Debug, Default)]
struct PanicsOnce(AtomicBool);

#[async_trait]
impl JobHandler for PanicsOnce {
    fn kind(&self) -> &'static str {
        KIND
    }

    async fn run(&self, _ctx: JobCtx<'_>, _payload: serde_json::Value) -> JobOutcome {
        assert!(self.0.swap(true, Ordering::SeqCst), "handler bug");
        JobOutcome::Done
    }
}

async fn storage() -> JobStorage {
    let sqlite = Arc::new(SqliteStorage::open_in_memory().await.unwrap());
    let storage = JobStorage::from_one(sqlite);
    storage.config.ensure_queue("default", 1).await.unwrap();
    storage
}

async fn panic_is_finalized(batched: bool) {
    let storage = storage().await;
    let mut handlers = HandlerRegistry::new();
    handlers.register(PanicsOnce::default());
    let mut runtime = QueueRuntime::new(storage.clone(), handlers, Arc::new(DefaultRouter))
        .with_queues(["default".to_owned()]);
    if batched {
        runtime = runtime.with_claim_batch("default", 4);
    }
    let id = runtime
        .enqueue(EnqueueRequest::new(KIND, json!({})).on_queue("default"))
        .await
        .unwrap()
        .id()
        .clone();
    let handle = runtime.start().await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let row = loop {
        let row = storage.jobs.get_job(&id).await.unwrap().unwrap();
        // The panicked run is finalized as a failure; with no backoff the
        // retry runs at once and succeeds.
        if row.status == JobStatus::Done {
            break row;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "after a panic the row is still {:?}",
            row.status
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    handle.shutdown_graceful(Duration::from_secs(2)).await;
    assert_eq!(row.attempts, 2);
    assert!(
        row.error_history
            .iter()
            .any(|e| e.attempt == 1 && e.message.contains("handler panicked: handler bug")),
        "{:?}",
        row.error_history
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panic_on_a_slot_worker_is_finalized_as_failed() {
    panic_is_finalized(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panic_on_the_batched_worker_is_finalized_as_failed() {
    panic_is_finalized(true).await;
}
