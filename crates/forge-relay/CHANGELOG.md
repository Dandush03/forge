# Changelog

All notable changes to `forge-relay` are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the crate uses
[Semantic Versioning](https://semver.org/).

## [0.1.0] - unreleased

First release: a durable public HTTP queue server on `forge-jobs` 0.4.

### Added

- Configured **routes**, each with one public path, its own Forge queue and
  one destination fixed at startup, read from a TOML file named by
  `FORGE_RELAY_CONFIG`; secrets only through the environment variables the
  file names (`*_env`), redacted from `Debug` and never logged.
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
