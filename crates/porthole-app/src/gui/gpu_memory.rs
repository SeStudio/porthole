//! The window's own GPU memory, and when to rebuild the window to give it back.
//!
//! Some drivers and overlay layers keep memory per presented frame that only comes back when the
//! device is dropped. Closing the last window drops it (the tray round trip users found), so the
//! guard does the same once usage has clearly climbed, at most a few times per run.

use std::time::{Duration, Instant};

/// MiB of GPU memory this process holds, or None where the platform does not say.
pub fn own_usage_mib() -> Option<u64> {
    own_usage().map(|gpu| gpu.dedicated_mb + gpu.shared_mb)
}

/// The same, split into what is on the graphics card and what is system RAM given to it.
pub fn own_usage() -> Option<crate::memwatch::Gpu> {
    #[cfg(target_os = "linux")]
    {
        linux::usage()
    }
    #[cfg(windows)]
    {
        dxgi::usage()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;

    /// Sums every DRM client this process opened, counted once per client id.
    pub fn usage() -> Option<crate::memwatch::Gpu> {
        let mut seen = HashSet::new();
        let (mut dedicated, mut shared) = (0u64, 0u64);
        let mut any = false;
        for entry in std::fs::read_dir("/proc/self/fdinfo").ok()?.flatten() {
            let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
            let Some((card, system)) = client_kib(&text, &mut seen) else { continue };
            dedicated += card;
            shared += system;
            any = true;
        }
        any.then_some(crate::memwatch::Gpu { dedicated_mb: dedicated / 1024, shared_mb: shared / 1024 })
    }

    /// KiB on the card (VRAM, Intel's local memory) and in system RAM given to the GPU (GTT).
    pub(super) fn client_kib(fdinfo: &str, seen: &mut HashSet<String>) -> Option<(u64, u64)> {
        let id = fdinfo.lines().find_map(|l| l.strip_prefix("drm-client-id:"))?.trim();
        if !seen.insert(id.to_string()) {
            return None;
        }
        // drm-total-* is the common key set; older amdgpu kernels only have drm-memory-*.
        let prefix = if fdinfo.contains("\ndrm-total-") { "drm-total-" } else { "drm-memory-" };
        let (mut card, mut system) = (0, 0);
        let mut found = false;
        for line in fdinfo.lines() {
            let Some(rest) = line.strip_prefix(prefix) else { continue };
            let Some((region, value)) = rest.split_once(':') else { continue };
            // Plain CPU-side buffers are ordinary RAM, already in the resident size; Intel's xe
            // keeps its engines' clock ticks under the same prefix (drm-total-cycles-rcs).
            if region.starts_with("cpu") || region.starts_with("cycles") {
                continue;
            }
            if let Some(v) = parse_kib(value) {
                if region.starts_with("vram") || region.starts_with("local") {
                    card += v;
                } else {
                    system += v;
                }
                found = true;
            }
        }
        found.then_some((card, system))
    }

    fn parse_kib(value: &str) -> Option<u64> {
        let mut parts = value.split_whitespace();
        let n: u64 = parts.next()?.parse().ok()?;
        Some(match parts.next() {
            Some("KiB") => n,
            Some("MiB") => n * 1024,
            Some("GiB") => n * 1024 * 1024,
            _ => n / 1024,
        })
    }
}

#[cfg(windows)]
mod dxgi {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
        DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::core::Interface;

    /// This process's usage on every graphics adapter, as DXGI reports it to the program itself.
    pub fn usage() -> Option<crate::memwatch::Gpu> {
        // SAFETY: DXGI's factory and adapter calls, on objects that live through this function.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let (mut card, mut system, mut any) = (0u64, 0u64, false);
            for index in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(index) else { break };
                let software = adapter.GetDesc1().is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0);
                let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else { continue };
                if software {
                    continue;
                }
                let query = |group: DXGI_MEMORY_SEGMENT_GROUP| {
                    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                    adapter.QueryVideoMemoryInfo(0, group, &mut info).ok().map(|()| info)
                };
                let Some(local) = query(DXGI_MEMORY_SEGMENT_GROUP_LOCAL) else { continue };
                let non_local = query(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL).unwrap_or_default();
                any = true;
                // An integrated GPU has no non-local budget: its one pool is system RAM.
                if non_local.Budget == 0 {
                    system += local.CurrentUsage;
                } else {
                    card += local.CurrentUsage;
                    system += non_local.CurrentUsage;
                }
            }
            any.then_some(crate::memwatch::Gpu { dedicated_mb: card >> 20, shared_mb: system >> 20 })
        }
    }
}

