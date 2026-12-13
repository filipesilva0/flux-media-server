//! Walks library folders and records every video file it finds.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::db::Db;
use crate::parse::{self, LibraryKind, Parsed};

/// Smaller files named "sample" are trailers/samples shipped with releases.
const SAMPLE_MAX: u64 = 300 * 1024 * 1024;

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ScanReport {
    pub files: usize,
    pub new: usize,
    pub removed: usize,
    pub skipped: usize,
    /// The library folder itself could not be found.
    pub missing: bool,
    /// Folders opened while walking the library (the root included).
    pub folders: usize,
    /// Files that are not videos Flux knows.
    pub other_files: usize,
    /// The most common extensions among those files, most common first.
    pub other_exts: Vec<(String, usize)>,
    /// Folders or files Flux could not open, with the reason (first few only).
    pub unreadable: Vec<String>,
    pub unreadable_count: usize,
    /// Links (shortcuts) whose target Flux can't reach from inside its container.
    pub broken_links: Vec<String>,
    pub broken_link_count: usize,
}

impl ScanReport {
    fn cant_open(&mut self, path: &Path, e: &std::io::Error) {
        self.unreadable_count += 1;
        if self.unreadable.len() < 3 {
            self.unreadable.push(format!("{}: {}", path.display(), e));
        }
        tracing::warn!("could not open {}: {e}", path.display());
    }
}

pub fn scan_library(db: &Db, library_id: i64, root: &Path, kind: LibraryKind, progress: &dyn Fn(usize)) -> ScanReport {
    let mut report = ScanReport::default();
    if !root.is_dir() {
        // An unplugged disk must not wipe the library: leave everything as it was.
        tracing::warn!("library folder {} is missing; skipping it", root.display());
        report.missing = true;
        return report;
    }
    db.begin_scan(library_id);
    let mut exts: std::collections::HashMap<String, usize> = Default::default();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                report.cant_open(&dir, &e);
                continue;
            }
        };
        report.folders += 1;
        for entry in rd {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    report.cant_open(&dir, &e);
                    continue;
                }
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(e) => {
                    report.cant_open(&path, &e);
                    continue;
                }
            };
            if ft.is_symlink() && fs::metadata(&path).is_err() {
                report.broken_link_count += 1;
                if report.broken_links.len() < 3 {
                    let target = fs::read_link(&path).map(|t| t.display().to_string()).unwrap_or_default();
                    report.broken_links.push(format!("{} → {}", path.display(), target));
                }
                continue;
            }
            if ft.is_dir() || (ft.is_symlink() && path.is_dir()) {
                if !parse::skip_dir(&name) {
                    stack.push(path);
                }
                continue;
            }
            if !parse::is_video(&path) {
                if !name.starts_with('.') {
                    report.other_files += 1;
                    let ext = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_else(|| "(none)".into());
                    *exts.entry(ext).or_default() += 1;
                }
                continue;
            }
            let md = match fs::metadata(&path) {
                Ok(md) => md,
                Err(e) => {
                    report.cant_open(&path, &e);
                    continue;
                }
            };
            if name.to_ascii_lowercase().contains("sample") && md.len() < SAMPLE_MAX {
                continue;
            }
            let rel: Vec<String> = match path.strip_prefix(root) {
                Ok(r) => r.iter().map(|c| c.to_string_lossy().into_owned()).collect(),
                Err(_) => continue,
            };
            let rel_ref: Vec<&str> = rel.iter().map(String::as_str).collect();
            let Some(parsed) = parse::parse(&rel_ref, kind) else {
                report.skipped += 1;
                continue;
            };
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let res = parse::resolution(&rel.join("/"));
            let src = parse::source(&rel.join("/"));
            let p = path.to_string_lossy();
            let r = match &parsed {
                Parsed::Movie { title, year } => {
                    db.upsert_file(library_id, &p, md.len() as i64, mtime, "movie", title, *year, None, res, src)
                }
                Parsed::Episode { show, year, season, episode, .. } => db.upsert_file(
                    library_id,
                    &p,
                    md.len() as i64,
                    mtime,
                    "show",
                    show,
                    *year,
                    Some((*season, *episode)),
                    res,
                    src,
                ),
            };
            match r {
                Ok(true) => report.new += 1,
                Ok(false) => {}
                Err(e) => tracing::warn!("could not record {p}: {e}"),
            }
            report.files += 1;
            if report.files % 50 == 0 {
                progress(report.files);
            }
        }
    }
    let mut exts: Vec<(String, usize)> = exts.into_iter().collect();
    exts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    exts.truncate(4);
    report.other_exts = exts;
    report.removed = db.finish_scan(library_id);
    progress(report.files);
    report
}

