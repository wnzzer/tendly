//! Read-only model discovery. Explicit UI action only; never runs inference.
use crate::endpoint_network::{Connection, Network, Otherwise};
use crate::{ApiError, providers};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use tendly_domain::EndpointProfile;
use url::Url;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    /// Reasoning levels this model advertised. Empty means the catalog said
    /// nothing, so no effort choice is offered rather than a guessed one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(skip)]
    pub reports_efforts: bool,
    #[serde(skip)]
    pub reports_tiers: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub codex_fast: bool,
    /// A Codex endpoint that lists this model without saying anything of
    /// service tiers, as a standard `/v1/models` does. Neither an offer of
    /// Fast nor a refusal: the person may ask for it, and the endpoint decides.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub codex_fast_unstated: bool,
    /// The model this configuration resolves to when none is named. Reported so
    /// a session that has not started can offer that model's levels rather than
    /// guessing from the first row, or offering none at all.
    #[serde(rename = "isDefault", skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
    /// The context window the endpoint reported for this model, under
    /// whichever name its catalog uses. Shown, never applied on its own: only
    /// a window the user set reaches a client (model_limits.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// The published window (price_list.rs), for a model the endpoint said
    /// nothing about; shown the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_context: Option<u64>,
}

/// The names catalogs give a model's context window: OpenRouter and most
/// gateways `context_length`, vLLM `max_model_len`, Google `inputTokenLimit`,
/// Anthropic `max_input_tokens`, OpenRouter's provider `top_provider`.
fn reported_window(row: &Value) -> Option<u64> {
    let number = |value: &Value| {
        value
            .as_u64()
            .or_else(|| {
                value
                    .as_f64()
                    .filter(|v| v.fract() == 0.0 && *v > 0.0)
                    .map(|v| v as u64)
            })
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    };
    [
        "context_length",
        "context_window",
        "contextWindow",
        "max_context_length",
        "max_model_len",
        "inputTokenLimit",
        "max_input_tokens",
    ]
    .iter()
    .filter_map(|key| row.get(*key))
    .chain(
        row.get("top_provider")
            .and_then(|p| p.get("context_length")),
    )
    .find_map(number)
    .filter(|window| (1_000..=100_000_000).contains(window))
}

/// What a catalog row says about its context window, with the published one
/// standing in when the endpoint said nothing.
fn windows(id: &str, row: &Value) -> (Option<u64>, Option<u64>) {
    let reported = reported_window(row);
    let published = reported
        .is_none()
        .then(|| {
            crate::price_list::list()
                .lookup(id)
                .and_then(|price| price.context_window)
        })
        .flatten();
    (reported, published)
}
#[derive(Debug, Clone, Serialize)]
pub struct ModelCatalog {
    pub models: Vec<ModelEntry>,
    pub source_url: String,
    pub has_more: bool,
    pub fetched_at: chrono::DateTime<chrono::Utc>,
}

pub fn list_url(profile: &EndpointProfile) -> Result<Url, ApiError> {
    let client = crate::adapters::adapter(profile.provider)
        .ok_or_else(|| ApiError::bad("Terminal has no model list"))?;
    let mut url = Url::parse(
        profile
            .endpoint_url
            .as_deref()
            .unwrap_or(client.default_endpoint()),
    )
    .map_err(|_| ApiError::bad("Invalid endpoint URL"))?;
    if matches!(
        url.host_str(),
        Some("169.254.169.254" | "metadata.google.internal")
    ) {
        return Err(ApiError::bad(
            "Cloud metadata addresses cannot be used as model endpoints",
        ));
    }
    let path = url.path().trim_end_matches('/');
    let suffix = if path.is_empty() || (client.versioned_api(profile) && !path.ends_with("/v1")) {
        "/v1/models"
    } else {
        "/models"
    };
    url.set_path(&format!("{path}{suffix}"));
    Ok(url)
}
/// The tiers a row lists, none included, in either spelling.
fn service_tiers(row: &Value) -> Option<&Vec<Value>> {
    ["serviceTiers", "service_tiers"]
        .iter()
        .find_map(|key| row[*key].as_array())
}

/// An explicit Fast tier on this endpoint, never inferred from a model name.
pub(crate) fn offers_fast(row: &Value) -> bool {
    service_tiers(row).is_some_and(|tiers| {
        tiers
            .iter()
            .any(|tier| tier["id"] == "priority" && tier["name"] == "Fast")
    })
}

/// Whether this Codex profile runs against an address or key of its own, whose
/// model list is the endpoint's and not the client's. The client's own list
/// always states the tiers; an endpoint's usually does not.
pub(crate) fn codex_api(state: &crate::AppState, profile: &EndpointProfile) -> bool {
    profile.provider == tendly_domain::ProviderKind::Codex
        && profile.native_config.is_none()
        && crate::endpoint_network::connection(&state.state_dir, profile).is_ok_and(|connection| {
            connection.profile.endpoint_url.is_some() || connection.secret.is_some()
        })
}

