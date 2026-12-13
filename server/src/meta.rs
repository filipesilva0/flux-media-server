//! Free metadata: TVmaze for shows, Wikidata + Wikipedia for films, and TMDB
//! for films when the person adds their own free key. Nothing here costs money.

use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::db::{EpisodeMeta, Meta};

const UA: &str = concat!(
    "FluxMediaServer/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/filipesilva0/flux-media-server)"
);
const TMDB_IMG: &str = "https://image.tmdb.org/t/p/";

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    tvmaze: String,
    wikidata: String,
    wikipedia: String,
    tmdb: String,
    fanart: String,
    /// Gap between calls to the same site; 0 in tests.
    pause: Duration,
    /// When each site may be called next (polite rate limits, shared by all tasks).
    next_at: std::sync::Arc<tokio::sync::Mutex<std::collections::HashMap<&'static str, tokio::time::Instant>>>,
}

/// Each free site gets its own pace: TVmaze allows 20 calls per 10 s,
/// Wikimedia asks for one request at a time, TMDB allows about 40 per second.
fn pace(url: &str) -> (&'static str, u64) {
    if url.contains("tvmaze") {
        ("tvmaze", 520)
    } else if url.contains("fanart") {
        ("fanart", 300)
    } else if url.contains("themoviedb") {
        ("tmdb", 50)
    } else {
        ("wikimedia", 120)
    }
}

#[derive(Debug)]
pub enum MetaError {
    /// Network trouble or a server error: try again later.
    Retry(String),
    /// The key was refused.
    BadKey,
}

impl std::fmt::Display for MetaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MetaError::Retry(s) => write!(f, "{s}"),
            MetaError::BadKey => write!(f, "the TMDB key was refused"),
        }
    }
}

type R<T> = Result<T, MetaError>;

impl Client {
    pub fn new() -> Client {
        // FLUX_TVMAZE_URL / FLUX_TMDB_URL point at stand-ins when testing the web UI offline.
        let host = |var: &str, default: &str| std::env::var(var).unwrap_or_else(|_| default.to_string());
        Client::with_hosts(
            &host("FLUX_TVMAZE_URL", "https://api.tvmaze.com"),
            "https://www.wikidata.org",
            "https://en.wikipedia.org",
            &host("FLUX_TMDB_URL", "https://api.themoviedb.org"),
            Duration::from_millis(1),
        )
    }

    pub fn with_hosts(tvmaze: &str, wikidata: &str, wikipedia: &str, tmdb: &str, pause: Duration) -> Client {
        Client {
            http: reqwest::Client::builder()
                .user_agent(UA)
                .timeout(Duration::from_secs(20))
                .build()
                .expect("http client"),
            tvmaze: tvmaze.into(),
            wikidata: wikidata.into(),
            wikipedia: wikipedia.into(),
            tmdb: tmdb.into(),
            fanart: "https://webservice.fanart.tv".into(),
            pause,
            next_at: Default::default(),
        }
    }

    async fn wait_turn(&self, url: &str) {
        if self.pause.is_zero() {
            return;
        }
        let (site, ms) = pace(url);
        let wait_until = {
            let mut m = self.next_at.lock().await;
            let now = tokio::time::Instant::now();
            let at = m.get(site).copied().filter(|t| *t > now).unwrap_or(now);
            m.insert(site, at + Duration::from_millis(ms));
            at
        };
        tokio::time::sleep_until(wait_until).await;
    }

