//! Whether an endpoint profile can start a session now, and if not, why.
//!
//! There is no default endpoint: every session, super agent and ticket names
//! one. What keeps that from landing on one that cannot work is this one
//! judgement, shared by the endpoint list the page shows, `tendly_list
//! endpoints`, the create calls that refuse an unusable endpoint, and the
//! scheduler that holds a ticket whose endpoint cannot run it
//! (docs/endpoint-profiles.md).
//!
//! It reads only what Tendly already knows -- the saved key, the account's
//! last sign-in status and usage figures, the last balance reading -- and
//! never asks a provider, so it is cheap enough for every list.
use crate::{ApiError, AppState, db};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use tendly_domain::{EndpointProfile, ProviderKind};
use uuid::Uuid;

/// Why an endpoint cannot start a session. The page translates the code; the
/// agent tools read `text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// It names a key that is neither saved in Tendly nor set on the server,
    /// or an endpoint URL with no key at all.
    NoKey,
    /// Neither a host configuration, a key, an account nor any environment:
    /// a blank home that would need a sign-in of its own.
    Incomplete,
    /// Its official account reports it is signed out.
    SignedOut,
    /// Its official account's last usage reading is at 100% and has not reset.
    QuotaExhausted,
    /// Its balance query last read zero or less.
    BalanceExhausted,
}

impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Reason::NoKey => "Its key is not saved or set",
            Reason::Incomplete => {
                "It is not configured: no host configuration, key or account, so it would need a separate sign-in"
            }
            Reason::SignedOut => "Its account is signed out",
            Reason::QuotaExhausted => "Its account's usage limit is used up until it resets",
            Reason::BalanceExhausted => "Its balance is used up",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usability(pub Option<Reason>);

impl Usability {
    pub fn usable(self) -> bool {
        self.0.is_none()
    }
    /// `usable` and `reason` (a code, or null), as every endpoint list has them.
    pub fn fields(self) -> Value {
        json!({ "usable": self.usable(), "reason": self.0, "reason_text": self.0.map(Reason::text) })
    }
}

/// What the judgement reads about one profile besides the profile itself.
#[derive(Default, Clone)]
pub struct Facts {
    /// The key it names resolves.
    pub key_resolves: bool,
    /// An official account record points at it.
    pub account: Option<AccountFacts>,
    /// The last balance reading, when it has a balance query.
    pub balance: Option<f64>,
}

#[derive(Default, Clone)]
pub struct AccountFacts {
    pub signed_out: bool,
    /// The highest used percentage among windows that have not reset yet.
    pub used_percent: Option<f64>,
}

/// The judgement itself, without I/O, so it can be tested on its own.
pub fn judge(profile: &EndpointProfile, facts: &Facts) -> Usability {
    if profile.provider == ProviderKind::Terminal {
        return Usability(None);
    }
    if let Some(account) = &facts.account {
        if account.signed_out {
            return Usability(Some(Reason::SignedOut));
        }
        if account.used_percent.is_some_and(|used| used >= 100.0) {
            return Usability(Some(Reason::QuotaExhausted));
        }
    } else if profile.native_config.is_none() {
        if profile.secret_ref.is_some() {
            if !facts.key_resolves {
                return Usability(Some(Reason::NoKey));
            }
        } else if profile.endpoint_url.is_some() {
            if profile.environment.is_empty() {
                return Usability(Some(Reason::NoKey));
            }
        } else if profile.environment.is_empty() {
            return Usability(Some(Reason::Incomplete));
        }
    }
    if facts.balance.is_some_and(|value| value <= 0.0) {
        return Usability(Some(Reason::BalanceExhausted));
    }
    Usability(None)
}

/// A window counts until its reset time has passed; one with no reset time
/// counts as reported.
fn window_used(window: &crate::accounts::LimitWindow, now: f64) -> Option<f64> {
    let reset = window.resets_at.as_ref().and_then(|value| match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => chrono::DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|at| at.timestamp() as f64),
        _ => None,
    });
    if reset.is_some_and(|reset| reset <= now) {
        return None;
    }
    Some(window.used_percent)
}

fn account_facts(account: &crate::accounts::AccountView) -> AccountFacts {
    let now = chrono::Utc::now().timestamp() as f64;
    let used_percent = account.limits.as_ref().and_then(|limits| {
        [&limits.primary, &limits.secondary]
            .into_iter()
            .flatten()
            .filter_map(|window| window_used(window, now))
            .reduce(f64::max)
    });
    AccountFacts {
        signed_out: account.status == "signed_out",
        used_percent,
    }
}

fn key_resolves(state: &AppState, reference: Option<&str>) -> bool {
    reference
        .and_then(|value| value.strip_prefix("env:"))
        .is_some_and(|name| crate::secrets::resolve(&state.state_dir, name).is_some())
}

/// Every profile's usability, read once for a whole list.
pub async fn all(
    state: &AppState,
    profiles: &[EndpointProfile],
) -> Result<HashMap<Uuid, Usability>, ApiError> {
    let axum::Json(accounts) = crate::accounts::list(axum::extract::State(state.clone())).await?;
    let mut judged = HashMap::with_capacity(profiles.len());
    for profile in profiles {
        let facts = Facts {
            key_resolves: key_resolves(state, profile.secret_ref.as_deref()),
            account: accounts
                .iter()
                .find(|account| account.profile_id == profile.id)
                .map(account_facts),
            balance: crate::balances::last_value(state, profile.id).await?,
        };
        judged.insert(profile.id, judge(profile, &facts));
    }
    Ok(judged)
}

