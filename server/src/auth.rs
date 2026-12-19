//! Profiles, sign-in and who may do what.
//!
//! The first profile is the admin and needs a password. Other profiles may have a
//! PIN. Picking a profile starts a session (an HttpOnly cookie). Watching works
//! for every profile; changing the server (folders, settings, sources) and
//! downloading are for the admin only. Other profiles ask for a download and the
//! admin approves or declines it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Path as UrlPath, Request, State as St},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::State;
use crate::db::{now, Db};

pub const COOKIE: &str = "flux_session";
const MAX_PROFILES: i64 = 12;
/// Sessions end after this long without use. The admin's ends sooner.
const IDLE: i64 = 30 * 86400;
const ADMIN_IDLE: i64 = 12 * 3600;

/// The profile behind a request.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Me {
    pub id: i64,
    pub name: String,
    pub admin: bool,
    pub color: i64,
}

/// Wrong passwords and PINs per profile, to slow down guessing.
#[derive(Clone, Default)]
pub struct Tries(Arc<Mutex<HashMap<i64, (u32, Instant)>>>);

impl Tries {
    /// Seconds to wait before the next try, if any.
    fn wait(&self, id: i64) -> Option<u64> {
        let m = self.0.lock().unwrap();
        let (n, at) = *m.get(&id)?;
        if n < 5 {
            return None;
        }
        // 5 wrong tries: 30 s, then doubling, up to 15 minutes.
        let lock = Duration::from_secs((30u64 << (n - 5).min(5)).min(900));
        let gone = at.elapsed();
        (gone < lock).then(|| (lock - gone).as_secs().max(1))
    }
    fn fail(&self, id: i64) {
        let mut m = self.0.lock().unwrap();
        let e = m.entry(id).or_insert((0, Instant::now()));
        e.0 += 1;
        e.1 = Instant::now();
    }
    fn clear(&self, id: i64) {
        self.0.lock().unwrap().remove(&id);
    }
}

pub fn hash(secret: &str) -> String {
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).expect("no randomness");
    let salt = SaltString::encode_b64(&salt).expect("salt");
    Argon2::default().hash_password(secret.as_bytes(), &salt).expect("hash").to_string()
}

fn verify(secret: &str, stored: &str) -> bool {
    PasswordHash::new(stored).map(|h| Argon2::default().verify_password(secret.as_bytes(), &h).is_ok()).unwrap_or(false)
}

