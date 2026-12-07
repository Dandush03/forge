# forge-relay

A durable public queue server built on [`forge-jobs`](../forge-jobs/): it
accepts an HTTP request, verifies it, stores it durably in Postgres, and
forwards it to a fixed destination until the destination accepts it.

forge-relay serves a list of configured **routes**. Each route is one public
path with its own verifier, its own Forge queue and one destination fixed at
startup. A request is acknowledged with `200` only once its exact bytes, and
the request headers the route keeps, are committed to the region's Postgres
queue in one enqueue. Forge workers then forward them, unchanged, to the
route's destination. A delivered job is deleted; an undelivered one is never
dropped, whatever the attempt count or age.

The relay never interprets the content it carries, and nothing in a request
can choose another route, queue or destination. Every provider-specific
detail (header names, signature prefixes, handshake parameters) is
configuration. Examples of real provider integrations live in the projects
that consume the relay.

## What it is, and what it is not

It is:

- a **durable acknowledgement point**: `200` means the request is committed
  to Postgres (with `fsync` and `synchronous_commit` as the server sets
  them);
- a **forwarder with retries**: each stored request is POSTed to its route's
  one destination until that destination answers `2xx`;
- **at-least-once**: a crash between the destination's `2xx` and the job's
  deletion, a failover between regions, or a sender's own retry can deliver
  the same bytes more than once. Every destination must tolerate duplicates.

It is not:

- **a message history**: a delivered request is deleted, with its headers and
  error history. Nothing can be replayed after delivery.
- **a broker with consumers**: there are no topics, subscriptions or pull
  API. Each route has exactly one push destination.
- **ordered**: deliveries run concurrently (`concurrency` slots per region),
  retries reschedule individual jobs, and regions drain independently. No
  ordering is guaranteed, not even per route.
- **a transformer**: the body and the allow-listed headers are forwarded
  byte for byte; nothing is parsed, filtered or rewritten.

## Architecture

```text
                       ┌──────────────────────── one relay process ─────────────────────────┐
  sender               │                                                                     │
  POST <route.path> ──►│ public listener ─► body limit ─► verifier ─► enqueue ──► 200        │
  GET  <route.path> ──►│   (routes,          (413)         (403)       │ (503 if not       │
                       │   /livez, /readyz)                            │  committed)        │
                       │                                               ▼                    │
                       │                                  ┌── Postgres (this region) ──┐    │
                       │                                  │ sync_queue: one row per    │    │
                       │                                  │ request, on the route's    │    │
                       │                                  │ queue                      │    │
                       │                                  └────────────┬───────────────┘    │
                       │                                               │ claim (LISTEN/NOTIFY│
                       │  Forge workers (route concurrency, split      │  wake + poll)      │
                       │  across the region's live instances) ◄────────┘                    │
                       │       │ POST exact bytes + stored headers, Host = forward_host     │
                       │       ▼                                                            │
                       │  destination_url (fixed per route)                                 │
                       │       2xx ─► row deleted in the finalize transaction               │
                       │       else ─► row rescheduled (backoff, Retry-After, never dead)   │
                       │                                                                     │
                       │ ops listener (optional, private): GET /metrics with a bearer token  │
                       └─────────────────────────────────────────────────────────────────────┘
```

Each process serves ingress and runs workers. Every process of a region
shares that region's database and nothing else; regions never exchange rows.

## Run

```sh
export FORGE_RELAY_CONFIG=/etc/forge-relay/relay.toml
export FORGE_RELAY_DATABASE_URL=postgres://relay:…@db-a.internal/relay
export ORDERS_SECRET=…          # whatever variables relay.toml names
cargo run -p forge-relay --release
```

Or as a container, built from the repository root, with the routes file
mounted at `/etc/forge-relay/relay.toml`:

```sh
docker build -f crates/forge-relay/Dockerfile -t forge-relay .
```

The binary migrates Forge's schema on start (as every Forge consumer does), so
the database user needs DDL rights on its own database.

## Configuration

Read once at startup from the TOML file named by `FORGE_RELAY_CONFIG`. The
file never holds a secret: every secret is named by the environment variable
that carries it (`secret_env = "ORDERS_SECRET"`, as forge-jobs'
`queue_database.toml` does with `password_env`); a literal secret key is an
unknown field and refused. Secrets are redacted from `Debug` and never logged,
and parse errors never quote the file. Unknown keys anywhere are refused.

