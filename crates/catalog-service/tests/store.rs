// SPDX-License-Identifier: MIT

//! `catalog` in a throwaway Postgres, migrated as the service migrates it,
//! with the Scala `CatalogStore`'s SQL.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::time::Duration;

use catalog_service::domain::{
    CatalogId, CatalogStatus, CatalogUpdate, Fields, Image, NewCatalog, Page, Search, StatusFilter,
};
use catalog_service::store::Catalogs;
use catalog_service::store::StoreError;
use support::Postgres;
use uuid::Uuid;

fn id(n: u128) -> CatalogId {
    Uuid::from_u128(n).into()
}

fn fields(name: &str) -> Fields<'_> {
    Fields {
        name,
        description: "a description",
        price_cents: 1299,
        ..Fields::default()
    }
}

fn new(name: &str, sku: &str) -> NewCatalog {
    NewCatalog::parse(&fields(name), sku).unwrap()
}

fn page() -> Page {
    Page::from(None, None).unwrap()
}

fn update(name: &str, status: Option<&str>) -> CatalogUpdate {
    CatalogUpdate::parse(
        &Fields {
            description: "",
            price_cents: 0,
            ..fields(name)
        },
        status,
    )
    .unwrap()
}

#[tokio::test]
async fn an_entry_is_created_read_updated_and_deleted() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    let created = store.create(id(1), &new("Mug", "SKU-1")).await.unwrap();
    assert_eq!(
        (
            created.name.as_str(),
            created.sku.as_str(),
            created.price_cents
        ),
        ("Mug", "SKU-1", 1299)
    );
    assert_eq!(
        created.created_at, created.updated_at,
        "Postgres stamps both"
    );
    assert_eq!(store.get(id(1)).await.unwrap(), Some(created.clone()));
    let details = update("Mug v2", None);
    let updated = store.update(id(1), &details).await.unwrap().unwrap();
    assert_eq!(
        (
            updated.name.as_str(),
            updated.description.as_str(),
            updated.price_cents
        ),
        ("Mug v2", "", 0)
    );
    assert_eq!(
        (updated.sku.as_str(), updated.created_at),
        ("SKU-1", created.created_at)
    );
    assert!(updated.updated_at > created.updated_at);
    assert_eq!(store.update(id(2), &details).await.unwrap(), None);
    assert!(store.delete(id(1)).await.unwrap());
    assert!(!store.delete(id(1)).await.unwrap());
    assert_eq!(store.get(id(1)).await.unwrap(), None);
}

#[tokio::test]
async fn the_list_is_newest_first_with_the_total_even_past_the_end() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    assert_eq!(
        store
            .list(StatusFilter::Active, None, page())
            .await
            .unwrap(),
        (Vec::new(), 0)
    );
    for n in 1..=3 {
        store
            .create(id(n), &new(&format!("Entry {n}"), &format!("SKU-{n}")))
            .await
            .unwrap();
    }
    let (all, total) = store
        .list(StatusFilter::Active, None, page())
        .await
        .unwrap();
    assert_eq!(total, 3);
    assert_eq!(
        all.iter().map(|e| e.id).collect::<Vec<_>>(),
        [id(3), id(2), id(1)]
    );
    let (second, total) = store
        .list(
            StatusFilter::Active,
            None,
            Page::from(Some(1), Some(1)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        (second.iter().map(|e| e.id).collect::<Vec<_>>(), total),
        (vec![id(2)], 3)
    );
    let (past, total) = store
        .list(
            StatusFilter::Active,
            None,
            Page::from(Some(5), Some(10)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!((past.len(), total), (0, 3));
}

#[tokio::test]
async fn copy_and_an_image_are_stored_and_an_update_replaces_them() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    let image = Some("https://images.example.com/a.jpg");
    let rich = NewCatalog::parse(
        &Fields {
            long_description: Some("Long\n\ncopy"),
            image_url: image,
            image_alt: Some("A mug"),
            ..fields("Mug")
        },
        "SKU-1",
    )
    .unwrap();
    let created = store.create(id(1), &rich).await.unwrap();
    assert_eq!(created.long_description.as_deref(), Some("Long\n\ncopy"));
    assert_eq!(
        created.image,
        Some(Image {
            url: "https://images.example.com/a.jpg".to_owned(),
            alt: "A mug".to_owned()
        })
    );
    assert_eq!(created.status, CatalogStatus::Active);
    let plain = store
        .update(id(1), &update("Mug", None))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((plain.long_description, plain.image), (None, None));
}

#[tokio::test]
async fn a_used_sku_is_taken_and_nothing_is_stored() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    store.create(id(1), &new("Mug", "SKU-1")).await.unwrap();
    let taken = store.create(id(2), &new("Again", "SKU-1")).await;
    assert!(
        matches!(&taken, Err(StoreError::SkuTaken(sku)) if sku == "SKU-1"),
        "{taken:?}"
    );
    assert_eq!(store.get(id(2)).await.unwrap(), None);
}

