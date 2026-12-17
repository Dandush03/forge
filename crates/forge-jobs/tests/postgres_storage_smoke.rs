//! End-to-end smoke tests for the Postgres storage adapter.
//!
//! Gated behind `--features postgres` — the default `cargo test` doesn't
//! compile or run these. Two ways to provide a Postgres (see `bootstrap`):
//!
//! - **testcontainers (default)** — each test starts its own ephemeral
//!   `postgres` container. Needs a reachable Docker daemon (set
//!   `DOCKER_HOST` for non-default sockets, e.g. colima). Isolated but
//!   slow (~5-10s per container).
//!
//!   ```text
//!   cargo test -p forge-jobs --features postgres --test postgres_storage_smoke
//!   ```
//!
//! - **external server (`TEST_DATABASE_URL`)** — point at a standing
//!   Postgres (the repo's `docker-compose.yml`, or the CI service). Each
//!   test creates and drops its own `forge_test_*` database, so parallel
//!   tests stay isolated. Much faster (no per-test container).
//!
//!   ```text
//!   docker compose up -d postgres
//!   TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5433/postgres \
//!     cargo test -p forge-jobs --features postgres --test postgres_storage_smoke
//!   ```

#![cfg(feature = "postgres")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests crash loudly on setup/assert failures; that's the point"
)]
#![allow(
    clippy::manual_let_else,
    reason = "match-on-EnqueueOutcome with a wildcard arm is the SemVer-safe shape for a `#[non_exhaustive]` enum; `let...else` would lose the named happy-path variant"
)]

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use forge_jobs::PostgresStorage;
use forge_jobs::QueuePolicy;
use forge_jobs::TimelineEventType;
use forge_jobs::storage::{
    ClaimPosition, CronStorage, DeleteOutcome, EnqueueOutcome, EnqueueRequest, FinalizeOutcome,
    HeartbeatStatus, JobQueue, JobStatus, NewCronSchedule, ProcessRegistry, QueueConfig,
};
use forge_jobs::{
    DefaultRouter, HandlerRegistry, JobCtx, JobHandler, JobId, JobOutcome, QueueHandle,
    QueueRuntime, Storage,
};
use serde_json::json;
use sqlx::Connection;
use sqlx::postgres::PgPoolOptions;
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::ContainerAsync;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use ulid::Ulid;

/// Open storage plus whatever keeps its database alive for the test.
///
/// Two modes:
/// - **Container** (default): an ephemeral `testcontainers` Postgres,
///   isolated per test by virtue of being its own container.
/// - **External** (`TEST_DATABASE_URL` set): a standing server (the
///   `docker-compose` Postgres / the CI service). Each test gets its own
///   freshly-created database so parallel tests stay isolated, dropped on
///   completion.
///
/// `storage` is declared before `_guard` so it (and its connection pool +
/// listener task) drops first, before the guard drops the database.
struct Bootstrapped {
    storage: Arc<PostgresStorage>,
    /// The test database's URL, for a second handle on it (another
    /// "process").
    url: String,
    _guard: TestDbGuard,
}

#[allow(
    dead_code,
    clippy::large_enum_variant,
    reason = "Container holds the testcontainers handle purely for its Drop (which stops the container) — never read. The size skew vs External is irrelevant for a per-test helper that constructs exactly one."
)]
enum TestDbGuard {
    /// Container teardown drops the whole server with the database.
    Container(ContainerAsync<Postgres>),
    /// A per-test database on a shared server; dropped on completion.
    External { admin_url: String, db: String },
}

impl Drop for TestDbGuard {
    fn drop(&mut self) {
        let Self::External { admin_url, db } = self else {
            return;
        };
        let admin_url = admin_url.clone();
        let db = db.clone();
        // Drop the per-test database on a dedicated OS thread with its own
        // runtime — we can't block on the test's runtime inside Drop, and
        // it may already be tearing down. `WITH (FORCE)` evicts any
        // lingering connection (e.g. the storage's listener) so the DROP
        // can't be blocked by one. Best-effort: a leaked test DB is
        // harmless and `docker compose down -v` resets the volume.
        let _ = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                if let Ok(pool) = PgPoolOptions::new().connect(&admin_url).await {
                    let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                        "DROP DATABASE IF EXISTS \"{db}\" WITH (FORCE)"
                    )))
                    .execute(&pool)
                    .await;
                    pool.close().await;
                }
            });
        })
        .join();
    }
}

/// Wait until the storage's background listener has issued its `LISTEN`: Postgres
/// drops a notification nobody listens for, and on a busy machine the listener can
/// take longer to connect than any fixed delay.
async fn listening(storage: &PostgresStorage) {
    for _ in 0..200 {
        let up: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
             WHERE datname = current_database() AND state = 'idle' AND query LIKE 'LISTEN %')",
        )
        .fetch_one(storage.pool())
        .await
        .unwrap();
        if up {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the listener never issued its LISTEN");
}

async fn bootstrap() -> Bootstrapped {
    match std::env::var("TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => bootstrap_external(&url).await,
        _ => bootstrap_container().await,
    }
}

/// Ephemeral container, one per test (the default, no env needed).
async fn bootstrap_container() -> Bootstrapped {
    let container = Postgres::default()
        .start()
        .await
        .expect("start postgres container");
    let port = container
        .get_host_port_ipv4(5432)
        .await
        .expect("container port");
    let url = format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres");
    let storage = Arc::new(
        PostgresStorage::open(&url, 10)
            .await
            .expect("open PostgresStorage"),
    );
    Bootstrapped {
        storage,
        url,
        _guard: TestDbGuard::Container(container),
    }
}

/// A fresh per-test database on the server `TEST_DATABASE_URL` points at
/// (the compose / CI Postgres). Creating a database per test keeps
/// parallel tests isolated on one shared server.
async fn bootstrap_external(admin_url: &str) -> Bootstrapped {
    // Unique, lowercase, valid-identifier db name. ULID is Crockford
    // base32 (upper); lowercased + the `forge_test_` prefix → a-z0-9_
    // starting with a letter, well under PG's 63-char identifier cap.
    let db = format!(
        "forge_test_{}",
        Ulid::generate().to_string().to_ascii_lowercase()
    );
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(admin_url)
        .await
        .expect("connect TEST_DATABASE_URL");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE \"{db}\"")))
        .execute(&admin)
        .await
        .expect("create per-test database");
    admin.close().await;

    let url = with_database(admin_url, &db);
    let storage = Arc::new(
        PostgresStorage::open(&url, 10)
            .await
            .expect("open PostgresStorage on per-test database"),
    );
    Bootstrapped {
        storage,
        url,
        _guard: TestDbGuard::External {
            admin_url: admin_url.to_owned(),
            db,
        },
    }
}

