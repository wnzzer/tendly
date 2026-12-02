-- The super agent's ledger (docs/super-agent.md): requirements a brain
-- planned, and the tickets each is split into. Conditions and dependencies
-- are small lists kept as JSON; the ledger, not the brain, says how far a
-- piece of work is.
CREATE TABLE IF NOT EXISTS requirements (
    id TEXT PRIMARY KEY,
    brain_session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    goal TEXT NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK (status IN ('draft', 'active', 'done', 'cancelled')),
    acceptance TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS requirements_brain ON requirements(brain_session_id, created_at);

CREATE TABLE IF NOT EXISTS tickets (
    id TEXT PRIMARY KEY,
    requirement_id TEXT NOT NULL REFERENCES requirements(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    title TEXT NOT NULL,
    task TEXT NOT NULL,
    deliverable TEXT NOT NULL CHECK (deliverable IN ('code', 'file', 'conclusion', 'external')),
    stage TEXT NOT NULL CHECK (stage IN ('draft', 'queued', 'running', 'review', 'delivered', 'cancelled')),
    provider TEXT NOT NULL,
    endpoint_id TEXT,
    model TEXT,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    isolated INTEGER NOT NULL CHECK (isolated IN (0, 1)),
    scope TEXT NOT NULL DEFAULT '[]',
    depends_on TEXT NOT NULL DEFAULT '[]',
    acceptance TEXT NOT NULL DEFAULT '[]',
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    created_by TEXT NOT NULL CHECK (created_by IN ('brain', 'person')),
    position INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (requirement_id, key)
);
CREATE INDEX IF NOT EXISTS tickets_requirement ON tickets(requirement_id, position);
CREATE INDEX IF NOT EXISTS tickets_session ON tickets(session_id);
