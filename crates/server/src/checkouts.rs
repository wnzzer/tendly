//! Which checkout of its repository a session works in.
//!
//! A branch belongs to a checkout, and every session in one directory shares
//! it. A session that needs a branch of its own runs in a git worktree of the
//! same repository instead, recorded on the session; `None` is the workspace
//! directory itself. Worktrees stay part of their workspace -- they are not
//! workspaces of their own -- so switching is a property of one session and
//! never moves the others.
//!
//! An isolated task is the one way to be sure of a directory of one's own:
//! Tendly names a new branch, makes a new worktree for it from a base branch,
//! prepares it (`worktree_setup.rs`) and records the base on the session, so
//! the work can be measured against it and merged back (`tasks.rs`). Moving a
//! session onto a branch by hand may land it beside others; this never does.
use crate::{ApiError, AppState, Result, db, directories, root, session_record, workspace_io};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf};
use tendly_domain::{Session, SessionId, WorkspaceId};

/// A checkout, chosen by branch or by an existing worktree's directory.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckoutChoice {
    /// A branch: its existing worktree, the workspace itself if it is checked
    /// out there, or a new worktree (creating the branch when `create`).
    /// With `isolated`, the new branch's name; absent names one for the session.
    pub branch: Option<String>,
    #[serde(default)]
    pub create: bool,
    /// An existing worktree of this repository.
    pub path: Option<String>,
    /// A new worktree on a branch checked out nowhere else, for this session
    /// alone: an isolated task.
    #[serde(default)]
    pub isolated: bool,
    /// With `isolated`: the local branch the task starts from and goes back
    /// to. Absent is the branch the session is on now.
    pub base: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Checkout {
    /// None for the workspace directory itself.
    pub path: Option<String>,
    pub branch: Option<String>,
    /// Whether this resolution made the worktree, so it is new and unprepared.
    #[serde(skip)]
    pub made: bool,
}

/// Where a new worktree for `branch` would go is bounded exactly as where a
/// new workspace may: this decides what the server can write to.
fn may_make(state: &AppState, listed: &workspace_io::GitBranches, branch: &str) -> Result<PathBuf> {
    let main = listed
        .worktrees
        .iter()
        .find(|w| w.main)
        .ok_or_else(|| ApiError::bad("Not a Git repository"))?;
    let planned = workspace_io::worktree_path(std::path::Path::new(&main.path), branch)?;
    let parent = planned.parent().and_then(|p| p.parent()).map(PathBuf::from);
    if !parent.is_some_and(|p| directories::within_roots(&state.roots.workspace(), &p)) {
        return Err(ApiError::bad(
            "The worktree would sit outside the folders Tendly may use. Add its folder in Settings → Preferences → Available folders, on the machine Tendly runs on.",
        ));
    }
    Ok(planned)
}

/// A worktree directory as the session records it: canonical, inside the
/// roots, and `None` when it is the workspace directory after all.
async fn recorded(
    state: &AppState,
    repo: &std::path::Path,
    path: PathBuf,
) -> Result<Option<String>> {
    let canonical = crate::paths::canonicalize_async(&path)
        .await
        .map_err(|_| ApiError::conflict("Worktree directory is unavailable"))?;
    if canonical == repo
        || dunce::canonicalize(&canonical).is_ok_and(|p| p == repo)
        || canonical.to_string_lossy() == repo.to_string_lossy()
    {
        return Ok(None);
    }
    if !directories::within_roots(&state.roots.workspace(), &canonical) {
        return Err(ApiError::bad(
            "That worktree is outside the folders Tendly may use. Add its folder in Settings → Preferences → Available folders, on the machine Tendly runs on.",
        ));
    }
    Ok(Some(canonical.to_string_lossy().into_owned()))
}

