mod memory;
mod references;
pub use references::*;
mod orchestration;
mod risk;
pub use memory::*;
pub use orchestration::*;
pub use risk::*;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type EnvironmentOverrides = std::collections::BTreeMap<String, EnvironmentValue>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EnvironmentValue {
    Literal {
        value: String,
    },
    SecretRef {
        reference: String,
    },
    Unset,
    /// The session's main model ID, whatever it is at launch: how Claude
    /// Code's slot variables (`ANTHROPIC_DEFAULT_HAIKU_MODEL` and the rest)
    /// follow the model chosen for the session. Nothing is set when the
    /// session names no model.
    MainModel,
    /// The context window the user set for the session's main model, at
    /// launch: how `CLAUDE_CODE_MAX_CONTEXT_TOKENS` follows the model. Nothing
    /// is set when no window was set for it.
    MainModelContext,
}

impl std::fmt::Debug for EnvironmentValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Literal { .. } => "Literal { value: [REDACTED] }",
            Self::SecretRef { .. } => "SecretRef { reference: [REDACTED] }",
            Self::Unset => "Unset",
            Self::MainModel => "MainModel",
            Self::MainModelContext => "MainModelContext",
        })
    }
}

/// Validate explicit overrides without inspecting the host environment.
pub fn validate_environment(environment: &EnvironmentOverrides) -> Result<(), String> {
    if environment.len() > 64
        || serde_json::to_vec(environment)
            .map_err(|_| "Invalid environment")?
            .len()
            > 64 * 1024
    {
        return Err("Environment supports at most 64 entries and 64 KiB of JSON".into());
    }
    for (key, value) in environment {
        let mut bytes = key.bytes();
        if key.len() > 128
            || !bytes
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            || !bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err("Environment keys must match [A-Za-z_][A-Za-z0-9_]{0,127}".into());
        }
        let upper = key.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "HOME"
                | "USERPROFILE"
                | "PWD"
                | "OLDPWD"
                | "CODEX_HOME"
                | "CLAUDE_CONFIG_DIR"
                | "CLAUDECODE"
        ) || upper.starts_with("TENDLY_")
        {
            return Err(format!("Environment key {key} is reserved"));
        }
        match value {
            EnvironmentValue::Literal { value } => {
                if value.len() > 8192 || value.contains('\0') {
                    return Err(format!(
                        "Environment value for {key} exceeds 8192 bytes or contains NUL"
                    ));
                }
                if [
                    "TOKEN",
                    "SECRET",
                    "PASSWORD",
                    "PRIVATE_KEY",
                    "API_KEY",
                    "AUTHORIZATION",
                ]
                .iter()
                .any(|marker| upper.contains(marker))
                {
                    return Err(format!(
                        "Sensitive environment key {key} requires a secret reference or unset"
                    ));
                }
                if matches!(upper.as_str(), "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY")
                    || upper.ends_with("_BASE_URL")
                {
                    let parsed = url::Url::parse(value).or_else(|_| {
                        url::Url::parse(&format!("http://{}", value.trim_start_matches("//")))
                    });
                    let authority = value
                        .split_once("://")
                        .map_or(value.as_str(), |(_, rest)| rest)
                        .trim_start_matches("//")
                        .split(['/', '?', '#'])
                        .next()
                        .unwrap_or("");
                    if authority.contains('@')
                        || parsed
                            .is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
                    {
                        return Err(format!(
                            "Environment URL for {key} contains credentials; use a secret reference"
                        ));
                    }
                }
            }
            EnvironmentValue::SecretRef { reference } => {
                if !reference
                    .strip_prefix("env:TENDLY_SECRET_")
                    .is_some_and(|name| {
                        !name.is_empty()
                            && name
                                .bytes()
                                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                    })
                {
                    return Err(format!(
                        "Environment secret reference for {key} must use env:TENDLY_SECRET_NAME"
                    ));
                }
            }
            EnvironmentValue::Unset
            | EnvironmentValue::MainModel
            | EnvironmentValue::MainModelContext => {}
        }
    }
    Ok(())
}

