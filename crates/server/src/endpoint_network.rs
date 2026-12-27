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
    /// Named by the endpoint and holding nothing, in either case.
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

    /// `proxy_url` first, then the endpoint's variables over it. A variable
    /// named in one case also replaces what `proxy_url` put in the other, so
    /// the one the endpoint spells out is the one that counts.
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
            configured: proxy_url.is_some(),
        };
        if let Some(proxy) = proxy_url {
            crate::launch::route_through(&mut network.set, proxy);
        }
        for names in PROXIES {
            if names.iter().any(|name| environment.contains_key(*name)) {
                network.configured = true;
                for name in names {
                    network.set.remove(name);
                    network.cleared.insert(name.into());
                }
            }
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
                    network.cleared.remove(*name);
                    network.set.insert((*name).into(), value);
                }
                Resolved::Unset => {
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

/// Where an endpoint's own requests go and what they authenticate with: the
/// address and key a session would use, always taken together.
pub struct Connection {
    /// The profile with that address, and the header its key goes in.
    pub profile: EndpointProfile,
    pub secret: Option<String>,
    /// Keys the client sends beside it, each in its own header.
    also: Vec<(KeyHeader, String)>,
}

impl Connection {
    #[cfg(test)]
    pub fn new(profile: EndpointProfile, secret: Option<String>) -> Self {
        Self {
            profile,
            secret,
            also: Vec::new(),
        }
    }
    pub fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let Ok(client) = crate::adapters::agent(self.profile.provider) else {
            return request;
        };
        let request =
            crate::adapters::authorize(client, &self.profile, request, self.secret.as_deref());
        self.also.iter().fold(request, |request, (header, key)| {
            crate::adapters::with_key_header(request, header, key)
        })
    }
}

/// For an endpoint Tendly configures. An official account is never asked this
/// way: its client holds its address and its sign-in.
pub fn connection(state_dir: &Path, profile: &EndpointProfile) -> Result<Connection, ApiError> {
    let mut effective = addressed(profile, |name, value| {
        crate::environment::resolve(name, value, state_dir)
    })?;
    let mut keys = session_keys(state_dir, profile)?.into_iter();
    let secret = keys.next().map(|(key, header)| {
        effective.key_header = header;
        key
    });
    Ok(Connection {
        profile: effective,
        secret,
        also: keys
            .filter_map(|(key, header)| Some((header?, key)))
            .collect(),
    })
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
    if let Some(name) = crate::adapters::agent(profile.provider)?.endpoint_variable(profile)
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

/// The key an endpoint's sessions authenticate with.
pub fn session_key(
    state_dir: &Path,
    profile: &EndpointProfile,
) -> Result<Option<String>, ApiError> {
    Ok(session_keys(state_dir, profile)?
        .into_iter()
        .next()
        .map(|(key, _)| key))
}

/// The keys a session has, the one that counts first, and the header each goes
/// in where it is not the client's usual one. A launch puts `secret_ref` in the
/// client's variable and the endpoint's environment over it, so a variable of
/// the same name replaces it. One of another name is what a client that sends
/// every key it has adds, and is the key when there is no `secret_ref`.
fn session_keys(
    state_dir: &Path,
    profile: &EndpointProfile,
) -> Result<Vec<(String, Option<KeyHeader>)>, ApiError> {
    let saved = profile
        .secret_ref
        .as_deref()
        .map(|reference| crate::secrets::resolve_reference(state_dir, reference))
        .transpose()?;
    let Some(client) = crate::adapters::adapter(profile.provider) else {
        return Ok(saved.into_iter().map(|key| (key, None)).collect());
    };
    let holds_saved = saved.as_ref().and_then(|_| client.secret_variable(profile));
    let mut keys = Vec::new();
    if let Some(key) = &saved
        && holds_saved.is_none_or(|name| !profile.environment.contains_key(name))
    {
        keys.push((key.clone(), profile.key_header.clone()));
    }
    for variable in client.key_variables() {
        let Some(value) = profile.environment.get(variable.name) else {
            continue;
        };
        let replaces = holds_saved == Some(variable.name);
        // With a saved key a client that sends only one looks nowhere else.
        if saved.is_some() && !replaces && variable.header.is_none() {
            continue;
        }
        let Resolved::Set(key) = crate::environment::resolve(variable.name, value, state_dir)?
        else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let header = variable.header.map(|(name, value)| KeyHeader {
            name: name.into(),
            value: value.into(),
        });
        if replaces {
            keys.insert(0, (key, header.or_else(|| profile.key_header.clone())));
        } else {
            keys.push((key, header));
        }
    }
    Ok(keys)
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
