//! Wiring: storage, the queue policy, Forge workers, the public listener,
//! the optional private operations listener (with the optional management
//! API), and graceful shutdown.

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use forge_jobs::{
    AggregateFlush, DefaultRouter, HandlerRegistry, PostgresStorage, QueueHandle, QueueRuntime,
    Storage, StorageError,
};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::batcher::{BatchLimits, Batcher};
use crate::config::{Config, Management, ManagementPayloads, Route, Secret};
use crate::delivery::{DeliveryHandler, Forwarder, RouteDelivery};
use crate::health::Readiness;
use crate::ingress::{self, RouteIngress, Shared};
use crate::metrics::{Metrics, RouteMetrics};
use crate::relay_policy;
use crate::verifier::Verifier;

/// Label prefix of this service's Forge workers.
pub const WORKER_PREFIX: &str = "forge-relay";

/// A startup failure. Messages carry no secrets.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RelayError {
    /// The queue database could not be opened, migrated or configured.
    #[error("queue storage: {0}")]
    Storage(#[from] StorageError),
    /// The configuration is invalid, or an HTTP client or the readiness pool
    /// could not be built.
    #[error("startup: {0}")]
    Startup(String),
    /// A listener could not be bound.
    #[error("bind {addr}: {source}")]
    Bind {
        /// The address that failed.
        addr: SocketAddr,
        /// The socket error.
        source: std::io::Error,
    },
}

/// Register the relay policy on every route's queue and align each queue
/// row with its route.
///
/// A route's `concurrency` becomes its queue's regional `max_workers`, and
/// the queue backoff curve (used by Forge's stale-worker revive) becomes the
/// route's `retry.base` to `retry.max`.
///
/// Every process sharing the regional database must call this (policies are
/// not persisted).
pub async fn prepare_queues(storage: &Storage, config: &Config) -> Result<(), StorageError> {
    for route in &config.routes {
        prepare_queue(storage, route).await?;
    }
    Ok(())
}

async fn prepare_queue(storage: &Storage, route: &Route) -> Result<(), StorageError> {
    let queue = route.name.as_str();
    storage.jobs.set_queue_policy(queue, relay_policy())?;
    let workers = i32::from(route.concurrency);
    storage.config.ensure_queue(queue, workers).await?;
    storage.config.set_max_workers(queue, workers).await?;
    let secs = |d: std::time::Duration| i32::try_from(d.as_secs().max(1)).unwrap_or(i32::MAX);
    storage
        .config
        .set_backoff(queue, true, secs(route.retry.base), secs(route.retry.max))
        .await
}

/// A started relay: listeners bound, workers running.
#[derive(Debug)]
pub struct RunningRelay {
    public_addr: SocketAddr,
    ops_addr: Option<SocketAddr>,
    stop: watch::Sender<bool>,
    servers: JoinSet<()>,
    queue: QueueHandle,
    /// Writes the ingress pool's aggregate metrics (`agg_enqueued`): that
    /// pool has no queue runtime to do it.
    ingress_aggregates: AggregateFlush,
    storage: Storage,
    metrics: Arc<Metrics>,
    shutdown_timeout: std::time::Duration,
}

impl RunningRelay {
    /// Where the public listener is bound.
    #[must_use]
    pub const fn public_addr(&self) -> SocketAddr {
        self.public_addr
    }

    /// Where the operations listener is bound, if configured.
    #[must_use]
    pub const fn ops_addr(&self) -> Option<SocketAddr> {
        self.ops_addr
    }

    /// The regional queue storage.
    #[must_use]
    pub const fn storage(&self) -> &Storage {
        &self.storage
    }

    /// This process's counters.
    #[must_use]
    pub const fn metrics(&self) -> &Arc<Metrics> {
        &self.metrics
    }

    /// Stop accepting requests, let in-flight requests finish, then stop the
    /// workers and wait up to `shutdown_timeout` for in-flight deliveries.
    ///
    /// The aggregate metrics held in memory (enqueued at ingress, delivered
    /// by the workers) are written last, the current minute included.
    pub async fn shutdown(mut self) {
        let _ = self.stop.send(true);
        while self.servers.join_next().await.is_some() {}
        self.ingress_aggregates.shutdown().await;
        self.queue.shutdown_graceful(self.shutdown_timeout).await;
    }
}

