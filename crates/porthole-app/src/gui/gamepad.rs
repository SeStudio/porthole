//! Controllers drive the same navigation as the keyboard: d-pad or left stick moves focus, A
//! presses, B goes back, the shoulder buttons step through Tab order. Steam Input comes first (its
//! "menu" action set, which the player can rebind in Steam); without Steam, or while Steam Input
//! sees no controller, they are read straight from the OS (evdev on Linux, XInput on Windows).
//! Ignored while the window is in the background, so a pad playing a game never drives Porthole.
// macOS reads controllers only through Steam Input.
#![cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::focus_nav::{Move, Page};

pub static WINDOW_FOCUSED: AtomicBool = AtomicBool::new(true);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Step(Move),
    /// The right stick, up or down.
    Scroll(Page),
    Confirm,
    Back,
    /// The controller thread moved or clicked Porthole's own pointer (see pad_pointer), the first
    /// time in a while.
    PointerUsed,
    /// Steam keeps its own layout over the window: ask about the workaround (see steam_focus).
    OfferLayoutPin,
}

/// A held direction repeats after this, then at the rate below.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(130);
/// Stick travel, of full scale, that counts as a direction.
const STICK_ON: f32 = 0.6;
const STICK_OFF: f32 = 0.35;
const SCROLL_EVERY: Duration = Duration::from_millis(50);
/// A pause this long ends a pointer gesture.
const POINTER_GESTURE: Duration = Duration::from_millis(500);

/// The right stick as scroll nudges while it is held up or down.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
fn scroll_nudge(y: f32, last: &mut Option<Instant>, now: Instant) -> Option<Input> {
    if y.abs() < STICK_OFF {
        *last = None;
        return None;
    }
    if last.is_some_and(|at| now.duration_since(at) < SCROLL_EVERY) {
        return None;
    }
    *last = Some(now);
    Some(Input::Scroll(if y > 0.0 { Page::NudgeDown } else { Page::NudgeUp }))
}

/// Turns stick and d-pad positions into steps, with key-like repeat while held.
#[derive(Default)]
struct Repeat {
    held: Option<(Move, Instant, bool)>,
}

impl Repeat {
    fn set(&mut self, direction: Option<Move>, now: Instant) -> Option<Move> {
        match (direction, self.held) {
            (None, _) => {
                self.held = None;
                None
            }
            (Some(d), Some((held, _, _))) if d == held => None,
            (Some(d), _) => {
                self.held = Some((d, now, false));
                Some(d)
            }
        }
    }

    fn tick(&mut self, now: Instant) -> Option<Move> {
        let (d, since, repeating) = self.held?;
        let wait = if repeating { REPEAT_EVERY } else { REPEAT_DELAY };
        if now.duration_since(since) >= wait {
            self.held = Some((d, now, true));
            return Some(d);
        }
        None
    }
}

/// "0x054c/0x0ce6,0x057e/0x2009" as Steam sets it: (vendor, product) pairs.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn ignored_devices(list: &str) -> Vec<(u16, u16)> {
    let hex = |v: &str| u16::from_str_radix(v.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
    list.split(',')
        .filter_map(|pair| {
            let (vendor, product) = pair.split_once('/')?;
            Some((hex(vendor)?, hex(product)?))
        })
        .collect()
}

/// An axis value on -1..1 around the middle of its range; 0 when the range is unknown.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn normalise(value: i32, range: Option<(i32, i32)>) -> f32 {
    let Some((lo, hi)) = range else { return 0.0 };
    let middle = (lo as f32 + hi as f32) / 2.0;
    ((value as f32 - middle) / ((hi as f32 - lo as f32) / 2.0)).clamp(-1.0, 1.0)
}

fn stick_direction(x: f32, y: f32, was: Option<Move>) -> Option<Move> {
    let threshold = if was.is_some() { STICK_OFF } else { STICK_ON };
    if x.abs() < threshold && y.abs() < threshold {
        return None;
    }
    Some(if x.abs() > y.abs() {
        if x > 0.0 { Move::Right } else { Move::Left }
    } else if y > 0.0 {
        Move::Down
    } else {
        Move::Up
    })
}

pub fn events() -> impl iced::futures::Stream<Item = Input> {
    use iced::futures::SinkExt;
    iced::stream::channel(32, |mut output: iced::futures::channel::mpsc::Sender<Input>| async move {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let steam_tx = tx.clone();
        std::thread::Builder::new().name("steam-input".into()).spawn(move || poll_steam(steam_tx)).ok();
        std::thread::Builder::new().name("gamepad".into()).spawn(move || poll(tx)).ok();
        while let Some(input) = rx.recv().await {
            if WINDOW_FOCUSED.load(Ordering::Relaxed) {
                let _ = output.send(input).await;
            }
        }
    })
}

