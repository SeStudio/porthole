use std::net::SocketAddr;
use std::sync::atomic::AtomicU64;

use bytes::Bytes;

use crate::protocol::{PortProto, RejectReason};
use crate::transport::PeerId;

/// Why the host refused or ended the session (peer side); a coded enum so each frontend localizes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeniedReason {
    Kicked,
    Banned,
    Full,
    HostClosed,
    /// Catch-all refusal before the tunnel opened (host gone, routing failure).
    Refused,
    /// Could not reach the host at all (timeout or local network error), not a rejection by the host.
    Unreachable,
    InviteOnly,
    FriendsOnly,
    /// The host runs a Porthole too old to talk to ours.
    HostOutdated,
    /// Ours is too old for the host.
    Outdated,
    /// The host got too many wrong passwords and takes none for `secs` (0 = it did not say); a
    /// share code still works.
    TooManyTries { secs: u32 },
    /// Removed by Porthole itself: the lobby needs an addon this player does not run.
    NeedsAddon,
    /// The host takes no players without a Steam account.
    NoAccountless,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindError {
    PortInUse,
    /// Ports below 1024 need elevated privileges on most systems.
    PermissionDenied,
    /// Bind address not assigned to any local interface (Windows 10049 / WSAEADDRNOTAVAIL);
    /// usually a stale Bind-address setting, not the port.
    AddrNotAvailable,
    Other(String),
}

/// Frames kept for a reader that falls behind before the oldest go; a full frame each, about 1.5 MB.
pub const DGRAM_QUEUE: usize = 1024;

/// Frames from the local addon waiting for the core; past this the newest are dropped, as a
/// datagram may be.
pub const FRAME_QUEUE: usize = 512;

/// One LAN frame for addon from another member, from stamped by the host. Frames have a stream
/// of their own, so a burst of them never pushes a roster or a disconnect out of the state events.
#[derive(Debug, Clone)]
pub struct Dgram {
    pub addon: String,
    pub from: PeerId,
    pub data: Bytes,
}

/// How a member came to ask its host to let a friend in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// The member pressed Invite.
    InPerson,
    /// The friend dialed the member, and Porthole vouched by itself.
    Dialed,
    /// The member sees the friend in the Steam lobby, and Porthole vouched by itself.
    InLobby,
}

#[derive(Debug, Clone)]
pub enum StateEvent {
    PeerConnected(PeerId),
    PeerDisconnected(PeerId, String),
    Ready(PeerId),
    PortOffered { proto: PortProto, port: u16, label: String },
    PortWithdrawn { proto: PortProto, port: u16 },
    ApprovalRequired { proto: PortProto, port: u16, label: String },
    PortReady { proto: PortProto, port: u16, local: SocketAddr },
    /// The offer stays open so the peer can retry on a different local port.
    PortBindFailed { proto: PortProto, port: u16, reason: BindError },
    /// 0.0.0.0 was taken, so the port fell back to loopback: works over the tunnel, not via LAN discovery.
    PortBroadcastFallback { proto: PortProto, port: u16 },
    PortAccepted { peer: PeerId, proto: PortProto, port: u16 },
    PortRejected { peer: PeerId, proto: PortProto, port: u16, reason: RejectReason },
    SessionOpened { peer: PeerId, session: u32, proto: PortProto, port: u16 },
    SessionClosed { peer: PeerId, session: u32 },
    BackendUnreachable { peer: PeerId, backend: String },
    Denied { reason: DeniedReason },
    /// The peer we dialed is a member, not the host; `host` is whom to join, `via` the member.
    /// `linked`: the member reaches the host itself right now, so it could carry us.
    Redirect { host: PeerId, via: PeerId, linked: bool },
    /// Peer side. `retry` = the attempt already carried a password (it was wrong).
    PasswordRequired { retry: bool },
    ProtocolViolation { peer: PeerId, detail: &'static str },
    /// Tunnel-carried chat (not Steam lobby chat); from is the sender's SteamID. Both sides.
    Chat { from: PeerId, text: String },
    /// (SteamID, name, cosmetics), host authoritative.
    Roster { members: Vec<(PeerId, String, crate::protocol::Cosmetics)> },
    /// Peer side: each roster member's banner, avatar-frame and name design (SteamID, banner, frame, name).
    CosmeticStyles { members: Vec<(PeerId, u8, u8, u8)> },
    /// Peer side: each roster member's badge design.
    BadgeStyles { members: Vec<(PeerId, u32)> },
    /// protocol::RELAY_* per member.
    RelayRules { members: Vec<(PeerId, u8)> },
    /// Each member's banner tint, from the host, beside BadgeStyles.
    BannerTints { members: Vec<(PeerId, u8)> },
    Avatar { member: PeerId, rgba: Vec<u8> },
    /// Peer side: a coded host-side status (the app localizes the code). See Message::HostNotice.
    HostNotice { code: u16 },
    /// Peer side: the host's Supporter cosmetics over the tunnel (badge works without a shared Steam
    /// lobby). flags = SUP_* bits; since = purchase time (0 = not shown).
    HostCosmetics { flags: u8, since: u64 },
    /// Peer side: seconds without word from the host, which reports about once a second; 0 when heard.
    HostSilent { secs: u32 },
    /// Host side: seconds a peer has been silent; 0 when heard again.
    PeerSilent { peer: PeerId, secs: u32 },
    /// Sent before the roster without the member.
    MemberLeft { member: PeerId, reason: u8 },
    /// Peer side: the tunnelled game's name over the tunnel, so presence works even for a headless
    /// host with no Steam lobby.
    HostGame { name: String },
    /// Peer side: the host's word on the lobby, which outranks what the Steam lobby says.
    LobbyInfo(crate::protocol::LobbyInfo),
    /// Opaque data for the addon named addon from another member. from is the sender's SteamID,
    /// stamped by the host (a peer cannot forge it).
    AddonMsg { addon: String, from: PeerId, data: Bytes },
    /// Host side: member from asks that member be let in (the app applies the "members may invite"
    /// setting).
    InviteRequested { from: PeerId, member: PeerId, how: Asked },
    /// A member revokes an invite; the app checks it was theirs first.
    UninviteRequested { from: PeerId, member: PeerId },
    /// Routing never forwards an envelope to a side that can't decode it.
    LinkCapabilities { peer: PeerId, capabilities: u32 },
    Graph { links: Vec<(PeerId, crate::protocol::Link)> },
    /// Member Porthole versions (SteamID, version), host authoritative; carried over the tunnel so
    /// version checks work with no Steam lobby data.
    Versions { members: Vec<(PeerId, String)> },
    /// Member addon lists (SteamID, "name@version,..."), host authoritative, for members without
    /// lobby data.
    MemberAddons { members: Vec<(PeerId, String)> },
    /// Host side: a peer joined with a Porthole too old to talk to ours and was turned away.
    /// `newer`: it is this host that has the older Porthole.
    PeerOutdated { peer: PeerId, newer: bool },
    /// Host side: after too many wrong passwords none is taken for `secs`, from `peer`, or with
    /// `everyone` from every player who has entered a wrong one. The host's own doing, no user's.
    PasswordsPaused { peer: PeerId, secs: u64, everyone: bool },
}

/// Byte counters relative to the local machine: up = local socket to transport, down = transport
/// to local socket.
#[derive(Debug, Default)]
pub struct Stats {
    pub bytes_up: AtomicU64,
    pub bytes_down: AtomicU64,
}
