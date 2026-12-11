use std::path::PathBuf;

use std::collections::HashSet;

use porthole_core::protocol::PortProto;
use porthole_steam::transport::{RelayMode, SteamConfig, SteamTransport, SteamTransportError};
use serde::{Deserialize, Serialize};

#[cfg(feature = "gui")]
use crate::gui::i18n::{Lang, tr};
// The dedicated-server build has no translated UI: settings print in English.
#[cfg(not(feature = "gui"))]
type Lang = String;
#[cfg(not(feature = "gui"))]
fn tr(key: &str) -> &'static str {
    // Each label is leaked once, however often a long-running server prints it.
    static LABELS: std::sync::Mutex<std::collections::BTreeMap<String, &'static str>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let mut labels = LABELS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(label) = labels.get(key) {
        return label;
    }
    let label: &'static str = Box::leak(crate::cli_text::tr(key).into_boxed_str());
    labels.insert(key.to_owned(), label);
    label
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionMethod {
    SteamAutomatic,
    SteamRelay,
    CustomStun,
    CustomTurn,
}

impl ConnectionMethod {
    fn from_modes(relay: RelayMode, ice: porthole_steam::ice::IceMode) -> Self {
        use porthole_steam::ice::IceMode;
        match (ice, relay) {
            (IceMode::Turn, _) => Self::CustomTurn,
            (_, RelayMode::ForceRelay) | (IceMode::Stun, RelayMode::PreferRelay) => Self::SteamRelay,
            (IceMode::Stun, _) => Self::CustomStun,
            _ => Self::SteamAutomatic,
        }
    }

    pub fn keyword(self) -> &'static str {
        match self {
            Self::SteamAutomatic => "automatic",
            Self::SteamRelay => "steam-relay",
            Self::CustomStun => "stun",
            Self::CustomTurn => "turn",
        }
    }

    pub fn parse(keyword: &str) -> Option<Self> {
        [Self::SteamAutomatic, Self::SteamRelay, Self::CustomStun, Self::CustomTurn]
            .into_iter().find(|method| keyword.eq_ignore_ascii_case(method.keyword()))
    }

    pub fn from_config(config: &Config) -> Self {
        Self::from_modes(config.relay_mode, config.ice.mode)
    }

    pub fn modes(self) -> (RelayMode, porthole_steam::ice::IceMode) {
        use porthole_steam::ice::IceMode;
        match self {
            Self::SteamAutomatic => (RelayMode::Default, IceMode::Automatic),
            Self::SteamRelay => (RelayMode::ForceRelay, IceMode::Automatic),
            Self::CustomStun => (RelayMode::PreferDirect, IceMode::Stun),
            Self::CustomTurn => (RelayMode::PreferDirect, IceMode::Turn),
        }
    }

    pub fn apply(self, relay: &mut RelayMode, ice: &mut porthole_steam::ice::IceConfig) {
        // Editing server addresses alone keeps an existing low-level relay preference.
        if self != Self::from_modes(*relay, ice.mode) {
            (*relay, ice.mode) = self.modes();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseAction {
    Ask,
    Tray,
    Quit,
}

impl std::fmt::Display for CloseAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            CloseAction::Ask => tr("close_action_ask"),
            CloseAction::Tray => tr("close_action_tray"),
            CloseAction::Quit => tr("close_action_quit"),
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Public,
    Friends,
    Private,
}

impl std::fmt::Display for Visibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Visibility::Public => tr("visibility_public"),
            Visibility::Friends => tr("visibility_friends"),
            Visibility::Private => tr("visibility_private"),
        };
        f.write_str(s)
    }
}

/// What happens to a crash log or memory report from an earlier run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReportCrashes {
    #[default]
    Ask,
    /// Sent without asking (an unattended server).
    Always,
    Never,
}

/// Started from the program file rather than by Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OutsideSteamStart {
    /// The window asks: Steam or anonymous mode.
    #[default]
    Ask,
    /// Steam's RestartAppIfNecessary relaunches Porthole through Steam.
    RestartAppIfNecessary,
    Anonymous,
}

/// Separate from presets (named recipes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SavePorts {
    #[default]
    Nothing,
    Ports,
    Process,
}

impl SavePorts {
    pub const ALL: [SavePorts; 3] = [SavePorts::Nothing, SavePorts::Ports, SavePorts::Process];
}

impl std::fmt::Display for SavePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(match self {
            SavePorts::Nothing => "save_ports_nothing",
            SavePorts::Ports => "save_ports_ports",
            SavePorts::Process => "save_ports_process",
        }))
    }
}

/// Which protocol a "never auto-select" entry covers; the split values filter one protocol when only its port is noisy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IgnoreProto {
    Tcp,
    Udp,
    #[default]
    Both,
}

impl IgnoreProto {
    pub const ALL: [IgnoreProto; 3] = [IgnoreProto::Both, IgnoreProto::Tcp, IgnoreProto::Udp];

    pub fn covers(self, proto: PortProto) -> bool {
        match self {
            IgnoreProto::Both => true,
            IgnoreProto::Tcp => proto == PortProto::Tcp,
            IgnoreProto::Udp => proto == PortProto::Udp,
        }
    }
}

impl std::fmt::Display for IgnoreProto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Protocol names are universal, so no translation is needed here.
        f.write_str(match self {
            IgnoreProto::Both => "TCP+UDP",
            IgnoreProto::Tcp => "TCP",
            IgnoreProto::Udp => "UDP",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentHost {
    pub steam_id: u64,
    pub name: String,
    /// Unix seconds.
    pub joined_at: u64,
}

pub const RECENT_HOSTS_MAX: usize = 8;

/// The lobby a starred host was last seen with, asked after when the public list lacks them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FavouriteHost {
    pub steam_id: u64,
    pub name: String,
    pub lobby_id: u64,
    /// Unix seconds when the name or lobby last changed.
    pub seen_at: u64,
}

pub const FAVOURITE_HOSTS_MAX: usize = 64;

const UNREADABLE_MARK: &str = "# Porthole could not read the lines below and left them out. Fix and uncomment them, or delete them.";

/// The commented lines a previous save kept, so they survive this one too.
fn kept_unreadable(text: &str) -> Vec<String> {
    let Some(at) = text.find(UNREADABLE_MARK) else { return Vec::new() };
    text[at + UNREADABLE_MARK.len()..].lines().filter_map(|l| l.strip_prefix("# ")).map(str::to_owned).collect()
}

/// Stored as "1234" / "tcp:1234" / "udp:1234" so the TOML stays a plain string array, back-compatible
/// with the older bare integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IgnorePort {
    pub proto: IgnoreProto,
    pub port: u16,
}

impl std::fmt::Display for IgnorePort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.proto {
            IgnoreProto::Both => write!(f, "{}", self.port),
            IgnoreProto::Tcp => write!(f, "tcp:{}", self.port),
            IgnoreProto::Udp => write!(f, "udp:{}", self.port),
        }
    }
}

impl IgnorePort {
    pub fn label(&self) -> String {
        format!("{} ({})", self.port, self.proto)
    }

    fn parse(s: &str) -> Option<IgnorePort> {
        match s.split_once(':') {
            None => s.trim().parse().ok().map(|port| IgnorePort { proto: IgnoreProto::Both, port }),
            Some((proto, port)) => {
                let proto = match proto.trim().to_ascii_lowercase().as_str() {
                    "tcp" => IgnoreProto::Tcp,
                    "udp" => IgnoreProto::Udp,
                    _ => IgnoreProto::Both,
                };
                port.trim().parse().ok().map(|port| IgnorePort { proto, port })
            }
        }
    }
}

impl Serialize for IgnorePort {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for IgnorePort {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // Accept the current string form and the older bare integer (which meant "both").
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Str(String),
            Bare(u16),
        }
        match Raw::deserialize(d)? {
            Raw::Bare(port) => Ok(IgnorePort { proto: IgnoreProto::Both, port }),
            Raw::Str(s) => {
                IgnorePort::parse(&s).ok_or_else(|| serde::de::Error::custom("bad ignore port"))
            }
        }
    }
}

/// "When possible" self-tests a broadcast and enables only on success: on for a home router, off
/// where a firewall/VPN swallows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BroadcastMode {
    Never,
    WhenPossible,
    Always,
}

impl BroadcastMode {
    pub const ALL: [BroadcastMode; 3] =
        [BroadcastMode::Never, BroadcastMode::WhenPossible, BroadcastMode::Always];
}

