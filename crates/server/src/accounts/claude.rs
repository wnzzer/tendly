//! Claude Code accounts: `claude auth status` for who is signed in, and the
//! official OAuth usage endpoint, falling back to a status line capture, for
//! subscription usage. Sign-in, logout and quota resets stay in the native CLI.
//!
//! The usage check reads the client's own OAuth credential from its native
//! store, in memory only, to ask the provider's endpoint. It is never returned,
//! stored or refreshed here.

use super::*;
use crate::endpoint_network::Otherwise;

const API: &str = "https://api.anthropic.com/api/oauth";
const MAX_STORED: u64 = 512 * 1024;
const MAX_CAPTURE: u64 = 256 * 1024;
/// How old a capture may be and still count as current, in seconds.
const CAPTURE_FRESH: f64 = 30.0 * 60.0;

pub(super) async fn run(
    operation: &Operation<'_>,
    job: Job,
) -> std::result::Result<Report, Failure> {
    match job {
        Job::Read {
            refresh_token: false,
        } => status(&operation.spec).await,
        Job::Usage => usage(operation, API).await,
        _ => Err(Failure::Unsupported),
    }
}

async fn status(spec: &SpawnSpec) -> std::result::Result<Report, Failure> {
    let printed = run_client(
        spec,
        &["auth", "status", "--json"],
        Duration::from_secs(15),
        64 * 1024,
    )
    .await
    .map_err(|error| match error {
        RunError::TimedOut => Failure::TimedOut,
        RunError::NotStarted | RunError::TooMuch => Failure::Incomplete,
    })?;
    // Signed out exits with a failure code too, so the answer alone counts.
    let answer: Value = serde_json::from_str(&printed.output).map_err(|_| Failure::Unsupported)?;
    Ok(Report {
        status: match answer["loggedIn"].as_bool() {
            Some(true) => "signed_in",
            Some(false) => "signed_out",
            None => return Err(Failure::Unsupported),
        },
        email: shown(&answer["email"], 240),
        plan: shown(&answer["subscriptionType"], 80),
        capabilities: Capabilities {
            usage: true,
            ..Capabilities::default()
        },
        ..Report::default()
    })
}

pub(super) async fn usage(
    operation: &Operation<'_>,
    api: &str,
) -> std::result::Result<Report, Failure> {
    let mut report = status(&operation.spec).await?;
    let token = if report.status == "signed_in" {
        access_token(operation).await
    } else {
        None
    };
    let mut refused = None;
    let mut client = None;
    if token.is_some() {
        match http_client(operation, api) {
            Ok(built) => client = Some(built),
            // Not asked at all: its message names the setting to correct.
            Err(error) => {
                report.error = Some(error.message);
                refused = Some(Refused {
                    availability: "query_failed",
                    retry_after: None,
                    timed_out: false,
                });
            }
        }
    }
    if let (Some(token), Some(client)) = (&token, client) {
        let api = Api {
            client,
            base: api,
            token,
            agent: user_agent(&operation.spec).await,
        };
        let (profile, usage) = tokio::join!(api.get("profile"), api.get("usage"));
        // A failed profile must neither hide the official percentages nor
        // leave an earlier subscription's capacity in place.
        if let Some((plan, tier)) = profile.ok().as_ref().and_then(parse_profile) {
            report.plan = Some(plan);
            report.quota_tier = Some(tier);
        }
        match usage {
            Ok(usage) => {
                let limits = parse_oauth_limits(&usage);
                let reported = limits.primary.is_some() || limits.secondary.is_some();
                report.limits = Some(limits);
                report.usage = Some(UsageView {
                    source: Some("claude_oauth_usage".into()),
                    ..availability(if reported {
                        "available"
                    } else {
                        "not_reported"
                    })
                });
                return Ok(report);
            }
            // A local capture may still be usable, so carry on to it.
            Err(failure) => refused = Some(failure),
        }
    }
    let home = operation
        .reference
        .config_env
        .as_deref()
        .map_or(operation.config_dir(), Path::new);
    let path = home.join("tendly/statusline.json");
    let capture_path = Some(path.to_string_lossy().into_owned());
    let Some(capture) = read_json(&path, MAX_CAPTURE) else {
        // A failed query says why. Only when none ran is the missing
        // credential or capture what is described.
        if refused.as_ref().is_some_and(|refused| refused.timed_out) {
            report.error = Some(Failure::TimedOut.message().into());
        }
        report.limits = Some(Limits::default());
        report.usage = Some(match refused {
            Some(refused) => UsageView {
                retry_after_seconds: refused.retry_after,
                capture_path,
                ..availability(refused.availability)
            },
            None => UsageView {
                capture_path,
                ..availability(if operation.reference.config_env.is_some() {
                    "capture_missing"
                } else {
                    "credential_unavailable"
                })
            },
        });
        return Ok(report);
    };
    let limits = parse_captured_limits(&capture);
    let captured_at = numeric(&capture["captured_at"]);
    let now = chrono::Utc::now().timestamp() as f64;
    let fresh = captured_at.is_some_and(|at| (0.0..=CAPTURE_FRESH).contains(&(now - at)));
    let state = if limits.primary.is_none() && limits.secondary.is_none() {
        "not_reported"
    } else if fresh {
        "available"
    } else {
        "stale"
    };
    report.limits = Some(limits);
    report.usage = Some(UsageView {
        source: Some("status_line_capture".into()),
        capture_path,
        captured_at,
        ..availability(state)
    });
    Ok(report)
}

