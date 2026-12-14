//! Files finished downloads into the library: works out each video's proper
//! name and folder, then moves it (and its subtitles) there.
//!
//! Films:  `<films>/Title (Year)/Title (Year).mkv`
//! Shows:  `<shows>/Show/Season 01/Show - S01E02 - Episode name.mkv`

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::parse::{self, LibraryKind, Parsed};

pub const SUB_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup"];

/// What Flux already knows about the download (from the wishlist or Explore).
#[derive(Debug, Clone, Default)]
pub struct Hint {
    /// movie | show | "" when unknown
    pub kind: String,
    pub title: Option<String>,
    pub year: Option<i32>,
}

/// One file to move.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    /// Relative to the download's folder.
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub moves: Vec<Move>,
    /// "film" | "show"
    pub kind: &'static str,
    /// The film or show name it was filed under.
    pub title: String,
}

fn is_sub(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| SUB_EXTS.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

/// Samples and extras that come with releases: never the film itself.
fn is_sample(rel: &Path, size: u64) -> bool {
    let lower = rel.to_string_lossy().to_ascii_lowercase();
    let in_skip_dir = rel.parent().map(|p| p.components().any(|c| parse::skip_dir(&c.as_os_str().to_string_lossy()))).unwrap_or(false);
    let sample_name = Regex::new(r"(?:^|[^a-z])sample(?:[^a-z]|$)").map(|r| r.is_match(&lower)).unwrap_or(false);
    in_skip_dir || (sample_name && size < 500 * 1024 * 1024)
}

/// Whether Flux should download a file at all: videos and subtitles only.
pub fn wanted(rel: &Path) -> bool {
    parse::is_video(rel) || is_sub(rel)
}

/// Make a name safe on every filesystem (also Windows shares).
pub fn safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { ' ' } else { c })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    if s.is_empty() {
        "Unknown".into()
    } else {
        s.chars().take(180).collect()
    }
}

fn anime_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    // "[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234]"
    R.get_or_init(|| Regex::new(r"^(?:\[[^\]]*\]\s*)?(.+?)\s+-\s+(\d{1,4})(?:v\d)?(?:\s*[\[(].*)?$").unwrap())
}

