//! Playback in the browser.
//!
//! The player asks `/api/play/{file}` what is inside a file (ffprobe), then picks one of:
//! - direct: the file as it is, with byte ranges, when the browser can open it;
//! - remux: ffmpeg copies the video into fragmented MP4 (and converts the audio if needed);
//! - transcode: ffmpeg converts the video to H.264 when the browser can't decode it.
//!
//! Remuxed and transcoded streams start at `?t=` seconds, so seeking asks for a new stream.
//! Subtitles are converted to WebVTT and drawn by the player itself.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
};

use axum::{
    body::Body,
    extract::{Path as UrlPath, Query, Request, State as St},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{io::AsyncReadExt, process::Command, sync::Semaphore};
use tower::ServiceExt;

use crate::api::State;

fn ffmpeg() -> String {
    std::env::var("FLUX_FFMPEG").unwrap_or_else(|_| "ffmpeg".into())
}
fn ffprobe() -> String {
    std::env::var("FLUX_FFPROBE").unwrap_or_else(|_| "ffprobe".into())
}

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

// ---------- probing ----------

type ProbeCache = Mutex<HashMap<(String, i64), Value>>;
fn probe_cache() -> &'static ProbeCache {
    static C: OnceLock<ProbeCache> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// ffprobe's view of a file, kept in memory until the file changes.
pub async fn probe(path: &str, mtime: i64) -> Result<Value, String> {
    let key = (path.to_string(), mtime);
    if let Some(v) = probe_cache().lock().unwrap().get(&key) {
        return Ok(v.clone());
    }
    let out = Command::new(ffprobe())
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters", "--"])
        .arg(path)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("Flux couldn't start ffprobe ({e}). Is ffmpeg installed?"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("").to_string();
        return Err(format!("ffprobe couldn't read this file. {why}").trim().to_string());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe answered in a way Flux didn't understand: {e}"))?;
    let mut c = probe_cache().lock().unwrap();
    if c.len() > 500 {
        c.clear();
    }
    c.insert(key, v.clone());
    Ok(v)
}

fn tag(s: &Value, k: &str) -> Option<String> {
    s["tags"].as_object().and_then(|t| {
        t.iter().find(|(name, _)| name.eq_ignore_ascii_case(k)).and_then(|(_, v)| v.as_str()).map(str::to_string)
    })
}
fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}
fn flag(s: &Value, k: &str) -> bool {
    s["disposition"][k].as_i64() == Some(1)
}

/// The codec string a browser's canPlayType understands, when there is one.
pub fn video_mime(s: &Value) -> Option<String> {
    let codec = s["codec_name"].as_str()?;
    let profile = s["profile"].as_str().unwrap_or("");
    let level = s["level"].as_i64().unwrap_or(0).max(0);
    let ten = s["pix_fmt"].as_str().map(|p| p.contains("10")).unwrap_or(false);
    Some(match codec {
        "h264" => {
            let p = match profile {
                "Baseline" => "4200",
                "Constrained Baseline" => "42E0",
                "Main" => "4D40",
                "Extended" => "5800",
                "High" | "" => "6400",
                "High 10" | "High 10 Intra" => "6E00",
                "High 4:2:2" | "High 4:2:2 Intra" => "7A00",
                _ => "F400",
            };
            format!("avc1.{p}{:02X}", if level == 0 { 40 } else { level })
        }
        "hevc" => {
            let main10 = profile.contains("10") || ten;
            format!("hvc1.{}.L{}.B0", if main10 { "2.4" } else { "1.6" }, if level == 0 { 120 } else { level })
        }
        "av1" => format!("av01.0.08M.{}", if ten { "10" } else { "08" }),
        "vp9" => if ten { "vp09.02.40.10".into() } else { "vp09.00.40.08".into() },
        "vp8" => "vp8".into(),
        _ => return None,
    })
}

pub fn audio_mime(codec: &str) -> Option<&'static str> {
    Some(match codec {
        "aac" => "mp4a.40.2",
        "mp3" => "mp4a.6B",
        "opus" => "opus",
        "flac" => "flac",
        "ac3" => "ac-3",
        "eac3" => "ec-3",
        "vorbis" => "vorbis",
        _ => return None,
    })
}

