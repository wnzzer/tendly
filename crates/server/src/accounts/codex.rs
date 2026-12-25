//! Codex accounts, through the official app-server account RPCs: sign-in,
//! logout, quota windows and earned rate-limit resets.

use super::*;
use crate::app_server::{AppServer, Error};

/// How long a sign-in waits for the person to finish it.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const UNAVAILABLE: &str = "Official quota information is unavailable for this client or account.";

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Refused(-32601) => Self::Unsupported,
            Error::Refused(_) => Self::Refused,
            Error::TimedOut => Self::TimedOut,
            Error::NotStarted | Error::Closed => Self::Incomplete,
        }
    }
}

pub(super) async fn run(
    operation: &mut Operation<'_>,
    job: Job,
) -> std::result::Result<Report, Failure> {
    let mut server = AppServer::start(&operation.spec, "tendly_accounts", 4 * 1024 * 1024).await?;
    let result = perform(operation, &mut server, job).await;
    server.close().await;
    result
}

async fn perform(
    operation: &mut Operation<'_>,
    server: &mut AppServer,
    job: Job,
) -> std::result::Result<Report, Failure> {
    let mut refresh = false;
    match job {
        Job::Read { refresh_token } => refresh = refresh_token,
        Job::Usage => {}
        Job::Login { device } => login(operation, server, device).await?,
        Job::Logout => {
            server.request("account/logout", json!({})).await?;
        }
        Job::ResetQuota {
            idempotency_key,
            credit_id,
            retry_authorized,
        } => {
            // Official credits are read again right before one is consumed; a
            // figure the page showed can never authorize a reset.
            let limits = server.request("account/rateLimits/read", json!({})).await?;
            if !retry_authorized && !may_reset(&limits, credit_id.as_deref()) {
                return Err(Failure::Incomplete);
            }
            operation
                .authorize_reset(&idempotency_key)
                .map_err(|_| Failure::Incomplete)?;
            let mut params = json!({"idempotencyKey": idempotency_key});
            if let Some(credit) = credit_id {
                params["creditId"] = json!(credit);
            }
            let result = server
                .request("account/rateLimitResetCredit/consume", params)
                .await?;
            let outcome = result["outcome"]
                .as_str()
                .filter(|outcome| {
                    matches!(
                        *outcome,
                        "reset" | "alreadyRedeemed" | "nothingToReset" | "noCredit"
                    )
                })
                .ok_or(Failure::Incomplete)?;
            operation
                .reset_done(outcome)
                .map_err(|_| Failure::Incomplete)?;
        }
    }
    read(server, refresh).await
}

fn may_reset(limits: &Value, credit_id: Option<&str>) -> bool {
    parse_limits(limits).reset_credits.unwrap_or(0) > 0
        && credit_id.is_none_or(|id| {
            limits["rateLimitResetCredits"]["credits"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|credit| credit["id"] == id && credit["status"] == "available")
        })
}

