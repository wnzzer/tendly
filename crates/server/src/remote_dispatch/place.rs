//! Sending a queued ticket to its machine. Every step may be made again: the
//! run id and the request are written down before they are sent, the other
//! machine takes the same ones any number of times, and a ticket goes back to
//! the queue only when it is certain that nothing was started for it.

use super::*;
use crate::{
    checkouts::TicketCheckout,
    endpoint_routing::{Pool, Waiting},
    orchestrator::CHANGES,
    scheduler::Settings,
    ticket_bundle::{self, MAX_BUNDLE_BYTES, Outbound},
    ticket_git,
    workspace_io::{git_branches, valid_rev},
};
use recover::Before;
use tendly_domain::{AgentRole, Deliverable, InteractionMode, Requirement, Restart, Session};

/// The most the other machine takes as a task (`remote_runs`), should it not say.
const MAX_TASK_BYTES: u64 = 30 * 1024;
const MAX_TITLE_CHARS: usize = 120;
/// How long a machine that had no place, or a ticket that is held for
/// something there, is left alone.
const LATER: Duration = Duration::from_secs(20);

/// What became of trying to send a ticket out.
pub(super) enum Placed {
    /// Its run was started: it is followed from here on.
    Out,
    /// It may have been started, and is asked for again under the same id.
    /// `away` when the machine did not answer.
    Unsure { away: bool },
    /// Something there has to come free first. `machine` when no other
    /// ticket would find a place there either.
    Later { wait: Waiting, machine: bool },
    /// The person has to change something first.
    Held(String),
    /// It failed. `base` when the ticket's own code could not be prepared.
    Failed { why: String, base: bool },
    /// The ticket changed meanwhile.
    Changed,
}

/// Machines and tickets left alone until then, and what the machine said.
type Gates = HashMap<Uuid, (Instant, Option<Waiting>)>;
static GATES: LazyLock<Mutex<Gates>> = LazyLock::new(Mutex::default);
/// Machines a ticket is being sent to now: one at a time, so that two do not
/// both take the last place there.
static PLACING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

/// The person asked to try again: nothing is waited out.
pub(crate) fn open_gates() {
    GATES.lock().expect("gates").clear();
}

/// Send a queued ticket to its machine, on a task of its own: asking there may
/// take a while, and the scheduler goes on meanwhile.
pub(crate) fn place(state: &AppState, requirement: &Requirement, ticket: &Ticket, machine: Uuid) {
    {
        let mut gates = GATES.lock().expect("gates");
        gates.retain(|_, (until, _)| *until > Instant::now());
        if gates.contains_key(&ticket.id) {
            return;
        }
        if let Some((_, wait)) = gates.get(&machine) {
            if let Some(wait) = wait {
                scheduler::wait_for_slot(ticket.id, wait.clone());
            }
            return;
        }
    }
    if !PLACING.lock().expect("placing").insert(machine) {
        if scheduler::waiting_for(ticket.id).is_none() {
            let name = state.peers.name_of(machine).unwrap_or_default();
            scheduler::wait_for_slot(
                ticket.id,
                Waiting::new(
                    "machine",
                    format!("{name}: another ticket is being sent there"),
                ),
            );
        }
        return;
    }
    let (state, requirement, ticket) = (state.clone(), requirement.clone(), ticket.clone());
    tokio::spawn(async move {
        struct Placing(Uuid);
        impl Drop for Placing {
            fn drop(&mut self) {
                PLACING.lock().expect("placing").remove(&self.0);
                scheduler::wake();
            }
        }
        let _placing = Placing(machine);
        let id = ticket.id;
        let placed = send(&state, &requirement, &ticket, machine)
            .await
            .unwrap_or_else(|error| Placed::Failed {
                why: error.message,
                base: false,
            });
        settle(&state, &requirement, &ticket, machine, placed);
        tracing::debug!(ticket = %id, %machine, "looked for a place for a ticket elsewhere");
    });
}

fn gate(id: Uuid, wait: Option<Waiting>) {
    let until = Instant::now() + LATER;
    GATES.lock().expect("gates").insert(id, (until, wait));
}

