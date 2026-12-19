//! JSON API used by the web UI.

use std::path::{Path, PathBuf};

use axum::{
    extract::{Path as UrlPath, Query, State as St},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Extension, Json, Router,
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
    pub downloads: crate::downloads::Downloads,
    pub meta: Client,
    /// Where the folder picker starts and where Flux looks for media folders.
    pub roots: Vec<PathBuf>,
    pub config_dir: PathBuf,
    /// For testing download sources (user-supplied addresses).
    pub http: reqwest::Client,
    pub started: std::time::Instant,
    /// Wrong passwords and PINs, to slow down guessing.
    pub tries: crate::auth::Tries,
}

impl State {
    #[cfg(test)]
    pub fn test() -> State {
        let db = Db::memory();
        // Tests act as the admin, signed in with the session "test-admin".
        let admin = db.add_profile("Admin", 0, Some("password")).unwrap();
        db.conn()
            .execute("INSERT INTO sessions(token, profile_id, created_at, seen_at) VALUES('test-admin', ?1, ?2, ?2)", rusqlite::params![admin.id, crate::db::now()])
            .unwrap();
        let meta = Client::with_hosts("http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", "http://127.0.0.1:9", std::time::Duration::ZERO);
        let worker = Worker::new(db.clone(), meta.clone());
        State {
            downloads: crate::downloads::Downloads::new(db.clone(), worker.clone(), std::env::temp_dir(), vec![std::env::temp_dir()], false),
            worker,
            db,
            meta,
            roots: vec![std::env::temp_dir()],
            config_dir: std::env::temp_dir(),
            http: crate::sources::client(),
            started: std::time::Instant::now(),
            tries: Default::default(),
        }
    }
}

