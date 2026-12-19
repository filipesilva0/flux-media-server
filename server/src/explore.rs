//! Explore: what's trending, popular and coming soon (TMDB with the person's
//! own key, or what airs today from TVmaze without one), marked with what is
//! already in the library or on the wishlist. Also the wishlist itself.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::params;
use serde_json::{json, Value};

use crate::db::{self, Db};
use crate::meta::{Client, MetaError};
use crate::parse;

/// Lists change slowly; ask the sites at most this often.
const KEEP_FOR: Duration = Duration::from_secs(6 * 60 * 60);
const TMDB_IMG: &str = "https://image.tmdb.org/t/p/";

static CACHE: Mutex<Option<(Instant, String, Value)>> = Mutex::new(None);

/// Each profile has its own wishlist. profile_id is NULL only for titles wished
/// for before any profile existed; the admin takes those over.
pub const WISHLIST_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS wishlist (
  id INTEGER PRIMARY KEY,
  profile_id INTEGER REFERENCES profiles(id) ON DELETE CASCADE,
  key TEXT NOT NULL,             -- tmdb:movie:603 | tmdb:tv:1396 | tvmaze:169
  kind TEXT NOT NULL,            -- movie | show
  title TEXT NOT NULL,
  year INTEGER,
  poster TEXT,
  backdrop TEXT,
  overview TEXT,
  ids TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL,           -- get | saved
  added_at INTEGER NOT NULL,
  UNIQUE (profile_id, key)
);
"#;

/// Wishlists from before profiles had one each: rebuild the table with a
/// profile column and give the titles to the admin.
pub fn migrate_wishlist(c: &rusqlite::Connection) {
    let has: bool = c
        .query_row("SELECT COUNT(*) FROM pragma_table_info('wishlist') WHERE name = 'profile_id'", [], |r| r.get::<_, i64>(0))
        .map(|n| n > 0)
        .unwrap_or(true);
    if has {
        return;
    }
    let _ = c.execute_batch(&format!(
        "BEGIN;
         ALTER TABLE wishlist RENAME TO wishlist_old;
         {WISHLIST_SCHEMA}
         INSERT INTO wishlist (id, profile_id, key, kind, title, year, poster, backdrop, overview, ids, state, added_at)
           SELECT id, (SELECT id FROM profiles WHERE admin = 1 ORDER BY id LIMIT 1), key, kind, title, year, poster, backdrop, overview, ids, state, added_at
           FROM wishlist_old;
         DROP TABLE wishlist_old;
         COMMIT;"
    ));
}

const WISH_COLS: &str = "w.id, w.key, w.kind, w.title, w.year, w.poster, w.backdrop, w.overview, w.ids, w.state, w.added_at";

fn wish_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "key": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
        "title": r.get::<_, String>(3)?, "year": r.get::<_, Option<i64>>(4)?, "poster": r.get::<_, Option<String>>(5)?,
        "backdrop": r.get::<_, Option<String>>(6)?, "overview": r.get::<_, Option<String>>(7)?,
        "ids": serde_json::from_str::<Value>(&r.get::<_, String>(8)?).unwrap_or(Value::Null),
        "state": r.get::<_, String>(9)?, "added_at": r.get::<_, i64>(10)?,
    }))
}

fn year(s: &Value) -> Option<i64> {
    s.as_str().and_then(|d| d.get(..4)).and_then(|y| y.parse().ok())
}

/// One TMDB result as an Explore item.
pub fn from_tmdb(v: &Value, forced: Option<&str>) -> Option<Value> {
    let media = forced.or(v["media_type"].as_str())?;
    let (kind, title, date) = match media {
        "movie" => ("movie", v["title"].as_str()?, &v["release_date"]),
        "tv" => ("show", v["name"].as_str()?, &v["first_air_date"]),
        _ => return None,
    };
    let id = v["id"].as_i64()?;
    let img = |k: &str, size: &str| v[k].as_str().map(|p| format!("{TMDB_IMG}{size}{p}"));
    Some(json!({
        "key": format!("tmdb:{media}:{id}"), "kind": kind, "title": title, "year": year(date),
        "date": date.as_str().filter(|d| !d.is_empty()),
        "poster": img("poster_path", "w500"), "backdrop": img("backdrop_path", "w1280"),
        "overview": v["overview"].as_str().filter(|s| !s.is_empty()),
        "rating": v["vote_average"].as_f64().filter(|r| *r > 0.0).map(|r| (r * 10.0).round() / 10.0),
        "ids": {"tmdb": id},
        "link": format!("https://www.themoviedb.org/{media}/{id}"),
    }))
}

