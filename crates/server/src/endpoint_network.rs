//! How an endpoint's own queries reach the network, and with which key.
//!
//! A session takes its proxy from `proxy_url` and then from the endpoint's
//! `environment` (launch.rs). Balance, quota and model queries are sent by
//! Tendly itself, so they ask here for the same settings instead of each
//! reading a part of them. Values stay in memory: an error names a variable,
//! never what it holds.
#[cfg(test)]
mod tests;

use crate::{ApiError, AppState, environment::Resolved};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};
use tendly_domain::{
    EndpointProfile, EnvironmentOverrides, EnvironmentValue, KeyHeader, ProviderKind,
};
use tendly_runtime::SpawnSpec;
use url::Url;

/// Each proxy variable as clients spell it, upper and lower case.
const PROXIES: [[&str; 2]; 4] = [
    ["HTTP_PROXY", "http_proxy"],
    ["HTTPS_PROXY", "https_proxy"],
    ["ALL_PROXY", "all_proxy"],
    ["NO_PROXY", "no_proxy"],
];
const MAX_SETTINGS: u64 = 1024 * 1024;
const MAX_CERTIFICATES: u64 = 1024 * 1024;

/// The variables that add a certificate authority, as each client reads them.
fn certificate_variables(provider: ProviderKind) -> &'static [&'static str] {
    match provider {
        ProviderKind::ClaudeCode | ProviderKind::Pi => &["NODE_EXTRA_CA_CERTS"],
        ProviderKind::Codex => &["CODEX_CA_CERTIFICATE", "SSL_CERT_FILE"],
        ProviderKind::Gemini => &["SSL_CERT_FILE"],
        ProviderKind::Terminal => &[],
    }
}

/// An endpoint's effective network settings.
#[derive(Clone)]
pub struct Network {
    provider: ProviderKind,
    set: BTreeMap<String, String>,
    /// Removed by the endpoint, by exact name.
    cleared: BTreeSet<String>,
    /// From Claude Code's own `settings.json`: see `with_claude_settings`.
    settings: BTreeMap<String, String>,
    /// Whether anything here decides the route, rather than the caller's default.
    configured: bool,
}

/// What a query does where its endpoint says nothing about a proxy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Otherwise {
    /// The server's own environment, as a session on a third-party endpoint.
    Inherit,
    /// A direct connection, whatever the server's shell exports.
    Direct,
}

/// One query's way out: applied to the client that sends it.
pub struct Route {
    ambient: bool,
    proxy: Option<reqwest::Proxy>,
    certificates: Vec<reqwest::Certificate>,
}

impl Route {
    pub fn client(self, mut builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        if !self.ambient {
            builder = builder.no_proxy();
        }
        if let Some(proxy) = self.proxy {
            builder = builder.proxy(proxy);
        }
        for certificate in self.certificates {
            builder = builder.add_root_certificate(certificate);
        }
        builder
    }
    pub fn blocking(
        self,
        mut builder: reqwest::blocking::ClientBuilder,
    ) -> reqwest::blocking::ClientBuilder {
        if !self.ambient {
            builder = builder.no_proxy();
        }
        if let Some(proxy) = self.proxy {
            builder = builder.proxy(proxy);
        }
        for certificate in self.certificates {
            builder = builder.add_root_certificate(certificate);
        }
        builder
    }
}

impl Network {
    pub fn of(state_dir: &Path, profile: &EndpointProfile) -> Result<Self, ApiError> {
        Self::new(
            state_dir,
            profile.provider,
            profile.proxy_url.as_deref(),
            &profile.environment,
        )
    }

    /// What a launch leaves in these variables: `proxy_url` under every name,
    /// then the endpoint's own over it, each only under the exact name it has.
    /// Which spelling counts is then the client's to say (`either`).
    pub fn new(
        state_dir: &Path,
        provider: ProviderKind,
        proxy_url: Option<&str>,
        environment: &EnvironmentOverrides,
    ) -> Result<Self, ApiError> {
        let mut network = Self {
            provider,
            set: BTreeMap::new(),
            cleared: BTreeSet::new(),
            settings: BTreeMap::new(),
            configured: proxy_url.is_some()
                || PROXIES
                    .iter()
                    .flatten()
                    .any(|name| environment.contains_key(*name)),
        };
        if let Some(proxy) = proxy_url {
            crate::launch::route_through(&mut network.set, proxy);
        }
        for name in PROXIES
            .iter()
            .flatten()
            .chain(certificate_variables(provider))
        {
            let Some(value) = environment.get(*name) else {
                continue;
            };
            match crate::environment::resolve(name, value, state_dir)? {
                Resolved::Set(value) => {
                    network.set.insert((*name).into(), value);
                }
                Resolved::Unset => {
                    network.set.remove(*name);
                    network.cleared.insert((*name).into());
                }
                Resolved::Keep => {}
            }
        }
        Ok(network)
    }

