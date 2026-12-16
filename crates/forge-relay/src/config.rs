//! Settings, read once at startup from a TOML file plus four environment
//! overrides.
//!
//! The file, named by `FORGE_RELAY_CONFIG`, holds the global settings and a
//! list of `[[route]]` tables. Like forge-jobs' `queue_database.toml`, it
//! never holds a secret: every secret is named by the environment variable
//! that carries it (`secret_env = "ORDERS_SECRET"`), and a literal secret
//! key is an unknown field. Secrets are held in [`Secret`], whose `Debug`
//! output is redacted.
//!
//! A named secret is read from the environment first and then, when
//! `FORGE_RELAY_SECRETS_DIR` names a directory, from the file of the same
//! name in it (`ORDERS_SECRET` → `<dir>/ORDERS_SECRET`, one trailing newline
//! dropped). That is how a secret reaches a process without sitting in its
//! environment or in a container's stored configuration: a tmpfs mounted
//! read-only, the way Docker secrets and systemd credentials are passed.
//!
//! Only the global settings that differ per instance or carry a secret can
//! be overridden from the environment, and the environment wins:
//! `FORGE_RELAY_LISTEN`, `FORGE_RELAY_DATABASE_URL`,
//! `FORGE_RELAY_OPS_LISTEN` and `FORGE_RELAY_OPS_TOKEN`.
//!
//! ```toml
//! listen = "0.0.0.0:8080"
//! database_url_env = "RELAY_DATABASE_URL"
//!
//! [[route]]
//! name = "orders"
//! path = "/webhooks/orders"
//! destination_url = "https://app.internal/hooks/orders"
//! forward_headers = ["content-type", "x-signature"]
//! verifier = { kind = "hmac_sha256", header = "x-signature", encoding = "base64", secret_env = "ORDERS_SECRET" }
//! # Optional: static headers the relay adds to every delivery, each value a
//! # named secret (e.g. Cloudflare Access service-token credentials).
//! destination_headers = { "cf-access-client-id" = "ORDERS_ACCESS_ID", "cf-access-client-secret" = "ORDERS_ACCESS_SECRET" }
//! ```
//!
//! The full key reference is in the crate README. [`Config::validate`]
//! enforces every cross-field rule and fails with a message naming the key,
//! never a secret's value.

use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use axum::http::{HeaderName, HeaderValue, header};
use serde::Deserialize;

use crate::verifier::{Challenge, SignatureEncoding, Verifier};

/// Environment variable naming the TOML settings file.
pub const CONFIG_FILE_ENV: &str = "FORGE_RELAY_CONFIG";
/// Environment variable naming a directory of secret files (optional).
pub const SECRETS_DIR_ENV: &str = "FORGE_RELAY_SECRETS_DIR";
/// Prefix of the environment overrides.
pub const ENV_PREFIX: &str = "FORGE_RELAY_";

/// Default largest accepted body of a route (1 MiB).
pub const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;

/// Most delivery slots a route may configure: Forge's per-queue worker cap.
pub const MAX_CONCURRENCY: u16 = 64;

/// Default size of the ingress connection pool (and most ingress commits in
/// flight at once).
pub const DEFAULT_INGRESS_CONNECTIONS: u32 = 8;
/// Default size of the delivery connection pool (Forge's workers, claims,
/// heartbeats, finalizes and background loops).
pub const DEFAULT_DELIVERY_CONNECTIONS: u32 = 8;

/// Default most jobs one delivery claim takes (never more than the free
/// delivery slots).
pub const DEFAULT_CLAIM_BATCH: usize = 32;

/// Default most requests in one ingress commit.
pub const DEFAULT_BATCH_MAX_REQUESTS: usize = 128;
/// Default byte budget of one ingress commit (4 MiB of bodies).
pub const DEFAULT_BATCH_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Largest accepted `ingress_batch_window_ms`.
pub const MAX_BATCH_WINDOW: Duration = Duration::from_millis(1000);
/// Largest accepted `ingress_batch_max_requests`.
pub const MAX_BATCH_REQUESTS: usize = 10_000;

/// Default mount point of the management API on the operations listener.
pub const DEFAULT_MANAGEMENT_PREFIX: &str = "/forge";
/// Default size of the management API's own connection pool.
pub const DEFAULT_MANAGEMENT_CONNECTIONS: u32 = 2;
/// Largest accepted `management.max_connections`.
pub const MAX_MANAGEMENT_CONNECTIONS: u32 = 16;

/// Paths a route may not take: the public health endpoints and the private
/// operations endpoint.
pub const RESERVED_PATHS: &[&str] = &["/livez", "/readyz", "/metrics"];

/// Headers a route may neither forward nor add as a destination header:
/// hop-by-hop headers, and those the relay sets itself (`Host`, the body
/// length).
const UNFORWARDABLE: &[&str] = &[
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "upgrade",
    "expect",
];

/// A secret value. `Debug` never shows it; read it with [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wrap a secret value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret itself. Never log the result.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

/// A settings error. Messages name the key, never a secret's value.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// A required value is absent.
    #[error("missing `{key}`: {hint}")]
    Missing {
        /// The key, e.g. `route[orders].verifier.secret_env`.
        key: String,
        /// Where the value was looked for.
        hint: String,
    },
    /// A value does not parse or breaks a rule.
    #[error("invalid `{key}`: {reason}")]
    Invalid {
        /// The offending key.
        key: String,
        /// Why it was rejected (never the value of a secret).
        reason: String,
    },
    /// The settings file could not be read or parsed.
    #[error("settings file {path}: {reason}")]
    File {
        /// The file named by `FORGE_RELAY_CONFIG`.
        path: String,
        /// The read or parse failure (no source excerpt).
        reason: String,
    },
}

fn invalid(key: impl Into<String>, reason: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        key: key.into(),
        reason: reason.into(),
    }
}

/// Delays applied to a route's failed delivery attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// First transient delay.
    pub base: Duration,
    /// Cap of the transient curve and of an honoured `Retry-After`.
    pub max: Duration,
    /// Delay after a configuration-class failure (3xx / non-429 4xx).
    pub client_error: Duration,
}

impl RetryPolicy {
    /// `min(base * 2^(attempt-1), max)`; `attempt` counts from 1.
    #[must_use]
    pub fn backoff(&self, attempt: i32) -> Duration {
        let exp = u32::try_from(attempt.saturating_sub(1).max(0))
            .unwrap_or(0)
            .min(30);
        self.base.saturating_mul(1u32 << exp).min(self.max)
    }
}

/// One public path, its verifier, its Forge queue and its destination.
#[derive(Debug, Clone)]
pub struct Route {
    /// Route name; also the Forge queue name and the metrics `route` label.
    pub name: String,
    /// Public path (`POST`, and `GET` when a challenge is configured).
    pub path: String,
    /// The one forwarding destination, fixed at startup.
    pub destination_url: reqwest::Url,
    /// `Host` header sent to the destination; the destination's own host
    /// when unset.
    pub forward_host: Option<String>,
    /// Request headers stored with the body and forwarded, in this order.
    pub forward_headers: Vec<HeaderName>,
    /// Static headers added to every delivery, each value a named secret
    /// (e.g. Cloudflare Access `cf-access-client-id` /
    /// `cf-access-client-secret`). Never stored with a request, never logged;
    /// redacted from `Debug`.
    pub destination_headers: Vec<(HeaderName, Secret)>,
    /// Largest accepted body, in bytes.
    pub max_body_bytes: usize,
    /// Regional delivery slots: Forge `max_workers` of this route's queue.
    pub concurrency: u16,
    /// Destination connect deadline.
    pub connect_timeout: Duration,
    /// Destination total request deadline.
    pub request_timeout: Duration,
    /// Delays of failed attempts.
    pub retry: RetryPolicy,
    /// Request authentication.
    pub verifier: Verifier,
    /// Must be `true` exactly when `verifier` is [`Verifier::None`].
    pub allow_unauthenticated: bool,
    /// Optional `GET` handshake.
    pub challenge: Option<Challenge>,
}

