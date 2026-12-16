//! `relay-bench` — throughput of forge-relay against a real Postgres.
//!
//! Starts a local mock destination (answers `200`, optionally after a fixed
//! latency), runs N `forge-relay` processes (the release binary) on one
//! fresh database per scenario, drives HMAC-signed requests at the public
//! path from C concurrent closed-loop clients, and reports three things:
//!
//! - **ingress**: deliveries paused, so only the public path works. Accepted
//!   requests per second (a `200` is a committed enqueue) and the client's
//!   p50/p95/p99 latency.
//! - **drain**: ingress stopped, a prefilled backlog delivered. Messages per
//!   second accepted by the destination, from the first delivery on.
//! - **combined**: both at once from an empty queue. Ingress req/s, delivered
//!   msg/s and whether the backlog grows (rows per second over the window).
//!
//! Each scenario gets its own database (created, then dropped with
//! `FORCE`), so no run sees another's rows or bloat. Postgres keeps its own
//! settings (`fsync` and `synchronous_commit` on, unless
//! `BENCH_SYNC_COMMIT=off`, which sets it off on the scenario's database
//! only).
//!
//! ```text
//! cargo build --release -p forge-relay --bin forge-relay --example relay-bench
//! BENCH_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:55432/postgres \
//!   target/release/examples/relay-bench
//! ```
//!
//! Settings (environment, all optional except the database; lists are
//! comma-separated and swept as a cartesian product per mode):
//!
//! | variable | default | meaning |
//! |----------|---------|---------|
//! | `BENCH_DATABASE_URL` | — | admin URL of the Postgres server (required) |
//! | `BENCH_RELAY_BIN` | `target/release/forge-relay` | the relay binary |
//! | `BENCH_MODES` | `ingress,drain,combined` | which phases to run |
//! | `BENCH_BODY_BYTES` | `1024,65536` | request body sizes |
//! | `BENCH_ROUTE_CONCURRENCY` | `2,8,32` | the route's `concurrency` (drain, combined) |
//! | `BENCH_CLIENTS` | `16,64` | concurrent clients (ingress, combined) |
//! | `BENCH_LATENCY_MS` | `0,50` | destination latency (drain, combined) |
//! | `BENCH_INSTANCES` | `1,2` | relay processes on the same database |
//! | `BENCH_WARMUP_SECS` | `2` | client time not measured |
//! | `BENCH_DURATION_SECS` | `10` | measured window (drain: its cap) |
//! | `BENCH_INGRESS_POOL` | relay default | each relay's `ingress_max_connections` |
//! | `BENCH_DELIVERY_POOL` | relay default | each relay's `delivery_max_connections` |
//! | `BENCH_BATCH_WINDOW_MS` | relay default | each relay's `ingress_batch_window_ms` |
//! | `BENCH_BATCH_MAX` | relay default | each relay's `ingress_batch_max_requests` |
//! | `BENCH_CLAIM_BATCH` | relay default | each relay's `delivery_claim_batch` |
//! | `BENCH_SYNC_COMMIT` | `on` | `off` sets `synchronous_commit = off` on the scenario database |
//! | `BENCH_RATE` | `0` | total client requests per second, spread over the clients (`0`: closed loop, as fast as answers come back) |
//! | `BENCH_LOG_DIR` | system temp | where each relay's stderr is written |
//!
//! Client, mock destination and relays share one host, so they compete for
//! the same CPUs; read the numbers as that machine's, not as a capacity
//! promise.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a benchmark program reports on stdout and progress on stderr"
)]
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rates and percentiles are approximate by design"
)]
#![allow(
    clippy::too_many_lines,
    reason = "each phase is a linear top-to-bottom script"
)]

use std::env;
use std::error::Error;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use forge_jobs::{PostgresStorage, Storage};
use forge_relay::app;
use forge_relay::codec::encode_hex;
use forge_relay::config::Config;
use forge_relay::envelope::Envelope;
use forge_relay::ingress;
use forge_relay::verifier::hmac_sha256;
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokio::process::{Child, Command};

type AnyResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const ROUTE: &str = "bench";
const PATH: &str = "/in/signed";
const SIG_HEADER: &str = "x-signature";
const SECRET: &str = "bench-signed-secret-not-real";
const SECRET_ENV: &str = "BENCH_SIGNED_SECRET";
/// Time for Forge's supervisors (1 s tick) and the rebalancer (5 s tick) to
/// settle every instance's worker share.
const SETTLE: Duration = Duration::from_secs(6);
/// Raw body bytes a drain backlog may hold, to bound the database's size.
const BACKLOG_BYTES: usize = 256 * 1024 * 1024;
/// Largest drain backlog, whatever the body size.
const BACKLOG_ROWS: usize = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ingress,
    Drain,
    Combined,
}

impl FromStr for Mode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ingress" => Ok(Self::Ingress),
            "drain" => Ok(Self::Drain),
            "combined" => Ok(Self::Combined),
            other => Err(format!("unknown mode `{other}`")),
        }
    }
}

#[derive(Debug, Clone)]
struct Settings {
    admin_url: String,
    relay_bin: PathBuf,
    modes: Vec<Mode>,
    bodies: Vec<usize>,
    route_concurrency: Vec<u16>,
    clients: Vec<usize>,
    latency_ms: Vec<u64>,
    instances: Vec<usize>,
    warmup: Duration,
    duration: Duration,
    /// Global relay settings written into the routes file, when set.
    knobs: Vec<(&'static str, u64)>,
    sync_commit_off: bool,
    rate: u32,
    log_dir: PathBuf,
}

fn var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn list<T: FromStr>(name: &str, default: &str) -> AnyResult<Vec<T>>
where
    T::Err: std::fmt::Display,
{
    var(name)
        .unwrap_or_else(|| default.to_owned())
        .split(',')
        .map(|v| {
            v.trim()
                .parse::<T>()
                .map_err(|e| format!("{name}: `{v}`: {e}").into())
        })
        .collect()
}

fn one<T: FromStr>(name: &str, default: T) -> AnyResult<T>
where
    T::Err: std::fmt::Display,
{
    var(name).map_or(Ok(default), |v| {
        v.trim()
            .parse()
            .map_err(|e| format!("{name}: `{v}`: {e}").into())
    })
}

impl Settings {
    fn from_env() -> AnyResult<Self> {
        let admin_url = var("BENCH_DATABASE_URL")
            .or_else(|| var("TEST_DATABASE_URL"))
            .ok_or("set BENCH_DATABASE_URL to the Postgres server's admin URL")?;
        let relay_bin = var("BENCH_RELAY_BIN").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/release/forge-relay"),
            PathBuf::from,
        );
        Ok(Self {
            admin_url,
            relay_bin,
            modes: list("BENCH_MODES", "ingress,drain,combined")?,
            bodies: list("BENCH_BODY_BYTES", "1024,65536")?,
            route_concurrency: list("BENCH_ROUTE_CONCURRENCY", "2,8,32")?,
            clients: list("BENCH_CLIENTS", "16,64")?,
            latency_ms: list("BENCH_LATENCY_MS", "0,50")?,
            instances: list("BENCH_INSTANCES", "1,2")?,
            warmup: Duration::from_secs(one("BENCH_WARMUP_SECS", 2)?),
            duration: Duration::from_secs(one("BENCH_DURATION_SECS", 10)?),
            knobs: [
                ("BENCH_INGRESS_POOL", "ingress_max_connections"),
                ("BENCH_DELIVERY_POOL", "delivery_max_connections"),
                ("BENCH_BATCH_WINDOW_MS", "ingress_batch_window_ms"),
                ("BENCH_BATCH_MAX", "ingress_batch_max_requests"),
                ("BENCH_CLAIM_BATCH", "delivery_claim_batch"),
            ]
            .into_iter()
            .filter_map(|(var, key)| {
                one::<u64>(var, u64::MAX)
                    .map(|v| (v != u64::MAX).then_some((key, v)))
                    .transpose()
            })
            .collect::<AnyResult<_>>()?,
            sync_commit_off: var("BENCH_SYNC_COMMIT").is_some_and(|v| v == "off"),
            rate: one("BENCH_RATE", 0)?,
            log_dir: var("BENCH_LOG_DIR").map_or_else(env::temp_dir, PathBuf::from),
        })
    }
}

