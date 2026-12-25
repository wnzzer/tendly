//! Antigravity owns sign-in and knows where its credentials are stored. Its
//! non-interactive `usage` command reads quota without starting a conversation.

use super::*;
use std::time::Instant;

const MAX_OUTPUT: u64 = 64 * 1024;
const QUOTA_TIMEOUT: Duration = Duration::from_secs(45);

pub(super) async fn run(
    operation: &Operation<'_>,
    job: Job,
) -> std::result::Result<Report, Failure> {
    if !matches!(job, Job::Read { .. } | Job::Usage) {
        return Err(Failure::Unsupported);
    }
    let mut report = quota(operation).await.unwrap_or_else(|error| Report {
        status: "error",
        error: Some(error),
        usage: Some(usage("query_failed")),
        ..Report::default()
    });
    report.capabilities.usage = true;
    Ok(report)
}

fn usage(availability: &str) -> UsageView {
    UsageView {
        availability: availability.into(),
        source: Some("agy_quota".into()),
        capture_path: None,
        captured_at: None,
        retry_after_seconds: None,
        retained_checked_at: None,
    }
}

/// agy finds its home only as `$HOME/.gemini`, so a home other than the host's
/// is reached through a scratch HOME whose `.gemini` is that directory.
struct ScratchHome(PathBuf);
impl ScratchHome {
    fn new(config_dir: &Path) -> std::io::Result<Self> {
        let home = Self(env::temp_dir().join(format!("tendly-gemini-{}", Uuid::new_v4())));
        fs::create_dir(&home.0)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(config_dir, home.0.join(".gemini"))?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(config_dir, home.0.join(".gemini"))?;
        Ok(home)
    }
}
impl Drop for ScratchHome {
    fn drop(&mut self) {
        // Removes the link, never what it points to.
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn quota(operation: &Operation<'_>) -> std::result::Result<Report, String> {
    let mut spec = operation.spec.clone();
    let _home = if operation.reference.config_env.is_some() {
        let home = ScratchHome::new(operation.config_dir())
            .map_err(|_| "agy could not read this account’s quota.")?;
        spec.env
            .insert("HOME".into(), home.0.to_string_lossy().into_owned());
        spec.cwd = home.0.clone();
        Some(home)
    } else {
        None
    };
    let deadline = Instant::now() + QUOTA_TIMEOUT;
    let ask = async |args: &[&str]| {
        run_client(
            &spec,
            args,
            deadline.saturating_duration_since(Instant::now()),
            MAX_OUTPUT,
        )
        .await
        .map_err(|error| match error {
            RunError::NotStarted => "Native Antigravity client (agy) is unavailable.",
            RunError::TimedOut => {
                "agy did not answer within 45 seconds; it may not be able to reach Google."
            }
            RunError::TooMuch => "agy exceeded the account usage output limit.",
        })
    };
    let signed_out = || Report {
        status: "signed_out",
        error: Some(
            "Antigravity is signed out. Sign in with agy, then refresh official status.".into(),
        ),
        usage: Some(usage("not_reported")),
        ..Report::default()
    };
    let mut email = None;
    let mut printed = ask(&["usage"]).await?;
    if printed.code == Some(1)
        && says(&printed.diagnostic, |line| {
            line == "unknown subcommand: usage"
        })
    {
        // Older agy needs a local sign-in before running the print-mode command.
        match legacy_sign_in(operation.config_dir())? {
            Some(signed_in_as) => email = signed_in_as,
            None => return Ok(signed_out()),
        }
        printed = ask(&["-p", "/quota"]).await?;
    }
    // Only agy's explicit sign-in instruction. Transport and other failures do
    // not establish anything about the account's sign-in.
    if printed.code == Some(1)
        && says(&printed.diagnostic, |line| {
            line.starts_with("please sign in to view account usage.")
        })
    {
        return Ok(signed_out());
    }
    if printed.code != Some(0) {
        let code = printed
            .code
            .map_or_else(|| "a signal".into(), |code| code.to_string());
        return Err(format!(
            "agy usage exited with {code}; see agy's log under antigravity-cli."
        ));
    }
    let limits = parse_quota(&printed.output);
    if limits.primary.is_none() && limits.secondary.is_none() {
        return Ok(Report {
            status: "error",
            error: Some("agy did not report account quota.".into()),
            usage: Some(usage("not_reported")),
            ..Report::default()
        });
    }
    Ok(Report {
        status: "signed_in",
        email,
        limits: Some(limits),
        usage: Some(usage("available")),
        ..Report::default()
    })
}

fn says(diagnostic: &str, wanted: impl Fn(&str) -> bool) -> bool {
    diagnostic.lines().any(|line| {
        let line = line.trim_end().to_ascii_lowercase();
        wanted(line.strip_prefix("error:").unwrap_or(&line).trim_start())
    })
}

/// Whether an older agy's own file shows a sign-in, and as whom if it says.
fn legacy_sign_in(home: &Path) -> std::result::Result<Option<Option<String>>, &'static str> {
    let raw = match fs::read(home.join("antigravity-cli/antigravity-oauth-token")) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("The legacy Antigravity sign-in file could not be read."),
    };
    if raw.len() as u64 > MAX_OUTPUT {
        return Ok(None);
    }
    let stored: Value = serde_json::from_slice(&raw)
        .map_err(|_| "The legacy Antigravity sign-in file could not be read.")?;
    Ok(stored["token"]
        .is_object()
        .then(|| shown(&stored["id_token_email"], 200)))
}

/// `agy usage` and the old `/quota` command print one window per line: the
/// model group, the window, what is left of it and when it resets, tab-separated:
/// `Gemini Models<TAB>Five Hour Limit Remaining<TAB>99%<TAB>2026-11-25T16:14:10Z`.
/// The first group, agy's own Gemini models, fills the account's two windows;
/// the Claude and GPT models it also serves are limited separately and not shown.
pub(super) fn parse_quota(output: &str) -> Limits {
    let mut limits = Limits::default();
    let mut first = None;
    for line in output.lines() {
        let mut fields = line.split('\t').map(str::trim);
        let (Some(group), Some(label), Some(left)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let label = label.to_ascii_lowercase();
        let (kind, minutes) = if ["five hour", "five-hour", "fivehour"]
            .iter()
            .any(|name| label.contains(name))
        {
            (WindowKind::FiveHour, 300.0)
        } else if label.contains("week") {
            (WindowKind::Weekly, 10080.0)
        } else {
            continue;
        };
        let Some(left) = left
            .trim_end_matches('%')
            .trim_end()
            .parse::<f64>()
            .ok()
            .filter(|left| (0.0..=100.0).contains(left))
        else {
            continue;
        };
        if group.is_empty() || *first.get_or_insert(group) != group {
            continue;
        }
        let slot = match kind {
            WindowKind::FiveHour => &mut limits.primary,
            WindowKind::Weekly => &mut limits.secondary,
        };
        *slot = Some(LimitWindow {
            used_percent: ((100.0 - left) * 100.0).round() / 100.0,
            window_minutes: Some(minutes),
            // A window not yet started reports the epoch itself as its reset time.
            resets_at: fields
                .next()
                .and_then(|reset| chrono::DateTime::parse_from_rfc3339(reset).ok())
                .map(|reset| reset.timestamp())
                .filter(|reset| *reset > 0)
                .map(Value::from),
            window_kind: Some(kind),
            mapping_basis: None,
        });
    }
    limits
}