/// Shows with an episode in a TVmaze schedule, most followed first.
pub fn from_schedule(lists: &[Value]) -> Vec<Value> {
    let mut seen = HashMap::new();
    let mut out: Vec<(i64, Value)> = vec![];
    for list in lists {
        for e in list.as_array().into_iter().flatten() {
            let show = if e["show"].is_object() { &e["show"] } else { &e["_embedded"]["show"] };
            let Some(id) = show["id"].as_i64() else { continue };
            if seen.insert(id, ()).is_some() {
                continue;
            }
            let poster = show["image"]["original"].as_str().or(show["image"]["medium"].as_str());
            let Some(poster) = poster else { continue };
            let mut ids = json!({"tvmaze": id});
            if let Some(i) = show["externals"]["imdb"].as_str() {
                ids["imdb"] = json!(i);
            }
            if let Some(t) = show["externals"]["thetvdb"].as_i64() {
                ids["tvdb"] = json!(t);
            }
            let weight = show["weight"].as_i64().unwrap_or(0);
            out.push((
                weight,
                json!({
                    "key": format!("tvmaze:{id}"), "kind": "show", "title": show["name"], "year": year(&show["premiered"]),
                    "poster": poster, "backdrop": Value::Null,
                    "overview": show["summary"].as_str().map(|s| s.replace("<p>", "").replace("</p>", "").replace("<b>", "").replace("</b>", "").replace("<i>", "").replace("</i>", "")),
                    "rating": show["rating"]["average"],
                    "ids": ids, "link": show["url"],
                    "episode": format!("S{:02}E{:02}", e["season"].as_i64().unwrap_or(0), e["number"].as_i64().unwrap_or(0)),
                }),
            ));
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.0));
    out.into_iter().map(|x| x.1).take(40).collect()
}

