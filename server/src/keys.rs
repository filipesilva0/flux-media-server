//! The person's own API keys for optional services. Flux never ships a key and
//! never pays for one: each service is free (or the person's own account), and
//! the web UI shows a short how-to card for each.

use std::time::Duration;

use serde_json::{json, Value};

use crate::db::Db;
use crate::meta::{Client, MetaError};

/// One optional service.
pub struct Spec {
    pub name: &'static str,
    pub label: &'static str,
    /// Where the key is stored in settings.
    pub setting: &'static str,
    /// Flux uses it today (the others are saved for features that come later).
    pub in_use: bool,
    pub min_len: usize,
}

pub const KEYS: &[Spec] = &[
    Spec { name: "tmdb", label: "TMDB", setting: "tmdb_key", in_use: true, min_len: 20 },
    Spec { name: "fanart", label: "Fanart.tv", setting: "key_fanart", in_use: true, min_len: 16 },
    Spec { name: "opensubtitles", label: "OpenSubtitles", setting: "key_opensubtitles", in_use: false, min_len: 16 },
    Spec { name: "trakt", label: "Trakt", setting: "key_trakt", in_use: false, min_len: 32 },
    Spec { name: "realdebrid", label: "Real-Debrid", setting: "key_realdebrid", in_use: false, min_len: 20 },
];

pub fn spec(name: &str) -> Option<&'static Spec> {
    KEYS.iter().find(|k| k.name == name)
}

/// Which keys are saved (never the keys themselves).
pub fn list(db: &Db) -> Value {
    json!(KEYS
        .iter()
        .map(|k| json!({"name": k.name, "label": k.label, "set": db.setting(k.setting).is_some(), "in_use": k.in_use}))
        .collect::<Vec<_>>())
}

pub enum Check {
    Ok,
    Refused,
    Unreachable(String),
}

/// Ask the service whether the key works (one light request).
pub async fn check(name: &str, key: &str, meta: &Client, http: &reqwest::Client) -> Check {
    let from_meta = |r: Result<bool, MetaError>| match r {
        Ok(true) => Check::Ok,
        Ok(false) => Check::Refused,
        Err(e) => Check::Unreachable(e.to_string()),
    };
    match name {
        "tmdb" => from_meta(meta.tmdb_check(key).await),
        "fanart" => from_meta(meta.fanart_check(key).await),
        _ => {
            let req = match name {
                "opensubtitles" => http
                    .get("https://api.opensubtitles.com/api/v1/infos/formats")
                    .header("Api-Key", key)
                    .header("User-Agent", concat!("FluxMediaServer v", env!("CARGO_PKG_VERSION"))),
                "trakt" => http
                    .get("https://api.trakt.tv/movies/trending?limit=1")
                    .header("trakt-api-version", "2")
                    .header("trakt-api-key", key),
                "realdebrid" => http.get("https://api.real-debrid.com/rest/1.0/user").bearer_auth(key),
                _ => return Check::Refused,
            };
            match req.timeout(Duration::from_secs(15)).send().await {
                Ok(r) if r.status().is_success() => Check::Ok,
                Ok(r) if matches!(r.status().as_u16(), 400 | 401 | 403) => Check::Refused,
                Ok(r) => Check::Unreachable(format!("it answered {}", r.status())),
                Err(e) => Check::Unreachable(e.to_string()),
            }
        }
    }
}
