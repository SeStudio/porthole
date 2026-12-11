//! Steam game-server transport for hosts and players running without a Steam client.
//! The share code encodes the host’s Steam ID. A login token gives the host a stable ID.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use porthole_core::transport::{PeerId, TransportEvent};
use steamworks::networking_sockets::{ListenSocket, NetPollGroup, NetworkingSockets};
use steamworks::networking_types::{
    AppNetConnectionEnd, ListenSocketEvent, NetConnectionEnd, NetworkingConnectionState,
    NetworkingIdentity,
};
use steamworks::{
    Server, ServerMode, SteamId, SteamServerConnectFailure, SteamServersConnected,
    SteamServersDisconnected,
};
use tokio::sync::mpsc;

use crate::link::LinkMeter;
use crate::resume::Answered;
use crate::standby::{Seen, Step};
use crate::swap::Received;
use crate::transport::{
    BACKLOG_CAP, EventQueue, IDLE_POLL, OWN_VERSION, RECEIVE_BATCH, REDIAL, Shared, SteamConfig, SwapStage,
    SteamSender, SteamStatus, SteamTransportError, VIRTUAL_PORT, apply_send_caps, connection_options,
    closed_for_redial, dial_to, direct_now, mark_relay_only, redial_end, relayed_options, retune_listen, set_force_relay_cluster, set_steam_app_env, split_lanes,
};

const LOGON_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct ServerConfig {
    pub steam: SteamConfig,
    /// Login token for a Steam id that survives restarts; None logs on anonymously (new id each start).
    pub token: Option<String>,
    /// Steam ids that may connect; empty admits anyone. The password applies either way.
    pub allow: HashSet<u64>,
    /// Only the ids in `allow` get in. Off: the code (and password) is all it takes.
    pub invite_only: bool,
    /// Testing: the host is never dialed. A setting, not a command: dialing starts before commands arrive.
    pub test_unreachable: bool,
    /// Keep the login for the next session of this process (see `kept_login`); `shut_down` ends it.
    pub keep_login: bool,
}

/// One game-server login for a process that runs session after session (the window): Valve's
/// init loads steamclient again each time and keeps an fd and some memory from every load, so a
/// window hosting and joining anonymously grew by one fd and about 5 MB a session.
static KEPT_LOGIN: std::sync::Mutex<Option<(Option<String>, Server, steamworks::Client)>> = std::sync::Mutex::new(None);

/// The kept login for `token`, or a fresh one kept for next time; true when reused.
fn kept_login(token: &Option<String>) -> Result<(Server, steamworks::Client, bool), String> {
    let mut kept = KEPT_LOGIN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((kept_token, server, client)) = kept.as_ref()
        && kept_token == token
    {
        return Ok((server.clone(), client.clone(), true));
    }
    // Another login is shut down before the next one starts.
    *kept = None;
    let (server, client) = new_login()?;
    *kept = Some((token.clone(), server.clone(), client.clone()));
    Ok((server, client, false))
}

fn new_login() -> Result<(Server, steamworks::Client), String> {
    let _init = crate::transport::init_lock();
    Server::init(Ipv4Addr::UNSPECIFIED, 0, steamworks::QUERY_PORT_SHARED, ServerMode::NoAuthentication, OWN_VERSION)
        .map_err(|e| e.to_string())
}

/// Ends the kept login: before the process exits, or before the Steam client takes over.
pub fn shut_down() {
    KEPT_LOGIN.lock().unwrap_or_else(|e| e.into_inner()).take();
}

#[derive(Debug, Clone)]
pub enum ServerCommand {
    Ban(u64),
    Unban(u64),
    Allow(u64),
    Disallow(u64),
    SetInviteOnly(bool),
    SetUploadLimit(u32),
    SetGroupPackets(bool),
    SetRelayCluster(Option<String>),
    /// Applied on the next Redial: a link keeps the settings it was made with.
    SetRelayMode(crate::transport::RelayMode),
    SetConnectionRoute(crate::transport::RelayMode, crate::ice::IceConfig),
    SetConnectionTimeout(i32),
    Redial,
    /// The test switches of the client transport's commands of the same names.
    TestDeafen(bool, bool),
    TestStandby,
    TestRelayRedial,
    ConnectMember(u64),
    /// Stops a relay posing as the host, or a relayed member skipping the gate.
    ValidateTicket { member: u64, ticket: Vec<u8> },
    MakeTicket { for_id: u64 },
    SetSessionMembers(Vec<u64>),
    /// No Steam account means no friends, so only Anyone lets a joiner in.
    SetRelayPolicy(crate::transport::RelayPolicy),
}

pub struct ServerTransport {
    pub sender: Arc<SteamSender>,
    /// The id Steam gave the server: what players connect to.
    pub own_steam_id: u64,
    events: Option<mpsc::Receiver<TransportEvent>>,
    status: Option<mpsc::Receiver<SteamStatus>>,
    commands: mpsc::UnboundedSender<ServerCommand>,
    shutdown: Arc<AtomicBool>,
    pump: Option<crate::transport::PumpDone>,
}

impl ServerTransport {
    /// Logs on and listens; returns once Steam has assigned the id, or the reason the login failed.
    pub fn start(cfg: ServerConfig) -> Result<ServerTransport, SteamTransportError> {
        Self::launch(cfg, None, None)
    }

    /// Like start but dials `host` (a headless host's Steam id) instead of listening: a player with no Steam client.
    pub fn dial(cfg: ServerConfig, host: u64) -> Result<ServerTransport, SteamTransportError> {
        Self::launch(cfg, Some(host), None)
    }

    pub fn dial_via(cfg: ServerConfig, host: u64, via: u64) -> Result<ServerTransport, SteamTransportError> {
        Self::launch(cfg, Some(host), Some(via))
    }

