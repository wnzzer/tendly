CREATE TABLE notes (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
    content TEXT NOT NULL,
    reason TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('person', 'confirmed_inference')),
    updated_at TEXT NOT NULL
);
CREATE INDEX notes_workspace ON notes(workspace_id, updated_at);
