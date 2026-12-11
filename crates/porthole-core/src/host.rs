use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::timeout;

use crate::events::{Asked, Dgram, StateEvent, Stats, DGRAM_QUEUE, FRAME_QUEUE};
use crate::protocol::{self, CloseReason, Message, PortProto};
use crate::session::{msg_bytes, 
    CoreEvent, SESSION_QUEUE, SessionCtx, SessionMsg, run_host_udp_session, run_tcp_session,
};
use crate::transport::{send_frame, Delivery, PeerId, SendError, TransportEvent, TransportSender};

/// Per-peer ceiling on inbound TCP held while its backend isn't draining: one slow backend must
/// not stall the shared transport for everyone, nor buffer without bound.
const PEER_STALL_MAX_BYTES: usize = 16 * 1024 * 1024;
const PRE_HELLO_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// A peer that stops reading while flooding control-triggering messages could spawn one detached
/// task per message.
const MAX_CTL_RETRIES: usize = 256;

#[derive(Debug, Clone)]
pub struct Backend {
    pub proto: PortProto,
    pub host: String,
    pub port: u16,
    pub exposed_port: u16,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub backends: Vec<Backend>,
    pub max_peers: usize,
    pub max_sessions_per_peer: usize,
    pub connect_timeout: Duration,
    pub write_stall: Duration,
    pub udp_timeout: Duration,
    pub password: String,
    /// A second credential (from a share code) that satisfies the password challenge; only meaningful
    /// alongside a password.
    pub access_token: String,
    /// How wrong passwords are limited.
    pub limits: crate::Limits,
    pub own_id: PeerId,
    pub own_name: String,
    pub own_version: String,
    /// "name@version,...": the addons this host runs.
    pub own_addons: String,
    /// Each capable peer is asked to pace its send to us; see protocol::CAP_BANDWIDTH.
    pub download_limit_kbps: u32,
    /// Sent over the tunnel so a player shows "Playing X" without a Steam lobby (headless host).
    pub game: String,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            backends: Vec::new(),
            max_peers: 8,
            max_sessions_per_peer: 256,
            connect_timeout: Duration::from_secs(10),
            write_stall: crate::DEFAULT_WRITE_STALL,
            udp_timeout: Duration::from_secs(120),
            password: String::new(),
            access_token: String::new(),
            limits: Default::default(),
            own_id: 0,
            own_name: String::new(),
            own_version: String::new(),
            own_addons: String::new(),
            download_limit_kbps: 0,
            game: String::new(),
        }
    }
}

enum Cmd {
    /// ack fires once every peer has been sent Bye, so transport teardown can wait for them to be queued.
    Shutdown { ack: Option<oneshot::Sender<()>> },
    Kick { peer: PeerId, why: protocol::ByeReason },
    AddBackend(Backend),
    RepointBackend(Backend),
    RemoveBackend { proto: PortProto, port: u16 },
    SetPassword(String),
    SetMaxPeers(usize),
    SetAccessToken(String),
    Chat(String),
    SetOwnCosmetics(protocol::Cosmetics),
    SetLobbyInfo(protocol::LobbyInfo),
    SetOwnName(String),
    SetAvatar { member: PeerId, rgba: Vec<u8> },
    SetRelayRule(u8),
    SetDownloadLimit(u32),
    AddonMsg { addon: String, to: PeerId, data: Bytes },
    ReportLinks(Vec<protocol::Link>),
}

/// High enough for state syncs, low enough that one peer can't flood everyone's upload.
const ADDON_MSG_PER_SEC: u64 = 30;
/// One member's messages that the host passes to everyone: past these, the surplus is dropped so
/// its flood cannot fill everyone else's control lane.
const PROFILE_PER_SEC: u64 = 4;
const AVATARS_KEPT: usize = 256;
const CHAT_PER_SEC: u64 = 10;

/// Above any relay's rate, so it only catches a runaway. A direct link can run well past this,
/// so it is a token bucket, not a per-window cutoff: a burst spends down its own banked tokens
/// without starving the small, latency-sensitive frames (game traffic, ARP) sent right after it.
const ADDON_DGRAM_BYTES_PER_SEC: u64 = 8 << 20;
/// Frames for everyone fan out to every member, so they get a budget of their own.
const ADDON_BCAST_PER_SEC: u64 = 200;


pub struct HostHandle {
    cmd: mpsc::Sender<Cmd>,
    frames: mpsc::Sender<(String, PeerId, Bytes)>,
    state: broadcast::Sender<StateEvent>,
    dgrams: broadcast::Sender<Dgram>,
    stats: Arc<Stats>,
}

impl HostHandle {
    pub fn subscribe(&self) -> broadcast::Receiver<StateEvent> {
        self.state.subscribe()
    }

    pub fn subscribe_dgrams(&self) -> broadcast::Receiver<Dgram> {
        self.dgrams.subscribe()
    }

    pub fn stats(&self) -> Arc<Stats> {
        self.stats.clone()
    }

    pub async fn shutdown(&self) {
        let (ack, done) = oneshot::channel();
        if self.cmd.send(Cmd::Shutdown { ack: Some(ack) }).await.is_ok() {
            // Wait briefly for each peer's Bye to be queued, so peers don't treat the drop as a blip. Bounded
            // so a wedged core can't hang the stop.
            let _ = timeout(Duration::from_millis(500), done).await;
        }
    }

    pub async fn kick(&self, peer: PeerId) {
        let _ = self.cmd.send(Cmd::Kick { peer, why: protocol::ByeReason::Kicked }).await;
    }

    pub async fn ban(&self, peer: PeerId) {
        let _ = self.cmd.send(Cmd::Kick { peer, why: protocol::ByeReason::Banned }).await;
    }

    /// The host's Porthole removing a player by itself, for an addon the lobby needs.
    pub async fn remove_for_addon(&self, peer: PeerId) {
        let _ = self.cmd.send(Cmd::Kick { peer, why: protocol::ByeReason::NeedsAddon }).await;
    }

    pub async fn add_backend(&self, backend: Backend) {
        let _ = self.cmd.send(Cmd::AddBackend(backend)).await;
    }

    /// Without re-offering, so a peer keeps its approval; the peer never sees the backend address.
    pub async fn repoint_backend(&self, backend: Backend) {
        let _ = self.cmd.send(Cmd::RepointBackend(backend)).await;
    }

    pub async fn remove_backend(&self, proto: PortProto, port: u16) {
        let _ = self.cmd.send(Cmd::RemoveBackend { proto, port }).await;
    }

    pub async fn set_password(&self, password: String) {
        let _ = self.cmd.send(Cmd::SetPassword(password)).await;
    }

    /// Players already in stay; only those who come later are refused.
    pub async fn set_max_peers(&self, max_peers: usize) {
        let _ = self.cmd.send(Cmd::SetMaxPeers(max_peers)).await;
    }

    /// Empty clears it, revoking handed-out codes.
    pub async fn set_access_token(&self, token: String) {
        let _ = self.cmd.send(Cmd::SetAccessToken(token)).await;
    }

    /// Pushed to every capable peer over the tunnel.
    pub async fn set_own_cosmetics(&self, cosmetics: protocol::Cosmetics) {
        let _ = self.cmd.send(Cmd::SetOwnCosmetics(cosmetics)).await;
    }

    /// Told to every capable player now and to each one that joins later.
    pub async fn set_lobby_info(&self, info: protocol::LobbyInfo) {
        let _ = self.cmd.send(Cmd::SetLobbyInfo(info)).await;
    }

    pub async fn set_relay_rule(&self, rule: u8) {
        let _ = self.cmd.send(Cmd::SetRelayRule(rule)).await;
    }

    pub async fn set_avatar(&self, member: PeerId, rgba: Vec<u8>) {
        let _ = self.cmd.send(Cmd::SetAvatar { member, rgba }).await;
    }

    pub async fn set_own_name(&self, name: String) {
        let _ = self.cmd.send(Cmd::SetOwnName(name)).await;
    }

    /// Every capable peer is asked to pace its send to us.
    pub async fn set_download_limit(&self, kbps: u32) {
        let _ = self.cmd.send(Cmd::SetDownloadLimit(kbps)).await;
    }

    pub async fn send_chat(&self, text: String) {
        let _ = self.cmd.send(Cmd::Chat(text)).await;
    }

    /// to = 0 fans out to every capable peer. Oversize data is dropped.
    pub async fn send_addon_msg(&self, addon: String, to: PeerId, data: Bytes) {
        let _ = self.cmd.send(Cmd::AddonMsg { addon, to, data }).await;
    }

    /// Never waits: a frame the core cannot take right now is dropped, as a datagram may be.
    pub fn send_addon_dgram(&self, addon: String, to: PeerId, data: Bytes) {
        let _ = self.frames.try_send((addon, to, data));
    }

    pub async fn report_links(&self, links: Vec<protocol::Link>) {
        let _ = self.cmd.send(Cmd::ReportLinks(links)).await;
    }
}