    fn launch(cfg: ServerConfig, dial: Option<u64>, via: Option<u64>) -> Result<ServerTransport, SteamTransportError> {
        cfg.steam.ice.validate()?;
        set_steam_app_env(cfg.steam.app_id);
        // No UDP port of our own: connections arrive through the relay by Steam id, and the server browser is unused.
        let (server, client, reused) = if cfg.keep_login {
            kept_login(&cfg.token)
        } else {
            new_login().map(|(server, client)| (server, client, false))
        }
        .map_err(SteamTransportError::Init)?;
        // Relay access is warmed from the Backend::Up handler once logged on: the networking-utils
        // accessor errors if touched before the Steam context is up (a game server never runs
        // SteamAPI_Init) - the "SteamNetworkingUtils004 before SteamAPI_Init" warning.
        set_force_relay_cluster(cfg.steam.force_relay_cluster.as_deref());
        server.set_product(&cfg.steam.app_id.to_string());
        server.set_game_description("Porthole");
        server.set_dedicated_server(true);

        let shared = Shared::new(cfg.steam.group_packets);
        let (events_tx, events_rx) = mpsc::channel(4096);
        let (status_tx, status_rx) = mpsc::channel(256);
        let (commands_tx, commands_rx) = mpsc::unbounded_channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let budget =
            crate::rate::PeerRate::with_seed(cfg.steam.send_rate_min, cfg.steam.send_rate_max, cfg.steam.seed_rate);
        let initial_rate = budget.rate();
        let cfg = cfg;
        crate::rate::apply_global_rate(initial_rate);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let pump = ServerPump {
            server,
            client,
            reused,
            allow: cfg.allow.clone(),
            invite_only: cfg.invite_only,
            session_members: HashSet::new(),
            connect_members: Vec::new(),
            test_unreachable: cfg.test_unreachable,
            carries_anyone: false,
            own_tickets: HashMap::new(),
            cfg,
            dial,
            via,
            shared: shared.clone(),
            status: status_tx,
            commands: commands_rx,
            shutdown: shutdown.clone(),
            queue: EventQueue::new(events_tx, BACKLOG_CAP),
            connected: HashSet::new(),
            conn_gen: HashMap::new(),
            next_conn_gen: 1,
            swaps: crate::swap::Swaps::default(),
            standby: crate::standby::Standby::default(),
            door: None,
            redial_next: Vec::new(),
            meter: LinkMeter::new(),
            budget,
            last_applied_rate: initial_rate,
            per_conn_rate: HashMap::new(),
            last_control: Instant::now(),
            census_at: Instant::now(),
            last_relay_ok: None,
            redial: false,
            dial_since: None,
        };
        let handle = crate::transport::run_pump(move || pump.run(ready_tx)).map_err(|e| SteamTransportError::Setup(e.to_string()))?;
        let mut transport = ServerTransport {
            sender: Arc::new(SteamSender { shared }),
            own_steam_id: 0,
            events: Some(events_rx),
            status: Some(status_rx),
            commands: commands_tx,
            shutdown,
            pump: Some(handle),
        };
        match ready_rx.recv_timeout(LOGON_TIMEOUT) {
            Ok(Ok(id)) => {
                transport.own_steam_id = id;
                Ok(transport)
            }
            Ok(Err(reason)) => {
                Err(SteamTransportError::Setup(format!("game server login failed: {reason}")))
            }
            Err(_) => Err(SteamTransportError::Setup(
                "Steam did not accept the game server login in time (is this machine online?)".into(),
            )),
        }
    }

    pub fn take_events(&mut self) -> mpsc::Receiver<TransportEvent> {
        self.events.take().expect("events receiver already taken")
    }

    pub fn take_status(&mut self) -> mpsc::Receiver<SteamStatus> {
        self.status.take().expect("status receiver already taken")
    }

    pub fn command(&self, cmd: ServerCommand) {
        let _ = self.commands.send(cmd);
    }

    pub fn command_sender(&self) -> mpsc::UnboundedSender<ServerCommand> {
        self.commands.clone()
    }
}

impl Drop for ServerTransport {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(pump) = self.pump.take() {
            pump.wait();
        }
    }
}

pub(crate) fn admit(allow: Option<&HashSet<u64>>, banned: &HashSet<u64>, id: u64) -> Result<(), &'static str> {
    if banned.contains(&id) {
        return Err("banned");
    }
    if allow.is_some_and(|allow| !allow.contains(&id)) {
        return Err("not allowed");
    }
    Ok(())
}

enum Backend {
    Up,
    Down,
    Failed(String),
}

struct ServerPump {
    server: Server,
    client: steamworks::Client,
    /// Logged on in an earlier session of this process.
    reused: bool,
    cfg: ServerConfig,
    allow: HashSet<u64>,
    invite_only: bool,
    session_members: HashSet<u64>,
    carries_anyone: bool,
    own_tickets: HashMap<u64, steamworks::AuthTicket>,
    /// Dialed on the next pass, where the sockets are at hand.
    connect_members: Vec<u64>,
    test_unreachable: bool,
    /// The host to connect to when playing, or None when hosting (then we listen).
    dial: Option<u64>,
    /// Dialed instead of the host.
    via: Option<u64>,
    shared: Arc<Shared>,
    status: mpsc::Sender<SteamStatus>,
    commands: mpsc::UnboundedReceiver<ServerCommand>,
    shutdown: Arc<AtomicBool>,
    queue: EventQueue,
    connected: HashSet<PeerId>,
    /// Id stamped on each peer's current connection, so the stale close of a connection a reconnect
    /// already replaced is ignored (Disconnected names only that id).
    conn_gen: HashMap<PeerId, i64>,
    next_conn_gen: i64,
    swaps: crate::swap::Swaps,
    standby: crate::standby::Standby,
    door: Option<ListenSocket>,
    /// A delayed failure belongs to the generation that observed it, not a replacement
    /// installed while its messages were being drained.
    redial_next: Vec<(PeerId, String, Option<i64>)>,
    meter: LinkMeter,
    budget: crate::rate::PeerRate,
    last_applied_rate: i32,
    /// Per-connection send rate last pinned on each peer that asked us to pace its download. Only
    /// capped peers appear; uncapped ones follow the global rate.
    per_conn_rate: HashMap<PeerId, i32>,
    last_control: Instant,
    census_at: Instant,
    last_relay_ok: Option<bool>,
    redial: bool,
    /// Steam keeps a dial to a host without Porthole running open forever, so we give up.
    dial_since: Option<Instant>,
}

pub(crate) const DIAL_TIMEOUT: Duration = Duration::from_secs(75);

impl ServerPump {
    fn error(&self, msg: String) {
        let _ = self.status.try_send(SteamStatus::Error(msg));
    }

    /// No lobby here, so the id stands in for a name until the tunnel roster brings the real one.
    /// A member-to-member link is not membership; losing it must not drop them.
    fn emit_member(&self, steam_id: u64, present: bool) {
        if self.dial.is_some_and(|host| host != steam_id) {
            return;
        }
        let _ = self.status.try_send(SteamStatus::Member {
            steam_id,
            name: steam_id.to_string(),
            present,
            is_owner: false,
            is_you: false,
            supporter: false,
            supporter_frame: false,
            supporter_banner: false,
            supporter_name: false,
            supporter_since: None,
            banner_style: 0,
            frame_style: 0,
            name_style: 0,
            badge_style: 0,
            banner_tint: 0,
            version: None,
            relays: crate::transport::RelayPolicy::Off,
            addons: String::new(),
            avatar: None,
        });
    }

