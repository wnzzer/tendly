//! Gemini over the Agent Client Protocol (`agy acp`) on the shared Rust
//! conversation core.
//!
//! ACP is JSON-RPC 2.0 both ways. Tendly asks (`initialize`, `session/new`,
//! `session/resume`, `session/set_config_option`, `session/set_mode`); agy
//! streams `session/update` notifications and asks back with
//! `session/request_permission`. A turn is one `session/prompt` whose answer
//! comes only when the turn ends, minutes later, so it is not one of the
//! core's timed requests: its id is kept here and its answer read as it
//! arrives (`prompt`).
//!
//! A conversation opens with the first message, as Codex's thread does, so a
//! chat left empty leaves nothing in agy's own history. A message sent while a
//! turn runs is another `session/prompt`: agy joins it to the running turn and
//! answers the earlier prompt at once, so only the latest one's answer ends
//! the turn.
//!
//! The brain (`ChatInit::gated_brain`) keeps agy's own tools, since agy has no
//! way to take them away; it runs in agy's `default` mode, which asks before
//! each of them, and Tendly allows Tendly's own MCP tools and declines the
//! rest. Its role goes with each new conversation as
//! `_meta.antigravity.systemPrompt.append`, never with a resumed one, which
//! keeps the one it began with: a second would be added to it, not replace it.
use crate::adapters::gemini::{GEMINI_DIR, ROLE_PROMPT};
use crate::chat_adapter::{Answers, ChatInit, Decision};
use crate::native_chat::{
    Core, LaunchArgs, MAX_TEXT, NativeAdapter, NativeClient, Protocol, approval_scope,
    clear_command, clip, count, is_clear, native_id, stringify, take_resume, truthy, valid_init,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};

// --- launching ---------------------------------------------------------------

/// What a session's launch arguments ask of a chat: agy's ACP server, and the
/// model, depth and mode its terminal would have started with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Launch {
    pub args: Vec<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// agy's own mode name: `accept-edits`, `auto` or `plan`.
    pub mode: Option<String>,
    pub resume: Option<String>,
    /// The role a new conversation is told (adapters/gemini.rs `equip_role`).
    pub role_prompt: Option<String>,
}

/// agy's name for a tool Tendly's own MCP server offers: `mcp_<server>_<tool>`.
const TENDLY_TOOL: &str = "mcp_tendly_";
/// What agy says instead of a reply when its agent could not be built.
const BROKEN_AGENT: &str = "\u{26a0} failed to construct executor";

/// `agy acp`, in the home the session's launch names, from the flags a
/// terminal run of agy takes.
pub fn gemini_launch(init: &ChatInit, gemini_dir: Option<&str>) -> Result<Launch, String> {
    let mut launch = Launch {
        args: vec!["acp".to_owned()],
        resume: init.resume_id.clone(),
        ..Launch::default()
    };
    if let Some(dir) = gemini_dir.filter(|dir| !dir.is_empty()) {
        launch
            .args
            .extend(["--gemini-dir".to_owned(), dir.to_owned()]);
    }
    let mut flags = LaunchArgs::new(&init.args, "Antigravity", false);
    while let Some(arg) = flags.next_flag() {
        let flag = arg.name;
        let mut value = || flags.value(&arg);
        match flag {
            "--model" => launch.model = Some(value()?),
            "--effort" => launch.effort = Some(value()?),
            "--mode" => launch.mode = Some(value()?),
            "--dangerously-skip-permissions" => {
                launch.args.push(flag.to_owned());
            }
            _ if flag == ROLE_PROMPT => launch.role_prompt = Some(value()?),
            "--conversation" | "--resume" | "-r" => {
                if !take_resume(&mut launch.resume, value()?) {
                    return Err("Invalid or conflicting Antigravity conversation ID.".into());
                }
            }
            _ => return Err("Unsupported Antigravity launch option in structured mode.".into()),
        }
    }
    if init.read_only_review {
        launch
            .args
            .retain(|arg| arg != "--dangerously-skip-permissions");
        launch.mode = Some("plan".into());
    } else if init.gated_brain {
        // Asks before every tool it has, whatever the person's preference or
        // the endpoint's mode: the asking is where Tendly declines them.
        launch
            .args
            .retain(|arg| arg != "--dangerously-skip-permissions");
        launch.mode = Some("default".into());
    } else if init.full_trust {
        launch.mode = Some("auto".into());
    }
    Ok(launch)
}

/// A JSON-RPC 2.0 request.
fn acp_frame(id: &str, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

/// A message with an id and no method answers the request with that id.
fn acp_reply(message: &Value) -> Option<(Value, Result<Value, Value>)> {
    if truthy(message.get("method")) {
        return None;
    }
    let id = message.get("id")?.clone();
    Some(match message.get("error") {
        Some(error) if truthy(Some(error)) => {
            let stated = error
                .get("message")
                .filter(|m| !m.is_null())
                .unwrap_or(error);
            (id, Err(stated.clone()))
        }
        _ => (
            id,
            Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        ),
    })
}

/// Tendly's permission modes as agy names them. `danger` runs as `auto`, and
/// the chat approves whatever agy still asks.
fn agy_mode(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "ask" => "default",
        "plan" => "plan",
        "accept_edits" => "accept-edits",
        "danger" => "auto",
        _ => return None,
    })
}
fn tendly_mode(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "default" => "ask",
        "plan" => "plan",
        "accept-edits" => "accept_edits",
        _ => return None,
    })
}

