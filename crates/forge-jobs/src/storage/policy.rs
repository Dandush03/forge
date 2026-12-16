//! Opt-in, per-queue lifecycle policies.
//!
//! A queue with the default [`QueuePolicy`] behaves exactly as it always
//! has: successful jobs are kept as `done` until retention sweeps them,
//! failures move to `dead` once `max_attempts` is spent, and `dead` rows
//! age out. A policy changes that for one named queue only, and lives in
//! code — it is registered on the process (see
//! [`crate::QueueRuntime::with_queue_policy`] or
//! [`crate::JobQueue::set_queue_policy`]), never persisted, so it needs no
//! schema change.
//!
//! **Every process that shares the queue database must register the same
//! policies.** The reaper (on every replica) and the retention sweep (on
//! the lease holder) act on all queues; a process that has not registered
//! the policy treats the queue as a default queue and would, for example,
//! move a stale job to `dead` after `max_attempts`.

use std::collections::HashMap;
use std::sync::RwLock;

use super::types::JobStatus;

/// Lifecycle rules for one queue. Construct with [`QueuePolicy::new`] and
/// the builder methods; the default value is the legacy behaviour.
///
/// ```
/// use forge_jobs::QueuePolicy;
///
/// // A delivery relay: forget a job the moment it is delivered, and never
/// // give up on one that has not been.
/// let relay = QueuePolicy::new().delete_on_success().never_dead();
/// assert!(relay.deletes_on_success() && relay.is_never_dead());
/// assert!(QueuePolicy::default().is_default());
/// ```
///
/// ## Error strings
///
/// On a queue with any non-default policy the runtime truncates every
/// error message it stores (`last_error`, `error_history`) to
/// [`QueuePolicy::MAX_ERROR_LEN`] bytes. The queue never writes the
/// payload into those fields itself, but it cannot tell what a handler's
/// message contains: **handlers must not put payloads, raw upstream
/// request/response bodies, phone numbers or credentials in
/// `JobOutcome::Failed` / `Dead` / `Retry` reasons.** Use a short,
/// classifying reason such as `"upstream 503"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct QueuePolicy {
    delete_on_success: bool,
    never_dead: bool,
}

impl QueuePolicy {
    /// Longest error message, in bytes, stored for a job on a queue with a
    /// non-default policy. Longer messages are cut at a char boundary.
    pub const MAX_ERROR_LEN: usize = 256;

    /// The default policy: legacy behaviour, identical to registering
    /// nothing.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            delete_on_success: false,
            never_dead: false,
        }
    }

    /// Delete the job row when its handler returns `JobOutcome::Done`,
    /// instead of keeping it as `done` until retention.
    ///
    /// The delete is a single guarded statement — it only removes the row
    /// while it is still `in_progress` and owned by the finalizing worker,
    /// the same guard an ordinary finalize uses, so a stale worker whose
    /// claim was reaped and re-claimed cannot delete the new owner's row.
    /// The job's `queue_event` timeline rows are removed in the same
    /// transaction, and no new timeline rows are recorded for this queue:
    /// its jobs leave no per-job history behind. Queue depth and
    /// oldest-pending age stay observable through
    /// [`crate::JobQueue::count_by_status`] and
    /// [`crate::JobQueue::oldest_ready_at`]; delivered/retried counters
    /// are the consumer's to keep.
    ///
    /// Deletion is logical: database WAL, replicas and backups keep the
    /// old bytes for as long as their own lifecycle does.
    #[must_use]
    pub const fn delete_on_success(mut self) -> Self {
        self.delete_on_success = true;
        self
    }

    /// Never move a job to `dead` on its own, and never expire one that has
    /// not succeeded.
    ///
    /// - `JobOutcome::Failed` and `JobOutcome::Retry` never become `dead`
    ///   however many attempts were spent; `max_attempts` is ignored.
    /// - A stale-heartbeat revive by the reaper never becomes `dead`
    ///   either.
    /// - Failures always back off on the queue's exponential curve
    ///   (`min(base * 2^attempts, max)`, from the queue's backoff config,
    ///   even when its `backoff_enabled` toggle is off) so a long outage
    ///   retries at a bounded rate rather than in a hot loop.
    /// - Retention never removes `pending`, `failed`, `in_progress` **or
    ///   `dead`** rows of this queue, and the superseded-retry sweep leaves
    ///   its `failed` rows alone.
    ///
    /// A handler that returns `JobOutcome::Dead` (it can prove a retry
    /// would also fail), or an operator cancel, still lands the job in
    /// `dead` — the runtime honours that explicit decision instead of
    /// retrying forever. Such a row is kept, payload included, exempt from
    /// age-based cleanup, until an operator requeues or deletes it.
    #[must_use]
    pub const fn never_dead(mut self) -> Self {
        self.never_dead = true;
        self
    }

    /// Whether a successful job is deleted instead of kept as `done`.
    #[must_use]
    pub const fn deletes_on_success(&self) -> bool {
        self.delete_on_success
    }

    /// Whether the queue never moves jobs to `dead` on its own and never
    /// expires undelivered ones.
    #[must_use]
    pub const fn is_never_dead(&self) -> bool {
        self.never_dead
    }

    /// Whether this is the legacy default (no rule changed).
    #[must_use]
    pub const fn is_default(&self) -> bool {
        !self.delete_on_success && !self.never_dead
    }

    /// `message`, cut to [`Self::MAX_ERROR_LEN`] bytes when this policy is
    /// not the default. Default queues keep their messages untouched.
    #[must_use]
    pub fn bound_error(&self, mut message: String) -> String {
        if !self.is_default() && message.len() > Self::MAX_ERROR_LEN {
            let mut cut = Self::MAX_ERROR_LEN;
            while !message.is_char_boundary(cut) {
                cut -= 1;
            }
            message.truncate(cut);
        }
        message
    }

    /// Whether age-based cleanup may delete this queue's rows in `status`.
    /// A never-dead queue only ever expires `done` rows.
    pub(crate) const fn allows_cleanup(self, status: JobStatus) -> bool {
        !self.never_dead || matches!(status, JobStatus::Done)
    }
}

