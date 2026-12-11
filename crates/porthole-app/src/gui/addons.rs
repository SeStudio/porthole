//! Luau addon host. Permissions come from the tier folder (bundled/ and user/ are privileged,
//! workshop/ gets no helpers, disk or downloads) intersected with the manifest. VMs run on the UI
//! thread under a memory limit and a per-callback time budget; helper output is pumped back onto
//! the UI thread so nothing touches a VM off-thread.
#![allow(dead_code)] // wired into the app in the following slice

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::{Function, IntoLuaMulti, Lua, Table, VmState};
use porthole_sidecar::Frame;
use serde::Deserialize;

use super::controller::{queue_frame, DgramSink};

/// Pushes a helper's outbound datagram to the controller thread.
pub type DgramOut = Arc<dyn Fn(String, u64, Vec<u8>) + Send + Sync>;

/// Frames waiting for a helper's writer; past this the newest are dropped, as unreliable delivery means.
const SINK_QUEUE: usize = 512;

/// Contract version of the `porthole` table. Bump on any change that breaks a call signature or
/// callback payload; an addon asking for a newer one is refused with a reason.
pub const API_VERSION: u32 = 1;

const MANIFEST_MAX_BYTES: u64 = 64 << 10;
const SCRIPT_MAX_BYTES: u64 = 1 << 20;
/// What an addon's VM may hold when its manifest names no `memory_mb`, and the most one may name.
const DEFAULT_MEMORY_MB: u32 = 8;
const MAX_MEMORY_MB: u32 = 256;
// The VMs run on the UI thread, so a runaway callback would freeze the window: every Lua entry
// carries a wall-clock budget (the interrupt hook). Blocking host fns (loopback connects) extend it.
const CALL_BUDGET: Duration = Duration::from_millis(100);

/// Time in Porthole's own blocking calls (spawns wait on Windows AV scans) is not charged.
struct HostTime {
    deadline: Rc<Cell<Instant>>,
    cpu: Rc<Cell<CpuBudget>>,
    started: Instant,
    cpu_started: Duration,
}

impl HostTime {
    fn start(shared: &Shared) -> HostTime {
        HostTime { deadline: shared.deadline.clone(), cpu: shared.cpu.clone(), started: Instant::now(), cpu_started: thread_cpu() }
    }
}

impl Drop for HostTime {
    fn drop(&mut self) {
        self.deadline.set(self.deadline.get() + self.started.elapsed());
        let mut cpu = self.cpu.get();
        cpu.start += thread_cpu().saturating_sub(self.cpu_started);
        self.cpu.set(cpu);
    }
}

#[derive(Clone, Copy)]
struct CpuBudget {
    start: Duration,
    allowed: Duration,
}

impl CpuBudget {
    fn starting_now(allowed: Duration) -> CpuBudget {
        CpuBudget { start: thread_cpu(), allowed }
    }
}

/// A syscall, so read only after the wall-clock deadline passes.
#[cfg(unix)]
fn thread_cpu() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes one timespec into the one we pass.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[cfg(windows)]
fn thread_cpu() -> Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: GetCurrentThread is a pseudo-handle; the four FILETIMEs are ours to fill.
    unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

#[cfg(not(any(unix, windows)))]
fn thread_cpu() -> Duration {
    Duration::ZERO
}
const LOAD_BUDGET: Duration = Duration::from_millis(1000);
const SOCKETS_MAX: usize = 8;
const MEMBER_FIELDS_MAX: usize = 8;
const LOOPBACK_TIMEOUT: Duration = Duration::from_millis(400);
const FETCH_MAX_BYTES: u64 = 256 << 20;
const FETCH_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const FETCH_PROGRESS_STEP: u64 = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Privileged,
    Restricted,
}

/// Each capability with the lowest tier that may hold it. `system` implies `identity`.
const CAPABILITIES: &[(&str, Tier)] = &[
    ("ui", Tier::Restricted),
    ("identity", Tier::Restricted),
    ("roster", Tier::Restricted),
    ("net", Tier::Restricted),
    // Launching a helper binary, downloading files, and touching the filesystem or
    // Porthole's ports are the real trust boundary, so only privileged tiers get them.
    ("run_helper", Tier::Privileged),
    ("fetch", Tier::Privileged),
    ("system", Tier::Privileged),
    // A native helper process on a local socket, with its own data-plane datagrams.
    ("sidecar", Tier::Privileged),
];

impl Tier {
    fn allows(self, cap: &str) -> bool {
        match CAPABILITIES.iter().find(|(name, _)| *name == cap) {
            Some((_, Tier::Privileged)) => matches!(self, Tier::Privileged),
            Some((_, Tier::Restricted)) => true,
            None => false,
        }
    }
}

pub struct ToggleView {
    pub addon: usize,
    pub slot: usize,
    pub label: String,
    pub description: String,
    pub on: bool,
}

/// Addon UI as data: the app draws it, so a crashed addon can't break the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Column(Vec<Node>),
    Row(Vec<Node>),
    Text { text: String, muted: bool },
    /// A line tinted by level: "info", "ok", "warn" or "error".
    Status { level: String, text: String },
    Toggle { id: String, label: String, on: bool, description: String },
    Button { id: String, label: String, primary: bool, icon: String },
    Settings,
    Chip { text: String },
    Link { text: String, url: String },
    Progress { fraction: f32, text: String },
}

impl Node {
    fn count(&self) -> usize {
        match self {
            Node::Column(children) | Node::Row(children) => 1 + children.iter().map(Node::count).sum::<usize>(),
            _ => 1,
        }
    }

    /// Flip the toggle called `id` so the control doesn't snap back before the addon renders again.
    fn set_toggle(&mut self, id: &str, value: bool) {
        match self {
            Node::Column(children) | Node::Row(children) => children.iter_mut().for_each(|c| c.set_toggle(id, value)),
            Node::Toggle { id: mine, on, .. } if mine == id => *on = value,
            _ => {}
        }
    }
}

pub struct SectionView {
    pub addon: usize,
    pub section: usize,
    pub addon_name: String,
    /// "<addon>/<title>", stable across runs, for the user's layout map.
    pub id: String,
    pub title: String,
    pub tree: Node,
}

struct LobbySetting {
    addon: usize,
    id: usize,
    key: String,
    label: String,
    description: String,
    keys: TextKeys,
}

pub struct LobbySettingView {
    pub addon: usize,
    pub addon_name: String,
    pub id: usize,
    pub label: String,
    pub description: String,
    pub on: bool,
}

struct Section {
    addon: usize,
    id: usize,
    region: String,
    title: String,
    title_key: Option<String>,
    tree: Option<Node>,
}

/// String keys, so a language switch can redo the label.
#[derive(Default, Clone)]
struct TextKeys {
    label: Option<String>,
    description: Option<String>,
}

impl TextKeys {
    fn read(opts: &Table, label: &str, description: &str) -> TextKeys {
        TextKeys { label: opts.get(label).ok(), description: opts.get(description).ok() }
    }
}

const TREE_NODES_MAX: usize = 200;
/// Buttons one addon may put in its settings card; a cap against a runaway script, not a style rule.
/// Handlers one addon may register per event: each gets its own time budget when called.
const HOOKS_MAX: usize = 8;
const ACTIONS_MAX: usize = 512;
const SETTING_ACTIONS_MAX: usize = 8;
const TREE_TEXT_MAX: usize = 4096;
const TREE_DEPTH_MAX: usize = 8;
const TABS_PER_REGION_MAX: usize = 4;

pub enum Action {
    Log { addon: String, message: String },
    /// A user-visible notification an addon raised. Level is info, warn, or error.
    Notify { addon: String, level: String, message: String },
    /// Opaque data for the same addon on other members, routed through the host (`to` = 0 = everyone else).
    SendAddonMsg { addon: String, to: u64, data: Vec<u8> },
    SharePort { proto: String, port: u16, label: Option<String> },
    /// Approve an offered port (peer side) onto a chosen local port (None = any).
    ApprovePort { proto: String, port: u16, local: Option<u16> },
    Prompt(Prompt),
    DismissPrompt(u64),
    SidecarSink { addon: String, sink: Option<DgramSink> },
    /// An addon changed one of its own settings; the app keeps it.
    SettingSaved { addon: String, key: String, value: String },
}

#[derive(Clone, Debug)]
pub struct Prompt {
    pub id: u64,
    pub addon: String,
    pub kind: PromptKind,
}

#[derive(Clone, Debug)]
pub enum PromptKind {
    Confirm { title: String, message: String, ok: String, cancel: Option<String> },
    /// A command that would run with administrator rights; `command` is the exact line the user
    /// can copy and run. The addon may add a line of its own and a button for another way.
    /// `password`: no system password window can appear here, so the card takes the password.
    Elevate { command: String, tip: Option<String>, alternative: Option<String>, password: Password },
}

