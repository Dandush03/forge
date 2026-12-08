//! Axum router. Mount via `Router::merge(jobs_api::router::build(storage))`
//! or use it standalone in the `jobs-server` binary.
//!
//! Each route is a one-line adapter from an extractor to a
//! [`crate::handlers`] function — the handler does all the work, so the
//! Tauri plugin and the HTTP transport share one implementation. What the
//! router adds is [`RouterOptions`]: which routes are mounted at all, and
//! whether payloads leave the server.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use forge_jobs::Storage;

use crate::Error;
use crate::dto;
use crate::handlers;

/// Which payloads the router returns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PayloadAccess {
    /// Every payload is returned (the default; unchanged behaviour).
    #[default]
    Full,
    /// No payload is returned: `GET /jobs/inspect/{id}` answers
    /// `payload: null` with `payload_redacted: true`, cron payloads are
    /// withheld the same way, and `POST /jobs/list` refuses a non-empty
    /// `payload_search` with a `400` (a search is a content oracle).
    Hidden,
    /// As [`Self::Hidden`], for these queues only.
    HiddenFor(HashSet<String>),
}

impl PayloadAccess {
    fn hides(&self, queue: &str) -> bool {
        match self {
            Self::Full => false,
            Self::Hidden => true,
            Self::HiddenFor(queues) => queues.contains(queue),
        }
    }

    /// Whether a search scoped to `queues` (empty = every queue) could
    /// read a hidden payload.
    fn refuses_search(&self, queues: &[String]) -> bool {
        match self {
            Self::Full => false,
            Self::Hidden => true,
            Self::HiddenFor(hidden) => {
                if queues.is_empty() {
                    !hidden.is_empty()
                } else {
                    queues.iter().any(|q| hidden.contains(q))
                }
            }
        }
    }
}

/// Which routes the router mounts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum MutationAccess {
    /// Every route (the default; unchanged behaviour).
    #[default]
    All,
    /// Only the reads. No mutating route is registered, so one answers
    /// `404` (or `405` where a read shares its path). `POST /jobs/list` is
    /// a read — its filter is a body — and stays.
    ReadOnly,
}

/// How [`build_with`] shapes the router. [`RouterOptions::default`] is what
/// [`build`] uses: every route, every payload.
///
/// ```
/// use forge_jobs_api::{MutationAccess, PayloadAccess, RouterOptions};
///
/// let opts = RouterOptions::default()
///     .with_mutations(MutationAccess::ReadOnly)
///     .with_payloads(PayloadAccess::Hidden);
/// assert_eq!(opts.mutations, MutationAccess::ReadOnly);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RouterOptions {
    /// Which payloads are returned.
    pub payloads: PayloadAccess,
    /// Which routes are mounted.
    pub mutations: MutationAccess,
    /// The serving process registered every queue's lifecycle policy, so
    /// `QueueOverviewDto::policy` is authoritative. Reported by
    /// `GET /capabilities`.
    pub policies_known: bool,
    /// A service that owns the queues' configuration and rewrites it at its
    /// start. Reported by `GET /capabilities` so a panel can mark those
    /// settings read-only.
    pub config_owner: Option<String>,
}

impl RouterOptions {
    /// Set [`Self::payloads`].
    #[must_use]
    pub fn with_payloads(mut self, payloads: PayloadAccess) -> Self {
        self.payloads = payloads;
        self
    }

    /// Set [`Self::mutations`].
    #[must_use]
    pub const fn with_mutations(mut self, mutations: MutationAccess) -> Self {
        self.mutations = mutations;
        self
    }

    /// Set [`Self::policies_known`].
    #[must_use]
    pub const fn with_policies_known(mut self, known: bool) -> Self {
        self.policies_known = known;
        self
    }

    /// Set [`Self::config_owner`].
    #[must_use]
    pub fn with_config_owner(mut self, owner: impl Into<String>) -> Self {
        self.config_owner = Some(owner.into());
        self
    }

