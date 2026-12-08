//! Aggregate per-minute metrics for delete-on-success queues.
//!
//! A queue whose policy deletes jobs on success
//! ([`crate::QueuePolicy::delete_on_success`]) keeps no per-job history:
//! its jobs leave no `done` row and no `queue_event` row, so the metrics
//! roller (which reads both) has nothing to roll. This module keeps the
//! numbers such a queue can afford instead: per `(queue, minute)` counts
//! of jobs enqueued, delivered, failed and retried, and the processing and
//! total latency of the delivered ones, accumulated in memory and merged
//! into `metric_bucket` under the `agg_*` names of [`metric`].
//!
//! Nothing here names a job: no id, no kind, no payload, only counts and
//! latency figures per queue and minute.
//!
//! # The latency threshold
//!
//! Counts are always written. Latency rows (`agg_proc_ms`, `agg_total_ms`)
//! are written only from a *contribution* — one process's flush of one
//! `(queue, minute)` — that holds at least
//! [`AGGREGATE_LATENCY_MIN_SAMPLES`] delivered jobs. A smaller contribution
//! adds its counts and drops its latencies. Contributions from several
//! processes (or from one process across a restart) are merged into the
//! same row, so a written latency row is made of one or more contributions
//! of at least five deliveries each: two processes delivering 3 + 3 jobs
//! in a minute write a count of 6 and no latency row at all, and 5 + 3
//! write the five's latency only.
//!
//! Percentiles are nearest-rank over a contribution's samples rounded to
//! three significant digits (exact below one second), so a p99 or the
//! `max` of a small contribution is one delivery's timing, rounded; the
//! threshold is what keeps it one among at least five in the same queue
//! and minute, with nothing stored that could tie it to a job.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};

use super::types::{MetricBucket, metric};

/// Fewest deliveries a contribution needs for its latency to be written.
///
/// A contribution is one process's flush of one `(queue, minute)`. Below it only the counts are written. See the module documentation for
/// exactly what this guarantees.
pub const AGGREGATE_LATENCY_MIN_SAMPLES: i64 = 5;

/// The aggregate bucket width, in seconds: the rollup's base granularity.
const MINUTE_SECS: i64 = 60;

/// Latency samples of one `(queue, minute)` contribution: a sparse
/// histogram of millisecond values rounded to three significant digits, so
/// a busy minute costs a few thousand entries at most rather than one per
/// delivery.
#[derive(Debug, Default)]
struct Histogram {
    counts: HashMap<i64, u32>,
    n: i64,
    sum: i64,
    max: i64,
}

impl Histogram {
    fn record(&mut self, ms: i64) {
        let ms = ms.max(0);
        *self.counts.entry(round_sig3(ms)).or_default() += 1;
        self.n += 1;
        self.sum = self.sum.saturating_add(ms);
        self.max = self.max.max(ms);
    }

    /// Nearest-rank `p`-th percentile (`p` in `1..=100`) of the rounded
    /// samples.
    fn percentile(sorted: &[(i64, u32)], n: i64, p: i64) -> i64 {
        let rank = (p * n + 99) / 100;
        let mut seen = 0i64;
        for (value, count) in sorted {
            seen += i64::from(*count);
            if seen >= rank.max(1) {
                return *value;
            }
        }
        sorted.last().map_or(0, |(v, _)| *v)
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "latency ms and sample counts are far inside f64's exact integer range"
    )]
    fn row(&self, queue: &str, name: &str, bucket_start: DateTime<Utc>) -> MetricBucket {
        let mut sorted: Vec<(i64, u32)> = self.counts.iter().map(|(v, c)| (*v, *c)).collect();
        sorted.sort_unstable_by_key(|(v, _)| *v);
        let pct = |p| Some(Self::percentile(&sorted, self.n, p) as f64);
        MetricBucket {
            queue: queue.to_owned(),
            metric: name.to_owned(),
            bucket_start,
            count: self.n,
            sum: self.sum as f64,
            p50: pct(50),
            p95: pct(95),
            p99: pct(99),
            max: round_sig3(self.max) as f64,
        }
    }
}

/// `ms` rounded down to three significant digits (unchanged below 1000).
const fn round_sig3(ms: i64) -> i64 {
    let mut scale = 1i64;
    let mut v = ms;
    while v >= 1000 {
        v /= 10;
        scale *= 10;
    }
    v * scale
}