/// The same for a run that was started before and turned out not to have.
pub(super) async fn settle_later(
    state: &AppState,
    ticket: &Ticket,
    machine: Uuid,
    placed: Placed,
) -> Result<()> {
    let id = ticket.requirement_id;
    if let Some(requirement) = db(state, move |store| store.requirement(id)).await? {
        settle(state, &requirement, ticket, machine, placed);
    }
    Ok(())
}

fn settle(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
    machine: Uuid,
    placed: Placed,
) {
    match placed {
        Placed::Out | Placed::Unsure { .. } => {
            scheduler::started(ticket.id);
            WAKE.notify_one();
        }
        Placed::Changed => {}
        Placed::Later { wait, machine: all } => {
            gate(
                if all { machine } else { ticket.id },
                all.then(|| wait.clone()),
            );
            scheduler::wait_for_slot(ticket.id, wait);
        }
        Placed::Held(why) => {
            gate(ticket.id, None);
            hold_machine(state, requirement, ticket, why);
        }
        Placed::Failed { why, base } => {
            scheduler::release(ticket.id);
            scheduler::start_failed(state, requirement, ticket, &why, base);
        }
    }
}

pub(crate) fn hold_machine(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
    why: String,
) {
    if scheduler::hold_back(ticket.id, why.clone()) {
        scheduler::notify_brain(
            state,
            requirement.brain_session_id,
            Ref::uuid(RefKind::Ticket, ticket.id),
            format!(
                "\n- {} {} (ticket {}) cannot be sent to its machine: {why}",
                ticket.key, ticket.title, ticket.id
            ),
        );
    }
}

/// A queued ticket can still have an outstanding start. Recover that run
/// under its original pairing. Only a ticket with no such worker may move.
/// Leave any unused placement on the old pairing for normal cleanup: even
/// an uploaded bundle belongs to the old caller on the receiving machine.
pub(crate) async fn repair_pairing(state: &AppState, ticket: &Ticket, old: Uuid) -> Result<bool> {
    if adopted(state, ticket).await? {
        return Ok(true);
    }
    let Some(machine) = state.peers.replacement(old) else {
        return Ok(false);
    };
    // Serialised with take, start and a person's edits. If the ticket was
    // taken while we looked, never put it back in the queue.
    let _change = CHANGES.lock().await;
    let mut next = ticket.clone();
    let moved = db(state, move |store| {
        if store.ticket(next.id)?.as_ref() != Some(&next)
            || next.stage != TicketStage::Queued
            || next.machine != Some(old)
            || store
                .remote_dispatches_of_ticket(next.id)?
                .iter()
                .any(|row| {
                    !recover::superseded(row, &next)
                        && (matches!(
                            row.state,
                            RemoteDispatchState::Starting | RemoteDispatchState::Running
                        ) || recover::may_have_run(row))
                })
        {
            return Ok(false);
        }
        next.machine = Some(machine);
        next.updated_at = Utc::now();
        store.update_ticket(&next)?;
        Ok(true)
    })
    .await?;
    if moved {
        tracing::info!(ticket = %ticket.id, %old, %machine, "queued ticket followed the same machine to its new pairing");
        machine_changed(ticket.id);
    }
    Ok(moved)
}

/// A hold or retry delay for the old destination does not apply to the new one.
pub(crate) fn machine_changed(id: TicketId) {
    GATES.lock().expect("gates").remove(&id);
    scheduler::started(id);
    scheduler::wake();
}

/// Where the work starts, and the name the ticket gives that.
struct Origin {
    name: String,
    commit: String,
    /// Not where an earlier worker of the ticket left off.
    fresh: bool,
}

