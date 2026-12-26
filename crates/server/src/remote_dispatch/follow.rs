//! Asking how a run on another machine stands, and what follows from that
//! here. Its row is written before anything goes out and after anything came
//! in, so that all of it can be done again after a restart.
//!
//! A ready report is taken last of all it stands for: the code is fetched,
//! checked and in the ticket's branch before the report is in the ledger.
//! While that fails the report stays where it is, and is asked for again.

use super::*;
use crate::{
    orchestrator::CHANGES,
    remote_runs::Arriving,
    ticket_bundle::{self, BundleError, BundleFile, MAX_BUNDLE_BYTES},
    workspace_io::{COMMIT_TIMEOUT, run_git},
};
use sha2::{Digest, Sha256};
use tendly_domain::{AgentReport, ReportState};
use tendly_persistence::{
    APPROVAL_DETAIL_PREFIX, DispatchMessage, NewAsk, NewReport, ProgressUpdate,
    STALL_DETAIL_PREFIX, WATCHDOG_NOTICE_PREFIX,
};

const REPORTS_PAGE: usize = 50;
/// How often a message its worker does not take is sent.
const TRIES: i64 = 5;

/// Ask about one run, and do what follows.
pub(super) async fn poll(state: &AppState, run: Uuid) -> Result<(Polled, Option<RemoteDispatch>)> {
    let _turn = turn(run).await;
    let Some(mut row) = db(state, move |store| store.remote_dispatch(run)).await? else {
        return Ok((Polled::Over, None));
    };
    if row.state == RemoteDispatchState::Closed {
        return Ok((Polled::Over, Some(row)));
    }
    let ticket_id = row.ticket_id;
    let (ticket, newest) = db(state, move |store| {
        Ok((
            store.ticket(ticket_id)?,
            store.remote_dispatch_of_ticket(ticket_id)?,
        ))
    })
    .await?;
    let replaced = newest.is_some_and(|newest| newest.run_id != run);
    if row.state != RemoteDispatchState::Closing && (replaced || over(&row, ticket.as_ref())) {
        row.state = RemoteDispatchState::Closing;
        row.fetch_error = None;
        save(state, &row).await?;
    }
    // On the heap, all that is long below: together it is more than a stack holds.
    let polled = match row.state {
        RemoteDispatchState::Placing => Polled::Same,
        RemoteDispatchState::Starting => Box::pin(ask_again(state, &mut row)).await?,
        RemoteDispatchState::Running => Box::pin(follow(state, &mut row)).await?,
        RemoteDispatchState::Closing => Box::pin(wind_up(state, &mut row, ticket.as_ref())).await?,
        RemoteDispatchState::Closed => Polled::Over,
    };
    Ok((polled, Some(row)))
}

/// It is not known whether the run was started: ask for the same once more.
async fn ask_again(state: &AppState, row: &mut RemoteDispatch) -> Result<Polled> {
    let machine = row.machine_id;
    let ticket = ticket_of(state, row.ticket_id).await?;
    let placed = place::start(state, row).await?;
    if row.state == RemoteDispatchState::Running {
        return Ok(Polled::Changed);
    }
    if let place::Placed::Unsure { away } = placed {
        return Ok(if away { Polled::Away } else { Polled::Same });
    }
    if let Some(ticket) = ticket {
        place::settle_later(state, &ticket, machine, placed).await?;
    }
    Ok(Polled::Changed)
}

/// Write down what the other machine said of a run. Whether that is news.
pub(super) fn heard(row: &mut RemoteDispatch, mut view: Value) -> bool {
    if let Some(view) = view.as_object_mut() {
        // Kept with the ticket (`take_notes`).
        view.remove("notes");
    }
    let news = |key: &str| row.view[key] != view[key];
    let changed = row.lost
        || row.problem.is_some()
        || ["status", "last_report_id", "last_activity_at", "phase"]
            .into_iter()
            .any(news);
    row.status = view["status"].as_str().map(str::to_owned);
    row.view = view;
    row.answered_at = Some(Utc::now());
    row.problem = None;
    row.lost = false;
    changed
}

/// Write down that a call about a run came to nothing.
async fn missed(state: &AppState, row: &mut RemoteDispatch, trouble: Trouble) -> Result<Polled> {
    let polled = match trouble {
        Trouble::Away { why, .. } => {
            row.problem = Some(why);
            Polled::Away
        }
        Trouble::Unpaired(why) => {
            row.problem = Some(why);
            row.lost = true;
            Polled::Same
        }
        Trouble::Refused(refused) if refused.no_run() => {
            row.problem = Some("it does not know this run; it may have been paired anew".into());
            row.lost = true;
            Polled::Same
        }
        Trouble::Refused(refused) => {
            row.problem = Some(refused.message);
            Polled::Same
        }
    };
    save(state, row).await?;
    Ok(polled)
}

