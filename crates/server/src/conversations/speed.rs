//! One control for a Codex session and its current ticket, if any.
use super::*;
use crate::codex_chat::{Ask, SharedSpeed, Speed, Unsent};
use crate::ticket_models::{EndpointFast, FastTier};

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
    /// Why the last turn was Standard though Fast was chosen for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    unsent: Option<Unsent>,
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

/// What a session's API endpoint is judged by for as long as it runs, and how
/// its list is read for a turn that finds none. A launch holds the operations
/// lock, so nothing is asked here.
pub(super) fn endpoint(state: &AppState, session: &Session, speed: &SharedSpeed) -> Option<Ask> {
    let profile = api_profile(state, session)?.clone();
    speed
        .lock()
        .expect("Codex speed")
        .set_endpoint(EndpointFast::new(state, &profile));
    let state = state.clone();
    Some(Arc::new(move || {
        let (state, profile) = (state.clone(), profile.clone());
        Box::pin(async move {
            let _ = crate::model_catalog::discover_cached(&state, &profile).await;
        })
    }))
}

/// How soon a list that could not be read is asked for again by the control.
const ASK_AGAIN: Duration = Duration::from_secs(30);

/// Has a running session's endpoint list read, or read again once it is due.
/// One that is there is never waited for.
async fn ask_endpoint(state: &AppState, session: &Session, speed: &SharedSpeed) {
    let Some(profile) = api_profile(state, session) else {
        return;
    };
    {
        let mut speed = speed.lock().expect("Codex speed");
        if speed.endpoint.as_ref().is_some_and(EndpointFast::unread) {
            if speed.asked_at.is_some_and(|at| at.elapsed() < ASK_AGAIN) {
                return;
            }
            speed.asked_at = Some(Instant::now());
        }
    }
    let _ = crate::model_catalog::discover_cached(state, profile).await;
}

fn live(runtime: &ChatRuntime, configuration_revision: u64) -> Status {
    let mut speed = runtime.speed.lock().expect("Codex speed");
    speed.settle();
    Status {
        speed: speed.clone(),
        unsent: None,
        busy: !runtime.idle(),
        configuration_revision,
    }
}

/// The reason in the last turn's record, if it has one.
fn unsent(record: Option<&Value>) -> Option<Unsent> {
    serde_json::from_value(record?["reason"].clone()).ok()
}

/// What a client said of a model it was run with, while it still holds: the
/// same model, and the same version of the client where both are known. A
/// changed endpoint starts a new conversation, which has no record.
fn still_unsent(record: &Value, model: Option<&str>, installed: Option<&str>) -> Option<Unsent> {
    let reason = unsent(Some(record))
        .filter(|reason| matches!(reason, Unsent::UnknownModel | Unsent::ClientModel))?;
    let same = |key: &str, now: Option<&str>| {
        now.is_none_or(|now| record[key].as_str().is_none_or(|then| then == now))
    };
    (same("model", model) && same("client", installed)).then_some(reason)
}

/// Why a session's last turn was Standard though Fast is chosen for it, for
/// whoever coordinates it. Nothing when the turn used what was chosen.
pub(crate) async fn fast_unsent(state: &AppState, id: SessionId) -> Result<Option<Value>> {
    let record = db(state, move |s| {
        Ok(if s.codex_fast(id)? {
            s.codex_unsent(id)?
        } else {
            None
        })
    })
    .await?;
    Ok(unsent(record.as_ref())
        .map(|reason| json!({ "actual": "standard", "reason": reason.why() })))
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
            unsent: None,
            busy: false,
            configuration_revision,
        });
    }
    let record = db(state, move |s| s.codex_unsent(id)).await?;
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        ask_endpoint(state, session, &runtime.speed).await;
        let mut view = live(&runtime, configuration_revision);
        view.unsent = unsent(record.as_ref());
        return Ok(view);
    }
    let mut tier = if let Some(profile) = &session.endpoint_snapshot {
        crate::ticket_models::options(state, profile)
            .await
            .fast(profile.model.as_deref())
    } else {
        FastTier::No
    };
    // A client that ran this model knows better than the lists read ahead.
    if tier.allowed()
        && let Some(profile) = api_profile(state, session)
        && let Some(record) = &record
    {
        let model = crate::providers::resolve_model(profile);
        let installed = crate::clients::installed_version(state, ProviderKind::Codex).await;
        match still_unsent(record, model.as_deref(), installed.as_deref()) {
            Some(Unsent::UnknownModel) => tier = FastTier::Unknown,
            Some(_) => tier = FastTier::No,
            None => {}
        }
    }
    let fast = db(state, move |s| s.codex_fast(id)).await?;
    Ok(Status {
        speed: Speed {
            fast,
            supported: Some(tier.allowed()),
            unstated: tier == FastTier::Unstated,
            unknown_model: tier == FastTier::Unknown,
            unread: tier == FastTier::Unread,
            ..Speed::default()
        },
        unsent: unsent(record.as_ref()),
        busy: false,
        configuration_revision,
    })
}

