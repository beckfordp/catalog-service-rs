// SPDX-License-Identifier: MIT

//! The pure core, as the Scala domain (`CatalogId`, `CatalogRules`, `Image`,
//! `CatalogStatus`, `CatalogSearch`, `Page`) and `OperatorAuth`: values parsed
//! at the edge, so the rest of the service holds only valid ones.

use std::fmt;
use std::str::FromStr;

use time::OffsetDateTime;
use uuid::Uuid;

/// A catalogue entry's id: a UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CatalogId(Uuid);

impl CatalogId {
    /// The UUID.
    #[must_use]
    pub fn uuid(self) -> Uuid {
        self.0
    }
}

impl From<Uuid> for CatalogId {
    fn from(id: Uuid) -> Self {
        Self(id)
    }
}

impl FromStr for CatalogId {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, uuid::Error> {
        Uuid::parse_str(text).map(Self)
    }
}

impl fmt::Display for CatalogId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A product picture: an absolute https URL and its alt text, always together
/// (the table's `catalog_image_url_alt_paired`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Absolute https URL with a host, at most 2048 characters.
    pub url: String,
    /// Non-blank, at most 300 characters.
    pub alt: String,
}

/// Whether an entry is on sale (ADM-15): retired entries drop out of the
/// default list but still read by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CatalogStatus {
    /// On sale (every new entry).
    Active,
    /// Withdrawn; kept so orders and carts keep resolving its SKU.
    Retired,
}

impl CatalogStatus {
    /// Its wire and column value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Retired => "retired",
        }
    }

    /// The status `text` names, if any.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "active" => Some(Self::Active),
            "retired" => Some(Self::Retired),
            _ => None,
        }
    }
}

/// A catalogue entry, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    /// Its id.
    pub id: CatalogId,
    /// Display name.
    pub name: String,
    /// Description (may be empty).
    pub description: String,
    /// Price in cents, at least 0.
    pub price_cents: i32,
    /// Stock-keeping unit (unique).
    pub sku: String,
    /// The storefront overlay's copy, if any.
    pub long_description: Option<String>,
    /// The picture, if any.
    pub image: Option<Image>,
    /// Active or retired.
    pub status: CatalogStatus,
    /// When it was created (Postgres `now()`).
    pub created_at: OffsetDateTime,
    /// When it last changed.
    pub updated_at: OffsetDateTime,
}

/// Why an entry was refused; the reason is the error body's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidCatalog(pub String);

impl InvalidCatalog {
    fn of(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

/// The fields a create or update body carries, as sent.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fields<'a> {
    /// `name`.
    pub name: &'a str,
    /// `description`.
    pub description: &'a str,
    /// `priceCents`.
    pub price_cents: i32,
    /// `longDescription`.
    pub long_description: Option<&'a str>,
    /// `imageUrl`.
    pub image_url: Option<&'a str>,
    /// `imageAlt`.
    pub image_alt: Option<&'a str>,
}

/// The details a create or update sets: every mutable field (an update is a
/// full replace).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDetails {
    /// Non-blank.
    pub name: String,
    /// Any text.
    pub description: String,
    /// At least 0.
    pub price_cents: i32,
    /// Any text, uncapped.
    pub long_description: Option<String>,
    /// A valid pair, or none.
    pub image: Option<Image>,
}

/// A new entry: its details and a non-blank sku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCatalog {
    /// Name, description, price, copy, image.
    pub details: CatalogDetails,
    /// Non-blank.
    pub sku: String,
}

/// An update: the details, and the status when one was given (omitted keeps it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogUpdate {
    /// Every mutable field but the status.
    pub details: CatalogDetails,
    /// The new status, if any.
    pub status: Option<CatalogStatus>,
}

/// Java's `String.isBlank`: empty or only whitespace.
fn blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// Java's `String.length`: UTF-16 code units.
#[must_use]
pub fn java_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The longest `imageUrl`.
pub const MAX_IMAGE_URL: usize = 2048;
/// The longest `imageAlt`.
pub const MAX_IMAGE_ALT: usize = 300;

