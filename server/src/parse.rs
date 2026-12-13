//! Turns file and folder names into titles, years, seasons and episodes.
//!
//! Works with tidy layouts (`Films/Heat (1995)/Heat (1995).mkv`,
//! `TV/Severance/Season 1/S01E02.mkv`) and with messy release names
//! (`heat.1995.1080p.bluray.x264-grp.mkv`, `severance s1e2 final.mkv`).

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

pub const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "wmv", "ts", "m2ts", "webm", "mpg", "mpeg", "flv", "ogv",
    "divx", "3gp",
];

/// Folders that never hold the main film or episode.
const SKIP_DIRS: &[&str] = &[
    "extras", "featurettes", "behind the scenes", "deleted scenes", "interviews", "scenes",
    "shorts", "trailers", "sample", "samples", "other", "bonus", "@eadir", "#recycle", "$recycle.bin",
    "lost+found", ".trash", ".recycle", "subs", "subtitles",
];

/// Folder names that describe a library, not a show or film.
const GENERIC_DIRS: &[&str] = &[
    "tv", "tv shows", "tvshows", "tv series", "series", "shows", "films", "movies", "film", "movie",
    "media", "video", "videos", "downloads", "download", "complete", "completed", "anime", "kids",
    "data", "incoming", "new", "torrents", "usenet", "documentaries", "4k", "hd",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Movie { title: String, year: Option<i32> },
    Episode { show: String, year: Option<i32>, season: i32, episode: i32, episode_end: Option<i32> },
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn skip_dir(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with('.') || n.starts_with('@') || SKIP_DIRS.contains(&n.as_str())
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

fn sxe() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)(?:^|[^a-z0-9])s(\d{1,3})[ ._-]*e(\d{1,4})(?:[ ._-]*-?[ ._-]*e(\d{1,4}))?")
}
fn nxn() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{2,3})(?:[^a-z0-9]|$)")
}
fn season_dir() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)^(?:season|series|staffel|saison|temporada|stagione|s)[ ._-]*(\d{1,3})$|^specials?$")
}
fn bare_ep() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)^(?:e|ep|episode)?[ ._-]*(\d{1,3})(?:[^0-9]|$)")
}
fn junk_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(
        &R,
        r"(?i)\b(?:2160p|1080p|1080i|720p|576p|480p|4k|uhd|hdr10?\+?|hdr|dv|dolby ?vision|bluray|blu ray|bdrip|brrip|bdremux|remux|web ?dl|webrip|web|hdtv|dvdrip|dvdscr|dvd|hdrip|x264|x265|h ?264|h ?265|hevc|avc|xvid|divx|aac|ac3|eac3|dts|dts ?hd|truehd|atmos|ddp?5 1|5 1|7 1|proper|repack|extended|unrated|uncut|remastered|directors cut|theatrical|imax|limited|internal|multi|subbed|dubbed|10bit|8bit|complete|amzn|nf|dsnp|hmax|atvp|criterion)\b",
    )
}
fn brackets_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"\[[^\]]*\]|\{[^}]*\}")
}
fn part_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?i)[ ._-]+(?:cd|disc|disk|part|pt)[ ._-]*\d+$")
}

