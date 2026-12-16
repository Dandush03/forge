//! The timeline, the per-queue series and the overview read the aggregate
//! metrics of delete-on-success queues (`agg_*` rows) into the same fields
//! the roller's rows fill, so a panel shows a relay queue's throughput and
//! latency without knowing the difference.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test crashes loudly on setup/assert failures"
)]

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use forge_jobs::{
    EnqueueRequest, FinalizeOutcome, MetricBucket, QueuePolicy, SqliteStorage, Storage,
    flush_aggregate_metrics, metric,
};
use forge_jobs_api::handlers;
use serde_json::json;

async fn storage() -> Storage {
    let inner = Arc::new(SqliteStorage::open_in_memory().await.unwrap());
    let storage = Storage::from_one(inner);
    storage.config.ensure_queue("relay", 4).await.unwrap();
    storage.config.ensure_queue("plain", 1).await.unwrap();
    storage
        .jobs
        .set_queue_policy("relay", QueuePolicy::new().delete_on_success().never_dead())
        .unwrap();
    storage
}

/// A minute-aligned instant `mins` minutes before the current minute.
fn minute(mins: i64) -> DateTime<Utc> {
    let now = Utc::now().timestamp();
    DateTime::from_timestamp(now - now.rem_euclid(60) - mins * 60, 0).unwrap()
}

fn count_row(name: &str, at: DateTime<Utc>, n: i64) -> MetricBucket {
    MetricBucket {
        queue: "relay".into(),
        metric: name.into(),
        bucket_start: at,
        count: n,
        sum: 0.0,
        p50: None,
        p95: None,
        p99: None,
        max: 0.0,
    }
}

fn latency_row(name: &str, at: DateTime<Utc>, n: i64, p50: f64, p99: f64) -> MetricBucket {
    MetricBucket {
        queue: "relay".into(),
        metric: name.into(),
        bucket_start: at,
        count: n,
        sum: 0.0,
        p50: Some(p50),
        p95: Some(p99),
        p99: Some(p99),
        max: p99,
    }
}

async fn seed(storage: &Storage, at: DateTime<Utc>) {
    storage
        .jobs
        .add_metric_buckets(&[
            count_row(metric::AGG_ENQUEUED, at, 12),
            count_row(metric::AGG_COMPLETED, at, 10),
            count_row(metric::AGG_RETRIED, at, 2),
            count_row(metric::AGG_FAILED, at, 1),
            latency_row(metric::AGG_PROC_MS, at, 10, 40.0, 90.0),
            latency_row(metric::AGG_TOTAL_MS, at, 10, 120.0, 300.0),
        ])
        .await
        .unwrap();
}

#[tokio::test]
async fn timeline_folds_aggregates_into_the_same_fields() {
    let storage = storage().await;
    let at = minute(3);
    seed(&storage, at).await;

    let buckets = handlers::queue_timeline_range(&storage, at, at + Duration::minutes(2), 60)
        .await
        .unwrap();
    assert_eq!(buckets.len(), 2);
    let b = &buckets[0];
    assert_eq!(
        (b.enqueued, b.completed, b.retried, b.failed, b.started),
        (12, 10, 2, 1, 0)
    );
    assert_eq!(
        (b.processing_p50_ms, b.processing_p99_ms),
        (40, 90),
        "latency from agg_proc_ms"
    );
    assert_eq!((b.total_p50_ms, b.total_p95_ms), (120, 300));
    assert!(
        !b.aggregate_minute_resolution,
        "a minute's resolution is exact"
    );
    assert_eq!(buckets[1].completed, 0);
}

#[tokio::test]
async fn timeline_finer_than_a_minute_says_so() {
    let storage = storage().await;
    let at = minute(3);
    seed(&storage, at).await;
    // 15 s buckets starting half a minute earlier: the minute lands whole
    // in the bucket holding its start (the third), and every bucket says so.
    let from = at - Duration::seconds(30);
    let buckets = handlers::queue_timeline_range(&storage, from, from + Duration::minutes(1), 15)
        .await
        .unwrap();
    assert_eq!(buckets.len(), 4);
    assert_eq!(
        buckets.iter().map(|b| b.completed).collect::<Vec<_>>(),
        [0, 0, 10, 0]
    );
    assert!(buckets.iter().all(|b| b.aggregate_minute_resolution));
    // A minute that started before `from` is not in the window: it is not
    // added to the first bucket on top of the minute that starts there.
    let late = handlers::queue_timeline_range(
        &storage,
        at + Duration::seconds(30),
        at + Duration::seconds(90),
        15,
    )
    .await
    .unwrap();
    assert!(late.iter().all(|b| b.completed == 0));

    // Without aggregate rows in range nothing is marked.
    let empty =
        handlers::queue_timeline_range(&storage, minute(30), minute(30) + Duration::minutes(1), 15)
            .await
            .unwrap();
    assert!(empty.iter().all(|b| !b.aggregate_minute_resolution));
}

#[tokio::test]
async fn metric_series_folds_aggregates() {
    let storage = storage().await;
    let at = minute(3);
    seed(&storage, at).await;
    let series =
        handlers::queue_metric_series(&storage, "relay", at, at + Duration::minutes(2), 60)
            .await
            .unwrap();
    assert_eq!(series[0].enqueued, 12);
    assert_eq!(series[0].completed, 10);
    assert_eq!(series[0].failed, 1);
    assert_eq!(series[0].proc_p50_ms, 40);
    assert_eq!(series[0].total_p99_ms, 300);
    // Another queue's series is untouched.
    let other = handlers::queue_metric_series(&storage, "plain", at, at + Duration::minutes(2), 60)
        .await
        .unwrap();
    assert!(other.iter().all(|b| b.completed == 0 && b.enqueued == 0));
}

#[tokio::test]
async fn overview_reports_deliveries_of_the_last_hour() {
    let storage = storage().await;
    seed(&storage, minute(3)).await;
    // Older than an hour: not counted.
    storage
        .jobs
        .add_metric_buckets(&[count_row(metric::AGG_COMPLETED, minute(90), 99)])
        .await
        .unwrap();
    // Plus one real delivery, flushed by the final flush.
    let id = storage
        .jobs
        .enqueue(EnqueueRequest::new("k", json!({})).on_queue("relay"))
        .await
        .unwrap()
        .id()
        .clone();
    let _ = storage
        .jobs
        .claim_next("relay", "w")
        .await
        .unwrap()
        .unwrap();
    storage
        .jobs
        .finalize(&id, Some("w"), FinalizeOutcome::DoneAndDelete)
        .await
        .unwrap();
    flush_aggregate_metrics(&storage, true).await.unwrap();

    let overview = handlers::queue_overview(&storage).await.unwrap();
    let relay = overview.iter().find(|q| q.name == "relay").unwrap();
    assert_eq!(relay.delivered_last_hour, Some(11));
    let plain = overview.iter().find(|q| q.name == "plain").unwrap();
    assert_eq!(
        plain.delivered_last_hour, None,
        "a default queue has done rows"
    );
}