/// The commit the ticket's worktree is made from, the same as for a ticket that
/// runs here. What it depends on is in it already.
async fn start_of(state: &AppState, ticket: &Ticket, repo: &std::path::Path) -> Result<Origin> {
    // A worktree of its own even for a ticket that needs none here: the other
    // machine always gives it one, and what it committed has to go somewhere.
    let mut isolated = ticket.clone();
    isolated.isolated = true;
    let prepared = ticket_git::prepare(state, &isolated).await?;
    if let Some((name, commit)) = prepared.and_then(|prepared| prepared.base) {
        return Ok(Origin {
            name,
            commit,
            fresh: true,
        });
    }
    let name = git_branches(repo).await?.current.ok_or_else(|| {
        ApiError::bad("This checkout is on no branch. Name the branch the task starts from.")
    })?;
    let commit = valid_rev(repo, &format!("refs/heads/{name}")).await?;
    Ok(Origin {
        name,
        commit,
        fresh: true,
    })
}

/// Where the last worker of a restarted ticket left off: what it committed, as
/// far as it is here. `None` when its branch is gone.
async fn left_off(ticket: &Ticket, repo: &std::path::Path, before: &Before) -> Option<Origin> {
    let branch = before.branch()?;
    let commit = valid_rev(repo, &format!("refs/heads/{branch}"))
        .await
        .ok()?;
    let named = before
        .session
        .as_ref()
        .and_then(|session| session.checkout_base.clone())
        .or_else(|| ticket.base.clone());
    Some(Origin {
        name: named.unwrap_or_else(|| branch.to_owned()),
        commit,
        fresh: false,
    })
}

/// Whether the ticket's run may be going on although the ticket waits in the
/// queue. It is that run's again then: never two for one ticket.
async fn adopted(state: &AppState, ticket: &Ticket) -> Result<bool> {
    let id = ticket.id;
    let row = recover::current_of(state, ticket).await?;
    let Some(row) = row.filter(|row| {
        matches!(
            row.state,
            RemoteDispatchState::Starting | RemoteDispatchState::Running
        )
    }) else {
        return Ok(false);
    };
    let _change = CHANGES.lock().await;
    if let Some(mut current) = ticket_of(state, id).await?
        && current.stage == TicketStage::Queued
        && !recover::superseded(&row, &current)
    {
        current.stage = TicketStage::Running;
        current.session_id = Some(row.session_id);
        if current.deliverable == Deliverable::Code && current.review_base.is_none() {
            current.review_base = Some(row.base_commit.clone());
        }
        current.updated_at = Utc::now();
        db(state, move |store| store.update_ticket(&current)).await?;
    }
    Ok(true)
}

/// A stand-in made for an earlier try that never ran, which serves this one
/// too: same machine, same start, and its worktree is still there, or was not
/// made yet when Tendly ended.
async fn earlier(
    state: &AppState,
    ticket: &Ticket,
    machine: Uuid,
) -> Result<Option<(RemoteDispatch, Session)>> {
    let of = ticket.clone();
    let Some((row, session)) = db(state, move |store| {
        let Some(row) = recover::current(store, &of)? else {
            return Ok(None);
        };
        let session = store.get_session(row.session_id)?;
        Ok(session.map(|session| (row, session)))
    })
    .await?
    else {
        return Ok(None);
    };
    let unused = row.head.is_none() && row.cursor == 0;
    let there = match session.checkout_path.as_deref() {
        Some(path) => {
            std::path::Path::new(path).is_dir() && crate::worktree_cleanup::unclaimed(path).is_ok()
        }
        None => row.state == RemoteDispatchState::Placing && row.branch.is_empty(),
    };
    Ok((unused
        && there
        && session.archived_at.is_none()
        && row.machine_id == machine
        && row.base_name == ticket.base)
        .then_some((row, session)))
}

/// Older servers advertise ticket support on every OS. Their prepare
/// answer includes the absolute path of the workspace they chose. A Linux
/// path in WSL (including /mnt/c/...) has neither a drive nor a UNC root.
fn native_windows(found: &Value) -> bool {
    if let Some(platform) = found["platform"].as_str() {
        return platform == "windows";
    }
    found["workspace"]["path"].as_str().is_some_and(|path| {
        path.starts_with(r"\\") ||
        matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
    })
}

