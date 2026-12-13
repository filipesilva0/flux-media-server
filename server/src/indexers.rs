//! Prowlarr-style search. Flux knows how to read a few public indexers (all off
//! until the admin turns them on) and also searches the Torznab/Newznab feeds
//! and Stremio-style add-ons the admin added. Results are only listed here;
//! downloading them comes with the download engine.

use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::parse;

/// How a built-in indexer answers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    /// The Pirate Bay's JSON API (apibay).
    ApiBay,
    /// Nyaa's RSS search.
    NyaaRss,
    /// SubsPlease's schedule API.
    SubsPlease,
    /// YTS JSON API (films only).
    Yts,
    /// EZTV JSON API (shows, by IMDb id only).
    Eztv,
}

pub struct Def {
    pub id: &'static str,
    pub name: &'static str,
    /// What it is good for, shown on its card.
    pub good_for: &'static str,
    pub about: &'static str,
    pub format: Format,
    /// Tried in order until one answers.
    pub mirrors: &'static [&'static str],
}

pub const CATALOG: &[Def] = &[
    Def {
        id: "nyaa",
        name: "Nyaa",
        good_for: "Anime",
        about: "The biggest public anime tracker: fansubs, raws and batches.",
        format: Format::NyaaRss,
        mirrors: &["https://nyaa.si", "https://nyaa.land", "https://nyaa.iss.ink"],
    },
    Def {
        id: "subsplease",
        name: "SubsPlease",
        good_for: "Anime",
        about: "New anime episodes with English subtitles, hours after they air in Japan.",
        format: Format::SubsPlease,
        mirrors: &["https://subsplease.org", "https://subsplease.mrunblock.bond", "https://subsplease.nocensor.click"],
    },
    Def {
        id: "thepiratebay",
        name: "The Pirate Bay",
        good_for: "Films and TV",
        about: "The oldest general public tracker. Huge, but check names carefully.",
        format: Format::ApiBay,
        mirrors: &["https://apibay.org"],
    },
    Def {
        id: "yts",
        name: "YTS",
        good_for: "Films",
        about: "Small, good quality film encodes in 720p, 1080p and 4K.",
        format: Format::Yts,
        mirrors: &["https://movies-api.accel.li", "https://yts.mx"],
    },
    Def {
        id: "eztv",
        name: "EZTV",
        good_for: "TV",
        about: "TV episodes, found by the show's IMDb id.",
        format: Format::Eztv,
        mirrors: &["https://eztvx.to", "https://eztv.wf", "https://eztv.yt"],
    },
];

pub fn def(id: &str) -> Option<&'static Def> {
    CATALOG.iter().find(|d| d.id == id)
}

/// The address stored for a built-in indexer in the sources table.
pub fn builtin_url(id: &str) -> String {
    format!("builtin:{id}")
}

pub fn builtin_id(url: &str) -> Option<&str> {
    url.strip_prefix("builtin:")
}

/// One release an indexer offered.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Hit {
    pub title: String,
    pub source: String,
    pub size: i64,
    pub seeders: i64,
    pub leechers: i64,
    /// torrent | usenet | stream
    pub kind: &'static str,
    pub magnet: Option<String>,
    /// A .torrent / .nzb / stream address when there's no magnet.
    pub link: Option<String>,
    pub resolution: Option<&'static str>,
    /// Unix time it was posted, when the indexer says.
    pub added: Option<i64>,
}

/// What to look for.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub text: String,
    /// tt1234567
    pub imdb: Option<String>,
    /// movie | show
    pub kind: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

const TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://open.stealth.si:80/announce",
];

pub fn magnet(hash: &str, name: &str) -> String {
    let mut m = format!("magnet:?xt=urn:btih:{}&dn={}", hash.to_ascii_lowercase(), urlencoding::encode(name));
    for t in TRACKERS {
        m.push_str("&tr=");
        m.push_str(&urlencoding::encode(t));
    }
    m
}

fn hit(title: &str, source: &str) -> Hit {
    Hit { title: title.to_string(), source: source.to_string(), kind: "torrent", resolution: parse::resolution(title), ..Default::default() }
}

fn num(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0)
}

// ---------------- readers (pure, tested with saved answers) ----------------

