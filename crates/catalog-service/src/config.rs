// SPDX-License-Identifier: MIT

//! The config contract: the Scala service's environment variables and
//! defaults (its `application.conf`). Pure: an environment map in, a
//! [`Config`] or every problem out; the pieces every service reads the same
//! way are gluon-rs `service-basics` and `telemetry`.

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::time::Duration;

pub use service_basics::config::{ConfigError, PostgresConfig};
use service_basics::config::{port, postgres};
pub use telemetry::config::TracingConfig;
use telemetry::config::tracing_from_env;

/// The HTTP port's variable.
pub const PORT_VARIABLE: &str = "CATALOG_SERVICE_PORT";

/// The metrics port\'s variable (the scrape, `/metrics`).
pub const METRICS_PORT_VARIABLE: &str = "CATALOG_SERVICE_METRICS_PORT";

/// Everything the service reads from its environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `CATALOG_SERVICE_PORT`: the HTTP API.
    pub port: u16,
    /// Where `/metrics` is served (default 9090).
    pub metrics_port: u16,
    /// `CATALOG_SERVICE_NAME`: `service.name` on spans, the logger name.
    pub service_name: String,
    /// `POSTGRES_*`.
    pub postgres: PostgresConfig,
    /// `REDIS_URI`: the list cache (never the source of truth).
    pub redis_uri: String,
    /// `CATALOG_LIST_CACHE_TTL_SECONDS`: how long a cached list page stands.
    pub list_ttl: Duration,
    /// `OPERATOR_TOKEN`: the dev operator token writes need (ADR 0024, ADM-16);
    /// blank refuses every write.
    pub operator_token: String,
    /// `OPERATOR_ID`: the operator a valid token stands for.
    pub operator_id: String,
    /// `OTEL_*`.
    pub tracing: TracingConfig,
}

/// Reads the config from an environment map.
///
/// # Errors
/// [`ConfigError`] listing every invalid variable.
pub fn from_env<S: BuildHasher>(env: &HashMap<String, String, S>) -> Result<Config, ConfigError> {
    let mut problems = Vec::new();
    let text = |name: &str, default: &str| env.get(name).map_or(default, String::as_str).to_owned();
    let http_port = port(env, PORT_VARIABLE, 8080, &mut problems);
    let metrics_port = port(env, METRICS_PORT_VARIABLE, 9090, &mut problems);
    let postgres = postgres(env, "catalog", &mut problems);
    let tracing = tracing_from_env(env, &mut problems);
    let list_ttl = match env
        .get("CATALOG_LIST_CACHE_TTL_SECONDS")
        .map(|raw| raw.parse::<u64>())
    {
        None => 60,
        Some(Ok(seconds)) if seconds > 0 => seconds,
        Some(_) => {
            problems.push(
                "CATALOG_LIST_CACHE_TTL_SECONDS: not a positive whole number of seconds".to_owned(),
            );
            0
        }
    };
    if !problems.is_empty() {
        return Err(ConfigError { problems });
    }
    Ok(Config {
        port: http_port,
        metrics_port,
        service_name: text("CATALOG_SERVICE_NAME", "catalog-service"),
        postgres,
        redis_uri: text("REDIS_URI", "redis://localhost:6379"),
        list_ttl: Duration::from_secs(list_ttl),
        operator_token: text("OPERATOR_TOKEN", "dev-operator-token"),
        operator_id: text("OPERATOR_ID", "dev-operator"),
        tracing,
    })
}