async fn send(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
    machine: Uuid,
) -> Result<Placed> {
    let Some(name) = state.peers.name_of(machine) else {
        return Ok(Placed::Changed);
    };
    let repo = crate::root(state, ticket.workspace_id).await?;
    if adopted(state, ticket).await? {
        return Ok(Placed::Out);
    }
    let before = recover::before(state, ticket).await?;
    if before.is_some()
        && let Some(why) = recover::stop_earlier(state, ticket, machine).await?
    {
        return Ok(Placed::Later {
            wait: Waiting::new("machine", why),
            machine: false,
        });
    }
    let left_off = match &before {
        Some(before) => left_off(ticket, &repo, before).await,
        None => None,
    };
    let origin = match left_off {
        Some(origin) => origin,
        None => match start_of(state, ticket, &repo).await {
            Ok(origin) => origin,
            Err(error) => {
                return Ok(Placed::Failed {
                    why: error.message,
                    base: true,
                });
            }
        },
    };
    // What it starts from may have moved on since the last try.
    let earlier = earlier(state, ticket, machine)
        .await?
        .filter(|(row, _)| row.base_commit == origin.commit);

    // What is there: the repository, the endpoint and a free place.
    let known = earlier
        .as_ref()
        .filter(|(row, _)| row.state == RemoteDispatchState::Placing)
        .and_then(|(row, _)| row.workspace["id"].as_str().map(str::to_owned));
    let mut asked = json!({
        "commit": origin.commit,
        "commits": ticket_bundle::reported_commits(&repo).await?,
        "provider": ticket.provider,
        "endpoint_id": ticket.endpoint_id,
        "model": ticket.model,
    });
    if let Some(workspace) = &known {
        asked["workspace"] = json!(workspace);
    }
    let mut found = post(state, machine, "prepare", &asked).await;
    if known.is_some()
        && matches!(&found, Err(Trouble::Refused(refused)) if refused.code == "no_repository")
    {
        // The one chosen before is gone; there may be another.
        asked
            .as_object_mut()
            .expect("an object")
            .remove("workspace");
        found = post(state, machine, "prepare", &asked).await;
    }
    let found = match found {
        Ok(found) => found,
        Err(Trouble::Refused(refused)) => return Ok(refused_start(&name, &refused).0),
        Err(trouble) => return Ok(unanswered(&name, trouble)),
    };
    if native_windows(&found) {
        return Ok(Placed::Held(crate::remote_runs::WINDOWS_PROBLEM.into()));
    }
    let have: Vec<String> = serde_json::from_value(found["have"].clone()).unwrap_or_default();
    let has_commit = found["has_commit"] == true;
    // Not by its name: only shared history shows that it is this repository.
    let shared = ticket_bundle::common_commits(&repo, &have)
        .await
        .unwrap_or_default();
    let workspace = &found["workspace"];
    let (Some(workspace_id), true) = (workspace["id"].as_str(), has_commit || !shared.is_empty())
    else {
        return Ok(Placed::Held(format!(
            "{name} has no workspace with this repository. Add the repository there as a workspace first; it is not cloned for you."
        )));
    };
    if found["endpoint"]["usable"] != true {
        let why = found["endpoint"]["message"]
            .as_str()
            .unwrap_or("no endpoint there can run it");
        return Ok(Placed::Later {
            wait: Waiting::new("machine_endpoint", format!("{name}: {why}")),
            machine: false,
        });
    }
    if found["slot"]["available"] != true {
        let why = found["slot"]["message"]
            .as_str()
            .unwrap_or("it has no place free");
        let reason = found["slot"]["reason"].as_str();
        return Ok(no_place(&name, reason, format!("{name}: {why}")));
    }

    let budget = found["max_task_bytes"]
        .as_u64()
        .unwrap_or(MAX_TASK_BYTES)
        .min(MAX_TASK_BYTES) as usize;
    let mut context = scheduler::task_context(state, requirement, ticket).await?;
    let mut continuation = String::new();
    if let Some(before) = &before {
        continuation =
            recover::continuation(state, ticket, before, &origin.commit, origin.fresh).await?;
        let directory = before
            .session
            .as_ref()
            .and_then(|session| session.checkout_path.clone())
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_dir());
        context.handoff =
            Some(crate::progress_notes::load_handoff(state, ticket.id, directory).await);
    }
    let task = scheduler::task_message_within(requirement, ticket, &context, &continuation, budget)
        .replace('\0', "?");
    if task.len() > budget {
        return Ok(Placed::Held(format!(
            "Its task is {} bytes with what goes along, and {name} takes at most {budget}. Shorten the task.",
            task.len()
        )));
    }
    let request = json!({
        "workspace_id": workspace_id,
        "commit": origin.commit,
        "title": one_line(&format!("{} · {}", ticket.key, ticket.title)),
        "task": task,
        "provider": ticket.provider,
        "endpoint_id": found["endpoint"]["id"],
        "model": ticket.model,
        "effort": ticket.effort,
    })
    .to_string();

    let (mut row, mut session) = match earlier {
        // Never started under this id, so it can be.
        Some((row, session)) if row.state == RemoteDispatchState::Placing => (row, session),
        earlier => {
            // The machine may have taken long to answer, and the ticket gone
            // elsewhere meanwhile: then there is no such run.
            let change = CHANGES.lock().await;
            if ticket_of(state, ticket.id).await?.as_ref() != Some(ticket) {
                return Ok(Placed::Changed);
            }
            let session = match earlier {
                Some((_, session)) => session,
                None => stand_in(state, requirement, ticket, &name).await?,
            };
            let now = Utc::now();
            let row = RemoteDispatch {
                run_id: Uuid::new_v4(),
                ticket_id: ticket.id,
                machine_id: machine,
                machine_name: name.clone(),
                session_id: session.id,
                workspace_id: ticket.workspace_id,
                branch: session.checkout_branch.clone().unwrap_or_default(),
                base_name: ticket.base.clone(),
                base_commit: origin.commit.clone(),
                state: RemoteDispatchState::Placing,
                workspace: Value::Null,
                other_workspaces: json!([]),
                request: None,
                status: None,
                view: Value::Null,
                answered_at: None,
                problem: None,
                lost: false,
                head: None,
                fetch_error: None,
                cursor: 0,
                notes_revision: 0,
                told: None,
                acknowledged_at: None,
                kept: Value::Null,
                created_at: now,
                updated_at: now,
            };
            // Before its worktree is made: whatever happens, the next try
            // finds both.
            save(state, &row).await?;
            drop(change);
            (row, session)
        }
    };
    let run = row.run_id;
    let _turn = turn(run).await;
    // Whoever follows the runs may have found it over meanwhile.
    if !db(state, move |store| store.remote_dispatch(run))
        .await?
        .is_some_and(|now| now.state == RemoteDispatchState::Placing)
    {
        return Ok(Placed::Changed);
    }
    // The code uploaded for a run belongs to one workspace.
    if row.workspace["id"].is_string() && row.workspace["id"] != workspace["id"] {
        row.state = RemoteDispatchState::Closing;
        save(state, &row).await?;
        return Ok(Placed::Failed {
            why: format!("The workspace chosen on {name} before is gone; another is used"),
            base: false,
        });
    }
    if session.checkout_path.is_none() {
        let checkout = TicketCheckout {
            ticket: Some(ticket.id),
            base: Some((origin.name.clone(), origin.commit.clone())),
            push_to: Vec::new(),
        };
        let made =
            crate::checkouts::isolate_child(state, session.id, None, None, Some(checkout)).await;
        session = match made {
            Ok(session) => session,
            Err(error) => {
                row.state = RemoteDispatchState::Closed;
                save(state, &row).await?;
                let id = session.id;
                db(state, move |store| store.delete_session(id)).await?;
                return Ok(Placed::Failed {
                    why: error.message,
                    base: true,
                });
            }
        };
    }
    row.branch = session.checkout_branch.clone().unwrap_or_default();
    row.machine_name = name.clone();
    row.workspace = workspace.clone();
    row.other_workspaces = found["other_workspaces"].clone();
    row.request = Some(request);
    save(state, &row).await?;

    // From here on the ticket is taken.
    if !take(state, ticket, &session, &origin).await? {
        return Ok(Placed::Changed);
    }
    let placed = async {
        if !has_commit
            && let Err(placed) = upload(state, &row, &repo, &have, workspace_id, &found).await?
        {
            requeue(state, ticket.id, session.id).await?;
            return Ok(placed);
        }
        start(state, &mut row).await
    }
    .await;
    if placed.is_err() {
        // Asked about under its id if it may have been started, and put back
        // in the queue if not (`follow::poll`).
        look_at(run);
    }
    placed
}