// ─── mock destination ─────────────────────────────────────────────────

/// Counts what it accepts; answers `200` after `latency_ms`.
#[derive(Debug, Default)]
struct Mock {
    delivered: AtomicU64,
    latency_ms: AtomicU64,
}

impl Mock {
    fn delivered(&self) -> u64 {
        self.delivered.load(Ordering::Relaxed)
    }
}

async fn sink(State(mock): State<Arc<Mock>>, body: Bytes) -> StatusCode {
    let latency = mock.latency_ms.load(Ordering::Relaxed);
    if latency > 0 {
        tokio::time::sleep(Duration::from_millis(latency)).await;
    }
    drop(body);
    mock.delivered.fetch_add(1, Ordering::Relaxed);
    StatusCode::OK
}

/// Serve the mock on its own 4-thread runtime, apart from the clients.
fn start_mock(mock: Arc<Mock>) -> AnyResult<SocketAddr> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("mock-destination")
        .enable_all()
        .build()?;
    std::thread::spawn(move || {
        runtime.block_on(async move {
            let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                return;
            };
            let app = Router::new()
                .fallback(sink)
                .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
                .with_state(mock);
            let _ = axum::serve(listener, app).await;
        });
    });
    Ok(addr)
}

// ─── relays and their database ────────────────────────────────────────

fn routes_toml(destination: SocketAddr, concurrency: u16, knobs: &[(&str, u64)]) -> String {
    let knobs = knobs.iter().fold(String::new(), |mut out, (k, v)| {
        let _ = writeln!(out, "{k} = {v}");
        out
    });
    format!(
        r#"
listen = "127.0.0.1:0"
{knobs}

[[route]]
name = "{ROUTE}"
path = "{PATH}"
destination_url = "http://{destination}/sink"
forward_headers = ["content-type", "{SIG_HEADER}"]
max_body_bytes = 1048576
concurrency = {concurrency}
retry = {{ base_secs = 1, max_secs = 5, client_error_secs = 30 }}
verifier = {{ kind = "hmac_sha256", header = "{SIG_HEADER}", prefix = "sha256=", encoding = "hex", secret_env = "{SECRET_ENV}" }}
"#
    )
}

/// One scenario's database, relays and handles. Dropping the relays kills
/// them; [`Scenario::finish`] also drops the database.
struct Scenario {
    admin_url: String,
    db_name: String,
    relays: Vec<(Child, SocketAddr)>,
    storage: Storage,
    pool: PgPool,
    _config_file: TempFile,
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

static SEQ: AtomicU64 = AtomicU64::new(0);

fn unique(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{prefix}_{}_{nanos}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

fn with_database(base: &str, db: &str) -> AnyResult<String> {
    let (pre, query) = base
        .split_once('?')
        .map_or((base, None), |(p, q)| (p, Some(q)));
    let slash = pre.rfind('/').ok_or("the database URL has no path")?;
    let mut out = format!("{}/{db}", &pre[..slash]);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    Ok(out)
}

fn free_port() -> AnyResult<SocketAddr> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?)
}

