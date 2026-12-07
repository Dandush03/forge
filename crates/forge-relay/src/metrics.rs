//! Aggregate counters and queue gauges per route, rendered as Prometheus
//! text.
//!
//! Every series carries a `route` label. Counters are per process (sum them
//! across instances); the queue gauges are read from the regional database
//! at scrape time and are the same on every instance of a region. Nothing
//! here is per message.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use forge_jobs::Storage;

/// Why a delivery attempt is retried. Also the `class` label of
/// `forge_relay_delivery_retries_total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RetryClass {
    /// Destination answered `5xx`.
    ServerError,
    /// Destination answered `429`.
    TooManyRequests,
    /// Destination answered another `4xx` (configuration/authentication).
    ClientError,
    /// Destination answered `3xx`; redirects are never followed.
    Redirect,
    /// Destination answered `1xx` or another non-success status.
    OtherStatus,
    /// Connect or total deadline exceeded.
    Timeout,
    /// Connection refused, reset or DNS failure.
    Connect,
    /// Any other transport error.
    Transport,
    /// The stored payload could not be decoded.
    Payload,
}

impl RetryClass {
    /// Every class, in label order.
    pub const ALL: [Self; 9] = [
        Self::ServerError,
        Self::TooManyRequests,
        Self::ClientError,
        Self::Redirect,
        Self::OtherStatus,
        Self::Timeout,
        Self::Connect,
        Self::Transport,
        Self::Payload,
    ];

    /// The metric label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ServerError => "http_5xx",
            Self::TooManyRequests => "http_429",
            Self::ClientError => "http_4xx",
            Self::Redirect => "http_3xx",
            Self::OtherStatus => "http_other",
            Self::Timeout => "timeout",
            Self::Connect => "connect",
            Self::Transport => "transport",
            Self::Payload => "payload",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// One route's counters. Cheap to bump from any task.
#[derive(Debug)]
pub struct RouteMetrics {
    route: String,
    accepted: AtomicU64,
    rejected_auth: AtomicU64,
    rejected_oversize: AtomicU64,
    enqueue_failed: AtomicU64,
    delivered: AtomicU64,
    retried: [AtomicU64; RetryClass::ALL.len()],
}

impl RouteMetrics {
    /// Zeroed counters for `route`.
    #[must_use]
    pub fn new(route: impl Into<String>) -> Self {
        Self {
            route: route.into(),
            accepted: AtomicU64::new(0),
            rejected_auth: AtomicU64::new(0),
            rejected_oversize: AtomicU64::new(0),
            enqueue_failed: AtomicU64::new(0),
            delivered: AtomicU64::new(0),
            retried: Default::default(),
        }
    }

    /// The route (and queue) these counters belong to.
    #[must_use]
    pub fn route(&self) -> &str {
        &self.route
    }

    /// A request was durably enqueued and acknowledged.
    pub fn accepted(&self) {
        self.accepted.fetch_add(1, Ordering::Relaxed);
    }

    /// A request was refused by the route's verifier.
    pub fn rejected_auth(&self) {
        self.rejected_auth.fetch_add(1, Ordering::Relaxed);
    }

    /// A request was refused for exceeding the route's body limit.
    pub fn rejected_oversize(&self) {
        self.rejected_oversize.fetch_add(1, Ordering::Relaxed);
    }

    /// A verified request could not be enqueued (answered `503`).
    pub fn enqueue_failed(&self) {
        self.enqueue_failed.fetch_add(1, Ordering::Relaxed);
    }

    /// A request was accepted by the destination.
    pub fn delivered(&self) {
        self.delivered.fetch_add(1, Ordering::Relaxed);
    }

    /// A delivery attempt failed and was rescheduled.
    pub fn retried(&self, class: RetryClass) {
        self.retried[class.index()].fetch_add(1, Ordering::Relaxed);
    }

    /// Current value of the delivered counter.
    #[must_use]
    pub fn delivered_count(&self) -> u64 {
        self.delivered.load(Ordering::Relaxed)
    }

    /// Current value of the accepted counter.
    #[must_use]
    pub fn accepted_count(&self) -> u64 {
        self.accepted.load(Ordering::Relaxed)
    }
}

/// Ingress commits of this process: how many batches were written and how
/// many requests they held (their ratio is the average batch size).
#[derive(Debug, Default)]
pub struct IngressCommits {
    commits: AtomicU64,
    requests: AtomicU64,
}

impl IngressCommits {
    /// One batch of `requests` requests committed.
    pub fn record(&self, requests: usize) {
        self.commits.fetch_add(1, Ordering::Relaxed);
        self.requests.fetch_add(
            u64::try_from(requests).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }

    /// Batches committed so far.
    #[must_use]
    pub fn commits(&self) -> u64 {
        self.commits.load(Ordering::Relaxed)
    }

    /// Requests in those batches.
    #[must_use]
    pub fn requests(&self) -> u64 {
        self.requests.load(Ordering::Relaxed)
    }
}

/// Every route's counters, in configuration order, and the process's
/// ingress commit counters.
#[derive(Debug)]
pub struct Metrics {
    routes: Vec<Arc<RouteMetrics>>,
    ingress: Arc<IngressCommits>,
}

impl Metrics {
    /// Zeroed counters for each named route.
    #[must_use]
    pub fn new<'a>(routes: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            routes: routes
                .into_iter()
                .map(|r| Arc::new(RouteMetrics::new(r)))
                .collect(),
            ingress: Arc::default(),
        }
    }

    /// The process's ingress commit counters.
    #[must_use]
    pub const fn ingress(&self) -> &Arc<IngressCommits> {
        &self.ingress
    }

