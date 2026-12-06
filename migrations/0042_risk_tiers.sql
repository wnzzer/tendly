-- Risk tiers (TIER-P2): a ticket's tier with where it came from and every
-- change, the person's override when they accepted it with conditions unmet,
-- and the sensitive paths a workspace brief lists. Each statement is applied
-- only when its column is missing, so it runs whatever version it starts
-- from (0041 is left to another branch). Tickets from before keep NULL and
-- get a tier inferred from what they hand over and where they may push.
ALTER TABLE tickets ADD COLUMN risk TEXT;
ALTER TABLE tickets ADD COLUMN forced TEXT;
ALTER TABLE workspace_briefs ADD COLUMN sensitive_paths TEXT NOT NULL DEFAULT '[]';
ALTER TABLE workspace_brief_revisions ADD COLUMN sensitive_paths TEXT NOT NULL DEFAULT '[]';
