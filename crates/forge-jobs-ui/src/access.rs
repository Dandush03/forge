//! What the server lets the panel do and show, and what each queue's policy
//! changes about its numbers.
//!
//! `QueueRoot` fetches [`Capabilities`] once and provides them here with the
//! queue overview, so a card, a table row or the drawer can ask "may I offer
//! this button?" and "what does this count mean on this queue?" without a
//! fetch of its own. The Vue port's `access.ts` is the same contract.
//!
//! **Hidden, not greyed out.** A read-only server does not mount its
//! mutating routes, so a disabled Delete button would be a promise the
//! server cannot keep.

use leptos::prelude::*;

use crate::ipc::{Capabilities, PayloadVisibility, QueueOverview, QueuePolicy};

/// Provided by `QueueRoot`.
#[derive(Clone, Copy, Debug)]
pub struct PanelAccess {
    /// `None` until the server answers. Until then the panel is read-only
    /// with payloads hidden: failing closed for a moment beats flashing a
    /// Delete button at a server that refuses it.
    pub caps: RwSignal<Option<Capabilities>>,
    /// The latest queue overview, for policies, names and counts.
    pub queues: RwSignal<Vec<QueueOverview>>,
}

impl PanelAccess {
    /// Full access and no queues: what a component mounted without
    /// `QueueRoot` gets.
    #[must_use]
    pub fn full() -> Self {
        Self {
            caps: RwSignal::new(Some(Capabilities::default())),
            queues: RwSignal::new(Vec::new()),
        }
    }

    /// No mutating route is mounted, or the capabilities are not known yet.
    /// Tracked.
    #[must_use]
    pub fn read_only(self) -> bool {
        self.caps.with(|c| c.as_ref().is_none_or(|c| c.read_only))
    }

    /// [`Self::read_only`], untracked.
    #[must_use]
    pub fn read_only_untracked(self) -> bool {
        self.caps
            .with_untracked(|c| c.as_ref().is_none_or(|c| c.read_only))
    }

    /// Whether any payload is withheld (or the capabilities are unknown).
    /// Tracked.
    #[must_use]
    pub fn payloads_hidden(self) -> bool {
        self.caps.with(|c| {
            c.as_ref()
                .is_none_or(|c| c.payloads != PayloadVisibility::Full)
        })
    }

    /// Who rewrites the queues' worker count and backoff at its start.
    /// Untracked.
    #[must_use]
    pub fn config_owner_untracked(self) -> Option<String> {
        self.caps
            .with_untracked(|c| c.as_ref().and_then(|c| c.config_owner.clone()))
    }

    /// `queue`'s policy (the default for a queue the overview lacks).
    /// Tracked.
    #[must_use]
    pub fn policy(self, queue: &str) -> QueuePolicy {
        self.queues.with(|qs| policy_of(qs, queue))
    }

    /// Whether a filter on `queue` (`""` = every queue) can never match a
    /// `done` row: the queue deletes its jobs on success, or every queue
    /// the overview knows does. Tracked.
    #[must_use]
    pub fn done_never_kept(self, queue: &str) -> bool {
        self.queues.with(|qs| done_never_kept(qs, queue))
    }

    /// [`Self::policy`], untracked.
    #[must_use]
    pub fn policy_untracked(self, queue: &str) -> QueuePolicy {
        self.queues.with_untracked(|qs| policy_of(qs, queue))
    }

    /// Whether `queue`'s payloads are withheld (unknown capabilities: yes).
    /// Tracked.
    #[must_use]
    pub fn payload_hidden(self, queue: &str) -> bool {
        self.caps
            .with(|c| c.as_ref().is_none_or(|c| c.payload_hidden(queue)))
    }

    /// Whether the payload search box is hidden for a filter on `queue`
    /// (`""` = every queue). Tracked.
    #[must_use]
    pub fn search_hidden(self, queue: &str) -> bool {
        self.caps
            .with(|c| c.as_ref().is_none_or(|c| c.search_hidden(queue)))
    }
}

/// The panel's access, or full access for a component mounted on its own.
#[must_use]
pub fn use_access() -> PanelAccess {
    use_context::<PanelAccess>().unwrap_or_else(PanelAccess::full)
}

fn policy_of(queues: &[QueueOverview], queue: &str) -> QueuePolicy {
    queues
        .iter()
        .find(|q| q.name == queue)
        .map(|q| q.policy)
        .unwrap_or_default()
}

/// [`PanelAccess::done_never_kept`] over a plain list of queues.
#[must_use]
pub fn done_never_kept(queues: &[QueueOverview], queue: &str) -> bool {
    if queue.is_empty() {
        !queues.is_empty() && queues.iter().all(|q| q.policy.delete_on_success)
    } else {
        policy_of(queues, queue).delete_on_success
    }
}