/// Usage must settle this long after a window opens before it counts as the baseline.
const WARMUP: Duration = Duration::from_secs(120);
/// Climb over the baseline that calls for a rebuild the next time the user comes back.
const CLIMB_MIB: u64 = 1536;
/// Climb that calls for one at once while the user is in the window.
const HARD_CLIMB_MIB: u64 = 4096;
const COOLDOWN: Duration = Duration::from_secs(30 * 60);

/// Never rebuilds while the user is elsewhere: a new window can take focus from a game or knock it
/// out of fullscreen, and no platform here lets it open without being activated.
#[derive(Debug, Default)]
pub struct Guard {
    opened: Option<Instant>,
    baseline: Option<u64>,
    /// The last usage that was over CLIMB_MIB, waiting for the user to come back.
    due: Option<u64>,
    last_rebuild: Option<Instant>,
    /// Usage when the last rebuild started, to tell whether it gave memory back.
    before_rebuild: Option<u64>,
    gave_up: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Fine,
    Rebuild { baseline: u64, usage: u64 },
    /// A rebuild did not give memory back, so the guard stops for this run.
    GaveUp { before: u64, after: u64 },
}

impl Guard {
    pub fn window_opened(&mut self, now: Instant) {
        self.opened = Some(now);
        self.baseline = None;
        self.due = None;
    }

    pub fn window_closed(&mut self) {
        self.opened = None;
        self.baseline = None;
        self.due = None;
    }

    /// `usage` from own_usage_mib; `focused` and `visible` describe the main window right now.
    pub fn sample(&mut self, now: Instant, usage: u64, focused: bool, visible: bool) -> Verdict {
        let Some(opened) = self.opened else { return Verdict::Fine };
        if self.gave_up || now.duration_since(opened) < WARMUP {
            return Verdict::Fine;
        }
        let baseline = (*self.baseline.get_or_insert(usage)).min(usage);
        self.baseline = Some(baseline);
        if let Some(before) = self.before_rebuild.take() {
            // The first settled sample after a rebuild: it either came back down or it never will.
            if baseline + CLIMB_MIB / 2 > before {
                self.gave_up = true;
                return Verdict::GaveUp { before, after: baseline };
            }
        }
        let climb = usage - baseline;
        self.due = (climb >= CLIMB_MIB).then_some(usage);
        if focused && visible && climb >= HARD_CLIMB_MIB {
            return self.rebuild(now);
        }
        Verdict::Fine
    }

    /// The user is back in the window, so a rebuild now replaces what they are looking at anyway.
    pub fn focus_gained(&mut self, now: Instant) -> Verdict {
        if self.due.is_none() || self.gave_up || self.opened.is_none() {
            return Verdict::Fine;
        }
        self.rebuild(now)
    }

