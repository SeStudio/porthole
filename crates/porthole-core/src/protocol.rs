use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::transport::Delivery;

pub const VERSION: u8 = 1;
pub const MAX_PAYLOAD: usize = 256 * 1024;
pub const MAX_LABEL: usize = 32;

/// An over-long label (a localized game title) would make PortOffer fail to encode and silently drop the offer.
pub fn clamp_label(label: &str) -> &str {
    clamp_str(label, MAX_LABEL)
}

/// Clamp on a char boundary so a value can never exceed its wire cap or overflow a length prefix.
fn clamp_str(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

const HEADER_LEN: usize = 7;

const T_HELLO: u8 = 0x01;
const T_HELLO_ACK: u8 = 0x02;
const T_BYE: u8 = 0x03;
const T_PORT_OFFER: u8 = 0x10;
const T_PORT_ACCEPT: u8 = 0x11;
const T_PORT_REJECT: u8 = 0x12;
const T_PORT_WITHDRAW: u8 = 0x13;
const T_TCP_OPEN: u8 = 0x20;
const T_TCP_DATA: u8 = 0x21;
const T_TCP_CLOSE: u8 = 0x22;
const T_TCP_EOF: u8 = 0x23;
const T_TCP_WINDOW: u8 = 0x24;
const T_UDP_DATA: u8 = 0x30;
const T_IDENTIFY: u8 = 0x40;
const T_CHAT: u8 = 0x41;
const T_ROSTER: u8 = 0x42;
const T_HOST_NOTICE: u8 = 0x43;
const T_HOST_COSMETICS: u8 = 0x44;
/// The challenge of generation 3 and older, whose answer did not name the host.
const T_OLD_CHALLENGE: u8 = 0x45;
const T_CHALLENGE: u8 = 0x66;
const T_AUTH_RESPONSE: u8 = 0x46;
const T_PEER_COSMETICS: u8 = 0x47;
const T_ADDON_MSG: u8 = 0x48;
const T_ADDON_DGRAM: u8 = 0x49;
const T_ROUTED: u8 = 0x4a;
const T_LINK_DOWN: u8 = 0x4b;
const T_INTRODUCE: u8 = 0x4c;
const T_INVITE: u8 = 0x4d;
const T_UNINVITE: u8 = 0x4e;
const T_LINK_REPORT: u8 = 0x4f;
const T_GRAPH: u8 = 0x50;
const T_VERSION: u8 = 0x51;
const T_VERSIONS: u8 = 0x52;
const T_CAP_SEND: u8 = 0x53;
const T_CAP_TOWARD: u8 = 0x54;
const T_HOST_GAME: u8 = 0x55;
const T_COSMETIC_STYLES: u8 = 0x56;
const T_PEER_STYLES: u8 = 0x57;
const T_RECEIVE_REPORT: u8 = 0x58;
const T_BADGE_STYLES: u8 = 0x59;
const T_PEER_BADGE: u8 = 0x5A;
const T_BANNER_TINTS: u8 = 0x5B;
const T_PEER_BANNER_TINT: u8 = 0x5C;
const T_AVATAR: u8 = 0x5D;
/// Mesh only: this member takes addon datagrams over the direct link.
const T_PEER_LINK: u8 = 0x5E;
/// Mesh only: last message on one lane of a path being left.
const T_PATH_MARK: u8 = 0x61;
const T_MEMBER_LEFT: u8 = 0x62;
const T_REDIRECT: u8 = 0x63;
const T_ADDONS: u8 = 0x64;
const T_PASSWORD_WAIT: u8 = 0x67;
const T_HOST_AWAY: u8 = 0x68;
const T_VOUCH: u8 = 0x69;
const T_LOBBY_INFO: u8 = 0x6A;
const T_MEMBER_ADDONS: u8 = 0x65;
const T_RELAY_RULES: u8 = 0x5F;
const T_PEER_RELAY_RULE: u8 = 0x60;

/// Largest proof a relayed joiner may present (a Steam session ticket is about 1 KiB).
pub const MAX_TICKET: usize = 2048;

/// Slack past MAX_PAYLOAD for a frame wrapped in a Routed envelope (the envelope's own header and
/// fields).
const FRAME_SLACK: usize = 64;

/// Roster and chat over the tunnel instead of Steam lobby callbacks, so both survive an ownership
/// migration and work for non-friend direct peers.
pub const CAP_TUNNEL_LOBBY: u32 = 1;

/// An unknown message type is a hard decode error, so new types are gated on a capability.
pub const CAP_HOST_NOTICE: u32 = 2;

/// Host cosmetics over the tunnel, so the badge is right for a peer that isn't a Steam lobby member.
pub const CAP_HOST_COSMETICS: u32 = 4;

/// Side understands Message::AddonMsg, the bounded opaque channel addons use across the lobby with
/// the host as hub.
pub const CAP_ADDON_MSG: u32 = 8;

/// Wire caps for AddonMsg, bounded so a hostile peer cannot push large allocations through the hub.
pub const MAX_ADDON_ID: usize = 32;
pub const MAX_ADDON_MSG: usize = 4096;

/// Side understands Message::AddonDgram, the unreliable high-rate sibling of AddonMsg (one Ethernet
/// frame per message).
pub const CAP_ADDON_DGRAM: u32 = 16;

/// A full Ethernet frame (1514) plus a small helper header; GNS sends it in two packets.
pub const MAX_ADDON_DGRAM: usize = 1600;

/// Without it the member stays on the plain star: nothing is routed to or through it.
pub const CAP_MESH: u32 = 32;
/// Side reports its transport links (LinkReport) and takes the host's merged Graph: what the UI
/// route map is drawn from.
pub const CAP_GRAPH: u32 = 64;
/// Side reports its Porthole version (Message::Version) and takes the host's list (Message::Versions):
/// how versions are known with no Steam lobby data (a headless host most of all).
pub const CAP_VERSIONS: u32 = 128;
/// Side understands Message::CapSend and paces its own send toward a peer that asks, so a peer can
/// bound its download (the far side's upload, which has no local GNS knob).
pub const CAP_BANDWIDTH: u32 = 256;
/// Side understands Message::HostGame: the host names the tunnelled game over the tunnel so
/// presence works with no Steam lobby (a headless host).
pub const CAP_HOST_GAME: u32 = 512;
/// Side understands Message::CosmeticStyles and Message::PeerStyles: which banner and avatar frame
/// a Supporter picked, beside the on/off bits the Roster carries.
pub const CAP_COSMETIC_STYLES: u32 = 1024;
/// Side sends Message::ReceiveReport, its own receive rate and send rate, once a second: the
/// sender's loss figure when the one GNS relays back lags, and the receiver's the other way.
pub const CAP_RECEIVE_REPORT: u32 = 2048;
/// A badge message may append separate icon and colour choices after the legacy text IDs.
pub const CAP_BADGE_PARTS: u32 = 1 << 22;
/// Side understands BadgeStyles and PeerBadge.
pub const CAP_BADGE_STYLES: u32 = 4096;
/// Side understands Message::BannerTints and Message::PeerBannerTint: the colour a member tints
/// their banner with.
pub const CAP_BANNER_TINTS: u32 = 8192;
/// Side understands Message::Avatar, for members without Steam to look avatars up.
pub const CAP_AVATARS: u32 = 16384;
/// Side understands Message::RelayRules and Message::PeerRelayRule, for members without lobby data.
pub const CAP_RELAY_RULES: u32 = 32768;
/// Side understands Message::MemberLeft.
pub const CAP_MEMBER_LEFT: u32 = 65536;
/// Side reports its addons (Message::Addons) and takes the host's list (Message::MemberAddons), for
/// members without lobby data.
pub const CAP_ADDON_LIST: u32 = 131072;
/// Side sends Message::TcpWindow for the tunnelled TCP data it receives and keeps at most
/// session::TCP_WINDOW of its own unacknowledged in flight per connection.
pub const CAP_FLOW_CONTROL: u32 = 262144;
/// Side understands Message::HostAway where an older one gets a Redirect.
pub const CAP_HOST_AWAY: u32 = 524288;
/// Host understands Message::Vouch.
pub const CAP_VOUCH: u32 = 1048576;
/// Player understands Message::LobbyInfo.
pub const CAP_LOBBY_INFO: u32 = 2097152;

pub const VIS_PUBLIC: u8 = 0;
pub const VIS_FRIENDS: u8 = 1;
pub const VIS_PRIVATE: u8 = 2;

/// What a player has to know about the lobby it is in, said by the host itself. The Steam
/// lobby's own data says the same and cannot be read by everyone at every moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LobbyInfo {
    /// A VIS_* value.
    pub visibility: u8,
    pub members_may_invite: bool,
    /// The host's Steam lobby now, 0 for none.
    pub lobby: u64,
    /// The addons the lobby runs, in the form the lobby data carries.
    pub addons: String,
}

/// The compatibility generation rides in the top byte of the capabilities, which every version
/// ignores: this build's major version in its high half and minor in its low. Only the same
/// major.minor talk to each other; patch releases of it are compatible, and a branch name is not
/// part of it. The older side is told to update at the handshake. Releases before 3.1 sent 0 to 3
/// here, so they read as older than anything.
pub const COMPAT_GEN: u32 = (version_part(env!("CARGO_PKG_VERSION_MAJOR")) << 4) | version_part(env!("CARGO_PKG_VERSION_MINOR"));
const GEN_SHIFT: u32 = 24;

const fn version_part(digits: &str) -> u32 {
    let bytes = digits.as_bytes();
    let (mut n, mut i) = (0u32, 0);
    while i < bytes.len() {
        n = n * 10 + (bytes[i] - b'0') as u32;
        i += 1;
    }
    assert!(n < 16, "a major or minor version past 15 needs a wider generation field");
    n
}

/// Their generation against ours: Less is an older Porthole, Greater a newer one.
pub fn compare_gen(capabilities: u32) -> std::cmp::Ordering {
    compat_gen(capabilities).cmp(&COMPAT_GEN)
}

pub fn with_compat_gen(capabilities: u32) -> u32 {
    capabilities | (COMPAT_GEN << GEN_SHIFT)
}

/// 3.0.0 predates the generation byte but is the first to mesh; 2.x does neither.
pub fn compat_gen(capabilities: u32) -> u32 {
    match capabilities >> GEN_SHIFT {
        0 if capabilities & CAP_MESH != 0 => 3,
        0 => 2,
        generation => generation,
    }
}

