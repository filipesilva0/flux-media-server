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
}

pub fn scan_library(db: &Db, library_id: i64, root: &Path, kind: LibraryKind, progress: &dyn Fn(usize)) -> ScanReport {
    let mut report = ScanReport::default();
    if !root.is_dir() {
        // An unplugged disk must not wipe the library: leave everything as it was.
        tracing::warn!("library folder {} is missing; skipping it", root.display());
        return report;
    }
    db.begin_scan(library_id);
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() || (ft.is_symlink() && path.is_dir()) {
                if !parse::skip_dir(&name) {
                    stack.push(path);
                }
                continue;
            }
            if !parse::is_video(&path) {
                continue;
            }
            let Ok(md) = fs::metadata(&path) else { continue };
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
        scan_library(&db, lib, Path::new("/nope"), LibraryKind::Mixed, &|_| {});
        assert_eq!(db.titles().len(), 1);
    }
}
