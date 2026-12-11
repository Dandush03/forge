# forge-jobs vs Sidekiq vs solid_queue — a measured comparison

A like-for-like benchmark of three background-job systems, run with all
services on **one internal Docker network** (so every measurement crosses
the same container-to-container bridge — no host↔VM-proxy hop skewing one
system):

- **forge-jobs** (this project) — Rust, Postgres, push wake via `LISTEN/NOTIFY`.
- **Sidekiq** — Ruby, Redis, blocking-pop (`BRPOP`).
- **solid_queue** (Rails 8 default) — Ruby/Rails, Postgres, polling (0.1s).

> **Read this as a *relative* comparison, not an absolute throughput
> tuning.** Single machine (Docker Desktop, arm64), `no-op` jobs, 8-way
> concurrency, default configs. Exact numbers vary with warmth and
> hardware; the *ratios* and the architectural reasons behind them are the
> point. Reproduce it yourself with the harness in `forge-bench/` (see the
> bottom of this file).

## Method

- **Concurrency:** 8 logical workers everywhere — forge `LOADGEN_WORKERS=8`,
  Sidekiq `-c 8`, solid_queue `threads: 8`. Note the runtime difference:
  forge's 8 are async tasks on a multi-threaded tokio runtime (real
  parallelism across cores), while the Ruby workers are 8 threads sharing
  the GVL (true parallelism only across IO waits — which is why
  solid_queue didn't scale past ~3 threads). Fair as "8 workers each," but
  the parallelism model itself is part of what's being compared.
- **Pickup latency:** a producer enqueues at 50 jobs/s (workers stay mostly
  idle, isolating wake+claim); each job carries its enqueue timestamp and
  the worker records `now − enqueued_at` when it *starts* the job.
- **End-to-end latency:** same run, measured to when the job is *durably
  done* (forge: after `finalize`; Sidekiq: end of `perform`; solid_queue:
  `finished_at − created_at` from its own table, including mark-finished).
- **Throughput:** drain a backlog with 8 workers, jobs/s.
- **Worker RSS / datastore RSS / CPU:** sampled via `docker stats` over a
  throughput run, broken out per container.

## Latency (lower is better)

| | Pickup p50 | Pickup p99 | End-to-end p50 | End-to-end p99 |
|---|---|---|---|---|
| **Sidekiq** (Redis, BRPOP) | **0.47 ms** | 1.7 ms | **0.71 ms** | 2.7 ms |
| **forge-jobs** (PG, NOTIFY) | 1.4 ms | 3.8 ms | 2.0 ms | 5.6 ms |
| **solid_queue** (PG, poll 0.1s) | 62.7 ms | 130 ms | 65.2 ms | 132 ms |

The headline: **forge-jobs has ~45× lower pickup latency than solid_queue**
(single-digit-ms vs ~60 ms) despite both being durable-Postgres queues —
because forge is **push** (`NOTIFY` wakes a blocked worker immediately) and
solid_queue **polls** (pickup is floored by its poll interval). Sidekiq is
~3× lower again — Redis in-memory + blocking-pop is hard to beat on raw
latency, and forge lands much closer to Redis than to the polling DB queue.

## Throughput (8-way concurrency, drain a backlog)

| | jobs/s | notes |
|---|---|---|
| **Sidekiq** | ~7,500–15,000 | Redis, in-memory; no per-op fsync |
| **forge-jobs** | ~2,000 | Postgres; 2 durable txns/job (claim + finalize) |
| **solid_queue** | ~200 | does **not** improve with more *threads* (Ruby GVL on its per-job AR/ActiveJob work); scales by *processes* |

Order-of-magnitude: Sidekiq ≫ forge ≫ solid_queue. Redis wins on
in-memory speed; forge pays the durable-RDBMS tax (WAL, fsync, MVCC, two
transactions per job) but is ~10× the Ruby/Postgres queue. A notable
finding: solid_queue got *slower* at 8 threads than at 3 — Ruby's GVL means
its CPU-bound per-job work doesn't parallelize within one process.

## Resource footprint

**Worker process resident memory** — the clearest, most defensible
"compiled vs interpreted" signal (a Rust binary carries no VM/framework
runtime resident):

| Worker | RSS | vs forge |
|---|---|---|
| **forge-jobs (Rust)** | **13 MiB** | — |
| Sidekiq (Ruby) | 49 MiB | 3.7× larger |
| solid_queue (Rails) | 238 MiB | 18× larger |

**Datastore + CPU:**

| | Datastore RSS | Worker CPU / job |
|---|---|---|
| Sidekiq | Redis ~14 MiB | ~18 µs |
| forge-jobs | Postgres ~176 MiB | ~20 µs |
| solid_queue | Postgres ~176 MiB | higher (Rails overhead) |

Two honest notes:

- The forge *total* RAM (worker + Postgres ≈ 190 MiB) is higher than
  Sidekiq's (worker + Redis ≈ 64 MiB), but that difference is **Postgres
  vs Redis** (durable disk store vs in-memory), *not* Rust vs Ruby. Isolate
  the worker and the Rust process is the leanest of the three.
- **Worker CPU/job is comparable** between forge (Rust) and Sidekiq (Ruby)
  — both mostly wait on IO, and they do different per-job work (forge: two
  PG round-trips; Sidekiq: a Redis pop). So the measurable language win
  here is **memory footprint, not per-job CPU.** We don't claim a CPU
  improvement from Rust because the data doesn't show one.

## What this means

- **vs solid_queue** (forge's closest peer — both durable Postgres): forge
  wins decisively on the axes that matter for a responsive queue — ~45×
  lower pickup latency (push vs poll), ~30× lower end-to-end, ~10× higher
  throughput, and a far smaller worker footprint (Rust vs Rails).
- **vs Sidekiq:** Redis/in-memory is faster on latency and throughput —
  physics. forge's pitch is *not* "beats Redis"; it's **Postgres-durable
  and transactional-with-your-data, at push-driven single-digit-ms latency
  that's far closer to Redis than to a polling DB queue, with a 13 MiB
  worker.** If you already run Postgres and want jobs that commit in the
  same transaction as your data (no Redis to operate, no dual-write
  inconsistency), that's the trade forge is built for.

## Caveats

- Single machine, Docker Desktop (arm64), `no-op` jobs, default tuning.
  Real workloads with real handler work compress the relative differences.
- Throughput numbers vary with warmth (cold JIT/cache) — treat as
  order-of-magnitude.
- Three different applications, not one app rewritten three ways — the
  worker-memory comparison reflects each runtime's footprint, which is fair
  to attribute substantially to the language/framework, but it is an
  observation, not a controlled rewrite.
- All systems can scale out (more workers/processes/replicas); these are
  per-fixed-concurrency snapshots.

## Reproduce

The harness lives in `forge-bench/` (a sibling of this repo): a
`docker-compose.bench.yml` bringing up Postgres + Redis + a containerized
forge `loadgen` + a Sidekiq runner + a Rails/solid_queue runner, all on one
network. See its comments for the exact `docker-compose run` invocations
for each metric.


---

# forge-relay

Throughput of [`forge-relay`](../crates/forge-relay/), the durable public
queue server on forge-jobs, against a real Postgres 16, measured with
[`crates/forge-relay/examples/relay-bench.rs`](../crates/forge-relay/examples/relay-bench.rs).
A `200` from the relay means the request is committed to Postgres; a
delivery is a `2xx` from the destination followed by the job row's deletion.

> **Read these as one laptop's numbers under its own load, not a capacity
> promise.** Client, mock destination and relay processes share the host,
> Postgres runs in a VM, and the host carried other work (load average 4–10,
> including another process using a full core). The **interleaved
> before/after rounds** are the comparison of record: each round runs the
> old and the new build back to back, so drift hits both alike. The full
> matrix ran later, partly under heavier load (its drain rows are 2–3×
> below the same scenarios in the rounds); compare rows within it, not with
> other tables.

## Delivery collapse under stale statistics (third round)

Verification of the second round (`f246e54`) found delivery under
combined load bimodal: of five 60 s runs on one fresh container, 10,000
req/s delivered 5,620 msg/s once and 9,521 / 9,738 the other times, and
8,000 req/s delivered 3,554 msg/s with Postgres at 1.91 cores, its highest
CPU at its lowest delivery. A pathological state, not noise. This round
reproduced it, found the cause, fixed it, and measured the fix against
`f246e54` in the same session.

### Reproduced

Eleven 60 s runs of `f246e54` in a row on one container (1 KiB, one
instance, `concurrency = 32`, instant destination, 64 clients, paced; each
run its own database), sampling `pg_stat_statements` per statement, the
table's live and dead tuples, autovacuum's progress and an `EXPLAIN
(ANALYZE, BUFFERS)` of the claim every 2 s:

| run | paced | delivered msg/s | backlog | Postgres CPU | full claim, worst |
|---|---|---|---|---|---|
| 1 | 5,000 | 4,961 | flat | 0.65 cores | 1 ms |
| 2 | 10,000 | 9,614 | +161 rows/s, 1,385 at the end | 1.53 cores | 10 ms |
| 3 | 10,000 | 2,645 | +7,231 rows/s, 437,392 at the end | 1.74 cores | 972 ms |
| 4 | 8,000 | 7,864 | flat | 1.38 cores | 3 ms |
| 5 | 10,000 | 2,399 | +7,493 rows/s, 452,830 at the end | 1.88 cores | 930 ms |
| 6 | 6,000 | 5,937 | flat | 1.04 cores | 1 ms |
| 7 | 8,000 | 7,781 | flat | 1.25 cores | 29 ms |
| 8 | 8,000 | 5,427 | +2,493 rows/s, 150,430 at the end | 1.31 cores | 457 ms |
| 9 | 6,000 | 5,952 | flat | 0.79 cores | 1 ms |
| 10 | 10,000 | 9,805 | flat | 1.67 cores | 9 ms |
| 11 | 8,000 | 7,886 | flat | 1.21 cores | 4 ms |

Three of eleven collapsed (10,000: two of four; 8,000: one of four; 6,000
and 5,000: none). Postgres burnt the most CPU in the runs that delivered
least, as in the verification. With the interleaved runs under *After*,
`f246e54` collapsed in 6 of its 19 natural runs this session.

In this series every collapse began the moment the table's first
autovacuum (vacuum, then analyze) finished, 20–50 s into the run. In the
third run:

| time | claims (per 2 s) | full claim | ready rows |
|---|---|---|---|
| before the first autovacuum | ~1,050 cursor + 10 full | 0.4–0.7 ms | 2–60 |
| the analyze lands (21 s) | 516 cursor + 8 full | 20 ms | 7,020 |
| 24 s | 253 cursor + 10 full | 132 ms | 18,328 |
| 30 s on | full claims only, 9 → 2 | 201 → 973 ms | +10,000 a second |

The full claim, every 200 ms by design, now took longer than 200 ms, so
every claim became a full one; each took longer as the backlog grew (47,000
→ 189,000 buffers), and fewer ran. The plan, under load:

```text
Limit (rows=32) — 436 ms
  LockRows
    Sort  Sort Method: external merge  Disk: 8280kB
      Bitmap Heap Scan on sync_queue (actual rows=150861)  Heap Blocks: exact=63094 lossy=33120
        Bitmap Index Scan on jq_queue_status_completed (rows=92 estimated, actual rows=285519)
```

The planner expected 92 ready rows and found 150,861. The statistics it
trusted came from the autovacuum's analyze, taken while the queue was
drained: 5,800 live rows against 280,000 dead, almost none ready. From those
it reckons a sort of every ready row cheap, and the ordered walk of
`jq_claim_ready` dear. Harmless while the queue is drained; once anything
(here, the vacuum itself) lets a backlog form, every claim sorts all of it,
claims fall further behind, and the backlog grows: positive feedback.

**Does it recover?** Only when autovacuum happens to analyze again while the
backlog is in the table. No natural collapse did within its 60 s. A 180 s run collapsed at
45 s and got its plans back at about 70 s, when the next autovacuum
analyzed a table holding 186,000 ready rows; at 10,000 req/s it then had no
headroom to drain them. Provoking the state on purpose (an `ANALYZE` 8 s into
the run, while the queue is drained, then the queue paused 3 s so a backlog
forms) collapsed `f246e54` three times out of three: two runs stayed
collapsed to the end (2,384 and 3,074 msg/s delivered at 10,000 and 8,000),
one got its plans back 21 s later when autovacuum happened to analyze
with the backlog present.

Under the provoked state the other statements went the same way: the claim's
update joined its picked rows by scanning the table once per row (2.3
million rows filtered to update 32), and the batched delete and the
heartbeat looked their ids up by walking the whole of `jq_claim`, whose last
column is `id`, instead of the primary key (100 ms to 660 ms each). The
statistics are the cause; the sort is only the most frequent symptom.

### What was tried

| attempt | result |
|---|---|
| `SET LOCAL enable_sort = off` in a transaction per claim | plans right, but three round trips a claim instead of one: a claim cycle went from 2.8 to 4.6 ms and 10,000 req/s delivered 7,200–8,400 msg/s |
| the claim on its own connections, started with `enable_sort = off` (one round trip) | 13 of 13 natural runs flat; under the provoked state 2 of 4 still collapsed (155 and 6,130 msg/s), through the update's join and the delete |
| the same with `enable_seqscan = off` too | the id lookups moved to whole-index walks of `jq_claim`; all four provoked runs fell behind, two to about 250 msg/s |
| refreshing the statistics when a claim cycle stays slow, alone | provoked runs recover; natural runs had more short episodes than before, the refresh firing on ordinary vacuum stalls and re-analyzing drained tables |
| update by id array (`id = ANY (ARRAY(...))`) instead of the join | natural runs worse: under drained statistics the planner walked `jq_claim` for the ids |

### The fix

Two changes in forge-jobs, both in the batched claim path the relay uses;
no migration, index or dependency, the same statements, the same
durability and the same ownership guard on delete and reschedule.

1. **The batched claim runs on connections of its own, started with
   `enable_sort = off`.** The setting travels as a startup option, so a
   claim stays one round trip. Without sort plans the planner cannot
   choose to fetch and sort every ready row; it walks `jq_claim_ready` in
   claim order and stops at the batch, whatever the statistics say. These
   connections open on demand, at most `min(4, delivery_max_connections)`,
   close after a minute idle, and run nothing else; every other statement
   plans as before.
2. **A worker refreshes the queue table's statistics when its claim cycles
   stay slow in a backlog.** Three claim cycles in a row of 100 ms or more
   (claim and delete together), each claiming a full batch, run `ANALYZE
   sync_queue` in the background: at most once per 5 s per worker, one at
   a time, with `lock_timeout = 500ms` so a running vacuum is never kept
   waiting or cancelled (autovacuum yields to a lock waiter after
   `deadlock_timeout`, 1 s). That mends the plans the setting cannot reach:
   the claim's update join, the batched delete and the heartbeat. ANALYZE
   samples 30,000 rows whatever the table's size and took 10–140 ms here.
   The relay's database role must own `sync_queue` for it (Postgres skips
   the table with a warning otherwise, and only the first change then
   applies).

Tests: a Postgres test builds the stale state (a table analyzed while
nothing was ready, then 5,000 ready rows) and checks from
`pg_stat_user_indexes` that a batched claim walks `jq_claim_ready` and
neither sorts through `jq_claim` / `jq_queue_status_completed` nor scans
the table; without the claim connections' setting it fails. Two more check
that the refresh analyzes the table and gives up within its timeout behind
a vacuum's lock, and a unit test checks when the refresh fires (only after
three slow cycles in a row, not twice in 5 s, not while one runs).

