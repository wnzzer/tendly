-- What Tendly remembers: the workspace brief, and its audit trail. The kinds
-- and requirement links on notes are added in `migrations.rs`, checked per
-- column so a database that already has part of this schema still gets the
-- rest (the same rule as 0029 and 0030).

-- The index on notes(requirement_id) is made in migrations.rs, where the
-- column is known to exist.

CREATE TABLE IF NOT EXISTS workspace_briefs (
    workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    directories TEXT NOT NULL DEFAULT '',
    verify TEXT NOT NULL DEFAULT '',
    constraints TEXT NOT NULL DEFAULT '',
    pitfalls TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    updated_by TEXT NOT NULL
);

-- Every write to a brief, kept as an audit trail of who said what and when.
CREATE TABLE IF NOT EXISTS workspace_brief_revisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    directories TEXT NOT NULL,
    verify TEXT NOT NULL,
    constraints TEXT NOT NULL,
    pitfalls TEXT NOT NULL,
    actor TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS workspace_brief_revisions_workspace
    ON workspace_brief_revisions(workspace_id, id DESC);