fn parse_one(rel: &Path, release: &str, hint: &Hint) -> Option<Parsed> {
    let mut parts: Vec<String> = vec![release.to_string()];
    parts.extend(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    let lib = match hint.kind.as_str() {
        "movie" => LibraryKind::Movies,
        "show" => LibraryKind::Tv,
        _ => LibraryKind::Mixed,
    };
    let p = parse::parse(&refs, lib);
    if matches!(p, Some(Parsed::Episode { .. })) || hint.kind == "movie" {
        return p;
    }
    // Fansub style names have no S01E02.
    let stem = rel.file_stem()?.to_str()?;
    if let Some(c) = anime_re().captures(stem) {
        let (show, year) = parse::title_and_year(&c[1]);
        if let (false, Ok(e)) = (show.is_empty(), c[2].parse::<i32>()) {
            if !(1900..=2035).contains(&e) {
                return Some(Parsed::Episode { show, year, season: 1, episode: e, episode_end: None });
            }
        }
    }
    p
}

fn with_year(title: &str, year: Option<i32>) -> String {
    match year {
        Some(y) => format!("{title} ({y})"),
        None => title.to_string(),
    }
}

/// Work out where each file of a finished download goes.
///
/// `files` are relative to the download's folder, with their sizes.
/// `release` is the release name (used when files have generic names).
/// `episode_name` looks up an episode's name for nicer file names.
pub fn plan(
    files: &[(PathBuf, u64)],
    release: &str,
    hint: &Hint,
    films: &Path,
    shows: &Path,
    episode_name: &dyn Fn(&str, i32, i32) -> Option<String>,
) -> Result<Plan, String> {
    let videos: Vec<&(PathBuf, u64)> = files.iter().filter(|(p, s)| parse::is_video(p) && !is_sample(p, *s)).collect();
    if videos.is_empty() {
        return Err("The download has no video files Flux can play.".into());
    }
    let parsed: Vec<(PathBuf, u64, Option<Parsed>)> = videos.iter().map(|(p, s)| (p.clone(), *s, parse_one(p, release, hint))).collect();
    let episodes = parsed.iter().filter(|x| matches!(x.2, Some(Parsed::Episode { .. }))).count();
    let as_show = hint.kind == "show" || (hint.kind != "movie" && episodes > 0 && episodes * 2 >= parsed.len());

    let mut moves: Vec<Move> = vec![];
    // Video destination by its source, to place subtitles next to it.
    let mut placed: Vec<(PathBuf, PathBuf)> = vec![];
    let title;
    if as_show {
        let first_show = parsed.iter().find_map(|x| match &x.2 {
            Some(Parsed::Episode { show, year, .. }) => Some((show.clone(), *year)),
            _ => None,
        });
        let show = match (&hint.title, first_show) {
            (Some(t), _) => t.clone(),
            (None, Some((s, _))) => s,
            (None, None) => return Err("Flux couldn't tell which show this is.".into()),
        };
        let show = safe(&show);
        title = show.clone();
        for (p, _, x) in &parsed {
            let Some(Parsed::Episode { season, episode, episode_end, .. }) = x else { continue };
            let code = match episode_end {
                Some(e) => format!("S{season:02}E{episode:02}-E{e:02}"),
                None => format!("S{season:02}E{episode:02}"),
            };
            let name = episode_name(&show, *season, *episode).map(|n| format!(" - {}", safe(&n))).unwrap_or_default();
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("mkv").to_ascii_lowercase();
            let season_dir = if *season == 0 { "Specials".to_string() } else { format!("Season {season:02}") };
            let to = shows.join(&show).join(season_dir).join(format!("{show} - {code}{name}.{ext}"));
            placed.push((p.clone(), to.clone()));
            moves.push(Move { from: p.clone(), to });
        }
    } else {
        // A film: the biggest video, plus any other part of similar size (CD1, CD2).
        let biggest = parsed.iter().map(|x| x.1).max().unwrap_or(0);
        let mut parts: Vec<&(PathBuf, u64, Option<Parsed>)> = parsed.iter().filter(|x| x.1 * 10 >= biggest * 4).collect();
        parts.sort_by(|a, b| a.0.cmp(&b.0));
        let main = parsed.iter().max_by_key(|x| x.1).unwrap();
        let (t, y) = match (&hint.title, &main.2) {
            (Some(t), _) => (t.clone(), hint.year),
            (None, Some(Parsed::Movie { title, year })) => (title.clone(), *year),
            (None, Some(Parsed::Episode { show, year, .. })) => (show.clone(), *year),
            (None, None) => {
                let (t, y) = parse::title_and_year(release);
                if t.is_empty() {
                    return Err("Flux couldn't tell which film this is.".into());
                }
                (t, y)
            }
        };
        let name = safe(&with_year(&t, y));
        title = name.clone();
        let many = parts.len() > 1;
        for (i, (p, ..)) in parts.iter().enumerate() {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("mkv").to_ascii_lowercase();
            let file = if many { format!("{name} - pt{}.{ext}", i + 1) } else { format!("{name}.{ext}") };
            let to = films.join(&name).join(file);
            placed.push((p.clone(), to.clone()));
            moves.push(Move { from: p.clone(), to });
        }
    }
    if moves.is_empty() {
        return Err("Flux couldn't tell which episodes these are.".into());
    }

    // Subtitles go next to their video, named after it with their language.
    let mut used: Vec<PathBuf> = vec![];
    for (p, _) in files.iter().filter(|(p, _)| is_sub(p)) {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        let target = placed
            .iter()
            .find(|(v, _)| {
                let vs = v.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
                !vs.is_empty() && stem.starts_with(&vs)
            })
            .or_else(|| if placed.len() == 1 { placed.first() } else { None })
            .or_else(|| {
                // "Subs/S01E02/English.srt" or "Subs/Show.S01E02/2_English.srt"
                let ep = parse_one(p, release, &Hint { kind: "show".into(), ..Default::default() });
                placed.iter().find(|(v, _)| ep.is_some() && parse_one(v, release, &Hint { kind: "show".into(), ..Default::default() }) == ep)
            });
        let Some((v, to)) = target else { continue };
        let vstem = v.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        let rest = stem.strip_prefix(&vstem).unwrap_or(&stem);
        let lang = rest.trim_matches(|c: char| !c.is_alphanumeric()).rsplit(['.', '_', ' ', '-']).next().unwrap_or("").to_string();
        let lang = lang.trim_start_matches(|c: char| c.is_ascii_digit()).to_string();
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("srt").to_ascii_lowercase();
        let base = to.with_extension("");
        let mut n = 0;
        let dest = loop {
            let tag = match (lang.is_empty() || lang.len() > 12, n) {
                (true, 0) => String::new(),
                (true, n) => format!(".{n}"),
                (false, 0) => format!(".{}", safe(&lang)),
                (false, n) => format!(".{}.{n}", safe(&lang)),
            };
            let d = PathBuf::from(format!("{}{tag}.{ext}", base.display()));
            if !used.contains(&d) {
                break d;
            }
            n += 1;
        };
        used.push(dest.clone());
        moves.push(Move { from: p.clone(), to: dest });
    }
    Ok(Plan { moves, kind: if as_show { "show" } else { "film" }, title })
}

/// Move one file, across drives too. Never overwrites: a different file
/// already at `to` keeps its place and the new one gets " (2)".
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<PathBuf> {
    let size = std::fs::metadata(from)?.len();
    let mut dest = to.to_path_buf();
    let mut n = 2;
    while let Ok(m) = std::fs::metadata(&dest) {
        if m.len() == size {
            // Already filed (e.g. a second try after a restart).
            std::fs::remove_file(from)?;
            return Ok(dest);
        }
        let stem = to.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
        let ext = to.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        dest = to.with_file_name(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::rename(from, &dest) {
        Ok(()) => Ok(dest),
        Err(_) => {
            // Another drive: copy, check, then remove the original.
            let tmp = dest.with_extension("flux-part");
            std::fs::copy(from, &tmp)?;
            if std::fs::metadata(&tmp)?.len() != size {
                let _ = std::fs::remove_file(&tmp);
                return Err(std::io::Error::other("the copy came out a different size"));
            }
            std::fs::rename(&tmp, &dest)?;
            std::fs::remove_file(from)?;
            Ok(dest)
        }
    }
}

/// Carry out a plan from `root` (the download's folder). Returns where each file went.
pub fn run(plan: &Plan, root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = vec![];
    for m in &plan.moves {
        let from = root.join(&m.from);
        match move_file(&from, &m.to) {
            Ok(p) => out.push(p),
            Err(e) => return Err(format!("Couldn't move {} to {}: {e}", m.from.display(), m.to.display())),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str, _: i32, _: i32) -> Option<String> {
        None
    }
    fn f(list: &[(&str, u64)]) -> Vec<(PathBuf, u64)> {
        list.iter().map(|(p, s)| (PathBuf::from(p), *s)).collect()
    }
    const GB: u64 = 1 << 30;

    #[test]
    fn files_a_film_with_its_subtitles_and_skips_the_sample() {
        let files = f(&[
            ("Heat.1995.1080p.BluRay.x264-GRP.mkv", 9 * GB),
            ("Sample/heat.sample.mkv", 50 << 20),
            ("Subs/English.srt", 90_000),
            ("Heat.1995.1080p.BluRay.x264-GRP.nfo", 3000),
        ]);
        let p = plan(&files, "Heat.1995.1080p.BluRay.x264-GRP", &Hint::default(), Path::new("/m"), Path::new("/t"), &none).unwrap();
        assert_eq!(p.kind, "film");
        assert_eq!(p.title, "Heat (1995)");
        assert_eq!(p.moves.len(), 2);
        assert_eq!(p.moves[0].to, PathBuf::from("/m/Heat (1995)/Heat (1995).mkv"));
        assert_eq!(p.moves[1].to, PathBuf::from("/m/Heat (1995)/Heat (1995).english.srt"));
    }

    #[test]
    fn the_wishlist_title_wins_over_the_release_name() {
        let files = f(&[("dune.part.two.2024.2160p.web.mkv", 20 * GB)]);
        let hint = Hint { kind: "movie".into(), title: Some("Dune: Part Two".into()), year: Some(2024) };
        let p = plan(&files, "dune.part.two.2024.2160p.web", &hint, Path::new("/m"), Path::new("/t"), &none).unwrap();
        assert_eq!(p.moves[0].to, PathBuf::from("/m/Dune Part Two (2024)/Dune Part Two (2024).mkv"));
    }

    #[test]
    fn files_a_season_pack_with_episode_names() {
        let files = f(&[
            ("Severance.S01E01.1080p.WEB.mkv", GB),
            ("Severance.S01E02.1080p.WEB.mkv", GB),
            ("Severance.S01E02.1080p.WEB.en.srt", 50_000),
        ]);
        let names = |show: &str, s: i32, e: i32| (show == "Severance" && s == 1 && e == 1).then(|| "Good News About Hell".to_string());
        let p = plan(&files, "Severance.S01.1080p.WEB", &Hint::default(), Path::new("/m"), Path::new("/t"), &names).unwrap();
        assert_eq!(p.kind, "show");
        assert_eq!(p.moves[0].to, PathBuf::from("/t/Severance/Season 01/Severance - S01E01 - Good News About Hell.mkv"));
        assert_eq!(p.moves[1].to, PathBuf::from("/t/Severance/Season 01/Severance - S01E02.mkv"));
        assert_eq!(p.moves[2].to, PathBuf::from("/t/Severance/Season 01/Severance - S01E02.en.srt"));
    }

    #[test]
    fn understands_fansub_names() {
        let files = f(&[("[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv", GB)]);
        let p = plan(&files, "[SubsPlease] Sousou no Frieren - 12 (1080p) [ABCD1234].mkv", &Hint::default(), Path::new("/m"), Path::new("/t"), &none).unwrap();
        assert_eq!(p.moves[0].to, PathBuf::from("/t/Sousou no Frieren/Season 01/Sousou no Frieren - S01E12.mkv"));
    }

    #[test]
    fn no_video_is_an_error() {
        let files = f(&[("readme.txt", 10)]);
        assert!(plan(&files, "x", &Hint::default(), Path::new("/m"), Path::new("/t"), &none).is_err());
    }

    #[test]
    fn moving_never_overwrites_a_different_file() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.mkv");
        std::fs::write(&a, b"new").unwrap();
        let to = d.path().join("lib/Heat (1995)/Heat (1995).mkv");
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&to, b"older copy").unwrap();
        let got = move_file(&a, &to).unwrap();
        assert_eq!(got, d.path().join("lib/Heat (1995)/Heat (1995) (2).mkv"));
        assert_eq!(std::fs::read(&to).unwrap(), b"older copy");
        assert!(!a.exists());
    }

    #[test]
    fn safe_names() {
        assert_eq!(safe("Mission: Impossible / Fallout?"), "Mission Impossible Fallout");
        assert_eq!(safe(" .. "), "Unknown");
    }
}
