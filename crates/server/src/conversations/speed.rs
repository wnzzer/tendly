//! One control for a Codex session and its current ticket, if any.
use super::*;
use crate::codex_chat::{SharedSpeed, Speed};
use crate::ticket_models::FastTier;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    fast: bool,
    configuration_revision: u64,
    ticket_id: Option<tendly_domain::TicketId>,
}

#[derive(Serialize)]
pub(super) struct Status {
    #[serde(flatten)]
    speed: Speed,
    busy: bool,
    configuration_revision: u64,
}

fn codex_chat(session: &Session) -> bool {
    session.provider == ProviderKind::Codex
        && session.interaction_mode == InteractionMode::Structured
}

fn api_profile<'a>(
    state: &AppState,
    session: &'a Session,
) -> Option<&'a tendly_domain::EndpointProfile> {
    session
        .endpoint_snapshot
        .as_ref()
        .filter(|profile| crate::model_catalog::codex_api(state, profile))
}

/// What is remembered of a session's API endpoint, for a turn that may start
/// before the control is read. A launch holds the operations lock, so nothing
/// is asked here.
pub(super) fn recall_endpoint(state: &AppState, session: &Session, speed: &SharedSpeed) {
    if let Some(profile) = api_profile(state, session) {
        let endpoint = crate::ticket_models::known_options(state, profile).endpoint_fast(profile);
        speed.lock().expect("Codex speed").set_endpoint(endpoint);
    }
}

/// Asks a session's API endpoint what it says of Fast. Once a run: a list that
/// cannot be read is not waited for again.
async fn ask_endpoint(state: &AppState, session: &Session, speed: &SharedSpeed) {
    let Some(profile) = api_profile(state, session) else {
        return;
    };
    if speed.lock().expect("Codex speed").endpoint_asked {
        return;
    }
    let endpoint = crate::ticket_models::options(state, profile)
        .await
        .endpoint_fast(profile);
    let mut speed = speed.lock().expect("Codex speed");
    speed.endpoint_asked = true;
    speed.set_endpoint(endpoint);
}

fn live(runtime: &ChatRuntime, configuration_revision: u64) -> Status {
    Status {
        speed: runtime.speed.lock().expect("Codex speed").clone(),
        busy: !runtime.idle(),
        configuration_revision,
    }
}

async fn status(state: &AppState, session: &Session) -> Result<Status> {
    let id = session.id;
    let configuration_revision = session.configuration_revision;
    // A socket can see the configuration boundary before the pane receives
    // the new provider. Report the control as unavailable during that gap.
    if !codex_chat(session) {
        return Ok(Status {
            speed: Speed {
                supported: Some(false),
                ..Speed::default()
            },
            busy: false,
            configuration_revision,
        });
    }
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        ask_endpoint(state, session, &runtime.speed).await;
        return Ok(live(&runtime, configuration_revision));
    }
    let tier = if let Some(profile) = &session.endpoint_snapshot {
        crate::ticket_models::options(state, profile)
            .await
            .fast(profile.model.as_deref())
    } else {
        FastTier::No
    };
    let fast = db(state, move |s| s.codex_fast(id)).await?;
    Ok(Status {
        speed: Speed {
            fast,
            supported: Some(tier != FastTier::No),
            unstated: tier == FastTier::Unstated,
            ..Speed::default()
        },
        busy: false,
        configuration_revision,
    })
}

pub(super) async fn read(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
) -> Result<Json<Status>> {
    let session = session_record(&state, id).await?;
    status(&state, &session).await.map(Json)
}

pub(super) async fn set(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(input): Json<Choice>,
) -> Result<Json<Status>> {
    // Never hold operations or the ledger lock while probing a stopped client.
    let session = session_record(&state, id).await?;
    let mut view = status(&state, &session).await?;
    let _operations = state.operations.lock().await;
    brain_switch::ensure_available(&state, id)?;
    let current = session_record(&state, id).await?;
    if !codex_chat(&current) {
        return Err(ApiError::bad("Speed is only available in Codex chat."));
    }
    if input.configuration_revision != current.configuration_revision
        || session.configuration_revision != current.configuration_revision
    {
        return Err(ApiError::conflict(
            "The endpoint changed. Refresh before choosing a speed.",
        ));
    }
    let runtime = state.chats.get(id).filter(|r| r.running());
    if let Some(runtime) = &runtime {
        view = live(runtime, current.configuration_revision);
    }
    if input.fast && view.speed.supported != Some(true) {
        return Err(ApiError::bad(if view.speed.unknown_model {
            "Codex does not know this model and leaves Fast out of its requests. Choose Standard."
        } else {
            "This Codex client or model does not advertise Fast. Choose Standard."
        }));
    }
    let _change = crate::orchestrator::CHANGES.lock().await;
    if let Some(ticket) = input.ticket_id
        && !db(&state, move |s| s.ticket(ticket))
            .await?
            .is_some_and(|t| {
                t.session_id == Some(id) && t.stage != tendly_domain::TicketStage::Queued
            })
    {
        return Err(ApiError::conflict(
            "The ticket changed workers. Refresh it first.",
        ));
    }
    db(&state, move |s| s.set_codex_fast(id, input.fast)).await?;
    if let Some(runtime) = runtime {
        runtime.speed.lock().expect("Codex speed").fast = input.fast;
        view = live(&runtime, current.configuration_revision);
    } else {
        view.speed.fast = input.fast;
    }
    state
        .chats
        .publish(id, json!({"type":"codex_speed_changed"}));
    Ok(Json(view))
}
