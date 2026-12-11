//! Porthole's own memory, graphics memory, handles and threads, sampled once a minute. When they
//! climb past what a healthy run uses, a snapshot of the process and the session is saved as a
//! report to offer for sending. The same snapshot is the compact picture of the whole program
//! for any other kind of problem: it goes on top of the log in an issue report, and one is
//! kept beside the log every minute and at a panic, to go on top of a crash report.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const RING: usize = 6 * 60;
const BASELINE_AT_SECS: u64 = 10 * 60;
const LOG_EVERY_SECS: u64 = 15 * 60;
const HARD_MB: u64 = 1024;
/// Together with the factor, so a small process doubling from 60 to 240 MB is not called a leak.
const HARD_FACTOR: u64 = 4;
const HARD_MIN_CLIMB_MB: u64 = 256;
const SLOW_WINDOW_SECS: u64 = 3 * 3600;
const SLOW_RATE_MB_PER_H: f64 = 50.0;
const SLOW_MIN_CLIMB_MB: u64 = 200;
/// The window rebuild guard's own threshold (gui/gpu_memory.rs).
const GPU_CLIMB_MB: u64 = 1536;
const HANDLES: u64 = 5000;
const LOG_TAIL_LINES: usize = 400;

/// The system allocator, counting the live bytes of everything allocated in Rust. A report then
/// tells growth in Porthole's own heap from growth in Steam's library or the graphics driver,
/// which allocate outside it.
pub struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes straight to System; only the byte count is added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            if new_size >= layout.size() {
                LIVE.fetch_add(new_size - layout.size(), Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        p
    }
}

/// What the system's monitor shows as the process's memory: RSS on Linux, the working set on
/// Windows, the physical footprint on macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub at_secs: u64,
    pub mem_mb: u64,
    /// Anonymous memory on Linux, private bytes on Windows, internal memory on macOS.
    pub private_mb: u64,
    /// Swapped out, Linux only.
    pub swap_mb: u64,
    pub peak_mb: u64,
    /// Live Rust allocations; 0 in a binary without the counting allocator.
    pub heap_mb: u64,
    /// Graphics memory, both kinds: on the graphics card and the system RAM given to it.
    pub gpu_mb: Option<u64>,
    /// The system RAM part of `gpu_mb`.
    pub gpu_shared_mb: Option<u64>,
    /// Open files on Linux and macOS, handles on Windows.
    pub handles: u64,
    pub threads: Option<u64>,
    /// Frames the window built in the last minute.
    pub views: Option<u64>,
    /// Frames it put on screen in that minute: building without drawing is a hidden or
    /// minimized window, where the renderer's caches only grew.
    pub drawn: Option<u64>,
    /// glibc's own count, every library's allocations included: in use, and freed but kept.
    /// Far above `heap_mb` in use means C code (a driver, Steam's library) holds it.
    pub malloc_used_mb: Option<u64>,
    pub malloc_free_mb: Option<u64>,
}

/// Graphics memory as the system counts it: DXGI's local and non-local on Windows, the driver's
/// VRAM and GTT on Linux.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gpu {
    pub dedicated_mb: u64,
    pub shared_mb: u64,
}

impl Sample {
    pub fn now(gpu: Option<Gpu>, views: Option<u64>, drawn: Option<u64>) -> Sample {
        let mut s = read_process();
        s.at_secs = crate::logbook::uptime_secs();
        s.heap_mb = (LIVE.load(Ordering::Relaxed) / (1024 * 1024)) as u64;
        s.views = views;
        s.drawn = drawn;
        if let Some(gpu) = gpu {
            s.gpu_mb = Some(gpu.dedicated_mb + gpu.shared_mb);
            s.gpu_shared_mb = Some(gpu.shared_mb);
        }
        s
    }

    /// What the process holds in RAM. Windows charges a process's graphics allocations to its
    /// private bytes and macOS counts them in its footprint, so they are taken out there.
    pub fn ram_mb(&self) -> u64 {
        match self.gpu_mb {
            Some(gpu) if cfg!(any(windows, target_os = "macos")) => self.held_mb().saturating_sub(gpu).max(self.heap_mb),
            _ => self.held_mb(),
        }
    }

    /// What the process holds, which the triggers judge. Windows trims a minimized window's working
    /// set and Linux swaps memory out of RSS, so a leak there showed in neither: the minimized
    /// Windows repro grew its private bytes 2.8 GB an hour at a steady working set. The working set
    /// also counts shared pages, and one host in the tray tripped the climb on that alone.
    pub fn held_mb(&self) -> u64 {
        if cfg!(windows) { if self.private_mb > 0 { self.private_mb } else { self.mem_mb } } else { self.mem_mb + self.swap_mb }
    }

