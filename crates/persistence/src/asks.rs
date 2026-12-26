//! What a worker's question offers beyond its text: quick replies, a command
//! for the person to run, a read-only completion check Tendly runs for it,
//! and who answered it (the person, the brain, or the check).

use super::*;
use chrono::SecondsFormat;
use serde::Serialize;

/// A completion check, as the worker asked for it.
pub struct NewCheck<'a> {
    pub run: &'a str,
    pub expect: Option<&'a str>,
    pub every_seconds: u32,
    pub until: DateTime<Utc>,
}

/// What a waiting question carries, before it is stored.
pub struct NewAsk<'a> {
    pub options: &'a [String],
    pub command: Option<&'a str>,
    pub check: Option<NewCheck<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AskCheck {
    pub run: String,
    pub expect: Option<String>,
    pub every_seconds: u32,
    pub until: DateTime<Utc>,
    /// `watching`, `met`, `expired` or `stopped`.
    pub status: String,
    pub runs: u32,
    pub next_at: Option<DateTime<Utc>>,
    pub last_at: Option<DateTime<Utc>>,
    pub last_output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AskAnswer {
    /// `person`, `brain` or `auto`.
    pub by: String,
    pub text: String,
    pub at: DateTime<Utc>,
}

/// A stored question's extras, as views and the brain see them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportAsk {
    pub report_id: i64,
    #[serde(skip)]
    pub session_id: SessionId,
    pub options: Vec<String>,
    pub command: Option<String>,
    pub check: Option<AskCheck>,
    pub answer: Option<AskAnswer>,
}

fn stamp(time: DateTime<Utc>) -> String {
    // Fixed width, so the stored times order as text.
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn time(text: Option<String>) -> rusqlite::Result<Option<DateTime<Utc>>> {
    text.map(|text| {
        DateTime::parse_from_rfc3339(&text)
            .map(|time| time.with_timezone(&Utc))
            .map_err(conversion_error)
    })
    .transpose()
}

const COLUMNS: &str = "report_id,session_id,options,command,check_run,check_expect,check_every,check_until,check_status,check_runs,check_next,check_last_at,check_last_output,answered_by,answer,answered_at";

fn ask_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReportAsk> {
    let options: Option<String> = row.get(2)?;
    let options = options
        .map(|text| serde_json::from_str::<Vec<String>>(&text).map_err(conversion_error))
        .transpose()?
        .unwrap_or_default();
    let check = match row.get::<_, Option<String>>(4)? {
        Some(run) => Some(AskCheck {
            run,
            expect: row.get(5)?,
            every_seconds: row.get::<_, Option<u32>>(6)?.unwrap_or_default(),
            until: time(row.get(7)?)?.unwrap_or_else(Utc::now),
            status: row
                .get::<_, Option<String>>(8)?
                .unwrap_or_else(|| "stopped".into()),
            runs: row.get(9)?,
            next_at: time(row.get(10)?)?,
            last_at: time(row.get(11)?)?,
            last_output: row.get(12)?,
        }),
        None => None,
    };
    let answer = match row.get::<_, Option<String>>(13)? {
        Some(by) => Some(AskAnswer {
            by,
            text: row.get::<_, Option<String>>(14)?.unwrap_or_default(),
            at: time(row.get(15)?)?.unwrap_or_else(Utc::now),
        }),
        None => None,
    };
    Ok(ReportAsk {
        report_id: row.get(0)?,
        session_id: parse_uuid(row.get(1)?)?,
        options,
        command: row.get(3)?,
        check,
        answer,
    })
}

pub(crate) fn insert_ask(
    connection: &Connection,
    report: i64,
    session: SessionId,
    ask: &NewAsk<'_>,
) -> Result<()> {
    let options = (!ask.options.is_empty())
        .then(|| serde_json::to_string(ask.options).expect("options serialize"));
    let check = ask.check.as_ref();
    connection.execute(
        "INSERT INTO report_asks (report_id,session_id,options,command,check_run,check_expect,check_every,check_until,check_status,check_next)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            report,
            session.to_string(),
            options,
            ask.command,
            check.map(|check| check.run),
            check.and_then(|check| check.expect),
            check.map(|check| check.every_seconds),
            check.map(|check| stamp(check.until)),
            check.map(|_| "watching"),
            check.map(|_| stamp(Utc::now())),
        ],
    )?;
    Ok(())
}

impl Store {
    /// Keep what a waiting question offers. The first check is due at once.
    pub fn add_ask(&self, report: i64, session: SessionId, ask: &NewAsk<'_>) -> Result<()> {
        let connection = self.connection.lock().expect("sqlite lock");
        insert_ask(&connection, report, session, ask)
    }