    /// What `GET /capabilities` answers for these options.
    #[must_use]
    pub fn capabilities(&self) -> dto::CapabilitiesDto {
        let (payloads, mut payload_hidden_queues) = match &self.payloads {
            PayloadAccess::Full => (dto::PayloadVisibility::Full, Vec::new()),
            PayloadAccess::Hidden => (dto::PayloadVisibility::Hidden, Vec::new()),
            PayloadAccess::HiddenFor(queues) => (
                dto::PayloadVisibility::Partial,
                queues.iter().cloned().collect(),
            ),
        };
        payload_hidden_queues.sort();
        dto::CapabilitiesDto {
            read_only: self.mutations == MutationAccess::ReadOnly,
            payloads,
            payload_hidden_queues,
            policies_known: self.policies_known,
            config_owner: self.config_owner.clone(),
        }
    }
}

/// What every route handler shares.
#[derive(Debug)]
struct ApiState {
    storage: Arc<Storage>,
    opts: RouterOptions,
}

type St = State<Arc<ApiState>>;

/// Build the queue API router. Pass the shared `Storage` bundle in;
/// it's cloned into request handlers via Axum's `State` extractor.
///
/// Identical to [`build_with`] with [`RouterOptions::default`]: every
/// route, every payload.
///
/// # Security
///
/// **The returned router is unauthenticated.** Many routes mutate state.
/// Mount behind your own auth middleware
/// (`Router::nest(...).layer(auth_layer)`) **or** bind the resulting
/// `axum::serve` to `127.0.0.1`. Do not bind to `0.0.0.0` in production
/// without authentication first. [`build_with`] can drop the mutating
/// routes and withhold payloads, but it authenticates nothing either.
///
/// The router also has no `DefaultBodyLimit`, no `CorsLayer`, and no
/// rate limiting — apply those as layers at your mount point.
///
/// It serves `/health` and `/metrics` itself, so a host that already has
/// those paths should `nest` it under a prefix rather than `merge` it.
pub fn build(storage: Arc<Storage>) -> Router {
    build_with(storage, RouterOptions::default())
}

/// [`build`], shaped by `opts`: read-only mounts no mutating route, and
/// hidden payloads never leave the server. `GET /capabilities` reports the
/// options so a panel can hide what it cannot use.
pub fn build_with(storage: Arc<Storage>, opts: RouterOptions) -> Router {
    let read_only = opts.mutations == MutationAccess::ReadOnly;
    let state = Arc::new(ApiState { storage, opts });
    let reads = Router::new()
        // ops
        .route("/health", get(health))
        .route("/capabilities", get(capabilities_route))
        .route("/metrics", get(metrics_route))
        .route("/storage/info", get(storage_info_route))
        // queue reads
        .route("/queue/overview", get(queue_overview_route))
        .route("/queue/processes", get(queue_processes_route))
        .route("/queue/workers", get(queue_workers_route))
        .route("/queue/timeline", get(queue_timeline_route))
        .route("/queue/metric-series", get(queue_metric_series_route))
        .route("/queue/resource-series", get(queue_resource_series_route))
        .route("/queue/db-series", get(queue_db_series_route))
        // jobs reads (`/jobs/list` is a POST: its filter is a body)
        .route("/jobs/list", post(jobs_list_route))
        .route("/jobs/failed", get(jobs_failed_route))
        .route("/jobs/kinds", get(jobs_kinds_route))
        .route("/jobs/scheduled", get(jobs_scheduled_route))
        .route("/jobs/inspect/{id}", get(job_inspect_route))
        // cron reads
        .route("/cron", get(cron_list_route));
    if read_only {
        return reads.with_state(state);
    }
    reads
        // queue mutations
        .route("/queue/cleanup", post(queue_cleanup_route))
        .route(
            "/queue/{name}/max-workers",
            post(queue_set_max_workers_route),
        )
        .route("/queue/{name}/paused", post(queue_set_paused_route))
        .route("/queue/{name}/retention", post(queue_set_retention_route))
        .route("/queue/{name}/backoff", post(queue_set_backoff_route))
        // jobs mutations
        .route("/jobs/enqueue", post(jobs_enqueue_route))
        .route("/jobs/enqueue-demo", post(jobs_enqueue_demo_route))
        .route("/jobs/run-now/{id}", post(jobs_run_now_route))
        .route("/jobs/retry", post(jobs_retry_route))
        .route("/jobs/retry-all-failed", post(jobs_retry_all_failed_route))
        .route(
            "/jobs/retry-all-by-status",
            post(jobs_retry_all_by_status_route),
        )
        .route("/jobs/delete", post(jobs_delete_route))
        .route("/jobs/requeue", post(jobs_requeue_route))
        .route(
            "/jobs/delete-done-older-than",
            post(jobs_delete_done_older_than_route),
        )
        .route("/jobs/delete-by-status", post(jobs_delete_by_status_route))
        // cron mutations
        .route("/cron/{name}/enabled", post(cron_set_enabled_route))
        .route("/cron/{name}/expr", post(cron_set_expr_route))
        .route("/cron/{name}/dedupe", post(cron_set_dedupe_route))
        .route("/cron/{name}/trigger", post(cron_trigger_now_route))
        .with_state(state)
}

