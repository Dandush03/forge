//! Forwarding: the Forge handler that hands one stored request to its
//! route's destination.
//!
//! The job's queue names its route, and the route fixes the destination:
//! nothing stored in the job can redirect it. Each attempt POSTs the exact
//! stored bytes with the stored allow-listed headers, the route's
//! `destination_headers` (secret values, marked sensitive so they are never
//! shown), and `Host` set to the route's `forward_host` when configured.
//! Redirects are never followed.
//!
//! | destination answer | outcome |
//! |--------------------|---------|
//! | `2xx` | `Done`: the job row is deleted under the ownership guard |
//! | `429` | `Retry` after `Retry-After` (seconds or HTTP date), capped at `retry_max`; exponential backoff when absent |
//! | `5xx`, timeout, connection error | `Retry` with `min(retry_base * 2^(attempt-1), retry_max)` |
//! | `3xx`, other `4xx`, other status | `Retry` after `client_error_retry`, plus an error log naming the status |
//!
//! Nothing is ever dropped or made dead. Stored reasons are short codes
//! (`http_503`, `timeout`, `connect`), never bodies.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use forge_jobs::{JobCtx, JobHandler, JobOutcome, JobRecord};
use reqwest::StatusCode;
use reqwest::header::{HOST, HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};

use crate::JOB_KIND;
use crate::config::{RetryPolicy, Route};
use crate::envelope::Envelope;
use crate::metrics::{RetryClass, RouteMetrics};

/// What one attempt came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// The destination answered `2xx`.
    Delivered,
    /// Try again after `after`.
    Retry {
        /// Classification, for metrics and logs.
        class: RetryClass,
        /// Short stored reason (`http_503`, `timeout`, …).
        reason: String,
        /// Delay before the job is claimable again.
        after: Duration,
    },
}

/// Map a destination status (and its `Retry-After`) to an [`Attempt`].
#[must_use]
pub fn classify_status(
    status: StatusCode,
    retry_after: Option<&str>,
    attempt: i32,
    policy: &RetryPolicy,
    now: DateTime<Utc>,
) -> Attempt {
    if status.is_success() {
        return Attempt::Delivered;
    }
    let reason = format!("http_{}", status.as_u16());
    let (class, after) = if status == StatusCode::TOO_MANY_REQUESTS {
        let after = retry_after
            .and_then(|v| parse_retry_after(v, now))
            .map_or_else(
                || policy.backoff(attempt),
                |d| d.max(Duration::from_secs(1)).min(policy.max),
            );
        (RetryClass::TooManyRequests, after)
    } else if status.is_server_error() {
        (RetryClass::ServerError, policy.backoff(attempt))
    } else if status.is_redirection() {
        (RetryClass::Redirect, policy.client_error)
    } else if status.is_client_error() {
        (RetryClass::ClientError, policy.client_error)
    } else {
        (RetryClass::OtherStatus, policy.client_error)
    };
    Attempt::Retry {
        class,
        reason,
        after,
    }
}

/// Map a transport error to an [`Attempt`].
#[must_use]
pub fn classify_error(error: &reqwest::Error, attempt: i32, policy: &RetryPolicy) -> Attempt {
    let (class, reason) = if error.is_timeout() {
        (RetryClass::Timeout, "timeout")
    } else if error.is_connect() {
        (RetryClass::Connect, "connect")
    } else {
        (RetryClass::Transport, "transport")
    };
    Attempt::Retry {
        class,
        reason: reason.to_owned(),
        after: policy.backoff(attempt),
    }
}

/// `Retry-After` as delta-seconds or an HTTP date. Past dates are zero.
#[must_use]
pub fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<Duration> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        (at.with_timezone(&Utc) - now)
            .to_std()
            .unwrap_or(Duration::ZERO),
    )
}

/// TLS for deliveries: aws-lc-rs, and the webpki roots compiled into the binary.
///
/// Left to itself reqwest verifies against the operating system's trust store,
/// which the `scratch` image does not have, so every HTTPS delivery would fail.
#[expect(
    clippy::expect_used,
    reason = "aws-lc-rs always supports rustls's default protocol versions"
)]
fn tls_config() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

/// Sends one route's envelopes to its fixed destination.
#[derive(Debug)]
pub struct Forwarder {
    client: reqwest::Client,
    destination: reqwest::Url,
    host: Option<HeaderValue>,
    /// The route's destination headers; every value is sensitive, so its
    /// `Debug` output is `Sensitive`.
    extra_headers: Vec<(HeaderName, HeaderValue)>,
    policy: RetryPolicy,
}