fn token() -> String {
    let mut b = [0u8; 32];
    getrandom::getrandom(&mut b).expect("no randomness");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn me_row(r: &rusqlite::Row) -> rusqlite::Result<Me> {
    Ok(Me { id: r.get(0)?, name: r.get(1)?, admin: r.get::<_, i64>(2)? == 1, color: r.get(3)? })
}

impl Db {
    pub fn profile_count(&self) -> i64 {
        self.conn().query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0)).unwrap_or(0)
    }

    pub fn profiles(&self) -> Vec<Value> {
        let c = self.conn();
        let mut st = c.prepare("SELECT id, name, admin, color, secret IS NOT NULL FROM profiles ORDER BY admin DESC, id").unwrap();
        st.query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "admin": r.get::<_, i64>(2)? == 1,
                "color": r.get::<_, i64>(3)?, "locked": r.get::<_, bool>(4)?,
            }))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }

    pub fn profile(&self, id: i64) -> Option<(Me, Option<String>)> {
        self.conn()
            .query_row("SELECT id, name, admin, color, secret FROM profiles WHERE id = ?1", [id], |r| Ok((me_row(r)?, r.get(4)?)))
            .optional()
            .ok()
            .flatten()
    }

    /// Adds a profile. The very first one becomes the admin and takes over any
    /// watch progress saved before profiles existed.
    pub fn add_profile(&self, name: &str, color: i64, secret: Option<&str>) -> Result<Me, String> {
        let mut c = self.conn();
        let tx = c.transaction().map_err(|e| e.to_string())?;
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0)).unwrap_or(0);
        if n >= MAX_PROFILES {
            return Err(format!("Flux has room for {MAX_PROFILES} profiles."));
        }
        let admin = n == 0;
        let res = tx.execute(
            "INSERT INTO profiles(name, admin, color, secret, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![name, admin as i64, color, secret.map(hash), now()],
        );
        if let Err(e) = res {
            return Err(if e.to_string().contains("UNIQUE") { format!("There's already a profile called {name}.") } else { e.to_string() });
        }
        let id = tx.last_insert_rowid();
        if admin {
            let _ = tx.execute(
                "INSERT OR IGNORE INTO watch(profile_id, file_id, position, duration, watched, updated_at)
                 SELECT ?1, file_id, position, duration, watched, updated_at FROM progress",
                [id],
            );
            let _ = tx.execute("DELETE FROM progress", []);
            // So does a wishlist from before profiles existed.
            let _ = tx.execute("UPDATE wishlist SET profile_id = ?1 WHERE profile_id IS NULL", [id]);
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Me { id, name: name.to_string(), admin, color })
    }

    pub fn edit_profile(&self, id: i64, name: Option<&str>, color: Option<i64>, secret: Option<Option<&str>>) -> Result<(), String> {
        let c = self.conn();
        if let Some(n) = name {
            c.execute("UPDATE profiles SET name = ?2 WHERE id = ?1", params![id, n]).map_err(|e| {
                if e.to_string().contains("UNIQUE") { format!("There's already a profile called {n}.") } else { e.to_string() }
            })?;
        }
        if let Some(col) = color {
            let _ = c.execute("UPDATE profiles SET color = ?2 WHERE id = ?1", params![id, col]);
        }
        if let Some(s) = secret {
            let _ = c.execute("UPDATE profiles SET secret = ?2 WHERE id = ?1", params![id, s.map(hash)]);
            // A new password or PIN signs that profile out everywhere else.
            let _ = c.execute("DELETE FROM sessions WHERE profile_id = ?1", [id]);
        }
        Ok(())
    }

    pub fn remove_profile(&self, id: i64) -> bool {
        self.conn().execute("DELETE FROM profiles WHERE id = ?1 AND admin = 0", [id]).map(|n| n > 0).unwrap_or(false)
    }

    pub fn new_session(&self, profile: i64) -> String {
        let t = token();
        let c = self.conn();
        let _ = c.execute("INSERT INTO sessions(token, profile_id, created_at, seen_at) VALUES(?1, ?2, ?3, ?3)", params![t, profile, now()]);
        // Tidy up sessions nobody used for a long time.
        let _ = c.execute("DELETE FROM sessions WHERE seen_at < ?1", [now() - IDLE]);
        t
    }

    pub fn session(&self, token: &str) -> Option<Me> {
        let c = self.conn();
        let (me, seen): (Me, i64) = c
            .query_row(
                "SELECT p.id, p.name, p.admin, p.color, s.seen_at FROM sessions s JOIN profiles p ON p.id = s.profile_id WHERE s.token = ?1",
                [token],
                |r| Ok((me_row(r)?, r.get(4)?)),
            )
            .optional()
            .ok()??;
        let t = now();
        if t - seen > if me.admin { ADMIN_IDLE } else { IDLE } {
            let _ = c.execute("DELETE FROM sessions WHERE token = ?1", [token]);
            return None;
        }
        if t - seen > 60 {
            let _ = c.execute("UPDATE sessions SET seen_at = ?2 WHERE token = ?1", params![token, t]);
        }
        Some(me)
    }

    pub fn end_session(&self, token: &str) {
        let _ = self.conn().execute("DELETE FROM sessions WHERE token = ?1", [token]);
    }

    // ---------- download requests ----------

    pub fn add_request(&self, profile: i64, b: &crate::downloads::NewDownload, size: Option<i64>) -> i64 {
        let c = self.conn();
        // Asking twice for the same release is the same request.
        let key = b.magnet.clone().or(b.link.clone()).unwrap_or_default();
        let dup: Option<i64> = c
            .query_row(
                "SELECT id FROM requests WHERE profile_id = ?1 AND state = 'waiting' AND json_extract(body, '$.key') = ?2",
                params![profile, key],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(id) = dup {
            return id;
        }
        let mut body = serde_json::to_value(b).unwrap_or(Value::Null);
        body["key"] = json!(key);
        let _ = c.execute(
            "INSERT INTO requests(profile_id, name, kind, title, year, poster, size, body, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![profile, b.name, b.kind, b.title, b.year, b.poster, size, body.to_string(), now()],
        );
        c.last_insert_rowid()
    }

    /// Requests: the admin sees everyone's, a profile sees its own.
    pub fn requests(&self, who: &Me) -> Vec<Value> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT r.id, r.name, r.kind, r.title, r.year, r.poster, r.size, r.state, r.created_at, r.decided_at, p.id, p.name, p.color, r.download_id
                 FROM requests r JOIN profiles p ON p.id = r.profile_id
                 WHERE (?1 OR r.profile_id = ?2) AND (r.state = 'waiting' OR r.decided_at > ?3)
                 ORDER BY r.state = 'waiting' DESC, r.created_at DESC",
            )
            .unwrap();
        // Decided requests stay listed for two weeks.
        st.query_map(params![who.admin, who.id, now() - 14 * 86400], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                "title": r.get::<_, Option<String>>(3)?, "year": r.get::<_, Option<i32>>(4)?, "poster": r.get::<_, Option<String>>(5)?,
                "size": r.get::<_, Option<i64>>(6)?, "state": r.get::<_, String>(7)?, "at": r.get::<_, i64>(8)?,
                "decided_at": r.get::<_, Option<i64>>(9)?,
                "by": { "id": r.get::<_, i64>(10)?, "name": r.get::<_, String>(11)?, "color": r.get::<_, i64>(12)? },
                "download_id": r.get::<_, Option<i64>>(13)?,
            }))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }

    pub fn waiting_requests(&self) -> i64 {
        self.conn().query_row("SELECT COUNT(*) FROM requests WHERE state = 'waiting'", [], |r| r.get(0)).unwrap_or(0)
    }

    fn request_body(&self, id: i64) -> Option<(i64, String, crate::downloads::NewDownload)> {
        let (pid, state, body): (i64, String, String) = self
            .conn()
            .query_row("SELECT profile_id, state, body FROM requests WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .ok()??;
        Some((pid, state, serde_json::from_str(&body).ok()?))
    }

    fn decide(&self, id: i64, state: &str, download: Option<i64>) {
        let _ = self.conn().execute(
            "UPDATE requests SET state = ?2, download_id = ?3, decided_at = ?4 WHERE id = ?1",
            params![id, state, download, now()],
        );
    }
}

