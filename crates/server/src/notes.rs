//! What Tendly remembers for the person and for a workspace: preferences,
//! confirmed decisions, workspace facts and known pitfalls.
//!
//! The brain records them with `tendly_note`; a worker may list them but not
//! write. At launch each brain gets the notes of its workspaces, and every
//! worker gets the ones that apply to its requirement, so a decision the
//! person made once does not have to be repeated in each ticket.

use crate::agent::{Caller, tool};
use crate::agent_roles::role_of;
use crate::{ApiError, AppState, db};
use serde::Deserialize;
use serde_json::{Value, json};
use tendly_domain::{AgentRole, NoteKind, RequirementId, SessionId, WorkspaceId, truncate_bytes};
use tendly_persistence::{Note, NoteInput, NoteSource, Store};
use uuid::Uuid;

const BUDGET: usize = 4096;
/// How much of its applicable notes a worker's first message carries.
pub(crate) const WORKER_BUDGET: usize = 900;
/// The most notes a worker's first message lists.
const WORKER_NOTES: usize = 12;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    List,
    Add {
        #[serde(flatten)]
        input: NoteInput,
    },
    Update {
        id: Uuid,
        #[serde(flatten)]
        input: NoteInput,
    },
    Remove {
        id: Uuid,
    },
}

impl Action {
    fn writes(&self) -> bool {
        !matches!(self, Self::List)
    }
}

#[derive(Deserialize)]
struct Request {
    workspace_id: Option<WorkspaceId>,
    #[serde(flatten)]
    action: Action,
}

pub(crate) fn tool_definition() -> Value {
    tool(
        "tendly_note",
        "List, add, update or remove what Tendly remembers: preferences and decisions the person stated (source person), and workspace facts or pitfalls the person confirmed (source confirmed_inference, or person). Give kind and, for a decision about one requirement, its requirement_id. Omit workspace_id for global scope. Update and remove require id. Never record a secret.",
        json!({
            "type": "object",
            "properties": {
                "action": {"enum":["list","add","update","remove"]},
                "workspace_id": {"type":"string","format":"uuid"},
                "requirement_id": {"type":"string","format":"uuid"},
                "id": {"type":"string","format":"uuid"},
                "content": {"type":"string"},
                "reason": {"type":"string"},
                "source": {"enum":["person","confirmed_inference"]},
                "kind": {"enum":["preference","decision","fact","pitfall"]}
            },
            "required": ["action"],
            "additionalProperties": false
        }),
    )
}

pub(crate) async fn call(
    state: &AppState,
    caller: Caller,
    arguments: &Value,
) -> Result<Value, ApiError> {
    let request: Request = serde_json::from_value(arguments.clone())
        .map_err(|error| ApiError::bad(error.to_string()))?;
    let workspace = request.workspace_id;
    if let Some(id) = workspace
        && !db(state, move |store| {
            Ok(store
                .list_workspaces()?
                .iter()
                .any(|workspace| workspace.id == id))
        })
        .await?
    {
        return Err(ApiError::missing("Workspace"));
    }
    // A worker reads the notes that apply to its work; the brain decides what
    // is worth keeping.
    if role_of(state, caller).await? == Some(AgentRole::Worker) {
        let Caller::Session(session) = caller else {
            return Err(ApiError::bad("Only a session Tendly launched reads notes"));
        };
        if request.action.writes() {
            return Err(ApiError::bad("Only the coordinating session writes notes"));
        }
        if let Some(id) = workspace
            && db(state, move |store| {
                Ok(store
                    .get_session(session)?
                    .is_some_and(|session| session.workspace_id != id))
            })
            .await?
        {
            return Err(ApiError::bad(
                "A worker reads only its own workspace's notes",
            ));
        }
    }
    match request.action {
        Action::List => Ok(json!(db(state, move |store| store.notes(workspace)).await?)),
        Action::Add { input } => save(state, workspace, None, input).await,
        Action::Update { id, input } => save(state, workspace, Some(id), input).await,
        Action::Remove { id } => {
            if !db(state, move |store| store.remove_note(workspace, id)).await? {
                return Err(ApiError::missing("Note"));
            }
            Ok(json!({"removed": id}))
        }
    }
}

