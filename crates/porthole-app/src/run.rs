use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;

use porthole_core::protocol::PortProto;
use porthole_core::transport::mesh::Mesh;
use porthole_core::transport::{TransportEvent, TransportSender};
use porthole_core::{
    Backend, DeniedReason, HostConfig, HostCore, PeerConfig, PeerCore, PeerHandle, StateEvent,
};
use porthole_steam::ice::IceConfig;
use porthole_steam::server::{ServerCommand, ServerConfig, ServerTransport};
use porthole_steam::transport::{
    LobbyVisibility, RelayMode, SteamCommand, SteamMode, SteamStatus, SteamTransport, SwapStage,
    TargetError, mode_command,
};
use tokio::sync::{broadcast, mpsc};

use crate::config::{Config, ConnectionMethod, ReportCrashes, ROUTE_BUSY_BPS, ROUTE_GAIN_MS, ROUTE_JITTER_MS, ROUTE_SLOW_MS, ROUTE_STREAK, test_host_ping_ms};
use crate::output::{Output, proto_str};

/// What a run is about; everything else (rates, relays, admission) is read from the settings file.
pub struct HostOptions {
    pub backends: String,
    pub visibility: String,
    pub max_peers: usize,
    pub password: String,
    pub game: Option<String>,
    pub relay_mode: RelayMode,
    pub json: bool,
}

pub struct ServeOptions {
    pub backends: String,
    pub max_peers: usize,
    pub password: String,
    pub name: String,
    pub game_name: Option<String>,
    pub token: Option<String>,
    pub allow: HashSet<u64>,
    pub relay_mode: RelayMode,
    pub json: bool,
}

#[derive(Clone)]
pub struct PeerOptions {
    pub target: String,
    pub auto_approve: bool,
    pub auto_approve_ports: std::collections::HashSet<(PortProto, u16)>,
    pub remap: Option<String>,
    pub password: String,
    pub anonymous: bool,
    /// Shown to the host in anonymous mode; None takes the configured anonymous name.
    pub name: Option<String>,
    pub relay_mode: RelayMode,
    pub json: bool,
    /// The member that redirected us to its host; joined through when the host cannot be reached.
    pub via: Option<u64>,
    pub through_via: bool,
    /// The target is a member dialed only to hear whether it reaches the host: the answer is
    /// the result (`ASKED_YES`, `ASKED_NO`), nothing is joined.
    pub ask: bool,
    /// Members that answered no in this attempt, or not at all.
    pub relay_skip: Vec<u64>,
}

pub struct BrowseOptions {
    pub relay_mode: RelayMode,
    pub json: bool,
}

/// Defined unconditionally so each loop's select arm compiles with addons off.
#[allow(dead_code)]
pub(crate) enum AddonSend {
    Msg { addon: String, to: u64, data: Bytes },
    Dgram { addon: String, to: u64, data: Bytes, held: porthole_core::backlog::Held },
    SharePort { proto: String, port: u16, label: Option<String> },
    ApprovePort { proto: String, port: u16, local: Option<u16> },
}

fn addon_share_backend(proto: &str, port: u16, label: Option<String>) -> Backend {
    let proto = if proto.eq_ignore_ascii_case("tcp") { PortProto::Tcp } else { PortProto::Udp };
    let label = label
        .map(|l| porthole_core::text::sanitize_name(&l))
        .filter(|l| !l.is_empty())
        .map(|l| porthole_core::protocol::clamp_label(&l).to_owned())
        .unwrap_or_else(|| "Porthole LAN".to_owned());
    Backend { proto, host: "127.0.0.1".into(), port, exposed_port: port, label }
}

/// `host_id`: `me` on a host, the dialed id on a direct-connected peer, none otherwise.
#[cfg(feature = "addons")]
fn feed_addon(bridge: &crate::run_addons::Bridge, ev: &StateEvent, me: u64, host_id: Option<u64>) {
    match ev {
        StateEvent::AddonMsg { addon, from, data } => bridge.msg(addon.clone(), *from, data.to_vec()),
        StateEvent::Roster { members } => {
            let r = members
                .iter()
                .map(|(id, name, _)| (*id, name.clone(), host_id == Some(*id)))
                .collect();
            bridge.roster(r, me);
        }
        _ => {}
    }
}

/// `members` is kept so a member is announced only on a real arrival, not on the repeat Member
/// events Steam sends for avatar updates.
fn on_status(
    s: Option<SteamStatus>,
    members: &mut HashMap<u64, String>,
    me: u64,
    out: &Output,
) -> Result<(), String> {
    match s {
        Some(SteamStatus::Link(stats)) => out.link(&stats),
        Some(SteamStatus::Tick(t)) => out.tick(&t),
        Some(SteamStatus::Member { steam_id, name, present, .. }) => {
            let changed = if present {
                members.insert(steam_id, name.clone()).is_none()
            } else {
                members.remove(&steam_id).is_some()
            };
            if changed && steam_id != me {
                out.member(steam_id, &name, present);
            }
        }
        Some(SteamStatus::Chat { steam_id, name, text }) => out.chat(steam_id, &name, &text),
        Some(SteamStatus::RelayAvailable(ok)) => out.relay(ok),
        Some(SteamStatus::LinkSwap { stage, .. }) => {
            let key = match stage {
                SwapStage::Asking => "redial_asking",
                SwapStage::Dialing => "redial_dialing",
                SwapStage::Switching => "redial_switching",
                SwapStage::Done => "redial_done",
                SwapStage::Failed => "redial_failed",
            };
            out.info(&crate::cli_text::tr(key));
        }
        Some(SteamStatus::Error(e)) => {
            out.error(&e);
            return Err(e);
        }
        Some(_) => {}
        None => return Err("steam transport stopped".into()),
    }
    Ok(())
}

/// A handshake version is definite, so no grace. Against a headless host only the release number is compared.
fn tunnel_version_mismatches(
    members: &[(u64, String)],
    names: &HashMap<u64, String>,
    flagged: &mut HashSet<u64>,
    me: u64,
    own: &str,
    headless: bool,
) -> Vec<(u64, String, String)> {
    use porthole_steam::transport::{is_game_server, same_version};
    members
        .iter()
        .filter(|(id, version)| {
            *id != me && !same_version(version, own, headless || is_game_server(*id)) && flagged.insert(*id)
        })
        .map(|(id, version)| (*id, names.get(id).cloned().unwrap_or_else(|| id.to_string()), version.clone()))
        .collect()
}

/// A relay cannot forge the Steam ticket, so relayed members meet the direct-link gate.
fn admission_rule(transport: &SteamTransport) -> porthole_core::transport::mesh::Admission {
    use porthole_core::transport::mesh::Verdict;
    let commands = transport.command_sender();
    Arc::new(move |member, _via, ticket: &[u8]| {
        if ticket.is_empty() && !porthole_steam::transport::is_game_server(member) {
            return Verdict::Deny;
        }
        let _ = commands.send(SteamCommand::ValidateTicket { member, ticket: ticket.to_vec() });
        Verdict::Pending
    })
}

/// The name an anonymous login shows, from the shared config.
pub fn anonymous_name() -> String {
    Config::load().anonymous_name
}

/// An anonymous host's: it has no Steam friends, so friends only carries no one.
fn serve_rule(rule: crate::config::RelayRule) -> u8 {
    match rule {
        crate::config::RelayRule::Anyone => porthole_core::protocol::RELAY_ANYONE,
        _ => porthole_core::protocol::RELAY_OFF,
    }
}

/// The game-server login checks a relayed member's ticket and gate itself.
fn server_admission(transport: &ServerTransport) -> porthole_core::transport::mesh::Admission {
    use porthole_core::transport::mesh::Verdict;
    let commands = transport.command_sender();
    Arc::new(move |member, _via, ticket: &[u8]| {
        if ticket.is_empty() && !porthole_steam::transport::is_game_server(member) {
            return Verdict::Deny;
        }
        let _ = commands.send(ServerCommand::ValidateTicket { member, ticket: ticket.to_vec() });
        Verdict::Pending
    })
}

fn wire_rule(rule: crate::config::RelayRule) -> u8 {
    use crate::config::RelayRule;
    match rule {
        RelayRule::Off => porthole_core::protocol::RELAY_OFF,
        RelayRule::Friends => porthole_core::protocol::RELAY_FRIENDS,
        RelayRule::Anyone => porthole_core::protocol::RELAY_ANYONE,
    }
}

fn relay_policy(settings: &Config) -> porthole_steam::transport::RelayPolicy {
    use crate::config::RelayRule;
    use porthole_steam::transport::RelayPolicy;
    match settings.relay_through_me {
        RelayRule::Off => RelayPolicy::Off,
        RelayRule::Friends => RelayPolicy::Friends,
        RelayRule::Anyone => RelayPolicy::Anyone,
    }
}

/// Open invites one member may hold at once.
const MEMBER_INVITES_MAX: usize = 16;
/// One relay attempt gets this long before the next.
const RELAY_JOIN_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

fn pick_relay(ranked: &[u64], relay_members: &HashSet<u64>, relay_tried: &HashSet<u64>, host: u64) -> Option<u64> {
    let viable = |id: &u64| *id != host && relay_members.contains(id) && !relay_tried.contains(id);
    ranked
        .iter()
        .copied()
        .find(|id| viable(id))
        .or_else(|| relay_members.iter().copied().find(|id| viable(id)))
}

/// A relay posing as the host fails Steam's check, so the join moves on.
fn relay_through(m: &Arc<Mesh>, t: &SteamTransport, host: u64, via: u64, mesh_pending: &mut VecDeque<TransportEvent>) {
    let commands = t.command_sender();
    m.set_verify(Arc::new(move |h, _via, ticket: &[u8]| {
        if ticket.is_empty() {
            return porthole_core::transport::mesh::Verdict::Deny;
        }
        let _ = commands.send(SteamCommand::ValidateTicket { member: h, ticket: ticket.to_vec() });
        porthole_core::transport::mesh::Verdict::Pending
    }));
    m.clear_route(host);
    m.expect_ticket();
    t.command(SteamCommand::MakeTicket { host });
    t.command(SteamCommand::ConnectMember(via));
    mesh_pending.extend(m.set_route(host, via));
}

struct RelayJoin {
    host: Option<u64>,
    members: HashSet<u64>,
    tried: HashSet<u64>,
    ranked: Vec<u64>,
    wanted: bool,
    deadline: Option<Instant>,
}

impl RelayJoin {
    fn new() -> RelayJoin {
        RelayJoin {
            host: None,
            members: HashSet::new(),
            tried: HashSet::new(),
            ranked: Vec::new(),
            wanted: false,
            deadline: None,
        }
    }

    fn attempt(&mut self, mesh: &Option<Arc<Mesh>>, link: &PeerLink, mesh_pending: &mut VecDeque<TransportEvent>, out: &Output) {
        let (Some(m), Some(host), PeerLink::Client(t)) = (mesh.as_ref(), self.host, link) else {
            self.wanted = false;
            self.deadline = None;
            return;
        };
        let Some(via) = pick_relay(&self.ranked, &self.members, &self.tried, host) else {
            self.wanted = false;
            self.deadline = None;
            out.info(&crate::cli_text::tr("cli_no_reachable_relay"));
            return;
        };
        self.tried.insert(via);
        out.info(&crate::cli_text::tr("cli_routing_through_member").replace("{via}", &via.to_string()));
        relay_through(m, t, host, via, mesh_pending);
        self.deadline = Some(Instant::now() + RELAY_JOIN_WAIT);
    }
}