/// One `(queue, minute)` worth of aggregates in this process.
#[derive(Debug, Default)]
struct Minute {
    enqueued: i64,
    completed: i64,
    failed: i64,
    retried: i64,
    proc: Histogram,
    total: Histogram,
}

/// Per-process accumulator of the aggregate metrics, shared by every clone
/// of a storage adapter. Filled only for delete-on-success queues (the
/// callers check the policy) and drained by
/// [`crate::JobQueue::drain_aggregate_metrics`].
///
/// The lock is held only for an update or a drain, never across `.await`;
/// a poisoned lock is recovered, since the data is plain counters.
#[derive(Debug, Default)]
pub(super) struct AggregateMetrics {
    /// queue → minute start (Unix seconds) → aggregates.
    queues: Mutex<HashMap<String, BTreeMap<i64, Minute>>>,
}

const fn minute_of(at: DateTime<Utc>) -> i64 {
    let ts = at.timestamp();
    ts - ts.rem_euclid(MINUTE_SECS)
}

impl AggregateMetrics {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, BTreeMap<i64, Minute>>> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `queue`'s aggregates for the minute holding `at`, created when
    /// missing. Allocates the queue name only the first time it is seen.
    fn minute<'a>(
        map: &'a mut HashMap<String, BTreeMap<i64, Minute>>,
        queue: &str,
        at: DateTime<Utc>,
    ) -> Option<&'a mut Minute> {
        if !map.contains_key(queue) {
            map.insert(queue.to_owned(), BTreeMap::new());
        }
        map.get_mut(queue)
            .map(|m| m.entry(minute_of(at)).or_default())
    }

    /// Count one lifecycle event (`enqueued`, `completed`, `failed`,
    /// `retried`; anything else is ignored) of `queue` at `at`.
    pub(super) fn record_event(&self, queue: &str, at: DateTime<Utc>, event_type: &str) {
        let mut g = self.lock();
        Self::count(&mut g, queue, at, event_type);
    }

    fn count(
        map: &mut HashMap<String, BTreeMap<i64, Minute>>,
        queue: &str,
        at: DateTime<Utc>,
        event_type: &str,
    ) {
        if !matches!(event_type, "enqueued" | "completed" | "failed" | "retried") {
            return;
        }
        let Some(slot) = Self::minute(map, queue, at) else {
            return;
        };
        match event_type {
            "enqueued" => slot.enqueued += 1,
            "completed" => slot.completed += 1,
            "failed" => slot.failed += 1,
            _ => slot.retried += 1,
        }
    }

    /// Count several events under one lock (a committed bulk enqueue).
    pub(super) fn record_events<'a>(
        &self,
        events: impl IntoIterator<Item = (&'a str, DateTime<Utc>, &'a str)>,
    ) {
        let mut g = self.lock();
        for (queue, at, event_type) in events {
            Self::count(&mut g, queue, at, event_type);
        }
    }

    /// Record deliveries of jobs that were deleted on success, under one
    /// lock: `(queue, completed_at, enqueued_at, started_at)` each. A job
    /// without `started_at` (finalized without a claim, by an admin path)
    /// counts as delivered and adds only its total latency.
    pub(super) fn record_delivered<'a>(
        &self,
        jobs: impl IntoIterator<Item = (&'a str, DateTime<Utc>, DateTime<Utc>, Option<DateTime<Utc>>)>,
    ) {
        let mut g = self.lock();
        for (queue, completed_at, enqueued_at, started_at) in jobs {
            let Some(m) = Self::minute(&mut g, queue, completed_at) else {
                continue;
            };
            m.completed += 1;
            m.total
                .record((completed_at - enqueued_at).num_milliseconds());
            if let Some(started) = started_at {
                m.proc.record((completed_at - started).num_milliseconds());
            }
        }
    }

    /// Take the aggregates of every minute that ended at or before
    /// `closed_before` (every minute when `None`, for a final flush) as
    /// rows ready for [`crate::JobQueue::add_metric_buckets`]: the non-zero
    /// counts always, the latency rows only from a minute holding at least
    /// [`AGGREGATE_LATENCY_MIN_SAMPLES`] samples.
    pub(super) fn drain(&self, closed_before: Option<DateTime<Utc>>) -> Vec<MetricBucket> {
        let cutoff = closed_before.map(|t| minute_of(t) - MINUTE_SECS);
        let mut taken: Vec<(String, i64, Minute)> = Vec::new();
        {
            let mut g = self.lock();
            for (queue, minutes) in g.iter_mut() {
                let keep = cutoff.map_or_else(BTreeMap::new, |last_closed| {
                    minutes.split_off(&(last_closed + 1))
                });
                let closed = std::mem::replace(minutes, keep);
                taken.extend(closed.into_iter().map(|(at, m)| (queue.clone(), at, m)));
            }
            g.retain(|_, minutes| !minutes.is_empty());
        }
        let mut rows = Vec::new();
        for (queue, at, m) in taken {
            let Some(bucket_start) = DateTime::from_timestamp(at, 0) else {
                continue;
            };
            minute_rows(&queue, bucket_start, &m, &mut rows);
        }
        rows
    }
}