const TEXT_SUBS: &[&str] = &["subrip", "srt", "ass", "ssa", "webvtt", "mov_text", "text", "microdvd", "subviewer", "jacosub", "sami", "realtext"];
const SUB_EXTS: &[&str] = &["srt", "vtt", "ass", "ssa", "sub"];

fn hdr_kind(v: &Value) -> Option<&'static str> {
    let side = v["side_data_list"].as_array().cloned().unwrap_or_default();
    if side.iter().any(|d| d["side_data_type"].as_str().map(|t| t.contains("DOVI")).unwrap_or(false)) {
        return Some("Dolby Vision");
    }
    match v["color_transfer"].as_str() {
        Some("smpte2084") => Some("HDR10"),
        Some("arib-std-b67") => Some("HLG"),
        _ => None,
    }
}

/// Subtitle files beside a video: "Film.srt", "Film.en.srt", "Film.eng.forced.srt".
pub fn external_subs(video: &Path) -> Vec<(PathBuf, Option<String>, bool)> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem().map(|s| s.to_string_lossy().to_lowercase())) else { return vec![] };
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<(PathBuf, Option<String>, bool)> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().to_lowercase();
            let ext = p.extension()?.to_string_lossy().to_lowercase();
            if !SUB_EXTS.contains(&ext.as_str()) || !name.starts_with(&stem) {
                return None;
            }
            let middle = name[stem.len()..name.len() - ext.len() - 1].trim_matches(|c| c == '.' || c == '_' || c == '-' || c == ' ').to_string();
            let parts: Vec<&str> = middle.split(['.', '_', '-', ' ']).filter(|s| !s.is_empty()).collect();
            let forced = parts.contains(&"forced");
            let lang = parts.iter().find(|s| (2..=3).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphabetic()) && **s != "sdh").map(|s| s.to_string());
            Some((p, lang, forced))
        })
        .collect();
    out.sort();
    out
}

/// What the player needs to know about a file, from ffprobe's answer.
pub fn summary(raw: &Value, path: &Path) -> Value {
    let streams = raw["streams"].as_array().cloned().unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let fmt = raw["format"]["format_name"].as_str().unwrap_or("");
    let container = match ext.as_str() {
        "mp4" | "m4v" | "mov" => "mp4",
        "webm" => "webm",
        _ if fmt.starts_with("mov,mp4") => "mp4",
        _ => "other",
    };
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && !flag(s, "attached_pic"))
        .map(|v| {
            json!({
                "codec": v["codec_name"], "profile": v["profile"], "width": v["width"], "height": v["height"],
                "pix_fmt": v["pix_fmt"], "mime": video_mime(v), "hdr": hdr_kind(v),
            })
        });
    let audio: Vec<Value> = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .enumerate()
        .map(|(i, a)| {
            let codec = a["codec_name"].as_str().unwrap_or("");
            json!({
                "index": i, "codec": codec, "mime": audio_mime(codec), "channels": a["channels"],
                "lang": tag(a, "language"), "title": tag(a, "title"), "default": flag(a, "default"),
            })
        })
        .collect();
    let mut subs: Vec<Value> = streams
        .iter()
        .filter(|s| s["codec_type"] == "subtitle")
        .enumerate()
        .map(|(i, s)| {
            let codec = s["codec_name"].as_str().unwrap_or("");
            json!({
                "id": format!("i{i}"), "codec": codec, "text": TEXT_SUBS.contains(&codec),
                "lang": tag(s, "language"), "title": tag(s, "title"),
                "forced": flag(s, "forced") || tag(s, "title").map(|t| t.to_lowercase().contains("forced")).unwrap_or(false),
                "default": flag(s, "default"), "external": false,
            })
        })
        .collect();
    for (k, (p, lang, forced)) in external_subs(path).into_iter().enumerate() {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        subs.push(json!({
            "id": format!("e{k}"), "codec": ext, "text": ext != "sub", "lang": lang,
            "title": p.file_name().map(|n| n.to_string_lossy().into_owned()), "forced": forced, "default": false, "external": true,
        }));
    }
    let chapters: Vec<Value> = raw["chapters"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|c| json!({ "start": num(&c["start_time"]), "end": num(&c["end_time"]), "title": tag(c, "title") }))
        .collect();
    json!({
        "duration": num(&raw["format"]["duration"]),
        "bitrate": num(&raw["format"]["bit_rate"]),
        "container": container,
        "format": fmt,
        "video": video,
        "audio": audio,
        "subs": subs,
        "chapters": chapters,
    })
}

