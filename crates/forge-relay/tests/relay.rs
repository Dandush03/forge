//! End-to-end tests of the relay against a real Postgres.
//!
//! Every test runs the relay with two routes: `signed`, an `hmac_sha256`
//! route with a `query_echo` challenge, and `token`, a `bearer` route. Each test gets its own database. Provide a server with
//! `TEST_DATABASE_URL` (as forge-jobs' CI does), or leave it unset to start
//! a `testcontainers` Postgres per test (needs a Docker daemon; set
//! `DOCKER_HOST` for colima). The container runs [`POSTGRES_TAG`], the
//! version CI's service runs, not the module's default.
//!
//! ```text
//! TEST_DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5433/postgres \
//!   cargo test -p forge-relay
//! ```

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::significant_drop_tightening,
    reason = "integration tests fail loudly on setup and assertion errors"
)]

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use forge_jobs::{PostgresStorage, Storage};
use forge_relay::app::{self, RunningRelay};
use forge_relay::batcher::{BatchLimits, Batcher, SubmitError};
use forge_relay::codec::{encode_base64, encode_hex};
use forge_relay::config::Config;
use forge_relay::envelope::Envelope;
use forge_relay::ingress;
use forge_relay::verifier::hmac_sha256;
use sqlx::Row as _;
use sqlx::postgres::{PgPool, PgPoolOptions};
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, ImageExt as _};

const SIGNED: &str = "signed";
const TOKEN: &str = "token";
const SIGNED_SECRET: &str = "test-signed-secret-not-real";
const HANDSHAKE_TOKEN: &str = "test-handshake-token-not-real";
const ROUTE_TOKEN: &str = "test-route-token-not-real";
const OPS_TOKEN: &str = "test-ops-token-0123456789";
const MGMT_TOKEN: &str = "test-management-token-0123456789";
const ACCESS_ID: &str = "test-access-id-not-real.access";
const ACCESS_SECRET: &str = "test-access-secret-not-real";
const PUBLIC_HOST: &str = "relay-public.example.test";
const SIGNED_DEST_PATH: &str = "/signed/in";
const TOKEN_DEST_PATH: &str = "/token/in";

// ─── database per test ─────────────────────────────────────────────────

struct TestDb {
    url: String,
    admin_url: String,
    name: String,
    _container: Option<ContainerAsync<Postgres>>,
    /// Held until the database is dropped (fields drop after `Drop::drop`).
    _slot: tokio::sync::SemaphorePermit<'static>,
}

/// Most tests holding a database at once. Each test's relay, storage and
/// helper pools open up to ~15 connections; twenty tests in parallel against
/// one shared server (`TEST_DATABASE_URL`, as in CI) went past Postgres's
/// default `max_connections` of 100, and the losers failed at random with a
/// pool timeout or a 503.
static DB_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(5);

impl Drop for TestDb {
    fn drop(&mut self) {
        let admin = self.admin_url.clone();
        let name = self.name.clone();
        let _ = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                if let Ok(pool) = PgPoolOptions::new().connect(&admin).await {
                    let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                        "DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"
                    )))
                    .execute(&pool)
                    .await;
                    pool.close().await;
                }
            });
        })
        .join();
    }
}

/// The container's Postgres, as in CI. The module's default is `11-alpine`,
/// older than the relay supports: `/readyz` asks for `pg_current_xact_id()`
/// (Postgres 13+), so on 11 every instance starts unready.
const POSTGRES_TAG: &str = "19";

/// Distinguishes databases created within the same clock tick.
static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

async fn test_db() -> TestDb {
    let slot = DB_SLOTS.acquire().await.expect("slots never close");
    let (admin_url, container) = match std::env::var("TEST_DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => (url, None),
        _ => {
            let c = Postgres::default()
                .with_tag(POSTGRES_TAG)
                .start()
                .await
                .expect("start postgres");
            let port = c.get_host_port_ipv4(5432).await.expect("port");
            (
                format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres"),
                Some(c),
            )
        }
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("relay_test_{nanos}_{}_{seq}", std::process::id());
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&admin_url)
        .await
        .expect("connect admin");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE \"{name}\"")))
        .execute(&admin)
        .await
        .expect("create database");
    admin.close().await;
    let url = with_database(&admin_url, &name);
    TestDb {
        url,
        admin_url,
        name,
        _container: container,
        _slot: slot,
    }
}

fn with_database(base: &str, db: &str) -> String {
    let (pre, query) = base
        .split_once('?')
        .map_or((base, None), |(p, q)| (p, Some(q)));
    let slash = pre.rfind('/').expect("url path");
    let mut out = format!("{}/{db}", &pre[..slash]);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    out
}

impl TestDb {
    async fn pool(&self) -> PgPool {
        PgPoolOptions::new()
            .max_connections(2)
            .connect(&self.url)
            .await
            .expect("test pool")
    }

    /// Storage with the relay policy registered on every route's queue, as
    /// every process sharing the database must have it.
    async fn storage(&self, config: &Config) -> Storage {
        let pg = PostgresStorage::open(&self.url, 3).await.expect("storage");
        let storage = Storage::from_one(Arc::new(pg));
        app::prepare_queues(&storage, config)
            .await
            .expect("prepare");
        storage
    }

    /// Make the database refuse every connection, and cut the open ones.
    async fn make_unavailable(&self) {
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect(&self.admin_url)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER DATABASE \"{}\" ALLOW_CONNECTIONS false",
            self.name
        )))
        .execute(&admin)
        .await
        .unwrap();
        sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1")
            .bind(&self.name)
            .execute(&admin)
            .await
            .unwrap();
        admin.close().await;
    }
}

/// The routes file the tests run with. The secrets are named, never inline.
fn routes_toml(signed_dest: &str, token_dest: &str) -> String {
    format!(
        r#"
listen = "127.0.0.1:0"
database_url_env = "TEST_RELAY_DATABASE_URL"
ingress_max_connections = 3
delivery_max_connections = 5
enqueue_timeout_secs = 2
readiness_timeout_secs = 2
shutdown_timeout_secs = 5
ops_listen = "127.0.0.1:0"
ops_token_env = "TEST_RELAY_OPS_TOKEN"

[[route]]
name = "{SIGNED}"
path = "/in/signed"
destination_url = "{signed_dest}"
forward_host = "{PUBLIC_HOST}"
forward_headers = ["content-type", "x-signature"]
max_body_bytes = 65536
concurrency = 2
connect_timeout_secs = 1
request_timeout_secs = 5
retry = {{ base_secs = 1, max_secs = 1, client_error_secs = 600 }}
verifier = {{ kind = "hmac_sha256", header = "x-signature", prefix = "sha256=", encoding = "hex", secret_env = "TEST_SIGNED_SECRET" }}
challenge = {{ kind = "query_echo", method = "GET", require = {{ "handshake.mode" = "subscribe" }}, token_param = "handshake.token", token_env = "TEST_HANDSHAKE_TOKEN", echo_param = "handshake.echo" }}

[[route]]
name = "{TOKEN}"
path = "/in/token"
destination_url = "{token_dest}"
forward_headers = ["content-type", "x-event-type"]
max_body_bytes = 65536
concurrency = 1
connect_timeout_secs = 1
request_timeout_secs = 5
retry = {{ base_secs = 1, max_secs = 1, client_error_secs = 600 }}
verifier = {{ kind = "bearer", secret_env = "TEST_ROUTE_TOKEN" }}
destination_headers = {{ "CF-Access-Client-Id" = "TEST_ACCESS_ID", "cf-access-client-secret" = "TEST_ACCESS_SECRET" }}
"#
    )
}

