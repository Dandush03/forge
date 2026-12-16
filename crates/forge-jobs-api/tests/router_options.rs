//! `build_router_with` against an in-memory `SQLite` store: read-only route
//! absence, payload redaction, the payload-search refusal, `/capabilities`,
//! the overview's policy field, the scoped retry-all, and the defaults
//! staying exactly what `build_router` always served.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration test crashes loudly on setup/assert failures"
)]

use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use forge_jobs::storage::NewCronSchedule;
use forge_jobs::{EnqueueRequest, JobStatus, SqliteStorage, Storage};
use forge_jobs_api::{
    MutationAccess, PayloadAccess, RouterOptions, build_router, build_router_with,
};
use serde_json::{Value, json};
use tower::ServiceExt as _;

const SECRET: &str = "sig=very-secret-signature";

async fn storage() -> Arc<Storage> {
    let inner = Arc::new(SqliteStorage::open_in_memory().await.unwrap());
    let storage = Storage::from_one(inner);
    for q in ["alpha", "beta"] {
        storage.config.ensure_queue(q, 2).await.unwrap();
    }
    Arc::new(storage)
}

async fn enqueue(storage: &Storage, queue: &'static str) -> String {
    storage
        .jobs
        .enqueue(
            EnqueueRequest::new(
                "relay_like",
                json!({ "headers": { "x-signature": SECRET } }),
            )
            .on_queue(queue),
        )
        .await
        .unwrap()
        .id()
        .as_str()
        .to_owned()
}