pub async fn host(opts: HostOptions) -> Result<(), String> {
    let backends = parse_backends(&opts.backends)?;
    let backend_count = backends.len();
    let visibility = LobbyVisibility::from_str(&opts.visibility);
    let settings = Config::load();
    let mut transport = settings.start_steam(opts.relay_mode).map_err(|e| e.to_string())?;
    let settings = crate::config::signed_in_now(transport.own_steam_id);
    transport.command(SteamCommand::SetAllowAnonymous(settings.allow_anonymous));
    let max_players = (opts.max_peers as u32).clamp(1, porthole_steam::transport::STEAM_MAX_LOBBY_MEMBERS);
    transport.command(SteamCommand::Host {
        visibility,
        max_peers: max_players,
        game: opts.game.filter(|g| !g.is_empty()),
    });
    let out = Output { json: opts.json, interactive: interactive(opts.json), host_silent_said: Default::default(), hosting: true };
    let me = transport.own_steam_id;
    let own_version = transport.own_version.clone();
    out.steam_id(me);
    // The host's permanent code, so a mod can share it for peers to reconnect any session.
    out.static_code(&porthole_steam::share_code::encode_static_code(me));

    // Members-may-invite is config-only (no flag), honoured from config.toml the way the GUI does.
    let mut hr = HostRuntime {
        has_password: !opts.password.is_empty(),
        members_may_invite: settings.members_may_invite,
        visibility,
        lobby: 0,
        invited_friends: HashMap::new(),
    };
    if hr.members_may_invite {
        transport.command(SteamCommand::SetMembersMayInvite(true));
    }
    let (addon_send_tx, mut addon_send_rx) = mpsc::unbounded_channel::<AddonSend>();
    #[cfg(feature = "addons")]
    let addons = crate::run_addons::spawn_host(crate::gui::config::Config::load(), me, addon_send_tx.clone());
    #[cfg(feature = "addons")]
    let own_addons = addons.own_addons.clone();
    #[cfg(not(feature = "addons"))]
    let own_addons = String::new();
    let password = opts.password.clone();
    let host_cfg = HostConfig {
        backends,
        // The core counts the players who join; the limit counts the host too.
        max_peers: max_players as usize - 1,
        password: opts.password,
        own_id: me,
        own_name: transport.own_name.clone(),
        own_version: own_version.clone(),
        own_addons,
        download_limit_kbps: settings.download_limit_kbps,
        limits: settings.rate_limits.limits(),
        ..Default::default()
    };
    let raw_events = transport.take_events();
    let mut status = transport.take_status();
    let raw_sender: Arc<dyn TransportSender> = transport.sender.clone();
    // The mesh lets a member that cannot reach us directly arrive through another member: it wraps
    // the sender, and the loop below pumps raw transport events through its filter into the core.
    let mesh = Mesh::for_host(me);
    mesh.set_relay(settings.relay_through_me != crate::config::RelayRule::Off);
    mesh.set_admission(admission_rule(&transport));
    mesh.set_limits(settings.rate_limits.limits());
    transport.command(SteamCommand::SetRelayPolicy(relay_policy(&settings)));
    mesh.set_password(&password);
    let sender: Arc<dyn TransportSender> = mesh.clone();
    let (core_tx, core_rx) = mpsc::channel::<TransportEvent>(256);
    let (core, handle) = HostCore::new(sender, core_rx, host_cfg);
    let mut state = handle.subscribe();
    let mut dgrams = handle.subscribe_dgrams();
    tokio::spawn(core.run());
    handle.set_relay_rule(wire_rule(settings.relay_through_me)).await;
    let mut mesh_pending: VecDeque<TransportEvent> = VecDeque::new();
    let mut pump_raw = Some(raw_events);
    let mut core_tx = Some(core_tx);

    let _addon_send_tx = addon_send_tx;

    // Steam id -> name of everyone in the lobby, so `members`/`kick`/`ban` have targets.
    let mut members: HashMap<u64, String> = HashMap::new();
    let mut version_flagged: HashSet<u64> = HashSet::new();
    let mut stdin = true;
    if out.interactive {
        out.info(&crate::cli_text::tr("cli_type_help"));
    }
    offer_reports(settings.report_crashes, out.style());
    out.prompt();

    let mut reporter = LinkReporter::default();
    let mut resources = resource_log();
    let mut usr1 = snapshot_signal();
    let ctrl_c = shutdown_signal();
    tokio::pin!(ctrl_c);
    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                out.info(&crate::cli_text::tr("cli_shutting_down"));
                break;
            }
            _ = resources.tick() => watch_memory(settings.report_crashes, out.style(), || session_state("host", members.len(), backend_count, &settings)),
            _ = snapshot_asked(&mut usr1) => out.info(&dump_now("host", members.len(), backend_count)),
            s = status.recv() => {
                if let Some(report) = reporter.note(&s) {
                    handle.report_links(report).await;
                }
                match &s {
                    // Ticket traffic is mesh-internal (Steam's verdict on a joiner's proof, then our own proof); never shown.
                    Some(SteamStatus::Ticket { for_id, bytes }) => {
                        mesh.introduce_to(*for_id, Bytes::from(bytes.clone()));
                        mesh_pending.extend(mesh.admit(*for_id, true));
                    }
                    Some(SteamStatus::TicketResult { member, ok }) => {
                        if *ok {
                            transport.command(SteamCommand::MakeTicket { host: *member });
                        } else {
                            mesh_pending.extend(mesh.admit(*member, false));
                        }
                    }
                    _ => {
                        match s {
                            Some(SteamStatus::LobbyReady { lobby_id, .. }) => {
                                hr.lobby = lobby_id;
                                handle.set_lobby_info(hr.info()).await;
                                out.lobby_ready(lobby_id)
                            }
                            s => on_status(s, &mut members, me, &out)?,
                        }
                    }
                }
                out.prompt();
            }
            ev = async { pump_raw.as_mut().unwrap().recv().await }, if pump_raw.is_some() && mesh_pending.is_empty() => {
                match ev {
                    Some(ev) => mesh_pending.extend(mesh.filter(ev, &raw_sender)),
                    None => pump_raw = None,
                }
            }
            permit = async { core_tx.as_ref().unwrap().clone().reserve_owned().await },
                if core_tx.is_some() && !mesh_pending.is_empty() =>
            {
                match permit {
                    Ok(permit) => {
                        if let Some(ev) = mesh_pending.pop_front() {
                            permit.send(ev);
                        }
                    }
                    Err(_) => core_tx = None,
                }
            }
            d = dgrams.recv() => {
                #[cfg(feature = "addons")]
                if let Ok(d) = d {
                    addons.dgram(d.addon, d.from, d.data.to_vec());
                }
                #[cfg(not(feature = "addons"))]
                drop(d);
            }
            ev = state.recv() => {
                match ev {
                    Ok(ev) => {
                        if let StateEvent::LinkCapabilities { peer, capabilities } = &ev {
                            mesh.set_link_caps(*peer, *capabilities);
                        }
                        if let StateEvent::Versions { members: versions } = &ev {
                            for (id, name, ver) in
                                tunnel_version_mismatches(versions, &members, &mut version_flagged, me, &own_version, false)
                            {
                                out.version_action(id, &name, &ver);
                            }
                        }
                        // A member bringing a friend in: apply the "members may invite" rule, as the GUI host does.
                        match &ev {
                            // What Porthole vouched by itself counts only where the lobby's own rule
                            // would let that friend in, and is never answered with a refusal line.
                            StateEvent::InviteRequested { how, .. } if !hr.vouch_counts(*how) => {}
                            StateEvent::InviteRequested { from, member, how } => {
                                // Someone already invited keeps the pass they have and who gave it.
                                let theirs = hr.invited_friends.values().filter(|by| *by == from).count();
                                let room = !hr.invited_friends.contains_key(member) && theirs < MEMBER_INVITES_MAX;
                                if hr.members_may_invite && room {
                                    transport.command(SteamCommand::AllowFromMember(*member));
                                    hr.invited_friends.insert(*member, *from);
                                    // A friend the member's Porthole let through by itself is not an invite.
                                    let key = if *how == porthole_core::Asked::InPerson { "cli_member_invited" } else { "cli_member_vouched" };
                                    out.info(
                                        &crate::cli_text::tr(key)
                                            .replace("{from}", &from.to_string())
                                            .replace("{member}", &member.to_string()),
                                    );
                                } else if !hr.members_may_invite {
                                    out.info(
                                        &crate::cli_text::tr("cli_member_invite_denied")
                                            .replace("{from}", &from.to_string())
                                            .replace("{member}", &member.to_string()),
                                    );
                                }
                            }
                            // Only the member who brought someone can take that pass back.
                            StateEvent::UninviteRequested { from, member }
                                if hr.invited_friends.get(member) == Some(from) =>
                            {
                                hr.invited_friends.remove(member);
                                transport.command(SteamCommand::WithdrawMemberInvite(*member));
                                out.info(
                                    &crate::cli_text::tr("cli_member_uninvited")
                                        .replace("{from}", &from.to_string())
                                        .replace("{member}", &member.to_string()),
                                );
                            }
                            _ => {}
                        }
                        #[cfg(feature = "addons")]
                        feed_addon(&addons, &ev, me, Some(me));
                        out.event(&ev);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
                out.prompt();
            }
            Some(req) = addon_send_rx.recv() => {
                match req {
                    AddonSend::Msg { addon, to, data } => handle.send_addon_msg(addon, to, data).await,
                    AddonSend::Dgram { addon, to, data, held: _held } => handle.send_addon_dgram(addon, to, data),
                    AddonSend::SharePort { proto, port, label } => {
                        handle.add_backend(addon_share_backend(&proto, port, label)).await;
                    }
                    AddonSend::ApprovePort { .. } => {}
                }
            }
            line = next_line(&mut stdin) => match line {
                Some(line) if crate::ask::is_answer(&line) => crate::ask::answer(&line, out.style()),
                Some(line) => {
                    let quit = host_command(&line, &transport, &handle, &mesh, &members, &mut hr, &out).await;
                    handle.set_lobby_info(hr.info()).await;
                    if quit {
                        break;
                    }
                    out.prompt();
                }
                None => stdin = false, // stdin closed; keep tunneling
            },
        }
    }
    handle.shutdown().await;
    Ok(())
}

/// No lobby means no member versions to check, but the per-message protocol version still keeps
/// an incompatible client out.
pub async fn serve(opts: ServeOptions) -> Result<(), String> {
    let backends = parse_backends(&opts.backends)?;
    let backend_count = backends.len();
    let settings = Config::load();
    let cfg = ServerConfig { steam: settings.steam_config(opts.relay_mode), token: opts.token, invite_only: !opts.allow.is_empty(), allow: opts.allow, test_unreachable: false, keep_login: false };
    let mut transport = ServerTransport::start(cfg).map_err(|e| e.to_string())?;
    let out = Output { json: opts.json, interactive: interactive(opts.json), host_silent_said: Default::default(), hosting: true };
    let me = transport.own_steam_id;
    // No Steam client here to tell a beta branch from, so the plain crate version.
    let own_version = porthole_steam::transport::OWN_VERSION.to_string();
    out.server_ready(me, &porthole_steam::share_code::encode_server_code(me));

    let (addon_send_tx, mut addon_send_rx) = mpsc::unbounded_channel::<AddonSend>();
    #[cfg(feature = "addons")]
    let addons = crate::run_addons::spawn_host(crate::gui::config::Config::load(), me, addon_send_tx.clone());
    #[cfg(feature = "addons")]
    let own_addons = addons.own_addons.clone();
    #[cfg(not(feature = "addons"))]
    let own_addons = String::new();
    let host_cfg = HostConfig {
        backends,
        max_peers: opts.max_peers,
        password: opts.password,
        own_id: me,
        own_name: opts.name,
        own_version: own_version.clone(),
        own_addons,
        download_limit_kbps: settings.download_limit_kbps,
        limits: settings.rate_limits.limits(),
        game: opts.game_name.clone().unwrap_or_default(),
        ..Default::default()
    };
    let password = host_cfg.password.clone();
    let raw_events = transport.take_events();
    let mut status = transport.take_status();
    let raw_sender: Arc<dyn TransportSender> = transport.sender.clone();
    let mesh = Mesh::for_host(me);
    let rule = serve_rule(settings.relay_through_me);
    mesh.set_relay(rule != porthole_core::protocol::RELAY_OFF);
    mesh.set_admission(server_admission(&transport));
    mesh.set_limits(settings.rate_limits.limits());
    mesh.set_password(&password);
    transport.command(ServerCommand::SetRelayPolicy(relay_policy(&settings)));
    let sender: Arc<dyn TransportSender> = mesh.clone();
    let (core_tx, core_rx) = mpsc::channel::<TransportEvent>(256);
    let (core, handle) = HostCore::new(sender, core_rx, host_cfg);
    let mut state = handle.subscribe();
    let mut dgrams = handle.subscribe_dgrams();
    tokio::spawn(core.run());
    handle.set_relay_rule(rule).await;
    let mut mesh_pending: VecDeque<TransportEvent> = VecDeque::new();
    let mut pump_raw = Some(raw_events);
    let mut core_tx = Some(core_tx);

    let _addon_send_tx = addon_send_tx;

    let mut members: HashMap<u64, String> = HashMap::new();
    let mut version_flagged: HashSet<u64> = HashSet::new();
    let mut stdin = true;
    if out.interactive {
        out.info(&crate::cli_text::tr("cli_type_help"));
    }
    offer_reports(settings.report_crashes, out.style());
    out.prompt();

    let mut reporter = LinkReporter::default();
    let mut resources = resource_log();
    let mut usr1 = snapshot_signal();
    let ctrl_c = shutdown_signal();
    tokio::pin!(ctrl_c);
    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                out.info(&crate::cli_text::tr("cli_shutting_down"));
                break;
            }
            _ = resources.tick() => watch_memory(settings.report_crashes, out.style(), || session_state("anonymous host", members.len(), backend_count, &settings)),
            _ = snapshot_asked(&mut usr1) => out.info(&dump_now("anonymous host", members.len(), backend_count)),
            s = status.recv() => {
                if let Some(report) = reporter.note(&s) {
                    handle.report_links(report).await;
                }
                match &s {
                    Some(SteamStatus::Ticket { for_id, bytes }) => {
                        mesh.introduce_to(*for_id, Bytes::from(bytes.clone()));
                        mesh_pending.extend(mesh.admit(*for_id, true));
                        continue;
                    }
                    Some(SteamStatus::TicketResult { member, ok }) => {
                        if *ok {
                            transport.command(ServerCommand::MakeTicket { for_id: *member });
                        } else {
                            mesh_pending.extend(mesh.admit(*member, false));
                        }
                        continue;
                    }
                    Some(SteamStatus::Member { steam_id, present: false, .. }) => {
                        version_flagged.remove(steam_id);
                    }
                    _ => {}
                }
                on_status(s, &mut members, me, &out)?;
                out.prompt();
            }
            ev = async { pump_raw.as_mut().unwrap().recv().await }, if pump_raw.is_some() && mesh_pending.is_empty() => {
                match ev {
                    Some(ev) => mesh_pending.extend(mesh.filter(ev, &raw_sender)),
                    None => pump_raw = None,
                }
            }
            permit = async { core_tx.as_ref().unwrap().clone().reserve_owned().await },
                if core_tx.is_some() && !mesh_pending.is_empty() =>
            {
                match permit {
                    Ok(permit) => {
                        if let Some(ev) = mesh_pending.pop_front() {
                            permit.send(ev);
                        }
                    }
                    Err(_) => core_tx = None,
                }
            }
            d = dgrams.recv() => {
                #[cfg(feature = "addons")]
                if let Ok(d) = d {
                    addons.dgram(d.addon, d.from, d.data.to_vec());
                }
                #[cfg(not(feature = "addons"))]
                drop(d);
            }
            ev = state.recv() => {
                match ev {
                    Ok(ev) => {
                        if let StateEvent::LinkCapabilities { peer, capabilities } = &ev {
                            mesh.set_link_caps(*peer, *capabilities);
                        }
                        if let StateEvent::Versions { members: versions } = &ev {
                            for (id, name, ver) in
                                tunnel_version_mismatches(versions, &members, &mut version_flagged, me, &own_version, true)
                            {
                                out.version_action(id, &name, &ver);
                            }
                        }
                        #[cfg(feature = "addons")]
                        feed_addon(&addons, &ev, me, Some(me));
                        out.event(&ev);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
                out.prompt();
            }
            Some(req) = addon_send_rx.recv() => {
                match req {
                    AddonSend::Msg { addon, to, data } => handle.send_addon_msg(addon, to, data).await,
                    AddonSend::Dgram { addon, to, data, held: _held } => handle.send_addon_dgram(addon, to, data),
                    AddonSend::SharePort { proto, port, label } => {
                        handle.add_backend(addon_share_backend(&proto, port, label)).await;
                    }
                    AddonSend::ApprovePort { .. } => {}
                }
            }
            line = next_line(&mut stdin) => match line {
                Some(line) if crate::ask::is_answer(&line) => crate::ask::answer(&line, out.style()),
                Some(line) => {
                    if serve_command(&line, &transport, &handle, &mesh, &members, &out).await {
                        break;
                    }
                    out.prompt();
                }
                None => stdin = false,
            },
        }
    }
    handle.shutdown().await;
    Ok(())
}