    /// The periodic log line; crash triage reads its `rss=` and `fds=`/`handles=` back.
    pub fn line(&self) -> String {
        let handles = if cfg!(windows) { "handles" } else { "fds" };
        let swap = if self.swap_mb > 0 { format!(" swap={}MB", self.swap_mb) } else { String::new() };
        let mut out = format!(
            "resources: rss={}MB private={}MB ram={}MB{swap} peak={}MB heap={}MB {handles}={}",
            self.mem_mb, self.private_mb, self.ram_mb(), self.peak_mb, self.heap_mb, self.handles
        );
        if let Some(t) = self.threads {
            let _ = write!(out, " threads={t}");
        }
        if let Some(g) = self.gpu_mb {
            let _ = write!(out, " gpu={g}MB");
        }
        if let Some(shared) = self.gpu_shared_mb {
            let _ = write!(out, " gpu_shared={shared}MB");
        }
        if let Some(v) = self.views {
            let _ = write!(out, " frames={v}/min");
        }
        if let Some(d) = self.drawn {
            let _ = write!(out, " drawn={d}/min");
        }
        if let (Some(used), Some(free)) = (self.malloc_used_mb, self.malloc_free_mb) {
            let _ = write!(out, " malloc={used}MB used/{free}MB kept free");
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// Past the hard limit, or four times what the run settled at.
    Memory,
    /// A steady climb over the last hours.
    SlowClimb,
    Graphics,
    Handles,
    /// Asked for (`dump`, SIGUSR1); never fires by itself.
    Requested,
    /// Taken when the issue form opens, to go on top of the log it sends.
    Report,
    /// Kept beside the log once a minute: a crash in Steam's or the driver's code leaves no
    /// time to take one.
    Kept,
    Panic,
}

/// A trigger that fired and the report it saved.
#[derive(Clone, Debug)]
pub struct Fired {
    pub trigger: Trigger,
    pub sample: Sample,
    pub report: Option<std::path::PathBuf>,
}

#[derive(Default)]
struct Watch {
    ring: VecDeque<Sample>,
    baseline: Option<Sample>,
    last_logged: Option<u64>,
    /// The value each trigger fired at; it fires again only once that doubles.
    fired: Vec<(Trigger, u64)>,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
/// What the program last said it was doing, for a snapshot taken where nobody can ask it.
static LAST_STATE: Mutex<String> = Mutex::new(String::new());

/// Takes a sample; call once a minute. `state` describes what the program is doing.
pub fn tick(gpu: Option<Gpu>, views: Option<u64>, drawn: Option<u64>, state: impl FnOnce() -> String) -> Option<Fired> {
    #[cfg(all(target_os = "linux", target_env = "gnu", any(feature = "gui", feature = "server")))]
    {
        let freed = give_back_freed();
        if freed >= 64 {
            crate::logbook::line(&format!("memory: gave {freed} MB of freed heap back to the system"));
        }
    }
    let sample = Sample::now(gpu, views, drawn);
    let mut guard = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    let watch = guard.get_or_insert_with(Watch::default);
    if watch.ring.len() == RING {
        watch.ring.pop_front();
    }
    watch.ring.push_back(sample);
    if watch.baseline.is_none() && sample.at_secs >= BASELINE_AT_SECS {
        watch.baseline = Some(sample);
    }
    if watch.last_logged.is_none_or(|t| sample.at_secs >= t + LOG_EVERY_SECS) {
        watch.last_logged = Some(sample.at_secs);
        crate::logbook::line(&sample.line());
    }
    let state = state();
    *LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()) = state.clone();
    let Some((trigger, value)) = check(watch, &sample) else {
        drop(guard);
        // Off this thread: it reads /proc and writes a file, and in a window this is the UI's.
        let _ = std::thread::Builder::new().name("porthole-state".into()).spawn(|| keep(Trigger::Kept));
        return None;
    };
    watch.fired.retain(|(t, _)| *t != trigger);
    watch.fired.push((trigger, value));
    let text = with_log_tail(&snapshot(watch, trigger, &sample, &state));
    drop(guard);
    let report = crate::reports::save(crate::reports::Kind::Memory, &text);
    crate::logbook::line(&format!("memory watch: {} ({}), report saved", describe(trigger), sample.line()));
    Some(Fired { trigger, sample, report })
}

/// Buffers from 1 MiB up get their own mapping, which goes back to the system when freed. glibc
/// otherwise raises this bar after each big free, and theme pictures, fonts and frame buffers
/// then came from the arenas and fragmented them: a fuzzed window held 380 MB that glibc counted
/// as free, against 53 MB with the bar fixed.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only sets a glibc parameter; it runs before any other thread starts.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
    }
}

/// glibc keeps freed heap for reuse and returns only its very top, so one spike, long since freed,
/// held a window at 40 GB until it quit.
#[cfg(all(target_os = "linux", target_env = "gnu", any(feature = "gui", feature = "server")))]
fn give_back_freed() -> u64 {
    let before = rss_and_swap_mb();
    // SAFETY: malloc_trim only walks glibc's own arenas, under their locks.
    unsafe { libc::malloc_trim(0) };
    before.saturating_sub(rss_and_swap_mb())
}

/// /proc/self/status alone: smaps_rollup walks the page tables, a few milliseconds at a few
/// hundred MB, on the UI thread.
#[cfg(all(target_os = "linux", target_env = "gnu", any(feature = "gui", feature = "server")))]
fn rss_and_swap_mb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
    (kb("VmRSS:") + kb("VmSwap:")) / 1024
}