/// Where the card's password goes, if the card asks for one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Password {
    No,
    /// To polkit, through our own agent answering pkexec; `wrong` after a failed try.
    Polkit { wrong: bool },
    /// To sudo, where there is no pkexec at all.
    Sudo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptAnswer {
    Yes,
    No,
    /// The user ran the command themselves; the addon carries on with no child to watch.
    Manual,
    /// The addon's other way (its `alternative` button): nothing runs; the addon hears "alternative".
    Alternative,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberField {
    pub addon: usize,
    /// Stable id; the label is translated and can change.
    pub key: String,
    pub label: String,
    pub value: String,
    pub icon: String,
}

#[derive(Clone)]
pub(super) struct MemberSlider {
    pub addon: usize,
    pub key: String,
    pub label: String,
    pub min: u16,
    pub max: u16,
    pub step: u16,
    pub default: u16,
    pub unit: String,
    label_key: Option<String>,
    command: String,
}

impl MemberSlider {
    pub(super) fn value(&self, config: &crate::config::Config, addon: &str, member: u64) -> u16 {
        config.addon_member_value(addon, &self.key, member).unwrap_or(self.default).clamp(self.min, self.max)
    }
}

pub struct AddonEntry {
    pub name: String,
    pub title: String,
    pub version: String,
    pub author: String,
    pub tier: String,
    pub dir: PathBuf,
    pub enabled: bool,
    pub error: Option<String>,
    pub summary: String,
    /// (locale key, argument) pairs, e.g. ("addon_power_runs_admin", "porthole-lan").
    pub powers: Vec<(String, String)>,
    pub settings: Vec<SettingSpec>,
    pub lobby_role: Option<String>,
    pub platforms: Vec<String>,
    /// A theme pack's themes, by file stem; empty for a script addon.
    pub themes: Vec<String>,
    /// The help window's tab for this addon: its name and (title, body) sections, from the
    /// strings help_tab, help_<n>_title and help_<n>_body. Empty: no tab.
    pub help_tab: String,
    pub help: Vec<(String, String)>,
    /// See Manifest::hot_reload.
    pub hot_reload: bool,
    pub live_settings: bool,
}

#[derive(Default)]
struct Context {
    role: String,
    steam_id: String,
    /// The lobby's visibility: "public", "friends", "private", or "" outside a lobby.
    visibility: String,
    // (proto, host-side port, local port or None while still only offered, label)
    forwards: Vec<(String, u16, Option<u16>, String)>,
}

struct Toggle {
    addon: usize,
    slot: usize,
    panel: String,
    label: String,
    description: String,
    on: bool,
    // Controlled via porthole.ui.set_visible (e.g. a peer shows the toggle only once the host has shared the LAN).
    visible: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct RosterEntry {
    id: u64,
    name: String,
    is_host: bool,
}

#[derive(Default)]
struct Helpers {
    next_id: u64,
    children: HashMap<u64, Child>,
    on_output: HashMap<u64, Function>,
    on_exit: HashMap<u64, Function>,
    on_progress: HashMap<u64, Function>,
    names: HashMap<u64, String>,
    owners: HashMap<u64, usize>,
    // write halves; each read half belongs to a reader thread
    sockets: HashMap<u64, std::net::TcpStream>,
    // Process handles of UAC-elevated helpers (no std::process::Child on that path).
    #[cfg(windows)]
    elevated: HashMap<u64, isize>,
}

enum HelperEvent {
    Line { id: u64, text: String },
    /// Our polkit agent needs the password for the pkexec run `id`; None declines.
    PolkitAsk { id: u64, wrong: bool, reply: Sender<Option<String>> },
    /// `note` explains an exit with no process: the user declined ("denied"), ran it themselves ("manual"), or the launch failed.
    Exited { id: u64, code: Option<i32>, note: Option<String> },
    Progress { id: u64, done: u64, total: Option<u64> },
    Fetched { id: u64, result: Result<PathBuf, String> },
    SidecarState { addon: usize, connected: bool },
    SidecarFailed { addon: usize, reason: String },
    SidecarLog { addon: usize, line: String },
}

struct SidecarLink {
    file: PathBuf,
    port: u16,
    sink: DgramSink,
    stop: Arc<AtomicBool>,
    applied_member_values: RefCell<HashMap<(String, u64), u16>>,
}

enum PendingPrompt {
    Confirm { owner: usize, on_result: Function },
    Elevate(ElevateRequest),
    Polkit { reply: Sender<Option<String>> },
}

#[derive(Clone)]
struct ElevateRequest {
    addon: String,
    program: String,
    args: Vec<String>,
    tip: Option<String>,
    alternative: Option<String>,
}

/// A helper started through pkexec. When pkexec has no way to ask (no polkit agent), it runs again
/// with our own agent, which takes the password from the card.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ElevationMethod { Pkexec, Agent, Sudo }

struct PkexecRun {
    request: ElevateRequest,
    cannot_ask: bool,
    /// The user's answer on our agent's card when it was not a password: reported as the exit note.
    declined: Option<&'static str>,
    /// Our own agent answering this run's authentication; dropped (unregistered) once pkexec has
    /// become the helper, or it would stand in for every later pkexec while this helper runs.
    #[cfg(target_os = "linux")]
    agent: Option<super::polkit_agent::PolkitAgent>,
    method: ElevationMethod,
    session_failed: bool,
    /// The helper has printed something, so it is past the rights check.
    started: bool,
}

#[derive(Clone)]
struct Shared {
    actions: Rc<RefCell<Vec<Action>>>,
    toggles: Rc<RefCell<Vec<Toggle>>>,
    toggle_fns: Rc<RefCell<HashMap<(usize, usize), Function>>>,
    sections: Rc<RefCell<Vec<Section>>>,
    // The callbacks of a section's interactive nodes: (addon, section, node id).
    section_fns: Rc<RefCell<HashMap<(usize, usize, String), Function>>>,
    tick_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    end_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    role_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    roster_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    msg_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    // The lobby as the app last fed it, plus our own id: what porthole.roster() returns.
    roster: Rc<RefCell<(Vec<RosterEntry>, u64)>>,
    // What listens on this machine, as last scanned: (program file name, "tcp"/"udp", port). Scanned only while an addon asked (`on_listening`).
    listening: Rc<RefCell<Vec<(String, String, u16)>>>,
    listening_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    // fn(key, value) when the user edits one of the addon's own settings.
    setting_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    // fn(keys) once the settings window closes on changes made in a lobby.
    settings_closed_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    settings_visibility_fns: Rc<RefCell<Vec<(usize, Function)>>>,
    // Lines addons asked the members panel to show under a member: (addon, label, value).
    member_fields: Rc<RefCell<HashMap<u64, Vec<MemberField>>>>,
    // One action button per addon under a member: (addon, label), with its callback.
    member_actions: Rc<RefCell<HashMap<u64, Vec<(usize, String)>>>>,
    member_action_fns: Rc<RefCell<HashMap<(usize, u64), Function>>>,
    member_sliders: Rc<RefCell<Vec<MemberSlider>>>,
    lobby_settings: Rc<RefCell<Vec<LobbySetting>>>,
    lobby_setting_fns: Rc<RefCell<HashMap<(usize, usize), Function>>>,
    setting_actions: Rc<RefCell<Vec<SettingAction>>>,
    settings_apply: Rc<RefCell<Vec<ApplyBar>>>,
    setting_action_fns: Rc<RefCell<HashMap<(usize, usize), Function>>>,
    lang: Rc<RefCell<String>>,
    helpers: Rc<RefCell<Helpers>>,
    prompts: Rc<RefCell<HashMap<u64, PendingPrompt>>>,
    pkexec_runs: Rc<RefCell<HashMap<u64, PkexecRun>>>,
    sidecars: Rc<RefCell<HashMap<usize, SidecarLink>>>,
    sidecar_fns: Rc<RefCell<HashMap<usize, Function>>>,
    // Set by the app once the controller exists; helper datagrams go through it off-thread.
    dgram_out: Arc<Mutex<Option<DgramOut>>>,
    context: Rc<RefCell<Context>>,
    /// Hooks rerun even if the role reads the same: a retried join goes peer, idle, peer in one tick.
    new_session: Rc<Cell<bool>>,
    status_tx: Sender<HelperEvent>,
    // One deadline serves every VM: they share the UI thread, so only one runs at a time.
    deadline: Rc<Cell<Instant>>,
    cpu: Rc<Cell<CpuBudget>>,
    // Addons stopped after an error, by index, with the reason the manager shows.
    faults: Rc<RefCell<HashMap<usize, String>>>,
    names: Rc<RefCell<Vec<String>>>,
    highlights: Rc<RefCell<HashSet<(usize, u64)>>>,
    settings_status: Rc<RefCell<BTreeMap<(usize, String), String>>>,
    // Files addons write or download, kept outside the addon folder so remove/update never meet a file the addon (or a root helper) left behind.
    run_root: PathBuf,
}

impl Shared {
    /// Drops what an addon registered before its script failed to load: its index goes to the
    /// next addon, which must not inherit the hooks, and nothing may call into a VM that is not there.
    fn forget(&self, addon: usize) {
        for list in [&self.tick_fns, &self.end_fns, &self.role_fns, &self.roster_fns, &self.msg_fns, &self.listening_fns, &self.setting_fns, &self.settings_closed_fns, &self.settings_visibility_fns] {
            list.borrow_mut().retain(|(a, _)| *a != addon);
        }
        self.toggles.borrow_mut().retain(|t| t.addon != addon);
        self.toggle_fns.borrow_mut().retain(|(a, _), _| *a != addon);
        self.sections.borrow_mut().retain(|s| s.addon != addon);
        self.section_fns.borrow_mut().retain(|(a, _, _), _| *a != addon);
        self.lobby_settings.borrow_mut().retain(|l| l.addon != addon);
        self.lobby_setting_fns.borrow_mut().retain(|(a, _), _| *a != addon);
        self.setting_actions.borrow_mut().retain(|s| s.addon != addon);
        self.settings_apply.borrow_mut().retain(|s| s.addon != addon);
        self.setting_action_fns.borrow_mut().retain(|(a, _), _| *a != addon);
        self.member_action_fns.borrow_mut().retain(|(a, _), _| *a != addon);
        self.member_sliders.borrow_mut().retain(|s| s.addon != addon);
        for list in self.member_actions.borrow_mut().values_mut() {
            list.retain(|(a, _)| *a != addon);
        }
        for list in self.member_fields.borrow_mut().values_mut() {
            list.retain(|f| f.addon != addon);
        }
        self.highlights.borrow_mut().retain(|(owner, _)| *owner != addon);
        self.settings_status.borrow_mut().retain(|(owner, _), _| *owner != addon);
        self.sidecars.borrow_mut().remove(&addon);
        self.sidecar_fns.borrow_mut().remove(&addon);
    }

    /// Runs one addon callback under the budget; an error (including a budget or
    /// memory breach) stops that addon for the rest of the session.
    fn call(&self, addon: usize, func: &Function, args: impl IntoLuaMulti) {
        if self.faults.borrow().contains_key(&addon) {
            return;
        }
        self.deadline.set(Instant::now() + CALL_BUDGET);
        self.cpu.set(CpuBudget::starting_now(CALL_BUDGET));
        if let Err(e) = func.call::<()>(args) {
            self.fault(addon, e);
        }
    }

    fn fault(&self, addon: usize, error: mlua::Error) {
        let reason = one_line(&error.to_string());
        let who = self.names.borrow().get(addon).cloned().unwrap_or_default();
        self.actions.borrow_mut().push(Action::Notify {
            addon: who,
            level: "error".to_owned(),
            message: format!("addon stopped: {reason}"),
        });
        self.faults.borrow_mut().insert(addon, reason);
    }

    fn next_id(&self) -> u64 {
        let mut h = self.helpers.borrow_mut();
        let id = h.next_id;
        h.next_id += 1;
        id
    }

    fn release(&self, id: u64) {
        let mut h = self.helpers.borrow_mut();
        h.on_output.remove(&id);
        h.on_exit.remove(&id);
        h.on_progress.remove(&id);
        h.children.remove(&id);
        h.sockets.remove(&id);
        h.names.remove(&id);
        h.owners.remove(&id);
        #[cfg(windows)]
        h.elevated.remove(&id);
    }
}

pub struct AddonHost {
    lua: Vec<Lua>,
    /// Each VM's memory limit, bytes.
    limits: Vec<usize>,
    /// Stopped addons whose helpers, hooks and VM are already let go.
    retired: HashSet<usize>,
    names: Vec<String>,
    // Effective settings per addon (manifest defaults under the user's overrides); live, so a settings-card edit is seen by the next porthole.config.get without a reload.
    settings: Vec<Rc<RefCell<HashMap<String, String>>>>,
    shared: Shared,
    status_rx: Receiver<HelperEvent>,
    catalog: Vec<AddonEntry>,
    /// Each addon's own strings by catalog index, live so a language switch reaches a running addon.
    strings: Vec<(usize, Strings)>,
}

type Strings = Rc<RefCell<HashMap<String, String>>>;

impl AddonHost {
    pub fn load(
        exe_root: &Path,
        user_root: &Path,
        run_root: &Path,
        disabled: &std::collections::HashSet<String>,
        enabled_bundled: &std::collections::HashSet<String>,
        overrides: &BTreeMap<String, BTreeMap<String, String>>,
        lang: &str,
        dev_root: Option<&Path>,
    ) -> AddonHost {
        // A reload starts from nothing: an addon switched off must not leave its section behind.
        porthole_core::census::clear("addons.");
        let (status_tx, status_rx) = mpsc::channel();
        let shared = Shared {
            actions: Rc::new(RefCell::new(Vec::new())),
            toggles: Rc::new(RefCell::new(Vec::new())),
            toggle_fns: Rc::new(RefCell::new(HashMap::new())),
            sections: Rc::new(RefCell::new(Vec::new())),
            section_fns: Rc::new(RefCell::new(HashMap::new())),
            tick_fns: Rc::new(RefCell::new(Vec::new())),
            end_fns: Rc::new(RefCell::new(Vec::new())),
            role_fns: Rc::new(RefCell::new(Vec::new())),
            roster_fns: Rc::new(RefCell::new(Vec::new())),
            msg_fns: Rc::new(RefCell::new(Vec::new())),
            roster: Rc::new(RefCell::new((Vec::new(), 0))),
            listening: Rc::new(RefCell::new(Vec::new())),
            listening_fns: Rc::new(RefCell::new(Vec::new())),
            setting_fns: Rc::new(RefCell::new(Vec::new())),
            settings_closed_fns: Rc::new(RefCell::new(Vec::new())),
            settings_visibility_fns: Rc::new(RefCell::new(Vec::new())),
            member_fields: Rc::new(RefCell::new(HashMap::new())),
            member_actions: Rc::new(RefCell::new(HashMap::new())),
            member_action_fns: Rc::new(RefCell::new(HashMap::new())),
            member_sliders: Rc::new(RefCell::new(Vec::new())),
            lobby_settings: Rc::new(RefCell::new(Vec::new())),
            lobby_setting_fns: Rc::new(RefCell::new(HashMap::new())),
            setting_actions: Rc::new(RefCell::new(Vec::new())),
            settings_apply: Rc::new(RefCell::new(Vec::new())),
            setting_action_fns: Rc::new(RefCell::new(HashMap::new())),
            lang: Rc::new(RefCell::new(lang.to_owned())),
            helpers: Rc::new(RefCell::new(Helpers::default())),
            prompts: Rc::new(RefCell::new(HashMap::new())),
            pkexec_runs: Rc::new(RefCell::new(HashMap::new())),
            sidecars: Rc::new(RefCell::new(HashMap::new())),
            sidecar_fns: Rc::new(RefCell::new(HashMap::new())),
            dgram_out: Arc::new(Mutex::new(None)),
            context: Rc::new(RefCell::new(Context::default())),
            new_session: Rc::new(Cell::new(false)),
            status_tx,
            deadline: Rc::new(Cell::new(Instant::now())),
            cpu: Rc::new(Cell::new(CpuBudget::starting_now(CALL_BUDGET))),
            faults: Rc::new(RefCell::new(HashMap::new())),
            names: Rc::new(RefCell::new(Vec::new())),
            highlights: Default::default(),
            settings_status: Default::default(),
            run_root: run_root.to_path_buf(),
        };

        // Bundled ships next to the binary; user/workshop live in the writable config dir so they
        // survive updates and work on Windows (read-only install dir). A dev root, when given, comes
        // first so an addon being worked on shadows an installed copy.
        let tiers = tier_dirs(exe_root, user_root, dev_root);
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut lua = Vec::new();
        let mut limits = Vec::new();
        let mut names = Vec::new();
        let mut settings = Vec::new();
        let mut catalog = Vec::new();
        let mut localized = Vec::new();
        for (sub, tier, tier_dir) in tiers {
            for dir in read_addon_dirs(&tier_dir) {
                let folder = dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let manifest = match read_manifest(&dir) {
                    Ok(m) => m,
                    Err(e) => {
                        catalog.push(AddonEntry {
                            name: folder.clone(),
                            title: folder,
                            version: String::new(),
                            author: String::new(),
                            tier: sub.to_string(),
                            dir,
                            enabled: false,
                            error: Some(format!("bad addon.toml: {}", one_line(&e.to_string()))),
                            summary: String::new(),
                            powers: Vec::new(),
                            settings: Vec::new(),
                            lobby_role: None,
                            platforms: Vec::new(),
                            themes: Vec::new(),
                            help_tab: String::new(),
                            help: Vec::new(),
                            hot_reload: false,
                            live_settings: false,
                        });
                        continue;
                    }
                };
                if !seen.insert(manifest.name.clone()) {
                    continue;
                }
                // A bundled addon ships off and runs only once the user turned it on; the rest run unless turned off.
                let enabled = if sub == "bundled" { enabled_bundled.contains(&manifest.name) } else { !disabled.contains(&manifest.name) };
                let strings: Strings = Rc::new(RefCell::new(read_strings(&dir, lang)));
                let mut error = None;
                let (mut themes, mut powers, mut specs) = (Vec::new(), Vec::new(), Vec::new());
                match manifest.kind {
                    AddonKind::Theme => {
                        themes = pack_themes(&dir);
                        if themes.is_empty() {
                            error = Some("no theme files under themes/".into());
                        }
                    }
                    AddonKind::Script => {
                        powers = describe_powers(&manifest, tier);
                        specs = setting_specs(&manifest, &strings.borrow());
                        if enabled {
                            let effective = Rc::new(RefCell::new(effective_settings(&manifest.name, &specs, overrides)));
                            match load_one(&dir, &manifest, tier, lua.len(), effective.clone(), strings.clone(), &shared) {
                                Ok(vm) => {
                                    lua.push(vm);
                                    limits.push(memory_limit(&manifest));
                                    names.push(manifest.name.clone());
                                    settings.push(effective);
                                    shared.names.borrow_mut().push(manifest.name.clone());
                                }
                                Err(e) => {
                                    // What the script started before it failed would call back into a dropped VM.
                                    retire_addon(&shared, lua.len());
                                    error = Some(one_line(&e.to_string()));
                                }
                            }
                        }
                    }
                }
                let (title, summary) = localized_titles(&manifest, &strings.borrow());
                let (help_tab, help) = localized_help(&strings.borrow());
                localized.push((catalog.len(), strings));
                catalog.push(AddonEntry {
                    title,
                    summary,
                    version: manifest.version.clone(),
                    author: porthole_core::text::sanitize_name(&manifest.author),
                    tier: sub.to_string(),
                    dir,
                    enabled,
                    error,
                    powers,
                    settings: specs,
                    lobby_role: manifest.lobby_role.as_deref().and_then(super::lobby_role).map(str::to_owned),
                    platforms: manifest.platforms.clone(),
                    themes,
                    help_tab,
                    help,
                    hot_reload: manifest.hot_reload,
                    live_settings: manifest.live_settings,
                    name: manifest.name,
                });
            }
        }

        AddonHost { lua, limits, retired: HashSet::new(), names, settings, shared, status_rx, catalog, strings: localized }
    }

    /// Rereads every addon's strings in `lang`; running addons see them on their next call.
    pub fn set_language(&mut self, lang: &str) {
        *self.shared.lang.borrow_mut() = lang.to_owned();
        for (idx, strings) in &self.strings {
            let Some(entry) = self.catalog.get_mut(*idx) else { continue };
            *strings.borrow_mut() = read_strings(&entry.dir, lang);
            let Ok(manifest) = read_manifest(&entry.dir) else { continue };
            (entry.title, entry.summary) = localized_titles(&manifest, &strings.borrow());
            (entry.help_tab, entry.help) = localized_help(&strings.borrow());
            if manifest.kind == AddonKind::Script {
                entry.settings = setting_specs(&manifest, &strings.borrow());
            }
            let Some(run) = self.names.iter().position(|n| *n == entry.name) else { continue };
            let strings = strings.borrow();
            let text = |key: &Option<String>| key.as_ref().and_then(|k| strings.get(k)).cloned();
            for a in self.shared.setting_actions.borrow_mut().iter_mut().filter(|a| a.addon == run) {
                a.label = text(&a.keys.label).unwrap_or(std::mem::take(&mut a.label));
                a.description = text(&a.keys.description).unwrap_or(std::mem::take(&mut a.description));
            }
            for a in self.shared.settings_apply.borrow_mut().iter_mut().filter(|a| a.addon == run) {
                a.label = text(&a.keys.label).unwrap_or(std::mem::take(&mut a.label));
                a.warning = text(&a.keys.description).unwrap_or(std::mem::take(&mut a.warning));
            }
            for l in self.shared.lobby_settings.borrow_mut().iter_mut().filter(|l| l.addon == run) {
                l.label = text(&l.keys.label).unwrap_or(std::mem::take(&mut l.label));
                l.description = text(&l.keys.description).unwrap_or(std::mem::take(&mut l.description));
            }
            for slider in self.shared.member_sliders.borrow_mut().iter_mut().filter(|s| s.addon == run) {
                if let Some(label) = text(&slider.label_key) {
                    slider.label = porthole_core::text::sanitize_name(&label);
                }
            }
            for t in self.shared.sections.borrow_mut().iter_mut().filter(|t| t.addon == run) {
                t.title = text(&t.title_key).unwrap_or(std::mem::take(&mut t.title));
            }
        }
    }

    pub fn disabled() -> AddonHost {
        let none = Path::new("");
        AddonHost::load(none, none, none, &Default::default(), &Default::default(), &Default::default(), "english", None)
    }

    pub fn theme_packs(&self) -> Vec<(String, PathBuf)> {
        self.catalog
            .iter()
            .filter(|a| a.enabled && a.error.is_none() && !a.themes.is_empty())
            .map(|a| (a.name.clone(), a.dir.clone()))
            .collect()
    }

    pub fn catalog(&self) -> &[AddonEntry] {
        &self.catalog
    }

    pub fn has_addons(&self) -> bool {
        !self.names.is_empty()
    }

    pub fn fault_message(&self, name: &str) -> Option<String> {
        if let Some(e) = self.catalog.iter().find(|a| a.name == name).and_then(|a| a.error.clone()) {
            return Some(e);
        }
        let idx = self.names.iter().position(|n| n == name)?;
        self.shared.faults.borrow().get(&idx).cloned()
    }

    pub fn setting(&self, name: &str, key: &str) -> Option<String> {
        let idx = self.names.iter().position(|n| n == name)?;
        self.settings[idx].borrow().get(key).cloned()
    }

    pub fn set_setting(&self, name: &str, key: &str, value: &str) {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return };
        self.settings[idx].borrow_mut().insert(key.to_owned(), value.to_owned());
        let fns: Vec<Function> = self.shared.setting_fns.borrow().iter().filter(|(a, _)| *a == idx).map(|(_, f)| f.clone()).collect();
        for f in fns {
            self.shared.call(idx, &f, (key.to_owned(), value.to_owned()));
        }
    }

    /// Whether the addon applies settings changed in a lobby itself, when the window closes.
    pub fn applies_lobby_settings(&self, name: &str) -> bool {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return false };
        self.shared.settings_closed_fns.borrow().iter().any(|(a, _)| *a == idx)
    }

    pub fn member_highlighted(&self, member: u64) -> bool {
        self.shared.highlights.borrow().iter().any(|(_, id)| *id == member)
    }

    pub fn settings_status(&self, name: &str) -> Vec<String> {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return Vec::new() };
        self.shared.settings_status.borrow().iter()
            .filter(|((owner, _), _)| *owner == idx)
            .map(|(_, text)| text.clone()).collect()
    }

    pub fn settings_visibility(&self, name: &str, open: bool) {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return };
        let fns: Vec<Function> = self.shared.settings_visibility_fns.borrow().iter().filter(|(a, _)| *a == idx).map(|(_, f)| f.clone()).collect();
        for f in fns {
            self.shared.call(idx, &f, open);
        }
    }

    /// `now`: the user pressed the settings card's own apply button, so there is nothing to ask.
    pub fn settings_closed(&self, name: &str, keys: Vec<String>, now: bool) {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return };
        let fns: Vec<Function> = self.shared.settings_closed_fns.borrow().iter().filter(|(a, _)| *a == idx).map(|(_, f)| f.clone()).collect();
        for f in fns {
            self.shared.call(idx, &f, (keys.clone(), now));
        }
    }

    /// The button an addon wants in its settings card while changes to `keys` wait to be applied.
    pub fn settings_apply(&self, name: &str) -> Option<ApplyBarView> {
        let idx = self.names.iter().position(|n| n == name)?;
        let bars = self.shared.settings_apply.borrow();
        let bar = bars.iter().find(|b| b.addon == idx)?;
        Some(ApplyBarView { label: bar.label.clone(), warning: bar.warning.clone(), keys: bar.watch.clone() })
    }

    pub fn panel_toggles(&self, panel: &str) -> Vec<ToggleView> {
        self.shared
            .toggles
            .borrow()
            .iter()
            .filter(|t| t.panel == panel && t.visible)
            .map(|t| ToggleView {
                addon: t.addon,
                slot: t.slot,
                label: t.label.clone(),
                description: t.description.clone(),
                on: t.on,
            })
            .collect()
    }

    /// "ports" is the old name of the sharing region and still works.
    pub fn tabs(&self, region: &str) -> Vec<SectionView> {
        let names = self.shared.names.borrow();
        self.shared
            .sections
            .borrow()
            .iter()
            .filter(|s| region_matches(&s.region, region))
            .filter_map(|s| {
                let tree = s.tree.clone()?;
                let addon_name = names.get(s.addon).cloned().unwrap_or_default();
                Some(SectionView {
                    addon: s.addon,
                    section: s.id,
                    id: format!("{addon_name}/{}", s.title),
                    addon_name,
                    title: s.title.clone(),
                    tree,
                })
            })
            .collect()
    }

    pub fn ui_action(&self, addon: usize, section: usize, node: &str, value: Option<bool>) {
        if let Some(on) = value {
            if let Some(s) = self.shared.sections.borrow_mut().iter_mut().find(|s| s.addon == addon && s.id == section) {
                if let Some(tree) = s.tree.as_mut() {
                    tree.set_toggle(node, on);
                }
            }
        }
        let func = self.shared.section_fns.borrow().get(&(addon, section, node.to_owned())).cloned();
        if let Some(f) = func {
            match value {
                Some(on) => self.shared.call(addon, &f, on),
                None => self.shared.call(addon, &f, ()),
            }
        }
    }

    pub fn lobby_settings(&self) -> Vec<LobbySettingView> {
        self.shared
            .lobby_settings
            .borrow()
            .iter()
            .map(|s| LobbySettingView {
                addon: s.addon,
                addon_name: self.names.get(s.addon).cloned().unwrap_or_default(),
                id: s.id,
                label: s.label.clone(),
                description: s.description.clone(),
                on: self.settings.get(s.addon).is_some_and(|m| m.borrow().get(&s.key).is_some_and(|v| v == "on")),
            })
            .collect()
    }

    pub fn set_lobby_setting(&self, addon: usize, id: usize, on: bool) -> Option<(String, String, String)> {
        let key = self.shared.lobby_settings.borrow().iter().find(|s| s.addon == addon && s.id == id)?.key.clone();
        let value = if on { "on" } else { "off" }.to_owned();
        self.settings.get(addon)?.borrow_mut().insert(key.clone(), value.clone());
        let func = self.shared.lobby_setting_fns.borrow().get(&(addon, id)).cloned();
        if let Some(f) = func {
            self.shared.call(addon, &f, on);
        }
        Some((self.names.get(addon)?.clone(), key, value))
    }

    /// Turns every lobby switch of `name` on, for an addon just turned on; returns what to save.
    pub fn lobby_switches_on(&self, name: &str) -> Vec<(String, String, String)> {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return Vec::new() };
        let ids: Vec<usize> = self.shared.lobby_settings.borrow().iter().filter(|s| s.addon == idx).map(|s| s.id).collect();
        ids.into_iter().filter_map(|id| self.set_lobby_setting(idx, id, true)).collect()
    }

    /// Whether the addon's lobby switch is on; None for an addon that has no lobby setting.
    pub fn lobby_switch_on(&self, name: &str) -> Option<bool> {
        let idx = self.names.iter().position(|n| n == name)?;
        let settings = self.shared.lobby_settings.borrow();
        let mut mine = settings.iter().filter(|s| s.addon == idx).peekable();
        mine.peek()?;
        Some(mine.any(|s| self.settings.get(idx).is_some_and(|m| m.borrow().get(&s.key).is_some_and(|v| v == "on"))))
    }

    pub fn setting_actions(&self, name: &str) -> Vec<SettingActionView> {
        let Some(idx) = self.names.iter().position(|n| n == name) else { return Vec::new() };
        self.shared
            .setting_actions
            .borrow()
            .iter()
            .filter(|a| a.addon == idx)
            .map(|a| SettingActionView {
                addon: a.addon,
                id: a.id,
                label: a.label.clone(),
                description: a.description.clone(),
                enabled: a.enabled,
                status: a.status.clone(),
            })
            .collect()
    }

    pub fn setting_action(&self, addon: usize, id: usize) {
        let func = self.shared.setting_action_fns.borrow().get(&(addon, id)).cloned();
        if let Some(f) = func {
            self.shared.call(addon, &f, ());
        }
    }

    pub fn member_actions(&self, member: u64) -> Vec<(usize, String)> {
        self.shared.member_actions.borrow().get(&member).cloned().unwrap_or_default()
    }

    pub fn member_action(&self, addon: usize, member: u64) {
        let func = self.shared.member_action_fns.borrow().get(&(addon, member)).cloned();
        if let Some(f) = func {
            self.shared.call(addon, &f, ());
        }
    }

    pub(super) fn member_sliders(&self) -> Vec<(String, MemberSlider)> {
        let links = self.shared.sidecars.borrow();
        self.shared.member_sliders.borrow().iter().filter_map(|slider| {
            let link = links.get(&slider.addon)?;
            if !link.sink.lock().ok()?.is_some() {
                return None;
            }
            Some((self.names.get(slider.addon)?.clone(), slider.clone()))
        }).collect()
    }

    pub(super) fn sync_member_sliders(&self, config: &crate::config::Config) {
        let sliders = self.shared.member_sliders.borrow();
        if sliders.is_empty() {
            return;
        }
        let roster = self.shared.roster.borrow();
        let other_members: HashSet<u64> = roster.0.iter().map(|member| member.id)
            .filter(|&id| id != 0 && id != roster.1).collect();
        for (&addon, link) in self.shared.sidecars.borrow().iter() {
            let Some(name) = self.names.get(addon) else { continue };
            let Ok(mut sink) = link.sink.lock() else { continue };
            let mut applied = link.applied_member_values.borrow_mut();
            if sink.is_none() {
                applied.clear();
                continue;
            }
            applied.retain(|(_, member), _| other_members.contains(member));
            for slider in sliders.iter().filter(|slider| slider.addon == addon) {
                for &member in &other_members {
                    let value = slider.value(config, name, member);
                    let entry = (slider.key.clone(), member);
                    let previous = applied.get(&entry).copied().unwrap_or(slider.default);
                    if value != previous && queue_frame(&mut sink, Frame::Control {
                        text: format!("{} {member} {value}", slider.command),
                    }) {
                        applied.insert(entry, value);
                    }
                }
            }
        }
    }

    pub fn set_toggle(&self, addon: usize, slot: usize, on: bool) {
        if let Some(t) = self
            .shared
            .toggles
            .borrow_mut()
            .iter_mut()
            .find(|t| t.addon == addon && t.slot == slot)
        {
            t.on = on;
        }
        let func = self.shared.toggle_fns.borrow().get(&(addon, slot)).cloned();
        if let Some(f) = func {
            self.shared.call(addon, &f, on);
        }
    }

    pub fn wants_listening(&self) -> bool {
        !self.shared.listening_fns.borrow().is_empty()
    }

    pub fn set_listening(&self, list: Vec<(String, String, u16)>) {
        {
            let mut current = self.shared.listening.borrow_mut();
            if *current == list {
                return;
            }
            *current = list;
        }
        let fns: Vec<(usize, Function)> = self.shared.listening_fns.borrow().clone();
        for (addon, f) in fns {
            if let Ok(table) = listening_table(&self.lua[addon], &self.shared.listening.borrow()) {
                self.shared.call(addon, &f, table);
            }
        }
    }

    /// Feed the lobby (id, display name, is host) and our own id. Fires on_roster_change only when something changed, so the app can call it freely.
    pub fn set_roster(&self, members: Vec<(u64, String, bool)>, you: u64) {
        let next: Vec<RosterEntry> =
            members.into_iter().map(|(id, name, is_host)| RosterEntry { id, name, is_host }).collect();
        {
            let mut current = self.shared.roster.borrow_mut();
            if current.0 == next && current.1 == you {
                return;
            }
            *current = (next, you);
        }
        let roster = self.shared.roster.borrow();
        self.shared.highlights.borrow_mut().retain(|(_, id)| roster.0.iter().any(|m| m.id == *id));
        for link in self.shared.sidecars.borrow().values() {
            link.applied_member_values.borrow_mut().retain(|(_, id), _| {
                roster.0.iter().any(|member| member.id == *id)
            });
        }
        drop(roster);
        let fns: Vec<(usize, Function)> = self.shared.roster_fns.borrow().clone();
        for (addon, f) in fns {
            let table = roster_table(&self.lua[addon], &self.shared.roster.borrow());
            if let Ok(table) = table {
                self.shared.call(addon, &f, table);
            }
        }
        self.push_members();
    }

    fn push_members(&self) {
        let (ids, you) = {
            let r = self.shared.roster.borrow();
            (r.0.iter().map(|m| m.id).collect::<Vec<u64>>(), r.1)
        };
        for link in self.shared.sidecars.borrow().values() {
            let Ok(mut guard) = link.sink.lock() else { continue };
            queue_frame(&mut guard, Frame::Members { you, ids: ids.clone() });
        }
    }

    /// Steam ids cross as decimal strings: a Lua double would truncate them.
    pub fn deliver_message(&self, addon: &str, from: u64, data: &[u8]) {
        let Some(idx) = self.names.iter().position(|n| n == addon) else { return };
        let fns: Vec<Function> =
            self.shared.msg_fns.borrow().iter().filter(|(i, _)| *i == idx).map(|(_, f)| f.clone()).collect();
        for f in fns {
            if let Ok(bytes) = self.lua[idx].create_string(data) {
                self.shared.call(idx, &f, (from.to_string(), bytes));
            }
        }
    }

    pub fn set_dgram_out(&self, out: DgramOut) {
        if let Ok(mut slot) = self.shared.dgram_out.lock() {
            *slot = Some(out);
        }
    }

    pub fn member_fields(&self, member: u64) -> Vec<MemberField> {
        self.shared.member_fields.borrow().get(&member).cloned().unwrap_or_default()
    }

    /// A helper's output and exit only arrive on a pump.
    /// Also while an elevation is still at its rights check: its retry and its password card only
    /// arrive on a pump. A helper that got past it no longer keeps the tick going.
    pub fn waiting(&self) -> bool {
        !self.shared.helpers.borrow().on_exit.is_empty()
            || self.shared.pkexec_runs.borrow().values().any(|run| !run.started)
            || !self.shared.prompts.borrow().is_empty()
    }

    pub fn answer_prompt(&self, id: u64, answer: PromptAnswer) {
        let Some(pending) = self.shared.prompts.borrow_mut().remove(&id) else { return };
        match pending {
            PendingPrompt::Confirm { owner, on_result } => {
                self.shared.call(owner, &on_result, answer == PromptAnswer::Yes);
            }
            PendingPrompt::Polkit { reply } => {
                let note = match answer {
                    PromptAnswer::Manual => "manual",
                    PromptAnswer::Alternative => "alternative",
                    PromptAnswer::Yes | PromptAnswer::No => "denied",
                };
                if let Some(run) = self.shared.pkexec_runs.borrow_mut().get_mut(&id) {
                    run.declined = Some(note);
                }
                let _ = reply.send(None);
            }
            PendingPrompt::Elevate(request) => {
                let note = match answer {
                    PromptAnswer::Yes => match spawn_elevated(&self.shared, id, &request) {
                        Ok(()) => return,
                        Err(e) => format!("could not start: {}", one_line(&e.to_string())),
                    },
                    PromptAnswer::Manual => "manual".to_owned(),
                    PromptAnswer::Alternative => "alternative".to_owned(),
                    PromptAnswer::No => "denied".to_owned(),
                };
                let _ = self.shared.status_tx.send(HelperEvent::Exited { id, code: None, note: Some(note) });
            }
        }
    }

    /// The card's password: to our polkit agent, or to sudo (checked once already, see sudo_password_works).
    pub fn answer_prompt_password(&self, id: u64, password: &str) {
        let pending = self.shared.prompts.borrow_mut().remove(&id);
        match pending {
            Some(PendingPrompt::Polkit { reply }) => {
                let _ = reply.send(Some(password.to_owned()));
            }
            Some(PendingPrompt::Elevate(request)) => {
                if let Err(e) = spawn_with_sudo_password(&self.shared, id, &request, password) {
                    let note = format!("could not start: {}", one_line(&e.to_string()));
                    let _ = self.shared.status_tx.send(HelperEvent::Exited { id, code: None, note: Some(note) });
                }
            }
            _ => {}
        }
    }

    /// pkexec turns into the helper once polkit has let it through; from then on our agent has
    /// nothing left to answer and would only stand in the way of the next elevation.
    #[cfg(target_os = "linux")]
    fn release_finished_agents(&self) {
        let mut runs = self.shared.pkexec_runs.borrow_mut();
        let helpers = self.shared.helpers.borrow();
        for (id, run) in runs.iter_mut().filter(|(_, run)| run.agent.is_some()) {
            let Some(pid) = helpers.children.get(id).map(Child::id) else { continue };
            let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
            let program = cmdline.split(|b| *b == 0).next().unwrap_or_default();
            if !program.is_empty() && !program.ends_with(b"pkexec") {
                run.agent = None;
                crate::logbook::line("polkit agent: the helper is running, agent released");
            }
        }
    }

    pub fn pump(&self) {
        #[cfg(target_os = "linux")]
        self.release_finished_agents();
        while let Ok(ev) = self.status_rx.try_recv() {
            match ev {
                HelperEvent::Line { id, text } => {
                    if let Some(run) = self.shared.pkexec_runs.borrow_mut().get_mut(&id) {
                        if run.method != ElevationMethod::Sudo {
                            run.session_failed |= (text.starts_with("polkit-agent-helper-1:") && text.ends_with("No session for cookie")) || text == "porthole: polkit agent unavailable";
                            run.cannot_ask |= run.session_failed || pkexec_cannot_ask(&text);
                        }
                        if run.cannot_ask {
                            continue;
                        }
                        run.started = true;
                    }
                    let (cb, owner, addon) = {
                        let h = self.shared.helpers.borrow();
                        (
                            h.on_output.get(&id).cloned(),
                            h.owners.get(&id).copied(),
                            h.names.get(&id).cloned().unwrap_or_default(),
                        )
                    };
                    // An addon that reads its helper's output decides what to log of it.
                    if let (Some(func), Some(owner)) = (cb, owner) {
                        self.shared.call(owner, &func, text.as_str());
                    } else if !addon.is_empty() {
                        // A helper's session that ended forgot it: a line still in flight has no addon.
                        self.shared.actions.borrow_mut().push(Action::Log { addon, message: text });
                    }
                }
                HelperEvent::PolkitAsk { id, wrong, reply } => {
                    let request = self.shared.pkexec_runs.borrow().get(&id).map(|r| r.request.clone());
                    let Some(request) = request else {
                        let _ = reply.send(None);
                        continue;
                    };
                    push_card(&self.shared, id, &request, Password::Polkit { wrong });
                    self.shared.prompts.borrow_mut().insert(id, PendingPrompt::Polkit { reply });
                }
                HelperEvent::Exited { id, code, note } => {
                    let run = self.shared.pkexec_runs.borrow_mut().remove(&id);
                    // A card still open for this run has nobody left to answer it.
                    if matches!(self.shared.prompts.borrow().get(&id), Some(PendingPrompt::Polkit { .. })) {
                        self.shared.prompts.borrow_mut().remove(&id);
                        self.shared.actions.borrow_mut().push(Action::DismissPrompt(id));
                    }
                    let note = note.or_else(|| run.as_ref().and_then(|r| r.declined).map(str::to_owned));
                    if let Some(run) = run.filter(|r| r.cannot_ask && r.declined.is_none()) {
                        self.shared.helpers.borrow_mut().children.remove(&id);
                        #[cfg(target_os = "linux")]
                        if run.session_failed && in_path("sudo") && retry_with_sudo(&self.shared, id, &run.request) {
                            continue;
                        }
                        #[cfg(target_os = "linux")]
                        if run.method == ElevationMethod::Pkexec && retry_with_own_agent(&self.shared, id, &run.request) {
                            continue;
                        }
                        if run.method == ElevationMethod::Pkexec {
                            push_elevate_prompt(&self.shared, id, run.request, Password::Sudo);
                            continue;
                        }
                    }
                    let code = code.or_else(|| {
                        let mut h = self.shared.helpers.borrow_mut();
                        h.children.get_mut(&id).and_then(|c| c.try_wait().ok().flatten()).and_then(|s| s.code())
                    });
                    let (cb, owner) = {
                        let h = self.shared.helpers.borrow();
                        (h.on_exit.get(&id).cloned(), h.owners.get(&id).copied())
                    };
                    if let (Some(func), Some(owner)) = (cb, owner) {
                        self.shared.call(owner, &func, (code, note));
                    }
                    self.shared.release(id);
                }
                HelperEvent::Progress { id, done, total } => {
                    let (cb, owner) = {
                        let h = self.shared.helpers.borrow();
                        (h.on_progress.get(&id).cloned(), h.owners.get(&id).copied())
                    };
                    if let (Some(func), Some(owner)) = (cb, owner) {
                        self.shared.call(owner, &func, (done, total));
                    }
                }
                HelperEvent::Fetched { id, result } => {
                    let (cb, owner) = {
                        let h = self.shared.helpers.borrow();
                        (h.on_exit.get(&id).cloned(), h.owners.get(&id).copied())
                    };
                    if let (Some(func), Some(owner)) = (cb, owner) {
                        let args = match result {
                            Ok(path) => (Some(path.to_string_lossy().into_owned()), None),
                            Err(e) => (None, Some(e)),
                        };
                        self.shared.call(owner, &func, args);
                    }
                    self.shared.release(id);
                }
                HelperEvent::SidecarState { addon, connected } => {
                    if connected {
                        if let Some(link) = self.shared.sidecars.borrow().get(&addon) {
                            link.applied_member_values.borrow_mut().clear();
                        }
                        self.push_members();
                    }
                    let cb = self.shared.sidecar_fns.borrow().get(&addon).cloned();
                    if let Some(func) = cb {
                        self.shared.call(addon, &func, connected);
                    }
                }
                HelperEvent::SidecarFailed { addon, reason } => {
                    let cb = self.shared.sidecar_fns.borrow().get(&addon).cloned();
                    if let Some(func) = cb {
                        self.shared.call(addon, &func, (false, reason));
                    }
                }
                HelperEvent::SidecarLog { addon, line } => {
                    let who = self.names.get(addon).cloned().unwrap_or_default();
                    self.shared.actions.borrow_mut().push(Action::Log { addon: who, message: line });
                }
            }
        }
    }

    pub fn drain_actions(&self) -> Vec<Action> {
        std::mem::take(&mut *self.shared.actions.borrow_mut())
    }

    pub fn new_session(&self) {
        self.shared.new_session.set(true);
    }

    pub fn set_context(
        &self,
        role: &str,
        steam_id: &str,
        forwards: Vec<(String, u16, Option<u16>, String)>,
        visibility: &str,
    ) {
        let changed = {
            let mut c = self.shared.context.borrow_mut();
            let fresh = role != "idle" && self.shared.new_session.take();
            let changed = c.role != role || fresh;
            c.role = role.to_string();
            c.steam_id = steam_id.to_string();
            c.forwards = forwards;
            c.visibility = visibility.to_string();
            changed
        };
        if changed {
            let fns: Vec<(usize, Function)> = self.shared.role_fns.borrow().clone();
            for (addon, f) in fns {
                self.shared.call(addon, &f, role);
            }
        }
    }

    pub fn tick(&self) {
        let fns: Vec<(usize, Function)> = self.shared.tick_fns.borrow().clone();
        for (addon, f) in fns {
            self.shared.call(addon, &f, ());
        }
    }

    /// Each running addon's VM: name, bytes in use, its limit.
    pub fn memory_use(&self) -> Vec<(String, usize, usize)> {
        self.names.iter().zip(&self.lua).zip(&self.limits).map(|((name, vm), limit)| (name.clone(), vm.used_memory(), *limit)).collect()
    }

    /// A stopped addon lets go of what it holds: its helpers and LAN link end, its hooks and tabs
    /// go, and an empty VM replaces its own, so the memory it filled is freed.
    pub fn retire_faulted(&mut self) {
        let faulted: Vec<usize> = self.shared.faults.borrow().keys().copied().filter(|a| !self.retired.contains(a)).collect();
        for addon in faulted {
            self.retired.insert(addon);
            retire_addon(&self.shared, addon);
            if let Some(name) = self.names.get(addon) {
                porthole_core::census::clear(&format!("addons.{name}"));
            }
            if let Some(vm) = self.lua.get_mut(addon) {
                *vm = Lua::new();
            }
        }
    }

    pub fn on_session_end(&self) {
        // Let addons shut their helpers down cleanly first (e.g. openvpn over its management socket), then hard-drop anything left.
        let fns: Vec<(usize, Function)> = self.shared.end_fns.borrow().clone();
        for (addon, f) in fns {
            self.shared.call(addon, &f, ());
        }
        self.shared.member_fields.borrow_mut().clear();
        self.shared.member_actions.borrow_mut().clear();
        self.shared.member_action_fns.borrow_mut().clear();
        let dismissed: Vec<u64> = self.shared.prompts.borrow_mut().drain().map(|(id, _)| id).collect();
        for id in dismissed {
            self.shared.actions.borrow_mut().push(Action::DismissPrompt(id));
        }
        // A helper's LAN is per session: tell it to clean up and go, and forget its stream.
        for link in self.shared.sidecars.borrow().values() {
            if let Ok(mut guard) = link.sink.lock() {
                queue_frame(&mut guard, Frame::Bye);
                *guard = None;
            }
        }
        let mut h = self.shared.helpers.borrow_mut();
        // Whoever waits on a helper that is ended here is told so, or it would wait for ever.
        let ended: Vec<(usize, Function)> =
            h.children.keys().filter_map(|id| Some((*h.owners.get(id)?, h.on_exit.get(id)?.clone()))).collect();
        for (_, mut child) in h.children.drain() {
            let _ = child.kill();
        }
        // Close every line-socket the addon left open; the shutdown also unblocks the reader thread
        // parked on lines() forever, which otherwise leaks its fd and ~8MB stack on every reconnect.
        for (_, sock) in h.sockets.drain() {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
        // Terminate any elevated helper the addon didn't stop: frees the handle, ends its parked
        // WaitForSingleObject waiter thread, and stops an orphaned elevated process (e.g. openvpn holding TAP state) outliving the session.
        #[cfg(windows)]
        for (_, hproc) in h.elevated.drain() {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Threading::TerminateProcess;
            unsafe {
                TerminateProcess(hproc as _, 1);
                CloseHandle(hproc as _);
            }
        }
        h.on_output.clear();
        h.on_exit.clear();
        h.on_progress.clear();
        h.names.clear();
        h.owners.clear();
        drop(h);
        for (owner, func) in ended {
            self.shared.call(owner, &func, (None::<i32>, "ended"));
        }
    }
}