/// The models a session offers, from its `model` option, each with the depths
/// agy lists it at (`gemini-4-neon-high` is Gemini 4 Neon at high).
fn session_models(options: &[Value], variants: &[String]) -> Option<Vec<Value>> {
    let models = option(options, "model")?.get("options")?.as_array()?;
    let levels: Vec<&str> = option(options, "thought_level")
        .and_then(|o| o.get("options"))
        .and_then(Value::as_array)
        .map(|levels| {
            levels
                .iter()
                .filter_map(|l| l.get("value").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    Some(
        models
            .iter()
            .filter_map(|model| {
                let id = model.get("value")?.as_str()?;
                let name = model.get("name").and_then(Value::as_str).unwrap_or(id);
                let efforts: Vec<&str> = levels
                    .iter()
                    .copied()
                    .filter(|level| variants.iter().any(|v| *v == format!("{id}-{level}")))
                    .collect();
                let mut row = json!({"id": id, "name": name});
                if !efforts.is_empty() {
                    row["efforts"] = json!(efforts);
                }
                Some(row)
            })
            .collect(),
    )
}
fn option<'a>(options: &'a [Value], id: &str) -> Option<&'a Value> {
    options
        .iter()
        .find(|o| o.get("id").and_then(Value::as_str) == Some(id))
}
fn current(options: &[Value], id: &str) -> Option<String> {
    option(options, id)?
        .get("currentValue")?
        .as_str()
        .map(str::to_owned)
}

/// Tendly's own tools, for a launch that carries its identity (agent.rs):
/// this server run as `tendly mcp` with that identity.
fn tendly_tools(env: &BTreeMap<String, String>) -> Vec<Value> {
    const IDENTITY: [&str; 3] = ["TENDLY_URL", "TENDLY_AGENT_TOKEN", "TENDLY_SESSION_ID"];
    let identity: Vec<Value> = IDENTITY
        .iter()
        .filter_map(|key| Some(json!({"name": key, "value": env.get(*key)?})))
        .collect();
    let program = std::env::current_exe().ok();
    match program {
        Some(program) if identity.len() == IDENTITY.len() => vec![json!({
            "name": "tendly",
            "command": program.to_string_lossy(),
            "args": ["mcp"],
            "env": identity,
        })],
        _ => Vec::new(),
    }
}

// --- the conversation --------------------------------------------------------

/// A message that waits for the running turn.
#[derive(Debug, Clone)]
struct Written {
    id: String,
    content: String,
}

/// What follows a request's answer.
enum Then {
    Initialize,
    /// `authenticate` with the Gemini API key in the environment.
    Authenticate,
    /// The conversation opened (new or resumed); then `steps`, then the turn.
    Open {
        turn: usize,
        content: String,
    },
    /// One of the settings a turn waits on; the next, then the turn.
    Step {
        method: &'static str,
        turn: usize,
        content: String,
        rest: Vec<(&'static str, Value)>,
    },
    /// A new conversation for `/clear`.
    Clear {
        turn: usize,
    },
    /// A setting changed between turns.
    Setting,
    /// Restore the brain's permission mode after an unsolicited mode change.
    RestoreBrainMode,
}

/// How a permission request is answered: agy's request id, and the option
/// it offered for each decision.
#[derive(Clone)]
struct Responder {
    id: Value,
    options: HashMap<&'static str, String>,
}

/// A tool call as it has been shown so far.
#[derive(Clone, Default)]
struct Tool {
    name: String,
    text: String,
}

struct Gemini {
    full_trust: bool,
    read_only_review: bool,
    gated_brain: bool,
    core: Core<Then, Responder, ()>,
    program: String,
    /// The home the launch names (`--gemini-dir`), else agy's own.
    gemini_dir: Option<String>,
    launch: Launch,
    /// Tendly's tools, given to each conversation agy opens.
    tools_server: Vec<Value>,
    /// Whether a Gemini API key is in the environment, signed in with.
    api_key: bool,
    options: Vec<Value>,
    variants: Vec<String>,
    model: Option<String>,
    effort: Option<String>,
    /// The mode agy runs in, in Tendly's words.
    mode: Option<String>,
    /// Settings chosen before the conversation opened, applied as it does.
    pending_model: bool,
    pending_mode: bool,
    commands: Vec<String>,
    /// The running turn's latest `session/prompt`: its id and the turn.
    prompt: Option<(String, usize)>,
    /// Earlier prompts of the running turn, joined by a later one; agy
    /// answers each at once, and the turn goes on.
    joined: Vec<String>,
    /// The message the latest prompt carried into a running turn, which goes
    /// as the next turn if agy refuses it.
    steered: Option<Written>,
    prompts: u64,
    deferred: Vec<Written>,
    /// The tool calls Tendly declined for the brain in the running turn, and
    /// whether agy said anything after the last of them.
    declined: Vec<(String, String)>,
    replied: bool,
    /// agy's agent could not be built: what it said in place of a reply.
    broken: bool,
    tools: HashMap<String, Tool>,
    assistant: Option<String>,
    messages: u64,
    /// What `agy models` is run with: the launch's own environment, its home
    /// found as `$HOME/.gemini` (adapters/gemini.rs).
    catalog_env: BTreeMap<String, String>,
    env_remove: Vec<String>,
    /// The models `agy models` listed, offered until a conversation opens
    /// and says its own.
    listed: Option<Vec<Value>>,
}

/// The message the background `agy models` run sends the conversation.
const LISTED: &str = "tendly/models";

/// How the `agy models` probe is started: the session's own program, resolved
/// by the one launcher every client start uses. A probe that execs the file
/// itself cannot run an `.mjs` client or an npm shim on Windows, where the
/// platform has no shebang to fall back on.
fn models_command(program: &str) -> std::io::Result<(String, Vec<String>)> {
    crate::bridge::client_program(program, &["models".to_owned()])
}

impl Gemini {
    fn session(&self) -> Option<String> {
        self.core.native_session_id.clone()
    }
    fn report(&mut self) {
        let models = session_models(&self.options, &self.variants).or_else(|| self.listed.clone());
        let (model, effort) = (self.model.clone(), self.effort.clone());
        if let Some(mode) = &self.mode {
            self.core.permission_mode = Some(mode.clone());
        }
        self.core
            .settings(models.as_deref(), model.as_deref(), effort.as_deref());
    }
    /// What agy says a conversation runs with, from a `session/new`,
    /// `session/resume` or a changed option.
    fn adopt(&mut self, result: &Value) {
        if let Some(options) = result.get("configOptions").and_then(Value::as_array) {
            self.options = options.clone();
            // A choice not yet applied stays the one to apply.
            if !self.pending_model {
                self.model = current(options, "model").or(self.model.take());
                self.effort = current(options, "thought_level").or(self.effort.take());
            }
            if let Some(mode) = current(options, "mode").as_deref().and_then(tendly_mode)
                && !self.pending_mode
                && !self.gated_brain
                && self.mode.as_deref() != Some("danger")
            {
                self.mode = Some(mode.to_owned());
            }
        }
        if let Some(models) = result
            .pointer("/models/availableModels")
            .and_then(Value::as_array)
        {
            self.variants = models
                .iter()
                .filter_map(|m| m.get("modelId").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
        }
    }
    fn announce(&mut self) {
        let session = self.session();
        let mut commands = self.commands.clone();
        commands.extend(clear_command());
        self.core.announce(session.as_deref(), Some(commands));
    }

    // -- starting --

    fn open(&mut self, init: ChatInit, gemini_dir: Option<String>) {
        if !valid_init(&init) {
            self.core.raw_error("Invalid native chat initialization.");
            self.shutdown();
            return;
        }
        match std::fs::metadata(&init.cwd) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                self.core.raw_error("Chat workspace is not a directory.");
                self.shutdown();
                return;
            }
            Err(_) => {
                let message = format!("ENOENT: no such file or directory, stat '{}'", init.cwd);
                self.core.raw_error(&message);
                self.shutdown();
                return;
            }
        }
        self.launch = match gemini_launch(&init, gemini_dir.as_deref()) {
            Ok(launch) => launch,
            Err(message) => {
                self.core.raw_error(&message);
                self.shutdown();
                return;
            }
        };
        self.full_trust = init.full_trust;
        self.read_only_review = init.read_only_review;
        self.gated_brain = init.gated_brain;
        if self.gated_brain && self.tools_server.is_empty() {
            self.core
                .raw_error("Antigravity cannot start as the super agent without Tendly MCP tools.");
            self.shutdown();
            return;
        }
        self.model = self.launch.model.clone();
        self.effort = self.launch.effort.clone();
        self.pending_model = self.model.is_some() || self.effort.is_some();
        if let Some(mode) = self.launch.mode.as_deref().and_then(tendly_mode) {
            self.mode = Some(mode.to_owned());
            self.pending_mode = true;
        } else if self.launch.mode.as_deref() == Some("auto")
            || self
                .launch
                .args
                .iter()
                .any(|a| a == "--dangerously-skip-permissions")
        {
            self.mode = Some("danger".to_owned());
            self.pending_mode = true;
        }
        self.core.cwd = init.cwd.clone();
        self.program = init.program.clone();
        self.core.initializing = true;
        let (program, args) = (self.program.clone(), self.launch.args.clone());
        if self.core.spawn(&program, &args).is_err() {
            self.core.waiting(Then::Initialize);
            self.failure("Could not launch the configured native client.");
            return;
        }
        self.list_models();
        self.rpc(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                "clientInfo": {"name": "tendly", "title": "Tendly", "version": env!("CARGO_PKG_VERSION")},
            }),
            Then::Initialize,
            false,
        );
    }
    /// A conversation opens only with the first message, so that a chat left
    /// empty leaves nothing in agy's history; until then the model and depth
    /// chips are offered what `agy models` lists, which opens nothing either.
    fn list_models(&self) {
        let Ok((program, args)) = models_command(&self.program) else {
            return;
        };
        let mut command = tokio::process::Command::new(program);
        command
            .args(&args)
            .current_dir(&self.core.cwd)
            .envs(&self.catalog_env)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        for key in self
            .env_remove
            .iter()
            .cloned()
            .chain(crate::bridge::tendly_secrets())
        {
            command.env_remove(key);
        }
        let inputs = self.core.inputs.clone();
        tokio::spawn(async move {
            let run = tokio::time::timeout(std::time::Duration::from_secs(30), command.output());
            let Ok(Ok(output)) = run.await else {
                return;
            };
            if output.status.success() && output.stdout.len() <= 1024 * 1024 {
                let text = String::from_utf8_lossy(&output.stdout).into_owned();
                let _ = inputs.send(crate::native_chat::Input::Native(json!({ LISTED: text })));
            }
        });
    }
    /// What `agy models` listed: the models, and the one a new conversation
    /// starts on, unless the launch or the person chose another.
    fn listed_models(&mut self, output: &str) {
        let rows: Vec<Value> = crate::adapters::gemini::parse_model_list(output)
            .into_iter()
            .map(|row| {
                let mut entry = json!({"id": row["id"], "name": row["display_name"]});
                if row["supportedReasoningEfforts"]
                    .as_array()
                    .is_some_and(|e| !e.is_empty())
                {
                    entry["efforts"] = row["supportedReasoningEfforts"].clone();
                }
                entry
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        self.listed = Some(rows);
        if self.model.is_none()
            && let Some((model, effort)) = crate::adapters::gemini::listed_default(output)
        {
            self.model = Some(model);
            if self.effort.is_none() {
                self.effort = effort;
            }
        }
        self.report();
    }
    fn started(&mut self) {
        self.core.initializing = false;
        self.core.initialized = true;
        self.announce();
        self.report();
    }

    // -- turns --

    fn send_message(&mut self, id: String, content: String) {
        let clear = is_clear(&content);
        let Some(turn) = self.core.begin(id, &content) else {
            return;
        };
        if clear {
            self.clear(turn);
        } else {
            self.run_turn(turn, content);
        }
    }
    /// `/clear`: a new conversation with the same settings. With none open
    /// yet there is nothing to drop but the view.
    fn clear(&mut self, turn: usize) {
        self.launch.resume = None;
        if self.session().is_none() {
            self.core.replaced(None, Some(clear_command()));
            self.core.finish("completed");
            return;
        }
        let params = self.session_params(true);
        self.rpc("session/new", params, Then::Clear { turn }, false);
    }
    /// What a conversation opens with: its directory, Tendly's tools and, for
    /// a new one, the role. A resumed conversation keeps the role it began
    /// with; agy would add a second rather than replace it.
    fn session_params(&self, new: bool) -> Value {
        let mut params = json!({"cwd": self.core.cwd, "mcpServers": self.tools_server});
        if new && let Some(prompt) = &self.launch.role_prompt {
            params["_meta"] = json!({"antigravity": {"systemPrompt": {"append": prompt}}});
        }
        params
    }
    fn run_turn(&mut self, turn: usize, content: String) {
        if self.session().is_some() {
            return self.prepare(turn, content);
        }
        let resume = self.launch.resume.clone();
        let mut params = self.session_params(resume.is_none());
        let method = match resume {
            Some(resume) => {
                params["sessionId"] = json!(resume);
                "session/resume"
            }
            None => "session/new",
        };
        self.rpc(method, params, Then::Open { turn, content }, false);
    }
    /// The settings chosen since the conversation last heard of them, one
    /// after another, then the turn.
    fn prepare(&mut self, turn: usize, content: String) {
        let mut steps = Vec::new();
        let session = self.session();
        if std::mem::take(&mut self.pending_model) {
            if let Some(model) = &self.model {
                steps.push((
                    "session/set_config_option",
                    json!({"sessionId": session, "configId": "model", "value": model}),
                ));
            }
            if let Some(effort) = &self.effort
                && option(&self.options, "thought_level").is_some()
            {
                steps.push((
                    "session/set_config_option",
                    json!({"sessionId": session, "configId": "thought_level", "value": effort}),
                ));
            }
        }
        if std::mem::take(&mut self.pending_mode)
            && let Some(mode) = self.mode.as_deref().and_then(agy_mode)
        {
            steps.push((
                "session/set_mode",
                json!({"sessionId": session, "modeId": mode}),
            ));
        }
        self.step(turn, content, steps);
    }
    fn step(&mut self, turn: usize, content: String, mut rest: Vec<(&'static str, Value)>) {
        if rest.is_empty() {
            return self.prompt(turn, content);
        }
        let (method, params) = rest.remove(0);
        self.rpc(
            method,
            params,
            Then::Step {
                method,
                turn,
                content,
                rest,
            },
            false,
        );
    }
    fn prompt(&mut self, turn: usize, content: String) {
        if self.core.active != Some(turn) {
            return;
        }
        if self.core.turns[turn].interrupted {
            self.core.finish("interrupted");
            return;
        }
        // Messages written while the conversation was still opening go with
        // the turn's own.
        let mut content = content;
        for written in std::mem::take(&mut self.deferred) {
            content.push_str("\n\n");
            content.push_str(&written.content);
        }
        self.joined.clear();
        self.steered = None;
        self.declined.clear();
        self.replied = false;
        self.broken = false;
        self.assistant = None;
        match self.send_prompt(&content) {
            Ok(id) => self.prompt = Some((id, turn)),
            Err(message) => self.turn_failed(turn, message),
        }
    }
    fn send_prompt(&mut self, content: &str) -> Result<String, &'static str> {
        self.prompts += 1;
        let id = format!("gemini-prompt-{}", self.prompts);
        let params = json!({
            "sessionId": self.session(),
            "prompt": [{"type": "text", "text": content}],
        });
        self.core.send(acp_frame(&id, "session/prompt", params))?;
        Ok(id)
    }
    /// A prompt of the running turn answered. The latest one ends the turn;
    /// an earlier one was joined by a later prompt and the turn goes on. A
    /// later prompt agy refuses goes as the next turn instead.
    fn answered(&mut self, id: &str, result: Result<Value, String>) {
        if let Some(at) = self.joined.iter().position(|joined| joined == id) {
            self.joined.remove(at);
            if let Ok(result) = &result {
                self.turn_usage(result);
            }
            return;
        }
        let Some((latest, turn)) = self.prompt.clone() else {
            return;
        };
        if latest != id {
            return;
        }
        if result.is_err()
            && let Some(earlier) = self.joined.pop()
        {
            self.prompt = Some((earlier, turn));
            if let Some(written) = self.steered.take() {
                self.core.error(
                    "Antigravity did not take the message into the running turn; it goes as the next turn.",
                );
                self.deferred.push(written);
            }
            return;
        }
        self.ended(turn, result);
    }
    fn turn_usage(&mut self, result: &Value) {
        if let Some(usage) = result.get("usage") {
            let input = count(usage.get("inputTokens"));
            let output = count(usage.get("outputTokens")) + count(usage.get("thoughtTokens"));
            let cached = count(usage.get("cachedReadTokens"));
            if input != 0 || output != 0 {
                self.core.emit(
                    json!({"type":"usage","turn":{"input":input,"output":output,"cached":cached}}),
                );
            }
        }
    }
    fn turn_failed(&mut self, turn: usize, message: &str) {
        self.joined.clear();
        if let Some(written) = self.steered.take() {
            self.deferred.push(written);
        }
        if self.core.active == Some(turn) {
            self.core.error(&explain(message));
            let status = if self.core.turns[turn].interrupted {
                "interrupted"
            } else {
                "failed"
            };
            self.core.finish(status);
        }
        self.continue_deferred();
    }
    /// The turn's `session/prompt` answered: the turn is over.
    fn ended(&mut self, turn: usize, result: Result<Value, String>) {
        self.prompt = None;
        self.joined.clear();
        self.steered = None;
        self.assistant = None;
        let result = match result {
            Ok(result) => result,
            Err(message) => return self.turn_failed(turn, &message),
        };
        if self.core.active != Some(turn) {
            return;
        }
        self.turn_usage(&result);
        let status = match result.get("stopReason").and_then(Value::as_str) {
            Some("cancelled") => "interrupted",
            _ if self.core.turns[turn].interrupted => "interrupted",
            Some("refusal") => {
                self.core
                    .error("Antigravity declined to answer this message.");
                "failed"
            }
            _ if self.broken => "failed",
            _ => "completed",
        };
        // agy ends the turn the moment a tool is declined, with nothing said:
        // say why rather than leave an empty turn.
        if status == "completed" && !self.replied && !self.declined.is_empty() {
            let names: Vec<&str> = self
                .declined
                .iter()
                .map(|(_, name)| name.as_str())
                .collect();
            self.core.error(&format!(
                "Tendly declined {} for the super agent, which may use only Tendly's own tools; Antigravity then ended the turn without a reply.",
                names.join(", ")
            ));
        }
        self.declined.clear();
        self.core.finish(status);
        if status == "interrupted" {
            self.deferred.clear();
        } else {
            self.continue_deferred();
        }
    }
    /// A message for the running turn: another prompt, which agy joins to
    /// it. Before the turn's own prompt is out it waits and goes with it.
    fn steer_turn(&mut self, id: String, content: String) {
        if self.core.active.is_none() {
            return self.send_message(id, content);
        }
        if !self.core.accept_steer(&id, &content) {
            return;
        }
        let Some((previous, turn)) = self.prompt.clone() else {
            self.deferred.push(Written { id, content });
            return;
        };
        match self.send_prompt(&content) {
            Ok(prompt) => {
                self.joined.push(previous);
                self.prompt = Some((prompt, turn));
                self.steered = Some(Written { id, content });
                // What follows answers the new message.
                self.assistant = None;
            }
            Err(_) => self.deferred.push(Written { id, content }),
        }
    }
    /// Messages written while a turn ran, together, as the next turn.
    fn continue_deferred(&mut self) {
        if self.core.active.is_some() || self.deferred.is_empty() {
            return;
        }
        let list = std::mem::take(&mut self.deferred);
        let id = list[0].id.clone();
        let turn = self.core.open_turn(id.clone());
        self.core
            .emit(json!({"type":"turn","id":id,"status":"running"}));
        let content = list
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        self.run_turn(turn, content);
    }
    fn interrupt_turn(&mut self) {
        let Some(turn) = self.core.active else {
            return;
        };
        self.core.turns[turn].interrupted = true;
        self.deferred.clear();
        self.cancel_approvals();
        if self.prompt.is_some()
            && let Some(session) = self.session()
        {
            let cancel =
                json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}});
            if self.core.send(cancel).is_err() {
                self.core.error("Antigravity could not be asked to stop.");
            }
        }
    }

    // -- settings --

    fn choose_model(&mut self, model: Option<String>, effort: Option<String>) {
        if self.core.active.is_some() {
            self.core
                .raw_error("Wait for the current turn to finish before changing the model.");
            return;
        }
        if let Some(model) = model {
            // A depth belongs to a model: one the new model is not offered
            // at is left to agy.
            self.model = Some(model);
        }
        if let Some(effort) = effort {
            self.effort = Some(effort);
        }
        self.pending_model = true;
        self.apply_now();
        self.report();
    }
    fn choose_permission(&mut self, mode: String) {
        if self.read_only_review || self.gated_brain || agy_mode(&mode).is_none() {
            self.core.raw_error("Unsupported permission mode.");
            return;
        }
        self.mode = Some(mode);
        self.pending_mode = true;
        if self.core.active.is_none() {
            self.apply_now();
        }
        self.report();
    }
    /// Settings changed between turns reach an open conversation at once.
    fn apply_now(&mut self) {
        let Some(session) = self.session() else {
            return;
        };
        if std::mem::take(&mut self.pending_model) {
            if let Some(model) = self.model.clone() {
                self.rpc(
                    "session/set_config_option",
                    json!({"sessionId": session, "configId": "model", "value": model}),
                    Then::Setting,
                    false,
                );
            }
            if let Some(effort) = self.effort.clone()
                && option(&self.options, "thought_level").is_some()
            {
                self.rpc(
                    "session/set_config_option",
                    json!({"sessionId": session, "configId": "thought_level", "value": effort}),
                    Then::Setting,
                    false,
                );
            }
        }
        if std::mem::take(&mut self.pending_mode)
            && let Some(mode) = self.mode.as_deref().and_then(agy_mode)
        {
            self.rpc(
                "session/set_mode",
                json!({"sessionId": session, "modeId": mode}),
                Then::Setting,
                false,
            );
        }
    }

    // -- answers --

    fn after(&mut self, then: Then, result: Result<Value, String>) {
        match then {
            Then::Initialize => match result {
                // The brain is told its role only through this; an agy that no
                // longer says it takes one is not started as the brain.
                Ok(result)
                    if self.launch.role_prompt.is_some()
                        && result
                            .pointer("/agentCapabilities/_meta/antigravity/systemPrompt/append")
                            .and_then(Value::as_bool)
                            != Some(true) =>
                {
                    self.core.initializing = false;
                    self.core.raw_error(
                        "This version of Antigravity does not take a system prompt (agentCapabilities._meta.antigravity.systemPrompt.append), so it cannot be told it is the super agent. Update agy, or use Claude Code or Codex as the brain.",
                    );
                    self.shutdown();
                }
                Ok(_) if self.api_key => self.rpc(
                    "authenticate",
                    json!({"methodId": "gemini-api-key"}),
                    Then::Authenticate,
                    false,
                ),
                Ok(_) => self.started(),
                Err(message) => {
                    self.core.initializing = false;
                    self.core.raw_error(&message);
                    self.shutdown();
                }
            },
            Then::Authenticate => match result {
                Ok(_) => self.started(),
                Err(message) => {
                    self.core.initializing = false;
                    self.core
                        .raw_error(&format!("{message} Check the profile's Gemini API key."));
                    self.shutdown();
                }
            },
            Then::Open { turn, content } => {
                let result = match result {
                    Ok(result) => result,
                    Err(message) => return self.turn_failed(turn, &message),
                };
                let id = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| self.launch.resume.clone())
                    .filter(|id| native_id(id));
                let Some(id) = id else {
                    return self
                        .turn_failed(turn, "Antigravity did not return a usable conversation ID.");
                };
                self.core.native_session_id = Some(id);
                self.adopt(&result);
                self.announce();
                self.report();
                self.prepare(turn, content);
            }
            Then::Step {
                method,
                turn,
                content,
                rest,
            } => {
                match result {
                    Ok(result) => self.adopt(&result),
                    Err(message) if self.gated_brain && method == "session/set_mode" => {
                        return self.brain_mode_failed(&message);
                    }
                    Err(message) => self.core.error(&message),
                }
                self.step(turn, content, rest);
            }
            Then::Clear { turn } => {
                let id = match result {
                    Ok(result) => {
                        self.adopt(&result);
                        result
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .filter(|id| native_id(id))
                            .map(str::to_owned)
                    }
                    Err(message) => return self.turn_failed(turn, &message),
                };
                let Some(id) = id else {
                    return self
                        .turn_failed(turn, "Antigravity did not return a usable conversation ID.");
                };
                let mut commands = self.commands.clone();
                commands.extend(clear_command());
                self.core.replaced(Some(&id), Some(commands));
                self.pending_model = self.model.is_some();
                self.pending_mode = self.mode.is_some();
                self.apply_now();
                self.report();
                if self.core.active == Some(turn) {
                    self.core.finish("completed");
                }
                self.continue_deferred();
            }
            setting @ (Then::Setting | Then::RestoreBrainMode) => match result {
                Ok(result) => {
                    self.adopt(&result);
                    self.report();
                }
                Err(message) if matches!(setting, Then::RestoreBrainMode) => {
                    self.brain_mode_failed(&message);
                }
                Err(message) => self.core.error(&message),
            },
        }
    }

    fn on_message(&mut self, message: Value) {
        if !message.is_object() {
            return;
        }
        if let Some(output) = message.get(LISTED).and_then(Value::as_str) {
            // A conversation already open has said its own models.
            if self.options.is_empty() {
                let output = output.to_owned();
                self.listed_models(&output);
            }
            return;
        }
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        if !method.is_empty() && message.get("id").is_some() {
            return self.request(&message);
        }
        if method.is_empty() {
            // One of the running turn's prompts, answered.
            let Some(id) = message.get("id").and_then(Value::as_str) else {
                return;
            };
            let ours = self.prompt.as_ref().is_some_and(|(latest, _)| latest == id)
                || self.joined.iter().any(|joined| joined == id);
            if ours {
                let result = match acp_reply(&message) {
                    Some((_, Ok(result))) => Ok(result),
                    Some((_, Err(stated))) => Err(format!(
                        "Antigravity refused: {}",
                        clip(stated.as_str().unwrap_or("the turn failed"), 400)
                    )),
                    None => Ok(Value::Null),
                };
                let id = id.to_owned();
                self.answered(&id, result);
            }
            return;
        }
        if method != "session/update" {
            return;
        }
        let Some(params) = message.get("params") else {
            return;
        };
        if let (Some(from), Some(current)) = (
            params.get("sessionId").and_then(Value::as_str),
            self.core.native_session_id.as_deref(),
        ) && from != current
        {
            return;
        }
        let Some(update) = params.get("update") else {
            return;
        };
        self.update(update);
    }

    fn update(&mut self, update: &Value) {
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("available_commands_update") => {
                let names: Vec<String> = update
                    .get("availableCommands")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|c| c.get("name").and_then(Value::as_str))
                            .filter(|name| *name != "clear")
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if names != self.commands {
                    self.commands = names;
                    self.announce();
                }
            }
            Some("config_option_update") => {
                self.adopt(update);
                self.report();
                let mode = current(&self.options, "mode");
                self.hold_brain_mode(mode.as_deref());
            }
            Some("current_mode_update") => {
                let agy = update.get("currentModeId").and_then(Value::as_str);
                if let Some(mode) = agy.and_then(tendly_mode)
                    && self.mode.as_deref() != Some("danger")
                    && !self.gated_brain
                {
                    self.mode = Some(mode.to_owned());
                    self.report();
                }
                self.hold_brain_mode(agy);
            }
            Some("usage_update") => {
                self.core
                    .usage(None, update.get("used"), update.get("size"));
            }
            _ if self.core.active.is_none() => {}
            Some("agent_message_chunk") => {
                let Some(text) = update.pointer("/content/text").and_then(Value::as_str) else {
                    return;
                };
                // Said in place of a reply, with the turn still ending as if
                // it went well.
                if self.assistant.is_none() && text.trim_start().starts_with(BROKEN_AGENT) {
                    self.broken = true;
                    self.core.error(&format!(
                        "Antigravity could not start its agent: {}",
                        clip(text.trim(), 400)
                    ));
                    return;
                }
                if !text.trim().is_empty() {
                    self.replied = true;
                }
                let id = match &self.assistant {
                    Some(id) => id.clone(),
                    None => {
                        self.messages += 1;
                        let id = format!("gemini-assistant-{}", self.messages);
                        self.assistant = Some(id.clone());
                        id
                    }
                };
                let text = clip(text, MAX_TEXT);
                self.core.emit(
                    json!({"type":"message","id":id,"role":"assistant","text":text,"delta":true}),
                );
            }
            Some("tool_call" | "tool_call_update") => self.tool(update),
            Some("plan") => {
                let text = update
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(|e| {
                                let done =
                                    e.get("status").and_then(Value::as_str) == Some("completed");
                                let step = e.get("content").and_then(Value::as_str)?;
                                Some(format!("{} {step}", if done { "[x]" } else { "[ ]" }))
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                let id = format!("gemini-plan-{}", self.core.turns.len());
                self.core.emit(json!({"type":"tool","id":id,"name":"Plan","status":"completed","text":clip(&text, MAX_TEXT)}));
            }
            _ => {}
        }
    }

    /// A tool call, or news of one: shown with what it was asked to do and,
    /// once done, what came of it.
    fn tool(&mut self, update: &Value) {
        let Some(id) = update.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        // What follows a tool is a new message, not more of the one before.
        self.assistant = None;
        let mut tool = self.tools.get(id).cloned().unwrap_or_default();
        let kind = match update.get("kind").and_then(Value::as_str) {
            Some("execute") => Some("Command"),
            Some("edit") => Some("Edit"),
            Some("read") => Some("Read"),
            Some("search") => Some("Search"),
            Some("fetch") => Some("Fetch"),
            Some("delete") => Some("Delete"),
            Some("move") => Some("Move"),
            _ => None,
        };
        if let Some(name) = kind.or_else(|| {
            [update.get("title"), update.get("name")]
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find(|name| !name.trim().is_empty())
        }) {
            tool.name = clip(name, 256);
        }
        if tool.name.is_empty() {
            tool.name = "Antigravity tool".into();
        }
        let described = describe(update);
        if !described.is_empty() {
            tool.text = clip(&described, MAX_TEXT);
        }
        if self.declined.iter().any(|(declined, _)| declined == id)
            && !tool.text.starts_with(DECLINED)
        {
            tool.text = clip(&format!("{DECLINED}\n{}", tool.text), MAX_TEXT);
        }
        let status = match update.get("status").and_then(Value::as_str) {
            Some("completed") => "completed",
            Some("failed") => "failed",
            _ => "running",
        };
        self.core
            .emit(json!({"type":"tool","id":id,"name":tool.name,"status":status,"text":tool.text}));
        if status == "running" {
            self.tools.insert(id.to_owned(), tool);
            if self.tools.len() > 512 {
                self.tools.clear();
            }
        } else {
            self.tools.remove(id);
        }
    }

    /// The brain stays in agy's `default` mode, where it asks before each
    /// tool: agy or its model switching away from it is switched back.
    fn hold_brain_mode(&mut self, agy: Option<&str>) {
        if !self.gated_brain || agy.is_none_or(|mode| mode == "default") {
            return;
        }
        if let Some(session) = self.session() {
            self.rpc(
                "session/set_mode",
                json!({"sessionId": session, "modeId": "default"}),
                Then::RestoreBrainMode,
                false,
            );
        }
    }

    fn brain_mode_failed(&mut self, message: &str) {
        self.fatal(&format!(
            "Antigravity could not enforce the super agent's default permission mode. The session was stopped. {message}"
        ));
    }

    /// The brain's answer to what agy asks: Tendly's own tools are allowed,
    /// every other is declined, and nothing reaches the person. A question
    /// agy would put to the person is declined too: the brain asks in its
    /// reply.
    fn brain_request(&mut self, id: &Value, method: &str, params: &Value, ours: bool) {
        if method == "elicitation/create" {
            let _ = self
                .core
                .send(json!({"jsonrpc":"2.0","id":id,"result":{"action":"decline"}}));
            return;
        }
        if method != "session/request_permission" {
            let reply = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Tendly does not offer this to Antigravity."}});
            let _ = self.core.send(reply);
            return;
        }
        let call = params.get("toolCall").cloned().unwrap_or_default();
        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
        let allowed = ours && brain_allows(name);
        let wanted: &[&str] = if allowed {
            &["allow_once", "allow_always"]
        } else {
            &["reject_once", "reject_always"]
        };
        let option = wanted.iter().find_map(|kind| {
            params
                .get("options")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
                .and_then(|o| o.get("optionId").cloned())
        });
        let reply = match option {
            Some(option) => {
                json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"selected","optionId":option}}})
            }
            None => cancelled(id),
        };
        let _ = self.core.send(reply);
        if allowed {
            return;
        }
        let shown = [call.get("name"), call.get("title")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|name| !name.trim().is_empty())
            .map_or_else(|| "a tool".to_owned(), |name| clip(name, 120));
        let Some(tool) = call.get("toolCallId").and_then(Value::as_str) else {
            self.declined.push((String::new(), shown));
            return;
        };
        self.declined.push((tool.to_owned(), shown));
        self.replied = false;
        if self.core.active.is_some() {
            let mut update = call.clone();
            update["status"] = json!("failed");
            self.tool(&update);
        }
    }

    /// A request agy makes of Tendly: a permission it needs, shown as an
    /// approval; anything else it cannot be given here.
    fn request(&mut self, message: &Value) {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or_default();
        let named = params.get("sessionId").and_then(Value::as_str);
        let ours = named == self.core.native_session_id.as_deref();
        if self.gated_brain {
            // A request that names no conversation is still the one the brain
            // runs: declining Tendly's own tools would stop it working.
            return self.brain_request(&id, method, &params, ours || named.is_none());
        }
        if method != "session/request_permission" {
            let reply = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Tendly does not offer this to Antigravity."}});
            let _ = self.core.send(reply);
            return;
        }
        if self.read_only_review || !ours || self.core.active.is_none() {
            let _ = self.core.send(cancelled(&id));
            return;
        }
        let mut options: HashMap<&'static str, String> = HashMap::new();
        for offered in params
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(kind), Some(option)) = (
                offered.get("kind").and_then(Value::as_str),
                offered.get("optionId").and_then(Value::as_str),
            ) else {
                continue;
            };
            let decision = match kind {
                "allow_once" => "accept",
                "allow_always" => "accept_session",
                "reject_once" => "decline",
                "reject_always" if !options.contains_key("decline") => "decline",
                _ => continue,
            };
            options.entry(decision).or_insert_with(|| option.to_owned());
        }
        if !options.contains_key("accept") && !options.contains_key("accept_session") {
            let _ = self.core.send(cancelled(&id));
            return;
        }
        let responder = Responder { id, options };
        // A `danger` profile runs agy without asking. A fully trusted worker
        // runs in agy's auto mode instead, and still surfaces any permission
        // request the client insists on sending.
        if !self.full_trust && self.mode.as_deref() == Some("danger") {
            let decision = if responder.options.contains_key("accept_session") {
                Decision::AcceptSession
            } else {
                Decision::Accept
            };
            let _ = self.answer_request(&responder, decision);
            return;
        }
        let call = params.get("toolCall").cloned().unwrap_or_default();
        let kind = call.get("kind").and_then(Value::as_str).unwrap_or("");
        let command = call
            .pointer("/rawInput/CommandLine")
            .or_else(|| call.pointer("/rawInput/command"))
            .cloned();
        let mut paths: Vec<Value> = call
            .get("locations")
            .and_then(Value::as_array)
            .map(|l| l.iter().filter_map(|l| l.get("path").cloned()).collect())
            .unwrap_or_default();
        if let Some(cwd) = call.pointer("/rawInput/Cwd").cloned() {
            paths.push(cwd);
        }
        let access = match kind {
            "execute" => "execute",
            "edit" | "delete" | "move" => "write",
            "fetch" => "network",
            _ => "read",
        };
        let title = match kind {
            "execute" => "Approve native command",
            "edit" | "delete" | "move" => "Approve native file changes",
            _ => "Approve native tool",
        };
        let mut body = Map::new();
        if let Some(name) = call.get("title").filter(|t| t.is_string()) {
            body.insert("tool".into(), name.clone());
        }
        if let Some(input) = call.get("rawInput") {
            body.insert("input".into(), input.clone());
        }
        let text = stringify(&Value::Object(body));
        let mut choices: Vec<&str> = ["accept", "accept_session", "decline"]
            .into_iter()
            .filter(|c| responder.options.contains_key(c))
            .collect();
        choices.push("cancel");
        let mut description = Map::new();
        description.insert("title".into(), json!(title));
        description.insert("text".into(), json!(clip(&text, MAX_TEXT)));
        description.insert("choices".into(), json!(choices));
        let cwd = self.core.cwd.clone();
        if let Some(scope) = approval_scope(&cwd, Some(access), &paths, command.as_ref()) {
            description.insert("scope".into(), scope);
        }
        let key = format!("acp:{}", stringify(&responder.id));
        // A fully trusted worker has nobody at its client to answer this: agy's
        // auto mode should not ask, and when it does, Tendly grants it.
        if self.full_trust {
            return self.auto_approve(description, responder, Decision::Accept);
        }
        self.approval(key, description, responder);
    }

    fn answer_request(&mut self, responder: &Responder, decision: Decision) -> Result<(), ()> {
        let chosen = match decision {
            Decision::Accept => responder
                .options
                .get("accept")
                .or_else(|| responder.options.get("accept_session")),
            Decision::AcceptSession => responder
                .options
                .get("accept_session")
                .or_else(|| responder.options.get("accept")),
            Decision::Decline => responder.options.get("decline"),
            Decision::Cancel => None,
        };
        let reply = match chosen {
            Some(option) => {
                json!({"jsonrpc":"2.0","id":responder.id,"result":{"outcome":{"outcome":"selected","optionId":option}}})
            }
            None => cancelled(&responder.id),
        };
        self.core.send(reply).map_err(|_| ())
    }
}

