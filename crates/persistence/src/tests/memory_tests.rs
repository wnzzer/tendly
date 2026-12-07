use super::*;

#[test]
fn notes_keep_their_content_and_scope() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("one", "/one").unwrap();
    let other = store.create_workspace("two", "/two").unwrap();

    let global = store
        .save_note(None, None, "Prefer plain English".into())
        .unwrap()
        .unwrap();
    let here = store
        .save_note(Some(workspace.id), None, "Release from main".into())
        .unwrap()
        .unwrap();
    assert_eq!(
        store.notes(None).unwrap()[0].content,
        "Prefer plain English"
    );
    assert_eq!(store.notes(Some(workspace.id)).unwrap()[0].id, here.id);
    assert!(store.notes(Some(other.id)).unwrap().is_empty());

    // Changed and removed only in its own scope.
    assert!(
        store
            .save_note(Some(other.id), Some(here.id), "Moved".into())
            .unwrap()
            .is_none()
    );
    let changed = store
        .save_note(
            Some(workspace.id),
            Some(here.id),
            "Release from release6".into(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(changed.content, "Release from release6");
    assert!(!store.remove_note(Some(workspace.id), global.id).unwrap());
    assert!(store.remove_note(None, global.id).unwrap());
    assert!(store.notes(None).unwrap().is_empty());
}

#[test]
fn sensitive_paths_belong_to_the_workspace() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("one", "/one").unwrap();
    assert!(store.sensitive_paths(workspace.id).unwrap().is_empty());
    let paths = vec!["migrations/".to_owned(), "crates/**/auth.rs".to_owned()];
    assert!(store.set_sensitive_paths(workspace.id, &paths).unwrap());
    assert_eq!(store.sensitive_paths(workspace.id).unwrap(), paths);
}

/// A database as 0.1.152 left it: notes with kinds, a workspace brief with
/// its revisions and sensitive paths, the client switch record, and endpoint
/// profiles without a context cap (0047).
fn as_version_45(connection: &rusqlite::Connection) {
    connection
        .execute_batch(
            "DROP TABLE notes;
             CREATE TABLE notes (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
                content TEXT NOT NULL,
                reason TEXT NOT NULL,
                source TEXT NOT NULL CHECK (source IN ('person', 'confirmed_inference')),
                updated_at TEXT NOT NULL,
                kind TEXT NOT NULL DEFAULT 'preference',
                requirement_id TEXT REFERENCES requirements(id) ON DELETE CASCADE
             );
             CREATE INDEX notes_workspace ON notes(workspace_id, updated_at);
             CREATE INDEX notes_requirement ON notes(requirement_id);
             CREATE TABLE workspace_briefs (
                workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
                directories TEXT NOT NULL DEFAULT '',
                verify TEXT NOT NULL DEFAULT '',
                constraints TEXT NOT NULL DEFAULT '',
                pitfalls TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL,
                updated_by TEXT NOT NULL,
                sensitive_paths TEXT NOT NULL DEFAULT '[]'
             );
             CREATE TABLE workspace_brief_revisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                directories TEXT NOT NULL, verify TEXT NOT NULL,
                constraints TEXT NOT NULL, pitfalls TEXT NOT NULL,
                actor TEXT NOT NULL, created_at TEXT NOT NULL,
                sensitive_paths TEXT NOT NULL DEFAULT '[]'
             );
             CREATE TABLE brain_client_switches (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL);
             ALTER TABLE workspaces DROP COLUMN sensitive_paths;
             ALTER TABLE endpoint_profiles DROP COLUMN context_cap;
             PRAGMA user_version=45;",
        )
        .unwrap();
}

#[test]
fn a_brief_becomes_notes_and_its_sensitive_paths_move_to_the_workspace() {
    let fixture = TempProfileDatabase::new();
    let (workspace, bare, profile) = {
        let store = Store::open(&fixture.path).unwrap();
        let workspace = store.create_workspace("fixture", "/fixture").unwrap().id;
        let bare = store.create_workspace("bare", "/bare").unwrap().id;
        let profile = ordinary_profile();
        store.create_endpoint_profile(&profile).unwrap();
        let connection = store.connection.lock().unwrap();
        as_version_45(&connection);
        connection
            .execute(
                "INSERT INTO notes (id, workspace_id, content, reason, source, kind, updated_at)
                 VALUES (?1, ?2, 'Keep the dock palette', 'Said so', 'person', 'decision', '2026-12-01T00:00:00Z')",
                params![Uuid::new_v4().to_string(), workspace.to_string()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO workspace_briefs
                    (workspace_id, directories, verify, constraints, pitfalls, updated_at, updated_by, sensitive_paths)
                 VALUES (?1, '', 'pnpm check', '', 'corepack enable first', '2026-12-02T00:00:00Z', 'person', '[\"migrations/\"]')",
                [workspace.to_string()],
            )
            .unwrap();
        (workspace, bare, profile.id)
    };
    // Opened twice: the second open finds the move already made, and 0047's
    // column already there.
    for _ in 0..2 {
        let store = Store::open(&fixture.path).unwrap();
        let upgraded = store.get_endpoint_profile(profile).unwrap().unwrap();
        assert_eq!(upgraded.context_cap, None);
        let mut notes: Vec<String> = store
            .notes(Some(workspace))
            .unwrap()
            .into_iter()
            .map(|note| note.content)
            .collect();
        notes.sort();
        assert_eq!(
            notes,
            [
                "Keep the dock palette",
                "Pitfalls: corepack enable first",
                "Verify: pnpm check",
            ]
        );
        assert_eq!(store.sensitive_paths(workspace).unwrap(), ["migrations/"]);
        assert!(store.sensitive_paths(bare).unwrap().is_empty());
        let connection = store.connection.lock().unwrap();
        for table in [
            "workspace_briefs",
            "workspace_brief_revisions",
            "brain_client_switches",
        ] {
            assert!(
                !connection
                    .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1")
                    .unwrap()
                    .exists([table])
                    .unwrap(),
                "{table}"
            );
        }
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, crate::migrations::SCHEMA_VERSION);
    }
}

#[test]
fn a_database_from_before_kinds_and_briefs_still_comes_forward() {
    let fixture = TempProfileDatabase::new();
    {
        let store = Store::open(&fixture.path).unwrap();
        let connection = store.connection.lock().unwrap();
        connection
            .execute_batch(
                "DROP TABLE notes;
                 CREATE TABLE notes (
                    id TEXT PRIMARY KEY NOT NULL,
                    workspace_id TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
                    content TEXT NOT NULL,
                    reason TEXT NOT NULL,
                    source TEXT NOT NULL CHECK (source IN ('person', 'confirmed_inference')),
                    updated_at TEXT NOT NULL
                 );
                 CREATE INDEX notes_workspace ON notes(workspace_id, updated_at);
                 ALTER TABLE workspaces DROP COLUMN sensitive_paths;
                 PRAGMA user_version=34;",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO notes (id, workspace_id, content, reason, source, updated_at)
                 VALUES (?1, NULL, 'Release from main', 'Recorded early', 'confirmed_inference', '2026-12-01T00:00:00Z')",
                [Uuid::new_v4().to_string()],
            )
            .unwrap();
    }
    let store = Store::open(&fixture.path).unwrap();
    assert_eq!(store.notes(None).unwrap()[0].content, "Release from main");
}
