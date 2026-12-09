// SPDX-License-Identifier: MIT

//! The `catalog` table, with the Scala `CatalogStore`'s SQL: Postgres stamps
//! `created_at`/`updated_at`; a sku already used is [`StoreError::SkuTaken`]
//! (the unique index `catalog_sku_key`); a page and its total come from one
//! query (`count(*) OVER()`), the total alone when the page is empty, filtered
//! by status and an optional search. Handlers reach it through [`Catalogs`],
//! so they are testable over a store in memory.

use std::future::Future;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::pool::PoolConnection;
use telemetry::metrics::{DbMetrics, Held, Metrics};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::domain::{
    Catalog, CatalogId, CatalogStatus, CatalogUpdate, Image, NewCatalog, Page, Search, StatusFilter,
};

/// Why a store call failed.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Another entry has this sku (409).
    #[error("sku already exists: {0}")]
    SkuTaken(String),
    /// The database refused or failed.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// The unique index on `sku` (Scala V3).
const SKU_KEY: &str = "catalog_sku_key";

/// What the service needs from `catalog`.
pub trait Catalogs: Clone + Send + Sync + 'static {
    /// Stores `entry` as `id`, active; [`StoreError::SkuTaken`] when its sku is used.
    fn create(
        &self,
        id: CatalogId,
        entry: &NewCatalog,
    ) -> impl Future<Output = Result<Catalog, StoreError>> + Send;

    /// The entry, if there is one.
    fn get(
        &self,
        id: CatalogId,
    ) -> impl Future<Output = Result<Option<Catalog>, StoreError>> + Send;

    /// Replaces the details (and the status, when given); the entry, if there is one.
    fn update(
        &self,
        id: CatalogId,
        update: &CatalogUpdate,
    ) -> impl Future<Output = Result<Option<Catalog>, StoreError>> + Send;

    /// Deletes the entry; whether there was one.
    fn delete(&self, id: CatalogId) -> impl Future<Output = Result<bool, StoreError>> + Send;

    /// One page of the entries `filter` and `search` keep, newest first (ties
    /// by id), and their total.
    fn list(
        &self,
        filter: StatusFilter,
        search: Option<&Search>,
        page: Page,
    ) -> impl Future<Output = Result<(Vec<Catalog>, i64), StoreError>> + Send;

    /// True when the database answers within `within` (readiness).
    fn ping(&self, within: Duration) -> impl Future<Output = bool> + Send;
}

/// `catalog` in Postgres.
#[derive(Debug, Clone)]
pub struct PgCatalogs {
    pool: PgPool,
    db: DbMetrics,
}

impl PgCatalogs {
    /// Over `pool`, migrated.
    #[must_use]
    pub fn new(pool: PgPool, metrics: &Metrics) -> Self {
        Self {
            pool,
            db: DbMetrics::new(metrics, "postgresql", "catalog"),
        }
    }

    /// A pooled connection, metered (`db.client.connection.*`, pool `catalog`).
    async fn connection(&self) -> Result<Held<PoolConnection<sqlx::Postgres>>, sqlx::Error> {
        self.db.acquire(self.pool.acquire()).await
    }
}

/// A row as selected ([`COLUMNS`]).
#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    description: String,
    price_cents: i32,
    sku: String,
    long_description: Option<String>,
    image_url: Option<String>,
    image_alt: Option<String>,
    status: String,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

/// A row and the page's total (`count(*) OVER()`).
#[derive(sqlx::FromRow)]
struct PageRow {
    #[sqlx(flatten)]
    row: Row,
    total_count: i64,
}