    fn process_commands(&mut self, listen: Option<&ListenSocket>) {
        for _ in 0..crate::transport::PUMP_EVENTS_PER_PASS {
            let Ok(cmd) = self.commands.try_recv() else { break };
            let mut banned = self.shared.banned.lock().unwrap_or_else(|e| e.into_inner());
            match cmd {
                ServerCommand::Ban(id) => {
                    banned.insert(id);
                }
                ServerCommand::Unban(id) => {
                    banned.remove(&id);
                }
                ServerCommand::Allow(id) => {
                    self.allow.insert(id);
                }
                ServerCommand::Disallow(id) => {
                    self.allow.remove(&id);
                }
                ServerCommand::SetInviteOnly(on) => self.invite_only = on,
                ServerCommand::SetUploadLimit(kbps) => self.cfg.steam.upload_limit_kbps = kbps,
                ServerCommand::SetGroupPackets(on) => self.shared.group_packets.store(on, Ordering::Relaxed),
                ServerCommand::SetRelayCluster(code) => set_force_relay_cluster(code.as_deref()),
                ServerCommand::SetRelayMode(mode) => {
                    let ice = self.cfg.steam.ice.clone();
                    if let Err(e) = crate::transport::change_route(&mut self.cfg.steam, mode, ice, listen, self.door.as_ref(), self.dial.is_none()) {
                        let _ = self.status.try_send(SteamStatus::Error(e.to_string()));
                    }
                }
                ServerCommand::SetConnectionRoute(mode, ice) => {
                    if let Err(e) = crate::transport::change_route(&mut self.cfg.steam, mode, ice, listen, self.door.as_ref(), self.dial.is_none()) {
                        let _ = self.status.try_send(SteamStatus::Error(e.to_string()));
                    }
                }
                ServerCommand::SetConnectionTimeout(ms) => self.cfg.steam.timeout_connected_ms = ms,
                ServerCommand::Redial => self.redial = true,
                ServerCommand::TestDeafen(deaf, mute) => {
                    self.standby.deaf = deaf;
                    self.shared.resume_mute(mute);
                }
                ServerCommand::TestStandby => {
                    if let Some(host) = self.dial {
                        self.shared.standby_asks.lock().unwrap_or_else(|e| e.into_inner()).push(host);
                    }
                }
                ServerCommand::TestRelayRedial => {
                    if let Some(host) = self.dial {
                        self.shared.relay_redials.lock().unwrap_or_else(|e| e.into_inner()).push(host);
                    }
                }
                ServerCommand::ConnectMember(id) => self.connect_members.push(id),
                ServerCommand::ValidateTicket { member, ticket } => {
                    let hosting = self.dial.is_none();
                    if hosting && admit(self.invite_only.then_some(&self.allow), &banned, member).is_err() {
                        let _ = self.status.try_send(SteamStatus::TicketResult { member, ok: false });
                        continue;
                    }
                    // An anonymous id has no rights to prove; the gate and the password are its check.
                    if ticket.is_empty() {
                        let ok = hosting && crate::transport::is_game_server(member);
                        let _ = self.status.try_send(SteamStatus::TicketResult { member, ok });
                        continue;
                    }
                    if let Err(e) = self.server.begin_authentication_session(SteamId::from_raw(member), &ticket) {
                        eprintln!("ticket from {member}: Steam would not check it ({e:?})");
                        let _ = self.status.try_send(SteamStatus::TicketResult { member, ok: false });
                    }
                }
                ServerCommand::MakeTicket { for_id } => {
                    let (handle, bytes) = self.server.authentication_session_ticket_with_steam_id(SteamId::from_raw(for_id));
                    if let Some(old) = self.own_tickets.insert(for_id, handle) {
                        self.server.cancel_authentication_ticket(old);
                    }
                    let _ = self.status.try_send(SteamStatus::Ticket { for_id, bytes });
                }
                ServerCommand::SetSessionMembers(members) => self.session_members = members.into_iter().collect(),
                ServerCommand::SetRelayPolicy(policy) => self.carries_anyone = policy == crate::transport::RelayPolicy::Anyone,
            }
        }
    }

