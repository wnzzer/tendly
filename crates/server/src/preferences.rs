//! What a new session starts with, per provider: how deeply it thinks and
//! which permission mode it runs in, plus the endpoint it last started on
//! (remembered, not set: there is no default endpoint); and how the
//! interface and its terminals look.
//!
//! Stored by the server rather than the browser, so a phone and a laptop open
//! sessions the same way, and an agent can change them like any other setting. Each value is a default, not a rule: the new-session
//! dialog still shows and can change the depth, and the permission chip in a
//! running session changes the mode.
use crate::{ApiError, AppState, Result, db, providers};
use axum::{Json, Router, extract::State, routing::get};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tendly_domain::{ProviderKind, Session};
use uuid::Uuid;

#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProviderPreference {
    /// The endpoint this client last started a session on, remembered by
    /// Tendly whenever the person starts one (not a setting): what the
    /// new-session and new-super-agent forms preselect while it is still
    /// usable. There is no default endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_endpoint_profile_id: Option<Uuid>,
    /// Up to 0.1.140, a default endpoint the person set. Only read, so an
    /// older document still parses; `load` turns a usable one into
    /// `last_endpoint_profile_id` and drops it.
    #[serde(default, skip_serializing)]
    pub endpoint_profile_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Preferences {
    /// Each agent client's defaults, under its name. Any other name fails to
    /// parse, as an unknown field did when the clients were fields.
    #[serde(flatten)]
    pub clients: BTreeMap<ProviderKind, ProviderPreference>,
    /// Whether sessions get Tendly's own tools (agent.rs). On unless
    /// turned off: `None` is the default, not a choice to disable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_tools: Option<bool>,
    /// Automatically add cross-review when planning a code ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_review: Option<bool>,
    /// Retired: automatic review repair is always on, with a limit set by
    /// the ticket's tier. Still read, so a document written before parses.
    #[serde(default, skip_serializing)]
    pub automatic_review_repair: Option<bool>,
    #[serde(default, skip_serializing)]
    pub review_repair_limit: Option<u8>,
    /// R0/R1 tickets deliver themselves once every command, file and review
    /// condition passes. On unless turned off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_deliver_low_risk: Option<bool>,
    /// Official account IDs whose endpoint quota badge the user has hidden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_account_quotas: Vec<Uuid>,
    /// Whether the host's resources are read at all (resources.rs): the
    /// recorded history, the status bar figures and the system page. On
    /// unless turned off, like the agent tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_monitoring: Option<bool>,
    /// `light` or `dark`; none follows the operating system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<String>,
    /// `light` or `dark`; none follows the interface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_appearance: Option<String>,
    /// Official account IDs whose allowance an open page checks again every
    /// few minutes. Off unless listed: the official usage check is rationed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_refresh_accounts: Vec<Uuid>,
    /// 0.1.114's switches for all balances and all official accounts, now set
    /// per endpoint and per account. Still read, so a document written then
    /// parses (one that did not would lose every preference) and its choice
    /// stands where nothing more specific was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_auto_refresh: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official_auto_refresh: Option<bool>,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            clients: BTreeMap::new(),
            agent_tools: None,
            cross_review: None,
            automatic_review_repair: None,
            review_repair_limit: None,
            auto_deliver_low_risk: None,
            hidden_account_quotas: Vec::new(),
            resource_monitoring: None,
            appearance: None,
            terminal_appearance: None,
            auto_refresh_accounts: Vec::new(),
            balance_auto_refresh: None,
            official_auto_refresh: None,
        }
        .complete()
    }
}

impl Preferences {
    /// Every agent client listed, an empty entry for one without defaults, so
    /// a reader sees each client whether or not it was ever set.
    pub fn complete(mut self) -> Self {
        for kind in ProviderKind::AGENTS {
            self.clients.entry(kind).or_default();
        }
        self
    }

    pub fn resource_monitoring(&self) -> bool {
        self.resource_monitoring != Some(false)
    }

