// SPDX-License-Identifier: MIT

//! The routes over a store in memory and a list cache on a throwaway Redis:
//! the order of judgement (decode, token, rules, lookup/conflict), the error
//! bodies, retire and search, the list cache-aside (generation keys bumped by
//! every write, the Scala format), Redis down a fallback, a store failure a
//! 500, and the docs.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use catalog_service::cache::ListCache;
use catalog_service::domain::OperatorAuth;
use catalog_service::server::{AppState, app};
use redis_cache::Cache;
use serde_json::{Value, json};
use service_testing::Redis;
use support::Memory;
use telemetry::logging::Logger;
use telemetry::metrics::Metrics;
use telemetry::tracing::Tracing;
use tower::ServiceExt;

const MISSING: &str = "/catalogs/00000000-0000-4000-8000-000000000000";

fn service(store: Memory, redis_url: &str) -> Router {
    let cache = Arc::new(Cache::new(redis_url, Duration::from_millis(500)).unwrap());
    let metrics = Metrics::new("catalog-service-test");
    app(AppState {
        store,
        cache: ListCache::new(cache, Duration::from_mins(1), &metrics),
        logger: Logger::stdout("catalog-service-test"),
        auth: OperatorAuth::new(TOKEN, "dev-operator"),
        metrics,
        tracer: Tracing::new("catalog-service-test", None, 1.0)
            .expect("tracing")
            .tracer(),
    })
}

const TOKEN: &str = "dev-operator-token";

/// Nothing listens there: every cache call is a miss.
const NO_REDIS: &str = "redis://127.0.0.1:1";