/// Whether the management API returns payloads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ManagementPayloads {
    /// No payload leaves the relay, and payload search is refused (the
    /// default).
    #[default]
    Hidden,
    /// Payloads, including the stored signature headers, are returned.
    Full,
}

/// The optional management API (forge-jobs-api) mounted on the operations
/// listener, for Forge's monitoring panel.
#[derive(Debug, Clone)]
pub struct Management {
    /// Where it is nested on the operations listener, e.g. `/forge`.
    pub path_prefix: String,
    /// Its own bearer token; never the operations (`/metrics`) token.
    pub token: Secret,
    /// Mount only the reads (the default).
    pub read_only: bool,
    /// Whether payloads are returned.
    pub payloads: ManagementPayloads,
    /// Connections of its own pool on the regional database.
    pub max_connections: u32,
}

/// Everything the relay needs, resolved and validated.
#[derive(Debug, Clone)]
pub struct Config {
    /// Public listener: the routes, `/livez`, `/readyz`.
    pub listen: SocketAddr,
    /// This region's Postgres queue database.
    pub database_url: Secret,
    /// Connections of the ingress pool. One is held for good by the pool's
    /// `LISTEN`, so at most this many minus one ingress commits are in flight.
    pub ingress_max_connections: u32,
    /// Connections of the delivery pool, used by Forge's workers and
    /// background loops (claims, heartbeats, finalizes, rebalancing).
    pub delivery_max_connections: u32,
    /// Most jobs one delivery claim takes; a claim never takes more than the
    /// route's free delivery slots on this instance.
    pub delivery_claim_batch: usize,
    /// How long ingress waits for the durable enqueue before answering `503`.
    pub enqueue_timeout: Duration,
    /// How long the first request of an ingress commit waits for others
    /// while a connection is free (zero: it never waits).
    pub ingress_batch_window: Duration,
    /// Most requests in one ingress commit.
    pub ingress_batch_max_requests: usize,
    /// An ingress commit stops taking requests once its bodies add up to
    /// this many bytes.
    pub ingress_batch_max_bytes: usize,
    /// Deadline of the readiness write probe.
    pub readiness_timeout: Duration,
    /// How long shutdown waits for in-flight deliveries.
    pub shutdown_timeout: Duration,
    /// Private operations listener (`/metrics`), if any.
    pub ops_listen: Option<SocketAddr>,
    /// Bearer token of the operations listener.
    pub ops_token: Option<Secret>,
    /// The management API on the operations listener, when enabled.
    pub management: Option<Management>,
    /// The routes, at least one.
    pub routes: Vec<Route>,
}

