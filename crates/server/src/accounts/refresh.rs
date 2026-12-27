//! Keeping an official account's quota current without a page open, and
//! knowing when one has run out.
//!
//! The server, not the browser, checks each account the user asked to have
//! checked automatically (`auto_refresh_accounts` in the preferences): on a
//! timer, waiting longer after every failure, and at once when one of its
//! sessions is refused for quota. A refused session also marks the account
//! used up until the time the provider named, so the scheduler and the page
//! know without waiting for the next check.

use super::*;
use chrono::{DateTime, Utc};

/// How often a quota the client reports for free is read again: agy's
/// `/quota` and Codex's account read cost no allowance.
pub(super) const FREE_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Claude's usage endpoint answers about once per window and refuses the rest.
pub(super) const RATIONED_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// The longest a failing account waits before it is tried again.
pub(super) const LONGEST_WAIT: Duration = Duration::from_secs(2 * 60 * 60);
/// How often the refresher looks for an account that is due.
const TICK: Duration = Duration::from_secs(60);
/// A refused session asks for a check at once, but not more than this often.
const FORCED_GAP: Duration = Duration::from_secs(60);

/// How an account's quota is read, and how often.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    /// The operation: `usage` for a dedicated check, `read` for an
    /// account read that reports the quota with it (Codex).
    pub(super) action: &'static str,
    pub(super) interval: Duration,
}

pub(super) fn plan(provider: ProviderKind) -> Option<Plan> {
    let operations = crate::adapters::agent(provider).ok()?.account_operations();
    if operations.usage {
        Some(Plan {
            action: "usage",
            interval: if provider == ProviderKind::ClaudeCode {
                RATIONED_INTERVAL
            } else {
                FREE_INTERVAL
            },
        })
    } else if operations.managed_login {
        Some(Plan {
            action: "read",
            interval: FREE_INTERVAL,
        })
    } else {
        None
    }
}

/// What the refresher remembers about one account's checks.
#[derive(Clone, Debug, Default)]
pub(super) struct RefreshState {
    pub(super) last_attempt_at: Option<DateTime<Utc>>,
    pub(super) last_success_at: Option<DateTime<Utc>>,
    pub(super) failures: u32,
    pub(super) not_before: Option<DateTime<Utc>>,
    pub(super) last_error: Option<String>,
    /// A session was refused for quota, or the route changed: check as soon as the gap allows.
    pub(super) forced: bool,
    /// The account's route changed: figures read before are no longer current.
    pub(super) network_changed: Option<DateTime<Utc>>,
}

/// An account a session was refused on, as the refusal said.
#[derive(Clone, Debug)]
pub(super) struct Noted {
    pub(super) resets_at: Option<DateTime<Utc>>,
    pub(super) reason: String,
    pub(super) noted_at: DateTime<Utc>,
}

/// The account has nothing left to spend, and until when.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Exhaustion {
    /// When the provider said the allowance comes back; none when it did not.
    pub resets_at: Option<DateTime<Utc>>,
    /// The provider's refusal, or which window is used up.
    pub reason: String,
    pub noted_at: DateTime<Utc>,
}

/// How current the figures on an account are, so nothing old is shown as now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct QuotaRefresh {
    /// Whether Tendly checks this account by itself.
    pub automatic: bool,
    /// When the figures shown were read; none when there are none.
    pub figures_checked_at: Option<String>,
    /// The figures are older than a few check intervals, or the last check
    /// failed: they are the last known, not the current, quota.
    pub stale: bool,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub last_success_at: Option<DateTime<Utc>>,
    pub next_check_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub failures: u32,
}

/// The wait after `failures` failures in a row: the interval, doubled for
/// each, up to two hours, and never less than the provider asked for.
pub(super) fn backoff(interval: Duration, failures: u32, retry_after: Option<u64>) -> Duration {
    let doubled = interval.saturating_mul(1u32 << failures.saturating_sub(1).min(16));
    doubled
        .min(LONGEST_WAIT)
        .max(Duration::from_secs(retry_after.unwrap_or(0)))
}

