//! Session log, truncated on every start. Shareable: passwords and share codes are never written,
//! and `line` masks long id-like digit runs to a stable token.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();
static STEM: OnceLock<(String, Option<File>)> = OnceLock::new();
static REPEATS: Mutex<Repeats> = Mutex::new(Repeats::new());
/// Unix milliseconds minus uptime milliseconds: maps a line's uptime to the real time. The uptime
/// clock stops while the computer sleeps (Linux, macOS), so the log writes the real time again
/// when the two drift apart.
static CLOCK_OFFSET: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
const CLOCK_DRIFT_MS: i64 = 30_000;

pub fn log_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "porthole").map(|d| d.config_dir().to_path_buf())
}

pub fn uptime_secs() -> u64 {
    START.get().map_or(0, |s| s.elapsed().as_secs())
}

/// The log's first line, which names the build; a report's file is named after it.
pub fn header() -> String {
    format!(
        "porthole {} ({} {}) on {}",
        env!("CARGO_PKG_VERSION"),
        env!("PORTHOLE_GIT_HASH"),
        env!("PORTHOLE_BUILD_TIME"),
        std::env::consts::OS,
    )
}

pub fn path() -> Option<PathBuf> {
    LOG_PATH.get().cloned()
}

fn stem() -> &'static str {
    STEM.get().map_or("porthole", |(s, _)| s.as_str())
}

/// A second Porthole on this PC gets its own log instead of truncating the first one's.
fn claim_stem(dir: &std::path::Path) -> (String, Option<File>) {
    for n in 1..=8 {
        let stem = if n == 1 { "porthole".to_string() } else { format!("porthole-{n}") };
        let Ok(lock) = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("{stem}.lock"))) else {
            break;
        };
        if lock.try_lock().is_ok() {
            return (stem, Some(lock));
        }
    }
    ("porthole".to_string(), None)
}

/// What a log costs in memory at every start, to look for a crash, and while the log window holds it. A
/// long session's log can run to gigabytes, so neither may load the whole of one.
const CRASH_SCAN: u64 = 16 * 1024 * 1024;
const LOG_WINDOW: u64 = 512 * 1024;
/// A library that repeats itself can write without end, and nothing else stops a log filling a disk.
const LOG_MAX: u64 = 256 * 1024 * 1024;
const LOG_KEEP: u64 = 1024 * 1024;
static LOG_WRITTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn prev_path() -> Option<PathBuf> {
    let p = log_dir()?.join(format!("{}.log.1", stem()));
    p.is_file().then_some(p)
}

/// A file of this run's own beside the log: no other running Porthole has it, so one found at start
/// was left by a run that ended.
pub fn instance_file(suffix: &str) -> Option<PathBuf> {
    Some(log_dir()?.join(format!("{}.{suffix}", stem())))
}

/// The newest snapshot of this run, kept for a crash report; see memwatch.
pub fn state_path() -> Option<PathBuf> {
    Some(log_dir()?.join(format!("{}.state", stem())))
}

/// The previous run's last snapshot, to go on top of its log.
pub fn prev_state() -> Option<String> {
    std::fs::read_to_string(log_dir()?.join(format!("{}.state.1", stem()))).ok().filter(|s| !s.trim().is_empty())
}

pub fn read_previous() -> Option<String> {
    let p = prev_path()?;
    Some(porthole_report::read_log_text(&p, LOG_WINDOW).unwrap_or_else(|e| format!("(could not read previous log: {e})")))
}

/// Called at process start for every mode, so an early-startup panic still lands.
pub fn init() {
    let _ = START.set(Instant::now());
    let Some(dir) = log_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    porthole_report::set_state_dir(&dir);
    let stem = &STEM.get_or_init(|| claim_stem(&dir)).0;
    let path = dir.join(format!("{stem}.log"));
    // Keep the previous session's log (moved aside before truncating) so a crash can still be reported next launch.
    let _ = std::fs::rename(&path, dir.join(format!("{stem}.log.1")));
    // Its last snapshot goes with it, and one from a run before that never stands in for it.
    let kept = dir.join(format!("{stem}.state.1"));
    let _ = std::fs::remove_file(&kept);
    let _ = std::fs::rename(dir.join(format!("{stem}.state")), kept);
    let Ok(file) = OpenOptions::new().create(true).write(true).truncate(true).open(&path) else {
        return;
    };
    let _ = LOG.set(Mutex::new(file));
    let _ = LOG_PATH.set(path);
    install_crash_handler();
    // Chain the default hook, not replace it, so a CLI user still sees the panic on their terminal
    // (in the GUI stderr is folded into the log, so it lands there too).
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A lost GPU device / OOM makes wgpu hard-panic in Surface::present, but vendored iced_wgpu
        // catches it and keeps the app running, so it is recoverable: note it WITHOUT the "PANIC:"
        // marker take_previous_crash keys off, and skip the default hook.
        let lower = info.to_string().to_lowercase();
        if lower.contains("device is lost") || lower.contains("out of memory") {
            line("GPU renderer lost during present; caught and kept running (renderer frozen until restart)");
            return;
        }
        // A GPU backend that cannot run here hard-panics from inside wgpu: not a bug we can fix, so
        // record it WITHOUT the "PANIC:" marker; the next start offers software rendering.
        let from_wgpu = lower.contains("wgpu")
            || lower.contains("surface::present")
            || lower.contains("create_render_pipeline")
            || info.location().is_some_and(|l| l.file().contains("wgpu"));
        if from_wgpu {
            line(&format!("GPU CRASH: {info}"));
            log_backtrace();
            default(info);
            return;
        }
        line(&format!("PANIC: {info}"));
        log_backtrace();
        crate::memwatch::keep_at_panic();
        default(info);
    }));
    line(&header());
    let now = unix_ms();
    CLOCK_OFFSET.store(now - uptime_ms(), std::sync::atomic::Ordering::Relaxed);
    line(&format!("started: {}", clock_text(now)));
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn uptime_ms() -> i64 {
    START.get().map_or(0, |s| s.elapsed().as_millis() as i64)
}

fn clock_text(unix_ms: i64) -> String {
    let secs = (unix_ms / 1000).max(0) as u64;
    let (y, mo, d, h, mi, s) = porthole_report::civil_utc(secs);
    format!("unix {secs} ({y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC)")
}

/// The real time again, when the uptime clock no longer maps to it.
fn clock_moved(now_ms: i64, uptime_ms: i64) -> Option<String> {
    let offset = CLOCK_OFFSET.load(std::sync::atomic::Ordering::Relaxed);
    if offset == i64::MIN || (now_ms - uptime_ms - offset).abs() <= CLOCK_DRIFT_MS {
        return None;
    }
    CLOCK_OFFSET.store(now_ms - uptime_ms, std::sync::atomic::Ordering::Relaxed);
    Some(format!("clock: {} (resynced)", clock_text(now_ms)))
}

/// Up to 3.1.1 any panic that mentioned wgpu left this behind, and every later start used software
/// rendering whatever Settings said, with no way back in the app.
pub fn drop_old_gpu_fallback() {
    let Some(p) = log_dir().map(|d| d.join("gpu-fallback")) else { return };
    if std::fs::remove_file(p).is_ok() {
        line("render backend: dropped an older version's software-rendering pin");
    }
}

/// The renderer Automatic picked, until it has drawn a frame: a driver that kills the process
/// before then leaves this behind, and the next start skips that renderer instead of dying the same way.
fn probe_marker() -> Option<std::path::PathBuf> {
    let (slot, lock) = STEM.get()?;
    lock.as_ref()?;
    Some(probe_path(&log_dir()?, slot))
}