// ─── file schema ───────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    listen: Option<SocketAddr>,
    database_url_env: Option<String>,
    /// Replaced by the two pools; refused with a message naming them.
    database_max_connections: Option<u32>,
    ingress_max_connections: Option<u32>,
    delivery_max_connections: Option<u32>,
    delivery_claim_batch: Option<usize>,
    enqueue_timeout_secs: Option<u64>,
    ingress_batch_window_ms: Option<u64>,
    ingress_batch_max_requests: Option<usize>,
    ingress_batch_max_bytes: Option<usize>,
    readiness_timeout_secs: Option<u64>,
    shutdown_timeout_secs: Option<u64>,
    ops_listen: Option<SocketAddr>,
    ops_token_env: Option<String>,
    management: Option<FileManagement>,
    #[serde(default, rename = "route")]
    routes: Vec<FileRoute>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileManagement {
    #[serde(default)]
    enabled: bool,
    path_prefix: Option<String>,
    token_env: Option<String>,
    read_only: Option<bool>,
    #[serde(default)]
    payloads: ManagementPayloads,
    max_connections: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRoute {
    name: String,
    path: String,
    destination_url: String,
    forward_host: Option<String>,
    forward_headers: Vec<String>,
    /// Header name → name of the secret holding its value.
    #[serde(default)]
    destination_headers: BTreeMap<String, String>,
    max_body_bytes: Option<usize>,
    concurrency: Option<u16>,
    connect_timeout_secs: Option<u64>,
    request_timeout_secs: Option<u64>,
    #[serde(default)]
    retry: FileRetry,
    verifier: FileVerifier,
    #[serde(default)]
    allow_unauthenticated: bool,
    challenge: Option<FileChallenge>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FileRetry {
    #[serde(rename = "base_secs")]
    base: Option<u64>,
    #[serde(rename = "max_secs")]
    max: Option<u64>,
    #[serde(rename = "client_error_secs")]
    client_error: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum FileVerifier {
    HmacSha256 {
        header: String,
        #[serde(default)]
        prefix: String,
        #[serde(default = "hex")]
        encoding: SignatureEncoding,
        secret_env: String,
    },
    Bearer {
        secret_env: String,
    },
    None,
}

const fn hex() -> SignatureEncoding {
    SignatureEncoding::Hex
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum FileChallenge {
    QueryEcho {
        #[serde(default = "get_method")]
        method: String,
        #[serde(default)]
        require: BTreeMap<String, String>,
        token_param: String,
        token_env: String,
        echo_param: String,
    },
}

fn get_method() -> String {
    "GET".to_owned()
}

// ─── loading ───────────────────────────────────────────────────────────

impl Config {
    /// Read the file named by [`CONFIG_FILE_ENV`] and the process
    /// environment.
    pub fn load() -> Result<Self, ConfigError> {
        let path = std::env::var(CONFIG_FILE_ENV)
            .ok()
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| ConfigError::Missing {
                key: CONFIG_FILE_ENV.to_owned(),
                hint: "set it to the TOML file that lists the routes".to_owned(),
            })?;
        let text = std::fs::read_to_string(Path::new(&path)).map_err(|e| ConfigError::File {
            path: path.clone(),
            reason: e.to_string(),
        })?;
        let secrets = SecretsDir::from_env()?;
        Self::from_toml(&text, |name| {
            std::env::var(name)
                .ok()
                .filter(|v| !v.is_empty())
                .or_else(|| secrets.as_ref().and_then(|d| d.read(name)))
        })
        .map_err(|e| match e {
            ConfigError::File { reason, .. } => ConfigError::File { path, reason },
            other => other,
        })
    }

    /// Resolve the settings from a TOML document and an environment lookup.
    pub fn from_toml(
        text: &str,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let file: FileConfig = toml::from_str(text).map_err(|e| ConfigError::File {
            path: CONFIG_FILE_ENV.to_owned(),
            reason: parse_error(text, &e),
        })?;
        if file.database_max_connections.is_some() {
            return Err(invalid(
                "database_max_connections",
                "replaced by `ingress_max_connections` and `delivery_max_connections` \
                 (separate pools for ingress and delivery)",
            ));
        }
        let env = |name: &str| env(name).filter(|v| !v.is_empty());
        let override_or = |key: &str, from_file: Option<SocketAddr>| {
            let name = format!("{ENV_PREFIX}{}", key.to_uppercase());
            env(&name).map_or(Ok(from_file), |v| {
                v.trim()
                    .parse()
                    .map(Some)
                    .map_err(|e: std::net::AddrParseError| invalid(name, e.to_string()))
            })
        };
        let global_secret = |key: &str, named: Option<&str>| -> Option<Secret> {
            env(&format!("{ENV_PREFIX}{}", key.to_uppercase()))
                .or_else(|| named.and_then(&env))
                .map(Secret)
        };

        let database_url = global_secret("database_url", file.database_url_env.as_deref())
            .ok_or_else(|| ConfigError::Missing {
                key: "database_url".to_owned(),
                hint: format!(
                    "set {ENV_PREFIX}DATABASE_URL, or `database_url_env` to a variable that holds it"
                ),
            })?;
        let ops_token = match global_secret("ops_token", file.ops_token_env.as_deref()) {
            Some(token) => Some(token),
            None if file.ops_token_env.is_some() => {
                return Err(ConfigError::Missing {
                    key: "ops_token_env".to_owned(),
                    hint: unset(file.ops_token_env.as_deref().unwrap_or_default()),
                });
            }
            None => None,
        };
        let management = file
            .management
            .map(|m| resolve_management(m, &env))
            .transpose()?
            .flatten();
        let routes = file
            .routes
            .into_iter()
            .map(|r| resolve_route(r, &env))
            .collect::<Result<Vec<_>, _>>()?;
        let config = Self {
            listen: override_or("listen", file.listen)?
                .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 8080))),
            database_url,
            ingress_max_connections: file
                .ingress_max_connections
                .unwrap_or(DEFAULT_INGRESS_CONNECTIONS),
            delivery_max_connections: file
                .delivery_max_connections
                .unwrap_or(DEFAULT_DELIVERY_CONNECTIONS),
            delivery_claim_batch: file.delivery_claim_batch.unwrap_or(DEFAULT_CLAIM_BATCH),
            enqueue_timeout: secs(file.enqueue_timeout_secs, 5),
            ingress_batch_window: Duration::from_millis(file.ingress_batch_window_ms.unwrap_or(0)),
            ingress_batch_max_requests: file
                .ingress_batch_max_requests
                .unwrap_or(DEFAULT_BATCH_MAX_REQUESTS),
            ingress_batch_max_bytes: file
                .ingress_batch_max_bytes
                .unwrap_or(DEFAULT_BATCH_MAX_BYTES),
            readiness_timeout: secs(file.readiness_timeout_secs, 2),
            shutdown_timeout: secs(file.shutdown_timeout_secs, 30),
            ops_listen: override_or("ops_listen", file.ops_listen)?,
            ops_token,
            management,
            routes,
        };
        config.validate()?;
        Ok(config)
    }

    /// Check every rule. Called by [`Self::from_toml`]; call it again after
    /// building or changing a `Config` by hand.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.routes.is_empty() {
            return Err(ConfigError::Missing {
                key: "route".to_owned(),
                hint: "the file must declare at least one [[route]]".to_owned(),
            });
        }
        if self.ingress_max_connections < 2 {
            return Err(invalid(
                "ingress_max_connections",
                "must be at least 2 (the pool's LISTEN connection holds one for good; \
                 at 1 every enqueue would wait for a connection that never frees)",
            ));
        }
        if self.delivery_max_connections < 2 {
            return Err(invalid(
                "delivery_max_connections",
                "must be at least 2 (Forge's background loops share it with the workers)",
            ));
        }
        if self.enqueue_timeout.is_zero() {
            return Err(invalid("enqueue_timeout_secs", "must be positive"));
        }
        if !(1..=usize::from(MAX_CONCURRENCY)).contains(&self.delivery_claim_batch) {
            return Err(invalid(
                "delivery_claim_batch",
                format!("must be 1-{MAX_CONCURRENCY}"),
            ));
        }
        if self.ingress_batch_window > MAX_BATCH_WINDOW {
            return Err(invalid(
                "ingress_batch_window_ms",
                format!("must be at most {}", MAX_BATCH_WINDOW.as_millis()),
            ));
        }
        if !(1..=MAX_BATCH_REQUESTS).contains(&self.ingress_batch_max_requests) {
            return Err(invalid(
                "ingress_batch_max_requests",
                format!("must be 1-{MAX_BATCH_REQUESTS}"),
            ));
        }
        if self.ingress_batch_max_bytes == 0 {
            return Err(invalid("ingress_batch_max_bytes", "must be positive"));
        }
        let mut names = HashSet::new();
        let mut paths = HashSet::new();
        for route in &self.routes {
            route.validate()?;
            if !names.insert(route.name.as_str()) {
                return Err(invalid(
                    format!("route[{}].name", route.name),
                    "another route has the same name",
                ));
            }
            if !paths.insert(route.path.as_str()) {
                return Err(invalid(
                    format!("route[{}].path", route.name),
                    format!("`{}` is already another route's path", route.path),
                ));
            }
        }
        match (&self.ops_listen, &self.ops_token) {
            (Some(_), None) => {
                return Err(ConfigError::Missing {
                    key: "ops_token".to_owned(),
                    hint: format!(
                        "required with ops_listen: set {ENV_PREFIX}OPS_TOKEN or `ops_token_env`"
                    ),
                });
            }
            (Some(_), Some(t)) if t.expose().len() < 16 => {
                return Err(invalid("ops_token", "must be at least 16 characters"));
            }
            _ => {}
        }
        self.management
            .as_ref()
            .map_or(Ok(()), |m| m.validate(self))
    }
}

impl Management {
    /// The management rules: it lives on the operations listener, under a
    /// prefix of its own, behind a token of its own.
    pub fn validate(&self, config: &Config) -> Result<(), ConfigError> {
        if config.ops_listen.is_none() {
            return Err(ConfigError::Missing {
                key: "ops_listen".to_owned(),
                hint: "management.enabled needs the private operations listener; it is never \
                       mounted on the public one"
                    .to_owned(),
            });
        }
        validate_prefix(&self.path_prefix).map_err(|r| invalid("management.path_prefix", r))?;
        if self.token.expose().len() < 16 {
            return Err(invalid(
                "management.token_env",
                "the token must be at least 16 characters",
            ));
        }
        if config.ops_token.as_ref().is_some_and(|ops| {
            crate::verifier::tokens_match(ops.expose().as_bytes(), self.token.expose().as_bytes())
        }) {
            return Err(invalid(
                "management.token_env",
                "must differ from the operations token: the /metrics scraper must not be able \
                 to read the management API",
            ));
        }
        if !(1..=MAX_MANAGEMENT_CONNECTIONS).contains(&self.max_connections) {
            return Err(invalid(
                "management.max_connections",
                format!("must be 1-{MAX_MANAGEMENT_CONNECTIONS}"),
            ));
        }
        Ok(())
    }
}

/// A management prefix: one or more plain segments, no trailing `/`, and
/// clear of `/metrics`, which the operations listener serves itself.
fn validate_prefix(prefix: &str) -> Result<(), String> {
    validate_path_shape(prefix)?;
    if prefix == "/" || prefix.ends_with('/') {
        return Err("must name at least one segment and not end with `/`".to_owned());
    }
    let lower = prefix.to_ascii_lowercase();
    if lower == "/metrics" || lower.starts_with("/metrics/") {
        return Err("must not be or sit under `/metrics`".to_owned());
    }
    Ok(())
}

