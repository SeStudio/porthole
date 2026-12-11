
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use porthole_core::protocol::PortProto;
use porthole_core::transport::mesh::Mesh;
use porthole_core::transport::{TransportEvent, TransportSender};
use porthole_core::{Backend, HostConfig, HostCore, PeerConfig, PeerCore, StateEvent};
use porthole_steam::transport::{
    FriendInfo, LobbyVisibility, RelayMode, RelayPing, SteamCommand, SteamMode,
    SteamStatus, SteamTransport, SteamTransportError,
};
use tokio::sync::{broadcast, mpsc};

use super::config::{Config, RelayRule, Visibility};
use porthole_steam::server::{ServerCommand, ServerConfig, ServerTransport};

#[derive(Debug, Clone)]
pub enum Command {
    /// Steam is not there: carry on with a game-server login per session, as --anonymous does.
    GoAnonymous,
    /// Leave anonymous mode by starting the Steam connection in place; Porthole stays anonymous if that fails.
    UseSteam,
    StartHost {
        backends: Vec<Backend>,
        visibility: Visibility,
        max_peers: u32,
        password: String,
        access_token: String,
        game: Option<String>,
    },
    StartPeer {
        target: SteamMode,
        auto_approve: bool,
        auto_approve_ports: HashSet<(PortProto, u16)>,
        bind: String,
        /// Bind for auto-approved UDP ports when LAN broadcast answering is on (0.0.0.0), so an
        /// auto-approved game port still hears the LAN discovery broadcast. None when off.
        broadcast_bind: Option<std::net::IpAddr>,
        password: String,
        show_game: bool,
        /// This peer's own Supporter cosmetics (SUP_* flags, purchase time), sent to the host after
        /// HelloAck so its badge reaches everyone via the roster (a direct join is off any Steam lobby).
        cosmetics: porthole_core::protocol::Cosmetics,
        /// Join through a member instead of connecting to the host: (host, relay). The Steam session
        /// (lobby membership) from the failed direct attempt is kept; only a link to the relay is
        /// opened and the host is routed through it.
        relay: Option<(u64, u64)>,
        /// "Auto-broadcast when possible" but the boot self-test was inconclusive: the subnet
        /// broadcast address to probe each UDP port against before binding, so broadcast turns on
        /// per-port when it actually works. None = do not probe.
        broadcast_probe_addr: Option<std::net::Ipv4Addr>,
    },
    ApprovePort { proto: PortProto, port: u16, local: Option<u16>, bind: Option<std::net::IpAddr> },
    RevokePort { proto: PortProto, port: u16 },
    AddHostPort(Backend),
    /// Change an already-offered port's backend target (host/port) without re-offering it, so a peer
    /// that already approved it keeps its approval. Used for the "Broadcast to LAN" repoint.
    RepointHostPort(Backend),
    RemoveHostPort { proto: PortProto, port: u16 },
    SetGame(Option<String>),
    SetHostPassword(String),
    /// The whole lobby, host included.
    SetMaxPlayers(u32),
    SetHostAccessToken(String),
    SetVisibility(Visibility),
    SendChat(String),
    SendTunnelChat(String),
    Kick(u64),
    /// Porthole's own removal of a player who lacks an addon the lobby needs; not the host's kick.
    RemoveForAddon(u64),
    Ban(u64),
    Unban(u64),
    Invite(u64),
    Uninvite(u64),
    SetSupporterCosmetics { flags: u8, since: Option<u64>, banner: u8, frame: u8, name: u8, badge: u32, tint: u8 },
    SavePresets(String),
    SaveSettings(String),
    ShowKeyboard { x: i32, y: i32, width: i32, height: i32 },
    SetConnectionRoute(RelayMode, porthole_steam::ice::IceConfig),
    QueryRelayPings,
    SetRelayCluster(Option<String>),
    /// Change the manual upload cap live, in kilobits/sec for the whole tunnel (0 = unlimited).
    SetUploadLimit(u32),
    SetDownloadLimit(u32),
    SetGroupPackets(bool),
    /// Reconnect hold in whole seconds; converted to the transport's connected-timeout (ms).
    SetReconnectHold(u32),
    /// Remakes the live links so the settings fixed at connect time apply, staying in the lobby.
    Redial,
    SetBrowserListing { show: bool, description: String, has_password: bool },
    QueryLobbyList,
    CheckLobbies(Vec<(u64, u64)>),
    /// Opaque addon data for the same addon on other members, routed through the host over the
    /// tunnel (`to` = 0 means everyone else).
    SendAddonMsg { addon: String, to: u64, data: Vec<u8> },
    SendAddonDgram { addon: String, to: u64, data: Vec<u8>, held: porthole_core::backlog::Held },
    SetRelayRule(RelayRule),
    ProbeMember(u64),
    /// Without leaving: the new path is set up first, then both ends switch.
    MoveRoute { host: u64, via: Option<u64> },
    RankRelays { host: u64, candidates: Vec<u64> },
    Allow(u64),
    AllowFromMember(u64),
    WithdrawMemberInvite(u64),
    SetMembersMayInvite(bool),
    SetAllowAnonymous(bool),
    SetAvatar { member: u64, rgba: Vec<u8> },
    SetOwnName(String),
    SetLobbyAddons(String),
    /// Host: what players are told about the lobby over the tunnel.
    SetLobbyInfo(porthole_core::protocol::LobbyInfo),
    SetMyAddons(String),
    LookUpAvatars(Vec<u64>),
    SetRelayTest(bool),
    InviteViaHost(u64),
    UninviteViaHost(u64),
    /// Where inbound datagrams for `addon` go: straight to its helper's socket on this thread,
    /// never through the UI. None unregisters.
    SetDgramSink { addon: String, sink: Option<DgramSink> },
    SetAutoApprove { on: bool, ports: HashSet<(PortProto, u16)> },
    RecheckSupporter,
    Stop,
    /// Ends the session and shuts Steam down, then answers and stops the controller: a process that
    /// exits under Steam's running network thread aborts on macOS.
    Exit(std::sync::mpsc::Sender<()>),
}

