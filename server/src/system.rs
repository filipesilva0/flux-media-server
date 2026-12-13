//! What the Server page shows about the machine: disks, CPU, memory, network
//! and Flux's own recent log lines. Everything is read from the container's
//! /proc and /sys, so it is free and needs no extra tools.

use std::collections::VecDeque;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

// ---------------- disks ----------------

pub struct Space {
    pub total: u64,
    pub free: u64,
}

pub fn space(path: &Path) -> Option<Space> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let unit = if st.f_frsize > 0 { st.f_frsize } else { st.f_bsize } as u64;
    Some(Space { total: st.f_blocks as u64 * unit, free: st.f_bavail as u64 * unit })
}

/// Mount points from /proc/self/mounts, longest first.
fn mounts() -> Vec<String> {
    let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut m: Vec<String> = text
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|p| p.replace("\\040", " "))
        .collect();
    m.sort_by_key(|p| std::cmp::Reverse(p.len()));
    m.dedup();
    m
}

fn mount_of(path: &str, mounts: &[String]) -> String {
    mounts
        .iter()
        .find(|m| *m == "/" || path == m.as_str() || path.starts_with(&format!("{m}/")))
        .cloned()
        .unwrap_or_else(|| "/".into())
}

/// One entry per drive that holds a library or Flux's own data.
pub fn disks(libraries: &[(String, i64)], config_dir: &Path) -> Vec<Value> {
    let mounts = mounts();
    let mut out: Vec<(String, Vec<String>, i64, bool)> = Vec::new();
    let mut add = |path: &str, bytes: i64, is_config: bool| {
        let m = mount_of(path, &mounts);
        match out.iter_mut().find(|d| d.0 == m) {
            Some(d) => {
                if !is_config {
                    d.1.push(path.to_string());
                }
                d.2 += bytes;
                d.3 |= is_config;
            }
            None => out.push((m, if is_config { vec![] } else { vec![path.to_string()] }, bytes, is_config)),
        }
    };
    for (p, b) in libraries {
        add(p, *b, false);
    }
    add(&config_dir.to_string_lossy(), 0, true);
    out.into_iter()
        .filter_map(|(mount, libs, media, cfg)| {
            let probe = libs.first().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&mount));
            let s = space(&probe)?;
            Some(json!({
                "mount": mount, "libraries": libs, "flux_data": cfg,
                "total": s.total, "free": s.free, "media": media,
            }))
        })
        .collect()
}

// ---------------- CPU, memory, network ----------------

struct Sample {
    at: Instant,
    cpu_idle: u64,
    cpu_total: u64,
    rx: u64,
    tx: u64,
}

static LAST: Mutex<Option<Sample>> = Mutex::new(None);

fn read_sample() -> Sample {
    let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let nums: Vec<u64> = stat
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .filter_map(|n| n.parse().ok())
        .collect();
    let total: u64 = nums.iter().take(8).sum();
    let idle = nums.get(3).copied().unwrap_or(0) + nums.get(4).copied().unwrap_or(0);
    let (mut rx, mut tx) = (0, 0);
    for l in std::fs::read_to_string("/proc/net/dev").unwrap_or_default().lines().skip(2) {
        let Some((name, rest)) = l.split_once(':') else { continue };
        if name.trim() == "lo" {
            continue;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        rx += f.first().copied().unwrap_or(0);
        tx += f.get(8).copied().unwrap_or(0);
    }
    Sample { at: Instant::now(), cpu_idle: idle, cpu_total: total, rx, tx }
}

fn meminfo(key: &str, text: &str) -> Option<u64> {
    text.lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|n| n.parse::<u64>().ok())
        .map(|kb| kb * 1024)
}

fn cpu_name() -> Option<String> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    info.lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|n| n.replace("(R)", "").replace("(TM)", "").replace(" CPU", ""))
}

