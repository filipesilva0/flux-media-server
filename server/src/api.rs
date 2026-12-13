//! JSON API used by the web UI.

use std::path::{Path, PathBuf};

use axum::{
    extract::{Path as UrlPath, Query, State as St},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::Db;
use crate::meta::Client;
use crate::worker::Worker;

#[derive(Clone)]
pub struct State {
    pub db: Db,
    pub worker: Worker,
    pub meta: Client,
    /// Where the folder picker starts and where Flux looks for media folders.
    pub roots: Vec<PathBuf>,
}

impl State {
    #[cfg(test)]
    pub fn test() -> State {
        let db = Db::memory();
        let meta = Client::with_hosts("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", std::time::Duration::ZERO);
        State { worker: Worker::new(db.clone(), meta.clone()), db, meta, roots: vec![std::env::temp_dir()] }
    }
}

pub fn routes(state: State) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/libraries", get(libraries).post(add_library))
        .route("/api/libraries/{id}", axum::routing::delete(remove_library))
        .route("/api/scan", post(scan_now))
        .route("/api/setup/done", post(setup_done))
        .route("/api/folders", get(folders))
        .route("/api/folders/suggest", get(suggest))
        .route("/api/titles", get(titles))
        .route("/api/titles/{id}", get(title))
        .route("/api/titles/{id}/rematch", post(rematch))
        .route("/api/settings/tmdb", put(set_tmdb).delete(clear_tmdb))
        .with_state(state)
}

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