fn probe_path(dir: &std::path::Path, slot: &str) -> PathBuf {
    if slot == "porthole" { dir.join("render-probe") } else { dir.join(format!("render-probe-{slot}")) }
}

const GPU_BACKENDS: [&str; 4] = ["vulkan", "dx12", "gl", "metal"];

fn failed_path(dir: &std::path::Path, name: &str) -> PathBuf {
    dir.join(format!("render-probe-failed-{name}"))
}

fn notice_path(dir: &std::path::Path, name: &str) -> PathBuf {
    dir.join(format!("render-probe-notified-{name}"))
}

fn record_failure(dir: &std::path::Path, name: &str) {
    if GPU_BACKENDS.contains(&name) {
        let _ = File::create_new(failed_path(dir, name));
    }
}

pub fn renderer_failed(name: &str) {
    if let Some(dir) = log_dir() {
        record_failure(&dir, name);
    }
}

pub fn renderer_device_lost() {
    if let Some(name) = CHOSEN_RENDERER.get() {
        renderer_failed(name);
    }
}

fn recover_probes(dir: &std::path::Path, probe: Option<&std::path::Path>) -> Vec<String> {
    let legacy = dir.join("render-probe-crashed");
    if probe == Some(dir.join("render-probe").as_path()) && let Ok(names) = std::fs::read_to_string(&legacy) {
        for name in names.lines().filter(|n| GPU_BACKENDS.contains(n)) {
            record_failure(dir, name);
        }
        let _ = std::fs::remove_file(legacy);
    }
    if let Some(probe) = probe && let Ok(name) = std::fs::read_to_string(probe) {
        let name = name.trim();
        line(&format!("render backend {name}: previous startup probe was interrupted"));
        record_failure(dir, name);
        let _ = std::fs::remove_file(probe);
    }
    GPU_BACKENDS.into_iter().filter(|n| failed_path(dir, n).is_file()).map(str::to_owned).collect()
}

pub fn renderers_that_crashed() -> Vec<String> {
    let Some(dir) = log_dir() else { return Vec::new() };
    recover_probes(&dir, probe_marker().as_deref())
}

static SKIPPED_RENDERERS: OnceLock<Vec<String>> = OnceLock::new();

pub fn take_skipped_renderers() -> Vec<&'static str> {
    let Some(dir) = log_dir() else { return Vec::new() };
    SKIPPED_RENDERERS.get().into_iter().flatten()
        .filter(|name| File::create_new(notice_path(&dir, name)).is_ok()).map(String::as_str).collect()
}

pub fn renderers_skipped(list: Vec<String>) {
    let _ = SKIPPED_RENDERERS.set(list);
}

static CHOSEN_RENDERER: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
static RENDERER_DREW: AtomicBool = AtomicBool::new(false);

/// Only single, known GPU backends can be attributed a device loss.
pub fn renderer_chosen(name: &str) {
    if let Some(&known) = GPU_BACKENDS.iter().find(|&&known| known == name) {
        let _ = CHOSEN_RENDERER.set(known);
    }
}

/// A window is opening: until the renderer's first frame is on screen, a start that dies is put on
/// the renderer. Not before, so a start in the tray that Windows shuts down blames nothing.
pub fn window_opening() {
    if !RENDERER_DREW.load(Ordering::Relaxed) && let Some(name) = CHOSEN_RENDERER.get() {
        #[cfg(unix)]
        if let Some(path) = probe_marker().and_then(|p| std::ffi::CString::new(p.into_os_string().into_encoded_bytes()).ok()) {
            let _ = PROBE_MARKER_C.set(path);
        }
        probing_renderer(Some(name));
    }
}

/// For the signal handler, which must not allocate.
#[cfg(unix)]
static PROBE_MARKER_C: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();

/// A start that dies inside Steam's own libraries before the first frame says nothing about the
/// renderer: one player's four quick restarts would have stepped down to software rendering.
fn steam_library(name: &[u8]) -> bool {
    [&b"steam_api"[..], b"steamclient", b"steamnetworkingsockets", b"steamwebrtc"]
        .iter()
        .any(|lib| name.windows(lib.len()).any(|w| w.eq_ignore_ascii_case(lib)))
}

pub fn renderer_drew() {
    RENDERER_DREW.store(true, Ordering::Relaxed);
    probing_renderer(None);
}

/// The renderer started but could not take the window, so iced drew in software: the next start
/// tries the next one.
pub fn renderer_cannot_draw(reason: &str) {
    RENDERER_DREW.store(true, Ordering::Relaxed);
    probing_renderer(None);
    let Some(name) = CHOSEN_RENDERER.get() else {
        line(&format!("render backend: could not draw the window, software rendering instead ({reason})"));
        return;
    };
    line(&format!("render backend {name}: could not draw the window, software rendering instead; the next start skips it ({reason})"));
    renderer_failed(name);
}

pub fn probing_renderer(name: Option<&str>) {
    let Some(p) = probe_marker() else { return };
    let _ = match name {
        Some(name) => std::fs::write(p, name),
        None => std::fs::remove_file(p),
    };
}

/// Any choice in Settings, Automatic included, tries every renderer again.
pub fn clear_renderer_crashes() {
    if let Some(dir) = log_dir() {
        let _ = std::fs::remove_file(dir.join("render-probe-crashed"));
        for name in GPU_BACKENDS { clear_failure(&dir, name); }
    }
}

fn clear_failure(dir: &std::path::Path, name: &str) {
    let _ = std::fs::remove_file(failed_path(dir, name));
    let _ = std::fs::remove_file(notice_path(dir, name));
}

/// A HANDLED failure produces no crash report; the next launch reads this and offers to send one.
fn steam_init_failure_marker() -> Option<std::path::PathBuf> {
    log_dir().map(|d| d.join("steam-init-failure"))
}

/// Stamps version/platform/time so the report is self-describing even after an upgrade.
pub fn note_steam_init_failure(iface: &str) {
    let Some(p) = steam_init_failure_marker() else { return };
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let record = format!(
        "interface={iface}\nversion={}\nplatform={}\nwhen={when}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
    );
    let _ = std::fs::write(p, record);
}

/// The caller clears it once it has prompted, so it surfaces once per failure.
pub fn steam_init_failure() -> Option<String> {
    let p = steam_init_failure_marker()?;
    std::fs::read_to_string(p).ok().filter(|s| !s.trim().is_empty())
}

pub fn clear_steam_init_failure() {
    if let Some(p) = steam_init_failure_marker() {
        let _ = std::fs::remove_file(p);
    }
}

fn gpu_crash_offer_marker() -> Option<std::path::PathBuf> {
    log_dir().map(|d| d.join("gpu-crash-offer"))
}

/// Once per graphics crash: true the first time it is asked after one.
pub fn take_gpu_crash_offer() -> bool {
    gpu_crash_offer_marker().is_some_and(|p| std::fs::remove_file(p).is_ok())
}

#[derive(Debug, PartialEq, Eq)]
enum CrashKind {
    Ours,
    /// A native fault inside the renderer or a graphics driver: software rendering avoids it.
    Graphics,
    /// The system ran out of memory or kernel resources while Porthole's own use stayed flat.
    System,
}