/// The row Codex takes a model's metadata from: the longest listed name it
/// starts with, else the same without one leading `namespace/`. A model that
/// matches none is run, but a tier asked for it is silently left out of the
/// request (seen in 0.179, `find_model_from_candidates`).
pub(crate) fn known_to_codex<'a, T>(
    rows: &'a [T],
    id: impl Fn(&T) -> Option<&str>,
    model: &str,
) -> Option<&'a T> {
    let longest = |model: &str| {
        rows.iter()
            .filter_map(|row| Some((id(row)?.len(), row)))
            .filter(|(_, row)| id(row).is_some_and(|id| model.starts_with(id)))
            .max_by_key(|(length, _)| *length)
            .map(|(_, row)| row)
    };
    longest(model).or_else(|| {
        let (namespace, name) = model.split_once('/')?;
        let plain = !namespace.is_empty()
            && namespace
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        (plain && !name.contains('/')).then(|| longest(name))?
    })
}

/// A Codex API endpoint's own list, whose rows may leave their tiers out.
pub(crate) fn endpoint_models(value: Value, source: String) -> Result<ModelCatalog, ApiError> {
    let mut catalog = parse_models(value, source)?;
    for model in &mut catalog.models {
        model.codex_fast_unstated = !model.reports_tiers;
    }
    Ok(catalog)
}

pub(crate) fn parse_models(value: Value, source_url: String) -> Result<ModelCatalog, ApiError> {
    let rows = value
        .get("data")
        .or_else(|| value.get("models"))
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| {
            ApiError::bad(
                "The endpoint did not return a supported model list; enter a model ID manually",
            )
        })?;
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for row in rows.iter().take(2000) {
        let Some(id) = row
            .get("id")
            .or_else(|| row.get("model"))
            .or_else(|| row.get("name"))
            .and_then(Value::as_str)
            // Google names a model `models/<id>`; the ID is what runs it.
            .map(|id| id.strip_prefix("models/").unwrap_or(id))
            .filter(|s| !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control))
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let name = row
            .get("display_name")
            .or_else(|| row.get("displayName"))
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 300 && !s.chars().any(char::is_control))
            .unwrap_or(id);
        // Codex reports supported levels per model; anything outside the set
        // both clients accept is dropped rather than offered.
        let efforts = row
            .get("supportedReasoningEfforts")
            .and_then(Value::as_array)
            .map(|levels| {
                levels
                    .iter()
                    .filter_map(|level| {
                        level
                            .get("reasoningEffort")
                            .or(Some(level))
                            .and_then(Value::as_str)
                    })
                    .filter(|level| providers::EFFORT_LEVELS.contains(level))
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let (context_window, published_context) = windows(id, row);
        models.push(ModelEntry {
            id: id.into(),
            name: name.into(),
            efforts,
            codex_fast: offers_fast(row),
            // Said only of an endpoint's own list (`fetch`).
            codex_fast_unstated: false,
            reports_tiers: service_tiers(row).is_some(),
            reports_efforts: row
                .get("supportedReasoningEfforts")
                .is_some_and(Value::is_array),
            // Codex marks the row its configuration resolves to; a catalog that
            // marks none leaves the field false rather than electing one.
            is_default: row
                .get("isDefault")
                .or_else(|| row.get("is_default"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            context_window,
            published_context,
        });
    }
    if models.is_empty() {
        return Err(ApiError::bad(
            "No model IDs were returned; enter a model ID manually",
        ));
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(ModelCatalog {
        models,
        source_url,
        fetched_at: chrono::Utc::now(),
        has_more: rows.len() > 2000
            || value
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false),
    })
}
/// A value read from somewhere slow, kept: a fresh one is returned as it is,
/// a stale one as it is while one refresh runs in the background, and only
/// the first read for a key waits. A failed refresh keeps what was there, and
/// so does one that began before the read that is kept: answers may cross.
pub struct Revalidating<T> {
    entries: std::sync::Mutex<std::collections::HashMap<String, Kept<T>>>,
    refreshing: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Numbers the reads in the order they begin.
    reads: std::sync::atomic::AtomicU64,
    /// The key of each value as it is kept.
    changes: tokio::sync::broadcast::Sender<String>,
    fresh: Duration,
    /// An entry not read for this long is forgotten (an edited profile's).
    keep: Duration,
}

struct Kept<T> {
    at: tokio::time::Instant,
    /// The read it came from; see [`Revalidating::begin`].
    read: u64,
    value: T,
}

impl<T: Clone + Send + 'static> Revalidating<T> {
    pub fn new(fresh: Duration, keep: Duration) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            entries: Default::default(),
            refreshing: Default::default(),
            reads: Default::default(),
            changes: tokio::sync::broadcast::channel(64).0,
            fresh,
            keep,
        })
    }
    pub async fn get<E, F, Fut>(self: &std::sync::Arc<Self>, key: String, fetch: F) -> Result<T, E>
    where
        E: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, E>> + Send + 'static,
    {
        let cached = self
            .entries
            .lock()
            .expect("revalidating cache")
            .get(&key)
            .map(|kept| (kept.at, kept.value.clone()));
        if let Some((at, value)) = cached {
            if at.elapsed() >= self.fresh
                && self
                    .refreshing
                    .lock()
                    .expect("revalidating cache")
                    .insert(key.clone())
            {
                let cache = self.clone();
                let read = self.begin();
                tokio::spawn(async move {
                    if let Ok(value) = fetch().await {
                        cache.store(key.clone(), read, value);
                    }
                    cache
                        .refreshing
                        .lock()
                        .expect("revalidating cache")
                        .remove(&key);
                });
            }
            return Ok(value);
        }
        let read = self.begin();
        let value = fetch().await?;
        Ok(self.store(key, read, value))
    }
    /// What is kept for `key`, fresh or not, without reading anything.
    pub fn peek(&self, key: &str) -> Option<T> {
        self.entries
            .lock()
            .expect("revalidating cache")
            .get(key)
            .map(|kept| kept.value.clone())
    }
    /// The number of a read that begins now, to store its answer with.
    pub(crate) fn begin(&self) -> u64 {
        1 + self
            .reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
    /// Keeps what read number `read` answered, unless a later one has answered
    /// already. Returns what is kept now.
    pub(crate) fn store(&self, key: String, read: u64, value: T) -> T {
        {
            let mut entries = self.entries.lock().expect("revalidating cache");
            entries.retain(|_, kept| kept.at.elapsed() < self.keep);
            if let Some(kept) = entries.get(&key).filter(|kept| kept.read > read) {
                return kept.value.clone();
            }
            let at = tokio::time::Instant::now();
            let value = value.clone();
            entries.insert(key.clone(), Kept { at, read, value });
        }
        let _ = self.changes.send(key);
        value
    }
    /// The keys whose value is stored from now on.
    pub(crate) fn changes(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.changes.subscribe()
    }
}

