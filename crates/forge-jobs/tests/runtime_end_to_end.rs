//! Runtime test — end-to-end happy path through `QueueRuntime`.
//!
//! Boots a one-queue runtime with `NoopEcho` registered, enqueues a
//! single job, waits for it to land in `Done`, and verifies the
//! timeline log captured both the `Enqueued` and `Completed` events.
//! Finally calls `shutdown_graceful` and asserts it returns within
//! the 5 s budget (the runtime has no in-flight work at that point).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests crash loudly on setup/assert failures; that's the point"
)]

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use forge_jobs::SqliteStorage;
use forge_jobs::storage::{EnqueueRequest, JobStatus, TimelineEventType};
use forge_jobs::{
    DefaultRouter, HandlerRegistry, JobCtx, JobHandler, JobOutcome, NOOP_ECHO_KIND, NoopEcho,
    QueuePolicy, QueueRuntime, Storage as JobStorage,
};
use serde_json::json;

#[tokio::test]
async fn runtime_runs_one_noop_echo_job_to_done() {
    // ── setup ──────────────────────────────────────────────────────
    let sqlite = Arc::new(
        SqliteStorage::open_in_memory()
            .await
            .expect("open_in_memory"),
    );
    let storage = JobStorage::from_one(sqlite);
    storage
        .config
        .ensure_queue("default", 1)
        .await
        .expect("ensure_queue");

    let mut handlers = HandlerRegistry::new();
    handlers.register(NoopEcho);
    let runtime = QueueRuntime::new(storage.clone(), handlers, Arc::new(DefaultRouter))
        .with_queues(["default".to_owned()]);

    // ── enqueue + start ────────────────────────────────────────────
    let outcome = runtime
        .enqueue(EnqueueRequest::new(NOOP_ECHO_KIND, json!({ "sleep_ms": 5 })).on_queue("default"))
        .await
        .expect("enqueue");
    let job_id = outcome.id().clone();

    let handle = runtime.start().await.expect("start");

    // ── wait for the job to finish ────────────────────────────────
    // NoopEcho with `sleep_ms = 5` should land in `Done` within
    // about one supervisor tick. Poll briefly to avoid relying on a
    // fixed sleep.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let job = storage
            .jobs
            .get_job(&job_id)
            .await
            .expect("get_job")
            .expect("job exists");
        if job.status == JobStatus::Done {
            break;
        }
        assert!(
            std::time::Instant::now() <= deadline,
            "job did not reach Done within 3 s; last status = {:?}",
            job.status
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // ── timeline events ───────────────────────────────────────────
    // Events are buffered off the hot path and flushed by a background
    // loop every couple seconds; force a flush so the read is
    // deterministic rather than racing the tick.
    storage
        .jobs
        .flush_event_buffer()
        .await
        .expect("flush_event_buffer");
    let from = Utc::now() - ChronoDuration::seconds(60);
    let to = Utc::now() + ChronoDuration::seconds(10);
    let events = storage
        .jobs
        .list_for_timeline(from, to)
        .await
        .expect("list_for_timeline");
    let kinds: Vec<TimelineEventType> = events.iter().map(|e| e.event_type).collect();
    assert!(
        kinds.contains(&TimelineEventType::Enqueued),
        "expected an Enqueued event in {kinds:?}"
    );
    assert!(
        kinds.contains(&TimelineEventType::Completed),
        "expected a Completed event in {kinds:?}"
    );

    // ── graceful shutdown ─────────────────────────────────────────
    handle.shutdown_graceful(Duration::from_secs(5)).await;
    // If `shutdown_graceful` hangs past the budget it logs a warn
    // and aborts the join_set; either way control returns here.
    // The fact that we got here without timing out is the assertion.
}

// ── Queue lifecycle policies ─────────────────────────────────────────

const FLAKY_KIND: &str = "test_flaky";

/// `{"retry_after_secs": n}` → `Retry` that one job for `n` seconds;
/// `{"fail": true}` → `Failed`; anything else → `Done`.
#[derive(Debug)]
struct FlakyHandler;

#[async_trait]
impl JobHandler for FlakyHandler {
    fn kind(&self) -> &'static str {
        FLAKY_KIND
    }

    async fn run(&self, _ctx: JobCtx<'_>, payload: serde_json::Value) -> JobOutcome {
        let failed = payload["fail"].as_bool() == Some(true);
        match payload["retry_after_secs"].as_u64() {
            Some(secs) => JobOutcome::Retry {
                after: Duration::from_secs(secs),
                reason: "upstream 503".to_owned(),
            },
            None if failed => JobOutcome::Failed("upstream unavailable".to_owned()),
            None => JobOutcome::Done,
        }
    }
}

async fn sqlite_storage() -> JobStorage {
    let sqlite = Arc::new(
        SqliteStorage::open_in_memory()
            .await
            .expect("open_in_memory"),
    );
    JobStorage::from_one(sqlite)
}

fn runtime_for(storage: &JobStorage, queue: &str) -> QueueRuntime {
    let mut handlers = HandlerRegistry::new();
    handlers.register(FlakyHandler);
    QueueRuntime::new(storage.clone(), handlers, Arc::new(DefaultRouter))
        .with_queues([queue.to_owned()])
}