impl std::fmt::Display for BroadcastMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(match self {
            BroadcastMode::Never => "broadcast_mode_never",
            BroadcastMode::WhenPossible => "broadcast_mode_when_possible",
            BroadcastMode::Always => "broadcast_mode_always",
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortSpec {
    pub proto: String,
    pub host: String,
    pub port: u16,
    /// The offered (remapped) port when it differs from `port`; absent means offer == port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortPreset {
    pub name: String,
    pub ports: Vec<PortSpec>,
    // Optional so older presets still load; None means "leave the current value unchanged on load".
    #[serde(default)]
    pub visibility: Option<Visibility>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub max_peers: Option<u32>,
    /// The app/game name to publish. None = fall back to the detected name on load.
    #[serde(default)]
    pub game: Option<String>,
    /// Process names being tracked: their new ports are auto-added as they open.
    #[serde(default)]
    pub tracked: Vec<String>,
}

/// Wraps the preset list so it serializes as a TOML table (TOML has no top-level bare array). This is the Steam Cloud blob.
#[derive(Debug, Default, Serialize, Deserialize)]
struct PresetFile {
    presets: Vec<PortPreset>,
}

pub const UI_SCALE_MIN: f32 = 0.6;
// 2.2 (past the old 2.0) so the top end still matches the old largest size now the base design is 0.9 (DESIGN_SCALE): 2.2 * 0.9 ~= 2.0.
pub const UI_SCALE_MAX: f32 = 2.2;
pub const UI_SCALE_STEP: f32 = 0.1;
/// Space between the main panels, in logical pixels; the window margin is two more.
pub const PANEL_GAP_DEFAULT: u8 = 12;
pub const PANEL_GAP_MAX: u8 = 32;
pub const PANEL_GAP_STEP: u8 = 2;

fn default_panel_gap() -> u8 {
    PANEL_GAP_DEFAULT
}

/// Minimum stays above the core 15s write-stall (connected-timeout must exceed write-stall).
pub const RECONNECT_HOLD_MIN: u32 = 20;
pub const RECONNECT_HOLD_MAX: u32 = 120;
pub const RECONNECT_HOLD_STEP: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayRule {
    Off,
    #[default]
    #[serde(alias = "members")]
    Friends,
    Anyone,
}

impl RelayRule {
    pub const ALL: [RelayRule; 3] = [RelayRule::Off, RelayRule::Friends, RelayRule::Anyone];
}

impl std::fmt::Display for RelayRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(match self {
            RelayRule::Off => "relay_nobody",
            RelayRule::Friends => "relay_friends",
            RelayRule::Anyone => "relay_anyone",
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub close_action: CloseAction,
    pub start_in_tray: bool,
    pub visibility: Visibility,
    pub max_peers: u32,
    /// List this lobby in the public browser. Only honoured while the lobby is Public, but remembered regardless so it re-applies.
    #[serde(default)]
    pub show_in_browser: bool,
    #[serde(default)]
    pub lobby_description: String,
    /// Plain text like the rest of this config; a lobby password is low-sensitivity.
    #[serde(default)]
    pub last_password: String,
    /// Only a typed app name; a detected one is found again from the ports.
    #[serde(default)]
    pub last_game: String,
    #[serde(default)]
    pub save_ports: SavePorts,
    /// Last-used ports (save_ports == Ports) or remembered process names (save_ports == Process); empty otherwise.
    #[serde(default)]
    pub last_ports: Vec<PortSpec>,
    #[serde(default)]
    pub last_processes: Vec<String>,
    /// Auto-add only; a manual click still works.
    #[serde(default)]
    pub ignore_ports: Vec<IgnorePort>,
    /// A port approved this session is approved again when the host offers it anew, until revoked.
    #[serde(default = "default_true")]
    pub remember_session_approvals: bool,
    #[serde(default)]
    pub last_join_code: String,
    /// Starred Steam ids, friends or hosts from the browser alike, so a star follows someone who
    /// becomes a friend later.
    #[serde(default)]
    pub favourite_friends: Vec<u64>,
    #[serde(default)]
    pub favourite_hosts: Vec<FavouriteHost>,
    /// Hosts joined before, newest first.
    #[serde(default)]
    pub recent_hosts: Vec<RecentHost>,
    /// Pre-warms the controller so a join burst doesn't ramp from cold. 0 = not learned.
    #[serde(default)]
    pub last_send_rate: u32,
    #[serde(default)]
    pub experimental: bool,
    /// ON by default. The last-used ports dropdown rides on this AND experimental; ports are never saved by default.
    #[serde(default = "default_true")]
    pub remember_lobby: bool,
    #[serde(default)]
    pub join_browser: bool,
    /// The token is per-session, never persisted.
    #[serde(default)]
    pub temp_share_code: bool,
    pub auto_approve: bool,
    /// If non-empty, auto-approve only these ports; other offers still prompt. Empty with auto_approve on = approve every offer.
    #[serde(default)]
    pub auto_approve_ports: Vec<PortSpec>,
    pub bind_address: String,
    /// Absent when the installation should follow its compiled AppID.
    app_id: Option<std::num::NonZeroU32>,
    standalone_app_id: Option<std::num::NonZeroU32>,
    #[serde(default)]
    standalone_settings: bool,
    pub relay_mode: RelayMode,
    /// Set once a stored Prefer relay, the 3.1.1 default, moved back to Automatic, so choosing
    /// Prefer relay again sticks.
    #[serde(default)]
    pub relay_mode_automatic_again: bool,
    /// Written by every 3.1.1 and 3.1.2 save: only such a file holds a Prefer relay that may be
    /// that default rather than a choice.
    #[serde(default, skip_serializing)]
    relay_mode_moved: bool,
    /// Forced relay cluster code (e.g. "fra"); empty = Automatic (Steam's best-relay pick).
    #[serde(default)]
    pub relay_cluster: String,
    pub ice: porthole_steam::ice::IceConfig,
    /// Whole tunnel, split across friends. 0 = unlimited (the adaptive controller already paces).
    #[serde(default = "default_upload_kbps")]
    pub upload_limit_kbps: u32,
    /// Our download is the far side's upload, so it is signalled to peers as a request to pace.
    #[serde(default = "default_upload_kbps")]
    pub download_limit_kbps: u32,
    /// Floor and ceiling of the adaptive send-rate controller, in MB/s.
    #[serde(default = "default_send_rate_min")]
    pub send_rate_min_mbps: f64,
    #[serde(default = "default_send_rate_max")]
    pub send_rate_max_mbps: f64,
    #[serde(default)]
    pub show_advanced: bool,
    pub language: Option<Lang>,
    pub ui_scale: f32,
    #[serde(default = "default_panel_gap")]
    pub panel_gap: u8,
    pub gapless_panels: Option<bool>,
    /// The background: a bundled one's name or a theme file's stem in `<config>/themes/`; empty is
    /// the plain built-in look. See gui::theme.
    #[serde(default)]
    pub theme: String,
    /// A colour scheme key (gui::theme::SCHEMES); empty wears the background's own.
    #[serde(default)]
    pub theme_colors: String,
    /// Blur behind panels in pixels; None keeps the background's own.
    #[serde(default)]
    pub panel_blur: Option<f32>,
    #[serde(default)]
    pub static_effects: bool,
    #[serde(default)]
    pub static_blur: bool,
    #[serde(default)]
    pub effects_unfocused: bool,
    #[serde(default)]
    pub effects_on_software: bool,
    /// Panel opacity over the picture, 0.4 to 1; None keeps the background's own.
    #[serde(default)]
    pub panel_opacity: Option<f32>,
    /// A gui::theme::BANNER_COLORS key, worn only with own colours on; "" follows the scheme.
    #[serde(default)]
    pub banner_color: String,
    /// Tried first, not forced; read early in main so it applies on the next start. An unusable value
    /// falls through the normal cascade.
    #[serde(default)]
    pub render_backend: Option<String>,
    /// Testing: every join treats the host as unreachable and goes through a member, to exercise the relay path.
    #[serde(default)]
    pub relay_test: bool,
    pub presets: Vec<PortPreset>,
    pub hide_known_apps: bool,
    /// Known and already-staged ports are always kept.
    #[serde(default)]
    pub hide_ephemeral_ports: bool,
    pub show_game_in_presence: bool,
    #[serde(default = "default_true")]
    pub discord_presence: bool,
    pub custom_titlebar: bool,
    /// Divider positions in logical px, re-clamped on load so a value saved on a bigger window never
    /// breaks a smaller one.
    #[serde(default)]
    pub ports_h: Option<f32>,
    #[serde(default)]
    pub members_w: Option<f32>,
    #[serde(default)]
    pub chat_hidden: bool,
    pub show_supporter_badge: bool,
    pub show_supporter_frame: bool,
    pub show_supporter_name: bool,
    #[serde(default = "default_true")]
    pub show_supporter_banner: bool,
    /// Which banner and avatar-frame design others see; 0 = the first of each.
    #[serde(default)]
    pub supporter_banner_style: u8,
    #[serde(default)]
    pub supporter_frame_style: u8,
    #[serde(default)]
    pub supporter_name_style: u8,
    /// 0 = the Supporter badge; past it the badges of other packs (gui::theme::BADGE_STYLES).
    #[serde(default)]
    pub supporter_badge_style: u8,
    #[serde(default)]
    pub badge_icon: Option<u8>,
    #[serde(default)]
    pub badge_color: Option<u8>,
    /// The colour everyone sees our banner tinted with (theme::BANNER_TINTS); 0 = as drawn.
    #[serde(default)]
    pub supporter_banner_tint: u8,
    /// Put the "supporter since" date on the badge; requires the badge itself to be shown.
    pub show_supporter_since: bool,
    /// Addons this host needs every player to run, beside those whose manifest says so.
    #[serde(default)]
    pub mandatory_addons: Vec<String>,
    /// On: anonymous (game-server) logins join like anyone else; off turns them away at the gate.
    #[serde(default = "default_true")]
    pub allow_anonymous: bool,
    /// Started with --anonymous: no Steam client, a game-server login per session. Never saved.
    #[serde(skip)]
    pub anonymous: bool,
    /// The window has run with this file, so a command-line server using it shares its settings.
    #[serde(default)]
    pub gui: bool,
    /// Started from the executable, not by Steam: Steam is not touched until the player picks it.
    #[serde(skip)]
    pub outside_steam: bool,
    /// What a start outside Steam does.
    #[serde(default)]
    pub outside_steam_start: OutsideSteamStart,
    #[serde(default)]
    pub report_crashes: ReportCrashes,
    /// The name others see for us in anonymous mode (there is no Steam persona to show).
    #[serde(default = "default_anonymous_name")]
    pub anonymous_name: String,
    /// Show other players as named colours instead of their Steam identity. Display only, this side.
    #[serde(default)]
    pub anonymize_players: bool,
    /// Header buttons the user turned off ("discord", "notifications", "help", "addons"); the gear always stays.
    #[serde(default)]
    pub hidden_header: Vec<String>,
    /// DLC pages the player has opened, by pack key; an unopened one carries a dot.
    #[serde(default)]
    pub seen_dlc: Vec<String>,
    /// Appearance items already shown, as "<key>@owned" or "<key>@locked": an item is new while its
    /// current state is not here, so one just bought shows as new again.
    #[serde(default)]
    pub seen_items: Vec<String>,
    /// Date of the newest news post shown on the home panel, in Unix seconds; later ones are new.
    #[serde(default)]
    pub news_seen: u64,
    /// By name; an addon missing here is marked new.
    #[serde(default)]
    pub seen_addons: Vec<String>,
    #[serde(default)]
    pub sharing_hidden: bool,
    /// Kept here, not in the addon folder, so it survives an update or reinstall.
    #[serde(default)]
    pub addon_settings: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) addon_member_settings: std::collections::BTreeMap<String, MemberSettings>,
    /// Advertised to the lobby so a member that can't reach the host knows whom to try.
    pub relay_through_me: RelayRule,
    #[serde(default = "default_true")]
    pub suggest_routes: bool,
    /// A native Wayland window only: the steam_focus workaround; None until the player is asked.
    #[serde(default)]
    pub pad_layout_pin: Option<bool>,
    /// A Wayland desktop only: Porthole draws its own pointer and moves it from the touchpad.
    #[serde(default = "default_true")]
    pub pad_pointer: bool,
    /// The replaced checkbox; read once so "off" stays off.
    #[serde(default, skip_serializing)]
    relay_for_others: Option<bool>,
    /// As host: members may invite their own Steam friends, who then pass the connect gate like a host invite.
    #[serde(default)]
    pub members_may_invite: bool,
    /// As host: how wrong lobby passwords are limited.
    #[serde(default)]
    pub rate_limits: RateLimits,
    /// The old auto_broadcast / host_auto_broadcast keys are ignored.
    #[serde(default = "default_broadcast_mode")]
    pub broadcast_mode: BroadcastMode,
    /// "0.0.0.0" (default) catches a limited broadcast on every interface; a specific IP scopes it.
    #[serde(default = "default_broadcast_bind")]
    pub broadcast_bind: String,
    /// Host: the LAN address a shared 0.0.0.0 game is pointed at when broadcasting. None auto-picks the best LAN IP; set it to force one.
    #[serde(default)]
    pub broadcast_addr: Option<String>,
    /// Off removes the ~5ms/direction Nagle hold but makes each small write its own packet, which
    /// inflates traffic on a burst or slow uplink.
    #[serde(default = "default_true")]
    pub group_packets: bool,
    /// Steam buffers the game's data losslessly in this window. Clamped to RECONNECT_HOLD_MIN..=MAX.
    #[serde(default = "default_reconnect_hold")]
    pub reconnect_hold_secs: u32,
    /// Linux only (Windows never prompts). Ephemeral sockets aren't the listener, so a prompt per port is noise.
    #[serde(default = "default_true")]
    pub firewall_skip_ephemeral: bool,
    /// For a firewall that is present but the probe doesn't detect.
    #[serde(default)]
    pub firewall_always_manage: bool,
    /// Absent on an upgrade, so an existing install gets the one-time adjustment once.
    #[serde(default)]
    pub dpi_scale_applied: bool,
    /// The handheld fit is a base under the UI scale (100% fits the screen), not part of it.
    #[serde(default)]
    pub fit_is_base: bool,
    /// The Steam account whose own settings this file holds; 0 until one signs in.
    #[serde(default)]
    pub account: u64,
    /// When the settings shared through Steam Cloud last changed, here or on another machine.
    #[serde(default)]
    pub cloud_changed_at: u64,
    /// A shared setting changed while the cloud copy was unread (no Steam, anonymous mode). The
    /// stamp waits: stamping then would make this machine look newer than changes it never saw.
    pub cloud_pending: bool,
    /// `key = value` lines this build could not read, kept as comments at the end of the file.
    #[serde(skip)]
    pub unreadable: Vec<String>,
    /// The whole file could not be read at this load; a copy of it is kept here.
    #[serde(skip)]
    pub unreadable_copy: Option<std::path::PathBuf>,
}

type MemberSettings = std::collections::BTreeMap<String, std::collections::BTreeMap<String, u16>>;

/// A host's limits on wrong lobby passwords, as `[rate_limits]` in the settings file. A Steam
/// account is counted by itself; players without an account are counted together, because a new
/// accountless id costs nothing, and may get stricter numbers. In each group the wrong password
/// number `*_after` starts a wait of `*_first_secs`, and every further one doubles it up to
/// `*_longest_secs`. `everyone_*` counts all players together within `everyone_within_secs` and
/// then pauses only those who entered a wrong password themselves. An `*_after` of 0 turns that
/// limit off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RateLimits {
    pub steam_after: u32,
    pub steam_first_secs: u64,
    pub steam_longest_secs: u64,
    pub accountless_after: u32,
    pub accountless_first_secs: u64,
    pub accountless_longest_secs: u64,
    pub everyone_after: u32,
    pub everyone_within_secs: u64,
    pub everyone_first_secs: u64,
    pub everyone_longest_secs: u64,
}

impl Default for RateLimits {
    fn default() -> Self {
        let core = porthole_core::Limits::default();
        RateLimits {
            steam_after: core.steam.after,
            steam_first_secs: core.steam.first.as_secs(),
            steam_longest_secs: core.steam.longest.as_secs(),
            accountless_after: core.accountless.after,
            accountless_first_secs: core.accountless.first.as_secs(),
            accountless_longest_secs: core.accountless.longest.as_secs(),
            everyone_after: core.everyone.after,
            everyone_within_secs: core.everyone_within.as_secs(),
            everyone_first_secs: core.everyone.first.as_secs(),
            everyone_longest_secs: core.everyone.longest.as_secs(),
        }
    }
}

impl RateLimits {
    /// For the host core. A wait is never shorter than a second nor longer than a day, and the
    /// longest is never below the first, whatever the file says.
    pub fn limits(&self) -> porthole_core::Limits {
        let step = |after: u32, first: u64, longest: u64| {
            let first = first.clamp(1, 86_400);
            porthole_core::Step { after, first: std::time::Duration::from_secs(first), longest: std::time::Duration::from_secs(longest.clamp(first, 86_400)) }
        };
        porthole_core::Limits {
            steam: step(self.steam_after, self.steam_first_secs, self.steam_longest_secs),
            accountless: step(self.accountless_after, self.accountless_first_secs, self.accountless_longest_secs),
            everyone: step(self.everyone_after, self.everyone_first_secs, self.everyone_longest_secs),
            everyone_within: std::time::Duration::from_secs(self.everyone_within_secs.clamp(1, 86_400)),
        }
    }
}

/// Set by every save; the app compares what is shared with Steam Cloud only after one.
pub static SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Settings that belong to this computer, its screen, its network or its install: every Steam
/// account on it uses them, and they never travel through Steam Cloud. Anything else is one
/// account's own.
const COMPUTER: &[&str] = &[
    "render_backend", "ui_scale", "dpi_scale_applied", "fit_is_base", "ports_h", "members_w", "start_in_tray",
    "close_action", "custom_titlebar", "outside_steam_start", "report_crashes", "anonymous", "app_id", "standalone_app_id", "standalone_settings", "bind_address",
    "broadcast_mode", "broadcast_bind", "broadcast_addr", "firewall_skip_ephemeral", "firewall_always_manage",
    "relay_mode_automatic_again", "relay_cluster", "relay_test", "upload_limit_kbps", "download_limit_kbps",
    "send_rate_min_mbps", "send_rate_max_mbps", "last_send_rate", "group_packets", "reconnect_hold_secs",
    "addon_settings", "gui", "account", "pad_layout_pin", "pad_pointer", "effects_on_software", "effects_unfocused",
];
/// One account's settings that stay on this computer. Presets have their own cloud file; secrets
/// stay here too.
const ACCOUNT_HERE: &[&str] = &[
    "last_ports", "last_processes", "last_game", "ignore_ports", "last_password", "last_join_code", "presets",
    "cloud_changed_at", "cloud_pending",
    "addon_member_settings", "relay_mode", "ice",
    // What this PC lets others do stays a choice made on this PC.
    "auto_approve", "auto_approve_ports", "allow_anonymous", "relay_through_me", "members_may_invite", "rate_limits",
];

fn computers(key: &str) -> bool {
    COMPUTER.contains(&key)
}

fn stays_here(key: &str) -> bool {
    computers(key) || ACCOUNT_HERE.contains(&key)
}
/// The text settings a snapshot shows as they are: a choice from a fixed list or a look. Any
/// other text or list, and any added later, shows only that it was changed: it may be a
/// password, a name, an address or somebody's id.
/// Marks the program leaves for itself: they say nothing about what the player chose.
const SNAPSHOT_SKIP: &[&str] = &["standalone_settings", "dpi_scale_applied", "fit_is_base", "gui", "relay_mode_automatic_again", "cloud_changed_at", "cloud_pending", "account"];

const SNAPSHOT_TEXT: &[&str] = &[
    "close_action",
    "visibility",
    "save_ports",
    "relay_mode",
    "relay_cluster",
    "language",
    "theme",
    "theme_colors",
    "banner_color",
    "render_backend",
    "outside_steam_start",
    "report_crashes",
    "relay_through_me",
    "broadcast_mode",
    "hidden_header",
];
const CLOUD_STAMP: &str = "saved_at";
/// Shared settings that are left out of the file while unset (Auto): absent from the cloud copy
/// means unset there too.
const SHARED_OPTIONAL: &[&str] = &["language", "panel_blur", "panel_opacity", "gapless_panels", "badge_icon", "badge_color"];

pub const DEFAULT_ANONYMOUS_NAME: &str = "Anonymous";

fn default_anonymous_name() -> String {
    DEFAULT_ANONYMOUS_NAME.into()
}

fn default_true() -> bool {
    true
}

fn default_broadcast_bind() -> String {
    "0.0.0.0".into()
}

fn default_broadcast_mode() -> BroadcastMode {
    BroadcastMode::WhenPossible
}

fn default_upload_kbps() -> u32 {
    // Unlimited by default: the adaptive controller already backs off on loss, and a fixed cap often did more harm than good.
    0
}

fn default_send_rate_min() -> f64 {
    SteamConfig::default().send_rate_min as f64 / (1024.0 * 1024.0)
}
fn default_send_rate_max() -> f64 {
    SteamConfig::default().send_rate_max as f64 / (1024.0 * 1024.0)
}
fn default_reconnect_hold() -> u32 {
    RECONNECT_HOLD_MIN
}

// Steamworks writes its own environment during initialization. Capture the launcher values first.
static LAUNCH_APP_ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();

pub fn read_launch_app_id() -> Result<(), &'static str> {
    let id = launch_app_id(
        std::env::var_os("PORTHOLE_APP_ID").as_deref(),
        std::env::var("SteamAppId").ok().as_deref(),
        std::env::var("SteamGameId").ok().as_deref(),
    )?;
    LAUNCH_APP_ID.get_or_init(|| id);
    Ok(())
}

