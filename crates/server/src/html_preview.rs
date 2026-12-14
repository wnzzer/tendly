//! A workspace HTML file shown as the page it is, in a sandbox.
//!
//! The preview pane frames the page with `<iframe sandbox="allow-scripts">`
//! and the response carries `Content-Security-Policy: sandbox allow-scripts`,
//! so the page always runs in an opaque origin -- framed or opened in a tab of
//! its own -- and its scripts never reach Tendly's cookie or API.
//!
//! An opaque origin also means the page's own requests (its stylesheet, its
//! images) carry no cookie and count as cross-site, so the ordinary asset route
//! cannot answer them. Instead the person's signed-in window asks for a link
//! (`POST /api/workspaces/{id}/html-preview`), and the link carries a random
//! token in its path. The token opens only the folder the page sits in and
//! what is under it, read-only, through the same path checks as any asset, and
//! lapses after an hour. Because it is in the path, relative URLs inside the
//! page resolve beneath it: `style.css` next to the page just loads.
use crate::{ApiError, AppState, CheckoutParam, Result, checkout_root, workspace_io};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tendly_domain::WorkspaceId;
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// Where a link's files are served from; the guard lets it through unsigned.
pub const PREFIX: &str = "/api/html-preview/";
/// How long a link keeps working. The pane asks for a fresh one each time it opens.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
/// The sandbox a served page runs in: scripts yes, Tendly's origin never.
pub const SANDBOX: &str = "sandbox allow-scripts";

struct Grant {
    /// The page's folder, canonical: the most the token opens.
    folder: PathBuf,
    expires: Instant,
}

#[derive(Clone, Default)]
pub struct HtmlPreviews(Arc<Mutex<HashMap<String, Grant>>>);

impl HtmlPreviews {
    fn issue(&self, folder: PathBuf) -> String {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let now = Instant::now();
        let mut grants = self.0.lock().expect("html previews");
        grants.retain(|_, grant| grant.expires > now);
        grants.insert(
            token.clone(),
            Grant {
                folder,
                expires: now + LIFETIME,
            },
        );
        token
    }
    fn folder(&self, token: &str) -> Option<PathBuf> {
        let grants = self.0.lock().expect("html previews");
        grants
            .get(token)
            .filter(|grant| grant.expires > Instant::now())
            .map(|grant| grant.folder.clone())
    }
}

/// Whether a path names an HTML page by its extension.
pub fn is_html(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinkRequest {
    path: String,
}
#[derive(Serialize)]
pub(crate) struct Link {
    url: String,
}

/// One path segment, percent-encoded so the URL reads back as the same name.
fn encode_segment(name: &str) -> String {
    name.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// A link to one HTML file of a workspace (or one of its worktrees).
async fn link(
    State(state): State<AppState>,
    Path(id): Path<WorkspaceId>,
    checkout: CheckoutParam,
    Json(input): Json<LinkRequest>,
) -> Result<Json<Link>> {
    if !is_html(&input.path) {
        return Err(ApiError::bad(
            "Only .html and .htm files are previewed as pages",
        ));
    }
    let root = checkout_root(&state, id, &checkout).await?;
    let page = workspace_io::asset_path(&root, &input.path)?;
    let (Some(folder), Some(name)) = (page.parent(), page.file_name()) else {
        return Err(ApiError::bad("Not a file"));
    };
    let token = state.html_previews.issue(folder.to_path_buf());
    let name = name.to_string_lossy();
    Ok(Json(Link {
        url: format!("{PREFIX}{token}/{}", encode_segment(&name)),
    }))
}

/// A file under a link's folder: the page itself or what it loads.
async fn serve(
    State(state): State<AppState>,
    Path((token, path)): Path<(String, String)>,
    request: Request,
) -> Result<Response> {
    let folder = state
        .html_previews
        .folder(&token)
        .ok_or_else(|| ApiError::missing("Preview link"))?;
    let target = workspace_io::asset_path(&folder, &path)?;
    let mut response = ServeFile::new(target)
        .oneshot(request)
        .await
        .map_err(ApiError::internal)?
        .into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SANDBOX),
    );
    // The page is an opaque origin, so its own stylesheet is cross-origin to it.
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("cross-origin"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/workspaces/{id}/html-preview", post(link))
        .route("/api/html-preview/{token}/{*path}", get(serve))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_told_apart_by_extension() {
        assert!(is_html("docs/a.html"));
        assert!(is_html("A.HTM"));
        assert!(!is_html("a.html.md"));
        assert!(!is_html("a.svg"));
    }

    #[test]
    fn a_token_lapses_and_an_unknown_one_opens_nothing() {
        let previews = HtmlPreviews::default();
        let token = previews.issue(PathBuf::from("/tmp"));
        assert_eq!(previews.folder(&token), Some(PathBuf::from("/tmp")));
        assert_eq!(previews.folder("nope"), None);
        previews.0.lock().unwrap().get_mut(&token).unwrap().expires = Instant::now();
        assert_eq!(previews.folder(&token), None);
    }
}
