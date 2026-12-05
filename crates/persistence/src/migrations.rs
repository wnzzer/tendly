//! Opening the database: bringing any older schema up to the current
//! version in one transaction, and settling what a restart left half-done.

use super::*;

pub(crate) const SCHEMA_VERSION: i64 = 38;

fn migrate_orchestration_refs(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    const RELATIONS: &[(&str, &str, &str)] = &[
        (
            "table",
            "orchestration_objects",
            "ref, name, state, parent_ref, workspace_id, tombstone, replaces, superseded_by",
        ),
        (
            "table",
            "orchestration_events",
            "seq, ref, kind, at, target_ref, source_ref, caused_by, supersedes, object_ref, replaces, refs_derived, payload",
        ),
        (
            "table",
            "routed_messages",
            "ref, requested_session_id, mode, text, text_hash, delivery, session_id, revision, ack, status_reason",
        ),
        (
            "table",
            "native_approval_refs",
            "session_id, request_id, request_event_ref, approval_ref",
        ),
        (
            "view",
            "orchestration_worker_sessions",
            "session_id, ticket_id, superseded_by",
        ),
    ];
    const TRIGGERS: &[(&str, &str)] = &[
        ("object_session_insert", "sessions"),
        ("object_session_delete", "sessions"),
        ("object_session_update", "sessions"),
        ("object_requirement_insert", "requirements"),
        ("object_requirement_delete", "requirements"),
        ("object_requirement_update", "requirements"),
        ("object_ticket_insert", "tickets"),
        ("object_ticket_delete", "tickets"),
        ("object_ticket_update", "tickets"),
        ("object_report_insert", "agent_reports"),
        ("object_report_delete", "agent_reports"),
        ("object_worker_assign", "tickets"),
        ("object_worker_initial", "tickets"),
        ("object_worker_replace", "tickets"),
        ("event_report_insert", "agent_reports"),
        ("event_ticket_stage", "tickets"),
        ("event_requirement_status", "requirements"),
        ("object_session_child", "agent_children"),
    ];
    const INDEXES: &[(&str, &str)] = &[
        ("orchestration_objects_parent", "orchestration_objects"),
        ("orchestration_events_target", "orchestration_events"),
        ("orchestration_events_object", "orchestration_events"),
        ("routed_messages_pending", "routed_messages"),
        ("orchestration_worker_session_id", "orchestration_objects"),
        ("orchestration_worker_ticket_id", "orchestration_objects"),
    ];

    let mut schema =
        tx.prepare("SELECT type, tbl_name FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE")?;
    let mut found = false;
    let mut missing = Vec::new();
    for (kind, name, table) in RELATIONS
        .iter()
        .map(|&(kind, name, _)| (kind, name, name))
        .chain(
            TRIGGERS
                .iter()
                .map(|&(name, table)| ("trigger", name, table)),
        )
        .chain(INDEXES.iter().map(|&(name, table)| ("index", name, table)))
    {
        let entry: Option<(String, String)> = schema
            .query_row([name], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        found |= entry.is_some();
        if !entry.is_some_and(|(actual_kind, actual_table)| {
            actual_kind == kind && actual_table.eq_ignore_ascii_case(table)
        }) {
            missing.push(format!("{kind} {name}"));
        }
    }
    if !found {
        return tx.execute_batch(include_str!(
            "../../../migrations/0037_orchestration_refs.sql"
        ));
    }

    // The REF preview ran the same SQL at version 35. Validate its schema
    // before skipping the backfill so its persisted refs and messages survive.
    let incomplete = |detail| {
        rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
            Some(format!("Incomplete S9 schema for migration 0037: {detail}")),
        )
    };
    if !missing.is_empty() {
        return Err(incomplete(format!("missing {}", missing.join(", "))));
    }
    for &(_, name, columns) in RELATIONS {
        tx.prepare(&format!("SELECT {columns} FROM main.{name} LIMIT 0"))
            .map_err(|error| incomplete(format!("{name}: {error}")))?;
    }
    Ok(())
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_connection(Connection::open(path)?)
    }

    pub(crate) fn open_connection(mut connection: Connection) -> Result<Self> {
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let tx = connection.transaction()?;
        tx.execute_batch(include_str!("../../../migrations/0001_metadata.sql"))?;
        if version < 2 {
            tx.execute_batch(include_str!("../../../migrations/0002_endpoint_models.sql"))?;
        }
        // Upgrade the unversioned development schema without dropping any data.
        let names = {
            let mut stmt = tx.prepare("PRAGMA table_info(sessions)")?;
            stmt.query_map([], |r| r.get::<_, String>(1))?
                .collect::<Result<Vec<_>>>()?
        };
        for (name, definition) in [
            ("updated_at", "TEXT NOT NULL DEFAULT ''"),
            ("endpoint_profile_id", "TEXT"),
            ("provider_session_id", "TEXT"),
            ("error", "TEXT"),
            ("endpoint_snapshot", "TEXT"),
        ] {
            if !names.iter().any(|n| n == name) {
                tx.execute(
                    &format!("ALTER TABLE sessions ADD COLUMN {name} {definition}"),
                    [],
                )?;
            }
        }
        tx.execute(
            "UPDATE sessions SET updated_at = created_at WHERE updated_at = ''",
            [],
        )?;
        if version < 3 {
            tx.execute_batch(include_str!("../../../migrations/0003_native_history.sql"))?;
        }
        if version < 4 {
            tx.execute_batch(include_str!("../../../migrations/0004_native_profiles.sql"))?;
        }
        if version < 5 {
            tx.execute_batch(include_str!("../../../migrations/0005_shared_canvas.sql"))?;
        }
        if version < 6 {
            tx.execute_batch(include_str!(
                "../../../migrations/0006_session_environment.sql"
            ))?;
        }
        if version < 7 {
            tx.execute_batch(include_str!("../../../migrations/0007_conversations.sql"))?;
        }
        if version < 8 {
            tx.execute_batch(include_str!("../../../migrations/0008_session_archive.sql"))?;
        }
        if version < 9 {
            tx.execute_batch(include_str!(
                "../../../migrations/0009_reasoning_effort.sql"
            ))?;
        }
        if version < 10 {
            tx.execute_batch(include_str!(
                "../../../migrations/0010_ephemeral_sessions.sql"
            ))?;
        }
        if version < 11 {
            tx.execute_batch(include_str!(
                "../../../migrations/0011_session_title_source.sql"
            ))?;
        }
        if version < 12 {
            tx.execute_batch(include_str!(
                "../../../migrations/0012_session_resume_source.sql"
            ))?;
        }
        if version < 13 {
            tx.execute_batch(include_str!(
                "../../../migrations/0013_session_checkout.sql"
            ))?;
        }
        if version < 14 {
            tx.execute_batch(include_str!("../../../migrations/0014_preferences.sql"))?;
        }
        if version < 15 {
            tx.execute_batch(include_str!("../../../migrations/0015_agent_children.sql"))?;
        }
        if version < 16 {
            tx.execute_batch(include_str!(
                "../../../migrations/0016_session_agent_tools.sql"
            ))?;
        }
        if version < 17 {
            tx.execute_batch(include_str!("../../../migrations/0017_profile_models.sql"))?;
        }
        if version < 18 {
            tx.execute_batch(include_str!("../../../migrations/0018_profile_api.sql"))?;
        }
        if version < 19 {
            tx.execute_batch(include_str!(
                "../../../migrations/0019_resume_configuration.sql"
            ))?;
        }
        if version < 20 {
            tx.execute_batch(include_str!("../../../migrations/0020_session_preview.sql"))?;
        }
        if version < 21 {
            tx.execute_batch(include_str!(
                "../../../migrations/0021_endpoint_balances.sql"
            ))?;
        }
        if version < 22 {
            tx.execute_batch(include_str!(
                "../../../migrations/0022_profile_key_header.sql"
            ))?;
        }
        if version < 23 {
            tx.execute_batch(include_str!("../../../migrations/0023_isolated_tasks.sql"))?;
        }
        if version < 24 {
            tx.execute_batch(include_str!("../../../migrations/0024_agent_roles.sql"))?;
        }
        if version < 25 {
            tx.execute_batch(include_str!("../../../migrations/0025_worker_turns.sql"))?;
        }
        if version < 26 {
            tx.execute_batch(include_str!("../../../migrations/0026_ledger.sql"))?;
        }
        if version < 27 {
            tx.execute_batch(include_str!(
                "../../../migrations/0027_brain_deliveries.sql"
            ))?;
        }
        if version < 28 {
            tx.execute_batch(include_str!(
                "../../../migrations/0028_conversation_text.sql"
            ))?;
        }
        // Checked by column, not only by version: a database set back to an
        // earlier version keeps the columns it already has.
        if version < 29 {
            let has_stall = tx
                .prepare("SELECT 1 FROM pragma_table_info('tickets') WHERE name='stall'")?
                .exists([])?;
            if !has_stall {
                tx.execute_batch(include_str!("../../../migrations/0029_ticket_stalls.sql"))?;
            }
        }
        // Capture the endpoint settings for legacy M0 sessions once, before templates change.
        let legacy = {
            let mut stmt = tx.prepare("SELECT s.id,p.id FROM sessions s JOIN endpoint_profiles p ON p.id=s.endpoint_profile_id WHERE s.endpoint_snapshot IS NULL")?;
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>>>()?
        };
        for (id, profile_id) in legacy {
            let profile = tx.query_row(
                &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE id=?1"),
                [profile_id],
                profile_row,
            )?;
            let snapshot = serde_json::to_string(&profile).map_err(conversion_error)?;
            tx.execute(
                "UPDATE sessions SET endpoint_snapshot=?1 WHERE id=?2",
                params![snapshot, id],
            )?;
        }
        // Roles grew a verifier and a read-only reviewer. Decided by the table's own definition rather
        // than the version, so it holds whichever schema step lands first.
        let roles: String = tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='session_roles'",
            [],
            |row| row.get(0),
        )?;
        if !roles.contains("'reviewer'") {
            tx.execute_batch(
                "CREATE TABLE session_roles_next (
                    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                    role TEXT NOT NULL CHECK (role IN ('worker', 'brain', 'verifier', 'reviewer'))
                );
                INSERT INTO session_roles_next (session_id, role) SELECT session_id, role FROM session_roles;
                DROP TABLE session_roles;
                ALTER TABLE session_roles_next RENAME TO session_roles;",
            )?;
        }
        if version < 30
            && !tx
                .prepare(
                    "SELECT 1 FROM pragma_table_info('workspaces') WHERE name='internal_brain'",
                )?
                .exists([])?
        {
            tx.execute_batch(include_str!("../../../migrations/0030_global_brains.sql"))?;
        }
        if version < 31
            && !tx
                .prepare("SELECT 1 FROM pragma_table_info('tickets') WHERE name='base'")?
                .exists([])?
        {
            tx.execute_batch(include_str!("../../../migrations/0031_ticket_branches.sql"))?;
        }
        if version < 32
            && !tx
                .prepare("SELECT 1 FROM pragma_table_info('tickets') WHERE name='effort'")?
                .exists([])?
        {
            tx.execute_batch(include_str!("../../../migrations/0032_ticket_effort.sql"))?;
        }
        if version < 34
            && !tx
                .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='notes'")?
                .exists([])?
        {
            tx.execute_batch(include_str!("../../../migrations/0033_notes.sql"))?;
        }
        if version < 34
            && !tx
                .prepare("SELECT 1 FROM pragma_table_info('tickets') WHERE name='review_base'")?
                .exists([])?
        {
            tx.execute_batch(include_str!("../../../migrations/0034_ticket_review.sql"))?;
        }
        // Both feature branches wrote version 35. Apply both idempotent
        // migrations to either preview database before marking it version 36.
        if version < 36 {
            tx.execute_batch(include_str!(
                "../../../migrations/0035_brain_client_switches.sql"
            ))?;
            if !tx
                .prepare("SELECT 1 FROM pragma_table_info('notes') WHERE name='kind'")?
                .exists([])?
            {
                tx.execute_batch(
                    "ALTER TABLE notes ADD COLUMN kind TEXT NOT NULL DEFAULT 'preference';
                     UPDATE notes SET kind = CASE WHEN source='person' THEN 'preference' ELSE 'fact' END;",
                )?;
            }
            if !tx
                .prepare("SELECT 1 FROM pragma_table_info('notes') WHERE name='requirement_id'")?
                .exists([])?
            {
                tx.execute(
                    "ALTER TABLE notes ADD COLUMN requirement_id TEXT REFERENCES requirements(id) ON DELETE CASCADE",
                    [],
                )?;
            }
            tx.execute_batch(include_str!("../../../migrations/0036_memory.sql"))?;
        }
        // A standalone 0038 build can already be at 38 without the S9 schema.
        migrate_orchestration_refs(&tx)?;
        if !tx
            .prepare("SELECT 1 FROM pragma_table_info('tickets') WHERE name='delivery_report_id'")?
            .exists([])?
        {
            tx.execute_batch(include_str!(
                "../../../migrations/0038_ticket_delivery_report.sql"
            ))?;
        }
        if !tx
            .prepare(
                "SELECT 1 FROM pragma_table_info('tickets') WHERE name='review_report_confirmed'",
            )?
            .exists([])?
        {
            tx.execute_batch(
                "ALTER TABLE tickets ADD COLUMN review_report_confirmed INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(Self {
            connection: Mutex::new(connection),
            streaming: Mutex::new(std::collections::HashMap::new()),
        })
    }

    pub fn reconcile_after_restart(&self) -> Result<()> {
        self.reconcile_after_restart_keeping(&[])
    }

    /// As `reconcile_after_restart`, leaving `kept` running: terminals whose
    /// hosts outlived the server and have been attached to again.
    pub fn reconcile_after_restart_keeping(&self, kept: &[SessionId]) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let ids = {
            let mut statement=tx.prepare("SELECT id FROM sessions WHERE interaction_mode='structured' AND status IN ('running','starting','waiting')")?;
            statement
                .query_map([], |r| parse_uuid(r.get(0)?))?
                .collect::<Result<Vec<_>>>()?
        };
        for id in ids {
            conversations::append(&tx, id, serde_json::json!({"type":"exit"}))?;
        }
        let stopped = {
            let mut statement = tx.prepare(
                "SELECT id FROM sessions WHERE status IN ('running','starting','waiting')",
            )?;
            statement
                .query_map([], |r| parse_uuid(r.get(0)?))?
                .collect::<Result<Vec<_>>>()?
        };
        for id in stopped.into_iter().filter(|id| !kept.contains(id)) {
            tx.execute(
                "UPDATE sessions SET status='stopped', error='Server restarted; reconnect history is unavailable. Restart the CLI and use its native resume command.', updated_at=?1 WHERE id=?2",
                params![Utc::now().to_rfc3339(), id.to_string()],
            )?;
        }
        tx.execute(
            "UPDATE orchestration_objects SET state='uncertain' WHERE ref IN
             (SELECT ref FROM routed_messages WHERE delivery='dispatching')",
            [],
        )?;
        tx.execute(
            "UPDATE routed_messages SET delivery='uncertain', text='', status_reason='Server restarted during dispatch'
             WHERE delivery='dispatching'",
            [],
        )?;
        // A temporary session cannot outlive the process it was opened for, so
        // a restart clears it instead of leaving a stopped record behind. That
        // is the clutter the flag exists to avoid.
        tx.execute("DELETE FROM sessions WHERE ephemeral=1", [])?;
        tx.commit()?;
        Ok(())
    }
}