fn launch_app_id(explicit: Option<&std::ffi::OsStr>, steam_app: Option<&str>, steam_game: Option<&str>) -> Result<Option<u32>, &'static str> {
    if let Some(value) = explicit {
        return value.to_str().and_then(parse_app_id).map(Some)
            .ok_or("PORTHOLE_APP_ID must be a positive 32-bit Steam AppID");
    }
    Ok(steam_app.and_then(parse_app_id).or_else(|| steam_game.and_then(parse_app_id)))
}

fn parse_app_id(value: &str) -> Option<u32> {
    value.parse().ok().filter(|id| *id != 0)
}

impl Default for Config {
    fn default() -> Self {
        Self {
            close_action: CloseAction::Ask,
            start_in_tray: false,
            visibility: Visibility::Private,
            max_peers: 8,
            show_in_browser: false,
            lobby_description: String::new(),
            last_password: String::new(),
            last_game: String::new(),
            save_ports: SavePorts::Nothing,
            last_ports: Vec::new(),
            last_processes: Vec::new(),
            ignore_ports: Vec::new(),
            last_join_code: String::new(),
            favourite_friends: Vec::new(),
            favourite_hosts: Vec::new(),
            recent_hosts: Vec::new(),
            last_send_rate: 0,
            experimental: false,
            remember_lobby: true,
            join_browser: false,
            temp_share_code: false,
            auto_approve: false,
            auto_approve_ports: Vec::new(),
            // Loopback keeps a port to this PC when broadcast is off; broadcast exposes it to the LAN instead.
            bind_address: "127.0.0.1".into(),
            app_id: None,
            standalone_app_id: None,
            standalone_settings: true,
            relay_mode: RelayMode::Default,
            relay_mode_automatic_again: false,
            relay_mode_moved: false,
            relay_cluster: String::new(),
            ice: Default::default(),
            upload_limit_kbps: default_upload_kbps(),
            download_limit_kbps: default_upload_kbps(),
            send_rate_min_mbps: default_send_rate_min(),
            send_rate_max_mbps: default_send_rate_max(),
            show_advanced: false,
            language: None,
            ui_scale: 1.0,
            panel_gap: PANEL_GAP_DEFAULT,
            gapless_panels: None,
            theme: String::new(),
            theme_colors: String::new(),
            panel_blur: None,
            static_effects: false,
            static_blur: false,
            effects_unfocused: false,
            effects_on_software: false,
            panel_opacity: None,
            banner_color: String::new(),
            render_backend: None,
            relay_test: false,
            remember_session_approvals: true,
            presets: Vec::new(),
            hide_known_apps: true,
            hide_ephemeral_ports: false,
            show_game_in_presence: true,
            discord_presence: true,
            custom_titlebar: cfg!(target_os = "windows"),
            ports_h: None,
            members_w: None,
            chat_hidden: false,
            show_supporter_badge: true,
            show_supporter_frame: true,
            show_supporter_name: true,
            show_supporter_banner: true,
            supporter_banner_style: 0,
            supporter_frame_style: 0,
            supporter_name_style: 0,
            supporter_badge_style: 0,
            badge_icon: None,
            badge_color: None,
            supporter_banner_tint: 0,
            show_supporter_since: true,
            mandatory_addons: Vec::new(),
            allow_anonymous: true,
            anonymous: false,
            gui: false,
            outside_steam: false,
            outside_steam_start: OutsideSteamStart::Ask,
            report_crashes: ReportCrashes::Ask,
            anonymous_name: default_anonymous_name(),
            anonymize_players: false,
            hidden_header: Vec::new(),
            seen_dlc: Vec::new(),
            seen_items: Vec::new(),
            news_seen: 0,
            seen_addons: Vec::new(),
            sharing_hidden: false,
            addon_settings: Default::default(),
            addon_member_settings: Default::default(),
            relay_through_me: RelayRule::default(),
            suggest_routes: true,
            pad_layout_pin: None,
            pad_pointer: true,
            relay_for_others: None,
            members_may_invite: false,
            rate_limits: RateLimits::default(),
            broadcast_mode: default_broadcast_mode(),
            broadcast_bind: default_broadcast_bind(),
            broadcast_addr: None,
            group_packets: true,
            reconnect_hold_secs: default_reconnect_hold(),
            firewall_skip_ephemeral: true,
            firewall_always_manage: false,
            dpi_scale_applied: false,
            fit_is_base: false,
            account: 0,
            cloud_changed_at: 0,
            cloud_pending: false,
            unreadable: Vec::new(),
            unreadable_copy: None,
        }
    }
}

