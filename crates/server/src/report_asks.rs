//! What a worker's question offers beyond its text (`tendly_report` with
//! `waiting`): quick replies the person answers with in one click, a command
//! for them to copy, and a read-only completion check that Tendly runs on its
//! own and that answers the question when the work turns out done.
//!
//! The check is Tendly's, not the worker's: a worker polling inside its turn
//! would hold the turn open (the row reads "running", an answer becomes a
//! steer), run into each client's command timeout, spend tokens, and stop at a
//! restart. Here it is one sweep for every client, kept in the database.
//!
//! It is held to reading: no shell, only a few read-only `git` and `gh`
//! subcommands, no option that writes a file or runs a program, in the
//! worker's own checkout, with stdin closed, a short timeout per run, a floor
//! on how often and a ceiling on how long.

use crate::{ApiError, AppState, db};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::Duration;
use tendly_domain::{Ref, RefKind, SessionId, TicketStage};
use tendly_persistence::{NewAsk, NewCheck, ReportAsk};
use tokio::io::AsyncReadExt;

pub const MAX_OPTIONS: usize = 6;
pub const OPTION_LIMIT: usize = 80;
pub const COMMAND_LIMIT: usize = 1_000;
const RUN_LIMIT: usize = 500;
const EXPECT_LIMIT: usize = 200;
pub const EVERY_DEFAULT: u32 = 45;
pub const EVERY_MIN: u32 = 30;
pub const EVERY_MAX: u32 = 300;
pub const MINUTES_DEFAULT: u32 = 60;
pub const MINUTES_MAX: u32 = 240;
/// One run of a check, at most.
const RUN_TIMEOUT: Duration = Duration::from_secs(20);
/// How often the sweep looks for due checks.
const TICK: Duration = Duration::from_secs(5);
const OUTPUT_KEPT: usize = 1_000;
const ANSWER_KEPT: usize = 500;
/// The answer a met check records, for views to put in their own words.
pub const AUTO_ANSWER: &str = "Done (detected automatically)";

/// The `tendly_report` properties a waiting question may carry.
pub fn schema_properties() -> Value {
    json!({
        "options": {
            "type": "array",
            "items": { "type": "string" },
            "maxItems": MAX_OPTIONS,
            "description": "Only with a question: up to 6 short replies the person can send with one click, e.g. [\"A\", \"B\"] or [\"Done\"]. They can still type their own."
        },
        "command": {
            "type": "string",
            "description": "Only with a question: one command you need the person to run (shown with a copy button), e.g. `git push origin refs/tags/v1.2.3`."
        },
        "check": {
            "type": "object",
            "description": "Only with a question that waits for something the person does outside (\"tell me when X is done\") and that you can detect read-only: Tendly runs `run` in your checkout every `every_seconds` until `timeout_minutes`, and when it exits 0 (and its output contains `expect`, if given) it tells you the work is done, so the person need not come back. `run` is one read-only command without a shell: git ls-remote|rev-parse|show-ref|cat-file|log|describe|merge-base|status, or gh release view|list, run view|list, pr view|checks|list.",
            "properties": {
                "run": { "type": "string", "description": "e.g. `git ls-remote --exit-code origin refs/tags/v1.2.3`" },
                "expect": { "type": "string", "description": "Text the output must contain; omit to rely on the exit code." },
                "every_seconds": { "type": "integer", "minimum": EVERY_MIN, "maximum": EVERY_MAX },
                "timeout_minutes": { "type": "integer", "minimum": 1, "maximum": MINUTES_MAX }
            },
            "required": ["run"],
            "additionalProperties": false
        }
    })
}

/// A question's extras, checked.
#[derive(Debug, Default)]
pub struct Ask {
    pub options: Vec<String>,
    pub command: Option<String>,
    pub check: Option<Check>,
}

#[derive(Debug)]
pub struct Check {
    pub run: String,
    pub expect: Option<String>,
    pub every_seconds: u32,
    pub minutes: u32,
}

