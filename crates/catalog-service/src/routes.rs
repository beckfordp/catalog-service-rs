// SPDX-License-Identifier: MIT

//! The catalogs routes, as the Scala `CatalogRoutes`: the path, query and body
//! decoded first (tapir's plain-text 400), then, on a write, the operator
//! token (401), then the rules (400 with the JSON reason), then the entry
//! (404) or the sku (409). An unsearched list is cache-aside over
//! [`ListCache`](crate::cache::ListCache), and every successful write
//! invalidates it; a search and a single entry are read from Postgres. A
//! store failure is a 500.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use service_basics::jvm::java_instant;
use service_basics::text_error::TextError;
use uuid::Uuid;

use crate::cache::{Entry, Lookup};
use crate::domain::{
    Catalog, CatalogId, CatalogUpdate, Fields, InvalidCatalog, NewCatalog, Page, Search,
    StatusFilter,
};
use crate::server::AppState;
use crate::store::{Catalogs, StoreError};

/// A catalog entry as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogResponse {
    /// Catalog id (UUID).
    pub id: String,
    /// Product name.
    pub name: String,
    /// Short card tagline.
    pub description: String,
    /// Price in cents.
    pub price_cents: i32,
    /// Stock-keeping unit.
    pub sku: String,
    /// Paragraph for the storefront product overlay, if any.
    pub long_description: Option<String>,
    /// Product image URL (absolute https), if any.
    pub image_url: Option<String>,
    /// Image alt text; present exactly when `imageUrl` is.
    pub image_alt: Option<String>,
    /// `active` (on sale) or `retired` (hidden from the default list, still readable by id).
    pub status: String,
    /// When the entry was created (UTC).
    pub created_at: String,
    /// When the entry last changed (UTC).
    pub updated_at: String,
}

impl From<Catalog> for CatalogResponse {
    fn from(entry: Catalog) -> Self {
        let (image_url, image_alt) = entry.image.map(|i| (i.url, i.alt)).unzip();
        Self {
            id: entry.id.to_string(),
            name: entry.name,
            description: entry.description,
            price_cents: entry.price_cents,
            sku: entry.sku,
            long_description: entry.long_description,
            image_url,
            image_alt,
            status: entry.status.as_str().to_owned(),
            created_at: java_instant(entry.created_at),
            updated_at: java_instant(entry.updated_at),
        }
    }
}

/// A catalog entry as listed: card fields only, no `longDescription` (read it from `GET /catalogs/{id}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSummaryResponse {
    /// Catalog id (UUID).
    pub id: String,
    /// Product name.
    pub name: String,
    /// Short card tagline.
    pub description: String,
    /// Price in cents.
    pub price_cents: i32,
    /// Stock-keeping unit.
    pub sku: String,
    /// Product image URL (absolute https), if any.
    pub image_url: Option<String>,
    /// Image alt text; present exactly when `imageUrl` is.
    pub image_alt: Option<String>,
    /// `active` (on sale) or `retired` (hidden from the default list, still readable by id).
    pub status: String,
    /// When the entry was created (UTC).
    pub created_at: String,
    /// When the entry last changed (UTC).
    pub updated_at: String,
}

impl From<Catalog> for CatalogSummaryResponse {
    fn from(entry: Catalog) -> Self {
        let full = CatalogResponse::from(entry);
        Self {
            id: full.id,
            name: full.name,
            description: full.description,
            price_cents: full.price_cents,
            sku: full.sku,
            image_url: full.image_url,
            image_alt: full.image_alt,
            status: full.status,
            created_at: full.created_at,
            updated_at: full.updated_at,
        }
    }
}

/// A new catalog entry.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCatalogRequest {
    /// Product name.
    pub name: String,
    /// What the product is.
    pub description: String,
    /// Price in cents, at least 0.
    pub price_cents: i32,
    /// Stock-keeping unit.
    pub sku: String,
    /// Paragraph for the storefront product overlay. Optional, uncapped; omitted on update
    /// clears it.
    pub long_description: Option<String>,
    /// Product image: absolute https URL, at most 2048 characters. Requires `imageAlt`;
    /// omitted on update clears it.
    pub image_url: Option<String>,
    /// Image alt text, non-blank, at most 300 characters. Required with `imageUrl`, rejected
    /// without it.
    pub image_alt: Option<String>,
}