    pub fn report_ask(&self, report: i64) -> Result<Option<ReportAsk>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {COLUMNS} FROM report_asks WHERE report_id=?1"),
                [report],
                ask_row,
            )
            .optional()
    }

    /// Someone answered a worker: record it on its newest report, if that is
    /// a question nobody answered yet, and stop any check waiting on it.
    /// The report it answered, if any.
    pub fn answer_question(&self, session: SessionId, by: &str, text: &str) -> Result<Option<i64>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let report: Option<i64> = connection
            .query_row(
                "SELECT a.report_id FROM report_asks a
                 WHERE a.session_id=?1 AND a.answered_by IS NULL
                   AND a.report_id=(SELECT max(id) FROM agent_reports WHERE session_id=?1)",
                [session.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(report) = report else {
            return Ok(None);
        };
        connection.execute(
            "UPDATE report_asks SET answered_by=?2, answer=?3, answered_at=?4,
                 check_status=CASE WHEN check_status='watching' THEN 'stopped' ELSE check_status END,
                 check_next=NULL
             WHERE report_id=?1 AND answered_by IS NULL",
            params![report, by, text, stamp(Utc::now())],
        )?;
        Ok(Some(report))
    }

    /// Newest report for `session` authored by the worker itself, ignoring
    /// server-inserted watchdog, approval, and stall notices so an active check
    /// keeps watching after Tendly marks a missing worker stalled.
    pub fn latest_worker_authored_report_id(&self, session: SessionId) -> Result<Option<i64>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                "SELECT id FROM agent_reports
                 WHERE session_id=?1 AND instr(summary, ?2)!=1
                   AND coalesce(instr(detail, ?3), 0)!=1
                   AND coalesce(instr(detail, ?4), 0)!=1
                 ORDER BY id DESC LIMIT 1",
                params![
                    session.to_string(),
                    crate::WATCHDOG_NOTICE_PREFIX,
                    crate::APPROVAL_DETAIL_PREFIX,
                    crate::STALL_DETAIL_PREFIX,
                ],
                |row| row.get(0),
            )
            .optional()
    }

    /// Whether a check is still watching for something on this session's
    /// behalf: the worker waits on it, so it is not idle in any useful sense.
    pub fn session_watching(&self, session: SessionId) -> Result<bool> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .prepare(
                "SELECT 1 FROM report_asks WHERE session_id=?1 AND check_status='watching' LIMIT 1",
            )?
            .exists([session.to_string()])
    }

    /// Checks to run now, oldest due first.
    pub fn due_checks(&self, now: DateTime<Utc>) -> Result<Vec<ReportAsk>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut statement = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM report_asks WHERE check_status='watching' AND check_next<=?1 ORDER BY check_next"
        ))?;
        statement
            .query_map([stamp(now)], ask_row)?
            .collect::<Result<Vec<_>>>()
    }

    /// One run of a check that did not find the work done; `next` is when it
    /// runs again, or `None` with the status it ends in.
    pub fn check_ran(
        &self,
        report: i64,
        output: Option<&str>,
        next: std::result::Result<DateTime<Utc>, &str>,
    ) -> Result<()> {
        let (next, status) = match next {
            Ok(next) => (Some(stamp(next)), "watching"),
            Err(status) => (None, status),
        };
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE report_asks SET check_runs=check_runs+1, check_last_at=?2, check_last_output=?3,
                 check_next=?4, check_status=?5
             WHERE report_id=?1 AND check_status='watching'",
            params![report, stamp(Utc::now()), output, next, status],
        )?;
        Ok(())
    }

    /// End a check without running it again (`expired` or `stopped`).
    pub fn end_check(&self, report: i64, status: &str) -> Result<()> {
        self.connection.lock().expect("sqlite lock").execute(
            "UPDATE report_asks SET check_status=?2, check_next=NULL WHERE report_id=?1 AND check_status='watching'",
            params![report, status],
        )?;
        Ok(())
    }

    /// The check found the work done: it answers the question, unless
    /// someone did first. True when it did.
    pub fn check_met(&self, report: i64, output: Option<&str>, answer: &str) -> Result<bool> {
        let now = stamp(Utc::now());
        let changed = self.connection.lock().expect("sqlite lock").execute(
            "UPDATE report_asks SET check_runs=check_runs+1, check_last_at=?2, check_last_output=?3,
                 check_next=NULL, check_status='met', answered_by='auto', answer=?4, answered_at=?2
             WHERE report_id=?1 AND check_status='watching' AND answered_by IS NULL",
            params![report, now, output, answer],
        )?;
        Ok(changed == 1)
    }
}