pub type WorkspaceId = Uuid;
pub type SessionId = Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub root_path: String,
    pub created_at: DateTime<Utc>,
    /// How a worktree Tendly makes for a session of this workspace is prepared.
    #[serde(default)]
    pub worktree_setup: Option<WorktreeSetup>,
}

/// What a new worktree gets that Git does not give it: files and directories
/// copied from the workspace directory (dependencies, `.env`), then a command
/// run inside it. Chosen by the person, never by the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeSetup {
    /// Paths relative to the workspace directory, copied when present there.
    #[serde(default)]
    pub copy: Vec<String>,
    #[serde(default)]
    pub command: Option<String>,
}

/// What a session is for in a supervised piece of work, beyond an ordinary
/// conversation. It decides which of Tendly's own tools the session gets and
/// what it is told about its part; no role is an ordinary session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    /// Does one piece of work and reports how it stands.
    Worker,
    /// Plans the work and hands it out; does none of it itself.
    Brain,
    /// Judges a ticket's acceptance where judgment is needed: reviews its
    /// diff, and triages a failed command. Never decides a command passed.
    Verifier,
    /// Reviews a ticket with read-only tools.
    Reviewer,
}

impl AgentRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentRole::Worker => "worker",
            AgentRole::Brain => "brain",
            AgentRole::Verifier => "verifier",
            AgentRole::Reviewer => "reviewer",
        }
    }
    pub fn parse(name: &str) -> Option<AgentRole> {
        match name {
            "worker" => Some(AgentRole::Worker),
            "brain" => Some(AgentRole::Brain),
            "verifier" => Some(AgentRole::Verifier),
            "reviewer" => Some(AgentRole::Reviewer),
            _ => None,
        }
    }
}

/// How a worker says its work stands, in a report (`tendly_report`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportState {
    /// Working; this is news along the way.
    Progress,
    /// Stopped until someone answers a question or something outside happens.
    Waiting,
    /// Done and ready for review.
    Ready,
    /// Cannot go on without something it does not have.
    Blocked,
    /// Tried and could not do it.
    Failed,
    /// Looked and found nothing to do.
    NoAction,
}

impl ReportState {
    pub const ALL: [ReportState; 6] = [
        ReportState::Progress,
        ReportState::Waiting,
        ReportState::Ready,
        ReportState::Blocked,
        ReportState::Failed,
        ReportState::NoAction,
    ];
    pub fn as_str(&self) -> &'static str {
        match self {
            ReportState::Progress => "progress",
            ReportState::Waiting => "waiting",
            ReportState::Ready => "ready",
            ReportState::Blocked => "blocked",
            ReportState::Failed => "failed",
            ReportState::NoAction => "no_action",
        }
    }
    pub fn parse(name: &str) -> Option<ReportState> {
        Self::ALL.into_iter().find(|state| state.as_str() == name)
    }

    /// Whether a report in this state waits on a decision from the brain,
    /// rather than only carrying news.
    ///
    /// `waiting` is a decision only when the worker asks a question: without
    /// one it is waiting on work outside this worker (a dependency of the
    /// ticket, something slow elsewhere), which the scheduler already
    /// handles, so the brain stays quiet. `progress` and `no_action` never
    /// wake it. Native approvals are a server-owned `progress` report and
    /// are handled where they are recognised, not here.
    pub fn needs_decision(self, question: Option<&str>) -> bool {
        match self {
            ReportState::Ready | ReportState::Blocked | ReportState::Failed => true,
            ReportState::Waiting => question.is_some(),
            ReportState::Progress | ReportState::NoAction => false,
        }
    }
}

/// One report a worker made, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReport {
    pub id: i64,
    pub session_id: SessionId,
    pub state: ReportState,
    pub summary: String,
    pub detail: Option<String>,
    /// A question for the person, when the worker needs an answer to go on.
    pub question: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// A turn a worker finished, and whether it reported during it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerTurn {
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    /// `completed`, `failed` or `interrupted`.
    pub status: String,
    pub reported: bool,
    /// Whether Tendly asked it to report after this turn.
    pub reminded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    ClaudeCode,
    Codex,
    Pi,
    Gemini,
    Terminal,
}

