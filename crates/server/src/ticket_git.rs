//! Git setup for isolated ticket worktrees.
use std::path::{Path, PathBuf};

use crate::{
    ApiError, Result,
    workspace_io::{COMMIT_TIMEOUT, git_error, git_text, run_git, valid_rev},
};

pub async fn prepare(
    state: &crate::AppState,
    ticket: &tendly_domain::Ticket,
) -> Result<Option<crate::checkouts::TicketCheckout>> {
    if !ticket.isolated {
        return Ok(None);
    }
    let base = if let Some(name) = &ticket.base {
        let repo = crate::root(state, ticket.workspace_id).await?;
        let commit = fetch_base(&repo, name).await?;
        // Where the remote has moved a tag, its name still means the old commit
        // here; the work is told from the base recorded, so that is the commit.
        let checkout_base = if valid_rev(&repo, name).await.ok().as_ref() == Some(&commit) {
            name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
        } else {
            commit.clone()
        };
        Some((checkout_base, commit))
    } else {
        None
    };
    Ok(Some(crate::checkouts::TicketCheckout {
        ticket: Some(ticket.id),
        base,
        push_to: ticket.push_to.clone(),
    }))
}

pub fn worker_policy(ticket: &tendly_domain::Ticket) -> String {
    let mut policy = ticket
        .base
        .as_ref()
        .map_or_else(String::new, |base| format!("Worktree base: {base}. "));
    let (tags, branches) = split_targets(&ticket.push_to);
    if ticket.push_to.is_empty() {
        policy.push_str("This ticket has no authorized push targets.");
    }
    if !branches.is_empty() {
        policy.push_str(&format!(
            "Authorized push targets on origin: {}. Push only fast-forward updates to these existing branches. Never force-push or delete a remote branch.",
            branches.join(", ")
        ));
    }
    if !tags.is_empty() {
        if !branches.is_empty() {
            policy.push(' ');
        }
        policy.push_str(&format!(
            "Authorized new tags on origin: {}. Create each one once; it must not already exist on origin. Never move, overwrite or delete a tag, and push no other tag.",
            tags.join(", ")
        ));
    }
    policy
}

/// Split a ticket's `push_to` into new tags (`refs/tags/<name>`) and branch
/// names, keeping the order.
fn split_targets(push_to: &[String]) -> (Vec<&str>, Vec<&str>) {
    push_to
        .iter()
        .map(String::as_str)
        .partition(|target| tendly_domain::push_tag(target).is_some())
}