### After

Natural runs, the two builds interleaved on one container in the same
session (the order of the table; 60 s each, the 300 s soak last; host load
average 8–14):

| run | build | paced | in | delivered | backlog at the end | relay + Postgres CPU | full claim, worst |
|---|---|---|---|---|---|---|---|
| 1 | new | 10,000 | 9,888 | 9,643 | 260 | 1.16 + 1.62 | 13 ms |
| 2 | `f246e54` | 10,000 | 9,873 | 2,039 | 469,080 | 0.73 + 1.92 | 1154 ms |
| 3 | `f246e54` | 8,000 | 7,904 | 7,860 | 0 | 0.95 + 1.33 | 3 ms |
| 4 | new | 8,000 | 7,809 | 7,758 | 0 | 0.93 + 1.27 | 6 ms |
| 5 | new | 10,000 | 9,812 | 9,664 | 0 | 1.14 + 1.40 | 6 ms |
| 6 | `f246e54` | 10,000 | 9,566 | 9,290 | 4,786 | 1.16 + 1.61 | 7 ms |
| 7 | `f246e54` | 8,000 | 7,845 | 7,724 | 0 | 0.87 + 1.08 | 2 ms |
| 8 | new | 8,000 | 7,332 | 7,287 | 0 | 0.87 + 1.19 | 5 ms |
| 9 | new | 10,000 | 9,870 | 9,677 | 0 | 1.17 + 1.65 | 12 ms |
| 10 | `f246e54` | 10,000 | 9,876 | 9,478 | 11,633 | 1.20 + 1.70 | 9 ms |
| 11 | `f246e54` | 8,000 | 7,868 | 7,704 | 0 | 0.86 + 0.95 | 1 ms |
| 12 | new | 8,000 | 7,724 | 7,675 | 0 | 0.90 + 1.20 | 4 ms |
| 13 | new | 10,000 | 9,558 | 9,461 | 0 | 1.14 + 1.44 | 5 ms |
| 14 | `f246e54` | 10,000 | 9,731 | 6,639 | 182,367 | 0.96 + 1.64 | 614 ms |
| 15 | `f246e54` | 8,000 | 7,962 | 5,842 | 123,971 | 0.81 + 1.23 | 278 ms |
| 16 | new | 8,000 | 7,934 | 7,882 | 0 | 0.93 + 1.21 | 2 ms |
| 17 | new | 8,000 (300 s) | 7,533 | 7,494 | 0 | 0.91 + 1.57 | 59 ms |
| 18 | new | 10,000 | 9,883 | 9,614 | 848 | 1.23 + 1.76 | 12 ms |
| 19 | new | 8,000 | 7,932 | 7,876 | 0 | 0.91 + 1.21 | 4 ms |

