//! Opening the database: bringing any older schema up to the current
//! version in one transaction, and settling what a restart left half-done.

use super::*;

pub(crate) const SCHEMA_VERSION: i64 = 54;

const S9_SQL: &str = include_str!("../../../migrations/0037_orchestration_refs.sql");
const DELIVERY_REPORT_SQL: &str =
    include_str!("../../../migrations/0038_ticket_delivery_report.sql");
/// Idempotent, so it runs on every open: a database another build already
/// marked 39 (or later work numbered the same) still gets the table.
const REPORT_ASKS_SQL: &str = include_str!("../../../migrations/0039_report_asks.sql");
/// Idempotent, so it runs on every open, like the report asks table.
const PROGRESS_NOTES_SQL: &str = include_str!("../../../migrations/0045_ticket_progress_notes.sql");
const REVIEW_CONFIRMATION_SQL: &str =
    "ALTER TABLE tickets ADD COLUMN review_report_confirmed INTEGER NOT NULL DEFAULT 0;";

const COLUMNS: &str = r#"SELECT name, type, "notnull", dflt_value, pk, hidden
    FROM pragma_table_xinfo(?1, 'main') ORDER BY cid"#;
const FOREIGN_KEYS: &str = r#"SELECT seq, "table", "from", "to", on_update, on_delete, match
    FROM pragma_foreign_key_list(?1, 'main') ORDER BY id, seq"#;
const INDEXES: &str = r#"SELECT name, "unique", origin, partial
    FROM pragma_index_list(?1, 'main') ORDER BY name"#;
const INDEX_COLUMNS: &str = r#"SELECT cid, name, "desc", coll, key
    FROM pragma_index_xinfo(?1, 'main') ORDER BY seqno"#;

type SchemaRows = Vec<Vec<rusqlite::types::Value>>;

fn schema_rows(connection: &Connection, sql: &str, name: &str) -> Result<SchemaRows> {
    let mut statement = connection.prepare(sql)?;
    let columns = statement.column_count();
    statement
        .query_map([name], |row| (0..columns).map(|i| row.get(i)).collect())?
        .collect()
}

fn verify_schema(
    migration: &str,
    object: &str,
    property: &str,
    actual: &SchemaRows,
    expected: &SchemaRows,
) -> Result<()> {
    if actual == expected {
        return Ok(());
    }
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!(
            "Incomplete {migration}: {object} {property} mismatch (expected {expected:?}, found {actual:?})"
        )),
    ))
}

fn migrate_orchestration_refs(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    const MIGRATION: &str = "S9 schema for migration 0037";
    const OBJECT: &str = "SELECT type, tbl_name, sql FROM main.sqlite_schema WHERE name=?1";
    let reference = Connection::open_in_memory()?;
    reference.pragma_update(None, "foreign_keys", "OFF")?;
    // The S9 backfill only needs empty copies of these pre-existing tables.
    for table in [
        "sessions",
        "requirements",
        "tickets",
        "agent_reports",
        "agent_children",
    ] {
        let sql: String = tx.query_row(
            "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=?1",
            [table],
            |row| row.get(0),
        )?;
        reference.execute_batch(&sql)?;
    }
    reference.execute_batch(S9_SQL)?;
    let mut statement = reference.prepare(
        "SELECT type, name FROM main.sqlite_schema
         WHERE name NOT LIKE 'sqlite!_%' ESCAPE '!'
           AND name NOT IN ('sessions', 'requirements', 'tickets', 'agent_reports', 'agent_children')
         ORDER BY name",
    )?;
    let objects = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>>>()?;
    let mut installed = false;
    for (_, name) in &objects {
        installed |= tx
            .prepare("SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE")?
            .exists([name])?;
    }
    if !installed {
        tx.execute_batch(S9_SQL)?;
    }
    // The REF preview ran the same SQL at version 35. Preserve its backfill
    // and persisted refs only after validating the complete schema.
    for (kind, name) in objects {
        if kind == "table" {
            for (property, query) in [
                ("columns", COLUMNS),
                ("foreign keys", FOREIGN_KEYS),
                ("indexes", INDEXES),
            ] {
                verify_schema(
                    MIGRATION,
                    &name,
                    property,
                    &schema_rows(tx, query, &name)?,
                    &schema_rows(&reference, query, &name)?,
                )?;
            }
            for index in schema_rows(&reference, INDEXES, &name)? {
                if let rusqlite::types::Value::Text(index) = &index[0] {
                    verify_schema(
                        MIGRATION,
                        index,
                        "index columns",
                        &schema_rows(tx, INDEX_COLUMNS, index)?,
                        &schema_rows(&reference, INDEX_COLUMNS, index)?,
                    )?;
                }
            }
        }
        // The original definitions also cover CHECK constraints, expression
        // indexes and predicates, and the bodies of views and triggers.
        verify_schema(
            MIGRATION,
            &name,
            "definition",
            &schema_rows(tx, OBJECT, &name)?,
            &schema_rows(&reference, OBJECT, &name)?,
        )?;
    }
    Ok(())
}

