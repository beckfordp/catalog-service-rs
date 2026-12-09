-- SPDX-License-Identifier: MIT
-- gluon ADM-14: one catalog entry per SKU. The store maps a violation of this
-- index (SQLSTATE 23505) to SkuAlreadyExists -> 409.
CREATE UNIQUE INDEX catalog_sku_key ON "catalog" (sku);
