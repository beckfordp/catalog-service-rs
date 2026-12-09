# Plan — admin catalogue catch-up

Spec: [spec.md](./spec.md).

## Phase 1: Schema, domain, store
- [x] Task 1.1: migrations 2–4 (Scala V2–V4 verbatim) `76a0b96`
- [x] Task 1.2: domain — image pair, status/filter, search, operator auth; unit tests `76a0b96`
- [x] Task 1.3: store — new columns, 409 on unique `sku`, status on update, filtered/searched list; store tests `76a0b96`

## Phase 2: HTTP
- [x] Task 2.1: config `OPERATOR_TOKEN`/`OPERATOR_ID`; token gate on writes; CORS `Authorization` `76a0b96`
- [x] Task 2.2: routes — copy/media DTOs, summaries, 409, status, `q`; route tests `76a0b96`
- [x] Task 2.3: generation-keyed cache + invalidation on write; tests `76a0b96`
- [x] Task 2.4: docs to the Scala document `76a0b96`
- [x] Task: Conductor - User Manual Verification 'Phase 2' (Protocol in workflow.md): ci.sh green (lines 96.6%; audit needed `8b76b88`); catalog functional 37/37 + docs 3/3 `--expect-green` PASS


Also: gluon-rs `b6cac81` (`Operation::header_parameter`, for the documented `Authorization` header).

## Archive (2026-12-09)

Reviewed: no High/Medium. Lows kept: search rule in SQL and in `Search::matches` (as Scala's
`CatalogSearch`; the in-memory store's); `X-Total-Count` undocumented (builder has no response
headers; pre-existing); `OperatorAuth` now copied in three ports (inventory, payment, catalog) —
a gluon-rs `service-basics` candidate. No track script: tests/contract's catalog groups are the
acceptance test (`--expect-green` 37/37, 3/3).