/// Open the two storage pools, prepare every route's queue, start the
/// workers and bind the listeners.
///
/// Ingress and delivery each get their own pool (`ingress_max_connections`,
/// `delivery_max_connections`) on the same database, so a flood of requests
/// cannot starve the workers of connections, nor a deep backlog starve
/// ingress.
pub async fn start(config: Config) -> Result<RunningRelay, RelayError> {
    config
        .validate()
        .map_err(|e| RelayError::Startup(e.to_string()))?;
    let storage = open_storage(&config, config.delivery_max_connections, false).await?;
    prepare_queues(&storage, &config).await?;
    let ingress_storage = open_storage(&config, config.ingress_max_connections, true).await?;
    for route in &config.routes {
        ingress_storage
            .jobs
            .set_queue_policy(&route.name, relay_policy())?;
    }
    // Ingress counts its enqueues per minute in memory; the queue runtime
    // below flushes the delivery side's counts for its own pool.
    let ingress_aggregates = forge_jobs::spawn_aggregate_flush(ingress_storage.clone());

    let metrics = Arc::new(Metrics::new(config.routes.iter().map(|r| r.name.as_str())));
    let route_metrics = |name: &str| {
        metrics
            .route(name)
            .cloned()
            .unwrap_or_else(|| Arc::new(RouteMetrics::new(name)))
    };
    let mut deliveries = HashMap::new();
    for route in &config.routes {
        let forwarder = Forwarder::new(route)
            .map_err(|e| RelayError::Startup(format!("route {}: {e}", route.name)))?;
        deliveries.insert(
            route.name.clone(),
            RouteDelivery {
                forwarder,
                metrics: route_metrics(&route.name),
            },
        );
    }
    let mut handlers = HandlerRegistry::new();
    handlers.register(DeliveryHandler::new(deliveries));
    let mut runtime = QueueRuntime::new(storage.clone(), handlers, Arc::new(DefaultRouter))
        .with_queues(config.routes.iter().map(|r| r.name.clone()))
        .with_worker_prefix(WORKER_PREFIX)
        .with_worker_version(env!("CARGO_PKG_VERSION"));
    for route in &config.routes {
        runtime = runtime
            .with_queue_policy(route.name.clone(), relay_policy())?
            .with_claim_batch(route.name.clone(), config.delivery_claim_batch);
    }
    let queue = runtime.start().await?;

    let readiness = Readiness::new(config.database_url.expose(), config.readiness_timeout)
        .map_err(|e| RelayError::Startup(format!("readiness pool: {e}")))?;
    let shared = Arc::new(Shared {
        batcher: ingress_batcher(&config, &ingress_storage, &metrics),
        readiness,
    });
    let ingress_routes = config
        .routes
        .iter()
        .map(|route| RouteIngress {
            route: route.clone(),
            metrics: route_metrics(&route.name),
            shared: shared.clone(),
        })
        .collect();

    let (stop, stopped) = watch::channel(false);
    let mut servers = JoinSet::new();
    let public = bind(config.listen).await?;
    let public_addr = local_addr(&public, config.listen)?;
    serve(
        &mut servers,
        public,
        ingress::router(&shared, ingress_routes),
        stopped.clone(),
    );

    let ops_addr = start_ops(&config, &storage, &metrics, &mut servers, stopped).await?;

    for route in &config.routes {
        log_route(route);
    }
    tracing::info!(%public_addr, ?ops_addr, routes = config.routes.len(), "forge-relay started");
    Ok(RunningRelay {
        public_addr,
        ops_addr,
        stop,
        servers,
        queue,
        ingress_aggregates,
        storage,
        metrics,
        shutdown_timeout: config.shutdown_timeout,
    })
}

/// Bind the private operations listener, when configured: `/metrics`, and
/// the management API under its prefix when enabled.
async fn start_ops(
    config: &Config,
    storage: &Storage,
    metrics: &Arc<Metrics>,
    servers: &mut JoinSet<()>,
    stopped: watch::Receiver<bool>,
) -> Result<Option<SocketAddr>, RelayError> {
    let (Some(addr), Some(token)) = (config.ops_listen, config.ops_token.clone()) else {
        return Ok(None);
    };
    let listener = bind(addr).await?;
    let bound = local_addr(&listener, addr)?;
    let ops = Arc::new(OpsState {
        token,
        storage: storage.clone(),
        metrics: metrics.clone(),
    });
    let mut router = ops_router(ops);
    if let Some(management) = &config.management {
        router = router.nest(
            &management.path_prefix,
            management_router(config, management).await?,
        );
        tracing::info!(
            prefix = %management.path_prefix,
            read_only = management.read_only,
            payloads = ?management.payloads,
            "management API mounted on the operations listener",
        );
    }
    serve(servers, listener, router, stopped);
    Ok(Some(bound))
}

/// A Forge storage handle on the regional database with a pool of `max`
/// connections (plus Forge's one `LISTEN` connection).
///
/// Ingress opts in to deferred wakes: a batch commits without `NOTIFY`,
/// which in Postgres would hold a database-wide lock through the commit's
/// WAL flush and so serialize every concurrent batch, and the queue's wake
/// follows in a statement of its own.
async fn open_storage(config: &Config, max: u32, defer_wakes: bool) -> Result<Storage, RelayError> {
    let pg = PostgresStorage::open(config.database_url.expose(), max).await?;
    if defer_wakes {
        pg.defer_wakes();
    }
    Ok(Storage::from_one(Arc::new(pg)))
}