/// Send the commits that are missing there. Nothing is started by that.
async fn upload(
    state: &AppState,
    row: &RemoteDispatch,
    repo: &std::path::Path,
    have: &[String],
    workspace: &str,
    found: &Value,
) -> Result<std::result::Result<(), Placed>> {
    let limit = found["max_bundle_bytes"]
        .as_u64()
        .unwrap_or(MAX_BUNDLE_BYTES)
        .min(MAX_BUNDLE_BYTES);
    let bundle = match ticket_bundle::pack_for_peer(repo, &row.base_commit, have, limit).await {
        Ok(Outbound::NotNeeded) => return Ok(Ok(())),
        Ok(Outbound::Bundle(bundle)) => bundle,
        Err(error) => {
            return Ok(Err(Placed::Held(format!(
                "The code cannot be sent to {}: {error}",
                row.machine_name
            ))));
        }
    };
    let path = format!(
        "{}/bundle?workspace={workspace}&commit={}",
        row.run_id, row.base_commit
    );
    let sent = ask(
        state,
        row.machine_id,
        reqwest::Method::PUT,
        &path,
        Sent::File(bundle.path()),
    )
    .await;
    Ok(match sent {
        Ok(_) => Ok(()),
        Err(Trouble::Refused(refused)) => Err(refused_start(&row.machine_name, &refused).0),
        Err(trouble) => Err(unanswered(&row.machine_name, trouble)),
    })
}