/// How long a profile's model list counts as current. Older, it is still
/// shown at once while it is asked again in the background: for an official
/// account the answer comes from starting the client itself, seconds of work,
/// for a list that changes when the CLI is upgraded or the profile is edited.
const CATALOG_FRESH: Duration = Duration::from_secs(300);

pub fn catalog_cache() -> std::sync::Arc<Revalidating<ModelCatalog>> {
    Revalidating::new(CATALOG_FRESH, Duration::from_secs(24 * 3600))
}

pub(crate) fn cache_key(state: &crate::AppState, profile: &EndpointProfile) -> String {
    let connection = crate::endpoint_health::Key::new(state, profile);
    // An API endpoint's list is the connection's: a session on another of its
    // models reads the one the endpoint gave, and sees it refreshed.
    if codex_api(state, profile) {
        return format!("codex-api:{connection:?}");
    }
    format!(
        "{connection:?}:{}",
        serde_json::to_string(profile).unwrap_or_default()
    )
}

/// `discover`, through the cache: the key is the whole profile, so editing it
/// asks again at once; a list once read is never waited for again.
pub async fn discover_cached(
    state: &crate::AppState,
    profile: &EndpointProfile,
) -> Result<ModelCatalog, ApiError> {
    let key = cache_key(state, profile);
    let (state, profile) = (state.clone(), profile.clone());
    state
        .model_catalog
        .clone()
        .get(key, move || async move {
            discover_inner(&state, &profile, true).await
        })
        .await
}

/// Whether the list kept under `key` is one that the Fast of a session on this
/// profile is judged by.
pub(crate) fn judges(state: &crate::AppState, profile: &EndpointProfile, key: &str) -> bool {
    key == cache_key(state, profile) || (key == codex_list_key(state) && codex_api(state, profile))
}

fn codex_list_key(state: &crate::AppState) -> String {
    let program = crate::clients::program(&state.state_dir, &tendly_domain::ProviderKind::Codex);
    format!("codex-own-list:{program}")
}

/// The models the installed Codex knows by itself, which is also what it goes
/// by on an API endpoint. None when it cannot say, which is not asked again
/// until the answer is due anyway.
#[cfg(not(test))]
pub(crate) async fn codex_list(
    state: &crate::AppState,
    profile: &EndpointProfile,
) -> Option<ModelCatalog> {
    let network = Network::of(&state.state_dir, profile).ok()?;
    let directory = state.state_dir.clone();
    let key = codex_list_key(state);
    let read = state
        .model_catalog
        .clone()
        .get(key.clone(), move || async move {
            let client = crate::adapters::agent(tendly_domain::ProviderKind::Codex)?;
            unconfigured_models(&directory, client, &network).await
        })
        .await;
    let list = read.unwrap_or_else(|_| {
        let none = ModelCatalog {
            models: Vec::new(),
            source_url: String::new(),
            has_more: false,
            fetched_at: chrono::Utc::now(),
        };
        // Numbered before any read: an answer that is there stays.
        state.model_catalog.store(key, 0, none)
    });
    (!list.models.is_empty()).then_some(list)
}

/// A test says what its Codex knows; the one installed here is not asked.
#[cfg(test)]
pub(crate) async fn codex_list(
    state: &crate::AppState,
    _profile: &EndpointProfile,
) -> Option<ModelCatalog> {
    state.model_catalog.peek(&codex_list_key(state))
}