    /// The counters of `route`, if it is configured.
    #[must_use]
    pub fn route(&self, route: &str) -> Option<&Arc<RouteMetrics>> {
        self.routes.iter().find(|m| m.route == route)
    }

    /// Prometheus text exposition: every counter and, per route, the queue's
    /// depth by status and the age of its oldest ready-to-run job.
    ///
    /// A route's queue gauges are omitted (and its `forge_relay_queue_up` is
    /// 0) when the database cannot be read.
    pub async fn render(&self, storage: &Storage) -> String {
        let mut out = self.render_counters();
        self.render_queues(storage, &mut out).await;
        out
    }

    fn render_counters(&self) -> String {
        let mut out = String::new();
        let load = |c: &AtomicU64| c.load(Ordering::Relaxed);
        let per_route =
            |out: &mut String, name: &str, help: &str, pick: &dyn Fn(&RouteMetrics) -> u64| {
                header(out, name, help, "counter");
                for m in &self.routes {
                    let _ = writeln!(out, "{name}{{route=\"{}\"}} {}", m.route, pick(m));
                }
            };
        per_route(
            &mut out,
            "forge_relay_requests_accepted_total",
            "Requests durably enqueued and acknowledged.",
            &|m| load(&m.accepted),
        );
        header(
            &mut out,
            "forge_relay_requests_rejected_total",
            "Requests refused before enqueue.",
            "counter",
        );
        for m in &self.routes {
            for (reason, value) in [
                ("unauthenticated", load(&m.rejected_auth)),
                ("oversize", load(&m.rejected_oversize)),
            ] {
                let _ = writeln!(
                    out,
                    "forge_relay_requests_rejected_total{{route=\"{}\",reason=\"{reason}\"}} {value}",
                    m.route
                );
            }
        }
        per_route(
            &mut out,
            "forge_relay_enqueue_failed_total",
            "Verified requests answered 503 because storage did not accept them.",
            &|m| load(&m.enqueue_failed),
        );
        for (name, help, value) in [
            (
                "forge_relay_ingress_commits_total",
                "Ingress batches committed, one transaction each.",
                self.ingress.commits(),
            ),
            (
                "forge_relay_ingress_committed_requests_total",
                "Requests in those batches (divide by the commits for the average batch size).",
                self.ingress.requests(),
            ),
        ] {
            header(&mut out, name, help, "counter");
            let _ = writeln!(out, "{name} {value}");
        }
        per_route(
            &mut out,
            "forge_relay_deliveries_total",
            "Requests accepted by the destination and deleted.",
            &|m| load(&m.delivered),
        );
        header(
            &mut out,
            "forge_relay_delivery_retries_total",
            "Delivery attempts rescheduled, by class.",
            "counter",
        );
        for m in &self.routes {
            for class in RetryClass::ALL {
                let _ = writeln!(
                    out,
                    "forge_relay_delivery_retries_total{{route=\"{}\",class=\"{}\"}} {}",
                    m.route,
                    class.label(),
                    load(&m.retried[class.index()])
                );
            }
        }
        out
    }

    async fn render_queues(&self, storage: &Storage, out: &mut String) {
        let mut up = String::new();
        let mut jobs = String::new();
        let mut ages = String::new();
        for m in &self.routes {
            let route = m.route.as_str();
            let counts = storage.jobs.count_by_status(route).await;
            let oldest = storage.jobs.oldest_ready_at(route).await;
            let _ = writeln!(
                up,
                "forge_relay_queue_up{{route=\"{route}\"}} {}",
                u8::from(counts.is_ok() && oldest.is_ok())
            );
            if let Ok(c) = counts {
                for (status, n) in [
                    ("pending", c.pending),
                    ("scheduled", c.scheduled),
                    ("in_progress", c.in_progress),
                    ("failed", c.failed),
                    ("dead", c.dead),
                ] {
                    let _ = writeln!(
                        jobs,
                        "forge_relay_queue_jobs{{route=\"{route}\",status=\"{status}\"}} {n}"
                    );
                }
            }
            if let Ok(oldest) = oldest {
                let age = oldest.map_or(0.0, |at| {
                    #[allow(clippy::cast_precision_loss, reason = "a gauge in seconds")]
                    let ms = (Utc::now() - at).num_milliseconds().max(0) as f64;
                    ms / 1000.0
                });
                let _ = writeln!(
                    ages,
                    "forge_relay_queue_oldest_ready_age_seconds{{route=\"{route}\"}} {age:.3}"
                );
            }
        }
        header(
            out,
            "forge_relay_queue_up",
            "Whether the route's queue gauges could be read.",
            "gauge",
        );
        out.push_str(&up);
        header(
            out,
            "forge_relay_queue_jobs",
            "Queue rows by route and status (failed = waiting for a retry).",
            "gauge",
        );
        out.push_str(&jobs);
        header(
            out,
            "forge_relay_queue_oldest_ready_age_seconds",
            "Age of the route's oldest pending job that is ready to run (0 when none).",
            "gauge",
        );
        out.push_str(&ages);
    }
}

fn header(out: &mut String, name: &str, help: &str, kind: &str) {
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test assertions")]
mod tests {
    use super::*;

    #[test]
    fn every_class_has_its_own_slot_and_label() {
        let m = RouteMetrics::new("r");
        for (i, class) in RetryClass::ALL.into_iter().enumerate() {
            assert_eq!(class.index(), i);
            m.retried(class);
        }
        let labels: std::collections::HashSet<_> =
            RetryClass::ALL.iter().map(|c| c.label()).collect();
        assert_eq!(labels.len(), RetryClass::ALL.len());
        assert!(m.retried.iter().all(|c| c.load(Ordering::Relaxed) == 1));
    }
}