fn migrate_delivery_report(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    const MIGRATION: &str = "ticket delivery report schema for migration 0038";
    let reference = Connection::open_in_memory()?;
    reference.execute_batch("CREATE TABLE tickets (id TEXT PRIMARY KEY);")?;
    for (column, sql) in [
        ("delivery_report_id", DELIVERY_REPORT_SQL),
        ("review_report_confirmed", REVIEW_CONFIRMATION_SQL),
    ] {
        reference.execute_batch(sql)?;
        let columns = |db: &Connection| {
            schema_rows(
                db,
                r#"SELECT type, "notnull", dflt_value, pk, hidden
                   FROM pragma_table_xinfo('tickets', 'main') WHERE name=?1"#,
                column,
            )
        };
        if columns(tx)?.is_empty() {
            tx.execute_batch(sql)?;
        }
        verify_schema(
            MIGRATION,
            column,
            "column",
            &columns(tx)?,
            &columns(&reference)?,
        )?;
        let foreign_keys = |db: &Connection| {
            schema_rows(
                db,
                r#"WITH keys AS (SELECT * FROM pragma_foreign_key_list('tickets', 'main'))
                   SELECT seq, "table", "to", on_update, on_delete, match,
                          (SELECT count(*) FROM keys AS part WHERE part.id = keys.id)
                   FROM keys WHERE "from"=?1 ORDER BY id, seq"#,
                column,
            )
        };
        verify_schema(
            MIGRATION,
            column,
            "foreign keys",
            &foreign_keys(tx)?,
            &foreign_keys(&reference)?,
        )?;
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
        // Every streamed event is its own commit. In WAL mode NORMAL syncs at
        // checkpoints rather than on each commit: the database stays intact if
        // the process dies, and only the last commits can be lost to a power cut.
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        // Migrations always write. Take the write lock before reading the schema
        // so SQLite can wait for a competing writer instead of upgrading a snapshot.
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(rusqlite::Error::InvalidQuery);
        }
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
        // 0047 by column, ahead of its number: the backfill below reads
        // profiles with every column they have now.
        migrate_columns(
            &tx,
            include_str!("../../../migrations/0047_endpoint_disabled.sql"),
        )?;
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
            // Notes already in their later shape (0046: no source, kind or
            // requirement) take none of this.
            let old_notes = tx
                .prepare("SELECT 1 FROM pragma_table_info('notes') WHERE name='source'")?
                .exists([])?;
            if old_notes
                && !tx
                    .prepare("SELECT 1 FROM pragma_table_info('notes') WHERE name='kind'")?
                    .exists([])?
            {
                tx.execute_batch(
                    "ALTER TABLE notes ADD COLUMN kind TEXT NOT NULL DEFAULT 'preference';
                     UPDATE notes SET kind = CASE WHEN source='person' THEN 'preference' ELSE 'fact' END;",
                )?;
            }
            if old_notes
                && !tx
                    .prepare(
                        "SELECT 1 FROM pragma_table_info('notes') WHERE name='requirement_id'",
                    )?
                    .exists([])?
            {
                tx.execute(
                    "ALTER TABLE notes ADD COLUMN requirement_id TEXT REFERENCES requirements(id) ON DELETE CASCADE",
                    [],
                )?;
            }
            if old_notes {
                tx.execute(
                    "CREATE INDEX IF NOT EXISTS notes_requirement ON notes(requirement_id)",
                    [],
                )?;
            }
            tx.execute_batch(include_str!("../../../migrations/0036_memory.sql"))?;
        }
        // A standalone 0038 build can already be at 38 without the S9 schema.
        migrate_orchestration_refs(&tx)?;
        migrate_delivery_report(&tx)?;
        tx.execute_batch(REPORT_ASKS_SQL)?;
        migrate_columns(
            &tx,
            include_str!("../../../migrations/0040_review_follow_up.sql"),
        )?;
        migrate_session_stop_reason(&tx)?;
        migrate_columns(&tx, include_str!("../../../migrations/0042_risk_tiers.sql"))?;
        migrate_columns(
            &tx,
            include_str!("../../../migrations/0043_stall_recovery.sql"),
        )?;
        // 0044 adds a column and creates a table, so it runs whole, once.
        if !tx
            .prepare("SELECT 1 FROM pragma_table_info('tickets') WHERE name='routing'")?
            .exists([])?
        {
            tx.execute_batch(include_str!(
                "../../../migrations/0044_endpoint_routing.sql"
            ))?;
        }
        tx.execute_batch(PROGRESS_NOTES_SQL)?;
        // Notes alone; the brief and its tables go (0046). Checked by the
        // table it removes, so it runs once whatever version it starts from.
        if tx
            .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspace_briefs'")?
            .exists([])?
        {
            migrate_columns(
                &tx,
                "ALTER TABLE workspaces ADD COLUMN sensitive_paths TEXT NOT NULL DEFAULT '[]';",
            )?;
            tx.execute_batch(include_str!("../../../migrations/0046_notes_only.sql"))?;
        }
        migrate_columns(
            &tx,
            include_str!("../../../migrations/0048_review_light.sql"),
        )?;
        migrate_columns(&tx, include_str!("../../../migrations/0049_codex_fast.sql"))?;
        tx.execute_batch(include_str!(
            "../../../migrations/0050_ticket_worktrees.sql"
        ))?;
        migrate_columns(
            &tx,
            include_str!("../../../migrations/0051_ticket_machine.sql"),
        )?;
        tx.execute_batch(include_str!("../../../migrations/0052_remote_runs.sql"))?;
        tx.execute_batch(include_str!("../../../migrations/0053_remote_dispatch.sql"))?;
        migrate_columns(
            &tx,
            include_str!("../../../migrations/0054_remote_dispatch_resume.sql"),
        )?;
        migrate_ticket_release(&tx)?;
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