#[tokio::test]
async fn the_status_is_kept_unless_given_and_filters_the_list() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    store.create(id(1), &new("Live", "SKU-1")).await.unwrap();
    store.create(id(2), &new("Gone", "SKU-2")).await.unwrap();
    let retired = store
        .update(id(2), &update("Gone", Some("retired")))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retired.status, CatalogStatus::Retired);
    let kept = store
        .update(id(2), &update("Gone still", None))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, CatalogStatus::Retired, "omitted keeps it");
    let ids = |list: (Vec<catalog_service::domain::Catalog>, i64)| {
        (list.0.iter().map(|e| e.id).collect::<Vec<_>>(), list.1)
    };
    for (filter, want) in [
        (StatusFilter::Active, (vec![id(1)], 1)),
        (StatusFilter::Retired, (vec![id(2)], 1)),
        (StatusFilter::All, (vec![id(2), id(1)], 2)),
    ] {
        assert_eq!(
            ids(store.list(filter, None, page()).await.unwrap()),
            want,
            "{filter:?}"
        );
    }
    let past = Page::from(Some(5), Some(10)).unwrap();
    assert_eq!(
        ids(store.list(StatusFilter::Retired, None, past).await.unwrap()),
        (vec![], 1),
        "the total alone follows the filter"
    );
}

#[tokio::test]
async fn a_search_matches_name_or_sku_in_any_case_and_wildcards_are_literal() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    store
        .create(id(1), &new("Steel Watch", "W-1"))
        .await
        .unwrap();
    store.create(id(2), &new("Mug", "STEEL-2")).await.unwrap();
    store
        .create(id(3), &new("100%_off\\x", "P-3"))
        .await
        .unwrap();
    store.create(id(4), &new("100 off x", "P-4")).await.unwrap();
    let found = |term: &str| {
        let search = Search::from(Some(term)).unwrap().unwrap();
        let store = store.clone();
        async move {
            let (entries, total) = store
                .list(StatusFilter::All, Some(&search), page())
                .await
                .unwrap();
            (entries.iter().map(|e| e.id).collect::<Vec<_>>(), total)
        }
    };
    assert_eq!(found("steel").await, (vec![id(2), id(1)], 2));
    assert_eq!(found("%_off").await, (vec![id(3)], 1));
    assert_eq!(found("\\x").await, (vec![id(3)], 1));
    assert_eq!(found("nothing").await, (vec![], 0));
}

#[tokio::test]
async fn the_ping_follows_postgres() {
    let postgres = Postgres::start();
    let store = support::store(&postgres).await;
    assert!(store.ping(Duration::from_secs(2)).await);
    postgres.stop();
    assert!(!store.ping(Duration::from_secs(2)).await);
    assert!(store.get(id(1)).await.is_err());
}
