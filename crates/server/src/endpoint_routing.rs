//! Shared worker and cross-review endpoint eligibility and recent outcomes.

use crate::{
    ApiError, AppState, db,
    scheduler::Settings,
    slots::{Due, Holder, Work},
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use std::{cmp::Reverse, collections::HashMap};
use tendly_domain::{EndpointProfile, ProviderKind, Ticket, TicketStage};
use tendly_persistence::EndpointOutcome;
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Health {
    successes: u32,
    failures: u32,
    consecutive_failures: u32,
    last_success: Option<i64>,
    last_failure: Option<EndpointOutcome>,
    retry_at: Option<i64>,
}

impl Health {
    pub(crate) fn rank(&self) -> (Reverse<u32>, Option<i64>, Reverse<Option<i64>>) {
        let samples = self.successes + self.failures;
        // A neutral prior keeps an untried endpoint ahead of consistent failures.
        let score = (self.successes + 1) * 1000 / (samples + 2);
        (
            Reverse(score),
            self.last_failure.as_ref().map(|failure| failure.at),
            Reverse(self.last_success),
        )
    }

    pub(crate) fn cooldown(&self) -> Option<String> {
        let at = DateTime::from_timestamp(self.retry_at?, 0)?;
        let failure = self.last_failure.as_ref()?.failure.as_deref()?;
        (at > Utc::now()).then(|| format!("retry after {at}: {failure}"))
    }
}

pub(crate) async fn record(
    state: &AppState,
    endpoint: Uuid,
    failure: Option<String>,
    until: Option<DateTime<Utc>>,
) {
    if let Err(error) = db(state, move |store| {
        store.record_endpoint_outcome(EndpointOutcome {
            endpoint,
            at: Utc::now().timestamp(),
            failure,
            retry_at: until.map(|at| at.timestamp()),
        })
    })
    .await
    {
        tracing::warn!("could not record endpoint outcome: {}", error.message);
    }
}

fn health(outcomes: Vec<EndpointOutcome>) -> HashMap<Uuid, Health> {
    let mut all: HashMap<Uuid, Health> = HashMap::new();
    for outcome in outcomes {
        let health = all.entry(outcome.endpoint).or_default();
        if outcome.failure.is_some() {
            health.failures += 1;
            if health.last_success.is_none() {
                health.consecutive_failures += 1;
                health.retry_at = health.retry_at.max(outcome.retry_at);
            }
            if health.last_failure.is_none() {
                health.last_failure = Some(outcome);
            }
        } else {
            health.successes += 1;
            health.last_success.get_or_insert(outcome.at);
        }
    }
    for health in all.values_mut() {
        if health.consecutive_failures > 0
            && let Some(failure) = &health.last_failure
        {
            let delay = 30 * 2_i64.pow((health.consecutive_failures - 1).min(4));
            health.retry_at = health.retry_at.max(Some(failure.at + delay));
        }
    }
    all
}

/// What a slot is asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    /// A review or a repair: it takes any free slot.
    Review,
    /// A new ticket, or one that moves: it leaves room for reviews and
    /// repairs that are due.
    New,
}

pub(crate) struct Pool {
    pub(crate) profiles: Vec<EndpointProfile>,
    /// The slots taken, reviewers and repairs included (crate::slots).
    pub(crate) running: Vec<Holder>,
    /// Workers on other machines (crate::remote_dispatch). They take no slot.
    pub(crate) elsewhere: Vec<Holder>,
    /// The endpoints of the runs of other machines' tickets, which take slots
    /// too (crate::remote_runs).
    pub(crate) remote: Vec<Option<Uuid>>,
    /// Reviews and repairs a new ticket leaves room for.
    pub(crate) due: Vec<Due>,
    pub(crate) health: HashMap<Uuid, Health>,
}

impl Pool {
    pub(crate) async fn load(state: &AppState) -> Result<Self, ApiError> {
        let (elsewhere, running): (Vec<_>, Vec<_>) = crate::slots::holders(state)
            .await?
            .into_iter()
            .partition(|holder| holder.machine.is_some());
        let remote = crate::remote_runs::working(state).await?;
        let due = crate::slots::due(state, &running).await?;
        let (profiles, outcomes) = db(state, |store| {
            Ok((
                store.list_endpoint_profiles()?,
                store.endpoint_outcomes(
                    (Utc::now() - TimeDelta::days(1)).timestamp(),
                    Utc::now().timestamp(),
                )?,
            ))
        })
        .await?;
        Ok(Self {
            profiles,
            running,
            elsewhere,
            remote,
            due,
            health: health(outcomes),
        })
    }

