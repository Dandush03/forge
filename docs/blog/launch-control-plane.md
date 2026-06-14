# Rust Background Workers Deserve a Control Plane

*Introducing Forge: Mission Control for Rust jobs, workers, task engines, metrics, and UI — from embedded apps to Kubernetes.*

---

## Starting background work is easy. Operating it is not.

Every Rust service eventually grows a background job. You have a request that
shouldn't block the response — send the Slack message, sync the GitHub issue,
regenerate the thumbnail — so you reach for the obvious tool:

```rust
tokio::spawn(async move {
    send_slack_message(payload).await;
});
```

That line is correct, fast, and zero-dependency. It is also the start of a
long, quiet slide into problems you won't see until production.

What happens when the process restarts mid-send? The job is gone — `tokio`
tasks live in memory, and memory doesn't survive a deploy. What happens when
Slack returns a 429? You either wrote retry-and-backoff logic yourself or you
dropped the work. What happens when the same job fails forever? It either
loops, or it vanishes. And when someone asks *"is the email queue backed up
right now?"* — you have no answer, because there is no queue, just a pile of
detached futures.

None of this is a Rust problem. It's the same lesson every background-work
system relearns: **starting a job is a language feature; operating a fleet of
them is a systems problem.**

## The production problem nobody scopes up front

The moment those workers move into Kubernetes, the job stops being "run this
function later" and becomes a small distributed system that your on-call
rotation now owns. Concretely, you need:

- **Liveness and readiness** — Kubernetes needs to know when a worker is
  wedged versus merely idle, and when a freshly-started pod is actually ready
  to claim work.
- **Metrics** — queue depth, pickup latency, processing time, throughput —
  exported in a format Prometheus can scrape.
- **Retry visibility** — not just *that* retries happen, but *which* jobs are
  retrying and whether failures are correlated.
- **Dead letters** — a place where permanently-failed work lands, with the
  error chain that put it there, so it can be inspected instead of silently
  dropped.
- **Worker state** — which replicas are alive, what each is working on, which
  queues each one consumes.
- **Queue lag** — is work arriving faster than it drains?
- **Safe shutdown** — when a pod gets a `SIGTERM` during a rolling deploy, the
  job in flight needs to either finish or be handed back cleanly, not be killed
  half-done.

Here's the trap: each of these is individually easy to bolt on, so teams bolt
them on one at a time, reactively, after each one bites. Six months later the
"just spawn a task" line has metastasized into a bespoke, half-documented job
system that only its author understands — and that author has since changed
teams.

## Why "just spawn a task" and "just use a queue" both fall short

There are two common escape hatches, and both solve a real part of the problem
while leaving the operational half open.

**"Just spawn a task"** gives you concurrency and nothing else. No durability,
no retries, no visibility, no shared state across replicas. It's the right
tool for fire-and-forget work whose loss you genuinely don't care about, and
the wrong tool for anything you'd be paged about.

**"Just use a queue"** — Redis, a broker, an in-memory channel — gives you
durability of the *message* and decoupling of producer from consumer. That's a
real and important step. But a queue is a transport, not a control plane. It
tells you a message exists; it doesn't tell you the p95 processing latency of
the `email` queue over the last hour, which worker is stuck, why a job
dead-lettered, or whether the `images` queue has any live consumer at all. You
still build — and operate — all of that yourself.

The gap between "I have a queue" and "I can operate this in production" is
where most of the engineering effort actually goes, and it's the part no
library hands you.

## Forge is a control plane, not just a queue

