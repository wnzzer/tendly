-- Stable object identities survive deletion of their source rows. Operational
-- state and permissions still come from the existing ledger and sessions.
CREATE TABLE orchestration_objects (
    ref TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    state TEXT NOT NULL,
    parent_ref TEXT,
    workspace_id TEXT,
    tombstone INTEGER NOT NULL DEFAULT 0,
    replaces TEXT,
    superseded_by TEXT
);
CREATE INDEX orchestration_objects_parent ON orchestration_objects(parent_ref);

CREATE TABLE orchestration_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ref TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    at TEXT NOT NULL,
    target_ref TEXT NOT NULL,
    source_ref TEXT NOT NULL,
    caused_by TEXT,
    supersedes TEXT,
    object_ref TEXT NOT NULL,
    replaces TEXT,
    refs_derived INTEGER NOT NULL DEFAULT 0,
    payload TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX orchestration_events_target ON orchestration_events(target_ref, seq);
CREATE INDEX orchestration_events_object ON orchestration_events(object_ref, seq);

-- Separate the stable ticket binding from the session actually dispatched to.
CREATE TABLE routed_messages (
    ref TEXT PRIMARY KEY REFERENCES orchestration_objects(ref),
    requested_session_id TEXT,
    mode TEXT NOT NULL CHECK(mode IN ('queue', 'steer')),
    text TEXT NOT NULL,
    text_hash TEXT NOT NULL,
    delivery TEXT NOT NULL CHECK(delivery IN (
        'queued', 'parked', 'dispatching', 'delivered', 'steered', 'uncertain', 'closed'
    )),
    session_id TEXT,
    revision INTEGER,
    ack TEXT,
    status_reason TEXT
);
CREATE INDEX routed_messages_pending ON routed_messages(delivery)
    WHERE delivery IN ('queued', 'parked');

-- An approval ID from the provider is only unique within a live session.
CREATE TABLE native_approval_refs (
    session_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    request_event_ref TEXT NOT NULL,
    approval_ref TEXT NOT NULL,
    PRIMARY KEY(session_id, request_id)
);

INSERT INTO orchestration_objects(ref, name, state) VALUES
    ('person:local', 'Person', 'active'), ('system:tendly', 'Tendly', 'active');

INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
SELECT 'session:' || id, title, CASE WHEN archived_at IS NULL THEN status ELSE 'archived' END,
       NULL, workspace_id, archived_at IS NOT NULL FROM sessions;

CREATE TRIGGER object_session_insert AFTER INSERT ON sessions BEGIN
    INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
    VALUES ('session:' || NEW.id, NEW.title, CASE WHEN NEW.archived_at IS NULL THEN NEW.status ELSE 'archived' END,
       NULL, NEW.workspace_id, NEW.archived_at IS NOT NULL);
END;

CREATE TRIGGER object_session_delete AFTER DELETE ON sessions BEGIN
    UPDATE orchestration_objects SET tombstone=1, state='archived' WHERE ref='session:' || OLD.id;
END;

CREATE TRIGGER object_session_update AFTER UPDATE OF title, status, archived_at ON sessions BEGIN
    UPDATE orchestration_objects
    SET name=NEW.title, state=CASE WHEN NEW.archived_at IS NULL THEN NEW.status ELSE 'archived' END, tombstone=NEW.archived_at IS NOT NULL
    WHERE ref='session:' || NEW.id;
END;

INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
SELECT 'requirement:' || id, title, status,
       'session:' || brain_session_id, NULL, 0 FROM requirements;

CREATE TRIGGER object_requirement_insert AFTER INSERT ON requirements BEGIN
    INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
    VALUES ('requirement:' || NEW.id, NEW.title, NEW.status,
       'session:' || NEW.brain_session_id, NULL, 0);
END;

CREATE TRIGGER object_requirement_delete AFTER DELETE ON requirements BEGIN
    UPDATE orchestration_objects SET tombstone=1, state='archived' WHERE ref='requirement:' || OLD.id;
END;