impl ProviderKind {
    /// The agent clients, in the order the interface offers them. A plain
    /// terminal is a session kind, not a client, so it is not among them.
    pub const AGENTS: [ProviderKind; 4] = [
        ProviderKind::ClaudeCode,
        ProviderKind::Codex,
        ProviderKind::Pi,
        ProviderKind::Gemini,
    ];

    /// The name stored and sent on the wire, as serde writes it.
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderKind::ClaudeCode => "claude_code",
            ProviderKind::Codex => "codex",
            ProviderKind::Pi => "pi",
            ProviderKind::Gemini => "gemini",
            ProviderKind::Terminal => "terminal",
        }
    }

    pub fn parse(name: &str) -> Option<ProviderKind> {
        Self::AGENTS
            .into_iter()
            .chain([ProviderKind::Terminal])
            .find(|kind| kind.as_str() == name)
    }

    /// The agent client with this name; a terminal is not one.
    pub fn parse_agent(name: &str) -> Option<ProviderKind> {
        Self::parse(name).filter(ProviderKind::is_agent)
    }

    pub fn is_agent(&self) -> bool {
        !matches!(self, ProviderKind::Terminal)
    }

    /// How people name it, in messages the server writes.
    pub fn label(&self) -> &'static str {
        match self {
            ProviderKind::ClaudeCode => "Claude Code",
            ProviderKind::Codex => "Codex",
            ProviderKind::Pi => "Pi",
            ProviderKind::Gemini => "Antigravity",
            ProviderKind::Terminal => "Terminal",
        }
    }

    /// "claude_code or codex", for an error naming what a field accepts.
    pub fn agent_names() -> String {
        Self::AGENTS.map(|kind| kind.as_str()).join(" or ")
    }
}

/// How the `error` of a ticket's worker begins that ended before it got its
/// task. With the status `failed` it is a mark for good: such a session is not
/// started any more, and what is said to it goes to the ticket's next worker.
pub const NEVER_BRIEFED: &str = "The worker was stopped before it got its task";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Starting,
    Running,
    Waiting,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub interaction_mode: InteractionMode,
    #[serde(default)]
    pub configuration_revision: u64,
    #[serde(default)]
    pub environment: EnvironmentOverrides,
    pub id: SessionId,
    pub workspace_id: WorkspaceId,
    pub provider: ProviderKind,
    pub title: String,
    pub status: SessionStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Reversible list organization only; archiving never changes the runtime.
    #[serde(default)]
    pub archived_at: Option<DateTime<Utc>>,
    /// Declared at creation and never set afterwards, so a session that was
    /// safe to keep can never become one that closing its window destroys.
    #[serde(default)]
    pub ephemeral: bool,
    pub endpoint_profile_id: Option<Uuid>,
    pub provider_session_id: Option<String>,
    pub error: Option<String>,
    pub endpoint_snapshot: Option<EndpointProfile>,
    pub native_source_id: Option<String>,
    #[serde(skip_serializing)]
    pub native_config_dir: Option<String>,
    /// The structured session whose conversation this terminal reopens. Present
    /// only on an escape-hatch session opened from structured mode; it names the
    /// config home `--resume` must read, which belongs to that source session.
    #[serde(default)]
    pub resume_source_id: Option<SessionId>,
    /// The owner's configuration revision when this terminal was created.
    /// Pinning it prevents later source endpoint changes from moving its home.
    #[serde(default)]
    pub resume_configuration_revision: Option<u64>,
    /// A worktree of the workspace's repository this session runs in, instead
    /// of the workspace directory; `None` is the workspace itself.
    #[serde(default)]
    pub checkout_path: Option<String>,
    /// The branch that checkout was on when it was chosen, for labels.
    #[serde(default)]
    pub checkout_branch: Option<String>,
    /// Set when Tendly made the worktree for this session alone -- an
    /// isolated task: the branch its work started from, measured against and
    /// merged back into.
    #[serde(default)]
    pub checkout_base: Option<String>,
    /// The last thing the user said here, one short line, so sessions that
    /// share a default name can be told apart in a list.
    #[serde(default)]
    pub preview: Option<String>,
    /// Why Tendly stopped this session on its own (an idle worker or reviewer
    /// whose work was over), until its status next changes. It resumes like
    /// any stopped session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// What its client is doing this moment: `working` (a turn is under way),
    /// `idle`, `starting`, `waiting_for_approval` or `stopped`. The server's
    /// own reading of the running client, never stored and never taken from a
    /// caller. Absent for a terminal, which does not say when it is working.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    #[default]
    Pty,
    Structured,
}

