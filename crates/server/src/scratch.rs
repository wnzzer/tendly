//! A reviewer's scratch directory: where it keeps temporary exports, build
//! output and test artifacts, so nothing it makes lands in the worker's
//! checkout (where an untracked file would void its verdict). One per
//! session, under this Tendly's own state directory; cleared when Tendly
//! starts, and a session's own when Tendly stops it for being idle.

use crate::{AppState, Result};
use std::path::PathBuf;
use tendly_domain::SessionId;

pub const SCRATCH_ENV: &str = "TENDLY_SCRATCH_DIR";
pub const SCRATCH_INSTRUCTION: &str = "Keep temporary exports, build output, and test artifacts inside the directory in TENDLY_SCRATCH_DIR. Tendly removes this disposable directory after your work.";

fn base(state: &AppState) -> PathBuf {
    state.state_dir.join("scratch")
}

fn path(state: &AppState, session: SessionId) -> PathBuf {
    base(state).join(session.to_string())
}

/// The scratch directory of a session that reviews a ticket's work, made if
/// it is missing; none for a session that works for no ticket.
pub fn for_session(state: &AppState, session: SessionId) -> Result<Option<PathBuf>> {
    if state
        .store
        .agent_parent(session)
        .map_err(crate::ApiError::internal)?
        .is_none()
    {
        return Ok(None);
    }
    let base = crate::providers::private_dir(&base(state))?;
    let path = base.join(session.to_string());
    crate::workspace_io::reject_symlink(&path)?;
    crate::providers::private_dir(&path)?;
    Ok(Some(path))
}

/// Forget one session's scratch directory.
pub fn remove(state: &AppState, session: SessionId) {
    let path = path(state, session);
    if path.is_dir()
        && let Err(error) = std::fs::remove_dir_all(&path)
    {
        tracing::warn!(%session, "could not remove a scratch directory: {error}");
    }
}

/// Every scratch directory goes when Tendly starts: no session of the last
/// run still writes to one.
pub fn clear(state: &AppState) {
    let base = base(state);
    if base.is_dir()
        && let Err(error) = std::fs::remove_dir_all(&base)
    {
        tracing::warn!("could not clear scratch directories: {error}");
    }
}