/// What the actions held in one Steam Input frame mean, with the same repeat and scroll pace as a
/// pad read from the OS.
#[derive(Default)]
struct SteamPad {
    was: porthole_steam::input::Frame,
    repeat: Repeat,
    scrolled: Option<Instant>,
    pointed: Option<Instant>,
}

impl SteamPad {
    fn read(&mut self, frame: porthole_steam::input::Frame, now: Instant) -> Vec<Input> {
        let mut inputs = Vec::new();
        let presses = [
            (frame.select && !self.was.select, Input::Confirm),
            (frame.back && !self.was.back, Input::Back),
            (frame.previous && !self.was.previous, Input::Step(Move::Previous)),
            (frame.next && !self.was.next, Input::Step(Move::Next)),
        ];
        inputs.extend(presses.into_iter().filter(|(pressed, _)| *pressed).map(|(_, input)| input));
        // Straight into the window, not through the app: each move would rebuild the whole view.
        let mut pointed = false;
        let focused = WINDOW_FOCUSED.load(Ordering::Relaxed);
        if focused && frame.pointer != (0.0, 0.0) {
            super::pad_pointer::moved(frame.pointer.0, frame.pointer.1);
            pointed = true;
        }
        // A press reaches the window only while it has focus; a release always, so no button stays
        // down in a window the player left while holding it.
        let mut kept = frame;
        kept.click &= focused;
        kept.right_click &= focused;
        for (down, was, button) in [(kept.click, self.was.click, iced::mouse::Button::Left), (kept.right_click, self.was.right_click, iced::mouse::Button::Right)] {
            if down != was {
                super::pad_pointer::button(button, down);
                pointed = true;
            }
        }
        if pointed && self.pointed.is_none_or(|at| now.duration_since(at) > POINTER_GESTURE) {
            inputs.push(Input::PointerUsed);
        }
        if pointed {
            self.pointed = Some(now);
        }
        let direction = [(frame.up, Move::Up), (frame.down, Move::Down), (frame.left, Move::Left), (frame.right, Move::Right)]
            .into_iter()
            .find(|(held, _)| *held)
            .map(|(_, d)| d);
        if let Some(step) = self.repeat.set(direction, now).or_else(|| self.repeat.tick(now)) {
            inputs.push(Input::Step(step));
        }
        // Steam's stick points up for positive y.
        inputs.extend(scroll_nudge(-frame.scroll, &mut self.scrolled, now));
        self.was = kept;
        inputs
    }
}

fn poll_steam(tx: tokio::sync::mpsc::UnboundedSender<Input>) {
    let mut pad = SteamPad::default();
    loop {
        let now = Instant::now();
        super::steam_focus::sync();
        let frame = porthole_steam::input::poll();
        if super::steam_focus::watch(porthole_steam::input::binds_ours()) {
            let _ = tx.send(Input::OfferLayoutPin);
        }
        match frame {
            Some(frame) => {
                for input in pad.read(frame, now) {
                    let _ = tx.send(input);
                }
            }
            None => pad = SteamPad::default(),
        }
        if tx.is_closed() {
            return;
        }
        // Faster while the pointer moves: a high-refresh screen would otherwise see it step.
        let pointing = frame.is_some_and(|f| f.pointer != (0.0, 0.0));
        std::thread::sleep(match frame {
            Some(_) if pointing => Duration::from_millis(4),
            Some(_) => Duration::from_millis(8),
            None => Duration::from_millis(250),
        });
    }
}

/// A pad read from the OS speaks only while Steam Input sees no controller: under Steam Input the
/// same pad also shows here (or Steam's virtual one does), and a press would count twice.
fn send_raw(tx: &tokio::sync::mpsc::UnboundedSender<Input>, input: Input) {
    if !porthole_steam::input::active() {
        let _ = tx.send(input);
    }
}

