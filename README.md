<p align="center">
  <img src="assets/forge-logo.png" alt="Forge" width="360" height="360">
</p>

# forge
### Forge is a Kubernetes-ready control plane for Rust background work — queues, task engines, workers, metrics, and UI, from embedded apps to multi-replica services.

A small family of Rust crates for building production job queues and the UI to run them.

## Screenshots

The `forge-jobs-ui` Mission Control panel, in production. Every tab below
is a route in the panel; charts come from `forge-charts` and update live
as the queue churns. Run yours wherever you mount the consumer-implemented
`QueueIpc` trait — Tauri desktop, plain HTTP, an in-process mock for tests.

### Tabs

**Overview** — workload timeline (enqueued / retried / completed / failed
buckets), processing-time and end-to-end latency percentiles, status-counts
strip, plus the live worker processes underneath.

![Overview tab](docs/screenshots/overview_tab.png)

**Jobs** — filterable job list with inline payload + last-error inspector.
Filter by queue, status, kind, or substring across the payload.

![Jobs tab](docs/screenshots/jobs_tab.png)

**Scheduled** — future-dated work (throttle backoffs, `with_run_at`
deferrals). Same table shape as Jobs but ordered by `scheduled_at`.

![Scheduled tab](docs/screenshots/scheduled_tab.png)

**Retries** — jobs that failed once and are waiting on their next
attempt. Useful for spotting clusters of correlated failures.

![Retries tab](docs/screenshots/retries_tab.png)

**Dead** — dead-letter inspector. Jobs past `max_attempts` or routed
straight to Dead by a handler (`JobOutcome::Dead`). Read the error
chain that landed them here; re-enqueue or drop one at a time.

![Dead tab](docs/screenshots/dead_tab.png)

**Cron** — per-schedule status. Cron expression, next/last fire, the
job kind it enqueues, enabled / disabled toggle. Lease-elected so only
one replica fires each tick.

![Cron tab](docs/screenshots/cron_tab.png)

**Queues** — per-queue knobs. Worker count, retention windows, backoff
curve (`backoff_enabled` / `base_seconds` / `max_seconds`). Edits take
effect on the next tick — no worker restart.

![Queues tab](docs/screenshots/queues_tab.png)

**Workers** — worker-centric health, one card per live process. Shows each
worker's name (`{prefix}-worker-{version}-{id}` from `FORGE_WORKER_PREFIX`,
else its host id), the queues it
declared responsibility for, the rebalancer-assigned slots per queue, its
live / in-flight worker counts, and a heartbeat-health dot. A red banner
flags any configured queue that no live worker is consuming.

### Detail panels

**Live processes** — per-process strip on the Overview tab. Each worker
shows its current job + last heartbeat. The reaper revives jobs whose
worker stops heartbeating within `HEARTBEAT_INTERVAL`.

![Live processes](docs/screenshots/live_processes.png)

**Resources** — this-process CPU + memory + disk I/O + disk space.
Sampled every `METRICS_TICK` and aggregated into per-minute buckets
by the metrics roller (ADR 0009).

![Resources](docs/screenshots/resource_container.png)

**DB health** — storage backend visibility: read/write latency
percentiles, ops-per-minute throughput, connection pool saturation.
Same shape on SQLite and Postgres.

![DB health](docs/screenshots/db_metrics.png)

**Per-queue metrics** — per-queue latency + throughput on a configurable
time range (5m / 30m / 1h / 3h / 6h / 24h / 7d, with drag-to-zoom).
Mini chart per queue expands to the same `AreaChart` the overview uses.

![Per-queue metrics](docs/screenshots/queue_metrics.png)

## Crates