#[derive(Default)]
struct PeerState {
    /// protocol::RELAY_*.
    relay_rule: u8,
    last_heard: Option<std::time::Instant>,
    silent: bool,
    /// How long our data to it has gone unacknowledged, from the last link sample.
    unacked_secs: u32,
    addon_window: Option<(std::time::Instant, u64)>,
    /// Name, version and addon list changes, each of which the host republishes to everyone.
    profile_window: Option<(std::time::Instant, u64)>,
    chat_window: Option<(std::time::Instant, u64)>,
    dgram_tokens: Option<(std::time::Instant, f64)>,
    bcast_window: Option<(std::time::Instant, u64)>,
    hello: bool,
    /// A link that never finishes the hello frees its slot after HELLO_LIMIT.
    connected_at: Option<tokio::time::Instant>,
    sessions: HashMap<u32, SessionEntry>,
    stalled_bytes: usize,
    caps: u32,
    /// Display-only; the SteamID (map key) is the authority.
    name: Option<String>,
    /// Carried in the roster so a direct-joined peer's badge reaches everyone.
    cosmetics: protocol::Cosmetics,
    version: Option<String>,
    addons: Option<String>,
    challenge: Option<u64>,
    avatars_sent: HashSet<PeerId>,
}

struct SessionEntry {
    inbound: mpsc::Sender<SessionMsg>,
    proto: PortProto,
    port: u16,
    window: Option<tokio::sync::watch::Sender<u64>>,
}

type CtlWaiting = Arc<std::sync::Mutex<HashMap<(PeerId, u32), VecDeque<Bytes>>>>;

/// Sends one player's waiting control messages for a stream, oldest first, and ends with the queue.
async fn send_waiting(sender: Arc<dyn TransportSender>, waiting: CtlWaiting, peer: PeerId, stream: u32) {
    loop {
        let next = {
            let mut waiting = waiting.lock().unwrap_or_else(|e| e.into_inner());
            match waiting.get(&(peer, stream)).and_then(|q| q.front().cloned()) {
                Some(next) => next,
                None => {
                    waiting.remove(&(peer, stream));
                    return;
                }
            }
        };
        let sent = crate::transport::send_reliable_on(sender.as_ref(), peer, next, stream).await;
        let mut waiting = waiting.lock().unwrap_or_else(|e| e.into_inner());
        if sent.is_err() {
            waiting.remove(&(peer, stream));
            return;
        }
        if let Some(queue) = waiting.get_mut(&(peer, stream)) {
            queue.pop_front();
        }
    }
}

struct StalledSend {
    peer: PeerId,
    tx: mpsc::Sender<SessionMsg>,
    msg: SessionMsg,
}


pub struct HostCore {
    cfg: HostConfig,
    sender: Arc<dyn TransportSender>,
    transport_events: mpsc::Receiver<TransportEvent>,
    state: broadcast::Sender<StateEvent>,
    dgrams: broadcast::Sender<Dgram>,
    stats: Arc<Stats>,
    cmd_rx: mpsc::Receiver<Cmd>,
    frames_rx: mpsc::Receiver<(String, PeerId, Bytes)>,
    core_tx: mpsc::Sender<CoreEvent>,
    core_rx: mpsc::Receiver<CoreEvent>,
    peers: HashMap<PeerId, PeerState>,
    /// Arrival order. The run loop drains the shared transport for every peer and only waits on the
    /// stalled writer, so one slow backend never blocks the rest.
    stalled: VecDeque<StalledSend>,
    /// Control messages waiting for room, per player and stream, sent in the order they were made:
    /// a later one never overtakes an earlier one. Capped at MAX_CTL_RETRIES each.
    ctl_waiting: CtlWaiting,
    own_cosmetics: protocol::Cosmetics,
    avatars: HashMap<PeerId, Bytes>,
    /// Let in this session: back after a drop, they skip the password and the lobby's gate, even
    /// if either changed since. A kick, a ban or leaving on purpose forgets them.
    remembered: HashSet<PeerId>,
    /// When a remembered player's link went, for the day they are no longer taken back unasked.
    dropped_at: HashMap<PeerId, std::time::Instant>,
    tries: crate::tries::Tries,
    held_backends: crate::session::HeldBackends,
    own_relay_rule: u8,
    lobby_info: Option<protocol::LobbyInfo>,
    own_links: Vec<protocol::Link>,
    link_reports: HashMap<PeerId, Vec<protocol::Link>>,
    /// Each connection gets a distinct, hard-to-predict nonce, so a captured response can't be replayed.
    nonce_seed: u64,
    nonce_ctr: u64,
}

