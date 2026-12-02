-- A session's part in a supervised piece of work: a worker that does one
-- piece and reports, or the brain that plans and hands work out. No row is an
-- ordinary session. Decides which of Tendly's own tools the session gets, from
-- its next launch.
CREATE TABLE IF NOT EXISTS session_roles (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('worker', 'brain'))
);

-- What a worker said about how its work stands (tendly_report), newest last.
-- Structured, so nothing is read out of a reply's text.
CREATE TABLE IF NOT EXISTS agent_reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('progress', 'waiting', 'ready', 'blocked', 'failed', 'no_action')),
    summary TEXT NOT NULL,
    detail TEXT,
    question TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_reports_session ON agent_reports(session_id, id);
