#[cfg(feature = "addons")]
pub(crate) mod addons;
#[cfg(feature = "addons")]
pub(crate) use addons::run_native;
#[cfg(not(feature = "addons"))]
mod addons {
    #![allow(dead_code)]
    use std::collections::{BTreeMap, HashSet};
    use std::path::{Path, PathBuf};

    pub struct ToggleView {
        pub addon: usize,
        pub slot: usize,
        pub label: String,
        pub description: String,
        pub on: bool,
    }
    #[derive(Clone, Debug, PartialEq)]
    pub enum Node {
        Column(Vec<Node>),
        Row(Vec<Node>),
        Text { text: String, muted: bool },
        Status { level: String, text: String },
        Toggle { id: String, label: String, on: bool, description: String },
        Button { id: String, label: String, primary: bool, icon: String },
        Settings,
        Chip { text: String },
        Link { text: String, url: String },
        Progress { fraction: f32, text: String },
    }
    pub struct SectionView {
        pub addon: usize,
        pub section: usize,
        pub addon_name: String,
        pub id: String,
        pub title: String,
        pub tree: Node,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct MemberField {
        pub addon: usize,
        pub key: String,
        pub label: String,
        pub value: String,
        pub icon: String,
    }
    pub struct AddonEntry {
        pub name: String,
        pub title: String,
        pub version: String,
        pub tier: String,
        pub dir: PathBuf,
        pub enabled: bool,
        pub error: Option<String>,
        pub summary: String,
        pub powers: Vec<(String, String)>,
        pub settings: Vec<SettingSpec>,
        pub lobby_role: Option<String>,
        pub platforms: Vec<String>,
        pub themes: Vec<String>,
        pub help_tab: String,
        pub help: Vec<(String, String)>,
        pub hot_reload: bool,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SettingKind {
        Text,
        Toggle,
        Number,
        Choice,
        ChoiceButtons,
        Shortcut,
        Path,
        Rules,
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Rule {
        pub enabled: bool,
        pub allow: bool,
        pub proto: String,
        pub ports: String,
        pub label: String,
        pub program: String,
    }
    impl Rule {
        pub fn by_program(&self) -> bool {
            false
        }
        pub fn range(&self) -> Option<(u16, u16)> {
            None
        }
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct RulePreset {
        pub key: String,
        pub label: String,
        pub rules: Vec<Rule>,
    }
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct RuleSet {
        pub off: Vec<String>,
        pub custom: Vec<Rule>,
    }
    impl RuleSet {
        pub fn preset_on(&self, _key: &str) -> bool {
            true
        }
        pub fn set_preset(&mut self, _key: &str, _on: bool) {}
        pub fn encode(&self) -> String {
            String::new()
        }
        pub fn decode(_text: &str) -> RuleSet {
            RuleSet::default()
        }
    }
    #[derive(Clone, Debug, PartialEq)]
    pub struct SettingSpec {
        pub key: String,
        pub kind: SettingKind,
        pub default: String,
        pub choices: Vec<(String, String)>,
        pub min: f64,
        pub max: f64,
        pub hidden: bool,
        pub order: i64,
        pub label: String,
        pub hint: String,
        pub presets: Vec<RulePreset>,
        pub shown_when: String,
        pub shown_value: String,
    }
    pub struct SettingActionView {
        pub addon: usize,
        pub id: usize,
        pub label: String,
        pub description: String,
        pub enabled: bool,
        pub status: String,
    }
    pub struct LobbySettingView {
        pub addon: usize,
        pub addon_name: String,
        pub id: usize,
        pub label: String,
        pub description: String,
        pub on: bool,
    }

    pub enum Action {
        Log { addon: String, message: String },
        Notify { addon: String, level: String, message: String },
        SendAddonMsg { addon: String, to: u64, data: Vec<u8> },
        SharePort { proto: String, port: u16, label: Option<String> },
        ApprovePort { proto: String, port: u16, local: Option<u16> },
        Prompt(Prompt),
        DismissPrompt(u64),
        SidecarSink { addon: String, sink: Option<super::controller::DgramSink> },
        SettingSaved { addon: String, key: String, value: String },
    }

    pub type DgramOut = std::sync::Arc<dyn Fn(String, u64, Vec<u8>) + Send + Sync>;

    #[derive(Clone, Debug)]
    pub struct Prompt {
        pub id: u64,
        pub addon: String,
        pub kind: PromptKind,
    }

    #[derive(Clone, Debug)]
    pub enum PromptKind {
        Confirm { title: String, message: String, ok: String },
        Elevate { command: String },
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PromptAnswer {
        Yes,
        No,
        Manual,
    }

    pub struct AddonHost;

    pub fn cli_addons() -> &'static [String] {
        &[]
    }

    impl AddonHost {
        pub fn load(
            _exe: &Path,
            _user: &Path,
            _run: &Path,
            _disabled: &HashSet<String>,
            _enabled_bundled: &HashSet<String>,
            _overrides: &BTreeMap<String, BTreeMap<String, String>>,
            _lang: &str,
            _dev_root: Option<&Path>,
        ) -> AddonHost {
            AddonHost
        }
        pub fn disabled() -> AddonHost {
            AddonHost
        }
        pub fn catalog(&self) -> &[AddonEntry] {
            &[]
        }
        pub fn fault_message(&self, _name: &str) -> Option<String> {
            None
        }
        pub fn setting(&self, _name: &str, _key: &str) -> Option<String> {
            None
        }
        pub fn set_setting(&self, _name: &str, _key: &str, _value: &str) {}
        pub fn set_roster(&self, _members: Vec<(u64, String, bool)>, _you: u64) {}
        pub fn deliver_message(&self, _addon: &str, _from: u64, _data: &[u8]) {}
        pub fn member_highlighted(&self, _member: u64) -> bool { false }
        pub fn member_fields(&self, _member: u64) -> Vec<MemberField> {
            Vec::new()
        }
        pub fn answer_prompt(&self, _id: u64, _answer: PromptAnswer) {}
        pub fn waiting(&self) -> bool {
            false
        }
        pub fn set_dgram_out(&self, _out: DgramOut) {}
        pub fn panel_toggles(&self, _panel: &str) -> Vec<ToggleView> {
            Vec::new()
        }
        pub fn set_toggle(&self, _addon: usize, _slot: usize, _on: bool) {}
        pub fn tabs(&self, _region: &str) -> Vec<SectionView> {
            Vec::new()
        }
        pub fn ui_action(&self, _addon: usize, _section: usize, _node: &str, _value: Option<bool>) {}
        pub fn lobby_settings(&self) -> Vec<LobbySettingView> {
            Vec::new()
        }
        pub fn set_lobby_setting(&self, _addon: usize, _id: usize, _on: bool) -> Option<(String, String, String)> {
            None
        }
        pub fn lobby_switch_on(&self, _name: &str) -> Option<bool> {
            None
        }
        pub fn member_actions(&self, _member: u64) -> Vec<(usize, String)> {
            Vec::new()
        }
        pub fn member_action(&self, _addon: usize, _member: u64) {}
        pub fn setting_actions(&self, _name: &str) -> Vec<SettingActionView> {
            Vec::new()
        }
        pub fn setting_action(&self, _addon: usize, _id: usize) {}
        pub fn pump(&self) {}
        pub fn new_session(&self) {}
        pub fn drain_actions(&self) -> Vec<Action> {
            Vec::new()
        }
        pub fn set_context(
            &self,
            _role: &str,
            _steam_id: &str,
            _forwards: Vec<(String, u16, Option<u16>, String)>,
            _visibility: &str,
        ) {
        }
        pub fn tick(&self) {}
        pub fn on_session_end(&self) {}
    }
}
pub(crate) use crate::config;
pub(crate) mod controller;
mod shadowed;
mod addon_gate;
mod pad_cursor;
mod pad_pointer;
mod steam_focus;
pub(crate) mod steam_input;
mod pack_proof;
pub(crate) mod i18n;
mod frost;
mod gpu_memory;
mod icon;
pub mod news;
#[cfg(not(feature = "steam-edition"))]
mod release_update;
#[cfg(all(target_os = "macos", not(feature = "steam-edition")))]
mod mac_update;
#[cfg(not(feature = "steam-edition"))]
mod updater;
#[cfg(all(windows, not(feature = "steam-edition")))]
mod windows_update;
#[cfg(all(target_os = "linux", feature = "addons", not(feature = "steam-edition")))]
mod portable_update;
#[cfg(all(target_os = "linux", feature = "addons"))]
mod polkit_agent;

#[cfg(all(target_os = "linux", feature = "addons"))]
pub(crate) fn polkit_run(program: Option<String>, args: Vec<String>) -> u8 {
    match program {
        Some(program) => polkit_agent::run_for(program, args),
        None => {
            eprintln!("usage: porthole --polkit-run <program> [args...]");
            2
        }
    }
}
mod focus_nav;
mod gamepad;
mod screen;
mod palette;
mod route;
mod connection_method;
use connection_method::{ConnectionDraft, TurnField, TurnRow};
use config::ConnectionMethod;
pub mod history;
pub(crate) mod theme;
#[cfg(target_os = "macos")]
mod system_quit;
mod tray;
mod view;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use i18n::tr;

use iced::futures::SinkExt;
use iced::widget::combo_box;
use iced::widget::text_editor;
use iced::window;
use iced::{Element, Subscription, Task};
use porthole_core::protocol::PortProto;
use porthole_core::{BindError, DeniedReason, StateEvent};
use porthole_steam::transport::{
    FriendStatus, RelayMode, SUP_BADGE, SUP_BANNER, SUP_FRAME, SUP_NAME, SteamMode, TargetError,
};
use tokio::sync::mpsc;

use config::{CloseAction, Config, Visibility};
use controller::{Command, Update};

/// Platforms with a usable system tray; without one, close-to-tray could strand the window, so it is disabled.
pub const TRAY_AVAILABLE: bool = cfg!(any(target_os = "linux", windows));
/// Set when this session's tray icon could not be shown: no tray on this desktop.
pub(crate) static TRAY_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(cfg!(target_os = "linux"));

pub const DISCORD_INVITE_URL: &str = "https://discord.gg/vTN6r5RBwH";

// Bundled so text renders where the OS has no fonts (a fresh Proton/wine prefix has none, else a blank UI).
// Both weights embedded: without a real Bold face the renderer spaced Cyrillic out and overflowed Windows buttons.
const UI_FONT: &[u8] = include_bytes!("../../assets/DejaVuSans.ttf");
const UI_FONT_BOLD: &[u8] = include_bytes!("../../assets/DejaVuSans-Bold.ttf");
/// For share codes: its zero carries a slash, so it is not read as the letter O.
const CODE_FONT: &[u8] = include_bytes!("../../assets/DejaVuSansMono.ttf");

// boot is a plain fn pointer (no captures), so pass the cold-start +connect_lobby id from run() to boot() via this thread-local.
// Read from the controller thread too, so not a thread-local like the cold-start values.
static ANONYMOUS_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static OUTSIDE_STEAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// For a quit that does not come through the window (the macOS app menu, Dock or logout).
static CONTROLLER: std::sync::Mutex<Option<mpsc::UnboundedSender<Command>>> = std::sync::Mutex::new(None);
const QUIT_WAIT: std::time::Duration = std::time::Duration::from_millis(2500);
/// Window frames built since the last memory sample; a redraw storm shows beside graphics memory.
static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Software rendering repaints on the processor, where a glow ticking every 80 ms made a large
/// window crawl. iced also drops to it by itself when the GPU device fails: a window then shows
/// with no frame ever presented.
#[derive(Debug, Clone, Copy)]
pub enum EffectSetting { Static, StaticBlur, Unfocused, Software }

fn software_rendering(shown: bool) -> bool {
    static CHOSEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CHOSEN.get_or_init(|| std::env::var_os("ICED_BACKEND").is_some_and(|v| v == "tiny-skia"))
        || (shown && iced_wgpu::diagnostics::stats().presented == 0)
}
/// The renderer's presented-frame total at the last sample.
static PRESENTED_BEFORE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Blocks until the session has ended and Steam is shut down; false when that took longer than `wait`.
pub(crate) fn shut_down_steam(wait: std::time::Duration) -> bool {
    let Some(tx) = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return true };
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    // A controller that already stopped has dropped Steam, and so has one that ends with the request queued.
    tx.send(Command::Exit(done_tx)).is_err()
        || !matches!(done_rx.recv_timeout(wait), Err(std::sync::mpsc::RecvTimeoutError::Timeout))
}

/// The attention animations' clock: one cycle is 1 / ATTENTION_STEP ticks.
const ATTENTION_TICK_MS: u64 = 60;
const ATTENTION_STEP: f32 = 0.02;

thread_local! {
    static COLD_JOIN: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    static COLD_HIDE_DLC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Hiding to the tray closes the window, which gives its graphics memory back, except on Windows
/// OpenGL: there each closed window's context stayed behind with an overlay hooked into it
/// (Discord's legacy one kept ~66 MB and two driver threads per hide), so the window is only hidden.
fn tray_keeps_window() -> bool {
    cfg!(windows) && std::env::var("WGPU_BACKEND").is_ok_and(|b| matches!(b.to_ascii_lowercase().as_str(), "gl" | "gles" | "opengl"))
}

/// The window's tasks and the tunnel run here. iced's default runtime starts a worker per processor;
/// two carry a tunnel with room to spare, as in the CLI (see `run_async`).
struct Workers(tokio::runtime::Runtime);

impl iced::Executor for Workers {
    fn new() -> Result<Self, std::io::Error> {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map(Workers)
    }

    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        drop(self.0.spawn(future));
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.0.block_on(future)
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.0.enter();
        f()
    }
}

pub fn run(join_lobby: Option<u64>, hide_dlc: bool, anonymous: bool, outside_steam: bool) -> Result<(), String> {
    crate::logbook::enable_gui_capture();
    COLD_JOIN.with(|c| c.set(join_lobby));
    COLD_HIDE_DLC.with(|c| c.set(hide_dlc));
    #[cfg(target_os = "macos")]
    system_quit::install();
    let config = Config::load();
    let anonymous = anonymous || (outside_steam && config.outside_steam_start == config::OutsideSteamStart::Anonymous);
    ANONYMOUS_MODE.store(anonymous, std::sync::atomic::Ordering::Relaxed);
    OUTSIDE_STEAM.store(outside_steam, std::sync::atomic::Ordering::Relaxed);
    // Read the theme before the window exists: its font must be handed to iced here so the first frame already wears it.
    register_theme_packs();
    let mut look = config.look();
    // Without a Steam client only the packs Steam last confirmed on this machine are worn.
    let proof = anonymous.then(|| pack_proof::load(config.account)).flatten();
    let (worn, colors) = theme::permitted_selection(look.theme, look.colors, |source| {
        if anonymous {
            proof.is_some_and(|p| match source {
                theme::Source::Supporter => p.supporter,
                theme::Source::Halloween => p.halloween,
                theme::Source::Neon => p.neon,
                theme::Source::Winter => p.winter,
            })
        } else {
            // Existing packs keep their startup appearance. Neon waits for the signed-in account.
            !matches!(source, theme::Source::Neon | theme::Source::Winter)
        }
    });
    if look.theme != worn {
        (look.theme, look.panel_blur, look.panel_opacity) = (worn, None, None);
    }
    if look.colors != colors {
        (look.colors, look.banner) = (colors, "");
    }
    if let Err(e) = theme::apply(look) {
        crate::logbook::line(&e);
    }
    theme::prewarm();
    let daemon = iced::daemon(App::boot, App::update, App::view)
        .executor::<Workers>()
        // After a GPU device loss the window is frozen and cannot paint a banner, but winit still sets the title without the GPU, so the "restart to restore" notice goes there.
        .title(|state: &App, _id| {
            if state.gpu_lost {
                i18n::tr("gpu_lost_banner").to_string()
            } else {
                "Porthole".to_string()
            }
        })
        .theme(|_state: &App, _id| theme::theme())
        .scale_factor(|state: &App, _id| state.interface_scale())
        .subscription(App::subscription)
        .font(UI_FONT)
        .font(UI_FONT_BOLD)
        .font(CODE_FONT);
    let daemon = match theme::font_bytes() {
        Some(bytes) => daemon.font(bytes),
        None => daemon,
    };
    let result = daemon
        .default_font(theme::ui_font())
        // iced builds a triangle::msaa pipeline whose shader needs SM 5.1+, which older FXC (wgpu's DX12 compiler) cannot compile, hard-panicking at launch on some Windows machines.
        // Porthole draws no meshes, so disabling MSAA costs nothing visually and avoids that pipeline.
        .antialiasing(false)
        .run()
        .map_err(|e| e.to_string());
    // A clean startup failure returns here instead of panicking; record it, since Windows has no console.
    match &result {
        Ok(()) => {
            crate::logbook::probing_renderer(None);
            crate::logbook::line("gui exited");
        }
        Err(e) => crate::logbook::line(&format!("gui failed: {e}")),
    }
    result
}

#[derive(Debug, Clone, Copy)]
pub(super) struct RouteMove {
    /// The member moved onto, or moved off.
    pub(super) member: u64,
    /// Some(true) switched, Some(false) failed, and since when.
    pub(super) outcome: Option<(bool, std::time::Instant)>,
}

impl RouteMove {
    fn shown_out(&self) -> bool {
        self.outcome.is_some_and(|(ok, at)| at.elapsed().as_secs() >= if ok { 2 } else { 4 })
    }
}

#[derive(Debug, Default)]
pub(super) struct RedialProgress {
    pub(super) links: std::collections::BTreeMap<u64, porthole_steam::transport::SwapStage>,
    ended: Option<std::time::Instant>,
    /// Changed settings it was started to apply.
    applies_settings: bool,
}

impl RedialProgress {
    fn note(&mut self, peer: u64, stage: porthole_steam::transport::SwapStage) {
        self.links.insert(peer, stage);
        self.ended = self.links.values().all(|s| *s >= porthole_steam::transport::SwapStage::Done).then(std::time::Instant::now);
    }

    pub(super) fn stage(&self) -> porthole_steam::transport::SwapStage {
        use porthole_steam::transport::SwapStage;
        let open = self.links.values().copied().filter(|s| *s < SwapStage::Done).min();
        match open {
            Some(stage) => stage,
            None if self.ended.is_none() => SwapStage::Asking,
            None if self.links.values().any(|s| *s == SwapStage::Failed) => SwapStage::Failed,
            None => SwapStage::Done,
        }
    }

    /// The old link carries on without them, so the way to try again must stay.
    fn left_settings_unapplied(&self) -> bool {
        self.applies_settings && self.stage() == porthole_steam::transport::SwapStage::Failed
    }

    fn faded(&self) -> bool {
        let shown = if self.stage() == porthole_steam::transport::SwapStage::Failed { 12 } else { 4 };
        self.ended.is_some_and(|t| t.elapsed().as_secs() >= shown)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Idle,
    Hosting,
    Joined,
}

/// Sensitive fields hidden by default (eye toggle), so a code or password is not exposed on stream or a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reveal {
    Code,
    HostPassword,
    JoinPassword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popup {
    None,
    Create,
    Join,
    JoinPassword,
    Settings,
    ConnectionMethod,
    #[cfg(feature = "addons")]
    Addons,
    #[cfg(feature = "addons")]
    AddonPrompt,
    #[cfg(feature = "addons")]
    AddonSettings,
    FwElevate,
    #[cfg(feature = "addons")]
    AddonRequirement,
    #[cfg(feature = "addons")]
    AddonsBeforeJoin,
    #[cfg(feature = "addons")]
    AddonConsent,
    Detect,
    Remap,
    Addresses,
    Friends,
    Banned,
    MemberActions(u64),
    MemberModeration(u64, MemberModeration),
    Notifications,
    Reconnecting,
    Help,
    AnonName,
    SteamChoice,
    GpuCrashed,
    FlatpakSealed,
    SendReport,
    Diagnostics,
    VlanOffer,
    IssueReport,
    Credits,
    LobbyConfig,
    Supporter,
    Appearance,
    Discord,
    Firewall,
    FirewallDiscovery,
    /// Tray-or-quit confirmation, shown in-window because a separate OS dialog gets hooked by Steam and looks out of place.
    CloseConfirm,
    RelayLocation,
    SessionApprovals,
    Hint { title: &'static str, body: &'static str },
    RouteThroughConfirm(u64),
    /// `now_ms` 0 = host unreachable; `via_ms` 0 = not measured yet.
    RouteSuggest { via: u64, now_ms: u32, via_ms: u32 },
    PadLayoutOffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberModeration {
    Kick,
    Ban,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Starting,
    Reconnecting,
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinView {
    Friends,
    Browser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserSort {
    Owner,
    Game,
    Players,
    Version,
}

/// How long a reconnect runs before the modal shows, so a short blip recovers silently and only a real outage surfaces it.
const RECONNECT_MODAL_DELAY: std::time::Duration = std::time::Duration::from_secs(4);
/// How long a relay ranking is trusted before refetching; Steam republishes ping locations about once a minute.
/// Open invites one member may hold at once.
const MEMBER_INVITES_MAX: usize = 16;
const RELAY_RANKING_FRESH: std::time::Duration = std::time::Duration::from_secs(60);
const ROUTE_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(10);
use crate::config::{ROUTE_BUSY_BPS, ROUTE_GAIN_MS, ROUTE_JITTER_MS, ROUTE_SLOW_MS, ROUTE_STREAK};

/// Cooldown after a manual Retry now; Steam rate-limits lobby joins, so a spammed retry can lock the player out.
const RETRY_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(3);
/// Every flip of an addon's lobby switch reaches each player as a notice, or as a password
/// prompt for the Virtual LAN.
pub(super) const LOBBY_SWITCH_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);
/// Longer than Steam's own 10 s connect timeout plus a lobby join, so a slow but working attempt
/// is never cut short.
/// One number of the host's limits on wrong passwords, as the settings window changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateKey {
    SteamAfter,
    SteamFirst,
    SteamLongest,
    AccountlessAfter,
    AccountlessFirst,
    AccountlessLongest,
    EveryoneAfter,
    EveryoneFirst,
    EveryoneLongest,
}

const RECONNECT_ATTEMPT_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);
/// Longer than a dial and a try through a member take together.
const JOIN_ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(45);
/// A link that drops this soon after the host let us in counts as flapping.
const FLAP_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);
/// A join through a member: the member answers at once or not at all.
const RELAY_JOIN_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
/// How long a member has to say whether it reaches the host before the next one is asked.
const ROUTE_ASK_WAIT: std::time::Duration = std::time::Duration::from_secs(6);

/// Max chars of the lobby-browser description published to Steam lobby data, kept under Steam's per-key limit.
const BROWSE_DESC_MAX: usize = 200;

/// Fast ownership rechecks right after launch before the poll backs off; Steam reports the Supporter Pack licence within seconds of start, so this catches it promptly.
const SUPPORTER_FAST_POLLS: u32 = 10;

fn reconnect_backoff(attempt: u32) -> std::time::Duration {
    // The first try goes at once: every second of the gap counts against the game's own timeout.
    let secs = match attempt {
        1 => 0,
        2 => 2,
        3 => 4,
        4 => 8,
        _ => 15,
    };
    std::time::Duration::from_secs(secs)
}

#[derive(Debug, Clone)]
pub struct Member {
    pub steam_id: u64,
    pub name: String,
    pub is_owner: bool,
    pub is_you: bool,
    pub supporter: bool,
    pub supporter_frame: bool,
    pub supporter_name: bool,
    pub supporter_banner: bool,
    pub supporter_since: Option<u64>,
    /// Banner, avatar-frame and name design; 0 = the first.
    pub banner_style: u8,
    pub frame_style: u8,
    pub name_style: u8,
    pub badge_style: u32,
    /// The colour this member tints their banner with (theme::BANNER_TINTS); 0 = as drawn.
    pub banner_tint: u8,
    pub version: Option<String>,
    /// Would carry us: relays for anyone, or for friends and we are one.
    pub relays: bool,
    pub addons: String,
    pub up_bps: u64,
    pub down_bps: u64,
    pub ping_ms: i32,
    pub jitter_ms: f32,
    /// GNS link quality 0..1 (1 until we hear); quality is DOWN, quality_remote is UP, and 1.0 - q is the packet-loss fraction each way.
    pub quality: f32,
    pub quality_remote: f32,
    pub has_link: bool,
    /// P2P route not settled yet, so show "Connecting" instead of a premature Direct/Relay label.
    pub connecting: bool,
    pub relayed: bool,
    pub relay_location: Option<String>,
    /// Our ping to the relay cluster in ms, -1 if unknown/direct.
    pub relay_ping_ms: i32,
    pub avatar: Option<iced::widget::image::Handle>,
    /// The avatar's pixels, kept so a shaped frame can cut it to its window.
    pub avatar_rgba: Option<std::sync::Arc<Vec<u8>>>,
    /// When we first saw this member; gives a client reporting no version a grace window before silence counts as a mismatch. See version_mismatch.
    pub first_present: std::time::Instant,
    /// When this member's stats were last applied, so churn is throttled while the window is unfocused.
    pub last_stat_at: std::time::Instant,
}

impl Member {
    pub(super) fn bare(steam_id: u64, name: String, is_you: bool) -> Member {
        let now = std::time::Instant::now();
        Member {
            steam_id,
            name,
            is_owner: false,
            is_you,
            supporter: false,
            supporter_frame: false,
            supporter_name: false,
            supporter_banner: false,
            supporter_since: None,
            banner_style: 0,
            frame_style: 0,
            name_style: 0,
            badge_style: 0,
            banner_tint: 0,
            version: None,
            relays: false,
            addons: String::new(),
            up_bps: 0,
            down_bps: 0,
            ping_ms: 0,
            jitter_ms: 0.0,
            quality: 1.0,
            quality_remote: 1.0,
            has_link: false,
            connecting: false,
            relayed: false,
            relay_location: None,
            relay_ping_ms: -1,
            avatar: None,
            avatar_rgba: None,
            first_present: now,
            last_stat_at: now,
        }
    }
}

/// Positive mismatch only: a member who reports a version differing from own. Unknown (None) counts as compatible, so a client too old to report one is never flagged.
pub fn version_mismatch(m: &Member, own: &str) -> bool {
    use porthole_steam::transport::{is_game_server, same_version};
    m.version.as_deref().is_some_and(|v| !same_version(v, own, is_game_server(m.steam_id)))
}

#[derive(Debug, Clone)]
pub struct Friend {
    pub steam_id: u64,
    pub name: String,
    pub status: FriendStatus,
    pub joinable_lobby: Option<u64>,
    pub game: Option<String>,
    /// Whether the friend's lobby needs a password; None until Steam has fetched it.
    pub has_password: Option<bool>,
    pub avatar: Option<iced::widget::image::Handle>,
    pub in_porthole: bool,
    pub players: Option<porthole_steam::transport::Players>,
}

fn lock_gate(gate: &std::sync::Mutex<addon_gate::AddonGate>) -> std::sync::MutexGuard<'_, addon_gate::AddonGate> {
    gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn avatar_handle(rgba: Vec<u8>) -> Option<iced::widget::image::Handle> {
    // Steam avatars are square RGBA (32/64/184 px); reject anything not an exact square so a corrupt blob can't reach the renderer. side*side in usize avoids overflow on a pathological length.
    let side = ((rgba.len() / 4) as f64).sqrt() as u32;
    let side_sq = side as usize * side as usize;
    if side == 0 || side > 1024 || side_sq * 4 != rgba.len() {
        return None;
    }
    Some(iced::widget::image::Handle::from_rgba(side, side, rgba))
}

#[derive(Debug, Clone)]
pub struct ChatLine {
    /// Sender; 0 for system messages.
    pub steam_id: u64,
    pub name: String,
    pub text: String,
    pub is_you: bool,
    pub system: bool,
    /// Repeat count; identical consecutive lines collapse to one with a " (xN)" suffix.
    pub count: u32,
}

#[derive(Debug, Clone)]
pub struct HostPort {
    pub proto: PortProto,
    pub host: String,
    pub port: u16,
    /// Port peers connect to; equals port unless remapped. The forward's identity is (proto, offer), since that is what a peer binds.
    pub offer: u16,
    pub label: String,
    /// Added by tracking its game: it follows the game and is not saved in a profile.
    pub tracked: bool,
    /// The track key of the game that added it (see ProcInfo::track_key); empty otherwise.
    pub source: String,
}

#[derive(Debug, Clone)]
struct PortEditBackup {
    host_ports: Vec<HostPort>,
    host_wildcard: HashSet<(PortProto, u16)>,
    host_broadcast: HashSet<(PortProto, u16)>,
    host_broadcast_base: HashMap<(PortProto, u16), String>,
    host_game_input: String,
    host_game_auto: bool,
    tracked_processes: HashSet<String>,
    tracked_miss: HashMap<(PortProto, u16), u8>,
}

#[derive(Debug, Clone, Copy)]
struct PanelDrag {
    baseline_y: Option<f32>,
    start_h: f32,
}

/// Ports-panel height limits and first-drag start (px). The floor matches the panel's single-row height so the divider doesn't snap up before any drag.
const PORTS_H_MIN: f32 = 56.0;
const PORTS_H_MAX: f32 = 320.0;
const PORTS_H_DEFAULT: f32 = 150.0;
/// On top of the saved height, so tabs appearing never push the ports into a scroll.
const SHARING_TABS_H: f32 = 30.0;

#[derive(Debug, Clone, Copy)]
struct MembersDrag {
    baseline_x: Option<f32>,
    start_w: f32,
}

/// Members-panel minimum width, so a member row and the "Members (n / m)" title never wrap or clip. Widen before the window minimum below.
const MEMBERS_W_MIN: f32 = 340.0;
/// Minimum chat width; dragging the divider past it hides chat entirely (deliberate drag-to-hide).
const CHAT_MIN_W: f32 = 240.0;
/// Space the divider takes between the two panels (its 9px grip plus the row's spacing).
const MEMBERS_DIVIDER_SPAN: f32 = 25.0;

/// Max lobby size. Steam caps a lobby at 250; asking for more fails and hangs the host on "Connecting".
const MAX_PEERS_LIMIT: u32 = porthole_steam::transport::STEAM_MAX_LOBBY_MEMBERS;

/// The whole lobby, host included, within what a Steam lobby holds; None for what is no number.
fn player_limit(typed: &str) -> Option<u32> {
    typed.trim().parse::<u32>().ok().map(|n| n.clamp(1, MAX_PEERS_LIMIT))
}

/// Upper bound on the manual upload cap; 1 Gbps only guards against absurd input.
const MAX_UPLOAD_LIMIT_KBPS: u32 = 1_000_000;

/// A player takes no more offers than this, so a host stages no more: the rest would go missing on the other side.
const MAX_STAGED_PORTS: usize = porthole_core::MAX_OFFERS;
/// Ports a player approved this session that are remembered for re-offers.
const MAX_SESSION_APPROVALS: usize = 512;

/// Preset upload caps (kbit/s); Medium is the default. Steam's per-connection default is ~2 Mbit/s and GNS caps throughput adaptively anyway.
const UPLOAD_LOW_KBPS: u32 = 8_000;
const UPLOAD_MEDIUM_KBPS: u32 = 20_000;
const UPLOAD_HIGH_KBPS: u32 = 80_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandwidthPreset {
    Low,
    Medium,
    High,
    Unlimited,
    Custom,
}

impl BandwidthPreset {
    fn kbps(self) -> u32 {
        match self {
            BandwidthPreset::Low => UPLOAD_LOW_KBPS,
            BandwidthPreset::Medium => UPLOAD_MEDIUM_KBPS,
            BandwidthPreset::High => UPLOAD_HIGH_KBPS,
            BandwidthPreset::Unlimited | BandwidthPreset::Custom => 0,
        }
    }

    fn from_kbps(kbps: u32) -> BandwidthPreset {
        match kbps {
            0 => BandwidthPreset::Unlimited,
            UPLOAD_LOW_KBPS => BandwidthPreset::Low,
            UPLOAD_MEDIUM_KBPS => BandwidthPreset::Medium,
            UPLOAD_HIGH_KBPS => BandwidthPreset::High,
            _ => BandwidthPreset::Custom,
        }
    }
}

/// Protocol for the manual add-port row; Both expands to a TCP and a UDP forward for the same port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtoChoice {
    Tcp,
    Udp,
    Both,
}

impl ProtoChoice {
    pub fn protos(self) -> &'static [PortProto] {
        match self {
            ProtoChoice::Tcp => &[PortProto::Tcp],
            ProtoChoice::Udp => &[PortProto::Udp],
            ProtoChoice::Both => &[PortProto::Tcp, PortProto::Udp],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ProtoChoice::Tcp => "tcp",
            ProtoChoice::Udp => "udp",
            ProtoChoice::Both => "tcp+udp",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PortParseError {
    Invalid,
    TooMany(usize),
}

fn parse_ports(input: &str) -> Result<Vec<u16>, PortParseError> {
    // One local OS listener per approved port on the peer, so this is an fd guard (not a Steam limit); listeners must exist before the game connects, so they can't be lazy.
    const MAX: usize = 4096;
    let mut out: Vec<u16> = Vec::new();
    let mut seen: std::collections::HashSet<u16> = std::collections::HashSet::new();
    for part in input.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (lo, hi) = match part.split_once('-') {
            Some((a, b)) => {
                let a: u16 = a.trim().parse().map_err(|_| PortParseError::Invalid)?;
                let b: u16 = b.trim().parse().map_err(|_| PortParseError::Invalid)?;
                (a.min(b), a.max(b))
            }
            None => {
                let p: u16 = part.parse().map_err(|_| PortParseError::Invalid)?;
                (p, p)
            }
        };
        if lo == 0 {
            return Err(PortParseError::Invalid);
        }
        for p in lo..=hi {
            if seen.insert(p) {
                if out.len() >= MAX {
                    return Err(PortParseError::TooMany(MAX));
                }
                out.push(p);
            }
        }
    }
    if out.is_empty() { Err(PortParseError::Invalid) } else { Ok(out) }
}

#[cfg(test)]
mod colour_tests {
    #[test]
    fn a_lobby_bigger_than_the_palette_still_gets_colours() {
        let count = super::palette::NAMED.len() as u64;
        let mut ids: Vec<u64> = (0..count * 3 + 5).map(|i| 76561198000000000 + i * 7).collect();
        let last = *ids.iter().max().unwrap();
        assert!(super::colour_among(&mut ids, last) < count as usize);
        let first_round: std::collections::HashSet<usize> =
            ids[..count as usize].to_vec().iter().map(|&id| super::colour_among(&mut ids.clone(), id)).collect();
        assert_eq!(first_round.len(), count as usize, "the first palette's worth are all different");
    }
}

#[cfg(test)]
mod join_field_tests {
    #[test]
    fn a_typed_target_keeps_its_prefix_and_a_code_is_capitalised() {
        assert_eq!(super::extract_share_code(" Peer:76561198000000000 "), "peer:76561198000000000");
        assert_eq!(super::extract_share_code("LOBBY:109775244041972776"), "lobby:109775244041972776");
        assert_eq!(super::extract_share_code("ycq23wrv0t"), "YCQ23WRV0T");
        assert!(super::parse_join(&super::extract_share_code("peer:76561198000000000")).is_ok());
    }
}

#[cfg(test)]
mod port_parse_tests {
    use super::{PortParseError, parse_ports};

    #[test]
    fn single_range_list_and_errors() {
        assert_eq!(parse_ports("25565").unwrap(), vec![25565]);
        assert_eq!(parse_ports("1232-1234").unwrap(), vec![1232, 1233, 1234]);
        assert_eq!(parse_ports("1232, 1235").unwrap(), vec![1232, 1235]);
        assert_eq!(parse_ports("1232-1234,2500").unwrap(), vec![1232, 1233, 1234, 2500]);
        assert_eq!(parse_ports("1234-1232").unwrap(), vec![1232, 1233, 1234]);
        assert_eq!(parse_ports("1232-1233,1232").unwrap(), vec![1232, 1233]);
        assert!(matches!(parse_ports(""), Err(PortParseError::Invalid)));
        assert!(matches!(parse_ports("abc"), Err(PortParseError::Invalid)));
        assert!(matches!(parse_ports("0"), Err(PortParseError::Invalid)));
        assert!(matches!(parse_ports("70000"), Err(PortParseError::Invalid)));
        assert_eq!(parse_ports("1-1000").unwrap().len(), 1000);
        assert!(matches!(parse_ports("1-5000"), Err(PortParseError::TooMany(4096))));
    }
}

#[derive(Debug, Clone)]
pub struct OfferedPort {
    pub proto: PortProto,
    pub port: u16,
    pub label: String,
    pub state: PortState,
    pub local: Option<String>,
    pub reason: String,
    pub remap_input: String,
    pub remap_bind: String,
    /// Bind this UDP port to 0.0.0.0 to answer the game's broadcast discovery, so the tunneled server shows in the LAN browser. UDP only; overrides remap_bind while on.
    pub broadcast: bool,
    /// Broadcast was wanted but 0.0.0.0 was already taken, so it fell back to loopback: works over the tunnel, not via LAN discovery. Drives the broadcast-lost warning.
    pub broadcast_blocked: bool,
    /// Another app holds the port on every interface (loopback included), so it fails until freed or remapped. Drives the port-conflict warning.
    pub bind_conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortState {
    Pending,
    Approved,
    Rejected,
    Ready,
    Failed,
}

/// Rich-presence name when several processes are shared. English to match Steam's hardcoded "Hosting"/"Playing" verbs.
const SEVERAL_APPS: &str = "several apps";

/// One game from the names the ports carry; several distinct ones read as "several apps".
fn game_from_labels<'a>(labels: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut names: Vec<&str> = labels.filter(|l| !l.is_empty() && !l.contains(':')).collect();
    names.sort_unstable();
    names.dedup();
    match names.as_slice() {
        [] => None,
        [one] => Some((*one).to_string()),
        _ => Some(SEVERAL_APPS.to_string()),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum NoticeLevel {
    Info,
    Warn,
    Error,
}

/// A notification: shown as a toast, then kept in the center. read gates the bell's unread badge; count collapses an identical repeated message.
struct Notification {
    id: u64,
    /// Unix seconds of the latest raise.
    at: u64,
    addon: String,
    level: NoticeLevel,
    message: String,
    count: u32,
    read: bool,
}

/// A text widget lays out all of its text: the start of a report holds the snapshot, enough to judge it.
const REPORT_SHOWN_MAX: usize = 64 * 1024;

const TOAST_SHOWN: std::time::Duration = std::time::Duration::from_secs(10);

pub struct App {
    config: Config,
    connection_draft: Option<ConnectionDraft>,
    main_window: Option<window::Id>,
    /// Window opens hidden and is revealed after its first frame, so no empty pre-render flash. True once shown (immediately for warm tray-reopen/gamescope, which open visible).
    main_shown: bool,
    /// The main window is kept hidden in the tray instead of closed (see `tray_keeps_window`).
    in_tray: bool,
    /// GPU renderer lost (device loss or OOM, latched by vendored iced_wgpu). The app keeps running but can't paint, so the title shows "restart to restore". One-way; only restart clears it.
    gpu_lost: bool,
    popup: Popup,
    /// Trail of modals behind popup, so the back arrow returns to the previous one. Each popup appears at most once, so two modals opening each other can't cycle it. See open_popup.
    popup_back: Vec<Popup>,
    role: Role,
    status: Status,
    steam_id: Option<u64>,
    owns_supporter: bool,
    owns_halloween: bool,
    owns_neon: bool,
    owns_winter: bool,
    /// Set once ownership has been heard (at once without a Steam client); until then the saved
    /// look is worn as it is, so an owner never sees the plain look flash at startup.
    ownership_known: bool,
    supporter_since: Option<u64>,
    /// Last Supporter ownership recheck, so focus churn can't spam the poll. Rechecks stop once owned.
    last_supporter_check: std::time::Instant,
    /// Ownership rechecks since launch; Steam reports not-owned for the first seconds, so the first SUPPORTER_FAST_POLLS run close together before backing off.
    supporter_polls: u32,
    /// Visibility of the lobby we are in. Private lobbies are invite-only: no code and no peer invites.
    lobby_visibility: Option<Visibility>,
    remap_target: Option<(PortProto, u16)>,
    addresses_target: Option<String>,
    // port builder
    host_ports: Vec<HostPort>,
    /// Ports offered to peers since the last commit, mapping (proto, port) to the backend host. Storing the host lets a changed backend be re-offered; edits stage in host_ports until the Select ports modal closes.
    committed_ports: HashMap<(PortProto, u16), String>,
    new_proto: ProtoChoice,
    new_host: String,
    new_port: String,
    /// When on, offer the port to peers under new_offer instead of its own number. Single port only.
    new_remap: bool,
    new_offer: String,
    new_allow_proto: ProtoChoice,
    new_allow_port: String,
    preset_name_input: String,
    preset_combo: combo_box::State<String>,
    bind_combo: combo_box::State<String>,
    /// Remap modal bind-address options, built once on open so remap_card doesn't run getifaddrs per render.
    remap_bind_opts: Vec<String>,
    relay_pings: Vec<porthole_steam::transport::RelayPing>,
    /// Whether Steam's relay network is reachable; starts true and flips only on a real transport failure. Drives the host's no-relay warning.
    relay_available: bool,
    upload_custom: bool,
    download_custom: bool,
    host_combo: combo_box::State<String>,
    broadcast_combo: combo_box::State<String>,
    /// Non-loopback IPv4 interface addresses, so a 0.0.0.0-bound port can show a real connectable address. Refreshed when the all-addresses modal opens.
    lan_ips: Vec<String>,
    host_password_input: String,
    host_game_input: String,
    /// While on, the name tracks the detected app on each port change; typing a custom value turns it off, clearing turns it back on.
    host_game_auto: bool,
    /// Scratch copies edited in the live Lobby settings dialog; applied and published only on Save.
    lobby_cfg_game: String,
    lobby_cfg_password: String,
    lobby_cfg_max_players: String,
    lobby_cfg_visibility: Visibility,
    join_input: String,
    /// Shown under the code field: the error bar sits behind the Join window.
    join_error: Option<String>,
    friend_search: String,
    join_password_input: String,
    pending_join: Option<SteamMode>,
    /// Password the current join used, kept in-memory so a reconnect can re-authenticate. Cleared when the session ends.
    join_password: String,
    /// When to fire the next reconnect (None = not reconnecting). Survives reset_session so a re-join doesn't reset the attempt budget.
    reconnect_at: Option<std::time::Instant>,
    reconnect_attempt: u32,
    /// Links to the host that dropped soon after coming up, in a row, and when the last came up. A
    /// link that keeps doing that is dialed again more and more slowly, not at once each time.
    flaps: (u32, Option<std::time::Instant>),
    /// When the reconnect attempt in flight counts as failed if it has neither connected nor been
    /// refused: a join to a host that just vanished can wait on Steam with no answer at all.
    reconnect_deadline: Option<std::time::Instant>,
    /// When the current reconnect episode began, so the modal surfaces after a time threshold rather than a try count. None when connected.
    reconnect_since: Option<std::time::Instant>,
    /// When Retry now becomes pressable again; disabled with a countdown until then, so a spammed retry can't trip Steam's join rate limit.
    retry_cooldown_until: Option<std::time::Instant>,
    /// The tunnel host we actually connected to (not the Steam lobby owner, which migrates to us when the host leaves), so a reconnect never targets ourselves.
    joined_host: Option<u64>,
    /// Peer side: host's Supporter cosmetics carried over the tunnel, so the host badge is right even when we're not a Steam lobby member (bare-P2P reconnect).
    host_cosmetics: Option<(u8, u64)>,
    /// Seconds without an answer from the host, 0 while it answers.
    pub(super) host_silent: u32,
    pub(super) peer_silent: HashMap<u64, u32>,
    leave_reasons: HashMap<u64, u8>,
    /// Tunnel-authoritative Supporter cosmetics per member, so a periodic Steam member-data re-read (empty for a direct-joined peer) can't clobber the badge.
    roster_cosmetics: HashMap<u64, porthole_core::protocol::Cosmetics>,
    /// Versions reported over the tunnel, so a member with no Steam lobby data (headless host, direct-joined peer) still shows one and passes the check.
    tunnel_versions: HashMap<u64, String>,
    /// Addon lists from the host, for members whose Steam lobby data we cannot read.
    tunnel_addons: HashMap<u64, String>,
    /// Ports approved before a reconnect drop, re-bound automatically when re-offered instead of re-prompting (value = bound local address, None = offered port). New ports still prompt.
    reapprove: HashMap<(PortProto, u16), Option<std::net::SocketAddr>>,
    /// Ports bound this session, with their label: one the host withdraws and offers again binds
    /// to the same address without asking. Survives reconnects; ends with the session or a revoke.
    session_approved: HashMap<(PortProto, u16), (std::net::SocketAddr, String)>,
    /// A setting that only a new link picks up changed during the session.
    redial_pending: bool,
    /// The transport dropped the host's link on purpose and is dialling it again.
    redialing: bool,
    pub(super) redial: Option<RedialProgress>,
    member_links: std::collections::HashSet<u64>,
    pub(super) route_move: Option<RouteMove>,
    /// protocol::RELAY_* per member from the host; wins over Steam lobby data.
    relay_rules: HashMap<u64, u8>,
    appearance_scroll: f32,
    /// The addon whose page the help window shows; None for Porthole's own.
    pub(super) help_tab: Option<String>,
    join_password_wrong: bool,
    /// A password prompt after a temp-code join means that password expired.
    joined_with_code: bool,
    issue_note: text_editor::Content,
    /// Set from the previous run's Steam init-failure marker; when present, open the report modal prefilled on first show, since a handled init failure produces no crash report.
    steam_report_prefill: Option<String>,
    /// The saved report the Send a report card is about.
    report_offer: Option<crate::reports::Pending>,
    /// The offered report's text, once the user asked to see it.
    report_text: Option<String>,
    /// A controller drove the window this run.
    pad_used: bool,
    /// The last navigation came from a controller, not the keyboard or mouse: its button hints show.
    pad_active: bool,
    /// Steam's pictures of the bound buttons, with the count they were loaded at (see input::glyphs).
    pad_glyphs: (u64, Vec<(porthole_steam::input::Action, iced::widget::image::Handle)>),
    /// Our own row as the Appearance window shows it, rebuilt whenever a cosmetic changes.
    preview_member: Option<Member>,
    /// From Steam at start, so the preview has a face before any lobby.
    own_avatar: Option<iced::widget::image::Handle>,
    own_avatar_rgba: Option<std::sync::Arc<Vec<u8>>>,
    discord: Option<crate::discord::Presence>,
    presence_shown: Option<crate::discord::Activity>,
    presence_since: Option<u64>,
    /// Drives the animated name designs; ticks only while one is on screen.
    glow_phase: f32,
    issue_sending: bool,
    issue_include_logs: bool,
    /// Taken when the issue form opened: what the program was doing when the user reached for it.
    issue_snapshot: String,
    /// The report is about Steam itself, so the Steam client logs are offered too.
    issue_steam_offer: bool,
    issue_include_steam_logs: bool,
    // live
    members: BTreeMap<u64, Member>,
    join_order: HashMap<u64, u64>,
    join_seq: u64,
    /// Set once a Roster event proves the host carries roster+chat over the tunnel, so they survive a lobby-ownership migration and cover non-friend direct-connects. Reset per session.
    tunnel_lobby: bool,
    offered: BTreeMap<(PortProto, u16), OfferedPort>,
    expanded_ports: HashSet<(PortProto, u16)>,
    expanded_processes: HashSet<String>,
    chat: Vec<ChatLine>,
    /// One read-only text_editor per chat message, index-aligned with chat, so each line is independently selectable.
    chat_editors: Vec<text_editor::Content>,
    chat_input: String,
    banned: BTreeMap<u64, String>,
    friends: Vec<Friend>,
    lobbies: Vec<porthole_steam::transport::LobbyBrowseEntry>,
    /// Starred hosts the list lacks whose last lobby Steam says is still up.
    favourite_live: HashMap<u64, porthole_steam::transport::LobbyBrowseEntry>,
    /// A lobby-list query is in flight (Refresh spins). No auto-refresh: querying is costly with many lobbies.
    lobby_querying: bool,
    join_view: JoinView,
    browser_owner_q: String,
    browser_game_q: String,
    browser_desc_q: String,
    browser_hide_locked: bool,
    browser_compat_only: bool,
    browser_favourites_only: bool,
    browser_sort: BrowserSort,
    browser_sort_asc: bool,
    browser_selected: Option<u64>,
    own_version: String,
    /// Friends we invited and when, so the button reads "invited" briefly then reverts (see SecondTick).
    invited_friends: HashMap<u64, Invited>,
    /// Members kicked for a required addon they lack, so each is kicked and announced once.
    addon_kicked: HashSet<u64>,
    /// Members whose "joined" chat line is deferred until their name loads (only the numeric SteamID was known); cleared on leave.
    deferred_joins: HashSet<u64>,
    avatar_cache: HashMap<u64, iced::widget::image::Handle>,
    detected: Vec<crate::procscan::ProcInfo>,
    detect_search: String,
    /// Processes the user is tracking: their ports are auto-added now and as new ones open on each detector scan. Saved for next launch under save_ports == Process.
    tracked_processes: HashSet<String>,
    /// Consecutive scans each tracked port has been missing, so teardown waits a couple of scans and a single missed scan never flaps a forward.
    tracked_miss: HashMap<(PortProto, u16), u8>,
    ignore_ports_input: String,
    ignore_proto_input: config::IgnoreProto,
    /// Whether the window has focus; throttles live per-peer stat updates while backgrounded.
    window_focused: bool,
    error: Option<String>,
    /// When the top-bar error appeared, so it auto-closes like a toast. The error bar is deliberately not logged in the notification center: transient feedback, not a record.
    error_at: Option<std::time::Instant>,
    notif_log: Vec<Notification>,
    next_notice_id: u64,
    /// Id of the single live "ports lost LAN broadcast" warning, updated in place as ports fall back/recover instead of pushing new lines.
    broadcast_warn_id: Option<u64>,
    /// Id of the single live "ports in use" warning, updated in place.
    port_conflict_warn_id: Option<u64>,
    /// The toast on screen (log id + when it appeared), or None. Exactly one shows at a time, so banners never stack.
    toast: Option<(u64, std::time::Instant)>,
    toast_queue: std::collections::VecDeque<u64>,
    /// Throttles the "game unreachable" banner, so a burst of failed sessions raises it once.
    last_unreachable_notice: Option<std::time::Instant>,
    log_view: String,
    log_view_prev: String,
    log_show_prev: bool,
    /// Which copy button last fired, so only that one flashes "copied" instead of a single shared flag.
    copied_flash: Option<String>,
    copied_since: Option<(String, std::time::Instant)>,
    highlight_copy: bool,
    reveal_code: bool,
    reveal_host_pw: bool,
    reveal_join_pw: bool,
    ports_h: Option<f32>,
    panel_drag: Option<PanelDrag>,
    members_w: Option<f32>,
    members_drag: Option<MembersDrag>,
    sharing_hidden: bool,
    /// Chat hidden by dragging the divider to the edge. Only a drag toggles this, never a window resize, so a narrow window shrinks the members panel instead.
    chat_hidden: bool,
    /// Last window width (logical px), so a resize can tell "dragged far enough to hide chat" from "merely narrow".
    window_w: f32,
    window_h: f32,
    // Firewall manager: firewall is the persisted rule set; the rest is UI state resolved lazily on modal open (detection runs subprocesses).
    firewall: crate::firewall::State,
    fw_backend: Option<crate::firewall::Backend>,
    fw_detected: Option<crate::firewall::Backend>,
    fw_available: Vec<crate::firewall::Backend>,
    /// Whether the firewall actually drops inbound broadcast (functional probe, not tool presence): Some(true) filtering, Some(false) open, None could not probe. Drives whether the firewall UI shows.
    fw_filtering: Option<bool>,
    /// macOS/Windows per-app firewall: Some(true) if Porthole is in the allow-list (card offers to remove it), None = unknown/not-applicable.
    fw_app_allowed: Option<bool>,
    fw_elevation: bool,
    fw_subnet: Option<String>,
    /// "Not now" on the per-app firewall prompt holds for the rest of the session.
    fw_app_declined: bool,
    fw_subnet_input: String,
    fw_port_input: String,
    fw_proto: ProtoChoice,
    fw_lan_only: bool,
    /// Open the whole port range in one rule (insecure convenience), instead of a single port.
    fw_all_ports: bool,
    /// Ports awaiting the "open firewall for discovery?" confirmation, batched into one elevation prompt. Peer: broadcast UDP ports; host: the game's TCP+UDP ports.
    fw_discovery_ports: Vec<(PortProto, u16)>,
    /// Set on modal open when the machine rebooted since the rules were applied, so a non-persistent backend may have dropped them. Drives the re-apply warning.
    fw_stale: bool,
    /// Host ports whose backend listens on 0.0.0.0, so only these can switch to the LAN address and show the "Broadcast to LAN" toggle. Set at detect time.
    host_wildcard: HashSet<(PortProto, u16)>,
    /// Host ports currently broadcasting to the LAN (backend switched to the host's LAN IP), so a 0.0.0.0 game is reachable by LAN players.
    host_broadcast: HashSet<(PortProto, u16)>,
    /// The address each wildcard port was added with, so turning broadcast off restores that exact address rather than a hardcoded loopback.
    host_broadcast_base: HashMap<(PortProto, u16), String>,
    /// Snapshot taken when the Select ports modal opens, making it transactional: Done keeps the edits, Cancel restores this. Nothing reaches a live host until Done.
    port_edit_backup: Option<PortEditBackup>,
    pulse_phase: f32,
    /// Drives the hop of the warning dot by a member: a 3 s cycle while any member has one.
    motion_frame: u32,
    attention_phase: f32,
    /// Appearance items new since the window was last opened, by key; dotted while it stays open.
    fresh_items: std::collections::HashSet<String>,
    #[cfg(feature = "addons")]
    pub(super) fresh_addons: std::collections::HashSet<String>,
    /// Whether any appearance item is new, kept so the header need not list theme files each frame.
    appearance_news: bool,
    /// The pack whose page the support window shows.
    dlc_page: theme::Source,
    fw_error: Option<String>,
    /// Result of the LAN broadcast self-test (firewall::broadcast_works); drives the "when possible" broadcast mode. False until the startup probe reports.
    broadcast_capable: bool,
    /// Host wants a temporary share code: the static code plus an embedded refreshable token, so people join a password lobby without typing the password. Remembered; the token is per-session.
    temp_share_code: bool,
    /// The session's temporary-share-code token (host only), or None when off. Fresh each session, never persisted.
    access_token: Option<String>,
    quitting: bool,
    gpu_guard: gpu_memory::Guard,
    /// Size, position and maximized state to reopen the main window with once its rebuild closed it.
    window_rebuild: Option<(iced::Size, Option<iced::Point>, bool)>,
    lobby_id: Option<u64>,
    pending_cold_join: Option<u64>,
    /// Hide the Supporter Pack purchase prompt.
    hide_dlc: bool,
    /// Host or join by code through the game-server runtime.
    anonymous: bool,
    /// Steam is not installed or not running; the home panel offers to carry on anonymously.
    steam_missing: bool,
    /// Started from the executable rather than by Steam and still undecided.
    outside_steam: bool,
    /// Kept after the choice: the Advanced setting to always go anonymous shows only then.
    launched_outside_steam: bool,
    news: Vec<news::NewsItem>,
    #[cfg(not(feature = "steam-edition"))]
    updater: updater::Updater,
    /// What was seen before this run: later posts sit above the "New" line until the app closes.
    /// None on a first run, where every post would be new.
    news_unseen_after: Option<u64>,
    /// 1.0, or below on a handheld's small screen: the base the UI scale setting multiplies.
    screen_fit: f32,
    /// The first news load, sent once Steam has started or is known to be missing.
    news_requested: bool,
    anon_name_input: String,
    /// Kept across a rejoin.
    history: history::History,
    diag_target: Option<u64>,
    /// (graph, position along it 0..1).
    graph_hover: Option<(u8, f32)>,
    avatars_forwarded: HashSet<u64>,
    /// Roster members whose avatars we asked Steam for ourselves.
    avatars_asked: HashSet<u64>,
    to_controller: Option<mpsc::UnboundedSender<Command>>,
    remember_close: bool,
    detected_lang: i18n::Lang,
    /// Marks a text setting (max peers, bind address) edited but not yet written; these persist when the Settings screen is left, not per keystroke.
    settings_dirty: bool,
    #[cfg(feature = "addons")]
    member_settings_dirty: bool,
    /// i18n key of the one expanded settings hint (None = all collapsed); only one shows at a time to keep Settings scannable.
    settings_hint: Option<String>,
    addons: addons::AddonHost,
    addon_prompts: std::collections::VecDeque<addons::Prompt>,
    /// The sudo password typed into an elevation card where pkexec cannot ask; cleared once used.
    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    elevate_password: String,
    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    elevate_checking: bool,
    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    elevate_wrong: bool,
    /// The shared settings as last synced with Steam Cloud; None until the cloud copy was read.
    cloud_shared: Option<String>,
    /// The shared settings as last stamped, read or not from the cloud yet.
    last_shared: String,
    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    addon_settings_target: String,
    #[cfg(feature = "addons")]
    addon_shortcut_capture: Option<String>,
    #[cfg(feature = "addons")]
    addon_shortcut_conflict: bool,
    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    listening_ticks: u8,
    lobby_addons_own: Vec<LobbyAddon>,
    lobby_addons_joined: Option<Vec<LobbyAddon>>,
    /// The list as the lobby data and the tunnel carry it.
    lobby_addons_wire: String,
    /// When the host last changed which addons it needs.
    addons_needed_since: std::time::Instant,
    lobby_info_sent: Option<porthole_core::protocol::LobbyInfo>,
    /// The host told us about the lobby itself; what the Steam lobby says is then not taken.
    lobby_info_heard: Option<porthole_core::protocol::LobbyInfo>,
    graph: Vec<(u64, porthole_core::protocol::Link)>,
    /// Members un-anonymized by a click on their avatar, while players are anonymized.
    revealed: HashSet<u64>,
    /// Enforced addons the requirement card last showed, so it reappears only when the host enforces one more, not on every roster refresh.
    addon_card_shown: Option<BTreeSet<String>>,
    /// A join held for the addons its host uses, with the list it was held for.
    #[cfg(feature = "addons")]
    join_after_addons: Option<(SteamMode, String, Vec<LobbyAddon>)>,
    /// The addon choice made for a join, by the id joined: the host asking for a password ends
    /// that try, and the next one with the password is the same join, not asked about twice.
    #[cfg(feature = "addons")]
    addons_answer: Option<(u64, Vec<LobbyAddon>, BTreeSet<String>)>,
    /// Addons the player already chose about before this join; the lobby does not ask again.
    #[cfg(feature = "addons")]
    addons_chosen_before_join: BTreeSet<String>,
    /// Turned on from the addon card for the current lobby only; off again on leaving.
    #[cfg(feature = "addons")]
    lobby_only_addons: BTreeSet<String>,
    /// Which addons may talk in the lobby being joined (see addon_gate), shared with the send path.
    addon_gate: std::sync::Arc<std::sync::Mutex<addon_gate::AddonGate>>,
    /// The send path past the gate, for messages it held and lets go later.
    addon_out: Option<addons::DgramOut>,
    /// The player's answers for the lobby being joined: addons it may use, and ones that stay silent.
    addons_approved: BTreeSet<String>,
    addons_declined: BTreeSet<String>,
    /// The addons the lobby uses that are on here and were not answered for, and the ticked ones.
    #[cfg(feature = "addons")]
    consent_asking: BTreeSet<String>,
    #[cfg(feature = "addons")]
    consent_picks: BTreeSet<String>,
    /// The ticked boxes on the addon card.
    #[cfg(feature = "addons")]
    addon_picks: BTreeSet<String>,
    /// Left the lobby to come back with the ticked addons on.
    #[cfg(feature = "addons")]
    rejoin_with_addons: Option<(SteamMode, String, Vec<LobbyAddon>)>,
    /// Addons a player in a lobby switched on or off: they take effect once the lobby is left,
    /// or at once through a rejoin.
    #[cfg(feature = "addons")]
    pub(super) addon_switches_waiting: BTreeMap<String, bool>,
    /// When the host last flipped each addon lobby switch in this lobby, by (addon, id).
    lobby_switch_flipped: HashMap<(usize, usize), std::time::Instant>,
    #[cfg(feature = "addons")]
    rejoin_for_switches: Option<(SteamMode, String)>,
    /// Settings edited in a lobby, by addon, for an addon that cannot take each change as it
    /// comes: they reach it all at once when the settings window closes.
    #[cfg(feature = "addons")]
    staged_addon_settings: BTreeMap<String, BTreeMap<String, String>>,
    #[cfg(feature = "addons")]
    addon_apply_now: bool,
    /// Staged settings of an addon that applies them only outside a lobby.
    #[cfg(feature = "addons")]
    deferred_addon_settings: BTreeMap<String, BTreeMap<String, String>>,
    /// What each hosting friend's lobby uses, from their rich presence.
    #[cfg(feature = "addons")]
    friend_addons: HashMap<u64, String>,
    /// A firewall change awaiting the user's say-so: the command shown and the message to replay once allowed.
    fw_pending: Option<(String, Box<Message>)>,
    sharing_tab: String,
    /// Host unreachable before we knew who relays: until this, member updates may bring a relay, then the join is given up.
    relay_wait_until: Option<std::time::Instant>,
    /// A join the host has neither taken nor turned away by then is given up: being in the Steam
    /// lobby with a link to the host is not being in the session.
    join_answer_by: Option<std::time::Instant>,
    /// The host has let us into this session at least once. Until then a lost link is a join that
    /// failed, not a session to reconnect to.
    admitted: bool,
    relay_consent: bool,
    route_declined: HashSet<u64>,
    route_probed: HashSet<u64>,
    route_checked: Option<std::time::Instant>,
    /// (winner of the last checks, wins in a row).
    route_streak: Option<(u64, u8)>,
    pub(super) route_never: bool,
    /// How members are reached when not direct: member -> the relay between. On a member, the only entry is the host's.
    member_via: HashMap<u64, u64>,
    /// Members already tried as a relay this join, so a failing one is not retried in a loop.
    relay_tried: HashSet<u64>,
    /// Members that answered, in this join, that they have a link to the host and hear it. Only
    /// they are offered or used as a way in: a member that lost the host too is no route.
    route_proven: HashSet<u64>,
    /// The member being asked right now.
    route_asking: Option<u64>,
    /// Members dialed only to be asked, in this attempt: their links coming and going say
    /// nothing about the host.
    route_asked: HashSet<u64>,
    /// (host, member): a member we dialed named its host; it is a relay candidate for that host.
    redirect_via: Option<(u64, u64)>,
    /// The member that redirected us had its own link to the host, so it is worth asking to carry us.
    redirect_carries: bool,
    relay_via: Option<(u64, u64)>,
    /// Steam's latest routes to the host: (made-at, host, direct round-trip, candidates as (member, us->them, them->host) best-first).
    relay_ranking: Option<(std::time::Instant, u64, Option<i32>, Vec<(u64, i32, i32)>)>,
    /// A relayed join is wanted but waits for a fresh ranking to pick the relay by.
    relay_join_wanted: bool,
    members_may_invite: bool,
    allow_id_input: String,
}

/// What the Firewall modal learns from the system when it opens.
#[derive(Debug, Clone)]
pub struct FwChecks {
    available: Vec<crate::firewall::Backend>,
    detected: Option<crate::firewall::Backend>,
    filtering: Option<bool>,
    app_allowed: Option<bool>,
    elevation: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    ControllerReady(mpsc::UnboundedSender<Command>),
    AddonTick,
    AddonToggle { addon: usize, slot: usize, on: bool },
    /// User acted on an addon tab node: Some(on) is a toggle, None a button.
    AddonAction { addon: usize, section: usize, node: String, value: Option<bool> },
    AddonLobbySetting { addon: usize, id: usize, on: bool },
    AddonMemberAction { addon: usize, member: u64 },
    SharingTab(String),
    OpenLink(String),
    ToggleReveal(Reveal),
    ToggleTempShareCode(bool),
    RefreshTempCode,
    FromController(Update),
    // popups
    OpenJoin,
    OpenDetect,
    OpenFriends,
    ClosePopup,
    PopupBack,
    ConfirmPorts,
    Detected(Vec<crate::procscan::ProcInfo>),
    DetectTick,
    ReconnectTick,
    ReconnectNow,
    ReconnectCancel,
    PulseTick,
    GlowTick,
    BackgroundTick,
    AttentionTick,
    AttentionWrap,
    OpenRelayLocation,
    OpenHint(&'static str, &'static str),
    CopiedTick,
    HistoryTick,
    /// The support window on this pack's page.
    OpenDlc(theme::Source),
    /// Redraws a view that counts down (invite buttons, lobby switches).
    SecondTick,
    /// Low-frequency tick logging own memory/handles/threads, so a long-session resource climb shows in a crash/freeze report.
    ResourceSample,
    GpuSample,
    GpuChecked(u64, bool),
    RebuildWindow(window::Id, iced::Size, Option<iced::Point>, bool),
    WindowFocus(bool),
    // friends
    /// Join a friend by SteamID with no known lobby: a direct P2P connect the transport upgrades to a full lobby join if they're hosting.
    JoinFriendDirect(u64),
    /// Join a known password-protected host by SteamID: prompt for the password before connecting, so the join doesn't bounce off a rejection.
    JoinLockedDirect(u64),
    InviteFriend(u64),
    ToggleFavourite(u64),
    UninviteFriend(u64),
    // process detection
    DetectSearch(String),
    AddDetected { proto: PortProto, port: u16, host: String, name: String, wildcard: bool },
    RemoveDetected { proto: PortProto, port: u16 },
    AddProcessPorts { name: String },
    RemoveProcessPorts { name: String },
    // port builder
    NewProtoChanged(ProtoChoice),
    ExportLobby,
    NewHostChanged(String),
    ResolveNewHost,
    NewHostResolved {
        from: String,
        to: Option<String>,
    },
    NewPortChanged(String),
    NewRemapToggled(bool),
    NewOfferChanged(String),
    AddPort,
    RemovePortGroup { host: String, protos: ProtoChoice, start: u16, end: u16, offer: Option<u16> },
    // resizable ports/friends-chat divider
    PanelResizeStart,
    PanelResizeMove(f32),
    PanelResizeEnd,
    // resizable members/chat divider
    MembersResizeStart,
    MembersResizeMove(f32),
    MembersResizeEnd,
    WindowResized(f32, f32),
    // presets
    PresetNameChanged(String),
    SavePreset,
    LoadPreset(String),
    DeletePreset(String),
    HostPasswordChanged(Secret),
    ClearLobbyDefaults,
    NewHostGameChanged(String),
    JoinChanged(String),
    FriendSearchChanged(String),
    JoinPasswordChanged(Secret),
    SubmitJoinPassword,
    StartHost,
    StartJoin,
    Stop,
    // members
    OpenMemberActions(u64),
    AskMemberModeration(u64, MemberModeration),
    ConfirmMemberModeration(u64, MemberModeration),
    #[cfg(feature = "addons")]
    ChangeMemberSlider { member: u64, addon: String, key: String, value: u16, save: bool },
    #[cfg(feature = "addons")]
    SaveMemberSettings,
    Unban(u64),
    OpenBanned,
    OpenSessionApprovals,
    ForgetApproval(PortProto, u16),
    ForgetAllApprovals,
    SessionApprovalsToggled(bool),
    OpenProfile(u64),
    // chat
    ChatChanged(String),
    ChatAction(usize, text_editor::Action),
    SendChat,
    // ports (peer approval)
    Approve(PortProto, u16),
    ApproveAll,
    RevokeAll,
    ApproveGroup { proto: PortProto, start: u16, end: u16 },
    BroadcastGroup { proto: PortProto, start: u16, end: u16 },
    ToggleExpandGroup { proto: PortProto, start: u16 },
    ToggleProcessCollapse(String),
    ApproveProcess(String),
    BroadcastProcessToggle(String),
    BroadcastHostProcessToggle(String),
    Revoke(PortProto, u16),
    ToggleBroadcast(PortProto, u16),
    BroadcastAll,
    PortRemapChanged(PortProto, u16, String),
    PortRemapBindChanged(PortProto, u16, String),
    RetryPort(PortProto, u16),
    OpenRemap(PortProto, u16),
    ConfirmRemap,
    // misc
    CopyCode,
    CopyLocal(String),
    ShowAddresses(String),
    OpenHelp,
    OpenSupporterStore,
    OpenSupporterSteam,
    OpenSupporterBrowser,
    RecheckSupporter,
    OpenDiscord,
    OpenDiscordBrowser,
    /// None = Porthole's own page, else the addon whose page to show.
    HelpTab(Option<String>),
    /// Help opened at one tab; None = Porthole's own page.
    OpenHelpTab(Option<String>),
    OpenVlanOffer,
    GoAnonymous,
    NewsLoaded(Vec<news::NewsItem>),
    #[cfg(not(feature = "steam-edition"))]
    ReleaseUpdate(updater::Action),
    OpenNews(usize),
    OpenAllNews,
    OpenDiagnostics(u64),
    DiagnosticsSelect(u64),
    /// None = directly.
    RouteThrough(Option<u64>),
    AskRouteThrough(u64),
    AcceptRouteSuggest,
    DeclineRouteSuggest,
    RouteSuggestNeverToggled(bool),
    SuggestRoutesToggled(bool),
    PadLayoutToggled(bool),
    PadPointerToggled(bool),
    CopyDiagnostics,
    CopyFlatpakCommand,
    HostSettled,
    OpenFlatpakFix,
    GraphHover(Option<(u8, f32)>),
    OpenWithSteam,
    UseSoftwareRendering,
    ShowReport,
    /// From SIGUSR1.
    #[cfg(unix)]
    SaveSnapshot,
    SendReport,
    NeverReport,
    ReportSent(bool),
    /// Tab, Shift+Tab, the arrows, a d-pad or stick.
    Nav(focus_nav::Move),
    /// A navigation key: the controller's hints go away, then it does what it says.
    KeyNav(Box<Message>),
    /// A click or tap: the controller's hints go away.
    PointerUsed,
    /// A control that only shows something when focused or pointed at: pressing it does nothing.
    Noop,
    /// Escape or a controller's back button.
    NavBack,
    /// Page Up, Page Down, Home or End with keyboard focus showing.
    Page(focus_nav::Page),
    /// A controller's confirm button.
    NavConfirm,
    NavConfirmAt(focus_nav::Map),
    /// A finger lifted: a text field it focused gets Steam's keyboard.
    Tapped,
    TappedAt(focus_nav::Map),
    /// A controller's back button, after an open menu had the chance to take it.
    NavBackChecked,
    Pad(gamepad::Input),
    OutsideSteamStartChanged(config::OutsideSteamStart),
    UseSteam,
    AnonNameInput(String),
    SaveAnonName,
    HomeHost,
    Rejoin(u64),
    ForgetRecent(u64),
    OpenIssueReport,
    OpenCredits,
    OpenLobbyConfig,
    OpenLobbyAddons,
    LobbyCfgGameChanged(String),
    LobbyCfgPasswordChanged(Secret),
    LobbyCfgMaxPlayersChanged(String),
    LobbyCfgVisibilityChanged(Visibility),
    // Firewall manager.
    OpenFirewall,
    FwProtoChanged(ProtoChoice),
    FwPortChanged(String),
    FwLanOnlyToggled(bool),
    FwAllPortsToggled(bool),
    FwScriptBackendChanged(crate::firewall::ScriptBackend),
    FwDiscoveryConfirm,
    FwDiscoverySkip,
    ToggleHostBroadcast(u16, u16),
    HostBroadcastAll,
    FwReapply,
    FwSubnetChanged(String),
    FwAddRule,
    FwAllowApp,
    FwDisallowApp,
    FwChecked(Option<FwChecks>),
    FwPoll,
    FwAllowedResolved(Option<bool>),
    FwRemoveRule(usize),
    FwRemoveAll,
    SaveLobbyConfig,
    CopyLog,
    SendIssueReport,
    OpenIssueOnGithub,
    IssueNoteAction(text_editor::Action),
    IssueReportSent(bool),
    IssueIncludeLogsToggled(bool),
    IssueIncludeSteamLogsToggled(bool),
    LogsShowPrevToggled(bool),
    DismissError,
    ToastTick,
    DismissToast,
    OpenNotifications,
    ClearNotifications,
    // settings
    ToggleSettings,
    #[cfg(feature = "addons")]
    ShowAddons,
    #[cfg(feature = "addons")]
    ToggleAddonEnabled(String),
    /// Leave and join again, so the addons switched while in the lobby take effect.
    #[cfg(feature = "addons")]
    RejoinForAddons,
    #[cfg(feature = "addons")]
    RemoveAddon(String),
    #[cfg(feature = "addons")]
    InstallAddon,
    #[cfg(feature = "addons")]
    AddonFileDropped(std::path::PathBuf),
    #[cfg(feature = "addons")]
    AddonPromptAnswer(u64, addons::PromptAnswer),
    #[cfg(feature = "addons")]
    ElevatePasswordInput(Secret),
    #[cfg(feature = "addons")]
    ElevatePasswordSubmit(u64),
    #[cfg(feature = "addons")]
    /// The password that was checked travels with the result, so an edit during the check is not sent.
    ElevatePasswordChecked(u64, bool, Secret),
    #[cfg(feature = "addons")]
    DismissAddonRequirement,
    #[cfg(feature = "addons")]
    JoinAfterAddons,
    #[cfg(feature = "addons")]
    PickAddon(String),
    #[cfg(feature = "addons")]
    ConsentPick(String),
    #[cfg(feature = "addons")]
    ConsentDone,
    #[cfg(feature = "addons")]
    RejoinWithAddons,
    FwElevationAnswer(ElevationAnswer),
    #[cfg(feature = "addons")]
    OpenAddonSettings(String),
    #[cfg(feature = "addons")]
    AddonSettingEdited { addon: String, key: String, value: String },
    #[cfg(feature = "addons")]
    AddonSettingBrowse { addon: String, key: String },
    #[cfg(feature = "addons")]
    AddonShortcutCapture(String),
    #[cfg(feature = "addons")]
    AddonShortcutCaptured(Option<String>),
    #[cfg(feature = "addons")]
    AddonSettingsReset(String),
    #[cfg(feature = "addons")]
    AddonSettingAction { addon: usize, id: usize },
    /// The settings card's own button: what was changed in a lobby is applied now, not at close.
    #[cfg(feature = "addons")]
    AddonSettingsApply,
    RelayRuleChanged(config::RelayRule),
    MembersMayInviteToggled(bool),
    AllowIdChanged(String),
    AllowIdSubmit,
    VisibilityChanged(Visibility),
    MaxPeersChanged(String),
    SaveModeChanged(config::SavePorts),
    ExperimentalToggled(bool),
    RememberLobbyToggled(bool),
    ToggleTrackProcess(String),
    IgnorePortInput(String),
    IgnoreProtoChanged(config::IgnoreProto),
    IgnorePortAdd,
    IgnorePortRemove(config::IgnorePort),
    ShowInBrowserToggled(bool),
    LobbyDescriptionChanged(String),
    RefreshLobbyList,
    JoinViewChanged(JoinView),
    BrowserOwnerChanged(String),
    BrowserGameChanged(String),
    BrowserDescChanged(String),
    BrowserHideLockedToggled(bool),
    BrowserCompatToggled(bool),
    BrowserFavouritesToggled(bool),
    BrowserSortBy(BrowserSort),
    BrowserSelect(u64),
    BrowserConnect,
    BindAddressChanged(String),
    AutoApproveToggled(bool),
    // auto-approve allow-list editor (Settings)
    AllowProtoChanged(ProtoChoice),
    AllowPortChanged(String),
    AddAllowPort,
    RemoveAllowGroup { protos: ProtoChoice, start: u16, end: u16 },
    DetectHideKnownToggled(bool),
    DetectHideEphemeralToggled(bool),
    ShowGameToggled(bool),
    RelayClusterChanged(String),
    OpenConnectionMethod,
    ConnectionMethodSelected(ConnectionMethod),
    SaveConnectionMethod,
    StunServerChanged(usize, String),
    AddStunServer,
    RemoveStunServer(usize),
    TurnRowChanged(usize, TurnField, Secret),
    AddTurnRow,
    RemoveTurnRow(usize),
    UploadLimitChanged(String),
    UploadPresetChanged(BandwidthPreset),
    DownloadLimitChanged(String),
    DownloadPresetChanged(BandwidthPreset),
    /// None turns the badge off; Some(0) is the plain badge, Some(1) carries the join date.
    BadgeChosen(Option<u8>),
    NameStyleChosen(Option<u8>),
    OpenAppearance,
    /// None turns the cosmetic off; Some picks a design and turns it on.
    BannerStyleChosen(Option<u8>),
    FrameStyleChosen(Option<u8>),
    CustomTitlebarToggled(bool),
    AdvancedToggled(bool),
    ToggleSettingHint(String),
    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    AddonMandatory { name: String, on: bool },
    AllowAnonymousToggled(bool),
    AnonymousNameChanged(String),
    AnonymizeToggled(bool),
    RevealPlayer(u64),
    HeaderButtonToggled { key: &'static str, on: bool },
    BroadcastModeChanged(config::BroadcastMode),
    BroadcastCapability(bool),
    BroadcastBindChanged(String),
    BroadcastAddrChanged(String),
    BroadcastAddrInput(String),
    BroadcastAddrAuto(bool),
    FwSkipEphemeralToggled(bool),
    FwAlwaysManageToggled(bool),
    /// Send tunnelled TCP/control with no Nagle hold (lower ping, a little more overhead).
    GroupPacketsToggled(bool),
    /// How long a dropped tunnel (and its game ports) is held before teardown/reconnect. Whole seconds, clamped to the safe range.
    ReconnectHoldChanged(u32),
    RateLimitChanged(RateKey, u64),
    Redial,
    CloseActionChanged(CloseAction),
    DiscordPresenceToggled(bool),
    StartInTrayToggled(bool),
    LanguageChanged(i18n::LangChoice),
    UiScaleChanged(f32),
    UiScaleStep(f32),
    UiScaleReset,
    PanelGapChanged(u8),
    PanelLayoutChanged(Option<bool>),
    ThemeChanged(String),
    ColorsChosen(String),
    OwnColorsToggled(bool),
    BadgePartChosen { icon: bool, design: Option<u8> },
    EffectSetting(EffectSetting, bool),
    PanelBlurChanged(Option<f32>),
    PanelOpacityChanged(Option<f32>),
    BannerColorChosen(String),
    /// Our own banner's tint (theme::BANNER_TINTS), shown to everyone; 0 = as drawn.
    BannerTintChosen(u8),
    /// A banner tint finished on its worker; the redraw that follows shows it.
    BannerTinted,
    ResetAppearance,
    AppearanceScrolled(f32),
    BackdropReady(u64, Option<theme::Backdrop>),
    /// Preferred renderer ("" = automatic, else dx12/vulkan/gl/metal/software). Applied on next start, since the backend is chosen before the GUI loads.
    RenderBackendChanged(String),
    RelayTestToggled(bool),
    #[cfg(feature = "addons")]
    ReloadAddons,
    RelayWaitTick,
    ResetSettings,
    GpuDeviceLost,
    // window lifecycle
    WindowCloseRequested(window::Id),
    WindowClosed(window::Id),
    // custom title bar controls (used when custom_titlebar is on)
    WindowDrag,
    WindowMinimize,
    WindowToggleMaximize,
    WindowCloseClicked,
    QuitClicked,
    WindowResize(window::Direction),
    RememberCloseToggled(bool),
    CloseChoice(CloseAction),
    // produced by the tray; dead on platforms without one (macOS)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ShowMainWindow,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Quit,
    /// Actually exit, after a short grace for a leaving host's goodbye Bye to flush to peers.
    ExitNow,
    OpenedMain(window::Id),
    MainFirstFrame,
    /// Combined scale factor (monitor DPI times ours), queried once at first run to pick a DPI-aware default UI scale.
    GotScaleFactor(f32, Option<iced::Size>),
}

/// Next to the binary, or on macOS in the bundle's Resources, where non-code files have to live.
fn addons_dir() -> std::path::PathBuf {
    let Some(exe_dir) = crate::exe::own_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) else {
        return std::path::PathBuf::from("addons");
    };
    if exe_dir.join(".fingerprint").is_dir() {
        let edition = if cfg!(feature = "steam-edition") { "steam" } else { "standalone" };
        let staged = exe_dir.join("porthole-build").join(edition).join("addons");
        if staged.is_dir() {
            return staged;
        }
    }
    let in_resources = exe_dir.join("../Resources/addons");
    if cfg!(target_os = "macos") && in_resources.is_dir() {
        return in_resources;
    }
    crate::exe::shared_dir(&exe_dir).join("addons")
}

/// Persistent, user-writable addon dir (user/ and workshop/); separate from the bundled addons_dir so installs survive updates and work where the install dir is read-only (Windows).
fn addon_config_dir() -> std::path::PathBuf {
    directories::ProjectDirs::from("", "", "porthole")
        .map(|d| d.config_dir().join("addons"))
        .unwrap_or_else(addons_dir)
}

/// Every tier on disk; the enabled and disabled lists decide which ones run.
/// "name@version,..." of the addons that run: what other members see this side has.
pub(crate) fn own_addon_list(host: &addons::AddonHost) -> String {
    let running = host.catalog().iter().filter(|a| a.enabled && a.error.is_none());
    running.map(|a| format!("{}@{}", a.name, a.version)).collect::<Vec<_>>().join(",")
}

/// `for_this_lobby` and --addons turn addons on whatever the lists say, without changing them.
pub(crate) fn load_addons(config: &Config, for_this_lobby: &[String]) -> addons::AddonHost {
    let user_root = addon_config_dir();
    let (mut disabled, mut enabled) = (read_disabled_addons(&user_root), read_enabled_addons(&user_root));
    for name in addons::cli_addons().iter().chain(for_this_lobby) {
        disabled.remove(name);
        enabled.insert(name.clone());
    }
    addons::AddonHost::load(
        &addons_dir(),
        &user_root,
        &addon_run_dir(),
        &disabled,
        &enabled,
        &config.addon_settings,
        i18n::active().code(),
        addon_dev_root().as_deref(),
    )
}

#[cfg(feature = "addons")]
pub(crate) fn cli_addon_list() {
    let host = load_addons(&Config::load(), &[]);
    let catalog = host.catalog();
    if catalog.is_empty() {
        println!("{}", crate::cli_text::tr("cli_addon_none"));
        return;
    }
    for a in catalog {
        let state = if a.error.is_some() {
            "error"
        } else if a.enabled {
            "enabled"
        } else {
            "disabled"
        };
        println!("{:<24} {:<9} {} {} [{}]", a.name, state, a.title, a.version, a.tier);
        if let Some(e) = &a.error {
            println!("    {e}");
        }
    }
}

/// porthole addon enable|disable: the same files the manager writes; takes effect next launch.
#[cfg(feature = "addons")]
pub(crate) fn cli_addon_native_library(name: &str) -> Result<String, String> {
    addons::addon_native_library(&addons_dir(), &addon_config_dir(), addon_dev_root().as_deref(), name)
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(feature = "addons")]
pub(crate) fn cli_addon_set(name: &str, enable: bool) {
    let host = load_addons(&Config::load(), &[]);
    let Some(entry) = host.catalog().iter().find(|a| a.name == name) else {
        eprintln!("{}", crate::cli_text::tr("cli_addon_unknown").replace("{name}", name));
        std::process::exit(2);
    };
    let bundled = entry.tier == "bundled";
    set_addon_enabled(name, bundled, enable);
    let key = if enable { "cli_addon_enabled" } else { "cli_addon_disabled" };
    println!("{}", crate::cli_text::tr(key).replace("{name}", name));
}

/// A bundled addon is opted in (enabled.txt); any other is opted out (disabled.txt).
#[cfg(feature = "addons")]
fn set_addon_enabled(name: &str, bundled: bool, enable: bool) {
    let root = addon_config_dir();
    if bundled {
        let mut enabled = read_enabled_addons(&root);
        if enable {
            enabled.insert(name.to_string());
        } else {
            enabled.remove(name);
        }
        write_addon_list(&root, "enabled.txt", &enabled);
    } else {
        let mut disabled = read_disabled_addons(&root);
        if enable {
            disabled.remove(name);
        } else {
            disabled.insert(name.to_string());
        }
        write_addon_list(&root, "disabled.txt", &disabled);
    }
}

/// Tells the theme module which enabled addons are theme packs before the first theme is applied, with the addons not yet loaded.
#[cfg(feature = "addons")]
fn register_theme_packs() {
    let user_root = addon_config_dir();
    theme::set_packs(addons::scan_theme_packs(
        &addons_dir(),
        &user_root,
        &read_disabled_addons(&user_root),
        &read_enabled_addons(&user_root),
        addon_dev_root().as_deref(),
    ));
}

#[cfg(not(feature = "addons"))]
fn register_theme_packs() {
    theme::set_packs(Vec::new());
}

/// Renders the background the active theme owes on a worker thread; the window paints the
/// theme's colours meanwhile and the picture lands with `BackdropReady`.
/// The Appearance window's body: a theme change rebuilds the layers under it, which drops its
/// scroll state, so the offset is kept here and put back.
pub(super) const APPEARANCE_SCROLL: &str = "appearance-body";

pub(super) const VLAN_ADDON: &str = "virtual-lan";

/// One render at a time: a slider drag asks for one per step, each holding full-size pictures, and
/// a burst of them held gigabytes at once. The running one's arrival starts the latest pending.
static BACKDROP_RENDERING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn backdrop_task() -> Task<Message> {
    if BACKDROP_RENDERING.load(std::sync::atomic::Ordering::Relaxed) {
        return Task::none();
    }
    let Some((generation, spec)) = theme::pending_backdrop() else {
        return Task::none();
    };
    BACKDROP_RENDERING.store(true, std::sync::atomic::Ordering::Relaxed);
    Task::perform(
        async move {
            let (tx, rx) = iced::futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                let backdrop = theme::render_backdrop(&spec);
                crate::logbook::line(&match &backdrop {
                    Some(_) => format!("theme background rendered in {} ms", started.elapsed().as_millis()),
                    None => "theme background could not be rendered, the colours stay".to_string(),
                });
                let _ = tx.send(backdrop);
            });
            (generation, rx.await.ok().flatten())
        },
        |(generation, backdrop)| Message::BackdropReady(generation, backdrop),
    )
}

/// PORTHOLE_ADDON_DEV names a folder of addons under development; they shadow the installed copies.
fn addon_dev_root() -> Option<std::path::PathBuf> {
    std::env::var("PORTHOLE_ADDON_DEV").ok().map(std::path::PathBuf::from)
}

/// Where addons write/download files, outside the addon folder so remove and update never hit a stray or root-owned file.
fn addon_run_dir() -> std::path::PathBuf {
    directories::ProjectDirs::from("", "", "porthole")
        .map(|d| d.data_local_dir().join("addon-run"))
        .unwrap_or_else(|| addon_config_dir().join("run"))
}

fn read_addon_list(root: &std::path::Path, file: &str) -> std::collections::HashSet<String> {
    std::fs::read_to_string(root.join(file))
        .map(|s| s.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

fn read_disabled_addons(root: &std::path::Path) -> std::collections::HashSet<String> {
    read_addon_list(root, "disabled.txt")
}

/// The bundled addons the user turned on; they ship off.
fn read_enabled_addons(root: &std::path::Path) -> std::collections::HashSet<String> {
    read_addon_list(root, "enabled.txt")
}

#[cfg(feature = "addons")]
fn write_addon_list(root: &std::path::Path, file: &str, names: &std::collections::HashSet<String>) {
    let _ = std::fs::create_dir_all(root);
    let body: String = names.iter().map(|n| format!("{n}\n")).collect();
    let _ = std::fs::write(root.join(file), body);
}

/// Extracts a .zip addon into the user tier, returns its name. Requires an addon.toml; entries above it are stripped and path traversal is refused.
#[cfg(feature = "addons")]
fn install_addon_from_zip(root: &std::path::Path, zip_path: &std::path::Path) -> Result<String, String> {
    #[derive(serde::Deserialize)]
    struct NameOnly {
        name: String,
    }

    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;

    // The shallowest addon.toml marks the addon root; its parent is the prefix to strip.
    let mut manifest = None;
    for i in 0..zip.len() {
        let name = zip.by_index(i).map_err(|e| e.to_string())?.name().to_owned();
        if name.ends_with("addon.toml") && !name.contains("..") {
            let depth = name.matches('/').count();
            if manifest.as_ref().map_or(true, |(_, d)| depth < *d) {
                manifest = Some((name, depth));
            }
        }
    }
    let (manifest_path, _) = manifest.ok_or("archive has no addon.toml")?;
    let prefix = manifest_path.strip_suffix("addon.toml").unwrap_or("").to_owned();

    let toml_src = {
        use std::io::Read;
        let mut f = zip.by_name(&manifest_path).map_err(|e| e.to_string())?;
        let mut s = String::new();
        f.read_to_string(&mut s).map_err(|e| e.to_string())?;
        s
    };
    let name = toml::from_str::<NameOnly>(&toml_src).map_err(|e| e.to_string())?.name;
    if !porthole_core::protocol::valid_addon_id(&name) {
        return Err("addon.toml has an invalid name".into());
    }
    // A bundled addon shadows a user copy of the same name, so the install would never load.
    if addons_dir().join("bundled").join(&name).is_dir() {
        return Err(format!("{name} comes with Porthole; turn it on under Settings > Addons"));
    }

    let dest = root.join("user").join(&name);
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        // enclosed_name refuses absolute paths and .., which a bare name() joined onto dest would not.
        let Some(safe) = entry.enclosed_name().map(|p| p.to_path_buf()) else { continue };
        let rel = match safe.strip_prefix(prefix.as_str()) {
            Ok(r) if r.components().next().is_some() => r.to_path_buf(),
            _ => continue,
        };
        // A symlink could point back outside the addon dir once the exec bit is restored.
        let is_symlink = entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000);
        if is_symlink {
            continue;
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            let _ = std::fs::create_dir_all(&out);
            continue;
        }
        if let Some(p) = out.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let mut f = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
        // Preserve the exec bit so bundled helper scripts stay runnable.
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
        }
    }
    // Off until the user turns it on in Addons, where its powers are listed first.
    let mut disabled = read_disabled_addons(root);
    disabled.insert(name.clone());
    write_addon_list(root, "disabled.txt", &disabled);
    Ok(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevationAnswer {
    Cancel,
    Manual,
    Run,
}

/// An admitted member: when, and by whom (by = 0 means us, else the member who brought them).
#[derive(Debug, Clone, Copy)]
pub struct Invited {
    pub at: std::time::Instant,
    pub by: u64,
    /// Nobody asked: a member's Porthole vouched for its friend by itself.
    pub vouched: bool,
}

impl Invited {
    fn by_us() -> Invited {
        Invited { at: std::time::Instant::now(), by: 0, vouched: false }
    }

    /// Our own invite shows as sent for a few seconds, then the friend can be invited again.
    pub(super) fn fresh(&self) -> bool {
        self.by == 0 && self.at.elapsed() < std::time::Duration::from_secs(4)
    }
}

pub const NATIVE_PORTS: &str = "porthole/ports";

pub struct SharingSection {
    pub id: String,
    pub title: String,
    pub kind: SharingKind,
}

pub enum SharingKind {
    Native,
    Addon { addon: usize, section: usize, addon_name: String, tree: addons::Node },
}

#[derive(Debug, Clone, PartialEq)]
pub struct LobbyAddon {
    pub name: String,
    pub version: String,
    /// "required", "optional" or "unnecessary" (see `lobby_role`).
    pub role: String,
    /// Required, and the host removes members who don't run it (flag e on the wire).
    pub enforced: bool,
    /// The OSes it runs on; empty means all.
    pub platforms: Vec<String>,
}

#[cfg(feature = "addons")]
pub struct UnmetAddon {
    pub name: String,
    pub title: String,
    pub role: String,
    pub enforced: bool,
    pub state: String,
    pub can_enable: bool,
}

/// What an addon asks of the players of a lobby that uses it: "required", "optional" (offered,
/// and the host may make it required) or "unnecessary" (not offered; each player's own business).
/// The last two were first called "recommended" and "cosmetic".
pub(crate) fn lobby_role(raw: &str) -> Option<&'static str> {
    match raw {
        "required" => Some("required"),
        "optional" | "recommended" => Some("optional"),
        "unnecessary" | "cosmetic" => Some("unnecessary"),
        _ => None,
    }
}

/// Parses the lobby addon list "name@version:role:os+os:flags" (flag e = enforced). The host wrote it, so malformed entries are dropped and at most 32 taken.
pub(super) fn parse_lobby_addons(list: &str) -> Vec<LobbyAddon> {
    let clean = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    list.split(',')
        .take(32)
        .filter_map(|entry| {
            let (name, rest) = entry.split_once('@')?;
            let mut parts = rest.split(':');
            let version = parts.next()?;
            let role = lobby_role(parts.next()?)?;
            let platforms: Vec<String> =
                parts.next().map(|p| p.split('+').filter(|p| !p.is_empty()).map(str::to_owned).collect()).unwrap_or_default();
            let enforced = role == "required" && parts.next().is_some_and(|flags| flags.contains('e'));
            let known_os = platforms.iter().all(|p| ["linux", "windows", "macos"].contains(&p.as_str()));
            (clean(name, 32) && clean(version, 32) && known_os)
                .then(|| LobbyAddon { name: name.to_owned(), version: version.to_owned(), role: role.to_owned(), enforced, platforms })
        })
        .collect()
}

pub(super) fn member_addon_names(list: &str) -> Vec<&str> {
    member_addon_versions(list).into_iter().map(|(name, _)| name).collect()
}

pub(super) fn member_addon_versions(list: &str) -> Vec<(&str, &str)> {
    list.split(',').filter_map(|entry| entry.split_once('@')).collect()
}

/// True when name isn't a real display name yet: empty, or the numeric SteamID fallback while a persona loads.
fn name_is_placeholder(name: &str, id: u64) -> bool {
    name.is_empty() || name == id.to_string()
}

fn forget_unremembered(config: &mut Config) {
    // "Remember last lobby configuration" off: drop the remembered lobby fields in memory (not on disk) so Create opens at defaults.
    if !config.remember_lobby {
        config.last_password.clear();
        config.last_game.clear();
        config.visibility = Visibility::Private;
        config.max_peers = 8;
        config.lobby_description.clear();
        config.show_in_browser = false;
    }
    // Port memory is experimental and layered on lobby-remember: without BOTH, forget the ports, so a fresh install never restores ports.
    if !config.remember_lobby || !config.experimental {
        config.save_ports = config::SavePorts::Nothing;
        config.last_ports.clear();
        config.last_processes.clear();
    }
}

impl App {
    fn boot() -> (App, Task<Message>) {
        let mut config = Config::load();
        // So a command-line server reading this file can say it shares the window's settings.
        if !config.gui && !cfg!(test) {
            config.gui = true;
            config.save();
        }
        let anon_proof = if ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed) { pack_proof::load(config.account) } else { None };
        // Correct a hand-edited NaN/0 in config.toml before it reaches the window.
        config.ui_scale = Config::clamp_scale(config.ui_scale);
        forget_unremembered(&mut config);
        // A fixed language applies at once; following Steam waits for the client to report it (see Update::Language).
        i18n::set_active(config.language.unwrap_or(i18n::Lang::English));
        steam_focus::clear_left_pin();
        steam_focus::set_enabled(config.pad_layout_pin, config.effective_app_id());
        porthole_steam::input::use_pointer(steam_focus::pointer_applies(&config));
        let start_in_tray = config.start_in_tray && TRAY_AVAILABLE;
        // LAN interface IPs (best home-network first), used as the backend-address default so it matches what a 0.0.0.0 game resolves to, and for the lan_ips field.
        let lan_ips = lan_interface_ips();
        let mut app = App {
            main_window: None,
            main_shown: true,
            in_tray: false,
            gpu_lost: false,
            popup: if OUTSIDE_STEAM.load(std::sync::atomic::Ordering::Relaxed) && !ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed) {
                Popup::SteamChoice
            } else {
                Popup::None
            },
            popup_back: Vec::new(),
            role: Role::Idle,
            status: Status::Idle,
            steam_id: None,
            owns_supporter: anon_proof.is_some_and(|p| p.supporter),
            owns_halloween: anon_proof.is_some_and(|p| p.halloween),
            owns_neon: anon_proof.is_some_and(|p| p.neon),
            owns_winter: anon_proof.is_some_and(|p| p.winter),
            ownership_known: ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed),
            supporter_since: anon_proof.and_then(|p| p.supporter_since),
            last_supporter_check: std::time::Instant::now(),
            supporter_polls: 0,
            lobby_visibility: None,
            remap_target: None,
            addresses_target: None,
            host_ports: Vec::new(),
            committed_ports: HashMap::new(),
            new_proto: ProtoChoice::Both,
            new_remap: false,
            new_offer: String::new(),
            // Loopback, the common backend for a game on this PC. A 0.0.0.0 game gets the LAN address only via the per-port "Broadcast to LAN" toggle, not here.
            new_host: "127.0.0.1".into(),
            new_port: String::new(),
            new_allow_proto: ProtoChoice::Both,
            new_allow_port: String::new(),
            preset_name_input: String::new(),
            preset_combo: combo_box::State::new(
                config.presets.iter().map(|p| p.name.clone()).collect(),
            ),
            bind_combo: combo_box::State::new(bind_address_options()),
            remap_bind_opts: Vec::new(),
            relay_pings: Vec::new(),
            relay_available: true,
            upload_custom: matches!(
                BandwidthPreset::from_kbps(config.upload_limit_kbps),
                BandwidthPreset::Custom
            ),
            download_custom: matches!(
                BandwidthPreset::from_kbps(config.download_limit_kbps),
                BandwidthPreset::Custom
            ),
            // The manual-port address is a connect target, not a bind, so 0.0.0.0 (unconnectable) is dropped here but kept in the Settings bind fields.
            host_combo: combo_box::State::new(
                bind_address_options().into_iter().filter(|s| s != "0.0.0.0").collect(),
            ),
            broadcast_combo: combo_box::State::new(bind_address_options()),
            lan_ips,
            host_password_input: config.last_password.clone(),
            host_game_input: config.last_game.clone(),
            host_game_auto: config.last_game.trim().is_empty(),
            lobby_cfg_game: String::new(),
            lobby_cfg_password: String::new(),
            lobby_cfg_max_players: String::new(),
            lobby_cfg_visibility: Visibility::Public,
            join_input: config.last_join_code.clone(),
            join_error: None,
            friend_search: String::new(),
            join_password_input: String::new(),
            pending_join: None,
            join_password: String::new(),
            reconnect_at: None,
            reconnect_attempt: 0,
            reconnect_deadline: None,
            reconnect_since: None,
            retry_cooldown_until: None,
            joined_host: None,
            host_cosmetics: None,
            host_silent: 0,
            peer_silent: HashMap::new(),
            leave_reasons: HashMap::new(),
            roster_cosmetics: HashMap::new(),
            tunnel_versions: HashMap::new(),
            tunnel_addons: HashMap::new(),
            reapprove: HashMap::new(),
            session_approved: HashMap::new(),
            redial_pending: false,
            redialing: false,
            redial: None,
            member_links: std::collections::HashSet::new(),
            route_move: None,
            relay_rules: HashMap::new(),
            appearance_scroll: 0.0,
            help_tab: None,
            join_password_wrong: false,
            joined_with_code: false,
            issue_note: text_editor::Content::new(),
            steam_report_prefill: crate::logbook::steam_init_failure(),
            report_offer: None,
            report_text: None,
            pad_used: false,
            pad_active: false,
            pad_glyphs: (0, Vec::new()),
            preview_member: None,
            own_avatar: None,
            own_avatar_rgba: None,
            discord: (!crate::discord::CLIENT_ID.is_empty()).then(crate::discord::Presence::start),
            presence_shown: None,
            presence_since: None,
            glow_phase: 0.0,
            issue_sending: false,
            issue_include_logs: true,
            issue_snapshot: String::new(),
            issue_steam_offer: false,
            issue_include_steam_logs: false,
            members: BTreeMap::new(),
            join_order: HashMap::new(),
            join_seq: 0,
            tunnel_lobby: false,
            offered: BTreeMap::new(),
            expanded_ports: HashSet::new(),
            expanded_processes: HashSet::new(),
            chat: Vec::new(),
            chat_editors: Vec::new(),
            chat_input: String::new(),
            banned: BTreeMap::new(),
            friends: Vec::new(),
            lobbies: Vec::new(),
            lobby_querying: false,
            join_view: if config.join_browser && !ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed) { JoinView::Browser } else { JoinView::Friends },
            browser_owner_q: String::new(),
            browser_game_q: String::new(),
            browser_desc_q: String::new(),
            browser_hide_locked: false,
            browser_compat_only: false,
            browser_favourites_only: false,
            favourite_live: HashMap::new(),
            browser_sort: BrowserSort::Owner,
            browser_sort_asc: true,
            browser_selected: None,
            own_version: env!("CARGO_PKG_VERSION").to_string(),
            invited_friends: HashMap::new(),
            addon_kicked: HashSet::new(),
            deferred_joins: HashSet::new(),
            avatar_cache: HashMap::new(),
            detected: Vec::new(),
            detect_search: String::new(),
            // Under save_ports == Process, resume tracking the remembered games; reaching Process here means experimental port memory is on (the boot reset guarantees it).
            tracked_processes: if config.save_ports == config::SavePorts::Process {
                config.last_processes.iter().cloned().collect()
            } else {
                HashSet::new()
            },
            tracked_miss: HashMap::new(),
            ignore_ports_input: String::new(),
            ignore_proto_input: config::IgnoreProto::default(),
            window_focused: true,
            error: None,
            error_at: None,
            log_view: String::new(),
            log_view_prev: String::new(),
            log_show_prev: false,
            copied_flash: None,
            copied_since: None,
            notif_log: Vec::new(),
            next_notice_id: 0,
            broadcast_warn_id: None,
            port_conflict_warn_id: None,
            toast: None,
            toast_queue: std::collections::VecDeque::new(),
            last_unreachable_notice: None,
            highlight_copy: false,
            reveal_code: false,
            reveal_host_pw: false,
            reveal_join_pw: false,
            // Restore the remembered panel layout; the view re-clamps to the current window, so a value saved on a bigger window is safe.
            ports_h: config.ports_h,
            panel_drag: None,
            members_w: config.members_w,
            members_drag: None,
            chat_hidden: config.chat_hidden,
            sharing_hidden: config.sharing_hidden,
            window_w: 720.0,
            window_h: 600.0,
            firewall: crate::firewall::load_state(),
            fw_backend: None,
            fw_detected: None,
            fw_available: Vec::new(),
            fw_filtering: None,
            fw_app_allowed: None,
            fw_elevation: false,
            fw_subnet: None,
            fw_app_declined: false,
            fw_subnet_input: String::new(),
            fw_port_input: String::new(),
            fw_proto: ProtoChoice::Both,
            fw_lan_only: true,
            fw_all_ports: false,
            fw_discovery_ports: Vec::new(),
            fw_stale: false,
            host_wildcard: HashSet::new(),
            host_broadcast: HashSet::new(),
            host_broadcast_base: HashMap::new(),
            port_edit_backup: None,
            pulse_phase: 0.0,
            motion_frame: 0,
            attention_phase: 0.0,
            fresh_items: std::collections::HashSet::new(),
            #[cfg(feature = "addons")]
            fresh_addons: std::collections::HashSet::new(),
            appearance_news: false,
            dlc_page: theme::Source::Supporter,
            fw_error: None,
            broadcast_capable: false,
            temp_share_code: config.temp_share_code,
            access_token: None,
            quitting: false,
            gpu_guard: gpu_memory::Guard::default(),
            window_rebuild: None,
            lobby_id: None,
            pending_cold_join: COLD_JOIN.with(|c| c.take()),
            hide_dlc: COLD_HIDE_DLC.with(|c| c.get()),
            anonymous: ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed),
            steam_missing: false,
            outside_steam: OUTSIDE_STEAM.load(std::sync::atomic::Ordering::Relaxed) && !ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed),
            launched_outside_steam: OUTSIDE_STEAM.load(std::sync::atomic::Ordering::Relaxed),
            news: Vec::new(),
            #[cfg(not(feature = "steam-edition"))]
            updater: updater::Updater::default(),
            news_unseen_after: None,
            screen_fit: 1.0,
            news_requested: ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed) || OUTSIDE_STEAM.load(std::sync::atomic::Ordering::Relaxed),
            anon_name_input: String::new(),
            history: history::History::default(),
            diag_target: None,
            graph_hover: None,
            avatars_forwarded: HashSet::new(),
            avatars_asked: HashSet::new(),
            to_controller: None,
            remember_close: false,
            detected_lang: i18n::Lang::English,
            settings_dirty: false,
            #[cfg(feature = "addons")]
            member_settings_dirty: false,
            settings_hint: None,
            addons: load_addons(&config, &[]),
            addon_prompts: std::collections::VecDeque::new(),
            elevate_password: String::new(),
            elevate_checking: false,
            elevate_wrong: false,
            cloud_shared: None,
            last_shared: String::new(),
            addon_settings_target: String::new(),
            #[cfg(feature = "addons")]
            addon_shortcut_capture: None,
            #[cfg(feature = "addons")]
            addon_shortcut_conflict: false,
            listening_ticks: 0,
            member_via: HashMap::new(),
            relay_tried: HashSet::new(),
            route_proven: HashSet::new(),
            route_asking: None,
            route_asked: HashSet::new(),
            redirect_via: None,
            redirect_carries: false,
            relay_consent: false,
            route_declined: HashSet::new(),
            route_probed: HashSet::new(),
            route_checked: None,
            route_streak: None,
            route_never: false,
            relay_via: None,
            relay_ranking: None,
            relay_join_wanted: false,
            members_may_invite: false,
            allow_id_input: String::new(),
            lobby_addons_own: Vec::new(),
            lobby_addons_joined: None,
            lobby_addons_wire: String::new(),
            addons_needed_since: std::time::Instant::now(),
            lobby_info_sent: None,
            lobby_info_heard: None,
            addon_card_shown: None,
            #[cfg(feature = "addons")]
            join_after_addons: None,
            #[cfg(feature = "addons")]
            addons_answer: None,
            #[cfg(feature = "addons")]
            addons_chosen_before_join: BTreeSet::new(),
            #[cfg(feature = "addons")]
            lobby_only_addons: BTreeSet::new(),
            addon_gate: Default::default(),
            addon_out: None,
            addons_approved: BTreeSet::new(),
            addons_declined: BTreeSet::new(),
            #[cfg(feature = "addons")]
            consent_asking: BTreeSet::new(),
            #[cfg(feature = "addons")]
            consent_picks: BTreeSet::new(),
            #[cfg(feature = "addons")]
            addon_picks: BTreeSet::new(),
            #[cfg(feature = "addons")]
            rejoin_with_addons: None,
            #[cfg(feature = "addons")]
            addon_switches_waiting: BTreeMap::new(),
            lobby_switch_flipped: HashMap::new(),
            #[cfg(feature = "addons")]
            rejoin_for_switches: None,
            #[cfg(feature = "addons")]
            staged_addon_settings: BTreeMap::new(),
            #[cfg(feature = "addons")]
            addon_apply_now: false,
            #[cfg(feature = "addons")]
            deferred_addon_settings: BTreeMap::new(),
            #[cfg(feature = "addons")]
            friend_addons: HashMap::new(),
            graph: Vec::new(),
            revealed: HashSet::new(),
            fw_pending: None,
            sharing_tab: String::new(),
            relay_wait_until: None,
            join_answer_by: None,
            admitted: false,
            flaps: (0, None),
            config,
            connection_draft: None,
        };
        app.last_shared = app.config.shared_settings();
        if let Some(copy) = app.config.unreadable_copy.clone() {
            let file = copy.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            app.push_notice(NoticeLevel::Warn, "settings", i18n::tr("notice_config_unreadable").replace("{file}", &file));
        }
        // gamescope can hand touches over as clicks: a drag that starts on a button scrolls there too.
        // Tests drive this flag themselves; a boot in a parallel test must not reset it.
        if !cfg!(test) {
            iced::widget::focus::set_mouse_is_finger(under_gamescope());
        }
        app.refresh_news();
        // Resolve firewall capability once at startup (runs subprocess probes), so the LAN controls render from the first frame, not only after opening Settings -> Firewall.
        app.firewall = crate::firewall::load_state();
        app.fw_available = crate::firewall::available();
        app.fw_detected = crate::firewall::detect();
        app.fw_filtering = crate::firewall::probe_filtering();
        // "Broadcast when possible" reuses the self-test: Some(false) means our broadcast looped back (works here). Windows probe_filtering is a no-op (None), settled by the off-thread task below.
        app.broadcast_capable = matches!(app.fw_filtering, Some(false));
        app.fw_backend = app.firewall.backend.or(app.fw_detected);
        app.fw_elevation = crate::firewall::elevation_available();
        app.restage_last_ports();
        let news = if app.news_requested { news_task() } else { Task::none() };
        let startup = Task::batch([
            backdrop_task(),
            news,
            #[cfg(not(feature = "steam-edition"))]
            updater::Updater::check().map(Message::ReleaseUpdate),
        ]);
        if start_in_tray {
            (app, startup)
        } else {
            // Next: create the window and GPU renderer, where a bad driver or the Steam overlay hook can crash natively (no Rust panic). If the log stops here, that is where it died.
            crate::logbook::line("opening main window");
            crate::memwatch::log_now();
            crate::logbook::window_opening();
            // Under gamescope, open visible and fullscreen (revealing via set_mode would drop fullscreen); on desktop, open hidden and reveal after the first frame to avoid a flash.
            let visible = under_gamescope();
            let (id, task) =
                window::open(main_window_settings(app.interface_scale(), app.config.custom_titlebar, visible));
            let mut app = app;
            app.main_window = Some(id);
            app.main_shown = visible;
            app.ask_anon_name();
            if crate::logbook::take_gpu_crash_offer()
                && app.config.render_backend.as_deref() != Some("software")
            {
                app.open_popup(Popup::GpuCrashed);
            }
            let reports = app.offer_saved_report();
            let skipped = crate::logbook::take_skipped_renderers();
            if !skipped.is_empty() {
                let names = skipped.iter().map(|r| view::renderer_name(r)).collect::<Vec<_>>().join(", ");
                app.push_notice(NoticeLevel::Warn, "graphics", i18n::tr("notice_renderer_skipped").replace("{renderers}", &names));
            }
            // Save-last-used == Process: scan now so the remembered game's ports auto-stage in the background. The boot reset guarantees this mode only survives with experimental port memory on.
            let boot = if app.config.save_ports == config::SavePorts::Process
                && !app.config.last_processes.is_empty()
            {
                Task::batch([task.map(Message::OpenedMain), broadcast_probe_task(), detect_scan_task()])
            } else {
                Task::batch([task.map(Message::OpenedMain), broadcast_probe_task()])
            };
            (app, Task::batch([boot, reports, startup]))
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run(controller_worker),
            #[cfg(not(feature = "steam-edition"))]
            iced::time::every(std::time::Duration::from_secs(6 * 3600)).map(|_| Message::ReleaseUpdate(updater::Action::Check)),
            Subscription::run(theme::tint_updates).map(|()| Message::BannerTinted),
            window::close_requests().map(Message::WindowCloseRequested),
            window::close_events().map(Message::WindowClosed),
            window_focus_events(),
            tray::subscription(),
            Subscription::run(gamepad::events).map(Message::Pad),
        ];
        #[cfg(feature = "addons")]
        subs.push(file_drops());
        #[cfg(feature = "addons")]
        let capturing = self.addon_shortcut_capture.is_some();
        #[cfg(not(feature = "addons"))]
        let capturing = false;
        if capturing {
            #[cfg(feature = "addons")]
            subs.push(addon_shortcut_keys());
        } else {
            subs.extend([scale_shortcuts(), nav_keys()]);
        }
        // The memory watch: a log line every 15 minutes, and a saved report when our use climbs.
        subs.push(iced::time::every(std::time::Duration::from_secs(60)).map(|_| Message::ResourceSample));
        #[cfg(unix)]
        subs.push(Subscription::run(snapshot_signal));
        #[cfg(unix)]
        subs.push(Subscription::run(stop_signal));
        if self.main_window.is_some() && !under_gamescope() {
            subs.push(iced::time::every(std::time::Duration::from_secs(60)).map(|_| Message::GpuSample));
        }
        // Poll for Supporter Pack ownership until owned, plus on focus. is_subscribed_app is a local query (no network). Steam reads not-owned for the first seconds, so poll fast then back off.
        if !self.owns_every_dlc() && !self.hide_dlc {
            let interval = if self.supporter_polls < SUPPORTER_FAST_POLLS {
                std::time::Duration::from_secs(3)
            } else {
                std::time::Duration::from_secs(60)
            };
            subs.push(iced::time::every(interval).map(|_| Message::RecheckSupporter));
            subs.push(supporter_focus_checks());
        }
        // Reveal the hidden window once it paints a frame; both feeds drop once shown. The timer is a safety net in case no frame event arrives while hidden.
        if !self.main_shown && self.main_window.is_some() {
            subs.push(window::frames().map(|_| Message::MainFirstFrame));
            subs.push(
                iced::time::every(std::time::Duration::from_millis(200))
                    .map(|_| Message::MainFirstFrame),
            );
        }
        // Listen to raw mouse motion only while a divider drag is live, so high-frequency cursor events don't wake the app otherwise.
        if self.panel_drag.is_some() {
            subs.push(panel_resize_events());
        }
        if self.members_drag.is_some() {
            subs.push(members_resize_events());
        }
        // Poll the port detector every couple of seconds while open, so a server started/stopped elsewhere shows up. Off-thread, only while open.
        if self.popup == Popup::Detect {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::DetectTick),
            );
        } else if self.role != Role::Idle && !self.tracked_processes.is_empty() {
            // Hosting with a tracked game: keep scanning (slower) so a port the game opens later is offered automatically. Restricted to hosting so a remembered game doesn't poll /proc forever.
            subs.push(
                iced::time::every(std::time::Duration::from_secs(4)).map(|_| Message::DetectTick),
            );
        }
        // Motion only while frames reach the screen: a hidden or minimized window still rebuilds its
        // view on every message. A slow tick keeps this re-read, so the motion comes back.
        let drawing = iced_wgpu::diagnostics::stats().since_present_secs.is_none_or(|s| s < 2);
        // Every redraw costs graphics memory on some drivers (a 3.1.1 report: about 40 KB a frame on
        // an AMD laptop under DX12), so a window in the background, the game in front, stays still.
        let animating = drawing && self.window_focused && !software_rendering(self.main_shown);
        if drawing && self.effects_active() && let Some(ms) = theme::motion_frame_ms() {
            subs.push(iced::time::every(std::time::Duration::from_millis(ms)).map(|_| Message::BackgroundTick));
        }
        if !drawing {
            subs.push(iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::AttentionWrap));
        }
        // Spin Refresh while a lobby-list query is in flight. No periodic auto-refresh: querying the whole public list is costly.
        let glowing = |m: &Member| (m.supporter_name && theme::name_style_animated(m.name_style))
            || (m.supporter_banner && theme::banner_style_animated(m.banner_style));
        if drawing && self.effects_active()
            && (self.members.values().any(glowing)
                || (self.popup == Popup::Supporter && matches!(self.dlc_page, theme::Source::Neon | theme::Source::Winter))
                || (self.popup == Popup::Appearance && (self.preview_member.as_ref().is_some_and(glowing) || self.owns_any_dlc())))
        {
            subs.push(iced::time::every(std::time::Duration::from_millis(80)).map(|_| Message::GlowTick));
        }
        if animating && self.lobby_querying {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(90)).map(|_| Message::PulseTick),
            );
        }
        let cooling = self.lobby_switch_flipped.values().any(|at| at.elapsed() < LOBBY_SWITCH_COOLDOWN);
        if cooling || (self.invited_friends.values().any(Invited::fresh) && !self.managing_invites()) {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::SecondTick),
            );
        }
        if self.relay_wait_until.is_some() {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(500)).map(|_| Message::RelayWaitTick),
            );
        }
        // Tick while a reconnect is in progress to fire the re-join on backoff and update the modal timer. Also on Status::Reconnecting, so the timer keeps going between attempts.
        if self.reconnect_at.is_some() || self.status == Status::Reconnecting {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(300)).map(|_| Message::ReconnectTick),
            );
        }
        // Toasts age only while focused, so a background window has nothing to tick for: in 3.1.1
        // this redrew it ten times a second for as long as a toast stayed up.
        if self.window_focused && (self.toast.is_some() || !self.toast_queue.is_empty() || self.error.is_some()) {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(100)).map(|_| Message::ToastTick),
            );
        }
        // Stats arrive only on change; a steady ping would leave the graph one dot.
        if self.role != Role::Idle {
            subs.push(iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::HistoryTick));
        }
        if self.copied_flash.is_some() {
            subs.push(iced::time::every(std::time::Duration::from_millis(400)).map(|_| Message::CopiedTick));
        }
        if animating && self.offered.values().any(|p| p.state == PortState::Pending) {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(90)).map(|_| Message::PulseTick),
            );
        }
        #[cfg(feature = "addons")]
        let addon_dots = self.addons_news() || (self.popup == Popup::Addons && !self.fresh_addons.is_empty());
        #[cfg(not(feature = "addons"))]
        let addon_dots = false;
        let dots = !self.hide_dlc && (!self.anonymous && (self.dlc_news() || self.appearance_news) || !self.owns_any_dlc())
            || (self.popup == Popup::Appearance && !self.fresh_items.is_empty())
            || addon_dots
            || self.popup == Popup::Supporter;
        if animating && (dots || self.members.values().any(|m| !self.member_warnings(m, false).is_empty())) {
            // The dots and the Support us squeeze only move in the first part of each cycle; tick
            // through that, then sleep to the next cycle instead of redrawing a still window.
            const MOVING: f32 = 0.24;
            let step = std::time::Duration::from_millis(ATTENTION_TICK_MS);
            if self.attention_phase < MOVING {
                subs.push(iced::time::every(step).map(|_| Message::AttentionTick));
            } else {
                let rest = ((1.0 - self.attention_phase) / ATTENTION_STEP).ceil() as u32;
                subs.push(iced::time::every(step * rest.max(1)).map(|_| Message::AttentionWrap));
            }
        }
        // Also while an addon waits on a helper, or its answer sits until something else pumps.
        let addon_running = self.addons.catalog().iter().any(|a| a.enabled && a.error.is_none());
        if (matches!(self.status, Status::Running) && addon_running) || self.addons.waiting() {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(500)).map(|_| Message::AddonTick),
            );
        }
        // Watch for a caught GPU device loss so the title notice appears on its own. Fires once, then gated out; a 1s atomic poll until then.
        if !self.gpu_lost {
            subs.push(Subscription::run(gpu_loss_stream));
        }
        // While the per-app firewall modal (macOS/Windows) is open, re-check the allow-list every couple of seconds: the macOS ALF's own dialog can change the state outside our modal, so without this the card stays stale. Read-only, off-thread (see FwPoll).
        if self.popup == Popup::Firewall && cfg!(any(target_os = "macos", windows)) {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(2)).map(|_| Message::FwPoll),
            );
        }
        Subscription::batch(subs)
    }

    fn send(&self, command: Command) {
        if let Some(tx) = &self.to_controller {
            let _ = tx.send(command);
        }
    }

    fn apply_addon_actions(&mut self) -> Task<Message> {
        for action in self.addons.drain_actions() {
            match action {
                addons::Action::Log { addon, message } => {
                    crate::logbook::line(&format!("addon {addon}: {message}"));
                }
                addons::Action::Notify { addon, level, message } => {
                    crate::logbook::line(&format!("addon {addon}: {message}"));
                    let level = match level.as_str() {
                        "error" => NoticeLevel::Error,
                        "warn" => NoticeLevel::Warn,
                        _ => NoticeLevel::Info,
                    };
                    self.push_notice(level, &addon, message);
                }
                addons::Action::SendAddonMsg { addon, to, data } => {
                    self.send(Command::SendAddonMsg { addon, to, data });
                }
                addons::Action::SidecarSink { addon, sink } => {
                    self.send(Command::SetDgramSink { addon, sink });
                }
                addons::Action::SharePort { proto, port, label } => {
                    let proto =
                        if proto.eq_ignore_ascii_case("tcp") { PortProto::Tcp } else { PortProto::Udp };
                    let label = label
                        .map(|l| porthole_core::text::sanitize_name(&l))
                        .filter(|l| !l.is_empty())
                        .map(|l| porthole_core::protocol::clamp_label(&l).to_owned())
                        .unwrap_or_else(|| "Porthole LAN".to_owned());
                    if self.committed_ports.insert((proto, port), "127.0.0.1".into()).is_none() {
                        if !self.host_ports.iter().any(|p| p.proto == proto && p.port == port) {
                            self.host_ports.push(HostPort {
                                proto,
                                host: "127.0.0.1".into(),
                                port,
                                offer: port,
                                label: label.clone(),
                                tracked: false,
                                source: String::new(),
                            });
                        }
                        self.send(Command::AddHostPort(porthole_core::Backend {
                            proto,
                            host: "127.0.0.1".into(),
                            port,
                            exposed_port: port,
                            label,
                        }));
                    }
                }
                addons::Action::ApprovePort { proto, port, local } => {
                    let proto =
                        if proto.eq_ignore_ascii_case("tcp") { PortProto::Tcp } else { PortProto::Udp };
                    self.send(Command::ApprovePort { proto, port, local, bind: None });
                }
                addons::Action::Prompt(prompt) => {
                    self.addon_prompts.push_back(prompt);
                    #[cfg(feature = "addons")]
                    self.open_popup(Popup::AddonPrompt);
                }
                addons::Action::SettingSaved { addon, key, value } => {
                    self.config.addon_settings.entry(addon).or_default().insert(key, value);
                    self.config.save();
                }
                addons::Action::DismissPrompt(id) => {
                    // A password typed for a card that went away must not wait in the next one; one
                    // typed into the card in front stays when a card behind it goes.
                    if self.addon_prompts.front().is_some_and(|p| p.id == id) {
                        self.elevate_password.clear();
                        self.elevate_wrong = false;
                        self.elevate_checking = false;
                    }
                    self.addon_prompts.retain(|p| p.id != id);
                    #[cfg(feature = "addons")]
                    if self.addon_prompts.is_empty() && self.popup == Popup::AddonPrompt {
                        self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                    }
                }
            }
        }
        Task::none()
    }

    fn update_addon_context(&self) {
        let role = match self.role {
            Role::Hosting => "host",
            Role::Joined => "peer",
            Role::Idle => "idle",
        };
        let forwards: Vec<(String, u16, Option<u16>, String)> = self
            .offered
            .iter()
            .map(|((proto, port), op)| {
                let local = op
                    .local
                    .as_deref()
                    .and_then(|l| l.rsplit(':').next())
                    .and_then(|p| p.parse().ok());
                (proto_str(*proto).to_string(), *port, local, op.label.clone())
            })
            .collect();
        let steam_id = self.steam_id.map(|id| id.to_string()).unwrap_or_default();
        let visibility = match self.lobby_visibility {
            Some(Visibility::Public) => "public",
            Some(Visibility::Friends) => "friends",
            Some(Visibility::Private) => "private",
            None => "",
        };
        self.addons.set_context(role, &steam_id, forwards, visibility);
        let roster: Vec<(u64, String, bool)> =
            self.members.values().map(|m| (m.steam_id, m.name.clone(), m.is_owner)).collect();
        self.addons.set_roster(roster, self.steam_id.unwrap_or(0));
    }

    fn members_row_w(&self) -> f32 {
        let window_w = view::laid_out().map_or(self.window_w, |(w, _)| w);
        (window_w - self.members_row_chrome()).max(MEMBERS_W_MIN + MEMBERS_DIVIDER_SPAN + CHAT_MIN_W)
    }

    /// What to warn about on a member's row: addons the lobby wants that they lack, a different
    /// version, a login without Steam.
    pub(super) fn member_warnings(&self, m: &Member, detailed: bool) -> Vec<String> {
        let mut out = Vec::new();
        // Our own Steam member data is absent on a code join over the tunnel; the catalog is the truth.
        let has: Vec<(&str, &str)> = if m.is_you {
            self.addons.catalog().iter().filter(|a| a.enabled && a.error.is_none()).map(|a| (a.name.as_str(), a.version.as_str())).collect()
        } else {
            member_addon_versions(&m.addons)
        };
        let mut missing = Vec::new();
        let mut differ = Vec::new();
        // The host sets the lobby's list, so its own row always matches.
        for want in self.lobby_addons().iter().filter(|_| !m.is_owner) {
            match has.iter().find(|(name, _)| *name == want.name) {
                None if detailed => out.push(i18n::tr("warn_member_addon_missing").replace("{addon}", &self.addon_title(&want.name))),
                None => missing.push(self.addon_title(&want.name)),
                Some((_, version)) if !want.version.is_empty() && *version != want.version => {
                    let key = if detailed { "warn_member_addon_version" } else { "warn_addon_version" };
                    differ.push(i18n::fill(i18n::tr(key), &[("addon", &self.addon_title(&want.name)), ("version", version), ("lobby", &want.version)]));
                }
                Some(_) => {}
            }
        }
        if !missing.is_empty() {
            out.push(format!("{} {}", i18n::tr("warn_missing_addons"), missing.join(", ")));
        }
        out.extend(differ);
        if version_mismatch(m, &self.own_version) {
            let version = m.version.as_deref().filter(|v| !v.is_empty());
            if detailed {
                let key = if version.is_some() { "warn_member_app_version" } else { "warn_member_app_unknown" };
                out.push(i18n::fill(i18n::tr(key), &[("version", version.unwrap_or_default()), ("local", &self.own_version)]));
            } else {
                out.push(i18n::tr("warn_version_mismatch").replace("{version}", version.unwrap_or("?")));
            }
        }
        if porthole_steam::transport::is_game_server(m.steam_id) {
            let key = if detailed { "warn_member_anonymous" } else { "warn_anonymous" };
            out.push(i18n::tr(key).to_string());
        }
        out
    }

    pub(super) fn members_panel_w(&self) -> f32 {
        if self.chat_hidden {
            return self.members_row_w();
        }
        match self.members_w {
            Some(w) => w.clamp(MEMBERS_W_MIN, self.max_members_with_chat()),
            None => (self.members_row_w() * 0.4).max(MEMBERS_W_MIN),
        }
    }

    fn max_members_with_chat(&self) -> f32 {
        (self.members_row_w() - MEMBERS_DIVIDER_SPAN - CHAT_MIN_W).max(MEMBERS_W_MIN)
    }

    fn recheck_supporter(&mut self) {
        if self.owns_every_dlc() {
            return;
        }
        // This short guard only stops bursts of focus events; the subscription's timer is always slower, so the fast startup poll still runs at full rate.
        if self.last_supporter_check.elapsed() < std::time::Duration::from_secs(2) {
            return;
        }
        self.last_supporter_check = std::time::Instant::now();
        self.supporter_polls = self.supporter_polls.saturating_add(1);
        self.send(Command::RecheckSupporter);
    }

    /// Each item is shown only while its pack is owned: a pick survives losing the pack in config.
    pub(super) fn supporter_flags(&self) -> u8 {
        let c = &self.config;
        let held = |designs: &[theme::Design], style: u8| designs.get(style as usize).is_some_and(|d| self.owns(d.source));
        let mut flags = 0;
        if c.show_supporter_badge && held(&theme::BADGE_STYLES, c.supporter_badge_style) {
            flags |= SUP_BADGE;
        }
        if c.show_supporter_frame && held(&theme::FRAME_STYLES, c.supporter_frame_style) {
            flags |= SUP_FRAME;
        }
        if c.show_supporter_name && held(&theme::NAME_STYLES, c.supporter_name_style) {
            flags |= SUP_NAME;
        }
        if c.show_supporter_banner && held(&theme::BANNER_STYLES, c.supporter_banner_style) {
            flags |= SUP_BANNER;
        }
        flags
    }

    fn push_browser_listing(&self) {
        let description: String =
            self.config.lobby_description.chars().take(BROWSE_DESC_MAX).collect();
        self.send(Command::SetBrowserListing {
            show: self.config.show_in_browser,
            description,
            has_password: !self.host_password_input.trim().is_empty(),
        });
    }

    fn supporter_broadcast_since(&self) -> Option<u64> {
        let show = self.owns_supporter
            && self.config.show_supporter_badge
            && self.config.supporter_badge_style == 0
            && self.config.show_supporter_since;
        show.then_some(self.supporter_since).flatten()
    }

    fn worn_badge(&self) -> u32 {
        let owned_icon = |id: Option<u8>| id.filter(|&i| theme::BADGE_STYLES.get(i as usize).is_some_and(|d| self.owns(d.source))).map_or(0, |i| i + 1);
        let icon = match self.config.badge_icon {
            Some(theme::NO_BADGE_ICON) => theme::NO_BADGE_ICON,
            id => owned_icon(id),
        };
        let color = self.config.badge_color.filter(|&i| (i as usize) < theme::BADGE_STYLES.len()).map_or(0, |i| i + 1);
        u32::from_le_bytes([self.config.supporter_badge_style, icon, color, 0])
    }

    fn send_supporter_cosmetics(&mut self) {
        let flags = self.supporter_flags();
        let since = self.supporter_broadcast_since();
        let c = &self.config;
        let (banner, frame, name, badge, tint) =
            (c.supporter_banner_style, c.supporter_frame_style, c.supporter_name_style, self.worn_badge(), c.supporter_banner_tint);
        self.send(Command::SetSupporterCosmetics { flags, since, banner, frame, name, badge, tint });
        // Reflect our own badge at once instead of waiting for the Steam member-data round-trip; others see it via the host's tunnel broadcast or the LobbyDataUpdate re-read.
        if let Some(me) = self.steam_id
            && let Some(m) = self.members.get_mut(&me)
        {
            m.supporter = flags & SUP_BADGE != 0;
            m.supporter_frame = flags & SUP_FRAME != 0;
            m.supporter_name = flags & SUP_NAME != 0;
            m.supporter_banner = flags & SUP_BANNER != 0;
            m.supporter_since = since;
            m.banner_style = banner;
            m.frame_style = frame;
            m.name_style = name;
            m.badge_style = badge;
            m.banner_tint = tint;
        }
        self.refresh_preview();
    }

    /// The background and colour scheme actually worn: a pick from a pack not owned falls back to
    /// the plain look while the saved choice stays, so it returns once the pack is owned.
    pub(super) fn worn_theme(&self) -> (&str, &str) {
        let c = &self.config;
        theme::permitted_selection(&c.theme, &c.theme_colors, |source| {
            self.owns(source) || (!self.ownership_known && !matches!(source, theme::Source::Neon | theme::Source::Winter))
        })
    }

    fn look(&self) -> theme::Look<'_> {
        let mut look = self.config.look();
        let (theme, colors) = self.worn_theme();
        if colors.is_empty() {
            look.banner = "";
        }
        look.theme = theme;
        look.colors = colors;
        look
    }

    fn reapply_theme(&mut self) -> Task<Message> {
        if let Err(e) = theme::apply(self.look()) {
            self.push_notice(NoticeLevel::Error, "theme", e);
        }
        self.config.save();
        Task::batch([backdrop_task(), self.keep_appearance_scroll()])
    }

    fn keep_appearance_scroll(&self) -> Task<Message> {
        if self.popup != Popup::Appearance {
            return Task::none();
        }
        let offset = iced::widget::operation::AbsoluteOffset { x: None, y: Some(self.appearance_scroll) };
        iced::widget::operation::scroll_to(APPEARANCE_SCROLL, offset)
    }

    pub(super) fn owns(&self, source: theme::Source) -> bool {
        match source {
            theme::Source::Supporter => self.owns_supporter,
            theme::Source::Halloween => self.owns_halloween,
            theme::Source::Neon => self.owns_neon,
            theme::Source::Winter => self.owns_winter,
        }
    }

    fn owns_every_dlc(&self) -> bool {
        theme::Source::ALL.iter().all(|s| self.owns(*s))
    }

    pub(super) fn owns_any_dlc(&self) -> bool {
        theme::Source::ALL.iter().any(|s| self.owns(*s))
    }

    pub(super) fn dlc_unseen(&self, source: theme::Source) -> bool {
        !self.config.seen_dlc.iter().any(|k| k == source.key())
    }

    pub(super) fn dlc_news(&self) -> bool {
        theme::Source::ALL.iter().any(|s| self.dlc_unseen(*s))
    }

    pub(super) fn appearance_news(&self) -> bool {
        self.appearance_news
    }

    pub(super) fn fresh(&self, key: &str) -> bool {
        self.fresh_items.contains(key)
    }

    /// Every appearance item with its state, in the form `seen_items` records.
    fn appearance_tags(&self) -> Vec<(String, bool)> {
        let mut items: Vec<(String, bool)> = theme::BANNER_STYLES
            .iter()
            .chain(theme::FRAME_STYLES.iter())
            .chain(theme::NAME_STYLES.iter())
            .map(|d| (d.key.to_string(), self.owns(d.source)))
            .collect();
        for key in ["badge_plain", "badge_dated"] {
            items.push((key.to_string(), self.owns(theme::Source::Supporter)));
        }
        for d in theme::BADGE_STYLES.iter().skip(1) {
            items.push((d.key.to_string(), self.owns(d.source)));
        }
        for b in &theme::BUNDLED {
            items.push((format!("theme:{}", b.name), self.owns(b.source)));
        }
        items
    }

    fn tag((key, owned): &(String, bool)) -> String {
        format!("{key}@{}", if *owned { "owned" } else { "locked" })
    }

    pub(super) fn refresh_news(&mut self) {
        self.appearance_news = self.appearance_tags().iter().any(|t| !self.config.seen_items.contains(&Self::tag(t)));
    }

    #[cfg(feature = "addons")]
    pub(super) fn addons_news(&self) -> bool {
        self.addons.catalog().iter().any(|a| !self.config.seen_addons.contains(&a.name))
    }

    #[cfg(feature = "addons")]
    fn take_addon_news(&mut self) {
        let unseen: Vec<String> =
            self.addons.catalog().iter().map(|a| a.name.clone()).filter(|n| !self.config.seen_addons.contains(n)).collect();
        self.fresh_addons = unseen.iter().cloned().collect();
        if !unseen.is_empty() {
            self.config.seen_addons.extend(unseen);
            self.config.save();
        }
    }

    /// The home panel shows the news whenever the window is open and no session runs.
    fn note_news_seen(&mut self) {
        let newest = self.news.iter().map(|item| item.date).max().unwrap_or(0);
        if newest > self.config.news_seen && self.role == Role::Idle && self.main_window.is_some() {
            self.config.news_seen = newest;
            self.config.save();
        }
    }

    pub(super) fn news_is_new(&self, item: &news::NewsItem) -> bool {
        self.news_unseen_after.is_some_and(|seen| item.date > seen)
    }

    /// Opening the window shows what is new and records it as seen.
    fn take_news(&mut self) {
        let unseen: Vec<(String, bool)> =
            self.appearance_tags().into_iter().filter(|t| !self.config.seen_items.contains(&Self::tag(t))).collect();
        self.fresh_items = unseen.iter().map(|(key, _)| key.clone()).collect();
        if !unseen.is_empty() {
            self.config.seen_items.extend(unseen.iter().map(Self::tag));
            self.config.save();
        }
        self.appearance_news = false;
    }

    /// The support window on one pack's page; opening a page counts it as seen.
    fn show_dlc(&mut self, source: theme::Source) -> Task<Message> {
        self.refresh_preview();
        self.dlc_page = source;
        self.copied_flash = None;
        if self.popup != Popup::Supporter {
            self.open_popup(Popup::Supporter);
        }
        if self.dlc_unseen(source) {
            return self.save_setting(|c| c.seen_dlc.push(source.key().to_string()));
        }
        Task::none()
    }

    fn refresh_preview(&mut self) {
        let me = self.steam_id.unwrap_or(0);
        let mut m = match self.members.get(&me) {
            Some(m) => m.clone(),
            None => Member::bare(me, i18n::tr("appearance_you").to_string(), true),
        };
        let flags = self.supporter_flags();
        m.supporter = flags & SUP_BADGE != 0;
        m.supporter_frame = flags & SUP_FRAME != 0;
        m.supporter_name = flags & SUP_NAME != 0;
        m.supporter_banner = flags & SUP_BANNER != 0;
        m.supporter_since = self.supporter_broadcast_since();
        m.banner_style = self.config.supporter_banner_style;
        m.frame_style = self.config.supporter_frame_style;
        m.name_style = self.config.supporter_name_style;
        m.badge_style = self.worn_badge();
        m.banner_tint = self.config.supporter_banner_tint;
        if m.avatar.is_none() {
            m.avatar = self.own_avatar.clone();
            m.avatar_rgba = self.own_avatar_rgba.clone();
        }
        self.preview_member = Some(m);
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let popup = self.popup;
        #[cfg(feature = "addons")]
        let previous_settings = self.open_addon_settings().map(str::to_owned);
        let scale = self.config.ui_scale * self.screen_fit;
        let mut task = self.handle(message);
        #[cfg(feature = "addons")]
        if self.popup != Popup::AddonSettings {
            self.addon_shortcut_capture = None;
            self.addon_shortcut_conflict = false;
        }
        self.note_news_seen();
        #[cfg(feature = "addons")]
        {
            let settings = self.open_addon_settings().map(str::to_owned);
            let idle = self.role == Role::Idle;
            if (!self.staged_addon_settings.is_empty() && (settings.is_none() || idle))
                || (idle && !self.deferred_addon_settings.is_empty())
            {
                task = Task::batch([task, self.apply_staged_addon_settings()]);
            }
            if previous_settings != settings {
                if let Some(name) = previous_settings {
                    self.addons.settings_visibility(&name, false);
                }
                if let Some(name) = settings {
                    self.addons.settings_visibility(&name, true);
                }
                task = Task::batch([task, self.apply_addon_actions()]);
            }
        }
        // In UI units the window changes size with the scale, and no resize event says so.
        if (self.config.ui_scale * self.screen_fit - scale).abs() > f32::EPSILON
            && let Some(id) = self.main_window
        {
            task = Task::batch([task, window::size(id).map(|size| Message::WindowResized(size.width, size.height))]);
        }
        self.sync_presence();
        self.sync_lobby_info();
        self.sync_cloud_settings();
        // A window opened while the keyboard or a controller is in use starts on its main action.
        if self.popup != popup && self.popup != Popup::None && iced::widget::focus::visible() {
            return Task::batch([task, focus_nav::move_focus(focus_nav::Move::Next)]);
        }
        task
    }

    /// After a save, uploads the shared settings if they changed. Only once the cloud copy was read,
    /// so a fresh install never overwrites the settings another machine saved.
    fn sync_cloud_settings(&mut self) {
        if !config::SAVED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let shared = self.config.shared_settings();
        if shared == self.last_shared {
            return;
        }
        self.last_shared = shared.clone();
        // A machine that never synced keeps no stamp: its first sync compares how set up each side is.
        if self.config.cloud_changed_at == 0 && self.cloud_shared.is_none() {
            return;
        }
        // Unread cloud copy: the change is only noted, and stamped once that copy has been seen.
        if self.cloud_shared.is_none() {
            if !self.config.cloud_pending {
                self.config.cloud_pending = true;
                self.config.save();
                config::SAVED.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }
        // Never behind the stamp already held, so a clock running behind cannot make a change look old.
        self.config.cloud_changed_at = unix_now().max(self.config.cloud_changed_at + 1);
        self.config.save();
        config::SAVED.store(false, std::sync::atomic::Ordering::Relaxed);
        self.cloud_shared = Some(shared);
        self.send(Command::SaveSettings(self.config.cloud_settings()));
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        Self::log_msg(&message);
        match message {
            Message::ControllerReady(tx) => {
                self.to_controller = Some(tx);
                self.wire_addons();
                self.report_addon_failures();
                self.publish_addon_lines();
                self.send(Command::SetRelayRule(self.config.relay_through_me));
                self.send(Command::SetRelayTest(self.config.relay_test));
                self.send(Command::SetMembersMayInvite(self.config.members_may_invite));
                // Anonymous: no Steam ownership report will come, so announce what the proof covers.
                if self.anonymous && self.owns_any_dlc() {
                    self.send_supporter_cosmetics();
                }
                if let Some(lobby_id) = self.pending_cold_join.take() {
                    self.begin_peer(SteamMode::JoinLobby { lobby_id }, String::new());
                }
                Task::none()
            }
            Message::FromController(update) => {
                // The news lookup waits for Steam's start: they share a lock (init_lock), and a slow
                // DNS server would otherwise hold Steam up at boot.
                let news = (!self.news_requested && matches!(update, Update::SteamId(_) | Update::SteamMissing | Update::Error(_)))
                    .then(|| {
                        self.news_requested = true;
                        news_task()
                    });
                let task = self.on_update(update);
                match news {
                    Some(news) => Task::batch([task, news]),
                    None => task,
                }
            }
            Message::OpenJoin => {
                self.copied_flash = None;
                self.join_password_input.clear();
                self.join_password_wrong = false;
                self.open_popup(Popup::Join);
                // If the Join screen remembers the browser tab, refresh on open too (not just on switch), so it's never empty or stale on arrival.
                if self.join_view == JoinView::Browser {
                    self.lobby_querying = true;
                    self.send(Command::QueryLobbyList);
                }
                Task::none()
            }
            Message::OpenDetect => {
                self.detect_search.clear();
                self.snapshot_port_edit();
                self.open_popup(Popup::Detect);
                // Rescan off the UI thread so opening never stalls; the last results stay shown until the fresh scan lands.
                detect_scan_task()
            }
            Message::OpenFriends => {
                self.open_popup(Popup::Friends);
                Task::none()
            }
            Message::JoinFriendDirect(steam_id) => {
                self.begin_peer(SteamMode::DirectConnect { steam_id }, String::new());
                Task::none()
            }
            Message::JoinLockedDirect(steam_id) => {
                // Known password-protected: ask for the password up front, then connect with it, instead of bouncing off a wrong-password reject.
                self.pending_join = Some(SteamMode::DirectConnect { steam_id });
                self.join_password_input.clear();
                self.join_password_wrong = false;
                self.open_popup(Popup::JoinPassword);
                Task::none()
            }
            Message::InviteFriend(id) => {
                self.invited_friends.insert(id, Invited::by_us());
                // The Steam invite gets them into the lobby; as a member we also need the host to pass them its own gate, which it does if member invites are allowed.
                self.send(Command::Invite(id));
                if self.role == Role::Joined {
                    self.send(Command::InviteViaHost(id));
                }
                Task::none()
            }
            // One star per Steam id: a host starred in the browser is a favourite friend once added, and the reverse.
            Message::ToggleFavourite(id) => {
                if let Some(pos) = self.config.favourite_friends.iter().position(|&x| x == id) {
                    self.config.favourite_friends.remove(pos);
                    self.config.favourite_hosts.retain(|h| h.steam_id != id);
                    self.favourite_live.remove(&id);
                } else {
                    self.config.favourite_friends.push(id);
                    if let Some(e) = self.lobbies.iter().chain(self.favourite_live.values()).find(|e| e.owner_id == id).cloned() {
                        self.note_favourite_host(id, |h| fill_favourite_host(h, &e));
                    }
                    self.note_hosting_friends();
                }
                self.config.save();
                Task::none()
            }
            // Only redraws: the brief "invited" mark fades, while the invite itself stays on record, so
            // the lobby turning invite-only later still lists it with a way to take it back.
            Message::SecondTick => Task::none(),
            Message::ResourceSample => {
                // Not left to the Steam lobby's member updates, which a player outside it never causes.
                if self.role == Role::Hosting && self.lobby_addons_own.iter().any(|a| a.enforced) {
                    let ids: Vec<u64> = self.members.keys().copied().collect();
                    for id in ids {
                        self.maybe_kick_addon(id);
                    }
                }
                let state = self.memory_state();
                let frames = FRAMES.swap(0, std::sync::atomic::Ordering::Relaxed);
                let presented = iced_wgpu::diagnostics::stats().presented;
                let drawn = presented.saturating_sub(PRESENTED_BEFORE.swap(presented, std::sync::atomic::Ordering::Relaxed));
                match crate::memwatch::tick(gpu_memory::own_usage(), Some(frames), Some(drawn), || state) {
                    Some(fired) => self.on_memory_watch(fired),
                    None => Task::none(),
                }
            }
            Message::GpuSample => {
                let Some(id) = self.main_window else { return Task::none() };
                if !self.main_shown || self.in_tray || self.window_rebuild.is_some() {
                    return Task::none();
                }
                let Some(usage) = gpu_memory::own_usage_mib() else { return Task::none() };
                window::is_minimized(id).map(move |minimized| Message::GpuChecked(usage, minimized != Some(true)))
            }
            Message::GpuChecked(usage, visible) => {
                let verdict = self.gpu_guard.sample(std::time::Instant::now(), usage, self.window_focused, visible);
                self.on_gpu_verdict(verdict)
            }
            Message::RebuildWindow(id, size, position, maximized) => {
                if self.main_window != Some(id) || self.quitting {
                    return Task::none();
                }
                self.window_rebuild = Some((size, position, maximized));
                window::close(id)
            }
            Message::UninviteFriend(id) => {
                self.invited_friends.remove(&id);
                // The host revokes directly; a member asks the host, who checks the invite was theirs. Nobody already inside is dropped.
                if self.role == Role::Joined {
                    self.send(Command::UninviteViaHost(id));
                } else {
                    self.send(Command::Uninvite(id));
                }
                Task::none()
            }
            Message::ClosePopup => {
                if self.popup == Popup::ConnectionMethod {
                    self.connection_draft = None;
                }
                // A join waiting on this answer would otherwise wait for good.
                if matches!(self.popup, Popup::RouteSuggest { .. }) {
                    return self.update(Message::DeclineRouteSuggest);
                }
                // Closing a prompt is declining it: left unanswered, it would wait at the front of
                // the queue and come back in front of the next one.
                #[cfg(feature = "addons")]
                if self.popup == Popup::AddonPrompt
                    && let Some(id) = self.addon_prompts.front().map(|p| p.id)
                {
                    return self.update(Message::AddonPromptAnswer(id, addons::PromptAnswer::No));
                }
                self.copied_flash = None;
                if self.popup == Popup::Detect {
                    self.restore_port_edit();
                }
                self.flush_settings();
                self.popup = Popup::None;
                self.popup_back.clear();
                // If a modal was opened over the reconnect dialog, restore it now, so closing the overlay can't escape the blocking reconnect state.
                self.maybe_show_reconnect_modal();
                Task::none()
            }
            Message::PopupBack => {
                if self.popup == Popup::ConnectionMethod {
                    self.connection_draft = None;
                }
                // A join waiting on this answer would otherwise wait for good.
                if matches!(self.popup, Popup::RouteSuggest { .. }) {
                    return self.update(Message::DeclineRouteSuggest);
                }
                #[cfg(feature = "addons")]
                if self.popup == Popup::AddonPrompt
                    && let Some(id) = self.addon_prompts.front().map(|p| p.id)
                {
                    return self.update(Message::AddonPromptAnswer(id, addons::PromptAnswer::No));
                }
                self.copied_flash = None;
                if self.popup == Popup::Detect {
                    self.restore_port_edit();
                }
                self.flush_settings();
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                Task::none()
            }
            Message::ConfirmPorts => {
                self.copied_flash = None;
                self.port_edit_backup = None;
                self.flush_settings();
                if self.role == Role::Hosting {
                    // Editing a live lobby's ports: commit, then one finalise firewall offer for anything broadcasting (auto-broadcast doesn't prompt per port).
                    self.commit_host_ports();
                    self.popup = Popup::None;
                    self.prompt_broadcast_firewall();
                    self.maybe_show_reconnect_modal();
                } else {
                    // Building a new lobby: ports stay staged; move to the Create step, whose Done creates the lobby and makes the firewall offer.
                    self.open_popup(Popup::Create);
                }
                Task::none()
            }
            Message::DetectSearch(v) => {
                self.detect_search = v;
                Task::none()
            }
            Message::AddDetected { proto, port, host, name, wildcard } => {
                self.push_host_port(proto, host, port, port, name, false);
                if wildcard {
                    self.mark_wildcard(proto, port);
                }
                Task::none()
            }
            Message::RemoveDetected { proto, port } => {
                self.host_ports.retain(|p| !(p.proto == proto && p.port == port));
                self.prune_broadcast_sets();
                self.sync_auto_game();
                Task::none()
            }
            Message::AddProcessPorts { name } => {
                let host = self.new_host.clone();
                let lan = self.lan_ips.clone();
                let ports: Vec<(PortProto, String, u16, bool)> = self
                    .detected
                    .iter()
                    .find(|p| p.name == name)
                    .into_iter()
                    .flat_map(|p| p.ports.iter())
                    .filter(|port| crate::procscan::is_shareable(port))
                    .map(|port| {
                        (port.proto, reachable_host(port.ip, &host, &lan), port.port, port.ip.is_unspecified())
                    })
                    .collect();
                for (proto, host, port, wildcard) in ports {
                    self.push_host_port(proto, host, port, port, name.clone(), false);
                    if wildcard {
                        self.mark_wildcard(proto, port);
                    }
                }
                Task::none()
            }
            Message::RemoveProcessPorts { name } => {
                // Unshare everything under this process's name, plus any forward matching its (proto, port) at a LOCAL address: a 0.0.0.0 port added by hand has no label but is still this process's.
                let keys: Vec<(PortProto, u16)> = self
                    .detected
                    .iter()
                    .find(|p| p.name == name)
                    .into_iter()
                    .flat_map(|p| p.ports.iter())
                    .map(|port| (port.proto, port.port))
                    .collect();
                let is_local = |host: &str| {
                    host == "127.0.0.1" || host == "0.0.0.0" || self.lan_ips.iter().any(|l| l == host)
                };
                self.host_ports.retain(|p| {
                    let by_name = p.label == name;
                    let by_port =
                        is_local(&p.host) && keys.iter().any(|&(pr, po)| p.proto == pr && p.port == po);
                    !(by_name || by_port)
                });
                self.prune_broadcast_sets();
                self.sync_auto_game();
                Task::none()
            }
            Message::NewProtoChanged(p) => {
                self.new_proto = p;
                Task::none()
            }
            Message::ExportLobby => iced::clipboard::write(self.ports_json()),
            Message::NewHostChanged(v) => {
                // Only sets the address for the NEXT port added; already-staged ports keep theirs, so changing this field never silently rewrites live ports.
                self.new_host = v;
                Task::none()
            }
            Message::ResolveNewHost => {
                // On blur, resolve a typed hostname to an IP; skip an empty field or one already an IP, so we don't fight the user mid-type.
                let host = self.new_host.trim().to_string();
                if host.is_empty() || host.parse::<std::net::IpAddr>().is_ok() {
                    Task::none()
                } else {
                    let from = host.clone();
                    Task::perform(resolve_host(host), move |to| Message::NewHostResolved {
                        from: from.clone(),
                        to,
                    })
                }
            }
            Message::NewHostResolved { from, to } => {
                // Apply the resolved IP only if the field still holds exactly what we resolved (the user didn't keep typing).
                if let Some(ip) = to {
                    if self.new_host.trim() == from {
                        self.new_host = ip;
                    }
                }
                Task::none()
            }
            Message::NewPortChanged(v) => {
                // Remap is single-port only, so while it's on, strip range/list separators so a range can't sneak in.
                let v = if self.new_remap {
                    v.chars().filter(|c| c.is_ascii_digit()).take(5).collect()
                } else {
                    v
                };
                // While remap is off, the offered port mirrors the backend port, so toggling remap on starts from what was just typed.
                if !self.new_remap {
                    self.new_offer = v.clone();
                }
                self.new_port = v;
                Task::none()
            }
            Message::NewRemapToggled(on) => {
                self.new_remap = on;
                if on && self.new_offer.trim().is_empty() {
                    self.new_offer = self.new_port.clone();
                }
                Task::none()
            }
            Message::NewOfferChanged(v) => {
                self.new_offer = v.chars().filter(|c| c.is_ascii_digit()).take(5).collect();
                Task::none()
            }
            Message::AddPort => {
                self.add_port();
                Task::none()
            }
            Message::PresetNameChanged(v) => {
                self.preset_name_input = v.chars().take(24).collect();
                Task::none()
            }
            Message::SavePreset => {
                self.save_preset();
                Task::none()
            }
            Message::LoadPreset(name) => {
                self.load_preset(&name);
                Task::none()
            }
            Message::DeletePreset(name) => {
                self.config.presets.retain(|p| p.name != name);
                if self.preset_name_input == name {
                    self.preset_name_input.clear();
                }
                self.config.save();
                self.sync_presets();
                self.rebuild_preset_combo();
                Task::none()
            }
            Message::RemovePortGroup { host, protos, start, end, offer } => {
                let ps = protos.protos();
                self.host_ports.retain(|p| {
                    let in_group =
                        p.host == host && ps.contains(&p.proto) && (start..=end).contains(&p.port);
                    // A remapped chip removes only its own offer; a plain range only the non-remapped ports, so a remap and a plain forward on the same port don't take each other out.
                    let offer_ok = match offer {
                        Some(o) => p.offer == o,
                        None => p.offer == p.port,
                    };
                    !(in_group && offer_ok)
                });
                self.prune_broadcast_sets();
                self.sync_auto_game();
                Task::none()
            }
            Message::PanelResizeStart => {
                self.panel_drag =
                    Some(PanelDrag { baseline_y: None, start_h: self.ports_h.unwrap_or(PORTS_H_DEFAULT) });
                Task::none()
            }
            Message::PanelResizeMove(y) => {
                let window_h = self.window_h;
                let ports_was_unset = self.ports_h.is_none();
                let bottom_offset = self.ports_bottom_offset() + self.sharing_tabs_h();
                if let Some(drag) = self.panel_drag.as_mut() {
                    match drag.baseline_y {
                        // First move sets the baseline, no resize yet. When the panel was content-sized, seed start_h from the window-bottom chrome so the first resize continues from where it actually is.
                        None => {
                            drag.baseline_y = Some(y);
                            if ports_was_unset {
                                // Seed from the real height WITHOUT clamping up to the floor: a natural panel shorter than PORTS_H_MIN clamped to the floor is what made the first grab jump. Only cap the top.
                                drag.start_h = (window_h - y - bottom_offset).min(PORTS_H_MAX);
                            }
                        }
                        // Dragging up (smaller y) makes the ports panel taller.
                        Some(base) => {
                            let h = drag.start_h + (base - y);
                            // The joined ports panel is a card grid, so floor at header + one row; the host sharing strip is a single short row, so it floors lower.
                            let min = if self.role == Role::Joined { 150.0 } else { PORTS_H_MIN };
                            // Well past the floor the panel folds away; back up and it returns.
                            self.sharing_hidden = h < min - 40.0;
                            self.ports_h = Some(h.clamp(min, PORTS_H_MAX));
                        }
                    }
                }
                Task::none()
            }
            Message::PanelResizeEnd => {
                self.panel_drag = None;
                if self.config.ports_h != self.ports_h || self.config.sharing_hidden != self.sharing_hidden {
                    self.config.ports_h = self.ports_h;
                    self.config.sharing_hidden = self.sharing_hidden;
                    self.config.save();
                }
                Task::none()
            }
            Message::MembersResizeStart => {
                // Start from the panel's REAL current width, not a constant. Unset, it renders at FillPortion(2) vs chat's (3), i.e. 2/5 of the row; a constant here made the first move snap the panel (the grab-jump).
                let start_w = self.members_w.unwrap_or_else(|| {
                    ((self.members_row_w() - MEMBERS_DIVIDER_SPAN) * 2.0 / 5.0)
                        .clamp(MEMBERS_W_MIN, self.max_members_with_chat())
                });
                self.members_drag = Some(MembersDrag { baseline_x: None, start_w });
                Task::none()
            }
            Message::MembersResizeMove(x) => {
                let Some(drag) = self.members_drag else { return Task::none() };
                match drag.baseline_x {
                    None => {
                        if let Some(d) = self.members_drag.as_mut() {
                            d.baseline_x = Some(x);
                        }
                    }
                    // Dragging right widens the members panel, squishing chat; past chat's minimum, chat is hidden.
                    Some(base) => {
                        let w = drag.start_w + (x - base);
                        let max_w = self.max_members_with_chat();
                        if w > max_w {
                            self.chat_hidden = true;
                            self.members_w = Some(max_w);
                        } else {
                            self.chat_hidden = false;
                            self.members_w = Some(w.max(MEMBERS_W_MIN));
                        }
                    }
                }
                Task::none()
            }
            Message::MembersResizeEnd => {
                self.members_drag = None;
                if self.config.members_w != self.members_w || self.config.chat_hidden != self.chat_hidden {
                    self.config.members_w = self.members_w;
                    self.config.chat_hidden = self.chat_hidden;
                    self.config.save();
                }
                Task::none()
            }
            Message::WindowResized(w, h) => {
                // Never touch chat_hidden here, so shrinking the window narrows the members panel rather than hiding chat. Height feeds the modal-height clamp so a tall modal scrolls instead of spilling off-screen.
                self.window_w = w;
                self.window_h = h;
                pad_pointer::set_window_size(w, h);
                Task::none()
            }
            Message::HostPasswordChanged(Secret(v)) => {
                let v = porthole_core::protocol::password_text(&v);
                self.host_password_input = v.clone();
                self.save_setting(|c| c.last_password = v)
            }
            Message::ClearLobbyDefaults => {
                // Reset the remembered lobby defaults; does NOT touch ports, the save-mode, presets, or the running lobby.
                self.host_password_input.clear();
                self.host_game_input.clear();
                self.host_game_auto = true;
                self.config.last_password.clear();
                self.config.last_game.clear();
                self.config.visibility = Visibility::Private;
                self.config.max_peers = 8;
                self.config.lobby_description.clear();
                self.config.show_in_browser = false;
                self.config.save();
                Task::none()
            }
            Message::NewHostGameChanged(v) => {
                self.host_game_auto = v.trim().is_empty();
                self.host_game_input = v.clone();
                self.save_setting(|c| c.last_game = v.trim().to_string())
            }
            Message::JoinChanged(v) => {
                self.join_input = extract_share_code(&v);
                self.join_error = None;
                Task::none()
            }
            Message::FriendSearchChanged(v) => {
                self.friend_search = v;
                Task::none()
            }
            Message::JoinPasswordChanged(Secret(v)) => {
                self.join_password_input = porthole_core::protocol::password_text(&v);
                Task::none()
            }
            Message::SubmitJoinPassword => {
                if let Some(target) = self.pending_join.clone() {
                    self.joined_with_code = false;
                    self.begin_peer(target, porthole_core::protocol::password_text(&self.join_password_input));
                }
                Task::none()
            }
            Message::StartHost => {
                self.start_host();
                Task::none()
            }
            Message::StartJoin => {
                self.start_join();
                Task::none()
            }
            Message::Stop => {
                // Leaving: cancel any pending reconnect so it doesn't re-join or reopen the modal before the session finishes ending.
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                self.reconnect_since = None;
                self.send(Command::Stop);
                Task::none()
            }
            Message::OpenMemberActions(id) => {
                if self.member_for_actions(id).is_some() {
                    self.open_popup(Popup::MemberActions(id));
                }
                Task::none()
            }
            Message::AskMemberModeration(id, action) => {
                if self.popup == Popup::MemberActions(id) && self.can_moderate_member(id) {
                    self.open_popup(Popup::MemberModeration(id, action));
                }
                Task::none()
            }
            Message::ConfirmMemberModeration(id, action) => {
                if self.popup != Popup::MemberModeration(id, action) || !self.can_moderate_member(id) {
                    return Task::none();
                }
                match action {
                    MemberModeration::Kick => self.send(Command::Kick(id)),
                    MemberModeration::Ban => {
                        self.banned.insert(id, self.members[&id].name.clone());
                        self.send(Command::Ban(id));
                    }
                }
                self.handle(Message::ClosePopup)
            }
            #[cfg(feature = "addons")]
            Message::ChangeMemberSlider { member, addon, key, value, save } => {
                if self.popup != Popup::MemberActions(member)
                    || self.member_for_actions(member).is_none_or(|m| m.is_you || member == 0)
                {
                    return Task::none();
                }
                if let Some((_, slider)) = self.addons.member_sliders().into_iter()
                    .find(|(name, slider)| *name == addon && slider.key == key)
                {
                    let value = value.clamp(slider.min, slider.max);
                    let old = slider.value(&self.config, &addon, member);
                    if value != old {
                        self.config.set_addon_member_value(&addon, &key, member, (value != slider.default).then_some(value));
                        self.member_settings_dirty = true;
                        self.addons.sync_member_sliders(&self.config);
                    }
                }
                if save {
                    self.flush_member_settings();
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::SaveMemberSettings => {
                self.flush_member_settings();
                Task::none()
            }
            Message::Unban(id) => {
                self.banned.remove(&id);
                self.send(Command::Unban(id));
                if self.banned.is_empty() {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                Task::none()
            }
            Message::OpenSessionApprovals => {
                self.open_popup(Popup::SessionApprovals);
                Task::none()
            }
            Message::ForgetApproval(proto, port) => {
                self.forget_approval(proto, port);
                Task::none()
            }
            Message::ForgetAllApprovals => {
                let all: Vec<(PortProto, u16)> = self.session_approved.keys().copied().collect();
                for (proto, port) in all {
                    self.forget_approval(proto, port);
                }
                Task::none()
            }
            Message::SessionApprovalsToggled(on) => {
                if !on {
                    self.session_approved.clear();
                    self.reapprove.clear();
                }
                self.save_setting(|c| c.remember_session_approvals = on)
            }
            Message::OpenBanned => {
                self.open_popup(Popup::Banned);
                Task::none()
            }
            Message::OpenProfile(id) => {
                let _ = open::that_detached(format!("https://steamcommunity.com/profiles/{id}"));
                Task::none()
            }
            Message::ChatChanged(v) => {
                self.chat_input = v;
                Task::none()
            }
            Message::ChatAction(i, action) => {
                // Read-only: apply selection/cursor/scroll but drop edits, so each message can be selected and copied.
                if !matches!(action, text_editor::Action::Edit(_))
                    && let Some(content) = self.chat_editors.get_mut(i)
                {
                    content.perform(action);
                }
                Task::none()
            }
            Message::SendChat => {
                let text = self.chat_input.trim().to_string();
                if !text.is_empty() {
                    // Route over the tunnel once the host proved it carries chat; otherwise fall back to Steam lobby chat (older host, or before the roster arrives).
                    if self.tunnel_lobby {
                        self.send(Command::SendTunnelChat(text));
                    } else {
                        self.send(Command::SendChat(text));
                    }
                    self.chat_input.clear();
                }
                Task::none()
            }
            Message::Approve(proto, port) => {
                // A blank remap means "same port"; a number remaps the local bind.
                let local = self.offered.get(&(proto, port)).and_then(|r| {
                    let t = r.remap_input.trim();
                    if t.is_empty() { Some(None) } else { t.parse::<u16>().ok().map(Some) }
                });
                match local {
                    Some(local) => {
                        self.copied_flash = None;
                        let bind = self.offered_bind(proto, port);
                        self.send(Command::ApprovePort { proto, port, local, bind });
                        if let Some(row) = self.offered.get_mut(&(proto, port)) {
                            row.state = PortState::Approved;
                        }
                    }
                    None => self.set_error(i18n::tr("err_valid_port_or_blank").into()),
                }
                Task::none()
            }
            Message::ApproveAll => {
                self.copied_flash = None;
                let pending: Vec<(PortProto, u16)> = self
                    .offered
                    .values()
                    .filter(|r| r.state == PortState::Pending)
                    .map(|r| (r.proto, r.port))
                    .collect();
                for (proto, port) in pending {
                    let bind = self.offered_bind(proto, port);
                    self.send(Command::ApprovePort { proto, port, local: None, bind });
                    if let Some(row) = self.offered.get_mut(&(proto, port)) {
                        row.state = PortState::Approved;
                    }
                }
                Task::none()
            }
            Message::RevokeAll => {
                self.copied_flash = None;
                // Mirror of Approve all, and also resets a Failed port to Pending so Revoke all clears a stuck bind-error card. RevokePort on a never-bound Failed port is a harmless no-op in the core.
                let active: Vec<(PortProto, u16)> = self
                    .offered
                    .values()
                    .filter(|r| matches!(r.state, PortState::Approved | PortState::Ready | PortState::Failed))
                    .map(|r| (r.proto, r.port))
                    .collect();
                for (proto, port) in active {
                    self.send(Command::RevokePort { proto, port });
                    self.reapprove.remove(&(proto, port));
                    self.session_approved.remove(&(proto, port));
                    if let Some(row) = self.offered.get_mut(&(proto, port)) {
                        row.state = PortState::Pending;
                        row.local = None;
                        row.reason.clear();
                    }
                }
                Task::none()
            }
            Message::ApproveGroup { proto, start, end } => {
                self.copied_flash = None;
                let pending: Vec<u16> = (start..=end)
                    .filter(|&port| {
                        self.offered.get(&(proto, port)).is_some_and(|r| r.state == PortState::Pending)
                    })
                    .collect();
                for port in pending {
                    let bind = self.offered_bind(proto, port);
                    self.send(Command::ApprovePort { proto, port, local: None, bind });
                    if let Some(row) = self.offered.get_mut(&(proto, port)) {
                        row.state = PortState::Approved;
                    }
                }
                Task::none()
            }
            Message::BroadcastGroup { proto, start, end } => {
                let ports: Vec<u16> = (start..=end)
                    .filter(|&po| self.offered.contains_key(&(proto, po)))
                    .collect();
                let all_on = !ports.is_empty()
                    && ports.iter().all(|&po| {
                        self.offered.get(&(proto, po)).is_some_and(|r| r.broadcast)
                    });
                let target = !all_on;
                for po in ports {
                    let cur = self.offered.get(&(proto, po)).map(|r| r.broadcast).unwrap_or(false);
                    if cur != target {
                        self.set_broadcast(proto, po, target);
                    }
                }
                if target {
                    self.prompt_discovery_firewall();
                }
                Task::none()
            }
            Message::ToggleExpandGroup { proto, start } => {
                if !self.expanded_ports.remove(&(proto, start)) {
                    self.expanded_ports.insert((proto, start));
                }
                Task::none()
            }
            Message::ToggleProcessCollapse(label) => {
                if !self.expanded_processes.remove(&label) {
                    self.expanded_processes.insert(label);
                }
                Task::none()
            }
            Message::ApproveProcess(label) => {
                self.copied_flash = None;
                for (proto, port) in self.offered_ephemeral_ports(&label) {
                    let pending = self
                        .offered
                        .get(&(proto, port))
                        .is_some_and(|r| r.state == PortState::Pending);
                    if !pending {
                        continue;
                    }
                    let bind = self.offered_bind(proto, port);
                    self.send(Command::ApprovePort { proto, port, local: None, bind });
                    if let Some(row) = self.offered.get_mut(&(proto, port)) {
                        row.state = PortState::Approved;
                    }
                }
                Task::none()
            }
            Message::BroadcastProcessToggle(label) => {
                let ports = self.offered_ephemeral_ports(&label);
                let all_on = !ports.is_empty()
                    && ports.iter().all(|&(pr, po)| {
                        self.offered.get(&(pr, po)).is_some_and(|r| r.broadcast)
                    });
                let target = !all_on;
                for (proto, port) in ports {
                    let cur = self.offered.get(&(proto, port)).map(|r| r.broadcast).unwrap_or(false);
                    if cur != target {
                        self.set_broadcast(proto, port, target);
                    }
                }
                if target {
                    self.prompt_discovery_firewall();
                }
                Task::none()
            }
            Message::BroadcastHostProcessToggle(label) => {
                let ports: Vec<(PortProto, u16)> = self
                    .host_ephemeral_ports(&label)
                    .into_iter()
                    .filter(|k| self.host_wildcard.contains(k))
                    .collect();
                let all_on = !ports.is_empty() && ports.iter().all(|k| self.host_broadcast.contains(k));
                self.set_host_broadcast_ports(&ports, !all_on);
                Task::none()
            }
            Message::Revoke(proto, port) => {
                self.copied_flash = None;
                self.send(Command::RevokePort { proto, port });
                self.reapprove.remove(&(proto, port));
                self.session_approved.remove(&(proto, port));
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Pending;
                    row.local = None;
                    row.reason.clear();
                }
                Task::none()
            }
            Message::ToggleBroadcast(proto, port) => {
                let on = !self.offered.get(&(proto, port)).map(|r| r.broadcast).unwrap_or(false);
                self.set_broadcast(proto, port, on);
                if on {
                    self.prompt_discovery_firewall();
                }
                Task::none()
            }
            Message::BroadcastAll => {
                // Toggle the LAN bind for every broadcastable port at once (on if any is off, else off). Only ports the header counts: a temporary port with a hidden toggle (firewall managed) is left alone.
                let hide_eph = self.fw_skip_ephemeral();
                let ports: Vec<(PortProto, u16, bool)> = self
                    .offered
                    .values()
                    .filter(|p| {
                        matches!(p.state, PortState::Pending | PortState::Approved | PortState::Ready)
                            && !(hide_eph && crate::procscan::is_ephemeral(p.port, p.proto))
                    })
                    .map(|p| (p.proto, p.port, p.broadcast))
                    .collect();
                let target = !(!ports.is_empty() && ports.iter().all(|(_, _, on)| *on));
                for (proto, port, on) in ports {
                    if on != target {
                        self.set_broadcast(proto, port, target);
                    }
                }
                if target {
                    self.prompt_discovery_firewall();
                }
                Task::none()
            }
            Message::FwDiscoveryConfirm => {
                self.open_discovery_firewall();
                Task::none()
            }
            Message::FwDiscoverySkip => {
                self.fw_discovery_ports.clear();
                self.fw_app_declined = true;
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                Task::none()
            }
            Message::ToggleHostBroadcast(start, end) => {
                self.toggle_host_broadcast(start, end);
                Task::none()
            }
            Message::HostBroadcastAll => {
                self.toggle_all_broadcast();
                Task::none()
            }
            Message::FwReapply => {
                // Re-push the saved rules (one elevation), using the backend that owns them; clears the stale flag on success.
                let Some(backend) = self.firewall.backend.or(self.fw_backend) else {
                    return Task::none();
                };
                let rules = self.firewall.rules.clone();
                let result = self.reconcile_firewall_by_via(backend, &rules);
                match result {
                    Ok(()) => {
                        self.firewall.applied_boot_id = crate::firewall::current_boot_id();
                        crate::firewall::save_state(&self.firewall);
                        self.fw_stale = false;
                        self.fw_error = None;
                    }
                    Err(e) => self.fw_failed(e, Message::FwReapply),
                }
                Task::none()
            }
            Message::PortRemapChanged(proto, port, v) => {
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.remap_input = v.chars().filter(char::is_ascii_digit).take(5).collect();
                }
                Task::none()
            }
            Message::PortRemapBindChanged(proto, port, v) => {
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    // Empty string = the session default; a chosen option is a concrete IP.
                    row.remap_bind =
                        if v == i18n::tr("remap_bind_default") { String::new() } else { v };
                }
                Task::none()
            }
            Message::RetryPort(proto, port) => {
                self.retry_bind(proto, port);
                Task::none()
            }
            Message::OpenRemap(proto, port) => {
                self.remap_target = Some((proto, port));
                // Prefill with the current local port, so opening remap just to change the interface keeps it; an explicitly cleared field still means "any free port" (see retry_bind).
                if let Some(row) = self.offered.get_mut(&(proto, port))
                    && row.remap_input.is_empty()
                {
                    let current = row
                        .local
                        .as_deref()
                        .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
                        .map(|a| a.port())
                        .filter(|p| *p != 0)
                        .unwrap_or(port);
                    row.remap_input = current.to_string();
                }
                self.remap_bind_opts = std::iter::once(i18n::tr("remap_bind_default").to_string())
                    .chain(bind_address_options())
                    .collect();
                self.open_popup(Popup::Remap);
                Task::none()
            }
            Message::ConfirmRemap => {
                self.popup = Popup::None;
                if let Some((proto, port)) = self.remap_target.take() {
                    // A pending port isn't bound yet: keep the chosen local port so Approve binds it; a live port rebinds right away.
                    let pending = self
                        .offered
                        .get(&(proto, port))
                        .is_some_and(|r| r.state == PortState::Pending);
                    if !pending {
                        self.retry_bind(proto, port);
                    }
                }
                Task::none()
            }
            Message::CopyCode => match self.current_share_code() {
                Some(code) => {
                    self.copied_flash = Some("code".into());
                    self.highlight_copy = false;
                    iced::clipboard::write(code)
                }
                None => Task::none(),
            },
            Message::ToggleTempShareCode(v) => {
                self.temp_share_code = v;
                // Generate the per-session token on; clear it (revoking handed-out codes) off. Push the change to the running host.
                self.access_token = v.then(|| self.fresh_token());
                let token = self.access_token.clone().unwrap_or_default();
                self.send(Command::SetHostAccessToken(token));
                self.save_setting(|c| c.temp_share_code = v)
            }
            Message::RefreshTempCode => {
                // A new token invalidates every code handed out under the old one.
                self.access_token = Some(self.fresh_token());
                let token = self.access_token.clone().unwrap_or_default();
                self.send(Command::SetHostAccessToken(token));
                Task::none()
            }
            Message::CopyLocal(target) => {
                self.copied_flash = Some(target.clone());
                iced::clipboard::write(target)
            }
            Message::ShowAddresses(local) => {
                // Refresh interfaces so a network that came up (Wi-Fi, VPN) is listed, then open the all-addresses modal.
                self.lan_ips = lan_interface_ips();
                self.addresses_target = Some(local);
                self.open_popup(Popup::Addresses);
                Task::none()
            }
            Message::OpenHelp => {
                self.open_popup(Popup::Help);
                Task::none()
            }
            Message::OpenSupporterStore => {
                // The first page with something to look at: one not opened yet, or not owned.
                let page = theme::Source::ALL
                    .into_iter()
                    .find(|s| self.dlc_unseen(*s) || !self.owns(*s))
                    .unwrap_or(theme::Source::Supporter);
                self.show_dlc(page)
            }
            Message::OpenDlc(source) => self.show_dlc(source),
            Message::OpenSupporterSteam => {
                if let Some(dlc) = theme::dlc_pack(self.dlc_page).app_id {
                    let _ = open::that_detached(format!("steam://store/{dlc}"));
                }
                self.popup = Popup::None;
                Task::none()
            }
            Message::OpenSupporterBrowser => {
                if let Some(dlc) = theme::dlc_pack(self.dlc_page).app_id {
                    let _ = open::that_detached(format!("https://store.steampowered.com/app/{dlc}/"));
                }
                self.popup = Popup::None;
                Task::none()
            }
            Message::RecheckSupporter => {
                self.recheck_supporter();
                Task::none()
            }
            Message::OpenDiscord => {
                self.copied_flash = None;
                self.open_popup(Popup::Discord);
                Task::none()
            }
            Message::OpenDiscordBrowser => {
                let _ = open::that_detached(DISCORD_INVITE_URL);
                self.popup = Popup::None;
                Task::none()
            }
            Message::OpenIssueReport => {
                self.open_report_modal();
                Task::none()
            }
            Message::OpenCredits => {
                self.flush_settings();
                self.open_popup(Popup::Credits);
                Task::none()
            }
            Message::OpenLobbyConfig => {
                self.lobby_cfg_game = self.host_game_input.clone();
                self.lobby_cfg_password = self.host_password_input.clone();
                self.lobby_cfg_max_players = self.config.max_peers.to_string();
                self.lobby_cfg_visibility = self.lobby_visibility.unwrap_or(self.config.visibility);
                self.open_popup(Popup::LobbyConfig);
                Task::none()
            }
            Message::OpenLobbyAddons => {
                #[cfg(feature = "addons")]
                self.open_popup(Popup::Addons);
                Task::none()
            }
            Message::OpenFirewall if cfg!(windows) => Task::none(),
            Message::OpenFirewall => {
                self.firewall = crate::firewall::load_state();
                self.fw_backend = self.firewall.backend.or(self.fw_detected);
                self.fw_subnet = crate::firewall::lan_subnet();
                // Seed with EVERY local interface subnet (LAN, VPN, docker, second NIC), comma-joined, so discovery is accepted on any interface; keep the user's text if changed.
                if self.fw_subnet_input.trim().is_empty() {
                    self.fw_subnet_input = crate::firewall::lan_subnets().join(",");
                }
                self.fw_error = None;
                // Can't read the live firewall without root, but a reboot since we applied means a non-persistent backend likely dropped our rules - flag to re-apply.
                self.fw_stale = crate::firewall::rules_maybe_stale(&self.firewall);
                self.open_popup(Popup::Firewall);
                // The checks run subprocesses (up to a few hundred ms), so off the UI thread: the
                // modal opens at once with the last results and updates when these land.
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(|| FwChecks {
                            available: crate::firewall::available(),
                            detected: crate::firewall::detect(),
                            filtering: crate::firewall::probe_filtering(),
                            app_allowed: crate::firewall::app_allowed(),
                            elevation: crate::firewall::elevation_available(),
                        })
                        .await
                        .ok()
                    },
                    Message::FwChecked,
                )
            }
            Message::FwChecked(checks) => {
                if let (Some(c), Popup::Firewall) = (checks, &self.popup) {
                    self.fw_available = c.available;
                    self.fw_detected = c.detected;
                    self.fw_filtering = c.filtering;
                    self.fw_app_allowed = c.app_allowed;
                    self.fw_elevation = c.elevation;
                    // Once rules exist, the backend that created them manages them; otherwise the detected one.
                    self.fw_backend = self.firewall.backend.or(self.fw_detected);
                }
                Task::none()
            }
            Message::FwAllowApp => {
                // macOS: add Porthole to the Application Firewall allow-list (one admin prompt), then re-probe; on success broadcast is unblocked (probe_filtering flips to Some(false)).
                match crate::firewall::allow_app() {
                    Ok(()) => {
                        // Close REGARDLESS once authorized: the firewall may not re-evaluate an already-running process, so a still-blocked re-probe otherwise asked to authenticate twice. Re-probe only refreshes status.
                        self.fw_error = None;
                        self.popup = Popup::None;
                        self.fw_filtering = crate::firewall::probe_filtering();
                        self.broadcast_capable = matches!(self.fw_filtering, Some(false));
                    }
                    Err(e) if e == "cancelled" => {}
                    Err(e) => self.fw_failed(e, Message::FwAllowApp),
                }
                Task::none()
            }
            Message::FwDisallowApp => {
                match crate::firewall::disallow_app() {
                    Ok(()) => {
                        self.fw_error = None;
                        self.popup = Popup::None;
                        self.fw_app_allowed = crate::firewall::app_allowed();
                        self.fw_filtering = crate::firewall::probe_filtering();
                        self.broadcast_capable = matches!(self.fw_filtering, Some(false));
                    }
                    Err(e) if e == "cancelled" => {}
                    Err(e) => self.fw_failed(e, Message::FwDisallowApp),
                }
                Task::none()
            }
            Message::FwPoll => {
                // Re-check allow-list membership off the UI thread (a subprocess) so the modal never hitches; result comes back as FwAllowedResolved. No prompt, read-only.
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(crate::firewall::app_allowed).await.unwrap_or(None)
                    },
                    Message::FwAllowedResolved,
                )
            }
            Message::FwAllowedResolved(listed) => {
                // Ignore a late result once the modal has closed, so it cannot reopen or flip state.
                if self.popup == Popup::Firewall {
                    self.fw_app_allowed = listed;
                }
                Task::none()
            }
            Message::FwProtoChanged(p) => {
                self.fw_proto = p;
                Task::none()
            }
            Message::FwPortChanged(v) => {
                self.fw_port_input = v;
                Task::none()
            }
            Message::FwLanOnlyToggled(v) => {
                self.fw_lan_only = v;
                Task::none()
            }
            Message::FwAllPortsToggled(v) => {
                self.fw_all_ports = v;
                Task::none()
            }
            Message::FwScriptBackendChanged(b) => {
                self.firewall.script_backend = b;
                crate::firewall::save_state(&self.firewall);
                Task::none()
            }
            Message::FwSubnetChanged(v) => {
                self.fw_subnet_input = v;
                Task::none()
            }
            Message::FwAddRule => {
                let Some(backend) = self.fw_backend else {
                    self.fw_error = Some(i18n::tr("fw_no_backend").into());
                    return Task::none();
                };
                let all_ports = self.fw_all_ports;
                // The whole-range rule ignores the port field; otherwise a valid u16 is required.
                let port = if all_ports {
                    0
                } else {
                    match self.fw_port_input.trim().parse::<u16>() {
                        Ok(p) if p > 0 => p,
                        _ => {
                            self.fw_error = Some(i18n::tr("fw_bad_port").into());
                            return Task::none();
                        }
                    }
                };
                let subnet = if self.fw_lan_only {
                    let s = self.fw_subnet_input.trim();
                    // Accept a comma-separated list of subnets (one allow per interface), so "restrict to a source range" can still span every LAN.
                    if !crate::firewall::valid_sources(s) {
                        self.fw_error = Some(i18n::tr("fw_bad_subnet").into());
                        return Task::none();
                    }
                    Some(s.to_string())
                } else {
                    None
                };
                let rule = crate::firewall::Rule {
                    proto: fw_proto(self.fw_proto),
                    port,
                    subnet,
                    all_ports,
                    via: crate::firewall::resolve_backend(self.firewall.script_backend),
                };
                // Reject an OVERLAPPING rule, not just an identical one: Both/P overlaps Tcp/P and Udp/P, so both would stack a duplicate low-level rule. Whole-range matches by protocol; single-port by protocol + port.
                let dupe = self.firewall.rules.iter().any(|r| {
                    r.proto.overlaps(rule.proto)
                        && r.all_ports == rule.all_ports
                        && (rule.all_ports || r.port == rule.port)
                });
                if dupe {
                    self.fw_error = Some(i18n::tr("fw_dupe").into());
                    return Task::none();
                }
                // pkexec blocks here until the user answers. Reconcile only this rule's firewall, so a
                // mixed-backend setup touches just the one being changed.
                let mut group: Vec<crate::firewall::Rule> =
                    self.firewall.rules.iter().filter(|r| r.via == rule.via).cloned().collect();
                group.push(rule.clone());
                let result = crate::firewall::reconcile(backend, &group, rule.via);
                match result {
                    Ok(()) => {
                        self.firewall.rules.push(rule);
                        self.firewall.backend = Some(backend);
                        self.firewall.applied_boot_id = crate::firewall::current_boot_id();
                        crate::firewall::save_state(&self.firewall);
                        self.fw_port_input.clear();
                        self.fw_error = None;
                    }
                    Err(e) => self.fw_failed(e, Message::FwAddRule),
                }
                Task::none()
            }
            Message::FwRemoveRule(idx) => {
                // Remove with the backend that CREATED the rules, never the current UI pick: a rule added via nftables must be removed via nftables.
                let Some(backend) = self.firewall.backend.or(self.fw_backend) else {
                    return Task::none();
                };
                if let Some(rule) = self.firewall.rules.get(idx).cloned() {
                    // Rebuild only the removed rule's firewall from its remaining rules (empty clears that backend), so removing one leaves the others.
                    let remaining: Vec<crate::firewall::Rule> = self
                        .firewall
                        .rules
                        .iter()
                        .enumerate()
                        .filter(|(i, r)| *i != idx && r.via == rule.via)
                        .map(|(_, r)| r.clone())
                        .collect();
                    let result = crate::firewall::reconcile(backend, &remaining, rule.via);
                    match result {
                        Ok(()) => {
                            self.firewall.rules.remove(idx);
                            // Emptied: unlock the backend picker so a fresh choice can be made.
                            if self.firewall.rules.is_empty() {
                                self.firewall.backend = None;
                                self.fw_backend = self.fw_detected;
                            }
                            self.firewall.applied_boot_id = crate::firewall::current_boot_id();
                            crate::firewall::save_state(&self.firewall);
                            self.fw_error = None;
                        }
                        Err(e) => self.fw_failed(e, Message::FwRemoveRule(idx)),
                    }
                }
                Task::none()
            }
            Message::FwRemoveAll => {
                let Some(backend) = self.firewall.backend.or(self.fw_backend) else {
                    return Task::none();
                };
                // Clear EACH backend the rules live on, so a mixed-backend setup leaves none orphaned and still open.
                match self.reconcile_firewall_by_via(backend, &[]) {
                    Ok(()) => {
                        self.firewall.rules.clear();
                        self.fw_error = None;
                    }
                    Err(e) => self.fw_failed(e, Message::FwRemoveAll),
                }
                if self.firewall.rules.is_empty() {
                    self.firewall.backend = None;
                    self.fw_backend = self.fw_detected;
                }
                self.firewall.applied_boot_id = crate::firewall::current_boot_id();
                crate::firewall::save_state(&self.firewall);
                Task::none()
            }
            Message::LobbyCfgGameChanged(v) => {
                self.lobby_cfg_game = v;
                Task::none()
            }
            Message::LobbyCfgMaxPlayersChanged(v) => {
                if v.len() <= 5 && v.chars().all(|c| c.is_ascii_digit()) {
                    self.lobby_cfg_max_players = v;
                }
                Task::none()
            }
            Message::LobbyCfgPasswordChanged(Secret(v)) => {
                self.lobby_cfg_password = porthole_core::protocol::password_text(&v);
                Task::none()
            }
            Message::LobbyCfgVisibilityChanged(v) => {
                self.lobby_cfg_visibility = v;
                Task::none()
            }
            Message::SaveLobbyConfig => {
                // An untouched name may be the detected one: it keeps following the ports.
                if self.lobby_cfg_game != self.host_game_input {
                    self.host_game_input = self.lobby_cfg_game.clone();
                    self.host_game_auto = self.host_game_input.trim().is_empty();
                }
                self.host_password_input = porthole_core::protocol::password_text(&self.lobby_cfg_password);
                self.send(Command::SetGame(self.effective_game()));
                self.send(Command::SetHostPassword(self.host_password_input.clone()));
                // Players already in stay above a lowered limit; only new joins are refused.
                if let Some(limit) = player_limit(&self.lobby_cfg_max_players)
                    && limit != self.config.max_peers
                {
                    self.config.max_peers = limit;
                    self.send(Command::SetMaxPlayers(limit));
                }
                // Live visibility change (Steam SetLobbyType, no recreation), only if it moved.
                if self.lobby_visibility != Some(self.lobby_cfg_visibility) {
                    self.lobby_visibility = Some(self.lobby_cfg_visibility);
                    self.send(Command::SetVisibility(self.lobby_cfg_visibility));
                    // An invite-only lobby has no temporary code; one that opens up gets a new one.
                    if self.anonymous {
                        self.access_token = (self.temp_share_code && self.lobby_cfg_visibility != Visibility::Private && !self.host_password_input.trim().is_empty())
                            .then(|| self.fresh_token());
                        self.send(Command::SetHostAccessToken(self.access_token.clone().unwrap_or_default()));
                    }
                }
                // Runtime lobby edits become the new last-used defaults, so the Create screen catches up next time.
                self.config.last_password = self.host_password_input.clone();
                self.config.last_game = if self.host_game_auto { String::new() } else { self.host_game_input.trim().to_string() };
                self.config.visibility = self.lobby_cfg_visibility;
                self.config.save();
                // Refresh the browser listing so has_password (lock icon) and description stay current after a password/visibility change.
                self.push_browser_listing();
                self.popup = Popup::None;
                Task::none()
            }
            Message::CopyLog => {
                self.copied_flash = Some("log".into());
                let shown =
                    if self.log_show_prev { &self.log_view_prev } else { &self.log_view };
                iced::clipboard::write(shown.clone())
            }
            Message::LogsShowPrevToggled(on) => {
                self.log_show_prev = on;
                Task::none()
            }
            Message::SendIssueReport => {
                if self.issue_sending {
                    return Task::none();
                }
                // Only what is ticked goes with the user's text, through the same anonymized reporter the crash log uses.
                let message = self.issue_note.text();
                crate::logbook::flush_repeats();
                let log = if self.issue_include_logs {
                    if self.log_show_prev { crate::logbook::prev_path() } else { crate::logbook::path() }
                } else {
                    None
                };
                let steam_logs = self.issue_steam_offer && self.issue_include_steam_logs;
                // On top of the log, in the same file. The previous run's log gets that run's own.
                let snapshot = if self.log_show_prev { crate::logbook::prev_state() } else { Some(self.issue_snapshot.clone()) }.filter(|_| log.is_some());
                self.issue_sending = true;
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let extra = if steam_logs { porthole_report::steamlogs::collect() } else { None };
                            porthole_report::send_issue(message.trim(), log.as_deref(), extra, snapshot).is_ok()
                        })
                        .await
                        .unwrap_or(false)
                    },
                    Message::IssueReportSent,
                )
            }
            Message::IssueIncludeLogsToggled(on) => {
                self.issue_include_logs = on;
                Task::none()
            }
            Message::IssueIncludeSteamLogsToggled(on) => {
                self.issue_include_steam_logs = on;
                Task::none()
            }
            Message::OpenIssueOnGithub => {
                let desc = self.issue_note.text();
                let _ = open::that_detached(self.issue_report_url(desc.trim()));
                Task::none()
            }
            Message::IssueNoteAction(action) => {
                self.issue_note.perform(action);
                Task::none()
            }
            Message::IssueReportSent(ok) => {
                self.issue_sending = false;
                if ok {
                    self.issue_note = text_editor::Content::new();
                    self.popup = Popup::None;
                    self.push_notice(NoticeLevel::Info, "issue", i18n::tr("issue_sent").to_string());
                } else {
                    self.push_notice(
                        NoticeLevel::Error,
                        "issue",
                        i18n::tr("issue_send_failed").to_string(),
                    );
                }
                Task::none()
            }
            Message::HelpTab(tab) => {
                self.help_tab = tab;
                Task::none()
            }
            Message::OpenHelpTab(tab) => {
                self.help_tab = tab;
                self.open_popup(Popup::Help);
                Task::none()
            }
            Message::OpenVlanOffer => {
                self.open_popup(Popup::VlanOffer);
                Task::none()
            }
            Message::HomeHost => {
                self.highlight_copy = true;
                self.copied_flash = None;
                self.detect_search.clear();
                self.open_popup(Popup::Create);
                detect_scan_task()
            }
            Message::Detected(list) => {
                #[cfg(feature = "addons")]
                self.addons.set_listening(
                    list.iter()
                        .flat_map(|p| p.ports.iter().map(move |port| (p.name.clone(), proto_str(port.proto).to_string(), port.port)))
                        .collect(),
                );
                // Only touch the model when the port set actually changed, so an unchanged scan triggers no repaint.
                let fresh = self.detected != list;
                let mut changed = false;
                if fresh {
                    self.detected = list;
                    changed = self.add_tracked_ports();
                    // A game that just started may now be 0.0.0.0/on the LAN, so a hand-added port can become broadcastable - re-check the staged set.
                    self.refresh_broadcastable();
                }
                // Every scan counts toward the debounce, changed or not; teardown waits for Select ports
                // to close, or it would pull ports out from under the user's edit.
                if self.popup != Popup::Detect {
                    changed |= self.drop_released_tracked_ports();
                }
                // While hosting with the modal closed, tracked-port changes reach peers live: offer new ports, withdraw released ones.
                if changed && self.hosting_live() && self.popup != Popup::Detect {
                    self.commit_host_ports();
                    self.prompt_broadcast_firewall();
                }
                Task::none()
            }
            Message::HistoryTick => {
                // Not while a question is open (a password, going through a member): the wait is the player's then.
                let asking = self.popup != Popup::None || self.relay_wait_until.is_some();
                if self.role == Role::Joined && self.status == Status::Starting && !asking && self.join_answer_by.is_some_and(|by| std::time::Instant::now() >= by) {
                    crate::logbook::line("automatic: the host did not answer the join in time");
                    self.join_answer_by = None;
                    // As for a host that cannot be reached: the next member is tried, or the join ends.
                    self.on_state(StateEvent::Denied { reason: DeniedReason::Unreachable });
                    return Task::none();
                }
                if self.redial.as_ref().is_some_and(RedialProgress::faded) {
                    if self.redial.take().is_some_and(|p| p.left_settings_unapplied()) {
                        self.mark_redial();
                    }
                }
                if self.route_move.is_some_and(|m| m.shown_out()) {
                    self.route_move = None;
                }
                if self.route_checked.is_none_or(|t| t.elapsed() >= ROUTE_CHECK_EVERY) {
                    self.route_checked = Some(std::time::Instant::now());
                    self.suggest_route();
                }
                self.record_history();
                self.forward_avatars();
                Task::none()
            }
            Message::CopiedTick => {
                const SHOWN: std::time::Duration = std::time::Duration::from_secs(2);
                match (&self.copied_flash, &self.copied_since) {
                    (Some(now), Some((seen, at))) if now == seen => {
                        if at.elapsed() >= SHOWN {
                            self.copied_flash = None;
                            self.copied_since = None;
                        }
                    }
                    (Some(now), _) => self.copied_since = Some((now.clone(), std::time::Instant::now())),
                    (None, _) => self.copied_since = None,
                }
                Task::none()
            }
            Message::BackgroundTick => {
                if self.effects_active() {
                    self.motion_frame = (self.motion_frame + 1) % 3600;
                }
                Task::none()
            }
            Message::AttentionTick => {
                self.attention_phase = (self.attention_phase + ATTENTION_STEP).fract();
                Task::none()
            }
            Message::AttentionWrap => {
                self.attention_phase = 0.0;
                Task::none()
            }
            Message::GlowTick => {
                if self.effects_active() { self.glow_phase = (self.glow_phase + 0.03).fract(); }
                Task::none()
            }
            Message::PulseTick => {
                // Advance the pulse; wraps at 1.0. ~0.09 per 90ms tick ~= a 1s cycle.
                self.pulse_phase = (self.pulse_phase + 0.09).fract();
                Task::none()
            }
            Message::DetectTick => detect_scan_task(),
            Message::ReconnectTick => {
                // Surface the modal once the outage passes the threshold, even while a re-join is in flight (the tick keeps running on Status::Reconnecting).
                self.maybe_show_reconnect_modal();
                // Backoff elapsed: re-issue the join. begin_peer keeps pending_join and the password, and the reconnect_attempt budget survives its reset_session.
                let now = std::time::Instant::now();
                if self.reconnect_at.is_none()
                    && self.reconnect_attempt > 0
                    && self.reconnect_deadline.is_some_and(|d| now >= d)
                {
                    crate::logbook::line(&format!("reconnect attempt {} got no answer; trying again", self.reconnect_attempt));
                    self.reconnect_deadline = None;
                    self.reconnect_or_end(true, "err_host_closed");
                }
                if self.reconnect_at.is_some_and(|at| now >= at) {
                    self.reconnect_at = None;
                    self.reconnect_deadline = Some(now + RECONNECT_ATTEMPT_LIMIT);
                    // Each attempt is a join of its own: a member that carried us before may again.
                    self.relay_tried.clear();
                    self.route_proven.clear();
                    self.route_asking = None;
                    self.route_asked.clear();
                    match self.pending_join.clone() {
                        Some(target) => {
                            // Reconnect by the host's Steam ID (read before begin_peer clears the roster): if the host recreated its lobby after a network switch, a direct connect resolves their current lobby, so the reconnect self-heals. Falls back to the original target if unknown.
                            let target = match self.host_steam_id() {
                                Some(host) => SteamMode::DirectConnect { steam_id: host },
                                None => target,
                            };
                            // Carry the chat history across the reconnect so it reads as the same session, even though the tunnel is re-established.
                            let chat = std::mem::take(&mut self.chat);
                            self.begin_peer_inner(target, self.join_password.clone(), true);
                            self.chat_editors = chat
                                .iter()
                                .map(|l| text_editor::Content::with_text(&l.text))
                                .collect();
                            self.chat = chat;
                        }
                        // No target to reconnect to (shouldn't happen for a peer): end cleanly rather than sit stuck on "Reconnecting".
                        None => {
                            self.reconnect_attempt = 0;
                            self.send(Command::Stop);
                            self.on_session_ended();
                        }
                    }
                }
                Task::none()
            }
            Message::ReconnectNow => {
                let now = std::time::Instant::now();
                // Steam rate-limits lobby joins, so ignore a press while the cooldown runs (the button is disabled then anyway; this guards a stray event).
                if self.retry_cooldown_until.is_some_and(|t| now < t) {
                    return Task::none();
                }
                // Skip the remaining backoff: the next tick (<=300ms) re-issues the join. Start the cooldown so the button disables and counts down.
                if self.reconnect_attempt > 0 {
                    self.reconnect_at = Some(now);
                    self.retry_cooldown_until = Some(now + RETRY_COOLDOWN);
                }
                Task::none()
            }
            Message::ReconnectCancel => {
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                if self.popup == Popup::Reconnecting {
                    self.popup = Popup::None;
                }
                self.send(Command::Stop);
                self.on_session_ended();
                Task::none()
            }
            Message::AddonTick => {
                self.update_addon_context();
                self.addons.tick();
                self.addons.pump();
                #[cfg(feature = "addons")]
                {
                    self.addons.retire_faulted();
                    self.addons.sync_member_sliders(&self.config);
                }
                let actions = self.apply_addon_actions();
                #[cfg(feature = "addons")]
                {
                    self.listening_ticks = self.listening_ticks.wrapping_add(1);
                    let wanted = matches!(self.popup, Popup::AddonSettings) || (self.addons.wants_listening() && self.role != Role::Idle);
                    if wanted && self.listening_ticks % 6 == 0 {
                        return Task::batch([actions, detect_scan_task()]);
                    }
                }
                actions
            }
            Message::AddonToggle { addon, slot, on } => {
                self.update_addon_context();
                self.addons.set_toggle(addon, slot, on);
                self.apply_addon_actions()
            }
            Message::AddonAction { addon, section, node, value } => {
                self.update_addon_context();
                self.addons.ui_action(addon, section, &node, value);
                self.apply_addon_actions()
            }
            Message::AddonLobbySetting { addon, id, on } => {
                if self.lobby_switch_cooling(addon, id) {
                    return Task::none();
                }
                if self.role == Role::Hosting {
                    self.lobby_switch_flipped.insert((addon, id), std::time::Instant::now());
                }
                self.update_addon_context();
                if let Some((name, key, value)) = self.addons.set_lobby_setting(addon, id, on) {
                    self.config.addon_settings.entry(name).or_default().insert(key, value);
                    self.config.save();
                }
                self.publish_addon_lines();
                self.apply_addon_actions()
            }
            Message::AddonMemberAction { addon, member } => {
                self.update_addon_context();
                self.addons.member_action(addon, member);
                self.apply_addon_actions()
            }
            Message::SharingTab(id) => {
                self.sharing_tab = id;
                Task::none()
            }
            Message::OpenLink(url) => {
                if url.starts_with("https://") || url.starts_with("http://") {
                    let _ = open::that_detached(url);
                }
                Task::none()
            }
            Message::WindowFocus(focused) => {
                gamepad::WINDOW_FOCUSED.store(focused, std::sync::atomic::Ordering::Relaxed);
                steam_focus::window_focus(focused, self.config.effective_app_id());
                if !focused {
                    pad_pointer::release();
                }
                self.window_focused = focused;
                // A toast that expired in-game would be missed: the full display time starts on return.
                if focused {
                    let now = std::time::Instant::now();
                    if let Some((_, since)) = &mut self.toast {
                        *since = now;
                    }
                    if self.error_at.is_some() {
                        self.error_at = Some(now);
                    }
                }
                if focused && self.window_rebuild.is_none() {
                    let verdict = self.gpu_guard.focus_gained(std::time::Instant::now());
                    return self.on_gpu_verdict(verdict);
                }
                Task::none()
            }
            Message::GoAnonymous => {
                ANONYMOUS_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
                self.anonymous = true;
                self.steam_missing = false;
                self.outside_steam = false;
                if self.popup == Popup::SteamChoice {
                    // Back to what it covered (the graphics-crash offer at boot), not to nothing.
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                self.ownership_known = true;
                if let Some(proof) = pack_proof::load(self.config.account) {
                    self.owns_supporter |= proof.supporter;
                    self.owns_halloween |= proof.halloween;
                    self.owns_neon |= proof.neon;
                    self.owns_winter |= proof.winter;
                    self.supporter_since = self.supporter_since.or(proof.supporter_since);
                }
                if self.owns_any_dlc() {
                    self.send_supporter_cosmetics();
                }
                self.join_view = JoinView::Friends;
                self.send(Command::GoAnonymous);
                self.ask_anon_name();
                self.reapply_theme()
            }
            #[cfg(not(feature = "steam-edition"))]
            Message::ReleaseUpdate(updater::Action::Installed(Ok(()))) => {
                self.updater = updater::Updater::default();
                self.request_quit()
            }
            #[cfg(not(feature = "steam-edition"))]
            Message::ReleaseUpdate(action) => self.updater.update(action).map(Message::ReleaseUpdate),
            Message::NewsLoaded(news) => {
                self.news = news;
                if self.news_unseen_after.is_none() && self.config.news_seen != 0 {
                    self.news_unseen_after = Some(self.config.news_seen);
                }
                Task::none()
            }
            Message::OpenNews(i) => {
                if let Some(item) = self.news.get(i) {
                    let _ = open::that_detached(&item.url);
                }
                Task::none()
            }
            Message::OutsideSteamStartChanged(start) => self.save_setting(|c| c.outside_steam_start = start),
            Message::UseSteam => {
                if self.anonymous && self.role == Role::Idle {
                    self.send(Command::UseSteam);
                }
                Task::none()
            }
            Message::OpenWithSteam => {
                // Only Porthole's store entry launches this executable.
                if self.config.effective_app_id() != porthole_steam::transport::PORTHOLE_STORE_APP_ID {
                    self.send(Command::UseSteam);
                    return Task::none();
                }
                if !porthole_steam::transport::restart_app_if_necessary(self.config.effective_app_id()) {
                    let _ = open::that_detached(format!("steam://rungameid/{}", self.config.effective_app_id()));
                }
                self.update(Message::Quit)
            }
            Message::AnonNameInput(v) => {
                self.anon_name_input = v;
                Task::none()
            }
            Message::SaveAnonName => {
                let name = self.anon_name_input.trim().to_string();
                if name.is_empty() {
                    return Task::none();
                }
                self.config.anonymous_name = name.clone();
                self.config.save();
                self.send(Command::SetOwnName(name));
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                Task::none()
            }
            Message::OpenDiagnostics(member) => {
                self.diag_target = Some(member);
                self.open_popup(Popup::Diagnostics);
                self.send(Command::QueryRelayPings);
                Task::none()
            }
            Message::OpenHint(title, body) => {
                self.open_popup(Popup::Hint { title, body });
                Task::none()
            }
            Message::OpenRelayLocation => {
                self.open_popup(Popup::RelayLocation);
                self.send(Command::QueryRelayPings);
                Task::none()
            }
            Message::DiagnosticsSelect(member) => {
                self.diag_target = Some(member);
                Task::none()
            }
            Message::RouteSuggestNeverToggled(on) => {
                self.route_never = on;
                Task::none()
            }
            Message::SuggestRoutesToggled(on) => self.save_setting(|c| c.suggest_routes = on),
            Message::PadLayoutToggled(on) => {
                steam_focus::set_enabled(Some(on), self.config.effective_app_id());
                let task = self.save_setting(|c| c.pad_layout_pin = Some(on));
                if self.popup == Popup::PadLayoutOffer {
                    return Task::batch([task, self.update(Message::PopupBack)]);
                }
                task
            }
            Message::PadPointerToggled(on) => {
                let task = self.save_setting(|c| c.pad_pointer = on);
                porthole_steam::input::use_pointer(steam_focus::pointer_applies(&self.config));
                task
            }
            Message::AcceptRouteSuggest => {
                self.apply_route_never();
                if let Popup::RouteSuggest { via, now_ms, .. } = self.popup {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                    if now_ms == 0 {
                        self.relay_consent = true;
                        self.relay_tried.retain(|id| *id != via);
                        if !self.try_relay_join() {
                            self.reconnect_or_end(self.reconnect_attempt > 0, "err_host_closed");
                        }
                    } else {
                        return self.update(Message::RouteThrough(Some(via)));
                    }
                }
                Task::none()
            }
            Message::DeclineRouteSuggest => {
                self.apply_route_never();
                if let Popup::RouteSuggest { via, now_ms, .. } = self.popup {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                    self.route_declined.insert(via);
                    if now_ms == 0 && self.role == Role::Joined {
                        self.reconnect_or_end(true, "err_host_closed");
                    }
                }
                Task::none()
            }
            Message::AskRouteThrough(member) => {
                self.open_popup(Popup::RouteThroughConfirm(member));
                Task::none()
            }
            Message::RouteThrough(via) => {
                if self.popup == Popup::RouteThroughConfirm(via.unwrap_or_default()) {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                if self.role == Role::Joined
                    && let Some(host) = self.joined_host
                    && self.route_move.is_none_or(|m| m.outcome.is_some())
                {
                    crate::logbook::line(&format!("route chosen by hand: {}", via.map_or("direct".to_owned(), |v| v.to_string())));
                    let shown_on = via.or_else(|| self.member_via.get(&host).copied());
                    self.route_move = shown_on.map(|member| RouteMove { member, outcome: None });
                    self.send(Command::MoveRoute { host, via });
                }
                Task::none()
            }
            Message::GraphHover(at) => {
                self.graph_hover = at;
                Task::none()
            }
            Message::CopyDiagnostics => {
                self.copied_flash = Some("diagnostics".into());
                iced::clipboard::write(self.diagnostics_text())
            }
            Message::CopyFlatpakCommand => {
                self.copied_flash = Some("flatpak".into());
                iced::clipboard::write(crate::hostside::FLATPAK_OVERRIDE.to_owned())
            }
            Message::OpenAllNews => {
                let _ = open::that_detached(news::all_news_url());
                Task::none()
            }
            Message::Rejoin(steam_id) => {
                self.joined_with_code = false;
                self.begin_peer(SteamMode::DirectConnect { steam_id }, String::new());
                Task::none()
            }
            Message::ForgetRecent(steam_id) => self.save_setting(|c| c.recent_hosts.retain(|h| h.steam_id != steam_id)),
            Message::DismissError => {
                self.error = None;
                self.error_at = None;
                Task::none()
            }
            Message::ToastTick => {
                if !self.window_focused {
                    return Task::none();
                }
                if self.toast.is_some_and(|(_, since)| since.elapsed() >= TOAST_SHOWN) {
                    self.toast = None;
                }
                if self.toast.is_none() {
                    self.promote_toast();
                }
                if self.error_at.is_some_and(|t| t.elapsed() >= TOAST_SHOWN) {
                    self.error = None;
                    self.error_at = None;
                }
                Task::none()
            }
            Message::DismissToast => {
                if let Some((id, _)) = self.toast.take() {
                    if let Some(n) = self.notif_log.iter_mut().find(|n| n.id == id) {
                        n.read = true;
                    }
                }
                self.promote_toast();
                Task::none()
            }
            Message::OpenNotifications => {
                for n in &mut self.notif_log {
                    n.read = true;
                }
                self.open_popup(Popup::Notifications);
                Task::none()
            }
            Message::ClearNotifications => {
                self.notif_log.clear();
                self.toast_queue.clear();
                self.toast = None;
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::ShowAddons => {
                self.take_addon_news();
                self.open_popup(Popup::Addons);
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::ReloadAddons => {
                if self.role != Role::Idle {
                    return self.addons_locked_notice();
                }
                self.reload_addons();
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::DismissAddonRequirement => {
                if self.popup == Popup::AddonRequirement {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::JoinAfterAddons => {
                // No attempt without an addon the host needs.
                let blocked = self.join_after_addons.as_ref().is_some_and(|(_, _, wanted)| {
                    self.join_blocked_by(&self.unmet_in(wanted)).is_some() || self.needed_left_off(wanted).is_some()
                });
                if blocked {
                    return Task::none();
                }
                if self.popup == Popup::AddonsBeforeJoin {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                if let Some((target, password, wanted)) = self.join_after_addons.take() {
                    let (SteamMode::JoinLobby { lobby_id: id } | SteamMode::DirectConnect { steam_id: id }) = target;
                    self.addons_answer = Some((id, wanted.clone(), self.addon_picks.clone()));
                    self.load_picked_addons(&wanted);
                    self.begin_peer_now(target, password);
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::PickAddon(name) => {
                if !self.addon_picks.remove(&name) {
                    self.addon_picks.insert(name);
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::ConsentPick(name) => {
                if !self.consent_picks.remove(&name) {
                    self.consent_picks.insert(name);
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::ConsentDone => {
                let asking = std::mem::take(&mut self.consent_asking);
                let yes: BTreeSet<String> = asking.intersection(&self.consent_picks).cloned().collect();
                let no: BTreeSet<String> = asking.difference(&yes).cloned().collect();
                crate::logbook::line(&format!(
                    "addons for this lobby: working {}, silent {}",
                    yes.iter().cloned().collect::<Vec<_>>().join(", "),
                    no.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
                self.addons_approved.extend(yes.iter().cloned());
                self.addons_declined.extend(no.iter().cloned());
                let released = self.addon_gate().answer(&yes, &no);
                self.deliver_released(released);
                if self.popup == Popup::AddonConsent {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::RejoinWithAddons => {
                // By the host's id; the lobby we sit in comes along where it is still the host's.
                let target = self.host_steam_id().map(|host| SteamMode::DirectConnect { steam_id: host }).or_else(|| self.pending_join.clone());
                if self.role != Role::Joined || self.addon_picks.is_empty() {
                    return Task::none();
                }
                let Some(target) = target else { return Task::none() };
                if self.popup == Popup::AddonRequirement {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                crate::logbook::line("leaving to rejoin with the lobby's addons on");
                self.rejoin_with_addons = Some((target, self.join_password.clone(), self.lobby_addons().to_vec()));
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                self.send(Command::Stop);
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::RejoinForAddons => {
                let target = self.host_steam_id().map(|host| SteamMode::DirectConnect { steam_id: host }).or_else(|| self.pending_join.clone());
                let Some(target) = target.filter(|_| self.role == Role::Joined && !self.addon_switches_waiting.is_empty()) else {
                    return Task::none();
                };
                crate::logbook::line("leaving to rejoin with the addons switched in the lobby");
                self.rejoin_for_switches = Some((target, self.join_password.clone()));
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                self.popup = Popup::None;
                self.popup_back.clear();
                self.send(Command::Stop);
                Task::none()
            }
            Message::FwElevationAnswer(answer) => {
                if self.popup == Popup::FwElevate {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                let Some((_, retry)) = self.fw_pending.take() else { return Task::none() };
                let gate = match answer {
                    ElevationAnswer::Cancel => return Task::none(),
                    ElevationAnswer::Manual => crate::firewall::Gate::Manual,
                    ElevationAnswer::Run => crate::firewall::Gate::Approved,
                };
                // The gate is open for this one retry only; the same action asks again next time.
                crate::firewall::set_gate(gate);
                let task = self.update(*retry);
                crate::firewall::set_gate(crate::firewall::Gate::Ask);
                task
            }
            #[cfg(feature = "addons")]
            Message::ToggleAddonEnabled(name) => {
                let entry = self.addons.catalog().iter().find(|a| a.name == name);
                let (bundled, on) = entry.map_or((false, false), |a| (a.tier == "bundled", a.enabled));
                // A player's own choice waits for a rejoin; a host's lobby runs on what it has.
                if self.addon_locked(&name) && self.role == Role::Joined {
                    let wanted = !self.addon_switches_waiting.get(&name).copied().unwrap_or(on);
                    if wanted == on {
                        self.addon_switches_waiting.remove(&name);
                    } else {
                        self.addon_switches_waiting.insert(name, wanted);
                    }
                    return Task::none();
                }
                if self.addon_locked(&name) {
                    return self.addons_locked_notice();
                }
                set_addon_enabled(&name, bundled, !on);
                self.reload_addons();
                if !on {
                    for (addon, key, value) in self.addons.lobby_switches_on(&name) {
                        self.config.addon_settings.entry(addon).or_default().insert(key, value);
                    }
                    self.config.save();
                    self.publish_addon_lines();
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::RemoveAddon(name) => {
                if self.addon_locked(&name) {
                    return self.addons_locked_notice();
                }
                let root = addon_config_dir();
                // Bundled addons ship with the app; only user/workshop ones are removable.
                if let Some(dir) = self
                    .addons
                    .catalog()
                    .iter()
                    .find(|a| a.name == name && a.tier != "bundled")
                    .map(|a| a.dir.clone())
                {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                let mut disabled = read_disabled_addons(&root);
                if disabled.remove(&name) {
                    write_addon_list(&root, "disabled.txt", &disabled);
                }
                self.reload_addons();
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::InstallAddon => {
                if self.role != Role::Idle {
                    return self.addons_locked_notice();
                }
                if let Some(path) = rfd::FileDialog::new().add_filter("Porthole addon", &["paddon", "zip"]).pick_file()
                {
                    self.install_addon(&path);
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::ElevatePasswordInput(Secret(value)) => {
                self.elevate_password = value;
                self.elevate_wrong = false;
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::ElevatePasswordSubmit(id) => {
                if self.elevate_checking {
                    return Task::none();
                }
                // polkit's helper checks it and asks again when wrong; only sudo gets a check first.
                let to_polkit = self.addon_prompts.front().is_some_and(|p| {
                    p.id == id && matches!(p.kind, addons::PromptKind::Elevate { password: addons::Password::Polkit { .. }, .. })
                });
                if to_polkit {
                    let password = Secret(std::mem::take(&mut self.elevate_password));
                    return self.update(Message::ElevatePasswordChecked(id, true, password));
                }
                self.elevate_checking = true;
                let (password, checked) = (self.elevate_password.clone(), Secret(self.elevate_password.clone()));
                Task::perform(
                    async move { tokio::task::spawn_blocking(move || addons::sudo_password_works(&password)).await.unwrap_or(false) },
                    move |ok| Message::ElevatePasswordChecked(id, ok, checked.clone()),
                )
            }
            #[cfg(feature = "addons")]
            Message::ElevatePasswordChecked(id, ok, Secret(password)) => {
                // The card it was checked for may be gone by now.
                if !self.addon_prompts.front().is_some_and(|p| p.id == id) {
                    return Task::none();
                }
                self.elevate_checking = false;
                if !ok {
                    self.elevate_wrong = true;
                    return Task::none();
                }
                self.elevate_password.clear();
                self.elevate_wrong = false;
                if self.addon_prompts.front().is_some_and(|p| p.id == id) {
                    self.addon_prompts.pop_front();
                }
                if self.addon_prompts.is_empty() && self.popup == Popup::AddonPrompt {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                self.update_addon_context();
                self.addons.answer_prompt_password(id, &password);
                self.addons.pump();
                self.apply_addon_actions()
            }
            #[cfg(feature = "addons")]
            Message::AddonPromptAnswer(id, answer) => {
                self.elevate_password.clear();
                self.elevate_wrong = false;
                if self.addon_prompts.front().is_some_and(|p| p.id == id) {
                    self.addon_prompts.pop_front();
                }
                if self.addon_prompts.is_empty() && self.popup == Popup::AddonPrompt {
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                self.update_addon_context();
                self.addons.answer_prompt(id, answer);
                self.addons.pump();
                self.apply_addon_actions()
            }
            #[cfg(feature = "addons")]
            Message::OpenAddonSettings(name) => {
                self.addon_shortcut_capture = None;
                self.addon_shortcut_conflict = false;
                self.addon_settings_target = name;
                self.open_popup(Popup::AddonSettings);
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::AddonSettingEdited { addon, key, value } => {
                if self.stage_addon_settings(&addon) {
                    self.staged_addon_settings.entry(addon.clone()).or_default().insert(key.clone(), value.clone());
                } else {
                    self.addons.set_setting(&addon, &key, &value);
                }
                self.config.addon_settings.entry(addon).or_default().insert(key, value);
                self.settings_dirty = true;
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::AddonSettingBrowse { addon, key } => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    let value = path.to_string_lossy().into_owned();
                    return self.update(Message::AddonSettingEdited { addon, key, value });
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::AddonShortcutCapture(key) => {
                self.addon_shortcut_capture = Some(key);
                self.addon_shortcut_conflict = false;
                focus_nav::unfocus()
            }
            #[cfg(feature = "addons")]
            Message::AddonShortcutCaptured(binding) => {
                let Some(key) = self.addon_shortcut_capture.take() else { return Task::none() };
                self.addon_shortcut_conflict = false;
                let Some(value) = binding.filter(|_| self.popup == Popup::AddonSettings) else { return Task::none() };
                let addon = self.addon_settings_target.clone();
                if self.addon_shortcut_in_use(&addon, &key, &value) {
                    self.addon_shortcut_capture = Some(key);
                    self.addon_shortcut_conflict = true;
                    return Task::none();
                }
                self.update(Message::AddonSettingEdited { addon, key, value })
            }
            #[cfg(feature = "addons")]
            Message::AddonSettingsReset(name) => {
                self.addon_shortcut_capture = None;
                self.addon_shortcut_conflict = false;
                let defaults: Vec<(String, String)> = self
                    .addons
                    .catalog()
                    .iter()
                    .find(|a| a.name == name)
                    .map(|a| a.settings.iter().map(|s| (s.key.clone(), s.default.clone())).collect())
                    .unwrap_or_default();
                let staged = self.stage_addon_settings(&name);
                for (key, value) in defaults {
                    if staged {
                        self.staged_addon_settings.entry(name.clone()).or_default().insert(key, value);
                    } else {
                        self.addons.set_setting(&name, &key, &value);
                    }
                }
                self.config.addon_settings.remove(&name);
                self.settings_dirty = true;
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::AddonSettingsApply => {
                self.addon_apply_now = true;
                let task = self.apply_staged_addon_settings();
                self.addon_apply_now = false;
                task
            }
            #[cfg(feature = "addons")]
            Message::AddonSettingAction { addon, id } => {
                self.update_addon_context();
                self.addons.setting_action(addon, id);
                self.apply_addon_actions()
            }
            Message::RelayRuleChanged(rule) => {
                self.send(Command::SetRelayRule(rule));
                self.save_setting(|c| c.relay_through_me = rule)
            }
            Message::MembersMayInviteToggled(on) => {
                self.send(Command::SetMembersMayInvite(on));
                self.save_setting(|c| c.members_may_invite = on)
            }
            Message::AllowIdChanged(v) => {
                self.allow_id_input = v;
                Task::none()
            }
            Message::AllowIdSubmit => {
                // A SteamID64 only; anything else is left in the field for the user to fix.
                if let Ok(id) = self.allow_id_input.trim().parse::<u64>() {
                    if id != 0 && Some(id) != self.steam_id {
                        self.send(Command::Allow(id));
                        self.invited_friends.insert(id, Invited::by_us());
                        self.allow_id_input.clear();
                    }
                }
                Task::none()
            }
            #[cfg(feature = "addons")]
            Message::AddonFileDropped(path) => {
                if self.role != Role::Idle {
                    return self.addons_locked_notice();
                }
                // Addons are zips named .paddon so they aren't mistaken for other archives; a plain .zip still installs for hand-built ones.
                if matches!(path.extension().and_then(|e| e.to_str()), Some("paddon") | Some("zip")) {
                    self.install_addon(&path);
                }
                Task::none()
            }
            Message::ToggleSettings => {
                if self.popup == Popup::Settings {
                    self.flush_settings();
                    self.popup = Popup::None;
                    Task::none()
                } else {
                    // Re-enumerate interfaces so a network that came up since launch (VPN, Wi-Fi) shows in the bind-address dropdown.
                    self.bind_combo = combo_box::State::new(bind_address_options());
                    self.open_popup(Popup::Settings);
                    self.send(Command::QueryRelayPings);
                    Task::none()
                }
            }
            Message::ToggleReveal(which) => {
                match which {
                    Reveal::Code => self.reveal_code = !self.reveal_code,
                    Reveal::HostPassword => self.reveal_host_pw = !self.reveal_host_pw,
                    Reveal::JoinPassword => self.reveal_join_pw = !self.reveal_join_pw,
                }
                Task::none()
            }
            Message::VisibilityChanged(v) => {
                let r = self.save_setting(|c| c.visibility = v);
                // Switching Public on/off changes browser eligibility; keep the live listing in step if a lobby is up.
                if self.role == Role::Hosting {
                    self.push_browser_listing();
                }
                r
            }
            Message::ShowInBrowserToggled(on) => {
                let r = self.save_setting(|c| c.show_in_browser = on);
                if self.role == Role::Hosting {
                    self.push_browser_listing();
                }
                r
            }
            Message::LobbyDescriptionChanged(v) => {
                let v: String = v.chars().take(BROWSE_DESC_MAX).collect();
                let r = self.save_setting(|c| c.lobby_description = v);
                if self.role == Role::Hosting {
                    self.push_browser_listing();
                }
                r
            }
            Message::RefreshLobbyList => {
                self.lobby_querying = true;
                self.send(Command::QueryLobbyList);
                Task::none()
            }
            Message::JoinViewChanged(view) => {
                self.join_view = view;
                if view == JoinView::Browser {
                    self.lobby_querying = true;
                    self.send(Command::QueryLobbyList);
                }
                self.save_setting(|c| c.join_browser = view == JoinView::Browser)
            }
            Message::BrowserOwnerChanged(v) => {
                self.browser_owner_q = v;
                Task::none()
            }
            Message::BrowserGameChanged(v) => {
                self.browser_game_q = v;
                Task::none()
            }
            Message::BrowserDescChanged(v) => {
                self.browser_desc_q = v;
                Task::none()
            }
            Message::BrowserSelect(owner_id) => {
                // Toggle: clicking the selected row again clears the selection.
                self.browser_selected =
                    (self.browser_selected != Some(owner_id)).then_some(owner_id);
                Task::none()
            }
            Message::BrowserConnect => {
                if let Some(owner) = self.browser_selected {
                    // Connect directly to the owner by Steam id (the resilient path): a public host accepts a direct P2P link from anyone, and unlike a lobby-id join it survives the host recreating the lobby. Locked lobbies prompt first (see JoinLockedDirect).
                    let locked = self.lobbies.iter().chain(self.favourite_live.values()).any(|e| e.owner_id == owner && e.has_password)
                        || self.friends.iter().any(|f| f.steam_id == owner && f.has_password == Some(true));
                    if locked {
                        return self.update(Message::JoinLockedDirect(owner));
                    }
                    return self.update(Message::JoinFriendDirect(owner));
                }
                Task::none()
            }
            Message::BrowserHideLockedToggled(on) => {
                self.browser_hide_locked = on;
                Task::none()
            }
            Message::BrowserCompatToggled(on) => {
                self.browser_compat_only = on;
                Task::none()
            }
            Message::BrowserFavouritesToggled(on) => {
                self.browser_favourites_only = on;
                Task::none()
            }
            Message::BrowserSortBy(col) => {
                if self.browser_sort == col {
                    self.browser_sort_asc = !self.browser_sort_asc;
                } else {
                    self.browser_sort = col;
                    self.browser_sort_asc = true;
                }
                Task::none()
            }
            Message::MaxPeersChanged(v) => {
                if let Some(limit) = player_limit(&v) {
                    self.config.max_peers = limit;
                    self.settings_dirty = true;
                }
                Task::none()
            }
            Message::SaveModeChanged(mode) => {
                self.config.save_ports = mode;
                // Capture the current selection now so switching to Ports/Process remembers what's staged (start_host re-captures what's actually used).
                self.persist_last_ports();
                self.config.save();
                Task::none()
            }
            Message::ExperimentalToggled(on) => {
                // Turning experimental OFF stops port saving; the common "remember last lobby configuration" is left as set.
                if !on {
                    self.config.save_ports = config::SavePorts::Nothing;
                }
                self.save_setting(|c| c.experimental = on)
            }
            Message::RememberLobbyToggled(on) => {
                // Off starts Create fresh each launch. Port saving rides on this (and experimental), so forget the port mode too; tracking is independent.
                if !on {
                    self.config.save_ports = config::SavePorts::Nothing;
                }
                self.save_setting(|c| c.remember_lobby = on)
            }
            Message::ToggleTrackProcess(key) => {
                // An older preset may hold the program's name rather than its key.
                let held: Vec<String> = match self.detected.iter().find(|p| p.track_key == key) {
                    Some(p) => self.tracked_processes.iter().filter(|k| p.tracked_by(k)).cloned().collect(),
                    None => self.tracked_processes.iter().filter(|k| **k == key).cloned().collect(),
                };
                if !held.is_empty() {
                    for k in &held {
                        self.tracked_processes.remove(k);
                    }
                    // What tracking added stays, now as ordinary ports.
                    for p in self.host_ports.iter_mut().filter(|p| held.contains(&p.source)) {
                        p.tracked = false;
                        p.source.clear();
                    }
                } else {
                    self.tracked_processes.insert(key.clone());
                    self.auto_add_process_ports(&key);
                    self.refresh_broadcastable();
                }
                if self.config.save_ports == config::SavePorts::Process {
                    self.persist_last_ports();
                    self.config.save();
                }
                Task::none()
            }
            Message::IgnorePortInput(v) => {
                self.ignore_ports_input = v;
                Task::none()
            }
            Message::IgnoreProtoChanged(proto) => {
                self.ignore_proto_input = proto;
                Task::none()
            }
            Message::IgnorePortAdd => {
                if let Ok(ports) = parse_ports(&self.ignore_ports_input) {
                    for port in ports {
                        let entry = config::IgnorePort { proto: self.ignore_proto_input, port };
                        if !self.config.ignore_ports.contains(&entry) {
                            self.config.ignore_ports.push(entry);
                        }
                    }
                    self.config.ignore_ports.sort_by_key(|e| (e.port, e.to_string()));
                    self.ignore_ports_input.clear();
                    self.config.save();
                }
                Task::none()
            }
            Message::IgnorePortRemove(entry) => {
                self.config.ignore_ports.retain(|&e| e != entry);
                self.config.save();
                Task::none()
            }
            Message::BindAddressChanged(v) => {
                self.config.bind_address = v.trim().to_string();
                self.settings_dirty = true;
                Task::none()
            }
            Message::AutoApproveToggled(v) => {
                // Reaches the running peer too, so flipping it takes effect on the current lobby (accepting pending offers), not just the next session.
                self.send(Command::SetAutoApprove { on: v, ports: self.config.auto_approve_set() });
                self.save_setting(|c| c.auto_approve = v)
            }
            Message::AllowProtoChanged(p) => {
                self.new_allow_proto = p;
                Task::none()
            }
            Message::AllowPortChanged(v) => {
                self.new_allow_port =
                    v.chars().filter(|c| c.is_ascii_digit() || *c == '-' || *c == ',').collect();
                Task::none()
            }
            Message::AddAllowPort => {
                match parse_ports(&self.new_allow_port) {
                    Ok(ports) => {
                        for &port in &ports {
                            for &proto in self.new_allow_proto.protos() {
                                let spec = config::PortSpec {
                                    proto: proto_str(proto).to_string(),
                                    host: String::new(),
                                    port,
                                    offer: None,
                                };
                                if !self.config.auto_approve_ports.contains(&spec) {
                                    self.config.auto_approve_ports.push(spec);
                                }
                            }
                        }
                        self.new_allow_port.clear();
                        self.config.save();
                        self.push_allow_list();
                    }
                    Err(_) => self.set_error(i18n::tr("err_valid_port").into()),
                }
                Task::none()
            }
            Message::RemoveAllowGroup { protos, start, end } => {
                let protos = protos.protos();
                self.config.auto_approve_ports.retain(|s| {
                    let sp = if s.proto == "udp" { PortProto::Udp } else { PortProto::Tcp };
                    !((start..=end).contains(&s.port) && protos.contains(&sp))
                });
                self.config.save();
                self.push_allow_list();
                Task::none()
            }
            Message::DetectHideKnownToggled(v) => self.save_setting(|c| c.hide_known_apps = v),
            Message::DetectHideEphemeralToggled(v) => {
                self.save_setting(|c| c.hide_ephemeral_ports = v)
            }
            Message::ShowGameToggled(v) => {
                self.config.show_game_in_presence = v;
                self.config.save();
                self.refresh_host_game();
                Task::none()
            }
            Message::OpenConnectionMethod => {
                self.connection_draft = Some(ConnectionDraft::new(&self.config));
                self.open_popup(Popup::ConnectionMethod);
                Task::none()
            }
            Message::ConnectionMethodSelected(method) => {
                if let Some(draft) = &mut self.connection_draft {
                    draft.select(method);
                }
                Task::none()
            }
            Message::StunServerChanged(index, value) => {
                if let Some(draft) = &mut self.connection_draft
                    && let Some(server) = draft.stun_servers.get_mut(index)
                {
                    *server = value;
                    draft.error = None;
                }
                Task::none()
            }
            Message::AddStunServer => {
                if let Some(draft) = &mut self.connection_draft {
                    draft.stun_servers.push(String::new());
                }
                Task::none()
            }
            Message::RemoveStunServer(index) => {
                if let Some(draft) = &mut self.connection_draft
                    && index < draft.stun_servers.len()
                {
                    draft.stun_servers.remove(index);
                    draft.error = None;
                }
                Task::none()
            }
            Message::TurnRowChanged(index, field, Secret(value)) => {
                if let Some(draft) = &mut self.connection_draft
                    && let Some(server) = draft.servers.get_mut(index)
                {
                    match field {
                        TurnField::Address => server.address = value,
                        TurnField::Username => server.username = value,
                        TurnField::Password => server.password = value,
                    }
                    draft.error = None;
                }
                Task::none()
            }
            Message::AddTurnRow => {
                if let Some(draft) = &mut self.connection_draft {
                    draft.servers.push(TurnRow::default());
                }
                Task::none()
            }
            Message::RemoveTurnRow(index) => {
                if let Some(draft) = &mut self.connection_draft
                    && index < draft.servers.len()
                {
                    draft.servers.remove(index);
                    draft.error = None;
                }
                Task::none()
            }
            Message::SaveConnectionMethod => {
                let Some(draft) = &mut self.connection_draft else { return Task::none() };
                let Some((relay, ice)) = draft.settings(&self.config) else {
                    draft.error = Some(tr("connection_invalid_servers").into());
                    return Task::none();
                };
                if ice != self.config.ice || relay != self.config.relay_mode {
                    let mut next = self.config.clone();
                    next.ice = ice.clone();
                    next.relay_mode = relay;
                    if let Err(error) = next.try_save() {
                        draft.error = Some(error.to_string());
                        return Task::none();
                    }
                    self.config = next;
                    self.send(Command::SetConnectionRoute(relay, ice));
                    self.mark_redial();
                }
                self.update(Message::PopupBack)
            }
            Message::RelayClusterChanged(code) => {
                // Applies on the transport now, taking effect on the next connection (an active session must reconnect to re-route). "" = automatic.
                let forced = code.trim();
                self.send(Command::SetRelayCluster(
                    (!forced.is_empty()).then(|| forced.to_owned()),
                ));
                self.mark_redial();
                let saved = self.save_setting(|c| c.relay_cluster = code);
                if self.popup == Popup::RelayLocation {
                    return Task::batch([saved, self.update(Message::PopupBack)]);
                }
                saved
            }
            Message::UploadLimitChanged(v) => {
                let trimmed = v.trim();
                let kbps = if trimmed.is_empty() {
                    0
                } else {
                    // Reject non-numeric input by keeping the shown value, so a stray letter can't blank the cap or push a garbage rate.
                    match trimmed.parse::<u32>() {
                        Ok(n) => n.min(MAX_UPLOAD_LIMIT_KBPS),
                        Err(_) => return Task::none(),
                    }
                };
                // Reaches the running transport now (applied on its next control tick) and persists.
                self.send(Command::SetUploadLimit(kbps));
                self.save_setting(|c| c.upload_limit_kbps = kbps)
            }
            Message::UploadPresetChanged(preset) => {
                if preset == BandwidthPreset::Custom {
                    self.upload_custom = true;
                    return Task::none();
                }
                self.upload_custom = false;
                let kbps = preset.kbps();
                self.send(Command::SetUploadLimit(kbps));
                self.save_setting(|c| c.upload_limit_kbps = kbps)
            }
            Message::DownloadLimitChanged(v) => {
                let trimmed = v.trim();
                let kbps = if trimmed.is_empty() {
                    0
                } else {
                    match trimmed.parse::<u32>() {
                        Ok(n) => n.min(MAX_UPLOAD_LIMIT_KBPS),
                        Err(_) => return Task::none(),
                    }
                };
                self.send(Command::SetDownloadLimit(kbps));
                self.save_setting(|c| c.download_limit_kbps = kbps)
            }
            Message::DownloadPresetChanged(preset) => {
                if preset == BandwidthPreset::Custom {
                    self.download_custom = true;
                    return Task::none();
                }
                self.download_custom = false;
                let kbps = preset.kbps();
                self.send(Command::SetDownloadLimit(kbps));
                self.save_setting(|c| c.download_limit_kbps = kbps)
            }
            Message::BadgePartChosen { icon, design } => {
                if let Some(id) = design && !(icon && id == theme::NO_BADGE_ICON) && !theme::BADGE_STYLES.get(id as usize).is_some_and(|d| !icon || self.owns(d.source)) {
                    return Task::none();
                }
                if icon { self.config.badge_icon = design; } else { self.config.badge_color = design; }
                self.config.save();
                self.send_supporter_cosmetics();
                Task::none()
            }
            Message::BadgeChosen(choice) => {
                // Tiles 0 and 1 are the Supporter badge without and with its date; tile n past them
                // is badge design n - 1.
                if let Some(design) = choice.and_then(|tile| theme::BADGE_STYLES.get(tile.saturating_sub(1) as usize))
                    && !self.owns(design.source)
                {
                    return self.show_dlc(design.source);
                }
                self.config.show_supporter_badge = choice.is_some();
                self.config.show_supporter_since = choice == Some(1);
                if let Some(tile) = choice {
                    self.config.supporter_badge_style = tile.saturating_sub(1);
                }
                self.config.save();
                self.send_supporter_cosmetics();
                Task::none()
            }
            Message::NameStyleChosen(choice) => {
                if let Some(design) = choice.and_then(|i| theme::NAME_STYLES.get(i as usize))
                    && !self.owns(design.source)
                {
                    return self.show_dlc(design.source);
                }
                self.config.show_supporter_name = choice.is_some();
                if let Some(style) = choice {
                    self.config.supporter_name_style = style;
                }
                self.config.save();
                self.send_supporter_cosmetics();
                Task::none()
            }
            Message::BannerStyleChosen(style) => {
                if let Some(design) = style.and_then(|i| theme::BANNER_STYLES.get(i as usize))
                    && !self.owns(design.source)
                {
                    return self.show_dlc(design.source);
                }
                self.config.show_supporter_banner = style.is_some();
                if let Some(style) = style {
                    self.config.supporter_banner_style = style;
                }
                self.config.save();
                self.send_supporter_cosmetics();
                Task::none()
            }
            Message::FrameStyleChosen(style) => {
                if let Some(design) = style.and_then(|i| theme::FRAME_STYLES.get(i as usize))
                    && !self.owns(design.source)
                {
                    return self.show_dlc(design.source);
                }
                self.config.show_supporter_frame = style.is_some();
                if let Some(style) = style {
                    self.config.supporter_frame_style = style;
                }
                self.config.save();
                self.send_supporter_cosmetics();
                Task::none()
            }
            Message::OpenAppearance => {
                self.flush_settings();
                self.refresh_preview();
                self.take_news();
                self.appearance_scroll = 0.0;
                self.open_popup(Popup::Appearance);
                Task::none()
            }
            Message::CloseActionChanged(a) => self.save_setting(|c| c.close_action = a),
            Message::DiscordPresenceToggled(v) => self.save_setting(|c| c.discord_presence = v),
            Message::StartInTrayToggled(v) => self.save_setting(|c| c.start_in_tray = v),
            Message::AnonymizeToggled(v) => self.save_setting(|c| c.anonymize_players = v),

            Message::RevealPlayer(id) => {
                if !self.revealed.remove(&id) {
                    self.revealed.insert(id);
                }
                Task::none()
            }
            Message::HeaderButtonToggled { key, on } => self.save_setting(|c| {
                c.hidden_header.retain(|k| k != key);
                if !on {
                    c.hidden_header.push(key.to_owned());
                }
            }),
            Message::AnonymousNameChanged(v) => {
                self.config.anonymous_name = v;
                self.settings_dirty = true;
                let name = self.config.anonymous_name.trim().to_string();
                if !name.is_empty() {
                    self.send(Command::SetOwnName(name));
                }
                Task::none()
            }
            Message::AllowAnonymousToggled(v) => {
                self.config.allow_anonymous = v;
                self.config.save();
                self.send(Command::SetAllowAnonymous(v));
                Task::none()
            }
            Message::AddonMandatory { name, on } => {
                self.config.mandatory_addons.retain(|n| *n != name);
                if on {
                    self.config.mandatory_addons.push(name);
                }
                self.config.save();
                // Whoever is inside gets the full time to turn it on from now.
                self.addons_needed_since = std::time::Instant::now();
                self.publish_addon_lines();
                Task::none()
            }
            Message::BroadcastModeChanged(mode) => {
                self.config.broadcast_mode = mode;
                self.config.save();
                let on = self.should_auto_broadcast();
                // Apply to ports already offered, both ways: on binds every game port (TCP and UDP) to 0.0.0.0, off returns them to 127.0.0.1. TCP included so a mixed game reaches the LAN on both.
                let ports: Vec<(PortProto, u16)> = self
                    .offered
                    .values()
                    .filter(|p| p.broadcast != on)
                    .map(|p| (p.proto, p.port))
                    .collect();
                for (proto, port) in ports {
                    self.set_broadcast(proto, port, on);
                }
                // Broadcasting only reaches the game if the firewall lets the UDP port through, so when on, offer to open it (both peer discovery and host broadcast ports).
                if on {
                    self.prompt_discovery_firewall();
                    self.prompt_broadcast_firewall();
                }
                Task::none()
            }
            Message::BroadcastCapability(works) => {
                self.broadcast_capable = works;
                Task::none()
            }
            Message::FwSkipEphemeralToggled(on) => {
                self.config.firewall_skip_ephemeral = on;
                self.config.save();
                Task::none()
            }
            Message::FwAlwaysManageToggled(on) => {
                self.config.firewall_always_manage = on;
                self.config.save();
                Task::none()
            }
            Message::GroupPacketsToggled(on) => {
                // Reaches the running transport too, so it applies to the current session live.
                self.send(Command::SetGroupPackets(on));
                self.save_setting(|c| c.group_packets = on)
            }
            Message::ReconnectHoldChanged(secs) => {
                let secs = secs.clamp(config::RECONNECT_HOLD_MIN, config::RECONNECT_HOLD_MAX);
                // Reaches the transport too; applies to the next connection (a reconnect or host recreate), not the live session.
                self.send(Command::SetReconnectHold(secs));
                self.mark_redial();
                self.save_setting(|c| c.reconnect_hold_secs = secs)
            }
            Message::RateLimitChanged(key, value) => self.save_setting(move |c| {
                let r = &mut c.rate_limits;
                match key {
                    RateKey::SteamAfter => r.steam_after = value as u32,
                    RateKey::SteamFirst => r.steam_first_secs = value,
                    RateKey::SteamLongest => r.steam_longest_secs = value,
                    RateKey::AccountlessAfter => r.accountless_after = value as u32,
                    RateKey::AccountlessFirst => r.accountless_first_secs = value,
                    RateKey::AccountlessLongest => r.accountless_longest_secs = value,
                    RateKey::EveryoneAfter => r.everyone_after = value as u32,
                    RateKey::EveryoneFirst => r.everyone_first_secs = value,
                    RateKey::EveryoneLongest => r.everyone_longest_secs = value,
                }
                // The longest wait is never shorter than the first.
                r.steam_longest_secs = r.steam_longest_secs.max(r.steam_first_secs);
                r.accountless_longest_secs = r.accountless_longest_secs.max(r.accountless_first_secs);
                r.everyone_longest_secs = r.everyone_longest_secs.max(r.everyone_first_secs);
            }),
            Message::Redial => {
                // Through a member no link of ours reaches the host to swap. Start over as a join does:
                // the fresh session drops the old link to the member, and the direct try is what lets
                // us in through it again if the host is still out of reach.
                if self.role == Role::Joined
                    && let Some(host) = self.joined_host
                    && let Some(&via) = self.member_via.get(&host)
                {
                    self.redial_pending = false;
                    crate::logbook::line(&format!("reconnect: starting over, through {via} again if the host is out of reach"));
                    self.redirect_via = Some((host, via));
                    self.redirect_carries = true;
                    self.reconnect_or_end(true, "err_host_closed");
                    return Task::none();
                }
                let applies_settings = std::mem::take(&mut self.redial_pending);
                self.redial = Some(RedialProgress { applies_settings, ..Default::default() });
                self.send(Command::Redial);
                Task::none()
            }
            Message::BroadcastAddrInput(v) => {
                // Typing only stages the value; the fsync and live re-point wait for commit. Stays Some even when emptied: manual mode is left only via the Automatic checkbox.
                self.config.broadcast_addr = Some(v.trim().to_string());
                self.settings_dirty = true;
                Task::none()
            }
            Message::BroadcastAddrAuto(auto) => {
                // On = automatic (None). Off = manual, seeded with the address automatic would use, so it starts valid rather than empty.
                self.config.broadcast_addr = (!auto).then(|| self.broadcast_addr());
                self.config.save();
                self.repoint_broadcast_addr();
                Task::none()
            }
            Message::BroadcastAddrChanged(v) => {
                // Manual mode stays Some even if emptied; an empty value resolves to the auto-picked LAN address, and Automatic is reached via the checkbox.
                self.config.broadcast_addr = Some(v.trim().to_string());
                self.config.save();
                // Re-point ONLY ports already broadcasting, so an address edit never turns broadcast on for a loopback-only port; a re-point opens no new port, so no firewall prompt.
                self.repoint_broadcast_addr();
                Task::none()
            }
            Message::BroadcastBindChanged(v) => {
                self.config.broadcast_bind = v;
                self.config.save();
                let live: Vec<(PortProto, u16, u16)> = self
                    .offered
                    .values()
                    .filter(|p| p.broadcast && p.state == PortState::Ready)
                    .filter_map(|p| {
                        p.local
                            .as_deref()
                            .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
                            .map(|a| (p.proto, p.port, a.port()))
                    })
                    .collect();
                for (proto, port, local) in live {
                    let bind = self.offered_bind(proto, port);
                    self.send(Command::ApprovePort { proto, port, local: Some(local), bind });
                }
                Task::none()
            }
            Message::LanguageChanged(choice) => {
                let value = choice.to_config();
                i18n::set_active(value.unwrap_or(self.detected_lang));
                #[cfg(feature = "addons")]
                self.addons.set_language(i18n::active().code());
                Task::batch([self.save_setting(|c| c.language = value), news_task()])
            }
            Message::UiScaleChanged(v) => self.save_setting(|c| c.ui_scale = Config::clamp_scale(v)),
            Message::UiScaleStep(delta) => {
                let next = self.config.ui_scale + delta;
                self.save_setting(|c| c.ui_scale = Config::clamp_scale(next))
            }
            Message::UiScaleReset => self.save_setting(|c| c.ui_scale = 1.0),
            Message::PanelLayoutChanged(gapless) => self.save_setting(|c| c.gapless_panels = gapless),
            Message::PanelGapChanged(v) => self.save_setting(|c| c.panel_gap = v.min(config::PANEL_GAP_MAX)),
            Message::RelayTestToggled(on) => {
                self.send(Command::SetRelayTest(on));
                self.save_setting(|c| c.relay_test = on)
            }
            Message::RelayWaitTick => {
                if let Some(until) = self.relay_wait_until {
                    if self.role == Role::Joined && self.try_relay_join() {
                        self.relay_wait_until = None;
                    } else if std::time::Instant::now() >= until {
                        self.relay_wait_until = None;
                        self.give_up_join(DeniedReason::Unreachable);
                    }
                }
                Task::none()
            }
            Message::ThemeChanged(choice) => {
                let name = if choice == theme::BUILT_IN { String::new() } else { choice };
                // A pack's theme the player lacks opens the pack's card instead.
                if let Some(b) = theme::bundled(&name)
                    && !self.owns(b.source)
                {
                    return self.show_dlc(b.source);
                }
                if name == self.config.theme {
                    return Task::none();
                }
                // The player's own blur and opacity carry over; the steppers mark where they differ
                // from what this background brings.
                let (_, colors) = self.worn_theme();
                let own_banner = if colors.is_empty() { "" } else { self.config.banner_color.as_str() };
                let look = theme::Look {
                    theme: &name,
                    colors,
                    panel_blur: self.config.panel_blur,
                    panel_opacity: self.config.panel_opacity,
                    banner: own_banner,
                };
                if let Err(e) = theme::apply(look) {
                    self.push_notice(NoticeLevel::Error, "theme", e);
                    return self.save_setting(|c| c.theme.clear());
                }
                Task::batch([
                    backdrop_task(),
                    self.keep_appearance_scroll(),
                    self.save_setting(|c| c.theme = name),
                ])
            }
            Message::ColorsChosen(key) => {
                self.config.theme_colors = key;
                self.reapply_theme()
            }
            Message::OwnColorsToggled(on) => {
                self.config.theme_colors = if on {
                    theme::effective_colors(self.worn_theme().0, "").unwrap_or("default").to_string()
                } else {
                    String::new()
                };
                self.reapply_theme()
            }
            Message::ResetAppearance => {
                // Everything the Appearance window sets, back to a fresh config's values.
                let d = Config::default();
                let c = &mut self.config;
                c.theme = d.theme;
                c.theme_colors = d.theme_colors;
                c.panel_blur = d.panel_blur;
                c.static_effects = false;
                c.static_blur = false;
                c.effects_unfocused = false;
                c.effects_on_software = false;
                c.panel_opacity = d.panel_opacity;
                c.banner_color = d.banner_color;
                c.custom_titlebar = d.custom_titlebar;
                c.panel_gap = d.panel_gap;
                c.gapless_panels = d.gapless_panels;
                c.hidden_header = d.hidden_header;
                c.anonymize_players = d.anonymize_players;
                c.show_supporter_badge = d.show_supporter_badge;
                c.show_supporter_since = d.show_supporter_since;
                c.supporter_badge_style = d.supporter_badge_style;
                c.badge_icon = None;
                c.badge_color = None;
                c.supporter_banner_tint = d.supporter_banner_tint;
                c.show_supporter_frame = d.show_supporter_frame;
                c.supporter_frame_style = d.supporter_frame_style;
                c.show_supporter_name = d.show_supporter_name;
                c.supporter_name_style = d.supporter_name_style;
                c.show_supporter_banner = d.show_supporter_banner;
                c.supporter_banner_style = d.supporter_banner_style;
                self.send_supporter_cosmetics();
                self.reapply_theme()
            }
            Message::BannerTinted => Task::none(),
            Message::BannerTintChosen(tint) => {
                self.config.supporter_banner_tint = tint;
                self.config.save();
                self.send_supporter_cosmetics();
                Task::none()
            }
            Message::BannerColorChosen(key) => {
                self.config.banner_color = key;
                self.reapply_theme()
            }
            Message::PanelOpacityChanged(opacity) => {
                self.config.panel_opacity = opacity.map(|v| v.clamp(theme::PANEL_OPACITY_MIN, 1.0));
                self.reapply_theme()
            }
            Message::EffectSetting(option, enabled) => self.save_setting(|c| match option {
                EffectSetting::Static => c.static_effects = enabled,
                EffectSetting::StaticBlur => c.static_blur = enabled,
                EffectSetting::Unfocused => c.effects_unfocused = enabled,
                EffectSetting::Software => c.effects_on_software = enabled,
            }),
            Message::PanelBlurChanged(px) => {
                self.config.panel_blur = px.map(|v| v.clamp(0.0, theme::PANEL_BLUR_MAX));
                self.reapply_theme()
            }
            Message::AppearanceScrolled(y) => {
                self.appearance_scroll = y;
                Task::none()
            }
            Message::BackdropReady(generation, backdrop) => {
                BACKDROP_RENDERING.store(false, std::sync::atomic::Ordering::Relaxed);
                theme::install_backdrop(generation, backdrop);
                Task::batch([backdrop_task(), self.keep_appearance_scroll()])
            }
            Message::Nav(step) => focus_nav::move_focus(step),
            Message::Page(page) => focus_nav::page_scroll(page),
            Message::NavBack => match self.popup {
                // Windows that cannot be dismissed by a click outside cannot be by Escape either.
                Popup::Reconnecting | Popup::AnonName => Task::none(),
                Popup::None => focus_nav::unfocus(),
                _ => self.update(Message::PopupBack),
            },
            Message::NavConfirm => {
                iced::widget::focus::set_visible(true);
                focus_nav::map().map(Message::NavConfirmAt)
            }
            Message::NavConfirmAt(map) => {
                // A text field gets Steam's keyboard; anything else presses itself on its next event.
                // With nothing focused yet, the press focuses the first control instead of waiting
                // for whatever gets focus next.
                if self.show_keyboard_for(&map) {
                    return Task::none();
                }
                if !map.has_focus() {
                    return focus_nav::move_focus(focus_nav::Move::Next);
                }
                iced::widget::focus::request_activation();
                Task::none()
            }
            Message::Tapped => focus_nav::map().map(Message::TappedAt),
            Message::TappedAt(map) => {
                self.show_keyboard_for(&map);
                Task::none()
            }
            Message::KeyNav(message) => {
                self.pad_active = false;
                self.update(*message)
            }
            Message::PointerUsed => {
                self.pad_active = false;
                Task::none()
            }
            Message::Noop => Task::none(),
            // The controller thread moves the pointer itself; this arrives once per gesture so the
            // focus ring makes way, as for a mouse.
            Message::Pad(gamepad::Input::PointerUsed) => {
                self.pad_active = false;
                Task::none()
            }
            Message::Pad(gamepad::Input::OfferLayoutPin) => {
                if self.config.pad_layout_pin.is_none() {
                    self.open_popup(Popup::PadLayoutOffer);
                }
                Task::none()
            }
            Message::Pad(input) => {
                self.pad_used = true;
                self.pad_active = true;
                let (changed, glyphs) = porthole_steam::input::glyphs();
                if changed != self.pad_glyphs.0 {
                    let handles = glyphs.into_iter().map(|(action, path)| (action, iced::widget::image::Handle::from_path(path))).collect();
                    self.pad_glyphs = (changed, handles);
                }
                match input {
                    gamepad::Input::Step(step) => self.update(Message::Nav(step)),
                    gamepad::Input::Scroll(page) => self.update(Message::Page(page)),
                    gamepad::Input::Confirm => self.update(Message::NavConfirm),
                    gamepad::Input::Back => {
                        // An open menu takes the back press first; only an unclaimed one leaves the screen.
                        iced::widget::focus::request_cancel();
                        Task::perform(tokio::time::sleep(std::time::Duration::from_millis(80)), |()| Message::NavBackChecked)
                    }
                    // Taken by the arms above.
                    gamepad::Input::PointerUsed | gamepad::Input::OfferLayoutPin => Task::none(),
                }
            }
            Message::NavBackChecked => {
                if iced::widget::focus::cancel_unclaimed() {
                    return self.update(Message::NavBack);
                }
                Task::none()
            }
            Message::UseSoftwareRendering => {
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                self.save_setting(|c| c.render_backend = Some("software".to_owned()))
            }
            #[cfg(unix)]
            Message::SaveSnapshot => {
                crate::memwatch::dump(gpu_memory::own_usage(), &self.memory_state());
                Task::none()
            }
            Message::ShowReport => {
                // Shown in the window: a Steam Deck in Game Mode has nothing to open a file with.
                self.report_text = match (&self.report_text, &self.report_offer) {
                    (None, Some(report)) => porthole_report::read_report(&report.path).ok().map(|raw| String::from_utf8_lossy(&raw[..raw.len().min(REPORT_SHOWN_MAX)]).into_owned()),
                    _ => None,
                };
                Task::none()
            }
            Message::SendReport => {
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                let Some(report) = self.report_offer.take() else { return Task::none() };
                Task::perform(
                    async move { tokio::task::spawn_blocking(move || crate::reports::send(&report).is_ok()).await.unwrap_or(false) },
                    Message::ReportSent,
                )
            }
            Message::NeverReport => {
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                self.report_offer = None;
                crate::reports::discard_all();
                self.save_setting(|c| c.report_crashes = config::ReportCrashes::Never)
            }
            Message::ReportSent(sent) => {
                let (level, key) = if sent { (NoticeLevel::Info, "report_sent") } else { (NoticeLevel::Warn, "report_send_failed") };
                self.push_notice(level, "report", i18n::tr(key).to_string());
                Task::none()
            }
            Message::RenderBackendChanged(choice) => {
                crate::logbook::clear_renderer_crashes();
                let pick = if choice.is_empty() { None } else { Some(choice) };
                self.save_setting(|c| c.render_backend = pick)
            }
            Message::ResetSettings => {
                // Restore every setting to its default. Presets and the ban list are kept. Re-apply the live-session settings below so the reset takes effect now, not only next launch.
                let presets = std::mem::take(&mut self.config.presets);
                // Addon settings stay too: each addon has its own Reset, and wiping them here would restart a running addon mid-session.
                let addon_settings = std::mem::take(&mut self.config.addon_settings);
                // The cloud stamp survives: a reset is a change like any other, and must win over the old copy.
                let (stamp, account) = (self.config.cloud_changed_at, self.config.account);
                self.config = Config::default();
                (self.config.cloud_changed_at, self.config.account) = (stamp, account);
                self.config.presets = presets;
                self.config.addon_settings = addon_settings;
                self.config.save();
                self.settings_dirty = false;
                self.send(Command::SetConnectionRoute(self.config.relay_mode, self.config.ice.clone()));
                self.send(Command::SetRelayCluster(None));
                self.send(Command::SetUploadLimit(self.config.upload_limit_kbps));
                self.send(Command::SetDownloadLimit(self.config.download_limit_kbps));
                self.send(Command::SetReconnectHold(self.config.reconnect_hold_secs_clamped()));
                self.send(Command::SetRelayTest(self.config.relay_test));
                self.apply_settings_live()
            }
            Message::GpuDeviceLost => {
                crate::logbook::renderer_device_lost();
                crate::logbook::line(
                    "GPU renderer lost (device lost or out of memory); renderer frozen, app and \
                     any live tunnel kept running - restart to restore the window",
                );
                self.gpu_lost = true;
                Task::none()
            }
            Message::WindowCloseRequested(id) => self.on_close_requested(id),
            Message::WindowClosed(id) => {
                if self.main_window != Some(id) {
                    return Task::none();
                }
                self.main_window = None;
                self.in_tray = false;
                self.gpu_guard.window_closed();
                // A closed window may never report losing focus.
                steam_focus::window_focus(false, self.config.effective_app_id());
                pad_pointer::release();
                match self.window_rebuild.take() {
                    Some(placement) if !self.quitting => self.reopen_main(placement),
                    _ => Task::none(),
                }
            }
            Message::AdvancedToggled(v) => self.save_setting(|c| c.show_advanced = v),
            Message::ToggleSettingHint(key) => {
                self.settings_hint = (self.settings_hint.as_deref() != Some(key.as_str())).then_some(key);
                Task::none()
            }
            Message::CustomTitlebarToggled(v) => {
                self.config.custom_titlebar = v;
                self.config.save();
                match self.main_window {
                    Some(id) => window::toggle_decorations(id),
                    None => Task::none(),
                }
            }
            Message::WindowDrag => match self.main_window {
                Some(id) => window::drag(id),
                None => Task::none(),
            },
            Message::WindowMinimize => match self.main_window {
                Some(id) => window::minimize(id, true),
                None => Task::none(),
            },
            Message::WindowToggleMaximize => match self.main_window {
                Some(id) => window::toggle_maximize(id),
                None => Task::none(),
            },
            Message::WindowCloseClicked => match self.main_window {
                Some(id) => self.on_close_requested(id),
                None => Task::none(),
            },
            // Asks first where closing the window would quit without a word: there is no tray to come back from.
            Message::QuitClicked => match self.main_window {
                Some(id) if self.tray_usable() => self.on_close_requested(id),
                _ => {
                    self.flush_settings();
                    self.open_popup(Popup::CloseConfirm);
                    Task::none()
                }
            },
            Message::WindowResize(direction) => match self.main_window {
                Some(id) => window::drag_resize(id, direction),
                None => Task::none(),
            },
            Message::RememberCloseToggled(v) => {
                self.remember_close = v;
                Task::none()
            }
            Message::CloseChoice(action) => self.apply_close_choice(action),
            Message::ShowMainWindow => self.show_main(),
            Message::Quit => self.request_quit(),
            Message::ExitNow => quit_now(),
            Message::OpenedMain(id) => {
                // A close or a newer open since this one was asked for: its close ran before the
                // window existed, so adopting it would leave the newer one running unseen beside it.
                if self.main_window != Some(id) {
                    crate::logbook::line("a main window opened after it was closed or replaced; closing it");
                    return window::close(id);
                }
                crate::logbook::line("main window opened");
                self.gpu_guard.window_opened(std::time::Instant::now());
                // A Flatpak sandbox finds out early whether it has a way out, so the cards that
                // depend on it can say so the moment they open.
                let settle = if crate::hostside::kind() == Some(crate::hostside::Kind::Flatpak) {
                    Task::perform(
                        async {
                            tokio::task::spawn_blocking(|| {
                                for _ in 0..30 {
                                    if let Some(reached) = crate::hostside::reachable() {
                                        return reached;
                                    }
                                    std::thread::sleep(std::time::Duration::from_secs(1));
                                }
                                false
                            })
                            .await
                            .unwrap_or(true)
                        },
                        |_| Message::HostSettled,
                    )
                } else {
                    Task::none()
                };
                // Every start: the screen decides the handheld fit; the first run also sets a DPI-aware
                // default. Queried after open so the scale is settled.
                // The size too: a fullscreen Game Mode window never sends a resize.
                Task::batch([
                    window::scale_factor(id)
                        .then(move |combined| window::monitor_size(id).map(move |monitor| Message::GotScaleFactor(combined, monitor))),
                    window::size(id).map(|size| Message::WindowResized(size.width, size.height)),
                    settle,
                ])
            }
            Message::HostSettled => Task::none(),
            Message::OpenFlatpakFix => {
                self.open_popup(Popup::FlatpakSealed);
                Task::none()
            }
            Message::GotScaleFactor(combined, monitor) => {
                // A handheld's small screen is the base: 100% fits it, and the setting scales from there.
                let diagonal = screen::diagonal_inches();
                self.screen_fit = screen::small_screen_fit(monitor, diagonal);
                crate::logbook::line(&format!("screen: {monitor:?}, {diagonal:?} in, fit {:.2}", self.screen_fit));
                if !self.config.fit_is_base {
                    // Earlier 3.1 builds put the fit into the setting itself; that scale was the fit alone.
                    if self.screen_fit < 1.0 && self.config.ui_scale <= self.screen_fit + 0.05 {
                        self.config.ui_scale = 1.0;
                    }
                    self.config.fit_is_base = true;
                    self.config.save();
                }
                // combined = the window's DPI x our closure (ui_scale * DESIGN_SCALE, before any fit);
                // aim the total at TARGET so the physical size is the same on every monitor.
                if !self.config.dpi_scale_applied {
                    let untouched = (self.config.ui_scale - 1.0).abs() < 1e-3;
                    if !cfg!(windows) && untouched && combined.is_finite() && combined > 0.05 {
                        let dpi = (DPI_TARGET_SCALE * self.config.ui_scale / combined).clamp(DPI_SCALE_MIN, DPI_SCALE_MAX);
                        self.config.ui_scale = Config::clamp_scale(dpi).clamp(DPI_SCALE_MIN, DPI_SCALE_MAX);
                        crate::logbook::line(&format!(
                            "dpi: window scale {combined:.3}, default ui_scale set to {:.2}",
                            self.config.ui_scale
                        ));
                    }
                    self.config.dpi_scale_applied = true;
                    self.config.save();
                }
                Task::none()
            }
            Message::MainFirstFrame => {
                if !self.main_shown {
                    if let Some(id) = self.main_window {
                        self.main_shown = true;
                        // If Steam failed to init last run, prompt the pre-filled report once the window is up.
                        self.maybe_prompt_steam_report();
                        return window::set_mode(id, window::Mode::Windowed);
                    }
                }
                Task::none()
            }
        }
    }

    fn save_setting(&mut self, edit: impl FnOnce(&mut Config)) -> Task<Message> {
        edit(&mut self.config);
        self.config.save();
        Task::none()
    }

    fn push_allow_list(&mut self) {
        self.send(Command::SetAutoApprove {
            on: self.config.auto_approve,
            ports: self.config.auto_approve_set(),
        });
    }

    /// Idempotent, so any path that leaves Settings (window close too) can call it.
    fn flush_settings(&mut self) {
        #[cfg(feature = "addons")]
        self.flush_member_settings();
        if self.settings_dirty {
            // An invalid or blank bind address fails with 10049 on the next connect, so coerce it to loopback.
            if self.config.bind_address.parse::<std::net::IpAddr>().is_err() {
                self.config.bind_address = "127.0.0.1".into();
            }
            self.config.save();
            self.settings_dirty = false;
            // A typed (not picked) broadcast address commits when Settings closes.
            self.repoint_broadcast_addr();
        }
    }

    #[cfg(feature = "addons")]
    fn flush_member_settings(&mut self) {
        if std::mem::take(&mut self.member_settings_dirty) {
            self.config.save();
        }
    }

    fn retry_bind(&mut self, proto: PortProto, port: u16) {
        let local = self.offered.get(&(proto, port)).and_then(|r| {
            let t = r.remap_input.trim();
            if t.is_empty() { Some(0u16) } else { t.parse::<u16>().ok() }
        });
        match local {
            Some(local) => {
                let bind = self.offered_bind(proto, port);
                self.send(Command::ApprovePort { proto, port, local: Some(local), bind });
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Pending;
                }
            }
            None => self.set_error(i18n::tr("err_valid_port_or_blank").into()),
        }
    }

    pub(super) fn lobby_switch_cooling(&self, addon: usize, id: usize) -> bool {
        self.role == Role::Hosting && self.lobby_switch_flipped.get(&(addon, id)).is_some_and(|at| at.elapsed() < LOBBY_SWITCH_COOLDOWN)
    }

    /// Invites stay listed with an uninvite action instead of a confirmation that reverts on its own.
    pub(crate) fn managing_invites(&self) -> bool {
        (self.role == Role::Hosting
            && self.lobby_visibility.unwrap_or(self.config.visibility) == Visibility::Private)
            // A member whose invites the host honours keeps them listed, with a way to take one back.
            || (self.role == Role::Joined && self.members_may_invite)
    }

    /// Peer side: after broadcast is turned on, offer the firewall for the broadcast UDP ports.
    fn prompt_discovery_firewall(&mut self) {
        // A 0.0.0.0 port needs UDP (discovery) and TCP (the forward) open to be reachable from the LAN.
        let ports: Vec<(PortProto, u16)> = self
            .offered
            .values()
            .filter(|p| p.broadcast)
            .map(|p| (p.proto, p.port))
            .collect();
        self.queue_firewall_ports(ports);
    }

    /// Else this machine's /24, so a rule never opens to the whole internet; None = any source.
    fn firewall_source(&self) -> Option<String> {
        if !self.fw_lan_only {
            return None;
        }
        let s = self.fw_subnet_input.trim();
        if crate::firewall::valid_sources(s) {
            Some(s.to_string())
        } else {
            // Every local interface subnet, not just the primary /24: a discovery query can arrive on any
            // of them (a VPN skews which), and a single-/24 rule silently drops the rest.
            let subs = crate::firewall::lan_subnets();
            (!subs.is_empty()).then(|| subs.join(","))
        }
    }

    /// With host auto-broadcast on, point it at the LAN right away so a loopback-shy server just works.
    fn mark_wildcard(&mut self, proto: PortProto, port: u16) {
        let key = (proto, port);
        if self.host_wildcard.contains(&key) {
            return; // already marked (and its broadcast state / base already decided)
        }
        self.host_wildcard.insert(key);
        let lan = self.broadcast_addr();
        // Loopback or unresolved is not a LAN address: don't show a '127.0.0.1 + broadcasting' card.
        let lan_ok = lan
            .parse::<std::net::IpAddr>()
            .map(|a| !a.is_loopback() && !a.is_unspecified())
            .unwrap_or(false);
        let Some(cur) = self.host_ports.iter().find(|p| (p.proto, p.port) == key).map(|p| p.host.clone())
        else {
            return;
        };
        if lan_ok && cur == lan {
            // Bound to the primary LAN = already broadcasting; off returns to loopback.
            self.host_broadcast.insert(key);
            self.host_broadcast_base.insert(key, "127.0.0.1".to_string());
        } else {
            // Remember the address it was added with: the host may have added it at a specific IP.
            self.host_broadcast_base.insert(key, cur);
            if lan_ok && self.can_auto_broadcast_port(proto, port) {
                self.host_broadcast.insert(key);
                if let Some(p) = self.host_ports.iter_mut().find(|p| (p.proto, p.port) == key) {
                    p.host = lan;
                }
            } else {
                // Clear a stale flag from a port removed then re-added.
                self.host_broadcast.remove(&key);
            }
        }
    }

    /// Falls back to loopback so it never breaks.
    fn broadcast_addr(&self) -> String {
        if let Some(a) = self.config.broadcast_addr.as_deref() {
            if a.parse::<std::net::IpAddr>().is_ok() {
                return a.to_string();
            }
        }
        self.lan_ips.first().cloned().unwrap_or_else(|| "127.0.0.1".into())
    }

    /// Loopback or unspecified means 'cannot broadcast': the game stays on loopback rather than
    /// 'broadcasting at 127.0.0.1'.
    fn broadcast_lan_ok(&self) -> bool {
        self.broadcast_addr()
            .parse::<std::net::IpAddr>()
            .map(|a| !a.is_loopback() && !a.is_unspecified())
            .unwrap_or(false)
    }

    /// Re-offers so a live tunnel updates at once; turning on also prompts the firewall.
    fn set_host_broadcast(&mut self, start: u16, end: u16, on: bool) {
        // No real LAN address = broadcasting reaches nobody; refuse to turn it on (leave as is).
        if on && !self.broadcast_lan_ok() {
            return;
        }
        let bcast = self.broadcast_addr();
        let mut changed = false;
        let mut affected: Vec<(PortProto, u16)> = Vec::new();
        for p in &mut self.host_ports {
            let key = (p.proto, p.port);
            if p.port < start || p.port > end || !self.host_wildcard.contains(&key) {
                continue;
            }
            if on {
                self.host_broadcast.insert(key);
            } else {
                self.host_broadcast.remove(&key);
            }
            affected.push(key);
            // Off restores the address the port was added with, never a forced 127.0.0.1.
            let target = if on {
                bcast.clone()
            } else {
                self.host_broadcast_base.get(&key).cloned().unwrap_or_else(|| p.host.clone())
            };
            if p.host != target {
                p.host = target;
                changed = true;
            }
        }
        if changed {
            self.commit_host_ports();
        }
        if on && !affected.is_empty() {
            self.queue_firewall_ports(affected);
        }
    }

    /// For the per-process ephemeral collapse, whose ports the OS scatters so start..end wouldn't cover them.
    fn set_host_broadcast_ports(&mut self, ports: &[(PortProto, u16)], on: bool) {
        // No real LAN address = broadcasting reaches nobody; refuse to turn it on (leave as is).
        if on && !self.broadcast_lan_ok() {
            return;
        }
        let bcast = self.broadcast_addr();
        let set: HashSet<(PortProto, u16)> = ports.iter().copied().collect();
        let mut changed = false;
        let mut affected: Vec<(PortProto, u16)> = Vec::new();
        for p in &mut self.host_ports {
            let key = (p.proto, p.port);
            if !set.contains(&key) || !self.host_wildcard.contains(&key) {
                continue;
            }
            if on {
                self.host_broadcast.insert(key);
            } else {
                self.host_broadcast.remove(&key);
            }
            affected.push(key);
            let target = if on {
                bcast.clone()
            } else {
                self.host_broadcast_base.get(&key).cloned().unwrap_or_else(|| p.host.clone())
            };
            if p.host != target {
                p.host = target;
                changed = true;
            }
        }
        if changed {
            self.commit_host_ports();
        }
        if on && !affected.is_empty() {
            self.queue_firewall_ports(affected);
        }
    }

    /// Only the foldable states, so the collapse, its Approve and its wifi act on the same set.
    fn offered_ephemeral_ports(&self, label: &str) -> Vec<(PortProto, u16)> {
        self.offered
            .values()
            .filter(|p| {
                p.label == label
                    && crate::procscan::is_ephemeral(p.port, p.proto)
                    && matches!(p.state, PortState::Pending | PortState::Approved | PortState::Ready)
            })
            .map(|p| (p.proto, p.port))
            .collect()
    }

    fn host_ephemeral_ports(&self, label: &str) -> Vec<(PortProto, u16)> {
        self.host_ports
            .iter()
            .filter(|p| p.label == label && crate::procscan::is_ephemeral(p.port, p.proto))
            .map(|p| (p.proto, p.port))
            .collect()
    }

    /// Never turns broadcast on or prompts the firewall: a re-point opens no new port.
    fn repoint_broadcast_addr(&mut self) {
        if self.host_broadcast.is_empty() {
            return;
        }
        let bcast = self.broadcast_addr();
        let mut changed = false;
        for p in &mut self.host_ports {
            if self.host_broadcast.contains(&(p.proto, p.port)) && p.host != bcast {
                p.host = bcast.clone();
                changed = true;
            }
        }
        if changed {
            self.commit_host_ports();
        }
    }

    fn toggle_host_broadcast(&mut self, start: u16, end: u16) {
        let on = !self
            .host_ports
            .iter()
            .filter(|p| {
                p.port >= start && p.port <= end && self.host_wildcard.contains(&(p.proto, p.port))
            })
            .all(|p| self.host_broadcast.contains(&(p.proto, p.port)));
        self.set_host_broadcast(start, end, on);
    }

    /// Only the ports the header counts, so a port with a hidden toggle isn't silently flipped.
    fn toggle_all_broadcast(&mut self) {
        let hide_eph = self.fw_skip_ephemeral();
        let targets: Vec<(PortProto, u16)> = self
            .host_ports
            .iter()
            .map(|p| (p.proto, p.port))
            .filter(|&(pr, po)| {
                self.host_wildcard.contains(&(pr, po))
                    && !(hide_eph && crate::procscan::is_ephemeral(po, pr))
            })
            .collect();
        let all_on = !targets.is_empty() && targets.iter().all(|k| self.host_broadcast.contains(k));
        self.set_host_broadcast_ports(&targets, !all_on);
    }

    fn prune_broadcast_sets(&mut self) {
        let live: HashSet<(PortProto, u16)> =
            self.host_ports.iter().map(|p| (p.proto, p.port)).collect();
        self.host_wildcard.retain(|k| live.contains(k));
        self.host_broadcast.retain(|k| live.contains(k));
        self.host_broadcast_base.retain(|k, _| live.contains(k));
    }

    /// Routes each rule to the backend it was recorded under: clearing against the current picker
    /// would orphan an nft rule or duplicate one across backends.
    fn reconcile_firewall_by_via(
        &self,
        backend: crate::firewall::Backend,
        desired: &[crate::firewall::Rule],
    ) -> Result<(), String> {
        let mut vias: Vec<crate::firewall::ScriptBackend> = Vec::new();
        for r in desired.iter().chain(self.firewall.rules.iter()) {
            if !vias.contains(&r.via) {
                vias.push(r.via);
            }
        }
        for via in vias {
            let group: Vec<crate::firewall::Rule> =
                desired.iter().filter(|r| r.via == via).cloned().collect();
            crate::firewall::reconcile(backend, &group, via)?;
        }
        Ok(())
    }

    fn apply_fw_result(&mut self, result: Result<(), String>, what: &str, retry: Message) {
        match result {
            Ok(()) => {
                crate::logbook::line(&format!("firewall: {what} applied ok"));
                self.firewall.applied_boot_id = crate::firewall::current_boot_id();
                crate::firewall::save_state(&self.firewall);
            }
            Err(e) if e == crate::firewall::NEEDS_APPROVAL => self.fw_failed(e, retry),
            Err(e) => {
                crate::logbook::line(&format!("firewall: {what} failed: {e}"));
                self.push_notice(NoticeLevel::Error, "firewall", e.clone());
                self.fw_error = Some(e);
            }
        }
    }

    /// Windows stays off: its firewall is per-app and permits loopback. On Linux a functional probe
    /// decides, falling back to presence detection.
    fn fw_should_manage(&self) -> bool {
        if self.fw_available.is_empty() {
            return false;
        }
        if self.config.firewall_always_manage {
            return true;
        }
        self.fw_filtering.unwrap_or(true)
    }

    /// Only while we manage the firewall; with nothing to open there is no prompt to avoid. Linux
    /// only: its rules are per port, and the setting is shown nowhere else.
    fn fw_skip_ephemeral(&self) -> bool {
        cfg!(target_os = "linux") && self.fw_should_manage() && self.config.firewall_skip_ephemeral
    }

    fn queue_firewall_ports(&mut self, ports: Vec<(PortProto, u16)>) {
        // Only when we manage the firewall (fw_should_manage): Windows Firewall is per-app and permits
        // loopback, so a forwarded port is already reachable there.
        if !self.fw_should_manage() {
            crate::logbook::line("firewall: open-ports prompt skipped (firewall not managed here)");
            return;
        }
        // macOS ALF and Windows Firewall are per-app: there are no ports to open, only the app to allow.
        if cfg!(any(target_os = "macos", windows)) {
            // Never over another window: a later port change asks again.
            if !ports.is_empty() && !self.fw_app_declined && self.popup == Popup::None {
                crate::logbook::line("firewall: offering per-app allow for LAN discovery");
                self.open_popup(Popup::FirewallDiscovery);
            }
            return;
        }
        // A game's ephemeral UDP sockets aren't its listener; opening each is noise. Broadcast still binds 0.0.0.0.
        let ports: Vec<(PortProto, u16)> = if self.config.firewall_skip_ephemeral {
            ports.into_iter().filter(|&(pr, po)| !crate::procscan::is_ephemeral(po, pr)).collect()
        } else {
            ports
        };
        if ports.is_empty() {
            return;
        }
        // Tell the user (and the log) WHY nothing happened rather than failing in silence.
        if crate::firewall::detect().is_none() {
            crate::logbook::line("firewall: open requested but no firewall tool found");
            self.push_notice(NoticeLevel::Warn, "firewall", i18n::tr("fw_none_detected").to_string());
            return;
        }
        if !crate::firewall::elevation_available() {
            // A gaming-mode session has no polkit agent: point at Desktop Mode, not a generic message.
            let key = if crate::firewall::is_gaming_mode() { "fw_deck_desktop" } else { "fw_no_elevation" };
            crate::logbook::line("firewall: open requested but no elevation (pkexec/polkit) available");
            self.push_notice(NoticeLevel::Warn, "firewall", i18n::tr(key).to_string());
            return;
        }
        self.firewall = crate::firewall::load_state();
        let has_all = self.firewall.rules.iter().any(|r| r.all_ports);
        let covers = |proto: PortProto, port: u16, r: &crate::firewall::Rule| {
            !r.all_ports
                && r.port == port
                && match r.proto {
                    crate::firewall::Proto::Both => true,
                    crate::firewall::Proto::Tcp => proto == PortProto::Tcp,
                    crate::firewall::Proto::Udp => proto == PortProto::Udp,
                }
        };
        // Skip ports an existing rule already allows. Best-effort, firewalld only; other backends return nothing.
        let external = match crate::firewall::detect() {
            Some(b) => crate::firewall::externally_allowed(b, &ports, self.firewall.script_backend),
            None => Default::default(),
        };
        let mut pending: Vec<(PortProto, u16)> = ports
            .into_iter()
            .filter(|&(proto, port)| {
                !has_all
                    && !external.contains(&(proto, port))
                    && !self.firewall.rules.iter().any(|r| covers(proto, port, r))
            })
            .collect();
        pending.sort_unstable_by_key(|&(_, port)| port);
        pending.dedup();
        if pending.is_empty() {
            crate::logbook::line("firewall: requested ports are already open");
            return;
        }
        crate::logbook::line(&format!("firewall: prompting to open {} port(s)", pending.len()));
        self.fw_discovery_ports = pending;
        self.open_popup(Popup::FirewallDiscovery);
    }

    /// One elevation prompt for the whole batch; rules are scoped to the LAN subnet.
    fn open_discovery_firewall(&mut self) {
        // Back to whatever the offer opened over.
        if self.popup == Popup::FirewallDiscovery {
            self.popup = self.popup_back.pop().unwrap_or(Popup::None);
        }
        let Some(backend) = crate::firewall::detect() else { return };
        let subnet = self.firewall_source();
        let via = crate::firewall::resolve_backend(self.firewall.script_backend);
        let new_rules: Vec<crate::firewall::Rule> = self
            .fw_discovery_ports
            .iter()
            .map(|&(proto, port)| crate::firewall::Rule {
                proto: match proto {
                    PortProto::Tcp => crate::firewall::Proto::Tcp,
                    PortProto::Udp => crate::firewall::Proto::Udp,
                },
                port,
                subnet: subnet.clone(),
                all_ports: false,
                via,
            })
            .filter(|r| !self.firewall.rules.contains(r))
            .collect();
        let mut desired = self.firewall.rules.clone();
        desired.extend(new_rules.iter().cloned());
        let result = self.reconcile_firewall_by_via(backend, &desired);
        // Ports stay pending until the rules are really in, so the command card's retry finds them.
        if result.is_ok() {
            self.firewall.rules.extend(new_rules);
            self.fw_discovery_ports.clear();
        }
        self.apply_fw_result(result, "open", Message::FwDiscoveryConfirm);
    }

    /// A command needing the user's say-so shows the command card with the retry action.
    fn fw_failed(&mut self, e: String, retry: Message) {
        if e == crate::firewall::NEEDS_APPROVAL {
            self.fw_pending = Some((crate::firewall::pending_command(), Box::new(retry)));
            self.open_popup(Popup::FwElevate);
        } else {
            self.fw_error = Some(e);
        }
    }

    fn set_broadcast(&mut self, proto: PortProto, port: u16, on: bool) {
        let mut rebind_to = None;
        if let Some(row) = self.offered.get_mut(&(proto, port)) {
            if row.broadcast == on {
                return;
            }
            row.broadcast = on;
            if matches!(row.state, PortState::Ready | PortState::Approved | PortState::Failed) {
                rebind_to = Some(
                    row.local
                        .as_deref()
                        .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
                        .map(|a| a.port()),
                );
            }
        }
        if let Some(local) = rebind_to {
            let bind = self.offered_bind(proto, port);
            self.send(Command::ApprovePort { proto, port, local, bind });
        }
    }

    fn offered_bind(&self, proto: PortProto, port: u16) -> Option<std::net::IpAddr> {
        let row = self.offered.get(&(proto, port))?;
        // Broadcast answering binds the broadcast interface (0.0.0.0 by default) over any per-port pick.
        if row.broadcast {
            // Must be non-loopback to hear the game's LAN broadcast, so a bad setting falls back to 0.0.0.0.
            let configured = self
                .config
                .broadcast_bind
                .trim()
                .parse::<std::net::IpAddr>()
                .ok()
                .filter(|a| !a.is_loopback());
            return Some(configured.unwrap_or_else(|| std::net::Ipv4Addr::UNSPECIFIED.into()));
        }
        let s = row.remap_bind.trim();
        if s.is_empty() {
            return None;
        }
        s.parse().ok()
    }

    fn push_host_port(&mut self, proto: PortProto, host: String, port: u16, offer: u16, label: String, tracked: bool) {
        if self.host_ports.len() >= MAX_STAGED_PORTS {
            // A port typed in is refused out loud; one found by a scan is just not added.
            if !tracked {
                self.set_error(i18n::tr("err_too_many_ports").replace("{max}", &MAX_STAGED_PORTS.to_string()));
            }
            return;
        }
        // Identity is the offered port: one backend port may be shared under several offers, never the reverse.
        if self.host_ports.iter().any(|p| p.proto == proto && p.offer == offer) {
            return;
        }
        self.host_ports.push(HostPort { proto, host, port, offer, label, tracked, source: String::new() });
        self.sync_auto_game();
    }

    /// Just the port list, so it pastes on another machine without this lobby's visibility, cap or password.
    fn ports_json(&self) -> String {
        let ports: Vec<serde_json::Value> = self
            .host_ports
            .iter()
            .map(|p| {
                let mut o = serde_json::json!({ "proto": proto_str(p.proto), "host": p.host, "port": p.port });
                // Only emit "offer" when it is a real remap, so a plain port set stays clean.
                if p.offer != p.port {
                    o["offer"] = p.offer.into();
                }
                o
            })
            .collect();
        serde_json::to_string_pretty(&serde_json::json!({ "ports": ports })).unwrap_or_default()
    }

    fn add_port(&mut self) {
        let ports = match parse_ports(&self.new_port) {
            Ok(ports) => ports,
            Err(PortParseError::Invalid) => {
                self.set_error(i18n::tr("err_valid_port").into());
                return;
            }
            Err(PortParseError::TooMany(max)) => {
                self.set_error(i18n::tr("err_too_many_ports").replace("{max}", &max.to_string()));
                return;
            }
        };
        let host = self.new_host.trim();
        let host = if host.is_empty() { "127.0.0.1" } else { host }.to_string();
        // Remap only makes sense for a single backend port.
        let remap_to = if self.new_remap && ports.len() == 1 {
            self.new_offer.trim().parse::<u16>().ok().filter(|&n| n > 0)
        } else {
            None
        };
        // Already-staged pairs are skipped by push_host_port.
        for &port in &ports {
            for &proto in self.new_proto.protos() {
                self.push_host_port(proto, host.clone(), port, remap_to.unwrap_or(port), String::new(), false);
            }
        }
        // Same Broadcast toggle a detected port gets.
        self.refresh_broadcastable();
        self.new_port.clear();
        self.new_offer.clear();
        self.error = None;
    }

    /// Idempotent (mark_wildcard skips decided ports), so safe after any staging change.
    fn refresh_broadcastable(&mut self) {
        let lan = self.broadcast_addr();
        let lan_ok = self.broadcast_lan_ok();
        // Only a 0.0.0.0/:: or real-LAN bind counts; a loopback game must never match a loopback fallback.
        let justified: HashSet<(PortProto, u16)> = self
            .host_ports
            .iter()
            .filter(|p| self.detected_broadcastable(p.proto, p.port) || (lan_ok && p.host == lan))
            .map(|p| (p.proto, p.port))
            .collect();
        // Un-mark a port no longer justified (mismarked before a LAN address resolved) so a loopback game self-heals.
        let stale: Vec<(PortProto, u16)> = self
            .host_wildcard
            .iter()
            .copied()
            .filter(|k| !justified.contains(k) && !self.host_broadcast.contains(k))
            .collect();
        for k in stale {
            self.host_wildcard.remove(&k);
            self.host_broadcast_base.remove(&k);
        }
        let to_mark: Vec<(PortProto, u16)> =
            justified.into_iter().filter(|k| !self.host_wildcard.contains(k)).collect();
        for (proto, port) in to_mark {
            self.mark_wildcard(proto, port);
        }
    }

    /// A loopback bind is never broadcastable, even when broadcast_addr() fell back to loopback.
    fn detected_broadcastable(&self, proto: PortProto, port: u16) -> bool {
        let lan = self.broadcast_addr();
        self.detected.iter().flat_map(|p| p.ports.iter()).any(|pi| {
            pi.proto == proto
                && pi.port == port
                && (pi.ip.is_unspecified() || (!pi.ip.is_loopback() && pi.ip.to_string() == lan))
        })
    }

    fn unique_preset_name(&self, base: &str) -> String {
        let taken = |n: &str| self.config.presets.iter().any(|p| p.name == n);
        if !taken(base) {
            return base.to_string();
        }
        (2u32..).map(|n| format!("{base} {n}")).find(|c| !taken(c)).unwrap_or_else(|| base.to_string())
    }

    /// A tracked game is saved by name; the ports it had open then are found again when it runs.
    fn preset_ports(&self) -> Vec<config::PortSpec> {
        self.host_ports
            .iter()
            .filter(|p| !p.tracked)
            .map(|p| config::PortSpec {
                proto: proto_str(p.proto).into(),
                host: p.host.clone(),
                port: p.port,
                offer: (p.offer != p.port).then_some(p.offer),
            })
            .collect()
    }

    /// No ports is a preset too: a Virtual LAN lobby carries its games without any.
    fn save_preset(&mut self) {
        // An empty name saves as a unique 'Untitled' so a preset is never blocked behind typing one.
        let name = match self.preset_name_input.trim() {
            "" => self.unique_preset_name(i18n::tr("preset_name")),
            typed => typed.to_string(),
        };
        let ports = self.preset_ports();
        // Freeze the chosen app name so loading the preset restores it rather than re-detecting.
        let game = self.chosen_game();
        let preset = config::PortPreset {
            name: name.clone(),
            ports,
            visibility: Some(self.config.visibility),
            password: Some(self.host_password_input.clone()),
            max_peers: Some(self.config.max_peers),
            game,
            // Presets travel through Steam Cloud: no folders, so they match on another PC too.
            tracked: self.tracked_processes.iter().map(|k| crate::procscan::portable_key(k)).collect(),
        };
        match self.config.presets.iter_mut().find(|p| p.name == name) {
            Some(existing) => *existing = preset,
            None => self.config.presets.push(preset),
        }
        self.config.save();
        self.sync_presets();
        // Rebuild the dropdown without a selection: seeding it with the saved name leaves the list filtered to that one preset.
        self.preset_name_input = name;
        let names: Vec<String> = self.config.presets.iter().map(|p| p.name.clone()).collect();
        self.preset_combo = combo_box::State::new(names);
        self.error = None;
    }

    fn rebuild_preset_combo(&mut self) {
        let names: Vec<String> = self.config.presets.iter().map(|p| p.name.clone()).collect();
        let selected = self.preset_name_input.clone();
        self.preset_combo =
            combo_box::State::with_selection(names, (!selected.is_empty()).then_some(&selected));
    }

    pub(super) fn preset_dirty(&self) -> bool {
        self.config
            .presets
            .iter()
            .find(|p| p.name == self.preset_name_input)
            .is_some_and(|p| !ports_match(&self.host_ports, p))
    }

    /// Our own id when hosting, else the lobby owner's; a joiner can hand out the same permanent code.
    fn host_steam_id(&self) -> Option<u64> {
        if self.role == Role::Hosting {
            return self.steam_id;
        }
        // Steam migrates lobby ownership to us when the host sleeps, so the live owner is not a reliable
        // host id; prefer the id remembered from the tunnel.
        self.joined_host
            .or_else(|| {
                self.members.values().find(|m| m.is_owner && !m.is_you).map(|m| m.steam_id)
            })
            .filter(|&id| Some(id) != self.steam_id)
    }

    /// Only the host sees the token folded in; a joiner gets the plain static code.
    fn current_share_code(&self) -> Option<String> {
        let host = self.host_steam_id()?;
        if self.temp_share_code
            && self.temp_code_available()
            && let Some(token) = &self.access_token
        {
            return Some(porthole_steam::share_code::encode_access_code(host, token));
        }
        Some(if porthole_steam::transport::is_game_server(host) {
            porthole_steam::share_code::encode_server_code(host)
        } else {
            porthole_steam::share_code::encode_static_code(host)
        })
    }

    /// Never for an invite-only lobby; the token grants password access without leaking it.
    fn temp_code_available(&self) -> bool {
        self.role == Role::Hosting
            && !self.host_password_input.trim().is_empty()
            && matches!(self.lobby_visibility, Some(Visibility::Public | Visibility::Friends))
    }

    /// When possible = yes only if the broadcast self-test passed.
    fn should_auto_broadcast(&self) -> bool {
        match self.config.broadcast_mode {
            config::BroadcastMode::Never => false,
            config::BroadcastMode::Always => true,
            config::BroadcastMode::WhenPossible => self.broadcast_capable,
        }
    }

    /// Under 'When possible' a port Porthole already opened in the firewall counts as reachable even
    /// if the one-shot probe was inconclusive.
    fn can_auto_broadcast_port(&self, proto: PortProto, port: u16) -> bool {
        match self.config.broadcast_mode {
            config::BroadcastMode::Never => false,
            config::BroadcastMode::Always => true,
            config::BroadcastMode::WhenPossible => {
                self.broadcast_capable || self.firewall_open(proto, port)
            }
        }
    }

    fn firewall_open(&self, proto: PortProto, port: u16) -> bool {
        let want = match proto {
            PortProto::Tcp => crate::firewall::Proto::Tcp,
            PortProto::Udp => crate::firewall::Proto::Udp,
        };
        self.firewall
            .rules
            .iter()
            .any(|r| r.proto.overlaps(want) && (r.all_ports || r.port == port))
    }

    /// 31 bits is ample against online guessing (one connect + challenge per try) and keeps the
    /// code short; Refresh revokes codes already sent.
    /// Short for a host without a Steam account, whose code is long already.
    fn fresh_token(&self) -> String {
        let token = Self::new_access_token();
        if !self.anonymous {
            return token;
        }
        let bits = porthole_steam::share_code::token_value(&token) & porthole_steam::share_code::SHORT_TOKEN_MASK;
        porthole_steam::share_code::encode_token(bits.max(1))
    }

    fn new_access_token() -> String {
        let mut bytes = [0u8; 4];
        if getrandom::getrandom(&mut bytes).is_err() {
            // Fallback entropy if the OS RNG is unavailable: still varies per call.
            let n = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u32)
                .unwrap_or(0);
            bytes = n.to_le_bytes();
        }
        porthole_steam::share_code::encode_token(u64::from(u32::from_le_bytes(bytes)))
    }

    fn load_preset(&mut self, name: &str) {
        // Clone out first: we also write back to self.config below.
        let Some(preset) = self.config.presets.iter().find(|p| p.name == name).cloned() else {
            return;
        };
        self.host_ports = preset
            .ports
            .iter()
            .map(|s| HostPort {
                proto: if s.proto == "udp" { PortProto::Udp } else { PortProto::Tcp },
                host: s.host.clone(),
                port: s.port,
                offer: s.offer.unwrap_or(s.port),
                label: String::new(),
                tracked: false,
                source: String::new(),
            })
            .collect();
        // Older presets carry no visibility/password/max peers.
        if let Some(v) = preset.visibility {
            self.config.visibility = v;
        }
        if let Some(pw) = preset.password {
            self.host_password_input = pw;
        }
        if let Some(mp) = preset.max_peers {
            self.config.max_peers = mp.clamp(1, MAX_PEERS_LIMIT);
        }
        // A preset's ports carry no detected label, so the name comes from the preset; blank keeps auto-tracking.
        self.host_game_input = preset.game.unwrap_or_default();
        self.host_game_auto = self.host_game_input.trim().is_empty();
        self.config.last_game = self.host_game_input.trim().to_string();
        self.tracked_processes = preset.tracked.iter().cloned().collect();
        self.tracked_miss.clear();
        self.preset_name_input = name.to_string();
        // The whole set was replaced: re-evaluate broadcast for the preset's ports.
        self.host_wildcard.clear();
        self.host_broadcast.clear();
        self.host_broadcast_base.clear();
        self.refresh_broadcastable();
    }

    fn hosting_live(&self) -> bool {
        self.role == Role::Hosting && self.status == Status::Running
    }

    fn snapshot_port_edit(&mut self) {
        self.port_edit_backup = Some(PortEditBackup {
            host_ports: self.host_ports.clone(),
            host_wildcard: self.host_wildcard.clone(),
            host_broadcast: self.host_broadcast.clone(),
            host_broadcast_base: self.host_broadcast_base.clone(),
            host_game_input: self.host_game_input.clone(),
            host_game_auto: self.host_game_auto,
            tracked_processes: self.tracked_processes.clone(),
            tracked_miss: self.tracked_miss.clone(),
        });
    }

    /// While the Select ports modal is open the panel behind it keeps the last confirmed selection,
    /// so it reads the snapshot until Done.
    fn shown_host_ports(&self) -> &[HostPort] {
        match self.editing_ports() {
            Some(b) => &b.host_ports,
            None => &self.host_ports,
        }
    }
    fn shown_host_wildcard(&self) -> &HashSet<(PortProto, u16)> {
        match self.editing_ports() {
            Some(b) => &b.host_wildcard,
            None => &self.host_wildcard,
        }
    }
    fn shown_host_broadcast(&self) -> &HashSet<(PortProto, u16)> {
        match self.editing_ports() {
            Some(b) => &b.host_broadcast,
            None => &self.host_broadcast,
        }
    }

    /// Only while the modal is open, so a stale backup can't freeze the panel.
    fn editing_ports(&self) -> Option<&PortEditBackup> {
        (self.popup == Popup::Detect).then_some(self.port_edit_backup.as_ref()).flatten()
    }

    fn restore_port_edit(&mut self) {
        if let Some(b) = self.port_edit_backup.take() {
            self.host_ports = b.host_ports;
            self.host_wildcard = b.host_wildcard;
            self.host_broadcast = b.host_broadcast;
            self.host_broadcast_base = b.host_broadcast_base;
            self.host_game_input = b.host_game_input;
            self.host_game_auto = b.host_game_auto;
            // Track switches live in the same modal, so Cancel undoes them too.
            let tracking_changed = self.tracked_processes != b.tracked_processes;
            self.tracked_processes = b.tracked_processes;
            self.tracked_miss = b.tracked_miss;
            if tracking_changed && self.config.save_ports == config::SavePorts::Process {
                self.persist_last_ports();
                self.config.save();
            }
        }
    }

    /// Revokes a remembered port, and closes it if it is bound now.
    fn forget_approval(&mut self, proto: PortProto, port: u16) {
        self.session_approved.remove(&(proto, port));
        self.reapprove.remove(&(proto, port));
        let active = self
            .offered
            .get(&(proto, port))
            .is_some_and(|r| matches!(r.state, PortState::Approved | PortState::Ready | PortState::Failed));
        if active {
            self.send(Command::RevokePort { proto, port });
            if let Some(row) = self.offered.get_mut(&(proto, port)) {
                row.state = PortState::Pending;
                row.local = None;
                row.reason.clear();
            }
        }
    }

    fn backend_of(p: &HostPort) -> porthole_core::Backend {
        porthole_core::Backend {
            proto: p.proto,
            host: p.host.clone(),
            port: p.port,
            exposed_port: p.offer,
            label: p.label.clone(),
        }
    }

    fn persist_last_ports(&mut self) {
        match self.config.save_ports {
            config::SavePorts::Nothing => {
                self.config.last_ports.clear();
                self.config.last_processes.clear();
            }
            config::SavePorts::Ports => {
                self.config.last_ports = self
                    .host_ports
                    .iter()
                    .map(|p| config::PortSpec {
                        proto: proto_str(p.proto).into(),
                        host: p.host.clone(),
                        port: p.port,
                        offer: (p.offer != p.port).then_some(p.offer),
                    })
                    .collect();
                self.config.last_processes.clear();
            }
            config::SavePorts::Process => {
                let mut names: Vec<String> = self.tracked_processes.iter().cloned().collect();
                names.sort();
                self.config.last_processes = names;
                self.config.last_ports.clear();
            }
        }
    }

    /// Teardown is separate (drop_released_tracked_ports): it must not run while Select ports is open.
    fn add_tracked_ports(&mut self) -> bool {
        if self.tracked_processes.is_empty() {
            return false;
        }
        // A key without folders (from a preset) becomes this PC's full key once its program is seen,
        // but only when one program alone fits it; with two, it stays as it is.
        let upgraded: HashSet<String> = self
            .tracked_processes
            .iter()
            .map(|key| {
                let older_windows_key = cfg!(windows) && key.contains(crate::procscan::KEY_SEP);
                if key.contains(['/', '\\']) && !older_windows_key {
                    return key.clone();
                }
                let mut fitting = self.detected.iter().filter(|p| p.tracked_by(key));
                match (fitting.next(), fitting.next()) {
                    (Some(p), None) => p.track_key.clone(),
                    _ => key.clone(),
                }
            })
            .collect();
        self.tracked_processes = upgraded;
        let mut changed = false;
        for key in self.tracked_processes.clone() {
            changed |= self.auto_add_process_ports(&key) > 0;
        }
        changed
    }

    /// Debounced over a couple of scans so a blipping game never flaps a peer's forward; manual
    /// host:port entries are left alone.
    fn drop_released_tracked_ports(&mut self) -> bool {
        // About 20 s of scans: a game server that restarts for a new map is away for less.
        const MISS_LIMIT: u8 = 5;
        // A scan that found nothing at all has failed, not seen every program close.
        if self.detected.is_empty() {
            return false;
        }
        let tracked = self.tracked_processes.clone();
        // A fully-exited process lists nothing, so its ports read as closed.
        let status: Vec<((PortProto, u16), bool)> = self
            .host_ports
            .iter()
            .filter(|hp| hp.tracked && tracked.contains(&hp.source))
            .map(|hp| {
                let open = self.detected.iter().any(|p| {
                    p.tracked_by(&hp.source)
                        && p.ports.iter().any(|pt| pt.proto == hp.proto && pt.port == hp.port)
                });
                ((hp.proto, hp.port), open)
            })
            .collect();
        // Keep the miss map bounded to ports that are still staged and tracked.
        let live: HashSet<(PortProto, u16)> = status.iter().map(|(k, _)| *k).collect();
        self.tracked_miss.retain(|k, _| live.contains(k));
        let mut remove: Vec<(PortProto, u16)> = Vec::new();
        for (key, open) in status {
            if open {
                self.tracked_miss.remove(&key);
            } else {
                let misses = self.tracked_miss.entry(key).or_insert(0);
                *misses = misses.saturating_add(1);
                if *misses >= MISS_LIMIT {
                    remove.push(key);
                }
            }
        }
        if remove.is_empty() {
            return false;
        }
        for (proto, port) in &remove {
            crate::logbook::line(&format!("automatic: {proto:?}/{port} is no longer open on this PC, taken out of the shared ports"));
            let text = i18n::tr("notice_port_released").replace("{port}", &format!("{}/{port}", proto_str(*proto)));
            self.system_chat(text.clone());
            self.push_notice(NoticeLevel::Info, "ports", text);
        }
        self.host_ports
            .retain(|hp| !(hp.tracked && remove.contains(&(hp.proto, hp.port))));
        for key in &remove {
            self.tracked_miss.remove(key);
        }
        self.sync_auto_game();
        self.prune_broadcast_sets();
        true
    }

    /// Every running copy of the tracked program counts; another program that only shares its
    /// name does not.
    fn auto_add_process_ports(&mut self, key: &str) -> usize {
        let host = self.new_host.clone();
        let lan = self.lan_ips.clone();
        let ignore = self.config.ignore_ports.clone();
        let ports: Vec<(PortProto, String, u16, bool, String)> = self
            .detected
            .iter()
            .filter(|p| p.tracked_by(key))
            .flat_map(|p| p.ports.iter().map(move |port| (p, port)))
            .filter(|(_, port)| {
                crate::procscan::is_shareable(port)
                    && !ignore.iter().any(|e| e.port == port.port && e.proto.covers(port.proto))
            })
            .map(|(p, port)| {
                (port.proto, reachable_host(port.ip, &host, &lan), port.port, port.ip.is_unspecified(), p.name.clone())
            })
            .collect();
        let before = self.host_ports.len();
        for (proto, host, port, wildcard, name) in ports {
            if self.host_ports.iter().any(|p| p.proto == proto && p.port == port) {
                continue;
            }
            self.push_host_port(proto, host, port, port, name, true);
            if let Some(added) = self.host_ports.last_mut().filter(|p| p.proto == proto && p.port == port) {
                added.source = key.to_string();
            }
            if wildcard {
                self.mark_wildcard(proto, port);
            }
        }
        self.host_ports.len() - before
    }

    fn start_host(&mut self) {
        self.persist_last_ports();
        self.config.save();
        let backends = self.host_ports.iter().map(Self::backend_of).collect();
        // Keyed by the OFFERED port (the core's identity for a forward), matching commit/withdraw.
        self.committed_ports =
            self.host_ports.iter().map(|p| ((p.proto, p.offer), p.host.clone())).collect();
        self.reset_session();
        self.role = Role::Hosting;
        self.status = Status::Starting;
        if !self.relay_available {
            self.push_notice(NoticeLevel::Warn, "network", i18n::tr("host_no_relay").to_string());
        }
        self.popup = Popup::None;
        let game = self.effective_game();
        let password = porthole_core::protocol::password_text(&self.host_password_input);
        // Generate this session's token now so the host accepts it from the start.
        // An anonymous host has no visibility setting: anyone with the code can come.
        let can_temp = self.temp_share_code
            && !password.is_empty()
            && self.config.visibility != Visibility::Private;
        self.access_token = can_temp.then(|| self.fresh_token());
        let access_token = self.access_token.clone().unwrap_or_default();
        self.addons.new_session();
        self.send(Command::StartHost {
            backends,
            visibility: self.config.visibility,
            max_peers: self.config.max_peers,
            password,
            access_token,
            game,
        });
        // Queued after StartHost so the core exists when it lands.
        self.send_supporter_cosmetics();
        self.push_browser_listing();
        // Create is the finalise point of the offline flow, so auto-broadcast ports get their one firewall offer here.
        self.prompt_broadcast_firewall();
    }

    /// Stays quiet when nothing needs opening.
    fn prompt_broadcast_firewall(&mut self) {
        if self.host_broadcast.is_empty() {
            return;
        }
        let bcast: Vec<(PortProto, u16)> = self.host_broadcast.iter().copied().collect();
        self.queue_firewall_ports(bcast);
    }

    fn commit_host_ports(&mut self) {
        if !self.hosting_live() {
            return;
        }
        // Keyed by (proto, offer); the backend host is tracked only so an address change repoints.
        let now: HashMap<(PortProto, u16), String> =
            self.host_ports.iter().map(|p| ((p.proto, p.offer), p.host.clone())).collect();
        // A port whose backend host changed is repointed, not re-offered: the peer never sees the backend
        // address, and withdraw + re-offer would drop its live forward.
        let removed: Vec<(PortProto, u16)> = self
            .committed_ports
            .keys()
            .filter(|key| !now.contains_key(*key))
            .copied()
            .collect();
        let repointed: Vec<porthole_core::Backend> = self
            .host_ports
            .iter()
            .filter(|p| {
                self.committed_ports.get(&(p.proto, p.offer)).map(|h| h != &p.host).unwrap_or(false)
            })
            .map(Self::backend_of)
            .collect();
        let added: Vec<porthole_core::Backend> = self
            .host_ports
            .iter()
            .filter(|p| !self.committed_ports.contains_key(&(p.proto, p.offer)))
            .map(Self::backend_of)
            .collect();
        for (proto, port) in removed {
            self.send(Command::RemoveHostPort { proto, port });
        }
        for backend in repointed {
            self.send(Command::RepointHostPort(backend));
        }
        for backend in added {
            self.send(Command::AddHostPort(backend));
        }
        self.committed_ports = now;
        self.refresh_host_game();
        self.prune_broadcast_sets();
    }

    /// None for manual-only ports; independent of the show-game setting.
    fn auto_game_name(&self) -> Option<String> {
        game_from_labels(self.host_ports.iter().map(|p| p.label.as_str()))
    }

    /// What a joined player can tell about the game: the labels the host's ports came with.
    fn offered_game(&self) -> Option<String> {
        game_from_labels(self.offered.values().map(|p| p.label.as_str()))
    }

    /// A host says over the tunnel what its Steam lobby says in its data, whenever it changes.
    fn sync_lobby_info(&mut self) {
        if self.role != Role::Hosting {
            self.lobby_info_sent = None;
            return;
        }
        use porthole_core::protocol::{LobbyInfo, VIS_FRIENDS, VIS_PRIVATE, VIS_PUBLIC};
        let visibility = match self.lobby_visibility.unwrap_or(self.config.visibility) {
            Visibility::Public => VIS_PUBLIC,
            Visibility::Friends => VIS_FRIENDS,
            Visibility::Private => VIS_PRIVATE,
        };
        let info = LobbyInfo {
            visibility,
            members_may_invite: self.config.members_may_invite,
            lobby: self.lobby_id.unwrap_or(0),
            addons: self.lobby_addons_wire.clone(),
        };
        if self.lobby_info_sent.as_ref() != Some(&info) {
            self.lobby_info_sent = Some(info.clone());
            self.send(Command::SetLobbyInfo(info));
        }
    }

    /// Mirrors the session to Discord: hosting or joined, the game, the player count and a clock.
    fn sync_presence(&mut self) {
        if self.discord.is_none() {
            return;
        }
        if self.role == Role::Idle {
            self.presence_since = None;
        } else if self.presence_since.is_none() {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            self.presence_since = Some(now);
        }
        let activity = self.config.discord_presence.then(|| self.presence_activity());
        if activity != self.presence_shown {
            if let Some(discord) = &self.discord {
                discord.set(activity.clone());
            }
            self.presence_shown = activity;
        }
    }

    fn presence_activity(&self) -> crate::discord::Activity {
        let game = match self.role {
            Role::Hosting => self.effective_game(),
            Role::Joined => self.offered_game().filter(|_| self.config.show_game_in_presence),
            Role::Idle => None,
        };
        let details = match (self.role, game) {
            (Role::Idle, _) => tr("discord_idle").to_string(),
            (Role::Hosting, Some(game)) => tr("discord_hosting").replace("{game}", &game),
            (Role::Hosting, None) => tr("discord_hosting_lobby").to_string(),
            (Role::Joined, Some(game)) => tr("discord_playing").replace("{game}", &game),
            (Role::Joined, None) => tr("discord_in_lobby").to_string(),
        };
        let state = match self.status {
            _ if self.role == Role::Idle => String::new(),
            Status::Starting => tr("discord_connecting").to_string(),
            Status::Reconnecting => tr("discord_reconnecting").to_string(),
            _ => tr("discord_players").replace("{n}", &self.members.len().to_string()),
        };
        crate::discord::Activity { details, state, start: self.presence_since }
    }

    /// None when blank or the user opted out of naming the game.
    fn effective_game(&self) -> Option<String> {
        if !self.config.show_game_in_presence {
            return None;
        }
        self.chosen_game()
    }

    fn chosen_game(&self) -> Option<String> {
        let name = self.host_game_input.trim();
        (!name.is_empty()).then(|| name.to_string())
    }

    /// Call after any host_ports change. A user-typed name turns tracking off, clearing turns it back on.
    fn sync_auto_game(&mut self) {
        if self.host_game_auto {
            self.host_game_input = self.auto_game_name().unwrap_or_default();
        }
    }

    fn refresh_host_game(&mut self) {
        if self.hosting_live() {
            let game = self.effective_game();
            self.send(Command::SetGame(game));
        }
    }

    fn start_join(&mut self) {
        // Remember the code so a returning player is one field away from reconnecting next launch.
        let code = self.join_input.trim().to_string();
        if self.config.last_join_code != code {
            self.config.last_join_code = code;
            self.config.save();
        }
        // A temporary share code carries the token: connect direct with it as the password, no prompt.
        if let Some((steam_id, token)) =
            porthole_steam::share_code::parse_access_code(&self.join_input)
        {
            self.join_password_input.clear();
            self.joined_with_code = true;
            self.begin_peer(SteamMode::DirectConnect { steam_id }, token);
            return;
        }
        let target = match parse_join(&self.join_input) {
            Ok(t) => t,
            Err(e) => {
                if self.popup == Popup::Join {
                    self.join_error = Some(e);
                } else {
                    self.set_error(e);
                }
                return;
            }
        };
        // Never a password on the first attempt; the host asks via PasswordRequired if it wants one.
        self.join_password_input.clear();
        self.joined_with_code = false;
        self.begin_peer(target, String::new());
    }

    fn begin_peer(&mut self, target: SteamMode, password: String) {
        #[cfg(feature = "addons")]
        if self.role == Role::Idle {
            self.addons_chosen_before_join.clear();
            self.addons_approved.clear();
            self.addons_declined.clear();
            self.rejoin_with_addons = None;
            let (SteamMode::JoinLobby { lobby_id: id } | SteamMode::DirectConnect { steam_id: id }) = target;
            match self.addons_answer.take().filter(|(to, ..)| *to == id && !password.is_empty()) {
                Some((to, wanted, picks)) => {
                    self.addon_picks = picks.clone();
                    self.load_picked_addons(&wanted);
                    self.addons_answer = Some((to, wanted, picks));
                }
                None if self.hold_join_for_addons(&target, &password) => return,
                None => {}
            }
        }
        self.begin_peer_now(target, password);
    }

    /// Only an addon that ships with Porthole is ticked for the player: one dropped in from elsewhere
    /// waits for the Addons window, where its powers are shown.
    #[cfg(feature = "addons")]
    fn bundled_addon(&self, name: &str) -> bool {
        self.addons.catalog().iter().any(|a| a.name == name && a.tier == "bundled")
    }

    /// Addons cannot change once in the lobby, so the ones its host uses are offered first. Known
    /// only from the lobby browser or a friend's rich presence; otherwise the lobby asks.
    #[cfg(feature = "addons")]
    fn hold_join_for_addons(&mut self, target: &SteamMode, password: &str) -> bool {
        let (lobby, host) = match target {
            SteamMode::JoinLobby { lobby_id } => (Some(*lobby_id), None),
            SteamMode::DirectConnect { steam_id } => (None, Some(*steam_id)),
        };
        let from_friend = self
            .friends
            .iter()
            .find(|f| host == Some(f.steam_id) || (lobby.is_some() && f.joinable_lobby == lobby))
            .and_then(|f| self.friend_addons.get(&f.steam_id));
        let from_browser = self
            .lobbies
            .iter()
            .chain(self.favourite_live.values())
            .find(|e| host == Some(e.owner_id) || lobby == Some(e.lobby_id))
            .map(|e| &e.addons);
        let Some(list) = from_friend.or(from_browser).filter(|l| !l.is_empty()) else {
            return false;
        };
        let wanted: Vec<LobbyAddon> = parse_lobby_addons(list).into_iter().filter(|a| a.role != "unnecessary").collect();
        let unmet = self.unmet_in(&wanted);
        let needed = unmet.iter().any(|u| u.enforced);
        self.addon_picks = unmet.into_iter().filter(|u| u.can_enable && self.bundled_addon(&u.name)).map(|u| u.name).collect();
        // One that is already on is asked about too: it would act in the lobby the moment it starts.
        let on: Vec<String> = wanted.iter().map(|a| a.name.clone()).filter(|n| self.addon_running(n)).collect();
        self.addon_picks.extend(on);
        // One the host needs is asked about even when nothing can be ticked: no join without it.
        if self.addon_picks.is_empty() && !needed {
            return false;
        }
        self.join_after_addons = Some((target.clone(), password.to_owned(), wanted));
        self.open_popup(Popup::AddonsBeforeJoin);
        true
    }

    /// The ticked ones of `wanted` go on for this lobby only; the rest are not asked about again
    /// in it, unless the host requires them.
    #[cfg(feature = "addons")]
    fn load_picked_addons(&mut self, wanted: &[LobbyAddon]) {
        self.addons_chosen_before_join = wanted.iter().map(|a| a.name.clone()).collect();
        let on: Vec<String> = wanted.iter().map(|a| a.name.clone()).filter(|n| self.addon_running(n)).collect();
        for name in on {
            if self.addon_picks.contains(&name) {
                self.addons_approved.insert(name);
            } else if !self.addons_approved.contains(&name) {
                self.addons_declined.insert(name);
            }
        }
        let can: BTreeSet<String> = self.unmet_in(wanted).into_iter().filter(|u| u.can_enable).map(|u| u.name).collect();
        let picked: Vec<String> = self.addon_picks.intersection(&can).cloned().collect();
        if !picked.is_empty() {
            crate::logbook::line(&format!("addons on for this lobby only: {}", picked.join(", ")));
            self.addons_approved.extend(picked.iter().cloned());
            self.lobby_only_addons.extend(picked);
            self.reload_addons();
        }
    }

    /// A lobby that ends (not a reconnect or a rejoin) turns its lobby-only addons off again.
    fn end_addon_session(&mut self) {
        #[cfg(feature = "addons")]
        if self.role != Role::Idle && self.reconnect_attempt == 0 && self.rejoin_with_addons.is_none() && self.rejoin_for_switches.is_none() && !self.lobby_only_addons.is_empty() {
            crate::logbook::line("left the lobby: its lobby-only addons go off");
            self.lobby_only_addons.clear();
            self.reload_addons();
            return;
        }
        self.addons.on_session_end();
    }

    fn begin_peer_now(&mut self, target: SteamMode, password: String) {
        self.relay_tried.clear();
        self.route_proven.clear();
        self.route_asking = None;
        self.route_asked.clear();
        self.relay_via = None;
        self.redirect_via = None;
        self.relay_join_wanted = false;
        self.relay_consent = false;
        self.route_declined.clear();
        self.route_probed.clear();
        self.begin_peer_inner(target, password, false);
    }

    /// Best estimated round trip first, each candidate once; false when nobody is left to try.
    fn try_relay_join(&mut self) -> bool {
        let host = self
            .joined_host
            .or_else(|| self.members.values().find(|m| m.is_owner && !m.is_you).map(|m| m.steam_id))
            .or_else(|| self.redirect_via.map(|(host, _)| host));
        let Some(host) = host else { return false };
        let Some(target) = self.pending_join.clone() else { return false };
        let candidates: Vec<u64> = self
            .members
            .values()
            // Steam cannot say who a player without an account is: never picked for the user,
            // only by the user (a `peer:` join through them, or Route through).
            .filter(|m| m.relays && !m.is_you && m.steam_id != host && !self.relay_tried.contains(&m.steam_id))
            .filter(|m| !porthole_steam::transport::is_game_server(m.steam_id))
            .map(|m| m.steam_id)
            .chain(self.redirect_via.filter(|(h, via)| self.redirect_carries && *h == host && !self.relay_tried.contains(via)).map(|(_, via)| via))
            .collect();
        if candidates.is_empty() {
            return false;
        }
        // The failed direct try already spent part of the attempt's time; each candidate gets its own.
        if self.reconnect_attempt > 0 {
            self.reconnect_deadline = Some(std::time::Instant::now() + RECONNECT_ATTEMPT_LIMIT);
        }
        let fresh = self
            .relay_ranking
            .as_ref()
            .filter(|(at, h, ..)| *h == host && at.elapsed() < RELAY_RANKING_FRESH)
            .map(|(_, _, _, ranked)| ranked.clone())
            // A game-server login has no ping data to rank by, and nothing would answer.
            .or_else(|| self.anonymous.then(Vec::new));
        let Some(ranked) = fresh else {
            self.relay_join_wanted = true;
            self.send(Command::RankRelays { host, candidates });
            return true;
        };
        // Best estimate first; a candidate Steam could not place goes last rather than nowhere.
        let via = ranked
            .iter()
            .map(|(id, ..)| *id)
            .chain(candidates.iter().copied())
            .find(|id| candidates.contains(id));
        let Some(via) = via else { return false };
        if !self.route_proven.contains(&via) {
            // Dialed as if it were the host: its answer says whether it has the host or lost it too.
            crate::logbook::line(&format!("host unreachable, asking member {via} whether it reaches the host"));
            self.route_asking = Some(via);
            self.route_asked.insert(via);
            let reconnecting = self.reconnect_attempt > 0;
            // The join stays the one to the host: its target and password come back after the dial.
            let password = self.join_password.clone();
            self.begin_peer_inner(SteamMode::DirectConnect { steam_id: via }, String::new(), reconnecting);
            self.pending_join = Some(target);
            self.join_password = password;
            self.join_answer_by = Some(std::time::Instant::now() + ROUTE_ASK_WAIT);
            return true;
        }
        if !self.relay_consent {
            let via_ms = ranked.iter().find(|(id, ..)| *id == via).map_or(0, |(_, a, b)| if *a >= 0 && *b >= 0 { (a + b) as u32 } else { 0 });
            self.open_popup(Popup::RouteSuggest { via, now_ms: 0, via_ms });
            return true;
        }
        self.relay_tried.insert(via);
        // From here its link is our way to the host.
        self.route_asked.remove(&via);
        crate::logbook::line(&format!("host unreachable, joining through member {via}"));
        self.relay_via = Some((host, via));
        let reconnecting = self.reconnect_attempt > 0;
        self.begin_peer_inner(target, self.join_password.clone(), reconnecting);
        // A member that never passes the join on would hold it for the whole first wait.
        if !reconnecting {
            self.join_answer_by = Some(std::time::Instant::now() + RELAY_JOIN_WAIT);
        }
        true
    }

    /// A member outside our Steam lobby (a code join) gets no lobby update to bring its avatar.
    fn look_up_missing_avatars(&mut self) {
        let ids: Vec<u64> = self
            .members
            .values()
            .filter(|m| !m.is_you && m.avatar.is_none() && !porthole_steam::transport::is_game_server(m.steam_id))
            .map(|m| m.steam_id)
            .filter(|id| !self.avatars_asked.contains(id))
            .collect();
        if !ids.is_empty() {
            self.avatars_asked.extend(ids.iter().copied());
            self.send(Command::LookUpAvatars(ids));
        }
    }

    /// For members who joined without Steam and cannot look avatars up.
    fn forward_avatars(&mut self) {
        if self.role != Role::Hosting {
            return;
        }
        let mut faces: Vec<(u64, std::sync::Arc<Vec<u8>>)> =
            self.members.values().filter_map(|m| m.avatar_rgba.clone().map(|a| (m.steam_id, a))).collect();
        if let (Some(me), Some(own)) = (self.steam_id, self.own_avatar_rgba.clone()) {
            faces.push((me, own));
        }
        for (member, rgba) in faces {
            if self.avatars_forwarded.insert(member) {
                self.send(Command::SetAvatar { member, rgba: rgba.as_ref().clone() });
            }
        }
    }

    fn record_history(&mut self) {
        let fine = self.popup == Popup::Diagnostics;
        let at = history::now();
        self.history.prune(at);
        let from_me = self.lan_ping_mode();
        let ids: Vec<u64> = self.members.values().filter(|m| !m.is_you).map(|m| m.steam_id).collect();
        for id in ids {
            let own = self.members.get(&id).filter(|m| m.has_link && !m.connecting).cloned();
            let sample = match own {
                Some(m) => history::Sample {
                    at,
                    ping_ms: self.member_ping(id, from_me).unwrap_or(m.ping_ms),
                    loss_up: Some((1.0 - m.quality_remote).clamp(0.0, 1.0) * 100.0),
                    loss_down: Some((1.0 - m.quality).clamp(0.0, 1.0) * 100.0),
                    up_bps: Some(m.up_bps),
                    down_bps: Some(m.down_bps),
                },
                None => match self.member_ping(id, from_me) {
                    Some(ping_ms) => history::Sample { at, ping_ms, loss_up: None, loss_down: None, up_bps: None, down_bps: None },
                    None => continue,
                },
            };
            self.history.record(id, sample, fine);
        }
    }

    /// With the Virtual LAN tab open, pings are from this PC; otherwise from the host.
    pub(super) fn lan_ping_mode(&self) -> bool {
        let sections = self.sharing_sections();
        self.sharing_selected(&sections).is_some_and(|s| s.id.starts_with(&format!("{VLAN_ADDON}/")))
    }

    /// `from_me`: summed along our route; otherwise the host's own link.
    pub(super) fn member_ping(&self, target: u64, from_me: bool) -> Option<i32> {
        let me = self.steam_id?;
        let host = match self.role {
            Role::Hosting => me,
            Role::Joined => self.joined_host?,
            Role::Idle => return None,
        };
        if target == me {
            return None;
        }
        if from_me || target == host || me == host {
            if let Some(m) = self.members.get(&target).filter(|m| m.has_link && !m.connecting) {
                return Some(m.ping_ms);
            }
            let hops = route::route(&self.graph, me, host, &self.member_via, target);
            return hops.iter().try_fold(0i32, |sum, h| h.ms.filter(|_| !h.unknown).map(|ms| sum + i32::from(ms)));
        }
        let hops = route::route(&self.graph, host, host, &HashMap::new(), target);
        hops.iter().try_fold(0i32, |sum, h| h.ms.filter(|_| !h.unknown).map(|ms| sum + i32::from(ms)))
    }

    fn note_join(&mut self, id: u64) {
        if !self.join_order.contains_key(&id) {
            self.join_seq += 1;
            self.join_order.insert(id, self.join_seq);
        }
    }

    pub(super) fn members_in_order(&self) -> Vec<&Member> {
        let mut list: Vec<&Member> = self.members.values().collect();
        list.sort_by_key(|m| (!m.is_owner, self.join_order.get(&m.steam_id).copied().unwrap_or(u64::MAX), m.steam_id));
        list
    }

    fn is_friend(&self, id: u64) -> bool {
        self.friends.iter().any(|f| f.steam_id == id)
    }

    fn carries_us(&self, id: u64, rule: u8) -> bool {
        match rule {
            porthole_core::protocol::RELAY_ANYONE => true,
            porthole_core::protocol::RELAY_FRIENDS => self.is_friend(id),
            _ => false,
        }
    }

    fn apply_route_never(&mut self) {
        if std::mem::take(&mut self.route_never) && matches!(self.popup, Popup::RouteSuggest { now_ms, .. } if now_ms > 0) {
            self.config.suggest_routes = false;
            self.config.save();
        }
    }

    /// Jittery or busy links read high for reasons a detour does not fix, so they are skipped.
    fn suggest_route(&mut self) {
        if !self.config.suggest_routes {
            return;
        }
        let Some(host) = self.joined_host else { return };
        if self.role != Role::Joined || self.popup != Popup::None || self.route_move.is_some() || self.member_via.contains_key(&host) {
            self.route_streak = None;
            return;
        }
        let steady = |m: &Member| m.has_link && !m.connecting && m.jitter_ms <= ROUTE_JITTER_MS;
        let Some(now) = self
            .members
            .get(&host)
            .filter(|m| steady(m) && m.up_bps + m.down_bps < ROUTE_BUSY_BPS)
            .map(|m| m.ping_ms + crate::config::test_host_ping_ms())
        else {
            self.route_streak = None;
            return;
        };
        if now < ROUTE_SLOW_MS {
            self.route_streak = None;
            return;
        }
        let mut best: Option<(u64, i32)> = None;
        let mut probe = Vec::new();
        let offered = |m: &&Member| m.relays && !m.is_you && m.steam_id != host && !porthole_steam::transport::is_game_server(m.steam_id);
        for m in self.members.values().filter(offered).filter(|m| !self.route_declined.contains(&m.steam_id)) {
            let Some(onward) = route::link_ms(&self.graph, m.steam_id, host) else { continue };
            if !m.has_link || m.connecting {
                if !self.route_probed.contains(&m.steam_id) {
                    probe.push(m.steam_id);
                }
                continue;
            }
            if !steady(m) {
                continue;
            }
            let total = m.ping_ms + i32::from(onward);
            if best.is_none_or(|(_, b)| total < b) {
                best = Some((m.steam_id, total));
            }
        }
        for id in probe {
            self.route_probed.insert(id);
            self.send(Command::ProbeMember(id));
        }
        let Some((via, total)) = best.filter(|(_, total)| total + ROUTE_GAIN_MS <= now && total * 10 <= now * 7) else {
            self.route_streak = None;
            return;
        };
        let streak = match self.route_streak {
            Some((id, n)) if id == via => n + 1,
            _ => 1,
        };
        self.route_streak = Some((via, streak));
        if streak >= ROUTE_STREAK {
            self.route_streak = None;
            crate::logbook::line(&format!("route: {via} would be about {total} ms against {now} ms direct; asking"));
            self.open_popup(Popup::RouteSuggest { via, now_ms: now as u32, via_ms: total as u32 });
        }
    }

    fn member_link_hop(&self, target: u64) -> Option<route::Hop> {
        if self.role != Role::Joined || !self.member_links.contains(&target) {
            return None;
        }
        let m = self.members.get(&target).filter(|m| m.has_link)?;
        let relay = m.relayed.then(|| m.relay_location.clone().unwrap_or_else(|| "relay".to_owned()));
        Some(route::Hop { member: target, pops: Vec::new(), ms: u16::try_from(m.ping_ms).ok(), unknown: false, relay })
    }

    pub(super) fn route_hops(&self, target: u64) -> Vec<route::Hop> {
        if let Some(hop) = self.member_link_hop(target) {
            return vec![hop];
        }
        let Some(me) = self.steam_id else { return Vec::new() };
        let host = match self.role {
            Role::Hosting => me,
            Role::Joined => match self.joined_host {
                Some(h) => h,
                None => return Vec::new(),
            },
            Role::Idle => return Vec::new(),
        };
        let mut hops = route::route(&self.graph, me, host, &self.member_via, target);
        if let (Some(first), Some(own)) = (hops.first_mut(), self.first_hop(target)) {
            *first = own;
        }
        hops
    }

    pub(super) fn first_hop(&self, target: u64) -> Option<route::Hop> {
        if let Some(hop) = self.member_link_hop(target) {
            return Some(hop);
        }
        let me = self.steam_id?;
        let host = match self.role {
            Role::Hosting => me,
            Role::Joined => self.joined_host?,
            Role::Idle => return None,
        };
        let mut hop = route::route(&self.graph, me, host, &self.member_via, target).into_iter().next()?;
        // Our own link knows better than the graph whether it is relayed and where.
        if let Some(m) = self.members.get(&hop.member).filter(|m| m.has_link) {
            if !m.relayed {
                hop.pops.clear();
            } else if hop.pops.is_empty() {
                hop.relay = Some(m.relay_location.clone().unwrap_or_else(|| "relay".to_owned()));
            }
            hop.ms = u16::try_from(m.ping_ms).ok();
            hop.unknown = false;
        }
        Some(hop)
    }

    pub(super) fn first_hop_line(&self, target: u64) -> Option<String> {
        let hop = self.first_hop(target)?;
        let name = self.members.get(&hop.member).map(|m| self.shown_name(hop.member, &m.name)).unwrap_or_else(|| hop.member.to_string());
        let how = if hop.unknown {
            tr("route_hop_unknown").to_string()
        } else {
            match hop.places().as_slice() {
                [] => tr("route_hop_direct").to_string(),
                [a] => tr("route_hop_relay").replace("{city}", a),
                [a, b, ..] => tr("route_hop_relays").replace("{a}", a).replace("{b}", b),
            }
        };
        let ms = hop.ms.filter(|ms| *ms > 0).map(|ms| format!(", {ms} ms")).unwrap_or_default();
        let mut line = format!("{} \u{2192} {name}: {how}{ms}", tr("route_you"));
        if hop.member != target {
            let onward = self.members.get(&target).map(|m| self.shown_name(target, &m.name)).unwrap_or_else(|| target.to_string());
            line.push_str(&format!(" \u{2192} \u{2026} {onward}"));
        }
        Some(line)
    }

    pub(super) fn diagnostics_text(&self) -> String {
        let c = &self.config;
        let now = history::now() as u64;
        let mut out = vec![
            format!("Porthole {} ({} {})", self.own_version, std::env::consts::OS, std::env::consts::ARCH),
            format!("time {} UTC", utc_stamp(now)),
            format!(
                "role {:?}, {} members, ping {}, anonymous {}",
                self.role,
                self.members.len(),
                if self.lan_ping_mode() { "from me (virtual LAN)" } else { "from the host (ports)" },
                self.anonymous
            ),
            format!(
                "me {}, host {}, via {}",
                self.steam_id.map_or("?".into(), |id| id.to_string()),
                self.joined_host.map_or("-".into(), |id| id.to_string()),
                self.joined_host.and_then(|h| self.member_via.get(&h)).map_or("-".into(), |id| id.to_string())
            ),
            format!(
                "relay mode {:?}, location {}, group packets {}, up cap {} kbps, down cap {} kbps, hold {} s",
                c.relay_mode,
                if c.relay_cluster.trim().is_empty() { "automatic" } else { c.relay_cluster.trim() },
                c.group_packets,
                c.upload_limit_kbps,
                c.download_limit_kbps,
                c.reconnect_hold_secs
            ),
            format!("others may connect through me: {:?}", c.relay_through_me),
        ];
        let lan = self.lan_ping_mode();
        for m in self.members.values().filter(|m| !m.is_you) {
            let mut line = format!("{} ({})", self.shown_name(m.steam_id, &m.name), m.steam_id);
            if m.is_owner {
                line.push_str(" host");
            }
            match self.member_ping(m.steam_id, lan) {
                Some(ms) => line.push_str(&format!(": {ms} ms")),
                None => line.push_str(": ? ms"),
            }
            if m.has_link {
                line.push_str(&format!(
                    " \u{b1}{:.0}, loss up {:.0}% down {:.0}%, up {} B/s, down {} B/s, {}",
                    m.jitter_ms,
                    (1.0 - m.quality_remote).clamp(0.0, 1.0) * 100.0,
                    (1.0 - m.quality).clamp(0.0, 1.0) * 100.0,
                    m.up_bps,
                    m.down_bps,
                    if m.relayed { format!("relay {} {} ms", m.relay_location.as_deref().unwrap_or("?"), m.relay_ping_ms) } else { "direct".into() }
                ));
            }
            if let Some(hop) = self.first_hop_line(m.steam_id) {
                line.push_str(&format!("; {hop}"));
            }
            out.push(line);
        }
        let marks: Vec<String> = self
            .history
            .marks()
            .map(|(at, mark)| format!("{} {}", if *mark == history::Mark::Joined { "joined" } else { "left" }, utc_stamp(*at as u64)))
            .collect();
        if !marks.is_empty() {
            out.push(marks.join(", "));
        }
        out.join("\n")
    }

    fn relay_chain_text(&self) -> Option<String> {
        let host = self.joined_host?;
        self.member_via.get(&host)?;
        self.first_hop_line(host)
    }

    fn host_relay_name(&self) -> Option<String> {
        let host = self.joined_host?;
        let via = self.member_via.get(&host)?;
        Some(self.members.get(via).map(|m| self.shown_name(*via, &m.name)).unwrap_or_else(|| via.to_string()))
    }

    /// `reconnecting` keeps the status and modal steady across a re-join and carries the remembered
    /// host and approved ports through reset_session.
    fn begin_peer_inner(&mut self, target: SteamMode, password: String, reconnecting: bool) {
        // Diagnostic: lets a failed join be compared with the host's lobby id logged on LobbyReady.
        match &target {
            // Split into high (universe/type/instance) and low (account) halves to match the host's 'lobby ready' line.
            SteamMode::JoinLobby { lobby_id } => crate::logbook::line(&format!(
                "connecting to lobby hi={:#x} acct={:#010x}",
                lobby_id >> 32,
                lobby_id & 0xFFFF_FFFF
            )),
            SteamMode::DirectConnect { steam_id } => {
                let why = if reconnecting { "automatic: reconnecting to host" } else { "connecting to host" };
                crate::logbook::line(&format!("{why} {steam_id}"))
            }
        }
        let keep_modal = reconnecting && self.popup == Popup::Reconnecting;
        let carry = reconnecting.then(|| {
            (
                self.joined_host,
                self.host_cosmetics,
                std::mem::take(&mut self.reapprove),
                std::mem::take(&mut self.session_approved),
                self.reconnect_since,
                self.retry_cooldown_until,
                // The host still honours them: the list and its uninvite buttons stay.
                std::mem::take(&mut self.invited_friends),
            )
        });
        self.reset_session();
        self.role = Role::Joined;
        let (allowed, refused) = (self.addons_approved.clone(), self.addons_declined.clone());
        self.addon_gate().guard(&allowed, &refused);
        if let Some((host, cosmetics, reapprove, session_approved, since, cooldown, invited)) = carry {
            self.invited_friends = invited;
            self.joined_host = host;
            self.host_cosmetics = cosmetics;
            self.reapprove = reapprove;
            self.session_approved = session_approved;
            self.reconnect_since = since;
            self.retry_cooldown_until = cooldown;
        }
        if reconnecting {
            self.status = Status::Reconnecting;
            if keep_modal {
                self.open_popup(Popup::Reconnecting);
            }
        } else {
            self.status = Status::Starting;
            self.popup = Popup::None;
            self.join_answer_by = Some(std::time::Instant::now() + JOIN_ANSWER_WAIT);
            self.admitted = false;
            self.flaps = (0, None);
        }
        self.pending_join = Some(target.clone());
        self.join_password = password.clone();
        let relay = self.relay_via.take();
        self.addons.new_session();
        self.send(Command::StartPeer {
            target,
            auto_approve: self.config.auto_approve,
            auto_approve_ports: self.config.auto_approve_set(),
            bind: self.config.bind_address.clone(),
            // Auto-approved UDP ports must bind the broadcast interface or the game never hears LAN discovery.
            broadcast_bind: self.should_auto_broadcast().then(|| {
                self.config
                    .broadcast_bind
                    .trim()
                    .parse::<std::net::IpAddr>()
                    .ok()
                    .filter(|a| !a.is_loopback())
                    .unwrap_or_else(|| std::net::Ipv4Addr::UNSPECIFIED.into())
            }),
            password,
            show_game: self.config.show_game_in_presence,
            // Sent after HelloAck so our badge reaches everyone via the roster (a direct join is off any Steam lobby).
            cosmetics: porthole_core::protocol::Cosmetics {
                flags: self.supporter_flags(),
                since: self.supporter_broadcast_since().unwrap_or(0),
                banner: self.config.supporter_banner_style,
                frame: self.config.supporter_frame_style,
                name: self.config.supporter_name_style,
                badge: self.worn_badge(),
                tint: self.config.supporter_banner_tint,
            },
            // Self-test inconclusive: let the core probe each UDP port itself rather than leaving broadcast off.
            relay,
            broadcast_probe_addr: (self.config.broadcast_mode
                == config::BroadcastMode::WhenPossible
                && !self.should_auto_broadcast())
            .then(crate::firewall::lan_broadcast)
            .flatten(),
        });
    }

    // Lifecycle, ports and refusals only; the share code is never written.
    fn log_event(update: &Update) {
        let s = match update {
            Update::SteamId(id) => format!("steam id {id}"),
            Update::LobbyReady { lobby_id, visibility, .. } => format!(
                "lobby ready hi={:#x} acct={:#010x} ({visibility:?})",
                lobby_id >> 32,
                lobby_id & 0xFFFF_FFFF
            ),
            Update::Error(e) => format!("error: {e}"),
            Update::SteamMissing => "steam missing".to_string(),
            Update::Stopped => "session stopped".to_string(),
            Update::JoinRequested { .. } => "join requested".to_string(),
            Update::State(ev) => match ev {
                StateEvent::PeerConnected(_)
                | StateEvent::PeerDisconnected(..)
                | StateEvent::Ready(_)
                | StateEvent::PortOffered { .. }
                | StateEvent::PortWithdrawn { .. }
                | StateEvent::ApprovalRequired { .. }
                | StateEvent::PortReady { .. }
                | StateEvent::PortBindFailed { .. }
                | StateEvent::PortBroadcastFallback { .. }
                | StateEvent::PortAccepted { .. }
                | StateEvent::PortRejected { .. }
                | StateEvent::BackendUnreachable { .. }
                | StateEvent::Denied { .. }
                | StateEvent::PasswordRequired { .. }
                | StateEvent::ProtocolViolation { .. } => format!("{ev:?}"),
                _ => return,
            },
            _ => return,
        };
        crate::logbook::line(&s);
    }

    // Action names only, never payloads (typed text, passwords, chat); pure UI noise is skipped.
    fn log_msg(msg: &Message) {
        let name = match msg {
            Message::OpenJoin => "open join",
            Message::OpenDetect => "open detect",
            Message::OpenFriends => "open friends",
            Message::OpenBanned => "open banned",
            Message::OpenSessionApprovals => "open session approvals",
            Message::ForgetApproval(..) => "forget approval",
            Message::ForgetAllApprovals => "forget all approvals",
            Message::SessionApprovalsToggled(_) => "session approvals toggled",
            Message::OpenProfile(_) => "open profile",
            Message::OpenRemap(..) => "open remap",
            Message::OpenHelp => "open help",
            Message::OpenCredits => "open credits",
            Message::OpenAppearance => "open appearance",
            Message::OpenDlc(_) => "open dlc page",
            Message::BannerStyleChosen(_) => "banner style chosen",
            Message::FrameStyleChosen(_) => "frame style chosen",
            Message::OpenIssueReport => "open issue report",
            Message::OpenLobbyConfig => "open lobby config",
            Message::OpenLobbyAddons => "open addons from lobby",
            Message::LobbyCfgGameChanged(_) => "lobby config game changed",
            Message::LobbyCfgPasswordChanged(_) => "lobby config password changed",
            Message::LobbyCfgMaxPlayersChanged(_) => "lobby config max players changed",
            Message::LobbyCfgVisibilityChanged(_) => "lobby config visibility changed",
            Message::SaveLobbyConfig => "save lobby config",
            Message::HelpTab(_) => "help tab",
            Message::OpenHelpTab(_) => "open help tab",
            Message::OpenVlanOffer => "open virtual lan offer",
            Message::ClosePopup => "close popup",
            Message::Redial => "reconnect",
            Message::PopupBack => "popup back",
            Message::ConfirmPorts => "confirm ports",
            Message::JoinFriendDirect(_) => "join friend direct",
            Message::InviteFriend(_) => "invite friend",
            Message::ToggleFavourite(_) => "toggle favourite",
            Message::DetectSearch(_) => "detect search",
            Message::AddDetected { .. } => "add detected port",
            Message::RemoveDetected { .. } => "remove detected port",
            Message::AddProcessPorts { .. } => "add process ports",
            Message::RemoveProcessPorts { .. } => "remove process ports",
            Message::AddPort => "add port",
            Message::ExportLobby => "export lobby",
            Message::RemovePortGroup { .. } => "remove port group",
            Message::NewProtoChanged(_) => "proto field changed",
            Message::NewHostChanged(_) => "host field changed",
            Message::NewPortChanged(_) => "port field changed",
            Message::PresetNameChanged(_) => "preset name field changed",
            Message::SavePreset => "save preset",
            Message::LoadPreset(_) => "load preset",
            Message::DeletePreset(_) => "delete preset",
            Message::HostPasswordChanged(_) => "host password field changed",
            Message::RateLimitChanged(..) => "rate limit changed",
            Message::ClearLobbyDefaults => "clear lobby defaults",
            Message::NewHostGameChanged(_) => "host game field changed",
            Message::JoinChanged(_) => "join field changed",
            Message::FriendSearchChanged(_) => "friend search changed",
            Message::JoinPasswordChanged(_) => "join password field changed",
            Message::SubmitJoinPassword => "submit join password",
            Message::StartHost => "start host",
            Message::StartJoin => "start join",
            Message::Stop => "stop",
            Message::OpenMemberActions(_) => "open member actions",
            Message::ConfirmMemberModeration(_, MemberModeration::Kick) => "kick",
            Message::ConfirmMemberModeration(_, MemberModeration::Ban) => "ban",
            Message::Unban(_) => "unban",
            Message::ChatChanged(_) => "chat field changed",
            Message::ChatAction(_, _) => "chat action",
            Message::SendChat => "send chat",
            Message::Approve(..) => "approve port",
            Message::ApproveAll => "approve all ports",
            Message::Revoke(..) => "revoke port",
            Message::PortRemapChanged(..) => "remap field changed",
            Message::RetryPort(..) => "retry port",
            Message::ConfirmRemap => "confirm remap",
            Message::SendIssueReport => "send issue report",
            Message::OpenIssueOnGithub => "open issue on github",
            Message::IssueNoteAction(_) => "issue note action",
            Message::IssueReportSent(_) => "issue report sent",
            Message::IssueIncludeLogsToggled(_) => "issue include logs toggled",
            Message::IssueIncludeSteamLogsToggled(_) => "issue include steam logs toggled",
            Message::LogsShowPrevToggled(_) => "logs show prev toggled",
            Message::CopyLog => "copy log",
            Message::ToggleReveal(_) => "toggle reveal",
            Message::ToggleTempShareCode(_) => "toggle temp share code",
            Message::RefreshTempCode => "refresh temp share code",
            Message::OpenSupporterStore | Message::OpenSupporterSteam | Message::OpenSupporterBrowser => {
                "supporter action"
            }
            Message::OpenDiscord | Message::OpenDiscordBrowser => "discord action",
            Message::HomeHost => "home choice",
            Message::Rejoin(_) => "rejoin",
            Message::GoAnonymous => "go anonymous",
            #[cfg(not(feature = "steam-edition"))]
            Message::ReleaseUpdate(_) => "release update",
            Message::NewsLoaded(_) => "news loaded",
            Message::OpenNews(_) | Message::OpenAllNews => "open news",
            Message::OpenDiagnostics(_) | Message::DiagnosticsSelect(_) => "diagnostics",
            Message::RouteThrough(_) => "route through",
            Message::AskRouteThrough(_) => "ask route through",
            Message::AcceptRouteSuggest => "accept route suggestion",
            Message::DeclineRouteSuggest => "decline route suggestion",
            Message::RouteSuggestNeverToggled(_) => "route suggestion never toggled",
            Message::SuggestRoutesToggled(_) => "suggest routes toggled",
            Message::PadLayoutToggled(_) => "controller layout pin toggled",
            Message::PadPointerToggled(_) => "controller pointer toggled",
            Message::CopyDiagnostics => "copy diagnostics",
            Message::CopyFlatpakCommand => "copy flatpak command",
            Message::HostSettled => "host settled",
            Message::OpenFlatpakFix => "open flatpak fix",
            Message::GraphHover(_) => return,
            Message::OutsideSteamStartChanged(_) => "outside steam start changed",
            Message::UseSteam => "use steam",
            Message::OpenWithSteam => "open with steam",
            Message::UseSoftwareRendering => "use software rendering",
            Message::ShowReport => "show report",
            #[cfg(unix)]
            Message::SaveSnapshot => "save snapshot",
            Message::SendReport => "send report",
            Message::NeverReport => "never send reports",
            Message::ReportSent(true) => "report sent",
            Message::ReportSent(false) => "report not sent",
            Message::AnonNameInput(_) => "anonymous name input",
            Message::SaveAnonName => "save anonymous name",
            Message::ForgetRecent(_) => "forget recent host",
            Message::LanguageChanged(_) => "language changed",
            Message::RenderBackendChanged(_) => "render backend changed",
            Message::ResetSettings => "reset settings",
            Message::WindowCloseRequested(_) | Message::WindowCloseClicked => "window close requested",
            Message::QuitClicked => "quit clicked",
            Message::Quit => "quit",
            Message::ExitNow => "exit now",
            _ => return,
        };
        crate::logbook::line(name);
    }

    fn on_update(&mut self, update: Update) -> Task<Message> {
        Self::log_event(&update);
        match update {
            Update::SteamId(id) => self.steam_id = Some(id),
            Update::Account(account) => return self.signed_in(account),
            Update::OwnsDlc { supporter, since, halloween, neon, winter } => {
                let first = !self.ownership_known;
                self.ownership_known = true;
                let worn_before = {
                    let (t, c) = self.worn_theme();
                    (t.to_owned(), c.to_owned())
                };
                // Ownership latches on: the transport re-sends its startup value on every host/join.
                if (supporter && !self.owns_supporter) || (halloween && !self.owns_halloween) || (neon && !self.owns_neon) || (winter && !self.owns_winter) {
                    if supporter && !self.owns_supporter {
                        self.owns_supporter = true;
                        self.supporter_since = since;
                    }
                    self.owns_halloween |= halloween;
                    self.owns_neon |= neon;
                    self.owns_winter |= winter;
                    self.refresh_news();
                    self.send_supporter_cosmetics();
                }
                // A host or join can replay the transport's startup snapshot after a newer poll.
                if !self.anonymous {
                    pack_proof::save(self.config.account, self.owns_supporter, self.supporter_since, self.owns_halloween, self.owns_neon, self.owns_winter);
                }
                let (t, c) = self.worn_theme();
                if first || (t, c) != (worn_before.0.as_str(), worn_before.1.as_str()) {
                    return self.reapply_theme();
                }
            }
            Update::MemberAvatar { steam_id, avatar } => {
                if let Some(m) = self.members.get_mut(&steam_id)
                    && m.avatar.is_none()
                    && let Some(handle) = avatar_handle(avatar.clone())
                {
                    m.avatar = Some(handle);
                    m.avatar_rgba = Some(std::sync::Arc::new(avatar));
                    theme::forget_masked(steam_id);
                }
            }
            Update::OwnAvatar(bytes) => {
                if let Some(bytes) = bytes
                    && let Some(handle) = avatar_handle(bytes.clone())
                {
                    self.own_avatar = Some(handle);
                    self.own_avatar_rgba = Some(std::sync::Arc::new(bytes));
                    if let Some(me) = self.steam_id {
                        theme::forget_masked(me);
                    }
                    self.refresh_preview();
                }
            }
            Update::Language(code) => {
                self.detected_lang = i18n::Lang::from_steam(&code);
                if self.config.language.is_none() {
                    i18n::set_active(self.detected_lang);
                    // The addons loaded in the startup language, before Steam reported its own.
                    #[cfg(feature = "addons")]
                    self.addons.set_language(i18n::active().code());
                }
            }
            Update::LobbyReady { lobby_id, visibility, .. } => {
                // Joining the Steam lobby is not reaching the host: the host's own answer (Ready) is what
                // makes a player part of the session. Only a host is running once its lobby is up.
                if self.role == Role::Hosting && self.status != Status::Reconnecting {
                    self.status = Status::Running;
                }
                self.lobby_id = Some(lobby_id);
                if self.lobby_info_heard.is_none() {
                    self.lobby_visibility = Some(visibility);
                }
            }
            Update::SteamLink(up) => {
                crate::logbook::line(if up { "automatic: the connection to Steam is back" } else { "automatic: the connection to Steam dropped" });
                let text = i18n::tr(if up { "notice_steam_back" } else { "notice_steam_down" }).to_string();
                self.system_chat(text.clone());
                self.push_notice(if up { NoticeLevel::Info } else { NoticeLevel::Warn }, "steam", text);
            }
            Update::VisibilityChanged(visibility) if self.lobby_info_heard.is_none() => {
                // Re-gate the share-code display (hidden once invite-only).
                self.lobby_visibility = Some(visibility);
            }
            Update::VisibilityChanged(_) => {}
            Update::State(ev) => self.on_state(ev),
            Update::Error(e) => {
                // Mid-reconnect, a lobby that is full or rate-limited for now is one more failed attempt.
                let lasting = porthole_steam::transport::lasting_join_error(&e);
                if self.role == Role::Joined && self.reconnect_attempt > 0 && !lasting {
                    crate::logbook::line(&format!("reconnect attempt {} failed: {e}", self.reconnect_attempt));
                    self.reconnect_deadline = None;
                    self.reconnect_or_end(true, "err_host_closed");
                    return Task::none();
                }
                self.set_error(e);
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                // What runs behind the window stops with it, or a host would keep serving unseen.
                self.send(Command::Stop);
                self.reset_session();
                self.role = Role::Idle;
            }
            Update::LeftAnonymous => {
                ANONYMOUS_MODE.store(false, std::sync::atomic::Ordering::Relaxed);
                self.anonymous = false;
                self.steam_missing = false;
                self.outside_steam = false;
                // Steam reports what is owned now; the anonymous-mode proof no longer decides.
                (self.owns_supporter, self.owns_halloween, self.owns_neon, self.owns_winter, self.supporter_since) = (false, false, false, false, None);
                self.ownership_known = false;
                if self.popup == Popup::SteamChoice {
                    // Back to what it covered (the graphics-crash offer at boot), not to nothing.
                    self.popup = self.popup_back.pop().unwrap_or(Popup::None);
                }
                return self.reapply_theme();
            }
            Update::SteamStillMissing => {
                self.steam_missing = true;
                self.open_popup(Popup::SteamChoice);
            }
            Update::SteamMissing => {
                self.steam_missing = !self.anonymous;
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                self.reset_session();
                self.role = Role::Idle;
                if self.steam_missing {
                    self.open_popup(Popup::SteamChoice);
                }
            }
            Update::Stopped => {
                self.on_session_ended();
                #[cfg(feature = "addons")]
                {
                    // Out of the lobby, however it ended: what was switched inside it is done now.
                    let switched = std::mem::take(&mut self.addon_switches_waiting);
                    for (name, on) in &switched {
                        let bundled = self.addons.catalog().iter().any(|a| a.name == *name && a.tier == "bundled");
                        set_addon_enabled(name, bundled, *on);
                    }
                    if !switched.is_empty() {
                        crate::logbook::line(&format!("addons switched in the lobby now take effect: {}", switched.keys().cloned().collect::<Vec<_>>().join(", ")));
                        self.reload_addons();
                    }
                    if let Some((target, password)) = self.rejoin_for_switches.take() {
                        self.begin_peer_now(target, password);
                    } else if let Some((target, password, wanted)) = self.rejoin_with_addons.take() {
                        self.load_picked_addons(&wanted);
                        self.begin_peer_now(target, password);
                    }
                }
            }
            Update::Link {
                peer,
                up_bps,
                down_bps,
                ping_ms,
                jitter_ms,
                quality,
                quality_remote,
                connecting,
                relayed,
                relay_location,
                relay_ping_ms,
            } => {
                if let Some(m) = self.members.get_mut(&peer) {
                    // Never dropped, not even unfocused: the transport sends a link's figures only when they change.
                    {
                        let route_changed = m.connecting || !m.has_link || m.relayed != relayed || m.relay_location != relay_location;
                        if !connecting && route_changed {
                            let route = if relayed {
                                let loc = relay_location.as_deref().unwrap_or("relay");
                                if relay_ping_ms >= 0 {
                                    format!("relay {loc} {relay_ping_ms}ms")
                                } else {
                                    format!("relay {loc}")
                                }
                            } else {
                                "direct".to_string()
                            };
                            crate::logbook::line(&format!("peer {peer} link: {route}, ping {ping_ms}ms"));
                        }
                        m.up_bps = up_bps;
                        m.down_bps = down_bps;
                        m.ping_ms = ping_ms;
                        m.jitter_ms = jitter_ms;
                        m.quality = quality;
                        m.quality_remote = quality_remote;
                        m.has_link = true;
                        m.connecting = connecting;
                        m.relayed = relayed;
                        m.relay_location = relay_location;
                        m.relay_ping_ms = relay_ping_ms;
                        m.last_stat_at = std::time::Instant::now();
                    }
                }
            }
            Update::Member {
                steam_id,
                name,
                present,
                is_owner,
                is_you,
                supporter,
                supporter_frame,
                supporter_banner,
                supporter_name,
                supporter_since,
                banner_style,
                frame_style,
                name_style,
                badge_style,
                banner_tint,
                version,
                relays,
                addons,
                avatar,
            } => {
                let relays = match self.relay_rules.get(&steam_id) {
                    Some(rule) => self.carries_us(steam_id, *rule),
                    None => match relays {
                        porthole_steam::transport::RelayPolicy::Off => false,
                        porthole_steam::transport::RelayPolicy::Friends => self.is_friend(steam_id),
                        porthole_steam::transport::RelayPolicy::Anyone => true,
                    },
                };
                if present {
                    // In tunnel mode the roster owns membership: enrich a listed member, never add a Steam-only one.
                    if self.tunnel_lobby && !self.members.contains_key(&steam_id) {
                        return Task::none();
                    }
                    let is_new = !self.members.contains_key(&steam_id);
                    // Roster cosmetics are authoritative: a direct-joined peer has no Steam member data.
                    let tunnel_cos = self.roster_cosmetics.get(&steam_id).copied();
                    let tunnel_version = self.tunnel_versions.get(&steam_id).cloned();
                    let avatar_rgba = avatar.as_ref().map(|bytes| std::sync::Arc::new(bytes.clone()));
                    let handle = avatar.and_then(avatar_handle);
                    self.note_join(steam_id);
                    let entry = self.members.entry(steam_id).or_insert(Member {
                        steam_id,
                        name: name.clone(),
                        is_owner,
                        is_you,
                        supporter,
                        supporter_frame,
                        supporter_banner,
                        supporter_name,
                        supporter_since,
                        banner_style,
                        frame_style,
                        name_style,
                        badge_style,
                        banner_tint,
                        version: version.clone(),
                        relays,
                        addons: addons.clone(),
                        up_bps: 0,
                        down_bps: 0,
                        ping_ms: 0,
                        jitter_ms: 0.0,
                        quality: 1.0,
                        quality_remote: 1.0,
                        has_link: false,
                        connecting: false,
                        relayed: false,
                        relay_location: None,
                        relay_ping_ms: -1,
                        avatar: None,
                        avatar_rgba: None,
                        first_present: std::time::Instant::now(),
                        last_stat_at: std::time::Instant::now(),
                    });
                    // Steam has no name for a login without Steam and hands back its id; keep the one
                    // the roster brought, or its "left" would read as a number.
                    if !name_is_placeholder(&name, steam_id) || entry.name.is_empty() {
                        entry.name = name.clone();
                    }
                    entry.is_owner = is_owner;
                    entry.is_you = is_you;
                    entry.addons = self.tunnel_addons.get(&steam_id).cloned().unwrap_or(addons);
                    match tunnel_cos {
                        Some(c) => {
                            entry.supporter = c.flags & SUP_BADGE != 0;
                            entry.supporter_frame = c.flags & SUP_FRAME != 0;
                            entry.supporter_name = c.flags & SUP_NAME != 0;
                            entry.supporter_banner = c.flags & SUP_BANNER != 0;
                            entry.supporter_since = (c.since != 0).then_some(c.since);
                            entry.banner_style = c.banner;
                            entry.frame_style = c.frame;
                            entry.name_style = c.name;
                            entry.badge_style = c.badge;
                            entry.banner_tint = c.tint;
                        }
                        None => {
                            entry.supporter = supporter;
                            entry.supporter_frame = supporter_frame;
                            entry.supporter_banner = supporter_banner;
                            entry.supporter_name = supporter_name;
                            entry.supporter_since = supporter_since;
                            entry.banner_style = banner_style;
                            entry.frame_style = frame_style;
                            entry.name_style = name_style;
                            entry.badge_style = badge_style;
                            entry.banner_tint = banner_tint;
                        }
                    }
                    entry.version = version.or(tunnel_version);
                    entry.relays = relays;
                    if handle.is_some() {
                        entry.avatar = handle;
                        entry.avatar_rgba = avatar_rgba;
                        theme::forget_masked(steam_id);
                    }
                    if is_new && !is_you {
                        // Defer the 'joined' line until the persona loads, so chat never shows a raw id.
                        if name_is_placeholder(&name, steam_id) {
                            self.deferred_joins.insert(steam_id);
                        } else {
                            self.member_chat("chat_joined", steam_id, &name);
                        }
                    } else if !is_you
                        && self.deferred_joins.contains(&steam_id)
                        && !name_is_placeholder(&name, steam_id)
                    {
                        // Announce a deferred join now that its persona loaded.
                        self.deferred_joins.remove(&steam_id);
                        self.member_chat("chat_joined", steam_id, &name);
                    }
                    self.maybe_kick_addon(steam_id);
                    // In tunnel mode a stale Steam owner/supporter (after an ownership migration) never overrides the tunnel.
                    self.reconcile_host_badges();
                } else if !self.tunnel_lobby {
                    // Departures come from the roster in tunnel mode; only the Steam path removes here.
                    self.join_order.remove(&steam_id);
                    if let Some(m) = self.members.remove(&steam_id) {
                        self.addon_kicked.remove(&steam_id);
                        // If we never announced the join (its name was still pending), skip "left" too.
                        if !self.deferred_joins.remove(&steam_id) {
                            self.member_left_chat(steam_id, &m.name);
                        }
                    }
                }
            }
            Update::MoveFailed => {
                if let Some(m) = self.route_move.as_mut() {
                    m.outcome = Some((false, std::time::Instant::now()));
                }
            }
            Update::MoveRefused { via } => {
                self.route_move = None;
                if self.role == Role::Joined
                    && let (Some(host), Some(_)) = (self.joined_host, self.pending_join.as_ref())
                {
                    // Asked from a working session, so the new path failing retries like a dropped link,
                    // and the member that carried us is a candidate again.
                    self.relay_tried.clear();
                    self.relay_via = via.map(|v| (host, v));
                    self.reconnect_or_end(true, "err_host_closed");
                }
            }
            Update::Via { member, via } if Some(member) == self.joined_host && self.route_move.is_some_and(|m| m.outcome.is_none()) => {
                match via {
                    Some(v) => {
                        self.member_via.insert(member, v);
                    }
                    None => {
                        self.member_via.remove(&member);
                    }
                }
                if let Some(m) = self.route_move.as_mut() {
                    m.outcome = Some((true, std::time::Instant::now()));
                }
            }
            Update::Via { member, via } => match via {
                Some(v) => {
                    self.member_via.insert(member, v);
                }
                None => {
                    self.member_via.remove(&member);
                }
            },
            Update::MembersMayInvite(on) if self.lobby_info_heard.is_none() => self.members_may_invite = on,
            Update::MembersMayInvite(_) => {}
            Update::LobbyAddons(list) if self.lobby_info_heard.is_none() => {
                self.lobby_addons_joined = Some(parse_lobby_addons(&list));
                self.gate_lobby_addons();
                self.check_addon_requirements();
            }
            Update::LobbyAddons(_) => {}
            Update::RelayRanking { host, direct_ms, ranked } => {
                self.relay_ranking = Some((std::time::Instant::now(), host, direct_ms, ranked));
                if std::mem::take(&mut self.relay_join_wanted) && self.role == Role::Joined && !self.try_relay_join() {
                    self.reconnect_or_end(self.reconnect_attempt > 0, "err_host_closed");
                }
            }
            Update::Chat { steam_id, name, text } => {
                // Ignore Steam lobby chat once the tunnel carries it, or the line would double up.
                if self.tunnel_lobby {
                    return Task::none();
                }
                let is_you = Some(steam_id) == self.steam_id;
                self.add_chat_line(ChatLine { steam_id, name, text, is_you, system: false, count: 1 });
            }
            Update::MemberLinks(linked) => {
                let linked: std::collections::HashSet<u64> = linked.into_iter().collect();
                for new in linked.difference(&self.member_links) {
                    crate::logbook::line(&format!("direct link to member {new}: up"));
                }
                for gone in self.member_links.difference(&linked) {
                    crate::logbook::line(&format!("direct link to member {gone}: down, through the host again"));
                    if Some(*gone) != self.joined_host
                        && let Some(m) = self.members.get_mut(gone)
                    {
                        m.has_link = false;
                    }
                }
                self.member_links = linked;
            }
            Update::LinkSwap { peer, stage } => {
                let progress = self.redial.get_or_insert_with(RedialProgress::default);
                match peer {
                    Some(peer) => progress.note(peer, stage),
                    None => progress.ended = Some(std::time::Instant::now()),
                }
            }
            Update::PeerRefused { id, name, reason, friend } => {
                // Without the name: it is theirs to choose, and the log may be sent in a report.
                crate::logbook::line(&format!("automatic: refused {id}: {reason}"));
                // A stranger turned away is noise; a friend who cannot get in is something the host
                // can fix (an invite, the lobby's visibility), and nothing else tells them.
                if friend {
                    let why = match reason.as_str() {
                        "invite only" => tr("visibility_private").to_string(),
                        "friends only" => tr("visibility_friends").to_string(),
                        "banned" => tr("card_banned").to_string(),
                        _ => reason,
                    };
                    let name = porthole_core::text::sanitize_name(&name);
                    let text = i18n::tr("chat_refused").replace("{name}", &name).replace("{reason}", &why);
                    self.system_chat(text.clone());
                    self.push_notice(NoticeLevel::Warn, "refused", text);
                }
            }
            Update::Friends(list) => self.update_friends(list),
            Update::OwnVersion(v) => {
                crate::logbook::line(&format!("running version {v}"));
                self.own_version = v;
            }
            Update::LobbyList(mut entries) => {
                // Host-published and untrusted: sanitize before the browser list (bidi/zero-width/control spoofing).
                for e in &mut entries {
                    e.owner_name = porthole_core::text::sanitize_name(&e.owner_name);
                    e.game = porthole_core::text::sanitize_name(&e.game);
                    e.description = porthole_core::text::sanitize_chat(&e.description);
                    e.version = porthole_core::text::sanitize_name(&e.version);
                }
                self.lobbies = entries;
                self.lobby_querying = false;
                let starred: Vec<_> = self.lobbies.iter().filter(|e| self.config.favourite_friends.contains(&e.owner_id)).cloned().collect();
                for e in starred {
                    self.note_favourite_host(e.owner_id, |h| fill_favourite_host(h, &e));
                }
                self.check_favourite_hosts();
            }
            Update::LobbyChecked { owner, entry } => match entry {
                Some(mut e) => {
                    e.owner_name = porthole_core::text::sanitize_name(&e.owner_name);
                    e.game = porthole_core::text::sanitize_name(&e.game);
                    e.description = porthole_core::text::sanitize_chat(&e.description);
                    e.version = porthole_core::text::sanitize_name(&e.version);
                    self.note_favourite_host(owner, |h| fill_favourite_host(h, &e));
                    if e.owner_name.trim().is_empty()
                        && let Some(h) = self.config.favourite_hosts.iter().find(|h| h.steam_id == owner)
                    {
                        e.owner_name = h.name.clone();
                    }
                    if self.config.favourite_friends.contains(&owner) {
                        self.favourite_live.insert(owner, e);
                    }
                }
                None => {
                    self.favourite_live.remove(&owner);
                }
            },
            Update::RelayPings(pings) => self.relay_pings = pings,
            Update::RelayAvailable(ok) => {
                if self.relay_available && !ok && self.role == Role::Hosting {
                    self.push_notice(NoticeLevel::Warn, "network", i18n::tr("host_no_relay").to_string());
                }
                self.relay_available = ok;
            }
            Update::SettledRate(rate) => {
                // Only persist a meaningful change, so the config isn't rewritten every session for noise.
                let rate = rate.max(0) as u32;
                if rate > 0 && self.config.last_send_rate.abs_diff(rate) > self.config.last_send_rate / 8 {
                    self.config.last_send_rate = rate;
                    self.config.save();
                }
            }
            Update::JoinRequested { lobby_id, host_id } => {
                // Prefer the host's SteamID: it resolves their CURRENT lobby from rich presence, so a stale
                // invite pointing at a recreated lobby self-heals.
                let target = if host_id != 0 {
                    SteamMode::DirectConnect { steam_id: host_id }
                } else {
                    SteamMode::JoinLobby { lobby_id }
                };
                self.begin_peer(target, String::new());
            }
            Update::CloudSettings(blob) => {
                // Changes made while the copy was unread: if another machine changed things too,
                // its settings win and the lists of both are kept; otherwise ours go up as new.
                let offline = std::mem::take(&mut self.config.cloud_pending).then(|| self.config.clone());
                let taken = blob.as_deref().is_some_and(|b| self.config.merge_cloud_settings(b));
                if let Some(mine) = &offline {
                    if taken {
                        self.config.combine_lists(mine);
                    }
                    self.config.cloud_changed_at = unix_now().max(self.config.cloud_changed_at + 1);
                }
                self.cloud_shared = Some(self.config.shared_settings());
                self.last_shared = self.config.shared_settings();
                if taken {
                    crate::logbook::line("settings: took the newer ones from Steam Cloud");
                    // The first sync may have added this machine's lists: those go up as a change.
                    if blob.as_deref().is_some_and(|b| self.config.ahead_of_cloud(b)) {
                        self.config.cloud_changed_at = unix_now().max(self.config.cloud_changed_at + 1);
                        self.send(Command::SaveSettings(self.config.cloud_settings()));
                    }
                    self.config.save();
                    config::SAVED.store(false, std::sync::atomic::Ordering::Relaxed);
                    return self.apply_settings_live();
                }
                if self.config.cloud_changed_at == 0 {
                    self.config.cloud_changed_at = unix_now();
                    self.config.save();
                } else if offline.is_some() {
                    self.config.save();
                }
                self.send(Command::SaveSettings(self.config.cloud_settings()));
            }
            Update::Presets(blob) => {
                if self.config.merge_presets_blob(&blob) {
                    self.config.save();
                }
            }
        }
        Task::none()
    }

    /// Puts changed settings into effect now: language, theme, cosmetics and what the session announces.
    /// Save-last-used == Ports: re-stage the exact ports from last time (Process mode instead restages from the first detector scan).
    fn restage_last_ports(&mut self) {
        if self.config.save_ports != config::SavePorts::Ports {
            return;
        }
        for s in self.config.last_ports.clone() {
            let proto = if s.proto.eq_ignore_ascii_case("udp") { PortProto::Udp } else { PortProto::Tcp };
            self.push_host_port(proto, s.host, s.port, s.offer.unwrap_or(s.port), String::new(), false);
        }
        self.refresh_broadcastable();
    }

    /// Each Steam account keeps its own settings on this computer. Another one signing in puts the
    /// last one's aside, and what the window built from them is built again from this one's.
    fn signed_in(&mut self, account: u64) -> Task<Message> {
        let Some(next) = self.config.signed_in(account) else { return Task::none() };
        let switched = self.config.account != 0;
        if switched {
            self.config.park();
        }
        self.config = next;
        self.send(Command::SetConnectionRoute(self.config.relay_mode, self.config.ice.clone()));
        if !switched {
            self.config.save();
            return Task::none();
        }
        self.connection_draft = None;
        if self.popup == Popup::ConnectionMethod {
            self.popup = self.popup_back.pop().unwrap_or(Popup::None);
        }
        crate::logbook::line("settings: another Steam account signed in, so its own settings are in use");
        forget_unremembered(&mut self.config);
        self.config.save();
        // Its cloud copy is read next, against its own stamp.
        self.cloud_shared = None;
        self.last_shared = self.config.shared_settings();
        // The packs it owns follow right after.
        (self.owns_supporter, self.owns_halloween, self.owns_neon, self.owns_winter, self.supporter_since, self.ownership_known) = (false, false, false, false, None, false);
        self.preset_combo = combo_box::State::new(self.config.presets.iter().map(|p| p.name.clone()).collect());
        self.host_password_input = self.config.last_password.clone();
        self.host_game_input = self.config.last_game.clone();
        self.host_game_auto = self.config.last_game.trim().is_empty();
        self.join_input = self.config.last_join_code.clone();
        self.join_view = if self.config.join_browser && !self.anonymous { JoinView::Browser } else { JoinView::Friends };
        self.tracked_processes = if self.config.save_ports == config::SavePorts::Process {
            self.config.last_processes.iter().cloned().collect()
        } else {
            HashSet::new()
        };
        self.chat_hidden = self.config.chat_hidden;
        self.sharing_hidden = self.config.sharing_hidden;
        self.temp_share_code = self.config.temp_share_code;
        if self.role == Role::Idle {
            self.host_ports.clear();
            self.committed_ports.clear();
            self.restage_last_ports();
        }
        self.apply_settings_live()
    }

    fn apply_settings_live(&mut self) -> Task<Message> {
        i18n::set_active(self.config.language.unwrap_or(self.detected_lang));
        #[cfg(feature = "addons")]
        self.addons.set_language(i18n::active().code());
        self.push_allow_list();
        self.send(Command::SetRelayRule(self.config.relay_through_me));
        if let Err(e) = theme::apply(self.look()) {
            crate::logbook::line(&e);
        }
        self.send_supporter_cosmetics();
        self.refresh_host_game();
        #[cfg(feature = "addons")]
        self.publish_addon_lines();
        backdrop_task()
    }

    /// Steam's floating keyboard beside the focused text field; the transport only shows it on a
    /// Deck or in Big Picture. False when no text field has focus.
    fn show_keyboard_for(&self, map: &focus_nav::Map) -> bool {
        let Some(field) = map.focused_text_input() else { return false };
        let scale = self.config.ui_scale;
        self.send(Command::ShowKeyboard {
            x: (field.x * scale) as i32,
            y: (field.y * scale) as i32,
            width: (field.width * scale) as i32,
            height: (field.height * scale) as i32,
        });
        true
    }

    fn sync_presets(&self) {
        self.send(Command::SavePresets(self.config.presets_blob()));
    }

    /// Keeps the lobby a starred host had last, so it can be asked after when the list lacks them.
    fn note_favourite_host(&mut self, steam_id: u64, update: impl FnOnce(&mut config::FavouriteHost)) {
        if !self.config.favourite_friends.contains(&steam_id) {
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let hosts = &mut self.config.favourite_hosts;
        let at = hosts.iter().position(|h| h.steam_id == steam_id).unwrap_or_else(|| {
            hosts.push(config::FavouriteHost { steam_id, ..Default::default() });
            hosts.len() - 1
        });
        let before = hosts[at].clone();
        update(&mut hosts[at]);
        // Stamped only when something is new: these settings sync, and a bare sighting would upload them.
        let changed = hosts[at] != before;
        if changed {
            hosts[at].seen_at = now;
        }
        if hosts.len() > config::FAVOURITE_HOSTS_MAX {
            hosts.sort_by_key(|h| std::cmp::Reverse(h.seen_at));
            hosts.truncate(config::FAVOURITE_HOSTS_MAX);
        }
        if changed {
            self.config.save();
        }
    }

    fn note_hosting_friends(&mut self) {
        let hosting: Vec<Friend> = self
            .friends
            .iter()
            .filter(|f| f.joinable_lobby.is_some() && self.config.favourite_friends.contains(&f.steam_id))
            .cloned()
            .collect();
        for f in hosting {
            self.note_favourite_host(f.steam_id, |h| {
                h.name = f.name.clone();
                h.lobby_id = f.joinable_lobby.unwrap_or(h.lobby_id);
            });
        }
    }

    /// Starred hosts the list does not show are asked after by the lobby they last had.
    fn check_favourite_hosts(&mut self) {
        let listed: std::collections::HashSet<u64> = self
            .lobbies
            .iter()
            .map(|e| e.owner_id)
            .chain(self.friends.iter().filter(|f| f.joinable_lobby.is_some()).map(|f| f.steam_id))
            .collect();
        self.favourite_live.retain(|id, _| !listed.contains(id));
        let ask: Vec<(u64, u64)> = self
            .config
            .favourite_hosts
            .iter()
            .filter(|h| h.lobby_id != 0 && !listed.contains(&h.steam_id) && self.config.favourite_friends.contains(&h.steam_id))
            .map(|h| (h.steam_id, h.lobby_id))
            .collect();
        if !ask.is_empty() {
            self.send(Command::CheckLobbies(ask));
        }
    }

    fn update_friends(&mut self, list: Vec<porthole_steam::transport::FriendInfo>) {
        let mut friends = Vec::with_capacity(list.len());
        for f in list {
            let avatar = match f.avatar {
                Some(bytes) => {
                    let handle = avatar_handle(bytes);
                    if let Some(handle) = &handle {
                        self.avatar_cache.insert(f.steam_id, handle.clone());
                    }
                    handle.or_else(|| self.avatar_cache.get(&f.steam_id).cloned())
                }
                None => self.avatar_cache.get(&f.steam_id).cloned(),
            };
            #[cfg(feature = "addons")]
            if f.addons.is_empty() {
                self.friend_addons.remove(&f.steam_id);
            } else {
                self.friend_addons.insert(f.steam_id, f.addons);
            }
            friends.push(Friend {
                steam_id: f.steam_id,
                name: f.name,
                status: f.status,
                joinable_lobby: f.joinable_lobby,
                game: f.game,
                has_password: f.has_password,
                avatar,
                in_porthole: f.in_porthole,
                players: f.players,
            });
        }
        self.friends = friends;
        self.note_hosting_friends();
    }

    fn on_state(&mut self, ev: StateEvent) {
        match ev {
            // A member dialed to be asked about the host is not the host, whenever its link comes or goes.
            StateEvent::PeerConnected(member) if self.route_asked.contains(&member) => {}
            StateEvent::PeerConnected(host) => {
                if self.role == Role::Joined {
                    self.joined_host = Some(host);
                    self.reconcile_host_badges();
                    self.remember_host();
                }
                // A link to the host is not its answer: only Ready makes a joiner part of the session.
            }
            StateEvent::Ready(host) => {
                if self.role == Role::Hosting
                    && let Some(pass) = self.invited_friends.get(&host)
                {
                    crate::logbook::line(&match (pass.by, pass.vouched) {
                        (0, _) => format!("invite: {host} joined on the host's own invite"),
                        (by, false) => format!("invite: {host} joined on the invite of {by}"),
                        (by, true) => format!("automatic: {host} joined as a friend of {by}, on its word"),
                    });
                }
                self.status = Status::Running;
                self.join_answer_by = None;
                self.admitted = true;
                self.flaps.1 = Some(std::time::Instant::now());
                self.redialing = false;
                // The real host by Steam id, not the lobby owner (which migrates to us when the host leaves).
                if self.role == Role::Joined {
                    self.joined_host = Some(host);
                    self.reconcile_host_badges();
                    self.remember_host();
                }
                self.reconnect_at = None;
                self.reconnect_attempt = 0;
                self.reconnect_deadline = None;
                self.reconnect_since = None;
                self.history.mark(history::Mark::Joined);
                if self.popup == Popup::Reconnecting {
                    self.popup = Popup::None;
                }
            }
            // The transport is already dialling back; the core re-binds the same ports.
            StateEvent::PeerDisconnected(_, reason) if reason == porthole_core::transport::REDIAL => {
                self.reapprove.clear();
                self.redialing = true;
            }
            StateEvent::PeerDisconnected(member, _) if self.route_asked.contains(&member) && self.route_asking != Some(member) => {}
            StateEvent::PeerDisconnected(member, _) if self.route_asking == Some(member) => {
                // Hung up before an answer: the same as none.
                self.on_state(StateEvent::Denied { reason: DeniedReason::Unreachable });
            }
            // The member that named its host is hung up on as the host is dialed: no failed join.
            StateEvent::PeerDisconnected(peer, _)
                if !self.admitted && self.relay_via.is_none() && self.redirect_via.is_some_and(|(host, via)| peer == via && peer != host) => {}
            StateEvent::PeerDisconnected(_, reason) => {
                // A dropped tunnel is normally a blip, a timeout or a wake from sleep (ClosedByPeer once the host
                // timed us out): retry. Only a deliberate refusal is terminal.
                if self.role == Role::Joined && !self.admitted {
                    // The host took the link and never let us in: a join that failed. Reconnecting
                    // to a session we were never in would go round for ever.
                    crate::logbook::line("the link dropped before the host let us in: the join failed");
                    self.on_state(StateEvent::Denied { reason: DeniedReason::Unreachable });
                } else if self.role == Role::Joined {
                    let r = reason.to_ascii_lowercase();
                    let deliberate =
                        r.contains("banned") || r.contains("invite") || r.contains("friends");
                    self.reconnect_or_end(!deliberate, "err_host_closed");
                }
            }
            StateEvent::PortOffered { proto, port, label } => {
                // Auto-broadcast covers TCP and UDP alike, so a mixed game reaches the LAN on both.
                let broadcast = self.can_auto_broadcast_port(proto, port);
                self.offered.entry((proto, port)).or_insert(OfferedPort {
                    proto,
                    port,
                    // A malicious host controls this label: sanitize it before the approval card (bidi/zero-width/Zalgo).
                    label: porthole_core::text::sanitize_name(&label),
                    state: PortState::Pending,
                    local: None,
                    reason: String::new(),
                    remap_input: String::new(),
                    remap_bind: String::new(),
                    broadcast,
                    broadcast_blocked: false,
                    bind_conflict: false,
                });
                // A port approved before a reconnect drop re-binds to the same local address instead of re-prompting.
                let pending = self.offered.get(&(proto, port)).is_some_and(|r| r.state == PortState::Pending);
                // Only for the same service: a port number re-offered under another name asks again.
                let offered_label = self.offered.get(&(proto, port)).map(|r| r.label.clone()).unwrap_or_default();
                // Auto-approve binds it in the core already; a second approval would bind it twice.
                let auto = self.config.auto_approve && {
                    let only = self.config.auto_approve_set();
                    only.is_empty() || only.contains(&(proto, port))
                };
                let remembered = match self.session_approved.get(&(proto, port)) {
                    Some(_) if auto => None,
                    Some((bound, l)) if self.config.remember_session_approvals && *l == offered_label => Some(Some(*bound)),
                    Some(_) => {
                        self.session_approved.remove(&(proto, port));
                        None
                    }
                    None => None,
                };
                // One-shot, so a port revoked after a reconnect never comes back from it.
                if let Some(bound) = self.reapprove.remove(&(proto, port)).or(remembered.filter(|_| pending)) {
                    let local = bound.map(|a| a.port());
                    let bind = bound.map(|a| a.ip());
                    self.send(Command::ApprovePort { proto, port, local, bind });
                    if let Some(row) = self.offered.get_mut(&(proto, port)) {
                        row.state = PortState::Approved;
                    }
                }
            }
            StateEvent::ApprovalRequired { proto, port, .. } => {
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Pending;
                }
            }
            StateEvent::PortReady { proto, port, local } => {
                // Bounded: a host cycling offers through the port space must not grow it without end.
                if self.config.remember_session_approvals
                    && (self.session_approved.len() < MAX_SESSION_APPROVALS || self.session_approved.contains_key(&(proto, port)))
                {
                    let label = self.offered.get(&(proto, port)).map(|r| r.label.clone()).unwrap_or_default();
                    self.session_approved.insert((proto, port), (local, label));
                }
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Ready;
                    row.local = Some(local.to_string());
                    row.reason.clear();
                    row.remap_input.clear();
                    // Reflect the actual bind: 0.0.0.0 is broadcasting, a specific or loopback address is not.
                    row.broadcast = local.ip().is_unspecified();
                    // A broadcast bind clears an earlier 'lost broadcast' mark; a loopback one leaves it to PortBroadcastFallback.
                    if row.broadcast {
                        row.broadcast_blocked = false;
                    }
                    row.bind_conflict = false;
                }
                self.update_broadcast_warning();
                self.update_port_conflict_warning();
            }
            StateEvent::PortBroadcastFallback { proto, port } => {
                // Wanted broadcast but 0.0.0.0 was taken: still works over the tunnel, so only flag it for the warning.
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.broadcast_blocked = true;
                }
                self.update_broadcast_warning();
            }
            StateEvent::PortBindFailed { proto, port, reason } => {
                let in_use = matches!(reason, porthole_core::events::BindError::PortInUse);
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Failed;
                    row.reason = bind_error_text(&reason);
                    // Didn't bind at all, so it isn't falling back either; the conflict flag is a separate warning.
                    row.broadcast_blocked = false;
                    row.bind_conflict = in_use;
                    // Prefill the retry field with the port that just failed, so an empty field doesn't silently bind an ephemeral one.
                    if row.remap_input.trim().is_empty() {
                        row.remap_input = port.to_string();
                    }
                }
                self.update_broadcast_warning();
                self.update_port_conflict_warning();
            }
            StateEvent::PortAccepted { proto, port, .. } => {
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Approved;
                }
            }
            StateEvent::PortRejected { proto, port, .. } => {
                if let Some(row) = self.offered.get_mut(&(proto, port)) {
                    row.state = PortState::Rejected;
                    row.broadcast_blocked = false;
                    row.bind_conflict = false;
                }
                self.update_broadcast_warning();
                self.update_port_conflict_warning();
            }
            StateEvent::PortWithdrawn { proto, port } => {
                self.offered.remove(&(proto, port));
                self.reapprove.remove(&(proto, port));
                self.update_broadcast_warning();
                self.update_port_conflict_warning();
            }
            StateEvent::SessionOpened { .. } | StateEvent::SessionClosed { .. } => {}
            StateEvent::BackendUnreachable { backend, .. } => {
                self.system_chat(
                    i18n::tr("chat_backend_unreachable").replace("{backend}", &backend.to_string()),
                );
                // Both the LAN address and the loopback fallback failed: usually a firewall blocking the game's port.
                let fresh = self
                    .last_unreachable_notice
                    .map(|t| t.elapsed() > std::time::Duration::from_secs(60))
                    .unwrap_or(true);
                if fresh {
                    self.last_unreachable_notice = Some(std::time::Instant::now());
                    self.push_notice(
                        NoticeLevel::Warn,
                        "network",
                        i18n::tr("notice_backend_unreachable").to_string(),
                    );
                }
            }
            StateEvent::HostNotice { code } => {
                // The host says the problem is on ITS side: tell the player their connection isn't at fault.
                if code == porthole_core::protocol::HOST_NOTICE_BACKEND_UNREACHABLE {
                    self.system_chat(i18n::tr("chat_host_backend_down").into());
                    let fresh = self
                        .last_unreachable_notice
                        .map(|t| t.elapsed() > std::time::Duration::from_secs(60))
                        .unwrap_or(true);
                    if fresh {
                        self.last_unreachable_notice = Some(std::time::Instant::now());
                        self.push_notice(
                            NoticeLevel::Warn,
                            "network",
                            i18n::tr("chat_host_backend_down").to_string(),
                        );
                    }
                }
            }
            StateEvent::Redirect { host, via, linked } if self.route_asking == Some(via) => {
                self.route_asking = None;
                self.join_answer_by = None;
                if linked {
                    crate::logbook::line(&format!("member {via} reaches host {host}"));
                    self.route_proven.insert(via);
                } else {
                    crate::logbook::line(&format!("member {via} has no word from host {host} either: not a way in"));
                    self.relay_tried.insert(via);
                }
                if !self.try_relay_join() {
                    self.on_state(StateEvent::Denied { reason: DeniedReason::Unreachable });
                }
            }
            StateEvent::Redirect { host, via, linked } => {
                // One hop only: a member names its host. A second one, or one back to itself or to
                // us, is someone sending the join round in circles.
                if self.redirect_via.is_some() || host == via || Some(host) == self.steam_id {
                    crate::logbook::line(&format!("{via} redirected again, to {host}; not following"));
                    self.give_up_join(DeniedReason::Unreachable);
                    return;
                }
                crate::logbook::line(&format!("{via} is a member, not the host; joining its host {host}"));
                let password = self.join_password.clone();
                self.begin_peer(SteamMode::DirectConnect { steam_id: host }, password);
                self.redirect_via = Some((host, via));
                self.redirect_carries = linked;
                if linked {
                    self.route_proven.insert(via);
                }
            }
            StateEvent::Denied { reason } => {
                if let Some(via) = self.route_asking.take() {
                    crate::logbook::line(&format!("member {via} did not say whether it reaches the host: not a way in"));
                    self.relay_tried.insert(via);
                }
                let unreachable = matches!(reason, DeniedReason::Unreachable | DeniedReason::Refused);
                // A failed reconnect attempt counts toward the retry budget; a first-join denial or a deliberate refusal is terminal.
                let others_present = self.members.values().any(|m| !m.is_you && !m.is_owner);
                if self.role == Role::Joined && unreachable && std::mem::take(&mut self.redialing) {
                    // The dial after a planned close did not come up, while the host is still
                    // reachable through Steam's relays: retry as for a dropped link.
                    self.reconnect_or_end(true, "err_host_closed");
                } else if self.role == Role::Joined && unreachable && self.try_relay_join() {
                } else if self.role == Role::Joined
                    && unreachable
                    && self.reconnect_attempt == 0
                    && self.relay_wait_until.is_none()
                    && others_present
                {
                    // Who relays is Steam member data that may not have arrived yet; wait a few seconds (RelayWaitTick).
                    crate::logbook::line("join: host unreachable, waiting for a member who relays");
                    self.relay_wait_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(8));
                } else if self.role == Role::Joined && self.reconnect_attempt > 0 && unreachable {
                    // Unreachable or refused while the host is down/recreating: keep retrying. Kicked/banned/full is terminal.
                    self.reconnect_or_end(true, "err_host_closed");
                } else {
                    self.give_up_join(reason);
                }
            }
            StateEvent::PasswordRequired { retry } => {
                self.join_password_wrong = retry;
                self.send(Command::Stop);
                self.reset_session();
                self.role = Role::Idle;
                self.open_popup(Popup::JoinPassword);
            }
            StateEvent::ProtocolViolation { .. } => {}
            StateEvent::PasswordsPaused { peer, secs, everyone } => {
                let time = wait_text(secs);
                let text = if everyone {
                    i18n::tr("notice_passwords_paused_all").replace("{time}", &time)
                } else {
                    let known = self.friends.iter().find(|f| f.steam_id == peer).map_or("", |f| f.name.as_str());
                    let name = Some(self.shown_name(peer, known)).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Player {}", peer % 100_000));
                    i18n::tr("notice_passwords_paused").replace("{name}", &name).replace("{time}", &time)
                };
                self.system_chat(text.clone());
                self.push_notice(NoticeLevel::Warn, "passwords", text);
            }
            StateEvent::PeerOutdated { peer, newer } => {
                let name = self.friends.iter().find(|f| f.steam_id == peer).map(|f| self.shown_name(peer, &f.name));
                let text = match (name, newer) {
                    (Some(name), false) => i18n::tr("notice_peer_outdated").replace("{name}", &name),
                    (None, false) => i18n::tr("notice_peer_outdated_unknown").to_string(),
                    (Some(name), true) => i18n::tr("notice_peer_newer").replace("{name}", &name),
                    (None, true) => i18n::tr("notice_peer_newer_unknown").to_string(),
                };
                self.system_chat(text.clone());
                self.push_notice(NoticeLevel::Warn, "outdated", text);
            }
            StateEvent::Chat { from, text } => {
                // The SteamID `from` is the authority for the name; fall back to the id until known.
                let is_you = Some(from) == self.steam_id;
                let name = self
                    .members
                    .get(&from)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| from.to_string());
                self.add_chat_line(ChatLine { steam_id: from, name, text, is_you, system: false, count: 1 });
            }
            StateEvent::Roster { members } => {
                // The tunnel roster is now the authority: switch off the Steam member/chat paths and reconcile
                // to exactly these peers, keeping Steam-enriched data.
                self.tunnel_lobby = true;
                self.apply_roster(members);
                self.look_up_missing_avatars();
            }
            StateEvent::CosmeticStyles { members } => {
                for (id, banner, frame, name) in members {
                    if let Some(c) = self.roster_cosmetics.get_mut(&id) {
                        c.banner = banner;
                        c.frame = frame;
                        c.name = name;
                    }
                    if let Some(m) = self.members.get_mut(&id) {
                        m.banner_style = banner;
                        m.frame_style = frame;
                        m.name_style = name;
                    }
                }
            }
            StateEvent::RelayRules { members } => {
                self.relay_rules = members.into_iter().collect();
                let rules: Vec<(u64, u8)> = self.relay_rules.iter().map(|(id, r)| (*id, *r)).collect();
                for (id, rule) in rules {
                    let carries = self.carries_us(id, rule);
                    if let Some(m) = self.members.get_mut(&id) {
                        m.relays = carries;
                    }
                }
            }
            StateEvent::BadgeStyles { members } => {
                for (id, badge) in members {
                    if let Some(c) = self.roster_cosmetics.get_mut(&id) {
                        c.badge = badge;
                    }
                    if let Some(m) = self.members.get_mut(&id) {
                        m.badge_style = badge;
                    }
                }
            }
            StateEvent::Avatar { member, rgba } => {
                if let Some(m) = self.members.get_mut(&member)
                    && m.avatar.is_none()
                {
                    m.avatar_rgba = Some(std::sync::Arc::new(rgba.clone()));
                    m.avatar = avatar_handle(rgba);
                    theme::forget_masked(member);
                }
            }
            StateEvent::BannerTints { members } => {
                for (id, tint) in members {
                    if let Some(c) = self.roster_cosmetics.get_mut(&id) {
                        c.tint = tint;
                    }
                    if let Some(m) = self.members.get_mut(&id) {
                        m.banner_tint = tint;
                    }
                }
            }
            StateEvent::Graph { links } => {
                self.graph = links;
            }
            StateEvent::Versions { members } => {
                for (id, version) in members {
                    if let Some(m) = self.members.get_mut(&id) {
                        m.version = Some(version.clone());
                    }
                    self.tunnel_versions.insert(id, version);
                }
            }
            StateEvent::MemberAddons { members } => {
                for (id, list) in members {
                    if let Some(m) = self.members.get_mut(&id) {
                        m.addons = list.clone();
                    }
                    self.tunnel_addons.insert(id, list);
                }
            }
            // Logged where it starts and ends only: a report of "no response" needs both moments.
            StateEvent::HostSilent { secs } => {
                match (self.host_silent, secs) {
                    (0, s) if s > 0 => crate::logbook::line(&format!("host silent: nothing heard for {s} s")),
                    (was, 0) if was > 0 => crate::logbook::line(&format!("host heard again after about {was} s")),
                    _ => {}
                }
                self.host_silent = secs;
            }
            StateEvent::PeerSilent { peer, secs } => {
                let was = self.peer_silent.get(&peer).copied().unwrap_or(0);
                if secs == 0 {
                    if was > 0 {
                        crate::logbook::line(&format!("peer {peer} heard again after about {was} s"));
                    }
                    self.peer_silent.remove(&peer);
                } else {
                    if was == 0 {
                        crate::logbook::line(&format!("peer {peer} silent: nothing heard for {secs} s"));
                    }
                    self.peer_silent.insert(peer, secs);
                }
            }
            StateEvent::MemberLeft { member, reason } => {
                self.leave_reasons.insert(member, reason);
                self.peer_silent.remove(&member);
            }
            StateEvent::HostCosmetics { flags, since } => {
                // Keep the host badge even when we're not a Steam lobby member (bare-P2P reconnect, lobby blip).
                self.host_cosmetics = Some((flags, since));
                self.reconcile_host_badges();
            }
            StateEvent::AddonMsg { addon, from, data } => {
                let passed = self.addon_gate().incoming(addon_gate::AddonMessage { addon, peer: from, data: data.to_vec() });
                if let Some(m) = passed {
                    self.update_addon_context();
                    self.addons.deliver_message(&m.addon, m.peer, &m.data);
                    let _ = self.apply_addon_actions();
                }
            }
            // Handled on the controller thread (helper socket, routing layer); nothing reaches here.
            StateEvent::LinkCapabilities { .. } => {}
            // Presence is set in the controller (it holds the transport); nothing to show here.
            StateEvent::HostGame { .. } => {}
            StateEvent::LobbyInfo(info) => {
                use porthole_core::protocol::{VIS_FRIENDS, VIS_PUBLIC};
                let addons_changed = self.lobby_info_heard.as_ref().is_none_or(|was| was.addons != info.addons);
                self.lobby_visibility = Some(match info.visibility {
                    VIS_PUBLIC => Visibility::Public,
                    VIS_FRIENDS => Visibility::Friends,
                    _ => Visibility::Private,
                });
                self.members_may_invite = info.members_may_invite;
                if addons_changed {
                    self.lobby_addons_joined = Some(parse_lobby_addons(&info.addons));
                }
                self.lobby_info_heard = Some(info);
                if addons_changed {
                    self.gate_lobby_addons();
                    self.check_addon_requirements();
                }
            }
            // What Porthole vouched by itself counts only where the lobby's own rule would let that
            // friend in, and is never answered with a refusal line: a friend who dialed a member
            // comes into a friends-only lobby; one the member sees in the Steam lobby also into an
            // invite-only one, which Steam let nobody into without an invite.
            StateEvent::InviteRequested { how, .. }
                if match (how, self.lobby_visibility.unwrap_or(self.config.visibility)) {
                    (porthole_core::Asked::InPerson, _) => false,
                    (porthole_core::Asked::Dialed, Visibility::Friends) | (porthole_core::Asked::InLobby, Visibility::Friends | Visibility::Private) => {
                        !self.config.members_may_invite
                    }
                    _ => true,
                } => {}
            StateEvent::InviteRequested { from, member, how } => {
                let who = self.members.get(&from).map(|m| m.name.clone()).unwrap_or_else(|| from.to_string());
                if self.config.members_may_invite {
                    // Someone already invited, or inside, keeps the pass they have and who gave it.
                    let theirs = self.invited_friends.values().filter(|inv| inv.by == from).count();
                    let has_pass = self.invited_friends.contains_key(&member) || self.members.contains_key(&member);
                    if !has_pass && theirs < MEMBER_INVITES_MAX {
                        self.send(Command::AllowFromMember(member));
                        let vouched = how != porthole_core::Asked::InPerson;
                        self.invited_friends.insert(member, Invited { at: std::time::Instant::now(), by: from, vouched });
                        // Their joining is what the lobby sees of a friend Porthole let through.
                        match how {
                            porthole_core::Asked::InPerson => {
                                self.system_chat(tr("chat_invited_friend").replace("{who}", &who));
                                crate::logbook::line(&format!("invite: {from} invited {member}, who may join"));
                            }
                            porthole_core::Asked::Dialed => {
                                crate::logbook::line(&format!("automatic: {member} may join as a friend of {from}, whom it dialed; nobody invited it"))
                            }
                            porthole_core::Asked::InLobby => crate::logbook::line(&format!(
                                "automatic: {member} may join as a friend of {from}, who sees it in the Steam lobby; nobody invited it"
                            )),
                        }
                    }
                } else {
                    self.system_chat(tr("chat_invite_refused").replace("{who}", &who));
                    crate::logbook::line(&format!("invite: {from} asked to bring {member}; refused, members may not invite"));
                }
            }
            StateEvent::UninviteRequested { from, member } => {
                let who = self.members.get(&from).map(|m| m.name.clone()).unwrap_or_else(|| from.to_string());
                // Only the member who brought someone can take the pass back; whoever is inside stays.
                if self.invited_friends.get(&member).is_some_and(|inv| inv.by == from) {
                    self.invited_friends.remove(&member);
                    self.send(Command::WithdrawMemberInvite(member));
                    self.system_chat(tr("chat_invite_back").replace("{who}", &who));
                }
            }
        }
    }

    /// Steam migrates lobby ownership to us when the host sleeps, so the crown and badge follow the
    /// tunnel's host, not the lobby owner.
    fn reconcile_host_badges(&mut self) {
        if !self.tunnel_lobby {
            return;
        }
        // On a joiner the crown is the tunnel host, not the Steam owner (which migrates to us when the host leaves).
        let host = if self.role == Role::Hosting { self.steam_id } else { self.joined_host };
        for (id, m) in self.members.iter_mut() {
            m.is_owner = Some(*id) == host;
        }
        // The host's badge on a joiner comes from the tunnel; everyone else's stays on the Steam path.
        if self.role == Role::Joined
            && let (Some(h), Some((flags, since))) = (host, self.host_cosmetics)
            && let Some(m) = self.members.get_mut(&h)
        {
            m.supporter = flags & SUP_BADGE != 0;
            m.supporter_frame = flags & SUP_FRAME != 0;
            m.supporter_name = flags & SUP_NAME != 0;
            m.supporter_banner = flags & SUP_BANNER != 0;
            m.supporter_since = (since != 0).then_some(since);
        }
    }

    fn apply_roster(&mut self, members: Vec<(u64, String, porthole_core::protocol::Cosmetics)>) {
        let present: std::collections::HashSet<u64> = members.iter().map(|(id, ..)| *id).collect();
        let gone: Vec<(u64, String)> = self
            .members
            .iter()
            .filter(|(id, _)| !present.contains(id))
            .map(|(id, m)| (*id, m.name.clone()))
            .collect();
        for (id, name) in gone {
            self.members.remove(&id);
            self.join_order.remove(&id);
            self.addon_kicked.remove(&id);
            self.roster_cosmetics.remove(&id);
            // If the join was never announced (name still pending), skip the "left" too.
            if Some(id) != self.steam_id && !self.deferred_joins.remove(&id) {
                self.member_left_chat(id, &name);
            }
        }
        for (id, name, cosmetics) in members {
            let is_you = Some(id) == self.steam_id;
            // So a later Steam member-data re-read can't clobber a direct-joined peer's badge.
            self.roster_cosmetics.insert(id, cosmetics);
            if self.members.contains_key(&id) {
                if let Some(m) = self.members.get_mut(&id) {
                    // Keep Steam's name if we have a real one; only fill from the roster when blank.
                    // A login without Steam has no other name, so its renames come from here.
                    let anonymous = porthole_steam::transport::is_game_server(id);
                    if !name_is_placeholder(&name, id) && (name_is_placeholder(&m.name, id) || anonymous) {
                        m.name = name.clone();
                    }
                }
                // Announce a deferred join now that a real name arrived.
                if !is_you && self.deferred_joins.contains(&id) && !name_is_placeholder(&name, id) {
                    self.deferred_joins.remove(&id);
                    self.member_chat("chat_joined", id, &name);
                }
            } else {
                if !is_you {
                    if name_is_placeholder(&name, id) {
                        self.deferred_joins.insert(id);
                    } else {
                        self.member_chat("chat_joined", id, &name);
                    }
                }
                self.note_join(id);
                let mut member = Member::bare(id, name, is_you);
                member.addons = self.tunnel_addons.get(&id).cloned().unwrap_or_default();
                self.members.insert(id, member);
            }
            if let Some(m) = self.members.get_mut(&id) {
                m.supporter = cosmetics.flags & SUP_BADGE != 0;
                m.supporter_frame = cosmetics.flags & SUP_FRAME != 0;
                m.supporter_name = cosmetics.flags & SUP_NAME != 0;
                m.supporter_banner = cosmetics.flags & SUP_BANNER != 0;
                m.supporter_since = (cosmetics.since != 0).then_some(cosmetics.since);
                m.banner_style = cosmetics.banner;
                m.frame_style = cosmetics.frame;
                m.name_style = cosmetics.name;
                m.badge_style = cosmetics.badge;
                m.banner_tint = cosmetics.tint;
            }
        }
        // A bare newcomer gets the tunnel-known crown/badge without waiting on Steam enrichment.
        self.reconcile_host_badges();
    }

    /// The grace covers a slow first member-data read; fires once per member.
    fn maybe_kick_addon(&mut self, steam_id: u64) {
        const ADDON_GRACE: std::time::Duration = std::time::Duration::from_secs(120);
        if self.role != Role::Hosting {
            return;
        }
        let missing: Option<String> = self.members.get(&steam_id).and_then(|m| {
            if m.is_you || m.first_present.max(self.addons_needed_since).elapsed() < ADDON_GRACE {
                return None;
            }
            let has = member_addon_names(&m.addons);
            self.lobby_addons_own
                .iter()
                .find(|want| want.enforced && !has.contains(&want.name.as_str()))
                .map(|want| self.addon_title(&want.name))
        });
        if let Some(addon) = missing {
            if self.addon_kicked.insert(steam_id) {
                self.kick_with_notice(steam_id, &tr("addon_kicked").replace("{addon}", &addon));
            }
        }
    }

    /// Slots are settled from the member set alone (preferred slot, then next free), so every client
    /// lands on the same colour without exchanging a word.
    pub(super) fn color_slot(&self, steam_id: u64) -> usize {
        let mut ids: Vec<u64> = self.members.keys().copied().collect();
        if !ids.contains(&steam_id) {
            ids.push(steam_id);
        }
        colour_among(&mut ids, steam_id)
    }

    pub(super) fn anon_slot(&self, steam_id: u64) -> Option<usize> {
        (self.config.anonymize_players && !self.revealed.contains(&steam_id)).then(|| self.color_slot(steam_id))
    }

    pub(super) fn gapless(&self) -> bool {
        self.config.gapless_panels.unwrap_or_else(theme::gapless)
    }

    /// Space between the main panels, set in Appearance.
    pub(super) fn gap(&self) -> f32 {
        f32::from(self.config.panel_gap)
    }

    /// The window margin around the panels, a touch wider than the gap between them.
    pub(super) fn margin(&self) -> f32 {
        self.gap() + 2.0
    }

    /// Horizontal chrome outside the members/chat row: the margin on each side.
    pub(super) fn members_row_chrome(&self) -> f32 {
        2.0 * self.margin()
    }

    /// Fixed chrome between the grip and the window bottom (margin, gap and half the 9px grip), so the first drag derives the panel's real height without a jump.
    fn ports_bottom_offset(&self) -> f32 {
        self.margin() + self.gap() + 4.5
    }

    /// None for an anonymous login: it has no Steam profile to open.
    pub(super) fn avatar_press(&self, steam_id: u64) -> Option<(Message, &'static str)> {
        if steam_id == 0 || porthole_steam::transport::is_game_server(steam_id) {
            return None;
        }
        Some(if !self.config.anonymize_players {
            (Message::OpenProfile(steam_id), "tip_open_profile")
        } else if self.revealed.contains(&steam_id) {
            (Message::RevealPlayer(steam_id), "tip_hide_player")
        } else {
            (Message::RevealPlayer(steam_id), "tip_reveal_player")
        })
    }

    pub(super) fn member_for_actions(&self, id: u64) -> Option<&Member> {
        if self.role == Role::Idle || self.banned.contains_key(&id) {
            return None;
        }
        self.members.get(&id)
    }

    pub(super) fn can_moderate_member(&self, id: u64) -> bool {
        self.role == Role::Hosting && self.member_for_actions(id).is_some_and(|m| !m.is_you)
    }

    fn shown_name(&self, steam_id: u64, name: &str) -> String {
        match self.anon_slot(steam_id) {
            Some(slot) => i18n::tr_key(&palette::name_key(slot)),
            None => name.to_owned(),
        }
    }

    fn addon_title(&self, name: &str) -> String {
        let installed = self.addons.catalog().iter().find(|a| a.name == name).map(|a| a.title.clone());
        installed.unwrap_or_else(|| name.to_owned())
    }

    fn kick_with_notice(&mut self, steam_id: u64, notice: &str) {
        let name = self.members.get(&steam_id).map(|m| self.shown_name(steam_id, &m.name)).unwrap_or_default();
        self.send(Command::RemoveForAddon(steam_id));
        self.system_chat(notice.replace("{name}", &name));
    }

    fn member_chat(&mut self, key: &'static str, id: u64, name: &str) {
        let shown = self.shown_name(id, name);
        self.add_chat_line(ChatLine {
            steam_id: id,
            text: i18n::tr(key).replace("{name}", &shown),
            name: shown,
            is_you: false,
            system: true,
            count: 1,
        });
    }

    fn member_left_chat(&mut self, id: u64, name: &str) {
        let key = match self.leave_reasons.remove(&id) {
            Some(porthole_core::protocol::LEFT_LOST) => "chat_left_lost",
            Some(porthole_core::protocol::LEFT_KICKED) => "chat_left_kicked",
            Some(porthole_core::protocol::LEFT_BANNED) => "chat_left_banned",
            _ => "chat_left",
        };
        self.member_chat(key, id, name);
    }

    fn system_chat(&mut self, text: String) {
        self.add_chat_line(ChatLine {
            steam_id: 0,
            name: String::new(),
            text,
            is_you: false,
            system: true,
            count: 1,
        });
    }

    fn add_chat_line(&mut self, line: ChatLine) {
        // Collapse a run of the same system message into one counted line: a backend refusing every
        // reconnect can post it dozens of times a second. Only system notices collapse.
        if line.system {
            if let Some(last) = self.chat.last_mut() {
                if last.system && last.text == line.text {
                    last.count = last.count.saturating_add(1);
                    return;
                }
            }
        }
        self.chat_editors.push(text_editor::Content::with_text(&line.text));
        self.chat.push(line);
        self.trim_chat();
    }

    fn issue_report_url(&self, desc: &str) -> String {
        let title = percent_encode("Bug report");
        let body = percent_encode(&format!(
            "{desc}\n\nPorthole {}\nOS: {} {}",
            self.own_version,
            std::env::consts::OS,
            std::env::consts::ARCH,
        ));
        format!("https://github.com/SeStudio/porthole/issues/new?title={title}&body={body}")
    }

    fn trim_chat(&mut self) {
        // Each editor carries a cosmic-text buffer; cap them to bound memory and layout cost.
        const MAX_CHAT: usize = 300;
        if self.chat.len() > MAX_CHAT {
            let over = self.chat.len() - MAX_CHAT;
            self.chat.drain(..over);
            self.chat_editors.drain(..over);
        }
    }

    /// Anonymous with the stock name: ask once for a nickname, so the lobby sees who this is.
    fn ask_anon_name(&mut self) {
        if self.anonymous && self.config.anonymous_name.trim() == crate::config::DEFAULT_ANONYMOUS_NAME {
            self.anon_name_input.clear();
            // Over whatever is open (the graphics-crash offer at boot), which comes back after.
            self.open_popup(Popup::AnonName);
        }
    }

    /// Newest first; the name is refreshed whenever it is known, so a host seen before Steam named them gets it later.
    fn remember_host(&mut self) {
        let Some(id) = self.joined_host else { return };
        let member = self.members.get(&id);
        if let Some(avatar) = member.and_then(|m| m.avatar.clone()) {
            self.avatar_cache.insert(id, avatar);
        }
        let known = self.config.recent_hosts.iter().find(|h| h.steam_id == id).map(|h| h.name.clone());
        let name = member
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty() && *n != id.to_string())
            .or(known)
            .unwrap_or_else(|| id.to_string());
        let joined_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.config.recent_hosts.retain(|h| h.steam_id != id);
        self.config.recent_hosts.insert(0, crate::config::RecentHost { steam_id: id, name, joined_at });
        self.config.recent_hosts.truncate(crate::config::RECENT_HOSTS_MAX);
        self.config.save();
    }

    fn reset_session(&mut self) {
        self.addon_gate().open();
        // An anonymous session's transport is rebuilt and reports relays afresh; Steam's lives on.
        if self.anonymous {
            self.relay_available = true;
        }
        self.avatars_forwarded.clear();
        self.avatars_asked.clear();
        self.host_silent = 0;
        self.peer_silent.clear();
        self.leave_reasons.clear();
        if self.role == Role::Joined {
            self.remember_host();
        }
        if self.role != Role::Idle {
            self.history.mark(history::Mark::Left);
        }
        self.status = Status::Idle;
        self.sharing_tab.clear();
        self.lobby_switch_flipped.clear();
        self.lobby_addons_joined = None;
        self.addon_card_shown = None;
        self.relay_wait_until = None;
        // The temporary-share-code token is per host session; drop it so a new session starts fresh.
        self.access_token = None;
        self.lobby_visibility = None;
        self.lobby_info_heard = None;
        self.lobby_id = None;
        self.tunnel_lobby = false;
        self.members.clear();
        self.join_order.clear();
        self.tunnel_versions.clear();
        self.tunnel_addons.clear();
        self.deferred_joins.clear();
        self.offered.clear();
        self.expanded_ports.clear();
        self.expanded_processes.clear();
        self.chat.clear();
        self.chat_editors.clear();
        self.popup = Popup::None;
        self.invited_friends.clear();
        self.end_addon_session();
        self.member_via.clear();
        self.graph.clear();
        self.revealed.clear();
        self.members_may_invite = false;
        self.allow_id_input.clear();
        // A reconnect's re-join saves and restores these around this call, so they survive the retry only.
        self.joined_host = None;
        self.host_cosmetics = None;
        self.roster_cosmetics.clear();
        self.reapprove.clear();
        self.session_approved.clear();
        self.fw_app_declined = false;
        self.redial_pending = false;
        self.redialing = false;
        self.redial = None;
        self.member_links.clear();
        self.route_move = None;
        self.relay_rules.clear();
        self.reconnect_since = None;
        self.retry_cooldown_until = None;
    }

    /// Once a lobby is up, offers the full virtual LAN to someone who has the addon but has not
    /// turned it on: once a run, never over another window, and never after "Don't ask again".
    pub(super) fn vlan_addon_on(&self) -> bool {
        self.addons.catalog().iter().any(|a| a.name == VLAN_ADDON && a.enabled)
    }

    #[cfg(feature = "addons")]
    fn open_addon_settings(&self) -> Option<&str> {
        (self.popup == Popup::AddonSettings || self.popup_back.contains(&Popup::AddonSettings))
            .then_some(self.addon_settings_target.as_str())
    }

    #[cfg(feature = "addons")]
    fn addon_shortcut_in_use(&self, name: &str, key: &str, value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        let binding = shortcut_parts(value);
        let settings = self.config.addon_settings.get(name);
        self.addons.catalog().iter().find(|entry| entry.name == name).is_some_and(|entry| {
            entry.settings.iter().any(|other| {
                other.kind == addons::SettingKind::Shortcut && other.key != key
                    && shortcut_parts(settings.and_then(|m| m.get(&other.key)).unwrap_or(&other.default)) == binding
            })
        })
    }

    /// In a lobby, an addon that cannot take changes mid-session is not turned on or off,
    /// removed or reconfigured; what it runs stays as the session started it.
    #[cfg(feature = "addons")]
    pub(super) fn addon_locked(&self, name: &str) -> bool {
        self.role != Role::Idle && !self.addons.catalog().iter().any(|a| a.name == name && a.hot_reload)
    }

    #[cfg(feature = "addons")]
    fn stage_addon_settings(&self, name: &str) -> bool {
        self.addon_locked(name) && !self.addons.catalog().iter().any(|a| a.name == name && a.live_settings)
    }

    /// Hands the staged settings to their addons: in a lobby to one that applies them itself
    /// (it hears which changed), otherwise once the lobby is left.
    #[cfg(feature = "addons")]
    fn apply_staged_addon_settings(&mut self) -> Task<Message> {
        let in_lobby = self.role != Role::Idle;
        let mut ready = std::mem::take(&mut self.staged_addon_settings);
        if !in_lobby {
            for (name, changes) in std::mem::take(&mut self.deferred_addon_settings) {
                let staged = ready.entry(name).or_default();
                for (key, value) in changes {
                    staged.entry(key).or_insert(value);
                }
            }
        }
        for (name, changes) in ready {
            let Some(entry) = self.addons.catalog().iter().find(|a| a.name == name) else { continue };
            let enabled = entry.enabled;
            let changes: BTreeMap<String, String> = changes
                .into_iter()
                .filter(|(key, value)| {
                    let had = self.addons.setting(&name, key).or_else(|| entry.settings.iter().find(|s| s.key == *key).map(|s| s.default.clone()));
                    had.as_ref() != Some(value)
                })
                .collect();
            if changes.is_empty() {
                continue;
            }
            if in_lobby && !self.addons.applies_lobby_settings(&name) {
                if enabled {
                    let note = tr("addon_settings_after_lobby").replace("{addon}", &self.addon_title(&name));
                    self.push_notice(NoticeLevel::Info, "addons", note);
                }
                self.deferred_addon_settings.entry(name).or_default().extend(changes);
                continue;
            }
            for (key, value) in &changes {
                self.addons.set_setting(&name, key, value);
            }
            if in_lobby {
                self.addons.settings_closed(&name, changes.into_keys().collect(), self.addon_apply_now);
            }
        }
        self.apply_addon_actions()
    }

    #[cfg(feature = "addons")]
    fn addons_locked_notice(&mut self) -> Task<Message> {
        self.push_notice(NoticeLevel::Info, "addons", i18n::tr("addons_locked_in_lobby").to_string());
        Task::none()
    }

    fn mark_redial(&mut self) {
        if self.role != Role::Idle {
            self.redial_pending = true;
        }
    }

    /// Recoverable with retries left schedules the next attempt and keeps the lobby; otherwise ends
    /// the session.
    fn reconnect_or_end(&mut self, recoverable: bool, terminal_err: &'static str) {
        if !recoverable {
            // A deliberate end (kick/ban/full/host stop) is terminal.
            self.set_error(i18n::tr(terminal_err).into());
            self.reconnect_at = None;
            self.reconnect_attempt = 0;
            self.send(Command::Stop);
            self.on_session_ended();
            return;
        }
        // Retry with a capped backoff indefinitely, so a long outage never becomes a false 'host closed'.
        // Keep role Joined; the modal is the way out.
        if self.reconnect_attempt == 0 {
            self.reconnect_since = Some(std::time::Instant::now());
            // So ports approved this session re-bind on reconnect without re-prompting.
            self.reapprove = self
                .offered
                .iter()
                .filter(|(_, o)| matches!(o.state, PortState::Ready | PortState::Approved))
                .map(|(&k, o)| (k, o.local.as_deref().and_then(|s| s.parse().ok())))
                .collect();
        }
        self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
        // The host let us in and the link went again within moments: once is a blip, in a row it is
        // a loop that floods the lobby and gets Steam to refuse our connections.
        match self.flaps.1.take() {
            Some(up) if up.elapsed() < FLAP_WITHIN => self.flaps.0 += 1,
            Some(_) => self.flaps.0 = 0,
            None => {}
        }
        let wait = reconnect_backoff(self.reconnect_attempt + self.flaps.0.saturating_sub(1));
        if self.flaps.0 > 1 {
            crate::logbook::line(&format!("automatic: the link to the host dropped right after coming up {} times in a row, dialing again in {} s", self.flaps.0, wait.as_secs()));
        }
        self.reconnect_at = Some(std::time::Instant::now() + wait);
        self.status = Status::Reconnecting;
        self.maybe_show_reconnect_modal();
    }

    /// Opening an ancestor rewinds to it instead of stacking, so two modals that open each other
    /// can't grow the trail.
    fn open_popup(&mut self, target: Popup) {
        if self.popup == target {
            return;
        }
        if self.popup == Popup::None {
            self.popup_back.clear();
        } else if let Some(at) = self.popup_back.iter().position(|p| *p == target) {
            self.popup_back.truncate(at);
        } else {
            self.popup_back.push(self.popup);
        }
        self.popup = target;
    }

    fn open_report_modal(&mut self) {
        self.flush_settings();
        // Shown as it is sent: the snapshot on top of the log, one text.
        let on_top = |snapshot: &str, log: String| String::from_utf8_lossy(&porthole_report::with_snapshot(snapshot, log.as_bytes())).into_owned();
        self.issue_snapshot = crate::memwatch::snapshot_now(gpu_memory::own_usage(), &self.memory_state(), crate::memwatch::Trigger::Report);
        self.log_view = on_top(&self.issue_snapshot, crate::logbook::read());
        self.log_view_prev = match (crate::logbook::read_previous(), crate::logbook::prev_state()) {
            (Some(log), Some(snapshot)) => on_top(&snapshot, log),
            (log, _) => log.unwrap_or_default(),
        };
        self.log_show_prev = false;
        self.issue_steam_offer = false;
        self.issue_include_steam_logs = false;
        self.open_popup(Popup::IssueReport);
    }

    /// A handled init failure produces no crash report; this is how it reaches us. The marker
    /// persists until this fires.
    fn maybe_prompt_steam_report(&mut self) {
        if self.steam_report_prefill.is_none() || !self.main_shown || self.popup != Popup::None {
            return;
        }
        let detail = self.steam_report_prefill.take().unwrap_or_default();
        crate::logbook::clear_steam_init_failure();
        self.open_report_modal();
        self.issue_steam_offer = true;
        // Developer-facing diagnostic note (kept English, like the attached log); the user adds to it.
        let note = format!(
            "Automatic report: Steam failed to start on the previous run - an interface Porthole \
             needs was not available.\n\n{detail}\nValve's answer (2026-10-09): in most such cases \
             something keeps the Steam client from updating itself, even when it reports up to date \
             (a modified client, or a blocked updater); reinstalling Steam fixes it. Steam support \
             asked for the client's own logs, hence the checkbox below.\nAnything you noticed (what \
             you were doing, whether Steam was already open, etc.):\n"
        );
        self.issue_note = text_editor::Content::with_text(&note);
    }

    fn maybe_show_reconnect_modal(&mut self) {
        if self.status == Status::Reconnecting
            && self.popup == Popup::None
            && self
                .reconnect_since
                .is_some_and(|t| t.elapsed() >= RECONNECT_MODAL_DELAY)
        {
            self.open_popup(Popup::Reconnecting);
        }
    }

    fn on_session_ended(&mut self) {
        // A wrong-password join stops its own failed session to retry; that Stop lands here, so keep the password prompt open.
        let awaiting_password = self.popup == Popup::JoinPassword;
        self.reset_session();
        self.role = Role::Idle;
        if awaiting_password {
            self.open_popup(Popup::JoinPassword);
        }
        self.config.save();
    }

    fn on_close_requested(&mut self, id: window::Id) -> Task<Message> {
        // Don't drop a pending text-setting edit on close.
        self.flush_settings();
        if Some(id) != self.main_window {
            return window::close(id);
        }
        // A second close while the confirm is up means the user wants out.
        if self.popup == Popup::CloseConfirm {
            return self.quit();
        }
        match self.effective_close_action() {
            CloseAction::Quit => self.quit(),
            CloseAction::Tray => self.hide_main(),
            CloseAction::Ask => {
                self.open_popup(Popup::CloseConfirm);
                window::gain_focus(id)
            }
        }
    }

    /// No confirm and no tray-hide: the user already chose Quit from the tray.
    fn request_quit(&mut self) -> Task<Message> {
        self.quit()
    }

    /// Every quit path funnels through here: an elevated openvpn only dies on its management
    /// SIGTERM, not when our child is dropped.
    fn quit(&mut self) -> Task<Message> {
        self.addons.on_session_end();
        arm_force_quit();
        self.quitting = true;
        // The host broadcasts Bye on the way out, so a peer ends the session instead of trying to
        // reconnect to a host that is gone; the transport waits for the acks before Steam shuts down.
        Task::perform(async { tokio::task::spawn_blocking(|| shut_down_steam(QUIT_WAIT)).await }, |_| Message::ExitNow)
    }

    fn give_up_join(&mut self, reason: DeniedReason) {
        let time = match reason {
            DeniedReason::TooManyTries { secs } => wait_text(u64::from(secs)),
            _ => String::new(),
        };
        self.set_error(i18n::tr(denied_key(reason)).replace("{time}", &time));
        self.reconnect_at = None;
        self.reconnect_attempt = 0;
        self.send(Command::Stop);
        self.reset_session();
        self.role = Role::Idle;
    }

    pub(super) fn sharing_tabs_h(&self) -> f32 {
        if self.sharing_sections().len() > 1 { SHARING_TABS_H } else { 0.0 }
    }

    pub(super) fn sharing_sections(&self) -> Vec<SharingSection> {
        let mut all = vec![SharingSection { id: NATIVE_PORTS.to_owned(), title: tr("tab_ports").to_owned(), kind: SharingKind::Native }];
        for t in self.addons.tabs("sharing") {
            all.push(SharingSection {
                id: t.id,
                title: t.title,
                kind: SharingKind::Addon { addon: t.addon, section: t.section, addon_name: t.addon_name, tree: t.tree },
            });
        }
        all
    }

    pub(super) fn sharing_selected<'a>(&self, sections: &'a [SharingSection]) -> Option<&'a SharingSection> {
        // In a lobby, an addon's tab (the virtual LAN) is shown first until the user picks one.
        let auto = (self.sharing_tab.is_empty() && self.role != Role::Idle)
            .then(|| sections.iter().find(|s| matches!(s.kind, SharingKind::Addon { .. })))
            .flatten();
        auto.or_else(|| sections.iter().find(|s| s.id == self.sharing_tab)).or_else(|| sections.first())
    }

    /// An addon that says "required" always is; any other by the host's own tick.
    pub(super) fn addon_mandatory(&self, a: &addons::AddonEntry) -> bool {
        a.lobby_role.as_deref() == Some("required") || self.config.mandatory_addons.contains(&a.name)
    }

    /// Why a lobby cannot be joined with the ticks as they are: the addon it needs and, where it
    /// cannot be turned on here at all, what stands in the way.
    /// An addon the host needs that is on here but was left unticked: no join without it either.
    #[cfg(feature = "addons")]
    pub(super) fn needed_left_off(&self, wanted: &[LobbyAddon]) -> Option<String> {
        let addon = wanted.iter().find(|w| w.enforced && self.addon_running(&w.name) && !self.addon_picks.contains(&w.name))?;
        Some(self.addon_title(&addon.name))
    }

    #[cfg(feature = "addons")]
    pub(super) fn join_blocked_by(&self, unmet: &[UnmetAddon]) -> Option<(String, Option<String>)> {
        let lacking = unmet.iter().find(|u| u.enforced && !(u.can_enable && self.addon_picks.contains(&u.name)))?;
        Some((lacking.title.clone(), (!lacking.can_enable).then(|| lacking.state.clone())))
    }

    fn publish_addon_lines(&mut self) {
        let mut lobby = Vec::new();
        for a in self.addons.catalog() {
            if !a.enabled || a.error.is_some() {
                continue;
            }
            // Needed by its manifest, or because this host says so: said as "required" and
            // enforced, which is what a player's Porthole goes by before it joins. An addon
            // that names no role is only said to the lobby when the host needs it.
            let must = self.addon_mandatory(a);
            if let Some(role) = a.lobby_role.as_deref().or(must.then_some("required")) {
                // An addon with a lobby switch is in use only while the switch is on.
                if self.addons.lobby_switch_on(&a.name) == Some(false) {
                    continue;
                }
                let (role, flags) = if must { ("required", "e") } else { (role, "") };
                lobby.push(format!("{}@{}:{}:{}:{}", a.name, a.version, role, a.platforms.join("+"), flags));
            }
        }
        let lobby = lobby.join(",");
        self.lobby_addons_own = parse_lobby_addons(&lobby);
        self.lobby_addons_wire = lobby.clone();
        self.send(Command::SetMyAddons(own_addon_list(&self.addons)));
        self.send(Command::SetLobbyAddons(lobby));
    }

    pub(super) fn lobby_addons(&self) -> &[LobbyAddon] {
        self.lobby_addons_joined.as_deref().unwrap_or(&self.lobby_addons_own)
    }

    #[cfg(feature = "addons")]
    pub(super) fn unmet_addons(&self) -> Vec<UnmetAddon> {
        self.unmet_in(self.lobby_addons())
    }

    #[cfg(feature = "addons")]
    pub(super) fn unmet_in(&self, wanted: &[LobbyAddon]) -> Vec<UnmetAddon> {
        let os = std::env::consts::OS;
        wanted
            .iter()
            .filter_map(|want| {
                let have = self.addons.catalog().iter().find(|a| a.name == want.name);
                let for_this_os = want.platforms.is_empty() || want.platforms.iter().any(|p| p == os);
                let state = match have {
                    Some(a) if a.enabled && a.error.is_none() => return None,
                    _ if !for_this_os => tr("req_state_os").replace("{os}", os),
                    Some(a) if a.error.is_some() => tr("req_state_broken").replace("{error}", &a.error.clone().unwrap_or_default()),
                    Some(_) => tr("req_state_disabled").to_owned(),
                    None => tr("req_state_missing").to_owned(),
                };
                Some(UnmetAddon {
                    name: want.name.clone(),
                    title: self.addon_title(&want.name),
                    role: want.role.clone(),
                    enforced: want.enforced,
                    state,
                    can_enable: for_this_os && matches!(have, Some(a) if !a.enabled),
                })
            })
            .collect()
    }

    fn check_addon_requirements(&mut self) {
        #[cfg(feature = "addons")]
        {
            if self.role != Role::Joined {
                return;
            }
            let unmet = self.unmet_addons();
            let asks = unmet.iter().any(|u| u.role != "unnecessary" && (u.enforced || !self.addons_chosen_before_join.contains(&u.name)));
            let enforced: BTreeSet<String> = unmet.iter().filter(|u| u.enforced).map(|u| u.name.clone()).collect();
            // Enforcement turned on mid-session: whoever lacks the addon now has two minutes.
            let news = match &self.addon_card_shown {
                None => asks,
                Some(shown) => enforced.iter().any(|n| !shown.contains(n)),
            };
            if news {
                self.addon_card_shown = Some(enforced);
                self.addon_picks = unmet.iter().filter(|u| u.can_enable && u.role != "unnecessary" && self.bundled_addon(&u.name)).map(|u| u.name.clone()).collect();
                self.open_popup(Popup::AddonRequirement);
            } else if !asks && self.popup == Popup::AddonRequirement {
                self.popup = self.popup_back.pop().unwrap_or(Popup::None);
            }
        }
    }

    fn wire_addons(&mut self) {
        if let Some(tx) = &self.to_controller {
            let tx = tx.clone();
            let backlog = porthole_core::backlog::Backlog::frames();
            let out: addons::DgramOut = std::sync::Arc::new(move |addon, to, data| {
                if let Some(held) = backlog.admit(data.len()) {
                    let _ = tx.send(Command::SendAddonDgram { addon, to, data, held });
                }
            });
            let (gate, past_gate) = (self.addon_gate.clone(), out.clone());
            self.addons.set_dgram_out(std::sync::Arc::new(move |addon, peer, data| {
                let passed = lock_gate(&gate).outgoing(addon_gate::AddonMessage { addon, peer, data });
                if let Some(m) = passed {
                    past_gate(m.addon, m.peer, m.data);
                }
            }));
            self.addon_out = Some(out);
        }
    }

    fn addon_gate(&self) -> std::sync::MutexGuard<'_, addon_gate::AddonGate> {
        lock_gate(&self.addon_gate)
    }

    /// Never called with the gate locked: a delivered message can make an addon send at once.
    fn deliver_released(&mut self, released: addon_gate::Released) {
        if !released.incoming.is_empty() {
            self.update_addon_context();
            for m in &released.incoming {
                self.addons.deliver_message(&m.addon, m.peer, &m.data);
            }
            let _ = self.apply_addon_actions();
        }
        if let Some(out) = &self.addon_out {
            for m in released.outgoing {
                out(m.addon, m.peer, m.data);
            }
        }
    }

    fn addon_running(&self, name: &str) -> bool {
        self.addons.catalog().iter().any(|a| a.name == name && a.enabled && a.error.is_none())
    }

    /// The joined lobby's addon list arrived or changed. Those of its addons that run here and that
    /// the player has not answered for wait, and are asked about; the rest are let through.
    fn gate_lobby_addons(&mut self) {
        let Some(list) = &self.lobby_addons_joined else { return };
        let in_use: BTreeSet<String> =
            list.iter().filter(|a| a.role != "unnecessary").map(|a| a.name.clone()).filter(|n| self.addon_running(n)).collect();
        let (asking, released) = self.addon_gate().lobby_uses(&in_use);
        self.deliver_released(released);
        #[cfg(feature = "addons")]
        if !asking.is_empty() && self.popup != Popup::AddonConsent {
            crate::logbook::line(&format!("addons wait for the player's yes in this lobby: {}", asking.iter().cloned().collect::<Vec<_>>().join(", ")));
            self.consent_picks = asking.clone();
            self.consent_asking = asking;
            self.open_popup(Popup::AddonConsent);
        }
        #[cfg(not(feature = "addons"))]
        let _ = asking;
    }

    fn report_addon_failures(&mut self) {
        let failed: Vec<(String, String, String)> = self
            .addons
            .catalog()
            .iter()
            .filter(|a| a.enabled)
            .filter_map(|a| a.error.clone().map(|e| (a.name.clone(), a.title.clone(), e)))
            .collect();
        for (name, title, error) in failed {
            let text = i18n::tr("addon_failed_notice").replace("{name}", &title).replace("{error}", &error);
            self.push_notice(NoticeLevel::Error, &name, text);
        }
    }

    #[cfg(feature = "addons")]
    fn reload_addons(&mut self) {
        self.addons.on_session_end();
        let lobby_only: Vec<String> = self.lobby_only_addons.iter().cloned().collect();
        self.addons = load_addons(&self.config, &lobby_only);
        self.wire_addons();
        self.report_addon_failures();
        theme::set_packs(self.addons.theme_packs());
        // A theme from a pack that was just turned off or removed: back to the built-in look. One
        // still there is left alone, so its background stays up.
        if self.config.theme.contains('/') && !theme::theme_file(&self.config.theme).is_ok_and(|p| p.is_file()) {
            if let Err(e) = theme::apply(self.look()) {
                self.push_notice(NoticeLevel::Info, "theme", e);
                self.config.theme.clear();
                self.config.save();
            }
        }
        self.addon_prompts.clear();
        if matches!(self.popup, Popup::AddonPrompt | Popup::AddonSettings) {
            self.popup = self.popup_back.pop().unwrap_or(Popup::None);
        }
        self.publish_addon_lines();
        self.check_addon_requirements();
    }

    #[cfg(feature = "addons")]
    fn install_addon(&mut self, zip_path: &std::path::Path) {
        match install_addon_from_zip(&addon_config_dir(), zip_path) {
            Ok(name) => {
                self.reload_addons();
                self.push_notice(NoticeLevel::Info, "addons", tr("addons_installed_off_notice").replace("{name}", &name));
            }
            Err(e) => self.set_error(tr("err_addon_install").replace("{error}", &e)),
        }
    }

    /// Not kept in the notification center: quick fix-this feedback, not a record.
    fn set_error(&mut self, msg: String) {
        self.error = Some(msg);
        self.error_at = Some(std::time::Instant::now());
    }

    /// Ports that collided but recovered on loopback: they work over the tunnel, just not via LAN
    /// discovery. One gathered warning.
    fn update_broadcast_warning(&mut self) {
        let ports: Vec<(PortProto, u16)> =
            self.offered.values().filter(|r| r.broadcast_blocked).map(|r| (r.proto, r.port)).collect();
        self.broadcast_warn_id =
            self.gathered_notice(self.broadcast_warn_id, ports, "notice_broadcast_collision");
    }

    /// Kept apart from the broadcast warning: these ports don't work at all until freed or remapped.
    fn update_port_conflict_warning(&mut self) {
        let ports: Vec<(PortProto, u16)> =
            self.offered.values().filter(|r| r.bind_conflict).map(|r| (r.proto, r.port)).collect();
        self.port_conflict_warn_id =
            self.gathered_notice(self.port_conflict_warn_id, ports, "notice_port_conflict");
    }

    /// One warning updated in place, so a game grabbing a whole range raises one message.
    fn gathered_notice(
        &mut self,
        current: Option<u64>,
        mut ports: Vec<(PortProto, u16)>,
        key: &'static str,
    ) -> Option<u64> {
        ports.sort_unstable();
        if ports.is_empty() {
            if let Some(id) = current {
                self.notif_log.retain(|n| n.id != id);
            }
            return None;
        }
        let list = ports
            .iter()
            .map(|(proto, port)| format!("{} {}", proto_str(*proto).to_uppercase(), port))
            .collect::<Vec<_>>()
            .join(", ");
        let message = i18n::tr(key).replace("{ports}", &list);
        if let Some(existing) = current.and_then(|id| self.notif_log.iter_mut().find(|n| n.id == id)) {
            if existing.message != message {
                existing.message = message;
                existing.read = false;
            }
            return current;
        }
        let id = self.next_notice_id;
        self.next_notice_id += 1;
        self.notif_log.push(Notification {
            id,
            at: history::now() as u64,
            addon: "broadcast".to_owned(),
            level: NoticeLevel::Warn,
            message,
            count: 1,
            read: false,
        });
        self.toast_queue.push_back(id);
        self.promote_toast();
        Some(id)
    }

    /// A crash log or memory report from an earlier run, as the setting says: the card, sent
    /// unasked, or dropped.
    fn offer_saved_report(&mut self) -> Task<Message> {
        let pending = crate::reports::to_offer(self.config.report_crashes == config::ReportCrashes::Never);
        match self.config.report_crashes {
            config::ReportCrashes::Always => {
                if !pending.is_empty() {
                    std::thread::spawn(move || {
                        for report in pending {
                            let sent = crate::reports::send(&report).is_ok();
                            crate::logbook::line(if sent { "report sent" } else { "report could not be sent" });
                        }
                    });
                }
            }
            config::ReportCrashes::Ask | config::ReportCrashes::Never => {
                if let Some(report) = pending.into_iter().next() {
                    crate::reports::offered(&report);
                    self.report_offer = Some(report);
                    self.report_text = None;
                    self.open_popup(Popup::SendReport);
                }
            }
        }
        Task::none()
    }

    /// One notice per trigger; the report waits for the next start, where the card offers it.
    fn on_memory_watch(&mut self, fired: crate::memwatch::Fired) -> Task<Message> {
        use crate::memwatch::Trigger;
        if self.config.report_crashes == config::ReportCrashes::Never {
            if let Some(path) = &fired.report {
                let _ = std::fs::remove_file(path);
            }
            return Task::none();
        }
        let mb = |mb: u64| crate::output::human(mb * 1024 * 1024);
        let text = match fired.trigger {
            Trigger::Memory | Trigger::SlowClimb => i18n::tr("memory_notice").replace("{size}", &mb(fired.sample.ram_mb())),
            Trigger::Graphics => i18n::tr("memory_notice_graphics").replace("{size}", &mb(fired.sample.gpu_mb.unwrap_or(0))),
            Trigger::Handles => i18n::tr("memory_notice_handles").to_string(),
            Trigger::Requested | Trigger::Report | Trigger::Kept | Trigger::Panic => return Task::none(),
        };
        self.push_notice(NoticeLevel::Warn, "memory", text);
        Task::none()
    }

    /// What the window is doing, for a memory report. Counts only: no names or ids.
    /// Each running addon's script memory against its limit, for the memory report.
    fn addon_memory(&self) -> String {
        #[cfg(feature = "addons")]
        {
            let kb = |b: usize| b >> 10;
            let list: Vec<String> =
                self.addons.memory_use().into_iter().map(|(name, used, limit)| format!("{name} {} of {} KB", kb(used), kb(limit))).collect();
            if !list.is_empty() {
                return list.join(", ");
            }
        }
        "none running".to_owned()
    }

    fn interface_scale(&self) -> f32 {
        self.config.ui_scale * DESIGN_SCALE * self.screen_fit
    }

    fn effects_active(&self) -> bool {
        self.main_window_shown() && !self.config.static_effects
            && (self.window_focused || self.config.effects_unfocused)
            && (!software_rendering(self.main_shown) || self.config.effects_on_software)
    }

    /// A tray window can be closed entirely or kept alive in hidden mode.
    fn main_window_shown(&self) -> bool {
        self.main_window.is_some() && self.main_shown && !self.in_tray
    }

    fn memory_state(&self) -> String {
        let c = &self.config;
        let r = iced_wgpu::diagnostics::stats();
        // The name only: some popups carry a member's Steam id.
        let popup = format!("{:?}", self.popup);
        let popup = popup.split(['{', '(']).next().unwrap_or_default().trim().to_owned();
        format!(
            "window: role {:?}, status {:?}, shown {}, focused {}, size {:.0}x{:.0}, gpu lost {}, popup {}\n\
             renderer: {} frames drawn, {} failed, last drawn {}; caches hold {} SVGs and {} images, dropped {} times for want of a drawn frame\n\
             look: theme {:?}, colors {:?}, ui scale {}, blur {:?}, opacity {:?}, renderer {:?}\n\
             supporter: name style {} shown {}, banner style {} shown {}, frame style {} shown {}\n\
             lobby: {} members, {} host ports, {} offered ports, {} chat lines, {} notices, {} friends, {} lobbies listed\n\
             caches: {} avatars, {} roster cosmetics, {} detected ports\n\
             addons: {}\n\
             settings: relay {:?}, upload {} kbps, download {} kbps, group packets {}\n\
             \n[settings changed from their defaults]\n{}",
            self.role,
            self.status,
            self.main_window_shown(),
            self.main_window_shown() && self.window_focused,
            self.window_w,
            self.window_h,
            self.gpu_lost,
            popup,
            r.presented,
            r.failed,
            r.since_present_secs.map_or("never".to_owned(), |s| format!("{s} s ago")),
            r.svgs,
            r.images,
            r.undrawn_drops,
            c.theme,
            c.theme_colors,
            c.ui_scale,
            c.panel_blur,
            c.panel_opacity,
            c.render_backend,
            c.supporter_name_style,
            c.show_supporter_name,
            c.supporter_banner_style,
            c.show_supporter_banner,
            c.supporter_frame_style,
            c.show_supporter_frame,
            self.members.len(),
            self.host_ports.len(),
            self.offered.len(),
            self.chat.len(),
            self.notif_log.len(),
            self.friends.len(),
            self.lobbies.len(),
            self.avatar_cache.len(),
            self.roster_cosmetics.len(),
            self.detected.len(),
            self.addon_memory(),
            c.relay_mode,
            c.upload_limit_kbps,
            c.download_limit_kbps,
            c.group_packets,
            c.changed_settings(),
        )
    }

    fn push_notice(&mut self, level: NoticeLevel, addon: &str, message: String) {
        if let Some(last) = self.notif_log.last_mut() {
            if last.message == message {
                last.count = last.count.saturating_add(1);
                last.at = history::now() as u64;
                last.read = false;
                let id = last.id;
                let active = self.toast.map(|(t, _)| t) == Some(id);
                if !active && !self.toast_queue.contains(&id) {
                    self.toast_queue.push_back(id);
                    self.promote_toast();
                }
                return;
            }
        }
        let id = self.next_notice_id;
        self.next_notice_id += 1;
        self.notif_log.push(Notification {
            id,
            at: history::now() as u64,
            addon: addon.to_owned(),
            level,
            message,
            count: 1,
            read: false,
        });
        // Bound the history so a long session cannot grow it without limit.
        if self.notif_log.len() > 100 {
            let drop = self.notif_log.len() - 100;
            self.notif_log.drain(0..drop);
        }
        self.toast_queue.push_back(id);
        self.promote_toast();
    }

    fn promote_toast(&mut self) {
        if self.toast.is_some() {
            return;
        }
        while let Some(id) = self.toast_queue.pop_front() {
            if self.notif_log.iter().any(|n| n.id == id) {
                self.toast = Some((id, std::time::Instant::now()));
                return;
            }
        }
    }

    fn notif_unread(&self) -> usize {
        self.notif_log.iter().filter(|n| !n.read).count()
    }

    fn effective_close_action(&self) -> CloseAction {
        // A Linux desktop can minimize to its taskbar while the tray is unavailable.
        if !under_gamescope() && (cfg!(target_os = "linux") || self.tray_usable()) {
            self.config.close_action
        } else {
            CloseAction::Quit
        }
    }

    /// A tray icon the window can hide to: none in a game session (Steam Deck Game Mode) or on a
    /// desktop without a tray.
    fn tray_usable(&self) -> bool {
        TRAY_AVAILABLE && !under_gamescope() && !TRAY_DOWN.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The header's Quit button, for a controller and a session with no window frame to close.
    fn shows_quit_button(&self) -> bool {
        self.role == Role::Idle && (self.pad_used || under_gamescope())
    }

    fn apply_close_choice(&mut self, action: CloseAction) -> Task<Message> {
        if self.remember_close && action != CloseAction::Ask {
            self.config.close_action = action;
            self.config.save();
        }
        self.popup = Popup::None;
        match action {
            CloseAction::Quit => self.quit(),
            CloseAction::Tray => self.hide_main(),
            CloseAction::Ask => Task::none(),
        }
    }

    fn hide_main(&mut self) -> Task<Message> {
        if cfg!(target_os = "linux") && !self.tray_usable() {
            return self.main_window.map_or_else(Task::none, |id| window::minimize(id, true));
        }
        self.window_rebuild = None;
        if tray_keeps_window() && let Some(id) = self.main_window {
            self.in_tray = true;
            return window::set_mode(id, window::Mode::Hidden);
        }
        match self.main_window.take() {
            Some(id) => window::close(id),
            None => Task::none(),
        }
    }

    fn show_main(&mut self) -> Task<Message> {
        if self.in_tray && let Some(id) = self.main_window {
            self.in_tray = false;
            return Task::batch([window::set_mode(id, window::Mode::Windowed), window::gain_focus(id)]);
        }
        if self.main_window.is_some() {
            return Task::none();
        }
        // Warm reopen from the tray: the app is already running, so open visible.
        crate::logbook::window_opening();
        let (id, task) =
            window::open(main_window_settings(self.interface_scale(), self.config.custom_titlebar, true));
        self.main_window = Some(id);
        self.main_shown = true;
        // Same one-time Steam-failure prompt as the cold-start path; the guard's take() makes both harmless.
        self.maybe_prompt_steam_report();
        task.map(Message::OpenedMain)
    }

    fn on_gpu_verdict(&mut self, verdict: gpu_memory::Verdict) -> Task<Message> {
        match verdict {
            gpu_memory::Verdict::Fine => Task::none(),
            gpu_memory::Verdict::GaveUp { before, after } => {
                crate::logbook::line(&format!(
                    "gpu memory: the rebuild left {after} MB of {before} MB, so no more rebuilds this run"
                ));
                Task::none()
            }
            gpu_memory::Verdict::Rebuild { baseline, usage } => {
                crate::logbook::line(&format!(
                    "gpu memory: {usage} MB, {baseline} MB after opening; rebuilding the window to release it"
                ));
                let Some(id) = self.main_window else { return Task::none() };
                window::size(id).then(move |size| {
                    window::position(id).then(move |position| {
                        window::is_maximized(id).map(move |maximized| Message::RebuildWindow(id, size, position, maximized))
                    })
                })
            }
        }
    }

    /// Opens the main window where the rebuilt one was; closing the last window dropped the GPU device.
    fn reopen_main(&mut self, (size, position, maximized): (iced::Size, Option<iced::Point>, bool)) -> Task<Message> {
        let mut settings = main_window_settings(self.interface_scale(), self.config.custom_titlebar, true);
        settings.size = size;
        if let Some(p) = position {
            settings.position = window::Position::Specific(p);
        }
        crate::logbook::window_opening();
        let (id, task) = window::open(settings);
        self.main_window = Some(id);
        self.main_shown = true;
        task.then(move |id| {
            let opened = Task::done(Message::OpenedMain(id));
            if maximized { Task::batch([opened, window::maximize(id, true)]) } else { opened }
        })
    }

    fn view(&self, _id: window::Id) -> Element<'_, Message> {
        // Logged once: a crash between 'main window opened' and here points at the first frame (overlay present hook).
        static FIRST_FRAME: std::sync::Once = std::sync::Once::new();
        FIRST_FRAME.call_once(|| crate::logbook::line("first frame rendered"));
        // View runs before its frame is drawn, so the first present shows up on the next one.
        static RENDERER_PROVEN: std::sync::Once = std::sync::Once::new();
        if !RENDERER_PROVEN.is_completed() && iced_wgpu::diagnostics::stats().presented > 0 {
            RENDERER_PROVEN.call_once(crate::logbook::renderer_drew);
        }
        static FELL_BACK: std::sync::Once = std::sync::Once::new();
        if let Some(reason) = iced_wgpu::diagnostics::window_failure() {
            FELL_BACK.call_once(|| crate::logbook::renderer_cannot_draw(reason));
        }
        FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        view::main(self)
    }
}

fn main_window_settings(_scale: f32, custom_titlebar: bool, visible: bool) -> window::Settings {
    // Window sizes are OS-logical points, so the floor is fixed regardless of UI scale; it sits a
    // little above the view's content minimum.
    window::Settings {
        #[cfg(windows)]
        size: screen::startup_size(screen::primary_work_area(), _scale),
        #[cfg(not(windows))]
        size: iced::Size::new(720.0, 560.0),
        min_size: Some(iced::Size::new(640.0, 480.0)),
        // The desktop window opens hidden until its first frame; warm reopen and gamescope open visible.
        visible,
        // gamescope treats the initial size as the game resolution; windowed letterboxes and mismaps touch.
        fullscreen: under_gamescope(),
        exit_on_close_request: false,
        decorations: !custom_titlebar,
        icon: icon::window_icon(),
        ..Default::default()
    }
}

/// A DPI-aware first-run default picks ui_scale from the monitor instead of a global shrink
/// here (0.9 made 100% feel small).
const DESIGN_SCALE: f32 = 1.0;

/// Total iced scale factor the first-run default aims for; clamped so a 4K panel isn't shrunk to nothing.
const DPI_TARGET_SCALE: f32 = 1.0;
const DPI_SCALE_MIN: f32 = 0.75;
const DPI_SCALE_MAX: f32 = 1.25;

/// gamescope has no tray and a hidden window is a black screen, so we open fullscreen and quit
/// on close. PORTHOLE_FULLSCREEN=1 forces it.
fn under_gamescope() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some()
            || matches!(std::env::var("PORTHOLE_FULLSCREEN").as_deref(), Ok("1"))
    })
}

/// Relative deltas, so the subscription needs no access to the current scale.
fn panel_resize_events() -> Subscription<Message> {
    iced::event::listen_with(|event, _status, _id| match event {
        iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            Some(Message::PanelResizeMove(position.y))
        }
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(_)) => Some(Message::PanelResizeEnd),
        _ => None,
    })
}

#[cfg(feature = "addons")]
fn file_drops() -> Subscription<Message> {
    iced::event::listen_with(|event, _status, _id| match event {
        iced::Event::Window(iced::window::Event::FileDropped(path)) => {
            Some(Message::AddonFileDropped(path))
        }
        _ => None,
    })
}

fn members_resize_events() -> Subscription<Message> {
    iced::event::listen_with(|event, _status, _id| match event {
        iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            Some(Message::MembersResizeMove(position.x))
        }
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(_)) => Some(Message::MembersResizeEnd),
        _ => None,
    })
}

/// Navigation keys nothing else used. Any click or tap hides the focus ring again.
fn nav_keys() -> Subscription<Message> {
    use iced::keyboard::{Event as Key, key::Named};
    iced::event::listen_with(|event, status, _id| {
        match event {
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_))
            | iced::Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
                iced::widget::focus::set_visible(false);
                Some(Message::PointerUsed)
            }
            iced::Event::Touch(iced::touch::Event::FingerLifted { .. }) => Some(Message::Tapped),
            iced::Event::Keyboard(Key::KeyPressed { key: iced::keyboard::Key::Named(named), modifiers, .. })
                if status == iced::event::Status::Ignored && !modifiers.command() && !modifiers.alt() =>
            {
                let step = match named {
                    Named::Tab if modifiers.shift() => focus_nav::Move::Previous,
                    Named::Tab => focus_nav::Move::Next,
                    Named::ArrowUp => focus_nav::Move::Up,
                    Named::ArrowDown => focus_nav::Move::Down,
                    Named::ArrowLeft => focus_nav::Move::Left,
                    Named::ArrowRight => focus_nav::Move::Right,
                    // With keyboard focus they scroll its list; otherwise the scroll area under the mouse
                    // takes them itself. They never move focus.
                    Named::PageUp if iced::widget::focus::visible() => return keyed(Message::Page(focus_nav::Page::Up)),
                    Named::PageDown if iced::widget::focus::visible() => return keyed(Message::Page(focus_nav::Page::Down)),
                    Named::Home if iced::widget::focus::visible() => return keyed(Message::Page(focus_nav::Page::Home)),
                    Named::End if iced::widget::focus::visible() => return keyed(Message::Page(focus_nav::Page::End)),
                    Named::Escape => return keyed(Message::NavBack),
                    _ => return None,
                };
                keyed(Message::Nav(step))
            }
            _ => None,
        }
    })
}

fn keyed(message: Message) -> Option<Message> {
    Some(Message::KeyNav(Box::new(message)))
}

#[cfg(feature = "addons")]
fn shortcut_parts(binding: &str) -> Vec<String> {
    let mut parts: Vec<_> = binding.to_ascii_lowercase().split('+').map(|part| {
        let part = part.trim();
        match part {
            "control" => "ctrl",
            "option" => "alt",
            "command" | "cmd" | "super" => "meta",
            "commandorcontrol" | "commandorctrl" | "cmdorcontrol" | "cmdorctrl" =>
                if cfg!(target_os = "macos") { "meta" } else { "ctrl" },
            "`" => "backquote",
            "\\" => "backslash",
            "[" => "bracketleft",
            "]" => "bracketright",
            "," => "comma",
            "=" => "equal",
            "-" => "minus",
            "." => "period",
            "'" => "quote",
            ";" => "semicolon",
            "/" => "slash",
            "up" => "arrowup",
            "down" => "arrowdown",
            "left" => "arrowleft",
            "right" => "arrowright",
            _ => part.strip_prefix("key").or_else(|| part.strip_prefix("digit"))
                .filter(|rest| rest.len() == 1).unwrap_or(part),
        }.to_owned()
    }).collect();
    parts.sort_unstable();
    parts
}

#[cfg(feature = "addons")]
fn addon_shortcut_keys() -> Subscription<Message> {
    use iced::keyboard::{Event, key};
    iced::keyboard::listen().filter_map(|event| {
        let Event::KeyPressed { physical_key: key::Physical::Code(code), modifiers, .. } = event else {
            return None;
        };
        addon_shortcut_key(code, modifiers)
    })
}

#[cfg(feature = "addons")]
fn addon_shortcut_key(code: iced::keyboard::key::Code, modifiers: iced::keyboard::Modifiers) -> Option<Message> {
    use iced::keyboard::key::Code::*;
    let key = match code {
        Escape => return Some(Message::AddonShortcutCaptured(None)),
        Backspace if modifiers.is_empty() => return Some(Message::AddonShortcutCaptured(Some(String::new()))),
        KeyA | KeyB | KeyC | KeyD | KeyE | KeyF | KeyG | KeyH | KeyI | KeyJ | KeyK | KeyL | KeyM
        | KeyN | KeyO | KeyP | KeyQ | KeyR | KeyS | KeyT | KeyU | KeyV | KeyW | KeyX | KeyY | KeyZ
        | Digit0 | Digit1 | Digit2 | Digit3 | Digit4 | Digit5 | Digit6 | Digit7 | Digit8 | Digit9
        | F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12
        | F13 | F14 | F15 | F16 | F17 | F18 | F19 | F20 | F21 | F22 | F23 | F24 => format!("{code:?}"),
        Space | Tab | Enter | Backspace | Delete | Insert | Home | End | PageUp | PageDown
        | ArrowUp | ArrowDown | ArrowLeft | ArrowRight
        | Backquote | Backslash | BracketLeft | BracketRight | Comma | Equal | Minus | Period | Quote
        | Semicolon | Slash => format!("{code:?}"),
        _ => return None,
    };
    let mut binding = String::new();
    for (down, label) in [
        (modifiers.control(), "Ctrl+"),
        (modifiers.alt(), "Alt+"),
        (modifiers.shift(), "Shift+"),
        (modifiers.logo(), if cfg!(target_os = "macos") { "Cmd+" } else { "Super+" }),
    ] {
        if down {
            binding.push_str(label);
        }
    }
    binding.push_str(key.strip_prefix("Key").or_else(|| key.strip_prefix("Digit")).unwrap_or(&key));
    Some(Message::AddonShortcutCaptured(Some(binding)))
}

fn scale_shortcuts() -> Subscription<Message> {
    use iced::keyboard::{Event, key};
    iced::keyboard::listen().filter_map(|event| {
        let Event::KeyPressed { physical_key, modifiers, .. } = event else { return None };
        if !modifiers.command() {
            return None;
        }
        let key::Physical::Code(code) = physical_key else { return None };
        match code {
            key::Code::Equal | key::Code::NumpadAdd => {
                Some(Message::UiScaleStep(config::UI_SCALE_STEP))
            }
            key::Code::Minus | key::Code::NumpadSubtract => {
                Some(Message::UiScaleStep(-config::UI_SCALE_STEP))
            }
            key::Code::Digit0 | key::Code::Numpad0 => Some(Message::UiScaleReset),
            _ => None,
        }
    })
}

/// So a purchase finished in the overlay flips the badge the moment the user comes back.
fn supporter_focus_checks() -> Subscription<Message> {
    iced::event::listen_with(|event, _status, _id| match event {
        iced::Event::Window(iced::window::Event::Focused) => Some(Message::RecheckSupporter),
        _ => None,
    })
}

pub(super) fn local_clock(unix: u64) -> String {
    let t = unix as libc::time_t;
    // SAFETY: both pointers are to locals of the right types for the duration of the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    #[cfg(unix)]
    let ok = !unsafe { libc::localtime_r(&t, &mut tm) }.is_null();
    #[cfg(windows)]
    let ok = unsafe { libc::localtime_s(&mut tm, &t) } == 0;
    if !ok {
        return utc_stamp(unix);
    }
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

fn utc_stamp(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn news_task() -> Task<Message> {
    let lang = i18n::active().code();
    Task::perform(async move { tokio::task::spawn_blocking(move || news::fetch(lang)).await.unwrap_or_default() }, Message::NewsLoaded)
}

fn detect_scan_task() -> Task<Message> {
    Task::perform(
        async { tokio::task::spawn_blocking(crate::procscan::scan).await.unwrap_or_default() },
        Message::Detected,
    )
}

/// The ~360ms self-test runs off the UI thread.
fn broadcast_probe_task() -> Task<Message> {
    Task::perform(
        async { tokio::task::spawn_blocking(crate::firewall::broadcast_works).await.unwrap_or(false) },
        Message::BroadcastCapability,
    )
}

/// Fires only on focus changes.
fn window_focus_events() -> Subscription<Message> {
    iced::event::listen_with(|event, _status, _id| match event {
        iced::Event::Window(iced::window::Event::Focused) => Some(Message::WindowFocus(true)),
        iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::WindowFocus(false)),
        iced::Event::Window(iced::window::Event::Resized(size)) => {
            Some(Message::WindowResized(size.width, size.height))
        }
        _ => None,
    })
}

/// A cheap 1s poll that fires GpuDeviceLost once; the subscription is gated out after, so it
/// never keeps waking the app.
fn gpu_loss_stream() -> impl iced::futures::Stream<Item = Message> {
    use iced::futures::channel::mpsc as iced_mpsc;
    use iced::futures::SinkExt;
    iced::stream::channel(1, |mut output: iced_mpsc::Sender<Message>| async move {
        while !iced_wgpu::window::compositor::renderer_lost() {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let _ = output.send(Message::GpuDeviceLost).await;
        std::future::pending::<()>().await
    })
}

/// `kill -USR1 <pid>` saves a snapshot, as in a command-line session, instead of ending the window.
#[cfg(unix)]
fn snapshot_signal() -> impl iced::futures::Stream<Item = Message> {
    use iced::futures::SinkExt;
    iced::stream::channel(1, |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
        if let Ok(mut signal) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1()) {
            while signal.recv().await.is_some() {
                let _ = output.send(Message::SaveSnapshot).await;
            }
        }
        std::future::pending::<()>().await
    })
}

/// Steam's Stop, a logout or Ctrl-C quits as the tray's Quit does: dying on the signal skipped the
/// goodbye to the lobby and left Steam on Porthole's controller layout.
#[cfg(unix)]
fn stop_signal() -> impl iced::futures::Stream<Item = Message> {
    use iced::futures::SinkExt;
    use tokio::signal::unix::{SignalKind, signal};
    iced::stream::channel(1, |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
        if let (Ok(mut term), Ok(mut int), Ok(mut hup)) =
            (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup()))
        {
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
                _ = hup.recv() => {}
            }
            let _ = output.send(Message::Quit).await;
        }
        std::future::pending::<()>().await
    })
}

fn controller_worker() -> impl iced::futures::Stream<Item = Message> {
    use iced::futures::channel::mpsc as iced_mpsc;
    iced::stream::channel(64, |mut output: iced_mpsc::Sender<Message>| async move {
        // Unbounded: control commands are low-rate and a dropped one would desync GUI and core.
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (update_tx, mut update_rx) = mpsc::channel(256);
        *CONTROLLER.lock().unwrap_or_else(|e| e.into_inner()) = Some(cmd_tx.clone());
        let _ = output.send(Message::ControllerReady(cmd_tx)).await;

        let mut config = Config::load();
        config.anonymous = ANONYMOUS_MODE.load(std::sync::atomic::Ordering::Relaxed);
        config.outside_steam = OUTSIDE_STEAM.load(std::sync::atomic::Ordering::Relaxed) && !config.anonymous;
        tokio::spawn(controller::run(config, cmd_rx, update_tx));

        while let Some(update) = update_rx.recv().await {
            if output.send(Message::FromController(update)).await.is_err() {
                break;
            }
        }
    })
}

/// A pasted invite is reduced to the lobby id from its steam://joinlobby link (same in every
/// language) or the token after a 'code' label.
fn extract_share_code(input: &str) -> String {
    let trimmed = input.trim();
    if !trimmed.contains(char::is_whitespace) && !trimmed.contains("://") {
        if let Some((kind, id)) = trimmed.split_once(':')
            && ["peer", "lobby"].contains(&kind.to_ascii_lowercase().as_str())
        {
            return format!("{}:{id}", kind.to_ascii_lowercase());
        }
        return trimmed.to_uppercase();
    }
    // The deep link is locale-independent, so prefer it.
    if let Some(rest) = trimmed.split("joinlobby/").nth(1) {
        // steam://joinlobby/<app>/<lobby>/<host>
        if let Some(lobby) = rest.split('/').nth(1) {
            return format!("lobby:{}", lobby.trim());
        }
    }
    // The 'code' label is translated: match case-insensitively and tolerate ':' / ' :' / a full-width colon.
    let lower = trimmed.to_lowercase();
    if let Some(idx) = lower.find("code") {
        let after = lower[idx + 4..].trim_start_matches(|c: char| c == ':' || c == '：' || c.is_whitespace());
        if let Some(token) = after.split_whitespace().next() {
            return token.to_uppercase();
        }
    }
    trimmed.to_uppercase()
}

/// Distinct colours while the palette lasts; past that they repeat in rounds.
fn colour_among(ids: &mut [u64], steam_id: u64) -> usize {
    ids.sort_unstable();
    let count = palette::NAMED.len();
    let mut taken = std::collections::HashSet::new();
    for &id in ids.iter() {
        if taken.len() == count {
            taken.clear();
        }
        let mut slot = palette::preferred(id);
        while taken.contains(&slot) {
            slot = (slot + 1) % count;
        }
        taken.insert(slot);
        if id == steam_id {
            return slot;
        }
    }
    palette::preferred(steam_id)
}

/// An unlisted lobby may carry no owner name; the one kept stays.
fn fill_favourite_host(h: &mut config::FavouriteHost, e: &porthole_steam::transport::LobbyBrowseEntry) {
    if !e.owner_name.trim().is_empty() {
        h.name = e.owner_name.clone();
    }
    h.lobby_id = e.lobby_id;
}

fn parse_join(input: &str) -> Result<SteamMode, String> {
    SteamMode::parse(input.trim()).map_err(|e| {
        i18n::tr(match e {
            TargetError::BadLobbyId => "err_bad_lobby_id",
            TargetError::BadSteamId => "err_bad_steam_id",
            TargetError::NotACode => "err_not_a_share_code",
        })
        .to_string()
    })
}

pub use crate::output::proto_str;

fn denied_key(reason: DeniedReason) -> &'static str {
    match reason {
        DeniedReason::Kicked => "denied_kicked",
        DeniedReason::Banned => "denied_banned",
        DeniedReason::Full => "denied_full",
        DeniedReason::HostClosed => "denied_closed",
        DeniedReason::Refused => "denied_refused",
        DeniedReason::Unreachable => "denied_unreachable",
        DeniedReason::InviteOnly => "denied_invite_only",
        DeniedReason::FriendsOnly => "denied_friends_only",
        DeniedReason::HostOutdated => "denied_host_outdated",
        DeniedReason::TooManyTries { secs: 0 } => "denied_too_many_tries",
        DeniedReason::TooManyTries { .. } => "denied_too_many_tries_for",
        DeniedReason::NeedsAddon => "denied_needs_addon",
        DeniedReason::NoAccountless => "denied_no_accountless",
        DeniedReason::Outdated => "denied_outdated",
    }
}

/// "30 s" or "5 min", for a wait the app imposed.
pub(crate) fn wait_text(secs: u64) -> String {
    if secs < 120 { format!("{secs} s") } else { format!("{} min", secs.div_ceil(60)) }
}

/// Best first: a 0.0.0.0-bound port shows an address a peer can actually reach.
fn lan_interface_ips() -> Vec<String> {
    let mut ips: Vec<String> = bind_address_options()
        .into_iter()
        .filter(|s| s != "127.0.0.1" && s != "0.0.0.0")
        .collect();
    // 192.168/x, then 10/x, then 172.16-31/x (often a virtual bridge), then anything public: Radmin VPN
    // (26/8) and Hamachi (25/8) hand out public-range addresses no LAN peer is on.
    ips.sort_by_key(|s| lan_priority(s));
    ips
}

fn lan_priority(ip: &str) -> u8 {
    match ip.parse::<std::net::Ipv4Addr>() {
        Ok(a) => {
            let o = a.octets();
            if o[0] == 192 && o[1] == 168 {
                0
            } else if o[0] == 10 {
                1
            } else if o[0] == 172 && (16..=31).contains(&o[1]) {
                2
            } else {
                3
            }
        }
        Err(_) => 3,
    }
}

/// Prefers IPv4 (what games use); lookup_host runs on the blocking pool.
async fn resolve_host(host: String) -> Option<String> {
    let addrs = tokio::net::lookup_host((host.as_str(), 0u16)).await.ok()?;
    let mut first = None;
    for a in addrs {
        if a.is_ipv4() {
            return Some(a.ip().to_string());
        }
        first.get_or_insert(a.ip());
    }
    first.map(|ip| ip.to_string())
}

fn fw_proto(pc: ProtoChoice) -> crate::firewall::Proto {
    match pc {
        ProtoChoice::Tcp => crate::firewall::Proto::Tcp,
        ProtoChoice::Udp => crate::firewall::Proto::Udp,
        ProtoChoice::Both => crate::firewall::Proto::Both,
    }
}

fn bind_address_options() -> Vec<String> {
    let mut opts = vec!["127.0.0.1".to_string(), "0.0.0.0".to_string()];
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            let ip = iface.ip();
            // Skip IPv6: games bind IPv4 in practice and link-local is noise.
            if ip.is_loopback() || ip.is_ipv6() {
                continue;
            }
            let s = ip.to_string();
            if !opts.contains(&s) {
                opts.push(s);
            }
        }
    }
    opts
}

/// Tray Quit must never hang, and iced::exit() alone can fail while a subscription keeps the
/// loop alive.
pub(super) fn arm_force_quit() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ARMED: AtomicBool = AtomicBool::new(false);
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("porthole-quit-watchdog".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(3));
            crate::logbook::line("force-quit watchdog fired (graceful exit stalled)");
            steam_focus::release();
            #[cfg(windows)]
            crate::exit_windows_gui();
            #[cfg(not(windows))]
            std::process::exit(0);
        })
        .ok();
}

fn quit_now() -> Task<Message> {
    steam_focus::release();
    arm_force_quit();
    iced::exit()
}

fn bind_error_text(e: &BindError) -> String {
    match e {
        BindError::PortInUse => i18n::tr("bind_port_in_use").into(),
        BindError::PermissionDenied => i18n::tr("bind_permission").into(),
        BindError::AddrNotAvailable => i18n::tr("bind_addr_unavailable").into(),
        BindError::Other(err) => i18n::tr("bind_failed").replace("{error}", err),
    }
}

fn ports_match(host_ports: &[HostPort], preset: &config::PortPreset) -> bool {
    let cur: std::collections::HashSet<(&str, &str, u16)> =
        host_ports.iter().map(|p| (proto_str(p.proto), p.host.as_str(), p.port)).collect();
    let pre: std::collections::HashSet<(&str, &str, u16)> =
        preset.ports.iter().map(|s| (s.proto.as_str(), s.host.as_str(), s.port)).collect();
    cur == pre
}

/// A 0.0.0.0-listening Source server ignores loopback, so a wildcard bind prefers a LAN address;
/// the host core falls back to loopback if that's unreachable.
pub fn reachable_host(ip: std::net::IpAddr, preferred: &str, lan: &[String]) -> String {
    if ip.is_unspecified() {
        let p = preferred.trim();
        // An address chosen in the field wins verbatim, 127.0.0.1 included; only blank or a wildcard falls through.
        if !p.is_empty() {
            match p.parse::<std::net::IpAddr>() {
                Ok(a) if !a.is_unspecified() => return p.to_string(),
                Ok(_) => {}                    // 0.0.0.0 typed: fall through to the loopback default
                Err(_) => return p.to_string(), // a hostname (localhost, myserver.local, ...)
            }
        }
        // A 0.0.0.0 game defaults to loopback; reaching it on the LAN is the Broadcast toggle's job.
        let _ = lan;
        return "127.0.0.1".into();
    }
    if ip.is_loopback() {
        "127.0.0.1".into()
    } else {
        ip.to_string()
    }
}

/// Percent-encode everything outside the RFC 3986 unreserved set, so the
/// prefilled issue URL survives spaces and newlines.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "addons")]
    #[test]
    fn shortcut_escape_cancels_and_backspace_clears() {
        use super::{Message, addon_shortcut_key, shortcut_parts};
        use iced::keyboard::{Modifiers, key::Code};
        assert!(matches!(addon_shortcut_key(Code::Escape, Modifiers::empty()), Some(Message::AddonShortcutCaptured(None))));
        assert!(matches!(addon_shortcut_key(Code::Backspace, Modifiers::empty()), Some(Message::AddonShortcutCaptured(Some(value))) if value.is_empty()));
        assert!(matches!(addon_shortcut_key(Code::KeyM, Modifiers::CTRL | Modifiers::SHIFT), Some(Message::AddonShortcutCaptured(Some(value))) if value == "Ctrl+Shift+M"));
        assert_eq!(shortcut_parts("Shift+Ctrl+M"), shortcut_parts("Control+Shift+KeyM"));
    }

    #[test]
    fn a_failed_reconnect_leaves_the_settings_waiting_for_another() {
        use porthole_steam::transport::SwapStage;
        let ended = |applies_settings, stages: &[SwapStage]| {
            let mut p = super::RedialProgress { applies_settings, ..Default::default() };
            for (peer, stage) in stages.iter().enumerate() {
                p.note(peer as u64, *stage);
            }
            p.left_settings_unapplied()
        };
        assert!(ended(true, &[SwapStage::Failed]));
        assert!(ended(true, &[SwapStage::Done, SwapStage::Failed]), "one player left on the old link");
        assert!(!ended(true, &[SwapStage::Done]));
        assert!(!ended(true, &[SwapStage::Asking]), "still running");
        assert!(!ended(false, &[SwapStage::Failed]), "a swap the host started applies none of ours");
    }

    #[test]
    fn a_vpns_public_range_address_is_never_picked_over_a_private_lan() {
        let mut ips = vec!["26.139.200.250", "172.20.10.4", "25.1.2.3", "192.168.1.5"];
        ips.sort_by_key(|s| super::lan_priority(s));
        assert_eq!(ips, ["192.168.1.5", "172.20.10.4", "26.139.200.250", "25.1.2.3"]);
    }

    #[test]
    fn lobby_addon_lists_are_parsed_defensively() {
        let list = "virtual-lan@0.4.0:recommended:linux+windows+macos,skins@1.0:cosmetic:,bad entry,x@1:mandatory:linux,y@1:required:amiga,z@2:cosmetic::e,core@1:required:linux:e";
        let parsed = super::parse_lobby_addons(list);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0].name, "virtual-lan");
        assert_eq!(parsed[0].role, "optional", "the name it had before");
        assert_eq!(super::parse_lobby_addons("a@1:optional:,b@1:unnecessary:").len(), 2);
        assert!(!parsed[0].enforced);
        assert_eq!(parsed[0].platforms, ["linux", "windows", "macos"]);
        assert_eq!(parsed[1].name, "skins");
        assert!(parsed[1].platforms.is_empty());
        assert!(!parsed[2].enforced, "only a required addon can be enforced");
        assert_eq!(parsed[3].name, "core");
        assert_eq!(parsed[3].role, "required");
        assert!(parsed[3].enforced);
        assert!(super::parse_lobby_addons("").is_empty());
        assert_eq!(super::member_addon_names("virtual-lan@0.4.0,skins@1.0"), ["virtual-lan", "skins"]);
        assert_eq!(super::member_addon_versions("virtual-lan@0.4.0,skins@1.0"), [("virtual-lan", "0.4.0"), ("skins", "1.0")]);
    }

    use super::reachable_host;
    use std::net::IpAddr;

    #[test]
    fn reachable_host_resolves_backend_address() {
        let any: IpAddr = "0.0.0.0".parse().unwrap();
        let lan = vec!["192.168.1.10".to_string(), "10.1.2.3".to_string()];
        assert_eq!(reachable_host(any, "", &lan), "127.0.0.1");
        assert_eq!(reachable_host(any, "127.0.0.1", &lan), "127.0.0.1");
        assert_eq!(reachable_host(any, "10.1.2.3", &lan), "10.1.2.3");
        assert_eq!(reachable_host(any, "myserver.local", &lan), "myserver.local");
        assert_eq!(reachable_host(any, "", &[]), "127.0.0.1");
        let specific: IpAddr = "192.168.1.50".parse().unwrap();
        assert_eq!(reachable_host(specific, "127.0.0.1", &lan), "192.168.1.50");
        let loop_ip: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(reachable_host(loop_ip, "192.168.1.10", &lan), "127.0.0.1");
    }

    #[cfg(feature = "addons")]
    #[test]
    fn addon_zip_entries_stay_inside_the_addon_dir() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside.txt");
        let zip_path = root.path().join("a.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(file);
            let opts = zip::write::FileOptions::default();
            w.start_file("addon.toml", opts).unwrap();
            w.write_all(b"name = \"z\"\n").unwrap();
            w.start_file("main.luau", opts).unwrap();
            w.write_all(b"").unwrap();
            // An absolute entry used to replace the destination outright; `..` used to be
            // filtered by substring only.
            w.start_file(outside.to_string_lossy().as_ref(), opts).unwrap();
            w.write_all(b"escaped").unwrap();
            w.start_file("../outside2.txt", opts).unwrap();
            w.write_all(b"escaped").unwrap();
            w.finish().unwrap();
        }
        let addons_root = root.path().join("addons");
        assert_eq!(super::install_addon_from_zip(&addons_root, &zip_path).unwrap(), "z");
        assert!(super::read_disabled_addons(&addons_root).contains("z"), "a dropped addon starts off");
        assert!(addons_root.join("user/z/addon.toml").is_file());
        assert!(addons_root.join("user/z/main.luau").is_file());
        assert!(!outside.exists());
        assert!(!root.path().join("outside2.txt").exists());
        assert!(!addons_root.join("outside2.txt").exists());
    }
}

/// A password in a message: Debug never prints it.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