- **New build: 10 of 10 runs at 8,000 and 10,000 flat**, plus the 5-minute
  soak at 8,000 (7,494 msg/s delivered of 7,533 in, no backlog). The few
  hundred rows left at 10,000 are the batches in flight at the cut, not
  growth. The worst full claim was 13 ms in a minute's run and 59 ms in
  the soak (a vacuum pass), against 278–1,154 ms in the collapses.
- **`f246e54` in the same sequence: 3 of 8 collapsed** (2,039 msg/s at
  10,000; 6,639 at 10,000; 5,842 at 8,000) and two more ended with a
  backlog of 4,800 and 11,600 rows.
- The refresh ran once in 5 of the 10 one-minute runs and once in the
  soak: a vacuum pass slows claims enough to trigger it, and an analyze
  then is cheap.

Provoked (the same drained `ANALYZE` and 3 s pause as above), new build:
plans were back about 4 s after the pause in each run (the refresh, then
claims at 0.6–1 ms). At 8,000 the backlog drained within the run (7,888
delivered, none left). At 10,000 the backlog of 47,000 and 83,000 rows
stayed level to the end (9,009 and 8,367 msg/s averaged over the run,
about 9,600 once recovered): with a backlog in the table a claim takes
about 1 ms instead of 0.3–0.5, which leaves `concurrency = 32` no headroom
at 10,000 req/s. It drains when the rate drops or with `concurrency = 64`.

**Does a backlog recover now?** Yes, at the rate the route has spare. The
plans come back within seconds, so the backlog drains at the difference
between the route's capacity and the incoming rate, with a 32-slot route
about 15,000 msg/s from a backlog with an instant destination (the drain
benchmark) against the paced rate. A backlog that forms at the very edge
of capacity holds level until the load drops.

#### What is still not fixed

- **Vacuum is the bound.** With autovacuum at its stock throttle, a vacuum
  of this table takes tens of seconds while the relay leaves 25,000 dead
  tuples a second behind it. The soak's table ended at 7.8 GB of heap with
  3.6 million dead tuples against 3,400 live rows. ANALYZE cannot run while
  a vacuum holds the table, so an episode can last one vacuum pass. On a
  relay database set `autovacuum_vacuum_cost_delay = 0` for `sync_queue`
  (see the relay's README, Tuning); in the second round that alone gave
  +3–8 % at 11,000–12,000 req/s.
- **10,000 req/s is the edge for `concurrency = 32`**, not a comfortable
  rate: everything flat here, but a backlog that forms there does not
  drain. 8,000 req/s held with a backlog drained in every provoked run.
- These are one laptop's numbers (one host for client, destination and
  relay; Postgres 16 in a colima VM; stock Postgres settings) under heavy
  unrelated load. Ingress itself fell below the paced rate in a few runs
  (7,300–7,800 at 8,000).

Resources: at 8,000 msg/s the relay used 0.9 cores and 25 MiB and Postgres
1.1–1.3 cores and 340–390 MiB (1.6 cores and 600 MiB across the 5-minute
soak, its table bloated as above); at 10,000, 1.15–1.2 and 1.4–1.8 cores.
The collapsed runs used *more* Postgres CPU (1.6–1.9 cores) to deliver a
quarter as much.

### Commands (this round)

The combined run of the second round, 60 s, paced, one at a time on one
container (`relay-bench` gives each its own database), with the same
`ps` / `docker stats` sampler, plus every 2 s `pg_stat_statements`
(per-statement calls and time), `pg_stat_user_tables` (live and dead
tuples, vacuum and analyze counts), `pg_stat_progress_vacuum` and an
`EXPLAIN (ANALYZE, BUFFERS)` of the full claim:

```sh
docker run -d --name relay-bench-pg -e POSTGRES_PASSWORD=postgres \
  -p 127.0.0.1:55433:5432 postgres:16 \
  -c shared_preload_libraries=pg_stat_statements
BENCH_MODES=combined BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_CLIENTS=64 \
  BENCH_ROUTE_CONCURRENCY=32 BENCH_LATENCY_MS=0 BENCH_RATE=8000 \
  BENCH_DURATION_SECS=60 BENCH_RELAY_BIN=<build> target/release/examples/relay-bench
# provoked: 8 s after the first claim, in the run's database
#   ANALYZE sync_queue;  then 2 s later
#   UPDATE queue SET paused = true WHERE name = 'bench';  and 3 s later false
```

## Delivery under combined load (second round)

The first round (below) left one instance unable to keep up with a paced
5,000 req/s: ingress accepted 4,995/s while delivery managed 2,588/s, with
the relay at about half a core and Postgres under one. Delivery was bound
by latency and contention, not CPU. This round profiled that case, fixed
what the profile showed, and re-measured old (`26eeb2d`) against new
(`cb155c6`) in the same session.

### Profile findings

Combined, 1 KiB, one instance, route concurrency 32, 0 ms destination,
`pg_stat_statements` and `auto_explain` (4 ms threshold) on, wait events
sampled every 50 ms from `pg_stat_activity`, and (for the cycle) temporary
counters inside the batched worker:

1. **The batched delete used the wrong index.** `finalize_delete_batch`
   (`WHERE id = ANY($1) AND process_id = $2 AND status = 'in_progress'`)
   ran as a generic plan that ANDed the primary key with
   `jq_inflight_heartbeat` (`status, heartbeat_at`). That index's
   `in_progress` range also holds the entries of every row claimed since the
   last vacuum: 380 million index tuples read over 11,878 deletes, about
   32,000 per statement, for 16 rows each. Mean 1.63 ms, logged spikes of
   270 ms and one of 1 s; the delete was the busiest statement in the
   wait-event samples (272 of them on CPU, against 56 for the claim). Its cost
   grows with the dead entries, which is why a run tipped into a growing
   backlog and stayed there.
2. **Vacuum could not keep up.** After a 60 s window at 5,000/s the queue
   table held 14,570 live and 317,836 dead tuples (717 MB on disk; 2.5 GB
   after a 70 s run at 14,000/s); autovacuum was running all along, but
   265 of its samples were `Timeout:VacuumDelay` (the stock cost delay).
3. **Claims walked a graveyard.** With the delete fixed, the claim became
   the cost: at 10,000/s its mean went to 1.28 ms, and `EXPLAIN (ANALYZE,
   BUFFERS)` under load showed the `jq_claim_ready` scan spending 2.5 ms
   before its first row and touching ~1,300 buffers to return 62: the head
   of the claim index is the entries of rows already claimed and deleted,
   which only vacuum removes. Locked rows were not the problem (LockRows
   skipped about half of 62 candidates in one probe, cheaply).
4. **Half batches.** Counters in the worker: 650 claims/s of exactly 16
   rows (of 32 free slots), each 1.5–2.1 ms from the worker's side,
   deliveries 0.15–0.2 ms, and ~0 ms spent waiting for anything else. The
   worker claimed for the first slot that freed while the other 31 were a
   fraction of a millisecond from freeing, so claims alternated between a
   few rows and the rest. Delivery was bound by serial claims of half a
   batch.
5. **Not the cause:** the wake path (the worker was idle under 1 % of the
   time and never while a backlog existed: every claim that came back
   full was followed by another at once), the delivery pool (one worker
   uses about three of its eight connections: claim, delete, heartbeat), and commit flushes (with
   `synchronous_commit = off` on the whole scenario database delivery
   stayed at 7,807 msg/s, about where it was durable).

### Changes

All in forge-jobs' opt-in batched worker; no relay setting, schema or index
changed:

1. **The delete stays on the primary key** (`89587e5`): its status guard is
   written `status || '' = 'in_progress'`, which no index matches. Same
   rows deleted, same guard. Delete mean 1.63 → 0.09 ms at 5,000/s (0.28 ms
   at 14,000/s); Postgres CPU in that run 1.3 → 0.55 cores.
2. **Claims resume near the last claimed row** (`2c910d6`, `cb155c6`): a new
   `JobQueue::claim_batch_after(queue, owner, max, after)` (Postgres: the
   same statement with `(priority, scheduled_at, id) > (…)`, an index range
   bound; other backends fall back to a full claim) starts the scan 250 ms
   (in `scheduled_at`) before the process's last claimed row. A full claim
   from the head runs at least every 200 ms and keeps running while it finds
   rows behind that start, so late commits, higher priorities and rows
   skipped under another instance's lock are claimed within about that
   time, oldest first. Under the 14,000/s profile cursor claims averaged
   1.04 ms against 4.14 ms for full ones.
3. **Full batches when jobs are quick** (`2c910d6`): while the last claim
   came back full and the queue's jobs usually finish faster than a claim
   takes, a worker with fewer free slots than a batch waits up to one
   claim's time (5 ms at most) for the rest before claiming. Rows per claim
   16 → 32. A destination slower than a claim never waits (the 50 ms drain
   rows below are unchanged).

The first version of change 2 resumed exactly at the last claimed row. A
60 s soak caught what 10 s windows did not: concurrent ingress commits
finish out of order, so a steady trickle of rows landed just behind the
cursor and only the 200 ms full claims (32 rows each) collected them;
at 5,000/s the backlog grew by 710 rows/s. The 250 ms margin and the
catch-up rule fixed it (60 s at 5,000/s and at 10,000/s flat afterwards).