/// A reference to configuration owned by an already-installed native client.
/// This contains only source identity/path, never configuration or credentials.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeConfigReference {
    pub source_id: String,
    pub config_dir: String,
    /// Original native directory environment value, without canonicalization.
    /// None preserves the client's default (unset) credential/Keychain context.
    #[serde(default)]
    pub config_env: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointProfile {
    #[serde(default)]
    pub environment: EnvironmentOverrides,
    pub id: Uuid,
    pub name: String,
    pub provider: ProviderKind,
    pub endpoint_url: Option<String>,
    pub model: Option<String>,
    pub permission_mode: String,
    pub secret_ref: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    /// Reasoning effort default for this profile. Applied only when the client
    /// reports the selected model supports that level.
    #[serde(default)]
    pub effort: Option<String>,
    /// Only in a session's snapshot: the person put the depth back to the
    /// default, so `effort` is the endpoint's own and follows it on a restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub effort_default: bool,
    #[serde(default)]
    pub model_aliases: std::collections::BTreeMap<String, String>,
    /// The endpoint models a session's menu offers, chosen from what the
    /// endpoint serves. Empty offers all of them.
    #[serde(default)]
    pub models: Vec<String>,
    /// Which API the endpoint speaks, for a client that speaks several
    /// (adapters' `apis`). Absent leaves it to the client's adapter.
    #[serde(default)]
    pub api: Option<String>,
    /// The header the endpoint reads its key from, where that is not the one
    /// its protocol names. Absent keeps the protocol's own.
    #[serde(default)]
    pub key_header: Option<KeyHeader>,
    #[serde(default)]
    pub native_config: Option<NativeConfigReference>,
    /// Paused by the person: no new work goes to it until it is enabled again
    /// or `until` passes. Its configuration and key are kept as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<EndpointDisabled>,
    pub created_at: DateTime<Utc>,
}

/// Why and until when an endpoint is paused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointDisabled {
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// It enables itself again at this time; absent keeps it paused until
    /// the person enables it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<DateTime<Utc>>,
}

impl EndpointProfile {
    /// The pause in force at `now`: one whose `until` has passed no longer counts.
    pub fn disabled_at(&self, now: DateTime<Utc>) -> Option<&EndpointDisabled> {
        self.disabled
            .as_ref()
            .filter(|pause| pause.until.is_none_or(|until| now < until))
    }

    pub fn enabled_at(&self, now: DateTime<Utc>) -> bool {
        self.disabled_at(now).is_none()
    }
}

/// One request header carrying an endpoint's key: `value` holds `{key}`
/// once, as `x-api-key: {key}`, `Authorization: Bearer {key}` or
/// `X-Token: {key}`. Only this template is kept; the key stays a secret
/// reference and is filled in on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Native,
    Interactive,
    Trusted,
    Blocked,
}

