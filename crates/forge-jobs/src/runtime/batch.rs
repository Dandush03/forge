//! The opt-in batched worker of a queue (see
//! [`crate::QueueRuntime::with_claim_batch`]).
//!
//! The default per-slot workers each claim one job, run it, finalize it and
//! repeat, with a process-row heartbeat around every job: about eight
//! database round trips per job. A batched queue instead runs **one** worker
//! per process that keeps up to this process's share of the queue's
//! `max_workers` jobs in flight, exactly as many as the per-slot workers
//! would run concurrently:
//!
//! - it claims as many jobs as it has free slots (up to the batch cap) in one
//!   statement ([`crate::JobQueue::claim_batch`]), only when a slot is free,
//!   so nothing waits claimed behind a slow job;
//! - each job runs its handler in its own task, as a per-slot worker would;
//! - one heartbeat task refreshes every held job's row in one statement
//!   ([`crate::JobQueue::heartbeat_jobs`]) and observes cancel requests and
//!   lost ownership per job;
//! - successes on a delete-on-success queue are deleted together, in one
//!   guarded statement per group of completions
//!   ([`crate::JobQueue::finalize_delete_batch`]); every other outcome is
//!   finalized on its own, exactly as by a per-slot worker.
//!
//! Two things keep the claims few and cheap under a backlog:
//!
//! - **Claims resume near the last row this process claimed**
//!   ([`crate::JobQueue::claim_batch_after`], from [`CURSOR_MARGIN`] before
//!   it), so they skip the head of the claim index, where the entries of
//!   rows already claimed and deleted pile up until vacuum. A full claim
//!   from the head runs at least every [`FULL_SCAN_EVERY`] (and whenever
//!   there is no position yet), and keeps running as long as it finds rows
//!   behind the scan start, so a row that committed late with an earlier
//!   `scheduled_at`, a higher-priority row, or one skipped under another
//!   claim's lock is claimed within about that time, oldest first.
//! - **A claim takes a full batch when jobs are quick.** While the last
//!   claim came back full, jobs are still running and they usually take
//!   less time than a claim, a worker with fewer free slots than a batch
//!   waits up to one claim's time ([`LINGER_MAX`] at most) for the rest to
//!   finish before claiming. Without that, the claim for the first freed
//!   slot runs while the others free up, and claims alternate between a
//!   few rows and the rest: half a batch on average, so half the throughput
//!   when the destination is fast. Jobs slower than a claim never wait.
//!
//! And one thing gets them out of a backlog again: **a claim cycle that
//! runs slow while claims come back full refreshes the queue table's
//! statistics**
//! ([`crate::JobQueue::refresh_statistics`], at most every
//! [`REFRESH_EVERY`] per worker, see [`StatsRefresh`]).
//!
//! Lowering the share (or pausing the queue) stops new claims; jobs already
//! running finish. A crash leaves every held row `in_progress` until its
//! heartbeat goes stale and the reaper revives it, as for a per-slot worker.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio::task::{JoinError, JoinSet};
use tokio_util::sync::CancellationToken;

use super::handler::{HandlerRegistry, JobCtx, JobOutcome};
use super::{
    HEARTBEAT_INTERVAL, IDLE_POLL, RateLimiter, Router, RunningJobs, WORKER_CAP,
    deregister_running_job, idle_wait, log_handler_outcome, register_running_job, settle,
};
use crate::storage::types::{ClaimPosition, FinalizeOutcome, JobId, JobRecord};
use crate::storage::{HeartbeatStatus, Storage};

/// Everything a queue's batched worker and its job tasks share.
pub(super) struct BatchEnv {
    pub storage: Storage,
    pub handlers: Arc<HandlerRegistry>,
    pub router: Arc<dyn Router>,
    pub queue_name: String,
    pub host_id: String,
    pub running_jobs: RunningJobs,
    pub rate_limit: Arc<RateLimiter>,
    /// Most jobs one claim may take.
    pub max_claim: usize,
    /// Where the queue's claims resume.
    pub cursor: Mutex<ClaimCursor>,
    /// Smoothed run time of the queue's jobs, in microseconds.
    pub job_micros: AtomicU64,
    /// When this worker last refreshed the queue table's statistics.
    pub refresh: Mutex<StatsRefresh>,
}