async fn status(St(s): St<State>) -> Json<Value> {
    let (movies, shows, files, waiting) = s.db.counts();
    Json(json!({
        "work": s.worker.status(),
        "movies": movies,
        "shows": shows,
        "files": files,
        "waiting": waiting,
        "libraries": s.db.libraries(),
        "tmdb": s.db.setting("tmdb_key").is_some(),
        "setup_done": s.db.setting("setup_done").is_some(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

async fn setup_done(St(s): St<State>) -> StatusCode {
    s.db.set_setting("setup_done", Some(&crate::db::now().to_string()));
    StatusCode::NO_CONTENT
}

async fn libraries(St(s): St<State>) -> Json<Value> {
    Json(json!(s.db.libraries()))
}

#[derive(Deserialize)]
struct NewLibrary {
    path: String,
    #[serde(default)]
    kind: String,
}

async fn add_library(St(s): St<State>, Json(b): Json<NewLibrary>) -> Response {
    let raw = b.path.trim();
    if raw.is_empty() {
        return err(StatusCode::BAD_REQUEST, "Type or pick a folder first.");
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return err(StatusCode::BAD_REQUEST, "Use the full path, starting with /.");
    }
    if !path.is_dir() {
        return err(StatusCode::BAD_REQUEST, "Flux can't find that folder on the server.");
    }
    let clean = path.to_string_lossy().trim_end_matches('/').to_string();
    let clean = if clean.is_empty() { "/".to_string() } else { clean };
    let kind = crate::parse::LibraryKind::from_str(&b.kind).as_str();
    match s.db.add_library(&clean, kind) {
        Ok(id) => {
            s.worker.kick();
            Json(json!({ "id": id, "path": clean, "kind": kind })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn remove_library(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    if s.db.remove_library(id) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        err(StatusCode::NOT_FOUND, "No such library.")
    }
}

async fn scan_now(St(s): St<State>) -> StatusCode {
    s.worker.kick();
    StatusCode::ACCEPTED
}

#[derive(Deserialize)]
struct FolderQuery {
    path: Option<String>,
}

/// List the sub-folders of a folder, for the folder picker.
async fn folders(St(s): St<State>, Query(q): Query<FolderQuery>) -> Response {
    let start = q
        .path
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| s.roots.iter().find(|r| r.is_dir()).cloned())
        .unwrap_or_else(|| PathBuf::from("/"));
    if !start.is_absolute() {
        return err(StatusCode::BAD_REQUEST, "Use the full path, starting with /.");
    }
    let Ok(rd) = std::fs::read_dir(&start) else {
        return err(StatusCode::NOT_FOUND, "Flux can't open that folder.");
    };
    let mut dirs: Vec<Value> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.starts_with('@') || name.starts_with('#') || name.starts_with('$') {
                return None;
            }
            Some(json!({ "name": name, "path": e.path().to_string_lossy() }))
        })
        .collect();
    dirs.sort_by_key(|d| d["name"].as_str().unwrap_or("").to_lowercase());
    Json(json!({
        "path": start.to_string_lossy(),
        "parent": start.parent().map(|p| p.to_string_lossy().into_owned()),
        "dirs": dirs,
    }))
    .into_response()
}

async fn suggest(St(s): St<State>) -> Json<Value> {
    let roots = s.roots.clone();
    let found = tokio::task::spawn_blocking(move || crate::scan::suggest(&roots)).await.unwrap_or_default();
    let added: Vec<String> = s.db.libraries().into_iter().map(|l| l.path).collect();
    Json(json!(found
        .into_iter()
        .map(|(p, kind, n)| {
            let p = p.to_string_lossy().into_owned();
            json!({ "added": added.iter().any(|a| p == *a || p.starts_with(&format!("{a}/"))), "path": p, "kind": kind, "videos": n })
        })
        .collect::<Vec<_>>()))
}

async fn titles(St(s): St<State>) -> Json<Value> {
    Json(json!(s.db.titles()))
}

async fn title(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    match s.db.title(id) {
        Some(t) => Json(t).into_response(),
        None => err(StatusCode::NOT_FOUND, "That title is not on this server."),
    }
}

async fn rematch(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> StatusCode {
    s.db.conn().execute("UPDATE titles SET match_state = 0 WHERE id = ?1", [id]).ok();
    s.worker.kick();
    StatusCode::ACCEPTED
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

async fn set_tmdb(St(s): St<State>, Json(b): Json<Key>) -> Response {
    let key = b.key.trim().to_string();
    if key.len() < 20 {
        return err(StatusCode::BAD_REQUEST, "That doesn't look like a TMDB key. Copy the API Key (v3) or the Read Access Token.");
    }
    match s.meta.tmdb_check(&key).await {
        Ok(true) => {
            s.db.set_setting("tmdb_key", Some(&key));
            // Films matched before get their posters and backdrops from TMDB now.
            s.db.reset_matches(Some("movie"));
            s.worker.kick();
            Json(json!({ "ok": true })).into_response()
        }
        Ok(false) => err(StatusCode::BAD_REQUEST, "TMDB said no to that key. Check you copied all of it."),
        Err(e) => err(StatusCode::BAD_GATEWAY, &format!("Couldn't reach TMDB: {e}")),
    }
}

async fn clear_tmdb(St(s): St<State>) -> StatusCode {
    s.db.set_setting("tmdb_key", None);
    StatusCode::NO_CONTENT
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn call(app: Router, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        let body = match body {
            Some(b) => {
                req = req.header("content-type", "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let res = app.oneshot(req.body(body).unwrap()).await.unwrap();
        let code = res.status().as_u16();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn add_a_folder_scan_it_and_list_titles() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("Films/Heat (1995)");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(f.join("Heat (1995).mkv"), b"x").unwrap();

        let state = State::test();
        let app = routes(state.clone());
        let (code, _) = call(app.clone(), "POST", "/api/libraries", Some(json!({"path": "relative"}))).await;
        assert_eq!(code, 400);
        let (code, _) = call(app.clone(), "POST", "/api/libraries", Some(json!({"path": "/no/such/folder"}))).await;
        assert_eq!(code, 400);
        let (code, lib) =
            call(app.clone(), "POST", "/api/libraries", Some(json!({"path": dir.path().to_string_lossy(), "kind": "both"}))).await;
        assert_eq!(code, 200);
        assert_eq!(lib["kind"], "mixed");

        // Run the scan here; matching fails fast (no network in tests) and is retried later.
        state.worker.run_once().await;

        let (_, titles) = call(app.clone(), "GET", "/api/titles", None).await;
        assert_eq!(titles[0]["title"], "Heat");
        assert_eq!(titles[0]["year"], 1995);
        let id = titles[0]["id"].as_i64().unwrap();
        let (code, t) = call(app.clone(), "GET", &format!("/api/titles/{id}"), None).await;
        assert_eq!(code, 200);
        assert_eq!(t["files"][0]["name"], "Heat (1995).mkv");
        let (_, st) = call(app.clone(), "GET", "/api/status", None).await;
        assert_eq!(st["movies"], 1);
        assert_eq!(st["libraries"][0]["files"], 1);
        assert_eq!(st["work"]["phase"], "idle");
        // Matching failed (no network in tests), so the title waits for the next round.
        assert_eq!(st["waiting"], 1);
        assert_eq!(st["setup_done"], false);
        let (code, _) = call(app.clone(), "POST", "/api/setup/done", None).await;
        assert_eq!(code, 204);
        let (_, st) = call(app.clone(), "GET", "/api/status", None).await;
        assert_eq!(st["setup_done"], true);

        let (_, fl) = call(app.clone(), "GET", &format!("/api/folders?path={}", dir.path().to_string_lossy()), None).await;
        assert_eq!(fl["dirs"][0]["name"], "Films");

        let (code, _) = call(app.clone(), "DELETE", &format!("/api/libraries/{}", lib["id"]), None).await;
        assert_eq!(code, 204);
        let (_, titles) = call(app, "GET", "/api/titles", None).await;
        assert_eq!(titles.as_array().unwrap().len(), 0);
    }
}
