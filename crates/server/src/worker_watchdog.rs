//! Deterministic progress checks for dispatched workers.
use crate::{AppState, Result, db};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, time::Duration};
use tendly_domain::{ReportState, Session, SessionId, Ticket, TicketStage};
use tendly_persistence::NewReport;

pub use tendly_persistence::WATCHDOG_NOTICE_PREFIX as NOTICE;
const CONTINUE: &str = "Tendly watchdog: Your turn was interrupted. Check git status and git log, then continue from where you left off.";

#[derive(Default, Serialize, Deserialize)]
pub struct Observation {
    pub last_progress: Option<DateTime<Utc>>,
    pub warning: Option<String>,
    fingerprint: Option<u64>,
    resumed: Option<DateTime<Utc>>,
}

pub(crate) async fn latest_worker_report(
    state: &AppState,
    session: SessionId,
) -> Result<Option<tendly_domain::AgentReport>> {
    let latest = db(state, move |store| store.reports(session, 1))
        .await?
        .pop();
    worker_report(state, session, latest).await
}

async fn worker_report(
    state: &AppState,
    session: SessionId,
    latest: Option<tendly_domain::AgentReport>,
) -> Result<Option<tendly_domain::AgentReport>> {
    if !latest
        .as_ref()
        .is_some_and(|report| report.summary.starts_with(NOTICE))
    {
        return Ok(latest);
    }
    Ok(db(state, move |store| store.reports(session, 20))
        .await?
        .into_iter()
        .rev()
        .find(|report| !report.summary.starts_with(NOTICE)))
}

fn path(state: &AppState, session: SessionId) -> std::path::PathBuf {
    state.state_dir.join("watchdog").join(session.to_string())
}

pub async fn observation(state: &AppState, session: SessionId) -> Observation {
    tokio::fs::read(path(state, session))
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

async fn save(state: &AppState, session: SessionId, sample: &Observation) -> Result<()> {
    let path = path(state, session);
    let temp = path.with_extension("tmp");
    tokio::fs::create_dir_all(path.parent().expect("watchdog directory"))
        .await
        .map_err(crate::ApiError::internal)?;
    tokio::fs::write(
        &temp,
        serde_json::to_vec(sample).map_err(crate::ApiError::internal)?,
    )
    .await
    .map_err(crate::ApiError::internal)?;
    tokio::fs::rename(temp, path)
        .await
        .map_err(crate::ApiError::internal)
}

// Persist the attempt before dispatch. A crash after dispatch cannot replay it.
pub(crate) async fn claim_resume(state: &AppState, session: SessionId) -> Result<bool> {
    let mut sample = observation(state, session).await;
    if sample.resumed.is_some() {
        return Ok(false);
    }
    sample.resumed = Some(Utc::now());
    save(state, session, &sample).await?;
    Ok(true)
}

fn config(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|text| text.parse().ok())
        .filter(|value| (1..=604800).contains(value))
        .unwrap_or(default)
}

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let interval = Duration::from_secs(config("TENDLY_WATCHDOG_INTERVAL_SECS", 120));
        let threshold =
            chrono::Duration::seconds(config("TENDLY_WATCHDOG_PROGRESS_SECS", 1200) as i64);
        let repeats = config("TENDLY_WATCHDOG_FAILURES", 3) as usize;
        let outside_percent = config("TENDLY_WATCHDOG_OUTSIDE_PERCENT", 50).min(100) as usize;
        loop {
            if let Err(error) = sweep(&state, threshold, repeats, outside_percent).await {
                tracing::warn!("worker watchdog: {}", error.message);
            }
            tokio::time::sleep(interval).await;
        }
    });
}

pub(crate) async fn sweep(
    state: &AppState,
    threshold: chrono::Duration,
    repeats: usize,
    outside_percent: usize,
) -> Result<()> {
    for ticket in db(state, |store| store.tickets_in_stage(TicketStage::Running)).await? {
        if let Some(session) = ticket.session_id.filter(|_| ticket.stall.is_none())
            && let Err(error) =
                inspect(state, &ticket, session, threshold, repeats, outside_percent).await
        {
            tracing::warn!(%session, "worker watchdog: {}", error.message);
        }
    }
    Ok(())
}

async fn git(repo: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let (out, _, ok) = crate::workspace_io::run_git(
        repo,
        args.iter().map(|arg| (*arg).into()).collect(),
        Duration::from_secs(10),
    )
    .await
    .ok()?;
    ok.then_some(out)
}