/// A snapshot on demand, as text: what goes on top of a log.
pub fn snapshot_now(gpu: Option<Gpu>, state: &str, why: Trigger) -> String {
    let sample = Sample::now(gpu, None, None);
    let mut guard = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    snapshot(guard.get_or_insert_with(Watch::default), why, &sample, state)
}

/// Writes a snapshot beside the log, where the next start finds it if this run crashes. Whole
/// or not at all: a crash while writing leaves the one before.
fn keep(why: Trigger) {
    let Some(path) = crate::logbook::state_path() else { return };
    let state = LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let text = {
        let mut guard = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        let watch = guard.get_or_insert_with(Watch::default);
        let sample = match (why, watch.ring.back()) {
            (Trigger::Kept, Some(last)) => *last,
            _ => Sample::now(None, None, None),
        };
        snapshot(watch, why, &sample, &state)
    };
    let fresh = path.with_extension("state.new");
    if std::fs::write(&fresh, text).is_ok() {
        let _ = std::fs::rename(&fresh, &path);
    }
}

/// From the panic hook. The panicking thread may hold a lock a snapshot needs, so another
/// thread takes it and this one waits only briefly; the minute's kept one stands otherwise.
pub fn keep_at_panic() {
    let (done, wait) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("porthole-state".into()).spawn(move || {
        keep(Trigger::Panic);
        let _ = done.send(());
    });
    if spawned.is_ok() {
        let _ = wait.recv_timeout(std::time::Duration::from_millis(500));
    }
}

/// A snapshot on demand, saved as a report like a trigger's.
pub fn dump(gpu: Option<Gpu>, state: &str) -> Option<std::path::PathBuf> {
    let sample = Sample::now(gpu, None, None);
    let text = with_log_tail(&snapshot_now(gpu, state, Trigger::Requested));
    let path = crate::reports::save(crate::reports::Kind::Memory, &text);
    crate::logbook::line(&format!("memory watch: snapshot asked for ({})", sample.line()));
    path
}

/// A report that is a file of its own: the snapshot with the end of the log under it.
fn with_log_tail(snapshot: &str) -> String {
    crate::logbook::flush_repeats();
    let tail = crate::logbook::path().and_then(|p| porthole_report::read_tail(&p, 256 * 1024).ok()).map(|(tail, _)| tail).unwrap_or_default();
    let log = String::from_utf8_lossy(&tail);
    let lines: Vec<&str> = log.lines().collect();
    let mut kept = lines[lines.len().saturating_sub(LOG_TAIL_LINES)..].join("\n");
    kept.push('\n');
    String::from_utf8_lossy(&porthole_report::with_snapshot(snapshot, kept.as_bytes())).into_owned()
}

/// The startup line, before the ring has anything.
pub fn log_now() {
    crate::logbook::line(&Sample::now(None, None, None).line());
}

fn check(watch: &Watch, s: &Sample) -> Option<(Trigger, u64)> {
    let again = |trigger: Trigger, value: u64| {
        watch.fired.iter().find(|(t, _)| *t == trigger).is_none_or(|(_, at)| value >= at.saturating_mul(2))
    };
    let base = watch.baseline;
    let ram = s.ram_mb();
    let over_base = base.is_some_and(|b| {
        ram >= b.ram_mb().saturating_mul(HARD_FACTOR) && ram >= b.ram_mb() + HARD_MIN_CLIMB_MB
    });
    if (ram >= HARD_MB || over_base) && again(Trigger::Memory, ram) {
        return Some((Trigger::Memory, ram));
    }
    if !watch.fired.iter().any(|(t, _)| *t == Trigger::SlowClimb)
        && let Some(climb) = slow_climb(&watch.ring, s.at_secs)
    {
        return Some((Trigger::SlowClimb, climb));
    }
    if let (Some(gpu), Some(start)) = (s.gpu_mb, base.and_then(|b| b.gpu_mb)) {
        let climb = gpu.saturating_sub(start);
        if climb >= GPU_CLIMB_MB && again(Trigger::Graphics, climb) {
            return Some((Trigger::Graphics, climb));
        }
    }
    if s.handles >= HANDLES && again(Trigger::Handles, s.handles) {
        return Some((Trigger::Handles, s.handles));
    }
    None
}

/// The climb in MB over the last three hours, when a straight line through them rises fast enough.
fn slow_climb(ring: &VecDeque<Sample>, now: u64) -> Option<u64> {
    let first = ring.front()?;
    if now < first.at_secs + SLOW_WINDOW_SECS {
        return None;
    }
    let window: Vec<&Sample> = ring.iter().filter(|s| s.at_secs + SLOW_WINDOW_SECS >= now).collect();
    let (first, last) = (window.first()?, window.last()?);
    let climb = last.ram_mb().saturating_sub(first.ram_mb());
    if climb < SLOW_MIN_CLIMB_MB || window.len() < 3 {
        return None;
    }
    let n = window.len() as f64;
    let hours = |s: &Sample| s.at_secs as f64 / 3600.0;
    let mean_t = window.iter().map(|s| hours(s)).sum::<f64>() / n;
    let mean_m = window.iter().map(|s| s.ram_mb() as f64).sum::<f64>() / n;
    let (mut num, mut den) = (0.0, 0.0);
    for s in &window {
        num += (hours(s) - mean_t) * (s.ram_mb() as f64 - mean_m);
        den += (hours(s) - mean_t).powi(2);
    }
    (den > 0.0 && num / den >= SLOW_RATE_MB_PER_H).then_some(climb)
}