pub fn read_apibay(v: &Value, source: &str) -> Vec<Hit> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|i| i["id"] != "0" && i["info_hash"].as_str().map(|h| !h.trim_matches('0').is_empty()).unwrap_or(false))
                .map(|i| {
                    let name = i["name"].as_str().unwrap_or("");
                    let mut h = hit(name, source);
                    h.size = num(&i["size"]);
                    h.seeders = num(&i["seeders"]);
                    h.leechers = num(&i["leechers"]);
                    h.added = Some(num(&i["added"])).filter(|t| *t > 0);
                    h.magnet = i["info_hash"].as_str().map(|x| magnet(x, name));
                    h
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tag<'a>(item: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let s = item.find(&open)?;
    let after = &item[s + open.len()..];
    let gt = after.find('>')?;
    if after[..gt].ends_with('/') {
        return None;
    }
    let body = &after[gt + 1..];
    let end = body.find(&format!("</{name}>"))?;
    let v = body[..end].trim();
    Some(v.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(v))
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&apos;", "'").replace("&amp;", "&")
}

fn items(xml: &str) -> Vec<&str> {
    xml.split("<item>").skip(1).map(|i| i.split("</item>").next().unwrap_or(i)).collect()
}

/// "1.4 GiB", "700 MB" or "2.1GB" style sizes.
fn size_text(s: &str) -> i64 {
    let re = Regex::new(r"(?i)([\d.]+)\s*([KMGT]?)i?B").unwrap();
    let Some(c) = re.captures(s) else { return 0 };
    let n: f64 = c[1].parse().unwrap_or(0.0);
    let p = match c[2].to_ascii_uppercase().as_str() {
        "K" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        _ => 0,
    };
    (n * 1024f64.powi(p)) as i64
}

fn rss_date(s: &str) -> Option<i64> {
    // "Sat, 13 Dec 2026 10:00:00 -0000": enough for "how old" labels.
    let re = Regex::new(r"(\d{1,2}) (\w{3}) (\d{4}) (\d{2}):(\d{2}):(\d{2})").unwrap();
    let c = re.captures(s)?;
    let month = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|m| *m == &c[2])? as i64 + 1;
    let (y, d): (i64, i64) = (c[3].parse().ok()?, c[1].parse().ok()?);
    // Days from civil (Howard Hinnant).
    let (yy, mm) = if month <= 2 { (y - 1, month + 9) } else { (y, month - 3) };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * mm + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + c[4].parse::<i64>().ok()? * 3600 + c[5].parse::<i64>().ok()? * 60 + c[6].parse::<i64>().ok()?)
}

pub fn read_nyaa(xml: &str, source: &str) -> Vec<Hit> {
    items(xml)
        .into_iter()
        .filter_map(|i| {
            let title = unescape(tag(i, "title")?);
            let hash = tag(i, "nyaa:infoHash")?;
            let mut h = hit(&title, source);
            h.seeders = tag(i, "nyaa:seeders").and_then(|x| x.parse().ok()).unwrap_or(0);
            h.leechers = tag(i, "nyaa:leechers").and_then(|x| x.parse().ok()).unwrap_or(0);
            h.size = tag(i, "nyaa:size").map(size_text).unwrap_or(0);
            h.added = tag(i, "pubDate").and_then(rss_date);
            h.magnet = Some(magnet(hash, &title));
            Some(h)
        })
        .collect()
}

pub fn read_subsplease(v: &Value, source: &str) -> Vec<Hit> {
    let Some(map) = v.as_object() else { return vec![] };
    let mut out = vec![];
    for e in map.values() {
        let show = e["show"].as_str().unwrap_or("");
        let ep = e["episode"].as_str().unwrap_or("");
        for d in e["downloads"].as_array().into_iter().flatten() {
            let res = d["res"].as_str().unwrap_or("");
            let title = format!("[SubsPlease] {show} - {ep} ({res}p)");
            let mut h = hit(&title, source);
            h.magnet = d["magnet"].as_str().map(String::from);
            if h.magnet.is_some() {
                out.push(h);
            }
        }
    }
    out
}