enum PeerLink {
    Client(SteamTransport),
    Headless(ServerTransport),
}

impl PeerLink {
    fn own_steam_id(&self) -> u64 {
        match self {
            PeerLink::Client(t) => t.own_steam_id,
            PeerLink::Headless(t) => t.own_steam_id,
        }
    }

    fn set_relay_mode(&self, mode: RelayMode) {
        match self {
            PeerLink::Client(t) => t.command(SteamCommand::SetRelayMode(mode)),
            PeerLink::Headless(t) => t.command(ServerCommand::SetRelayMode(mode)),
        }
    }

    fn set_relay_cluster(&self, code: Option<String>) {
        match self {
            PeerLink::Client(t) => t.command(SteamCommand::SetRelayCluster(code)),
            PeerLink::Headless(t) => t.command(ServerCommand::SetRelayCluster(code)),
        }
    }

    /// Remakes the link with current relay settings; the lobby and sessions stay.
    fn redial(&self) {
        match self {
            PeerLink::Client(t) => t.command(SteamCommand::Redial),
            PeerLink::Headless(t) => t.command(ServerCommand::Redial),
        }
    }

    fn take_events(&mut self) -> mpsc::Receiver<TransportEvent> {
        match self {
            PeerLink::Client(t) => t.take_events(),
            PeerLink::Headless(t) => t.take_events(),
        }
    }

    fn take_status(&mut self) -> mpsc::Receiver<SteamStatus> {
        match self {
            PeerLink::Client(t) => t.take_status(),
            PeerLink::Headless(t) => t.take_status(),
        }
    }

    fn sender(&self) -> Arc<dyn TransportSender> {
        match self {
            PeerLink::Client(t) => t.sender.clone(),
            PeerLink::Headless(t) => t.sender.clone(),
        }
    }

    /// A game-server login has no Steam friends, so friends only carries no one there.
    fn wire_rule(&self, rule: crate::config::RelayRule) -> u8 {
        match (self, rule) {
            (PeerLink::Headless(_), crate::config::RelayRule::Friends) => porthole_core::protocol::RELAY_OFF,
            _ => wire_rule(rule),
        }
    }

    fn set_session_members(&self, ids: Vec<u64>) {
        match self {
            PeerLink::Client(t) => t.command(SteamCommand::SetSessionMembers(ids)),
            PeerLink::Headless(t) => t.command(porthole_steam::server::ServerCommand::SetSessionMembers(ids)),
        }
    }

    fn want_link(&self) -> porthole_core::transport::mesh::WantLink {
        match self {
            PeerLink::Client(t) => {
                let commands = t.command_sender();
                Arc::new(move |member| {
                    let _ = commands.send(SteamCommand::ConnectMember(member));
                })
            }
            PeerLink::Headless(t) => {
                let commands = t.command_sender();
                Arc::new(move |member| {
                    let _ = commands.send(porthole_steam::server::ServerCommand::ConnectMember(member));
                })
            }
        }
    }
}