/// Renderer crates and the graphics drivers and runtimes they call into.
const GRAPHICS_MODULES: [&str; 22] = [
    "wgpu", "iced_wgpu", "glyphon", "d3d12", "dxgi", "nvwgf2um", "nvd3dum", "nvoglv", "nvvulkan", "amdxc",
    "atidxx", "atiumd", "amdvlk", "igd10", "igd12", "igxelpicd", "vulkan-1", "libvulkan", "libnvidia",
    "radeonsi", "libGLX", "AGXMetal",
];

/// Out-of-memory and kernel-pool exhaustion as Rust prints them.
const SYSTEM_EXHAUSTION: [&str; 6] = [
    "code: 1450,", // ERROR_NO_SYSTEM_RESOURCES
    "code: 1455,", // ERROR_COMMITMENT_LIMIT
    "kind: OutOfMemory",
    "memory allocation of",
    "os error 1450",
    "os error 1455",
];

fn classify_crash(log: &str) -> CrashKind {
    if let Some(at) = log.find("NATIVE CRASH") {
        // The faulting instruction and its nearest callers decide; deeper frames are always the event loop.
        let head: Vec<&str> = log[at..].lines().skip(1).filter(|l| l.contains('+')).take(4).collect();
        if head.iter().any(|l| GRAPHICS_MODULES.iter().any(|m| l.contains(m))) {
            return CrashKind::Graphics;
        }
        return CrashKind::Ours;
    }
    if SYSTEM_EXHAUSTION.iter().any(|m| log.contains(m)) && own_use_steady(log) {
        return CrashKind::System;
    }
    CrashKind::Ours
}

/// No climb in the periodic resource samples: a leak of ours would show here first.
fn own_use_steady(log: &str) -> bool {
    let sample = |key: &str| -> Vec<u64> {
        log.lines()
            .filter(|l| l.contains("resources:"))
            .filter_map(|l| l.split_whitespace().find_map(|w| w.strip_prefix(key)))
            .filter_map(|v| v.trim_end_matches("MB").parse().ok())
            .collect()
    };
    let rss = sample("rss=");
    let handles: Vec<u64> = [sample("handles="), sample("fds=")].concat();
    rss.iter().all(|mb| *mb < 1024) && handles.iter().all(|n| *n < 10_000)
}

/// The startup selection in this instance’s own log, present even in a truncated crash report.
fn logged_backend(log: &str) -> Option<&str> {
    let selection = log.lines().find_map(|line| {
        let (timestamp, message) = line.strip_prefix('[')?.split_once("] ")?;
        timestamp.trim().parse::<f64>().ok()?;
        message.strip_prefix("render backend: ")
    })?;
    let name = selection.split_whitespace().next()?;
    GPU_BACKENDS.contains(&name).then_some(name)
}

/// A crash marker opens its line (after the time stamp); the same words inside a line are someone's
/// text, a player's name for one, and no crash.
fn has_marker(log: &str, marker: &str) -> bool {
    log.lines().any(|line| {
        let line = line.trim_start();
        let rest = line.strip_prefix('[').and_then(|l| l.split_once("] ")).map_or(line, |(_, rest)| rest);
        rest.starts_with(marker)
    })
}

/// The previous run's log when that run crashed in our own code, moved out of the rotation so it
/// is offered once and a fresh rotation can't overwrite it. Call once at startup, after init().
pub fn take_previous_crash() -> Option<PathBuf> {
    let dir = log_dir()?;
    let prev = dir.join(format!("{}.log.1", stem()));
    let content = porthole_report::read_log_text(&prev, CRASH_SCAN).ok()?;
    let gpu = has_marker(&content, "GPU CRASH");
    if !(gpu || has_marker(&content, "NATIVE CRASH") || has_marker(&content, "PANIC:")) {
        return None;
    }
    let crash = dir.join(format!("{}.log.crash", stem()));
    std::fs::rename(&prev, &crash).ok()?;
    let beside = porthole_report::snapshot_beside(&crash);
    let _ = std::fs::remove_file(&beside);
    let _ = std::fs::rename(dir.join(format!("{}.state.1", stem())), beside);
    // A GPU-backend crash gets the software-rendering offer, not a report the user cannot act on.
    match if gpu { CrashKind::Graphics } else { classify_crash(&content) } {
        CrashKind::Ours => {
            if has_marker(&content, "PANIC:") && !has_marker(&content, "NATIVE CRASH") {
                probing_renderer(None);
            }
            Some(crash)
        }
        CrashKind::Graphics => {
            let probe = probe_marker().and_then(|path| std::fs::read_to_string(path).ok());
            if let Some(name) = probe.as_deref().map(str::trim).filter(|n| GPU_BACKENDS.contains(n))
                .or_else(|| logged_backend(&content))
            {
                record_failure(&dir, name);
                line(&format!("previous run crashed in graphics code; Automatic will skip {name}"));
                return None;
            }
            line("previous run crashed in graphics code with no identified GPU backend; offering software rendering");
            if let Some(p) = gpu_crash_offer_marker() {
                let _ = std::fs::write(p, b"");
            }
            None
        }
        CrashKind::System => {
            probing_renderer(None);
            line("previous run stopped because the system ran out of resources, with Porthole's own use steady; not reported");
            None
        }
    }
}

/// The window's crash prompt: a fresh process in crash-report mode survives whatever killed us,
/// since `--crash-report` runs before any GPU/Steam init.
#[cfg(feature = "gui")]
pub fn report_previous_crash(choice: crate::config::ReportCrashes) {
    use crate::config::ReportCrashes;
    let Some(crash) = take_previous_crash() else { return };
    match choice {
        ReportCrashes::Never => {}
        ReportCrashes::Always => {
            std::thread::spawn(move || match porthole_report::send_only(&crash) {
                Ok(()) => line("previous crash report sent"),
                Err(_) => line("previous crash report could not be sent"),
            });
        }
        ReportCrashes::Ask => {
            let Ok(exe) = crate::exe::own_exe() else { return };
            // On the host when we are in a Steam Linux Runtime container: 4.0 has no zenity for
            // the prompt, and the host has the one this ran with before.
            let _ = crate::hostside::command(exe).arg("--crash-report").arg(&crash).spawn();
        }
    }
}

// A panic backtrace, written through the normal `line` path since the process is still healthy at
// panic time. On non-Windows an unstripped build lets std symbolicate in-process; on Windows the
// .pdb is kept separately (not shipped), so frames are logged as module+offset to resolve offline.
#[cfg(not(windows))]
fn log_backtrace() {
    line(&format!("backtrace:\n{}", std::backtrace::Backtrace::force_capture()));
    // Also log module+offset frames the reporter maps via porthole.sym, so a SHIPPED (stripped)
    // Linux build reports as readably as Windows (redundant on an unstripped dev build).
    #[cfg(target_os = "linux")]
    {
        let fd = LOG_FD.load(std::sync::atomic::Ordering::SeqCst);
        if fd >= 0 {
            // SAFETY: our own log fd; write_frames reads only unwind/loader metadata.
            unsafe { write_frames(fd) };
        }
    }
}

#[cfg(windows)]
fn log_backtrace() {
    line("backtrace (module+offset, resolved offline against this build's .pdb):");
    let mut frames = [core::ptr::null_mut::<core::ffi::c_void>(); 62];
    // SAFETY: writes only into `frames`, bounded by the slice length passed as count.
    let n = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(
            0,
            frames.len() as u32,
            frames.as_mut_ptr(),
            core::ptr::null_mut(),
        )
    };
    for frame in &frames[..n as usize] {
        let addr = *frame as usize;
        // SAFETY: module_offset only reads loader metadata for the given address.
        match unsafe { module_offset(addr) } {
            Some((name, off)) => line(&format!("  {name}+0x{off:X}")),
            None => line(&format!("  0x{addr:X}")),
        }
    }
}