#[cfg(test)]
pub(crate) fn remember_codex_list(state: &crate::AppState, rows: Option<Value>) {
    let key = codex_list_key(state);
    match rows {
        Some(rows) => {
            let list = parse_models(rows, "fixture".into()).unwrap();
            let read = state.model_catalog.begin();
            state.model_catalog.store(key, read, list);
        }
        None => drop(state.model_catalog.entries.lock().unwrap().remove(&key)),
    }
}

/// Keep `catalog` as this profile's list, as a read would.
#[cfg(test)]
pub(crate) fn remember(state: &crate::AppState, profile: &EndpointProfile, catalog: ModelCatalog) {
    let read = state.model_catalog.begin();
    state
        .model_catalog
        .store(cache_key(state, profile), read, catalog);
}

/// The list last read for this profile, if any, without asking again.
pub fn cached(state: &crate::AppState, profile: &EndpointProfile) -> Option<ModelCatalog> {
    state.model_catalog.peek(&cache_key(state, profile))
}

pub async fn refresh(
    state: &crate::AppState,
    profile: &EndpointProfile,
) -> Result<ModelCatalog, ApiError> {
    let key = cache_key(state, profile);
    let read = state.model_catalog.begin();
    let catalog = discover_inner(state, profile, true).await?;
    Ok(state.model_catalog.store(key, read, catalog))
}

/// Reads every profile's model list in the background as the server starts,
/// one at a time, so even the first view of a session does not wait for one.
pub fn warm(state: crate::AppState) {
    tokio::spawn(async move {
        let Ok(profiles) = crate::db(&state, |s| s.list_endpoint_profiles()).await else {
            return;
        };
        for profile in profiles {
            let _ = discover_cached(&state, &profile).await;
        }
    });
}

pub async fn discover(
    state: &crate::AppState,
    profile: &EndpointProfile,
) -> Result<ModelCatalog, ApiError> {
    discover_inner(state, profile, false).await
}

async fn discover_inner(
    state: &crate::AppState,
    profile: &EndpointProfile,
    saved: bool,
) -> Result<ModelCatalog, ApiError> {
    let state_dir = state.state_dir.as_path();
    // Only a stored profile is sure to hold no key written out.
    if saved {
        providers::validate_profile(profile)?;
    } else {
        crate::endpoint_network::validate_draft(profile)?;
    }
    // An official account is asked directly: its client is the authority on
    // which models that account can run, third-party mappings included.
    if let Some(reference) = &profile.native_config {
        return native_models(state, profile, reference).await;
    }
    let client = crate::adapters::agent(profile.provider)?;
    let network = Network::of(state_dir, profile)?;
    let connection = crate::endpoint_network::connection(state_dir, profile)?;
    if client.lists_models_unconfigured()
        && connection.profile.endpoint_url.is_none()
        && connection.secret.is_none()
    {
        return unconfigured_models(state_dir, client, &network).await;
    }
    let evidence = saved.then(|| {
        (
            &state.endpoint_health,
            crate::endpoint_health::Key::new(state, profile),
            Instant::now(),
        )
    });
    let result = fetch(&connection, &network, evidence).await;
    if saved {
        crate::scheduler::wake();
    }
    result
}

/// The models a client lists for its default account, asked in a scratch
/// home with no credential of the host's: what it offers anyone.
async fn unconfigured_models(
    state_dir: &std::path::Path,
    client: &'static dyn crate::adapters::ClientAdapter,
    network: &Network,
) -> Result<ModelCatalog, ApiError> {
    let directory = providers::private_dir(
        &std::env::temp_dir().join(format!("tendly-models-{}", uuid::Uuid::new_v4())),
    )?;
    let program = crate::clients::program(state_dir, &client.kind());
    let args = client
        .catalog_args()
        .iter()
        .chain(client.unconfigured_catalog_args())
        .map(|argument| (*argument).to_owned())
        .collect::<Vec<String>>();
    let (program, args) = crate::bridge::client_program(&program, &args)
        .map_err(|error| ApiError::bad(format!("The client could not be started: {error}")))?;
    let mut command = tokio::process::Command::new(program);
    command.args(&args).current_dir(&directory);
    let prefixes: Vec<&str> = crate::adapters::all()
        .flat_map(|client| client.account_prefixes())
        .copied()
        .collect();
    for (key, _) in std::env::vars().filter(|(k, _)| {
        prefixes.iter().any(|prefix| k.starts_with(prefix)) || crate::bridge::is_tendly_secret(k)
    }) {
        command.env_remove(key);
    }
    command.env(client.config_key(), &directory);
    for (name, value) in network.variables() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let result = ask_client(client, command, Duration::from_secs(8)).await;
    // This directory was created solely for read-only discovery; never remove real session state.
    let _ = tokio::fs::remove_dir_all(&directory).await;
    result
}