async fn changes(
    state: &AppState,
    session: &Session,
    isolated: bool,
) -> Option<(u64, BTreeSet<String>)> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let repo = match &session.checkout_path {
        Some(path) => path.into(),
        None => crate::root(state, session.workspace_id).await.ok()?,
    };
    let mut hash = DefaultHasher::new();
    git(&repo, &["rev-parse", "HEAD"]).await?.hash(&mut hash);
    git(
        &repo,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "HEAD",
            "--",
        ],
    )
    .await?
    .hash(&mut hash);
    // A shared checkout can show activity, but cannot attribute paths to a worker.
    let merge_base = if isolated {
        if let Some(base) = session.checkout_base.as_deref() {
            git(&repo, &["merge-base", base, "HEAD"]).await
        } else {
            None
        }
    } else {
        None
    };
    let base = merge_base
        .as_deref()
        .and_then(|sha| std::str::from_utf8(sha).ok())
        .map_or("HEAD", str::trim);
    let tracked = git(
        &repo,
        &["diff", "--name-only", "--no-renames", "-z", base, "--"],
    )
    .await?;
    let untracked = git(&repo, &["ls-files", "--others", "--exclude-standard", "-z"]).await?;
    untracked.hash(&mut hash);
    let paths = |bytes: &[u8]| -> Vec<String> {
        bytes
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect()
    };
    let mut files: BTreeSet<_> = paths(&tracked).into_iter().collect();
    for file in paths(&untracked) {
        if let Ok(metadata) = tokio::fs::symlink_metadata(repo.join(&file)).await {
            metadata.len().hash(&mut hash);
            metadata.modified().ok().hash(&mut hash);
        }
        files.insert(file);
    }
    Some((hash.finish(), files))
}

fn outside_scope<'a>(
    files: &'a BTreeSet<String>,
    scope: &[String],
    percent: usize,
) -> Vec<&'a str> {
    if scope.is_empty() || files.is_empty() {
        return Vec::new();
    }
    let outside: Vec<_> = files
        .iter()
        .filter(|file| {
            !scope.iter().any(|path| {
                let path = path.trim_start_matches("./").trim_end_matches('/');
                path.is_empty()
                    || path == "."
                    || file.as_str() == path
                    || file
                        .strip_prefix(path)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            })
        })
        .map(String::as_str)
        .collect();
    if outside.len() * 100 >= files.len() * percent {
        outside
    } else {
        Vec::new()
    }
}

fn repeated_failure(events: &[Value], limit: usize) -> bool {
    let mut command = None;
    let mut count = 0;
    for event in events.iter().rev().filter(|event| {
        event["type"] == "tool"
            && matches!(
                event["name"].as_str(),
                Some("Command" | "Bash" | "exec_command")
            )
            && matches!(event["status"].as_str(), Some("failed" | "completed"))
    }) {
        let text = event["text"].as_str().unwrap_or_default();
        let current = events
            .iter()
            .rev()
            .find(|start| {
                start["type"] == "tool"
                    && start["id"] == event["id"]
                    && start["status"] == "running"
                    && start["seq"].as_u64() < event["seq"].as_u64()
            })
            .and_then(|start| start["text"].as_str())
            .unwrap_or_else(|| text.lines().next().unwrap_or_default());
        if event["status"] != "failed"
            || current.is_empty()
            || command.is_some_and(|last| last != current)
        {
            break;
        }
        command = Some(current);
        count += 1;
        if count >= limit {
            return true;
        }
    }
    false
}

fn progress_event(event: &Value) -> bool {
    (event["type"] == "message" && event["role"] == "assistant" && event["delta"] != true)
        || (event["type"] == "tool"
            && event["status"] == "completed"
            && event["background"] != true)
        || (event["type"] == "turn" && event["status"] == "completed")
}

fn warning(wait: i64, threshold: i64, repeated: bool, outside: &[&str]) -> Option<&'static str> {
    if !outside.is_empty() {
        Some("Possible scope drift")
    } else if repeated {
        Some("Possibly stuck (same command keeps failing)")
    } else if wait >= threshold {
        Some("Possibly stuck (no recent progress)")
    } else {
        None
    }
}

