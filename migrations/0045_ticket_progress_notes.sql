-- A ticket's progress note: what its worker has done, where it is, what comes
-- next, what it found or decided, and a summary of what is not yet committed.
-- It lives in Tendly's own state (never in the worktree, where it could be
-- committed or lost with the checkout) so a worker that replaces another, on
-- a restart or a change of endpoint, can take over without starting again.
-- One row per ticket; each update from a worker replaces the fields it sends.
-- Idempotent, so it runs on every open whatever version the database was at.
CREATE TABLE IF NOT EXISTS ticket_progress_notes (
    ticket_id TEXT PRIMARY KEY REFERENCES tickets(id) ON DELETE CASCADE,
    done TEXT NOT NULL DEFAULT '',
    current_step TEXT NOT NULL DEFAULT '',
    next_step TEXT NOT NULL DEFAULT '',
    findings TEXT NOT NULL DEFAULT '',
    uncommitted TEXT NOT NULL DEFAULT '',
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);