fn minute_rows(queue: &str, bucket_start: DateTime<Utc>, m: &Minute, out: &mut Vec<MetricBucket>) {
    for (name, n) in [
        (metric::AGG_ENQUEUED, m.enqueued),
        (metric::AGG_COMPLETED, m.completed),
        (metric::AGG_FAILED, m.failed),
        (metric::AGG_RETRIED, m.retried),
    ] {
        if n > 0 {
            out.push(count_row(queue, name, bucket_start, n));
        }
    }
    for (name, h) in [
        (metric::AGG_PROC_MS, &m.proc),
        (metric::AGG_TOTAL_MS, &m.total),
    ] {
        if h.n >= AGGREGATE_LATENCY_MIN_SAMPLES {
            out.push(h.row(queue, name, bucket_start));
        }
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "counts are far inside f64's exact integer range"
)]
fn count_row(queue: &str, name: &str, bucket_start: DateTime<Utc>, n: i64) -> MetricBucket {
    MetricBucket {
        queue: queue.to_owned(),
        metric: name.to_owned(),
        bucket_start,
        count: n,
        sum: n as f64,
        p50: None,
        p95: None,
        p99: None,
        max: n as f64,
    }
}

/// Merge one rollup row into another, as `add_metric_buckets` does.
///
/// The semantics of [`crate::JobQueue::add_metric_buckets`]: `count` and `sum` add up, `max`,
/// `p95` and `p99` take the larger, and `p50` is the count-weighted mean of
/// the two (the same conventions the readers use to coarsen buckets). A
/// percentile missing on one side takes the other's.
#[allow(
    clippy::cast_precision_loss,
    reason = "counts are far inside f64's exact integer range"
)]
pub fn merge_metric_bucket(into: &mut MetricBucket, add: &MetricBucket) {
    let (a, b) = (into.count.max(0) as f64, add.count.max(0) as f64);
    into.p50 = match (into.p50, add.p50) {
        (Some(x), Some(y)) if a + b > 0.0 => Some(x.mul_add(a, y * b) / (a + b)),
        (x, y) => x.or(y),
    };
    let greater = |x: Option<f64>, y: Option<f64>| match (x, y) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    };
    into.p95 = greater(into.p95, add.p95);
    into.p99 = greater(into.p99, add.p99);
    into.count += add.count;
    into.sum += add.sum;
    into.max = into.max.max(add.max);
}