    async fn get(&self, url: &str, bearer: Option<&str>) -> R<Option<Value>> {
        let mut tries = 0;
        let res = loop {
            self.wait_turn(url).await;
            let mut req = self.http.get(url);
            if let Some(b) = bearer {
                req = req.bearer_auth(b);
            }
            let res = req.send().await.map_err(|e| MetaError::Retry(format!("{}: {e}", host_of(url))))?;
            // Too many requests or a hiccup on their side: wait and try again a few times.
            let code = res.status().as_u16();
            if (code == 429 || code >= 500) && tries < 3 {
                tries += 1;
                let secs = res
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(5 * tries)
                    .min(60);
                if !self.pause.is_zero() {
                    tokio::time::sleep(Duration::from_secs(secs)).await;
                }
                continue;
            }
            break res;
        };
        let st = res.status();
        if st.as_u16() == 404 {
            return Ok(None);
        }
        if st.as_u16() == 401 {
            return Err(MetaError::BadKey);
        }
        if !st.is_success() {
            return Err(MetaError::Retry(format!("{} answered {st}", host_of(url))));
        }
        res.json::<Value>().await.map(Some).map_err(|e| MetaError::Retry(e.to_string()))
    }

    // ---------------- shows: TVmaze ----------------
    pub async fn show(&self, name: &str, year: Option<i32>) -> R<Option<Meta>> {
        let q = urlencoding::encode(name);
        let Some(found) = self.get(&format!("{}/search/shows?q={q}", self.tvmaze), None).await? else {
            return Ok(None);
        };
        let Some(id) = pick_tvmaze(&found, name, year) else { return Ok(None) };
        let Some(show) = self
            .get(&format!("{}/shows/{id}?embed[]=episodes&embed[]=cast", self.tvmaze), None)
            .await?
        else {
            return Ok(None);
        };
        let images = self.get(&format!("{}/shows/{id}/images", self.tvmaze), None).await.ok().flatten();
        Ok(Some(tvmaze_meta(&show, images.as_ref())))
    }

    /// Only the cast of a show Flux already matched (one request).
    pub async fn show_cast(&self, tvmaze_id: i64) -> R<Option<Vec<Value>>> {
        let cast = self.get(&format!("{}/shows/{tvmaze_id}/cast", self.tvmaze), None).await?;
        Ok(cast.map(|c| tvmaze_people(&c)))
    }

    // ---------------- films: TMDB (own key) ----------------
    fn tmdb_url(&self, path: &str, key: &str) -> (String, Option<String>) {
        let sep = if path.contains('?') { '&' } else { '?' };
        if key.starts_with("eyJ") {
            (format!("{}/3/{path}", self.tmdb), Some(key.to_string()))
        } else {
            (format!("{}/3/{path}{sep}api_key={}", self.tmdb, urlencoding::encode(key)), None)
        }
    }

