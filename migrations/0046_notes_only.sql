-- Memory is notes alone: one line of content, global or for one workspace.
-- Each non-empty section of a workspace brief becomes a note of that
-- workspace, its sensitive paths move onto the workspace itself, and the
-- brief, its revisions and the record of super agent client switches go.
-- A note keeps its content and scope; its kind, source, reason and the
-- requirement it named are dropped.

-- `workspaces.sensitive_paths` is added in migrations.rs first, only where
-- it is missing.
UPDATE workspaces SET sensitive_paths = (
    SELECT b.sensitive_paths FROM workspace_briefs b WHERE b.workspace_id = workspaces.id
) WHERE id IN (SELECT workspace_id FROM workspace_briefs);

CREATE TABLE notes_kept (
    id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
    content TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
INSERT INTO notes_kept (id, workspace_id, content, updated_at)
    SELECT id, workspace_id, content, updated_at FROM notes;
INSERT INTO notes_kept (id, workspace_id, content, updated_at)
    SELECT
        lower(substr(h, 1, 8) || '-' || substr(h, 9, 4) || '-4' || substr(h, 14, 3) || '-a'
            || substr(h, 18, 3) || '-' || substr(h, 21, 12)),
        workspace_id, label || ': ' || text, updated_at
    FROM (
        SELECT hex(randomblob(16)) AS h, workspace_id, updated_at, label, text FROM (
            SELECT workspace_id, updated_at, 'Directories' AS label, directories AS text FROM workspace_briefs
            UNION ALL SELECT workspace_id, updated_at, 'Verify', verify FROM workspace_briefs
            UNION ALL SELECT workspace_id, updated_at, 'Constraints', constraints FROM workspace_briefs
            UNION ALL SELECT workspace_id, updated_at, 'Pitfalls', pitfalls FROM workspace_briefs
        ) WHERE trim(text) <> ''
    );
DROP TABLE notes;
ALTER TABLE notes_kept RENAME TO notes;
CREATE INDEX notes_workspace ON notes(workspace_id, updated_at);

DROP TABLE workspace_brief_revisions;
DROP TABLE workspace_briefs;
DROP TABLE IF EXISTS brain_client_switches;