pub fn routes(state: State) -> Router {
    use crate::auth;
    Router::new()
        .route("/api/profiles", get(auth::list).post(auth::add))
        .route("/api/profiles/{id}", axum::routing::patch(auth::edit).delete(auth::remove))
        .route("/api/login", post(auth::login))
        .route("/api/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .route("/api/requests", get(auth::requests))
        .route("/api/requests/{id}", axum::routing::delete(auth::cancel))
        .route("/api/requests/{id}/approve", post(auth::approve))
        .route("/api/requests/{id}/decline", post(auth::decline))
        .route("/api/status", get(status))
        .route("/api/system", get(system))
        .route("/api/libraries", get(libraries).post(add_library))
        .route("/api/libraries/{id}", axum::routing::delete(remove_library))
        .route("/api/scan", post(scan_now))
        .route("/api/setup/done", post(setup_done))
        .route("/api/folders", get(folders))
        .route("/api/folders/suggest", get(suggest))
        .route("/api/titles", get(titles))
        .route("/api/backdrop", get(backdrop))
        .route("/api/titles/{id}", get(title))
        .route("/api/titles/{id}/rematch", post(rematch))
        .route("/api/settings/tmdb", put(set_tmdb).delete(clear_tmdb))
        .route("/api/settings", get(settings))
        .route("/api/keys", get(keys_list))
        .route("/api/keys/{name}", put(set_key).delete(clear_key))
        .route("/api/settings/prefs", put(set_prefs))
        .route("/api/sources", get(sources).post(add_source))
        .route("/api/sources/{id}", axum::routing::delete(remove_source).patch(toggle_source))
        .route("/api/sources/{id}/test", post(test_source))
        .route("/api/indexers", get(indexers))
        .route("/api/indexers/{id}", post(add_indexer))
        .route("/api/search", get(search))
        .route("/api/explore", get(explore))
        .route("/api/explore/{id}", get(explore_list))
        .route("/api/wishlist", get(wishlist).post(add_wish))
        .route("/api/wishlist/others", get(others_wanted))
        .route("/api/wishlist/{id}", axum::routing::delete(remove_wish).patch(move_wish))
        .route("/api/play/{id}", get(crate::play::info))
        .route("/api/play/{id}/direct", get(crate::play::direct))
        .route("/api/play/{id}/stream", get(crate::play::stream))
        .route("/api/play/{id}/subs/{sid}", get(crate::play::subs))
        .route("/api/play/{id}/frame", get(crate::play::frame))
        .route("/api/progress/{id}", put(crate::play::save_progress).post(crate::play::save_progress))
        .route("/api/continue", get(crate::play::continue_watching))
        .route("/api/downloads", get(downloads).post(add_download))
        .route("/api/downloads/done", axum::routing::delete(clear_downloads))
        .route("/api/downloads/{id}", axum::routing::delete(remove_download))
        .route("/api/downloads/{id}/pause", post(pause_download))
        .route("/api/downloads/{id}/resume", post(resume_download))
        .route("/api/settings/downloads", put(set_download_settings))
        .route_layer(axum::middleware::from_fn_with_state(state.clone(), crate::auth::gate))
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
        "profiles": s.db.profile_count(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// Live machine details for the Server page.
async fn system(St(s): St<State>) -> Json<Value> {
    let libs = s.db.library_bytes();
    let cfg = s.config_dir.clone();
    let (disks, live) = tokio::task::spawn_blocking(move || (crate::system::disks(&libs, &cfg), crate::system::live()))
        .await
        .unwrap_or_default();
    let (sources, sources_on) = s.db.source_count();
    let db_size = std::fs::metadata(s.config_dir.join("flux.db")).map(|m| m.len()).unwrap_or(0);
    Json(json!({
        "disks": disks,
        "live": live,
        "uptime": s.started.elapsed().as_secs(),
        "db_size": db_size,
        "sources": sources,
        "sources_on": sources_on,
        "logs": crate::system::log_lines(),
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

/// GET /api/backdrop: poster pictures for the wall behind Who's watching.
/// Shown before anyone signs in, so it gives the pictures and nothing else.
async fn backdrop(St(s): St<State>) -> Json<Value> {
    Json(json!({ "posters": s.db.posters(60) }))
}

async fn title(St(s): St<State>, Extension(me): crate::auth::Who, UrlPath(id): UrlPath<i64>) -> Response {
    match s.db.title(id, me.id) {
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
            s.db.reset_art();
            crate::explore::forget();
            s.worker.kick();
            Json(json!({ "ok": true })).into_response()
        }
        Ok(false) => err(StatusCode::BAD_REQUEST, "TMDB said no to that key. Check you copied all of it."),
        Err(e) => err(StatusCode::BAD_GATEWAY, &format!("Couldn't reach TMDB: {e}")),
    }
}

async fn keys_list(St(s): St<State>) -> Json<Value> {
    Json(crate::keys::list(&s.db))
}

async fn set_key(St(s): St<State>, UrlPath(name): UrlPath<String>, Json(b): Json<Key>) -> Response {
    use crate::keys::Check;
    let Some(spec) = crate::keys::spec(&name) else { return err(StatusCode::NOT_FOUND, "Flux doesn't know that service.") };
    let key = b.key.trim().to_string();
    if key.len() < spec.min_len || key.contains(char::is_whitespace) {
        return err(StatusCode::BAD_REQUEST, &format!("That doesn't look like a {} key. Copy the whole key and try again.", spec.label));
    }
    match crate::keys::check(&name, &key, &s.meta, &s.http).await {
        Check::Ok => {
            s.db.set_setting(spec.setting, Some(&key));
            match name.as_str() {
                // Films matched before get their details, posters and backdrops from TMDB now.
                "tmdb" => {
                    s.db.reset_matches(Some("movie"));
                    s.db.reset_art();
                    crate::explore::forget();
                }
                "fanart" => s.db.reset_art(),
                _ => {}
            }
            s.worker.kick();
            Json(json!({ "ok": true, "keys": crate::keys::list(&s.db) })).into_response()
        }
        Check::Refused => err(StatusCode::BAD_REQUEST, &format!("{} said no to that key. Check you copied all of it.", spec.label)),
        Check::Unreachable(e) => err(StatusCode::BAD_GATEWAY, &format!("Couldn't reach {}: {e}", spec.label)),
    }
}

async fn clear_key(St(s): St<State>, UrlPath(name): UrlPath<String>) -> Response {
    let Some(spec) = crate::keys::spec(&name) else { return err(StatusCode::NOT_FOUND, "Flux doesn't know that service.") };
    s.db.set_setting(spec.setting, None);
    crate::explore::forget();
    Json(json!({ "ok": true, "keys": crate::keys::list(&s.db) })).into_response()
}

async fn clear_tmdb(St(s): St<State>) -> StatusCode {
    s.db.set_setting("tmdb_key", None);
    crate::explore::forget();
    StatusCode::NO_CONTENT
}

// ---------- settings ----------

/// Every preference, its default and the values it may take.
/// Stored as one JSON object under the "prefs" setting.
fn prefs_defaults() -> Value {
    json!({
        "quality": "balanced",
        "upgrade_days": 14,
        "audio_lang": "original",
        "sub_lang": "en",
        "subs": "foreign",
        "sub_size": 5,
        "skip_intros": true,
        "autoplay_next": true,
        "rate_prompt": true,
        "organize": true,
    })
}

fn pref_ok(key: &str, v: &Value) -> bool {
    match key {
        "quality" => matches!(v.as_str(), Some("small" | "balanced" | "best" | "4k")),
        "upgrade_days" => matches!(v.as_i64(), Some(0 | 7 | 14 | 30)),
        "audio_lang" | "sub_lang" => v.as_str().map(|s| (2..=8).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphabetic())).unwrap_or(false),
        "subs" => matches!(v.as_str(), Some("off" | "foreign" | "always")),
        "sub_size" => matches!(v.as_i64(), Some(3..=9)),
        "skip_intros" | "autoplay_next" | "rate_prompt" | "organize" => v.is_boolean(),
        _ => false,
    }
}

pub(crate) fn prefs(db: &Db) -> Value {
    let mut p = prefs_defaults();
    if let Some(Value::Object(saved)) = db.setting("prefs").and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        for (k, v) in saved {
            if pref_ok(&k, &v) {
                p[k] = v;
            }
        }
    }
    p
}

async fn settings(St(s): St<State>) -> Json<Value> {
    Json(json!({
        "prefs": prefs(&s.db),
        "tmdb": s.db.setting("tmdb_key").is_some(),
        "keys": crate::keys::list(&s.db),
        "sources": s.db.sources(),
        "libraries": s.db.libraries(),
        "version": env!("CARGO_PKG_VERSION"),
        "config_dir": s.config_dir,
        "roots": s.roots,
        "downloads": s.downloads.settings(),
    }))
}

// ---------- downloads ----------

async fn downloads(St(s): St<State>) -> Json<Value> {
    Json(json!({ "items": s.downloads.list(), "settings": s.downloads.settings() }))
}

/// POST /api/downloads: the admin downloads; anyone else asks the admin.
async fn add_download(St(s): St<State>, Extension(me): crate::auth::Who, Json(v): Json<Value>) -> Response {
    let Ok(b) = serde_json::from_value::<crate::downloads::NewDownload>(v.clone()) else { return err(StatusCode::BAD_REQUEST, "That isn't a download Flux understands.") };
    if !me.admin {
        if b.magnet.as_deref().unwrap_or("").is_empty() && b.link.as_deref().unwrap_or("").is_empty() {
            return err(StatusCode::BAD_REQUEST, "That release has no magnet or torrent link.");
        }
        let id = s.db.add_request(me.id, &b, v["size"].as_i64());
        return (StatusCode::ACCEPTED, Json(json!({ "requested": id }))).into_response();
    }
    match s.downloads.add(b).await {
        Ok(id) => Json(json!({ "id": id })).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

async fn pause_download(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    match s.downloads.pause(id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

async fn resume_download(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    match s.downloads.resume(id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

async fn remove_download(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    match s.downloads.remove(id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err(StatusCode::NOT_FOUND, &e),
    }
}

async fn clear_downloads(St(s): St<State>) -> StatusCode {
    s.downloads.clear_done();
    StatusCode::NO_CONTENT
}

#[derive(Deserialize)]
struct DownloadSettings {
    dir: Option<String>,
    /// "films" | "shows", with the library folder to file them into (null = automatic).
    target: Option<String>,
    #[serde(default)]
    library: Option<i64>,
}

async fn set_download_settings(St(s): St<State>, Json(b): Json<DownloadSettings>) -> Response {
    if let Some(dir) = b.dir {
        if let Err(e) = s.downloads.set_dir(&dir) {
            return err(StatusCode::BAD_REQUEST, &e);
        }
    }
    if let Some(t) = b.target {
        if let Err(e) = s.downloads.set_target(&t, b.library) {
            return err(StatusCode::BAD_REQUEST, &e);
        }
    }
    Json(s.downloads.settings()).into_response()
}

async fn set_prefs(St(s): St<State>, Json(b): Json<Value>) -> Response {
    let Value::Object(changes) = b else { return err(StatusCode::BAD_REQUEST, "Send an object of settings.") };
    let mut p = prefs(&s.db);
    for (k, v) in changes {
        if !pref_ok(&k, &v) {
            return err(StatusCode::BAD_REQUEST, &format!("{k} can't be set to {v}."));
        }
        p[k] = v;
    }
    s.db.set_setting("prefs", Some(&p.to_string()));
    Json(p).into_response()
}

// ---------- download sources ----------

async fn sources(St(s): St<State>) -> Json<Value> {
    Json(json!(s.db.sources()))
}

#[derive(Deserialize)]
struct NewSource {
    url: String,
    #[serde(default)]
    name: String,
}

async fn add_source(St(s): St<State>, Json(b): Json<NewSource>) -> Response {
    let url = b.url.trim();
    if url.is_empty() {
        return err(StatusCode::BAD_REQUEST, "Paste a feed or add-on address first.");
    }
    // Stremio links open the app; the same add-on is served over https.
    let url = url.strip_prefix("stremio://").map(|r| format!("https://{r}")).unwrap_or_else(|| url.to_string());
    match crate::sources::test(&s.http, &url).await {
        Ok(found) => {
            let name = if b.name.trim().is_empty() { found.name } else { b.name.trim().to_string() };
            match s.db.add_source(&name, found.kind, &url) {
                Ok(id) => Json(json!({ "id": id, "name": name, "kind": found.kind })).into_response(),
                Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        Err(msg) => err(StatusCode::BAD_REQUEST, &msg),
    }
}

async fn test_source(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    let Some(url) = s.db.source_url(id) else { return err(StatusCode::NOT_FOUND, "No such source.") };
    let res = match crate::indexers::builtin_id(&url).and_then(crate::indexers::def) {
        Some(d) => test_builtin(&s.http, d).await,
        None => crate::sources::test(&s.http, &url).await.map(|_| ()),
    };
    s.db.source_checked(id, res.as_ref().err().map(String::as_str));
    match res {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(msg) => Json(json!({ "ok": false, "problem": msg })).into_response(),
    }
}

#[derive(Deserialize)]
struct Toggle {
    enabled: bool,
}

async fn toggle_source(St(s): St<State>, UrlPath(id): UrlPath<i64>, Json(b): Json<Toggle>) -> Response {
    if s.db.set_source_enabled(id, b.enabled) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        err(StatusCode::NOT_FOUND, "No such source.")
    }
}

async fn remove_source(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    if s.db.remove_source(id) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        err(StatusCode::NOT_FOUND, "No such source.")
    }
}

// ---------- explore and wishlist ----------

async fn explore(St(s): St<State>, Extension(me): crate::auth::Who) -> Response {
    let key = s.db.setting("tmdb_key");
    match crate::explore::lists(&s.meta, key.as_deref()).await {
        Ok(mut v) => {
            let lib = s.db.library_index();
            let wish = s.db.wishlist(me.id);
            for sec in v["sections"].as_array_mut().into_iter().flatten() {
                if let Some(items) = sec["items"].as_array_mut() {
                    crate::explore::mark(items, &lib, &wish);
                }
            }
            Json(v).into_response()
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, &format!("Couldn't load Explore right now ({e}). Flux tries again when you come back.")),
    }
}

#[derive(Deserialize)]
struct PageQ {
    page: Option<i64>,
}

/// "See all" on Explore: one list, a page at a time.
async fn explore_list(St(s): St<State>, Extension(me): crate::auth::Who, UrlPath(id): UrlPath<String>, Query(q): Query<PageQ>) -> Response {
    let key = s.db.setting("tmdb_key");
    if !crate::explore::known(&id, key.is_some()) {
        return err(StatusCode::NOT_FOUND, "Explore has no list by that name. Go back to Explore and pick one.");
    }
    match crate::explore::list_page(&s.meta, key.as_deref(), &id, q.page.unwrap_or(1)).await {
        Ok(mut v) => {
            if let Some(items) = v["items"].as_array_mut() {
                crate::explore::mark(items, &s.db.library_index(), &s.db.wishlist(me.id));
            }
            Json(v).into_response()
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, &format!("Couldn't load this list right now ({e}). Scroll again to retry.")),
    }
}

/// The signed-in profile's own wishlist.
async fn wishlist(St(s): St<State>, Extension(me): crate::auth::Who) -> Json<Value> {
    let mut items = s.db.wishlist(me.id);
    crate::explore::mark(&mut items, &s.db.library_index(), &[]);
    Json(json!(items))
}

/// For the admin: what the other profiles are looking for.
async fn others_wanted(St(s): St<State>, Extension(me): crate::auth::Who) -> Json<Value> {
    let mut items = s.db.others_wanted(me.id);
    crate::explore::mark(&mut items, &s.db.library_index(), &[]);
    Json(json!(items))
}

#[derive(Deserialize)]
struct Wish {
    item: Value,
    state: String,
}

async fn add_wish(St(s): St<State>, Extension(me): crate::auth::Who, Json(b): Json<Wish>) -> Response {
    if !matches!(b.state.as_str(), "get" | "saved") {
        return err(StatusCode::BAD_REQUEST, "Pick Get it or Save for later.");
    }
    let ok = b.item["key"].as_str().map(|k| k.starts_with("tmdb:") || k.starts_with("tvmaze:")).unwrap_or(false)
        && matches!(b.item["kind"].as_str(), Some("movie" | "show"))
        && b.item["title"].as_str().map(|t| !t.trim().is_empty()).unwrap_or(false);
    if !ok {
        return err(StatusCode::BAD_REQUEST, "That isn't a title Flux knows.");
    }
    match s.db.wish(me.id, &b.item, &b.state) {
        Ok(id) => Json(json!({ "id": id })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct WishState {
    state: String,
}

async fn move_wish(St(s): St<State>, Extension(me): crate::auth::Who, UrlPath(id): UrlPath<i64>, Json(b): Json<WishState>) -> Response {
    if !matches!(b.state.as_str(), "get" | "saved") {
        return err(StatusCode::BAD_REQUEST, "Pick Get it or Save for later.");
    }
    if s.db.set_wish_state(me.id, id, &b.state) { StatusCode::NO_CONTENT.into_response() } else { err(StatusCode::NOT_FOUND, "Not on the wishlist.") }
}

async fn remove_wish(St(s): St<State>, Extension(me): crate::auth::Who, UrlPath(id): UrlPath<i64>) -> Response {
    if s.db.unwish(me.id, id) { StatusCode::NO_CONTENT.into_response() } else { err(StatusCode::NOT_FOUND, "Not on the wishlist.") }
}

// ---------- indexers and search ----------

async fn indexers(St(s): St<State>) -> Json<Value> {
    let rows: Vec<(String, i64, bool)> = s.db.source_rows().into_iter().map(|r| (r.0, r.1, r.2)).collect();
    Json(json!({ "catalog": crate::indexers::catalog(&rows), "sources": s.db.sources() }))
}

/// A built-in indexer works when a search on it answers (an empty answer is fine).
async fn test_builtin(http: &reqwest::Client, d: &crate::indexers::Def) -> Result<(), String> {
    let q = crate::indexers::Query {
        text: if d.good_for == "Anime" { "one piece".into() } else { "big buck bunny".into() },
        imdb: Some("tt0903747".into()),
        ..Default::default()
    };
    crate::indexers::search_builtin(http, d, &q)
        .await
        .map(|_| ())
        .map_err(|e| format!("{} can't be reached from your server right now ({e}). Some internet providers block it.", d.name))
}

async fn add_indexer(St(s): St<State>, UrlPath(id): UrlPath<String>) -> Response {
    let Some(d) = crate::indexers::def(&id) else { return err(StatusCode::NOT_FOUND, "Flux doesn't know that indexer.") };
    let url = crate::indexers::builtin_url(d.id);
    if let Some(row) = s.db.source_rows().into_iter().find(|r| r.0 == url) {
        s.db.set_source_enabled(row.1, true);
        return Json(json!({ "id": row.1 })).into_response();
    }
    if let Err(e) = test_builtin(&s.http, d).await {
        return err(StatusCode::BAD_GATEWAY, &e);
    }
    match s.db.add_source(d.name, "builtin", &url) {
        Ok(id) => Json(json!({ "id": id })).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct SearchQ {
    #[serde(default)]
    q: String,
    imdb: Option<String>,
    kind: Option<String>,
    season: Option<i32>,
    episode: Option<i32>,
}

async fn search(St(s): St<State>, Query(p): Query<SearchQ>) -> Response {
    use crate::indexers as ix;
    let imdb = p.imdb.filter(|i| i.starts_with("tt") && i[2..].chars().all(|c| c.is_ascii_digit()) && i.len() > 3);
    if p.q.trim().is_empty() && imdb.is_none() {
        return err(StatusCode::BAD_REQUEST, "Type what to look for.");
    }
    let q = ix::Query { text: p.q.trim().to_string(), imdb, kind: p.kind, season: p.season, episode: p.episode };
    let mut set = tokio::task::JoinSet::new();
    for (url, _, enabled, name, kind) in s.db.source_rows() {
        if !enabled {
            continue;
        }
        let (http, q) = (s.http.clone(), q.clone());
        set.spawn(async move {
            let work = async {
                if let Some(d) = ix::builtin_id(&url).and_then(ix::def) {
                    ix::search_builtin(&http, d, &q).await
                } else if kind == "addon" {
                    ix::search_addon(&http, &name, &url, &q).await
                } else {
                    ix::search_feed(&http, &name, &url, &q).await
                }
            };
            let res = tokio::time::timeout(std::time::Duration::from_secs(20), work).await.unwrap_or_else(|_| Err("took too long".into()));
            (name, res)
        });
    }
    let mut hits: Vec<ix::Hit> = vec![];
    let mut report = vec![];
    while let Some(Ok((name, res))) = set.join_next().await {
        match res {
            Ok(h) => {
                report.push(json!({ "name": name, "found": h.len() }));
                hits.extend(h);
            }
            Err(e) => report.push(json!({ "name": name, "found": 0, "problem": e })),
        }
    }
    // The same release often comes from several indexers: keep the best-seeded copy.
    let hash = |h: &ix::Hit| {
        h.magnet.as_deref().and_then(|m| m.split("btih:").nth(1)).map(|x| x.split('&').next().unwrap_or(x).to_ascii_lowercase())
    };
    hits.sort_by(|a, b| b.seeders.cmp(&a.seeders).then(b.size.cmp(&a.size)));
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| hash(h).map(|x| seen.insert(x)).unwrap_or(true));
    hits.truncate(200);
    report.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Json(json!({ "hits": hits, "sources": report })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn call(app: Router, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let mut req = Request::builder().method(method).uri(uri).header("cookie", "flux_session=test-admin");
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

    /// A request as someone else: `cookie` is the raw Cookie header ("" = nobody).
    async fn call_as(app: Router, cookie: &str, method: &str, uri: &str, body: Option<Value>) -> (u16, Value, Option<String>) {
        let mut req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
        if !cookie.is_empty() {
            req = req.header("cookie", cookie);
        }
        let res = app.oneshot(req.body(body.map(|b| Body::from(b.to_string())).unwrap_or_default()).unwrap()).await.unwrap();
        let code = res.status().as_u16();
        let set = res.headers().get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
        (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null), set)
    }

    #[tokio::test]
    async fn profiles_sign_in_and_ask_the_admin_to_download() {
        let state = State::test();
        let app = routes(state.clone());
        let admin = "flux_session=test-admin";

        // Nobody signed in: the picker works, the rest does not.
        let (c, v, _) = call_as(app.clone(), "", "GET", "/api/profiles", None).await;
        assert_eq!(c, 200);
        assert_eq!(v["profiles"][0]["admin"], true);
        assert_eq!(v["profiles"][0]["locked"], true);
        assert_eq!(call_as(app.clone(), "", "GET", "/api/titles", None).await.0, 401);
        assert_eq!(call_as(app.clone(), "flux_session=made-up", "GET", "/api/titles", None).await.0, 401);
        // Only the admin adds profiles; a PIN is digits.
        assert_eq!(call_as(app.clone(), "", "POST", "/api/profiles", Some(json!({"name": "Rui"}))).await.0, 401);
        assert_eq!(call_as(app.clone(), admin, "POST", "/api/profiles", Some(json!({"name": "Rui", "secret": "12ab"}))).await.0, 400);
        let (c, v, _) = call_as(app.clone(), admin, "POST", "/api/profiles", Some(json!({"name": "Rui", "color": 2, "secret": "1234"}))).await;
        assert_eq!(c, 200, "{v}");
        let rui = v["profile"]["id"].as_i64().unwrap();

        // Signing in needs the PIN.
        let (c, _, _) = call_as(app.clone(), "", "POST", "/api/login", Some(json!({"id": rui, "secret": "9999"}))).await;
        assert_eq!(c, 403);
        let (c, v, set) = call_as(app.clone(), "", "POST", "/api/login", Some(json!({"id": rui, "secret": "1234"}))).await;
        assert_eq!(c, 200);
        assert_eq!(v["me"]["name"], "Rui");
        let rui_c = set.unwrap();
        let (_, v, _) = call_as(app.clone(), &rui_c, "GET", "/api/me", None).await;
        assert_eq!(v["me"]["admin"], false);

        // Rui watches but can't change the server.
        assert_eq!(call_as(app.clone(), &rui_c, "GET", "/api/titles", None).await.0, 200);
        assert_eq!(call_as(app.clone(), &rui_c, "GET", "/api/continue", None).await.0, 200);
        assert_eq!(call_as(app.clone(), &rui_c, "GET", "/api/settings", None).await.0, 403);
        assert_eq!(call_as(app.clone(), &rui_c, "POST", "/api/libraries", Some(json!({"path": "/tmp", "kind": "mixed"}))).await.0, 403);
        assert_eq!(call_as(app.clone(), &rui_c, "PATCH", &format!("/api/profiles/{rui}"), Some(json!({"secret": ""}))).await.0, 403);

        // A download from Rui becomes a request for the admin.
        let dl = json!({"magnet": "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567", "name": "Heat 1995 1080p", "kind": "movie", "title": "Heat", "year": 1995, "size": 7000000000i64});
        let (c, v, _) = call_as(app.clone(), &rui_c, "POST", "/api/downloads", Some(dl.clone())).await;
        assert_eq!(c, 202);
        let req = v["requested"].as_i64().unwrap();
        // Asking twice is still one request.
        assert_eq!(call_as(app.clone(), &rui_c, "POST", "/api/downloads", Some(dl)).await.1["requested"], req);
        assert!(state.downloads.list().is_empty());
        let (_, v, _) = call_as(app.clone(), admin, "GET", "/api/requests", None).await;
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["by"]["name"], "Rui");
        assert_eq!(v[0]["size"], 7000000000i64);
        let (_, v, _) = call_as(app.clone(), admin, "GET", "/api/me", None).await;
        assert_eq!(v["requests"], 1);
        assert_eq!(call_as(app.clone(), &rui_c, "POST", &format!("/api/requests/{req}/approve"), None).await.0, 403);
        assert_eq!(call_as(app.clone(), admin, "POST", &format!("/api/requests/{req}/decline"), None).await.0, 204);
        let (_, v, _) = call_as(app.clone(), &rui_c, "GET", "/api/requests", None).await;
        assert_eq!(v[0]["state"], "declined");

        // Signing out ends the session.
        call_as(app.clone(), &rui_c, "POST", "/api/logout", None).await;
        assert_eq!(call_as(app.clone(), &rui_c, "GET", "/api/titles", None).await.0, 401);
        // Removing Rui; the admin stays.
        assert_eq!(call_as(app.clone(), admin, "DELETE", &format!("/api/profiles/{rui}"), None).await.0, 204);
        assert_eq!(call_as(app.clone(), admin, "DELETE", "/api/profiles/1", None).await.0, 400);
    }

    #[tokio::test]
    async fn the_first_profile_is_the_admin() {
        let mut state = State::test();
        state.db = Db::memory();
        let app = routes(state.clone());
        let (_, v, _) = call_as(app.clone(), "", "GET", "/api/status", None).await;
        assert_eq!(v["profiles"], 0);
        assert_eq!(call_as(app.clone(), "", "POST", "/api/profiles", Some(json!({"name": "Filipe"}))).await.0, 400);
        assert_eq!(call_as(app.clone(), "", "POST", "/api/profiles", Some(json!({"name": "Filipe", "secret": "short"}))).await.0, 400);
        let (c, v, set) = call_as(app.clone(), "", "POST", "/api/profiles", Some(json!({"name": "Filipe", "secret": "long enough"}))).await;
        assert_eq!(c, 200);
        assert_eq!(v["profile"]["admin"], true);
        let me = set.unwrap();
        assert_eq!(call_as(app.clone(), &me, "GET", "/api/settings", None).await.0, 200);
        // The second one made without signing in is refused.
        assert_eq!(call_as(app.clone(), "", "POST", "/api/profiles", Some(json!({"name": "Eve", "secret": "long enough"}))).await.0, 401);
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

    #[tokio::test]
    async fn preferences_are_checked_and_kept() {
        let state = State::test();
        let app = routes(state.clone());
        let (_, v) = call(app.clone(), "GET", "/api/settings", None).await;
        assert_eq!(v["prefs"]["quality"], "balanced");
        assert_eq!(v["sources"], json!([]));
        let (code, _) = call(app.clone(), "PUT", "/api/settings/prefs", Some(json!({"quality": "huge"}))).await;
        assert_eq!(code, 400);
        let (code, v) = call(app.clone(), "PUT", "/api/settings/prefs", Some(json!({"quality": "4k", "sub_size": 6}))).await;
        assert_eq!(code, 200);
        assert_eq!(v["sub_size"], 6);
        let (_, v) = call(app, "GET", "/api/settings", None).await;
        assert_eq!(v["prefs"]["quality"], "4k");
        assert_eq!(v["prefs"]["skip_intros"], true);
    }

    #[tokio::test]
    async fn search_asks_every_source_and_merges_the_answers() {
        async fn feed(Query(p): Query<std::collections::HashMap<String, String>>) -> String {
            if p.get("t").map(String::as_str) == Some("caps") {
                return r#"<caps><server title="Feed"/></caps>"#.into();
            }
            format!(
                r#"<rss><channel><item><title>{} 1080p</title><torznab:attr name="seeders" value="5"/><torznab:attr name="infohash" value="AA"/></item>
<item><title>Dup</title><torznab:attr name="seeders" value="1"/><torznab:attr name="infohash" value="bb"/></item></channel></rss>"#,
                p.get("q").cloned().unwrap_or_default()
            )
        }
        let mock = Router::new()
            .route("/api", get(feed))
            .route("/a/manifest.json", get(|| async { Json(json!({"name": "Addon", "resources": ["stream"]})) }))
            .route("/a/stream/movie/tt0113277.json", get(|| async { Json(json!({"streams": [{"name": "A", "title": "Heat 2160p\n👤 50", "infoHash": "BB"}]})) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, mock).await.unwrap() });

        let app = routes(State::test());
        let (code, _) = call(app.clone(), "POST", "/api/sources", Some(json!({"url": format!("http://{at}/api?apikey=k")}))).await;
        assert_eq!(code, 200);
        let (code, _) = call(app.clone(), "POST", "/api/sources", Some(json!({"url": format!("http://{at}/a/manifest.json")}))).await;
        assert_eq!(code, 200);
        let (code, v) = call(app.clone(), "GET", "/api/search?q=Heat&imdb=tt0113277&kind=movie", None).await;
        assert_eq!(code, 200, "{v}");
        let hits = v["hits"].as_array().unwrap();
        // bb came from both sources: only the better-seeded copy stays.
        assert_eq!(hits.len(), 2, "{v}");
        assert_eq!(hits[0]["seeders"], 50);
        assert_eq!(hits[1]["title"], "Heat 1080p");
        assert_eq!(v["sources"].as_array().unwrap().len(), 2);
        let (code, _) = call(app.clone(), "GET", "/api/search?q=", None).await;
        assert_eq!(code, 400);
        let (_, v) = call(app.clone(), "GET", "/api/indexers", None).await;
        assert_eq!(v["catalog"][0]["id"], "nyaa");
        assert_eq!(v["catalog"][0]["enabled"], false);
        let (code, _) = call(app, "POST", "/api/indexers/nope", None).await;
        assert_eq!(code, 404);
    }

    #[tokio::test]
    async fn keys_are_listed_but_never_shown() {
        let state = State::test();
        let app = routes(state.clone());
        let (_, v) = call(app.clone(), "GET", "/api/keys", None).await;
        assert_eq!(v[1]["name"], "fanart");
        assert_eq!(v[1]["set"], false);
        let (code, _) = call(app.clone(), "PUT", "/api/keys/nope", Some(json!({"key": "x"}))).await;
        assert_eq!(code, 404);
        let (code, _) = call(app.clone(), "PUT", "/api/keys/fanart", Some(json!({"key": "short"}))).await;
        assert_eq!(code, 400);
        state.db.set_setting("key_fanart", Some("0123456789abcdef0123"));
        let (_, v) = call(app.clone(), "GET", "/api/settings", None).await;
        assert_eq!(v["keys"][1]["set"], true);
        assert!(!v.to_string().contains("0123456789abcdef"));
        let (code, v) = call(app, "DELETE", "/api/keys/fanart", None).await;
        assert_eq!(code, 200);
        assert_eq!(v["keys"][1]["set"], false);
    }

    #[tokio::test]
    async fn sources_are_tested_before_saving() {
        // A tiny feed and add-on to test against.
        let mock = Router::new()
            .route("/api", get(|| async { r#"<?xml version="1.0"?><caps><server title="My Prowlarr"/></caps>"# }))
            .route("/cfg/manifest.json", get(|| async { Json(json!({"name": "Some Add-on", "resources": ["stream"]})) }))
            .route("/nope/manifest.json", get(|| async { Json(json!({"name": "Catalog only", "resources": ["catalog"]})) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, mock).await.unwrap() });

        let app = routes(State::test());
        let (code, v) = call(app.clone(), "POST", "/api/sources", Some(json!({"url": format!("http://{at}/api?apikey=secret")}))).await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["name"], "My Prowlarr");
        let (code, v) = call(app.clone(), "POST", "/api/sources", Some(json!({"url": format!("http://{at}/cfg/manifest.json")}))).await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["kind"], "addon");
        let (code, v) = call(app.clone(), "POST", "/api/sources", Some(json!({"url": format!("http://{at}/nope/manifest.json")}))).await;
        assert_eq!(code, 400);
        assert!(v["error"].as_str().unwrap().contains("doesn't offer streams"));
        let (code, _) = call(app.clone(), "POST", "/api/sources", Some(json!({"url": "not a url"}))).await;
        assert_eq!(code, 400);

        let (_, list) = call(app.clone(), "GET", "/api/sources", None).await;
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert!(!list.to_string().contains("secret"));
        let id = list[0]["id"].as_i64().unwrap();
        let (_, v) = call(app.clone(), "POST", &format!("/api/sources/{id}/test"), None).await;
        assert_eq!(v["ok"], true);
        let (code, _) = call(app.clone(), "PATCH", &format!("/api/sources/{id}"), Some(json!({"enabled": false}))).await;
        assert_eq!(code, 204);
        let (code, _) = call(app.clone(), "DELETE", &format!("/api/sources/{id}"), None).await;
        assert_eq!(code, 204);
        let (_, list) = call(app, "GET", "/api/sources", None).await;
        assert_eq!(list.as_array().unwrap().len(), 1);
    }
}