pub async fn peer(mut opts: PeerOptions) -> Result<(), String> {
    // A temp code's token stands in for the password.
    let mode = match porthole_steam::share_code::parse_access_code(&opts.target) {
        Some((steam_id, token)) => {
            if opts.password.is_empty() {
                opts.password = token;
            }
            SteamMode::DirectConnect { steam_id }
        }
        None => parse_target(&opts.target)?,
    };
    let dialed = match &mode {
        SteamMode::DirectConnect { steam_id } => Some(*steam_id),
        _ => None,
    };
    #[cfg(feature = "addons")]
    let mut host_hint = dialed;
    let (via_hint, through_via) = (opts.via, opts.through_via);
    let relay_now = via_hint.filter(|_| through_via).zip(dialed);
    let mut settings = Config::load();
    let (mut link, own_name, own_version) = if opts.anonymous {
        let SteamMode::DirectConnect { steam_id } = mode else {
            return Err("an anonymous connect needs the host's code or peer:<id>; a lobby needs a Steam client".into());
        };
        // The member that redirected us stays reachable: only the host it named is cut off.
        let test_unreachable = settings.relay_test && via_hint.is_some();
        let cfg = ServerConfig { steam: settings.steam_config(opts.relay_mode), token: None, allow: HashSet::new(), invite_only: false, test_unreachable, keep_login: false };
        let transport = match relay_now {
            Some((via, host)) => ServerTransport::dial_via(cfg, host, via),
            None => ServerTransport::dial(cfg, steam_id),
        }
        .map_err(|e| e.to_string())?;
        // No Steam client to tell a beta branch from, so the plain crate version.
        let name = opts.name.clone().unwrap_or_else(|| settings.anonymous_name.clone());
        (PeerLink::Headless(transport), name, porthole_steam::transport::OWN_VERSION.to_string())
    } else {
        let transport = settings.start_steam(opts.relay_mode).map_err(|e| e.to_string())?;
        settings = crate::config::signed_in_now(transport.own_steam_id);
        transport.command(mode_command(mode, settings.show_game_in_presence));
        let (name, version) = (transport.own_name.clone(), transport.own_version.clone());
        (PeerLink::Client(transport), name, version)
    };
    // Not for a member dialed to be asked: the test keeps the host out of reach, not the others.
    if let (true, PeerLink::Client(t)) = (settings.relay_test && !opts.ask, &link) {
        t.command(SteamCommand::SetTestUnreachable(true));
    }
    let out = Output { json: opts.json, interactive: interactive(opts.json), host_silent_said: Default::default(), hosting: false };
    let me = link.own_steam_id();
    out.steam_id(me);

    // Mesh password, captured before opts.password moves into the config below.
    let password = opts.password.clone();
    let (addon_send_tx, mut addon_send_rx) = mpsc::unbounded_channel::<AddonSend>();
    #[cfg(feature = "addons")]
    let addons = crate::run_addons::spawn_peer(crate::gui::config::Config::load(), me, addon_send_tx.clone());
    #[cfg(feature = "addons")]
    let own_addons = addons.own_addons.clone();
    #[cfg(not(feature = "addons"))]
    let own_addons = String::new();

    // The flags add to the saved auto-approve list rather than replacing it.
    let mut auto_approve_ports = if settings.auto_approve { settings.auto_approve_set() } else { HashSet::new() };
    auto_approve_ports.extend(opts.auto_approve_ports.iter().copied());
    let peer_cfg = PeerConfig {
        bind_addr: settings
            .bind_address
            .parse()
            .map_err(|_| format!("invalid bind address {}", settings.bind_address))?,
        auto_approve: opts.auto_approve || settings.auto_approve || !auto_approve_ports.is_empty(),
        auto_approve_ports,
        remap: parse_remap(opts.remap.as_deref())?,
        password: opts.password,
        own_name,
        own_version: own_version.clone(),
        own_addons,
        download_limit_kbps: settings.download_limit_kbps,
        relay_rule: link.wire_rule(settings.relay_through_me),
        ..Default::default()
    };
    let raw_events = link.take_events();
    let mut status = link.take_status();
    let raw_sender = link.sender();
    // Anonymous members get mesh traffic too, which the bare core treats as a protocol violation.
    match &link {
        PeerLink::Client(t) => t.command(SteamCommand::SetRelayPolicy(relay_policy(&settings))),
        PeerLink::Headless(t) => t.command(porthole_steam::server::ServerCommand::SetRelayPolicy(relay_policy(&settings))),
    }
    let mesh: Option<Arc<Mesh>> = Some({
        // The dialed id is the host; the first link to come up need not be its.
        let m = Mesh::new(me, relay_now.map(|(_, host)| host).or(dialed));
        if let (Some(_), PeerLink::Headless(t)) = (relay_now, &link) {
            let _ = m.set_ticket(Bytes::new());
            let commands = t.command_sender();
            m.set_verify(Arc::new(move |host, _via, ticket: &[u8]| {
                if ticket.is_empty() {
                    return porthole_core::transport::mesh::Verdict::Deny;
                }
                let _ = commands.send(porthole_steam::server::ServerCommand::ValidateTicket { member: host, ticket: ticket.to_vec() });
                porthole_core::transport::mesh::Verdict::Pending
            }));
        }
        m.set_relay(link.wire_rule(settings.relay_through_me) != porthole_core::protocol::RELAY_OFF);
        m.set_password(&password);
        m.set_want_link(link.want_link());
        if let PeerLink::Client(_) = &link {
            m.set_vouches(Arc::new(porthole_steam::transport::is_steam_friend));
        }
        m
    });
    let sender: Arc<dyn TransportSender> = match &mesh {
        Some(m) => m.clone(),
        None => raw_sender.clone(),
    };
    let (core_events, mut pump_raw, mut core_tx) = match &mesh {
        Some(_) => {
            let (tx, rx) = mpsc::channel::<TransportEvent>(256);
            (rx, Some(raw_events), Some(tx))
        }
        None => (raw_events, None, None),
    };
    let mut mesh_pending: VecDeque<TransportEvent> = VecDeque::new();
    let (core, handle) = PeerCore::new(sender, core_events, peer_cfg);
    let mut state = handle.subscribe();
    let mut dgrams = handle.subscribe_dgrams();
    tokio::spawn(core.run());

    // Keep a sender alive so the select arm below parks when idle instead of seeing a closed channel.
    let _addon_send_tx = addon_send_tx;

    // Always read stdin (approvals plus revoke/chat/quit, and so a script can pipe commands even
    // with --auto-approve). On Ctrl-C the runtime is dropped with a short deadline, so this parked
    // read does not hold shutdown up.
    let mut stdin = true;
    let mut pending: VecDeque<(PortProto, u16)> = VecDeque::new();
    let mut members: HashMap<u64, String> = HashMap::new();
    let mut version_flagged: HashSet<u64> = HashSet::new();
    let mut relay = RelayJoin::new();
    if opts.ask {
        relay.deadline = Some(Instant::now() + ASK_WAIT);
    }
    // Whom we dialed is the host; Steam's lobby owner is whoever it handed the lobby to last.
    relay.host = dialed;
    if let (Some(m), Some((via, host))) = (&mesh, relay_now) {
        mesh_pending.extend(m.set_route(host, via));
    }
    if let Some(via) = via_hint {
        relay.members.insert(via);
    }
    let mut route_now: Option<u64> = None;
    let mut hints = RouteHints::default();
    let mut route_tick = tokio::time::interval(Duration::from_secs(10));
    let suggest_routes = settings.suggest_routes;
    if out.interactive {
        out.info(&crate::cli_text::tr("cli_type_help"));
    }
    offer_reports(settings.report_crashes, out.style());
    out.prompt();

    let mut reporter = LinkReporter::default();
    let mut resources = resource_log();
    let mut usr1 = snapshot_signal();
    let ctrl_c = shutdown_signal();
    tokio::pin!(ctrl_c);
    let mut lost = false;
    let mut retry = false;
    // A kick or a full lobby is followed by the link closing; that close must not undo the answer.
    let mut refused = false;
    let mut link_down = false;
    let mut exit = None;
    loop {
        if lost && std::mem::take(&mut retry) {
            let hold = Duration::from_secs(u64::from(settings.reconnect_hold_secs_clamped()));
            let (since, attempt) = {
                let mut outage = OUTAGE.lock().unwrap_or_else(|e| e.into_inner());
                let entry = outage.get_or_insert((Instant::now(), 0));
                entry.1 += 1;
                *entry
            };
            if since.elapsed() < hold {
                // The first try goes at once: every second of the gap counts against the game's own timeout.
                let wait = if attempt == 1 { Duration::ZERO } else { Duration::from_secs((1u64 << (attempt - 1).min(4)).min(10)) };
                out.info(&crate::cli_text::tr("cli_reconnecting").replace("{secs}", &wait.as_secs().to_string()));
                // Ctrl-C during the wait ends the session instead of being lost to the next dial.
                tokio::select! {
                    _ = tokio::time::sleep(wait) => exit = Some(RECONNECT.to_string()),
                    _ = shutdown_signal() => {}
                }
                break;
            }
            *OUTAGE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        // The tunnel went down and no relay is left to try: a terminal gets a hint, a script gets an exit.
        if std::mem::take(&mut lost) {
            link_down = true;
            if out.interactive {
                out.info(&crate::cli_text::tr("cli_reconnect_hint"));
            } else {
                exit = Some(crate::cli_text::tr("cli_link_lost"));
                break;
            }
        }
        tokio::select! {
            _ = &mut ctrl_c => {
                out.info(&crate::cli_text::tr("cli_shutting_down"));
                break;
            }
            _ = resources.tick() => watch_memory(settings.report_crashes, out.style(), || session_state("player", members.len(), pending.len(), &settings)),
            _ = snapshot_asked(&mut usr1) => out.info(&dump_now("player", members.len(), pending.len())),
            s = status.recv() => {
                if let Some(report) = reporter.note(&s) {
                    handle.report_links(report).await;
                }
                // Ticket traffic is mesh-internal (our own proof, and Steam's verdict on the host's proof); handle it, never show it.
                if let (Some(m), Some(st)) = (&mesh, &s) {
                    match st {
                        SteamStatus::Ticket { bytes, .. } => {
                            mesh_pending.extend(m.set_ticket(Bytes::from(bytes.clone())));
                        }
                        SteamStatus::TicketResult { ok, .. } => {
                            mesh_pending.extend(m.admit_host(*ok));
                        }
                        SteamStatus::FriendInLobby(friend) => m.vouch_seen(*friend),
                        // Relay-candidate ping ranking came back: record the order and, if no attempt
                        // is in flight yet, route through the best. A late ranking only reorders retries.
                        SteamStatus::RelayRanking { host: h, ranked, .. } => {
                            if relay.wanted && relay.host == Some(*h) {
                                relay.ranked = ranked.iter().map(|(id, ..)| *id).collect();
                                if relay.tried.is_empty() {
                                    relay.attempt(&mesh, &link, &mut mesh_pending, &out);
                                    // Out of relays for a host that was unreachable: retried as one, within the hold.
                                    (lost, retry) = (!relay.wanted, !relay.wanted);
                                }
                            }
                        }
                        _ => {
                            if let Some(SteamStatus::Link(st)) = &s
                                && !st.connecting
                            {
                                hints.pings.insert(st.peer, (st.ping_ms, st.jitter_ms, (st.out_bytes_per_sec.max(0.0) + st.in_bytes_per_sec.max(0.0)) as u64));
                            }
                            // Track who hosts and who offers to relay, for the Denied handler's relay fallback.
                            if let Some(SteamStatus::Member { steam_id, present, is_owner, is_you, relays, .. }) = &s {
                                if relay.host.is_none() && *is_owner && !*is_you {
                                    relay.host = Some(*steam_id);
                                }
                                // A friends-only relay that is not our friend refuses the link, and the retry moves on.
                                // A player without a Steam account is never picked for the user, only by the user.
                                let offered = *relays != porthole_steam::transport::RelayPolicy::Off && !porthole_steam::transport::is_game_server(*steam_id);
                                if offered && *present && !*is_you {
                                    relay.members.insert(*steam_id);
                                } else {
                                    relay.members.remove(steam_id);
                                }
                            }
                            on_status(s, &mut members, me, &out)?;
                        }
                    }
                } else {
                    on_status(s, &mut members, me, &out)?;
                }
                out.prompt();
            }
            _ = route_tick.tick() => {
                if let Some(m) = &mesh
                    && route_now.is_none()
                    && suggest_routes
                {
                    hints.check(m, &link, &relay.members, &members, &out);
                }
            }
            ev = async { pump_raw.as_mut().unwrap().recv().await }, if pump_raw.is_some() && mesh_pending.is_empty() => {
                match ev {
                    Some(ev) => {
                        if let Some(m) = &mesh {
                            mesh_pending.extend(m.filter(ev, &raw_sender));
                            if !m.take_failed_moves().is_empty() {
                                out.info(&crate::cli_text::tr("cli_route_failed"));
                            }
                            let host = m.host();
                            let now = host.and_then(|h| m.routes().into_iter().find(|(p, _)| *p == h).map(|(_, v)| v));
                            if now != route_now {
                                route_now = now;
                                out.info(&route_text("cli_route_done", now, &members));
                            }
                        }
                    }
                    None => pump_raw = None,
                }
            }
            permit = async { core_tx.as_ref().unwrap().clone().reserve_owned().await },
                if core_tx.is_some() && !mesh_pending.is_empty() =>
            {
                match permit {
                    Ok(permit) => {
                        if let Some(ev) = mesh_pending.pop_front() {
                            permit.send(ev);
                        }
                    }
                    // The core's channel closed: the session is ending, stop feeding it.
                    Err(_) => core_tx = None,
                }
            }
            // The ranking never came, or a relay attempt did not connect in time: try the next candidate.
            _ = async {
                match relay.deadline {
                    Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
                    None => std::future::pending().await,
                }
            }, if relay.deadline.is_some() => {
                if opts.ask {
                    exit = Some(ASKED_NO.to_string());
                    break;
                }
                relay.attempt(&mesh, &link, &mut mesh_pending, &out);
                (lost, retry) = (!relay.wanted, !relay.wanted);
            }
            d = dgrams.recv() => {
                #[cfg(feature = "addons")]
                if let Ok(d) = d {
                    addons.dgram(d.addon, d.from, d.data.to_vec());
                }
                #[cfg(not(feature = "addons"))]
                drop(d);
            }
            ev = state.recv() => {
                match ev {
                    Ok(ev) => {
                        if let StateEvent::PasswordRequired { retry: wrong } = ev {
                            if out.interactive {
                                return Err(NEED_PASSWORD.into());
                            }
                            // Nobody to ask: joining again would send the same answer for ever.
                            if out.json {
                                out.event(&ev);
                            }
                            let expired = password.is_empty() && porthole_steam::share_code::parse_access_code(&opts.target).is_some();
                            let key = if expired { "cli_code_expired" } else if wrong { "cli_wrong_password" } else { "cli_password_required" };
                            return Err(crate::cli_text::tr(key));
                        }
                        if opts.ask {
                            match &ev {
                                StateEvent::Redirect { linked, .. } => {
                                    exit = Some(if *linked { ASKED_YES } else { ASKED_NO }.to_string());
                                    break;
                                }
                                StateEvent::Denied { .. } | StateEvent::PeerDisconnected(..) => {
                                    exit = Some(ASKED_NO.to_string());
                                    break;
                                }
                                _ => continue,
                            }
                        }
                        // Could not reach the host directly: a member that relays is asked whether
                        // it has the host before anything goes through it. One that lost the host
                        // too is no way in.
                        if let StateEvent::Denied { reason: DeniedReason::Unreachable } = &ev
                            && !through_via
                            && let (Some(host), PeerLink::Client(_)) = (relay.host, &link)
                            && let Some(member) = relay.members.iter().copied().find(|id| *id != host && !opts.relay_skip.contains(id))
                        {
                            exit = Some(format!("{ASK}{member}"));
                            break;
                        }
                        // A dropped tunnel is retried too; only a deliberate end is final.
                        if let StateEvent::PeerDisconnected(_, reason) = &ev
                            && reason != porthole_core::transport::REDIAL
                        {
                            let r = reason.to_ascii_lowercase();
                            lost = true;
                            retry = !refused && !(r.contains("banned") || r.contains("invite") || r.contains("friends"));
                        }
                        if let StateEvent::Denied { reason } = &ev
                            && !relay.wanted
                        {
                            lost = true;
                            retry = matches!(reason, DeniedReason::Unreachable | DeniedReason::Refused | DeniedReason::HostClosed);
                            refused = !retry;
                        }
                        // Connected (possibly through a relay): stop any relay retry.
                        if let StateEvent::Ready(_) = &ev {
                            *OUTAGE.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            relay.wanted = false;
                            relay.deadline = None;
                        }
                        if let StateEvent::Versions { members: versions } = &ev {
                            for (id, name, ver) in
                                tunnel_version_mismatches(versions, &members, &mut version_flagged, me, &own_version, false)
                            {
                                out.version_action(id, &name, &ver);
                            }
                        }
                        if let StateEvent::ApprovalRequired { proto, port, label } = &ev {
                            pending.push_back((*proto, *port));
                            // out.event below emits the structured approval_required event; only humans need this typed prompt.
                            if !out.json {
                                out.info(
                                    &crate::cli_text::tr("cli_approve_prompt")
                                        .replace("{proto}", proto_str(*proto))
                                        .replace("{port}", &port.to_string())
                                        .replace("{label}", label),
                                );
                            }
                        }
                        // a failed bind leaves the offer open; queue it for a retry
                        if let StateEvent::PortBindFailed { proto, port, .. } = &ev {
                            pending.push_back((*proto, *port));
                        }
                        // The host named the game over the tunnel (a headless host has no lobby to
                        // carry it); show it as our Steam status, but only a real client has a persona.
                        if let StateEvent::LobbyInfo(info) = &ev
                            && let PeerLink::Client(t) = &link
                        {
                            t.command(SteamCommand::HostLobby(info.lobby));
                        }
                        if let StateEvent::HostGame { name } = &ev
                            && let PeerLink::Client(t) = &link
                        {
                            t.command(SteamCommand::SetPeerGame(
                                (!name.is_empty()).then(|| name.clone()),
                            ));
                        }
                        // The mesh only relays to a peer that understands relaying; tell it each peer's advertised capabilities.
                        if let (Some(m), StateEvent::LinkCapabilities { peer, capabilities }) = (&mesh, &ev) {
                            m.set_link_caps(*peer, *capabilities);
                        }
                        match &ev {
                            StateEvent::Graph { links } => hints.graph = links.clone(),
                            StateEvent::RelayRules { members: rules } => {
                                hints.carry_anyone = rules.iter().filter(|(_, r)| *r == porthole_core::protocol::RELAY_ANYONE).map(|(id, _)| *id).collect();
                            }
                            _ => {}
                        }
                        // The host's roster decides who counts and names everyone, Steam lobby or not.
                        if let StateEvent::Roster { members: roster } = &ev {
                            for (id, name, _) in roster {
                                if *id != me {
                                    members.insert(*id, if name.is_empty() { id.to_string() } else { name.clone() });
                                }
                            }
                        }
                        if let (Some(m), StateEvent::Roster { members }) = (&mesh, &ev) {
                            let ids: Vec<u64> = members.iter().map(|(id, _, _)| *id).collect();
                            m.set_members(ids.iter().copied());
                            link.set_session_members(ids);
                        }
                        #[cfg(feature = "addons")]
                        {
                            // A lobby join learns the host only once its link is up; addons tell it by this.
                            if let StateEvent::PeerConnected(h) | StateEvent::Ready(h) = &ev {
                                host_hint = Some(*h);
                            }
                            feed_addon(&addons, &ev, me, host_hint);
                        }
                        out.event(&ev);
                        if let StateEvent::Redirect { host, via, linked } = ev {
                            exit = Some(format!("{REDIRECT}{host} {via} {}", u8::from(linked)));
                            break;
                        }
                        // The member that sent us here said it has the host: it is the way in.
                        if let StateEvent::Denied { reason: DeniedReason::Unreachable } = ev
                            && via_hint.is_some()
                            && !through_via
                        {
                            exit = Some(THROUGH_VIA.to_string());
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
                out.prompt();
            }
            Some(req) = addon_send_rx.recv() => {
                match req {
                    AddonSend::Msg { addon, to, data } => handle.send_addon_msg(addon, to, data).await,
                    AddonSend::Dgram { addon, to, data, held: _held } => handle.send_addon_dgram(addon, to, data),
                    AddonSend::ApprovePort { proto, port, local } => {
                        let proto =
                            if proto.eq_ignore_ascii_case("tcp") { PortProto::Tcp } else { PortProto::Udp };
                        handle.approve(proto, port, local, None).await;
                    }
                    AddonSend::SharePort { .. } => {}
                }
            }
            line = next_line(&mut stdin) => match line {
                Some(line) if crate::ask::is_answer(&line) => crate::ask::answer(&line, out.style()),
                Some(line) => {
                    let answer = line.trim().to_ascii_lowercase();
                    // A port waiting for its answer comes first: a "y" typed for it must not move the route.
                    if let Some(via) = hints.asking.filter(|_| pending.is_empty() && matches!(answer.as_str(), "y" | "yes" | "n" | "no")) {
                        hints.asking = None;
                        if answer.starts_with('y')
                            && let Some(m) = &mesh
                        {
                            start_move(m, &link, Some(via), &members, &mut mesh_pending, &out);
                        }
                        out.prompt();
                        continue;
                    }
                    match peer_command(&line, &mut pending, &handle, &link, &members, &out).await {
                        Console::Stay => out.prompt(),
                        Console::Quit => break,
                        // Through a member no link of ours reaches the host to swap: join again.
                        Console::Reconnect if link_down || relay.host.zip(mesh.as_ref()).is_some_and(|(h, m)| m.route_of(h).is_some()) => {
                            exit = Some(RECONNECT.to_string());
                            break;
                        }
                        Console::Reconnect => {
                            link.redial();
                            out.info(&crate::cli_text::tr("cli_redialing"));
                            out.prompt();
                        }
                        Console::Route(via) => {
                            if let Some(id) = via.filter(|id| porthole_steam::transport::is_game_server(*id)) {
                                let name = members.get(&id).cloned().unwrap_or_else(|| id.to_string());
                                out.info(&crate::cli_text::tr("route_confirm_anonymous").replace("{name}", &name));
                            }
                            if let Some(m) = &mesh {
                                start_move(m, &link, via, &members, &mut mesh_pending, &out);
                            }
                            out.prompt();
                        }
                    }
                }
                None => stdin = false, // stdin closed, stop polling it
            },
        }
    }
    // Only a reconnect leaves without a word; quitting tells the host it was on purpose.
    match exit {
        Some(reason) => {
            handle.shutdown().await;
            Err(reason)
        }
        None => {
            handle.leave().await;
            Ok(())
        }
    }
}

/// Needs a Steam client: a headless login can't see lobbies.
pub async fn browse(opts: BrowseOptions) -> Result<(), String> {
    let mut transport = Config::load().start_steam(opts.relay_mode).map_err(|e| e.to_string())?;
    let mut status = transport.take_status();
    let out = Output { json: opts.json, interactive: interactive(opts.json), host_silent_said: Default::default(), hosting: false };
    if !opts.json {
        out.info(&crate::cli_text::tr("cli_browsing_lobbies"));
    }
    transport.command(SteamCommand::QueryLobbyList);

    // Re-ask until a non-empty list arrives or we give up: the first reply can land (empty) before the client finishes logging in.
    let mut requery = tokio::time::interval(std::time::Duration::from_secs(3));
    requery.tick().await;
    let deadline = tokio::time::sleep(std::time::Duration::from_secs(12));
    tokio::pin!(deadline);
    let mut last: Vec<porthole_steam::transport::LobbyBrowseEntry> = Vec::new();
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            _ = requery.tick() => transport.command(SteamCommand::QueryLobbyList),
            s = status.recv() => match s {
                Some(SteamStatus::LobbyList(entries)) => {
                    if !entries.is_empty() {
                        out.lobby_list(&entries);
                        return Ok(());
                    }
                    last = entries;
                }
                Some(_) => {}
                None => break,
            },
        }
    }
    out.lobby_list(&last);
    Ok(())
}

/// SIGTERM too, so a service manager stopping a headless host gives players a clean goodbye.
/// A host runs for days; a memory climb is only diagnosable if the log has the curve.
fn resource_log() -> tokio::time::Interval {
    tokio::time::interval(Duration::from_secs(60))
}

/// What the session is doing, for a memory report.
fn session_state(role: &str, members: usize, ports: usize, settings: &Config) -> String {
    format!(
        "command line: {role}, {members} members, {ports} ports\n\
         settings: relay {:?}, upload {} kbps, download {} kbps, group packets {}\n\
         \n[settings changed from their defaults]\n{}",
        settings.relay_mode,
        settings.upload_limit_kbps,
        settings.download_limit_kbps,
        settings.group_packets,
        settings.changed_settings(),
    )
}

/// A crash log or memory report from an earlier run: asked about, sent or dropped as the setting says.
fn offer_reports(choice: ReportCrashes, style: crate::ask::Style) {
    crate::reports::keep_previous_crash();
    let pending = crate::reports::to_offer(choice == ReportCrashes::Never);
    match choice {
        ReportCrashes::Always => send_quietly(pending),
        _ if style.json || style.interactive => {
            for report in pending {
                ask_to_send(report, style);
            }
        }
        // Nobody at a terminal to answer: say once where to find it.
        _ if !pending.is_empty() => println!("{}", crate::cli_text::tr("cli_report_waiting")),
        _ => {}
    }
}

fn watch_memory(choice: ReportCrashes, style: crate::ask::Style, state: impl FnOnce() -> String) {
    let Some(fired) = crate::memwatch::tick(None, None, None, state) else { return };
    let Some(report) = fired.report.and_then(|path| crate::reports::pending().into_iter().find(|r| r.path == path)) else {
        return;
    };
    match choice {
        ReportCrashes::Never => crate::reports::discard(&report),
        ReportCrashes::Always => send_quietly(vec![report]),
        ReportCrashes::Ask if style.json || style.interactive => ask_to_send(report, style),
        ReportCrashes::Ask => println!("{}", crate::cli_text::tr("cli_report_waiting")),
    }
}

fn dump_now(role: &str, members: usize, ports: usize) -> String {
    let state = session_state(role, members, ports, &Config::load());
    match crate::memwatch::dump(None, &state) {
        Some(path) => crate::cli_text::tr("cli_dump_saved").replace("{path}", &path.display().to_string()),
        None => crate::cli_text::tr("cli_dump_failed"),
    }
}

/// `kill -USR1 <pid>` saves a snapshot on a box with nobody at its terminal to type `dump`.
#[cfg(unix)]
fn snapshot_signal() -> Option<tokio::signal::unix::Signal> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1()).ok()
}