async fn follow(state: &AppState, row: &mut RemoteDispatch) -> Result<Polled> {
    let before = row.view.clone();
    let view = match get(state, row.machine_id, &row.run_id.to_string()).await {
        Ok(view) => view,
        Err(trouble) => {
            let polled = missed(state, row, trouble).await?;
            // What a report here still asks for needs no other machine.
            catch_up(state, row).await?;
            tell(state, row, false).await?;
            return Ok(polled);
        }
    };
    let notes = view["notes"].clone();
    let mut changed = heard(row, view);
    match row.status.as_deref() {
        // It has the code, and never got to start.
        Some("received") => {
            row.state = RemoteDispatchState::Starting;
            save(state, row).await?;
            return Box::pin(ask_again(state, row)).await;
        }
        Some("start_failed") => {
            let why = format!(
                "{} could not start it: {}",
                row.machine_name,
                row.view["error"].as_str().unwrap_or("it did not say why")
            );
            row.state = RemoteDispatchState::Closing;
            save(state, row).await?;
            let ticket = ticket_of(state, row.ticket_id).await?;
            requeue(state, row.ticket_id, row.session_id).await?;
            if let Some(ticket) = ticket {
                let failed = place::Placed::Failed { why, base: false };
                place::settle_later(state, &ticket, row.machine_id, failed).await?;
            }
            return Ok(Polled::Changed);
        }
        _ => {}
    }
    save(state, row).await?;
    take_notes(state, row, &notes).await?;
    take_phase(state, row).await?;
    if let Err(trouble) = Box::pin(hand_messages(state, row, &mut changed)).await? {
        return missed(state, row, trouble).await;
    }
    if let Err(trouble) = Box::pin(take_reports(state, row, &mut changed)).await? {
        return missed(state, row, trouble).await;
    }
    // Reminded or nudged there, it may go on at once: once more the same
    // means that it did not.
    let settled = before["status"] == row.view["status"]
        && before["last_activity_at"] == row.view["last_activity_at"];
    tell(state, row, settled).await?;
    Ok(if changed {
        Polled::Changed
    } else {
        Polled::Same
    })
}

async fn take_notes(state: &AppState, row: &mut RemoteDispatch, notes: &Value) -> Result<()> {
    let revision = notes["revision"].as_i64().unwrap_or_default();
    if revision <= row.notes_revision {
        return Ok(());
    }
    let field = |key: &str| {
        notes[key]
            .as_str()
            .map(|text| clip(text, crate::progress_notes::FIELD_LIMIT))
    };
    let update = ProgressUpdate {
        done: field("done"),
        current: field("current"),
        next: field("next"),
        findings: field("findings"),
        uncommitted: field("uncommitted"),
    };
    let session = row.session_id;
    if !update.is_empty() {
        db(state, move |store| {
            store.update_progress_note(session, &update)
        })
        .await?;
    }
    row.notes_revision = revision;
    save(state, row).await
}

async fn take_phase(state: &AppState, row: &RemoteDispatch) -> Result<()> {
    let Ok(phase) = serde_json::from_value::<tendly_domain::WorkPhase>(row.view["phase"].clone())
    else {
        return Ok(());
    };
    let _change = CHANGES.lock().await;
    if let Some(mut ticket) = ticket_of(state, row.ticket_id).await?
        && ticket.stage == TicketStage::Running
        && ticket.routing.work_phase != Some(phase)
    {
        ticket.routing.work_phase = Some(phase);
        crate::orchestrator::save_ticket(state, ticket).await?;
    }
    Ok(())
}

// ---- Messages.

/// Send what waits for the worker, in order, each under its own id until the
/// other machine says that it was delivered. One that may have arrived without
/// anyone knowing is never sent again.
async fn hand_messages(
    state: &AppState,
    row: &RemoteDispatch,
    changed: &mut bool,
) -> Result<std::result::Result<(), Trouble>> {
    let run = row.run_id;
    let messages = db(state, move |store| store.dispatch_messages(run)).await?;
    let mut moved = false;
    let mut trouble = None;
    for message in messages.into_iter().filter(|each| each.delivery.open()) {
        let id = message.message_id;
        if !db(state, move |store| store.sending_dispatch_message(run, id)).await? {
            continue;
        }
        let body = json!({ "message_id": id, "text": message.text });
        let answer = post(state, row.machine_id, &format!("{run}/messages"), &body).await;
        let (delivery, error, failed) = match answer {
            Ok(answer) if answer["delivery"] == "delivered" => {
                (DispatchDelivery::Delivered, None, false)
            }
            Ok(_) => (DispatchDelivery::Taken, None, false),
            Err(Trouble::Refused(refused)) if !refused.no_run() => became(row, &message, &refused),
            Err(why) => {
                trouble = Some(why);
                break;
            }
        };
        moved |= delivery != message.delivery;
        let closed = delivery == DispatchDelivery::Closed;
        let said = error.clone();
        db(state, move |store| {
            store.move_dispatch_message(run, id, delivery, error.as_deref(), failed)
        })
        .await?;
        if closed {
            let why = said.unwrap_or_default();
            let what = format!("a message did not reach its worker: {why}");
            tell_brain(state, row, &what).await?;
        }
        // The next one does not go before one that is held up.
        if delivery == DispatchDelivery::Waiting {
            break;
        }
    }
    if moved {
        *changed = true;
        // The ledger's own record of the message follows, before any report
        // that answers it is read.
        Box::pin(crate::conversations::drain_agent_queue(state)).await;
    }
    Ok(trouble.map_or(Ok(()), Err))
}

