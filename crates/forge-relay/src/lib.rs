#![forbid(unsafe_code)]
#![allow(
    clippy::missing_errors_doc,
    reason = "same convention as forge-jobs: error enums document their variants"
)]

//! `forge-relay`: a durable public queue server on forge-jobs.
//!
//! The relay serves a list of configured **routes**. Each route has one
//! public path, a verifier that authenticates its requests, its own Forge
//! queue and one destination fixed at startup. A request is acknowledged
//! with `200` only after its exact bytes and its allow-listed headers are
//! committed to the region's Postgres queue in one enqueue. Forge workers
//! then forward them, unchanged, to the route's destination, and delete the
//! job the moment the destination answers `2xx`. Nothing is dropped or made
//! dead on the way.
//!
//! The relay never interprets the content it carries. The response
//! contract, failure boundaries and retention caveats are in the crate's
//! `README.md`.
//!
//! Module map:
//! - [`config`] — the TOML routes file and its validation, secrets redacted.
//! - [`verifier`] — the closed set of verifier and challenge kinds.
//! - [`codec`] — hex and base64.
//! - [`envelope`] — the lossless job payload (exact bytes + headers).
//! - [`ingress`] — the public HTTP surface (routes, health).
//! - [`batcher`] — ingress group commit: many requests, one durable insert.
//! - [`delivery`] — the Forge handler that forwards and maps responses.
//! - [`metrics`] — per-route counters and queue gauges, Prometheus text.
//! - [`health`] — the readiness write probe.
//! - [`app`] — wiring, the private operations listener and shutdown.

pub mod app;
pub mod batcher;
pub mod codec;
pub mod config;
pub mod delivery;
pub mod envelope;
pub mod health;
pub mod ingress;
pub mod metrics;
pub mod verifier;

/// Forge job kind of one relayed request, on every route's queue.
pub const JOB_KIND: &str = "forge_relay.request";

/// The lifecycle policy of every route's queue: a delivered job is deleted
/// atomically under the ownership guard, and an undelivered one never
/// becomes `dead` or expires.
///
/// Policies are not stored in the database, so every process that shares a
/// regional queue database must register this same policy on every route's
/// queue (see [`app::prepare_queues`]).
#[must_use]
pub const fn relay_policy() -> forge_jobs::QueuePolicy {
    forge_jobs::QueuePolicy::new()
        .delete_on_success()
        .never_dead()
}