impl HostCore {
    pub fn new(
        sender: Arc<dyn TransportSender>,
        transport_events: mpsc::Receiver<TransportEvent>,
        cfg: HostConfig,
    ) -> (HostCore, HostHandle) {
        let (state, _) = broadcast::channel(256);
        let (dgrams, _) = broadcast::channel(DGRAM_QUEUE);
        let (cmd_tx, cmd_rx) = mpsc::channel(16);
        let (frames_tx, frames_rx) = mpsc::channel(FRAME_QUEUE);
        let (core_tx, core_rx) = mpsc::channel(256);
        let stats = Arc::new(Stats::default());
        let cfg = HostConfig { password: protocol::password_text(&cfg.password), ..cfg };
        let tries = crate::tries::Tries::new(cfg.limits);
        let core = HostCore {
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
            peers: HashMap::new(),
            stalled: VecDeque::new(),
            ctl_waiting: Default::default(),
            own_cosmetics: protocol::Cosmetics::default(),
            avatars: HashMap::new(),
            remembered: HashSet::new(),
            dropped_at: HashMap::new(),
            tries,
            held_backends: Default::default(),
            own_relay_rule: protocol::RELAY_OFF,
            lobby_info: None,
            own_links: Vec::new(),
            link_reports: HashMap::new(),
            // Seed from the wall clock so nonces are not predictable across restarts.
            nonce_seed: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9e3779b97f4a7c15),
            nonce_ctr: 0,
        };
        (core, HostHandle { cmd: cmd_tx, frames: frames_tx, state, dgrams, stats })
    }

    pub async fn run(mut self) {
        // The roster, not Steam lobby membership, is the source of truth, so a peer still in the
        // handshake is never announced as joined.
        self.broadcast_roster();
        let mut census = tokio::time::interval(crate::census::EVERY);
        let mut stall_tick = tokio::time::interval(Duration::from_millis(25));
        loop {
            // Clone the oldest stalled sender so the reserve future below borrows a local, not self,
            // and doesn't conflict with the other select branches.
            let front_tx = self.stalled.front().map(|s| s.tx.clone());
            tokio::select! {
                _ = census.tick() => {
                    self.publish_census();
                    self.drop_stalled_hellos();
                }
                Some(ev) = self.core_rx.recv() => self.on_core(ev),
                frame = self.frames_rx.recv() => match frame {
                    Some((addon, to, data)) => self.route_addon_dgram(self.cfg.own_id, addon, to, data),
                    None => break,
                },
                cmd = self.cmd_rx.recv() => match cmd {
                    None => break,
                    Some(Cmd::Shutdown { ack }) => {
                        self.goodbye();
                        if let Some(ack) = ack {
                            let _ = ack.send(());
                        }
                        break;
                    }
                    Some(Cmd::Kick { peer, why }) => self.kick_peer(peer, why).await,
                    Some(Cmd::AddBackend(backend)) => self.add_backend(backend).await,
                    Some(Cmd::RepointBackend(backend)) => self.repoint_backend(backend).await,
                    Some(Cmd::RemoveBackend { proto, port }) => {
                        self.remove_backend(proto, port).await
                    }
                    Some(Cmd::SetMaxPeers(max_peers)) => self.cfg.max_peers = max_peers,
                    Some(Cmd::SetPassword(password)) => {
                        let password = protocol::password_text(&password);
                        // A new password is for everyone who comes in from now on, players seen
                        // before included: nobody is let back in on the strength of the old one.
                        if password != self.cfg.password {
                            self.remembered.clear();
                            self.dropped_at.clear();
                            // Misses against the old password say nothing about the new one.
                            self.tries = crate::tries::Tries::new(self.cfg.limits);
                        }
                        self.cfg.password = password;
                    }
                    Some(Cmd::SetAccessToken(token)) => self.cfg.access_token = token,
                    Some(Cmd::Chat(text)) => self.host_chat(text),
                    Some(Cmd::SetOwnCosmetics(cosmetics)) => self.set_own_cosmetics(cosmetics),
                    Some(Cmd::SetLobbyInfo(info)) => self.set_lobby_info(info),
                    Some(Cmd::SetRelayRule(rule)) => {
                        if self.own_relay_rule != rule {
                            self.own_relay_rule = rule;
                            self.broadcast_relay_rules();
                        }
                    }
                    Some(Cmd::SetAvatar { member, rgba }) => {
                        if rgba.len() <= protocol::MAX_AVATAR_BYTES && !rgba.is_empty() {
                            // Kept past a leave for a quick return, but a day-long public lobby's visitors are not.
                            if self.avatars.len() >= AVATARS_KEPT {
                                let peers = &self.peers;
                                self.avatars.retain(|id, _| peers.contains_key(id));
                            }
                            self.avatars.insert(member, Bytes::from(rgba));
                            for state in self.peers.values_mut() {
                                state.avatars_sent.remove(&member);
                            }
                            self.send_avatars();
                        }
                    }
                    Some(Cmd::SetOwnName(name)) => {
                        self.cfg.own_name = name;
                        self.broadcast_roster();
                    }
                    Some(Cmd::SetDownloadLimit(kbps)) => self.set_download_limit(kbps),
                    Some(Cmd::AddonMsg { addon, to, data }) => {
                        self.route_addon_msg(self.cfg.own_id, addon, to, data)
                    }
                    Some(Cmd::ReportLinks(links)) => {
                        if self.own_links != links {
                            self.own_links = links;
                            self.broadcast_graph();
                        }
                    }
                },
                // Flush the one oldest stalled message once its channel has room; the transport
                // branch keeps draining meanwhile, so one slow backend never holds up other peers.
                res = async { front_tx.as_ref().unwrap().reserve().await }, if front_tx.is_some() => {
                    // A peer drop may have cleared the front while we waited; only act if the
                    // reserved channel is still at the front, else drop the permit and re-evaluate.
                    let still_front = self
                        .stalled
                        .front()
                        .is_some_and(|s| s.tx.same_channel(front_tx.as_ref().unwrap()));
                    match res {
                        Ok(permit) if still_front => {
                            if let Some(s) = self.pop_stalled_front() {
                                permit.send(s.msg);
                            }
                        }
                        Err(_) if still_front => {
                            self.pop_stalled_front();
                        }
                        _ => {}
                    }
                }
                // The arm above waits on the oldest entry only; the rest must not wait behind one
                // stuck connection.
                _ = stall_tick.tick(), if self.stalled.len() > 1 => self.flush_stalled_behind(),
                ev = self.transport_events.recv() => match ev {
                    Some(ev) => self.on_transport(ev).await,
                    None => break,
                },
            }
        }
        crate::census::clear("core.host.");
    }

    fn publish_census(&self) {
        crate::census::publish(&[
            ("core.host.peers", self.peers.len()),
            ("core.host.sessions", self.peers.values().map(|p| p.sessions.len()).sum()),
            ("core.host.stalled_bytes", self.peers.values().map(|p| p.stalled_bytes).sum()),
            ("core.host.stalled", self.stalled.len()),
            ("core.host.avatars", self.avatars.len()),
            ("core.host.password_tries", self.tries.tracked()),
            ("core.host.avatar_bytes", self.avatars.values().map(|a| a.len()).sum()),
            ("core.host.link_reports", self.link_reports.len()),
        ]);
        crate::census::describe("core.host", self.describe());
    }

    /// What the host holds for each player, for a snapshot. No names: an id is masked there.
    fn describe(&self) -> String {
        use std::fmt::Write;
        let mut out = format!(
            "{} ports served, password {}, {} of {} players, {} sends waiting on a slow player\n",
            self.cfg.backends.len(),
            if self.cfg.password.is_empty() { "off" } else { "on" },
            self.peers.len(),
            self.cfg.max_peers,
            self.stalled.len(),
        );
        let mut ids: Vec<&PeerId> = self.peers.keys().collect();
        ids.sort();
        for id in ids {
            let p = &self.peers[id];
            let mut ports: std::collections::BTreeMap<(u8, u16), usize> = Default::default();
            for s in p.sessions.values() {
                *ports.entry((s.proto as u8, s.port)).or_default() += 1;
            }
            let ports: Vec<String> =
                ports.iter().map(|((proto, port), n)| format!("{}/{port} x{n}", if *proto == PortProto::Tcp as u8 { "tcp" } else { "udp" })).collect();
            let _ = writeln!(
                out,
                "{id}: hello {}, version {}, caps {:#x}, relay rule {}, heard {}, silent {}, unanswered {} s, {} bytes waiting, sessions [{}]",
                p.hello,
                p.version.as_deref().unwrap_or("?"),
                p.caps,
                p.relay_rule,
                p.last_heard.map_or("never".to_owned(), |t| format!("{} s ago", t.elapsed().as_secs())),
                p.silent,
                p.unacked_secs,
                p.stalled_bytes,
                ports.join(", "),
            );
        }
        out
    }

    fn emit(&self, ev: StateEvent) {
        let _ = self.state.send(ev);
    }

    fn deliver(&mut self, peer: PeerId, tx: mpsc::Sender<SessionMsg>, msg: SessionMsg) {
        // If this session is already backed up, preserve order rather than racing the queue.
        if self.stalled.iter().any(|s| s.tx.same_channel(&tx)) {
            self.push_stalled(peer, tx, msg);
            return;
        }
        match tx.try_send(msg) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(msg)) => self.push_stalled(peer, tx, msg),
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// A peer past PEER_STALL_MAX_BYTES is dropped instead of buffering unbounded.
    fn push_stalled(&mut self, peer: PeerId, tx: mpsc::Sender<SessionMsg>, msg: SessionMsg) {
        let size = msg_bytes(&msg);
        let over = match self.peers.get_mut(&peer) {
            Some(state) => {
                state.stalled_bytes += size;
                state.stalled_bytes > PEER_STALL_MAX_BYTES
            }
            None => true,
        };
        if over {
            if self.peers.contains_key(&peer) {
                self.emit(StateEvent::PeerDisconnected(peer, "backpressure".into()));
                self.sender.disconnect(peer);
                self.drop_peer(peer, Some(protocol::LEFT_LOST));
            } else {
                self.stalled.retain(|s| s.peer != peer);
            }
            return;
        }
        self.stalled.push_back(StalledSend { peer, tx, msg });
    }

    /// Someone who connects and never says hello (or never answers the password challenge) would
    /// hold a place in a full lobby for as long as the link stays up.
    fn drop_stalled_hellos(&mut self) {
        let stalled: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, s)| !s.hello && s.connected_at.is_some_and(|at| at.elapsed() >= crate::HELLO_LIMIT))
            .map(|(id, _)| *id)
            .collect();
        for peer in stalled {
            self.sender.disconnect(peer);
            self.drop_peer(peer, Some(protocol::LEFT_LOST));
        }
    }

    /// Hands over what has room now, in order per connection; a connection that is full keeps its
    /// own entries and holds up nobody else's.
    fn flush_stalled_behind(&mut self) {
        let mut full: Vec<mpsc::Sender<SessionMsg>> = Vec::new();
        let mut kept = VecDeque::with_capacity(self.stalled.len());
        while let Some(s) = self.stalled.pop_front() {
            if full.iter().any(|tx| tx.same_channel(&s.tx)) {
                kept.push_back(s);
                continue;
            }
            let size = msg_bytes(&s.msg);
            match s.tx.try_send(s.msg) {
                Err(mpsc::error::TrySendError::Full(msg)) => {
                    full.push(s.tx.clone());
                    kept.push_back(StalledSend { peer: s.peer, tx: s.tx, msg });
                }
                _ => {
                    if let Some(state) = self.peers.get_mut(&s.peer) {
                        state.stalled_bytes = state.stalled_bytes.saturating_sub(size);
                    }
                }
            }
        }
        self.stalled = kept;
    }

    fn pop_stalled_front(&mut self) -> Option<StalledSend> {
        let s = self.stalled.pop_front()?;
        if let Some(state) = self.peers.get_mut(&s.peer) {
            state.stalled_bytes = state.stalled_bytes.saturating_sub(msg_bytes(&s.msg));
        }
        Some(s)
    }

    async fn on_transport(&mut self, ev: TransportEvent) {
        match ev {
            TransportEvent::PeerConnected(peer) => {
                // A player whose link dropped comes back only to a free place, like anyone else.
                if self.peers.len() >= self.cfg.max_peers {
                    // Tell the peer it's full before dropping, so it doesn't read as a ban. Best-effort send: the host
                    // loop must not await backpressure on a peer-triggered path.
                    if let Ok(bye) = (Message::Bye { reason: protocol::ByeReason::Full }).encode() {
                        let _ = self.sender.send(peer, bye, Delivery::Reliable);
                    }
                    self.sender.refuse(peer, crate::transport::FULL);
                    return;
                }
                self.peers.insert(peer, PeerState { connected_at: Some(tokio::time::Instant::now()), ..PeerState::default() });
                self.emit(StateEvent::PeerConnected(peer));
            }
            TransportEvent::PeerDisconnected(peer, reason) => {
                // No leave message for a reconnect; a closed connection counts as a normal leave.
                let why = if reason == "reconnected" {
                    None
                } else if reason.contains("problem") {
                    Some(protocol::LEFT_LOST)
                } else {
                    Some(protocol::LEFT_NORMAL)
                };
                if self.drop_peer(peer, why) {
                    self.emit(StateEvent::PeerDisconnected(peer, reason));
                }
            }
            TransportEvent::Message(peer, bytes) => {
                if let Some(state) = self.peers.get_mut(&peer) {
                    state.last_heard = Some(std::time::Instant::now());
                    // A member can keep talking while nothing of ours reaches it; that stays shown.
                    if state.unacked_secs < crate::REDIAL_AFTER_SILENT.as_secs() as u32 && std::mem::take(&mut state.silent) {
                        self.emit(StateEvent::PeerSilent { peer, secs: 0 });
                    }
                }
                self.on_message(peer, bytes).await
            }
            TransportEvent::SessionBoundary | TransportEvent::Host(_) => {}
            TransportEvent::Receiving { peer, packets_per_sec, bytes_per_sec, quality, out_packets_per_sec, unacked_secs, .. } => {
                // Shown as not answering while the link still waits out its timeout, and while it
                // acknowledges none of our data, however much it sends us.
                let quiet = self.peers.get_mut(&peer).and_then(|state| {
                    state.unacked_secs = unacked_secs;
                    let heard = state.last_heard.filter(|_| state.hello && state.caps & protocol::CAP_RECEIVE_REPORT != 0)?;
                    let quiet = heard.elapsed();
                    let deaf = unacked_secs >= crate::REDIAL_AFTER_SILENT.as_secs() as u32;
                    (quiet >= crate::SILENT_AFTER || deaf).then(|| {
                        state.silent = true;
                        (quiet.as_secs() as u32).max(if deaf { unacked_secs } else { 0 })
                    })
                });
                if let Some(secs) = quiet {
                    self.emit(StateEvent::PeerSilent { peer, secs });
                }
                self.report_receiving(peer, packets_per_sec, bytes_per_sec, quality, out_packets_per_sec)
            }
        }
    }

    fn on_core(&mut self, ev: CoreEvent) {
        match ev {
            CoreEvent::SessionClosed { peer, session } => {
                if let Some(state) = self.peers.get_mut(&peer)
                    && state.sessions.remove(&session).is_some()
                {
                    self.emit(StateEvent::SessionClosed { peer, session });
                }
            }
            CoreEvent::BackendUnreachable { peer, backend } => {
                // Gated on CAP_HOST_NOTICE so an older peer never gets an undecodable type.
                if self
                    .peers
                    .get(&peer)
                    .is_some_and(|s| s.hello && s.caps & protocol::CAP_HOST_NOTICE != 0)
                {
                    let _ = self.send_ctl(
                        peer,
                        &Message::HostNotice { code: protocol::HOST_NOTICE_BACKEND_UNREACHABLE },
                    );
                }
                self.emit(StateEvent::BackendUnreachable { peer, backend });
            }
            CoreEvent::TcpAccepted { .. } => {}
        }
    }

    /// So peers close cleanly instead of treating the drop as a blip and reconnecting into a gone lobby.
    fn goodbye(&mut self) {
        let peers: Vec<PeerId> = self.peers.keys().copied().collect();
        for peer in peers {
            let _ = self.send_ctl(peer, &Message::Bye { reason: protocol::ByeReason::Normal });
        }
    }

    /// Sent even for 0, so lifting the cap is honoured too.
    fn set_download_limit(&mut self, kbps: u32) {
        self.cfg.download_limit_kbps = kbps;
        self.broadcast_download_cap();
    }

    /// The cap is for the whole tunnel, split evenly across current capable members.
    fn broadcast_download_cap(&self) {
        let peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, s)| s.hello && s.caps & protocol::CAP_BANDWIDTH != 0)
            .map(|(peer, _)| *peer)
            .collect();
        let share = if self.cfg.download_limit_kbps == 0 || peers.is_empty() {
            0
        } else {
            (self.cfg.download_limit_kbps / peers.len() as u32).max(1)
        };
        for peer in peers {
            let _ = self.send_ctl(peer, &Message::CapSend { kbps: share });
        }
    }

    fn set_lobby_info(&mut self, info: protocol::LobbyInfo) {
        if self.lobby_info.as_ref() == Some(&info) {
            return;
        }
        let msg = Message::LobbyInfo(info.clone());
        self.lobby_info = Some(info);
        let peers: Vec<PeerId> = self.peers.iter().filter(|(_, s)| s.hello && s.caps & protocol::CAP_LOBBY_INFO != 0).map(|(peer, _)| *peer).collect();
        for peer in peers {
            let _ = self.send_ctl(peer, &msg);
        }
    }

    fn set_own_cosmetics(&mut self, cosmetics: protocol::Cosmetics) {
        if self.own_cosmetics == cosmetics {
            return;
        }
        self.own_cosmetics = cosmetics;
        let msg = Message::HostCosmetics { flags: cosmetics.flags, since: cosmetics.since };
        let peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, s)| s.hello && s.caps & protocol::CAP_HOST_COSMETICS != 0)
            .map(|(peer, _)| *peer)
            .collect();
        for peer in peers {
            let _ = self.send_ctl(peer, &msg);
        }
        // Republish the roster too: it carries the host's cosmetics and the UI treats it as authoritative.
        self.broadcast_roster();
    }

    fn forget_member(&mut self, peer: PeerId) {
        self.remembered.remove(&peer);
        self.dropped_at.remove(&peer);
        self.sender.remember_member(peer, false);
    }

    /// Steam lobbies have no force-kick: send Bye and drop the tunnel (the transport flushes the Bye first).
    async fn kick_peer(&mut self, peer: PeerId, reason: protocol::ByeReason) {
        self.forget_member(peer);
        if !self.peers.contains_key(&peer) {
            return;
        }
        let ban = reason == protocol::ByeReason::Banned;
        if reason == protocol::ByeReason::NeedsAddon {
            eprintln!("porthole: automatic: removed {peer}, it does not run an addon this lobby needs");
        }
        let _ = self.send_ctl(peer, &Message::Bye { reason });
        self.drop_peer(peer, Some(if ban { protocol::LEFT_BANNED } else { protocol::LEFT_KICKED }));
        let text = if ban { "banned" } else { "kicked" };
        self.emit(StateEvent::PeerDisconnected(peer, text.into()));
        self.sender.disconnect(peer);
    }

    /// At most one backend per (proto, exposed_port), matching the on-hello offer loop.
    async fn add_backend(&mut self, backend: Backend) {
        if self.backend(backend.proto, backend.exposed_port).is_some() {
            return;
        }
        let offer = Message::PortOffer {
            proto: backend.proto,
            port: backend.exposed_port,
            label: protocol::clamp_label(&backend.label).to_string(),
        };
        self.cfg.backends.push(backend);
        let peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, state)| state.hello)
            .map(|(peer, _)| *peer)
            .collect();
        for peer in peers {
            let _ = self.send_ctl(peer, &offer);
        }
    }

    /// Without re-offering: a peer approves on the exposed port/label alone.
    async fn repoint_backend(&mut self, backend: Backend) {
        if let Some(b) = self
            .cfg
            .backends
            .iter_mut()
            .find(|b| b.proto == backend.proto && b.exposed_port == backend.exposed_port)
        {
            b.host = backend.host;
            b.port = backend.port;
        } else {
            // Not offered yet (e.g. added and repointed in the same commit): offer it fresh.
            self.add_backend(backend).await;
        }
    }

    async fn remove_backend(&mut self, proto: PortProto, port: u16) {
        let before = self.cfg.backends.len();
        self.cfg
            .backends
            .retain(|b| !(b.proto == proto && b.exposed_port == port));
        if self.cfg.backends.len() == before {
            return;
        }
        let withdraw = Message::PortWithdraw { proto, port };
        let peers: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, state)| state.hello)
            .map(|(peer, _)| *peer)
            .collect();
        for peer in peers {
            let _ = self.send_ctl(peer, &withdraw);
        }
        // Tear down live sessions on this backend, so open connections are closed, not just refused
        // going forward. Dropping each inbound sender ends the session and sends the peer a TcpClose.
        self.close_sessions_where(|_, s| s.proto == proto && s.port == port);
    }

    /// Exactly one SessionClosed each; the session task's own CoreEvent::SessionClosed is suppressed for these.
    fn close_sessions_where(&mut self, pred: impl Fn(PeerId, &SessionEntry) -> bool) {
        let mut closed = Vec::new();
        for (peer, state) in self.peers.iter_mut() {
            let peer = *peer;
            state.sessions.retain(|sid, s| {
                let doomed = pred(peer, s);
                if doomed {
                    closed.push((peer, *sid));
                }
                !doomed
            });
        }
        for (peer, session) in closed {
            self.emit(StateEvent::SessionClosed { peer, session });
        }
    }

    fn violation(&mut self, peer: PeerId, detail: &'static str) {
        self.emit(StateEvent::ProtocolViolation { peer, detail });
        self.sender.disconnect(peer);
        self.drop_peer(peer, Some(protocol::LEFT_LOST));
    }

    /// `left` is None for a reconnect.
    fn drop_peer(&mut self, peer: PeerId, left: Option<u8>) -> bool {
        let Some(state) = self.peers.remove(&peer) else { return false };
        if self.remembered.contains(&peer) {
            self.dropped_at.insert(peer, std::time::Instant::now());
        }
        // Whoever stays builds a fresh row when they come back, so their avatar must go out again.
        for other in self.peers.values_mut() {
            other.avatars_sent.remove(&peer);
        }
        if let Some(reason) = left.filter(|_| state.hello) {
            let msg = Message::MemberLeft { member: peer, reason };
            for (other, s) in &self.peers {
                if s.hello && s.caps & protocol::CAP_MEMBER_LEFT != 0 {
                    let _ = self.send_ctl(*other, &msg);
                }
            }
            self.emit(StateEvent::MemberLeft { member: peer, reason });
        } else if state.silent {
            // A reconnect: the new link starts unmarked and would never clear the old one's count.
            self.emit(StateEvent::PeerSilent { peer, secs: 0 });
        }
        // Their sender clones would keep a dead session's channel alive, and an orphan at the front
        // would pin the reserve branch (up to write_stall), re-freezing other peers.
        self.stalled.retain(|s| s.peer != peer);
        self.link_reports.remove(&peer);
        for session in state.sessions.into_keys() {
            self.emit(StateEvent::SessionClosed { peer, session });
        }
        // A departure changes the roster; republish so remaining peers drop them.
        self.broadcast_roster();
        // A departure also shifts every remaining member's download-cap share; re-split.
        if self.cfg.download_limit_kbps > 0 {
            self.broadcast_download_cap();
        }
        true
    }

    /// Older peers without CAP_TUNNEL_LOBBY stay on the Steam path and never get a type they can't decode.
    fn broadcast_to_capable(&self, msg: &Message) {
        for (peer, state) in &self.peers {
            if state.hello && state.caps & protocol::CAP_TUNNEL_LOBBY != 0 {
                let _ = self.send_ctl(*peer, msg);
            }
        }
    }

    fn broadcast_roster(&mut self) {
        let mut members: Vec<(PeerId, String, protocol::Cosmetics)> =
            vec![(self.cfg.own_id, self.cfg.own_name.clone(), self.own_cosmetics)];
        for (peer, state) in &self.peers {
            if state.hello {
                members.push((*peer, state.name.clone().unwrap_or_default(), state.cosmetics));
            }
        }
        members.truncate(protocol::MAX_ROSTER);
        let roster = members.iter().map(|(id, name, c)| (*id, name.clone(), c.flags, c.since)).collect();
        self.broadcast_to_capable(&Message::Roster { members: roster });
        // The designs ride a companion message, so a peer without the capability still decodes the Roster.
        let styles = Message::CosmeticStyles {
            members: members.iter().map(|(id, _, c)| (*id, c.banner, c.frame, c.name)).collect(),
        };
        let badges = Message::BadgeStyles { members: members.iter().map(|(id, _, c)| (*id, c.badge)).collect() };
        let legacy_badges = Message::BadgeStyles { members: members.iter().map(|(id, _, c)| (*id, c.badge & 255)).collect() };
        let tints = Message::BannerTints { members: members.iter().map(|(id, _, c)| (*id, c.tint)).collect() };
        for (peer, state) in &self.peers {
            if state.hello && state.caps & protocol::CAP_COSMETIC_STYLES != 0 {
                let _ = self.send_ctl(*peer, &styles);
            }
            if state.hello && state.caps & protocol::CAP_BADGE_STYLES != 0 {
                let _ = self.send_ctl(*peer, if state.caps & protocol::CAP_BADGE_PARTS != 0 { &badges } else { &legacy_badges });
            }
            if state.hello && state.caps & protocol::CAP_BANNER_TINTS != 0 {
                let _ = self.send_ctl(*peer, &tints);
            }
        }
        self.emit(StateEvent::Roster { members });
        self.broadcast_versions();
        self.broadcast_member_addons();
        self.broadcast_relay_rules();
        self.send_avatars();
    }

    fn broadcast_relay_rules(&self) {
        let mut members = vec![(self.cfg.own_id, self.own_relay_rule)];
        members.extend(self.peers.iter().filter(|(_, s)| s.hello).map(|(id, s)| (*id, s.relay_rule)));
        members.truncate(protocol::MAX_ROSTER);
        let msg = Message::RelayRules { members: members.clone() };
        for (peer, state) in &self.peers {
            if state.hello && state.caps & protocol::CAP_RELAY_RULES != 0 {
                let _ = self.send_ctl(*peer, &msg);
            }
        }
        self.emit(StateEvent::RelayRules { members });
    }

    fn send_avatars(&mut self) {
        // A face sent while its member is away lands on no row and would never be sent again.
        let present = |id: &PeerId| *id == self.cfg.own_id || self.peers.get(id).is_some_and(|s| s.hello);
        let avatars: Vec<(PeerId, Bytes)> =
            self.avatars.iter().filter(|(id, _)| present(id)).map(|(id, a)| (*id, a.clone())).collect();
        let mut sends = Vec::new();
        for (peer, state) in self.peers.iter_mut() {
            if !state.hello || state.caps & protocol::CAP_AVATARS == 0 {
                continue;
            }
            for (member, rgba) in &avatars {
                if member != peer && state.avatars_sent.insert(*member) {
                    sends.push((*peer, Message::Avatar { member: *member, rgba: rgba.clone() }));
                }
            }
        }
        for (peer, msg) in sends {
            let _ = self.send_ctl(peer, &msg);
        }
    }

    fn broadcast_member_addons(&self) {
        let mut members: Vec<(PeerId, String)> = vec![(self.cfg.own_id, self.cfg.own_addons.clone())];
        for (peer, state) in &self.peers {
            if let Some(addons) = state.addons.as_ref().filter(|_| state.hello) {
                members.push((*peer, addons.clone()));
            }
        }
        members.truncate(protocol::MAX_ROSTER);
        let msg = Message::MemberAddons { members: members.clone() };
        for (peer, state) in &self.peers {
            if state.hello && state.caps & protocol::CAP_ADDON_LIST != 0 {
                let _ = self.send_ctl(*peer, &msg);
            }
        }
        self.emit(StateEvent::MemberAddons { members });
    }

    fn broadcast_versions(&self) {
        let mut members: Vec<(PeerId, String)> = vec![(self.cfg.own_id, self.cfg.own_version.clone())];
        for (peer, state) in &self.peers {
            if let Some(version) = state.version.as_ref().filter(|_| state.hello) {
                members.push((*peer, version.clone()));
            }
        }
        members.truncate(protocol::MAX_ROSTER);
        let msg = Message::Versions { members: members.clone() };
        for (peer, state) in &self.peers {
            if state.hello && state.caps & protocol::CAP_VERSIONS != 0 {
                let _ = self.send_ctl(*peer, &msg);
            }
        }
        self.emit(StateEvent::Versions { members });
    }

    /// Reports from peers still before their hello are left out.
    fn broadcast_graph(&self) {
        let mut links: Vec<(PeerId, protocol::Link)> = self.own_links.iter().map(|l| (self.cfg.own_id, *l)).collect();
        for (peer, report) in &self.link_reports {
            if self.peers.get(peer).is_some_and(|s| s.hello) {
                links.extend(report.iter().map(|l| (*peer, *l)));
            }
        }
        links.truncate(protocol::MAX_LINKS);
        let msg = Message::Graph { links: links.clone() };
        for (peer, state) in &self.peers {
            if state.hello && state.caps & protocol::CAP_GRAPH != 0 {
                let _ = self.send_ctl(*peer, &msg);
            }
        }
        self.emit(StateEvent::Graph { links });
    }

    /// to = 0 fans out to every other capable member. `from` is always the connection's own id, never claimed.
    fn route_addon_msg(&self, from: PeerId, addon: String, to: PeerId, data: Bytes) {
        if !protocol::valid_addon_id(&addon) || data.len() > protocol::MAX_ADDON_MSG {
            return;
        }
        let local = to == 0 || to == self.cfg.own_id;
        if local && from != self.cfg.own_id {
            self.emit(StateEvent::AddonMsg { addon: addon.clone(), from, data: data.clone() });
        }
        if to == self.cfg.own_id {
            return;
        }
        let msg = Message::AddonMsg { addon, from, to, data };
        for (peer, state) in &self.peers {
            let wanted = if to == 0 { *peer != from } else { *peer == to };
            if wanted && state.hello && state.caps & protocol::CAP_ADDON_MSG != 0 {
                let _ = self.send_ctl(*peer, &msg);
            }
        }
    }

    /// Never waits and never retries: a frame for a peer that isn't draining is dropped.
    fn route_addon_dgram(&self, from: PeerId, addon: String, to: PeerId, data: Bytes) {
        if !protocol::valid_addon_id(&addon) || data.len() > protocol::MAX_ADDON_DGRAM {
            return;
        }
        let local = to == 0 || to == self.cfg.own_id;
        if local && from != self.cfg.own_id {
            let _ = self.dgrams.send(Dgram { addon: addon.clone(), from, data: data.clone() });
        }
        if to == self.cfg.own_id {
            return;
        }
        let stream = protocol::frame_stream(&data);
        let Ok(encoded) = Message::AddonDgram { addon, from, to, data }.encode() else { return };
        for (peer, state) in &self.peers {
            let wanted = if to == 0 { *peer != from } else { *peer == to };
            if wanted && state.hello && state.caps & protocol::CAP_ADDON_DGRAM != 0 {
                let _ = send_frame(&*self.sender, *peer, encoded.clone(), stream);
            }
        }
    }

    fn addon_dgram_allowed(&mut self, peer: PeerId, bytes: usize, everyone: bool) -> bool {
        let Some(state) = self.peers.get_mut(&peer) else { return false };
        let now = std::time::Instant::now();
        if !spend_tokens(&mut state.dgram_tokens, now, bytes as u64, ADDON_DGRAM_BYTES_PER_SEC) {
            return false;
        }
        if !everyone {
            return true;
        }
        per_second(&mut state.bcast_window, now, 1) < ADDON_BCAST_PER_SEC
    }

    fn within(&mut self, peer: PeerId, window: fn(&mut PeerState) -> &mut Option<(std::time::Instant, u64)>, limit: u64) -> bool {
        let Some(state) = self.peers.get_mut(&peer) else { return false };
        per_second(window(state), std::time::Instant::now(), 1) < limit
    }

    fn addon_msg_allowed(&mut self, peer: PeerId) -> bool {
        let Some(state) = self.peers.get_mut(&peer) else { return false };
        let now = std::time::Instant::now();
        per_second(&mut state.addon_window, now, 1) < ADDON_MSG_PER_SEC
    }

    fn deliver_chat(&self, from: PeerId, text: String) {
        self.broadcast_to_capable(&Message::Chat { from, text: text.clone() });
        self.emit(StateEvent::Chat { from, text });
    }

    fn host_chat(&self, text: String) {
        let text = crate::text::sanitize_chat(&text);
        if !text.is_empty() {
            self.deliver_chat(self.cfg.own_id, text);
        }
    }

    async fn on_message(&mut self, peer: PeerId, bytes: Bytes) {
        if !self.peers.contains_key(&peer) {
            return;
        }
        let msg = match Message::decode(bytes) {
            Ok(msg) => msg,
            Err(_) => {
                self.violation(peer, "undecodable message");
                return;
            }
        };

        if let Message::Hello { capabilities } = msg {
            self.on_hello(peer, capabilities).await;
            return;
        }
        // The challenge-response happens before hello completes, so let AuthResponse through the
        // "message before hello" gate below.
        if let Message::AuthResponse { response } = msg {
            self.on_auth_response(peer, response).await;
            return;
        }
        if let Some(state) = self.peers.get(&peer).filter(|s| !s.hello) {
            // A second link that takes over from one just closed can still carry the last
            // session's data ahead of the new hello; a peer that never says hello goes at HELLO_LIMIT.
            if state.connected_at.is_some_and(|at| at.elapsed() < PRE_HELLO_GRACE) {
                return;
            }
            eprintln!("porthole: {peer} sent {} before its hello", msg.kind());
            self.violation(peer, "message before hello");
            return;
        }

        match msg {
            Message::PortAccept { proto, port } => {
                // Not a violation: the accept may have crossed our own withdraw on the way.
                if self.backend(proto, port).is_none() {
                    return;
                }
                self.emit(StateEvent::PortAccepted { peer, proto, port });
            }
            Message::PortReject { proto, port, reason } => {
                // A peer rejecting a port also drops its live sessions on it. TCP self-closes via
                // TcpClose, but UDP has no per-session close, so tear down both here (this peer's only).
                self.close_sessions_where(|p, s| p == peer && s.proto == proto && s.port == port);
                self.emit(StateEvent::PortRejected { peer, proto, port, reason });
            }
            Message::TcpOpen { session, port } => self.open_tcp(peer, session, port).await,
            Message::TcpData { session, data } => {
                match self.session_entry(peer, session).map(|e| (e.proto, e.inbound.clone())) {
                    Some((PortProto::Tcp, tx)) => self.deliver(peer, tx, SessionMsg::Data(data)),
                    Some(_) => self.violation(peer, "tcp data for udp session"),
                    None => {}
                }
            }
            Message::TcpClose { session, .. } => {
                if let Some((PortProto::Tcp, tx)) =
                    self.session_entry(peer, session).map(|e| (e.proto, e.inbound.clone()))
                {
                    self.deliver(peer, tx, SessionMsg::Close);
                }
            }
            Message::TcpEof { session } => {
                if let Some((PortProto::Tcp, tx)) =
                    self.session_entry(peer, session).map(|e| (e.proto, e.inbound.clone()))
                {
                    self.deliver(peer, tx, SessionMsg::Eof);
                }
            }
            Message::TcpWindow { session, consumed } => {
                if let Some(window) = self.session_entry(peer, session).and_then(|e| e.window.as_ref()) {
                    crate::session::window_consumed(window, consumed);
                }
            }
            Message::UdpData { session, port, data } => {
                self.udp_in(peer, session, port, data);
            }
            Message::Invite { member } | Message::Vouch { member, .. } => {
                let how = match msg {
                    Message::Vouch { in_lobby: true, .. } => Asked::InLobby,
                    Message::Vouch { .. } => Asked::Dialed,
                    _ => Asked::InPerson,
                };
                if member != 0 && member != peer {
                    self.emit(StateEvent::InviteRequested { from: peer, member, how });
                }
            }
            Message::Uninvite { member } => {
                if member != 0 && member != peer {
                    self.emit(StateEvent::UninviteRequested { from: peer, member });
                }
            }
            Message::LinkReport { mut links } => {
                links.truncate(64);
                if self.link_reports.get(&peer) != Some(&links) {
                    self.link_reports.insert(peer, links);
                    self.broadcast_graph();
                }
            }
            Message::Identify { name } => {
                // Record the peer's self-reported name (sanitized: attacker-controlled like a port
                // label) and republish the roster.
                let name = crate::text::sanitize_name(&name);
                let changed = self.peers.get_mut(&peer).is_some_and(|state| state.name.replace(name.clone()) != Some(name));
                if changed && self.within(peer, |s| &mut s.profile_window, PROFILE_PER_SEC) {
                    self.broadcast_roster();
                }
            }
            Message::Version { version } => {
                // Self-reported, so sanitized like a name; only ever compared for equality.
                let version = crate::text::sanitize_name(&version);
                let version = (!version.is_empty()).then_some(version);
                let changed = self.peers.get_mut(&peer).is_some_and(|state| std::mem::replace(&mut state.version, version.clone()) != version);
                if changed && self.within(peer, |s| &mut s.profile_window, PROFILE_PER_SEC) {
                    self.broadcast_versions();
                }
            }
            Message::Addons { list } => {
                let list: String = list.chars().filter(|c| !c.is_control()).collect();
                let changed = self.peers.get_mut(&peer).is_some_and(|state| state.addons.replace(list.clone()) != Some(list));
                if changed && self.within(peer, |s| &mut s.profile_window, PROFILE_PER_SEC) {
                    self.broadcast_member_addons();
                }
            }
            Message::PeerCosmetics { flags, since } => {
                // Store and republish the roster so every badge (including direct-joined peers off
                // any Steam lobby) stays correct.
                if let Some(state) = self.peers.get_mut(&peer)
                    && (state.cosmetics.flags, state.cosmetics.since) != (flags, since)
                {
                    state.cosmetics.flags = flags;
                    state.cosmetics.since = since;
                    self.broadcast_roster();
                }
            }
            Message::ReceiveReport { in_pps, in_bps, quality, out_pps } => {
                self.sender.peer_received(peer, in_pps, in_bps, protocol::quality_fraction(quality), out_pps)
            }
            Message::PeerStyles { banner, frame, name } => {
                if let Some(state) = self.peers.get_mut(&peer)
                    && (state.cosmetics.banner, state.cosmetics.frame, state.cosmetics.name) != (banner, frame, name)
                {
                    state.cosmetics.banner = banner;
                    state.cosmetics.frame = frame;
                    state.cosmetics.name = name;
                    self.broadcast_roster();
                }
            }
            Message::PeerRelayRule { rule } => {
                if let Some(state) = self.peers.get_mut(&peer)
                    && state.relay_rule != rule
                {
                    state.relay_rule = rule;
                    self.broadcast_relay_rules();
                }
            }
            Message::PeerBadge { badge } => {
                if let Some(state) = self.peers.get_mut(&peer)
                    && state.cosmetics.badge != badge
                {
                    state.cosmetics.badge = badge;
                    self.broadcast_roster();
                }
            }
            Message::PeerBannerTint { tint } => {
                if let Some(state) = self.peers.get_mut(&peer)
                    && state.cosmetics.tint != tint
                {
                    state.cosmetics.tint = tint;
                    self.broadcast_roster();
                }
            }
            Message::CapSend { kbps } => {
                // The peer asks us to pace our send toward it, so its download stays under its cap.
                self.sender.set_send_cap(peer, kbps);
            }
            Message::Chat { text, .. } => {
                // Stamp the true sender (the connection's id, not the peer's from), sanitize, then
                // relay and echo.
                let text = crate::text::sanitize_chat(&text);
                if !text.is_empty() && self.within(peer, |s| &mut s.chat_window, CHAT_PER_SEC) {
                    self.deliver_chat(peer, text);
                }
            }
            Message::AddonMsg { addon, to, data, .. } => {
                // Same stamping rule as chat; a flooding peer's surplus is dropped, not relayed.
                if self.addon_msg_allowed(peer) {
                    self.route_addon_msg(peer, addon, to, data);
                }
            }
            Message::AddonDgram { addon, to, data, .. } => {
                if self.addon_dgram_allowed(peer, data.len(), to == 0) {
                    self.route_addon_dgram(peer, addon, to, data);
                }
            }
            // A member's own Bye: it left on purpose (a drop sends none), so it is not let back in unasked.
            Message::Bye { .. } => self.forget_member(peer),
            Message::Hello { .. }
            | Message::HelloAck { .. }
            | Message::PasswordWait { .. }
            | Message::OldChallenge
            | Message::PortOffer { .. }
            | Message::PortWithdraw { .. }
            | Message::Roster { .. }
            | Message::CosmeticStyles { .. }
            | Message::BadgeStyles { .. }
            | Message::RelayRules { .. }
            | Message::MemberLeft { .. }
            | Message::BannerTints { .. }
            | Message::Avatar { .. }
            // Host -> peer only; a peer sending these is unexpected. (Hello and AuthResponse are
            // handled above.)
            | Message::HostNotice { .. }
            | Message::Challenge { .. }
            | Message::AuthResponse { .. }
            | Message::HostCosmetics { .. }
            | Message::HostGame { .. }
            // The mesh layer unwraps envelopes before the core; one reaching here was nested inside
            // another, which nothing legitimate produces.
            | Message::Routed { .. }
            | Message::LinkDown { .. }
            | Message::CapToward { .. }
            | Message::Introduce { .. }
            | Message::Graph { .. }
            | Message::Redirect { .. }
            | Message::HostAway { .. }
            | Message::LobbyInfo(_)
            | Message::Versions { .. }
            | Message::MemberAddons { .. } => {
                self.violation(peer, "unexpected control message");
            }
        }
    }

    /// Mixes the session seed, a counter, the peer and the time, so it's unique per connection.
    fn next_nonce(&mut self, peer: PeerId) -> u64 {
        self.nonce_ctr = self.nonce_ctr.wrapping_add(1);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut h = 0xcbf29ce484222325u64;
        for x in [self.nonce_seed, self.nonce_ctr, peer, now] {
            h ^= x;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= h >> 33;
        if h == 0 { 1 } else { h }
    }

    async fn on_hello(&mut self, peer: PeerId, capabilities: u32) {
        // Record caps but do NOT mark hello'd yet: the handshake completes only once auth passes,
        // so a peer that fails the password is never rostered or announced.
        match self.peers.get_mut(&peer) {
            Some(state) if state.hello => {
                self.violation(peer, "duplicate hello");
                return;
            }
            Some(state) => state.caps = capabilities,
            None => return,
        }
        let theirs = protocol::compare_gen(capabilities);
        if theirs != std::cmp::Ordering::Equal {
            // Each side hears which of the two has to update. A 2.x peer shows it as "host closed".
            let newer = theirs == std::cmp::Ordering::Greater;
            let reason = if newer { protocol::ByeReason::HostOutdated } else { protocol::ByeReason::Outdated };
            if let Ok(bye) = (Message::Bye { reason }).encode() {
                let _ = self.sender.send(peer, bye, Delivery::Reliable);
            }
            self.peers.remove(&peer);
            self.sender.disconnect(peer);
            self.emit(StateEvent::PeerOutdated { peer, newer });
            return;
        }
        // ALWAYS a fresh nonce, no static-token fallback: a captured token could be replayed.
        // A drop is ridden out; an absence is not. A goodbye that never arrived (the window was
        // closed, the link was down) must not leave a player welcome for the rest of the session.
        if self.dropped_at.remove(&peer).is_some_and(|at| at.elapsed() >= crate::REMEMBERED_FOR) {
            self.forget_member(peer);
        }
        if !self.cfg.password.is_empty() && !self.remembered.contains(&peer) {
            let nonce = self.next_nonce(peer);
            if let Some(state) = self.peers.get_mut(&peer) {
                state.challenge = Some(nonce);
            }
            let _ = self.send_ctl(peer, &Message::Challenge { nonce });
            return; // wait for AuthResponse; finish_hello runs there
        }
        self.finish_hello(peer);
    }

    async fn on_auth_response(&mut self, peer: PeerId, response: u64) {
        let Some(nonce) = self.peers.get(&peer).and_then(|s| s.challenge) else {
            self.violation(peer, "unexpected auth response");
            return;
        };
        // Accept the real password OR the current access token (a share code carries the token).
        // Both check against the same nonce, so neither is ever sent, only the hashed answer.
        let own = self.cfg.own_id;
        // A share code gets in whatever the count of wrong passwords says, so a player who gives up
        // on the password can paste the code. A waiting player gets only a few such looks, or a
        // short token could be guessed from behind the wait; a password is not looked at at all
        // while its sender has to wait.
        let now = std::time::Instant::now();
        let token = !self.cfg.access_token.is_empty()
            && self.tries.looks_at_code(peer, now)
            && response == crate::protocol::auth_proof(&self.cfg.access_token, nonce, own);
        if !token {
            if let Some(wait) = self.tries.wait(peer, now) {
                let _ = self.send_ctl(peer, &Message::PasswordWait { secs: wait.as_secs().max(1) as u32 });
                let _ = self.send_ctl(peer, &Message::Bye { reason: protocol::ByeReason::TooManyTries });
                self.violation(peer, "password while waiting out wrong ones");
                return;
            }
            // A join starts without a password and learns here that one is wanted: no guess, so it
            // is not counted as one.
            if response == crate::protocol::auth_proof("", nonce, own) {
                let _ = self.send_ctl(peer, &Message::Bye { reason: protocol::ByeReason::BadPassword });
                // The ordinary way to be asked for the password: nothing the host needs to hear of.
                self.sender.disconnect(peer);
                self.drop_peer(peer, Some(protocol::LEFT_LOST));
                return;
            }
            if response != crate::protocol::auth_proof(&self.cfg.password, nonce, own) {
                let everyone = self.tries.everyone_waits(now);
                if let Some(wait) = self.tries.wrong(peer, now) {
                    let closed = !everyone && self.tries.everyone_waits(now);
                    if closed {
                        eprintln!("porthole: automatic: too many wrong passwords, for {} min none is taken from players who entered a wrong one (share codes still work)", wait.as_secs() / 60);
                    } else {
                        eprintln!("porthole: automatic: wrong passwords from {peer}, none is taken from it for {} s", wait.as_secs());
                    }
                    self.emit(StateEvent::PasswordsPaused { peer, secs: wait.as_secs(), everyone: closed });
                }
                let _ = self.send_ctl(peer, &Message::Bye { reason: protocol::ByeReason::BadPassword });
                self.violation(peer, "wrong password");
                return;
            }
            self.tries.right(peer);
        }
        if let Some(state) = self.peers.get_mut(&peer) {
            state.challenge = None;
        }
        self.finish_hello(peer);
    }

    fn finish_hello(&mut self, peer: PeerId) {
        let capabilities = match self.peers.get_mut(&peer) {
            Some(state) => {
                state.hello = true;
                state.caps
            }
            None => return,
        };
        self.remembered.insert(peer);
        self.sender.remember_member(peer, true);
        // Advertise our capabilities so a capable peer identifies and expects roster/chat over the
        // tunnel; an older peer ignores them and stays on the Steam path.
        let ack = Message::HelloAck {
            capabilities: protocol::with_compat_gen(protocol::CAP_TUNNEL_LOBBY
                | protocol::CAP_HOST_NOTICE
                | protocol::CAP_HOST_COSMETICS
                | protocol::CAP_ADDON_MSG
                | protocol::CAP_ADDON_DGRAM
                | protocol::CAP_MESH
                | protocol::CAP_GRAPH
                | protocol::CAP_VERSIONS
                | protocol::CAP_BANDWIDTH
                | protocol::CAP_HOST_GAME
                | protocol::CAP_COSMETIC_STYLES
                | protocol::CAP_RECEIVE_REPORT
                | protocol::CAP_BADGE_PARTS
                | protocol::CAP_BADGE_STYLES
                | protocol::CAP_BANNER_TINTS
                | protocol::CAP_AVATARS
                | protocol::CAP_RELAY_RULES
                | protocol::CAP_MEMBER_LEFT
                | protocol::CAP_ADDON_LIST
                | protocol::CAP_FLOW_CONTROL
                | protocol::CAP_VOUCH),
        };
        if self.send_ctl(peer, &ack).is_err() {
            return;
        }
        self.emit(StateEvent::LinkCapabilities { peer, capabilities });
        // Send our cosmetics over the tunnel, so the host badge is correct even for a peer that is
        // not a Steam lobby member.
        if capabilities & protocol::CAP_HOST_COSMETICS != 0 {
            let c = self.own_cosmetics;
            let _ = self.send_ctl(peer, &Message::HostCosmetics { flags: c.flags, since: c.since });
        }
        // A new member shifts every member's share of the download cap, so re-split across all of
        // them (the newcomer is already counted).
        if self.cfg.download_limit_kbps > 0 {
            self.broadcast_download_cap();
        }
        if capabilities & protocol::CAP_LOBBY_INFO != 0
            && let Some(info) = self.lobby_info.clone()
        {
            let _ = self.send_ctl(peer, &Message::LobbyInfo(info));
        }
        // Send the game name over the tunnel so it shows "Playing X" even with no Steam lobby
        // (headless host); a lobby host leaves cfg.game empty.
        if capabilities & protocol::CAP_HOST_GAME != 0 && !self.cfg.game.is_empty() {
            let name = crate::text::sanitize_name(&self.cfg.game);
            let _ = self.send_ctl(peer, &Message::HostGame { name });
        }
        // Only one offer per proto+port; a duplicate would make the peer treat the repeat as a
        // protocol violation.
        let mut offered = HashSet::new();
        for backend in self.cfg.backends.clone() {
            if !offered.insert((backend.proto, backend.exposed_port)) {
                continue;
            }
            let offer = Message::PortOffer {
                proto: backend.proto,
                port: backend.exposed_port,
                label: protocol::clamp_label(&backend.label).to_string(),
            };
            if self.send_ctl(peer, &offer).is_err() {
                return;
            }
        }
        self.emit(StateEvent::Ready(peer));
        // Roster the newcomer now (empty name until its Identify arrives, which then republishes
        // with the name).
        self.broadcast_roster();
    }

    /// A full buffer is retried on a detached task, so one non-draining peer can't block the run loop.
    fn send_ctl(&self, peer: PeerId, msg: &Message) -> Result<(), ()> {
        self.send_ctl_on(peer, msg, 0)
    }

    /// Our receive rate from the peer, for its rate control; only a peer that asked for it gets one.
    fn report_receiving(&self, peer: PeerId, packets_per_sec: u32, bytes_per_sec: u32, quality: f32, out_packets_per_sec: u32) {
        if self.peers.get(&peer).is_some_and(|s| s.hello && s.caps & protocol::CAP_RECEIVE_REPORT != 0) {
            let report = Message::ReceiveReport {
                in_pps: packets_per_sec,
                in_bps: bytes_per_sec,
                quality: protocol::quality_byte(quality),
                out_pps: out_packets_per_sec,
            };
            let _ = self.send_ctl(peer, &report);
        }
    }

    /// A message about one tunnelled connection rides that connection's stream.
    fn send_ctl_on(&self, peer: PeerId, msg: &Message, stream: u32) -> Result<(), ()> {
        let Ok(encoded) = msg.encode() else { return Err(()) };
        let mut waiting = self.ctl_waiting.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queue) = waiting.get_mut(&(peer, stream)) {
            // Past the cap the send is dropped: it cannot reach a non-draining peer anyway.
            if queue.len() < MAX_CTL_RETRIES {
                queue.push_back(encoded);
            }
            return Ok(());
        }
        match self.sender.send_on(peer, encoded.clone(), Delivery::Reliable, stream) {
            Ok(()) => Ok(()),
            Err(SendError::Backpressure) => {
                waiting.insert((peer, stream), VecDeque::from([encoded]));
                tokio::spawn(send_waiting(self.sender.clone(), self.ctl_waiting.clone(), peer, stream));
                Ok(())
            }
            Err(_) => Err(()),
        }
    }

    fn backend(&self, proto: PortProto, exposed_port: u16) -> Option<&Backend> {
        self.cfg
            .backends
            .iter()
            .find(|b| b.proto == proto && b.exposed_port == exposed_port)
    }

    fn session_entry(&self, peer: PeerId, session: u32) -> Option<&SessionEntry> {
        self.peers.get(&peer)?.sessions.get(&session)
    }

    fn session_ctx(&self, peer: PeerId, session: u32) -> SessionCtx {
        SessionCtx {
            peer,
            session,
            sender: self.sender.clone(),
            stats: self.stats.clone(),
            write_stall: self.cfg.write_stall,
            window: None,
        }
    }

    fn register_session(&mut self, peer: PeerId, session: u32, entry: SessionEntry) -> bool {
        match self.peers.get_mut(&peer) {
            Some(state) => {
                state.sessions.insert(session, entry);
                true
            }
            None => false,
        }
    }

    async fn open_tcp(&mut self, peer: PeerId, session: u32, port: u16) {
        let Some(backend) = self.backend(PortProto::Tcp, port).cloned() else {
            let close = Message::TcpClose { session, reason: CloseReason::ConnectFailed };
            let _ = self.send_ctl_on(peer, &close, session);
            return;
        };
        {
            let Some(state) = self.peers.get(&peer) else { return };
            if state.sessions.contains_key(&session) {
                self.violation(peer, "duplicate session id");
                return;
            }
            if state.sessions.len() >= self.cfg.max_sessions_per_peer {
                let close = Message::TcpClose { session, reason: CloseReason::Error };
                let _ = self.send_ctl_on(peer, &close, session);
                return;
            }
        }

        let (in_tx, in_rx) = mpsc::channel(SESSION_QUEUE);
        let (window, window_rx) = crate::session::flow_window(self.peers.get(&peer).map_or(0, |p| p.caps));
        let ctx = SessionCtx { window: window_rx, ..self.session_ctx(peer, session) };
        let core_tx = self.core_tx.clone();
        let connect_timeout = self.cfg.connect_timeout;
        let target = connect_host(&backend.host);
        let backend_addr = format!("{}:{}", target, backend.port);
        let fallback = loopback_fallback(&target, backend.port);
        let bport = backend.port;
        tokio::spawn(async move {
            match connect_backend(target, bport, fallback, connect_timeout).await {
                Some(stream) => run_tcp_session(stream, in_rx, ctx).await,
                None => {
                    let close = Message::TcpClose { session, reason: CloseReason::ConnectFailed };
                    if let Ok(encoded) = close.encode() {
                        let _ = crate::transport::send_reliable_on(ctx.sender.as_ref(), peer, encoded, session).await;
                    }
                    let _ = core_tx
                        .send(CoreEvent::BackendUnreachable { peer, backend: backend_addr })
                        .await;
                }
            }
            let _ = core_tx.send(CoreEvent::SessionClosed { peer, session }).await;
        });

        if self.register_session(
            peer,
            session,
            SessionEntry { inbound: in_tx, proto: PortProto::Tcp, port, window },
        ) {
            self.emit(StateEvent::SessionOpened { peer, session, proto: PortProto::Tcp, port });
        }
    }

    fn udp_in(&mut self, peer: PeerId, session: u32, port: u16, data: Bytes) {
        match self.session_entry(peer, session) {
            Some(e) if e.proto == PortProto::Udp => {
                let _ = e.inbound.try_send(SessionMsg::Data(data));
                return;
            }
            Some(_) => {
                self.violation(peer, "udp data for tcp session");
                return;
            }
            None => {}
        }

        let Some(backend) = self.backend(PortProto::Udp, port).cloned() else { return };
        {
            let Some(state) = self.peers.get(&peer) else { return };
            if state.sessions.len() >= self.cfg.max_sessions_per_peer {
                return;
            }
        }

        let (in_tx, in_rx) = mpsc::channel(SESSION_QUEUE);
        let _ = in_tx.try_send(SessionMsg::Data(data));
        let ctx = self.session_ctx(peer, session);
        let core_tx = self.core_tx.clone();
        let udp_timeout = self.cfg.udp_timeout;
        let target = connect_host(&backend.host);
        let backend_addr = format!("{}:{}", target, backend.port);
        let fallback = loopback_fallback(&target, backend.port);
        let bport = backend.port;
        let held = self.held_backends.clone();
        tokio::spawn(async move {
            let reached = run_host_udp_session(
                (target, bport),
                fallback,
                port,
                in_rx,
                ctx,
                udp_timeout,
                held,
            )
            .await;
            if !reached {
                let _ = core_tx
                    .send(CoreEvent::BackendUnreachable { peer, backend: backend_addr })
                    .await;
            }
            let _ = core_tx.send(CoreEvent::SessionClosed { peer, session }).await;
        });

        if self.register_session(
            peer,
            session,
            SessionEntry { inbound: in_tx, proto: PortProto::Udp, port, window: None },
        ) {
            self.emit(StateEvent::SessionOpened { peer, session, proto: PortProto::Udp, port });
        }
    }
}

