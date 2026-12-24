-- Worktrees Tendly made for a ticket, recorded as they are made. Automatic
-- cleanup (worktree_cleanup.rs) touches nothing else: a worktree from before
-- this table has no row, and so is only ever listed. `id` is also written
-- into the worktree's own Git directory, so another worktree made later at
-- the same path is not taken for this one.
CREATE TABLE IF NOT EXISTS ticket_worktrees (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    ticket_id TEXT NOT NULL REFERENCES tickets(id) ON DELETE CASCADE,
    branch TEXT NOT NULL,
    base TEXT NOT NULL,
    base_commit TEXT NOT NULL,
    created_at TEXT NOT NULL
);