/// Fold `sample` into the smoothed value `into` (weight 1/8).
fn smooth(into: Duration, sample: Duration) -> Duration {
    (into * 7 + sample.min(Duration::from_secs(60))) / 8
}

/// Longest time between two full claims (from the head of the claim
/// order) of one queue in one process.
pub(super) const FULL_SCAN_EVERY: Duration = Duration::from_millis(200);

/// How far before the cursor (in `scheduled_at`) a claim after it starts
/// scanning.
pub(super) const CURSOR_MARGIN: chrono::TimeDelta = chrono::TimeDelta::milliseconds(250);

/// Longest a worker waits for more of its jobs to finish before a claim
/// smaller than a batch.
pub(super) const LINGER_MAX: Duration = Duration::from_millis(5);

/// A claim cycle (the claim and the batched delete beside it) that came back
/// full and took at least this long is slow (see [`StatsRefresh`]). A
/// healthy cycle takes a few milliseconds, and a few tens while vacuum
/// lags; one whose statements read the whole table takes hundreds.
pub(super) const SLOW_CYCLE: Duration = Duration::from_millis(100);

/// This many slow cycles in a row are taken as a sign that the planner
/// works from stale statistics: one slow cycle is as likely a vacuum or
/// checkpoint stall, which a refresh would not help.
pub(super) const SLOW_STREAK: u32 = 3;

/// A worker refreshes the queue table's statistics at most this often, and
/// never while its last refresh is still running. Short, because one
/// refresh can land before the backlog is in the table and count it as
/// drained again: the next slow claim tries again.
pub(super) const REFRESH_EVERY: Duration = Duration::from_secs(5);

/// When to refresh the queue table's statistics.
///
/// A queue table is usually analyzed (by autovacuum) while it is drained:
/// almost every row is dead and none is ready. From those statistics the
/// planner reckons the table a few hundred rows, and plans the claim, the
/// batched delete and the heartbeat to read all of it: sort every ready row,
/// or walk a whole index for a few ids. Harmless while the queue is drained;
/// once a backlog forms, every statement costs the whole backlog, claims
/// fall further behind, and delivery does not recover until autovacuum
/// happens to analyze again (measured: a paced 10,000 req/s route fell to
/// 2,100–2,400 msg/s, its claims or its deletes taking 100 ms to over a
/// second). Claim cycles that stay slow yet come back full are that state,
/// so the worker refreshes the statistics then, while the backlog is in the
/// table to be counted.
#[derive(Debug, Default)]
pub(super) struct StatsRefresh {
    last: Option<Instant>,
    /// Slow full cycles in a row.
    streak: u32,
    /// Set while a refresh runs; cleared by the refresh task.
    running: Arc<std::sync::atomic::AtomicBool>,
}

impl StatsRefresh {
    /// Whether a claim cycle that came back full and took `took` calls, at
    /// `now`, for a refresh: the last [`SLOW_STREAK`] full cycles were
    /// slow, the last refresh started [`REFRESH_EVERY`] ago or more and has
    /// ended. If so, it is recorded as started, and the returned flag is to
    /// be cleared when it ends.
    fn due(&mut self, now: Instant, took: Duration) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        let recent = self
            .last
            .is_some_and(|at| now.saturating_duration_since(at) < REFRESH_EVERY);
        if took < SLOW_CYCLE {
            self.streak = 0;
            return None;
        }
        self.streak += 1;
        if self.streak < SLOW_STREAK || recent || self.running.load(Ordering::Acquire) {
            return None;
        }
        self.streak = 0;
        self.last = Some(now);
        self.running.store(true, Ordering::Release);
        Some(self.running.clone())
    }
}

/// The claim-order position after which a queue's next claim scans, and
/// when its last full claim started.
#[derive(Debug, Default)]
pub(super) struct ClaimCursor {
    after: Option<ClaimPosition>,
    full_at: Option<Instant>,
    /// The last full claim found rows behind the cursor's scan start:
    /// claim from the head until one does not.
    lagging: bool,
}