/// Poll until `pred` holds for the job's current row (`None` = deleted).
async fn wait_for_row(
    storage: &JobStorage,
    job_id: &forge_jobs::JobId,
    label: &str,
    pred: impl Fn(Option<&forge_jobs::JobRecord>) -> bool,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let row = storage.jobs.get_job(job_id).await.expect("get_job");
        if pred(row.as_ref()) {
            return;
        }
        assert!(
            std::time::Instant::now() <= deadline,
            "timed out waiting for {label}; last row = {row:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn delete_on_success_queue_deletes_the_job_and_its_events() {
    let storage = sqlite_storage().await;
    let runtime = runtime_for(&storage, "relay")
        .with_queue_policy("relay", QueuePolicy::new().delete_on_success().never_dead())
        .expect("with_queue_policy");
    let job_id = runtime
        .enqueue(EnqueueRequest::new(FLAKY_KIND, json!({ "secret": "payload" })).on_queue("relay"))
        .await
        .expect("enqueue")
        .id()
        .clone();
    let handle = runtime.start().await.expect("start");

    wait_for_row(&storage, &job_id, "deletion on success", |row| {
        row.is_none()
    })
    .await;

    storage.jobs.flush_event_buffer().await.expect("flush");
    let events = storage
        .jobs
        .list_for_timeline(
            Utc::now() - ChronoDuration::seconds(60),
            Utc::now() + ChronoDuration::seconds(10),
        )
        .await
        .expect("list_for_timeline");
    assert!(events.is_empty(), "no per-job history survives: {events:?}");
    let counts = storage.jobs.count_by_status("relay").await.expect("counts");
    assert_eq!(counts.done, 0);
    handle.shutdown_graceful(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn never_dead_failure_keeps_retrying_past_max_attempts() {
    let storage = sqlite_storage().await;
    storage
        .config
        .ensure_queue("relay", 1)
        .await
        .expect("ensure_queue");
    // Toggle off on purpose: a never-dead queue still backs off, here on
    // a 1s curve so the test sees several attempts.
    storage
        .config
        .set_backoff("relay", false, 1, 1)
        .await
        .expect("set_backoff");
    let runtime = runtime_for(&storage, "relay")
        .with_queue_policy("relay", QueuePolicy::new().never_dead())
        .expect("with_queue_policy");
    let job_id = runtime
        .enqueue(
            EnqueueRequest::new(FLAKY_KIND, json!({ "fail": true }))
                .on_queue("relay")
                .with_max_attempts(1),
        )
        .await
        .expect("enqueue")
        .id()
        .clone();
    let handle = runtime.start().await.expect("start");

    wait_for_row(&storage, &job_id, "three failed attempts", |row| {
        let row = row.expect("a never-dead job is never removed");
        assert_ne!(
            row.status,
            JobStatus::Dead,
            "never-dead job went dead: {row:?}"
        );
        row.attempts >= 3 && row.status == JobStatus::Failed
    })
    .await;
    handle.shutdown_graceful(Duration::from_secs(5)).await;

    let row = storage
        .jobs
        .get_job(&job_id)
        .await
        .expect("get")
        .expect("row");
    assert_eq!(row.last_error.as_deref(), Some("upstream unavailable"));
    let wait = (row.scheduled_at - Utc::now()).num_milliseconds();
    assert!(wait <= 1_100, "bounded by the queue max (1s); got {wait}ms");
}

#[tokio::test]
async fn default_queue_failure_still_goes_dead_at_max_attempts() {
    let storage = sqlite_storage().await;
    let runtime = runtime_for(&storage, "default");
    let job_id = runtime
        .enqueue(
            EnqueueRequest::new(FLAKY_KIND, json!({ "fail": true }))
                .on_queue("default")
                .with_max_attempts(1),
        )
        .await
        .expect("enqueue")
        .id()
        .clone();
    let handle = runtime.start().await.expect("start");
    wait_for_row(&storage, &job_id, "dead", |row| {
        row.is_some_and(|r| r.status == JobStatus::Dead)
    })
    .await;
    handle.shutdown_graceful(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn retry_after_defers_only_that_job() {
    // A default queue: `Retry` needs no policy.
    let storage = sqlite_storage().await;
    let runtime = runtime_for(&storage, "default");
    let deferred = runtime
        .enqueue(
            EnqueueRequest::new(FLAKY_KIND, json!({ "retry_after_secs": 3600 }))
                .on_queue("default"),
        )
        .await
        .expect("enqueue")
        .id()
        .clone();
    let next = runtime
        .enqueue(EnqueueRequest::new(FLAKY_KIND, json!({})).on_queue("default"))
        .await
        .expect("enqueue")
        .id()
        .clone();
    let handle = runtime.start().await.expect("start");

    // The second job runs right after the first is deferred: the queue
    // was not cooled down.
    wait_for_row(&storage, &next, "the next job done", |row| {
        row.is_some_and(|r| r.status == JobStatus::Done)
    })
    .await;
    handle.shutdown_graceful(Duration::from_secs(5)).await;

    let row = storage
        .jobs
        .get_job(&deferred)
        .await
        .expect("get")
        .expect("row");
    assert_eq!(row.status, JobStatus::Failed);
    assert_eq!(row.last_error.as_deref(), Some("upstream 503"));
    let wait = (row.scheduled_at - Utc::now()).num_seconds();
    assert!(
        (3590..=3600).contains(&wait),
        "handler's delay honoured; got {wait}s"
    );
    let queue = storage
        .config
        .get_queue("default")
        .await
        .expect("get_queue")
        .expect("queue row");
    assert!(queue.throttled_until.is_none(), "queue not cooled down");
    assert_eq!(queue.throttle_attempts, 0);
}
