//! Runtime test — the reaper revival path.
//!
//! `reap_stale_jobs(&storage)` uses a fixed `STALE_THRESHOLD` and
//! computes `stale_before = now - STALE_THRESHOLD`. Tests drive
//! `JobQueue::revive_stale(stale_before)` directly with a chosen
//! threshold so we can pin the boundary without waiting wall-clock
//! time. One test calls `reap_stale_jobs` end-to-end to prove the
//! wrapper still wires up.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests crash loudly on setup/assert failures; that's the point"
)]

use std::sync::Arc;

use chrono::{Duration as ChronoDuration, Utc};
use forge_jobs::SqliteStorage;
use forge_jobs::storage::{EnqueueRequest, JobStatus};
use forge_jobs::{QueuePolicy, Storage as JobStorage, reap_stale_jobs};
use serde_json::json;

async fn fresh() -> JobStorage {
    let s = Arc::new(
        SqliteStorage::open_in_memory()
            .await
            .expect("open_in_memory"),
    );
    JobStorage::from_one(s)
}

/// Enqueue + claim one job so it lands in `in_progress` with a
/// `heartbeat_at = now`. Returns the claimed id so the caller can
/// look it back up.
async fn enqueue_and_claim(s: &JobStorage, kind: &str) -> forge_jobs::JobId {
    let outcome = s
        .jobs
        .enqueue(
            EnqueueRequest::new(std::borrow::Cow::Owned(kind.to_owned()), json!({}))
                .on_queue("default"),
        )
        .await
        .expect("enqueue");
    let id = outcome.id().clone();
    let claimed = s
        .jobs
        .claim_next("default", "w-0")
        .await
        .expect("claim_next")
        .expect("a row to claim");
    assert_eq!(
        claimed.id, id,
        "claim returned a different row than enqueue"
    );
    id
}

#[tokio::test]
async fn revives_in_progress_job_with_stale_heartbeat() {
    let s = fresh().await;
    let _id = enqueue_and_claim(&s, "noop_stale").await;

    // Pick a threshold in the future so EVERY in-progress row counts
    // as stale. This is the inverse of how `reap_stale_jobs` works in
    // production (it passes `now - STALE_THRESHOLD`), but the
    // contract of `revive_stale` is "any in_progress with
    // heartbeat_at < threshold", and a future threshold gives us
    // deterministic 'definitely stale' rows without sleeping.
    let threshold = Utc::now() + ChronoDuration::hours(1);
    let revived = s.jobs.revive_stale(threshold).await.expect("revive_stale");
    assert_eq!(
        revived, 1,
        "the one in-progress row should have been revived"
    );

    let pending = s
        .jobs
        .list_by_status(None, JobStatus::Failed, 100)
        .await
        .expect("list failed");
    assert_eq!(
        pending.len(),
        1,
        "revived rows transition to Failed (with backoff), not Pending; got {pending:?}"
    );
}

#[tokio::test]
async fn leaves_fresh_in_progress_jobs_alone() {
    let s = fresh().await;
    let _id = enqueue_and_claim(&s, "noop_fresh").await;

    // Threshold in the past → the row's `heartbeat_at = now` is
    // newer than the threshold, so revive_stale must skip it.
    let threshold = Utc::now() - ChronoDuration::hours(1);
    let revived = s.jobs.revive_stale(threshold).await.expect("revive_stale");
    assert_eq!(revived, 0, "fresh in-progress rows must not be revived");

    let in_progress = s
        .jobs
        .list_by_status(None, JobStatus::InProgress, 100)
        .await
        .expect("list in_progress");
    assert_eq!(in_progress.len(), 1, "still in-progress");
}

#[tokio::test]
async fn revived_job_skips_delay_when_backoff_disabled() {
    // Default queue config has backoff_enabled = false; the revived
    // row's scheduled_at should be ~now, not now + 2min (the old
    // hardcoded 2^attempts curve).
    let s = fresh().await;
    let _id = enqueue_and_claim(&s, "noop_no_backoff").await;

    let threshold = Utc::now() + ChronoDuration::hours(1);
    s.jobs.revive_stale(threshold).await.expect("revive_stale");

    let failed = s
        .jobs
        .list_by_status(None, JobStatus::Failed, 100)
        .await
        .expect("list failed");
    assert_eq!(failed.len(), 1, "exactly one revived row");
    let drift = (failed[0].scheduled_at - Utc::now()).num_seconds().abs();
    assert!(
        drift < 5,
        "with backoff off, revived scheduled_at must be ~now; drift={drift}s, scheduled_at={:?}",
        failed[0].scheduled_at
    );
}