/// Read the extras from a report's arguments. `question` says whether the
/// report asks one: the extras go only with a question.
pub fn parse(arguments: &Value, question: bool) -> Result<Ask, ApiError> {
    let given = ["options", "command", "check"]
        .into_iter()
        .any(|key| arguments.get(key).is_some_and(|value| !value.is_null()));
    if given && !question {
        return Err(ApiError::bad(
            "options, command and check go with state waiting and a question",
        ));
    }
    let mut ask = Ask::default();
    match arguments.get("options") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            if items.len() > MAX_OPTIONS {
                return Err(ApiError::bad(format!(
                    "options takes at most {MAX_OPTIONS} replies"
                )));
            }
            for item in items {
                let text = item
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| ApiError::bad("Each option is a non-empty string"))?;
                if text.chars().count() > OPTION_LIMIT {
                    return Err(ApiError::bad(format!(
                        "Each option is at most {OPTION_LIMIT} characters"
                    )));
                }
                if !ask.options.iter().any(|known| known == text) {
                    ask.options.push(text.to_owned());
                }
            }
        }
        Some(_) => return Err(ApiError::bad("options is a list of strings")),
    }
    match arguments.get("command") {
        None | Some(Value::Null) => {}
        Some(Value::String(command)) => {
            let command = command.trim();
            if command.is_empty() || command.chars().count() > COMMAND_LIMIT {
                return Err(ApiError::bad(format!(
                    "command is 1–{COMMAND_LIMIT} characters"
                )));
            }
            ask.command = Some(command.to_owned());
        }
        Some(_) => return Err(ApiError::bad("command is a string")),
    }
    if let Some(check) = arguments.get("check").filter(|value| !value.is_null()) {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            run: String,
            expect: Option<String>,
            every_seconds: Option<u32>,
            timeout_minutes: Option<u32>,
        }
        let input: Input = serde_json::from_value(check.clone()).map_err(|_| {
            ApiError::bad("check is {run, expect?, every_seconds?, timeout_minutes?}")
        })?;
        let run = input.run.trim().to_owned();
        argv(&run).map_err(|why| ApiError::bad(format!("check.run is refused: {why}")))?;
        let expect = input
            .expect
            .map(|expect| expect.trim().to_owned())
            .filter(|expect| !expect.is_empty());
        if expect
            .as_ref()
            .is_some_and(|expect| expect.chars().count() > EXPECT_LIMIT)
        {
            return Err(ApiError::bad(format!(
                "check.expect is at most {EXPECT_LIMIT} characters"
            )));
        }
        let every_seconds = input.every_seconds.unwrap_or(EVERY_DEFAULT);
        if !(EVERY_MIN..=EVERY_MAX).contains(&every_seconds) {
            return Err(ApiError::bad(format!(
                "check.every_seconds is {EVERY_MIN}–{EVERY_MAX}"
            )));
        }
        let minutes = input.timeout_minutes.unwrap_or(MINUTES_DEFAULT);
        if !(1..=MINUTES_MAX).contains(&minutes) {
            return Err(ApiError::bad(format!(
                "check.timeout_minutes is 1–{MINUTES_MAX}"
            )));
        }
        ask.check = Some(Check {
            run,
            expect,
            every_seconds,
            minutes,
        });
    }
    Ok(ask)
}

const GIT_READS: [&str; 8] = [
    "ls-remote",
    "rev-parse",
    "show-ref",
    "cat-file",
    "log",
    "describe",
    "merge-base",
    "status",
];
const GH_READS: [(&str, &str); 7] = [
    ("release", "view"),
    ("release", "list"),
    ("run", "view"),
    ("run", "list"),
    ("pr", "view"),
    ("pr", "checks"),
    ("pr", "list"),
];
/// Options that would write a file, run a program or open a browser.
const REFUSED_OPTIONS: [&str; 11] = [
    "--upload-pack",
    "--exec",
    "--output",
    "--ext-diff",
    "--textconv",
    "--filters",
    "--open-files-in-pager",
    "--web",
    "--batch-command",
    "--config",
    "--git-dir",
];
const REFUSED_SHORT: [&str; 5] = ["-u", "-o", "-O", "-w", "-c"];

