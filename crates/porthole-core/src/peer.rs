use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use bytes::Bytes;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::events::{BindError, DeniedReason, Dgram, StateEvent, Stats, DGRAM_QUEUE, FRAME_QUEUE};
use crate::protocol::{ByeReason, Message, PortProto, RejectReason};
use crate::session::{msg_bytes, 
    CoreEvent, PeerUdpPort, SESSION_QUEUE, SessionCtx, SessionMsg, run_peer_udp_port,
    run_tcp_session,
};
use crate::transport::{send_frame, PeerId, TransportEvent, TransportSender};

use crate::MAX_OFFERS;
const EARLY_ADDON_MSGS: usize = 64;

/// Rebinding the same port (127.0.0.1 -> 0.0.0.0) can hit a transient AddrInUse while the OS
/// releases the old socket.
const BIND_RETRIES: u32 = 5;
const BIND_RETRY_MS: u64 = 40;

#[derive(Debug, Clone)]
pub struct PeerConfig {
    pub bind_addr: IpAddr,
    pub auto_approve: bool,
    /// Empty with auto_approve on = approve everything.
    pub auto_approve_ports: HashSet<(PortProto, u16)>,
    /// exposed port -> local port (0 picks an ephemeral one)
    pub remap: HashMap<u16, u16>,
    pub write_stall: Duration,
    pub udp_timeout: Duration,
    pub password: String,
    /// Display-only; the connection's SteamID is the authority.
    pub own_name: String,
    /// Bind for AUTO-approved UDP ports when LAN broadcast is on (0.0.0.0 so the port hears discovery). None keeps bind_addr.
    pub broadcast_bind: Option<IpAddr>,
    pub own_cosmetics: crate::protocol::Cosmetics,
    pub own_version: String,
    /// "name@version,...": the addons this peer runs.
    pub own_addons: String,
    /// Sent to a bandwidth-capable host to pace its send to us; see protocol::CAP_BANDWIDTH.
    pub download_limit_kbps: u32,
    /// protocol::RELAY_*.
    pub relay_rule: u8,
    /// Self-test inconclusive: probe each UDP port against this address just before binding.
    pub broadcast_probe_addr: Option<std::net::Ipv4Addr>,
}

impl Default for PeerConfig {
    fn default() -> Self {
        Self {
            bind_addr: IpAddr::from([127, 0, 0, 1]),
            auto_approve: false,
            auto_approve_ports: HashSet::new(),
            remap: HashMap::new(),
            write_stall: crate::DEFAULT_WRITE_STALL,
            udp_timeout: Duration::from_secs(120),
            password: String::new(),
            own_name: String::new(),
            broadcast_bind: None,
            own_cosmetics: crate::protocol::Cosmetics::default(),
            own_version: String::new(),
            own_addons: String::new(),
            download_limit_kbps: 0,
            relay_rule: crate::protocol::RELAY_OFF,
            broadcast_probe_addr: None,
        }
    }
}

enum Cmd {
    Approve { proto: PortProto, port: u16, local_port: Option<u16>, bind: Option<IpAddr> },
    Reject { proto: PortProto, port: u16 },
    Revoke { proto: PortProto, port: u16 },
    SetAutoApprove { on: bool, ports: HashSet<(PortProto, u16)> },
    Chat(String),
    SetOwnCosmetics(crate::protocol::Cosmetics),
    SetRelayRule(u8),
    SetOwnName(String),
    SetDownloadLimit(u32),
    AddonMsg { addon: String, to: u64, data: Bytes },
    Invite(u64),
    Uninvite(u64),
    ReportLinks(Vec<crate::protocol::Link>),
    Shutdown,
    Leave(tokio::sync::oneshot::Sender<()>),
}


pub struct PeerHandle {
    cmd: mpsc::Sender<Cmd>,
    frames: mpsc::Sender<(String, u64, Bytes)>,
    state: broadcast::Sender<StateEvent>,
    dgrams: broadcast::Sender<Dgram>,
    stats: Arc<Stats>,
}

impl PeerHandle {
    pub fn subscribe(&self) -> broadcast::Receiver<StateEvent> {
        self.state.subscribe()
    }

    pub fn subscribe_dgrams(&self) -> broadcast::Receiver<Dgram> {
        self.dgrams.subscribe()
    }

    pub fn stats(&self) -> Arc<Stats> {
        self.stats.clone()
    }

    pub async fn approve(
        &self,
        proto: PortProto,
        port: u16,
        local_port: Option<u16>,
        bind: Option<IpAddr>,
    ) {
        let _ = self.cmd.send(Cmd::Approve { proto, port, local_port, bind }).await;
    }

    pub async fn reject(&self, proto: PortProto, port: u16) {
        let _ = self.cmd.send(Cmd::Reject { proto, port }).await;
    }

    /// Keeps the offer, so it can be approved again (unlike the terminal reject).
    pub async fn revoke(&self, proto: PortProto, port: u16) {
        let _ = self.cmd.send(Cmd::Revoke { proto, port }).await;
    }

    /// Turning it on also accepts offers already awaiting approval.
    pub async fn set_auto_approve(&self, on: bool, ports: HashSet<(PortProto, u16)>) {
        let _ = self.cmd.send(Cmd::SetAutoApprove { on, ports }).await;
    }

    pub async fn send_chat(&self, text: String) {
        let _ = self.cmd.send(Cmd::Chat(text)).await;
    }

    /// to = 0 reaches every other member. Dropped over a host without the capability.
    pub async fn send_addon_msg(&self, addon: String, to: u64, data: Bytes) {
        let _ = self.cmd.send(Cmd::AddonMsg { addon, to, data }).await;
    }

    /// Never waits: dropped if the core, the host or the link cannot take it right now.
    pub fn send_addon_dgram(&self, addon: String, to: u64, data: Bytes) {
        let _ = self.frames.try_send((addon, to, data));
    }

    pub async fn send_invite(&self, member: u64) {
        let _ = self.cmd.send(Cmd::Invite(member)).await;
    }

    pub async fn send_uninvite(&self, member: u64) {
        let _ = self.cmd.send(Cmd::Uninvite(member)).await;
    }

    pub async fn report_links(&self, links: Vec<crate::protocol::Link>) {
        let _ = self.cmd.send(Cmd::ReportLinks(links)).await;
    }

    pub async fn set_own_cosmetics(&self, cosmetics: crate::protocol::Cosmetics) {
        let _ = self.cmd.send(Cmd::SetOwnCosmetics(cosmetics)).await;
    }

    pub async fn set_relay_rule(&self, rule: u8) {
        let _ = self.cmd.send(Cmd::SetRelayRule(rule)).await;
    }

    pub async fn set_own_name(&self, name: String) {
        let _ = self.cmd.send(Cmd::SetOwnName(name)).await;
    }

    pub async fn set_download_limit(&self, kbps: u32) {
        let _ = self.cmd.send(Cmd::SetDownloadLimit(kbps)).await;
    }

    pub async fn shutdown(&self) {
        let _ = self.cmd.send(Cmd::Shutdown).await;
    }

    /// The player's own Leave: the host is told, so a reconnect is not confused with it. Back only
    /// once the word is on the link: the caller closes the link next, and a Bye still waiting here
    /// would be lost with it, leaving the host to take the player for dropped.
    pub async fn leave(&self) {
        let (said, heard) = tokio::sync::oneshot::channel();
        if self.cmd.send(Cmd::Leave(said)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(1), heard).await;
        }
    }
}