    pub fn agent_tools(&self) -> bool {
        self.agent_tools != Some(false)
    }

    pub fn auto_deliver_low_risk(&self) -> bool {
        self.auto_deliver_low_risk != Some(false)
    }
}

/// A client's defaults, empty for one that has none.
pub fn for_provider_owned(
    preferences: &Preferences,
    provider: &ProviderKind,
) -> ProviderPreference {
    preferences
        .for_provider(provider)
        .cloned()
        .unwrap_or_default()
}

impl Preferences {
    pub fn for_provider(&self, provider: &ProviderKind) -> Option<&ProviderPreference> {
        self.clients.get(provider).filter(|_| provider.is_agent())
    }
}

/// The modes each client offers; Codex has no plan or accept-edits mode.
fn permission_modes(provider: &ProviderKind) -> &'static [&'static str] {
    crate::adapters::adapter(*provider).map_or(&[], |client| client.permission_modes())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/preferences", get(read).put(write))
}

/// For a launch already on a blocking thread (providers::build).
pub fn load_blocking(state: &AppState) -> Preferences {
    state
        .store
        .preferences()
        .ok()
        .and_then(|stored| serde_json::from_value::<Preferences>(stored).ok())
        .map(Preferences::complete)
        .unwrap_or_default()
}

pub async fn load(state: &AppState) -> Result<Preferences> {
    let stored = db(state, |s| s.preferences()).await?;
    // A document that no longer parses -- written by a later version, say --
    // is treated as no preferences rather than failing every new session.
    let mut preferences = serde_json::from_value::<Preferences>(stored)
        .map(Preferences::complete)
        .unwrap_or_default();
    if migrate_default_endpoints(state, &mut preferences).await? {
        let value = serde_json::to_value(&preferences).map_err(ApiError::internal)?;
        db(state, move |s| s.set_preferences(&value)).await?;
    }
    Ok(preferences)
}

/// The default endpoints a person set up to 0.1.140 become what the client
/// last used, where still usable; an unusable one is dropped rather than
/// preselected. True when anything changed and the document needs saving.
pub(crate) async fn migrate_default_endpoints(
    state: &AppState,
    preferences: &mut Preferences,
) -> Result<bool> {
    let mut changed = false;
    for (&provider, preference) in preferences.clients.iter_mut() {
        let Some(id) = preference.endpoint_profile_id.take() else {
            continue;
        };
        changed = true;
        if preference.last_endpoint_profile_id.is_some() {
            continue;
        }
        let Some(profile) = db(state, move |s| s.get_endpoint_profile(id)).await? else {
            continue;
        };
        if profile.provider == provider
            && crate::endpoint_usability::of(state, &profile)
                .await?
                .usable()
        {
            preference.last_endpoint_profile_id = Some(id);
        }
    }
    Ok(changed)
}

/// Remember the endpoint the person just started a session of this client
/// on, so the next form preselects it. Never fails the start it follows.
pub async fn remember_endpoint(state: &AppState, provider: ProviderKind, id: Uuid) {
    if !provider.is_agent() {
        return;
    }
    let _guard = REMEMBER.lock().await;
    let Ok(mut preferences) = load(state).await else {
        return;
    };
    let entry = preferences.clients.entry(provider).or_default();
    if entry.last_endpoint_profile_id == Some(id) {
        return;
    }
    entry.last_endpoint_profile_id = Some(id);
    if let Ok(value) = serde_json::to_value(&preferences) {
        let _ = db(state, move |s| s.set_preferences(&value)).await;
    }
}
static REMEMBER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn read(State(state): State<AppState>) -> Result<Json<Preferences>> {
    Ok(Json(load(&state).await?))
}

