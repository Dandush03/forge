# Changelog

All notable changes to `forge-relay` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate uses
[Semantic Versioning](https://semver.org/).

## [0.4.1] - 2026-12-16

### Fixed

- Built on `forge-jobs` 0.4.1: a panic while delivering is retried like any
  other failure instead of leaving the message in progress until a restart, and
  a heartbeat query that never returns no longer stalls a delivery worker.

## [0.4.0] - 2026-12-16

First release, numbered with the other forge crates: a durable public HTTP queue server on `forge-jobs` 0.4.

### Added

- Configured **routes**, each with one public path, its own Forge queue and
  one destination fixed at startup, read from a TOML file named by
  `FORGE_RELAY_CONFIG`; secrets only through the environment variables the
  file names (`*_env`), or from same-named files in `FORGE_RELAY_SECRETS_DIR`
  (a read-only tmpfs), redacted from `Debug` and never logged.
- **Verifiers** `hmac_sha256` (header, prefix, hex or base64), `bearer` and an
  explicit opt-in `none`; an optional `query_echo` `GET` handshake. Every
  comparison is constant time.
- **Durable acknowledgement**: `200` only after the request's exact bytes
  and allow-listed headers are committed to Postgres; `403`, `413` and `503`
  otherwise. Ingress group commit writes concurrent requests in one
  multi-row `INSERT`.
- **Forwarding until accepted**: batched claims, heartbeats and deletes;
  `Retry-After` honoured per job; backoff on `5xx`, timeouts and connection
  errors; configuration-class answers retried slowly with an `ERROR` log.
  Queues never drop or dead-letter an undelivered request, and a delivered
  one is deleted (no message history). At-least-once.
- Separate ingress and delivery connection pools, `/livez`, a write-probing
  `/readyz`, and an optional private ops listener serving Prometheus
  `/metrics` behind a bearer token.
- Stale queue statistics are refreshed when claims stay slow, so a backlog
  does not collapse delivery.
- `relay-bench` example: ingress, drain and combined-load benchmarks
  against a real Postgres.
- Optional **`[management]`** section: Forge's management API
  (`forge-jobs-api` 0.4) nested on the ops listener under `path_prefix`
  (default `/forge`), behind its own token (refused when equal to the ops
  token), read-only with payloads hidden by default, on its own pool
  (`max_connections`, default 2) with the relay policy registered. The
  monitoring panel then shows relay queues read-only, without payloads,
  with their policy.
- Route key **`destination_headers`**: static headers added to every
  delivery attempt, each value a named secret (environment or
  `FORGE_RELAY_SECRETS_DIR`), e.g. a Cloudflare Access service token
  (`destination_headers = { "cf-access-client-id" = "ACCESS_ID",
  "cf-access-client-secret" = "ACCESS_SECRET" }`). Values are never stored,
  logged or exported, are redacted from `Debug` and sent as sensitive; a
  name that is hop-by-hop, set by the relay, also forwarded or listed twice
  is refused at startup.
- Delivery latency histograms `forge_relay_delivery_duration_seconds` (one
  forward attempt) and `forge_relay_delivery_age_seconds` (enqueue to
  `2xx`), per route, with fixed buckets.
- `deploy/grafana/forge-relay.json` (dashboard with a `region` variable)
  and `deploy/prometheus.example.yml` (scrape config adding `region`).
- **Aggregate metrics** for the panel: per route and minute, requests
  enqueued (ingress, flushed by `forge_jobs::spawn_aggregate_flush`),
  delivered, retried and failed, and delivery latency, merged into
  `metric_bucket` by every instance, the current minute on shutdown. Counts
  always; latency only from at least 5 deliveries per instance and minute.
  The panel's timeline, latency and per-queue charts now show relay
  throughput, and its queue cards "delivered (last hour)". Still no
  per-request history: no `queue_event` row, no payload, no id.
