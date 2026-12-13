//! SQLite storage: libraries, titles, episodes, files and settings.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sources (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  kind TEXT NOT NULL,            -- feed | addon
  url TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  added_at INTEGER NOT NULL,
  checked_at INTEGER,
  problem TEXT
);
CREATE TABLE IF NOT EXISTS libraries (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  added_at INTEGER NOT NULL,
  scanned_at INTEGER
);
CREATE TABLE IF NOT EXISTS titles (
  id INTEGER PRIMARY KEY,
  kind TEXT NOT NULL,            -- movie | show
  key TEXT NOT NULL UNIQUE,      -- kind:normalised title:year
  title TEXT NOT NULL,
  year INTEGER,
  sort_title TEXT NOT NULL,
  overview TEXT,
  tagline TEXT,
  poster TEXT,
  backdrop TEXT,
  genres TEXT NOT NULL DEFAULT '[]',
  rating REAL,
  runtime INTEGER,
  people TEXT NOT NULL DEFAULT '[]',
  ids TEXT NOT NULL DEFAULT '{}',
  status TEXT,
  match_state INTEGER NOT NULL DEFAULT 0,  -- 0 waiting, 1 matched, 2 not found
  match_source TEXT,
  added_at INTEGER NOT NULL,
  matched_at INTEGER
);
CREATE TABLE IF NOT EXISTS episodes (
  id INTEGER PRIMARY KEY,
  title_id INTEGER NOT NULL REFERENCES titles(id) ON DELETE CASCADE,
  season INTEGER NOT NULL,
  episode INTEGER NOT NULL,
  name TEXT,
  overview TEXT,
  still TEXT,
  airdate TEXT,
  runtime INTEGER,
  UNIQUE(title_id, season, episode)
);
CREATE TABLE IF NOT EXISTS files (
  id INTEGER PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
  title_id INTEGER NOT NULL REFERENCES titles(id) ON DELETE CASCADE,
  episode_id INTEGER REFERENCES episodes(id) ON DELETE SET NULL,
  size INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  resolution TEXT,
  source TEXT,
  added_at INTEGER NOT NULL,
  seen INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS files_title ON files(title_id);
CREATE INDEX IF NOT EXISTS episodes_title ON episodes(title_id);
"#;

/// Columns added after the first release. Adding one that is already there fails
/// harmlessly, so this runs on every start.
fn migrate(conn: &Connection) {
    let added: &[&str] = &[
        // 1 once Flux looked for sharper posters and backdrops with the person's keys.
        "ALTER TABLE titles ADD COLUMN art_checked INTEGER NOT NULL DEFAULT 0",
    ];
    for sql in added {
        let _ = conn.execute(sql, []);
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Serialize, Clone)]
pub struct Library {
    pub id: i64,
    pub path: String,
    pub kind: String,
    pub scanned_at: Option<i64>,
    pub titles: i64,
    pub files: i64,
}

#[derive(Debug, Clone)]
pub struct Pending {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub year: Option<i32>,
}

/// What a metadata provider found for a title.
#[derive(Debug, Default, Clone)]
pub struct Meta {
    pub title: Option<String>,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub genres: Vec<String>,
    pub rating: Option<f64>,
    pub runtime: Option<i64>,
    pub status: Option<String>,
    /// [{name, role, photo}]
    pub people: Vec<Value>,
    pub ids: serde_json::Map<String, Value>,
    pub episodes: Vec<EpisodeMeta>,
    pub source: &'static str,
}

#[derive(Debug, Default, Clone)]
pub struct EpisodeMeta {
    pub season: i32,
    pub episode: i32,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub still: Option<String>,
    pub airdate: Option<String>,
    pub runtime: Option<i64>,
}

fn sort_title(t: &str) -> String {
    let l = t.to_lowercase();
    for a in ["the ", "a ", "an "] {
        if let Some(rest) = l.strip_prefix(a) {
            return rest.to_string();
        }
    }
    l
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Db> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(crate::explore::WISHLIST_SCHEMA)?;
        migrate(&conn);
        Ok(Db(Arc::new(Mutex::new(conn))))
    }

    #[cfg(test)]
    pub fn memory() -> Db {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(crate::explore::WISHLIST_SCHEMA).unwrap();
        migrate(&conn);
        Db(Arc::new(Mutex::new(conn)))
    }

    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------- settings ----------
    pub fn setting(&self, key: &str) -> Option<String> {
        self.conn()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }
    pub fn set_setting(&self, key: &str, value: Option<&str>) {
        let c = self.conn();
        let _ = match value {
            Some(v) => c.execute(
                "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, v],
            ),
            None => c.execute("DELETE FROM settings WHERE key = ?1", [key]),
        };
    }

    // ---------- libraries ----------
    pub fn libraries(&self) -> Vec<Library> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT l.id, l.path, l.kind, l.scanned_at,
                   (SELECT COUNT(DISTINCT title_id) FROM files f WHERE f.library_id = l.id),
                   (SELECT COUNT(*) FROM files f WHERE f.library_id = l.id)
                 FROM libraries l ORDER BY l.path",
            )
            .unwrap();
        st.query_map([], |r| {
            Ok(Library { id: r.get(0)?, path: r.get(1)?, kind: r.get(2)?, scanned_at: r.get(3)?, titles: r.get(4)?, files: r.get(5)? })
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }

    /// Bytes of video per library: [(library path, bytes)].
    pub fn library_bytes(&self) -> Vec<(String, i64)> {
        let c = self.conn();
        let mut st = c
            .prepare("SELECT l.path, COALESCE((SELECT SUM(size) FROM files f WHERE f.library_id = l.id), 0) FROM libraries l")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().filter_map(Result::ok).collect()
    }

    pub fn source_count(&self) -> (i64, i64) {
        self.conn()
            .query_row("SELECT COUNT(*), COALESCE(SUM(enabled), 0) FROM sources", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap_or((0, 0))
    }

    pub fn add_library(&self, path: &str, kind: &str) -> rusqlite::Result<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO libraries(path, kind, added_at) VALUES(?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET kind = excluded.kind",
            params![path, kind, now()],
        )?;
        c.query_row("SELECT id FROM libraries WHERE path = ?1", [path], |r| r.get(0))
    }

    pub fn remove_library(&self, id: i64) -> bool {
        let c = self.conn();
        let n = c.execute("DELETE FROM libraries WHERE id = ?1", [id]).unwrap_or(0);
        c.execute("DELETE FROM titles WHERE id NOT IN (SELECT DISTINCT title_id FROM files)", []).ok();
        n > 0
    }

    // ---------- scanning ----------
    pub fn begin_scan(&self, library_id: i64) {
        self.conn().execute("UPDATE files SET seen = 0 WHERE library_id = ?1", [library_id]).ok();
    }

    /// Record one video file. Returns true when the file is new.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_file(
        &self,
        library_id: i64,
        path: &str,
        size: i64,
        mtime: i64,
        kind: &str,
        title: &str,
        year: Option<i32>,
        episode: Option<(i32, i32)>,
        resolution: Option<&str>,
        source: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        let norm = crate::parse::norm(title);
        let key = match (kind, year) {
            ("movie", Some(y)) => format!("movie:{norm}:{y}"),
            ("movie", None) => format!("movie:{norm}:"),
            // Shows group by name alone so files with and without a year end up together.
            _ => format!("show:{norm}"),
        };
        let ts = now();
        tx.execute(
            "INSERT INTO titles(kind, key, title, year, sort_title, added_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(key) DO UPDATE SET year = COALESCE(titles.year, excluded.year)",
            params![kind, key, title, year, sort_title(title), ts],
        )?;
        let title_id: i64 = tx.query_row("SELECT id FROM titles WHERE key = ?1", [&key], |r| r.get(0))?;
        let episode_id: Option<i64> = match episode {
            Some((s, e)) => {
                tx.execute(
                    "INSERT INTO episodes(title_id, season, episode) VALUES(?1, ?2, ?3) ON CONFLICT DO NOTHING",
                    params![title_id, s, e],
                )?;
                Some(tx.query_row(
                    "SELECT id FROM episodes WHERE title_id = ?1 AND season = ?2 AND episode = ?3",
                    params![title_id, s, e],
                    |r| r.get(0),
                )?)
            }
            None => None,
        };
        let existed: bool = tx
            .query_row("SELECT 1 FROM files WHERE path = ?1", [path], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        tx.execute(
            "INSERT INTO files(path, library_id, title_id, episode_id, size, mtime, resolution, source, added_at, seen)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1)
             ON CONFLICT(path) DO UPDATE SET library_id = excluded.library_id, title_id = excluded.title_id,
               episode_id = excluded.episode_id, size = excluded.size, mtime = excluded.mtime,
               resolution = excluded.resolution, source = excluded.source, seen = 1",
            params![path, library_id, title_id, episode_id, size, mtime, resolution, source, ts],
        )?;
        tx.commit()?;
        Ok(!existed)
    }

    /// Drop files that were not seen in this scan, then titles and episodes left without files.
    pub fn finish_scan(&self, library_id: i64) -> usize {
        let c = self.conn();
        let gone = c.execute("DELETE FROM files WHERE library_id = ?1 AND seen = 0", [library_id]).unwrap_or(0);
        c.execute("DELETE FROM titles WHERE id NOT IN (SELECT DISTINCT title_id FROM files)", []).ok();
        // Episodes with no file only stay when metadata described them (they show as "not on this server").
        c.execute(
            "DELETE FROM episodes WHERE name IS NULL AND id NOT IN (SELECT episode_id FROM files WHERE episode_id IS NOT NULL)",
            [],
        )
        .ok();
        c.execute("UPDATE libraries SET scanned_at = ?1 WHERE id = ?2", params![now(), library_id]).ok();
        gone
    }

    // ---------- matching ----------
    pub fn pending_matches(&self) -> Vec<Pending> {
        let c = self.conn();
        let mut st = c
            .prepare("SELECT id, kind, title, year FROM titles WHERE match_state = 0 ORDER BY added_at DESC")
            .unwrap();
        st.query_map([], |r| Ok(Pending { id: r.get(0)?, kind: r.get(1)?, title: r.get(2)?, year: r.get(3)? }))
            .unwrap()
            .filter_map(Result::ok)
            .collect()
    }

    pub fn mark_not_found(&self, id: i64) {
        self.conn()
            .execute("UPDATE titles SET match_state = 2, matched_at = ?1 WHERE id = ?2", params![now(), id])
            .ok();
    }

    /// TVmaze shows saved before Flux kept character pictures apart from actor photos.
    pub fn shows_needing_cast(&self) -> Vec<(i64, i64)> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT id, ids FROM titles WHERE match_source = 'tvmaze' AND people != '[]'
                 AND people NOT LIKE '%\"character_photo\"%'",
            )
            .unwrap();
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|(id, ids)| serde_json::from_str::<Value>(&ids).ok()?["tvmaze"].as_i64().map(|t| (id, t)))
            .collect()
    }

    pub fn set_people(&self, id: i64, people: &[Value]) {
        self.conn()
            .execute("UPDATE titles SET people = ?1 WHERE id = ?2", params![Value::Array(people.to_vec()).to_string(), id])
            .ok();
    }

    /// Matched titles that are missing a poster or a backdrop and haven't been
    /// looked up with the person's art keys yet: (id, kind, ids).
    pub fn titles_needing_art(&self) -> Vec<(i64, String, Value)> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT id, kind, ids FROM titles WHERE match_state = 1 AND art_checked = 0
                 AND (poster IS NULL OR poster = '' OR backdrop IS NULL OR backdrop = '')",
            )
            .unwrap();
        st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .unwrap()
            .filter_map(Result::ok)
            .map(|(id, kind, ids)| (id, kind, serde_json::from_str(&ids).unwrap_or(Value::Null)))
            .collect()
    }

    /// Fill a missing poster or backdrop (never replaces one that is there) and
    /// remember that this title was looked at.
    pub fn set_art(&self, id: i64, poster: Option<&str>, backdrop: Option<&str>) {
        self.conn()
            .execute(
                "UPDATE titles SET
                   poster = CASE WHEN poster IS NULL OR poster = '' THEN COALESCE(?2, poster) ELSE poster END,
                   backdrop = CASE WHEN backdrop IS NULL OR backdrop = '' THEN COALESCE(?3, backdrop) ELSE backdrop END,
                   art_checked = 1
                 WHERE id = ?1",
                params![id, poster, backdrop],
            )
            .ok();
    }

    /// Look for art again, e.g. after a key was added.
    pub fn reset_art(&self) {
        self.conn().execute("UPDATE titles SET art_checked = 0", []).ok();
    }

    /// Ask for every title (or only films) to be matched again, e.g. after adding a TMDB key.
    pub fn reset_matches(&self, kind: Option<&str>) {
        let c = self.conn();
        match kind {
            Some(k) => c.execute("UPDATE titles SET match_state = 0 WHERE kind = ?1", [k]),
            None => c.execute("UPDATE titles SET match_state = 0", []),
        }
        .ok();
    }

    pub fn apply_meta(&self, id: i64, m: &Meta) -> rusqlite::Result<()> {
        let mut c = self.conn();
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE titles SET
               title = COALESCE(?2, title), year = COALESCE(?3, year), overview = ?4, tagline = ?5,
               poster = ?6, backdrop = ?7, genres = ?8, rating = ?9, runtime = ?10, people = ?11,
               ids = ?12, status = ?13, match_state = 1, match_source = ?14, matched_at = ?15,
               sort_title = ?16, art_checked = 0
             WHERE id = ?1",
            params![
                id,
                m.title,
                m.year,
                m.overview,
                m.tagline,
                m.poster,
                m.backdrop,
                serde_json::to_string(&m.genres).unwrap(),
                m.rating,
                m.runtime,
                serde_json::to_string(&m.people).unwrap(),
                serde_json::to_string(&m.ids).unwrap(),
                m.status,
                m.source,
                now(),
                sort_title(m.title.as_deref().unwrap_or("")),
            ],
        )?;
        if m.title.is_none() {
            tx.execute("UPDATE titles SET sort_title = lower(title) WHERE id = ?1", [id])?;
        }
        for e in &m.episodes {
            tx.execute(
                "INSERT INTO episodes(title_id, season, episode, name, overview, still, airdate, runtime)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(title_id, season, episode) DO UPDATE SET name = excluded.name,
                   overview = excluded.overview, still = excluded.still, airdate = excluded.airdate,
                   runtime = excluded.runtime",
                params![id, e.season, e.episode, e.name, e.overview, e.still, e.airdate, e.runtime],
            )?;
        }
        tx.commit()
    }

    // ---------- reading ----------
    pub fn counts(&self) -> (i64, i64, i64, i64) {
        let c = self.conn();
        let q = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0);
        (
            q("SELECT COUNT(*) FROM titles WHERE kind = 'movie'"),
            q("SELECT COUNT(*) FROM titles WHERE kind = 'show'"),
            q("SELECT COUNT(*) FROM files"),
            q("SELECT COUNT(*) FROM titles WHERE match_state = 0"),
        )
    }

    pub fn titles(&self) -> Vec<Value> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT t.id, t.kind, t.title, t.year, t.poster, t.backdrop, t.genres, t.rating, t.overview,
                   t.match_state, t.sort_title,
                   (SELECT MAX(f.added_at) FROM files f WHERE f.title_id = t.id),
                   (SELECT COUNT(DISTINCT e.season) FROM episodes e JOIN files f ON f.episode_id = e.id WHERE e.title_id = t.id),
                   (SELECT COUNT(DISTINCT f.episode_id) FROM files f WHERE f.title_id = t.id AND f.episode_id IS NOT NULL),
                   (SELECT GROUP_CONCAT(DISTINCT f.resolution) FROM files f WHERE f.title_id = t.id),
                   t.runtime
                 FROM titles t ORDER BY t.sort_title",
            )
            .unwrap();
        st.query_map([], |r| {
            let genres: String = r.get(6)?;
            let res: Option<String> = r.get(14)?;
            Ok(serde_json::json!({
                "id": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "title": r.get::<_, String>(2)?,
                "year": r.get::<_, Option<i32>>(3)?,
                "poster": r.get::<_, Option<String>>(4)?,
                "backdrop": r.get::<_, Option<String>>(5)?,
                "genres": serde_json::from_str::<Value>(&genres).unwrap_or(Value::Array(vec![])),
                "rating": r.get::<_, Option<f64>>(7)?,
                "overview": r.get::<_, Option<String>>(8)?,
                "matched": r.get::<_, i64>(9)? == 1,
                "sort": r.get::<_, String>(10)?,
                "added": r.get::<_, Option<i64>>(11)?,
                "seasons": r.get::<_, i64>(12)?,
                "episodes": r.get::<_, i64>(13)?,
                "resolutions": res.map(|s| s.split(',').map(String::from).collect::<Vec<_>>()).unwrap_or_default(),
                "runtime": r.get::<_, Option<i64>>(15)?,
            }))
        })
        .unwrap()
        .filter_map(Result::ok)
        .collect()
    }

    pub fn title(&self, id: i64) -> Option<Value> {
        let c = self.conn();
        let mut t = c
            .query_row(
                "SELECT id, kind, title, year, overview, tagline, poster, backdrop, genres, rating, runtime,
                   people, ids, status, match_state, match_source
                 FROM titles WHERE id = ?1",
                [id],
                |r| {
                    let j = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null);
                    Ok(serde_json::json!({
                        "id": r.get::<_, i64>(0)?,
                        "kind": r.get::<_, String>(1)?,
                        "title": r.get::<_, String>(2)?,
                        "year": r.get::<_, Option<i32>>(3)?,
                        "overview": r.get::<_, Option<String>>(4)?,
                        "tagline": r.get::<_, Option<String>>(5)?,
                        "poster": r.get::<_, Option<String>>(6)?,
                        "backdrop": r.get::<_, Option<String>>(7)?,
                        "genres": j(r.get(8)?),
                        "rating": r.get::<_, Option<f64>>(9)?,
                        "runtime": r.get::<_, Option<i64>>(10)?,
                        "people": j(r.get(11)?),
                        "ids": j(r.get(12)?),
                        "status": r.get::<_, Option<String>>(13)?,
                        "matched": r.get::<_, i64>(14)? == 1,
                        "source": r.get::<_, Option<String>>(15)?,
                    }))
                },
            )
            .optional()
            .ok()??;

        let file_row = |r: &rusqlite::Row| -> rusqlite::Result<Value> {
            let path: String = r.get(0)?;
            let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Ok(serde_json::json!({
                "path": path, "name": name, "size": r.get::<_, i64>(1)?,
                "resolution": r.get::<_, Option<String>>(2)?, "source": r.get::<_, Option<String>>(3)?,
                "added": r.get::<_, i64>(4)?,
                "release": crate::parse::release(&name),
            }))
        };

        let mut st = c
            .prepare("SELECT path, size, resolution, source, added_at FROM files WHERE title_id = ?1 AND episode_id IS NULL ORDER BY size DESC")
            .unwrap();
        let files: Vec<Value> = st.query_map([id], file_row).unwrap().filter_map(Result::ok).collect();
        t["files"] = Value::Array(files);

        let mut st = c
            .prepare("SELECT id, season, episode, name, overview, still, airdate, runtime FROM episodes WHERE title_id = ?1 ORDER BY season, episode")
            .unwrap();
        let eps: Vec<(i64, Value)> = st
            .query_map([id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    serde_json::json!({
                        "season": r.get::<_, i32>(1)?, "episode": r.get::<_, i32>(2)?,
                        "name": r.get::<_, Option<String>>(3)?, "overview": r.get::<_, Option<String>>(4)?,
                        "still": r.get::<_, Option<String>>(5)?, "airdate": r.get::<_, Option<String>>(6)?,
                        "runtime": r.get::<_, Option<i64>>(7)?,
                    }),
                ))
            })
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        let mut fst = c
            .prepare("SELECT path, size, resolution, source, added_at FROM files WHERE episode_id = ?1 ORDER BY size DESC")
            .unwrap();
        let episodes: Vec<Value> = eps
            .into_iter()
            .map(|(eid, mut e)| {
                let files: Vec<Value> = fst.query_map([eid], file_row).unwrap().filter_map(Result::ok).collect();
                e["files"] = Value::Array(files);
                e
            })
            .collect();
        t["episodes"] = Value::Array(episodes);
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_art_is_filled_once_and_never_replaced() {
        let db = Db::memory();
        let lib = db.add_library("/m", "mixed").unwrap();
        db.upsert_file(lib, "/m/b.mkv", 10, 1, "show", "Severance", None, Some((1, 1)), None, None).unwrap();
        let id = db.pending_matches()[0].id;
        let m = Meta { poster: Some("tvmaze.jpg".into()), source: "tvmaze", ..Default::default() };
        db.apply_meta(id, &m).unwrap();
        assert_eq!(db.titles_needing_art().len(), 1);
        db.set_art(id, Some("other.jpg"), Some("back.jpg"));
        let t = db.title(id).unwrap();
        assert_eq!(t["poster"], "tvmaze.jpg");
        assert_eq!(t["backdrop"], "back.jpg");
        assert!(db.titles_needing_art().is_empty());
    }

    #[test]
    fn files_group_into_titles_and_vanish_when_deleted() {
        let db = Db::memory();
        let lib = db.add_library("/m", "mixed").unwrap();
        db.begin_scan(lib);
        assert!(db.upsert_file(lib, "/m/a.mkv", 10, 1, "movie", "Heat", Some(1995), None, Some("1080p"), None).unwrap());
        db.upsert_file(lib, "/m/b.mkv", 10, 1, "show", "Severance", None, Some((1, 1)), None, None).unwrap();
        db.upsert_file(lib, "/m/c.mkv", 10, 1, "show", "severance", Some(2022), Some((1, 2)), None, None).unwrap();
        db.finish_scan(lib);
        let t = db.titles();
        assert_eq!(t.len(), 2);
        let show = t.iter().find(|x| x["kind"] == "show").unwrap();
        assert_eq!(show["episodes"], 2);
        assert_eq!(show["year"], 2022);

        // Second scan only sees the film: the show disappears.
        db.begin_scan(lib);
        assert!(!db.upsert_file(lib, "/m/a.mkv", 10, 1, "movie", "Heat", Some(1995), None, None, None).unwrap());
        db.finish_scan(lib);
        assert_eq!(db.titles().len(), 1);
        assert_eq!(db.pending_matches().len(), 1);
    }

    #[test]
    fn metadata_fills_a_title() {
        let db = Db::memory();
        let lib = db.add_library("/m", "tv").unwrap();
        db.upsert_file(lib, "/m/s/e1.mkv", 5, 1, "show", "Severance", None, Some((1, 1)), None, None).unwrap();
        let id = db.pending_matches()[0].id;
        let m = Meta {
            title: Some("Severance".into()),
            year: Some(2022),
            poster: Some("p.jpg".into()),
            genres: vec!["Drama".into()],
            episodes: vec![
                EpisodeMeta { season: 1, episode: 1, name: Some("Good News About Hell".into()), ..Default::default() },
                EpisodeMeta { season: 1, episode: 2, name: Some("Half Loop".into()), ..Default::default() },
            ],
            source: "tvmaze",
            ..Default::default()
        };
        db.apply_meta(id, &m).unwrap();
        let t = db.title(id).unwrap();
        assert_eq!(t["poster"], "p.jpg");
        assert_eq!(t["episodes"].as_array().unwrap().len(), 2);
        assert_eq!(t["episodes"][0]["files"].as_array().unwrap().len(), 1);
        assert_eq!(t["episodes"][1]["files"].as_array().unwrap().len(), 0);
        assert!(db.pending_matches().is_empty());
    }
}