pub const LEFT_NORMAL: u8 = 0;
pub const LEFT_LOST: u8 = 1;
pub const LEFT_KICKED: u8 = 2;
pub const LEFT_BANNED: u8 = 3;
pub const RELAY_OFF: u8 = 0;
pub const RELAY_FRIENDS: u8 = 1;
pub const RELAY_ANYONE: u8 = 2;
/// Steam's medium avatar size.
pub const MAX_AVATAR_BYTES: usize = 64 * 64 * 4;

pub const MAX_LINKS: usize = 512;

/// A transport link as its owner sees it. pop/remote_pop are Steam POP (relay cluster) ids on the
/// owner's side and nearest the peer (0 = none); ms is the owner's round trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub peer: u64,
    pub relayed: bool,
    pub pop: u32,
    pub remote_pop: u32,
    pub ms: u16,
}

/// Hop budget for a routed message; 3 covers "member -> friend -> host" with one to spare,
/// anything longer is a routing loop.
pub const MAX_HOPS: u8 = 3;

/// Decided from the header alone, so a relay never decodes what it only forwards.
pub fn is_routed(frame: &[u8]) -> bool {
    frame.len() >= 3 && frame[0] == VERSION && frame[2] == T_ROUTED
}

pub fn is_link_down(frame: &[u8]) -> bool {
    frame.len() >= 3 && frame[0] == VERSION && frame[2] == T_LINK_DOWN
}

pub fn is_introduce(frame: &[u8]) -> bool {
    frame.len() >= 3 && frame[0] == VERSION && frame[2] == T_INTRODUCE
}

pub fn is_cap_toward(frame: &[u8]) -> bool {
    frame.len() >= 3 && frame[0] == VERSION && frame[2] == T_CAP_TOWARD
}

pub fn is_hello(frame: &[u8]) -> bool {
    frame.len() >= 3 && frame[0] == VERSION && frame[2] == T_HELLO
}

pub fn is_peer_link(frame: &[u8]) -> bool {
    frame.len() >= 3 && frame[0] == VERSION && frame[2] == T_PEER_LINK
}

pub fn path_mark(lanes: u8) -> Bytes {
    let mut b = BytesMut::with_capacity(HEADER_LEN + 1);
    b.put_u8(VERSION);
    b.put_u8(0);
    b.put_u8(T_PATH_MARK);
    b.put_u32(0);
    b.put_u8(lanes);
    b.freeze()
}

pub fn path_mark_lanes(frame: &[u8]) -> Option<u8> {
    (frame.len() == HEADER_LEN + 1 && frame[0] == VERSION && frame[2] == T_PATH_MARK).then(|| frame[HEADER_LEN])
}

pub fn peer_link_hello() -> Bytes {
    let mut b = BytesMut::with_capacity(HEADER_LEN);
    b.put_u8(VERSION);
    b.put_u8(0);
    b.put_u8(T_PEER_LINK);
    b.put_u32(0);
    b.freeze()
}

pub fn peer_link_ack() -> Bytes {
    // Older peers recognize the hello header and ignore the extra byte.
    let mut b = BytesMut::from(peer_link_hello().as_ref());
    b.put_u8(1);
    b.freeze()
}

pub fn is_peer_link_ack(frame: &[u8]) -> bool {
    is_peer_link(frame) && frame.get(HEADER_LEN..) == Some(&[1])
}

pub fn addon_dgram_to(encoded: &[u8]) -> Option<u64> {
    if *encoded.first()? != VERSION || *encoded.get(2)? != T_ADDON_DGRAM {
        return None;
    }
    let at = HEADER_LEN + 1 + *encoded.get(HEADER_LEN)? as usize + 8;
    Some(u64::from_be_bytes(encoded.get(at..at + 8)?.try_into().ok()?))
}

/// Over a direct link the sender is the link's peer, never what the frame claims.
pub fn addon_dgram_from(encoded: &[u8], from: u64) -> Option<Bytes> {
    addon_dgram_to(encoded)?;
    let at = HEADER_LEN + 1 + encoded[HEADER_LEN] as usize;
    let mut out = encoded.to_vec();
    out[at..at + 8].copy_from_slice(&from.to_be_bytes());
    Some(Bytes::from(out))
}

/// Addon id charset (ASCII alnum, - and _) so it can never carry markup or a path when shown or
/// used as a key.
pub fn valid_addon_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ADDON_ID
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Set on a LAN flow's id so a transport can tell it from a tunnelled session (those count up
/// from 1): a flow has only loss to pace itself by and gets a deeper queue.
pub const FRAME_STREAM: u32 = 1 << 31;

/// The TCP segment a LAN frame carries (the addresses that name its flow, and the segment up to
/// the IP length, past any padding); None for anything else (UDP, ARP, a fragment).
fn tcp_segment(frame: &[u8]) -> Option<(&[u8], &[u8])> {
    const ETH: usize = 14;
    let ip = frame.get(ETH..)?;
    let first = *ip.first()?;
    match frame[12..14] {
        [0x08, 0x00] => {
            let header = ((first & 0x0F) as usize) * 4;
            let total = u16::from_be_bytes([*ip.get(2)?, *ip.get(3)?]) as usize;
            let fragment = u16::from_be_bytes([*ip.get(6)?, *ip.get(7)?]) & 0x1FFF != 0;
            if first >> 4 != 4 || header < 20 || *ip.get(9)? != 6 || fragment {
                return None;
            }
            let end = if total == 0 { ip.len() } else { total.min(ip.len()) };
            Some((ip.get(12..20)?, ip.get(header..end)?))
        }
        [0x86, 0xDD] => {
            if first >> 4 != 6 || *ip.get(6)? != 6 {
                return None;
            }
            let payload = u16::from_be_bytes([*ip.get(4)?, *ip.get(5)?]) as usize;
            let end = if payload == 0 { ip.len() } else { (40 + payload).min(ip.len()) };
            Some((ip.get(8..40)?, ip.get(40..end)?))
        }
        _ => None,
    }
}

/// A LAN frame's flow, when it carries a TCP segment: those ride a reliable lane per flow, so a
/// lost segment is resent by the tunnel within a round trip instead of by TCP's timer. Anything
/// else (UDP, ARP, a fragment) stays a datagram.
pub fn frame_stream(frame: &[u8]) -> Option<u32> {
    let (addrs, tcp) = tcp_segment(frame)?;
    let mut hash: u32 = 0x811C_9DC5;
    for b in addrs.iter().chain(tcp.get(..4)?) {
        hash = (hash ^ *b as u32).wrapping_mul(0x0100_0193);
    }
    Some(hash | FRAME_STREAM)
}

/// The LAN frame inside an encoded AddonDgram message; None for any other message.
pub fn addon_dgram_frame(encoded: &[u8]) -> Option<&[u8]> {
    if *encoded.get(2)? != T_ADDON_DGRAM {
        return None;
    }
    let id = *encoded.get(HEADER_LEN)? as usize;
    let len_at = HEADER_LEN + 1 + id + 16;
    let len = u16::from_be_bytes([*encoded.get(len_at)?, *encoded.get(len_at + 1)?]) as usize;
    encoded.get(len_at + 2..len_at + 2 + len)
}

/// The sequence number and length of the data a LAN frame's TCP segment carries; None for a
/// segment with none (an ACK on its own).
pub fn frame_tcp_data(frame: &[u8]) -> Option<(u32, u32)> {
    let (_, tcp) = tcp_segment(frame)?;
    let offset = ((*tcp.get(12)? >> 4) as usize) * 4;
    let len = tcp.len().checked_sub(offset.max(20))?;
    (len > 0).then(|| (u32::from_be_bytes([tcp[4], tcp[5], tcp[6], tcp[7]]), len as u32))
}

/// HostNotice code: the host could not reach the backend it forwards for this peer (server down or
/// firewalled), so the fault is on the host's side.
pub const HOST_NOTICE_BACKEND_UNREACHABLE: u16 = 1;

/// Wire caps, so a hostile peer can't force a large allocation. Names are display-only.
pub const MAX_NAME: usize = 48;
pub const MAX_VERSION: usize = 32;
pub const MAX_CHAT_BYTES: usize = 512;
pub const MAX_ROSTER: usize = 256;
pub const MAX_ADDON_LIST: usize = 1024;

/// A member's Supporter cosmetics: the SUP_* on/off bits and purchase time the Roster carries, plus
/// the banner and avatar-frame designs (0 = the first) that ride CosmeticStyles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cosmetics {
    pub flags: u8,
    pub since: u64,
    pub banner: u8,
    pub frame: u8,
    pub name: u8,
    /// Low byte: text ID. Next bytes: icon and colour IDs plus one (zero follows the text).
    pub badge: u32,
    /// The colour the member tints their banner with, an index into the app's list; 0 = as drawn.
    pub tint: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PortProto {
    Tcp,
    Udp,
}

impl PortProto {
    fn to_u8(self) -> u8 {
        match self {
            PortProto::Tcp => 1,
            PortProto::Udp => 2,
        }
    }

