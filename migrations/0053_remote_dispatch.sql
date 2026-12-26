-- Tickets of this machine that another one runs (remote_dispatch.rs); the
-- other side of 0052. A ticket has one row per run id it was sent under, and
-- the newest is the one that counts. Nothing refers to the ticket or session by
-- foreign key: a run must be followed until the other machine was told it may
-- clean up, whatever became of the ticket here.
CREATE TABLE IF NOT EXISTS remote_dispatches (
    -- Made here, and written down before anything is sent under it.
    run_id TEXT PRIMARY KEY,
    ticket_id TEXT NOT NULL,
    -- The machine (peers.json), and what it was called.
    machine_id TEXT NOT NULL,
    machine_name TEXT NOT NULL,
    -- The local session that stands in for the worker; it never has a client.
    session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    -- The local branch the result goes to, and the commit the work starts from,
    -- with the name the ticket gave it.
    branch TEXT NOT NULL,
    base_name TEXT,
    base_commit TEXT NOT NULL,
    -- 'placing': the other machine has not been asked to start it, or refused.
    -- 'starting': it was asked, and what came of that is not known.
    -- 'closing': the ticket is over; the other machine is still to be told.
    state TEXT NOT NULL CHECK (state IN ('placing', 'starting', 'running', 'closing', 'closed')),
    -- {id, name, path} of the workspace it runs in there, and the others that
    -- would have done.
    workspace TEXT NOT NULL DEFAULT 'null',
    other_workspaces TEXT NOT NULL DEFAULT '[]',
    -- The start request, word for word: the same one is sent again when its
    -- answer was lost.
    request TEXT,
    -- How the run stood when it last answered, and all it said.
    status TEXT,
    view TEXT NOT NULL DEFAULT 'null',
    answered_at TEXT,
    -- Why it cannot be asked now, or refuses.
    problem TEXT,
    -- The pairing it was sent under is gone.
    lost INTEGER NOT NULL DEFAULT 0,
    -- The commit fetched last, and why a newer one could not be.
    head TEXT,
    fetch_error TEXT,
    -- The newest of its reports that is here.
    cursor INTEGER NOT NULL DEFAULT 0,
    notes_revision INTEGER NOT NULL DEFAULT 0,
    -- What the super agent was told of last, so that it is told once.
    told TEXT,
    acknowledged_at TEXT,
    -- What the other machine did not delete, and why.
    kept TEXT NOT NULL DEFAULT 'null',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS remote_dispatches_ticket ON remote_dispatches(ticket_id);
CREATE INDEX IF NOT EXISTS remote_dispatches_session ON remote_dispatches(session_id);

-- Which local report each of its reports became. Fetched again, one is known.
CREATE TABLE IF NOT EXISTS remote_dispatch_reports (
    run_id TEXT NOT NULL REFERENCES remote_dispatches(run_id) ON DELETE CASCADE,
    remote_id INTEGER NOT NULL,
    report_id INTEGER NOT NULL,
    -- Whether what follows from it was done: a ticket moved to review, say.
    applied INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, remote_id)
);

-- Messages for its worker, sent under the same id until it is known whether
-- the worker got them.
CREATE TABLE IF NOT EXISTS remote_dispatch_messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES remote_dispatches(run_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    text TEXT NOT NULL,
    -- 'waiting': not known to have arrived. 'taken': the other machine has it.
    -- 'uncertain': it cannot tell whether the worker got it, so it is never
    -- sent again. 'closed': it will not be delivered.
    delivery TEXT NOT NULL CHECK (delivery IN ('waiting', 'taken', 'delivered', 'uncertain', 'closed')),
    error TEXT,
    -- How often it was sent, and how often the worker did not take it.
    sent INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (run_id, message_id)
);