/// Folders on this server that look like they hold films or shows.
pub fn suggest(roots: &[PathBuf]) -> Vec<(PathBuf, &'static str, usize)> {
    let mut out = Vec::new();
    for root in roots {
        let mut level: Vec<PathBuf> = vec![root.clone()];
        for _depth in 0..3 {
            let mut next = Vec::new();
            for dir in &level {
                let Ok(rd) = fs::read_dir(dir) else { continue };
                for e in rd.flatten() {
                    if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        continue;
                    }
                    let name = e.file_name().to_string_lossy().to_lowercase();
                    if name.starts_with('.') || name.starts_with('@') || name.starts_with('#') {
                        continue;
                    }
                    let kind = match name.as_str() {
                        "movies" | "films" | "movie" | "film" | "4k movies" | "kids movies" => Some("movies"),
                        "tv" | "tv shows" | "tvshows" | "shows" | "series" | "tv series" | "anime" => Some("tv"),
                        _ => None,
                    };
                    match kind {
                        Some(k) => {
                            let n = count_videos(&e.path(), 2000);
                            if n > 0 {
                                out.push((e.path(), k, n));
                            }
                        }
                        None => next.push(e.path()),
                    }
                }
            }
            level = next;
            if level.len() > 400 {
                break;
            }
        }
    }
    out
}

fn count_videos(dir: &Path, cap: usize) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    let mut visited = 0;
    while let Some(d) = stack.pop() {
        visited += 1;
        if visited > 5000 {
            break;
        }
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    if !parse::skip_dir(&e.file_name().to_string_lossy()) {
                        stack.push(p)
                    }
                }
                Ok(_) if parse::is_video(&p) => {
                    n += 1;
                    if n >= cap {
                        return n;
                    }
                }
                _ => {}
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    #[test]
    fn scans_a_real_folder() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        touch(r, "Films/Heat (1995)/Heat (1995).mkv");
        touch(r, "Films/Heat (1995)/Featurettes/Making of.mkv");
        touch(r, "Films/Heat (1995)/heat.nfo");
        touch(r, "Films/arrival.2016.2160p.mkv");
        touch(r, "Films/arrival.2016.2160p.sample.mkv");
        touch(r, "TV/Severance/Season 1/Severance - S01E01.mkv");
        touch(r, "TV/Severance/Season 1/Severance - S01E02.mkv");
        touch(r, "@eaDir/thumb.mkv");

        let db = Db::memory();
        let lib = db.add_library(&r.to_string_lossy(), "mixed").unwrap();
        let rep = scan_library(&db, lib, r, LibraryKind::Mixed, &|_| {});
        assert_eq!(rep.files, 4);
        assert_eq!(rep.new, 4);
        assert_eq!(rep.other_files, 1);
        assert_eq!(rep.other_exts, vec![("nfo".to_string(), 1)]);
        assert!(rep.unreadable.is_empty());
        let titles = db.titles();
        let names: Vec<&str> = titles.iter().map(|t| t["title"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Arrival", "Heat", "Severance"]);
        assert_eq!(titles[0]["resolutions"][0], "4K");

        fs::remove_file(r.join("Films/arrival.2016.2160p.mkv")).unwrap();
        let rep = scan_library(&db, lib, r, LibraryKind::Mixed, &|_| {});
        assert_eq!(rep.removed, 1);
        assert_eq!(db.titles().len(), 2);

        let s = suggest(&[r.to_path_buf()]);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn missing_folder_keeps_the_library() {
        let db = Db::memory();
        let lib = db.add_library("/nope", "mixed").unwrap();
        db.upsert_file(lib, "/nope/a.mkv", 1, 1, "movie", "A", None, None, None, None).unwrap();
        let rep = scan_library(&db, lib, Path::new("/nope"), LibraryKind::Mixed, &|_| {});
        assert!(rep.missing);
        assert_eq!(db.titles().len(), 1);
    }

    #[test]
    fn reports_links_that_point_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        std::os::unix::fs::symlink("/media/elsewhere/Heat (1995)", r.join("Heat (1995)")).unwrap();
        let db = Db::memory();
        let lib = db.add_library(&r.to_string_lossy(), "movies").unwrap();
        let rep = scan_library(&db, lib, r, LibraryKind::Movies, &|_| {});
        assert_eq!(rep.files, 0);
        assert_eq!(rep.broken_link_count, 1);
        assert!(rep.broken_links[0].ends_with("/media/elsewhere/Heat (1995)"));
    }

    #[test]
    fn title_folders_with_season_folders() {
        // Movies/<Title (Year)>/file and TV Shows/<Show>/Season N/file, each its own library.
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("ZimaOS-HDD/Media/Media");
        touch(&base, "Movies/Dune Part Two (2024)/Dune Part Two (2024).mkv");
        touch(&base, "Movies/Oppenheimer.2023.1080p.BluRay/Oppenheimer.2023.1080p.BluRay.x264.MP4");
        touch(&base, "TV Shows/The Bear/Season 02/The.Bear.S02E01.1080p.mkv");
        touch(&base, "TV Shows/The Bear/Season 02/02x02.mkv");
        touch(&base, "TV Shows/Severance/Season 1/Episode 3.mkv");
        let db = Db::memory();
        let films = base.join("Movies");
        let tv = base.join("TV Shows");
        let a = db.add_library(&films.to_string_lossy(), "movies").unwrap();
        let b = db.add_library(&tv.to_string_lossy(), "tv").unwrap();
        assert_eq!(scan_library(&db, a, &films, LibraryKind::Movies, &|_| {}).files, 2);
        let rep = scan_library(&db, b, &tv, LibraryKind::Tv, &|_| {});
        assert_eq!(rep.files, 3);
        assert_eq!(rep.folders, 5);
        let names: Vec<String> = db.titles().iter().map(|t| t["title"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, vec!["The Bear", "Dune Part Two", "Oppenheimer", "Severance"]);
    }
}