struct Answer {
    status: StatusCode,
    total: Option<String>,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

/// A request with the operator token.
async fn call(app: &Router, method: &str, path: &str, body: Option<Value>) -> Answer {
    let bearer = format!("Bearer {TOKEN}");
    call_as(app, method, path, body, Some(&bearer)).await
}

async fn call_as(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
    authorization: Option<&str>,
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(authorization) = authorization {
        request = request.header("authorization", authorization);
    }
    let request = request
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let total = response
        .headers()
        .get("x-total-count")
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Answer {
        status,
        total,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

fn entry(name: &str) -> Value {
    json!({"name": name, "description": "d", "priceCents": 5, "sku": format!("SKU-{name}")})
}

#[tokio::test]
async fn an_entry_is_created_read_updated_and_deleted() {
    let app = service(Memory::default(), NO_REDIS);
    let created = call(&app, "POST", "/catalogs", Some(entry("Mug"))).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let body = created.json();
    assert_eq!(
        (body["name"].clone(), body["priceCents"].clone()),
        (json!("Mug"), json!(5))
    );
    assert_eq!(body["createdAt"], body["updatedAt"]);
    let path = format!("/catalogs/{}", body["id"].as_str().unwrap());
    assert_eq!(call(&app, "GET", &path, None).await.json(), body);
    for method in ["PATCH", "PUT"] {
        let update = json!({"name": method, "description": "", "priceCents": 0});
        let updated = call(&app, method, &path, Some(update)).await;
        assert_eq!(updated.status, StatusCode::OK, "{method}");
        assert_eq!(
            (
                updated.json()["name"].clone(),
                updated.json()["sku"].clone()
            ),
            (json!(method), json!("SKU-Mug"))
        );
    }
    assert_eq!(
        call(&app, "DELETE", &path, None).await.status,
        StatusCode::NO_CONTENT
    );
    let gone = call(&app, "GET", &path, None).await;
    assert_eq!(
        (gone.status, gone.json()),
        (StatusCode::NOT_FOUND, json!({"error": "Catalog not found"}))
    );
    assert_eq!(
        call(&app, "DELETE", &path, None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn decoding_then_the_rules_then_the_lookup_is_judged() {
    let app = service(Memory::default(), NO_REDIS);
    let text = |answer: &Answer| (answer.status, answer.body.clone());
    let id = (
        StatusCode::BAD_REQUEST,
        "Invalid value for: path parameter id".to_owned(),
    );
    for method in ["GET", "DELETE", "PATCH", "PUT"] {
        assert_eq!(
            text(&call(&app, method, "/catalogs/nope", Some(json!({}))).await),
            id,
            "{method}"
        );
    }
    let undecodable = call(&app, "POST", "/catalogs", Some(json!({"name": "n"}))).await;
    assert_eq!(undecodable.status, StatusCode::BAD_REQUEST);
    assert!(
        undecodable.body.starts_with("Invalid value for: body ("),
        "{}",
        undecodable.body
    );
    assert_eq!(
        call(&app, "PATCH", MISSING, Some(json!({"name": "n"})))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let refused = call(
        &app,
        "POST",
        "/catalogs",
        Some(json!({"name": "n", "description": "d", "priceCents": -1, "sku": "S"})),
    )
    .await;
    assert_eq!(
        (refused.status, refused.json()),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "priceCents must be at least 0, got -1"})
        )
    );
    let invalid_first = call(
        &app,
        "PUT",
        MISSING,
        Some(json!({"name": "", "description": "d", "priceCents": 1})),
    )
    .await;
    assert_eq!(
        invalid_first.json(),
        json!({"error": "name must not be blank"})
    );
    let missing = call(
        &app,
        "PATCH",
        MISSING,
        Some(json!({"name": "n", "description": "d", "priceCents": 1})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_list_pages_newest_first_with_the_total() {
    let app = service(Memory::default(), NO_REDIS);
    let empty = call(&app, "GET", "/catalogs", None).await;
    assert_eq!(
        (empty.status, empty.total.as_deref(), empty.json()),
        (StatusCode::OK, Some("0"), json!([]))
    );
    let mut ids = Vec::new();
    for n in 0..3 {
        ids.push(
            call(&app, "POST", "/catalogs", Some(entry(&format!("E{n}"))))
                .await
                .json()["id"]
                .clone(),
        );
    }
    let all = call(&app, "GET", "/catalogs", None).await;
    assert_eq!(all.total.as_deref(), Some("3"));
    assert_eq!(
        all.json()
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect::<Vec<_>>(),
        [ids[2].clone(), ids[1].clone(), ids[0].clone()]
    );
    let page = call(&app, "GET", "/catalogs?limit=1&offset=1", None).await;
    assert_eq!(
        (page.total.as_deref(), page.json()[0]["id"].clone()),
        (Some("3"), ids[1].clone())
    );
    for query in ["limit=0", "limit=101", "offset=-1"] {
        let bad = call(&app, "GET", &format!("/catalogs?{query}"), None).await;
        assert_eq!(
            (bad.status, bad.json()),
            (
                StatusCode::BAD_REQUEST,
                json!({"error": "Invalid pagination parameters"})
            ),
            "{query}"
        );
    }
    for query in ["limit=lots", "offset=x"] {
        let bad = call(&app, "GET", &format!("/catalogs?{query}"), None).await;
        assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{query}");
        assert!(
            bad.body.starts_with("Invalid value for: query parameter "),
            "{}",
            bad.body
        );
    }
}

#[tokio::test]
async fn a_page_is_cached_under_the_generation_every_write_bumps_and_reads_the_scala_format() {
    let redis = Redis::start();
    let app = service(Memory::default(), &redis.url());
    let raw = Cache::new(&redis.url(), Duration::from_millis(500)).unwrap();
    let generation = || async { raw.get("catalog-list:gen").await.unwrap() };
    assert_eq!(generation().await, None, "missing is 0");
    let first = call(&app, "GET", "/catalogs", None).await;
    let cached: Value = serde_json::from_str(
        &raw.get("catalog-list:g0:active:20:0")
            .await
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cached, json!({"catalogs": first.json(), "total": 0}));
    let created = call(&app, "POST", "/catalogs", Some(entry("First"))).await;
    assert_eq!(generation().await.as_deref(), Some("1"));
    let fresh = call(&app, "GET", "/catalogs", None).await;
    assert_eq!(fresh.total.as_deref(), Some("1"), "the write is seen");
    assert!(
        raw.get("catalog-list:g1:active:20:0")
            .await
            .unwrap()
            .is_some()
    );
    let path = format!("/catalogs/{}", created.json()["id"].as_str().unwrap());
    let update = json!({"name": "Renamed", "description": "", "priceCents": 0});
    call(&app, "PUT", &path, Some(update)).await;
    assert_eq!(generation().await.as_deref(), Some("2"));
    assert_eq!(
        call(&app, "GET", "/catalogs", None).await.json()[0]["name"],
        "Renamed"
    );
    call(&app, "DELETE", &path, None).await;
    assert_eq!(generation().await.as_deref(), Some("3"));
    let refused = call(&app, "DELETE", &path, None).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    assert_eq!(
        generation().await.as_deref(),
        Some("3"),
        "a refused write keeps it"
    );
    call(&app, "POST", "/catalogs", Some(entry("Second"))).await;
    let scala = r#"{"catalogs":[{"id":"x","name":"Scala","description":"","priceCents":0,"sku":"S","imageUrl":null,"imageAlt":null,"status":"active","createdAt":"2026-11-22T21:42:51.470557Z","updatedAt":"2026-11-22T21:42:51.470557Z"}],"total":42}"#;
    raw.set("catalog-list:g4:all:3:9", scala, Duration::from_mins(1))
        .await
        .unwrap();
    let served = call(&app, "GET", "/catalogs?limit=3&offset=9&status=all", None).await;
    assert_eq!(
        (served.json()[0]["name"].clone(), served.total.as_deref()),
        (json!("Scala"), Some("42"))
    );
    raw.set(
        "catalog-list:g4:active:4:0",
        "not json",
        Duration::from_mins(1),
    )
    .await
    .unwrap();
    let unreadable = call(&app, "GET", "/catalogs?limit=4", None).await;
    assert_eq!(
        unreadable.total.as_deref(),
        Some("1"),
        "an unreadable entry is a miss"
    );
    let searched = call(&app, "GET", "/catalogs?q=second&limit=6", None).await;
    assert_eq!(searched.total.as_deref(), Some("1"));
    assert!(
        raw.get("catalog-list:g4:active:6:0")
            .await
            .unwrap()
            .is_none(),
        "a search isn't cached"
    );
    raw.set("catalog-list:gen", "garbage", Duration::from_mins(1))
        .await
        .unwrap();
    let odd = call(&app, "GET", "/catalogs?limit=7", None).await;
    assert_eq!(
        (odd.status, odd.total.as_deref()),
        (StatusCode::OK, Some("1")),
        "an unreadable generation falls back to the store"
    );
    redis.stop();
    let down = call(&app, "GET", "/catalogs?limit=5", None).await;
    assert_eq!(
        (down.status, down.total.as_deref()),
        (StatusCode::OK, Some("1")),
        "Redis down falls back to the store"
    );
    let written = call(&app, "POST", "/catalogs", Some(entry("Third"))).await;
    assert_eq!(
        written.status,
        StatusCode::CREATED,
        "a failed invalidation doesn't fail the write"
    );
}

#[tokio::test]
async fn every_write_needs_the_operator_token_judged_after_decoding_and_before_the_rest() {
    let app = service(Memory::default(), NO_REDIS);
    let made = call(&app, "POST", "/catalogs", Some(entry("Mug")))
        .await
        .json();
    let path = format!("/catalogs/{}", made["id"].as_str().unwrap());
    let refused = json!({"error": "Invalid operator token"});
    let invalid = json!({"name": "", "description": "d", "priceCents": 1, "sku": "S"});
    let used = json!({"name": "n", "description": "d", "priceCents": 1, "sku": "SKU-Mug"});
    let update = json!({"name": "n", "description": "d", "priceCents": 1});
    for authorization in [None, Some("Bearer nope"), Some("Basic x"), Some("Bearer ")] {
        for (method, target, body) in [
            ("POST", "/catalogs", Some(invalid.clone())),
            ("POST", "/catalogs", Some(used.clone())),
            ("PATCH", MISSING, Some(update.clone())),
            ("PUT", path.as_str(), Some(update.clone())),
            ("DELETE", MISSING, None),
            ("DELETE", path.as_str(), None),
        ] {
            let answer = call_as(&app, method, target, body, authorization).await;
            assert_eq!(
                (answer.status, answer.json()),
                (StatusCode::UNAUTHORIZED, refused.clone()),
                "{method} {target} {authorization:?}"
            );
        }
    }
    assert_eq!(
        call(&app, "GET", &path, None).await.json(),
        made,
        "nothing changed"
    );
    let malformed = call_as(&app, "PATCH", "/catalogs/nope", Some(update.clone()), None).await;
    assert_eq!(
        malformed.status,
        StatusCode::BAD_REQUEST,
        "the id decodes first"
    );
    let undecodable = call_as(&app, "POST", "/catalogs", Some(json!({"name": 1})), None).await;
    assert_eq!(
        undecodable.status,
        StatusCode::BAD_REQUEST,
        "the body decodes first"
    );
    let lower = call_as(
        &app,
        "POST",
        "/catalogs",
        Some(entry("Lower")),
        Some("bearer dev-operator-token"),
    )
    .await;
    assert_eq!(lower.status, StatusCode::CREATED);
    let read = call_as(&app, "GET", "/catalogs", None, None).await;
    assert_eq!(read.status, StatusCode::OK, "reads are open");
}

#[tokio::test]
async fn a_used_sku_is_409_and_an_image_is_judged_after_the_name() {
    let app = service(Memory::default(), NO_REDIS);
    call(&app, "POST", "/catalogs", Some(entry("Mug"))).await;
    let again = call(&app, "POST", "/catalogs", Some(entry("Mug"))).await;
    assert_eq!(
        (again.status, again.json()),
        (
            StatusCode::CONFLICT,
            json!({"error": "sku already exists: SKU-Mug"})
        )
    );
    let rich = json!({
        "name": "Rich", "description": "d", "priceCents": 1, "sku": "R",
        "longDescription": "Long", "imageUrl": "https://h/a.jpg", "imageAlt": "A"
    });
    let created = call(&app, "POST", "/catalogs", Some(rich)).await.json();
    assert_eq!(
        (
            created["longDescription"].clone(),
            created["imageUrl"].clone(),
            created["imageAlt"].clone(),
            created["status"].clone()
        ),
        (
            json!("Long"),
            json!("https://h/a.jpg"),
            json!("A"),
            json!("active")
        )
    );
    let listed = call(&app, "GET", "/catalogs", None).await.json();
    assert!(
        listed[0].get("longDescription").is_none(),
        "a summary has no longDescription"
    );
    assert_eq!(listed[0]["imageUrl"], "https://h/a.jpg");
    let path = format!("/catalogs/{}", created["id"].as_str().unwrap());
    let cleared = call(
        &app,
        "PATCH",
        &path,
        Some(json!({"name": "Rich", "description": "d", "priceCents": 1})),
    )
    .await
    .json();
    assert_eq!(
        (
            cleared["longDescription"].clone(),
            cleared["imageUrl"].clone()
        ),
        (Value::Null, Value::Null),
        "a full replace"
    );
    let bad_image = call(
        &app,
        "PATCH",
        &path,
        Some(json!({"name": "", "description": "d", "priceCents": 1, "imageAlt": "x"})),
    )
    .await;
    assert_eq!(bad_image.json(), json!({"error": "name must not be blank"}));
    let alt_alone = call(
        &app,
        "PATCH",
        &path,
        Some(json!({"name": "n", "description": "d", "priceCents": 1, "imageAlt": "x"})),
    )
    .await;
    assert_eq!(
        (alt_alone.status, alt_alone.json()),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "imageAlt requires imageUrl"})
        )
    );
}

#[tokio::test]
async fn an_entry_retires_and_the_list_filters_and_searches() {
    let app = service(Memory::default(), NO_REDIS);
    let live = call(&app, "POST", "/catalogs", Some(entry("Live")))
        .await
        .json();
    let gone = call(&app, "POST", "/catalogs", Some(entry("Gone")))
        .await
        .json();
    let path = format!("/catalogs/{}", gone["id"].as_str().unwrap());
    let base = json!({"name": "Gone", "description": "d", "priceCents": 5});
    let mut retire = base.clone();
    retire["status"] = json!("retired");
    assert_eq!(
        call(&app, "PATCH", &path, Some(retire)).await.json()["status"],
        "retired"
    );
    assert_eq!(
        call(&app, "PUT", &path, Some(base.clone())).await.json()["status"],
        "retired",
        "omitted keeps it"
    );
    let mut unknown = base.clone();
    unknown["status"] = json!("gone");
    assert_eq!(
        call(&app, "PATCH", &path, Some(unknown)).await.json(),
        json!({"error": "status must be one of active, retired"})
    );
    assert_eq!(call(&app, "GET", &path, None).await.status, StatusCode::OK);
    let ids = |answer: &Answer| {
        answer
            .json()
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect::<Vec<_>>()
    };
    for (query, want) in [
        ("", vec![live["id"].clone()]),
        ("?status=retired", vec![gone["id"].clone()]),
        ("?status=all", vec![gone["id"].clone(), live["id"].clone()]),
        ("?status=all&q=%20GON%20", vec![gone["id"].clone()]),
        ("?q=gone", vec![]),
        ("?q=sku-live", vec![live["id"].clone()]),
        ("?q=%20%20", vec![live["id"].clone()]),
    ] {
        let answer = call(&app, "GET", &format!("/catalogs{query}"), None).await;
        assert_eq!(
            (ids(&answer), answer.total.clone()),
            (want.clone(), Some(want.len().to_string())),
            "{query}"
        );
    }
    let long = "a".repeat(101);
    for (query, error) in [
        ("?status=gone", "status must be one of active, retired, all"),
        ("?limit=0&status=gone", "Invalid pagination parameters"),
        (
            &format!("?q={long}") as &str,
            "q must be at most 100 characters",
        ),
        (
            &format!("?status=gone&q={long}"),
            "status must be one of active, retired, all",
        ),
    ] {
        let answer = call(&app, "GET", &format!("/catalogs{query}"), None).await;
        assert_eq!(
            (answer.status, answer.json()),
            (StatusCode::BAD_REQUEST, json!({"error": error})),
            "{query}"
        );
    }
}

#[tokio::test]
async fn a_store_failure_is_a_500_and_readiness_follows_the_store_only() {
    let store = Memory::default();
    let app = service(store.clone(), NO_REDIS);
    assert_eq!(
        call(&app, "GET", "/health/ready", None).await.status,
        StatusCode::OK,
        "Redis is not checked"
    );
    store.failing.store(true, Ordering::SeqCst);
    let update = Some(json!({"name": "n", "description": "d", "priceCents": 1}));
    for (method, path, body) in [
        ("POST", "/catalogs", Some(entry("n"))),
        ("GET", MISSING, None),
        ("PATCH", MISSING, update),
        ("DELETE", MISSING, None),
        ("GET", "/catalogs", None),
    ] {
        let failed = call(&app, method, path, body).await;
        assert_eq!(
            (failed.status, failed.body),
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error".to_owned()
            ),
            "{method} {path}"
        );
    }
    store.down.store(true, Ordering::SeqCst);
    assert_eq!(
        call(&app, "GET", "/health/ready", None).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn the_docs_and_the_edge() {
    let app = service(Memory::default(), NO_REDIS);
    let yaml = call(&app, "GET", "/docs/docs.yaml", None).await;
    assert_eq!(yaml.status, StatusCode::OK);
    for operation in [
        "getCatalogs",
        "postCatalogs",
        "getCatalogsId",
        "patchCatalogsId",
        "putCatalogsId",
        "deleteCatalogsId",
        "getHealthReady",
    ] {
        assert!(yaml.body.contains(operation), "{operation}");
    }
    assert_eq!(
        call(&app, "GET", "/docs/", None).await.status,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, "GET", "/docs/asyncapi.json", None).await.json()["channels"],
        json!({})
    );
    assert!(
        call(&app, "GET", "/docs/asyncapi/", None)
            .await
            .body
            .contains("publishes and consumes nothing")
    );
    assert_eq!(
        call(&app, "GET", "/nope", None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, "POST", MISSING, None).await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    let request = Request::builder()
        .method("GET")
        .uri("/catalogs")
        .header("origin", "http://localhost:5173")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.headers()["access-control-expose-headers"],
        "X-Total-Count"
    );
    let preflight = Request::builder()
        .method("OPTIONS")
        .uri("/catalogs")
        .header("origin", "http://localhost:5173")
        .header("access-control-request-method", "PATCH")
        .header(
            "access-control-request-headers",
            "content-type, authorization",
        )
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(preflight).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["access-control-allow-headers"],
        "Content-Type, Authorization"
    );
}