    fn rebuild(&mut self, now: Instant) -> Verdict {
        let (Some(baseline), Some(usage)) = (self.baseline, self.due) else { return Verdict::Fine };
        let rested = self.last_rebuild.is_none_or(|t| now.duration_since(t) >= COOLDOWN);
        if !rested {
            return Verdict::Fine;
        }
        self.last_rebuild = Some(now);
        self.before_rebuild = Some(usage);
        self.due = None;
        Verdict::Rebuild { baseline, usage }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened_guard(t0: Instant) -> Guard {
        let mut g = Guard::default();
        g.window_opened(t0);
        g
    }

    #[test]
    fn waits_for_the_user_to_come_back() {
        let t0 = Instant::now();
        let mut g = opened_guard(t0);
        assert_eq!(g.sample(t0 + Duration::from_secs(10), 9000, false, true), Verdict::Fine);
        let t = t0 + WARMUP;
        assert_eq!(g.focus_gained(t), Verdict::Fine);
        assert_eq!(g.sample(t, 300, false, true), Verdict::Fine);
        assert_eq!(g.sample(t + Duration::from_secs(60), 2000, false, true), Verdict::Fine);
        assert_eq!(g.sample(t + Duration::from_secs(120), 2400, false, true), Verdict::Fine);
        assert_eq!(g.focus_gained(t + Duration::from_secs(130)), Verdict::Rebuild { baseline: 300, usage: 2400 });
    }

    #[test]
    fn a_climb_that_falls_back_is_not_due() {
        let t = Instant::now() + WARMUP;
        let mut g = opened_guard(t - WARMUP);
        g.sample(t, 300, false, true);
        g.sample(t, 2000, false, true);
        g.sample(t, 400, false, true);
        assert_eq!(g.focus_gained(t), Verdict::Fine);
    }

    #[test]
    fn only_a_hard_climb_rebuilds_in_use() {
        let t = Instant::now() + WARMUP;
        let mut g = opened_guard(t - WARMUP);
        g.sample(t, 300, true, true);
        assert_eq!(g.sample(t, 3000, true, true), Verdict::Fine);
        assert_eq!(g.sample(t, 4500, false, true), Verdict::Fine);
        assert_eq!(g.sample(t, 4500, true, false), Verdict::Fine);
        assert_eq!(g.sample(t, 4500, true, true), Verdict::Rebuild { baseline: 300, usage: 4500 });
    }

    #[test]
    fn gives_up_when_a_rebuild_does_not_help() {
        let t0 = Instant::now();
        let mut g = opened_guard(t0);
        let t = t0 + WARMUP;
        g.sample(t, 300, false, true);
        g.sample(t, 2000, false, true);
        assert!(matches!(g.focus_gained(t), Verdict::Rebuild { .. }));
        g.window_closed();
        g.window_opened(t);
        assert_eq!(g.sample(t + WARMUP, 1900, false, true), Verdict::GaveUp { before: 2000, after: 1900 });
        g.sample(t + COOLDOWN * 2, 9000, false, true);
        assert_eq!(g.focus_gained(t + COOLDOWN * 2), Verdict::Fine);
    }

    #[test]
    fn rebuilds_keep_coming_with_the_cooldown_between() {
        let mut t = Instant::now();
        let mut g = opened_guard(t);
        let mut rebuilds = 0;
        for _ in 0..10 {
            t += WARMUP;
            g.sample(t, 300, false, true);
            g.sample(t, 2000, false, true);
            if matches!(g.focus_gained(t), Verdict::Rebuild { .. }) {
                rebuilds += 1;
                g.window_closed();
                g.window_opened(t);
                t += WARMUP;
                g.sample(t, 300, false, true);
                g.sample(t, 2000, false, true);
                assert_eq!(g.focus_gained(t), Verdict::Fine, "cooldown");
                g.window_opened(t);
            }
            t += COOLDOWN;
        }
        assert_eq!(rebuilds, 10);
    }

    /// Some on any machine with a graphics adapter, even before this process draws anything.
    #[cfg(windows)]
    #[test]
    fn reads_this_process_through_dxgi() {
        let usage = dxgi::usage();
        println!("this process: {usage:?}");
        assert!(usage.is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_fdinfo_once_per_client() {
        let info = "pos:\t0\ndrm-driver:\tamdgpu\ndrm-client-id:\t42\ndrm-total-cpu:\t900 KiB\n\
                    drm-total-gtt:\t2048 KiB\ndrm-total-vram:\t3 MiB\ndrm-memory-vram:\t3072 KiB\n";
        let mut seen = std::collections::HashSet::new();
        assert_eq!(linux::client_kib(info, &mut seen), Some((3072, 2048)));
        assert_eq!(linux::client_kib(info, &mut seen), None);
        let old = "drm-client-id:\t7\ndrm-memory-vram:\t1024 KiB\ndrm-memory-gtt:\t1024 KiB\n";
        assert_eq!(linux::client_kib(old, &mut seen), Some((1024, 1024)));
        let xe = "drm-driver:\txe\ndrm-client-id:\t9\ndrm-cycles-rcs:\t28257900\ndrm-total-cycles-rcs:\t7655183225\n\
                  drm-total-gtt:\t4 MiB\ndrm-total-vram0:\t25600 KiB\ndrm-resident-vram0:\t25600 KiB\n";
        assert_eq!(linux::client_kib(xe, &mut seen), Some((25600, 4096)), "engine clock ticks are not memory");
    }
}