Measured and **rejected**:

- **Several batched workers per route per process** (a `delivery_workers`
  setting splitting the instance's slots). A worker reserves its slots for
  the length of its claim, so a route's delivery rate is bounded by
  `concurrency / (claim time + delivery time)` however the slots are split;
  more workers only made claims contend. At 10,000 req/s with 1 / 2 / 4 / 8
  workers: 7,890 / 8,080 / 5,907 / 3,228 msg/s (claims of 16 / 8 / 4 / 2
  rows; 1.9 ms per claim with one worker, 3.2 ms with four); 4 workers with a 16-connection pool: 7,280.
- **`synchronous_commit = off` for the delivery pool only** (claims and
  deletes; at-least-once would survive it, as a lost delete only causes a
  re-delivery): claims 2.9 → 2.5 ms, about +10 % at 14,000/s. Not worth a
  weaker crash posture.
- **Autovacuum tuning** (server-wide `autovacuum_vacuum_cost_delay = 0`,
  `autovacuum_naptime = 5s`, final build, 60 s): 10,042 → 10,319 msg/s at
  11,000 req/s and 9,470 → 10,274 at 12,000. It keeps the table smaller and
  is advised in the README, but it is not the limit.

### Old → new, combined and every other path

Same machine as the first round ([Machine](#machine)), same Postgres (stock `postgres:16`, `fsync` and `synchronous_commit` on, no
preloaded extensions), one instance at the relay defaults, 1 KiB bodies,
route concurrency 32, 0 ms destination, 64 paced clients for the combined
rows. Three rounds 17:53–18:12 EST, the two builds alternating which goes
first; medians, every round listed below. Round 3 ran during a host-wide
slowdown that hit both builds' ingress alike (and round 2 of the 5,000
row): read the medians.

| measure | old (`26eeb2d`) | new (`cb155c6`) |
|---|---|---|
| combined 2,000 req/s: delivered, backlog | 1,994 msg/s, flat | 1,995 msg/s, flat |
| combined 5,000 req/s | 4,841 msg/s, +108 rows/s | 4,828 msg/s, +4 rows/s |
| combined 8,000 req/s | 5,106 msg/s, **+2,772 rows/s** | 7,893 msg/s, flat (−3) |
| combined 10,000 req/s | 4,933 msg/s, **+4,891 rows/s** | 9,820 msg/s, flat (−6) |
| combined 5,000 req/s, 60 s | 4,958 msg/s, flat | 4,958 msg/s, flat |
| combined 10,000 req/s, 60 s | 2,778 msg/s, **+7,054 rows/s** (430,177 left) | 9,753 msg/s, flat (0 left) |
| highest flat paced rate (60 s) | below 8,000 (5,000 flat in this session; the first round's session saw 2,588 msg/s at 5,000) | **10,000 req/s** (11,000 flat for 10 s, +657 rows/s over 60 s) |
| drain c8, 0 ms | 3,093 msg/s | 6,399 msg/s |
| drain c32, 0 ms | 10,599 msg/s | 15,576 msg/s |
| drain c8 / c32, 50 ms (ceilings 160 / 640) | 148 / 588 msg/s | 146 / 588 msg/s |
| ingress 1 KiB ×16, req/s (p99) | 5,927 (4.0 ms) | 6,781 (3.4 ms) |
| ingress 1 KiB ×64, req/s (p99) | 18,536 (5.7 ms) | 21,111 (4.8 ms) |
| quiet ingress 50 req/s, p50 / p99 | 1.6 / 3.0 ms | 1.5 / 5.6 ms |

Ingress code did not change. Its spread is the host's: a further six
interleaved ingress runs (×16, ×64) gave old 6,697 / 6,636 / 5,934 and
21,716 / 18,857 / 18,931 req/s, new 6,266 / 6,891 / 5,942 and
19,433 / 20,932 / 19,150, and the first set of rounds (on the build before
the cursor margin) 6,426 / 20,429 old against 6,146 / 19,736 new. The
quiet p99 medians move with single slow samples (the quiet rows of that
first set: old 1.7 / 2.4 ms, new 1.8 / 2.5 ms).

Every round (combined: delivered msg/s and backlog rows/s; drain: msg/s;
ingress: req/s / p99 ms):

| round | build | comb 2,000 | comb 5,000 | comb 8,000 | comb 10,000 | drain c8 0 ms | drain c8 50 ms | drain c32 0 ms | drain c32 50 ms | ingress ×16 | ingress ×64 | quiet p50/p99 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | old | 1992, +0 | 4841, +108 | 5188, +2695 | 5261, +4401 | 4048 | 146 | 10599 | 589 | 5927 / 4.0 | 18536 / 5.7 | 1.5/3.0 |
| 1 | new | 1992, +0 | 4951, −1 | 7895, −3 | 9864, −6 | 6751 | 148 | 15576 | 588 | 6781 / 3.4 | 21259 / 4.5 | 1.5/5.6 |
| 2 | new | 1995, +0 | 4550, +446 | 7893, −1 | 9820, −9 | 6338 | 145 | 15835 | 589 | 6962 / 3.2 | 20840 / 7.2 | 2.3/49.1 |
| 2 | old | 1994, −4 | 4212, +468 | 5106, +2772 | 4933, +4891 | 2820 | 148 | 11424 | 588 | 6922 / 3.2 | 21349 / 4.5 | 1.6/2.3 |
| 3 | old | 1994, +0 | 4993, −1 | 4759, +3114 | 4761, +5052 | 3093 | 148 | 5754 | 524 | 1565 / 19.3 | 4413 / 22.1 | 5.3/11.2 |
| 3 | new | 1998, −6 | 4828, +4 | 7708, −4 | 9790, −3 | 6399 | 146 | 13766 | 585 | 2738 / 16.2 | 21111 / 4.8 | 1.4/2.2 |

Rates above 10,000 on the new build, one instance, c32 (10 s windows unless
stated; delivered msg/s, backlog rows/s):

| paced rate | run 1 | run 2 | 60 s | 60 s, autovacuum tuned |
|---|---|---|---|---|
| 11,000 | 10,776, −8 | 10,785, −9 | 10,042, +657 | 10,319, +606 |
| 12,000 | 11,507, +191 | 11,271, +433 | 9,470, +2,092 | 10,274, +1,594 |
| 13,000 | 11,414, +1,205 | 10,786, +1,871 | — | — |

### Resources

Relay CPU is the CPU time of the relay process over the measured window
(from `ps` once a second); its RSS is the largest sample. Postgres is
`docker stats` of its container every 0.5 s (CPU averaged, memory the
largest sample, page cache excluded). The client and mock destination (the
bench process) are not counted. *Per core* is delivered msg/s divided by
relay + Postgres cores; each message is one ingress request and one
delivery.

| scenario | build | delivered msg/s | relay cores | relay RSS | Postgres cores | Postgres memory | msg/s per core |
|---|---|---|---|---|---|---|---|
| combined 2,000 | old | 1,994 | 0.26 | 24 MiB | 0.27 | 229 MiB | 3,762 |
| combined 2,000 | new | 1,995 | 0.22 | 24 MiB | 0.19 | 226 MiB | 4,866 |
| combined 5,000 | old | 4,841 | 0.58 | 24 MiB | 0.96 | 248 MiB | 3,144 |
| combined 5,000 | new | 4,828 | 0.52 | 24 MiB | 0.47 | 234 MiB | 4,877 |
| combined 8,000 | old | 5,106 | 0.71 | 24 MiB | 1.26 | 242 MiB | 2,592 |
| combined 8,000 | new | 7,893 | 0.85 | 24 MiB | 0.76 | 239 MiB | 4,902 |
| combined 10,000 | old | 4,933 | 0.81 | 24 MiB | 1.42 | 244 MiB | 2,212 |
| combined 10,000 | new | 9,820 | 1.15 | 24 MiB | 1.16 | 244 MiB | 4,251 |
| combined 11,000 (10 s) | new | 10,776 | 1.31 | 24 MiB | 1.31 | 243 MiB | 4,113 |
| combined 10,000, 60 s | old | 2,778 | 0.77 | 25 MiB | 1.76 | 317 MiB | 1,098 |
| combined 10,000, 60 s | new | 9,753 | 1.16 | 25 MiB | 1.20 | 334 MiB | 4,133 |
| drain c32, 0 ms | old | 10,599 | 0.55 | 19 MiB | 0.51 | 283 MiB | 9,999 |
| drain c32, 0 ms | new | 15,576 | 0.74 | 19 MiB | 0.53 | 272 MiB | 12,265 |
| ingress ×64 (req/s) | old | 18,536 | 1.02 | 21 MiB | 1.09 | 230 MiB | 8,785 req/s |
| ingress ×64 (req/s) | new | 21,111 | 1.12 | 21 MiB | 1.12 | 230 MiB | 9,425 req/s |

The new build does the same work with about half the Postgres CPU per
message (the delete) and holds about 4,100–4,900 msg/s per core up to its
ceiling; the old one fell to 2,200 because Postgres burnt CPU on index
entries while delivery fell behind. Neither process came near the 14
vCPUs of the VM or the host's cores: what limits one route now is its
claim cycle, not CPU.

### What limits a route now

A route's delivery rate is bounded by `concurrency / (claim time +
delivery time)`, because a worker reserves the slots it claims for while
the claim runs. Here a 32-row claim took about 2.6–2.9 ms from the worker's
side under combined load, so c32 tops out near 11,000 msg/s with an
instant destination and about 10,000 sustained, once vacuum lags (dead
tuples make every statement slower). Raise `concurrency` (up to 64) or split
traffic over routes for more; with a slow destination the destination's
latency dominates, as before.

### Commands (this round)

```sh
export DOCKER_HOST=unix://$HOME/.colima/default/docker.sock
docker run -d --name relay-bench-pg -e POSTGRES_PASSWORD=postgres \
  -p 127.0.0.1:55433:5432 postgres:16
# old build from a temporary worktree
git worktree add --detach /tmp/forge-old 26eeb2d
(cd /tmp/forge-old && CARGO_TARGET_DIR=/tmp/forge-old-target \
  cargo build --release -p forge-relay --bin forge-relay)
cargo build --release -p forge-relay --bin forge-relay --example relay-bench
export BENCH_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55433/postgres
B=target/release/examples/relay-bench

# one round per build (BENCH_RELAY_BIN picks the build; alternate the order)
for rate in 2000 5000 8000 10000; do
  BENCH_MODES=combined BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_CLIENTS=64 \
    BENCH_ROUTE_CONCURRENCY=32 BENCH_LATENCY_MS=0 BENCH_RATE=$rate $B
done
BENCH_MODES=drain BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 \
  BENCH_ROUTE_CONCURRENCY=8,32 BENCH_LATENCY_MS=0,50 $B
BENCH_MODES=ingress BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_CLIENTS=16,64 $B
BENCH_MODES=ingress BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_CLIENTS=4 BENCH_RATE=50 $B

# soaks: the same combined run with BENCH_DURATION_SECS=60
```

The bench prints `window <from> <to>` (Unix ms) on stderr for each measured
window; a sampler recorded `ps -axo time=,rss=,comm=` once a second for the
relay processes and `docker stats --format '{{.CPUPerc}} {{.MemUsage}}'`
for the container, and kept the samples inside each window.

## Before → after (first round)

Baseline: `51ba836` (the first forge-relay release). After: this branch's
head. Both are release builds of the same tree layout, run alternately in
three rounds on 2026-12-07 13:12–13:29 EST against the same Postgres
(`fsync` and `synchronous_commit` **on**), one instance, defaults
everywhere (baseline: one pool of 10; after: ingress 8 + delivery 8, batch
window 0, claim batch 32). Medians of the three rounds; every round is
listed below.

| measure | before | after | × |
|---|---|---|---|
| ingress 1 KiB, 16 clients | 2,169 req/s, p99 9.0 ms | 6,816 req/s, p99 3.3 ms | 3.1 |
| ingress 1 KiB, 64 clients | 2,210 req/s, p99 33.3 ms | 21,459 req/s, p99 4.4 ms | 9.7 |
| ingress 64 KiB, 16 clients | 1,045 req/s, p99 24.8 ms | 2,165 req/s, p99 18.1 ms | 2.1 |
| ingress 64 KiB, 64 clients | 1,072 req/s, p99 77.9 ms | 2,731 req/s, p99 77.0 ms | 2.5 |
| quiet ingress (50 req/s, 4 clients), p50 / p99 | 3.2 / 4.2 ms | 1.6 / 2.1 ms | — |
| drain, concurrency 8, 0 ms destination | 774 msg/s | 3,042 msg/s | 3.9 |
| drain, concurrency 32, 0 ms destination | 791 msg/s | 11,480 msg/s | 14.5 |
| drain, concurrency 8, 50 ms destination (ceiling 160) | 130 msg/s | 148 msg/s | 1.1 |
| drain, concurrency 32, 50 ms destination (ceiling 640) | 526 msg/s | 592 msg/s | 1.1 |
| steady 1,000 req/s, concurrency 8, 0 ms: delivered, backlog | 461 msg/s, +538 rows/s | 999 msg/s, flat | — |
| steady 2,000 req/s, concurrency 8, 0 ms: ingress, delivered | 1,508 req/s (could not keep the pace), 258 msg/s | 2,000 req/s, 1,729 msg/s (+264 rows/s) | — |
| highest paced rate with a flat backlog, 0 ms destination | 1,000 req/s already grows here; the first release's own session found 200 (1 instance, c8) and 500 (2 instances, c32) | 2,000 req/s on 1 instance (c32), 5,000 on 2 instances (c32), from the paced runs below | — |

Every round (ingress: req/s and p99 ms; drain: msg/s; paced: ingress req/s,
delivered msg/s, backlog rows/s):

| round | build | ingress 1 KiB ×16 | ingress 1 KiB ×64 | ingress 64 KiB ×16 | ingress 64 KiB ×64 | quiet p50/p99 | drain c8 0 ms | drain c8 50 ms | drain c32 0 ms | drain c32 50 ms | paced 1,000 c8 | paced 2,000 c8 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1 | before | 2232 / 8.8 | 2210 / 33.3 | 1045 / 24.8 | 1041 / 92.5 | 3.2/4.2 | 787 | 130 | 791 | 526 | 1000, 455, +544 | 1508, 258, +1249 |
| 1 | after | 6806 / 3.3 | 21200 / 4.6 | 2142 / 18.4 | 2636 / 94.4 | 1.5/2.2 | 3580 | 148 | 10085 | 592 | 1000, 999, -1 | 2000, 1844, +153 |
| 2 | before | 2148 / 9.0 | 2140 / 33.4 | 1079 / 23.0 | 1088 / 70.9 | 3.1/3.8 | 774 | 130 | 769 | 526 | 1000, 471, +528 | 1504, 257, +1246 |
| 2 | after | 6816 / 3.2 | 21472 / 4.4 | 2165 / 18.1 | 2731 / 77.0 | 1.6/2.1 | 3042 | 148 | 11480 | 592 | 1000, 999, -1 | 2000, 1611, +387 |
| 3 | before | 2169 / 11.3 | 2217 / 33.0 | 1037 / 27.2 | 1072 / 77.9 | 3.3/4.2 | 772 | 127 | 796 | 523 | 1000, 461, +538 | 1520, 260, +1260 |
| 3 | after | 6860 / 3.3 | 21459 / 4.4 | 2246 / 16.5 | 2774 / 71.9 | 1.6/2.0 | 3022 | 148 | 11584 | 590 | 1000, 999, -1 | 1996, 1729, +264 |

## What changed, and what each change bought

Profiling the baseline (below) found round trips and commits, not CPU or
`fsync`, to be the cost: four round trips and two transactions per accepted
request, eleven round trips and four commits per delivered message. Each
change was measured on its own before the next one:

1. **forge-jobs: one-statement plain enqueue.** An enqueue without a dedupe
   key (single or bulk) is one multi-row `INSERT … FROM unnest(…)` that also
   sends the wake: one round trip and one commit, where the baseline used
   `BEGIN`, `INSERT`, `COMMIT` and a separate `pg_notify` transaction.
2. **Ingress group commit.** Requests wait in a batcher that writes
   everything queued as one insert and answers each with `200` only after
   that commit; a failed batch answers `503` to every request in it and
   stores none. At most `ingress_max_connections` batches are in flight; a
   lone request is written at once (window 0). First measurement:
   1 KiB × 64 clients went from ~1,900 to ~15,000 req/s.
3. **Separate ingress and delivery pools.** Neither side can starve the
   other of connections (the baseline's documented bottleneck).
4. **Payload v3 (base64).** A third smaller than hex, so less JSON for
   Postgres to parse per insert (measured at ~3.3 µs per KiB of JSONB text).
   The column stays `jsonb`; `json` would parse in about half the time but
   is a schema change, which was out of scope.
5. **Batched delivery** (forge-jobs `with_claim_batch`, opt-in): one worker
   per route claims as many jobs as it has free slots in one statement,
   heartbeats every held job in one statement, and deletes successes
   together under the ownership guard; the relay routes from the claimed row
   instead of re-reading it. Drain at concurrency 8 went from ~700 to
   ~1,450 msg/s, and to ~2,100 once change 6 was in.
6. **A paused batched worker no longer wakes on every enqueue** (it waits
   for its share to change), which removed one claim, one heartbeat and one
   config read per ingress commit while a route is paused.
7. **The batched delete overlaps the next claim** (they touch different
   rows): drain at concurrency 8 went from ~2,250 to ~3,800 msg/s and at 32
   from ~6,200 to ~10,600 (same session, back to back).
8. **Deferred wakes** (forge-jobs `defer_wakes`, opt-in, used by relay
   ingress). Sampling `pg_stat_activity` with two instances showed 159 of
   205 active samples waiting on `Lock:object`: Postgres takes a
   database-wide lock in a notifying transaction's pre-commit and holds it
   through the WAL flush, so every notifying insert committed alone. Ingress
   now commits without `NOTIFY` and a background task sends the wakes right
   after in statements of their own (no WAL, so the lock is brief), several
   commits per wake. Two instances, interleaved, two rounds:

   | variant | 1 KiB ×16 | 1 KiB ×64 | 64 KiB ×16 | 64 KiB ×64 |
   |---|---|---|---|---|
   | notify in the insert | 3,644 / 3,679 req/s | 11,947 / 12,036 | 2,443 / 2,461 | 3,032 / 3,104 |
   | deferred wake | 5,462 / 5,381 req/s | 16,196 / 16,432 | 2,598 / 2,450 | 3,057 / 3,004 |

   One instance was unchanged (within 3 %).

## Profiling findings

Baseline (`51ba836`), 2026-12-07, Postgres with `pg_stat_statements`:

- **`pg_test_fsync`** in the Postgres container (the VM's overlay disk):
  `fdatasync` 16,569 ops/s (60 µs), `open_datasync` 17,880, `fsync` 9,068.
  The disk is not the limit: a single connection can commit far more often
  than the relay did.
- **Round trip host → VM:** `SELECT 1` p50 0.393 ms (p99 0.599);
  autocommit `INSERT` 0.437 ms; `BEGIN`/`INSERT`/`COMMIT` 1.058 ms; a
  64-row `INSERT` 0.761 ms. Concurrent tiny autocommit inserts reach
  1,609/s on one connection and 12,105/s on 32 (group commit works).
- **Ingress, 1 KiB, 16 clients:** 2,244 req/s, p50 7.1 ms. Per request:
  4 round trips (`BEGIN`, `INSERT` at 0.061 ms server time, `COMMIT`,
  `SELECT pg_notify` in its own transaction), 15.2 WAL records, 3.7 KB of
  WAL and 0.91 WAL syncs. Relay at most 49 % of a core, Postgres about one
  core of 14: latency-bound, not CPU-bound.
- **Drain, concurrency 8, 0 ms:** 700 msg/s. Per job 11 round trips and
  4 commits: claim; process heartbeat (current job); the relay's `get_job`;
  the queue's backoff config (read even on success); `BEGIN`, delete,
  delete events, a no-op cooldown update, `COMMIT`; process heartbeat
  (clear).
- **JSONB parsing** costs about 3.3 µs per KiB of payload text on the server
  (a 128 KiB hex text row: 0.85 ms); base64 is 0.67× the size of hex.
- **Wake path:** one `NOTIFY` per enqueue, each waking one idle worker.
- **The 64 KiB tail.** At 64 KiB the new build writes WAL at about
  200 MB/s; with the stock `max_wal_size = 1GB` that forces a checkpoint
  every few seconds (15 requested checkpoints in a 25 s profile), and those
  checkpoints are the long p99 at 64 clients. A larger `max_wal_size` is a
  server setting, outside the relay.

The new build, same tooling:

- **Ingress, 1 KiB, 64 clients** (15,600 req/s while profiled): 34,093
  insert statements for about 190,000 requests (≈ 5.5 requests per commit,
  0.15 ms each on the server), 5,608 wake statements (one per ≈ 6 commits),
  20,100 WAL syncs (≈ 1.7 commits per flush). Postgres 1.1–1.5 cores,
  relay 60 % and client 44 % of a core.
- **Drain, concurrency 32, 0 ms** (7,600 msg/s while profiled): 1,878
  claims and 1,876 deletes for 30,000 jobs (16 per statement), no other
  per-job statement. Postgres 0.5–1.3 cores, relay 16 % of a core.

## What limits throughput now

- **Ingress** is bound by Postgres doing the inserts (JSONB parsing, index
  maintenance on 9 indexes, WAL) and by the host the client and relay share:
  Postgres uses 1–1.5 cores, the relay and client most of another. Large
  bodies are bound by WAL volume and the checkpoints it forces.
- **Delivery** is bound per route by its worker's cycle: one claim and one
  delete per batch (overlapped) plus the destination's latency. With a fast
  destination it scales with `concurrency` (527 / 1,079 / 3,168 msg/s at
  2 / 8 / 32 in the loaded matrix, 3,042 and 11,480 at 8 and 32 in the
  rounds); with a 50 ms destination it sits at 92 % of the
  `concurrency / latency` ceiling.
- **Combined**, closed-loop ingress at these rates outruns any delivery
  setting with a slow destination; that is the queue doing its job.

## Tuning measurements

Single runs, back to back, one instance, an earlier build of this branch
(before the deferred wake, which does not change one-instance numbers).

`ingress_batch_window_ms` × `ingress_max_connections`, 1 KiB (req/s, p99 ms):

| window | pool | 16 clients | 64 clients |
|---|---|---|---|
| 0 | 4 | 8,645 (3.4) | 23,298 (4.5) |
| 0 | 8 | 6,467 (3.2) | 22,811 (4.0) |
| 0 | 16 | 4,173 (4.7) | 14,756 (5.5) |
| 2 ms | 4 | 3,098 (7.6) | 11,248 (8.1) |
| 2 ms | 8 | 3,054 (7.6) | 10,616 (8.3) |
| 2 ms | 16 | 3,046 (7.8) | 10,640 (8.5) |

Pool 4 against 8, two interleaved repetitions (req/s): 1 KiB ×16
9,277 / 8,182 vs 6,966 / 6,952; 1 KiB ×64 25,596 / 25,543 vs 23,024 /
22,752; 64 KiB ×16 1,861 / 1,511 vs 2,350 / 2,408; 64 KiB ×64 2,098 /
2,075 vs 2,682 / 2,838. Smaller pools win on small bodies and lose on large
ones, so the default stays 8.

`delivery_claim_batch`, drain 1 KiB, 0 ms (msg/s):

| claim batch | concurrency 8 | concurrency 32 |
|---|---|---|
| 1 | 1,178 | 1,170 |
| 8 | 4,079 | 6,806 |
| 32 | 3,142 | 10,578 |

## Method

- **Harness.** `relay-bench` starts a mock destination (axum on its own
  4-thread runtime, answering `200` after an optional fixed latency). For
  each scenario it creates a fresh database, starts N `forge-relay` release
  processes on it with one `hmac_sha256` route, and drives HMAC-signed
  `POST`s at the route from C client tasks spread over the instances. The
  database is dropped afterwards. Bodies are JSON padded with pseudo-random
  text, so storage compression does not flatter them. Every client
  measurement has a 2 s warm-up and a 10 s window.
- **Ingress.** Deliveries are paused and the clients run closed loop: each
  sends its next request when the previous answer arrives. Accepted req/s
  counts the `200`s started inside the window; latency is the client's
  request time. *Quiet* ingress is paced at 50 req/s from 4 clients.
- **Drain.** Ingress is stopped. A backlog is enqueued directly while paused
  (the same stored payload ingress writes), then the queue is unpaused.
  Delivered msg/s is measured from the first delivery for up to 10 s, or
  until the backlog is empty, capped at 30,000 rows or 256 MiB of bodies.
  *Ramp* is the time from unpausing to the first delivery.
- **Combined.** Ingress and delivery run at once from an empty queue, after
  6 s for Forge's rebalancer to settle the worker shares, closed loop or
  paced to a total rate. *Backlog rows/s* is the change in queue rows over
  the window: positive means delivery is not keeping up.
- **Durability.** `fsync` and `synchronous_commit` are on in every table
  except the one labelled otherwise.

## Machine

| | |
|---|---|
| host | Apple M5 Max, 18 cores (6 performance + 12 efficiency), 48 GiB RAM, macOS 27.2.1 |
| VM | colima (macOS Virtualization.Framework, virtiofs), aarch64, 14 vCPU, 24 GiB, Ubuntu 24.04.4, kernel 6.8.0-117, Docker 29.5.2 |
| Postgres | `postgres:16` image, PostgreSQL 16.16, data on the VM's overlay disk, no container limits |
| Postgres settings | stock: `fsync=on`, `synchronous_commit=on`, `wal_sync_method=fdatasync`, `full_page_writes=on`, `shared_buffers=128MB`, `max_wal_size=1GB`, `max_connections=100` |
| relay | release profile (`lto = "thin"`, `codegen-units = 1`), rustc 1.98.0, native on the host |

## Commands

```sh
export DOCKER_HOST=unix://$HOME/.colima/default/docker.sock
docker run -d --name relay-bench-pg -e POSTGRES_PASSWORD=postgres \
  -p 127.0.0.1:55433:5432 postgres:16
cargo build --release -p forge-relay --bin forge-relay --example relay-bench
export BENCH_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55433/postgres
B=target/release/examples/relay-bench

# before/after, one round (repeat three times, alternating the two builds;
# the baseline build comes from a worktree at 51ba836)
BENCH_MODES=ingress BENCH_INSTANCES=1 $B
BENCH_MODES=ingress BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_CLIENTS=4 BENCH_RATE=50 $B
BENCH_MODES=drain BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_ROUTE_CONCURRENCY=8,32 $B
for rate in 1000 2000; do
  BENCH_MODES=combined BENCH_INSTANCES=1 BENCH_BODY_BYTES=1024 BENCH_CLIENTS=16 \
    BENCH_ROUTE_CONCURRENCY=8 BENCH_LATENCY_MS=0 BENCH_RATE=$rate $B
done

# full matrix
$B

# paced steady state
for rate in 500 2000 5000 10000; do
  BENCH_RATE=$rate BENCH_MODES=combined BENCH_BODY_BYTES=1024 BENCH_INSTANCES=1,2 \
    BENCH_CLIENTS=64 BENCH_ROUTE_CONCURRENCY=8,32 $B
done
BENCH_RATE=500 BENCH_MODES=combined BENCH_BODY_BYTES=65536 BENCH_INSTANCES=1 \
  BENCH_CLIENTS=16 BENCH_ROUTE_CONCURRENCY=8,32 $B

# not durable, for comparison
BENCH_SYNC_COMMIT=off BENCH_MODES=ingress BENCH_INSTANCES=1 $B

# knobs: BENCH_INGRESS_POOL, BENCH_DELIVERY_POOL, BENCH_BATCH_WINDOW_MS,
# BENCH_BATCH_MAX, BENCH_CLAIM_BATCH set the relay keys of the same names

docker rm -f relay-bench-pg
```

## Full matrix (after; `fsync` and `synchronous_commit` on, defaults)

Ran 13:29–13:54 EST, partly while another process held a core: read rows
against each other.

### Ingress (deliveries paused)

| body | instances | clients | accepted req/s | p50 ms | p95 ms | p99 ms | non-200 |
|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 16 | 7514 | 2.1 | 2.8 | 3.1 | 0 |
| 1 KiB | 1 | 64 | 19982 | 3.1 | 4.3 | 4.9 | 0 |
| 1 KiB | 2 | 16 | 5166 | 3.0 | 4.0 | 4.6 | 0 |
| 1 KiB | 2 | 64 | 15261 | 4.1 | 5.5 | 6.5 | 0 |
| 64 KiB | 1 | 16 | 1819 | 7.2 | 16.1 | 25.5 | 0 |
| 64 KiB | 1 | 64 | 1708 | 25.6 | 109.2 | 186.1 | 0 |
| 64 KiB | 2 | 16 | 1669 | 8.6 | 12.9 | 27.1 | 0 |
| 64 KiB | 2 | 64 | 1762 | 24.9 | 80.8 | 173.3 | 0 |

### Drain (ingress stopped, prefilled backlog)

| body | instances | route concurrency | destination latency | backlog | delivered msg/s | ramp s |
|---|---|---|---|---|---|---|
| 1 KiB | 1 | 2 | 0 ms | 30000 | 527 | 0.9 |
| 1 KiB | 1 | 2 | 50 ms | 800 | 36 | 0.4 |
| 1 KiB | 1 | 8 | 0 ms | 30000 | 1079 | 0.5 |
| 1 KiB | 1 | 8 | 50 ms | 2600 | 134 | 0.5 |
| 1 KiB | 1 | 32 | 0 ms | 30000 | 3168 | 0.4 |
| 1 KiB | 1 | 32 | 50 ms | 9800 | 526 | 0.5 |
| 1 KiB | 2 | 2 | 0 ms | 30000 | 545 | 0.1 |
| 1 KiB | 2 | 2 | 50 ms | 800 | 35 | 0.5 |
| 1 KiB | 2 | 8 | 0 ms | 30000 | 1388 | 0.4 |
| 1 KiB | 2 | 8 | 50 ms | 2600 | 143 | 0.5 |
| 1 KiB | 2 | 32 | 0 ms | 30000 | 4848 | 0.1 |
| 1 KiB | 2 | 32 | 50 ms | 9800 | 574 | 0.4 |
| 64 KiB | 1 | 2 | 0 ms | 4096 | 332 | 0.3 |
| 64 KiB | 1 | 2 | 50 ms | 800 | 35 | 0.5 |
| 64 KiB | 1 | 8 | 0 ms | 4096 | 643 | 0.4 |
| 64 KiB | 1 | 8 | 50 ms | 2600 | 143 | 0.3 |
| 64 KiB | 1 | 32 | 0 ms | 4096 | 1810 | 0.3 |
| 64 KiB | 1 | 32 | 50 ms | 4096 | 554 | 0.4 |
| 64 KiB | 2 | 2 | 0 ms | 4096 | 675 | 0.3 |
| 64 KiB | 2 | 2 | 50 ms | 800 | 36 | 0.4 |
| 64 KiB | 2 | 8 | 0 ms | 4096 | 921 | 0.3 |
| 64 KiB | 2 | 8 | 50 ms | 2600 | 143 | 0.4 |
| 64 KiB | 2 | 32 | 0 ms | 4096 | 2342 | 0.2 |
| 64 KiB | 2 | 32 | 50 ms | 4096 | 567 | 0.3 |

### Combined (closed-loop ingress and delivery at once, from empty)

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 2 | 16 | 0 ms | 4067 | 5.9 | 415 | +3628 | 44351 |
| 1 KiB | 1 | 2 | 16 | 50 ms | 4462 | 5.4 | 37 | +4407 | 53148 |
| 1 KiB | 1 | 2 | 64 | 0 ms | 10636 | 11.3 | 327 | +9301 | 122516 |
| 1 KiB | 1 | 2 | 64 | 50 ms | 12418 | 9.9 | 33 | +11084 | 152108 |
| 1 KiB | 1 | 8 | 16 | 0 ms | 3203 | 8.4 | 1145 | +2041 | 24294 |
| 1 KiB | 1 | 8 | 16 | 50 ms | 3444 | 8.9 | 142 | +3211 | 40576 |
| 1 KiB | 1 | 8 | 64 | 0 ms | 8753 | 13.6 | 914 | +6921 | 93169 |
| 1 KiB | 1 | 8 | 64 | 50 ms | 9083 | 13.0 | 131 | +8045 | 106506 |
| 1 KiB | 1 | 32 | 16 | 0 ms | 3343 | 8.4 | 2876 | +350 | 2683 |
| 1 KiB | 1 | 32 | 16 | 50 ms | 4090 | 6.5 | 564 | +3379 | 42557 |
| 1 KiB | 1 | 32 | 64 | 0 ms | 10719 | 10.7 | 2734 | +6936 | 85213 |
| 1 KiB | 1 | 32 | 64 | 50 ms | 10992 | 10.9 | 515 | +9331 | 123326 |
| 1 KiB | 2 | 2 | 16 | 0 ms | 2932 | 18.0 | 500 | +2371 | 27642 |
| 1 KiB | 2 | 2 | 16 | 50 ms | 2852 | 24.4 | 34 | +2787 | 29664 |
| 1 KiB | 2 | 2 | 64 | 0 ms | 7333 | 29.9 | 399 | +6529 | 85234 |
| 1 KiB | 2 | 2 | 64 | 50 ms | 5282 | 23.9 | 32 | +4965 | 59843 |
| 1 KiB | 2 | 8 | 16 | 0 ms | 2555 | 20.3 | 834 | +1693 | 18476 |
| 1 KiB | 2 | 8 | 16 | 50 ms | 2906 | 17.1 | 138 | +2724 | 35172 |
| 1 KiB | 2 | 8 | 64 | 0 ms | 5503 | 38.2 | 610 | +4581 | 56479 |
| 1 KiB | 2 | 8 | 64 | 50 ms | 9800 | 11.5 | 134 | +8838 | 115529 |
| 1 KiB | 2 | 32 | 16 | 0 ms | 3387 | 8.4 | 2993 | +268 | 1825 |
| 1 KiB | 2 | 32 | 16 | 50 ms | 3462 | 7.6 | 567 | +2814 | 35344 |
| 1 KiB | 2 | 32 | 64 | 0 ms | 8841 | 13.1 | 2534 | +5463 | 69360 |
| 1 KiB | 2 | 32 | 64 | 50 ms | 9338 | 12.0 | 518 | +7842 | 107660 |
| 64 KiB | 1 | 2 | 16 | 0 ms | 676 | 170.8 | 133 | +540 | 7320 |
| 64 KiB | 1 | 2 | 16 | 50 ms | 1215 | 76.6 | 32 | +1180 | 14208 |
| 64 KiB | 1 | 2 | 64 | 0 ms | 1607 | 296.5 | 243 | +1362 | 17817 |
| 64 KiB | 1 | 2 | 64 | 50 ms | 2032 | 255.5 | 34 | +1995 | 25798 |
| 64 KiB | 1 | 8 | 16 | 0 ms | 1774 | 23.6 | 1078 | +695 | 8337 |
| 64 KiB | 1 | 8 | 16 | 50 ms | 2150 | 17.0 | 140 | +2008 | 24327 |
| 64 KiB | 1 | 8 | 64 | 0 ms | 2150 | 142.8 | 812 | +1341 | 16355 |
| 64 KiB | 1 | 8 | 64 | 50 ms | 2504 | 105.9 | 133 | +2365 | 28647 |
| 64 KiB | 1 | 32 | 16 | 0 ms | 1651 | 19.8 | 1651 | -1 | 0 |
| 64 KiB | 1 | 32 | 16 | 50 ms | 1939 | 18.8 | 525 | +1413 | 16800 |
| 64 KiB | 1 | 32 | 64 | 0 ms | 1920 | 94.7 | 1853 | +68 | 672 |
| 64 KiB | 1 | 32 | 64 | 50 ms | 2352 | 94.3 | 481 | +1870 | 22753 |
| 64 KiB | 2 | 2 | 16 | 0 ms | 2234 | 20.5 | 494 | +1737 | 21145 |
| 64 KiB | 2 | 2 | 16 | 50 ms | 2576 | 15.0 | 35 | +2538 | 30787 |
| 64 KiB | 2 | 2 | 64 | 0 ms | 2697 | 109.9 | 341 | +2353 | 28799 |
| 64 KiB | 2 | 2 | 64 | 50 ms | 2898 | 110.5 | 33 | +2851 | 35153 |
| 64 KiB | 2 | 8 | 16 | 0 ms | 2081 | 16.1 | 944 | +1134 | 13710 |
| 64 KiB | 2 | 8 | 16 | 50 ms | 2463 | 16.0 | 135 | +2325 | 28443 |
| 64 KiB | 2 | 8 | 64 | 0 ms | 2594 | 88.5 | 627 | +1966 | 24067 |
| 64 KiB | 2 | 8 | 64 | 50 ms | 2929 | 102.0 | 128 | +2796 | 34318 |
| 64 KiB | 2 | 32 | 16 | 0 ms | 1656 | 21.5 | 1656 | -3 | 0 |
| 64 KiB | 2 | 32 | 16 | 50 ms | 1515 | 49.8 | 458 | +1056 | 14485 |
| 64 KiB | 2 | 32 | 64 | 0 ms | 1403 | 175.7 | 940 | +461 | 5941 |
| 64 KiB | 2 | 32 | 64 | 50 ms | 1616 | 107.3 | 370 | +1244 | 15949 |

With two instances and few clients, each instance's batches are smaller, so
the same load makes more, smaller commits; one instance with 16 clients
batches better than two with 8 each. Ingress is not a reason to add
instances on one database; delivery capacity and availability are.

## Paced steady state (open loop)

Does the backlog stay flat at a given total rate? 1 KiB bodies, 64 clients:

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 8 | 64 | 0 ms | 499 | 19.2 | 499 | -1 | 15 |
| 1 KiB | 1 | 8 | 64 | 50 ms | 499 | 23.8 | 134 | +365 | 4421 |
| 1 KiB | 1 | 32 | 64 | 0 ms | 499 | 5.6 | 499 | +0 | 0 |
| 1 KiB | 1 | 32 | 64 | 50 ms | 499 | 21.9 | 499 | +0 | 32 |
| 1 KiB | 2 | 8 | 64 | 0 ms | 499 | 13.7 | 499 | +0 | 0 |
| 1 KiB | 2 | 8 | 64 | 50 ms | 499 | 12.6 | 147 | +352 | 4256 |
| 1 KiB | 2 | 32 | 64 | 0 ms | 499 | 13.9 | 499 | +0 | 0 |
| 1 KiB | 2 | 32 | 64 | 50 ms | 499 | 6.0 | 499 | +0 | 0 |
| 1 KiB | 1 | 8 | 64 | 0 ms | 1997 | 4.9 | 1675 | +319 | 3215 |
| 1 KiB | 1 | 8 | 64 | 50 ms | 1997 | 5.3 | 149 | +1845 | 22224 |
| 1 KiB | 1 | 32 | 64 | 0 ms | 1997 | 5.3 | 1995 | +0 | 0 |
| 1 KiB | 1 | 32 | 64 | 50 ms | 1997 | 21.1 | 542 | +1452 | 17418 |
| 1 KiB | 2 | 8 | 64 | 0 ms | 1997 | 19.1 | 2266 | -272 | 0 |
| 1 KiB | 2 | 8 | 64 | 50 ms | 1997 | 5.7 | 148 | +1845 | 22216 |
| 1 KiB | 2 | 32 | 64 | 0 ms | 1997 | 5.6 | 1993 | +0 | 0 |
| 1 KiB | 2 | 32 | 64 | 50 ms | 1997 | 5.9 | 594 | +1399 | 16864 |
| 1 KiB | 1 | 8 | 64 | 0 ms | 4998 | 5.0 | 2343 | +2604 | 28671 |
| 1 KiB | 1 | 8 | 64 | 50 ms | 4998 | 5.1 | 149 | +4827 | 58232 |
| 1 KiB | 1 | 32 | 64 | 0 ms | 4998 | 4.9 | 4820 | +125 | 825 |
| 1 KiB | 1 | 32 | 64 | 50 ms | 5005 | 4.9 | 595 | +4385 | 52864 |
| 1 KiB | 2 | 8 | 64 | 0 ms | 4998 | 5.9 | 2755 | +2223 | 26359 |
| 1 KiB | 2 | 8 | 64 | 50 ms | 4998 | 5.5 | 149 | +4833 | 58240 |
| 1 KiB | 2 | 32 | 64 | 0 ms | 4998 | 6.0 | 4992 | -4 | 0 |
| 1 KiB | 2 | 32 | 64 | 50 ms | 4998 | 5.9 | 597 | +4395 | 52896 |
| 1 KiB | 1 | 8 | 64 | 0 ms | 9997 | 5.1 | 2000 | +7809 | 93616 |
| 1 KiB | 1 | 8 | 64 | 50 ms | 9997 | 5.0 | 148 | +9692 | 118184 |
| 1 KiB | 1 | 32 | 64 | 0 ms | 9997 | 5.3 | 4483 | +5304 | 57184 |
| 1 KiB | 1 | 32 | 64 | 50 ms | 9997 | 5.1 | 591 | +9239 | 112736 |
| 1 KiB | 2 | 8 | 64 | 0 ms | 9993 | 6.2 | 1642 | +8145 | 98698 |
| 1 KiB | 2 | 8 | 64 | 50 ms | 9997 | 5.2 | 147 | +9684 | 118184 |
| 1 KiB | 2 | 32 | 64 | 0 ms | 9997 | 5.7 | 4206 | +5576 | 62537 |
| 1 KiB | 2 | 32 | 64 | 50 ms | 9997 | 5.9 | 590 | +9237 | 112743 |

At 500 req/s of 64 KiB bodies, one instance, 16 clients:

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 64 KiB | 1 | 8 | 16 | 0 ms | 499 | 15.7 | 499 | +0 | 0 |
| 64 KiB | 1 | 8 | 16 | 50 ms | 499 | 14.6 | 146 | +353 | 4248 |
| 64 KiB | 1 | 32 | 16 | 0 ms | 499 | 17.7 | 500 | -1 | 0 |
| 64 KiB | 1 | 32 | 16 | 50 ms | 499 | 14.9 | 501 | -2 | 16 |

## `synchronous_commit = off` (not durable: a crash can lose acknowledged requests)

Set on the scenario databases only, right after the paced runs:

| body | instances | clients | accepted req/s | p50 ms | p95 ms | p99 ms | non-200 |
|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 16 | 7945 | 2.0 | 2.6 | 2.9 | 0 |
| 1 KiB | 1 | 64 | 23643 | 2.7 | 3.6 | 3.9 | 0 |
| 64 KiB | 1 | 16 | 2418 | 5.8 | 11.1 | 13.8 | 0 |
| 64 KiB | 1 | 64 | 2832 | 19.6 | 50.0 | 85.4 | 0 |

Against the durable ingress in the rounds (6,816 / 21,459 / 2,165 /
2,731 req/s), turning durability off gains 4–17 %: commit flushes are
shared by the batches and are no longer the cost. The relay's measured
configuration keeps it on.


## The static image: musl's allocator, and mimalloc (2026-12-10)

The container image is the relay as a static musl binary on `scratch`. musl's
own `malloc` is known to be slow under many threads, so the three builds were
measured side by side: the same bench client (glibc), the same Postgres 16
container, Linux containers on the same machine (Apple silicon under colima,
`aarch64`), alternating builds, two rounds each, 1 KiB bodies, one instance,
route concurrency 32. The host was shared with other work (load average 7–8),
so read the ranges, not single values.

| relay binary | ingress, 64 clients (req/s) | drain (msg/s) | combined at 8000 req/s (delivered msg/s, backlog) |
|---|---|---|---|
| glibc, dynamic (the old Debian image) | 26,340–39,462 | 22,083–24,675 | 6,531–7,767, flat |
| musl, static, musl's allocator | 17,613–24,298 | **12,378–13,061** | 6,345–7,429, flat |
| musl, static, **mimalloc** (the image) | 22,980–31,142 | 15,927–26,348 | 7,416–7,777, flat |

musl's allocator halves the drain rate in every run; mimalloc brings it back
to glibc's range at the same size (the image is 12.4 MB). At the 8k planning
figure all three keep up; the difference is the headroom. mimalloc is the
binary's global allocator behind the default `mimalloc` feature; the library
never sets one.
## Caveats

- One host for everything: clients, mock, relays and the Postgres VM share
  the same cores, and the host ran other work (one process at a full core,
  load average 4–10). Loopback and virtio hops are far cheaper than a real
  network; with a real network round trip every per-batch cost grows, which
  makes batching matter more, not less.
- The disk's `fdatasync` rate (16,569/s, `pg_test_fsync`) is far above
  every commit rate measured here, so this machine says little about a
  slow-disk server. With group commit the relay needs about one flush per
  1–2 commits and several requests per commit.
- Postgres ran with its stock settings; 64 KiB tails are checkpoint-bound
  (see above).
- The mock destination answers instantly or after a fixed sleep; real
  destinations vary.