/// GUI only: CLI stdout is the program's interface.
pub fn enable_gui_capture() {
    // Only when a log exists to route to - otherwise we would swallow that output.
    if LOG.get().is_some() {
        redirect_std();
    }
}

/// Steam/lobby ids are 17 digits. The same value maps to the same token so events still correlate.
pub(crate) fn redact(msg: &str) -> std::borrow::Cow<'_, str> {
    let b = msg.as_bytes();
    // Fast path: nothing long enough to be an id.
    let mut run = 0usize;
    let mut has = false;
    for &c in b {
        run = if c.is_ascii_digit() { run + 1 } else { 0 };
        if run >= 15 {
            has = true;
            break;
        }
    }
    if !has {
        return std::borrow::Cow::Borrowed(msg);
    }
    let mut out = String::with_capacity(msg.len());
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let s = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i - s >= 15 {
                // FNV-1a short token: stable per id, but not the id.
                let mut h: u32 = 0x811c_9dc5;
                for &c in &b[s..i] {
                    h ^= c as u32;
                    h = h.wrapping_mul(0x0100_0193);
                }
                out.push_str(&format!("id#{:04x}", h & 0xffff));
            } else {
                out.push_str(&msg[s..i]);
            }
        } else {
            let s = i;
            // Non-digit bytes (incl. UTF-8 multibyte) copy verbatim; slice boundaries land on ASCII-digit positions, so they are valid.
            while i < b.len() && !b[i].is_ascii_digit() {
                i += 1;
            }
            out.push_str(&msg[s..i]);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Do NOT pass secrets: ids are masked, a password would be logged verbatim.
pub fn line(msg: &str) {
    // Outside text (a service's error message) can carry line breaks: each part gets its own stamp.
    if msg.contains('\n') {
        for part in msg.lines().filter(|part| !part.trim().is_empty()) {
            line(part.trim_end());
        }
        return;
    }
    let Some(m) = LOG.get() else { return };
    let msg = redact(msg);
    let msg = msg.as_ref();
    let t = START.get().map_or(0.0, |s| s.elapsed().as_secs_f64());
    let mut repeats = REPEATS.lock().unwrap_or_else(|e| e.into_inner());
    let mut text = String::new();
    if let Some(clock) = clock_moved(unix_ms(), (t * 1000.0) as i64) {
        text += &repeats.feed(&clock, t);
    }
    text += &repeats.feed(msg, t);
    write_out(m, &text);
}

/// Writes the copies of the last line held back so far, for a reader of the log file.
pub fn flush_repeats() {
    let Some(m) = LOG.get() else { return };
    let mut repeats = REPEATS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(text) = repeats.flush() {
        write_out(m, &text);
    }
}

/// Held copies are written when `main` returns.
pub struct FlushOnExit;

impl Drop for FlushOnExit {
    fn drop(&mut self) {
        flush_repeats();
    }
}

fn write_out(m: &Mutex<File>, text: &str) {
    if let Ok(mut f) = m.lock() {
        let _ = f.write_all(text.as_bytes());
        let written = LOG_WRITTEN.fetch_add(text.len() as u64, std::sync::atomic::Ordering::Relaxed) + text.len() as u64;
        if written > LOG_MAX && cut_log(&mut f, LOG_KEEP).is_ok() {
            LOG_WRITTEN.store(LOG_KEEP, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// A line identical to the one before is held back and counted; the run of copies becomes one
/// line, `[first - last] (xN) text`, once a different line comes or the log is read. The first
/// copy is written at once, so a crash right after it still shows it.
struct Repeats {
    last: String,
    copies: u32,
    first: f64,
    latest: f64,
}

impl Repeats {
    const fn new() -> Self {
        Repeats { last: String::new(), copies: 0, first: 0.0, latest: 0.0 }
    }

    fn feed(&mut self, msg: &str, t: f64) -> String {
        if msg == self.last {
            if self.copies == 0 {
                self.first = t;
            }
            self.copies += 1;
            self.latest = t;
            return String::new();
        }
        let mut text = self.flush().unwrap_or_default();
        text.push_str(&format!("[{t:9.3}] {msg}\n"));
        self.last.clear();
        self.last.push_str(msg);
        text
    }

    fn flush(&mut self) -> Option<String> {
        match std::mem::take(&mut self.copies) {
            0 => None,
            1 => Some(format!("[{:9.3}] {}\n", self.latest, self.last)),
            copies => Some(format!("[{:9.3} - {:9.3}] (x{copies}) {}\n", self.first, self.latest, self.last)),
        }
    }
}

/// Keeps the start, which says what ran, and carries on after it. The crash handler writes through
/// the same file position, so it follows.
fn cut_log(f: &mut File, keep: u64) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom};
    f.set_len(keep)?;
    f.seek(SeekFrom::End(0))?;
    f.write_all(b"\n[... log cut here: it reached its size limit ...]\n")
}

/// For a native crash handler: a non-blocking lock, so it can't deadlock against a `line` in progress.
#[cfg(windows)]
fn emergency_line(msg: &str) {
    if let Some(m) = LOG.get() {
        if let Ok(mut f) = m.try_lock() {
            let _ = f.write_all(msg.as_bytes());
            let _ = f.write_all(b"\n");
            let _ = f.flush();
        }
    }
}

// A native crash (access violation, stack overflow, an abort inside Steam/the GPU driver) is not a
// Rust panic, so the panic hook never sees it and the log just stops. This top-level filter writes
// the exception code and fault address before handing off to the OS handler. Best-effort.
#[cfg(windows)]
fn install_crash_handler() {
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(Some(crash_filter));
    }
}

// A native crash (segfault in Steam/the GPU driver, an abort) is not a Rust panic, so without
// this the log just stops. Writes a NATIVE CRASH marker plus a trace from the faulting instruction
// up through OUR frame, then re-raises so the OS still core-dumps. Async-signal-safe as far as
// it can be, on an alt stack so it survives a stack overflow.
#[cfg(unix)]
static LOG_FD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
#[cfg(unix)]
static IN_CRASH_HANDLER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
fn install_crash_handler() {
    use std::os::unix::io::AsRawFd;
    use std::sync::atomic::Ordering;

    let Some(m) = LOG.get() else { return };
    let Ok(f) = m.lock() else { return };
    LOG_FD.store(f.as_raw_fd(), Ordering::SeqCst);
    drop(f);

    // Alt stack so the handler runs even when the crash exhausted the normal stack. Leaked on purpose: it must outlive every thread that might fault.
    let alt = vec![0u8; 64 * 1024].leak();
    let ss = libc::stack_t {
        ss_sp: alt.as_mut_ptr() as *mut libc::c_void,
        ss_flags: 0,
        ss_size: alt.len(),
    };
    // SAFETY: ss points at a live 64KB buffer owned for the process lifetime.
    unsafe { libc::sigaltstack(&ss, core::ptr::null_mut()) };

    // SAFETY: a zeroed sigaction is valid; we then set a real handler and flags.
    let mut action: libc::sigaction = unsafe { core::mem::zeroed() };
    action.sa_sigaction = native_crash_handler as *const () as usize;
    action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    for sig in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT] {
        // SAFETY: installing our handler for a fatal signal; prior disposition dropped.
        unsafe { libc::sigaction(sig, &action, core::ptr::null_mut()) };
    }
}

/// Returns 0 on an arch we don't decode, so the caller relies on the frame walk.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
unsafe fn fault_pc(ctx: *mut libc::c_void) -> usize {
    // SAFETY: ctx is the kernel ucontext; REG_RIP holds the PC on x86-64 Linux.
    unsafe { (*(ctx as *const libc::ucontext_t)).uc_mcontext.gregs[libc::REG_RIP as usize] as usize }
}
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe fn fault_pc(ctx: *mut libc::c_void) -> usize {
    // SAFETY: ctx is the Darwin ucontext; uc_mcontext points at the arm64 thread state whose __pc
    // is the faulting instruction.
    unsafe { (*(*(ctx as *const libc::ucontext_t)).uc_mcontext).__ss.__pc as usize }
}
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
unsafe fn fault_pc(ctx: *mut libc::c_void) -> usize {
    // SAFETY: ctx is the Darwin ucontext; uc_mcontext points at the x86-64 thread state whose __rip
    // is the faulting instruction (the Intel slice of the universal build).
    unsafe { (*(*(ctx as *const libc::ucontext_t)).uc_mcontext).__ss.__rip as usize }
}
#[cfg(all(
    unix,
    not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    ))
))]
unsafe fn fault_pc(_ctx: *mut libc::c_void) -> usize {
    0
}

