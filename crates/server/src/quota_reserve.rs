//! The dispatch reserve shared by the scheduler, tool results and endpoint menus.
use crate::{ApiError, AppState, balances, db, scheduler::Settings};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tendly_domain::{EndpointProfile, SessionId, Ticket, TicketStage};

#[derive(Debug, Clone, Serialize)]
pub struct Window {
    pub window: &'static str,
    pub remaining_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reserve {
    pub below_reserve: bool,
    unknown: bool,
    threshold_percent: u8,
    windows: Vec<Window>,
    money: Option<MoneyReserve>,
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct MoneyReserve {
    remaining: f64,
    threshold: f64,
    currency: String,
}

impl Reserve {
    pub(crate) fn above_reserve(&self) -> bool {
        let now = Utc::now();
        let active = || {
            self.windows
                .iter()
                .filter(|window| window.resets_at.is_none_or(|at| at > now))
        };
        (active().next().is_some() || self.money.is_some())
            && active().all(|window| window.remaining_percent > f64::from(self.threshold_percent))
            && self
                .money
                .as_ref()
                .is_none_or(|balance| balance.remaining > balance.threshold)
    }

    pub fn warning(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

pub async fn assess(
    state: &AppState,
    profile: &EndpointProfile,
    settings: &Settings,
    refresh: bool,
) -> Result<Reserve, ApiError> {
    let threshold_percent = settings
        .endpoint_reserve_percent
        .get(&profile.id)
        .copied()
        .unwrap_or(settings.quota_reserve_percent);
    let mut windows: Vec<Window> = crate::accounts::reserve_quota(state, profile.id, refresh)
        .await
        .unwrap_or_default();
    let amount_threshold = settings.endpoint_reserve_amount.get(&profile.id).copied();
    let (mut balance, _) = balances::load(state, profile.id).await?;
    let tracked = balance
        .config
        .as_ref()
        .is_some_and(|config| match config.unit {
            balances::Unit::Percentage {} => true,
            balances::Unit::Money { .. } => amount_threshold.is_some(),
        });
    let fresh = |doc: &balances::Document| {
        doc.error.is_none()
            && doc.reading.as_ref().is_some_and(|reading| {
                (Utc::now() - reading.checked_at).num_seconds()
                    <= 2 * balances::REFRESH_INTERVAL_SECS
            })
    };
    if tracked
        && !fresh(&balance)
        && refresh
        && balance
            .attempted_at
            .is_none_or(|at| (Utc::now() - at).num_seconds() >= balances::REFRESH_INTERVAL_SECS)
        && let Ok(view) = balances::query(state, profile.id).await
    {
        balance = view.document;
    }
    let mut money = None;
    if tracked
        && fresh(&balance)
        && let Some(reading) = balance.reading
        && let Ok(value) = reading.value.trim().parse::<f64>()
        && value.is_finite()
    {
        match reading.unit {
            balances::Unit::Percentage {} => windows.push(Window {
                window: "balance",
                remaining_percent: value,
                resets_at: None,
            }),
            balances::Unit::Money { currency } => {
                money = amount_threshold.map(|threshold| MoneyReserve {
                    remaining: value,
                    threshold,
                    currency,
                });
            }
        }
    }
    let message = warning(&profile.name, threshold_percent, &windows, Utc::now()).or_else(|| {
        let balance = money
            .as_ref()
            .filter(|balance| balance.remaining < balance.threshold)?;
        Some(format!(
            "{} 低于保留线（剩 {} {}）",
            profile.name, balance.remaining, balance.currency
        ))
    });
    Ok(Reserve {
        below_reserve: message.is_some(),
        unknown: windows.is_empty() && money.is_none(),
        threshold_percent,
        windows,
        money,
        message,
    })
}

fn warning(name: &str, threshold: u8, windows: &[Window], now: DateTime<Utc>) -> Option<String> {
    let low = windows
        .iter()
        .filter(|w| w.resets_at.is_none_or(|at| at > now))
        .filter(|w| w.remaining_percent < f64::from(threshold))
        .min_by(|a, b| a.remaining_percent.total_cmp(&b.remaining_percent))?;
    let reset = low.resets_at.map_or_else(String::new, |at| {
        let minutes = ((at - now).num_seconds() + 59) / 60;
        if minutes >= 60 {
            format!("，{}h{}m 后重置", minutes / 60, minutes % 60)
        } else {
            format!("，{minutes}m 后重置")
        }
    });
    let remaining = (low.remaining_percent * 10.0).floor() / 10.0;
    Some(format!("{name} 低于保留线（剩 {remaining}%{reset}）"))
}

pub async fn for_ticket(
    state: &AppState,
    ticket: &Ticket,
    settings: &Settings,
    refresh: bool,
) -> Result<Option<Reserve>, ApiError> {
    let Some(id) = ticket.endpoint_id else {
        return Ok(None);
    };
    let Some(profile) = db(state, move |store| store.get_endpoint_profile(id)).await? else {
        return Ok(None);
    };
    assess(state, &profile, settings, refresh).await.map(Some)
}

pub async fn ticket_warning(state: &AppState, ticket: &Ticket) -> Option<String> {
    for_ticket(state, ticket, &crate::scheduler::settings(state), false)
        .await
        .ok()
        .flatten()
        .and_then(|reserve| reserve.message)
}

pub(crate) type Notices = Arc<Mutex<HashMap<SessionId, Notice>>>;

#[derive(Clone)]
pub(crate) struct Notice {
    pub(crate) ticket: tendly_domain::TicketId,
    worker: SessionId,
    brain: SessionId,
    pub(crate) text: String,
    sent: bool,
    pub(crate) queued_at: chrono::DateTime<chrono::Utc>,
}

pub(crate) async fn notify_running(state: &AppState) -> Result<(), ApiError> {
    let settings = crate::scheduler::settings(state);
    let tickets = db(state, |store| store.tickets_in_stage(TicketStage::Running)).await?;
    let mut seen = std::collections::HashSet::new();
    let mut assessed = HashMap::new();
    for ticket in tickets {
        let Some(session) = ticket
            .session_id
            .filter(|id| crate::agent::live(state, *id))
        else {
            continue;
        };
        if ticket.stall.is_some() {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = assessed.entry(ticket.endpoint_id)
        {
            entry.insert(for_ticket(state, &ticket, &settings, true).await?);
        }
        let Some(warning) = assessed[&ticket.endpoint_id]
            .as_ref()
            .and_then(Reserve::warning)
        else {
            continue;
        };
        let id = ticket.requirement_id;
        let Some(requirement) = db(state, move |store| store.requirement(id)).await? else {
            continue;
        };
        seen.insert(session);
        state.reserve_notices.lock().unwrap().entry(session).or_insert_with(|| Notice {
            ticket: ticket.id,
            worker: session,
            brain: requirement.brain_session_id,
            text: format!("\n- {} (ticket {}): {warning}. Its worker is still running. Consider switching endpoints with tendly_ticket restart to continue in the same checkout.", ticket.key, ticket.id),
            sent: false,
            queued_at: chrono::Utc::now(),
        });
    }
    state
        .reserve_notices
        .lock()
        .unwrap()
        .retain(|session, notice| !notice.sent || seen.contains(session));
    Ok(())
}

pub(crate) fn pending_brains(state: &AppState) -> Vec<SessionId> {
    state
        .reserve_notices
        .lock()
        .unwrap()
        .values()
        .filter(|notice| !notice.sent)
        .map(|notice| notice.brain)
        .collect()
}

pub(crate) fn pending(state: &AppState, brain: SessionId) -> Vec<Notice> {
    state
        .reserve_notices
        .lock()
        .unwrap()
        .values()
        .filter(|notice| !notice.sent && notice.brain == brain)
        .cloned()
        .collect()
}

pub(crate) fn delivered(state: &AppState, notices: &[Notice]) {
    let mut all = state.reserve_notices.lock().unwrap();
    for sent in notices {
        if let Some(notice) = all.get_mut(&sent.worker) {
            notice.sent = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_window_below_the_reserve_blocks_until_reset() {
        let now = Utc::now();
        let reset = now + chrono::Duration::minutes(130);
        let windows = [
            Window {
                window: "five_hour",
                remaining_percent: 18.0,
                resets_at: Some(reset),
            },
            Window {
                window: "weekly",
                remaining_percent: 20.0,
                resets_at: None,
            },
        ];
        assert_eq!(
            warning("哈基米 pro", 20, &windows, now).as_deref(),
            Some("哈基米 pro 低于保留线（剩 18%，2h10m 后重置）")
        );
        assert_eq!(warning("哈基米 pro", 20, &windows, reset), None);
        assert_eq!(warning("哈基米 pro", 18, &windows, now), None);
    }
}