fn today() -> String {
    // UTC date, good enough for "today's episodes".
    let days = db::now().div_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

/// The TMDB lists: (id, title, sub, path, forced media type).
const TMDB_LISTS: [(&str, &str, &str, &str, Option<&str>); 4] = [
    ("trending", "Trending this week", "What everyone is watching right now", "trending/all/week", None),
    ("films", "Popular films", "The films people are looking at most", "movie/popular", Some("movie")),
    ("shows", "Popular shows", "The shows people are looking at most", "tv/popular", Some("tv")),
    ("soon", "Coming soon", "Films about to reach cinemas", "movie/upcoming", Some("movie")),
];
/// TMDB serves at most this many pages of a list.
const TMDB_MAX_PAGE: i64 = 500;

/// Items of one TMDB list page, and whether there is a next page.
fn tmdb_page(list: &Value, forced: Option<&str>) -> (Vec<Value>, bool) {
    let items = list["results"].as_array().into_iter().flatten().filter_map(|v| from_tmdb(v, forced)).collect();
    let page = list["page"].as_i64().unwrap_or(1);
    let total = list["total_pages"].as_i64().unwrap_or(1).min(TMDB_MAX_PAGE);
    (items, page < total)
}

async fn fetch_lists(meta: &Client, key: Option<&str>) -> Result<Value, MetaError> {
    let mut sections = vec![];
    if let Some(k) = key {
        for (id, title, sub, path, forced) in TMDB_LISTS {
            let list = meta.tmdb_list(k, path).await?.unwrap_or(Value::Null);
            let (items, more) = tmdb_page(&list, forced);
            sections.push(json!({"id": id, "title": title, "sub": sub, "items": items, "more": more}));
        }
    } else {
        let day = today();
        let web = meta.tvmaze_schedule(true, "", &day).await?.unwrap_or(Value::Null);
        let tv = meta.tvmaze_schedule(false, "US", &day).await?.unwrap_or(Value::Null);
        sections.push(json!({"id": "today", "title": "New episodes today", "sub": "Shows with an episode out today, most followed first", "items": from_schedule(&[web, tv])}));
    }
    Ok(json!({ "source": if key.is_some() { "tmdb" } else { "tvmaze" }, "sections": sections }))
}

/// The lists, from the cache when fresh. Errors only when nothing is cached.
pub async fn lists(meta: &Client, key: Option<&str>) -> Result<Value, String> {
    let tag = if key.is_some() { "tmdb" } else { "tvmaze" }.to_string();
    if let Some((at, t, v)) = CACHE.lock().unwrap().as_ref() {
        if *t == tag && at.elapsed() < KEEP_FOR {
            return Ok(v.clone());
        }
    }
    match fetch_lists(meta, key).await {
        Ok(v) => {
            *CACHE.lock().unwrap() = Some((Instant::now(), tag, v.clone()));
            Ok(v)
        }
        Err(e) => match CACHE.lock().unwrap().as_ref() {
            Some((_, t, v)) if *t == tag => Ok(v.clone()),
            _ => Err(e.to_string()),
        },
    }
}

/// Whether "See all" knows a list by this id.
pub fn known(id: &str, tmdb: bool) -> bool {
    if tmdb { TMDB_LISTS.iter().any(|l| l.0 == id) } else { id == "today" }
}

static PAGES: Mutex<Option<HashMap<(String, i64), (Instant, Value)>>> = Mutex::new(None);

/// One whole list, a page at a time, for the "See all" page. Page 1 is the
/// row Explore already shows; TVmaze's list has only the one page.
pub async fn list_page(meta: &Client, key: Option<&str>, id: &str, page: i64) -> Result<Value, String> {
    let page = page.clamp(1, TMDB_MAX_PAGE);
    let Some(k) = key else {
        let all = lists(meta, None).await?;
        let sec = all["sections"].as_array().into_iter().flatten().find(|s| s["id"] == id).cloned();
        let Some(mut sec) = sec else { return Err("there's no such list".into()) };
        if page > 1 {
            sec["items"] = json!([]);
        }
        sec["page"] = json!(page);
        sec["more"] = json!(false);
        return Ok(sec);
    };
    let Some((_, title, sub, path, forced)) = TMDB_LISTS.iter().find(|l| l.0 == id) else {
        return Err("there's no such list".into());
    };
    let ck = (id.to_string(), page);
    if let Some((at, v)) = PAGES.lock().unwrap().as_ref().and_then(|m| m.get(&ck)) {
        if at.elapsed() < KEEP_FOR {
            return Ok(v.clone());
        }
    }
    let list = meta.tmdb_list(k, &format!("{path}?page={page}")).await.map_err(|e| e.to_string())?.unwrap_or(Value::Null);
    let (items, more) = tmdb_page(&list, *forced);
    let v = json!({"id": id, "title": title, "sub": sub, "items": items, "page": page, "more": more});
    let mut m = PAGES.lock().unwrap();
    let m = m.get_or_insert_with(HashMap::new);
    if m.len() > 400 {
        m.clear();
    }
    m.insert(ck, (Instant::now(), v.clone()));
    Ok(v)
}

/// Forget the cached lists (a key was added or removed).
pub fn forget() {
    *CACHE.lock().unwrap() = None;
    *PAGES.lock().unwrap() = None;
}

impl Db {
    /// For "In library" marks: (title id, kind, normalised title, year, ids).
    pub fn library_index(&self) -> Vec<(i64, String, String, Option<i64>, Value)> {
        let c = self.conn();
        let mut st = c.prepare("SELECT id, kind, title, year, ids FROM titles").unwrap();
        st.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, String>(4)?))
        })
        .unwrap()
        .flatten()
        .map(|(id, k, t, y, ids)| (id, k, parse::norm(&t), y, serde_json::from_str(&ids).unwrap_or(Value::Null)))
        .collect()
    }

    /// One profile's wishlist, newest first.
    pub fn wishlist(&self, profile: i64) -> Vec<Value> {
        let c = self.conn();
        let mut st = c.prepare(&format!("SELECT {WISH_COLS} FROM wishlist w WHERE w.profile_id = ?1 ORDER BY w.added_at DESC")).unwrap();
        st.query_map([profile], wish_row).unwrap().flatten().collect()
    }

    /// What the other profiles pressed Get it on: the admin finds releases for them.
    pub fn others_wanted(&self, admin: i64) -> Vec<Value> {
        let c = self.conn();
        let mut st = c
            .prepare(&format!(
                "SELECT {WISH_COLS}, p.id, p.name, p.color FROM wishlist w JOIN profiles p ON p.id = w.profile_id
                 WHERE w.profile_id != ?1 AND w.state = 'get' ORDER BY w.added_at DESC"
            ))
            .unwrap();
        st.query_map([admin], |r| {
            let mut v = wish_row(r)?;
            v["by"] = json!({ "id": r.get::<_, i64>(11)?, "name": r.get::<_, String>(12)?, "color": r.get::<_, i64>(13)? });
            Ok(v)
        })
        .unwrap()
        .flatten()
        .collect()
    }

    /// Add (or move) a title on a profile's wishlist.
    pub fn wish(&self, profile: i64, item: &Value, state: &str) -> rusqlite::Result<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO wishlist (profile_id, key, kind, title, year, poster, backdrop, overview, ids, state, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(profile_id, key) DO UPDATE SET state = excluded.state",
            params![
                profile,
                item["key"].as_str(),
                item["kind"].as_str(),
                item["title"].as_str(),
                item["year"].as_i64(),
                item["poster"].as_str(),
                item["backdrop"].as_str(),
                item["overview"].as_str(),
                item["ids"].to_string(),
                state,
                db::now()
            ],
        )?;
        c.query_row("SELECT id FROM wishlist WHERE profile_id = ?1 AND key = ?2", params![profile, item["key"].as_str()], |r| r.get(0))
    }

    /// Take a title off a profile's wishlist.
    pub fn unwish(&self, profile: i64, id: i64) -> bool {
        self.conn().execute("DELETE FROM wishlist WHERE id = ?1 AND profile_id = ?2", [id, profile]).unwrap_or(0) > 0
    }

    /// A download for this wish was filed into the library: whoever wished for it has it now.
    pub fn wish_done(&self, id: i64) {
        let _ = self.conn().execute("DELETE FROM wishlist WHERE id = ?1", [id]);
    }

    pub fn set_wish_state(&self, profile: i64, id: i64, state: &str) -> bool {
        self.conn().execute("UPDATE wishlist SET state = ?3 WHERE id = ?1 AND profile_id = ?2", params![id, profile, state]).unwrap_or(0) > 0
    }
}