/// `GET /capabilities` — the options this router was built with.
async fn capabilities_route(State(state): St) -> Json<dto::CapabilitiesDto> {
    Json(state.opts.capabilities())
}

// ── ops ──────────────────────────────────────────────────────────────

/// `GET /metrics` — Prometheus exposition.
async fn metrics_route(State(state): St) -> Result<Response, Error> {
    let body = crate::metrics::render(&state.storage).await?;
    Ok((
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response())
}

/// `GET /health` — static liveness check; doesn't touch storage.
async fn health() -> &'static str {
    "ok"
}

async fn storage_info_route(State(state): St) -> Result<Json<dto::StorageInfoDto>, Error> {
    handlers::storage_info(&state.storage).await.map(Json)
}

// ── queue reads ──────────────────────────────────────────────────────

async fn queue_overview_route(State(state): St) -> Result<Json<Vec<dto::QueueOverviewDto>>, Error> {
    handlers::queue_overview(&state.storage).await.map(Json)
}

async fn queue_processes_route(
    State(state): St,
    Query(q): Query<dto::ProcessesQuery>,
) -> Result<Json<Vec<dto::QueueProcessDto>>, Error> {
    handlers::queue_processes(&state.storage, q.queue_name.as_deref())
        .await
        .map(Json)
}

async fn queue_workers_route(State(state): St) -> Result<Json<dto::WorkersOverviewDto>, Error> {
    handlers::queue_workers(&state.storage).await.map(Json)
}

async fn queue_timeline_route(
    State(state): St,
    Query(q): Query<dto::TimelineQuery>,
) -> Result<Json<Vec<dto::TimelineBucket>>, Error> {
    handlers::queue_timeline_range(&state.storage, q.from, q.to, q.bucket_secs)
        .await
        .map(Json)
}

async fn queue_metric_series_route(
    State(state): St,
    Query(q): Query<dto::MetricSeriesQuery>,
) -> Result<Json<Vec<dto::MetricSeriesBucket>>, Error> {
    handlers::queue_metric_series(&state.storage, &q.queue, q.from, q.to, q.bucket_secs)
        .await
        .map(Json)
}

async fn queue_resource_series_route(
    State(state): St,
    Query(q): Query<dto::SeriesQuery>,
) -> Result<Json<Vec<dto::ResourceHostSeries>>, Error> {
    handlers::queue_resource_series(&state.storage, q.from, q.to, q.bucket_secs)
        .await
        .map(Json)
}

