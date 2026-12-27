//! Running one account operation with the official client, and applying what it
//! reports to the account's view.
//!
//! Official account interfaces only: no model requests, token exchange or
//! locally manufactured rate-limit resets. What a client prints when it fails
//! can carry account data, so only the fixed messages here are ever shown.

use super::*;
use crate::endpoint_network::Network;
use std::process::Stdio;
use tokio::io::{AsyncRead, AsyncReadExt};

pub(super) enum Job {
    Read {
        refresh_token: bool,
    },
    Usage,
    Login {
        device: bool,
    },
    Logout,
    ResetQuota {
        idempotency_key: String,
        credit_id: Option<String>,
        /// This key was already allowed to consume a credit, so it may be
        /// asked for again after its answer was lost.
        retry_authorized: bool,
    },
}

/// What a client's official interface says about its account.
#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) status: &'static str,
    pub(super) email: Option<String>,
    pub(super) plan: Option<String>,
    pub(super) quota_tier: Option<String>,
    pub(super) error: Option<String>,
    pub(super) limits: Option<Limits>,
    pub(super) capabilities: Capabilities,
    pub(super) usage: Option<UsageView>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Unsupported,
    Refused,
    TimedOut,
    Incomplete,
}
impl Failure {
    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Unsupported => {
                "Installed client does not support this official account operation."
            }
            Self::Refused => "Official account operation failed.",
            Self::TimedOut => "Official account request timed out.",
            Self::Incomplete => {
                "Official account operation did not complete. Check native client availability and try again."
            }
        }
    }
}

/// One operation on one account: how to start its client, and where to report.
pub(super) struct Operation<'a> {
    pub(super) state: &'a AppState,
    pub(super) record: &'a AccountRecord,
    pub(super) generation: Uuid,
    /// The client, in the account's directory and isolated environment.
    pub(super) spec: SpawnSpec,
    pub(super) reference: NativeConfigReference,
    pub(super) cancel: Option<oneshot::Receiver<()>>,
    /// Told once there is something for the page to show.
    pub(super) ready: Option<oneshot::Sender<()>>,
}

impl Operation<'_> {
    pub(super) fn config_dir(&self) -> &Path {
        Path::new(&self.reference.config_dir)
    }
    /// Show the page where to sign in.
    pub(super) fn login_started(&mut self, login: LoginView) -> Result<()> {
        let url =
            url::Url::parse(&login.url).map_err(|_| ApiError::bad("Invalid official login URL"))?;
        if !is_official_login_url(&url) {
            return Err(ApiError::bad(
                "Login URL is not an official HTTPS authorization URL",
            ));
        }
        self.update(|current| {
            current.status = "login_pending".into();
            current.login = Some(login);
            current.error = None;
        })?;
        if let Some(ready) = self.ready.take() {
            let _ = ready.send(());
        }
        Ok(())
    }
    /// Durably record that `key` may consume a credit. A credit must not be
    /// consumed unless this succeeded: a lost answer could then not be retried.
    pub(super) fn authorize_reset(&self, key: &str) -> Result<()> {
        authorize_reset(self.state, self.record, self.generation, key)
    }
    pub(super) fn reset_done(&self, outcome: &str) -> Result<()> {
        self.update(|current| current.reset_outcome = Some(outcome.into()))
    }
    fn reported(&self, report: Report) -> Result<()> {
        self.update(|current| {
            current.status = report.status.into();
            current.email = report.email;
            current.plan = report.plan;
            current.quota_tier = report.quota_tier;
            current.checked_at = Some(chrono::Utc::now().to_rfc3339());
            current.error = report.error;
            current.limits = report.limits;
            current.capabilities = report.capabilities;
            current.usage = report.usage;
            current.login = None;
        })
    }
    /// Change the account's view, unless a later operation has taken it over.
    fn update(&self, change: impl FnOnce(&mut AccountView)) -> Result<()> {
        let mut current = view(self.state, self.record.id)?;
        change(&mut current);
        let mut inner = self.state.accounts.inner.lock().expect("accounts lock");
        if inner.generations.get(&self.record.id) == Some(&self.generation) {
            inner.views.insert(self.record.id, current);
        }
        Ok(())
    }
}

pub(super) fn authorize_reset(
    state: &AppState,
    record: &AccountRecord,
    generation: Uuid,
    key: &str,
) -> Result<()> {
    let active = state
        .accounts
        .inner
        .lock()
        .expect("accounts lock")
        .generations
        .get(&record.id)
        == Some(&generation);
    if !active {
        return Err(ApiError::conflict(
            "Quota reset attempt is no longer active",
        ));
    }
    persist_reset_key(state, record.id, key)
}

pub(super) async fn run_operation(state: &AppState, record: AccountRecord, job: Job) -> Result<()> {
    if let Ok(mut view) = view(state, record.id) {
        view.reset_outcome = None;
        state
            .accounts
            .inner
            .lock()
            .expect("accounts lock")
            .views
            .insert(record.id, view);
    }
    let generation = Uuid::new_v4();
    state
        .accounts
        .inner
        .lock()
        .expect("accounts lock")
        .generations
        .insert(record.id, generation);
    operate(state, record, generation, job, None, None).await
}

