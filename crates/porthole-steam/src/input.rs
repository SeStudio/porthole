//! Controllers through Steam Input: one action set, "menu", from the action manifest the window
//! hands over (`use_manifest`) before Steam starts. The window's controller thread polls it; while
//! Steam Input sees a controller, the window leaves its own pad reader silent, so a press counts once.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use steamworks::Client;
use steamworks_sys as sys;

const SET: &str = "menu";
/// The same with Porthole's own pointer in place of Steam's mouse (a Wayland desktop).
const POINTER_SET: &str = "pointer";
/// How often the bound buttons are asked again, in polls: the player can rebind them in Steam.
const GLYPHS_EVERY: u32 = 60;
const DESCRIBE_AFTER: u32 = 15;
/// Steam swaps the layout as the window gains and loses focus, so what it binds is read again.
const DESCRIBE_EVERY: u32 = 60;
/// Steam has no action set for a game until a controller's layout is loaded, and logs every ask
/// before that, so the handles are asked for at most this often.
const HANDLES_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
    Previous,
    Next,
    Scroll,
}

const BUTTONS: [(Action, &str); 8] = [
    (Action::Up, "nav_up"),
    (Action::Down, "nav_down"),
    (Action::Left, "nav_left"),
    (Action::Right, "nav_right"),
    (Action::Select, "select"),
    (Action::Back, "back"),
    (Action::Previous, "previous"),
    (Action::Next, "next"),
];

/// The actions the window shows a button for.
const SHOWN: [Action; 5] = [Action::Select, Action::Back, Action::Previous, Action::Next, Action::Scroll];

/// What every controller Steam Input sees holds right now, together.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Frame {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub select: bool,
    pub back: bool,
    pub previous: bool,
    pub next: bool,
    /// Porthole's own pointer: its click buttons, and how far it moved since the last poll.
    pub click: bool,
    pub right_click: bool,
    pub pointer: (f32, f32),
    /// The scroll stick's travel, from -1 (down) to 1 (up).
    pub scroll: f32,
}

impl Frame {
    fn hold(&mut self, action: Action) {
        match action {
            Action::Up => self.up = true,
            Action::Down => self.down = true,
            Action::Left => self.left = true,
            Action::Right => self.right = true,
            Action::Select => self.select = true,
            Action::Back => self.back = true,
            Action::Previous => self.previous = true,
            Action::Next => self.next = true,
            Action::Scroll => {}
        }
    }
}

static MANIFEST: OnceLock<PathBuf> = OnceLock::new();
static PADS: OnceLock<Pads> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SEES: AtomicBool = AtomicBool::new(false);
static PROVEN: AtomicBool = AtomicBool::new(false);
static USE_POINTER: AtomicBool = AtomicBool::new(false);
static GLYPHS_CHANGED: AtomicU64 = AtomicU64::new(0);
/// 0 not read yet, 1 the first controller's layout binds none of Porthole's actions, 2 some.
static BINDS: AtomicU8 = AtomicU8::new(0);

struct Pads {
    client: Client,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    set: sys::InputActionSetHandle_t,
    pointer_set: sys::InputActionSetHandle_t,
    buttons: [sys::InputDigitalActionHandle_t; 8],
    clicks: [sys::InputDigitalActionHandle_t; 2],
    scroll: sys::InputAnalogActionHandle_t,
    pointer: sys::InputAnalogActionHandle_t,
    controller: sys::InputHandle_t,
    /// Polls since the first controller became this one.
    polls_here: u32,
    asked: Option<std::time::Instant>,
    glyphs: Vec<(Action, PathBuf)>,
    described: String,
}

/// The action manifest, for the window's run only: a command-line run reads no controller.
pub fn use_manifest(path: PathBuf) {
    let _ = MANIFEST.set(path);
}

/// Steam Input for this process, once the Steam client is up.
pub(crate) fn start(client: &Client) {
    let Some(manifest) = MANIFEST.get() else { return };
    if PADS.get().is_some() {
        return;
    }
    let input = client.input();
    if !input.init(true) {
        eprintln!("steam input: did not start");
        return;
    }
    let loaded = manifest.to_str().is_some_and(|path| input.set_input_action_manifest_file_path(path));
    eprintln!("steam input: started, action manifest {}", if loaded { "loaded" } else { "refused" });
    let _ = PADS.set(Pads { client: client.clone(), state: Mutex::default() });
}

/// The pointer set in place of the menu one: Porthole draws the pointer, as Steam's cannot move.
pub fn use_pointer(on: bool) {
    USE_POINTER.store(on, Ordering::Relaxed);
}

