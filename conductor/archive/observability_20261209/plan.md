# Plan: catalog observability

- [x] Task: config `metrics_port`; serve via `telemetry::serve` (traced, metered)
- [x] Task: store timings and pool via `telemetry::metrics::DbMetrics`; journey instruments
- [x] Task: CATALOG-O1..O6 green in the contract run; ci.sh green

## Review
- Self-review (one-shot): no substantive findings. Contract docs+functional+observability 46/46 vs catalog-service-rs; ci.sh green (96.4%).