#[cfg(unix)]
extern "C" fn native_crash_handler(
    sig: libc::c_int,
    info: *mut libc::siginfo_t,
    ctx: *mut libc::c_void,
) {
    use std::fmt::Write as _;
    use std::sync::atomic::Ordering;

    // A fault while already reporting one must not loop.
    if IN_CRASH_HANDLER.swap(true, Ordering::SeqCst) {
        // SAFETY: async-signal-safe immediate exit.
        unsafe { libc::_exit(134) };
    }
    let fd = LOG_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        let name = match sig {
            libc::SIGSEGV => "SIGSEGV",
            libc::SIGBUS => "SIGBUS",
            libc::SIGILL => "SIGILL",
            libc::SIGFPE => "SIGFPE",
            libc::SIGABRT => "SIGABRT",
            _ => "signal",
        };
        // SAFETY: info is the kernel-provided siginfo for this signal.
        let addr = if info.is_null() { 0 } else { unsafe { (*info).si_addr() as usize } };
        // Marker line - MUST contain "NATIVE CRASH"; take_previous_crash keys off it.
        let mut hdr = SigBuf::new();
        let _ = write!(hdr, "\nNATIVE CRASH signal={name} at {addr:#x}\n");
        hdr.flush(fd);

        // The faulting instruction resolved to module+offset via dladdr - what names libsteam_api as the crash site.
        // SAFETY: ctx is the OS-provided ucontext for the fault; fault_pc reads its PC per arch.
        let rip = if ctx.is_null() { 0 } else { unsafe { fault_pc(ctx) } };
        if rip != 0 {
            let mut dl: libc::Dl_info = unsafe { core::mem::zeroed() };
            // SAFETY: dladdr fills dl with module metadata for the address, if any.
            if unsafe { libc::dladdr(rip as *const libc::c_void, &mut dl) } != 0 {
                let off = rip.wrapping_sub(dl.dli_fbase as usize);
                // SAFETY: dli_fname is a NUL-terminated C string or null; unlink is async-signal-safe.
                unsafe {
                    if !dl.dli_fname.is_null()
                        && steam_library(core::ffi::CStr::from_ptr(dl.dli_fname).to_bytes())
                        && let Some(probe) = PROBE_MARKER_C.get()
                    {
                        libc::unlink(probe.as_ptr());
                    }
                }
                // SAFETY: dli_fname/dli_sname are NUL-terminated C strings or null.
                unsafe {
                    write_bytes(fd, b"  fault ip in ");
                    write_cstr(fd, basename(dl.dli_fname));
                }
                let mut ob = SigBuf::new();
                let _ = write!(ob, "+0x{off:x}");
                ob.flush(fd);
                if !dl.dli_sname.is_null() {
                    // SAFETY: dli_sname is a NUL-terminated symbol name.
                    unsafe {
                        write_bytes(fd, b" (");
                        write_cstr(fd, dl.dli_sname);
                        write_bytes(fd, b")");
                    }
                }
                // SAFETY: writing a constant byte to our own log fd.
                unsafe { write_bytes(fd, b"\n") };
            }
        }

        // Full caller chain as module+offset frames - async-signal-safe (no allocation, unlike std's
        // Backtrace), resolvable via the bundled porthole.sym, written straight to the fd (not the
        // log mutex a concurrent writer could hold).
        // SAFETY: writes to our own log fd using only unwind/loader metadata, then flushes to disk.
        unsafe {
            write_frames(fd);
            #[cfg(target_os = "macos")]
            write_fp_chain(fd, ctx);
            libc::fsync(fd);
        }
    }
    // Restore the default action and re-raise, so the OS terminates/core-dumps as usual.
    // SAFETY: async-signal-safe signal/raise.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

#[cfg(unix)]
struct SigBuf {
    buf: [u8; 160],
    len: usize,
}
#[cfg(unix)]
impl SigBuf {
    fn new() -> Self {
        Self { buf: [0; 160], len: 0 }
    }
    fn flush(&self, fd: libc::c_int) {
        // SAFETY: writes self.len owned bytes to our own log fd.
        unsafe { libc::write(fd, self.buf.as_ptr() as *const libc::c_void, self.len) };
    }
}
#[cfg(unix)]
impl std::fmt::Write for SigBuf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let b = s.as_bytes();
        let n = b.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&b[..n]);
        self.len += n;
        Ok(())
    }
}
#[cfg(unix)]
unsafe fn write_bytes(fd: libc::c_int, b: &[u8]) {
    unsafe { libc::write(fd, b.as_ptr() as *const libc::c_void, b.len()) };
}
#[cfg(unix)]
unsafe fn write_cstr(fd: libc::c_int, p: *const libc::c_char) {
    if p.is_null() {
        return;
    }
    let len = unsafe { libc::strlen(p) };
    unsafe { libc::write(fd, p as *const libc::c_void, len) };
}
/// Also keeps the user's install path out of a shared log.
#[cfg(unix)]
unsafe fn basename(p: *const libc::c_char) -> *const libc::c_char {
    if p.is_null() {
        return p;
    }
    let mut last = p;
    let mut c = p;
    // SAFETY: p is a NUL-terminated C string.
    unsafe {
        while *c != 0 {
            if *c == b'/' as libc::c_char {
                last = c.add(1);
            }
            c = c.add(1);
        }
    }
    last
}

/// `<module>+0x<offset>` resolves via the bundled porthole.sym, no DWARF needed. Async-signal-safe.
/// For a PIE the offset equals the ELF virtual address dump_syms records.
#[cfg(unix)]
unsafe fn write_frames(fd: libc::c_int) {
    let mut ips = [core::ptr::null_mut::<libc::c_void>(); 64];
    // SAFETY: libc::backtrace fills up to len entries and returns how many it wrote.
    let n = unsafe { libc::backtrace(ips.as_mut_ptr(), ips.len() as libc::c_int) };
    unsafe { write_bytes(fd, b"frames:\n") };
    for &ip in ips.iter().take(n.max(0) as usize) {
        unsafe { write_frame(fd, ip as usize) };
    }
}