Four global settings can be overridden from the environment, and the
environment wins: `FORGE_RELAY_LISTEN`, `FORGE_RELAY_DATABASE_URL`,
`FORGE_RELAY_OPS_LISTEN`, `FORGE_RELAY_OPS_TOKEN`. Nothing else is read from
the environment except the variables the file names (and `RUST_LOG`).

```toml
listen = "0.0.0.0:8080"
database_url_env = "RELAY_DATABASE_URL"
ops_listen = "10.0.0.5:9090"          # private network only
ops_token_env = "RELAY_OPS_TOKEN"

[[route]]
name = "orders"
path = "/in/orders"
destination_url = "https://app.internal/hooks/orders"
forward_host = "app.example.com"       # the Host the destination expects
forward_headers = ["content-type", "x-signature"]
max_body_bytes = 1048576
concurrency = 4
retry = { base_secs = 5, max_secs = 300, client_error_secs = 900 }
verifier = { kind = "hmac_sha256", header = "x-signature", prefix = "sha256=", encoding = "hex", secret_env = "ORDERS_SECRET" }
challenge = { kind = "query_echo", method = "GET", require = { "mode" = "subscribe" }, token_param = "token", token_env = "ORDERS_HANDSHAKE_TOKEN", echo_param = "echo" }

[[route]]
name = "billing"
path = "/in/billing"
destination_url = "https://app.internal/hooks/billing"
forward_headers = ["content-type", "x-event-type"]
verifier = { kind = "bearer", secret_env = "BILLING_TOKEN" }
```

### Global settings