/// Run the client's read-only model-list handshake: its opening line, then
/// each reply handed to its adapter until one completes the list. No prompt
/// is ever sent, so no turn runs against the account.
async fn ask_client(
    client: &'static dyn crate::adapters::ClientAdapter,
    mut command: tokio::process::Command,
    timeout: Duration,
) -> Result<ModelCatalog, ApiError> {
    use crate::adapters::CatalogStep;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let label = client.kind().label();
    let mut child = command.spawn().map_err(|_| {
        ApiError::bad(format!(
            "{label} is not installed on the server; enter a model ID manually"
        ))
    })?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| ApiError::bad("Unable to open the client input"))?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| ApiError::bad("Unable to open the client output"))?;
    let query = async {
        if client.catalog_opening().is_empty() {
            drop(input);
            use tokio::io::AsyncReadExt;
            let mut text = String::new();
            output
                .take(MAX_BYTES as u64 + 1)
                .read_to_string(&mut text)
                .await
                .map_err(ApiError::internal)?;
            if text.len() > MAX_BYTES {
                return Err(ApiError::bad("Native model list exceeds limit"));
            }
            return client
                .catalog_text(&text)
                .unwrap_or_else(|| Err(ApiError::bad("The client did not list its models")));
        }
        input
            .write_all(client.catalog_opening().as_bytes())
            .await
            .map_err(ApiError::internal)?;
        let mut lines = BufReader::new(output).lines();
        let mut bytes = 0usize;
        let mut stage = 0u8;
        while let Some(line) = lines.next_line().await.map_err(ApiError::internal)? {
            bytes += line.len();
            if bytes > MAX_BYTES {
                return Err(ApiError::bad("Native model list exceeds limit"));
            }
            let Ok(packet) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match client.catalog_step(&packet, &mut stage) {
                CatalogStep::Wait => {}
                CatalogStep::Send(reply) => input
                    .write_all(reply.as_bytes())
                    .await
                    .map_err(ApiError::internal)?,
                CatalogStep::Done(result) => return result,
            }
        }
        Err(ApiError::bad("The client ended without listing its models"))
    };
    let result = match tokio::time::timeout(timeout, query).await {
        Ok(result) => result,
        Err(_) => Err(ApiError::bad("Native model discovery timed out")),
    };
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}
async fn fetch(
    connection: &Connection,
    network: &Network,
    evidence: Option<(
        &crate::endpoint_health::Health,
        crate::endpoint_health::Key,
        Instant,
    )>,
) -> Result<ModelCatalog, ApiError> {
    let url = list_url(&connection.profile)?;
    let builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none());
    let client = network
        .route(&url, Otherwise::Inherit)?
        .client(builder)
        .build()
        .map_err(|_| ApiError::bad("Unable to configure the model-list connection"))?;
    let request =
        connection.authorize(client.get(url.clone()).header("Accept", "application/json"));
    // Never return upstream error bodies: they may include echoed credentials.
    let mut response = request.send().await.map_err(|_| {
        ApiError::bad("Cannot connect to the endpoint. Check the URL, proxy and server network.")
    })?;
    let status = response.status();
    if status.is_redirection() {
        return Err(ApiError::bad(
            "Model endpoint redirects are blocked to protect credentials. Enter the final base URL.",
        ));
    }
    if !status.is_success() {
        let rejected = match status.as_u16() {
            401 | 403 => true,
            400 => catalog_auth_error(&mut response).await,
            _ => false,
        };
        if rejected && let Some((health, key, started)) = evidence {
            health.catalog(key, started, true);
        }
        let detail = if rejected {
            " Check API-key or account access."
        } else {
            ""
        };
        return Err(ApiError::bad(format!(
            "Model list request failed (HTTP {}).{detail}",
            status.as_u16()
        )));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BYTES as u64)
    {
        return Err(ApiError::bad("Model list response exceeds 2 MiB"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| ApiError::bad("Model list download failed"))?
    {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err(ApiError::bad("Model list response exceeds 2 MiB"));
        }
        bytes.extend_from_slice(&chunk);
    }
    let value = serde_json::from_slice(&bytes).map_err(|_| {
        ApiError::bad("Model endpoint returned non-JSON content; enter a model ID manually")
    })?;
    // An address that is itself a secret is used, never told or kept.
    let source = connection
        .shown_as
        .clone()
        .unwrap_or_else(|| url.to_string());
    let catalog = if connection.profile.provider == tendly_domain::ProviderKind::Codex {
        endpoint_models(value, source)?
    } else {
        parse_models(value, source)?
    };
    if let Some((health, key, started)) = evidence {
        health.catalog(key, started, false);
    }
    Ok(catalog)
}

async fn catalog_auth_error(response: &mut reqwest::Response) -> bool {
    const MAX_ERROR_BYTES: usize = 16 * 1024;
    let mut body = Vec::new();
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => return false,
        };
        if chunk.len() > MAX_ERROR_BYTES - body.len() {
            return false;
        }
        body.extend_from_slice(&chunk);
    }
    // Provider diagnostics are used only for classification, never displayed
    // or stored as evidence. A generic 400 leaves availability alone.
    std::str::from_utf8(&body).is_ok_and(crate::failure::is_auth)
}