pub fn read_yts(v: &Value, source: &str) -> Vec<Hit> {
    let mut out = vec![];
    for m in v["data"]["movies"].as_array().into_iter().flatten() {
        let name = format!("{} ({})", m["title"].as_str().unwrap_or(""), num(&m["year"]));
        for t in m["torrents"].as_array().into_iter().flatten() {
            let title = format!(
                "{name} {} {} {} YTS",
                t["quality"].as_str().unwrap_or(""),
                t["type"].as_str().unwrap_or(""),
                t["video_codec"].as_str().unwrap_or("")
            )
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
            let mut h = hit(&title, source);
            h.size = num(&t["size_bytes"]);
            h.seeders = num(&t["seeds"]);
            h.leechers = num(&t["peers"]);
            h.added = Some(num(&t["date_uploaded_unix"])).filter(|x| *x > 0);
            h.magnet = t["hash"].as_str().map(|x| magnet(x, &title));
            out.push(h);
        }
    }
    out
}

pub fn read_eztv(v: &Value, source: &str) -> Vec<Hit> {
    v["torrents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let title = t["title"].as_str().or(t["filename"].as_str()).unwrap_or("");
            let mut h = hit(title, source);
            h.size = num(&t["size_bytes"]);
            h.seeders = num(&t["seeds"]);
            h.leechers = num(&t["peers"]);
            h.added = Some(num(&t["date_released_unix"])).filter(|x| *x > 0);
            h.magnet = t["magnet_url"].as_str().map(String::from).or_else(|| t["hash"].as_str().map(|x| magnet(x, title)));
            h
        })
        .collect()
}

