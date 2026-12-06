//! A ticket's progress note.
//!
//! A worker that is replaced (a restart, a change of endpoint or client)
//! leaves behind its changes in the worktree and nothing else: not the code it
//! read, not the plan it settled on, not the next step it had in mind. So a
//! worker keeps a short structured note with `tendly_report`: what is done,
//! the step it is on, what comes next, what it found or decided, and a
//! summary of what is not yet committed. Tendly keeps the note in its own
//! state, per ticket -- not in a file in the worktree, where it could be
//! committed, merged or lost together with the checkout -- and gives the
//! newest one, with a git summary of the worktree, to the worker that takes
//! over, in its first message.

use crate::workspace_io::{GIT_TIMEOUT, run_git};
use crate::{ApiError, AppState, Result, db};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tendly_domain::{TicketId, contains_secret, truncate_bytes};
use tendly_persistence::{ProgressNote, ProgressUpdate};

/// The most characters one field of a note may have.
pub const FIELD_LIMIT: usize = 3_000;
/// How much of a worker's first message the handoff may take, in bytes: the
/// note and the git summary together.
pub const HANDOFF_BUDGET: usize = 12 * 1024;
/// How much of that the git summary may take.
const GIT_BUDGET: usize = 3 * 1024;
/// Room each cut field keeps for the notice that it was cut.
const CUT_NOTICE: usize = 48;
const STATUS_LINES: usize = 60;
const STAT_LINES: usize = 40;
const LOG_LINES: usize = 5;

const FIELDS: [(&str, &str); 5] = [
    ("done", "Done"),
    ("current", "Current step"),
    ("next", "Next"),
    ("findings", "Findings and decisions"),
    (
        "uncommitted",
        "Uncommitted changes (the earlier worker's own summary)",
    ),
];

/// The `notes` property of `tendly_report`.
pub fn schema_property() -> Value {
    json!({
        "type": "object",
        "description": "Your progress note, kept by Tendly for the worker that takes over this ticket if you are replaced (a restart, a changed endpoint or client): it gets this note and a git summary of the worktree, and goes on from them instead of starting over. Update it at each important point, not with every report: when you have read enough to settle a plan, when a step is done, before a long build or test, and before anything that may cut you off. Each field you send replaces what that field said (so repeat what still holds); a field you leave out keeps its text; an empty string clears it. Write for someone who has seen none of this: names, paths and why, not a story. Never put a secret in it. It lives in Tendly's state, not in the worktree: do not write it to a file.",
        "properties": {
            "done": { "type": "string", "description": "What is finished, including what you ruled out." },
            "current": { "type": "string", "description": "The step you are on now, and how far it got." },
            "next": { "type": "string", "description": "What to do after the current step, in order." },
            "findings": { "type": "string", "description": "Key findings and decisions: where the relevant code is, the approach you chose and why, traps you found." },
            "uncommitted": { "type": "string", "description": "What is changed but not committed, file by file, and whether it works yet." }
        },
        "additionalProperties": false
    })
}

/// The note a report carries, if it carries one.
pub fn parse(arguments: &Value) -> Result<Option<ProgressUpdate>> {
    let notes = match arguments.get("notes") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(notes)) => notes,
        Some(_) => return Err(ApiError::bad("notes is an object")),
    };
    let mut update = ProgressUpdate::default();
    for (key, value) in notes {
        let slot = match key.as_str() {
            "done" => &mut update.done,
            "current" => &mut update.current,
            "next" => &mut update.next,
            "findings" => &mut update.findings,
            "uncommitted" => &mut update.uncommitted,
            other => {
                return Err(ApiError::bad(format!(
                    "notes has no field {other}; use done, current, next, findings or uncommitted"
                )));
            }
        };
        let text = match value {
            Value::Null => continue,
            Value::String(text) => text.replace('\0', "?").trim().to_owned(),
            _ => return Err(ApiError::bad(format!("notes.{key} is a string"))),
        };
        if text.chars().count() > FIELD_LIMIT {
            return Err(ApiError::bad(format!(
                "notes.{key} is longer than {FIELD_LIMIT} characters; keep it to what the next worker needs"
            )));
        }
        if contains_secret(&text) {
            return Err(ApiError::bad(format!(
                "notes.{key} looks like it holds a credential; say where it lives instead"
            )));
        }
        *slot = Some(text);
    }
    if update.is_empty() {
        return Err(ApiError::bad(
            "notes has no field; use done, current, next, findings or uncommitted",
        ));
    }
    Ok(Some(update))
}