/// Claim the queue's pending row and fail it, so the retry-all routes
/// have work.
async fn fail(storage: &Storage, queue: &str) {
    let claimed = storage
        .jobs
        .claim_next(queue, "test-proc")
        .await
        .unwrap()
        .unwrap();
    storage
        .jobs
        .finalize(
            &claimed.id,
            Some("test-proc"),
            forge_jobs::FinalizeOutcome::Failed {
                retry_after: std::time::Duration::from_secs(3600),
                message: "boom".into(),
            },
        )
        .await
        .unwrap();
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder().method(method).uri(path);
    let req = match body {
        Some(b) => req
            .header("content-type", "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

fn read_only_hidden() -> RouterOptions {
    RouterOptions::default()
        .with_mutations(MutationAccess::ReadOnly)
        .with_payloads(PayloadAccess::Hidden)
}

/// Every mutating route, with a body it would accept.
fn mutations(id: &str) -> Vec<(String, Value)> {
    vec![
        ("/queue/cleanup".into(), json!({})),
        ("/queue/alpha/max-workers".into(), json!({ "n": 3 })),
        ("/queue/alpha/paused".into(), json!({ "paused": true })),
        (
            "/queue/alpha/retention".into(),
            json!({ "done_days": 1, "dead_days": 1 }),
        ),
        (
            "/queue/alpha/backoff".into(),
            json!({ "enabled": true, "base_seconds": 1, "max_seconds": 2 }),
        ),
        (
            "/jobs/enqueue".into(),
            json!({ "kind": "k", "payload": {} }),
        ),
        ("/jobs/enqueue-demo".into(), json!({})),
        (format!("/jobs/run-now/{id}"), json!({})),
        ("/jobs/retry".into(), json!({ "ids": [id] })),
        ("/jobs/retry-all-failed".into(), json!({})),
        (
            "/jobs/retry-all-by-status".into(),
            json!({ "status": "failed" }),
        ),
        ("/jobs/delete".into(), json!({ "ids": [id] })),
        ("/jobs/requeue".into(), json!({ "ids": [id] })),
        ("/jobs/delete-done-older-than".into(), json!({ "days": 0 })),
        (
            "/jobs/delete-by-status".into(),
            json!({ "status": "pending" }),
        ),
        ("/cron/tick/enabled".into(), json!({ "enabled": false })),
        ("/cron/tick/expr".into(), json!({ "expr": "* * * * * *" })),
        ("/cron/tick/dedupe".into(), json!({ "dedupe": true })),
        ("/cron/tick/trigger".into(), json!({})),
    ]
}

async fn add_cron(storage: &Storage) {
    storage
        .cron
        .ensure_schedule(NewCronSchedule {
            name: "tick".into(),
            kind: "relay_like".into(),
            payload: json!({ "token": SECRET }),
            queue_name: Some("alpha".into()),
            cron_expr: "0 0 * * * *".into(),
            enabled: true,
            max_attempts: Some(3),
            dedupe_key: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn read_only_mounts_no_mutating_route_but_keeps_the_reads() {
    let storage = storage().await;
    let id = enqueue(&storage, "alpha").await;
    add_cron(&storage).await;
    let app = build_router_with(storage.clone(), read_only_hidden());

    for (path, body) in mutations(&id) {
        let (status, _) = call(&app, Method::POST, &path, Some(body)).await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED,
            "{path} answered {status}"
        );
    }
    // Nothing moved: the job is still pending, the queue unpaused, the
    // schedule enabled.
    let row = storage
        .jobs
        .get_job(&forge_jobs::JobId::new(id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, JobStatus::Pending);
    let (_, overview) = call(&app, Method::GET, "/queue/overview", None).await;
    assert!(
        overview
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q["paused"] == false)
    );

    // The reads, `POST /jobs/list` included, still answer.
    for path in [
        "/health",
        "/capabilities",
        "/metrics",
        "/storage/info",
        "/queue/overview",
        "/queue/processes",
        "/queue/workers",
        "/jobs/failed?limit=5",
        "/jobs/kinds",
        "/jobs/scheduled",
        "/cron",
    ] {
        let (status, _) = call(&app, Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}");
    }
    let (status, page) = call(
        &app,
        Method::POST,
        "/jobs/list",
        Some(json!({ "filter": {}, "limit": 10, "offset": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 1);
    let (status, _) = call(&app, Method::GET, &format!("/jobs/inspect/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn hidden_payloads_never_leave_the_server() {
    let storage = storage().await;
    let id = enqueue(&storage, "alpha").await;
    add_cron(&storage).await;
    let app = build_router_with(storage, read_only_hidden());

    let (status, job) = call(&app, Method::GET, &format!("/jobs/inspect/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(job["payload"], Value::Null);
    assert_eq!(job["payload_redacted"], true);
    assert_eq!(job["row"]["id"], id.as_str());

    let (_, cron) = call(&app, Method::GET, "/cron", None).await;
    assert_eq!(cron[0]["payload"], Value::Null);
    assert_eq!(cron[0]["payload_redacted"], true);

    // No route echoes the secret.
    for path in [
        format!("/jobs/inspect/{id}"),
        "/cron".to_owned(),
        "/jobs/scheduled".to_owned(),
        "/queue/overview".to_owned(),
    ] {
        let (_, body) = call(&app, Method::GET, &path, None).await;
        assert!(
            !body.to_string().contains(SECRET),
            "{path} leaked the payload"
        );
    }
}

#[tokio::test]
async fn payload_search_is_refused_where_payloads_are_hidden() {
    let storage = storage().await;
    enqueue(&storage, "alpha").await;
    enqueue(&storage, "beta").await;
    let search = |queues: Value| json!({ "filter": { "queues": queues, "payload_search": "very-secret" }, "limit": 10, "offset": 0 });

    let hidden = build_router_with(storage.clone(), read_only_hidden());
    let (status, err) = call(&hidden, Method::POST, "/jobs/list", Some(search(json!([])))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["kind"], "validation");
    assert_eq!(err["field"], "payload_search");
    // An empty or blank search is not a search.
    let (status, _) = call(
        &hidden,
        Method::POST,
        "/jobs/list",
        Some(json!({ "filter": { "payload_search": "  " }, "limit": 10, "offset": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Hidden for `alpha` only: searching `beta` works, `alpha` or every
    // queue (which includes `alpha`) does not.
    let partial = build_router_with(
        storage,
        RouterOptions::default().with_payloads(PayloadAccess::HiddenFor(HashSet::from([
            "alpha".to_owned()
        ]))),
    );
    let (status, page) = call(
        &partial,
        Method::POST,
        "/jobs/list",
        Some(search(json!(["beta"]))),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 1);
    for queues in [json!(["alpha"]), json!([]), json!(["alpha", "beta"])] {
        let (status, _) = call(
            &partial,
            Method::POST,
            "/jobs/list",
            Some(search(queues.clone())),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{queues}");
    }
}

#[tokio::test]
async fn partial_hiding_redacts_only_the_named_queues() {
    let storage = storage().await;
    let a = enqueue(&storage, "alpha").await;
    let b = enqueue(&storage, "beta").await;
    let app = build_router_with(
        storage,
        RouterOptions::default().with_payloads(PayloadAccess::HiddenFor(HashSet::from([
            "alpha".to_owned()
        ]))),
    );
    let (_, ja) = call(&app, Method::GET, &format!("/jobs/inspect/{a}"), None).await;
    let (_, jb) = call(&app, Method::GET, &format!("/jobs/inspect/{b}"), None).await;
    assert_eq!(ja["payload_redacted"], true);
    assert_eq!(ja["payload"], Value::Null);
    assert_eq!(jb["payload_redacted"], false);
    assert_eq!(jb["payload"]["headers"]["x-signature"], SECRET);
    let (_, caps) = call(&app, Method::GET, "/capabilities", None).await;
    assert_eq!(caps["payloads"], "partial");
    assert_eq!(caps["payload_hidden_queues"], json!(["alpha"]));
    assert_eq!(caps["read_only"], false);
}

#[tokio::test]
async fn capabilities_report_the_options() {
    let storage = storage().await;
    let app = build_router_with(
        storage.clone(),
        read_only_hidden()
            .with_policies_known(true)
            .with_config_owner("forge-relay"),
    );
    let (status, caps) = call(&app, Method::GET, "/capabilities", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        caps,
        json!({
            "read_only": true,
            "payloads": "hidden",
            "payload_hidden_queues": [],
            "policies_known": true,
            "config_owner": "forge-relay",
        })
    );
}

#[tokio::test]
async fn the_defaults_are_unchanged() {
    let storage = storage().await;
    let id = enqueue(&storage, "alpha").await;
    add_cron(&storage).await;
    let app = build_router(storage.clone());

    let (_, caps) = call(&app, Method::GET, "/capabilities", None).await;
    assert_eq!(
        caps,
        json!({
            "read_only": false,
            "payloads": "full",
            "payload_hidden_queues": [],
            "policies_known": false,
            "config_owner": null,
        })
    );
    let (_, job) = call(&app, Method::GET, &format!("/jobs/inspect/{id}"), None).await;
    assert_eq!(job["payload"]["headers"]["x-signature"], SECRET);
    assert_eq!(job["payload_redacted"], false);
    let (_, cron) = call(&app, Method::GET, "/cron", None).await;
    assert_eq!(cron[0]["payload"]["token"], SECRET);
    let (status, page) = call(
        &app,
        Method::POST,
        "/jobs/list",
        Some(json!({ "filter": { "payload_search": "very-secret" }, "limit": 10, "offset": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["total"], 1);

    // The overview carries a policy; a default queue's is all false.
    let (_, overview) = call(&app, Method::GET, "/queue/overview", None).await;
    for q in overview.as_array().unwrap() {
        assert_eq!(
            q["policy"],
            json!({ "delete_on_success": false, "never_dead": false })
        );
    }

    // Mutations are mounted.
    let (status, _) = call(
        &app,
        Method::POST,
        "/queue/alpha/paused",
        Some(json!({ "paused": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, n) = call(
        &app,
        Method::POST,
        "/jobs/delete",
        Some(json!({ "ids": [id] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(n, 1);
}

#[tokio::test]
async fn retry_all_by_status_can_be_scoped_to_one_queue() {
    let storage = storage().await;
    for q in ["alpha", "beta"] {
        enqueue(&storage, q).await;
        fail(&storage, q).await;
    }
    let app = build_router(storage.clone());
    let failed = |q: &'static str| {
        let storage = storage.clone();
        async move { storage.jobs.count_by_status(q).await.unwrap().failed }
    };
    assert_eq!((failed("alpha").await, failed("beta").await), (1, 1));

    let (status, n) = call(
        &app,
        Method::POST,
        "/jobs/retry-all-by-status",
        Some(json!({ "status": "failed", "queue_name": "alpha" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(n, 1);
    assert_eq!(
        (failed("alpha").await, failed("beta").await),
        (0, 1),
        "beta untouched"
    );

    // Without a queue it still sweeps every queue, as before.
    let (_, n) = call(
        &app,
        Method::POST,
        "/jobs/retry-all-by-status",
        Some(json!({ "status": "failed" })),
    )
    .await;
    assert_eq!(n, 1);
    assert_eq!(failed("beta").await, 0);
}

#[test]
fn the_policy_maps_onto_the_wire() {
    let relay = forge_jobs::QueuePolicy::new()
        .delete_on_success()
        .never_dead();
    let dto: forge_jobs_api::dto::QueuePolicyDto = relay.into();
    assert_eq!(
        serde_json::to_value(dto).unwrap(),
        json!({ "delete_on_success": true, "never_dead": true })
    );
    let dto: forge_jobs_api::dto::QueuePolicyDto = forge_jobs::QueuePolicy::default().into();
    assert_eq!(
        serde_json::to_value(dto).unwrap(),
        json!({ "delete_on_success": false, "never_dead": false })
    );
}