async fn save(
    state: &AppState,
    workspace: Option<WorkspaceId>,
    id: Option<Uuid>,
    mut input: NoteInput,
) -> Result<Value, ApiError> {
    input.content = input.content.trim().to_owned();
    input.reason = input.reason.trim().to_owned();
    if input.content.is_empty()
        || input.content.chars().count() > 500
        || input.content.contains(['\r', '\n'])
    {
        return Err(ApiError::bad(
            "Content must be one line of 1–500 characters",
        ));
    }
    if input.reason.is_empty() || input.reason.chars().count() > 2000 {
        return Err(ApiError::bad("Reason must be 1–2000 characters"));
    }
    if tendly_domain::contains_secret(&input.content)
        || tendly_domain::contains_secret(&input.reason)
    {
        return Err(ApiError::bad(
            "A note never carries a secret; record where the credential lives instead",
        ));
    }
    // A preference or a decision is the person's own, not something the brain
    // inferred: only `person` may say one.
    if input.kind.needs_the_person() && input.source != NoteSource::Person {
        return Err(ApiError::bad(format!(
            "A {} is recorded only with source person; an observation the person confirmed is kind fact or pitfall",
            input.kind.as_str()
        )));
    }
    if let Some(requirement) = input.requirement_id {
        check_requirement(state, workspace, requirement).await?;
    }
    let note = db(state, move |store| store.save_note(workspace, id, input))
        .await?
        .ok_or_else(|| ApiError::missing("Note"))?;
    Ok(json!(note))
}

/// A note about one requirement belongs to a workspace that requirement uses,
/// so it is injected where it applies and nowhere else.
async fn check_requirement(
    state: &AppState,
    workspace: Option<WorkspaceId>,
    requirement: RequirementId,
) -> Result<(), ApiError> {
    let Some(workspace) = workspace else {
        return Err(ApiError::bad(
            "A note about one requirement needs the workspace it belongs to",
        ));
    };
    let Some(record) = db(state, move |store| store.requirement(requirement)).await? else {
        return Err(ApiError::missing("Requirement"));
    };
    let tickets = db(state, move |store| store.tickets_of(requirement)).await?;
    let workspace_id = workspace.to_string();
    let at_requirement = record
        .acceptance
        .iter()
        .any(|condition| condition.workspace.as_deref() == Some(workspace_id.as_str()));
    if !tickets.is_empty()
        && !at_requirement
        && !tickets
            .iter()
            .any(|ticket| ticket.workspace_id == workspace)
    {
        return Err(ApiError::bad(
            "That requirement has no work in this workspace",
        ));
    }
    Ok(())
}

pub(crate) fn instructions(
    store: &Store,
    brain: SessionId,
) -> Result<String, tendly_persistence::DbError> {
    let mut notes = store.notes(None)?;
    for id in store.brain_note_workspaces(brain)? {
        notes.extend(store.notes(Some(id))?);
    }
    let mut prompt = render(&notes);
    prompt.push_str(&crate::brief::instructions(store, brain)?);
    Ok(prompt)
}

fn render(notes: &[Note]) -> String {
    const HEADER: &str = "\n\nRemembered preferences and decisions (JSON records, scoped by workspace_id; null is global):\n";
    const HINT: &str = "Use tendly_note with action=list for the full records, passing workspace_id for workspace notes.\n";
    if notes.is_empty() {
        return String::new();
    }
    let mut prompt = HEADER.to_owned();
    for note in notes {
        let line = json!(note).to_string();
        if prompt.len() + line.len() + 1 > BUDGET {
            prompt = HEADER.to_owned();
            prompt.push_str(HINT);
            for note in notes {
                let title = note.input.content.chars().take(80).collect::<String>();
                let line = json!({
                    "title": title,
                    "kind": note.input.kind.as_str(),
                    "workspace_id": note.workspace_id,
                })
                .to_string();
                if prompt.len() + line.len() + 1 > BUDGET {
                    break;
                }
                prompt.push_str(&line);
                prompt.push('\n');
            }
            return prompt;
        }
        prompt.push_str(&line);
        prompt.push('\n');
    }
    prompt
}