/// Torznab (torrents) and Newznab (usenet) search answers.
pub fn read_torznab(xml: &str, source: &str) -> Vec<Hit> {
    let attr_re = Regex::new(r#"<(?:torznab|newznab):attr\s+name="([^"]+)"\s+value="([^"]*)""#).unwrap();
    let encl_re = Regex::new(r#"<enclosure[^>]*url="([^"]+)"[^>]*>"#).unwrap();
    items(xml)
        .into_iter()
        .filter_map(|i| {
            let title = unescape(tag(i, "title")?);
            let mut h = hit(&title, source);
            let usenet = i.contains("newznab:attr") || i.contains("application/x-nzb");
            h.kind = if usenet { "usenet" } else { "torrent" };
            let mut peers = None;
            for c in attr_re.captures_iter(i) {
                let v = unescape(&c[2]);
                match &c[1] {
                    "seeders" => h.seeders = v.parse().unwrap_or(0),
                    "peers" => peers = v.parse::<i64>().ok(),
                    "size" => h.size = v.parse().unwrap_or(0),
                    "magneturl" => h.magnet = Some(v),
                    "infohash" if h.magnet.is_none() => h.magnet = Some(magnet(&v, &title)),
                    _ => {}
                }
            }
            if let Some(p) = peers {
                h.leechers = (p - h.seeders).max(0);
            }
            if h.size == 0 {
                h.size = tag(i, "size").and_then(|x| x.parse().ok()).unwrap_or(0);
            }
            let link = encl_re.captures(i).map(|c| unescape(&c[1])).or_else(|| tag(i, "link").map(unescape));
            match link {
                Some(l) if l.starts_with("magnet:") => h.magnet = h.magnet.or(Some(l)),
                Some(l) => h.link = Some(l),
                None => {}
            }
            h.added = tag(i, "pubDate").and_then(rss_date);
            Some(h)
        })
        .collect()
}

/// Stremio-style add-on streams. Seeds and size are read from the stream's text
/// when the add-on writes them there (most torrent add-ons do).
pub fn read_streams(v: &Value, source: &str) -> Vec<Hit> {
    let seeds = Regex::new(r"👤\s*(\d+)").unwrap();
    let size = Regex::new(r"💾\s*([\d.]+\s*[KMGT]i?B)").unwrap();
    v["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let text = s["title"].as_str().or(s["description"].as_str()).unwrap_or("");
            let first = text.lines().next().unwrap_or("").trim();
            let title = if first.is_empty() { s["name"].as_str().unwrap_or("Stream").to_string() } else { first.to_string() };
            let mut h = hit(&title, &format!("{source} · {}", s["name"].as_str().unwrap_or("").replace('\n', " ")));
            h.source = h.source.trim_end_matches(" · ").to_string();
            h.resolution = parse::resolution(&format!("{title} {}", s["name"].as_str().unwrap_or("")));
            h.seeders = seeds.captures(text).and_then(|c| c[1].parse().ok()).unwrap_or(0);
            h.size = size.captures(text).map(|c| size_text(&c[1])).unwrap_or(0);
            if let Some(hash) = s["infoHash"].as_str() {
                h.magnet = Some(magnet(hash, &title));
            } else {
                h.kind = "stream";
                h.link = Some(s["url"].as_str()?.to_string());
            }
            Some(h)
        })
        .collect()
}

// ---------------- fetching ----------------

fn search_words(q: &Query) -> String {
    let mut t = q.text.trim().to_string();
    if let (Some(s), Some(e)) = (q.season, q.episode) {
        t.push_str(&format!(" S{s:02}E{e:02}"));
    } else if let Some(s) = q.season {
        t.push_str(&format!(" S{s:02}"));
    }
    t
}

/// The request for one built-in indexer on one mirror, or None if this
/// indexer can't answer this kind of query.
fn builtin_request(d: &Def, base: &str, q: &Query) -> Option<String> {
    let words = urlencoding::encode(&search_words(q)).into_owned();
    match d.format {
        Format::ApiBay => {
            let cat = match q.kind.as_deref() {
                Some("movie") => "200",
                Some("show") => "200",
                _ => "0",
            };
            Some(format!("{base}/q.php?q={words}&cat={cat}"))
        }
        Format::NyaaRss => Some(format!("{base}/?page=rss&q={words}&c=1_0&f=0")),
        Format::SubsPlease => Some(format!("{base}/api/?f=search&tz=UTC&s={}", urlencoding::encode(q.text.trim()))),
        Format::Yts => {
            if q.kind.as_deref() == Some("show") {
                return None;
            }
            let term = q.imdb.clone().unwrap_or_else(|| q.text.trim().to_string());
            Some(format!("{base}/api/v2/list_movies.json?limit=50&query_term={}", urlencoding::encode(&term)))
        }
        Format::Eztv => {
            if q.kind.as_deref() == Some("movie") {
                return None;
            }
            let id = q.imdb.as_deref()?.trim_start_matches("tt");
            Some(format!("{base}/api/get-torrents?limit=100&imdb_id={id}"))
        }
    }
}

fn read_builtin(d: &Def, body: &str) -> Result<Vec<Hit>, String> {
    let json = || serde_json::from_str::<Value>(body).map_err(|_| "answered with something Flux couldn't read".to_string());
    Ok(match d.format {
        Format::ApiBay => read_apibay(&json()?, d.name),
        Format::NyaaRss => {
            if !body.contains("<rss") {
                return Err("answered with something Flux couldn't read".into());
            }
            read_nyaa(body, d.name)
        }
        Format::SubsPlease => read_subsplease(&json()?, d.name),
        Format::Yts => read_yts(&json()?, d.name),
        Format::Eztv => read_eztv(&json()?, d.name),
    })
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let res = http.get(url).timeout(Duration::from_secs(12)).send().await.map_err(|e| {
        if e.is_timeout() { format!("{host} didn't answer in time") } else { format!("couldn't reach {host}") }
    })?;
    if !res.status().is_success() {
        return Err(format!("{host} answered {}", res.status().as_u16()));
    }
    res.text().await.map_err(|_| format!("{host} sent an answer that couldn't be read"))
}

/// Search one built-in indexer, trying its mirrors in order.
pub async fn search_builtin(http: &reqwest::Client, d: &Def, q: &Query) -> Result<Vec<Hit>, String> {
    let mut last = String::from("no mirror answered");
    for base in d.mirrors {
        let Some(url) = builtin_request(d, base, q) else { return Ok(vec![]) };
        match fetch(http, &url).await {
            Ok(body) => match read_builtin(d, &body) {
                Ok(hits) => return Ok(hits),
                Err(e) => last = format!("{} {e}", base.trim_start_matches("https://")),
            },
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Torznab/Newznab: the same address and key, with t=search (or tvsearch/movie).
pub fn feed_search_url(url: &str, q: &Query) -> Option<String> {
    let mut u = reqwest::Url::parse(url).ok()?;
    let keep: Vec<(String, String)> =
        u.query_pairs().filter(|(k, _)| !matches!(k.as_ref(), "t" | "q" | "imdbid" | "season" | "ep")).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    let mut qp = u.query_pairs_mut();
    qp.clear().extend_pairs(keep);
    match (q.kind.as_deref(), q.season) {
        (Some("show"), Some(s)) => {
            qp.append_pair("t", "tvsearch").append_pair("q", q.text.trim()).append_pair("season", &s.to_string());
            if let Some(e) = q.episode {
                qp.append_pair("ep", &e.to_string());
            }
        }
        _ => {
            qp.append_pair("t", "search").append_pair("q", &search_words(q));
        }
    }
    drop(qp);
    Some(u.to_string())
}

pub async fn search_feed(http: &reqwest::Client, name: &str, url: &str, q: &Query) -> Result<Vec<Hit>, String> {
    let u = feed_search_url(url, q).ok_or("its address isn't valid")?;
    let body = fetch(http, &u).await?;
    if let Some(c) = Regex::new(r#"<error[^>]*description="([^"]*)""#).unwrap().captures(&body) {
        return Err(format!("it said: {}", &c[1]));
    }
    Ok(read_torznab(&body, name))
}

/// Add-ons answer by IMDb id: /stream/movie/tt…json or /stream/series/tt…:S:E.json.
pub fn addon_stream_url(manifest: &str, q: &Query) -> Option<String> {
    let base = manifest.split(['?', '#']).next()?.strip_suffix("/manifest.json")?;
    let imdb = q.imdb.as_deref()?;
    Some(if q.kind.as_deref() == Some("show") {
        format!("{base}/stream/series/{imdb}:{}:{}.json", q.season.unwrap_or(1), q.episode.unwrap_or(1))
    } else {
        format!("{base}/stream/movie/{imdb}.json")
    })
}

pub async fn search_addon(http: &reqwest::Client, name: &str, url: &str, q: &Query) -> Result<Vec<Hit>, String> {
    let Some(u) = addon_stream_url(url, q) else { return Ok(vec![]) };
    let body = fetch(http, &u).await?;
    let v: Value = serde_json::from_str(&body).map_err(|_| "it answered with something Flux couldn't read".to_string())?;
    Ok(read_streams(&v, name))
}

/// The catalog with which ones are turned on (source id when added).
pub fn catalog(added: &[(String, i64, bool)]) -> Value {
    json!(CATALOG
        .iter()
        .map(|d| {
            let row = added.iter().find(|(u, _, _)| builtin_id(u) == Some(d.id));
            json!({
                "id": d.id, "name": d.name, "good_for": d.good_for, "about": d.about,
                "site": d.mirrors[0].trim_start_matches("https://"),
                "needs_imdb": d.format == Format::Eztv,
                "source_id": row.map(|r| r.1), "enabled": row.map(|r| r.2).unwrap_or(false),
            })
        })
        .collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_pirate_bay() {
        let v = json!([
            {"id": "1", "name": "Heat.1995.1080p.BluRay.x264", "info_hash": "ABCDEF0123456789ABCDEF0123456789ABCDEF01", "leechers": "3", "seeders": "120", "size": "2147483648", "added": "1700000000"},
            {"id": "0", "name": "No results returned", "info_hash": "0000000000000000000000000000000000000000", "leechers": "0", "seeders": "0", "size": "0"}
        ]);
        let h = read_apibay(&v, "The Pirate Bay");
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].seeders, 120);
        assert_eq!(h[0].size, 2147483648);
        assert_eq!(h[0].resolution, Some("1080p"));
        assert!(h[0].magnet.as_ref().unwrap().starts_with("magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01&dn=Heat.1995"));
    }

    #[test]
    fn reads_nyaa() {
        let xml = r#"<?xml version="1.0"?><rss xmlns:nyaa="https://nyaa.si/xmlns/nyaa" version="2.0"><channel>
<item><title>[SubsPlease] Frieren - 01 (1080p) [ABCD].mkv</title><link>https://nyaa.si/download/1.torrent</link>
<pubDate>Fri, 29 Sep 2023 16:31:02 -0000</pubDate><nyaa:seeders>532</nyaa:seeders><nyaa:leechers>4</nyaa:leechers>
<nyaa:infoHash>0123456789abcdef0123456789abcdef01234567</nyaa:infoHash><nyaa:size>1.4 GiB</nyaa:size></item></channel></rss>"#;
        let h = read_nyaa(xml, "Nyaa");
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].seeders, 532);
        assert_eq!(h[0].size, (1.4 * 1024f64.powi(3)) as i64);
        assert_eq!(h[0].added, Some(1696005062));
        assert_eq!(h[0].resolution, Some("1080p"));
    }

    #[test]
    fn reads_subsplease() {
        let v = json!({"Frieren - 01": {"show": "Frieren", "episode": "01", "downloads": [
            {"res": "720", "magnet": "magnet:?xt=urn:btih:aa"}, {"res": "1080", "magnet": "magnet:?xt=urn:btih:bb"}]}});
        let h = read_subsplease(&v, "SubsPlease");
        assert_eq!(h.len(), 2);
        assert_eq!(h[1].title, "[SubsPlease] Frieren - 01 (1080p)");
        assert_eq!(read_subsplease(&json!([]), "SubsPlease").len(), 0);
    }

    #[test]
    fn reads_yts_and_eztv() {
        let v = json!({"data": {"movies": [{"title": "Heat", "year": 1995, "torrents": [
            {"hash": "AA", "quality": "2160p", "type": "bluray", "video_codec": "x265", "size_bytes": 5000, "seeds": 50, "peers": 2}]}]}});
        let h = read_yts(&v, "YTS");
        assert_eq!(h[0].title, "Heat (1995) 2160p bluray x265 YTS");
        assert_eq!(h[0].resolution, Some("4K"));
        let v = json!({"torrents": [{"title": "Severance S01E01 1080p WEB", "magnet_url": "magnet:?xt=urn:btih:cc", "seeds": 9, "peers": 1, "size_bytes": "900"}]});
        let h = read_eztv(&v, "EZTV");
        assert_eq!(h[0].size, 900);
        assert_eq!(h[0].magnet.as_deref(), Some("magnet:?xt=urn:btih:cc"));
    }

    #[test]
    fn reads_torznab_and_newznab() {
        let xml = r#"<rss><channel><item><title>Heat 1995 2160p</title><size>100</size>
<enclosure url="http://prowlarr/dl/1?apikey=k&amp;file=x" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="40"/><torznab:attr name="peers" value="45"/><torznab:attr name="infohash" value="DD"/></item>
<item><title>Heat.1995.NZB</title><enclosure url="http://nzb/get/2" type="application/x-nzb"/><newznab:attr name="size" value="7"/></item></channel></rss>"#;
        let h = read_torznab(xml, "Prowlarr");
        assert_eq!(h[0].seeders, 40);
        assert_eq!(h[0].leechers, 5);
        assert_eq!(h[0].link.as_deref(), Some("http://prowlarr/dl/1?apikey=k&file=x"));
        assert!(h[0].magnet.is_some());
        assert_eq!(h[1].kind, "usenet");
        assert_eq!(h[1].size, 7);
    }

    #[test]
    fn reads_addon_streams() {
        let v = json!({"streams": [
            {"name": "Torrentio\n1080p", "title": "Heat.1995.1080p.BluRay\n👤 87 💾 2.1 GB ⚙️ ThePirateBay", "infoHash": "ee", "fileIdx": 0},
            {"name": "Direct", "title": "Heat", "url": "https://cdn/heat.mp4"},
            {"name": "Nothing"}
        ]});
        let h = read_streams(&v, "Torrentio");
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].seeders, 87);
        assert_eq!(h[0].size, (2.1 * 1024f64.powi(3)) as i64);
        assert_eq!(h[0].resolution, Some("1080p"));
        assert_eq!(h[1].kind, "stream");
    }

    #[test]
    fn builds_requests() {
        let q = Query { text: "Severance".into(), imdb: Some("tt11280740".into()), kind: Some("show".into()), season: Some(1), episode: Some(2) };
        let eztv = def("eztv").unwrap();
        assert_eq!(builtin_request(eztv, "https://e", &q).unwrap(), "https://e/api/get-torrents?limit=100&imdb_id=11280740");
        assert!(builtin_request(def("yts").unwrap(), "https://y", &q).is_none());
        assert_eq!(builtin_request(def("thepiratebay").unwrap(), "https://a", &q).unwrap(), "https://a/q.php?q=Severance%20S01E02&cat=200");
        assert_eq!(
            feed_search_url("http://h/api?apikey=k&t=caps", &q).unwrap(),
            "http://h/api?apikey=k&t=tvsearch&q=Severance&season=1&ep=2"
        );
        assert_eq!(addon_stream_url("https://a.io/cfg/manifest.json", &q).unwrap(), "https://a.io/cfg/stream/series/tt11280740:1:2.json");
    }
}
