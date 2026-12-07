//! The public HTTP surface: one path per route, plus minimal health
//! responses. Nothing else is mounted on the public listener.
//!
//! | request | answer |
//! |---------|--------|
//! | `POST <route.path>` | `200` once durably enqueued on the route's queue (in the commit of an ingress batch, see [`crate::batcher`]); `403` refused by the route's verifier; `413` over the route's `max_body_bytes`; `503` storage did not accept it in time |
//! | `GET <route.path>` (route with a `challenge`) | `200 text/plain` with the challenge's answer; else `403` (also when the query does not parse) |
//! | `GET <route.path>` (route without one) | `405` |
//! | `GET /livez` | `200` while the process serves requests |
//! | `GET /readyz` | `200` when the regional database accepts a write; else `503` |
//!
//! A request is only ever matched by its path, verified by that path's
//! route and enqueued on that route's queue: nothing in a request selects
//! another route or a destination.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use forge_jobs::{EnqueueOutcome, EnqueueRequest, Storage, StorageError};

use crate::JOB_KIND;
use crate::batcher::{Batcher, SubmitError};
use crate::config::Route;
use crate::envelope::Envelope;
use crate::health::Readiness;
use crate::metrics::RouteMetrics;

/// What every route's handlers share.
#[derive(Debug)]
pub struct Shared {
    /// Writes verified requests to the regional queue database in batches,
    /// each request with its own `enqueue_timeout`.
    pub batcher: Batcher,
    /// Readiness probe.
    pub readiness: Readiness,
}

/// One route's ingress: its settings, counters and the shared storage.
#[derive(Debug)]
pub struct RouteIngress {
    /// The route.
    pub route: Route,
    /// The route's counters.
    pub metrics: Arc<RouteMetrics>,
    /// Storage and deadlines.
    pub shared: Arc<Shared>,
}

/// The public router: each route's path with its body bounded at the
/// route's `max_body_bytes` before it is buffered, plus `/livez` and
/// `/readyz`.
pub fn router(shared: &Arc<Shared>, routes: Vec<RouteIngress>) -> Router {
    let mut app = Router::new()
        .route("/livez", get(livez))
        .route("/readyz", get(readyz).with_state(shared.clone()));
    for ingress in routes {
        let path = ingress.route.path.clone();
        let limit = ingress.route.max_body_bytes;
        let has_challenge = ingress.route.challenge.is_some();
        let state = Arc::new(ingress);
        let mut methods: MethodRouter<Arc<RouteIngress>> = post(receive);
        if has_challenge {
            methods = methods.get(challenge);
        }
        app = app.route(
            &path,
            methods
                .layer(DefaultBodyLimit::max(limit))
                .with_state(state),
        );
    }
    app
}

/// The job a request becomes on `route`'s queue.
#[must_use]
pub fn job(route: &str, envelope: &Envelope) -> EnqueueRequest {
    EnqueueRequest::new(JOB_KIND, envelope.to_payload()).on_queue(route.to_owned())
}

/// Enqueue one request on `route`'s queue on its own, in a single durable
/// insert (what each ingress batch does for many).
pub async fn enqueue(
    storage: &Storage,
    route: &str,
    envelope: &Envelope,
) -> Result<EnqueueOutcome, StorageError> {
    storage.jobs.enqueue(job(route, envelope)).await
}

async fn receive(
    State(ingress): State<Arc<RouteIngress>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let metrics = &ingress.metrics;
    let body = match body {
        Ok(body) => body,
        Err(rejection) => {
            let status = rejection.status();
            if status == StatusCode::PAYLOAD_TOO_LARGE {
                metrics.rejected_oversize();
            }
            return status.into_response();
        }
    };
    if !ingress.route.verifier.verify(&headers, &body) {
        metrics.rejected_auth();
        return StatusCode::FORBIDDEN.into_response();
    }
    let bytes = body.len();
    let envelope = Envelope::capture(body.to_vec(), &headers, &ingress.route.forward_headers);
    let job = job(&ingress.route.name, &envelope);
    drop(envelope);
    match ingress.shared.batcher.submit(job, bytes).await {
        Ok(()) => {
            metrics.accepted();
            StatusCode::OK.into_response()
        }
        Err(SubmitError::Timeout) => {
            metrics.enqueue_failed();
            tracing::warn!(route = %ingress.route.name, "enqueue timed out; answered 503");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Err(e) => {
            metrics.enqueue_failed();
            tracing::warn!(route = %ingress.route.name, error = %e, "request not enqueued; answered 503");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

async fn challenge(
    State(ingress): State<Arc<RouteIngress>>,
    params: Result<Query<Vec<(String, String)>>, QueryRejection>,
) -> Response {
    let Ok(Query(params)) = params else {
        return StatusCode::FORBIDDEN.into_response();
    };
    ingress
        .route
        .challenge
        .as_ref()
        .and_then(|c| c.answer(&params))
        .map_or_else(
            || StatusCode::FORBIDDEN.into_response(),
            |answer| {
                (
                    [
                        (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    answer,
                )
                    .into_response()
            },
        )
}

async fn livez() -> &'static str {
    "ok"
}

async fn readyz(State(shared): State<Arc<Shared>>) -> Response {
    match shared.readiness.check().await {
        Ok(()) => "ready".into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    }
}