fn test_env(db: &TestDb) -> Vec<(&'static str, String)> {
    vec![
        ("TEST_RELAY_DATABASE_URL", db.url.clone()),
        ("TEST_RELAY_OPS_TOKEN", OPS_TOKEN.to_owned()),
        ("TEST_RELAY_MGMT_TOKEN", MGMT_TOKEN.to_owned()),
        ("TEST_SIGNED_SECRET", SIGNED_SECRET.to_owned()),
        ("TEST_HANDSHAKE_TOKEN", HANDSHAKE_TOKEN.to_owned()),
        ("TEST_ROUTE_TOKEN", ROUTE_TOKEN.to_owned()),
        ("TEST_ACCESS_ID", ACCESS_ID.to_owned()),
        ("TEST_ACCESS_SECRET", ACCESS_SECRET.to_owned()),
    ]
}

fn config2(db: &TestDb, signed_dest: &str, token_dest: &str) -> Config {
    let env = test_env(db);
    Config::from_toml(&routes_toml(signed_dest, token_dest), |name| {
        env.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
    })
    .expect("test config is valid")
}

/// [`config`] plus a `[management]` table.
fn config_with_management(db: &TestDb, management: &str) -> Config {
    let env = test_env(db);
    let text = format!(
        "{}\n[management]\n{management}\n",
        routes_toml("http://127.0.0.1:9/unused", "http://127.0.0.1:9/unused")
    );
    Config::from_toml(&text, |name| {
        env.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
    })
    .expect("test config is valid")
}

/// Both routes; the token route's destination is unused.
fn config(db: &TestDb, signed_dest: &str) -> Config {
    config2(db, signed_dest, "http://127.0.0.1:9/unused")
}

/// Hold a route's workers at zero so a test can inspect pending rows.
async fn pause(storage: &Storage, route: &str, paused: bool) {
    storage.config.set_paused(route, paused).await.unwrap();
}

async fn pause_all(storage: &Storage, paused: bool) {
    pause(storage, SIGNED, paused).await;
    pause(storage, TOKEN, paused).await;
}

// ─── mock destination ──────────────────────────────────────────────────

#[derive(Clone, Debug)]
enum Reply {
    Status(u16, Vec<(&'static str, String)>),
    Hang,
}

#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Default)]
struct Mock {
    script: Arc<Mutex<VecDeque<Reply>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Mock {
    fn then(&self, reply: Reply) -> &Self {
        self.script.lock().unwrap().push_back(reply);
        self
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn serve_on(&self, listener: tokio::net::TcpListener) -> SocketAddr {
        let addr = listener.local_addr().unwrap();
        let mock = self.clone();
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
            let mock = mock.clone();
            async move { mock.handle(&uri, &headers, body).await }
        });
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    }

    async fn spawn(&self) -> SocketAddr {
        self.serve_on(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap())
    }

    async fn handle(&self, uri: &Uri, headers: &HeaderMap, body: Bytes) -> Response {
        self.seen.lock().unwrap().push(Seen {
            path: uri.path().to_owned(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.as_str().to_owned(), v.to_str().unwrap().to_owned()))
                .collect(),
            body: body.to_vec(),
        });
        let reply = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Reply::Status(200, vec![]));
        match reply {
            Reply::Hang => std::future::pending().await,
            Reply::Status(code, headers) => {
                let mut resp = (StatusCode::from_u16(code).unwrap(), "mock body").into_response();
                for (k, v) in headers {
                    resp.headers_mut().insert(k, v.parse().unwrap());
                }
                resp
            }
        }
    }
}

fn signed_destination(addr: SocketAddr) -> String {
    format!("http://{addr}{SIGNED_DEST_PATH}")
}

fn token_destination(addr: SocketAddr) -> String {
    format!("http://{addr}{TOKEN_DEST_PATH}")
}

// ─── helpers ───────────────────────────────────────────────────────────

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn sample_body(marker: &str) -> Vec<u8> {
    // Non-ASCII, escaped and odd whitespace: any re-serialisation would change it.
    format!(
        "{{\"event\":\"created\",  \"items\":[{{\"id\":\"{marker}\",\"text\":\"ñandú \\u00e9 \\/ 😀\"}}]}}\n"
    )
    .into_bytes()
}

fn sign(body: &[u8]) -> String {
    format!(
        "sha256={}",
        encode_hex(&hmac_sha256(SIGNED_SECRET.as_bytes(), body))
    )
}

async fn post(
    relay: &RunningRelay,
    path: &str,
    body: &[u8],
    headers: &[(&str, &str)],
) -> StatusCode {
    let mut req = client()
        .post(format!("http://{}{path}", relay.public_addr()))
        .body(body.to_vec());
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.unwrap().status()
}

/// A JSON post on the signed route, plus a header the route does not keep.
async fn post_on_signed(relay: &RunningRelay, body: &[u8], signature: Option<&str>) -> StatusCode {
    let mut headers = vec![
        ("content-type", "application/json"),
        ("x-not-forwarded", "dropped"),
    ];
    if let Some(sig) = signature {
        headers.push(("x-signature", sig));
    }
    post(relay, "/in/signed", body, &headers).await
}

async fn post_signed(relay: &RunningRelay, body: &[u8]) -> StatusCode {
    post_on_signed(relay, body, Some(&sign(body))).await
}

async fn post_on_token(relay: &RunningRelay, body: &[u8], token: Option<&str>) -> StatusCode {
    let bearer = token.map(|t| format!("Bearer {t}"));
    let mut headers = vec![
        ("content-type", "application/vnd.example+json"),
        ("x-event-type", "order.created"),
    ];
    if let Some(b) = &bearer {
        headers.push(("authorization", b));
    }
    post(relay, "/in/token", body, &headers).await
}

async fn get(url: String) -> (StatusCode, String, Option<String>) {
    let resp = client().get(url).send().await.unwrap();
    let status = resp.status();
    let ct = resp
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned());
    (status, resp.text().await.unwrap(), ct)
}

async fn metrics(relay: &RunningRelay) -> String {
    client()
        .get(format!("http://{}/metrics", relay.ops_addr().unwrap()))
        .bearer_auth(OPS_TOKEN)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

#[derive(Debug, Clone)]
struct Row {
    id: String,
    queue: String,
    status: String,
    attempts: i32,
    last_error: Option<String>,
    scheduled_at: DateTime<Utc>,
    payload: serde_json::Value,
}

/// Every row on any relay route's queue, oldest first.
async fn rows(pool: &PgPool) -> Vec<Row> {
    sqlx::query(
        "SELECT id, queue_name, status, attempts, last_error, scheduled_at, payload::text AS payload
           FROM sync_queue WHERE queue_name = ANY($1) ORDER BY enqueued_at",
    )
    .bind(vec![SIGNED, TOKEN])
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|r| Row {
        id: r.get("id"),
        queue: r.get("queue_name"),
        status: r.get("status"),
        attempts: r.get("attempts"),
        last_error: r.get("last_error"),
        scheduled_at: r.get("scheduled_at"),
        payload: serde_json::from_str(r.get::<&str, _>("payload")).unwrap(),
    })
    .collect()
}