struct UdpPortEntry {
    inbound: mpsc::Sender<(u32, Bytes)>,
    task: JoinHandle<()>,
    sock: Arc<UdpSocket>,
}

/// The game's own UDP ports while the link to the host is being made again, so the game never
/// finds its port closed. Process-wide: the session that takes them back is a new core.
static HELD_UDP: std::sync::Mutex<Vec<(std::time::Instant, std::net::SocketAddr, std::net::UdpSocket)>> = std::sync::Mutex::new(Vec::new());

fn take_held_udp(addr: IpAddr, port: u16) -> Option<UdpSocket> {
    if port == 0 {
        return None;
    }
    let mut held = HELD_UDP.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|(at, ..)| at.elapsed() < crate::session::UDP_HOLD);
    let mut found = None;
    // Another address on the same port would only be in the way of the bind.
    for (_, at, sock) in held.extract_if(.., |(_, at, _)| at.port() == port) {
        if at.ip() == addr {
            found = UdpSocket::from_std(sock).ok();
        }
    }
    found
}

/// A player leaving for good gives the ports back at once.
fn release_held_udp() {
    HELD_UDP.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

struct TcpSessionEntry {
    inbound: mpsc::Sender<SessionMsg>,
    port: u16,
    window: Option<tokio::sync::watch::Sender<u64>>,
}

struct StalledSend {
    tx: mpsc::Sender<SessionMsg>,
    msg: SessionMsg,
}

pub struct PeerCore {
    cfg: PeerConfig,
    sender: Arc<dyn TransportSender>,
    transport_events: mpsc::Receiver<TransportEvent>,
    state: broadcast::Sender<StateEvent>,
    dgrams: broadcast::Sender<Dgram>,
    stats: Arc<Stats>,
    cmd_rx: mpsc::Receiver<Cmd>,
    frames_rx: mpsc::Receiver<(String, u64, Bytes)>,
    core_tx: mpsc::Sender<CoreEvent>,
    core_rx: mpsc::Receiver<CoreEvent>,
    host: Option<PeerId>,
    ready: bool,
    /// The host said why it ends the link, so its close needs no word of its own.
    heard_bye: bool,
    host_caps: u32,
    /// Held until the host's hello says it takes addon messages.
    early_addon_msgs: Vec<(String, u64, Bytes)>,
    last_heard: std::time::Instant,
    /// When a link sample was last handled: the transport makes one every 1.5 s, so a long gap is
    /// this core not running (stalled on a slow local client, or the machine asleep), not silence.
    last_sample: std::time::Instant,
    silent: bool,
    redial_asked: bool,
    standby_asked: bool,
    /// The host link is up but its hello ack has not come.
    hello_sent_at: Option<tokio::time::Instant>,
    /// Banner and frame designs per roster member, from the last CosmeticStyles; kept across rosters.
    styles: HashMap<PeerId, (u8, u8, u8)>,
    /// Badge design per roster member, from the last BadgeStyles; kept across rosters.
    badges: HashMap<PeerId, u32>,
    /// Banner tint per roster member, from the last BannerTints; kept across rosters.
    tints: HashMap<PeerId, u8>,
    offers: HashMap<(PortProto, u16), String>,
    /// Said once per session that the host offers more ports than are taken.
    offers_over: bool,
    /// How long the host said it takes no password, told just before its goodbye.
    password_wait: u32,
    approved: HashSet<(PortProto, u16)>,
    /// Where each approved offer is bound locally.
    bound: HashMap<(PortProto, u16), std::net::SocketAddr>,
    /// Bindings held before a redial; an offer the host makes again binds there without asking.
    rebind: HashMap<(PortProto, u16), std::net::SocketAddr>,
    accept_tasks: HashMap<u16, JoinHandle<()>>,
    udp_ports: HashMap<u16, UdpPortEntry>,
    sessions: HashMap<u32, TcpSessionEntry>,
    sid_alloc: Arc<AtomicU32>,
    /// Data for local clients that stopped reading, in arrival order; the transport keeps
    /// draining for every other session (a game's datagrams never wait behind a stalled
    /// download) until STALL_MAX_BYTES, when reads stop and GNS backpressures the host.
    stalled: VecDeque<StalledSend>,
    stalled_bytes: usize,
    /// Control messages in order, sent by a task of their own: a core that waited on the
    /// transport stopped reading it, and two ends waiting on each other's full lanes never
    /// drained again.
    ctl_tx: mpsc::Sender<(PeerId, Bytes)>,
    ctl_rx: Option<mpsc::Receiver<(PeerId, Bytes)>>,
}

const STALL_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Control messages waiting for the lane; past this the host has stopped draining and the
/// newest are dropped.
const CTL_QUEUE: usize = 1024;

impl PeerCore {
    pub fn new(
        sender: Arc<dyn TransportSender>,
        transport_events: mpsc::Receiver<TransportEvent>,
        cfg: PeerConfig,
    ) -> (PeerCore, PeerHandle) {
        let (state, _) = broadcast::channel(256);
        let (dgrams, _) = broadcast::channel(DGRAM_QUEUE);
        let (cmd_tx, cmd_rx) = mpsc::channel(16);
        let (frames_tx, frames_rx) = mpsc::channel(FRAME_QUEUE);
        let (core_tx, core_rx) = mpsc::channel(256);
        let (ctl_tx, ctl_rx) = mpsc::channel(CTL_QUEUE);
        let stats = Arc::new(Stats::default());
        let core = PeerCore {
            cfg,
            sender,
            transport_events,
            state: state.clone(),
            dgrams: dgrams.clone(),
            stats: stats.clone(),
            cmd_rx,
            frames_rx,
            core_tx,
            core_rx,
            host: None,
            ready: false,
            heard_bye: false,
            host_caps: 0,
            early_addon_msgs: Vec::new(),
            last_heard: std::time::Instant::now(),
            last_sample: std::time::Instant::now(),
            silent: false,
            redial_asked: false,
            standby_asked: false,
            hello_sent_at: None,
            styles: HashMap::new(),
            badges: HashMap::new(),
            tints: HashMap::new(),
            offers: HashMap::new(),
            offers_over: false,
            password_wait: 0,
            approved: HashSet::new(),
            bound: HashMap::new(),
            rebind: HashMap::new(),
            accept_tasks: HashMap::new(),
            udp_ports: HashMap::new(),
            sessions: HashMap::new(),
            sid_alloc: Arc::new(AtomicU32::new(1)),
            stalled: VecDeque::new(),
            stalled_bytes: 0,
            ctl_tx,
            ctl_rx: Some(ctl_rx),
        };
        (core, PeerHandle { cmd: cmd_tx, frames: frames_tx, state, dgrams, stats })
    }

    pub async fn run(mut self) {
        let mut left = false;
        if let Some(mut outbox) = self.ctl_rx.take() {
            let sender = self.sender.clone();
            tokio::spawn(async move {
                while let Some((host, encoded)) = outbox.recv().await {
                    let _ = crate::transport::send_reliable_on(sender.as_ref(), host, encoded, 0).await;
                }
            });
        }
        let mut census = tokio::time::interval(crate::census::EVERY);
        let mut hello_watch = tokio::time::interval(std::time::Duration::from_secs(1));
        loop {
            // Clone the oldest stalled sender so the reserve future below borrows a local, not
            // self, and doesn't conflict with the other select branches.
            let front_tx = self.stalled.front().map(|s| s.tx.clone());
            tokio::select! {
                _ = census.tick() => self.publish_census(),
                _ = hello_watch.tick() => {
                    self.watch_hello();
                    self.watch_silence();
                }
                Some(ev) = self.core_rx.recv() => self.on_core(ev).await,
                frame = self.frames_rx.recv() => match frame {
                    Some((addon, to, data)) => {
                        // Before the hello the caps may be the last host's, and a frame this host
                        // does not expect yet costs the link.
                        if let (true, Some(host), true) = (self.ready, self.host, self.host_caps & crate::protocol::CAP_ADDON_DGRAM != 0) {
                            let stream = crate::protocol::frame_stream(&data);
                            if let Ok(encoded) = (Message::AddonDgram { addon, from: 0, to, data }).encode() {
                                let _ = send_frame(&*self.sender, host, encoded, stream);
                            }
                        }
                    }
                    None => break,
                },
                cmd = self.cmd_rx.recv() => match cmd {
                    Some(Cmd::Approve { proto, port, local_port, bind }) => {
                        self.bind_port(proto, port, local_port, bind).await;
                    }
                    Some(Cmd::Reject { proto, port }) => self.reject_port(proto, port).await,
                    Some(Cmd::Revoke { proto, port }) => self.revoke_port(proto, port).await,
                    Some(Cmd::SetAutoApprove { on, ports }) => {
                        self.set_auto_approve(on, ports).await;
                    }
                    Some(Cmd::Chat(text)) => self.send_chat(text).await,
                    Some(Cmd::SetOwnCosmetics(cosmetics)) => self.set_own_cosmetics(cosmetics).await,
                    Some(Cmd::SetRelayRule(rule)) => {
                        self.cfg.relay_rule = rule;
                        if self.ready && self.host_caps & crate::protocol::CAP_RELAY_RULES != 0 {
                            let _ = self.send_ctl(&Message::PeerRelayRule { rule }).await;
                        }
                    }
                    Some(Cmd::SetOwnName(name)) => {
                        self.cfg.own_name = name;
                        if self.ready && self.host_caps & crate::protocol::CAP_TUNNEL_LOBBY != 0 {
                            let name = crate::text::sanitize_name(&self.cfg.own_name);
                            let _ = self.send_ctl(&Message::Identify { name }).await;
                        }
                    }
                    Some(Cmd::SetDownloadLimit(kbps)) => self.set_download_limit(kbps).await,
                    Some(Cmd::AddonMsg { addon, to, data }) => {
                        if !self.ready {
                            if self.early_addon_msgs.len() < EARLY_ADDON_MSGS {
                                self.early_addon_msgs.push((addon, to, data));
                            }
                        } else if self.host_caps & crate::protocol::CAP_ADDON_MSG != 0 {
                            let _ = self.send_ctl(&Message::AddonMsg { addon, from: 0, to, data }).await;
                        }
                    }
                    // An older host kicks a peer for any message type it cannot decode.
                    Some(Cmd::Invite(member)) if self.host_caps & crate::protocol::CAP_MESH != 0 => {
                        let _ = self.send_ctl(&Message::Invite { member }).await;
                    }
                    Some(Cmd::Uninvite(member)) if self.host_caps & crate::protocol::CAP_MESH != 0 => {
                        let _ = self.send_ctl(&Message::Uninvite { member }).await;
                    }
                    Some(Cmd::ReportLinks(links)) if self.host_caps & crate::protocol::CAP_GRAPH != 0 => {
                        let _ = self.send_ctl(&Message::LinkReport { links }).await;
                    }
                    Some(Cmd::Invite(_) | Cmd::Uninvite(_) | Cmd::ReportLinks(_)) => {}
                    Some(Cmd::Leave(said)) => {
                        if let (Some(host), Ok(bye)) = (self.host, (Message::Bye { reason: ByeReason::Normal }).encode()) {
                            let _ = self.sender.send(host, bye, crate::transport::Delivery::Reliable);
                        }
                        let _ = said.send(());
                        left = true;
                        break;
                    }
                    Some(Cmd::Shutdown) | None => break,
                },
                // Flush the oldest stalled message once its channel has room; a gone session
                // drops its message. The front may have changed while waiting: only act if the
                // reserved channel is still there.
                res = async { front_tx.as_ref().unwrap().reserve().await }, if front_tx.is_some() => {
                    let still_front =
                        self.stalled.front().is_some_and(|s| s.tx.same_channel(front_tx.as_ref().unwrap()));
                    if still_front {
                        if let Some(s) = self.pop_stalled_front() {
                            if let Ok(permit) = res {
                                permit.send(s.msg);
                            }
                        }
                    }
                }
                ev = self.transport_events.recv(), if self.stalled_bytes < STALL_MAX_BYTES => match ev {
                    Some(ev) => self.on_transport(ev).await,
                    None => break,
                },
            }
        }
        crate::census::clear("core.peer.");
        self.teardown(!left);
        if left {
            release_held_udp();
        }
    }

    fn publish_census(&self) {
        crate::census::publish(&[
            ("core.peer.sessions", self.sessions.len()),
            ("core.peer.udp_ports", self.udp_ports.len()),
            ("core.peer.accept_tasks", self.accept_tasks.len()),
            ("core.peer.stalled", self.stalled.len()),
            ("core.peer.stalled_bytes", self.stalled_bytes),
            ("core.peer.offers", self.offers.len()),
            ("core.peer.member_styles", self.styles.len() + self.badges.len() + self.tints.len()),
        ]);
        crate::census::describe("core.peer", self.describe());
    }

    /// Where the player's side of the tunnel stands, for a snapshot.
    fn describe(&self) -> String {
        let port = |(proto, port): &(PortProto, u16)| format!("{}/{port}", if *proto == PortProto::Tcp { "tcp" } else { "udp" });
        let list = |mut names: Vec<String>| {
            names.sort();
            names.join(", ")
        };
        format!(
            "host {}, ready {}, host caps {:#x}, heard {} s ago, silent {}, asked for a redial {} and a second link {}\n\
             offered [{}], approved [{}]\n\
             listening [{}]\n\
             {} TCP sessions, {} UDP ports, {} sends waiting ({} bytes)\n",
            self.host.map_or("none".to_owned(), |h| h.to_string()),
            self.ready,
            self.host_caps,
            self.last_heard.elapsed().as_secs(),
            self.silent,
            self.redial_asked,
            self.standby_asked,
            list(self.offers.keys().map(port).collect()),
            list(self.approved.iter().map(port).collect()),
            list(self.bound.iter().map(|(k, addr)| format!("{} on {addr}", port(k))).collect()),
            self.sessions.len(),
            self.udp_ports.len(),
            self.stalled.len(),
            self.stalled_bytes,
        )
    }

    fn emit(&self, ev: StateEvent) {
        let _ = self.state.send(ev);
    }

    /// A full channel stashes it; a session already backed up keeps its order.
    fn deliver(&mut self, tx: mpsc::Sender<SessionMsg>, msg: SessionMsg) {
        if self.stalled.iter().any(|s| s.tx.same_channel(&tx)) {
            self.push_stalled(tx, msg);
            return;
        }
        match tx.try_send(msg) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(msg)) => self.push_stalled(tx, msg),
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    fn push_stalled(&mut self, tx: mpsc::Sender<SessionMsg>, msg: SessionMsg) {
        self.stalled_bytes += msg_bytes(&msg);
        self.stalled.push_back(StalledSend { tx, msg });
    }

    fn pop_stalled_front(&mut self) -> Option<StalledSend> {
        let s = self.stalled.pop_front()?;
        self.stalled_bytes = self.stalled_bytes.saturating_sub(msg_bytes(&s.msg));
        Some(s)
    }

    /// `hold` keeps the UDP ports for the session that comes back (see HELD_UDP).
    fn teardown(&mut self, hold: bool) {
        for (_, task) in self.accept_tasks.drain() {
            task.abort();
        }
        for (_, entry) in self.udp_ports.drain() {
            entry.task.abort();
            if hold {
                tokio::spawn(async move {
                    let _ = entry.task.await;
                    if let Some(sock) = Arc::into_inner(entry.sock)
                        && let Ok(addr) = sock.local_addr()
                        && let Ok(sock) = sock.into_std()
                    {
                        HELD_UDP.lock().unwrap_or_else(|e| e.into_inner()).push((std::time::Instant::now(), addr, sock));
                    }
                });
            }
        }
        self.sessions.clear();
        self.offers.clear();
        self.approved.clear();
        self.bound.clear();
        self.ready = false;
        self.hello_sent_at = None;
        self.early_addon_msgs.clear();
    }

    /// A host gone silent gets a second link dialed beside the first; the transport moves to it
    /// only if it works while the first stays silent.
    fn watch_silence(&mut self) {
        let Some(host) = self.host.filter(|_| self.ready && self.host_caps & crate::protocol::CAP_RECEIVE_REPORT != 0) else { return };
        let patience = if self.sessions.is_empty() || self.sender.moves_keep_streams(host) { crate::STANDBY_AFTER } else { crate::STANDBY_AFTER_TCP };
        if self.last_heard.elapsed() >= patience && !self.standby_asked {
            self.standby_asked = true;
            self.sender.standby(host);
        }
    }

    /// A route that passes Steam's keepalives but not our data can stall the hello itself, and then
    /// nothing else would ever time out.
    fn watch_hello(&mut self) {
        let (Some(host), Some(at)) = (self.host, self.hello_sent_at) else { return };
        if self.ready {
            self.hello_sent_at = None;
            return;
        }
        let waited = at.elapsed();
        if waited >= crate::REDIAL_AFTER_SILENT && !self.redial_asked {
            self.redial_asked = true;
            self.sender.redial_relayed(host);
        }
        if waited >= crate::HELLO_LIMIT {
            self.hello_sent_at = None;
            self.sender.disconnect(host);
        }
    }

    async fn on_transport(&mut self, ev: TransportEvent) {
        match ev {
            TransportEvent::PeerConnected(peer) => {
                if self.host.is_some() {
                    return;
                }
                self.host = Some(peer);
                // No password token here: a protected host replies with a Challenge.
                let hello = Message::Hello {
                    capabilities: crate::protocol::with_compat_gen(crate::protocol::CAP_TUNNEL_LOBBY
                        | crate::protocol::CAP_HOST_NOTICE
                        | crate::protocol::CAP_HOST_COSMETICS
                        | crate::protocol::CAP_ADDON_MSG
                        | crate::protocol::CAP_ADDON_DGRAM
                        | crate::protocol::CAP_MESH
                        | crate::protocol::CAP_GRAPH
                        | crate::protocol::CAP_VERSIONS
                        | crate::protocol::CAP_BANDWIDTH
                        | crate::protocol::CAP_HOST_GAME
                        | crate::protocol::CAP_COSMETIC_STYLES
                        | crate::protocol::CAP_RECEIVE_REPORT
                        | crate::protocol::CAP_BADGE_PARTS
                        | crate::protocol::CAP_BADGE_STYLES
                        | crate::protocol::CAP_BANNER_TINTS
                        | crate::protocol::CAP_AVATARS
                        | crate::protocol::CAP_RELAY_RULES
                        | crate::protocol::CAP_MEMBER_LEFT
                        | crate::protocol::CAP_ADDON_LIST
                        | crate::protocol::CAP_FLOW_CONTROL
                        | crate::protocol::CAP_HOST_AWAY
                        | crate::protocol::CAP_LOBBY_INFO),
                };
                let _ = self.send_ctl(&hello).await;
                self.hello_sent_at = Some(tokio::time::Instant::now());
                self.heard_bye = false;
                self.emit(StateEvent::PeerConnected(peer));
            }
            TransportEvent::PeerDisconnected(peer, reason) => {
                if self.host == Some(peer) {
                    // A full lobby's goodbye can lose the race with its close; the close says it too.
                    if !self.ready && !self.heard_bye && reason == crate::transport::FULL {
                        self.emit(StateEvent::Denied { reason: DeniedReason::Full });
                    }
                    self.host = None;
                    self.rebind = if reason == crate::transport::REDIAL { self.bound.clone() } else { HashMap::new() };
                    self.teardown(true);
                    self.emit(StateEvent::PeerDisconnected(peer, reason));
                } else if self.host.is_none() {
                    // A gate rejection carries a reason string; otherwise GNS reports "problem" when it couldn't reach
                    // the host at all (timeout/NAT/firewall/no relay).
                    let denied = if reason.contains("banned") {
                        DeniedReason::Banned
                    } else if reason.contains("invite only") {
                        DeniedReason::InviteOnly
                    } else if reason.contains("friends only") {
                        DeniedReason::FriendsOnly
                    } else if reason.contains("accountless") {
                        DeniedReason::NoAccountless
                    } else if reason.contains("problem") {
                        DeniedReason::Unreachable
                    } else {
                        DeniedReason::Refused
                    };
                    self.emit(StateEvent::Denied { reason: denied });
                }
            }
            TransportEvent::Message(peer, bytes) => {
                if self.host == Some(peer) {
                    self.last_heard = std::time::Instant::now();
                    self.redial_asked = false;
                    self.standby_asked = false;
                    if self.silent {
                        self.silent = false;
                        self.sender.host_quiet(false);
                        self.emit(StateEvent::HostSilent { secs: 0 });
                    }
                    self.on_message(bytes).await;
                }
            }
            TransportEvent::SessionBoundary | TransportEvent::Host(_) => {}
            TransportEvent::Receiving { peer, packets_per_sec, bytes_per_sec, quality, out_packets_per_sec, unacked_secs, undelivered_secs } => {
                let now = std::time::Instant::now();
                if now.duration_since(self.last_sample) > 2 * crate::SILENT_AFTER {
                    self.last_heard = now;
                }
                self.last_sample = now;
                // Shown as not answering while the link still waits out its timeout.
                if self.ready && self.host == Some(peer) && self.host_caps & crate::protocol::CAP_RECEIVE_REPORT != 0 {
                    let quiet = self.last_heard.elapsed();
                    if quiet >= crate::SILENT_AFTER {
                        if !self.silent {
                            self.sender.host_quiet(true);
                        }
                        self.silent = true;
                        self.emit(StateEvent::HostSilent { secs: quiet.as_secs() as u32 });
                    }
                    // Our data going unacknowledged, or the host saying our packets do not reach it, is
                    // the same route dead the other way.
                    self.watch_silence();
                    let deaf = unacked_secs.max(undelivered_secs) >= crate::REDIAL_AFTER_SILENT.as_secs() as u32;
                    if (quiet >= crate::REDIAL_AFTER_SILENT || deaf) && !self.redial_asked {
                        self.redial_asked = true;
                        self.sender.redial_relayed(peer);
                    }
                }
                self.report_receiving(peer, packets_per_sec, bytes_per_sec, quality, out_packets_per_sec).await
            }
        }
    }

    async fn on_core(&mut self, ev: CoreEvent) {
        match ev {
            CoreEvent::TcpAccepted { port, stream } => self.open_tcp(port, stream).await,
            CoreEvent::SessionClosed { peer, session } => {
                if self.sessions.remove(&session).is_some() {
                    self.emit(StateEvent::SessionClosed { peer, session });
                }
            }
            CoreEvent::BackendUnreachable { .. } => {}
        }
    }

    fn violation(&mut self, detail: &'static str) {
        if let Some(host) = self.host {
            self.emit(StateEvent::ProtocolViolation { peer: host, detail });
            self.sender.disconnect(host);
        }
    }

    async fn on_message(&mut self, bytes: Bytes) {
        let msg = match Message::decode(bytes) {
            Ok(msg) => msg,
            Err(_) => {
                self.violation("undecodable message");
                return;
            }
        };

        match msg {
            Message::HelloAck { capabilities } => {
                if self.ready {
                    self.violation("duplicate hello ack");
                    return;
                }
                let theirs = crate::protocol::compare_gen(capabilities);
                if theirs != std::cmp::Ordering::Equal {
                    let reason = if theirs == std::cmp::Ordering::Less { DeniedReason::HostOutdated } else { DeniedReason::Outdated };
                    self.emit(StateEvent::Denied { reason });
                    if let Some(host) = self.host {
                        self.sender.disconnect(host);
                    }
                    return;
                }
                self.ready = true;
                self.host_caps = capabilities;
                if let Some(host) = self.host {
                    self.emit(StateEvent::LinkCapabilities { peer: host, capabilities });
                }
                for (addon, to, data) in std::mem::take(&mut self.early_addon_msgs) {
                    if capabilities & crate::protocol::CAP_ADDON_MSG != 0 {
                        let _ = self.send_ctl(&Message::AddonMsg { addon, from: 0, to, data }).await;
                    }
                }
                // If the host carries roster + chat over the tunnel, send our display name so it can
                // list us; our own chat then flows over the tunnel too.
                if capabilities & crate::protocol::CAP_TUNNEL_LOBBY != 0 {
                    let name = crate::text::sanitize_name(&self.cfg.own_name);
                    let _ = self.send_ctl(&Message::Identify { name }).await;
                    // Tell the host our cosmetics so it carries them in the roster (a direct-joined
                    // peer is not a Steam-lobby member, so this is the path).
                    let c = self.cfg.own_cosmetics;
                    let _ = self.send_ctl(&Message::PeerCosmetics { flags: c.flags, since: c.since }).await;
                    if capabilities & crate::protocol::CAP_COSMETIC_STYLES != 0 {
                        let _ = self.send_ctl(&Message::PeerStyles { banner: c.banner, frame: c.frame, name: c.name }).await;
                    }
                    if capabilities & crate::protocol::CAP_BADGE_STYLES != 0 {
                        let _ = self.send_ctl(&Message::PeerBadge { badge: if capabilities & crate::protocol::CAP_BADGE_PARTS != 0 { c.badge } else { c.badge & 255 } }).await;
                    }
                    if capabilities & crate::protocol::CAP_BANNER_TINTS != 0 {
                        let _ = self.send_ctl(&Message::PeerBannerTint { tint: c.tint }).await;
                    }
                }
                if capabilities & crate::protocol::CAP_RELAY_RULES != 0 {
                    let _ = self.send_ctl(&Message::PeerRelayRule { rule: self.cfg.relay_rule }).await;
                }
                if capabilities & crate::protocol::CAP_VERSIONS != 0 && !self.cfg.own_version.is_empty() {
                    let version = crate::text::sanitize_name(&self.cfg.own_version);
                    let _ = self.send_ctl(&Message::Version { version }).await;
                }
                if capabilities & crate::protocol::CAP_ADDON_LIST != 0 {
                    let _ = self.send_ctl(&Message::Addons { list: self.cfg.own_addons.clone() }).await;
                }
                // Ask the host to pace its send to us, so our download stays under our cap.
                if capabilities & crate::protocol::CAP_BANDWIDTH != 0 && self.cfg.download_limit_kbps > 0 {
                    let kbps = self.cfg.download_limit_kbps;
                    let _ = self.send_ctl(&Message::CapSend { kbps }).await;
                }
                if let Some(host) = self.host {
                    self.emit(StateEvent::Ready(host));
                }
            }
            Message::Bye { reason } => {
                self.heard_bye = true;
                let ev = match reason {
                    ByeReason::BadPassword => StateEvent::PasswordRequired {
                        retry: !self.cfg.password.is_empty(),
                    },
                    ByeReason::Kicked => StateEvent::Denied { reason: DeniedReason::Kicked },
                    ByeReason::Banned => StateEvent::Denied { reason: DeniedReason::Banned },
                    ByeReason::Full => StateEvent::Denied { reason: DeniedReason::Full },
                    ByeReason::Outdated => StateEvent::Denied { reason: DeniedReason::Outdated },
                    ByeReason::HostOutdated => StateEvent::Denied { reason: DeniedReason::HostOutdated },
                    ByeReason::NeedsAddon => StateEvent::Denied { reason: DeniedReason::NeedsAddon },
                    ByeReason::TooManyTries => StateEvent::Denied { reason: DeniedReason::TooManyTries { secs: self.password_wait } },
                    _ => StateEvent::Denied { reason: DeniedReason::HostClosed },
                };
                self.emit(ev);
                if let Some(host) = self.host {
                    self.sender.disconnect(host);
                }
            }
            Message::Redirect { host } | Message::HostAway { host } if !self.ready => {
                if let Some(via) = self.host {
                    self.emit(StateEvent::Redirect { host, via, linked: matches!(msg, Message::Redirect { .. }) });
                    self.sender.disconnect(via);
                }
            }
            Message::Challenge { nonce } => {
                // A wrong password gets Bye{BadPassword} back, which prompts. The answer names the
                // host we dialed, so it is no use to whoever might be passing the challenge on.
                let Some(host) = self.host else { return };
                let response = crate::protocol::auth_proof(&self.cfg.password, nonce, host);
                let _ = self.send_ctl(&Message::AuthResponse { response }).await;
            }
            // A host of an older generation asks before it says its version: no answer it could read.
            Message::OldChallenge => {
                self.emit(StateEvent::Denied { reason: DeniedReason::HostOutdated });
                if let Some(host) = self.host {
                    self.sender.disconnect(host);
                }
            }
            // A datagram rides the first lane and can overtake the hello ack on the wire.
            Message::AddonDgram { .. } if !self.ready => {}
            _ if !self.ready => {
                eprintln!("porthole: the host sent {} before its hello ack", msg.kind());
                self.violation("message before hello ack");
            }
            Message::PortOffer { proto, port, label } => {
                // Sanitize the host-controlled label once at the source, so no consumer can be spoofed by terminal escapes.
                let label = crate::text::sanitize_name(&label);
                // Keyed per (proto, port): a game exposing the same number on tcp and udp is common, and keying
                // on port alone wrongly disconnected the host.
                if self.offers.contains_key(&(proto, port)) {
                    self.violation("duplicate port offer");
                    return;
                }
                // Ignore, don't disconnect: a malicious host could flood ~131k offers to exhaust fds or memory,
                // and disconnecting would break a legitimate large share.
                if self.offers.len() >= MAX_OFFERS {
                    if !std::mem::replace(&mut self.offers_over, true) {
                        eprintln!("porthole: automatic: the host shares more than {MAX_OFFERS} ports; the rest are not taken");
                    }
                    return;
                }
                self.offers.insert((proto, port), label.clone());
                self.emit(StateEvent::PortOffered { proto, port, label: label.clone() });
                if let Some(addr) = self.rebind.remove(&(proto, port)) {
                    self.bind_port(proto, port, Some(addr.port()), Some(addr.ip())).await;
                } else if self.auto_approves(proto, port) {
                    self.bind_port(proto, port, None, self.auto_bind(proto)).await;
                } else {
                    self.emit(StateEvent::ApprovalRequired { proto, port, label });
                }
            }
            Message::PortWithdraw { proto, port } => {
                self.unbind(proto, port).await;
                self.offers.remove(&(proto, port));
                self.approved.remove(&(proto, port));
                self.emit(StateEvent::PortWithdrawn { proto, port });
            }
            Message::TcpData { session, data } => {
                if let Some(tx) = self.sessions.get(&session).map(|e| e.inbound.clone()) {
                    self.deliver(tx, SessionMsg::Data(data));
                }
            }
            Message::TcpClose { session, .. } => {
                if let Some(tx) = self.sessions.get(&session).map(|e| e.inbound.clone()) {
                    self.deliver(tx, SessionMsg::Close);
                }
            }
            Message::TcpEof { session } => {
                if let Some(tx) = self.sessions.get(&session).map(|e| e.inbound.clone()) {
                    self.deliver(tx, SessionMsg::Eof);
                }
            }
            Message::TcpWindow { session, consumed } => {
                if let Some(window) = self.sessions.get(&session).and_then(|e| e.window.as_ref()) {
                    crate::session::window_consumed(window, consumed);
                }
            }
            Message::UdpData { session, port, data } => {
                if let Some(entry) = self.udp_ports.get(&port) {
                    let _ = entry.inbound.try_send((session, data));
                }
            }
            Message::Chat { from, text } => {
                let text = crate::text::sanitize_chat(&text);
                if !text.is_empty() {
                    self.emit(StateEvent::Chat { from, text });
                }
            }
            Message::Roster { members } => {
                // Host-relayed names are untrusted; sanitize each before the UI shows it. Cosmetics
                // pass through (the app maps flags to SUP_* bits); the designs come from the
                // companion message and are kept across rosters.
                let members = members
                    .into_iter()
                    .map(|(id, name, flags, since)| {
                        let (banner, frame, name_style) = self.styles.get(&id).copied().unwrap_or_default();
                        let badge = self.badges.get(&id).copied().unwrap_or_default();
                        let tint = self.tints.get(&id).copied().unwrap_or_default();
                        let cosmetics = crate::protocol::Cosmetics { flags, since, banner, frame, name: name_style, badge, tint };
                        (id, crate::text::sanitize_name(&name), cosmetics)
                    })
                    .collect();
                self.emit(StateEvent::Roster { members });
            }
            Message::MemberLeft { member, reason } => self.emit(StateEvent::MemberLeft { member, reason }),
            Message::ReceiveReport { in_pps, in_bps, quality, out_pps } => {
                if let Some(host) = self.host {
                    self.sender.peer_received(host, in_pps, in_bps, crate::protocol::quality_fraction(quality), out_pps);
                }
            }
            Message::CosmeticStyles { members } => {
                self.styles = members.iter().map(|(id, banner, frame, name)| (*id, (*banner, *frame, *name))).collect();
                self.emit(StateEvent::CosmeticStyles { members });
            }
            Message::BadgeStyles { members } => {
                self.badges = members.iter().copied().collect();
                self.emit(StateEvent::BadgeStyles { members });
            }
            Message::RelayRules { members } => self.emit(StateEvent::RelayRules { members }),
            Message::BannerTints { members } => {
                self.tints = members.iter().copied().collect();
                self.emit(StateEvent::BannerTints { members });
            }
            Message::Avatar { member, rgba } => self.emit(StateEvent::Avatar { member, rgba: rgba.to_vec() }),
            Message::HostNotice { code } => self.emit(StateEvent::HostNotice { code }),
            Message::HostCosmetics { flags, since } => {
                self.emit(StateEvent::HostCosmetics { flags, since })
            }
            Message::LobbyInfo(info) => self.emit(StateEvent::LobbyInfo(info)),
            Message::HostGame { name } => {
                self.emit(StateEvent::HostGame { name: crate::text::sanitize_name(&name) })
            }
            Message::AddonMsg { addon, from, data, .. } => {
                if crate::protocol::valid_addon_id(&addon) {
                    self.emit(StateEvent::AddonMsg { addon, from, data });
                }
            }
            Message::AddonDgram { addon, from, data, .. } => {
                if crate::protocol::valid_addon_id(&addon) {
                    let _ = self.dgrams.send(Dgram { addon, from, data });
                }
            }
            Message::Graph { links } => self.emit(StateEvent::Graph { links }),
            Message::Versions { members } => {
                // Host-relayed and self-reported; sanitized before the UI sees it.
                let members = members
                    .into_iter()
                    .map(|(id, version)| (id, crate::text::sanitize_name(&version)))
                    .filter(|(_, version)| !version.is_empty())
                    .collect();
                self.emit(StateEvent::Versions { members });
            }
            Message::MemberAddons { members } => {
                let members = members
                    .into_iter()
                    .map(|(id, list)| (id, list.chars().filter(|c| !c.is_control()).collect()))
                    .collect();
                self.emit(StateEvent::MemberAddons { members });
            }
            Message::PasswordWait { secs } => self.password_wait = secs,
            Message::CapSend { kbps } => {
                // The host asks us to pace our send to it (it is bounding its own download).
                if let Some(host) = self.host {
                    self.sender.set_send_cap(host, kbps);
                }
            }
            Message::Hello { .. }
            | Message::PortAccept { .. }
            | Message::PortReject { .. }
            | Message::TcpOpen { .. }
            // Peer -> host only; a host sending these back is not expected.
            | Message::AuthResponse { .. }
            | Message::PeerCosmetics { .. }
            | Message::PeerStyles { .. }
            | Message::PeerBadge { .. }
            | Message::PeerRelayRule { .. }
            | Message::PeerBannerTint { .. }
            | Message::Identify { .. }
            | Message::Routed { .. }
            | Message::LinkDown { .. }
            | Message::CapToward { .. }
            | Message::Introduce { .. }
            | Message::Invite { .. }
            | Message::Uninvite { .. }
            | Message::Vouch { .. }
            | Message::LinkReport { .. }
            | Message::Redirect { .. }
            | Message::HostAway { .. }
            | Message::Addons { .. }
            | Message::Version { .. } => self.violation("unexpected control message"),
        }
    }

    async fn send_ctl(&self, msg: &Message) -> Result<(), ()> {
        let Some(host) = self.host else { return Err(()) };
        let Ok(encoded) = msg.encode() else { return Err(()) };
        self.ctl_tx.try_send((host, encoded)).map_err(|_| ())
    }

    /// Our receive rate from the host, for its rate control, once it has asked for the report.
    async fn report_receiving(&self, peer: PeerId, packets_per_sec: u32, bytes_per_sec: u32, quality: f32, out_packets_per_sec: u32) {
        if Some(peer) == self.host && self.host_caps & crate::protocol::CAP_RECEIVE_REPORT != 0 {
            let report = Message::ReceiveReport {
                in_pps: packets_per_sec,
                in_bps: bytes_per_sec,
                quality: crate::protocol::quality_byte(quality),
                out_pps: out_packets_per_sec,
            };
            let _ = self.send_ctl(&report).await;
        }
    }


    /// from = 0; the host stamps the true sender. No-op over a non-tunnel-lobby host.
    async fn send_chat(&self, text: String) {
        if self.host_caps & crate::protocol::CAP_TUNNEL_LOBBY == 0 {
            return;
        }
        let text = crate::text::sanitize_chat(&text);
        if !text.is_empty() {
            let _ = self.send_ctl(&Message::Chat { from: 0, text }).await;
        }
    }

    /// No-op over a non-tunnel-lobby host (the Steam path applies there).
    async fn set_own_cosmetics(&mut self, cosmetics: crate::protocol::Cosmetics) {
        self.cfg.own_cosmetics = cosmetics;
        if !self.ready {
            return;
        }
        if self.host_caps & crate::protocol::CAP_TUNNEL_LOBBY != 0 {
            let msg = Message::PeerCosmetics { flags: cosmetics.flags, since: cosmetics.since };
            let _ = self.send_ctl(&msg).await;
        }
        if self.host_caps & crate::protocol::CAP_COSMETIC_STYLES != 0 {
            let msg = Message::PeerStyles { banner: cosmetics.banner, frame: cosmetics.frame, name: cosmetics.name };
            let _ = self.send_ctl(&msg).await;
        }
        if self.host_caps & crate::protocol::CAP_BADGE_STYLES != 0 {
            let _ = self.send_ctl(&Message::PeerBadge { badge: if self.host_caps & crate::protocol::CAP_BADGE_PARTS != 0 { cosmetics.badge } else { cosmetics.badge & 255 } }).await;
        }
        if self.host_caps & crate::protocol::CAP_BANNER_TINTS != 0 {
            let _ = self.send_ctl(&Message::PeerBannerTint { tint: cosmetics.tint }).await;
        }
    }

    /// Sent even for 0, so lifting the cap live is honoured.
    async fn set_download_limit(&mut self, kbps: u32) {
        self.cfg.download_limit_kbps = kbps;
        if self.ready && self.host_caps & crate::protocol::CAP_BANDWIDTH != 0 {
            let _ = self.send_ctl(&Message::CapSend { kbps }).await;
        }
    }

    async fn bind_port(
        &mut self,
        proto: PortProto,
        port: u16,
        local_port: Option<u16>,
        bind: Option<IpAddr>,
    ) {
        // The offer is kept until the host withdraws it, so it can be approved, revoked, and
        // approved again.
        if !self.offers.contains_key(&(proto, port)) {
            return;
        }
        let first_approve = !self.approved.contains(&(proto, port));
        let local = local_port
            .or_else(|| self.cfg.remap.get(&port).copied())
            .unwrap_or(port);
        // With no explicit choice and "auto-broadcast but unsure", probe this exact UDP port now (still free).
        let addr = match bind {
            Some(a) => a,
            None if self.cfg.broadcast_probe_addr.is_some() => {
                let bcast = self.cfg.broadcast_probe_addr.expect("checked is_some");
                // TCP has no broadcast, so test that it binds on all interfaces: a mixed UDP+TCP game needs its
                // TCP port on the LAN too.
                let expose = match proto {
                    PortProto::Udp => probe_broadcast_port(bcast, local).await,
                    PortProto::Tcp => tcp_bindable(local).await,
                };
                if expose {
                    IpAddr::from(std::net::Ipv4Addr::UNSPECIFIED)
                } else {
                    self.cfg.bind_addr
                }
            }
            None => self.cfg.bind_addr,
        };
        self.unbind(proto, port).await;
        // The OS can lag releasing the port after unbind, so a rebind hits AddrInUse; retry with backoff.
        let mut bound = self.bind_once(proto, port, local, addr).await;
        let mut tries = 0;
        while tries < BIND_RETRIES
            && matches!(&bound, Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
        {
            tries += 1;
            tokio::time::sleep(std::time::Duration::from_millis(BIND_RETRY_MS)).await;
            bound = self.bind_once(proto, port, local, addr).await;
        }
        // Binding 0.0.0.0 collides with an app already holding the port (a game launched before joining):
        // drop broadcast and bind the base address, still free when the game bound a specific interface.
        let mut broadcast_fell_back = false;
        if addr.is_unspecified()
            && self.cfg.bind_addr != addr
            && matches!(&bound, Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
        {
            let base = self.cfg.bind_addr;
            let mut retry = self.bind_once(proto, port, local, base).await;
            let mut t = 0;
            while t < BIND_RETRIES
                && matches!(&retry, Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
            {
                t += 1;
                tokio::time::sleep(std::time::Duration::from_millis(BIND_RETRY_MS)).await;
                retry = self.bind_once(proto, port, local, base).await;
            }
            broadcast_fell_back = retry.is_ok();
            bound = retry;
        }
        match bound {
            Ok(local_addr) => {
                if first_approve {
                    self.approved.insert((proto, port));
                    let _ = self.send_ctl(&Message::PortAccept { proto, port }).await;
                }
                self.bound.insert((proto, port), local_addr);
                self.emit(StateEvent::PortReady { proto, port, local: local_addr });
                if broadcast_fell_back {
                    self.emit(StateEvent::PortBroadcastFallback { proto, port });
                }
            }
            // Keep the port known so the app can retry on a different local port.
            Err(e) => self.emit(StateEvent::PortBindFailed { proto, port, reason: bind_error(&e) }),
        }
    }

    /// Turning it on binds every offer still awaiting approval.
    async fn set_auto_approve(&mut self, on: bool, ports: HashSet<(PortProto, u16)>) {
        self.cfg.auto_approve = on;
        self.cfg.auto_approve_ports = ports;
        if !on {
            return;
        }
        let pending: Vec<(PortProto, u16)> = self
            .offers
            .keys()
            .copied()
            .filter(|k| !self.approved.contains(k) && self.auto_approves(k.0, k.1))
            .collect();
        for (proto, port) in pending {
            self.bind_port(proto, port, None, self.auto_bind(proto)).await;
        }
    }

    fn auto_approves(&self, proto: PortProto, port: u16) -> bool {
        self.cfg.auto_approve
            && (self.cfg.auto_approve_ports.is_empty()
                || self.cfg.auto_approve_ports.contains(&(proto, port)))
    }

    fn auto_bind(&self, _proto: PortProto) -> Option<IpAddr> {
        // A mixed UDP+TCP game needs BOTH on the LAN, so TCP isn't left on loopback. None falls through
        // to the per-port decision in bind_port.
        self.cfg.broadcast_bind
    }

    async fn reject_port(&mut self, proto: PortProto, port: u16) {
        let was_offer = self.offers.remove(&(proto, port)).is_some();
        let was_approved = self.approved.remove(&(proto, port));
        if was_offer || was_approved {
            self.unbind(proto, port).await;
            let msg = Message::PortReject { proto, port, reason: RejectReason::Declined };
            let _ = self.send_ctl(&msg).await;
        }
    }

    async fn revoke_port(&mut self, proto: PortProto, port: u16) {
        if !self.approved.remove(&(proto, port)) {
            return;
        }
        self.unbind(proto, port).await;
        let msg = Message::PortReject { proto, port, reason: RejectReason::Declined };
        let _ = self.send_ctl(&msg).await;
        if let Some(label) = self.offers.get(&(proto, port)).cloned() {
            self.emit(StateEvent::ApprovalRequired { proto, port, label });
        }
    }

    async fn unbind(&mut self, proto: PortProto, port: u16) {
        self.bound.remove(&(proto, port));
        match proto {
            PortProto::Tcp => {
                if let Some(task) = self.accept_tasks.remove(&port) {
                    // Abort and wait for the listener to drop its socket, so a rebind of the same
                    // port does not race it into AddrInUse.
                    task.abort();
                    let _ = task.await;
                }
                // Live sessions too, not just the listener; dropping each inbound sender sends the host a TcpClose.
                let mut closed = Vec::new();
                self.sessions.retain(|sid, s| {
                    if s.port == port {
                        closed.push(*sid);
                        false
                    } else {
                        true
                    }
                });
                // The session task also posts SessionClosed, but on_core then finds nothing; emit here so each
                // session is reported once.
                if let Some(host) = self.host {
                    for session in closed {
                        self.emit(StateEvent::SessionClosed { peer: host, session });
                    }
                }
            }
            PortProto::Udp => {
                // Drop (don't abort) so the task emits SessionClosed, then WAIT for it to drop the socket: a rebind
                // reuses the port right after, and binding while the old socket lived raced into AddrInUse.
                if let Some(entry) = self.udp_ports.remove(&port) {
                    drop(entry.inbound);
                    let _ = entry.task.await;
                }
            }
        }
    }

    async fn bind_once(
        &mut self,
        proto: PortProto,
        port: u16,
        local: u16,
        addr: IpAddr,
    ) -> Result<std::net::SocketAddr, std::io::Error> {
        match proto {
            PortProto::Tcp => self.bind_tcp(port, local, addr).await,
            PortProto::Udp => self.bind_udp(port, local, addr).await,
        }
    }

    async fn bind_tcp(
        &mut self,
        port: u16,
        local: u16,
        addr: IpAddr,
    ) -> Result<std::net::SocketAddr, std::io::Error> {
        let listener = TcpListener::bind((addr, local)).await?;
        let local_addr = listener.local_addr()?;
        let core_tx = self.core_tx.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                if core_tx.send(CoreEvent::TcpAccepted { port, stream }).await.is_err() {
                    return;
                }
            }
        });
        self.accept_tasks.insert(port, task);
        Ok(local_addr)
    }

    async fn bind_udp(
        &mut self,
        port: u16,
        local: u16,
        addr: IpAddr,
    ) -> Result<std::net::SocketAddr, std::io::Error> {
        let Some(host) = self.host else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "no host"));
        };
        let sock = match take_held_udp(addr, local) {
            Some(sock) => sock,
            None => UdpSocket::bind((addr, local)).await?,
        };
        let sock = Arc::new(sock);
        let local_addr = sock.local_addr()?;
        let (in_tx, in_rx) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(run_peer_udp_port(PeerUdpPort {
            sock: sock.clone(),
            host,
            port,
            sender: self.sender.clone(),
            sid_alloc: self.sid_alloc.clone(),
            inbound: in_rx,
            state: self.state.clone(),
            stats: self.stats.clone(),
            udp_timeout: self.cfg.udp_timeout,
        }));
        self.udp_ports.insert(port, UdpPortEntry { inbound: in_tx, task, sock });
        Ok(local_addr)
    }

    async fn open_tcp(&mut self, port: u16, stream: TcpStream) {
        let Some(host) = self.host else { return };
        let session = self.sid_alloc.fetch_add(1, Ordering::Relaxed);
        let Ok(open) = (Message::TcpOpen { session, port }).encode() else { return };
        let (in_tx, in_rx) = mpsc::channel(SESSION_QUEUE);
        let (window, window_rx) = crate::session::flow_window(self.host_caps);
        let ctx = SessionCtx {
            peer: host,
            session,
            sender: self.sender.clone(),
            stats: self.stats.clone(),
            write_stall: self.cfg.write_stall,
            window: window_rx,
        };
        let core_tx = self.core_tx.clone();
        // The open goes from the session's own task, ahead of its data on the same stream, so
        // waiting for room on the lane never holds up the core.
        tokio::spawn(async move {
            if crate::transport::send_reliable_on(ctx.sender.as_ref(), host, open, session).await.is_ok() {
                run_tcp_session(stream, in_rx, ctx).await;
            }
            let _ = core_tx.send(CoreEvent::SessionClosed { peer: host, session }).await;
        });
        self.sessions.insert(session, TcpSessionEntry { inbound: in_tx, port, window });
        self.emit(StateEvent::SessionOpened {
            peer: host,
            session,
            proto: PortProto::Tcp,
            port,
        });
    }
}