/// `java.net.URI`'s view of an absolute https URL with a host: scheme `https`
/// (any case), then `//` and a non-empty host, and nothing a URI can't hold.
fn absolute_https(url: &str) -> bool {
    const SCHEME: &str = "https://";
    if url.len() < SCHEME.len()
        || !url.is_char_boundary(SCHEME.len())
        || !url[..SCHEME.len()].eq_ignore_ascii_case(SCHEME)
    {
        return false;
    }
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "<>\"{}|\\^`".contains(c))
    {
        return false;
    }
    let rest = &url[SCHEME.len()..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let host = if host_port.starts_with('[') {
        host_port
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    !host.is_empty()
}

impl Image {
    /// The picture `url`/`alt` describe: both absent is none; alt alone, a URL
    /// over 2048 characters or not absolute https, then a blank or over-long
    /// alt are refused, in that order.
    ///
    /// # Errors
    /// [`InvalidCatalog`] with the Scala service's reason.
    pub fn parse(url: Option<&str>, alt: Option<&str>) -> Result<Option<Self>, InvalidCatalog> {
        let Some(url) = url else {
            return match alt {
                None => Ok(None),
                Some(_) => Err(InvalidCatalog::of("imageAlt requires imageUrl")),
            };
        };
        let url_length = java_length(url);
        if url_length > MAX_IMAGE_URL {
            return Err(InvalidCatalog(format!(
                "imageUrl must be at most {MAX_IMAGE_URL} characters, got {url_length}"
            )));
        }
        if !absolute_https(url) {
            return Err(InvalidCatalog::of("imageUrl must be an absolute https URL"));
        }
        let Some(alt) = alt.filter(|alt| !blank(alt)) else {
            return Err(InvalidCatalog::of(
                "imageAlt must not be blank when imageUrl is set",
            ));
        };
        let alt_length = java_length(alt);
        if alt_length > MAX_IMAGE_ALT {
            return Err(InvalidCatalog(format!(
                "imageAlt must be at most {MAX_IMAGE_ALT} characters, got {alt_length}"
            )));
        }
        Ok(Some(Self {
            url: url.to_owned(),
            alt: alt.to_owned(),
        }))
    }
}

impl CatalogDetails {
    /// The details, when the name isn't blank, the price isn't negative and the
    /// image (if any) is a valid pair — judged in that order.
    ///
    /// # Errors
    /// [`InvalidCatalog`] with the Scala service's reason.
    pub fn parse(fields: &Fields<'_>) -> Result<Self, InvalidCatalog> {
        if blank(fields.name) {
            return Err(InvalidCatalog::of("name must not be blank"));
        }
        if fields.price_cents < 0 {
            return Err(InvalidCatalog(format!(
                "priceCents must be at least 0, got {}",
                fields.price_cents
            )));
        }
        let image = Image::parse(fields.image_url, fields.image_alt)?;
        Ok(Self {
            name: fields.name.to_owned(),
            description: fields.description.to_owned(),
            price_cents: fields.price_cents,
            long_description: fields.long_description.map(str::to_owned),
            image,
        })
    }
}

impl NewCatalog {
    /// The entry, when its details are valid and the sku isn't blank.
    ///
    /// # Errors
    /// [`InvalidCatalog`]: the details' reason first, then the sku's.
    pub fn parse(fields: &Fields<'_>, sku: &str) -> Result<Self, InvalidCatalog> {
        let details = CatalogDetails::parse(fields)?;
        if blank(sku) {
            return Err(InvalidCatalog::of("sku must not be blank"));
        }
        Ok(Self {
            details,
            sku: sku.to_owned(),
        })
    }
}

impl CatalogUpdate {
    /// The update, when its details are valid and the status (if given) is
    /// `active` or `retired` — judged after the details.
    ///
    /// # Errors
    /// [`InvalidCatalog`]: the details' reason first, then the status's.
    pub fn parse(fields: &Fields<'_>, status: Option<&str>) -> Result<Self, InvalidCatalog> {
        let details = CatalogDetails::parse(fields)?;
        let status = status
            .map(|text| {
                CatalogStatus::parse(text)
                    .ok_or_else(|| InvalidCatalog::of("status must be one of active, retired"))
            })
            .transpose()?;
        Ok(Self { details, status })
    }
}

/// Which entries the list shows (`GET /catalogs?status=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusFilter {
    /// Active only (the default).
    Active,
    /// Retired only.
    Retired,
    /// Both.
    All,
}

/// A `status` filter that isn't one of the three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("status must be one of active, retired, all")]
pub struct InvalidStatusFilter;

impl StatusFilter {
    /// The filter `text` names; absent is [`StatusFilter::Active`].
    ///
    /// # Errors
    /// [`InvalidStatusFilter`].
    pub fn from(text: Option<&str>) -> Result<Self, InvalidStatusFilter> {
        match text {
            None | Some("active") => Ok(Self::Active),
            Some("retired") => Ok(Self::Retired),
            Some("all") => Ok(Self::All),
            Some(_) => Err(InvalidStatusFilter),
        }
    }