/// The notes that apply to one ticket, for its worker's first message: the
/// global and workspace ones, plus this requirement's. Only records that pass
/// the confirmation rule are injected, and anything that looks like a secret
/// is left out even if an older row holds it.
pub(crate) fn worker_text(
    store: &Store,
    requirement: RequirementId,
    workspace: WorkspaceId,
) -> Result<Option<String>, tendly_persistence::DbError> {
    let mut notes = store.notes(None)?;
    notes.extend(store.notes(Some(workspace))?);
    let mut notes = notes
        .into_iter()
        .filter(|note| note.input.requirement_id.is_none_or(|id| id == requirement))
        .filter(|note| {
            !note.input.kind.needs_the_person() || note.input.source == NoteSource::Person
        })
        .filter(|note| note.input.requirement_id.is_none() || note.workspace_id == Some(workspace))
        .filter(|note| !tendly_domain::contains_secret(&note.input.content))
        .collect::<Vec<_>>();
    if notes.is_empty() {
        return Ok(None);
    }
    // A decision about this requirement first, then the pitfalls that cost
    // time, then the facts, then preferences; a requirement's own note before
    // the workspace's.
    notes.sort_by_key(|note| {
        (
            match note.input.kind {
                NoteKind::Decision => 0,
                NoteKind::Pitfall => 1,
                NoteKind::Fact => 2,
                NoteKind::Preference => 3,
            },
            note.input.requirement_id.is_none(),
            note.id,
        )
    });
    let header = "Already decided or known for this work (recorded by the person; more with tendly_note action=list):\n";
    let mut text = header.to_owned();
    let mut listed = 0;
    let mut omitted = false;
    for note in &notes {
        if listed >= WORKER_NOTES {
            omitted = true;
            break;
        }
        let line = format!("- {}: {}\n", note.input.kind.as_str(), note.input.content);
        if text.len() + line.len() > WORKER_BUDGET {
            omitted = true;
            break;
        }
        text.push_str(&line);
        listed += 1;
    }
    if omitted {
        text.push_str("- more records: tendly_note action=list\n");
    }
    let text = truncate_bytes(&text, WORKER_BUDGET).to_owned();
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tendly_domain::{ProviderKind, Requirement, RequirementStatus};

    fn fixture(store: &Store) -> (WorkspaceId, WorkspaceId, Requirement, Requirement) {
        let workspace = store.create_workspace("one", "/one").unwrap();
        let other = store.create_workspace("two", "/two").unwrap();
        let brain = store
            .create_session(workspace.id, ProviderKind::Codex, "Brain")
            .unwrap();
        let requirement = |title: &str| Requirement {
            id: Uuid::new_v4(),
            brain_session_id: brain.id,
            title: title.to_owned(),
            goal: "Ship it".to_owned(),
            priority: 0,
            status: RequirementStatus::Draft,
            acceptance: Vec::new(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let first = requirement("First");
        let second = requirement("Second");
        store.create_plan(&first, &[]).unwrap();
        store.create_plan(&second, &[]).unwrap();
        (workspace.id, other.id, first, second)
    }

    fn note(
        store: &Store,
        workspace: Option<WorkspaceId>,
        content: &str,
        kind: NoteKind,
        source: NoteSource,
        requirement: Option<RequirementId>,
    ) {
        store
            .save_note(
                workspace,
                None,
                NoteInput {
                    content: content.to_owned(),
                    reason: "Because".to_owned(),
                    source,
                    kind,
                    requirement_id: requirement,
                },
            )
            .unwrap();
    }

    #[test]
    fn worker_notes_are_relevant_confirmed_and_free_of_secrets() {
        let store = Store::open(":memory:").unwrap();
        let (workspace, other, first, second) = fixture(&store);
        note(
            &store,
            Some(workspace),
            "Use TSX for new panes",
            NoteKind::Decision,
            NoteSource::Person,
            Some(first.id),
        );
        note(
            &store,
            Some(workspace),
            "Jump host is on the office network",
            NoteKind::Pitfall,
            NoteSource::ConfirmedInference,
            None,
        );
        note(
            &store,
            None,
            "Reply in Chinese",
            NoteKind::Preference,
            NoteSource::Person,
            None,
        );
        // Not this worker's work.
        note(
            &store,
            Some(workspace),
            "Another requirement's decision",
            NoteKind::Decision,
            NoteSource::Person,
            Some(second.id),
        );
        note(
            &store,
            Some(other),
            "Another workspace's fact",
            NoteKind::Fact,
            NoteSource::Person,
            None,
        );
        // Rows that break the confirmation rule or carry a secret are not
        // injected, even if an older version wrote them.
        note(
            &store,
            Some(workspace),
            "An inference dressed as a preference",
            NoteKind::Preference,
            NoteSource::ConfirmedInference,
            None,
        );
        note(
            &store,
            Some(workspace),
            "Deploy key is ghp_abcdefghijklmnopqrst",
            NoteKind::Fact,
            NoteSource::Person,
            None,
        );

        let text = worker_text(&store, first.id, workspace).unwrap().unwrap();
        assert!(text.contains("decision: Use TSX for new panes"), "{text}");
        assert!(
            text.contains("pitfall: Jump host is on the office network"),
            "{text}"
        );
        assert!(text.contains("preference: Reply in Chinese"), "{text}");
        for absent in [
            "Another requirement's decision",
            "Another workspace's fact",
            "dressed as a preference",
            "ghp_",
        ] {
            assert!(!text.contains(absent), "{absent} in {text}");
        }
        assert!(text.len() <= WORKER_BUDGET);

        // A workspace pitfall is reused by the next requirement in it.
        let later = worker_text(&store, second.id, workspace).unwrap().unwrap();
        assert!(
            later.contains("Jump host is on the office network"),
            "{later}"
        );
        assert!(!later.contains("Use TSX for new panes"), "{later}");

        let other_workspace = worker_text(&store, first.id, other).unwrap().unwrap();
        assert!(other_workspace.contains("Another workspace's fact"));
        assert!(!other_workspace.contains("Use TSX for new panes"));

        let quiet = Store::open(":memory:").unwrap();
        let (workspace, _other, requirement, _second) = fixture(&quiet);
        assert!(
            worker_text(&quiet, requirement.id, workspace)
                .unwrap()
                .is_none(),
            "nothing recorded, nothing injected"
        );
    }

    #[test]
    fn worker_notes_stay_within_their_budget_and_point_at_the_full_list() {
        let store = Store::open(":memory:").unwrap();
        let (workspace, _other, requirement, _second) = fixture(&store);
        for index in 0..20 {
            note(
                &store,
                Some(workspace),
                &format!("{index} {}", "很长的坑".repeat(60)),
                NoteKind::Pitfall,
                NoteSource::Person,
                None,
            );
        }
        let text = worker_text(&store, requirement.id, workspace)
            .unwrap()
            .unwrap();
        assert!(text.len() <= WORKER_BUDGET, "{}", text.len());
        assert!(text.contains("more records"), "{text}");
        assert!(text.lines().count() <= WORKER_NOTES + 2, "{text}");
    }

    #[test]
    fn instruction_budget_switches_to_titles_and_a_list_hint() {
        let make_note = |reason: String| Note {
            id: Uuid::new_v4(),
            workspace_id: None,
            input: NoteInput {
                content: "优先使用暖色".to_owned(),
                reason,
                source: NoteSource::Person,
                kind: NoteKind::Preference,
                requirement_id: None,
            },
            updated_at: "2026-12-03T00:00:00Z".to_owned(),
        };
        let full = render(&[make_note("Confirmed by the owner".into())]);
        assert!(full.contains("Confirmed by the owner"));
        assert!(full.contains("\"source\":\"person\""));
        assert!(full.contains("\"kind\":\"preference\""));

        let many = (0..300)
            .map(|_| make_note("原因".repeat(1000)))
            .collect::<Vec<_>>();
        let compact = render(&many);
        assert!(compact.len() <= BUDGET);
        assert!(compact.contains("优先使用暖色"));
        assert!(compact.contains("action=list"));
        assert!(!compact.contains("\"reason\""));
    }
}
