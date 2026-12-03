-- Neutral session directories are kept out of the registered workspace list.
ALTER TABLE workspaces ADD COLUMN internal_brain INTEGER NOT NULL DEFAULT 0;

-- Existing requirement checks used the brain's checkout root. Keep that
-- location explicit while leaving existing sessions and tickets untouched.
UPDATE requirements
SET acceptance = (
    SELECT json_group_array(json(
        CASE WHEN json_extract(value, '$.kind') IN ('command', 'file')
                  AND json_extract(value, '$.workspace') IS NULL
             THEN json_set(value, '$.workspace', (SELECT workspace_id FROM sessions WHERE id = brain_session_id))
             ELSE value END
    ))
    FROM json_each(requirements.acceptance)
)
WHERE json_array_length(acceptance) > 0;