fn describe(trigger: Trigger) -> &'static str {
    match trigger {
        Trigger::Memory => "RAM past the limit",
        Trigger::SlowClimb => "RAM climbing steadily",
        Trigger::Graphics => "graphics memory climbing",
        Trigger::Handles => "open handles past the limit",
        Trigger::Requested => "asked for",
        Trigger::Report => "an issue report",
        Trigger::Kept => "kept beside the log",
        Trigger::Panic => "a panic",
    }
}

/// Bumped when a section is renamed or its lines change shape; added sections do not count.
const FORMAT: u32 = 3;

/// The whole program at one moment, compact, to go on top of a log: `[section]` blocks, each a
/// few lines its owner wrote. Parts of the program publish theirs through `porthole_core::census`, addons through
/// `porthole.snapshot`, so a new part shows up here without this file changing. Ids are masked
/// the way the log masks them, so the two can be read side by side.
fn snapshot(watch: &Watch, trigger: Trigger, s: &Sample, state: &str) -> String {
    let mut out = String::new();
    // The first line matches the log's, so the report is named after the build that wrote it.
    let _ = writeln!(out, "{}", crate::logbook::header());
    let _ = writeln!(out, "snapshot {FORMAT}: {}", describe(trigger));
    let up = s.at_secs;
    let _ = writeln!(out, "uptime: {}h {:02}m {:02}s, arch {}", up / 3600, up / 60 % 60, up % 60, std::env::consts::ARCH);
    let _ = writeln!(out, "\n[system]\n{}", system().trim_end());
    let ram = s.ram_mb();
    let _ = writeln!(
        out,
        "\n[memory]\nRAM: {ram} MB, of which {} MB is Porthole's own heap and {} MB program code and what Steam's library, the graphics driver and system libraries hold",
        s.heap_mb,
        ram.saturating_sub(s.heap_mb),
    );
    match (s.gpu_mb, s.gpu_shared_mb) {
        (Some(total), Some(shared)) => {
            let _ = writeln!(
                out,
                "graphics memory: {total} MB, of which {} MB is on the graphics card and {shared} MB system RAM shared with it",
                total.saturating_sub(shared)
            );
        }
        (Some(total), None) => {
            let _ = writeln!(out, "graphics memory: {total} MB, not split into graphics card and shared memory here");
        }
        (None, _) => out.push_str("graphics memory: not measured here\n"),
    }
    let _ = writeln!(out, "now: {}", s.line());
    match watch.baseline {
        Some(b) => {
            let _ = writeln!(out, "at {} min: {}", b.at_secs / 60, b.line());
        }
        None => out.push_str("no baseline yet (the first 10 minutes)\n"),
    }
    let _ = writeln!(out, "\n[state]\n{}", state.trim_end());
    for (name, text, age) in porthole_core::census::sections() {
        let _ = writeln!(out, "\n[{name}] written {} s ago\n{}", age.as_secs(), text.trim_end());
    }
    out.push_str("\n[collections]\n");
    for (name, size) in porthole_core::census::read() {
        let _ = writeln!(out, "{name} {size}");
    }
    let _ = writeln!(out, "\n[handles]\n{}", handle_kinds().trim_end());
    let _ = writeln!(out, "\n[threads]\n{}", thread_names().trim_end());
    let _ = writeln!(out, "\n[loaded from outside the system]\n{}", foreign_modules().trim_end());
    out.push_str("\n[samples] minute, memory MB, private MB, RAM MB, swap MB, heap MB, graphics MB, handles, threads, frames built, frames drawn\n");
    let opt = |v: Option<u64>| v.map_or(String::new(), |v| v.to_string());
    for x in &watch.ring {
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{}",
            x.at_secs / 60,
            x.mem_mb,
            x.private_mb,
            x.ram_mb(),
            x.swap_mb,
            x.heap_mb,
            opt(x.gpu_mb),
            x.handles,
            opt(x.threads),
            opt(x.views),
            opt(x.drawn),
        );
    }
    crate::logbook::redact(&out).into_owned()
}

/// The machine around the program: what a report of "it does not work here" needs first.
fn system() -> String {
    let cpus = std::thread::available_parallelism().map_or(0, |n| n.get());
    format!("{}, {cpus} processors, locale {}\n{}", os_version(), locale(), surroundings())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn locale() -> String {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    env("LC_ALL").or(env("LANG")).unwrap_or("?".into())
}

#[cfg(windows)]
fn locale() -> String {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }
    let mut name = [0u16; 85];
    // SAFETY: the buffer is LOCALE_NAME_MAX_LENGTH long and its length is passed with it.
    let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    if len <= 1 { "?".into() } else { String::from_utf16_lossy(&name[..len as usize - 1]) }
}