/// Whether an account is due a check now.
pub(super) fn due(
    state: &RefreshState,
    figures_at: Option<DateTime<Utc>>,
    interval: Duration,
    now: DateTime<Utc>,
) -> bool {
    let since = |at: Option<DateTime<Utc>>| at.map(|at| (now - at).to_std().unwrap_or_default());
    if state.forced {
        return since(state.last_attempt_at).is_none_or(|gap| gap >= FORCED_GAP);
    }
    if state.not_before.is_some_and(|at| now < at) {
        return false;
    }
    // A failure already set its own wait; the interval runs from the last
    // attempt or from figures still fresh enough, whichever is later, so a
    // restart does not spend a rationed check on figures read a minute ago.
    let last = if state.failures > 0 {
        None
    } else {
        state.last_attempt_at.max(figures_at)
    };
    since(last).is_none_or(|gap| gap >= interval)
}

fn has_windows(limits: Option<&Limits>) -> bool {
    limits.is_some_and(|limits| limits.primary.is_some() || limits.secondary.is_some())
}

/// Whether a check produced current figures.
pub(super) fn succeeded(plan: Plan, view: &AccountView) -> bool {
    has_windows(view.limits.as_ref())
        && recent_figures(figures_at(view), Utc::now(), plan)
        && !unverified_usage(view)
        && view
            .usage
            .as_ref()
            .is_none_or(|usage| usage.retained_checked_at.is_none())
        && if plan.action == "usage" {
            view.usage
                .as_ref()
                .is_some_and(|usage| usage.availability == "available")
        } else {
            view.status == "signed_in"
        }
}

/// Remember how a check went, by the user or the refresher, and when the next
/// is due.
pub(super) fn note_attempt(
    state: &AppState,
    id: Uuid,
    provider: ProviderKind,
    outcome: std::result::Result<&AccountView, &str>,
) {
    let Some(plan) = plan(provider) else {
        return;
    };
    let now = Utc::now();
    let mut inner = state.accounts.inner.lock().expect("accounts lock");
    let entry = inner.refresh.entry(id).or_default();
    entry.last_attempt_at = Some(now);
    entry.forced = false;
    match outcome {
        Ok(view) if succeeded(plan, view) => {
            entry.failures = 0;
            entry.not_before = None;
            entry.last_error = None;
            entry.last_success_at = Some(now);
            // A refusal that named no reset time lasts until figures say
            // otherwise; one that named a time stands until then, since the
            // window refused may be one the figures do not show.
            if used_up(view.limits.as_ref(), now).is_none()
                && inner
                    .exhausted
                    .get(&id)
                    .is_some_and(|noted| noted.resets_at.is_none())
            {
                inner.exhausted.remove(&id);
            }
        }
        Ok(view) if provider == ProviderKind::Gemini && view.status == "signed_out" => {
            // A confirmed sign-out is a normal state. Check again at the
            // usual interval so signing in outside Tendly is picked up.
            entry.failures = 0;
            entry.not_before = None;
            entry.last_error = None;
        }
        failed => {
            let (retry_after, error) = match failed {
                Ok(view) => (
                    view.usage
                        .as_ref()
                        .and_then(|usage| usage.retry_after_seconds),
                    view.error.clone().or_else(|| {
                        view.usage
                            .as_ref()
                            .map(|usage| usage.availability.replace('_', " "))
                    }),
                ),
                Err(message) => (None, Some(message.to_owned())),
            };
            entry.failures = entry.failures.saturating_add(1);
            entry.last_error = error.or_else(|| Some("no quota was reported".into()));
            let wait = backoff(plan.interval, entry.failures, retry_after);
            entry.not_before = chrono::Duration::from_std(wait).ok().map(|wait| now + wait);
        }
    }
}

/// The first window the figures show used up and not yet reset.
fn used_up(limits: Option<&Limits>, now: DateTime<Utc>) -> Option<(DateTime<Utc>, &'static str)> {
    let limits = limits?;
    [
        (limits.primary.as_ref(), "primary"),
        (limits.secondary.as_ref(), "secondary"),
    ]
    .into_iter()
    .filter_map(|(limit, slot)| {
        let limit = limit?;
        let resets = limit
            .resets_at
            .as_ref()
            .and_then(reset_epoch)
            .and_then(|at| DateTime::from_timestamp(at, 0))?;
        (limit.used_percent >= 100.0 && resets > now).then_some((resets, slot))
    })
    .max_by_key(|(resets, _)| *resets)
}

