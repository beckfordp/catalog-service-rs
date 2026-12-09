// SPDX-License-Identifier: MIT

//! The service's API description: what tapir generated from the Scala
//! endpoints (capture 20261209 openapi.yaml), stated once here next to the
//! DTO types it derives the schemas from, served with Swagger UI
//! (CATALOG-D1); and an AsyncAPI document with no channels, since the service
//! publishes and consumes nothing (CATALOG-D2; the Scala service serves none,
//! decision A6).

use axum::Router;
use serde_json::{Value, json};
use telemetry::docs::openapi::{Api, Operation};
use telemetry::docs::{asyncapi, swagger};

use crate::routes::{
    CatalogResponse, CatalogSummaryResponse, CreateCatalogRequest, ErrorResponse,
    UpdateCatalogRequest,
};

const ID: &str = "3f2b8c1e-7a4d-4e9b-9c2a-1d5e6f7a8b90";
const ID_DESCRIPTION: &str = "Catalog id (UUID). A malformed id returns 400.";
const NAME: &str = "Rolex Submariner";
const DESCRIPTION: &str = "Iconic diver's watch, 41mm stainless steel case";
const SKU: &str = "watch-rolex-submariner";
const LONG: &str = "Launched in 1953, the Submariner set the standard for dive watches.";
const IMAGE_URL: &str = "https://images.unsplash.com/photo-1523170335258-f5ed11844a49?w=800";
const IMAGE_ALT: &str = "Rolex Submariner on a dark background";
const RULE: &str = "The body breaks a catalog rule: blank `name`/`sku`, `priceCents` < 0, or a \
                    bad image — not an absolute https `imageUrl` (max 2048), `imageUrl` without \
                    non-blank `imageAlt` (max 300), or `imageAlt` without `imageUrl`; on update, \
                    a `status` other than `active`/`retired`.";
const TOKEN: &str =
    " Needs the operator token; checked before anything else (401, then 400/404/409).";

fn summary_example() -> Value {
    json!({
        "id": ID,
        "name": NAME,
        "description": DESCRIPTION,
        "priceCents": 950_000,
        "sku": SKU,
        "imageUrl": IMAGE_URL,
        "imageAlt": IMAGE_ALT,
        "status": "active",
        "createdAt": "2026-11-01T09:30:00Z",
        "updatedAt": "2026-11-01T09:45:00Z",
    })
}

fn example() -> Value {
    json!({
        "id": ID,
        "name": NAME,
        "description": DESCRIPTION,
        "priceCents": 950_000,
        "sku": SKU,
        "longDescription": LONG,
        "imageUrl": IMAGE_URL,
        "imageAlt": IMAGE_ALT,
        "status": "active",
        "createdAt": "2026-11-01T09:30:00Z",
        "updatedAt": "2026-11-01T09:45:00Z",
    })
}

/// A JSON body: its schema component and example. (Always `Some`: the
/// builder takes `None` for a response without one.)
#[allow(clippy::unnecessary_wraps)]
fn entry() -> Option<(&'static str, Value)> {
    Some(("CatalogResponse", example()))
}

#[allow(clippy::unnecessary_wraps)]
fn error(message: &str) -> Option<(&'static str, Value)> {
    Some(("ErrorResponse", json!({ "error": message })))
}

fn update_body() -> Value {
    json!({
        "name": NAME,
        "description": DESCRIPTION,
        "priceCents": 950_000,
        "longDescription": LONG,
        "imageUrl": IMAGE_URL,
        "imageAlt": IMAGE_ALT,
        "status": "retired",
    })
}

fn by_id(operation: Operation) -> Operation {
    operation
        .tag("catalogs")
        .path_parameter("id", ID_DESCRIPTION, json!(ID))
}

/// A write: the operator token's header and its 401.
fn guarded(operation: Operation) -> Operation {
    operation.header_parameter(
        "Authorization",
        "`Bearer <operator token>` — the dev-only operator token (ADR 0024), not production \
         auth.",
        json!("Bearer dev-operator-token"),
    )
}

fn unauthorized(operation: Operation) -> Operation {
    operation.response(
        401,
        "The operator token is absent, malformed or does not match.",
        error("Invalid operator token"),
    )
}

fn not_found(operation: Operation) -> Operation {
    operation.response(404, "No catalog with this id.", error("Catalog not found"))
}

fn update(operation: Operation, summary: &str, description: &str) -> Operation {
    not_found(unauthorized(
        guarded(by_id(operation))
            .summary(summary)
            .description(&format!("{description}{TOKEN}"))
            .request_body("UpdateCatalogRequest", update_body())
            .response(200, "", entry())
            .response(400, RULE, error("priceCents must be at least 0, got -1")),
    ))
}