// ---------- the gate in front of /api ----------

#[derive(PartialEq, Debug)]
enum Need {
    Nobody,
    Profile,
    Admin,
}

fn need(m: &Method, path: &str) -> Need {
    let get = m == Method::GET || m == Method::HEAD;
    match path {
        "/api/health" | "/api/login" | "/api/logout" | "/api/me" => return Need::Nobody,
        // Listing profiles for the picker; adding one checks inside (the first is free).
        "/api/profiles" => return Need::Nobody,
        "/api/status" if get => return Need::Nobody,
        // Poster pictures only (no names) for the moving wall behind Who's watching.
        "/api/backdrop" if get => return Need::Nobody,
        _ => {}
    }
    if get {
        // Searching indexers for releases is the admin's job; the others press Get it.
        let admin_reads = ["/api/settings", "/api/keys", "/api/folders", "/api/sources", "/api/indexers", "/api/system", "/api/search", "/api/wishlist/others"];
        return if admin_reads.iter().any(|p| path == *p || path.starts_with(&format!("{p}/"))) { Need::Admin } else { Need::Profile };
    }
    // Writes anyone signed in may make. Requests and downloads decide inside.
    if path.starts_with("/api/progress/") || path.starts_with("/api/wishlist") || path == "/api/downloads" || path.starts_with("/api/requests") {
        return Need::Profile;
    }
    Need::Admin
}

pub fn cookie(headers: &HeaderMap) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == COOKIE && !v.is_empty()).then(|| v.to_string())
    })
}

fn deny(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg, "signin": code == StatusCode::UNAUTHORIZED }))).into_response()
}

pub async fn gate(St(s): St<State>, mut req: Request, next: Next) -> Response {
    let me = cookie(req.headers()).and_then(|t| s.db.session(&t));
    match (need(req.method(), req.uri().path()), &me) {
        (Need::Nobody, _) => {}
        (_, None) => return deny(StatusCode::UNAUTHORIZED, "Pick a profile first."),
        (Need::Admin, Some(m)) if !m.admin => return deny(StatusCode::FORBIDDEN, "Only the admin can do that."),
        _ => {}
    }
    if let Some(m) = me {
        req.extensions_mut().insert(m);
    }
    next.run(req).await
}