/// The queues a status-wide action would touch, for its confirmation: each
/// queue with rows in `status`, and how many — `alpha (3), beta (1)`.
/// "every queue" when the overview has no count to show.
#[must_use]
pub fn affected_queues(queues: &[QueueOverview], status: &str) -> String {
    let hit: Vec<String> = queues
        .iter()
        .filter_map(|q| {
            let n = match status {
                "pending" => q.counts.pending,
                "in_progress" => q.counts.in_progress,
                "done" => q.counts.done,
                "failed" => q.counts.failed,
                "dead" => q.counts.dead,
                _ => 0,
            };
            (n > 0).then(|| format!("{} ({n})", q.name))
        })
        .collect();
    if hit.is_empty() {
        "every queue".to_owned()
    } else {
        hit.join(", ")
    }
}

/// The confirmation for a Retries / Dead bulk action: scoped to `queue`, or
/// — when `queue` is empty — listing every queue it reaches.
#[must_use]
pub fn failed_bulk_prompt(retry: bool, status: &str, queue: &str, affected: &str) -> String {
    let place = if queue.is_empty() {
        format!("in: {affected}")
    } else {
        format!("in `{queue}`")
    };
    if retry {
        format!("Retry every `{status}` job {place}?")
    } else {
        format!("Delete every `{status}` job {place}?\n\nThis cannot be undone.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::StatusCounts;

    fn queue(name: &str, failed: u64, policy: QueuePolicy) -> QueueOverview {
        let mut q: QueueOverview = serde_json::from_value(serde_json::json!({
            "name": name, "max_workers": 1, "paused": false,
            "retain_done_days": 7, "retain_dead_days": 30,
            "counts": {},
        }))
        .unwrap_or_else(|e| unreachable!("{e}"));
        q.counts = StatusCounts {
            failed,
            ..StatusCounts::default()
        };
        q.policy = policy;
        q
    }

    #[test]
    fn policy_badges_and_attempts() {
        let relay = QueuePolicy {
            delete_on_success: true,
            never_dead: true,
        };
        assert_eq!(relay.badges(), vec!["deletes on delivery", "never dead"]);
        assert!(QueuePolicy::default().badges().is_empty());
        assert_eq!(relay.attempts_label(37, 5), "37");
        assert_eq!(QueuePolicy::default().attempts_label(3, 5), "3/5");
    }

    #[test]
    fn capabilities_hide_payloads_and_search_per_queue() {
        let full = Capabilities::default();
        assert!(!full.payload_hidden("a") && !full.search_hidden(""));
        let hidden = Capabilities {
            payloads: PayloadVisibility::Hidden,
            ..Capabilities::default()
        };
        assert!(hidden.payload_hidden("a") && hidden.search_hidden("a"));
        let partial = Capabilities {
            payloads: PayloadVisibility::Partial,
            payload_hidden_queues: vec!["a".to_owned()],
            ..Capabilities::default()
        };
        assert!(partial.payload_hidden("a") && !partial.payload_hidden("b"));
        assert!(partial.search_hidden("") && partial.search_hidden("a"));
        assert!(!partial.search_hidden("b"));
    }

    #[test]
    fn a_server_without_the_route_means_full_access() {
        let caps: Capabilities = serde_json::from_str("{}").unwrap_or_default();
        assert_eq!(caps, Capabilities::default());
        assert!(!caps.read_only);
        let relay: Capabilities = serde_json::from_value(serde_json::json!({
            "read_only": true, "payloads": "hidden", "payload_hidden_queues": [],
            "policies_known": true, "config_owner": "forge-relay",
        }))
        .unwrap_or_default();
        assert!(relay.read_only && relay.policies_known);
        assert_eq!(relay.config_owner.as_deref(), Some("forge-relay"));
    }

    #[test]
    fn done_is_never_kept_only_where_every_selected_queue_deletes_on_success() {
        let relay = QueuePolicy {
            delete_on_success: true,
            never_dead: true,
        };
        let mixed = vec![
            queue("relay", 0, relay),
            queue("plain", 0, QueuePolicy::default()),
        ];
        assert!(done_never_kept(&mixed, "relay"));
        assert!(!done_never_kept(&mixed, "plain"));
        assert!(
            !done_never_kept(&mixed, ""),
            "a default queue keeps done rows"
        );
        let only_relay = vec![queue("a", 0, relay), queue("b", 0, relay)];
        assert!(done_never_kept(&only_relay, ""));
        assert!(!done_never_kept(&[], ""), "unknown queues: keep the tab");
    }

    #[test]
    fn the_all_queues_prompt_lists_the_queues() {
        let qs = vec![
            queue("alpha", 3, QueuePolicy::default()),
            queue("beta", 1, QueuePolicy::default()),
            queue("idle", 0, QueuePolicy::default()),
        ];
        let affected = affected_queues(&qs, "failed");
        assert_eq!(affected, "alpha (3), beta (1)");
        assert_eq!(
            failed_bulk_prompt(true, "failed", "", &affected),
            "Retry every `failed` job in: alpha (3), beta (1)?"
        );
        assert_eq!(
            failed_bulk_prompt(false, "dead", "alpha", "x"),
            "Delete every `dead` job in `alpha`?\n\nThis cannot be undone."
        );
        assert_eq!(affected_queues(&qs, "dead"), "every queue");
        assert_eq!(policy_of(&qs, "missing"), QueuePolicy::default());
    }
}
