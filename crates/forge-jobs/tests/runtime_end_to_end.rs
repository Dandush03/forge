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

// ── Batched worker (`with_claim_batch`) ──────────────────────────────

const GAUGED_KIND: &str = "test_gauged";

/// Sleeps `sleep_ms`, recording how many jobs run at once; `{"fail":
/// true}` → `Failed`; `{"wait_cancel": true}` → runs until cancelled.
#[derive(Debug, Default)]
struct Gauge {
    running: std::sync::atomic::AtomicUsize,
    peak: std::sync::atomic::AtomicUsize,
}

#[derive(Debug)]
struct GaugedHandler(Arc<Gauge>);

#[async_trait]
impl JobHandler for GaugedHandler {
    fn kind(&self) -> &'static str {
        GAUGED_KIND
    }

    async fn run(&self, ctx: JobCtx<'_>, payload: serde_json::Value) -> JobOutcome {
        use std::sync::atomic::Ordering;
        let now = self.0.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.0.peak.fetch_max(now, Ordering::SeqCst);
        if payload["wait_cancel"].as_bool() == Some(true) {
            ctx.cancel.cancelled().await;
        } else {
            tokio::time::sleep(Duration::from_millis(
                payload["sleep_ms"].as_u64().unwrap_or(0),
            ))
            .await;
        }
        self.0.running.fetch_sub(1, Ordering::SeqCst);
        if payload["fail"].as_bool() == Some(true) || ctx.cancel.is_cancelled() {
            JobOutcome::Failed("upstream unavailable".to_owned())
        } else {
            JobOutcome::Done
        }
    }
}

async fn batched_runtime(
    storage: &JobStorage,
    workers: i32,
    max_claim: usize,
) -> (QueueRuntime, Arc<Gauge>) {
    storage
        .config
        .ensure_queue("relay", workers)
        .await
        .expect("ensure_queue");
    storage
        .config
        .set_max_workers("relay", workers)
        .await
        .expect("set_max_workers");
    let gauge = Arc::new(Gauge::default());
    let mut handlers = HandlerRegistry::new();
    handlers.register(GaugedHandler(gauge.clone()));
    let runtime = QueueRuntime::new(storage.clone(), handlers, Arc::new(DefaultRouter))
        .with_queues(["relay".to_owned()])
        .with_claim_batch("relay", max_claim)
        .with_queue_policy("relay", QueuePolicy::new().delete_on_success().never_dead())
        .expect("with_queue_policy");
    (runtime, gauge)
}

#[tokio::test]
async fn batched_queue_keeps_its_concurrency_deletes_successes_and_keeps_failures() {
    let storage = sqlite_storage().await;
    let (runtime, gauge) = batched_runtime(&storage, 4, 3).await;
    let mut ok = Vec::new();
    for _ in 0..30 {
        let req = EnqueueRequest::new(GAUGED_KIND, json!({ "sleep_ms": 20 })).on_queue("relay");
        ok.push(runtime.enqueue(req).await.expect("enqueue").id().clone());
    }
    let failing = runtime
        .enqueue(EnqueueRequest::new(GAUGED_KIND, json!({ "fail": true })).on_queue("relay"))
        .await
        .expect("enqueue")
        .id()
        .clone();
    let handle = runtime.start().await.expect("start");

    for id in &ok {
        wait_for_row(&storage, id, "deletion on success", |row| row.is_none()).await;
    }
    wait_for_row(&storage, &failing, "a kept failure", |row| {
        row.is_some_and(|r| r.status == JobStatus::Failed && r.process_id.is_none())
    })
    .await;
    handle.shutdown_graceful(Duration::from_secs(5)).await;

    let peak = gauge.peak.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        (2..=4).contains(&peak),
        "in flight never above max_workers = 4 (and batched); peak {peak}"
    );
    let row = storage.jobs.get_job(&failing).await.unwrap().unwrap();
    assert_eq!(row.last_error.as_deref(), Some("upstream unavailable"));
    assert_eq!(row.attempts, 1);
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
}

#[tokio::test]
async fn batched_queue_honours_an_in_process_cancel() {
    let storage = sqlite_storage().await;
    let (runtime, _gauge) = batched_runtime(&storage, 2, 8).await;
    let job_id = runtime
        .enqueue(EnqueueRequest::new(GAUGED_KIND, json!({ "wait_cancel": true })).on_queue("relay"))
        .await
        .expect("enqueue")
        .id()
        .clone();
    let handle = runtime.start().await.expect("start");
    wait_for_row(&storage, &job_id, "running", |row| {
        row.is_some_and(|r| r.status == JobStatus::InProgress)
    })
    .await;
    // The batched worker registers its jobs in the same cancel registry.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !handle.request_cancel(&job_id) {
        assert!(std::time::Instant::now() < deadline, "job never registered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_for_row(&storage, &job_id, "dead by user cancel", |row| {
        row.is_some_and(|r| r.status == JobStatus::Dead)
    })
    .await;
    let row = storage.jobs.get_job(&job_id).await.unwrap().unwrap();
    assert_eq!(row.last_error.as_deref(), Some("cancelled by user"));
    handle.shutdown_graceful(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn a_paused_batched_queue_claims_nothing_and_resumes_when_unpaused() {
    let storage = sqlite_storage().await;
    let (runtime, gauge) = batched_runtime(&storage, 2, 8).await;
    storage
        .config
        .set_paused("relay", true)
        .await
        .expect("pause");
    let handle = runtime.start().await.expect("start");
    let mut ids = Vec::new();
    for _ in 0..5 {
        let req = EnqueueRequest::new(GAUGED_KIND, json!({})).on_queue("relay");
        ids.push(
            storage
                .jobs
                .enqueue(req)
                .await
                .expect("enqueue")
                .id()
                .clone(),
        );
    }
    // Two supervisor ticks and several wakes: nothing is claimed.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    for id in &ids {
        let row = storage.jobs.get_job(id).await.unwrap().expect("row");
        assert_eq!(row.status, JobStatus::Pending, "paused: not claimed");
    }
    assert_eq!(gauge.peak.load(std::sync::atomic::Ordering::SeqCst), 0);

    storage
        .config
        .set_paused("relay", false)
        .await
        .expect("unpause");
    for id in &ids {
        wait_for_row(&storage, id, "delivery after unpause", |row| row.is_none()).await;
    }
    handle.shutdown_graceful(Duration::from_secs(5)).await;
}