impl Forwarder {
    /// Build the route's HTTP client: connect and total deadlines, no
    /// redirects, no environment proxies (the destination is fixed by
    /// configuration only).
    pub fn new(route: &Route) -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(route.connect_timeout)
            .timeout(route.request_timeout)
            .user_agent(concat!("forge-relay/", env!("CARGO_PKG_VERSION")))
            .tls_backend_preconfigured(tls_config())
            .build()?;
        Ok(Self {
            client,
            destination: route.destination_url.clone(),
            // Validated by `Route::validate`.
            host: route
                .forward_host
                .as_deref()
                .and_then(|h| HeaderValue::from_str(h).ok()),
            // Values validated by `Route::validate`.
            extra_headers: route
                .destination_headers
                .iter()
                .filter_map(|(name, secret)| {
                    let mut value = HeaderValue::from_str(secret.expose()).ok()?;
                    value.set_sensitive(true);
                    Some((name.clone(), value))
                })
                .collect(),
            policy: route.retry,
        })
    }

    /// The retry delays in use.
    #[must_use]
    pub const fn policy(&self) -> &RetryPolicy {
        &self.policy
    }

    /// One delivery attempt. `attempt` counts from 1.
    pub async fn deliver(&self, envelope: Envelope, attempt: i32) -> Attempt {
        let mut headers =
            HeaderMap::with_capacity(envelope.headers.len() + self.extra_headers.len() + 1);
        for (name, value) in envelope.headers {
            headers.append(name, value);
        }
        // After the stored headers, replacing any of the same name a job
        // stored under an older configuration.
        for (name, value) in &self.extra_headers {
            headers.insert(name.clone(), value.clone());
        }
        if let Some(host) = &self.host {
            headers.insert(HOST, host.clone());
        }
        let request = self
            .client
            .post(self.destination.clone())
            .headers(headers)
            .body(envelope.body);
        match request.send().await {
            Ok(response) => {
                let retry_after = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                // The response body is never read: it is not needed and must
                // not be logged.
                classify_status(
                    response.status(),
                    retry_after.as_deref(),
                    attempt,
                    &self.policy,
                    Utc::now(),
                )
            }
            Err(e) => classify_error(&e, attempt, &self.policy),
        }
    }
}

/// One route's forwarder and counters.
#[derive(Debug)]
pub struct RouteDelivery {
    /// The route's forwarder.
    pub forwarder: Forwarder,
    /// The route's counters.
    pub metrics: Arc<RouteMetrics>,
}

/// The Forge handler for [`JOB_KIND`], on every route's queue.
#[derive(Debug)]
pub struct DeliveryHandler {
    routes: HashMap<String, RouteDelivery>,
}

/// Delay before re-reading a job whose own row could not be read.
const JOB_READ_RETRY: Duration = Duration::from_secs(5);

impl DeliveryHandler {
    /// A handler for these routes, keyed by route (= queue) name.
    #[must_use]
    pub const fn new(routes: HashMap<String, RouteDelivery>) -> Self {
        Self { routes }
    }
}

