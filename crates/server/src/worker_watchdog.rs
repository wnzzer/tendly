//! Deterministic progress checks for dispatched workers.
use crate::{AppState, Result, db};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, time::Duration};
use tendly_domain::{
    AgentReport, ReportState, Session, SessionId, Stall, StallKind, StallRecovery,
    StallRecoveryAction, Ticket, TicketStage,
};
use tendly_persistence::NewReport;

pub use tendly_persistence::WATCHDOG_NOTICE_PREFIX as NOTICE;
const TOOL_CONTINUE: &str = "Tendly watchdog: Your previous tool or command timed out and the turn was interrupted. Break the work into smaller steps, add a timeout, or reduce concurrency, then continue.";
const NO_PROGRESS: &str = "Possibly stuck (no recent progress)";
const MAX_ATTEMPTS: usize = 2;
const CONTINUE: &str = "Tendly watchdog: Your turn was interrupted. Check git status and git log, then continue from where you left off.";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Observation {
    pub last_progress: Option<DateTime<Utc>>,
    pub warning: Option<String>,
    fingerprint: Option<u64>,
    pub(crate) resumed: Option<DateTime<Utc>>,
    suspended: bool,
    grace_at: Option<DateTime<Utc>>,
}

pub(crate) async fn latest_worker_report(
    state: &AppState,
    session: SessionId,
) -> Result<Option<tendly_domain::AgentReport>> {
    db(state, move |store| store.latest_worker_report(session)).await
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

// The conversation holds operations while claiming and queueing a dangling resume.
pub(crate) async fn claim_resume(state: &AppState, session: SessionId) -> Result<bool> {
    let mut sample = observation(state, session).await;
    if sample.resumed.is_some() || crate::scheduler::dispatch_paused(state) {
        return Ok(false);
    }
    let Some(ticket) = db(state, move |store| store.ticket_of_session(session)).await? else {
        return Ok(false);
    };
    // The person decides whether a worker elsewhere goes on.
    if ticket.machine.is_some() {
        return Ok(false);
    }
    let attempt = StallRecovery {
        action: StallRecoveryAction::ResumeInterrupted,
        reason: "The worker's previous turn ended unexpectedly".into(),
        at: Utc::now(),
        session_id: session,
    };
    if !claim(state, &ticket, &attempt).await? {
        return Ok(false);
    }
    sample.resumed = Some(attempt.at);
    save(state, session, &sample).await?;
    Ok(true)
}

/// How long a worker may go without progress before the ticket shows a
/// warning, and before Tendly recovers it.
const WARNING: Duration = Duration::from_secs(20 * 60);
const RECOVERY: Duration = Duration::from_secs(40 * 60);
/// How often the watchdog looks.
const INTERVAL: Duration = Duration::from_secs(120);
/// The same failure this many times in a row counts as stuck.
const REPEATS: usize = 3;
/// Changes outside the ticket's scope above this share of its files count as
/// drift.
const OUTSIDE_PERCENT: usize = 50;

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let warning = chrono::Duration::from_std(WARNING).expect("a short duration");
        let recovery = chrono::Duration::from_std(RECOVERY).expect("a short duration");
        loop {
            if let Err(error) = sweep(&state, warning, recovery, REPEATS, OUTSIDE_PERCENT).await {
                tracing::warn!("worker watchdog: {}", error.message);
            }
            tokio::time::sleep(INTERVAL).await;
        }
    });
}

pub(crate) async fn sweep(
    state: &AppState,
    threshold: chrono::Duration,
    recovery: chrono::Duration,
    repeats: usize,
    outside_percent: usize,
) -> Result<()> {
    sweep_at(
        state,
        threshold,
        recovery,
        repeats,
        outside_percent,
        Utc::now(),
    )
    .await
}

pub(crate) async fn sweep_at(
    state: &AppState,
    threshold: chrono::Duration,
    recovery: chrono::Duration,
    repeats: usize,
    outside_percent: usize,
    now: DateTime<Utc>,
) -> Result<()> {
    let scan = Scan {
        threshold,
        recovery,
        repeats,
        outside_percent,
        now,
    };
    for ticket in db(state, |store| store.tickets_in_stage(TicketStage::Running)).await? {
        // The worker of a ticket on another machine leaves no trace here.
        if let Some(session) = ticket
            .session_id
            .filter(|_| ticket.stall.is_none() && ticket.machine.is_none())
            && let Err(error) = inspect(state, &ticket, session, &scan).await
        {
            tracing::warn!(%session, "worker watchdog: {}", error.message);
        }
    }
    Ok(())
}