#[cfg(target_os = "linux")]
fn poll(tx: tokio::sync::mpsc::UnboundedSender<Input>) {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    const EV_KEY: u16 = 1;
    const EV_ABS: u16 = 3;
    const BTN_SOUTH: u16 = 0x130;
    const BTN_EAST: u16 = 0x131;
    const BTN_TL: u16 = 0x136;
    const BTN_TR: u16 = 0x137;
    const BTN_DPAD_UP: u16 = 0x220;
    const BTN_DPAD_DOWN: u16 = 0x221;
    const BTN_DPAD_LEFT: u16 = 0x222;
    const BTN_DPAD_RIGHT: u16 = 0x223;
    const ABS_X: u16 = 0;
    const ABS_Y: u16 = 1;
    const ABS_RY: u16 = 4;
    const ABS_HAT0X: u16 = 0x10;
    const ABS_HAT0Y: u16 = 0x11;
    const EVENT_SIZE: usize = 24;
    const RESCAN: Duration = Duration::from_secs(3);

    struct Pad {
        file: std::fs::File,
        stick: (f32, f32),
        /// Each stick axis's (min, max); None when the device does not say, and the stick is then ignored.
        range: [Option<(i32, i32)>; 3],
        right_y: f32,
        scrolled: Option<Instant>,
        hat: (i32, i32),
        repeat: Repeat,
    }

    /// The axis's (min, max) from EVIOCGABS: pads differ (-32768..32767, 0..65535, 0..255).
    fn axis_range(fd: i32, axis: u16) -> Option<(i32, i32)> {
        // struct input_absinfo: value, minimum, maximum, fuzz, flat, resolution (six i32).
        let mut info = [0i32; 6];
        let request = (2u64 << 30) | ((std::mem::size_of_val(&info) as u64) << 16) | ((b'E' as u64) << 8) | (0x40 + u64::from(axis));
        // SAFETY: EVIOCGABS fills exactly one input_absinfo, which `info` is sized for.
        let ok = unsafe { libc::ioctl(fd, request as _, info.as_mut_ptr()) } == 0;
        (ok && info[2] > info[1]).then_some((info[1], info[2]))
    }

    /// A gamepad has the south face button; keyboards and mice do not. Pads Steam Input already
    /// mirrors as its virtual pad are listed in SDL_GAMECONTROLLER_IGNORE_DEVICES, or every press
    /// would count twice.
    fn is_pad(event: &str, ignored: &[(u16, u16)]) -> bool {
        let id = |field: &str| {
            std::fs::read_to_string(format!("/sys/class/input/{event}/device/id/{field}"))
                .ok()
                .and_then(|v| u16::from_str_radix(v.trim(), 16).ok())
        };
        if let (Some(vendor), Some(product)) = (id("vendor"), id("product"))
            && ignored.contains(&(vendor, product))
        {
            return false;
        }
        let caps = std::fs::read_to_string(format!("/sys/class/input/{event}/device/capabilities/key")).unwrap_or_default();
        // Space-separated 64-bit words, highest first; BTN_SOUTH is bit 0x130 = word 4, bit 48.
        let words: Vec<u64> = caps.split_whitespace().rev().filter_map(|w| u64::from_str_radix(w, 16).ok()).collect();
        words.get(BTN_SOUTH as usize / 64).is_some_and(|w| w & (1 << (BTN_SOUTH % 64)) != 0)
    }

    // Steam switches to a game's layout by the focused X11 window. Over a native Wayland window it
    // only does when Porthole pins its layout (steam_focus), which can fail, so the pads Steam asks
    // us to ignore are read here too until Steam's actions arrive.
    let ignored = match super::steam_focus::steam_sees_window() {
        true => ignored_devices(&std::env::var("SDL_GAMECONTROLLER_IGNORE_DEVICES").unwrap_or_default()),
        false => Vec::new(),
    };
    let mut pads: std::collections::HashMap<String, Pad> = std::collections::HashMap::new();
    let mut last_scan: Option<Instant> = None;
    loop {
        let now = Instant::now();
        if last_scan.is_none_or(|t| now.duration_since(t) >= RESCAN) {
            last_scan = Some(now);
            for entry in std::fs::read_dir("/dev/input").into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.starts_with("event") || pads.contains_key(&name) || !is_pad(&name, &ignored) {
                    continue;
                }
                if let Ok(file) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(entry.path()) {
                    use std::os::fd::AsRawFd;
                    let range = [ABS_X, ABS_Y, ABS_RY].map(|axis| axis_range(file.as_raw_fd(), axis));
                    pads.insert(name, Pad { file, stick: (0.0, 0.0), range, right_y: 0.0, scrolled: None, hat: (0, 0), repeat: Repeat::default() });
                }
            }
        }
        let mut gone = Vec::new();
        for (name, pad) in pads.iter_mut() {
            let mut buf = [0u8; EVENT_SIZE * 32];
            loop {
                match pad.file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        for event in buf[..n].chunks_exact(EVENT_SIZE) {
                            let kind = u16::from_ne_bytes([event[16], event[17]]);
                            let code = u16::from_ne_bytes([event[18], event[19]]);
                            let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
                            let input = match (kind, code, value) {
                                (EV_KEY, BTN_SOUTH, 1) => Some(Input::Confirm),
                                (EV_KEY, BTN_EAST, 1) => Some(Input::Back),
                                (EV_KEY, BTN_TL, 1) => Some(Input::Step(Move::Previous)),
                                (EV_KEY, BTN_TR, 1) => Some(Input::Step(Move::Next)),
                                (EV_KEY, BTN_DPAD_UP, 1) => Some(Input::Step(Move::Up)),
                                (EV_KEY, BTN_DPAD_DOWN, 1) => Some(Input::Step(Move::Down)),
                                (EV_KEY, BTN_DPAD_LEFT, 1) => Some(Input::Step(Move::Left)),
                                (EV_KEY, BTN_DPAD_RIGHT, 1) => Some(Input::Step(Move::Right)),
                                (EV_ABS, ABS_HAT0X, v) => {
                                    pad.hat.0 = v.signum();
                                    None
                                }
                                (EV_ABS, ABS_HAT0Y, v) => {
                                    pad.hat.1 = v.signum();
                                    None
                                }
                                (EV_ABS, ABS_X, v) => {
                                    pad.stick.0 = normalise(v, pad.range[0]);
                                    None
                                }
                                (EV_ABS, ABS_Y, v) => {
                                    pad.stick.1 = normalise(v, pad.range[1]);
                                    None
                                }
                                (EV_ABS, ABS_RY, v) => {
                                    pad.right_y = normalise(v, pad.range[2]);
                                    None
                                }
                                _ => None,
                            };
                            if let Some(input) = input {
                                send_raw(&tx, input);
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        gone.push(name.clone());
                        break;
                    }
                }
            }
            let held = pad.repeat.held.map(|(d, _, _)| d);
            let direction = match pad.hat {
                (0, 0) => stick_direction(pad.stick.0, pad.stick.1, held),
                (x, y) => stick_direction(x as f32, y as f32, held),
            };
            if let Some(step) = pad.repeat.set(direction, now).or_else(|| pad.repeat.tick(now)) {
                send_raw(&tx, Input::Step(step));
            }
            if let Some(scroll) = scroll_nudge(pad.right_y, &mut pad.scrolled, now) {
                send_raw(&tx, scroll);
            }
        }
        for name in gone {
            pads.remove(&name);
        }
        if tx.is_closed() {
            return;
        }
        // Nothing to read until the next rescan while no pad is open.
        std::thread::sleep(if pads.is_empty() { RESCAN } else { Duration::from_millis(16) });
    }
}