/// The client an official account's list is asked of. Of the endpoint's
/// variables it gets only those that decide the route, and of the server's own
/// proxies none, as for its quota: it keeps its own address and sign-in.
pub(crate) fn native_spec(
    state: &crate::AppState,
    profile: &EndpointProfile,
    reference: &tendly_domain::NativeConfigReference,
    directory: std::path::PathBuf,
) -> Result<tendly_runtime::SpawnSpec, ApiError> {
    let mut spec = crate::native_config::build(state, &profile.provider, reference, directory)?;
    Network::of(&state.state_dir, profile)?.apply_isolated(&mut spec);
    Ok(spec)
}

/// Models an official account can actually run, asked of that client itself.
///
/// Both clients already own this answer, including any third-party mapping the
/// operator configured — Claude Code through its `ANTHROPIC_DEFAULT_*_MODEL`
/// variables, Codex through `model_providers`. Reading their list keeps those
/// mappings visible here instead of competing with a second table.
async fn native_models(
    state: &crate::AppState,
    profile: &EndpointProfile,
    reference: &tendly_domain::NativeConfigReference,
) -> Result<ModelCatalog, ApiError> {
    let directory = providers::private_dir(
        &std::env::temp_dir().join(format!("tendly-models-{}", uuid::Uuid::new_v4())),
    )?;
    let spec = native_spec(state, profile, reference, directory.clone())?;
    let client = crate::adapters::agent(profile.provider)?;
    let catalog_args = client
        .catalog_args()
        .iter()
        .map(|argument| (*argument).to_owned())
        .collect::<Vec<String>>();
    let (program, args) = crate::bridge::client_program(&spec.program, &catalog_args)
        .map_err(|error| ApiError::bad(format!("The client could not be started: {error}")))?;
    let mut command = tokio::process::Command::new(program);
    command.args(&args).current_dir(&directory);
    for key in &spec.env_remove {
        command.env_remove(key);
    }
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    let result = ask_client(client, command, Duration::from_secs(12)).await;
    // This directory existed only for a read-only handshake; real account state
    // lives elsewhere and is never touched here.
    let _ = tokio::fs::remove_dir_all(&directory).await;
    result
}

/// Claude publishes `{value, displayName, description, supportedEffortLevels}`,
/// including entries an operator remapped or added through its own environment
/// variables. A model that states no effort levels genuinely supports none.
pub(crate) fn parse_claude_models(value: Value) -> Result<ModelCatalog, ApiError> {
    let rows = value
        .as_array()
        .ok_or_else(|| ApiError::bad("The client did not return a supported model list"))?;
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for row in rows.iter().take(200) {
        let Some(id) = row
            .get("value")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control))
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let name = row
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 300 && !s.chars().any(char::is_control))
            .unwrap_or(id);
        let efforts = if row.get("supportsEffort").and_then(Value::as_bool) == Some(true) {
            row.get("supportedEffortLevels")
                .and_then(Value::as_array)
                .map(|levels| {
                    levels
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|level| providers::EFFORT_LEVELS.contains(level))
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let (context_window, published_context) = windows(id, row);
        models.push(ModelEntry {
            id: id.into(),
            name: name.into(),
            efforts,
            reports_efforts: true,
            codex_fast: false,
            codex_fast_unstated: false,
            reports_tiers: false,
            // Codex marks the row its configuration resolves to; a catalog that
            // marks none leaves the field false rather than electing one.
            is_default: row
                .get("isDefault")
                .or_else(|| row.get("is_default"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            context_window,
            published_context,
        });
    }
    if models.is_empty() {
        return Err(ApiError::bad("The client returned no usable model IDs"));
    }
    Ok(ModelCatalog {
        models,
        source_url: "claude://initialize".into(),
        has_more: false,
        fetched_at: chrono::Utc::now(),
    })
}

#[cfg(test)]
mod revalidating_tests {
    use super::Revalidating;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;

    fn counted(
        calls: &Arc<AtomicUsize>,
        value: &'static str,
    ) -> impl FnOnce() -> std::future::Ready<Result<String, ()>> + Send + 'static {
        let calls = calls.clone();
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok(value.to_owned()))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_first_read_waits_and_a_stale_one_is_answered_at_once() {
        let cache = Revalidating::new(Duration::from_secs(300), Duration::from_secs(3600));
        let calls = Arc::new(AtomicUsize::new(0));
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v1")).await,
            Ok("v1".into())
        );
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v2")).await,
            Ok("v1".into())
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "fresh: not asked again");
        tokio::time::advance(Duration::from_secs(301)).await;
        // Stale: the old answer at once, and one refresh behind it.
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v2")).await,
            Ok("v1".into())
        );
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v3")).await,
            Ok("v1".into())
        );
        tokio::task::yield_now().await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "one refresh, however many asked"
        );
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v4")).await,
            Ok("v2".into())
        );
    }

    #[tokio::test]
    async fn an_answer_counts_from_when_it_was_asked_for_and_only_a_kept_one_is_told() {
        let cache = Revalidating::new(Duration::from_secs(300), Duration::from_secs(3600));
        let mut changes = cache.changes();
        let keep = |read, value: &str| cache.store("p".into(), read, value.to_owned());
        // What stands in for a failed read gives way to any answer, never the reverse.
        let (early, late) = (cache.begin(), cache.begin());
        assert_eq!(keep(0, "none"), "none");
        assert_eq!(keep(late, "new"), "new");
        assert_eq!(keep(early, "old"), "new");
        assert_eq!(keep(0, "none"), "new");
        assert_eq!(cache.peek("p").as_deref(), Some("new"));
        assert_eq!(keep(cache.begin(), "newer"), "newer");
        for _ in ["none", "new", "newer"] {
            assert_eq!(changes.try_recv().unwrap(), "p");
        }
        assert!(changes.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_refresh_keeps_what_was_there() {
        let cache = Revalidating::new(Duration::from_secs(300), Duration::from_secs(3600));
        let calls = Arc::new(AtomicUsize::new(0));
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v1")).await,
            Ok("v1".into())
        );
        tokio::time::advance(Duration::from_secs(301)).await;
        let failing = || std::future::ready(Err::<String, ()>(()));
        assert_eq!(cache.get("p".into(), failing).await, Ok("v1".into()));
        tokio::task::yield_now().await;
        assert_eq!(
            cache.get("p".into(), counted(&calls, "v2")).await,
            Ok("v1".into())
        );
        // A first read that fails is the caller's to see.
        assert_eq!(cache.get("q".into(), failing).await, Err(()));
    }
}