/// Hold the app-server that started a sign-in until it says how that ended.
async fn login(
    operation: &mut Operation<'_>,
    server: &mut AppServer,
    device: bool,
) -> std::result::Result<(), Failure> {
    let kind = if device {
        "chatgptDeviceCode"
    } else {
        "chatgpt"
    };
    let login = server
        .request("account/login/start", json!({"type": kind}))
        .await?;
    let id = login["loginId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(Failure::Incomplete)?;
    let url = [&login["verificationUrl"], &login["authUrl"]]
        .into_iter()
        .find_map(Value::as_str)
        .ok_or(Failure::Incomplete)?;
    operation
        .login_started(LoginView {
            url: url.to_owned(),
            id: shown(&login["loginId"], 128),
            user_code: shown(&login["userCode"], 128),
        })
        .map_err(|_| Failure::Incomplete)?;
    let cancel = operation.cancel.take();
    let cancelled = async {
        match cancel {
            // A dropped sender is a caller that is gone.
            Some(cancel) => drop(cancel.await),
            None => std::future::pending().await,
        }
    };
    let ended = tokio::select! {
        ended = server.notified("account/login/completed", |params| params["loginId"] == id) => Some(ended?),
        () = cancelled => None,
        () = tokio::time::sleep(LOGIN_TIMEOUT) => None,
    };
    match ended {
        Some(ended) if ended["success"] == true => Ok(()),
        Some(_) => Err(Failure::Incomplete),
        None => {
            // Closing the native process also closes this attempt.
            let _ = server
                .request("account/login/cancel", json!({"loginId": id}))
                .await;
            Ok(())
        }
    }
}

async fn read(server: &mut AppServer, refresh: bool) -> std::result::Result<Report, Failure> {
    let response = server
        .request("account/read", json!({"refreshToken": refresh}))
        .await?;
    let mut report = parse_account(&response)?;
    if response["account"]["type"] == "chatgpt" {
        match server.request("account/rateLimits/read", json!({})).await {
            Ok(limits) => {
                let limits = parse_limits(&limits);
                report.capabilities.quota = true;
                report.capabilities.reset_quota = limits.reset_credits.unwrap_or(0) > 0;
                if limits.primary.is_none() && limits.secondary.is_none() {
                    report.error = Some(UNAVAILABLE.into());
                }
                report.limits = Some(limits);
            }
            Err(Error::TimedOut) => report.error = Some(Failure::TimedOut.message().into()),
            Err(_) => report.error = Some(UNAVAILABLE.into()),
        }
    }
    Ok(report)
}

/// An answer of a shape not known here is unsupported, never guessed to be
/// signed in or out.
pub(super) fn parse_account(response: &Value) -> std::result::Result<Report, Failure> {
    let account = response.get("account").ok_or(Failure::Unsupported)?;
    if !account.is_null()
        && !matches!(
            account["type"].as_str(),
            Some("chatgpt" | "apiKey" | "amazonBedrock")
        )
    {
        return Err(Failure::Unsupported);
    }
    Ok(Report {
        status: if account.is_null() {
            "signed_out"
        } else {
            "signed_in"
        },
        email: shown(&account["email"], 240),
        plan: shown(&account["planType"], 80),
        capabilities: Capabilities {
            login: true,
            refresh_token: true,
            logout: true,
            ..Capabilities::default()
        },
        ..Report::default()
    })
}

pub(super) fn parse_limits(response: &Value) -> Limits {
    let limits = [
        &response["rateLimitsByLimitId"]["codex"],
        &response["rateLimits"],
    ]
    .into_iter()
    .find(|limits| !limits.is_null())
    .unwrap_or(&Value::Null);
    // Codex names its windows `primary` and `secondary`. A friendly kind is
    // attached only when the official duration is an exact known window.
    let window = |value: &Value| {
        let minutes = numeric(&value["windowDurationMins"]);
        let window_kind = match minutes {
            Some(300.0) => Some(WindowKind::FiveHour),
            Some(10080.0) => Some(WindowKind::Weekly),
            _ => None,
        };
        Some(LimitWindow {
            used_percent: numeric(&value["usedPercent"])?,
            window_minutes: minutes,
            resets_at: numeric(&value["resetsAt"]).map(|_| value["resetsAt"].clone()),
            mapping_basis: window_kind
                .is_some()
                .then_some(WindowMappingBasis::DurationMinutes),
            window_kind,
        })
    };
    let credits = &response["rateLimitResetCredits"];
    // Only available credits, soonest expiry first; one without an expiry
    // never expires. The backend may list fewer than the count.
    let details = credits["credits"].as_array().map(|rows| {
        let mut details: Vec<_> = rows
            .iter()
            .filter(|credit| credit["status"] == "available")
            .map(|credit| ResetCreditDetail {
                expires_at: numeric(&credit["expiresAt"]),
                granted_at: numeric(&credit["grantedAt"]),
                title: shown(&credit["title"], 240),
            })
            .collect();
        let expiry = |detail: &ResetCreditDetail| detail.expires_at.unwrap_or(f64::INFINITY);
        details.sort_by(|a, b| expiry(a).total_cmp(&expiry(b)));
        details
    });
    Limits {
        primary: window(&limits["primary"]),
        secondary: window(&limits["secondary"]),
        reset_credits: credits["availableCount"].as_u64(),
        // An earned credit counts as official only when it came from the
        // client's own object, so the page never presents a made-up one.
        reset_credits_source: credits.is_object().then_some(ResetCreditsSource::Official),
        reset_credit_details: details,
    }
}