impl Drop for AddonHost {
    /// End every accept loop: raise its flag, then knock on the port so a blocked accept returns.
    fn drop(&mut self) {
        for link in self.shared.sidecars.borrow().values() {
            let _ = std::fs::remove_file(&link.file);
            link.stop.store(true, Ordering::Relaxed);
            let _ = std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], link.port)),
                Duration::from_millis(100),
            );
        }
    }
}

#[derive(Deserialize)]
struct Manifest {
    name: String,
    #[serde(rename = "type", default)]
    kind: AddonKind,
    #[serde(default)]
    title: String,
    /// One line on what the addon does. `title` and `summary` may also be keys in `lang/<code>.toml`, which then wins in the user's language.
    #[serde(default)]
    summary: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    author: String,
    #[serde(default = "first_api_version")]
    api_version: u32,
    #[serde(default)]
    entry: String,
    #[serde(default)]
    capabilities: Vec<String>,
    /// Program names run_helper may launch (basename, no extension); anything else is refused, so the consent card can list them.
    #[serde(default)]
    helpers: Vec<String>,
    /// Shared libraries under `bin/<os>-<arch>/` (base name, no prefix/extension) that run_helper may run in a porthole process of its own.
    #[serde(default)]
    natives: Vec<String>,
    #[serde(default)]
    elevates: bool,
    /// Whether the addon copes with being turned on or off, or having its settings changed, in the
    /// middle of a session. Without it, turning it on or off waits until the player is out of the
    /// lobby, and settings changed in a lobby reach it when the settings window closes.
    #[serde(default)]
    hot_reload: bool,
    #[serde(default)]
    live_settings: bool,
    /// The most memory its script VM may hold, MB. Past it the addon is stopped for the session.
    #[serde(default)]
    memory_mb: Option<u32>,
    /// Port control the addon needs: "share" (host side) and/or "approve" (peer side).
    #[serde(default)]
    ports: Vec<String>,
    /// What a lobby hosted with it asks of joiners (see `lobby_role`). None = local, lobbies say nothing.
    #[serde(default)]
    lobby_role: Option<String>,
    /// OSes the addon works on ("linux", "windows", "macos"); empty = all. Published with the role so a joiner on another OS is told so, not "missing".
    #[serde(default)]
    platforms: Vec<String>,
    #[serde(default)]
    settings: HashMap<String, toml::Value>,
}

pub const PLATFORMS: [&str; 3] = ["linux", "windows", "macos"];

fn first_api_version() -> u32 {
    1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AddonKind {
    #[default]
    Script,
    Theme,
}

pub fn pack_themes(dir: &Path) -> Vec<String> {
    super::theme::theme_stems(&dir.join("themes"))
}

/// Earlier roots win when two addons declare the same name.
fn tier_dirs(exe_root: &Path, user_root: &Path, dev_root: Option<&Path>) -> Vec<(&'static str, Tier, PathBuf)> {
    let mut tiers: Vec<(&str, Tier, PathBuf)> = Vec::new();
    if let Some(dev) = dev_root.filter(|d| d.is_dir()) {
        tiers.push(("dev", Tier::Privileged, dev.to_path_buf()));
    }
    tiers.push(("bundled", Tier::Privileged, exe_root.join("bundled")));
    tiers.push(("user", Tier::Privileged, user_root.join("user")));
    tiers.push(("workshop", Tier::Restricted, user_root.join("workshop")));
    #[cfg(not(feature = "steam-edition"))]
    {
        // Addons recovered from a Mac bundle keep their original opt-in setting.
        tiers.push(("bundled", Tier::Privileged, user_root.join("bundled")));
        if exe_root != user_root {
            tiers.push(("user", Tier::Privileged, exe_root.join("user")));
            tiers.push(("workshop", Tier::Restricted, exe_root.join("workshop")));
        }
        // A loose addon beside the tier folders also needs explicit enabling.
        tiers.push(("bundled", Tier::Privileged, exe_root.to_owned()));
    }
    tiers
}

/// The native library an addon declares, found the way run_helper finds it, for running one of its
/// commands by hand (`porthole addon native`). Tiers shadow each other as they do when loading.
pub fn addon_native_library(exe_root: &Path, user_root: &Path, dev_root: Option<&Path>, addon: &str) -> Result<PathBuf, String> {
    let dir = tier_dirs(exe_root, user_root, dev_root)
        .into_iter()
        .filter(|(_, tier, _)| *tier == Tier::Privileged)
        .map(|(_, _, root)| root.join(addon))
        .find(|dir| dir.join("addon.toml").is_file())
        .ok_or_else(|| format!("no addon named {addon}"))?;
    let manifest = read_manifest(&dir).map_err(|e| e.to_string())?;
    match manifest.natives.as_slice() {
        [one] => native_library(&dir, one).ok_or_else(|| format!("{addon}: its library {one} is missing for this system")),
        [] => Err(format!("{addon} has no native library")),
        many => Err(format!("{addon} has several native libraries: {}", many.join(", "))),
    }
}

/// Runs before the window exists, so it loads nothing but the pack list.
pub fn scan_theme_packs(
    exe_root: &Path,
    user_root: &Path,
    disabled: &std::collections::HashSet<String>,
    enabled_bundled: &std::collections::HashSet<String>,
    dev_root: Option<&Path>,
) -> Vec<(String, PathBuf)> {
    let mut seen = std::collections::HashSet::new();
    let mut packs = Vec::new();
    for (sub, _, tier_dir) in tier_dirs(exe_root, user_root, dev_root) {
        for dir in read_addon_dirs(&tier_dir) {
            let Ok(manifest) = read_manifest(&dir) else { continue };
            if !seen.insert(manifest.name.clone()) {
                continue;
            }
            let on = if sub == "bundled" { enabled_bundled.contains(&manifest.name) } else { !disabled.contains(&manifest.name) };
            if manifest.kind == AddonKind::Theme && on && !pack_themes(&dir).is_empty() {
                packs.push((manifest.name, dir));
            }
        }
    }
    packs
}

fn effective_settings(
    name: &str,
    specs: &[SettingSpec],
    overrides: &BTreeMap<String, BTreeMap<String, String>>,
) -> HashMap<String, String> {
    let mut settings: HashMap<String, String> = specs.iter().map(|s| (s.key.clone(), s.default.clone())).collect();
    if let Some(mine) = overrides.get(name) {
        for (k, v) in mine {
            if settings.contains_key(k) {
                settings.insert(k.clone(), v.clone());
            }
        }
    }
    settings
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

/// Ports stay as typed so a half-typed row survives a redraw; `range` says whether they parse yet.
/// Allow rules win over block rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub enabled: bool,
    pub allow: bool,
    /// "any", "tcp" or "udp".
    pub proto: String,
    pub ports: String,
    pub label: String,
    /// A program (file name, `game.exe`) instead of ports: covers whatever ports it is listening on (`porthole.listening()`).
    pub program: String,
}

impl Rule {
    pub fn by_program(&self) -> bool {
        !self.program.is_empty()
    }

    pub fn range(&self) -> Option<(u16, u16)> {
        let (lo, hi) = match self.ports.trim().split_once('-') {
            Some((a, b)) => (a.trim().parse::<u16>().ok()?, b.trim().parse::<u16>().ok()?),
            None => {
                let p = self.ports.trim().parse::<u16>().ok()?;
                (p, p)
            }
        };
        (lo > 0 && lo <= hi).then_some((lo, hi))
    }
}

/// A named group of rules offered as one switch: on or off as a whole, its rows shown but never edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RulePreset {
    pub key: String,
    pub label: String,
    pub rules: Vec<Rule>,
}

/// Stores the presets turned OFF, so a preset a newer addon adds starts on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleSet {
    pub off: Vec<String>,
    pub custom: Vec<Rule>,
}

impl RuleSet {
    pub fn preset_on(&self, key: &str) -> bool {
        !self.off.iter().any(|k| k == key)
    }

    pub fn set_preset(&mut self, key: &str, on: bool) {
        self.off.retain(|k| k != key);
        if !on {
            self.off.push(key.to_owned());
        }
    }

    /// The stored form: rows separated by `;`; a preset switched off as `preset <key> off`, a custom row as `on|block|tcp|445|SMB`.
    pub fn encode(&self) -> String {
        let clean = |s: &str| s.chars().filter(|c| *c != '|' && *c != ';').collect::<String>();
        let mut rows: Vec<String> = self.off.iter().map(|k| format!("preset {} off", clean(k))).collect();
        rows.extend(self.custom.iter().map(|r| {
            let (proto, what) = if r.by_program() { ("prog", clean(&r.program)) } else { (r.proto.as_str(), clean(&r.ports)) };
            format!("{}|{}|{proto}|{what}|{}", if r.enabled { "on" } else { "off" }, if r.allow { "allow" } else { "block" }, clean(&r.label))
        }));
        rows.join(";")
    }

    pub fn decode(text: &str) -> RuleSet {
        let mut set = RuleSet::default();
        for row in text.split(';').map(str::trim).filter(|row| !row.is_empty()) {
            if let Some(rest) = row.strip_prefix("preset ") {
                if let Some(key) = rest.strip_suffix(" off") {
                    set.set_preset(key.trim(), false);
                }
                continue;
            }
            let f: Vec<&str> = row.split('|').collect();
            // A sixth field is from the first cut of this format (it stored preset rows too); those aren't the user's own and are dropped.
            if f.len() < 4 || f.get(5).is_some_and(|p| !p.is_empty()) {
                continue;
            }
            let (proto, ports, program) = match f[2] {
                "tcp" | "udp" => (f[2].to_owned(), f[3].to_owned(), String::new()),
                "prog" => ("any".to_owned(), String::new(), f[3].to_owned()),
                _ => ("any".to_owned(), f[3].to_owned(), String::new()),
            };
            set.custom.push(Rule {
                enabled: f[0] != "off",
                allow: f[1] == "allow",
                proto,
                ports,
                label: f.get(4).map(|s| s.to_string()).unwrap_or_default(),
                program,
            });
        }
        set
    }

    /// Rows in force: every row of each on preset, then the on custom rows, each tagged with the preset it came from ("" for custom).
    pub fn effective<'a>(&'a self, presets: &'a [RulePreset]) -> Vec<(&'a Rule, &'a str)> {
        let mut out: Vec<(&Rule, &str)> = presets
            .iter()
            .filter(|p| self.preset_on(&p.key))
            .flat_map(|p| p.rules.iter().map(move |r| (r, p.key.as_str())))
            .collect();
        out.extend(self.custom.iter().filter(|r| r.enabled).map(|r| (r, "")));
        out
    }
}

/// A preset's rule as the manifest writes it: "block tcp 445 smb" (action, protocol, ports, label key looked up as `label_<key>`).
fn preset_rule(text: &str, strings: &HashMap<String, String>) -> Option<Rule> {
    let mut words = text.split_whitespace();
    let allow = match words.next()? {
        "allow" => true,
        "block" => false,
        _ => return None,
    };
    let proto = match words.next()? {
        p @ ("tcp" | "udp" | "any") => p.to_owned(),
        _ => return None,
    };
    let ports = words.next()?.to_owned();
    let key = words.next().unwrap_or_default();
    let label = strings.get(&format!("label_{key}")).cloned().unwrap_or_else(|| key.to_owned());
    let rule = Rule { enabled: true, allow, proto, ports, label, program: String::new() };
    rule.range().map(|_| rule)
}

/// Label and hint come from the strings as setting_<key> / setting_<key>_hint, choice labels as
/// choice_<key>_<value>. A bare `key = "default"` is still accepted as a text setting.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingSpec {
    pub key: String,
    pub kind: SettingKind,
    pub default: String,
    /// (value, label)
    pub choices: Vec<(String, String)>,
    pub min: f64,
    pub max: f64,
    /// Set elsewhere (a lobby switch, say): not in the card.
    pub hidden: bool,
    pub order: i64,
    pub label: String,
    pub hint: String,
    /// For `Rules`: the presets on offer. The default value is all of them, on.
    pub presets: Vec<RulePreset>,
    /// This setting is shown only when the named setting has the expected value.
    pub shown_when: String,
    pub shown_value: String,
    /// Required value shape, e.g. `subnet`; empty for any.
    pub format: String,
    pub invalid: String,
}

impl SettingSpec {
    /// Empty means the default and is always accepted.
    pub fn accepts(&self, value: &str) -> bool {
        let value = value.trim();
        if value.is_empty() {
            return true;
        }
        match self.kind {
            SettingKind::Number => value.parse::<f64>().is_ok_and(|n| n >= self.min && n <= self.max),
            SettingKind::Text if self.format == "subnet" => {
                let parts: Vec<Option<u8>> = value.split('.').map(|p| p.parse().ok()).collect();
                match parts.as_slice() {
                    [Some(a), Some(b), Some(_)] => *a == 10 || (*a == 172 && (16..=31).contains(b)) || (*a == 192 && *b == 168),
                    _ => false,
                }
            }
            _ => true,
        }
    }
}

fn setting_specs(manifest: &Manifest, strings: &HashMap<String, String>) -> Vec<SettingSpec> {
    let number = |v: &toml::Value| v.as_float().or_else(|| v.as_integer().map(|i| i as f64));
    let mut out = Vec::new();
    for (key, value) in &manifest.settings {
        let mut spec = SettingSpec {
            key: key.clone(),
            kind: SettingKind::Text,
            default: String::new(),
            choices: Vec::new(),
            min: f64::MIN,
            max: f64::MAX,
            hidden: false,
            order: 0,
            label: strings.get(&format!("setting_{key}")).cloned().unwrap_or_else(|| key.clone()),
            hint: strings.get(&format!("setting_{key}_hint")).cloned().unwrap_or_default(),
            presets: Vec::new(),
            shown_when: String::new(),
            shown_value: "on".to_owned(),
            format: String::new(),
            invalid: strings.get(&format!("setting_{key}_invalid")).cloned().unwrap_or_default(),
        };
        match value {
            toml::Value::Table(t) => {
                spec.default = t.get("default").map(toml_string).unwrap_or_default();
                spec.format = t.get("format").and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                spec.kind = match t.get("kind").and_then(|v| v.as_str()) {
                    Some("toggle") => SettingKind::Toggle,
                    Some("number") => SettingKind::Number,
                    Some("choice") => SettingKind::Choice,
                    Some("choice_buttons") => SettingKind::ChoiceButtons,
                    Some("shortcut") => SettingKind::Shortcut,
                    Some("path") => SettingKind::Path,
                    Some("rules") => SettingKind::Rules,
                    _ => SettingKind::Text,
                };
                if spec.kind == SettingKind::Rules {
                    for preset in t.get("presets").and_then(|v| v.as_array()).into_iter().flatten() {
                        let Some(pkey) = preset.get("key").and_then(|v| v.as_str()) else { continue };
                        let rules = preset
                            .get("rules")
                            .and_then(|v| v.as_array())
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str())
                            .filter_map(|line| preset_rule(line, strings))
                            .collect();
                        spec.presets.push(RulePreset {
                            key: pkey.to_owned(),
                            label: strings.get(&format!("preset_{pkey}")).cloned().unwrap_or_else(|| pkey.to_owned()),
                            rules,
                        });
                    }
                    spec.default = RuleSet::default().encode();
                }
                spec.choices = t
                    .get("choices")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str())
                            .map(|v| (v.to_owned(), strings.get(&format!("choice_{key}_{v}")).cloned().unwrap_or_else(|| v.to_owned())))
                            .collect()
                    })
                    .unwrap_or_default();
                spec.min = t.get("min").and_then(number).unwrap_or(f64::MIN);
                spec.max = t.get("max").and_then(number).unwrap_or(f64::MAX);
                let elsewhere = t.get("platforms").and_then(|v| v.as_array()).is_some_and(|list| {
                    !list.iter().filter_map(|v| v.as_str()).any(|os| os == std::env::consts::OS)
                });
                spec.hidden = t.get("hidden").and_then(|v| v.as_bool()).unwrap_or(false) || elsewhere;
                spec.order = t.get("order").and_then(|v| v.as_integer()).unwrap_or(0);
                spec.shown_when = t.get("shown_when").and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                spec.shown_value = t.get("shown_value").and_then(|v| v.as_str()).unwrap_or("on").to_owned();
            }
            toml::Value::Boolean(b) => {
                spec.kind = SettingKind::Toggle;
                spec.default = if *b { "on" } else { "off" }.to_owned();
            }
            other => spec.default = toml_string(other),
        }
        if matches!(spec.kind, SettingKind::Choice | SettingKind::ChoiceButtons) && spec.choices.is_empty() {
            spec.kind = SettingKind::Text;
        }
        out.push(spec);
    }
    out.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.key.cmp(&b.key)));
    out
}

struct SettingAction {
    addon: usize,
    id: usize,
    label: String,
    description: String,
    keys: TextKeys,
    enabled: bool,
    status: String,
}

struct ApplyBar {
    addon: usize,
    label: String,
    warning: String,
    keys: TextKeys,
    watch: Vec<String>,
}

pub struct ApplyBarView {
    pub label: String,
    pub warning: String,
    pub keys: Vec<String>,
}

pub struct SettingActionView {
    pub addon: usize,
    pub id: usize,
    pub label: String,
    pub description: String,
    pub enabled: bool,
    pub status: String,
}

fn describe_powers(manifest: &Manifest, tier: Tier) -> Vec<(String, String)> {
    let granted = |cap: &str| manifest.capabilities.iter().any(|c| c == cap) && tier.allows(cap);
    let mut parts: Vec<(&str, String)> = Vec::new();
    if granted("run_helper") && !manifest.helpers.is_empty() {
        let key = if manifest.elevates { "addon_power_runs_admin" } else { "addon_power_runs" };
        parts.push((key, manifest.helpers.join(", ")));
    }
    if granted("run_helper") && !manifest.natives.is_empty() {
        let key = if manifest.elevates { "addon_power_native_admin" } else { "addon_power_native" };
        parts.push((key, manifest.natives.join(", ")));
    }
    if granted("fetch") {
        parts.push(("addon_power_fetch", String::new()));
    }
    if granted("system") {
        let share = manifest.ports.iter().any(|p| p == "share");
        let approve = manifest.ports.iter().any(|p| p == "approve");
        match (share, approve) {
            (true, true) => parts.push(("addon_power_ports_both", String::new())),
            (true, false) => parts.push(("addon_power_ports_share", String::new())),
            (false, true) => parts.push(("addon_power_ports_approve", String::new())),
            (false, false) => {}
        }
        parts.push(("addon_power_folder", String::new()));
    }
    if granted("net") {
        parts.push(("addon_power_net", String::new()));
    }
    if granted("sidecar") {
        parts.push(("addon_power_sidecar", String::new()));
    }
    if granted("ui") {
        parts.push(("addon_power_ui", String::new()));
    }
    parts.into_iter().map(|(k, a)| (k.to_owned(), a)).collect()
}

fn localized_titles(manifest: &Manifest, strings: &HashMap<String, String>) -> (String, String) {
    let title = strings.get("title").cloned().unwrap_or_else(|| manifest.title.clone());
    let title = if title.is_empty() { manifest.name.clone() } else { title };
    (title, strings.get("summary").cloned().unwrap_or_else(|| manifest.summary.clone()))
}

fn localized_help(strings: &HashMap<String, String>) -> (String, Vec<(String, String)>) {
    let Some(tab) = strings.get("help_tab") else { return (String::new(), Vec::new()) };
    let sections = (1..)
        .map_while(|n| {
            let title = strings.get(&format!("help_{n}_title"))?;
            Some((title.clone(), strings.get(&format!("help_{n}_body")).cloned().unwrap_or_default()))
        })
        .collect();
    (tab.clone(), sections)
}

/// An addon's own strings: `lang/english.toml`, then `lang/<code>.toml` for the user's language, flat `key = "text"`. A missing file is just no strings.
fn read_strings(dir: &Path, lang: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for code in ["english", lang] {
        let path = dir.join("lang").join(format!("{code}.toml"));
        let Ok(src) = read_capped(&path, STRINGS_MAX_BYTES) else { continue };
        let Ok(table) = toml::from_str::<HashMap<String, toml::Value>>(&src) else { continue };
        for (k, v) in table {
            if let toml::Value::String(text) = v {
                out.insert(k, text);
            }
        }
    }
    out
}

const STRINGS_MAX_BYTES: u64 = 64 * 1024;

/// `porthole.t("key", {name = "x"})`: the user-language string with `{name}` filled in; an unknown key comes back as itself, so a gap is visible.
fn translate(strings: &HashMap<String, String>, key: &str, vars: Option<Table>) -> String {
    let mut text = strings.get(key).cloned().unwrap_or_else(|| key.to_owned());
    if let Some(vars) = vars {
        for pair in vars.pairs::<String, mlua::Value>().flatten() {
            let value = match pair.1 {
                mlua::Value::String(s) => s.to_str().map(|s| s.to_owned()).unwrap_or_default(),
                mlua::Value::Integer(i) => i.to_string(),
                mlua::Value::Number(n) => n.to_string(),
                mlua::Value::Boolean(b) => b.to_string(),
                _ => continue,
            };
            text = text.replace(&format!("{{{}}}", pair.0), &value);
        }
    }
    text
}

fn roster_table(lua: &Lua, roster: &(Vec<RosterEntry>, u64)) -> mlua::Result<Table> {
    let arr = lua.create_table()?;
    for (i, m) in roster.0.iter().enumerate() {
        let t = lua.create_table()?;
        t.set("steam_id", m.id.to_string())?;
        t.set("name", m.name.as_str())?;
        t.set("is_host", m.is_host)?;
        t.set("is_you", m.id == roster.1)?;
        arr.set(i + 1, t)?;
    }
    Ok(arr)
}

fn read_addon_dirs(tier_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(tier_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.join("addon.toml").is_file() {
                dirs.push(path);
            }
        }
    }
    dirs
}

fn region_matches(registered: &str, asked: &str) -> bool {
    let norm = |r: &str| if r == "ports" { "sharing" } else { r }.to_owned();
    norm(registered) == norm(asked)
}

#[derive(Default)]
struct TreeBudget {
    nodes: usize,
    text: usize,
}

impl TreeBudget {
    fn node(&mut self) -> mlua::Result<()> {
        self.nodes += 1;
        if self.nodes > TREE_NODES_MAX {
            return Err(mlua::Error::external(format!("a tree has at most {TREE_NODES_MAX} nodes")));
        }
        Ok(())
    }

    fn text(&mut self, s: &str) -> mlua::Result<String> {
        self.text += s.len();
        if self.text > TREE_TEXT_MAX {
            return Err(mlua::Error::external(format!("a tree carries at most {TREE_TEXT_MAX} bytes of text")));
        }
        Ok(porthole_core::text::sanitize_chat(s))
    }
}

/// A node is a table with its kind first: `{"text", "hello", muted = true}`, `{"row", child, child}`,
/// `{"toggle", id = "x", ...}`. A table starting with a node instead of a kind is a column. Callbacks
/// are taken out into `fns` by node id.
fn parse_tree(t: &Table, depth: usize, budget: &mut TreeBudget, fns: &mut Vec<(String, Function)>) -> mlua::Result<Node> {
    if depth > TREE_DEPTH_MAX {
        return Err(mlua::Error::external("a tree nests too deep"));
    }
    budget.node()?;
    let kind: Option<String> = match t.get::<mlua::Value>(1)? {
        mlua::Value::String(s) => Some(s.to_str()?.to_owned()),
        _ => None,
    };
    let children = |t: &Table, from: usize, budget: &mut TreeBudget, fns: &mut Vec<(String, Function)>| -> mlua::Result<Vec<Node>> {
        let mut out = Vec::new();
        let mut i = from;
        while let mlua::Value::Table(child) = t.get::<mlua::Value>(i)? {
            out.push(parse_tree(&child, depth + 1, budget, fns)?);
            i += 1;
        }
        Ok(out)
    };
    let id_of = |t: &Table, budget: &mut TreeBudget| -> mlua::Result<String> {
        let id: String = t.get("id")?;
        if id.is_empty() || id.len() > 32 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(mlua::Error::external("a node id is 1 to 32 letters, digits, - or _"));
        }
        budget.text(&id)
    };
    let Some(kind) = kind else { return Ok(Node::Column(children(t, 1, budget, fns)?)) };
    Ok(match kind.as_str() {
        "column" => Node::Column(children(t, 2, budget, fns)?),
        "row" => Node::Row(children(t, 2, budget, fns)?),
        "text" => Node::Text { text: budget.text(&t.get::<String>(2)?)?, muted: t.get("muted").unwrap_or(false) },
        "status" => {
            let level: String = t.get(2)?;
            if !["info", "ok", "warn", "error"].contains(&level.as_str()) {
                return Err(mlua::Error::external("a status level is info, ok, warn or error"));
            }
            Node::Status { level, text: budget.text(&t.get::<String>(3)?)? }
        }
        "toggle" => {
            let id = id_of(t, budget)?;
            if let Ok(f) = t.get::<Function>("on_change") {
                fns.push((id.clone(), f));
            }
            Node::Toggle {
                id,
                label: budget.text(&t.get::<String>("label")?)?,
                on: t.get("on").unwrap_or(false),
                description: budget.text(&t.get::<String>("description").unwrap_or_default())?,
            }
        }
        "button" => {
            let id = id_of(t, budget)?;
            if let Ok(f) = t.get::<Function>("on_press") {
                fns.push((id.clone(), f));
            }
            Node::Button {
                id,
                label: budget.text(&t.get::<String>("label")?)?,
                primary: t.get("primary").unwrap_or(false),
                icon: budget.text(&t.get::<String>("icon").unwrap_or_default())?,
            }
        }
        "settings" => Node::Settings,
        "chip" => Node::Chip { text: budget.text(&t.get::<String>(2)?)? },
        "link" => {
            let url: String = t.get(3)?;
            if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 512 {
                return Err(mlua::Error::external("a link is an http(s) URL"));
            }
            Node::Link { text: budget.text(&t.get::<String>(2)?)?, url }
        }
        "progress" => {
            let fraction: f32 = t.get(2)?;
            Node::Progress { fraction: fraction.clamp(0.0, 1.0), text: budget.text(&t.get::<String>(3).unwrap_or_default())? }
        }
        other => return Err(mlua::Error::external(format!("unknown node kind {other}"))),
    })
}

fn read_manifest(dir: &Path) -> mlua::Result<Manifest> {
    let src = read_capped(&dir.join("addon.toml"), MANIFEST_MAX_BYTES)?;
    let manifest: Manifest = toml::from_str(&src).map_err(mlua::Error::external)?;
    if !porthole_core::protocol::valid_addon_id(&manifest.name) {
        return Err(mlua::Error::external("name may only use letters, digits, - and _ (max 32)"));
    }
    if manifest.lobby_role.as_deref().is_some_and(|r| super::lobby_role(r).is_none()) {
        return Err(mlua::Error::external("lobby_role must be required, optional or unnecessary"));
    }
    if manifest.platforms.iter().any(|p| !PLATFORMS.contains(&p.as_str())) {
        return Err(mlua::Error::external("platforms may only list linux, windows and macos"));
    }
    // Rights go through elevate(), whose card names the command; an elevator run as a plain helper
    // would ask for a password with no card at all.
    // Shells, launchers and interpreters run whatever their arguments name, an elevator included.
    const RUNS_OTHERS: &[&str] = &[
        "pkexec", "sudo", "sudoedit", "doas", "su", "run0", "osascript", "runas", "gsudo", "sh", "bash", "dash", "zsh",
        "fish", "ksh", "csh", "tcsh", "env", "nohup", "setsid", "xargs", "nice", "timeout", "stdbuf", "script", "expect",
        "systemd-run", "systemctl", "busctl", "dbus-send", "gdbus", "flatpak-spawn", "launchctl", "open", "cmd",
        "powershell", "pwsh", "wscript", "cscript", "mshta", "rundll32", "perl", "ruby", "node", "php", "lua",
    ];
    let runs_others = |h: &str| {
        let h = program_name(h).to_ascii_lowercase();
        RUNS_OTHERS.contains(&h.as_str()) || h.starts_with("python")
    };
    if let Some(h) = manifest.helpers.iter().find(|h| runs_others(h)) {
        return Err(mlua::Error::external(format!("helpers may not list {h}; ask for rights with elevate()")));
    }
    Ok(manifest)
}