async fn queue_db_series_route(
    State(state): St,
    Query(q): Query<dto::SeriesQuery>,
) -> Result<Json<Vec<dto::DbHealthHostSeries>>, Error> {
    handlers::queue_db_series(&state.storage, q.from, q.to, q.bucket_secs)
        .await
        .map(Json)
}

// ── queue mutations ──────────────────────────────────────────────────

async fn queue_cleanup_route(State(state): St) -> Result<Json<dto::CleanupReportDto>, Error> {
    handlers::queue_cleanup_now(&state.storage).await.map(Json)
}

async fn queue_set_max_workers_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::SetMaxWorkersRequest>,
) -> Result<(), Error> {
    handlers::queue_set_max_workers(&state.storage, &name, body.n).await
}

async fn queue_set_paused_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::SetPausedRequest>,
) -> Result<(), Error> {
    handlers::queue_set_paused(&state.storage, &name, body.paused).await
}

async fn queue_set_retention_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::SetRetentionRequest>,
) -> Result<(), Error> {
    handlers::queue_set_retention(&state.storage, &name, body.done_days, body.dead_days).await
}

async fn queue_set_backoff_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::SetBackoffRequest>,
) -> Result<(), Error> {
    handlers::queue_set_backoff(
        &state.storage,
        &name,
        body.enabled,
        body.base_seconds,
        body.max_seconds,
    )
    .await
}

// ── jobs reads ───────────────────────────────────────────────────────

async fn jobs_list_route(
    State(state): St,
    Json(args): Json<dto::JobsListArgs>,
) -> Result<Json<dto::JobsPageDto>, Error> {
    let searching = args
        .filter
        .payload_search
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if searching && state.opts.payloads.refuses_search(&args.filter.queues) {
        return Err(Error::validation(
            "payload_search",
            "payloads are hidden on this server, so payload search is unavailable",
        ));
    }
    handlers::jobs_list(&state.storage, args).await.map(Json)
}

async fn jobs_failed_route(
    State(state): St,
    Query(q): Query<dto::FailedQuery>,
) -> Result<Json<Vec<dto::JobRowDto>>, Error> {
    handlers::jobs_failed(&state.storage, q.limit)
        .await
        .map(Json)
}

async fn jobs_kinds_route(
    State(state): St,
    Query(q): Query<dto::KindsQuery>,
) -> Result<Json<Vec<String>>, Error> {
    handlers::jobs_kinds(&state.storage, q.queue_name.as_deref())
        .await
        .map(Json)
}

async fn jobs_scheduled_route(
    State(state): St,
    Query(q): Query<dto::ScheduledQuery>,
) -> Result<Json<Vec<dto::JobRowDto>>, Error> {
    handlers::jobs_scheduled(&state.storage, q.queue_name.as_deref())
        .await
        .map(Json)
}

async fn job_inspect_route(
    State(state): St,
    Path(id): Path<String>,
) -> Result<Json<dto::JobInspectDto>, Error> {
    let mut job = handlers::job_inspect(&state.storage, &id).await?;
    if state.opts.payloads.hides(&job.row.queue_name) {
        job.payload = serde_json::Value::Null;
        job.payload_redacted = true;
    }
    Ok(Json(job))
}

// ── jobs mutations ───────────────────────────────────────────────────

async fn jobs_enqueue_route(
    State(state): St,
    Json(body): Json<dto::JobsEnqueueRequest>,
) -> Result<Json<String>, Error> {
    handlers::jobs_enqueue(&state.storage, body).await.map(Json)
}

async fn jobs_enqueue_demo_route(
    State(state): St,
    Json(body): Json<dto::EnqueueDemoRequest>,
) -> Result<Json<String>, Error> {
    handlers::queue_enqueue_demo(&state.storage, body.payload)
        .await
        .map(Json)
}

async fn jobs_run_now_route(State(state): St, Path(id): Path<String>) -> Result<Json<bool>, Error> {
    handlers::jobs_run_now(&state.storage, &id).await.map(Json)
}