/// What the tool row of a call Tendly declined for the brain starts with.
const DECLINED: &str = "Declined by Tendly: the super agent may use only Tendly's own tools.";

/// Whether the brain may run a tool agy asks about: one of Tendly's own,
/// named by agy as `mcp_tendly_<tool>`.
fn brain_allows(name: &str) -> bool {
    name.strip_prefix(TENDLY_TOOL)
        .is_some_and(|tool| !tool.is_empty())
}

fn cancelled(id: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
}

/// What a tool call is doing, as the chat shows it: the command and its
/// output, the files an edit touches and how, or what it was given.
fn describe(update: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    let input = update.get("rawInput");
    if let Some(command) = input
        .and_then(|i| i.get("CommandLine").or_else(|| i.get("command")))
        .and_then(Value::as_str)
    {
        parts.push(format!("$ {command}"));
    }
    for item in update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("diff") => {
                let path = item.get("path").and_then(Value::as_str).unwrap_or("");
                let new = item.get("newText").and_then(Value::as_str).unwrap_or("");
                parts.push(format!("{path}\n{new}"));
            }
            Some("content") => {
                if let Some(text) = item.pointer("/content/text").and_then(Value::as_str) {
                    parts.push(text.to_owned());
                }
            }
            _ => {}
        }
    }
    if let Some(output) = update.pointer("/rawOutput/output").and_then(Value::as_str) {
        parts.push(output.to_owned());
    }
    if parts.is_empty() {
        let paths = update
            .get("locations")
            .and_then(Value::as_array)
            .map(|l| {
                l.iter()
                    .filter_map(|l| l.get("path").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|paths| !paths.is_empty());
        let shown = paths.or_else(|| {
            input
                .filter(|i| i.as_object().is_some_and(|o| !o.is_empty()))
                .map(stringify)
        });
        parts.extend(shown);
    }
    parts.join("\n")
}

/// agy's refusals, with what to do about the one that means no sign-in.
fn explain(message: &str) -> String {
    if message.contains("Authentication required") {
        format!(
            "{message}. This Antigravity account is not signed in: run the sign-in command shown for it under Settings → Accounts."
        )
    } else {
        message.to_owned()
    }
}

/// Gemini, run in this process (see the module documentation).
pub fn adapter(env: &BTreeMap<String, String>, env_remove: &[String]) -> NativeAdapter {
    // agy acp is told its home with --gemini-dir: the home a terminal launch
    // is given to find it there (adapters/gemini.rs) is not this one's, and
    // the commands it runs keep the person's own.
    let gemini_dir = env.get(GEMINI_DIR).cloned();
    let catalog_env = env.clone();
    let mut env = env.clone();
    if gemini_dir.is_some() {
        env.remove("HOME");
    }
    let tools_server = tendly_tools(&env);
    let api_key = env.get("GEMINI_API_KEY").is_some_and(|k| !k.is_empty());
    NativeAdapter::new(
        &env,
        env_remove,
        Protocol {
            frame: acp_frame,
            reply: acp_reply,
            client_name: "Antigravity",
            exited: "Antigravity (agy acp) exited.",
            permission_modes: Some(&["ask", "plan", "accept_edits", "danger"]),
        },
        |core| Gemini {
            full_trust: false,
            read_only_review: false,
            gated_brain: false,
            core,
            program: String::new(),
            gemini_dir,
            launch: Launch::default(),
            tools_server,
            api_key,
            options: Vec::new(),
            variants: Vec::new(),
            model: None,
            effort: None,
            mode: None,
            pending_model: false,
            pending_mode: false,
            commands: Vec::new(),
            prompt: None,
            joined: Vec::new(),
            steered: None,
            prompts: 0,
            deferred: Vec::new(),
            declined: Vec::new(),
            replied: false,
            broken: false,
            tools: HashMap::new(),
            assistant: None,
            messages: 0,
            catalog_env,
            env_remove: env_remove.to_vec(),
            listed: None,
        },
    )
}

impl NativeClient for Gemini {
    type Then = Then;
    type Responder = Responder;
    type Turn = ();
    fn core(&mut self) -> &mut Core<Then, Responder, ()> {
        &mut self.core
    }
    fn start(&mut self, init: ChatInit) {
        let dir = self.gemini_dir.clone();
        self.open(init, dir);
    }
    fn message(&mut self, id: String, content: String) {
        self.send_message(id, content);
    }
    fn steer(&mut self, id: String, content: String) {
        self.steer_turn(id, content);
    }
    fn interrupt(&mut self) {
        self.interrupt_turn();
    }
    fn select_model(&mut self, model: Option<String>, effort: Option<String>) {
        self.choose_model(model, effort);
    }
    fn set_permission_mode(&mut self, mode: String) {
        self.choose_permission(mode);
    }
    fn notification(&mut self, message: Value) {
        self.on_message(message);
    }
    fn settle(&mut self, then: Then, result: Result<Value, String>) {
        self.after(then, result);
    }
    fn respond(
        &mut self,
        responder: &Responder,
        decision: Decision,
        _answers: &Answers,
    ) -> Result<(), ()> {
        self.answer_request(responder, decision)
    }
    fn responder(&mut self, key: &str) -> Option<Responder> {
        self.core
            .approvals
            .get(key)
            .map(|pending| pending.responder.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init(args: &[&str], resume: Option<&str>) -> ChatInit {
        ChatInit {
            read_only_review: false,
            gated_brain: false,
            full_trust: false,
            provider: "gemini".into(),
            program: "agy".into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            cwd: "/work".into(),
            resume_id: resume.map(str::to_owned),
        }
    }

    #[test]
    fn the_models_probe_runs_agy_through_the_launcher_every_start_uses() {
        // The fixture is a `.mjs` script, like a client that ships as one. Asking
        // it for models the way the probe does must go through
        // `bridge::client_program`, which is what turns a script or an npm shim
        // into a Node run where the platform cannot exec it (Windows), and then
        // must actually list models there too.
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/native-bridge/fixtures/agy-cli.mjs");
        crate::bridge::launches::reset();
        let (program, args) = models_command(&fixture.to_string_lossy()[..]).expect("launched");
        assert_eq!(
            crate::bridge::launches::count(),
            1,
            "the probe must resolve `agy` instead of exec'ing it itself"
        );
        // The probe's own argument always comes last; what precedes it is the
        // launcher's business. On Unix the client file is the program, and on
        // Windows — where nothing can exec a `.mjs` — the script leads a Node
        // run instead. Asserting exactly `["models"]` here would only describe
        // Unix and would fail the Windows gate for a launch that is right.
        let script = fixture.to_string_lossy();
        assert_eq!(
            args.last().map(String::as_str),
            Some("models"),
            "{program} {args:?}"
        );
        #[cfg(not(windows))]
        assert_eq!(
            (program.as_str(), args.len()),
            (&script[..], 1),
            "the client file is the program where the platform runs it itself"
        );
        #[cfg(windows)]
        assert!(
            args.first().map(String::as_str) == Some(&script[..])
                && program.as_str() != &script[..],
            "a `.mjs` client runs under Node on Windows, not exec'd by itself: {program} {args:?}"
        );
        let output = std::process::Command::new(&program)
            .args(&args)
            .output()
            .expect("run what the launcher chose");
        let listed = String::from_utf8_lossy(&output.stdout);
        assert!(
            listed.contains("gemini-4-neon-high"),
            "{program} {args:?} listed no models: {listed}"
        );
    }

    #[test]
    fn a_launch_becomes_acp_in_its_home_with_its_model_depth_and_mode() {
        let launch = gemini_launch(
            &init(
                &[
                    "--model",
                    "gemini-4-neon",
                    "--effort=low",
                    "--mode",
                    "plan",
                    "--conversation",
                    "abc-1",
                ],
                None,
            ),
            Some("/accounts/one"),
        )
        .unwrap();
        assert_eq!(launch.args, ["acp", "--gemini-dir", "/accounts/one"]);
        assert_eq!(launch.model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(launch.effort.as_deref(), Some("low"));
        assert_eq!(launch.mode.as_deref(), Some("plan"));
        assert_eq!(launch.resume.as_deref(), Some("abc-1"));
        assert!(gemini_launch(&init(&["--sandbox"], None), None).is_err());
        assert!(gemini_launch(&init(&["--conversation", "b"], Some("a")), None).is_err());
    }

    #[test]
    fn the_brain_asks_before_every_tool_and_carries_its_role_to_the_chat() {
        let args = [
            ROLE_PROMPT,
            "BE THE BRAIN",
            "--dangerously-skip-permissions",
            "--mode",
            "accept-edits",
        ];
        let mut brain = init(&args, None);
        brain.gated_brain = true;
        // Even a worker's full trust does not reach the brain.
        brain.full_trust = true;
        let launch = gemini_launch(&brain, None).unwrap();
        assert_eq!(launch.args, ["acp"]);
        assert_eq!(launch.mode.as_deref(), Some("default"));
        assert_eq!(launch.role_prompt.as_deref(), Some("BE THE BRAIN"));
        // Any other session keeps its mode and skip-permissions.
        let launch = gemini_launch(&init(&args, None), None).unwrap();
        assert_eq!(launch.args, ["acp", "--dangerously-skip-permissions"]);
        assert_eq!(launch.mode.as_deref(), Some("accept-edits"));
    }

    #[test]
    fn the_brain_may_run_tendlys_tools_alone() {
        assert!(brain_allows("mcp_tendly_tendly_ticket"));
        assert!(brain_allows("mcp_tendly_tendly_note"));
        for name in [
            "mcp_tendly_",
            "mcp_lab_echo",
            "mcp_tendlyx_tool",
            "tendly_ticket",
            "write_file",
            "run_command",
            "read_file",
            "read_url_content",
            "search_web",
            "browser_open",
            "schedule",
            "invoke_subagent",
            "generate_image",
            "ask_question",
            "",
        ] {
            assert!(!brain_allows(name), "{name}");
        }
    }

    #[test]
    fn a_model_offers_the_depths_agy_lists_it_at() {
        let options = vec![
            json!({"id":"model","currentValue":"gemini-4-neon","options":[
                {"value":"gemini-4-neon","name":"Gemini 4 Neon"},
                {"value":"gpt-oss-120b-medium","name":"GPT-OSS 120B (Medium)"}]}),
            json!({"id":"thought_level","currentValue":"high","options":[
                {"value":"low"},{"value":"medium"},{"value":"high"},{"value":"xhigh"}]}),
        ];
        let variants: Vec<String> = [
            "gemini-4-neon-high",
            "gemini-4-neon-low",
            "gpt-oss-120b-medium",
        ]
        .map(str::to_owned)
        .to_vec();
        let models = session_models(&options, &variants).unwrap();
        assert_eq!(
            models[0],
            json!({"id":"gemini-4-neon","name":"Gemini 4 Neon","efforts":["low","high"]})
        );
        assert_eq!(
            models[1],
            json!({"id":"gpt-oss-120b-medium","name":"GPT-OSS 120B (Medium)"})
        );
        assert_eq!(current(&options, "thought_level").as_deref(), Some("high"));
    }

    #[test]
    fn modes_translate_both_ways() {
        for mode in ["ask", "plan", "accept_edits"] {
            assert_eq!(tendly_mode(agy_mode(mode).unwrap()), Some(mode));
        }
        assert_eq!(agy_mode("danger"), Some("auto"));
        assert_eq!(agy_mode("bypass"), None);
    }

    #[test]
    fn a_tool_shows_its_command_and_output_or_its_diff() {
        let command = json!({"rawInput":{"CommandLine":"ls"},"rawOutput":{"output":"hello.txt"}});
        assert_eq!(describe(&command), "$ ls\nhello.txt");
        let edit = json!({"rawInput":{"Path":"/w/a"},"content":[{"type":"diff","path":"/w/a","newText":"hi\n"}]});
        assert_eq!(describe(&edit), "/w/a\nhi\n");
        let read = json!({"rawInput":{},"locations":[{"path":"/w/b"}]});
        assert_eq!(describe(&read), "/w/b");
    }

    #[test]
    fn tools_reach_a_chat_only_with_the_whole_identity() {
        let mut env = BTreeMap::new();
        env.insert("TENDLY_URL".into(), "http://127.0.0.1:1".into());
        env.insert("TENDLY_AGENT_TOKEN".into(), "t".into());
        assert!(tendly_tools(&env).is_empty());
        env.insert("TENDLY_SESSION_ID".into(), "s".into());
        let tools = tendly_tools(&env);
        assert_eq!(tools[0]["args"], json!(["mcp"]));
        assert_eq!(tools[0]["env"].as_array().unwrap().len(), 3);
    }
}
