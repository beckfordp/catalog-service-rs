# Spec: catalog observability (CATALOG-O1..O6)

tests/contract `docs/behaviours.md` catalog-service, kind observability (the rows name each family, its labels and the dashboards/rules reading it). Served on `CATALOG_SERVICE_METRICS_PORT` (default 9090, as Scala).

Values as the Scala capture: `catalog.cache.requests{result=hit|miss|error}` counted per list-cache read; `db.operation` insert/select/update/delete/list/count/ping, pool `catalog`.