[Forge](https://github.com/dandush03/forge) is a small family of Rust crates
that treats the operational half as the product, not an afterthought. The
queue is the foundation; the visibility and control on top of it are the point.

It is four crates you can adopt independently:

| Crate | What it is |
|---|---|
| `forge-jobs` | A Sidekiq-style job queue with embedded SQLite and a pluggable Postgres backend. Per-queue workers, cron, retries, backoff, dead letters, cancellation, cluster-wide rate-limit budgets. |
| `forge-jobs-api` | An Axum HTTP transport for operating a deployed queue — including a Prometheus `/metrics` endpoint. |
| `forge-jobs-ui` | A Leptos "Mission Control" panel: queues, workers, cron, retries, scheduled jobs, dead letters, metrics, and live process/resource visibility. |
| `forge-charts` | Pure-Rust + SVG interactive charts for Leptos. No JS, no canvas. Used by the UI but independent. |

The positioning matters: **Forge is Mission Control for Rust background
work** — queues, workers, task engines, metrics, and UI — designed to run the
same code path from an embedded desktop app all the way up to a multi-replica
Kubernetes service.

This is what that looks like in production — the Overview tab: a workload
timeline (enqueued / retried / completed / failed), processing-time and
end-to-end latency percentiles, and the live worker processes underneath, all
updating as the queue churns.

![Forge Mission Control — Overview tab](../screenshots/overview_tab.png)

This isn't a greenfield idea looking for users. Forge was extracted from a real
Tauri desktop cockpit (`tech-admin`) that ran Slack- and GitHub-style
background workloads — on the order of ~19K activities and ~2K tickets — for
months in production before the queue was broken out into its own crates.

## The architecture: one runtime, five paths

The design goal is *local-first, then deployable*: the same runtime and the
same handler bodies run whether you're a single desktop process or a cluster
of pods. You choose your path by swapping a storage backend, not by rewriting
your jobs.

### 1. The embedded SQLite path

For desktop apps, CLIs, and single-process workloads, `forge-jobs` runs
entirely on an embedded SQLite file (WAL mode, single-writer + multi-reader
pools, migrations applied idempotently on open). No external services. The
lease-elected coordinator paths — the bits that prevent multiple replicas from
stepping on each other — become no-ops, because the lone process always wins
the lease.

This is the path that makes Forge usable inside a Tauri app or a CLI: durable,
inspectable background work with nothing to deploy.

### 2. The Postgres multi-replica path

Flip the backend to Postgres (`--features postgres`) and the *same code* now
runs across many replicas. Job claims become atomic via
`SELECT … FOR UPDATE SKIP LOCKED`; enqueues wake workers instantly via
`LISTEN/NOTIFY` instead of polling; cron, retention sweeps, and the metrics
roller gate behind a `cron_leader` lease so N pods don't each redundantly fire
the same tick.

Nothing in your handler code changes between path 1 and path 2. The backend is
a trait implementation; the runtime above it doesn't move.

### 3. The HTTP API path

`forge-jobs-api` mounts an Axum `Router` over the same handler bodies the
in-process binding would call, so the two transports can't drift apart. It
gives ops a stable JSON contract to operate a deployed queue:

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/queue/overview` | All queues' status counts, live workers, retention settings |
| `POST` | `/queue/:name/backoff` | Set a queue's exponential backoff curve |
| `GET` | `/storage/info` | Backend identifier + boot-time facts |
| `GET` | `/metrics` | Prometheus exposition — queue depth, latency percentiles |

> ⚠️ One honest caveat: `router()` ships with **no auth, no rate limiting, no
> CORS** today. Bind it to loopback, or mount it behind your own auth
> middleware. An optional `auth` feature is planned, but right now that's on
> you — and the README says so in bold.

### 4. The Mission Control UI path

`forge-jobs-ui` is a Leptos panel that consumes a small `QueueIpc` trait, so it
doesn't care *how* it talks to the queue — Tauri IPC, plain HTTP, or an
in-process mock for tests. You implement the trait once for your host. The
panel gives you tabs for Overview (workload timeline + latency percentiles),
Jobs (filterable, with a payload/error inspector), Scheduled, Retries, Dead
(the dead-letter inspector with the full error chain), Cron, Queues (live
per-queue knobs), and Workers (one health card per live process).

### 5. The shared metrics path

The thread running through all four crates is that **the database is the source
of truth.** Workers heartbeat into a process registry. The metrics roller
aggregates samples into per-minute buckets. DB health (read/write latency,
pool saturation) is recorded the same way on SQLite and Postgres. Because every
worker reports into the same shared backend, the API and UI can read the state
of the *entire cluster* from one place — not just the pod they happen to be
attached to.

That shared-metrics property is what makes the next part possible.

## The new feature: many workers, many engines, one control plane

Here's the capability we're launching with: **multiple workers, running
different queues, built as entirely different binaries, all reporting into one
shared metrics and control system.**

Point every worker at the **same Postgres database** and give each its own
responsibility. The workers don't have to be replicas of one program. `tom` can
be your image-processing service; `jerry` can be your email service — separate
codebases, separate deploys, separate handler sets — and they still show up in
a *single* Mission Control, because the database is the source of truth and the
UI/API read the whole cluster from it.

A worker declares the queues it consumes via the `FORGE_QUEUES` environment
variable (or `.with_queues([...])` in code). The cluster honors that
end-to-end: a worker only spawns supervisors for the queues it declared, and
the coordinator's rebalancer splits each queue's `max_workers` budget across
*only* the workers that declared it. Name a worker with `FORGE_WORKER_NAME` and
watch its health on the Workers tab. A queue that no live worker has declared
is flagged as **unassigned** — so a missing consumer is a visible red banner,
not a silent backlog.

There's exactly one rule, and it's a healthy one: a worker can only run a job
kind it registered a handler for, so its `FORGE_QUEUES` must line up with the
handlers compiled into that binary. Declaring queues is *required* — a worker
started with none fails fast at `start()` rather than silently draining every
queue on the cluster.

The Workers tab is where this becomes operable: one card per live process,
showing the queues each worker declared, its rebalancer-assigned slots, its
in-flight counts, and a heartbeat-health dot. A queue no live worker is
consuming gets a red banner — a missing consumer is visible, not a silent
backlog.

![Forge Mission Control — Workers tab](../screenshots/live_processes.png)

## A conceptual example: two engines, one metrics layer

Two separate binaries. Same database. Same Mission Control. The only things
that differ are the handlers each one compiles in and the queues each one
declares.

**The image worker (`tom`):**

```rust,ignore
// binary: image-worker   →   FORGE_WORKER_NAME=tom  FORGE_QUEUES=images
use std::sync::Arc;
use forge_jobs::{DefaultRouter, HandlerRegistry, QueueRuntime};
use forge_jobs::storage::{DatabaseConfig, QueuePaths};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = EnvPaths;                       // your QueuePaths impl
    let storage = DatabaseConfig::load(&paths)?  // reads queue_database.toml → Postgres
        .open_storage(&paths)
        .await?;

    let mut handlers = HandlerRegistry::new();
    handlers.register(ResizeImage);             // only image_* handlers live here
    handlers.register(GenerateThumbnail);

    let runtime = QueueRuntime::new(storage, handlers, Arc::new(DefaultRouter))
        .with_queues(forge_jobs::queues_from_env())   // FORGE_QUEUES=images
        .with_worker_name("tom");                     // or FORGE_WORKER_NAME
    runtime.ensure_queue("images", 8).await?;

    let handle = runtime.start().await?;
    // ... handle.shutdown_graceful(timeout) on SIGTERM
    Ok(())
}
```

**The email worker (`jerry`)** is a *different binary* — different repo, even —
but the shape is identical: a different `HandlerRegistry` (`SendEmail`,
`SendDigest`), `FORGE_QUEUES=email`, `FORGE_WORKER_NAME=jerry`, pointed at the
same Postgres.

Neither binary knows the other exists. Yet because both heartbeat into the
shared process registry and roll metrics into the same buckets, one Mission
Control panel — and one `/metrics` scrape — sees both:

```
   FORGE_QUEUES=images          FORGE_QUEUES=email
   FORGE_WORKER_NAME=tom        FORGE_WORKER_NAME=jerry
   ┌──────────────────┐         ┌──────────────────┐
   │ worker: tom      │         │ worker: jerry    │      ┌─────────────────┐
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