    pub async fn tmdb_check(&self, key: &str) -> R<bool> {
        let (u, b) = self.tmdb_url("configuration", key);
        match self.get(&u, b.as_deref()).await {
            Ok(Some(_)) => Ok(true),
            Ok(None) | Err(MetaError::BadKey) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn tmdb_movie(&self, key: &str, title: &str, year: Option<i32>) -> R<Option<Meta>> {
        let mut path = format!("search/movie?include_adult=false&query={}", urlencoding::encode(title));
        if let Some(y) = year {
            path.push_str(&format!("&year={y}"));
        }
        let (u, b) = self.tmdb_url(&path, key);
        let Some(found) = self.get(&u, b.as_deref()).await? else { return Ok(None) };
        let mut id = found["results"].get(0).and_then(|r| r["id"].as_i64());
        if id.is_none() && year.is_some() {
            // Release years differ between countries; retry without the year.
            let (u, b) = self.tmdb_url(&format!("search/movie?include_adult=false&query={}", urlencoding::encode(title)), key);
            if let Some(f) = self.get(&u, b.as_deref()).await? {
                id = f["results"].get(0).and_then(|r| r["id"].as_i64());
            }
        }
        let Some(id) = id else { return Ok(None) };
        let (u, b) = self.tmdb_url(&format!("movie/{id}?append_to_response=credits"), key);
        Ok(self.get(&u, b.as_deref()).await?.map(|m| tmdb_meta(&m)))
    }

    // ---------------- discovery (Explore) ----------------

    /// A TMDB list such as trending/all/week or movie/popular (own key).
    pub async fn tmdb_list(&self, key: &str, path: &str) -> R<Option<Value>> {
        let (u, b) = self.tmdb_url(path, key);
        self.get(&u, b.as_deref()).await
    }

    /// Episodes airing on a day (TVmaze, free). `web` = streaming services.
    pub async fn tvmaze_schedule(&self, web: bool, country: &str, date: &str) -> R<Option<Value>> {
        let u = if web {
            format!("{}/schedule/web?date={date}", self.tvmaze)
        } else {
            format!("{}/schedule?country={country}&date={date}", self.tvmaze)
        };
        self.get(&u, None).await
    }

    // ---------------- sharper art (own keys) ----------------

    /// Poster and backdrop from TMDB for a film or show Flux already matched,
    /// found by the TMDB, IMDb or TheTVDB id it has.
    pub async fn tmdb_art(&self, key: &str, kind: &str, ids: &Value) -> R<Art> {
        let tv = kind == "show";
        let item = if let Some(id) = ids["tmdb"].as_i64() {
            let (u, b) = self.tmdb_url(&format!("{}/{id}", if tv { "tv" } else { "movie" }), key);
            self.get(&u, b.as_deref()).await?
        } else {
            let (src, ext) = match (ids["imdb"].as_str(), ids["tvdb"].as_i64()) {
                (Some(i), _) => ("imdb_id", i.to_string()),
                (None, Some(t)) => ("tvdb_id", t.to_string()),
                _ => return Ok(Art::default()),
            };
            let (u, b) = self.tmdb_url(&format!("find/{}?external_source={src}", urlencoding::encode(&ext)), key);
            self.get(&u, b.as_deref())
                .await?
                .and_then(|f| f[if tv { "tv_results" } else { "movie_results" }].get(0).cloned())
        };
        Ok(item.map(|i| tmdb_art(&i)).unwrap_or_default())
    }

    /// Poster and backdrop from Fanart.tv (shows by TheTVDB id, films by TMDB or IMDb id).
    pub async fn fanart_art(&self, key: &str, kind: &str, ids: &Value) -> R<Art> {
        let path = if kind == "show" {
            match ids["tvdb"].as_i64() {
                Some(t) => format!("tv/{t}"),
                None => return Ok(Art::default()),
            }
        } else {
            match ids["tmdb"].as_i64().map(|t| t.to_string()).or(ids["imdb"].as_str().map(String::from)) {
                Some(i) => format!("movies/{}", urlencoding::encode(&i)),
                None => return Ok(Art::default()),
            }
        };
        let u = format!("{}/v3/{path}?api_key={}", self.fanart, urlencoding::encode(key));
        Ok(self.get(&u, None).await?.map(|v| fanart_art(&v, kind)).unwrap_or_default())
    }

    /// True when Fanart.tv accepts the key (a known show answers).
    pub async fn fanart_check(&self, key: &str) -> R<bool> {
        let u = format!("{}/v3/tv/81189?api_key={}", self.fanart, urlencoding::encode(key));
        match self.get(&u, None).await {
            Ok(Some(_)) => Ok(true),
            Ok(None) | Err(MetaError::BadKey) => Ok(false),
            Err(e) => Err(e),
        }
    }

    // ---------------- films: Wikidata + Wikipedia ----------------
    pub async fn wiki_movie(&self, title: &str, year: Option<i32>) -> R<Option<Meta>> {
        let url = format!(
            "{}/w/api.php?action=wbsearchentities&format=json&language=en&uselang=en&type=item&limit=12&search={}",
            self.wikidata,
            urlencoding::encode(title)
        );
        let Some(found) = self.get(&url, None).await? else { return Ok(None) };
        let ids: Vec<String> = found["search"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|r| r["description"].as_str().map(|d| d.to_lowercase().contains("film")).unwrap_or(false))
                    .filter_map(|r| r["id"].as_str().map(String::from))
                    .take(8)
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return Ok(None);
        }
        let url = format!(
            "{}/w/api.php?action=wbgetentities&format=json&props=claims|labels|descriptions|sitelinks&languages=en&sitefilter=enwiki&ids={}",
            self.wikidata,
            ids.join("|")
        );
        let Some(ents) = self.get(&url, None).await? else { return Ok(None) };
        let Some(ent) = pick_wikidata(&ents, &ids, year) else { return Ok(None) };
        let mut meta = wikidata_meta(&ent);

        // Names for genres, cast and directors.
        let wanted: Vec<String> = claim_ids(&ent, "P136")
            .into_iter()
            .take(4)
            .chain(claim_ids(&ent, "P57").into_iter().take(2))
            .chain(claim_ids(&ent, "P161").into_iter().take(14))
            .collect();
        if !wanted.is_empty() {
            let url = format!(
                "{}/w/api.php?action=wbgetentities&format=json&props=labels&languages=en&ids={}",
                self.wikidata,
                wanted.join("|")
            );
            if let Some(labels) = self.get(&url, None).await? {
                fill_wikidata_names(&mut meta, &ent, &labels);
            }
        }

        // Overview and poster from the English Wikipedia article.
        if let Some(page) = ent["sitelinks"]["enwiki"]["title"].as_str() {
            let url = format!("{}/api/rest_v1/page/summary/{}", self.wikipedia, urlencoding::encode(&page.replace(' ', "_")));
            if let Some(sum) = self.get(&url, None).await? {
                if let Some(x) = sum["extract"].as_str() {
                    meta.overview = Some(x.to_string());
                }
                meta.poster = sum["originalimage"]["source"]
                    .as_str()
                    .or(sum["thumbnail"]["source"].as_str())
                    .map(String::from);
            }
        }
        Ok(Some(meta))
    }
}

fn host_of(url: &str) -> &str {
    url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url)
}