/// A window's reset time as the clients report it: epoch seconds or
/// milliseconds, or an RFC 3339 string.
pub(crate) fn reset_epoch(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_f64().map(|n| {
            if n > 1e12 {
                (n / 1000.0) as i64
            } else {
                n as i64
            }
        }),
        Value::String(text) => DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|at| at.timestamp())
            .or_else(|| text.parse::<f64>().ok().map(|n| n as i64)),
        _ => None,
    }
}

fn window_name(slot: &str, view: &AccountView) -> &'static str {
    let limit = view.limits.as_ref().and_then(|limits| {
        if slot == "primary" {
            limits.primary.as_ref()
        } else {
            limits.secondary.as_ref()
        }
    });
    match limit.and_then(|limit| limit.window_kind.as_ref()) {
        Some(WindowKind::FiveHour) => "five-hour window used up",
        Some(WindowKind::Weekly) => "weekly window used up",
        None => "quota window used up",
    }
}

/// When the figures on a view were read, if it has any.
pub(super) fn figures_at(view: &AccountView) -> Option<DateTime<Utc>> {
    if !has_windows(view.limits.as_ref()) {
        return None;
    }
    if let Some(captured_at) = view.usage.as_ref().and_then(|usage| usage.captured_at) {
        return DateTime::from_timestamp(captured_at as i64, 0);
    }
    view.usage
        .as_ref()
        .and_then(|usage| usage.retained_checked_at.clone())
        .or_else(|| view.checked_at.clone())
        .and_then(|at| DateTime::parse_from_rfc3339(&at).ok())
        .map(|at| at.with_timezone(&Utc))
}

fn automatic(preferences: &crate::preferences::Preferences, id: Uuid) -> bool {
    preferences.official_auto_refresh == Some(true)
        || preferences.auto_refresh_accounts.contains(&id)
}

/// Add how current the figures are and whether the account is used up.
pub(super) fn annotate(state: &AppState, id: Uuid, view: &mut AccountView) {
    let Some(plan) = plan(view.provider) else {
        return;
    };
    let now = Utc::now();
    let (refresh, noted) = {
        let inner = state.accounts.inner.lock().expect("accounts lock");
        (
            inner.refresh.get(&id).cloned().unwrap_or_default(),
            inner.exhausted.get(&id).cloned(),
        )
    };
    let automatic = automatic(&crate::preferences::load_blocking(state), id);
    let figures = figures_at(view);
    let unconfirmed = has_windows(view.limits.as_ref())
        && (!recent_figures(figures, now, plan) || unverified_usage(view) || refresh.failures > 0);
    // Another route is still the same account, so what an earlier one showed
    // used up stays so below, until a check says otherwise.
    let stale = unconfirmed
        || refresh
            .network_changed
            .is_some_and(|at| figures.is_some_and(|read| read < at));
    let next_check_at = automatic.then(|| {
        if refresh.forced {
            return now;
        }
        if let Some(at) = refresh.not_before.filter(|_| refresh.failures > 0) {
            return at.max(now);
        }
        refresh
            .last_attempt_at
            .max(figures)
            .and_then(|at| {
                chrono::Duration::from_std(plan.interval)
                    .ok()
                    .map(|gap| at + gap)
            })
            .map_or(now, |at| at.max(now))
    });
    view.quota_refresh = Some(QuotaRefresh {
        automatic,
        figures_checked_at: figures.map(|at| at.to_rfc3339()),
        stale,
        last_attempt_at: refresh.last_attempt_at,
        last_success_at: refresh.last_success_at.or(figures),
        next_check_at,
        last_error: refresh.last_error,
        failures: refresh.failures,
    });
    view.exhausted = noted
        .filter(|noted| {
            noted.resets_at.map_or_else(
                || recent_figures(Some(noted.noted_at), now, plan),
                |at| at > now,
            )
        })
        .map(|noted| Exhaustion {
            resets_at: noted.resets_at,
            reason: noted.reason,
            noted_at: noted.noted_at,
        })
        .or_else(|| {
            if unconfirmed {
                return None;
            }
            let (resets_at, slot) = used_up(view.limits.as_ref(), now)?;
            Some(Exhaustion {
                resets_at: Some(resets_at),
                reason: window_name(slot, view).into(),
                noted_at: figures.unwrap_or(now),
            })
        });
}

