ALTER TABLE tickets ADD COLUMN routing TEXT NOT NULL DEFAULT '{}';

CREATE TABLE endpoint_outcomes (
    id INTEGER PRIMARY KEY,
    endpoint_id TEXT NOT NULL REFERENCES endpoint_profiles(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    failure TEXT,
    retry_at INTEGER
);
CREATE INDEX endpoint_outcomes_recent ON endpoint_outcomes(endpoint_id, id DESC);