/// A subnet-directed broadcast to (bcast, port) must land on our own socket.
async fn probe_broadcast_port(bcast: std::net::Ipv4Addr, port: u16) -> bool {
    use std::net::{Ipv4Addr, SocketAddr};
    use tokio::net::UdpSocket;

    let Ok(rx) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await else { return false };
    let Ok(tx) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else { return false };
    if tx.set_broadcast(true).is_err() {
        return false;
    }
    let mut token = *b"porthole-bcast-test\0\0";
    token[19..].copy_from_slice(&port.to_be_bytes());
    let dst = SocketAddr::from((bcast, port));
    let mut buf = [0u8; 64];
    for _ in 0..3 {
        if tx.send_to(&token, dst).await.is_err() {
            return false;
        }
        // Match our exact token so an unrelated broadcaster on a game-like port is not a false pass.
        match tokio::time::timeout(Duration::from_millis(80), rx.recv_from(&mut buf)).await {
            Ok(Ok((n, _))) if buf.get(..n) == Some(&token[..]) => return true,
            _ => {}
        }
    }
    false
}

/// TCP has no broadcast to probe, so bindability on 0.0.0.0 is the check.
async fn tcp_bindable(port: u16) -> bool {
    tokio::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).await.is_ok()
}

fn bind_error(e: &std::io::Error) -> BindError {
    match e.kind() {
        std::io::ErrorKind::AddrInUse => BindError::PortInUse,
        std::io::ErrorKind::PermissionDenied => BindError::PermissionDenied,
        std::io::ErrorKind::AddrNotAvailable => BindError::AddrNotAvailable,
        _ => BindError::Other(e.to_string()),
    }
}
