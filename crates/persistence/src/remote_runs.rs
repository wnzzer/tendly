//! Tickets this machine runs for another one, their messages and what their
//! reports add. A run belongs to the machine that made it: every lookup for a
//! request names both.

use super::*;
use crate::roles::insert_report;
use serde::Serialize;
use serde_json::{Map, Value};
use tendly_domain::AgentReport;

/// What was recorded of a run. How its worker stands now is worked out from
/// its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRunState {
    /// Its code arrived; it was not started.
    Received,
    Starting,
    /// It was started. Whether it works, waits or is done is its session's.
    Running,
    StartFailed,
    Cancelled,
}

impl RemoteRunState {
    pub const ALL: [Self; 5] = [
        Self::Received,
        Self::Starting,
        Self::Running,
        Self::StartFailed,
        Self::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::StartFailed => "start_failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteRun {
    pub id: Uuid,
    pub peer_id: Uuid,
    pub workspace_id: WorkspaceId,
    pub base_commit: String,
    pub request_hash: Option<String>,
    pub title: String,
    pub endpoint_id: Option<Uuid>,
    pub session_id: Option<SessionId>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub state: RemoteRunState,
    pub error: Option<String>,
    pub phase: Option<String>,
    pub notes: Value,
    pub notes_revision: i64,
    /// When Tendly ended here in the middle of its turn.
    pub cut_off_at: Option<DateTime<Utc>>,
    pub report_cursor: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub cleaned_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDelivery {
    Queued,
    Delivered,
    /// The client could not take it; the same message may be sent again.
    Failed,
    /// Tendly ended while it was handed over, so the client may have it. It
    /// is not sent again.
    Uncertain,
    /// The run was cancelled first.
    Withdrawn,
}

impl RemoteDelivery {
    const ALL: [Self; 5] = [
        Self::Queued,
        Self::Delivered,
        Self::Failed,
        Self::Uncertain,
        Self::Withdrawn,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
            Self::Withdrawn => "withdrawn",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteMessage {
    pub run_id: Uuid,
    pub message_id: Uuid,
    pub text: String,
    /// The id it goes into the conversation under.
    pub sent_as: Uuid,
    pub delivery: RemoteDelivery,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    /// When its delivery last changed.
    pub updated_at: DateTime<Utc>,
}

/// A report with what it said of the run.
#[derive(Debug, Clone)]
pub struct RemoteReport {
    pub report: AgentReport,
    pub phase: Option<String>,
    pub endpoint_failure: Option<String>,
}

/// What became of asking to start a run.
#[derive(Debug)]
pub enum RemoteStart {
    /// It is the caller's to start.
    Begun(RemoteRun),
    /// The same request came before.
    Known(RemoteRun),
    /// The id was used for something else, or belongs to another machine.
    Conflict,
}

const RUN_COLUMNS: &str = "id,peer_id,workspace_id,base_commit,request_hash,title,endpoint_id,session_id,branch,worktree,state,error,phase,notes,notes_revision,report_cursor,created_at,updated_at,acknowledged_at,cleaned_at,cut_off_at";
const MESSAGE_COLUMNS: &str = "run_id,message_id,text,sent_as,delivery,error,created_at,updated_at";

fn time(text: String) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&text)
        .map(|time| time.with_timezone(&Utc))
        .map_err(conversion_error)
}

fn unknown(what: &str, value: &str) -> rusqlite::Error {
    conversion_error(std::io::Error::other(format!("unknown {what} {value:?}")))
}

fn optional_uuid(text: Option<String>) -> rusqlite::Result<Option<Uuid>> {
    text.map(parse_uuid).transpose()
}

fn run_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RemoteRun> {
    let state: String = row.get(10)?;
    let notes: String = row.get(13)?;
    Ok(RemoteRun {
        id: parse_uuid(row.get(0)?)?,
        peer_id: parse_uuid(row.get(1)?)?,
        workspace_id: parse_uuid(row.get(2)?)?,
        base_commit: row.get(3)?,
        request_hash: row.get(4)?,
        title: row.get(5)?,
        endpoint_id: optional_uuid(row.get(6)?)?,
        session_id: optional_uuid(row.get(7)?)?,
        branch: row.get(8)?,
        worktree: row.get(9)?,
        state: RemoteRunState::ALL
            .into_iter()
            .find(|known| known.as_str() == state)
            .ok_or_else(|| unknown("run state", &state))?,
        error: row.get(11)?,
        phase: row.get(12)?,
        notes: serde_json::from_str(&notes).map_err(conversion_error)?,
        notes_revision: row.get(14)?,
        report_cursor: row.get(15)?,
        created_at: time(row.get(16)?)?,
        updated_at: time(row.get(17)?)?,
        acknowledged_at: row.get::<_, Option<String>>(18)?.map(time).transpose()?,
        cleaned_at: row.get::<_, Option<String>>(19)?.map(time).transpose()?,
        cut_off_at: row.get::<_, Option<String>>(20)?.map(time).transpose()?,
    })
}

fn message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RemoteMessage> {
    let delivery: String = row.get(4)?;
    Ok(RemoteMessage {
        run_id: parse_uuid(row.get(0)?)?,
        message_id: parse_uuid(row.get(1)?)?,
        text: row.get(2)?,
        sent_as: parse_uuid(row.get(3)?)?,
        delivery: RemoteDelivery::ALL
            .into_iter()
            .find(|known| known.as_str() == delivery)
            .ok_or_else(|| unknown("delivery", &delivery))?,
        error: row.get(5)?,
        created_at: time(row.get(6)?)?,
        updated_at: time(row.get(7)?)?,
    })
}

fn run_of(connection: &Connection, id: Uuid) -> Result<Option<RemoteRun>> {
    connection
        .query_row(
            &format!("SELECT {RUN_COLUMNS} FROM remote_runs WHERE id=?1"),
            [id.to_string()],
            run_row,
        )
        .optional()
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

impl Store {
    pub fn remote_run(&self, id: Uuid) -> Result<Option<RemoteRun>> {
        run_of(&self.connection.lock().expect("sqlite lock"), id)
    }

    /// The run a session works on, if it works on one.
    pub fn remote_run_of_session(&self, session: SessionId) -> Result<Option<RemoteRun>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM remote_runs WHERE session_id=?1"),
                [session.to_string()],
                run_row,
            )
            .optional()
    }

    /// Every run whose worktree, branch and refs are still here.
    pub fn uncleaned_remote_runs(&self) -> Result<Vec<RemoteRun>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM remote_runs WHERE cleaned_at IS NULL ORDER BY created_at"
        ))?;
        statement.query_map([], run_row)?.collect()
    }

    /// Record that a run's code is here. False when the id is another
    /// machine's, or names another commit or workspace.
    pub fn receive_remote_run(
        &self,
        id: Uuid,
        peer: Uuid,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<bool> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO remote_runs (id,peer_id,workspace_id,base_commit,state,created_at,updated_at)
             VALUES (?1,?2,?3,?4,'received',?5,?5)",
            params![id.to_string(), peer.to_string(), workspace.to_string(), commit, now()],
        )?;
        let same = run_of(&tx, id)?.is_some_and(|run| {
            run.peer_id == peer && run.workspace_id == workspace && run.base_commit == commit
        });
        tx.commit()?;
        Ok(same)
    }

    /// Take a run to start, once: of any number of requests with its id, one
    /// begins it and the others are told what it is.
    pub fn begin_remote_run(&self, wanted: &RemoteRun) -> Result<RemoteStart> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(run) = run_of(&tx, wanted.id)? {
            if run.peer_id != wanted.peer_id {
                return Ok(RemoteStart::Conflict);
            }
            if run.request_hash.is_some() {
                return Ok(if run.request_hash == wanted.request_hash {
                    RemoteStart::Known(run)
                } else {
                    RemoteStart::Conflict
                });
            }
            if run.workspace_id != wanted.workspace_id || run.base_commit != wanted.base_commit {
                return Ok(RemoteStart::Conflict);
            }
            // Cancelled before it was started: it stays that way.
            if run.state != RemoteRunState::Received {
                return Ok(RemoteStart::Known(run));
            }
        }
        tx.execute(
            "INSERT INTO remote_runs (id,peer_id,workspace_id,base_commit,request_hash,title,endpoint_id,branch,state,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'starting',?9,?9)
             ON CONFLICT(id) DO UPDATE SET request_hash=?5,title=?6,endpoint_id=?7,branch=?8,state='starting',updated_at=?9",
            params![
                wanted.id.to_string(),
                wanted.peer_id.to_string(),
                wanted.workspace_id.to_string(),
                wanted.base_commit,
                wanted.request_hash,
                wanted.title,
                wanted.endpoint_id.map(|id| id.to_string()),
                wanted.branch,
                now(),
            ],
        )?;
        let run = run_of(&tx, wanted.id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        tx.commit()?;
        Ok(RemoteStart::Begun(run))
    }

    pub fn set_remote_run_session(&self, id: Uuid, session: SessionId) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET session_id=?2,updated_at=?3 WHERE id=?1",
            params![id.to_string(), session.to_string(), now()],
        )?;
        Ok(())
    }

    pub fn set_remote_run_worktree(&self, id: Uuid, worktree: &str) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET worktree=?2,updated_at=?3 WHERE id=?1",
            params![id.to_string(), worktree, now()],
        )?;
        Ok(())
    }

    /// Move a run on, only from the state it is taken to be in.
    pub fn move_remote_run(
        &self,
        id: Uuid,
        from: RemoteRunState,
        to: RemoteRunState,
        error: Option<&str>,
    ) -> Result<bool> {
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET state=?3,error=?4,updated_at=?5 WHERE id=?1 AND state=?2",
            params![id.to_string(), from.as_str(), to.as_str(), error, now()],
        )? > 0)
    }

    /// Tendly is about to end here while this run's worker works.
    pub fn cut_off_remote_run(&self, id: Uuid) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET cut_off_at=?2 WHERE id=?1 AND state='running'",
            params![id.to_string(), now()],
        )?;
        Ok(())
    }

    /// Runs whose start this process's predecessor did not finish.
    pub fn fail_unfinished_remote_starts(&self, error: &str) -> Result<usize> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET state='start_failed',error=?1,updated_at=?2 WHERE state='starting'",
            params![error, now()],
        )
    }

    /// Cancel a run and withdraw what was not delivered. One that never
    /// started stays failed, and one cancelled before stays as it was.
    pub fn cancel_remote_run(&self, id: Uuid) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let at = now();
        tx.execute(
            "UPDATE remote_runs SET state='cancelled',updated_at=?2 WHERE id=?1 AND state IN ('received','starting','running')",
            params![id.to_string(), at],
        )?;
        tx.execute(
            "UPDATE remote_run_messages SET delivery='withdrawn',updated_at=?2 WHERE run_id=?1 AND delivery IN ('queued','failed')",
            params![id.to_string(), at],
        )?;
        tx.commit()
    }

    /// The other machine has the result: every report up to `cursor`.
    pub fn acknowledge_remote_run(&self, id: Uuid, cursor: i64) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET acknowledged_at=coalesce(acknowledged_at,?2),
                    report_cursor=max(report_cursor,?3),updated_at=?2 WHERE id=?1",
            params![id.to_string(), now(), cursor],
        )?;
        Ok(())
    }

    pub fn remote_run_cleaned(&self, id: Uuid) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET cleaned_at=coalesce(cleaned_at,?2),updated_at=?2 WHERE id=?1",
            params![id.to_string(), now()],
        )?;
        Ok(())
    }

    /// Keep how far the other machine has read. It never goes back.
    pub fn read_remote_reports_to(&self, id: Uuid, cursor: i64) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_runs SET report_cursor=?2 WHERE id=?1 AND report_cursor<?2",
            params![id.to_string(), cursor],
        )?;
        Ok(())
    }

    /// Record a worker's report on its run, with the note, the phase and what
    /// its question offers, all or nothing: a reader whose cursor passes it has
    /// seen all of it.
    #[allow(clippy::too_many_arguments)]
    pub fn add_remote_report(
        &self,
        run: Uuid,
        session: SessionId,
        report: NewReport<'_>,
        phase: Option<&str>,
        endpoint_failure: Option<&str>,
        notes: Option<&ProgressUpdate>,
        ask: Option<&NewAsk<'_>>,
    ) -> Result<AgentReport> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored = insert_report(&tx, session, report, None)?;
        tx.execute(
            "INSERT INTO remote_run_reports (report_id,phase,endpoint_failure) VALUES (?1,?2,?3)",
            params![stored.id, phase, endpoint_failure],
        )?;
        if let Some(ask) = ask {
            crate::asks::insert_ask(&tx, stored.id, session, ask)?;
        }
        tx.execute(
            "UPDATE remote_runs SET phase=coalesce(?2,phase),updated_at=?3 WHERE id=?1",
            params![run.to_string(), phase, now()],
        )?;
        if let Some(update) = notes {
            let text: String = tx.query_row(
                "SELECT notes FROM remote_runs WHERE id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let mut kept: Map<String, Value> =
                serde_json::from_str(&text).map_err(conversion_error)?;
            for (name, value) in [
                ("done", &update.done),
                ("current", &update.current),
                ("next", &update.next),
                ("findings", &update.findings),
                ("uncommitted", &update.uncommitted),
            ] {
                if let Some(value) = value {
                    kept.insert(name.into(), Value::String(value.clone()));
                }
            }
            tx.execute(
                "UPDATE remote_runs SET notes=?2,notes_revision=notes_revision+1 WHERE id=?1",
                params![run.to_string(), Value::Object(kept).to_string()],
            )?;
        }
        tx.commit()?;
        Ok(stored)
    }

    /// A session's reports after `after`, oldest first. Ids only grow, so
    /// going on from the last one read neither misses nor repeats any.
    pub fn remote_reports(
        &self,
        session: SessionId,
        after: i64,
        limit: usize,
    ) -> Result<Vec<RemoteReport>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT r.id,r.state,r.summary,r.detail,r.question,r.created_at,m.phase,m.endpoint_failure
             FROM agent_reports r LEFT JOIN remote_run_reports m ON m.report_id=r.id
             WHERE r.session_id=?1 AND r.id>?2 ORDER BY r.id LIMIT ?3",
        )?;
        statement
            .query_map(params![session.to_string(), after, limit as i64], |row| {
                Ok(RemoteReport {
                    report: crate::roles::report_row(session, row)?,
                    phase: row.get(6)?,
                    endpoint_failure: row.get(7)?,
                })
            })?
            .collect()
    }

    /// Keep a message for a run until it is delivered. One that failed before
    /// is queued again; one delivered or withdrawn stays that way.
    pub fn queue_remote_message(&self, run: Uuid, message: Uuid, text: &str) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "INSERT INTO remote_run_messages (run_id,message_id,text,sent_as,delivery,created_at,updated_at)
             VALUES (?1,?2,?3,?2,'queued',?4,?4)
             ON CONFLICT(run_id,message_id) DO UPDATE
             SET delivery='queued',error=NULL,updated_at=excluded.updated_at
             WHERE delivery IN ('queued','failed')",
            params![run.to_string(), message.to_string(), text, now()],
        )?;
        Ok(())
    }

    pub fn remote_message(&self, run: Uuid, message: Uuid) -> Result<Option<RemoteMessage>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!(
                    "SELECT {MESSAGE_COLUMNS} FROM remote_run_messages WHERE run_id=?1 AND message_id=?2"
                ),
                params![run.to_string(), message.to_string()],
                message_row,
            )
            .optional()
    }

    /// A run's messages in the order they came.
    pub fn remote_messages(&self, run: Uuid) -> Result<Vec<RemoteMessage>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM remote_run_messages WHERE run_id=?1 ORDER BY seq"
        ))?;
        statement
            .query_map([run.to_string()], message_row)?
            .collect()
    }

    /// Runs with a message still to deliver.
    pub fn runs_with_queued_messages(&self) -> Result<Vec<Uuid>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(
            "SELECT run_id FROM remote_run_messages WHERE delivery='queued' GROUP BY run_id ORDER BY min(seq)",
        )?;
        statement
            .query_map([], |row| parse_uuid(row.get(0)?))?
            .collect()
    }

    /// Keep what became of a message. Once one is delivered the run goes on.
    /// One that failed never reached the client, though the conversation may
    /// have its id already: it is tried again under another.
    pub fn set_remote_delivery(
        &self,
        run: Uuid,
        message: Uuid,
        delivery: RemoteDelivery,
        error: Option<&str>,
    ) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE remote_run_messages SET delivery=?3,error=?4,updated_at=?5 WHERE run_id=?1 AND message_id=?2",
            params![run.to_string(), message.to_string(), delivery.as_str(), error, now()],
        )?;
        if delivery == RemoteDelivery::Failed {
            tx.execute(
                "UPDATE remote_run_messages SET sent_as=?3 WHERE run_id=?1 AND message_id=?2",
                params![
                    run.to_string(),
                    message.to_string(),
                    Uuid::new_v4().to_string()
                ],
            )?;
        }
        if delivery == RemoteDelivery::Delivered {
            tx.execute(
                "UPDATE remote_runs SET cut_off_at=NULL WHERE id=?1",
                [run.to_string()],
            )?;
        }
        tx.commit()
    }

    /// The worker had got a message before the run was cut off, which only
    /// turned out now: the run stays cut off.
    pub fn remote_message_was_delivered(&self, run: Uuid, message: Uuid) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_run_messages SET delivery='delivered',error=NULL,updated_at=?3 WHERE run_id=?1 AND message_id=?2",
            params![run.to_string(), message.to_string(), now()],
        )?;
        Ok(())
    }
}