    fn from_u8(v: u8) -> Result<Self, DecodeError> {
        match v {
            1 => Ok(PortProto::Tcp),
            2 => Ok(PortProto::Udp),
            _ => Err(DecodeError::Field("proto")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    Declined,
    PortInUse,
    Invalid,
    Other(u8),
}

impl RejectReason {
    fn to_u8(self) -> u8 {
        match self {
            RejectReason::Declined => 1,
            RejectReason::PortInUse => 2,
            RejectReason::Invalid => 3,
            RejectReason::Other(v) => v,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => RejectReason::Declined,
            2 => RejectReason::PortInUse,
            3 => RejectReason::Invalid,
            other => RejectReason::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    Normal,
    ConnectFailed,
    Error,
    Other(u8),
}

impl CloseReason {
    fn to_u8(self) -> u8 {
        match self {
            CloseReason::Normal => 0,
            CloseReason::ConnectFailed => 1,
            CloseReason::Error => 2,
            CloseReason::Other(v) => v,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            0 => CloseReason::Normal,
            1 => CloseReason::ConnectFailed,
            2 => CloseReason::Error,
            other => CloseReason::Other(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByeReason {
    Normal,
    BadPassword,
    Kicked,
    Banned,
    Full,
    /// The peer's Porthole is too old for this host.
    Outdated,
    /// The host's Porthole is too old for this peer.
    HostOutdated,
    /// Too many wrong passwords: the host looks at none for a while.
    TooManyTries,
    /// Removed by Porthole itself: the lobby needs an addon this player does not run.
    NeedsAddon,
    Other(u8),
}

impl ByeReason {
    fn to_u8(self) -> u8 {
        match self {
            ByeReason::Normal => 0,
            ByeReason::BadPassword => 1,
            ByeReason::Kicked => 2,
            ByeReason::Banned => 3,
            ByeReason::Full => 4,
            ByeReason::Outdated => 5,
            ByeReason::HostOutdated => 6,
            ByeReason::TooManyTries => 7,
            ByeReason::NeedsAddon => 8,
            ByeReason::Other(v) => v,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            0 => ByeReason::Normal,
            1 => ByeReason::BadPassword,
            2 => ByeReason::Kicked,
            3 => ByeReason::Banned,
            4 => ByeReason::Full,
            5 => ByeReason::Outdated,
            6 => ByeReason::HostOutdated,
            7 => ByeReason::TooManyTries,
            8 => ByeReason::NeedsAddon,
            other => ByeReason::Other(other),
        }
    }
}

/// A password as every part of Porthole uses it: without spaces or other characters that do not
/// show. One typed into a masked field cannot be seen, and then no player's answer ever matches.
pub fn password_text(typed: &str) -> String {
    // Zero-width and direction marks are neither whitespace nor control to Unicode, and show as little.
    let unseen = |c: char| matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}');
    typed.chars().filter(|c| !c.is_whitespace() && !c.is_control() && !unseen(*c)).collect()
}

/// The answer to a host's challenge: HMAC-SHA256 keyed with the password over the host's nonce and
/// the host's own id, cut to 64 bits. The nonce makes each answer single-use; the id makes it
/// useless to anyone else, so a fake host cannot pass a real host's challenge on and walk in with
/// the player's answer.
pub fn auth_proof(password: &str, nonce: u64, host: u64) -> u64 {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, password_text(password).as_bytes());
    let mut said = [0u8; 16];
    said[..8].copy_from_slice(&nonce.to_be_bytes());
    said[8..].copy_from_slice(&host.to_be_bytes());
    let tag = ring::hmac::sign(&key, &said);
    u64::from_be_bytes(tag.as_ref()[..8].try_into().expect("a SHA-256 tag is 32 bytes"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Peer -> host, first message. No password here: a protected host replies with a Challenge.
    Hello { capabilities: u32 },
    HelloAck { capabilities: u32 },
    Bye { reason: ByeReason },
    PortOffer { proto: PortProto, port: u16, label: String },
    PortAccept { proto: PortProto, port: u16 },
    PortReject { proto: PortProto, port: u16, reason: RejectReason },
    PortWithdraw { proto: PortProto, port: u16 },
    TcpOpen { session: u32, port: u16 },
    TcpData { session: u32, data: Bytes },
    TcpClose { session: u32, reason: CloseReason },
    /// Half-close: no more data this direction, but the other direction still flows.
    TcpEof { session: u32 },
    /// How much of this connection's TcpData the receiver has handed to its local socket so far.
    TcpWindow { session: u32, consumed: u64 },
    UdpData { session: u32, port: u16, data: Bytes },
    /// Peer -> host: the peer's own display name for the tunnel roster. Display-only and
    /// self-reported; the connection's SteamID is the authority.
    Identify { name: String },
    /// Tunnel chat. Peer -> host leaves from = 0 (the host stamps the sender); host -> peers carries
    /// the sender's SteamID.
    Chat { from: u64, text: String },
    /// Host -> peers: (SteamID, name, SUP_* flags, purchase time or 0). Re-broadcast on any membership
    /// or cosmetics change.
    Roster { members: Vec<(u64, String, u8, u64)> },
    /// Host -> peer: a coded status to surface (codes not text, so the peer localizes it). See
    /// HOST_NOTICE_BACKEND_UNREACHABLE.
    HostNotice { code: u16 },
    /// Host -> peers: the host's Supporter cosmetic mask + purchase date over the tunnel, so the
    /// host badge is correct regardless of Steam lobby membership. since 0 = not shown.
    HostCosmetics { flags: u8, since: u64 },
    /// Peer -> host: the peer's own Supporter cosmetics, so the host can carry them to everyone in
    /// the Roster (a direct-joined peer is not a Steam-lobby member).
    PeerCosmetics { flags: u8, since: u64 },
    /// Host -> peer: a fresh nonce for the password challenge. The peer must reply with AuthResponse
    /// before the handshake completes; no static-token bypass, so a captured reply cannot be replayed.
    Challenge { nonce: u64 },
    /// Only ever read: an older host's challenge, which tells a player that host needs updating.
    OldChallenge,
    AuthResponse { response: u64 },
    /// Routed through the host. Peer -> host leaves from = 0 (the host stamps it, so a peer can't speak
    /// as another); to = 0 = all other members. Rate-capped per peer on the host.
    AddonMsg { addon: String, from: u64, to: u64, data: Bytes },
    /// Unreliable, unordered sibling of AddonMsg for an addon's data plane (a virtual LAN frame per
    /// message). Same addressing/stamping; bounded by a per-member byte budget on the host.
    AddonDgram { addon: String, from: u64, to: u64, data: Bytes },
    /// For a member the sender has no direct link to. `from` is checked at the destination against the
    /// neighbour that introduced it. A Routed inside a Routed is a violation.
    Routed { from: u64, to: u64, hops: u8, delivery: Delivery, inner: Bytes },
    /// Mesh-to-mesh (never seen by a core): the sender lost its direct link to member, so anyone
    /// reaching member through the sender has too.
    LinkDown { member: u64 },
    /// Mesh-to-mesh, inside a Routed: proof of identity to the host (a session ticket the relay can't
    /// forge). Both salts plus the lobby secret key later envelopes; with no secret, `epk` (X25519)
    /// derives the key so the relay can't read or forge the traffic.
    Introduce { ticket: Bytes, salt: [u8; 16], epk: [u8; 32] },
    /// Peer -> host: this member asks that member (a Steam friend) be let in. The host decides by
    /// its "members may invite" setting; a member cannot admit anyone itself.
    Invite { member: u64 },
    /// Member -> host, sent by Porthole itself: this Steam friend of the member is on the way to
    /// the host. It dialed the member, or with `in_lobby` the member sees it in the Steam lobby,
    /// which a host that lost Steam cannot see for itself.
    Vouch { member: u64, in_lobby: bool },
    /// Member -> host: take back an invite; the host honours it only for someone this member invited.
    Uninvite { member: u64 },
    LinkReport { links: Vec<Link> },
    /// Host -> everyone: every reported link tagged with who reported it - enough to draw any
    /// member-to-member path.
    Graph { links: Vec<(u64, Link)> },
    /// Peer -> host: the Porthole version this peer runs. Self-reported; the host only compares it
    /// for equality.
    Version { version: String },
    /// Host -> peers: every member's version as (SteamID, version); members with no known version
    /// are left out.
    Versions { members: Vec<(u64, String)> },
    /// Either side: "pace your send toward me at most kbps" (0 = no cap). The far side's upload has
    /// no local receive-rate knob, so this is how a node bounds its download.
    CapSend { kbps: u32 },
    /// Host -> peer, just before a Bye for too many wrong passwords: how long none is taken.
    PasswordWait { secs: u32 },
    /// Mesh-to-mesh: a relayed member's download cap, carried to whoever links to it directly.
    CapToward { member: u64, kbps: u32 },
    /// Host -> peer: the tunnelled game's name, so a player shows "Playing X" even with no Steam
    /// lobby (a headless host). Self-reported and sanitized like any name.
    HostGame { name: String },
    /// Host -> peers that understand it: each roster member's banner, avatar-frame and name design,
    /// the Roster's companion (the Roster entry keeps its shape so an older peer still decodes it).
    CosmeticStyles { members: Vec<(u64, u8, u8, u8)> },
    /// Peer -> host: the peer's own banner, avatar-frame and name design.
    PeerStyles { banner: u8, frame: u8, name: u8 },
    /// Both ways: what this side receives from the other, in packets and bytes per second, and its
    /// own loss figure for the link (0..=255 = the fraction received; 0 = not known).
    ReceiveReport { in_pps: u32, in_bps: u32, quality: u8, out_pps: u32 },
    /// Host to peers: each roster member's badge design, beside CosmeticStyles.
    BadgeStyles { members: Vec<(u64, u32)> },
    /// Peer to host: its own badge design.
    PeerBadge { badge: u32 },
    /// Host to peers: each roster member's RELAY_* rule.
    RelayRules { members: Vec<(u64, u8)> },
    /// Peer to host: its own RELAY_* rule.
    PeerRelayRule { rule: u8 },
    /// Host to peers: sent just before the roster without the member.
    MemberLeft { member: u64, reason: u8 },
    /// From a member to a player who dialed it as if it were the host.
    Redirect { host: u64 },
    /// Host to players, at the handshake and whenever it changes.
    LobbyInfo(LobbyInfo),
    /// A Redirect from a member that has no link to its host right now: it names whom to dial
    /// and is no way in itself.
    HostAway { host: u64 },
    /// Peer to host: the addons this peer runs, "name@version" joined by commas.
    Addons { list: String },
    /// Host to peers: every member's addon list; members that sent none are left out.
    MemberAddons { members: Vec<(u64, String)> },
    /// Host to peers: each roster member's banner tint, beside BadgeStyles.
    BannerTints { members: Vec<(u64, u8)> },
    /// Peer to host: its own banner tint.
    PeerBannerTint { tint: u8 },
    /// Host to peers: one member's avatar, square RGBA.
    Avatar { member: u64, rgba: Bytes },
}

/// ReceiveReport's quality byte: 0 = unknown, else 1..=255 for the fraction received.
pub fn quality_byte(fraction: f32) -> u8 {
    if fraction < 0.0 { 0 } else { (fraction.clamp(0.0, 1.0) * 254.0).round() as u8 + 1 }
}

pub fn quality_fraction(byte: u8) -> f32 {
    if byte == 0 { -1.0 } else { (byte - 1) as f32 / 254.0 }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EncodeError {
    #[error("label longer than {MAX_LABEL} bytes")]
    LabelTooLong,
    #[error("payload larger than {MAX_PAYLOAD} bytes")]
    PayloadTooLarge,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("message truncated")]
    Truncated,
    #[error("unsupported version {0}")]
    Version(u8),
    #[error("unknown message type {0:#04x}")]
    Type(u8),
    #[error("payload larger than {MAX_PAYLOAD} bytes")]
    Oversize,
    #[error("invalid field: {0}")]
    Field(&'static str),
}

impl Message {
    /// The variant's name, for a log line that must not carry a message's payload.
    pub fn kind(&self) -> &'static str {
        match self {
            Message::Hello { .. } => "Hello",
            Message::HelloAck { .. } => "HelloAck",
            Message::Bye { .. } => "Bye",
            Message::PortOffer { .. } => "PortOffer",
            Message::PortAccept { .. } => "PortAccept",
            Message::PortReject { .. } => "PortReject",
            Message::PortWithdraw { .. } => "PortWithdraw",
            Message::TcpOpen { .. } => "TcpOpen",
            Message::TcpData { .. } => "TcpData",
            Message::TcpClose { .. } => "TcpClose",
            Message::TcpEof { .. } => "TcpEof",
            Message::TcpWindow { .. } => "TcpWindow",
            Message::UdpData { .. } => "UdpData",
            Message::Identify { .. } => "Identify",
            Message::Chat { .. } => "Chat",
            Message::Roster { .. } => "Roster",
            Message::HostNotice { .. } => "HostNotice",
            Message::HostCosmetics { .. } => "HostCosmetics",
            Message::PeerCosmetics { .. } => "PeerCosmetics",
            Message::Challenge { .. } => "Challenge",
            Message::OldChallenge => "OldChallenge",
            Message::AuthResponse { .. } => "AuthResponse",
            Message::AddonMsg { .. } => "AddonMsg",
            Message::AddonDgram { .. } => "AddonDgram",
            Message::Routed { .. } => "Routed",
            Message::LinkDown { .. } => "LinkDown",
            Message::Introduce { .. } => "Introduce",
            Message::Invite { .. } => "Invite",
            Message::Vouch { .. } => "Vouch",
            Message::Uninvite { .. } => "Uninvite",
            Message::LinkReport { .. } => "LinkReport",
            Message::Graph { .. } => "Graph",
            Message::Version { .. } => "Version",
            Message::Versions { .. } => "Versions",
            Message::CapSend { .. } => "CapSend",
            Message::PasswordWait { .. } => "PasswordWait",
            Message::CapToward { .. } => "CapToward",
            Message::HostGame { .. } => "HostGame",
            Message::CosmeticStyles { .. } => "CosmeticStyles",
            Message::PeerStyles { .. } => "PeerStyles",
            Message::ReceiveReport { .. } => "ReceiveReport",
            Message::BadgeStyles { .. } => "BadgeStyles",
            Message::PeerBadge { .. } => "PeerBadge",
            Message::RelayRules { .. } => "RelayRules",
            Message::PeerRelayRule { .. } => "PeerRelayRule",
            Message::MemberLeft { .. } => "MemberLeft",
            Message::Redirect { .. } => "Redirect",
            Message::LobbyInfo { .. } => "LobbyInfo",
            Message::HostAway { .. } => "HostAway",
            Message::Addons { .. } => "Addons",
            Message::MemberAddons { .. } => "MemberAddons",
            Message::BannerTints { .. } => "BannerTints",
            Message::PeerBannerTint { .. } => "PeerBannerTint",
            Message::Avatar { .. } => "Avatar",
        }
    }

    fn type_byte(&self) -> u8 {
        match self {
            Message::Hello { .. } => T_HELLO,
            Message::HelloAck { .. } => T_HELLO_ACK,
            Message::Bye { .. } => T_BYE,
            Message::PortOffer { .. } => T_PORT_OFFER,
            Message::PortAccept { .. } => T_PORT_ACCEPT,
            Message::PortReject { .. } => T_PORT_REJECT,
            Message::PortWithdraw { .. } => T_PORT_WITHDRAW,
            Message::TcpOpen { .. } => T_TCP_OPEN,
            Message::TcpData { .. } => T_TCP_DATA,
            Message::TcpClose { .. } => T_TCP_CLOSE,
            Message::TcpEof { .. } => T_TCP_EOF,
            Message::TcpWindow { .. } => T_TCP_WINDOW,
            Message::UdpData { .. } => T_UDP_DATA,
            Message::Identify { .. } => T_IDENTIFY,
            Message::Chat { .. } => T_CHAT,
            Message::Roster { .. } => T_ROSTER,
            Message::HostNotice { .. } => T_HOST_NOTICE,
            Message::HostCosmetics { .. } => T_HOST_COSMETICS,
            Message::PeerCosmetics { .. } => T_PEER_COSMETICS,
            Message::Challenge { .. } => T_CHALLENGE,
            Message::OldChallenge => T_OLD_CHALLENGE,
            Message::AuthResponse { .. } => T_AUTH_RESPONSE,
            Message::AddonMsg { .. } => T_ADDON_MSG,
            Message::AddonDgram { .. } => T_ADDON_DGRAM,
            Message::Routed { .. } => T_ROUTED,
            Message::LinkDown { .. } => T_LINK_DOWN,
            Message::Introduce { .. } => T_INTRODUCE,
            Message::Invite { .. } => T_INVITE,
            Message::Uninvite { .. } => T_UNINVITE,
            Message::Vouch { .. } => T_VOUCH,
            Message::LinkReport { .. } => T_LINK_REPORT,
            Message::Graph { .. } => T_GRAPH,
            Message::Version { .. } => T_VERSION,
            Message::Versions { .. } => T_VERSIONS,
            Message::CapSend { .. } => T_CAP_SEND,
            Message::PasswordWait { .. } => T_PASSWORD_WAIT,
            Message::CapToward { .. } => T_CAP_TOWARD,
            Message::HostGame { .. } => T_HOST_GAME,
            Message::CosmeticStyles { .. } => T_COSMETIC_STYLES,
            Message::PeerStyles { .. } => T_PEER_STYLES,
            Message::ReceiveReport { .. } => T_RECEIVE_REPORT,
            Message::BadgeStyles { .. } => T_BADGE_STYLES,
            Message::PeerBadge { .. } => T_PEER_BADGE,
            Message::RelayRules { .. } => T_RELAY_RULES,
            Message::PeerRelayRule { .. } => T_PEER_RELAY_RULE,
            Message::MemberLeft { .. } => T_MEMBER_LEFT,
            Message::Redirect { .. } => T_REDIRECT,
            Message::HostAway { .. } => T_HOST_AWAY,
            Message::LobbyInfo(_) => T_LOBBY_INFO,
            Message::Addons { .. } => T_ADDONS,
            Message::MemberAddons { .. } => T_MEMBER_ADDONS,
            Message::BannerTints { .. } => T_BANNER_TINTS,
            Message::PeerBannerTint { .. } => T_PEER_BANNER_TINT,
            Message::Avatar { .. } => T_AVATAR,
        }
    }

    fn session(&self) -> u32 {
        match self {
            Message::TcpOpen { session, .. }
            | Message::TcpData { session, .. }
            | Message::TcpClose { session, .. }
            | Message::TcpEof { session }
            | Message::TcpWindow { session, .. }
            | Message::UdpData { session, .. } => *session,
            _ => 0,
        }
    }

    pub fn encode(&self) -> Result<Bytes, EncodeError> {
        let payload = match self {
            Message::TcpData { data, .. } | Message::UdpData { data, .. } => data.len(),
            Message::PortOffer { label, .. } => label.len(),
            Message::AddonMsg { data, .. } | Message::AddonDgram { data, .. } => data.len() + MAX_ADDON_ID,
            Message::Routed { inner, .. } => inner.len() + 24,
            _ => 0,
        };
        let mut b = BytesMut::with_capacity(HEADER_LEN + 16 + payload);
        b.put_u8(VERSION);
        b.put_u8(0);
        b.put_u8(self.type_byte());
        b.put_u32(self.session());
        match self {
            Message::Hello { capabilities } => {
                b.put_u32(*capabilities);
            }
            Message::HelloAck { capabilities } => {
                b.put_u32(*capabilities);
            }
            Message::Bye { reason } => {
                b.put_u8(reason.to_u8());
            }
            Message::PortOffer { proto, port, label } => {
                if label.len() > MAX_LABEL {
                    return Err(EncodeError::LabelTooLong);
                }
                b.put_u8(proto.to_u8());
                b.put_u16(*port);
                b.put_u8(label.len() as u8);
                b.put_slice(label.as_bytes());
            }
            Message::PortAccept { proto, port } => {
                b.put_u8(proto.to_u8());
                b.put_u16(*port);
            }
            Message::PortReject { proto, port, reason } => {
                b.put_u8(proto.to_u8());
                b.put_u16(*port);
                b.put_u8(reason.to_u8());
            }
            Message::PortWithdraw { proto, port } => {
                b.put_u8(proto.to_u8());
                b.put_u16(*port);
            }
            Message::TcpOpen { port, .. } => {
                b.put_u16(*port);
            }
            Message::TcpData { data, .. } => {
                if data.len() > MAX_PAYLOAD {
                    return Err(EncodeError::PayloadTooLarge);
                }
                b.put_slice(data);
            }
            Message::TcpClose { reason, .. } => {
                b.put_u8(reason.to_u8());
            }
            Message::TcpEof { .. } => {}
            Message::TcpWindow { consumed, .. } => {
                b.put_u64(*consumed);
            }
            Message::UdpData { port, data, .. } => {
                if data.len() > MAX_PAYLOAD {
                    return Err(EncodeError::PayloadTooLarge);
                }
                b.put_u16(*port);
                b.put_slice(data);
            }
            Message::Identify { name } => {
                let name = clamp_str(name, MAX_NAME);
                b.put_u8(name.len() as u8);
                b.put_slice(name.as_bytes());
            }
            Message::Chat { from, text } => {
                let text = clamp_str(text, MAX_CHAT_BYTES);
                b.put_u64(*from);
                b.put_u16(text.len() as u16);
                b.put_slice(text.as_bytes());
            }
            Message::Roster { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, name, flags, since) in members.iter().take(n) {
                    let name = clamp_str(name, MAX_NAME);
                    b.put_u64(*id);
                    b.put_u8(name.len() as u8);
                    b.put_slice(name.as_bytes());
                    b.put_u8(*flags);
                    b.put_u64(*since);
                }
            }
            Message::HostNotice { code } => {
                b.put_u16(*code);
            }
            Message::AddonMsg { addon, from, to, data } => {
                put_addon_payload(&mut b, addon, *from, *to, data, MAX_ADDON_MSG)?;
            }
            Message::AddonDgram { addon, from, to, data } => {
                put_addon_payload(&mut b, addon, *from, *to, data, MAX_ADDON_DGRAM)?;
            }
            Message::Routed { from, to, hops, delivery, inner } => {
                if inner.len() > MAX_PAYLOAD + FRAME_SLACK - 24 {
                    return Err(EncodeError::PayloadTooLarge);
                }
                b.put_u64(*from);
                b.put_u64(*to);
                b.put_u8(*hops);
                b.put_u8(match delivery {
                    Delivery::Reliable => 0,
                    Delivery::Unreliable => 1,
                });
                b.put_u32(inner.len() as u32);
                b.put_slice(inner);
            }
            Message::LinkDown { member } => {
                b.put_u64(*member);
            }
            Message::Introduce { ticket, salt, epk } => {
                if ticket.len() > MAX_TICKET {
                    return Err(EncodeError::PayloadTooLarge);
                }
                b.put_u16(ticket.len() as u16);
                b.put_slice(ticket);
                b.put_slice(salt);
                b.put_slice(epk);
            }
            Message::LinkReport { links } => {
                let n = links.len().min(MAX_LINKS);
                b.put_u16(n as u16);
                for l in links.iter().take(n) {
                    put_link(&mut b, l);
                }
            }
            Message::Graph { links } => {
                let n = links.len().min(MAX_LINKS);
                b.put_u16(n as u16);
                for (from, l) in links.iter().take(n) {
                    b.put_u64(*from);
                    put_link(&mut b, l);
                }
            }
            Message::Version { version } => {
                let version = clamp_str(version, MAX_VERSION);
                b.put_u8(version.len() as u8);
                b.put_slice(version.as_bytes());
            }
            Message::Versions { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, version) in members.iter().take(n) {
                    let version = clamp_str(version, MAX_VERSION);
                    b.put_u64(*id);
                    b.put_u8(version.len() as u8);
                    b.put_slice(version.as_bytes());
                }
            }
            Message::Vouch { member, in_lobby } => {
                b.put_u64(*member);
                b.put_u8(u8::from(*in_lobby));
            }
            Message::Invite { member } | Message::Uninvite { member } => {
                b.put_u64(*member);
            }
            Message::HostCosmetics { flags, since } => {
                b.put_u8(*flags);
                b.put_u64(*since);
            }
            Message::PeerCosmetics { flags, since } => {
                b.put_u8(*flags);
                b.put_u64(*since);
            }
            Message::Challenge { nonce } => {
                b.put_u64(*nonce);
            }
            Message::OldChallenge => b.put_u64(0),
            Message::AuthResponse { response } => {
                b.put_u64(*response);
            }
            Message::CapSend { kbps } => {
                b.put_u32(*kbps);
            }
            Message::PasswordWait { secs } => {
                b.put_u32(*secs);
            }
            Message::CapToward { member, kbps } => {
                b.put_u64(*member);
                b.put_u32(*kbps);
            }
            Message::HostGame { name } => {
                let name = clamp_str(name, MAX_NAME);
                b.put_u8(name.len() as u8);
                b.put_slice(name.as_bytes());
            }
            Message::CosmeticStyles { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, banner, frame, name) in members.iter().take(n) {
                    b.put_u64(*id);
                    b.put_u8(*banner);
                    b.put_u8(*frame);
                    b.put_u8(*name);
                }
            }
            Message::PeerStyles { banner, frame, name } => {
                b.put_u8(*banner);
                b.put_u8(*frame);
                b.put_u8(*name);
            }
            Message::BadgeStyles { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, badge) in members.iter().take(n) {
                    b.put_u64(*id);
                    b.put_u8(*badge as u8);
                }
                if members.iter().take(n).any(|(_, badge)| *badge > 255) {
                    for (_, badge) in members.iter().take(n) { b.put_u16((badge >> 8) as u16); }
                }
            }
            Message::PeerBadge { badge } => {
                b.put_u8(*badge as u8);
                if *badge > 255 { b.put_u16((badge >> 8) as u16); }
            }
            Message::RelayRules { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, rule) in members.iter().take(n) {
                    b.put_u64(*id);
                    b.put_u8(*rule);
                }
            }
            Message::PeerRelayRule { rule } => b.put_u8(*rule),
            Message::MemberLeft { member, reason } => {
                b.put_u64(*member);
                b.put_u8(*reason);
            }
            Message::Redirect { host } | Message::HostAway { host } => b.put_u64(*host),
            Message::LobbyInfo(info) => {
                b.put_u8(info.visibility);
                b.put_u8(u8::from(info.members_may_invite));
                b.put_u64(info.lobby);
                let addons = clamp_str(&info.addons, MAX_ADDON_LIST);
                b.put_u16(addons.len() as u16);
                b.put_slice(addons.as_bytes());
            }
            Message::Addons { list } => {
                let list = clamp_str(list, MAX_ADDON_LIST);
                b.put_u16(list.len() as u16);
                b.put_slice(list.as_bytes());
            }
            Message::MemberAddons { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, list) in members.iter().take(n) {
                    let list = clamp_str(list, MAX_ADDON_LIST);
                    b.put_u64(*id);
                    b.put_u16(list.len() as u16);
                    b.put_slice(list.as_bytes());
                }
            }
            Message::BannerTints { members } => {
                let n = members.len().min(MAX_ROSTER);
                b.put_u16(n as u16);
                for (id, tint) in members.iter().take(n) {
                    b.put_u64(*id);
                    b.put_u8(*tint);
                }
            }
            Message::PeerBannerTint { tint } => b.put_u8(*tint),
            Message::Avatar { member, rgba } => {
                b.put_u64(*member);
                let n = rgba.len().min(MAX_AVATAR_BYTES);
                b.put_u16(n as u16);
                b.put_slice(&rgba[..n]);
            }
            Message::ReceiveReport { in_pps, in_bps, quality, out_pps } => {
                b.put_u32(*in_pps);
                b.put_u32(*in_bps);
                b.put_u8(*quality);
                b.put_u32(*out_pps);
            }
        }
        Ok(b.freeze())
    }

    pub fn decode(mut buf: Bytes) -> Result<Message, DecodeError> {
        if buf.len() < HEADER_LEN {
            return Err(DecodeError::Truncated);
        }
        let version = buf.get_u8();
        if version != VERSION {
            return Err(DecodeError::Version(version));
        }
        let flags = buf.get_u8();
        if flags != 0 {
            return Err(DecodeError::Field("flags"));
        }
        let msg_type = buf.get_u8();
        let session = buf.get_u32();
        if buf.len() > MAX_PAYLOAD + FRAME_SLACK {
            return Err(DecodeError::Oversize);
        }

        let msg = match msg_type {
            T_HELLO => Message::Hello { capabilities: get_u32(&mut buf)? },
            T_HELLO_ACK => Message::HelloAck { capabilities: get_u32(&mut buf)? },
            T_BYE => Message::Bye { reason: ByeReason::from_u8(get_u8(&mut buf)?) },
            T_PORT_OFFER => {
                let proto = PortProto::from_u8(get_u8(&mut buf)?)?;
                let port = get_u16(&mut buf)?;
                let label_len = get_u8(&mut buf)? as usize;
                if label_len > MAX_LABEL {
                    return Err(DecodeError::Field("label length"));
                }
                if buf.len() < label_len {
                    return Err(DecodeError::Truncated);
                }
                let label = String::from_utf8(buf.split_to(label_len).to_vec())
                    .map_err(|_| DecodeError::Field("label utf8"))?;
                Message::PortOffer { proto, port, label }
            }
            T_PORT_ACCEPT => {
                let proto = PortProto::from_u8(get_u8(&mut buf)?)?;
                let port = get_u16(&mut buf)?;
                Message::PortAccept { proto, port }
            }
            T_PORT_REJECT => {
                let proto = PortProto::from_u8(get_u8(&mut buf)?)?;
                let port = get_u16(&mut buf)?;
                let reason = RejectReason::from_u8(get_u8(&mut buf)?);
                Message::PortReject { proto, port, reason }
            }
            T_PORT_WITHDRAW => {
                let proto = PortProto::from_u8(get_u8(&mut buf)?)?;
                let port = get_u16(&mut buf)?;
                Message::PortWithdraw { proto, port }
            }
            T_TCP_OPEN => {
                let port = get_u16(&mut buf)?;
                Message::TcpOpen { session, port }
            }
            T_TCP_DATA => {
                if buf.len() > MAX_PAYLOAD {
                    return Err(DecodeError::Oversize);
                }
                let data = buf.split_to(buf.len());
                Message::TcpData { session, data }
            }
            T_TCP_CLOSE => {
                let reason = CloseReason::from_u8(get_u8(&mut buf)?);
                Message::TcpClose { session, reason }
            }
            T_TCP_EOF => Message::TcpEof { session },
            T_TCP_WINDOW => Message::TcpWindow { session, consumed: get_u64(&mut buf)? },
            T_UDP_DATA => {
                let port = get_u16(&mut buf)?;
                if buf.len() > MAX_PAYLOAD {
                    return Err(DecodeError::Oversize);
                }
                let data = buf.split_to(buf.len());
                Message::UdpData { session, port, data }
            }
            T_IDENTIFY => Message::Identify { name: get_string_u8(&mut buf, MAX_NAME)? },
            T_CHAT => {
                let from = get_u64(&mut buf)?;
                let text = get_string_u16(&mut buf, MAX_CHAT_BYTES)?;
                Message::Chat { from, text }
            }
            T_ROSTER => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("roster count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    let id = get_u64(&mut buf)?;
                    let name = get_string_u8(&mut buf, MAX_NAME)?;
                    let flags = get_u8(&mut buf)?;
                    let since = get_u64(&mut buf)?;
                    members.push((id, name, flags, since));
                }
                Message::Roster { members }
            }
            T_HOST_NOTICE => Message::HostNotice { code: get_u16(&mut buf)? },
            T_ADDON_MSG => {
                let (addon, from, to, data) = get_addon_payload(&mut buf, MAX_ADDON_MSG)?;
                Message::AddonMsg { addon, from, to, data }
            }
            T_ADDON_DGRAM => {
                let (addon, from, to, data) = get_addon_payload(&mut buf, MAX_ADDON_DGRAM)?;
                Message::AddonDgram { addon, from, to, data }
            }
            T_ROUTED => {
                let from = get_u64(&mut buf)?;
                let to = get_u64(&mut buf)?;
                let hops = get_u8(&mut buf)?;
                let delivery = match get_u8(&mut buf)? {
                    0 => Delivery::Reliable,
                    1 => Delivery::Unreliable,
                    _ => return Err(DecodeError::Field("delivery")),
                };
                let len = get_u32(&mut buf)? as usize;
                if len > MAX_PAYLOAD + FRAME_SLACK - 24 {
                    return Err(DecodeError::Field("routed length"));
                }
                if buf.len() < len {
                    return Err(DecodeError::Truncated);
                }
                let inner = buf.split_to(len);
                // Body starts with a sealing byte (0 = plain); a plain body that is itself an
                // envelope is the only illegitimate nesting.
                if inner.first() == Some(&0) && is_routed(&inner[1..]) {
                    return Err(DecodeError::Field("nested routed"));
                }
                Message::Routed { from, to, hops, delivery, inner }
            }
            T_LINK_DOWN => Message::LinkDown { member: get_u64(&mut buf)? },
            T_INTRODUCE => {
                let len = get_u16(&mut buf)? as usize;
                if len > MAX_TICKET {
                    return Err(DecodeError::Field("ticket length"));
                }
                if buf.len() < len + 16 + 32 {
                    return Err(DecodeError::Truncated);
                }
                let ticket = buf.split_to(len);
                let mut salt = [0u8; 16];
                salt.copy_from_slice(&buf.split_to(16));
                let mut epk = [0u8; 32];
                epk.copy_from_slice(&buf.split_to(32));
                Message::Introduce { ticket, salt, epk }
            }
            T_INVITE => Message::Invite { member: get_u64(&mut buf)? },
            T_UNINVITE => Message::Uninvite { member: get_u64(&mut buf)? },
            T_VOUCH => Message::Vouch { member: get_u64(&mut buf)?, in_lobby: get_u8(&mut buf)? != 0 },
            T_LINK_REPORT => {
                let n = get_u16(&mut buf)? as usize;
                if n > MAX_LINKS {
                    return Err(DecodeError::Field("links"));
                }
                let mut links = Vec::with_capacity(n);
                for _ in 0..n {
                    links.push(get_link(&mut buf)?);
                }
                Message::LinkReport { links }
            }
            T_GRAPH => {
                let n = get_u16(&mut buf)? as usize;
                if n > MAX_LINKS {
                    return Err(DecodeError::Field("links"));
                }
                let mut links = Vec::with_capacity(n);
                for _ in 0..n {
                    let from = get_u64(&mut buf)?;
                    links.push((from, get_link(&mut buf)?));
                }
                Message::Graph { links }
            }
            T_VERSION => Message::Version { version: get_string_u8(&mut buf, MAX_VERSION)? },
            T_VERSIONS => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("versions count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    let id = get_u64(&mut buf)?;
                    members.push((id, get_string_u8(&mut buf, MAX_VERSION)?));
                }
                Message::Versions { members }
            }
            T_HOST_COSMETICS => {
                let flags = get_u8(&mut buf)?;
                let since = get_u64(&mut buf)?;
                Message::HostCosmetics { flags, since }
            }
            T_PEER_COSMETICS => {
                let flags = get_u8(&mut buf)?;
                let since = get_u64(&mut buf)?;
                Message::PeerCosmetics { flags, since }
            }
            T_CHALLENGE => Message::Challenge { nonce: get_u64(&mut buf)? },
            T_OLD_CHALLENGE => {
                get_u64(&mut buf)?;
                Message::OldChallenge
            }
            T_AUTH_RESPONSE => Message::AuthResponse { response: get_u64(&mut buf)? },
            T_CAP_SEND => Message::CapSend { kbps: get_u32(&mut buf)? },
            T_PASSWORD_WAIT => Message::PasswordWait { secs: get_u32(&mut buf)? },
            T_CAP_TOWARD => Message::CapToward { member: get_u64(&mut buf)?, kbps: get_u32(&mut buf)? },
            T_HOST_GAME => Message::HostGame { name: get_string_u8(&mut buf, MAX_NAME)? },
            T_COSMETIC_STYLES => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("styles count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    members.push((get_u64(&mut buf)?, get_u8(&mut buf)?, get_u8(&mut buf)?, get_u8(&mut buf)?));
                }
                Message::CosmeticStyles { members }
            }
            T_PEER_STYLES => {
                Message::PeerStyles { banner: get_u8(&mut buf)?, frame: get_u8(&mut buf)?, name: get_u8(&mut buf)? }
            }
            T_BADGE_STYLES => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("badges count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    members.push((get_u64(&mut buf)?, u32::from(get_u8(&mut buf)?)));
                }
                if !buf.is_empty() {
                    for (_, badge) in &mut members { *badge |= u32::from(get_u16(&mut buf)?) << 8; }
                }
                Message::BadgeStyles { members }
            }
            T_PEER_BADGE => {
                let mut badge = u32::from(get_u8(&mut buf)?);
                if !buf.is_empty() { badge |= u32::from(get_u16(&mut buf)?) << 8; }
                Message::PeerBadge { badge }
            },
            T_RELAY_RULES => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("relay rules count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    members.push((get_u64(&mut buf)?, get_u8(&mut buf)?));
                }
                Message::RelayRules { members }
            }
            T_PEER_RELAY_RULE => Message::PeerRelayRule { rule: get_u8(&mut buf)? },
            T_MEMBER_LEFT => Message::MemberLeft { member: get_u64(&mut buf)?, reason: get_u8(&mut buf)? },
            T_REDIRECT => Message::Redirect { host: get_u64(&mut buf)? },
            T_HOST_AWAY => Message::HostAway { host: get_u64(&mut buf)? },
            T_LOBBY_INFO => Message::LobbyInfo(LobbyInfo {
                visibility: get_u8(&mut buf)?,
                members_may_invite: get_u8(&mut buf)? != 0,
                lobby: get_u64(&mut buf)?,
                addons: get_string_u16(&mut buf, MAX_ADDON_LIST)?,
            }),
            T_ADDONS => Message::Addons { list: get_string_u16(&mut buf, MAX_ADDON_LIST)? },
            T_MEMBER_ADDONS => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("addon lists count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    let id = get_u64(&mut buf)?;
                    members.push((id, get_string_u16(&mut buf, MAX_ADDON_LIST)?));
                }
                Message::MemberAddons { members }
            }
            T_BANNER_TINTS => {
                let count = get_u16(&mut buf)? as usize;
                if count > MAX_ROSTER {
                    return Err(DecodeError::Field("tints count"));
                }
                let mut members = Vec::with_capacity(count);
                for _ in 0..count {
                    members.push((get_u64(&mut buf)?, get_u8(&mut buf)?));
                }
                Message::BannerTints { members }
            }
            T_PEER_BANNER_TINT => Message::PeerBannerTint { tint: get_u8(&mut buf)? },
            T_AVATAR => {
                let member = get_u64(&mut buf)?;
                let n = get_u16(&mut buf)? as usize;
                if n > MAX_AVATAR_BYTES || n > buf.len() {
                    return Err(DecodeError::Field("avatar size"));
                }
                Message::Avatar { member, rgba: buf.split_to(n) }
            }
            T_RECEIVE_REPORT => {
                Message::ReceiveReport { in_pps: get_u32(&mut buf)?, in_bps: get_u32(&mut buf)?, quality: get_u8(&mut buf)?, out_pps: get_u32(&mut buf)? }
            }
            other => return Err(DecodeError::Type(other)),
        };

        if !buf.is_empty() {
            return Err(DecodeError::Field("trailing bytes"));
        }
        Ok(msg)
    }
}