async fn write(
    State(state): State<AppState>,
    Json(input): Json<Preferences>,
) -> Result<Json<Preferences>> {
    let mut input = input.complete();
    // What each client last used is Tendly's to remember, not the page's to
    // set: a page that does not send it (or one loaded before it was
    // remembered) keeps it.
    let current = load(&state).await?;
    for (provider, preference) in input.clients.iter_mut() {
        preference.endpoint_profile_id = None;
        if preference.last_endpoint_profile_id.is_none() {
            preference.last_endpoint_profile_id = current
                .for_provider(provider)
                .and_then(|p| p.last_endpoint_profile_id);
        }
    }
    save(&state, &input).await?;
    Ok(Json(input))
}

/// Check and store a whole preferences document; the agent tools save
/// through here too, so both follow the same rules.
pub async fn save(state: &AppState, input: &Preferences) -> Result<()> {
    for scheme in [&input.appearance, &input.terminal_appearance] {
        if scheme
            .as_deref()
            .is_some_and(|value| value != "light" && value != "dark")
        {
            return Err(ApiError::bad(
                "An appearance is light, dark, or none to follow.",
            ));
        }
    }
    for (&provider, preference) in &input.clients {
        if !provider.is_agent() {
            return Err(ApiError::bad("Only an agent client has session defaults."));
        }
        providers::validate_effort(preference.effort.as_deref())?;
        if let Some(mode) = preference.permission.as_deref()
            && !permission_modes(&provider).contains(&mode)
        {
            return Err(ApiError::bad("Unsupported permission mode."));
        }
        if let Some(id) = preference.last_endpoint_profile_id {
            let profile = db(state, move |s| s.get_endpoint_profile(id))
                .await?
                .ok_or_else(|| ApiError::missing("Profile"))?;
            if profile.provider != provider {
                return Err(ApiError::bad("Profile and preference providers must match"));
            }
        }
    }
    let value = serde_json::to_value(input).map_err(ApiError::internal)?;
    db(state, move |s| s.set_preferences(&value)).await?;
    Ok(())
}

/// The permission mode a session's client should switch to when it starts.
/// The clients do not carry a mode across a restart -- a resumed Claude Code
/// comes back asking -- so the preference applies at every start, not only
/// the first; without one, the client's own default stands.
pub async fn initial_permission(state: &AppState, session: &Session) -> Result<Option<String>> {
    let preferences = load(state).await?;
    Ok(preferences
        .for_provider(&session.provider)
        .and_then(|p| p.permission.clone())
        .filter(|mode| permission_modes(&session.provider).contains(&mode.as_str())))
}

/// How a ticket's own agent is allowed to run: its worker, and the verifier
/// and reviewer that check the worker's work (docs/permission-boundary.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerPolicy {
    /// Nobody sits at this client to answer an approval, so every command
    /// would wait for a person at the panel and a read-only `ps` would block a
    /// ticket as surely as a deploy. It runs fully trusted, in a shared
    /// directory no less than in a worktree of its own; what the task allows
    /// (read-only, production) is the task's to say.
    Trusted,
    /// The endpoint asked for more care than trust -- a `plan` profile keeps
    /// Claude Code reading instead of editing, which is why it was chosen.
    /// `blocked` lands here too; the launch itself refuses it (launch.rs).
    Endpoint,
}

/// `None` for every session that is not a ticket's agent: their own endpoint
/// or preference decides, as before.
pub async fn worker_policy(state: &AppState, session: &Session) -> Result<Option<WorkerPolicy>> {
    let id = session.id;
    if !matches!(
        db(state, move |store| store.session_role(id)).await?,
        Some(
            tendly_domain::AgentRole::Worker
                | tendly_domain::AgentRole::Verifier
                | tendly_domain::AgentRole::Reviewer
        )
    ) {
        return Ok(None);
    }
    let endpoint = session
        .endpoint_snapshot
        .as_ref()
        .map(|profile| profile.permission_mode.as_str());
    Ok(Some(match endpoint {
        Some("blocked" | "plan") => WorkerPolicy::Endpoint,
        _ => WorkerPolicy::Trusted,
    }))
}