/// Ask for the run to be started, with the request that is written down. Also
/// made again, word for word, when it is not known what came of it. The caller
/// has the run's turn, and the ticket is running.
pub(super) async fn start(state: &AppState, row: &mut RemoteDispatch) -> Result<Placed> {
    let request: Value = row
        .request
        .as_deref()
        .and_then(|request| serde_json::from_str(request).ok())
        .ok_or_else(|| ApiError::internal("a run without its request"))?;
    // It may have been sent before; then no answer still says nothing.
    let asked_before = row.state == RemoteDispatchState::Starting;
    if !asked_before {
        // Sending the code may have taken a while. Whoever ends the ticket
        // after this finds a run that was asked for, and it is ended there.
        let change = CHANGES.lock().await;
        let wanted = ticket_of(state, row.ticket_id).await?.filter(|ticket| {
            ticket.stage == TicketStage::Running
                && ticket.session_id == Some(row.session_id)
                && ticket.machine == Some(row.machine_id)
        });
        // Its tier may have risen meanwhile. It is held in the queue as one
        // that was never sent out, and the run waits under its id. What was
        // asked for once goes on whatever its tier becomes.
        if let Some(why) = wanted
            .as_ref()
            .and_then(crate::orchestrator::machine_refusal)
        {
            drop(change);
            requeue(state, row.ticket_id, row.session_id).await?;
            return Ok(Placed::Held(why));
        }
        if wanted.is_none() {
            row.state = RemoteDispatchState::Closing;
            save(state, row).await?;
            look_at(row.run_id);
            return Ok(Placed::Changed);
        }
        row.state = RemoteDispatchState::Starting;
        row.view["asked"] = json!(true);
        save(state, row).await?;
    }
    let path = format!("{}/start", row.run_id);
    let name = row.machine_name.clone();
    let (placed, burnt) = match post(state, row.machine_id, &path, &request).await {
        Ok(view) if view["status"] == "start_failed" => (
            Placed::Failed {
                why: format!(
                    "{name} could not start it: {}",
                    view["error"].as_str().unwrap_or("it did not say why")
                ),
                base: false,
            },
            true,
        ),
        Ok(view) => {
            follow::heard(row, view);
            row.state = RemoteDispatchState::Running;
            save(state, row).await?;
            tracing::info!(run = %row.run_id, machine = %row.machine_id, "started a ticket on another machine");
            return Ok(Placed::Out);
        }
        Err(Trouble::Away { why, sent }) if sent || asked_before => {
            // It may well be running there.
            row.problem = Some(why);
            save(state, row).await?;
            return Ok(Placed::Unsure { away: true });
        }
        // Paired anew since: the run may be there, under who this was then.
        Err(Trouble::Refused(refused))
            if asked_before && matches!(&*refused.code, "run_conflict" | "not_found") =>
        {
            row.problem = Some(refused.message);
            row.lost = true;
            save(state, row).await?;
            return Ok(Placed::Unsure { away: false });
        }
        // It says nothing of what an earlier request came to.
        Err(Trouble::Refused(refused)) if !never_started(&refused, asked_before) => {
            recover::note(state, row, Trouble::Refused(refused)).await;
            save(state, row).await?;
            return Ok(Placed::Unsure { away: false });
        }
        Err(trouble @ Trouble::Unpaired(_)) if asked_before => {
            recover::note(state, row, trouble).await;
            save(state, row).await?;
            return Ok(Placed::Unsure { away: false });
        }
        Err(Trouble::Refused(refused)) => refused_start(&name, &refused),
        Err(trouble) => (unanswered(&name, trouble), false),
    };
    // Certainly not started. An id that was used up is not used again.
    row.state = if burnt {
        RemoteDispatchState::Closing
    } else {
        RemoteDispatchState::Placing
    };
    row.problem = None;
    // Nothing of it is there.
    row.view = Value::Null;
    row.status = None;
    save(state, row).await?;
    requeue(state, row.ticket_id, row.session_id).await?;
    Ok(placed)
}

