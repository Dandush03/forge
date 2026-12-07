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
> and Postgres runs in a VM. The host was not idle (load average about 10
> from other workloads), and the same scenario measured about 30 % lower late
> in the session than early. Compare rows **within** a table, or use the
> interleaved repetitions below; do not compare across tables run at
> different times.

## Method

- **Harness.** `relay-bench` starts a mock destination (axum on its own
  4-thread runtime, answering `200` after an optional fixed latency). For
  each scenario it creates a fresh database, starts N `forge-relay` release
  processes on it with one `hmac_sha256` route, and drives HMAC-signed
  `POST`s at the route from C client tasks spread over the instances. The
  database is dropped afterwards. Bodies are JSON padded with pseudo-random
  text, so storage compression does not flatter them. Every client
  measurement has a 2 s warm-up and a 10 s window.
- **Ingress.** Deliveries are paused (`paused` on the route's queue) and the
  clients run closed loop: each sends its next request when the previous
  answer arrives. Accepted req/s counts the `200`s started inside the
  window; latency is the client's request time.
- **Drain.** Ingress is stopped. A backlog is enqueued directly while paused
  (the same stored payload ingress writes), then the queue is unpaused.
  Delivered msg/s is measured from the first delivery for up to 10 s, or
  until the backlog is empty. Backlogs are sized so the window does not run
  dry at the expected rate, capped at 30,000 rows or 256 MiB of bodies.
  *Ramp* is the time from unpausing to the first delivery (Forge's
  supervisor ticks every second).
- **Combined.** Ingress and delivery run at once from an empty queue, after
  6 s for Forge's rebalancer to settle the worker shares. Ingress is closed
  loop in the main sweep and paced to a total rate in a supplement.
  *Backlog rows/s* is the change in queue rows over the window: a positive
  value means delivery is not keeping up.
- **Defaults.** Every relay uses `database_max_connections = 10` (the
  default) and retries of 1–5 s. Route concurrency is the regional total,
  which Forge splits across the instances.

## Machine

| | |
|---|---|
| host | Apple M5 Max, 18 cores (6 performance + 12 efficiency), 48 GiB RAM |
| OS | macOS 27.2.1; `uname -a`: `Darwin 27.2.0 Darwin Kernel Version 27.2.0: Wed Oct 14 23:47:58 PDT 2026; root:xnu-13432.41.4~25/RELEASE_ARM64_T6050 arm64` |
| VM | colima (macOS Virtualization.Framework, virtiofs), aarch64, 14 vCPU, 24 GiB, Ubuntu 24.04.4, kernel 6.8.0-117, Docker 29.5.2 |
| Postgres | `postgres:16` image, PostgreSQL 16.16 (Debian 16.16-1.pgdg13+1), data on the VM's overlay disk (no host mount) |
| Postgres container limits | none (`NanoCpus=0`, `CpuQuota=0`, `Memory=0`, `shm` 64 MiB): bounded only by the VM |
| Postgres settings | stock: `fsync=on`, `synchronous_commit=on`, `wal_sync_method=fdatasync`, `full_page_writes=on`, `shared_buffers=128MB`, `max_connections=100` |
| relay | release profile (`lto = "thin"`, `codegen-units = 1`), rustc 1.98.0, running natively on the host |

## Commands

```sh
export DOCKER_HOST=unix://$HOME/.colima/default/docker.sock
docker run -d --name relay-bench-pg -e POSTGRES_PASSWORD=postgres \
  -p 127.0.0.1:55433:5432 postgres:16
cargo build --release -p forge-relay --bin forge-relay --example relay-bench
export BENCH_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55433/postgres
B=target/release/examples/relay-bench

# main sweep: every table under "Results"
$B

# supplements
BENCH_DB_POOL=40 BENCH_MODES=ingress BENCH_INSTANCES=1 $B
BENCH_DB_POOL=40 BENCH_MODES=drain BENCH_ROUTE_CONCURRENCY=8,32 $B
BENCH_DB_POOL=40 BENCH_MODES=combined BENCH_BODY_BYTES=1024 BENCH_INSTANCES=1 \
  BENCH_ROUTE_CONCURRENCY=8,32 BENCH_CLIENTS=16 $B
BENCH_RATE=200 BENCH_MODES=combined BENCH_INSTANCES=1 BENCH_CLIENTS=16 $B
BENCH_RATE=500 BENCH_MODES=combined BENCH_BODY_BYTES=1024 BENCH_CLIENTS=16 $B
BENCH_SYNC_COMMIT=off BENCH_MODES=ingress BENCH_INSTANCES=1 $B
BENCH_SYNC_COMMIT=off BENCH_MODES=drain BENCH_INSTANCES=1 \
  BENCH_ROUTE_CONCURRENCY=8 BENCH_LATENCY_MS=0 $B

# interleaved repetitions: three rounds, each running ingress then drain for
# (sync on, pool 10), (sync off, pool 10), (sync on, pool 40)
export BENCH_BODY_BYTES=1024 BENCH_INSTANCES=1 BENCH_CLIENTS=16 \
  BENCH_ROUTE_CONCURRENCY=32 BENCH_LATENCY_MS=0
for round in 1 2 3; do
  for v in "on 10" "off 10" "on 40"; do
    set -- $v
    for mode in ingress drain; do
      BENCH_SYNC_COMMIT=$1 BENCH_DB_POOL=$2 BENCH_MODES=$mode $B
    done
  done
done

docker rm -f relay-bench-pg
```

## Results (main sweep: `fsync` on, `synchronous_commit` on, pool 10)

### Ingress (deliveries paused)

| body | instances | clients | accepted req/s | p50 ms | p95 ms | p99 ms | non-200 |
|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 16 | 1926 | 8.2 | 10.0 | 11.3 | 0 |
| 1 KiB | 1 | 64 | 1935 | 32.6 | 37.6 | 40.4 | 0 |
| 1 KiB | 2 | 16 | 2786 | 5.6 | 7.2 | 8.3 | 0 |
| 1 KiB | 2 | 64 | 2728 | 22.4 | 26.9 | 32.0 | 0 |
| 64 KiB | 1 | 16 | 859 | 16.4 | 35.0 | 47.8 | 0 |
| 64 KiB | 1 | 64 | 914 | 64.7 | 83.8 | 165.6 | 0 |
| 64 KiB | 2 | 16 | 1060 | 11.2 | 16.3 | 63.5 | 0 |
| 64 KiB | 2 | 64 | 1133 | 47.4 | 68.3 | 248.2 | 0 |

### Drain (ingress stopped, prefilled backlog)

| body | instances | route concurrency | destination latency | backlog | delivered msg/s | ramp s |
|---|---|---|---|---|---|---|
| 1 KiB | 1 | 2 | 0 ms | 30000 | 242 | 0.1 |
| 1 KiB | 1 | 2 | 50 ms | 800 | 33 | 0.2 |
| 1 KiB | 1 | 8 | 0 ms | 30000 | 642 | 0.7 |
| 1 KiB | 1 | 8 | 50 ms | 2600 | 126 | 0.2 |
| 1 KiB | 1 | 32 | 0 ms | 30000 | 644 | 0.9 |
| 1 KiB | 1 | 32 | 50 ms | 9800 | 478 | 0.2 |
| 1 KiB | 2 | 2 | 0 ms | 30000 | 320 | 0.1 |
| 1 KiB | 2 | 2 | 50 ms | 800 | 34 | 0.2 |
| 1 KiB | 2 | 8 | 0 ms | 30000 | 835 | 0.4 |
| 1 KiB | 2 | 8 | 50 ms | 2600 | 129 | 0.1 |
| 1 KiB | 2 | 32 | 0 ms | 30000 | 1126 | 0.5 |
| 1 KiB | 2 | 32 | 50 ms | 9800 | 529 | 0.2 |
| 64 KiB | 1 | 2 | 0 ms | 4096 | 252 | 0.1 |
| 64 KiB | 1 | 2 | 50 ms | 800 | 33 | 0.2 |
| 64 KiB | 1 | 8 | 0 ms | 4096 | 572 | 0.1 |
| 64 KiB | 1 | 8 | 50 ms | 2600 | 128 | 0.1 |
| 64 KiB | 1 | 32 | 0 ms | 4096 | 567 | 0.1 |
| 64 KiB | 1 | 32 | 50 ms | 4096 | 498 | 0.2 |
| 64 KiB | 2 | 2 | 0 ms | 4096 | 246 | 0.1 |
| 64 KiB | 2 | 2 | 50 ms | 800 | 33 | 0.1 |
| 64 KiB | 2 | 8 | 0 ms | 4096 | 594 | 0.1 |
| 64 KiB | 2 | 8 | 50 ms | 2600 | 130 | 0.1 |
| 64 KiB | 2 | 32 | 0 ms | 4096 | 784 | 0.1 |
| 64 KiB | 2 | 32 | 50 ms | 4096 | 505 | 0.2 |

### Combined (closed-loop ingress and delivery at once, from empty)

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 2 | 16 | 0 ms | 1970 | 10.2 | 85 | +1884 | 22749 |
| 1 KiB | 1 | 2 | 16 | 50 ms | 2190 | 9.1 | 27 | +2161 | 25951 |
| 1 KiB | 1 | 2 | 64 | 0 ms | 2208 | 33.6 | 23 | +2182 | 26271 |
| 1 KiB | 1 | 2 | 64 | 50 ms | 2199 | 35.1 | 14 | +2182 | 26349 |
| 1 KiB | 1 | 8 | 16 | 0 ms | 1554 | 12.4 | 266 | +1287 | 15489 |
| 1 KiB | 1 | 8 | 16 | 50 ms | 1966 | 10.3 | 106 | +1860 | 22361 |
| 1 KiB | 1 | 8 | 64 | 0 ms | 1994 | 39.0 | 84 | +1909 | 23043 |
| 1 KiB | 1 | 8 | 64 | 50 ms | 2056 | 36.9 | 55 | +1999 | 23920 |
| 1 KiB | 1 | 32 | 16 | 0 ms | 787 | 25.1 | 532 | +255 | 3078 |
| 1 KiB | 1 | 32 | 16 | 50 ms | 1259 | 18.4 | 359 | +899 | 10885 |
| 1 KiB | 1 | 32 | 64 | 0 ms | 1418 | 62.4 | 238 | +1179 | 14417 |
| 1 KiB | 1 | 32 | 64 | 50 ms | 1741 | 44.4 | 198 | +1541 | 18588 |
| 1 KiB | 2 | 2 | 16 | 0 ms | 2790 | 7.3 | 125 | +2661 | 31966 |
| 1 KiB | 2 | 2 | 16 | 50 ms | 2761 | 12.6 | 29 | +2730 | 32852 |
| 1 KiB | 2 | 2 | 64 | 0 ms | 3068 | 27.8 | 32 | +3033 | 36572 |
| 1 KiB | 2 | 2 | 64 | 50 ms | 3096 | 26.1 | 18 | +3076 | 36908 |
| 1 KiB | 2 | 8 | 16 | 0 ms | 2017 | 10.3 | 355 | +1660 | 20005 |
| 1 KiB | 2 | 8 | 16 | 50 ms | 2464 | 9.0 | 113 | +2349 | 28269 |
| 1 KiB | 2 | 8 | 64 | 0 ms | 2508 | 29.7 | 106 | +2399 | 28722 |
| 1 KiB | 2 | 8 | 64 | 50 ms | 2594 | 34.5 | 64 | +2527 | 30529 |
| 1 KiB | 2 | 32 | 16 | 0 ms | 976 | 21.2 | 667 | +309 | 3725 |
| 1 KiB | 2 | 32 | 16 | 50 ms | 1744 | 12.8 | 410 | +1333 | 16230 |
| 1 KiB | 2 | 32 | 64 | 0 ms | 1869 | 70.5 | 315 | +1552 | 18646 |
| 1 KiB | 2 | 32 | 64 | 50 ms | 2428 | 32.4 | 247 | +2179 | 26312 |
| 64 KiB | 1 | 2 | 16 | 0 ms | 805 | 42.7 | 41 | +763 | 9459 |
| 64 KiB | 1 | 2 | 16 | 50 ms | 896 | 31.7 | 21 | +875 | 10549 |
| 64 KiB | 1 | 2 | 64 | 0 ms | 992 | 77.1 | 11 | +980 | 11914 |
| 64 KiB | 1 | 2 | 64 | 50 ms | 996 | 111.1 | 8 | +989 | 12040 |
| 64 KiB | 1 | 8 | 16 | 0 ms | 796 | 24.5 | 159 | +637 | 7624 |
| 64 KiB | 1 | 8 | 16 | 50 ms | 842 | 26.0 | 81 | +760 | 9323 |
| 64 KiB | 1 | 8 | 64 | 0 ms | 919 | 94.9 | 40 | +878 | 10585 |
| 64 KiB | 1 | 8 | 64 | 50 ms | 931 | 77.0 | 32 | +899 | 10989 |
| 64 KiB | 1 | 32 | 16 | 0 ms | 458 | 41.2 | 336 | +120 | 1473 |
| 64 KiB | 1 | 32 | 16 | 50 ms | 598 | 32.7 | 262 | +335 | 4065 |
| 64 KiB | 1 | 32 | 64 | 0 ms | 825 | 87.8 | 144 | +682 | 8234 |
| 64 KiB | 1 | 32 | 64 | 50 ms | 834 | 111.5 | 117 | +717 | 8648 |
| 64 KiB | 2 | 2 | 16 | 0 ms | 1306 | 18.9 | 79 | +1225 | 15097 |
| 64 KiB | 2 | 2 | 16 | 50 ms | 1341 | 21.6 | 24 | +1303 | 16238 |
| 64 KiB | 2 | 2 | 64 | 0 ms | 1386 | 58.2 | 16 | +1369 | 16322 |
| 64 KiB | 2 | 2 | 64 | 50 ms | 1438 | 194.7 | 11 | +1426 | 17407 |
| 64 KiB | 2 | 8 | 16 | 0 ms | 1081 | 20.7 | 241 | +841 | 10164 |
| 64 KiB | 2 | 8 | 16 | 50 ms | 1325 | 17.6 | 98 | +1227 | 14857 |
| 64 KiB | 2 | 8 | 64 | 0 ms | 1373 | 120.7 | 62 | +1311 | 15960 |
| 64 KiB | 2 | 8 | 64 | 50 ms | 1331 | 72.7 | 42 | +1287 | 15910 |
| 64 KiB | 2 | 32 | 16 | 0 ms | 521 | 49.4 | 400 | +120 | 1470 |
| 64 KiB | 2 | 32 | 16 | 50 ms | 693 | 50.5 | 290 | +402 | 4969 |
| 64 KiB | 2 | 32 | 64 | 0 ms | 831 | 152.3 | 147 | +681 | 8328 |
| 64 KiB | 2 | 32 | 64 | 50 ms | 700 | 183.2 | 101 | +597 | 7543 |

## Supplements

### `database_max_connections = 40`

Run right after the main sweep.

| body | instances | clients | accepted req/s | p50 ms | p95 ms | p99 ms | non-200 |
|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 16 | 2093 | 7.4 | 9.7 | 11.7 | 0 |
| 1 KiB | 1 | 64 | 2535 | 23.1 | 38.0 | 58.1 | 0 |
| 64 KiB | 1 | 16 | 666 | 22.1 | 35.2 | 72.1 | 0 |
| 64 KiB | 1 | 64 | 810 | 75.4 | 115.8 | 138.4 | 0 |

| body | instances | route concurrency | destination latency | backlog | delivered msg/s | ramp s |
|---|---|---|---|---|---|---|
| 1 KiB | 1 | 8 | 0 ms | 30000 | 455 | 0.9 |
| 1 KiB | 1 | 8 | 50 ms | 2600 | 126 | 0.6 |
| 1 KiB | 1 | 32 | 0 ms | 30000 | 1134 | 0.6 |
| 1 KiB | 1 | 32 | 50 ms | 9800 | 460 | 0.6 |
| 1 KiB | 2 | 8 | 0 ms | 30000 | 524 | 0.6 |
| 1 KiB | 2 | 8 | 50 ms | 2600 | 125 | 0.6 |
| 1 KiB | 2 | 32 | 0 ms | 30000 | 1051 | 1.0 |
| 1 KiB | 2 | 32 | 50 ms | 9800 | 461 | 0.6 |
| 64 KiB | 1 | 8 | 0 ms | 4096 | 295 | 0.5 |
| 64 KiB | 1 | 8 | 50 ms | 2600 | 122 | 0.7 |
| 64 KiB | 1 | 32 | 0 ms | 4096 | 594 | 0.5 |
| 64 KiB | 1 | 32 | 50 ms | 4096 | 375 | 0.7 |
| 64 KiB | 2 | 8 | 0 ms | 4096 | 336 | 0.6 |
| 64 KiB | 2 | 8 | 50 ms | 2600 | 118 | 0.6 |
| 64 KiB | 2 | 32 | 0 ms | 4096 | 408 | 0.5 |
| 64 KiB | 2 | 32 | 50 ms | 4096 | 379 | 0.6 |

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 8 | 16 | 0 ms | 1683 | 21.4 | 306 | +1375 | 17365 |
| 1 KiB | 1 | 8 | 16 | 50 ms | 1905 | 16.2 | 105 | +1795 | 22137 |
| 1 KiB | 1 | 32 | 16 | 0 ms | 1000 | 25.4 | 706 | +292 | 3683 |
| 1 KiB | 1 | 32 | 16 | 50 ms | 1621 | 19.0 | 395 | +1220 | 15083 |

### Paced ingress (open loop), default pool

Does the backlog grow at a given steady rate? At 200 req/s in total, on one
instance:

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 2 | 16 | 0 ms | 200 | 19.8 | 168 | +30 | 349 |
| 1 KiB | 1 | 2 | 16 | 50 ms | 200 | 11.5 | 33 | +166 | 2002 |
| 1 KiB | 1 | 8 | 16 | 0 ms | 200 | 35.1 | 200 | -2 | 0 |
| 1 KiB | 1 | 8 | 16 | 50 ms | 200 | 15.4 | 126 | +73 | 908 |
| 1 KiB | 1 | 32 | 16 | 0 ms | 200 | 41.8 | 200 | -1 | 0 |
| 1 KiB | 1 | 32 | 16 | 50 ms | 200 | 39.3 | 201 | -1 | 0 |
| 64 KiB | 1 | 2 | 16 | 0 ms | 186 | 211.1 | 60 | +125 | 1498 |
| 64 KiB | 1 | 2 | 16 | 50 ms | 198 | 136.6 | 24 | +174 | 2086 |
| 64 KiB | 1 | 8 | 16 | 0 ms | 200 | 115.7 | 164 | +35 | 356 |
| 64 KiB | 1 | 8 | 16 | 50 ms | 200 | 104.9 | 92 | +109 | 1305 |
| 64 KiB | 1 | 32 | 16 | 0 ms | 193 | 158.8 | 175 | +17 | 166 |
| 64 KiB | 1 | 32 | 16 | 50 ms | 193 | 166.0 | 170 | +23 | 249 |

At 500 req/s in total, with 1 KiB bodies:

| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |
|---|---|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 2 | 16 | 0 ms | 499 | 31.0 | 123 | +374 | 4492 |
| 1 KiB | 1 | 2 | 16 | 50 ms | 499 | 27.1 | 30 | +468 | 5633 |
| 1 KiB | 1 | 8 | 16 | 0 ms | 494 | 55.4 | 255 | +238 | 2709 |
| 1 KiB | 1 | 8 | 16 | 50 ms | 493 | 57.9 | 116 | +376 | 4536 |
| 1 KiB | 1 | 32 | 16 | 0 ms | 444 | 70.9 | 301 | +142 | 1646 |
| 1 KiB | 1 | 32 | 16 | 50 ms | 497 | 45.2 | 295 | +202 | 2228 |
| 1 KiB | 2 | 2 | 16 | 0 ms | 499 | 35.7 | 135 | +364 | 4321 |
| 1 KiB | 2 | 2 | 16 | 50 ms | 499 | 14.4 | 31 | +468 | 5628 |
| 1 KiB | 2 | 8 | 16 | 0 ms | 499 | 14.5 | 423 | +76 | 799 |
| 1 KiB | 2 | 8 | 16 | 50 ms | 499 | 9.6 | 125 | +374 | 4504 |
| 1 KiB | 2 | 32 | 16 | 0 ms | 499 | 28.9 | 499 | -2 | 0 |
| 1 KiB | 2 | 32 | 16 | 50 ms | 499 | 17.7 | 447 | +51 | 576 |

### `synchronous_commit = off` (not durable: a crash can lose acknowledged requests)

Set on the scenario databases only; everything else is as in the main sweep.
These ran late in the session, so compare them with the interleaved
repetitions below, not with the main sweep.

| body | instances | clients | accepted req/s | p50 ms | p95 ms | p99 ms | non-200 |
|---|---|---|---|---|---|---|---|
| 1 KiB | 1 | 16 | 1437 | 10.9 | 13.5 | 15.5 | 0 |
| 1 KiB | 1 | 64 | 1331 | 44.8 | 69.2 | 93.5 | 0 |
| 64 KiB | 1 | 16 | 542 | 25.2 | 52.1 | 103.5 | 0 |
| 64 KiB | 1 | 64 | 582 | 105.9 | 143.1 | 219.5 | 0 |

| body | instances | route concurrency | destination latency | backlog | delivered msg/s | ramp s |
|---|---|---|---|---|---|---|
| 1 KiB | 1 | 8 | 0 ms | 30000 | 547 | 0.7 |
| 64 KiB | 1 | 8 | 0 ms | 4096 | 339 | 0.5 |

### Interleaved repetitions (the comparisons that matter)

1 KiB bodies, one instance, 16 clients, route concurrency 32, 0 ms
destination latency. Ingress is in accepted req/s and drain in delivered
msg/s. Each round runs the three variants back to back, so host drift
affects them alike.

| round | ingress: sync on, pool 10 | ingress: sync off, pool 10 | ingress: sync on, pool 40 | drain: sync on, pool 10 | drain: sync off, pool 10 | drain: sync on, pool 40 |
|---|---|---|---|---|---|---|
| 1 | 1267 | 1471 | 1996 | 480 | 492 | 1054 |
| 2 | 1342 | 1392 | 1939 | 461 | 475 | 1047 |
| 3 | 1378 | 1400 | 2068 | 455 | 500 | 1110 |

## What limits the numbers

1. **The relay's connection pool: the bottleneck found.** Ingress and every
   delivery worker of a process share one Forge pool
   (`database_max_connections`, default 10), and a delivery costs several
   short round trips (claim, heartbeats, the job read, finalize). With 32
   slots on one instance and the default pool, drain stays at about
   460 msg/s, no more than with 8 slots; with 40 connections it reaches
   about 1,070, consistently across the three rounds. Ingress on one
   instance is flat from 16 to 64 clients at the default pool and rises
   about 50 % with 40 connections. In the combined runs the two sides
   starve each other: under saturating ingress, 2 delivery slots deliver
   8–85 msg/s where a pure drain gets 33–250, and 32 slots take connections
   away from ingress. This is configuration, not a code defect, so the code is
   unchanged. The crate README's "Sizing the pool" section says to size the
   pool to the instance's share of delivery slots plus ingress headroom,
   keeping the total under the server's `max_connections`.
2. **Commit latency matters less than expected.** `synchronous_commit = off`
   moved ingress by about 7 % and drain by about 5 % in the repetitions. At
   these rates the pool, not the WAL flush, is the limit, and Postgres groups
   concurrent commits into one flush.
3. **Destination latency.** With a 50 ms destination, drain approaches the
   ceiling `concurrency / latency`: 2 slots give 33 of 40 msg/s, 8 give about
   126 of 160, and 32 give about 480 of 640 until the pool caps them.
4. **Body size.** 64 KiB bodies halve ingress (stored as hex, about 128 KiB
   of JSONB per row, plus TOAST) and lower drain at high concurrency.
5. **A second instance** brings a second pool and runtime: ingress rises
   about 40 % (1 KiB) and drain up to about 75 % at concurrency 32, on the
   same database.
6. **One host for everything.** Clients, mock, relays and the Postgres VM
   compete for the same cores, the host carried other load, and the loopback
   and virtio hops are far cheaper than a real network.

## Reading it

- **Ingress** at the defaults commits about 1,300–1,950 req/s of 1 KiB per
  instance on this laptop (p99 11–21 ms with 16 clients) and about
  860–1,130 req/s of 64 KiB, with no request refused.
- **Delivery** at the defaults reaches about 640 msg/s per instance for a
  fast destination at concurrency 8, and `concurrency / latency` for a slow
  one.
- **Steady state:** at 200 req/s of 1 KiB, one instance keeps the backlog
  flat with concurrency 8 and a fast destination, or with concurrency 32 and
  a 50 ms one. At 500 req/s it takes two instances with concurrency 32. Below
  those settings the backlog grows by the difference and drains later, which
  is the queue doing its job, not a failure.
