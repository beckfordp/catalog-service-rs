// SPDX-License-Identifier: MIT

//! The pure core, as the Scala `CatalogRules` and `Page`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use catalog_service::domain::{
    CatalogDetails, CatalogId, CatalogStatus, CatalogUpdate, Fields, Image, InvalidCatalog,
    InvalidPagination, InvalidSearch, InvalidStatusFilter, NewCatalog, OperatorAuth, Page, Search,
    StatusFilter,
};

fn reason(error: &InvalidCatalog) -> String {
    error.to_string()
}

fn fields(name: &str, price_cents: i32) -> Fields<'_> {
    Fields {
        name,
        description: "d",
        price_cents,
        ..Fields::default()
    }
}

fn parse(name: &str, price_cents: i32, sku: &str) -> Result<NewCatalog, InvalidCatalog> {
    NewCatalog::parse(&fields(name, price_cents), sku)
}

#[test]
fn an_entry_needs_a_name_a_price_of_at_least_0_and_a_sku() {
    let ok = parse("Mug", 0, "SKU-1").unwrap();
    assert_eq!(
        (
            ok.details.name.as_str(),
            ok.details.price_cents,
            ok.sku.as_str()
        ),
        ("Mug", 0, "SKU-1")
    );
    assert_eq!(
        reason(&parse(" \t", 1, "S").unwrap_err()),
        "name must not be blank"
    );
    assert_eq!(
        reason(&parse("n", -1, "S").unwrap_err()),
        "priceCents must be at least 0, got -1"
    );
    assert_eq!(
        reason(&parse("n", 1, "  ").unwrap_err()),
        "sku must not be blank"
    );
    assert_eq!(
        reason(&parse("", -5, "").unwrap_err()),
        "name must not be blank",
        "name first"
    );
    assert!(CatalogDetails::parse(&fields("n", 5)).is_ok());
}

#[test]
fn a_page_is_limit_1_to_100_and_offset_at_least_0() {
    assert_eq!(
        Page::from(None, None),
        Ok(Page {
            limit: 20,
            offset: 0
        })
    );
    assert_eq!(
        Page::from(Some(100), Some(7)),
        Ok(Page {
            limit: 100,
            offset: 7
        })
    );
    for (limit, offset) in [(Some(0), None), (Some(101), None), (None, Some(-1))] {
        assert_eq!(Page::from(limit, offset), Err(InvalidPagination));
    }
    assert_eq!(
        InvalidPagination.to_string(),
        "Invalid pagination parameters"
    );
}

#[test]
fn an_id_is_a_uuid() {
    let id: CatalogId = "CC3349FB-88E9-497D-A1B4-0982031A9162".parse().unwrap();
    assert_eq!(id.to_string(), "cc3349fb-88e9-497d-a1b4-0982031a9162");
    assert!("nope".parse::<CatalogId>().is_err());
}

fn image(url: Option<&str>, alt: Option<&str>) -> Result<Option<Image>, String> {
    Image::parse(url, alt).map_err(|error| error.to_string())
}