Add a third engine tomorrow — a `reports` worker — and it appears in the same
panel the moment it heartbeats. No central registry to update, no service to
reconfigure. The control plane is the database, and everything reads from it.

## The Kubernetes story

This is the environment Forge is built for, and the pieces line up with what a
cluster actually asks of you:

- **Readiness / liveness.** The HTTP transport gives Kubernetes endpoints to
  probe, and workers maintain heartbeats in the process registry — so "is this
  pod healthy" and "is this pod ready to claim work" have real answers. A stale
  heartbeat is observed by the reaper, which revives a stuck job's row for
  another worker to claim.
- **A metrics endpoint.** `GET /metrics` is Prometheus exposition out of the
  box — queue depth and latency percentiles, ready to scrape and alert on. No
  separate exporter to run.
- **Multi-replica workers.** Scale a deployment to N replicas and the Postgres
  backend keeps claims atomic (`FOR UPDATE SKIP LOCKED`) and singleton work
  (cron, sweeps, the metrics roller) lease-elected to exactly one pod per tick.
- **A shared Postgres backend.** Your jobs live in the same transactional
  store as the rest of your data, which means a job can be enqueued in the same
  transaction that writes the row it's about — no dual-write, no lost work
  between commit and publish.
- **Safe shutdown.** On `SIGTERM`, `shutdown_graceful` lets in-flight jobs
  drain within a timeout, and cooperative cancellation tokens let long handlers
  bail at a clean `.await` point instead of being killed mid-write.