/// What the person's screen and the brain read of a note.
pub fn view(note: &ProgressNote) -> Value {
    json!(note)
}

pub(crate) async fn load_handoff(
    state: &AppState,
    ticket: TicketId,
    directory: Option<PathBuf>,
) -> crate::scheduler::Handoff {
    let note = match db(state, move |store| store.progress_note(ticket)).await {
        Ok(note) => note,
        Err(error) => {
            tracing::warn!(%ticket, "could not read the progress note: {}", error.message);
            None
        }
    };
    let git = match directory {
        Some(directory) => Some(git_summary(&directory).await),
        None => None,
    };
    crate::scheduler::Handoff { note, git }
}

fn cap_lines(text: &str, limit: usize) -> String {
    let lines = text.lines().collect::<Vec<_>>();
    if lines.len() <= limit {
        return text.trim_end().to_owned();
    }
    let mut kept = lines[..limit].join("\n");
    kept.push_str(&format!("\n… {} more lines", lines.len() - limit));
    kept
}

/// `git status`, `diff --stat` and the newest commits of the checkout at
/// `directory`, short, for the worker that takes it over. Best effort: what
/// git could not say is left out, and a directory that is no checkout says so.
pub async fn git_summary(directory: &Path) -> String {
    async fn git(directory: &Path, args: &[&str]) -> Option<String> {
        let (stdout, _, ok) = run_git(
            directory,
            args.iter().map(|arg| (*arg).to_owned()).collect(),
            GIT_TIMEOUT,
        )
        .await
        .ok()?;
        ok.then(|| String::from_utf8_lossy(&stdout).trim_end().to_owned())
    }
    let Some(status) = git(directory, &["status", "--short", "--branch"]).await else {
        return format!(
            "{} is not a git checkout Tendly could read; look for the earlier worker's work yourself.",
            directory.display()
        );
    };
    let mut out = format!(
        "$ git status --short --branch\n{}\n",
        cap_lines(&status, STATUS_LINES)
    );
    match git(directory, &["diff", "--stat", "HEAD"]).await {
        Some(stat) if !stat.is_empty() => {
            // The stat's last line is the total; keep it when the list is cut.
            let lines = stat.lines().collect::<Vec<_>>();
            let text = if lines.len() > STAT_LINES {
                format!(
                    "{}\n… {} more files\n{}",
                    lines[..STAT_LINES - 1].join("\n"),
                    lines.len() - STAT_LINES,
                    lines[lines.len() - 1]
                )
            } else {
                stat
            };
            out.push_str(&format!("$ git diff --stat HEAD\n{text}\n"));
        }
        Some(_) => out.push_str("$ git diff --stat HEAD\n(no changes to tracked files)\n"),
        None => {}
    }
    let count = LOG_LINES.to_string();
    if let Some(log) = git(directory, &["log", "--oneline", "-n", &count]).await
        && !log.is_empty()
    {
        out.push_str(&format!("$ git log --oneline -n {LOG_LINES}\n{log}\n"));
    }
    out
}

fn cut(text: &str, share: usize) -> String {
    if text.len() <= share {
        return text.to_owned();
    }
    if share < CUT_NOTICE {
        return truncate_bytes("…", share).to_owned();
    }
    let kept = truncate_bytes(text, share - CUT_NOTICE);
    format!("{kept}\n[… {} bytes cut]", text.len() - kept.len())
}