/// Swap dots and underscores for spaces, keeping abbreviations like "S.H.I.E.L.D" readable.
fn spaces(s: &str) -> String {
    let s = s.replace('_', " ");
    // Only treat dots as separators when the name has no spaces at all or has several dots.
    let s = if !s.contains(' ') || s.matches('.').count() > 1 { s.replace('.', " ") } else { s };
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Tidy a title fragment: drop tags in brackets, trailing dashes and empty parens.
fn tidy(s: &str) -> String {
    let s = brackets_re().replace_all(s, " ");
    let s = s.replace("()", " ");
    let s = spaces(&s);
    let s = s.trim_matches(|c: char| c == '-' || c == '(' || c == ' ' || c == ',' || c == ':' || c == '.');
    let s = s.trim_end_matches(" (");
    let mut out = s.trim().to_string();
    // Strip a dangling "(" left behind by "Title (" once the year was cut off.
    while out.ends_with('(') || out.ends_with('-') {
        out.pop();
        out = out.trim_end().to_string();
    }
    out
}

/// Split "Title 2019 1080p ..." into ("Title", Some(2019)).
pub fn title_and_year(raw: &str) -> (String, Option<i32>) {
    let cleaned = brackets_re().replace_all(raw, " ").to_string();
    let cleaned = spaces(&cleaned);
    // Use the last year that is not the very start of the name (so "2001 A Space Odyssey 1968" works).
    let mut best: Option<(usize, i32)> = None;
    let b = cleaned.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i - start == 4 && start > 0 {
                if let Ok(y) = cleaned[start..i].parse::<i32>() {
                    if (1900..=2035).contains(&y) {
                        best = Some((start, y));
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    let (mut title, year) = match best {
        Some((pos, y)) => (cleaned[..pos].to_string(), Some(y)),
        None => (cleaned.clone(), None),
    };
    if let Some(m) = junk_re().find(&title) {
        if m.start() > 0 {
            title.truncate(m.start());
        }
    }
    let mut t = tidy(&title);
    if t.is_empty() {
        t = tidy(&cleaned);
    }
    (title_case(&t), year)
}

/// "the grand budapest hotel" -> "The Grand Budapest Hotel"; names with capitals stay as they are.
fn title_case(s: &str) -> String {
    if s.chars().any(|c| c.is_uppercase()) {
        return s.to_string();
    }
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lowercase, accent-light key used to group files of the same title.
pub fn norm(s: &str) -> String {
    let mut out = String::new();
    let lower = s.to_lowercase().replace('&', " and ");
    for w in lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

fn is_generic(name: &str) -> bool {
    GENERIC_DIRS.contains(&norm(name).as_str())
}

pub fn is_season_dir(name: &str) -> Option<i32> {
    let n = spaces(name);
    let c = season_dir().captures(&n)?;
    Some(c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(0))
}

fn episode_in(name: &str) -> Option<(usize, i32, i32, Option<i32>)> {
    if let Some(c) = sxe().captures(name) {
        let whole = c.get(0).unwrap();
        let start = if whole.as_str().chars().next().map(|c| !c.is_alphanumeric()).unwrap_or(false) {
            whole.start() + 1
        } else {
            whole.start()
        };
        let s = c[1].parse().ok()?;
        let e = c[2].parse().ok()?;
        let end = c.get(3).and_then(|m| m.as_str().parse().ok()).filter(|x: &i32| *x > e);
        return Some((start, s, e, end));
    }
    if let Some(c) = nxn().captures(name) {
        let whole = c.get(0).unwrap();
        let start = if whole.as_str().chars().next().map(|c| !c.is_alphanumeric()).unwrap_or(false) {
            whole.start() + 1
        } else {
            whole.start()
        };
        let s: i32 = c[1].parse().ok()?;
        let e: i32 = c[2].parse().ok()?;
        // "1920x1080" style resolutions are not episodes.
        if s > 0 && e < 200 {
            return Some((start, s, e, None));
        }
    }
    None
}

/// Parse a video path relative to its library root.
///
/// `rel` holds the folders between the library root and the file (not the root
/// itself), then the file name. `hint` says what the library holds.
pub fn parse(rel: &[&str], hint: LibraryKind) -> Option<Parsed> {
    let (file, dirs) = rel.split_last()?;
    let stem = Path::new(file).file_stem()?.to_str()?;
    let stem = part_re().replace(stem, "").to_string();

    // ---- episodes ----
    let in_season_dir = dirs.iter().rev().find_map(|d| is_season_dir(d));
    let ep = episode_in(&stem).or_else(|| {
        // "Season 2/05 - Name.mkv" or "Season 2/E05.mkv"
        let season = in_season_dir?;
        let c = bare_ep().captures(&stem)?;
        let e = c[1].parse().ok()?;
        Some((0, season, e, None))
    });

    let wants_tv = hint == LibraryKind::Tv;
    if let Some((pos, season, episode, end)) = ep {
        if hint != LibraryKind::Movies || in_season_dir.is_some() {
            let show = show_name(dirs, &stem[..pos]);
            if let Some((show, year)) = show {
                return Some(Parsed::Episode { show, year, season, episode, episode_end: end });
            }
        }
    }
    if wants_tv {
        // TV library but no episode number: still list it under its show folder as S0.
        if let Some(c) = bare_ep().captures(&stem) {
            if let (Some((show, year)), Ok(e)) = (show_name(dirs, ""), c[1].parse::<i32>()) {
                return Some(Parsed::Episode { show, year, season: in_season_dir.unwrap_or(1), episode: e, episode_end: None });
            }
        }
        return None;
    }

    // ---- films ----
    let (ft, fy) = title_and_year(&stem);
    let folder = dirs.iter().rev().find(|d| !is_generic(d) && is_season_dir(d).is_none());
    if let Some(folder) = folder {
        let (dt, dy) = title_and_year(folder);
        let generic_file = ft.len() < 2 || norm(&ft) == "movie" || norm(&ft) == "film" || ft.chars().all(|c| c.is_ascii_digit());
        // Prefer the folder when it carries a year and the file does not, or the file name says nothing.
        if !dt.is_empty() && (generic_file || (fy.is_none() && dy.is_some())) {
            return Some(Parsed::Movie { title: dt, year: dy.or(fy) });
        }
        if fy.is_none() && dy.is_some() && norm(&dt) == norm(&ft) {
            return Some(Parsed::Movie { title: ft, year: dy });
        }
    }
    if ft.is_empty() {
        return None;
    }
    Some(Parsed::Movie { title: ft, year: fy })
}

/// Work out a show's name: from its folder if there is one, else from the file name.
fn show_name(dirs: &[&str], file_prefix: &str) -> Option<(String, Option<i32>)> {
    // Walk up from the file, skipping season folders.
    for d in dirs.iter().rev() {
        if is_season_dir(d).is_some() {
            continue;
        }
        if is_generic(d) {
            break;
        }
        // A release folder like "Show.S01.1080p-GRP" or "Show.S01E02...": cut at the season marker.
        let cut = episode_in(d).map(|(p, ..)| &d[..p]).unwrap_or(d);
        let cut = season_marker_cut(cut);
        let (t, y) = title_and_year(cut);
        if !t.is_empty() {
            return Some((t, y));
        }
        break;
    }
    let (t, y) = title_and_year(file_prefix);
    if t.is_empty() {
        None
    } else {
        Some((t, y))
    }
}

fn season_marker_cut(s: &str) -> &str {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(&R, r"(?i)(?:^|[ ._-])(?:s\d{1,2}(?:[ ._-]|$)|season[ ._-]*\d)");
    match r.find(s) {
        Some(m) if m.start() > 0 => &s[..m.start()],
        _ => s,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryKind {
    Movies,
    Tv,
    Mixed,
}

impl LibraryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LibraryKind::Movies => "movies",
            LibraryKind::Tv => "tv",
            LibraryKind::Mixed => "mixed",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "movies" | "films" => LibraryKind::Movies,
            "tv" | "shows" => LibraryKind::Tv,
            _ => LibraryKind::Mixed,
        }
    }
}

/// "4K", "1080p", "720p" or "SD" from a file name.
pub fn resolution(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    if n.contains("2160p") || n.contains("4k") || n.contains("uhd") {
        Some("4K")
    } else if n.contains("1080") {
        Some("1080p")
    } else if n.contains("720p") {
        Some("720p")
    } else if n.contains("480p") || n.contains("576p") || n.contains("dvdrip") || n.contains("sdtv") {
        Some("SD")
    } else {
        None
    }
}

/// A short note on the source, e.g. "BluRay", "WEB-DL", "Remux".
pub fn source(name: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase().replace(['.', '_', ' '], "-");
    if n.contains("remux") {
        Some("Remux")
    } else if n.contains("bluray") || n.contains("blu-ray") || n.contains("bdrip") || n.contains("brrip") {
        Some("BluRay")
    } else if n.contains("web-dl") || n.contains("webdl") {
        Some("WEB-DL")
    } else if n.contains("webrip") {
        Some("WEBRip")
    } else if n.contains("hdtv") {
        Some("HDTV")
    } else if n.contains("dvd") {
        Some("DVD")
    } else {
        None
    }
}

/// What a release name says about the copy: video codec, HDR, audio, languages
/// and the group that made it. Only what the name states; nothing is guessed.
pub fn release(name: &str) -> serde_json::Value {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_uppercase());
    let words: Vec<String> = stem
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '+')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let low = stem.to_ascii_lowercase();
    let has = |w: &str| words.iter().any(|x| x == w);
    let codec = if has("av1") {
        Some("AV1")
    } else if has("x265") || has("h265") || has("hevc") || low.contains("h.265") {
        Some("HEVC")
    } else if has("x264") || has("h264") || has("avc") || low.contains("h.264") {
        Some("H.264")
    } else if has("vp9") {
        Some("VP9")
    } else if has("xvid") || has("divx") {
        Some("XviD")
    } else {
        None
    };
    let bits = if has("10bit") || has("hi10p") || has("hi10") { Some("10-bit") } else { None };
    let hdr = if has("dv") || low.contains("dolby vision") || has("dovi") {
        Some("Dolby Vision")
    } else if has("hdr10+") || low.contains("hdr10plus") {
        Some("HDR10+")
    } else if has("hdr") || has("hdr10") {
        Some("HDR")
    } else {
        None
    };
    let audio = [
        ("truehd", "TrueHD"), ("atmos", "Atmos"), ("dts-hd", "DTS-HD"), ("dtshd", "DTS-HD"), ("dts", "DTS"),
        ("ddp", "Dolby Digital+"), ("eac3", "Dolby Digital+"), ("dd+", "Dolby Digital+"), ("ac3", "Dolby Digital"),
        ("dd", "Dolby Digital"), ("flac", "FLAC"), ("opus", "Opus"), ("aac", "AAC"), ("mp3", "MP3"),
    ]
    .iter()
    .filter(|(k, _)| if k.contains('-') { low.contains(k) } else { has(k) || words.iter().any(|w| w.starts_with(k) && w[k.len()..].chars().all(|c| c.is_ascii_digit())) })
    .map(|(_, v)| *v)
    .fold(Vec::<&str>::new(), |mut a, v| {
        if !a.contains(&v) && !(v == "DTS" && a.contains(&"DTS-HD")) && !(v == "Dolby Digital" && a.contains(&"Dolby Digital+")) {
            a.push(v);
        }
        a
    });
    let channels = ["7.1", "5.1", "2.0"].iter().find(|c| low.contains(*c)).copied();
    let langs = if low.contains("dual audio") || low.contains("dual-audio") || has("dual") {
        Some("Dual audio")
    } else if has("multi") {
        Some("Multiple languages")
    } else {
        None
    };
    let subs = if has("multisub") || has("multisubs") || low.contains("multi-sub") {
        Some("Multiple subtitle languages")
    } else if has("subbed") || has("subs") || has("eng-sub") {
        Some("Subtitles included")
    } else {
        None
    };
    // "[Group] Title ..." or "... Title-GROUP"
    let group = if let Some(rest) = stem.strip_prefix('[') {
        rest.split_once(']').map(|(g, _)| g.trim().to_string())
    } else {
        stem.rsplit_once('-')
            .map(|(_, g)| g.trim())
            .filter(|g| !g.is_empty() && g.len() <= 20 && !g.contains(' ') && g.chars().all(|c| c.is_ascii_alphanumeric()) && !g.chars().all(|c| c.is_ascii_digit()))
            .filter(|g| !matches!(g.to_ascii_lowercase().as_str(), "dl" | "rip" | "web" | "ray" | "hd" | "sub" | "audio"))
            .map(String::from)
    };
    let disc = if has("bd") || has("bdmv") { Some("BluRay") } else { None };
    serde_json::json!({
        "codec": codec, "bits": bits, "hdr": hdr,
        "audio": audio, "channels": channels, "languages": langs, "subtitles": subs,
        "group": group, "container": ext, "disc": disc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use LibraryKind::*;

    fn p(path: &str, k: LibraryKind) -> Parsed {
        let parts: Vec<&str> = path.split('/').collect();
        parse(&parts, k).unwrap_or_else(|| panic!("no parse for {path}"))
    }
    fn movie(t: &str, y: Option<i32>) -> Parsed {
        Parsed::Movie { title: t.into(), year: y }
    }
    fn ep(s: &str, y: Option<i32>, se: i32, e: i32) -> Parsed {
        Parsed::Episode { show: s.into(), year: y, season: se, episode: e, episode_end: None }
    }

    #[test]
    fn tidy_film_folders() {
        assert_eq!(p("Heat (1995)/Heat (1995).mkv", Movies), movie("Heat", Some(1995)));
        assert_eq!(p("Heat (1995)/movie.mkv", Mixed), movie("Heat", Some(1995)));
        assert_eq!(p("The Matrix (1999) [1080p]/The.Matrix.1999.1080p.BluRay.x264.mkv", Movies), movie("The Matrix", Some(1999)));
    }

    #[test]
    fn messy_film_names() {
        assert_eq!(p("heat.1995.1080p.bluray.x264-grp.mkv", Mixed), movie("Heat", Some(1995)));
        assert_eq!(p("Blade.Runner.2049.2017.2160p.UHD.mkv", Movies), movie("Blade Runner 2049", Some(2017)));
        assert_eq!(p("2001.A.Space.Odyssey.1968.mkv", Movies), movie("2001 A Space Odyssey", Some(1968)));
        assert_eq!(p("Amelie 2001.mp4", Movies), movie("Amelie", Some(2001)));
        assert_eq!(p("Arrival.1080p.WEB-DL.mkv", Movies), movie("Arrival", None));
        assert_eq!(p("[YTS] Parasite (2019) [1080p].mp4", Movies), movie("Parasite", Some(2019)));
        assert_eq!(p("Films/Kill Bill Vol. 1 (2003)/Kill Bill Vol. 1 (2003) CD1.avi", Movies), movie("Kill Bill Vol. 1", Some(2003)));
        assert_eq!(p("Dune Part Two (2024)/Dune.Part.Two.2024.mkv", Movies), movie("Dune Part Two", Some(2024)));
    }

    #[test]
    fn tidy_show_folders() {
        assert_eq!(p("Severance/Season 1/S01E02.mkv", Tv), ep("Severance", None, 1, 2));
        assert_eq!(p("Severance (2022)/Season 01/Severance - S01E02 - Half Loop.mkv", Mixed), ep("Severance", Some(2022), 1, 2));
        assert_eq!(p("TV/The Office (US)/Season 2/05 - Halloween.mkv", Mixed), ep("The Office (US)", None, 2, 5));
        assert_eq!(p("Doctor Who/Specials/S00E01.mkv", Tv), ep("Doctor Who", None, 0, 1));
    }

    #[test]
    fn messy_show_names() {
        assert_eq!(p("severance.s01e03.1080p.web.h264-grp.mkv", Mixed), ep("Severance", None, 1, 3));
        assert_eq!(p("Downloads/The.Bear.S02E04.720p.mkv", Mixed), ep("The Bear", None, 2, 4));
        assert_eq!(p("Fargo 2x03.mp4", Mixed), ep("Fargo", None, 2, 3));
        assert_eq!(p("Shogun.2024.S01.1080p-GRP/Shogun.2024.S01E01.mkv", Mixed), ep("Shogun", Some(2024), 1, 1));
        let multi = p("Lost/Season 1/Lost - S01E01-E02 - Pilot.mkv", Tv);
        assert_eq!(multi, Parsed::Episode { show: "Lost".into(), year: None, season: 1, episode: 1, episode_end: Some(2) });
    }

    #[test]
    fn films_in_film_library_ignore_numbers() {
        assert_eq!(p("Ocean's Eleven (2001)/Ocean's Eleven (2001).mkv", Movies), movie("Ocean's Eleven", Some(2001)));
    }

    #[test]
    fn release_details() {
        let r = release("[Sokudo] Sailor Moon Crystal S03E03 [1080p BD][AV1][dual audio].mkv");
        assert_eq!(r["codec"], "AV1");
        assert_eq!(r["group"], "Sokudo");
        assert_eq!(r["languages"], "Dual audio");
        assert_eq!(r["container"], "MKV");
        assert_eq!(r["disc"], "BluRay");
        let r = release("Heat.1995.2160p.UHD.BluRay.x265.10bit.HDR.DTS-HD.MA.5.1-SWTYBLZ.mkv");
        assert_eq!(r["codec"], "HEVC");
        assert_eq!(r["hdr"], "HDR");
        assert_eq!(r["bits"], "10-bit");
        assert_eq!(r["audio"][0], "DTS-HD");
        assert_eq!(r["audio"].as_array().unwrap().len(), 1);
        assert_eq!(r["channels"], "5.1");
        assert_eq!(r["group"], "SWTYBLZ");
        let r = release("Dune (2021).mkv");
        assert!(r["group"].is_null() && r["codec"].is_null());
        let r = release("Show.S01E01.1080p.WEB-DL.DDP5.1.H.264-NTb.mkv");
        assert_eq!(r["audio"][0], "Dolby Digital+");
        assert_eq!(r["codec"], "H.264");
        assert_eq!(r["group"], "NTb");
    }

    #[test]
    fn helpers() {
        assert_eq!(resolution("x.2160p.mkv"), Some("4K"));
        assert_eq!(resolution("x.1080p.mkv"), Some("1080p"));
        assert_eq!(source("x.WEB-DL.mkv"), Some("WEB-DL"));
        assert!(skip_dir("Featurettes"));
        assert!(skip_dir("@eaDir"));
        assert_eq!(norm("Marvel's Agents of S.H.I.E.L.D."), "marvel s agents of s h i e l d");
        assert_eq!(is_season_dir("Season 03"), Some(3));
        assert_eq!(is_season_dir("Specials"), Some(0));
        assert!(is_video(Path::new("a.MKV")));
    }
}