- **One pane of glass.** Because every replica and every distinct worker binary
  reports into the same backend, the UI and `/metrics` describe the whole
  cluster — not one lucky pod.

## What Forge is not

Honesty is part of the pitch, so here are the boundaries.

**It is not trying to beat Redis at raw in-memory speed.** That's physics, and
the project's own [benchmarks](https://github.com/dandush03/forge/blob/main/docs/benchmarks.md)
say so plainly: against Sidekiq on Redis, an in-memory queue wins on raw
pickup latency and throughput. Forge's trade is *durable,
transactional-with-your-data* jobs at push-driven (`LISTEN/NOTIFY`)
single-digit-millisecond latency — far closer to Redis than to a polling DB
queue, with a Rust worker footprint measured in low tens of MiB. If your only
goal is maximum jobs-per-second through ephemeral in-memory work, Redis-backed
Sidekiq is the faster tool, and you should use it. (Treat any benchmark,
including ours, as relative: single machine, default tuning, no-op jobs.)

**It is not a fully managed platform.** There's no hosted control plane, no
SaaS dashboard, no autoscaler. You run the Postgres, you deploy the workers,
you mount the UI, you put auth in front of the API. Forge gives you the
building blocks and the visibility; the operating is still yours.

**It is not necessary for tiny one-off scripts.** If you have a single
fire-and-forget task whose loss you genuinely don't care about, `tokio::spawn`
is the right answer and adding a queue is over-engineering. Forge earns its
keep when work is *durable*, *retried*, *operated*, and *watched* — not before.

## Who should try it

Forge is likely a fit if you are:

- A **Rust backend developer** who wants durable, retried, inspectable
  background jobs without hand-rolling the operational layer.
- A **platform engineer** who needs queue metrics, dead letters, and worker
  health visible in one place across services.
- Running **background workers in Kubernetes** and tired of stitching together
  liveness, metrics, and retry visibility per service.
- A **Tauri / desktop app developer** who wants the *same* job system locally
  (on SQLite) that you'd run deployed (on Postgres).
- A team that wants **durable jobs and operational visibility** without
  building all of it from scratch first.

It is also at version `0.3` — the internal API is mostly stable, but a few
naming and restructuring passes are likely before `1.0`. Pin a version if you
need byte-for-byte reproducibility during this window.

## Try it, and tell us where it breaks

Forge is open source, dual-licensed MIT / Apache-2.0.

- **Read the code and the docs:** <https://github.com/dandush03/forge>
- **Start small:** add `forge-jobs` to a single-process app on SQLite — no
  infrastructure required — and feel the embedded path before you reach for
  Postgres.
- **Then go deployed:** flip the backend, mount `forge-jobs-api` behind your
  auth, scrape `/metrics`, and bring up the `forge-jobs-ui` panel.

The feedback that would help most: **if you run Rust background workers in
production or Kubernetes, tell us where Forge's model doesn't fit yours.** The
multi-worker / multi-engine control plane is new, and the most useful bug
reports are the ones that come from a real cluster with real queues backing up
at 3am. Open an issue, open a PR, or just tell us what's missing.

Rust background workers deserve a control plane. This is our attempt at one.
```