fn entry(row: Row) -> Result<Catalog, StoreError> {
    let status = CatalogStatus::parse(&row.status).ok_or_else(|| {
        StoreError::Database(sqlx::Error::Decode(
            format!("catalog.status {:?}", row.status).into(),
        ))
    })?;
    let image = match (row.image_url, row.image_alt) {
        (Some(url), Some(alt)) => Some(Image { url, alt }),
        _ => None,
    };
    Ok(Catalog {
        id: row.id.into(),
        name: row.name,
        description: row.description,
        price_cents: row.price_cents,
        sku: row.sku,
        long_description: row.long_description,
        image,
        status,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// A violation of the unique sku index, as [`StoreError::SkuTaken`].
fn sku_taken(error: sqlx::Error, sku: &str) -> StoreError {
    match &error {
        sqlx::Error::Database(db) if db.constraint() == Some(SKU_KEY) => {
            StoreError::SkuTaken(sku.to_owned())
        }
        _ => StoreError::Database(error),
    }
}

const COLUMNS: &str = "id, name, description, price_cents, sku, long_description, image_url, \
                       image_alt, status, created_at, updated_at";

/// The list's filter: `$1` the status (null for all), `$2` the `ILIKE`
/// pattern (null for no search).
const FILTER: &str =
    "($1::text IS NULL OR status = $1) AND ($2::text IS NULL OR name ILIKE $2 OR sku ILIKE $2)";

impl Catalogs for PgCatalogs {
    async fn create(&self, id: CatalogId, new: &NewCatalog) -> Result<Catalog, StoreError> {
        let details = &new.details;
        let image = details.image.as_ref();
        let sql = format!(
            r#"INSERT INTO "catalog"
                 (id, name, description, price_cents, sku, long_description, image_url, image_alt)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {COLUMNS}"#
        );
        let query = sqlx::query_as(&sql)
            .bind(id.uuid())
            .bind(&details.name)
            .bind(&details.description)
            .bind(details.price_cents)
            .bind(&new.sku)
            .bind(details.long_description.as_deref())
            .bind(image.map(|i| i.url.as_str()))
            .bind(image.map(|i| i.alt.as_str()));
        let mut connection = self.connection().await?;
        let row: Row = self
            .db
            .timed("insert", error_type, query.fetch_one(&mut **connection))
            .await
            .map_err(|error| sku_taken(error, &new.sku))?;
        entry(row)
    }

    async fn get(&self, id: CatalogId) -> Result<Option<Catalog>, StoreError> {
        let sql = format!(r#"SELECT {COLUMNS} FROM "catalog" WHERE id = $1"#);
        let query = sqlx::query_as(&sql).bind(id.uuid());
        let mut connection = self.connection().await?;
        let row: Option<Row> = self
            .db
            .timed(
                "select",
                error_type,
                query.fetch_optional(&mut **connection),
            )
            .await?;
        row.map(entry).transpose()
    }

    async fn update(
        &self,
        id: CatalogId,
        update: &CatalogUpdate,
    ) -> Result<Option<Catalog>, StoreError> {
        let details = &update.details;
        let image = details.image.as_ref();
        let sql = format!(
            r#"UPDATE "catalog" SET name = $1, description = $2, price_cents = $3,
                 long_description = $4, image_url = $5, image_alt = $6,
                 status = COALESCE($7, status), updated_at = now()
               WHERE id = $8 RETURNING {COLUMNS}"#
        );
        let query = sqlx::query_as(&sql)
            .bind(&details.name)
            .bind(&details.description)
            .bind(details.price_cents)
            .bind(details.long_description.as_deref())
            .bind(image.map(|i| i.url.as_str()))
            .bind(image.map(|i| i.alt.as_str()))
            .bind(update.status.map(CatalogStatus::as_str))
            .bind(id.uuid());
        let mut connection = self.connection().await?;
        let row: Option<Row> = self
            .db
            .timed(
                "update",
                error_type,
                query.fetch_optional(&mut **connection),
            )
            .await?;
        row.map(entry).transpose()
    }

    async fn delete(&self, id: CatalogId) -> Result<bool, StoreError> {
        let query = sqlx::query(r#"DELETE FROM "catalog" WHERE id = $1"#).bind(id.uuid());
        let mut connection = self.connection().await?;
        let done = self
            .db
            .timed("delete", error_type, query.execute(&mut **connection))
            .await?;
        Ok(done.rows_affected() > 0)
    }

    async fn list(
        &self,
        filter: StatusFilter,
        search: Option<&Search>,
        page: Page,
    ) -> Result<(Vec<Catalog>, i64), StoreError> {
        let status = filter.status().map(CatalogStatus::as_str);
        let pattern = search.map(Search::like_pattern);
        let sql = format!(
            r#"SELECT {COLUMNS}, count(*) OVER() AS total_count FROM "catalog" WHERE {FILTER}
                   ORDER BY created_at DESC, id DESC LIMIT $3 OFFSET $4"#
        );
        let query = sqlx::query_as(&sql)
            .bind(status)
            .bind(pattern.as_deref())
            .bind(page.limit)
            .bind(page.offset);
        let mut connection = self.connection().await?;
        let rows: Vec<PageRow> = self
            .db
            .timed("list", error_type, query.fetch_all(&mut **connection))
            .await?;
        let Some(total) = rows.first().map(|row| row.total_count) else {
            let sql = format!(r#"SELECT count(*) FROM "catalog" WHERE {FILTER}"#);
            let query = sqlx::query_as(&sql).bind(status).bind(pattern.as_deref());
            let (total,): (i64,) = self
                .db
                .timed("count", error_type, query.fetch_one(&mut **connection))
                .await?;
            return Ok((Vec::new(), total));
        };
        let entries = rows
            .into_iter()
            .map(|row| entry(row.row))
            .collect::<Result<_, _>>()?;
        Ok((entries, total))
    }

    async fn ping(&self, within: Duration) -> bool {
        self.db
            .timed("ping", |_| "unavailable", async {
                service_basics::postgres::ping(&self.pool, within).await
            })
            .await
            .is_ok()
    }
}

/// A failed query's `error.type`: what the database refused, else the driver's
/// kind (the Scala stores record the exception class).
fn error_type(error: &sqlx::Error) -> &'static str {
    match error {
        sqlx::Error::Database(_) => "database",
        sqlx::Error::PoolTimedOut => "pool_timed_out",
        sqlx::Error::Io(_) => "io",
        _ => "driver",
    }
}