/// Whether the official account behind an endpoint profile has run out, and
/// until when. For the scheduler: an endpoint whose account is used up should
/// not be given new work until `resets_at`.
#[cfg_attr(not(test), allow(dead_code))] // Offered to the scheduler.
pub fn exhausted(state: &AppState, profile_id: Uuid) -> Option<Exhaustion> {
    let id = account_ids(state)
        .into_iter()
        .find(|id| record(state, *id).is_ok_and(|record| record.profile_id == profile_id))?;
    view(state, id).ok()?.exhausted
}

fn account_ids(state: &AppState) -> Vec<Uuid> {
    let Ok(root) = root_directory(state, false) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .take(2000)
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|id| Uuid::parse_str(id).ok())
        })
        .collect()
}

/// Whether a session error is the provider refusing for quota or rate.
/// Returns whether it means the allowance is used up (rather than a brief
/// rate limit).
pub(super) fn quota_refusal(message: &str) -> Option<bool> {
    match crate::failure::classify(message)? {
        (tendly_domain::StallKind::Quota, _) => Some(true),
        (tendly_domain::StallKind::RateLimit, _) => Some(false),
        _ => None,
    }
}

/// When a refusal says the allowance comes back.
pub(super) fn reset_hint(message: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    crate::failure::resets_at(message, now)
}

/// A session reported an error: when it is a quota refusal, mark its account
/// used up (until the time the refusal names) and check the account again at
/// once. Anything else is ignored.
pub async fn note_session_error(
    state: &AppState,
    session: tendly_domain::SessionId,
    message: &str,
) {
    let Some(used_up) = quota_refusal(message) else {
        return;
    };
    let now = Utc::now();
    let resets_at = reset_hint(message, now);
    let reason = message.chars().take(300).collect::<String>();
    let lookup = state.clone();
    let Ok(Some(id)) = tokio::task::spawn_blocking(move || {
        let session = lookup.store.get_session(session).ok().flatten()?;
        session_account(&lookup, &session)
    })
    .await
    else {
        return;
    };
    {
        let mut inner = state.accounts.inner.lock().expect("accounts lock");
        if used_up {
            inner.exhausted.insert(
                id,
                Noted {
                    resets_at,
                    reason,
                    noted_at: now,
                },
            );
        }
        inner.refresh.entry(id).or_default().forced = true;
    }
    tracing::info!(account = %id, "a session was refused for quota; checking the account again");
    state.accounts.wake.notify_one();
}

/// The endpoint behind an account changed how it reaches the network. What
/// was wrong before may not be now, so forget the failures and their wait and,
/// where the account is checked automatically, ask again at once.
pub fn network_changed(state: &AppState, profile_id: Uuid) {
    let Some(id) = account_ids(state)
        .into_iter()
        .find(|id| record(state, *id).is_ok_and(|record| record.profile_id == profile_id))
    else {
        return;
    };
    forget_failures(state, id);
    let operation = state.accounts.operation(id);
    if let Ok(mut completed) = operation.checks.try_lock() {
        *completed = None;
    } else {
        // A check that started on the old route is still to report.
        let state = state.clone();
        tokio::spawn(async move {
            let guard = operation.lock().await;
            forget_failures(&state, id);
            drop(guard);
            state.accounts.wake.notify_one();
        });
    }
    state.accounts.wake.notify_one();
}

fn forget_failures(state: &AppState, id: Uuid) {
    let mut inner = state.accounts.inner.lock().expect("accounts lock");
    let entry = inner.refresh.entry(id).or_default();
    entry.failures = 0;
    entry.not_before = None;
    entry.last_error = None;
    entry.forced = true;
    entry.network_changed = Some(Utc::now());
    let Some(view) = inner.views.get_mut(&id) else {
        return;
    };
    let failed = view.usage.as_ref().is_some_and(|usage| {
        matches!(
            usage.availability.as_str(),
            "query_failed" | "unauthorized" | "forbidden" | "rate_limited"
        )
    });
    if failed {
        view.error = None;
        // Retained figures stay, dated as they were.
        if let Some(usage) = view
            .usage
            .as_mut()
            .filter(|usage| usage.retained_checked_at.is_some())
        {
            usage.availability = "stale".into();
            usage.retry_after_seconds = None;
        } else {
            view.usage = None;
        }
    }
    if view.status == "error" {
        view.status = "unknown".into();
        view.error = None;
    }
}