impl ClaimCursor {
    /// Where the next claim starts scanning: [`CURSOR_MARGIN`] before the
    /// cursor, or (`None`) from the head when there is no position yet, the
    /// last full claim is [`FULL_SCAN_EVERY`] old, or it found rows behind
    /// the scan start. Choosing a full claim restarts that clock.
    fn next_claim(&mut self, now: Instant) -> Option<ClaimPosition> {
        let fresh = self
            .full_at
            .is_some_and(|at| now.saturating_duration_since(at) < FULL_SCAN_EVERY);
        match &self.after {
            Some(after) if fresh && !self.lagging => Some(scan_start(after)),
            _ => {
                self.full_at = Some(now);
                None
            }
        }
    }

    /// Record what a claim returned: whether a full claim (`full`) found
    /// rows behind the scan start, and move the cursor up to the last
    /// claimed row, never back.
    fn advance(&mut self, claimed: &[JobRecord], full: bool) {
        let positions: Vec<ClaimPosition> = claimed.iter().map(ClaimPosition::of).collect();
        self.record(&positions, full);
    }

    fn record(&mut self, claimed: &[ClaimPosition], full: bool) {
        if full {
            let start = self.after.as_ref().map(scan_start);
            self.lagging = start.is_some_and(|start| claimed.iter().any(|p| !p.is_after(&start)));
        }
        if let Some(last) = claimed.last()
            && self.after.as_ref().is_none_or(|after| last.is_after(after))
        {
            self.after = Some(last.clone());
        }
    }
}

/// Where a scan after `after` starts: [`CURSOR_MARGIN`] earlier, so rows
/// of a commit that landed just after the claim that moved the cursor
/// (concurrent ingress commits finish out of order) are still seen.
fn scan_start(after: &ClaimPosition) -> ClaimPosition {
    ClaimPosition {
        priority: after.priority,
        scheduled_at: after.scheduled_at - CURSOR_MARGIN,
        id: JobId::new(""),
    }
}

/// Jobs this worker holds (claimed and not yet finalized), with their
/// cancel tokens, for the heartbeat task.
type Held = Arc<Mutex<HashMap<JobId, CancellationToken>>>;

fn lock(held: &Held) -> std::sync::MutexGuard<'_, HashMap<JobId, CancellationToken>> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The batched worker's process id: one per queue per process.
pub(super) fn process_id(queue_name: &str, host_id: &str) -> String {
    format!("{queue_name}-batch-{host_id}")
}

