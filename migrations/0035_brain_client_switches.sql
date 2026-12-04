-- Each time a super agent was moved to another client in place: same session,
-- same ledger, a new native context. The structured record the person reads;
-- the boundary the new client sees is the conversation's `configuration` event.
CREATE TABLE IF NOT EXISTS brain_client_switches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    from_provider TEXT NOT NULL,
    from_endpoint_id TEXT,
    from_model TEXT,
    to_provider TEXT NOT NULL,
    to_endpoint_id TEXT,
    to_model TEXT,
    to_effort TEXT,
    -- Who asked: `person` today; `brain` is left for a tool, if it is ever given one.
    by TEXT NOT NULL CHECK (by IN ('person','brain')),
    reason TEXT,
    -- Whether the earlier conversation was carried as text into the new context.
    carried INTEGER NOT NULL DEFAULT 0,
    -- `switched`: the move is done. A refused or failed request changes nothing.
    result TEXT NOT NULL,
    at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS brain_client_switches_session
    ON brain_client_switches(session_id, id);