#[cfg(not(unix))]
fn snapshot_signal() -> Option<()> {
    None
}

#[cfg(unix)]
async fn snapshot_asked(signal: &mut Option<tokio::signal::unix::Signal>) {
    let Some(s) = signal else { return std::future::pending().await };
    // A closed stream would otherwise fire this arm in a loop.
    if s.recv().await.is_none() {
        std::future::pending::<()>().await
    }
}

#[cfg(not(unix))]
async fn snapshot_asked(_: &mut Option<()>) {
    std::future::pending().await
}

fn send_quietly(reports: Vec<crate::reports::Pending>) {
    if reports.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for report in reports {
            let sent = crate::reports::send(&report).is_ok();
            crate::logbook::line(if sent { "report sent" } else { "report could not be sent" });
        }
    });
}

fn ask_to_send(report: crate::reports::Pending, style: crate::ask::Style) {
    use crate::ask::Answer;
    use crate::cli_text::tr;
    crate::reports::offered(&report);
    let text = match (report.kind, report.memory_mb) {
        (crate::reports::Kind::Crash, _) => tr("cli_report_ask_crash"),
        (_, _) if report.requested => tr("cli_report_ask_snapshot"),
        (_, _) if report.handles => tr("cli_report_ask_handles"),
        (_, Some(mb)) => tr("cli_report_ask_memory").replace("{size}", &crate::output::human(mb * 1024 * 1024)),
        (_, None) => tr("cli_report_ask_handles"),
    };
    let on_answer = Box::new(move |answer: Answer| match answer {
        Answer::Yes => match crate::reports::send(&report) {
            Ok(()) => tr("report_sent"),
            Err(_) => tr("report_send_failed"),
        },
        Answer::No => tr("cli_report_kept"),
        Answer::Never => {
            let mut cfg = Config::load();
            cfg.report_crashes = ReportCrashes::Never;
            cfg.save();
            crate::reports::discard_all();
            tr("cli_report_never")
        }
    });
    crate::ask::ask(crate::ask::Question { id: "report", text, on_answer }, style);
}

static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static STOP: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Ctrl-C or SIGTERM, caught by one watcher for the whole process: once tokio owns a signal, one
/// that came between two sessions (a dropped link, the next join starting) found no listener and
/// was lost, and the command line went on rejoining with the game's ports held.
async fn shutdown_signal() {
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        tokio::spawn(async {
            os_signal().await;
            STOPPING.store(true, std::sync::atomic::Ordering::SeqCst);
            STOP.notify_waiters();
        });
    });
    let notified = STOP.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    if !stopping() {
        notified.await;
    }
}

/// A Ctrl-C or SIGTERM has come: no further session starts.
pub fn stopping() -> bool {
    STOPPING.load(std::sync::atomic::Ordering::SeqCst)
}

async fn os_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(term) => term,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn next_line(stdin: &mut bool) -> Option<String> {
    if *stdin { read_line().await } else { std::future::pending().await }
}

/// Read by one thread for the process, so successive sessions never race for a line.
fn terminal() -> &'static tokio::sync::Mutex<mpsc::UnboundedReceiver<String>> {
    static LINES: std::sync::OnceLock<tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>> = std::sync::OnceLock::new();
    LINES.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        tokio::sync::Mutex::new(rx)
    })
}

pub async fn read_line() -> Option<String> {
    terminal().lock().await.recv().await
}

/// Only a human at a real terminal gets a prompt and clear-line; a pipe gets plain lines.
fn interactive(json: bool) -> bool {
    use std::io::IsTerminal;
    !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

fn parse_proto_port(s: &str) -> Option<(PortProto, u16)> {
    let (proto, port) = s.split_once('/')?;
    let proto = match proto.trim().to_ascii_lowercase().as_str() {
        "tcp" => PortProto::Tcp,
        "udp" => PortProto::Udp,
        _ => return None,
    };
    Some((proto, port.trim().parse().ok()?))
}

fn rest_of(line: &str) -> &str {
    line.split_once(char::is_whitespace).map(|x| x.1).unwrap_or("").trim()
}

fn parse_relay_mode(s: &str) -> Result<RelayMode, String> {
    match s.replace('-', "_").to_ascii_lowercase().as_str() {
        "default" | "auto" => Ok(RelayMode::Default),
        "prefer_direct" | "direct" => Ok(RelayMode::PreferDirect),
        "prefer_relay" => Ok(RelayMode::PreferRelay),
        "force_relay" | "relay" => Ok(RelayMode::ForceRelay),
        _ => Err(format!("unknown relay mode '{s}' (use default | prefer-direct | prefer-relay | force-relay)")),
    }
}

const ICE_USAGE: &str = "usage: ice <automatic|steam-relay|stun|turn|reload>";

fn ice_route(mut cfg: Config, choice: &str) -> Result<(RelayMode, IceConfig), String> {
    if !choice.eq_ignore_ascii_case("reload") {
        let method = ConnectionMethod::parse(choice).ok_or(ICE_USAGE)?;
        (cfg.relay_mode, cfg.ice.mode) = method.modes();
    }
    cfg.ice.validate().map_err(|error| error.to_string())?;
    Ok((cfg.relay_mode, cfg.ice))
}

fn apply_ice(line: &str, account: Option<u64>, out: &Output, send: impl FnOnce(RelayMode, IceConfig)) {
    let cfg = Config::load();
    let cfg = account.and_then(|id| cfg.signed_in(id)).unwrap_or(cfg);
    match ice_route(cfg, rest_of(line)) {
        Ok((relay, ice)) => {
            send(relay, ice);
            out.info(&crate::cli_text::tr("cli_redial_hint"));
        }
        Err(error) => out.info(&error),
    }
}

/// Returned by `peer` when the host wants a password and a terminal can ask for one.
pub const NEED_PASSWORD: &str = "password required";
/// Returned by `peer` when its console asked for a fresh join; the caller runs it again.
pub const RECONNECT: &str = "reconnect";
/// Returned by `peer` when a member named its host: "redirect <host> <member>".
pub const REDIRECT: &str = "redirect ";
/// Returned by `peer` when the host was unreachable and the member that redirected us is next.
pub const THROUGH_VIA: &str = "through the member";

/// Returned by `peer` when the host was unreachable and a member that relays is to be asked
/// whether it reaches it: "ask <member>".
pub const ASK: &str = "ask ";
pub const ASKED_YES: &str = "asked: reaches the host";
pub const ASKED_NO: &str = "asked: no host";
/// How long a member has to answer.
const ASK_WAIT: Duration = Duration::from_secs(6);

/// (host, member, whether the member has a link to the host and hears it)
pub fn parse_redirect(e: &str) -> Option<(u64, u64, bool)> {
    let mut words = e.strip_prefix(REDIRECT)?.split(' ');
    Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?, words.next()? == "1"))
}

pub fn parse_ask(e: &str) -> Option<u64> {
    e.strip_prefix(ASK)?.parse().ok()
}

/// (outage start, retries); kept across the fresh session each retry starts.
static OUTAGE: std::sync::Mutex<Option<(Instant, u32)>> = std::sync::Mutex::new(None);

enum Console {
    Stay,
    Quit,
    Reconnect,
    /// None = back onto the direct link.
    Route(Option<u64>),
}