struct Scan {
    threshold: chrono::Duration,
    recovery: chrono::Duration,
    repeats: usize,
    outside_percent: usize,
    now: DateTime<Utc>,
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

fn parse_z_paths(bytes: &[u8]) -> BTreeSet<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

async fn diff_names(repo: &Path, rev: &str) -> Option<BTreeSet<String>> {
    git(
        repo,
        &["diff", "--name-only", "--no-renames", "-z", rev, "--"],
    )
    .await
    .map(|bytes| parse_z_paths(&bytes))
}

async fn tracked_changes(
    repo: &Path,
    head_sha: Option<&str>,
    base_sha: Option<&str>,
) -> Option<BTreeSet<String>> {
    let mut uncommitted = diff_names(repo, "HEAD").await?;
    // An uncommitted merge stages files from MERGE_HEAD that the worker did not change.
    if git(repo, &["rev-parse", "--verify", "-q", "MERGE_HEAD"])
        .await
        .is_some()
        && let Some(merge_diff) = diff_names(repo, "MERGE_HEAD").await
    {
        uncommitted.retain(|path| merge_diff.contains(path));
    }
    let Some(base) = base_sha.filter(|base| Some(*base) != head_sha) else {
        return Some(uncommitted);
    };
    let range = format!("{base}..HEAD");
    // Walk only the worker's first-parent line and use combined diff (`--cc`) on
    // merges so files carried in unchanged from a merged branch are excluded.
    let committed = git(
        repo,
        &[
            "log",
            "--first-parent",
            "--no-renames",
            "--name-only",
            "-z",
            "--cc",
            "--format=",
            &range,
            "--",
        ],
    )
    .await?;
    let mut files = parse_z_paths(&committed);
    files.extend(uncommitted);
    // Drop files the worker changed earlier and later reverted back to `base`.
    if let Some(net) = diff_names(repo, base).await {
        files.retain(|path| net.contains(path));
    }
    Some(files)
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
    let head = git(&repo, &["rev-parse", "HEAD"]).await?;
    head.hash(&mut hash);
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
    let head_sha = std::str::from_utf8(&head).ok().map(str::trim);
    let base_sha = merge_base
        .as_deref()
        .and_then(|sha| std::str::from_utf8(sha).ok())
        .map(str::trim)
        .filter(|sha| !sha.is_empty());
    let mut files = tracked_changes(&repo, head_sha, base_sha).await?;
    let untracked = git(&repo, &["ls-files", "--others", "--exclude-standard", "-z"]).await?;
    untracked.hash(&mut hash);
    for file in parse_z_paths(&untracked) {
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
    match event["type"].as_str() {
        Some("message") => true,
        Some("tool") => event["background"] != true,
        Some("turn" | "approval" | "approval_resolved") => true,
        _ => false,
    }
}

fn event_time(event: &Value) -> Option<DateTime<Utc>> {
    event["recorded_at"].as_str()?.parse().ok()
}

fn warning(wait: i64, threshold: i64, repeated: bool, outside: &[&str]) -> Option<&'static str> {
    if !outside.is_empty() {
        Some("Possible scope drift")
    } else if repeated {
        Some("Possibly stuck (same command keeps failing)")
    } else if wait >= threshold {
        Some(NO_PROGRESS)
    } else {
        None
    }
}

async fn recent_events(state: &AppState, session: SessionId) -> Result<Vec<Value>> {
    Ok(db(state, move |store| {
        store.conversation_page(session, None, 200)
    })
    .await?
    .events)
}

async fn waiting(
    state: &AppState,
    report: Option<&AgentReport>,
) -> Result<(bool, Option<DateTime<Utc>>)> {
    let Some(report) = report else {
        return Ok((false, None));
    };
    if report.state != ReportState::Waiting {
        return Ok((
            matches!(report.state, ReportState::Blocked | ReportState::Failed),
            None,
        ));
    }
    let id = report.id;
    let answer = db(state, move |store| store.report_ask(id))
        .await?
        .and_then(|ask| ask.answer.map(|answer| answer.at));
    Ok((answer.is_none(), answer))
}

fn current_ticket(ticket: &Ticket, session: SessionId) -> bool {
    ticket.session_id == Some(session)
        && ticket.stage == TicketStage::Running
        && ticket.stall.is_none()
}

async fn inspect(state: &AppState, ticket: &Ticket, session: SessionId, scan: &Scan) -> Result<()> {
    let Some(worker) = db(state, move |store| store.get_session(session)).await? else {
        return Ok(());
    };
    let git = changes(state, &worker, ticket.isolated).await;
    let events = recent_events(state, session).await?;
    let report = latest_worker_report(state, session).await?;
    let (waiting, answered_at) = waiting(state, report.as_ref()).await?;
    let mut sample = observation(state, session).await;
    let now = scan.now;
    let mut progress = sample.last_progress.unwrap_or(worker.created_at);
    progress = events
        .iter()
        .filter(|event| progress_event(event))
        .filter_map(event_time)
        .chain(report.as_ref().map(|report| report.created_at))
        .fold(progress, DateTime::max);
    let mut outside = Vec::new();
    if let Some((fingerprint, files)) = &git {
        if sample.fingerprint.is_some_and(|old| old != *fingerprint) {
            progress = now;
        }
        sample.fingerprint = Some(*fingerprint);
        if ticket.isolated {
            outside = outside_scope(files, &ticket.scope, scan.outside_percent);
        }
    }
    sample.last_progress = Some(progress);

    let activity = crate::agent_sessions::activity(state, session);
    let turn = events.iter().rev().find(|event| event["type"] == "turn");
    let running_turn = turn.filter(|turn| turn["status"] == "running");
    let hanging = matches!(activity, "stopped" | "idle") && running_turn.is_some();
    let limits = crate::scheduler::settings(state);
    let suspended = waiting
        || limits.paused
        || activity == "waiting_for_approval"
        || (activity == "stopped" && !hanging);
    if sample.suspended && !suspended {
        sample.grace_at = Some(now);
    }
    sample.suspended = suspended;
    if suspended {
        sample.warning = None;
        return save(state, session, &sample).await;
    }
    let latest_attempt = ticket
        .stall_recoveries
        .last()
        .filter(|attempt| attempt.session_id == session);
    let wait = now
        - sample
            .grace_at
            .into_iter()
            .chain(answered_at)
            .chain(latest_attempt.map(|attempt| attempt.at))
            .chain(sample.resumed)
            .fold(progress, DateTime::max);
    let guard = RecoveryGuard {
        session,
        seq: events.last().and_then(|event| event["seq"].as_u64()),
        report: report.as_ref().map(|report| report.id),
        activity,
    };

    if hanging
        && sample.resumed.is_none()
        && ticket.stall_recoveries.is_empty()
        && let Some(seq) = running_turn.and_then(|turn| turn["seq"].as_u64())
    {
        sample.warning = None;
        save(state, session, &sample).await?;
        let _pass = crate::scheduler::PASS.lock().await;
        return crate::conversations::resume_hanging(state, session, seq, CONTINUE).await;
    }

    if wait >= scan.recovery && (activity == "working" || hanging) {
        sample.warning = None;
        save(state, session, &sample).await?;
        return recover(state, ticket, guard, running_turn).await;
    }
    let reason = warning(
        wait.num_seconds(),
        scan.threshold.num_seconds(),
        repeated_failure(&events, scan.repeats),
        &outside,
    );
    if let Some(reason) = reason.filter(|reason| sample.warning.as_deref() != Some(*reason)) {
        let summary = format!("{NOTICE}{reason}");
        let recent = events
            .iter()
            .rev()
            .take(5)
            .map(|event| {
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
        let _change = crate::orchestrator::CHANGES.lock().await;
        if db(state, move |store| store.ticket_of_session(session))
            .await?
            .is_some_and(|current| current_ticket(&current, session))
        {
            let timeout = reason == NO_PROGRESS;
            db(state, move |store| {
                store.add_report(session, NewReport {
                    state: if timeout { ReportState::Progress } else { ReportState::Waiting },
                    summary: &summary,
                    detail: Some(&detail),
                    question: (!timeout).then_some("Should the worker continue with its current approach or change course?"),
                })
            }).await?;
            crate::scheduler::wake();
        }
    }
    sample.warning = reason.map(str::to_owned);
    save(state, session, &sample).await
}

/// Recheck after locking operations, since a sweep may have observed the
/// turn just before new output, an approval, a reply, or a manual stop.
#[derive(Clone, Copy)]
struct RecoveryGuard {
    session: SessionId,
    seq: Option<u64>,
    report: Option<i64>,
    activity: &'static str,
}

impl RecoveryGuard {
    async fn still_stalled(self, state: &AppState, ticket: &Ticket) -> Result<bool> {
        let settings = crate::scheduler::settings(state);
        if settings.paused
            || !current_ticket(ticket, self.session)
            || crate::agent_sessions::activity(state, self.session) != self.activity
        {
            return Ok(false);
        }
        let session = self.session;
        let (seq, report) = db(state, move |store| {
            let seq = store
                .conversation_page(session, None, 1)?
                .events
                .last()
                .and_then(|event| event["seq"].as_u64());
            Ok((seq, store.latest_worker_report(session)?))
        })
        .await?;
        Ok(seq == self.seq
            && report.as_ref().map(|report| report.id) == self.report
            && !waiting(state, report.as_ref()).await?.0
            && crate::agent_sessions::activity(state, session) == self.activity)
    }
}

async fn claim(state: &AppState, ticket: &Ticket, attempt: &StallRecovery) -> Result<bool> {
    let id = ticket.id;
    let attempt = attempt.clone();
    db(state, move |store| store.claim_stall_recovery(id, &attempt)).await
}

async fn tool_is_running(state: &AppState, session: SessionId, since: u64) -> Result<bool> {
    db(state, move |store| {
        let mut seen = BTreeSet::new();
        let mut before = None;
        loop {
            let page = store.conversation_page(session, before, 200)?;
            for event in page.events.into_iter().rev() {
                if event["seq"].as_u64().is_some_and(|seq| seq <= since) {
                    break;
                }
                if event["type"] == "tool"
                    && event["background"] != true
                    && let Some(tool) = event["id"].as_str()
                    && seen.insert(tool.to_owned())
                    && event["status"] == "running"
                {
                    return Ok(true);
                }
            }
            let Some(older) = page.older.filter(|older| *older > since) else {
                return Ok(false);
            };
            before = Some(older);
        }
    })
    .await
}

async fn recover(
    state: &AppState,
    ticket: &Ticket,
    guard: RecoveryGuard,
    turn: Option<&Value>,
) -> Result<()> {
    use StallRecoveryAction::*;
    let _pass = crate::scheduler::PASS.lock().await;
    let session = guard.session;
    if !guard.still_stalled(state, ticket).await? {
        return Ok(());
    }
    let attempted = |action| {
        ticket
            .stall_recoveries
            .iter()
            .any(|attempt| attempt.action == action)
    };
    let interrupted = guard.activity != "working";
    if ticket.stall_recoveries.len() >= MAX_ATTEMPTS {
        return block(
            state,
            ticket,
            guard,
            "Worker still has no progress after two automatic recovery attempts",
        )
        .await;
    }
    if interrupted && attempted(ResumeInterrupted) {
        return block(
            state,
            ticket,
            guard,
            "Worker blocked after automatic resume",
        )
        .await;
    }
    let running_tool = match turn.and_then(|turn| turn["seq"].as_u64()) {
        Some(seq) if !interrupted => tool_is_running(state, session, seq).await?,
        None => false, // The request can hang before the client starts its turn.
        Some(_) => false,
    };
    let (action, reason) = if running_tool && !attempted(InterruptTool) {
        (InterruptTool, "A tool or command stopped producing output")
    } else if running_tool || interrupted {
        (
            Restart,
            "The worker still has no progress after automatic recovery",
        )
    } else {
        (Restart, "The model turn stopped producing events")
    };
    let attempt = StallRecovery {
        action,
        reason: reason.into(),
        at: Utc::now(),
        session_id: session,
    };
    if action == InterruptTool {
        let _operation = state.operations.lock().await;
        if guard.still_stalled(state, ticket).await?
            && claim(state, ticket, &attempt).await?
            && let Err(error) =
                crate::conversations::interrupt_and_continue(state, session, TOOL_CONTINUE).await
        {
            tracing::warn!(%session, "could not interrupt the stalled turn: {}", error.status);
            block_locked(
                state,
                ticket,
                session,
                "Could not interrupt the stalled worker's turn",
            )
            .await?;
        }
        return Ok(());
    }

    // Anything more is a restart, which the scheduler makes: the ticket is
    // held up with its failover pending, and the worker stopped.
    let _operation = state.operations.lock().await;
    if guard.still_stalled(state, ticket).await?
        && claim(state, ticket, &attempt).await?
        && crate::stall::no_progress(state, ticket, session, reason).await?
    {
        if let Err(error) = state.chats.stop(session).await {
            tracing::warn!(%session, "could not stop the stalled worker: {}", error.status);
        }
        crate::scheduler::wake();
    }
    Ok(())
}

async fn block(
    state: &AppState,
    ticket: &Ticket,
    guard: RecoveryGuard,
    reason: &str,
) -> Result<()> {
    let _operation = state.operations.lock().await;
    if guard.still_stalled(state, ticket).await? {
        block_locked(state, ticket, guard.session, reason).await?;
    }
    Ok(())
}

async fn block_locked(
    state: &AppState,
    ticket: &Ticket,
    session: SessionId,
    reason: &str,
) -> Result<()> {
    let stall = Stall {
        kind: StallKind::NoProgress,
        reason: reason.into(),
        detail: Some("The watchdog stopped automatic recovery. Restart this ticket to continue in the same checkout.".into()),
        session_id: session,
        endpoint_id: ticket.endpoint_id,
        resets_at: None,
        since: Utc::now(),
        pending_failover: false,
        candidate: None,
    };
    let id = ticket.id;
    if db(state, move |store| store.block_stalled_worker(id, &stall)).await? {
        if let Err(error) = state.chats.stop(session).await {
            tracing::warn!(%session, "could not stop the blocked worker: {}", error.status);
        }
        crate::scheduler::wake();
    }
    Ok(())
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

    struct TempRepo(std::path::PathBuf);

    impl TempRepo {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("tendly-watchdog-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let repo = Self(dir);
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.name", "Tendly test"]);
            repo.git(&["config", "user.email", "test@tendly.invalid"]);
            repo.git(&["config", "core.autocrlf", "false"]);
            repo
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, content).unwrap();
        }

        fn git(&self, args: &[&str]) -> String {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(&self.0)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn tracked_changes_ignores_merged_branch_files_and_catches_worker_drift() {
        let repo = TempRepo::new();
        repo.write("README.md", "base\n");
        repo.write("shared.txt", "base\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "base"]);
        let base_sha = repo.git(&["rev-parse", "HEAD"]);

        // Another branch updates and creates many out-of-scope files.
        repo.git(&["checkout", "-q", "-b", "other"]);
        repo.write("README.md", "from other\n");
        repo.write("Cargo.toml", "[workspace]\n");
        repo.write(".github/workflows/ci.yml", "name: ci\n");
        for i in 0..30 {
            repo.write(&format!("apps/web/file_{i}.ts"), "export const x = 1;\n");
        }
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "other changes"]);

        // Worker branches from base, edits only in-scope `src/`, and merges `other`.
        repo.git(&["checkout", "-q", "-b", "worker", &base_sha]);
        repo.write("src/lib.rs", "pub fn ok() {}\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "worker in-scope"]);
        repo.git(&["merge", "--no-edit", "other"]);

        let head_sha = repo.git(&["rev-parse", "HEAD"]);
        let files = tracked_changes(&repo.0, Some(&head_sha), Some(&base_sha))
            .await
            .unwrap();
        assert_eq!(files, BTreeSet::from(["src/lib.rs".to_owned()]));
        assert!(outside_scope(&files, &["src/".into()], 50).is_empty());

        // An uncommitted merge in progress also keeps merged files out of scope checks.
        repo.git(&["checkout", "-q", "-b", "other2", "other"]);
        for i in 30..45 {
            repo.write(&format!("docs/doc_{i}.md"), "# doc\n");
        }
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "other2 changes"]);
        repo.git(&["checkout", "-q", "worker"]);
        repo.git(&["merge", "--no-commit", "--no-ff", "other2"]);
        let files = tracked_changes(&repo.0, Some(&head_sha), Some(&base_sha))
            .await
            .unwrap();
        assert_eq!(files, BTreeSet::from(["src/lib.rs".to_owned()]));

        // Worker editing an out-of-scope file during the merge still triggers drift.
        repo.write("outside.txt", "worker drift\n");
        repo.git(&["add", "outside.txt"]);
        repo.git(&["commit", "-q", "-m", "merge other2 with drift"]);
        let head_sha = repo.git(&["rev-parse", "HEAD"]);
        let files = tracked_changes(&repo.0, Some(&head_sha), Some(&base_sha))
            .await
            .unwrap();
        assert_eq!(
            files,
            BTreeSet::from(["outside.txt".to_owned(), "src/lib.rs".to_owned()])
        );
        let outside = outside_scope(&files, &["src/".into()], 50);
        assert_eq!(outside, ["outside.txt"]);
        assert_eq!(
            warning(0, 1200, false, &outside),
            Some("Possible scope drift")
        );

        // Reverting that out-of-scope file clears the drift.
        repo.git(&["rm", "-q", "outside.txt"]);
        repo.git(&["commit", "-q", "-m", "revert drift"]);
        let head_sha = repo.git(&["rev-parse", "HEAD"]);
        let files = tracked_changes(&repo.0, Some(&head_sha), Some(&base_sha))
            .await
            .unwrap();
        assert_eq!(files, BTreeSet::from(["src/lib.rs".to_owned()]));
        assert!(outside_scope(&files, &["src/".into()], 50).is_empty());
    }
}