| key | default | validation | meaning |
|-----|---------|------------|---------|
| `listen` | `0.0.0.0:8080` | a socket address; `FORGE_RELAY_LISTEN` overrides | public listener: the routes, `/livez`, `/readyz` |
| `database_url_env` | — | the URL is required: from `FORGE_RELAY_DATABASE_URL`, else from the variable this names | this region's Postgres |
| `database_max_connections` | `10` | positive | Forge storage pool of this process, shared by ingress and every worker (see [Sizing the pool](#sizing-the-pool)) |
| `enqueue_timeout_secs` | `5` | positive | ingress answers `503` when the enqueue has not committed by then |
| `readiness_timeout_secs` | `2` | — | deadline of the `/readyz` probe (and of acquiring its connection) |
| `shutdown_timeout_secs` | `30` | — | how long shutdown waits for in-flight deliveries |
| `ops_listen` | unset | a socket address; `FORGE_RELAY_OPS_LISTEN` overrides | private listener for `/metrics` |
| `ops_token_env` | unset | the token (from `FORGE_RELAY_OPS_TOKEN`, else this variable) is required with `ops_listen` and at least 16 characters; naming an unset variable is an error | bearer token of the ops listener |
| `[[route]]` | — | at least one; names and paths unique | the routes |

### Route settings (`[[route]]`)

| key | default | validation | meaning |
|-----|---------|------------|---------|
| `name` | required | 1–64 chars of `a-z 0-9 _ -`, starting with a letter or digit; unique | also the Forge queue name and the metrics `route` label |
| `path` | required | starts with `/`, ≤ 256 chars, only letters, digits and `/ - _ . ~`, no empty segment (no parameters or wildcards); unique; not `/livez`, `/readyz` or `/metrics` (any case, trailing `/` ignored) | public path: `POST` is ingress, `GET` the optional challenge |
| `destination_url` | required | `http` or `https` with a host | the one forwarding target; never taken from a request |
| `forward_host` | the destination's host | a non-empty header value | `Host` sent with every forward |
| `forward_headers` | required (may be `[]`) | valid names, no duplicates (case-insensitive); never `host`, `content-length`, `transfer-encoding`, `connection`, `keep-alive`, `proxy-connection`, `te`, `trailer`, `upgrade`, `expect`; a `bearer` route may not list `authorization` | request headers stored with the body and forwarded, in this order |
| `max_body_bytes` | `1048576` (1 MiB) | positive | largest accepted body, enforced before buffering |
| `concurrency` | `2` | 1–64 | the route's delivery slots **per region** (its queue's Forge `max_workers`) |
| `connect_timeout_secs` | `5` | positive | destination connect deadline |
| `request_timeout_secs` | `20` | positive | destination total deadline per attempt |
| `retry.base_secs` | `5` | positive, ≤ `retry.max_secs` | first transient delay |
| `retry.max_secs` | `300` | ≥ `retry.base_secs` | cap of the transient curve and of `Retry-After` |
| `retry.client_error_secs` | `900` | positive | delay after a `3xx` or non-`429` `4xx` |
| `verifier` | required | one of the kinds below | request authentication |
| `allow_unauthenticated` | `false` | `true` exactly when the verifier is `none` | explicit opt-in to an open route |
| `challenge` | none | one of the kinds below | optional `GET` handshake |

Startup fails, with a message naming the key and never a value, whenever one
of these rules is broken or a named secret variable is unset or empty.

### Verifier kinds

A closed set of generic mechanisms; every comparison is constant time. No
field has a provider-specific default.

| `kind` | fields | accepts a request when |
|--------|--------|------------------------|
| `hmac_sha256` | `header` (required), `prefix` (default `""`), `encoding` = `hex` \| `base64` (default `hex`), `secret_env` | `header` has exactly one value, equal to `prefix` + HMAC-SHA256 of the exact body under the secret. Hex is case-insensitive; base64 padding is optional |
| `bearer` | `secret_env` | `Authorization: Bearer <token>` (or `bearer`) equals the secret |
| `none` | — | always. Only with `allow_unauthenticated = true`, and logged at `WARN` at every start |

The verifier authenticates the sender to the relay. If the destination must
authenticate the original sender too, forward the signature header (as in
the `hmac_sha256` example) and let the destination check it.

### Challenge kinds

| `kind` | fields | `GET <path>` answers |
|--------|--------|----------------------|
| `query_echo` | `method` (default and only value `GET`), `require` (table of parameter = exact value, default `{}`), `token_param`, `token_env`, `echo_param` | `200 text/plain; charset=utf-8` (with `X-Content-Type-Options: nosniff`) whose body is the value of `echo_param`, when every `require` parameter has its value, `token_param` equals the token (constant time) and `echo_param` is non-empty; else `403` |

Every parameter the challenge reads must appear exactly once (a repeated one
is refused), names and values are compared after percent-decoding, and other
parameters are ignored. `require`, `token_param` and `echo_param` must name
distinct, non-empty parameters. A route without a challenge answers `GET`
with `405`.

Any provider handshake of the form "echo parameter X when parameters A, B
hold these values and parameter T is our shared token" is expressible: for
example `require = { "handshake.mode" = "subscribe" }`,
`token_param = "handshake.token"`, `echo_param = "handshake.echo"` (dotted
names are ordinary parameter names).

## Response contract

### Public listener

Nothing else is mounted on it.

| request | response |
|---------|----------|
| `POST <path>`, body ≤ `max_body_bytes`, accepted by the route's verifier | `200` only after the enqueue on the route's queue committed |
| same, refused by the verifier | `403`, nothing enqueued |
| same, body over the limit | `413`, nothing enqueued (bounded before buffering) |
| same, body could not be read | the body extractor's status (e.g. `400`), nothing enqueued |
| same, storage refused it or did not commit within `enqueue_timeout_secs` | `503`, no claim of acceptance (the insert may still commit afterwards: a sender retry can then duplicate it) |
| `GET <path>` | the route's challenge, or `405` without one |
| another method on `<path>` | `405` |
| `GET /livez` | `200` while the process serves requests |
| `GET /readyz` | `200` when the regional database accepts a write, else `503` |
| any other path | `404` |

### Stored payload

One Forge job per request, kind `forge_relay.request`, on the queue named
after the route:

```json
{"v": 2, "body_hex": "<the exact bytes, lower-case hex>",
 "headers": [{"name": "content-type", "value_hex": "…"},
             {"name": "x-signature", "value_hex": "…"}]}
```

Only the headers in `forward_headers` are stored, in that order, one entry per
value (a repeated header keeps every value). Hex is lossless for any byte
sequence (header values included) and decodes to the identical bytes; it
doubles the stored size for as long as the job is undelivered.

### Forwarding and destination answers

The worker resolves the route from the queue the job is on, never from the
payload. Each attempt POSTs the stored bytes to the route's `destination_url`
with the stored headers and `Host: <forward_host>` (or the destination's own
host). Redirects are never followed and environment proxies are ignored. The
destination's response body is never read.

| destination answer | outcome | stored reason |
|--------------------|---------|---------------|
| `2xx` | the job row is deleted atomically under Forge's ownership guard | — |
| `429` | retried after `Retry-After` (seconds or HTTP date), at least 1 s and at most `retry.max_secs`; the backoff curve when absent or unparseable | `http_429` |
| `5xx` | retried after the backoff curve | `http_5xx` code, e.g. `http_503` |
| timeout (connect or total) | retried after the backoff curve | `timeout` |
| connection refused, reset, DNS failure | retried after the backoff curve | `connect` |
| other transport error | retried after the backoff curve | `transport` |
| `3xx` (not followed), other `4xx` (`400`, `401`, `403`, `404`, `413` …), `1xx` | retried after `retry.client_error_secs`, with an `ERROR` log naming the status: a configuration problem to correct | `http_<status>` |
| stored payload unreadable (e.g. an unknown payload version) | retried after `retry.client_error_secs`, with an `ERROR` log | `payload_invalid` |

### Retry and backoff

The backoff curve is `min(retry.base_secs × 2^(attempt − 1), retry.max_secs)`
with `attempt` counting from 1 (defaults: 5 s, 10 s, 20 s … capped at 300 s).
A `Retry-After` delays only that job; the queue is never cooled down. No
attempt count or age discards a job: every route's queue has the Forge
policy `delete_on_success().never_dead()`. The queue's own Forge backoff
(used when Forge's reaper revives a job whose worker died) is set to the same
`retry.base_secs`–`retry.max_secs`. A job whose row cannot be re-read is
retried after 5 s (`job_read`); one left on the queue of a removed route is
kept and retried every 15 minutes with an error log (`route_unknown`) until
the route returns.

### Health and readiness

`/livez` answers `200` as long as the process serves HTTP. Use it for restarts.

`/readyz` runs `BEGIN; SELECT pg_current_xact_id(); COMMIT` on a dedicated
two-connection pool (connected lazily, so a database that is down at start
only makes the instance unready), bounded by `readiness_timeout_secs`. Taking a
transaction id makes it a write transaction, so it fails on a read-only or
standby server, and its commit writes and flushes a WAL record, so it fails
when WAL cannot be written. It touches no table. No destination is part of
readiness: a destination being down must not take ingress out of rotation.
Use it for the load balancer, not for restarts.

### Ops listener and metrics

Only with `ops_listen` and an ops token: `GET /metrics` with
`Authorization: Bearer <token>` (`401` otherwise), Prometheus text format
0.0.4. Forge's management router is not mounted anywhere.

| metric | type | labels | meaning |
|--------|------|--------|---------|
| `forge_relay_requests_accepted_total` | counter | `route` | requests durably enqueued and acknowledged `200` |
| `forge_relay_requests_rejected_total` | counter | `route`, `reason` = `unauthenticated` \| `oversize` | requests refused before enqueue (`403`, `413`) |
| `forge_relay_enqueue_failed_total` | counter | `route` | verified requests answered `503` |
| `forge_relay_deliveries_total` | counter | `route` | requests accepted (`2xx`) by the destination and deleted |
| `forge_relay_delivery_retries_total` | counter | `route`, `class` = `http_5xx` \| `http_429` \| `http_4xx` \| `http_3xx` \| `http_other` \| `timeout` \| `connect` \| `transport` \| `payload` | delivery attempts rescheduled |
| `forge_relay_queue_up` | gauge | `route` | `1` when the queue gauges below could be read |
| `forge_relay_queue_jobs` | gauge | `route`, `status` = `pending` \| `scheduled` \| `in_progress` \| `failed` \| `dead` | queue rows by status; a job waiting for a retry is `failed`; `dead` stays `0` by policy |
| `forge_relay_queue_oldest_ready_age_seconds` | gauge | `route` | age of the oldest `pending` row ready to run (`0` when none); rows waiting in `failed` for a retry are not covered |

Counters are per process (sum them across instances); the queue gauges are
read from the regional database at scrape time and are the same on every
instance of a region. No series and no log line is per message.

### Shutdown

On SIGTERM or SIGINT the listeners stop accepting and finish in-flight
requests, then the workers stop and in-flight deliveries get up to
`shutdown_timeout_secs`. Give the container a longer stop grace period. A
delivery cut off by a kill is retried by another worker once Forge's reaper
sees its heartbeat go stale (60 s).

## Retention

Only undelivered payloads are kept. Completion deletes the job row (body,
stored headers including any signature, and error history) and its timeline
rows in the same transaction, and the relay queues record no per-job timeline
at all.

Row deletion is logical deletion. Postgres keeps the old bytes in dead tuples
until vacuum reuses the space, in WAL until the segment is recycled, and in
replicas, WAL archives and backups for as long as their own lifecycle does.
Nothing here claims immediate physical erasure. A backup configuration for
these databases has to document that distinction; the relay adds no
processed-message archive of its own.

## Deployment: multiple instances and regions

- **Instances of a region** share its database. `concurrency` is a regional
  total: Forge's rebalancer (5 s tick) splits each queue's `max_workers`
  across the live instances, and a new instance estimates its share until
  then. Give every instance of a region the same routes file; `concurrency`
  is written to the queue at every start, so the last instance to start wins.
- **Regions** are independent: each has its own database and drains its own
  queues. Put a health-aware router in front that sends new traffic only to
  instances whose `/readyz` passes, preferring one region.

### Sizing the pool

Every worker and every in-flight ingress request uses a connection from the
process's one Forge pool (`database_max_connections`, default 10). A worker
makes several short round trips per delivery (claim, heartbeats, the job
read, finalize). With more delivery slots on an instance than connections in
its pool, workers queue for connections and delivery stops scaling: in the
benchmark below, 32 slots on one instance delivered about 460 msg/s with the
default pool of 10 (no more than 8 slots) and about 1,070 msg/s with 40, and
ingress rose about 50 % with the larger pool. Size the pool to at least
the instance's share of the routes' `concurrency` plus headroom for ingress,
and keep the sum over every instance (plus 2 readiness connections each)
under the server's `max_connections`.

### Failure boundaries

- Each region drains its own queues. Global ingress failover does not transfer
  queued rows: new traffic can fail over while a region is unavailable, and its
  existing backlog waits for that region to recover.
- Independent queues do not protect pending requests against permanent loss of
  their only database. Cross-region replication is out of scope.
- Recovered traffic can be duplicated or reordered; there is no ordering,
  within a region or across regions. If a worker crashes before finalization,
  another worker retries, so every destination must tolerate duplicates,
  including ones delivered from the other region.
- Only a `2xx` means accepted. Connection errors, timeouts, `429` and server
  errors keep the job and retry with bounded backoff; configuration and
  authentication failures keep it for correction with an `ERROR` log to alert
  on.
- An accepted delivery is not completed downstream work. After a destination
  acknowledges, recovery of its own processing belongs to it; the relay does
  not claim to repair failures past that boundary.
- The verifier authenticates the sender to the relay. Whether the destination
  re-authenticates (for example by checking a forwarded signature) is the
  route's design; a `none` route forwards whatever anyone sends.
- Global load-balancer checks and retry behaviour have to be verified with the
  chosen provider; two DNS address records alone are not a health-aware
  failover contract.

## Upgrade notes

- **Payload version.** Stored jobs carry `"v": 2`. A release that changes the
  layout bumps the version; a process that reads a version it does not know
  keeps the job and retries it every `retry.client_error_secs` with
  `payload_invalid`. Drain the queues before rolling to a release with a new
  payload version, or roll out a release that reads both first.
- **Queue policy.** Forge does not persist queue policies. Every process that
  opens a regional database (each relay instance, and any operator tool built
  on forge-jobs) must register `forge_relay::relay_policy()` on every route's
  queue (`app::prepare_queues` does it). A process without it treats the
  queues as default ones: it could keep delivered rows, or make an
  undelivered one dead.
- **Removing or renaming a route** leaves its queued rows in place (retried
  every 15 minutes with `route_unknown`) until a route with that name returns.
  Drain a route before removing it.
- **The `challenge` kind** is `query_echo`; a routes file from an earlier
  build with another kind no longer starts. Express the same handshake with
  `require`, `token_param`, `token_env` and `echo_param`.

## Security notes

- Never expose the ops listener: bind `ops_listen` to a private interface and
  keep its port off any public load balancer. Its token must be at least 16
  characters.
- Secrets reach the process only through environment variables named in the
  file (`*_env`) or the `FORGE_RELAY_*` overrides; the file itself must not
  hold one, and the parser refuses literal secret keys.
- A `none` route is an open enqueue endpoint to its destination; it needs an
  explicit `allow_unauthenticated = true` and warns at every start.
- `max_body_bytes` bounds memory per request; a public deployment should still
  sit behind a proxy that limits connections and request rates.
- Destinations are fixed by configuration, redirects are never followed and
  proxy environment variables are ignored, so a request cannot steer the
  relay to another host.

## Rehearsal

`deploy/compose.rehearsal.yml` and `deploy/rehearse.sh` run a **single-host
logical simulation** of one `signed` route (`deploy/relay.rehearsal.toml`:
`hmac_sha256` in `x-signature` plus a `query_echo` handshake): two regions
(`pg-a` + `relay-a1/a2`, `pg-b` + `relay-b1/b2`, separate networks), HAProxy
as the one public URL with active `/readyz` checks preferring A over B, and a
recording mock destination that checks every signature, the `Host` and the
`Content-Type` and stores body digests only.

```sh
DOCKER_HOST=unix://$HOME/.colima/default/docker.sock \
  crates/forge-relay/deploy/rehearse.sh        # KEEP=1 to leave it running
```

It generates throwaway secrets per run and checks: the handshake and an
unsigned request; baseline delivery and post-success deletion; destination
outage; region A down and failover to B; destination recovery; region A back
and draining; restart of one instance under traffic; and final accounting. It
exercises process, queue, database and logical-region failure. One physical
host failing takes the whole rehearsal down, so it does not prove physical
regional resilience.

Last run (2026-12-07, colima on an Apple M5 Max, image built from this
tree): **all checks passed**.

| step | observed |
|------|----------|
| 1. handshake, baseline | handshake echoed `1158201444` with the token, `403` with a wrong one; unsigned `POST` `403`; 5 accepted, 5 delivered, queue empty, 0 `queue_event` rows |
| 2. destination outage | 5 accepted and held in region A (`failed=5`); `/readyz` stayed `200` |
| 3. region A down | router marked A down in 2 s; 5 accepted by B and held there |
| 4. destination back | B drained in 1 s (10 delivered); A's 5 waited, unreachable |
| 5. region A back | A's `failed=5` backlog still there, drained once A was up; 3 new requests went to A only (B stayed empty) |
| 6. restart under traffic | `relay-a1` restarted with SIGTERM during 20 requests: 20 × `200`, all delivered |
| 7. accounting | 38 accepted, 0 refused; destination saw 38 requests, 38 unique, 0 duplicates, 0 bad signature/`Host`/`Content-Type`; both queues empty, 0 dead rows, 0 `queue_event` rows |

## Benchmarks

`examples/relay-bench.rs` measures ingress, delivery and both at once against
a real Postgres (method, machine, every table and caveats in
[docs/benchmarks.md](../../docs/benchmarks.md#forge-relay)):

```sh
cargo build --release -p forge-relay --bin forge-relay --example relay-bench
BENCH_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55433/postgres \
  target/release/examples/relay-bench
```

Summary from one laptop (Apple M5 Max; Postgres 16 in a colima VM; `fsync`
and `synchronous_commit` on; client, destination and relay on the same host,
which also carried other load). The full tables, with 64 KiB bodies, 2/8/32
delivery slots, 16/64 clients, 0/50 ms destinations, one and two instances,
a paced steady-state run and a `synchronous_commit = off` comparison, are in
the linked file.

| measure (1 KiB bodies, default pool of 10) | 1 instance | 2 instances |
|---|---|---|
| ingress, deliveries paused, 16 clients | 1,926 req/s (p50 8.2 ms, p99 11.3 ms) | 2,786 req/s (p99 8.3 ms) |
| ingress, 64 KiB bodies, 16 clients | 859 req/s (p99 47.8 ms) | 1,060 req/s |
| drain, concurrency 8, 0 ms destination | 642 msg/s | 835 msg/s |
| drain, concurrency 32, 0 ms destination | 644 msg/s (≈ 1,070 with a pool of 40) | 1,126 msg/s |
| drain, concurrency 8 / 32, 50 ms destination | 126 / 478 msg/s | 129 / 529 msg/s |
| steady state with a flat backlog | 200 req/s with concurrency 8 (0 ms) or 32 (50 ms) | 500 req/s with concurrency 32 (0 ms) |

The bottleneck found is the per-process connection pool shared by ingress and
the delivery workers (see [Sizing the pool](#sizing-the-pool));
`synchronous_commit = off` gained only 5–7 %. Repeated runs drifted about 30 %
over the session, so read the figures as an order of magnitude for this
machine.

## Tests

```sh
TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5433/postgres \
  cargo test -p forge-relay
```

The integration tests run an `hmac_sha256` route with a `query_echo`
challenge and a `bearer` route side by side. Without `TEST_DATABASE_URL` each
test starts a `testcontainers` Postgres (set `DOCKER_HOST` for colima). Each
test creates and drops its own database.
