//! Download sources the admin adds in Settings: Torznab/Newznab feeds and
//! Stremio-style add-ons. Flux ships with none. This module checks that a URL
//! answers like a source and keeps the list; searching them comes later.

use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::db::{self, Db};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Source {
    pub id: i64,
    pub name: String,
    /// feed (Torznab/Newznab) | addon (Stremio-style manifest)
    pub kind: String,
    /// The URL with keys and tokens hidden, safe to show in the browser.
    pub shown: String,
    pub enabled: bool,
    pub added_at: i64,
    pub checked_at: Option<i64>,
    pub problem: Option<String>,
}

/// What a test of a URL found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub kind: &'static str,
    pub name: String,
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("FluxMediaServer/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()
        .expect("http client")
}

/// Add-ons are named by their manifest; feeds by their caps document or host.
pub fn is_addon(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.ends_with("/manifest.json")
}

fn host(url: &str) -> String {
    reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| url.to_string())
}

/// Hide api keys and add-on config tokens, keep enough to recognise the source.
pub fn shown(url: &str) -> String {
    if let Some(id) = crate::indexers::builtin_id(url) {
        return crate::indexers::def(id).map(|d| d.mirrors[0].to_string()).unwrap_or_else(|| "Built in".into());
    }
    let Ok(u) = reqwest::Url::parse(url) else { return "(not a valid address)".into() };
    let base = format!("{}://{}{}", u.scheme(), u.host_str().unwrap_or(""), u.port().map(|p| format!(":{p}")).unwrap_or_default());
    if is_addon(url) {
        let segs: Vec<&str> = u.path_segments().map(|s| s.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
        // Segments before manifest.json are often a private config (debrid keys and so on).
        return if segs.len() > 1 { format!("{base}/…/manifest.json") } else { format!("{base}/manifest.json") };
    }
    let mut out = format!("{base}{}", u.path());
    let q: Vec<String> = u
        .query_pairs()
        .map(|(k, v)| {
            let secret = matches!(k.to_ascii_lowercase().as_str(), "apikey" | "api_key" | "key" | "token" | "passkey");
            if secret { format!("{k}=••••") } else { format!("{k}={v}") }
        })
        .collect();
    if !q.is_empty() {
        out.push('?');
        out.push_str(&q.join("&"));
    }
    out
}

/// The caps request for a Torznab/Newznab feed: same address and key, t=caps.
pub fn caps_url(url: &str) -> Option<String> {
    let mut u = reqwest::Url::parse(url).ok()?;
    let keep: Vec<(String, String)> = u.query_pairs().filter(|(k, _)| k != "t").map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    u.query_pairs_mut().clear().extend_pairs(keep).append_pair("t", "caps");
    Some(u.to_string())
}

/// Reads an add-on manifest. Add-ons that can't give streams aren't sources.
pub fn read_manifest(v: &Value) -> Result<String, String> {
    let name = v.get("name").and_then(Value::as_str).ok_or("That address didn't return an add-on manifest.")?;
    let streams = v
        .get("resources")
        .and_then(Value::as_array)
        .map(|r| r.iter().any(|x| x.as_str() == Some("stream") || x.get("name").and_then(Value::as_str) == Some("stream")))
        .unwrap_or(false);
    if !streams {
        return Err(format!("{name} is an add-on, but it doesn't offer streams or releases, so Flux can't download with it."));
    }
    Ok(name.to_string())
}

/// Reads a Torznab/Newznab caps document.
pub fn read_caps(body: &str, url: &str) -> Result<String, String> {
    if let Some(c) = Regex::new(r#"<error[^>]*description="([^"]*)""#).unwrap().captures(body) {
        return Err(format!("The feed said: {}", &c[1]));
    }
    if !body.contains("<caps") {
        return Err("That address answered, but not like a Torznab or Newznab feed. Copy the feed URL (with its API key) from your indexer manager.".into());
    }
    let title = Regex::new(r#"<server[^>]*\btitle="([^"]+)""#).unwrap().captures(body).map(|c| c[1].to_string());
    Ok(title.unwrap_or_else(|| host(url)))
}

/// Fetches the URL and says what kind of source it is.
pub async fn test(http: &reqwest::Client, url: &str) -> Result<Found, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "That isn't a full web address. It should start with http:// or https://.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Sources use http:// or https:// addresses.".into());
    }
    let (kind, fetch) = if is_addon(url) { ("addon", url.to_string()) } else { ("feed", caps_url(url).unwrap_or_default()) };
    let res = http.get(&fetch).send().await.map_err(|e| {
        if e.is_timeout() { format!("{} didn't answer within 15 seconds.", host(url)) } else { format!("Couldn't reach {}.", host(url)) }
    })?;
    let code = res.status();
    if code == reqwest::StatusCode::UNAUTHORIZED || code == reqwest::StatusCode::FORBIDDEN {
        return Err(format!("{} refused the request ({}). Check the API key in the address.", host(url), code.as_u16()));
    }
    if !code.is_success() {
        return Err(format!("{} answered with an error ({}).", host(url), code.as_u16()));
    }
    let body = res.text().await.map_err(|_| "The answer couldn't be read.".to_string())?;
    let name = if kind == "addon" {
        let v: Value = serde_json::from_str(&body).map_err(|_| "That address didn't return an add-on manifest.".to_string())?;
        read_manifest(&v)?
    } else {
        read_caps(&body, url)?
    };
    Ok(Found { kind, name })
}