pub async fn of(state: &AppState, profile: &EndpointProfile) -> Result<Usability, ApiError> {
    Ok(all(state, std::slice::from_ref(profile))
        .await?
        .remove(&profile.id)
        .unwrap_or(Usability(None)))
}

/// The profile a create call names, refused with a clear 400 when it is
/// missing, for another client, or cannot start a session now.
pub async fn require(
    state: &AppState,
    id: Option<Uuid>,
    provider: ProviderKind,
) -> Result<EndpointProfile, ApiError> {
    let id = id.ok_or_else(|| {
        ApiError::bad(format!(
            "Choose an endpoint profile for {}: endpoint_profile_id is required. GET /api/endpoint-profiles lists them, with usable and reason.",
            provider.label()
        ))
    })?;
    let profile = db(state, move |s| s.get_endpoint_profile(id))
        .await?
        .ok_or_else(|| ApiError::bad(format!("No endpoint profile {id}")))?;
    if profile.provider != provider {
        return Err(ApiError::bad(format!(
            "Endpoint {} is for {}, not {}",
            profile.name,
            profile.provider.label(),
            provider.label()
        )));
    }
    refuse_unusable(state, &profile).await?;
    Ok(profile)
}

/// A 400 naming why, when the profile cannot start a session now.
pub async fn refuse_unusable(state: &AppState, profile: &EndpointProfile) -> Result<(), ApiError> {
    if let Some(reason) = of(state, profile).await?.0 {
        return Err(ApiError::bad(format!(
            "Endpoint {} cannot be used: {}. Choose another endpoint, or fix it in Settings → Endpoint profiles.",
            profile.name,
            reason.text()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> EndpointProfile {
        EndpointProfile {
            environment: Default::default(),
            id: Uuid::new_v4(),
            name: "p".into(),
            provider: ProviderKind::Codex,
            endpoint_url: None,
            model: None,
            permission_mode: "native".into(),
            secret_ref: None,
            proxy_url: None,
            effort: None,
            model_aliases: Default::default(),
            models: Vec::new(),
            api: None,
            key_header: None,
            native_config: None,
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn a_blank_profile_is_incomplete() {
        assert_eq!(
            judge(&profile(), &Facts::default()).0,
            Some(Reason::Incomplete)
        );
    }

    #[test]
    fn a_key_must_resolve() {
        let mut p = profile();
        p.secret_ref = Some("env:TENDLY_SECRET_X".into());
        assert_eq!(judge(&p, &Facts::default()).0, Some(Reason::NoKey));
        let facts = Facts {
            key_resolves: true,
            ..Default::default()
        };
        assert!(judge(&p, &facts).usable());
        p.secret_ref = None;
        p.endpoint_url = Some("https://example.test/v1".into());
        assert_eq!(judge(&p, &Facts::default()).0, Some(Reason::NoKey));
    }

    #[test]
    fn a_host_configuration_is_usable_until_its_account_says_otherwise() {
        let mut p = profile();
        p.native_config = Some(tendly_domain::NativeConfigReference {
            source_id: "codex-default".into(),
            config_dir: "/home/x/.codex".into(),
            config_env: None,
        });
        assert!(judge(&p, &Facts::default()).usable());
        let signed_out = Facts {
            account: Some(AccountFacts {
                signed_out: true,
                used_percent: None,
            }),
            ..Default::default()
        };
        assert_eq!(judge(&p, &signed_out).0, Some(Reason::SignedOut));
        let full = Facts {
            account: Some(AccountFacts {
                signed_out: false,
                used_percent: Some(100.0),
            }),
            ..Default::default()
        };
        assert_eq!(judge(&p, &full).0, Some(Reason::QuotaExhausted));
        let some_left = Facts {
            account: Some(AccountFacts {
                signed_out: false,
                used_percent: Some(77.0),
            }),
            ..Default::default()
        };
        assert!(judge(&p, &some_left).usable());
    }

    #[test]
    fn a_spent_balance_is_unusable() {
        let mut p = profile();
        p.secret_ref = Some("env:K".into());
        let facts = Facts {
            key_resolves: true,
            balance: Some(0.0),
            ..Default::default()
        };
        assert_eq!(judge(&p, &facts).0, Some(Reason::BalanceExhausted));
        let facts = Facts {
            balance: Some(3.5),
            ..facts
        };
        assert!(judge(&p, &facts).usable());
    }

    #[test]
    fn a_window_past_its_reset_no_longer_counts() {
        let window = |resets_at| crate::accounts::LimitWindow {
            used_percent: 100.0,
            window_minutes: None,
            resets_at,
            window_kind: None,
            mapping_basis: None,
        };
        assert_eq!(window_used(&window(Some(json!(1000))), 2000.0), None);
        assert_eq!(
            window_used(&window(Some(json!(3000))), 2000.0),
            Some(100.0)
        );
        assert_eq!(window_used(&window(None), 2000.0), Some(100.0));
    }
}
