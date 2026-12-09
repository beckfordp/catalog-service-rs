# Spec — admin catalogue catch-up (gluon ADM-12..18)

## Overview
Port to Rust the behaviour Scala catalog-service gained in ADM-12..18, as its tracks'
`contract-deltas.md` state (`catalog-copy-media`, `seed-copy-media`, `catalog-retire`,
`catalog-operator-token`, `catalog-search`, all `_20261209`). The bar is tests/contract's
catalog groups (CATALOG-F1–F14, D1–D2; capture `20261209`), red on the new rows today.

## Functional requirements
1. Schema: the Scala V2–V4 migrations verbatim (copy/media columns + pair check, unique
   `sku`, `status` + index).
2. Copy/media: `longDescription`, `imageUrl`, `imageAlt` on create/update/responses; the
   image rules and reasons in Scala's order; PATCH/PUT full replace; list items are
   summaries (no `longDescription`).
3. SKU in use → 409 `sku already exists: <sku>`.
4. Retire: `status` on responses; optional on update (omitted keeps); list `status`
   filter (`active` default, `retired`, `all`); reasons and check order per deltas.
5. Operator token (`OPERATOR_TOKEN` default `dev-operator-token`, `OPERATOR_ID`) on every
   write: 401 `Invalid operator token` after decode, before rules/lookup/conflict; WARN
   "Operator token rejected" without the token. CORS allows `Authorization`.
6. Search `q`: trimmed, blank none, ≤ 100 (UTF-16 units, as Java) else 400 after
   pagination and status; ILIKE on name or sku with `%`/`_`/`\` escaped; not cached
   (`cache=bypass`, `q_length` logged, never the term).
7. List cache: key `catalog-list:g<gen>:<status>:<limit>:<offset>`; generation at
   `catalog-list:gen` (missing 0) read before the Postgres query; `INCR` after each
   successful write; read error → Postgres, not cached; write/invalidate error → WARN.
8. Docs: OpenAPI matches the Scala document's operations, statuses, parameters and
   wording; AsyncAPI unchanged (no channels).

## Acceptance criteria
`scripts/ci.sh` green; tests/contract `checks/test_catalog_functional.py` and
`checks/test_catalog_docs.py` all green against the build
(`scripts/verify-check-group.sh … --expect-green`).

## Out of scope
Wire identity (no wire rows); deployment (gluon all-Rust redeploy follows).