/// Steam Input is up for this window, with Porthole's action manifest.
pub fn started() -> bool {
    PADS.get().is_some()
}

/// Steam Input sees a controller and has delivered one of Porthole's actions this run, so its layout
/// binds them: a player's own older layout may send a plain gamepad and mouse instead.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Steam Input sees a controller, whichever layout it runs: its button pictures can be shown.
pub fn sees_controller() -> bool {
    SEES.load(Ordering::Relaxed)
}

/// Whether the first controller's layout, as last read, is one of Porthole's: a desktop layout
/// binds none of its actions.
pub fn binds_ours() -> Option<bool> {
    match BINDS.load(Ordering::Relaxed) {
        0 => None,
        n => Some(n == 2),
    }
}

/// Every controller Steam Input sees, read together; None while it sees none or is not up.
pub fn poll() -> Option<Frame> {
    let pads = PADS.get()?;
    let input = pads.client.input();
    input.run_frame();
    let controllers = input.get_connected_controllers();
    SEES.store(!controllers.is_empty(), Ordering::Relaxed);
    if controllers.is_empty() {
        ACTIVE.store(false, Ordering::Relaxed);
        BINDS.store(0, Ordering::Relaxed);
        return None;
    }
    let mut state = pads.state.lock().unwrap_or_else(|e| e.into_inner());
    let missing = state.set == 0 || state.scroll == 0 || state.buttons.contains(&0);
    if missing && state.asked.is_none_or(|at| at.elapsed() >= HANDLES_EVERY) {
        state.asked = Some(std::time::Instant::now());
        state.set = input.get_action_set_handle(SET);
        for (i, (_, name)) in BUTTONS.iter().enumerate() {
            state.buttons[i] = input.get_digital_action_handle(name);
        }
        state.scroll = input.get_analog_action_handle("scroll");
        state.pointer_set = input.get_action_set_handle(POINTER_SET);
        state.clicks = [input.get_digital_action_handle("click"), input.get_digital_action_handle("right_click")];
        state.pointer = input.get_analog_action_handle("pointer");
        let known = state.buttons.iter().chain(&state.clicks).filter(|h| **h != 0).count()
            + usize::from(state.scroll != 0)
            + usize::from(state.pointer != 0);
        if state.set != 0 {
            eprintln!("steam input: the menu actions are ready, {known} of 12 known to Steam");
        }
    }
    if state.controller != controllers[0] {
        state.controller = controllers[0];
        state.polls_here = 0;
        BINDS.store(0, Ordering::Relaxed);
    }
    state.polls_here = state.polls_here.saturating_add(1);
    let set = if USE_POINTER.load(Ordering::Relaxed) && state.pointer_set != 0 { state.pointer_set } else { state.set };
    // A moment after its action set went active, so Steam reports the layout's bindings.
    if state.polls_here == DESCRIBE_AFTER || state.polls_here % DESCRIBE_EVERY == 0 {
        BINDS.store(if bound(&input, &state, controllers[0]).is_empty() { 1 } else { 2 }, Ordering::Relaxed);
        let described = controllers.iter().map(|pad| describe(&input, &state, *pad)).collect::<Vec<_>>().join("; ");
        if described != state.described {
            eprintln!("steam input: {described}");
            state.described = described;
        }
    }
    if state.polls_here == DESCRIBE_AFTER || state.polls_here % GLYPHS_EVERY == 0 {
        let glyphs = glyphs_for(&input, &state, set, controllers[0]);
        if glyphs.len() != state.glyphs.len() {
            let names: Vec<String> =
                glyphs.iter().filter_map(|(_, path)| path.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
            eprintln!("steam input: {} button pictures ({})", glyphs.len(), names.join(", "));
        }
        if glyphs != state.glyphs {
            state.glyphs = glyphs;
            GLYPHS_CHANGED.fetch_add(1, Ordering::Relaxed);
        }
    }
    if state.set == 0 {
        ACTIVE.store(false, Ordering::Relaxed);
        return None;
    }
    let mut frame = Frame::default();
    for &pad in &controllers {
        input.activate_action_set_handle(pad, set);
        for (i, (action, _)) in BUTTONS.iter().enumerate() {
            if input.get_digital_action_data(pad, state.buttons[i]).bState {
                frame.hold(*action);
            }
        }
        if set == state.pointer_set {
            frame.click |= input.get_digital_action_data(pad, state.clicks[0]).bState;
            frame.right_click |= input.get_digital_action_data(pad, state.clicks[1]).bState;
            let moved = input.get_analog_action_data(pad, state.pointer);
            frame.pointer.0 += moved.x;
            frame.pointer.1 += moved.y;
        }
        let scroll = input.get_analog_action_data(pad, state.scroll).y;
        if scroll.abs() > frame.scroll.abs() {
            frame.scroll = scroll;
        }
    }
    if frame != Frame::default() && !PROVEN.swap(true, Ordering::Relaxed) {
        eprintln!("steam input: Porthole's actions arrive; the pad is read only through Steam now");
    }
    ACTIVE.store(PROVEN.load(Ordering::Relaxed), Ordering::Relaxed);
    Some(frame)
}

/// Steam's picture of the button each shown action is bound to, on the first controller. Changes
/// count up the returned number, so the window reloads them only then.
pub fn glyphs() -> (u64, Vec<(Action, PathBuf)>) {
    let changed = GLYPHS_CHANGED.load(Ordering::Relaxed);
    let glyphs = PADS.get().map(|pads| pads.state.lock().unwrap_or_else(|e| e.into_inner()).glyphs.clone()).unwrap_or_default();
    (changed, glyphs)
}

/// What Steam says of a controller: its kind, and which of Porthole's actions its layout binds.
fn describe(input: &steamworks::Input, state: &State, pad: sys::InputHandle_t) -> String {
    let kind = match input.get_input_type_raw(pad) {
        1 => "Steam Controller (2015)".to_owned(),
        2 => "Xbox 360".to_owned(),
        3 => "Xbox".to_owned(),
        4 => "generic".to_owned(),
        5 => "PlayStation 4".to_owned(),
        8..=10 => "Switch".to_owned(),
        12 => "PlayStation 3".to_owned(),
        13 => "PlayStation 5".to_owned(),
        14 => "Steam Deck".to_owned(),
        other => format!("type {other}"),
    };
    let bound = bound(input, state, pad);
    let bound = if bound.is_empty() { "none".to_owned() } else { bound.join(" ") };
    format!("{kind} controller; its layout binds {bound}")
}

fn bound(input: &steamworks::Input, state: &State, pad: sys::InputHandle_t) -> Vec<&'static str> {
    let mut bound: Vec<&str> =
        BUTTONS.iter().zip(state.buttons).filter(|(_, h)| input.get_digital_action_data(pad, *h).bActive).map(|((_, name), _)| *name).collect();
    if input.get_analog_action_data(pad, state.scroll).bActive {
        bound.push("scroll");
    }
    for (name, handle) in [("click", state.clicks[0]), ("right_click", state.clicks[1])] {
        if handle != 0 && input.get_digital_action_data(pad, handle).bActive {
            bound.push(name);
        }
    }
    if state.pointer != 0 && input.get_analog_action_data(pad, state.pointer).bActive {
        bound.push("pointer");
    }
    bound
}

