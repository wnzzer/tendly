-- REVIEW-LIGHT: integration tickets defer low-risk constituent reviews until integration.
-- Applied idempotently when the column is missing (0047 is reserved for ENDPOINT-ENV).
ALTER TABLE tickets ADD COLUMN integration INTEGER NOT NULL DEFAULT 0;