/// Run the queue's batched worker until `cancel`, keeping at most
/// `*capacity` jobs in flight, then let the running jobs finish.
#[allow(
    clippy::too_many_lines,
    reason = "one claim → run → collect → delete cycle; splitting it would scatter the in-flight set's lifetime"
)]
pub(super) async fn batch_worker_loop(
    env: Arc<BatchEnv>,
    mut capacity: watch::Receiver<usize>,
    cancel: CancellationToken,
) {
    let process_id = process_id(&env.queue_name, &env.host_id);
    if let Err(e) = env
        .storage
        .procs
        .register(&process_id, &env.queue_name, &env.host_id)
        .await
    {
        tracing::error!(?e, %process_id, "batch worker: register failed; exiting");
        return;
    }
    tracing::info!(queue = %env.queue_name, worker_id = %process_id, max_claim = env.max_claim, "batch worker spawned");

    let held: Held = Arc::default();
    let heartbeat_stop = CancellationToken::new();
    let heartbeat = tokio::spawn(heartbeat_loop(
        env.storage.clone(),
        process_id.clone(),
        held.clone(),
        heartbeat_stop.clone(),
    ));
    let mut running: JoinSet<Option<JobId>> = JoinSet::new();
    let mut delivered: Vec<JobId> = Vec::new();
    let mut capacity_open = true;
    // The last claim came back full: more work is likely waiting.
    let mut backlog = false;
    // This pass already waited for more jobs to finish before claiming.
    let mut lingered = false;
    // Smoothed time of one claim (with the delete beside it).
    let mut claim_time = LINGER_MAX / 4;

    loop {
        while let Some(done) = running.try_join_next() {
            collect(done, &mut delivered);
        }
        if cancel.is_cancelled() {
            break;
        }

        let slots = (*capacity.borrow()).min(WORKER_CAP);
        let free = slots.saturating_sub(running.len());
        let want = free.min(env.max_claim);
        let batch = slots.min(env.max_claim);
        let job_time = Duration::from_micros(env.job_micros.load(Ordering::Relaxed));
        if backlog
            && !lingered
            && want > 0
            && want < batch
            && !running.is_empty()
            && job_time < claim_time
        {
            // See the module docs: wait (once, up to one claim's time) for
            // a full batch of free slots rather than claim a few rows now.
            lingered = true;
            let until = tokio::time::Instant::now() + claim_time;
            tokio::select! {
                biased;
                () = cancel.cancelled() => {}
                () = async {
                    while let Some(done) = running.join_next().await {
                        collect(done, &mut delivered);
                        if slots.saturating_sub(running.len()) >= batch {
                            break;
                        }
                    }
                } => {}
                () = tokio::time::sleep_until(until) => {}
            }
            continue;
        }
        lingered = false;
        // The delete of the last completions and the claim for the slots
        // they freed touch different rows: one round trip, not two.
        let claim = async {
            if want == 0 {
                return None;
            }
            Some(claim(&env, &process_id, want).await)
        };
        let started = Instant::now();
        let ((), claimed) = tokio::join!(flush(&env, &process_id, &held, &mut delivered), claim);
        let cycle = started.elapsed();
        if want > 0 {
            claim_time = smooth(claim_time, cycle).min(LINGER_MAX);
        }
        let mut got = 0;
        if let Some(claimed) = claimed {
            match claimed {
                Ok(jobs) => {
                    got = jobs.len();
                    for job in jobs {
                        spawn_job(&env, &process_id, &held, &cancel, &mut running, job);
                    }
                }
                Err(e) => {
                    tracing::warn!(?e, %process_id, "batch worker: claim failed, backing off 1s");
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => break,
                        () = tokio::time::sleep(Duration::from_secs(1)) => {}
                    }
                    continue;
                }
            }
            backlog = got == want;
            if backlog {
                refresh_statistics_if_due(&env, cycle);
            }
            if got == want {
                // A full claim: more work may be waiting for the slots
                // still free.
                continue;
            }
        }

        if running.is_empty() && *capacity.borrow() == 0 {
            // Paused or no share: new work cannot be claimed, so a wake
            // for it is no reason to look. Wait for the share to change
            // (the heartbeat task keeps the process row fresh).
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                changed = capacity.changed(), if capacity_open => capacity_open = changed.is_ok(),
                () = tokio::time::sleep(IDLE_POLL), if !capacity_open => {}
            }
            continue;
        }
        if running.is_empty() {
            // Nothing in flight and nothing to claim: the per-slot
            // workers' idle path (cool-down sleep, or wake / idle poll).
            if idle_wait(&env.storage, &env.queue_name, &process_id, &cancel).await {
                break;
            }
            continue;
        }
        let slots_free = want > got;
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            Some(done) = running.join_next() => collect(done, &mut delivered),
            changed = capacity.changed(), if capacity_open => capacity_open = changed.is_ok(),
            _ = env.storage.jobs.wait_for_work(&env.queue_name, IDLE_POLL), if slots_free => {}
        }
    }

    while let Some(done) = running.join_next().await {
        collect(done, &mut delivered);
    }
    flush(&env, &process_id, &held, &mut delivered).await;
    heartbeat_stop.cancel();
    if let Err(e) = heartbeat.await {
        tracing::warn!(?e, %process_id, "batch worker: heartbeat task join failed");
    }
    if let Err(e) = env.storage.procs.deregister(&process_id).await {
        tracing::warn!(?e, %process_id, "batch worker: deregister failed on exit");
    }
    tracing::debug!(%process_id, "batch worker: stop");
}

/// Claim up to `want` jobs, after the queue's cursor or from the head (see
/// [`ClaimCursor::next_claim`]), and advance the cursor.
async fn claim(
    env: &BatchEnv,
    process_id: &str,
    want: usize,
) -> crate::storage::Result<Vec<JobRecord>> {
    let after = lock_cursor(env).next_claim(Instant::now());
    let full = after.is_none();
    let jobs = match &after {
        Some(after) => {
            env.storage
                .jobs
                .claim_batch_after(&env.queue_name, process_id, want, after)
                .await?
        }
        None => {
            env.storage
                .jobs
                .claim_batch(&env.queue_name, process_id, want)
                .await?
        }
    };
    lock_cursor(env).advance(&jobs, full);
    Ok(jobs)
}