fn put_addon_payload(
    b: &mut BytesMut,
    addon: &str,
    from: u64,
    to: u64,
    data: &Bytes,
    max: usize,
) -> Result<(), EncodeError> {
    if data.len() > max {
        return Err(EncodeError::PayloadTooLarge);
    }
    let addon = clamp_str(addon, MAX_ADDON_ID);
    b.put_u8(addon.len() as u8);
    b.put_slice(addon.as_bytes());
    b.put_u64(from);
    b.put_u64(to);
    b.put_u16(data.len() as u16);
    b.put_slice(data);
    Ok(())
}

fn get_addon_payload(buf: &mut Bytes, max: usize) -> Result<(String, u64, u64, Bytes), DecodeError> {
    let addon = get_string_u8(buf, MAX_ADDON_ID)?;
    let from = get_u64(buf)?;
    let to = get_u64(buf)?;
    let len = get_u16(buf)? as usize;
    if len > max {
        return Err(DecodeError::Field("addon data"));
    }
    if buf.len() < len {
        return Err(DecodeError::Truncated);
    }
    Ok((addon, from, to, buf.split_to(len)))
}

fn put_link(b: &mut BytesMut, l: &Link) {
    b.put_u64(l.peer);
    b.put_u8(u8::from(l.relayed));
    b.put_u32(l.pop);
    b.put_u32(l.remote_pop);
    b.put_u16(l.ms);
}