impl Default for Client {
    fn default() -> Self {
        Client::new()
    }
}

// ---------------- pure parsing (unit tested) ----------------

fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ").trim().to_string()
}

fn year_of(date: &str) -> Option<i32> {
    date.trim_start_matches('+').get(0..4)?.parse().ok()
}

pub fn pick_tvmaze(found: &Value, name: &str, year: Option<i32>) -> Option<i64> {
    let list = found.as_array()?;
    let want = crate::parse::norm(name);
    let best = list.iter().find(|r| {
        let s = &r["show"];
        let same_name = crate::parse::norm(s["name"].as_str().unwrap_or("")) == want;
        let same_year = year.is_some() && s["premiered"].as_str().and_then(year_of) == year;
        same_name && (year.is_none() || same_year)
    });
    let best = best
        .or_else(|| {
            year.and_then(|y| list.iter().find(|r| r["show"]["premiered"].as_str().and_then(year_of) == Some(y)))
        })
        .or_else(|| list.first());
    best?["show"]["id"].as_i64()
}

/// TVmaze cast: the actor's own photo plus, where TVmaze has one, a picture of the character.
pub fn tvmaze_people(cast: &Value) -> Vec<Value> {
    cast.as_array()
        .map(|a| {
            a.iter()
                .take(20)
                .map(|c| {
                    json!({
                        "name": c["person"]["name"],
                        "role": c["character"]["name"],
                        "photo": c["person"]["image"]["medium"].as_str(),
                        "character_photo": c["character"]["image"]["medium"].as_str(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn tvmaze_meta(show: &Value, images: Option<&Value>) -> Meta {
    let img = |v: &Value| v["original"].as_str().or(v["medium"].as_str()).map(String::from);
    let backdrop = images.and_then(|a| a.as_array()).and_then(|a| {
        a.iter()
            .filter(|i| i["type"] == "background")
            .max_by_key(|i| i["main"].as_bool().unwrap_or(false))
            .and_then(|i| i["resolutions"]["original"]["url"].as_str().map(String::from))
    });
    let mut ids = Map::new();
    ids.insert("tvmaze".into(), show["id"].clone());
    if let Some(i) = show["externals"]["imdb"].as_str() {
        ids.insert("imdb".into(), json!(i));
    }
    if let Some(i) = show["externals"]["thetvdb"].as_i64() {
        ids.insert("tvdb".into(), json!(i));
    }
    let people = tvmaze_people(&show["_embedded"]["cast"]);
    let episodes = show["_embedded"]["episodes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    Some(EpisodeMeta {
                        season: e["season"].as_i64()? as i32,
                        episode: e["number"].as_i64()? as i32,
                        name: e["name"].as_str().map(String::from),
                        overview: e["summary"].as_str().map(strip_html).filter(|s| !s.is_empty()),
                        still: img(&e["image"]),
                        airdate: e["airdate"].as_str().filter(|s| !s.is_empty()).map(String::from),
                        runtime: e["runtime"].as_i64(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Meta {
        title: show["name"].as_str().map(String::from),
        year: show["premiered"].as_str().and_then(year_of),
        overview: show["summary"].as_str().map(strip_html),
        poster: img(&show["image"]),
        backdrop,
        genres: show["genres"].as_array().map(|g| g.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        rating: show["rating"]["average"].as_f64(),
        runtime: show["averageRuntime"].as_i64().or(show["runtime"].as_i64()),
        status: show["status"].as_str().map(String::from),
        people,
        ids,
        episodes,
        source: "tvmaze",
        ..Default::default()
    }
}

/// A poster and a backdrop, either may be missing.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Art {
    pub poster: Option<String>,
    pub backdrop: Option<String>,
}

pub fn tmdb_art(m: &Value) -> Art {
    let path = |v: &Value, size: &str| v.as_str().filter(|p| !p.is_empty()).map(|p| format!("{TMDB_IMG}{size}{p}"));
    Art { poster: path(&m["poster_path"], "w500"), backdrop: path(&m["backdrop_path"], "original") }
}

/// Fanart.tv lists images by likes; prefer English or textless ones.
pub fn fanart_art(v: &Value, kind: &str) -> Art {
    let pick = |field: &str| {
        let list = v[field].as_array()?;
        list.iter()
            .find(|i| matches!(i["lang"].as_str(), Some("en" | "" | "00")))
            .or(list.first())
            .and_then(|i| i["url"].as_str())
            .map(String::from)
    };
    let (poster, back) = if kind == "show" { ("tvposter", "showbackground") } else { ("movieposter", "moviebackground") };
    Art { poster: pick(poster), backdrop: pick(back) }
}

pub fn tmdb_meta(m: &Value) -> Meta {
    let path = |v: &Value, size: &str| v.as_str().map(|p| format!("{TMDB_IMG}{size}{p}"));
    let mut people: Vec<Value> = m["credits"]["crew"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|c| c["job"] == "Director")
                .take(2)
                .map(|c| json!({"name": c["name"], "role": "Director", "photo": path(&c["profile_path"], "w185")}))
                .collect()
        })
        .unwrap_or_default();
    if let Some(cast) = m["credits"]["cast"].as_array() {
        people.extend(cast.iter().take(18).map(|c| {
            json!({"name": c["name"], "role": c["character"], "photo": path(&c["profile_path"], "w185")})
        }));
    }
    let mut ids = Map::new();
    ids.insert("tmdb".into(), m["id"].clone());
    if let Some(i) = m["imdb_id"].as_str() {
        ids.insert("imdb".into(), json!(i));
    }
    Meta {
        title: m["title"].as_str().map(String::from),
        year: m["release_date"].as_str().and_then(year_of),
        overview: m["overview"].as_str().filter(|s| !s.is_empty()).map(String::from),
        tagline: m["tagline"].as_str().filter(|s| !s.is_empty()).map(String::from),
        poster: path(&m["poster_path"], "w500"),
        backdrop: path(&m["backdrop_path"], "original"),
        genres: m["genres"].as_array().map(|g| g.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect()).unwrap_or_default(),
        rating: m["vote_average"].as_f64().filter(|r| *r > 0.0),
        runtime: m["runtime"].as_i64().filter(|r| *r > 0),
        status: m["status"].as_str().map(String::from),
        people,
        ids,
        source: "tmdb",
        ..Default::default()
    }
}

fn claim_ids(ent: &Value, prop: &str) -> Vec<String> {
    ent["claims"][prop]
        .as_array()
        .map(|a| a.iter().filter_map(|c| c["mainsnak"]["datavalue"]["value"]["id"].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn claim_str(ent: &Value, prop: &str) -> Option<String> {
    ent["claims"][prop].get(0)?["mainsnak"]["datavalue"]["value"].as_str().map(String::from)
}

fn claim_years(ent: &Value) -> Vec<i32> {
    ent["claims"]["P577"]
        .as_array()
        .map(|a| a.iter().filter_map(|c| c["mainsnak"]["datavalue"]["value"]["time"].as_str().and_then(year_of)).collect())
        .unwrap_or_default()
}

/// Film-like "instance of" values: film, feature, animated, TV, documentary, short and 3D films.
const FILM_TYPES: &[&str] = &["Q11424", "Q24869", "Q202866", "Q506240", "Q93204", "Q24862", "Q229390", "Q20650540", "Q226730", "Q17517379"];

pub fn pick_wikidata(ents: &Value, order: &[String], year: Option<i32>) -> Option<Value> {
    let films: Vec<&Value> = order
        .iter()
        .filter_map(|id| ents["entities"].get(id))
        .filter(|e| claim_ids(e, "P31").iter().any(|t| FILM_TYPES.contains(&t.as_str())))
        .collect();
    let pick = match year {
        Some(y) => films
            .iter()
            .find(|e| claim_years(e).contains(&y))
            .or_else(|| films.iter().find(|e| claim_years(e).iter().any(|x| (x - y).abs() <= 1))),
        None => films.first(),
    };
    pick.map(|e| (*e).clone())
}

pub fn wikidata_meta(ent: &Value) -> Meta {
    let mut ids = Map::new();
    if let Some(id) = ent["id"].as_str() {
        ids.insert("wikidata".into(), json!(id));
    }
    if let Some(i) = claim_str(ent, "P345") {
        ids.insert("imdb".into(), json!(i));
    }
    if let Some(i) = claim_str(ent, "P4947") {
        ids.insert("tmdb".into(), json!(i));
    }
    let runtime = ent["claims"]["P2047"]
        .get(0)
        .and_then(|c| c["mainsnak"]["datavalue"]["value"]["amount"].as_str())
        .and_then(|a| a.trim_start_matches('+').parse::<f64>().ok())
        .map(|m| m.round() as i64);
    Meta {
        title: ent["labels"]["en"]["value"].as_str().map(String::from),
        year: claim_years(ent).into_iter().min(),
        overview: ent["descriptions"]["en"]["value"].as_str().map(|d| {
            let mut s = d.to_string();
            if let Some(f) = s.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            s
        }),
        runtime,
        ids,
        source: "wikidata",
        ..Default::default()
    }
}

pub fn fill_wikidata_names(meta: &mut Meta, ent: &Value, labels: &Value) {
    let name = |id: &str| labels["entities"][id]["labels"]["en"]["value"].as_str().map(String::from);
    meta.genres = claim_ids(ent, "P136")
        .iter()
        .take(4)
        .filter_map(|g| name(g))
        .map(|g| {
            let g = g.trim_end_matches(" film").trim_end_matches(" movie").to_string();
            let mut c = g.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => g,
            }
        })
        .collect();
    let mut people: Vec<Value> = claim_ids(ent, "P57")
        .iter()
        .take(2)
        .filter_map(|d| name(d))
        .map(|n| json!({"name": n, "role": "Director", "photo": null}))
        .collect();
    people.extend(
        claim_ids(ent, "P161").iter().take(14).filter_map(|d| name(d)).map(|n| json!({"name": n, "role": null, "photo": null})),
    );
    meta.people = people;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tvmaze_search_prefers_name_and_year() {
        let found = json!([
            {"score": 0.9, "show": {"id": 1, "name": "The Office", "premiered": "2001-07-09"}},
            {"score": 0.8, "show": {"id": 2, "name": "The Office", "premiered": "2005-03-24"}}
        ]);
        assert_eq!(pick_tvmaze(&found, "The Office", Some(2005)), Some(2));
        assert_eq!(pick_tvmaze(&found, "the office", None), Some(1));
        assert_eq!(pick_tvmaze(&json!([]), "x", None), None);
    }

    #[test]
    fn tvmaze_show_becomes_meta() {
        let show = json!({
            "id": 44933, "name": "Severance", "premiered": "2022-02-18", "status": "Running",
            "genres": ["Drama", "Science-Fiction"], "averageRuntime": 50,
            "rating": {"average": 8.4}, "summary": "<p><b>Severance</b> follows Mark &amp; team.</p>",
            "image": {"medium": "m.jpg", "original": "o.jpg"},
            "externals": {"imdb": "tt11280740", "thetvdb": 371980},
            "_embedded": {
                "episodes": [
                    {"season": 1, "number": 1, "name": "Good News About Hell", "airdate": "2022-02-18", "runtime": 57, "image": {"medium": "e.jpg", "original": "eo.jpg"}, "summary": "<p>Mark is promoted.</p>"},
                    {"season": 0, "number": null, "name": "Special"}
                ],
                "cast": [{"person": {"name": "Adam Scott", "image": {"medium": "a.jpg"}}, "character": {"name": "Mark Scout", "image": null}}]
            }
        });
        let images = json!([
            {"type": "poster", "main": true, "resolutions": {"original": {"url": "p.jpg"}}},
            {"type": "background", "main": false, "resolutions": {"original": {"url": "b1.jpg"}}},
            {"type": "background", "main": true, "resolutions": {"original": {"url": "b2.jpg"}}}
        ]);
        let m = tvmaze_meta(&show, Some(&images));
        assert_eq!(m.title.as_deref(), Some("Severance"));
        assert_eq!(m.year, Some(2022));
        assert_eq!(m.overview.as_deref(), Some("Severance follows Mark & team."));
        assert_eq!(m.poster.as_deref(), Some("o.jpg"));
        assert_eq!(m.backdrop.as_deref(), Some("b2.jpg"));
        assert_eq!(m.episodes.len(), 1);
        assert_eq!(m.episodes[0].overview.as_deref(), Some("Mark is promoted."));
        assert_eq!(m.people[0]["photo"], "a.jpg");
        assert!(m.people[0]["character_photo"].is_null());
        assert_eq!(m.ids["imdb"], "tt11280740");
    }

    #[test]
    fn tmdb_movie_becomes_meta() {
        let m = tmdb_meta(&json!({
            "id": 949, "title": "Heat", "release_date": "1995-12-15", "overview": "Obsessive master thief...",
            "tagline": "A Los Angeles crime saga", "poster_path": "/p.jpg", "backdrop_path": "/b.jpg",
            "genres": [{"name": "Crime"}, {"name": "Drama"}], "runtime": 170, "vote_average": 7.9, "imdb_id": "tt0113277",
            "credits": {"cast": [{"name": "Al Pacino", "character": "Vincent Hanna", "profile_path": "/al.jpg"}],
                        "crew": [{"name": "Michael Mann", "job": "Director", "profile_path": null}]}
        }));
        assert_eq!(m.poster.as_deref(), Some("https://image.tmdb.org/t/p/w500/p.jpg"));
        assert_eq!(m.people[0]["role"], "Director");
        assert_eq!(m.people[1]["photo"], "https://image.tmdb.org/t/p/w185/al.jpg");
        assert_eq!(m.genres, vec!["Crime", "Drama"]);
        assert_eq!(m.year, Some(1995));
    }

    #[test]
    fn art_comes_from_tmdb_and_fanart() {
        let t = tmdb_art(&json!({"poster_path": "/p.jpg", "backdrop_path": "/b.jpg"}));
        assert_eq!(t.backdrop.as_deref(), Some("https://image.tmdb.org/t/p/original/b.jpg"));
        assert_eq!(t.poster.as_deref(), Some("https://image.tmdb.org/t/p/w500/p.jpg"));
        let f = fanart_art(
            &json!({
                "tvposter": [{"url": "https://assets.fanart.tv/fanart/de.jpg", "lang": "de"}, {"url": "https://assets.fanart.tv/fanart/en.jpg", "lang": "en"}],
                "showbackground": [{"url": "https://assets.fanart.tv/fanart/bg.jpg", "lang": ""}]
            }),
            "show",
        );
        assert_eq!(f.poster.as_deref(), Some("https://assets.fanart.tv/fanart/en.jpg"));
        assert_eq!(f.backdrop.as_deref(), Some("https://assets.fanart.tv/fanart/bg.jpg"));
        assert_eq!(fanart_art(&json!({}), "movie"), Art::default());
    }

    #[test]
    fn wikidata_picks_the_film_from_the_right_year() {
        let claim = |p: &str, v: Value| json!({p: [{"mainsnak": {"datavalue": {"value": v}}}]});
        let mut a = json!({"id": "Q1", "labels": {"en": {"value": "Heat"}}, "claims": {}});
        a["claims"] = claim("P31", json!({"id": "Q11424"}));
        a["claims"]["P577"] = claim("P577", json!({"time": "+1986-01-01T00:00:00Z"}))["P577"].clone();
        let mut b = json!({"id": "Q2", "labels": {"en": {"value": "Heat"}}, "descriptions": {"en": {"value": "1995 film by Michael Mann"}}, "claims": {}});
        b["claims"] = claim("P31", json!({"id": "Q11424"}));
        b["claims"]["P577"] = claim("P577", json!({"time": "+1995-12-15T00:00:00Z"}))["P577"].clone();
        b["claims"]["P345"] = claim("P345", json!("tt0113277"))["P345"].clone();
        b["claims"]["P136"] = claim("P136", json!({"id": "Q3"}))["P136"].clone();
        b["claims"]["P2047"] = json!([{"mainsnak": {"datavalue": {"value": {"amount": "+170", "unit": "x"}}}}]);
        let mut song = json!({"id": "Q9", "claims": {}});
        song["claims"] = claim("P31", json!({"id": "Q7366"}));
        let ents = json!({"entities": {"Q1": a, "Q2": b, "Q9": song}});
        let order = vec!["Q9".to_string(), "Q1".to_string(), "Q2".to_string()];
        let e = pick_wikidata(&ents, &order, Some(1995)).unwrap();
        let mut m = wikidata_meta(&e);
        assert_eq!(m.ids["imdb"], "tt0113277");
        assert_eq!(m.runtime, Some(170));
        assert_eq!(m.overview.as_deref(), Some("1995 film by Michael Mann"));
        fill_wikidata_names(&mut m, &e, &json!({"entities": {"Q3": {"labels": {"en": {"value": "crime film"}}}}}));
        assert_eq!(m.genres, vec!["Crime"]);
        assert_eq!(pick_wikidata(&ents, &order, None).unwrap()["id"], "Q1");
        assert!(pick_wikidata(&ents, &order, Some(2020)).is_none());
    }

    #[tokio::test]
    async fn busy_sites_are_retried() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static HITS: AtomicUsize = AtomicUsize::new(0);
        let app = axum::Router::new().route(
            "/search/shows",
            axum::routing::get(|| async {
                if HITS.fetch_add(1, Ordering::SeqCst) == 0 {
                    (axum::http::StatusCode::TOO_MANY_REQUESTS, "slow down".to_string())
                } else {
                    (axum::http::StatusCode::OK, "[]".to_string())
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://{addr}");
        let c = Client::with_hosts(&base, &base, &base, &base, Duration::ZERO);
        assert!(c.show("Nothing", None).await.unwrap().is_none());
        assert_eq!(HITS.load(Ordering::SeqCst), 2);
    }
}