#[cfg(unix)]
unsafe fn write_frame(fd: libc::c_int, ip: usize) {
    use std::fmt::Write as _;
    let mut dl: libc::Dl_info = unsafe { core::mem::zeroed() };
    // SAFETY: dladdr fills dl with module metadata for the address, if any.
    if unsafe { libc::dladdr(ip as *const libc::c_void, &mut dl) } != 0 && !dl.dli_fname.is_null() {
        let off = ip.wrapping_sub(dl.dli_fbase as usize);
        // SAFETY: dli_fname is a NUL-terminated C string; we log only its basename.
        unsafe {
            write_bytes(fd, b"  ");
            write_cstr(fd, basename(dl.dli_fname));
        }
        let mut ob = SigBuf::new();
        let _ = write!(ob, "+0x{off:x}\n");
        ob.flush(fd);
    } else {
        let mut ob = SigBuf::new();
        let _ = write!(ob, "  0x{ip:x}\n");
        ob.flush(fd);
    }
}

/// backtrace() on macOS returns nothing from the signal stack, so follow the interrupted thread's frame
/// pointers instead (Apple's ABI keeps them, steamclient included).
#[cfg(target_os = "macos")]
unsafe fn write_fp_chain(fd: libc::c_int, ctx: *mut libc::c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: ctx is the Darwin ucontext; uc_mcontext points at the thread state.
    #[cfg(target_arch = "x86_64")]
    let mut fp = unsafe { (*(*(ctx as *const libc::ucontext_t)).uc_mcontext).__ss.__rbp as usize };
    #[cfg(target_arch = "aarch64")]
    let mut fp = unsafe { (*(*(ctx as *const libc::ucontext_t)).uc_mcontext).__ss.__fp as usize };
    unsafe { write_bytes(fd, b"caller chain:\n") };
    for _ in 0..64 {
        if fp == 0 || fp % 8 != 0 {
            break;
        }
        // SAFETY: fp is an aligned frame record on the interrupted thread's stack: [saved fp, return address].
        let (next, ret) = unsafe { (*(fp as *const usize), *((fp + 8) as *const usize)) };
        if ret == 0 {
            break;
        }
        unsafe { write_frame(fd, ret) };
        if next <= fp || next - fp > 1 << 20 {
            break;
        }
        fp = next;
    }
}

#[cfg(not(any(windows, unix)))]
fn install_crash_handler() {}

#[cfg(windows)]
unsafe extern "system" fn crash_filter(
    info: *const windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    use std::sync::atomic::{AtomicBool, Ordering};
    // If logging the crash itself faults, do not recurse endlessly.
    static IN_HANDLER: AtomicBool = AtomicBool::new(false);
    if IN_HANDLER.swap(true, Ordering::SeqCst) {
        return 0;
    }
    if info.is_null() {
        return 0;
    }
    // SAFETY: the OS passes a valid EXCEPTION_POINTERS for the filter's lifetime;
    // we only read from it, null-checking each pointer first.
    unsafe {
        let rec = (*info).ExceptionRecord;
        if rec.is_null() {
            return 0;
        }
        let code = (*rec).ExceptionCode as u32;
        let ip = (*rec).ExceptionAddress as usize;
        emergency_line(&format!("NATIVE CRASH code=0x{code:08X} at 0x{ip:X}"));

        // Access violations (0xC0000005) and in-page errors (0xC0000006) carry extra parameters:
        // [0] access kind, [1] faulting address, and for an in-page error [2] the underlying I/O
        // NTSTATUS (the real cause). Log it from the record before doing anything that could fault.
        let mut fault_addr = None;
        if matches!(code, 0xC000_0005 | 0xC000_0006) && (*rec).NumberParameters >= 2 {
            let params = (*rec).ExceptionInformation;
            let kind = match params[0] {
                0 => "read",
                1 => "write",
                8 => "execute",
                _ => "other",
            };
            fault_addr = Some(params[1]);
            emergency_line(&format!("  access={kind} fault_addr=0x{:X}", params[1]));
            if code == 0xC000_0006 && (*rec).NumberParameters >= 3 {
                emergency_line(&format!("  page-in status=0x{:08X}", params[2] as u32));
            }
        }

        // Resolve which module the addresses land in LAST: it takes the loader lock, which may be
        // held if the crash happened mid-load, so the record data above is already written.
        if let Some((name, off)) = module_offset(ip) {
            emergency_line(&format!("  ip in {name}+0x{off:X}"));
            if steam_library(name.as_bytes()) && let Some(probe) = probe_marker() {
                let _ = std::fs::remove_file(probe);
            }
        }
        if let Some((name, off)) = fault_addr.and_then(|a| module_offset(a)) {
            emergency_line(&format!("  fault in {name}+0x{off:X}"));
        }

        // Walk the stack from the FAULT'S OWN cpu context, not this handler, so it starts at the
        // faulting instruction and reaches OUR frame that called into a third-party module (the
        // culprit). Walking from the handler can truncate at the exception-dispatch boundary and miss it.
        emergency_line("  stack (fault -> callers):");
        native_stack((*info).ContextRecord);
    }
    // EXCEPTION_CONTINUE_SEARCH (0): hand off to the OS default handler (WER, a dump, Steam's own) so the crash still surfaces.
    0
}

/// Starting from the fault context, not this handler, reaches our own frame above a third-party crash.
#[cfg(windows)]
unsafe fn native_stack(context: *mut windows_sys::Win32::System::Diagnostics::Debug::CONTEXT) {
    use windows_sys::Win32::System::Diagnostics::Debug::{RtlLookupFunctionEntry, RtlVirtualUnwind};
    if context.is_null() {
        return;
    }
    // SAFETY: `context` is the OS-provided crash context; we copy it (RtlVirtualUnwind
    // mutates the context to step to each caller) and only read loader/unwind metadata.
    unsafe {
        let mut ctx = *context;
        let mut first_frame = true;
        for _ in 0..64 {
            let pc = ctx.Rip;
            if pc == 0 {
                // A fault at address 0 is a call through a null function pointer: RIP is 0 but the
                // CALL pushed the return address at [Rsp]. On the first frame, recover it so the bad
                // caller is attributed instead of an empty stack. A 0 later in the walk is a real end.
                if !first_frame {
                    break;
                }
                emergency_line("    <called through a null function pointer; caller follows>");
                let rsp = ctx.Rsp as *const u64;
                if rsp.is_null() {
                    break;
                }
                ctx.Rip = *rsp;
                ctx.Rsp += 8;
                first_frame = false;
                continue;
            }
            first_frame = false;
            match module_offset(pc as usize) {
                Some((name, off)) => emergency_line(&format!("    {name}+0x{off:X}")),
                None => emergency_line(&format!("    0x{pc:X}")),
            }
            let mut image_base: u64 = 0;
            let func = RtlLookupFunctionEntry(pc, &mut image_base, core::ptr::null_mut());
            if func.is_null() {
                // Leaf frame with no unwind data: the return address sits at [Rsp].
                let rsp = ctx.Rsp as *const u64;
                if rsp.is_null() {
                    break;
                }
                ctx.Rip = *rsp;
                ctx.Rsp += 8;
                continue;
            }
            let mut handler_data = core::ptr::null_mut();
            let mut establisher: u64 = 0;
            RtlVirtualUnwind(
                0,
                image_base,
                pc,
                func,
                &mut ctx,
                &mut handler_data,
                &mut establisher,
                core::ptr::null_mut(),
            );
        }
    }
}