/// `GET /catalogs`.
fn list() -> Operation {
    Operation::get("/catalogs")
        .tag("catalogs")
        .summary("List catalog entries")
        .description(
            "One page of card summaries (no `longDescription` — read `GET \
                     /catalogs/{id}`), newest first (ties by id); `X-Total-Count` is the true \
                     total. Filtered by `status` (default `active`, so retired products drop out \
                     of the storefront). Optional `q` searches name and SKU (admin search). \
                     Unsearched pages are cached per (status, limit, offset) with a 60s default \
                     TTL; every write invalidates all cached pages; falls back to Postgres if \
                     Redis fails. Bad limit/offset/status/q → 400.",
        )
        .query_parameter(
            "limit",
            "Maximum entries to return (1–100, default 20).",
            json!(20),
        )
        .query_parameter("offset", "Entries to skip (default 0).", json!(0))
        .query_parameter(
            "status",
            "`active` (default), `retired` or `all`.",
            json!("active"),
        )
        .query_parameter(
            "q",
            "Case-insensitive substring of `name` or `sku`; trimmed, blank = no search, \
                     at most 100 characters. Searches are not cached.",
            json!("submariner"),
        )
        .response(
            200,
            "",
            Some(("CatalogSummaryResponse[]", json!([summary_example()]))),
        )
        .response(
            400,
            "`limit` outside 1–100, `offset` < 0, `status` not active, retired or all, \
                     or `q` over 100 characters.",
            error("Invalid pagination parameters"),
        )
}

/// `POST /catalogs`.
fn create() -> Operation {
    unauthorized(
        guarded(Operation::post("/catalogs"))
            .tag("catalogs")
            .summary("Create a catalog entry")
            .description(&format!(
                "Adds a product, optionally with overlay copy (`longDescription`) and an \
                     image (`imageUrl` + `imageAlt`). Rule breaks → 400; a `sku` already in use \
                     → 409 (unique index), so repeating the same body is rejected rather than \
                     duplicated. Invalidates cached list pages.{TOKEN}"
            ))
            .request_body(
                "CreateCatalogRequest",
                json!({
                    "name": NAME,
                    "description": DESCRIPTION,
                    "priceCents": 950_000,
                    "sku": SKU,
                    "longDescription": LONG,
                    "imageUrl": IMAGE_URL,
                    "imageAlt": IMAGE_ALT,
                }),
            )
            .response(201, "", entry())
            .response(400, RULE, error("priceCents must be at least 0, got -1")),
    )
    .response(
        409,
        "Another catalog entry already has this `sku`.",
        error(&format!("sku already exists: {SKU}")),
    )
}

/// The OpenAPI document: the six catalogs operations, then the two health checks.
#[must_use]
pub fn api() -> Api {
    Api::new("Catalog Service", "1.0")
        .schema::<CatalogResponse>()
        .schema::<CatalogSummaryResponse>()
        .schema::<CreateCatalogRequest>()
        .schema::<ErrorResponse>()
        .schema::<UpdateCatalogRequest>()
        .operation(list())
        .operation(create())
        .operation(not_found(
            by_id(Operation::get("/catalogs/{id}"))
                .summary("Get a catalog entry")
                .description(
                    "Read from Postgres (not cached). Returns retired entries too (orders and \
                     carts keep resolving their SKUs). 404 unknown id; 400 malformed id (tapir \
                     decode failure).",
                )
                .response(200, "", entry()),
        ))
        .operation(update(
            Operation::put("/catalogs/{id}"),
            "Update a catalog entry (replace)",
            "Same as PATCH.",
        ))
        .operation(not_found(unauthorized(
            guarded(by_id(Operation::delete("/catalogs/{id}")))
                .summary("Delete a catalog entry")
                .description(&format!(
                    "Hard delete, for dev cleanup; operators retire instead (PATCH `status: \
                     retired`), so past orders keep resolving the SKU. Repeating returns \
                     404.{TOKEN}"
                ))
                .response(204, "", None),
        )))
        .operation(update(
            Operation::patch("/catalogs/{id}"),
            "Update a catalog entry",
            "Full replace of the mutable fields: name/description/priceCents required, `sku` \
             immutable, omitted optional fields are cleared (`longDescription`, `imageUrl`, \
             `imageAlt`). `status` is the exception: omitted leaves it unchanged. Retire with \
             `status: retired`, restore with `status: active`. Safe to repeat (only \
             `updatedAt` advances). Body validated before lookup: 400, then 404.",
        ))
        .operation(
            Operation::get("/health")
                .tag("health")
                .summary("Liveness check")
                .description("200 while the process is up. Checks no dependencies.")
                .response(200, "", None),
        )
        .operation(
            Operation::get("/health/ready")
                .tag("health")
                .summary("Readiness check")
                .description("200 when Postgres answers a ping, else 503 (Redis is not checked).")
                .response(200, "", None)
                .response(503, "Postgres didn't answer a ping.", None),
        )
}

/// The AsyncAPI document: no channels.
#[must_use]
pub fn asyncapi() -> Value {
    asyncapi::document("Catalog Service", "1.0", &[])
}

/// Swagger UI at `/docs/` (`/docs/docs.yaml`), and the AsyncAPI document and page.
pub fn router() -> Router {
    swagger::router(api().to_yaml()).merge(asyncapi::router_with_page(&asyncapi()))
}