/// A check's words, if it is one Tendly runs: a read-only `git` or `gh`
/// subcommand, without a shell, quotes, expansions or redirections.
pub fn argv(run: &str) -> Result<Vec<String>, String> {
    if run.is_empty() || run.chars().count() > RUN_LIMIT {
        return Err(format!("it is 1–{RUN_LIMIT} characters"));
    }
    let words: Vec<&str> = run.split_whitespace().collect();
    let plain = |word: &str| {
        word.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:@=+,%^~".contains(c))
    };
    if let Some(word) = words.iter().find(|word| !plain(word)) {
        return Err(format!(
            "`{word}` holds a quote, an expansion or a shell operator; give one plain command"
        ));
    }
    let refused = |word: &str| {
        REFUSED_SHORT.contains(&word)
            || REFUSED_OPTIONS
                .iter()
                .any(|option| word == *option || word.starts_with(&format!("{option}=")))
    };
    if let Some(word) = words.iter().find(|word| refused(word)) {
        return Err(format!(
            "`{word}` could write, run a program or open a browser"
        ));
    }
    match words.as_slice() {
        ["git", sub, ..] if GIT_READS.contains(sub) => {}
        ["gh", noun, verb, ..] if GH_READS.contains(&(*noun, *verb)) => {}
        _ => {
            return Err(format!(
                "only read-only git ({}) or gh ({}) subcommands",
                GIT_READS.join(", "),
                GH_READS
                    .iter()
                    .map(|(noun, verb)| format!("{noun} {verb}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    Ok(words.into_iter().map(str::to_owned).collect())
}

/// Keep a waiting question's extras with its report. Every question gets a
/// row, so an answer to a plain one is recorded too.
pub async fn store(
    state: &AppState,
    report: i64,
    session: SessionId,
    ask: Ask,
) -> Result<(), ApiError> {
    let watching = ask.check.is_some();
    db(state, move |store| {
        let check = ask.check.as_ref().map(|check| NewCheck {
            run: &check.run,
            expect: check.expect.as_deref(),
            every_seconds: check.every_seconds,
            until: chrono::Utc::now() + chrono::Duration::minutes(i64::from(check.minutes)),
        });
        store.add_ask(
            report,
            session,
            &NewAsk {
                options: &ask.options,
                command: ask.command.as_deref(),
                check,
            },
        )
    })
    .await?;
    if watching {
        WAKE.notify_one();
    }
    Ok(())
}

/// A report's extras for a view, if it asked a question.
pub async fn view(state: &AppState, report: i64) -> Result<Option<ReportAsk>, ApiError> {
    db(state, move |store| store.report_ask(report)).await
}

/// What the brain is told about a question beyond its text.
pub fn brain_note(ask: &ReportAsk) -> String {
    let mut note = String::new();
    if !ask.options.is_empty() {
        note.push_str(&format!(
            "\n    Replies offered: {}",
            ask.options.join(" / ")
        ));
    }
    if let Some(command) = &ask.command {
        note.push_str(&format!("\n    Asks the person to run: {command}"));
    }
    if let Some(check) = &ask.check {
        note.push_str(&format!(
            "\n    Tendly checks `{}` every {}s and tells the worker when it succeeds; no answer is needed for that.",
            check.run, check.every_seconds
        ));
    }
    note
}

fn clip(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let tail: String = text
        .chars()
        .rev()
        .take(limit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

/// A message reached a worker: if its newest report is a question nobody
/// answered, this answered it. Only the person and the brain are recorded
/// here; Tendly's own messages are not answers, and a check records itself.
pub async fn answered(state: &AppState, session: SessionId, source: &Ref, text: &str) {
    let by = match source.kind {
        RefKind::Person => "person",
        RefKind::Session => "brain",
        _ => return,
    };
    let text = clip(text, ANSWER_KEPT);
    let result = db(state, move |store| {
        store.answer_question(session, by, &text)
    })
    .await;
    if let Err(error) = result {
        tracing::warn!(%session, "could not record an answer: {}", error.message);
    }
}

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            if let Err(error) = sweep(&state).await {
                tracing::warn!("question checks: {}", error.message);
            }
            let _ = tokio::time::timeout(TICK, WAKE.notified()).await;
        }
    });
}

/// Run every check that is due, one at a time.
pub(crate) async fn sweep(state: &AppState) -> Result<(), ApiError> {
    let now = chrono::Utc::now();
    for ask in db(state, move |store| store.due_checks(now)).await? {
        let (report, session) = (ask.report_id, ask.session_id);
        if let Err(error) = run_due(state, ask).await {
            tracing::warn!(%session, report, "question check: {}", error.message);
        }
    }
    Ok(())
}

async fn run_due(state: &AppState, ask: ReportAsk) -> Result<(), ApiError> {
    let Some(check) = ask.check.clone() else {
        return Ok(());
    };
    let (report, session) = (ask.report_id, ask.session_id);
    // Still the question the worker is waiting on, from the ticket's worker.
    let (latest, ticket) = db(state, move |store| {
        Ok((
            store.latest_worker_authored_report_id(session)?,
            store.ticket_of_session(session)?,
        ))
    })
    .await?;
    let ticket = ticket.filter(|ticket| {
        ticket.stage == TicketStage::Running && ticket.session_id == Some(session)
    });
    let (Some(ticket), true) = (ticket, latest == Some(report)) else {
        return db(state, move |store| store.end_check(report, "stopped")).await;
    };
    if chrono::Utc::now() >= check.until {
        return db(state, move |store| store.end_check(report, "expired")).await;
    }
    // A paused dispatch holds what would set a stopped worker going.
    let running = state.chats.get(session).is_some_and(|chat| chat.running());
    if !running && crate::scheduler::dispatch_paused(state) {
        return Ok(());
    }
    let context = crate::orchestrator::ticket_check_context(state, &ticket).await?;
    let words = argv(&check.run).map_err(ApiError::bad)?;
    let (ok, output) = run(&words, &context).await;
    let met = ok
        && check
            .expect
            .as_deref()
            .is_none_or(|expect| output.contains(expect));
    let kept = (!output.trim().is_empty()).then(|| clip(&output, OUTPUT_KEPT));
    if !met {
        let next = chrono::Utc::now() + chrono::Duration::seconds(i64::from(check.every_seconds));
        let next = if next > check.until {
            Err("expired")
        } else {
            Ok(next)
        };
        return db(state, move |store| {
            store.check_ran(report, kept.as_deref(), next)
        })
        .await;
    }
    let recorded = {
        let kept = kept.clone();
        db(state, move |store| {
            store.check_met(report, kept.as_deref(), AUTO_ANSWER)
        })
        .await?
    };
    if !recorded {
        return Ok(());
    }
    let mut text = format!(
        "Done — Tendly detected it automatically: `{}` exited 0{}. Take this as the person's answer to your question and go on.",
        check.run,
        check
            .expect
            .as_deref()
            .map(|expect| format!(" and its output contains `{expect}`"))
            .unwrap_or_default()
    );
    if let Some(output) = kept {
        text.push_str(&format!("\n\nOutput:\n{}", clip(&output, 400)));
    }
    crate::conversations::routing::system_message(
        state,
        session,
        Ref::uuid(RefKind::Ticket, ticket.id),
        text,
        vec![Ref::report(report)],
        None,
    )
    .await?;
    if !crate::agent::live(state, session)
        && !crate::agent_sessions::starting(session)
        && let Err(error) = crate::orchestrator::check_restart(state, &ticket, &check.run).await
    {
        let req_id = ticket.requirement_id;
        if let Ok(Some(requirement)) = db(state, move |store| store.requirement(req_id)).await {
            crate::scheduler::notify_brain(
                state,
                requirement.brain_session_id,
                Ref::uuid(RefKind::Ticket, ticket.id),
                format!(
                    "\n- {} {} (ticket {}): automatic check `{}` succeeded while the worker was gone, but automatic restart did not run ({}). Restart the ticket to continue.",
                    ticket.key, ticket.title, ticket.id, check.run, error.message
                ),
            );
        }
    }
    Ok(())
}

/// Run a check's words without a shell. Exit 0 and what it printed.
async fn run(words: &[String], context: &crate::orchestrator::CheckContext) -> (bool, String) {
    let mut command = std::process::Command::new(&words[0]);
    if words[0] == "git" {
        command.args([
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "color.ui=false",
        ]);
    }
    command.args(&words[1..]);
    tendly_runtime::process::own_group(&mut command);
    let mut process = tokio::process::Command::from(command);
    for key in &context.env_remove {
        process.env_remove(key);
    }
    process
        .envs(&context.env)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_PAGER", "cat")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .current_dir(&context.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => return (false, format!("Could not start {}: {error}", words[0])),
    };
    let mut group = tendly_runtime::process::OwnedGroup::new(child.id());
    let read = |stream: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>| async move {
        let mut data = Vec::new();
        if let Some(stream) = stream {
            let _ = stream.take(64 * 1024).read_to_end(&mut data).await;
        }
        String::from_utf8_lossy(&data).into_owned()
    };
    let stdout = child.stdout.take().map(|s| Box::new(s) as Box<_>);
    let stderr = child.stderr.take().map(|s| Box::new(s) as Box<_>);
    let finished = tokio::time::timeout(RUN_TIMEOUT, async {
        let (out, err) = tokio::join!(read(stdout), read(stderr));
        (child.wait().await, out, err)
    })
    .await;
    match finished {
        Ok((Ok(status), out, err)) => {
            group.finish();
            let mut text = out;
            if !err.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            (status.success(), text)
        }
        Ok((Err(error), out, _)) => (false, format!("{out}\n{error}")),
        Err(_) => (
            false,
            format!("Timed out after {} seconds.", RUN_TIMEOUT.as_secs()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_are_read_only_git_or_gh() {
        assert!(argv("git ls-remote --exit-code origin refs/tags/v0.1.149").is_ok());
        assert!(
            argv("git rev-parse --verify refs/tags/v1^{}").is_err(),
            "braces"
        );
        assert!(argv("git rev-parse --verify HEAD~1").is_ok());
        assert!(argv("gh release view v0.1.149").is_ok());
        assert!(argv("gh run list --branch main --limit 1").is_ok());
        for refused in [
            "git push origin v1",
            "git tag v1",
            "git ls-remote --upload-pack=touch origin",
            "git ls-remote -u touch origin",
            "git log --output=out.txt",
            "git -c core.sshCommand=x ls-remote origin",
            "git ls-remote origin | grep v1",
            "git ls-remote origin && rm x",
            "git ls-remote \"origin\"",
            "git ls-remote $REMOTE",
            "gh api repos/x/y",
            "gh release create v1",
            "gh pr view --web",
            "curl https://example.com",
            "sh -c ls",
            "",
        ] {
            assert!(argv(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn extras_go_only_with_a_question() {
        let arguments = json!({ "options": ["A"] });
        assert!(parse(&arguments, false).is_err());
        let ask = parse(
            &json!({ "options": [" A ", "B", "A"], "command": " git push " }),
            true,
        )
        .unwrap();
        assert_eq!(ask.options, ["A", "B"]);
        assert_eq!(ask.command.as_deref(), Some("git push"));
        assert!(parse(&json!({ "options": ["1","2","3","4","5","6","7"] }), true).is_err());
        assert!(parse(&json!({ "options": [""] }), true).is_err());
        let ask = parse(&json!({ "check": { "run": "git ls-remote origin" } }), true).unwrap();
        let check = ask.check.unwrap();
        assert_eq!(
            (check.every_seconds, check.minutes),
            (EVERY_DEFAULT, MINUTES_DEFAULT)
        );
        assert!(
            parse(
                &json!({ "check": { "run": "git ls-remote origin", "every_seconds": 5 } }),
                true
            )
            .is_err()
        );
        assert!(
            parse(
                &json!({ "check": { "run": "git ls-remote origin", "timeout_minutes": 999 } }),
                true
            )
            .is_err()
        );
        assert!(parse(&json!({ "check": { "run": "git push" } }), true).is_err());
        assert!(
            parse(
                &json!({ "check": { "run": "git status", "extra": 1 } }),
                true
            )
            .is_err()
        );
    }
}
