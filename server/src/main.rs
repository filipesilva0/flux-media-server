//! Flux Media Server.
//!
//! Serves the web UI and the API: libraries, scanning, metadata and titles.
//! Playback: direct play, or remux/transcode through ffmpeg.
//! Downloads: a built-in torrent client that files finished downloads into the library.

mod api;
mod auth;
mod db;
mod downloads;
mod explore;
mod indexers;
mod keys;
mod meta;
mod organize;
mod parse;
mod play;
mod scan;
mod sources;
mod system;
mod worker;

use std::{env, net::SocketAddr, path::PathBuf};

use axum::{
    extract::{Request, State as St},
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde_json::{json, Value};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeader,
    trace::TraceLayer,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[tokio::main]
async fn main() {
    use tracing_subscriber::prelude::*;
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
                .with_filter(
                    tracing_subscriber::EnvFilter::try_from_env("FLUX_LOG")
                        .unwrap_or_else(|_| "info,tower_http=warn".into()),
                ),
        )
        .with(system::Recent)
        .init();

    let web_dir = PathBuf::from(env::var("FLUX_WEB_DIR").unwrap_or_else(|_| "/app/web".into()));
    let port: u16 = env::var("FLUX_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8484);

    let config = PathBuf::from(env::var("FLUX_CONFIG_DIR").unwrap_or_else(|_| "/config".into()));
    std::fs::create_dir_all(&config).unwrap_or_else(|e| panic!("could not create {}: {e}", config.display()));
    let db = db::Db::open(&config.join("flux.db")).unwrap_or_else(|e| panic!("could not open the database: {e}"));
    let roots: Vec<PathBuf> = env::var("FLUX_MEDIA_ROOTS")
        .unwrap_or_else(|_| "/DATA".into())
        .split(':')
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    let worker = worker::Worker::new(db.clone(), meta::Client::new());
    worker.clone().spawn();
    worker.kick();
    let downloads = downloads::Downloads::new(db.clone(), worker.clone(), config.clone(), roots.clone(), true);
    downloads.spawn();
    let state = api::State { db, worker, downloads, meta: meta::Client::new(), roots, config_dir: config.clone(), http: sources::client(), started: std::time::Instant::now(), tries: auth::Tries::default() };

    let app = app(web_dir.clone(), state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .unwrap_or_else(|e| panic!("could not listen on {addr}: {e}"));

    tracing::info!("Flux {VERSION} listening on http://{addr} (web UI from {})", web_dir.display());
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await
        .expect("server error");
}

fn app(web_dir: PathBuf, state: api::State) -> Router {
    let not_found = ServeFile::new(web_dir.join("index.html"));
    Router::new()
        .route("/api/health", get(health))
        .merge(api::routes(state.clone()))
        // The pages change with every update: browsers must check for a new copy
        // each time (a quick 304 when nothing changed) instead of reusing an old one.
        .fallback_service(SetResponseHeader::overriding(
            ServeDir::new(&web_dir).fallback(not_found),
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .layer(axum::middleware::from_fn_with_state(state, auth::pages))
        .layer(axum::middleware::from_fn_with_state(asset_tag(&web_dir), fresh_assets))
        .layer(axum::middleware::from_fn_with_state(web_dir, clean_urls))
        .layer(TraceLayer::new_for_http())
}

/// A short fingerprint of the web UI's scripts, so a page can ask for exactly
/// the scripts it was made with.
fn asset_tag(web: &std::path::Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut names: Vec<PathBuf> = std::fs::read_dir(web)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")).collect())
        .unwrap_or_default();
    names.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    VERSION.hash(&mut h);
    for n in names {
        n.file_name().hash(&mut h);
        std::fs::read(&n).unwrap_or_default().hash(&mut h);
    }
    format!("{:x}", h.finish() & 0xffff_ffff)
}

/// After an update a browser must never run an old copy of a script with a new
/// page (an old flux-ui.js sent /profiles round in circles). So pages ask for
/// /flux-ui.js?v=<fingerprint>, a new address after every update, and web files
/// are always sent whole (no "not modified" answers from file dates).
async fn fresh_assets(St(tag): St<String>, mut req: Request, next: Next) -> Response {
    if req.uri().path().starts_with("/api/") {
        return next.run(req).await;
    }
    req.headers_mut().remove(header::IF_MODIFIED_SINCE);
    req.headers_mut().remove(header::IF_NONE_MATCH);
    let mut res = next.run(req).await;
    res.headers_mut().remove(header::LAST_MODIFIED);
    res.headers_mut().remove(header::ETAG);
    let html = res.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("text/html"));
    if !html || !res.status().is_success() {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 8 << 20).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let page = String::from_utf8_lossy(&bytes).replace(".js\"></script>", &format!(".js?v={tag}\"></script>"));
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(page))
}

/// Pages live at clean addresses: /library, /explore, and / for Home. An old
/// /library.html link moves to /library; /library serves the file library.html.
async fn clean_urls(St(web): St<PathBuf>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    if let Some(name) = path.strip_prefix('/').and_then(|p| p.strip_suffix(".html")) {
        if !name.contains('/') && web.join(format!("{name}.html")).is_file() {
            let to = if name == "index" { format!("/{query}") } else { format!("/{name}{query}") };
            // Temporary: a browser keeps a permanent move forever, even after an update.
            return (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
        }
    }
    // Who's watching never sends you on to itself (that would go round in circles).
    if path == "/profiles" && query.starts_with("?next=profiles") {
        return (StatusCode::FOUND, [(header::LOCATION, "/profiles")]).into_response();
    }
    let name = path.trim_start_matches('/');
    if !name.is_empty() && !name.contains(['/', '.']) && web.join(format!("{name}.html")).is_file() {
        if let Ok(uri) = format!("/{name}.html{query}").parse() {
            *req.uri_mut() = uri;
        }
    }
    next.run(req).await
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "name": "Flux Media Server", "version": VERSION }))
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("Flux is shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    fn web() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web")
    }
    fn app(web: PathBuf) -> Router {
        super::app(web, api::State::test())
    }

    #[tokio::test]
    async fn health_reports_ok() {
        let res = app(web())
            .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let body = axum::body::to_bytes(res.into_body(), 1 << 16).await.unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["status"], "ok");
    }

    #[tokio::test]
    async fn root_serves_the_web_ui() {
        let res = app(web())
            .oneshot(Request::get("/").header("cookie", "flux_session=test-admin").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()["cache-control"], "no-cache");
        let body = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("flux-ui.js"));
    }

    #[tokio::test]
    async fn pages_always_get_fresh_scripts() {
        let get = |uri: &str| Request::get(uri).header("if-modified-since", "Fri, 01 Jan 2100 00:00:00 GMT").body(Body::empty()).unwrap();
        // A stale "next" pointing back at the picker can't send it round in circles.
        let res = app(web()).oneshot(get("/profiles?next=profiles%3Fnext%3Dprofiles")).await.unwrap();
        assert_eq!(res.status(), 302);
        assert_eq!(res.headers()["location"], "/profiles");
        // Pages name their scripts with the current fingerprint and are always sent whole.
        let res = app(web()).oneshot(get("/profiles")).await.unwrap();
        assert_eq!(res.status(), 200);
        assert!(res.headers().get("last-modified").is_none());
        let body = String::from_utf8_lossy(&axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap()).into_owned();
        let tag = asset_tag(&web());
        assert!(body.contains(&format!("/flux-ui.js?v={tag}\"")), "{}", &body[..400]);
        let res = app(web()).oneshot(get("/flux-ui.js")).await.unwrap();
        assert_eq!(res.status(), 200);
    }

    #[tokio::test]
    async fn pages_have_clean_addresses() {
        let get = |uri: &str| Request::get(uri).header("cookie", "flux_session=test-admin").body(Body::empty()).unwrap();
        let res = app(web()).oneshot(get("/library.html?tab=films")).await.unwrap();
        assert_eq!(res.status(), 302);
        assert_eq!(res.headers()["location"], "/library?tab=films");
        let res = app(web()).oneshot(get("/index.html")).await.unwrap();
        assert_eq!(res.headers()["location"], "/");
        let res = app(web()).oneshot(get("/library?tab=films")).await.unwrap();
        assert_eq!(res.status(), 200);
        let body = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("Flux · Library"));
        // Scripts keep their names.
        assert_eq!(app(web()).oneshot(get("/flux-ui.js")).await.unwrap().status(), 200);
    }

    #[tokio::test]
    async fn pages_need_a_profile_first() {
        let get = |uri: &str| Request::get(uri).body(Body::empty()).unwrap();
        let res = app(web()).oneshot(get("/library?x=1")).await.unwrap();
        assert_eq!(res.status(), 302);
        assert_eq!(res.headers()["location"], "/profiles?next=library%3Fx%3D1");
        let res = app(web()).oneshot(get("/")).await.unwrap();
        assert_eq!(res.headers()["location"], "/profiles");
        // The picker, the setup and the scripts load without a profile.
        for open in ["/profiles", "/setup", "/flux-ui.js", "/flux-fx.js", "/favicon.ico"] {
            assert_eq!(app(web()).oneshot(get(open)).await.unwrap().status(), 200, "{open}");
        }
    }
}