fn get_link(buf: &mut Bytes) -> Result<Link, DecodeError> {
    Ok(Link {
        peer: get_u64(buf)?,
        relayed: get_u8(buf)? & 1 != 0,
        pop: get_u32(buf)?,
        remote_pop: get_u32(buf)?,
        ms: get_u16(buf)?,
    })
}

fn get_u8(buf: &mut Bytes) -> Result<u8, DecodeError> {
    if buf.is_empty() {
        return Err(DecodeError::Truncated);
    }
    Ok(buf.get_u8())
}

fn get_u16(buf: &mut Bytes) -> Result<u16, DecodeError> {
    if buf.len() < 2 {
        return Err(DecodeError::Truncated);
    }
    Ok(buf.get_u16())
}

fn get_u32(buf: &mut Bytes) -> Result<u32, DecodeError> {
    if buf.len() < 4 {
        return Err(DecodeError::Truncated);
    }
    Ok(buf.get_u32())
}

fn get_u64(buf: &mut Bytes) -> Result<u64, DecodeError> {
    if buf.len() < 8 {
        return Err(DecodeError::Truncated);
    }
    Ok(buf.get_u64())
}

/// Checks the length before slicing, so a hostile length can't over-read or allocate.
fn get_string_u8(buf: &mut Bytes, max: usize) -> Result<String, DecodeError> {
    let len = get_u8(buf)? as usize;
    take_string(buf, len, max)
}