/// Resolve a choice to a checkout, making the worktree when there is none.
/// Neither branch nor path means the workspace directory.
pub async fn resolve(
    state: &AppState,
    workspace_id: WorkspaceId,
    choice: CheckoutChoice,
) -> Result<Checkout> {
    if choice.isolated || choice.base.is_some() {
        return Err(ApiError::bad(
            "An isolated worktree is made for a session; choose it there",
        ));
    }
    let repo = root(state, workspace_id).await?;
    let listed = workspace_io::git_branches(&repo).await?;
    let mut made = false;
    let (path, branch) = match (choice.path, choice.branch.map(|b| b.trim().to_owned())) {
        (None, None) => {
            return Ok(Checkout {
                path: None,
                branch: listed.current,
                made,
            });
        }
        (Some(path), None) => {
            let found = listed
                .worktrees
                .iter()
                .find(|w| w.path == path)
                .ok_or_else(|| ApiError::bad("Not a worktree of this workspace's repository"))?;
            (PathBuf::from(&found.path), found.branch.clone())
        }
        (None, Some(branch)) => {
            if listed.current.as_deref() == Some(branch.as_str()) {
                return Ok(Checkout {
                    path: None,
                    branch: Some(branch),
                    made,
                });
            }
            if let Some(found) = listed
                .worktrees
                .iter()
                .find(|w| w.branch.as_deref() == Some(branch.as_str()))
            {
                (PathBuf::from(&found.path), Some(branch))
            } else {
                may_make(state, &listed, &branch)?;
                let create = choice.create && !listed.branches.contains(&branch);
                made = true;
                (
                    workspace_io::git_worktree_add(&repo, &branch, create).await?,
                    Some(branch),
                )
            }
        }
        _ => return Err(ApiError::bad("Name a branch or a worktree, not both")),
    };
    crate::worktree_cleanup::unclaimed(&path.to_string_lossy())?;
    Ok(Checkout {
        path: recorded(state, &repo, path).await?,
        branch,
        made,
    })
}

/// Where `branch` is checked out now, if anywhere: a worktree's directory, or
/// the workspace directory's.
fn checked_out_at(listed: &workspace_io::GitBranches, branch: &str) -> Option<String> {
    listed
        .worktrees
        .iter()
        .find(|w| w.branch.as_deref() == Some(branch))
        .map(|w| w.path.clone())
}

/// The branch an isolated task gets when it is not given one: `tendly/` and
/// the session's title, as far as that spells something in a branch name,
/// else a piece of its id; numbered on until neither the branch nor its
/// worktree directory exists yet.
///
/// `remembered` are the directories sessions are bound to: one whose worktree
/// was cleaned up must not find another task's there when it is reopened.
fn task_branch(
    listed: &workspace_io::GitBranches,
    remembered: &[String],
    title: &str,
    id: SessionId,
) -> Result<String> {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let stem = if slug.len() >= 3 {
        format!("tendly/{slug}")
    } else {
        format!("tendly/task-{}", &id.simple().to_string()[..8])
    };
    let main = listed
        .worktrees
        .iter()
        .find(|w| w.main)
        .map(|w| PathBuf::from(&w.path));
    let free = |name: &str| {
        !listed.branches.iter().any(|b| b == name)
            && main.as_ref().is_none_or(|main| {
                workspace_io::worktree_path(main, name).is_ok_and(|path| {
                    !path.exists() && !remembered.iter().any(|p| path == std::path::Path::new(p))
                })
            })
    };
    if free(&stem) {
        return Ok(stem);
    }
    (2..100)
        .map(|n| format!("{stem}-{n}"))
        .find(|name| free(name))
        .ok_or_else(|| ApiError::conflict("Name the branch for this task"))
}

/// Git policy for a new ticket worktree, with its starting ref and resolved commit.
pub(crate) struct TicketCheckout {
    /// Absent for a ticket another machine keeps (`remote_runs`), which has
    /// its own record of the worktree.
    pub(crate) ticket: Option<tendly_domain::TicketId>,
    pub(crate) base: Option<(String, String)>,
    pub(crate) push_to: Vec<String>,
}

pub(crate) struct Isolated {
    pub(crate) checkout: Checkout,
    pub(crate) base: String,
    /// The branch did not exist before.
    created: bool,
}

