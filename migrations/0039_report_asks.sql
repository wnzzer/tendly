-- What a worker's question offers beyond its text (tendly_report waiting):
-- quick replies, a command for the person to run, a read-only completion
-- check Tendly runs for it, and who answered it. One row per waiting report
-- with a question; the report itself stays as it was stored.
CREATE TABLE IF NOT EXISTS report_asks (
    report_id INTEGER PRIMARY KEY REFERENCES agent_reports(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    options TEXT,
    command TEXT,
    check_run TEXT,
    check_expect TEXT,
    check_every INTEGER,
    check_until TEXT,
    check_status TEXT CHECK (check_status IN ('watching', 'met', 'expired', 'stopped')),
    check_runs INTEGER NOT NULL DEFAULT 0,
    check_next TEXT,
    check_last_at TEXT,
    check_last_output TEXT,
    answered_by TEXT CHECK (answered_by IN ('person', 'brain', 'auto')),
    answer TEXT,
    answered_at TEXT
);
CREATE INDEX IF NOT EXISTS report_asks_watching ON report_asks(check_status, check_next);