    /// Its query and cache-key value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Retired => "retired",
            Self::All => "all",
        }
    }

    /// The one status it keeps, or `None` for all.
    #[must_use]
    pub fn status(self) -> Option<CatalogStatus> {
        match self {
            Self::Active => Some(CatalogStatus::Active),
            Self::Retired => Some(CatalogStatus::Retired),
            Self::All => None,
        }
    }
}

/// An admin search term (`GET /catalogs?q=`, ADM-18): trimmed, non-empty, at
/// most 100 characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search(String);

/// A search term over 100 characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("q must be at most 100 characters")]
pub struct InvalidSearch;

impl Search {
    /// The longest term.
    pub const MAX_LENGTH: usize = 100;

    /// The search `q` asks for: blank or absent is none.
    ///
    /// # Errors
    /// [`InvalidSearch`] when the trimmed term is over 100 characters.
    pub fn from(q: Option<&str>) -> Result<Option<Self>, InvalidSearch> {
        match q.map(str::trim).filter(|term| !term.is_empty()) {
            None => Ok(None),
            Some(term) if java_length(term) > Self::MAX_LENGTH => Err(InvalidSearch),
            Some(term) => Ok(Some(Self(term.to_owned()))),
        }
    }

    /// The term's length (logged instead of the term).
    #[must_use]
    pub fn length(&self) -> usize {
        java_length(&self.0)
    }

    /// The `ILIKE` pattern: the term between `%`s, its `\`, `%` and `_`
    /// escaped with `\` (Postgres's default escape) so they match themselves.
    #[must_use]
    pub fn like_pattern(&self) -> String {
        let mut pattern = String::with_capacity(self.0.len() + 2);
        pattern.push('%');
        for c in self.0.chars() {
            if matches!(c, '\\' | '%' | '_') {
                pattern.push('\\');
            }
            pattern.push(c);
        }
        pattern.push('%');
        pattern
    }

    /// Whether `name` or `sku` contains the term, any case (the store in memory).
    #[must_use]
    pub fn matches(&self, name: &str, sku: &str) -> bool {
        let needle = self.0.to_lowercase();
        name.to_lowercase().contains(&needle) || sku.to_lowercase().contains(&needle)
    }
}

/// One page of the list: limit 1–100 (default 20), offset ≥ 0 (default 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Entries to return.
    pub limit: i32,
    /// Entries to skip.
    pub offset: i32,
}

/// A limit or offset outside its bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Invalid pagination parameters")]
pub struct InvalidPagination;

impl Page {
    /// The default limit.
    pub const DEFAULT_LIMIT: i32 = 20;
    /// The largest limit.
    pub const MAX_LIMIT: i32 = 100;

    /// The page `limit`/`offset` ask for, defaults filled in.
    ///
    /// # Errors
    /// [`InvalidPagination`].
    pub fn from(limit: Option<i32>, offset: Option<i32>) -> Result<Self, InvalidPagination> {
        let limit = limit.unwrap_or(Self::DEFAULT_LIMIT);
        let offset = offset.unwrap_or(0);
        if (1..=Self::MAX_LIMIT).contains(&limit) && offset >= 0 {
            Ok(Self { limit, offset })
        } else {
            Err(InvalidPagination)
        }
    }
}

/// The dev operator token writes need (ADR 0024, ADM-16), as the Scala
/// `OperatorAuth`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorAuth {
    token: Option<String>,
    operator_id: String,
}

impl OperatorAuth {
    /// From config: values trimmed; a blank token is none (every write refused).
    #[must_use]
    pub fn new(token: &str, operator_id: &str) -> Self {
        let token = token.trim();
        Self {
            token: (!token.is_empty()).then(|| token.to_owned()),
            operator_id: operator_id.trim().to_owned(),
        }
    }

    /// The operator, when `authorization` is `Bearer <token>` (the scheme in
    /// any case, the token trimmed; compared in constant time).
    #[must_use]
    pub fn operator(&self, authorization: Option<&str>) -> Option<&str> {
        const SCHEME: &str = "bearer ";
        let expected = self.token.as_deref()?;
        let raw = authorization?;
        if raw.len() <= SCHEME.len() || !raw.is_char_boundary(SCHEME.len()) {
            return None;
        }
        let (scheme, presented) = raw.split_at(SCHEME.len());
        (scheme.eq_ignore_ascii_case(SCHEME) && constant_eq(presented.trim(), expected))
            .then_some(self.operator_id.as_str())
    }
}

/// Equal bytes, in time independent of where they differ (`MessageDigest.isEqual`).
fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}