#[tokio::test]
async fn revived_job_uses_queue_backoff_when_enabled() {
    let s = fresh().await;
    // `set_backoff` is an UPDATE — the queue row has to exist first.
    s.config
        .ensure_queue("default", 1)
        .await
        .expect("ensure_queue");
    let _id = enqueue_and_claim(&s, "noop_backoff").await;

    // Turn the curve on with a custom base + max so we'd notice a
    // hardcoded fallback. attempts after claim = 1 → expected delay
    // = min(10 * 2^1, 300) = 20s.
    s.config
        .set_backoff(
            "default", /* enabled: */ true, /* base_seconds: */ 10,
            /* max_seconds: */ 300,
        )
        .await
        .expect("set_backoff");

    let threshold = Utc::now() + ChronoDuration::hours(1);
    s.jobs.revive_stale(threshold).await.expect("revive_stale");

    let failed = s
        .jobs
        .list_by_status(None, JobStatus::Failed, 100)
        .await
        .expect("list failed");
    assert_eq!(failed.len(), 1, "exactly one revived row");
    let delay_secs = (failed[0].scheduled_at - Utc::now()).num_seconds();
    // 20s expected, allow a few seconds for test scheduling drift.
    assert!(
        (15..=25).contains(&delay_secs),
        "expected ~20s delay (base=10, attempts=1); got {delay_secs}s"
    );
}

#[tokio::test]
async fn reap_stale_jobs_wrapper_runs_without_panicking() {
    // End-to-end sanity check on the public `reap_stale_jobs`
    // wrapper. The fixed `STALE_THRESHOLD` is too long to wait out,
    // so this assertion is just "no errors, returns a count" —
    // the actual revival math is covered by the direct trait tests
    // above.
    let s = fresh().await;
    let revived = reap_stale_jobs(&s).await.expect("reap_stale_jobs");
    assert_eq!(
        revived, 0,
        "no in-progress rows in a fresh store, nothing to revive"
    );
}

/// Enqueue one job on `queue` with a one-attempt budget and claim it, so
/// the claim alone exhausts `max_attempts`.
async fn claim_last_attempt(s: &JobStorage, queue: &'static str) -> forge_jobs::JobId {
    let id = s
        .jobs
        .enqueue(
            EnqueueRequest::new("noop_budget", json!({}))
                .on_queue(queue)
                .with_max_attempts(1),
        )
        .await
        .expect("enqueue")
        .id()
        .clone();
    let claimed = s
        .jobs
        .claim_next(queue, "w-0")
        .await
        .expect("claim_next")
        .expect("a row to claim");
    assert_eq!(claimed.id, id);
    assert!(claimed.attempts >= claimed.max_attempts, "budget spent");
    id
}

#[tokio::test]
async fn never_dead_revive_never_goes_dead_past_max_attempts() {
    let s = fresh().await;
    s.jobs
        .set_queue_policy("relay", QueuePolicy::new().never_dead())
        .expect("set_queue_policy");
    let relay = claim_last_attempt(&s, "relay").await;
    let plain = claim_last_attempt(&s, "plain").await;

    let revived = s
        .jobs
        .revive_stale(Utc::now() + ChronoDuration::hours(1))
        .await
        .expect("revive_stale");
    assert_eq!(revived, 2);

    let row = s.jobs.get_job(&relay).await.expect("get").expect("row");
    assert_eq!(row.status, JobStatus::Failed, "never-dead revive → failed");
    // Backoff toggle is off, yet the never-dead row backs off on the
    // bounded curve: attempts = 1 → min(60 * 2^1, 1800) = 120s.
    let delay = (row.scheduled_at - Utc::now()).num_seconds();
    assert!(
        (110..=125).contains(&delay),
        "bounded backoff; got {delay}s"
    );
    assert_eq!(
        row.last_error.as_deref(),
        Some("reaped after stale heartbeat")
    );

    let row = s.jobs.get_job(&plain).await.expect("get").expect("row");
    assert_eq!(row.status, JobStatus::Dead, "default queue unchanged");
}

#[tokio::test]
async fn never_dead_revive_caps_backoff_after_many_attempts() {
    // Keep reviving the same row far past its budget: it stays
    // recoverable and the delay stops at the queue's max.
    let s = fresh().await;
    s.config
        .ensure_queue("relay", 1)
        .await
        .expect("ensure_queue");
    s.config
        .set_backoff("relay", false, 1, 2)
        .await
        .expect("set_backoff");
    s.jobs
        .set_queue_policy("relay", QueuePolicy::new().never_dead())
        .expect("set_queue_policy");
    let id = claim_last_attempt(&s, "relay").await;
    for round in 0..2 {
        s.jobs
            .revive_stale(Utc::now() + ChronoDuration::hours(1))
            .await
            .expect("revive_stale");
        let row = s.jobs.get_job(&id).await.expect("get").expect("row");
        assert_eq!(row.status, JobStatus::Failed, "round {round}");
        let delay = (row.scheduled_at - Utc::now()).num_milliseconds();
        assert!(delay <= 2_100, "capped at max=2s; got {delay}ms");
        tokio::time::sleep(std::time::Duration::from_millis(2_100)).await;
        let again = s
            .jobs
            .claim_next("relay", "w-0")
            .await
            .expect("claim_next")
            .expect("revived row is claimable again");
        assert_eq!(again.id, id);
    }
    let row = s.jobs.get_job(&id).await.expect("get").expect("row");
    assert_eq!(row.attempts, 3, "well past max_attempts = 1");
}
