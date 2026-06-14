# Worker-metrics & worker-identity correctness review

- **Reviewed:** the per-worker metrics path and worker-identity labelling
  introduced/changed in the working tree on top of `b4a61e2` — the
  metrics-roller lease-gate fix, per-pod resource/DB-health emission, the
  `host_id → worker_name` join in the series handlers, the
  `{prefix}-worker-{version}-{id}` naming, and the Resources/DB-health
  per-worker overlay UI.
- **Date:** 2026-06-14.
- **Scope:** correctness, concurrency, failover, cross-replica + SQLite⇄
  Postgres parity, and display-truthfulness of the worker metrics. Leak/
  exposure lens applied to the new label/DTO/UI surface.
- **Out of scope:** style/lint/formatting — `fmt`, `clippy -D warnings`
  (workspace + wasm), and `cargo doc -D warnings` are already clean.
- **Severity target:** a multi-replica Postgres deployment sharing one
  queue (and a multi-process SQLite dev setup). The default build is
  single-process SQLite = one worker, where **none of these findings
  fire** — they are all multi-worker-only.

## Architecture orientation

- **Metrics rollup.** `forge-jobs::runtime::metrics::metrics_loop` runs on
  **every** pod each minute. It now writes two row classes to
  `metric_bucket` (PK `(queue, metric, bucket_start)`):
  - **Per-pod gauges + DB-health** (`gauge_rows`, `db_health_rows`) keyed
    with the pod's `host_id` in the `queue` column — written by every pod,
    *before* the cron-lease gate. This is the fix for the original
    "only one worker shows up" bug (previously these sat behind the lease,
    so only the leader emitted its own sample).
  - **Queue-level rollup** (`metrics_roll_once`: enqueued/completed/failed
    counts + `proc_ms`/`total_ms` percentiles) keyed by **queue name**,
    scanned from the shared jobs/event tables — still **leader-only**
    behind `try_cron_lease`, so the cluster scans once per tick.
- **Identity.** Each pod mints a unique `host_id` (ULID) at boot. The
  monitoring label is `compose_worker_name(prefix, version, id)` →
  `{prefix}-worker-{version}-{id}`, where `id` is `FORGE_WORKER_ID` (e.g. a
  k8s pod id) or, unset, `autogen_short_id(host_id)` — 4 hex hashed from
  the ULID. The label lands in `pod.worker_name` via `pod_heartbeat`.
- **Series read path.** `forge-jobs-api::handlers::queue_resource_series` /
  `queue_db_series` call `metric_buckets(None, …)` (all `host_id`s in the
  window), aggregate per host, then enrich each series' `name` by joining
  `host_id → worker_name` from `live_worker_names` (live `pod` rows).
- **UI.** `forge-jobs-ui::resources` / `db_health` derive a sorted worker
  roster from the returned series and overlay one line per worker via the
  shared `overlay::merge_overlay` + `overlay_card`.
- **DB-health gauges split.** `db_health_snapshot` returns a mix:
  per-process (`db_read_ms`, `db_write_ms`, `db_pool_active/idle/max`) and
  **server/file-wide** (`db_size_bytes`; SQLite also `db_wal_bytes`).

## HIGH

None. The change set is additive metrics + display; no path executes,
loses, or fails to cancel a job, and the cluster-wide rate budget is
untouched.

## MEDIUM

### M1 — Resource/DB overlay renders phantom series for restarted/dead pods

- **Where:** `forge-jobs-api::handlers::queue_resource_series` /
  `queue_db_series` (`metric_buckets(None, …)` returns every `host_id` in
  the window) → `forge-jobs-ui::resources::ResourcesPanel` /
  `db_health::DbHealthPanel` (the `workers` `Memo` builds a line for
  *every* host in the returned series).
- **Why it matters:** `host_id` is minted fresh per process boot, so a
  worker that restarts N times inside the chart window (default 1 h)
  leaves N distinct `host_id` series in the rollup. The overlay now draws
  all of them — the live one labelled, the dead ones as bare `host_id`
  ULIDs (no live pod → no name). A flapping/redeploying worker turns the
  chart into a thicket of dead lines. This is a **regression** from the
  pre-overlay UI, whose `.last()` pick existed *specifically* to show only
  the newest ULID per restart (see the old comment in `resources.rs`/
  `db_health.rs`). Common path: any rolling deploy or crash-loop in the
  last hour.
- **Fix:** filter the aggregated series to live `host_id`s before
  returning — reuse the live-pods set already fetched for the name join
  (`live_worker_names`). Drop series whose host isn't currently live (or,
  if trailing data for a just-died worker is wanted, keep it but mark it
  stale in the DTO so the UI can de-emphasize rather than colour it as a
  peer). Filtering in the handler keeps the UI dumb and fixes both panels
  at once.

### M2 — Server-wide DB gauges emitted once per pod → N identical lines

- **Where:** `forge-jobs::runtime::metrics::metrics_loop` →
  `db_health_rows(&host_id, …)` (runs on every pod after the lease-gate
  fix); the server/file-wide gauges come from
  `storage::{sqlite,postgres}::db_health_snapshot` —
  `metric::DB_SIZE_BYTES` (both) and `metric::DB_WAL_BYTES` (SQLite).
- **Why it matters:** DB size and WAL bytes are a property of the *shared
  database/file*, not of a worker. Before the lease-gate fix only the
  leader emitted them → one series. Now every pod emits them under its own
  `host_id`, so a 3-worker cluster draws three identical overlaid
  "DB size" lines and the per-worker framing implies each worker has its
  own database — false. (The per-process gauges in the same snapshot —
  `db_pool_*`, `db_read_ms`, `db_write_ms` — are correctly per-pod; only
  the size/WAL subset is shared.) Not a lost/double job, so MEDIUM, and
  multi-worker-only.
