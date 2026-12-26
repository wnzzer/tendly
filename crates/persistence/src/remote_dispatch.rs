//! Tickets of this machine that another one runs: how each run stands, which
//! of its reports are here, and the messages on their way to its worker. The
//! other side of `remote_runs`.

use super::*;
use crate::roles::insert_report;
use serde::Serialize;
use serde_json::Value;
use tendly_domain::{AgentReport, TicketId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDispatchState {
    /// The other machine has not been asked to start it, or refused.
    Placing,
    /// It was asked, and what came of that is not known.
    Starting,
    Running,
    /// The ticket is over; the other machine is still to be told.
    Closing,
    Closed,
}

impl RemoteDispatchState {
    const ALL: [Self; 5] = [
        Self::Placing,
        Self::Starting,
        Self::Running,
        Self::Closing,
        Self::Closed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Placing => "placing",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Closing => "closing",
            Self::Closed => "closed",
        }
    }
}

/// One run of a ticket on another machine. What each field is for is written
/// down with its column (migrations/0053_remote_dispatch.sql).
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteDispatch {
    pub run_id: Uuid,
    pub ticket_id: TicketId,
    pub machine_id: Uuid,
    pub machine_name: String,
    pub session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub branch: String,
    pub base_name: Option<String>,
    pub base_commit: String,
    pub state: RemoteDispatchState,
    pub workspace: Value,
    pub other_workspaces: Value,
    pub request: Option<String>,
    pub status: Option<String>,
    pub view: Value,
    pub answered_at: Option<DateTime<Utc>>,
    pub problem: Option<String>,
    pub lost: bool,
    pub head: Option<String>,
    pub fetch_error: Option<String>,
    pub cursor: i64,
    pub notes_revision: i64,
    pub told: Option<String>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub kept: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchDelivery {
    /// Not known to have arrived there.
    Waiting,
    /// The other machine has it; its worker does not yet.
    Taken,
    Delivered,
    /// The other machine cannot tell whether its worker got it. It is never
    /// sent again.
    Uncertain,
    /// It will not be delivered.
    Closed,
}

impl DispatchDelivery {
    const ALL: [Self; 5] = [
        Self::Waiting,
        Self::Taken,
        Self::Delivered,
        Self::Uncertain,
        Self::Closed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Taken => "taken",
            Self::Delivered => "delivered",
            Self::Uncertain => "uncertain",
            Self::Closed => "closed",
        }
    }

    /// Whether what became of it is still open.
    pub fn open(self) -> bool {
        matches!(self, Self::Waiting | Self::Taken)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DispatchMessage {
    pub run_id: Uuid,
    pub message_id: Uuid,
    pub text: String,
    pub delivery: DispatchDelivery,
    pub error: Option<String>,
    /// How often it was sent, without the times it certainly did not arrive.
    pub sent: i64,
    /// How often the worker did not take it.
    pub failures: i64,
    /// It goes on with a run that was interrupted: the person decided that.
    pub resume: bool,
    pub created_at: DateTime<Utc>,
    /// When it was last sent, or something became of it.
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str = "run_id,ticket_id,machine_id,machine_name,session_id,workspace_id,branch,base_name,base_commit,state,workspace,other_workspaces,request,status,view,answered_at,problem,lost,head,fetch_error,cursor,notes_revision,told,acknowledged_at,kept,created_at,updated_at";
const MESSAGE_COLUMNS: &str =
    "run_id,message_id,text,delivery,error,sent,failures,created_at,updated_at,resume";

fn time(text: String) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(&text)
        .map(|time| time.with_timezone(&Utc))
        .map_err(conversion_error)
}

fn json(text: String) -> Result<Value> {
    serde_json::from_str(&text).map_err(conversion_error)
}

fn unknown(what: &str, value: &str) -> rusqlite::Error {
    conversion_error(std::io::Error::other(format!("unknown {what} {value:?}")))
}

fn dispatch_row(row: &rusqlite::Row<'_>) -> Result<RemoteDispatch> {
    let state: String = row.get(9)?;
    Ok(RemoteDispatch {
        run_id: parse_uuid(row.get(0)?)?,
        ticket_id: parse_uuid(row.get(1)?)?,
        machine_id: parse_uuid(row.get(2)?)?,
        machine_name: row.get(3)?,
        session_id: parse_uuid(row.get(4)?)?,
        workspace_id: parse_uuid(row.get(5)?)?,
        branch: row.get(6)?,
        base_name: row.get(7)?,
        base_commit: row.get(8)?,
        state: RemoteDispatchState::ALL
            .into_iter()
            .find(|known| known.as_str() == state)
            .ok_or_else(|| unknown("dispatch state", &state))?,
        workspace: json(row.get(10)?)?,
        other_workspaces: json(row.get(11)?)?,
        request: row.get(12)?,
        status: row.get(13)?,
        view: json(row.get(14)?)?,
        answered_at: row.get::<_, Option<String>>(15)?.map(time).transpose()?,
        problem: row.get(16)?,
        lost: row.get(17)?,
        head: row.get(18)?,
        fetch_error: row.get(19)?,
        cursor: row.get(20)?,
        notes_revision: row.get(21)?,
        told: row.get(22)?,
        acknowledged_at: row.get::<_, Option<String>>(23)?.map(time).transpose()?,
        kept: json(row.get(24)?)?,
        created_at: time(row.get(25)?)?,
        updated_at: time(row.get(26)?)?,
    })
}

fn message_row(row: &rusqlite::Row<'_>) -> Result<DispatchMessage> {
    let delivery: String = row.get(3)?;
    Ok(DispatchMessage {
        run_id: parse_uuid(row.get(0)?)?,
        message_id: parse_uuid(row.get(1)?)?,
        text: row.get(2)?,
        delivery: DispatchDelivery::ALL
            .into_iter()
            .find(|known| known.as_str() == delivery)
            .ok_or_else(|| unknown("delivery", &delivery))?,
        error: row.get(4)?,
        sent: row.get(5)?,
        failures: row.get(6)?,
        created_at: time(row.get(7)?)?,
        updated_at: time(row.get(8)?)?,
        resume: row.get(9)?,
    })
}

fn message_of(
    connection: &Connection,
    run: Uuid,
    message: Uuid,
) -> Result<Option<DispatchMessage>> {
    connection
        .query_row(
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM remote_dispatch_messages WHERE run_id=?1 AND message_id=?2"
            ),
            [run.to_string(), message.to_string()],
            message_row,
        )
        .optional()
}

/// Whether a message has been sent to another machine, which may have given it
/// to its worker by now.
pub(crate) fn sent_elsewhere(connection: &Connection, message: Uuid) -> Result<bool> {
    connection
        .prepare("SELECT 1 FROM remote_dispatch_messages WHERE message_id=?1 AND sent>0")?
        .exists([message.to_string()])
}

impl Store {
    fn one_dispatch(&self, by: &str, id: Uuid) -> Result<Option<RemoteDispatch>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM remote_dispatches WHERE {by}=?1 ORDER BY rowid DESC LIMIT 1"
                ),
                [id.to_string()],
                dispatch_row,
            )
            .optional()
    }

    pub fn remote_dispatch(&self, run: Uuid) -> Result<Option<RemoteDispatch>> {
        self.one_dispatch("run_id", run)
    }

    /// The run that counts for a ticket: its newest.
    pub fn remote_dispatch_of_ticket(&self, ticket: TicketId) -> Result<Option<RemoteDispatch>> {
        self.one_dispatch("ticket_id", ticket)
    }

    /// The newest run a session stands in for.
    pub fn remote_dispatch_of_session(&self, session: SessionId) -> Result<Option<RemoteDispatch>> {
        self.one_dispatch("session_id", session)
    }

    /// Every run a ticket was sent out under, oldest first.
    pub fn remote_dispatches_of_ticket(&self, ticket: TicketId) -> Result<Vec<RemoteDispatch>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM remote_dispatches WHERE ticket_id=?1 ORDER BY rowid"
        ))?;
        statement
            .query_map([ticket.to_string()], dispatch_row)?
            .collect()
    }

    /// Every run that is still to be followed or cleaned up, oldest first.
    pub fn open_remote_dispatches(&self) -> Result<Vec<RemoteDispatch>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM remote_dispatches WHERE state!='closed' ORDER BY rowid"
        ))?;
        statement.query_map([], dispatch_row)?.collect()
    }

    /// Write a run down whole, new or known. The caller is the only one that
    /// changes it.
    pub fn save_remote_dispatch(&self, row: &RemoteDispatch) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "INSERT INTO remote_dispatches (run_id,ticket_id,machine_id,machine_name,session_id,workspace_id,branch,base_name,base_commit,state,workspace,other_workspaces,request,status,view,answered_at,problem,lost,head,fetch_error,cursor,notes_revision,told,acknowledged_at,kept,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27)
             ON CONFLICT(run_id) DO UPDATE SET machine_name=?4,session_id=?5,branch=?7,base_name=?8,base_commit=?9,state=?10,workspace=?11,other_workspaces=?12,request=?13,status=?14,view=?15,answered_at=?16,problem=?17,lost=?18,head=?19,fetch_error=?20,cursor=?21,notes_revision=?22,told=?23,acknowledged_at=?24,kept=?25,updated_at=?27",
            params![
                row.run_id.to_string(),
                row.ticket_id.to_string(),
                row.machine_id.to_string(),
                row.machine_name,
                row.session_id.to_string(),
                row.workspace_id.to_string(),
                row.branch,
                row.base_name,
                row.base_commit,
                row.state.as_str(),
                row.workspace.to_string(),
                row.other_workspaces.to_string(),
                row.request,
                row.status,
                row.view.to_string(),
                row.answered_at.map(|at| at.to_rfc3339()),
                row.problem,
                row.lost,
                row.head,
                row.fetch_error,
                row.cursor,
                row.notes_revision,
                row.told,
                row.acknowledged_at.map(|at| at.to_rfc3339()),
                row.kept.to_string(),
                row.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Take a report of a run into the ledger, once: `None` when it is here
    /// already. The cursor moves with it, and so does `head`, the commit its
    /// work is at: neither is ever there without the other.
    pub fn add_dispatch_report(
        &self,
        run: Uuid,
        remote_id: i64,
        session: SessionId,
        report: NewReport<'_>,
        ask: Option<&NewAsk<'_>>,
        head: Option<&str>,
    ) -> Result<Option<AgentReport>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx
            .prepare("SELECT 1 FROM remote_dispatch_reports WHERE run_id=?1 AND remote_id=?2")?
            .exists(params![run.to_string(), remote_id])?
        {
            return Ok(None);
        }
        let stored = insert_report(&tx, session, report, None)?;
        if let Some(ask) = ask {
            crate::asks::insert_ask(&tx, stored.id, session, ask)?;
        }
        tx.execute(
            "INSERT INTO remote_dispatch_reports (run_id,remote_id,report_id) VALUES (?1,?2,?3)",
            params![run.to_string(), remote_id, stored.id],
        )?;
        tx.execute(
            "UPDATE remote_dispatches SET cursor=max(cursor,?2),head=coalesce(?3,head) WHERE run_id=?1",
            params![run.to_string(), remote_id, head],
        )?;
        tx.commit()?;
        Ok(Some(stored))
    }

    /// Whether a report of a run is in the ledger already.
    pub fn has_dispatch_report(&self, run: Uuid, remote_id: i64) -> Result<bool> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .prepare("SELECT 1 FROM remote_dispatch_reports WHERE run_id=?1 AND remote_id=?2")?
            .exists(params![run.to_string(), remote_id])
    }

    /// The reports of a run that are here, while what follows from them was
    /// not done: Tendly ended in between.
    pub fn unapplied_dispatch_reports(&self, run: Uuid) -> Result<Vec<(i64, AgentReport)>> {
        let found: Vec<(i64, i64)> = {
            let connection = self.connection.lock().expect("sqlite lock");
            let mut statement = connection.prepare(
                "SELECT remote_id,report_id FROM remote_dispatch_reports WHERE run_id=?1 AND applied=0 ORDER BY remote_id",
            )?;
            statement
                .query_map([run.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_>>()?
        };
        let mut reports = Vec::new();
        for (remote, report) in found {
            if let Some(report) = self.report(report)? {
                reports.push((remote, report));
            }
        }
        Ok(reports)
    }

    pub fn dispatch_report_applied(&self, run: Uuid, remote_id: i64) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_dispatch_reports SET applied=1 WHERE run_id=?1 AND remote_id=?2",
            params![run.to_string(), remote_id],
        )?;
        Ok(())
    }

    /// Put a message on its way to a run's worker, once, and say how it stands.
    pub fn queue_dispatch_message(
        &self,
        run: Uuid,
        message: Uuid,
        text: &str,
    ) -> Result<DispatchMessage> {
        let connection = self.connection.lock().expect("sqlite lock");
        connection.execute(
            "INSERT OR IGNORE INTO remote_dispatch_messages (run_id,message_id,text,delivery,created_at,updated_at)
             VALUES (?1,?2,?3,'waiting',?4,?4)",
            params![run.to_string(), message.to_string(), text, Utc::now().to_rfc3339()],
        )?;
        message_of(&connection, run, message)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    /// The same for a message that goes on with an interrupted run; one that is on
    /// its way already does so from here on. One of those at a time: while another
    /// was not taken there yet this changes nothing. Nor
    /// does it when the run does not stand any more as whoever decided saw it:
    /// at `status`, with `known` messages. Whether the message was queued.
    pub fn queue_dispatch_resume(
        &self,
        run: Uuid,
        message: Uuid,
        text: &str,
        status: Option<&str>,
        known: usize,
    ) -> Result<bool> {
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "INSERT INTO remote_dispatch_messages (run_id,message_id,text,delivery,resume,created_at,updated_at)
             SELECT ?1,?2,?3,'waiting',1,?4,?4 WHERE NOT EXISTS (
                SELECT 1 FROM remote_dispatch_messages
                WHERE run_id=?1 AND resume=1 AND delivery IN ('waiting','taken'))
             AND (SELECT status FROM remote_dispatches WHERE run_id=?1) IS ?5
             AND (SELECT count(*) FROM remote_dispatch_messages WHERE run_id=?1)=?6
             ON CONFLICT(run_id,message_id) DO UPDATE SET resume=1
             WHERE delivery IN ('waiting','taken')",
            params![run.to_string(), message.to_string(), text, Utc::now().to_rfc3339(), status, known as i64],
        )? > 0)
    }

    /// How a message to a run's worker stands, if it is one.
    pub fn dispatch_message(&self, run: Uuid, message: Uuid) -> Result<Option<DispatchMessage>> {
        message_of(&self.connection.lock().expect("sqlite lock"), run, message)
    }

    /// The messages of a run, oldest first.
    pub fn dispatch_messages(&self, run: Uuid) -> Result<Vec<DispatchMessage>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM remote_dispatch_messages WHERE run_id=?1 ORDER BY seq"
        ))?;
        statement
            .query_map([run.to_string()], message_row)?
            .collect()
    }

    /// Count a message as sent, before it is: from here on it may arrive.
    /// False when it was taken back meanwhile.
    pub fn sending_dispatch_message(&self, run: Uuid, message: Uuid) -> Result<bool> {
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_dispatch_messages SET sent=sent+1,updated_at=?3
             WHERE run_id=?1 AND message_id=?2 AND delivery IN ('waiting','taken')",
            params![
                run.to_string(),
                message.to_string(),
                Utc::now().to_rfc3339()
            ],
        )? > 0)
    }

    /// It certainly did not arrive this time, so it can still be taken back.
    pub fn unsent_dispatch_message(&self, run: Uuid, message: Uuid) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE remote_dispatch_messages SET sent=max(sent-1,0)
             WHERE run_id=?1 AND message_id=?2 AND delivery='waiting'",
            [run.to_string(), message.to_string()],
        )?;
        Ok(())
    }

    /// The other machine says by itself that it cannot tell whether its worker got
    /// a message: that is not sent again. A decision to go on that was there when
    /// the message was sent last went with it; one made since still counts.
    /// Whether that is news.
    pub fn dispatch_message_uncertain(
        &self,
        run: Uuid,
        message: Uuid,
        error: &str,
    ) -> Result<bool> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(lost) = message_of(&tx, run, message)?.filter(|lost| lost.delivery.open()) else {
            return Ok(false);
        };
        let decided: Vec<DispatchMessage> = tx
            .prepare(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM remote_dispatch_messages WHERE run_id=?1 AND resume=1"
            ))?
            .query_map([run.to_string()], message_row)?
            .collect::<Result<_>>()?;
        for used in decided
            .iter()
            .filter(|each| each.message_id == message || each.created_at <= lost.updated_at)
        {
            tx.execute(
                "UPDATE remote_dispatch_messages SET resume=0 WHERE run_id=?1 AND message_id=?2",
                [run.to_string(), used.message_id.to_string()],
            )?;
        }
        tx.execute(
            "UPDATE remote_dispatch_messages SET delivery='uncertain',error=?3,updated_at=?4
             WHERE run_id=?1 AND message_id=?2",
            params![
                run.to_string(),
                message.to_string(),
                error,
                Utc::now().to_rfc3339()
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Before a message goes to another worker than that of the runs it was for
    /// so far: `Some` when one of those was sent it and may have it, which
    /// settles it. Otherwise they are not sent it any more. `run` is the one it
    /// is for now, if that is on another machine.
    pub fn release_dispatch_message(
        &self,
        message: Uuid,
        run: Option<Uuid>,
    ) -> Result<Option<DispatchMessage>> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (message, run) = (message.to_string(), run.map(|run| run.to_string()));
        let sent = tx
            .query_row(
                &format!(
                    "SELECT {MESSAGE_COLUMNS} FROM remote_dispatch_messages
                     WHERE message_id=?1 AND run_id IS NOT ?2 AND sent>0
                     ORDER BY delivery='delivered' DESC,seq DESC LIMIT 1"
                ),
                params![message, run],
                message_row,
            )
            .optional()?;
        if sent.is_none() {
            tx.execute(
                "UPDATE remote_dispatch_messages SET delivery='closed',error='It goes to another worker',text='',resume=0,updated_at=?3
                 WHERE message_id=?1 AND run_id IS NOT ?2 AND delivery IN ('waiting','taken')",
                params![message, run, Utc::now().to_rfc3339()],
            )?;
        }
        tx.commit()?;
        Ok(sent)
    }

    /// Record what became of sending a message. Its text is dropped once it is
    /// not to be sent again; of one that may or may not have arrived it is kept,
    /// for the person to decide by. `failed` counts a try its worker did not take.
    /// Once the other machine took any of them, the run went on: what was decided
    /// about its interruption is used up, and does not count for the next one.
    pub fn move_dispatch_message(
        &self,
        run: Uuid,
        message: Uuid,
        delivery: DispatchDelivery,
        error: Option<&str>,
        failed: bool,
    ) -> Result<()> {
        self.refuse_dispatch_message(run, message, delivery, error, failed, 0)
    }

    /// The same, when the answer also says that the last `unsent` times it was
    /// sent it certainly did not arrive. If it still waits those do not count
    /// any more, from the same moment on: Tendly may end right after this.
    pub fn refuse_dispatch_message(
        &self,
        run: Uuid,
        message: Uuid,
        delivery: DispatchDelivery,
        error: Option<&str>,
        failed: bool,
        unsent: u32,
    ) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE remote_dispatch_messages SET delivery=?3,error=?4,failures=failures+?5,updated_at=?6,
                sent=CASE WHEN ?3='waiting' THEN max(sent-?7,0) ELSE sent END,
                text=CASE WHEN ?3 IN ('waiting','taken','uncertain') THEN text ELSE '' END,
                resume=CASE WHEN ?3='waiting' THEN resume ELSE 0 END
             WHERE run_id=?1 AND message_id=?2 AND delivery IN ('waiting','taken')",
            params![
                run.to_string(),
                message.to_string(),
                delivery.as_str(),
                error,
                failed,
                Utc::now().to_rfc3339(),
                unsent
            ],
        )?;
        if matches!(
            delivery,
            DispatchDelivery::Taken | DispatchDelivery::Delivered | DispatchDelivery::Uncertain
        ) {
            tx.execute(
                "UPDATE remote_dispatch_messages SET resume=0 WHERE run_id=?1 AND resume=1",
                [run.to_string()],
            )?;
        }
        tx.commit()
    }
}