/// The official account a session signs in through, if any.
fn session_account(state: &AppState, session: &tendly_domain::Session) -> Option<Uuid> {
    let sources: Vec<&str> = [
        session.native_source_id.as_deref(),
        session
            .endpoint_snapshot
            .as_ref()
            .and_then(|profile| profile.native_config.as_ref())
            .map(|reference| reference.source_id.as_str()),
    ]
    .into_iter()
    .flatten()
    .collect();
    account_ids(state).into_iter().find(|id| {
        record(state, *id).is_ok_and(|record| {
            Some(record.profile_id) == session.endpoint_profile_id
                || sources.iter().any(|source| {
                    *source == format!("account:{id}")
                        || record
                            .native_config
                            .as_ref()
                            .is_some_and(|reference| reference.source_id == *source)
                })
        })
    })
}

/// Each check launches an official client. Bound the number of
/// concurrent processes, but let a slow client run alongside other accounts.
pub(super) async fn refresh_due(state: &AppState) {
    use futures_util::StreamExt;
    let preferences = crate::preferences::load(state).await.unwrap_or_default();
    futures_util::stream::iter(account_ids(state))
        .for_each_concurrent(4, |id| refresh_one(state, &preferences, id))
        .await;
}

async fn refresh_one(state: &AppState, preferences: &crate::preferences::Preferences, id: Uuid) {
    // Check eligibility under the same per-account gate as the read, so
    // a manual refresh cannot race the due check or a proxy change.
    let operation = state.accounts.operation(id);
    let Ok(mut guard) = operation.checks.try_lock() else {
        return;
    };
    let Ok(record) = record(state, id) else {
        return;
    };
    let Some(plan) = plan(record.provider) else {
        return;
    };
    if !automatic(preferences, id) {
        // Not checked automatically; a refusal still clears its own flag.
        if let Some(entry) = state
            .accounts
            .inner
            .lock()
            .expect("accounts lock")
            .refresh
            .get_mut(&id)
        {
            entry.forced = false;
        }
        return;
    }
    let (refresh, figures) = {
        let current = view(state, id).ok();
        let inner = state.accounts.inner.lock().expect("accounts lock");
        (
            inner.refresh.get(&id).cloned().unwrap_or_default(),
            current.as_ref().and_then(figures_at),
        )
    };
    if !due(&refresh, figures, plan.interval, Utc::now()) {
        return;
    }
    let busy = {
        let inner = state.accounts.inner.lock().expect("accounts lock");
        inner.pending.contains_key(&id) || inner.maintenance.contains(&id)
    };
    if busy {
        return;
    }
    let result = check_locked(state, record, plan.action == "usage", &mut guard).await;
    if let Err(error) = result {
        tracing::debug!(account = %id, "automatic quota check failed: {}", error.message);
    }
}

/// Start checking accounts in the background for as long as the server runs.
pub fn spawn_refresher(state: AppState) {
    tokio::spawn(async move {
        // Let startup and session reattachment settle first.
        tokio::time::sleep(Duration::from_secs(5)).await;
        loop {
            refresh_due(&state).await;
            let _ = tokio::time::timeout(TICK, state.accounts.wake.notified()).await;
        }
    });
}

/// Figures become unknown for dispatch after two intervals without a reading.
pub fn quota_figures_fresh(account: &AccountView) -> bool {
    figures_at(account).is_some()
        && account
            .quota_refresh
            .as_ref()
            .is_some_and(|refresh| !refresh.stale)
}

pub(crate) fn quota_observation_fresh(provider: ProviderKind, observed_at: i64) -> bool {
    plan(provider).is_some_and(|plan| {
        recent_figures(DateTime::from_timestamp(observed_at, 0), Utc::now(), plan)
    })
}

