-- SPDX-License-Identifier: MIT
-- gluon ADM-12: storefront overlay copy and an image reference. All nullable;
-- an image is a url+alt pair, so the two are set or cleared together.
ALTER TABLE "catalog"
    ADD COLUMN long_description TEXT,
    ADD COLUMN image_url TEXT,
    ADD COLUMN image_alt TEXT,
    ADD CONSTRAINT catalog_image_url_alt_paired
        CHECK ((image_url IS NULL) = (image_alt IS NULL));