fn availability(availability: &str) -> UsageView {
    UsageView {
        availability: availability.into(),
        capture_path: None,
        captured_at: None,
        source: None,
        retry_after_seconds: None,
        retained_checked_at: None,
    }
}

// ---- The client's own credential ----

fn read_json(path: &Path, limit: u64) -> Option<Value> {
    if fs::metadata(path).ok()?.len() > limit {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

async fn access_token(operation: &Operation<'_>) -> Option<String> {
    // macOS Claude Code keeps it in the Keychain. Only the default home may
    // use that shared item: an isolated account must never authenticate as the
    // host's own.
    #[cfg(target_os = "macos")]
    if operation.reference.config_env.is_none()
        && env::var_os("HOME")
            .and_then(|home| dunce::canonicalize(PathBuf::from(home).join(".claude")).ok())
            .is_some_and(|home| home == operation.config_dir())
    {
        let spec = SpawnSpec {
            program: "/usr/bin/security".into(),
            ..operation.spec.clone()
        };
        let stored = run_client(
            &spec,
            &[
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ],
            Duration::from_secs(4),
            MAX_STORED,
        )
        .await
        .ok()
        .filter(|printed| printed.code == Some(0))
        .and_then(|printed| serde_json::from_str(&printed.output).ok());
        if let Some(token) = stored.as_ref().and_then(parse_credential) {
            return Some(token);
        }
    }
    [".credentials.json", "credentials.json"]
        .iter()
        .find_map(|name| {
            parse_credential(&read_json(&operation.config_dir().join(name), MAX_STORED)?)
        })
}

pub(super) fn parse_credential(stored: &Value) -> Option<String> {
    [
        &stored["claudeAiOauth"],
        &stored["claude_ai_oauth"],
        &stored["oauth"],
        stored,
    ]
    .into_iter()
    .flat_map(|held| [&held["accessToken"], &held["access_token"]])
    .filter_map(|token| token.as_str().map(str::trim))
    .find(|token| !token.is_empty())
    .map(str::to_owned)
}

// ---- The official endpoint ----

/// The way Claude Code itself would go: the account's or its endpoint's proxy,
/// and the one in the client's own settings, never one the server's
/// environment names.
fn http_client(operation: &Operation<'_>, api: &str) -> Result<reqwest::Client> {
    let url = url::Url::parse(api).map_err(ApiError::internal)?;
    let own_directory = operation.record.native_config.is_none();
    let builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none());
    network(operation.state, operation.record)?
        .with_claude_settings(operation.config_dir(), own_directory)
        .route(&url, Otherwise::Direct)?
        .client(builder)
        .build()
        .map_err(|_| ApiError::bad("Unable to configure the usage query"))
}

/// The endpoint answers only Claude Code: without its user agent every request
/// is refused with 429, which reads as a rate limit that never clears.
async fn user_agent(spec: &SpawnSpec) -> String {
    let version = run_client(spec, &["--version"], Duration::from_secs(4), 4096)
        .await
        .ok()
        .and_then(|printed| {
            let version = printed.output.split_whitespace().next()?.to_owned();
            let numbers: Vec<_> = version.split('.').collect();
            (numbers.len() == 3 && numbers.iter().all(|n| n.parse::<u32>().is_ok()))
                .then_some(version)
        });
    format!("claude-code/{}", version.as_deref().unwrap_or("2.1.0"))
}

struct Api<'a> {
    client: reqwest::Client,
    base: &'a str,
    token: &'a str,
    agent: String,
}