// ---------- capabilities ----------

/// Whether this ffmpeg can turn HDR into normal colours (zscale + tonemap).
async fn can_tonemap() -> bool {
    static C: tokio::sync::OnceCell<bool> = tokio::sync::OnceCell::const_new();
    *C.get_or_init(|| async {
        match Command::new(ffmpeg()).args(["-hide_banner", "-filters"]).stdin(Stdio::null()).output().await {
            Ok(o) => {
                let s = String::from_utf8_lossy(&o.stdout);
                s.contains(" zscale ") && s.contains(" tonemap ")
            }
            Err(_) => false,
        }
    })
    .await
}

// ---------- handlers ----------

/// GET /api/play/{file}: everything the player needs before it starts.
pub async fn info(St(s): St<State>, axum::Extension(me): crate::auth::Who, UrlPath(id): UrlPath<i64>) -> Response {
    let Some(f) = s.db.play_file(id) else { return err(StatusCode::NOT_FOUND, "That file is not on this server any more.") };
    let path = PathBuf::from(&f.path);
    if !path.exists() {
        return err(StatusCode::NOT_FOUND, &format!("Flux can't find {} right now. If it's on an external drive, check that the drive is connected.", f.path));
    }
    let raw = match probe(&f.path, f.mtime).await {
        Ok(v) => v,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    let media = summary(&raw, &path);
    let t = s.db.title(f.title_id, me.id).unwrap_or(Value::Null);
    let mut episode = Value::Null;
    let mut file = json!({ "id": f.id, "name": path.file_name().map(|n| n.to_string_lossy().into_owned()) });
    let pick = |list: &Value| list.as_array().and_then(|l| l.iter().find(|x| x["id"] == f.id).cloned());
    if let Some(x) = pick(&t["files"]) {
        file = x;
    }
    if let Some(eps) = t["episodes"].as_array() {
        for e in eps {
            if let Some(x) = pick(&e["files"]) {
                file = x;
                episode = json!({ "season": e["season"], "episode": e["episode"], "name": e["name"], "still": e["still"] });
            }
        }
    }
    if let Some(o) = file.as_object_mut() {
        o.remove("path");
    }
    let episodes = if f.episode_id.is_some() { Value::Array(s.db.episode_files(f.title_id, me.id)) } else { Value::Array(vec![]) };
    Json(json!({
        "file": file,
        "title": {
            "id": t["id"], "kind": t["kind"], "title": t["title"], "year": t["year"],
            "poster": t["poster"], "backdrop": t["backdrop"], "runtime": t["runtime"],
        },
        "episode": episode,
        "episodes": episodes,
        "media": media,
        "prefs": crate::api::prefs(&s.db),
        "tonemap": can_tonemap().await,
    }))
    .into_response()
}

/// GET /api/play/{file}/direct: the file itself, with byte ranges for seeking.
pub async fn direct(St(s): St<State>, UrlPath(id): UrlPath<i64>, req: Request) -> Response {
    let Some(f) = s.db.play_file(id) else { return err(StatusCode::NOT_FOUND, "That file is not on this server any more.") };
    match tower_http::services::ServeFile::new(&f.path).oneshot(req).await {
        Ok(r) => r.map(Body::new).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize, Default)]
pub struct StreamQ {
    /// Start at this many seconds.
    pub t: Option<f64>,
    /// Audio stream, counted among audio streams.
    pub audio: Option<usize>,
    /// "copy" keeps the video as it is; anything else converts it to H.264.
    pub video: Option<String>,
    /// 1 when the browser can play the audio as it is.
    pub acopy: Option<u8>,
    /// Draw this picture subtitle (counted among subtitle streams) into the video.
    pub burn: Option<usize>,
    /// Largest height when converting (default 1080).
    pub height: Option<u32>,
}

/// The ffmpeg arguments for a remuxed or transcoded stream.
pub fn stream_args(path: &str, q: &StreamQ, media: &Value, tonemap: bool) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"].iter().map(|s| s.to_string()).collect();
    let t = q.t.unwrap_or(0.0).max(0.0);
    if t > 0.0 {
        a.extend(["-ss".into(), format!("{t:.3}")]);
    }
    a.extend(["-i".into(), path.into()]);
    let copy = q.video.as_deref() == Some("copy") && q.burn.is_none();
    if copy {
        a.extend(["-map".into(), "0:v:0".into(), "-c:v".into(), "copy".into()]);
        if media["video"]["codec"] == "hevc" {
            a.extend(["-tag:v".into(), "hvc1".into()]);
        }
    } else {
        let h = q.height.unwrap_or(1080).clamp(240, 2160);
        let mut chain = vec![];
        if tonemap && media["video"]["hdr"].is_string() {
            chain.push("zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv".to_string());
        }
        chain.push(format!("scale=-2:'min({h},ih)'"));
        chain.push("format=yuv420p".into());
        let chain = chain.join(",");
        match q.burn {
            Some(n) => {
                a.extend([
                    "-filter_complex".into(),
                    format!("[0:v:0][0:s:{n}]overlay=eof_action=pass,{chain}[v]"),
                    "-map".into(),
                    "[v]".into(),
                ]);
            }
            None => a.extend(["-map".into(), "0:v:0".into(), "-vf".into(), chain]),
        }
        a.extend(
            ["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-maxrate", "16M", "-bufsize", "32M", "-profile:v", "high", "-g", "96"]
                .iter()
                .map(|s| s.to_string()),
        );
    }
    a.extend(["-map".into(), format!("0:a:{}?", q.audio.unwrap_or(0))]);
    if q.acopy == Some(1) {
        a.extend(["-c:a".into(), "copy".into()]);
    } else {
        a.extend(["-c:a".into(), "aac".into(), "-ac".into(), "2".into(), "-b:a".into(), "192k".into()]);
    }
    a.extend(
        [
            "-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1", "-max_muxing_queue_size", "4096",
            "-movflags", "+frag_keyframe+empty_moov+default_base_moof", "-frag_duration", "2000000", "-f", "mp4", "pipe:1",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    a
}

/// GET /api/play/{file}/stream: a remuxed or transcoded fragmented MP4 from `t` on.
pub async fn stream(St(s): St<State>, UrlPath(id): UrlPath<i64>, Query(q): Query<StreamQ>) -> Response {
    let Some(f) = s.db.play_file(id) else { return err(StatusCode::NOT_FOUND, "That file is not on this server any more.") };
    let media = match probe(&f.path, f.mtime).await {
        Ok(raw) => summary(&raw, Path::new(&f.path)),
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    let args = stream_args(&f.path, &q, &media, can_tonemap().await);
    let mut child = match Command::new(ffmpeg()).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn() {
        Ok(c) => c,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Flux couldn't start ffmpeg ({e}).")),
    };
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let what = if q.video.as_deref() == Some("copy") { "remux" } else { "transcode" };
    tracing::info!("playing {} ({what} from {:.0}s)", f.path, q.t.unwrap_or(0.0));
    // The stream ends when the browser lets go: ffmpeg then fails to write and stops.
    // The child is kept here so that it is also killed if it hangs.
    let body_stream = tokio_util::io::ReaderStream::with_capacity(stdout, 64 * 1024);
    let path = f.path.clone();
    tokio::spawn(async move {
        let mut log = String::new();
        let _ = stderr.read_to_string(&mut log).await;
        if let Ok(st) = child.wait().await {
            let log = log.trim();
            if !st.success() && !log.is_empty() && !log.contains("Broken pipe") && !log.contains("Error writing trailer") {
                tracing::warn!("ffmpeg stopped while playing {path}: {}", log.lines().last().unwrap_or(""));
            }
        }
    });
    Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(body_stream))
        .unwrap()
}

/// GET /api/play/{file}/subs/{id}: a subtitle as WebVTT ("i2" = third subtitle in the file, "e0" = first file beside it).
pub async fn subs(St(s): St<State>, UrlPath((id, sid)): UrlPath<(i64, String)>) -> Response {
    let Some(f) = s.db.play_file(id) else { return err(StatusCode::NOT_FOUND, "That file is not on this server any more.") };
    let sid = sid.trim_end_matches(".vtt").to_string();
    let (src, map): (PathBuf, Option<String>) = if let Some(n) = sid.strip_prefix('i').and_then(|n| n.parse::<usize>().ok()) {
        (PathBuf::from(&f.path), Some(format!("0:s:{n}")))
    } else if let Some(k) = sid.strip_prefix('e').and_then(|n| n.parse::<usize>().ok()) {
        match external_subs(Path::new(&f.path)).into_iter().nth(k) {
            Some((p, _, _)) => (p, None),
            None => return err(StatusCode::NOT_FOUND, "That subtitle file is gone."),
        }
    } else {
        return err(StatusCode::BAD_REQUEST, "Unknown subtitle.");
    };
    let mtime = std::fs::metadata(&src).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let cache = s.config_dir.join("cache").join("subs").join(format!("{}-{}-{}.vtt", f.id, mtime, sid));
    if let Ok(b) = tokio::fs::read(&cache).await {
        return vtt(b);
    }
    let run = |charenc: Option<&str>| {
        let mut c = Command::new(ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if let Some(e) = charenc {
            c.args(["-sub_charenc", e]);
        }
        c.arg("-i").arg(&src);
        if let Some(m) = &map {
            c.args(["-map", m]);
        }
        c.args(["-c:s", "webvtt", "-f", "webvtt", "pipe:1"]).stdin(Stdio::null()).kill_on_drop(true);
        c
    };
    let mut out = run(None).output().await;
    if map.is_none() && out.as_ref().map(|o| !o.status.success()).unwrap_or(false) {
        // Older subtitle files are often not UTF-8.
        out = run(Some("CP1252")).output().await;
    }
    match out {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => {
            if let Some(dir) = cache.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
                let _ = tokio::fs::write(&cache, &o.stdout).await;
            }
            vtt(o.stdout)
        }
        Ok(o) => err(StatusCode::UNPROCESSABLE_ENTITY, &format!("Flux couldn't read that subtitle. {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("")).trim()),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Flux couldn't start ffmpeg ({e}).")),
    }
}

fn vtt(b: Vec<u8>) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, "text/vtt; charset=utf-8")
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .body(Body::from(b))
        .unwrap()
}