| Crate | crates.io | docs.rs | Description |
|---|---|---|---|
| [`forge-jobs`](crates/forge-jobs/) | [![crates.io](https://img.shields.io/crates/v/forge-jobs.svg)](https://crates.io/crates/forge-jobs) | [![docs.rs](https://img.shields.io/docsrs/forge-jobs)](https://docs.rs/forge-jobs) | Sidekiq-style queue with embedded SQLite + pluggable Postgres. Per-queue workers, cron, cluster-wide rate-limit budget, cancellation that survives across replicas. |
| [`forge-jobs-api`](crates/forge-jobs-api/) | [![crates.io](https://img.shields.io/crates/v/forge-jobs-api.svg)](https://crates.io/crates/forge-jobs-api) | [![docs.rs](https://img.shields.io/docsrs/forge-jobs-api)](https://docs.rs/forge-jobs-api) | HTTP transport for `forge-jobs` (Axum routes + JSON DTOs). Drop-in for a deployed multi-replica service. |
| [`forge-jobs-ui`](crates/forge-jobs-ui/) | [![crates.io](https://img.shields.io/crates/v/forge-jobs-ui.svg)](https://crates.io/crates/forge-jobs-ui) | [![docs.rs](https://img.shields.io/docsrs/forge-jobs-ui)](https://docs.rs/forge-jobs-ui) | Reusable Leptos panel for the queue — overview, timeline, per-queue charts, cron, scheduled jobs, dead-letter inspector. Host-agnostic via a `QueueIpc` trait. |
| [`forge-relay`](crates/forge-relay/) | [![crates.io](https://img.shields.io/crates/v/forge-relay.svg)](https://crates.io/crates/forge-relay) | [![docs.rs](https://img.shields.io/docsrs/forge-relay)](https://docs.rs/forge-relay) | Durable public HTTP queue server on `forge-jobs`: verifies each request, answers `200` only once it is committed to Postgres, and forwards it to one fixed destination until it is accepted. A binary: `cargo install forge-relay`. |
| [`forge-charts`](crates/forge-charts/) | [![crates.io](https://img.shields.io/crates/v/forge-charts.svg)](https://crates.io/crates/forge-charts) | [![docs.rs](https://img.shields.io/docsrs/forge-charts)](https://docs.rs/forge-charts) | Pure-Rust + SVG interactive charts for Leptos CSR. No JS, no canvas, no Tailwind. Used by `forge-jobs-ui` but independent. |


### npm packages — the Vue side

The panel exists on two stacks. Same maths, same class names, same stylesheet; a
project picks the one its frontend already speaks and gets the same picture.

| Package | Description |
|---|---|
| [`@dandush03/charts-vue`](packages/forge-charts-vue/) | The Vue 3 port of `forge-charts`. Pure SVG, no charting library. `AreaChart` with legend, crosshair, shared hover and pin, drag-to-zoom, and a tooltip slot. |
| [`@dandush03/jobs-vue`](packages/forge-jobs-vue/) | The Vue 3 port of `forge-jobs-ui` — all eight tabs — plus a typed client for every route `forge-jobs-api` serves, generated from the Rust that defines it. |

```ts
import { createQueueClient, httpTransport, provideQueuePanel, QueuePanel } from '@dandush03/jobs-vue'
import '@dandush03/jobs-vue/panel.css'
import '@dandush03/charts-vue/charts.css'

provideQueuePanel(app, createQueueClient(httpTransport('/api/jobs')))
// then render <QueuePanel /> wherever the panel should live
```

The TypeScript DTOs are **generated from the Rust**, not hand-written:
`./scripts/generate-ts.sh` regenerates them and `--check` fails on drift, so a
renamed field cannot reach a Vue app as a silent `undefined`. Each stylesheet is one
file shipped by both stacks, and a test asserts the two copies are byte-identical.

Before it draws anything the panel asks the server `GET /capabilities`: a
server mounted read-only, or one that withholds payloads, gets a panel with no
mutating control and a "payload hidden" inspector, and a server without the
route gets the full panel as before. Several regions — each its own database
and API — go behind a `RegionSwitcher`, which remounts the panel per region.

To look at any of it: `pnpm preview` and open <http://127.0.0.1:5180/forge/>. The
gallery runs the whole panel over an in-memory queue, so every tab is live with no
backend at all — and it is what the Playwright suite drives.

## Design goals

- **Local-first, then deployable.** The same code path runs single-process on
  embedded SQLite (a desktop app, a CLI) or multi-replica on Postgres (a
  cluster). Backend traits live in `forge-jobs::storage`; pick the impl
  that fits.
- **Correctness over flash.** Every claim is atomic
  (`SELECT … FOR UPDATE SKIP LOCKED` on Postgres, single-writer pool on
  SQLite), cron schedules are lease-elected (one replica fires per tick),
  rate-limit buckets serialize across pods.
- **Cooperative cancellation.** `QueueHandle::request_cancel(&JobId)` stops
  a running job in-process; cross-replica cancels flow through a DB flag
  the worker's heartbeat observes within `HEARTBEAT_INTERVAL`. User-cancel
  routes straight to `Dead` — no retry-budget waste.
- **Per-queue exponential backoff with a clean toggle.** `Failed` and
  `Throttled` both honor the same per-queue `backoff_enabled` /
  `base_seconds` / `max_seconds`. No hardcoded constants.

## Quick start

`forge-jobs` is the core. A minimal consumer:

```rust,ignore
use std::sync::Arc;
use forge_jobs::storage::{DatabaseConfig, PathsError, QueuePaths};
use forge_jobs::{
    DefaultRouter, EnqueueRequest, HandlerRegistry, NoopEcho, QueueRuntime,
};

// Implement QueuePaths for your project's paths layer — env vars,
// `directories`, a hardcoded prod path, a tempdir for tests, etc.
#[derive(Debug)]
struct EnvPaths;
impl QueuePaths for EnvPaths {
    fn config_dir(&self) -> Result<std::path::PathBuf, PathsError> {
        Ok("./jobs/config".into())
    }
    fn data_dir(&self) -> Result<std::path::PathBuf, PathsError> {
        Ok("./jobs/data".into())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = EnvPaths;
    let storage = DatabaseConfig::load(&paths)?.open_storage(&paths).await?;
    let mut handlers = HandlerRegistry::new();
    handlers.register(NoopEcho);
    // Declare which queues THIS worker consumes — required. A worker
    // started with none fails at `start()`. Read them from the
    // environment in a real host: `.with_queues(forge_jobs::queues_from_env())`.
    let runtime = QueueRuntime::new(storage, handlers, Arc::new(DefaultRouter))
        .with_queues(["default".to_owned()]);
    runtime.ensure_queue("default", 2).await?;
    let handle = runtime.start().await?;
    // ... handle.shutdown_graceful(timeout) at exit
    Ok(())
}
```

See [`crates/forge-jobs/examples/minimal.rs`](crates/forge-jobs/examples/minimal.rs) for the runnable version and each crate's README for more detail.

### Opt-in APIs for high-volume queues (0.4)

Each of these is off unless a consumer asks for it; a queue that registers
nothing behaves as before.

- **`QueuePolicy`**, registered per queue with
  `QueueRuntime::with_queue_policy`: `delete_on_success()` deletes a job the
  moment its handler succeeds (no `done` row, no timeline: such a queue is
  charted from per-minute aggregate counts and latency instead, latency only
  from at least five jobs per process and minute), and `never_dead()` never
  dead-letters or expires a job that has not succeeded.
- **`JobOutcome::Retry { after, reason }`**: retry this one job no sooner
  than `after` (an upstream `Retry-After`), without cooling down the rest of
  the queue.
- **Batched claims**, `QueueRuntime::with_claim_batch(queue, n)`: one worker
  per process claims, heartbeats and (on a `delete_on_success` queue) deletes
  up to `n` jobs per statement.
- **Deferred wakes**, `PostgresStorage::defer_wakes()`: inserts commit
  without `NOTIFY` and the wake follows in its own statement, so producers
  committing from many connections share WAL flushes.

Details in the [`forge-jobs` README](crates/forge-jobs/README.md) and on
[docs.rs](https://docs.rs/forge-jobs). [`forge-relay`](#forge-relay) is built
on all four.

## Architecture

```
                          ┌──────────────┐
            (your app) ──▶│ QueueRuntime │ ──▶ N worker tasks
                          └──────┬───────┘     + reaper + cleanup
                                 │              + cron + metrics
              ┌──────────────────┼──────────────────┐
              ▼                  ▼                  ▼
          ┌─────────┐    ┌──────────────┐   ┌──────────────────┐
          │JobQueue │    │ QueueConfig  │   │ RateLimitStorage │
          │         │    │              │   │                  │   …+ ProcessRegistry
          │         │    │              │   │                  │     CronStorage
          └─────────┘    └──────────────┘   └──────────────────┘
                   \           |           /
                    \          |          /
                     ▼         ▼         ▼
                     ┌──────────────────────┐
                     │   SqliteStorage  /   │
                     │   PostgresStorage    │
                     └──────────────────────┘

                          ┌────────────┐
            (your IPC) ──▶│  QueueIpc  │ (forge-jobs-ui consumer trait)
                          └─────┬──────┘
                                ▼
                          ┌──────────────┐
                          │forge-jobs-ui │  Leptos panel
                          └──────┬───────┘  ─ overview / timeline / cron / …
                                 ▼
                          ┌──────────────┐
                          │ forge-charts │  AreaChart + tooltip + zoom + theming
                          └──────────────┘
```

The storage layer is *six* traits (queue, processes, config, cron, rate-limit,
paths) and one bundle struct. Swap the backend by swapping trait impls —
nothing in the runtime moves.

## Status

`forge-jobs` `0.4`, `forge-relay` `0.1` — internal API mostly stable, a few naming + restructure passes still
likely before `1.0`. Pin a specific version if you want byte-for-byte
reproducibility during this window.

## Choosing crates

- **Just need a queue?** `forge-jobs`. Works as a library with no other
  forge-* deps.
- **Building a multi-replica service?** `forge-jobs` + `forge-jobs-api`.
  The HTTP transport lets ops poke the queue without an in-process
  binding.
- **Building a desktop app or admin panel?** `forge-jobs` +
  `forge-jobs-ui`. The UI handles overview / timeline / cron / scheduled
  / dead-letter screens. You implement the `QueueIpc` trait once for your
  host (Tauri, plain HTTP, etc.).
- **Need a durable public endpoint in front of a service?** `forge-relay`,
  a ready-made binary on `forge-jobs` + Postgres: it verifies, stores and
  forwards requests until the service accepts them.
- **Just want the chart library?** `forge-charts` is independent. No
  jobs/queue dependency.

There are **two independent choices** to make, and neither constrains the other:

|  | Options | How you pick |
|---|---|---|
| **Storage** | SQLite (default) or Postgres | Cargo features on `forge-jobs`: `sqlite` is on by default; turn it off and enable `postgres` for a multi-replica deployment. Both can be on. |
| **UI stack** | Leptos or Vue | A crate (`forge-jobs-ui`, `forge-charts`) or an npm package (`@dandush03/jobs-vue`, `@dandush03/charts-vue`). Both ship the same eight tabs against the same stylesheet; nothing in the queue or the HTTP API knows which you chose. |

A Rust-only desktop app takes SQLite + Leptos. A clustered service behind an
existing Vue console takes Postgres + `@dandush03/charts-vue` over
`forge-jobs-api`. Every other combination works too.

## How it compares

A like-for-like benchmark against Sidekiq (Ruby/Redis) and solid_queue
(Rails/Postgres), all on one internal Docker network, 8-way concurrency,
no-op jobs. Full method + caveats in [docs/benchmarks.md](docs/benchmarks.md);
treat these as *relative* (single machine, default tuning).

| | Pickup p50 | End-to-end p50 | Throughput | Worker RSS |
|---|---|---|---|---|
| **Sidekiq** (Redis) | 0.47 ms | 0.71 ms | ~7.5–15k/s | 49 MiB |
| **forge-jobs** (Postgres) | 1.4 ms | 2.0 ms | ~2,000/s | **13 MiB** |
| **solid_queue** (Postgres) | 62.7 ms | 65.2 ms | ~200/s | 238 MiB |

Reading it honestly:

- **vs solid_queue** (the closest peer — both durable Postgres): forge is
  **~45× lower pickup latency** (push via `LISTEN/NOTIFY` vs polling),
  ~30× lower end-to-end, and ~10× higher throughput.
- **vs Sidekiq:** Redis/in-memory is faster — that's physics. forge's trade
  is *durable, transactional-with-your-data* jobs at push-driven
  single-digit-ms latency far closer to Redis than to a polling DB queue.
- **Worker footprint:** the Rust worker is **13 MiB** RSS — ~4× leaner than
  Sidekiq's Ruby worker, ~18× leaner than solid_queue's Rails worker.
  (Per-job CPU is comparable across all three — the measurable
  compiled-language win here is memory, not CPU.)

## Features

`forge-jobs` ships both backends and lets a consumer take only the one it runs.

| Feature | Default | What it does |
|---|---|---|
| `sqlite` | ✅ | The embedded backend. Off, `libsqlite3-sys` leaves the dependency tree — that crate builds C, so a Postgres-only service stops building it (`aws-lc-rs` still needs a C compiler). |
| `postgres` | — | The pluggable backend, for a cluster-shared queue. |
| `tls-rustls-aws-lc-rs` | ✅ | sqlx over rustls with the aws-lc-rs backend. |
| `tls-rustls-ring` | — | sqlx over rustls with ring instead. |

**Pick exactly one TLS feature.** sqlx's TLS features are additive across the
dependency graph, so enabling both links two crypto backends into one binary. A
service already on ring turns the defaults off:

```toml
forge-jobs = { version = "0.4.0", default-features = false, features = ["postgres", "tls-rustls-ring"] }
```

The default was `tls-rustls-ring` until 0.4.

**Post-quantum TLS.** With `aws-lc-rs` and a current `rustls` (0.23.49 is
tested), connections offer the hybrid X25519MLKEM768 key exchange first and fall
back to a classical one. `ring` does not support it, and wins if both features
are on. Postgres does not accept it until you allow it, which needs Postgres 18
or newer built with OpenSSL 3.5 or newer:

```
ssl_groups = 'X25519MLKEM768:X25519:prime256v1'
```

Coming from 0.3.x? See [Upgrading to 0.4](docs/upgrading-to-0.4.md): no database
migration, but a newer Rust and `sqlx`.

## Running on Postgres at scale

The embedded SQLite defaults are tuned for the single-process /
desktop case. Before pointing a multi-replica cluster or a
high-throughput workload at the Postgres backend, read
[docs/operating-at-scale.md](docs/operating-at-scale.md) — it covers the
backend-choice threshold, the vacuum/bloat tuning (and how to apply
`fillfactor` to an already-populated table), connection-pool sizing, the
single-coordinator background-work ceiling, and rate-limit-scope
contention.

### Per-worker queue affinity — many workers, one pane of glass

Point every worker at the **same database** and give each its own
responsibility. Workers can be entirely **different binaries** — `tom` is
your image-processing service, `jerry` is your email service — and they
still show up in a single **unified Mission Control**, because the database
is the source of truth and the UI/API read the whole cluster from it.

```
   FORGE_QUEUES=images          FORGE_QUEUES=email
   FORGE_WORKER_PREFIX=image    FORGE_WORKER_PREFIX=email
   ┌──────────────────┐         ┌──────────────────┐
   │ image-worker-…   │         │ email-worker-…   │      ┌─────────────────┐
   │ (image binary)   │         │ (email binary)   │      │ Mission Control │
   │ handlers: image_*│         │ handlers: email_*│      │  Workers / Jobs │
   └────────┬─────────┘         └────────┬─────────┘      │  Overview / Cron│
            │                            │                └────────┬────────┘
            └──────────────┬─────────────┴─────────── reads ───────┘
                           ▼
                  ┌──────────────────┐
                  │  shared Postgres │   ← single source of truth
                  └──────────────────┘
```

A worker declares the queues it consumes via `FORGE_QUEUES=images` (or
`.with_queues([...])`). The cluster honors it end-to-end — a worker only
spawns supervisors for its queues, and the coordinator's rebalancer splits
each queue's `max_workers` across only the workers that declared it. Give
workers a `FORGE_WORKER_PREFIX` (composed into `{prefix}-worker-{version}-{id}`,
k8s-style, so replicas sharing a prefix stay distinct) and watch their
health on the **Workers** tab; a queue no live worker declared is flagged
as **unassigned**.

**The one rule:** a worker can only run a job kind it registered a handler
for, so its `FORGE_QUEUES` must line up with the handlers compiled into that
binary — route `image_*` jobs to the `images` queue, and only the image
worker declares `images`. Declaring queues is required: a worker started
without any fails fast rather than silently draining every queue.

## forge-relay

[`forge-relay`](crates/forge-relay/) is a **durable public HTTP queue
server** built on `forge-jobs` and Postgres. It serves a list of configured
routes; each route is one public path with its own verifier, its own queue
and one destination fixed at startup.

- **Verify**: every request is authenticated by the route's verifier
  (`hmac_sha256` of the exact body, `bearer`, or an explicit opt-in `none`),
  in constant time. Refused requests get `403` and are never stored.
- **Durable 200**: a request is answered `200` only after its exact bytes
  and the headers the route keeps are committed to Postgres. If the commit
  fails or times out it gets `503`, so the sender retries.
- **Forward until accepted**: workers POST the stored bytes to the route's
  destination until it answers `2xx`, with backoff, `Retry-After` and no
  attempt limit. Nothing undelivered is dropped or dead-lettered.
- **At-least-once**: a crash or a sender's retry can deliver the same bytes
  twice, so every destination must tolerate duplicates. There is no
  ordering.
- **No message history**: a delivered request is deleted, with its headers
  and error history. It is not a broker, has no consumers or replay, and
  never parses or rewrites what it carries.

```sh
cargo install forge-relay --locked
FORGE_RELAY_CONFIG=./relay.toml forge-relay
```

A complete configuration file, global keys first (every value shown is the
default unless marked otherwise):

```toml
# ── global ──────────────────────────────────────────────────────────────
listen = "0.0.0.0:8080"               # public listener: routes, /livez, /readyz
                                      # (FORGE_RELAY_LISTEN overrides)
database_url_env = "RELAY_DATABASE_URL"  # names the variable holding this
                                      # region's Postgres URL (required, no
                                      # default; FORGE_RELAY_DATABASE_URL wins)
ingress_max_connections = 8           # ingress pool; most ingress batches in flight
delivery_max_connections = 8          # delivery pool: claims, heartbeats, deletes (≥ 2)
delivery_claim_batch = 32             # most jobs one claim takes (1–64)
ingress_batch_window_ms = 0           # 0 = write what is waiting at once (≤ 1000)
ingress_batch_max_requests = 128      # most requests per ingress commit (1–10000)
ingress_batch_max_bytes = 4194304     # most body bytes per ingress commit
enqueue_timeout_secs = 5              # answer 503 if the batch has not committed by then
readiness_timeout_secs = 2            # deadline of the /readyz write probe
shutdown_timeout_secs = 30            # how long shutdown waits for in-flight deliveries
ops_listen = "10.0.0.5:9090"          # optional, private network only: GET /metrics
                                      # (not a default; unset = no ops listener)
ops_token_env = "RELAY_OPS_TOKEN"     # bearer token for /metrics, ≥ 16 chars
                                      # (required with ops_listen)

# ── a route verified by HMAC-SHA256 of the body ────────────────────────
[[route]]
name = "orders"                       # also the queue name and the metrics label
path = "/in/orders"                   # POST = ingress; GET = the optional challenge
destination_url = "https://app.internal/hooks/orders"  # the one forwarding target
forward_host = "app.example.com"      # Host sent to the destination
                                      # (default: the destination's own host)
forward_headers = ["content-type", "x-signature"]      # stored and forwarded, in order
max_body_bytes = 1048576              # larger bodies get 413
concurrency = 32                      # delivery slots for the whole region (1–64;
                                      # default 2)
connect_timeout_secs = 5
request_timeout_secs = 20
retry = { base_secs = 5, max_secs = 300, client_error_secs = 900 }
verifier = { kind = "hmac_sha256", header = "x-signature", prefix = "sha256=", encoding = "hex", secret_env = "ORDERS_SECRET" }
# Optional GET handshake: echo `echo_param` when `require` holds and
# `token_param` equals the token.
challenge = { kind = "query_echo", require = { "mode" = "subscribe" }, token_param = "token", token_env = "ORDERS_HANDSHAKE_TOKEN", echo_param = "echo" }

# ── a route verified by a bearer token ─────────────────────────────────
[[route]]
name = "billing"
path = "/in/billing"
destination_url = "https://app.internal/hooks/billing"
forward_headers = ["content-type"]    # a bearer route never forwards `authorization`
verifier = { kind = "bearer", secret_env = "BILLING_TOKEN" }
```

The file never holds a secret: each `*_env` key names the environment
variable that carries it, and unknown keys (a literal secret included) are
refused at startup. Only `FORGE_RELAY_LISTEN`, `FORGE_RELAY_DATABASE_URL`,
`FORGE_RELAY_OPS_LISTEN` and `FORGE_RELAY_OPS_TOKEN` override the file.

**Watching a relay from the panel.** An optional `[management]` section
mounts the `forge-jobs-api` routes under a prefix (`/forge` by default) on
the ops listener, never on the public one, behind a token of their own that
must differ from the `/metrics` token, on a small pool of their own. It is
read-only and hides payloads by default, so the panel can show depth, age,
attempts and errors without ever offering a Delete button or a stored body.
The panel asks `GET /capabilities` what the server allows and hides what it
does not; a relay queue shows its policy badges (deletes on delivery, never
dead), retries counted without a limit, and its worker count and backoff
marked as set by forge-relay at start. Each region is its own database, so
point one panel per region at it and switch with the region switcher (both
stacks ship one); cross-region views belong in Prometheus and Grafana, for
which the crate ships an example scrape config and a dashboard. Details are
in the crate README's [Monitoring](crates/forge-relay/README.md#monitoring)
section.

| path | measured (one instance, route `concurrency = 32`) |
|---|---|
| ingress only, 1 KiB, 64 clients | ~19,000–21,000 req/s, p99 ~4–9 ms |
| ingress only, 1 KiB, 16 clients | ~6,800 req/s |
| ingress only, 64 KiB bodies | ~2,700 req/s |
| ingress at quiet load, p50 / p99 | ~1.6 / 2.1 ms |
| drain only | ~9,000–15,500 msg/s |
| combined, backlog flat over 60 s | 8,000 req/s held in every run; 10,000 held too, but a backlog formed there holds level instead of draining |
| **planning figure** | **8,000 msg/s per instance at `concurrency = 32`** |
| resources at 8,000–10,000 msg/s | relay ~0.85–1.2 cores, ~21–25 MB; Postgres ~0.9–1.3 cores, ~270–290 MB |

These are **laptop numbers, not a production capacity claim**: an Apple M5
Max laptop, Postgres 16 in a colima VM (14 vCPU), `fsync` and
`synchronous_commit` on, 1 KiB bodies unless stated, one relay instance, a
destination that answers instantly, and a host under other load (load
average 7–13). A rule of thumb is ~0.11 relay cores and ~0.11 Postgres cores
per 1,000 msg/s. The full reference (response contract, retries, metrics,
multi-region deployment, sizing and tuning) is in the
[crate README](crates/forge-relay/README.md); method and every table are in
[docs/benchmarks.md](docs/benchmarks.md#forge-relay).

## Repository layout

```
forge/
├── Cargo.toml              workspace
├── README.md               (this file)
├── LICENSE-MIT
├── LICENSE-APACHE
├── crates/
│   ├── forge-jobs/         the queue
│   ├── forge-jobs-api/     Axum HTTP transport
│   ├── forge-relay/        durable public HTTP queue server
│   ├── forge-jobs-ui/      Leptos panel
│   └── forge-charts/       SVG charts
├── packages/
│   ├── forge-charts-vue/   the charts, for Vue 3
│   ├── forge-jobs-vue/     generated API client, for Vue 3
│   └── preview/            component gallery (not published)
├── e2e/                    Playwright, driven against the gallery
└── scripts/
    └── generate-ts.sh      regenerates the TS contract from the Rust
```

## Contributing

Bug reports and PRs welcome. Each crate carries its own quality bar in
its `Cargo.toml` `[lints]` (inherits from the workspace's
`workspace.lints` — `clippy::pedantic + nursery`, `unsafe_code = "deny"`,
`unwrap_used = "deny"`).

Because those groups are denied, the lint toolchain is pinned in
`rust-toolchain.toml` and rustup will install it for you on the first cargo
command — so `cargo clippy` says here exactly what it says in CI, and a new
stable release lands as a deliberate bump rather than a red main. It is not the
MSRV; consumers still only need the `rust-version` each crate declares.

Before opening a PR:

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p forge-jobs --features postgres --all-targets -- -D warnings
cargo test --workspace
# Both backends build on their own — the combination a consumer of one of them gets:
cargo check -p forge-jobs --no-default-features --features postgres,tls-rustls-aws-lc-rs
cargo check -p forge-jobs --no-default-features --features postgres,tls-rustls-ring
```

The frontend crates (`forge-jobs-ui`, `forge-charts`) are WASM-only;
their clippy invocation needs `--target wasm32-unknown-unknown`.

## License

Dual-licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in this project by you, as defined in the Apache-2.0
license, shall be dual-licensed as above, without any additional terms or
conditions.

## Acknowledgments

Built and battle-tested inside [`tech-admin`](https://github.com/dandush03/tech-admin) — a Tauri cockpit for a 3K-person engineering org. The
queue carried ~19K activities + ~2K tickets across Slack and GitHub for
months before being broken out.