const PEER_HELP: &str = "commands:\n  \
y [local-port] | n | approve <tcp|udp>/<port> [local-port] | reject <tcp|udp>/<port> | revoke <tcp|udp>/<port>\n  \
remap <tcp|udp>/<port> <local-port> | broadcast <tcp|udp>/<port> <on|off>\n  \
auto-approve <on|off> [tcp/port,udp/port,...]\n  \
invite <steamid> | uninvite <steamid>\n  \
members | download-limit <kbps> | chat <message> | route <member|direct>\n  \
relay <default|prefer-direct|prefer-relay|force-relay> | ice <automatic|steam-relay|stun|turn|reload> | relay-cluster <code|auto> | reconnect\n  \
dump | help | quit";
const HOST_HELP: &str = "commands:\n  \
members | chat <message>\n  \
kick <steamid> | ban <steamid> | unban <steamid>\n  \
invite <steamid> | uninvite <steamid> | allow <steamid> | members-may-invite <on|off>\n  \
add <tcp|udp>/<host:port[:exposed]> | repoint <same> | remove <tcp|udp>/<port>\n  \
game [name] | password [pw] | token [code] | visibility <public|friends|private>\n  \
max-players <n> | browser <on|off> [description]\n  \
upload-limit <kbps> | download-limit <kbps> | group-packets <on|off>\n  \
relay <default|prefer-direct|prefer-relay|force-relay> | ice <automatic|steam-relay|stun|turn|reload> | relay-cluster <code|auto> | reconnect\n  \
dump | help | quit";

/// At most every 5 s; a change waits for the next slot, not another change.
#[derive(Default)]
struct LinkReporter {
    links: HashMap<u64, porthole_core::protocol::Link>,
    last: Option<Instant>,
    dirty: bool,
}

impl LinkReporter {
    fn note(&mut self, s: &Option<SteamStatus>) -> Option<Vec<porthole_core::protocol::Link>> {
        match s {
            Some(SteamStatus::Link(st)) if !st.connecting => {
                let link = porthole_core::protocol::Link {
                    peer: st.peer,
                    relayed: st.relayed,
                    pop: st.relay_pop,
                    remote_pop: st.remote_pop,
                    ms: st.ping_ms.clamp(0, u16::MAX as i32) as u16,
                };
                self.dirty |= self.links.insert(st.peer, link) != Some(link);
            }
            Some(SteamStatus::Member { steam_id, present: false, .. }) => self.dirty |= self.links.remove(steam_id).is_some(),
            _ => {}
        }
        if !self.dirty || self.last.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return None;
        }
        self.last = Some(Instant::now());
        self.dirty = false;
        Some(self.links.values().copied().collect())
    }
}

#[derive(Default)]
struct RouteHints {
    /// (ping, jitter, bytes/s both ways).
    pings: HashMap<u64, (i32, f32, u64)>,
    streak: Option<(u64, u8)>,
    graph: Vec<(u64, porthole_core::protocol::Link)>,
    carry_anyone: HashSet<u64>,
    hinted: HashSet<u64>,
    probed: HashSet<u64>,
    asking: Option<u64>,
}


impl RouteHints {
    fn check(&mut self, m: &Arc<Mesh>, link: &PeerLink, steam_carriers: &HashSet<u64>, members: &HashMap<u64, String>, out: &Output) {
        let Some(host) = m.host() else { return };
        let steady = |(_, jitter, bytes): &(i32, f32, u64)| *jitter <= ROUTE_JITTER_MS && *bytes < ROUTE_BUSY_BPS;
        let Some(now) = self.pings.get(&host).filter(|p| steady(p)).map(|p| p.0 + test_host_ping_ms()).filter(|p| *p >= ROUTE_SLOW_MS) else {
            self.streak = None;
            return;
        };
        let onward = |id: u64| {
            self.graph
                .iter()
                .find(|(from, l)| (*from == id && l.peer == host) || (*from == host && l.peer == id))
                .map(|(_, l)| i32::from(l.ms))
        };
        let mut best: Option<(u64, i32)> = None;
        let mut probe = Vec::new();
        let offered = |id: &u64| *id != host && !porthole_steam::transport::is_game_server(*id);
        for id in self.carry_anyone.iter().chain(steam_carriers.iter()).copied().filter(offered) {
            let Some(rest) = onward(id) else { continue };
            match self.pings.get(&id) {
                Some(ours) if !steady(ours) => {}
                Some(ours) => {
                    let total = ours.0 + rest;
                    if best.is_none_or(|(_, b)| total < b) {
                        best = Some((id, total));
                    }
                }
                None if !self.probed.contains(&id) => probe.push(id),
                None => {}
            }
        }
        let want = link.want_link();
        for id in probe {
            self.probed.insert(id);
            want(id);
        }
        let Some((id, total)) = best.filter(|(_, total)| total + ROUTE_GAIN_MS <= now && total * 10 <= now * 7) else {
            self.streak = None;
            return;
        };
        let streak = match self.streak {
            Some((last, n)) if last == id => n.saturating_add(1),
            _ => 1,
        };
        self.streak = Some((id, streak));
        if streak >= ROUTE_STREAK && self.hinted.insert(id) {
            let name = members.get(&id).cloned().unwrap_or_else(|| id.to_string());
            let key = if out.interactive && self.asking.is_none() { "cli_route_ask" } else { "cli_route_hint" };
            if key == "cli_route_ask" {
                self.asking = Some(id);
            }
            out.info(
                &crate::cli_text::tr(key)
                    .replace("{name}", &name)
                    .replace("{via}", &total.to_string())
                    .replace("{now}", &now.to_string()),
            );
        }
    }
}

fn route_text(key: &str, via: Option<u64>, members: &HashMap<u64, String>) -> String {
    let place = match via {
        Some(id) => crate::cli_text::tr("cli_route_through").replace("{name}", members.get(&id).map_or(&id.to_string(), |n| n)),
        None => crate::cli_text::tr("cli_route_direct"),
    };
    crate::cli_text::tr(key).replace("{where}", &place)
}

fn start_move(m: &Arc<Mesh>, link: &PeerLink, via: Option<u64>, members: &HashMap<u64, String>, pending: &mut VecDeque<TransportEvent>, out: &Output) {
    use porthole_core::transport::mesh::MoveStart;
    match m.begin_move(via) {
        MoveStart::Started(outs) => {
            pending.extend(outs);
            out.info(&route_text("cli_route_moving", via, members));
            if let Some(relay) = via {
                match link {
                    PeerLink::Client(t) => t.command(SteamCommand::ConnectMember(relay)),
                    PeerLink::Headless(t) => t.command(ServerCommand::ConnectMember(relay)),
                }
            }
        }
        MoveStart::Already => out.info(&route_text("cli_route_done", via, members)),
        MoveStart::Busy => out.info(&crate::cli_text::tr("cli_route_busy")),
        MoveStart::Unsupported => out.info(&crate::cli_text::tr("cli_route_unsupported")),
    }
}

/// `y`/`n` answer the oldest pending offer; `approve`/`reject`/`revoke` name a port so scripts
/// don't depend on offer order.
async fn peer_command(
    line: &str,
    pending: &mut VecDeque<(PortProto, u16)>,
    handle: &PeerHandle,
    link: &PeerLink,
    members: &HashMap<u64, String>,
    out: &Output,
) -> Console {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else { return Console::Stay };
    let cmd = cmd.to_ascii_lowercase();
    match cmd.as_str() {
        "y" | "yes" | "n" | "no" => {
            let Some((proto, port)) = pending.front().copied() else {
                out.info(&crate::cli_text::tr("cli_nothing_waiting"));
                return Console::Stay;
            };
            if matches!(cmd.as_str(), "y" | "yes") {
                let local = words.next().and_then(|w| w.parse::<u16>().ok());
                // CLI has no per-port interface picker; the global --bind address applies.
                handle.approve(proto, port, local, None).await;
            } else {
                handle.reject(proto, port).await;
            }
            pending.pop_front();
            if let Some((proto, port)) = pending.front().filter(|_| !out.json) {
                out.info(
                    &crate::cli_text::tr("cli_approve_prompt_short")
                        .replace("{proto}", proto_str(*proto))
                        .replace("{port}", &port.to_string()),
                );
            }
        }
        "approve" => match words.next().and_then(parse_proto_port) {
            Some((proto, port)) => {
                let local = words.next().and_then(|w| w.parse::<u16>().ok());
                handle.approve(proto, port, local, None).await;
                pending.retain(|p| *p != (proto, port));
            }
            None => out.info("usage: approve <tcp|udp>/<port> [local-port]"),
        },
        "reject" => match words.next().and_then(parse_proto_port) {
            Some((proto, port)) => {
                handle.reject(proto, port).await;
                pending.retain(|p| *p != (proto, port));
            }
            None => out.info("usage: reject <tcp|udp>/<port>"),
        },
        "revoke" => match words.next().and_then(parse_proto_port) {
            Some((proto, port)) => handle.revoke(proto, port).await,
            None => out.info("usage: revoke <tcp|udp>/<port>"),
        },
        // A later approve re-binds an accepted port, so a remap or a broadcast switch is just that.
        "remap" => match (words.next().and_then(parse_proto_port), words.next().and_then(|w| w.parse::<u16>().ok())) {
            (Some((proto, port)), Some(local)) => handle.approve(proto, port, Some(local), None).await,
            _ => out.info("usage: remap <tcp|udp>/<port> <local-port>"),
        },
        "broadcast" => match (words.next().and_then(parse_proto_port), words.next().map(|s| s.to_ascii_lowercase())) {
            (Some((proto, port)), Some(on)) if on == "on" => {
                handle.approve(proto, port, None, Some(std::net::Ipv4Addr::UNSPECIFIED.into())).await
            }
            (Some((proto, port)), Some(off)) if off == "off" => handle.approve(proto, port, None, None).await,
            _ => out.info("usage: broadcast <tcp|udp>/<port> <on|off>"),
        },
        "members" => out.members(members),
        // Bring a friend in through the host (which applies its "members may invite" rule) and, in
        // a Steam lobby, send them the join popup, as the GUI's invite does.
        "invite" => match words.next().and_then(|w| w.parse::<u64>().ok()) {
            Some(member) => {
                handle.send_invite(member).await;
                if let PeerLink::Client(t) = link {
                    t.command(SteamCommand::Invite(member));
                }
            }
            None => out.info("usage: invite <steamid>"),
        },
        "uninvite" => match words.next().and_then(|w| w.parse::<u64>().ok()) {
            Some(member) => handle.send_uninvite(member).await,
            None => out.info("usage: uninvite <steamid>"),
        },
        "auto-approve" => match words.next().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("on") => {
                let ports = words.next().map(parse_auto_approve_ports).unwrap_or_default();
                handle.set_auto_approve(true, ports).await;
                out.info(&crate::cli_text::tr("cli_auto_approve_on"));
            }
            Some("off") => {
                handle.set_auto_approve(false, HashSet::new()).await;
                out.info(&crate::cli_text::tr("cli_auto_approve_off"));
            }
            _ => out.info("usage: auto-approve <on|off> [tcp/port,udp/port,...]"),
        },
        "download-limit" => match words.next().and_then(|w| w.parse::<u32>().ok()) {
            Some(kbps) => {
                handle.set_download_limit(kbps).await;
                out.info(&crate::cli_text::tr("cli_download_limit_set").replace("{kbps}", &kbps.to_string()));
            }
            None => out.info("usage: download-limit <kbps>  (0 = unlimited)"),
        },
        "chat" => {
            let text = rest_of(line);
            if text.is_empty() {
                out.info("usage: chat <message>");
            } else {
                handle.send_chat(text.to_string()).await;
            }
        }
        "help" | "?" => out.info(PEER_HELP),
        "dump" => out.info(&dump_now("player", members.len(), pending.len())),
        "ice" => match link {
            PeerLink::Client(t) => apply_ice(line, Some(t.own_steam_id), out, |relay, ice| t.command(SteamCommand::SetConnectionRoute(relay, ice))),
            PeerLink::Headless(t) => apply_ice(line, None, out, |relay, ice| t.command(ServerCommand::SetConnectionRoute(relay, ice))),
        },
        "relay" => match words.next().map(parse_relay_mode) {
            Some(Ok(mode)) => {
                link.set_relay_mode(mode);
                out.info(&crate::cli_text::tr("cli_relay_mode_updated"));
                out.info(&crate::cli_text::tr("cli_redial_hint"));
            }
            Some(Err(e)) => out.info(&format!("usage: relay <mode>  ({e})")),
            None => out.info("usage: relay <default|prefer-direct|prefer-relay|force-relay>"),
        },
        "relay-cluster" => match words.next() {
            Some(code) => {
                let code = code.trim().to_ascii_lowercase();
                link.set_relay_cluster((code != "auto").then_some(code.clone()));
                out.info(&crate::cli_text::tr("cli_relay_cluster_set").replace("{code}", &code));
                out.info(&crate::cli_text::tr("cli_redial_hint"));
            }
            None => out.info("usage: relay-cluster <code|auto>  (e.g. fra, sgp)"),
        },
        "reconnect" => return Console::Reconnect,
        "route" => {
            let target = rest_of(line).trim();
            if target.eq_ignore_ascii_case("direct") {
                return Console::Route(None);
            }
            let found = target
                .parse::<u64>()
                .ok()
                .filter(|id| members.contains_key(id))
                .or_else(|| members.iter().find(|(_, n)| n.eq_ignore_ascii_case(target)).map(|(id, _)| *id));
            match found {
                Some(id) => return Console::Route(Some(id)),
                None => out.info(&crate::cli_text::tr("cli_route_who")),
            }
        }
        "quit" | "exit" => {
            out.info(&crate::cli_text::tr("cli_shutting_down"));
            return Console::Quit;
        }
        other => out.info(&crate::cli_text::tr("cli_unknown_command").replace("{other}", other)),
    }
    Console::Stay
}