#[derive(Deserialize)]
pub struct FrameQ {
    pub t: f64,
}

/// GET /api/play/{file}/frame?t=: a small picture of the video at `t`, for the seek bar and chapters.
pub async fn frame(St(s): St<State>, UrlPath(id): UrlPath<i64>, Query(q): Query<FrameQ>) -> Response {
    static LIMIT: Semaphore = Semaphore::const_new(2);
    let Some(f) = s.db.play_file(id) else { return err(StatusCode::NOT_FOUND, "That file is not on this server any more.") };
    let _permit = LIMIT.acquire().await;
    let t = (q.t.max(0.0) / 2.0).round() * 2.0;
    let out = Command::new(ffmpeg())
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-skip_frame", "nokey", "-ss", &format!("{t:.0}"), "-i"])
        .arg(&f.path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "6", "-f", "image2", "-c:v", "mjpeg", "pipe:1"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => Response::builder()
            .header(header::CONTENT_TYPE, "image/jpeg")
            .header(header::CACHE_CONTROL, "private, max-age=86400")
            .body(Body::from(o.stdout))
            .unwrap(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

#[derive(Deserialize)]
pub struct Progress {
    pub position: f64,
    pub duration: f64,
    pub watched: Option<bool>,
}

/// PUT or POST /api/progress/{file}: where playback is. POST is for navigator.sendBeacon on the way out.
pub async fn save_progress(St(s): St<State>, axum::Extension(me): crate::auth::Who, UrlPath(id): UrlPath<i64>, body: axum::body::Bytes) -> Response {
    let Ok(p) = serde_json::from_slice::<Progress>(&body) else { return err(StatusCode::BAD_REQUEST, "Send position and duration in seconds.") };
    if !p.position.is_finite() || !p.duration.is_finite() || s.db.play_file(id).is_none() {
        return err(StatusCode::BAD_REQUEST, "That isn't a file or a position Flux knows.");
    }
    s.db.save_progress(me.id, id, p.position, p.duration, p.watched);
    StatusCode::NO_CONTENT.into_response()
}

/// GET /api/continue: the Continue watching row.
pub async fn continue_watching(St(s): St<State>, axum::Extension(me): crate::auth::Who) -> Json<Value> {
    Json(Value::Array(s.db.continue_watching(me.id, 20)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have_ffmpeg() -> bool {
        std::process::Command::new(ffmpeg()).arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
    }

    #[test]
    fn codec_strings_for_the_browser() {
        let h264 = json!({"codec_name": "h264", "profile": "High", "level": 41, "pix_fmt": "yuv420p"});
        assert_eq!(video_mime(&h264).unwrap(), "avc1.640029");
        let hevc10 = json!({"codec_name": "hevc", "profile": "Main 10", "level": 153, "pix_fmt": "yuv420p10le"});
        assert_eq!(video_mime(&hevc10).unwrap(), "hvc1.2.4.L153.B0");
        assert!(video_mime(&json!({"codec_name": "mpeg2video"})).is_none());
        assert_eq!(audio_mime("eac3"), Some("ec-3"));
        assert_eq!(audio_mime("dts"), None);
    }

    #[test]
    fn subtitle_files_beside_the_video_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let v = dir.path().join("Heat (1995).mkv");
        for n in ["Heat (1995).mkv", "Heat (1995).en.srt", "Heat (1995).por.forced.srt", "Heat (1995).srt", "Other.srt", "Heat (1995).nfo"] {
            std::fs::write(dir.path().join(n), "x").unwrap();
        }
        let subs = external_subs(&v);
        assert_eq!(subs.len(), 3);
        assert_eq!(subs[0].1.as_deref(), Some("en"));
        assert_eq!(subs[1].1.as_deref(), Some("por"));
        assert!(subs[1].2);
        assert_eq!(subs[2].1, None);
    }

    #[test]
    fn stream_arguments() {
        let media = json!({"video": {"codec": "hevc", "hdr": "HDR10"}});
        let q = StreamQ { t: Some(90.0), audio: Some(1), video: Some("copy".into()), acopy: Some(1), ..Default::default() };
        let a = stream_args("/m/a.mkv", &q, &media, true).join(" ");
        assert!(a.contains("-ss 90.000 -i /m/a.mkv -map 0:v:0 -c:v copy -tag:v hvc1 -map 0:a:1? -c:a copy"), "{a}");
        let q = StreamQ { burn: Some(2), video: Some("copy".into()), ..Default::default() };
        let a = stream_args("/m/a.mkv", &q, &media, true).join(" ");
        assert!(a.contains("[0:v:0][0:s:2]overlay"), "{a}");
        assert!(a.contains("tonemap"), "{a}");
        assert!(a.contains("libx264") && a.contains("-c:a aac"), "{a}");
    }

    /// Make a small MKV with H.264 video, two audio tracks and a subtitle, then probe and stream it.
    #[tokio::test]
    async fn probe_and_stream_a_real_file() {
        if !have_ffmpeg() {
            eprintln!("ffmpeg not installed, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let srt = dir.path().join("in.srt");
        std::fs::write(&srt, "1\n00:00:00,500 --> 00:00:01,500\nHello there\n").unwrap();
        let mkv = dir.path().join("Clip (2020).mkv");
        let ok = std::process::Command::new(ffmpeg())
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=24:duration=3", "-f", "lavfi", "-i", "sine=duration=3", "-f", "lavfi", "-i", "sine=frequency=600:duration=3", "-i"])
            .arg(&srt)
            .args(["-map", "0", "-map", "1", "-map", "2", "-map", "3", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-c:s", "srt", "-metadata:s:a:1", "language=por", "-metadata:s:s:0", "language=eng"])
            .arg(&mkv)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let raw = probe(mkv.to_str().unwrap(), 1).await.unwrap();
        let m = summary(&raw, &mkv);
        assert_eq!(m["container"], "other");
        assert_eq!(m["video"]["codec"], "h264");
        assert_eq!(m["audio"].as_array().unwrap().len(), 2);
        assert_eq!(m["audio"][1]["lang"], "por");
        assert_eq!(m["subs"][0]["lang"], "eng");
        assert_eq!(m["subs"][0]["text"], true);
        assert!(m["duration"].as_f64().unwrap() > 2.5);

        // Remux from 1 s and check the output is MP4.
        let q = StreamQ { t: Some(1.0), audio: Some(1), video: Some("copy".into()), acopy: Some(1), ..Default::default() };
        let out = std::process::Command::new(ffmpeg()).args(stream_args(mkv.to_str().unwrap(), &q, &m, false)).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(&out.stdout[4..8], b"ftyp");
    }
}
