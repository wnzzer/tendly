//! The web build, carried inside the executable so a release is one file. It is
//! served straight from memory; nothing has to exist on disk.
//!
//! In debug builds `rust-embed` reads from the source tree instead, so editing
//! the web app during development does not need a rebuild. `TENDLY_WEB_DIR`
//! still overrides it, which is what a packaging test uses.

use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "$CARGO_MANIFEST_DIR/../../apps/web/dist"]
pub struct Web;

/// Whether anything was embedded at all. A `cargo build` that never ran the web
/// build produces an empty set, and saying so is better than serving 404s that
/// look like a routing bug.
pub fn has_web() -> bool {
    Web::iter().next().is_some()
}

/// How long a browser may keep a file of the web build without asking again.
///
/// Everything under `assets/` is named by its content hash, so a name never
/// comes back with other contents: it is kept for a year and not even
/// revalidated. Anything else, `index.html` above all, names the bundle of the
/// day and is checked every time, which costs an empty 304 when nothing
/// changed. Over a tailnet relay each round trip can take a second, and
/// without this every page load fetched the whole bundle again.
pub fn cache_control(path: &str) -> HeaderValue {
    HeaderValue::from_static(if path.trim_start_matches('/').starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    })
}

/// Serve one embedded file, falling back to `index.html` so client-side routes
/// resolve the way `ServeDir`'s not-found service did. A request that already
/// holds this version gets an empty 304.
pub fn serve_web(uri: &Uri, headers: &HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let nested = format!("{}/index.html", path.trim_end_matches('/'));
    // Resolve which file answers this request before describing it. The type has
    // to come from the file actually served, not from the path asked for: every
    // client-side route falls back to index.html and none of them carries an
    // extension, so guessing from the request labelled the whole application
    // `application/octet-stream` -- which, with `nosniff`, a browser downloads
    // instead of rendering. Assets were unaffected, so only the pages a person
    // opens were broken.
    let name = if Web::get(path).is_some() {
        path
    } else if Web::get(&nested).is_some() {
        nested.as_str()
    } else {
        "index.html"
    };
    let Some(file) = Web::get(name) else {
        return (
            StatusCode::NOT_FOUND,
            "Web assets were not built into this binary",
        )
            .into_response();
    };
    let etag = format!(
        "\"{}\"",
        file.metadata
            .sha256_hash()
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let held = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|held| {
            held.split(',')
                .any(|tag| tag.trim() == etag || tag.trim() == "*")
        });
    let mut response = if held {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        Response::new(Body::from(file.data.into_owned()))
    };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(mime.as_ref()) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    if let Ok(value) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, value);
    }
    // By the file served: a client-side route is index.html, not an asset.
    headers.insert(header::CACHE_CONTROL, cache_control(name));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content_type(path: &str) -> String {
        let response = serve_web(&path.parse::<Uri>().unwrap(), &HeaderMap::new());
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|value| value.to_str().unwrap().to_owned())
            .unwrap_or_default()
    }

    /// A page is served as a page, whatever route the browser asked for.
    ///
    /// Every client-side route falls back to `index.html` and none of them has
    /// an extension, so describing the response by the requested path made the
    /// application `application/octet-stream`. Paired with the `nosniff` header
    /// the server already sends, a browser downloads that instead of rendering
    /// it: the released binary offered a file where the workspace should be.
    #[test]
    fn client_side_routes_are_served_as_html_rather_than_offered_as_a_download() {
        if !has_web() {
            return; // A build without the web assets has nothing to describe.
        }
        for route in ["/", "/workspace/anything", "/deep/client/route"] {
            assert_eq!(
                content_type(route),
                "text/html",
                "{route} must render as a page"
            );
        }
    }

    /// The fallback must not relabel real files: an asset keeps its own type.
    #[test]
    fn embedded_assets_keep_the_type_their_own_name_implies() {
        if !has_web() {
            return;
        }
        let assets: Vec<String> = Web::iter().map(|name| name.to_string()).collect();
        for (extension, expected) in [(".js", "text/javascript"), (".css", "text/css")] {
            let Some(asset) = assets.iter().find(|name| name.ends_with(extension)) else {
                continue;
            };
            assert_eq!(content_type(&format!("/{asset}")), expected, "{asset}");
        }
    }

    /// A hashed asset is kept for good; the page that names them is checked
    /// every time, and a browser that holds it already gets an empty 304.
    #[test]
    fn hashed_assets_are_kept_and_the_page_is_revalidated() {
        assert_eq!(
            cache_control("/assets/index-Ab12.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            cache_control("assets/x.woff2"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_control("/index.html"), "no-cache");
        assert_eq!(cache_control("/favicon.svg"), "no-cache");
        if !has_web() {
            return;
        }
        let page = serve_web(&"/settings".parse::<Uri>().unwrap(), &HeaderMap::new());
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()[header::CACHE_CONTROL], "no-cache");
        let etag = page.headers()[header::ETAG].clone();
        let mut asking = HeaderMap::new();
        asking.insert(header::IF_NONE_MATCH, etag.clone());
        let again = serve_web(&"/".parse::<Uri>().unwrap(), &asking);
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(again.headers()[header::ETAG], etag);
        asking.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"stale\""));
        assert_eq!(
            serve_web(&"/".parse::<Uri>().unwrap(), &asking).status(),
            StatusCode::OK
        );
        let asset = Web::iter()
            .find(|name| name.starts_with("assets/"))
            .map(|name| format!("/{name}"));
        if let Some(asset) = asset {
            let response = serve_web(&asset.parse::<Uri>().unwrap(), &HeaderMap::new());
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "public, max-age=31536000, immutable"
            );
        }
    }
}