/// So a raw address becomes `porthole.exe+0x...` vs `nvoglv64.dll+0x...` (a GPU driver fault).
#[cfg(windows)]
pub(crate) unsafe fn module_offset(addr: usize) -> Option<(String, usize)> {
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
        GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    let mut hmod: HMODULE = std::ptr::null_mut();
    // SAFETY: FROM_ADDRESS looks up the module owning `addr` (passed as the name
    // pointer per that flag's contract); UNCHANGED_REFCOUNT means nothing to free.
    let ok = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            addr as *const u16,
            &mut hmod,
        )
    };
    if ok == 0 || hmod.is_null() {
        return None;
    }
    let mut buf = [0u16; 260];
    let len = unsafe { GetModuleFileNameW(hmod, buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let name = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
    Some((name, addr.wrapping_sub(hmod as usize)))
}

pub fn read() -> String {
    flush_repeats();
    match LOG_PATH.get() {
        Some(p) => porthole_report::read_log_text(p, LOG_WINDOW).unwrap_or_else(|e| format!("(could not read log: {e})")),
        None => "(logging is not available on this system)".into(),
    }
}

// On Unix, point stdout/stderr at a pipe a background thread drains back through `line`, so the
// Steam library's C output is timestamped and id-redacted like our own events instead of leaking
// raw ids. Everything goes through the single `line` mutex, so writes never interleave.
#[cfg(unix)]
fn redirect_std() {
    use std::os::unix::io::FromRawFd;

    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: pipe writes the read/write fds into the two-element array.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    let [read_fd, write_fd] = fds;
    // SAFETY: write_fd is a fresh open fd; dup2 aims stdout/stderr at it, then we drop
    // our own copy so the reader sees EOF once those two close at process exit.
    unsafe {
        libc::dup2(write_fd, 1);
        libc::dup2(write_fd, 2);
        libc::close(write_fd);
    }
    // SAFETY: read_fd is our own pipe end, owned solely by the reader.
    capture(unsafe { File::from_raw_fd(read_fd) });
}

/// Rust looks the stderr handle up on every write, so pointing it at a pipe is enough.
#[cfg(windows)]
fn redirect_std() {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};

    let Ok((reader, writer)) = std::io::pipe() else { return };
    let handle = writer.into_raw_handle();
    // SAFETY: the pipe's write end stays open for the life of the process.
    unsafe {
        SetStdHandle(STD_ERROR_HANDLE, handle as _);
        SetStdHandle(STD_OUTPUT_HANDLE, handle as _);
    }
    capture(reader);
}

#[cfg(not(any(unix, windows)))]
fn redirect_std() {}

fn capture(source: impl std::io::Read + Send + 'static) {
    use std::io::BufRead;
    std::thread::Builder::new()
        .name("porthole-log-capture".into())
        .spawn(move || {
            let mut reader = std::io::BufReader::new(source);
            let mut buf = Vec::new();
            let mut flood = Flood::default();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break, // EOF (stdout/stderr closed) or a read error
                    Ok(_) => {
                        while matches!(buf.last(), Some(b'\n' | b'\r')) {
                            buf.pop();
                        }
                        let text = String::from_utf8_lossy(&buf);
                        if !text.is_empty() && !steam_noise(&text) {
                            for kept in flood.feed(&text) {
                                line(&kept);
                            }
                        }
                    }
                }
            }
        })
        .ok();
}

/// Steam's networking can print one assertion hundreds of times a second ("Expecting N acks!"),
/// each copy differing only in its numbers, and a report's log tail then held nothing else.
#[derive(Default)]
struct Flood {
    head: String,
    left_out: u32,
}

const FLOOD_HEAD: usize = 96;
const FLOOD_SHOW_EVERY: u32 = 1000;

impl Flood {
    /// The lines to write for `text`. An assertion starting like the line before is left out, but
    /// one in FLOOD_SHOW_EVERY still shows. Porthole's own lines all stay: two can share a long
    /// start and differ only at the end (a close code).
    fn feed(&mut self, text: &str) -> Vec<String> {
        let head: String = text.chars().take(FLOOD_HEAD).collect();
        let alike = text.contains("Assertion Failed") && head.chars().count() == FLOOD_HEAD && head == self.head;
        if alike && self.left_out + 1 < FLOOD_SHOW_EVERY {
            self.left_out += 1;
            return Vec::new();
        }
        let mut kept = Vec::new();
        if self.left_out > 0 {
            kept.push(format!("({} more lines like the one before were left out)", self.left_out));
        }
        self.head = head;
        self.left_out = 0;
        kept.push(text.to_owned());
        kept
    }
}