impl Scenario {
    async fn start(
        s: &Settings,
        destination: SocketAddr,
        concurrency: u16,
        instances: usize,
    ) -> AnyResult<Self> {
        let db_name = unique("relay_bench");
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(&s.admin_url)
            .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE \"{db_name}\""
        )))
        .execute(&admin)
        .await?;
        if s.sync_commit_off {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER DATABASE \"{db_name}\" SET synchronous_commit = off"
            )))
            .execute(&admin)
            .await?;
        }
        admin.close().await;
        let db_url = with_database(&s.admin_url, &db_name)?;

        let toml = routes_toml(destination, concurrency, &s.knobs);
        let config_file = TempFile(s.log_dir.join(format!("{}.toml", unique("relay-bench"))));
        std::fs::write(&config_file.0, &toml)?;

        let mut relays = Vec::new();
        for i in 0..instances {
            let addr = free_port()?;
            let log = std::fs::File::create(s.log_dir.join(format!("{db_name}-relay{i}.log")))?;
            let child = Command::new(&s.relay_bin)
                .env("FORGE_RELAY_CONFIG", &config_file.0)
                .env("FORGE_RELAY_LISTEN", addr.to_string())
                .env("FORGE_RELAY_DATABASE_URL", &db_url)
                .env(SECRET_ENV, SECRET)
                .env("RUST_LOG", "warn")
                .stdout(std::process::Stdio::null())
                .stderr(log)
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| format!("spawn {}: {e}", s.relay_bin.display()))?;
            let mut relay = (child, addr);
            wait_ready(&mut relay).await?;
            relays.push(relay);
        }

        // The bench's own handle: the same queue policy every process on the
        // database registers, plus enough connections to prefill quickly.
        let env_db = db_url.clone();
        let config = Config::from_toml(&toml, |name| match name {
            "FORGE_RELAY_DATABASE_URL" => Some(env_db.clone()),
            SECRET_ENV => Some(SECRET.to_owned()),
            _ => None,
        })?;
        let storage = Storage::from_one(Arc::new(PostgresStorage::open(&db_url, 34).await?));
        app::prepare_queues(&storage, &config).await?;
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&db_url)
            .await?;
        Ok(Self {
            admin_url: s.admin_url.clone(),
            db_name,
            relays,
            storage,
            pool,
            _config_file: config_file,
        })
    }

    fn addrs(&self) -> Vec<SocketAddr> {
        self.relays.iter().map(|(_, a)| *a).collect()
    }

    async fn paused(&self, paused: bool) -> AnyResult<()> {
        self.storage.config.set_paused(ROUTE, paused).await?;
        Ok(())
    }

    async fn backlog(&self) -> AnyResult<i64> {
        Ok(
            sqlx::query_scalar("SELECT count(*) FROM sync_queue WHERE queue_name = $1")
                .bind(ROUTE)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    async fn finish(self) -> AnyResult<()> {
        for (mut child, _) in self.relays {
            let _ = child.kill().await;
        }
        self.pool.close().await;
        drop(self.storage);
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(&self.admin_url)
            .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)",
            self.db_name
        )))
        .execute(&admin)
        .await?;
        admin.close().await;
        Ok(())
    }
}

