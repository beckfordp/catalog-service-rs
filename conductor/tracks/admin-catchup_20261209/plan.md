# Plan — admin catalogue catch-up

Spec: [spec.md](./spec.md).

## Phase 1: Schema, domain, store
- [ ] Task 1.1: migrations 2–4 (Scala V2–V4 verbatim)
- [ ] Task 1.2: domain — image pair, status/filter, search, operator auth; unit tests
- [ ] Task 1.3: store — new columns, 409 on unique `sku`, status on update, filtered/searched list; store tests

## Phase 2: HTTP
- [ ] Task 2.1: config `OPERATOR_TOKEN`/`OPERATOR_ID`; token gate on writes; CORS `Authorization`
- [ ] Task 2.2: routes — copy/media DTOs, summaries, 409, status, `q`; route tests
- [ ] Task 2.3: generation-keyed cache + invalidation on write; tests
- [ ] Task 2.4: docs to the Scala document
- [ ] Task: Conductor - User Manual Verification 'Phase 2' (Protocol in workflow.md): ci.sh green; catalog functional + docs groups `--expect-green`
