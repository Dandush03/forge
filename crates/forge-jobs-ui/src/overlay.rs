//! Shared "one line per worker" overlay machinery for the Resources and
//! DB-health panels. Both fetch per-`host_id` series from the rollup and
//! overlay one line per live worker, labeled by the worker's composed name
//! (or `host_id` when it set no prefix), colored by a cycling palette.
//!
//! Each panel supplies its series-typed accessors to [`merge_overlay`]
//! (one shared bucket-alignment rule) and hands the resulting
//! [`OverlayBucket`] rows to an [`OverlayCard`].

use std::sync::Arc;

use chrono::{DateTime, Utc};
use forge_charts::{AreaChart, Series, TooltipSlot, YFormat};
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

use crate::chart_card::ExpandableChart;
use crate::chart_fmt::BUCKET_SECS;
use crate::timeline::bucket_label;

/// Series color classes cycled across workers (mapped to CSS vars in
/// `panel.css` as `--charts-series-worker-N`). Wraps for clusters larger
/// than the palette — distinct adjacent colors matter more than global
/// uniqueness on a busy chart.
const WORKER_SERIES_CLASSES: [&str; 6] = [
    "worker-0", "worker-1", "worker-2", "worker-3", "worker-4", "worker-5",
];

/// Palette class for the `i`-th worker, wrapping past the palette size.
#[must_use]
pub const fn worker_class(i: usize) -> &'static str {
    WORKER_SERIES_CLASSES[i % WORKER_SERIES_CLASSES.len()]
}

/// Stable per-worker identity for a chart: which `host_id`'s buckets feed
/// the line and the human label on it. Panels sort these deterministically
/// so a worker keeps the same color across polls.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkerMeta {
    pub host: String,
    pub name: String,
}

/// One x-tick across all workers: the bucket instant plus one value per
/// worker, in the panel's worker order. The host series share an aligned
/// bucket grid (same window + count), so index `i` is the same instant for
/// every worker.
#[derive(Clone)]
pub struct OverlayBucket {
    pub at: DateTime<Utc>,
    pub vals: Vec<f64>,
}

/// Merge per-`host_id` series into per-instant overlay rows — one value
/// per worker in `order`, aligned by bucket index. Generic over the host
/// series `S` and its bucket `B` via accessors so the Resources and
/// DB-health panels share one alignment rule (the 0.0 fill for a worker
/// missing a bucket keeps every line index-aligned with the shared
/// crosshair); a divergence here would desync the panels silently.
pub fn merge_overlay<S, B>(
    series: &[S],
    order: &[WorkerMeta],
    host_of: impl Fn(&S) -> &str,
    buckets_of: impl Fn(&S) -> &[B],
    at_of: impl Fn(&B) -> DateTime<Utc>,
    pick: impl Fn(&B) -> f64,
) -> Vec<OverlayBucket> {
    use std::collections::HashMap;
    let by_host: HashMap<&str, &S> = series.iter().map(|s| (host_of(s), s)).collect();
    let spine = series
        .iter()
        .map(|s| buckets_of(s).len())
        .max()
        .unwrap_or(0);
    (0..spine)
        .map(|i| {
            let at = series
                .iter()
                .find_map(|s| buckets_of(s).get(i).map(&at_of))
                .unwrap_or_default();
            let vals = order
                .iter()
                .map(|w| {
                    by_host
                        .get(w.host.as_str())
                        .and_then(|s| buckets_of(s).get(i))
                        .map_or(0.0, &pick)
                })
                .collect();
            OverlayBucket { at, vals }
        })
        .collect()
}

/// One overlay chart card: one line per worker, legend keyed by worker
/// name. Wraps the chart in an [`ExpandableChart`] so it pops to a
/// viewport-sized modal (the 3-up cards are too small to read several
/// lines + a legend + the time axis). `data` is the panel's already-merged
/// rows (one value per worker per instant); `value_fmt` renders the
/// tooltip value in the metric's unit.
#[component]
#[allow(
    clippy::too_many_arguments,
    reason = "a chart card has many distinct knobs; bundling them into a struct would just move the noise"
)]
pub fn OverlayCard(
    label: &'static str,
    ws: Vec<WorkerMeta>,
    data: Signal<Vec<OverlayBucket>>,
    y_format: YFormat,
    value_fmt: fn(f64) -> String,
    crosshair: RwSignal<Option<usize>>,
    pinned: RwSignal<Option<usize>>,
) -> impl IntoView {
    let series: Vec<Series> = ws
        .iter()
        .enumerate()
        .map(|(i, w)| Series::area(w.name.clone(), worker_class(i)))
        .collect();
    let names: Vec<String> = ws.iter().map(|w| w.name.clone()).collect();

    // One render closure drives both the inline and the modal chart; the
    // wrapper passes the height. Series/names/format are cloned per call
    // (a handful of workers), so the closure stays `Fn`.
    let render = move |height: u32| {
        view! {
            <AreaChart
                data=data
                x_label=|r: &OverlayBucket| bucket_label(r.at, BUCKET_SECS)
                y_values=|r: &OverlayBucket| r.vals.clone()
                series=series.clone()
                height=height
                class="queue-perqueue-chart"
                y_format=y_format.clone()
                tooltip=overlay_tooltip(data, names.clone(), value_fmt)
                crosshair=crosshair
                pinned=pinned
            />
        }
    };

    view! {
        <section class="queue-metrics-card">
            <ExpandableChart label=label render=render />
        </section>
    }
}

