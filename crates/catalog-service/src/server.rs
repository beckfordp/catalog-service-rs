// SPDX-License-Identifier: MIT

//! The HTTP server: routes, binding and graceful shutdown. The health routes,
//! tapir's plain-text errors and the HTTP edge (CORS, the Allow-less 405) are
//! gluon-rs `service-basics`.

use std::future::Future;
use std::io;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use service_basics::cors::{CorsPolicy, Unrouted};
use service_basics::edge::edge;
use service_basics::health::{self, Readiness};
use service_basics::text_error::{self, TextError, method_not_allowed};
use telemetry::logging::Logger;
use telemetry::metrics::Metrics;
use telemetry::serve::observed;
use telemetry::tracing::SdkTracer;

use crate::cache::ListCache;
use crate::domain::OperatorAuth;
use crate::store::Catalogs;
use crate::{docs, routes};

/// How long readiness waits for Postgres to answer.
const READY_PING: Duration = Duration::from_secs(2);

/// What the handlers share.
#[derive(Clone)]
pub struct AppState<S> {
    /// The `catalog` table.
    pub store: S,
    /// The list pages in Redis.
    pub cache: ListCache,
    /// The service's JSON log.
    pub logger: Logger,
    /// The dev operator token writes need.
    pub auth: OperatorAuth,
    /// The service's instruments (served on the metrics port).
    pub metrics: Metrics,
    /// Spans each request (so its log lines carry `trace_id` and `span_id`).
    pub tracer: SdkTracer,
}

/// Ready when Postgres answers a ping within 2 s; Redis is not checked.
impl<S: Catalogs> Readiness for AppState<S> {
    async fn ready(&self) -> bool {
        self.store.ping(READY_PING).await
    }
}

/// The service: its routes behind the Scala services' edge, CORS outermost,
/// allowing `Authorization` (the operator token, ADM-16) and exposing
/// `X-Total-Count` (`Cors.scala`).
pub fn app<S: Catalogs>(state: AppState<S>) -> Router {
    let (tracer, metrics) = (state.tracer.clone(), state.metrics.clone());
    edge(
        observed(routes(state), tracer, &metrics),
        CorsPolicy::exposing("X-Total-Count").allowing(&["Content-Type", "Authorization"]),
    )
}

/// The catalogs routes, health and the docs; tapir's 405 for a known path with
/// another method and 404 for any other.
pub fn routes<S: Catalogs>(state: AppState<S>) -> Router {
    health::routes()
        .route(
            "/catalogs",
            get(routes::list::<S>).post(routes::create::<S>),
        )
        .route(
            "/catalogs/{id}",
            get(routes::get::<S>)
                .patch(routes::update::<S>)
                .put(routes::update::<S>)
                .delete(routes::delete::<S>),
        )
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(not_found)
        .with_state(state)
        .merge(docs::router())
}

/// 404 for any unknown path, marked [`Unrouted`] for CORS.
async fn not_found() -> (Unrouted, TextError) {
    (Unrouted, text_error::not_found().await)
}

/// Serves the API on `0.0.0.0:<port>` and the scrape on
/// `0.0.0.0:<metrics_port>` until `shutdown` completes.
///
/// # Errors
/// When a port can't be bound or serving fails.
pub async fn run<S: Catalogs>(
    port: u16,
    metrics_port: u16,
    state: AppState<S>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let metrics = state.metrics.clone();
    telemetry::serve::run(app(state), port, metrics, metrics_port, shutdown).await
}