#[cfg(windows)]
fn poll(tx: tokio::sync::mpsc::UnboundedSender<Input>) {
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT,
        XINPUT_GAMEPAD_DPAD_RIGHT, XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_RIGHT_SHOULDER,
        XINPUT_STATE, XInputGetState,
    };
    let mut previous = [0u16; 4];
    let mut repeats: [Repeat; 4] = Default::default();
    let mut scrolled: [Option<Instant>; 4] = Default::default();
    let mut connected = [true; 4];
    let mut last_check = Instant::now();
    loop {
        let now = Instant::now();
        // A slot with no pad is only asked again every few seconds; XInput is slow to say "none".
        let recheck = now.duration_since(last_check) >= Duration::from_secs(3);
        if recheck {
            last_check = now;
        }
        for slot in 0..4u32 {
            let i = slot as usize;
            if !connected[i] && !recheck {
                continue;
            }
            let mut state: XINPUT_STATE = unsafe { std::mem::zeroed() };
            // SAFETY: XInputGetState fills the state for a slot index below four.
            connected[i] = unsafe { XInputGetState(slot, &mut state) } == 0;
            if !connected[i] {
                continue;
            }
            let pad = state.Gamepad;
            let pressed = pad.wButtons & !previous[i];
            previous[i] = pad.wButtons;
            let presses = [
                (XINPUT_GAMEPAD_A, Input::Confirm),
                (XINPUT_GAMEPAD_B, Input::Back),
                (XINPUT_GAMEPAD_LEFT_SHOULDER, Input::Step(Move::Previous)),
                (XINPUT_GAMEPAD_RIGHT_SHOULDER, Input::Step(Move::Next)),
            ];
            for (bit, input) in presses {
                if pressed & bit != 0 {
                    send_raw(&tx, input);
                }
            }
            let held = repeats[i].held.map(|(d, _, _)| d);
            let dpad = |bit: u16| pad.wButtons & bit != 0;
            let direction = if dpad(XINPUT_GAMEPAD_DPAD_UP) {
                Some(Move::Up)
            } else if dpad(XINPUT_GAMEPAD_DPAD_DOWN) {
                Some(Move::Down)
            } else if dpad(XINPUT_GAMEPAD_DPAD_LEFT) {
                Some(Move::Left)
            } else if dpad(XINPUT_GAMEPAD_DPAD_RIGHT) {
                Some(Move::Right)
            } else {
                // XInput's stick points up for positive y.
                stick_direction(f32::from(pad.sThumbLX) / 32767.0, -f32::from(pad.sThumbLY) / 32767.0, held)
            };
            if let Some(step) = repeats[i].set(direction, now).or_else(|| repeats[i].tick(now)) {
                send_raw(&tx, Input::Step(step));
            }
            if let Some(scroll) = scroll_nudge(-f32::from(pad.sThumbRY) / 32767.0, &mut scrolled[i], now) {
                send_raw(&tx, scroll);
            }
        }
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(if connected.iter().any(|c| *c) { Duration::from_millis(16) } else { Duration::from_secs(3) });
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn poll(_tx: tokio::sync::mpsc::UnboundedSender<Input>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_input_presses_count_once_and_held_directions_repeat() {
        use porthole_steam::input::Frame;
        let mut pad = SteamPad::default();
        let start = Instant::now();
        let held = Frame { select: true, down: true, ..Frame::default() };
        assert_eq!(pad.read(held, start), [Input::Confirm, Input::Step(Move::Down)]);
        assert!(pad.read(held, start + Duration::from_millis(100)).is_empty(), "still held: no second press, no repeat yet");
        assert_eq!(pad.read(held, start + REPEAT_DELAY), [Input::Step(Move::Down)]);
        assert!(pad.read(Frame::default(), start + REPEAT_DELAY * 2).is_empty());
        assert_eq!(pad.read(Frame { back: true, ..Frame::default() }, start + REPEAT_DELAY * 3), [Input::Back]);
        // Stick up is positive in Steam Input, and scrolls the list up.
        assert_eq!(pad.read(Frame { scroll: 0.9, ..Frame::default() }, start + REPEAT_DELAY * 4), [Input::Scroll(Page::NudgeUp)]);
    }

    #[test]
    fn a_held_direction_steps_once_then_repeats() {
        let start = Instant::now();
        let mut r = Repeat::default();
        assert_eq!(r.set(Some(Move::Down), start), Some(Move::Down));
        assert_eq!(r.set(Some(Move::Down), start + Duration::from_millis(50)), None);
        assert_eq!(r.tick(start + Duration::from_millis(100)), None);
        assert_eq!(r.tick(start + REPEAT_DELAY), Some(Move::Down));
        assert_eq!(r.tick(start + REPEAT_DELAY + REPEAT_EVERY), Some(Move::Down));
        assert_eq!(r.set(None, start + Duration::from_secs(2)), None);
        assert_eq!(r.tick(start + Duration::from_secs(3)), None);
    }

    #[test]
    fn steams_ignore_list_parses() {
        assert_eq!(ignored_devices("0x054c/0x0ce6,0x057E/0x2009"), vec![(0x054c, 0x0ce6), (0x057e, 0x2009)]);
        assert_eq!(ignored_devices(""), vec![]);
        assert_eq!(ignored_devices("junk,0x1/zz"), vec![]);
    }

    #[test]
    fn every_axis_range_rests_at_the_middle() {
        assert_eq!(normalise(0, Some((-32768, 32767))).abs() < 0.01, true);
        assert!(normalise(32768, Some((0, 65535))).abs() < 0.01, "an unsigned pad at rest is centred");
        assert!(normalise(128, Some((0, 255))).abs() < 0.01);
        assert!(normalise(255, Some((0, 255))) > 0.99);
        assert_eq!(normalise(40000, None), 0.0);
    }

    #[test]
    fn the_stick_needs_a_firm_push_and_lets_go_late() {
        assert_eq!(stick_direction(0.5, 0.0, None), None);
        assert_eq!(stick_direction(0.7, 0.1, None), Some(Move::Right));
        assert_eq!(stick_direction(0.4, 0.0, Some(Move::Right)), Some(Move::Right));
        assert_eq!(stick_direction(-0.1, -0.9, None), Some(Move::Up));
    }
}