async fn inspect(
    state: &AppState,
    ticket: &Ticket,
    session: SessionId,
    threshold: chrono::Duration,
    repeats: usize,
    outside_percent: usize,
) -> Result<()> {
    let Some(worker) = db(state, move |store| store.get_session(session)).await? else {
        return Ok(());
    };
    let git = changes(state, &worker, ticket.isolated).await;
    let events = db(state, move |store| {
        store.conversation_page(session, None, 200)
    })
    .await?
    .events;
    let report = db(state, move |store| store.reports(session, 1))
        .await?
        .pop();
    let worker_report = worker_report(state, session, report.clone()).await?;
    let mut sample = observation(state, session).await;
    let now = Utc::now();
    let mut progress = sample.last_progress.unwrap_or(worker.created_at);
    for event in events.iter().filter(|event| progress_event(event)) {
        if let Some(at) = event["recorded_at"]
            .as_str()
            .and_then(|text| text.parse().ok())
        {
            progress = progress.max(at);
        }
    }
    if let Some(report) = &worker_report {
        progress = progress.max(report.created_at);
    }
    let mut outside = Vec::new();
    if let Some((fingerprint, files)) = &git {
        if sample.fingerprint.is_some_and(|old| old != *fingerprint) {
            progress = now;
        }
        sample.fingerprint = Some(*fingerprint);
        if ticket.isolated {
            outside = outside_scope(files, &ticket.scope, outside_percent);
        }
    }
    sample.last_progress = Some(progress);

    let _change = crate::orchestrator::CHANGES.lock().await;
    let Some(_) = db(state, move |store| store.ticket_of_session(session))
        .await?
        .filter(|current| {
            current.id == ticket.id
                && current.stage == TicketStage::Running
                && current.stall.is_none()
        })
    else {
        return Ok(());
    };
    let turn = events.iter().rev().find(|event| event["type"] == "turn");
    let activity = crate::agent_sessions::activity(state, session);
    let hanging = matches!(activity, "stopped" | "idle")
        && turn.is_some_and(|turn| turn["status"] == "running");
    if hanging
        && sample.resumed.is_none()
        && let Some(seq) = turn.and_then(|turn| turn["seq"].as_u64())
    {
        sample.warning = None;
        save(state, session, &sample).await?;
        drop(_change);
        return crate::conversations::resume_hanging(state, session, seq, CONTINUE).await;
    }

    let wait = now.signed_duration_since(progress);
    let blocked = sample
        .resumed
        .is_some_and(|at| now - at >= threshold && (hanging || progress <= at))
        && activity != "waiting_for_approval";
    let reason = if blocked {
        Some("Worker blocked after automatic resume")
    } else if hanging
        || activity == "waiting_for_approval"
        || sample
            .resumed
            .is_some_and(|at| progress <= at && now - at < threshold)
        || worker_report.as_ref().is_some_and(|report| {
            matches!(
                report.state,
                ReportState::Waiting | ReportState::Blocked | ReportState::Failed
            )
        })
    {
        None
    } else {
        warning(
            wait.num_seconds(),
            threshold.num_seconds(),
            repeated_failure(&events, repeats),
            &outside,
        )
    };
    if let Some(reason) = reason.filter(|reason| sample.warning.as_deref() != Some(*reason)) {
        let summary = format!("{NOTICE}{reason}");
        let recent = events
            .iter()
            .rev()
            .take(5)
            .map(|event| {
                // Summarize structure without copying command output or prompts.
                format!(
                    "{} {} {}",
                    event["type"].as_str().unwrap_or_default(),
                    event["name"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect::<String>(),
                    event["status"].as_str().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let detail = format!(
            "No progress for {} min. Recent events: {}. Outside scope ({}): {}",
            wait.num_minutes().max(0),
            recent,
            outside.len(),
            outside
                .iter()
                .take(20)
                .map(|path| format!("{path:?}").chars().take(160).collect::<String>())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let already_reported = report
            .as_ref()
            .is_some_and(|report| report.summary == summary && report.created_at >= progress);
        if !already_reported {
            db(state, move |store| {
                store.add_report(
                    session,
                    NewReport {
                        state: if blocked {
                            ReportState::Blocked
                        } else {
                            ReportState::Waiting
                        },
                        summary: &summary,
                        detail: Some(&detail),
                        question: (!blocked).then_some("Should the worker continue with its current approach or change course?"),
                    },
                )
            })
            .await?;
            crate::scheduler::wake();
        }
    }
    sample.warning = reason.map(str::to_owned);
    save(state, session, &sample).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_only_consecutive_failures_of_the_same_command() {
        let failure = |id| serde_json::json!({"type":"tool","id":id,"name":"Command","status":"failed","text":"cargo check\nerror"});
        let mut events = vec![failure("one"), failure("two"), failure("three")];
        assert!(repeated_failure(&events, 3));
        events.push(serde_json::json!({"type":"tool","id":"four","name":"Command","status":"completed","text":"cargo check"}));
        assert!(!repeated_failure(&events, 3));
    }

    #[test]
    fn thresholds_and_scope_boundaries() {
        assert_eq!(warning(1199, 1200, false, &[]), None);
        assert!(warning(1200, 1200, false, &[]).is_some());
        let files = BTreeSet::from(["src/lib.rs".into(), "src-extra/lib.rs".into()]);
        let outside = outside_scope(&files, &["src/".into()], 50);
        assert_eq!(outside, ["src-extra/lib.rs"]);
        assert_eq!(
            warning(0, 1200, false, &outside),
            Some("Possible scope drift")
        );
        assert!(outside_scope(&files, &[], 50).is_empty());
    }
}
