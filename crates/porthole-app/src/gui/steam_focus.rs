//! Steam picks a controller's layout by the focused X11 window, and a native Wayland window never
//! is one, so over Porthole the controllers stayed on Steam's desktop layout. Steam's own
//! `steam://forceinputappid` link pins its input to an app. The pin changes Steam beyond Porthole,
//! so it is a workaround the player opts into, offered and used only once a run sees Steam keep
//! another layout over Porthole's focused window: a Steam that switches by itself is never pinned.
//! When focus goes, the desktop layout is pinned and the pin cleared at once: Steam switches layouts
//! again on the next X11 window to take focus, and a Wayland one never says so.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Steam's id for its desktop layout.
const DESKTOP: u32 = 413080;
/// Steam switches a layout within a second of focus where it can.
const MISSED_AFTER: Duration = Duration::from_secs(3);
/// Steam not reading its pipe for a moment (restarting): asked again after this, not at every poll.
const RETRY_AFTER: Duration = Duration::from_secs(2);

const ASK: u8 = 0;
const OFF: u8 = 1;
const ON: u8 = 2;
static SETTING: AtomicU8 = AtomicU8::new(ASK);
/// This run saw Steam keep another layout over Porthole's focused window.
static MISSED: AtomicBool = AtomicBool::new(false);
static FOCUSED: AtomicBool = AtomicBool::new(false);
static APP: AtomicU32 = AtomicU32::new(0);
static PIN: Mutex<Pin> = Mutex::new(Pin { pinned: false, released: false, retry_at: None });

/// Once released, never pinned again: the controller thread calls sync until the process ends, and
/// would pin again right behind the release on quit.
struct Pin {
    pinned: bool,
    released: bool,
    retry_at: Option<Instant>,
}

impl Pin {
    /// Whether Steam needs telling to pin (true) or let go.
    fn change(&mut self, want: bool) -> Option<bool> {
        if self.released || self.pinned == want || (want && self.retry_at.is_some_and(|at| Instant::now() < at)) {
            return None;
        }
        self.pinned = want;
        Some(want)
    }

    /// Steam did not take the pin.
    fn failed(&mut self) {
        self.pinned = false;
        self.retry_at = Some(Instant::now() + RETRY_AFTER);
    }

    /// Whether a pin needs letting go.
    fn release(&mut self) -> bool {
        self.released = true;
        std::mem::take(&mut self.pinned)
    }
}

fn pin() -> std::sync::MutexGuard<'static, Pin> {
    PIN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Steam sees which window has focus by itself: an X11 window, or any window under gamescope.
/// Read once, from the controller thread's every poll: main drops a dead WAYLAND_DISPLAY before
/// the window opens, nothing changes the environment after.
pub fn steam_sees_window() -> bool {
    static SEES: OnceLock<bool> = OnceLock::new();
    *SEES.get_or_init(|| {
        std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) || std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some()
    })
}

/// A native Wayland window on a desktop, where Steam needs telling which window has focus.
pub fn wayland_desktop() -> bool {
    cfg!(target_os = "linux") && !steam_sees_window()
}