#[async_trait]
impl JobHandler for DeliveryHandler {
    fn kind(&self) -> &'static str {
        JOB_KIND
    }

    /// Only reached when called outside Forge's workers, which call
    /// [`Self::run_claimed`] with the claimed row: reads the row, then
    /// delivers as `run_claimed` does.
    async fn run(&self, ctx: JobCtx<'_>, _payload: serde_json::Value) -> JobOutcome {
        let Ok(Some(job)) = ctx.storage.jobs.get_job(&ctx.job_id).await else {
            return JobOutcome::Retry {
                after: JOB_READ_RETRY,
                reason: "job_read".to_owned(),
            };
        };
        self.run_claimed(ctx, &job).await
    }

    async fn run_claimed(&self, ctx: JobCtx<'_>, job: &JobRecord) -> JobOutcome {
        // The claimed row says which queue (= route) the job is on and how
        // many attempts Forge has counted, this one included.
        let Some(route) = self.routes.get(&job.queue_name) else {
            // Only reachable if a route was removed while its queue still
            // held jobs: keep them for an operator.
            tracing::error!(
                job_id = %ctx.job_id.as_str(),
                queue = %job.queue_name,
                "job on a queue with no configured route; kept for correction",
            );
            return JobOutcome::Retry {
                after: Duration::from_mins(15),
                reason: "route_unknown".to_owned(),
            };
        };
        let attempt = job.attempts;
        let outcome = match Envelope::from_payload(&job.payload) {
            Ok(envelope) => {
                let started = std::time::Instant::now();
                let outcome = route.forwarder.deliver(envelope, attempt).await;
                route.metrics.attempt_took(started.elapsed());
                outcome
            }
            Err(_) => Attempt::Retry {
                class: RetryClass::Payload,
                reason: "payload_invalid".to_owned(),
                after: route.forwarder.policy().client_error,
            },
        };
        match outcome {
            Attempt::Delivered => {
                route.metrics.delivered();
                // `enqueued_at` is stamped by the ingress process's clock;
                // skew between instances is clamped at zero.
                route.metrics.delivered_after(
                    (Utc::now() - job.enqueued_at)
                        .to_std()
                        .unwrap_or(Duration::ZERO),
                );
                JobOutcome::Done
            }
            Attempt::Retry {
                class,
                reason,
                after,
            } => {
                route.metrics.retried(class);
                if matches!(
                    class,
                    RetryClass::ClientError
                        | RetryClass::Redirect
                        | RetryClass::OtherStatus
                        | RetryClass::Payload
                ) {
                    tracing::error!(
                        route = %job.queue_name,
                        job_id = %ctx.job_id.as_str(),
                        attempt,
                        reason = %reason,
                        retry_in_secs = after.as_secs(),
                        "delivery refused by configuration-class failure; job kept for correction",
                    );
                }
                JobOutcome::Retry { after, reason }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test assertions")]
mod tests {
    use super::*;

    const POLICY: RetryPolicy = RetryPolicy {
        base: Duration::from_secs(5),
        max: Duration::from_secs(300),
        client_error: Duration::from_mins(15),
    };

    fn retry(status: u16, ra: Option<&str>, attempt: i32) -> (RetryClass, String, Duration) {
        let now = DateTime::parse_from_rfc3339("2026-12-06T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        match classify_status(
            StatusCode::from_u16(status).unwrap(),
            ra,
            attempt,
            &POLICY,
            now,
        ) {
            Attempt::Retry {
                class,
                reason,
                after,
            } => (class, reason, after),
            Attempt::Delivered => (RetryClass::Payload, "delivered".to_owned(), Duration::ZERO),
        }
    }

    #[test]
    fn success_is_any_2xx() {
        for s in [200, 201, 202, 204] {
            let now = Utc::now();
            assert_eq!(
                classify_status(StatusCode::from_u16(s).unwrap(), None, 1, &POLICY, now),
                Attempt::Delivered
            );
        }
    }

    #[test]
    fn transient_failures_back_off_exponentially_to_the_cap() {
        assert_eq!(
            retry(503, None, 1),
            (
                RetryClass::ServerError,
                "http_503".into(),
                Duration::from_secs(5)
            )
        );
        assert_eq!(retry(500, None, 3).2, Duration::from_secs(20));
        assert_eq!(retry(502, None, 40).2, Duration::from_secs(300));
        assert_eq!(POLICY.backoff(0), Duration::from_secs(5));
        assert_eq!(POLICY.backoff(i32::MAX), Duration::from_secs(300));
    }

    #[test]
    fn too_many_requests_honours_retry_after_capped() {
        assert_eq!(
            retry(429, Some("30"), 1),
            (
                RetryClass::TooManyRequests,
                "http_429".into(),
                Duration::from_secs(30)
            )
        );
        assert_eq!(retry(429, Some("86400"), 1).2, Duration::from_secs(300));
        assert_eq!(retry(429, Some("0"), 1).2, Duration::from_secs(1));
        assert_eq!(
            retry(429, Some("Sun, 06 Dec 2026 12:01:00 GMT"), 1).2,
            Duration::from_secs(60)
        );
        assert_eq!(retry(429, Some("soon"), 2).2, Duration::from_secs(10));
        assert_eq!(retry(429, None, 1).2, Duration::from_secs(5));
    }

    #[test]
    fn configuration_failures_wait_long_and_are_never_final() {
        for (s, class) in [
            (400, RetryClass::ClientError),
            (403, RetryClass::ClientError),
            (404, RetryClass::ClientError),
            (413, RetryClass::ClientError),
            (302, RetryClass::Redirect),
            (301, RetryClass::Redirect),
        ] {
            let (c, reason, after) = retry(s, None, 1);
            assert_eq!(c, class);
            assert_eq!(reason, format!("http_{s}"));
            assert_eq!(after, Duration::from_mins(15));
        }
    }

    #[test]
    fn destination_header_values_are_sensitive_and_never_in_debug() {
        let config = crate::config::Config::from_toml(
            r#"
            database_url_env = "DB"
            [[route]]
            name = "r"
            path = "/in"
            destination_url = "https://dest.internal/in"
            forward_headers = []
            verifier = { kind = "bearer", secret_env = "TOKEN" }
            destination_headers = { "cf-access-client-secret" = "ACCESS_SECRET" }
            "#,
            |name| match name {
                "DB" => Some("postgres://db/relay".to_owned()),
                "TOKEN" => Some("route-token".to_owned()),
                "ACCESS_SECRET" => Some("access-secret-value".to_owned()),
                _ => None,
            },
        )
        .unwrap();
        let forwarder = Forwarder::new(&config.routes[0]).unwrap();
        let (name, value) = &forwarder.extra_headers[0];
        assert_eq!(name, "cf-access-client-secret");
        assert!(value.is_sensitive());
        assert_eq!(value, "access-secret-value");
        let shown = format!("{forwarder:?}");
        assert!(!shown.contains("access-secret-value"), "{shown}");
        assert!(shown.contains("Sensitive"), "{shown}");
    }

    #[test]
    fn retry_after_parses_both_forms() {
        let now = Utc::now();
        assert_eq!(
            parse_retry_after(" 12 ", now),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            parse_retry_after("Thu, 01 Jan 1970 00:00:00 GMT", now),
            Some(Duration::ZERO)
        );
        assert_eq!(parse_retry_after("-1", now), None);
    }
}