CREATE TRIGGER object_requirement_update AFTER UPDATE OF title, status ON requirements BEGIN
    UPDATE orchestration_objects
    SET name=NEW.title, state=NEW.status, tombstone=0
    WHERE ref='requirement:' || NEW.id;
END;

INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
SELECT 'ticket:' || id, key || ' · ' || title, stage,
       'requirement:' || requirement_id, workspace_id, 0 FROM tickets;

CREATE TRIGGER object_ticket_insert AFTER INSERT ON tickets BEGIN
    INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
    VALUES ('ticket:' || NEW.id, NEW.key || ' · ' || NEW.title, NEW.stage,
       'requirement:' || NEW.requirement_id, NEW.workspace_id, 0);
END;

CREATE TRIGGER object_ticket_delete AFTER DELETE ON tickets BEGIN
    UPDATE orchestration_objects SET tombstone=1, state='archived' WHERE ref='ticket:' || OLD.id;
END;

CREATE TRIGGER object_ticket_update AFTER UPDATE OF title, stage, workspace_id ON tickets BEGIN
    UPDATE orchestration_objects
    SET name=NEW.key || ' · ' || NEW.title, state=NEW.stage, tombstone=0, workspace_id=NEW.workspace_id
    WHERE ref='ticket:' || NEW.id;
END;

INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
SELECT 'report:' || id, substr(summary, 1, 240), state,
       'session:' || session_id, NULL, 0 FROM agent_reports;

CREATE TRIGGER object_report_insert AFTER INSERT ON agent_reports BEGIN
    INSERT INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
    VALUES ('report:' || NEW.id, substr(NEW.summary, 1, 240), NEW.state,
       'session:' || NEW.session_id, NULL, 0);
END;

CREATE TRIGGER object_report_delete AFTER DELETE ON agent_reports BEGIN
    UPDATE orchestration_objects SET tombstone=1, state='archived' WHERE ref='report:' || OLD.id;
END;

-- Old workers retain their original ticket parent, including removed sessions.
INSERT OR IGNORE INTO orchestration_objects(ref, name, state, parent_ref, workspace_id, tombstone)
SELECT 'session:' || worker_id, 'Previous worker', 'archived', 'ticket:' || ticket_id, workspace_id, 1
FROM (
    SELECT t.id AS ticket_id, t.workspace_id, json_extract(j.value, '$.from_session_id') AS worker_id
    FROM tickets t, json_each(t.restarts) j
    UNION
    SELECT t.id, t.workspace_id, json_extract(j.value, '$.to_session_id') FROM tickets t, json_each(t.restarts) j
) WHERE worker_id IS NOT NULL;

UPDATE orchestration_objects AS session SET parent_ref='ticket:' || (
    SELECT t.id FROM tickets t WHERE session.ref='session:' || t.session_id
        OR EXISTS (SELECT 1 FROM json_each(t.restarts) j WHERE
            session.ref IN ('session:' || json_extract(j.value,'$.from_session_id'),
                            'session:' || json_extract(j.value,'$.to_session_id')))
) WHERE session.ref LIKE 'session:%' AND EXISTS (
    SELECT 1 FROM tickets t WHERE session.ref='session:' || t.session_id
        OR EXISTS (SELECT 1 FROM json_each(t.restarts) j WHERE
            session.ref IN ('session:' || json_extract(j.value,'$.from_session_id'),
                            'session:' || json_extract(j.value,'$.to_session_id')))
);

UPDATE orchestration_objects AS session SET replaces=(
    SELECT 'session:' || json_extract(j.value,'$.from_session_id')
    FROM tickets t, json_each(t.restarts) j
    WHERE session.parent_ref='ticket:' || t.id AND session.ref='session:' || json_extract(j.value,'$.to_session_id')
), superseded_by=(
    SELECT 'session:' || json_extract(j.value,'$.to_session_id')
    FROM tickets t, json_each(t.restarts) j
    WHERE session.parent_ref='ticket:' || t.id AND session.ref='session:' || json_extract(j.value,'$.from_session_id')
) WHERE session.parent_ref LIKE 'ticket:%';