/// Asked once: it starts a process, which a snapshot at a crash has no time for.
#[cfg(target_os = "macos")]
fn locale() -> String {
    static LOCALE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    LOCALE
        .get_or_init(|| {
            let out = std::process::Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLocale"]).output();
            let name = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
            if name.is_empty() || name.len() > 40 { "?".into() } else { name }
        })
        .clone()
}

/// Memory, load and what the program runs inside of.
#[cfg(target_os = "linux")]
fn surroundings() -> String {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mb = |key: &str| meminfo.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) / 1024;
    let load = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let load: Vec<&str> = load.split_whitespace().take(3).collect();
    let mut around = Vec::new();
    for (name, what) in [("XDG_SESSION_TYPE", "session"), ("XDG_CURRENT_DESKTOP", "desktop")] {
        around.push(format!("{what} {}", env(name).unwrap_or("?".into())));
    }
    for (present, what) in [
        (env("GAMESCOPE_WAYLAND_DISPLAY").is_some(), "inside gamescope"),
        (env("SteamDeck").is_some(), "Steam Deck"),
        (env("FLATPAK_ID").is_some() || std::path::Path::new("/.flatpak-info").exists(), "Flatpak"),
        (std::path::Path::new("/run/ostree-booted").exists() || std::path::Path::new("/etc/NIXOS").exists(), "image-based system"),
    ] {
        if present {
            around.push(what.to_owned());
        }
    }
    #[cfg(feature = "gui")]
    around.extend(crate::hostside::describe().map(str::to_owned));
    format!("memory {} MB, {} MB free to use, load {}\n{}\n", mb("MemTotal:"), mb("MemAvailable:"), load.join(" "), around.join(", "))
}

#[cfg(not(target_os = "linux"))]
fn surroundings() -> String {
    String::new()
}

#[cfg(target_os = "linux")]
fn os_version() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map_or("Linux", |v| v.trim_matches('"')).to_owned();
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!("{name}, kernel {}", kernel.trim())
}

#[cfg(windows)]
fn os_version() -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    // From the registry, not RtlGetVersion: an ntdll import is among what Smart App Control holds
    // against an unsigned program it has not seen before.
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let dword = |name: &str| -> Option<u32> {
        let (name, mut value, mut len) = (wide(name), 0u32, 4u32);
        // SAFETY: a DWORD read into a u32 of the length passed.
        let read = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut value).cast(), &mut len)
        };
        (read == 0).then_some(value)
    };
    let build = {
        let (name, mut buf, mut len) = (wide("CurrentBuildNumber"), [0u16; 32], 64u32);
        // SAFETY: a string read into a buffer of the byte length passed.
        let read = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
        };
        let chars = (len as usize / 2).min(buf.len());
        if read == 0 { String::from_utf16_lossy(&buf[..chars]).trim_end_matches('\0').parse().unwrap_or(0) } else { 0 }
    };
    let (major, minor) = (dword("CurrentMajorVersionNumber").unwrap_or(10), dword("CurrentMinorVersionNumber").unwrap_or(0));
    // Windows 11 still calls itself 10.0: the build number is what tells them apart.
    if major == 10 && build >= 22000 {
        return format!("Windows 11 build {build}");
    }
    format!("Windows {major}.{minor} build {build}")
}

#[cfg(target_os = "macos")]
fn os_version() -> String {
    // A plist is XML: the version is the string after its key.
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").unwrap_or_default();
    let version = plist.split("<key>ProductVersion</key>").nth(1).and_then(|rest| rest.split("<string>").nth(1)?.split('<').next());
    format!("macOS {}", version.unwrap_or("?"))
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn os_version() -> String {
    std::env::consts::OS.to_owned()
}

/// Grouped by what they point at: a file by its name alone (no folders, which can name the
/// user), a socket or pipe by its kind ("35 socket:[N]").
#[cfg(target_os = "linux")]
fn handle_kinds() -> String {
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for entry in std::fs::read_dir("/proc/self/fd").into_iter().flatten().flatten() {
        let target = std::fs::read_link(entry.path()).map(|p| p.display().to_string()).unwrap_or_default();
        *kinds.entry(fd_kind(&target)).or_default() += 1;
    }
    let mut rows: Vec<(String, usize)> = kinds.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1));
    rows.iter().map(|(k, n)| format!("  {n} {k}\n")).collect()
}

#[cfg(target_os = "linux")]
fn fd_kind(target: &str) -> String {
    if target.starts_with('/') {
        let name = target.rsplit('/').next().unwrap_or_default();
        return format!("file {name}");
    }
    match target.split_once('[') {
        Some((kind, inner)) if inner.trim_end_matches(']').bytes().all(|b| b.is_ascii_digit()) => format!("{kind}[N]"),
        _ => target.to_string(),
    }
}

#[cfg(not(target_os = "linux"))]
fn handle_kinds() -> String {
    "  (counted only, see above)\n".into()
}

