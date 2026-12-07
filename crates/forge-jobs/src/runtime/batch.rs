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
//! Lowering the share (or pausing the queue) stops new claims; jobs already
//! running finish. A crash leaves every held row `in_progress` until its
//! heartbeat goes stale and the reaper revives it, as for a per-slot worker.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::{JoinError, JoinSet};
use tokio_util::sync::CancellationToken;

use super::handler::{HandlerRegistry, JobCtx, JobOutcome};
use super::{
    HEARTBEAT_INTERVAL, IDLE_POLL, RateLimiter, Router, RunningJobs, WORKER_CAP,
    deregister_running_job, idle_wait, log_handler_outcome, register_running_job, settle,
};
use crate::storage::types::{FinalizeOutcome, JobId, JobRecord};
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

    loop {
        while let Some(done) = running.try_join_next() {
            collect(done, &mut delivered);
        }
        if cancel.is_cancelled() {
            break;
        }

        let free = (*capacity.borrow())
            .min(WORKER_CAP)
            .saturating_sub(running.len());
        let want = free.min(env.max_claim);
        // The delete of the last completions and the claim for the slots
        // they freed touch different rows: one round trip, not two.
        let claim = async {
            if want == 0 {
                return None;
            }
            Some(
                env.storage
                    .jobs
                    .claim_batch(&env.queue_name, &process_id, want)
                    .await,
            )
        };
        let ((), claimed) = tokio::join!(flush(&env, &process_id, &held, &mut delivered), claim);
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

/// A finished job task: `Some(id)` is a success to delete in the next
/// batch; a panicked task is logged (its row stays `in_progress` until the
/// reaper revives it, as for a per-slot worker that panicked).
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
            handler.run_claimed(ctx, &job).await
        }
        None => JobOutcome::Failed(format!("no handler registered for kind: {}", job.kind)),
    };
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
            match storage.jobs.heartbeat_jobs(&ids, &process_id).await {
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
        if let Err(e) = storage
            .procs
            .heartbeat(&process_id, ids.first().cloned())
            .await
        {
            tracing::warn!(?e, %process_id, "heartbeat: process update failed");
        }
    }
}
