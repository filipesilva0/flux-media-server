//! The built-in download client: torrents and magnet links from search
//! results, a queue with progress, pause and remove, and filing each finished
//! download into the library (see organize.rs).
//!
//! The torrent engine (librqbit) only starts the first time something is
//! downloaded, so a server that never downloads opens no extra ports.
//! Flux keeps its own list in SQLite and a copy of each .torrent in
//! /config/torrents, so downloads carry on after a restart.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::{self, Db};
use crate::organize;
use crate::worker::Worker;

type Handle = Arc<ManagedTorrent>;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS downloads (
  id INTEGER PRIMARY KEY,
  source TEXT NOT NULL,          -- magnet link or .torrent address
  info_hash TEXT,
  name TEXT NOT NULL,            -- release name
  kind TEXT NOT NULL DEFAULT '', -- movie | show | '' (Flux works it out)
  title TEXT,                    -- film or show it is for, when known
  year INTEGER,
  poster TEXT,
  wish_id INTEGER,
  state TEXT NOT NULL,           -- starting | downloading | paused | organizing | done | failed
  done_bytes INTEGER NOT NULL DEFAULT 0,
  total_bytes INTEGER NOT NULL DEFAULT 0,
  folder TEXT,
  problem TEXT,
  filed_to TEXT,                 -- JSON list of where the files went
  added_at INTEGER NOT NULL,
  finished_at INTEGER
);
"#;

/// How long to wait for anyone to share a magnet link's file list.
const FIND_FOR: Duration = Duration::from_secs(15 * 60);
/// Finished downloads stay on the list this long.
const SHOW_DONE_FOR: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, Deserialize, serde::Serialize, Default, Clone)]
pub struct NewDownload {
    #[serde(default)]
    pub magnet: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    /// The release name shown in the search results.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub wish_id: Option<i64>,
}

#[derive(Debug, Clone)]
struct Row {
    source: String,
    name: String,
    kind: String,
    title: Option<String>,
    year: Option<i32>,
    wish_id: Option<i64>,
    state: String,
    total_bytes: i64,
    folder: Option<String>,
}

#[derive(Clone)]
pub struct Downloads(Arc<Inner>);

struct Inner {
    db: Db,
    worker: Worker,
    config_dir: PathBuf,
    roots: Vec<PathBuf>,
    http: reqwest::Client,
    /// Off in tests: never start the torrent engine there.
    engine_on: bool,
    session: tokio::sync::Mutex<Option<Arc<Session>>>,
    handles: Mutex<HashMap<i64, Handle>>,
    tasks: Mutex<HashMap<i64, tokio::task::AbortHandle>>,
}

pub fn hash_of(magnet: &str) -> Option<String> {
    let h = magnet.split("btih:").nth(1)?.split('&').next()?.to_ascii_lowercase();
    (h.len() == 40 || h.len() == 32).then_some(h)
}

