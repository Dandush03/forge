//! Collapsible "DB health" panel — storage-backend query latency,
//! throughput, and connection-pool saturation read from the
//! `metric_bucket` rollup.
//!
//! Answers the operator's spike-time question: "is the DB the
//! bottleneck right now — should I scale workers up or down?"
//! Diagnostic story:
//! - high throughput + low latency + moderate pool % → healthy,
//!   workers can scale up;
//! - high throughput + climbing p99 + pool % near 100 → saturated,
//!   workers should scale down;
//! - low throughput + lots of idle → headroom.
//!
//! Mirror of [`crate::resources::ResourcesPanel`]: same poll shape, same
//! crosshair model, same overlay machinery ([`crate::overlay`]). Each
//! chart is collapsed to one representative line per worker (latency→p95,
//! throughput→total ops/min, pool→used%/in-use) so N workers overlay
//! cleanly; the full p50/p95/p99 breakdown is a single-worker detail that
//! the rollup still carries for a future drill-down.

use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use leptos::leptos_dom::helpers::set_interval_with_handle;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::chart_fmt::{BUCKET_SECS, count_y_format, pct_y_format};
use crate::ipc::{DbHealthBucket, DbHealthHostSeries, IpcCtx};
use crate::overlay::{OverlayBucket, OverlayCard, WorkerMeta, merge_overlay, pct_value};
use crate::timeline::{fmt_ms, latency_y_format};

const WINDOW_SECS: i64 = 60 * 60;
const POLL_MS: u64 = 5_000;

/// Build the per-metric merged-row signal for one chart, picking `pick`
/// out of each [`DbHealthBucket`]. The bucket-alignment rule lives in
/// [`merge_overlay`]; this only supplies the DB-health-typed accessors.
fn metric_data(
    series: RwSignal<Vec<DbHealthHostSeries>>,
    order: Vec<WorkerMeta>,
    pick: fn(&DbHealthBucket) -> f64,
) -> Signal<Vec<OverlayBucket>> {
    Signal::derive(move || {
        series.with(|r| {
            merge_overlay(
                r,
                &order,
                |s: &DbHealthHostSeries| s.host.as_str(),
                |s: &DbHealthHostSeries| s.buckets.as_slice(),
                |b: &DbHealthBucket| b.at,
                pick,
            )
        })
    })
}

#[component]
pub fn DbHealthPanel() -> impl IntoView {
    let expanded = RwSignal::new(false);
    let series = RwSignal::new(Vec::<DbHealthHostSeries>::new());
    let load_err = RwSignal::new(Option::<String>::None);
    let crosshair = RwSignal::new(Option::<usize>::None);
    let pinned = RwSignal::new(Option::<usize>::None);
    // Worker roster (host + label), sorted for stable colors. Memo so the
    // charts rebuild only when the *set* changes; a same-roster poll just
    // updates the data signals feeding the existing charts.
    let workers = Memo::new(move |_| {
        series.with(|r| {
            let mut ws: Vec<WorkerMeta> = r
                .iter()
                .map(|s| WorkerMeta {
                    host: s.host.clone(),
                    name: s.display_name().to_owned(),
                })
                .collect();
            ws.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.host.cmp(&b.host)));
            ws
        })
    });
    let ipc_ctx = expect_context::<IpcCtx>();

    let refresh = {
        let ipc_ctx = ipc_ctx.clone();
        move || {
            if !expanded.get_untracked() {
                return;
            }
            let to = Utc::now();
            let from = to - ChronoDuration::seconds(WINDOW_SECS);
            let ipc = ipc_ctx.clone();
            spawn_local(async move {
                match ipc.queue_db_series(from, to, BUCKET_SECS).await {
                    Ok(rows) => {
                        series.set(rows);
                        load_err.set(None);
                    }
                    Err(e) => load_err.set(Some(e.to_string())),
                }
            });
        }
    };

    let refresh_for_effect = refresh.clone();
    Effect::new(move |_| {
        let _ = expanded.get();
        refresh_for_effect();
    });
    let handle = set_interval_with_handle(refresh, Duration::from_millis(POLL_MS)).ok();
    on_cleanup(move || {
        if let Some(h) = handle {
            h.clear();
        }
    });

    let toggle = move |_| expanded.update(|e| *e = !*e);
    let chevron = move || if expanded.get() { "▾" } else { "▸" };

    view! {
        <section class="queue-perqueue">
            <header class="queue-perqueue-head" on:click=toggle>
                <button class="queue-perqueue-toggle" type="button">{ chevron }</button>
                <h3>"DB health"</h3>
                <span class="queue-metrics-sub">
                    "storage backend · per worker · query latency + pool saturation · click to expand"
                </span>
            </header>

            { move || load_err.get().map(|e| view! {
                <div class="queue-panel-err">{ "DB health: " }{ e }</div>
            }) }

            <Show when=move || expanded.get() fallback=|| ()>
                { move || {
                    let ws = workers.get();
                    view! {
                        <div class="queue-perqueue-body queue-section-grid queue-section-grid-3">
                            <OverlayCard label="Write latency (p95)" ws=ws.clone() data=metric_data(series, ws.clone(), |b| b.write_p95_ms as f64) y_format=latency_y_format() value_fmt=ms_value crosshair=crosshair pinned=pinned/>
                            <OverlayCard label="Throughput (ops/min)" ws=ws.clone() data=metric_data(series, ws.clone(), |b| (b.reads_per_min + b.writes_per_min) as f64) y_format=count_y_format() value_fmt=count_value crosshair=crosshair pinned=pinned/>
                            // Pool charts are real on Postgres; on SQLite
                            // there's no server-side pool to read, so the
                            // lines sit at zero — the honest answer for an
                            // embedded backend, not a missing chart.
                            <OverlayCard label="Pool saturation" ws=ws.clone() data=metric_data(series, ws.clone(), |b| b.pool_used_pct) y_format=pct_y_format() value_fmt=pct_value crosshair=crosshair pinned=pinned/>
                            <OverlayCard label="Pool in use" ws=ws.clone() data=metric_data(series, ws, |b| b.pool_active as f64) y_format=count_y_format() value_fmt=count_value crosshair=crosshair pinned=pinned/>
                        </div>
                    }
                }}
            </Show>
        </section>
    }
}

fn ms_value(v: f64) -> String {
    fmt_ms(v.round().max(0.0) as u64)
}

fn count_value(v: f64) -> String {
    format!("{}", v.round().max(0.0) as u64)
}
