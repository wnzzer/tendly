//! Account metadata plus official native-client account operations. Credential
//! contents are never copied into profiles or returned by this module; only an
//! explicit Claude usage check reads one, in memory (claude.rs).
use crate::{ApiError, AppState, Result};
use axum::{
    Json, Router,
    extract::{Path as RoutePath, State},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tendly_domain::{EndpointProfile, NativeConfigReference, ProviderKind, SessionStatus};
use tendly_runtime::{SpawnSpec, process::OwnedGroup};
use tokio::{sync::oneshot, task::JoinHandle};
use uuid::Uuid;

mod claude;
mod codex;
mod gemini;
mod handlers;
mod manager;
mod native;
mod operation;
mod pi;
mod refresh;
mod storage;
#[cfg(test)]
mod tests;
mod types;
mod views;

pub use handlers::*;
pub use manager::*;
pub use native::*;
use operation::*;
#[cfg_attr(not(test), allow(unused_imports))]
pub use refresh::exhausted;
use refresh::*;
pub use refresh::{
    Exhaustion, QuotaRefresh, network_changed, note_session_error, quota_figures_fresh,
    quota_summary, reserve_quota, spawn_refresher,
};
pub(crate) use refresh::{quota_observation_fresh, reset_epoch};
use storage::*;
pub use types::*;
use views::*;