/// The button each shown action is bound to in the controller's layout; with a layout that binds
/// none of them (a player's own older one), the button in the Xbox position Porthole's own pad
/// reader goes by, which is the same physical button.
fn glyphs_for(input: &steamworks::Input, state: &State, set: sys::InputActionSetHandle_t, pad: sys::InputHandle_t) -> Vec<(Action, PathBuf)> {
    use sys::EXboxOrigin::*;
    let mut glyphs = Vec::new();
    for action in SHOWN {
        let origins = match action {
            Action::Scroll => input.get_analog_action_origins_raw(pad, set, state.scroll),
            _ => {
                let Some(i) = BUTTONS.iter().position(|(a, _)| *a == action) else { continue };
                input.get_digital_action_origins_raw(pad, set, state.buttons[i])
            }
        };
        let xbox = match action {
            Action::Select => k_EXboxOrigin_A,
            Action::Back => k_EXboxOrigin_B,
            Action::Previous => k_EXboxOrigin_LeftBumper,
            Action::Next => k_EXboxOrigin_RightBumper,
            _ => k_EXboxOrigin_RightStick_Move,
        };
        let origin = origins.first().copied().unwrap_or_else(|| input.get_action_origin_from_xbox_origin_raw(pad, xbox));
        if origin == sys::EInputActionOrigin::k_EInputActionOrigin_None as u32 {
            continue;
        }
        let path = input.get_glyph_png_for_action_origin_raw(origin, sys::ESteamInputGlyphSize::k_ESteamInputGlyphSize_Small, 0);
        if !path.is_empty() {
            glyphs.push((action, PathBuf::from(path)));
        }
    }
    glyphs
}