pub(super) async fn operate(
    state: &AppState,
    record: AccountRecord,
    generation: Uuid,
    job: Job,
    cancel: Option<oneshot::Receiver<()>>,
    mut ready: Option<oneshot::Sender<()>>,
) -> Result<()> {
    let id = record.id;
    let limit = Duration::from_secs(match job {
        Job::Login { .. } => 31 * 60,
        _ => 75,
    });
    let result = async {
        let (_, reference) = pin(state, &format!("account:{id}"))?;
        let mut operation = Operation {
            state,
            record: &record,
            generation,
            spec: client(state, &record, &reference)?,
            reference,
            cancel,
            ready: ready.take(),
        };
        let done = tokio::time::timeout(limit, async {
            match record.provider {
                ProviderKind::ClaudeCode => claude::run(&operation, job).await,
                ProviderKind::Codex => codex::run(&mut operation, job).await,
                ProviderKind::Pi => pi::run(&operation, job),
                ProviderKind::Gemini => gemini::run(&operation, job).await,
                ProviderKind::Terminal => Err(Failure::Unsupported),
            }
        })
        .await
        .map_err(|_| ApiError::bad("Official account operation timed out"));
        protect_files(operation.config_dir())?;
        operation.reported(done?.unwrap_or_else(|failure| Report {
            status: if failure == Failure::Unsupported {
                "unknown"
            } else {
                "error"
            },
            error: Some(failure.message().into()),
            ..Report::default()
        }))
        // Dropping the operation tells a caller still waiting that it ended.
    }
    .await;
    if let Err(ref error) = result
        && let Ok(mut current) = view(state, id)
    {
        current.status = "error".into();
        current.login = None;
        current.error = Some(error.message.clone());
        current.checked_at = Some(chrono::Utc::now().to_rfc3339());
        let mut inner = state.accounts.inner.lock().expect("accounts lock");
        if inner.generations.get(&id) == Some(&generation) {
            inner.views.insert(id, current);
        }
    }
    result
}

/// The account's client, going through the account's proxy or its endpoint's:
/// an account with neither stays direct rather than silently inheriting whatever
/// the host's shell happened to export.
fn client(
    state: &AppState,
    record: &AccountRecord,
    reference: &NativeConfigReference,
) -> Result<SpawnSpec> {
    let mut spec = account_spec(
        &state.state_dir,
        &record.provider,
        reference,
        reference.config_dir.clone().into(),
    );
    network(state, record)?.apply_isolated(&mut spec);
    Ok(spec)
}

/// How an account's own requests leave: as the sessions of the one endpoint
/// profile that represents it. Of that profile only the route counts; a key or
/// an address in its environment never reaches an official interface. Another
/// endpoint that shares the native directory has no say here.
pub(super) fn network(state: &AppState, record: &AccountRecord) -> Result<Network> {
    let profile = state
        .store
        .get_endpoint_profile(record.profile_id)
        .map_err(ApiError::internal)?;
    let (proxy, environment) = profile
        .map(|profile| (profile.proxy_url, profile.environment))
        .unwrap_or_default();
    Network::new(
        &state.state_dir,
        record.provider,
        record.proxy_url.as_deref().or(proxy.as_deref()),
        &environment,
    )
}

/// Whether a login URL a client reports may be shown to the user: HTTPS, no
/// embedded credentials, and on the provider's own domain. The page opens it
/// for the user to sign in, so anything else could send them elsewhere.
pub(super) fn is_official_login_url(url: &url::Url) -> bool {
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && ["openai.com", "chatgpt.com"]
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

/// What a client printed, and the code it exited with.
pub(super) struct Printed {
    pub(super) code: Option<i32>,
    pub(super) output: String,
    pub(super) diagnostic: String,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RunError {
    NotStarted,
    TimedOut,
    TooMuch,
}

/// Run a client's own command to its end. It and everything it started is
/// stopped when it takes too long, prints too much, or this is dropped.
pub(super) async fn run_client(
    spec: &SpawnSpec,
    args: &[&str],
    timeout: Duration,
    limit: u64,
) -> std::result::Result<Printed, RunError> {
    async fn read(
        pipe: Option<impl AsyncRead + Unpin>,
        limit: u64,
    ) -> std::result::Result<String, RunError> {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            let _ = pipe.take(limit + 1).read_to_end(&mut bytes).await;
        }
        if bytes.len() as u64 > limit {
            return Err(RunError::TooMuch);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    let mut command =
        crate::bridge::client_command(spec, args).map_err(|_| RunError::NotStarted)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| RunError::NotStarted)?;
    let mut group = OwnedGroup::new(child.id());
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let printed = tokio::time::timeout(timeout, async {
        let (output, diagnostic) = tokio::try_join!(read(stdout, limit), read(stderr, limit))?;
        let code = child.wait().await.ok().and_then(|status| status.code());
        Ok(Printed {
            code,
            output,
            diagnostic,
        })
    })
    .await
    .unwrap_or(Err(RunError::TimedOut));
    if printed.is_err() {
        close_group(&mut group, &mut child).await;
    }
    printed
}

/// A client's text made safe to show: no control characters, bounded, and
/// nothing at all rather than an empty string.
pub(super) fn shown(value: &Value, limit: usize) -> Option<String> {
    let text = value.as_str()?;
    let text: String = text
        .chars()
        .map(|c| if c.is_ascii_control() { ' ' } else { c })
        .take(limit)
        .collect();
    (!text.is_empty()).then_some(text)
}
pub(super) fn numeric(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| *value >= 0.0)
}
