use super::*;
use serde::{Deserialize, Serialize};
use tendly_domain::{WorkspaceBrief, WorkspaceId};

#[derive(Debug, Clone, Serialize)]
pub struct Brief {
    pub workspace_id: WorkspaceId,
    #[serde(flatten)]
    pub body: WorkspaceBrief,
    pub updated_at: String,
    pub updated_by: String,
}

/// One past version of a brief: the audit trail of who decided what.
#[derive(Debug, Clone, Serialize)]
pub struct BriefRevision {
    pub id: i64,
    pub workspace_id: WorkspaceId,
    #[serde(flatten)]
    pub body: WorkspaceBrief,
    pub actor: String,
    pub created_at: String,
}

/// Stored as a JSON list; anything unreadable reads as none.
fn paths(text: String) -> Vec<String> {
    serde_json::from_str(&text).unwrap_or_default()
}

fn paths_json(paths: &[String]) -> String {
    serde_json::to_string(paths).unwrap_or_else(|_| "[]".to_owned())
}

/// How many past versions Tendly keeps per workspace.
pub const REVISIONS_KEPT: usize = 20;

impl Store {
    pub fn brief(&self, workspace: WorkspaceId) -> Result<Option<Brief>> {
        let connection = self.connection.lock().expect("sqlite lock");
        connection
            .query_row(
                "SELECT directories, verify, constraints, pitfalls, updated_at, updated_by, sensitive_paths
                 FROM workspace_briefs WHERE workspace_id=?1",
                [workspace.to_string()],
                |row| {
                    Ok(Brief {
                        workspace_id: workspace,
                        body: WorkspaceBrief {
                            directories: row.get(0)?,
                            verify: row.get(1)?,
                            constraints: row.get(2)?,
                            pitfalls: row.get(3)?,
                            sensitive_paths: paths(row.get(6)?),
                        },
                        updated_at: row.get(4)?,
                        updated_by: row.get(5)?,
                    })
                },
            )
            .optional()
    }

    /// Write a brief and keep its previous versions for the audit trail.
    pub fn save_brief(
        &self,
        workspace: WorkspaceId,
        body: &WorkspaceBrief,
        actor: &str,
    ) -> Result<Brief> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO workspace_briefs
                (workspace_id, directories, verify, constraints, pitfalls, updated_at, updated_by, sensitive_paths)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(workspace_id) DO UPDATE SET
                directories=?2, verify=?3, constraints=?4, pitfalls=?5,
                updated_at=?6, updated_by=?7, sensitive_paths=?8",
            params![
                workspace.to_string(),
                body.directories,
                body.verify,
                body.constraints,
                body.pitfalls,
                now,
                actor,
                paths_json(&body.sensitive_paths),
            ],
        )?;
        tx.execute(
            "INSERT INTO workspace_brief_revisions
                (workspace_id, directories, verify, constraints, pitfalls, actor, created_at, sensitive_paths)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                workspace.to_string(),
                body.directories,
                body.verify,
                body.constraints,
                body.pitfalls,
                actor,
                now,
                paths_json(&body.sensitive_paths),
            ],
        )?;
        tx.execute(
            "DELETE FROM workspace_brief_revisions
             WHERE workspace_id=?1 AND id NOT IN (
                SELECT id FROM workspace_brief_revisions
                WHERE workspace_id=?1 ORDER BY id DESC LIMIT ?2
             )",
            params![workspace.to_string(), REVISIONS_KEPT as i64],
        )?;
        tx.commit()?;
        Ok(Brief {
            workspace_id: workspace,
            body: body.clone(),
            updated_at: now,
            updated_by: actor.to_owned(),
        })
    }

    pub fn brief_revisions(
        &self,
        workspace: WorkspaceId,
        limit: usize,
    ) -> Result<Vec<BriefRevision>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT id, directories, verify, constraints, pitfalls, actor, created_at, sensitive_paths
             FROM workspace_brief_revisions WHERE workspace_id=?1
             ORDER BY id DESC LIMIT ?2",
        )?;
        statement
            .query_map(params![workspace.to_string(), limit as i64], |row| {
                Ok(BriefRevision {
                    id: row.get(0)?,
                    workspace_id: workspace,
                    body: WorkspaceBrief {
                        directories: row.get(1)?,
                        verify: row.get(2)?,
                        constraints: row.get(3)?,
                        pitfalls: row.get(4)?,
                        sensitive_paths: paths(row.get(7)?),
                    },
                    actor: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?
            .collect()
    }
}

/// The brief body a request carries, without Tendly's own fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BriefInput {
    #[serde(default)]
    pub directories: String,
    #[serde(default)]
    pub verify: String,
    #[serde(default)]
    pub constraints: String,
    #[serde(default)]
    pub pitfalls: String,
    #[serde(default)]
    pub sensitive_paths: Vec<String>,
}

impl BriefInput {
    pub fn into_body(self) -> WorkspaceBrief {
        WorkspaceBrief {
            directories: self.directories,
            verify: self.verify,
            constraints: self.constraints,
            pitfalls: self.pitfalls,
            sensitive_paths: self.sensitive_paths,
        }
    }
}