/// The part of a replacing worker's first message that carries the note and
/// the worktree, at most `budget` bytes. Empty when there is neither.
pub fn handoff_text(note: Option<&ProgressNote>, git: Option<&str>, budget: usize) -> String {
    let note = note.filter(|note| !note.is_blank());
    if note.is_none() && git.is_none() {
        return String::new();
    }
    let budget = budget.min(HANDOFF_BUDGET);
    let intro = match note {
        Some(note) => format!(
            "\n\nHandoff from the earlier worker. Tendly keeps its progress note (revision {}, updated {}); the worktree below is as it stands now:\n",
            note.revision,
            note.updated_at.format("%Y-%m-%d %H:%M UTC")
        ),
        None => "\n\nHandoff from the earlier worker. It left no progress note; the worktree below is as it stands now:\n".to_owned(),
    };
    let outro = "\nTake over what is there: read the diff and the commits, check the note against them (where they differ, trust the worktree and say so in your first report), and go on from the current step. Do not redo or rewrite work that is already in the worktree. Record your own progress with tendly_report `notes` at each important point, so the next worker does not start from nothing.\n";
    let Some(avail) = budget.checked_sub(intro.len() + outro.len()) else {
        return String::new();
    };
    let git = git.map(|git| {
        let share = GIT_BUDGET.min(avail / 3).saturating_sub(12);
        let kept = truncate_bytes(git, share);
        if kept.len() < git.len() {
            format!("{kept}… (cut)\n")
        } else {
            git.to_owned()
        }
    });
    let mut remaining = avail.checked_sub(git.as_ref().map_or(0, |git| git.len() + 48));
    let mut fields = Vec::new();
    if let Some(note) = note {
        for (key, label) in FIELDS {
            let text = note.field(key).trim();
            if text.is_empty() {
                continue;
            }
            let header = format!("\n{label}:\n");
            remaining = remaining.and_then(|bytes| bytes.checked_sub(header.len() + 1));
            fields.push((header, text));
        }
    }
    let Some(remaining) = remaining else {
        return String::new();
    };
    let share = crate::scheduler::dependency_preview_share(
        remaining,
        fields.iter().map(|(_, text)| text.len()).collect(),
    );
    let mut out = intro;
    for (header, text) in fields {
        out.push_str(&header);
        out.push_str(&cut(text, share));
        out.push('\n');
    }
    if let Some(git) = git {
        out.push_str("\nThe worktree now (git):\n```\n");
        out.push_str(&git);
        if !git.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("```\n");
    }
    out.push_str(outro);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn note(text: impl Fn(&str) -> String) -> ProgressNote {
        ProgressNote {
            ticket_id: Uuid::new_v4(),
            done: text("done"),
            current: text("current"),
            next: text("next"),
            findings: text("findings"),
            uncommitted: text("uncommitted"),
            session_id: None,
            revision: 3,
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn a_report_may_carry_part_of_a_note_and_nothing_odd() {
        assert_eq!(parse(&json!({ "state": "progress" })).unwrap(), None);
        assert_eq!(parse(&json!({ "notes": null })).unwrap(), None);
        let update = parse(&json!({ "notes": { "next": "  ship it\0 ", "done": "" } }))
            .unwrap()
            .unwrap();
        assert_eq!(update.next.as_deref(), Some("ship it?"));
        assert_eq!(update.done.as_deref(), Some(""));
        assert_eq!(update.current, None);
        for bad in [
            json!({ "notes": "text" }),
            json!({ "notes": {} }),
            json!({ "notes": { "plan": "x" } }),
            json!({ "notes": { "done": ["x"] } }),
            json!({ "notes": { "done": "x".repeat(FIELD_LIMIT + 1) } }),
            json!({ "notes": { "done": "password=hunter2hunter2hunter2" } }),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
        // The limit counts characters, so a full field of wide ones fits.
        assert!(parse(&json!({ "notes": { "done": "甲".repeat(FIELD_LIMIT) } })).is_ok());
    }

    #[test]
    fn the_handoff_lists_the_note_and_the_worktree_and_tells_the_worker_to_take_over() {
        let text = handoff_text(
            Some(&note(|field| format!("the {field} text"))),
            Some("$ git status --short --branch\n## main\n M a.rs\n"),
            HANDOFF_BUDGET,
        );
        for expected in [
            "revision 3",
            "Done:\nthe done text",
            "Current step:\nthe current text",
            "Next:\nthe next text",
            "Findings and decisions:\nthe findings text",
            "the uncommitted text",
            " M a.rs",
            "Do not redo or rewrite work that is already in the worktree",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        // Without a note it says so, and the worktree still comes.
        let bare = handoff_text(None, Some("## main\n"), HANDOFF_BUDGET);
        assert!(bare.contains("left no progress note") && bare.contains("## main"));
        // A blank note counts as none; with no worktree either there is nothing to add.
        let blank = note(|_| "  ".into());
        assert!(handoff_text(Some(&blank), None, HANDOFF_BUDGET).is_empty());
        assert!(handoff_text(None, None, HANDOFF_BUDGET).is_empty());
        // Empty fields are not listed.
        let mut partial = note(|_| String::new());
        partial.current = "only this".into();
        let text = handoff_text(Some(&partial), None, HANDOFF_BUDGET);
        assert!(text.contains("Current step:\nonly this") && !text.contains("Done:"));
    }

    #[test]
    fn a_large_note_and_worktree_stay_within_their_budget_and_every_field_keeps_a_share() {
        let big = note(|field| field.chars().next().unwrap().to_string().repeat(20_000));
        let git = "g".repeat(20_000);
        for budget in [HANDOFF_BUDGET, 6_000, 3_000] {
            let text = handoff_text(Some(&big), Some(&git), budget);
            assert!(text.len() <= budget, "{} > {budget}", text.len());
            assert!(text.contains("bytes cut]"));
            for field in ["d", "c", "n", "f", "u"] {
                assert!(
                    text.matches(field.repeat(100).as_str()).count() >= 1,
                    "{field}"
                );
            }
            assert!(text.matches(&"g".repeat(100)).count() >= 1);
        }
        for budget in 0..1_500 {
            assert!(handoff_text(Some(&big), Some(&git), budget).len() <= budget);
        }
        // Multi-byte text is cut on a character boundary, and short fields give their room away.
        let wide = note(|field| {
            if field == "done" {
                "甲".repeat(5_000)
            } else {
                "short".into()
            }
        });
        let text = handoff_text(Some(&wide), None, 4_000);
        assert!(text.len() <= 4_000 && text.contains("short") && text.contains('甲'));
        // A budget with no room for even the frame adds nothing.
        assert!(handoff_text(Some(&big), Some(&git), 100).is_empty());
    }

    fn git(directory: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(directory)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    #[tokio::test]
    async fn the_git_summary_shows_uncommitted_untracked_and_committed_work() {
        let directory = std::env::temp_dir().join(format!("tendly-handoff-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        git(&directory, &["init", "-q"]);
        std::fs::write(directory.join("kept.txt"), "one\n").unwrap();
        git(&directory, &["add", "."]);
        git(&directory, &["commit", "-q", "-m", "first commit"]);
        std::fs::write(directory.join("kept.txt"), "one\ntwo\n").unwrap();
        std::fs::write(directory.join("new.txt"), "new\n").unwrap();

        let summary = git_summary(&directory).await;
        for expected in [
            "$ git status --short --branch",
            " M kept.txt",
            "?? new.txt",
            "$ git diff --stat HEAD",
            "kept.txt | 1 +",
            "first commit",
        ] {
            assert!(summary.contains(expected), "{expected}: {summary}");
        }
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[tokio::test]
    async fn a_directory_that_is_no_checkout_is_said_so_rather_than_failing() {
        let directory =
            std::env::temp_dir().join(format!("tendly-handoff-none-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let summary = git_summary(&directory).await;
        assert!(summary.contains("not a git checkout"), "{summary}");
        let _ = std::fs::remove_dir_all(&directory);
    }
}