- **Fix:** split `db_health_rows` by ownership. Emit the per-pod subset
  (read/write latency + pool gauges) on every pod as today, but emit the
  server-wide subset (`DB_SIZE_BYTES`, `DB_WAL_BYTES`) **only inside the
  lease block** (leader-only), so the shared quantity is a single series.
  Alternatively dedupe server-wide metrics in `aggregate_db_health`, but
  emitting-once at the source is cleaner and cheaper.

## LOW

### L1 — Autogenerated 4-hex label can collide across workers

- **Where:** `forge-jobs::runtime::autogen_short_id`.
- **Why it matters:** 4 hex = ~65 k values, so two live workers sharing a
  prefix have a ~1/65 536 chance per pair of rendering the same
  `{prefix}-worker-{ver}-{id}` *label*. Their `host_id`s remain distinct,
  so metric series and `pod` rows never collide — the only effect is two
  Workers-tab cards / legend entries with the same text. Documented in the
  fn's own doc comment (the `host_id` is the real key).
- **Fix:** none required. If label uniqueness ever matters, widen to 6 hex
  or fall back to a longer `host_id` slice; not worth it now.

### L2 — Duplicate label when two pods are given the same `FORGE_WORKER_ID`

- **Where:** `forge-jobs::runtime::QueueRuntime::with_worker_id` /
  `worker_id_from_env`.
- **Why it matters:** a deployment misconfig (same `FORGE_WORKER_ID` on two
  pods) produces two identical labels. As with L1 this is display-only —
  `host_id` still keys metrics and heartbeats — but unlike the autogen
  case it's deterministic, not probabilistic.
- **Fix:** none in forge (the id is operator-supplied by contract). If
  desired, the k8s manifest should source it from the pod's own
  `metadata.name`/`status.podIP` via the downward API, which is unique by
  construction.

## Confirmed sound (reviewed, no change needed)

- **Per-pod gauge key isolation.** Per-pod rows use `host_id` (a 26-char
  ULID) in the `queue` column; queue-level rows use the queue name. The
  keyspaces don't overlap in practice, and two pods writing their *own*
  `host_id` rows never contend on the same PK `(queue, metric,
  bucket_start)`. Upserts are idempotent, so a re-tick or leadership change
  can't double-count. (Note: the metric key is the raw `host_id`, **not**
  the composed label or the `FORGE_WORKER_ID` override — so L1/L2 label
  collisions can't corrupt the series.)
- **Lease-gate fix itself.** Moving per-pod gauge + DB-health writes ahead
  of `try_cron_lease`, leaving only `metrics_roll_once` behind it, is
  correct: each pod records its own sample (the bug fix), while the
  shared-table scan stays single-writer. No double-roll, no lost sample.
- **SQLite⇄Postgres parity.** The changes are runtime-level
  (`metrics_loop`) plus storage-trait methods both adapters already
  implement (`upsert_metric_buckets`, `list_live_pods`, `pod_heartbeat`,
  `db_health_snapshot`). No SQL predicate was changed in one adapter only.
  M2's per-pod-emission of server-wide gauges affects both adapters
  identically.
- **Leak / exposure.** The worker label is built from operator-set inputs
  (compile-time prefix, `FORGE_WORKER_VERSION` = git commit / image tag,
  `FORGE_WORKER_ID` = pod id) — none are secrets. It reaches SQL only via
  `pod_heartbeat`'s `.bind(...)`, renders as auto-escaped Leptos text in
  the legend/tooltip, and the chart's CSS class is the fixed `worker-N`
  palette slot, **not** the label — so no injection/XSS surface and no new
  unauthenticated mutation route. The series handlers are read-only.
- **Clock domain.** `live_worker_names` computes its staleness horizon as
  `Utc::now() - WORKER_LIVENESS_SECS`, matching the existing
  `queue_workers` handler. It only gates the name join (a cosmetic label),
  never a timing column, so app↔DB skew here is harmless.

## Suggested fix order

1. **M1** — bites any deploy/restart on the path the product uses now
   (the panel is the headline feature). Filtering to live hosts is a
   small, self-contained handler change and also tidies the dead-ULID
   clutter.
2. **M2** — multi-worker Postgres only; harmless on single-process SQLite.
   Do it alongside M1 since both touch the metrics emit/serve path.
3. **L1 / L2** — no action unless label uniqueness becomes a requirement.

## Fix status

| ID | Status | Commit / note |
|----|--------|---------------|
| M1 | fixed (working tree; commit pending) | `handlers::live_worker_index` now returns every live `host_id → Option<name>`; `restrict_to_live` filters both `queue_resource_series` / `queue_db_series` to live hosts before labelling, so restarted/dead pods no longer draw phantom lines. |
| M2 | fixed (working tree; commit pending) | `metrics_loop` partitions `db_health_snapshot` via `is_process_wide_metric`; per-pod gauges (latency + pool) still written by every pod, shared DB/WAL size written leader-only via `process_wide_rows` under `PROCESS_WIDE_QUEUE` (one cluster series, not N). Unit-tested. |
| L1 | reassessed (no change) | Label collision is display-only; `host_id` is the real key. Widen hex only if label uniqueness is ever required. |
| L2 | reassessed (no change) | Operator-supplied id by contract; source it from the k8s downward API for guaranteed uniqueness. |

> **Note (M2 side-effect):** the shared DB-size/WAL gauges now live under
> `PROCESS_WIDE_QUEUE`, which `aggregate_db_health` skips — so the unused
> `DbHealthBucket.db_size_bytes` / `wal_bytes` DTO fields read 0. Nothing
> renders them today; a future cluster-DB-size chart should read the
> process-wide series directly rather than the per-host bucket.