fn recent_figures(at: Option<DateTime<Utc>>, now: DateTime<Utc>, plan: Plan) -> bool {
    at.and_then(|at| (now - at).to_std().ok())
        .is_some_and(|age| age <= plan.interval * 2)
}

fn unverified_usage(account: &AccountView) -> bool {
    account.usage.as_ref().is_some_and(|usage| {
        usage.availability == "stale"
            || (usage.source.as_deref() == Some("status_line_capture")
                && usage.availability == "available"
                && usage.captured_at.is_none())
            || (usage.retained_checked_at.is_some() && usage.availability != "cached")
    })
}

/// Read the quota for dispatch, refreshing aged figures before using them.
pub async fn reserve_quota(
    state: &AppState,
    profile: Uuid,
    refresh: bool,
) -> Option<Vec<crate::quota_reserve::Window>> {
    let record = account_ids(state)
        .into_iter()
        .filter_map(|id| record(state, id).ok())
        .find(|record| record.profile_id == profile)?;
    let id = record.id;
    let plan = plan(record.provider)?;
    let current = view(state, id).ok()?;
    if quota_figures_fresh(&current) {
        return Some(quota_windows(&current));
    }
    if !refresh {
        return None;
    }
    let operation = state.accounts.operation(id);
    let mut guard = operation.checks.lock().await;
    let current = view(state, id).ok()?;
    if quota_figures_fresh(&current) {
        return Some(quota_windows(&current));
    }
    {
        let inner = state.accounts.inner.lock().expect("accounts lock");
        if inner.pending.contains_key(&id)
            || inner.maintenance.contains(&id)
            || inner
                .refresh
                .get(&id)
                .is_some_and(|entry| !due(entry, None, plan.interval, Utc::now()))
        {
            return None;
        }
    }
    // A proxy edit or removal may have finished while we waited.
    let record = super::record(state, id).ok()?;
    let checked = check_locked(state, record, plan.action == "usage", &mut guard)
        .await
        .ok()?;
    quota_figures_fresh(&checked).then(|| quota_windows(&checked))
}

pub(crate) fn quota_windows(account: &AccountView) -> Vec<crate::quota_reserve::Window> {
    let now = Utc::now();
    let mut windows = Vec::new();
    if let Some(limits) = account.limits.as_ref() {
        for (slot, limit) in [
            ("primary", &limits.primary),
            ("secondary", &limits.secondary),
        ] {
            let Some(limit) = limit else { continue };
            let resets = limit
                .resets_at
                .as_ref()
                .and_then(reset_epoch)
                .filter(|at| *at > 0)
                .and_then(|at| DateTime::from_timestamp(at, 0));
            // A window past its reset has started over.
            let used = if resets.is_some_and(|at| at <= now) {
                0.0
            } else {
                limit.used_percent.clamp(0.0, 100.0)
            };
            windows.push(crate::quota_reserve::Window {
                window: match limit.window_kind {
                    Some(WindowKind::FiveHour) => "five_hour",
                    Some(WindowKind::Weekly) => "weekly",
                    None => slot,
                },
                remaining_percent: 100.0 - used,
                resets_at: resets.filter(|at| *at > now),
            });
        }
    }
    windows
}

/// Quota as `tendly_list endpoints` shows it.
pub fn quota_summary(account: &AccountView) -> Value {
    let windows: Vec<_> = quota_windows(account)
        .into_iter()
        .map(|window| {
            json!({
                "window": window.window,
                "used_percent": 100.0 - window.remaining_percent,
                "remaining_percent": (window.remaining_percent * 10.0).round() / 10.0,
                "resets_at": window.resets_at,
            })
        })
        .collect();
    let remaining = windows
        .iter()
        .filter_map(|window| window["remaining_percent"].as_f64())
        .reduce(f64::min);
    let refresh = account.quota_refresh.clone().unwrap_or_default();
    json!({
        "account": account.name,
        "status": account.status,
        "plan": account.plan,
        "remaining_percent": remaining,
        "windows": windows,
        "checked_at": refresh.figures_checked_at,
        "stale": refresh.stale,
        "automatic": refresh.automatic,
        "last_attempt_at": refresh.last_attempt_at,
        "next_check_at": refresh.next_check_at,
        "last_error": refresh.last_error,
        "exhausted": account.exhausted,
        "usage": account.usage,
    })
}
