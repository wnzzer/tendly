//! The worktrees Tendly made for tickets, which it may clean up again.

use super::*;
use tendly_domain::TicketId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketWorktree {
    /// Also written into the worktree's own Git directory.
    pub id: Uuid,
    pub path: String,
    pub workspace_id: WorkspaceId,
    pub ticket_id: TicketId,
    pub branch: String,
    /// What the branch was started from and goes back to.
    pub base: String,
    /// The commit it was started at.
    pub base_commit: String,
    pub created_at: DateTime<Utc>,
}

fn worktree_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TicketWorktree> {
    Ok(TicketWorktree {
        id: parse_uuid(row.get(0)?)?,
        path: row.get(1)?,
        workspace_id: parse_uuid(row.get(2)?)?,
        ticket_id: parse_uuid(row.get(3)?)?,
        branch: row.get(4)?,
        base: row.get(5)?,
        base_commit: row.get(6)?,
        created_at: DateTime::parse_from_rfc3339(&row.get::<_, String>(7)?)
            .map(|time| time.with_timezone(&Utc))
            .map_err(conversion_error)?,
    })
}

impl Store {
    /// Record a worktree just made. An earlier one at the same path is gone.
    pub fn record_ticket_worktree(&self, made: &TicketWorktree) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "INSERT OR REPLACE INTO ticket_worktrees
             (id,path,workspace_id,ticket_id,branch,base,base_commit,created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                made.id.to_string(),
                made.path,
                made.workspace_id.to_string(),
                made.ticket_id.to_string(),
                made.branch,
                made.base,
                made.base_commit,
                made.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn ticket_worktrees(&self) -> Result<Vec<TicketWorktree>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT id,path,workspace_id,ticket_id,branch,base,base_commit,created_at
             FROM ticket_worktrees ORDER BY path",
        )?;
        statement.query_map([], worktree_row)?.collect()
    }

    pub fn forget_ticket_worktree(&self, id: Uuid) -> Result<()> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .execute("DELETE FROM ticket_worktrees WHERE id=?1", [id.to_string()])?;
        Ok(())
    }

    /// Whether a ticket not yet finished depends on this one, follows it up,
    /// or starts from its branch.
    pub fn ticket_needed(&self, id: TicketId, branch: &str) -> Result<bool> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .prepare(
                "SELECT 1 FROM tickets t
                 WHERE t.id<>?1 AND t.stage NOT IN ('delivered','cancelled') AND (
                   t.follow_up_to=?1
                   OR EXISTS (SELECT 1 FROM json_each(t.depends_on) d WHERE d.value=?1)
                   OR t.base IN (?2, 'refs/heads/'||?2, 'origin/'||?2, 'refs/remotes/origin/'||?2))",
            )?
            .exists(params![id.to_string(), branch])
    }
}