/// Tooltip listing every worker's value for the hovered bucket, colored
/// by the same palette slot as its line. Built here (not via
/// `chart_fmt::tooltip_for`) because worker labels are runtime strings,
/// not the `&'static str` that helper's `TipRows` requires.
fn overlay_tooltip(
    data: Signal<Vec<OverlayBucket>>,
    names: Vec<String>,
    value_fmt: fn(f64) -> String,
) -> TooltipSlot {
    Arc::new(move |idx: usize| {
        let Some(b) = data.with(|v| v.get(idx).cloned()) else {
            return view! { <div></div> }.into_any();
        };
        let when = bucket_label(b.at, BUCKET_SECS);
        let names = names.clone();
        view! {
            <div class="charts-tooltip-card">
                <div class="charts-tooltip-date">{ when }</div>
                { b.vals.iter().enumerate().map(|(i, v)| {
                    let dot = format!("charts-tooltip-dot charts-series-{}", worker_class(i));
                    let label = names.get(i).cloned().unwrap_or_default();
                    let val = value_fmt(*v);
                    view! {
                        <div class="charts-tooltip-row">
                            <span class=dot></span>
                            <span class="charts-tooltip-label">{ label }</span>
                            <span class="charts-tooltip-value">{ val }</span>
                        </div>
                    }
                }).collect_view() }
            </div>
        }
        .into_any()
    })
}

/// Tooltip value formatter for percent metrics (CPU%, disk-used%, pool%).
/// Shared so both panels render percentages identically.
#[must_use]
pub fn pct_value(v: f64) -> String {
    format!("{v:.1}%")
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::float_cmp,
        reason = "unit test: unwrap crashes loudly on setup failure; the f64 values compared are exact"
    )]
    use super::{WorkerMeta, merge_overlay};
    use chrono::{DateTime, Utc};

    struct Series {
        host: String,
        buckets: Vec<Bucket>,
    }
    struct Bucket {
        at: DateTime<Utc>,
        v: f64,
    }

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    #[test]
    fn merge_overlay_orders_by_worker_and_zero_fills_missing_buckets() {
        let series = vec![
            Series {
                host: "h1".into(),
                buckets: vec![
                    Bucket { at: at(60), v: 1.0 },
                    Bucket {
                        at: at(120),
                        v: 2.0,
                    },
                ],
            },
            // h2 is missing the second bucket.
            Series {
                host: "h2".into(),
                buckets: vec![Bucket {
                    at: at(60),
                    v: 10.0,
                }],
            },
        ];
        // Deliberately order h2 before h1 (opposite of series order) to
        // prove `vals` follows `order`, not the series slice.
        let order = vec![
            WorkerMeta {
                host: "h2".into(),
                name: "b".into(),
            },
            WorkerMeta {
                host: "h1".into(),
                name: "a".into(),
            },
        ];
        let rows = merge_overlay(
            &series,
            &order,
            |s: &Series| s.host.as_str(),
            |s: &Series| s.buckets.as_slice(),
            |b: &Bucket| b.at,
            |b: &Bucket| b.v,
        );
        assert_eq!(rows.len(), 2, "spine = longest series");
        assert_eq!(rows[0].at, at(60));
        assert_eq!(rows[0].vals, vec![10.0, 1.0], "order = [h2, h1]");
        assert_eq!(rows[1].at, at(120));
        assert_eq!(
            rows[1].vals,
            vec![0.0, 2.0],
            "h2 missing this bucket → 0.0, index-aligned",
        );
    }

    #[test]
    fn merge_overlay_no_series_is_empty() {
        let series: Vec<Series> = vec![];
        let order: Vec<WorkerMeta> = vec![];
        let rows = merge_overlay(
            &series,
            &order,
            |s: &Series| s.host.as_str(),
            |s: &Series| s.buckets.as_slice(),
            |b: &Bucket| b.at,
            |b: &Bucket| b.v,
        );
        assert!(rows.is_empty());
    }
}