#[cfg(target_os = "linux")]
fn thread_names() -> String {
    let mut names: std::collections::BTreeMap<String, usize> = Default::default();
    for entry in std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten() {
        let name = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        *names.entry(name.trim().to_string()).or_default() += 1;
    }
    names.iter().map(|(k, n)| format!("  {n} {k}\n")).collect()
}

#[cfg(not(target_os = "linux"))]
fn thread_names() -> String {
    "  (counted only, see above)\n".into()
}

#[cfg(any(target_os = "linux", windows))]
#[cfg(target_os = "linux")]
fn module_list(names: std::collections::BTreeSet<String>) -> String {
    if names.is_empty() { "  (none)\n".into() } else { format!("  {}\n", names.into_iter().collect::<Vec<_>>().join(", ")) }
}

/// File names only: a full path carries the user's name.
#[cfg(target_os = "linux")]
fn foreign_modules() -> String {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let mut names = std::collections::BTreeSet::new();
    for path in maps.lines().filter_map(|l| l.split_whitespace().nth(5)).filter(|p| p.starts_with('/')) {
        let name = path.rsplit('/').next().unwrap_or(path);
        let system = path.starts_with("/usr/lib") || path.starts_with("/lib");
        let hook = ["VkLayer", "MangoHud", "mangohud", "vkbasalt", "overlay", "obs"].iter().any(|k| name.contains(k));
        // libfoo.so or libfoo.so.1, never ld.so.cache.
        let library = name.ends_with(".so") || name.split_once(".so.").is_some_and(|(_, v)| v.starts_with(|c: char| c.is_ascii_digit()));
        if library && (!system || hook) {
            names.insert(name.to_owned());
        }
    }
    for var in ["LD_PRELOAD", "VK_INSTANCE_LAYERS", "VK_LOADER_LAYERS_ENABLE", "ENABLE_VKBASALT", "MANGOHUD"] {
        if let Ok(value) = std::env::var(var) {
            let short: Vec<&str> = value.split([':', ' ', ',']).filter(|v| !v.is_empty()).map(|v| v.rsplit('/').next().unwrap_or(v)).collect();
            names.insert(format!("{var}={}", short.join(":")));
        }
    }
    module_list(names)
}

/// No DLL is looked for by name on Windows: a program checking for hook DLLs one by one is what
/// Windows' malware models expect of malware. Their effects show in the samples, and a crash
/// names the module it happened in.
#[cfg(not(target_os = "linux"))]
fn foreign_modules() -> String {
    "  (not listed on this system)\n".into()
}

#[cfg(target_os = "linux")]
fn read_process() -> Sample {
    let kb_field = |file: &str, key: &str| -> u64 {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix(key).and_then(|v| v.split_whitespace().next()?.parse().ok())))
            .unwrap_or(0)
    };
    let count = |dir: &str| std::fs::read_dir(dir).map(|d| d.count() as u64).unwrap_or(0);
    Sample {
        mem_mb: kb_field("/proc/self/status", "VmRSS:") / 1024,
        private_mb: kb_field("/proc/self/smaps_rollup", "Anonymous:") / 1024,
        swap_mb: kb_field("/proc/self/status", "VmSwap:") / 1024,
        peak_mb: kb_field("/proc/self/status", "VmHWM:") / 1024,
        handles: count("/proc/self/fd"),
        threads: Some(count("/proc/self/task")),
        malloc_used_mb: glibc_heap().map(|(used, _)| used),
        malloc_free_mb: glibc_heap().map(|(_, free)| free),
        ..Default::default()
    }
}

#[cfg(target_os = "linux")]
fn glibc_heap() -> Option<(u64, u64)> {
    let mb = |bytes: usize| (bytes / (1024 * 1024)) as u64;
    glibc_info().map(|(used, free)| (mb(used), mb(free)))
}

/// Bytes (in use, free) in glibc's arenas.
#[cfg(target_os = "linux")]
fn glibc_info() -> Option<(usize, usize)> {
    #[cfg(target_env = "gnu")]
    {
        // Looked up at run time: the release is linked against glibc 2.17 so it starts on old
        // systems, and mallinfo2 only came with 2.33. Older systems go without these two figures.
        type Mallinfo2 = unsafe extern "C" fn() -> libc::mallinfo2;
        static MALLINFO2: std::sync::OnceLock<Option<Mallinfo2>> = std::sync::OnceLock::new();
        let read = (*MALLINFO2.get_or_init(|| {
            // SAFETY: a symbol lookup in the already loaded C library; the name is a C string.
            let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"mallinfo2".as_ptr()) };
            // SAFETY: glibc's mallinfo2 has exactly this signature.
            (!found.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, Mallinfo2>(found) })
        }))?;
        // SAFETY: mallinfo2 only reads glibc's arena counters, under their locks.
        let info = unsafe { read() };
        Some((info.uordblks + info.hblkhd, info.fordblks))
    }
    #[cfg(not(target_env = "gnu"))]
    None
}