fn cpu_temp() -> Option<f64> {
    let dir = std::fs::read_dir("/sys/class/thermal").ok()?;
    dir.flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("temp")).ok())
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .map(|t| t / 1000.0)
        .filter(|t| *t > 0.0 && *t < 120.0)
        .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))))
}

/// Blocking: may wait a moment to measure CPU and network use.
pub fn live() -> Value {
    let mut last = LAST.lock().unwrap();
    let prev = match last.take() {
        Some(s) if s.at.elapsed() < Duration::from_secs(60) && s.at.elapsed() > Duration::from_millis(200) => s,
        _ => {
            let s = read_sample();
            std::thread::sleep(Duration::from_millis(300));
            s
        }
    };
    let now = read_sample();
    let secs = now.at.duration_since(prev.at).as_secs_f64().max(0.001);
    let dt = now.cpu_total.saturating_sub(prev.cpu_total);
    let cpu = if dt > 0 { 100.0 * (dt - now.cpu_idle.saturating_sub(prev.cpu_idle).min(dt)) as f64 / dt as f64 } else { 0.0 };
    let rx = now.rx.saturating_sub(prev.rx) as f64 * 8.0 / secs;
    let tx = now.tx.saturating_sub(prev.tx) as f64 * 8.0 / secs;
    *last = Some(now);
    drop(last);

    let mem = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let total = meminfo("MemTotal:", &mem);
    let avail = meminfo("MemAvailable:", &mem);
    let own = std::fs::read_to_string("/proc/self/status").ok().and_then(|s| meminfo("VmRSS:", &s));
    json!({
        "cpu": { "percent": (cpu * 10.0).round() / 10.0, "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
                 "name": cpu_name(), "temp": cpu_temp() },
        "memory": { "total": total, "used": total.zip(avail).map(|(t, a)| t.saturating_sub(a)), "flux": own },
        "gpu": Path::new("/dev/dri").is_dir(),
        "net": { "rx_bits": rx.round(), "tx_bits": tx.round() },
    })
}

// ---------------- recent log lines ----------------

static LOG: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());
const KEEP: usize = 200;

pub fn log_lines() -> Vec<Value> {
    LOG.lock().unwrap().iter().cloned().collect()
}

/// Keeps Flux's own info/warning lines in memory for the Server page.
pub struct Recent;

struct Msg(String);
impl Visit for Msg {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        }
    }
}

impl<S: Subscriber> Layer<S> for Recent {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let m = event.metadata();
        if *m.level() > Level::INFO || !m.target().starts_with("flux_server") {
            return;
        }
        let mut msg = Msg(String::new());
        event.record(&mut msg);
        let area = m.target().rsplit("::").next().unwrap_or("flux");
        let area = if area == "flux_server" { "server" } else { area };
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut log = LOG.lock().unwrap();
        if log.len() >= KEEP {
            log.pop_front();
        }
        log.push_back(json!({ "at": ts, "area": area, "warn": *m.level() == Level::WARN, "text": msg.0 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_mount_of_a_path() {
        let m = vec!["/ZimaOS-HDD".to_string(), "/DATA".to_string(), "/".to_string()];
        assert_eq!(mount_of("/ZimaOS-HDD/Media/Movies", &m), "/ZimaOS-HDD");
        assert_eq!(mount_of("/DATAX/x", &m), "/");
        assert_eq!(mount_of("/DATA", &m), "/DATA");
    }

    #[test]
    fn reads_free_space() {
        let s = space(Path::new("/")).unwrap();
        assert!(s.total > 0 && s.free <= s.total);
    }

    #[test]
    fn groups_libraries_by_drive() {
        let tmp = std::env::temp_dir();
        let a = tmp.join("a").to_string_lossy().into_owned();
        std::fs::create_dir_all(&a).unwrap();
        let d = disks(&[(a.clone(), 10)], &tmp);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0]["media"], 10);
        assert_eq!(d[0]["flux_data"], true);
    }
}