#[test]
fn an_image_is_an_absolute_https_url_and_its_alt_in_scalas_order() {
    let url = "https://images.example.com/a.jpg";
    assert_eq!(image(None, None), Ok(None));
    assert_eq!(
        image(Some(url), Some("A mug")),
        Ok(Some(Image {
            url: url.to_owned(),
            alt: "A mug".to_owned()
        }))
    );
    assert!(
        image(Some("HTTPS://h:8443/p?q#f"), Some("x"))
            .unwrap()
            .is_some()
    );
    let long = format!("https://h/{}", "a".repeat(2039));
    for (url, alt, want) in [
        (None, Some("x"), "imageAlt requires imageUrl".to_owned()),
        (
            Some(long.as_str()),
            None,
            "imageUrl must be at most 2048 characters, got 2049".to_owned(),
        ),
        (
            Some("http://h/a.jpg"),
            Some("x"),
            "imageUrl must be an absolute https URL".to_owned(),
        ),
        (
            Some("/a.jpg"),
            Some("x"),
            "imageUrl must be an absolute https URL".to_owned(),
        ),
        (
            Some("https:///a.jpg"),
            Some("x"),
            "imageUrl must be an absolute https URL".to_owned(),
        ),
        (
            Some("https://h/a b.jpg"),
            Some("x"),
            "imageUrl must be an absolute https URL".to_owned(),
        ),
        (
            Some(url),
            None,
            "imageAlt must not be blank when imageUrl is set".to_owned(),
        ),
        (
            Some(url),
            Some("  "),
            "imageAlt must not be blank when imageUrl is set".to_owned(),
        ),
        (
            Some(url),
            Some(&"a".repeat(301)),
            "imageAlt must be at most 300 characters, got 301".to_owned(),
        ),
    ] {
        assert_eq!(image(url, alt), Err(want.clone()), "{want}");
    }
    assert!(image(Some(url), Some(&"a".repeat(300))).is_ok());
    let fields = Fields {
        image_alt: Some("x"),
        ..fields("", 1)
    };
    assert_eq!(
        reason(&CatalogDetails::parse(&fields).unwrap_err()),
        "name must not be blank",
        "the name before the image"
    );
}

#[test]
fn an_update_keeps_the_status_unless_given_and_judges_it_after_the_details() {
    let keep = CatalogUpdate::parse(&fields("n", 1), None).unwrap();
    assert_eq!(keep.status, None);
    let retire = CatalogUpdate::parse(&fields("n", 1), Some("retired")).unwrap();
    assert_eq!(retire.status, Some(CatalogStatus::Retired));
    assert_eq!(
        reason(&CatalogUpdate::parse(&fields("n", 1), Some("gone")).unwrap_err()),
        "status must be one of active, retired"
    );
    assert_eq!(
        reason(&CatalogUpdate::parse(&fields("", 1), Some("gone")).unwrap_err()),
        "name must not be blank"
    );
}

#[test]
fn the_list_filter_defaults_to_active() {
    assert_eq!(StatusFilter::from(None), Ok(StatusFilter::Active));
    assert_eq!(StatusFilter::from(Some("all")), Ok(StatusFilter::All));
    assert_eq!(StatusFilter::All.status(), None);
    assert_eq!(
        StatusFilter::from(Some("retired")).unwrap().as_str(),
        "retired"
    );
    assert_eq!(StatusFilter::from(Some("Active")), Err(InvalidStatusFilter));
    assert_eq!(
        InvalidStatusFilter.to_string(),
        "status must be one of active, retired, all"
    );
}

#[test]
fn a_search_is_trimmed_at_most_100_characters_and_escaped() {
    assert_eq!(Search::from(None), Ok(None));
    assert_eq!(Search::from(Some("   ")), Ok(None));
    let search = Search::from(Some("  50%_a\\b ")).unwrap().unwrap();
    assert_eq!(search.like_pattern(), "%50\\%\\_a\\\\b%");
    assert_eq!(search.length(), 7);
    assert!(Search::from(Some(&"é".repeat(100))).unwrap().is_some());
    assert_eq!(Search::from(Some(&"a".repeat(101))), Err(InvalidSearch));
    assert_eq!(
        InvalidSearch.to_string(),
        "q must be at most 100 characters"
    );
    assert!(search.matches("x 50%_A\\B", "s"));
    assert!(!search.matches("50 a b", "s"));
}

#[test]
fn the_operator_token_is_a_bearer_compared_exactly() {
    let auth = OperatorAuth::new(" t0k3n ", " ops ");
    assert_eq!(auth.operator(Some("Bearer t0k3n")), Some("ops"));
    assert_eq!(auth.operator(Some("bEaReR  t0k3n ")), Some("ops"));
    for refused in [
        None,
        Some("Bearer"),
        Some("Bearer "),
        Some("Bearer t0k3"),
        Some("Basic t0k3n"),
        Some("t0k3n"),
    ] {
        assert_eq!(auth.operator(refused), None, "{refused:?}");
    }
    assert_eq!(
        OperatorAuth::new("  ", "ops").operator(Some("Bearer  ")),
        None
    );
}
