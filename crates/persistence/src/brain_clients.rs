//! Moving a super agent to another client in place: the same session, the same
//! ledger (requirements, tickets, deliveries, workers) and the same directory,
//! with a new native context and the earlier conversation carried as text.
//!
//! The decision and the guard rails are the server's (orchestrator.rs); this is
//! one transaction so a refused or interrupted switch changes nothing: either
//! the client, endpoint, environment and revision move together with the audit
//! row and the conversation boundary, or all of them stay as they were.

use super::*;
use crate::conversations::append;
use serde_json::json;
use tendly_domain::BrainClientSwitch;

/// What the person asked for. `profile_id` is required: a client switch has no
/// default endpoint, exactly like creating a super agent.
#[derive(Debug, Clone)]
pub struct BrainClientSwitchRequest {
    pub provider: ProviderKind,
    pub profile_id: Option<Uuid>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub reason: Option<String>,
    /// `person` today. `brain` is reserved for a tool the brain does not have.
    pub by: String,
}

impl Store {
    /// Move a stopped session to another client, recording the move and the
    /// boundary the new context sees. Returns `None` when the session is not
    /// stopped or failed -- someone else moved it first.
    ///
    /// Nothing the ledger hangs off the session id changes:
    /// `requirements.brain_session_id`, `brain_deliveries`, `agent_children`,
    /// the message queue and the workspace identity all stay.
    pub fn switch_brain_client(
        &self,
        id: SessionId,
        request: &BrainClientSwitchRequest,
    ) -> Result<Option<BrainClientSwitch>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let session = tx.query_row(
            &format!("SELECT {SESSION_COLUMNS} FROM sessions WHERE id=?1"),
            [id.to_string()],
            session_row,
        )?;
        if !matches!(
            session.status,
            SessionStatus::Stopped | SessionStatus::Failed
        ) || !request.provider.is_agent()
        {
            return Ok(None);
        }
        let profile_id = request.profile_id.ok_or(rusqlite::Error::InvalidQuery)?;
        let mut profile = tx.query_row(
            &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE id=?1"),
            [profile_id.to_string()],
            profile_row,
        )?;
        if profile.provider != request.provider {
            return Err(rusqlite::Error::InvalidQuery);
        }
        // A model or depth the person chose overrides the endpoint's own. The
        // old client's model is never reused.
        if let Some(model) = request.model.as_ref().filter(|m| !m.trim().is_empty()) {
            profile.model = Some(model.clone());
        }
        if let Some(effort) = request.effort.as_ref().filter(|e| !e.trim().is_empty()) {
            profile.effort = Some(effort.clone());
        }
        let environment = profile.environment.clone();
        tendly_domain::validate_environment(&environment)
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        let encoded = serde_json::to_string(&profile).map_err(conversion_error)?;
        // The earlier conversation is carried when there is something said
        // since the last boundary; the message that follows the switch sends it
        // (conversations.rs).
        let carried: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversation_events WHERE session_id=?1 \
             AND json_extract(event_json,'$.type')='message' AND seq > COALESCE((\
               SELECT max(seq) FROM conversation_events WHERE session_id=?1 \
               AND json_extract(event_json,'$.type') IN ('configuration','cleared')),0))",
            [id.to_string()],
            |r| r.get(0),
        )?;
        let from_provider = session.provider;
        let from_endpoint_id = session.endpoint_profile_id;
        let from_model = session
            .endpoint_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.model.clone());
        let moved = tx.execute(
            "UPDATE sessions SET provider=?1,endpoint_profile_id=?2,endpoint_snapshot=?3,\
             environment=?4,provider_session_id=NULL,native_source_id=NULL,native_config_dir=NULL,\
             resume_source_id=NULL,resume_configuration_revision=NULL,\
             configuration_revision=configuration_revision+1,status='stopped',error=NULL,updated_at=?5 \
             WHERE id=?6 AND status IN ('stopped','failed')",
            params![
                provider_name(&request.provider),
                profile_id.to_string(),
                encoded,
                serde_json::to_string(&environment).map_err(conversion_error)?,
                Utc::now().to_rfc3339(),
                id.to_string()
            ],
        )?;
        if moved != 1 {
            // Someone moved it between the read and the write: nothing to do.
            return Ok(None);
        }
        let label = format!("{} · {}", request.provider.label(), profile.name);
        append(
            &tx,
            id,
            json!({
                "type": "configuration",
                "id": Uuid::new_v4().to_string(),
                "profile_name": label,
                "text": "The super agent moved to another client. A new native conversation starts there; the conversation above goes to it with the next message.",
            }),
        )?;
        let at = Utc::now();
        tx.execute(
            "INSERT INTO brain_client_switches \
             (session_id,from_provider,from_endpoint_id,from_model,to_provider,to_endpoint_id,\
              to_model,to_effort,by,reason,carried,result,at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'switched',?12)",
            params![
                id.to_string(),
                provider_name(&from_provider),
                from_endpoint_id.map(|v| v.to_string()),
                from_model,
                provider_name(&request.provider),
                profile_id.to_string(),
                profile.model,
                profile.effort,
                request.by,
                request.reason,
                carried,
                at.to_rfc3339()
            ],
        )?;
        let id_row = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Some(BrainClientSwitch {
            id: id_row,
            session_id: id,
            from_provider,
            from_endpoint_id,
            from_model,
            to_provider: request.provider,
            to_endpoint_id: Some(profile_id),
            to_model: profile.model,
            to_effort: profile.effort,
            by: request.by.clone(),
            reason: request.reason.clone(),
            carried,
            result: "switched".into(),
            at,
        }))
    }

    /// The newest client moves of one super agent, newest first.
    pub fn brain_client_switches(
        &self,
        id: SessionId,
        limit: usize,
    ) -> Result<Vec<BrainClientSwitch>> {
        let conn = self.connection.lock().expect("sqlite lock");
        let mut statement = conn.prepare(
            "SELECT id,session_id,from_provider,from_endpoint_id,from_model,to_provider,\
             to_endpoint_id,to_model,to_effort,by,reason,carried,result,at \
             FROM brain_client_switches WHERE session_id=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        statement
            .query_map(params![id.to_string(), limit as i64], |r| {
                Ok(BrainClientSwitch {
                    id: r.get(0)?,
                    session_id: parse_uuid(r.get(1)?)?,
                    from_provider: parse_provider(r.get(2)?)?,
                    from_endpoint_id: r.get::<_, Option<String>>(3)?.map(parse_uuid).transpose()?,
                    from_model: r.get(4)?,
                    to_provider: parse_provider(r.get(5)?)?,
                    to_endpoint_id: r.get::<_, Option<String>>(6)?.map(parse_uuid).transpose()?,
                    to_model: r.get(7)?,
                    to_effort: r.get(8)?,
                    by: r.get(9)?,
                    reason: r.get(10)?,
                    carried: r.get(11)?,
                    result: r.get(12)?,
                    at: parse_time(r.get(13)?)?,
                })
            })?
            .collect()
    }
}