impl CreateCatalogRequest {
    fn fields(&self) -> Fields<'_> {
        Fields {
            name: &self.name,
            description: &self.description,
            price_cents: self.price_cents,
            long_description: self.long_description.as_deref(),
            image_url: self.image_url.as_deref(),
            image_alt: self.image_alt.as_deref(),
        }
    }
}

/// Fields to update; `sku` is immutable.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCatalogRequest {
    /// Product name.
    pub name: String,
    /// What the product is.
    pub description: String,
    /// Price in cents, at least 0.
    pub price_cents: i32,
    /// Paragraph for the storefront product overlay. Optional, uncapped; omitted on update
    /// clears it.
    pub long_description: Option<String>,
    /// Product image: absolute https URL, at most 2048 characters. Requires `imageAlt`;
    /// omitted on update clears it.
    pub image_url: Option<String>,
    /// Image alt text, non-blank, at most 300 characters. Required with `imageUrl`, rejected
    /// without it.
    pub image_alt: Option<String>,
    /// `active` or `retired`. Omitted leaves the status unchanged (unlike the other optional
    /// fields), so a copy edit never un-retires a product.
    pub status: Option<String>,
}

impl UpdateCatalogRequest {
    fn fields(&self) -> Fields<'_> {
        Fields {
            name: &self.name,
            description: &self.description,
            price_cents: self.price_cents,
            long_description: self.long_description.as_deref(),
            image_url: self.image_url.as_deref(),
            image_alt: self.image_alt.as_deref(),
        }
    }
}

/// `GET /catalogs`'s query, limit and offset decoded as numbers by [`list`]
/// (tapir's 400 names the parameter that isn't one).
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    /// Maximum entries to return.
    pub limit: Option<String>,
    /// Entries to skip.
    pub offset: Option<String>,
    /// `active` (default), `retired` or `all`.
    pub status: Option<String>,
    /// The admin search term.
    pub q: Option<String>,
}

/// Error body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct ErrorResponse {
    /// Human-readable reason.
    pub error: String,
}

/// Why a route didn't answer its success.
#[derive(Debug)]
pub enum RouteError {
    /// tapir's text 400: what didn't decode (`path parameter id`, `body (…)`).
    Decode(String),
    /// A rule's 400, or 404, with its JSON reason.
    Refused(StatusCode, String),
    /// Postgres failed.
    Store(StoreError),
}

impl From<StoreError> for RouteError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::SkuTaken(_) => Self::Refused(StatusCode::CONFLICT, error.to_string()),
            StoreError::Database(_) => Self::Store(error),
        }
    }
}

impl From<InvalidCatalog> for RouteError {
    fn from(error: InvalidCatalog) -> Self {
        Self::Refused(StatusCode::BAD_REQUEST, error.0)
    }
}

impl IntoResponse for RouteError {
    fn into_response(self) -> Response {
        match self {
            Self::Decode(what) => text(
                StatusCode::BAD_REQUEST,
                format!("Invalid value for: {what}"),
            ),
            Self::Refused(status, error) => (status, Json(ErrorResponse { error })).into_response(),
            Self::Store(_) => text(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error".to_owned(),
            ),
        }
    }
}

fn text(status: StatusCode, message: String) -> Response {
    TextError { status, message }.into_response()
}

fn not_found() -> RouteError {
    RouteError::Refused(StatusCode::NOT_FOUND, "Catalog not found".to_owned())
}

fn catalog_id(raw: &str) -> Result<CatalogId, RouteError> {
    raw.parse()
        .map_err(|_| RouteError::Decode("path parameter id".to_owned()))
}

fn body<T: serde::de::DeserializeOwned>(bytes: &Bytes) -> Result<T, RouteError> {
    serde_json::from_slice(bytes).map_err(|error| RouteError::Decode(format!("body ({error})")))
}

fn query_int(raw: Option<&str>, name: &str) -> Result<Option<i32>, RouteError> {
    raw.map(|raw| {
        raw.parse::<i32>()
            .map_err(|_| RouteError::Decode(format!("query parameter {name}")))
    })
    .transpose()
}