/// Who each member brought, so a member can take only their own invite back.
struct HostRuntime {
    has_password: bool,
    members_may_invite: bool,
    visibility: LobbyVisibility,
    lobby: u64,
    invited_friends: HashMap<u64, u64>,
}

impl HostRuntime {
    /// What players are told about the lobby over the tunnel.
    fn info(&self) -> porthole_core::protocol::LobbyInfo {
        use porthole_core::protocol::{VIS_FRIENDS, VIS_PRIVATE, VIS_PUBLIC};
        let visibility = match self.visibility {
            LobbyVisibility::Public => VIS_PUBLIC,
            LobbyVisibility::FriendsOnly => VIS_FRIENDS,
            LobbyVisibility::Private => VIS_PRIVATE,
        };
        porthole_core::protocol::LobbyInfo { visibility, members_may_invite: self.members_may_invite, lobby: self.lobby, addons: String::new() }
    }

    /// A friend who dialed a member comes into a friends-only lobby; one the member sees in the
    /// Steam lobby also into an invite-only one, which Steam let nobody into without an invite.
    fn vouch_counts(&self, how: porthole_core::Asked) -> bool {
        use porthole_core::Asked;
        match how {
            Asked::InPerson => true,
            Asked::Dialed => self.members_may_invite && self.visibility == LobbyVisibility::FriendsOnly,
            Asked::InLobby => self.members_may_invite && self.visibility != LobbyVisibility::Public,
        }
    }
}

async fn host_command(
    line: &str,
    transport: &SteamTransport,
    handle: &porthole_core::HostHandle,
    mesh: &Mesh,
    members: &HashMap<u64, String>,
    hr: &mut HostRuntime,
    out: &Output,
) -> bool {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else { return false };
    let arg = words.next();
    let peer_id = arg.and_then(|w| w.parse::<u64>().ok());
    match cmd.to_ascii_lowercase().as_str() {
        "kick" => match peer_id {
            Some(peer) => handle.kick(peer).await,
            None => out.info("usage: kick <steamid>"),
        },
        "ban" => match peer_id {
            Some(peer) => {
                handle.ban(peer).await;
                transport.command(SteamCommand::Ban(peer));
            }
            None => out.info("usage: ban <steamid>"),
        },
        "unban" => match peer_id {
            Some(peer) => transport.command(SteamCommand::Unban(peer)),
            None => out.info("usage: unban <steamid>"),
        },
        "invite" => match peer_id {
            Some(peer) => transport.command(SteamCommand::Invite(peer)),
            None => out.info("usage: invite <steamid>"),
        },
        "add" => match parse_backends(rest_of(line)) {
            Ok(backends) => {
                for backend in backends {
                    handle.add_backend(backend).await;
                }
            }
            Err(e) => out.info(&format!("usage: add <tcp|udp>/<host:port[:exposed]>  ({e})")),
        },
        "remove" => match arg.and_then(parse_proto_port) {
            Some((proto, port)) => handle.remove_backend(proto, port).await,
            None => out.info("usage: remove <tcp|udp>/<port>"),
        },
        // Point an already-offered port at a different backend without the peer re-approving.
        "repoint" => match parse_backends(rest_of(line)) {
            Ok(backends) => {
                for backend in backends {
                    handle.repoint_backend(backend).await;
                }
            }
            Err(e) => out.info(&format!("usage: repoint <tcp|udp>/<host:port[:exposed]>  ({e})")),
        },
        "allow" => match peer_id {
            Some(peer) => transport.command(SteamCommand::Allow(peer)),
            None => out.info("usage: allow <steamid>"),
        },
        "uninvite" => match peer_id {
            Some(peer) => transport.command(SteamCommand::Uninvite(peer)),
            None => out.info("usage: uninvite <steamid>"),
        },
        "game" => {
            let name = rest_of(line);
            transport.command(SteamCommand::SetGame((!name.is_empty()).then(|| name.to_string())));
            out.info(&if name.is_empty() {
                crate::cli_text::tr("cli_game_name_cleared")
            } else {
                crate::cli_text::tr("cli_game_name_set")
            });
        }
        "password" => {
            let pw = rest_of(line);
            hr.has_password = !pw.is_empty();
            // A member joining through a relay seals with the secret it joined with.
            mesh.set_password(pw);
            handle.set_password(pw.to_string()).await;
            out.info(&if pw.is_empty() {
                crate::cli_text::tr("cli_password_cleared")
            } else {
                crate::cli_text::tr("cli_password_set")
            });
        }
        "token" => {
            let user = rest_of(line);
            if user.is_empty() {
                mesh.set_token("");
                handle.set_access_token(String::new()).await;
                out.info(&crate::cli_text::tr("cli_access_token_cleared"));
            } else {
                let code = porthole_steam::share_code::encode_access_code(transport.own_steam_id, user);
                // Accept exactly the token the code carries (its canonical form), so a hand-typed value and a pasted code always match.
                let token = porthole_steam::share_code::parse_access_code(&code)
                    .map(|(_, t)| t)
                    .unwrap_or_else(|| user.to_string());
                mesh.set_token(&token);
                handle.set_access_token(token).await;
                out.info(
                    &crate::cli_text::tr("cli_temporary_share_code").replace("{code}", &code),
                );
            }
        }
        "max-players" => match arg.and_then(|w| w.parse::<u32>().ok()) {
            Some(n) => {
                let limit = n.clamp(1, porthole_steam::transport::STEAM_MAX_LOBBY_MEMBERS);
                transport.command(SteamCommand::SetMaxPlayers(limit));
                handle.set_max_peers(limit as usize - 1).await;
                out.info(&crate::cli_text::tr("cli_max_players_set").replace("{n}", &limit.to_string()));
            }
            None => out.info("usage: max-players <n>  (you included, at most 250)"),
        },
        "upload-limit" => match arg.and_then(|w| w.parse::<u32>().ok()) {
            Some(kbps) => {
                transport.command(SteamCommand::SetUploadLimit(kbps));
                out.info(&crate::cli_text::tr("cli_upload_limit_set").replace("{kbps}", &kbps.to_string()));
            }
            None => out.info("usage: upload-limit <kbps>  (0 = unlimited)"),
        },
        "download-limit" => match arg.and_then(|w| w.parse::<u32>().ok()) {
            Some(kbps) => {
                handle.set_download_limit(kbps).await;
                out.info(&crate::cli_text::tr("cli_download_limit_set").replace("{kbps}", &kbps.to_string()));
            }
            None => out.info("usage: download-limit <kbps>  (0 = unlimited)"),
        },
        "ice" => apply_ice(line, Some(transport.own_steam_id), out, |relay, ice| transport.command(SteamCommand::SetConnectionRoute(relay, ice))),
        "relay" => match arg.map(parse_relay_mode) {
            Some(Ok(mode)) => {
                transport.command(SteamCommand::SetRelayMode(mode));
                out.info(&crate::cli_text::tr("cli_relay_mode_updated"));
                out.info(&crate::cli_text::tr("cli_redial_hint"));
            }
            Some(Err(e)) => out.info(&format!("usage: relay <mode>  ({e})")),
            None => out.info("usage: relay <default|prefer-direct|prefer-relay|force-relay>"),
        },
        "relay-cluster" => match arg {
            Some(code) => {
                let code = code.trim().to_ascii_lowercase();
                let pick = (code != "auto").then_some(code.clone());
                transport.command(SteamCommand::SetRelayCluster(pick));
                out.info(&crate::cli_text::tr("cli_relay_cluster_set").replace("{code}", &code));
                out.info(&crate::cli_text::tr("cli_redial_hint"));
            }
            None => out.info("usage: relay-cluster <code|auto>  (e.g. fra, sgp)"),
        },
        "reconnect" => {
            transport.command(SteamCommand::Redial);
            out.info(&crate::cli_text::tr("cli_redialing"));
        }
        "group-packets" => match arg.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("on") => {
                transport.command(SteamCommand::SetGroupPackets(true));
                out.info(&crate::cli_text::tr("cli_grouping_packets"));
            }
            Some("off") => {
                transport.command(SteamCommand::SetGroupPackets(false));
                out.info(&crate::cli_text::tr("cli_sending_each_packet"));
            }
            _ => out.info("usage: group-packets <on|off>"),
        },
        "members-may-invite" | "mmi" => match arg.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("on") => {
                hr.members_may_invite = true;
                transport.command(SteamCommand::SetMembersMayInvite(true));
                out.info(&crate::cli_text::tr("cli_mmi_on"));
            }
            Some("off") => {
                hr.members_may_invite = false;
                transport.command(SteamCommand::SetMembersMayInvite(false));
                out.info(&crate::cli_text::tr("cli_mmi_off"));
            }
            _ => out.info("usage: members-may-invite <on|off>"),
        },
        "browser" => match arg.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("on") => {
                let description = rest_of(rest_of(line)).to_string();
                transport.command(SteamCommand::SetBrowserListing {
                    show: true,
                    description,
                    has_password: hr.has_password,
                });
                out.info(&crate::cli_text::tr("cli_browser_listed"));
            }
            Some("off") => {
                transport.command(SteamCommand::SetBrowserListing {
                    show: false,
                    description: String::new(),
                    has_password: hr.has_password,
                });
                out.info(&crate::cli_text::tr("cli_browser_removed"));
            }
            _ => out.info("usage: browser <on|off> [description]"),
        },
        // Live visibility change (Steam SetLobbyType, no recreation - members stay).
        "visibility" | "vis" => match arg.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("public") => {
                hr.visibility = LobbyVisibility::Public;
                transport.command(SteamCommand::SetVisibility(LobbyVisibility::Public));
                out.info(&crate::cli_text::tr("cli_visibility_public"));
            }
            Some("friends") => {
                hr.visibility = LobbyVisibility::FriendsOnly;
                transport.command(SteamCommand::SetVisibility(LobbyVisibility::FriendsOnly));
                out.info(&crate::cli_text::tr("cli_visibility_friends"));
            }
            Some("private") => {
                hr.visibility = LobbyVisibility::Private;
                transport.command(SteamCommand::SetVisibility(LobbyVisibility::Private));
                out.info(&crate::cli_text::tr("cli_visibility_private"));
            }
            _ => out.info("usage: visibility <public|friends|private>"),
        },
        "chat" => {
            let text = rest_of(line);
            if text.is_empty() {
                out.info("usage: chat <message>");
            } else {
                handle.send_chat(text.to_string()).await;
            }
        }
        "members" => out.members(members),
        "help" | "?" => out.info(HOST_HELP),
        "dump" => out.info(&dump_now("host", members.len(), 0)),
        "quit" | "exit" => {
            out.info(&crate::cli_text::tr("cli_shutting_down"));
            return true;
        }
        other => out.info(&crate::cli_text::tr("cli_unknown_command").replace("{other}", other)),
    }
    false
}

const SERVE_HELP: &str = "commands:\n  \
members | chat <message>\n  \
kick <steamid> | ban <steamid> | unban <steamid> | allow <steamid> | disallow <steamid>\n  \
add <tcp|udp>/<host:port[:exposed]> | repoint <same> | remove <tcp|udp>/<port>\n  \
password [pw] | token [code] | max-players <n> | download-limit <kbps> | upload-limit <kbps>\n  \
relay <mode> | ice <automatic|steam-relay|stun|turn|reload> | relay-cluster <code|auto> | group-packets <on|off> | reconnect\n  \
dump | help | quit";