impl Route {
    /// Check this route's own rules (names, paths, destination, headers,
    /// limits, verifier).
    pub fn validate(&self) -> Result<(), ConfigError> {
        let key = |field: &str| format!("route[{}].{field}", self.name);
        if !valid_name(&self.name) {
            return Err(invalid(
                format!("route[{}].name", self.name),
                "must be 1-64 characters of a-z, 0-9, `_` or `-`, starting with a letter or digit",
            ));
        }
        validate_path(&self.path).map_err(|reason| invalid(key("path"), reason))?;
        if !matches!(self.destination_url.scheme(), "http" | "https")
            || self.destination_url.host_str().is_none()
        {
            return Err(invalid(
                key("destination_url"),
                "must be an http or https URL with a host",
            ));
        }
        if let Some(host) = &self.forward_host
            && (host.is_empty() || HeaderValue::from_str(host).is_err())
        {
            return Err(invalid(
                key("forward_host"),
                "must be a non-empty header value",
            ));
        }
        let mut seen = HashSet::new();
        for name in &self.forward_headers {
            if UNFORWARDABLE.contains(&name.as_str()) {
                return Err(invalid(
                    key("forward_headers"),
                    format!("`{name}` is set by the relay or hop-by-hop and cannot be forwarded"),
                ));
            }
            if !seen.insert(name) {
                return Err(invalid(
                    key("forward_headers"),
                    format!("`{name}` is listed twice"),
                ));
            }
        }
        self.validate_destination_headers()?;
        if self.max_body_bytes == 0 {
            return Err(invalid(key("max_body_bytes"), "must be positive"));
        }
        if self.concurrency == 0 || self.concurrency > MAX_CONCURRENCY {
            return Err(invalid(key("concurrency"), "must be between 1 and 64"));
        }
        if self.connect_timeout.is_zero() || self.request_timeout.is_zero() {
            return Err(invalid(
                key("request_timeout_secs"),
                "connect and request timeouts must be positive",
            ));
        }
        if self.retry.base.is_zero() || self.retry.max < self.retry.base {
            return Err(invalid(
                key("retry.max_secs"),
                "retry.base_secs must be positive and not above retry.max_secs",
            ));
        }
        if self.retry.client_error.is_zero() {
            return Err(invalid(key("retry.client_error_secs"), "must be positive"));
        }
        self.validate_verifier()
    }

    /// Destination headers: settable, distinct from the forwarded ones and
    /// from each other, each value a non-empty header value. Messages name
    /// the header, never its value.
    fn validate_destination_headers(&self) -> Result<(), ConfigError> {
        let key = format!("route[{}].destination_headers", self.name);
        let mut seen = HashSet::new();
        for (name, value) in &self.destination_headers {
            if UNFORWARDABLE.contains(&name.as_str()) {
                return Err(invalid(
                    key,
                    format!("`{name}` is set by the relay or hop-by-hop and cannot be added"),
                ));
            }
            if self.forward_headers.contains(name) {
                return Err(invalid(
                    key,
                    format!(
                        "`{name}` is also in `forward_headers`: a header is either forwarded \
                         from the request or set by the relay, not both"
                    ),
                ));
            }
            if !seen.insert(name) {
                return Err(invalid(key, format!("`{name}` is listed twice")));
            }
            if value.expose().is_empty() {
                return Err(invalid(key, format!("the secret for `{name}` is empty")));
            }
            if HeaderValue::from_str(value.expose()).is_err() {
                return Err(invalid(
                    key,
                    format!("the secret for `{name}` is not a valid header value"),
                ));
            }
        }
        Ok(())
    }

    fn validate_verifier(&self) -> Result<(), ConfigError> {
        let key = |field: &str| format!("route[{}].{field}", self.name);
        match &self.verifier {
            Verifier::None if !self.allow_unauthenticated => Err(invalid(
                key("verifier"),
                "kind `none` accepts anyone; it needs `allow_unauthenticated = true`",
            )),
            Verifier::HmacSha256 { .. } | Verifier::Bearer { .. } if self.allow_unauthenticated => {
                Err(invalid(
                    key("allow_unauthenticated"),
                    "only valid with verifier kind `none`",
                ))
            }
            Verifier::HmacSha256 { secret, .. } if secret.expose().is_empty() => {
                Err(invalid(key("verifier.secret_env"), "the secret is empty"))
            }
            Verifier::Bearer { token } if token.expose().is_empty() => {
                Err(invalid(key("verifier.secret_env"), "the secret is empty"))
            }
            Verifier::Bearer { .. } if self.forward_headers.contains(&header::AUTHORIZATION) => {
                Err(invalid(
                    key("forward_headers"),
                    "a bearer route must not forward `authorization`: it is the relay's own token",
                ))
            }
            _ => self.validate_challenge(),
        }
    }

    fn validate_challenge(&self) -> Result<(), ConfigError> {
        let key = |field: &str| format!("route[{}].challenge.{field}", self.name);
        let Some(Challenge::QueryEcho {
            require,
            token_param,
            token,
            echo_param,
        }) = &self.challenge
        else {
            return Ok(());
        };
        if token.expose().is_empty() {
            return Err(invalid(key("token_env"), "the token is empty"));
        }
        let mut seen = HashSet::new();
        for (field, name) in [("token_param", token_param), ("echo_param", echo_param)]
            .into_iter()
            .chain(require.iter().map(|(name, _)| ("require", name)))
        {
            if name.is_empty() {
                return Err(invalid(key(field), "a parameter name must not be empty"));
            }
            if !seen.insert(name.as_str()) {
                return Err(invalid(
                    key(field),
                    format!(
                        "`{name}` is used twice: require, token_param and echo_param name distinct parameters"
                    ),
                ));
            }
        }
        Ok(())
    }
}

fn resolve_route(
    r: FileRoute,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<Route, ConfigError> {
    let label = r.name.clone();
    let key = |field: &str| format!("route[{label}].{field}");
    let secret = |field: &str, name: &str| {
        env(name).map(Secret).ok_or_else(|| ConfigError::Missing {
            key: key(field),
            hint: unset(name),
        })
    };
    let verifier = match r.verifier {
        FileVerifier::HmacSha256 {
            header,
            prefix,
            encoding,
            secret_env,
        } => Verifier::HmacSha256 {
            header: header_name(&header)
                .map_err(|reason| invalid(key("verifier.header"), reason))?,
            prefix,
            encoding,
            secret: secret("verifier.secret_env", &secret_env)?,
        },
        FileVerifier::Bearer { secret_env } => Verifier::Bearer {
            token: secret("verifier.secret_env", &secret_env)?,
        },
        FileVerifier::None => Verifier::None,
    };
    let challenge = match r.challenge {
        Some(FileChallenge::QueryEcho {
            method,
            require,
            token_param,
            token_env,
            echo_param,
        }) => {
            if method != "GET" {
                return Err(invalid(
                    key("challenge.method"),
                    "only `GET` is supported: `POST` on a route's path is its ingress",
                ));
            }
            Some(Challenge::QueryEcho {
                require: require.into_iter().collect(),
                token_param,
                token: secret("challenge.token_env", &token_env)?,
                echo_param,
            })
        }
        None => None,
    };
    let forward_headers = r
        .forward_headers
        .iter()
        .map(|h| header_name(h))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|reason| invalid(key("forward_headers"), reason))?;
    let destination_headers = r
        .destination_headers
        .iter()
        .map(|(name, secret_env)| {
            let header =
                header_name(name).map_err(|reason| invalid(key("destination_headers"), reason))?;
            Ok((
                header,
                secret(&format!("destination_headers.{name}"), secret_env)?,
            ))
        })
        .collect::<Result<Vec<_>, ConfigError>>()?;
    Ok(Route {
        destination_url: r
            .destination_url
            .parse()
            .map_err(|e: url_error::ParseError| invalid(key("destination_url"), e.to_string()))?,
        name: r.name,
        path: r.path,
        forward_host: r.forward_host,
        forward_headers,
        destination_headers,
        max_body_bytes: r.max_body_bytes.unwrap_or(DEFAULT_MAX_BODY_BYTES),
        concurrency: r.concurrency.unwrap_or(2),
        connect_timeout: secs(r.connect_timeout_secs, 5),
        request_timeout: secs(r.request_timeout_secs, 20),
        retry: RetryPolicy {
            base: secs(r.retry.base, 5),
            max: secs(r.retry.max, 300),
            client_error: secs(r.retry.client_error, 900),
        },
        verifier,
        allow_unauthenticated: r.allow_unauthenticated,
        challenge,
    })
}

