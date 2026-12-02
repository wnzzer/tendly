-- How far each brain has been told what its workers reported: the newest
-- report id handed to it. Reports after it wait for the brain to be idle.
CREATE TABLE IF NOT EXISTS brain_deliveries (
    brain_session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    delivered_report_id INTEGER NOT NULL
);