fn stored_headers(envelope: &Envelope) -> Vec<(String, String)> {
    envelope
        .headers
        .iter()
        .map(|(n, v)| (n.as_str().to_owned(), v.to_str().unwrap().to_owned()))
        .collect()
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

async fn wait_for<F, Fut>(what: &str, timeout: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    while !check().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The relay queues' `metric_bucket` rows as `(queue, metric, count)`.
/// Asserting on these is asserting the aggregate metrics hold only numbers
/// per queue and minute: nothing else is selected because nothing else is
/// in the row.
async fn aggregate_rows(pool: &PgPool) -> Vec<(String, String, i64)> {
    sqlx::query_as(
        "SELECT queue, metric, count FROM metric_bucket WHERE queue = ANY($1) ORDER BY metric",
    )
    .bind(vec![SIGNED, TOKEN])
    .fetch_all(pool)
    .await
    .unwrap()
}

fn aggregate_total(rows: &[(String, String, i64)], metric: &str) -> i64 {
    rows.iter()
        .filter(|(_, m, _)| m == metric)
        .map(|(_, _, n)| n)
        .sum()
}

async fn start(config: Config) -> RunningRelay {
    app::start(config).await.expect("relay starts")
}

/// A unique file under the system temp directory, removed on drop.
struct TempFile(std::path::PathBuf);

impl TempFile {
    fn with(contents: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-relay-test-{}-{nanos}-{seq}.toml",
            std::process::id()
        ));
        std::fs::write(&path, contents).unwrap();
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

// ─── ingress ───────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_valid_request_is_acknowledged_with_one_pending_row_holding_the_exact_bytes_and_headers()
{
    let db = test_db().await;
    let cfg = config(&db, "http://127.0.0.1:9/unused");
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let body = sample_body("ingress-1");
    let sig = sign(&body);
    assert_eq!(
        post_on_signed(&relay, &body, Some(&sig)).await,
        StatusCode::OK
    );

    let rows = rows(&pool).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].queue, SIGNED);
    assert_eq!(rows[0].status, "pending");
    assert_eq!(rows[0].payload["v"], 3);
    assert_eq!(
        rows[0].payload["body_b64"],
        forge_relay::codec::encode_base64(&body),
        "stored as base64"
    );
    let stored = Envelope::from_payload(&rows[0].payload).unwrap();
    assert_eq!(stored.body, body, "exact bytes are stored");
    assert_eq!(
        stored_headers(&stored),
        pairs(&[("content-type", "application/json"), ("x-signature", &sig)]),
        "exactly the allow-listed headers are stored"
    );

    let text = metrics(&relay).await;
    assert!(
        text.contains("forge_relay_requests_accepted_total{route=\"signed\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_requests_accepted_total{route=\"token\"} 0"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_queue_jobs{route=\"signed\",status=\"pending\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_queue_jobs{route=\"token\",status=\"pending\"} 0"),
        "{text}"
    );
    let unauth = client()
        .get(format!("http://{}/metrics", relay.ops_addr().unwrap()))
        .bearer_auth("wrong-token-0123456789")
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let (status, _, _) = get(format!("http://{}/metrics", relay.public_addr())).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "nothing operational on the public listener"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_batch_the_database_refuses_fails_every_request_in_it_and_stores_none() {
    let db = test_db().await;
    let cfg = config(&db, "http://127.0.0.1:9/unused");
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let pool = db.pool().await;
    let commits = Arc::new(forge_relay::metrics::IngressCommits::default());
    // A long window gathers every request below into one commit.
    let batcher = Batcher::for_storage(
        storage.clone(),
        BatchLimits {
            window: Duration::from_millis(300),
            max_requests: 64,
            max_bytes: 1 << 20,
            max_in_flight: 2,
        },
        Duration::from_secs(5),
        commits.clone(),
    );
    let envelope = |marker: &str| Envelope {
        body: sample_body(marker),
        headers: Vec::new(),
    };
    let submit = |req: forge_jobs::EnqueueRequest| {
        let batcher = batcher.clone();
        tokio::spawn(async move { batcher.submit(req, 100).await })
    };
    let mut waiters: Vec<_> = (0..5)
        .map(|i| submit(ingress::job(SIGNED, &envelope(&format!("ok-{i}")))))
        .collect();
    // jsonb refuses a NUL character: this row fails inside the statement.
    waiters.push(submit(
        forge_jobs::EnqueueRequest::new(forge_relay::JOB_KIND, serde_json::json!({ "s": "\u{0}" }))
            .on_queue(SIGNED),
    ));
    for waiter in waiters {
        let answer = waiter.await.unwrap();
        assert!(
            matches!(answer, Err(SubmitError::Failed(_))),
            "every request of the failed batch is refused: {answer:?}"
        );
    }
    assert!(rows(&pool).await.is_empty(), "no partial acceptance");
    assert_eq!(commits.commits(), 0);

    // The next batch commits, each request once.
    let ok: Vec<_> = (0..5)
        .map(|i| submit(ingress::job(SIGNED, &envelope(&format!("again-{i}")))))
        .collect();
    for waiter in ok {
        assert_eq!(waiter.await.unwrap(), Ok(()));
    }
    assert_eq!(rows(&pool).await.len(), 5);
    assert_eq!(commits.requests(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_requests_share_commits_and_each_200_is_one_stored_row() {
    let db = test_db().await;
    let cfg = config(&db, "http://127.0.0.1:9/unused");
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    // 64 connections in flight at once: more than one commit's worth, and
    // under a macOS listen backlog (128) that would reset the rest.
    let gate = Arc::new(tokio::sync::Semaphore::new(64));
    let posts: Vec<_> = (0..200)
        .map(|i| {
            let addr = relay.public_addr();
            let gate = gate.clone();
            tokio::spawn(async move {
                let _permit = gate.acquire_owned().await.unwrap();
                let body = sample_body(&format!("burst-{i}"));
                let sig = sign(&body);
                let status = client()
                    .post(format!("http://{addr}/in/signed"))
                    .header("content-type", "application/json")
                    .header("x-signature", sig)
                    .body(body.clone())
                    .send()
                    .await
                    .unwrap()
                    .status();
                (status, body)
            })
        })
        .collect();
    let mut accepted = Vec::new();
    for post in posts {
        let (status, body) = post.await.unwrap();
        assert_eq!(status, StatusCode::OK);
        accepted.push(body);
    }
    let mut stored: Vec<_> = rows(&pool)
        .await
        .iter()
        .map(|r| Envelope::from_payload(&r.payload).unwrap().body)
        .collect();
    stored.sort();
    accepted.sort();
    assert_eq!(stored, accepted, "every 200 is exactly one stored row");
    let ingress = relay.metrics().ingress();
    assert_eq!(ingress.requests(), 200);
    assert!(
        ingress.commits() <= 200 && ingress.commits() >= 1,
        "commits: {}",
        ingress.commits()
    );
    let text = metrics(&relay).await;
    assert!(
        text.contains("forge_relay_ingress_committed_requests_total 200"),
        "{text}"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_or_missing_signature_is_refused_and_nothing_is_enqueued() {
    let db = test_db().await;
    let relay = start(config(&db, "http://127.0.0.1:9/unused")).await;
    let pool = db.pool().await;
    let body = sample_body("forged");

    let wrong_key = format!(
        "sha256={}",
        encode_hex(&hmac_sha256(b"not-the-route-secret", &body))
    );
    let other_body = sign(b"{}");
    for sig in [
        Some(wrong_key.as_str()),
        Some(other_body.as_str()),
        Some("sha256=00"),
        None,
    ] {
        assert_eq!(
            post_on_signed(&relay, &body, sig).await,
            StatusCode::FORBIDDEN,
            "{sig:?}"
        );
    }
    assert!(rows(&pool).await.is_empty());
    let text = metrics(&relay).await;
    assert!(
        text.contains(
            "forge_relay_requests_rejected_total{route=\"signed\",reason=\"unauthenticated\"} 4"
        ),
        "{text}"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bearer_route_needs_its_token_and_never_forwards_it() {
    let db = test_db().await;
    let mock = Mock::default();
    let dest = mock.spawn().await;
    let cfg = config2(&db, "http://127.0.0.1:9/unused", &token_destination(dest));
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;
    let body = sample_body("token-1");

    for token in [None, Some("wrong"), Some("")] {
        assert_eq!(
            post_on_token(&relay, &body, token).await,
            StatusCode::FORBIDDEN,
            "{token:?}"
        );
    }
    let raw = post(
        &relay,
        "/in/token",
        &body,
        &[("authorization", ROUTE_TOKEN)],
    )
    .await;
    assert_eq!(raw, StatusCode::FORBIDDEN, "the Bearer scheme is required");
    assert!(rows(&pool).await.is_empty());

    assert_eq!(
        post_on_token(&relay, &body, Some(ROUTE_TOKEN)).await,
        StatusCode::OK
    );
    let row = rows(&pool).await.remove(0);
    assert_eq!(row.queue, TOKEN);
    let stored = Envelope::from_payload(&row.payload).unwrap();
    assert_eq!(
        stored_headers(&stored),
        pairs(&[
            ("content-type", "application/vnd.example+json"),
            ("x-event-type", "order.created")
        ])
    );

    // The first attempt fails, so the destination headers are seen on a
    // retry too.
    mock.then(Reply::Status(503, Vec::new()));
    pause(&storage, TOKEN, false).await;
    wait_for("token route delivery", Duration::from_secs(20), || async {
        rows(&pool).await.is_empty() && mock.seen().len() == 2
    })
    .await;
    for attempt in mock.seen() {
        assert_eq!(
            attempt.header("cf-access-client-id"),
            Some(ACCESS_ID),
            "destination header on every attempt"
        );
        assert_eq!(
            attempt.header("cf-access-client-secret"),
            Some(ACCESS_SECRET)
        );
    }
    let seen = mock.seen().remove(1);
    assert_eq!(seen.path, TOKEN_DEST_PATH);
    assert_eq!(seen.body, body);
    assert_eq!(
        seen.header("content-type"),
        Some("application/vnd.example+json")
    );
    assert_eq!(seen.header("x-event-type"), Some("order.created"));
    assert_eq!(
        seen.header("authorization"),
        None,
        "the relay's token stays"
    );
    assert_eq!(
        seen.header("host"),
        Some(dest.to_string().as_str()),
        "no forward_host: the destination's own host"
    );
    let text = metrics(&relay).await;
    assert!(
        text.contains(
            "forge_relay_requests_rejected_total{route=\"token\",reason=\"unauthenticated\"} 4"
        ),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_deliveries_total{route=\"token\"} 1"),
        "{text}"
    );
    assert!(
        !text.contains(ACCESS_ID) && !text.contains(ACCESS_SECRET),
        "destination header values never reach metrics"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_body_over_the_limit_is_refused_with_413_and_nothing_is_enqueued() {
    let db = test_db().await;
    let cfg = config(&db, "http://127.0.0.1:9/unused");
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let limit = cfg.routes[0].max_body_bytes;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let too_big = vec![b' '; limit + 1];
    assert_eq!(
        post_signed(&relay, &too_big).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert!(rows(&pool).await.is_empty());

    let at_limit = vec![b' '; limit];
    assert_eq!(post_signed(&relay, &at_limit).await, StatusCode::OK);
    assert_eq!(rows(&pool).await.len(), 1);
    assert!(
        metrics(&relay).await.contains(
            "forge_relay_requests_rejected_total{route=\"signed\",reason=\"oversize\"} 1"
        )
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn storage_unavailable_answers_503_and_readiness_fails_while_liveness_holds() {
    let db = test_db().await;
    let relay = start(config(&db, "http://127.0.0.1:9/unused")).await;
    let base = format!("http://{}", relay.public_addr());
    assert_eq!(get(format!("{base}/readyz")).await.0, StatusCode::OK);

    db.make_unavailable().await;

    let body = sample_body("db-down");
    assert_eq!(
        post_signed(&relay, &body).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        post_on_token(&relay, &body, Some(ROUTE_TOKEN)).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        get(format!("{base}/readyz")).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(get(format!("{base}/livez")).await.0, StatusCode::OK);
    let text = metrics(&relay).await;
    assert!(
        text.contains("forge_relay_enqueue_failed_total{route=\"signed\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_queue_up{route=\"signed\"} 0"),
        "{text}"
    );
    // Shutdown would wait on the dead database; the test runtime ends instead.
    drop(relay);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_query_echo_challenge_needs_the_required_params_and_the_token() {
    let db = test_db().await;
    let relay = start(config(&db, "http://127.0.0.1:9/unused")).await;
    let url = |path: &str, mode: &str, token: &str, challenge: Option<&str>| {
        let mut u = format!(
            "http://{}{path}?handshake.mode={mode}&handshake.token={token}",
            relay.public_addr()
        );
        if let Some(c) = challenge {
            u.push_str("&handshake.echo=");
            u.push_str(c);
        }
        u
    };
    let signed = "/in/signed";

    let (status, body, ct) = get(url(
        signed,
        "subscribe",
        HANDSHAKE_TOKEN,
        Some("1158201444"),
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "1158201444");
    assert!(ct.unwrap().starts_with("text/plain"));
    // Percent-encoded parameter names and values decode before matching.
    let encoded = format!(
        "http://{}{signed}?handshake%2Emode=subscribe&handshake.token={HANDSHAKE_TOKEN}&handshake.echo=a%20b",
        relay.public_addr()
    );
    assert_eq!(get(encoded).await.1, "a b");
    let repeated = format!(
        "{}&handshake.echo=2",
        url(signed, "subscribe", HANDSHAKE_TOKEN, Some("1"))
    );
    assert_eq!(
        get(repeated).await.0,
        StatusCode::FORBIDDEN,
        "a repeated parameter is refused"
    );

    for (mode, token, challenge) in [
        ("subscribe", "wrong", Some("1")),
        ("unsubscribe", HANDSHAKE_TOKEN, Some("1")),
        ("subscribe", HANDSHAKE_TOKEN, None),
    ] {
        assert_eq!(
            get(url(signed, mode, token, challenge)).await.0,
            StatusCode::FORBIDDEN
        );
    }
    // A route without a challenge does not answer GET.
    assert_eq!(
        get(url("/in/token", "subscribe", HANDSHAKE_TOKEN, Some("1")))
            .await
            .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    relay.shutdown().await;
}

#[tokio::test]
async fn the_binary_refuses_an_invalid_routes_file_with_a_clear_message() {
    let bad = routes_toml("http://127.0.0.1:9/a", "http://127.0.0.1:9/b")
        .replace("path = \"/in/token\"", "path = \"/readyz\"");
    let file = TempFile::with(&bad);
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_forge-relay"))
        .env("FORGE_RELAY_CONFIG", &file.0)
        .env(
            "TEST_RELAY_DATABASE_URL",
            "postgres://u:db-password-not-real@127.0.0.1:9/x",
        )
        .env("TEST_RELAY_OPS_TOKEN", OPS_TOKEN)
        .env("TEST_SIGNED_SECRET", SIGNED_SECRET)
        .env("TEST_HANDSHAKE_TOKEN", HANDSHAKE_TOKEN)
        .env("TEST_ROUTE_TOKEN", ROUTE_TOKEN)
        .env("TEST_ACCESS_ID", ACCESS_ID)
        .env("TEST_ACCESS_SECRET", ACCESS_SECRET)
        .env("RUST_LOG", "info")
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("invalid configuration"), "{text}");
    assert!(text.contains("route[token].path"), "{text}");
    assert!(text.contains("reserved"), "{text}");
    for secret in [
        SIGNED_SECRET,
        ROUTE_TOKEN,
        OPS_TOKEN,
        ACCESS_ID,
        ACCESS_SECRET,
        "db-password-not-real",
    ] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }

    let missing = TempFile::with(&routes_toml("http://127.0.0.1:9/a", "http://127.0.0.1:9/b"));
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_forge-relay"))
        .env("FORGE_RELAY_CONFIG", &missing.0)
        .env("TEST_RELAY_DATABASE_URL", "postgres://u:p@127.0.0.1:9/x")
        .env("TEST_RELAY_OPS_TOKEN", OPS_TOKEN)
        .env_remove("TEST_SIGNED_SECRET")
        .output()
        .await
        .unwrap();
    assert!(!out.status.success());
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("route[signed].verifier.secret_env"), "{text}");
    assert!(text.contains("TEST_SIGNED_SECRET"), "{text}");
}

// ─── routing isolation ─────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_request_on_one_route_never_reaches_another_routes_queue_or_destination() {
    let db = test_db().await;
    let signed_mock = Mock::default();
    let token_mock = Mock::default();
    let signed_dest = signed_mock.spawn().await;
    let token_dest = token_mock.spawn().await;
    let cfg = config2(
        &db,
        &signed_destination(signed_dest),
        &token_destination(token_dest),
    );
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let mut signed_bodies = Vec::new();
    let mut token_bodies = Vec::new();
    for i in 0..4 {
        let m = sample_body(&format!("iso-signed-{i}"));
        let p = sample_body(&format!("iso-token-{i}"));
        assert_eq!(post_signed(&relay, &m).await, StatusCode::OK);
        assert_eq!(
            post_on_token(&relay, &p, Some(ROUTE_TOKEN)).await,
            StatusCode::OK
        );
        signed_bodies.push(m);
        token_bodies.push(p);
    }
    // Each route's credentials are worthless on the other route.
    let crossed = sample_body("crossed");
    let sig = sign(&crossed);
    let bearer = format!("Bearer {ROUTE_TOKEN}");
    assert_eq!(
        post(&relay, "/in/token", &crossed, &[("x-signature", &sig)]).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(
            &relay,
            "/in/signed",
            &crossed,
            &[("authorization", &bearer)]
        )
        .await,
        StatusCode::FORBIDDEN
    );

    let stored = rows(&pool).await;
    assert_eq!(stored.len(), 8);
    for row in &stored {
        let body = Envelope::from_payload(&row.payload).unwrap().body;
        let expected = if signed_bodies.contains(&body) {
            SIGNED
        } else {
            assert!(token_bodies.contains(&body));
            TOKEN
        };
        assert_eq!(row.queue, expected, "a row on the wrong route's queue");
    }

    pause_all(&storage, false).await;
    wait_for("both routes drained", Duration::from_secs(30), || async {
        rows(&pool).await.is_empty()
            && signed_mock.seen().len() == 4
            && token_mock.seen().len() == 4
    })
    .await;
    for seen in signed_mock.seen() {
        assert_eq!(seen.path, SIGNED_DEST_PATH);
        assert!(signed_bodies.contains(&seen.body), "foreign body at signed");
        assert_eq!(seen.header("host"), Some(PUBLIC_HOST));
        assert!(seen.header("x-event-type").is_none());
    }
    for seen in token_mock.seen() {
        assert_eq!(seen.path, TOKEN_DEST_PATH);
        assert!(token_bodies.contains(&seen.body), "foreign body at token");
        assert!(seen.header("x-signature").is_none());
    }
    let text = metrics(&relay).await;
    assert!(
        text.contains("forge_relay_deliveries_total{route=\"signed\"} 4"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_deliveries_total{route=\"token\"} 4"),
        "{text}"
    );
    relay.shutdown().await;
}

// ─── delivery ──────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn delivery_is_byte_identical_forwards_host_and_headers_and_leaves_nothing_behind() {
    let db = test_db().await;
    let mock = Mock::default();
    let dest = mock.spawn().await;
    let cfg = config(&db, &signed_destination(dest));
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let marker = "e2e-marker-7f3a9c";
    let body = sample_body(marker);
    let sig = sign(&body);
    assert_eq!(
        post_on_signed(&relay, &body, Some(&sig)).await,
        StatusCode::OK
    );
    let job_id = rows(&pool).await[0].id.clone();

    pause(&storage, SIGNED, false).await;
    wait_for("delivery and deletion", Duration::from_secs(20), || async {
        rows(&pool).await.is_empty() && mock.seen().len() == 1
    })
    .await;

    let seen = mock.seen().remove(0);
    assert_eq!(seen.body, body, "byte-identical body");
    assert_eq!(seen.path, SIGNED_DEST_PATH);
    assert_eq!(
        seen.header("x-signature"),
        Some(sig.as_str()),
        "original signature"
    );
    assert_eq!(
        seen.header("host"),
        Some(PUBLIC_HOST),
        "public Host forwarded"
    );
    assert_eq!(seen.header("content-type"), Some("application/json"));
    assert_eq!(seen.header("x-not-forwarded"), None, "only the allow-list");
    let names: Vec<&str> = seen.headers.iter().map(|(k, _)| k.as_str()).collect();
    for name in &names {
        assert!(
            [
                "host",
                "content-type",
                "x-signature",
                "content-length",
                "user-agent",
                "accept"
            ]
            .contains(name),
            "unexpected header {name} in {names:?}"
        );
    }

    // Let the timeline flush tick (2 s) and a process heartbeat pass.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let count = |sql: &'static str| {
        let pool = pool.clone();
        let id = job_id.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(
        count("SELECT count(*) FROM sync_queue WHERE id = $1").await,
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM queue_event WHERE job_id = $1").await,
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM queue_process WHERE current_job = $1").await,
        0
    );
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue_event WHERE queue_name = ANY($1)")
            .bind(vec![SIGNED, TOKEN])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(events, 0, "no timeline rows for the relay queues");

    // Neither the content, the signature nor the job id survives anywhere.
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let hex_marker = encode_hex(marker.as_bytes());
    let hex_sig = encode_hex(sig.as_bytes());
    let b64_body = encode_base64(&body);
    let b64_sig = encode_base64(sig.as_bytes());
    for table in tables {
        for needle in [
            marker,
            hex_marker.as_str(),
            hex_sig.as_str(),
            b64_body.as_str(),
            b64_sig.as_str(),
            job_id.as_str(),
        ] {
            let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT count(*) FROM \"{table}\" t WHERE t::text LIKE '%' || $1 || '%'"
            )))
            .bind(needle)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(n, 0, "{needle} still in {table}");
        }
    }
    assert!(
        metrics(&relay)
            .await
            .contains("forge_relay_deliveries_total{route=\"signed\"} 1")
    );
    relay.shutdown().await;

    // Shutdown wrote the aggregate metrics: counts per queue and minute,
    // and still nothing of the request anywhere (metric_bucket included).
    let agg = aggregate_rows(&pool).await;
    assert_eq!(aggregate_total(&agg, forge_jobs::metric::AGG_ENQUEUED), 1);
    assert_eq!(aggregate_total(&agg, forge_jobs::metric::AGG_COMPLETED), 1);
    assert!(
        agg.iter()
            .all(|(q, m, _)| q == SIGNED && forge_jobs::metric::AGGREGATE.contains(&m.as_str())),
        "only aggregate rows of the route's queue: {agg:?}"
    );
    assert!(
        agg.iter()
            .all(|(_, m, _)| m != forge_jobs::metric::AGG_PROC_MS
                && m != forge_jobs::metric::AGG_TOTAL_MS),
        "one delivery is under the latency threshold"
    );
    for needle in [
        marker,
        hex_marker.as_str(),
        hex_sig.as_str(),
        b64_body.as_str(),
        b64_sig.as_str(),
        job_id.as_str(),
    ] {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM metric_bucket t WHERE t::text LIKE '%' || $1 || '%'",
        )
        .bind(needle)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0, "{needle} in metric_bucket");
    }
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue_event WHERE queue_name = ANY($1)")
            .bind(vec![SIGNED, TOKEN])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(events, 0, "still no timeline rows after shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backlog_is_delivered_in_batches_including_a_v2_row_and_leaves_no_rows_or_events() {
    let db = test_db().await;
    let mock = Mock::default();
    let dest = mock.spawn().await;
    let cfg = config(&db, &signed_destination(dest));
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let mut sent = Vec::new();
    for i in 0..30 {
        let body = sample_body(&format!("backlog-{i}"));
        assert_eq!(post_signed(&relay, &body).await, StatusCode::OK);
        sent.push(body);
    }
    // A row written by the previous release, in the hex layout.
    let old = sample_body("stored-as-v2");
    let sig = sign(&old);
    storage
        .jobs
        .enqueue(
            forge_jobs::EnqueueRequest::new(
                forge_relay::JOB_KIND,
                serde_json::json!({
                    "v": 2,
                    "body_hex": encode_hex(&old),
                    "headers": [
                        {"name": "content-type", "value_hex": encode_hex(b"application/json")},
                        {"name": "x-signature", "value_hex": encode_hex(sig.as_bytes())},
                    ],
                }),
            )
            .on_queue(SIGNED),
        )
        .await
        .unwrap();
    sent.push(old.clone());
    assert_eq!(rows(&pool).await.len(), 31);

    pause(&storage, SIGNED, false).await;
    wait_for("the backlog drains", Duration::from_secs(30), || async {
        rows(&pool).await.is_empty() && mock.seen().len() == 31
    })
    .await;
    let seen = mock.seen();
    let mut delivered: Vec<Vec<u8>> = seen.iter().map(|r| r.body.clone()).collect();
    delivered.sort();
    sent.sort();
    assert_eq!(delivered, sent, "every job delivered exactly once");
    let v2 = seen.iter().find(|r| r.body == old).unwrap();
    assert_eq!(v2.header("x-signature"), Some(sig.as_str()));

    tokio::time::sleep(Duration::from_secs(3)).await;
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue_event WHERE queue_name = ANY($1)")
            .bind(vec![SIGNED, TOKEN])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(events, 0, "no timeline rows for the relay queues");
    assert!(
        metrics(&relay)
            .await
            .contains("forge_relay_deliveries_total{route=\"signed\"} 31")
    );
    relay.shutdown().await;

    // 30 through ingress (the 31st was written straight into the queue),
    // 31 delivered, all of them counted, still no event row.
    let agg = aggregate_rows(&pool).await;
    assert_eq!(aggregate_total(&agg, forge_jobs::metric::AGG_ENQUEUED), 30);
    assert_eq!(aggregate_total(&agg, forge_jobs::metric::AGG_COMPLETED), 31);
    let latency = aggregate_total(&agg, forge_jobs::metric::AGG_TOTAL_MS);
    assert!(
        latency == 0 || latency >= forge_jobs::AGGREGATE_LATENCY_MIN_SAMPLES,
        "latency only from contributions of at least the threshold: {latency}"
    );
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue_event WHERE queue_name = ANY($1)")
            .bind(vec![SIGNED, TOKEN])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(events, 0, "still no timeline rows after shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_503_is_retried_and_the_job_is_deleted_after_the_200() {
    let db = test_db().await;
    let mock = Mock::default();
    mock.then(Reply::Status(503, vec![]));
    let dest = mock.spawn().await;
    let relay = start(config(&db, &signed_destination(dest))).await;
    let pool = db.pool().await;

    let body = sample_body("retry-503");
    assert_eq!(post_signed(&relay, &body).await, StatusCode::OK);
    wait_for("retry then delivery", Duration::from_secs(20), || async {
        rows(&pool).await.is_empty() && mock.seen().len() == 2
    })
    .await;
    let seen = mock.seen();
    assert_eq!(seen[0].body, seen[1].body);
    let text = metrics(&relay).await;
    assert!(
        text.contains("forge_relay_delivery_retries_total{route=\"signed\",class=\"http_5xx\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_deliveries_total{route=\"signed\"} 1"),
        "{text}"
    );
    // Two forward attempts were timed; one delivery's age was recorded.
    assert!(
        text.contains("forge_relay_delivery_duration_seconds_count{route=\"signed\"} 2"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_delivery_age_seconds_count{route=\"signed\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_delivery_age_seconds_bucket{route=\"signed\",le=\"+Inf\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("forge_relay_delivery_age_seconds_count{route=\"token\"} 0"),
        "{text}"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_outage_longer_than_the_old_max_attempts_keeps_the_job_and_recovery_delivers_it() {
    let db = test_db().await;
    // Reserve a port, then leave it closed: connections are refused.
    let reserved = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port_addr = reserved.local_addr().unwrap();
    drop(reserved);
    let cfg = config(&db, &signed_destination(port_addr));
    let storage = db.storage(&cfg).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let body = sample_body("long-outage");
    assert_eq!(post_signed(&relay, &body).await, StatusCode::OK);
    wait_for("more than 5 attempts", Duration::from_secs(60), || async {
        rows(&pool).await.first().is_some_and(|r| r.attempts >= 7)
    })
    .await;
    let row = rows(&pool).await.remove(0);
    assert_ne!(row.status, "dead");
    assert_eq!(row.last_error.as_deref(), Some("connect"));
    forge_jobs::cleanup_once(&storage).await.unwrap();
    assert_eq!(storage.jobs.count_by_status(SIGNED).await.unwrap().dead, 0);
    assert_eq!(
        rows(&pool).await.len(),
        1,
        "cleanup keeps the undelivered job"
    );

    // The destination comes back on the same address.
    let mock = Mock::default();
    mock.serve_on(tokio::net::TcpListener::bind(port_addr).await.unwrap());
    wait_for("recovery delivery", Duration::from_secs(20), || async {
        rows(&pool).await.is_empty()
    })
    .await;
    assert_eq!(mock.seen()[0].body, body);
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_is_not_followed_and_is_retried_later() {
    let db = test_db().await;
    let mock = Mock::default();
    mock.then(Reply::Status(
        302,
        vec![("location", "/elsewhere".to_owned())],
    ));
    let dest = mock.spawn().await;
    let relay = start(config(&db, &signed_destination(dest))).await;
    let pool = db.pool().await;

    assert_eq!(
        post_signed(&relay, &sample_body("redirect")).await,
        StatusCode::OK
    );
    wait_for("the failed attempt", Duration::from_secs(20), || async {
        rows(&pool)
            .await
            .first()
            .is_some_and(|r| r.status == "failed")
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let row = rows(&pool).await.remove(0);
    assert_eq!(row.last_error.as_deref(), Some("http_302"));
    assert!(
        row.scheduled_at - Utc::now() > chrono::Duration::minutes(9),
        "long backoff"
    );
    let paths: Vec<String> = mock.seen().into_iter().map(|s| s.path).collect();
    assert_eq!(
        paths,
        vec![SIGNED_DEST_PATH.to_owned()],
        "redirect not followed"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_after_on_429_delays_only_that_job() {
    let db = test_db().await;
    let mock = Mock::default();
    mock.then(Reply::Status(429, vec![("retry-after", "30".to_owned())]));
    let dest = mock.spawn().await;
    let mut cfg = config(&db, &signed_destination(dest));
    // Retry-After is capped at retry.max; leave room above 30 s.
    cfg.routes[0].retry.max = Duration::from_mins(1);
    cfg.validate().unwrap();
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    assert_eq!(
        post_signed(&relay, &sample_body("429-a")).await,
        StatusCode::OK
    );
    assert_eq!(
        post_signed(&relay, &sample_body("429-b")).await,
        StatusCode::OK
    );
    pause(&storage, SIGNED, false).await;

    wait_for(
        "one delivered, one throttled",
        Duration::from_secs(20),
        || async {
            let r = rows(&pool).await;
            r.len() == 1 && r[0].status == "failed" && mock.seen().len() == 2
        },
    )
    .await;
    let row = rows(&pool).await.remove(0);
    assert_eq!(row.last_error.as_deref(), Some("http_429"));
    let wait = row.scheduled_at - Utc::now();
    assert!(
        wait > chrono::Duration::seconds(20) && wait <= chrono::Duration::seconds(31),
        "Retry-After honoured per job: {wait}"
    );
    let queue = storage.config.get_queue(SIGNED).await.unwrap().unwrap();
    assert!(
        queue.throttled_until.is_none(),
        "the queue is not cooled down"
    );
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_killed_mid_delivery_is_recovered_by_another_worker() {
    let db = test_db().await;
    let mock = Mock::default();
    mock.then(Reply::Hang);
    let dest = mock.spawn().await;
    let cfg = config(&db, &signed_destination(dest));
    let storage = db.storage(&cfg).await;
    let pool = db.pool().await;

    let body = sample_body("crash");
    let envelope = Envelope {
        headers: vec![
            (
                HeaderName::from_static("content-type"),
                HeaderValue::from_static("application/json"),
            ),
            (
                HeaderName::from_static("x-signature"),
                HeaderValue::from_str(&sign(&body)).unwrap(),
            ),
        ],
        body: body.clone(),
    };
    ingress::enqueue(&storage, SIGNED, &envelope).await.unwrap();

    // Worker A: a separate relay process that hangs inside the delivery.
    let file = TempFile::with(
        &routes_toml(&signed_destination(dest), "http://127.0.0.1:9/unused")
            .replace("request_timeout_secs = 5", "request_timeout_secs = 300"),
    );
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_forge-relay"))
        .env("FORGE_RELAY_CONFIG", &file.0)
        .envs(test_env(&db))
        .env("RUST_LOG", "error")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    wait_for(
        "worker A holds the delivery",
        Duration::from_secs(30),
        || async { mock.seen().len() == 1 },
    )
    .await;
    let row = rows(&pool).await.remove(0);
    assert_eq!(row.status, "in_progress");

    child.kill().await.unwrap();
    let _ = child.wait().await;

    // The heartbeat goes stale (forced here instead of waiting 60 s) and the
    // reaper revives the job without making it dead.
    sqlx::query("UPDATE sync_queue SET heartbeat_at = now() - interval '10 minutes' WHERE id = $1")
        .bind(&row.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(forge_jobs::reap_stale_jobs(&storage).await.unwrap(), 1);
    assert_eq!(rows(&pool).await[0].status, "failed");

    // Worker B delivers it.
    let relay = start(cfg).await;
    wait_for("worker B delivers", Duration::from_secs(30), || async {
        rows(&pool).await.is_empty()
    })
    .await;
    let seen = mock.seen();
    assert_eq!(seen.len(), 2, "one hung attempt, one delivery");
    assert_eq!(seen[1].body, body);
    assert_eq!(seen[1].header("x-signature"), Some(sign(&body).as_str()));
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cleanup_at_large_ages_never_removes_undelivered_jobs() {
    let db = test_db().await;
    let cfg = config(&db, "http://127.0.0.1:9/unused");
    let storage = db.storage(&cfg).await;
    let pool = db.pool().await;

    let envelope = Envelope {
        body: sample_body("old"),
        headers: vec![(
            HeaderName::from_static("x-signature"),
            HeaderValue::from_static("sha256=00"),
        )],
    };
    for route in [SIGNED, TOKEN] {
        storage.config.set_retention(route, 0, 0).await.unwrap();
    }
    for route in [SIGNED, SIGNED, TOKEN] {
        ingress::enqueue(&storage, route, &envelope).await.unwrap();
    }
    // A control job on a default queue, to prove the sweep does run.
    storage.config.ensure_queue("control", 1).await.unwrap();
    storage.config.set_retention("control", 0, 0).await.unwrap();
    storage
        .jobs
        .enqueue(
            forge_jobs::EnqueueRequest::new("other", serde_json::json!({})).on_queue("control"),
        )
        .await
        .unwrap();

    let ids: Vec<String> = rows(&pool).await.into_iter().map(|r| r.id).collect();
    for (id, status) in ids.iter().zip(["pending", "failed", "dead"]) {
        sqlx::query(
            "UPDATE sync_queue SET status = $2, enqueued_at = now() - interval '1000 days',
                    scheduled_at = now() - interval '1000 days',
                    completed_at = now() - interval '1000 days' WHERE id = $1",
        )
        .bind(id)
        .bind(status)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "UPDATE sync_queue SET status = 'dead', completed_at = now() - interval '1000 days'
          WHERE queue_name = 'control'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let report = forge_jobs::cleanup_once(&storage).await.unwrap();
    assert_eq!(report.dead_deleted, 1, "only the control job is swept");
    assert_eq!(rows(&pool).await.len(), 3, "undelivered relay jobs remain");
    for row in rows(&pool).await {
        assert_eq!(Envelope::from_payload(&row.payload).unwrap(), envelope);
    }
}

// ─── management API ────────────────────────────────────────────────────

/// A request to the operations listener with an optional bearer token.
async fn ops_request(
    relay: &RunningRelay,
    method: reqwest::Method,
    path: &str,
    token: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, String) {
    let mut req = client().request(
        method,
        format!("http://{}{path}", relay.ops_addr().unwrap()),
    );
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(b) = body {
        req = req
            .header("content-type", "application/json")
            .body(b.to_string());
    }
    let resp = req.send().await.unwrap();
    (resp.status(), resp.text().await.unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_management_api_is_not_mounted_by_default() {
    let db = test_db().await;
    let cfg = config(&db, "http://127.0.0.1:9/unused");
    assert!(cfg.management.is_none());
    let relay = start(cfg).await;
    for token in [None, Some(OPS_TOKEN), Some(MGMT_TOKEN)] {
        let (status, _) = ops_request(
            &relay,
            reqwest::Method::GET,
            "/forge/capabilities",
            token,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    relay.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_management_api_is_read_only_hides_payloads_and_needs_its_own_token() {
    use reqwest::Method;
    let db = test_db().await;
    let cfg = config_with_management(&db, "enabled = true\ntoken_env = \"TEST_RELAY_MGMT_TOKEN\"");
    let storage = db.storage(&cfg).await;
    pause_all(&storage, true).await;
    let relay = start(cfg).await;
    let pool = db.pool().await;

    let body = sample_body("management-secret-marker");
    let sig = sign(&body);
    assert_eq!(
        post_on_signed(&relay, &body, Some(&sig)).await,
        StatusCode::OK
    );
    let stored = rows(&pool).await;
    assert_eq!(stored.len(), 1);
    let id = stored[0].id.clone();

    // Its own token: none, a wrong one and the /metrics token are refused,
    // on real and unknown paths alike.
    for path in [
        "/forge/capabilities",
        "/forge/queue/overview",
        "/forge/nope",
    ] {
        for token in [None, Some("wrong-token-0123456789"), Some(OPS_TOKEN)] {
            let (status, _) = ops_request(&relay, Method::GET, path, token, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} with {token:?}");
        }
    }
    // And the management token cannot scrape /metrics.
    let (status, _) = ops_request(&relay, Method::GET, "/metrics", Some(MGMT_TOKEN), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = ops_request(&relay, Method::GET, "/metrics", Some(OPS_TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "the scrape still works");
    // Nothing of it on the public listener.
    let (status, _, _) = get(format!("http://{}/forge/capabilities", relay.public_addr())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let mgmt = Some(MGMT_TOKEN);
    let (status, caps) = ops_request(&relay, Method::GET, "/forge/capabilities", mgmt, None).await;
    assert_eq!(status, StatusCode::OK);
    let caps: serde_json::Value = serde_json::from_str(&caps).unwrap();
    assert_eq!(caps["read_only"], true);
    assert_eq!(caps["payloads"], "hidden");
    assert_eq!(caps["policies_known"], true);
    assert_eq!(caps["config_owner"], "forge-relay");

    // The relay policy is reported for every route's queue.
    let (_, overview) = ops_request(&relay, Method::GET, "/forge/queue/overview", mgmt, None).await;
    let overview: serde_json::Value = serde_json::from_str(&overview).unwrap();
    for name in [SIGNED, TOKEN] {
        let q = overview
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == name)
            .unwrap_or_else(|| panic!("{name} in the overview"));
        assert_eq!(
            q["policy"],
            serde_json::json!({ "delete_on_success": true, "never_dead": true })
        );
    }

    // The job is listed and inspectable, without its payload.
    let list = serde_json::json!({ "filter": {}, "limit": 10, "offset": 0 });
    let (status, page) =
        ops_request(&relay, Method::POST, "/forge/jobs/list", mgmt, Some(list)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains(&id));
    let (status, job) = ops_request(
        &relay,
        Method::GET,
        &format!("/forge/jobs/inspect/{id}"),
        mgmt,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let job_json: serde_json::Value = serde_json::from_str(&job).unwrap();
    assert_eq!(job_json["payload"], serde_json::Value::Null);
    assert_eq!(job_json["payload_redacted"], true);
    for leaked in [page.as_str(), job.as_str()] {
        assert!(
            !leaked.contains("management-secret-marker"),
            "body leaked: {leaked}"
        );
        assert!(!leaked.contains(&sig), "signature leaked: {leaked}");
        assert!(!leaked.contains("body_b64"), "envelope leaked: {leaked}");
    }
    // A payload search would be a content oracle.
    let search = serde_json::json!({
        "filter": { "payload_search": "management-secret" }, "limit": 10, "offset": 0
    });
    let (status, _) =
        ops_request(&relay, Method::POST, "/forge/jobs/list", mgmt, Some(search)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // No destructive route exists, and nothing moved.
    for (path, body) in [
        (
            "/forge/jobs/delete".to_owned(),
            serde_json::json!({ "ids": [id] }),
        ),
        (
            "/forge/jobs/delete-by-status".to_owned(),
            serde_json::json!({ "status": "pending" }),
        ),
        (
            "/forge/jobs/retry-all-by-status".to_owned(),
            serde_json::json!({ "status": "failed" }),
        ),
        (
            "/forge/jobs/requeue".to_owned(),
            serde_json::json!({ "ids": [id] }),
        ),
        ("/forge/jobs/enqueue-demo".to_owned(), serde_json::json!({})),
        ("/forge/queue/cleanup".to_owned(), serde_json::json!({})),
        (
            format!("/forge/queue/{SIGNED}/paused"),
            serde_json::json!({ "paused": false }),
        ),
        (
            format!("/forge/queue/{SIGNED}/max-workers"),
            serde_json::json!({ "n": 9 }),
        ),
    ] {
        let (status, _) = ops_request(&relay, Method::POST, &path, mgmt, Some(body)).await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED,
            "{path} answered {status}"
        );
    }
    let after = rows(&pool).await;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, id);
    assert_eq!(after[0].status, "pending");
    relay.shutdown().await;
}