/// Whether a refusal shows that the run was not started. Of a first request
/// any does that the machine did not fail over. When an earlier one may have
/// arrived, only those do that are given after the run was looked for and not
/// found (`remote_runs::begin`): not that this machine may not ask any more.
fn never_started(refused: &Refused, asked_before: bool) -> bool {
    if !asked_before {
        return refused.status.is_client_error() && refused.status != StatusCode::REQUEST_TIMEOUT;
    }
    matches!(
        refused.code.as_str(),
        "busy"
            | "endpoint_unavailable"
            | "cancelled"
            | "acknowledged"
            | "missing_commits"
            | "no_repository"
            | "bad_bundle"
            | "unsupported_code"
    )
}

/// There is no place for the ticket there. What only its endpoint is short of
/// leaves the machine to other tickets.
fn no_place(name: &str, reason: Option<&str>, text: String) -> Placed {
    let wait = match reason {
        Some("quota_reserve") => {
            let mut wait = Waiting::new("quota_reserve", text);
            wait.endpoint = Some(name.to_owned());
            wait
        }
        _ => Waiting::new("machine_slots", text),
    };
    Placed::Later {
        wait,
        machine: !matches!(reason, Some("endpoint_limit" | "quota_reserve")),
    }
}

/// What a refusal to start means for the ticket, and whether the run id is
/// used up.
fn refused_start(name: &str, refused: &Refused) -> (Placed, bool) {
    let message = refused.message.trim_end_matches('.');
    let text = format!("{name}: {message}");
    match refused.code.as_str() {
        "busy" => (no_place(name, refused.reason.as_deref(), text), false),
        "endpoint_unavailable" => (
            Placed::Later {
                wait: Waiting::new("machine_endpoint", text),
                machine: false,
            },
            false,
        ),
        "unsupported_platform" => (Placed::Held(refused.message.clone()), false),
        "no_repository" | "unsupported_code" | "too_large" => (Placed::Held(text), false),
        code => (
            Placed::Failed {
                why: text,
                base: false,
            },
            matches!(
                code,
                "run_conflict" | "cancelled" | "acknowledged" | "not_found"
            ),
        ),
    }
}