fn get_string_u16(buf: &mut Bytes, max: usize) -> Result<String, DecodeError> {
    let len = get_u16(buf)? as usize;
    take_string(buf, len, max)
}

fn take_string(buf: &mut Bytes, len: usize, max: usize) -> Result<String, DecodeError> {
    if len > max {
        return Err(DecodeError::Field("string too long"));
    }
    if buf.len() < len {
        return Err(DecodeError::Truncated);
    }
    String::from_utf8(buf.split_to(len).to_vec()).map_err(|_| DecodeError::Field("string utf8"))
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_direct_datagram_is_addressed_and_restamped_in_place() {
        let data = Bytes::from_static(b"frame");
        let encoded = Message::AddonDgram { addon: "virtual-lan".into(), from: 0, to: 42, data: data.clone() }.encode().unwrap();
        assert_eq!(addon_dgram_to(&encoded), Some(42));
        let stamped = addon_dgram_from(&encoded, 7).unwrap();
        assert!(matches!(Message::decode(stamped).unwrap(), Message::AddonDgram { from: 7, to: 42, data: d, .. } if d == data));
        assert_eq!(addon_dgram_to(&Message::Hello { capabilities: 0 }.encode().unwrap()), None);
        assert!(is_peer_link(&peer_link_hello()) && !is_routed(&peer_link_hello()));
    }

    #[test]
    fn only_tcp_frames_have_a_stream() {
        fn frame(ethertype: [u8; 2], packet: &[u8]) -> Vec<u8> {
            let mut f = vec![0xFF; 6];
            f.extend_from_slice(&[0x02, 1, 2, 3, 4, 5]);
            f.extend_from_slice(&ethertype);
            f.extend_from_slice(packet);
            f
        }
        fn ipv4(proto: u8, src_port: u16, dst_port: u16, fragment: u16) -> Vec<u8> {
            let mut p = vec![0x45, 0, 0, 40, 0, 0];
            p.extend_from_slice(&fragment.to_be_bytes());
            p.extend_from_slice(&[64, proto, 0, 0, 10, 99, 0, 7, 10, 99, 0, 20]);
            p.extend_from_slice(&src_port.to_be_bytes());
            p.extend_from_slice(&dst_port.to_be_bytes());
            p.extend_from_slice(&[0; 16]);
            p
        }
        let tcp = frame([0x08, 0x00], &ipv4(6, 40000, 27015, 0));
        let same = super::frame_stream(&tcp).expect("tcp has a stream");
        assert_eq!(super::frame_stream(&tcp), Some(same));
        assert_ne!(same & super::FRAME_STREAM, 0);
        assert_ne!(super::frame_stream(&frame([0x08, 0x00], &ipv4(6, 40001, 27015, 0))), Some(same));
        assert_eq!(super::frame_stream(&frame([0x08, 0x00], &ipv4(17, 40000, 27015, 0))), None, "udp");
        assert_eq!(super::frame_stream(&frame([0x08, 0x00], &ipv4(6, 40000, 27015, 0x2001))), None, "fragment");
        assert_eq!(super::frame_stream(&frame([0x08, 0x06], &[0, 1, 8, 0, 6, 4, 0, 1])), None, "arp");
        assert_eq!(super::frame_stream(&tcp[..30]), None, "short");
        let mut v6 = vec![0x60, 0, 0, 0, 0, 20, 6, 64];
        v6.extend_from_slice(&[0xFE; 32]);
        v6.extend_from_slice(&[0x9C, 0x40, 0x69, 0x87, 0, 0, 0, 0]);
        assert!(super::frame_stream(&frame([0x86, 0xDD], &v6)).is_some(), "tcp over ipv6");
        assert_eq!(super::frame_tcp_data(&tcp), None, "no data in the bare header");
        let mut data = ipv4(6, 40000, 27015, 0);
        data[3] = 45;
        data[24..28].copy_from_slice(&1_000_000u32.to_be_bytes());
        data[32] = 0x50;
        data.extend_from_slice(b"hello");
        let mut padded = frame([0x08, 0x00], &data);
        padded.extend_from_slice(&[0; 6]);
        assert_eq!(super::frame_tcp_data(&padded), Some((1_000_000, 5)), "five bytes, padding not counted");
        let encoded = super::Message::AddonDgram { addon: "lan".into(), from: 0, to: 9, data: bytes::Bytes::from(padded.clone()) }.encode().unwrap();
        assert_eq!(super::addon_dgram_frame(&encoded), Some(&padded[..]));
        assert_eq!(super::addon_dgram_frame(&encoded[..20]), None, "cut short");
    }

    use super::*;

    #[test]
    fn the_compatibility_generation_reads_every_version() {
        assert_eq!(compat_gen(CAP_TUNNEL_LOBBY | CAP_HOST_NOTICE | CAP_HOST_COSMETICS), 2, "2.0.0 and 2.1.0");
        assert_eq!(compat_gen(CAP_TUNNEL_LOBBY | CAP_MESH | CAP_MEMBER_LEFT), 3, "the 3.0.0 beta, before the byte");
        assert_eq!(compat_gen(with_compat_gen(CAP_TUNNEL_LOBBY)), COMPAT_GEN);
        assert_eq!(compat_gen(CAP_MESH | (7 << 24)), 7, "a later generation wins over the caps");
        assert_eq!(with_compat_gen(CAP_ADDON_LIST) & 0x00FF_FFFF, CAP_ADDON_LIST, "caps untouched");
    }

    #[test]
    fn auth_response_is_nonce_salted_and_password_sensitive() {
        let auth_response = |password: &str, nonce: u64| auth_proof(password, nonce, 77);
        assert_ne!(auth_proof("hunter2", 1, 77), auth_proof("hunter2", 1, 78), "an answer for one host is none for another");
        assert_eq!(auth_proof("hunter2  ", 1, 77), auth_proof("hunter2", 1, 77), "spaces nobody can see are no part of a password");
        assert_eq!(password_text(" my pass\t\n"), "mypass");
        assert_eq!(password_text("a\u{200B}b\u{FEFF}"), "ab");
        assert_eq!(auth_response("hunter2", 12345), auth_response("hunter2", 12345));
        // Different nonce -> different reply, so a captured value cannot be replayed.
        assert_ne!(auth_response("hunter2", 1), auth_response("hunter2", 2));
        assert_ne!(auth_response("hunter2", 7), auth_response("hunter3", 7));
        assert_ne!(auth_response("", 7), auth_response("hunter2", 7));
    }

    fn roundtrip(msg: Message) {
        let encoded = msg.encode().unwrap();
        assert_eq!(Message::decode(encoded).unwrap(), msg);
    }

    #[test]
    fn roundtrip_all_variants() {
        roundtrip(Message::Hello { capabilities: 0 });
        roundtrip(Message::Hello { capabilities: 7 });
        roundtrip(Message::HelloAck { capabilities: u32::MAX });
        roundtrip(Message::Bye { reason: ByeReason::BadPassword });
        roundtrip(Message::Bye { reason: ByeReason::Kicked });
        roundtrip(Message::Bye { reason: ByeReason::Banned });
        roundtrip(Message::Bye { reason: ByeReason::Full });
        roundtrip(Message::Bye { reason: ByeReason::Other(42) });
        roundtrip(Message::PortOffer {
            proto: PortProto::Tcp,
            port: 25565,
            label: "minecraft".into(),
        });
        roundtrip(Message::PortOffer {
            proto: PortProto::Udp,
            port: 1,
            label: String::new(),
        });
        roundtrip(Message::PortAccept { proto: PortProto::Udp, port: 27016 });
        roundtrip(Message::PortReject {
            proto: PortProto::Tcp,
            port: 80,
            reason: RejectReason::PortInUse,
        });
        roundtrip(Message::PortReject {
            proto: PortProto::Tcp,
            port: 80,
            reason: RejectReason::Other(200),
        });
        roundtrip(Message::PortWithdraw { proto: PortProto::Tcp, port: 25565 });
        roundtrip(Message::PortWithdraw { proto: PortProto::Udp, port: 27016 });
        roundtrip(Message::Identify { name: "Player One".into() });
        roundtrip(Message::Identify { name: String::new() });
        roundtrip(Message::Chat { from: 0, text: "gg".into() });
        roundtrip(Message::Chat { from: u64::MAX, text: String::new() });
        roundtrip(Message::Chat { from: 76561198000000000, text: "hello world \u{1f600}".into() });
        roundtrip(Message::HostNotice { code: 0 });
        roundtrip(Message::HostNotice { code: HOST_NOTICE_BACKEND_UNREACHABLE });
        roundtrip(Message::HostCosmetics { flags: 0, since: 0 });
        roundtrip(Message::HostCosmetics { flags: 7, since: 1_700_000_000 });
        roundtrip(Message::PeerCosmetics { flags: 0, since: 0 });
        roundtrip(Message::PeerCosmetics { flags: 5, since: 1_700_000_000 });
        roundtrip(Message::CosmeticStyles { members: Vec::new() });
        roundtrip(Message::CosmeticStyles { members: vec![(76561198000000000, 2, 3, 1), (1, 0, 0, 0)] });
        roundtrip(Message::PeerStyles { banner: 1, frame: 3, name: 2 });
        roundtrip(Message::BadgeStyles { members: vec![(7, 2), (9, 0)] });
        roundtrip(Message::PeerBadge { badge: 3 });
        roundtrip(Message::PeerBadge { badge: 0x030207 });
        roundtrip(Message::BadgeStyles { members: vec![(7, 0x080107), (9, 0)] });
        roundtrip(Message::RelayRules { members: vec![(7, RELAY_ANYONE), (9, RELAY_OFF)] });
        roundtrip(Message::PeerRelayRule { rule: RELAY_FRIENDS });
        roundtrip(Message::MemberLeft { member: 76561198000000001, reason: LEFT_LOST });
        roundtrip(Message::Redirect { host: 76561198000000001 });
        roundtrip(Message::HostAway { host: 76561198000000001 });
        roundtrip(Message::LobbyInfo(LobbyInfo { visibility: VIS_FRIENDS, members_may_invite: true, lobby: 109775240000000001, addons: "virtual-lan@1.2:required:linux+windows:e".into() }));
        roundtrip(Message::Bye { reason: ByeReason::Outdated });
        roundtrip(Message::Addons { list: "virtual-lan@1.4.0,other@2".into() });
        roundtrip(Message::MemberAddons { members: vec![(76561198000000001, "virtual-lan@1.4.0".into()), (9, String::new())] });
        assert!(is_hello(&Message::Hello { capabilities: 1 }.encode().unwrap()));
        assert!(!is_hello(&Message::Redirect { host: 1 }.encode().unwrap()));
        roundtrip(Message::BannerTints { members: vec![(7, 4), (9, 0)] });
        roundtrip(Message::PeerBannerTint { tint: 11 });
        roundtrip(Message::Avatar { member: 7, rgba: Bytes::from(vec![9u8; 32 * 32 * 4]) });
        roundtrip(Message::ReceiveReport { in_pps: 1234, in_bps: 987_654, quality: 240, out_pps: 1300 });
        roundtrip(Message::Challenge { nonce: 0 });
        roundtrip(Message::Challenge { nonce: u64::MAX });
        roundtrip(Message::AuthResponse { response: 0 });
        roundtrip(Message::AuthResponse { response: 42 });
        roundtrip(Message::AddonMsg { addon: "lan".into(), from: 0, to: 0, data: Bytes::new() });
        roundtrip(Message::AddonMsg {
            addon: "virtual-lan".into(),
            from: 76561198000000000,
            to: 76561198000000001,
            data: Bytes::from(vec![0xAB; MAX_ADDON_MSG]),
        });
        assert_eq!(
            Message::AddonMsg { addon: "x".into(), from: 0, to: 0, data: Bytes::from(vec![0; MAX_ADDON_MSG + 1]) }
                .encode(),
            Err(EncodeError::PayloadTooLarge)
        );
        roundtrip(Message::AddonDgram {
            addon: "virtual-lan".into(),
            from: 1,
            to: 0,
            data: Bytes::from(vec![0x55; MAX_ADDON_DGRAM]),
        });
        let plain = |m: Bytes| {
            let mut v = vec![0u8];
            v.extend_from_slice(&m);
            Bytes::from(v)
        };
        let biggest = Message::TcpData { session: 9, data: Bytes::from(vec![0xAB; MAX_PAYLOAD]) }.encode().unwrap();
        assert!(is_routed(&Message::Routed { from: 1, to: 2, hops: 3, delivery: Delivery::Reliable, inner: plain(biggest.clone()) }.encode().unwrap()));
        assert!(!is_routed(&biggest));
        roundtrip(Message::Routed { from: 1, to: 2, hops: 3, delivery: Delivery::Reliable, inner: plain(biggest) });
        roundtrip(Message::Routed { from: u64::MAX, to: 0, hops: 0, delivery: Delivery::Unreliable, inner: Bytes::new() });
        let once = Message::Routed { from: 1, to: 2, hops: 3, delivery: Delivery::Reliable, inner: plain(Bytes::from_static(b"x")) }.encode().unwrap();
        let twice = Message::Routed { from: 1, to: 2, hops: 3, delivery: Delivery::Reliable, inner: plain(once) }.encode().unwrap();
        assert!(matches!(Message::decode(twice), Err(DecodeError::Field("nested routed"))));
        roundtrip(Message::LinkDown { member: 200 });
        assert!(is_link_down(&Message::LinkDown { member: 1 }.encode().unwrap()));
        roundtrip(Message::Introduce { ticket: Bytes::from(vec![7; MAX_TICKET]), salt: [9; 16], epk: [5; 32] });
        roundtrip(Message::Introduce { ticket: Bytes::new(), salt: [0; 16], epk: [0; 32] });
        roundtrip(Message::Invite { member: 76561198000000009 });
        roundtrip(Message::Uninvite { member: 76561198000000009 });
        roundtrip(Message::Vouch { member: 76561198000000009, in_lobby: true });
        let link = Link { peer: 76561198000000002, relayed: true, pop: 0x73746f00, remote_pop: 0x68616d00, ms: 27 };
        roundtrip(Message::LinkReport { links: vec![link, Link { peer: 3, relayed: false, pop: 0, remote_pop: 0, ms: 4 }] });
        roundtrip(Message::Graph { links: vec![(76561198000000001, link), (76561198000000002, Link { peer: 1, relayed: false, pop: 0, remote_pop: 0, ms: 9 })] });
        roundtrip(Message::Graph { links: Vec::new() });
        roundtrip(Message::Version { version: "2.2.0-beta".into() });
        roundtrip(Message::Versions { members: vec![(76561198000000001, "2.2.0".into()), (90293634334720042, String::new())] });
        roundtrip(Message::Versions { members: Vec::new() });
        roundtrip(Message::PasswordWait { secs: 90 });
        roundtrip(Message::Bye { reason: ByeReason::NeedsAddon });
        roundtrip(Message::CapSend { kbps: 0 });
        roundtrip(Message::CapSend { kbps: 8000 });
        roundtrip(Message::CapSend { kbps: u32::MAX });
        roundtrip(Message::CapToward { member: 0, kbps: 0 });
        roundtrip(Message::CapToward { member: 76561198000000001, kbps: 8000 });
        roundtrip(Message::HostGame { name: "Minecraft".into() });
        roundtrip(Message::HostGame { name: String::new() });
        assert!(is_introduce(&Message::Introduce { ticket: Bytes::from_static(b"t"), salt: [1; 16], epk: [2; 32] }.encode().unwrap()));
        assert_eq!(
            Message::Introduce { ticket: Bytes::from(vec![0; MAX_TICKET + 1]), salt: [0; 16], epk: [0; 32] }.encode(),
            Err(EncodeError::PayloadTooLarge)
        );
        assert_eq!(
            Message::AddonDgram { addon: "x".into(), from: 0, to: 0, data: Bytes::from(vec![0; MAX_ADDON_DGRAM + 1]) }
                .encode(),
            Err(EncodeError::PayloadTooLarge)
        );
        roundtrip(Message::Roster { members: Vec::new() });
        roundtrip(Message::Roster {
            members: vec![
                (76561198000000001, "Alice".into(), 7, 1_700_000_000),
                (76561198000000002, "Bob".into(), 0, 0),
            ],
        });
        roundtrip(Message::TcpOpen { session: 7, port: 25565 });
        roundtrip(Message::TcpData { session: 7, data: Bytes::new() });
        roundtrip(Message::TcpData {
            session: u32::MAX,
            data: Bytes::from(vec![0xAB; MAX_PAYLOAD]),
        });
        roundtrip(Message::TcpClose { session: 7, reason: CloseReason::ConnectFailed });
        roundtrip(Message::TcpEof { session: 3 });
        roundtrip(Message::TcpWindow { session: 3, consumed: u64::MAX });
        roundtrip(Message::UdpData {
            session: 9,
            port: 27015,
            data: Bytes::from_static(b"datagram"),
        });
    }

    #[test]
    fn rejects_truncated() {
        let full = Message::TcpOpen { session: 1, port: 2 }.encode().unwrap();
        for len in 0..full.len() {
            assert_eq!(Message::decode(full.slice(..len)), Err(DecodeError::Truncated));
        }
    }

    #[test]
    fn rejects_bad_version() {
        let mut raw = Message::Hello { capabilities: 0 }.encode().unwrap().to_vec();
        raw[0] = 2;
        assert_eq!(Message::decode(raw.into()), Err(DecodeError::Version(2)));
    }

    #[test]
    fn rejects_unknown_flags_and_type() {
        let good = Message::Hello { capabilities: 0 }.encode().unwrap();
        let mut flagged = good.to_vec();
        flagged[1] = 1;
        assert_eq!(Message::decode(flagged.into()), Err(DecodeError::Field("flags")));

        let mut typed = good.to_vec();
        typed[2] = 0x7F;
        assert_eq!(Message::decode(typed.into()), Err(DecodeError::Type(0x7F)));
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut raw = Message::PortAccept { proto: PortProto::Tcp, port: 1 }
            .encode()
            .unwrap()
            .to_vec();
        raw.push(0);
        assert_eq!(Message::decode(raw.into()), Err(DecodeError::Field("trailing bytes")));
    }

    #[test]
    fn rejects_oversize() {
        let encode_err = Message::TcpData {
            session: 1,
            data: Bytes::from(vec![0; MAX_PAYLOAD + 1]),
        }
        .encode();
        assert_eq!(encode_err, Err(EncodeError::PayloadTooLarge));

        let mut raw = Vec::with_capacity(HEADER_LEN + MAX_PAYLOAD + 9);
        raw.extend_from_slice(&[VERSION, 0, T_TCP_DATA, 0, 0, 0, 1]);
        raw.extend_from_slice(&vec![0; MAX_PAYLOAD + 9]);
        assert_eq!(Message::decode(raw.into()), Err(DecodeError::Oversize));
    }

    #[test]
    fn rejects_bad_label() {
        let long = Message::PortOffer {
            proto: PortProto::Tcp,
            port: 1,
            label: "x".repeat(MAX_LABEL + 1),
        }
        .encode();
        assert_eq!(long, Err(EncodeError::LabelTooLong));

        let mut raw = Message::PortOffer { proto: PortProto::Tcp, port: 1, label: "ab".into() }
            .encode()
            .unwrap()
            .to_vec();
        let label_start = raw.len() - 2;
        raw[label_start] = 0xFF;
        assert_eq!(Message::decode(raw.into()), Err(DecodeError::Field("label utf8")));
    }

    #[test]
    fn clamp_label_keeps_offers_encodable() {
        let title = "Minecraft 26.2 - Сетевая игра (локальная)";
        assert!(title.len() > MAX_LABEL);
        let clamped = clamp_label(title);
        assert!(clamped.len() <= MAX_LABEL);
        assert!(title.starts_with(clamped));
        Message::PortOffer { proto: PortProto::Tcp, port: 25565, label: clamped.into() }
            .encode()
            .expect("clamped label must encode");
        assert_eq!(clamp_label("short"), "short");
    }
}