/// Pages of the web UI need a signed-in profile too: anyone else is sent to
/// Who's watching before any page loads. The picker and the first-time setup
/// stay open, and so do scripts, styles and images.
pub async fn pages(St(s): St<State>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let last = path.rsplit('/').next().unwrap_or("");
    let page = !path.starts_with("/api/") && (last.is_empty() || last.ends_with(".html") || !last.contains('.'));
    let open = matches!(last, "profiles.html" | "setup.html" | "profiles" | "setup");
    if page && !open && req.method() == Method::GET && cookie(req.headers()).and_then(|t| s.db.session(&t)).is_none() {
        // Back to the page's clean address (/library) once a profile is picked.
        let mut back = path.trim_start_matches('/').trim_end_matches(".html").to_string();
        if back == "index" {
            back.clear();
        }
        if let Some(q) = req.uri().query() {
            back = format!("{back}?{q}");
        }
        let to = if back.is_empty() { "/profiles".to_string() } else { format!("/profiles?next={}", urlencoding::encode(&back)) };
        return (StatusCode::FOUND, [(header::LOCATION, to), (header::CACHE_CONTROL, "no-store".to_string())]).into_response();
    }
    next.run(req).await
}

/// The profile of a request that passed the gate as signed in.
pub type Who = Extension<Me>;

// ---------- handlers ----------

fn set_cookie(token: &str) -> String {
    // No Max-Age: the browser forgets it when it closes. The web UI also asks
    // who's watching every time it is opened.
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax")
}

fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

/// GET /api/profiles: the picker.
pub async fn list(St(s): St<State>) -> Json<Value> {
    Json(json!({ "profiles": s.db.profiles(), "setup_done": s.db.setting("setup_done").is_some() }))
}

/// GET /api/me: who this browser is signed in as, if anyone.
pub async fn me(St(s): St<State>, headers: HeaderMap) -> Json<Value> {
    let me = cookie(&headers).and_then(|t| s.db.session(&t));
    Json(json!({ "me": me, "profiles": s.db.profile_count(), "requests": me.as_ref().filter(|m| m.admin).map(|_| s.db.waiting_requests()) }))
}

#[derive(Deserialize)]
pub struct NewProfile {
    name: String,
    #[serde(default)]
    color: i64,
    /// The admin's password, or another profile's PIN (optional).
    #[serde(default)]
    secret: Option<String>,
}

fn check_name(n: &str) -> Result<String, String> {
    let n = n.trim();
    if n.is_empty() {
        return Err("Give the profile a name.".into());
    }
    if n.chars().count() > 30 {
        return Err("Keep the name under 30 letters.".into());
    }
    Ok(n.to_string())
}

fn check_secret(admin: bool, s: &str) -> Result<(), String> {
    if admin {
        if s.chars().count() < 6 {
            return Err("The admin password needs at least 6 characters.".into());
        }
    } else if !(4..=8).contains(&s.len()) || !s.chars().all(|c| c.is_ascii_digit()) {
        return Err("A PIN is 4 to 8 digits.".into());
    }
    Ok(())
}

/// POST /api/profiles: the first profile (the admin) can be made by anyone, the
/// rest only by the admin. Making the first one also signs it in.
pub async fn add(St(s): St<State>, headers: HeaderMap, Json(b): Json<NewProfile>) -> Response {
    let first = s.db.profile_count() == 0;
    if !first {
        match cookie(&headers).and_then(|t| s.db.session(&t)) {
            Some(m) if m.admin => {}
            Some(_) => return deny(StatusCode::FORBIDDEN, "Only the admin can add profiles."),
            None => return deny(StatusCode::UNAUTHORIZED, "Pick a profile first."),
        }
    }
    let name = match check_name(&b.name) {
        Ok(n) => n,
        Err(e) => return deny(StatusCode::BAD_REQUEST, &e),
    };
    let secret = b.secret.as_deref().filter(|x| !x.is_empty());
    if first && secret.is_none() {
        return deny(StatusCode::BAD_REQUEST, "The admin needs a password.");
    }
    if let Some(x) = secret {
        if let Err(e) = check_secret(first, x) {
            return deny(StatusCode::BAD_REQUEST, &e);
        }
    }
    match s.db.add_profile(&name, b.color.clamp(0, 5), secret) {
        Ok(me) if first => {
            let t = s.db.new_session(me.id);
            ([(header::SET_COOKIE, set_cookie(&t))], Json(json!({ "profile": me }))).into_response()
        }
        Ok(me) => Json(json!({ "profile": me })).into_response(),
        Err(e) => deny(StatusCode::BAD_REQUEST, &e),
    }
}

