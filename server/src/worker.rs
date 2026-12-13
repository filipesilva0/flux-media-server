//! Background work: scans libraries, then matches new titles with metadata.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::Notify;

use crate::db::{self, Db, Pending};
use crate::meta::{Client, MetaError};
use crate::parse::LibraryKind;
use crate::scan;

/// How often libraries are rescanned on their own.
const RESCAN_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// When metadata sites can't be reached, try again after this long.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Default, Clone, Serialize)]
pub struct Status {
    /// idle | scanning | matching
    pub phase: &'static str,
    pub folder: Option<String>,
    pub files_seen: usize,
    pub to_match: usize,
    pub matched: usize,
    pub last_scan: Option<i64>,
    pub last_report: Option<scan::ScanReport>,
    /// The last scan of each library, by library id.
    pub reports: std::collections::BTreeMap<i64, scan::ScanReport>,
    pub problem: Option<String>,
}

#[derive(Clone)]
pub struct Worker {
    db: Db,
    meta: Client,
    status: Arc<Mutex<Status>>,
    kick: Arc<Notify>,
}

impl Worker {
    pub fn new(db: Db, meta: Client) -> Worker {
        Worker {
            db,
            meta,
            status: Arc::new(Mutex::new(Status { phase: "idle", ..Default::default() })),
            kick: Arc::new(Notify::new()),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    fn set(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
    }

    /// Ask for a scan (and matching) as soon as possible.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    pub fn spawn(self) {
        tokio::spawn(async move {
            loop {
                self.run_once().await;
                let retry = self.status().problem.is_some() || !self.db.pending_matches().is_empty();
                let wait = if retry { RETRY_AFTER } else { RESCAN_EVERY };
                tokio::select! {
                    _ = self.kick.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        });
    }

    pub async fn run_once(&self) {
        self.scan_all().await;
        self.match_all().await;
        self.refresh_casts().await;
        self.refresh_art().await;
        self.set(|s| {
            s.phase = "idle";
            s.folder = None;
        });
    }

    async fn scan_all(&self) {
        let libs = self.db.libraries();
        let mut total = scan::ScanReport::default();
        let mut reports = std::collections::BTreeMap::new();
        for lib in libs {
            let lib_id = lib.id;
            self.set(|s| {
                s.phase = "scanning";
                s.folder = Some(lib.path.clone());
                s.files_seen = 0;
            });
            let db = self.db.clone();
            let me = self.clone();
            let path = lib.path.clone();
            let rep = tokio::task::spawn_blocking(move || {
                let progress = |n: usize| me.set(|s| s.files_seen = n);
                scan::scan_library(&db, lib.id, &PathBuf::from(&lib.path), LibraryKind::from_str(&lib.kind), &progress)
            })
            .await
            .unwrap_or_default();
            tracing::info!(
                "scanned {}: {} folders, {} videos ({} new, {} gone), {} other files, {} unreadable, {} broken links",
                path, rep.folders, rep.files, rep.new, rep.removed, rep.other_files, rep.unreadable_count, rep.broken_link_count
            );
            total.files += rep.files;
            total.new += rep.new;
            total.removed += rep.removed;
            total.skipped += rep.skipped;
            total.folders += rep.folders;
            total.other_files += rep.other_files;
            total.unreadable_count += rep.unreadable_count;
            total.broken_link_count += rep.broken_link_count;
            reports.insert(lib_id, rep);
        }
        self.set(|s| {
            s.last_scan = Some(db::now());
            s.last_report = Some(total);
            s.reports = reports;
        });
    }

    async fn match_all(&self) {
        let pending = self.db.pending_matches();
        if pending.is_empty() {
            self.set(|s| s.problem = None);
            return;
        }
        self.set(|s| {
            s.phase = "matching";
            s.folder = None;
            s.to_match = pending.len();
            s.matched = 0;
            s.problem = None;
        });
        let (shows, films): (Vec<Pending>, Vec<Pending>) = pending.into_iter().partition(|p| p.kind == "show");
        // Shows and films come from different sites, so both lists run side by side.
        tokio::join!(self.match_list(shows), self.match_list(films));
    }

    /// One-off: fetch the cast again for shows matched by older versions, so the
    /// web UI can show the character's picture and the actor's photo on hover.
    async fn refresh_casts(&self) {
        for (id, tvmaze) in self.db.shows_needing_cast() {
            match self.meta.show_cast(tvmaze).await {
                Ok(Some(people)) if !people.is_empty() => self.db.set_people(id, &people),
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("could not refresh the cast of show {tvmaze}: {e}");
                    return;
                }
            }
        }
    }

    /// With the person's TMDB or Fanart.tv key, fill posters and backdrops that the
    /// free sites didn't have (TVmaze often has no backdrop, so big headers were empty).
    async fn refresh_art(&self) {
        let tmdb = self.db.setting("tmdb_key");
        let fanart = self.db.setting("key_fanart");
        if tmdb.is_none() && fanart.is_none() {
            return;
        }
        for (id, kind, ids) in self.db.titles_needing_art() {
            let mut art = crate::meta::Art::default();
            if let Some(k) = &tmdb {
                match self.meta.tmdb_art(k, &kind, &ids).await {
                    Ok(a) => art = a,
                    Err(e) => {
                        tracing::warn!("could not get art from TMDB: {e}");
                        return;
                    }
                }
            }
            if let (Some(k), true) = (&fanart, art.poster.is_none() || art.backdrop.is_none()) {
                match self.meta.fanart_art(k, &kind, &ids).await {
                    Ok(a) => {
                        art.poster = art.poster.or(a.poster);
                        art.backdrop = art.backdrop.or(a.backdrop);
                    }
                    Err(e) => {
                        tracing::warn!("could not get art from Fanart.tv: {e}");
                        return;
                    }
                }
            }
            self.db.set_art(id, art.poster.as_deref(), art.backdrop.as_deref());
        }
    }

    async fn match_list(&self, list: Vec<Pending>) {
        let mut failures_in_a_row = 0;
        for p in list {
            let res = if p.kind == "show" {
                self.meta.show(&p.title, p.year).await
            } else {
                self.match_film(&p).await
            };
            match res {
                Ok(Some(m)) => {
                    failures_in_a_row = 0;
                    if let Err(e) = self.db.apply_meta(p.id, &m) {
                        tracing::warn!("could not save details for {}: {e}", p.title);
                    }
                }
                Ok(None) => {
                    failures_in_a_row = 0;
                    tracing::info!("no match for {} {:?}", p.title, p.year);
                    self.db.mark_not_found(p.id);
                }
                Err(e) => {
                    // One bad answer skips that title (it is tried again on the next round);
                    // several in a row means the site or the network is down, so pause.
                    failures_in_a_row += 1;
                    tracing::warn!("could not look up {}: {e}", p.title);
                    if failures_in_a_row >= 3 {
                        self.set(|s| {
                            s.problem = Some(format!("Couldn't reach the metadata sites ({e}). Flux tries again in 10 minutes."))
                        });
                        return;
                    }
                }
            }
            self.set(|s| s.matched += 1);
        }
    }

    async fn match_film(&self, p: &Pending) -> Result<Option<db::Meta>, MetaError> {
        if let Some(key) = self.db.setting("tmdb_key") {
            match self.meta.tmdb_movie(&key, &p.title, p.year).await {
                Ok(Some(m)) => return Ok(Some(m)),
                Ok(None) => {}
                Err(MetaError::BadKey) => tracing::warn!("TMDB refused the key; using Wikidata"),
                Err(e) => return Err(e),
            }
        }
        self.meta.wiki_movie(&p.title, p.year).await
    }
}