static PATH_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

impl Config {
    #[cfg(feature = "gui")]
    pub fn look(&self) -> crate::gui::theme::Look<'_> {
        crate::gui::theme::Look {
            theme: &self.theme,
            colors: &self.theme_colors,
            panel_blur: self.panel_blur,
            panel_opacity: self.panel_opacity,
            banner: if self.theme_colors.is_empty() { "" } else { &self.banner_color },
        }
    }

    /// `--config` / PORTHOLE_CONFIG: read and write this file instead of the default one.
    pub fn use_path(path: PathBuf) {
        let _ = PATH_OVERRIDE.set(path);
    }

    pub fn path() -> Option<PathBuf> {
        if let Some(path) = PATH_OVERRIDE.get() {
            return Some(path.clone());
        }
        if let Some(path) = std::env::var_os("PORTHOLE_CONFIG").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(path));
        }
        let dirs = directories::ProjectDirs::from("", "", "porthole")?;
        Some(dirs.config_dir().join("config.toml"))
    }

    pub fn effective_app_id(&self) -> u32 {
        LAUNCH_APP_ID.get().copied().flatten().unwrap_or_else(|| self.configured_app_id())
    }

    fn configured_app_id(&self) -> u32 {
        let id = if cfg!(feature = "steam-edition") { self.app_id } else { self.standalone_app_id };
        id.map_or(porthole_steam::transport::DEFAULT_APP_ID, |id| id.get())
    }

    /// Everything the Steam transport takes from the settings; the window and the command line build it the same way.
    pub fn steam_config(&self, relay_mode: RelayMode) -> SteamConfig {
        let bytes = |mbps: f64| (mbps * 1024.0 * 1024.0) as i32;
        SteamConfig {
            app_id: self.effective_app_id(),
            relay_mode,
            force_relay_cluster: self.relay_cluster_code(),
            ice: self.ice.clone(),
            send_rate_min: bytes(self.send_rate_min_mbps),
            send_rate_max: bytes(self.send_rate_max_mbps),
            upload_limit_kbps: self.upload_limit_kbps,
            group_packets: self.group_packets,
            timeout_connected_ms: self.reconnect_hold_secs_clamped() as i32 * 1000,
            // Pre-warm the rate controller from the rate we settled at last launch (clamped against a
            // corrupt config), so a game's join burst does not ramp from cold.
            seed_rate: self.last_send_rate.min(64 * 1024 * 1024) as i32,
            ..Default::default()
        }
    }

    pub fn start_steam(&self, relay_mode: RelayMode) -> Result<SteamTransport, SteamTransportError> {
        SteamTransport::start_for_account(self.steam_config(relay_mode), |id| {
            self.signed_in(id).map(|config| {
                let mode = if relay_mode == self.relay_mode { config.relay_mode } else { relay_mode };
                (mode, config.ice)
            })
        })
    }

    /// The forced relay cluster code; empty, "auto" or "automatic" means Steam's own pick.
    pub fn relay_cluster_code(&self) -> Option<String> {
        let code = self.relay_cluster.trim();
        (!code.is_empty() && !code.eq_ignore_ascii_case("auto") && !code.eq_ignore_ascii_case("automatic")).then(|| code.to_owned())
    }

    pub fn load() -> Config {
        let Some(path) = Config::path() else { return Config::default() };
        let mut config: Config = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let copy = Config::keep_if_broken(&path, &text);
                let mut config: Config = toml::from_str(&text).unwrap_or_else(|_| Config::readable_part(&text));
                config.unreadable_copy = copy;
                for line in kept_unreadable(&text) {
                    if !config.unreadable.contains(&line) {
                        config.unreadable.push(line);
                    }
                }
                config
            }
            Err(_) => Config::default(),
        };
        // A hand-edited file may carry anything; a code saved by 2.1 may be a four-letter cluster read backwards.
        config.panel_gap = config.panel_gap.min(PANEL_GAP_MAX);
        config.relay_cluster = porthole_steam::transport::unscramble_cluster(config.relay_cluster.trim());
        config.migrate();
        config
    }

    /// A file that is not TOML at all (a missing quote) reads as no settings, and the next save
    /// would write the defaults over it. A copy is kept beside it first, and the log says so.
    fn keep_if_broken(path: &std::path::Path, text: &str) -> Option<std::path::PathBuf> {
        let Err(error) = text.parse::<toml::Table>() else { return None };
        let copy = path.with_extension("toml.unreadable");
        if std::fs::read_to_string(&copy).is_ok_and(|kept| kept == text) {
            return Some(copy);
        }
        let kept = write_whole(&copy, text).is_ok();
        let first = error.to_string().lines().next().unwrap_or_default().to_owned();
        eprintln!(
            "porthole: {} cannot be read ({first}); the defaults are used{}",
            path.display(),
            if kept { format!(", and a copy of the file is kept as {}", copy.display()) } else { String::new() }
        );
        kept.then_some(copy)
    }

    /// One value this build cannot read (a typo, or a newer version's choice) costs that value, not
    /// every setting. It goes back into the file as a comment at the next save.
    fn readable_part(text: &str) -> Config {
        let (Ok(table), Ok(toml::Value::Table(mut kept))) = (text.parse::<toml::Table>(), toml::Value::try_from(Config::default())) else {
            return Config::default();
        };
        kept.remove("standalone_settings");
        let mut unreadable = Vec::new();
        for (key, value) in table {
            let mut trial = kept.clone();
            trial.insert(key.clone(), value.clone());
            if toml::Value::Table(trial.clone()).try_into::<Config>().is_ok() {
                kept = trial;
            } else if let Ok(line) = toml::to_string(&toml::Table::from_iter([(key, value)])) {
                unreadable.extend(line.lines().map(str::to_owned));
            }
        }
        eprintln!("settings: {} line(s) could not be read; they are kept as comments at the end of the file", unreadable.len());
        let mut config: Config = toml::Value::Table(kept).try_into().unwrap_or_default();
        config.unreadable = unreadable;
        config
    }

    fn migrate(&mut self) {
        self.standalone_settings = true;
        // 3.1.1 made Prefer relay the default and moved every Automatic to it; direct routes
        // that stop carrying data now fall back to the relays by themselves.
        if !self.relay_mode_automatic_again {
            self.relay_mode_automatic_again = true;
            if self.relay_mode_moved && self.relay_mode == RelayMode::PreferRelay {
                self.relay_mode = RelayMode::Default;
            }
        }
        if self.relay_for_others.take() == Some(false) {
            self.relay_through_me = RelayRule::Off;
        }
        if let Some(lan) = self.addon_settings.get_mut("virtual-lan")
            && let Some(value) = lan.remove("discovery_boost")
        {
            lan.entry("lan_discovery".to_owned()).or_insert(value);
        }
        // Saved by a build that kept the spaces typed into a password.
        self.last_password = porthole_core::protocol::password_text(&self.last_password);
        for preset in &mut self.presets {
            preset.password = preset.password.as_deref().map(porthole_core::protocol::password_text);
        }
    }

    /// The settings that follow the player, without any stamp, for change detection.
    pub fn shared_settings(&self) -> String {
        self.shared_table().map(|t| toml::to_string(&t).unwrap_or_default()).unwrap_or_default()
    }

    /// The Steam Cloud file: the shared settings and when they changed.
    pub fn cloud_settings(&self) -> String {
        let Some(mut table) = self.shared_table() else { return String::new() };
        table.insert(CLOUD_STAMP.into(), toml::Value::Integer(self.cloud_changed_at as i64));
        toml::to_string(&table).unwrap_or_default()
    }

    /// Every setting that differs from its default, one per line, for a snapshot. A new setting
    /// shows up here by itself.
    pub fn changed_settings(&self) -> String {
        let (Ok(toml::Value::Table(mine)), Ok(toml::Value::Table(defaults))) = (toml::Value::try_from(self), toml::Value::try_from(Config::default())) else {
            return String::new();
        };
        let mut out = String::new();
        for (key, value) in &mine {
            if defaults.get(key) == Some(value) || SNAPSHOT_SKIP.contains(&key.as_str()) {
                continue;
            }
            let shown = match value {
                toml::Value::Boolean(_) | toml::Value::Integer(_) => value.to_string(),
                // An f32 widened to f64 prints 17 digits, which the id mask then takes for a Steam id.
                toml::Value::Float(f) => format!("{:.3}", f).trim_end_matches('0').trim_end_matches('.').to_owned(),
                _ if SNAPSHOT_TEXT.contains(&key.as_str()) => value.to_string(),
                toml::Value::Table(addons) if key == "addon_settings" => addon_settings_shown(addons),
                toml::Value::String(_) => "(changed)".to_owned(),
                toml::Value::Array(list) => format!("(changed, {} entries)", list.len()),
                toml::Value::Table(table) => format!("(changed, {} entries)", table.len()),
                toml::Value::Datetime(_) => "(changed)".to_owned(),
            };
            out.push_str(&format!("{key} = {shown}\n"));
        }
        for key in defaults.keys().filter(|k| !mine.contains_key(*k)) {
            out.push_str(&format!("{key} = (unset)\n"));
        }
        if out.is_empty() { "all at their defaults\n".to_owned() } else { out }
    }

    /// How many shared settings differ from the defaults.
    fn customised(table: &toml::Table) -> usize {
        let Some(defaults) = Config::default().shared_table() else { return 0 };
        table
            .iter()
            .filter(|(key, value)| match defaults.get(*key) {
                Some(default) => default != *value,
                None => SHARED_OPTIONAL.contains(&key.as_str()),
            })
            .count()
    }

    fn shared_table(&self) -> Option<toml::Table> {
        let toml::Value::Table(mut table) = toml::Value::try_from(self).ok()? else { return None };
        table.retain(|key, _| !stays_here(key));
        Some(table)
    }

    /// Takes another machine's settings when they changed after ours; keys it lacks (an older
    /// version) keep our values. True when anything was taken.
    pub fn merge_cloud_settings(&mut self, blob: &str) -> bool {
        let Ok(mut cloud) = blob.parse::<toml::Table>() else { return false };
        let stamp = cloud.remove(CLOUD_STAMP).and_then(|v| v.as_integer()).unwrap_or(0).max(0) as u64;
        // A machine that never synced has no stamp to compare: whichever side was set up more
        // wins, so a fresh install started first cannot wipe the look chosen elsewhere.
        let newer = if self.cloud_changed_at == 0 {
            let theirs = Config::customised(&cloud);
            let ours = self.shared_table().map_or(0, |t| Config::customised(&t));
            theirs >= ours
        } else {
            stamp > self.cloud_changed_at
        };
        if !newer {
            // Ours stays and goes up next; on the first sync it carries the other machine's lists too.
            if self.cloud_changed_at == 0 {
                let theirs = Config::default().with_cloud_values(cloud);
                self.combine_lists(&theirs);
            }
            return false;
        }
        let mut merged = self.with_cloud_values(cloud);
        merged.cloud_changed_at = stamp;
        // The first sync after an upgrade combines the lists: each machine kept its own favourites,
        // hosts and dismissed notices until now, and none of them should be lost.
        if self.cloud_changed_at == 0 {
            merged.combine_lists(self);
        }
        *self = merged;
        true
    }

    /// Whether the shared settings hold more than the cloud copy, after taking it: the first sync's
    /// combined lists, which then have to go up too.
    pub fn ahead_of_cloud(&self, blob: &str) -> bool {
        let Ok(mut cloud) = blob.parse::<toml::Table>() else { return false };
        cloud.remove(CLOUD_STAMP);
        Config::default().with_cloud_values(cloud).shared_settings() != self.shared_settings()
    }

    /// These settings with the cloud copy's shared values over them. One by one, so a value this
    /// version cannot read (a newer one's new option) is skipped instead of losing every setting.
    fn with_cloud_values(&self, cloud: toml::Table) -> Config {
        let Ok(toml::Value::Table(mut mine)) = toml::Value::try_from(self) else { return self.clone() };
        for key in SHARED_OPTIONAL {
            if !cloud.contains_key(*key) {
                mine.remove(*key);
            }
        }
        for (key, value) in cloud {
            let known = mine.contains_key(&key) || SHARED_OPTIONAL.contains(&key.as_str());
            if stays_here(&key) || !known {
                continue;
            }
            let mut trial = mine.clone();
            trial.insert(key.clone(), value.clone());
            if toml::Value::Table(trial).try_into::<Config>().is_ok() {
                mine.insert(key, value);
            }
        }
        let mut merged = toml::Value::Table(mine).try_into::<Config>().unwrap_or_else(|_| self.clone());
        merged.outside_steam = self.outside_steam;
        merged.anonymous = self.anonymous;
        merged
    }

    pub(crate) fn combine_lists(&mut self, other: &Config) {
        fn union<T: PartialEq + Clone>(into: &mut Vec<T>, from: &[T]) {
            for item in from {
                if !into.contains(item) {
                    into.push(item.clone());
                }
            }
        }
        union(&mut self.favourite_friends, &other.favourite_friends);
        union(&mut self.seen_dlc, &other.seen_dlc);
        union(&mut self.seen_items, &other.seen_items);
        self.news_seen = self.news_seen.max(other.news_seen);
        union(&mut self.seen_addons, &other.seen_addons);
        for host in &other.recent_hosts {
            if !self.recent_hosts.iter().any(|h| h.steam_id == host.steam_id) {
                self.recent_hosts.push(host.clone());
            }
        }
        self.recent_hosts.sort_by(|a, b| b.joined_at.cmp(&a.joined_at));
        self.recent_hosts.truncate(RECENT_HOSTS_MAX);
        for host in &other.favourite_hosts {
            match self.favourite_hosts.iter_mut().find(|h| h.steam_id == host.steam_id) {
                Some(mine) if mine.seen_at < host.seen_at => *mine = host.clone(),
                Some(_) => {}
                None => self.favourite_hosts.push(host.clone()),
            }
        }
        self.favourite_hosts.retain(|h| self.favourite_friends.contains(&h.steam_id));
        self.favourite_hosts.sort_by_key(|h| std::cmp::Reverse(h.seen_at));
        self.favourite_hosts.truncate(FAVOURITE_HOSTS_MAX);
    }

    /// The settings once `account` signs in, or None when they are already its own. Only this
    /// computer's settings come along from another account; the rest is what `account` left here,
    /// or the defaults for an account new to this computer.
    pub fn signed_in(&self, account: u64) -> Option<Config> {
        if account == self.account {
            return None;
        }
        if self.account == 0 {
            return Some(Config { account, ..self.clone() });
        }
        let kept = Config::path().and_then(|path| std::fs::read_to_string(parked_path(&path, account)).ok());
        Some(self.switched_to(account, kept.as_deref()))
    }

    fn switched_to(&self, account: u64, kept: Option<&str>) -> Config {
        let (Ok(toml::Value::Table(mine)), Ok(toml::Value::Table(mut next))) = (toml::Value::try_from(self), toml::Value::try_from(Config::default())) else {
            return Config { account, ..Config::default() };
        };
        next.retain(|key, _| !computers(key));
        next.extend(mine.into_iter().filter(|(key, _)| computers(key)));
        let parked = kept.and_then(|text| text.parse::<toml::Table>().ok());
        let legacy_relay = parked.as_ref().is_some_and(|table| !table.contains_key("relay_mode"));
        // One by one, as with the cloud copy: a value this version cannot read costs only that value.
        for (key, value) in parked.unwrap_or_default() {
            if computers(&key) {
                continue;
            }
            let mut trial = next.clone();
            trial.insert(key.clone(), value.clone());
            if toml::Value::Table(trial).try_into::<Config>().is_ok() {
                next.insert(key, value);
            }
        }
        let mut config: Config = toml::Value::Table(next).try_into().unwrap_or_default();
        // Older parked profiles relied on the computer's relay preference.
        if legacy_relay {
            config.relay_mode = self.relay_mode;
        }
        config.account = account;
        config.anonymous = self.anonymous;
        config.outside_steam = self.outside_steam;
        config.unreadable = self.unreadable.clone();
        config.unreadable_copy = self.unreadable_copy.clone();
        config
    }

    /// Keeps this account's own settings beside the file while another account uses it.
    pub fn park(&self) {
        if self.account == 0 {
            return;
        }
        let Some(path) = Config::path() else { return };
        let _ = write_whole(&parked_path(&path, self.account), &self.account_part());
    }

    fn account_part(&self) -> String {
        let Ok(toml::Value::Table(mut table)) = toml::Value::try_from(self) else { return String::new() };
        table.retain(|key, _| !computers(key));
        toml::to_string_pretty(&table).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = self.try_save();
    }

    pub fn addon_member_value(&self, addon: &str, key: &str, member: u64) -> Option<u16> {
        self.addon_member_settings.get(addon)?.get(key)?.get(&member.to_string()).copied()
    }

    pub fn set_addon_member_value(&mut self, addon: &str, key: &str, member: u64, value: Option<u16>) {
        if let Some(value) = value {
            self.addon_member_settings.entry(addon.to_owned()).or_default()
                .entry(key.to_owned()).or_default().insert(member.to_string(), value);
        } else if let Some(settings) = self.addon_member_settings.get_mut(addon)
            && let Some(members) = settings.get_mut(key)
        {
            members.remove(&member.to_string());
            if members.is_empty() {
                settings.remove(key);
                if settings.is_empty() {
                    self.addon_member_settings.remove(addon);
                }
            }
        }
    }

    /// `save` for callers that tell the user it worked.
    pub fn try_save(&self) -> std::io::Result<()> {
        SAVED.store(true, std::sync::atomic::Ordering::Relaxed);
        let Some(path) = Config::path() else { return Err(std::io::Error::other("no settings folder")) };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        if !self.unreadable.is_empty() {
            text.push_str(&format!("\n{UNREADABLE_MARK}\n"));
            for line in &self.unreadable {
                text.push_str(&format!("# {line}\n"));
            }
        }
        write_whole(&path, &text)
    }

    /// Snaps to a 0.1 step and clamps to range; rejects NaN/Inf a hand-edited config.toml might carry.
    pub fn clamp_scale(v: f32) -> f32 {
        if !v.is_finite() {
            return 1.0;
        }
        ((v * 10.0).round() / 10.0).clamp(UI_SCALE_MIN, UI_SCALE_MAX)
    }

    /// Reconnect-hold clamped to the safe range (guards a hand-edited config and keeps the write-stall invariant); this is what is sent to the transport.
    pub fn reconnect_hold_secs_clamped(&self) -> u32 {
        self.reconnect_hold_secs.clamp(RECONNECT_HOLD_MIN, RECONNECT_HOLD_MAX)
    }

    pub fn auto_approve_set(&self) -> HashSet<(PortProto, u16)> {
        self.auto_approve_ports
            .iter()
            .map(|s| {
                let proto = if s.proto == "udp" { PortProto::Udp } else { PortProto::Tcp };
                (proto, s.port)
            })
            .collect()
    }

    /// Passwords stay on this machine, like last_password.
    pub fn presets_blob(&self) -> String {
        let presets = self.presets.iter().map(|p| PortPreset { password: None, ..p.clone() }).collect();
        toml::to_string(&PresetFile { presets }).unwrap_or_default()
    }

    /// By name: incoming overwrites, local-only kept. Returns whether anything changed.
    pub fn merge_presets_blob(&mut self, blob: &str) -> bool {
        let Ok(file) = toml::from_str::<PresetFile>(blob) else { return false };
        let mut changed = false;
        for preset in file.presets {
            match self.presets.iter_mut().find(|p| p.name == preset.name) {
                Some(existing) if *existing != PortPreset { password: existing.password.clone(), ..preset.clone() } => {
                    *existing = PortPreset { password: existing.password.clone(), ..preset };
                    changed = true;
                }
                Some(_) => {}
                None => {
                    self.presets.push(preset);
                    changed = true;
                }
            }
        }
        changed
    }
}

