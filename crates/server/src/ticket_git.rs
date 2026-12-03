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
        let checkout_base = name.strip_prefix("refs/heads/").unwrap_or(name).to_owned();
        Some((checkout_base, commit))
    } else {
        None
    };
    Ok(Some(crate::checkouts::TicketCheckout {
        base,
        push_to: ticket.push_to.clone(),
    }))
}

pub fn worker_policy(ticket: &tendly_domain::Ticket) -> String {
    let mut policy = ticket
        .base
        .as_ref()
        .map_or_else(String::new, |base| format!("Worktree base: {base}. "));
    if ticket.push_to.is_empty() {
        policy.push_str("This ticket has no authorized push targets.");
    } else {
        policy.push_str(&format!(
            "Authorized push targets on origin: {}. Push only fast-forward updates to these existing branches. Never force-push or delete a remote branch.",
            ticket.push_to.join(", ")
        ));
    }
    policy
}

async fn fetch_base(repo: &Path, base: &str) -> Result<String> {
    git(
        repo,
        &["fetch", "--all", "--prune", "--no-recurse-submodules"],
    )
    .await
    .map_err(|error| {
        ApiError::conflict(format!(
            "Could not fetch ticket base {base}: {}",
            error.message
        ))
    })?;
    valid_rev(repo, base).await.map_err(|error| {
        ApiError::conflict(format!(
            "Ticket base {base} is unavailable after fetch: {}",
            error.message
        ))
    })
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

    let allowed = push_to
        .iter()
        .map(|branch| shell_quote(&format!("refs/heads/{branch}")))
        .collect::<Vec<_>>()
        .join("|");
    let allow = if allowed.is_empty() {
        r#"reject "this ticket has no push targets""#.to_owned()
    } else {
        format!(
            r#"case "$remote_ref" in {allowed}) ;; *) reject "unauthorized branch $remote_ref";; esac"#
        )
    };
    let previous = shell_quote(&original.join("pre-push").to_string_lossy());
    write_hook(
        &hooks,
        "pre-push",
        &format!(
            r#"#!/bin/sh
reject() {{ echo "Tendly: $*" >&2; exit 1; }}
[ "$1" = origin ] || reject "ticket pushes must use origin"
# Save the input for the repository's pre-push hook after checking every ref.
updates=$(cat) || reject "could not read push updates"
while IFS=' ' read -r local_ref local_oid remote_ref remote_oid; do
    [ -n "$local_ref" ] || continue
    {allow}
    case "$local_oid" in *[!0]*) ;; *) reject "remote branch deletion is forbidden";; esac
    case "$remote_oid" in *[!0]*) ;; *) reject "remote branch creation is forbidden";; esac
    GIT_NO_REPLACE_OBJECTS=1 git merge-base --is-ancestor "$remote_oid" "$local_oid" ||
        reject "only fast-forward updates are allowed ($remote_ref)"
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
