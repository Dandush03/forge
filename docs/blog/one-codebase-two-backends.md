# One Codebase, Two Backends: Running the Same Rust Jobs on SQLite and Postgres

*A companion to ["Rust Background Workers Deserve a Control Plane."](launch-control-plane.md)
This one is about a single design decision and what it bought us: the same job
code runs single-process on embedded SQLite and multi-replica on Postgres,
with nothing in your handlers changing between the two.*

---

## The usual fork in the road

Most teams hit this fork early. You prototype background jobs against
something simple — an in-memory channel, a SQLite table, a local script. It
works. Then the service needs to run as more than one replica, and the simple
thing doesn't survive contact with concurrency: two workers claim the same row,
nobody coordinates the cron tick, and "it worked on my machine" becomes
literally true and operationally useless.

So you rewrite. You swap to Redis or Postgres, you relearn your retry and
backoff semantics in the new system, and — critically — your *local* story gets
worse. Now running the app on a laptop means standing up a broker. The desktop
build, the CLI, the integration tests all inherit a dependency they didn't ask
for.

The fork forces a choice: optimize for local simplicity *or* for deployed
correctness. Forge's central bet is that you shouldn't have to choose — that
the two can be the same code path with a backend swapped underneath.

## The abstraction: storage is six traits

In `forge-jobs`, the runtime never talks to a database directly. It talks to a
small set of storage traits — queue, process registry, queue config, cron,
rate-limit, and paths — bundled into one struct. Everything above that line —
the per-queue supervisors, the worker pool, the reaper, the cleanup sweep, the
cron scheduler, the metrics roller — is written against the traits, not against
SQL.

```
                ┌──────────────┐
                │ QueueRuntime │  supervisors + N workers + reaper
                └──────┬───────┘  + cleanup + cron + metrics
                       │   (all written against traits, not SQL)
   ┌───────────────────┼───────────────────┐
   ▼                   ▼                   ▼
┌─────────┐    ┌────────────┐    ┌──────────────────┐
│ JobQueue│    │QueueConfig │    │ RateLimitStorage │  …+ ProcessRegistry,
└─────────┘    └────────────┘    └──────────────────┘    CronStorage, QueuePaths
       \           |           /
        \          |          /
         ▼         ▼         ▼
         ┌──────────────────────┐
         │  SqliteStorage   /   │   ← swap the impl, the runtime
         │  PostgresStorage     │     above doesn't move
         └──────────────────────┘
```

Choosing a backend is choosing a trait implementation. Your handlers, your
enqueue calls, your cron registrations, your cancellation logic — none of it
knows which one is underneath. That's the whole trick, and the rest of this
post is about why the two implementations can honestly claim the same
semantics.

## The embedded SQLite path

The default backend is a WAL-mode SQLite file with a single-writer pool and a
multi-reader pool. Migrations apply idempotently on open, so there's no
separate migration step to run before first use. There is nothing to deploy,
nothing to connect to, no port to bind.

This is what makes Forge usable *inside* a desktop app or a CLI. A Tauri app
can have durable, retried, inspectable background work backed by a file in the
user's data directory. Your integration tests can run against a real backend by
pointing at a tempdir — no container, no fixture server.

The coordination machinery that matters across replicas — the leader lease that
gates cron, retention sweeps, and the metrics roller — still *exists* on
SQLite; it just always resolves in favor of the one process, because there's
only one. You don't write a different code path for "local"; you run the same
one in a degenerate, single-node case where every election is a landslide.

**When this is the right backend:** desktop apps, CLIs, single-process
services, local development, and tests. Anything where exactly one process owns
the jobs.

## The Postgres path

Add `--features postgres`, point a `queue_database.toml` at your database, and
the same runtime now behaves correctly across many replicas. Three mechanisms
carry the weight:

1. **Atomic claims.** Workers claim jobs with
   `SELECT … FOR UPDATE SKIP LOCKED`. Two replicas reaching for work at the
   same instant get *different* rows; neither blocks the other. This is the
   property an in-memory channel can't give you and the reason the naive
   "two workers, one table" approach corrupts itself.

2. **Push, not poll.** Enqueues fire `LISTEN/NOTIFY`, so idle workers wake on
   arrival instead of polling on a timer. This is what keeps pickup latency
   low without spinning the database — the operational difference between a
   push-driven Postgres queue and a polling one is large, and it's the gap our
   [benchmarks](https://github.com/dandush03/forge/blob/main/docs/benchmarks.md)
   attribute most of Forge's lead over a polling DB queue to.

3. **Lease-elected singletons.** Cron, retention sweeps, and the metrics roller
   must run *once* per tick, not once per pod. A `cron_leader` lease elects a
   single replica to run them, so scaling to N pods doesn't mean N redundant
   cron fires or N copies of the same DELETE.

Cross-replica cancellation rides the same shared store: a `cancel_requested_at`
flag the worker's heartbeat observes within `HEARTBEAT_INTERVAL`, so a delete
clicked against one pod stops a job running on another.

**When this is the right backend:** deployed services, multi-replica
Kubernetes workloads, anything where more than one process touches the queue.

## Why "same semantics" is a real claim, not a slogan

It would be easy to say "runs on both backends" and quietly mean "the API
compiles against both." The stronger claim Forge makes is that the *observable
behavior* matches: per-queue exponential backoff with the same on/off toggle,
the same dead-letter routing (`JobOutcome::Dead` skips the retry budget on both),
the same cancellation contract, and DB-health metrics recorded in the same
per-minute bucket shape whether the bytes land in SQLite or Postgres.

That's possible only because the *runtime* owns those semantics and the storage
traits own nothing but persistence. Backoff math, retry budgeting, and
cancellation live above the trait line, so they can't drift between backends —
there's only one implementation of each, and both storage impls feed it.

## The honest part: the defaults are tuned for the small case

Here's where over-claiming would be tempting and wrong. The embedded SQLite
defaults are tuned for the single-process / desktop case. Pointing a
high-throughput, multi-replica cluster at Postgres with those same defaults is
not a no-op.

Before you scale, the project's
[operating-at-scale guide](https://github.com/dandush03/forge/blob/main/docs/operating-at-scale.md)
covers the parts that actually bite under load: where the backend-choice
threshold is, vacuum/bloat tuning (including applying `fillfactor` to an
already-populated table), connection-pool sizing, the single-coordinator
ceiling on background work, and rate-limit-scope contention. The
trait-swap gets you *correct* on Postgres; that guide gets you *fast*.

And the broader honesty from the launch post still holds: if your goal is
maximum jobs-per-second through ephemeral in-memory work, a Redis-backed
Sidekiq is the faster tool. Forge's trade is durable,
transactional-with-your-data jobs at push-driven low-millisecond latency — and
the freedom to run that exact same code on a laptop with nothing installed.

## The payoff

The reason to care about a storage abstraction isn't architectural elegance.
It's that the fork in the road disappears. You write your jobs once. You test
them against a real backend with zero infrastructure. You ship the desktop
build on SQLite and the cluster on Postgres from the *same* handler code. And
when a job misbehaves in production, the thing you reproduce locally is the
thing that's actually running — because it is the same thing.

That's the design decision in one sentence: **make the backend a detail, so the
jobs can be the constant.**

---

*Next: ["Many Workers, One Pane of Glass."](many-workers-one-control-plane.md)
Start with the [launch post](launch-control-plane.md) for the overview, or jump
straight to the [repo](https://github.com/dandush03/forge).*