/// Process-local registry of the policies set on each queue. Shared by
/// every clone of a storage adapter (and its event buffer). Queues that
/// were never registered read as [`QueuePolicy::default`].
#[derive(Debug, Default)]
pub struct QueuePolicies {
    by_queue: RwLock<HashMap<String, QueuePolicy>>,
}

impl QueuePolicies {
    /// Set (or, with the default policy, reset) `queue`'s policy.
    pub fn set(&self, queue: &str, policy: QueuePolicy) {
        let mut map = self
            .by_queue
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if policy.is_default() {
            map.remove(queue);
        } else {
            map.insert(queue.to_owned(), policy);
        }
    }

    /// `queue`'s policy, or the default when none was registered.
    pub fn get(&self, queue: &str) -> QueuePolicy {
        self.by_queue
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(queue)
            .copied()
            .unwrap_or_default()
    }

    /// Names of the queues registered as never-dead, sorted so the SQL
    /// built from them is stable.
    pub fn never_dead_queues(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .by_queue
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(_, p)| p.is_never_dead())
            .map(|(q, _)| q.clone())
            .collect();
        out.sort_unstable();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_changes_nothing() {
        let p = QueuePolicy::default();
        assert_eq!(p, QueuePolicy::new());
        assert!(p.is_default());
        let long = "x".repeat(QueuePolicy::MAX_ERROR_LEN * 4);
        assert_eq!(p.bound_error(long.clone()), long, "default keeps messages");
        for s in [
            JobStatus::Done,
            JobStatus::Dead,
            JobStatus::Failed,
            JobStatus::Pending,
        ] {
            assert!(p.allows_cleanup(s));
        }
    }

    #[test]
    fn policy_bounds_error_at_a_char_boundary() {
        let p = QueuePolicy::new().never_dead();
        // 'é' is two bytes, so MAX_ERROR_LEN falls mid-char after a
        // one-byte prefix.
        let msg = format!("a{}", "é".repeat(QueuePolicy::MAX_ERROR_LEN));
        let bounded = p.bound_error(msg);
        assert!(bounded.len() <= QueuePolicy::MAX_ERROR_LEN);
        assert_eq!(bounded.len(), QueuePolicy::MAX_ERROR_LEN - 1);
        assert_eq!(p.bound_error("short".to_owned()), "short");
    }

    #[test]
    fn never_dead_only_expires_done_rows() {
        let p = QueuePolicy::new().never_dead();
        assert!(p.allows_cleanup(JobStatus::Done));
        assert!(!p.allows_cleanup(JobStatus::Dead));
        assert!(!p.allows_cleanup(JobStatus::Failed));
        assert!(!p.allows_cleanup(JobStatus::Pending));
        assert!(!p.allows_cleanup(JobStatus::InProgress));
    }

    #[test]
    fn registry_sets_resets_and_lists() {
        let r = QueuePolicies::default();
        assert!(r.get("relay").is_default());
        r.set("relay", QueuePolicy::new().never_dead().delete_on_success());
        r.set("purge", QueuePolicy::new().delete_on_success());
        assert!(r.get("relay").is_never_dead());
        assert_eq!(r.never_dead_queues(), vec!["relay".to_owned()]);
        r.set("relay", QueuePolicy::default());
        assert!(r.get("relay").is_default());
        assert_eq!(r.never_dead_queues(), [] as [String; 0]);
    }
}
