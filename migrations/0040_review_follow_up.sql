-- Review follow-up: fix tickets drafted after a forced delivery, and worker
-- reports sent during automatic review repair. Each statement is applied only
-- when its column or index is missing, so this runs on schema 38 or 39 alike.
ALTER TABLE tickets ADD COLUMN kind TEXT;
ALTER TABLE tickets ADD COLUMN follow_up_to TEXT;
ALTER TABLE agent_reports ADD COLUMN review_repair INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX IF NOT EXISTS tickets_follow_up_to ON tickets(follow_up_to) WHERE follow_up_to IS NOT NULL;