#[cfg(test)]
mod environment_tests {
    use super::*;
    fn literal(key: &str, value: &str) -> EnvironmentOverrides {
        [(
            key.into(),
            EnvironmentValue::Literal {
                value: value.into(),
            },
        )]
        .into()
    }
    #[test]
    fn validates_limits_reserved_keys_and_secret_representation_without_reading_environment() {
        assert!(
            validate_environment(&literal("NODE_OPTIONS", "--max-old-space-size=4096")).is_ok()
        );
        for key in [
            "HOME",
            "home",
            "USERPROFILE",
            "PWD",
            "OLDPWD",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "CLAUDECODE",
            "TENDLY_ADDR",
            "TENDLY_SECRET_TARGET",
            "1KEY",
            "bad-key",
            "",
        ] {
            assert!(
                validate_environment(&literal(key, "fixture")).is_err(),
                "{key}"
            );
        }
        for key in [
            "OPENAI_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "PASSWORD",
            "PRIVATE_KEY",
            "AUTHORIZATION",
        ] {
            assert!(validate_environment(&literal(key, "synthetic-private-value")).is_err());
            assert!(validate_environment(&[(key.into(), EnvironmentValue::Unset)].into()).is_ok());
            assert!(
                validate_environment(
                    &[(
                        key.into(),
                        EnvironmentValue::SecretRef {
                            reference: "env:TENDLY_SECRET_TEST".into()
                        }
                    )]
                    .into()
                )
                .is_ok()
            );
        }
        for reference in [
            "plaintext-secret",
            "env:HOME",
            "env:TENDLY_SECRET_",
            "env:TENDLY_SECRET_lower",
        ] {
            assert!(
                validate_environment(
                    &[(
                        "API_KEY".into(),
                        EnvironmentValue::SecretRef {
                            reference: reference.into()
                        }
                    )]
                    .into()
                )
                .is_err()
            );
        }
        for key in ["HTTP_PROXY", "https_proxy", "ALL_PROXY", "OPENAI_BASE_URL"] {
            assert!(
                validate_environment(&literal(key, "https://user:password@example.invalid"))
                    .is_err()
            );
            assert!(validate_environment(&literal(key, "https://example.invalid/v1")).is_ok());
        }
        assert!(validate_environment(&literal("KEY", &"x".repeat(8193))).is_err());
        assert!(validate_environment(&literal("KEY", "nul\0value")).is_err());
        let too_many = (0..65)
            .map(|i| (format!("KEY_{i}"), EnvironmentValue::Unset))
            .collect();
        assert!(validate_environment(&too_many).is_err());
        let too_large = (0..9)
            .map(|i| {
                (
                    format!("KEY_{i}"),
                    EnvironmentValue::Literal {
                        value: "x".repeat(8192),
                    },
                )
            })
            .collect();
        assert!(validate_environment(&too_large).is_err());
        assert!(!format!("{:?}", literal("KEY", "do-not-log-this")).contains("do-not-log-this"));
        assert!(
            serde_json::from_str::<EnvironmentValue>(
                r#"{"kind":"literal","value":"ok","unexpected":true}"#
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod report_state_tests {
    use super::ReportState;

    #[test]
    fn only_states_that_need_a_decision_wake_the_brain() {
        // progress, no_action: news only, however they are submitted.
        for state in [ReportState::Progress, ReportState::NoAction] {
            assert!(!state.needs_decision(None), "{state:?}");
            assert!(!state.needs_decision(Some("anything")), "{state:?}");
        }
        // ready, blocked, failed: always.
        for state in [
            ReportState::Ready,
            ReportState::Blocked,
            ReportState::Failed,
        ] {
            assert!(state.needs_decision(None), "{state:?}");
            assert!(state.needs_decision(Some("anything")), "{state:?}");
        }
        // waiting: only with a question. Without one it waits on work the
        // scheduler owns, not on the person.
        assert!(!ReportState::Waiting.needs_decision(None));
        assert!(ReportState::Waiting.needs_decision(Some("Which branch?")));
    }
}

#[cfg(test)]
mod provider_tests {
    use super::ProviderKind;

    #[test]
    fn a_provider_name_reads_back_as_the_same_kind_and_matches_serde() {
        for kind in ProviderKind::AGENTS
            .into_iter()
            .chain([ProviderKind::Terminal])
        {
            assert_eq!(ProviderKind::parse(kind.as_str()), Some(kind));
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                serde_json::Value::from(kind.as_str())
            );
        }
        assert_eq!(ProviderKind::parse("aider"), None);
        assert_eq!(ProviderKind::parse_agent("terminal"), None);
        assert!(ProviderKind::AGENTS.iter().all(ProviderKind::is_agent));
    }
}