    fn same_account(a: &EndpointProfile, b: &EndpointProfile) -> bool {
        a.id == b.id
            || (a.provider == b.provider
                && a.native_config.as_ref().is_some_and(|native| {
                    b.native_config
                        .as_ref()
                        .is_some_and(|other| native.source_id == other.source_id)
                }))
    }

    /// How many of these endpoints are the profile, and how many share its
    /// account.
    fn matching(
        &self,
        profile: &EndpointProfile,
        endpoints: impl Iterator<Item = Uuid>,
    ) -> (usize, usize) {
        endpoints.fold((0, 0), |(endpoint, account), id| {
            let same_account = self
                .profiles
                .iter()
                .any(|other| other.id == id && Self::same_account(profile, other));
            (
                endpoint + usize::from(id == profile.id),
                account + usize::from(same_account),
            )
        })
    }

    fn count(&self, profile: &EndpointProfile, exclude: Option<Uuid>) -> (usize, usize) {
        self.matching(
            profile,
            self.running
                .iter()
                .filter(|holder| Some(holder.id) != exclude)
                .map(|holder| holder.endpoint_id)
                .chain(self.remote.iter().copied())
                .flatten(),
        )
    }

    /// What a requirement runs at once. A ticket on another machine is part of
    /// that when the requirement has a limit of its own; without one the limit
    /// is this machine's slots, of which it takes none.
    fn used_by(&self, limits: &Settings, requirement: Uuid) -> usize {
        let elsewhere = limits.per_requirement.map(|_| &self.elsewhere);
        self.running
            .iter()
            .chain(elsewhere.into_iter().flatten())
            .filter(|holder| holder.requirement_id == requirement)
            .count()
    }

    /// Whether a requirement may have one more ticket run on another machine.
    /// The slots and endpoints here have no say in that.
    pub(crate) fn room_elsewhere(
        &self,
        limits: &Settings,
        requirement: Uuid,
    ) -> Result<(), Box<Waiting>> {
        let used = self.used_by(limits, requirement);
        match limits.per_requirement {
            Some(limit) if used >= limit => Err(Waiting::slots(
                "requirement_slots",
                format!("the requirement's worker slots are busy ({used}/{limit})"),
                used,
                limit,
            )
            .into()),
            _ => Ok(()),
        }
    }

    /// Whether the total and the requirement have a slot free. What is new
    /// also leaves one to each review and repair that is due.
    pub(crate) fn room(
        &self,
        limits: &Settings,
        requirement: Uuid,
        start: Start,
    ) -> Result<(), Box<Waiting>> {
        let total = self.running.len() + self.remote.len();
        if total >= limits.slots {
            return Err(Waiting::slots(
                "global_slots",
                format!("all worker slots are busy ({total}/{})", limits.slots),
                total,
                limits.slots,
            )
            .into());
        }
        let used = self.used_by(limits, requirement);
        let limit = limits.per_requirement.unwrap_or(limits.slots);
        if used >= limit {
            return Err(Waiting::slots(
                "requirement_slots",
                format!("the requirement's worker slots are busy ({used}/{limit})"),
                used,
                limit,
            )
            .into());
        }
        if start == Start::New {
            let any = self.due.iter().filter(|due| due.wants_any()).count();
            let here = self
                .due
                .iter()
                .filter(|due| due.wants_requirement(requirement))
                .count();
            if total + any >= limits.slots || used + here >= limit {
                return Err(Waiting::review_first().into());
            }
        }
        Ok(())
    }

    pub(crate) fn blocked_by_health(&self, profile: &EndpointProfile) -> Option<String> {
        if let Some(hold) = crate::stall::held(profile.id) {
            return Some(format!("paused until {} ({})", hold.until, hold.reason));
        }
        if let Some(reason) = self.health.get(&profile.id).and_then(Health::cooldown) {
            return Some(reason);
        }
        // An account-level failure rules out its other profiles too.
        self.profiles.iter().find_map(|other| {
            if other.id == profile.id || !Self::same_account(profile, other) {
                return None;
            }
            if let Some(hold) = crate::stall::held(other.id) {
                return Some(format!("paused until {} ({})", hold.until, hold.reason));
            }
            let health = self.health.get(&other.id)?;
            health.retry_at.filter(|at| *at > Utc::now().timestamp())?;
            let failure = health.last_failure.as_ref()?;
            failure.retry_at?;
            health.cooldown()
        })
    }