async fn isolate(
    state: &AppState,
    session: &Session,
    branch: Option<String>,
    base: Option<String>,
    ticket: Option<TicketCheckout>,
) -> Result<Isolated> {
    let repo = root(state, session.workspace_id).await?;
    let listed = workspace_io::git_branches(&repo).await?;
    let ticket_id = ticket.as_ref().and_then(|ticket| ticket.ticket);
    let explicit = ticket.as_ref().and_then(|ticket| ticket.base.as_ref());
    let base = if let Some((name, _)) = explicit {
        name.clone()
    } else {
        match base.map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()) {
            Some(base) => base,
            None => if session.checkout_path.is_some() {
                session.checkout_branch.clone()
            } else {
                listed.current.clone()
            }
            .ok_or_else(|| {
                ApiError::bad(
                    "This checkout is on no branch. Name the branch the task starts from.",
                )
            })?,
        }
    };
    if explicit.is_none() && !listed.branches.contains(&base) {
        return Err(ApiError::bad(format!("{base} is not a local branch")));
    }
    let branch = match branch
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty())
    {
        Some(branch) => {
            if let Some(holder) = checked_out_at(&listed, &branch) {
                return Err(ApiError::conflict(format!(
                    "{branch} is already checked out in {holder}. An isolated task needs a branch checked out nowhere else."
                )));
            }
            branch
        }
        None => {
            let remembered: Vec<String> = db(state, |s| s.list_sessions(None))
                .await?
                .into_iter()
                .filter_map(|session| session.checkout_path)
                .collect();
            task_branch(&listed, &remembered, &session.title, session.id)?
        }
    };
    may_make(state, &listed, &branch)?;
    let created = !listed.branches.contains(&branch);
    let path = if let Some((_, commit)) = explicit {
        workspace_io::git_worktree_add_at(&repo, &branch, commit).await?
    } else if created {
        workspace_io::git_worktree_add_from(&repo, &branch, &base).await?
    } else {
        workspace_io::git_worktree_add(&repo, &branch, false).await?
    };
    let path = recorded(state, &repo, path).await?;
    let made = Isolated {
        checkout: Checkout {
            path,
            branch: Some(branch),
            made: true,
        },
        base,
        created,
    };
    if let Some(ticket) = ticket
        && let Some(path) = &made.checkout.path
        && let Err(error) =
            crate::ticket_git::install_push_policy(std::path::Path::new(path), &ticket.push_to)
                .await
    {
        unmake(&repo, &made).await;
        return Err(error);
    }
    if let Some(ticket) = ticket_id {
        crate::worktree_cleanup::record(state, session.workspace_id, ticket, &made).await;
    }
    Ok(made)
}

/// Undo an isolated worktree a session could not be moved into after all:
/// the worktree goes, and the branch too when it was made just now.
async fn unmake(repo: &std::path::Path, made: &Isolated) {
    let Some(path) = &made.checkout.path else {
        return;
    };
    if let Err(error) = workspace_io::git_worktree_remove(repo, path, true).await {
        tracing::warn!(%error, worktree = %path, "Worktree rollback did not remove the directory");
        return;
    }
    if made.created
        && let Some(branch) = &made.checkout.branch
    {
        let _ = workspace_io::git_branch_delete(repo, branch, true).await;
    }
}

/// Bring the branch each session in this workspace shows back in line with
/// what its worktree has checked out. The path is what binds a session; the
/// branch is a label recorded when it was chosen, and a branch renamed or
/// switched inside the worktree afterwards would otherwise leave it stale.
pub async fn refresh_labels(
    state: &AppState,
    workspace_id: WorkspaceId,
    listed: &workspace_io::GitBranches,
) {
    let actual: Vec<(String, Option<String>)> = listed
        .worktrees
        .iter()
        .map(|w| (w.path.clone(), w.branch.clone()))
        .collect();
    let _ = db(state, move |s| {
        for session in s.list_sessions(Some(workspace_id))? {
            let Some(path) = session.checkout_path.as_deref() else {
                continue;
            };
            if let Some((_, branch)) = actual.iter().find(|(p, _)| p == path)
                && branch.as_deref() != session.checkout_branch.as_deref()
            {
                s.set_session_checkout_branch(session.id, branch.as_deref())?;
            }
        }
        Ok(())
    })
    .await;
}

