// SPDX-License-Identifier: MIT

//! The list cache, as the Scala `CatalogListCache` (ADM-12, ADM-15): each
//! unsearched page at `catalog-list:g<gen>:<status>:<limit>:<offset>` as
//! `{"catalogs":[…],"total":N}`, for the list TTL (60 s). `<gen>` is the
//! integer at `catalog-list:gen` (missing = 0), incremented by every write, so
//! a write orphans every cached page. A miss reads the generation before
//! Postgres is queried and caches under it, so a write racing the read can't
//! leave a stale page under the new generation. Either implementation reads
//! the other's entries. Redis is never the source of truth: down or slow, it
//! is unavailable (Postgres answers, nothing is cached); holding what doesn't
//! parse, it is a miss.

use std::sync::Arc;
use std::time::Duration;

use redis_cache::Cache;
use serde::{Deserialize, Serialize};
use telemetry::metrics::{Counter, Metrics};

use crate::domain::{Page, StatusFilter};
use crate::routes::CatalogSummaryResponse;

/// How long a cache call may take before Postgres answers instead.
pub const TIMEOUT: Duration = Duration::from_millis(500);

/// The generation's key.
pub const GENERATION: &str = "catalog-list:gen";

/// The key a page is cached at, under `generation`.
#[must_use]
pub fn key(generation: i64, filter: StatusFilter, page: Page) -> String {
    format!(
        "catalog-list:g{generation}:{}:{}:{}",
        filter.as_str(),
        page.limit,
        page.offset
    )
}

/// A cached page (the Scala `CatalogListCacheEntry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The page's entries, as answered.
    pub catalogs: Vec<CatalogSummaryResponse>,
    /// The true total.
    pub total: i64,
}

/// What a cache read found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// The page, cached.
    Hit(Entry),
    /// Not cached: cache the page under this generation.
    Miss(i64),
    /// Redis failed: answer from Postgres and cache nothing.
    Unavailable(String),
}

/// The pages in Redis.
#[derive(Debug, Clone)]
pub struct ListCache {
    redis: Arc<Cache>,
    ttl: Duration,
    requests: Counter,
}

impl ListCache {
    /// Over `redis`, each page standing for `ttl`; each read counted as
    /// `catalog.cache.requests` by `result` (`hit`, `miss`, `error`; the Scala
    /// `CatalogListCache`, read by gluon's checkout dashboard).
    #[must_use]
    pub fn new(redis: Arc<Cache>, ttl: Duration, metrics: &Metrics) -> Self {
        Self {
            redis,
            ttl,
            requests: metrics.counter("catalog.cache.requests"),
        }
    }

    /// The current generation: missing is 0.
    async fn generation(&self) -> Result<i64, String> {
        match self.redis.get(GENERATION).await {
            Ok(None) => Ok(0),
            Ok(Some(raw)) => raw
                .parse()
                .map_err(|_| format!("{GENERATION} is not an integer: {raw:?}")),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The cached page under the current generation.
    pub async fn get(&self, filter: StatusFilter, page: Page) -> Lookup {
        let lookup = self.lookup(filter, page).await;
        let result = match lookup {
            Lookup::Hit(_) => "hit",
            Lookup::Miss(_) => "miss",
            Lookup::Unavailable(_) => "error",
        };
        self.requests.add(1, &[("result", result)]);
        lookup
    }

    async fn lookup(&self, filter: StatusFilter, page: Page) -> Lookup {
        let generation = match self.generation().await {
            Ok(generation) => generation,
            Err(error) => return Lookup::Unavailable(error),
        };
        match self.redis.get(&key(generation, filter, page)).await {
            Ok(Some(cached)) => {
                serde_json::from_str(&cached).map_or(Lookup::Miss(generation), Lookup::Hit)
            }
            Ok(None) => Lookup::Miss(generation),
            Err(error) => Lookup::Unavailable(error.to_string()),
        }
    }

    /// Caches `entry` for `page` under `generation` (the one its miss read).
    ///
    /// # Errors
    /// The cache's (the caller logs it; the answer is unaffected).
    pub async fn set(
        &self,
        generation: i64,
        filter: StatusFilter,
        page: Page,
        entry: &Entry,
    ) -> Result<(), String> {
        let json = serde_json::to_string(entry).map_err(|error| error.to_string())?;
        self.redis
            .set(&key(generation, filter, page), &json, self.ttl)
            .await
            .map_err(|error| error.to_string())
    }

    /// Orphans every cached page: increments the generation.
    ///
    /// # Errors
    /// The cache's (the caller logs it; the write stands).
    pub async fn invalidate(&self) -> Result<(), String> {
        self.redis
            .query::<i64>(redis::cmd("INCR").arg(GENERATION))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}