CREATE VIEW orchestration_worker_sessions AS
SELECT substr(ref, 9) AS session_id, substr(parent_ref, 8) AS ticket_id,
       superseded_by
FROM orchestration_objects
WHERE ref LIKE 'session:%' AND parent_ref LIKE 'ticket:%';

CREATE TRIGGER object_worker_assign AFTER UPDATE OF session_id ON tickets
WHEN NEW.session_id IS NOT NULL AND NEW.session_id IS NOT OLD.session_id BEGIN
    UPDATE orchestration_objects SET parent_ref='ticket:' || NEW.id
    WHERE ref='session:' || NEW.session_id;
END;
CREATE TRIGGER object_worker_initial AFTER INSERT ON tickets WHEN NEW.session_id IS NOT NULL BEGIN
    UPDATE orchestration_objects SET parent_ref='ticket:' || NEW.id
    WHERE ref='session:' || NEW.session_id;
END;
CREATE TRIGGER object_worker_replace AFTER UPDATE OF restarts ON tickets
WHEN json_array_length(NEW.restarts) > json_array_length(OLD.restarts) BEGIN
    UPDATE orchestration_objects
    SET replaces='session:' || json_extract(NEW.restarts, '$[#-1].from_session_id')
    WHERE ref='session:' || json_extract(NEW.restarts, '$[#-1].to_session_id');
    UPDATE orchestration_objects
    SET superseded_by='session:' || json_extract(NEW.restarts, '$[#-1].to_session_id')
    WHERE ref='session:' || json_extract(NEW.restarts, '$[#-1].from_session_id');

    INSERT INTO orchestration_events(ref, kind, at, target_ref, source_ref, object_ref, replaces)
    VALUES ('event:' || lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))), 'worker_replaced', NEW.updated_at,
        'ticket:' || NEW.id,
        CASE json_extract(NEW.restarts, '$[#-1].by')
            WHEN 'person' THEN 'person:local'
            WHEN 'brain' THEN (SELECT parent_ref FROM orchestration_objects WHERE ref='requirement:' || NEW.requirement_id)
            ELSE 'system:tendly'
        END,
        'session:' || json_extract(NEW.restarts, '$[#-1].to_session_id'),
        'session:' || json_extract(NEW.restarts, '$[#-1].from_session_id'));
END;

-- Report envelopes retain the original producer. An outstanding report can
-- advance the brain's existing per-brain cursor even after a worker handoff.
INSERT INTO orchestration_events(ref, kind, at, target_ref, source_ref, object_ref, refs_derived)
SELECT 'event:' || lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))), 'report', r.created_at,
       CASE WHEN s.parent_ref LIKE 'ticket:%' THEN s.parent_ref ELSE s.ref END, s.ref, 'report:' || r.id, 1
FROM agent_reports r JOIN orchestration_objects s ON s.ref='session:' || r.session_id;

CREATE TRIGGER event_report_insert AFTER INSERT ON agent_reports BEGIN
    INSERT INTO orchestration_events(ref, kind, at, target_ref, source_ref, object_ref, supersedes)
    SELECT 'event:' || lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))), 'report', NEW.created_at,
           CASE WHEN s.parent_ref LIKE 'ticket:%' THEN s.parent_ref ELSE s.ref END, s.ref, 'report:' || NEW.id,
           CASE WHEN NEW.state='progress' AND COALESCE(NEW.detail, '') NOT LIKE 'Native request data (for reference only): %'
               THEN (SELECT 'report:' || id FROM agent_reports
                     WHERE session_id=NEW.session_id AND state='progress' AND id<NEW.id
                       AND COALESCE(detail, '') NOT LIKE 'Native request data (for reference only): %'
                     ORDER BY id DESC LIMIT 1)
           END
    FROM orchestration_objects s WHERE s.ref='session:' || NEW.session_id;
END;