/// The directory a session's client starts in.
///
/// A recorded checkout is used only while it is still a worktree of the
/// workspace's repository: a worktree removed or re-pointed outside Tendly
/// fails the start with a reason instead of silently running somewhere else.
pub async fn session_cwd(state: &AppState, session: &Session) -> Result<PathBuf> {
    let repo = root(state, session.workspace_id).await?;
    let Some(path) = session.checkout_path.as_deref() else {
        return Ok(repo);
    };
    if crate::worktree_setup::preparing(state, path) {
        return Err(ApiError::conflict(
            "This session's worktree is still being prepared. It starts when that is done.",
        ));
    }
    crate::worktree_cleanup::unclaimed(path)?;
    let listed = workspace_io::git_branches(&repo).await.ok();
    let valid = listed.is_some_and(|l| l.worktrees.iter().any(|w| w.path == path));
    let canonical = crate::paths::canonicalize_async(path)
        .await
        .ok()
        .filter(|p| p.is_dir());
    match canonical {
        Some(dir) if valid && directories::within_roots(&state.roots.workspace(), &dir) => Ok(dir),
        _ => Err(ApiError::conflict(format!(
            "This session's worktree {path} is no longer available. Choose another branch for it."
        ))),
    }
}

/// The directory a ticket's work is judged in: its worker's. A worker on another
/// machine has none here but the worktree its commits are brought to, whatever
/// the ticket delivers. Without that nothing can be judged; the workspace
/// directory does not have the work.
pub(crate) async fn work_cwd(
    state: &AppState,
    ticket: &tendly_domain::Ticket,
    worker: &Session,
) -> Result<PathBuf> {
    if ticket.machine.is_some()
        && ticket.stage != tendly_domain::TicketStage::Delivered
        && worker.checkout_path.is_none()
    {
        return Err(ApiError::conflict(
            "The worktree the other machine's work was brought to is gone, so the work cannot be checked here.",
        ));
    }
    session_cwd(state, worker).await
}

/// Move a session to another checkout. Stops it first if it is idle, as an
/// endpoint change does; a turn in progress or an open approval refuses.
async fn set_checkout(
    State(state): State<AppState>,
    Path(id): Path<SessionId>,
    Json(choice): Json<CheckoutChoice>,
) -> Result<Json<Session>> {
    move_checkout(&state, id, choice, None).await
}

async fn move_checkout(
    state: &AppState,
    id: SessionId,
    choice: CheckoutChoice,
    ticket: Option<TicketCheckout>,
) -> Result<Json<Session>> {
    let _guard = state.operations.lock().await;
    let session = session_record(state, id).await?;
    // Its result comes into the worktree it was given.
    if ticket.is_none() {
        crate::remote_dispatch::refuse_stand_in(state, id).await?;
    }
    // A terminal cannot change its directory while it runs, and ending it is
    // the user's decision, not a side effect of choosing a branch.
    if state
        .runtime
        .get(&id.to_string())
        .is_some_and(|r| r.running())
    {
        return Err(ApiError::conflict(
            "End the native terminal before moving it to another branch",
        ));
    }
    let (checkout, isolated) = if choice.isolated {
        // Stopped before anything is made, so a session that cannot move
        // leaves no worktree behind.
        crate::conversations::stop_if_idle(state, id).await?;
        let made = isolate(state, &session, choice.branch, choice.base, ticket).await?;
        (made.checkout.clone(), Some(made))
    } else {
        let checkout = resolve(state, session.workspace_id, choice).await?;
        if checkout.path == session.checkout_path && session.checkout_base.is_none() {
            return Ok(Json(session));
        }
        crate::conversations::stop_if_idle(state, id).await?;
        (checkout, None)
    };
    let base = isolated.as_ref().map(|made| made.base.clone());
    let label = checkout
        .branch
        .clone()
        .unwrap_or_else(|| "Detached HEAD".into());
    let (path, branch, recorded_base) = (checkout.path.clone(), checkout.branch.clone(), base);
    if !db(state, move |s| {
        s.set_session_checkout(
            id,
            path.as_deref(),
            branch.as_deref(),
            recorded_base.as_deref(),
            &label,
        )
    })
    .await?
    {
        if let Some(made) = &isolated {
            unmake(&root(state, session.workspace_id).await?, made).await;
        }
        return Err(ApiError::conflict(
            "The session must be idle or stopped before it moves",
        ));
    }
    crate::conversations::publish_snapshot(state, id).await;
    if checkout.made
        && let (Some(path), Some(branch)) = (&checkout.path, &checkout.branch)
    {
        let workspace = crate::workspace(state, session.workspace_id).await?;
        crate::worktree_setup::start(
            state,
            id,
            workspace.worktree_setup,
            PathBuf::from(workspace.root_path),
            PathBuf::from(path),
            branch.clone(),
        );
    }
    Ok(Json(session_record(state, id).await?))
}