    /// Whether the endpoint and its account have a slot free, counted as
    /// [`Pool::room`] counts. `exclude` is a ticket being moved.
    pub(crate) fn capacity(
        &self,
        profile: &EndpointProfile,
        limits: &Settings,
        exclude: Option<Uuid>,
        start: Start,
    ) -> Result<(), Box<Waiting>> {
        let (used, account_used) = self.count(profile, exclude);
        let endpoint_limit = limits.per_endpoint.get(&profile.id).copied();
        if let Some(limit) = endpoint_limit
            && used >= limit
        {
            return Err(Waiting::slots(
                "endpoint_slots",
                format!("endpoint concurrency is full ({used}/{limit})"),
                used,
                limit,
            )
            .into());
        }
        let account_limit = account_limit(profile, limits);
        if let Some(limit) = account_limit
            && account_used >= limit
        {
            return Err(Waiting::slots(
                "account_slots",
                format!(
                    "account concurrency is full ({account_used}/{limit}), set by account_soft_limit"
                ),
                account_used,
                limit,
            ).into());
        }
        if start == Start::New {
            let (due, account_due) = self.matching(
                profile,
                self.due
                    .iter()
                    .flat_map(|due| due.endpoints.iter().copied()),
            );
            if endpoint_limit.is_some_and(|limit| used + due >= limit)
                || account_limit.is_some_and(|limit| account_used + account_due >= limit)
            {
                return Err(Waiting::review_first().into());
            }
        }
        Ok(())
    }

    pub(crate) fn telemetry(&self, settings: &Settings) -> Vec<EndpointLoad<'_>> {
        self.profiles
            .iter()
            .filter(|profile| ProviderKind::AGENTS.contains(&profile.provider))
            .map(|profile| {
                let (running, account_running) = self.count(profile, None);
                let health = self.health.get(&profile.id);
                let last_failure = health.and_then(|health| health.last_failure.as_ref());
                EndpointLoad {
                    id: profile.id,
                    name: &profile.name,
                    running,
                    reviewing: self
                        .running
                        .iter()
                        .filter(|holder| {
                            holder.work == Work::Review && holder.endpoint_id == Some(profile.id)
                        })
                        .count(),
                    soft_limit: endpoint_limit(profile, settings),
                    account_running: profile.native_config.is_some().then_some(account_running),
                    account_limit: account_limit(profile, settings),
                    last_failure: last_failure.and_then(|failure| failure.failure.as_deref()),
                    last_failed_at: last_failure
                        .and_then(|failure| DateTime::from_timestamp(failure.at, 0)),
                    cooldown: self.blocked_by_health(profile),
                }
            })
            .collect()
    }
}

#[derive(Serialize)]
pub(crate) struct EndpointLoad<'a> {
    id: Uuid,
    name: &'a str,
    running: usize,
    /// Of `running`, reviewers.
    reviewing: usize,
    soft_limit: usize,
    account_running: Option<usize>,
    account_limit: Option<usize>,
    last_failure: Option<&'a str>,
    last_failed_at: Option<DateTime<Utc>>,
    cooldown: Option<String>,
}

fn endpoint_limit(profile: &EndpointProfile, limits: &Settings) -> usize {
    limits
        .per_endpoint
        .get(&profile.id)
        .copied()
        .unwrap_or(limits.slots)
}

fn account_limit(profile: &EndpointProfile, limits: &Settings) -> Option<usize> {
    profile.native_config.as_ref()?;
    limits.account_soft_limit
}

pub(crate) fn worker_client_available(state: &AppState, provider: ProviderKind) -> bool {
    #[cfg(test)]
    if state.chat_fixture.is_some() {
        return true;
    }
    crate::clients::resolve(&state.state_dir, &provider).1 != crate::clients::ProgramSource::Missing
}

/// Why a ticket cannot start on an endpoint now. Only the endpoint's quota
/// dropping below its reserve is a wait (it ends by itself when the quota
/// resets); everything else needs someone to act.
pub(crate) enum Unmet {
    Blocked(String),
    Waiting(Waiting),
}

impl Unmet {
    fn text(&self) -> &str {
        match self {
            Unmet::Blocked(text) => text,
            Unmet::Waiting(waiting) => &waiting.reason,
        }
    }
}

