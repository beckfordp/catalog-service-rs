-- SPDX-License-Identifier: MIT
-- gluon ADM-15: products are retired, not deleted, so orders and carts keep
-- resolving their SKUs. Existing rows become active. The index backs the
-- status-filtered, newest-first GET /catalogs page.
ALTER TABLE "catalog"
    ADD COLUMN status TEXT NOT NULL DEFAULT 'active',
    ADD CONSTRAINT catalog_status_check CHECK (status IN ('active', 'retired'));

CREATE INDEX catalog_status_created_at_id_idx
    ON "catalog" (status, created_at DESC, id DESC);