/// A Wayland desktop, this window native or through XWayland: Steam's mouse cannot move the pointer
/// there (under XWayland it moves one nobody draws), so Porthole may draw its own.
pub fn wayland_session() -> bool {
    static WAYLAND: OnceLock<bool> = OnceLock::new();
    *WAYLAND.get_or_init(|| {
        cfg!(target_os = "linux")
            && std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_none()
            && (wayland_desktop() || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland"))
    })
}

/// Porthole's own pointer: on a Wayland desktop with the setting on. It takes Porthole's layout,
/// which on a native Wayland window may need the workaround.
pub fn pointer_applies(config: &crate::config::Config) -> bool {
    wayland_session() && config.pad_pointer
}

pub fn window_focus(focused: bool, app_id: u32) {
    FOCUSED.store(focused, Ordering::Relaxed);
    APP.store(app_id, Ordering::Relaxed);
    sync();
}

/// The setting, from the start and whenever it changes; None while the player was not asked.
pub fn set_enabled(on: Option<bool>, app_id: u32) {
    SETTING.store(on.map_or(ASK, |on| if on { ON } else { OFF }), Ordering::Relaxed);
    APP.store(app_id, Ordering::Relaxed);
    sync();
}

/// From the controller thread, each poll. True once, when the player should be asked about the
/// workaround: Steam kept another layout on the first controller over Porthole's focused window.
pub fn watch(binds_ours: Option<bool>) -> bool {
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    if !wayland_desktop() || MISSED.load(Ordering::Relaxed) {
        return false;
    }
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    if !FOCUSED.load(Ordering::Relaxed) || binds_ours != Some(false) {
        *since = None;
        return false;
    }
    if since.get_or_insert_with(Instant::now).elapsed() < MISSED_AFTER {
        return false;
    }
    MISSED.store(true, Ordering::Relaxed);
    crate::logbook::line("steam input: Steam kept another controller layout over Porthole's focused window");
    sync();
    SETTING.load(Ordering::Relaxed) == ASK
}

/// Also from the controller thread: Steam Input can come up after the window took focus.
pub fn sync() {
    if !wayland_desktop() || !porthole_steam::input::started() {
        return;
    }
    let want = FOCUSED.load(Ordering::Relaxed) && SETTING.load(Ordering::Relaxed) == ON && MISSED.load(Ordering::Relaxed);
    let mut pin = pin();
    match pin.change(want) {
        None => {}
        Some(true) => {
            if tell_steam(&[APP.load(Ordering::Relaxed)]) {
                crate::logbook::line("steam input: Porthole's layout pinned while its window has focus");
                mark_pinned(true);
            } else {
                pin.failed();
            }
        }
        Some(false) => unpin("steam input: the window lost focus, Steam's desktop layout is back"),
    }
}

/// A pin left behind would keep every controller on Porthole's layout after it closes.
pub fn release() {
    if pin().release() {
        unpin("steam input: Porthole let go, Steam's desktop layout is back");
    }
}

/// A run that was killed or crashed could not let go, and Steam keeps a pin until it restarts.
/// Checked on any Linux session: one under XWayland or X11 never pins, so it would never clear it.
pub fn clear_left_pin() {
    if cfg!(target_os = "linux") && marker().is_some_and(|m| m.exists()) {
        unpin("steam input: cleared the layout pin an earlier run left behind");
    }
}

fn unpin(line: &str) {
    if tell_steam(&[DESKTOP, 0]) {
        crate::logbook::line(line);
    }
    mark_pinned(false);
}

/// One per running Porthole, so a second one starting never clears the first one's pin.
fn marker() -> Option<std::path::PathBuf> {
    crate::logbook::instance_file("steam-pin")
}

fn mark_pinned(on: bool) {
    let Some(path) = marker() else { return };
    let _ = if on { std::fs::write(path, b"") } else { std::fs::remove_file(path) };
}

#[cfg(target_os = "linux")]
fn tell_steam(apps: &[u32]) -> bool {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // ~/.steam is the Steam that started us: a Flatpak Steam's sandbox has its own.
    let Some(home) = std::env::var_os("HOME") else { return false };
    let pipe = std::path::Path::new(&home).join(".steam").join("steam.pipe");
    for app in apps {
        // The line Steam's own steam-runtime-steam-remote writes. Non-blocking: with no Steam
        // reading the pipe the open fails at once.
        let line = format!("'~/.steam/root/ubuntu12_32/steam' 'steam://forceinputappid/{app}'\n");
        let sent = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe)
            .and_then(|mut f| f.write_all(line.as_bytes()));
        if let Err(e) = sent {
            crate::logbook::line(&format!("steam input: could not ask Steam to switch layouts: {e}"));
            return false;
        }
    }
    true
}

#[cfg(not(target_os = "linux"))]
fn tell_steam(_apps: &[u32]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::Pin;
    use std::time::Instant;

    #[test]
    fn a_pin_steam_did_not_take_is_asked_again_later() {
        let mut pin = Pin { pinned: false, released: false, retry_at: None };
        assert_eq!(pin.change(true), Some(true));
        pin.failed();
        assert_eq!(pin.change(true), None, "not at the very next poll");
        pin.retry_at = Some(Instant::now());
        assert_eq!(pin.change(true), Some(true));
    }

    #[test]
    fn nothing_pins_again_after_the_release() {
        let mut pin = Pin { pinned: false, released: false, retry_at: None };
        assert_eq!(pin.change(true), Some(true));
        assert_eq!(pin.change(true), None);
        assert_eq!(pin.change(false), Some(false));
        assert_eq!(pin.change(true), Some(true));
        assert!(pin.release());
        assert_eq!(pin.change(true), None, "the controller thread still syncing on the way out");
        assert!(!pin.release());
    }
}