#[derive(Debug, Clone)]
pub enum Update {
    /// Steam failed to start with every interface fine, so it is not installed or not running.
    SteamMissing,
    /// UseSteam worked: Porthole runs on Steam now.
    LeftAnonymous,
    /// UseSteam found no Steam to use; still anonymous.
    SteamStillMissing,
    SteamId(u64),
    /// The Steam account signed in, sent before anything that account owns.
    Account(u64),
    Language(String),
    OwnsDlc { supporter: bool, since: Option<u64>, halloween: bool, neon: bool, winter: bool },
    OwnAvatar(Option<Vec<u8>>),
    MemberAvatar { steam_id: u64, avatar: Vec<u8> },
    LobbyReady { lobby_id: u64, visibility: Visibility },
    SteamLink(bool),
    VisibilityChanged(Visibility),
    LobbyList(Vec<porthole_steam::transport::LobbyBrowseEntry>),
    LobbyChecked { owner: u64, entry: Option<porthole_steam::transport::LobbyBrowseEntry> },
    OwnVersion(String),
    State(StateEvent),
    Error(String),
    Stopped,
    Link {
        peer: u64,
        up_bps: u64,
        down_bps: u64,
        ping_ms: i32,
        jitter_ms: f32,
        quality: f32,
        quality_remote: f32,
        connecting: bool,
        relayed: bool,
        relay_location: Option<String>,
        relay_ping_ms: i32,
    },
    Member {
        steam_id: u64,
        name: String,
        present: bool,
        is_owner: bool,
        is_you: bool,
        supporter: bool,
        supporter_frame: bool,
        supporter_banner: bool,
        supporter_name: bool,
        supporter_since: Option<u64>,
        banner_style: u8,
        frame_style: u8,
        name_style: u8,
        badge_style: u32,
        banner_tint: u8,
        version: Option<String>,
        relays: porthole_steam::transport::RelayPolicy,
        /// The addons this member runs, "name@version,...", as it published them.
        addons: String,
        avatar: Option<Vec<u8>>,
    },
    Chat { steam_id: u64, name: String, text: String },
    /// How `member` is reached: through `via` (a relay), or directly again (None). On a member
    /// this is about the host; on the host, about each relayed member.
    Via { member: u64, via: Option<u64> },
    /// The mesh cannot move that way; the window rejoins through the member instead.
    MoveRefused { via: Option<u64> },
    MoveFailed,
    /// Steam's estimate of the way to `host`: directly, and through each candidate as
    /// (member, us to them, them to the host), best first. Estimates are from ping locations,
    /// so they exist before any link does; None where a location is unknown.
    RelayRanking { host: u64, direct_ms: Option<i32>, ranked: Vec<(u64, i32, i32)> },
    MembersMayInvite(bool),
    LobbyAddons(String),
    PeerRefused { id: u64, name: String, reason: String, friend: bool },
    LinkSwap { peer: Option<u64>, stage: porthole_steam::transport::SwapStage },
    MemberLinks(Vec<u64>),
    Friends(Vec<FriendInfo>),
    JoinRequested { lobby_id: u64, host_id: u64 },
    Presets(String),
    CloudSettings(Option<String>),
    RelayPings(Vec<RelayPing>),
    RelayAvailable(bool),
    /// The rate controller's settled send rate (bytes/sec), persisted to pre-warm the next launch.
    SettledRate(i32),
}

/// The Steam side of a session: the long-lived client, or a game-server login made per session
/// when the app runs anonymously.
enum Link {
    Client(SteamTransport),
    Anonymous(ServerTransport),
}

impl Link {
    fn own_steam_id(&self) -> u64 {
        match self {
            Link::Client(t) => t.own_steam_id,
            Link::Anonymous(t) => t.own_steam_id,
        }
    }

    /// (name, version) as the tunnel roster and the compat check should see them.
    fn identity(&self, anonymous_name: &str) -> (String, String) {
        match self {
            Link::Client(t) => (t.own_name.clone(), t.own_version.clone()),
            Link::Anonymous(_) => (anonymous_name.to_owned(), porthole_steam::transport::OWN_VERSION.to_string()),
        }
    }

    fn sender(&self) -> Arc<dyn TransportSender> {
        match self {
            Link::Client(t) => t.sender.clone(),
            Link::Anonymous(t) => t.sender.clone(),
        }
    }

    fn command(&self, cmd: SteamCommand) {
        match self {
            Link::Client(t) => t.command(cmd),
            // No lobby, friends or presence behind a game-server login: only the gate is shared.
            Link::Anonymous(t) => match cmd {
                SteamCommand::Ban(id) => t.command(ServerCommand::Ban(id)),
                SteamCommand::Unban(id) => t.command(ServerCommand::Unban(id)),
                SteamCommand::Allow(id) => t.command(ServerCommand::Allow(id)),
                SteamCommand::Uninvite(id) => t.command(ServerCommand::Disallow(id)),
                SteamCommand::SetVisibility(v) => t.command(ServerCommand::SetInviteOnly(v == LobbyVisibility::Private)),
                SteamCommand::SetSessionMembers(ids) => t.command(ServerCommand::SetSessionMembers(ids)),
                SteamCommand::SetRelayPolicy(p) => t.command(ServerCommand::SetRelayPolicy(p)),
                SteamCommand::ConnectMember(id) => t.command(ServerCommand::ConnectMember(id)),
                SteamCommand::MakeTicket { host } => t.command(ServerCommand::MakeTicket { for_id: host }),
                SteamCommand::SetConnectionRoute(mode, ice) => t.command(ServerCommand::SetConnectionRoute(mode, ice)),
                SteamCommand::SetRelayCluster(code) => t.command(ServerCommand::SetRelayCluster(code)),
                SteamCommand::SetUploadLimit(kbps) => t.command(ServerCommand::SetUploadLimit(kbps)),
                SteamCommand::SetGroupPackets(on) => t.command(ServerCommand::SetGroupPackets(on)),
                SteamCommand::SetConnectionTimeout(ms) => t.command(ServerCommand::SetConnectionTimeout(ms)),
                SteamCommand::Redial => t.command(ServerCommand::Redial),
                SteamCommand::TestDeafen(deaf, mute) => t.command(ServerCommand::TestDeafen(deaf, mute)),
                SteamCommand::TestStandby => t.command(ServerCommand::TestStandby),
                SteamCommand::TestRelayRedial => t.command(ServerCommand::TestRelayRedial),
                _ => {}
            },
        }
    }
}

/// An anonymous host has no friends list: its lobby is open to the code or to invited ids.
pub(crate) fn anonymous_visibility(v: Visibility) -> Visibility {
    if v == Visibility::Private { v } else { Visibility::Public }
}

fn to_visibility(v: Visibility) -> LobbyVisibility {
    match v {
        Visibility::Public => LobbyVisibility::Public,
        Visibility::Friends => LobbyVisibility::FriendsOnly,
        Visibility::Private => LobbyVisibility::Private,
    }
}

fn from_visibility(v: LobbyVisibility) -> Visibility {
    match v {
        LobbyVisibility::Public => Visibility::Public,
        LobbyVisibility::FriendsOnly => Visibility::Friends,
        LobbyVisibility::Private => Visibility::Private,
    }
}

enum Active {
    None,
    Host { handle: porthole_core::HostHandle },
    Peer { handle: porthole_core::PeerHandle },
}

impl Active {
    async fn leave(&mut self) {
        match self {
            Active::Peer { handle, .. } => handle.leave().await,
            Active::Host { handle, .. } => handle.shutdown().await,
            Active::None => {}
        }
        *self = Active::None;
    }

    async fn stop(&mut self) {
        match self {
            Active::Host { handle, .. } => handle.shutdown().await,
            Active::Peer { handle, .. } => handle.shutdown().await,
            Active::None => {}
        }
        *self = Active::None;
    }
}

/// The queue to an addon helper's writer thread, shared with the controller so inbound frames
/// never touch the UI. None while the helper is not connected.
pub type DgramSink = Arc<std::sync::Mutex<Option<std::sync::mpsc::SyncSender<porthole_sidecar::Frame>>>>;

/// Queues a frame for the helper; a full queue drops it, a helper that went away is forgotten.
pub fn queue_frame(sink: &mut Option<std::sync::mpsc::SyncSender<porthole_sidecar::Frame>>, frame: porthole_sidecar::Frame) -> bool {
    use std::sync::mpsc::TrySendError;
    match sink.as_ref().map(|queue| queue.try_send(frame)) {
        Some(Ok(())) => true,
        Some(Err(TrySendError::Disconnected(_))) => {
            *sink = None;
            false
        }
        _ => false,
    }
}