async fn jobs_retry_route(
    State(state): St,
    Json(body): Json<dto::IdsRequest>,
) -> Result<Json<u64>, Error> {
    handlers::jobs_retry(&state.storage, &body.ids)
        .await
        .map(Json)
}

async fn jobs_retry_all_failed_route(State(state): St) -> Result<Json<u64>, Error> {
    handlers::jobs_retry_all_failed(&state.storage)
        .await
        .map(Json)
}

async fn jobs_retry_all_by_status_route(
    State(state): St,
    Json(body): Json<dto::StatusRequest>,
) -> Result<Json<u64>, Error> {
    handlers::jobs_retry_all_by_status_in(&state.storage, &body.status, body.queue_name.as_deref())
        .await
        .map(Json)
}

async fn jobs_delete_route(
    State(state): St,
    Json(body): Json<dto::IdsRequest>,
) -> Result<Json<u64>, Error> {
    handlers::jobs_delete(&state.storage, &body.ids)
        .await
        .map(Json)
}

async fn jobs_requeue_route(
    State(state): St,
    Json(body): Json<dto::IdsRequest>,
) -> Result<Json<u64>, Error> {
    handlers::jobs_requeue(&state.storage, &body.ids)
        .await
        .map(Json)
}

async fn jobs_delete_done_older_than_route(
    State(state): St,
    Json(body): Json<dto::DeleteDoneOlderThanRequest>,
) -> Result<Json<u64>, Error> {
    handlers::jobs_delete_done_older_than(&state.storage, body.days, body.queue_name.as_deref())
        .await
        .map(Json)
}

async fn jobs_delete_by_status_route(
    State(state): St,
    Json(body): Json<dto::DeleteByStatusRequest>,
) -> Result<Json<u64>, Error> {
    handlers::jobs_delete_by_status(&state.storage, &body.status, body.queue_name.as_deref())
        .await
        .map(Json)
}

// ── cron ─────────────────────────────────────────────────────────────

async fn cron_list_route(State(state): St) -> Result<Json<Vec<dto::CronScheduleDto>>, Error> {
    let mut rows = handlers::cron_list(&state.storage).await?;
    for row in &mut rows {
        if cron_payload_hidden(&state.opts.payloads, row) {
            row.payload = serde_json::Value::Null;
            row.payload_redacted = true;
        }
    }
    Ok(Json(rows))
}

/// A schedule's payload is hidden when its queue's are. A schedule that
/// pins no queue is routed by kind prefix at fire time, so that queue is
/// the one checked.
fn cron_payload_hidden(access: &PayloadAccess, row: &dto::CronScheduleDto) -> bool {
    use forge_jobs::Router as _;
    match access {
        PayloadAccess::Full => false,
        PayloadAccess::Hidden => true,
        PayloadAccess::HiddenFor(_) => {
            let queue = row
                .queue_name
                .as_deref()
                .unwrap_or_else(|| forge_jobs::KindPrefixRouter.route(row.kind.as_str()));
            access.hides(queue)
        }
    }
}

async fn cron_set_enabled_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::CronSetEnabledRequest>,
) -> Result<(), Error> {
    handlers::cron_set_enabled(&state.storage, &name, body.enabled).await
}

async fn cron_set_expr_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::CronSetExprRequest>,
) -> Result<(), Error> {
    handlers::cron_set_expr(&state.storage, &name, &body.expr).await
}

async fn cron_set_dedupe_route(
    State(state): St,
    Path(name): Path<String>,
    Json(body): Json<dto::CronSetDedupeRequest>,
) -> Result<(), Error> {
    handlers::cron_set_dedupe(&state.storage, &name, body.dedupe).await
}

async fn cron_trigger_now_route(
    State(state): St,
    Path(name): Path<String>,
) -> Result<Json<String>, Error> {
    handlers::cron_trigger_now(&state.storage, &name)
        .await
        .map(Json)
}