/// Refresh the queue table's statistics, in a task of its own, when a claim
/// cycle that came back full took `took` and [`StatsRefresh`] says so.
fn refresh_statistics_if_due(env: &BatchEnv, took: Duration) {
    let due = env
        .refresh
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .due(Instant::now(), took);
    let Some(running) = due else { return };
    let storage = env.storage.clone();
    let queue = env.queue_name.clone();
    tokio::spawn(async move {
        tracing::info!(%queue, ?took, "batch worker: a claim cycle ran slow under a backlog; refreshing the queue table's statistics");
        if let Err(e) = storage.jobs.refresh_statistics().await {
            tracing::warn!(?e, %queue, "batch worker: statistics refresh failed");
        }
        running.store(false, Ordering::Release);
    });
}

fn lock_cursor(env: &BatchEnv) -> std::sync::MutexGuard<'_, ClaimCursor> {
    env.cursor.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A finished job task: `Some(id)` is a success to delete in the next
/// batch. A handler's panic is caught inside the task and finalized as a
/// failure, so a `JoinError` here means forge's own code panicked.
fn collect(done: Result<Option<JobId>, JoinError>, delivered: &mut Vec<JobId>) {
    match done {
        Ok(Some(id)) => delivered.push(id),
        Ok(None) => {}
        Err(e) => tracing::error!(?e, "batch worker: job task panicked"),
    }
}

/// Delete every collected success in one guarded statement. On error the
/// ids stay collected (and heartbeated) and the next pass retries them.
async fn flush(env: &BatchEnv, process_id: &str, held: &Held, delivered: &mut Vec<JobId>) {
    if delivered.is_empty() {
        return;
    }
    match env
        .storage
        .jobs
        .finalize_delete_batch(delivered, process_id)
        .await
    {
        Ok(()) => {
            let mut map = lock(held);
            for id in delivered.drain(..) {
                map.remove(&id);
            }
        }
        Err(e) => {
            tracing::error!(?e, %process_id, jobs = delivered.len(), "batch worker: batched delete failed; retrying");
        }
    }
}

fn spawn_job(
    env: &Arc<BatchEnv>,
    process_id: &str,
    held: &Held,
    worker_cancel: &CancellationToken,
    running: &mut JoinSet<Option<JobId>>,
    job: JobRecord,
) {
    // Per-job token, as for a per-slot worker: child of the worker's so
    // shutdown reaches the handler, cancellable alone by `request_cancel`
    // and by the heartbeat's view of the row.
    let job_cancel = worker_cancel.child_token();
    register_running_job(&env.running_jobs, &job.id, job_cancel.clone());
    lock(held).insert(job.id.clone(), job_cancel.clone());
    running.spawn(run_job(
        env.clone(),
        process_id.to_owned(),
        held.clone(),
        worker_cancel.clone(),
        job_cancel,
        job,
    ));
}