fn read_capped(path: &Path, max: u64) -> mlua::Result<String> {
    let len = std::fs::metadata(path).map_err(mlua::Error::external)?.len();
    if len > max {
        return Err(mlua::Error::external(format!(
            "{} is {len} bytes, over the {max} byte limit",
            path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
        )));
    }
    std::fs::read_to_string(path).map_err(mlua::Error::external)
}

/// The first line, without Luau's "runtime error:" and "<script>:<line>:" lead-in, so the reason
/// reads on its own and no build path shows.
fn one_line(s: &str) -> String {
    let mut line = s.lines().next().unwrap_or("").trim();
    for lead in ["runtime error: ", "syntax error: ", "error: "] {
        line = line.strip_prefix(lead).unwrap_or(line);
    }
    let mut parts = line.splitn(3, ':');
    if let (Some(_), Some(at), Some(rest)) = (parts.next(), parts.next(), parts.next())
        && !at.is_empty()
        && at.trim().chars().all(|c| c.is_ascii_digit())
    {
        line = rest.trim();
    }
    porthole_core::text::sanitize_chat(line)
}

/// Stops what an addon started (helpers, sockets, prompts, its sidecar) and drops its hooks.
fn retire_addon(shared: &Shared, addon: usize) {
    let helpers: Vec<u64> = shared.helpers.borrow().owners.iter().filter(|(_, a)| **a == addon).map(|(id, _)| *id).collect();
    for id in helpers {
        stop_helper(shared, id);
        // A line socket's reader thread holds a clone of it: only a shutdown wakes it.
        if let Some(sock) = shared.helpers.borrow().sockets.get(&id) {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
        shared.release(id);
    }
    let prompts: Vec<u64> = shared
        .prompts
        .borrow()
        .iter()
        .filter(|(_, p)| matches!(p, PendingPrompt::Confirm { owner, .. } if *owner == addon))
        .map(|(id, _)| *id)
        .collect();
    for id in prompts {
        shared.prompts.borrow_mut().remove(&id);
        shared.actions.borrow_mut().push(Action::DismissPrompt(id));
    }
    if let Some(link) = shared.sidecars.borrow().get(&addon) {
        if let Ok(mut guard) = link.sink.lock() {
            queue_frame(&mut guard, Frame::Bye);
            *guard = None;
        }
        link.stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&link.file);
        let _ = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], link.port)), Duration::from_millis(100));
    }
    shared.forget(addon);
}

fn memory_limit(manifest: &Manifest) -> usize {
    (manifest.memory_mb.unwrap_or(DEFAULT_MEMORY_MB).clamp(1, MAX_MEMORY_MB) as usize) << 20
}

fn load_one(
    dir: &Path,
    manifest: &Manifest,
    tier: Tier,
    idx: usize,
    settings: Rc<RefCell<HashMap<String, String>>>,
    strings: Strings,
    shared: &Shared,
) -> mlua::Result<Lua> {
    if manifest.api_version > API_VERSION {
        return Err(mlua::Error::external(format!(
            "needs addon API {} but this Porthole has {API_VERSION}",
            manifest.api_version
        )));
    }
    let entry = if manifest.entry.is_empty() { "main.luau" } else { &manifest.entry };
    let script = read_capped(&dir.join(entry), SCRIPT_MAX_BYTES)?;

    let lua = Lua::new();
    lua.set_memory_limit(memory_limit(manifest))?;
    {
        let (deadline, cpu) = (shared.deadline.clone(), shared.cpu.clone());
        lua.set_interrupt(move |_| {
            if Instant::now() > deadline.get() {
                // A stalled system (sleep, a network change) passes wall time without the script running.
                let budget = cpu.get();
                let used = thread_cpu().saturating_sub(budget.start);
                if used >= budget.allowed {
                    return Err(mlua::Error::RuntimeError("callback ran past its time budget".into()));
                }
                deadline.set(Instant::now() + (budget.allowed - used));
            }
            Ok(VmState::Continue)
        });
    }
    let api = Api { dir, tier, idx, manifest, settings, strings, shared: shared.clone() };
    api.install(&lua)?;
    // Luau's require reads other files from disk; an addon is one script and its own API.
    lua.globals().raw_set("require", mlua::Value::Nil)?;
    // Lock the environment read-only for the untrusted script, after our globals are in place. Source only: the VM never loads precompiled bytecode.
    lua.sandbox(true)?;
    shared.deadline.set(Instant::now() + LOAD_BUDGET);
    shared.cpu.set(CpuBudget::starting_now(LOAD_BUDGET));
    lua.load(&script).exec()?;
    Ok(lua)
}

struct Api<'a> {
    dir: &'a Path,
    tier: Tier,
    idx: usize,
    manifest: &'a Manifest,
    settings: Rc<RefCell<HashMap<String, String>>>,
    strings: Strings,
    shared: Shared,
}

