//! Fuzzy file search over a workspace, served by the Codex app-server's index.
//!
//! The index is local and unauthenticated — verified against an empty
//! `CODEX_HOME`, which still returns results — so this runs against a config
//! directory holding no credentials and no history. It is therefore a property
//! of the workspace, available to any session, rather than a Codex feature.
//!
//! When Codex is absent the endpoint reports that plainly and the client keeps
//! filtering the entries it has already loaded, which is what it did before.
use crate::{ApiError, AppState, CheckoutParam, Result, app_server::AppServer, checkout_root};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tendly_domain::{ProviderKind, WorkspaceId};

const DEADLINE: Duration = Duration::from_secs(6);
const MAX_RESULTS: u32 = 50;
const MAX_QUERY: usize = 256;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct SearchResults {
    pub files: Vec<SearchHit>,
    pub truncated: bool,
    /// `false` when Codex is not installed, so the client can fall back without
    /// presenting an empty result as "no matches".
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timed_out: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub score: i64,
    /// Character positions the index matched, for highlighting the same
    /// characters that produced the ranking.
    pub indices: Vec<u32>,
}

/// A credential-free home for the search process, kept out of the user's own.
fn search_home(state: &AppState) -> PathBuf {
    state.state_dir.join("file-search-home")
}

pub async fn search(
    state: &AppState,
    workspace: WorkspaceId,
    checkout: &CheckoutParam,
    query: &str,
    limit: u32,
) -> Result<SearchResults> {
    let query = query.trim();
    if query.is_empty() || query.len() > MAX_QUERY {
        return Ok(SearchResults {
            available: true,
            ..Default::default()
        });
    }
    let cwd = checkout_root(state, workspace, checkout).await?;
    let home = search_home(state);
    tokio::fs::create_dir_all(&home).await.map_err(|error| {
        ApiError::internal(std::io::Error::other(format!(
            "cannot prepare the search home: {error}"
        )))
    })?;

    let (_, env_remove) = crate::native_config::launch_environment("CODEX_HOME", None);
    let spec = tendly_runtime::SpawnSpec {
        program: crate::clients::program(&state.state_dir, &ProviderKind::Codex),
        args: Vec::new(),
        cwd,
        env: [("CODEX_HOME".to_owned(), home.to_string_lossy().into_owned())].into(),
        env_remove,
    };
    let limit = limit.clamp(1, MAX_RESULTS) as usize;
    Ok(
        match tokio::time::timeout(DEADLINE, ask(&spec, query, limit)).await {
            Ok(Ok(results)) => results,
            // Codex could not answer, which is not that nothing matches.
            // Saying it is unavailable keeps the client's own filter in play
            // instead of showing a confident empty list.
            Ok(Err(_)) => SearchResults::default(),
            // A large root does not fail, it simply keeps working.
            Err(_) => SearchResults {
                available: true,
                truncated: true,
                timed_out: Some(true),
                ..Default::default()
            },
        },
    )
}

async fn ask(
    spec: &tendly_runtime::SpawnSpec,
    query: &str,
    limit: usize,
) -> std::result::Result<SearchResults, crate::app_server::Error> {
    let mut server = AppServer::start(spec, "tendly", 4 * 1024 * 1024).await?;
    // Confirmed against codex 0.154.0: `roots` is required and must be an
    // array; `limit` is accepted and ignored, so the answer is cut here.
    let params = json!({"query": query, "roots": [spec.cwd], "limit": limit});
    let answer = server.request("fuzzyFileSearch", params).await;
    server.close().await;
    let answer = answer?;
    let rows = answer["files"].as_array().map_or(&[][..], Vec::as_slice);
    Ok(SearchResults {
        files: rows.iter().take(limit).filter_map(hit).collect(),
        truncated: rows.len() > limit,
        available: true,
        timed_out: None,
    })
}

fn hit(row: &Value) -> Option<SearchHit> {
    Some(SearchHit {
        path: row["path"].as_str().filter(|path| !path.is_empty())?.into(),
        name: row["file_name"].as_str().unwrap_or_default().into(),
        kind: if row["match_type"] == "directory" {
            "directory"
        } else {
            "file"
        }
        .into(),
        score: row["score"].as_f64().unwrap_or(0.0) as i64,
        indices: row["indices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|index| u32::try_from(index.as_u64()?).ok())
            .take(256)
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn results_are_cut_here_and_a_codex_that_cannot_answer_is_an_error() {
        let root = std::env::temp_dir().join(format!("tendly-search-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let file = json!({"path":"src/a.rs","file_name":"a.rs","match_type":"file","score":91,"indices":[0, 4]});
        let ask = async |answer: Value| {
            crate::test_clients::codex(&root, &json!({"fuzzyFileSearch": answer}));
            let spec = tendly_runtime::SpawnSpec {
                program: crate::test_clients::find(&root, "codex").unwrap(),
                args: vec![],
                cwd: root.clone(),
                env: Default::default(),
                env_remove: vec![],
            };
            super::ask(&spec, "a", 2).await
        };
        let found = ask(json!({"files":[file, {"path":""}, file]}))
            .await
            .unwrap();
        assert!(found.available && found.truncated);
        assert_eq!(found.files.len(), 1);
        assert_eq!(found.files[0].indices, [0, 4]);
        assert!(ask(json!({"$error": -32601})).await.is_err());
        assert!(ask(json!({"$exit": true})).await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
