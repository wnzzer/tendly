-- Each turn a worker finished, and whether it reported during it
-- (tendly_report). A turn that ended without a report is how a worker that
-- stopped saying how its work stands is noticed, without reading its replies.
CREATE TABLE IF NOT EXISTS worker_turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    started_at TEXT NOT NULL,
    ended_at TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('completed', 'failed', 'interrupted')),
    reported INTEGER NOT NULL CHECK (reported IN (0, 1)),
    reminded INTEGER NOT NULL CHECK (reminded IN (0, 1))
);
CREATE INDEX IF NOT EXISTS worker_turns_session ON worker_turns(session_id, id);