/// Logs a failure the way the Scala routes do, and passes it on.
fn logged<T, S>(state: &AppState<S>, result: Result<T, RouteError>) -> Result<T, RouteError> {
    match &result {
        Err(RouteError::Store(error)) => state
            .logger
            .error(&[("error", &error.to_string())], "Request failed"),
        Err(RouteError::Refused(_, reason)) => {
            state.logger.warn(&[("reason", reason)], "Request refused");
        }
        _ => {}
    }
    result
}

const TOKEN_REFUSED: &str = "Invalid operator token";

/// The operator, when the request carries the token; else the 401, logged
/// (never the token).
fn operator<S>(
    state: &AppState<S>,
    headers: &HeaderMap,
    method: &str,
    path: &str,
    id: Option<CatalogId>,
) -> Result<(), RouteError> {
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if state.auth.operator(authorization).is_some() {
        return Ok(());
    }
    let id = id.map(|id| id.to_string());
    let mut context = vec![("method", method), ("path", path)];
    if let Some(id) = &id {
        context.push(("catalog_id", id));
    }
    state.logger.warn(&context, "Operator token rejected");
    Err(RouteError::Refused(
        StatusCode::UNAUTHORIZED,
        TOKEN_REFUSED.to_owned(),
    ))
}

/// After a successful write: every cached page goes (a failure is logged; the
/// write stands).
async fn invalidate<S>(state: &AppState<S>) {
    if let Err(error) = state.cache.invalidate().await {
        state.logger.warn(
            &[("cache", "invalidate_error"), ("error", &error)],
            "Catalog-list cache invalidation failed - response unaffected",
        );
    }
}