fn unanswered(name: &str, trouble: Trouble) -> Placed {
    match trouble {
        Trouble::Away { why, .. } => Placed::Later {
            wait: Waiting::new("machine_away", format!("{name} cannot be reached: {why}")),
            machine: true,
        },
        Trouble::Unpaired(why) => Placed::Held(format!(
            "{name}: {why}. Pair the two machines again, or change the ticket's machine."
        )),
        Trouble::Refused(refused) => refused_start(name, &refused).0,
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TITLE_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Take the ticket from the queue for the session that stands in for its
/// worker, if it is still what was looked at and its requirement may run one
/// more. One that was restarted gets its new worker in the same step: until
/// then it is queued with the one before, which no longer counts.
async fn take(
    state: &AppState,
    before: &Ticket,
    session: &Session,
    origin: &Origin,
) -> Result<bool> {
    let replaced = replaced(state, before, session.id).await?;
    let limits: Settings = scheduler::settings(state);
    let _admission = state.slots.admission().await;
    let pool = Pool::load(state).await?;
    if pool.room_elsewhere(&limits, before.requirement_id).is_err() {
        return Ok(false);
    }
    let _change = CHANGES.lock().await;
    let Some(mut ticket) = ticket_of(state, before.id).await? else {
        return Ok(false);
    };
    let dependencies = ticket.depends_on.clone();
    if ticket != *before
        || scheduler::dispatch_paused(state)
        || !db(state, move |store| {
            store.dependencies_delivered(&dependencies)
        })
        .await?
    {
        return Ok(false);
    }
    ticket.stage = TicketStage::Running;
    ticket.updated_at = Utc::now();
    ticket.session_id = Some(session.id);
    if ticket.deliverable == Deliverable::Code && (origin.fresh || ticket.review_base.is_none()) {
        ticket.review_base = Some(origin.commit.clone());
    }
    ticket.restarts.extend(replaced);
    db(state, move |store| store.update_ticket(&ticket)).await?;
    Ok(true)
}

/// The entry for a restarted ticket's new worker. `None` for a ticket that was
/// not restarted, and for a stand-in it had already, which was put back.
async fn replaced(
    state: &AppState,
    ticket: &Ticket,
    session: SessionId,
) -> Result<Option<Restart>> {
    let last = ticket.restarts.last().map(|restart| restart.to_session_id);
    let Some(from) = ticket
        .session_id
        .or_else(|| last.filter(|last| *last != session))
    else {
        return Ok(None);
    };
    let (record, run) = db(state, move |store| {
        Ok((
            store.get_session(from)?,
            store.remote_dispatch_of_session(from)?,
        ))
    })
    .await?;
    let there = run
        .as_ref()
        .and_then(|run| run.request.as_deref())
        .and_then(|request| serde_json::from_str::<Value>(request).ok())
        .and_then(|request| request["endpoint_id"].as_str()?.parse().ok());
    Ok(Some(Restart {
        from_session_id: Some(from),
        from_provider: record
            .as_ref()
            .map_or(ticket.provider, |record| record.provider),
        from_endpoint_id: record
            .and_then(|record| record.endpoint_profile_id)
            .or(there),
        to_session_id: session,
        to_provider: ticket.provider,
        to_endpoint_id: ticket.endpoint_id,
        // It waited in the queue, as one that is restarted here may.
        by: "scheduler".into(),
        reason: recover::why_stopped(state, from).await?,
        at: Utc::now(),
    }))
}

/// A session that stands in for the worker. It gets its worktree, which the
/// result will go to, once its run is written down.
async fn stand_in(
    state: &AppState,
    requirement: &Requirement,
    ticket: &Ticket,
    machine: &str,
) -> Result<Session> {
    let (workspace, provider) = (ticket.workspace_id, ticket.provider);
    let (model, effort) = (ticket.model.clone(), ticket.effort.clone());
    let title = format!("{} · {} @ {machine}", ticket.key, ticket.title);
    let brain = requirement.brain_session_id;
    db(state, move |store| {
        let session = store.create_session_with_configuration(
            workspace,
            provider,
            &title,
            None,
            model,
            effort,
            Default::default(),
            false,
        )?;
        store.set_interaction_mode(session.id, InteractionMode::Structured)?;
        store.set_session_role(session.id, Some(AgentRole::Worker))?;
        store.set_agent_parent(session.id, brain)?;
        Ok(session)
    })
    .await
}
