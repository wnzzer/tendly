use super::*;
use tendly_domain::{NoteKind, Requirement, RequirementStatus, WorkspaceBrief};

fn requirement(store: &Store, workspace: WorkspaceId) -> Uuid {
    let brain = store
        .create_session(workspace, ProviderKind::ClaudeCode, "Brain")
        .unwrap();
    let now = Utc::now();
    let requirement = Requirement {
        id: Uuid::new_v4(),
        brain_session_id: brain.id,
        title: "Work".to_owned(),
        goal: "Ship it".to_owned(),
        priority: 0,
        status: RequirementStatus::Draft,
        acceptance: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    store.create_plan(&requirement, &[]).unwrap();
    requirement.id
}

fn note(
    store: &Store,
    workspace: Option<WorkspaceId>,
    content: &str,
    kind: NoteKind,
    requirement: Option<Uuid>,
) -> Note {
    store
        .save_note(
            workspace,
            None,
            NoteInput {
                content: content.to_owned(),
                reason: "The person said so".to_owned(),
                source: NoteSource::Person,
                kind,
                requirement_id: requirement,
            },
        )
        .unwrap()
        .unwrap()
}

#[test]
fn notes_keep_their_kind_requirement_and_scope() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("one", "/one").unwrap();
    let other = store.create_workspace("two", "/two").unwrap();
    let requirement = requirement(&store, workspace.id);

    let global = note(
        &store,
        None,
        "Prefer plain English",
        NoteKind::Preference,
        None,
    );
    let scoped = note(
        &store,
        Some(workspace.id),
        "Release from main",
        NoteKind::Fact,
        None,
    );
    let decided = note(
        &store,
        Some(workspace.id),
        "Use TSX for new panes",
        NoteKind::Decision,
        Some(requirement),
    );
    note(
        &store,
        Some(other.id),
        "Other repo",
        NoteKind::Pitfall,
        None,
    );

    let global_notes = store.notes(None).unwrap();
    assert_eq!(global_notes.len(), 1);
    assert_eq!(global_notes[0].id, global.id);
    assert_eq!(global_notes[0].input.kind, NoteKind::Preference);

    let workspace_notes = store.notes(Some(workspace.id)).unwrap();
    let contents: Vec<&str> = workspace_notes
        .iter()
        .map(|note| note.input.content.as_str())
        .collect();
    assert!(contents.contains(&"Release from main"));
    assert!(contents.contains(&"Use TSX for new panes"));
    assert!(!contents.contains(&"Other repo"), "scope stays separate");
    let decided = workspace_notes
        .iter()
        .find(|note| note.id == decided.id)
        .unwrap();
    assert_eq!(decided.input.kind, NoteKind::Decision);
    assert_eq!(decided.input.requirement_id, Some(requirement));

    // A note keeps its scope when it is changed, and only there.
    let changed = store
        .save_note(
            Some(workspace.id),
            Some(scoped.id),
            NoteInput {
                content: "Release from release6".to_owned(),
                reason: "Updated".to_owned(),
                source: NoteSource::Person,
                kind: NoteKind::Fact,
                requirement_id: None,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(changed.input.content, "Release from release6");
    assert!(
        store
            .save_note(
                Some(other.id),
                Some(scoped.id),
                NoteInput {
                    content: "Wrong scope".to_owned(),
                    reason: "Updated".to_owned(),
                    source: NoteSource::Person,
                    kind: NoteKind::Fact,
                    requirement_id: None,
                },
            )
            .unwrap()
            .is_none(),
        "a note in another scope is not touched"
    );
}

#[test]
fn a_brief_round_trips_with_a_bounded_audit_trail() {
    let store = Store::open(":memory:").unwrap();
    let workspace = store.create_workspace("fixture", "/fixture").unwrap();
    assert!(store.brief(workspace.id).unwrap().is_none());

    let body = WorkspaceBrief {
        directories: "src/, website/".to_owned(),
        verify: "pnpm check".to_owned(),
        constraints: "Never switch branches in the main checkout".to_owned(),
        pitfalls: "Jump host only answers on the office network".to_owned(),
        sensitive_paths: vec!["migrations/".to_owned(), "*.proto".to_owned()],
    };
    let saved = store.save_brief(workspace.id, &body, "person").unwrap();
    assert_eq!(saved.body, body);

    let read = store.brief(workspace.id).unwrap().unwrap();
    assert_eq!(read.body, body);
    assert_eq!(read.updated_by, "person");

    for index in 0..REVISIONS_KEPT + 3 {
        let body = WorkspaceBrief {
            verify: format!("pnpm check {index}"),
            ..body.clone()
        };
        store.save_brief(workspace.id, &body, "brain:abc").unwrap();
    }
    let revisions = store.brief_revisions(workspace.id, 100).unwrap();
    assert_eq!(revisions.len(), REVISIONS_KEPT, "older versions are pruned");
    assert_eq!(
        revisions[0].body.verify,
        format!("pnpm check {}", REVISIONS_KEPT + 2)
    );
    assert_eq!(revisions[0].actor, "brain:abc");
    assert_eq!(
        store.brief(workspace.id).unwrap().unwrap().body.verify,
        format!("pnpm check {}", REVISIONS_KEPT + 2)
    );
}

#[test]
fn a_legacy_note_and_database_are_brought_forward_without_losing_anything() {
    let fixture = TempProfileDatabase::new();
    let workspace;
    {
        let store = Store::open(&fixture.path).unwrap();
        workspace = store.create_workspace("fixture", "/fixture").unwrap();
        let connection = store.connection.lock().unwrap();
        for (content, source) in [
            ("Keep the dock palette", "person"),
            ("Release from main", "confirmed_inference"),
        ] {
            connection
                .execute(
                    "INSERT INTO notes
                        (id, workspace_id, content, reason, source, kind, requirement_id, updated_at)
                     VALUES (?1, NULL, ?2, 'Recorded before kinds existed', ?3, 'preference', NULL, '2026-12-01T00:00:00Z')",
                    params![Uuid::new_v4().to_string(), content, source],
                )
                .unwrap();
        }
        // As a database from before this schema: no kinds, no briefs.
        connection
            .execute_batch(
                "DROP INDEX notes_requirement;
                 ALTER TABLE notes DROP COLUMN requirement_id;
                 ALTER TABLE notes DROP COLUMN kind;
                 DROP TABLE workspace_brief_revisions;
                 DROP TABLE workspace_briefs;
                 DROP TABLE brain_client_switches;
                 PRAGMA user_version=34;",
            )
            .unwrap();
    }
    let store = Store::open(&fixture.path).unwrap();
    let notes = store.notes(None).unwrap();
    let kind_of = |content: &str| {
        notes
            .iter()
            .find(|note| note.input.content == content)
            .unwrap()
            .input
            .kind
    };
    assert_eq!(kind_of("Keep the dock palette"), NoteKind::Preference);
    assert_eq!(kind_of("Release from main"), NoteKind::Fact);
    assert!(
        notes.iter().all(|note| note.input.requirement_id.is_none()),
        "old rows carry no requirement"
    );
    assert!(store.brief(workspace.id).unwrap().is_none());
    store
        .save_brief(workspace.id, &WorkspaceBrief::default(), "person")
        .unwrap();
    assert!(store.brief(workspace.id).unwrap().is_some());
}

#[test]
fn either_version_35_preview_gains_the_missing_schema_and_keeps_its_data() {
    for has_memory in [false, true] {
        let fixture = TempProfileDatabase::new();
        let workspace;
        let session;
        {
            let store = Store::open(&fixture.path).unwrap();
            workspace = store.create_workspace("fixture", "/fixture").unwrap();
            session = store
                .create_session(workspace.id, ProviderKind::ClaudeCode, "Brain")
                .unwrap();
            if has_memory {
                let brief = WorkspaceBrief {
                    verify: "pnpm check".into(),
                    ..WorkspaceBrief::default()
                };
                store.save_brief(workspace.id, &brief, "person").unwrap();
                note(
                    &store,
                    Some(workspace.id),
                    "Keep this",
                    NoteKind::Decision,
                    None,
                );
            }
            let connection = store.connection.lock().unwrap();
            if has_memory {
                connection
                    .execute("DROP TABLE brain_client_switches", [])
                    .unwrap();
            } else {
                connection
                    .execute(
                        "INSERT INTO brain_client_switches (session_id, from_provider, to_provider, by, result, at)
                         VALUES (?1, 'codex', 'claude_code', 'person', 'switched', '2026-12-01T00:00:00Z')",
                        [session.id.to_string()],
                    )
                    .unwrap();
                connection
                    .execute_batch(
                        "DROP INDEX notes_requirement;
                         ALTER TABLE notes DROP COLUMN requirement_id;
                         ALTER TABLE notes DROP COLUMN kind;
                         DROP TABLE workspace_brief_revisions;
                         DROP TABLE workspace_briefs;",
                    )
                    .unwrap();
            }
            connection.pragma_update(None, "user_version", 35).unwrap();
        }
        for _ in 0..2 {
            let store = Store::open(&fixture.path).unwrap();
            let switches: i64 = store
                .connection
                .lock()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM brain_client_switches WHERE session_id=?1",
                    [session.id.to_string()],
                    |row| row.get(0),
                )
                .unwrap();
            let brief = store.brief(workspace.id).unwrap();
            if has_memory {
                assert_eq!(switches, 0);
                assert_eq!(brief.unwrap().body.verify, "pnpm check");
                assert_eq!(store.brief_revisions(workspace.id, 10).unwrap().len(), 1);
                assert_eq!(
                    store.notes(Some(workspace.id)).unwrap()[0].input.kind,
                    NoteKind::Decision
                );
            } else {
                assert_eq!(switches, 1);
                assert!(brief.is_none());
                assert!(store.notes(Some(workspace.id)).unwrap().is_empty());
            }
        }
    }
}