/// The `[management]` table: `None` while disabled (its other keys unread).
fn resolve_management(
    m: FileManagement,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<Option<Management>, ConfigError> {
    if !m.enabled {
        return Ok(None);
    }
    let token_env = m.token_env.ok_or_else(|| ConfigError::Missing {
        key: "management.token_env".to_owned(),
        hint: "required when management.enabled: name the variable that holds its bearer token"
            .to_owned(),
    })?;
    let token = env(&token_env)
        .map(Secret)
        .ok_or_else(|| ConfigError::Missing {
            key: "management.token_env".to_owned(),
            hint: unset(&token_env),
        })?;
    Ok(Some(Management {
        path_prefix: m
            .path_prefix
            .unwrap_or_else(|| DEFAULT_MANAGEMENT_PREFIX.to_owned()),
        token,
        read_only: m.read_only.unwrap_or(true),
        payloads: m.payloads,
        max_connections: m.max_connections.unwrap_or(DEFAULT_MANAGEMENT_CONNECTIONS),
    }))
}

/// `reqwest::Url`'s parse error, without naming the `url` crate directly.
mod url_error {
    pub(super) type ParseError = <reqwest::Url as std::str::FromStr>::Err;
}

fn unset(name: &str) -> String {
    format!(
        "environment variable {name} is unset or empty \
         (and no file {name} in {SECRETS_DIR_ENV}, if that is set)"
    )
}

/// The directory named by [`SECRETS_DIR_ENV`]: one file per secret, named
/// like the variable it stands in for.
#[derive(Debug)]
pub struct SecretsDir(std::path::PathBuf);

impl SecretsDir {
    /// The directory, when [`SECRETS_DIR_ENV`] is set; an error when it is
    /// set but is not a readable directory, so a mount that failed is not
    /// mistaken for secrets that were never configured.
    pub fn from_env() -> Result<Option<Self>, ConfigError> {
        std::env::var(SECRETS_DIR_ENV)
            .ok()
            .filter(|p| !p.trim().is_empty())
            .map(|p| Self::open(std::path::PathBuf::from(p)))
            .transpose()
    }

    /// Open `path` as a secrets directory.
    pub fn open(path: std::path::PathBuf) -> Result<Self, ConfigError> {
        match std::fs::read_dir(&path) {
            Ok(_) => Ok(Self(path)),
            Err(e) => Err(ConfigError::File {
                path: format!("{SECRETS_DIR_ENV}={}", path.display()),
                reason: e.to_string(),
            }),
        }
    }

    /// The secret named `name`: the file's contents without one trailing
    /// newline, or `None` when the name is not a plain variable name, the
    /// file is absent or unreadable, or it is empty.
    #[must_use]
    pub fn read(&self, name: &str) -> Option<String> {
        let plain =
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !plain {
            return None;
        }
        let mut value = std::fs::read_to_string(self.0.join(name)).ok()?;
        if value.ends_with('\n') {
            value.pop();
            if value.ends_with('\r') {
                value.pop();
            }
        }
        (!value.is_empty()).then_some(value)
    }
}

const fn secs(value: Option<u64>, default: u64) -> Duration {
    match value {
        Some(v) => Duration::from_secs(v),
        None => Duration::from_secs(default),
    }
}

fn header_name(name: &str) -> Result<HeaderName, String> {
    HeaderName::from_bytes(name.trim().as_bytes())
        .map_err(|_| format!("`{name}` is not a valid header name"))
}

fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}

fn validate_path(path: &str) -> Result<(), String> {
    validate_path_shape(path)?;
    let normalized = path.trim_end_matches('/').to_ascii_lowercase();
    if RESERVED_PATHS.contains(&normalized.as_str()) {
        return Err(format!("`{path}` is reserved for health or operations"));
    }
    Ok(())
}

fn validate_path_shape(path: &str) -> Result<(), String> {
    if !path.starts_with('/') || path.len() > 256 {
        return Err("must start with `/` and be at most 256 characters".to_owned());
    }
    if !path
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_' | b'.' | b'~'))
        || path.contains("//")
    {
        return Err(
            "only letters, digits and `/ - _ . ~`, without empty segments (no parameters or wildcards)"
                .to_owned(),
        );
    }
    Ok(())
}