/// For the agent tools: give a session that has not started an isolated
/// task's worktree, on `branch` or one named for it, started from the branch
/// its parent is on.
pub(crate) async fn isolate_child(
    state: &AppState,
    id: SessionId,
    branch: Option<String>,
    base: Option<String>,
    ticket: Option<TicketCheckout>,
) -> Result<Session> {
    let choice = CheckoutChoice {
        branch,
        isolated: true,
        base,
        ..CheckoutChoice::default()
    };
    move_checkout(state, id, choice, ticket)
        .await
        .map(|Json(session)| session)
}

/// A worktree for a branch, made or found, without moving any session.
async fn worktree(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(choice): Json<CheckoutChoice>,
) -> Result<Json<Checkout>> {
    let _guard = state.operations.lock().await;
    Ok(Json(resolve(&state, id, choice).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameInput {
    from: String,
    to: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteBranchInput {
    branch: String,
    #[serde(default)]
    force: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveWorktreeInput {
    path: String,
    #[serde(default)]
    force: bool,
    /// The listing's `confirm` for what the person was shown.
    #[serde(default)]
    confirm: Option<String>,
}

/// Refuse to take away by hand a branch that another machine's work goes to, or
/// comes from, until that is over. For one branch the person chose; many at once
/// ask [`kept_for_another`]. Call it with `operations` held.
pub(crate) async fn refuse_kept_branch(
    state: &AppState,
    repo: &std::path::Path,
    branch: &str,
) -> Result<()> {
    crate::remote_dispatch::refuse_kept_branch(state, repo, branch, true).await?;
    crate::remote_runs::refuse_kept_branch(state, repo, branch).await
}

/// The same for a worktree.
pub(crate) async fn refuse_kept_worktree(state: &AppState, path: &str) -> Result<()> {
    crate::remote_dispatch::refuse_kept_worktree(state, path, true).await?;
    crate::remote_runs::refuse_kept_worktree(state, path).await
}

/// Why neither a branch nor the worktree that goes with it may be cleaned up
/// along with others for now, if so. Any run elsewhere that is not over keeps
/// them, also of a ticket that was cancelled or went to another worker: work of
/// it may be only here, and nobody looked at this one branch. Call it with
/// `operations` held.
async fn kept_for_another(
    state: &AppState,
    repo: &std::path::Path,
    branch: &str,
    worktree: Option<&str>,
) -> Result<Option<String>> {
    let asked = async {
        crate::remote_dispatch::refuse_kept_branch(state, repo, branch, false).await?;
        crate::remote_runs::refuse_kept_branch(state, repo, branch).await?;
        if let Some(path) = worktree {
            crate::remote_dispatch::refuse_kept_worktree(state, path, false).await?;
            crate::remote_runs::refuse_kept_worktree(state, path).await?;
        }
        Ok::<(), ApiError>(())
    };
    match asked.await {
        Ok(()) => Ok(None),
        Err(error) if error.status == StatusCode::CONFLICT => Ok(Some(error.message)),
        Err(error) => Err(error),
    }
}

/// Rename a branch. Sessions in its worktree stay where they are and show
/// the new name, since what binds them is the directory.
async fn rename_branch(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(input): Json<RenameInput>,
) -> Result<Json<workspace_io::GitBranches>> {
    let _guard = state.operations.lock().await;
    let repo = root(&state, id).await?;
    refuse_kept_branch(&state, &repo, input.from.trim()).await?;
    workspace_io::git_branch_rename(&repo, input.from.trim(), input.to.trim()).await?;
    let listed = workspace_io::git_branches(&repo).await?;
    refresh_labels(&state, id, &listed).await;
    Ok(Json(listed))
}

async fn delete_branch(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(input): Json<DeleteBranchInput>,
) -> Result<Json<workspace_io::GitBranches>> {
    let _guard = state.operations.lock().await;
    let repo = root(&state, id).await?;
    refuse_kept_branch(&state, &repo, input.branch.trim()).await?;
    workspace_io::git_branch_delete(&repo, input.branch.trim(), input.force).await?;
    Ok(Json(workspace_io::git_branches(&repo).await?))
}

/// The sessions bound to a worktree, archived ones included.
async fn bound_to(state: &AppState, id: WorkspaceId, path: &str) -> Result<Vec<Session>> {
    let path = path.to_owned();
    Ok(db(state, move |s| s.list_sessions(Some(id)))
        .await?
        .into_iter()
        .filter(|session| session.checkout_path.as_deref() == Some(path.as_str()))
        .collect())
}

pub(crate) fn running(state: &AppState, sessions: &[Session]) -> usize {
    sessions
        .iter()
        .filter(|session| {
            state.chats.get(session.id).is_some_and(|r| r.running())
                || state
                    .runtime
                    .get(&session.id.to_string())
                    .is_some_and(|r| r.running())
        })
        .count()
}

/// Stopped sessions of a removed worktree go back to the workspace directory,
/// so none is left pointing at a directory that is gone. Which ones they are is
/// asked now: one may have been moved elsewhere since. Called with the path
/// still claimed, so nothing new is bound to it.
async fn send_home(
    state: &AppState,
    id: WorkspaceId,
    path: &str,
    listed: &workspace_io::GitBranches,
) -> Result<()> {
    let _guard = state.operations.lock().await;
    for session in bound_to(state, id, path).await? {
        let sid = session.id;
        let branch = listed.current.clone();
        let label = branch.clone().unwrap_or_else(|| "Detached HEAD".into());
        db(state, move |s| {
            s.set_session_checkout(sid, None, branch.as_deref(), None, &label)
        })
        .await?;
        crate::conversations::publish_snapshot(state, sid).await;
    }
    Ok(())
}

/// Keep a worktree for its deletion, unless a session runs in it. Taken under
/// the operations lock, as sessions start: none starts there afterwards.
async fn claim(
    state: &AppState,
    id: WorkspaceId,
    path: &str,
) -> Result<crate::worktree_cleanup::Claim> {
    let _guard = state.operations.lock().await;
    crate::worktree_cleanup::unclaimed(path)?;
    refuse_kept_worktree(state, path).await?;
    let bound = bound_to(state, id, path).await?;
    let running = running(state, &bound);
    if running > 0 {
        return Err(ApiError::conflict(format!(
            "{running} session(s) are running in this worktree. End them or move them to another branch first."
        )));
    }
    crate::worktree_cleanup::Claim::take(path)
}

/// Remove a worktree. A session running in it refuses the removal; stopped
/// ones bound to it move back to the workspace directory after it. Nothing
/// slow is done with the operations lock held.
async fn remove_worktree(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(input): Json<RemoveWorktreeInput>,
) -> Result<Json<workspace_io::GitBranches>> {
    // On its own task: a page that closes must not stop Git halfway.
    tokio::spawn(async move {
        let repo = root(&state, id).await?;
        let (path, confirm) = (input.path.as_str(), input.confirm.as_deref());
        let _claim = claim(&state, id, path).await?;
        crate::worktree_cleanup::nothing_inside(&state, &repo, path).await?;
        crate::worktree_cleanup::remove(&state, &repo, path, input.force, confirm).await?;
        let listed = workspace_io::git_branches(&repo).await?;
        send_home(&state, id, path, &listed).await?;
        Ok(Json(listed))
    })
    .await
    .map_err(ApiError::internal)?
}

/// The branches that could be cleaned up, each with why. Read when the
/// branch menu opens, apart from the branch list, since it runs a few Git
/// commands per branch.
async fn cleanup_candidates(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
) -> Result<Json<workspace_io::GitCleanup>> {
    let repo = root(&state, id).await?;
    let mut found = workspace_io::git_cleanup(&repo).await?;
    let mut kept = Vec::with_capacity(found.branches.len());
    for candidate in found.branches {
        let tree = candidate.worktree.as_deref();
        let held = {
            let _guard = state.operations.lock().await;
            kept_for_another(&state, &repo, &candidate.name, tree).await?
        };
        if held.is_none() && !just_moved_to(&state, id, &repo, &candidate.name, tree).await? {
            kept.push(candidate);
        }
    }
    found.branches = kept;
    Ok(Json(found))
}

/// A branch a session was just moved to: its worktree is that session's
/// checkout and nothing was committed there yet. It reads as merged, but it
/// is where the session's work is about to go, so it is not cleaned up.
async fn just_moved_to(
    state: &AppState,
    id: WorkspaceId,
    repo: &std::path::Path,
    branch: &str,
    worktree: Option<&str>,
) -> Result<bool> {
    let Some(path) = worktree else {
        return Ok(false);
    };
    Ok(!bound_to(state, id, path).await?.is_empty()
        && workspace_io::git_never_committed(repo, branch).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupInput {
    branches: Vec<String>,
    /// Absent from a page older than this: nothing with a worktree goes then.
    confirmed: Option<Confirmed>,
}

/// What the person was shown when they confirmed a clean-up.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmed {
    base: String,
    /// Every branch asked for: the worktree that goes with it, or null for none.
    worktrees: HashMap<String, Option<String>>,
}

/// The page asks again on this status alone; see `sweep` in `WorkspaceBranchMenu.vue`.
fn scope_changed() -> ApiError {
    ApiError {
        status: StatusCode::PRECONDITION_FAILED,
        message:
            "What would be deleted has changed, so nothing was deleted. Look again and confirm."
                .into(),
    }
}

#[derive(Serialize)]
struct CleanupResult {
    name: String,
    removed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Serialize)]
struct CleanupOutcome {
    results: Vec<CleanupResult>,
    branches: workspace_io::GitBranches,
}

/// Delete the worktree of a merged branch, if it holds nothing else.
async fn remove_merged(
    state: &AppState,
    id: WorkspaceId,
    repo: &std::path::Path,
    path: &str,
    branch: &str,
) -> Result<()> {
    if running(state, &bound_to(state, id, path).await?) > 0 {
        return Err(ApiError::conflict("A session is running in its worktree."));
    }
    let _claim = claim(state, id, path).await?;
    let confirm = crate::worktree_cleanup::holds_nothing(path, branch).await?;
    crate::worktree_cleanup::nothing_inside(state, repo, path).await?;
    crate::worktree_cleanup::remove(state, repo, path, false, Some(&confirm)).await?;
    let listed = workspace_io::git_branches(repo).await?;
    send_home(state, id, path, &listed).await
}

/// Delete branches whose work is already on the base branch, checked again
/// here rather than taken on the page's word. A worktree holding one goes
/// with it only when nothing runs there and nothing in it exists nowhere else,
/// files Git ignores included, since the page does not name them; a branch
/// whose upstream is merely gone is never deleted this way, since its work
/// was not found upstream.
///
/// What was confirmed is compared with what is there before anything goes, and
/// a difference refuses all of it. A worktree that is gone meanwhile is none:
/// less goes than was confirmed, and the branch is checked like any other.
/// Each branch's worktrees are looked up once more when its turn comes, so one
/// made in between is kept, and its branch with it.
async fn cleanup_branches(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    Json(input): Json<CleanupInput>,
) -> Result<Json<CleanupOutcome>> {
    let repo = root(&state, id).await?;
    // What each branch was at before it was found merged. No lock is held while
    // looking, so it is compared before anything of it goes.
    let before = workspace_io::git_branches(&repo).await?.local;
    let found = workspace_io::git_cleanup(&repo).await?;
    let mut names = input.branches;
    names.sort();
    names.dedup();
    let mut agreed = HashMap::new();
    if let Some(confirmed) = input.confirmed {
        agreed = confirmed.worktrees;
        if names.iter().any(|name| !agreed.contains_key(name)) {
            return Err(ApiError::bad(
                "Each branch needs the worktree it was confirmed with, or null.",
            ));
        }
        let trees = workspace_io::git_worktrees(&repo).await?;
        // One worktree to a branch, as the list showed it; Git can be forced
        // to more, and those are kept below.
        let held: HashMap<_, _> = trees
            .iter()
            .filter_map(|tree| Some((tree.branch.as_ref()?, &tree.path)))
            .collect();
        let another = names.iter().any(|name| {
            let now = held.get(name).copied();
            now.is_some() && now != agreed[name].as_ref()
        });
        if another || found.base.as_deref() != Some(confirmed.base.as_str()) {
            return Err(scope_changed());
        }
    }
    crate::worktree_cleanup::reached("scope checked", &repo.to_string_lossy());
    let mut results = Vec::new();
    for name in names.into_iter().take(200) {
        let skip = |reason: &str| CleanupResult {
            name: name.clone(),
            removed: false,
            reason: Some(reason.to_owned()),
        };
        let Some(candidate) = found
            .branches
            .iter()
            .find(|candidate| candidate.name == name)
        else {
            results.push(skip("It is not merged into the base branch."));
            continue;
        };
        if candidate.reason == "gone" {
            results.push(skip("Its work was not found on the base branch."));
            continue;
        }
        let agreed = agreed.get(&name).and_then(Option::as_deref);
        let mut trees = match workspace_io::git_worktrees(&repo).await {
            Ok(trees) => trees,
            // Others may be gone already, so it is said of this one alone.
            Err(error) => {
                results.push(skip(&error.message));
                continue;
            }
        };
        trees.retain(|tree| tree.branch.as_ref() == Some(&name));
        if trees.iter().any(|tree| Some(tree.path.as_str()) != agreed) {
            results.push(skip(
                "It has a worktree you did not confirm, so both were kept. Refresh and check again.",
            ));
            continue;
        }
        let tree = agreed.filter(|_| !trees.is_empty());
        let held = {
            let _guard = state.operations.lock().await;
            kept_for_another(&state, &repo, &name, tree).await?
        };
        if let Some(why) = held {
            results.push(skip(&why));
            continue;
        }
        if just_moved_to(&state, id, &repo, &name, tree).await? {
            results.push(skip(
                "A session was just moved to it; nothing is committed there yet.",
            ));
            continue;
        }
        let now = workspace_io::valid_rev(&repo, &format!("refs/heads/{name}")).await;
        let Some(tip) = before
            .iter()
            .find(|one| one.name == name)
            .map(|one| one.hash.as_str())
            .filter(|tip| now.is_ok_and(|now| now == *tip))
        else {
            results.push(skip("It has new commits."));
            continue;
        };
        if let Some(path) = tree
            && let Err(error) = remove_merged(&state, id, &repo, path, &name).await
        {
            results.push(skip(&error.message));
            continue;
        }
        // By force, since Git does not count a squash as merged, but only at the
        // commit found merged. The lock keeps a session from being moved onto
        // the branch between the look at the worktrees and the deletion.
        let deleted = {
            let _guard = state.operations.lock().await;
            match kept_for_another(&state, &repo, &name, None).await {
                Ok(None) => workspace_io::git_branch_delete_at(&repo, &name, tip)
                    .await
                    .map_err(ApiError::from),
                Ok(Some(why)) => Err(ApiError::conflict(why)),
                Err(error) => Err(error),
            }
        };
        match deleted {
            Ok(()) => results.push(CleanupResult {
                name,
                removed: true,
                reason: None,
            }),
            Err(error) => results.push(skip(&error.message)),
        }
    }
    let listed = workspace_io::git_branches(&repo).await?;
    Ok(Json(CleanupOutcome {
        results,
        branches: listed,
    }))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/sessions/{id}/checkout", post(set_checkout))
        .route("/api/workspaces/{id}/git/worktrees", post(worktree))
        .route(
            "/api/workspaces/{id}/git/worktrees/remove",
            post(remove_worktree),
        )
        .route(
            "/api/workspaces/{id}/git/branches/rename",
            post(rename_branch),
        )
        .route(
            "/api/workspaces/{id}/git/branches/delete",
            post(delete_branch),
        )
        .route(
            "/api/workspaces/{id}/git/branches/cleanup",
            axum::routing::get(cleanup_candidates).post(cleanup_branches),
        )
}