/// `rows` with every repeated `(queue, metric, bucket_start)` merged into
/// its first occurrence ([`merge_metric_bucket`]), so one statement never
/// touches the same row twice.
pub(super) fn coalesce(rows: &[MetricBucket]) -> Vec<MetricBucket> {
    let mut out: Vec<MetricBucket> = Vec::with_capacity(rows.len());
    let mut index: HashMap<(&str, &str, DateTime<Utc>), usize> = HashMap::new();
    for r in rows {
        let key = (r.queue.as_str(), r.metric.as_str(), r.bucket_start);
        if let Some(&i) = index.get(&key) {
            merge_metric_bucket(&mut out[i], r);
        } else {
            index.insert(key, out.len());
            out.push(r.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::float_cmp,
        reason = "unit tests crash loudly; the compared f64 values are exact integers"
    )]
    use super::*;
    use chrono::TimeDelta;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    fn deliver(acc: &AggregateMetrics, queue: &str, n: i64, minute: i64) {
        let done = at(minute + 30);
        acc.record_delivered((0..n).map(|i| {
            (
                queue,
                done,
                done - TimeDelta::milliseconds(100 + i * 10),
                Some(done - TimeDelta::milliseconds(10 + i)),
            )
        }));
    }

    fn find<'a>(rows: &'a [MetricBucket], name: &str) -> Option<&'a MetricBucket> {
        rows.iter().find(|r| r.metric == name)
    }

    #[test]
    fn four_deliveries_write_counts_only() {
        let acc = AggregateMetrics::default();
        deliver(&acc, "relay", AGGREGATE_LATENCY_MIN_SAMPLES - 1, 1_000_020);
        let rows = acc.drain(None);
        assert_eq!(find(&rows, metric::AGG_COMPLETED).unwrap().count, 4);
        assert!(find(&rows, metric::AGG_PROC_MS).is_none());
        assert!(find(&rows, metric::AGG_TOTAL_MS).is_none());
    }

    #[test]
    fn five_deliveries_write_latency() {
        let acc = AggregateMetrics::default();
        deliver(&acc, "relay", AGGREGATE_LATENCY_MIN_SAMPLES, 1_000_020);
        let rows = acc.drain(None);
        assert_eq!(find(&rows, metric::AGG_COMPLETED).unwrap().count, 5);
        let total = find(&rows, metric::AGG_TOTAL_MS).unwrap();
        assert_eq!(total.count, 5);
        // 100, 110, 120, 130, 140 ms
        assert_eq!(total.p50, Some(120.0));
        assert_eq!(total.p99, Some(140.0));
        assert_eq!(total.max, 140.0);
        assert_eq!(total.sum, 600.0);
        let proc = find(&rows, metric::AGG_PROC_MS).unwrap();
        assert_eq!(proc.count, 5);
        assert_eq!(proc.p50, Some(12.0));
    }

    #[test]
    fn drain_keeps_the_open_minute() {
        let acc = AggregateMetrics::default();
        deliver(&acc, "relay", 2, 1_000_020);
        deliver(&acc, "relay", 3, 1_000_080);
        // At 1_000_100 the minute starting 1_000_080 is still open.
        let rows = acc.drain(Some(at(1_000_100)));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bucket_start, at(1_000_020));
        assert_eq!(rows[0].count, 2);
        let rest = acc.drain(None);
        assert_eq!(rest[0].bucket_start, at(1_000_080));
        assert_eq!(rest[0].count, 3);
        assert!(acc.drain(None).is_empty(), "drained twice is empty");
    }

    #[test]
    fn events_count_by_type() {
        let acc = AggregateMetrics::default();
        let t = at(1_000_020);
        acc.record_events([
            ("q", t, "enqueued"),
            ("q", t, "enqueued"),
            ("q", t, "started"),
            ("q", t, "retried"),
        ]);
        acc.record_event("q", t, "failed");
        let rows = acc.drain(None);
        assert_eq!(find(&rows, metric::AGG_ENQUEUED).unwrap().count, 2);
        assert_eq!(find(&rows, metric::AGG_RETRIED).unwrap().count, 1);
        assert_eq!(find(&rows, metric::AGG_FAILED).unwrap().count, 1);
        assert!(
            find(&rows, metric::AGG_COMPLETED).is_none(),
            "zero → no row"
        );
    }

    #[test]
    fn rounding_keeps_three_significant_digits() {
        assert_eq!(round_sig3(999), 999);
        assert_eq!(round_sig3(1_234), 1_230);
        assert_eq!(round_sig3(98_765), 98_700);
        assert_eq!(round_sig3(0), 0);
    }

    #[test]
    fn merge_adds_counts_weights_p50_and_takes_the_worst_tail() {
        let row = |count, p50, p99, max| MetricBucket {
            queue: "q".into(),
            metric: metric::AGG_TOTAL_MS.into(),
            bucket_start: at(60),
            count,
            sum: 0.0,
            p50: Some(p50),
            p95: Some(p99),
            p99: Some(p99),
            max,
        };
        let mut a = row(5, 100.0, 200.0, 250.0);
        merge_metric_bucket(&mut a, &row(15, 200.0, 150.0, 300.0));
        assert_eq!(a.count, 20);
        assert_eq!(a.p50, Some(175.0));
        assert_eq!(a.p99, Some(200.0));
        assert_eq!(a.max, 300.0);
        let merged = coalesce(&[row(5, 100.0, 1.0, 1.0), row(5, 300.0, 2.0, 2.0)]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].count, 10);
        assert_eq!(merged[0].p50, Some(200.0));
    }
}