#[cfg(test)]
mod tests {
    // A session that has not started has no model of its own. Losing this flag
    // left the composer with nothing to offer a Codex user before their first
    // message, while Claude showed a control from a hardcoded list of levels.
    #[test]
    fn a_catalog_row_says_its_context_window_or_the_published_one_stands_in() {
        let catalog = super::parse_models(
            serde_json::json!({"data":[
                {"id":"router-model","context_length":131072},
                {"id":"vllm-model","max_model_len":"32768"},
                {"id":"gemini-model","inputTokenLimit":1048576},
                {"id":"provider-model","top_provider":{"context_length":200000}},
                {"id":"tiny-model","context_length":12},
                {"id":"gpt-5.5"},
                {"id":"unheard-of-model"}
            ]}),
            "https://example.test/v1/models".into(),
        )
        .unwrap();
        let entry = |id: &str| catalog.models.iter().find(|m| m.id == id).unwrap();
        assert_eq!(entry("router-model").context_window, Some(131_072));
        assert_eq!(entry("vllm-model").context_window, Some(32_768));
        assert_eq!(entry("gemini-model").context_window, Some(1_048_576));
        assert_eq!(entry("provider-model").context_window, Some(200_000));
        // Too small to be a window: read as nothing said.
        assert_eq!(entry("tiny-model").context_window, None);
        // The endpoint said nothing: the published window stands in.
        assert_eq!(entry("gpt-5.5").context_window, None);
        assert!(entry("gpt-5.5").published_context.is_some());
        assert_eq!(entry("router-model").published_context, None);
        assert_eq!(entry("unheard-of-model").published_context, None);
    }

    #[test]
    fn the_catalog_reports_which_model_the_configuration_resolves_to() {
        let catalog = super::parse_models(
            serde_json::json!({"data":[
                {"id":"gpt-5.5","supportedReasoningEfforts":["low","high"]},
                {"id":"gpt-6-astra","isDefault":true,"supportedReasoningEfforts":["low","max"]}
            ]}),
            "codex://model/list".into(),
        )
        .expect("catalog");
        let default: Vec<_> = catalog.models.iter().filter(|m| m.is_default).collect();
        assert_eq!(default.len(), 1);
        assert_eq!(default[0].id, "gpt-6-astra");
        assert_eq!(default[0].efforts, ["low", "max"]);
        // A catalog that elects none must leave every row false rather than
        // promoting the first, which would point at another model's levels.
        let none = super::parse_models(
            serde_json::json!({"data":[{"id":"a"},{"id":"b"}]}),
            "x".into(),
        )
        .expect("catalog");
        assert!(none.models.iter().all(|m| !m.is_default));
    }