    /// Add the proxy Claude Code takes from `settings.json` in its own
    /// configuration directory. It writes that file's `env` over the variables
    /// it was started with, name by name, and then prefers a lowercase name:
    /// so a proxy set here loses to `proxy_url` (which sets both cases) unless
    /// the file is lowercase too, and wins over the same name in the
    /// endpoint's environment. Checked against Claude Code 2.1.358.
    pub fn with_claude_settings(mut self, config_dir: &Path, own_directory: bool) -> Self {
        self.settings = claude_settings(config_dir, own_directory);
        self.configured |= !self.settings.is_empty();
        self
    }

    fn value(&self, name: &str, server: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        self.settings
            .get(name)
            .or_else(|| self.set.get(name))
            .cloned()
            .or_else(|| {
                (!self.cleared.contains(name))
                    .then(|| server(name))
                    .flatten()
            })
            .filter(|value| !value.trim().is_empty())
    }

    /// The first of a variable's two spellings that holds something: Node's
    /// clients look at the lowercase one first, the others at the uppercase.
    fn either(
        &self,
        [upper, lower]: [&'static str; 2],
        server: &dyn Fn(&str) -> Option<String>,
    ) -> Option<(&'static str, String)> {
        let names = match self.provider {
            ProviderKind::ClaudeCode | ProviderKind::Pi => [lower, upper],
            _ => [upper, lower],
        };
        names
            .into_iter()
            .find_map(|name| Some((name, self.value(name, server)?)))
    }

    /// How a request to `url` leaves. One route serves one origin, which is
    /// all any of these queries talks to.
    pub fn route(&self, url: &Url, otherwise: Otherwise) -> Result<Route, ApiError> {
        self.route_from(url, otherwise, &|name| std::env::var(name).ok())
    }

    fn route_from(
        &self,
        url: &Url,
        otherwise: Otherwise,
        server: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Route, ApiError> {
        let certificates = self.certificates();
        if !self.configured {
            return Ok(Route {
                ambient: otherwise == Otherwise::Inherit,
                proxy: None,
                certificates,
            });
        }
        let server: &dyn Fn(&str) -> Option<String> = match otherwise {
            Otherwise::Inherit => server,
            Otherwise::Direct => &|_| None,
        };
        let [http, https, all, none] = PROXIES;
        let order: &[[&'static str; 2]] = match (self.provider, url.scheme()) {
            // Claude Code asks in this order whatever the address.
            (ProviderKind::ClaudeCode, _) | (ProviderKind::Pi, "https") => &[https, http, all],
            (_, "https") => &[https, all],
            _ => &[http, all],
        };
        let direct = Route {
            ambient: false,
            proxy: None,
            certificates,
        };
        let Some((name, value)) = order.iter().find_map(|names| self.either(*names, server)) else {
            return Ok(direct);
        };
        let exempt = self
            .either(none, server)
            .map(|(_, list)| exemptions(&list, url))
            .unwrap_or_default();
        // `reqwest` takes `*` for every name but not for an address.
        if exempt.split(',').any(|entry| entry == "*") {
            return Ok(direct);
        }
        match http_proxy(&value).and_then(|proxy| reqwest::Proxy::all(proxy).ok()) {
            Some(proxy) => Ok(Route {
                proxy: Some(proxy.no_proxy(reqwest::NoProxy::from_string(&exempt))),
                ..direct
            }),
            // Going out directly instead would not be what the endpoint says.
            None if self.set.contains_key(name) => Err(ApiError::bad(format!(
                "{name} of this endpoint is not an HTTP(S) proxy Tendly can send its own queries through"
            ))),
            None => Ok(direct),
        }
    }

    /// The extra authorities the endpoint names. One that cannot be read adds
    /// nothing, as in the clients.
    fn certificates(&self) -> Vec<reqwest::Certificate> {
        certificate_variables(self.provider)
            .iter()
            .filter_map(|name| self.set.get(*name))
            .filter_map(|path| read_file(Path::new(path), MAX_CERTIFICATES))
            .filter_map(|pem| reqwest::Certificate::from_pem_bundle(&pem).ok())
            .flatten()
            .collect()
    }

    /// The variables a client is started with: a value, or removed. It reads
    /// its own settings file by itself.
    pub fn variables(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.cleared.iter().map(|name| (name.as_str(), None)).chain(
            self.set
                .iter()
                .map(|(name, value)| (name.as_str(), Some(value.as_str()))),
        )
    }

    pub fn apply(&self, spec: &mut SpawnSpec) {
        for (name, value) in self.variables() {
            spec.env_remove.retain(|removed| removed != name);
            match value {
                Some(value) => {
                    spec.env.insert(name.into(), value.into());
                }
                None => {
                    spec.env.remove(name);
                    spec.env_remove.push(name.into());
                }
            }
        }
    }

    /// As `apply`, for a client that must take no proxy setting from the
    /// server's own shell.
    pub fn apply_isolated(&self, spec: &mut SpawnSpec) {
        for name in PROXIES.iter().flatten() {
            // Without a proxy an exemption changes nothing.
            if !self.configured && name.eq_ignore_ascii_case("NO_PROXY") {
                continue;
            }
            if !spec.env_remove.iter().any(|removed| removed == name) {
                spec.env_remove.push((*name).into());
            }
        }
        self.apply(spec);
    }
}

/// A proxy address as clients take it, `host:port` included.
fn http_proxy(value: &str) -> Option<String> {
    let value = value.trim();
    let value = if value.contains("://") {
        value.to_owned()
    } else {
        format!("http://{value}")
    };
    let url = Url::parse(&value).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()).then_some(value)
}

/// A `NO_PROXY` list in the one form `reqwest` reads: commas, no `*.`, and an
/// entry with a port only where it is this address's.
fn exemptions(list: &str, url: &Url) -> String {
    list.split([',', ' ', '\t', '\n'])
        .filter_map(|entry| match entry.split_once(':') {
            Some((host, port)) if !port.contains(':') && !host.is_empty() => {
                (port.parse().ok() == url.port_or_known_default()).then_some(host)
            }
            _ => Some(entry),
        })
        .map(|entry| {
            entry
                .strip_prefix('*')
                .filter(|rest| !rest.is_empty())
                .unwrap_or(entry)
        })
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

fn read_file(path: &Path, limit: u64) -> Option<Vec<u8>> {
    // Looked at first: opening a pipe would wait for a writer.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

/// Only the proxy variables of `settings.json`: nothing else in the file is
/// kept, and what is wrong with it is not said, since that could quote it.
fn claude_settings(config_dir: &Path, own_directory: bool) -> BTreeMap<String, String> {
    #[derive(Deserialize)]
    struct Settings {
        env: Env,
    }
    #[derive(Deserialize)]
    struct Env {
        #[serde(rename = "HTTP_PROXY")]
        http_upper: Option<Value>,
        #[serde(rename = "http_proxy")]
        http_lower: Option<Value>,
        #[serde(rename = "HTTPS_PROXY")]
        https_upper: Option<Value>,
        #[serde(rename = "https_proxy")]
        https_lower: Option<Value>,
        #[serde(rename = "ALL_PROXY")]
        all_upper: Option<Value>,
        #[serde(rename = "all_proxy")]
        all_lower: Option<Value>,
        #[serde(rename = "NO_PROXY")]
        none_upper: Option<Value>,
        #[serde(rename = "no_proxy")]
        none_lower: Option<Value>,
    }
    let path = config_dir.join("settings.json");
    // An account that owns its directory must not be led to the host's file.
    if own_directory && std::fs::symlink_metadata(&path).is_ok_and(|found| found.is_symlink()) {
        return BTreeMap::new();
    }
    let Some(Settings { env }) =
        read_file(&path, MAX_SETTINGS).and_then(|bytes| serde_json::from_slice(&bytes).ok())
    else {
        return BTreeMap::new();
    };
    PROXIES
        .into_iter()
        .flatten()
        .zip([
            env.http_upper,
            env.http_lower,
            env.https_upper,
            env.https_lower,
            env.all_upper,
            env.all_lower,
            env.none_upper,
            env.none_lower,
        ])
        .filter_map(|(name, value)| Some((name, value?.as_str()?.to_owned())))
        .filter(|(name, value)| {
            value.is_empty() || name.eq_ignore_ascii_case("NO_PROXY") || http_proxy(value).is_some()
        })
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// Where an endpoint's own requests go and what they authenticate with: an
/// address and the one key that belongs to it.
pub struct Connection {
    /// The profile with that address, and the header its key goes in.
    pub profile: EndpointProfile,
    pub secret: Option<String>,
    /// What to call the address where it came from a secret, which must not be
    /// shown or kept.
    pub shown_as: Option<String>,
}

impl Connection {
    #[cfg(test)]
    pub fn new(profile: EndpointProfile, secret: Option<String>) -> Self {
        Self {
            profile,
            secret,
            shown_as: None,
        }
    }
    pub fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match crate::adapters::agent(self.profile.provider) {
            Ok(client) => {
                crate::adapters::authorize(client, &self.profile, request, self.secret.as_deref())
            }
            Err(_) => request,
        }
    }
}

/// For an endpoint Tendly configures. An official account is never asked this
/// way: its client holds its address and its sign-in.
pub fn connection(state_dir: &Path, profile: &EndpointProfile) -> Result<Connection, ApiError> {
    let resolve =
        |name: &str, value: &EnvironmentValue| crate::environment::resolve(name, value, state_dir);
    let mut effective = addressed(profile, resolve)?;
    keep_paired(profile, &effective, resolve)?;
    let client = crate::adapters::agent(profile.provider)?;
    let secret = endpoint_key(state_dir, profile)?.map(|(key, header)| {
        effective.key_header = header;
        key
    });
    let shown_as = client
        .address_variable()
        .filter(|name| {
            client.reads_address_variable(profile)
                && matches!(
                    profile.environment.get(*name),
                    Some(EnvironmentValue::SecretRef { .. })
                )
        })
        .map(|name| format!("environment:{name}"));
    Ok(Connection {
        profile: effective,
        secret,
        shown_as,
    })
}

/// Refuse to send a key to an address it was not entered for. A key and an
/// address saved together are a pair, as are the two in the environment: where
/// a request would really go has to be the address its key came with. A saved
/// key without a saved address takes the environment's, unless that has a key.
fn keep_paired(
    profile: &EndpointProfile,
    effective: &EndpointProfile,
    resolve: impl FnOnce(&str, &EnvironmentValue) -> Result<Resolved, ApiError>,
) -> Result<(), ApiError> {
    let client = crate::adapters::agent(profile.provider)?;
    let Some((name, value)) = client
        .address_variable()
        .and_then(|name| Some((name, profile.environment.get(name)?)))
    else {
        return Ok(());
    };
    let environment_key = crate::adapters::environment_has_key(client, profile);
    let own = if profile.secret_ref.is_some() {
        if profile.endpoint_url.is_none() && !environment_key {
            return Ok(());
        }
        profile.endpoint_url.clone()
    } else {
        match resolve(name, value)? {
            Resolved::Set(named) if environment_key => Some(named),
            // Entered for the saved address, which the environment takes away.
            _ if environment_key && profile.endpoint_url.is_some() => profile.endpoint_url.clone(),
            _ => return Ok(()),
        }
    };
    let address = |url: Option<&str>| {
        url.map(|url| {
            let url = Url::parse(url).map_or_else(|_| url.to_owned(), |url| url.to_string());
            url.trim_end_matches('/').to_owned()
        })
    };
    if address(own.as_deref()) == address(effective.endpoint_url.as_deref()) {
        return Ok(());
    }
    Err(ApiError::bad(format!(
        "{name} in this endpoint's environment does not go with its saved endpoint or key. Keep the address and its key together in one place, so that no key goes to the wrong address."
    )))
}

/// The profile with the address its sessions use, as far as it is written out:
/// for showing where a check would go without reading any secret.
pub fn literal_address(profile: &EndpointProfile) -> Result<EndpointProfile, ApiError> {
    addressed(profile, |_, value| {
        Ok(match value {
            EnvironmentValue::Literal { value } => Resolved::Set(value.clone()),
            EnvironmentValue::Unset => Resolved::Unset,
            _ => Resolved::Keep,
        })
    })
}

fn addressed(
    profile: &EndpointProfile,
    resolve: impl FnOnce(&str, &EnvironmentValue) -> Result<Resolved, ApiError>,
) -> Result<EndpointProfile, ApiError> {
    let mut effective = profile.clone();
    let client = crate::adapters::agent(profile.provider)?;
    if let Some(name) = client.address_variable()
        && client.reads_address_variable(profile)
        && let Some(value) = profile.environment.get(name)
    {
        match resolve(name, value)? {
            Resolved::Set(url) => {
                crate::providers::validate_endpoint(&url)?;
                effective.endpoint_url = Some(url);
            }
            Resolved::Unset => effective.endpoint_url = None,
            Resolved::Keep => {}
        }
    }
    Ok(effective)
}

/// The key of an endpoint: the saved one, and only without it the first of the
/// client's key variables its environment sets.
pub fn session_key(
    state_dir: &Path,
    profile: &EndpointProfile,
) -> Result<Option<String>, ApiError> {
    Ok(endpoint_key(state_dir, profile)?.map(|(key, _)| key))
}

/// That key and the header it goes in, where it is not the client's usual one.
/// One key and never a second beside it: whoever answers sees no other.
fn endpoint_key(
    state_dir: &Path,
    profile: &EndpointProfile,
) -> Result<Option<(String, Option<KeyHeader>)>, ApiError> {
    if let Some(reference) = &profile.secret_ref {
        let key = crate::secrets::resolve_reference(state_dir, reference)?;
        return Ok(Some((key, profile.key_header.clone())));
    }
    let Some(client) = crate::adapters::adapter(profile.provider) else {
        return Ok(None);
    };
    for variable in client.key_variables() {
        let Some(value) = profile.environment.get(variable.name) else {
            continue;
        };
        if let Resolved::Set(key) = crate::environment::resolve(variable.name, value, state_dir)?
            && !key.is_empty()
        {
            let header = variable.header.map(|(name, value)| KeyHeader {
                name: name.into(),
                value: value.into(),
            });
            return Ok(Some((key, header)));
        }
    }
    Ok(None)
}

/// The client's key variables this profile holds written out.
fn written_keys(profile: &EndpointProfile) -> Vec<(&'static str, String)> {
    let Some(client) = crate::adapters::adapter(profile.provider) else {
        return Vec::new();
    };
    client
        .key_variables()
        .iter()
        .filter_map(|variable| match profile.environment.get(variable.name) {
            Some(EnvironmentValue::Literal { value }) => Some((variable.name, value.clone())),
            _ => None,
        })
        .collect()
}

/// `validate_profile` for settings that are not stored as they are: a draft,
/// or a profile about to be saved. Only here may the client's own key
/// variables hold a key written out.
pub fn validate_draft(profile: &EndpointProfile) -> Result<(), ApiError> {
    let mut checked = profile.clone();
    for (name, key) in written_keys(profile) {
        if key.is_empty() || key.len() > 8192 || key.contains('\0') {
            return Err(ApiError::bad(format!(
                "The key in {name} must be 1 to 8192 bytes without NUL characters"
            )));
        }
        checked
            .environment
            .insert(name.into(), EnvironmentValue::Unset);
    }
    crate::providers::validate_profile(&checked)
}

/// Move the keys written out in a profile to Tendly's key store, leaving
/// references: what is saved, returned and shown never holds one. Each goes
/// under a name of its own, as an earlier one may still serve an undo or a
/// session. Gives those names, for `discard_keys` if the profile is not saved.
pub fn store_written_keys(
    state: &AppState,
    profile: &mut EndpointProfile,
) -> Result<Vec<String>, ApiError> {
    validate_draft(profile)?;
    let mut stored = Vec::new();
    for (variable, key) in written_keys(profile) {
        match crate::secrets::create(&state.state_dir, variable, &key) {
            Ok(name) => {
                let reference = format!("env:{name}");
                stored.push(name);
                profile
                    .environment
                    .insert(variable.into(), EnvironmentValue::SecretRef { reference });
            }
            Err(error) => {
                discard_keys(state, &stored);
                return Err(error);
            }
        }
    }
    Ok(stored)
}

pub fn discard_keys(state: &AppState, names: &[String]) {
    for name in names {
        let _ = crate::secrets::remove(&state.state_dir, name);
    }
}

/// The settings that decide which account a query asks about, or how it gets
/// there. Other variables leave an earlier answer as true as it was.
fn decisive(profile: &EndpointProfile) -> impl PartialEq {
    let mut names: Vec<&str> = PROXIES
        .into_iter()
        .flatten()
        .chain(certificate_variables(profile.provider).iter().copied())
        .collect();
    if let Some(client) = crate::adapters::adapter(profile.provider) {
        names.extend(client.key_variables().iter().map(|variable| variable.name));
    }
    let values: Vec<_> = names
        .into_iter()
        .map(|name| profile.environment.get(name).cloned())
        .collect();
    (
        profile.proxy_url.clone(),
        profile.secret_ref.clone(),
        values,
    )
}

pub fn same_queries(before: &EndpointProfile, after: &EndpointProfile) -> bool {
    decisive(before) == decisive(after)
}

/// A profile was saved: what was read through its earlier settings no longer
/// counts as current. Model lists and health need nothing here, since their
/// keys hold the whole environment.
pub async fn saved(
    state: &AppState,
    before: &EndpointProfile,
    after: &EndpointProfile,
) -> Result<(), ApiError> {
    if same_queries(before, after) {
        return Ok(());
    }
    crate::balances::forget_reading(state, after.id).await?;
    crate::accounts::network_changed(state, after.id);
    Ok(())
}