async fn wait_ready(relay: &mut (Child, SocketAddr)) -> AnyResult<()> {
    let client = reqwest::Client::new();
    let url = format!("http://{}/readyz", relay.1);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = relay.0.try_wait()? {
            return Err(format!("relay exited during startup: {status}").into());
        }
        if client
            .get(&url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("relay not ready after 60 s".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ─── clients ──────────────────────────────────────────────────────────

/// A JSON body of exactly `size` bytes with pseudo-random text, so storage
/// compression does not flatter large bodies.
fn body_of(size: usize) -> Bytes {
    const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let head = br#"{"event":"bench","data":""#;
    let tail = br#""}"#;
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(head);
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    while out.len() + tail.len() < size {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push(ALNUM[(x % ALNUM.len() as u64) as usize]);
    }
    out.extend_from_slice(tail);
    Bytes::from(out)
}

fn signature(body: &[u8]) -> String {
    format!(
        "sha256={}",
        encode_hex(&hmac_sha256(SECRET.as_bytes(), body))
    )
}

#[derive(Debug, Default)]
struct ClientStats {
    ok: u64,
    failed: u64,
    latencies_us: Vec<u32>,
}

impl ClientStats {
    fn merge(&mut self, other: Self) {
        self.ok += other.ok;
        self.failed += other.failed;
        self.latencies_us.extend(other.latencies_us);
    }

    fn percentile_ms(&self, p: f64) -> f64 {
        if self.latencies_us.is_empty() {
            return f64::NAN;
        }
        let i = ((p / 100.0) * (self.latencies_us.len() - 1) as f64).round() as usize;
        f64::from(self.latencies_us[i]) / 1000.0
    }
}

/// `clients` senders, spread over `addrs`, for `warmup + duration`: closed
/// loop when `rate` is 0, else each paced at `rate / clients` per second
/// (a sender that falls behind sends at once and does not catch up). Only
/// requests started inside the measured window count.
async fn drive(
    addrs: &[SocketAddr],
    clients: usize,
    body: &Bytes,
    rate: u32,
    warmup: Duration,
    duration: Duration,
) -> AnyResult<ClientStats> {
    let interval = (rate > 0).then(|| Duration::from_secs_f64(clients as f64 / f64::from(rate)));
    let http = reqwest::Client::builder()
        .pool_max_idle_per_host(clients)
        .tcp_nodelay(true)
        .build()?;
    let sig = HeaderValue::from_str(&signature(body))?;
    let start = Instant::now();
    let from = start + warmup;
    let until = from + duration;
    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..clients {
        let http = http.clone();
        let url = format!("http://{}{PATH}", addrs[i % addrs.len()]);
        let body = body.clone();
        let sig = sig.clone();
        tasks.spawn(async move {
            let mut tally = ClientStats::default();
            let mut next = start;
            loop {
                if let Some(interval) = interval {
                    tokio::time::sleep_until(next.into()).await;
                    next = (next + interval).max(Instant::now());
                }
                let sent = Instant::now();
                if sent >= until {
                    break;
                }
                let status = http
                    .post(&url)
                    .header("content-type", "application/json")
                    .header(HeaderName::from_static(SIG_HEADER), sig.clone())
                    .body(body.clone())
                    .send()
                    .await
                    .map(|r| r.status());
                if sent < from {
                    continue;
                }
                if matches!(status, Ok(s) if s == reqwest::StatusCode::OK) {
                    tally.ok += 1;
                    tally
                        .latencies_us
                        .push(u32::try_from(sent.elapsed().as_micros()).unwrap_or(u32::MAX));
                } else {
                    tally.failed += 1;
                }
            }
            tally
        });
    }
    let mut all = ClientStats::default();
    while let Some(stats) = tasks.join_next().await {
        all.merge(stats?);
    }
    all.latencies_us.sort_unstable();
    Ok(all)
}

// ─── phases ───────────────────────────────────────────────────────────

/// Print the measured window as Unix milliseconds on stderr (`window <from>
/// <to>`), so an outside sampler (CPU, memory) can keep only its samples.
fn mark_window(started: Instant, ended: Instant) {
    let now = Instant::now();
    let unix_ms = |at: Instant| {
        let back = now.saturating_duration_since(at);
        std::time::SystemTime::now()
            .checked_sub(back)
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis())
    };
    eprintln!("window {} {}", unix_ms(started), unix_ms(ended));
}

fn kib(bytes: usize) -> String {
    format!("{} KiB", bytes / 1024)
}

async fn ingress_phase(
    s: &Settings,
    mock: &Arc<Mock>,
    dest: SocketAddr,
    body_size: usize,
    instances: usize,
    clients: usize,
) -> AnyResult<String> {
    let sc = Scenario::start(s, dest, 8, instances).await?;
    sc.paused(true).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    mock.delivered.store(0, Ordering::Relaxed);
    let started = Instant::now() + s.warmup;
    let stats = drive(
        &sc.addrs(),
        clients,
        &body_of(body_size),
        s.rate,
        s.warmup,
        s.duration,
    )
    .await?;
    mark_window(started, started + s.duration);
    let rate = stats.ok as f64 / s.duration.as_secs_f64();
    let row = format!(
        "| {} | {instances} | {clients} | {rate:.0} | {:.1} | {:.1} | {:.1} | {} |",
        kib(body_size),
        stats.percentile_ms(50.0),
        stats.percentile_ms(95.0),
        stats.percentile_ms(99.0),
        stats.failed,
    );
    if mock.delivered() != 0 {
        eprintln!("warning: deliveries ran during an ingress-only phase");
    }
    sc.finish().await?;
    Ok(row)
}

async fn drain_phase(
    s: &Settings,
    mock: &Arc<Mock>,
    dest: SocketAddr,
    body_size: usize,
    instances: usize,
    concurrency: u16,
    latency_ms: u64,
) -> AnyResult<String> {
    let settle_until = Instant::now() + SETTLE;
    let sc = Scenario::start(s, dest, concurrency, instances).await?;
    sc.paused(true).await?;

    // Enough rows that the window does not run dry at the expected rate,
    // bounded by size.
    let need = if latency_ms == 0 {
        BACKLOG_ROWS
    } else {
        let per_sec = f64::from(concurrency) * 1000.0 / latency_ms as f64;
        (per_sec * s.duration.as_secs_f64() * 1.5) as usize + 200
    };
    let backlog = need.min(BACKLOG_BYTES / body_size).min(BACKLOG_ROWS);
    let body = body_of(body_size).to_vec();
    let envelope = Envelope {
        headers: vec![
            (
                HeaderName::from_static("content-type"),
                HeaderValue::from_static("application/json"),
            ),
            (
                HeaderName::from_static(SIG_HEADER),
                HeaderValue::from_str(&signature(&body))?,
            ),
        ],
        body,
    };
    let envelope = Arc::new(envelope);
    let mut fill = tokio::task::JoinSet::new();
    let feeders = 32;
    for f in 0..feeders {
        let storage = sc.storage.clone();
        let envelope = envelope.clone();
        let n = backlog / feeders + usize::from(f < backlog % feeders);
        fill.spawn(async move {
            for _ in 0..n {
                ingress::enqueue(&storage, ROUTE, &envelope).await?;
            }
            Ok::<(), forge_jobs::StorageError>(())
        });
    }
    while let Some(done) = fill.join_next().await {
        done??;
    }
    tokio::time::sleep_until(settle_until.into()).await;

    mock.latency_ms.store(latency_ms, Ordering::Relaxed);
    mock.delivered.store(0, Ordering::Relaxed);
    let unpaused = Instant::now();
    sc.paused(false).await?;
    while mock.delivered() == 0 {
        if unpaused.elapsed() > Duration::from_secs(15) {
            return Err("no delivery within 15 s of unpausing".into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let ramp = unpaused.elapsed();
    let first = Instant::now();
    let base = mock.delivered();
    let total = backlog as u64;
    while mock.delivered() < total && first.elapsed() < s.duration {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let elapsed = first.elapsed().as_secs_f64();
    mark_window(first, Instant::now());
    let delivered = mock.delivered() - base;
    let rate = delivered as f64 / elapsed;
    let row = format!(
        "| {} | {instances} | {concurrency} | {latency_ms} ms | {backlog} | {rate:.0} | {:.1} |",
        kib(body_size),
        ramp.as_secs_f64(),
    );
    sc.paused(true).await?;
    sc.finish().await?;
    Ok(row)
}

#[allow(
    clippy::too_many_arguments,
    reason = "one argument per swept dimension"
)]
async fn combined_phase(
    s: &Settings,
    mock: &Arc<Mock>,
    dest: SocketAddr,
    body_size: usize,
    instances: usize,
    concurrency: u16,
    clients: usize,
    latency_ms: u64,
) -> AnyResult<String> {
    let sc = Scenario::start(s, dest, concurrency, instances).await?;
    mock.latency_ms.store(latency_ms, Ordering::Relaxed);
    tokio::time::sleep(SETTLE).await;
    mock.delivered.store(0, Ordering::Relaxed);

    let sampler = {
        let pool = sc.pool.clone();
        let mock = mock.clone();
        let (warmup, duration) = (s.warmup, s.duration);
        tokio::spawn(async move {
            let count = |pool: PgPool| async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM sync_queue WHERE queue_name = $1",
                )
                .bind(ROUTE)
                .fetch_one(&pool)
                .await
            };
            tokio::time::sleep(warmup).await;
            let t0 = Instant::now();
            let (d0, b0) = (mock.delivered(), count(pool.clone()).await?);
            tokio::time::sleep(duration).await;
            let (d1, b1) = (mock.delivered(), count(pool).await?);
            mark_window(t0, Instant::now());
            Ok::<_, sqlx::Error>((t0.elapsed(), d1 - d0, b0, b1))
        })
    };
    let stats = drive(
        &sc.addrs(),
        clients,
        &body_of(body_size),
        s.rate,
        s.warmup,
        s.duration,
    )
    .await?;
    let (window, delivered, b0, b1) = sampler.await??;
    let ingress = stats.ok as f64 / s.duration.as_secs_f64();
    let delivery = delivered as f64 / window.as_secs_f64();
    let growth = (b1 - b0) as f64 / window.as_secs_f64();
    let backlog_end = sc.backlog().await?;
    let row = format!(
        "| {} | {instances} | {concurrency} | {clients} | {latency_ms} ms | {ingress:.0} | {:.1} | {delivery:.0} | {growth:+.0} | {backlog_end} |",
        kib(body_size),
        stats.percentile_ms(99.0),
    );
    sc.paused(true).await?;
    sc.finish().await?;
    Ok(row)
}

async fn describe_server(s: &Settings) -> AnyResult<()> {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&s.admin_url)
        .await?;
    let version: String = sqlx::query_scalar("SELECT version()")
        .fetch_one(&pool)
        .await?;
    println!("server: {version}");
    for setting in [
        "fsync",
        "synchronous_commit",
        "wal_sync_method",
        "full_page_writes",
        "shared_buffers",
        "max_connections",
    ] {
        let value: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SHOW {setting}")))
            .fetch_one(&pool)
            .await?;
        println!("  {setting} = {value}");
    }
    if s.sync_commit_off {
        println!("  (synchronous_commit = off on every scenario database)");
    }
    pool.close().await;
    Ok(())
}

#[tokio::main]
async fn main() -> AnyResult<()> {
    let s = Settings::from_env()?;
    if !s.relay_bin.exists() {
        return Err(format!(
            "{} not found: build it with `cargo build --release -p forge-relay`",
            s.relay_bin.display()
        )
        .into());
    }
    describe_server(&s).await?;
    println!(
        "relay: {} | warmup {} s, window {} s | settings {} | sync_commit {} | client rate {}",
        s.relay_bin.display(),
        s.warmup.as_secs(),
        s.duration.as_secs(),
        if s.knobs.is_empty() {
            "defaults".to_owned()
        } else {
            s.knobs
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        },
        if s.sync_commit_off { "off" } else { "on" },
        if s.rate == 0 {
            "closed loop".to_owned()
        } else {
            format!("{} req/s", s.rate)
        },
    );
    let mock = Arc::new(Mock::default());
    let dest = start_mock(mock.clone())?;

    for mode in &s.modes {
        let mut rows = Vec::new();
        match mode {
            Mode::Ingress => {
                println!("\n### ingress (deliveries paused)\n");
                println!(
                    "| body | instances | clients | accepted req/s | p50 ms | p95 ms | p99 ms | non-200 |"
                );
                println!("|---|---|---|---|---|---|---|---|");
                for &body in &s.bodies {
                    for &instances in &s.instances {
                        for &clients in &s.clients {
                            let row =
                                ingress_phase(&s, &mock, dest, body, instances, clients).await?;
                            println!("{row}");
                            rows.push(row);
                        }
                    }
                }
            }
            Mode::Drain => {
                println!("\n### drain (ingress stopped, prefilled backlog)\n");
                println!(
                    "| body | instances | route concurrency | destination latency | backlog | delivered msg/s | ramp s |"
                );
                println!("|---|---|---|---|---|---|---|");
                for &body in &s.bodies {
                    for &instances in &s.instances {
                        for &concurrency in &s.route_concurrency {
                            for &latency in &s.latency_ms {
                                let row = drain_phase(
                                    &s,
                                    &mock,
                                    dest,
                                    body,
                                    instances,
                                    concurrency,
                                    latency,
                                )
                                .await?;
                                println!("{row}");
                                rows.push(row);
                            }
                        }
                    }
                }
            }
            Mode::Combined => {
                println!("\n### combined (ingress and delivery at once, from empty)\n");
                println!(
                    "| body | instances | route concurrency | clients | destination latency | ingress req/s | ingress p99 ms | delivered msg/s | backlog rows/s | backlog at end |"
                );
                println!("|---|---|---|---|---|---|---|---|---|---|");
                for &body in &s.bodies {
                    for &instances in &s.instances {
                        for &concurrency in &s.route_concurrency {
                            for &clients in &s.clients {
                                for &latency in &s.latency_ms {
                                    let row = combined_phase(
                                        &s,
                                        &mock,
                                        dest,
                                        body,
                                        instances,
                                        concurrency,
                                        clients,
                                        latency,
                                    )
                                    .await?;
                                    println!("{row}");
                                    rows.push(row);
                                }
                            }
                        }
                    }
                }
            }
        }
        eprintln!("{mode:?}: {} scenarios", rows.len());
    }
    Ok(())
}