/// A shell `case` that lets `remote_ref` through when it is one of `refs`,
/// and otherwise denies it with `deny_message`.
fn allow_only(refs: &[String], deny_message: &str) -> String {
    let allowed = refs
        .iter()
        .map(|name| shell_quote(name))
        .collect::<Vec<_>>()
        .join("|");
    if allowed.is_empty() {
        format!(r#"deny "{deny_message}""#)
    } else {
        format!(r#"case "$remote_ref" in {allowed}) ;; *) deny "{deny_message}";; esac"#)
    }
}

pub(crate) async fn fetch_base(repo: &Path, base: &str) -> Result<String> {
    // A full commit ID cannot move, so one the repository has needs no remote.
    // Only that resolves to itself: a branch, a tag (even by its object ID) or
    // a short ID does not, and is fetched first.
    if let Ok(commit) = valid_rev(repo, base).await
        && commit.eq_ignore_ascii_case(base)
    {
        return Ok(commit);
    }
    // Told to prune tags by its configuration, Git would delete those only here
    // and refuse to go on for one that moved.
    git(
        repo,
        &[
            "fetch",
            "--all",
            "--prune",
            "--no-prune-tags",
            "--no-recurse-submodules",
        ],
    )
    .await
    .map_err(|error| {
        ApiError::conflict(format!(
            "Could not fetch ticket base {base}: {}",
            error.message
        ))
    })?;
    let here = valid_rev(repo, base).await;
    let tag = tag_ref(base);
    // Only a base that means the tag here, or nothing yet, is looked up as one.
    let names_tag = match &here {
        Ok(commit) => valid_rev(repo, &tag).await.ok().as_ref() == Some(commit),
        Err(_) => true,
    };
    if names_tag && let Some(commit) = remote_tag(repo, &tag).await? {
        return Ok(commit);
    }
    here.map_err(|error| {
        ApiError::conflict(format!(
            "Ticket base {base} is unavailable after fetch: {}",
            error.message
        ))
    })
}

fn tag_ref(base: &str) -> String {
    if base.starts_with("refs/") {
        base.to_owned()
    } else {
        format!("refs/tags/{}", base.strip_prefix("tags/").unwrap_or(base))
    }
}

/// The commit a remote points `tag` at now, origin asked first; none when no
/// remote has it. A fetch leaves a tag that is here already where it was, so
/// this one goes to a ref of its own for as long as it takes to read it.
async fn remote_tag(repo: &Path, tag: &str) -> Result<Option<String>> {
    if !tag.starts_with("refs/tags/") {
        return Ok(None);
    }
    let failed = |error: ApiError| {
        ApiError::conflict(format!(
            "Could not fetch ticket base {tag}: {}",
            error.message
        ))
    };
    let remotes = git(repo, &["remote"]).await?;
    let mut remotes: Vec<&str> = remotes.lines().collect();
    remotes.sort_by_key(|remote| *remote != "origin");
    for remote in remotes {
        let listed = git(repo, &["ls-remote", "--tags", remote, tag])
            .await
            .map_err(failed)?;
        if !listed
            .lines()
            .any(|line| line.split('\t').nth(1) == Some(tag))
        {
            continue;
        }
        let own = format!("refs/tendly/base/{}", uuid::Uuid::new_v4());
        let fetched = git(
            repo,
            &[
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                remote,
                &format!("+{tag}:{own}"),
            ],
        )
        .await;
        let commit = valid_rev(repo, &own).await;
        let removed = git(repo, &["update-ref", "-d", &own]).await;
        fetched.map_err(failed)?;
        removed?;
        return Ok(Some(commit?));
    }
    Ok(None)
}

async fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let (stdout, stderr, ok) = run_git(
        repo,
        args.iter().map(|arg| (*arg).into()).collect(),
        COMMIT_TIMEOUT,
    )
    .await?;
    if !ok {
        return Err(ApiError::conflict(git_error(&stderr)));
    }
    Ok(String::from_utf8_lossy(&stdout).trim().into())
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

async fn write_hook(directory: &Path, name: &str, script: &str) -> Result<()> {
    let path = directory.join(name);
    tokio::fs::write(&path, script)
        .await
        .map_err(ApiError::internal)?;
    // Git for Windows runs the extensionless hook through its bundled sh.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .await
            .map_err(ApiError::internal)?;
    }
    Ok(())
}

pub async fn install_push_policy(worktree: &Path, push_to: &[String]) -> Result<()> {
    let admin = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]).await?);
    let hooks = admin.join("tendly-hooks");
    let original = PathBuf::from(
        git(
            worktree,
            &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
        )
        .await?,
    );
    tokio::fs::create_dir(&hooks)
        .await
        .map_err(ApiError::internal)?;
    // Preserve repository hooks, including pre-push, without changing the
    // shared hook path. Git executes these in the ticket worktree as usual.
    match tokio::fs::read_dir(&original).await {
        Ok(mut entries) => {
            while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                if !name.ends_with(".sample") && name != "pre-push" && entry.path().is_file() {
                    let path = shell_quote(&entry.path().to_string_lossy());
                    write_hook(
                        &hooks,
                        name,
                        &format!("#!/bin/sh\n[ ! -x {path} ] || exec {path} \"$@\"\n"),
                    )
                    .await?;
                }
            }
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) => {}
        Err(error) => return Err(ApiError::internal(error)),
    }

    let (tags, branches) = split_targets(push_to);
    let allow_branch = allow_only(
        &branches
            .iter()
            .map(|branch| format!("refs/heads/{branch}"))
            .collect::<Vec<_>>(),
        if push_to.is_empty() {
            "this ticket has no push targets ($remote_ref)"
        } else {
            "unauthorized branch $remote_ref"
        },
    );
    let allow_tag = allow_only(
        &tags.iter().map(|tag| (*tag).to_owned()).collect::<Vec<_>>(),
        if push_to.is_empty() {
            "this ticket has no push targets ($remote_ref)"
        } else {
            "unauthorized tag $remote_ref"
        },
    );
    let previous = shell_quote(&original.join("pre-push").to_string_lossy());
    write_hook(
        &hooks,
        "pre-push",
        &format!(
            r#"#!/bin/sh
reject() {{ echo "Tendly: push blocked by this ticket worktree's push protection: $*" >&2; exit 1; }}
deny() {{ reject "$1. To publish it, push from the main repository, or have the ticket authorize it in push_to (a branch name, or refs/tags/<name> to create one new tag)."; }}
[ "$1" = origin ] || reject "ticket pushes must use origin"
# Save the input for the repository's pre-push hook after checking every ref.
updates=$(cat) || reject "could not read push updates"
while IFS=' ' read -r local_ref local_oid remote_ref remote_oid; do
    [ -n "$local_ref" ] || continue
    case "$remote_ref" in
    refs/tags/*)
        {allow_tag}
        case "$local_oid" in *[!0]*) ;; *) reject "remote tag deletion is forbidden ($remote_ref)";; esac
        # Only a tag the remote does not have yet: never move or replace one.
        case "$remote_oid" in *[!0]*) reject "remote tag $remote_ref already exists; tags may only be created, never moved or deleted";; esac
        ;;
    *)
        {allow_branch}
        case "$local_oid" in *[!0]*) ;; *) reject "remote branch deletion is forbidden";; esac
        case "$remote_oid" in *[!0]*) ;; *) reject "remote branch creation is forbidden";; esac
        GIT_NO_REPLACE_OBJECTS=1 git merge-base --is-ancestor "$remote_oid" "$local_oid" ||
            reject "only fast-forward updates are allowed ($remote_ref)"
        ;;
    esac
done <<TENDLY_UPDATES
$updates
TENDLY_UPDATES
if [ -x {previous} ]; then
    if [ -n "$updates" ]; then
        printf '%s\n' "$updates" | {previous} "$@"
    else
        {previous} "$@" </dev/null
    fi
fi
"#
        ),
    )
    .await?;

    // Git requires this shared extension to recognize per-worktree config.
    // Never reinterpret a repository's shared core.worktree or core.bare.
    if git_text(
        worktree,
        &[
            "config",
            "--local",
            "--type=bool",
            "--get",
            "extensions.worktreeConfig",
        ],
    )
    .await?
    .as_deref()
        != Some("true")
    {
        if git_text(worktree, &["config", "--local", "--get", "core.worktree"])
            .await?
            .is_some()
            || git_text(
                worktree,
                &["config", "--local", "--type=bool", "--get", "core.bare"],
            )
            .await?
            .as_deref()
                == Some("true")
        {
            return Err(ApiError::conflict(
                "Enable Git worktreeConfig for this repository before starting isolated tickets",
            ));
        }
        git(
            worktree,
            &["config", "--local", "extensions.worktreeConfig", "true"],
        )
        .await?;
    }
    git(
        worktree,
        &[
            "config",
            "--worktree",
            "core.hooksPath",
            hooks
                .to_str()
                .ok_or_else(|| ApiError::bad("Invalid Git hooks path"))?,
        ],
    )
    .await?;
    Ok(())
}
