-- What the person and the agents said, one row a finished message, for
-- searching conversations: a few percent of the events, since tool output and
-- the streamed pieces of a reply stay out. Derived from conversation_events,
-- which keeps every row; this table can be emptied and filled from it again.
CREATE TABLE IF NOT EXISTS conversation_text (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    role TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (session_id, seq)
) WITHOUT ROWID;

INSERT OR IGNORE INTO conversation_text (session_id, seq, role, text)
SELECT session_id, seq,
       coalesce(json_extract(event_json, '$.role'), 'user'),
       json_extract(event_json, '$.text')
FROM conversation_events
WHERE json_extract(event_json, '$.type') = 'message'
  AND coalesce(json_extract(event_json, '$.delta'), 0) = 0
  AND trim(coalesce(json_extract(event_json, '$.text'), '')) <> '';