CREATE TRIGGER event_ticket_stage AFTER UPDATE OF stage ON tickets WHEN NEW.stage<>OLD.stage BEGIN
    INSERT INTO orchestration_events(ref, kind, at, target_ref, source_ref, caused_by, object_ref, payload)
    VALUES ('event:' || lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))), CASE WHEN NEW.stage='delivered' THEN 'delivery' ELSE 'ticket_stage' END,
        NEW.updated_at, 'ticket:' || NEW.id, 'system:tendly',
        COALESCE(
            (SELECT e.ref FROM orchestration_events e JOIN orchestration_objects o ON o.ref=e.target_ref
             WHERE o.parent_ref='ticket:' || NEW.id AND e.kind='acceptance' ORDER BY e.seq DESC LIMIT 1),
            (SELECT 'report:' || id FROM agent_reports
             WHERE session_id=NEW.session_id AND state='ready' ORDER BY id DESC LIMIT 1),
            'ticket:' || NEW.id
        ),
        'ticket:' || NEW.id, json_object('stage', NEW.stage));
END;

CREATE TRIGGER event_requirement_status AFTER UPDATE OF status ON requirements WHEN NEW.status<>OLD.status BEGIN
    INSERT INTO orchestration_events(ref, kind, at, target_ref, source_ref, caused_by, object_ref, payload)
    VALUES ('event:' || lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6))), CASE WHEN NEW.status='done' THEN 'delivery' ELSE 'requirement_status' END,
        NEW.updated_at, 'requirement:' || NEW.id,
        CASE WHEN OLD.status='draft' AND NEW.status='active' THEN 'person:local' ELSE 'system:tendly' END,
        COALESCE(
            (SELECT e.ref FROM orchestration_events e JOIN orchestration_objects o ON o.ref=e.target_ref
             WHERE o.parent_ref='requirement:' || NEW.id AND e.kind IN ('acceptance','delivery') ORDER BY e.seq DESC LIMIT 1),
            'requirement:' || NEW.id
        ),
        'requirement:' || NEW.id, json_object('status', NEW.status));
END;

UPDATE requirements SET acceptance=(
    SELECT json_group_array(json_insert(j.value, '$.id', lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6)))))
    FROM json_each(requirements.acceptance) j
) WHERE json_array_length(acceptance)>0;

INSERT INTO orchestration_objects(ref, name, state, parent_ref)
SELECT 'condition:' || json_extract(j.value,'$.id'), json_extract(j.value,'$.label'),
       COALESCE(json_extract(j.value,'$.status'), 'pending'), 'requirement:' || t.id
FROM requirements t, json_each(t.acceptance) j;

UPDATE tickets SET acceptance=(
    SELECT json_group_array(json_insert(j.value, '$.id', lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)),2) || '-8' || substr(hex(randomblob(2)),2) || '-' || hex(randomblob(6)))))
    FROM json_each(tickets.acceptance) j
) WHERE json_array_length(acceptance)>0;

INSERT INTO orchestration_objects(ref, name, state, parent_ref)
SELECT 'condition:' || json_extract(j.value,'$.id'), json_extract(j.value,'$.label'),
       COALESCE(json_extract(j.value,'$.status'), 'pending'), 'ticket:' || t.id
FROM tickets t, json_each(t.acceptance) j;

CREATE INDEX orchestration_worker_session_id ON orchestration_objects(substr(ref, 9))
    WHERE ref LIKE 'session:%' AND parent_ref LIKE 'ticket:%';
CREATE INDEX orchestration_worker_ticket_id ON orchestration_objects(substr(parent_ref, 8))
    WHERE ref LIKE 'session:%' AND parent_ref LIKE 'ticket:%';

UPDATE orchestration_objects AS child SET parent_ref=(
    SELECT 'session:' || c.parent_session_id FROM agent_children c WHERE child.ref='session:' || c.session_id
)
WHERE child.parent_ref IS NULL AND child.ref LIKE 'session:%' AND EXISTS (
    SELECT 1 FROM agent_children c WHERE child.ref='session:' || c.session_id
);

CREATE TRIGGER object_session_child AFTER INSERT ON agent_children BEGIN
    UPDATE orchestration_objects SET parent_ref='session:' || NEW.parent_session_id
    WHERE ref='session:' || NEW.session_id AND COALESCE(parent_ref, '') NOT LIKE 'ticket:%';
END;