pub(crate) async fn unmet(
    state: &AppState,
    pool: &Pool,
    profile: &EndpointProfile,
    limits: &Settings,
    model: Option<&str>,
    refresh: bool,
) -> Result<Option<Unmet>, ApiError> {
    if let Some(reason) = pool.blocked_by_health(profile) {
        return Ok(Some(Unmet::Blocked(reason)));
    }
    if !worker_client_available(state, profile.provider) {
        return Ok(Some(Unmet::Blocked(format!(
            "{} is not installed",
            profile.provider.label()
        ))));
    }
    let reserve = crate::quota_reserve::assess(state, profile, limits, refresh).await?;
    let usable = crate::endpoint_usability::for_model(state, profile, model).await?;
    Ok(usable
        .0
        .map(|reason| {
            Unmet::Blocked(format!(
                "cannot be used: {}",
                crate::endpoint_usability::explain(profile, reason)
            ))
        })
        .or_else(|| {
            reserve
                .warning()
                .map(|warning| Unmet::Waiting(Waiting::new("quota_reserve", warning.to_owned())))
        }))
}

pub(crate) async fn eligibility(
    state: &AppState,
    pool: &Pool,
    profile: &EndpointProfile,
    limits: &Settings,
    model: Option<&str>,
    refresh: bool,
) -> Result<Option<String>, ApiError> {
    Ok(unmet(state, pool, profile, limits, model, refresh)
        .await?
        .map(|unmet| unmet.text().to_owned()))
}

/// A queued ticket that only waits for a resource: a free slot, or an
/// endpoint's quota to come back above its reserve. It is queued, not failed;
/// nobody needs to act and it starts by itself when the resource frees.
#[derive(Clone, Serialize, Debug, PartialEq)]
pub struct Waiting {
    /// `endpoint_slots`, `account_slots`, `global_slots`, `requirement_slots`, `native_chat_slots`,
    /// `switch_slot`, `review_first` (the free slots go to reviews and
    /// repairs that are due) or `quota_reserve`.
    pub kind: &'static str,
    /// The endpoint it waits on, when it waits on one.
    pub endpoint: Option<String>,
    pub used: Option<usize>,
    pub limit: Option<usize>,
    /// The same thing in a sentence, as the scheduler words it.
    pub reason: String,
    /// Place in the line of waiting tickets, from 1; set by the scheduler pass.
    pub position: Option<usize>,
    /// Every endpoint a waiting review could use and found full.
    #[serde(skip)]
    pub endpoints: Vec<Uuid>,
}

impl Waiting {
    pub(crate) fn new(kind: &'static str, reason: String) -> Self {
        Self {
            kind,
            endpoint: None,
            used: None,
            limit: None,
            reason,
            position: None,
            endpoints: Vec::new(),
        }
    }

    pub(crate) fn slots(kind: &'static str, reason: String, used: usize, limit: usize) -> Self {
        Self {
            used: Some(used),
            limit: Some(limit),
            ..Self::new(kind, reason)
        }
    }

    fn review_first() -> Self {
        Self::new(
            "review_first",
            "free slots go to waiting reviews and repairs first".into(),
        )
    }

    pub(crate) fn on(mut self, endpoint: &str) -> Self {
        self.endpoint = Some(endpoint.to_owned());
        self.reason = format!("{endpoint}: {}", self.reason);
        self
    }
}

