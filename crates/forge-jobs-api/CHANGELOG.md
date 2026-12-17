# Changelog

All notable changes to `forge-jobs-api` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate uses
[Semantic Versioning](https://semver.org/). Entries start at 0.4.0.

## [0.4.1] - 2026-12-16

### Fixed

- `POST /jobs/retry-all-by-status` and the delete-by-status route refuse
  `in_progress` with a validation error. They used to accept it, which could
  run a job twice or remove the row of a job that was still running.

## [0.4.0] - 2026-12-16

### Added

- `build_router_with(storage, RouterOptions)`: `MutationAccess::ReadOnly`
  mounts only the reads (`POST /jobs/list` included); `PayloadAccess::Hidden`
  and `HiddenFor(queues)` withhold payloads from `GET /jobs/inspect/{id}` and
  `GET /cron` (`payload: null`, `payload_redacted: true`) and refuse a
  `payload_search` that could reach a hidden queue with a `400`;
  `policies_known` and `config_owner` are reported to clients.
- `GET /capabilities` (`CapabilitiesDto`): read-only, payload visibility,
  `payload_hidden_queues`, `policies_known`, `config_owner`.
- `QueueOverviewDto.policy` (`QueuePolicyDto`: `delete_on_success`,
  `never_dead`), read from the serving process's registered policies.
- `StatusRequest.queue_name`: `POST /jobs/retry-all-by-status` can be scoped
  to one queue.
- The aggregate metrics of delete-on-success queues (`agg_*` rollup rows)
  are folded into `GET /queue/timeline` and `GET /queue/metric-series`
  (enqueued, completed, failed, retried and the latency percentiles), so
  such queues chart like any other. `TimelineBucket.aggregate_minute_resolution`
  marks a response finer than a minute that holds them (each minute sits in
  the bucket where it starts).
- `QueueOverviewDto.delivered_last_hour`: a delete-on-success queue's
  deliveries in the last hour, from `agg_completed`; `null` for other
  queues.
- Features `sqlite` and `tls-rustls-aws-lc-rs` (both default) and
  `tls-rustls-ring`, forwarding to `forge-jobs`, so a Postgres-only consumer can leave SQLite out with
  `default-features = false`. The `jobs-server` binary requires `sqlite`.

### Changed

- TLS to Postgres uses aws-lc-rs by default, no longer ring.
- Requires Rust 1.100; `forge-jobs` is on `sqlx` 0.9.
- `GET /queue/workers`: a batched worker's slot reports `in_flight` as the
  number of jobs its process holds in progress, not 0 or 1.
- `build_router(storage)` is `build_router_with(storage, RouterOptions::default())`;
  its routes and responses are unchanged apart from the added fields.