#[derive(Deserialize)]
pub struct EditProfile {
    name: Option<String>,
    color: Option<i64>,
    /// A new password or PIN. "" removes a PIN.
    secret: Option<String>,
}

/// PATCH /api/profiles/{id} (admin).
pub async fn edit(St(s): St<State>, UrlPath(id): UrlPath<i64>, Json(b): Json<EditProfile>) -> Response {
    let Some((p, _)) = s.db.profile(id) else { return deny(StatusCode::NOT_FOUND, "That profile is gone.") };
    let name = match b.name.as_deref().map(check_name).transpose() {
        Ok(n) => n,
        Err(e) => return deny(StatusCode::BAD_REQUEST, &e),
    };
    let secret = match b.secret.as_deref() {
        None => None,
        Some("") if p.admin => return deny(StatusCode::BAD_REQUEST, "The admin always needs a password."),
        Some("") => Some(None),
        Some(x) => match check_secret(p.admin, x) {
            Ok(()) => Some(Some(x)),
            Err(e) => return deny(StatusCode::BAD_REQUEST, &e),
        },
    };
    match s.db.edit_profile(id, name.as_deref(), b.color.map(|c| c.clamp(0, 5)), secret) {
        Ok(()) => Json(json!({ "profiles": s.db.profiles() })).into_response(),
        Err(e) => deny(StatusCode::BAD_REQUEST, &e),
    }
}

/// DELETE /api/profiles/{id} (admin). The admin profile stays.
pub async fn remove(St(s): St<State>, UrlPath(id): UrlPath<i64>) -> Response {
    if s.db.remove_profile(id) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        deny(StatusCode::BAD_REQUEST, "The admin profile can't be removed.")
    }
}

#[derive(Deserialize)]
pub struct Login {
    id: i64,
    #[serde(default)]
    secret: Option<String>,
}

/// POST /api/login: pick a profile, with its password or PIN when it has one.
pub async fn login(St(s): St<State>, headers: HeaderMap, Json(b): Json<Login>) -> Response {
    let Some((p, stored)) = s.db.profile(b.id) else { return deny(StatusCode::NOT_FOUND, "That profile is gone.") };
    if let Some(stored) = stored {
        if let Some(w) = s.tries.wait(p.id) {
            return deny(StatusCode::TOO_MANY_REQUESTS, &format!("Too many wrong tries. Wait {w} seconds."));
        }
        let given = b.secret.unwrap_or_default();
        let ok = tokio::task::spawn_blocking(move || verify(&given, &stored)).await.unwrap_or(false);
        if !ok {
            s.tries.fail(p.id);
            return deny(StatusCode::FORBIDDEN, if p.admin { "That password isn't right." } else { "That PIN isn't right." });
        }
        s.tries.clear(p.id);
    }
    if let Some(old) = cookie(&headers) {
        s.db.end_session(&old);
    }
    let t = s.db.new_session(p.id);
    ([(header::SET_COOKIE, set_cookie(&t))], Json(json!({ "me": p }))).into_response()
}

/// POST /api/logout.
pub async fn logout(St(s): St<State>, headers: HeaderMap) -> Response {
    if let Some(t) = cookie(&headers) {
        s.db.end_session(&t);
    }
    ([(header::SET_COOKIE, clear_cookie())], StatusCode::NO_CONTENT).into_response()
}

/// GET /api/requests.
pub async fn requests(St(s): St<State>, Extension(me): Who) -> Json<Value> {
    Json(Value::Array(s.db.requests(&me)))
}