/// Plan order is authoritative. Inferred candidates prefer the planned client
/// and its last-used profile, then endpoint health.
pub(crate) fn candidates(
    ticket: &Ticket,
    pool: &Pool,
    preferred: &HashMap<ProviderKind, Uuid>,
) -> Vec<Uuid> {
    // Its endpoint is another machine's; none of these stands in for it.
    if ticket.machine.is_some() {
        return Vec::new();
    }
    let mut ids: Vec<_> = ticket.endpoint_id.into_iter().collect();
    // A queued restart is an explicit destination selected by the person or brain.
    if ticket.stage == TicketStage::Queued && ticket.session_id.is_some() {
        return ids;
    }
    let allowed = |profile: &EndpointProfile| {
        ProviderKind::AGENTS.contains(&profile.provider)
            && ticket
                .routing
                .providers
                .as_ref()
                .is_none_or(|providers| providers.contains(&profile.provider))
    };
    if let Some(explicit) = &ticket.routing.fallback_endpoints {
        ids.extend(explicit.iter().copied().filter(|id| {
            Some(*id) != ticket.endpoint_id
                && pool
                    .profiles
                    .iter()
                    .find(|profile| profile.id == *id)
                    .is_none_or(allowed)
        }));
        return ids;
    }
    // Old tickets without a named endpoint still need an executor selected.
    if ticket.endpoint_id.is_none() && ticket.routing.providers.is_none() {
        return ids;
    }
    let ui = ticket.scope.iter().any(|path| {
        let path = path.strip_prefix("./").unwrap_or(path);
        ["apps/web", "frontend", "ui"].iter().any(|root| {
            path == *root
                || path
                    .strip_prefix(root)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    });
    let mut inferred: Vec<_> = pool
        .profiles
        .iter()
        .filter(|profile| {
            Some(profile.id) != ticket.endpoint_id
                && allowed(profile)
                && (ticket.routing.providers.is_some()
                    || profile.provider == ticket.provider
                    || (ui
                        && matches!(
                            profile.provider,
                            ProviderKind::ClaudeCode | ProviderKind::Gemini
                        )))
        })
        .collect();
    inferred.sort_by_key(|profile| {
        (
            profile.provider != ticket.provider,
            preferred.get(&profile.provider) != Some(&profile.id),
            pool.health
                .get(&profile.id)
                .unwrap_or(&Health::default())
                .rank(),
            profile.created_at,
            profile.id,
        )
    });
    ids.extend(inferred.into_iter().map(|profile| profile.id));
    ids
}

pub(crate) async fn preferred(state: &AppState) -> Result<HashMap<ProviderKind, Uuid>, ApiError> {
    let prefs = crate::preferences::load(state).await?;
    Ok(ProviderKind::AGENTS
        .into_iter()
        .filter_map(|provider| {
            Some((
                provider,
                prefs.for_provider(&provider)?.last_endpoint_profile_id?,
            ))
        })
        .collect())
}

pub(crate) struct Selection {
    pub(crate) profile: Option<EndpointProfile>,
    pub(crate) reason: String,
    pub(crate) has_alternatives: bool,
    /// Set when no endpoint was chosen only because one has to free up: the
    /// ticket waits in the queue. Unset when something needs fixing.
    pub(crate) waiting: Option<Waiting>,
}

pub(crate) async fn select(
    state: &AppState,
    ticket: &Ticket,
    limits: &Settings,
    pool: &Pool,
    preferred: &HashMap<ProviderKind, Uuid>,
    exclude: Option<Uuid>,
) -> Result<Selection, ApiError> {
    let candidates = candidates(ticket, pool, preferred);
    let mut reasons = Vec::new();
    let mut waiting: Option<Waiting> = None;
    let mut has_alternatives = false;
    for id in candidates {
        if Some(id) == exclude {
            continue;
        }
        let Some(profile) = pool.profiles.iter().find(|profile| profile.id == id) else {
            reasons.push(format!("Endpoint {id} no longer exists"));
            continue;
        };
        has_alternatives = true;
        let model = (Some(id) == ticket.endpoint_id)
            .then_some(ticket.model.as_deref())
            .flatten();
        let unmet = match pool.capacity(profile, limits, Some(ticket.id), Start::New) {
            Err(wait) => Some(Unmet::Waiting(*wait)),
            Ok(()) => unmet(state, pool, profile, limits, model, true).await?,
        };
        if let Some(unmet) = unmet {
            match unmet {
                Unmet::Waiting(wait) => {
                    let wait = wait.on(&profile.name);
                    reasons.push(wait.reason.clone());
                    // The first endpoint it waits on is the one it queues for.
                    waiting.get_or_insert(wait);
                }
                Unmet::Blocked(reason) => reasons.push(format!("{}: {reason}", profile.name)),
            }
        } else {
            return Ok(Selection {
                profile: Some(profile.clone()),
                reason: reasons.into_iter().next().unwrap_or_default(),
                has_alternatives,
                waiting: None,
            });
        }
    }
    Ok(Selection {
        profile: None,
        reason: if reasons.is_empty() {
            if ticket.endpoint_id.is_none() {
                "No endpoint chosen. Choose a usable endpoint for this ticket.".into()
            } else {
                "No eligible backup endpoint configured for this ticket".into()
            }
        } else {
            reasons.join("\n")
        },
        has_alternatives,
        waiting,
    })
}