/// 0.0.0.0 / :: is a listen-any address, not a connect target (Linux maps it to loopback, Windows fails).
fn connect_host(host: &str) -> String {
    let Ok(mut addr) = host.parse::<std::net::IpAddr>() else { return host.to_string() };
    // Fold a v4-mapped v6 (::ffff:a.b.c.d) to IPv4 first, so the unspecified check below catches
    // ::ffff:0.0.0.0 and the target dials over IPv4.
    if let std::net::IpAddr::V6(v6) = addr
        && let Some(v4) = v6.to_ipv4_mapped()
    {
        addr = std::net::IpAddr::V4(v4);
    }
    if addr.is_unspecified() {
        return "127.0.0.1".to_string();
    }
    addr.to_string()
}

/// Loopback, unless the primary already is: the "LAN IP silently firewalled" case.
fn loopback_fallback(host: &str, port: u16) -> Option<(String, u16)> {
    let is_loopback = host
        .parse::<std::net::IpAddr>()
        .map(|a| a.is_loopback())
        .unwrap_or(host == "localhost");
    (!is_loopback).then(|| ("127.0.0.1".to_string(), port))
}

/// None means neither worked: a genuine unreachable.
async fn connect_backend(
    host: String,
    port: u16,
    fallback: Option<(String, u16)>,
    dur: Duration,
) -> Option<TcpStream> {
    if let Ok(Ok(stream)) = timeout(dur, TcpStream::connect((host, port))).await {
        return Some(stream);
    }
    if let Some((host, port)) = fallback
        && let Ok(Ok(stream)) = timeout(dur, TcpStream::connect((host, port))).await
    {
        return Some(stream);
    }
    None
}

/// Token bucket at `rate` per second, banked up to one second deep: refills continuously instead
/// of resetting at a window edge, so spending the bucket early only slows what comes right after
/// it, rather than blocking everything until the window rolls over.
fn spend_tokens(bucket: &mut Option<(std::time::Instant, f64)>, now: std::time::Instant, amount: u64, rate: u64) -> bool {
    let (last, tokens) = bucket.get_or_insert((now, rate as f64));
    *tokens = (*tokens + now.duration_since(*last).as_secs_f64() * rate as f64).min(rate as f64);
    *last = now;
    if *tokens < amount as f64 {
        return false;
    }
    *tokens -= amount as f64;
    true
}

/// Adds `amount` to a one-second window and returns what the window held before it.
fn per_second(window: &mut Option<(std::time::Instant, u64)>, now: std::time::Instant, amount: u64) -> u64 {
    let (start, used) = match *window {
        Some((start, used)) if now.duration_since(start) < Duration::from_secs(1) => (start, used),
        _ => (now, 0),
    };
    *window = Some((start, used + amount));
    used
}