/// 0055, decided by the table's own definition, as the session roles are: an
/// earlier build can still open the database, and knows the deliverable too.
fn migrate_ticket_release(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let tickets: String = tx.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name='tickets'",
        [],
        |row| row.get(0),
    )?;
    if tickets.contains("'release'") {
        return Ok(());
    }
    let schema: i64 = tx.pragma_query_value(None, "schema_version", |row| row.get(0))?;
    tx.pragma_update(None, "writable_schema", "ON")?;
    let edited = tx.execute_batch(include_str!("../../../migrations/0055_ticket_release.sql"));
    tx.pragma_update(None, "writable_schema", "OFF")?;
    edited?;
    // Every connection, this one included, reads the definition again.
    tx.pragma_update(None, "schema_version", schema + 1)?;
    // A definition SQLite cannot read fails here, before anything is kept.
    tx.prepare("SELECT deliverable FROM tickets")?;
    Ok(())
}

/// 0041: left alone when the column is already there, as 0040 is.
fn migrate_session_stop_reason(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let present = tx
        .prepare("SELECT 1 FROM pragma_table_info('sessions') WHERE name='stop_reason'")?
        .exists([])?;
    if !present {
        tx.execute_batch(include_str!(
            "../../../migrations/0041_session_stop_reason.sql"
        ))?;
    }
    Ok(())
}

/// 0040 and 0042, one statement at a time: a column already there (from an
/// earlier build or another branch's schema) is left alone, so the step is
/// idempotent whatever version it starts from.
fn migrate_columns(tx: &rusqlite::Transaction<'_>, sql: &str) -> Result<()> {
    for statement in sql
        .split(';')
        .map(|statement| {
            statement
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|statement| !statement.trim().is_empty())
    {
        let words: Vec<&str> = statement.split_whitespace().collect();
        if let ["ALTER", "TABLE", table, "ADD", "COLUMN", column, ..] = words.as_slice() {
            // A table a later migration removed takes no columns any more.
            let table_exists = tx
                .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1")?
                .exists([table])?;
            if !table_exists {
                continue;
            }
            let present = tx
                .prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name=?2")?
                .exists([table, column])?;
            if present {
                continue;
            }
        }
        tx.execute_batch(&statement)?;
    }
    Ok(())
}
