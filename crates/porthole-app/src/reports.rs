//! Reports waiting for the user's yes: a crash log from an earlier run or a memory snapshot. They
//! sit beside the log until sent, discarded, a week old, or offered five times.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
const MAX_OFFERS: u32 = 5;
const MAX_KEPT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Crash,
    Memory,
}

impl Kind {
    fn suffix(self) -> &'static str {
        match self {
            Kind::Crash => "crash",
            Kind::Memory => "memory",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pending {
    pub path: PathBuf,
    pub kind: Kind,
    /// Seconds since the report was saved.
    pub age_secs: u64,
    /// The memory figure the report was saved at, for the question.
    pub memory_mb: Option<u64>,
    /// Saved for open files and handles rather than memory.
    pub handles: bool,
    /// A snapshot the user asked for, not one a trigger saved.
    pub requested: bool,
}

fn dir() -> Option<PathBuf> {
    crate::logbook::log_dir().map(|d| d.join("reports"))
}

fn offers_file(path: &Path) -> PathBuf {
    path.with_extension("offered")
}

fn offers(path: &Path) -> u32 {
    std::fs::read_to_string(offers_file(path)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub fn save(kind: Kind, text: &str) -> Option<PathBuf> {
    let dir = dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // A second report within the same second must not replace the first.
    let path = (1..)
        .map(|n| match n {
            1 => dir.join(format!("{secs}-{}.log", kind.suffix())),
            n => dir.join(format!("{secs}-{n}-{}.log", kind.suffix())),
        })
        .find(|p| !p.exists())?;
    std::fs::write(&path, text).ok()?;
    for old in pending().into_iter().skip(MAX_KEPT) {
        discard(&old);
    }
    Some(path)
}

/// Newest first; drops what has expired on the way.
pub fn pending() -> Vec<Pending> {
    let Some(dir) = dir() else { return Vec::new() };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let kind = match name.strip_suffix(".log").and_then(|n| n.rsplit_once('-')) {
            Some((_, "crash")) => Kind::Crash,
            Some((_, "memory")) => Kind::Memory,
            _ => continue,
        };
        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
        let (memory_mb, handles, requested) = memory_details(&path, kind);
        let item = Pending { memory_mb, handles, requested, path, kind, age_secs: age.as_secs() };
        if age > KEEP_FOR || offers(&item.path) >= MAX_OFFERS {
            discard(&item);
            continue;
        }
        out.push(item);
    }
    out.sort_by_key(|p| p.age_secs);
    out
}

fn memory_details(path: &Path, kind: Kind) -> (Option<u64>, bool, bool) {
    if kind != Kind::Memory {
        return (None, false, false);
    }
    let Ok(text) = std::fs::read_to_string(path) else { return (None, false, false) };
    // 3.0 wrote "memory report: <why>"; one of those may still be waiting after an update.
    let what = text.lines().take(3).find_map(|l| l.strip_prefix("snapshot ").or_else(|| l.strip_prefix("memory report: "))).unwrap_or_default();
    let (handles, requested) = (what.contains("handles"), what.contains("asked for"));
    // The figure that set the report off, as memwatch counts it: RAM since 3.1.2; before, what the
    // process held, swapped-out memory included. A graphics report is about graphics memory.
    let now = text.lines().find_map(|l| l.strip_prefix("now: ")).unwrap_or_default();
    let figure = |name: &str| now.split_whitespace().find_map(|w| w.strip_prefix(name)?.strip_suffix("MB")?.parse::<u64>().ok());
    let mb = match figure("gpu=") {
        Some(gpu) if what.contains("graphics") => Some(gpu),
        _ if figure("ram=").is_some() => figure("ram="),
        _ if cfg!(windows) => figure("rss=").map(|rss| rss.max(figure("private=").unwrap_or(0))),
        _ => figure("rss=").map(|rss| rss + figure("swap=").unwrap_or(0)),
    };
    (mb, handles, requested)
}

/// When it was saved, from its file name, as a UTC date and time.
pub fn saved_at(report: &Pending) -> String {
    let secs = report
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.split('-').next()?.parse::<u64>().ok())
        .unwrap_or(0);
    let (y, mo, d, h, mi, _) = porthole_report::civil_utc(secs);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
}

pub fn offered(report: &Pending) {
    let _ = std::fs::write(offers_file(&report.path), (offers(&report.path) + 1).to_string());
}

pub fn discard(report: &Pending) {
    let _ = std::fs::remove_file(&report.path);
    let _ = std::fs::remove_file(offers_file(&report.path));
}

/// What a front end offers at start: with `never`, only the snapshots the user asked for; the
/// reports Porthole saved by itself are dropped.
pub fn to_offer(never: bool) -> Vec<Pending> {
    let mut pending = pending();
    if never {
        pending.retain(|r| {
            if !r.requested {
                discard(r);
            }
            r.requested
        });
    }
    pending
}

pub fn discard_all() {
    for report in pending() {
        discard(&report);
    }
}

/// Blocks for up to a few seconds per transport; discards the report once it went out.
pub fn send(report: &Pending) -> Result<(), String> {
    let result = match report.kind {
        Kind::Crash => porthole_report::send_only(&report.path),
        Kind::Memory => {
            let note = match report.memory_mb {
                Some(mb) => format!("Memory report ({mb} MB)"),
                None => "Memory report".to_string(),
            };
            porthole_report::send_issue(&note, Some(&report.path), None, None)
        }
    };
    if result.is_ok() {
        discard(report);
    }
    result
}

/// Moves a crash of the previous run into the store, for a front end that offers it itself.
pub fn keep_previous_crash() {
    if let Some(crash) = crate::logbook::take_previous_crash() {
        if let Ok(bytes) = porthole_report::read_report(&crash) {
            save(Kind::Crash, &String::from_utf8_lossy(&bytes));
        }
        let _ = std::fs::remove_file(porthole_report::snapshot_beside(&crash));
        let _ = std::fs::remove_file(crash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_saved_by_3_0_is_still_read_for_what_it_is() {
        let dir = std::env::temp_dir().join(format!("porthole-reports-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("1-memory.log");
        std::fs::write(&path, "porthole 3.0.2 on linux\nmemory report: snapshot asked for\nnow: resources: rss=139MB private=40MB\n").unwrap();
        assert_eq!(memory_details(&path, Kind::Memory), (Some(139), false, true));
        std::fs::write(&path, "porthole 3.1.0 on linux\nsnapshot 2: memory climbing steadily\nnow: resources: rss=139MB private=40MB swap=300MB gpu=9MB\n").unwrap();
        let held = if cfg!(windows) { 139 } else { 439 };
        assert_eq!(memory_details(&path, Kind::Memory), (Some(held), false, false));
        std::fs::write(&path, "porthole 3.1.2 on windows\nsnapshot 2: RAM past the limit\nnow: resources: rss=900MB private=1800MB ram=1000MB heap=40MB gpu=800MB gpu_shared=100MB\n").unwrap();
        assert_eq!(memory_details(&path, Kind::Memory), (Some(1000), false, false), "RAM, not RAM and graphics memory together");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