    use super::*;
    use tendly_domain::ProviderKind;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    fn profile(url: String) -> EndpointProfile {
        EndpointProfile {
            id: uuid::Uuid::new_v4(),
            name: "fixture".into(),
            provider: ProviderKind::Codex,
            endpoint_url: Some(url),
            model: None,
            permission_mode: "native".into(),
            secret_ref: None,
            proxy_url: None,
            effort: None,
            effort_default: false,
            model_aliases: Default::default(),
            models: Vec::new(),
            api: None,
            key_header: None,
            native_config: None,
            disabled: None,
            environment: Default::default(),
            created_at: chrono::Utc::now(),
        }
    }
    fn connection(profile: EndpointProfile, secret: Option<&str>) -> Connection {
        Connection::new(profile, secret.map(str::to_owned))
    }
    fn direct() -> Network {
        Network::of(
            &std::env::temp_dir(),
            &profile("http://unused.invalid".into()),
        )
        .unwrap()
    }
    #[tokio::test]
    async fn returns_real_ids_and_uses_auth_without_inference() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            assert!(request.starts_with("get /v1/models "));
            assert!(request.contains("authorization: bearer fixture-only"));
            let body = r#"{"data":[{"id":"actual-model-b"},{"id":"actual-model-a","display_name":"Actual A"},{"id":"actual-model-a"}]}"#;
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
        });
        let result = fetch(
            &connection(
                profile(format!("http://{address}/v1")),
                Some("fixture-only"),
            ),
            &direct(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(result.models.len(), 2);
        assert_eq!(result.models[0].id, "actual-model-a");
        server.await.unwrap();
    }
    /// An endpoint that offers Fast, one that lists tiers without it, and one
    /// that says nothing are three answers; only a Codex endpoint gives the last.
    #[tokio::test]
    async fn an_endpoint_silent_on_fast_is_told_from_one_without_it() {
        for (provider, silent) in [(ProviderKind::Codex, true), (ProviderKind::Pi, false)] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 8192];
                assert!(socket.read(&mut buf).await.unwrap() > 0);
                let body = r#"{"data":[
                    {"id":"a-fast","serviceTiers":[{"id":"priority","name":"Fast"}]},
                    {"id":"b-none","serviceTiers":[]},
                    {"id":"c-other","serviceTiers":[{"id":"flex","name":"Flex"}]},
                    {"id":"d-silent","object":"model"}]}"#;
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            });
            let mut profile = profile(format!("http://{address}/v1"));
            profile.provider = provider;
            let result = fetch(&connection(profile, None), &direct(), None)
                .await
                .unwrap();
            let said: Vec<_> = result
                .models
                .iter()
                .map(|m| (m.codex_fast, m.codex_fast_unstated))
                .collect();
            assert_eq!(
                said,
                [
                    (true, false),
                    (false, false),
                    (false, false),
                    (false, silent)
                ]
            );
            // Another version reads the old field alone, as it was.
            let row = serde_json::to_value(&result.models[1]).unwrap();
            assert_eq!(row, serde_json::json!({"id":"b-none","name":"b-none"}));
            server.await.unwrap();
        }
        // The client's own list, as an account signed in to ChatGPT has it.
        let packet = serde_json::json!({"id":2,"result":{"data":[{"id":"gpt-old"}]}});
        let crate::adapters::CatalogStep::Done(Ok(own)) =
            crate::adapters::agent(ProviderKind::Codex)
                .unwrap()
                .catalog_step(&packet, &mut 1)
        else {
            panic!("no list")
        };
        assert!(!own.models[0].codex_fast && !own.models[0].codex_fast_unstated);
    }
    #[test]
    fn url_and_alias_rules() {
        let mut p = profile("https://example.test".into());
        assert_eq!(list_url(&p).unwrap().path(), "/v1/models");
        p.endpoint_url = Some("https://example.test/prefix/v1".into());
        assert_eq!(list_url(&p).unwrap().path(), "/prefix/v1/models");
        p.provider = ProviderKind::ClaudeCode;
        p.endpoint_url = Some("https://example.test/gateway".into());
        assert_eq!(list_url(&p).unwrap().path(), "/gateway/v1/models");
        p.model = Some("fast".into());
        p.model_aliases
            .insert("fast".into(), "real-model-id".into());
        assert_eq!(
            providers::resolve_model(&p).as_deref(),
            Some("real-model-id")
        );
        p.proxy_url = Some("socks5://127.0.0.1:1080".into());
        assert!(providers::validate_profile(&p).is_err());
    }

    #[test]
    fn keeps_only_advertised_reasoning_levels() {
        let catalog = parse_models(
            serde_json::json!({"data":[
                {"id":"reasoning-model","supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"},{"reasoningEffort":"unsupported"},"medium"]}
            ]}),
            "fixture://models".into(),
        ).unwrap();
        assert_eq!(catalog.models[0].efforts, ["low", "high", "medium"]);
    }
    #[tokio::test]
    async fn rejects_redirect_and_does_not_forward_secret() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut b = [0; 4096];
            let read = s.read(&mut b).await.unwrap();
            assert!(read > 0);
            s.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/secret\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        });
        let error = fetch(
            &connection(profile(format!("http://{addr}/v1")), Some("fixture-only")),
            &direct(),
            None,
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("redirect"));
        server.await.unwrap();
    }
    #[tokio::test]
    async fn selected_http_proxy_routes_the_model_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            assert!(request.starts_with("get http://models.invalid/v1/models "));
            let body = r#"{"data":[{"id":"proxy-model"}]}"#;
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let mut p = profile("http://models.invalid/v1".into());
        p.proxy_url = Some(format!("http://{address}"));
        let network = Network::of(&std::env::temp_dir(), &p).unwrap();
        assert_eq!(
            fetch(&connection(p.clone(), None), &network, None)
                .await
                .unwrap()
                .models[0]
                .id,
            "proxy-model"
        );
        server.await.unwrap();
    }
}