#[cfg(windows)]
fn read_process() -> Sample {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    const MB: usize = 1024 * 1024;
    // SAFETY: plain out-parameters on our own process handle, sized as the call expects.
    unsafe {
        let process = GetCurrentProcess();
        let mut mem: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        mem.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(process, (&raw mut mem).cast::<PROCESS_MEMORY_COUNTERS>(), mem.cb) != 0;
        let mut handles = 0u32;
        let _ = GetProcessHandleCount(process, &mut handles);
        Sample {
            mem_mb: if ok { (mem.WorkingSetSize / MB) as u64 } else { 0 },
            private_mb: if ok { (mem.PrivateUsage / MB) as u64 } else { 0 },
            peak_mb: if ok { (mem.PeakWorkingSetSize / MB) as u64 } else { 0 },
            handles: u64::from(handles),
            ..Default::default()
        }
    }
}

#[cfg(target_os = "macos")]
fn read_process() -> Sample {
    const MB: i64 = 1024 * 1024;
    let vm = mac::vm_info();
    let handles = std::fs::read_dir("/dev/fd").map(|d| d.count() as u64).unwrap_or(0);
    Sample {
        mem_mb: vm.map_or(0, |v| v.phys_footprint / MB as u64),
        private_mb: vm.map_or(0, |v| v.internal / MB as u64),
        peak_mb: vm.map_or(0, |v| (v.ledger_phys_footprint_peak / MB).max(0) as u64),
        gpu_mb: vm.map(|v| ((v.ledger_tag_graphics_footprint + v.ledger_tag_graphics_footprint_compressed) / MB).max(0) as u64),
        handles,
        threads: mac::threads(),
        ..Default::default()
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn read_process() -> Sample {
    Sample::default()
}

#[cfg(target_os = "macos")]
mod mac {
    /// `struct task_vm_info` from <mach/task_info.h> up to revision 3, which added the graphics ledger.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct VmInfo {
        pub virtual_size: u64,
        pub region_count: i32,
        pub page_size: i32,
        pub resident_size: u64,
        pub resident_size_peak: u64,
        pub device: u64,
        pub device_peak: u64,
        pub internal: u64,
        pub internal_peak: u64,
        pub external: u64,
        pub external_peak: u64,
        pub reusable: u64,
        pub reusable_peak: u64,
        pub purgeable_volatile_pmap: u64,
        pub purgeable_volatile_resident: u64,
        pub purgeable_volatile_virtual: u64,
        pub compressed: u64,
        pub compressed_peak: u64,
        pub compressed_lifetime: u64,
        pub phys_footprint: u64,
        pub min_address: u64,
        pub max_address: u64,
        pub ledger_phys_footprint_peak: i64,
        pub ledger_purgeable_nonvolatile: i64,
        pub ledger_purgeable_novolatile_compressed: i64,
        pub ledger_purgeable_volatile: i64,
        pub ledger_purgeable_volatile_compressed: i64,
        pub ledger_tag_network_nonvolatile: i64,
        pub ledger_tag_network_nonvolatile_compressed: i64,
        pub ledger_tag_network_volatile: i64,
        pub ledger_tag_network_volatile_compressed: i64,
        pub ledger_tag_media_footprint: i64,
        pub ledger_tag_media_footprint_compressed: i64,
        pub ledger_tag_media_nofootprint: i64,
        pub ledger_tag_media_nofootprint_compressed: i64,
        pub ledger_tag_graphics_footprint: i64,
        pub ledger_tag_graphics_footprint_compressed: i64,
        pub ledger_tag_graphics_nofootprint: i64,
        pub ledger_tag_graphics_nofootprint_compressed: i64,
        pub ledger_tag_neural_footprint: i64,
        pub ledger_tag_neural_footprint_compressed: i64,
        pub ledger_tag_neural_nofootprint: i64,
        pub ledger_tag_neural_nofootprint_compressed: i64,
    }

    const TASK_VM_INFO: u32 = 22;

    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    }

    pub fn vm_info() -> Option<VmInfo> {
        let mut info = VmInfo::default();
        let mut count = (std::mem::size_of::<VmInfo>() / std::mem::size_of::<i32>()) as u32;
        // SAFETY: asks about our own task; count tells the kernel how much of `info` it may fill.
        let kr = unsafe { task_info(mach_task_self_, TASK_VM_INFO, (&raw mut info).cast(), &mut count) };
        (kr == 0).then_some(info)
    }

    pub fn threads() -> Option<u64> {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        // SAFETY: our own pid, with a buffer of the size we pass.
        let n = unsafe { libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size) };
        (n == size).then_some(info.pti_threadnum as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_carries_every_published_section_with_ids_masked() {
        porthole_core::census::describe("test.links", "76561198000000001: direct".into());
        let text = snapshot(&Watch::default(), Trigger::Requested, &Sample::now(None, None, None), "window: idle");
        porthole_core::census::clear("test.");
        assert!(text.contains(&format!("snapshot {FORMAT}: asked for")), "{text}");
        for section in ["[system]", "[memory]", "[state]\nwindow: idle", "[test.links] written 0 s ago", "[collections]", "[handles]", "[samples]"] {
            assert!(text.contains(section), "{section} missing in {text}");
        }
        assert!(!text.contains("76561198000000001") && text.contains("id#"), "{text}");
        let report = with_log_tail(&text);
        assert!(report.starts_with(text.trim_end()) && report.contains("\n\n[log]\n"), "{report}");
    }

    fn at(min: u64, mem: u64) -> Sample {
        Sample { at_secs: min * 60, mem_mb: mem, ..Default::default() }
    }

    fn watch_with(samples: impl IntoIterator<Item = Sample>) -> Watch {
        let mut w = Watch::default();
        for s in samples {
            if w.baseline.is_none() && s.at_secs >= BASELINE_AT_SECS {
                w.baseline = Some(s);
            }
            w.ring.push_back(s);
        }
        w
    }

    #[test]
    fn the_log_line_keeps_the_fields_crash_triage_reads() {
        let line = Sample { mem_mb: 120, heap_mb: 40, handles: 30, threads: Some(7), gpu_mb: Some(260), views: Some(12), ..Default::default() }.line();
        assert!(line.starts_with("resources: rss=120MB "), "{line}");
        assert!(line.contains(" heap=40MB "), "{line}");
        assert!(line.contains(if cfg!(windows) { " handles=30" } else { " fds=30" }), "{line}");
        assert!(line.ends_with(" threads=7 gpu=260MB frames=12/min"), "{line}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn open_files_show_their_kind_without_folders_or_ids() {
        assert_eq!(fd_kind("socket:[48213]"), "socket:[N]");
        assert_eq!(fd_kind("anon_inode:[eventpoll]"), "anon_inode:[eventpoll]");
        assert_eq!(fd_kind("/home/someone/.config/porthole/porthole.log"), "file porthole.log");
    }

    #[test]
    fn memory_the_system_moved_out_still_counts() {
        let mut s = at(30, 300);
        if cfg!(windows) {
            s.private_mb = 1500;
        } else {
            s.swap_mb = 1200;
        }
        let w = watch_with([s]);
        assert_eq!(check(&w, &s).map(|(t, _)| t), Some(Trigger::Memory));
    }

    #[test]
    fn a_flat_run_fires_nothing() {
        let w = watch_with((0..400).map(|m| at(m, 60 + m % 3)));
        assert_eq!(check(&w, w.ring.back().unwrap()), None);
    }

    #[test]
    fn four_times_the_settled_size_fires_and_again_only_at_double() {
        let mut w = watch_with((0..30).map(|m| at(m, 100)));
        let s = at(31, 420);
        assert_eq!(check(&w, &s), Some((Trigger::Memory, 420)));
        w.fired.push((Trigger::Memory, 420));
        assert_eq!(check(&w, &at(32, 800)), None);
        assert_eq!(check(&w, &at(33, 840)), Some((Trigger::Memory, 840)));
    }

    #[test]
    fn a_small_process_doubling_is_not_a_leak() {
        let w = watch_with((0..30).map(|m| at(m, 40)));
        assert_eq!(check(&w, &at(31, 170)), None);
    }

    #[test]
    fn a_steady_climb_over_three_hours_fires_once() {
        let mut w = watch_with((0..=200).map(|m| at(m, 200 + 2 * m)));
        let last = *w.ring.back().unwrap();
        assert!(matches!(check(&w, &last), Some((Trigger::SlowClimb, c)) if c >= 300));
        w.fired.push((Trigger::SlowClimb, 360));
        assert_eq!(check(&w, &last), None);
    }

    #[test]
    fn a_step_that_then_stays_flat_is_not_a_slow_climb() {
        let w = watch_with((0..=200).map(|m| at(m, if m < 20 { 100 } else { 330 })));
        let last = *w.ring.back().unwrap();
        assert_eq!(slow_climb(&w.ring, last.at_secs), None);
    }

    #[test]
    fn the_snapshot_tells_ram_from_graphics_memory() {
        let s = Sample { mem_mb: 300, heap_mb: 40, gpu_mb: Some(900), gpu_shared_mb: Some(100), ..Default::default() };
        let text = snapshot(&Watch::default(), Trigger::Requested, &s, "");
        assert!(text.contains(&format!("\nRAM: {} MB, of which 40 MB is Porthole's own heap", s.ram_mb())), "{text}");
        assert!(text.contains("\ngraphics memory: 900 MB, of which 800 MB is on the graphics card and 100 MB system RAM"), "{text}");
        assert!(s.line().contains(" gpu=900MB gpu_shared=100MB"), "{}", s.line());
        let unsplit = Sample { gpu_shared_mb: None, ..s };
        let text = snapshot(&Watch::default(), Trigger::Requested, &unsplit, "");
        assert!(text.contains("\ngraphics memory: 900 MB, not split"), "{text}");
    }

    #[test]
    fn graphics_climb_counts_from_the_settled_value() {
        let mut w = watch_with((0..30).map(|m| Sample { gpu_mb: Some(300), ..at(m, 100) }));
        w.baseline = Some(Sample { gpu_mb: Some(300), ..at(10, 100) });
        let s = Sample { gpu_mb: Some(2000), ..at(40, 100) };
        assert_eq!(check(&w, &s), Some((Trigger::Graphics, 1700)));
    }
}
