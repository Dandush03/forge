# Many Workers, One Pane of Glass: How Forge Puts Different Engines in One Control Plane

*A companion to ["Rust Background Workers Deserve a Control Plane."](launch-control-plane.md)
This one goes deep on the launch feature: multiple workers, different queues,
and entirely different binaries — all reporting into one shared metrics and
control system.*

---

## The problem with "a service per worker"

Real systems don't have one kind of background work. They have several, and the
several don't belong together. Image processing is CPU-bound and memory-hungry.
Email is I/O-bound and rate-limited by an upstream. Report generation is bursty
and slow. The textbook move is to split them into separate services so they can
scale, deploy, and fail independently — and that's correct.

But splitting has a cost that shows up later, in operations. Now "what's the
state of our background work?" has no single answer. The image service has its
own dashboard, the email service has another, and the report service has a third
(or, more honestly, none). When something backs up at 3am, you don't have a
fleet view — you have a scavenger hunt across services, each of which observes
only itself.

The instinct is to fix this with a central coordinator: a control service every
worker registers with, reports to, and is configured by. That works until the
coordinator becomes the thing you have to keep alive, migrate, and reason about
— a new single point of failure whose job is to know about all the others.

Forge takes a different position: **you don't need a coordinator service,
because you already have one — the database.**

## The database is the control plane

Every worker, regardless of which binary it is, does the same three things
against the shared store:

- it **heartbeats** into a process registry, so the cluster knows it's alive and
  what it's currently working on;
- it **declares the queues it consumes**, so the cluster knows what it's
  responsible for;
- it **rolls metrics** into the same per-minute buckets every other worker uses.

Because all of that lands in one shared backend, anything that can read the
backend can see the *whole cluster*. The HTTP API's `GET /queue/overview`
returns every queue's status counts plus the live workers. The Leptos Mission
Control UI renders one Workers tab with a card per live process. The Prometheus
`GET /metrics` scrape describes the entire fleet, not the one pod that answered
the request.

There is no registration handshake, no service discovery, no coordinator to
deploy. A worker that starts heartbeating *is* registered, by virtue of having
written a row. A worker that stops heartbeating is reaped. The control plane is
a side effect of doing the work.

## Different binaries, same panel

This is the part that surprises people: the workers don't have to be replicas of
one program. They can be entirely different binaries — different repos, even —
with different handler sets and different deploy cadences.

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

`tom` is the image service. `jerry` is the email service. They share nothing in
code — different `HandlerRegistry`, different queues, different deploys. They
share one thing in operations: the database, and therefore the panel. Add a
`reports` worker tomorrow and it appears in the same view the moment it
heartbeats. Nothing central had to be told.

Here's the fleet view it produces — one card per live process, each showing the
queues it declared, its assigned slots, in-flight counts, and a heartbeat dot:

![Forge Mission Control — live worker processes](../screenshots/live_processes.png)

## How a worker declares its lane

A worker declares the queues it consumes via the `FORGE_QUEUES` environment
variable (or `.with_queues([...])` in code, or `queues_from_env()` to read the
env var directly). That declaration is honored end-to-end:

- the worker only spawns supervisors for the queues it declared — it will not
  silently start draining a queue it never asked for;
- the coordinator's **rebalancer** splits each queue's configured `max_workers`
  budget across *only* the workers that declared that queue, so two image
  workers share the `images` budget and the email worker is never counted
  against it.

You name a worker with `FORGE_WORKER_NAME` (it falls back to a host id) and its
health shows up on the Workers tab: the queues it declared, the
rebalancer-assigned slots per queue, its live/in-flight worker counts, and a
heartbeat-health dot.

The conceptual wiring, using only the real API:

```rust,ignore
// image-worker binary  →  FORGE_WORKER_NAME=tom  FORGE_QUEUES=images
let mut handlers = HandlerRegistry::new();
handlers.register(ResizeImage);          // only image_* handlers live here
handlers.register(GenerateThumbnail);

let runtime = QueueRuntime::new(storage, handlers, Arc::new(DefaultRouter))
    .with_queues(forge_jobs::queues_from_env())   // FORGE_QUEUES=images
    .with_worker_name("tom");                      // or FORGE_WORKER_NAME
runtime.ensure_queue("images", 8).await?;
let handle = runtime.start().await?;
```

The `email-worker` binary is the same shape with a different registry
(`SendEmail`, `SendDigest`), `FORGE_QUEUES=email`, and `FORGE_WORKER_NAME=jerry`
— pointed at the same Postgres. Neither binary imports the other; both show up
in one Mission Control.

## The one rule, and why it's a healthy one

There's exactly one constraint, and it prevents a whole class of silent
production bugs: **a worker can only run a job kind it registered a handler
for.** So a worker's `FORGE_QUEUES` must line up with the handlers compiled into
that binary. Route `image_*` jobs to the `images` queue, and let only the image
binary declare `images`.

Two deliberate failure modes follow from that rule:

- **Declaring queues is required.** A worker started with no queues fails fast
  at `start()` rather than silently draining every queue on the cluster. The
  early crash is the feature — a misconfigured worker can't quietly start
  eating work it has no handlers for.
- **A queue no live worker declared is flagged.** The Workers tab raises a red
  banner for any configured queue with no consumer, so a missing worker is a
  *visible* problem, not an invisible backlog that you discover when a customer
  complains.

This is the difference between a system that hides misconfiguration and one that
surfaces it. The constraint isn't bureaucracy; it's the mechanism that turns
"the email queue silently stopped draining three days ago" into "there's a red
banner on the Workers tab."

## What you get to stop building

If you've operated a multi-service worker fleet, the list of things this model
removes is the interesting part:

- no per-service dashboard to build and keep in sync;
- no coordinator service to deploy, scale, and page on;
- no service-discovery or registration protocol between workers;
- no custom "is anything consuming this queue?" alert — it's a banner;
- no divergence between what the UI shows and what `/metrics` reports, because
  both read the same backend.

You get a fleet view for free as a consequence of every worker writing to the
same store. That's the whole pitch: the coordination you'd otherwise build is
already implied by durable, shared state.

## When this model is the wrong fit

Honesty, as in the launch post:

- **One kind of work, one binary?** You don't need the multi-engine story.
  Declare your queues, run your replicas, and ignore this entire post — it costs
  you nothing, but it also buys you nothing extra.
- **You want hard isolation between teams' work — separate stores, separate
  blast radius?** The shared-database model is explicitly the opposite of that.
  Its whole value is the *shared* source of truth; if your requirement is that
  team A's queue can never affect team B's database, run separate Forge
  deployments, not one shared one.
- **Extreme throughput on ephemeral work?** Same caveat as always — a
  Redis-backed system will push more raw jobs-per-second. Forge's trade is
  durability plus one control plane, not maximum in-memory speed.

## The shape of the idea

Splitting background work into independent services is the right call. The
mistake is letting that split fragment your *visibility* along with your
deployment. Forge keeps the deployment split and re-unifies the visibility by
making the database — which you already run, already back up, already trust —
the single place every worker reports to.

Many workers. Many engines. One pane of glass. No coordinator in the middle.

---

*See also: ["One Codebase, Two Backends."](one-codebase-two-backends.md) Start
with the [launch post](launch-control-plane.md) for the overview, or go straight
to the [repo](https://github.com/dandush03/forge) — feedback from anyone running
Rust workers in Kubernetes is exactly what we're after.*