impl Api<'_> {
    fn granted(&self, cap: &str) -> bool {
        self.manifest.capabilities.iter().any(|c| c == cap) && self.tier.allows(cap)
    }

    fn name(&self) -> String {
        self.manifest.name.clone()
    }

    fn runtime_dir(&self) -> PathBuf {
        self.shared.run_root.join(&self.manifest.name)
    }

    fn install(&self, lua: &Lua) -> mlua::Result<()> {
        let porthole = lua.create_table()?;
        porthole.set("api_version", API_VERSION)?;
        self.core(lua, &porthole)?;
        if self.granted("ui") {
            self.ui(lua, &porthole)?;
        }
        if self.granted("roster") {
            self.roster(lua, &porthole)?;
        }
        if self.granted("net") {
            self.net(lua, &porthole)?;
        }
        if self.granted("identity") || self.granted("system") {
            self.identity(lua, &porthole)?;
        }
        if self.granted("run_helper") {
            self.run_helper(lua, &porthole)?;
        }
        if self.granted("fetch") {
            self.fetch(lua, &porthole)?;
        }
        if self.granted("system") {
            self.system(lua, &porthole)?;
        }
        if self.granted("sidecar") {
            self.sidecar(lua, &porthole)?;
        }
        lua.globals().set("porthole", porthole)
    }

    fn sidecar(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let idx = self.idx;
        let sidecar = lua.create_table()?;
        {
            // The rendezvous file the helper takes as an argument; the listener starts on first use.
            let shared = self.shared.clone();
            let who = self.name();
            let runtime = self.runtime_dir();
            sidecar.set(
                "file",
                lua.create_function(move |_, ()| {
                    let file = start_sidecar(&shared, idx, &who, &runtime).map_err(mlua::Error::external)?;
                    Ok(file.to_string_lossy().into_owned())
                })?,
            )?;
        }
        {
            let sidecars = self.shared.sidecars.clone();
            sidecar.set(
                "connected",
                lua.create_function(move |_, ()| {
                    let up = sidecars
                        .borrow()
                        .get(&idx)
                        .and_then(|l| l.sink.lock().ok().map(|g| g.is_some()))
                        .unwrap_or(false);
                    Ok(up)
                })?,
            )?;
        }
        {
            let sidecar_fns = self.shared.sidecar_fns.clone();
            sidecar.set(
                "on_state",
                lua.create_function(move |_, func: Function| {
                    sidecar_fns.borrow_mut().insert(idx, func);
                    Ok(())
                })?,
            )?;
        }
        {
            let sidecars = self.shared.sidecars.clone();
            sidecar.set(
                "control",
                lua.create_function(move |_, text: String| {
                    let mut sent = false;
                    if let Some(link) = sidecars.borrow().get(&idx) {
                        if let Ok(mut guard) = link.sink.lock() {
                            sent = queue_frame(&mut guard, Frame::Control { text });
                        }
                    }
                    Ok(sent)
                })?,
            )?;
        }
        {
            // Tell the helper to clean up and exit (it runs as root, so this is how it's stopped).
            let sidecars = self.shared.sidecars.clone();
            sidecar.set(
                "close",
                lua.create_function(move |_, ()| {
                    if let Some(link) = sidecars.borrow().get(&idx) {
                        if let Ok(mut guard) = link.sink.lock() {
                            queue_frame(&mut guard, Frame::Bye);
                            *guard = None;
                        }
                    }
                    Ok(())
                })?,
            )?;
        }
        porthole.set("sidecar", sidecar)
    }

    fn core(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let s = &self.shared;
        let idx = self.idx;
        {
            let actions = s.actions.clone();
            let who = self.name();
            porthole.set(
                "log",
                lua.create_function(move |_, msg: String| {
                    // The app drains these every tick; a script looping on them must not fill memory meanwhile.
                    if actions.borrow().len() < ACTIONS_MAX {
                        actions.borrow_mut().push(Action::Log { addon: who.clone(), message: msg });
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let section = format!("addons.{}", self.name());
            porthole.set(
                "snapshot",
                lua.create_function(move |_, text: String| {
                    porthole_core::census::describe(&section, text);
                    Ok(())
                })?,
            )?;
        }
        {
            let actions = s.actions.clone();
            let who = self.name();
            porthole.set(
                "notify",
                lua.create_function(move |_, (level, message): (String, String)| {
                    // The app drains these every tick; a script looping on them must not fill memory meanwhile.
                    if actions.borrow().len() < ACTIONS_MAX {
                        actions.borrow_mut().push(Action::Notify { addon: who.clone(), level, message });
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let config = lua.create_table()?;
            {
                let settings = self.settings.clone();
                let presets: HashMap<String, Vec<RulePreset>> =
                    setting_specs(self.manifest, &self.strings.borrow()).into_iter().map(|spec| (spec.key, spec.presets)).collect();
                config.set(
                    "rules",
                    lua.create_function(move |lua, key: String| {
                        let text = settings.borrow().get(&key).cloned().unwrap_or_default();
                        let set = RuleSet::decode(&text);
                        let out = lua.create_table()?;
                        for (rule, preset) in set.effective(presets.get(&key).map(Vec::as_slice).unwrap_or(&[])) {
                            let t = lua.create_table()?;
                            t.set("action", if rule.allow { "allow" } else { "block" })?;
                            t.set("label", rule.label.as_str())?;
                            t.set("preset", preset)?;
                            if rule.by_program() {
                                t.set("program", rule.program.as_str())?;
                            } else {
                                let Some((lo, hi)) = rule.range() else { continue };
                                t.set("proto", rule.proto.as_str())?;
                                t.set("lo", lo)?;
                                t.set("hi", hi)?;
                            }
                            out.push(t)?;
                        }
                        Ok(out)
                    })?,
                )?;
            }
            let settings = self.settings.clone();
            // A rejected value reads as its default, so a mistyped one never reaches the addon.
            let specs = setting_specs(&self.manifest, &HashMap::new());
            config.set(
                "get",
                lua.create_function(move |_, key: String| {
                    let value = settings.borrow().get(&key).cloned();
                    Ok(match (value, specs.iter().find(|s| s.key == key)) {
                        (Some(v), Some(spec)) if !spec.accepts(&v) => Some(spec.default.clone()),
                        (v, _) => v,
                    })
                })?,
            )?;
            // The addon's own declared settings only; the app saves the change.
            let settings = self.settings.clone();
            let declared: Vec<String> = self.manifest.settings.keys().cloned().collect();
            let actions = s.actions.clone();
            let addon = self.name();
            config.set(
                "set",
                lua.create_function(move |_, (key, value): (String, String)| {
                    if !declared.contains(&key) {
                        return Err(mlua::Error::external(format!("{key} is not a setting in addon.toml")));
                    }
                    settings.borrow_mut().insert(key.clone(), value.clone());
                    actions.borrow_mut().push(Action::SettingSaved { addon: addon.clone(), key, value });
                    Ok(())
                })?,
            )?;
            porthole.set("config", config)?;
        }
        for (hook, list) in [("on_tick", &s.tick_fns), ("on_session_end", &s.end_fns), ("on_role_change", &s.role_fns), ("on_setting_change", &s.setting_fns), ("on_settings_closed", &s.settings_closed_fns), ("on_settings_visibility", &s.settings_visibility_fns)] {
            let list = list.clone();
            porthole.set(
                hook,
                lua.create_function(move |_, func: Function| {
                    if list.borrow().iter().filter(|(a, _)| *a == idx).count() >= HOOKS_MAX {
                    return Err(mlua::Error::external("too many handlers for this event"));
                }
                list.borrow_mut().push((idx, func));
                    Ok(())
                })?,
            )?;
        }
        Ok(())
    }

    fn ui(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let s = &self.shared;
        let idx = self.idx;
        let ui = lua.create_table()?;
        let highlights = s.highlights.clone();
        let roster = s.roster.clone();
        ui.set("highlight_member", lua.create_function(move |_, (id, on): (Option<String>, Option<bool>)| {
            let mut active = highlights.borrow_mut();
            if let Some(id) = id {
                if let Ok(id) = id.parse::<u64>() {
                    if on == Some(true) && roster.borrow().0.iter().any(|member| member.id == id) {
                        active.insert((idx, id));
                    } else {
                        active.remove(&(idx, id));
                    }
                }
            } else {
                active.retain(|(owner, _)| *owner != idx);
            }
            Ok(())
        })?)?;
        let statuses = s.settings_status.clone();
        ui.set("set_settings_status", lua.create_function(move |_, (key, value): (String, Option<String>)| {
            if key.is_empty() || key.len() > 64 {
                return Err(mlua::Error::external("invalid settings status key"));
            }
            let mut lines = statuses.borrow_mut();
            let key = (idx, key);
            if let Some(line) = value.filter(|text| !text.is_empty()) {
                if !lines.contains_key(&key) && lines.keys().filter(|(owner, _)| *owner == idx).count() >= 16 {
                    return Err(mlua::Error::external("too many settings status lines"));
                }
                lines.insert(key, one_line(&line).chars().take(256).collect());
            } else {
                lines.remove(&key);
            }
            Ok(())
        })?)?;
        lua.load(include_str!("legacy-addon-ui.luau")).call::<()>(ui.clone())?;
        {
            let actions = s.setting_actions.clone();
            let action_fns = s.setting_action_fns.clone();
            ui.set(
                "add_setting_action",
                lua.create_function(move |_, opts: Table| {
                    let label = porthole_core::text::sanitize_name(&opts.get::<String>("label")?);
                    let description: String = opts.get("description").unwrap_or_default();
                    let on_press: Function = opts.get("on_press")?;
                    if label.is_empty() {
                        return Err(mlua::Error::external("a setting action needs a label"));
                    }
                    // Read before borrowing: a table's metamethod could call back in here.
                    let keys = TextKeys::read(&opts, "label_key", "description_key");
                    let mut all = actions.borrow_mut();
                    if all.iter().filter(|x| x.addon == idx).count() >= SETTING_ACTIONS_MAX {
                        return Err(mlua::Error::external("too many setting actions"));
                    }
                    let id = all.iter().filter(|x| x.addon == idx).count();
                    all.push(SettingAction {
                        addon: idx,
                        id,
                        label,
                        description: porthole_core::text::sanitize_chat(&description),
                        keys,
                        enabled: true,
                        status: String::new(),
                    });
                    action_fns.borrow_mut().insert((idx, id), on_press);
                    Ok(id)
                })?,
            )?;
        }
        {
            let bars = s.settings_apply.clone();
            ui.set(
                "set_settings_apply",
                lua.create_function(move |_, opts: Option<Table>| {
                    let bar = match opts {
                        Some(opts) => {
                            let label = porthole_core::text::sanitize_name(&opts.get::<String>("label")?);
                            let warning = porthole_core::text::sanitize_chat(&opts.get::<String>("warning").unwrap_or_default());
                            let watch: Vec<String> = opts.get::<Vec<String>>("keys").unwrap_or_default().into_iter().take(64).collect();
                            if label.is_empty() {
                                return Err(mlua::Error::external("the apply button needs a label"));
                            }
                            Some(ApplyBar { addon: idx, label, warning, keys: TextKeys::read(&opts, "label_key", "warning_key"), watch })
                        }
                        None => None,
                    };
                    let mut all = bars.borrow_mut();
                    all.retain(|b| b.addon != idx);
                    all.extend(bar);
                    Ok(())
                })?,
            )?;
        }
        {
            let actions = s.setting_actions.clone();
            ui.set(
                "update_setting_action",
                lua.create_function(move |_, (id, opts): (usize, Table)| {
                    if let Some(a) = actions.borrow_mut().iter_mut().find(|a| a.addon == idx && a.id == id) {
                        if let Ok(enabled) = opts.get::<bool>("enabled") {
                            a.enabled = enabled;
                        }
                        if let Ok(status) = opts.get::<String>("status") {
                            a.status = porthole_core::text::sanitize_chat(&status);
                        }
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let lobby_settings = s.lobby_settings.clone();
            let lobby_setting_fns = s.lobby_setting_fns.clone();
            let settings = self.settings.clone();
            ui.set(
                "add_lobby_setting",
                lua.create_function(move |_, opts: Table| {
                    let key: String = opts.get("key")?;
                    let label: String = opts.get("label")?;
                    let description: String = opts.get("description").unwrap_or_default();
                    let on_change: Function = opts.get("on_change")?;
                    if !settings.borrow().contains_key(&key) {
                        return Err(mlua::Error::external(format!("{key} is not one of this addon's settings")));
                    }
                    let label = porthole_core::text::sanitize_name(&label);
                    if label.is_empty() {
                        return Err(mlua::Error::external("a lobby setting needs a label"));
                    }
                    let mut all = lobby_settings.borrow_mut();
                    if all.iter().filter(|x| x.addon == idx).count() >= 4 {
                        return Err(mlua::Error::external("too many lobby settings"));
                    }
                    let id = all.iter().filter(|x| x.addon == idx).count();
                    let keys = TextKeys::read(&opts, "label_key", "description_key");
                    all.push(LobbySetting { addon: idx, id, key, label, description: porthole_core::text::sanitize_chat(&description), keys });
                    lobby_setting_fns.borrow_mut().insert((idx, id), on_change);
                    Ok(id)
                })?,
            )?;
        }
        {
            // One button under a member; a nil label takes it away.
            let actions = s.member_actions.clone();
            let action_fns = s.member_action_fns.clone();
            ui.set(
                "set_member_action",
                lua.create_function(move |_, opts: Table| {
                    let member: String = opts.get("member")?;
                    let Ok(id) = member.parse::<u64>() else { return Ok(()) };
                    let label: Option<String> = opts.get("label")?;
                    let label = label.map(|l| porthole_core::text::sanitize_name(&l)).filter(|l| !l.is_empty());
                    let on_press: Option<Function> = if label.is_some() { Some(opts.get("on_press")?) } else { None };
                    let mut all = actions.borrow_mut();
                    let list = all.entry(id).or_default();
                    list.retain(|(a, _)| *a != idx);
                    match label.zip(on_press) {
                        Some((label, on_press)) => {
                            list.push((idx, label));
                            action_fns.borrow_mut().insert((idx, id), on_press);
                        }
                        None => {
                            action_fns.borrow_mut().remove(&(idx, id));
                        }
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let sliders = s.member_sliders.clone();
            ui.set(
                "add_member_slider",
                lua.create_function(move |_, opts: Table| {
                    let key: String = opts.get("key")?;
                    let command: String = opts.get("sidecar_control")?;
                    let label = porthole_core::text::sanitize_name(&opts.get::<String>("label")?);
                    let label_key = opts.get("label_key")?;
                    let unit = porthole_core::text::sanitize_name(&opts.get::<Option<String>>("unit")?.unwrap_or_default());
                    let min: u16 = opts.get("min")?;
                    let max: u16 = opts.get("max")?;
                    let step: u16 = opts.get("step")?;
                    let default: u16 = opts.get("default")?;
                    let valid_key = |name: &str| !name.is_empty() && name.len() <= 32
                        && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_');
                    if !valid_key(&key) || !valid_key(&command) || label.is_empty() {
                        return Err(mlua::Error::external("invalid member slider key, label or sidecar command"));
                    }
                    if min >= max || !(min..=max).contains(&default) || step == 0
                        || !(max - min).is_multiple_of(step) || !(default - min).is_multiple_of(step)
                    {
                        return Err(mlua::Error::external("invalid member slider range or step"));
                    }
                    let mut sliders = sliders.borrow_mut();
                    let mut own = sliders.iter().filter(|s| s.addon == idx);
                    if own.clone().count() >= 4 || own.any(|s| s.key == key || s.command == command) {
                        return Err(mlua::Error::external("too many or duplicate member sliders"));
                    }
                    sliders.push(MemberSlider { addon: idx, key, label, min, max, step, default, unit, label_key, command });
                    Ok(())
                })?,
            )?;
        }
        {
            let sections = s.sections.clone();
            ui.set(
                "add_tab",
                lua.create_function(move |_, opts: Table| {
                    let region: String = opts.get("panel")?;
                    let title: String = opts.get("title")?;
                    if !["sharing", "ports", "members_footer"].contains(&region.as_str()) {
                        return Err(mlua::Error::external(format!("no addon UI region called {region}")));
                    }
                    let title = porthole_core::text::sanitize_name(&title);
                    // Characters, not bytes: Cyrillic and CJK letters are multi-byte.
                    let length = title.chars().count();
                    if length == 0 || length > 32 {
                        return Err(mlua::Error::external("a tab title is 1 to 32 characters"));
                    }
                    let mut all = sections.borrow_mut();
                    if all.iter().filter(|x| x.addon == idx && region_matches(&x.region, &region)).count() >= TABS_PER_REGION_MAX {
                        return Err(mlua::Error::external("too many tabs in that panel"));
                    }
                    let id = all.iter().filter(|x| x.addon == idx).count();
                    let title_key = opts.get("title_key").ok();
                    all.push(Section { addon: idx, id, region, title, title_key, tree: None });
                    Ok(id)
                })?,
            )?;
        }
        {
            // Replace what a tab shows; nil hides it. Callbacks are kept aside by node id and the tree is plain data from here on.
            let sections = s.sections.clone();
            let section_fns = s.section_fns.clone();
            ui.set(
                "render",
                lua.create_function(move |_, (id, tree): (usize, Option<Table>)| {
                    let mut fns = Vec::new();
                    let parsed = match tree {
                        Some(t) => {
                            let mut budget = TreeBudget::default();
                            Some(parse_tree(&t, 0, &mut budget, &mut fns)?)
                        }
                        None => None,
                    };
                    let mut all = sections.borrow_mut();
                    let Some(section) = all.iter_mut().find(|x| x.addon == idx && x.id == id) else {
                        return Err(mlua::Error::external("no such tab"));
                    };
                    section.tree = parsed;
                    let mut map = section_fns.borrow_mut();
                    map.retain(|(a, sid, _), _| !(*a == idx && *sid == id));
                    for (node, f) in fns {
                        map.insert((idx, id, node), f);
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let toggles = s.toggles.clone();
            let toggle_fns = s.toggle_fns.clone();
            ui.set(
                "add_toggle",
                lua.create_function(move |_, opts: Table| {
                    let panel: String = opts.get("panel")?;
                    let label: String = opts.get("label")?;
                    let description: String = opts.get("description").unwrap_or_default();
                    let on_change: Function = opts.get("on_change")?;
                    let slot = {
                        let mut t = toggles.borrow_mut();
                        let slot = t.iter().filter(|x| x.addon == idx).count();
                        t.push(Toggle { addon: idx, slot, panel, label, description, on: false, visible: false });
                        slot
                    };
                    toggle_fns.borrow_mut().insert((idx, slot), on_change);
                    Ok(slot)
                })?,
            )?;
        }
        {
            let toggles = s.toggles.clone();
            ui.set(
                "set_visible",
                lua.create_function(move |_, (slot, visible): (usize, bool)| {
                    if let Some(t) =
                        toggles.borrow_mut().iter_mut().find(|t| t.addon == idx && t.slot == slot)
                    {
                        t.visible = visible;
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            // Flip a toggle without running its handler (e.g. back off after a declined prompt).
            let toggles = s.toggles.clone();
            ui.set(
                "set_on",
                lua.create_function(move |_, (slot, on): (usize, bool)| {
                    if let Some(t) =
                        toggles.borrow_mut().iter_mut().find(|t| t.addon == idx && t.slot == slot)
                    {
                        t.on = on;
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let toggles = s.toggles.clone();
            ui.set(
                "set_description",
                lua.create_function(move |_, (slot, description): (usize, String)| {
                    if let Some(t) =
                        toggles.borrow_mut().iter_mut().find(|t| t.addon == idx && t.slot == slot)
                    {
                        t.description = description;
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            // A line under a member in the members panel, copyable. Values usually arrive from other members over net, so they are sanitized here.
            let fields = s.member_fields.clone();
            ui.set(
                "set_member_field",
                lua.create_function(move |_, opts: Table| {
                    let member: String = opts.get("member")?;
                    let label: String = opts.get("label")?;
                    let value: Option<String> = opts.get("value")?;
                    let icon: String = opts.get("icon").unwrap_or_default();
                    let Ok(id) = member.parse::<u64>() else { return Ok(()) };
                    let label = porthole_core::text::sanitize_name(&label);
                    let key: String = opts.get::<Option<String>>("key")?.unwrap_or_else(|| label.clone());
                    let mut all = fields.borrow_mut();
                    let list = all.entry(id).or_default();
                    list.retain(|f| !(f.addon == idx && f.key == key));
                    match value {
                        Some(v) if list.iter().filter(|f| f.addon == idx).count() < MEMBER_FIELDS_MAX => {
                            list.push(MemberField { addon: idx, key, label, value: porthole_core::text::sanitize_name(&v), icon });
                        }
                        _ => {}
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let shared = s.clone();
            let who = self.name();
            ui.set(
                "confirm",
                lua.create_function(move |_, opts: Table| {
                    let title: String = opts.get("title")?;
                    let message: String = opts.get("message")?;
                    let ok: String = opts.get("ok").unwrap_or_else(|_| "OK".to_owned());
                    let cancel: Option<String> = opts.get("cancel").unwrap_or(None);
                    let on_result: Function = opts.get("on_result")?;
                    let id = shared.next_id();
                    shared.prompts.borrow_mut().insert(id, PendingPrompt::Confirm { owner: idx, on_result });
                    shared.actions.borrow_mut().push(Action::Prompt(Prompt {
                        id,
                        addon: who.clone(),
                        kind: PromptKind::Confirm { title, message, ok, cancel },
                    }));
                    Ok(id)
                })?,
            )?;
        }
        porthole.set("ui", ui)
    }

    fn roster(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let idx = self.idx;
        {
            let roster = self.shared.roster.clone();
            porthole.set(
                "roster",
                lua.create_function(move |lua, ()| roster_table(lua, &roster.borrow()))?,
            )?;
        }
        let roster_fns = self.shared.roster_fns.clone();
        porthole.set(
            "on_roster_change",
            lua.create_function(move |_, func: Function| {
                if roster_fns.borrow().iter().filter(|(a, _)| *a == idx).count() >= HOOKS_MAX {
                    return Err(mlua::Error::external("too many handlers for this event"));
                }
                roster_fns.borrow_mut().push((idx, func));
                Ok(())
            })?,
        )
    }

    fn net(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let idx = self.idx;
        let net = lua.create_table()?;
        let send = |actions: Rc<RefCell<Vec<Action>>>, who: String, to: u64, data: mlua::String| {
            let data = data.as_bytes();
            if data.len() > porthole_core::protocol::MAX_ADDON_MSG {
                return Err(mlua::Error::external(format!(
                    "message is {} bytes, over the {} byte limit",
                    data.len(),
                    porthole_core::protocol::MAX_ADDON_MSG
                )));
            }
            actions.borrow_mut().push(Action::SendAddonMsg { addon: who, to, data: data.to_vec() });
            Ok(())
        };
        {
            let actions = self.shared.actions.clone();
            let who = self.name();
            net.set(
                "send",
                lua.create_function(move |_, data: mlua::String| send(actions.clone(), who.clone(), 0, data))?,
            )?;
        }
        {
            let actions = self.shared.actions.clone();
            let who = self.name();
            net.set(
                "send_to",
                lua.create_function(move |_, (member, data): (String, mlua::String)| {
                    let to: u64 = member.parse().map_err(|_| mlua::Error::external("member must be a steam id"))?;
                    send(actions.clone(), who.clone(), to, data)
                })?,
            )?;
        }
        {
            let msg_fns = self.shared.msg_fns.clone();
            net.set(
                "on_message",
                lua.create_function(move |_, func: Function| {
                    if msg_fns.borrow().iter().filter(|(a, _)| *a == idx).count() >= HOOKS_MAX {
                    return Err(mlua::Error::external("too many handlers for this event"));
                }
                msg_fns.borrow_mut().push((idx, func));
                    Ok(())
                })?,
            )?;
        }
        porthole.set("net", net)
    }

    fn identity(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        porthole.set("os", lua.create_function(|_, ()| Ok(std::env::consts::OS.to_string()))?)?;
        {
            let strings = self.strings.clone();
            porthole.set(
                "t",
                lua.create_function(move |_, (key, vars): (String, Option<Table>)| Ok(translate(&strings.borrow(), &key, vars)))?,
            )?;
            let lang = self.shared.lang.clone();
            porthole.set("lang", lua.create_function(move |_, ()| Ok(lang.borrow().clone()))?)?;
        }
        porthole.set(
            "random_token",
            // Unpredictable hex string, for secrets a sandboxed Luau RNG can't produce safely (e.g. a management-interface password).
            lua.create_function(|_, ()| {
                let mut buf = [0u8; 16];
                getrandom::getrandom(&mut buf).map_err(|e| mlua::Error::external(e.to_string()))?;
                Ok(buf.iter().map(|b| format!("{b:02x}")).collect::<String>())
            })?,
        )?;
        {
            let context = self.shared.context.clone();
            porthole.set(
                "steam_id",
                lua.create_function(move |_, ()| {
                    let id = context.borrow().steam_id.clone();
                    Ok(if id.is_empty() { None } else { Some(id) })
                })?,
            )?;
        }
        let context = self.shared.context.clone();
        porthole.set("role", lua.create_function(move |_, ()| Ok(context.borrow().role.clone()))?)?;
        let context = self.shared.context.clone();
        porthole.set("lobby_visibility", lua.create_function(move |_, ()| Ok(context.borrow().visibility.clone()))?)
    }

    fn run_helper(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let shared = self.shared.clone();
        let idx = self.idx;
        let who = self.name();
        let allowed = self.manifest.helpers.clone();
        let natives = self.manifest.natives.clone();
        let addon_dir = self.dir.to_path_buf();
        let may_elevate = self.manifest.elevates;
        porthole.set(
            "run_helper",
            lua.create_function(move |lua, opts: Table| {
                let _host_time = HostTime::start(&shared);
                let cmd: Option<String> = opts.get("cmd").unwrap_or(None);
                let native: Option<String> = opts.get("native").unwrap_or(None);
                let mut args: Vec<String> = opts.get("args").unwrap_or_default();
                let on_output: Option<Function> = opts.get("on_output").unwrap_or(None);
                let on_exit: Option<Function> = opts.get("on_exit").unwrap_or(None);
                let elevate: bool = opts.get("elevate").unwrap_or(false);
                // The addon's own line on the elevation card, and a button for another way.
                let tip: Option<String> = opts.get("tip").unwrap_or(None);
                let alternative: Option<String> = opts.get("alternative").unwrap_or(None);

                // The manifest names what may run, so the consent card can show it and a script can't reach past its declared helpers.
                // A native library runs in a porthole process of its own: the command becomes `porthole --native <library> args...`.
                let cmd = match (cmd, native) {
                    (Some(cmd), None) => {
                        let program = program_name(&cmd);
                        if !allowed.iter().any(|h| *h == program) {
                            return Err(mlua::Error::external(format!(
                                "helper {program} is not listed under helpers in addon.toml"
                            )));
                        }
                        cmd
                    }
                    (None, Some(name)) => {
                        if !natives.iter().any(|n| *n == name) {
                            return Err(mlua::Error::external(format!(
                                "native library {name} is not listed under natives in addon.toml"
                            )));
                        }
                        let library = native_library(&addon_dir, &name).ok_or_else(|| {
                            mlua::Error::external(format!("{} is not in this addon for {}", native_file_name(&name), native_platform()))
                        })?;
                        let exe = crate::exe::own_exe().map_err(mlua::Error::external)?;
                        args.splice(0..0, ["--native".to_owned(), library.to_string_lossy().into_owned()]);
                        exe.to_string_lossy().into_owned()
                    }
                    _ => return Err(mlua::Error::external("run_helper takes cmd or native, one of them")),
                };
                if elevate && !may_elevate {
                    return Err(mlua::Error::external("addon.toml does not set elevates = true"));
                }

                let id = shared.next_id();
                {
                    let mut h = shared.helpers.borrow_mut();
                    if let Some(f) = on_output {
                        h.on_output.insert(id, f);
                    }
                    if let Some(f) = on_exit {
                        h.on_exit.insert(id, f);
                    }
                    h.names.insert(id, who.clone());
                    h.owners.insert(id, idx);
                }

                if elevate {
                    // Nothing runs with administrator rights until the user has seen the exact
                    // command and chosen to approve it or run it themselves.
                    prompt_elevated(&shared, id, &who, &cmd, args, tip, alternative);
                } else if let Err(e) = spawn_plain(&shared, id, &cmd, &args) {
                    shared.release(id);
                    return Err(mlua::Error::external(e));
                }

                let handle = lua.create_table()?;
                let shared = shared.clone();
                handle.set(
                    "stop",
                    lua.create_function(move |_, ()| {
                        let _host_time = HostTime::start(&shared);
                        stop_helper(&shared, id);
                        Ok(())
                    })?,
                )?;
                Ok(handle)
            })?,
        )
    }

    fn fetch(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let shared = self.shared.clone();
        let idx = self.idx;
        let who = self.name();
        let runtime = self.runtime_dir();
        porthole.set(
            "fetch",
            // Download over https into the runtime dir, verify the pinned sha256, hand back the path (or unzip into the folder). on_done(path, err).
            lua.create_function(move |_, opts: Table| {
                let url: String = opts.get("url")?;
                let sha256: String = opts.get("sha256")?;
                let to: String = opts.get("to")?;
                let unzip: bool = opts.get("unzip").unwrap_or(false);
                let exec: bool = opts.get("exec").unwrap_or(false);
                let on_done: Function = opts.get("on_done")?;
                let on_progress: Option<Function> = opts.get("on_progress").unwrap_or(None);
                if !url.starts_with("https://") {
                    return Err(mlua::Error::external("fetch needs an https:// url"));
                }
                let sha256 = sha256.trim().to_ascii_lowercase();
                if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(mlua::Error::external("sha256 must be 64 hex digits"));
                }
                let dest = runtime.join(sanitize_rel(&to));
                if dest == runtime {
                    return Err(mlua::Error::external("fetch needs a file or folder name in `to`"));
                }
                let id = shared.next_id();
                {
                    let mut h = shared.helpers.borrow_mut();
                    h.on_exit.insert(id, on_done);
                    if let Some(f) = on_progress {
                        h.on_progress.insert(id, f);
                    }
                    h.names.insert(id, who.clone());
                    h.owners.insert(id, idx);
                }
                let tx = shared.status_tx.clone();
                std::thread::spawn(move || {
                    let result = download_verified(&url, &sha256, &dest, unzip, exec, |done, total| {
                        let _ = tx.send(HelperEvent::Progress { id, done, total });
                    });
                    let _ = tx.send(HelperEvent::Fetched { id, result });
                });
                Ok(id)
            })?,
        )
    }

    fn system(&self, lua: &Lua, porthole: &Table) -> mlua::Result<()> {
        let s = &self.shared;
        let idx = self.idx;
        let base = self.dir.to_path_buf();
        let runtime = self.runtime_dir();
        {
            let base = base.clone();
            porthole.set(
                "addon_dir",
                lua.create_function(move |_, ()| Ok(base.to_string_lossy().into_owned()))?,
            )?;
        }
        {
            let runtime = runtime.clone();
            porthole.set(
                "runtime_dir",
                lua.create_function(move |_, ()| {
                    std::fs::create_dir_all(&runtime).map_err(mlua::Error::external)?;
                    Ok(runtime.to_string_lossy().into_owned())
                })?,
            )?;
        }
        {
            let base = base.clone();
            porthole.set(
                "read_file",
                lua.create_function(move |_, rel: String| {
                    std::fs::read_to_string(base.join(sanitize_rel(&rel))).map_err(mlua::Error::external)
                })?,
            )?;
        }
        {
            let runtime = runtime.clone();
            porthole.set(
                "read_runtime",
                lua.create_function(move |_, rel: String| {
                    Ok(std::fs::read_to_string(runtime.join(sanitize_rel(&rel))).ok())
                })?,
            )?;
        }
        {
            let runtime = runtime.clone();
            porthole.set(
                "write_file",
                lua.create_function(move |_, (rel, content): (String, String)| {
                    std::fs::create_dir_all(&runtime).map_err(mlua::Error::external)?;
                    let path = runtime.join(sanitize_rel(&rel));
                    std::fs::write(&path, content).map_err(mlua::Error::external)?;
                    Ok(path.to_string_lossy().into_owned())
                })?,
            )?;
        }
        porthole.set(
            "exists",
            lua.create_function(|_, path: String| Ok(Path::new(&path).exists()))?,
        )?;
        {
            let listening = self.shared.listening.clone();
            porthole.set("listening", lua.create_function(move |lua, ()| listening_table(lua, &listening.borrow()))?)?;
        }
        {
            let fns = self.shared.listening_fns.clone();
            let idx = self.idx;
            porthole.set(
                "on_listening",
                lua.create_function(move |_, f: Function| {
                    if fns.borrow().iter().filter(|(a, _)| *a == idx).count() >= HOOKS_MAX {
                    return Err(mlua::Error::external("too many handlers for this event"));
                }
                fns.borrow_mut().push((idx, f));
                    Ok(())
                })?,
            )?;
        }
        porthole.set(
            "which",
            lua.create_function(|_, name: String| {
                // Next to the porthole binary first: a helper built alongside it, or bundled.
                let beside = crate::exe::own_exe().ok().and_then(|p| p.parent().and_then(|d| find_program_in(d, &name)));
                if let Some(p) = beside {
                    return Ok(Some(p.to_string_lossy().into_owned()));
                }
                let found = resolve_program(&name);
                Ok(if crate::hostside::has_file(Path::new(&found)) { Some(found) } else { None })
            })?,
        )?;
        porthole.set(
            "free_port",
            lua.create_function(|_, ()| {
                let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(mlua::Error::external)?;
                Ok(l.local_addr().map_err(mlua::Error::external)?.port())
            })?,
        )?;
        {
            let deadline = s.deadline.clone();
            porthole.set(
                "tcp_send",
                lua.create_function(move |_, (port, data): (u16, String)| {
                    // Best-effort write to a loopback TCP port, for a helper's control protocol (e.g. a management socket).
                    use std::io::Write;
                    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                    deadline.set(deadline.get() + 2 * LOOPBACK_TIMEOUT);
                    if let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, LOOPBACK_TIMEOUT) {
                        let _ = stream.set_write_timeout(Some(LOOPBACK_TIMEOUT));
                        let _ = stream.write_all(data.as_bytes());
                        let _ = stream.flush();
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            // Bidirectional loopback line-socket: connect, stream each inbound line to on_line, return a handle with send/close.
            // The read side an elevated child's pipes don't give us.
            let helpers = s.helpers.clone();
            let status_tx = s.status_tx.clone();
            let deadline = s.deadline.clone();
            porthole.set(
                "tcp_open",
                lua.create_function(move |lua, (port, on_line): (u16, Option<Function>)| {
                    use std::io::{BufRead, BufReader};
                    let open = {
                        let h = helpers.borrow();
                        h.sockets.keys().filter(|id| h.owners.get(id) == Some(&idx)).count()
                    };
                    if open >= SOCKETS_MAX {
                        return Err(mlua::Error::external(format!("{SOCKETS_MAX} sockets already open; close one first")));
                    }
                    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                    deadline.set(deadline.get() + LOOPBACK_TIMEOUT);
                    let stream = match std::net::TcpStream::connect_timeout(&addr, LOOPBACK_TIMEOUT) {
                        Ok(s) => s,
                        Err(_) => return Ok(mlua::Value::Nil), // addon retries on tick
                    };
                    let _ = stream.set_write_timeout(Some(LOOPBACK_TIMEOUT));
                    let reader = match stream.try_clone() {
                        Ok(r) => r,
                        Err(_) => return Ok(mlua::Value::Nil),
                    };
                    let id = {
                        let mut h = helpers.borrow_mut();
                        let id = h.next_id;
                        h.next_id += 1;
                        if let Some(f) = on_line {
                            h.on_output.insert(id, f);
                        }
                        h.sockets.insert(id, stream);
                        h.owners.insert(id, idx);
                        id
                    };
                    let tx = status_tx.clone();
                    std::thread::spawn(move || {
                        for line in BufReader::new(reader).lines().map_while(Result::ok) {
                            let _ = tx.send(HelperEvent::Line { id, text: line });
                        }
                        let _ = tx.send(HelperEvent::Exited { id, code: None, note: None });
                    });
                    let handle = lua.create_table()?;
                    {
                        let helpers = helpers.clone();
                        handle.set(
                            "send",
                            lua.create_function(move |_, data: String| {
                                use std::io::Write;
                                if let Some(sock) = helpers.borrow().sockets.get(&id) {
                                    let mut w: &std::net::TcpStream = sock;
                                    let _ = w.write_all(data.as_bytes());
                                    let _ = w.flush();
                                }
                                Ok(())
                            })?,
                        )?;
                    }
                    {
                        let helpers = helpers.clone();
                        handle.set(
                            "close",
                            lua.create_function(move |_, ()| {
                                if let Some(sock) = helpers.borrow_mut().sockets.remove(&id) {
                                    let _ = sock.shutdown(std::net::Shutdown::Both);
                                }
                                Ok(())
                            })?,
                        )?;
                    }
                    Ok(mlua::Value::Table(handle))
                })?,
            )?;
        }
        {
            let context = s.context.clone();
            porthole.set(
                "forwards",
                lua.create_function(move |lua, ()| {
                    let arr = lua.create_table()?;
                    for (i, (proto, port, local, label)) in
                        context.borrow().forwards.iter().enumerate()
                    {
                        let t = lua.create_table()?;
                        t.set("proto", proto.clone())?;
                        t.set("port", *port)?;
                        t.set("local", *local)?;
                        t.set("label", label.clone())?;
                        arr.set(i + 1, t)?;
                    }
                    Ok(arr)
                })?,
            )?;
        }
        // Port control is declared in the manifest so the consent card can say "shares a port over the tunnel" before the addon runs.
        if self.manifest.ports.iter().any(|p| p == "share") {
            let actions = s.actions.clone();
            porthole.set(
                "share_port",
                lua.create_function(move |_, (proto, port, label): (String, u16, Option<String>)| {
                    actions.borrow_mut().push(Action::SharePort { proto, port, label });
                    Ok(())
                })?,
            )?;
        }
        if self.manifest.ports.iter().any(|p| p == "approve") {
            let actions = s.actions.clone();
            porthole.set(
                "approve_port",
                lua.create_function(move |_, (proto, port, local): (String, u16, Option<u16>)| {
                    actions.borrow_mut().push(Action::ApprovePort { proto, port, local });
                    Ok(())
                })?,
            )?;
        }
        Ok(())
    }
}

// ---- helpers: sidecar socket ----

/// One helper at a time; it must open with the token from the rendezvous file.
fn start_sidecar(shared: &Shared, idx: usize, who: &str, runtime: &Path) -> std::io::Result<PathBuf> {
    if let Some(link) = shared.sidecars.borrow().get(&idx) {
        return Ok(link.file.clone());
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let mut raw = [0u8; 16];
    getrandom::getrandom(&mut raw).map_err(|e| std::io::Error::other(e.to_string()))?;
    let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(runtime)?;
    // Per process: a second Porthole must not hand its helper this one's port and token.
    let file = runtime.join(format!("sidecar-{}.txt", std::process::id()));
    porthole_sidecar::Rendezvous { port, token: token.clone() }.write(&file)?;

    let sink: DgramSink = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    shared.sidecars.borrow_mut().insert(idx, SidecarLink {
        file: file.clone(), port, sink: sink.clone(), stop: stop.clone(),
        applied_member_values: RefCell::new(HashMap::new()),
    });
    shared.actions.borrow_mut().push(Action::SidecarSink { addon: who.to_owned(), sink: Some(sink.clone()) });

    let tx = shared.status_tx.clone();
    let out = shared.dgram_out.clone();
    let name = who.to_owned();
    // A thread per connection so a lingering helper never blocks the next; the newest wins.
    let live: Arc<Mutex<(u64, Option<std::net::TcpStream>)>> = Arc::new(Mutex::new((0, None)));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Ok(stream) = stream else { continue };
            let (token, sink, tx, out, name, live) = (token.clone(), sink.clone(), tx.clone(), out.clone(), name.clone(), live.clone());
            std::thread::spawn(move || serve_helper(stream, &token, &sink, &tx, &out, &name, idx, &live));
        }
    });
    Ok(file)
}

/// A helper says hello once its adapter is open, which a first driver install can take a while over.
const HELPER_SETUP: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 180 });

#[allow(clippy::too_many_arguments)]
fn serve_helper(
    stream: std::net::TcpStream,
    token: &str,
    sink: &DgramSink,
    tx: &std::sync::mpsc::Sender<HelperEvent>,
    out: &Arc<Mutex<Option<DgramOut>>>,
    name: &str,
    idx: usize,
    live: &Arc<Mutex<(u64, Option<std::net::TcpStream>)>>,
) {
    // Loopback Nagle plus delayed ACK adds ~40 ms per hop to small LAN frames.
    let _ = stream.set_nodelay(true);
    let Ok(read_half) = stream.try_clone() else { return };
    // Set on the reading handle: on Windows a cloned socket keeps its own timeout.
    let _ = read_half.set_read_timeout(Some(HELPER_SETUP));
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, read_half);
    match Frame::read(&mut reader) {
        Ok(Frame::Hello { token: t }) if t == token => {}
        Ok(Frame::Failed { token: t, reason }) if t == token => {
            // A failed second start has no bearing on an already connected helper.
            if let Ok(current) = sink.lock() && current.is_none() {
                let _ = tx.send(HelperEvent::SidecarFailed { addon: idx, reason });
            }
            return;
        }
        _ => return,
    }
    let _ = reader.get_ref().set_read_timeout(None);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let (queue, frames) = std::sync::mpsc::sync_channel::<Frame>(SINK_QUEUE);
    let generation = {
        let Ok(mut guard) = live.lock() else { return };
        let Ok(mut current) = sink.lock() else { return };
        if let Some(previous) = guard.1.take() {
            let _ = previous.shutdown(std::net::Shutdown::Both);
        }
        guard.0 += 1;
        guard.1 = stream.try_clone().ok();
        *current = Some(queue);
        let _ = tx.send(HelperEvent::SidecarState { addon: idx, connected: true });
        guard.0
    };
    std::thread::spawn(move || {
        use std::io::Write;
        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, stream);
        let mut next = frames.recv().ok();
        while let Some(frame) = next.take() {
            let bye = matches!(frame, Frame::Bye);
            if frame.write(&mut writer).is_err() || bye {
                break;
            }
            match frames.try_recv() {
                Ok(frame) => next = Some(frame),
                Err(_) => {
                    if writer.flush().is_err() {
                        break;
                    }
                    next = frames.recv().ok();
                }
            }
        }
        let _ = writer.flush();
        let _ = writer.get_ref().shutdown(std::net::Shutdown::Both);
    });
    loop {
        match Frame::read(&mut reader) {
            Ok(Frame::Dgram { member, data }) => {
                let f = out.lock().ok().and_then(|g| g.clone());
                if let Some(f) = f {
                    f(name.to_owned(), member, data);
                }
            }
            Ok(Frame::Log { line }) => {
                let _ = tx.send(HelperEvent::SidecarLog { addon: idx, line });
            }
            Ok(Frame::Bye) | Err(_) => break,
            Ok(_) => {}
        }
    }
    if let Ok(mut guard) = live.lock() && guard.0 == generation {
        guard.1 = None;
        if let Ok(mut current) = sink.lock() {
            *current = None;
        }
        let _ = tx.send(HelperEvent::SidecarState { addon: idx, connected: false });
    }
}

// ---- helpers: processes ----

fn stop_helper(shared: &Shared, id: u64) {
    if shared.prompts.borrow_mut().remove(&id).is_some() {
        shared.actions.borrow_mut().push(Action::DismissPrompt(id));
        shared.release(id);
        return;
    }
    let mut h = shared.helpers.borrow_mut();
    if let Some(mut child) = h.children.remove(&id) {
        // SIGTERM, not SIGKILL: a native helper cleans up on it (drops its adapter, firewall rules, routes)
        // where SIGKILL leaves them behind. Reaches only a helper we can signal (root on a headless host);
        // an elevated GUI helper ignores it and ends when its sidecar closes.
        #[cfg(unix)]
        unsafe {
            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
        }
        #[cfg(not(unix))]
        let _ = child.kill();
        // Reaped aside, or it stays a zombie: a helper cleaning up on SIGTERM can take a while.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    #[cfg(windows)]
    if let Some(hproc) = h.elevated.remove(&id) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::TerminateProcess;
        unsafe {
            TerminateProcess(hproc as _, 1);
            CloseHandle(hproc as _);
        }
    }
}

fn spawn_plain(shared: &Shared, id: u64, program: &str, args: &[String]) -> std::io::Result<()> {
    let mut command = Command::new(program);
    command.args(args);
    spawn_piped(shared, id, command, None)
}

#[cfg(not(windows))]
fn in_path(bin: &str) -> bool {
    crate::hostside::tool_path(bin).is_some()
}

/// Only after the user approved the prompt. pkexec / osascript / UAC; the app itself stays unprivileged.
fn prompt_elevated(shared: &Shared, id: u64, addon: &str, cmd: &str, args: Vec<String>, tip: Option<String>, alternative: Option<String>) {
    let request = ElevateRequest { addon: addon.to_owned(), program: resolve_program(cmd), args, tip, alternative };
    let password = if needs_sudo_password() { Password::Sudo } else { Password::No };
    push_elevate_prompt(shared, id, request, password);
}

fn push_elevate_prompt(shared: &Shared, id: u64, request: ElevateRequest, password: Password) {
    push_card(shared, id, &request, password);
    shared.prompts.borrow_mut().insert(id, PendingPrompt::Elevate(request));
}

fn push_card(shared: &Shared, id: u64, request: &ElevateRequest, password: Password) {
    let kind = PromptKind::Elevate {
        command: shell_line(&request.program, &request.args),
        tip: request.tip.clone(),
        alternative: request.alternative.clone(),
        password,
    };
    shared.actions.borrow_mut().push(Action::Prompt(Prompt { id, addon: request.addon.clone(), kind }));
}

/// Linux without pkexec. Where pkexec exists it goes first even with no agent to show a prompt:
/// polkit may allow it outright (SteamOS does for its password-less user, where sudo refuses), and a
/// pkexec that cannot ask hands the request back as a password card.
#[cfg(target_os = "linux")]
fn needs_sudo_password() -> bool {
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    !root && in_path("sudo") && !in_path("pkexec")
}

#[cfg(not(target_os = "linux"))]
fn needs_sudo_password() -> bool {
    false
}

/// Where a sudo card can only mean pkexec already failed: answering it with Yes would run pkexec again.
pub fn pkexec_present() -> bool {
    #[cfg(not(windows))]
    {
        cfg!(target_os = "linux") && in_path("pkexec")
    }
    #[cfg(windows)]
    {
        false
    }
}

/// pkexec's own words when it has no agent to ask through, or polkit turns the user away outright.
fn pkexec_cannot_ask(line: &str) -> bool {
    line.contains("No authentication agent found")
        || line.contains("Error creating textual authentication agent")
        || line.contains("Error executing command as another user: Not authorized")
}

static CLI_ADDONS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
static CLI_ALLOW_ELEVATION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The command line's --addons and --allow-elevation, for this run only.
pub fn set_cli_choices(addons: Vec<String>, allow_elevation: bool) {
    let _ = CLI_ADDONS.set(addons);
    CLI_ALLOW_ELEVATION.store(allow_elevation, std::sync::atomic::Ordering::Relaxed);
}

pub fn cli_addons() -> &'static [String] {
    CLI_ADDONS.get().map_or(&[], Vec::as_slice)
}

pub fn cli_allows_elevation() -> bool {
    CLI_ALLOW_ELEVATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Checks the password against sudo before the helper gets it, so a typo keeps the card open.
/// Without -k, so sudo remembers it for a few minutes and the helper can then run with -n.
#[cfg(unix)]
pub fn sudo_password_works(password: &str) -> bool {
    use std::io::Write;
    // Empty: a sudo set up to need no password.
    if password.is_empty() {
        return crate::hostside::command("sudo").args(["-n", "true"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    }
    let Ok(mut child) = crate::hostside::command("sudo")
        .args(["-S", "-v", "-p", ""])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{password}\n").as_bytes());
    }
    child.wait().is_ok_and(|s| s.success())
}

#[cfg(not(unix))]
pub fn sudo_password_works(_password: &str) -> bool {
    false
}

#[cfg(unix)]
fn spawn_with_sudo_password(shared: &Shared, id: u64, request: &ElevateRequest, password: &str) -> std::io::Result<()> {
    let mut command = Command::new("sudo");
    // The check above left sudo remembering us, so the helper runs with nothing on its input: a
    // rule that needs no password for it would otherwise hand it the typed line.
    let remembered = || crate::hostside::command("sudo").args(["-n", "-v"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if password.is_empty() || remembered() {
        command.arg("-n").arg(&request.program).args(&request.args);
        return spawn_piped(shared, id, command, None);
    }
    // Only where sudo remembers nothing (timestamp_timeout=0); -k makes it read the line.
    command.args(["-S", "-k", "-p", ""]).arg(&request.program).args(&request.args);
    spawn_piped(shared, id, command, Some(format!("{password}\n").into_bytes()))
}

#[cfg(not(unix))]
fn spawn_with_sudo_password(shared: &Shared, id: u64, request: &ElevateRequest, _password: &str) -> std::io::Result<()> {
    spawn_elevated(shared, id, request)
}

#[cfg(target_os = "linux")]
fn retry_with_sudo(shared: &Shared, id: u64, request: &ElevateRequest) -> bool {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", include_str!("../../scripts/addon-sudo.sh"), "porthole-sudo"]).arg(&request.program).args(&request.args);
    shared.pkexec_runs.borrow_mut().insert(id, PkexecRun {
        request: request.clone(), cannot_ask: false, declined: None, agent: None,
        method: ElevationMethod::Sudo, session_failed: false, started: false,
    });
    if spawn_streams(shared, id, command, None, true).is_ok() {
        return true;
    }
    shared.pkexec_runs.borrow_mut().remove(&id);
    false
}

/// In a Steam Linux Runtime container the agent has to sit beside pkexec on the host, so both run
/// in one process of ours there, which asks back here for the password.
#[cfg(target_os = "linux")]
fn retry_with_host_agent(shared: &Shared, id: u64, request: &ElevateRequest) -> bool {
    let Ok(exe) = crate::exe::own_exe() else { return false };
    crate::logbook::line("polkit agent: no agent in this session, pkexec runs again on the host with ours");
    let mut command = Command::new(exe);
    command.arg("--polkit-run").arg(&request.program).args(&request.args);
    shared.pkexec_runs.borrow_mut().insert(id, PkexecRun { request: request.clone(), cannot_ask: false, declined: None, agent: None, method: ElevationMethod::Agent, session_failed: false, started: false });
    if spawn_streams(shared, id, command, None, true).is_ok() {
        return true;
    }
    shared.pkexec_runs.borrow_mut().remove(&id);
    false
}

#[cfg(target_os = "linux")]
fn retry_with_own_agent(shared: &Shared, id: u64, request: &ElevateRequest) -> bool {
    if crate::hostside::contained() {
        return retry_with_host_agent(shared, id, request);
    }
    let status = shared.status_tx.clone();
    // Runs on the agent's own thread and waits there for the card's answer.
    let ask = move |wrong: bool| -> Option<String> {
        let (reply, answer) = std::sync::mpsc::channel();
        status.send(HelperEvent::PolkitAsk { id, wrong, reply }).ok()?;
        answer.recv_timeout(std::time::Duration::from_secs(600)).ok().flatten()
    };
    // Unregistering while polkit still awaits the reply would cancel a correct password, so it
    // stays until pkexec has started the helper (release_finished_agents).
    let agent = match super::polkit_agent::PolkitAgent::register(request.program.clone(), Box::new(ask)) {
        Ok(agent) => agent,
        Err(e) => {
            crate::logbook::line(&format!("polkit agent: not registered: {e}"));
            return false;
        }
    };
    crate::logbook::line("polkit agent: no agent in this session, pkexec runs again with ours");
    let mut command = Command::new("pkexec");
    command.arg(&request.program).args(&request.args);
    shared.pkexec_runs.borrow_mut().insert(id, PkexecRun { request: request.clone(), cannot_ask: false, declined: None, agent: Some(agent), method: ElevationMethod::Agent, session_failed: false, started: false });
    if spawn_piped(shared, id, command, None).is_ok() {
        return true;
    }
    shared.pkexec_runs.borrow_mut().remove(&id);
    false
}

fn spawn_elevated(shared: &Shared, id: u64, request: &ElevateRequest) -> std::io::Result<()> {
    let (program, args) = (request.program.as_str(), request.args.as_slice());
    if crate::hostside::sealed() {
        return Err(std::io::Error::other("the Flatpak sandbox cannot reach the system"));
    }
    #[cfg(windows)]
    {
        win_elevate_spawn(shared, id, program, args)
    }
    #[cfg(not(windows))]
    {
        let mut command = if cfg!(target_os = "macos") {
            let mut c = Command::new("osascript");
            c.arg("-e").arg(applescript_admin(program, args));
            c
        } else if unsafe { libc::geteuid() } == 0 {
            // Already root (a container, or the CLI relaunched under sudo): run the helper straight, so no pkexec/sudo need be present.
            let mut c = Command::new(program);
            c.args(args);
            c
        } else {
            // Linux: pkexec gives the GUI a graphical prompt; where it's absent (headless CLI), fall
            // back to sudo, which reads the password from /dev/tty, so the piped stdio is fine.
            let pkexec = in_path("pkexec");
            if pkexec {
                shared.pkexec_runs.borrow_mut().insert(id, PkexecRun {
                    request: request.clone(),
                    cannot_ask: false,
                    declined: None,
                    #[cfg(target_os = "linux")]
                    agent: None,
                    method: ElevationMethod::Pkexec, session_failed: false,
                    started: false,
                });
            }
            let mut c = Command::new(if pkexec { "pkexec" } else { "sudo" });
            c.arg(program).args(args);
            c
        };
        command.args::<[&str; 0], _>([]);
        spawn_piped(shared, id, command, None)
    }
}

/// Spawn with stdout/stderr piped; reader threads stream each line to the addon, and the exit is signalled when stdout closes.
/// `input` is written to stdin, which is then closed.
fn spawn_piped(shared: &Shared, id: u64, command: Command, input: Option<Vec<u8>>) -> std::io::Result<()> {
    spawn_streams(shared, id, command, input, false)
}

/// `asks`: the helper is our `--polkit-run`, whose password requests on stderr are answered on
/// its stdin, kept open for that.
fn spawn_streams(shared: &Shared, id: u64, command: Command, input: Option<Vec<u8>>, asks: bool) -> std::io::Result<()> {
    let mut command = crate::hostside::rehome(command);
    command.stdin(if input.is_some() || asks { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    let mut answers = child.stdin.take();
    if let (Some(bytes), Some(mut stdin)) = (input, answers.take_if(|_| !asks)) {
        use std::io::Write;
        let _ = stdin.write_all(&bytes);
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    shared.helpers.borrow_mut().children.insert(id, child);
    let err_reader = stderr.map(|err| {
        let tx = shared.status_tx.clone();
        std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                #[cfg(target_os = "linux")]
                if asks && relayed_from_host_agent(&line, id, &tx, answers.as_mut()) {
                    continue;
                }
                if !line.trim().is_empty() {
                    let _ = tx.send(HelperEvent::Line { id, text: line });
                }
            }
        })
    });
    let tx = shared.status_tx.clone();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send(HelperEvent::Line { id, text: line });
            }
        }
        // Helpers answer on stderr; its last line must arrive before the exit releases them.
        if let Some(reader) = err_reader {
            let _ = reader.join();
        }
        let _ = tx.send(HelperEvent::Exited { id, code: None, note: None });
    });
    Ok(())
}

/// A line of `--polkit-run` meant for us and not the addon: its log, or a password request, which
/// waits here for the card.
#[cfg(target_os = "linux")]
fn relayed_from_host_agent(line: &str, id: u64, tx: &Sender<HelperEvent>, answers: Option<&mut std::process::ChildStdin>) -> bool {
    use super::polkit_agent::{ASK_MARK, LOG_MARK};
    use std::io::Write;
    if let Some(text) = line.strip_prefix(LOG_MARK) {
        crate::logbook::line(text);
        return true;
    }
    let Some(wrong) = line.strip_prefix(ASK_MARK) else { return false };
    let (reply, answer) = std::sync::mpsc::channel();
    let password = tx
        .send(HelperEvent::PolkitAsk { id, wrong: wrong.trim() == "1", reply })
        .ok()
        .and_then(|()| answer.recv_timeout(std::time::Duration::from_secs(600)).ok().flatten());
    if let Some(stdin) = answers {
        let said = password.map_or("-\n".to_owned(), |p| format!("+{p}\n"));
        let _ = stdin.write_all(said.as_bytes()).and_then(|()| stdin.flush());
    }
    true
}

/// The command as the user would type it, for the elevation card to offer for copying: `sudo` on Unix, bare on Windows (an admin prompt).
fn shell_line(program: &str, args: &[String]) -> String {
    // By the host's names: a terminal is outside the sandbox.
    let host = |s: &str| if Path::new(s).is_absolute() { crate::hostside::host_name(Path::new(s)).to_string_lossy().into_owned() } else { s.to_owned() };
    let mut parts: Vec<String> = Vec::with_capacity(args.len() + 2);
    if !cfg!(windows) {
        parts.push("sudo".to_owned());
    }
    parts.push(shell_quote(&host(program)));
    parts.extend(args.iter().map(|a| shell_quote(&host(a))));
    parts.join(" ")
}

fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:=+,@%".contains(&b));
    if plain {
        return arg.to_owned();
    }
    if cfg!(windows) {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

// `do shell script` takes one shell line; each argument is single-quoted for sh and the whole
// line is escaped for the AppleScript string literal it sits in.
fn applescript_admin(program: &str, args: &[String]) -> String {
    let mut line = shell_quote(program);
    for a in args {
        line.push(' ');
        line.push_str(&shell_quote(a));
    }
    let escaped = line.replace('\\', "\\\\").replace('"', "\\\"");
    format!("do shell script \"{escaped}\" with administrator privileges")
}

pub fn native_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

pub fn native_file_name(name: &str) -> String {
    format!("{}{name}{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX)
}

fn native_library(addon_dir: &Path, name: &str) -> Option<PathBuf> {
    let file = native_file_name(name);
    let platform = native_platform();
    let packaged = addon_dir.join("bin").join(&platform).join(&file);
    if packaged.is_file() {
        return Some(packaged);
    }
    #[cfg(target_os = "macos")]
    {
        let universal = addon_dir.join("bin/macos-universal").join(&file);
        if universal.is_file() {
            return Some(universal);
        }
    }
    let exe = crate::exe::own_exe().ok();
    let bin = exe.as_deref().and_then(Path::parent);
    let beside = bin.map(|dir| dir.join(&file));
    if let Some(bin) = bin {
        let root = crate::exe::shared_dir(bin);
        if root != bin && addon_dir.parent() == Some(root.join("addons/bundled").as_path()) {
            // An overlaid depot may still contain an obsolete native library.
            return None;
        }
    }
    let own = addon_dir.join("native").join(platform).join(file);
    if own.is_file() {
        return Some(own);
    }
    beside.filter(|p| p.is_file())
}

// Only ever run in a process started for it, never inside the app.
pub fn run_native(library: &Path, args: &[String]) -> Result<i32, String> {
    use std::ffi::{c_char, c_int, CString};
    let owned: Vec<CString> = args
        .iter()
        .map(|a| CString::new(a.as_str()).map_err(|_| format!("argument {a:?} holds a NUL byte")))
        .collect::<Result<_, _>>()?;
    let argv: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
    // SAFETY: the library is the addon's own, named on the command line the user approved; the
    // entry has the C signature every Porthole native library exports, and argv outlives the call.
    unsafe {
        let lib = libloading::Library::new(library).map_err(|e| e.to_string())?;
        let entry: libloading::Symbol<unsafe extern "C" fn(c_int, *const *const c_char) -> c_int> =
            lib.get(b"porthole_native_main\0").map_err(|e| format!("{}: {e}", library.display()))?;
        let result = entry(argv.len() as c_int, argv.as_ptr());
        // Exit callbacks registered by the addon can still run when this helper process ends.
        std::mem::forget(lib);
        Ok(result)
    }
}

fn listening_table(lua: &Lua, list: &[(String, String, u16)]) -> mlua::Result<Table> {
    let out = lua.create_table()?;
    for (program, proto, port) in list {
        let t = lua.create_table()?;
        t.set("program", program.as_str())?;
        t.set("proto", proto.as_str())?;
        t.set("port", *port)?;
        out.push(t)?;
    }
    Ok(out)
}

fn program_name(cmd: &str) -> String {
    // Split on both separators: a Windows path in a manifest-driven config must
    // resolve the same way when the check runs in a test on Linux.
    let base = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);
    // Windows runs "tool.Exe", "tool.cmd" and "tool" alike, so the name is taken without them, in any case.
    let lower = base.to_ascii_lowercase();
    let cut = [".exe", ".com", ".bat", ".cmd"].iter().find(|ext| lower.ends_with(*ext)).map_or(0, |ext| ext.len());
    base[..base.len() - cut].to_owned()
}

fn find_program_in(dir: &Path, cmd: &str) -> Option<PathBuf> {
    let mut names = vec![cmd.to_owned()];
    if cfg!(windows) && !cmd.to_ascii_lowercase().ends_with(".exe") {
        names.push(format!("{cmd}.exe"));
    }
    names.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

// pkexec needs an absolute path.
fn resolve_program(cmd: &str) -> String {
    if Path::new(cmd).is_absolute() {
        return cmd.to_string();
    }
    // A helper runs on the host, whose tools a Steam Linux Runtime container does not have.
    if crate::hostside::contained() {
        return crate::hostside::tool_path(cmd).map_or_else(|| cmd.to_string(), |p| p.to_string_lossy().into_owned());
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if let Some(found) = find_program_in(&dir, cmd) {
                return found.to_string_lossy().into_owned();
            }
        }
    }
    cmd.to_string()
}

fn toml_string(v: &toml::Value) -> String {
    v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string())
}

// Keep a relative path from an addon inside the folder it is joined onto (drops
// any leading `/` or `..` so a script cannot reach outside).
fn sanitize_rel(rel: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        if let std::path::Component::Normal(c) = comp {
            out.push(c);
        }
    }
    out
}

// ---- helpers: downloads ----

/// Downloads to `dest.part` and checks the SHA-256 before anything lands at `dest`.
fn download_verified(
    url: &str,
    sha256: &str,
    dest: &Path,
    unzip: bool,
    exec: bool,
    progress: impl Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    use std::io::{Read, Write};

    let agent = ureq::AgentBuilder::new()
        .resolver(super::news::AfterSteamInit)
        .timeout_connect(FETCH_CONNECT_TIMEOUT)
        .build();
    let response = agent.get(url).call().map_err(|e| one_line(&e.to_string()))?;
    let total: Option<u64> = response.header("Content-Length").and_then(|v| v.parse().ok());
    if total.is_some_and(|t| t > FETCH_MAX_BYTES) {
        return Err("file is larger than the download limit".into());
    }
    let parent = dest.parent().ok_or("bad destination")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let part = parent.join(format!("{}.part", dest.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut reader = response.into_reader();
    let mut hasher = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 64 << 10];
    let mut done: u64 = 0;
    let mut last_report = 0;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > FETCH_MAX_BYTES {
            let _ = std::fs::remove_file(&part);
            return Err("file is larger than the download limit".into());
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        if done - last_report >= FETCH_PROGRESS_STEP {
            last_report = done;
            progress(done, total);
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    drop(file);
    let digest = hasher.finish();
    let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if hex != sha256 {
        let _ = std::fs::remove_file(&part);
        return Err("checksum mismatch, the download was discarded".into());
    }
    progress(done, total);

    if unzip {
        let extracted = extract_zip(&part, dest);
        let _ = std::fs::remove_file(&part);
        extracted?;
        return Ok(dest.to_path_buf());
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&part, dest).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    if exec {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755));
    }
    // Windows has no exec bit; the flag means nothing there.
    #[cfg(not(unix))]
    let _ = exec;
    Ok(dest.to_path_buf())
}

/// Refuses entries that would land outside `dir` and skips symlinks.
fn extract_zip(zip_path: &Path, dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else { continue };
        if rel.components().next().is_none() {
            continue;
        }
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            continue;
        }
        let out = dir.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut f = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

// ---- helpers: windows elevation ----

// Generic UAC elevation of a command (the Windows analog of the pkexec wrap). The elevated child
// can't inherit our pipes, so there's no output channel here (the addon uses tcp_open).
#[cfg(windows)]
fn shell_execute_runas(program: &str, args: &[String]) -> std::io::Result<isize> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }
    // ShellExecuteEx takes one parameter string; quote each arg so paths with spaces survive.
    let params: String = args
        .iter()
        .map(|a| format!("\"{}\"", a.replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(" ");
    let verb = wide("runas");
    let file = wide(program);
    let par = wide(&params);

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = par.as_ptr();
    info.nShow = SW_HIDE;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info.hProcess as isize)
}

// Register a UAC-elevated helper: launch it, track its handle for stop, and signal its exit code when it ends (no stdout to read on this path).
#[cfg(windows)]
fn win_elevate_spawn(shared: &Shared, id: u64, program: &str, args: &[String]) -> std::io::Result<()> {
    let hproc = shell_execute_runas(program, args)?;
    shared.helpers.borrow_mut().elevated.insert(id, hproc);
    let tx = shared.status_tx.clone();
    std::thread::spawn(move || {
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        const INFINITE: u32 = 0xFFFF_FFFF;
        let mut code: u32 = 0;
        unsafe {
            WaitForSingleObject(hproc as _, INFINITE);
            GetExitCodeProcess(hproc as _, &mut code);
        }
        let _ = tx.send(HelperEvent::Exited { id, code: Some(code as i32), note: None });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_addon_error_reads_without_its_source_path() {
        let raw = "runtime error: crates/porthole-app/src/gui/addons/bundled/virtual-lan/main.luau:12: attempt to index nil with 'start'\nstack traceback:";
        assert_eq!(one_line(raw), "attempt to index nil with 'start'");
        assert_eq!(one_line("bad port: 70000"), "bad port: 70000", "a reason with its own colon stays whole");
    }

    fn host_with(manifest: &str, script: &str) -> (AddonHost, tempfile::TempDir) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("user").join("t");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("addon.toml"), manifest).unwrap();
        std::fs::write(dir.join("main.luau"), script).unwrap();
        let run = root.path().join("run");
        let host = AddonHost::load(Path::new("/nonexistent"), root.path(), &run, &Default::default(), &Default::default(), &Default::default(), "english", None);
        (host, root)
    }

    #[test]
    fn addons_own_their_member_highlights_and_settings_status() {
        let root = tempfile::tempdir().unwrap();
        for name in ["ready-check", "turn-order"] {
            let dir = root.path().join("user").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("addon.toml"), format!("name = '{name}'\ncapabilities = ['ui', 'roster']")).unwrap();
            std::fs::write(dir.join("main.luau"), format!(r#"
                porthole.ui.set_settings_status("status", "{name}")
                porthole.on_roster_change(function()
                    porthole.ui.highlight_member("42", true)
                end)
            "#)).unwrap();
        }
        let host = AddonHost::load(root.path(), root.path(), &root.path().join("run"),
            &Default::default(), &Default::default(), &Default::default(), "english", None);
        host.set_roster(vec![(42, "Guest".into(), false)], 1);
        assert!(host.member_highlighted(42));
        for name in ["ready-check", "turn-order"] {
            assert_eq!(host.settings_status(name), [name]);
            let idx = host.names.iter().position(|n| n == name).unwrap();
            host.shared.forget(idx);
            assert!(host.settings_status(name).is_empty());
            assert_eq!(host.member_highlighted(42), name == "ready-check");
        }
    }

    #[test]
    fn member_sliders_replay_preferences_as_members_and_helpers_rejoin() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"ui\", \"sidecar\"]\n",
            r#"porthole.ui.add_member_slider({
                key = "gain", label = "Gain", min = 0, max = 200, default = 100, step = 5,
                sidecar_control = "gain",
            })"#,
        );
        assert_eq!(host.fault_message("t"), None);
        assert!(host.member_sliders().is_empty());
        host.shared.sidecars.borrow_mut().insert(0, SidecarLink {
            file: PathBuf::new(),
            port: 0,
            sink: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
            applied_member_values: RefCell::new(HashMap::new()),
        });
        let you = (1, "You".into(), true);
        let other = (2, "Other".into(), false);
        host.set_roster(vec![you.clone(), other.clone()], 1);
        let mut config = crate::config::Config::default();
        config.set_addon_member_value("t", "gain", 1, Some(10));
        config.set_addon_member_value("t", "gain", 2, Some(30));
        let connect = || {
            let (send, receive) = mpsc::sync_channel(2);
            let links = host.shared.sidecars.borrow();
            *links[&0].sink.lock().unwrap() = Some(send);
            host.shared.status_tx.send(HelperEvent::SidecarState { addon: 0, connected: true }).unwrap();
            drop(links);
            host.pump();
            assert!(matches!(receive.try_recv(), Ok(Frame::Members { .. })));
            receive
        };
        let assert_gain = |receive: &Receiver<Frame>, expected: &str| {
            assert!(matches!(receive.try_recv(), Ok(Frame::Control { text }) if text == expected));
        };
        let first = connect();
        assert_eq!(host.member_sliders().len(), 1);
        host.sync_member_sliders(&config);
        assert_gain(&first, "gain 2 30");
        host.sync_member_sliders(&config);
        assert!(first.try_recv().is_err());
        host.set_roster(vec![you.clone()], 1);
        host.set_roster(vec![you, other], 1);
        host.sync_member_sliders(&config);
        // The helper queue is full until it consumes both roster updates.
        assert!(matches!(first.try_recv(), Ok(Frame::Members { .. })));
        assert!(matches!(first.try_recv(), Ok(Frame::Members { .. })));
        host.sync_member_sliders(&config);
        assert_gain(&first, "gain 2 30");

        let second = connect();
        host.sync_member_sliders(&config);
        assert_gain(&second, "gain 2 30");
        config.set_addon_member_value("t", "gain", 2, None);
        host.sync_member_sliders(&config);
        assert_gain(&second, "gain 2 100");
    }

    #[test]
    fn runaway_tick_stops_the_addon_not_the_app() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = []\n",
            "porthole.on_tick(function() while true do end end)",
        );
        assert_eq!(host.fault_message("t"), None);
        let started = Instant::now();
        host.tick();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(host.fault_message("t").unwrap().contains("time budget"));
        host.tick();
    }

    #[test]
    fn a_stalled_system_does_not_count_against_the_budget() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = []\n",
            "porthole.on_tick(function() stall() local n = 0 for i = 1, 256 do n += i end done = true end)",
        );
        let lua = &host.lua[0];
        let globals = lua.globals();
        globals.set("stall", lua.create_function(|_, ()| {
            std::thread::sleep(Duration::from_millis(300));
            Ok(())
        }).unwrap()).unwrap();
        host.tick();
        assert_eq!(host.fault_message("t"), None);
        assert!(lua.globals().get::<bool>("done").unwrap());
    }

    #[test]
    fn a_helper_that_runs_other_programs_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for helper in ["env", "sh", "python3", "pkexec"] {
            std::fs::write(dir.path().join("addon.toml"), format!("name = \"t\"\nhelpers = [\"{helper}\"]\n")).unwrap();
            assert!(read_manifest(dir.path()).is_err(), "{helper} must be refused");
        }
        std::fs::write(dir.path().join("addon.toml"), "name = \"t\"\nhelpers = [\"openvpn\"]\n").unwrap();
        assert!(read_manifest(dir.path()).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_helpers_last_line_arrives_before_its_exit() {
        for _ in 0..20 {
            let (host, _root) = host_with(
                "name = \"t\"\ncapabilities = [\"run_helper\"]\nhelpers = [\"cat\"]\n",
                "said = nil\nanswer = nil\nporthole.run_helper{ cmd = 'cat', args = {'/nonexistent-ready'}, elevate = false, on_output = function(line) said = line end, on_exit = function() answer = said or 'none' end }",
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            while host.lua[0].globals().get::<Option<String>>("answer").unwrap().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
                host.pump();
            }
            assert!(host.lua[0].globals().get::<String>("answer").unwrap().contains("nonexistent-ready"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_ended_with_the_session_says_so_to_its_addon() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"run_helper\"]\nhelpers = [\"sleep\"]\n",
            "why = nil\nporthole.run_helper{ cmd = 'sleep', args = {'30'}, elevate = false, on_exit = function(code, note) why = tostring(code) .. ' ' .. tostring(note) end }",
        );
        host.pump();
        assert!(host.lua[0].globals().get::<Option<String>>("why").unwrap().is_none(), "still running");
        host.on_session_end();
        assert_eq!(host.lua[0].globals().get::<String>("why").unwrap(), "nil ended");
    }

    #[test]
    fn a_bundled_addon_runs_only_when_enabled_txt_names_it() {
        let root = tempfile::tempdir().unwrap();
        let exe_root = root.path().join("exe");
        let dir = exe_root.join("bundled").join("t");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("addon.toml"), "name = \"t\"\ncapabilities = []\n").unwrap();
        std::fs::write(dir.join("main.luau"), "").unwrap();
        let (user, run) = (root.path().join("user-root"), root.path().join("run"));
        let off = AddonHost::load(&exe_root, &user, &run, &Default::default(), &Default::default(), &Default::default(), "english", None);
        assert!(off.catalog().iter().any(|a| a.name == "t" && a.tier == "bundled" && !a.enabled));
        let named = std::iter::once("t".to_string()).collect();
        let on = AddonHost::load(&exe_root, &user, &run, &Default::default(), &named, &Default::default(), "english", None);
        assert!(on.catalog().iter().any(|a| a.name == "t" && a.enabled));
    }

    #[cfg(not(feature = "steam-edition"))]
    #[test]
    fn loose_and_recovered_addons_keep_their_enable_setting() {
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("package/addons");
        let profile = root.path().join("profile/addons");
        let loose = package.join("custom");
        std::fs::create_dir_all(&loose).unwrap();
        std::fs::write(loose.join("addon.toml"), "name = 'custom'\ncapabilities = []").unwrap();
        std::fs::write(loose.join("main.luau"), "").unwrap();
        let run = root.path().join("run");
        let load = |enabled| AddonHost::load(&package, &profile, &run, &Default::default(),
            enabled, &Default::default(), "english", None);
        let off = Default::default();
        let enabled = std::collections::HashSet::from(["custom".to_string()]);
        assert!(!load(&off).catalog()[0].enabled);
        assert!(load(&enabled).catalog()[0].enabled);
        let recovered = profile.join("bundled/custom");
        std::fs::create_dir_all(recovered.parent().unwrap()).unwrap();
        std::fs::rename(loose, &recovered).unwrap();
        assert!(!load(&off).catalog()[0].enabled);
        assert_eq!(load(&enabled).catalog()[0].dir, recovered);
    }

    #[test]
    fn a_theme_pack_loads_without_a_script() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("user").join("night");
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(dir.join("addon.toml"), "name = \"night\"\ntype = \"theme\"\ntitle = \"Night\"\ncapabilities = [\"system\"]\n").unwrap();
        std::fs::write(dir.join("themes").join("dusk.toml"), "[colors]\nprimary = \"#123456\"\n").unwrap();
        std::fs::write(dir.join("themes").join("dawn.toml"), "").unwrap();
        let empty = root.path().join("user").join("bare");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(empty.join("addon.toml"), "name = \"bare\"\ntype = \"theme\"\n").unwrap();
        let run = root.path().join("run");
        let host = AddonHost::load(Path::new("/nonexistent"), root.path(), &run, &Default::default(), &Default::default(), &Default::default(), "english", None);
        assert!(host.lua.is_empty());
        let night = host.catalog().iter().find(|a| a.name == "night").unwrap();
        assert_eq!(night.themes, ["dawn", "dusk"]);
        assert!(night.enabled && night.error.is_none());
        assert!(night.powers.is_empty(), "a data pack has no powers to list");
        let bare = host.catalog().iter().find(|a| a.name == "bare").unwrap();
        assert!(bare.error.as_deref().unwrap().contains("themes/"));

        assert_eq!(host.theme_packs().len(), 1);
        let packs = scan_theme_packs(Path::new("/nonexistent"), root.path(), &Default::default(), &Default::default(), None);
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].0, "night");
        let off: std::collections::HashSet<String> = ["night".to_owned()].into();
        assert!(scan_theme_packs(Path::new("/nonexistent"), root.path(), &off, &Default::default(), None).is_empty());
    }

    #[test]
    fn allocation_hits_the_memory_limit() {
        let (host, _root) = host_with(
            "name = \"t\"\n",
            "porthole.on_tick(function() local t = {} while true do t[#t + 1] = string.rep('x', 1 << 20) end end)",
        );
        host.tick();
        assert!(host.fault_message("t").is_some());
    }

    #[test]
    fn tabs_render_trees_and_route_actions() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"ui\"]\n",
            "seen = {}\n\
             tab = porthole.ui.add_tab({ panel = \"sharing\", title = \"LAN\" })\n\
             porthole.ui.render(tab, {\n\
               { \"status\", \"ok\", \"up\" },\n\
               { \"row\", { \"text\", \"Cake\" }, { \"chip\", \"10.99.0.7\" } },\n\
               { \"toggle\", id = \"boost\", label = \"Boost\", on = false, on_change = function(v) seen[#seen + 1] = v end },\n\
               { \"button\", id = \"copy\", label = \"Copy\", on_press = function() seen[#seen + 1] = \"copy\" end },\n\
               { \"link\", \"docs\", \"https://example.org/x\" },\n\
             })\n\
             assert(not pcall(porthole.ui.add_tab, { panel = \"members\", title = \"x\" }))\n\
             assert(not pcall(porthole.ui.render, tab, { { \"link\", \"x\", \"javascript:alert(1)\" } }))\n\
             assert(not pcall(porthole.ui.render, tab, { { \"toggle\", id = \"bad id\", label = \"x\" } }))\n\
             local big = {}\n\
             for i = 1, 201 do big[i] = { \"chip\", \"x\" } end\n\
             assert(not pcall(porthole.ui.render, tab, big))",
        );
        assert_eq!(host.fault_message("t"), None);
        let tabs = host.tabs("sharing");
        assert_eq!(tabs.len(), 1);
        assert_eq!((tabs[0].id.as_str(), tabs[0].title.as_str()), ("t/LAN", "LAN"));
        let Node::Column(nodes) = &tabs[0].tree else { panic!("a list renders as a column") };
        assert_eq!(nodes.len(), 5);
        assert_eq!(nodes[0], Node::Status { level: "ok".into(), text: "up".into() });
        assert!(matches!(&nodes[1], Node::Row(cells) if cells.len() == 2));
        assert!(matches!(&nodes[4], Node::Link { url, .. } if url == "https://example.org/x"));

        host.ui_action(0, 0, "boost", Some(true));
        host.ui_action(0, 0, "copy", None);
        host.ui_action(0, 0, "nobody", None);
        let seen: Vec<mlua::Value> = host.lua[0].globals().get("seen").unwrap();
        assert_eq!(seen.len(), 2);
        assert!(matches!(seen[0], mlua::Value::Boolean(true)));
        let tabs = host.tabs("sharing");
        let Node::Column(nodes) = &tabs[0].tree else { panic!() };
        assert!(matches!(&nodes[2], Node::Toggle { on: true, .. }), "flipped without a re-render");

        host.lua[0].load("porthole.ui.render(tab, nil)").exec().unwrap();
        assert!(host.tabs("sharing").is_empty());
        assert!(host.tabs("ports").is_empty());
    }

    #[test]
    fn settings_are_typed_and_labelled() {
        let (host, _root) = host_with(
            "name = \"t\"\n[settings]\nplain = \"x\"\nflag = true\n\n[settings.mtu]\ndefault = \"1280\"\nkind = \"number\"\nmin = 576\nmax = 1500\norder = 2\n\n[settings.mode]\ndefault = \"auto\"\nkind = \"choice\"\nchoices = [\"auto\", \"l3\"]\norder = 1\n\n[settings.secret]\ndefault = \"off\"\nkind = \"toggle\"\nhidden = true\n",
            "assert(porthole.config.get(\"mtu\") == \"1280\" and porthole.config.get(\"flag\") == \"on\" and porthole.config.get(\"mode\") == \"auto\")",
        );
        assert_eq!(host.fault_message("t"), None);
        let specs = &host.catalog()[0].settings;
        let keys: Vec<&str> = specs.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["flag", "plain", "secret", "mode", "mtu"]);
        let mtu = specs.iter().find(|s| s.key == "mtu").unwrap();
        assert_eq!((mtu.kind, mtu.min, mtu.max, mtu.label.as_str()), (SettingKind::Number, 576.0, 1500.0, "mtu"));
        let mode = specs.iter().find(|s| s.key == "mode").unwrap();
        assert_eq!(mode.kind, SettingKind::Choice);
        assert_eq!(mode.choices, vec![("auto".to_owned(), "auto".to_owned()), ("l3".to_owned(), "l3".to_owned())]);
        assert!(specs.iter().find(|s| s.key == "secret").unwrap().hidden);
        assert_eq!(specs.iter().find(|s| s.key == "flag").unwrap().kind, SettingKind::Toggle);
        assert_eq!(specs.iter().find(|s| s.key == "plain").unwrap().kind, SettingKind::Text);
    }

    #[test]
    fn newer_api_version_is_refused_with_a_reason() {
        let (host, _root) = host_with("name = \"t\"\napi_version = 99\n", "");
        assert!(host.fault_message("t").unwrap().contains("API 99"));
        assert!(host.catalog()[0].error.is_some());
    }

    #[test]
    fn undeclared_helper_is_refused() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"run_helper\"]\nhelpers = [\"true\"]\n",
            "local ok, err = pcall(porthole.run_helper, { cmd = \"sh\" })\nassert(not ok and string.find(tostring(err), \"helpers\"), tostring(err))\nlocal ok2, err2 = pcall(porthole.run_helper, { cmd = \"/usr/bin/true\", elevate = true })\nassert(not ok2 and string.find(tostring(err2), \"elevates\"), tostring(err2))",
        );
        assert_eq!(host.fault_message("t"), None);
    }

    #[test]
    fn port_control_needs_a_manifest_entry() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"system\"]\nports = [\"share\"]\n",
            "assert(porthole.share_port ~= nil)\nassert(porthole.approve_port == nil)",
        );
        assert_eq!(host.fault_message("t"), None);
    }

    #[test]
    fn identity_reads_work_without_system_and_role_change_fires() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"identity\"]\n",
            "assert(porthole.os() ~= nil and #porthole.random_token() == 32)\nassert(porthole.forwards == nil)\nseen = {}\nporthole.on_role_change(function(r) table.insert(seen, r) end)",
        );
        host.set_context("host", "1", Vec::new(), "");
        host.set_context("host", "1", Vec::new(), "");
        host.set_context("idle", "1", Vec::new(), "");
        assert_eq!(host.fault_message("t"), None);
        let seen: Vec<String> = host.lua[0].globals().get("seen").unwrap();
        assert_eq!(seen, ["host", "idle"]);
    }

    #[test]
    fn a_setting_for_another_system_is_not_shown() {
        let other = if std::env::consts::OS == "windows" { "linux" } else { "windows" };
        let toml = format!(
            "name = \"t\"\n[settings.mine]\ndefault = \"on\"\nkind = \"toggle\"\nplatforms = [\"{}\"]\n[settings.theirs]\ndefault = \"on\"\nkind = \"toggle\"\nplatforms = [\"{other}\"]\n",
            std::env::consts::OS
        );
        let (host, _root) = host_with(&toml, "");
        let catalog = host.catalog();
        let entry = catalog.iter().find(|a| a.name == "t").unwrap();
        let hidden = |key: &str| entry.settings.iter().find(|s| s.key == key).unwrap().hidden;
        assert!(!hidden("mine"));
        assert!(hidden("theirs"));
    }

    #[test]
    fn a_retried_join_runs_the_role_hooks_again() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"identity\"]\n",
            "seen = {}\nporthole.on_role_change(function(r) table.insert(seen, r) end)",
        );
        host.new_session();
        host.set_context("peer", "1", Vec::new(), "");
        // The password prompt ended that attempt before any tick saw idle.
        host.new_session();
        host.set_context("peer", "1", Vec::new(), "");
        host.set_context("peer", "1", Vec::new(), "");
        host.new_session();
        host.set_context("idle", "1", Vec::new(), "");
        let seen: Vec<String> = host.lua[0].globals().get("seen").unwrap();
        assert_eq!(seen, ["peer", "peer", "idle"]);
    }

    #[test]
    fn roster_and_net_reach_lua() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"roster\", \"net\", \"ui\"]\n",
            "changes = 0\nlast_from = nil\nlast_data = nil\n\
             porthole.on_roster_change(function(r) changes += 1 end)\n\
             porthole.net.on_message(function(from, data) last_from = from; last_data = data end)\n\
             assert(#porthole.roster() == 0)",
        );
        host.set_roster(vec![(7, "Host".into(), true), (9, "Me".into(), false)], 9);
        host.set_roster(vec![(7, "Host".into(), true), (9, "Me".into(), false)], 9);
        let changes: u32 = host.lua[0].globals().get("changes").unwrap();
        assert_eq!(changes, 1);
        let roster: Table = host.lua[0].load("return porthole.roster()").eval().unwrap();
        let me: Table = roster.get(2).unwrap();
        assert_eq!(me.get::<String>("steam_id").unwrap(), "9");
        assert!(me.get::<bool>("is_you").unwrap());
        assert!(!me.get::<bool>("is_host").unwrap());

        host.deliver_message("t", 7, b"\x00\x01hi");
        assert_eq!(host.lua[0].globals().get::<String>("last_from").unwrap(), "7");
        let data: mlua::String = host.lua[0].globals().get("last_data").unwrap();
        assert_eq!(&*data.as_bytes(), b"\x00\x01hi");

        host.lua[0]
            .load("porthole.net.send('ping'); porthole.net.send_to('7', 'pong'); porthole.ui.set_member_field{member='7', label='LAN IP', value='10.99.0.1'}")
            .exec()
            .unwrap();
        let actions = host.drain_actions();
        assert!(matches!(&actions[0], Action::SendAddonMsg { addon, to: 0, data } if addon == "t" && data == b"ping"));
        assert!(matches!(&actions[1], Action::SendAddonMsg { to: 7, data, .. } if data == b"pong"));
        assert_eq!(host.member_fields(7).iter().map(|f| (f.label.as_str(), f.value.as_str())).collect::<Vec<_>>(), [("LAN IP", "10.99.0.1")]);
        let too_big = format!("porthole.net.send(string.rep('x', {}))", porthole_core::protocol::MAX_ADDON_MSG + 1);
        assert!(host.lua[0].load(too_big).exec().is_err());
    }

    #[test]
    fn elevation_waits_for_the_prompt() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"run_helper\"]\nhelpers = [\"true\"]\nelevates = true\n",
            "exit_note = nil\nh = porthole.run_helper{ cmd = 'true', args = {'a b'}, elevate = true, on_exit = function(code, note) exit_note = note end }",
        );
        assert_eq!(host.fault_message("t"), None);
        let actions = host.drain_actions();
        let Action::Prompt(p) = &actions[0] else { panic!("expected a prompt") };
        let PromptKind::Elevate { command, .. } = &p.kind else { panic!("expected an elevation prompt") };
        if cfg!(windows) {
            assert_eq!(command, r#"true "a b""#);
        } else {
            assert!(command.starts_with("sudo "), "{command}");
            assert!(command.ends_with(" 'a b'"), "{command}");
        }
        // Nothing ran yet; declining reports back to the addon as a note, not an exit code.
        assert!(host.shared.helpers.borrow().children.is_empty());
        host.answer_prompt(p.id, PromptAnswer::No);
        host.pump();
        assert_eq!(host.lua[0].globals().get::<String>("exit_note").unwrap(), "denied");
    }

    #[test]
    fn confirm_round_trips_through_the_app() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"ui\"]\n",
            "answer = nil\nid = porthole.ui.confirm{ title = 'Download?', message = '12 MB', on_result = function(ok) answer = ok end }",
        );
        let actions = host.drain_actions();
        let Action::Prompt(p) = &actions[0] else { panic!("expected a prompt") };
        assert!(matches!(&p.kind, PromptKind::Confirm { title, .. } if title == "Download?"));
        host.answer_prompt(p.id, PromptAnswer::Yes);
        assert!(host.lua[0].globals().get::<bool>("answer").unwrap());
    }

    #[test]
    fn settings_layer_overrides_live() {
        let mut overrides = BTreeMap::new();
        overrides.insert("t".to_owned(), BTreeMap::from([("path".to_owned(), "/opt/x".to_owned()), ("junk".to_owned(), "1".to_owned())]));
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("user").join("t");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("addon.toml"), "name = \"t\"\n[settings]\npath = \"x\"\nsubnet = \"10.99.0\"\n").unwrap();
        std::fs::write(dir.join("main.luau"), "").unwrap();
        let host = AddonHost::load(Path::new("/nonexistent"), root.path(), root.path(), &Default::default(), &Default::default(), &overrides, "english", None);
        assert_eq!(host.setting("t", "path").as_deref(), Some("/opt/x"));
        assert_eq!(host.setting("t", "junk"), None);
        host.set_setting("t", "subnet", "10.77.0");
        let v: String = host.lua[0].load("return porthole.config.get('subnet')").eval().unwrap();
        assert_eq!(v, "10.77.0");
        let keys: Vec<&str> = host.catalog()[0].settings.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["path", "subnet"]);
    }

    fn virtual_lan_host(root: &Path, extra: &[(&str, &str)]) -> AddonHost {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../addons/bundled/virtual-lan");
        let dir = root.join("user/virtual-lan");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join("lang")).unwrap();
        for f in ["addon.toml", "main.luau", "lang/english.toml"] {
            std::fs::copy(src.join(f), dir.join(f)).unwrap();
        }
        let native = dir.join("bin").join(native_platform());
        std::fs::create_dir_all(&native).unwrap();
        std::fs::write(native.join(native_file_name("porthole_lan")), "").unwrap();
        let mut mine = BTreeMap::new();
        for (k, v) in extra {
            mine.insert((*k).to_owned(), (*v).to_owned());
        }
        let overrides = BTreeMap::from([("virtual-lan".to_owned(), mine)]);
        AddonHost::load(Path::new("/nonexistent"), root, &root.join("run"), &Default::default(), &Default::default(), &overrides, "english", None)
    }

    #[test]
    fn an_addon_past_its_memory_is_stopped_and_lets_go_of_it() {
        let (mut host, _root) = host_with(
            "name = \"t\"\ncapabilities = []\nmemory_mb = 2\n",
            "held = {}\nporthole.on_tick(function() for i = 1, 32 do held[i] = string.rep(string.char(i), 128 * 1024) end end)",
        );
        assert_eq!(host.memory_use()[0].2, 2 << 20);
        host.tick();
        assert!(host.fault_message("t").unwrap().contains("memory"), "{:?}", host.fault_message("t"));
        host.retire_faulted();
        assert!(host.shared.tick_fns.borrow().is_empty(), "its hooks are gone");
        assert!(host.memory_use()[0].1 < 1 << 20, "an empty VM in its place: {}", host.memory_use()[0].1);
        host.tick();
    }

    #[test]
    fn an_addon_naming_no_memory_gets_the_small_default() {
        let (host, _root) = host_with("name = \"t\"\ncapabilities = []\n", "");
        assert_eq!(host.memory_use()[0].2, (DEFAULT_MEMORY_MB as usize) << 20);
    }

    #[test]
    fn the_virtual_lan_stays_well_inside_its_memory() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[]);
        let members: Vec<(u64, String, bool)> = (0..64).map(|i| (76561198000000000 + i, format!("member {i}"), i == 0)).collect();
        for round in 0..200 {
            host.set_roster(members[..(round % 64) + 1].to_vec(), members[0].0);
            host.tick();
        }
        let (name, used, limit) = host.memory_use().into_iter().find(|(n, ..)| n == "virtual-lan").unwrap();
        eprintln!("{name}: {used} of {limit} bytes");
        assert!(used * 4 < limit, "{name} uses {used} of {limit}");
    }

    #[test]
    fn a_script_that_fails_to_load_leaves_no_hooks_behind() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"roster\"]\n",
            "porthole.on_roster_change(function() end)\nerror('boom')",
        );
        assert!(host.catalog()[0].error.is_some(), "the load failed");
        assert!(host.shared.roster_fns.borrow().is_empty());
        host.set_roster(vec![(1, "A".into(), true)], 1);
    }

    #[test]
    fn a_script_that_fails_after_asking_leaves_no_card_to_call_back() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"ui\"]\n",
            "porthole.ui.confirm{ title = 'Download?', message = '12 MB', on_result = function() end }\nerror('boom')",
        );
        assert!(host.catalog()[0].error.is_some(), "the load failed");
        assert!(host.shared.prompts.borrow().is_empty(), "the card went with the script");
        assert!(host.drain_actions().iter().any(|a| matches!(a, Action::DismissPrompt(_))));
    }

    #[test]
    fn an_elevation_card_carries_the_addons_tip_and_other_way() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"run_helper\"]\nhelpers = [\"tool\"]\nelevates = true\n",
            "note = nil\nporthole.run_helper{ cmd = 'tool', elevate = true, tip = 'a tip', alternative = 'Other way', on_exit = function(_, n) note = n end }",
        );
        let prompt = host.drain_actions().into_iter().find_map(|a| if let Action::Prompt(p) = a { Some(p) } else { None }).expect("a card");
        let PromptKind::Elevate { tip, alternative, .. } = &prompt.kind else { panic!("an elevation card") };
        assert_eq!((tip.as_deref(), alternative.as_deref()), (Some("a tip"), Some("Other way")));
        host.answer_prompt(prompt.id, PromptAnswer::Alternative);
        host.pump();
        assert!(host.shared.helpers.borrow().children.is_empty(), "nothing ran");
        assert_eq!(host.lua[0].globals().get::<String>("note").unwrap(), "alternative");
    }

    #[test]
    fn an_addon_saves_only_its_own_declared_settings() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[]);
        host.lua[0].load("porthole.config.set('auto_join', 'on')").exec().unwrap();
        assert!(host.drain_actions().iter().any(|a| matches!(a, Action::SettingSaved { addon, key, value } if addon == "virtual-lan" && key == "auto_join" && value == "on")));
        assert!(host.lua[0].load("porthole.config.set('lan_service', 'on')").exec().is_err(), "not the app's settings");
    }

    fn elevation_command(actions: &[Action]) -> Option<String> {
        actions.iter().find_map(|a| match a {
            Action::Prompt(Prompt { kind: PromptKind::Elevate { command, .. }, .. }) => Some(command.clone()),
            _ => None,
        })
    }

    #[test]
    fn virtual_lan_lobby_switch_defaults_on_and_has_a_help_page() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[]);
        host.set_context("host", "76561198000000001", Vec::new(), "");
        host.tick();
        assert!(host.lobby_settings()[0].on);
        let entry = &host.catalog()[0];
        assert_eq!(entry.help_tab, "Virtual LAN");
        assert!(entry.help.len() >= 5 && entry.help.iter().all(|(t, b)| !t.is_empty() && !b.is_empty()));
    }

    fn connect_lan_sidecar(host: &AddonHost, member: u64) -> std::net::TcpStream {
        let file = host.shared.sidecars.borrow()[&0].file.clone();
        let rv = porthole_sidecar::Rendezvous::read(&file).unwrap();
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Hello { token: rv.token }.write(&mut stream).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while host.member_fields(member).is_empty() && Instant::now() < deadline {
            host.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        stream
    }

    #[test]
    fn virtual_lan_host_assigns_addresses_and_asks_before_running() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[("mtu", "1400"), ("lan", "off"), ("admin", "ask")]);
        assert_eq!(host.fault_message("virtual-lan"), None, "{:?}", host.catalog()[0].error);
        assert!(host.catalog()[0].powers.iter().any(|(k, a)| k == "addon_power_native_admin" && a == "porthole_lan"));

        let (h, a, b) = (76561198000000001u64, 76561198000000002u64, 76561198000000255u64);
        host.set_context("host", &h.to_string(), Vec::new(), "");
        host.set_roster(vec![(h, "Me".into(), true), (a, "A".into(), false), (b, "B".into(), false)], h);
        host.tick();
        let switches = host.lobby_settings();
        assert_eq!(switches.len(), 1);
        assert_eq!((switches[0].label.as_str(), switches[0].on), ("Virtual LAN", false));
        assert!(host.panel_toggles("ports").is_empty() && host.tabs("sharing").is_empty());
        let persisted = host.set_lobby_setting(switches[0].addon, switches[0].id, true);
        assert_eq!(persisted, Some(("virtual-lan".to_owned(), "lan".to_owned(), "on".to_owned())));
        assert!(host.lobby_settings()[0].on);
        assert_eq!(host.fault_message("virtual-lan"), None);

        let actions = host.drain_actions();
        assert!(actions.iter().any(|a| matches!(a, Action::SendAddonMsg { data, to: 0, .. } if data == b"lan on")));
        let command = elevation_command(&actions).expect("an elevation card");
        assert!(command.contains("--native") && command.contains(&native_file_name("porthole_lan")), "{command}");
        assert!(command.contains("--sidecar") && command.contains("--mtu 1400"), "{command}");
        assert!(command.contains("--addr 10.99.") && command.contains("--discovery"), "{command}");
        assert!(command.contains("--firewall protect") && command.contains("--block ") && command.contains("445"), "{command}");
        let card = actions.iter().find_map(|a| if let Action::Prompt(p) = a { Some(p.id) } else { None }).unwrap();
        assert!(!host.shared.helpers.borrow().children.contains_key(&card), "nothing runs as administrator before the answer");
        assert!(actions.iter().any(|a| matches!(a, Action::SidecarSink { sink: Some(_), .. })));
        // Every member got an address; two ids with the same preferred octet do not collide.
        let table = actions
            .iter()
            .find_map(|a| match a {
                Action::SendAddonMsg { data, to: 0, .. } if data.starts_with(b"addr ") => Some(String::from_utf8(data.clone()).unwrap()),
                _ => None,
            })
            .expect("the host publishes its table");
        let (net, entries) = table[5..].split_once(' ').expect("the subnet, then the addresses");
        let net = net.strip_prefix("net=").expect("the host names its subnet");
        assert!(net.starts_with("10.99.") && command.contains(&format!("--addr {net}.")), "{table} / {command}");
        let mut octets: Vec<u32> = entries.split(',').map(|e| e.split(':').nth(1).unwrap().parse().unwrap()).collect();
        octets.sort();
        octets.dedup();
        assert_eq!(octets.len(), 3, "{table}");
        // No address on any row until this machine's adapter is up: a start that fails must not
        // look like a working LAN.
        assert!(host.member_fields(a).is_empty() && host.member_fields(h).is_empty());
        let _sidecar = connect_lan_sidecar(&host, h);
        assert_eq!(host.member_fields(a).len(), 1);
        assert!(host.member_fields(h)[0].value.starts_with(&format!("{net}.")) && host.member_fields(h)[0].icon == "network");
        assert!(!host.drain_actions().iter().any(|a| matches!(a, Action::Notify { message, .. } if message.contains("10.99."))), "no notice with the address");

        // Declining the rights leaves the machine untouched; the lobby's switch stays on, since
        // the LAN is the lobby's, and the members can still be on it.
        let id = actions.iter().find_map(|a| if let Action::Prompt(p) = a { Some(p.id) } else { None }).unwrap();
        host.answer_prompt(id, PromptAnswer::No);
        host.pump();
        assert_eq!(host.fault_message("virtual-lan"), None);
        assert!(!host.shared.helpers.borrow().children.contains_key(&id), "declined: nothing ran");
        assert!(host.lobby_settings()[0].on);
        host.set_lobby_setting(0, 0, false);
        let actions = host.drain_actions();
        assert!(actions.iter().any(|a| matches!(a, Action::SendAddonMsg { data, to: 0, .. } if data == b"lan off")));
        assert!(host.member_fields(a).is_empty());
    }

    #[test]
    fn virtual_lan_defaults_to_the_service_and_joining_on_its_own() {
        let manifest: toml::Table = toml::from_str(
            &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../addons/bundled/virtual-lan/addon.toml")).unwrap(),
        )
        .unwrap();
        let default = |key: &str| manifest["settings"][key]["default"].as_str().unwrap().to_owned();
        assert_eq!(default("admin"), "service");
        assert_eq!(default("auto_join"), "on");
    }

    #[test]
    fn virtual_lan_host_starts_its_own_lan_once_the_roster_names_it() {
        // Hosting with the LAN switch on: the role arrives before the roster, so the host has no
        // address yet; when the roster comes, it must still go on its own LAN.
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[("admin", "ask")]);
        let (h, a) = (76561198000000001u64, 76561198000000002u64);
        host.set_context("host", &h.to_string(), Vec::new(), "");
        host.tick();
        assert!(elevation_command(&host.drain_actions()).is_none(), "no address, nothing to start yet");
        host.set_roster(vec![(h, "Me".into(), true), (a, "A".into(), false)], h);
        host.tick();
        let command = elevation_command(&host.drain_actions()).expect("the host goes on its own LAN");
        assert!(command.contains("--addr 10.99."), "{command}");
    }

    #[test]
    fn virtual_lan_settings_changed_in_a_lobby_restart_the_lan_once_asked() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[("admin", "ask"), ("mtu", "1400")]);
        assert!(host.applies_lobby_settings("virtual-lan"));
        let (h, a) = (76561198000000001u64, 76561198000000002u64);
        host.set_context("host", &h.to_string(), Vec::new(), "");
        host.set_roster(vec![(h, "Me".into(), true), (a, "A".into(), false)], h);
        host.tick();
        assert!(elevation_command(&host.drain_actions()).is_some_and(|c| c.contains("--mtu 1400")));

        // The firewall applies live: nothing to restart for.
        host.set_setting("virtual-lan", "firewall_allow_only", "on");
        host.settings_closed("virtual-lan", vec!["firewall_allow_only".to_owned()], false);
        assert!(!host.drain_actions().iter().any(|a| matches!(a, Action::Prompt(p) if matches!(p.kind, PromptKind::Confirm { .. }))));

        host.set_setting("virtual-lan", "mtu", "1200");
        host.settings_closed("virtual-lan", vec!["mtu".to_owned()], false);
        let actions = host.drain_actions();
        let ask = actions
            .iter()
            .find_map(|a| match a {
                Action::Prompt(p) => match &p.kind {
                    PromptKind::Confirm { title, cancel, .. } => Some((p.id, title.clone(), cancel.clone())),
                    _ => None,
                },
                _ => None,
            })
            .expect("one card offers the restart");
        assert_eq!((ask.1.as_str(), ask.2.as_deref()), ("Restart the virtual LAN?", Some("Later")));
        host.answer_prompt(ask.0, PromptAnswer::Yes);
        host.pump();
        // The old start was still waiting on its card: it goes, and the new one follows.
        let mut command = None;
        for _ in 0..30 {
            host.tick();
            command = command.or_else(|| elevation_command(&host.drain_actions()));
        }
        assert!(command.as_deref().is_some_and(|c| c.contains("--mtu 1200")), "{command:?}");
    }

    #[test]
    fn virtual_lan_offers_its_restart_in_the_settings_card_and_does_it_without_asking() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[("admin", "ask"), ("mtu", "1400")]);
        let (h, a) = (76561198000000001u64, 76561198000000002u64);
        assert!(host.settings_apply("virtual-lan").is_none(), "nothing to restart outside the LAN");
        host.set_context("host", &h.to_string(), Vec::new(), "");
        host.set_roster(vec![(h, "Me".into(), true), (a, "A".into(), false)], h);
        host.tick();
        host.drain_actions();
        let bar = host.settings_apply("virtual-lan").expect("on the LAN the card can restart it");
        assert_eq!(bar.label, "Restart now");
        assert!(bar.warning.contains("take effect when the virtual LAN restarts"));
        assert!(bar.keys.iter().any(|k| k == "mtu") && !bar.keys.iter().any(|k| k == "firewall"), "{:?}", bar.keys);

        host.set_setting("virtual-lan", "mtu", "1200");
        host.settings_closed("virtual-lan", vec!["mtu".to_owned()], true);
        let mut command = None;
        let mut asked = false;
        for _ in 0..30 {
            host.tick();
            let actions = host.drain_actions();
            asked |= actions.iter().any(|a| matches!(a, Action::Prompt(p) if matches!(p.kind, PromptKind::Confirm { .. })));
            command = command.or_else(|| elevation_command(&actions));
        }
        assert!(!asked, "the button was the answer");
        assert!(command.as_deref().is_some_and(|c| c.contains("--mtu 1200")), "{command:?}");
    }

    #[test]
    fn virtual_lan_settings_changed_outside_its_lan_ask_nothing() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[("admin", "ask"), ("auto_join", "off")]);
        let (h, a) = (76561198000000001u64, 76561198000000002u64);
        host.set_context("host", &h.to_string(), Vec::new(), "");
        host.set_roster(vec![(h, "Me".into(), true), (a, "A".into(), false)], h);
        host.tick();
        host.drain_actions();
        host.set_setting("virtual-lan", "mtu", "1200");
        host.settings_closed("virtual-lan", vec!["mtu".to_owned()], false);
        assert!(!host.drain_actions().iter().any(|a| matches!(a, Action::Prompt(_))), "not on the LAN: the next join uses it");
    }

    #[test]
    fn virtual_lan_host_has_the_members_tab_and_joins_by_hand_without_auto_join() {
        let root = tempfile::tempdir().unwrap();
        let host = virtual_lan_host(root.path(), &[("admin", "ask"), ("auto_join", "off")]);
        let (h, a) = (76561198000000001u64, 76561198000000002u64);
        host.set_context("host", &h.to_string(), Vec::new(), "");
        host.set_roster(vec![(h, "Me".into(), true), (a, "A".into(), false)], h);
        host.tick();
        assert!(elevation_command(&host.drain_actions()).is_none(), "auto-join off: the host's PC waits for its own Join");
        fn find(node: &Node, want: &str) -> bool {
            match node {
                Node::Button { id, .. } | Node::Toggle { id, .. } => id == want,
                Node::Column(nodes) | Node::Row(nodes) => nodes.iter().any(|n| find(n, want)),
                _ => false,
            }
        }
        let tab = host.tabs("sharing").into_iter().next().expect("the host has the Virtual LAN tab");
        assert!(find(&tab.tree, "join") && find(&tab.tree, "auto_join"), "same controls as a member");
    }

    #[test]
    fn virtual_lan_member_ignores_lan_switches_from_other_members() {
        let root = tempfile::tempdir().unwrap();
        let member = virtual_lan_host(root.path(), &[("admin", "ask")]);
        let (h, m, other) = (76561198000000001u64, 76561198000000002u64, 76561198000000003u64);
        member.set_context("peer", &m.to_string(), Vec::new(), "");
        member.set_roster(vec![(h, "Host".into(), true), (m, "Me".into(), false), (other, "Other".into(), false)], m);
        member.tick();
        member.deliver_message("virtual-lan", other, b"lan on");
        member.deliver_message("virtual-lan", other, format!("addr net=10.99.42 {h}:7,{m}:77").as_bytes());
        assert!(elevation_command(&member.drain_actions()).is_none(), "a member cannot start our LAN");
    }

    #[test]
    fn virtual_lan_member_uses_the_hosts_subnet_and_shares_a_pc_already_on_it() {
        let root = tempfile::tempdir().unwrap();
        let member = virtual_lan_host(root.path(), &[("admin", "ask")]);
        let (h, m) = (76561198000000001u64, 76561198000000002u64);
        member.set_context("peer", &m.to_string(), Vec::new(), "");
        member.set_roster(vec![(h, "Host".into(), true), (m, "Me".into(), false)], m);
        member.tick();
        member.deliver_message("virtual-lan", h, b"lan on");
        member.deliver_message("virtual-lan", h, format!("addr net=10.99.42 {h}:7,{m}:77").as_bytes());
        let actions = member.drain_actions();
        let command = elevation_command(&actions).expect("auto-join starts the LAN once the address is known");
        assert!(command.contains("--addr 10.99.42.77/24"), "{command}");

        // Another Porthole's adapter here already has this lobby's LAN.
        let id = actions.iter().find_map(|a| if let Action::Prompt(p) = a { Some(p.id) } else { None }).unwrap();
        let tx = member.shared.status_tx.clone();
        tx.send(HelperEvent::Line { id, text: "porthole-lan: already on this LAN through porthole0 (10.99.42.9)".into() }).unwrap();
        tx.send(HelperEvent::Exited { id, code: Some(6), note: None }).unwrap();
        member.pump();
        let notices: Vec<String> = member
            .drain_actions()
            .into_iter()
            .filter_map(|a| if let Action::Notify { message, level, .. } = a { Some(format!("{level}: {message}")) } else { None })
            .collect();
        assert!(!notices.iter().any(|n| n.contains("another Porthole on this PC")), "sharing shows in the tab, not as a notice: {notices:?}");
        assert!(!notices.iter().any(|n| n.starts_with("error")), "sharing is not a failure: {notices:?}");
        member.tick();
        assert!(elevation_command(&member.drain_actions()).is_none(), "no second try while shared");
    }

    #[test]
    fn virtual_lan_member_follows_a_flipping_host_once_per_hold() {
        let notices = |actions: Vec<Action>| actions.into_iter().filter(|a| matches!(a, Action::Notify { .. })).count();
        let (h, m) = (76561198000000001u64, 76561198000000002u64);
        let flip = |member: &AddonHost, times: usize| {
            for _ in 0..times {
                member.deliver_message("virtual-lan", h, b"lan off");
                member.deliver_message("virtual-lan", h, b"lan on");
                member.deliver_message("virtual-lan", h, format!("addr net=10.99.42 {h}:7,{m}:77").as_bytes());
            }
        };
        let ticks = |member: &AddonHost, n: usize| (0..n).for_each(|_| member.tick());

        let root = tempfile::tempdir().unwrap();
        let member = virtual_lan_host(root.path(), &[("admin", "ask")]);
        member.set_context("peer", &m.to_string(), Vec::new(), "");
        member.set_roster(vec![(h, "Host".into(), true), (m, "Me".into(), false)], m);
        member.tick();
        member.deliver_message("virtual-lan", h, b"lan on");
        member.deliver_message("virtual-lan", h, format!("addr net=10.99.42 {h}:7,{m}:77").as_bytes());
        assert!(elevation_command(&member.drain_actions()).is_some());
        flip(&member, 5);
        assert!(elevation_command(&member.drain_actions()).is_none(), "no prompt for each flip");
        ticks(&member, 10);
        assert!(elevation_command(&member.drain_actions()).is_some(), "the host's last word is followed once the hold is over");

        let root = tempfile::tempdir().unwrap();
        let member = virtual_lan_host(root.path(), &[("admin", "ask"), ("auto_join", "off")]);
        member.set_context("peer", &m.to_string(), Vec::new(), "");
        member.set_roster(vec![(h, "Host".into(), true), (m, "Me".into(), false)], m);
        member.tick();
        member.deliver_message("virtual-lan", h, b"lan on");
        assert_eq!(notices(member.drain_actions()), 1);
        flip(&member, 5);
        member.deliver_message("virtual-lan", h, b"lan off");
        assert_eq!(notices(member.drain_actions()), 0, "no notice for each flip");
        ticks(&member, 10);
        assert_eq!(notices(member.drain_actions()), 1, "one notice that the LAN went off");
    }

    #[test]
    fn virtual_lan_member_takes_only_a_private_subnet_and_a_host_octet_from_the_host() {
        let root = tempfile::tempdir().unwrap();
        let member = virtual_lan_host(root.path(), &[("admin", "ask")]);
        let (h, m) = (76561198000000001u64, 76561198000000002u64);
        member.set_context("peer", &m.to_string(), Vec::new(), "");
        member.set_roster(vec![(h, "Host".into(), true), (m, "Me".into(), false)], m);
        member.tick();
        member.deliver_message("virtual-lan", h, b"lan on");
        member.deliver_message("virtual-lan", h, format!("addr net=1.1.1 {h}:7,{m}:300").as_bytes());
        assert!(elevation_command(&member.drain_actions()).is_none(), "a public net and an octet past 254 start nothing");
        member.deliver_message("virtual-lan", h, format!("addr net=1.1.1 {h}:7,{m}:77").as_bytes());
        let command = elevation_command(&member.drain_actions()).expect("a usable octet starts the LAN");
        assert!(command.contains("--addr 10.99.0.77/24"), "the public net was left out: {command}");
    }

    #[test]
    fn virtual_lan_member_waits_for_its_address() {
        let root = tempfile::tempdir().unwrap();
        let member = virtual_lan_host(root.path(), &[("admin", "ask"), ("auto_join", "off")]);
        let (h, m) = (76561198000000001u64, 76561198000000002u64);
        member.set_context("peer", &m.to_string(), Vec::new(), "");
        member.set_roster(vec![(h, "Host".into(), true), (m, "Me".into(), false)], m);
        member.tick();
        // The join button lives in the Virtual LAN tab of the bottom panel, shown while the
        // host has the LAN on.
        let tab = |member: &AddonHost| member.tabs("sharing").into_iter().next();
        // The join button, wherever it sits in the tab (its controls share a row).
        fn join_label(node: &Node) -> Option<String> {
            match node {
                Node::Button { id, label, .. } if id == "join" => Some(label.clone()),
                Node::Column(nodes) | Node::Row(nodes) => nodes.iter().find_map(join_label),
                _ => None,
            }
        }
        let button = |member: &AddonHost| tab(member).and_then(|t| join_label(&t.tree));
        let actions = member.drain_actions();
        assert!(actions.iter().any(|a| matches!(a, Action::SendAddonMsg { data, to: 0, .. } if data == b"hi")));
        assert!(tab(&member).is_none(), "no tab before the host turns the LAN on");
        assert!(member.member_actions(m).is_empty(), "no button on the row any more");
        member.deliver_message("virtual-lan", h, b"lan on");
        assert_eq!(button(&member).as_deref(), Some("Join the virtual LAN"));
        assert!(member.drain_actions().iter().any(|a| matches!(a, Action::Notify { .. })));
        let press = |member: &AddonHost| member.ui_action(0, tab(member).unwrap().section, "join", None);

        // Join from the tab: first the warning about sharing a network, with the firewall's
        // state; declining changes nothing.
        press(&member);
        assert_eq!(member.fault_message("virtual-lan"), None);
        let warning = |actions: &[Action]| {
            actions.iter().find_map(|a| match a {
                Action::Prompt(Prompt { id, kind: PromptKind::Confirm { message, .. }, .. }) => Some((*id, message.clone())),
                _ => None,
            })
        };
        let (id, message) = warning(&member.drain_actions()).expect("the join warning");
        assert!(message.contains("Firewall: on") && message.contains("1 right now"), "{message}");
        member.answer_prompt(id, PromptAnswer::No);
        assert!(!member.drain_actions().iter().any(|a| matches!(a, Action::SendAddonMsg { data, to: 0, .. } if data == b"hi")));
        press(&member);
        let (id, _) = warning(&member.drain_actions()).expect("asked again until accepted");
        member.answer_prompt(id, PromptAnswer::Yes);
        let actions = member.drain_actions();
        assert!(actions.iter().any(|a| matches!(a, Action::SendAddonMsg { data, to: 0, .. } if data == b"hi")));
        assert!(elevation_command(&actions).is_none());
        // A host from before the subnet was announced: the old default.
        member.deliver_message("virtual-lan", h, format!("addr {h}:7,{m}:77").as_bytes());
        assert_eq!(member.fault_message("virtual-lan"), None);
        let actions = member.drain_actions();
        let command = elevation_command(&actions).expect("an elevation card once the address is known");
        assert!(command.contains("--addr 10.99.0.77/24"), "{command}");
        assert!(member.member_fields(m).is_empty(), "not before the adapter is up");
        let _sidecar = connect_lan_sidecar(&member, m);
        assert_eq!(member.member_fields(h)[0].value, "10.99.0.7");
        assert_eq!(member.member_fields(m)[0].value, "10.99.0.77");
        assert_eq!(button(&member).as_deref(), Some("Leave the virtual LAN"));

        member.deliver_message("virtual-lan", h, b"lan off");
        assert!(tab(&member).is_none());
        assert!(member.member_fields(m).is_empty());
    }

    #[test]
    fn sidecar_socket_round_trips() {
        use std::io::Write;
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"sidecar\"]\n",
            "state = nil\nporthole.sidecar.on_state(function(up) state = up end)\nfile = porthole.sidecar.file()",
        );
        let sent: Arc<Mutex<Vec<(String, u64, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = sent.clone();
        host.set_dgram_out(Arc::new(move |addon, to, data| seen.lock().unwrap().push((addon, to, data))));
        let file: String = host.lua[0].globals().get("file").unwrap();
        let rv = porthole_sidecar::Rendezvous::read(Path::new(&file)).unwrap();
        let sink = match host.drain_actions().pop() {
            Some(Action::SidecarSink { sink: Some(sink), .. }) => sink,
            _ => panic!("expected a sink registration"),
        };

        // A wrong token is dropped without a state change.
        let mut bad = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Hello { token: "nope".into() }.write(&mut bad).unwrap();
        bad.flush().unwrap();
        drop(bad);

        let mut helper = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Hello { token: rv.token.clone() }.write(&mut helper).unwrap();
        Frame::Dgram { member: 0, data: vec![1, 2, 3] }.write(&mut helper).unwrap();
        Frame::Log { line: "hello from helper".into() }.write(&mut helper).unwrap();
        helper.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while sent.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sent.lock().unwrap()[0], ("t".to_owned(), 0, vec![1, 2, 3]));
        host.pump();
        assert!(host.lua[0].globals().get::<bool>("state").unwrap());
        assert!(host.drain_actions().iter().any(|a| matches!(a, Action::Log { message, .. } if message == "hello from helper")));

        assert_eq!(Frame::read(&mut helper).unwrap(), Frame::Members { you: 0, ids: vec![] });
        // A late startup failure belongs to another attempt. The first helper still forwards.
        let mut failed = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Failed { token: rv.token.clone(), reason: "another start failed".into() }.write(&mut failed).unwrap();
        failed.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(std::io::Read::read(&mut failed, &mut [0]).unwrap(), 0);
        host.pump();
        assert!(host.lua[0].globals().get::<bool>("state").unwrap());
        host.set_roster(vec![(5, "A".into(), true), (6, "B".into(), false)], 6);
        assert_eq!(Frame::read(&mut helper).unwrap(), Frame::Members { you: 6, ids: vec![5, 6] });
        sink.lock().unwrap().as_ref().unwrap().try_send(Frame::Dgram { member: 5, data: b"frame".to_vec() }).unwrap();
        assert_eq!(Frame::read(&mut helper).unwrap(), Frame::Dgram { member: 5, data: b"frame".to_vec() });

        host.on_session_end();
        assert_eq!(Frame::read(&mut helper).unwrap(), Frame::Bye);
        assert!(sink.lock().unwrap().is_none());
    }

    #[test]
    fn setting_values_are_checked_against_their_rules() {
        let manifest: Manifest = toml::from_str(
            "name = \"t\"\n[settings.subnet]\ndefault = \"\"\nkind = \"text\"\nformat = \"subnet\"\n\
             [settings.mtu]\ndefault = \"1064\"\nkind = \"number\"\nmin = 576\nmax = 1500\n",
        )
        .unwrap();
        let specs = setting_specs(&manifest, &HashMap::new());
        let spec = |k: &str| specs.iter().find(|s| s.key == k).unwrap();
        assert!(spec("subnet").accepts("") && spec("subnet").accepts("10.99.0") && spec("subnet").accepts("192.168.50"));
        assert!(!spec("subnet").accepts("10.99.0.0"), "four numbers");
        assert!(!spec("subnet").accepts("8.8.8") && !spec("subnet").accepts("10.300.0"));
        assert!(spec("mtu").accepts("1064") && !spec("mtu").accepts("9000") && !spec("mtu").accepts("abc"));
    }

    #[test]
    fn a_tab_title_counts_letters_not_bytes() {
        // Fifteen letters, twenty-six bytes: the Russian Virtual LAN tab.
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"ui\"]\n",
            "ok = pcall(porthole.ui.add_tab, { panel = \"sharing\", title = \"Виртуальная LAN\" })",
        );
        assert!(host.lua[0].globals().get::<bool>("ok").unwrap());
    }

    #[test]
    fn a_member_field_keeps_one_copy_when_its_label_changes_language() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"ui\"]\n",
            "porthole.ui.set_member_field({ member = \"42\", key = \"ip\", label = \"IP\", value = \"10.99.0.2\" })\n\
             porthole.ui.set_member_field({ member = \"42\", key = \"ip\", label = \"Adresse\", value = \"10.99.0.2\" })",
        );
        let fields = host.member_fields(42);
        assert_eq!(fields.len(), 1, "{fields:?}");
        assert_eq!(fields[0].label, "Adresse");
    }

    #[test]
    fn a_helper_that_gives_up_says_why() {
        use std::io::Write;
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"sidecar\"]\n",
            "seen = nil\nporthole.sidecar.on_state(function(up, reason) seen = tostring(up) .. ':' .. tostring(reason) end)\nfile = porthole.sidecar.file()",
        );
        let file: String = host.lua[0].globals().get("file").unwrap();
        let rv = porthole_sidecar::Rendezvous::read(Path::new(&file)).unwrap();
        let mut bad = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Failed { token: "nope".into(), reason: "forged".into() }.write(&mut bad).unwrap();
        bad.flush().unwrap();
        let mut helper = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Failed { token: rv.token.clone(), reason: "no adapter".into() }.write(&mut helper).unwrap();
        helper.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = None;
        while seen.is_none() && Instant::now() < deadline {
            host.pump();
            seen = host.lua[0].globals().get::<Option<String>>("seen").unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen.as_deref(), Some("false:no adapter"));
        // Porthole closes after reading, which is what the helper waits for before it exits.
        use std::io::Read;
        assert_eq!(helper.read(&mut [0u8; 1]).unwrap(), 0);
    }

    #[test]
    fn a_quiet_helper_stays_connected() {
        use std::io::Write;
        let (host, _root) = host_with("name = \"t\"\ncapabilities = [\"sidecar\"]\n", "file = porthole.sidecar.file()");
        let file: String = host.lua[0].globals().get("file").unwrap();
        let rv = porthole_sidecar::Rendezvous::read(Path::new(&file)).unwrap();
        let mut helper = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        Frame::Hello { token: rv.token.clone() }.write(&mut helper).unwrap();
        helper.flush().unwrap();
        // Longer than the wait for the hello: that limit must not outlive it.
        std::thread::sleep(Duration::from_secs(7));
        Frame::Log { line: "still here".into() }.write(&mut helper).unwrap();
        helper.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut heard = false;
        while !heard && Instant::now() < deadline {
            host.pump();
            heard = host.drain_actions().iter().any(|a| matches!(a, Action::Log { message, .. } if message == "still here"));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(heard, "the helper was dropped while quiet");
    }

    #[test]
    fn sidecar_serves_a_new_helper_while_an_old_one_lingers() {
        use std::io::Write;
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"sidecar\"]\n",
            "file = porthole.sidecar.file()",
        );
        let file: String = host.lua[0].globals().get("file").unwrap();
        let rv = porthole_sidecar::Rendezvous::read(Path::new(&file)).unwrap();
        let hello = |stream: &mut std::net::TcpStream| {
            Frame::Hello { token: rv.token.clone() }.write(stream).unwrap();
            stream.flush().unwrap();
        };
        // A helper from an earlier run that never let go.
        let mut old = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        hello(&mut old);
        std::thread::sleep(Duration::from_millis(100));
        let mut new = std::net::TcpStream::connect(("127.0.0.1", rv.port)).unwrap();
        hello(&mut new);
        Frame::Log { line: "second helper".into() }.write(&mut new).unwrap();
        new.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut heard = false;
        while !heard && Instant::now() < deadline {
            host.pump();
            heard = host.drain_actions().iter().any(|a| matches!(a, Action::Log { message, .. } if message == "second helper"));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(heard, "the new helper is served though the old one is still connected");
        old.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut rest = Vec::new();
        assert!(std::io::Read::read_to_end(&mut old, &mut rest).is_ok(), "the old helper's connection is closed, not left hanging");
    }

    #[test]
    fn unknown_capability_is_never_granted() {
        assert!(!Tier::Privileged.allows("packets"));
        assert!(Tier::Restricted.allows("identity"));
        assert!(!Tier::Restricted.allows("system"));
    }

    #[test]
    fn addon_bin_takes_precedence_over_legacy_native() {
        let addon = tempfile::tempdir().unwrap();
        let platform = native_platform();
        let file = native_file_name("example");
        for layout in ["native", "bin"] {
            let dir = addon.path().join(layout).join(&platform);
            std::fs::create_dir_all(&dir).unwrap();
            let library = dir.join(&file);
            std::fs::write(&library, []).unwrap();
            assert_eq!(native_library(addon.path(), "example"), Some(library));
        }
    }

    #[test]
    fn a_native_library_runs_through_porthole_itself() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("user").join("t");
        let native = dir.join("native").join(native_platform());
        std::fs::create_dir_all(&native).unwrap();
        std::fs::write(dir.join("addon.toml"), "name = \"t\"\ncapabilities = [\"run_helper\"]\nnatives = [\"eng\"]\nelevates = true\n").unwrap();
        std::fs::write(
            dir.join("main.luau"),
            "local ok, err = pcall(porthole.run_helper, { native = 'other' })\nassert(not ok and string.find(tostring(err), 'natives'), tostring(err))\n\
             local ok2, err2 = pcall(porthole.run_helper, { native = 'eng' })\nassert(not ok2 and string.find(tostring(err2), 'not in this addon'), tostring(err2))\n\
             local ok3, err3 = pcall(porthole.run_helper, { cmd = 'x', native = 'eng' })\nassert(not ok3, 'one of cmd or native')",
        )
        .unwrap();
        let host = AddonHost::load(Path::new("/nonexistent"), root.path(), &root.path().join("run"), &Default::default(), &Default::default(), &Default::default(), "english", None);
        assert_eq!(host.fault_message("t"), None, "{:?}", host.catalog()[0].error);
        assert!(host.catalog()[0].powers.iter().any(|(k, a)| k == "addon_power_native_admin" && a == "eng"));

        std::fs::write(native.join(native_file_name("eng")), "").unwrap();
        host.lua[0].load("porthole.run_helper{ native = 'eng', args = {'--x', '1'}, elevate = true }").exec().unwrap();
        let command = elevation_command(&host.drain_actions()).expect("an elevation card");
        let exe = crate::exe::own_exe().unwrap();
        assert!(command.contains(exe.file_name().unwrap().to_str().unwrap()) && command.contains("--native"), "{command}");
        assert!(command.contains(&native_file_name("eng")) && command.ends_with("--x 1"), "{command}");
        assert!(run_native(&native.join(native_file_name("eng")), &[]).is_err(), "an empty file is not a library");
    }

    #[test]
    fn rule_lists_round_trip_and_presets_toggle() {
        let strings: HashMap<String, String> = [("label_smb".to_owned(), "SMB".to_owned())].into();
        let smb = preset_rule("block tcp 445 smb", &strings).unwrap();
        assert_eq!((smb.label.as_str(), smb.range()), ("SMB", Some((445, 445))));
        assert!(preset_rule("block tcp 0 x", &strings).is_none() && preset_rule("drop tcp 1 x", &strings).is_none());
        let game = Rule { enabled: true, allow: true, proto: "udp".into(), ports: "27015-27030".into(), label: "a;b|c".into(), program: String::new() };
        let mut set = RuleSet { off: vec!["remote".into()], custom: vec![game.clone()] };
        let back = RuleSet::decode(&set.encode());
        assert_eq!(back.off, ["remote"]);
        assert_eq!((back.custom[0].label.as_str(), back.custom[0].range()), ("abc", Some((27015, 27030))));
        assert!(RuleSet::decode("on|allow|tcp|27015-").custom[0].range().is_none());
        let prog = RuleSet::decode("on|allow|prog|game.exe|;on|block|tcp|445|SMB|sharing");
        assert_eq!(prog.custom.len(), 1, "a row of the first format, with its preset field, is dropped");
        assert!(prog.custom[0].by_program() && prog.custom[0].program == "game.exe" && prog.custom[0].range().is_none());
        assert_eq!(RuleSet::decode(&prog.encode()), prog);

        let sharing = RulePreset { key: "sharing".into(), label: "Sharing".into(), rules: vec![smb.clone()] };
        let remote = RulePreset { key: "remote".into(), label: "Remote".into(), rules: vec![smb.clone()] };
        assert!(set.preset_on("sharing") && !set.preset_on("remote"));
        let both = [sharing.clone(), remote.clone()];
        let rows = set.effective(&both);
        assert_eq!(rows.len(), 2, "one preset row and the custom row");
        assert_eq!((rows[0].1, rows[1].1), ("sharing", ""));
        set.set_preset("sharing", false);
        set.set_preset("remote", true);
        set.custom[0].enabled = false;
        assert!(set.effective(&[sharing, remote]).iter().all(|(_, p)| *p == "remote"));
        assert_eq!(RuleSet::default().encode(), "");
    }

    #[test]
    fn a_setting_edit_reaches_the_addon() {
        let (host, _root) = host_with(
            "name = \"t\"\n[settings]\nmtu = \"1280\"\n",
            "changed = nil\nporthole.on_setting_change(function(key, value) changed = key .. '=' .. value end)",
        );
        host.set_setting("t", "mtu", "1400");
        assert_eq!(host.lua[0].globals().get::<String>("changed").unwrap(), "mtu=1400");
        assert_eq!(host.setting("t", "mtu").as_deref(), Some("1400"));
        host.set_setting("nobody", "mtu", "1");
    }

    #[test]
    fn listening_programs_reach_the_addon_that_asked() {
        let (host, _root) = host_with(
            "name = \"t\"\ncapabilities = [\"system\"]\n",
            "seen = nil\nporthole.on_listening(function(list) seen = list end)\nassert(#porthole.listening() == 0)",
        );
        assert!(host.wants_listening());
        host.set_listening(vec![("game.exe".into(), "udp".into(), 27015)]);
        host.set_listening(vec![("game.exe".into(), "udp".into(), 27015)]);
        let seen: Table = host.lua[0].globals().get("seen").unwrap();
        let first: Table = seen.get(1).unwrap();
        assert_eq!((first.get::<String>("program").unwrap().as_str(), first.get::<u16>("port").unwrap()), ("game.exe", 27015));
        let now: Table = host.lua[0].load("return porthole.listening()").eval().unwrap();
        assert_eq!(now.len().unwrap(), 1);
    }

    #[test]
    fn a_language_switch_reaches_the_catalog_and_a_running_addon() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("user").join("t");
        std::fs::create_dir_all(dir.join("lang")).unwrap();
        std::fs::write(dir.join("addon.toml"), "name = \"t\"\ncapabilities = [\"identity\"]\n[settings.boost]\nkind = \"bool\"\ndefault = \"true\"\n").unwrap();
        std::fs::write(dir.join("lang").join("english.toml"), "title = \"Lan\"\nsetting_boost = \"Boost\"\nhi = \"Hello {who}\"\n").unwrap();
        std::fs::write(dir.join("lang").join("german.toml"), "title = \"Netz\"\nsetting_boost = \"Schub\"\nhi = \"Hallo {who}\"\n").unwrap();
        std::fs::write(dir.join("main.luau"), "").unwrap();
        let mut host = AddonHost::load(Path::new("/nonexistent"), root.path(), &root.path().join("run"), &Default::default(), &Default::default(), &Default::default(), "english", None);
        assert_eq!(host.fault_message("t"), None, "{:?}", host.catalog()[0].error);
        let said = |host: &AddonHost| host.lua[0].load("return porthole.t('hi', {who = 'x'}) .. ' ' .. porthole.lang()").eval::<String>().unwrap();
        assert_eq!((host.catalog()[0].title.as_str(), host.catalog()[0].settings[0].label.as_str()), ("Lan", "Boost"));
        assert_eq!(said(&host), "Hello x english");
        host.set_language("german");
        assert_eq!((host.catalog()[0].title.as_str(), host.catalog()[0].settings[0].label.as_str()), ("Netz", "Schub"));
        assert_eq!(said(&host), "Hallo x german");
    }

    #[test]
    fn a_rules_setting_comes_from_the_manifest_and_reaches_lua() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("user").join("t");
        std::fs::create_dir_all(dir.join("lang")).unwrap();
        std::fs::write(
            dir.join("addon.toml"),
            "name = \"t\"\n[settings.fw]\nkind = \"rules\"\npresets = [ { key = \"sharing\", rules = [\"block tcp 445 smb\", \"block any 137-139 netbios\"] }, { key = \"remote\", rules = [\"block tcp 3389 rdp\"] } ]\n",
        )
        .unwrap();
        std::fs::write(dir.join("lang").join("english.toml"), "preset_sharing = \"File sharing\"\nlabel_smb = \"SMB\"\n").unwrap();
        std::fs::write(dir.join("main.luau"), "rules = porthole.config.rules('fw')").unwrap();
        let mut mine = BTreeMap::new();
        mine.insert("fw".to_owned(), "preset remote off;on|allow|udp|9987|voice;on|block|tcp|x|bad;off|block|tcp|8080|dev".to_owned());
        let overrides = BTreeMap::from([("t".to_owned(), mine)]);
        let host = AddonHost::load(Path::new("/nonexistent"), root.path(), &root.path().join("run"), &Default::default(), &Default::default(), &overrides, "english", None);
        assert_eq!(host.fault_message("t"), None, "{:?}", host.catalog()[0].error);
        let spec = &host.catalog()[0].settings[0];
        assert_eq!(spec.kind, SettingKind::Rules);
        assert_eq!(spec.presets.len(), 2);
        assert_eq!((spec.presets[0].label.as_str(), spec.presets[0].rules.len(), spec.presets[1].label.as_str()), ("File sharing", 2, "remote"));
        assert!(RuleSet::decode(&spec.default).off.is_empty(), "the default is every preset, on");
        let rules: Table = host.lua[0].globals().get("rules").unwrap();
        assert_eq!(rules.len().unwrap(), 3, "two sharing rows and the voice row; remote is off, bad ports and the off row are left out");
        let first: Table = rules.get(1).unwrap();
        assert!(first.get::<String>("preset").unwrap() == "sharing" && first.get::<String>("action").unwrap() == "block" && first.get::<u16>("lo").unwrap() == 445);
        let last: Table = rules.get(3).unwrap();
        assert!(last.get::<String>("preset").unwrap().is_empty() && last.get::<String>("action").unwrap() == "allow");
    }

    #[test]
    fn program_name_strips_dir_and_exe() {
        assert_eq!(program_name("openvpn"), "openvpn");
        assert_eq!(program_name("/usr/sbin/openvpn"), "openvpn");
        assert_eq!(program_name("C:\\Program Files\\OpenVPN\\bin\\openvpn.exe"), "openvpn");
        assert_eq!(program_name("powershell.Exe"), "powershell");
        assert_eq!(program_name("cmd.CMD"), "cmd");
    }

    #[test]
    fn shell_quoting_survives_spaces_and_quotes() {
        assert_eq!(shell_quote("plain-arg_1"), "plain-arg_1");
        if cfg!(windows) {
            assert_eq!(shell_quote("has space"), r#""has space""#);
            assert_eq!(shell_quote(r#"say "yes""#), r#""say \"yes\"""#);
        } else {
            assert_eq!(shell_quote("has space"), "'has space'");
            assert_eq!(shell_quote("it's"), "'it'\\''s'");
            let script = applescript_admin("/usr/local/sbin/openvpn", &["--config".into(), "/tmp/a b.ovpn".into()]);
            assert_eq!(script, "do shell script \"/usr/local/sbin/openvpn --config '/tmp/a b.ovpn'\" with administrator privileges");
        }
    }

    #[test]
    fn extract_zip_keeps_entries_inside() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let zip_path = root.path().join("a.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(file);
            let opts = zip::write::FileOptions::default();
            w.start_file("bin/tool", opts.unix_permissions(0o755)).unwrap();
            w.write_all(b"#!/bin/sh\n").unwrap();
            w.start_file("../escape", opts).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        let out = root.path().join("pkg");
        extract_zip(&zip_path, &out).unwrap();
        assert!(out.join("bin/tool").is_file());
        assert!(!root.path().join("escape").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(out.join("bin/tool")).unwrap().permissions().mode() & 0o111, 0o111);
        }
    }
}