async fn serve_command(
    line: &str,
    transport: &ServerTransport,
    handle: &porthole_core::HostHandle,
    mesh: &Mesh,
    members: &HashMap<u64, String>,
    out: &Output,
) -> bool {
    let mut words = line.split_whitespace();
    let Some(cmd) = words.next() else { return false };
    let arg = words.next();
    let peer_id = arg.and_then(|w| w.parse::<u64>().ok());
    match cmd.to_ascii_lowercase().as_str() {
        "kick" => match peer_id {
            Some(peer) => handle.kick(peer).await,
            None => out.info("usage: kick <steamid>"),
        },
        "ban" => match peer_id {
            Some(peer) => {
                handle.ban(peer).await;
                transport.command(ServerCommand::Ban(peer));
            }
            None => out.info("usage: ban <steamid>"),
        },
        "unban" => match peer_id {
            Some(peer) => transport.command(ServerCommand::Unban(peer)),
            None => out.info("usage: unban <steamid>"),
        },
        "allow" => match peer_id {
            Some(peer) => {
                transport.command(ServerCommand::Allow(peer));
                transport.command(ServerCommand::SetInviteOnly(true));
            }
            None => out.info("usage: allow <steamid>"),
        },
        "disallow" => match peer_id {
            Some(peer) => transport.command(ServerCommand::Disallow(peer)),
            None => out.info("usage: disallow <steamid>"),
        },
        "add" => match parse_backends(rest_of(line)) {
            Ok(backends) => {
                for backend in backends {
                    handle.add_backend(backend).await;
                }
            }
            Err(e) => out.info(&format!("usage: add <tcp|udp>/<host:port[:exposed]>  ({e})")),
        },
        "remove" => match arg.and_then(parse_proto_port) {
            Some((proto, port)) => handle.remove_backend(proto, port).await,
            None => out.info("usage: remove <tcp|udp>/<port>"),
        },
        "repoint" => match parse_backends(rest_of(line)) {
            Ok(backends) => {
                for backend in backends {
                    handle.repoint_backend(backend).await;
                }
            }
            Err(e) => out.info(&format!("usage: repoint <tcp|udp>/<host:port[:exposed]>  ({e})")),
        },
        "password" => {
            let pw = rest_of(line);
            // A member joining through a relay seals with the secret it joined with.
            mesh.set_password(pw);
            handle.set_password(pw.to_string()).await;
            out.info(&if pw.is_empty() {
                crate::cli_text::tr("cli_password_cleared")
            } else {
                crate::cli_text::tr("cli_password_set")
            });
        }
        "token" => {
            let user = rest_of(line);
            if user.is_empty() {
                mesh.set_token("");
                handle.set_access_token(String::new()).await;
                out.info(&crate::cli_text::tr("cli_access_token_cleared"));
            } else {
                let code = porthole_steam::share_code::encode_access_code(transport.own_steam_id, user);
                // Accept exactly the token the code carries (its canonical form), so a hand-typed value and a pasted code always match.
                let token = porthole_steam::share_code::parse_access_code(&code)
                    .map(|(_, t)| t)
                    .unwrap_or_else(|| user.to_string());
                mesh.set_token(&token);
                handle.set_access_token(token).await;
                out.info(
                    &crate::cli_text::tr("cli_temporary_share_code").replace("{code}", &code),
                );
            }
        }
        "download-limit" => match arg.and_then(|w| w.parse::<u32>().ok()) {
            Some(kbps) => {
                handle.set_download_limit(kbps).await;
                out.info(&crate::cli_text::tr("cli_download_limit_set").replace("{kbps}", &kbps.to_string()));
            }
            None => out.info("usage: download-limit <kbps>  (0 = unlimited)"),
        },
        "chat" => {
            let text = rest_of(line);
            if text.is_empty() {
                out.info("usage: chat <message>");
            } else {
                handle.send_chat(text.to_string()).await;
            }
        }
        "max-players" => match arg.and_then(|w| w.parse::<u32>().ok()) {
            Some(n) => {
                handle.set_max_peers(n as usize).await;
                out.info(&crate::cli_text::tr("cli_max_players_set").replace("{n}", &n.to_string()));
            }
            None => out.info("usage: max-players <n>"),
        },
        "upload-limit" => match arg.and_then(|w| w.parse::<u32>().ok()) {
            Some(kbps) => {
                transport.command(ServerCommand::SetUploadLimit(kbps));
                out.info(&crate::cli_text::tr("cli_upload_limit_set").replace("{kbps}", &kbps.to_string()));
            }
            None => out.info("usage: upload-limit <kbps>  (0 = unlimited)"),
        },
        "ice" => apply_ice(line, None, out, |relay, ice| transport.command(ServerCommand::SetConnectionRoute(relay, ice))),
        "relay" => match arg.map(parse_relay_mode) {
            Some(Ok(mode)) => {
                transport.command(ServerCommand::SetRelayMode(mode));
                out.info(&crate::cli_text::tr("cli_relay_mode_updated"));
                out.info(&crate::cli_text::tr("cli_redial_hint"));
            }
            Some(Err(e)) => out.info(&format!("usage: relay <mode>  ({e})")),
            None => out.info("usage: relay <default|prefer-direct|prefer-relay|force-relay>"),
        },
        "relay-cluster" => match arg {
            Some(code) => {
                let code = code.trim().to_ascii_lowercase();
                transport.command(ServerCommand::SetRelayCluster((code != "auto").then_some(code.clone())));
                out.info(&crate::cli_text::tr("cli_relay_cluster_set").replace("{code}", &code));
                out.info(&crate::cli_text::tr("cli_redial_hint"));
            }
            None => out.info("usage: relay-cluster <code|auto>  (e.g. fra, sgp)"),
        },
        "group-packets" => match arg.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("on") => {
                transport.command(ServerCommand::SetGroupPackets(true));
                out.info(&crate::cli_text::tr("cli_grouping_packets"));
            }
            Some("off") => {
                transport.command(ServerCommand::SetGroupPackets(false));
                out.info(&crate::cli_text::tr("cli_sending_each_packet"));
            }
            _ => out.info("usage: group-packets <on|off>"),
        },
        "reconnect" => {
            transport.command(ServerCommand::Redial);
            out.info(&crate::cli_text::tr("cli_redialing"));
        }
        "members" => out.members(members),
        "help" | "?" => out.info(SERVE_HELP),
        "dump" => out.info(&dump_now("anonymous host", members.len(), 0)),
        "quit" | "exit" => {
            out.info(&crate::cli_text::tr("cli_shutting_down"));
            return true;
        }
        other => out.info(&crate::cli_text::tr("cli_unknown_command").replace("{other}", other)),
    }
    false
}

pub fn parse_allow_list(spec: &str) -> Result<HashSet<u64>, String> {
    spec.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u64>().map_err(|_| format!("bad steam id {s}")))
        .collect()
}

pub fn parse_backends(spec: &str) -> Result<Vec<Backend>, String> {
    let mut backends = Vec::new();
    for part in spec.split(',') {
        let (proto, rest) = part
            .split_once('/')
            .ok_or_else(|| format!("bad backend {part}, expected proto/host:port"))?;
        let proto = match proto {
            "tcp" => PortProto::Tcp,
            "udp" => PortProto::Udp,
            other => return Err(format!("unknown protocol {other}")),
        };
        let pieces: Vec<&str> = rest.split(':').collect();
        let (host, port, exposed) = match pieces.as_slice() {
            [host, port] => (*host, *port, None),
            [host, port, exposed] => (*host, *port, Some(*exposed)),
            _ => return Err(format!("bad backend {part}, expected proto/host:port[:exposed]")),
        };
        let port: u16 = port.parse().map_err(|_| format!("bad port in {part}"))?;
        let exposed_port = match exposed {
            Some(e) => e.parse().map_err(|_| format!("bad exposed port in {part}"))?,
            None => port,
        };
        backends.push(Backend {
            proto,
            host: host.to_string(),
            port,
            exposed_port,
            label: format!("{host}:{port}"),
        });
    }
    if backends.is_empty() {
        return Err("no backends given".into());
    }
    Ok(backends)
}

fn parse_target(target: &str) -> Result<SteamMode, String> {
    SteamMode::parse(target).map_err(|e| {
        let id = target.split_once(':').map_or(target, |(_, id)| id);
        match e {
            TargetError::BadLobbyId => format!("bad lobby id {id}"),
            TargetError::BadSteamId => format!("bad steam id {id}"),
            TargetError::NotACode => {
                format!("{target} is not a share code, a temporary code, lobby:<id> or peer:<steamid>")
            }
        }
    })
}

fn parse_remap(spec: Option<&str>) -> Result<HashMap<u16, u16>, String> {
    let mut remap = HashMap::new();
    let Some(spec) = spec else { return Ok(remap) };
    for part in spec.split(',') {
        let (from, to) = part
            .split_once(':')
            .ok_or_else(|| format!("bad remap {part}, expected exposed:local"))?;
        let from = from.parse().map_err(|_| format!("bad port in remap {part}"))?;
        let to = to.parse().map_err(|_| format!("bad port in remap {part}"))?;
        remap.insert(from, to);
    }
    Ok(remap)
}

/// `proto/port[-end]`, comma separated.
pub fn parse_auto_approve_ports(spec: &str) -> std::collections::HashSet<(PortProto, u16)> {
    // Cap as the GUI does, so a huge range (e.g. tcp+udp/1-65535) stops expanding at a sane size
    // instead of materialising ~131k tuples.
    const MAX: usize = 4096;
    let mut out = std::collections::HashSet::new();
    for part in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (proto, ports) = part.split_once('/').unwrap_or(("tcp+udp", part));
        let protos: &[PortProto] = match proto.trim().to_ascii_lowercase().as_str() {
            "tcp" => &[PortProto::Tcp],
            "udp" => &[PortProto::Udp],
            _ => &[PortProto::Tcp, PortProto::Udp],
        };
        let (a, b) = match ports.trim().split_once('-') {
            Some((a, b)) => (a.trim().parse::<u16>().ok(), b.trim().parse::<u16>().ok()),
            None => {
                let p = ports.trim().parse::<u16>().ok();
                (p, p)
            }
        };
        if let (Some(a), Some(b)) = (a, b) {
            for port in a.min(b)..=a.max(b) {
                for &proto in protos {
                    out.insert((proto, port));
                }
                if out.len() >= MAX {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod command_tests {
    use super::{addon_share_backend, parse_proto_port, rest_of, tunnel_version_mismatches};
    use porthole_core::protocol::PortProto;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn ice_command_uses_the_selected_route_and_validates_the_saved_servers() {
        use super::{Config, RelayMode, ice_route};
        use porthole_steam::ice::IceMode;
        let mut cfg = Config::default();
        cfg.relay_mode = RelayMode::PreferRelay;
        assert_eq!(ice_route(cfg.clone(), "reload").unwrap().0, RelayMode::PreferRelay);
        assert!(ice_route(cfg.clone(), "turn").is_err());
        cfg.ice.stun_servers = "stun.example:3478".into();
        cfg.ice.turn_servers = "turn:relay.example:3478".into();
        cfg.ice.turn_users = "player".into();
        cfg.ice.turn_passwords = "preserved secret".into();
        for (command, relay, mode) in [
            ("automatic", RelayMode::Default, IceMode::Automatic),
            ("steam-relay", RelayMode::ForceRelay, IceMode::Automatic),
            ("stun", RelayMode::PreferDirect, IceMode::Stun),
            ("turn", RelayMode::PreferDirect, IceMode::Turn),
        ] {
            let (selected, ice) = ice_route(cfg.clone(), command).unwrap();
            assert_eq!((selected, ice.mode), (relay, mode));
            assert_eq!(ice.turn_passwords, cfg.ice.turn_passwords);
        }
        assert!(ice_route(cfg, "turn unexpected").is_err());
    }

    #[test]
    fn addon_shared_backend_is_loopback_with_a_default_label() {
        let b = addon_share_backend("tcp", 28888, None);
        assert_eq!(b.proto, PortProto::Tcp);
        assert_eq!(b.host, "127.0.0.1");
        assert_eq!(b.port, 28888);
        assert_eq!(b.exposed_port, 28888);
        assert_eq!(b.label, "Porthole LAN");
        let b = addon_share_backend("udp", 7777, Some("My Game".into()));
        assert_eq!(b.proto, PortProto::Udp);
        assert_eq!(b.label, "My Game");
        assert_eq!(addon_share_backend("tcp", 1, Some(String::new())).label, "Porthole LAN");
    }

    #[test]
    fn tunnel_mismatches_fire_once_and_spare_a_headless_link() {
        let server = 90293634334720042;
        let versions = vec![(server, "2.1.0".to_string()), (7, "2.1.0-unstable".to_string()), (8, "2.0.0".to_string())];
        let names = HashMap::from([(8, "Old".to_string())]);
        let mut flagged = HashSet::new();
        // As a beta-branch peer of a headless host: the host's release number passes, a same-branch member passes, an older member is named once.
        let found = tunnel_version_mismatches(&versions, &names, &mut flagged, 1, "2.1.0-unstable", false);
        assert_eq!(found, vec![(8, "Old".to_string(), "2.0.0".to_string())]);
        assert!(tunnel_version_mismatches(&versions, &names, &mut flagged, 1, "2.1.0-unstable", false).is_empty());
        // As the headless host itself, every branch of its release is fine.
        let mut flagged = HashSet::new();
        let found = tunnel_version_mismatches(&versions, &names, &mut flagged, server, "2.1.0", true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 8);
    }

    #[test]
    fn parses_proto_port_argument() {
        assert_eq!(parse_proto_port("tcp/25565"), Some((PortProto::Tcp, 25565)));
        assert_eq!(parse_proto_port("UDP/27015"), Some((PortProto::Udp, 27015)));
        assert_eq!(parse_proto_port("tcp/0"), Some((PortProto::Tcp, 0)));
        assert_eq!(parse_proto_port("25565"), None);
        assert_eq!(parse_proto_port("sctp/25565"), None);
        assert_eq!(parse_proto_port("tcp/notaport"), None);
    }

    #[test]
    fn rest_of_takes_everything_after_the_command() {
        assert_eq!(rest_of("chat hello there"), "hello there");
        assert_eq!(rest_of("chat   spaced  out "), "spaced  out");
        assert_eq!(rest_of("chat"), "");
        assert_eq!(rest_of(""), "");
    }
}