// --- CLI access to config.toml (`porthole config ...`), the same file the GUI uses. Generic via
// serde/TOML, so every setting is reachable with no per-field code. ---

/// Single-file mounts may require an in-place write. Otherwise replace the file atomically.
fn write_whole(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};

    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let result = match tempfile::NamedTempFile::new_in(parent) {
        Ok(mut staged) => {
            staged.write_all(text.as_bytes())?;
            staged.as_file().sync_all()?;
            staged.persist(path).map(|_| ()).map_err(|e| e.error)
        }
        Err(error) => Err(error),
    };
    match result {
        Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::ResourceBusy) => {}
        other => return other,
    }

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)?;
    file.sync_all()
}

/// Where an account's own settings wait while another account uses the file: beside it, named
/// after the account.
fn parked_path(config: &std::path::Path, account: u64) -> PathBuf {
    config.with_extension(format!("{account}.toml"))
}

/// The settings for the account a command-line run just signed in with, switched on disk the
/// way the window does it.
pub fn signed_in_now(account: u64) -> Config {
    let config = Config::load();
    let Some(next) = config.signed_in(account) else { return config };
    config.park();
    next.save();
    next
}

/// Settings that are left out of the file while on Auto; `config` still knows them by name.
const OPTIONAL_KEYS: &[&str] = &["app_id", "standalone_app_id", "language", "panel_blur", "panel_opacity", "render_backend", "ports_h", "members_w", "broadcast_addr", "badge_icon", "badge_color"];

fn config_as_toml(cfg: &Config) -> Result<toml::Value, String> {
    toml::Value::try_from(cfg).map_err(|e| format!("could not read settings: {e}"))
}

fn toml_get<'a>(v: &'a toml::Value, parts: &[&str]) -> Option<&'a toml::Value> {
    match parts.split_first() {
        None => Some(v),
        Some((head, rest)) => match v {
            toml::Value::Table(t) => toml_get(t.get(*head)?, rest),
            // An array of tables (like `presets`) is indexed by its entries' `name`, so `presets.<name>.<field>` reaches one.
            toml::Value::Array(a) => {
                let item = a.iter().find(|e| e.get("name").and_then(toml::Value::as_str) == Some(*head))?;
                toml_get(item, rest)
            }
            _ => None,
        },
    }
}