impl Db {
    pub fn sources(&self) -> Vec<Source> {
        let c = self.conn();
        let mut st = c
            .prepare("SELECT id, name, kind, url, enabled, added_at, checked_at, problem FROM sources ORDER BY id")
            .unwrap();
        st.query_map([], |r| {
            let url: String = r.get(3)?;
            Ok(Source {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                shown: shown(&url),
                enabled: r.get::<_, i64>(4)? != 0,
                added_at: r.get(5)?,
                checked_at: r.get(6)?,
                problem: r.get(7)?,
            })
        })
        .unwrap()
        .flatten()
        .collect()
    }

    /// (url, id, enabled) of every source, for searching and the catalog.
    pub fn source_rows(&self) -> Vec<(String, i64, bool, String, String)> {
        let c = self.conn();
        let mut st = c.prepare("SELECT url, id, enabled, name, kind FROM sources ORDER BY id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?, r.get(4)?)))
            .unwrap()
            .flatten()
            .collect()
    }

    pub fn source_url(&self, id: i64) -> Option<String> {
        self.conn().query_row("SELECT url FROM sources WHERE id = ?1", [id], |r| r.get(0)).ok()
    }

    pub fn add_source(&self, name: &str, kind: &str, url: &str) -> rusqlite::Result<i64> {
        let c = self.conn();
        c.execute(
            "INSERT INTO sources (name, kind, url, enabled, added_at, checked_at) VALUES (?1, ?2, ?3, 1, ?4, ?4)",
            rusqlite::params![name, kind, url, db::now()],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn source_checked(&self, id: i64, problem: Option<&str>) {
        let _ = self.conn().execute(
            "UPDATE sources SET checked_at = ?2, problem = ?3 WHERE id = ?1",
            rusqlite::params![id, db::now(), problem],
        );
    }

    pub fn set_source_enabled(&self, id: i64, on: bool) -> bool {
        self.conn().execute("UPDATE sources SET enabled = ?2 WHERE id = ?1", rusqlite::params![id, on as i64]).unwrap_or(0) > 0
    }

    pub fn remove_source(&self, id: i64) -> bool {
        self.conn().execute("DELETE FROM sources WHERE id = ?1", [id]).unwrap_or(0) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_keys() {
        assert_eq!(
            shown("http://192.168.1.5:9696/1/api?apikey=abc123&t=search"),
            "http://192.168.1.5:9696/1/api?apikey=••••&t=search"
        );
        assert_eq!(shown("https://addon.example/sometoken|debrid=xyz/manifest.json"), "https://addon.example/…/manifest.json");
        assert_eq!(shown("https://addon.example/manifest.json"), "https://addon.example/manifest.json");
    }

    #[test]
    fn builds_caps_url() {
        assert_eq!(
            caps_url("http://h:9696/1/api?apikey=k&t=search").unwrap(),
            "http://h:9696/1/api?apikey=k&t=caps"
        );
    }

    #[test]
    fn reads_answers() {
        assert_eq!(read_caps(r#"<?xml version="1.0"?><caps><server title="Prowlarr" /></caps>"#, "http://h/api").unwrap(), "Prowlarr");
        assert_eq!(read_caps("<caps></caps>", "http://h:1/api").unwrap(), "h");
        assert!(read_caps(r#"<error code="100" description="Invalid API Key"/>"#, "http://h/api").unwrap_err().contains("Invalid API Key"));
        assert!(read_caps("<html>hi</html>", "http://h/api").is_err());
        let ok = serde_json::json!({"name": "Example", "resources": ["stream"]});
        assert_eq!(read_manifest(&ok).unwrap(), "Example");
        let obj = serde_json::json!({"name": "Ex", "resources": [{"name": "stream"}]});
        assert!(read_manifest(&obj).is_ok());
        let meta = serde_json::json!({"name": "Catalog", "resources": ["catalog", "meta"]});
        assert!(read_manifest(&meta).unwrap_err().contains("doesn't offer streams"));
    }

    #[test]
    fn keeps_a_list() {
        let db = Db::memory();
        let id = db.add_source("Prowlarr", "feed", "http://h/api?apikey=s").unwrap();
        assert_eq!(db.sources()[0].shown, "http://h/api?apikey=••••");
        assert!(db.set_source_enabled(id, false));
        assert!(!db.sources()[0].enabled);
        db.source_checked(id, Some("down"));
        assert_eq!(db.sources()[0].problem.as_deref(), Some("down"));
        assert!(db.remove_source(id));
        assert!(db.sources().is_empty());
    }
}