/// POST /api/requests/{id}/approve (admin): start the download.
pub async fn approve(St(s): St<State>, Extension(me): Who, UrlPath(id): UrlPath<i64>) -> Response {
    if !me.admin {
        return deny(StatusCode::FORBIDDEN, "Only the admin can approve downloads.");
    }
    let Some((_, state, body)) = s.db.request_body(id) else { return deny(StatusCode::NOT_FOUND, "That request is gone.") };
    if state != "waiting" {
        return deny(StatusCode::BAD_REQUEST, "That request was already answered.");
    }
    match s.downloads.add(body).await {
        Ok(did) => {
            s.db.decide(id, "approved", Some(did));
            Json(json!({ "download_id": did })).into_response()
        }
        Err(e) => deny(StatusCode::BAD_REQUEST, &e),
    }
}

/// POST /api/requests/{id}/decline (admin).
pub async fn decline(St(s): St<State>, Extension(me): Who, UrlPath(id): UrlPath<i64>) -> Response {
    if !me.admin {
        return deny(StatusCode::FORBIDDEN, "Only the admin can decline downloads.");
    }
    match s.db.request_body(id) {
        Some((_, st, _)) if st == "waiting" => {
            s.db.decide(id, "declined", None);
            StatusCode::NO_CONTENT.into_response()
        }
        Some(_) => deny(StatusCode::BAD_REQUEST, "That request was already answered."),
        None => deny(StatusCode::NOT_FOUND, "That request is gone."),
    }
}

/// DELETE /api/requests/{id}: take back your own request (or the admin clears one).
pub async fn cancel(St(s): St<State>, Extension(me): Who, UrlPath(id): UrlPath<i64>) -> Response {
    match s.db.request_body(id) {
        Some((pid, _, _)) if pid == me.id || me.admin => {
            let _ = s.db.conn().execute("DELETE FROM requests WHERE id = ?1", [id]);
            StatusCode::NO_CONTENT.into_response()
        }
        Some(_) => deny(StatusCode::FORBIDDEN, "That's someone else's request."),
        None => deny(StatusCode::NOT_FOUND, "That request is gone."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_needs_what() {
        assert_eq!(need(&Method::GET, "/api/status"), Need::Nobody);
        assert_eq!(need(&Method::GET, "/api/titles"), Need::Profile);
        assert_eq!(need(&Method::GET, "/api/play/3/direct"), Need::Profile);
        assert_eq!(need(&Method::PUT, "/api/progress/3"), Need::Profile);
        assert_eq!(need(&Method::POST, "/api/downloads"), Need::Profile);
        assert_eq!(need(&Method::POST, "/api/downloads/3/pause"), Need::Admin);
        assert_eq!(need(&Method::DELETE, "/api/downloads/done"), Need::Admin);
        assert_eq!(need(&Method::POST, "/api/libraries"), Need::Admin);
        assert_eq!(need(&Method::GET, "/api/settings"), Need::Admin);
        assert_eq!(need(&Method::GET, "/api/folders/suggest"), Need::Admin);
        assert_eq!(need(&Method::GET, "/api/search"), Need::Admin);
        assert_eq!(need(&Method::GET, "/api/wishlist"), Need::Profile);
        assert_eq!(need(&Method::GET, "/api/wishlist/others"), Need::Admin);
        assert_eq!(need(&Method::POST, "/api/wishlist"), Need::Profile);
        assert_eq!(need(&Method::PATCH, "/api/profiles/2"), Need::Admin);
        assert_eq!(need(&Method::GET, "/api/backdrop"), Need::Nobody);
        assert_eq!(need(&Method::POST, "/api/setup/done"), Need::Admin);
    }

    #[test]
    fn locked_out_after_five_wrong_tries() {
        let t = Tries::default();
        for _ in 0..4 {
            t.fail(1);
        }
        assert!(t.wait(1).is_none());
        t.fail(1);
        assert!(t.wait(1).unwrap() >= 29);
        t.clear(1);
        assert!(t.wait(1).is_none());
    }

    #[test]
    fn passwords_are_hashed() {
        let h = hash("hunter22");
        assert!(h.starts_with("$argon2"));
        assert!(verify("hunter22", &h));
        assert!(!verify("hunter23", &h));
    }
}