/// What a refused message is from then on, why, and whether that was a try its
/// worker did not take.
fn became(
    row: &RemoteDispatch,
    message: &DispatchMessage,
    refused: &Refused,
) -> (DispatchDelivery, Option<String>, bool) {
    let name = &row.machine_name;
    let said = |delivery| {
        (
            delivery,
            Some(format!("{name}: {}", refused.message)),
            false,
        )
    };
    match refused.code.as_str() {
        "delivery_uncertain" => (
            DispatchDelivery::Uncertain,
            Some(format!(
                "It is not known whether the worker on {name} got this message, so it is not sent again. Look at what it did, then send another."
            )),
            false,
        ),
        "delivery_failed" if message.failures + 1 >= TRIES => (
            DispatchDelivery::Closed,
            Some(format!(
                "The worker on {name} did not take it in {TRIES} tries: {}",
                refused.message
            )),
            true,
        ),
        "delivery_failed" => (
            DispatchDelivery::Waiting,
            Some(format!("{name}: {}", refused.message)),
            true,
        ),
        "interrupted" => (
            DispatchDelivery::Waiting,
            Some(format!(
                "The run on {name} was interrupted. The message waits until the person decides to go on with it."
            )),
            false,
        ),
        "cancelled" | "acknowledged" | "session_deleted" | "no_worktree" | "message_conflict"
        | "not_started" | "invalid" => said(DispatchDelivery::Closed),
        // Busy, or something that passes: it stays as it was.
        _ => said(message.delivery),
    }
}

// ---- Reports.

/// A report as it goes into the ledger. All of it is the other machine's text.
struct Taken {
    id: i64,
    state: ReportState,
    summary: String,
    detail: Option<String>,
    question: Option<String>,
    options: Vec<String>,
    command: Option<String>,
}

fn clip(text: &str, limit: usize) -> String {
    let mut short: String = text
        .chars()
        .map(|c| if c == '\0' { '?' } else { c })
        .take(limit)
        .collect();
    if text.chars().nth(limit).is_some() {
        short.pop();
        short.push('…');
    }
    short
}