    fn accept(&mut self, socket: &ListenSocket, poll_group: &NetPollGroup) {
        while let Some(ev) = socket.try_receive_event() {
            match ev {
                ListenSocketEvent::Connecting(req) => {
                    let Some(id) = req.remote().steam_id().map(|s| s.raw()) else {
                        req.reject(
                            NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()),
                            Some("steam id required"),
                        );
                        continue;
                    };
                    let verdict = if self.dial.is_some() {
                        if self.carries_anyone || self.session_members.contains(&id) { Ok(()) } else { Err("not in this session") }
                    } else {
                        let banned = self.shared.banned.lock().unwrap_or_else(|e| e.into_inner());
                        admit(self.invite_only.then_some(&self.allow), &banned, id)
                    };
                    match verdict {
                        Ok(()) => {
                            let _ = req.accept();
                        }
                        Err(why) => {
                            let coded = match why {
                                "not allowed" => "invite only",
                                "not in this session" => "not relaying",
                                other => other,
                            };
                            req.reject(crate::transport::refused_end(coded), Some(why));
                            let _ = self.status.try_send(SteamStatus::PeerRefused {
                                id,
                                name: id.to_string(),
                                reason: why.to_string(),
                                friend: false,
                            });
                        }
                    }
                }
                ListenSocketEvent::Connected(ev) => {
                    let Some(peer) = ev.remote().steam_id().map(|s| s.raw()) else {
                        continue;
                    };
                    let conn = ev.take_connection();
                    conn.set_poll_group(poll_group);
                    split_lanes(&conn);
                    let cid = self.stamp(&conn);
                    if self.connected.contains(&peer)
                        && let Some(old_id) = self.conn_gen.get(&peer).copied()
                        && self.swaps.expects(peer)
                    {
                        self.swaps.accepted(peer, old_id, conn, cid);
                        self.conn_gen.insert(peer, cid);
                        self.per_conn_rate.remove(&peer);
                        self.meter.forget(peer);
                        continue;
                    }
                    // As in the client transport: a second link beside a live one waits for its first message.
                    if self.dial.is_none() && self.connected.contains(&peer) {
                        self.standby.hold(peer, conn, cid);
                        continue;
                    }
                    self.take_link(peer, conn, cid);
                }
                ListenSocketEvent::Disconnected(ev) => {
                    let Some(peer) = ev.remote().steam_id().map(|s| s.raw()) else {
                        continue;
                    };
                    if self.conn_gen.get(&peer).copied() != Some(ev.user_data()) {
                        // Never stamped: accepted but ended before Connected, so nothing holds it.
                        self.standby.ended(peer, ev.user_data());
                        if ev.user_data() == -1 {
                            ev.close();
                        }
                        continue;
                    }
                    let reason = crate::transport::end_reason_text(ev.end_reason());
                    if reason == "connection problem"
                        && self.dial.is_none()
                        && self.connected.contains(&peer)
                        && !self.swaps.busy(peer)
                        && self.shared.resume_suspend(peer, ev.user_data())
                    {
                        // Keep the application session and its replay counts while the player
                        // proves a replacement. A second connection is held by Connected above.
                        continue;
                    }
                    self.conn_gen.remove(&peer);
                    // A swap's new link may be the one that ended: nothing of it may be installed later.
                    self.swaps.cancel(peer);
                    self.standby.forget(peer);
                    self.shared.link_end(peer);
                    if self.connected.remove(&peer) {
                        self.queue.emit(TransportEvent::PeerDisconnected(peer, reason));
                        self.cancel_ticket(peer);
                        self.emit_member(peer, false);
                    }
                }
            }
        }
    }

    fn redial_all(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, listen: &Option<ListenSocket>) {
        let before = self.swaps.progress.len();
        self.start_swaps(sockets, poll_group, listen);
        if self.swaps.progress.len() == before {
            let _ = self.status.try_send(SteamStatus::LinkSwap { peer: None, stage: SwapStage::Done });
        }
    }

    fn start_swaps(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, listen: &Option<ListenSocket>) {
        // A routed player's one link is the relay's; it rejoins rather than swaps.
        if let Some(via) = self.via {
            self.swaps.progress.push((via, SwapStage::Failed));
            return;
        }
        if let Some(socket) = listen.as_ref().filter(|_| self.dial.is_none()) {
            retune_listen(socket, &self.cfg.steam);
            if let Some(door) = &self.door {
                crate::transport::retune_door(door, &self.cfg.steam);
            }
            let peers: Vec<PeerId> = self.connected.iter().copied().collect();
            for peer in peers {
                self.swaps.invite(&self.shared, peer);
            }
        }
        if let Some(host) = self.dial {
            if self.connected.contains(&host) {
                self.swaps.ask(&self.shared, host);
            } else {
                let conn = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).remove(&host);
                if let Some(conn) = conn {
                    conn.close(redial_end(), Some(REDIAL), true);
                }
                self.connect(sockets, poll_group, host);
            }
        }
    }

    fn take_link(&mut self, peer: PeerId, conn: steamworks::networking_sockets::NetConnection, cid: i64) {
        let old = self.shared.link_start(peer, conn, self.conn_gen.insert(peer, cid));
        self.per_conn_rate.remove(&peer);
        self.meter.forget(peer);
        if old.is_some() && self.connected.remove(&peer) {
            self.queue.emit(TransportEvent::PeerDisconnected(peer, "reconnected".into()));
        }
        self.connected.insert(peer);
        self.queue.emit(TransportEvent::PeerConnected(peer));
        self.emit_member(peer, true);
    }

    /// As in the client transport.
    fn standby_tick(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup) {
        let asks: Vec<PeerId> = self.shared.standby_asks.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        for host in asks {
            let ours = self.dial == Some(host) && self.via.is_none() && self.connected.contains(&host);
            if ours && self.standby.wanted(host) {
                if self.standby.again(host) && self.last_relay_ok != Some(false) && mark_relay_only(host) {
                    eprintln!("standby link: host {host} went silent again after a second link, staying on relays from here");
                }
                self.standby_dial(sockets, poll_group, host, false);
            }
        }
        // The anonymous dialer is the only side that rotates; the host holds
        // the additional incoming connection and validates the resume exchange.
        if let Some(host) = self.dial
            && self.via.is_none()
            && self.connected.contains(&host)
            && self.standby.wanted(host)
            && !self.swaps.busy(host)
            && let Some(age) = self.shared.resume_turn_rotation_due(host, crate::ice::TURN_ROTATE_INTERVAL)
            && crate::transport::using_native_turn(&self.shared, sockets, host)
        {
            if self.relay_move(sockets, poll_group, host) {
                self.standby.mark_proactive(host);
                eprintln!("porthole: native TURN proactive rotation to {host}: old link age {:.1}s; dialing replacement without dropping it", age.as_secs_f32());
            } else {
                eprintln!("porthole: could not start proactive TURN rotation to {host}; old link stays active; retry in 30s");
            }
        }
        match self.standby.tick() {
            Step::Wait => {}
            Step::Reconnect(host) => self.standby_reconnect(host),
            Step::Proved(host) => {
                let ask = self.conn_gen.get(&host).copied().filter(|_| !self.swaps.busy(host)).and_then(|first| self.shared.resume_ask(host, first));
                match ask {
                    Some(ask) => self.standby.ask(&ask),
                    None if self.standby.abort_proactive_if_first_alive(host) => {
                        eprintln!("porthole: proactive TURN rotation to {host} could not obtain a resume snapshot; keeping original session");
                    }
                    None => self.standby_reconnect(host),
                }
            }
            Step::RotationFailed(host) => eprintln!("porthole: proactive TURN rotation to {host} failed; original session retained; retry after cooldown"),
            Step::Unanswered(host, said) => self.redial_next.push((
                host,
                said.unwrap_or_else(|| REDIAL.to_string()),
                self.conn_gen.get(&host).copied(),
            )),
        }
    }

    fn standby_dial(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: PeerId, forced: bool) -> bool {
        if self.swaps.busy(host) {
            return false;
        }
        let (port, options) = if forced || direct_now(&self.shared, sockets, host) { (VIRTUAL_PORT, relayed_options(&self.cfg.steam)) } else { dial_to(&self.cfg.steam, self.dial, host) };
        let identity = NetworkingIdentity::new_steam_id(SteamId::from_raw(host));
        match sockets.connect_p2p(identity, port, options) {
            Ok(conn) => {
                conn.set_poll_group(poll_group);
                split_lanes(&conn);
                let id = self.stamp(&conn);
                self.standby.start(host, conn, id, forced);
                true
            }
            Err(e) => {
                eprintln!("standby link: dialing {host} failed: {e:?}");
                false
            }
        }
    }

    /// As in the client transport.
    fn relay_move(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: PeerId) -> bool {
        if self.via.is_some() || self.swaps.busy(host) || !self.shared.resume_can_go_on(host) || !self.standby.answered_by(host) {
            return false;
        }
        self.standby.force(host) || (self.standby.wanted(host) && self.standby_dial(sockets, poll_group, host, true))
    }

    fn standby_reconnect(&mut self, host: PeerId) {
        let Some(taken) = self.standby.take() else { return };
        self.standby.deaf = false;
        self.shared.resume_mute(false);
        self.swaps.cancel(host);
        let old = self.shared.link_start(host, taken.conn, self.conn_gen.insert(host, taken.id));
        if let Some(old) = old {
            old.close(redial_end(), Some(REDIAL), false);
        }
        self.per_conn_rate.remove(&host);
        self.meter.forget(host);
        self.queue.emit(TransportEvent::PeerDisconnected(host, REDIAL.to_string()));
        self.queue.emit(TransportEvent::PeerConnected(host));
    }

    fn standby_answered(&mut self, host: PeerId, data: &[u8]) {
        match crate::resume::answered(&self.shared, &mut self.standby, &mut self.swaps, &mut self.conn_gen, host, data) {
            Answered::Moved => {
                self.standby.deaf = false;
                self.per_conn_rate.remove(&host);
                self.meter.forget(host);
            }
            // After ASK was staged the replay epoch has advanced; a refused or
            // ambiguous answer must use the existing reconnect path, not return
            // to the old link with invalid counters.
            Answered::Refused => self.standby_reconnect(host),
            Answered::Broken => self.redial_next.push((host, REDIAL.to_string(), self.conn_gen.get(&host).copied())),
        }
    }

    fn stamp(&mut self, conn: &steamworks::networking_sockets::NetConnection) -> i64 {
        let id = self.next_conn_gen;
        self.next_conn_gen += 1;
        let _ = conn.set_connection_user_data(id);
        id
    }

    fn dial_again(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: u64) {
        if self.swaps.busy(host) {
            eprintln!("link swap: {host} asked for a new link mid-swap, dialing when this one ends");
            self.swaps.defer(host);
            return;
        }
        let old_id = self.conn_gen.get(&host).copied();
        let Some(old_id) = old_id.filter(|_| self.connected.contains(&host)) else {
            eprintln!("link swap: not dialing {host} again (connected {}, link id {old_id:?})", self.connected.contains(&host));
            return;
        };
        let identity = NetworkingIdentity::new_steam_id(SteamId::from_raw(host));
        let (port, options) = dial_to(&self.cfg.steam, self.dial, host);
        match sockets.connect_p2p(identity, port, options) {
            Ok(conn) => {
                conn.set_poll_group(poll_group);
                split_lanes(&conn);
                let id = self.stamp(&conn);
                self.swaps.dialed(host, old_id, conn, id);
            }
            Err(e) => eprintln!("link swap: dialing {host} failed: {e:?}"),
        }
    }

    /// Opens the one link a player holds to the host it dials; reported through the connection's own state events, like a client.
    fn connect(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: u64) {
        self.dial_since = Some(Instant::now());
        let identity = NetworkingIdentity::new_steam_id(SteamId::from_raw(host));
        let (port, options) = dial_to(&self.cfg.steam, self.dial, host);
        match sockets.connect_p2p(identity, port, options) {
            Ok(conn) => {
                conn.set_poll_group(poll_group);
                split_lanes(&conn);
                let id = self.stamp(&conn);
                self.shared.link_start(host, conn, self.conn_gen.insert(host, id));
            }
            Err(_) => self.error("failed to start the p2p connection".into()),
        }
    }

    fn connect_member(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, member: u64) {
        let linked = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&member);
        if self.dial.is_none() || self.dial == Some(member) || linked {
            eprintln!("member link: not dialing {member} (player {}, linked {linked})", self.dial.is_some());
            return;
        }
        let identity = NetworkingIdentity::new_steam_id(SteamId::from_raw(member));
        match sockets.connect_p2p(identity, VIRTUAL_PORT, relayed_options(&self.cfg.steam)) {
            Ok(conn) => {
                eprintln!("member link: dialing {member}");
                conn.set_poll_group(poll_group);
                split_lanes(&conn);
                let id = self.stamp(&conn);
                self.shared.link_start(member, conn, self.conn_gen.insert(member, id));
            }
            Err(_) => eprintln!("member link: could not dial {member}"),
        }
    }

    /// The same congestion control the client pump runs: adjust the global send rate from live link quality.
    fn control_tick(&mut self, sockets: &NetworkingSockets) {
        if self.last_control.elapsed() < Duration::from_millis(1500) {
            return;
        }
        self.last_control = Instant::now();
        if porthole_core::census::due(&mut self.census_at) {
            let mut gauges = self.shared.census();
            gauges.extend([
                ("steam.event_backlog", self.queue.backlog_len()),
                ("steam.conn_ids", self.conn_gen.len()),
                ("steam.swaps", self.swaps.tracked()),
                ("steam.standby", self.standby.tracked()),
                ("steam.auth_tickets", self.own_tickets.len()),
            ]);
            porthole_core::census::publish(&gauges);
            let relays = self.last_relay_ok.map_or("not known yet", |ok| if ok { "reachable" } else { "unreachable" });
            porthole_core::census::describe(
                "steam.links",
                format!(
                    "game server login, logged on {}, relay network {relays}, paced at {} B/s\n{}",
                    self.server.logged_on(),
                    self.last_applied_rate,
                    self.meter.describe(),
                ),
            );
        }
        // Unknown and CannotTry are the states before the relay network was tried (a game-server
        // login sits there until it is logged on), not failures: say nothing until Steam has an answer.
        let relay_ok = match self.client.networking_utils().detailed_relay_network_status().availability() {
            Ok(_) => Some(true),
            Err(
                steamworks::networking_types::NetworkingAvailabilityError::Unknown
                | steamworks::networking_types::NetworkingAvailabilityError::CannotTry,
            ) => None,
            Err(_) => Some(false),
        };
        if let Some(ok) = relay_ok
            && self.last_relay_ok != Some(ok)
        {
            self.last_relay_ok = Some(ok);
            let _ = self.status.try_send(SteamStatus::RelayAvailable(ok));
        }
        let control_rate = self.budget.rate();
        let (worst_remote, relayed, total_out, backlogged, worst_out, excess_ms, report, repeat, relay_changed, active, receiving) = {
            let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
            let display_rate = crate::rate::split_upload_cap(
                self.cfg.steam.upload_limit_kbps,
                conns.len(),
                control_rate,
            );
            let reports = self.shared.peer_in_pps.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let drops = self.shared.dgram_drops.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let frame_drops = self.shared.frame_drops.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let handed = self.shared.handed.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let measured = self.meter.measure(sockets, &conns, display_rate, &reports, &drops, &frame_drops, &handed);
            for stats in measured.stats {
                let _ = self.status.try_send(SteamStatus::Link(stats));
            }
            (
                measured.worst_remote,
                measured.relayed,
                measured.total_out,
                measured.backlogged,
                measured.worst_out,
                measured.excess_ms,
                measured.report,
                measured.repeat,
                measured.relay_changed,
                conns.len(),
                measured.receiving,
            )
        };
        *self.shared.peer_ping.lock().unwrap_or_else(|e| e.into_inner()) = self.meter.pings();
        for event in receiving {
            self.queue.emit(event);
        }
        if relay_changed {
            self.budget.forget_route();
        }
        crate::transport::forget_idle_flows(&mut self.shared.flows.lock().unwrap_or_else(|e| e.into_inner()), std::time::Instant::now());
        // worst_out, not total_out: see the twin comment in transport.rs's tick().
        self.budget.set_backlogged(backlogged);
        let after = self.budget.update_with(relayed, worst_remote, worst_out, excess_ms, report, repeat);
        let _ = self.status.try_send(SteamStatus::Tick(crate::transport::TickStats {
            relayed,
            out_bytes_per_sec: total_out,
            report: report.map(|(sent, got, _)| (sent, got)),
            sent_now: report.map_or(0.0, |(_, _, now)| now),
            remote_received: worst_remote,
            excess_ms,
            rate: after,
            budget: self.budget.budget(),
        }));
        let applied = crate::rate::split_upload_cap(self.cfg.steam.upload_limit_kbps, active, after);
        if applied != self.last_applied_rate {
            crate::rate::apply_global_rate(applied);
            self.last_applied_rate = applied;
            self.shared.paced_rate.store(applied, Ordering::Relaxed);
        }
        apply_send_caps(&self.shared, applied, &mut self.per_conn_rate);
    }

    fn run(mut self, ready: std::sync::mpsc::Sender<Result<u64, String>>) {
        let sockets = self.server.networking_sockets();
        let mut poll_group = sockets.create_poll_group();
        let (backend_tx, backend_rx) = std::sync::mpsc::channel::<Backend>();
        let up = backend_tx.clone();
        let up_now = backend_tx.clone();
        let _up_cb = self.client.register_callback(move |_: SteamServersConnected| {
            let _ = up.send(Backend::Up);
        });
        let (ticket_tx, ticket_rx) = std::sync::mpsc::channel::<(u64, bool)>();
        let _ticket_cb = self.client.register_callback(move |r: steamworks::ValidateAuthTicketResponse| {
            let _ = ticket_tx.send((r.steam_id.raw(), r.response.is_ok()));
        });
        let down = backend_tx.clone();
        let _down_cb = self.client.register_callback(move |_: SteamServersDisconnected| {
            let _ = down.send(Backend::Down);
        });
        let _fail_cb = self.client.register_callback(move |f: SteamServerConnectFailure| {
            if !f.still_retrying {
                let _ = backend_tx.send(Backend::Failed(format!("{:?}", f.reason)));
            }
        });
        if !self.reused {
            match &self.cfg.token {
                Some(token) => self.server.log_on(token),
                None => self.server.log_on_anonymous(),
            }
        } else if self.server.logged_on() {
            // Logged on before this session began: Steam will not say so again.
            let _ = up_now.send(Backend::Up);
        }

        let mut listen: Option<ListenSocket> = None;
        let mut ready = Some(ready);
        let mut own_id = 0u64;
        let mut timing = crate::transport::PumpTiming::new();
        while !self.shutdown.load(Ordering::SeqCst) {
            timing.restart();
            self.client.run_callbacks_limited(crate::transport::PUMP_EVENTS_PER_PASS);
            timing.mark("server callback dispatch");
            self.process_commands(listen.as_ref());
            timing.mark("server commands");
            if std::mem::take(&mut self.redial) {
                self.redial_all(&sockets, &poll_group, &listen);
            }

            for ev in backend_rx.try_iter().take(crate::transport::PUMP_EVENTS_PER_PASS) {
                match ev {
                    Backend::Up => {
                        let id = self.server.steam_id().raw();
                        match self.dial {
                            Some(host) => {
                                let target = self.via.unwrap_or(host);
                                if self.test_unreachable && self.via.is_none() {
                                    eprintln!("porthole: relay test on, not connecting to host {host}; reporting it unreachable");
                                    self.queue.emit(TransportEvent::PeerDisconnected(host, "connection problem (relay test)".into()));
                                    self.dial = None;
                                } else if !self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&target) {
                                    self.connect(&sockets, &poll_group, target);
                                }
                                // Other members dial in here, over the relays.
                                if listen.is_none() {
                                    listen = sockets.create_listen_socket_p2p(VIRTUAL_PORT, relayed_options(&self.cfg.steam)).ok();
                                }
                            }
                            None if listen.is_none() => {
                                listen = sockets
                                    .create_listen_socket_p2p(VIRTUAL_PORT, connection_options(&self.cfg.steam))
                                    .ok();
                                if listen.is_none() {
                                    self.error("could not open the listen socket".into());
                                }
                            }
                            None => {}
                        }
                        // Now logged on, the Steam context is up: warm the relay network (safe to repeat on reconnect).
                        self.client.networking_utils().init_relay_network_access();
                        crate::transport::steam_net_log();
                        match ready.take() {
                            Some(tx) => {
                                own_id = id;
                                let _ = tx.send(Ok(id));
                            }
                            // A relogin after a backend drop can come back under another id,
                            // which nobody has yet; the operator restarts to hand out the new one.
                            None if id != own_id => self.error(format!(
                                "Steam gave the server a new id ({id}); restart so players get it"
                            )),
                            None => {}
                        }
                    }
                    // Live links ride out a backend blip; Steam logs the server back on by itself.
                    Backend::Down => {}
                    Backend::Failed(reason) => {
                        // A kept login that failed would never try again: the next session starts afresh.
                        if self.cfg.keep_login {
                            shut_down();
                        }
                        match ready.take() {
                            Some(tx) => {
                                let _ = tx.send(Err(reason));
                                return;
                            }
                            None => self.error(format!("lost the Steam login: {reason}")),
                        }
                    }
                }
            }

            if self.dial.is_some() || listen.is_none() {
                self.door = None;
            } else if self.door.is_none() {
                self.door = crate::transport::open_door(&sockets, &self.cfg.steam);
            }
            let door = self.door.take();
            for socket in listen.iter().chain(door.iter()) {
                self.accept(socket, &poll_group);
            }
            self.door = door;
            for (member, ok) in ticket_rx.try_iter().take(crate::transport::PUMP_EVENTS_PER_PASS) {
                eprintln!("ticket from {member}: {}", if ok { "valid" } else { "refused by Steam" });
                self.server.end_authentication_session(SteamId::from_raw(member));
                let _ = self.status.try_send(SteamStatus::TicketResult { member, ok });
            }
            for id in std::mem::take(&mut self.connect_members) {
                self.connect_member(&sockets, &poll_group, id);
            }

            let mut newly_connected = Vec::new();
            // Some(generation) guards a network failure against a successful resume later
            // in this pass. Explicit application closes remain peer-wide (None).
            let mut dropped: Vec<(PeerId, String, Option<i64>)> = Vec::new();
            {
                let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
                for (peer, conn) in conns.iter() {
                    while let Some(ev) = conn.try_receive_event() {
                        let reason = match ev.new_state {
                            NetworkingConnectionState::Connected => {
                                newly_connected.push(*peer);
                                continue;
                            }
                            NetworkingConnectionState::ProblemDetectedLocally => "connection problem".to_string(),
                            NetworkingConnectionState::ClosedByPeer
                                if conn.info().is_ok_and(|i| closed_for_redial(&i)) =>
                            {
                                REDIAL.to_string()
                            }
                            // Its end code tells a network failure from the other side's own close.
                            NetworkingConnectionState::ClosedByPeer => {
                                conn.info().ok().and_then(|i| i.end_reason()).map_or_else(|| "closed by peer".to_string(), crate::transport::end_reason_text)
                            }
                            _ => continue,
                        };
                        let generation = self.conn_gen.get(peer).copied();
                        let network_failure = reason == "connection problem";
                        let can_wait = self.dial.is_none()
                            && self.connected.contains(peer)
                            && !self.swaps.busy(*peer);
                        let can_dial = self.via.is_none()
                            && self.dial == Some(*peer)
                            && self.connected.contains(peer)
                            && self.standby.answered_by(*peer)
                            && !self.swaps.busy(*peer);
                        let retained = network_failure
                            && (can_wait || can_dial)
                            && generation.is_some_and(|id| self.shared.resume_suspend(*peer, id));
                        if retained {
                            // Recovery maintenance below starts or forces the standby only
                            // after this conns lock has been released.
                            continue;
                        }
                        let keep_standby = (network_failure || reason == REDIAL)
                            && self.standby.first_ended(*peer, &reason, false);
                        if !keep_standby {
                            dropped.push((*peer, reason, if network_failure { generation } else { None }));
                        }
                    }
                }
            }
            if let (Some(host), Some(since)) = (self.via.or(self.dial), self.dial_since) {
                if newly_connected.contains(&host) || self.connected.contains(&host) {
                    self.dial_since = None;
                } else if since.elapsed() > crate::transport::door_after(self.last_relay_ok)
                    && self.via.is_none()
                    && !dropped.iter().any(|(p, _, _)| *p == host)
                    && self.cfg.steam.ice.mode != crate::ice::IceMode::Turn
                    && crate::transport::fall_back_to_door(self.cfg.steam.relay_mode, host, self.last_relay_ok)
                {
                    eprintln!("porthole: no link to host {host} in {} s, dialing the door that allows a direct route", since.elapsed().as_secs());
                    crate::transport::log_unanswered_dial(&self.shared, &sockets, host);
                    if let Some(conn) = self.shared.link_end(host) {
                        conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
                    }
                    self.connect(&sockets, &poll_group, host);
                    self.dial_since = Some(since);
                } else if since.elapsed() > DIAL_TIMEOUT {
                    crate::transport::forget_door();
                    self.dial_since = None;
                    eprintln!("porthole: host {host} did not answer in {}s", DIAL_TIMEOUT.as_secs());
                    crate::transport::log_unanswered_dial(&self.shared, &sockets, host);
                    dropped.push((host, "connection problem".to_string(), self.conn_gen.get(&host).copied()));
                }
            }
            for peer in newly_connected {
                if self.connected.insert(peer) {
                    self.queue.emit(TransportEvent::PeerConnected(peer));
                    self.emit_member(peer, true);
                }
            }
            {
                let mut pending = self.shared.to_disconnect.lock().unwrap_or_else(|e| e.into_inner());
                for (peer, why) in pending.drain(..) {
                    dropped.push((peer, why.to_string(), None));
                }
            }
            for (host, reason, generation) in std::mem::take(&mut self.redial_next) {
                if self.dial == Some(host) && self.conn_gen.get(&host).copied() == generation {
                    self.standby.deaf = false;
                    self.shared.resume_mute(false);
                    dropped.push((host, reason, generation));
                }
            }
            // The sender can notice a dead SDK connection before its callback arrives.
        // Validate that suspension against the current generation, then either wait
            // as a host or dial as a player. The first failure fixes the recovery deadline.
            for (peer, suspended_generation, expired) in self.shared.resume_recoveries() {
                if dropped.iter().any(|(p, _, generation)| *p == peer && generation.is_none()) {
                    continue;
                }
                let generation = self.conn_gen.get(&peer).copied();
                if generation.is_none() {
                    // There is no generation left to resume or to guard a delayed failure.
                    dropped.push((peer, "connection problem".to_string(), None));
                    continue;
                }
                if let Some(old) = suspended_generation
                    && Some(old) != generation
                {
                    // A non-resume swap installed another generation independently. Only
                    // retire the old suspension; its failure must not close the new link.
                    self.shared.resume_discard_recovery(peer, old);
                    continue;
                }
                let can_wait = self.dial.is_none()
                    && self.connected.contains(&peer)
                    && !self.swaps.busy(peer);
                let can_dial = self.via.is_none()
                    && self.dial == Some(peer)
                    && self.connected.contains(&peer)
                    && self.standby.answered_by(peer)
                    && !self.swaps.busy(peer);
                let bound = generation.is_some_and(|id| self.shared.resume_suspend(peer, id));
                if expired || !bound || !(can_wait || can_dial) {
                    dropped.push((peer, "connection problem".to_string(), generation));
                    continue;
                }
                if can_dial {
                    let pending = self.standby.force(peer)
                        || (self.standby.wanted(peer) && self.standby_dial(&sockets, &poll_group, peer, true));
                    if pending {
                        self.standby.first_ended(peer, "connection problem", true);
                    } else {
                        dropped.push((peer, "connection problem".to_string(), generation));
                    }
                }
            }
            let redials: Vec<PeerId> = self.shared.relay_redials.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
            for host in redials {
                let ours = self.dial == Some(host) && self.connected.contains(&host);
                if !ours || self.shared.resume_is_suspended(host) {
                    continue;
                }
                if direct_now(&self.shared, &sockets, host) {
                    if self.last_relay_ok == Some(false) {
                        // No relay to move to: a fresh dial gets a route that may carry data.
                        if !dropped.iter().any(|(p, _, _)| *p == host) {
                            eprintln!("porthole: the direct route to host {host} stopped carrying data and the relays are out of reach, dialing it again");
                            dropped.push((host, REDIAL.to_string(), None));
                        }
                    } else if mark_relay_only(host) {
                        eprintln!("porthole: the direct route to host {host} stopped carrying data, dialing it again through a relay");
                        if !self.relay_move(&sockets, &poll_group, host) {
                            dropped.push((host, REDIAL.to_string(), None));
                        }
                    }
                } else if self.last_relay_ok != Some(false) && self.standby.wanted(host) && self.relay_move(&sockets, &poll_group, host) {
                    // Over the relays our data can stop reaching the host while its own still
                    // arrives, and the core asks again at each report; a new link over the same
                    // relay came up within seconds each time.
                    eprintln!("porthole: the relayed link to host {host} stopped carrying data, moving to a second link");
                }
            }
            // Drain before closing dropped links, so a Bye queued just before a disconnect still
            // reaches the core; and only while the app keeps up, so GNS flow-controls the sender.
            timing.mark("server connection events");
            let mut received = 0;
            let mut dial_again = Vec::new();
            while self.queue.can_receive() {
                let messages = poll_group.receive_messages(RECEIVE_BATCH);
                let batch = messages.len();
                for message in messages {
                    let Some(peer) = message.identity_peer().steam_id().map(|s| s.raw()) else {
                        continue;
                    };
                    let data = Bytes::copy_from_slice(message.data());
                    let conn_id = message.connection_user_data();
                    if self.shared.resume_consumes(peer, conn_id, &data) {
                        continue;
                    }
                    if crate::resume::is_ask(&data) {
                        if crate::resume::asked(&self.shared, &mut self.standby, &mut self.swaps, &mut self.conn_gen, peer, conn_id, &data) {
                            self.per_conn_rate.remove(&peer);
                            self.meter.forget(peer);
                        }
                        continue;
                    }
                    if self.dial.is_none()
                        && crate::standby::Standby::is_ping(&data)
                        && let Some((conn, old_id)) = self.swaps.not_a_swap(peer, conn_id)
                    {
                        self.conn_gen.insert(peer, old_id);
                        self.standby.hold(peer, conn, conn_id);
                    }
                    match self.standby.receive(&self.shared, self.dial, peer, conn_id, &data) {
                        Seen::Pass => {}
                        Seen::Consumed => continue,
                        Seen::Promote => {
                            if let Some((conn, cid)) = self.standby.take_held(peer) {
                                eprintln!("standby link: {peer} moved to its second link");
                                self.swaps.cancel(peer);
                                self.take_link(peer, conn, cid);
                            }
                        }
                        Seen::Answer => {
                            self.standby_answered(peer, &data);
                            continue;
                        }
                    }
                    if message.is_reliable() {
                        self.shared.resume_got(peer, message.lane(), &data);
                    }
                    match self.swaps.receive(&self.shared, peer, conn_id, data) {
                        Received::Message(data) => self.queue.emit(TransportEvent::Message(peer, data)),
                        Received::Released(held) => {
                            for data in held {
                                self.queue.emit(TransportEvent::Message(peer, data));
                            }
                        }
                        Received::DialAgain if self.dial == Some(peer) => dial_again.push(peer),
                        Received::DialAgain => eprintln!("link swap: ignoring a redial request from {peer}"),
                        Received::Held | Received::Asked => {}
                    }
                }
                received += batch;
                if batch < RECEIVE_BATCH {
                    break;
                }
            }
            for host in dial_again {
                self.dial_again(&sockets, &poll_group, host);
            }
            let (installed, released) = self.swaps.tick(&self.shared);
            for host in self.swaps.take_deferred() {
                self.dial_again(&sockets, &poll_group, host);
            }
            for (peer, stage) in self.swaps.progress.drain(..) {
                let _ = self.status.try_send(SteamStatus::LinkSwap { peer: Some(peer), stage });
            }
            for peer in self.swaps.lossy.drain(..) {
                self.shared.resume_spoil(peer);
            }
            for (peer, id) in installed {
                self.conn_gen.insert(peer, id);
                self.per_conn_rate.remove(&peer);
                self.meter.forget(peer);
            }
            for (peer, held) in released {
                for data in held {
                    self.queue.emit(TransportEvent::Message(peer, data));
                }
            }
            let explicit_peers: HashSet<PeerId> = dropped.iter()
                .filter_map(|(peer, _, generation)| generation.is_none().then_some(*peer))
                .collect();
            let mut cleaned = HashSet::new();
            for (peer, reason, generation) in dropped {
                if generation.is_some() && explicit_peers.contains(&peer) {
                    // An explicit kick/cancel has priority over an incidental timeout.
                    continue;
                }
                if generation.is_some_and(|id| self.conn_gen.get(&peer).copied() != Some(id)) {
                    // A resume accepted while draining messages already replaced this link.
                    continue;
                }
                if !cleaned.insert(peer) {
                    continue;
                }
                self.swaps.cancel(peer);
                self.standby.forget(peer);
                let conn = self.shared.link_end(peer);
                if let Some(conn) = conn {
                    if reason == REDIAL {
                        conn.close(redial_end(), Some(REDIAL), true);
                    } else {
                        conn.close(crate::transport::refused_end(&reason), None, true);
                    }
                }
                self.conn_gen.remove(&peer);
                // Told even for a link that never reached Connected, so a refused dial is heard
                // as a drop instead of a wait that never ends.
                let was_up = self.connected.remove(&peer);
                if self.dial.is_some_and(|host| host != peer) {
                    eprintln!("member link: {peer} closed ({reason})");
                }
                let host_redialed = reason == REDIAL && self.dial == Some(peer);
                // The relay we dialed for the host counts too: the mesh turns its loss into the host's.
                if was_up || self.dial == Some(peer) || self.via == Some(peer) {
                    self.queue.emit(TransportEvent::PeerDisconnected(peer, reason));
                }
                if was_up {
                    self.cancel_ticket(peer);
                    self.emit_member(peer, false);
                }
                if host_redialed {
                    self.connect(&sockets, &poll_group, peer);
                }
            }
            // After the drops: a link taken now is not one of theirs to close.
            self.standby_tick(&sockets, &poll_group);
            if !self.queue.flush() {
                break;
            }
            self.shared.resume_tick();
            self.shared.writable.notify_waiters();
            self.shared.flush_parked();
            {
                let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
                let handed = self.shared.handed.lock().unwrap_or_else(|e| e.into_inner()).clone();
                self.meter.sample(&sockets, &conns, &handed);
            }
            self.control_tick(&sockets);
            timing.mark("server packets and maintenance");

            if received == 0 {
                let idle = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                let nap = if idle {
                    Duration::from_millis(50)
                } else if !self.shared.group_packets.load(Ordering::Relaxed) {
                    Duration::from_micros(250)
                } else {
                    IDLE_POLL
                };
                std::thread::sleep(nap);
            }
        }

        // Close every link so players see a clean end instead of a timeout.
        self.shared.resume_clear();
        let conns: Vec<_> =
            self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, c)| c).collect();
        // The login going down under a link that still lingers crashes inside steamclient (see the
        // client pump's close_for_exit), so without a kept login the last messages are waited for.
        let linger = self.cfg.keep_login;
        if !linger {
            for conn in &conns {
                let _ = conn.flush_messages();
            }
            let deadline = std::time::Instant::now() + crate::transport::EXIT_FLUSH;
            while std::time::Instant::now() < deadline
                && conns.iter().any(|c| {
                    sockets.get_realtime_connection_status(c, 0).is_ok_and(|(info, _)| info.pending_reliable() > 0 || info.sent_unacked_reliable() > 0)
                })
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        for conn in conns {
            conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), Some("server stopped"), linger);
        }
        for (_, ticket) in self.own_tickets.drain() {
            self.server.cancel_authentication_ticket(ticket);
        }
        // A kept login outlives this session; its members' auth sessions must not.
        for member in self.session_members.drain() {
            self.server.end_authentication_session(SteamId::from_raw(member));
        }
        drop(listen);
        porthole_core::census::clear("steam.");
    }

    fn cancel_ticket(&mut self, member: u64) {
        if let Some(ticket) = self.own_tickets.remove(&member) {
            self.server.cancel_authentication_ticket(ticket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fact the member's listen socket rests on. Run by hand with a HOME that holds
    /// .steam/sdk64/steamclient.so: `cargo test -p porthole-steam -- --ignored one_listener`.
    #[test]
    #[ignore = "needs the Steam runtime and the network"]
    fn steam_gives_a_virtual_port_one_listener() {
        set_steam_app_env(crate::transport::DEFAULT_APP_ID);
        let (server, _client) = new_login().expect("anonymous login");
        let sockets = server.networking_sockets();
        let first = sockets.create_listen_socket_p2p(VIRTUAL_PORT, Vec::new());
        assert!(first.is_ok(), "the first listener opens");
        assert!(sockets.create_listen_socket_p2p(VIRTUAL_PORT, Vec::new()).is_err(), "a second one beside it does not");
        assert!(sockets.create_listen_socket_p2p(crate::transport::DIRECT_DOOR, Vec::new()).is_ok(), "another port is free");
        drop(first);
        assert!(sockets.create_listen_socket_p2p(VIRTUAL_PORT, Vec::new()).is_ok(), "once the first is gone the port is free again");
    }

    #[test]
    fn the_gate_bans_first_then_checks_the_allow_list() {
        let nobody = HashSet::new();
        let allow: HashSet<u64> = [1, 2].into();
        let banned: HashSet<u64> = [2].into();
        assert_eq!(admit(None, &nobody, 7), Ok(()));
        assert_eq!(admit(Some(&allow), &nobody, 1), Ok(()));
        assert_eq!(admit(Some(&allow), &nobody, 3), Err("not allowed"));
        assert_eq!(admit(Some(&nobody), &nobody, 3), Err("not allowed"));
        assert_eq!(admit(Some(&allow), &banned, 2), Err("banned"));
        assert_eq!(admit(None, &banned, 2), Err("banned"));
    }
}