/// A TOML parse error as `line N: message`, without the source excerpt the
/// default rendering includes (it could quote a pasted secret).
fn parse_error(text: &str, e: &toml::de::Error) -> String {
    e.span().map_or_else(
        || e.message().to_owned(),
        |span| {
            let line = text[..span.start.min(text.len())].matches('\n').count() + 1;
            format!("line {line}: {}", e.message())
        },
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, reason = "test assertions")]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const EXAMPLE: &str = r#"
        database_url_env = "RELAY_DB"
        ops_listen = "127.0.0.1:9090"
        ops_token_env = "RELAY_OPS"

        [[route]]
        name = "signed"
        path = "/in/signed"
        destination_url = "https://app.internal/signed/in"
        forward_host = "app.example.test"
        forward_headers = ["content-type", "x-signature"]
        max_body_bytes = 3145728
        concurrency = 2
        retry = { base_secs = 5, max_secs = 300, client_error_secs = 900 }
        verifier = { kind = "hmac_sha256", header = "x-signature", prefix = "sha256=", encoding = "hex", secret_env = "SIGNED_SECRET" }
        challenge = { kind = "query_echo", method = "GET", require = { "handshake.mode" = "subscribe" }, token_param = "handshake.token", token_env = "SIGNED_HANDSHAKE_TOKEN", echo_param = "handshake.echo" }

        [[route]]
        name = "token"
        path = "/in/token"
        destination_url = "http://token-sink.internal:8000/in"
        forward_headers = ["content-type"]
        concurrency = 1

        [route.verifier]
        kind = "bearer"
        secret_env = "TOKEN_ROUTE_TOKEN"
    "#;

    const ENV: &[(&str, &str)] = &[
        ("RELAY_DB", "postgres://u:pw@db/relay"),
        ("RELAY_OPS", "ops-token-0123456789"),
        ("RELAY_MGMT", "management-token-0123456789"),
        ("SIGNED_SECRET", "signed-secret-value"),
        ("SIGNED_HANDSHAKE_TOKEN", "handshake-token-value"),
        ("TOKEN_ROUTE_TOKEN", "route-token-value"),
    ];

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    fn load(text: &str) -> Result<Config, ConfigError> {
        Config::from_toml(text, env_of(ENV))
    }

    fn err(text: &str) -> String {
        load(text).unwrap_err().to_string()
    }

    #[test]
    fn a_secrets_dir_supplies_what_the_environment_lacks() {
        let dir = std::env::temp_dir().join(format!("forge-relay-secrets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SIGNED_SECRET"), "from-file\n").unwrap();
        std::fs::write(dir.join("CRLF"), "crlf\r\n").unwrap();
        std::fs::write(dir.join("EMPTY"), "\n").unwrap();
        let secrets = SecretsDir::open(dir.clone()).unwrap();
        assert_eq!(secrets.read("SIGNED_SECRET").as_deref(), Some("from-file"));
        assert_eq!(secrets.read("CRLF").as_deref(), Some("crlf"));
        assert_eq!(secrets.read("EMPTY"), None);
        assert_eq!(secrets.read("MISSING"), None);
        assert_eq!(secrets.read("../SIGNED_SECRET"), None);
        assert_eq!(secrets.read(""), None);

        let without: Vec<_> = ENV
            .iter()
            .filter(|(k, _)| *k != "SIGNED_SECRET")
            .copied()
            .collect();
        let env = env_of(&without);
        let c = Config::from_toml(EXAMPLE, |n| env(n).or_else(|| secrets.read(n))).unwrap();
        let Verifier::HmacSha256 { secret, .. } = &c.routes[0].verifier else {
            panic!("hmac route expected");
        };
        assert_eq!(secret.expose(), "from-file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_secrets_dir_that_is_not_a_directory_is_refused() {
        let missing = std::env::temp_dir().join("forge-relay-no-such-secrets-dir");
        let e = SecretsDir::open(missing).err().unwrap().to_string();
        assert!(e.contains(SECRETS_DIR_ENV), "{e}");
    }

    #[test]
    fn the_example_resolves_with_defaults() {
        let c = load(EXAMPLE).unwrap();
        assert_eq!(c.listen, "0.0.0.0:8080".parse().unwrap());
        assert_eq!(c.routes.len(), 2);
        let signed = &c.routes[0];
        assert_eq!(signed.verifier.kind(), "hmac_sha256");
        assert_eq!(
            signed.challenge.as_ref().map(Challenge::kind),
            Some("query_echo")
        );
        assert_eq!(signed.forward_headers[1], "x-signature");
        let token = &c.routes[1];
        assert_eq!(token.verifier.kind(), "bearer");
        assert_eq!(token.max_body_bytes, DEFAULT_MAX_BODY_BYTES);
        assert_eq!(token.retry.max, Duration::from_secs(300));
        assert!(token.forward_host.is_none());
        assert!(token.challenge.is_none());
    }

    #[test]
    fn debug_output_never_shows_secrets() {
        let shown = format!("{:?}", load(EXAMPLE).unwrap());
        for (_, secret) in ENV {
            assert!(!shown.contains(secret), "{secret} leaked into Debug");
        }
        assert!(shown.contains("[redacted]"));
    }

    #[test]
    fn global_environment_overrides_win() {
        let mut env = ENV.to_vec();
        env.push(("FORGE_RELAY_LISTEN", "127.0.0.1:7000"));
        env.push(("FORGE_RELAY_DATABASE_URL", "postgres://override/db"));
        env.push(("FORGE_RELAY_OPS_TOKEN", "override-token-0123456789"));
        let c = Config::from_toml(EXAMPLE, env_of(&env)).unwrap();
        assert_eq!(c.listen, "127.0.0.1:7000".parse().unwrap());
        assert_eq!(c.database_url.expose(), "postgres://override/db");
        assert_eq!(c.ops_token.unwrap().expose(), "override-token-0123456789");
    }

    #[test]
    fn literal_secrets_and_unknown_keys_are_refused_without_echoing_them() {
        let pasted = EXAMPLE.replace(
            r#"secret_env = "TOKEN_ROUTE_TOKEN""#,
            r#"secret = "pasted-literal-token""#,
        );
        let e = err(&pasted);
        assert!(e.contains("unknown field `secret`"), "{e}");
        assert!(!e.contains("pasted-literal-token"), "{e}");
        let e = err(&format!("database_url = \"postgres://x\"\n{EXAMPLE}"));
        assert!(e.contains("database_url"), "{e}");
        assert!(e.contains("line 1"), "{e}");
    }

    #[test]
    fn missing_secrets_name_the_variable() {
        let env: Vec<_> = ENV
            .iter()
            .copied()
            .filter(|(k, _)| *k != "TOKEN_ROUTE_TOKEN")
            .collect();
        let e = Config::from_toml(EXAMPLE, env_of(&env))
            .unwrap_err()
            .to_string();
        assert!(e.contains("route[token].verifier.secret_env"), "{e}");
        assert!(e.contains("TOKEN_ROUTE_TOKEN"), "{e}");
        let env: Vec<_> = ENV
            .iter()
            .copied()
            .filter(|(k, _)| *k != "RELAY_DB")
            .collect();
        let e = Config::from_toml(EXAMPLE, env_of(&env))
            .unwrap_err()
            .to_string();
        assert!(e.contains("database_url"), "{e}");
    }

    #[test]
    fn routes_must_have_unique_names_and_paths_off_the_reserved_ones() {
        let e = err(&EXAMPLE.replace("name = \"token\"", "name = \"signed\""));
        assert!(e.contains("same name"), "{e}");
        let e = err(&EXAMPLE.replace("\"/in/token\"", "\"/in/signed\""));
        assert!(e.contains("already another route's path"), "{e}");
        for reserved in ["/livez", "/readyz", "/metrics", "/Metrics/"] {
            let e = err(&EXAMPLE.replace("\"/in/token\"", &format!("\"{reserved}\"")));
            assert!(e.contains("reserved"), "{reserved}: {e}");
        }
        for bad in ["in", "/in/{id}", "/in/*rest", "/a//b"] {
            let e = err(&EXAMPLE.replace("\"/in/token\"", &format!("\"{bad}\"")));
            assert!(e.contains("route[token].path"), "{bad}: {e}");
        }
        let e = err(&EXAMPLE.replace("name = \"token\"", "name = \"Token Route\""));
        assert!(e.contains(".name"), "{e}");
        let e = err("database_url_env = \"RELAY_DB\"\n");
        assert!(e.contains("at least one [[route]]"), "{e}");
    }

    #[test]
    fn the_destination_must_be_http() {
        for bad in ["ftp://x/in", "not a url", "file:///etc/passwd"] {
            let e = err(&EXAMPLE.replace("http://token-sink.internal:8000/in", bad));
            assert!(e.contains("route[token].destination_url"), "{bad}: {e}");
        }
    }

    #[test]
    fn unauthenticated_routes_must_say_so_explicitly() {
        let open = EXAMPLE.replace(
            "kind = \"bearer\"\n        secret_env = \"TOKEN_ROUTE_TOKEN\"",
            "kind = \"none\"",
        );
        let e = err(&open);
        assert!(e.contains("allow_unauthenticated = true"), "{e}");
        let allowed = open.replace(
            "concurrency = 1",
            "concurrency = 1\nallow_unauthenticated = true",
        );
        let c = load(&allowed).unwrap();
        assert_eq!(c.routes[1].verifier.kind(), "none");
        let e = err(&EXAMPLE.replace(
            "concurrency = 1",
            "concurrency = 1\nallow_unauthenticated = true",
        ));
        assert!(e.contains("only valid with verifier kind `none`"), "{e}");
    }

    #[test]
    fn forwarded_headers_exclude_what_the_relay_owns() {
        for bad in ["host", "content-length", "connection", "authorization"] {
            let e = err(&EXAMPLE.replace(
                "forward_headers = [\"content-type\"]",
                &format!("forward_headers = [\"content-type\", \"{bad}\"]"),
            ));
            assert!(e.contains("route[token].forward_headers"), "{bad}: {e}");
        }
        let e = err(&EXAMPLE.replace(
            "forward_headers = [\"content-type\"]",
            "forward_headers = [\"content-type\", \"Content-Type\"]",
        ));
        assert!(e.contains("listed twice"), "{e}");
    }

    fn with_destination_headers(table: &str) -> String {
        EXAMPLE.replace(
            "forward_headers = [\"content-type\"]",
            &format!("forward_headers = [\"content-type\"]\n        destination_headers = {table}"),
        )
    }

    const ACCESS: &str =
        r#"{ "CF-Access-Client-Id" = "ACCESS_ID", "cf-access-client-secret" = "ACCESS_SECRET" }"#;

    fn access_env() -> Vec<(&'static str, &'static str)> {
        let mut env = ENV.to_vec();
        env.push(("ACCESS_ID", "access-id-value.access"));
        env.push(("ACCESS_SECRET", "access-secret-value-0123"));
        env
    }

    fn access_err(text: &str, env: &[(&str, &str)]) -> String {
        Config::from_toml(text, env_of(env))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn destination_headers_resolve_from_named_secrets_and_stay_redacted() {
        let env = access_env();
        let c = Config::from_toml(&with_destination_headers(ACCESS), env_of(&env)).unwrap();
        assert!(c.routes[0].destination_headers.is_empty(), "off by default");
        let headers: Vec<_> = c.routes[1]
            .destination_headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.expose()))
            .collect();
        assert_eq!(
            headers,
            [
                ("cf-access-client-id", "access-id-value.access"),
                ("cf-access-client-secret", "access-secret-value-0123"),
            ]
        );
        let shown = format!("{c:?}");
        assert!(!shown.contains("access-id-value"), "{shown}");
        assert!(!shown.contains("access-secret-value"), "{shown}");
        assert!(shown.contains("cf-access-client-id"));
    }

    #[test]
    fn destination_header_secrets_must_be_set_and_are_never_echoed() {
        let env: Vec<_> = access_env()
            .into_iter()
            .filter(|(k, _)| *k != "ACCESS_SECRET")
            .collect();
        let e = access_err(&with_destination_headers(ACCESS), &env);
        assert!(
            e.contains("route[token].destination_headers.cf-access-client-secret"),
            "{e}"
        );
        assert!(e.contains("ACCESS_SECRET"), "{e}");
        assert!(!e.contains("access-id-value"), "{e}");
        let env: Vec<_> = access_env()
            .into_iter()
            .map(|(k, v)| {
                if k == "ACCESS_SECRET" {
                    (k, "bad\nvalue")
                } else {
                    (k, v)
                }
            })
            .collect();
        let e = access_err(&with_destination_headers(ACCESS), &env);
        assert!(e.contains("not a valid header value"), "{e}");
        assert!(!e.contains("bad"), "{e}");
    }

    #[test]
    fn destination_headers_are_checked() {
        let env = access_env();
        for (table, why) in [
            (
                r#"{ "bad header" = "ACCESS_ID" }"#,
                "not a valid header name",
            ),
            (
                r#"{ "content-type" = "ACCESS_ID" }"#,
                "also in `forward_headers`",
            ),
            (
                r#"{ "Host" = "ACCESS_ID" }"#,
                "set by the relay or hop-by-hop",
            ),
            (
                r#"{ "content-length" = "ACCESS_ID" }"#,
                "set by the relay or hop-by-hop",
            ),
            (
                r#"{ "transfer-encoding" = "ACCESS_ID" }"#,
                "set by the relay or hop-by-hop",
            ),
            (
                r#"{ "connection" = "ACCESS_ID" }"#,
                "set by the relay or hop-by-hop",
            ),
            (
                r#"{ "keep-alive" = "ACCESS_ID" }"#,
                "set by the relay or hop-by-hop",
            ),
            (
                r#"{ "upgrade" = "ACCESS_ID" }"#,
                "set by the relay or hop-by-hop",
            ),
            (
                r#"{ "CF-Access-Client-Id" = "ACCESS_ID", "cf-access-client-id" = "ACCESS_SECRET" }"#,
                "listed twice",
            ),
        ] {
            let e = access_err(&with_destination_headers(table), &env);
            assert!(
                e.contains("route[token].destination_headers"),
                "{table}: {e}"
            );
            assert!(e.contains(why), "{table}: {e}");
            assert!(!e.contains("access-id-value"), "{table}: {e}");
        }
    }

    #[test]
    fn limits_and_the_ops_token_are_checked() {
        assert!(
            err(&EXAMPLE.replace("concurrency = 1", "concurrency = 0")).contains("concurrency")
        );
        assert!(
            err(&EXAMPLE.replace("concurrency = 1", "concurrency = 65")).contains("concurrency")
        );
        assert!(err(&EXAMPLE.replace("max_secs = 300", "max_secs = 1")).contains("retry.max_secs"));
        let env: Vec<_> = ENV
            .iter()
            .copied()
            .map(|(k, v)| {
                if k == "RELAY_OPS" {
                    (k, "short")
                } else {
                    (k, v)
                }
            })
            .collect();
        let e = Config::from_toml(EXAMPLE, env_of(&env))
            .unwrap_err()
            .to_string();
        assert!(e.contains("at least 16"), "{e}");
        let e = err(&EXAMPLE.replace("ops_token_env = \"RELAY_OPS\"", ""));
        assert!(e.contains("ops_token"), "{e}");
    }

    fn with_management(table: &str) -> String {
        format!("{EXAMPLE}\n        [management]\n{table}\n")
    }

    #[test]
    fn management_is_off_by_default_and_ignored_while_disabled() {
        assert!(load(EXAMPLE).unwrap().management.is_none());
        let c = load(&with_management(
            "enabled = false\ntoken_env = \"UNSET_VAR\"",
        ))
        .unwrap();
        assert!(c.management.is_none(), "a disabled section reads nothing");
        assert!(err(&with_management("enabled = false\nbogus = 1")).contains("bogus"));
    }

    #[test]
    fn management_defaults_are_read_only_hidden_and_small() {
        let c = load(&with_management(
            "enabled = true\ntoken_env = \"RELAY_MGMT\"",
        ))
        .unwrap();
        let m = c.management.unwrap();
        assert_eq!(m.path_prefix, "/forge");
        assert!(m.read_only);
        assert_eq!(m.payloads, ManagementPayloads::Hidden);
        assert_eq!(m.max_connections, 2);
        assert_eq!(m.token.expose(), "management-token-0123456789");
        assert!(
            !format!("{m:?}").contains("management-token"),
            "token redacted"
        );
        let tuned = load(&with_management(
            "enabled = true\ntoken_env = \"RELAY_MGMT\"\npath_prefix = \"/ops/forge\"\n\
             read_only = false\npayloads = \"full\"\nmax_connections = 3",
        ))
        .unwrap()
        .management
        .unwrap();
        assert_eq!(tuned.path_prefix, "/ops/forge");
        assert!(!tuned.read_only);
        assert_eq!(tuned.payloads, ManagementPayloads::Full);
        assert_eq!(tuned.max_connections, 3);
    }

    #[test]
    fn management_rules_are_checked() {
        let on = "enabled = true\ntoken_env = \"RELAY_MGMT\"";
        let e = err(&with_management("enabled = true"));
        assert!(e.contains("management.token_env"), "{e}");
        let e = err(&with_management(
            "enabled = true\ntoken_env = \"UNSET_VAR\"",
        ));
        assert!(e.contains("UNSET_VAR"), "{e}");
        let e = err(&with_management(on).replace("ops_listen = \"127.0.0.1:9090\"", ""));
        assert!(e.contains("ops_listen"), "{e}");
        for bad in [
            "/metrics",
            "/Metrics/x",
            "/",
            "/forge/",
            "forge",
            "/a//b",
            "/{x}",
        ] {
            let e = err(&with_management(&format!("{on}\npath_prefix = \"{bad}\"")));
            assert!(e.contains("management.path_prefix"), "{bad}: {e}");
        }
        for bad in ["0", "17"] {
            let e = err(&with_management(&format!("{on}\nmax_connections = {bad}")));
            assert!(e.contains("management.max_connections"), "{e}");
        }
        let e = err(&with_management(&format!("{on}\npayloads = \"some\"")));
        assert!(e.contains("unknown variant"), "{e}");
        // The same token as the /metrics scraper is refused, without echoing it.
        let same = "enabled = true\ntoken_env = \"RELAY_OPS\"";
        let e = err(&with_management(same));
        assert!(e.contains("must differ from the operations token"), "{e}");
        assert!(!e.contains("ops-token-0123456789"), "{e}");
        let env: Vec<_> = ENV
            .iter()
            .copied()
            .map(|(k, v)| {
                if k == "RELAY_MGMT" {
                    (k, "short")
                } else {
                    (k, v)
                }
            })
            .collect();
        let e = Config::from_toml(&with_management(on), env_of(&env))
            .unwrap_err()
            .to_string();
        assert!(e.contains("at least 16"), "{e}");
    }

    #[test]
    fn ingress_and_delivery_have_their_own_pools() {
        let c = load(EXAMPLE).unwrap();
        assert_eq!(c.ingress_max_connections, DEFAULT_INGRESS_CONNECTIONS);
        assert_eq!(c.delivery_max_connections, DEFAULT_DELIVERY_CONNECTIONS);
        let tuned = EXAMPLE.replace(
            "ops_listen",
            "ingress_max_connections = 3\n        delivery_max_connections = 12\n        ops_listen",
        );
        let c = load(&tuned).unwrap();
        assert_eq!(
            (c.ingress_max_connections, c.delivery_max_connections),
            (3, 12)
        );
        assert_eq!(c.delivery_claim_batch, DEFAULT_CLAIM_BATCH);
        let c =
            load(&EXAMPLE.replace("ops_listen", "delivery_claim_batch = 1\n        ops_listen"))
                .unwrap();
        assert_eq!(c.delivery_claim_batch, 1);
        for (bad, key) in [
            ("ingress_max_connections = 0", "ingress_max_connections"),
            ("ingress_max_connections = 1", "ingress_max_connections"),
            ("delivery_max_connections = 1", "delivery_max_connections"),
            ("delivery_claim_batch = 0", "delivery_claim_batch"),
            ("delivery_claim_batch = 65", "delivery_claim_batch"),
        ] {
            let e = err(&EXAMPLE.replace("ops_listen", &format!("{bad}\n        ops_listen")));
            assert!(e.contains(key), "{bad}: {e}");
        }
        let e = err(&EXAMPLE.replace(
            "ops_listen",
            "database_max_connections = 10\n        ops_listen",
        ));
        assert!(
            e.contains("ingress_max_connections") && e.contains("delivery_max_connections"),
            "the old key names its replacements: {e}"
        );
    }

    #[test]
    fn ingress_batching_has_defaults_and_bounds() {
        let c = load(EXAMPLE).unwrap();
        assert_eq!(c.ingress_batch_window, Duration::ZERO, "no wait by default");
        assert_eq!(c.ingress_batch_max_requests, DEFAULT_BATCH_MAX_REQUESTS);
        assert_eq!(c.ingress_batch_max_bytes, DEFAULT_BATCH_MAX_BYTES);
        let tuned = EXAMPLE.replace(
            "ops_listen",
            "ingress_batch_window_ms = 2\n        ingress_batch_max_requests = 32\n        \
             ingress_batch_max_bytes = 65536\n        ops_listen",
        );
        let c = load(&tuned).unwrap();
        assert_eq!(c.ingress_batch_window, Duration::from_millis(2));
        assert_eq!(c.ingress_batch_max_requests, 32);
        assert_eq!(c.ingress_batch_max_bytes, 65_536);
        for (bad, key) in [
            ("ingress_batch_window_ms = 1001", "ingress_batch_window_ms"),
            (
                "ingress_batch_max_requests = 0",
                "ingress_batch_max_requests",
            ),
            (
                "ingress_batch_max_requests = 10001",
                "ingress_batch_max_requests",
            ),
            ("ingress_batch_max_bytes = 0", "ingress_batch_max_bytes"),
        ] {
            let e = err(&EXAMPLE.replace("ops_listen", &format!("{bad}\n        ops_listen")));
            assert!(e.contains(key), "{bad}: {e}");
        }
    }

    #[test]
    fn a_query_echo_handshake_is_pure_configuration() {
        let c = load(EXAMPLE).unwrap();
        let Some(Challenge::QueryEcho {
            require,
            token_param,
            token,
            echo_param,
        }) = &c.routes[0].challenge
        else {
            panic!("expected a query_echo challenge");
        };
        assert_eq!(
            require,
            &[("handshake.mode".to_owned(), "subscribe".to_owned())]
        );
        assert_eq!(token_param, "handshake.token");
        assert_eq!(token.expose(), "handshake-token-value");
        assert_eq!(echo_param, "handshake.echo");
        let ok = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<Vec<_>>()
        };
        let challenge = c.routes[0].challenge.as_ref().unwrap();
        assert_eq!(
            challenge.answer(&ok(&[
                ("handshake.mode", "subscribe"),
                ("handshake.token", "handshake-token-value"),
                ("handshake.echo", "1158201444"),
            ])),
            Some("1158201444".to_owned())
        );

        // `method` defaults to GET, and `require` may be omitted.
        let minimal = EXAMPLE.replace(
            r#"method = "GET", require = { "handshake.mode" = "subscribe" }, "#,
            "",
        );
        let c = load(&minimal).unwrap();
        assert!(matches!(
            &c.routes[0].challenge,
            Some(Challenge::QueryEcho { require, .. }) if require.is_empty()
        ));
    }

    #[test]
    fn query_echo_rules_are_checked() {
        let e = err(&EXAMPLE.replace(r#"method = "GET""#, r#"method = "POST""#));
        assert!(e.contains("route[signed].challenge.method"), "{e}");
        let e = err(&EXAMPLE.replace(
            r#"echo_param = "handshake.echo""#,
            r#"echo_param = "handshake.token""#,
        ));
        assert!(e.contains("used twice"), "{e}");
        let e = err(&EXAMPLE.replace(
            r#"require = { "handshake.mode" = "subscribe" }"#,
            r#"require = { "handshake.echo" = "x" }"#,
        ));
        assert!(e.contains("used twice"), "{e}");
        let e = err(&EXAMPLE.replace(r#"token_param = "handshake.token""#, r#"token_param = """#));
        assert!(e.contains("route[signed].challenge.token_param"), "{e}");
        let env: Vec<_> = ENV
            .iter()
            .copied()
            .filter(|(k, _)| *k != "SIGNED_HANDSHAKE_TOKEN")
            .collect();
        let e = Config::from_toml(EXAMPLE, env_of(&env))
            .unwrap_err()
            .to_string();
        assert!(e.contains("route[signed].challenge.token_env"), "{e}");
        assert!(e.contains("SIGNED_HANDSHAKE_TOKEN"), "{e}");
        let e = err(&EXAMPLE.replace(
            r#"token_env = "SIGNED_HANDSHAKE_TOKEN""#,
            r#"token = "literal""#,
        ));
        assert!(e.contains("unknown field `token`"), "{e}");
        assert!(!e.contains("literal"), "{e}");
    }
}