/// The ingress group commit: one batch in flight per free ingress connection.
fn ingress_batcher(config: &Config, storage: &Storage, metrics: &Metrics) -> Batcher {
    Batcher::for_storage(
        storage.clone(),
        BatchLimits {
            window: config.ingress_batch_window,
            max_requests: config.ingress_batch_max_requests,
            max_bytes: config.ingress_batch_max_bytes,
            // The pool's LISTEN holds one connection for as long as the
            // storage lives (sqlx's `PgListener::connect_with` keeps a pooled
            // connection), so one batch per remaining connection.
            max_in_flight: usize::try_from(config.ingress_max_connections.saturating_sub(1))
                .unwrap_or(1)
                .max(1),
        },
        config.enqueue_timeout,
        metrics.ingress().clone(),
    )
}

fn log_route(route: &Route) {
    tracing::info!(
        route = %route.name,
        path = %route.path,
        verifier = route.verifier.kind(),
        challenge = route.challenge.as_ref().map_or("none", |c| c.kind()),
        concurrency = route.concurrency,
        destination_host = route.destination_url.host_str().unwrap_or_default(),
        "route ready",
    );
    if matches!(route.verifier, Verifier::None) {
        tracing::warn!(
            route = %route.name,
            path = %route.path,
            "ROUTE ACCEPTS UNAUTHENTICATED REQUESTS: anyone who can reach this path can enqueue \
             deliveries to its destination (allow_unauthenticated = true)",
        );
    }
}

/// Start, run until `signal` resolves, then shut down gracefully.
pub async fn run_until(config: Config, signal: impl Future<Output = ()>) -> Result<(), RelayError> {
    let relay = start(config).await?;
    signal.await;
    tracing::info!("shutdown requested: closing listeners, draining deliveries");
    relay.shutdown().await;
    tracing::info!("forge-relay stopped");
    Ok(())
}

async fn bind(addr: SocketAddr) -> Result<TcpListener, RelayError> {
    TcpListener::bind(addr)
        .await
        .map_err(|source| RelayError::Bind { addr, source })
}

fn local_addr(listener: &TcpListener, addr: SocketAddr) -> Result<SocketAddr, RelayError> {
    listener
        .local_addr()
        .map_err(|source| RelayError::Bind { addr, source })
}

fn serve(
    servers: &mut JoinSet<()>,
    listener: TcpListener,
    app: Router,
    mut stopped: watch::Receiver<bool>,
) {
    servers.spawn(async move {
        let stop = async move {
            let _ = stopped.wait_for(|stop| *stop).await;
        };
        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(stop)
            .await
        {
            tracing::error!(error = %e, "listener failed");
        }
    });
}

#[derive(Debug)]
struct OpsState {
    token: Secret,
    storage: Storage,
    metrics: Arc<Metrics>,
}

/// The private operations router: `/metrics` behind the operations token.
/// The management API, when enabled, is nested beside it behind its own.
fn ops_router(state: Arc<OpsState>) -> Router {
    Router::new()
        .route("/metrics", get(metrics))
        .with_state(state)
}

/// Forge's management API (forge-jobs-api) over its own small pool, with
/// the relay policy registered on every route's queue — so the reported
/// policies and any cleanup it runs are the relay's — behind its own bearer
/// token. Read-only and with payloads hidden unless configured otherwise.
async fn management_router(config: &Config, m: &Management) -> Result<Router, RelayError> {
    let storage = open_storage(config, m.max_connections, false).await?;
    for route in &config.routes {
        storage.jobs.set_queue_policy(&route.name, relay_policy())?;
    }
    let opts = forge_jobs_api::RouterOptions::default()
        .with_mutations(if m.read_only {
            forge_jobs_api::MutationAccess::ReadOnly
        } else {
            forge_jobs_api::MutationAccess::All
        })
        .with_payloads(match m.payloads {
            ManagementPayloads::Full => forge_jobs_api::PayloadAccess::Full,
            _ => forge_jobs_api::PayloadAccess::Hidden,
        })
        .with_policies_known(true)
        .with_config_owner(WORKER_PREFIX);
    let token = Arc::new(m.token.clone());
    Ok(forge_jobs_api::build_router_with(Arc::new(storage), opts)
        // Its own fallback, so an unknown path under the prefix passes
        // the token check too instead of falling through unauthenticated.
        .fallback(|| async { StatusCode::NOT_FOUND })
        .layer(middleware::from_fn_with_state(
            token,
            require_management_token,
        )))
}

/// Every management request, unknown paths included, needs the management
/// token: a `401` says nothing about which routes exist.
async fn require_management_token(
    State(token): State<Arc<Secret>>,
    request: Request,
    next: Next,
) -> Response {
    if !bearer_matches(request.headers(), &token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}

fn bearer_matches(headers: &HeaderMap, token: &Secret) -> bool {
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    crate::verifier::tokens_match(given.as_bytes(), token.expose().as_bytes())
}

async fn metrics(State(state): State<Arc<OpsState>>, headers: HeaderMap) -> Response {
    if !bearer_matches(&headers, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.render(&state.storage).await,
    )
        .into_response()
}