impl Taken {
    fn read(value: &Value) -> Option<Self> {
        let text = |key: &str, limit| {
            value[key]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .map(|text| clip(text, limit))
        };
        let state = value["state"]
            .as_str()
            .and_then(ReportState::parse)
            .unwrap_or(ReportState::Progress);
        let mut detail = text("detail", crate::agent_roles::DETAIL_LIMIT);
        if let Some(failure) = value["endpoint_failure"].as_str() {
            // Nothing here holds its endpoint: that is the other machine's.
            let said = format!("Its endpoint there failed: {}.\n\n", clip(failure, 40));
            let rest = detail.unwrap_or_default();
            detail = Some(clip(
                &format!("{said}{rest}"),
                crate::agent_roles::DETAIL_LIMIT,
            ));
        }
        // How Tendly marks what it wrote itself.
        let ours = [
            APPROVAL_DETAIL_PREFIX,
            STALL_DETAIL_PREFIX,
            WATCHDOG_NOTICE_PREFIX,
        ];
        let theirs = |text: String, limit| {
            if ours.iter().any(|prefix| text.starts_with(prefix)) {
                clip(&format!("> {text}"), limit)
            } else {
                text
            }
        };
        let question = text("question", crate::agent_roles::QUESTION_LIMIT)
            .filter(|_| state == ReportState::Waiting);
        let options = value["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|option| !option.trim().is_empty())
            .map(|option| clip(option, crate::report_asks::OPTION_LIMIT))
            .take(crate::report_asks::MAX_OPTIONS)
            .collect();
        Some(Self {
            id: value["id"].as_i64().filter(|id| *id > 0)?,
            state,
            summary: theirs(
                text("summary", crate::agent_roles::SUMMARY_LIMIT).unwrap_or_else(|| "-".into()),
                crate::agent_roles::SUMMARY_LIMIT,
            ),
            detail: detail.map(|detail| theirs(detail, crate::agent_roles::DETAIL_LIMIT)),
            question,
            options,
            command: text("command", crate::report_asks::COMMAND_LIMIT),
        })
    }

    /// The same as news only: nothing follows from it.
    fn told_only(mut self, why: &str) -> Self {
        if self.state != ReportState::Progress {
            let mut detail = why.to_owned();
            for part in [&self.detail, &self.question].into_iter().flatten() {
                detail.push_str("\n\n");
                detail.push_str(part);
            }
            self.detail = Some(clip(&detail, crate::agent_roles::DETAIL_LIMIT));
            self.state = ReportState::Progress;
            self.question = None;
        }
        self
    }

    /// Into the ledger, once, with the commit its work is at. The question goes
    /// with what it offers, except for a check: no command of the other
    /// machine's is run here.
    async fn store(
        self,
        state: &AppState,
        row: &mut RemoteDispatch,
        head: Option<String>,
    ) -> Result<Option<AgentReport>> {
        let at = head.clone();
        let (run, session, id) = (row.run_id, row.session_id, self.id);
        let stored = db(state, move |store| {
            let ask = NewAsk {
                options: &self.options,
                command: self.command.as_deref(),
                check: None,
            };
            store.add_dispatch_report(
                run,
                id,
                session,
                NewReport {
                    state: self.state,
                    summary: &self.summary,
                    detail: self.detail.as_deref(),
                    question: self.question.as_deref(),
                },
                self.question.is_some().then_some(&ask),
                at.as_deref(),
            )
        })
        .await?;
        if stored.is_some() && head.is_some() {
            row.head = head;
        }
        row.cursor = row.cursor.max(id);
        Ok(stored)
    }
}

async fn next_reports(
    state: &AppState,
    row: &RemoteDispatch,
) -> std::result::Result<(Vec<Taken>, bool), Trouble> {
    let path = format!(
        "{}/reports?after={}&limit={REPORTS_PAGE}",
        row.run_id, row.cursor
    );
    let page = get(state, row.machine_id, &path).await?;
    let mut found: Vec<Taken> = page["reports"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Taken::read)
        .filter(|report| report.id > row.cursor)
        .collect();
    found.sort_by_key(|report| report.id);
    let more = page["more"] == true && !found.is_empty();
    Ok((found, more))
}

/// Do what follows from the reports that are here and was not done: Tendly
/// ended in between. Whether there was any.
async fn catch_up(state: &AppState, row: &RemoteDispatch) -> Result<bool> {
    let run = row.run_id;
    let unapplied = db(state, move |store| store.unapplied_dispatch_reports(run)).await?;
    let any = !unapplied.is_empty();
    for (id, report) in unapplied {
        apply(state, row, id, report.state).await?;
    }
    Ok(any)
}

/// Take the reports that are not here yet, oldest first. A ready one whose
/// code cannot be had stops the line: it, and all after it, are asked for again.
async fn take_reports(
    state: &AppState,
    row: &mut RemoteDispatch,
    changed: &mut bool,
) -> Result<std::result::Result<(), Trouble>> {
    let run = row.run_id;
    *changed |= catch_up(state, row).await?;
    loop {
        let (found, more) = match next_reports(state, row).await {
            Ok(page) => page,
            Err(trouble) => return Ok(Err(trouble)),
        };
        for report in found {
            *changed = true;
            let (id, kind) = (report.id, report.state);
            // Told of again, as after a restart: what came with it was taken
            // then, and what is there by now was not reported.
            if db(state, move |store| store.has_dispatch_report(run, id)).await? {
                row.cursor = row.cursor.max(id);
                save(state, row).await?;
                continue;
            }
            if kind != ReportState::Ready {
                report.store(state, row, None).await?;
                apply(state, row, id, kind).await?;
                continue;
            }
            match Box::pin(take_ready(state, row, report)).await? {
                Readied::Taken => {}
                Readied::Later(why) => {
                    // Not news when it is asked for again and fails again.
                    *changed = row.fetch_error.as_ref() != Some(&why);
                    row.fetch_error = Some(why);
                    save(state, row).await?;
                    return Ok(Ok(()));
                }
                Readied::Away(trouble) => {
                    row.fetch_error = Some("it could not be reached for the code".into());
                    return Ok(Err(trouble));
                }
            }
        }
        if !more {
            return Ok(Ok(()));
        }
    }
}

/// What became of a ready report.
enum Readied {
    Taken,
    /// It stays there and is asked for again.
    Later(String),
    Away(Trouble),
}

/// Take a ready report with the code it stands for. The code is fetched with
/// no lock held. Then, in one step under `CHANGES`, the branch moves, the
/// report is written down and the ticket goes to review: a delivery comes
/// before all of that or after it, and never finds half.
async fn take_ready(state: &AppState, row: &mut RemoteDispatch, report: Taken) -> Result<Readied> {
    let (run, id) = (row.run_id, report.id);
    let bound = |row: &RemoteDispatch, ticket: &Ticket| ticket.session_id == Some(row.session_id);
    let open = |row: &RemoteDispatch, ticket: &Ticket| {
        bound(row, ticket) && matches!(ticket.stage, TicketStage::Running | TicketStage::Review)
    };
    let delivered = |row: &RemoteDispatch, ticket: &Ticket| {
        bound(row, ticket) && ticket.stage == TicketStage::Delivered
    };
    let ticket = ticket_of(state, row.ticket_id).await?;
    let mut only = "Reported after the ticket was over.".to_owned();
    if ticket.is_some_and(|ticket| open(row, &ticket) || delivered(row, &ticket)) {
        let head = match Box::pin(collect(state, row)).await? {
            Collected::Kept(head) => head,
            Collected::Later(why) => return Ok(Readied::Later(why)),
            Collected::Away(trouble) => return Ok(Readied::Away(trouble)),
            Collected::Unusable(why) => {
                send_back(state, row, id, &why).await?;
                row.fetch_error = None;
                only = format!(
                    "It said that it is ready, but its code was not taken: {why}\nThe worker was told."
                );
                told(state, row, report, &only).await?;
                return Ok(Readied::Taken);
            }
        };
        let change = CHANGES.lock().await;
        let ticket = ticket_of(state, row.ticket_id).await?;
        if let Some(ticket) = ticket.as_ref().filter(|ticket| open(row, ticket)) {
            if let Err(why) = bring_in(state, row, ticket, head.as_deref()).await? {
                return Ok(Readied::Later(why));
            }
            let paths = scheduler::ready_paths_held(state, row.session_id).await?;
            // From the moment the branch moved to here, `unreported` keeps the
            // ticket from being delivered with it.
            report.store(state, row, head).await?;
            row.fetch_error = None;
            save(state, row).await?;
            let ready = scheduler::ready_transition(state, row.session_id, &paths).await?;
            drop(change);
            Box::pin(scheduler::reported(
                state,
                row.session_id,
                ReportState::Ready,
                ready,
            ))
            .await?;
            db(state, move |store| store.dispatch_report_applied(run, id)).await?;
            return Ok(Readied::Taken);
        }
        drop(change);
        if let (Some(_), Some(head)) = (ticket.filter(|ticket| delivered(row, ticket)), head)
            && row.head.as_ref() != Some(&head)
        {
            if let Err(why) = put_beside(state, row, head).await? {
                return Ok(Readied::Later(why));
            }
            only = format!(
                "Reported after the ticket was delivered. Its code is not part of that; it is kept on branch {}.",
                late_branch(row)
            );
        }
        row.fetch_error = None;
    }
    told(state, row, report, &only).await?;
    Ok(Readied::Taken)
}

/// Take a ready report as news only.
async fn told(state: &AppState, row: &mut RemoteDispatch, report: Taken, why: &str) -> Result<()> {
    let id = report.id;
    report.told_only(why).store(state, row, None).await?;
    save(state, row).await?;
    apply(state, row, id, ReportState::Progress).await
}

/// Move the ticket's branch to a run's result, together with the worktree it is
/// judged in, whatever the ticket delivers. The branch moves only while that
/// worktree is on it; without a result both have to be at the start. `Err` says
/// what is in the way. Call it under `CHANGES`.
async fn bring_in(
    state: &AppState,
    row: &RemoteDispatch,
    ticket: &Ticket,
    head: Option<&str>,
) -> Result<std::result::Result<(), String>> {
    let session = crate::session_record(state, row.session_id).await?;
    let place = match crate::checkouts::work_cwd(state, ticket, &session).await {
        Ok(place) => place,
        Err(error) => return Ok(Err(error.message)),
    };
    let (run, branch) = (row.run_id, &row.branch);
    if let Some(head) = head {
        let repo = crate::root(state, row.workspace_id).await?;
        let moved = ticket_bundle::advance_branch(&repo, run, head, branch, Some(&place)).await;
        if let Err(error) = moved {
            return Ok(Err(error.to_string()));
        }
        crate::worktree_cleanup::reached("fast-forwarded", &place.to_string_lossy());
    }
    let at = head.unwrap_or(&row.base_commit);
    Ok(match ticket_bundle::moved_on(&place, branch, at).await {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(format!("{why}; the work is judged there")),
        Err(error) => Err(error.to_string()),
    })
}

/// What follows from a report that is in the ledger. Done again when Tendly
/// ended in between.
async fn apply(state: &AppState, row: &RemoteDispatch, id: i64, kind: ReportState) -> Result<()> {
    let ready = if kind == ReportState::Ready {
        let (_change, paths) = scheduler::lock_ready(state, row.session_id).await?;
        scheduler::ready_transition(state, row.session_id, &paths).await?
    } else {
        None
    };
    Box::pin(scheduler::reported(state, row.session_id, kind, ready)).await?;
    let run = row.run_id;
    db(state, move |store| store.dispatch_report_applied(run, id)).await
}

/// Tell the worker why its code was not taken. The same report asks for the
/// same message, however often it is read.
async fn send_back(state: &AppState, row: &RemoteDispatch, report: i64, why: &str) -> Result<()> {
    let digest = Sha256::digest(format!("{} report {report} was not taken", row.run_id));
    let bytes: [u8; 16] = digest[..16].try_into().expect("16 bytes of a digest");
    let message = uuid::Builder::from_custom_bytes(bytes).into_uuid();
    let text = format!(
        "Your ready report was not accepted, because the code could not be taken over to the machine this ticket belongs to: {why}\n\nPut that right without rewriting commits you reported before: build on commit {}, commit, and report ready again.",
        row.head.as_ref().unwrap_or(&row.base_commit)
    );
    let run = row.run_id;
    db(state, move |store| {
        store.queue_dispatch_message(run, message, &text)
    })
    .await?;
    look_at(run);
    Ok(())
}

// ---- Code.

/// What became of fetching a run's code.
enum Collected {
    /// The commit is in the repository, at the run's own ref and on no branch
    /// yet; or nothing was committed.
    Kept(Option<String>),
    /// It may work another time, or once something here was put right.
    Later(String),
    /// The worker has to change it.
    Unusable(String),
    Away(Trouble),
}

enum Fetched {
    Nothing {
        head: String,
        base: Option<String>,
    },
    Code {
        head: String,
        base: String,
        bundle: BundleFile,
    },
    Bad(BundleError),
    Refused(Refused),
}

async fn read_code(response: reqwest::Response) -> std::result::Result<Fetched, String> {
    let status = response.status();
    let named = |name: &str| {
        let value = response.headers().get(name)?;
        Some(value.to_str().ok()?.to_owned())
    };
    let (head, base) = (named("x-tendly-head"), named("x-tendly-base"));
    if let (true, Some(head), Some(base)) = (status.is_success(), head, base) {
        let body = axum::body::Body::from_stream(response.bytes_stream());
        return match BundleFile::receive(Arriving::new(body), MAX_BUNDLE_BYTES).await {
            Ok(bundle) => Ok(Fetched::Code { head, base, bundle }),
            Err(BundleError::Git(why)) => Err(why),
            Err(error) => Ok(Fetched::Bad(error)),
        };
    }
    let (status, body) = read_json(response).await?;
    Ok(match body["head"].as_str() {
        Some(head) if status.is_success() && body["changes"] == false => Fetched::Nothing {
            head: head.to_owned(),
            base: body["base"].as_str().map(str::to_owned),
        },
        _ => Fetched::Refused(Refused::of(status, &body)),
    })
}

async fn fetch(state: &AppState, row: &RemoteDispatch) -> std::result::Result<Fetched, Trouble> {
    let path = format!("/api/peer/runs/{}/bundle", row.run_id);
    let found = peers::on_run(
        state,
        row.machine_id,
        reqwest::Method::GET,
        &path,
        Sent::Nothing,
        TRANSFER,
        |answer| Box::pin(read_code(answer)),
    )
    .await?;
    Ok(found)
}

/// Whether what is wrong with a result is for its worker to put right.
fn for_the_worker(error: &BundleError) -> bool {
    matches!(
        error,
        BundleError::TooLarge { .. }
            | BundleError::TooLargeUnpacked(_)
            | BundleError::Integrity(_)
            | BundleError::NotDescendant { .. }
            | BundleError::CaseCollision(_)
            | BundleError::Submodules(_)
            | BundleError::LfsPointers(_)
            | BundleError::UnreadableNames(_)
            | BundleError::RefTaken(_)
    )
}

/// Fetch what the run committed so far. Always from the commit it started at,
/// under the same run id, so that what an earlier round brought is built on.
/// No branch moves.
async fn collect(state: &AppState, row: &RemoteDispatch) -> Result<Collected> {
    let (head, base, bundle) = match fetch(state, row).await {
        Ok(Fetched::Code { head, base, bundle }) => (head, base, bundle),
        Ok(Fetched::Nothing { head, base }) => {
            if base.as_ref() != Some(&row.base_commit) {
                return Ok(other_start(row, base.as_deref().unwrap_or("nowhere")));
            }
            return Ok(match &row.head {
                Some(before) => Collected::Unusable(format!(
                    "HEAD is at {head} there, without the commits of {before} that were reported before"
                )),
                None if head != row.base_commit => Collected::Later(format!(
                    "it says that nothing was committed, but its worktree is at {head}, not at {}",
                    row.base_commit
                )),
                None => Collected::Kept(None),
            });
        }
        Ok(Fetched::Bad(error)) if for_the_worker(&error) => {
            return Ok(Collected::Unusable(error.to_string()));
        }
        Ok(Fetched::Bad(error)) => return Ok(Collected::Later(error.to_string())),
        Ok(Fetched::Refused(refused)) => {
            return Ok(match refused.code.as_str() {
                "not_descendant" | "unsupported_code" | "too_large" => {
                    Collected::Unusable(refused.message)
                }
                _ if refused.no_run() => Collected::Away(Trouble::Refused(refused)),
                _ => Collected::Later(refused.message),
            });
        }
        Err(trouble) => return Ok(Collected::Away(trouble)),
    };
    if base != row.base_commit {
        return Ok(other_start(row, &base));
    }
    let repo = crate::root(state, row.workspace_id).await?;
    let done = ticket_bundle::keep_result(&repo, row.run_id, &base, &head, &bundle).await;
    Ok(match done {
        Ok(_) => Collected::Kept(Some(head)),
        Err(error @ BundleError::RefTaken(_)) => Collected::Unusable(format!(
            "commit {head} does not contain the commits that were reported before ({}): their history was rewritten. {error}",
            row.head.as_deref().unwrap_or("see the ref")
        )),
        Err(error) if for_the_worker(&error) => Collected::Unusable(error.to_string()),
        Err(error) => Collected::Later(error.to_string()),
    })
}

fn other_start(row: &RemoteDispatch, base: &str) -> Collected {
    Collected::Later(format!(
        "it says that the work started from {base}, not from {}",
        row.base_commit
    ))
}

// ---- Telling.

/// Tell the super agent once about what needs someone to look.
async fn tell(state: &AppState, row: &mut RemoteDispatch, settled: bool) -> Result<()> {
    let ticket = ticket_of(state, row.ticket_id).await?;
    if !ticket.is_some_and(|ticket| {
        matches!(ticket.stage, TicketStage::Running | TicketStage::Review)
            && ticket.session_id == Some(row.session_id)
    }) {
        return Ok(());
    }
    let run = row.run_id;
    let messages = db(state, move |store| store.dispatch_messages(run)).await?;
    let name = &row.machine_name;
    let reported = |what: &str| row.view[what].as_str().unwrap_or_default().to_owned();
    let found = if row.lost {
        Some(("lost".to_owned(), said(row, false)))
    } else if row.problem.is_some() {
        // It comes back by itself. What was told stays told.
        return Ok(());
    } else if let Some(why) = &row.fetch_error {
        Some((
            format!("fetch {why}"),
            format!(
                "it is ready on {name}, but its code could not be fetched, so it is not in review: {why}. It is tried again by itself."
            ),
        ))
    } else if let Some(message) = messages
        .last()
        .filter(|last| last.delivery == DispatchDelivery::Uncertain)
    {
        Some((format!("uncertain {}", message.message_id), said(row, true)))
    } else {
        match row.status.as_deref() {
            Some("interrupted") => Some((
                format!("interrupted {}", reported("reason")),
                format!(
                    "{} The person decides whether to go on or to send it out again.",
                    said(row, false)
                ),
            )),
            Some("cancelled") => Some(("cancelled".into(), said(row, false))),
            Some("waiting_for_approval") => Some((
                "waiting_for_approval".into(),
                format!(
                    "its worker waits for approval on {name}; the person decides that there. It is not stuck."
                ),
            )),
            Some("finished") if row.view["failure"].is_object() => {
                let why = row.view["failure"]["message"].as_str().unwrap_or_default();
                Some((
                    format!("failed {why}"),
                    format!("its worker on {name} stopped: {why}"),
                ))
            }
            Some("finished") if row.view["reported"] == false => {
                if !settled {
                    return Ok(());
                }
                Some((
                    format!("unreported {}", reported("last_activity_at")),
                    format!(
                        "its worker on {name} ended its turn without a report. Message it to report. Its last reply was:\n{}",
                        clip(&reported("last_reply"), 2_000)
                    ),
                ))
            }
            _ => None,
        }
    };
    let key = found.as_ref().map(|(key, _)| key.clone());
    if row.told == key {
        return Ok(());
    }
    if let Some((_, what)) = &found {
        tell_brain(state, row, what).await?;
    }
    row.told = key;
    save(state, row).await
}

// ---- The end.

/// The ticket is over. Take what is still there into the ledger and the
/// repository, then have the other machine clean up. Until it says that it did,
/// this is asked for again.
async fn wind_up(
    state: &AppState,
    row: &mut RemoteDispatch,
    ticket: Option<&Ticket>,
) -> Result<Polled> {
    let delivered = ticket.is_some_and(|ticket| {
        ticket.stage == TicketStage::Delivered && ticket.session_id == Some(row.session_id)
    });
    let run = row.run_id;
    let view = match get(state, row.machine_id, &run.to_string()).await {
        Ok(view) => view,
        Err(trouble) => return gone_or(state, row, trouble).await,
    };
    heard(row, view);
    save(state, row).await?;
    let status = row.status.clone().unwrap_or_default();
    // A worker that handed in its work may still be ending its turn.
    if delivered && matches!(&*status, "starting" | "running") {
        return Ok(Polled::Same);
    }
    // One that still waits for something there takes no confirmation until it
    // was cancelled, delivered or not.
    let ended =
        matches!(&*status, "cancelled" | "start_failed") || (delivered && status == "finished");
    if !ended {
        match post(state, row.machine_id, &format!("{run}/cancel"), &json!({})).await {
            Ok(view) => {
                heard(row, view);
                save(state, row).await?;
            }
            Err(trouble) => return gone_or(state, row, trouble).await,
        }
    }
    loop {
        let (found, more) = match next_reports(state, row).await {
            Ok(page) => page,
            Err(trouble) => return gone_or(state, row, trouble).await,
        };
        for report in found {
            let id = report.id;
            let report = report.told_only("Reported after the ticket was over.");
            report.store(state, row, None).await?;
            db(state, move |store| store.dispatch_report_applied(run, id)).await?;
        }
        if !more {
            break;
        }
    }
    let head = row.view["head"].as_str().map(str::to_owned);
    if let Some(head) = head
        .as_ref()
        .filter(|head| **head != row.base_commit && row.head.as_ref() != Some(*head))
    {
        match Box::pin(keep_late(state, row, delivered)).await? {
            Collected::Kept(_) => {}
            Collected::Later(why) => {
                row.fetch_error = Some(why);
                save(state, row).await?;
                return Ok(Polled::Same);
            }
            Collected::Away(trouble) => return gone_or(state, row, trouble).await,
            Collected::Unusable(why) => {
                // Never confirmed, so it stays where it is.
                let kept = json!({
                    "reason": "not_fetched",
                    "message": format!(
                        "Commit {head} could not be taken over, so nothing was deleted on {}: {why}",
                        row.machine_name
                    ),
                    "files": [],
                });
                return close(state, row, kept).await;
            }
        }
        row.fetch_error = None;
    }
    let body = json!({ "report_cursor": row.cursor, "head": head });
    match post(state, row.machine_id, &format!("{run}/acknowledge"), &body).await {
        Ok(answer) => {
            row.acknowledged_at = Some(Utc::now());
            close(state, row, answer["kept"].clone()).await
        }
        Err(Trouble::Refused(refused)) if !refused.no_run() => {
            // It went on meanwhile: once more from the beginning.
            tracing::debug!(%run, code = %refused.code, "a run elsewhere was not confirmed: {}", refused.message);
            row.problem = Some(refused.message);
            save(state, row).await?;
            Ok(Polled::Same)
        }
        Err(trouble) => gone_or(state, row, trouble).await,
    }
}

/// A run that is not known there any more is over; anything else is tried
/// again.
async fn gone_or(state: &AppState, row: &mut RemoteDispatch, trouble: Trouble) -> Result<Polled> {
    let had_run = row.status.is_some();
    let polled = missed(state, row, trouble).await?;
    if !row.lost {
        return Ok(polled);
    }
    // One that never got there left nothing.
    row.lost = had_run;
    let kept = if had_run {
        json!({
            "reason": "lost",
            "message": format!(
                "Contact with {} was lost before it could clean up. What the run left stays there.",
                row.machine_name
            ),
            "files": [],
        })
    } else {
        Value::Null
    };
    close(state, row, kept).await
}

async fn close(state: &AppState, row: &mut RemoteDispatch, kept: Value) -> Result<Polled> {
    row.state = RemoteDispatchState::Closed;
    row.kept = kept;
    row.problem = None;
    row.fetch_error = None;
    save(state, row).await?;
    if let Err(error) = drop_ref(state, row).await {
        tracing::debug!(run = %row.run_id, "the ref of a run stays: {}", error.message);
    }
    tracing::info!(run = %row.run_id, machine = %row.machine_id, "a run on another machine is over");
    Ok(Polled::Over)
}

/// Fetch commits nobody looked at. They do not go into the branch of a
/// delivered ticket, which was accepted without them, but into one beside it.
async fn keep_late(
    state: &AppState,
    row: &mut RemoteDispatch,
    delivered: bool,
) -> Result<Collected> {
    let head = match collect(state, row).await? {
        Collected::Kept(Some(head)) => head,
        other => return Ok(other),
    };
    let repo = crate::root(state, row.workspace_id).await?;
    let own = format!("refs/heads/{}", row.branch);
    let exists = git(&repo, &["show-ref", "--verify", &own]).await.is_ok();
    let put = if exists && !delivered {
        ticket_bundle::advance_branch(&repo, row.run_id, &head, &row.branch, None)
            .await
            .map_err(|error| error.to_string())
    } else {
        put_beside(state, row, head.clone()).await?
    };
    Ok(match put {
        Ok(()) => {
            row.head = Some(head.clone());
            save(state, row).await?;
            Collected::Kept(Some(head))
        }
        Err(why) => Collected::Later(why),
    })
}

fn late_branch(row: &RemoteDispatch) -> String {
    format!("tendly/late-{}", row.run_id)
}

/// Put a result that is kept on the branch beside the ticket's own, and say so.
async fn put_beside(
    state: &AppState,
    row: &mut RemoteDispatch,
    head: String,
) -> Result<std::result::Result<(), String>> {
    let repo = crate::root(state, row.workspace_id).await?;
    let late = late_branch(row);
    let there = format!("refs/heads/{late}");
    if git(&repo, &["show-ref", "--verify", &there]).await.is_err() {
        let from = row.head.as_ref().unwrap_or(&row.base_commit);
        git(&repo, &["update-ref", &there, from, ""]).await?;
    }
    if let Err(error) = ticket_bundle::advance_branch(&repo, row.run_id, &head, &late, None).await {
        return Ok(Err(error.to_string()));
    }
    row.head = Some(head);
    save(state, row).await?;
    let what = format!(
        "its worker on {} committed more after the ticket was over. That is not part of it; it is kept on branch {late}.",
        row.machine_name
    );
    tell_brain(state, row, &what).await?;
    Ok(Ok(()))
}

async fn git(repo: &std::path::Path, args: &[&str]) -> Result<String> {
    let args = args.iter().map(|arg| (*arg).to_owned()).collect();
    let (stdout, stderr, ok) = run_git(repo, args, COMMIT_TIMEOUT).await?;
    if !ok {
        return Err(ApiError::conflict(
            String::from_utf8_lossy(&stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
}

/// The ref a result came in by is not needed once a branch has it.
async fn drop_ref(state: &AppState, row: &RemoteDispatch) -> Result<()> {
    let Some(head) = &row.head else {
        return Ok(());
    };
    let repo = crate::root(state, row.workspace_id).await?;
    let holding = [
        "for-each-ref",
        "--count=1",
        "--contains",
        head,
        "refs/heads",
    ];
    if !git(&repo, &holding).await?.is_empty() {
        let name = format!("refs/tendly/in/{}", row.run_id);
        git(&repo, &["update-ref", "-d", &name, head]).await?;
    }
    Ok(())
}