impl Downloads {
    pub fn new(db: Db, worker: Worker, config_dir: PathBuf, roots: Vec<PathBuf>, engine_on: bool) -> Downloads {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .user_agent(concat!("Flux/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Downloads(Arc::new(Inner {
            db,
            worker,
            config_dir,
            roots,
            http,
            engine_on,
            session: tokio::sync::Mutex::new(None),
            handles: Mutex::new(HashMap::new()),
            tasks: Mutex::new(HashMap::new()),
        }))
    }

    // ---------- settings ----------

    pub fn default_dir(&self) -> PathBuf {
        let base = self.0.roots.iter().find(|r| r.is_dir()).cloned().unwrap_or_else(|| self.0.config_dir.clone());
        base.join("Downloads").join("Flux")
    }

    pub fn dir(&self) -> PathBuf {
        self.0.db.setting("downloads_dir").map(PathBuf::from).unwrap_or_else(|| self.default_dir())
    }

    /// Where finished films and shows are filed: the chosen library folder, or the
    /// first Films (then mixed) and TV (then mixed) folder.
    pub fn targets(&self) -> (Option<(i64, PathBuf)>, Option<(i64, PathBuf)>) {
        let libs = self.0.db.libraries();
        let pick = |key: &str, kind: &str, sub: &str| -> Option<(i64, PathBuf)> {
            let chosen = self.0.db.setting(key).and_then(|v| v.parse::<i64>().ok());
            let lib = chosen
                .and_then(|id| libs.iter().find(|l| l.id == id))
                .or_else(|| libs.iter().find(|l| l.kind == kind))
                .or_else(|| libs.iter().find(|l| l.kind == "mixed"))?;
            let p = PathBuf::from(&lib.path);
            Some((lib.id, if lib.kind == "mixed" { p.join(sub) } else { p }))
        };
        (pick("dl_films_lib", "movies", "Movies"), pick("dl_shows_lib", "tv", "TV Shows"))
    }

    pub fn settings(&self) -> Value {
        let (films, shows) = self.targets();
        let t = |x: Option<(i64, PathBuf)>| x.map(|(id, p)| json!({"library": id, "path": p}));
        json!({
            "dir": self.dir(),
            "default_dir": self.default_dir(),
            "films": t(films),
            "shows": t(shows),
            "organize": crate::api::prefs(&self.0.db)["organize"].as_bool().unwrap_or(true),
            "port": port(),
        })
    }

    pub fn set_dir(&self, dir: &str) -> Result<(), String> {
        let dir = dir.trim();
        let p = Path::new(dir);
        if dir.is_empty() {
            self.0.db.set_setting("downloads_dir", None);
            return Ok(());
        }
        if !p.is_absolute() {
            return Err("Use the full path, starting with /.".into());
        }
        std::fs::create_dir_all(p).map_err(|e| format!("Flux can't make that folder ({e})."))?;
        let probe = p.join(".flux-write-test");
        std::fs::write(&probe, b"ok").map_err(|_| "Flux isn't allowed to write in that folder.".to_string())?;
        let _ = std::fs::remove_file(probe);
        self.0.db.set_setting("downloads_dir", Some(dir));
        Ok(())
    }

    pub fn set_target(&self, which: &str, library: Option<i64>) -> Result<(), String> {
        let key = match which {
            "films" => "dl_films_lib",
            "shows" => "dl_shows_lib",
            _ => return Err("Pick films or shows.".into()),
        };
        if let Some(id) = library {
            if !self.0.db.libraries().iter().any(|l| l.id == id) {
                return Err("That folder isn't in your library.".into());
            }
        }
        self.0.db.set_setting(key, library.map(|i| i.to_string()).as_deref());
        Ok(())
    }

    // ---------- the list ----------

    fn row(&self, id: i64) -> Option<Row> {
        self.0
            .db
            .conn()
            .query_row(
                "SELECT source, name, kind, title, year, wish_id, state, total_bytes, folder FROM downloads WHERE id = ?1",
                [id],
                |r| {
                    Ok(Row {
                        source: r.get(0)?,
                        name: r.get(1)?,
                        kind: r.get(2)?,
                        title: r.get(3)?,
                        year: r.get(4)?,
                        wish_id: r.get(5)?,
                        state: r.get(6)?,
                        total_bytes: r.get(7)?,
                        folder: r.get(8)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    fn set_state(&self, id: i64, state: &str, problem: Option<&str>) {
        let _ = self.0.db.conn().execute("UPDATE downloads SET state = ?2, problem = ?3 WHERE id = ?1", params![id, state, problem]);
    }

    /// Every download still going, and those finished in the last week, newest first.
    pub fn list(&self) -> Vec<Value> {
        let since = db::now() - SHOW_DONE_FOR;
        let rows: Vec<Value> = {
            let c = self.0.db.conn();
            let mut st = match c.prepare(
                "SELECT id, name, kind, title, year, poster, wish_id, state, done_bytes, total_bytes, folder, problem, filed_to, added_at, finished_at, info_hash
                 FROM downloads WHERE state != 'done' OR finished_at > ?1 ORDER BY added_at DESC, id DESC",
            ) {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            let rows = st
                .query_map([since], |r| {
                    Ok(json!({
                        "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                        "title": r.get::<_, Option<String>>(3)?, "year": r.get::<_, Option<i64>>(4)?, "poster": r.get::<_, Option<String>>(5)?,
                        "wish_id": r.get::<_, Option<i64>>(6)?, "state": r.get::<_, String>(7)?,
                        "done": r.get::<_, i64>(8)?.min(r.get::<_, i64>(9)?), "total": r.get::<_, i64>(9)?, "folder": r.get::<_, Option<String>>(10)?,
                        "problem": r.get::<_, Option<String>>(11)?,
                        "filed_to": r.get::<_, Option<String>>(12)?.and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                        "added_at": r.get::<_, i64>(13)?, "finished_at": r.get::<_, Option<i64>>(14)?,
                        "info_hash": r.get::<_, Option<String>>(15)?,
                    }))
                })
                .map(|it| it.flatten().collect())
                .unwrap_or_default();
            rows
        };
        let handles = self.0.handles.lock().unwrap().clone();
        rows.into_iter()
            .map(|mut v| {
                let id = v["id"].as_i64().unwrap_or(0);
                if let Some(h) = handles.get(&id) {
                    let s = h.stats();
                    if s.total_bytes > 0 {
                        v["total"] = json!(s.total_bytes);
                    }
                    v["done"] = json!(s.progress_bytes.min(s.total_bytes.max(v["total"].as_u64().unwrap_or(0))));
                    if let Some(l) = &s.live {
                        let bps = (l.download_speed.mbps * 1048576.0) as u64;
                        v["speed"] = json!(bps);
                        v["upload"] = json!((l.upload_speed.mbps * 1048576.0) as u64);
                        v["peers"] = serde_json::to_value(&l.snapshot.peer_stats).ok().map(|p| p["live"].clone()).unwrap_or(json!(0));
                        let left = s.total_bytes.saturating_sub(s.progress_bytes);
                        if bps > 0 {
                            v["eta"] = json!(left / bps);
                        }
                    }
                    if let Some(e) = s.error {
                        v["problem"] = json!(e);
                    }
                }
                v
            })
            .collect()
    }

    // ---------- adding and controlling ----------

    pub async fn add(&self, n: NewDownload) -> Result<i64, String> {
        let source = match (n.magnet.as_deref().map(str::trim).filter(|m| !m.is_empty()), n.link.as_deref().map(str::trim).filter(|l| !l.is_empty())) {
            (Some(m), _) if m.starts_with("magnet:?") && hash_of(m).is_some() => m.to_string(),
            (Some(_), _) => return Err("That magnet link doesn't look right.".into()),
            (None, Some(l)) if l.starts_with("http://") || l.starts_with("https://") || l.starts_with("magnet:?") => l.to_string(),
            _ => return Err("Pick a release with a magnet link or a .torrent file.".into()),
        };
        let hash = hash_of(&source);
        if let Some(h) = &hash {
            let existing: Option<i64> = self
                .0
                .db
                .conn()
                .query_row("SELECT id FROM downloads WHERE info_hash = ?1 AND state != 'done'", [h], |r| r.get(0))
                .optional()
                .ok()
                .flatten();
            if let Some(id) = existing {
                return Ok(id);
            }
        }
        let kind = match n.kind.as_str() {
            "movie" | "show" => n.kind.clone(),
            _ => String::new(),
        };
        let name = if n.name.trim().is_empty() { "Download".to_string() } else { n.name.trim().chars().take(300).collect() };
        let id = {
            let c = self.0.db.conn();
            c.execute(
                "INSERT INTO downloads (source, info_hash, name, kind, title, year, poster, wish_id, state, added_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'starting',?9)",
                params![source, hash, name, kind, n.title, n.year, n.poster, n.wish_id, db::now()],
            )
            .map_err(|e| e.to_string())?;
            c.last_insert_rowid()
        };
        tracing::info!("download {id} added: {name}");
        self.start(id);
        Ok(id)
    }

    pub async fn pause(&self, id: i64) -> Result<(), String> {
        let row = self.row(id).ok_or("Not on the download list.")?;
        if !matches!(row.state.as_str(), "starting" | "downloading") {
            return Ok(());
        }
        self.set_state(id, "paused", None);
        let h = self.0.handles.lock().unwrap().get(&id).cloned();
        if let (Some(h), Some(s)) = (h, self.0.session.lock().await.clone()) {
            s.pause(&h).await.map_err(|e| e.to_string())?;
        }
        self.save_progress();
        Ok(())
    }

    pub async fn resume(&self, id: i64) -> Result<(), String> {
        let row = self.row(id).ok_or("Not on the download list.")?;
        match row.state.as_str() {
            "paused" => {
                self.set_state(id, "downloading", None);
                let h = self.0.handles.lock().unwrap().get(&id).cloned();
                match (h, self.0.session.lock().await.clone()) {
                    (Some(h), Some(s)) => s.unpause(&h).await.map_err(|e| e.to_string())?,
                    _ if self.0.tasks.lock().unwrap().contains_key(&id) => {}
                    _ => self.start(id),
                }
            }
            // Try again: organize again when everything arrived, else download again.
            "failed" => {
                let complete = row.total_bytes > 0 && row.folder.as_deref().map(|f| Path::new(f).exists()).unwrap_or(false) && {
                    let done: i64 = self.0.db.conn().query_row("SELECT done_bytes FROM downloads WHERE id = ?1", [id], |r| r.get(0)).unwrap_or(0);
                    done >= row.total_bytes
                };
                if complete && !self.0.handles.lock().unwrap().contains_key(&id) {
                    self.set_state(id, "organizing", None);
                    self.organize_later(id);
                } else {
                    self.drop_handle(id).await;
                    self.set_state(id, "starting", None);
                    self.start(id);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Take a download off the list. Unfinished files in the downloads folder go too;
    /// anything already filed into the library stays.
    pub async fn remove(&self, id: i64) -> Result<(), String> {
        let row = self.row(id).ok_or("Not on the download list.")?;
        if let Some(t) = self.0.tasks.lock().unwrap().remove(&id) {
            t.abort();
        }
        self.drop_handle(id).await;
        if row.state != "done" {
            if let Some(f) = &row.folder {
                self.remove_folder(Path::new(f));
            }
        }
        let _ = std::fs::remove_file(self.torrent_file(id));
        self.0.db.conn().execute("DELETE FROM downloads WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Clear finished downloads from the list.
    pub fn clear_done(&self) {
        let _ = self.0.db.conn().execute("DELETE FROM downloads WHERE state = 'done'", []);
    }

    async fn drop_handle(&self, id: i64) {
        let h = self.0.handles.lock().unwrap().remove(&id);
        if let (Some(h), Some(s)) = (h, self.0.session.lock().await.clone()) {
            if let Err(e) = s.delete(librqbit::api::TorrentIdOrHash::Id(h.id()), false).await {
                tracing::warn!("download {id}: couldn't stop the torrent: {e:#}");
            }
        }
    }

    /// Delete a download's own folder, only when it really sits inside the downloads folder.
    fn remove_folder(&self, f: &Path) {
        let dir = self.dir();
        if f.starts_with(&dir) && f != dir && !f.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            if f.is_dir() {
                let _ = std::fs::remove_dir_all(f);
            } else if f.is_file() {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    fn torrent_file(&self, id: i64) -> PathBuf {
        self.0.config_dir.join("torrents").join(format!("{id}.torrent"))
    }

    // ---------- the engine ----------

    async fn session(&self) -> Result<Arc<Session>, String> {
        let mut s = self.0.session.lock().await;
        if let Some(s) = s.as_ref() {
            return Ok(s.clone());
        }
        if !self.0.engine_on {
            return Err("The download engine is off.".into());
        }
        let state = self.0.config_dir.join("torrents");
        std::fs::create_dir_all(&state).map_err(|e| format!("Flux can't write {}: {e}", state.display()))?;
        let dir = self.dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("Flux can't make the downloads folder {}: {e}", dir.display()))?;
        let opts = |p: u16| SessionOptions {
            dht: Some(librqbit::DhtSessionConfig {
                bootstrap_addrs: None,
                port: (p != 0).then_some(p),
                persistence: Some(librqbit::dht::DhtPersistenceConfig { dump_interval: None, config_filename: Some(state.join("dht.json")) }),
            }),
            listen: Some(librqbit::ListenerOptions { listen_addr: (std::net::Ipv4Addr::UNSPECIFIED, p).into(), ..Default::default() }),
            ipv4_only: true,
            ..Default::default()
        };
        let made = match Session::new_with_opts(dir.clone(), opts(port())).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("torrent port {} is busy ({e:#}); using a random one", port());
                Session::new_with_opts(dir, opts(0)).await.map_err(|e| format!("The download engine couldn't start: {e:#}"))?
            }
        };
        tracing::info!("download engine started (port {})", made.listen_addr().map(|a| a.port()).unwrap_or(0));
        *s = Some(made.clone());
        Ok(made)
    }

    fn start(&self, id: i64) {
        let me = self.clone();
        let task = tokio::spawn(async move {
            if let Err(e) = me.begin(id).await {
                tracing::warn!("download {id}: {e}");
                me.set_state(id, "failed", Some(&e));
            }
            me.0.tasks.lock().unwrap().remove(&id);
        });
        if let Some(old) = self.0.tasks.lock().unwrap().insert(id, task.abort_handle()) {
            old.abort();
        }
    }

    /// Get the file list (from the saved .torrent, the link, or other people
    /// for a magnet), pick the files worth having, and start downloading.
    async fn begin(&self, id: i64) -> Result<(), String> {
        let row = self.row(id).ok_or("gone")?;
        let session = self.session().await?;
        let saved = self.torrent_file(id);
        let bytes: bytes::Bytes = match std::fs::read(&saved) {
            Ok(b) => b.into(),
            Err(_) => {
                let b = self.fetch_torrent(&session, &row.source).await?;
                let _ = std::fs::write(&saved, &b);
                b
            }
        };
        let listed = session
            .add_torrent(AddTorrent::from_bytes(bytes.clone()), Some(AddTorrentOptions { list_only: true, ..Default::default() }))
            .await
            .map_err(|e| format!("That torrent file is damaged ({e:#})."))?;
        let AddTorrentResponse::ListOnly(l) = listed else { return Err("unexpected answer from the engine".into()) };
        let files: Vec<(usize, PathBuf, u64, bool)> = l
            .info
            .iter_file_details()
            .enumerate()
            .map(|(i, f)| (i, f.filename.to_pathbuf(), f.len, f.attrs().padding))
            .collect();
        let mut only: Vec<usize> = files.iter().filter(|(_, p, _, pad)| !pad && organize::wanted(p)).map(|x| x.0).collect();
        if only.is_empty() {
            only = files.iter().filter(|x| !x.3).map(|x| x.0).collect();
        }
        let total: u64 = files.iter().filter(|x| only.contains(&x.0)).map(|x| x.2).sum();
        let name = l.info.name().map(|n| n.into_owned()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| row.name.clone());
        let hash = l.info_hash.as_string();
        let folder = row.folder.clone().map(PathBuf::from).unwrap_or_else(|| {
            let mut f = self.dir().join(organize::safe(&name));
            if f.exists() && row.folder.is_none() {
                f = self.dir().join(format!("{} ({id})", organize::safe(&name)));
            }
            f
        });
        if row.folder.is_none() {
            let dir = self.dir();
            let _ = std::fs::create_dir_all(&dir);
            if let Some(sp) = crate::system::space(&dir) {
                if sp.free < total {
                    return Err(format!(
                        "Not enough free space in {}: this needs {}, {} is free.",
                        dir.display(),
                        human(total),
                        human(sp.free)
                    ));
                }
            }
        }
        let paused = self.row(id).map(|r| r.state == "paused").unwrap_or(false);
        {
            let c = self.0.db.conn();
            let _ = c.execute(
                "UPDATE downloads SET info_hash = ?2, name = ?3, total_bytes = ?4, folder = ?5, state = ?6, problem = NULL WHERE id = ?1",
                params![id, hash, name, total as i64, folder.to_string_lossy(), if paused { "paused" } else { "downloading" }],
            );
        }
        let added = session
            .add_torrent(
                AddTorrent::from_bytes(bytes),
                Some(AddTorrentOptions {
                    output_folder: Some(folder.to_string_lossy().into_owned()),
                    only_files: Some(only),
                    overwrite: true,
                    paused,
                    initial_peers: extra_peers(),
                    ..Default::default()
                }),
            )
            .await
            .map_err(|e| format!("The download couldn't start ({e:#})."))?;
        let h = added.into_handle().ok_or("The download couldn't start.")?;
        self.0.handles.lock().unwrap().insert(id, h);
        Ok(())
    }

    async fn fetch_torrent(&self, session: &Arc<Session>, source: &str) -> Result<bytes::Bytes, String> {
        let mut source = source.to_string();
        if source.starts_with("http") {
            // Indexers often answer a .torrent address with a redirect to a magnet link.
            let mut url = source.clone();
            for _ in 0..5 {
                let r = self.0.http.get(&url).send().await.map_err(|e| format!("Couldn't get the torrent file: {e}"))?;
                if r.status().is_redirection() {
                    let to = r.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                    if to.starts_with("magnet:") {
                        source = to;
                        break;
                    }
                    url = reqwest::Url::parse(&url).and_then(|u| u.join(&to)).map(|u| u.to_string()).map_err(|_| "The torrent address redirects somewhere odd.")?;
                    continue;
                }
                if !r.status().is_success() {
                    return Err(format!("The indexer answered {} for the torrent file.", r.status()));
                }
                let b = r.bytes().await.map_err(|e| e.to_string())?;
                if b.len() > 20 << 20 {
                    return Err("That torrent file is too big.".into());
                }
                return Ok(b);
            }
            if source.starts_with("http") {
                return Err("The torrent address redirects too many times.".into());
            }
        }
        let ask = session.add_torrent(AddTorrent::from_url(source), Some(AddTorrentOptions { list_only: true, initial_peers: extra_peers(), ..Default::default() }));
        match tokio::time::timeout(FIND_FOR, ask).await {
            Err(_) => Err("Nobody sharing this release answered. Try one with more seeders.".into()),
            Ok(Err(e)) => Err(format!("Couldn't read the magnet link ({e:#}).")),
            Ok(Ok(AddTorrentResponse::ListOnly(l))) => Ok(l.torrent_bytes),
            Ok(Ok(_)) => Err("unexpected answer from the engine".into()),
        }
    }

    // ---------- finishing ----------

    fn organize_later(&self, id: i64) {
        let me = self.clone();
        tokio::spawn(async move {
            let me2 = me.clone();
            let res = tokio::task::spawn_blocking(move || me2.organize(id)).await.unwrap_or_else(|e| Err(e.to_string()));
            match res {
                Ok(()) => me.0.worker.kick(),
                Err(e) => {
                    tracing::warn!("download {id}: {e}");
                    me.set_state(id, "failed", Some(&e));
                }
            }
        });
    }

    fn organize(&self, id: i64) -> Result<(), String> {
        let row = self.row(id).ok_or("gone")?;
        let folder = PathBuf::from(row.folder.clone().ok_or("The download has no folder.")?);
        let filed = |paths: Vec<PathBuf>, problem: Option<&str>| {
            let list = json!(paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>()).to_string();
            let _ = self.0.db.conn().execute(
                "UPDATE downloads SET state = 'done', filed_to = ?2, problem = ?3, finished_at = ?4 WHERE id = ?1",
                params![id, list, problem, db::now()],
            );
        };
        let organize_on = crate::api::prefs(&self.0.db)["organize"].as_bool().unwrap_or(true);
        if !organize_on {
            filed(vec![folder], None);
            return Ok(());
        }
        let mut files = vec![];
        walk(&folder, &folder, &mut files);
        let hint = organize::Hint { kind: row.kind.clone(), title: row.title.clone(), year: row.year };
        let (films, shows) = self.targets();
        let fallback = PathBuf::from("/nowhere");
        let db = self.0.db.clone();
        let names = move |show: &str, s: i32, e: i32| episode_name(&db, show, s, e);
        let plan = organize::plan(
            &files,
            &row.name,
            &hint,
            films.as_ref().map(|x| &x.1).unwrap_or(&fallback),
            shows.as_ref().map(|x| &x.1).unwrap_or(&fallback),
            &names,
        )?;
        match (plan.kind, &films, &shows) {
            ("film", None, _) => return Err("Downloaded. Add a folder for films under Settings › Media, then press Try again.".into()),
            ("show", _, None) => return Err("Downloaded. Add a folder for TV under Settings › Media, then press Try again.".into()),
            _ => {}
        }
        let moved = organize::run(&plan, &folder)?;
        self.remove_folder(&folder);
        let _ = std::fs::remove_file(self.torrent_file(id));
        tracing::info!("download {id} filed as {} ({} files)", plan.title, moved.len());
        filed(moved, None);
        if plan.kind == "film" {
            if let Some(w) = row.wish_id {
                self.0.db.wish_done(w);
            }
        }
        Ok(())
    }

    fn save_progress(&self) {
        let handles = self.0.handles.lock().unwrap().clone();
        let c = self.0.db.conn();
        for (id, h) in handles {
            let s = h.stats();
            let _ = c.execute("UPDATE downloads SET done_bytes = ?2 WHERE id = ?1", params![id, s.progress_bytes as i64]);
        }
    }

    /// Picks up where things were after a restart, then watches for finished downloads.
    pub fn spawn(&self) {
        if !self.0.engine_on {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let rows: Vec<(i64, String)> = {
                let c = me.0.db.conn();
                let mut st = c.prepare("SELECT id, state FROM downloads WHERE state IN ('starting','downloading','paused','organizing')").unwrap();
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|i| i.flatten().collect()).unwrap_or_default()
            };
            for (id, state) in rows {
                if state == "organizing" {
                    me.organize_later(id);
                } else {
                    me.start(id);
                }
            }
            let mut tick = 0u32;
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                tick += 1;
                let handles = me.0.handles.lock().unwrap().clone();
                for (id, h) in handles {
                    let s = h.stats();
                    if s.finished && s.total_bytes > 0 {
                        let _ = me.0.db.conn().execute("UPDATE downloads SET done_bytes = ?2, state = 'organizing' WHERE id = ?1", params![id, s.progress_bytes as i64]);
                        tracing::info!("download {id} finished");
                        me.drop_handle(id).await;
                        me.organize_later(id);
                    }
                }
                if tick % 8 == 0 {
                    me.save_progress();
                }
            }
        });
    }
}

/// Peers to try first, from FLUX_TORRENT_PEERS ("host:port,host:port"), e.g. a
/// seedbox on the same network, or a local seeder in tests.
fn extra_peers() -> Option<Vec<std::net::SocketAddr>> {
    let v: Vec<std::net::SocketAddr> = std::env::var("FLUX_TORRENT_PEERS").ok()?.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    (!v.is_empty()).then_some(v)
}

/// The torrent port: FLUX_TORRENT_PORT, else 6881.
pub fn port() -> u16 {
    std::env::var("FLUX_TORRENT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(6881)
}

fn human(b: u64) -> String {
    let gb = b as f64 / 1073741824.0;
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{} MB", b / 1048576)
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.is_dir() {
            walk(root, &p, out);
        } else if m.is_file() {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push((rel.to_path_buf(), m.len()));
            }
        }
    }
    if root.is_file() && out.is_empty() {
        // A single-file torrent saved straight into the downloads folder.
        if let (Some(name), Ok(m)) = (root.file_name(), std::fs::metadata(root)) {
            out.push((PathBuf::from(name), m.len()));
        }
    }
}

/// An episode's name from the library, when Flux already knows the show.
fn episode_name(db: &Db, show: &str, season: i32, episode: i32) -> Option<String> {
    let want = crate::parse::norm(show);
    let c = db.conn();
    let mut st = c.prepare("SELECT id, title FROM titles WHERE kind = 'show'").ok()?;
    let id: i64 = st
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .ok()?
        .flatten()
        .find(|(_, t)| crate::parse::norm(t) == want)?
        .0;
    c.query_row("SELECT name FROM episodes WHERE title_id = ?1 AND season = ?2 AND episode = ?3", params![id, season, episode], |r| r.get::<_, Option<String>>(0))
        .ok()
        .flatten()
        .filter(|n| !n.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dl() -> Downloads {
        let db = Db::memory();
        let worker = Worker::new(db.clone(), crate::meta::Client::new());
        Downloads::new(db, worker, std::env::temp_dir(), vec![std::env::temp_dir()], false)
    }

    #[test]
    fn reads_the_hash_from_a_magnet() {
        assert_eq!(hash_of("magnet:?xt=urn:btih:ABCDEF0123456789ABCDEF0123456789ABCDEF01&dn=x").as_deref(), Some("abcdef0123456789abcdef0123456789abcdef01"));
        assert_eq!(hash_of("magnet:?xt=urn:btih:short"), None);
    }

    #[tokio::test]
    async fn adds_lists_and_removes_without_duplicates() {
        let d = dl();
        let m = "magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01&dn=Heat.1995.1080p";
        let a = d.add(NewDownload { magnet: Some(m.into()), name: "Heat.1995.1080p".into(), kind: "movie".into(), ..Default::default() }).await.unwrap();
        let b = d.add(NewDownload { magnet: Some(m.into()), name: "again".into(), ..Default::default() }).await.unwrap();
        assert_eq!(a, b);
        assert!(d.add(NewDownload { magnet: Some("magnet:?nope".into()), ..Default::default() }).await.is_err());
        assert!(d.add(NewDownload::default()).await.is_err());
        // The engine is off in tests, so it fails with a reason instead of downloading.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let l = d.list();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["state"], "failed");
        assert_eq!(l[0]["kind"], "movie");
        d.remove(a).await.unwrap();
        assert!(d.list().is_empty());
    }

    #[test]
    fn films_and_shows_go_to_the_right_library() {
        let d = dl();
        assert_eq!(d.targets(), (None, None));
        let mixed = d.0.db.add_library("/DATA/Media", "mixed").unwrap();
        let (f, s) = d.targets();
        assert_eq!(f, Some((mixed, PathBuf::from("/DATA/Media/Movies"))));
        assert_eq!(s, Some((mixed, PathBuf::from("/DATA/Media/TV Shows"))));
        let tv = d.0.db.add_library("/DATA/TV", "tv").unwrap();
        assert_eq!(d.targets().1, Some((tv, PathBuf::from("/DATA/TV"))));
        d.set_target("shows", Some(mixed)).unwrap();
        assert_eq!(d.targets().1, Some((mixed, PathBuf::from("/DATA/Media/TV Shows"))));
        assert!(d.set_target("shows", Some(999)).is_err());
    }

    #[test]
    fn organizes_a_finished_film_into_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::memory();
        let worker = Worker::new(db.clone(), crate::meta::Client::new());
        let d = Downloads::new(db.clone(), worker, tmp.path().to_path_buf(), vec![tmp.path().to_path_buf()], false);
        let films = tmp.path().join("Films");
        std::fs::create_dir_all(&films).unwrap();
        db.add_library(films.to_str().unwrap(), "movies").unwrap();
        let folder = d.dir().join("Heat.1995.1080p.BluRay");
        std::fs::create_dir_all(folder.join("Sample")).unwrap();
        std::fs::write(folder.join("Heat.1995.1080p.BluRay.mkv"), vec![0u8; 4096]).unwrap();
        std::fs::write(folder.join("Sample/sample.mkv"), b"x").unwrap();
        db.conn()
            .execute(
                "INSERT INTO downloads (source, name, kind, state, folder, total_bytes, done_bytes, added_at) VALUES ('magnet:?', 'Heat.1995.1080p.BluRay', '', 'organizing', ?1, 4096, 4096, 0)",
                [folder.to_str().unwrap()],
            )
            .unwrap();
        d.organize(1).unwrap();
        assert!(films.join("Heat (1995)/Heat (1995).mkv").is_file());
        assert!(!folder.exists());
        let l = d.list();
        assert_eq!(l[0]["state"], "done");
        assert_eq!(l[0]["filed_to"][0], films.join("Heat (1995)/Heat (1995).mkv").to_string_lossy().as_ref());
    }
}
