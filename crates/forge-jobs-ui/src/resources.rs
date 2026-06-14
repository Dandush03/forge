//! Collapsible "Resources" panel — per-worker CPU/RAM/disk read from the
//! `metric_bucket` rollup (keyed by `host_id`, labeled by the worker's
//! composed name).
//!
//! Lives in its own section (separate from per-queue metrics) because
//! resources are per-process, not per-queue. Every live worker is its own
//! line, overlaid on each chart with a legend keyed by worker name (falls
//! back to `host_id` when a worker set no prefix). On a single-process
//! Tauri app that's one line; against a shared cluster backend it's one
//! per worker. The overlay machinery is shared with the DB-health panel —
//! see [`crate::overlay`].

use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use leptos::leptos_dom::helpers::set_interval_with_handle;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::chart_fmt::{BUCKET_SECS, bytes_y_format, cpu_cores, fmt_bytes, pct_y_format};
use crate::ipc::{IpcCtx, ResourceBucket, ResourceHostSeries};
use crate::overlay::{OverlayBucket, OverlayCard, WorkerMeta, merge_overlay, pct_value};

const WINDOW_SECS: i64 = 60 * 60;
const POLL_MS: u64 = 5_000;

/// Build the per-metric merged-row signal for one chart, picking `pick`
/// out of each [`ResourceBucket`]. The bucket-alignment rule lives in
/// [`merge_overlay`]; this only supplies the resource-typed accessors.
fn metric_data(
    resources: RwSignal<Vec<ResourceHostSeries>>,
    order: Vec<WorkerMeta>,
    pick: fn(&ResourceBucket) -> f64,
) -> Signal<Vec<OverlayBucket>> {
    Signal::derive(move || {
        resources.with(|r| {
            merge_overlay(
                r,
                &order,
                |s: &ResourceHostSeries| s.host.as_str(),
                |s: &ResourceHostSeries| s.buckets.as_slice(),
                |b: &ResourceBucket| b.at,
                pick,
            )
        })
    })
}

#[component]
pub fn ResourcesPanel() -> impl IntoView {
    let expanded = RwSignal::new(false);
    let resources = RwSignal::new(Vec::<ResourceHostSeries>::new());
    let load_err = RwSignal::new(Option::<String>::None);
    // Section-wide crosshair: every chart in this panel shares window +
    // bucket count, so a hovered/pinned index maps to the same instant.
    let crosshair = RwSignal::new(Option::<usize>::None);
    let pinned = RwSignal::new(Option::<usize>::None);
    // The set of workers (host + label), sorted for stable colors. A Memo
    // so the charts only rebuild when the *set* changes — a poll that
    // leaves the roster unchanged just updates the data signals feeding
    // the existing charts.
    let workers = Memo::new(move |_| {
        resources.with(|r| {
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
                match ipc.queue_resource_series(from, to, BUCKET_SECS).await {
                    Ok(rows) => {
                        resources.set(rows);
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
                <h3>"Resources"</h3>
                <span class="queue-metrics-sub">
                    { format!("per worker · CPU normalized to % of {} cores · click to expand", cpu_cores()) }
                </span>
            </header>

            { move || load_err.get().map(|e| view! {
                <div class="queue-panel-err">{ "Resources: " }{ e }</div>
            }) }

            <Show when=move || expanded.get() fallback=|| ()>
                { move || {
                    let ws = workers.get();
                    view! {
                        <div class="queue-perqueue-body queue-section-grid queue-section-grid-3">
                            <OverlayCard label="CPU %" ws=ws.clone() data=metric_data(resources, ws.clone(), |b| b.cpu_pct) y_format=pct_y_format() value_fmt=pct_value crosshair=crosshair pinned=pinned/>
                            <OverlayCard label="Memory (RSS)" ws=ws.clone() data=metric_data(resources, ws.clone(), |b| b.rss_bytes as f64) y_format=bytes_y_format() value_fmt=fmt_bytes crosshair=crosshair pinned=pinned/>
                            <OverlayCard label="Disk read (per min)" ws=ws.clone() data=metric_data(resources, ws.clone(), |b| b.disk_read_bytes as f64) y_format=bytes_y_format() value_fmt=fmt_bytes crosshair=crosshair pinned=pinned/>
                            <OverlayCard label="Disk write (per min)" ws=ws.clone() data=metric_data(resources, ws.clone(), |b| b.disk_write_bytes as f64) y_format=bytes_y_format() value_fmt=fmt_bytes crosshair=crosshair pinned=pinned/>
                            <OverlayCard label="Disk space used" ws=ws.clone() data=metric_data(resources, ws, |b| b.disk_used_pct) y_format=pct_y_format() value_fmt=pct_value crosshair=crosshair pinned=pinned/>
                        </div>
                    }
                }}
            </Show>
        </section>
    }
}