/// Run one claimed job and finalize it, except a delete-on-success success,
/// which is returned for the batched delete.
async fn run_job(
    env: Arc<BatchEnv>,
    process_id: String,
    held: Held,
    worker_cancel: CancellationToken,
    job_cancel: CancellationToken,
    job: JobRecord,
) -> Option<JobId> {
    let started = Instant::now();
    let outcome = match env.handlers.get(&job.kind) {
        Some(handler) => {
            let ctx = JobCtx {
                storage: &env.storage,
                router: env.router.as_ref(),
                rate_limit: env.rate_limit.as_ref(),
                job_id: job.id.clone(),
                process_id: &process_id,
                host_id: &env.host_id,
                cancel: job_cancel.clone(),
            };
            super::guard::caught(handler.run_claimed(ctx, &job), &job).await
        }
        None => JobOutcome::Failed(format!("no handler registered for kind: {}", job.kind)),
    };
    let took = smooth(
        Duration::from_micros(env.job_micros.load(Ordering::Relaxed)),
        started.elapsed(),
    );
    env.job_micros.store(
        u64::try_from(took.as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    deregister_running_job(&env.running_jobs, &job.id);
    let user_cancelled = !worker_cancel.is_cancelled() && job_cancel.is_cancelled();
    let finalize = settle(&env.storage, &env.queue_name, &job, outcome, user_cancelled).await;
    log_handler_outcome(&job, &job.id, &finalize);
    if matches!(finalize, FinalizeOutcome::DoneAndDelete) {
        return Some(job.id);
    }
    if let Err(e) = env
        .storage
        .jobs
        .finalize(&job.id, Some(&process_id), finalize)
        .await
    {
        tracing::error!(?e, job_id = ?job.id, %process_id, "batch worker: finalize failed");
    }
    lock(&held).remove(&job.id);
    None
}

/// Every `HEARTBEAT_INTERVAL`: refresh every held row in one statement,
/// signal the handler of a row whose cancel was requested or whose
/// ownership was lost, and refresh the process row.
async fn heartbeat_loop(storage: Storage, process_id: String, held: Held, stop: CancellationToken) {
    let mut tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    tick.tick().await;
    let mut signalled: HashSet<JobId> = HashSet::new();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => return,
            _ = tick.tick() => {}
        }
        let (ids, tokens): (Vec<JobId>, Vec<CancellationToken>) = lock(&held)
            .iter()
            .map(|(id, token)| (id.clone(), token.clone()))
            .unzip();
        if !ids.is_empty() {
            match super::guard::bounded(storage.jobs.heartbeat_jobs(&ids, &process_id)).await {
                Ok(statuses) => {
                    for ((id, token), status) in ids.iter().zip(&tokens).zip(statuses) {
                        let why = match status {
                            HeartbeatStatus::CancelRequested => {
                                "cancel requested; signalling handler"
                            }
                            HeartbeatStatus::Lost => {
                                "lost row ownership (reaped + re-claimed); stopping handler"
                            }
                            _ => continue,
                        };
                        // A job the main loop finalized since the snapshot
                        // is gone for a good reason: leave it alone.
                        let still_held = lock(&held).contains_key(id);
                        if still_held && signalled.insert(id.clone()) {
                            tracing::warn!(job_id = %id.as_str(), %process_id, "heartbeat: {why}");
                            token.cancel();
                        }
                    }
                }
                Err(e) => tracing::warn!(?e, %process_id, "heartbeat: batched job update failed"),
            }
        }
        {
            let map = lock(&held);
            signalled.retain(|id| map.contains_key(id));
        }
        if let Err(e) =
            super::guard::bounded(storage.procs.heartbeat(&process_id, ids.first().cloned())).await
        {
            tracing::warn!(?e, %process_id, "heartbeat: process update failed");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test assertions")]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;

    fn at(priority: i32, second: u32, id: &str) -> ClaimPosition {
        ClaimPosition {
            priority,
            scheduled_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, second).unwrap(),
            id: JobId::new(id),
        }
    }

    #[test]
    fn claim_order_is_priority_then_schedule_then_id() {
        assert!(at(0, 1, "a").is_after(&at(0, 0, "z")));
        assert!(at(0, 0, "b").is_after(&at(0, 0, "a")));
        assert!(at(1, 0, "a").is_after(&at(0, 9, "z")));
        assert!(!at(0, 0, "a").is_after(&at(0, 0, "a")));
    }

    #[test]
    fn the_first_claim_is_full_then_claims_resume_near_the_cursor() {
        let mut cursor = ClaimCursor::default();
        let t0 = Instant::now();
        assert_eq!(cursor.next_claim(t0), None, "no position yet: full");
        cursor.record(&[at(0, 4, "d"), at(0, 5, "e")], true);
        let start = scan_start(&at(0, 5, "e"));
        assert_eq!(
            start.scheduled_at,
            at(0, 5, "e").scheduled_at - CURSOR_MARGIN
        );
        assert_eq!(cursor.next_claim(t0), Some(start.clone()));
        assert_eq!(
            cursor.next_claim(
                t0 + FULL_SCAN_EVERY
                    .checked_sub(Duration::from_millis(1))
                    .unwrap()
            ),
            Some(start)
        );
    }

    #[test]
    fn a_full_claim_runs_every_interval_and_restarts_the_clock() {
        let mut cursor = ClaimCursor::default();
        let t0 = Instant::now();
        assert_eq!(cursor.next_claim(t0), None);
        cursor.record(&[at(0, 5, "e")], true);
        let t1 = t0 + FULL_SCAN_EVERY;
        assert_eq!(cursor.next_claim(t1), None, "interval passed: full");
        cursor.record(&[at(0, 6, "f")], true);
        assert_eq!(
            cursor.next_claim(t1 + Duration::from_millis(1)),
            Some(scan_start(&at(0, 6, "f"))),
            "the full claim restarted the clock"
        );
    }

    #[test]
    fn full_claims_continue_while_they_find_rows_behind_the_cursor() {
        let mut cursor = ClaimCursor::default();
        let t0 = Instant::now();
        let _ = cursor.next_claim(t0);
        cursor.record(&[at(0, 50, "x")], true);
        let t1 = t0 + FULL_SCAN_EVERY;
        assert_eq!(cursor.next_claim(t1), None);
        // Stragglers well behind the cursor: the next claim is full too.
        cursor.record(&[at(0, 10, "b"), at(0, 11, "c")], true);
        assert_eq!(cursor.next_claim(t1), None, "still lagging");
        // Nothing behind any more: back to the cursor.
        cursor.record(&[at(0, 51, "y")], true);
        assert_eq!(cursor.next_claim(t1), Some(scan_start(&at(0, 51, "y"))));
        // A row inside the margin is not lag.
        let t2 = t1 + FULL_SCAN_EVERY;
        assert_eq!(cursor.next_claim(t2), None);
        cursor.record(&[at(0, 51, "w")], true);
        assert!(cursor.next_claim(t2).is_some());
    }

    #[test]
    fn the_cursor_never_moves_back() {
        let mut cursor = ClaimCursor::default();
        cursor.record(&[at(0, 5, "e")], false);
        cursor.record(&[at(0, 2, "b")], false);
        let t0 = Instant::now();
        let _ = cursor.next_claim(t0);
        assert_eq!(cursor.next_claim(t0), Some(scan_start(&at(0, 5, "e"))));
        cursor.record(&[at(0, 7, "g")], false);
        assert_eq!(cursor.next_claim(t0), Some(scan_start(&at(0, 7, "g"))));
    }

    #[test]
    fn smoothing_moves_an_eighth_of_the_way() {
        let s = smooth(Duration::from_millis(8), Duration::from_millis(16));
        assert_eq!(s, Duration::from_millis(9));
        assert_eq!(
            smooth(Duration::ZERO, Duration::from_secs(3600)),
            Duration::from_secs(60) / 8,
            "a hung job counts as at most a minute"
        );
    }

    #[test]
    fn statistics_are_refreshed_after_slow_cycles_in_a_row_once_an_interval_one_at_a_time() {
        let mut refresh = StatsRefresh::default();
        let t0 = Instant::now();
        let slow = SLOW_CYCLE;
        let quick = SLOW_CYCLE.checked_sub(Duration::from_millis(1)).unwrap();
        let streak = |refresh: &mut StatsRefresh, at: Instant| {
            (1..SLOW_STREAK).for_each(|_| assert!(refresh.due(at, slow).is_none()));
            refresh.due(at, slow)
        };
        assert!(refresh.due(t0, quick).is_none(), "a quick cycle is healthy");
        for _ in 1..SLOW_STREAK {
            assert!(refresh.due(t0, slow).is_none(), "one stall is not enough");
        }
        // A quick cycle starts the count again: the full streak is needed.
        assert!(refresh.due(t0, quick).is_none());
        // Due after a slow streak.
        let running = streak(&mut refresh, t0).unwrap();
        let soon = t0 + REFRESH_EVERY.checked_sub(Duration::from_millis(1)).unwrap();
        assert!(
            streak(&mut refresh, soon).is_none(),
            "not twice within the interval"
        );
        let later = t0 + REFRESH_EVERY;
        assert!(
            streak(&mut refresh, later).is_none(),
            "not while the last refresh runs"
        );
        running.store(false, Ordering::Release);
        assert!(refresh.due(later, slow).is_some());
    }
}