/// `open` = inside an open-ended map (addon_settings), where missing levels are created instead of
/// rejected as a typo.
fn toml_set(v: &mut toml::Value, parts: &[&str], new: toml::Value, open: bool) -> Result<(), String> {
    match parts.split_first() {
        None => Err(crate::cli_text::tr("cli_cfg_empty_key")),
        Some((head, [])) => {
            let table = v.as_table_mut().ok_or_else(|| crate::cli_text::tr("cli_cfg_not_a_group"))?;
            // Not `open`: only an existing field may be set, so a typo errors instead of being silently dropped.
            if !open && !table.contains_key(*head) && !(parts.len() == 1 && OPTIONAL_KEYS.contains(head)) {
                return Err(crate::cli_text::tr("cli_cfg_unknown_setting").replace("{key}", head));
            }
            table.insert((*head).to_string(), new);
            Ok(())
        }
        // `presets.<name>...`: find the entry by name and set within it.
        Some((head, rest)) if v.is_array() => {
            let item = v
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|e| e.get("name").and_then(toml::Value::as_str) == Some(*head))
                .ok_or_else(|| crate::cli_text::tr("cli_cfg_no_entry").replace("{name}", head))?;
            toml_set(item, rest, new, open)
        }
        Some((head, rest)) => {
            let table = v.as_table_mut().ok_or_else(|| crate::cli_text::tr("cli_cfg_not_a_group"))?;
            let child_open = open || *head == "addon_settings";
            if child_open {
                table
                    .entry((*head).to_string())
                    .or_insert_with(|| toml::Value::Table(Default::default()));
            }
            let child = table.get_mut(*head).ok_or_else(|| crate::cli_text::tr("cli_cfg_unknown_setting").replace("{key}", head))?;
            toml_set(child, rest, new, child_open)
        }
    }
}

fn toml_remove(v: &mut toml::Value, parts: &[&str]) {
    let Some(table) = v.as_table_mut() else { return };
    match parts.split_first() {
        Some((head, [])) => {
            table.remove(*head);
        }
        Some((head, rest)) => {
            if let Some(child) = table.get_mut(*head) {
                toml_remove(child, rest);
                if child.as_table().is_some_and(|t| t.is_empty()) {
                    table.remove(*head);
                }
            }
        }
        None => {}
    }
}

fn parse_value(s: &str) -> toml::Value {
    if let Ok(b) = s.parse::<bool>() {
        return toml::Value::Boolean(b);
    }
    if let Ok(i) = s.parse::<i64>() {
        return toml::Value::Integer(i);
    }
    if let Ok(f) = s.parse::<f64>() {
        return toml::Value::Float(f);
    }
    toml::Value::String(s.to_string())
}

fn save_validated(root: toml::Value, key: &str) -> Result<(), String> {
    let text = toml::to_string(&root).map_err(|e| e.to_string())?;
    let mut cfg: Config =
        toml::from_str(&text).map_err(|e| crate::cli_text::tr("cli_cfg_invalid_value").replace("{key}", key).replace("{error}", &e.to_string()))?;
    if matches!(key, "ice.mode" | "connection_method") {
        cfg.ice.validate().map_err(|e| e.to_string())?;
    }
    let before = Config::load();
    stamp_shared_change(&before, &mut cfg);
    cfg.unreadable = before.unreadable;
    cfg.try_save().map_err(|e| format!("could not write the settings file: {e}"))
}

/// A shared setting changed from the command line goes to Steam Cloud like one changed in the
/// window: it gets a stamp newer than the one held. A machine that never synced keeps none.
fn stamp_shared_change(before: &Config, after: &mut Config) {
    after.cloud_changed_at = before.cloud_changed_at;
    if before.cloud_changed_at != 0 && before.shared_settings() != after.shared_settings() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        after.cloud_changed_at = now.max(before.cloud_changed_at + 1);
    }
}

fn printable_config() -> Config {
    let mut cfg = Config::load();
    let id = std::num::NonZeroU32::new(cfg.configured_app_id());
    if cfg!(feature = "steam-edition") { cfg.app_id = id; }
    else { cfg.standalone_app_id = id; }
    for credential in [&mut cfg.ice.turn_users, &mut cfg.ice.turn_passwords] {
        if !credential.is_empty() {
            *credential = "********".into();
        }
    }
    cfg
}

pub fn cli_list() {
    print!("{}", toml::to_string_pretty(&printable_config()).unwrap_or_default());
}

pub fn cli_get(key: &str) -> Result<(), String> {
    let cfg = printable_config();
    if key == "connection_method" {
        println!("{}", ConnectionMethod::from_config(&cfg).keyword());
        return Ok(());
    }
    let root = config_as_toml(&cfg)?;
    let parts: Vec<&str> = key.split('.').collect();
    if toml_get(&root, &parts).is_none() && OPTIONAL_KEYS.contains(&key) {
        println!("auto");
        return Ok(());
    }
    match toml_get(&root, &parts).ok_or_else(|| crate::cli_text::tr("cli_cfg_unknown_setting").replace("{key}", key))? {
        toml::Value::String(s) => println!("{s}"),
        other => println!("{other}"),
    }
    Ok(())
}

fn save_connection_method(method: ConnectionMethod) -> Result<(), String> {
    let mut cfg = Config::load();
    (cfg.relay_mode, cfg.ice.mode) = method.modes();
    save_validated(config_as_toml(&cfg)?, "connection_method")
}

pub fn cli_set(key: &str, value: &str) -> Result<(), String> {
    if key == "connection_method" {
        let method = ConnectionMethod::parse(value)
            .ok_or("connection_method must be automatic, steam-relay, stun or turn")?;
        save_connection_method(method)?;
    } else {
        let mut root = config_as_toml(&Config::load())?;
        let parts: Vec<&str> = key.split('.').collect();
        let new = coerce_value(&root, &parts, value);
        toml_set(&mut root, &parts, new, false)?;
        save_validated(root, key)?;
    }
    let value = if matches!(key, "ice.turn_users" | "ice.turn_passwords") { "********" } else { value };
    println!("{}", crate::cli_text::tr("cli_cfg_set").replace("{key}", key).replace("{value}", value));
    Ok(())
}

/// So a numeric-looking password like "123" stays a string.
fn coerce_value(root: &toml::Value, parts: &[&str], value: &str) -> toml::Value {
    if parts.first() == Some(&"addon_settings") {
        return toml::Value::String(value.to_string());
    }
    match toml_get(root, parts) {
        Some(toml::Value::String(_)) => toml::Value::String(value.to_string()),
        Some(toml::Value::Integer(_)) => {
            value.parse::<i64>().map(toml::Value::Integer).unwrap_or_else(|_| parse_value(value))
        }
        Some(toml::Value::Float(_)) => {
            value.parse::<f64>().map(toml::Value::Float).unwrap_or_else(|_| parse_value(value))
        }
        Some(toml::Value::Boolean(_)) => {
            value.parse::<bool>().map(toml::Value::Boolean).unwrap_or_else(|_| parse_value(value))
        }
        _ => parse_value(value),
    }
}

pub fn cli_reset(key: Option<&str>) -> Result<(), String> {
    match key {
        None => {
            let before = Config::load();
            let mut reset = Config { account: before.account, ..Config::default() };
            stamp_shared_change(&before, &mut reset);
            reset.try_save().map_err(|e| format!("could not write the settings file: {e}"))?;
            println!("{}", crate::cli_text::tr("cli_cfg_reset_all"));
            Ok(())
        }
        Some("connection_method") => {
            save_connection_method(ConnectionMethod::SteamAutomatic)?;
            println!("{}", crate::cli_text::tr("cli_cfg_reset_one").replace("{key}", "connection_method"));
            Ok(())
        }
        Some(k) => {
            let parts: Vec<&str> = k.split('.').collect();
            let mut root = config_as_toml(&Config::load())?;
            if parts.first() == Some(&"addon_settings") || OPTIONAL_KEYS.contains(&k) {
                // No Config default to copy; dropping the override is the reset.
                toml_remove(&mut root, &parts);
            } else {
                let def = config_as_toml(&Config::default())?;
                let value = toml_get(&def, &parts)
                    .ok_or_else(|| crate::cli_text::tr("cli_cfg_unknown_setting").replace("{key}", k))?
                    .clone();
                toml_set(&mut root, &parts, value, false)?;
            }
            save_validated(root, k)?;
            println!("{}", crate::cli_text::tr("cli_cfg_reset_one").replace("{key}", k));
            Ok(())
        }
    }
}

/// The command words (list/get/set/...) and the dotted-key syntax stay English; the prose follows the active language.
fn config_help() -> String {
    crate::cli_text::tr("cli_cfg_help")
}