/// Whether the Fast a session has can go with it to another model.
pub(super) enum Lost {
    /// It can, or may, or there is none.
    No,
    Because(&'static str),
    /// The lists take longer than a switch waits.
    Later(tokio::task::JoinHandle<crate::ticket_models::Options>),
}

/// The same for a model on the same API endpoint. `chosen` is a model as a
/// person names it, else the id the client is asked for. May read lists: call
/// it without the operations lock.
pub(super) async fn lost_on(
    state: &AppState,
    session: &Session,
    profile: &tendly_domain::EndpointProfile,
    model: Option<&str>,
    chosen: bool,
) -> Result<Lost> {
    let id = session.id;
    if !codex_chat(session)
        || !crate::model_catalog::codex_api(state, profile)
        || !db(state, move |s| s.codex_fast(id)).await?
    {
        return Ok(Lost::No);
    }
    let mut reading = {
        let (state, profile) = (state.clone(), profile.clone());
        tokio::spawn(async move { crate::ticket_models::options(&state, &profile).await })
    };
    let options = match tokio::time::timeout(Duration::from_secs(5), &mut reading).await {
        Ok(Ok(options)) => options,
        Ok(Err(_)) => return Ok(Lost::No),
        Err(_) => return Ok(Lost::Later(reading)),
    };
    let tier = if chosen {
        options.fast(model)
    } else {
        options.fast_as(model)
    };
    Ok(turned_off(tier).map_or(Lost::No, Lost::Because))
}

fn turned_off(tier: FastTier) -> Option<&'static str> {
    match tier {
        FastTier::Unknown => Some(
            "Codex does not know this model, so Fast was turned off. The next turn uses Standard.",
        ),
        FastTier::No => Some(
            "This model does not offer Fast, so Fast was turned off. The next turn uses Standard.",
        ),
        _ => None,
    }
}

/// What a switch to another model does to a session's Fast. Under the
/// operations lock.
pub(super) async fn lose(state: &AppState, session: &Session, lost: Lost) -> Result<()> {
    match lost {
        Lost::No => {}
        Lost::Because(why) => turn_off(state, session.id, why).await?,
        Lost::Later(reading) => decide_later(state, session, reading),
    }
    Ok(())
}

/// Judges the model a session has once the lists are there, after a switch
/// that did not wait for them. A turn sent meanwhile was judged by itself.
fn decide_later(
    state: &AppState,
    session: &Session,
    reading: tokio::task::JoinHandle<crate::ticket_models::Options>,
) {
    let (state, id, endpoint) = (state.clone(), session.id, session.endpoint_profile_id);
    tokio::spawn(async move {
        let Ok(options) = reading.await else { return };
        let _operations = state.operations.lock().await;
        let Ok(session) = session_record(&state, id).await else {
            return;
        };
        let Some(profile) = api_profile(&state, &session) else {
            return;
        };
        if session.endpoint_profile_id != endpoint
            || !db(&state, move |s| s.codex_fast(id)).await.unwrap_or(false)
        {
            return;
        }
        let why = match state.chats.get(id).filter(|r| r.running()) {
            // The client knows which model it is on by now.
            Some(runtime) => match runtime.speed.lock().expect("Codex speed").settle() {
                Some(Err(Unsent::UnknownModel)) => turned_off(FastTier::Unknown),
                Some(Err(Unsent::EndpointNoFast | Unsent::ClientModel)) => turned_off(FastTier::No),
                _ => None,
            },
            None => turned_off(options.fast(profile.model.as_deref())),
        };
        if let Some(why) = why
            && let Err(error) = turn_off(&state, id, why).await
        {
            tracing::warn!(error = %error.message, session = %id, "Fast stays chosen for a model without it");
        }
    });
}

/// Puts a session whose new model is without Fast back to Standard, and says
/// so in its conversation. Under the operations lock.
async fn turn_off(state: &AppState, id: SessionId, why: &'static str) -> Result<()> {
    {
        let _change = crate::orchestrator::CHANGES.lock().await;
        db(state, move |s| s.set_codex_fast(id, false)).await?;
    }
    if let Some(runtime) = state.chats.get(id).filter(|r| r.running()) {
        runtime.speed.lock().expect("Codex speed").fast = false;
    }
    persist(state, id, json!({ "type": "error", "message": why })).await?;
    state
        .chats
        .publish(id, json!({"type":"codex_speed_changed"}));
    Ok(())
}

/// Whether the speed of this session is judged by the list read as `key`, and
/// is to be asked for again when that changes.
pub(super) async fn judged_by(state: &AppState, id: SessionId, key: &str) -> bool {
    session_record(state, id).await.is_ok_and(|session| {
        codex_chat(&session)
            && session
                .endpoint_snapshot
                .as_ref()
                .is_some_and(|profile| crate::model_catalog::judges(state, profile, key))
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
        let unsent = view.unsent.take();
        view = live(runtime, current.configuration_revision);
        view.unsent = unsent;
    }
    if input.fast && view.speed.supported != Some(true) {
        return Err(ApiError::bad(if view.speed.unknown_model {
            crate::ticket_models::UNKNOWN_MODEL
        } else if view.speed.unread {
            FastTier::Unread.refusal()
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
        let unsent = view.unsent.take();
        view = live(&runtime, current.configuration_revision);
        view.unsent = unsent;
    } else {
        view.speed.fast = input.fast;
    }
    state
        .chats
        .publish(id, json!({"type":"codex_speed_changed"}));
    Ok(Json(view))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clients_word_on_a_model_holds_until_the_model_or_client_changes() {
        let record = json!({"sent": "standard", "reason": "unknown_model",
            "model": "private", "client": "0.179.0"});
        for (model, installed, holds) in [
            (Some("private"), Some("0.179.0"), true),
            (Some("private"), None, true),
            (None, Some("0.179.0"), true),
            (Some("other"), Some("0.179.0"), false),
            (Some("private"), Some("0.180.0"), false),
        ] {
            let still = still_unsent(&record, model, installed);
            assert_eq!(
                still,
                holds.then_some(Unsent::UnknownModel),
                "{model:?} {installed:?}"
            );
        }
        // The endpoint's own word is read from its list, not remembered.
        let record = json!({"reason": "endpoint_no_fast", "model": "private"});
        assert_eq!(still_unsent(&record, Some("private"), None), None);
    }
}