struct Wiring<'a> {
    transport: &'a mut Option<Link>,
    events: &'a mut Option<mpsc::Receiver<TransportEvent>>,
    status: &'a mut Option<mpsc::Receiver<SteamStatus>>,
    active: &'a mut Active,
    core_tx: &'a mut Option<mpsc::Sender<TransportEvent>>,
    state: &'a mut Option<broadcast::Receiver<StateEvent>>,
    dgrams: &'a mut Option<broadcast::Receiver<porthole_core::events::Dgram>>,
    pending: &'a mut VecDeque<TransportEvent>,
    stale_boundaries: &'a mut u32,
    relay_mode: &'a mut RelayMode,
    dgram_sinks: &'a mut HashMap<String, DgramSink>,
    mesh: &'a mut Option<Arc<Mesh>>,
    relay_rule: &'a mut RelayRule,
    lobby_addons: &'a mut String,
    my_addons: &'a mut String,
    relay_test: &'a mut bool,
    /// Followed live: the startup config's copy goes stale as soon as it is edited in Settings.
    anonymous_name: &'a mut String,
}

/// A relay cannot forge the Steam ticket, so relayed members meet the direct-link gate.
fn admission_for(t: &Link) -> porthole_core::transport::mesh::Admission {
    use porthole_core::transport::mesh::Verdict;
    let validate = ticket_checker(t);
    Arc::new(move |member, _via, ticket: &[u8]| {
        if ticket.is_empty() && !porthole_steam::transport::is_game_server(member) {
            return Verdict::Deny;
        }
        validate(member, ticket.to_vec());
        Verdict::Pending
    })
}

/// The answer comes back as TicketResult.
fn ticket_checker(t: &Link) -> Arc<dyn Fn(u64, Vec<u8>) + Send + Sync> {
    match t {
        Link::Client(c) => {
            let commands = c.command_sender();
            Arc::new(move |member, ticket| {
                let _ = commands.send(SteamCommand::ValidateTicket { member, ticket });
            })
        }
        Link::Anonymous(a) => {
            let commands = a.command_sender();
            Arc::new(move |member, ticket| {
                let _ = commands.send(ServerCommand::ValidateTicket { member, ticket });
            })
        }
    }
}

/// A game-server login has no Steam friends, so friends-only carries no one.
fn wire_rule(rule: RelayRule, t: &Link) -> u8 {
    use porthole_core::protocol::{RELAY_ANYONE, RELAY_FRIENDS, RELAY_OFF};
    match (rule, t) {
        (RelayRule::Off, _) | (RelayRule::Friends, Link::Anonymous(_)) => RELAY_OFF,
        (RelayRule::Friends, _) => RELAY_FRIENDS,
        (RelayRule::Anyone, _) => RELAY_ANYONE,
    }
}

fn relay_policy(rule: RelayRule) -> porthole_steam::transport::RelayPolicy {
    use porthole_steam::transport::RelayPolicy;
    match rule {
        RelayRule::Off => RelayPolicy::Off,
        RelayRule::Friends => RelayPolicy::Friends,
        RelayRule::Anyone => RelayPolicy::Anyone,
    }
}

/// Queues an inbound addon frame for its helper's writer. A helper that is not reading fast
/// enough loses the frame, which is what unreliable delivery means.
fn deliver_dgram(sinks: &HashMap<String, DgramSink>, addon: &str, from: u64, data: &[u8]) {
    let Some(sink) = sinks.get(addon) else { return };
    let Ok(mut guard) = sink.lock() else { return };
    queue_frame(&mut guard, porthole_sidecar::Frame::Dgram { member: from, data: data.to_vec() });
}