pub fn cli_interactive() {
    use std::io::Write;
    println!("{}", crate::cli_text::tr("cli_cfg_intro"));
    println!("{}", config_help());
    let stdin = std::io::stdin();
    loop {
        print!("config> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if stdin.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let line = line.trim();
        let mut it = line.splitn(3, char::is_whitespace);
        let cmd = it.next().unwrap_or("");
        let res = match cmd {
            "" => Ok(()),
            "list" => {
                cli_list();
                Ok(())
            }
            "get" => match it.next() {
                Some(k) => cli_get(k),
                None => Err(crate::cli_text::tr("cli_cfg_usage_get")),
            },
            "set" => match (it.next(), it.next()) {
                (Some(k), Some(v)) => cli_set(k, v),
                _ => Err(crate::cli_text::tr("cli_cfg_usage_set")),
            },
            "reset" => cli_reset(it.next()),
            "help" => {
                println!("{}", config_help());
                Ok(())
            }
            "quit" | "exit" => break,
            other => Err(crate::cli_text::tr("cli_cfg_unknown_command").replace("{command}", other)),
        };
        if let Err(e) = res {
            eprintln!("{e}");
        }
    }
}

// ---- route suggestion ----

pub(crate) const ROUTE_SLOW_MS: i32 = 100;
/// Offered only when it saves this much and a third of the round trip.
pub(crate) const ROUTE_GAIN_MS: i32 = 50;
/// Above this jitter, or ROUTE_BUSY_BPS, a ping is not measured fairly.
pub(crate) const ROUTE_JITTER_MS: f32 = 20.0;
pub(crate) const ROUTE_BUSY_BPS: u64 = 256 * 1024;
/// Checks in a row (10 s apart) a member must win before it is offered.
pub(crate) const ROUTE_STREAK: u8 = 3;

/// Debug only: lets a one-PC test, where every link is a few ms, see a route offered.
pub(crate) fn test_host_ping_ms() -> i32 {
    #[cfg(debug_assertions)]
    {
        std::env::var("PORTHOLE_TEST_HOST_PING_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0)
    }
    #[cfg(not(debug_assertions))]
    {
        0
    }
}

/// An addon's settings are choices and numbers, but an addon may also keep a secret in one:
/// long values and keys named like one show only that they are set.
fn addon_settings_shown(addons: &toml::Table) -> String {
    let secret = |key: &str| ["pass", "secret", "key", "token", "code"].iter().any(|word| key.to_ascii_lowercase().contains(word));
    let mut parts = Vec::new();
    for (addon, settings) in addons {
        let toml::Value::Table(settings) = settings else { continue };
        for (key, value) in settings {
            let text = value.as_str().unwrap_or_default();
            let shown = if secret(key) || text.chars().count() > 40 { "(set)".to_owned() } else { format!("{text:?}") };
            parts.push(format!("{addon}.{key} {shown}"));
        }
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn edition_app_ids_survive_migration_and_account_switching() {
        let mut config: Config = toml::from_str("app_id = 4963920\nstandalone_app_id = 123456").unwrap();
        config.migrate();
        assert_eq!(config.app_id.unwrap().get(), 4963920);
        assert_eq!(config.standalone_app_id.unwrap().get(), 123456);
        let expected = if cfg!(feature = "steam-edition") { 4963920 } else { 123456 };
        assert_eq!(config.configured_app_id(), expected);
        let next = config.switched_to(42, Some("app_id = 480\nstandalone_app_id = 999"));
        assert_eq!(next.app_id, config.app_id);
        assert_eq!(next.standalone_app_id, config.standalone_app_id);
        let saved = toml::to_string(&next).unwrap();
        assert!(saved.contains("app_id = 4963920"));
        assert!(saved.contains("standalone_app_id = 123456"));
        let mut old: Config = toml::from_str("app_id = 4963920").unwrap();
        old.migrate();
        assert_eq!(old.app_id.unwrap().get(), 4963920);
        assert!(old.standalone_app_id.is_none());
    }

    #[test]
    fn launcher_app_id_precedence() {
        use super::launch_app_id;
        assert_eq!(launch_app_id(Some("12".as_ref()), Some("34"), Some("56")), Ok(Some(12)));
        assert_eq!(launch_app_id(None, Some("34"), Some("56")), Ok(Some(34)));
        assert_eq!(launch_app_id(None, Some("0"), Some("56")), Ok(Some(56)));
        assert_eq!(launch_app_id(None, None, Some("999999999999")), Ok(None));
        assert_eq!(launch_app_id(None, None, None), Ok(None));
        for value in ["", "0", "xyz", "4294967296"] {
            assert!(launch_app_id(Some(value.as_ref()), Some("34"), None).is_err());
        }
    }

    use super::*;

    #[test]
    fn panel_layout_follows_the_theme_until_overridden() {
        let legacy: Config = toml::from_str("panel_gap = 18").unwrap();
        assert_eq!(legacy.gapless_panels, None);
        for joined in [true, false] {
            let config = Config { gapless_panels: Some(joined), ..legacy.clone() };
            let restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(restored.gapless_panels, Some(joined));
            assert_eq!(restored.panel_gap, 18);
        }
    }

    #[test]
    fn a_snapshot_shows_changed_choices_and_hides_what_was_typed() {
        assert_eq!(Config::default().changed_settings(), "all at their defaults\n");
        let mut c = Config { max_peers: 31, start_in_tray: true, relay_mode: RelayMode::ForceRelay, ..Config::default() };
        c.last_password = "hunter2".into();
        c.anonymous_name = "Someone".into();
        c.bind_address = "203.0.113.7".into();
        c.favourite_friends = vec![76561198000000001];
        c.render_backend = Some("vulkan".into());
        c.addon_settings.insert(
            "virtual-lan".into(),
            [("mtu".to_owned(), "1300".to_owned()), ("join_code".to_owned(), "abc".to_owned())].into_iter().collect(),
        );
        c.ui_scale = 0.8;
        c.dpi_scale_applied = true;
        let text = c.changed_settings();
        assert!(text.contains("ui_scale = 0.8\n") && !text.contains("dpi_scale_applied"), "{text}");
        assert!(text.contains("max_peers = 31") && text.contains("start_in_tray = true"), "{text}");
        assert!(text.contains("relay_mode = ") && text.contains("render_backend = \"vulkan\""), "{text}");
        assert!(text.contains("last_password = (changed)"), "{text}");
        assert!(text.contains("favourite_friends = (changed, 1 entries)"), "{text}");
        assert!(text.contains("virtual-lan.mtu \"1300\"") && text.contains("virtual-lan.join_code (set)"), "{text}");
        for private in ["hunter2", "Someone", "203.0.113.7", "76561198000000001", "abc"] {
            assert!(!text.contains(private), "{private} in {text}");
        }
    }

    #[test]
    fn cloud_settings_keep_trust_choices_and_a_richer_first_sync() {
        let mut open = Config { auto_approve: true, allow_anonymous: false, members_may_invite: true, cloud_changed_at: 900, ..Config::default() };
        open.theme = "haunt".into();
        let blob = open.cloud_settings();
        assert!(!blob.contains("auto_approve") && !blob.contains("allow_anonymous") && !blob.contains("members_may_invite"));
        let mut other = Config { cloud_changed_at: 100, ..Config::default() };
        let (approve, anon, invite) = (other.auto_approve, other.allow_anonymous, other.members_may_invite);
        assert!(other.merge_cloud_settings(&blob));
        assert_eq!(other.theme, "haunt");
        assert_eq!((other.auto_approve, other.allow_anonymous, other.members_may_invite), (approve, anon, invite), "what this PC lets others do stays its own");

        // First sync ever: the side with more of its own choices keeps them, and lists still combine.
        let sparse = Config { favourite_friends: vec![7], cloud_changed_at: 50, ..Config::default() }.cloud_settings();
        let mut rich = Config { theme: "haunt".into(), supporter_banner_style: 3, favourite_friends: vec![8], ..Config::default() };
        assert!(!rich.merge_cloud_settings(&sparse), "the richer local setup wins");
        assert_eq!((rich.theme.as_str(), rich.supporter_banner_style), ("haunt", 3));
        assert!(rich.favourite_friends.contains(&7) && rich.favourite_friends.contains(&8));

        // Switches that describe how this copy runs never come from elsewhere.
        let mut local = Config { anonymous: true, cloud_changed_at: 10, ..Config::default() };
        let theirs = Config { theme: "ghosts".into(), cloud_changed_at: 20, ..Config::default() }.cloud_settings();
        assert!(local.merge_cloud_settings(&theirs));
        assert!(local.anonymous && local.theme == "ghosts");
    }

    #[test]
    fn a_file_that_is_not_toml_is_copied_before_anything_overwrites_it() {
        let dir = std::env::temp_dir().join(format!("porthole-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let broken = "language = \"german\nui_scale = 1.2\n";
        Config::keep_if_broken(&path, broken);
        assert_eq!(std::fs::read_to_string(dir.join("config.toml.unreadable")).unwrap(), broken);
        Config::keep_if_broken(&path, "language = \"german\"\n");
        assert_eq!(std::fs::read_to_string(dir.join("config.toml.unreadable")).unwrap(), broken, "a file that reads is not copied");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preset_passwords_stay_on_the_machine() {
        let preset = |password: Option<&str>| PortPreset {
            name: "Valheim".into(),
            ports: Vec::new(),
            visibility: None,
            password: password.map(str::to_owned),
            max_peers: None,
            game: None,
            tracked: Vec::new(),
        };
        let desk = Config { presets: vec![preset(Some("hunter2"))], ..Config::default() };
        let blob = desk.presets_blob();
        assert!(!blob.contains("hunter2"));
        let mut deck = Config { presets: vec![preset(Some("deck-only"))], ..Config::default() };
        assert!(!deck.merge_presets_blob(&blob), "the same preset without its password is no change");
        assert_eq!(deck.presets[0].password.as_deref(), Some("deck-only"));
    }

    #[test]
    fn an_optional_setting_can_be_set_while_on_auto() {
        let mut root = config_as_toml(&Config::default()).unwrap();
        assert!(root.get("language").is_none(), "left out while on Auto");
        toml_set(&mut root, &["language"], toml::Value::String("german".into()), false).unwrap();
        let cfg: Config = root.try_into().unwrap();
        assert_eq!(cfg.language, Some(toml::Value::String("german".into()).try_into().unwrap()));
        let mut fresh = config_as_toml(&Config::default()).unwrap();
        assert!(toml_set(&mut fresh, &["langauge"], toml::Value::String("german".into()), false).is_err(), "a typo still errors");
    }

    #[test]
    fn one_unreadable_value_costs_only_that_value() {
        let text = "theme = \"haunt\"\nmax_peers = \"eight\"\nrelay_mode = \"warp\"\nlast_game = \"Valheim\"\n";
        assert!(toml::from_str::<Config>(text).is_err());
        let config = Config::readable_part(text);
        assert_eq!((config.theme.as_str(), config.last_game.as_str()), ("haunt", "Valheim"));
        assert_eq!(config.max_peers, Config::default().max_peers);
        let mut lost = config.unreadable.clone();
        lost.sort();
        assert_eq!(lost, ["max_peers = \"eight\"", "relay_mode = \"warp\""]);

        // The save puts them at the end as comments, and the next load keeps them for the save after.
        let saved = format!("{}\n{UNREADABLE_MARK}\n# max_peers = \"eight\"\n", toml::to_string_pretty(&config).unwrap());
        let again: Config = toml::from_str(&saved).unwrap();
        assert_eq!(again.max_peers, Config::default().max_peers, "a comment is not read");
        assert_eq!(kept_unreadable(&saved), ["max_peers = \"eight\""]);
    }

    #[test]
    fn each_steam_account_keeps_its_own_settings() {
        const A: u64 = 76_561_198_000_000_001;
        const B: u64 = 76_561_198_000_000_002;
        let preset: PortPreset = toml::from_str("name = \"valheim\"\nports = []").unwrap();
        let upgraded = Config { theme: "haunt".into(), ..Config::default() };
        let claimed = upgraded.signed_in(A).expect("the first account takes the file as it is");
        assert_eq!((claimed.account, claimed.theme.as_str()), (A, "haunt"));
        assert!(claimed.signed_in(A).is_none());

        let mut a = Config {
            account: A,
            theme: "haunt".into(),
            favourite_friends: vec![11, 12],
            last_password: "secret".into(),
            presets: vec![preset],
            auto_approve: true,
            cloud_changed_at: 300,
            ui_scale: 1.5,
            ..Config::default()
        };
        a.relay_cluster = "fra".into();
        a.relay_mode = RelayMode::PreferDirect;
        a.ice.turn_passwords = "private-turn".into();
        let kept = a.account_part();
        let keys: toml::Table = kept.parse().unwrap();
        assert!(kept.contains("secret") && ["ui_scale", "relay_cluster", "account"].iter().all(|k| !keys.contains_key(*k)));

        let mut b = a.switched_to(B, None);
        assert_eq!(b.account, B);
        assert_eq!(b.ice, Default::default());
        assert_eq!(b.relay_mode, RelayMode::Default);
        assert_eq!(a.switched_to(B, Some("theme = \"old\"")).relay_mode, RelayMode::PreferDirect);
        assert_eq!((b.ui_scale, b.relay_cluster.as_str()), (1.5, "fra"), "the computer's settings stay");
        assert!(b.theme.is_empty() && b.favourite_friends.is_empty() && b.last_password.is_empty() && b.presets.is_empty());
        assert!(!b.auto_approve && b.cloud_changed_at == 0, "a new account starts from the defaults");

        b.theme = "ghosts".into();
        b.ui_scale = 1.2;
        let back = b.switched_to(A, Some(&kept));
        assert_eq!(back.relay_mode, RelayMode::PreferDirect);
        assert_eq!(back.ice.turn_passwords, "private-turn");
        assert_eq!((back.account, back.theme.as_str(), back.last_password.as_str()), (A, "haunt", "secret"));
        assert_eq!((back.favourite_friends.as_slice(), back.presets.len(), back.auto_approve), ([11, 12].as_slice(), 1, true));
        assert_eq!((back.cloud_changed_at, back.ui_scale), (300, 1.2));
        assert_eq!(back.switched_to(B, Some(&b.account_part())).theme, "ghosts");
    }

    #[test]
    fn cloud_settings_carry_the_look_but_not_the_machine() {
        let mut desk = Config::default();
        desk.theme = "haunt".into();
        desk.supporter_banner_style = 2;
        desk.render_backend = Some("gl".into());
        desk.ui_scale = 1.3;
        desk.last_password = "secret".into();
        desk.ice.turn_passwords = "private-turn".into();
        assert!(!desk.changed_settings().contains("private-turn"));
        desk.last_game = "Valheim".into();
        desk.cloud_changed_at = 200;
        let blob = desk.cloud_settings();
        assert!(!blob.contains("private-turn") && !blob.contains("[ice]"));
        assert!(!blob.contains("render_backend") && !blob.contains("secret") && !blob.contains("ui_scale"));
        assert!(!blob.contains("Valheim"), "the last lobby stays on the machine that hosted it");

        let mut deck = Config { ui_scale: 0.6, cloud_changed_at: 100, ..Config::default() };
        assert!(deck.merge_cloud_settings(&blob));
        assert_eq!((deck.theme.as_str(), deck.supporter_banner_style), ("haunt", 2));
        assert_eq!((deck.ui_scale, deck.render_backend.as_deref(), deck.cloud_changed_at), (0.6, None, 200));
        assert!(!deck.merge_cloud_settings(&blob), "the same stamp again changes nothing");

        let mut newer = Config { theme: "ghosts".into(), cloud_changed_at: 300, ..Config::default() };
        assert!(!newer.merge_cloud_settings(&blob), "a newer local change wins");
        assert_eq!(newer.theme, "ghosts");

        let german = Config { language: Some(toml::Value::String("german".into()).try_into().unwrap()), cloud_changed_at: 400, ..Config::default() }.cloud_settings();
        let mut auto = Config { cloud_changed_at: 300, ..Config::default() };
        assert!(auto.merge_cloud_settings(&german));
        assert_eq!(auto.language, Some(toml::Value::String("german".into()).try_into().unwrap()), "a language chosen elsewhere arrives on an Auto machine");
        let back_to_auto = Config { cloud_changed_at: 500, ..Config::default() }.cloud_settings();
        assert!(auto.merge_cloud_settings(&back_to_auto));
        assert_eq!(auto.language, None, "Auto chosen elsewhere arrives too");

        let mut newer_file: toml::Table = german.parse().unwrap();
        newer_file.insert("saved_at".into(), toml::Value::Integer(600));
        newer_file.insert("theme".into(), toml::Value::String("ghosts".into()));
        newer_file.insert("language".into(), toml::Value::String("klingon".into()));
        let mut older = Config { cloud_changed_at: 500, ..Config::default() };
        assert!(older.merge_cloud_settings(&toml::to_string(&newer_file).unwrap()), "an unknown value does not block the rest");
        assert_eq!(older.theme, "ghosts");

        let desk_lists = Config { favourite_friends: vec![1, 2], cloud_changed_at: 700, ..Config::default() }.cloud_settings();
        let mut deck_lists = Config { favourite_friends: vec![2, 3], theme: "haunt".into(), ..Config::default() };
        deck_lists.merge_cloud_settings(&desk_lists);
        assert!(deck_lists.ahead_of_cloud(&desk_lists), "the combined lists still have to go up");
        let mut synced = Config { cloud_changed_at: 100, ..Config::default() };
        synced.merge_cloud_settings(&desk_lists);
        assert!(!synced.ahead_of_cloud(&desk_lists), "a plain take has nothing more to send");
        let mut favourites = deck_lists.favourite_friends.clone();
        favourites.sort();
        assert_eq!(favourites, vec![1, 2, 3], "the first sync keeps both machines' favourites");

        let seen = |steam_id, lobby_id, seen_at| FavouriteHost { steam_id, lobby_id, seen_at, ..FavouriteHost::default() };
        let desk_hosts = Config {
            favourite_friends: vec![1, 2],
            favourite_hosts: vec![seen(1, 501, 50), seen(2, 502, 10)],
            cloud_changed_at: 700,
            ..Config::default()
        }
        .cloud_settings();
        let mut deck_hosts = Config { favourite_friends: vec![2], favourite_hosts: vec![seen(2, 602, 20)], theme: "haunt".into(), ..Config::default() };
        deck_hosts.merge_cloud_settings(&desk_hosts);
        let mut lobbies: Vec<(u64, u64)> = deck_hosts.favourite_hosts.iter().map(|h| (h.steam_id, h.lobby_id)).collect();
        lobbies.sort();
        assert_eq!(lobbies, vec![(1, 501), (2, 602)], "both machines' hosts, the later sighting of each");

        let many = |from: u64| (from..from + FAVOURITE_HOSTS_MAX as u64).map(|id| seen(id, id, id)).collect::<Vec<_>>();
        let starred = |from: u64| (from..from + FAVOURITE_HOSTS_MAX as u64).collect::<Vec<_>>();
        let full_desk = Config { favourite_friends: starred(1000), favourite_hosts: many(1000), cloud_changed_at: 700, ..Config::default() }.cloud_settings();
        let mut full_deck = Config { favourite_friends: starred(2000), favourite_hosts: many(2000), theme: "haunt".into(), ..Config::default() };
        full_deck.merge_cloud_settings(&full_desk);
        assert_eq!(full_deck.favourite_friends.len(), 2 * FAVOURITE_HOSTS_MAX, "both star sets were combined");
        assert_eq!(full_deck.favourite_hosts.len(), FAVOURITE_HOSTS_MAX, "two full lists combine into one full list");
        assert!(full_deck.favourite_hosts.iter().all(|h| h.steam_id >= 2000), "the latest sightings stay");

        let fresh_blob = Config { cloud_changed_at: 900, ..Config::default() }.cloud_settings();
        let mut set_up = Config { theme: "haunt".into(), supporter_banner_style: 2, ..Config::default() };
        assert!(!set_up.merge_cloud_settings(&fresh_blob), "a fresh install's defaults never replace a chosen look");
        assert_eq!(set_up.theme, "haunt");
    }

    #[test]
    fn addon_member_settings_stay_with_the_local_account() {
        const MEMBER: u64 = 76_561_198_000_000_003;
        let mut config = Config { account: 1, ..Config::default() };
        config.set_addon_member_value("voice", "volume", MEMBER, Some(40));
        assert_eq!(config.addon_member_value("voice", "volume", MEMBER), Some(40));
        assert!(!config.cloud_settings().contains("addon_member_settings"));

        let parked = config.account_part();
        let other = config.switched_to(2, None);
        assert_eq!(other.addon_member_value("voice", "volume", MEMBER), None);
        let mut restored = other.switched_to(1, Some(&parked));
        assert_eq!(restored.addon_member_value("voice", "volume", MEMBER), Some(40));
        restored.set_addon_member_value("voice", "volume", MEMBER, None);
        assert!(!restored.account_part().contains("addon_member_settings"));
    }


    #[test]
    fn a_saved_prefer_relay_moves_back_to_automatic_once() {
        let mut old: Config = toml::from_str("relay_mode = \"prefer_relay\"\nrelay_mode_moved = true").unwrap();
        old.migrate();
        assert_eq!(old.relay_mode, RelayMode::Default);
        let mut by_hand: Config = toml::from_str("relay_mode = \"prefer_relay\"").unwrap();
        by_hand.migrate();
        assert_eq!(by_hand.relay_mode, RelayMode::PreferRelay, "a file no 3.1.1 wrote keeps its choice");
        assert!(!toml::to_string(&by_hand).unwrap().contains("relay_mode_moved"));
        let mut chosen: Config = toml::from_str("relay_mode = \"prefer_relay\"\nrelay_mode_automatic_again = true").unwrap();
        chosen.migrate();
        assert_eq!(chosen.relay_mode, RelayMode::PreferRelay, "Prefer relay picked after the move stays");
        let mut automatic: Config = toml::from_str("relay_mode = \"default\"").unwrap();
        automatic.migrate();
        assert_eq!(automatic.relay_mode, RelayMode::Default, "an Automatic from before 3.1.1 is not moved to relays");
        for (saved, kept) in [("force_relay", RelayMode::ForceRelay), ("prefer_direct", RelayMode::PreferDirect)] {
            let mut c: Config = toml::from_str(&format!("relay_mode = \"{saved}\"")).unwrap();
            c.migrate();
            assert_eq!(c.relay_mode, kept);
        }
        assert_eq!(Config::default().relay_mode, RelayMode::Default);
    }

    #[test]
    fn relaying_turned_off_stays_off_and_the_old_key_is_dropped() {
        let mut c: Config = toml::from_str("relay_for_others = false").unwrap();
        c.migrate();
        assert_eq!(c.relay_through_me, RelayRule::Off);
        assert!(!toml::to_string(&c).unwrap().contains("relay_for_others"));
        let mut c: Config = toml::from_str("relay_for_others = true").unwrap();
        c.migrate();
        assert_eq!(c.relay_through_me, RelayRule::Friends);
    }

    #[test]
    fn a_renamed_addon_setting_keeps_its_value() {
        let mut c = Config::default();
        c.addon_settings.entry("virtual-lan".into()).or_default().insert("discovery_boost".into(), "off".into());
        c.migrate();
        let lan = &c.addon_settings["virtual-lan"];
        assert_eq!(lan.get("lan_discovery").map(String::as_str), Some("off"));
        assert!(!lan.contains_key("discovery_boost"));
    }


    #[test]
    fn roundtrips_through_toml() {
        let cfg = Config {
            close_action: CloseAction::Tray,
            start_in_tray: true,
            max_peers: 16,
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), cfg);
    }

    #[test]
    fn missing_fields_fall_back_to_default() {
        let cfg: Config = toml::from_str("max_peers = 4").unwrap();
        assert_eq!(cfg.max_peers, 4);
        assert_eq!(cfg.close_action, CloseAction::Ask);
        assert_eq!(cfg.bind_address, "127.0.0.1");
    }

    #[test]
    fn empty_input_is_default() {
        let mut config: Config = toml::from_str("").unwrap();
        assert!(!config.standalone_settings);
        config.standalone_settings = true;
        assert_eq!(config, Config::default());
    }

    #[test]
    fn ui_scale_defaults_and_clamps() {
        assert_eq!(Config::default().ui_scale, 1.0);
        assert_eq!(Config::clamp_scale(f32::NAN), 1.0);
        assert_eq!(Config::clamp_scale(f32::INFINITY), 1.0);
        assert_eq!(Config::clamp_scale(0.3), UI_SCALE_MIN);
        assert_eq!(Config::clamp_scale(3.0), UI_SCALE_MAX);
        assert_eq!(Config::clamp_scale(1.24), 1.2);
    }

    #[test]
    fn preset_blob_merges_by_name() {
        let mut src = Config::default();
        src.presets.push(PortPreset {
            name: "mc".into(),
            ports: vec![PortSpec { proto: "tcp".into(), host: "127.0.0.1".into(), port: 25565, offer: None }],
            visibility: None,
            password: None,
            max_peers: None,
            game: None,
            tracked: vec![],
        });
        let blob = src.presets_blob();

        let mut dst = Config::default();
        dst.presets.push(PortPreset {
            name: "local".into(),
            ports: vec![],
            visibility: None,
            password: None,
            max_peers: None,
            game: None,
            tracked: vec![],
        });
        assert!(dst.merge_presets_blob(&blob));
        assert_eq!(dst.presets.len(), 2);
        assert!(!dst.merge_presets_blob(&blob));
    }
}
