-- Tickets this machine runs for another one (remote_runs.rs). The other
-- machine keeps the ticket; here is only what it takes to run it, tell how it
-- stands, and clean up once the result was fetched. Nothing refers to the
-- workspace or session by foreign key: a run must stay known, and its worktree
-- with it, even when the person deletes those.
CREATE TABLE IF NOT EXISTS remote_runs (
    -- Made by the other machine; also names the branch and refs/tendly/run/*.
    id TEXT PRIMARY KEY,
    -- The only machine that may see or touch the run (peers.json).
    peer_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    -- The commit the work starts from.
    base_commit TEXT NOT NULL,
    -- A digest of the start request; the same id with another is refused.
    request_hash TEXT,
    title TEXT NOT NULL DEFAULT '',
    endpoint_id TEXT,
    session_id TEXT,
    branch TEXT,
    worktree TEXT,
    state TEXT NOT NULL CHECK (state IN ('received', 'starting', 'running', 'start_failed', 'cancelled')),
    error TEXT,
    phase TEXT,
    -- The worker's progress note, by field, and how many updates it had.
    notes TEXT NOT NULL DEFAULT '{}',
    notes_revision INTEGER NOT NULL DEFAULT 0,
    -- When Tendly ended here in the middle of a turn, until a message goes on
    -- with it. Its session looks like one whose client just ended.
    cut_off_at TEXT,
    -- The newest report the other machine has said it has.
    report_cursor INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    acknowledged_at TEXT,
    cleaned_at TEXT
);
CREATE INDEX IF NOT EXISTS remote_runs_peer ON remote_runs(peer_id);
CREATE INDEX IF NOT EXISTS remote_runs_session ON remote_runs(session_id);

-- Messages the other machine sent a run, each delivered at most once.
CREATE TABLE IF NOT EXISTS remote_run_messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES remote_runs(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    text TEXT NOT NULL,
    -- The id it goes into the conversation under. A new one after each try the
    -- client never got: the conversation takes an id once, sent or not.
    sent_as TEXT NOT NULL,
    -- 'uncertain': handed over as Tendly ended, so the client may have it. It is
    -- never sent again; its `sent_as` stays, which the conversation knows.
    delivery TEXT NOT NULL CHECK (delivery IN ('queued', 'delivered', 'failed', 'uncertain', 'withdrawn')),
    error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (run_id, message_id)
);

-- What a report of a run says besides its text; the report itself is in
-- agent_reports, whose ids are the cursor.
CREATE TABLE IF NOT EXISTS remote_run_reports (
    report_id INTEGER PRIMARY KEY REFERENCES agent_reports(id) ON DELETE CASCADE,
    phase TEXT,
    endpoint_failure TEXT
);