/// Swap the database name in a `postgres://…/<db>[?query]` URL.
fn with_database(base: &str, db: &str) -> String {
    let (pre, query) = base
        .split_once('?')
        .map_or((base, None), |(p, q)| (p, Some(q)));
    let slash = pre.rfind('/').expect("postgres URL has a path slash");
    let mut out = format!("{}/{db}", &pre[..slash]);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

#[tokio::test]
async fn describe_reports_backend_and_server_version() {
    let b = bootstrap().await;
    let info = b.storage.describe().await.unwrap();
    assert_eq!(info.backend, "postgres");
    let has_version = info
        .fields
        .iter()
        .any(|(k, v)| k == "server_version" && !v.is_empty());
    assert!(
        has_version,
        "server_version field missing: {:?}",
        info.fields
    );
}

#[tokio::test]
async fn enqueue_then_claim_returns_the_row() {
    let b = bootstrap().await;
    let req = EnqueueRequest::new("noop_echo", json!({ "x": 1 })).on_queue("gh");
    let outcome = b.storage.enqueue(req).await.unwrap();
    let id = match outcome {
        EnqueueOutcome::Enqueued(id) => id,
        _ => unreachable!(),
    };

    let claimed = b
        .storage
        .claim_next("gh", "w-0")
        .await
        .unwrap()
        .expect("claim");
    assert_eq!(claimed.id, id);
    assert_eq!(claimed.kind, "noop_echo");
    assert_eq!(claimed.status, JobStatus::InProgress);
    assert_eq!(claimed.attempts, 1);
    assert_eq!(claimed.process_id.as_deref(), Some("w-0"));
}

#[tokio::test]
async fn dedupe_returns_existing_active_id() {
    let b = bootstrap().await;
    let req = || {
        EnqueueRequest::new("noop_echo", json!({}))
            .on_queue("gh")
            .with_dedupe_key("dup-1")
    };
    let a = b.storage.enqueue(req()).await.unwrap();
    let c = b.storage.enqueue(req()).await.unwrap();
    assert!(matches!(a, EnqueueOutcome::Enqueued(_)));
    assert!(matches!(c, EnqueueOutcome::Deduped(_)));
    assert_eq!(a.id(), c.id());
}

#[tokio::test]
async fn claim_skips_future_scheduled_jobs() {
    let b = bootstrap().await;
    let future = Utc::now() + chrono::Duration::seconds(60);
    let _ = b
        .storage
        .enqueue(
            EnqueueRequest::new("noop_echo", json!({}))
                .on_queue("gh")
                .with_run_at(future),
        )
        .await
        .unwrap();
    assert!(b.storage.claim_next("gh", "w-0").await.unwrap().is_none());
}

#[tokio::test]
async fn finalize_done_marks_completed() {
    let b = bootstrap().await;
    let id = match b
        .storage
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
        .await
        .unwrap()
    {
        EnqueueOutcome::Enqueued(id) => id,
        _ => unreachable!(),
    };
    let _ = b.storage.claim_next("gh", "w-0").await.unwrap().unwrap();
    b.storage
        .finalize(&id, None, FinalizeOutcome::Done)
        .await
        .unwrap();
    let row = b.storage.get_job(&id).await.unwrap().unwrap();
    assert_eq!(row.status, JobStatus::Done);
    assert!(row.completed_at.is_some());
}

#[tokio::test]
async fn finalize_failed_appends_error_history() {
    let b = bootstrap().await;
    let id = match b
        .storage
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
        .await
        .unwrap()
    {
        EnqueueOutcome::Enqueued(id) => id,
        _ => unreachable!(),
    };
    let _ = b.storage.claim_next("gh", "w-0").await.unwrap().unwrap();
    b.storage
        .finalize(
            &id,
            None,
            FinalizeOutcome::Failed {
                retry_after: Duration::from_mins(1),
                message: "boom".into(),
            },
        )
        .await
        .unwrap();
    let row = b.storage.get_job(&id).await.unwrap().unwrap();
    assert_eq!(row.status, JobStatus::Failed);
    assert_eq!(row.last_error.as_deref(), Some("boom"));
    assert_eq!(row.error_history.len(), 1);
    assert_eq!(row.error_history[0].message, "boom");
}

#[tokio::test]
async fn retry_cycle_emits_balanced_events() {
    // Drive one job through claim → Throttled → re-claim → Done.
    // Event log should contain [Enqueued, Started, Retried, Started,
    // Completed]; the running diff converges to 0.
    let b = bootstrap().await;
    let id = match b
        .storage
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
        .await
        .unwrap()
    {
        EnqueueOutcome::Enqueued(id) => id,
        _ => unreachable!(),
    };
    let _ = b.storage.claim_next("gh", "w-0").await.unwrap().unwrap();
    b.storage
        .finalize(
            &id,
            None,
            FinalizeOutcome::Throttled {
                retry_after: Duration::from_millis(1),
                cool_down_queue: false,
            },
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    let _ = b.storage.claim_next("gh", "w-0").await.unwrap().unwrap();
    b.storage
        .finalize(&id, None, FinalizeOutcome::Done)
        .await
        .unwrap();
    // Events are buffered off the hot path; flush to read them back.
    b.storage.flush_event_buffer().await.unwrap();

    let now = Utc::now();
    let events = b
        .storage
        .list_for_timeline(
            now - chrono::Duration::seconds(60),
            now + chrono::Duration::seconds(60),
        )
        .await
        .unwrap();
    let kinds: Vec<TimelineEventType> = events.iter().map(|e| e.event_type).collect();
    assert_eq!(
        kinds,
        vec![
            TimelineEventType::Enqueued,
            TimelineEventType::Started,
            TimelineEventType::Retried,
            TimelineEventType::Started,
            TimelineEventType::Completed,
        ],
        "expected balanced retry sequence; got {kinds:?}",
    );
}

#[tokio::test]
async fn delete_cascades_to_queue_event_rows() {
    let b = bootstrap().await;
    let id = match b
        .storage
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
        .await
        .unwrap()
    {
        EnqueueOutcome::Enqueued(id) => id,
        _ => unreachable!(),
    };
    let _ = b.storage.claim_next("gh", "w-0").await.unwrap().unwrap();
    b.storage
        .finalize(&id, None, FinalizeOutcome::Done)
        .await
        .unwrap();
    // Flush buffered events so the cascade-delete has rows to clear.
    b.storage.flush_event_buffer().await.unwrap();

    let now = Utc::now();
    let pre = b
        .storage
        .list_for_timeline(
            now - chrono::Duration::seconds(60),
            now + chrono::Duration::seconds(60),
        )
        .await
        .unwrap();
    assert_eq!(pre.len(), 3);

    assert_ne!(
        b.storage.delete(&id).await.unwrap(),
        DeleteOutcome::NotFound
    );

    let post = b
        .storage
        .list_for_timeline(
            now - chrono::Duration::seconds(60),
            now + chrono::Duration::seconds(60),
        )
        .await
        .unwrap();
    assert!(
        post.is_empty(),
        "expected cascade-delete to clear events; got {post:?}",
    );
}

#[tokio::test]
async fn run_now_advances_pending_scheduled_at() {
    let b = bootstrap().await;
    let now = Utc::now();
    let id = match b
        .storage
        .enqueue(
            EnqueueRequest::new("k", json!({}))
                .on_queue("gh")
                .with_run_at(now + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap()
    {
        EnqueueOutcome::Enqueued(id) => id,
        _ => unreachable!(),
    };
    assert!(b.storage.claim_next("gh", "w-0").await.unwrap().is_none());
    assert!(b.storage.run_now(&id).await.unwrap());
    let claimed = b
        .storage
        .claim_next("gh", "w-0")
        .await
        .unwrap()
        .expect("claim after run_now");
    assert_eq!(claimed.id, id);
}

#[tokio::test]
async fn claim_next_skips_locked_under_concurrency() {
    // Two simultaneous claim_next calls against the same row must
    // both succeed *without* claiming the same job. This is the
    // SKIP LOCKED guarantee — Postgres's defining advantage over
    // SQLite for multi-replica deploys.
    let b = bootstrap().await;
    // Enqueue 2 jobs so both claimers can succeed.
    for i in 0..2 {
        b.storage
            .enqueue(EnqueueRequest::new("k", json!({ "i": i })).on_queue("gh"))
            .await
            .unwrap();
    }

    let s1 = b.storage.clone();
    let s2 = b.storage.clone();
    let (r1, r2) = tokio::join!(
        async move { s1.claim_next("gh", "w-1").await.unwrap() },
        async move { s2.claim_next("gh", "w-2").await.unwrap() },
    );

    let a = r1.expect("w-1 claimed");
    let c = r2.expect("w-2 claimed");
    assert_ne!(a.id, c.id, "SKIP LOCKED must hand out distinct rows");
}

#[tokio::test]
async fn listen_notify_wakes_wait_for_work() {
    // wait_for_work blocks until a NOTIFY arrives. Enqueue from
    // another task; the listener should wake before the timeout.
    let b = bootstrap().await;
    listening(&b.storage).await;
    let s = b.storage.clone();
    let waiter =
        tokio::spawn(async move { s.wait_for_work("gh", Duration::from_secs(5)).await.unwrap() });
    b.storage
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
        .await
        .unwrap();

    let woke = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .expect("waiter didn't finish in time")
        .expect("waiter task panicked");
    assert!(woke, "LISTEN/NOTIFY should have woken the waiter");
}

#[tokio::test]
async fn process_registry_register_then_list() {
    let b = bootstrap().await;
    b.storage.register("gh-0", "gh", "host-A").await.unwrap();
    b.storage.register("gh-1", "gh", "host-A").await.unwrap();
    b.storage
        .register("slack-0", "slack", "host-A")
        .await
        .unwrap();
    let gh = b.storage.list(Some("gh")).await.unwrap();
    assert_eq!(gh.len(), 2);
    let all = b.storage.list(None).await.unwrap();
    assert_eq!(all.len(), 3);
}

#[tokio::test]
async fn queue_config_ensure_then_tune() {
    let b = bootstrap().await;
    b.storage.ensure_queue("gh", 3).await.unwrap();
    // Re-ensure with a different default must not overwrite a
    // user-tuned value: first set it, then re-ensure, confirm
    // the user value sticks.
    b.storage.set_max_workers("gh", 5).await.unwrap();
    b.storage.ensure_queue("gh", 3).await.unwrap();
    let row = b.storage.get_queue("gh").await.unwrap().unwrap();
    assert_eq!(row.max_workers, 5, "ensure must not overwrite user value");
    b.storage.set_paused("gh", true).await.unwrap();
    assert!(b.storage.get_queue("gh").await.unwrap().unwrap().paused);
}

#[tokio::test]
async fn cron_ensure_then_list() {
    let b = bootstrap().await;
    b.storage
        .ensure_schedule(NewCronSchedule {
            name: "tickets_sync".into(),
            kind: "tickets_sync".into(),
            payload: json!({}),
            queue_name: None,
            cron_expr: "0 30 * * * Mon-Fri".into(),
            enabled: true,
            max_attempts: Some(3),
            dedupe_key: None,
        })
        .await
        .unwrap();
    let rows = b.storage.list_schedules().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "tickets_sync");
    assert!(rows[0].enabled);
    assert_eq!(rows[0].dedupe_key, None, "dedupe defaults off");

    // set_dedupe_key round-trips; clearing returns to None. Parity with
    // the sqlite adapter's `cron_ensure_then_list`.
    b.storage
        .set_dedupe_key("tickets_sync", Some("tickets_sync".into()))
        .await
        .unwrap();
    let row = b
        .storage
        .get_schedule("tickets_sync")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.dedupe_key.as_deref(), Some("tickets_sync"));
    b.storage
        .set_dedupe_key("tickets_sync", None)
        .await
        .unwrap();
    let row = b
        .storage
        .get_schedule("tickets_sync")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.dedupe_key, None);
}

#[tokio::test]
async fn cron_lease_elects_single_leader() {
    let b = bootstrap().await;
    let ttl = Duration::from_mins(1);
    // One replica wins the lease; a sibling is denied while it's live;
    // the holder renews its own. This is the multi-pod guard that keeps
    // cron from firing every schedule once per replica.
    assert!(b.storage.try_cron_lease("pod-a", ttl).await.unwrap());
    assert!(!b.storage.try_cron_lease("pod-b", ttl).await.unwrap());
    assert!(b.storage.try_cron_lease("pod-a", ttl).await.unwrap());
}

#[tokio::test]
async fn pod_presence_and_slot_assignment_roundtrip() {
    let b = bootstrap().await;
    // Two pods announce presence, each with a name + declared queues.
    b.storage
        .pod_heartbeat("pod-a", Some("tom"), &["gh".to_owned()])
        .await
        .unwrap();
    b.storage
        .pod_heartbeat("pod-b", None, &["default".to_owned()])
        .await
        .unwrap();
    let live = b
        .storage
        .list_live_pods(Utc::now() - chrono::Duration::seconds(60))
        .await
        .unwrap();
    let hosts: Vec<&str> = live.iter().map(|p| p.host_id.as_str()).collect();
    assert_eq!(hosts, vec!["pod-a", "pod-b"]);
    // Identity + queues round-trip.
    assert_eq!(live[0].worker_name.as_deref(), Some("tom"));
    assert_eq!(live[0].queues, vec!["gh".to_owned()]);
    assert_eq!(live[1].worker_name, None);
    assert_eq!(live[1].queues, vec!["default".to_owned()]);

    // No assignment yet → None (supervisor falls back to the total).
    assert_eq!(b.storage.get_slots("gh", "pod-a").await.unwrap(), None);
    // Upsert is idempotent on (queue, host).
    b.storage.set_slots("gh", "pod-a", 5).await.unwrap();
    b.storage.set_slots("gh", "pod-a", 4).await.unwrap();
    assert_eq!(b.storage.get_slots("gh", "pod-a").await.unwrap(), Some(4));
    // list_slot_assignments surfaces the written row.
    let slots = b.storage.list_slot_assignments().await.unwrap();
    assert!(
        slots
            .iter()
            .any(|s| s.queue_name == "gh" && s.host_id == "pod-a" && s.slots == 4)
    );

    // delete_for_host clears presence + assignments (graceful deregister).
    b.storage.delete_for_host("pod-a").await.unwrap();
    let live = b
        .storage
        .list_live_pods(Utc::now() - chrono::Duration::seconds(60))
        .await
        .unwrap();
    let hosts: Vec<&str> = live.iter().map(|p| p.host_id.as_str()).collect();
    assert_eq!(hosts, vec!["pod-b"]);
    assert_eq!(b.storage.get_slots("gh", "pod-a").await.unwrap(), None);
}

#[tokio::test]
async fn claim_next_is_fifo_within_priority_and_scheduled_at() {
    // Same shape as the SQLite FIFO test, but here the SKIP LOCKED
    // path also gets the tiebreaker. ULID `id ASC` is the
    // deterministic insertion-order signal regardless of how close
    // the scheduled_at timestamps land.
    let b = bootstrap().await;
    let mut enq_ids = Vec::new();
    for i in 0..5 {
        let id = match b
            .storage
            .enqueue(EnqueueRequest::new("k", json!({ "i": i })).on_queue("gh"))
            .await
            .unwrap()
        {
            EnqueueOutcome::Enqueued(id) => id,
            _ => unreachable!(),
        };
        enq_ids.push(id);
    }

    let mut claimed_ids = Vec::new();
    for _ in 0..5 {
        let claimed = b
            .storage
            .claim_next("gh", "w-0")
            .await
            .unwrap()
            .expect("claim");
        claimed_ids.push(claimed.id);
    }

    assert_eq!(claimed_ids, enq_ids, "claim_next must be FIFO");
}

// ── Queue lifecycle policies ─────────────────────────────────────────

/// Enqueue one job on `queue` and claim it as `worker`.
async fn enqueue_claim(
    s: &PostgresStorage,
    queue: &'static str,
    req: EnqueueRequest,
    worker: &str,
) -> forge_jobs::JobId {
    let id = s.enqueue(req.on_queue(queue)).await.unwrap().id().clone();
    let claimed = s.claim_next(queue, worker).await.unwrap().expect("claim");
    assert_eq!(claimed.id, id);
    id
}

/// Every timeline event within a minute of now.
async fn recent_events(s: &PostgresStorage) -> Vec<forge_jobs::TimelineEvent> {
    s.flush_event_buffer().await.unwrap();
    let now = Utc::now();
    s.list_for_timeline(
        now - chrono::Duration::seconds(60),
        now + chrono::Duration::seconds(60),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn policy_delete_on_success_removes_row_and_events() {
    let b = bootstrap().await;
    // Events recorded before the policy existed still go with the job.
    let id = enqueue_claim(
        &b.storage,
        "relay",
        EnqueueRequest::new("k", json!({})),
        "w-0",
    )
    .await;
    assert_eq!(
        recent_events(&b.storage).await.len(),
        2,
        "enqueued + started"
    );

    b.storage
        .set_queue_policy("relay", QueuePolicy::new().delete_on_success())
        .unwrap();
    b.storage
        .finalize(&id, Some("w-0"), FinalizeOutcome::DoneAndDelete)
        .await
        .unwrap();
    assert!(
        b.storage.get_job(&id).await.unwrap().is_none(),
        "row deleted"
    );
    assert!(
        recent_events(&b.storage).await.is_empty(),
        "the job's timeline rows went with it"
    );

    // With the policy in place no per-job event is recorded at all.
    let id2 = enqueue_claim(
        &b.storage,
        "relay",
        EnqueueRequest::new("k", json!({})),
        "w-0",
    )
    .await;
    assert!(recent_events(&b.storage).await.is_empty());
    b.storage
        .finalize(&id2, Some("w-0"), FinalizeOutcome::DoneAndDelete)
        .await
        .unwrap();
    assert!(b.storage.get_job(&id2).await.unwrap().is_none());
    assert_eq!(b.storage.count_by_status("relay").await.unwrap().done, 0);
}

#[tokio::test]
async fn policy_stale_owner_cannot_delete_the_new_claim() {
    let b = bootstrap().await;
    b.storage
        .set_queue_policy("relay", QueuePolicy::new().delete_on_success())
        .unwrap();
    let id = enqueue_claim(
        &b.storage,
        "relay",
        EnqueueRequest::new("k", json!({})),
        "w-0",
    )
    .await;
    // w-0 stalls: the reaper revives the row (backoff off → claimable
    // now) and w-1 re-claims it.
    let revived = b
        .storage
        .revive_stale(Utc::now() + chrono::Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(revived, 1);
    let reclaimed = b
        .storage
        .claim_next("relay", "w-1")
        .await
        .unwrap()
        .expect("re-claim");
    assert_eq!(reclaimed.id, id);

    b.storage
        .finalize(&id, Some("w-0"), FinalizeOutcome::DoneAndDelete)
        .await
        .unwrap();
    let row = b.storage.get_job(&id).await.unwrap().expect("still there");
    assert_eq!(row.status, JobStatus::InProgress);
    assert_eq!(row.process_id.as_deref(), Some("w-1"));

    b.storage
        .finalize(&id, Some("w-1"), FinalizeOutcome::DoneAndDelete)
        .await
        .unwrap();
    assert!(b.storage.get_job(&id).await.unwrap().is_none());
}

#[tokio::test]
async fn policy_never_dead_revive_never_goes_dead() {
    let b = bootstrap().await;
    b.storage
        .set_queue_policy("relay", QueuePolicy::new().never_dead())
        .unwrap();
    let relay = enqueue_claim(
        &b.storage,
        "relay",
        EnqueueRequest::new("k", json!({})).with_max_attempts(1),
        "w-0",
    )
    .await;
    let plain = enqueue_claim(
        &b.storage,
        "plain",
        EnqueueRequest::new("k", json!({})).with_max_attempts(1),
        "w-0",
    )
    .await;
    b.storage
        .revive_stale(Utc::now() + chrono::Duration::hours(1))
        .await
        .unwrap();

    let row = b.storage.get_job(&relay).await.unwrap().unwrap();
    assert_eq!(row.status, JobStatus::Failed, "never-dead revive → failed");
    // attempts = 1 → min(60 * 2^1, 1800) = 120s, backoff toggle off.
    let delay = (row.scheduled_at - Utc::now()).num_seconds();
    assert!(
        (110..=125).contains(&delay),
        "bounded backoff; got {delay}s"
    );
    let row = b.storage.get_job(&plain).await.unwrap().unwrap();
    assert_eq!(row.status, JobStatus::Dead, "default queue unchanged");
}

#[tokio::test]
async fn policy_never_dead_cleanup_keeps_undelivered_rows() {
    let b = bootstrap().await;
    b.storage
        .set_queue_policy("relay", QueuePolicy::new().never_dead())
        .unwrap();
    let far_future = Utc::now() + chrono::Duration::days(365 * 100);
    for queue in ["relay", "plain"] {
        b.storage.ensure_queue(queue, 1).await.unwrap();
        b.storage.set_retention(queue, 0, 0).await.unwrap();
        let id = enqueue_claim(
            &b.storage,
            queue,
            EnqueueRequest::new("k", json!({})),
            "w-0",
        )
        .await;
        b.storage
            .finalize(
                &id,
                Some("w-0"),
                FinalizeOutcome::Dead {
                    message: "gone".into(),
                },
            )
            .await
            .unwrap();
        // A failed and a pending row beside it.
        let failed = enqueue_claim(
            &b.storage,
            queue,
            EnqueueRequest::new("k", json!({})),
            "w-0",
        )
        .await;
        b.storage
            .finalize(
                &failed,
                Some("w-0"),
                FinalizeOutcome::Failed {
                    retry_after: Duration::from_hours(1),
                    message: "later".into(),
                },
            )
            .await
            .unwrap();
        let _pending = b
            .storage
            .enqueue(EnqueueRequest::new("k", json!({})).on_queue(queue))
            .await
            .unwrap();
    }
    for status in [
        JobStatus::Dead,
        JobStatus::Failed,
        JobStatus::Pending,
        JobStatus::InProgress,
    ] {
        assert_eq!(
            b.storage
                .cleanup_aged("relay", status, far_future)
                .await
                .unwrap(),
            0,
            "never-dead queue keeps {status:?} rows at any age"
        );
    }
    assert_eq!(
        b.storage
            .cleanup_aged("plain", JobStatus::Dead, far_future)
            .await
            .unwrap(),
        1,
        "default queue still expires dead rows"
    );
    let relay = b.storage.count_by_status("relay").await.unwrap();
    assert_eq!((relay.pending, relay.failed, relay.dead), (1, 1, 1));
}

#[tokio::test]
async fn policy_never_dead_is_exempt_from_superseded_sweep() {
    let b = bootstrap().await;
    b.storage
        .set_queue_policy("relay", QueuePolicy::new().never_dead())
        .unwrap();
    let mut failed = Vec::new();
    for queue in ["relay", "plain"] {
        let key = format!("{queue}-key");
        let id = enqueue_claim(
            &b.storage,
            queue,
            EnqueueRequest::new("k", json!({})).with_dedupe_key(key.clone()),
            "w-0",
        )
        .await;
        b.storage
            .finalize(
                &id,
                Some("w-0"),
                FinalizeOutcome::Failed {
                    retry_after: Duration::from_hours(1),
                    message: "later".into(),
                },
            )
            .await
            .unwrap();
        // An active sibling with the same key supersedes it.
        let sibling = b
            .storage
            .enqueue(
                EnqueueRequest::new("k", json!({}))
                    .on_queue(queue)
                    .with_dedupe_key(key),
            )
            .await
            .unwrap();
        assert!(!sibling.is_deduped());
        failed.push(id);
    }
    assert_eq!(b.storage.cleanup_superseded_retries().await.unwrap(), 1);
    let relay = b.storage.get_job(&failed[0]).await.unwrap().unwrap();
    assert_eq!(relay.status, JobStatus::Failed, "never-dead row untouched");
    let plain = b.storage.get_job(&failed[1]).await.unwrap().unwrap();
    assert_eq!(plain.status, JobStatus::Dead, "default queue unchanged");
}

// ── Batched enqueue, claim, heartbeat and delete ─────────────────────

#[tokio::test]
async fn enqueue_bulk_is_all_or_nothing_and_keeps_order() {
    let b = bootstrap().await;
    let req = |n: u32| EnqueueRequest::new("k", json!({ "n": n })).on_queue("bulk");
    // jsonb refuses a NUL character, so the fourth row fails inside the
    // statement after the first three were written: none may remain.
    let poisoned = EnqueueRequest::new("k", json!({ "s": "\u{0}" })).on_queue("bulk");
    let err = b
        .storage
        .enqueue_bulk(vec![req(1), req(2), req(3), poisoned])
        .await;
    assert!(err.is_err(), "a failing row fails the whole batch");
    assert_eq!(b.storage.count_by_status("bulk").await.unwrap().pending, 0);

    let outcomes = b
        .storage
        .enqueue_bulk(vec![req(1), req(2), req(3)])
        .await
        .unwrap();
    assert_eq!(outcomes.len(), 3);
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, EnqueueOutcome::Enqueued(_)))
    );
    let claimed = b.storage.claim_batch("bulk", "w-0", 10).await.unwrap();
    let ns: Vec<_> = claimed.iter().map(|j| j.payload["n"].clone()).collect();
    assert_eq!(ns, [json!(1), json!(2), json!(3)], "FIFO, input order");
    let ids: Vec<_> = claimed.iter().map(|j| j.id.clone()).collect();
    let returned: Vec<_> = outcomes.iter().map(|o| o.id().clone()).collect();
    assert_eq!(ids, returned);
}

#[tokio::test]
async fn deferred_wakes_still_wake_the_queue_after_the_commit() {
    let b = bootstrap().await;
    listening(&b.storage).await;
    b.storage.defer_wakes();
    b.storage.defer_wakes(); // idempotent
    for round in 0..3 {
        let waiter = {
            let s = b.storage.clone();
            tokio::spawn(async move { s.wait_for_work("deferred", Duration::from_secs(10)).await })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        b.storage
            .enqueue_bulk(vec![
                EnqueueRequest::new("k", json!({})).on_queue("deferred"),
                EnqueueRequest::new("k", json!({})).on_queue("deferred"),
            ])
            .await
            .unwrap();
        let started = std::time::Instant::now();
        assert!(
            waiter.await.unwrap().unwrap(),
            "round {round}: woken by the deferred wake"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "round {round}: the wake came from the sender, not a poll"
        );
    }
    let rows = b
        .storage
        .claim_batch("deferred", "w", 10)
        .await
        .expect("claim");
    assert_eq!(rows.len(), 6, "every committed row is there to claim");
}

#[tokio::test]
async fn enqueue_bulk_wakes_the_queue_once_committed() {
    let b = bootstrap().await;
    listening(&b.storage).await;
    let waiter = {
        let s = b.storage.clone();
        tokio::spawn(async move { s.wait_for_work("bulk", Duration::from_secs(10)).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    b.storage
        .enqueue_bulk(vec![
            EnqueueRequest::new("k", json!({})).on_queue("bulk"),
            EnqueueRequest::new("k", json!({})).on_queue("bulk"),
        ])
        .await
        .unwrap();
    assert!(waiter.await.unwrap().unwrap(), "woken by the bulk insert");
}

#[tokio::test]
async fn claim_batch_takes_up_to_max_in_claim_order_with_ownership() {
    let b = bootstrap().await;
    let mut ids = Vec::new();
    for n in 0..5 {
        let req = EnqueueRequest::new("k", json!({ "n": n })).on_queue("gh");
        ids.push(b.storage.enqueue(req).await.unwrap().id().clone());
    }
    assert!(
        b.storage
            .claim_batch("gh", "w-0", 0)
            .await
            .unwrap()
            .is_empty()
    );
    let first = b.storage.claim_batch("gh", "w-0", 3).await.unwrap();
    assert_eq!(
        first.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
        ids[..3]
    );
    for job in &first {
        assert_eq!(job.status, JobStatus::InProgress);
        assert_eq!(job.process_id.as_deref(), Some("w-0"));
        assert_eq!(job.attempts, 1);
        assert!(job.heartbeat_at.is_some() && job.started_at.is_some());
    }
    let rest = b.storage.claim_batch("gh", "w-1", 10).await.unwrap();
    assert_eq!(
        rest.iter().map(|j| j.id.clone()).collect::<Vec<_>>(),
        ids[3..]
    );
    assert!(rest.iter().all(|j| j.process_id.as_deref() == Some("w-1")));
    assert!(
        b.storage
            .claim_batch("gh", "w-2", 10)
            .await
            .unwrap()
            .is_empty()
    );
    // A retry counts its attempt like `claim_next` does.
    b.storage
        .finalize(
            &ids[0],
            Some("w-0"),
            FinalizeOutcome::Failed {
                retry_after: Duration::ZERO,
                message: "x".into(),
            },
        )
        .await
        .unwrap();
    let again = b.storage.claim_batch("gh", "w-2", 10).await.unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, ids[0]);
    assert_eq!(again[0].attempts, 2);
}

#[tokio::test]
async fn claim_batch_never_takes_two_rows_of_one_dedupe_key() {
    let b = bootstrap().await;
    let keyed = || {
        EnqueueRequest::new("k", json!({}))
            .on_queue("gh")
            .with_dedupe_key("same")
    };
    let failed = |s: Arc<PostgresStorage>, id: forge_jobs::JobId| async move {
        s.finalize(
            &id,
            Some("w-0"),
            FinalizeOutcome::Failed {
                retry_after: Duration::ZERO,
                message: "x".into(),
            },
        )
        .await
        .unwrap();
    };
    // Two `failed` rows sharing a key (a retry is not active, so the key
    // can be enqueued again while it waits).
    let a = enqueue_claim(&b.storage, "gh", keyed(), "w-0").await;
    failed(b.storage.clone(), a.clone()).await;
    let c = enqueue_claim(&b.storage, "gh", keyed(), "w-0").await;
    failed(b.storage.clone(), c.clone()).await;
    let plain = b
        .storage
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
        .await
        .unwrap()
        .id()
        .clone();

    let claimed = b.storage.claim_batch("gh", "w-1", 10).await.unwrap();
    let got: Vec<_> = claimed.iter().map(|j| j.id.clone()).collect();
    assert_eq!(got, [a, plain], "the oldest keyed row and the plain one");
}

#[tokio::test]
async fn a_crashed_batch_is_revived_whole_and_its_stale_owner_cannot_delete() {
    let b = bootstrap().await;
    for n in 0..4 {
        b.storage
            .enqueue(EnqueueRequest::new("k", json!({ "n": n })).on_queue("plain"))
            .await
            .unwrap();
    }
    let held = b.storage.claim_batch("plain", "w-0", 4).await.unwrap();
    assert_eq!(held.len(), 4);
    let ids: Vec<_> = held.iter().map(|j| j.id.clone()).collect();

    // w-0 dies holding all four: every heartbeat goes stale.
    let revived = b
        .storage
        .revive_stale(Utc::now() + chrono::Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(revived, 4);
    for id in &ids {
        let row = b.storage.get_job(id).await.unwrap().unwrap();
        assert_eq!(row.status, JobStatus::Failed);
        assert_eq!(row.process_id, None);
        assert_eq!(row.attempts, 1);
        assert_eq!(
            row.last_error.as_deref(),
            Some("reaped after stale heartbeat")
        );
    }

    let again = b.storage.claim_batch("plain", "w-1", 10).await.unwrap();
    assert_eq!(again.len(), 4);
    assert!(again.iter().all(|j| j.attempts == 2));

    b.storage.finalize_delete_batch(&ids, "w-0").await.unwrap();
    assert_eq!(
        b.storage
            .count_by_status("plain")
            .await
            .unwrap()
            .in_progress,
        4,
        "the stale owner deletes nothing"
    );
    b.storage.finalize_delete_batch(&ids, "w-1").await.unwrap();
    for id in &ids {
        assert!(b.storage.get_job(id).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn heartbeat_jobs_reports_each_row_in_order() {
    let b = bootstrap().await;
    for _ in 0..3 {
        b.storage
            .enqueue(EnqueueRequest::new("k", json!({})).on_queue("gh"))
            .await
            .unwrap();
    }
    let held = b.storage.claim_batch("gh", "w-0", 3).await.unwrap();
    let ids: Vec<_> = held.iter().map(|j| j.id.clone()).collect();
    // ids[1]: a cancel is requested; ids[2]: deleted outright (gone).
    assert_eq!(
        b.storage.delete(&ids[1]).await.unwrap(),
        DeleteOutcome::CancelRequested
    );
    b.storage
        .finalize(&ids[2], Some("w-0"), FinalizeOutcome::DoneAndDelete)
        .await
        .unwrap();
    let before = b.storage.get_job(&ids[0]).await.unwrap().unwrap();

    let statuses = b.storage.heartbeat_jobs(&ids, "w-0").await.unwrap();
    assert_eq!(
        statuses,
        [
            HeartbeatStatus::Active,
            HeartbeatStatus::CancelRequested,
            HeartbeatStatus::Lost,
        ]
    );
    let after = b.storage.get_job(&ids[0]).await.unwrap().unwrap();
    assert!(after.heartbeat_at > before.heartbeat_at, "heartbeat moved");
    assert_eq!(
        b.storage.heartbeat_jobs(&ids[..1], "w-9").await.unwrap(),
        [HeartbeatStatus::Lost],
        "another process owns nothing"
    );
    assert_eq!(
        b.storage.heartbeat_jobs(&[], "w-0").await.unwrap(),
        [] as [forge_jobs::HeartbeatStatus; 0]
    );
}

#[tokio::test]
async fn finalize_delete_batch_removes_rows_and_their_events() {
    let b = bootstrap().await;
    for _ in 0..3 {
        b.storage
            .enqueue(EnqueueRequest::new("k", json!({})).on_queue("relay"))
            .await
            .unwrap();
    }
    let held = b.storage.claim_batch("relay", "w-0", 3).await.unwrap();
    let ids: Vec<_> = held.iter().map(|j| j.id.clone()).collect();
    // Recorded before the policy existed: 3 × enqueued + 3 × started.
    assert_eq!(recent_events(&b.storage).await.len(), 6);
    b.storage
        .set_queue_policy("relay", QueuePolicy::new().delete_on_success())
        .unwrap();

    b.storage.finalize_delete_batch(&ids, "w-0").await.unwrap();
    for id in &ids {
        assert!(b.storage.get_job(id).await.unwrap().is_none());
    }
    assert!(
        recent_events(&b.storage).await.is_empty(),
        "the jobs' timeline rows went with them"
    );
    let counts = b.storage.count_by_status("relay").await.unwrap();
    assert_eq!((counts.pending, counts.in_progress, counts.done), (0, 0, 0));
}

// ── Batched claims that resume after a position ───────────────────────

async fn enqueue_n(storage: &PostgresStorage, queue: &'static str, n: usize) -> Vec<JobId> {
    let mut ids = Vec::new();
    for i in 0..n {
        let req = EnqueueRequest::new("k", json!({ "n": i })).on_queue(queue);
        ids.push(storage.enqueue(req).await.unwrap().id().clone());
    }
    ids
}

fn ids_of(jobs: &[forge_jobs::JobRecord]) -> Vec<JobId> {
    jobs.iter().map(|j| j.id.clone()).collect()
}

#[tokio::test]
async fn claim_batch_after_skips_to_the_position_and_a_full_claim_still_sees_what_it_skipped() {
    let b = bootstrap().await;
    let ids = enqueue_n(&b.storage, "gh", 6).await;
    let all = b
        .storage
        .list_by_status(Some("gh"), JobStatus::Pending, 100)
        .await;
    let rows = all.unwrap();
    let third = rows.iter().find(|j| j.id == ids[3]).unwrap();

    let after = b
        .storage
        .claim_batch_after("gh", "w-0", 10, &ClaimPosition::of(third))
        .await
        .unwrap();
    assert_eq!(ids_of(&after), ids[4..], "only the rows after the position");
    assert!(after.iter().all(|j| j.status == JobStatus::InProgress
        && j.process_id.as_deref() == Some("w-0")
        && j.attempts == 1));

    let head = b.storage.claim_batch("gh", "w-1", 10).await.unwrap();
    assert_eq!(
        ids_of(&head),
        ids[..4],
        "a full claim sees every row it skipped"
    );
    assert!(
        b.storage
            .claim_batch_after("gh", "w-2", 10, &ClaimPosition::of(third))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn claim_batch_after_honours_max_order_and_a_row_scheduled_before_the_position() {
    let b = bootstrap().await;
    let ids = enqueue_n(&b.storage, "gh", 4).await;
    let first = b.storage.claim_batch("gh", "w-0", 2).await.unwrap();
    assert_eq!(ids_of(&first), ids[..2]);
    let position = ClaimPosition::of(&first[1]);

    // Committed after the claim, scheduled before the position: behind
    // the cursor, so only a full claim finds it.
    let mut late = EnqueueRequest::new("k", json!({ "late": true })).on_queue("gh");
    late.run_at = Some(first[0].scheduled_at - chrono::Duration::seconds(5));
    let late = b.storage.enqueue(late).await.unwrap().id().clone();

    let next = b
        .storage
        .claim_batch_after("gh", "w-0", 1, &position)
        .await
        .unwrap();
    assert_eq!(
        ids_of(&next),
        [ids[2].clone()],
        "max respected, in claim order"
    );
    let full = b.storage.claim_batch("gh", "w-0", 10).await.unwrap();
    assert_eq!(ids_of(&full), [late, ids[3].clone()]);
}

#[tokio::test]
async fn a_revived_row_is_claimed_again_after_the_position() {
    let b = bootstrap().await;
    let ids = enqueue_n(&b.storage, "plain", 4).await;
    // w-0 dies holding the first two; w-1 claims the rest.
    let crashed = b.storage.claim_batch("plain", "w-0", 2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let cutoff = Utc::now();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let live = b.storage.claim_batch("plain", "w-1", 2).await.unwrap();
    assert_eq!(ids_of(&live), ids[2..]);
    let position = ClaimPosition::of(&live[1]);

    assert_eq!(b.storage.revive_stale(cutoff).await.unwrap(), 2);
    let again = b
        .storage
        .claim_batch_after("plain", "w-2", 10, &position)
        .await
        .unwrap();
    assert_eq!(
        ids_of(&again),
        ids_of(&crashed),
        "revived rows are rescheduled after the position"
    );
    assert!(again.iter().all(|j| j.attempts == 2));
    b.storage
        .finalize_delete_batch(&ids_of(&again), "w-0")
        .await
        .unwrap();
    assert_eq!(
        b.storage
            .count_by_status("plain")
            .await
            .unwrap()
            .in_progress,
        4,
        "the dead owner deletes nothing"
    );
}

#[tokio::test]
async fn finalize_delete_batch_deletes_only_in_progress_rows_of_its_owner() {
    let b = bootstrap().await;
    let ids = enqueue_n(&b.storage, "relay", 3).await;
    let held = b.storage.claim_batch("relay", "w-0", 3).await.unwrap();
    assert_eq!(held.len(), 3);
    // ids[0]: no longer in progress, though still naming w-0.
    sqlx::query("UPDATE sync_queue SET status = 'pending' WHERE id = $1")
        .bind(ids[0].as_str())
        .execute(b.storage.pool())
        .await
        .unwrap();
    b.storage.finalize_delete_batch(&ids, "w-9").await.unwrap();
    for id in &ids {
        assert!(b.storage.get_job(id).await.unwrap().is_some(), "not w-9's");
    }
    b.storage.finalize_delete_batch(&ids, "w-0").await.unwrap();
    let left = b.storage.get_job(&ids[0]).await.unwrap().unwrap();
    assert_eq!(left.status, JobStatus::Pending, "the status guard holds");
    assert!(b.storage.get_job(&ids[1]).await.unwrap().is_none());
    assert!(b.storage.get_job(&ids[2]).await.unwrap().is_none());
}

/// Scans of `sync_queue` as the statistics hold them: one entry per index,
/// and `seq` for sequential scans of the table.
async fn scans(pool: &sqlx::PgPool) -> std::collections::HashMap<String, i64> {
    sqlx::query_as::<_, (String, i64)>(
        "SELECT indexrelname::text, idx_scan FROM pg_stat_user_indexes WHERE relname = 'sync_queue'
         UNION ALL
         SELECT 'seq', seq_scan FROM pg_stat_user_tables WHERE relname = 'sync_queue'",
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .collect()
}

/// Fill `queue` the way a queue table looks after autovacuum analyzed it
/// while drained and a backlog formed after: 5,000 rows, all but the last
/// ten taken when the statistics were gathered, then 5,000 more ready ones.
/// Ids are the row numbers, zero-padded to eight digits.
async fn stale_backlog(url: &str, queue: &str) {
    let insert = |from: u32, to: u32| {
        format!(
            "INSERT INTO sync_queue (id, queue_name, kind, payload, status, priority, enqueued_at, scheduled_at)
             SELECT lpad(g::text, 8, '0'), '{queue}', 'k', '{{}}'::jsonb, 'pending', 0,
                    now() - interval '1 hour' + g * interval '1 ms', now() - interval '1 hour' + g * interval '1 ms'
               FROM generate_series({from}, {to}) g"
        )
    };
    // A connection of its own: closing it reports its scans to the
    // statistics before anything else is counted.
    let mut setup = sqlx::PgConnection::connect(url).await.unwrap();
    for sql in [
        "ALTER TABLE sync_queue SET (autovacuum_enabled = false)".to_owned(),
        insert(1, 5_000),
        "UPDATE sync_queue SET status = 'in_progress' WHERE id <= '00004990'".to_owned(),
        "ANALYZE sync_queue".to_owned(),
        insert(5_001, 10_000),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut setup)
            .await
            .unwrap();
    }
    setup.close().await.unwrap();
}

/// [`scans`] once every earlier statement's counts are in. A backend that
/// goes idle with counts it could not send yet (it sends at most once a
/// second) sends them up to 10 s later, so the bootstrap's migrations (each
/// index build counts as a sequential scan) can land late: wait for two
/// reads 11 s apart to agree, at most three times.
async fn settled_scans(pool: &sqlx::PgPool) -> std::collections::HashMap<String, i64> {
    let mut last = scans(pool).await;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(11)).await;
        let now = scans(pool).await;
        if now == last {
            return now;
        }
        last = now;
    }
    panic!("scan counts did not settle: {last:?}");
}

/// With statistics that say nothing is ready, a claim from the backlog
/// still walks `jq_claim_ready` in order and finds its rows by primary key,
/// instead of sorting every ready row or reading the whole table.
#[tokio::test]
async fn claim_batch_walks_the_claim_index_when_stale_statistics_say_nothing_is_ready() {
    let b = bootstrap().await;
    let pool = b.storage.pool();
    stale_backlog(&b.url, "stale").await;

    let before = settled_scans(pool).await;
    let claimed = b.storage.claim_batch("stale", "w", 32).await.unwrap();
    let ids: Vec<&str> = claimed.iter().map(|j| j.id.as_str()).collect();
    let expected: Vec<String> = (4_991..=5_022).map(|n| format!("{n:08}")).collect();
    assert_eq!(ids, expected, "the oldest ready rows, in claim order");

    // A backend reports its counts when it goes idle; wait for them.
    let mut after = scans(pool).await;
    for _ in 0..150 {
        if after["jq_claim_ready"] > before["jq_claim_ready"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        after = scans(pool).await;
    }
    assert!(
        after["jq_claim_ready"] > before["jq_claim_ready"],
        "the claim walks jq_claim_ready: {before:?} -> {after:?}"
    );
    for other in [
        "seq",
        "jq_claim",
        "jq_queue_status_completed",
        "jq_inflight_heartbeat",
        "jq_status_enqueued",
    ] {
        assert_eq!(
            after[other], before[other],
            "the claim does not read the table through {other}"
        );
    }
}

/// `refresh_statistics` analyzes the queue table.
#[tokio::test]
async fn refresh_statistics_before_the_queue_table() {
    let b = bootstrap().await;
    let pool = b.storage.pool();
    let analyze_count = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT analyze_count FROM pg_stat_user_tables WHERE relname = 'sync_queue'",
        )
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let before = analyze_count().await;
    b.storage.refresh_statistics().await.unwrap();
    // The count is reported when the backend goes idle; wait for it.
    let mut now = analyze_count().await;
    for _ in 0..150 {
        if now > before {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        now = analyze_count().await;
    }
    assert_eq!(now, before + 1);
}

/// A vacuum holds the lock `ANALYZE` needs: the refresh gives up within its
/// lock timeout rather than wait behind it (or make autovacuum give way).
#[tokio::test]
async fn refresh_statistics_gives_up_behind_a_vacuum_lock() {
    let b = bootstrap().await;
    let mut vacuum = sqlx::PgConnection::connect(&b.url).await.unwrap();
    sqlx::query("BEGIN").execute(&mut vacuum).await.unwrap();
    sqlx::query("LOCK TABLE sync_queue IN SHARE UPDATE EXCLUSIVE MODE")
        .execute(&mut vacuum)
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let refreshed = b.storage.refresh_statistics().await;
    assert!(refreshed.is_err(), "the lock was not free");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "gave up within the lock timeout: {:?}",
        started.elapsed()
    );
    sqlx::query("ROLLBACK").execute(&mut vacuum).await.unwrap();
    b.storage.refresh_statistics().await.unwrap();
}

// ── Batched workers of two processes on one database ──────────────────

/// Records every job id it runs.
#[derive(Debug, Default)]
struct Recorder(std::sync::Mutex<Vec<String>>);

#[derive(Debug)]
struct RecordingHandler(Arc<Recorder>);

#[async_trait::async_trait]
impl JobHandler for RecordingHandler {
    fn kind(&self) -> &'static str {
        "k"
    }

    async fn run(&self, ctx: JobCtx<'_>, _payload: serde_json::Value) -> JobOutcome {
        self.0
            .0
            .lock()
            .unwrap()
            .push(ctx.job_id.as_str().to_owned());
        tokio::time::sleep(Duration::from_millis(10)).await;
        JobOutcome::Done
    }
}

async fn batched_process(url: &str, recorder: &Arc<Recorder>) -> QueueHandle {
    let storage = Storage::from_one(Arc::new(PostgresStorage::open(url, 8).await.unwrap()));
    let mut handlers = HandlerRegistry::new();
    handlers.register(RecordingHandler(recorder.clone()));
    QueueRuntime::new(storage, handlers, Arc::new(DefaultRouter))
        .with_queues(["relay".to_owned()])
        .with_claim_batch("relay", 8)
        .with_queue_policy("relay", QueuePolicy::new().delete_on_success().never_dead())
        .unwrap()
        .start()
        .await
        .unwrap()
}

#[tokio::test]
async fn two_batched_processes_deliver_each_job_once_and_respect_a_pause() {
    let b = bootstrap().await;
    b.storage.ensure_queue("relay", 16).await.unwrap();
    b.storage.set_max_workers("relay", 16).await.unwrap();
    b.storage.set_paused("relay", true).await.unwrap();
    b.storage
        .set_queue_policy("relay", QueuePolicy::new().delete_on_success().never_dead())
        .unwrap();
    let (r1, r2) = (Arc::new(Recorder::default()), Arc::new(Recorder::default()));
    let p1 = batched_process(&b.url, &r1).await;
    let p2 = batched_process(&b.url, &r2).await;
    let ran = |r: &Arc<Recorder>| r.0.lock().unwrap().len();

    let mut expected = enqueue_n(&b.storage, "relay", 600).await;

    // Paused: two supervisor ticks and the wakes claim nothing.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(ran(&r1) + ran(&r2), 0, "paused: nothing runs");
    assert_eq!(
        b.storage.count_by_status("relay").await.unwrap().pending,
        600
    );

    b.storage.set_paused("relay", false).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ran(&r1) < 20 || ran(&r2) < 20 {
        assert!(std::time::Instant::now() < deadline, "no deliveries");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Behind both processes' cursors by now: scheduled in the past, and a
    // higher priority. Only their periodic full claims find these.
    let mut late = EnqueueRequest::new("k", json!({ "late": true })).on_queue("relay");
    late.run_at = Some(Utc::now() - chrono::Duration::minutes(5));
    expected.push(b.storage.enqueue(late).await.unwrap().id().clone());
    let urgent = EnqueueRequest::new("k", json!({}))
        .on_queue("relay")
        .with_priority(-1);
    expected.push(b.storage.enqueue(urgent).await.unwrap().id().clone());

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let counts = b.storage.count_by_status("relay").await.unwrap();
        if counts.pending + counts.in_progress + counts.failed == 0 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "not drained: {counts:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    p1.shutdown_graceful(Duration::from_secs(5)).await;
    p2.shutdown_graceful(Duration::from_secs(5)).await;

    let mut ran: Vec<String> = [r1, r2]
        .iter()
        .flat_map(|r| r.0.lock().unwrap().clone())
        .collect();
    ran.sort();
    let mut want: Vec<String> = expected.iter().map(|id| id.as_str().to_owned()).collect();
    want.sort();
    assert_eq!(ran, want, "every job ran exactly once");
    for id in &expected {
        assert!(b.storage.get_job(id).await.unwrap().is_none(), "deleted");
    }
}

// ── Aggregate metrics of delete-on-success queues ─────────────────────

#[allow(
    clippy::float_cmp,
    clippy::cast_precision_loss,
    reason = "the compared f64 values are exact small integers"
)]
mod aggregate {
    use super::*;
    use forge_jobs::{
        AGGREGATE_LATENCY_MIN_SAMPLES, MetricBucket, flush_aggregate_metrics, metric,
        metrics_roll_once,
    };

    /// Wait (at most ~30 s) until a minute boundary is not about to fall in
    /// the middle of the next few operations.
    async fn away_from_minute_edge() {
        while Utc::now().timestamp().rem_euclid(60) >= 30 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    const fn relay() -> QueuePolicy {
        QueuePolicy::new().delete_on_success().never_dead()
    }

    /// Enqueue, claim and delete-on-success `n` jobs on `queue`, one by one
    /// or (`batch`) through the batched claim and finalize.
    async fn deliver_n(s: &PostgresStorage, queue: &'static str, n: usize, batch: bool) {
        let mut ids = Vec::new();
        for _ in 0..n {
            ids.push(
                s.enqueue(EnqueueRequest::new("k", json!({ "secret": "x" })).on_queue(queue))
                    .await
                    .unwrap()
                    .id()
                    .clone(),
            );
        }
        if batch {
            let claimed = s.claim_batch(queue, "w-0", n).await.unwrap();
            assert_eq!(claimed.len(), n);
            s.finalize_delete_batch(&ids, "w-0").await.unwrap();
        } else {
            for id in &ids {
                let claimed = s.claim_next(queue, "w-0").await.unwrap().expect("claim");
                assert_eq!(&claimed.id, id);
                s.finalize(id, Some("w-0"), FinalizeOutcome::DoneAndDelete)
                    .await
                    .unwrap();
            }
        }
    }

    async fn agg_rows(s: &PostgresStorage, queue: &str) -> Vec<MetricBucket> {
        let now = Utc::now();
        s.metric_buckets(
            Some(queue),
            metric::AGGREGATE,
            now - chrono::Duration::hours(1),
            now + chrono::Duration::hours(1),
        )
        .await
        .unwrap()
    }

    fn total(rows: &[MetricBucket], name: &str) -> i64 {
        rows.iter()
            .filter(|r| r.metric == name)
            .map(|r| r.count)
            .sum()
    }

    fn row(
        name: &str,
        at: chrono::DateTime<Utc>,
        count: i64,
        p: Option<(f64, f64)>,
    ) -> MetricBucket {
        MetricBucket {
            queue: "relay".into(),
            metric: name.into(),
            bucket_start: at,
            count,
            sum: p.map_or(count as f64, |(p50, _)| p50 * count as f64),
            p50: p.map(|(p50, _)| p50),
            p95: p.map(|(_, p99)| p99),
            p99: p.map(|(_, p99)| p99),
            max: p.map_or(count as f64, |(_, p99)| p99),
        }
    }

    #[tokio::test]
    async fn add_metric_buckets_merges_instead_of_overwriting() {
        let b = bootstrap().await;
        let at =
            chrono::DateTime::from_timestamp(Utc::now().timestamp() / 60 * 60 - 300, 0).unwrap();
        b.storage
            .add_metric_buckets(&[
                row(metric::AGG_COMPLETED, at, 3, None),
                row(metric::AGG_TOTAL_MS, at, 5, Some((100.0, 200.0))),
            ])
            .await
            .unwrap();
        // Another process's contribution, with a key repeated in one call
        // (one statement must not touch a row twice).
        b.storage
            .add_metric_buckets(&[
                row(metric::AGG_COMPLETED, at, 2, None),
                row(metric::AGG_COMPLETED, at, 1, None),
                row(metric::AGG_TOTAL_MS, at, 15, Some((200.0, 150.0))),
            ])
            .await
            .unwrap();
        let rows = agg_rows(&b.storage, "relay").await;
        assert_eq!(rows.len(), 2);
        assert_eq!(total(&rows, metric::AGG_COMPLETED), 6, "3 + 2 + 1");
        let lat = rows
            .iter()
            .find(|r| r.metric == metric::AGG_TOTAL_MS)
            .unwrap();
        assert_eq!(lat.count, 20);
        assert_eq!(lat.p50, Some(175.0), "count-weighted p50");
        assert_eq!(lat.p95, Some(200.0), "worst p95");
        assert_eq!(lat.p99, Some(200.0), "worst p99");
        assert_eq!(lat.max, 200.0, "greatest max");
        assert_eq!(lat.sum, 3500.0, "sums add");
    }

    #[tokio::test]
    async fn delete_on_success_records_counts_and_thresholded_latency() {
        let b = bootstrap().await;
        for q in ["r4", "r5", "r5b"] {
            b.storage.set_queue_policy(q, relay()).unwrap();
        }
        let below = usize::try_from(AGGREGATE_LATENCY_MIN_SAMPLES - 1).unwrap();
        let at = usize::try_from(AGGREGATE_LATENCY_MIN_SAMPLES).unwrap();
        away_from_minute_edge().await;
        deliver_n(&b.storage, "r4", below, false).await;
        deliver_n(&b.storage, "r5", at, false).await;
        deliver_n(&b.storage, "r5b", at, true).await;
        let storage = Storage::from_one(b.storage.clone());
        flush_aggregate_metrics(&storage, true).await.unwrap();

        let r4 = agg_rows(&b.storage, "r4").await;
        assert_eq!(total(&r4, metric::AGG_ENQUEUED), 4);
        assert_eq!(total(&r4, metric::AGG_COMPLETED), 4);
        assert!(
            r4.iter()
                .all(|r| r.metric != metric::AGG_PROC_MS && r.metric != metric::AGG_TOTAL_MS),
            "four deliveries: counts only, no latency rows"
        );
        for q in ["r5", "r5b"] {
            let r5 = agg_rows(&b.storage, q).await;
            assert_eq!(total(&r5, metric::AGG_COMPLETED), 5, "{q}");
            assert_eq!(total(&r5, metric::AGG_PROC_MS), 5, "{q}: latency written");
            assert_eq!(total(&r5, metric::AGG_TOTAL_MS), 5, "{q}");
            assert!(
                r5.iter()
                    .filter(|r| r.metric == metric::AGG_PROC_MS)
                    .all(|r| r.p50.is_some() && r.p95.is_some() && r.p99.is_some())
            );
        }
        assert!(
            recent_events(&b.storage).await.is_empty(),
            "no queue_event rows"
        );
        assert!(
            flush_aggregate_metrics(&storage, true).await.unwrap() == 0,
            "a drained minute is not written twice"
        );
    }

    #[tokio::test]
    async fn two_processes_merge_into_one_bucket() {
        let b = bootstrap().await;
        let pod_b = Arc::new(PostgresStorage::open(&b.url, 4).await.unwrap());
        for s in [&b.storage, &pod_b] {
            s.set_queue_policy("relay", relay()).unwrap();
        }
        away_from_minute_edge().await;
        // 3 + 3: each contribution is under the threshold, so the merged
        // minute has a count of 6 and no latency row at all.
        deliver_n(&b.storage, "relay", 3, false).await;
        deliver_n(&pod_b, "relay", 3, false).await;
        for s in [&b.storage, &pod_b] {
            flush_aggregate_metrics(&Storage::from_one(s.clone()), true)
                .await
                .unwrap();
        }
        let rows = agg_rows(&b.storage, "relay").await;
        assert_eq!(total(&rows, metric::AGG_COMPLETED), 6);
        assert_eq!(total(&rows, metric::AGG_ENQUEUED), 6);
        assert_eq!(total(&rows, metric::AGG_TOTAL_MS), 0, "3 + 3 → no latency");

        // 5 + 5 in the same minute: both contributions qualify and merge.
        away_from_minute_edge().await;
        deliver_n(&b.storage, "relay", 5, false).await;
        deliver_n(&pod_b, "relay", 5, true).await;
        for s in [&b.storage, &pod_b] {
            flush_aggregate_metrics(&Storage::from_one(s.clone()), true)
                .await
                .unwrap();
        }
        let rows = agg_rows(&b.storage, "relay").await;
        assert_eq!(total(&rows, metric::AGG_COMPLETED), 16);
        assert_eq!(total(&rows, metric::AGG_TOTAL_MS), 10, "5 + 5 merged");
    }

    #[tokio::test]
    async fn default_queues_get_no_aggregate_rows() {
        let b = bootstrap().await;
        b.storage.ensure_queue("gh", 1).await.unwrap();
        let id = enqueue_claim(&b.storage, "gh", EnqueueRequest::new("k", json!({})), "w-0").await;
        b.storage
            .finalize(&id, Some("w-0"), FinalizeOutcome::Done)
            .await
            .unwrap();
        b.storage.flush_event_buffer().await.unwrap();
        let storage = Storage::from_one(b.storage.clone());
        assert_eq!(flush_aggregate_metrics(&storage, true).await.unwrap(), 0);
        metrics_roll_once(&storage, Utc::now() + chrono::Duration::minutes(2))
            .await
            .unwrap();
        assert!(agg_rows(&b.storage, "gh").await.is_empty());
        let now = Utc::now();
        let rolled = b
            .storage
            .metric_buckets(
                Some("gh"),
                &[metric::COMPLETED, metric::ENQUEUED, metric::PROC_MS],
                now - chrono::Duration::hours(1),
                now + chrono::Duration::hours(1),
            )
            .await
            .unwrap();
        assert_eq!(total(&rolled, metric::COMPLETED), 1, "the roller as before");
        assert_eq!(total(&rolled, metric::ENQUEUED), 1);
        assert_eq!(total(&rolled, metric::PROC_MS), 1);
    }
}

/// A claim that commits while `delete` waits on the row must not lose its
/// running row: the delete turns into a cancel request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_racing_a_claim_requests_a_cancel() {
    let b = bootstrap().await;
    let pg = b.storage.clone();
    let id = match pg
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("q"))
        .await
        .unwrap()
    {
        EnqueueOutcome::Enqueued(id) => id,
        other => panic!("{other:?}"),
    };
    // A worker's claim of the row, not yet committed.
    let mut claim = pg.pool().begin().await.unwrap();
    sqlx::query(
        "UPDATE sync_queue SET status = 'in_progress', process_id = 'w1',
                started_at = now(), heartbeat_at = now(), attempts = attempts + 1
          WHERE id = $1",
    )
    .bind(id.as_str())
    .execute(&mut *claim)
    .await
    .unwrap();
    let pg2 = pg.clone();
    let id2 = id.clone();
    let del = tokio::spawn(async move { pg2.delete(&id2).await.unwrap() });
    tokio::time::sleep(Duration::from_millis(500)).await;
    claim.commit().await.unwrap();
    let outcome = del.await.unwrap();
    assert!(
        matches!(outcome, DeleteOutcome::CancelRequested),
        "{outcome:?}"
    );
    let row = pg
        .get_job(&id)
        .await
        .unwrap()
        .expect("the running row survives");
    assert_eq!(row.status, JobStatus::InProgress);
}

#[tokio::test]
async fn bulk_ops_refuse_in_progress_rows() {
    let b = bootstrap().await;
    let pg = b.storage.clone();
    pg.enqueue(EnqueueRequest::new("k", json!({})).on_queue("q"))
        .await
        .unwrap();
    let claimed = pg.claim_next("q", "w1").await.unwrap().unwrap();
    assert!(
        pg.requeue_batch_by_status(Some("q"), JobStatus::InProgress, 100)
            .await
            .is_err()
    );
    assert!(
        pg.delete_batch_by_status(None, JobStatus::InProgress, 100)
            .await
            .is_err()
    );
    let row = pg.get_job(&claimed.id).await.unwrap().unwrap();
    assert_eq!(row.status, JobStatus::InProgress);
}
