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
use std::time::Duration;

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

/// Upper bounds (seconds) of `forge_relay_delivery_duration_seconds`: one
/// forward attempt, from a fast local destination to the longest request
/// deadline worth having.
pub const DURATION_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0,
];

/// Upper bounds (seconds) of `forge_relay_delivery_age_seconds`: enqueue to
/// the destination's `2xx`, from an idle relay (milliseconds) to a
/// destination outage measured in hours.
pub const AGE_BUCKETS: &[f64] = &[
    0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0, 900.0, 3600.0, 21600.0,
    86400.0,
];

/// A Prometheus histogram with fixed buckets, rendered by hand.
///
/// Each observation lands in exactly one slot (the last is `+Inf`) and the
/// rendered `_bucket` series are their running sums, so `le="+Inf"` always
/// equals `_count` within one scrape even while observations race it.
#[derive(Debug)]
pub struct Histogram {
    bounds: &'static [f64],
    slots: Vec<AtomicU64>,
    sum_micros: AtomicU64,
}

impl Histogram {
    /// An empty histogram over `bounds` (ascending, in seconds).
    #[must_use]
    pub fn new(bounds: &'static [f64]) -> Self {
        Self {
            bounds,
            slots: (0..=bounds.len()).map(|_| AtomicU64::new(0)).collect(),
            sum_micros: AtomicU64::new(0),
        }
    }

    /// Record one observation.
    pub fn observe(&self, value: Duration) {
        let secs = value.as_secs_f64();
        let slot = self
            .bounds
            .iter()
            .position(|le| secs <= *le)
            .unwrap_or(self.bounds.len());
        self.slots[slot].fetch_add(1, Ordering::Relaxed);
        self.sum_micros.fetch_add(
            u64::try_from(value.as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }

    /// Observations so far.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.slots.iter().map(|s| s.load(Ordering::Relaxed)).sum()
    }

    /// `_bucket`, `_sum` and `_count` lines for one labelled series.
    fn render(&self, out: &mut String, name: &str, labels: &str) {
        let mut running = 0u64;
        for (i, slot) in self.slots.iter().enumerate() {
            running += slot.load(Ordering::Relaxed);
            let le = self
                .bounds
                .get(i)
                .map_or_else(|| "+Inf".to_owned(), |b| format!("{b}"));
            let _ = writeln!(out, "{name}_bucket{{{labels},le=\"{le}\"}} {running}");
        }
        #[allow(clippy::cast_precision_loss, reason = "a sum in seconds")]
        let sum = self.sum_micros.load(Ordering::Relaxed) as f64 / 1e6;
        let _ = writeln!(out, "{name}_sum{{{labels}}} {sum:.6}");
        let _ = writeln!(out, "{name}_count{{{labels}}} {running}");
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
    attempt_duration: Histogram,
    delivery_age: Histogram,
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
            attempt_duration: Histogram::new(DURATION_BUCKETS),
            delivery_age: Histogram::new(AGE_BUCKETS),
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

    /// One forward attempt took `took`, whatever it came to.
    pub fn attempt_took(&self, took: Duration) {
        self.attempt_duration.observe(took);
    }

    /// A request was accepted by the destination `age` after it was
    /// enqueued.
    pub fn delivered_after(&self, age: Duration) {
        self.delivery_age.observe(age);
    }

    /// The forward-attempt duration histogram.
    #[must_use]
    pub const fn attempt_durations(&self) -> &Histogram {
        &self.attempt_duration
    }

    /// The enqueue-to-`2xx` histogram.
    #[must_use]
    pub const fn delivery_ages(&self) -> &Histogram {
        &self.delivery_age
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
        for (name, help, pick) in [
            (
                "forge_relay_delivery_duration_seconds",
                "Duration of one forward attempt to the destination, any outcome.",
                (|m: &RouteMetrics| &m.attempt_duration) as fn(&RouteMetrics) -> &Histogram,
            ),
            (
                "forge_relay_delivery_age_seconds",
                "Time from the durable enqueue to the destination's 2xx.",
                |m: &RouteMetrics| &m.delivery_age,
            ),
        ] {
            header(&mut out, name, help, "histogram");
            for m in &self.routes {
                pick(m).render(&mut out, name, &format!("route=\"{}\"", m.route));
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

    #[test]
    fn a_histogram_renders_cumulative_buckets_sum_and_count() {
        let h = Histogram::new(&[0.1, 1.0]);
        h.observe(Duration::from_millis(50));
        h.observe(Duration::from_millis(100));
        h.observe(Duration::from_millis(500));
        h.observe(Duration::from_secs(3));
        let mut out = String::new();
        h.render(&mut out, "x_seconds", "route=\"r\"");
        assert_eq!(
            out,
            "x_seconds_bucket{route=\"r\",le=\"0.1\"} 2\n\
             x_seconds_bucket{route=\"r\",le=\"1\"} 3\n\
             x_seconds_bucket{route=\"r\",le=\"+Inf\"} 4\n\
             x_seconds_sum{route=\"r\"} 3.650000\n\
             x_seconds_count{route=\"r\"} 4\n"
        );
        assert_eq!(h.count(), 4);
    }

    #[test]
    fn the_rendered_text_has_both_histograms_per_route_with_fixed_buckets() {
        let metrics = Metrics::new(["a", "b"]);
        let a = metrics.route("a").unwrap();
        a.attempt_took(Duration::from_millis(20));
        a.delivered_after(Duration::from_secs(2));
        let text = metrics.render_counters();
        assert!(text.contains("# TYPE forge_relay_delivery_duration_seconds histogram"));
        assert!(text.contains("# TYPE forge_relay_delivery_age_seconds histogram"));
        assert!(
            text.contains(
                "forge_relay_delivery_duration_seconds_bucket{route=\"a\",le=\"0.025\"} 1"
            )
        );
        assert!(
            text.contains(
                "forge_relay_delivery_duration_seconds_bucket{route=\"a\",le=\"0.01\"} 0"
            )
        );
        assert!(text.contains("forge_relay_delivery_age_seconds_bucket{route=\"a\",le=\"2.5\"} 1"));
        assert!(text.contains("forge_relay_delivery_age_seconds_count{route=\"b\"} 0"));
        let buckets = text
            .lines()
            .filter(|l| l.starts_with("forge_relay_delivery_age_seconds_bucket{route=\"b\""))
            .count();
        assert_eq!(buckets, AGE_BUCKETS.len() + 1, "fixed buckets plus +Inf");
    }
}