/// Mark each item: in the library (with its title id) or on the wishlist.
pub fn mark(items: &mut [Value], lib: &[(i64, String, String, Option<i64>, Value)], wish: &[Value]) {
    for it in items.iter_mut() {
        let kind = it["kind"].as_str().unwrap_or("").to_string();
        let ids = it["ids"].clone();
        let name = parse::norm(it["title"].as_str().unwrap_or(""));
        let y = it["year"].as_i64();
        let same_id = |o: &Value| {
            ["tmdb", "tvmaze", "imdb"].iter().any(|k| !ids[*k].is_null() && ids[*k] == o[*k])
        };
        let found = lib.iter().find(|(_, k, t, ly, o)| {
            *k == kind && (same_id(o) || (*t == name && (y.is_none() || ly.is_none() || (y.unwrap() - ly.unwrap()).abs() <= 1)))
        });
        if let Some(f) = found {
            it["library_id"] = json!(f.0);
        }
        if let Some(w) = wish.iter().find(|w| w["key"] == it["key"]) {
            it["wish"] = json!({"id": w["id"], "state": w["state"]});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmdb_results_become_items() {
        let v = json!({"media_type": "tv", "id": 1396, "name": "Breaking Bad", "first_air_date": "2008-01-20", "poster_path": "/p.jpg", "vote_average": 8.91});
        let it = from_tmdb(&v, None).unwrap();
        assert_eq!(it["key"], "tmdb:tv:1396");
        assert_eq!(it["kind"], "show");
        assert_eq!(it["year"], 2008);
        assert_eq!(it["rating"], 8.9);
        assert!(from_tmdb(&json!({"media_type": "person", "id": 1}), None).is_none());
        assert_eq!(from_tmdb(&json!({"id": 603, "title": "The Matrix"}), Some("movie")).unwrap()["key"], "tmdb:movie:603");
    }

    #[test]
    fn schedule_lists_each_show_once_by_weight() {
        let web = json!([
            {"season": 1, "number": 3, "_embedded": {"show": {"id": 1, "name": "Small", "weight": 10, "image": {"medium": "s.jpg"}}}},
            {"season": 2, "number": 1, "_embedded": {"show": {"id": 2, "name": "Big", "weight": 99, "premiered": "2020-01-01", "image": {"original": "b.jpg"}, "externals": {"imdb": "tt1"}}}}
        ]);
        let tv = json!([{"season": 2, "number": 2, "show": {"id": 2, "name": "Big", "weight": 99, "image": {"original": "b.jpg"}}}]);
        let items = from_schedule(&[web, tv]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["title"], "Big");
        assert_eq!(items[0]["episode"], "S02E01");
        assert_eq!(items[0]["ids"]["imdb"], "tt1");
    }

    #[test]
    fn marks_library_and_wishlist() {
        let db = Db::memory();
        let lib = db.add_library("/m", "mixed").unwrap();
        db.upsert_file(lib, "/m/a.mkv", 1, 1, "movie", "The Matrix", Some(1999), None, None, None).unwrap();
        let mut items = vec![
            json!({"key": "tmdb:movie:603", "kind": "movie", "title": "The Matrix", "year": 1999, "ids": {"tmdb": 603}}),
            json!({"key": "tmdb:movie:604", "kind": "movie", "title": "The Matrix Reloaded", "year": 2003, "ids": {"tmdb": 604}}),
        ];
        let me = db.add_profile("Ana", 0, Some("secret1")).unwrap().id;
        let id = db.wish(me, &items[1], "saved").unwrap();
        assert_eq!(db.wish(me, &items[1], "get").unwrap(), id);
        mark(&mut items, &db.library_index(), &db.wishlist(me));
        assert!(items[0]["library_id"].is_i64());
        assert!(items[1]["library_id"].is_null());
        assert_eq!(items[1]["wish"]["state"], "get");
        assert!(db.unwish(me, id));
        assert!(db.wishlist(me).is_empty());
    }

    #[test]
    fn every_profile_has_its_own_wishlist() {
        let db = Db::memory();
        let admin = db.add_profile("Ana", 0, Some("secret1")).unwrap().id;
        let kid = db.add_profile("Rui", 1, None).unwrap().id;
        let t = json!({"key": "tmdb:movie:603", "kind": "movie", "title": "The Matrix", "year": 1999, "ids": {"tmdb": 603}});
        let mine = db.wish(admin, &t, "saved").unwrap();
        let theirs = db.wish(kid, &t, "get").unwrap();
        assert_ne!(mine, theirs);
        assert_eq!(db.wishlist(admin)[0]["state"], "saved");
        assert_eq!(db.wishlist(kid)[0]["state"], "get");
        // A profile can't change or remove someone else's wish.
        assert!(!db.set_wish_state(kid, mine, "get"));
        assert!(!db.unwish(kid, mine));
        // The admin sees what the others are looking for, not their own.
        let others = db.others_wanted(admin);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0]["by"]["name"], "Rui");
        db.wish_done(theirs);
        assert!(db.wishlist(kid).is_empty());
        assert_eq!(db.wishlist(admin).len(), 1);
    }

    #[test]
    fn old_wishlists_go_to_the_admin() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE profiles (id INTEGER PRIMARY KEY, admin INTEGER NOT NULL DEFAULT 0);
             INSERT INTO profiles VALUES (4, 0), (7, 1);
             CREATE TABLE wishlist (id INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, title TEXT NOT NULL, year INTEGER,
               poster TEXT, backdrop TEXT, overview TEXT, ids TEXT NOT NULL DEFAULT '{}', state TEXT NOT NULL, added_at INTEGER NOT NULL);
             INSERT INTO wishlist (key, kind, title, state, added_at) VALUES ('tmdb:movie:603', 'movie', 'The Matrix', 'get', 1);",
        )
        .unwrap();
        migrate_wishlist(&c);
        migrate_wishlist(&c);
        let owner: i64 = c.query_row("SELECT profile_id FROM wishlist", [], |r| r.get(0)).unwrap();
        assert_eq!(owner, 7);
    }

    #[test]
    fn tmdb_pages_know_when_there_is_more() {
        let list = json!({"page": 2, "total_pages": 3, "results": [{"id": 603, "title": "The Matrix"}]});
        let (items, more) = tmdb_page(&list, Some("movie"));
        assert_eq!(items.len(), 1);
        assert!(more);
        assert!(!tmdb_page(&json!({"page": 3, "total_pages": 3, "results": []}), None).1);
        assert!(!tmdb_page(&json!({"page": 500, "total_pages": 9000, "results": []}), None).1);
        assert!(known("films", true) && !known("films", false) && known("today", false) && !known("x", true));
    }

    #[test]
    fn today_is_a_date() {
        let t = today();
        assert_eq!(t.len(), 10);
        assert!(t.starts_with("20"));
    }
}
