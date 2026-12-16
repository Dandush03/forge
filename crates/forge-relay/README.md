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

## Headline numbers

| path | measured (one instance, route `concurrency = 32`) |
|---|---|
| ingress only, 1 KiB, 64 clients | ~19,000–21,000 req/s, p99 ~4–9 ms |
| ingress only, 1 KiB, 16 clients | ~6,800 req/s |
| ingress only, 64 KiB bodies | ~2,700 req/s |
| ingress at quiet load, p50 / p99 | ~1.6 / 2.1 ms |
| drain only (backlog, ingress stopped) | ~9,000–15,500 msg/s |
| combined, backlog flat over 60 s | 8,000 req/s held in every run; 10,000 req/s held in every run after the stale-statistics fix, but a backlog formed at 10,000 holds level instead of draining |
| **planning figure** | **8,000 msg/s per instance at `concurrency = 32`** |
| resources at 8,000–10,000 msg/s | relay ~0.85–1.2 cores, ~21–25 MB RSS; Postgres ~0.9–1.3 cores, ~270–290 MB |

> **Laptop numbers, not a production capacity claim.** Apple M5 Max laptop,
> Postgres 16 in a colima VM (14 vCPU), `fsync` and `synchronous_commit`
> on, 1 KiB bodies unless stated, one relay instance, route
> `concurrency = 32`, a destination that answers instantly, and the host
> under other load (load average 7–13). Measure on your own hardware before
> sizing; see [Sizing](#sizing) and [Benchmarks](#benchmarks).

## Install and run

```sh
cargo install forge-relay --locked
```

It needs Rust 1.100 or newer and a C compiler (for `aws-lc-rs`); it has no SQLite
and no other native dependency. Write a routes file, for example
`relay.toml`:

```toml
listen = "0.0.0.0:8080"
database_url_env = "RELAY_DATABASE_URL"

[[route]]
name = "orders"
path = "/in/orders"
destination_url = "https://app.internal/hooks/orders"
forward_headers = ["content-type"]
verifier = { kind = "bearer", secret_env = "ORDERS_TOKEN" }
```

Then point the relay at it and give it the variables the file names:

```sh
export FORGE_RELAY_CONFIG=./relay.toml                      # required: the routes file
export RELAY_DATABASE_URL=postgres://relay:…@db.internal/relay  # named by database_url_env
export ORDERS_TOKEN=…                                       # named by the route's secret_env
export RUST_LOG=info                                        # optional
forge-relay
```

```sh
curl -i -H "Authorization: Bearer $ORDERS_TOKEN" \
  -H 'content-type: application/json' -d '{"id":1}' \
  http://127.0.0.1:8080/in/orders                           # 200 once it is stored
```

The relay creates Forge's schema on start, so its database role needs DDL
rights on its own database and should own `sync_queue` (see
[Architecture](#architecture)). `FORGE_RELAY_LISTEN`,
`FORGE_RELAY_DATABASE_URL`, `FORGE_RELAY_OPS_LISTEN` and
`FORGE_RELAY_OPS_TOKEN` override the file's global settings. Every key is in
[Configuration](#configuration).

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
  POST <route.path> ──►│ public listener ─► body limit ─► verifier ─► batcher ──► 200        │
  GET  <route.path> ──►│   (routes,          (413)         (403)    (group commit:  (503 if  │
                       │   /livez, /readyz)                         one INSERT)  │ not done) │
                       │                                               ▼                    │
                       │                                  ┌── Postgres (this region) ──┐    │
                       │                                  │ sync_queue: one row per    │    │
                       │                                  │ request, on the route's    │    │
                       │                                  │ queue                      │    │
                       │                                  └────────────┬───────────────┘    │
                       │                                               │ batched claim      │
                       │  Forge workers (route concurrency, split      │ (LISTEN/NOTIFY     │
                       │  across the region's live instances) ◄────────┘  wake + poll)      │
                       │       │ POST exact bytes + stored headers, Host = forward_host     │
                       │       ▼                                                            │
                       │  destination_url (fixed per route)                                 │
                       │       2xx ─► row deleted (batched, under the ownership guard)      │
                       │       else ─► row rescheduled (backoff, Retry-After, never dead)   │
                       │                                                                     │
                       │ ops listener (optional, private): GET /metrics with a bearer token  │
                       └─────────────────────────────────────────────────────────────────────┘
```

Each process serves ingress and runs workers, each side on its own connection
pool. Every process of a region shares that region's database and nothing
else; regions never exchange rows.

- **Ingress group commit.** Verified requests queue for the batcher, which
  writes everything waiting as one multi-row `INSERT` in one transaction (one
  round trip, one WAL flush) and answers every request in it with `200` only
  after that commit. A request that arrives alone is written alone, at once;
  batches form only while earlier ones are in flight (at most
  `ingress_max_connections` − 1 at a time: the pool's `LISTEN` holds one
  connection), so batching adds no wait at low load.
  If the database refuses the batch, every request in it gets `503` and none
  is stored. A request whose batch has not committed within
  `enqueue_timeout_secs` gets `503` (its row may still commit; the sender's
  retry then makes a duplicate, which delivery already tolerates). The batch
  commits without `NOTIFY` and the route's wake follows in a statement of its
  own: Postgres holds a database-wide lock from a notifying transaction's
  commit through its WAL flush, which would make concurrent batches (and
  instances) commit one at a time.
- **Batched delivery.** Each route has one worker per process that keeps up
  to the instance's share of `concurrency` deliveries in flight. It claims as
  many jobs as it has free slots (at most `delivery_claim_batch`) in one
  statement, heartbeats every held job in one statement, and deletes the
  delivered ones together in one statement guarded by ownership, overlapped
  with the next claim. A failed delivery is rescheduled on its own, as
  before. Claims resume near the last row the process claimed (from 250 ms
  of `scheduled_at` before it), so they do not walk the index entries of
  rows already delivered, which stay until vacuum. A claim from the head of
  the queue still runs at least every 200 ms, and again while it keeps
  finding rows behind the cursor, so a row that committed late, a
  higher-priority row, or one skipped under another instance's lock is
  claimed within about that time. When the destination answers faster than
  a claim takes, the worker waits (up to one claim's time) for a full batch
  of free slots instead of claiming for the first slot that frees.
- **Plans that survive a backlog.** Autovacuum usually analyzes the queue
  table while it is drained, and from such statistics Postgres plans every
  statement for a nearly empty queue: once a backlog forms, a claim sorts
  every ready row and delivery falls further behind (measured: 10,000 req/s
  delivering 2,400 msg/s). So the claim runs on connections of its own
  started with `enable_sort = off` (one round trip, as before), which walk
  the claim index in order whatever the statistics say, and a worker whose
  claim cycles stay slow (three in a row of 100 ms or more, each claiming a
  full batch) runs `ANALYZE sync_queue` in the background, at most every
  5 s and never waiting on a vacuum for more than 500 ms. This needs the
  relay's role to own `sync_queue`, as it does when the relay creates it.

## Run from the repository

```sh
export FORGE_RELAY_CONFIG=/etc/forge-relay/relay.toml
export FORGE_RELAY_DATABASE_URL=postgres://relay:…@db-a.internal/relay
export ORDERS_SECRET=…          # whatever variables relay.toml names
cargo run -p forge-relay --release
```

Or as a container, built from the root of the forge repository (the
`Dockerfile` is not in the published crate), with the routes file mounted
at `/etc/forge-relay/relay.toml`:

```sh
docker build -f crates/forge-relay/Dockerfile -t forge-relay .
```

The image is the static (musl) binary on `scratch`, about 15 MB, with no
shell, package manager or libc; TLS uses rustls's bundled roots, so it needs
no CA bundle. It runs as uid 65532. It has no `HEALTHCHECK` (there is nothing
in it to run one with): probe `/livez` and `/readyz` from the load balancer
and from Prometheus. The same image imports as a Proxmox VE application
container (an OCI archive used as an LXC template), with the relay as PID 1
and the secrets in a read-only tmpfs named by `FORGE_RELAY_SECRETS_DIR`.

The binary migrates Forge's schema on start (as every Forge consumer does), so
the database user needs DDL rights on its own database.

## Configuration

Read once at startup from the TOML file named by `FORGE_RELAY_CONFIG`. The
file never holds a secret: every secret is named by the environment variable
that carries it (`secret_env = "ORDERS_SECRET"`, as forge-jobs'
`queue_database.toml` does with `password_env`); a literal secret key is an
unknown field and refused. Secrets are redacted from `Debug` and never logged,
and parse errors never quote the file. Unknown keys anywhere are refused.

A named secret is read from the environment first. When
`FORGE_RELAY_SECRETS_DIR` names a directory, a variable that is unset there
is read from the file of the same name in it instead: `secret_env =
"ORDERS_SECRET"` reads `$FORGE_RELAY_SECRETS_DIR/ORDERS_SECRET`, with one
trailing newline dropped. That is the way to keep secrets out of a process's
environment and out of a container's stored configuration: render them to a
tmpfs and mount it read-only (Docker secrets, systemd credentials and
Proxmox application containers all pass secrets like this). The directory
must exist when the variable is set, so a mount that failed stops the
process instead of reading as "no secret configured". The global secrets
work the same way: a file `FORGE_RELAY_DATABASE_URL` or `FORGE_RELAY_OPS_TOKEN`
in the directory stands in for that override.

Four global settings can be overridden from the environment, and the
environment wins: `FORGE_RELAY_LISTEN`, `FORGE_RELAY_DATABASE_URL`,
`FORGE_RELAY_OPS_LISTEN`, `FORGE_RELAY_OPS_TOKEN`. Nothing else is read from
the environment except the variables the file names (and `RUST_LOG`). A
variable that is set but empty counts as unset.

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
# The destination sits behind Cloudflare Access: every delivery carries the
# service token's two headers, each value read from the named secret.
destination_headers = { "cf-access-client-id" = "ORDERS_ACCESS_ID", "cf-access-client-secret" = "ORDERS_ACCESS_SECRET" }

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
| `ingress_max_connections` | `8` | at least 2 | ingress pool of this process; one connection is the pool's `LISTEN`, each other one carries a batch in flight (see [Pools and the connection budget](#pools-and-the-connection-budget)) |
| `delivery_max_connections` | `8` | at least 2 | delivery pool of this process: claims, heartbeats, deletes and retries of every route |
| `delivery_claim_batch` | `32` | 1–64 | most jobs one claim takes; a claim never takes more than the route's free slots on this instance |
| `ingress_batch_window_ms` | `0` | at most 1000 | how long the batcher waits for more requests before writing a batch; `0` writes what is waiting at once (see [Tuning](#tuning)) |
| `ingress_batch_max_requests` | `128` | 1–10000 | most requests in one ingress commit |
| `ingress_batch_max_bytes` | `4194304` | positive | most body bytes in one ingress commit (a single larger request is still written, alone) |
| `enqueue_timeout_secs` | `5` | positive | ingress answers `503` when the request's batch has not committed by then |
| `readiness_timeout_secs` | `2` | — | deadline of the `/readyz` probe (and of acquiring its connection) |
| `shutdown_timeout_secs` | `30` | — | how long shutdown waits for in-flight deliveries |
| `ops_listen` | unset | a socket address; `FORGE_RELAY_OPS_LISTEN` overrides | private listener for `/metrics` |
| `ops_token_env` | unset | the token (from `FORGE_RELAY_OPS_TOKEN`, else this variable) is required with `ops_listen` and at least 16 characters; naming a variable that is unset or empty is an error unless `FORGE_RELAY_OPS_TOKEN` is set | bearer token of the ops listener |
| `[management]` | disabled | see [Management settings](#management-settings-management) | the read-only monitoring API for Forge's panel |
| `[[route]]` | — | at least one; names and paths unique | the routes |

### Management settings (`[management]`)

Optional. Mounts Forge's management API (`forge-jobs-api`) on the **ops
listener** for the monitoring panel; see [Monitoring](#monitoring).

| key | default | validation | meaning |
|-----|---------|------------|---------|
| `enabled` | `false` | — | mount it; while `false` the other keys are not read |
| `path_prefix` | `/forge` | starts with `/`, at least one segment of letters, digits or `- _ . ~`, no trailing `/`; not `/metrics` or under it | where it is nested on the ops listener |
| `token_env` | required when enabled | names a set variable; the token is at least 16 characters and **differs from the ops token** | its own bearer token |
| `read_only` | `true` | — | mount only the reads; `false` also mounts the mutating routes (see the security notes) |
| `payloads` | `"hidden"` | `"hidden"` or `"full"` | whether job payloads (the stored body and headers, signatures included) are returned |
| `max_connections` | `2` | 1–16 | its own pool on the regional database |

It requires `ops_listen`; it is never mounted on the public listener.

### Route settings (`[[route]]`)

| key | default | validation | meaning |
|-----|---------|------------|---------|
| `name` | required | 1–64 chars of `a-z 0-9 _ -`, starting with a letter or digit; unique | also the Forge queue name and the metrics `route` label |
| `path` | required | starts with `/`, ≤ 256 chars, only letters, digits and `/ - _ . ~`, no empty segment (no parameters or wildcards); unique; not `/livez`, `/readyz` or `/metrics` (any case, trailing `/` ignored) | public path: `POST` is ingress, `GET` the optional challenge |
| `destination_url` | required | `http` or `https` with a host | the one forwarding target; never taken from a request |
| `forward_host` | the destination's host | a non-empty header value | `Host` sent with every forward |
| `forward_headers` | required (may be `[]`) | valid names, no duplicates (case-insensitive); never `host`, `content-length`, `transfer-encoding`, `connection`, `keep-alive`, `proxy-connection`, `te`, `trailer`, `upgrade`, `expect`; a `bearer` route may not list `authorization` | request headers stored with the body and forwarded, in this order |
| `destination_headers` | none | a table of header name → name of the secret holding its value; valid names, no duplicates (case-insensitive); none also in `forward_headers`; never `host`, `content-length`, `transfer-encoding`, `connection` or the other hop-by-hop headers refused in `forward_headers`; each secret set, non-empty and a valid header value | static headers added to every delivery attempt, e.g. a Cloudflare Access service token (`cf-access-client-id`, `cf-access-client-secret`). The values are secrets: resolved at startup like `secret_env`, never stored with a request, never logged or exported as metrics, redacted from `Debug` and marked sensitive on the wire |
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
{"v": 3, "body_b64": "<the exact bytes, standard padded base64>",
 "headers": [{"name": "content-type", "value_b64": "…"},
             {"name": "x-signature", "value_b64": "…"}]}
```

Only the headers in `forward_headers` are stored, in that order, one entry per
value (a repeated header keeps every value). Base64 is lossless for any byte
sequence (header values included) and decodes to the identical bytes; it
grows the stored size by a third (hex, version 2, doubled it), which is also
a third less JSON for Postgres to parse on every insert. Decoding is strict
(canonical padded base64 only). Version 2 rows (`body_hex`, `value_hex`)
are still read and delivered.

### Forwarding and destination answers

The worker resolves the route from the queue the job is on, never from the
payload. Each attempt POSTs the stored bytes to the route's `destination_url`
with the stored headers, the route's `destination_headers` (which replace a
stored header of the same name) and `Host: <forward_host>` (or the
destination's own host). Redirects are never followed and environment proxies are ignored. The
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
`retry.base_secs`–`retry.max_secs`. A job is delivered from the row its
claim returned, without re-reading it; one left on the queue of a removed route is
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
0.0.4. With `[management]` enabled, Forge's management API is nested on the
same listener under its own prefix and token; otherwise it is not mounted
anywhere.

| metric | type | labels | meaning |
|--------|------|--------|---------|
| `forge_relay_requests_accepted_total` | counter | `route` | requests durably enqueued and acknowledged `200` |
| `forge_relay_requests_rejected_total` | counter | `route`, `reason` = `unauthenticated` \| `oversize` | requests refused before enqueue (`403`, `413`) |
| `forge_relay_enqueue_failed_total` | counter | `route` | verified requests answered `503` |
| `forge_relay_deliveries_total` | counter | `route` | requests accepted (`2xx`) by the destination and deleted |
| `forge_relay_delivery_retries_total` | counter | `route`, `class` = `http_5xx` \| `http_429` \| `http_4xx` \| `http_3xx` \| `http_other` \| `timeout` \| `connect` \| `transport` \| `payload` | delivery attempts rescheduled |
| `forge_relay_ingress_commits_total` | counter | — | ingress batches committed, one transaction each |
| `forge_relay_ingress_committed_requests_total` | counter | — | requests in those batches; divided by the commits, the average batch size |
| `forge_relay_delivery_duration_seconds` | histogram | `route` | one forward attempt to the destination, any outcome; buckets 5 ms – 60 s |
| `forge_relay_delivery_age_seconds` | histogram | `route` | durable enqueue to the destination's `2xx`; buckets 10 ms – 24 h |
| `forge_relay_queue_up` | gauge | `route` | `1` when the queue gauges below could be read |
| `forge_relay_queue_jobs` | gauge | `route`, `status` = `pending` \| `scheduled` \| `in_progress` \| `failed` \| `dead` | queue rows by status; a job waiting for a retry is `failed`; `dead` stays `0` by policy |
| `forge_relay_queue_oldest_ready_age_seconds` | gauge | `route` | age of the oldest `pending` row ready to run (`0` when none); rows waiting in `failed` for a retry are not covered |

Counters are per process (sum them across instances); the queue gauges are
read from the regional database at scrape time and are the same on every
instance of a region. No series and no log line is per message.

The histograms are standard Prometheus histograms with fixed buckets
(`_bucket{le=…}`, `_sum`, `_count`), so
`histogram_quantile(0.95, sum by (route, le) (rate(forge_relay_delivery_age_seconds_bucket[5m])))`
is a p95 across instances. The age uses the enqueuing instance's clock for
the start and the delivering one's for the end; skew between them shifts
it (negative ages count as 0). There is no `region` label: add it at scrape
time (see [Monitoring](#monitoring)).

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

## Monitoring

Two views, for two questions:

- **Prometheus and Grafana** — rates, depth and latency over time, across
  instances and regions. Scrape `/metrics` on every instance's ops listener
  and add a `region` label per target; the relay adds none itself.
  [`deploy/prometheus.example.yml`](deploy/prometheus.example.yml) is a scrape
  config (bearer token from a file, one `region` label per target group) and
  [`deploy/grafana/forge-relay.json`](deploy/grafana/forge-relay.json) a
  dashboard: accepted, delivered, retries by class and rejected rates; queue
  depth and oldest pending age; delivery latency p50/p95/p99 from the
  histograms — every panel `sum by (route, region)`, with a `region`
  variable. Import it and pick your Prometheus data source.
- **Forge's monitoring panel** (`forge-jobs-ui` / `@dandush03/jobs-vue`) —
  what is in one region's queue right now. Enable `[management]` and point
  the panel's HTTP client at `http://<ops_listen><path_prefix>` with the
  management token. For several regions, the panel's region switcher holds
  one client per region and remounts the panel on a switch; nothing is
  merged across regions there (that is Grafana's job).

```toml
[management]
enabled = true
token_env = "RELAY_MANAGEMENT_TOKEN"   # not the ops token
# path_prefix = "/forge", read_only = true, payloads = "hidden", max_connections = 2
```

### What the panel shows for a relay queue, and why

The API reports `GET /capabilities` = read-only, payloads hidden, policies
known, `config_owner = "forge-relay"`, and each route's queue carries the
relay policy (`delete_on_success`, `never_dead`). The panel adapts:

- **No actions.** Inspector Retry/Requeue/Delete, the bulk bar,
  Retry-all/Purge, the queue knobs, Cleanup now, Run now, cron controls and
  Enqueue demo are not shown — the routes are not mounted.
- **No payloads.** The inspector says "Payload hidden by the server." and
  payload search is not offered (the server refuses it: a search is a
  content oracle over signed bodies).
- **Policy badges** "deletes on delivery" and "never dead" on each queue
  card; `failed` reads "awaiting retry"; attempts are shown as `N`, since
  `max_attempts` is ignored and "37/5" would look like a bug; there is no
  `done` count and no retention input.
- **Workers and backoff are read-only**, marked "set by forge-relay at
  start": every relay start rewrites a queue's `max_workers` from the
  route's `concurrency` and its backoff from `retry`, so an edit made
  elsewhere would not survive a restart. **`paused` persists** across
  restarts — the relay never resets it — so a paused route stays paused
  until someone resumes it (with `read_only = false`, or in the database).
- **Throughput and latency from aggregate metrics.** A delivered job is
  deleted and leaves no timeline event, so the charts read per-minute
  aggregates instead (see below): the Overview timeline, its latency charts
  and the per-queue metrics show enqueued, delivered ("completed"), retried
  and failed counts and processing/total latency, and each queue card shows
  **delivered (last hour)** in place of a `done` count. There is no
  `started` count. Below a minute's resolution (the `5m` and `30m` windows)
  a minute's numbers sit whole in the bucket where the minute starts, and
  the timeline header says "delete-on-success queues at 1-minute
  resolution".
- **The Jobs tab offers no Done tab** for a relay queue (or for "All
  queues" when every queue is a relay queue): no `done` row ever exists.
- **The card names processes and slots apart**: `processes 1 · slots 37`
  is one batched worker process allowed 37 deliveries at once (the route's
  `concurrency`), not one worker out of 37.
- **Workers** counts every job a batched worker holds in flight, not just
  the one its heartbeat names.

![The panel on a relay region: throughput and latency from aggregate metrics](../../docs/screenshots/relay_overview.png)

### Aggregate metrics: what is kept, and the latency threshold

Each relay process counts, per route queue and per minute, in memory:
requests **enqueued** (ingress), **delivered** (`2xx`, then deleted),
**retried** and **failed** attempts, and the processing (claim to delete)
and total (enqueue to delete) latency of the delivered ones. Once a minute
has ended, each process merges its share into Forge's `metric_bucket` table
under the names `agg_enqueued`, `agg_completed`, `agg_retried`,
`agg_failed`, `agg_proc_ms` and `agg_total_ms` (adding to what other
processes wrote; nothing is overwritten), and on shutdown it writes the
current minute too. A row holds a queue name, a metric name, a minute and
numbers — no request id, header, body or destination answer.

- **Counts are always recorded.**
- **Latency is recorded only from at least 5 deliveries.** Latency rows are
  written only from a contribution — one process's flush of one route and
  minute — holding at least `forge_jobs::AGGREGATE_LATENCY_MIN_SAMPLES` (5)
  deliveries; a smaller contribution writes its counts and drops its
  latency. Contributions of several instances merge into one row (p50
  count-weighted, p95/p99/max the worst), so a stored latency is always made
  of contributions of at least five deliveries each. Two instances each
  delivering 3 requests in a minute record a count of 6 and **no** latency;
  5 + 3 record the five's latency only.
- **What the threshold does not hide.** Percentiles are nearest-rank values
  (rounded to three significant digits above one second), so a p99 or max
  of a five-delivery minute is one of those five deliveries' timing. The
  guarantee is that it is one among at least five in the same route and
  minute, with nothing stored that ties it to a request — not that it is
  smoothed away.
- **Best effort.** The numbers are held in memory until written: a process
  that is killed loses its unwritten minutes, and a failed write loses that
  flush (logged at `WARN`), like any chart data. Deliveries are never
  affected.
- **Retention.** The rows are swept with every other `metric_bucket` row
  after 30 days by Forge's cleanup loop (the delivery runtime runs it).

Grafana (Prometheus counters and histograms per instance) remains the view
for alerting and for anything finer than a minute.

### Security of the management API

- It lives only on the ops listener, behind its own token, which must differ
  from the ops token: the `/metrics` scraper cannot read queue contents, and
  the panel's token cannot scrape. Every path under the prefix, unknown
  ones included, answers `401` without it.
- `payloads = "full"` returns stored bodies and headers, **signature headers
  included**, to anyone with the token. Leave it hidden unless the panel's
  users may see the traffic itself.
- `read_only = false` mounts deletes and bulk actions. Deleting a relay job
  drops a request that was acknowledged but not delivered; "Delete all" /
  "Retry all" without a queue act on every queue of the database. Keep it
  read-only in production.
- Its pool runs with the relay policy registered, so its views, and a
  cleanup if mutations are on, treat route queues as the relay does. Any
  *other* process sharing the database must register the policy too (see
  [Retention](#retention)), or its own cleanup could purge relay rows.

## Deployment: multiple instances and regions

- **Instances of a region** share its database. `concurrency` is a regional
  total: Forge's rebalancer (5 s tick) splits each queue's `max_workers`
  across the live instances, and a new instance estimates its share until
  then. Give every instance of a region the same routes file; `concurrency`
  is written to the queue at every start, so the last instance to start wins.
- **Regions** are independent: each has its own database and drains its own
  queues. Put a health-aware router in front that sends new traffic only to
  instances whose `/readyz` passes, preferring one region.

### Pools and the connection budget

Ingress and delivery have separate pools on the same database, so a flood of
requests cannot starve deliveries of connections and a deep backlog cannot
starve ingress.

- **Ingress** (`ingress_max_connections`, default 8, at least 2): one
  connection is held for good by the pool's `LISTEN`; each of the others
  carries one batch in flight. More connections mean more, smaller batches;
  fewer mean fewer, larger ones.
- **Delivery** (`delivery_max_connections`, default 8, at least 2): one is
  the pool's `LISTEN`; a route's worker uses one to claim, one to delete
  (concurrently with the claim), one for the heartbeat every few seconds,
  plus one per rescheduled failure and a few short reads by Forge's
  supervisor, rebalancer and reaper. Delivery slots do not each hold a
  connection: the HTTP request runs without one. Add about two connections
  per route beyond the first when many routes are busy at once.
- **Claims** (no setting): batched claims run on connections of their own
  (see Architecture), up to `min(4, delivery_max_connections)` per process,
  opened on the first claim and closed after a minute idle.

- **Management** (`management.max_connections`, default 2, only with
  `[management]` enabled): the monitoring API's own pool, so a panel left
  open cannot take connections from ingress or delivery.

Each process also holds up to 2 connections for `/readyz`. The budget of a
process is therefore

```text
ingress_max_connections + delivery_max_connections
  + min(4, delivery_max_connections) (claims) + 2 (readiness)
  [+ management.max_connections, when enabled]
```

22 at the defaults, 24 with the management API at its defaults; the
smallest valid process (2 + 2) needs 8. Keep the sum over every instance of
a region, plus anything else on that server, under its `max_connections`
(100 by default). Ten instances at the defaults need 220: raise
`max_connections` or lower the pools.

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

## Tuning

The defaults favour durability and low latency at low load; nothing here
changes what a `200` means (the row is committed, with `synchronous_commit`
as the server sets it).

- **Latency against throughput on ingress.** With `ingress_batch_window_ms =
  0` a batch is written as soon as a connection is free, so a quiet request
  costs one round trip and one commit, and under load requests wait only for
  the batch ahead of them. A window above 0 holds every batch open that long:
  it adds the window to every request's latency and, with closed-loop senders,
  *lowered* throughput in the benchmark (about 3,000 req/s against 6,500–
  9,000 at 0 with 16 clients). Raise it only when the database's commit rate,
  not latency, is the constraint and senders are many and independent.
- **`ingress_max_connections`.** Fewer connections make larger batches: 4
  beat 8 by 15–30 % with 1 KiB bodies, 8 beat 4 by 25–35 % with 64 KiB
  bodies (there the bytes, not the commits, are the cost). Keep 8 unless
  payloads are uniformly small.
- **`ingress_batch_max_bytes`** bounds one statement's memory and WAL burst;
  `ingress_batch_max_requests` bounds its row count. The defaults (4 MiB, 128)
  were not the limit in any benchmark.
- **Delivery.** A route's delivery rate is bounded by `concurrency /
  (destination latency + claim time)`, because the slots a claim fills are
  reserved while it runs. A 32-row claim took 2.6–2.9 ms here under
  combined load, so `concurrency = 32` delivers about 11,000 msg/s from an
  instant destination (10,000 sustained) and `concurrency × 1000 / latency
  ms` from a slow one. Raise `concurrency` (up to 64) or split the traffic
  over routes for more; more instances do not raise this bound, since
  `concurrency` is regional. `delivery_claim_batch` below the instance's
  share of `concurrency` adds claims; at 1, one worker claiming one job per
  round trip caps a route at about 1,200 msg/s here. There is no setting
  for several delivery workers per route: measured, they split the same
  slots into smaller claims and made things slower.
- **Postgres.** Large bodies at high rates write WAL fast enough (about
  200 MB/s at 64 KiB) to force a checkpoint every few seconds with the stock
  `max_wal_size = 1GB`; those checkpoints, not the relay, are the long p99
  tail at 64 KiB. Raise `max_wal_size` on a server that takes such traffic.
- **Vacuum the queue table promptly.** Every delivered request leaves dead
  tuples in `sync_queue` and its indexes (three versions per request:
  insert, claim, delete). At 5,000 req/s a minute left 318,000 dead tuples
  against 15,000 live ones, with autovacuum running throttled by its stock
  cost delay; dead entries slow every claim and delete until vacuum removes
  them. Five minutes at 8,000 req/s grew the table to 7.8 GB with 3.6
  million dead tuples against 3,400 live rows, and while a slow vacuum
  holds the table its statistics cannot be refreshed, so a backlog that
  forms then (see Architecture) lasts up to one vacuum pass. **On a
  production relay database, lift the throttle for this table.** Forge already sets the table's scale factors low (0.05 / 1,000
  rows). On a busy relay database also lift the throttle and look more
  often, as a server or per-table setting chosen by the operator (no
  migration does this):

  ```sql
  ALTER TABLE sync_queue SET (autovacuum_vacuum_cost_delay = 0);
  -- or server-wide: autovacuum_vacuum_cost_delay = 0, autovacuum_naptime = 5s
  ```

  Measured over 60 s at 11,000 / 12,000 req/s (server-wide setting): +3 %
  and +8 % delivered. It keeps the table smaller; it is not what limits a
  route (see Delivery). Watch `n_dead_tup` in `pg_stat_user_tables` and the
  table's size; a table that only grows needs vacuum attention, not a
  bigger instance.

## Sizing

Measured on one laptop (Apple M5 Max; Postgres 16 in a colima VM with
14 vCPUs, stock settings, `fsync` and `synchronous_commit` on, `fdatasync`
about 60 µs; client, mock destination and relay on the same host, which
carried other load, load average 7–13), one instance at the defaults,
1 KiB bodies, `concurrency = 32`, an instant destination, paced load with a
flat backlog. CPU is cores in use over the window; memory is the relay's
RSS and the Postgres container's memory (page cache excluded). Each
message is one ingress request plus one delivery. **These are laptop
numbers, not a production capacity claim.**

| sustained rate (in = out) | relay CPU | relay RSS | Postgres CPU | Postgres memory |
|---|---|---|---|---|
| 1,000 msg/s | ~0.12 cores | ~21–25 MB | ~0.12 cores | — |
| 8,000–10,000 msg/s | ~0.85–1.2 cores | ~21–25 MB | ~0.9–1.3 cores | ~270–290 MB (601 MiB in the 5-minute soak at 8,000) |

The rule of thumb is **~0.11 relay cores and ~0.11 Postgres cores per
1,000 msg/s**, with a relay that stays near 25 MB whatever the rate. In
runs where vacuum fell behind, Postgres used more (up to 1.4–1.8 cores at
10,000 in the third benchmark round), which is why vacuum is tuned below.
Ingress alone (deliveries paused) took about 1.1 relay cores and 1.1
Postgres cores for 21,000 req/s.

Combined steady state, backlog flat over 60 s: 8,000 req/s held in every
run (7,849 and 7,682 msg/s delivered in two verification runs, and a
5-minute soak flat), and 10,000 req/s held in every 60 s run after the
stale-statistics fix (9,606 and 9,378 msg/s delivered). The build before
that fix (`f246e54`) collapsed in some runs at those rates, to as little as
2,000 msg/s; see [Benchmarks](#benchmarks).

**Plan on 8,000 msg/s per instance at `concurrency = 32`.** `concurrency`
is a regional total split across a region's instances, so adding instances
adds availability and ingress headroom but does not raise one route's
delivery ceiling: for more, raise `concurrency` (up to 64) or split the
traffic over routes, and measure.

Starting point per region:

| | relay | Postgres |
|---|---|---|
| hundreds of msg/s | 2 instances × (1 vCPU, 512 MB), for availability | 1 vCPU, 2 GB, SSD |
| up to the planning figure (8,000 msg/s) | 2 instances × (1 vCPU, 512 MB) | 2 vCPU, 4 GB, SSD |

And on that database:

- `ALTER TABLE sync_queue SET (autovacuum_vacuum_cost_delay = 0);` (see
  [Tuning](#tuning));
- the relay's database role owns `sync_queue` (it does when the relay
  created it), so the stale-statistics refresh can run `ANALYZE`;
- budget **22 connections per relay process** at the defaults (see
  [Pools and the connection budget](#pools-and-the-connection-budget)).

Caveats:

- **A laptop VM, not a server.** The loopback and virtio hops here are far
  shorter than a network round trip between a relay and a managed
  Postgres (often 0.3–1 ms each way); a longer round trip lengthens the
  claim and so lowers a route's ceiling at the same `concurrency`
  (raise it), and adds to every request's latency. CPU per message should
  move little.
- **Commit latency.** This disk flushes in about 60 µs. A server whose
  `fsync` takes milliseconds commits fewer ingress batches per second; group
  commit hides much of it, but measure on the target before trusting
  these rates.
- **Postgres memory** here is with the stock `shared_buffers = 128MB` on a
  table that a working queue keeps small; size the server for its own
  defaults (`shared_buffers` about a quarter of RAM) and for the backlog
  you must absorb during a destination outage (about 1.5 KiB of table and
  index per queued 1 KiB request, before bloat).
- **Bodies.** 64 KiB bodies cost far more WAL and checkpoint I/O per
  message than 1 KiB ones (see [Tuning](#tuning)); size Postgres disk
  throughput for `rate × body size × ~3`.
- **10,000 msg/s is the edge of one `concurrency = 32` route, not a
  comfortable rate.** It runs flat, but a backlog that forms there (a
  destination outage, a vacuum stall) holds level instead of draining: a
  claim from a backlog takes about twice as long. At 8,000 a provoked
  backlog drained within the minute. Plan on 8,000 per 32 slots, or raise
  `concurrency`.
- **Vacuum.** Every rate here assumes autovacuum keeps up; with the stock
  throttle it does not for long at these rates (see Tuning). Lift it for
  `sync_queue`.
- **The destination.** These are instant answers. Delivery capacity per
  route is `concurrency / (destination latency + claim time)`; a 50 ms
  destination at `concurrency = 32` takes about 590 msg/s, and costs the
  relay almost nothing while it waits.

## Upgrade notes

- **Payload version 3.** New jobs carry `"v": 3` (base64). This release still
  reads `"v": 2` (hex), so it can be rolled out over a queue that holds
  version 2 rows. The previous release does **not** read version 3: before
  rolling back past this release, drain the queues (or let them drain) with
  every instance on this release. A process that reads a version it does not
  know keeps the job and retries it every `retry.client_error_secs` with
  `payload_invalid`.
- **`database_max_connections` is gone.** It is refused at startup with a
  message naming its replacements, `ingress_max_connections` and
  `delivery_max_connections`. The new defaults open 16 pool connections per
  process where the old one opened 10: check the server's budget (see
  [Pools and the connection budget](#pools-and-the-connection-budget)).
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
- The optional management API shares that listener under its own token
  (distinct from the ops token), read-only with payloads hidden by default;
  see [Security of the management API](#security-of-the-management-api).
- Secrets reach the process only through environment variables named in the
  file (`*_env`) or the `FORGE_RELAY_*` overrides; the file itself must not
  hold one, and the parser refuses literal secret keys.
- `destination_headers` values are secrets of the relay, not of the request:
  named like every other secret, never stored in a job's payload, never
  logged or exported, and marked sensitive when sent.
- A `none` route is an open enqueue endpoint to its destination; it needs an
  explicit `allow_unauthenticated = true` and warns at every start.
- `max_body_bytes` bounds memory per request; a public deployment should still
  sit behind a proxy that limits connections and request rates.
- Destinations are fixed by configuration, redirects are never followed and
  proxy environment variables are ignored, so a request cannot steer the
  relay to another host.

## Rehearsal

In the forge repository (not in the published crate),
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
tree after the batching, pool and payload v3 changes): **all checks
passed**, with the same observations as the run before them.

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

What the optimisation work before 0.1.0 bought, from the first internal
build (`51ba836`) to this release, same laptop and settings as [Sizing](#sizing):

| measure | first build | 0.1.0 |
|---|---|---|
| ingress, 1 KiB, 64 clients | 2,210 req/s | ~21,000 req/s |
| drain, `concurrency = 32`, instant destination | 791 msg/s | ~11,500 msg/s |
| highest combined rate with a flat backlog | under 1,000 req/s | 8,000–10,000 req/s |

Delivery under combined load, old (`26eeb2d`, the first batched build)
against new in the same session, one instance at the defaults,
`concurrency = 32`, 1 KiB, instant destination, medians of three
interleaved rounds (Apple M5 Max; Postgres 16 in a colima VM; `fsync` and
`synchronous_commit` on; client, destination and relay on one host):

| measure | old | new |
|---|---|---|
| paced 5,000 req/s: delivered, backlog | 4,841 msg/s, +108 rows/s (2,588 msg/s in the session that found it) | 4,828 msg/s, flat |
| paced 8,000 req/s | 5,106 msg/s, +2,772 rows/s | 7,893 msg/s, flat |
| paced 10,000 req/s | 4,933 msg/s, +4,891 rows/s | 9,820 msg/s, flat |
| paced 10,000 req/s for 60 s | 2,778 msg/s, +7,054 rows/s | 9,753 msg/s, flat |
| highest flat paced rate (60 s) | below 8,000 req/s | 10,000 req/s |
| drain, concurrency 8 / 32 | 3,093 / 10,599 msg/s | 6,399 / 15,576 msg/s |
| drain, 50 ms destination, c8 / c32 | 148 / 588 msg/s | 146 / 588 msg/s |
| ingress 1 KiB ×16 / ×64 | 5,927 / 18,536 req/s | 6,781 / 21,111 req/s (unchanged code; host noise) |
| CPU at 10,000 msg/s (relay + Postgres) | 0.81 + 1.42 cores, delivering half | 1.15 + 1.16 cores |

The profile behind it (a batched delete reading tens of thousands of index
entries per statement, claims walking the entries of delivered rows, and
claims of half a batch), the per-round numbers, resource use and the
rejected options are in [docs/benchmarks.md](../../docs/benchmarks.md#delivery-under-combined-load-second-round);
the first round's before → after (`51ba836` → the batched build) follows it
there.

A third round found that build (`f246e54`) bimodal: at 8,000 and 10,000 req/s some
runs collapsed to 2,000–6,600 msg/s delivered, because autovacuum had
analyzed the queue table while it was drained and the planner then sorted
the whole backlog on every claim. Interleaved in one session after the fix
(60 s each):

| paced | `f246e54` | new |
|---|---|---|
| 10,000 req/s | 2 of 4 runs fell behind (2,039 and 6,639 msg/s), two left a backlog of 4,800 and 11,600 rows | 5 of 5 flat (9,461–9,677 msg/s) |
| 8,000 req/s | 1 of 4 fell behind (5,842 msg/s) | 5 of 5 flat, and a 5-minute soak flat |
| stale statistics forced, then a 3 s pause | stayed collapsed (2,384 / 3,074 msg/s) until an autovacuum analyzed | plans back in about 4 s; at 8,000 drained, at 10,000 level |

How it was found, the rejected fixes and the limits are in
[docs/benchmarks.md](../../docs/benchmarks.md#delivery-collapse-under-stale-statistics-third-round).

## Tests

```sh
TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5433/postgres \
  cargo test -p forge-relay
```

The integration tests run an `hmac_sha256` route with a `query_echo`
challenge and a `bearer` route side by side. Without `TEST_DATABASE_URL` each
test starts a `testcontainers` Postgres (set `DOCKER_HOST` for colima). Each
test creates and drops its own database.
