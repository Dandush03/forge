# forge-jobs-api

[![crates.io](https://img.shields.io/crates/v/forge-jobs-api.svg)](https://crates.io/crates/forge-jobs-api)
[![docs.rs](https://img.shields.io/docsrs/forge-jobs-api)](https://docs.rs/forge-jobs-api)
[![license](https://img.shields.io/crates/l/forge-jobs-api.svg)](https://github.com/dandush03/forge#license)

HTTP transport for [`forge-jobs`](../forge-jobs/) — Axum routes over
the same handler bodies the in-process Tauri / desktop binding would
call. Lets ops poke a deployed queue without an in-process Rust
binding and gives sidecar tooling a stable JSON contract.

## Install

```toml
[dependencies]
forge-jobs     = "0.4"
forge-jobs-api = "0.4"

# For Postgres-backed deploys:
forge-jobs     = { version = "0.4", features = ["postgres"] }
forge-jobs-api = { version = "0.4", features = ["postgres"] }

# Postgres only, without SQLite compiled in:
forge-jobs-api = { version = "0.4", default-features = false, features = ["postgres", "tls-rustls-aws-lc-rs"] }
```

| Feature | Default | What it does |
|---|---|---|
| `sqlite` | yes | `forge-jobs/sqlite`; also required by the `jobs-server` binary |
| `tls-rustls-aws-lc-rs` | yes | `forge-jobs/tls-rustls-aws-lc-rs` |
| `tls-rustls-ring` | no | `forge-jobs/tls-rustls-ring`; pick one of the two |
| `postgres` | no | `forge-jobs/postgres` |

## Use

The crate exposes:

- `forge_jobs_api::build_router(storage)` — the Axum `Router` you mount
  under your service, with every route and every payload. Routes are
  versioned-flat (no `/v1/` prefix today).
- `forge_jobs_api::build_router_with(storage, RouterOptions)` — the same
  router, shaped: read-only, payloads hidden, and what `GET /capabilities`
  reports. See [Router options](#router-options).
- `forge_jobs_api::handlers::*` — pure async functions over
  `&Storage`. Same bodies the Tauri plugin's IPC commands call, so
  the two transports can't drift apart. Test against an in-memory
  SQLite — no router or HTTP container needed.
- `forge_jobs_api::dto::*` — request/response shapes shared between
  HTTP and IPC consumers (the TypeScript copies are generated from them).
- `forge_jobs_api::Error` — handler error type. Implements
  `axum::response::IntoResponse` so each variant maps to a sensible
  HTTP status code (400 / 404 / 409 / 429 / 500).

### ⚠️ Security — the routes are unauthenticated

The router has **no auth, no rate limiting, no body-size limit, no
CORS**. By default it mounts mutating routes (delete, retry, pause,
backoff…) and returns job payloads. You MUST either:

1. **Bind to loopback** (`127.0.0.1`) so only same-host
   processes can hit it, or
2. **Mount behind your own middleware** that enforces auth before
   the request reaches the router:
   ```rust,ignore
   use axum::Router;
   let app: Router = Router::new()
       .nest("/api/queue", forge_jobs_api::build_router(storage))
       .layer(my_auth_middleware);
   ```

When the people looking should not be able to change anything or read
what the jobs carry, mount it read-only with payloads hidden as well —
authentication decides who gets in, the options decide what is there.

### Router options

```rust,ignore
use forge_jobs_api::{build_router_with, MutationAccess, PayloadAccess, RouterOptions};

let opts = RouterOptions::default()
    .with_mutations(MutationAccess::ReadOnly)
    .with_payloads(PayloadAccess::Hidden)
    .with_policies_known(true)        // every queue's policy is registered here
    .with_config_owner("my-service"); // it rewrites max_workers/backoff at start
let app = build_router_with(storage, opts);
```

| Option | Values | Effect |
|---|---|---|
| `mutations` | `All` (default), `ReadOnly` | `ReadOnly` does not register any mutating route, so they answer `404` (or `405` where a read shares the path). `POST /jobs/list` is a read and stays. |
| `payloads` | `Full` (default), `Hidden`, `HiddenFor(set)` | Hidden queues: `GET /jobs/inspect/{id}` answers `payload: null` with `payload_redacted: true`; cron schedules on them are redacted the same way; `POST /jobs/list` with a non-empty `payload_search` that could reach them is a `400`, because a search is a content oracle. |
| `policies_known` | `false` (default) | Says the serving process registered each queue's `QueuePolicy`, so `QueueOverviewDto.policy` is authoritative (a policy is process-local and not stored). |
| `config_owner` | `None` (default) | Names a service that rewrites the queues' worker count and backoff at its start, so a panel can show those as read-only. |

`build_router(storage)` is `build_router_with(storage, RouterOptions::default())`
and behaves exactly as before.

### `GET /capabilities`

Always mounted. Tells a client what this router allows, so it can hide
what it cannot do instead of offering a button that would `404`:

```json
{
  "read_only": true,
  "payloads": "hidden",
  "payload_hidden_queues": [],
  "policies_known": true,
  "config_owner": "forge-relay"
}
```

`payloads` is `full`, `hidden` or `partial` (then `payload_hidden_queues`
names the queues). A client that gets a `404` from this route is talking to
an older server and should assume full access. The panels in
`forge-jobs-ui` and `@dandush03/jobs-vue` do exactly that.

### Wiring it up

```rust,ignore
use std::sync::Arc;
use forge_jobs::storage::{DatabaseConfig, QueuePaths};
use forge_jobs::{HandlerRegistry, QueueRuntime};
use forge_jobs_api::build_router;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = /* your QueuePaths impl */;
    let storage = DatabaseConfig::load(&paths)?.open_storage(&paths).await?;

    // Spawn workers (queue background). `with_queues` declares which
    // queues this worker consumes — required; read from the env in prod
    // via `forge_jobs::queues_from_env()`.
    let runtime = QueueRuntime::new(storage.clone(), HandlerRegistry::new(), Arc::new(forge_jobs::DefaultRouter))
        .with_queues(["default".to_owned()]);
    runtime.ensure_queue("default", 4).await?;
    let _handle = runtime.start().await?;

    // Mount the HTTP API. Bound to loopback because routes are
    // unauthenticated — see the Security section above before
    // changing to 0.0.0.0.
    let app = build_router(storage);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080").await?;
    axum::serve(listener, app).await?;
    Ok(())
}
```

### `jobs-server` binary

The crate also ships a small reference binary:

```bash
# Default: SQLite via $JOBS_DATA_DIR / $JOBS_CONFIG_DIR env vars.
cargo run -p forge-jobs-api --bin jobs-server

# Postgres:
cargo run -p forge-jobs-api --bin jobs-server --features postgres
```

Bind address and worker count are env-configured — see
`src/bin/jobs-server.rs`.

## Routes

Reads (always mounted):

| Method | Path | Description |
|---|---|---|
| `GET` | `/health` | Liveness |
| `GET` | `/capabilities` | What this router allows (see above) |
| `GET` | `/metrics` | Prometheus exposition (queue depth, latency percentiles) |
| `GET` | `/storage/info` | Backend identifier + boot-time facts |
| `GET` | `/queue/overview` | Every queue's counts, settings and `policy` |
| `GET` | `/queue/processes`, `/queue/workers` | Worker processes and slots; a batched worker's `in_flight` counts every job it holds |
| `GET` | `/queue/timeline`, `/queue/metric-series`, `/queue/resource-series`, `/queue/db-series` | Chart series (see below) |
| `POST` | `/jobs/list` | Filtered job list (the filter is the body) |
| `GET` | `/jobs/failed`, `/jobs/kinds`, `/jobs/scheduled` | Lists |
| `GET` | `/jobs/inspect/{id}` | One job, payload redacted where hidden |
| `GET` | `/cron` | Cron schedules, payload redacted where hidden |

A delete-on-success queue keeps no events and no `done` rows, so its
throughput and latency come from the per-minute aggregate rows its
processes merge into the rollup (`agg_*`, see the `forge-jobs` README).
`/queue/timeline` and `/queue/metric-series` fold them into the same
fields as every other queue's; a timeline finer than a minute marks each
bucket `aggregate_minute_resolution: true`, because such a minute sits
whole in the bucket where it starts. `/queue/overview` reports a
delete-on-success queue's `delivered_last_hour` (`null` for the others).

Mutations (not mounted when read-only): `POST` `/queue/cleanup`,
`/queue/{name}/max-workers`, `/queue/{name}/paused`,
`/queue/{name}/retention`, `/queue/{name}/backoff`, `/jobs/enqueue`,
`/jobs/enqueue-demo`, `/jobs/run-now/{id}`, `/jobs/retry`,
`/jobs/retry-all-failed`, `/jobs/retry-all-by-status` (an optional
`queue_name` scopes it to one queue), `/jobs/delete`, `/jobs/requeue`,
`/jobs/delete-done-older-than`, `/jobs/delete-by-status` (an optional
`queue_name` too), and `/cron/{name}/enabled`, `/expr`, `/dedupe`,
`/trigger`.

## Status

`0.4` — tracks the `forge-jobs` version. The handler bodies are
stable; route shapes may evolve before `1.0` as we tighten the
externally-facing contract. See the [changelog](CHANGELOG.md).

## License

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <http://opensource.org/licenses/MIT>)

at your option. Contributions intentionally submitted for inclusion
in this crate shall be dual-licensed as above, without any additional
terms or conditions.