/// Why a query failed: a rate limit clears by itself, a refused credential
/// needs a native sign-in, and only the rest is worth blaming on the network.
/// The answer's body is the provider's diagnostics and is never kept.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refused {
    pub(super) availability: &'static str,
    pub(super) retry_after: Option<u64>,
    pub(super) timed_out: bool,
}

impl Api<'_> {
    async fn get(&self, path: &str) -> std::result::Result<Value, Refused> {
        let failed = |timed_out| Refused {
            availability: "query_failed",
            retry_after: None,
            timed_out,
        };
        let mut response = self
            .client
            .get(format!("{}/{path}", self.base))
            .bearer_auth(self.token)
            .header("accept", "application/json")
            .header("content-type", "application/json")
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("user-agent", &self.agent)
            .send()
            .await
            .map_err(|error| failed(error.is_timeout()))?;
        if !response.status().is_success() {
            return Err(Refused {
                availability: match response.status().as_u16() {
                    429 => "rate_limited",
                    401 => "unauthorized",
                    // The credential may be fine: a refused region or
                    // network, or an account without access, answers so too.
                    403 => "forbidden",
                    _ => "query_failed",
                },
                retry_after: response
                    .headers()
                    .get("retry-after")
                    .and_then(|value| retry_after(value.to_str().ok()?, chrono::Utc::now())),
                timed_out: false,
            });
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| failed(error.is_timeout()))?
        {
            body.extend_from_slice(&chunk);
            if body.len() as u64 > MAX_STORED {
                return Err(failed(false));
            }
        }
        serde_json::from_slice(&body).map_err(|_| failed(false))
    }
}

/// Retry-After is either seconds or an HTTP date. More than a day would only
/// mislead, and a time already past is no wait.
pub(super) fn retry_after(header: &str, now: chrono::DateTime<chrono::Utc>) -> Option<u64> {
    let header = header.trim();
    let seconds = header.parse::<i64>().ok().or_else(|| {
        let date = chrono::DateTime::parse_from_rfc2822(header).ok()?;
        Some((date.to_utc() - now).num_seconds())
    })?;
    Some(seconds.clamp(0, 86400) as u64)
}

/// The plan's name, and the raw organization and tier pair that tells one
/// capacity from another, including tiers there is no name for yet.
pub(super) fn parse_profile(profile: &Value) -> Option<(String, String)> {
    let organization = &profile["organization"];
    let kind = shown(&organization["organization_type"], 80)?;
    let tier = shown(&organization["rate_limit_tier"], 120)?;
    let plan = match (kind.as_str(), tier.as_str()) {
        ("claude_max", "default_claude_max_5x") => "max 5x",
        ("claude_max", "default_claude_max_20x") => "max 20x",
        _ => kind.strip_prefix("claude_").unwrap_or(&kind),
    };
    Some((plan.to_owned(), json!([kind, tier]).to_string()))
}

/// The endpoint and the status line name the same windows, and both report
/// percentage points: 1 is 1% used, not a window used up.
fn parse_windows(limits: &Value, used: &str, basis: Option<WindowMappingBasis>) -> Limits {
    let window = |name: &str, minutes: f64, kind: WindowKind| {
        let value = &limits[name];
        Some(LimitWindow {
            used_percent: numeric(&value[used]).filter(|used| *used <= 100.0)?,
            window_minutes: Some(minutes),
            resets_at: match &value["resets_at"] {
                Value::String(at) => chrono::DateTime::parse_from_rfc3339(at)
                    .ok()
                    .map(|at| json!(at.timestamp_millis() as f64 / 1000.0)),
                at => numeric(at).map(|_| at.clone()),
            },
            window_kind: Some(kind),
            mapping_basis: basis.clone(),
        })
    };
    Limits {
        primary: window("five_hour", 300.0, WindowKind::FiveHour),
        secondary: window("seven_day", 10080.0, WindowKind::Weekly),
        ..Limits::default()
    }
}
pub(super) fn parse_oauth_limits(usage: &Value) -> Limits {
    let limits = usage.get("rate_limits").unwrap_or(usage);
    parse_windows(limits, "utilization", None)
}
pub(super) fn parse_captured_limits(capture: &Value) -> Limits {
    let limits = capture.get("rate_limits").unwrap_or(capture);
    parse_windows(
        limits,
        "used_percentage",
        Some(WindowMappingBasis::StatusLineWindow),
    )
}