/// `POST /catalogs` (201).
///
/// # Errors
/// An undecodable body (400); no operator token (401); a broken rule (400); a
/// sku in use (409); a store failure (500).
pub async fn create<S: Catalogs>(
    State(state): State<AppState<S>>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<(StatusCode, Json<CatalogResponse>), RouteError> {
    let request: CreateCatalogRequest = body(&bytes)?;
    operator(&state, &headers, "POST", "/catalogs", None)?;
    let result = async {
        let new = NewCatalog::parse(&request.fields(), &request.sku)?;
        Ok(state
            .store
            .create(CatalogId::from(Uuid::new_v4()), &new)
            .await?)
    }
    .await;
    let entry = logged(&state, result)?;
    invalidate(&state).await;
    Ok((StatusCode::CREATED, Json(entry.into())))
}

/// `GET /catalogs/{id}`, from Postgres (retired entries too).
///
/// # Errors
/// A malformed id (400), no such entry (404), a store failure (500).
pub async fn get<S: Catalogs>(
    State(state): State<AppState<S>>,
    Path(raw): Path<String>,
) -> Result<Json<CatalogResponse>, RouteError> {
    let id = catalog_id(&raw)?;
    let result = state
        .store
        .get(id)
        .await
        .map_err(RouteError::from)
        .and_then(|e| e.ok_or_else(not_found));
    Ok(Json(logged(&state, result)?.into()))
}

/// `PATCH` and `PUT /catalogs/{id}`: a full replace, the token and then the
/// body judged before the lookup.
///
/// # Errors
/// A malformed id or body (400); no operator token (401); a broken rule (400);
/// no such entry (404); a store failure (500).
pub async fn update<S: Catalogs>(
    State(state): State<AppState<S>>,
    method: axum::http::Method,
    headers: HeaderMap,
    Path(raw): Path<String>,
    bytes: Bytes,
) -> Result<Json<CatalogResponse>, RouteError> {
    let id = catalog_id(&raw)?;
    let request: UpdateCatalogRequest = body(&bytes)?;
    operator(
        &state,
        &headers,
        method.as_str(),
        "/catalogs/{id}",
        Some(id),
    )?;
    let result = async {
        let update = CatalogUpdate::parse(&request.fields(), request.status.as_deref())?;
        state.store.update(id, &update).await?.ok_or_else(not_found)
    }
    .await;
    let entry = logged(&state, result)?;
    invalidate(&state).await;
    Ok(Json(entry.into()))
}

/// `DELETE /catalogs/{id}` (204): a hard delete.
///
/// # Errors
/// A malformed id (400); no operator token (401); no such entry (404); a store
/// failure (500).
pub async fn delete<S: Catalogs>(
    State(state): State<AppState<S>>,
    headers: HeaderMap,
    Path(raw): Path<String>,
) -> Result<StatusCode, RouteError> {
    let id = catalog_id(&raw)?;
    operator(&state, &headers, "DELETE", "/catalogs/{id}", Some(id))?;
    let result = match state.store.delete(id).await {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err(not_found()),
        Err(error) => Err(error.into()),
    };
    let done = logged(&state, result)?;
    invalidate(&state).await;
    Ok(done)
}

fn refused(reason: &impl ToString) -> RouteError {
    RouteError::Refused(StatusCode::BAD_REQUEST, reason.to_string())
}

/// `GET /catalogs?limit&offset&status&q`: one page and `X-Total-Count`; an
/// unsearched page cache-aside, a search from Postgres.
///
/// # Errors
/// A non-numeric limit or offset (400); then, in order, one out of bounds, a
/// status other than active/retired/all, a `q` over 100 characters (400); a
/// store failure on a miss (500).
pub async fn list<S: Catalogs>(
    State(state): State<AppState<S>>,
    Query(query): Query<ListQuery>,
) -> Result<Response, RouteError> {
    let limit = query_int(query.limit.as_deref(), "limit")?;
    let offset = query_int(query.offset.as_deref(), "offset")?;
    let page = logged(&state, Page::from(limit, offset).map_err(|e| refused(&e)))?;
    let filter = logged(
        &state,
        StatusFilter::from(query.status.as_deref()).map_err(|e| refused(&e)),
    )?;
    let search = match Search::from(query.q.as_deref()) {
        Ok(search) => search,
        Err(error) => {
            let length = query
                .q
                .as_deref()
                .map_or(0, |q| crate::domain::java_length(q.trim()));
            state
                .logger
                .warn(&[("q_length", &length.to_string())], "Invalid search");
            return Err(refused(&error));
        }
    };
    let entry = if let Some(search) = &search {
        state.logger.info(
            &[
                ("cache", "bypass"),
                ("status", filter.as_str()),
                ("q_length", &search.length().to_string()),
            ],
            "Catalog search",
        );
        from_store(&state, filter, Some(search), page).await?
    } else {
        cached_page(&state, filter, page).await?
    };
    let total = HeaderName::from_static("x-total-count");
    Ok(([(total, entry.total.to_string())], Json(entry.catalogs)).into_response())
}

async fn from_store<S: Catalogs>(
    state: &AppState<S>,
    filter: StatusFilter,
    search: Option<&Search>,
    page: Page,
) -> Result<Entry, RouteError> {
    let (entries, total) = logged(
        state,
        state
            .store
            .list(filter, search, page)
            .await
            .map_err(RouteError::from),
    )?;
    Ok(Entry {
        catalogs: entries
            .into_iter()
            .map(CatalogSummaryResponse::from)
            .collect(),
        total,
    })
}

/// The page from the cache, or from Postgres and then cached under the
/// generation read before the query.
async fn cached_page<S: Catalogs>(
    state: &AppState<S>,
    filter: StatusFilter,
    page: Page,
) -> Result<Entry, RouteError> {
    match state.cache.get(filter, page).await {
        Lookup::Hit(entry) => Ok(entry),
        Lookup::Unavailable(error) => {
            state.logger.warn(
                &[("cache", "read_error"), ("error", &error)],
                "Catalog-list cache read failed - serving from Postgres",
            );
            from_store(state, filter, None, page).await
        }
        Lookup::Miss(generation) => {
            let fresh = from_store(state, filter, None, page).await?;
            if let Err(error) = state.cache.set(generation, filter, page, &fresh).await {
                state.logger.warn(
                    &[("cache", "write_error"), ("error", &error)],
                    "Catalog-list cache write failed - response unaffected",
                );
            }
            Ok(fresh)
        }
    }
}