/// The failed local steamclient.so probe before the installed one loads, and minidump setup.
fn steam_noise(text: &str) -> bool {
    const NOISE: [&str; 7] = [
        "dlopen failed trying to load:",
        "steamclient.so",
        "with error:",
        "steamclient.so: cannot open shared object file",
        "minidumps folder is set to",
        "Setting breakpad minidump AppID",
        "SteamInternal_SetMinidumpSteamID",
    ];
    let text = text.trim();
    NOISE.iter().any(|n| if n.ends_with(':') || n.ends_with(".so") { text == *n } else { text.contains(n) })
        || text.starts_with("[S_API FAIL] Tried to access Steam interface SteamNetworkingUtils004")
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn a_crash_in_steam_is_not_put_on_the_renderer() {
        assert!(super::steam_library(b"C:\\Program Files (x86)\\Steam\\steamapps\\common\\Porthole\\steam_api64.dll"));
        assert!(super::steam_library(b"steamclient64.dll") && super::steam_library(b"libsteam_api.so"));
        assert!(!super::steam_library(b"nvoglv64.dll") && !super::steam_library(b"gameoverlayrenderer64.dll"));
    }

    #[test]
    fn the_real_time_reads_as_unix_seconds_and_utc() {
        assert_eq!(super::clock_text(0), "unix 0 (1970-01-01 00:00:00 UTC)");
        assert_eq!(super::clock_text(1_795_028_138_999), "unix 1795028138 (2026-11-18 18:55:38 UTC)");
    }

    #[test]
    fn identical_lines_in_a_row_become_one_with_their_count_and_times() {
        let mut repeats = super::Repeats::new();
        let mut out = String::new();
        out += &repeats.feed("steam input: no controller", 1.0);
        for n in 0..40 {
            out += &repeats.feed("steam input: no controller", 2.0 + f64::from(n));
        }
        out += &repeats.feed("window shown", 50.0);
        out += &repeats.feed("window shown", 51.0);
        out += &repeats.flush().unwrap_or_default();
        assert_eq!(
            out,
            "[    1.000] steam input: no controller\n\
             [    2.000 -    41.000] (x40) steam input: no controller\n\
             [   50.000] window shown\n\
             [   51.000] window shown\n"
        );
        assert_eq!(repeats.flush(), None, "nothing held twice");
    }

    #[test]
    fn a_flood_of_steam_assertions_keeps_its_first_line_and_a_count() {
        let assertion = |n: u32| {
            format!(
                "src\\steamnetworkingsockets\\sdr\\steamdatagram_internal.h (776) : Assertion Failed: [{{#1473285641 P2P SDR \
                 steamid:id#04ad vport 0 sgp#183}}] Expecting {n} acks!  0024={}",
                n * 7
            )
        };
        let mut flood = super::Flood::default();
        let mut kept: Vec<String> = (0..376).flat_map(|n| flood.feed(&assertion(n))).collect();
        kept.extend(flood.feed("peer id#04ad link: direct, ping 131ms"));
        kept.extend(flood.feed("peer id#04ad link: direct, ping 131ms"));
        assert_eq!(
            kept,
            [
                assertion(0),
                "(375 more lines like the one before were left out)".to_string(),
                "peer id#04ad link: direct, ping 131ms".to_string(),
                "peer id#04ad link: direct, ping 131ms".to_string(),
            ]
        );

        let mut flood = super::Flood::default();
        let kept: Vec<String> = (0..1001).flat_map(|n| flood.feed(&assertion(n))).collect();
        assert_eq!(kept, [assertion(0), "(999 more lines like the one before were left out)".to_string(), assertion(1000)]);

        let mut flood = super::Flood::default();
        let ended = |code: u32| format!("porthole: link to 76561198000000001 ended: closed by peer (ClosedByPeer, Some(App(AppNetConnectionEnd {{ code: {code} }})))");
        let kept: Vec<String> = [ended(1000), ended(1048)].iter().flat_map(|l| flood.feed(l)).collect();
        assert_eq!(kept, [ended(1000), ended(1048)], "Porthole's own lines all stay");
    }

    #[test]
    fn masks_ids_but_keeps_them_correlatable() {
        let line = redact("steam id 76561198000000001");
        let token = line.strip_prefix("steam id ").unwrap();
        assert!(token.starts_with("id#") && token.len() == 7, "{line}");
        assert!(redact("PeerConnected(76561198000000001)").contains(token));
        assert!(!redact("PeerConnected(76561198000000002)").contains(token));
    }

    #[test]
    fn leaves_short_numbers_and_text_alone() {
        // Ports, counts and dotted IPs are short runs, never masked, and the no-id fast path borrows.
        let s = redact("bind 127.0.0.1:27015 max 250");
        assert_eq!(&*s, "bind 127.0.0.1:27015 max 250");
        assert!(matches!(s, std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn preserves_utf8_around_a_masked_id() {
        let line = redact("joueur 76561198000000001 connecté ✓");
        assert!(line.starts_with("joueur id#") && line.ends_with(" connecté ✓"), "{line}");
    }

    #[test]
    fn renderer_failures_survive_restarts_until_reset() {
        use super::{clear_failure, failed_path, notice_path, probe_path, record_failure, recover_probes};
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let first = probe_path(dir, "porthole");
        let second = probe_path(dir, "porthole-2");
        fs::write(&first, "vulkan").unwrap();
        assert!(recover_probes(dir, Some(&second)).is_empty());
        assert_eq!(recover_probes(dir, Some(&first)), ["vulkan"]);
        let flag = fs::OpenOptions::new().write(true).open(failed_path(dir, "vulkan")).unwrap();
        flag.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86400)).unwrap();
        assert_eq!(recover_probes(dir, None), ["vulkan"]);
        assert!(fs::File::create_new(notice_path(dir, "vulkan")).is_ok());
        record_failure(dir, "vulkan");
        assert!(fs::File::create_new(notice_path(dir, "vulkan")).is_err());
        fs::write(dir.join("render-probe-crashed"), "dx12").unwrap();
        assert_eq!(recover_probes(dir, Some(&first)), ["vulkan", "dx12"]);
        clear_failure(dir, "vulkan");
        assert_eq!(recover_probes(dir, Some(&first)), ["dx12"]);
        assert!(!notice_path(dir, "vulkan").exists());
    }

    #[test]
    fn graphics_crashes_use_the_previous_runs_selected_backend() {
        assert_eq!(super::logged_backend("[ 0.1] render backend vulkan: no adapter
[ 0.2] render backend: gl (auto)"), Some("gl"));
        assert_eq!(super::logged_backend("[ 0.2] render backend: metal (default)"), Some("metal"));
        assert_eq!(super::logged_backend("[ 0.2] render backend: tiny-skia (software fallback)"), None);
    }

    #[test]
    fn steam_init_failure_marker_roundtrips() {
        // Point the config dir at a private temp dir (log_dir reads env each call) so this never
        // touches the real profile. Exercises the whole loop: note on failure, read next launch, clear once shown.
        let tmp = std::env::temp_dir().join(format!("porthole-marker-test-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("porthole")).unwrap();
        // SAFETY: no other test touches XDG_CONFIG_HOME; the set is process-wide but harmless here.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &tmp) };

        super::clear_steam_init_failure();
        assert!(super::steam_init_failure().is_none(), "starts clean");

        super::note_steam_init_failure("SteamNetworkingSockets012");
        let rec = super::steam_init_failure().expect("marker written then read back");
        assert!(rec.contains("interface=SteamNetworkingSockets012"), "names the missing interface");
        assert!(rec.contains("version="), "stamps the app version");
        assert!(rec.contains("platform="), "stamps the platform");

        super::clear_steam_init_failure();
        assert!(super::steam_init_failure().is_none(), "cleared once prompted");

        unsafe { std::env::remove_var("XDG_CONFIG_HOME") };
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod crash_kind_tests {
    use super::*;

    #[test]
    fn crashes_are_told_apart() {
        let wgpu = "NATIVE CRASH code=0xC0000005 at 0x1\n  access=read fault_addr=0x28\n  ip in porthole-gnu.exe+0x13AD94E  ->  <wgpu_core::resource::Buffer>::same_device\n";
        assert_eq!(classify_crash(wgpu), CrashKind::Graphics);
        let steam = "NATIVE CRASH code=0xC0000005 at 0x1\n  ip in steamclient64.dll+0xE65FC8\n  stack:\n    steamclient64.dll+0xE66F01\n    ws2_32.dll+0x1370A\n    ws2_32.dll+0x135EC\n    porthole-gnu.exe+0x11A7AD8  ->  ureq::resolve\n";
        assert_eq!(classify_crash(steam), CrashKind::Ours);
        let pool = "[1200.3] resources: rss=41MB handles=990\n[7200.4] resources: rss=40MB handles=1004\nPANIC: unexpected error when polling the I/O driver: Os { code: 1450, kind: Uncategorized }";
        assert_eq!(classify_crash(pool), CrashKind::System);
        let leak = pool.replace("rss=40MB", "rss=3900MB");
        assert_eq!(classify_crash(&leak), CrashKind::Ours);
        assert_eq!(classify_crash("PANIC: index out of bounds"), CrashKind::Ours);
    }
}

#[cfg(test)]
mod log_cut_tests {
    use super::*;

    #[test]
    fn a_crash_marker_inside_a_line_is_not_a_crash() {
        assert!(has_marker("[   12.3] PANIC: index out of bounds\n", "PANIC:"));
        assert!(has_marker("\nNATIVE CRASH signal=SIGSEGV at 0x0\n", "NATIVE CRASH"));
        assert!(!has_marker("[   12.3] chat from PANIC: x\n[ 13.0] refused NATIVE CRASH: full\n", "PANIC:"));
        assert!(!has_marker("[   12.3] refused NATIVE CRASH: full\n", "NATIVE CRASH"));
    }

    #[test]
    fn a_cut_log_keeps_its_start_and_carries_on() {
        let path = std::env::temp_dir().join(format!("porthole-cut-{}.log", std::process::id()));
        let mut f = OpenOptions::new().create(true).read(true).write(true).truncate(true).open(&path).unwrap();
        f.write_all(b"porthole 3.1.0\n").unwrap();
        f.write_all(&vec![b'x'; 4096]).unwrap();
        cut_log(&mut f, 100).unwrap();
        f.write_all(b"PANIC: after the cut\n").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.len() < 200, "{} bytes", text.len());
        assert!(text.starts_with("porthole 3.1.0"));
        assert!(text.contains("log cut here"));
        assert!(text.ends_with("PANIC: after the cut\n"));
        let _ = std::fs::remove_file(&path);
    }
}