pub async fn run(
    mut cfg: Config,
    mut commands: mpsc::UnboundedReceiver<Command>,
    updates: mpsc::Sender<Update>,
) {
    let mut transport: Option<Link> = None;
    let mut events: Option<mpsc::Receiver<TransportEvent>> = None;
    let mut status: Option<mpsc::Receiver<SteamStatus>> = None;
    let mut active = Active::None;
    // The links this side holds, from the transport's per-peer stats, reported to the session's
    // core every few seconds for the route map. A link not refreshed in a while has gone.
    let mut links: HashMap<u64, (std::time::Instant, porthole_core::protocol::Link)> = HashMap::new();
    let mut links_reported = std::time::Instant::now();
    // Too soon after the last report: waits for the next slot, not another change.
    let mut links_pending = false;
    let mut member_links: Vec<u64> = Vec::new();
    let mut roster_ids: Vec<u64> = Vec::new();
    let mut routes: HashMap<u64, u64> = HashMap::new();
    let mut core_tx: Option<mpsc::Sender<TransportEvent>> = None;
    let mut state: Option<broadcast::Receiver<StateEvent>> = None;
    let mut dgrams: Option<broadcast::Receiver<porthole_core::events::Dgram>> = None;
    let mut pending: VecDeque<TransportEvent> = VecDeque::new();
    // Session-start/stop commands we have sent whose SessionBoundary has not
    // come back yet; events pulled while this is nonzero predate the current
    // session and are dropped instead of reaching the new core.
    let mut stale_boundaries: u32 = 0;
    // Tracked here (not just forwarded) so a toggle made while the transport
    // is down still applies when a later host/join starts it.
    let mut relay_mode = cfg.relay_mode;
    let mut anonymous_name = cfg.anonymous_name.clone();
    let mut dgram_sinks: HashMap<String, DgramSink> = HashMap::new();
    let mut mesh: Option<Arc<Mesh>> = None;
    let mut relay_rule = cfg.relay_through_me;
    let mut lobby_addons = String::new();
    let mut my_addons = String::new();
    let mut relay_test = cfg.relay_test;

    // Start the shared transport up front so friends are available while idle.
    // If Steam is not running we carry on and retry on the first host or join.
    // Anonymous mode logs on per session instead, so nothing starts here.
    if !cfg.anonymous && !cfg.outside_steam {
        match ensure_transport(&cfg, relay_mode, &mut transport, &mut events, &mut status, false) {
            Ok(()) => {
                if let Some(t) = &transport {
                    send_identity(t, &updates).await;
                }
            }
            Err(e) => {
                let _ = updates.send(steam_failure(&e)).await;
            }
        }
    }

    loop {
        let want_pull = core_tx.is_some() && pending.is_empty() && events.is_some();
        let want_deliver = !pending.is_empty() && core_tx.is_some();

        let next_report = tokio::time::Instant::from_std(links_reported + LINK_REPORT_EVERY);
        tokio::select! {
            _ = tokio::time::sleep_until(next_report), if links_pending => {
                links_reported = std::time::Instant::now();
                links_pending = false;
                report_links(&active, &links).await;
            }
            cmd = commands.recv() => match cmd {
                Some(Command::Exit(done)) => {
                    // Quitting is leaving: the host hears it, or it would take us for dropped.
                    active.leave().await;
                    // Joins the pump, which closes the connections and shuts Steam down.
                    drop(transport.take());
                    porthole_steam::server::shut_down();
                    let _ = done.send(());
                    break;
                }
                Some(Command::GoAnonymous) => {
                    active.leave().await;
                    cfg.anonymous = true;
                    transport = None;
                    events = None;
                    status = None;
                }
                Some(Command::SetConnectionRoute(mode, ice)) => {
                    if let Err(error) = ice.validate() {
                        let _ = updates.send(Update::Error(error.to_string())).await;
                        continue;
                    }
                    relay_mode = mode;
                    cfg.relay_mode = mode;
                    cfg.ice = ice.clone();
                    send_transport(&transport, SteamCommand::SetConnectionRoute(mode, ice));
                }
                Some(Command::UseSteam) => {
                    active.leave().await;
                    porthole_steam::server::shut_down();
                    transport = None;
                    events = None;
                    status = None;
                    match ensure_transport(&cfg, relay_mode, &mut transport, &mut events, &mut status, true) {
                        Ok(()) => {
                            cfg.anonymous = false;
                            cfg.outside_steam = false;
                            let _ = updates.send(Update::LeftAnonymous).await;
                            if let Some(t) = &transport {
                                send_identity(t, &updates).await;
                            }
                        }
                        Err(e) => {
                            crate::logbook::line(&format!("leaving anonymous mode: {e}"));
                            let _ = updates.send(Update::SteamStillMissing).await;
                        }
                    }
                }
                Some(cmd) => {
                    // The window saves each setting as it changes; a session starts from what it saved,
                    // not from what was there at launch.
                    // The last session's links are not this one's to report.
                    if matches!(cmd, Command::Stop | Command::StartHost { .. } | Command::StartPeer { .. }) {
                        links.clear();
                    }
                    if matches!(cmd, Command::StartHost { .. } | Command::StartPeer { .. }) {
                        let mut saved = Config::load();
                        (saved.anonymous, saved.outside_steam) = (cfg.anonymous, cfg.outside_steam);
                        cfg = saved;
                    }
                    let wiring = Wiring {
                        transport: &mut transport,
                        events: &mut events,
                        status: &mut status,
                        active: &mut active,
                        core_tx: &mut core_tx,
                        state: &mut state,
                        dgrams: &mut dgrams,
                        pending: &mut pending,
                        stale_boundaries: &mut stale_boundaries,
                        relay_mode: &mut relay_mode,
                        dgram_sinks: &mut dgram_sinks,
                        mesh: &mut mesh,
                        relay_rule: &mut relay_rule,
                        lobby_addons: &mut lobby_addons,
                        my_addons: &mut my_addons,
                        relay_test: &mut relay_test,
                        anonymous_name: &mut anonymous_name,
                    };
                    handle_command(cmd, &cfg, wiring, &updates).await;
                }
                None => break,
            },
            ev = async { events.as_mut().unwrap().recv().await }, if want_pull => {
                match ev {
                    Some(TransportEvent::SessionBoundary) => {
                        stale_boundaries = stale_boundaries.saturating_sub(1);
                    }
                    Some(ev) => {
                        if stale_boundaries == 0 {
                            // The mesh decides what the core sees: an envelope for someone else is
                            // forwarded here and yields nothing, a relayed member appears as its own peer.
                            match (&mesh, transport.as_ref()) {
                                (Some(m), Some(t)) => {
                                    let link: Arc<dyn TransportSender> = t.sender();
                                    let outs = m.filter(ev, &link);
                                    let mut now_linked = m.member_links();
                                    now_linked.sort_unstable();
                                    if now_linked != member_links {
                                        for gone in member_links.iter().filter(|p| !now_linked.contains(p)) {
                                            links.remove(gone);
                                        }
                                        member_links = now_linked.clone();
                                        let _ = updates.send(Update::MemberLinks(now_linked)).await;
                                    }
                                    if !m.take_failed_moves().is_empty() {
                                        crate::logbook::line("route: the move did not get through, staying on the current path");
                                        let _ = updates.send(Update::MoveFailed).await;
                                    }
                                    let now_routes: HashMap<u64, u64> = m.routes().into_iter().collect();
                                    if now_routes != routes {
                                        for (member, via) in &now_routes {
                                            if routes.get(member) != Some(via) {
                                                let _ = updates.send(Update::Via { member: *member, via: Some(*via) }).await;
                                            }
                                        }
                                        for member in routes.keys().filter(|p| !now_routes.contains_key(p)) {
                                            let _ = updates.send(Update::Via { member: *member, via: None }).await;
                                        }
                                        routes = now_routes;
                                    }
                                    // Tell the UI how a member is reached whenever that changes, so a
                                    // relayed member or a relayed host is never silently so.
                                    for out in &outs {
                                        let (member, gone) = match out {
                                            TransportEvent::PeerConnected(p) => (*p, false),
                                            TransportEvent::PeerDisconnected(p, _) => (*p, true),
                                            _ => continue,
                                        };
                                        if gone {
                                            links.remove(&member);
                                        }
                                        let via = if gone { None } else { m.relay_of(member).or(m.route_of(member)) };
                                        if via.is_some() || gone {
                                            let _ = updates.send(Update::Via { member, via }).await;
                                        }
                                    }
                                    pending.extend(outs);
                                }
                                _ => pending.push_back(ev),
                            }
                        }
                    }
                    None => events = None,
                }
            }
            // reserve_owned on a clone so the permit does not borrow core_tx
            // across the select; still resolves only when the core has room.
            permit = async { core_tx.as_ref().unwrap().clone().reserve_owned().await }, if want_deliver => {
                match permit {
                    Ok(permit) => {
                        if let Some(ev) = pending.pop_front() {
                            permit.send(ev);
                        }
                    }
                    Err(_) => {
                        core_tx = None;
                        pending.clear();
                    }
                }
            }
            st = async { status.as_mut().unwrap().recv().await }, if status.is_some() => {
                match st {
                    // Ticket traffic is for the mesh. A member: its own proof to introduce itself
                    // with, then Steam's verdict on the host's proof. The host: Steam's verdict on
                    // a joiner, then its own proof for that joiner, sent ahead of admitting it.
                    Some(SteamStatus::Ticket { for_id, bytes }) => {
                        if let Some(m) = &mesh {
                            let bytes = bytes::Bytes::from(bytes);
                            if m.is_host() {
                                m.introduce_to(for_id, bytes);
                                let outs = m.admit(for_id, true);
                                if !outs.is_empty() {
                                    let _ = updates.send(Update::Via { member: for_id, via: m.relay_of(for_id) }).await;
                                }
                                pending.extend(outs);
                            } else {
                                pending.extend(m.set_ticket(bytes));
                            }
                        }
                    }
                    Some(SteamStatus::FriendInLobby(friend)) => {
                        if let Some(m) = &mesh {
                            m.vouch_seen(friend);
                        }
                    }
                    Some(SteamStatus::TicketResult { member, ok }) => {
                        if let (Some(m), Some(t)) = (&mesh, transport.as_ref()) {
                            if m.is_host() {
                                if ok {
                                    t.command(SteamCommand::MakeTicket { host: member });
                                } else {
                                    pending.extend(m.admit(member, false));
                                }
                            } else {
                                pending.extend(m.admit_host(ok));
                            }
                        }
                    }
                    Some(SteamStatus::Link(s)) => {
                        if !s.connecting {
                            let link = porthole_core::protocol::Link {
                                peer: s.peer,
                                relayed: s.relayed,
                                pop: s.relay_pop,
                                remote_pop: s.remote_pop,
                                ms: s.ping_ms.clamp(0, u16::MAX as i32) as u16,
                            };
                            links.insert(s.peer, (std::time::Instant::now(), link));
                        }
                        if links_reported.elapsed() >= LINK_REPORT_EVERY {
                            links_reported = std::time::Instant::now();
                            links_pending = false;
                            report_links(&active, &links).await;
                        } else {
                            links_pending = true;
                        }
                        forward_status(SteamStatus::Link(s), &updates).await;
                    }
                    Some(st) => forward_status(st, &updates).await,
                    None => status = None,
                }
            }
            ev = async { state.as_mut().unwrap().recv().await }, if state.is_some() => {
                match ev {
                    // Members may link directly; the host's roster decides who counts.
                    Ok(StateEvent::Roster { members }) => {
                        let ids: Vec<u64> = members.iter().map(|(id, _, _)| *id).collect();
                        if ids != roster_ids {
                            eprintln!("member link: session members {ids:?}");
                            roster_ids = ids.clone();
                        }
                        if let Some(m) = &mesh {
                            m.set_members(ids.iter().copied());
                        }
                        if let Some(t) = &transport {
                            t.command(SteamCommand::SetSessionMembers(ids));
                        }
                        let _ = updates.send(Update::State(StateEvent::Roster { members })).await;
                    }
                    Ok(StateEvent::LinkCapabilities { peer, capabilities }) => {
                        if let Some(m) = &mesh {
                            m.set_link_caps(peer, capabilities);
                        }
                    }
                    // The host named the game over the tunnel (a headless host has no lobby to carry
                    // it); publish it as our Steam status through the transport.
                    Ok(StateEvent::LobbyInfo(info)) => {
                        if let Some(Link::Client(t)) = &transport {
                            t.command(SteamCommand::HostLobby(info.lobby));
                        }
                        let _ = updates.send(Update::State(StateEvent::LobbyInfo(info))).await;
                    }
                    Ok(StateEvent::HostGame { name }) => {
                        if let Some(t) = &transport {
                            t.command(SteamCommand::SetPeerGame(
                                (!name.is_empty()).then(|| name.clone()),
                            ));
                        }
                        let _ = updates.send(Update::State(StateEvent::HostGame { name })).await;
                    }
                    Ok(ev) => {
                        let _ = updates.send(Update::State(ev)).await;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => state = None,
                }
            }
            d = async { dgrams.as_mut().unwrap().recv().await }, if dgrams.is_some() => {
                match d {
                    // Data-plane frames go straight to the addon's helper; the UI never sees them.
                    Ok(d) => deliver_dgram(&dgram_sinks, &d.addon, d.from, &d.data),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => dgrams = None,
                }
            }
        }
    }
    active.stop().await;
}

/// Steam may have come up only now, for another account than the one these settings were read
/// for: the session runs on that account's own. The window switches the file.
fn signed_in(cfg: &Config, t: &Link) -> Option<Config> {
    match t {
        Link::Client(t) => cfg.signed_in(t.own_steam_id),
        Link::Anonymous(_) => None,
    }
}

async fn send_identity(t: &Link, updates: &mpsc::Sender<Update>) {
    if let Link::Client(t) = t {
        let _ = updates.send(Update::Account(t.own_steam_id)).await;
    }
    let _ = updates.send(Update::SteamId(t.own_steam_id())).await;
    match t {
        Link::Client(t) => {
            let _ = updates.send(Update::Language(t.own_language.clone())).await;
            let _ = updates
                .send(Update::OwnsDlc { supporter: t.owns_supporter, since: t.supporter_since, halloween: t.owns_halloween, neon: t.owns_neon, winter: t.owns_winter })
                .await;
            let _ = updates.send(Update::OwnAvatar(t.own_avatar.clone())).await;
        }
        Link::Anonymous(_) => {
            let _ = updates.send(Update::OwnsDlc { supporter: false, since: None, halloween: false, neon: false, winter: false }).await;
            let _ = updates.send(Update::OwnVersion(porthole_steam::transport::OWN_VERSION.to_string())).await;
        }
    }
}

async fn forward_status(st: SteamStatus, updates: &mpsc::Sender<Update>) {
    let update = match st {
        // Ticket traffic never reaches the UI; the run loop hands it to the mesh before calling here.
        SteamStatus::Ticket { .. } | SteamStatus::TicketResult { .. } | SteamStatus::FriendInLobby(_) | SteamStatus::Tick(_) => return,
        SteamStatus::RelayRanking { host, direct_ms, ranked } => Update::RelayRanking { host, direct_ms, ranked },
        SteamStatus::MembersMayInvite(on) => Update::MembersMayInvite(on),
        SteamStatus::LobbyAddons(list) => Update::LobbyAddons(list),
        SteamStatus::LobbyList(entries) => Update::LobbyList(entries),
        SteamStatus::LobbyChecked { owner, entry } => Update::LobbyChecked { owner, entry },
        SteamStatus::OwnVersion(v) => Update::OwnVersion(v),
        SteamStatus::SteamLink(up) => Update::SteamLink(up),
        SteamStatus::LobbyReady { lobby_id, visibility, .. } => {
            Update::LobbyReady { lobby_id, visibility: from_visibility(visibility) }
        }
        SteamStatus::VisibilityChanged(v) => Update::VisibilityChanged(from_visibility(v)),
        SteamStatus::Error(e) => Update::Error(e),
        SteamStatus::Member {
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
        } => Update::Member {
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
        },
        SteamStatus::Chat { steam_id, name, text } => Update::Chat { steam_id, name, text },
        SteamStatus::PeerRefused { id, name, reason, friend } => Update::PeerRefused { id, name, reason, friend },
        SteamStatus::LinkSwap { peer, stage } => Update::LinkSwap { peer, stage },
        SteamStatus::Link(s) => Update::Link {
            quality_remote: s.quality_remote,
            peer: s.peer,
            up_bps: s.out_bytes_per_sec.max(0.0) as u64,
            down_bps: s.in_bytes_per_sec.max(0.0) as u64,
            ping_ms: s.ping_ms.max(0),
            jitter_ms: s.jitter_ms,
            quality: s.quality,
            connecting: s.connecting,
            relayed: s.relayed,
            relay_location: s.relay_location,
            relay_ping_ms: s.relay_ping_ms,
        },
        SteamStatus::Friends(list) => Update::Friends(list),
        SteamStatus::JoinRequested { lobby_id, host_id } => {
            Update::JoinRequested { lobby_id, host_id }
        }
        SteamStatus::Presets(blob) => Update::Presets(blob),
        SteamStatus::CloudSettings(blob) => Update::CloudSettings(blob),
        SteamStatus::RelayPings(pings) => Update::RelayPings(pings),
        SteamStatus::RelayAvailable(ok) => Update::RelayAvailable(ok),
        SteamStatus::DlcOwnership { supporter, since, halloween, neon, winter } => Update::OwnsDlc { supporter, since, halloween, neon, winter },
        SteamStatus::OwnAvatar(avatar) => Update::OwnAvatar(avatar),
        SteamStatus::MemberAvatar { steam_id, avatar } => Update::MemberAvatar { steam_id, avatar },
        SteamStatus::SettledRate(r) => Update::SettledRate(r),
    };
    let _ = updates.send(update).await;
}

/// A fresh game-server login for this session: listening as a host, or dialing `dial`.
fn start_anonymous(
    cfg: &Config,
    relay_mode: RelayMode,
    relay_test: bool,
    dial: Option<u64>,
    via: Option<u64>,
    transport: &mut Option<Link>,
    events: &mut Option<mpsc::Receiver<TransportEvent>>,
    status: &mut Option<mpsc::Receiver<SteamStatus>>,
) -> Result<(), String> {
    *transport = None;
    *events = None;
    *status = None;
    let server = ServerConfig { steam: cfg.steam_config(relay_mode), token: None, allow: HashSet::new(), invite_only: dial.is_none() && cfg.visibility == Visibility::Private, test_unreachable: relay_test, keep_login: true };
    crate::logbook::line(&format!("anonymous game-server login ({})", if dial.is_some() { "player" } else { "host" }));
    let started = match (dial, via) {
        (Some(host), Some(via)) => ServerTransport::dial_via(server, host, via),
        (Some(host), None) => ServerTransport::dial(server, host),
        (None, _) => ServerTransport::start(server),
    };
    let mut t = started.map_err(|e| {
        crate::logbook::line(&format!("anonymous login failed: {e}"));
        e.to_string()
    })?;
    *events = Some(t.take_events());
    *status = Some(t.take_status());
    *transport = Some(Link::Anonymous(t));
    Ok(())
}

/// Raw detail is already logged; the user gets a localized message, or the anonymous offer when
/// Steam is simply not there.
fn steam_failure(e: &SteamTransportError) -> Update {
    match e {
        SteamTransportError::Init(_) => Update::SteamMissing,
        _ => Update::Error(super::i18n::tr("err_steam_init").to_string()),
    }
}

fn ensure_transport(
    cfg: &Config,
    relay_mode: RelayMode,
    transport: &mut Option<Link>,
    events: &mut Option<mpsc::Receiver<TransportEvent>>,
    status: &mut Option<mpsc::Receiver<SteamStatus>>,
    // True only when the user actively asked to host or join (not the idle startup probe). Gates
    // whether a missing-interface failure is recorded for the next-launch report prompt: see below.
    user_initiated: bool,
) -> Result<(), SteamTransportError> {
    if transport.is_some() {
        return Ok(());
    }
    crate::logbook::line(&format!("starting steam transport (app {})", cfg.effective_app_id()));
    let mut t = match cfg.start_steam(relay_mode) {
        Ok(t) => t,
        Err(e) => {
            crate::logbook::line(&format!("steam transport failed: {e}"));
            // Mark a HANDLED init failure only when the user tried to host or join: the idle startup probe
            // runs while Steam may still be starting and an interface is briefly null, and marking that
            // would nag people for a non-bug. "Steam not running" is an Init error, never InterfaceMissing.
            if user_initiated
                && let SteamTransportError::InterfaceMissing(iface) = &e
            {
                crate::logbook::note_steam_init_failure(iface);
            }
            return Err(e);
        }
    };
    crate::logbook::line("steam transport ready");
    // Steam is up and served every interface: clear any pending failure marker, so a transient
    // failure that recovers this session never surfaces as a report prompt next launch. A PREVIOUS
    // run's failure is already captured into memory at startup, so this does not suppress that prompt.
    crate::logbook::clear_steam_init_failure();
    *events = Some(t.take_events());
    *status = Some(t.take_status());
    *transport = Some(Link::Client(t));
    Ok(())
}

/// Fresh per-session event channel. Anything already pulled belongs to the
/// prior session (the pump marks the switch with a SessionBoundary, counted by
/// the caller), so the pending slot is dropped rather than delivered.
fn new_session_channel(w: &mut Wiring) -> mpsc::Receiver<TransportEvent> {
    w.pending.clear();
    let (tx, rx) = mpsc::channel(4096);
    *w.core_tx = Some(tx);
    rx
}

async fn handle_command(cmd: Command, cfg: &Config, mut w: Wiring<'_>, updates: &mpsc::Sender<Update>) {
    match cmd {
        // Handled in the loop, which owns the config.
        Command::GoAnonymous | Command::UseSteam | Command::SetConnectionRoute(..) | Command::Exit(_) => {}
        Command::StartHost { backends, visibility, max_peers, password, access_token, game } => {
            // Hosting from inside someone's lobby is leaving it.
            w.active.leave().await;
            if cfg.anonymous {
                if let Err(e) = start_anonymous(cfg, *w.relay_mode, false, None, None, w.transport, w.events, w.status) {
                    let _ = updates.send(Update::Error(format!("{} ({e})", super::i18n::tr("err_anonymous_login")))).await;
                    return;
                }
            } else if let Err(e) = ensure_transport(cfg, *w.relay_mode, w.transport, w.events, w.status, true) {
                let _ = updates.send(steam_failure(&e)).await;
                return;
            }
            let t = w.transport.as_ref().expect("transport present");
            let theirs = signed_in(cfg, t);
            let cfg = theirs.as_ref().unwrap_or(cfg);
            if cfg.anonymous {
                t.command(SteamCommand::SetVisibility(to_visibility(visibility)));
            }
            send_identity(t, updates).await;
            t.command(SteamCommand::SetLobbyAddons(w.lobby_addons.clone()));
            t.command(SteamCommand::SetMyAddons(w.my_addons.clone()));
            t.command(SteamCommand::SetAllowAnonymous(cfg.allow_anonymous));
            match t {
                Link::Client(_) => {
                    t.command(SteamCommand::Host { visibility: to_visibility(visibility), max_peers, game });
                    *w.stale_boundaries += 1;
                }
                // Logged on and listening already; there is no lobby to wait for.
                Link::Anonymous(_) => {
                    let _ = updates.send(Update::LobbyReady { lobby_id: 0, visibility: anonymous_visibility(visibility) }).await;
                }
            }
            let mesh = Mesh::for_host(t.own_steam_id());
            mesh.set_relay(wire_rule(*w.relay_rule, t) != porthole_core::protocol::RELAY_OFF);
            mesh.set_admission(admission_for(t));
            mesh.set_limits(cfg.rate_limits.limits());
            mesh.set_password(&password);
            mesh.set_token(&access_token);
            let sender: Arc<dyn TransportSender> = mesh.clone();
            *w.mesh = Some(mesh);
            let (own_name, own_version) = t.identity(w.anonymous_name);
            let host_cfg = HostConfig {
                backends,
                // The core counts the players who join; the limit counts the host too.
                max_peers: max_peers.saturating_sub(1) as usize,
                password,
                access_token,
                own_id: t.own_steam_id(),
                own_name,
                own_version,
                own_addons: w.my_addons.clone(),
                download_limit_kbps: cfg.download_limit_kbps,
                limits: cfg.rate_limits.limits(),
                ..Default::default()
            };
            let host_rule = wire_rule(*w.relay_rule, t);
            let rx = new_session_channel(&mut w);
            let (core, handle) = HostCore::new(sender, rx, host_cfg);
            *w.state = Some(handle.subscribe());
            *w.dgrams = Some(handle.subscribe_dgrams());
            tokio::spawn(core.run());
            handle.set_relay_rule(host_rule).await;
            *w.active = Active::Host { handle };
        }
        Command::StartPeer {
            target,
            auto_approve,
            auto_approve_ports,
            bind,
            broadcast_bind,
            password,
            show_game,
            cosmetics,
            broadcast_probe_addr,
            relay,
        } => {
            w.active.stop().await;
            if cfg.anonymous {
                let host = match &target {
                    porthole_steam::transport::SteamMode::DirectConnect { steam_id } => *steam_id,
                    _ => {
                        let _ = updates.send(Update::Error(super::i18n::tr("err_anonymous_needs_code").to_string())).await;
                        return;
                    }
                };
                if let Err(e) = start_anonymous(cfg, *w.relay_mode, *w.relay_test, Some(host), relay.map(|(_, via)| via), w.transport, w.events, w.status) {
                    let _ = updates.send(Update::Error(format!("{} ({e})", super::i18n::tr("err_anonymous_login")))).await;
                    return;
                }
            } else if let Err(e) = ensure_transport(cfg, *w.relay_mode, w.transport, w.events, w.status, true) {
                let _ = updates.send(steam_failure(&e)).await;
                return;
            }
            let t = w.transport.as_ref().expect("transport present");
            let theirs = signed_in(cfg, t);
            let cfg = theirs.as_ref().unwrap_or(cfg);
            send_identity(t, updates).await;
            t.command(SteamCommand::SetMyAddons(w.my_addons.clone()));
            t.command(SteamCommand::SetTestUnreachable(*w.relay_test));
            // The dialed id is the host; the first link to come up need not be its.
            let dialed = match &target {
                porthole_steam::transport::SteamMode::DirectConnect { steam_id } => Some(*steam_id),
                _ => None,
            };
            // A relayed join keeps the Steam session of the failed direct attempt (the lobby
            // membership is what makes us admissible) and only opens the link to the relay; a plain
            // join starts a fresh session, whose boundary discards anything still queued. The
            // anonymous login dialed the host already and sends no boundary.
            if relay.is_none() && let Link::Client(_) = t {
                t.command(porthole_steam::transport::mode_command(target, show_game));
                *w.stale_boundaries += 1;
            }
            let mesh = Mesh::new(t.own_steam_id(), relay.map(|(host, _)| host).or(dialed));
            mesh.set_want_link(want_link(t));
            if let Link::Client(_) = t {
                mesh.set_vouches(Arc::new(porthole_steam::transport::is_steam_friend));
            }
            mesh.set_relay(wire_rule(*w.relay_rule, t) != porthole_core::protocol::RELAY_OFF);
            mesh.set_password(&password);
            if relay.is_some() {
                // The host must prove itself back through the relay; a relay posing as the host
                // fails Steam's check and the join moves on.
                mesh.set_verify(verify_host(t));
            }
            let sender: Arc<dyn TransportSender> = mesh.clone();
            *w.mesh = Some(mesh.clone());
            let bind_addr = bind.parse().unwrap_or_else(|_| [127, 0, 0, 1].into());
            let (own_name, own_version) = t.identity(w.anonymous_name);
            let peer_cfg = PeerConfig {
                bind_addr,
                auto_approve,
                auto_approve_ports,
                remap: HashMap::new(),
                password,
                own_name,
                own_version,
                own_addons: w.my_addons.clone(),
                broadcast_bind,
                own_cosmetics: cosmetics,
                broadcast_probe_addr,
                download_limit_kbps: cfg.download_limit_kbps,
                relay_rule: wire_rule(*w.relay_rule, t),
                ..Default::default()
            };
            if let Some((host, via)) = relay {
                match t {
                    // The proof comes first, so the mesh introduces us before the core says hello.
                    Link::Client(_) => {
                        mesh.expect_ticket();
                        t.command(SteamCommand::MakeTicket { host });
                        t.command(SteamCommand::ConnectMember(via));
                    }
                    // No Steam account to prove; the transport dials the relay itself.
                    Link::Anonymous(_) => {
                        let _ = mesh.set_ticket(bytes::Bytes::new());
                    }
                }
            }
            let rx = new_session_channel(&mut w);
            let (core, handle) = PeerCore::new(sender, rx, peer_cfg);
            *w.state = Some(handle.subscribe());
            *w.dgrams = Some(handle.subscribe_dgrams());
            tokio::spawn(core.run());
            *w.active = Active::Peer { handle };
            if let Some((host, via)) = relay {
                w.pending.extend(mesh.set_route(host, via));
                let _ = updates.send(Update::Via { member: host, via: Some(via) }).await;
            }
        }
        Command::ApprovePort { proto, port, local, bind } => {
            if let Active::Peer { handle, .. } = w.active {
                handle.approve(proto, port, local, bind).await;
            }
        }
        Command::RevokePort { proto, port } => {
            if let Active::Peer { handle, .. } = w.active {
                handle.revoke(proto, port).await;
            }
        }
        Command::SetAutoApprove { on, ports } => {
            if let Active::Peer { handle, .. } = w.active {
                handle.set_auto_approve(on, ports).await;
            }
        }
        Command::AddHostPort(backend) => {
            if let Active::Host { handle } = w.active {
                handle.add_backend(backend).await;
            }
        }
        Command::RepointHostPort(backend) => {
            if let Active::Host { handle } = w.active {
                handle.repoint_backend(backend).await;
            }
        }
        Command::RemoveHostPort { proto, port } => {
            if let Active::Host { handle } = w.active {
                handle.remove_backend(proto, port).await;
            }
        }
        Command::SetGame(game) => send_transport(w.transport, SteamCommand::SetGame(game)),
        Command::SetVisibility(v) => {
            send_transport(w.transport, SteamCommand::SetVisibility(to_visibility(v)))
        }
        Command::SetHostPassword(pw) => {
            if let Active::Host { handle } = w.active {
                if let Some(m) = w.mesh.as_ref() {
                    m.set_password(&pw);
                }
                handle.set_password(pw).await;
            }
        }
        Command::SetMaxPlayers(limit) => {
            send_transport(w.transport, SteamCommand::SetMaxPlayers(limit));
            if let Active::Host { handle } = w.active {
                handle.set_max_peers(limit.saturating_sub(1) as usize).await;
            }
        }
        Command::SetHostAccessToken(token) => {
            if let Active::Host { handle } = w.active {
                if let Some(m) = w.mesh.as_ref() {
                    m.set_token(&token);
                }
                handle.set_access_token(token).await;
            }
        }
        Command::SendChat(text) => send_transport(w.transport, SteamCommand::Chat(text)),
        Command::SendTunnelChat(text) => match w.active {
            Active::Host { handle } => handle.send_chat(text).await,
            Active::Peer { handle } => handle.send_chat(text).await,
            Active::None => {}
        },
        Command::Kick(peer) => {
            if let Active::Host { handle } = w.active {
                handle.kick(peer).await;
            }
        }
        Command::RemoveForAddon(peer) => {
            if let Active::Host { handle } = w.active {
                handle.remove_for_addon(peer).await;
            }
        }
        Command::Ban(peer) => {
            if let Active::Host { handle } = w.active {
                handle.ban(peer).await;
            }
            send_transport(w.transport, SteamCommand::Ban(peer));
        }
        Command::Unban(peer) => send_transport(w.transport, SteamCommand::Unban(peer)),
        Command::Invite(peer) => send_transport(w.transport, SteamCommand::Invite(peer)),
        Command::Uninvite(peer) => send_transport(w.transport, SteamCommand::Uninvite(peer)),
        Command::SetSupporterCosmetics { flags, since, banner, frame, name, badge, tint } => {
            // The transport publishes it as Steam lobby member data (for co-lobby members); the core
            // ALSO carries it over the tunnel - the host in its roster, a peer via PeerCosmetics - so
            // a direct-joined member's badge reaches everyone off any shared Steam lobby.
            let cosmetics = porthole_core::protocol::Cosmetics { flags, since: since.unwrap_or(0), banner, frame, name, badge, tint };
            match w.active {
                Active::Host { handle } => handle.set_own_cosmetics(cosmetics).await,
                Active::Peer { handle } => handle.set_own_cosmetics(cosmetics).await,
                Active::None => {}
            }
            send_transport(w.transport, SteamCommand::SetSupporterCosmetics { flags, since, banner, frame, name, badge, tint })
        }
        Command::SavePresets(blob) => send_transport(w.transport, SteamCommand::SavePresets(blob)),
        Command::SaveSettings(blob) => send_transport(w.transport, SteamCommand::SaveSettings(blob)),
        Command::ShowKeyboard { x, y, width, height } => {
            send_transport(w.transport, SteamCommand::ShowKeyboard { x, y, width, height })
        }
        Command::RecheckSupporter => {
            send_transport(w.transport, SteamCommand::RecheckSupporter)
        }
        Command::QueryRelayPings => send_transport(w.transport, SteamCommand::QueryRelayPings),
        Command::SetRelayCluster(code) => {
            send_transport(w.transport, SteamCommand::SetRelayCluster(code))
        }
        Command::SetUploadLimit(kbps) => {
            send_transport(w.transport, SteamCommand::SetUploadLimit(kbps))
        }
        Command::SetDownloadLimit(kbps) => match w.active {
            Active::Host { handle } => handle.set_download_limit(kbps).await,
            Active::Peer { handle } => handle.set_download_limit(kbps).await,
            Active::None => {}
        },
        Command::SetGroupPackets(on) => {
            send_transport(w.transport, SteamCommand::SetGroupPackets(on))
        }
        Command::SetReconnectHold(secs) => {
            send_transport(w.transport, SteamCommand::SetConnectionTimeout(secs as i32 * 1000))
        }
        Command::Redial => send_transport(w.transport, SteamCommand::Redial),
        Command::SetBrowserListing { show, description, has_password } => {
            send_transport(w.transport, SteamCommand::SetBrowserListing { show, description, has_password })
        }
        Command::QueryLobbyList => send_transport(w.transport, SteamCommand::QueryLobbyList),
        Command::CheckLobbies(pairs) => send_transport(w.transport, SteamCommand::CheckLobbies(pairs)),
        Command::SendAddonMsg { addon, to, data } => match w.active {
            Active::Host { handle } => handle.send_addon_msg(addon, to, bytes::Bytes::from(data)).await,
            Active::Peer { handle } => handle.send_addon_msg(addon, to, bytes::Bytes::from(data)).await,
            Active::None => {}
        },
        Command::SendAddonDgram { addon, to, data, held: _held } => match w.active {
            Active::Host { handle } => handle.send_addon_dgram(addon, to, bytes::Bytes::from(data)),
            Active::Peer { handle } => handle.send_addon_dgram(addon, to, bytes::Bytes::from(data)),
            Active::None => {}
        },
        Command::SetDgramSink { addon, sink } => match sink {
            Some(sink) => {
                w.dgram_sinks.insert(addon, sink);
            }
            None => {
                w.dgram_sinks.remove(&addon);
            }
        },
        Command::SetLobbyAddons(list) => {
            *w.lobby_addons = list.clone();
            send_transport(w.transport, SteamCommand::SetLobbyAddons(list));
        }
        Command::LookUpAvatars(ids) => send_transport(w.transport, SteamCommand::LookUpAvatars(ids)),
        Command::SetMyAddons(list) => {
            *w.my_addons = list.clone();
            send_transport(w.transport, SteamCommand::SetMyAddons(list));
        }
        Command::SetRelayTest(on) => {
            *w.relay_test = on;
            send_transport(w.transport, SteamCommand::SetTestUnreachable(on));
        }
        Command::RankRelays { host, candidates } => {
            send_transport(w.transport, SteamCommand::RankRelays { host, candidates })
        }
        Command::Allow(id) => send_transport(w.transport, SteamCommand::Allow(id)),
        Command::AllowFromMember(id) => send_transport(w.transport, SteamCommand::AllowFromMember(id)),
        Command::WithdrawMemberInvite(id) => send_transport(w.transport, SteamCommand::WithdrawMemberInvite(id)),
        Command::SetMembersMayInvite(on) => send_transport(w.transport, SteamCommand::SetMembersMayInvite(on)),
        Command::SetLobbyInfo(info) => {
            if let Active::Host { handle } = w.active {
                handle.set_lobby_info(info).await;
            }
        }
        Command::SetAllowAnonymous(on) => send_transport(w.transport, SteamCommand::SetAllowAnonymous(on)),
        Command::SetAvatar { member, rgba } => {
            if let Active::Host { handle } = w.active {
                handle.set_avatar(member, rgba).await;
            }
        }
        Command::SetOwnName(name) => {
            *w.anonymous_name = name.clone();
            match w.active {
                Active::Host { handle } => handle.set_own_name(name).await,
                Active::Peer { handle } => handle.set_own_name(name).await,
                Active::None => {}
            }
        }
        Command::InviteViaHost(id) => {
            if let Active::Peer { handle } = w.active {
                handle.send_invite(id).await;
            }
        }
        Command::UninviteViaHost(id) => {
            if let Active::Peer { handle } = w.active {
                handle.send_uninvite(id).await;
            }
        }
        Command::ProbeMember(id) => send_transport(w.transport, SteamCommand::ConnectMember(id)),
        Command::MoveRoute { host, via } => {
            let (Some(m), Some(t)) = (w.mesh.as_ref(), w.transport.as_ref()) else { return };
            match m.begin_move(via) {
                porthole_core::transport::mesh::MoveStart::Started(outs) => {
                    crate::logbook::line(&format!("route: moving to {}", via.map_or("the direct link".to_owned(), |v| format!("member {v}"))));
                    w.pending.extend(outs);
                    if let Some(relay) = via {
                        t.command(SteamCommand::ConnectMember(relay));
                    }
                }
                porthole_core::transport::mesh::MoveStart::Busy => crate::logbook::line("route: a move is already under way"),
                porthole_core::transport::mesh::MoveStart::Already => {
                    let _ = updates.send(Update::Via { member: host, via }).await;
                }
                porthole_core::transport::mesh::MoveStart::Unsupported => {
                    let _ = updates.send(Update::MoveRefused { via }).await;
                }
            }
        }
        Command::SetRelayRule(rule) => {
            *w.relay_rule = rule;
            send_transport(w.transport, SteamCommand::SetRelayPolicy(relay_policy(rule)));
            if let (Some(m), Some(t)) = (w.mesh.as_ref(), w.transport.as_ref()) {
                m.set_relay(wire_rule(rule, t) != porthole_core::protocol::RELAY_OFF);
                match w.active {
                    Active::Host { handle } => handle.set_relay_rule(wire_rule(rule, t)).await,
                    Active::Peer { handle } => handle.set_relay_rule(wire_rule(rule, t)).await,
                    Active::None => {}
                }
            }
        }
        Command::Stop => {
            w.active.leave().await;
            match w.transport.as_ref() {
                Some(Link::Client(_)) => {
                    send_transport(w.transport, SteamCommand::StopSession);
                    *w.stale_boundaries += 1;
                }
                // The game-server login is per session: drop it, the next session logs on anew.
                Some(Link::Anonymous(_)) => {
                    *w.transport = None;
                    *w.events = None;
                    *w.status = None;
                    *w.stale_boundaries = 0;
                }
                None => {}
            }
            *w.core_tx = None;
            *w.state = None;
            *w.dgrams = None;
            w.pending.clear();
            let _ = updates.send(Update::Stopped).await;
        }
    }
}

const LINK_REPORT_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Entries live until disconnect: stats come only on change, so a steady link goes quiet.
async fn report_links(active: &Active, links: &HashMap<u64, (std::time::Instant, porthole_core::protocol::Link)>) {
    let report: Vec<porthole_core::protocol::Link> = links.values().map(|(_, l)| *l).collect();
    match active {
        Active::Host { handle } => handle.report_links(report).await,
        Active::Peer { handle } => handle.report_links(report).await,
        Active::None => {}
    }
}

fn verify_host(t: &Link) -> porthole_core::transport::mesh::Admission {
    use porthole_core::transport::mesh::Verdict;
    let send = ticket_checker(t);
    Arc::new(move |host, _via, ticket: &[u8]| {
        if ticket.is_empty() {
            return Verdict::Deny;
        }
        send(host, ticket.to_vec());
        Verdict::Pending
    })
}

fn want_link(t: &Link) -> porthole_core::transport::mesh::WantLink {
    match t {
        Link::Client(c) => {
            let commands = c.command_sender();
            Arc::new(move |member| {
                eprintln!("member link: want one to {member}");
                let _ = commands.send(SteamCommand::ConnectMember(member));
            })
        }
        Link::Anonymous(a) => {
            let commands = a.command_sender();
            Arc::new(move |member| {
                eprintln!("member link: want one to {member}");
                let _ = commands.send(ServerCommand::ConnectMember(member));
            })
        }
    }
}

fn send_transport(transport: &Option<Link>, cmd: SteamCommand) {
    if let Some(t) = transport {
        t.command(cmd);
    }
}
