//! Steam GNS transport. A pump thread runs callbacks, accepts and drains; sends go straight from
//! caller threads (GNS is thread-safe). Keep scans and file I/O off the receive pump.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use steamworks::networking_sockets::{ListenSocket, NetPollGroup, NetworkingSockets};
use steamworks::networking_types::{
    AppNetConnectionEnd, ListenSocketEvent, NetConnectionEnd, NetworkingAvailability,
    NetworkingConfigEntry, NetworkingConfigValue, NetworkingConnectionState, SendFlags,
};
use steamworks_sys as sys;
use steamworks::{
    ChatMemberStateChange, ChatRoomEnterResponse, Client, FriendFlags, FriendRelationship, FriendState,
    GameLobbyJoinRequested,
    GameRichPresenceJoinRequested, LobbyChatMsg, LobbyChatUpdate, LobbyDataUpdate, LobbyId,
    LobbyInvite, LobbyType, SteamError, SteamId,
};
use crate::rate::RateController;
use crate::resume::Answered;
use crate::standby::{Seen, Step};
use crate::swap::Received;
use porthole_core::protocol::{FRAME_STREAM, addon_dgram_frame, frame_tcp_data};
use porthole_core::transport::{Delivery, PeerId, SendError, TransportEvent, TransportSender};
use tokio::sync::{Notify, mpsc};

pub const VIRTUAL_PORT: i32 = 0;
/// A host's second listen socket: it allows a direct route whatever the host's relay mode, short
/// of "relays only". A player that gets no link through the first one dials it.
pub const DIRECT_DOOR: i32 = 1;
/// How long a first dial may go without a link before it goes on at the host's direct door.
/// While Steam reaches its relays a slow link is more likely than none: a player far from them
/// would else lose the relays it asked for. Under the 10 s Steam gives a dial of its own.
pub(crate) fn door_after(relays_reachable: Option<bool>) -> std::time::Duration {
    std::time::Duration::from_secs(if relays_reachable == Some(true) { 7 } else { 5 })
}
/// Lane 0 carries game datagrams ahead of everything, lane 1 the control stream, and the rest one
/// tunnelled connection or LAN flow each (by id or hash), so no connection waits behind another's
/// transfer. The open GNS source allows 255 lanes, but on the Steam build in use nothing sent on
/// lane 8 or above ever arrives (lanes 0-7 fit the wire format's three-bit lane field; higher
/// ones take a path that build does not handle), so eight it stays.
pub(crate) const LANES: usize = 2 + SESSION_LANES;
/// About what one GNS packet carries at its default 1300-byte MTU, for the packet estimate.
const PACKET_PAYLOAD: usize = 1200;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Handed {
    pub(crate) bytes: u64,
    pub(crate) packets: u64,
    pub(crate) reliable: u64,
}
const SESSION_LANES: usize = 6;
pub(crate) const LANE_UNRELIABLE: u16 = 0;
pub(crate) const LANE_CONTROL: u16 = 1;
/// Queued-unsent bytes a tunnelled connection's lane may hold: this much of the paced rate, so
/// a small message behind a transfer waits that long at most, never less than a few packets so
/// the pacer is never starved between the sender's refills (it is woken every pump pass).
const SESSION_QUEUE: f32 = 0.02;
const SESSION_LANE_MIN: i32 = 8 * 1024;
/// A LAN flow's lane holds at least this much (TCP across the LAN needs queue to fill the link).
const LANE_PENDING_CAP: i32 = 32 * 1024;
/// GNS's receive queue for messages the app has not read yet; past it, messages it has already
/// acknowledged are dropped. Four seconds of a fast link rather than the default one megabyte.
const RECV_BUFFER_BYTES: i32 = 4 << 20;
const RECV_BUFFER_MESSAGES: i32 = 4096;
/// A datagram waits at most this long behind other datagrams at the paced rate; later than that a
/// game would rather have the next one.
const DATAGRAM_QUEUE: f32 = 0.05;
/// A bulk LAN flow's lane may hold this much of the paced rate unsent instead: TCP across the LAN
/// has only loss to pace itself by, and a queue shorter than a round trip's worth of the link
/// holds it well under the link's rate. Never below the session cap.
const FRAME_QUEUE: f32 = 0.12;
/// Of the six connection lanes, the first two carry tunnelled connections and LAN flows that have
/// not shown bulk yet (shallow queues, so a request never waits long), the other four the bulk
/// LAN flows with their deep queues. A flow is bulk once it has sent this much in all (a request
/// and its answer stay far under; a transfer passes it in its first second whatever the round
/// trip), and stays so: moving it back would reorder its packets across lanes.
const QUICK_LANES: u32 = 2;
// A flow that moves this much within the window is bulk (64 KB/s; a game's control stream stays
// under it, a transfer passes it before its slow start is punished on a quick lane), and stays
// bulk until it has been idle for FLOW_FORGET: its lane never changes back under it.
const BULK_WINDOW: Duration = Duration::from_millis(250);
const BULK_WINDOW_BYTES: u32 = 16 * 1024;
const FLOW_FORGET: Duration = Duration::from_secs(60);
// Frames a lane has no room for wait here, per peer and lane, as they would in a device queue:
// a frame comes off the adapter with nothing to wait on, and dropping it at the lane made TCP
// across the LAN back off for every retransmit the library had scheduled (the lane's pending
// count includes those). The queue is managed the way a modern device queue is: once the frame
// at its head has waited longer than the lane's target for a whole interval, one frame is
// dropped, then another sooner each time while that goes on, so TCP sees single losses and
// settles at a bounded queue instead of filling it and losing a burst. A bulk flow's lane
// allows a deep queue: its own latency does not matter, and every drop costs TCP a window that
// takes seconds to regrow, so few drops means the pace stays full; a quick flow's lane keeps the
// queue short for the small requests on it. PARK_BYTES is the last resort.
const PARK_TARGET_BULK: Duration = Duration::from_millis(250);
const PARK_INTERVAL_BULK: Duration = Duration::from_millis(500);
const PARK_TARGET_QUICK: Duration = Duration::from_millis(50);
const PARK_INTERVAL_QUICK: Duration = Duration::from_millis(100);
const PARK_BYTES: usize = 1024 * 1024;
/// How long an exiting pump waits for its peers to acknowledge the last sends.
pub(crate) const EXIT_FLUSH: Duration = Duration::from_secs(1);

pub(crate) fn lane_for(delivery: Delivery, stream: u32, bulk: bool) -> u16 {
    let flow = stream & !FRAME_STREAM;
    match delivery {
        Delivery::Unreliable => LANE_UNRELIABLE,
        Delivery::Reliable if stream == 0 => LANE_CONTROL,
        Delivery::Reliable if bulk => 2 + QUICK_LANES as u16 + (flow % (SESSION_LANES as u32 - QUICK_LANES)) as u16,
        Delivery::Reliable => 2 + (flow % QUICK_LANES) as u16,
    }
}

/// What a LAN flow has sent, to tell a transfer from a request.
pub(crate) struct Flow {
    window_start: std::time::Instant,
    window_bytes: u32,
    bulk: bool,
    /// Rides the bulk lanes: set once a bulk flow's quick lane has drained, so its own segments
    /// never overtake each other across two lanes.
    moved: bool,
    seen: std::time::Instant,
    /// The furthest byte of TCP data sent so far: a segment that ends at or before it is a
    /// retransmission, and goes ahead of the queue on the quick lane so the hole fills within
    /// a round trip instead of a queue's worth.
    sent_end: Option<u32>,
}

/// Counts `len` toward the flow and says whether it is bulk now.
pub(crate) fn classify(flows: &mut HashMap<u32, Flow>, flow: u32, len: usize, now: std::time::Instant) -> bool {
    let f = flows.entry(flow).or_insert(Flow { window_start: now, window_bytes: 0, bulk: false, moved: false, seen: now, sent_end: None });
    f.seen = now;
    if now.duration_since(f.window_start) >= BULK_WINDOW {
        f.window_start = now;
        f.window_bytes = 0;
    }
    f.window_bytes = f.window_bytes.saturating_add(len as u32);
    f.bulk |= f.window_bytes > BULK_WINDOW_BYTES;
    f.bulk
}

/// Whether TCP data at `seq` of `len` bytes was already sent on this flow, noting it otherwise.
pub(crate) fn resent(flows: &mut HashMap<u32, Flow>, flow: u32, seq: u32, len: u32) -> bool {
    let Some(f) = flows.get_mut(&flow) else { return false };
    let end = seq.wrapping_add(len);
    match f.sent_end {
        Some(furthest) if furthest.wrapping_sub(end) as i32 >= 0 => true,
        _ => {
            f.sent_end = Some(end);
            false
        }
    }
}

/// Unsent bytes a lane may hold: a tunnelled connection's or a quick LAN flow's lane stays
/// milliseconds deep so a small request never waits long behind it; a bulk LAN flow's lane holds
/// what TCP needs in flight across the tunnel.
fn lane_cap(lane: u16, paced: f32) -> i32 {
    if lane >= 2 + QUICK_LANES as u16 {
        ((paced * FRAME_QUEUE) as i32).max(LANE_PENDING_CAP)
    } else {
        ((paced * SESSION_QUEUE) as i32).max(SESSION_LANE_MIN)
    }
}

#[derive(Default)]
pub(crate) struct Parked {
    frames: VecDeque<(std::time::Instant, Bytes)>,
    bytes: usize,
    /// Drops in the current run of late frames, and when the next is due.
    drops: u32,
    next_drop: Option<std::time::Instant>,
}

impl Parked {
    /// Drops the late frames the schedule calls for; says how many.
    /// `rtt` stretches a bulk lane's schedule: a drop must wait out the round trip in which the
    /// sender answers the last one, or the drops escalate past what a long path needs.
    fn shed(&mut self, now: std::time::Instant, lane: u16, rtt: Duration) -> u64 {
        let (target, interval) = if lane >= 2 + QUICK_LANES as u16 {
            (PARK_TARGET_BULK.max(rtt / 2), PARK_INTERVAL_BULK.max(rtt * 2))
        } else {
            (PARK_TARGET_QUICK, PARK_INTERVAL_QUICK)
        };
        let mut shed = 0;
        while let Some((at, _)) = self.frames.front() {
            if now.duration_since(*at) <= target {
                self.drops = 0;
                self.next_drop = None;
                break;
            }
            match self.next_drop {
                None => {
                    self.next_drop = Some(now + interval);
                    break;
                }
                Some(due) if now >= due => {
                    let (_, frame) = self.frames.pop_front().expect("checked");
                    self.bytes -= frame.len();
                    self.drops += 1;
                    shed += 1;
                    self.next_drop = Some(now + interval.div_f32((self.drops as f32).sqrt()));
                }
                Some(_) => break,
            }
        }
        shed
    }
}

pub(crate) fn forget_idle_flows(flows: &mut HashMap<u32, Flow>, now: std::time::Instant) {
    flows.retain(|_, f| now.duration_since(f.seen) < FLOW_FORGET);
}

pub(crate) fn split_lanes(conn: &steamworks::networking_sockets::NetConnection) {
    // Datagrams and the control stream (small and urgent: port offers, receive reports, window
    // updates) first, then the connections, which share what is left equally. The control stream
    // shares the top priority by weight: behind datagrams outright, a game sending more than the
    // link carries starved it, and with it the acks the half-dead check and the windows wait on.
    let mut priorities = [2; LANES];
    priorities[LANE_UNRELIABLE as usize] = 0;
    priorities[LANE_CONTROL as usize] = 0;
    let mut weights = [1; LANES];
    weights[LANE_UNRELIABLE as usize] = 4;
    let _ = conn.configure_lanes(&priorities, &weights);
}
pub const LOBBY_KEY: &str = "porthole";
pub const SUPPORTER_KEY: &str = "sup";
pub const SUPPORTER_SINCE_KEY: &str = "sups";
/// "banner,frame,name" design numbers; 0 = the first design.
pub const SUPPORTER_STYLE_KEY: &str = "supst";
/// Empty/absent = a client predating this key: unknown, never a positive mismatch.
pub const VERSION_KEY: &str = "pv";
pub const RELAY_KEY: &str = "rl";
pub const PING_KEY: &str = "pi";
pub const INVITE_KEY: &str = "mi";
/// Lobby data: what the lobby uses (a hint for the joiner's card, never a grant); member data: what that member runs.
pub const ADDONS_KEY: &str = "ad";

/// Published as member data; the host gates relayed joiners as if they came directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RelayPolicy {
    Off,
    #[default]
    Friends,
    Anyone,
}

impl RelayPolicy {
    fn as_data(self) -> &'static str {
        match self {
            RelayPolicy::Off => "0",
            RelayPolicy::Friends => "f",
            RelayPolicy::Anyone => "a",
        }
    }

    /// "1" is what a member that followed the host's rule wrote.
    fn from_data(s: &str) -> RelayPolicy {
        match s {
            "a" => RelayPolicy::Anyone,
            "f" | "1" => RelayPolicy::Friends,
            _ => RelayPolicy::Off,
        }
    }
}
/// Set only for a PUBLIC lobby with listing on, so the browser's filter never returns a friends-only one.
pub const BROWSE_KEY: &str = "br";
pub const BROWSE_DESC_KEY: &str = "brd";
/// Published for every hosted lobby so a friend's client can show the lock; the password itself never leaves the host.
pub const HASPW_KEY: &str = "pw";
/// Spoofable (the app sanitizes it); saves the browser a per-owner persona request.
pub const BROWSE_OWNER_KEY: &str = "bro";
/// lobby_owner() returns nil for a lobby only listed, not joined; without this the browser hit id 0.
pub const BROWSE_OWNERID_KEY: &str = "boi";
/// The per-member VERSION_KEY can't be read without joining.
pub const BROWSE_VER_KEY: &str = "brv";
/// "members/limit", the host counted, for every hosted lobby: the browser and friends' rows show it.
pub const PLAYERS_KEY: &str = "pl";
const FRIEND_LOBBIES_EVERY: Duration = Duration::from_secs(15);
const FRIEND_SCAN_DEBOUNCE: Duration = Duration::from_secs(2);
const FRIEND_SCAN_FALLBACK: Duration = Duration::from_secs(60);
pub const LOBBY_LIST_MAX: u64 = 100;
pub const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Generous: a conforming client's version lands in ~1s, so a slow Steam update can't false-kick a good one.
pub const VERSION_GRACE: Duration = Duration::from_secs(30);

/// A create callback lost to a network drop or sleep-wake would otherwise hang the host on Connecting.
const CREATE_RETRY: Duration = Duration::from_secs(8);
/// Steam answers a lobby data request in well under a second; no answer by then is no lobby.
const LOBBY_CHECK_WAIT: Duration = Duration::from_secs(5);
const LOBBY_CHECKS_MAX: usize = 64;

/// Lets a survived blip keep its lobby while a real death still recovers fast.
const LOBBY_VERIFY_GRACE: Duration = Duration::from_secs(6);
/// How long a join waits for Steam's answer about the host's lobby before it dials the host anyway.
const LOBBY_JOIN_WAIT: Duration = Duration::from_secs(5);
const LOBBY_FOLLOW_EVERY: Duration = Duration::from_secs(10);
/// After a try, so a lobby that will not take us is not asked every few seconds.
const LOBBY_FOLLOW_AGAIN: Duration = Duration::from_secs(60);

const LOBBY_RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
const PING_REPUBLISH_TICKS: u32 = 12;

/// A non-friend inviter is never pruned, so invite spam would grow the map unbounded.
const MAX_INVITED: usize = 128;
const MAX_AVATARS_WANTED: usize = 256;

/// Both a different version and lasting silence count only past VERSION_GRACE of continuous presence,
/// so a load race or a transient blank during a Steam reconnect never false-kicks.
pub fn version_incompatible(version: Option<&str>, own: &str, present_for: Duration) -> bool {
    let differs = version.is_none_or(|v| major_minor(v) != major_minor(own));
    differs && present_for >= VERSION_GRACE
}

/// What decides compatibility: "3.1" of "3.1.4-unstable". A patch release and a branch name are
/// not part of it; a different branch or patch only shows as a warning on the member.
pub fn major_minor(version: &str) -> &str {
    let release = release(version);
    match release.match_indices('.').nth(1) {
        Some((second_dot, _)) => &release[..second_dot],
        None => release,
    }
}

/// A headless host has no branch, so against one only the release number is compared.
pub fn same_version(theirs: &str, own: &str, headless: bool) -> bool {
    theirs == own || (headless && release(theirs) == release(own))
}

fn release(version: &str) -> &str {
    version.split('-').next().unwrap_or(version)
}

/// For threads other than the transport's own. False while Steam is not up.
pub fn is_steam_friend(steam_id: u64) -> bool {
    unsafe {
        let friends = sys::SteamAPI_SteamFriends_v018();
        !friends.is_null()
            && sys::SteamAPI_ISteamFriends_GetFriendRelationship(friends, steam_id) == sys::EFriendRelationship::k_EFriendRelationshipFriend
    }
}

/// Whether a Steam id is a game server (headless host) not a person: account type (bits 52-55) 3 = persistent, 4 = anonymous.
pub fn is_game_server(steam_id: u64) -> bool {
    matches!((steam_id >> 52) & 0xF, 3 | 4)
}
pub const SUPPORTER_DLC: u32 = 4995560;
pub const HALLOWEEN_DLC: u32 = 5267850;
pub const NEON_DLC: u32 = 5310700;
pub const WINTER_DLC: u32 = 5267860;
pub use porthole_core::transport::REDIAL;
const REDIAL_END: i32 = 1042;

/// A planned reconnect closes with a code of its own: the far end gets the code, but not the
/// debug text (it reads back as junk on a P2P close).
pub(crate) fn redial_end() -> NetConnectionEnd {
    NetConnectionEnd::App(AppNetConnectionEnd::normal(REDIAL_END))
}

/// Why a host turned a connection away, as close codes: like the redial's, they arrive where the
/// debug text does not. The words are what the peer core and the window look for.
const REFUSALS: [(i32, &str); 6] =
    [(1043, "banned"), (1044, "invite only"), (1045, "friends only"), (1046, "no accountless players"), (1047, "not relaying"), (1048, porthole_core::transport::FULL)];

/// The close a host answers an unwelcome connection with: the code for a reason it has one for.
pub(crate) fn refused_end(why: &str) -> NetConnectionEnd {
    let code = REFUSALS.iter().find(|(_, text)| *text == why).map(|(code, _)| *code);
    NetConnectionEnd::App(code.map_or_else(AppNetConnectionEnd::generic_normal, AppNetConnectionEnd::normal))
}

/// Every system code (timeouts, relay, network) reads as a connection problem.
pub(crate) fn end_reason_text(end: NetConnectionEnd) -> String {
    match end {
        NetConnectionEnd::App(e) if e.code() == REDIAL_END => "reconnected",
        NetConnectionEnd::App(e) if REFUSALS.iter().any(|(code, _)| *code == e.code()) => {
            REFUSALS.iter().find(|(code, _)| *code == e.code()).map_or("closed by peer", |(_, text)| text)
        }
        NetConnectionEnd::App(_) | NetConnectionEnd::Invalid => "closed by peer",
        _ => "connection problem",
    }
    .to_string()
}

pub(crate) fn closed_for_redial(info: &steamworks::networking_types::NetConnectionInfo) -> bool {
    matches!(info.end_reason(), Some(NetConnectionEnd::App(e)) if e.code() == REDIAL_END)
}

/// "1" (badge only) is what the badge-only release wrote, so old values still decode.
pub const SUP_BADGE: u8 = 1;
pub const SUP_FRAME: u8 = 2;
pub const SUP_NAME: u8 = 4;
pub const SUP_BANNER: u8 = 8;
pub const PORTHOLE_STORE_APP_ID: u32 = 4963920;
pub const DEFAULT_APP_ID: u32 = match option_env!("PORTHOLE_DEFAULT_APP_ID") {
    Some(value) => match u32::from_str_radix(value, 10) {
        Ok(id) if id != 0 => id,
        _ => panic!("PORTHOLE_DEFAULT_APP_ID must be a positive 32-bit Steam AppID"),
    },
    None if cfg!(feature = "steam-edition") => PORTHOLE_STORE_APP_ID,
    None => 480,
};

/// create_lobby fails silently over it (callback never lands, host stuck Connecting).
pub const STEAM_MAX_LOBBY_MEMBERS: u32 = 250;

/// PRIMARY guard against a null-interface crash. SteamAPI_InitFlat does not verify ISteam* interfaces
/// (the verifying init was tried and reverted, see vendor/steamworks-rs), and the wrappers only
/// debug_assert the pointer, so a missing interface is a null deref inside steam_api64.dll.
/// Probed by VERSION STRING via SteamInternal_FindOrCreateUserInterface, never by calling the
/// accessor: on macOS a missing accessor is a lazily-bound stub at 0x0 and the probe itself would SIGSEGV.
pub(crate) fn steam_interfaces_ready() -> Result<(), &'static str> {
    // SAFETY (every block below): GetHSteamUser only reads a cached handle; FindOrCreateUserInterface
    // Only looks up the cached interface table (null when Steam isn't ready); the version pointer is
    // a static byte string from steamworks-sys.
    let user = unsafe { sys::SteamAPI_GetHSteamUser() };
    macro_rules! need {
        ($ver:expr, $huser:expr, $name:literal) => {{
            let ptr = unsafe {
                sys::SteamInternal_FindOrCreateUserInterface(
                    $huser,
                    $ver.as_ptr() as *const std::ffi::c_char,
                )
            };
            if ptr.is_null() {
                return Err($name);
            }
        }};
    }
    need!(sys::STEAMUSER_INTERFACE_VERSION, user, "SteamUser023");
    need!(sys::STEAMUTILS_INTERFACE_VERSION, user, "SteamUtils010");
    if crate::apps::Apps::find().is_none() {
        return Err("STEAMAPPS_INTERFACE_VERSION009 (nor 008)");
    }
    need!(sys::STEAMFRIENDS_INTERFACE_VERSION, user, "SteamFriends018");
    need!(sys::STEAMMATCHMAKING_INTERFACE_VERSION, user, "SteamMatchMaking009");
    need!(
        sys::STEAMREMOTESTORAGE_INTERFACE_VERSION,
        user,
        "STEAMREMOTESTORAGE_INTERFACE_VERSION016"
    );
    // NetworkingUtils resolves against hUser 0, not the user handle (see the hand-written
    // STEAM_DEFINE_INTERFACE_ACCESSOR body in isteamnetworkingutils.h); the others are user-scoped.
    need!(sys::STEAMNETWORKINGUTILS_INTERFACE_VERSION, 0, "SteamNetworkingUtils004");
    need!(sys::STEAMNETWORKINGSOCKETS_INTERFACE_VERSION, user, "SteamNetworkingSockets012");
    need!(sys::STEAMNETWORKINGMESSAGES_INTERFACE_VERSION, user, "SteamNetworkingMessages002");
    Ok(())
}

static INIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Held while Steam starts. Steam hooks Winsock during init, and a DNS lookup on another thread at that
/// moment crashed inside steamclient64.dll; lookups take this too.
pub fn init_lock() -> std::sync::MutexGuard<'static, ()> {
    INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Steam's RestartAppIfNecessary: true when Steam will relaunch us, so the caller exits.
pub fn restart_app_if_necessary(app_id: u32) -> bool {
    steamworks::restart_app_if_necessary(steamworks::AppId(app_id))
}

/// SAFETY: must run before any thread that reads the environment.
pub fn set_steam_app_env(app_id: u32) {
    unsafe {
        std::env::set_var("SteamAppId", app_id.to_string());
        std::env::set_var("SteamGameId", app_id.to_string());
    }
}
pub const GAME_KEY: &str = "game";
/// Rich-presence token from the uploaded localization file; expands with the `game` and `pstate` keys.
const DISPLAY_TOKEN: &str = "#PortholeStatus";

pub(crate) fn ping_to_pop(pop: u32) -> i32 {
    if pop == 0 {
        return -1;
    }
    unsafe {
        let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        sys::SteamAPI_ISteamNetworkingUtils_GetDirectPingToPOP(utils, pop)
    }
}

/// Valve packs "abc" as 0x00616263 and a fourth letter into the HIGH byte ("abcd" = 0x64616263),
/// so the top byte is the last character, not the first.
pub fn pop_code(pop: u32) -> String {
    let [fourth, a, b, c] = pop.to_be_bytes();
    [a, b, c, fourth].into_iter().filter(|&b| b != 0).map(char::from).collect()
}

/// A four-letter cluster saved by a release that read the high byte first ("rdlh" for "dlhr");
/// anything else comes back as it was.
pub fn unscramble_cluster(code: &str) -> String {
    if code.len() == 4 && code.is_ascii() && pop_city(code).is_none() {
        let rotated = format!("{}{}", &code[1..], &code[..1]);
        if pop_city(&rotated).is_some() {
            return rotated;
        }
    }
    code.to_owned()
}

/// The inverse of `pop_code`: a code string in Valve's packing.
pub fn pop_id(code: &str) -> u32 {
    let at = |i: usize| code.as_bytes().get(i).copied().map_or(0, u32::from);
    at(0) << 16 | at(1) << 8 | at(2) | at(3) << 24
}

/// A sub-cluster digit ("2sto") is kept in the name so clusters stay distinct.
pub fn pop_location(pop: u32) -> Option<String> {
    if pop == 0 {
        return None;
    }
    let code = pop_code(pop);
    if code.is_empty() {
        return None;
    }
    if let Some(name) = pop_city(&code) {
        return Some(name.to_string());
    }
    let letters: String = code.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let digits: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    let base = pop_city(&letters).map(str::to_string).unwrap_or(letters);
    // Keep the number for known AND unknown codes, so a new unmapped cluster reads "zzz-2", not a duplicate "zzz".
    Some(if digits.is_empty() { base } else { format!("{base}-{digits}") })
}

/// `ping_ms < 0`: unreachable or not yet measured.
#[derive(Debug, Clone)]
pub struct RelayPing {
    pub code: String,
    pub name: String,
    pub ping_ms: i32,
}

/// Standalone (own Steam init), like diag::selftest.
pub fn relay_pings(app_id: u32) -> Result<Vec<RelayPing>, SteamTransportError> {
    set_steam_app_env(app_id);
    let client =
        Client::init_app(app_id).map_err(|e| SteamTransportError::Init(e.to_string()))?;
    // Flat init can report OK while the client is not yet serving its interfaces; touching one
    // then would crash. Same guard start() uses, so this diagnostic errors cleanly instead.
    if let Err(iface) = steam_interfaces_ready() {
        return Err(SteamTransportError::InterfaceMissing(iface.to_string()));
    }
    let utils = client.networking_utils();
    utils.init_relay_network_access();
    // is_ok() is also true for NeverTried/Waiting/Attempting; only Current has measured pings.
    for _ in 0..300 {
        client.run_callbacks();
        if relay_network_current(&client) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for _ in 0..40 {
        client.run_callbacks();
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(collect_relay_pings())
}

/// Before this the per-cluster pings read empty or -1, which left some hosts seeing "no relays".
fn relay_network_current(client: &Client) -> bool {
    matches!(
        client.networking_utils().detailed_relay_network_status().availability(),
        Ok(NetworkingAvailability::Current)
    )
}

/// Steam must already be up in-process.
pub fn collect_relay_pings() -> Vec<RelayPing> {
    // SAFETY: the utils singleton is valid after init; GetPOPList fills at most `count` ids.
    let mut pings = unsafe {
        let u = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        let count = sys::SteamAPI_ISteamNetworkingUtils_GetPOPCount(u).max(0) as usize;
        let mut list = vec![0u32; count];
        let n = sys::SteamAPI_ISteamNetworkingUtils_GetPOPList(u, list.as_mut_ptr(), count as i32);
        list.truncate(n.max(0) as usize);
        list.into_iter()
            .map(|pop| {
                let ping_ms = sys::SteamAPI_ISteamNetworkingUtils_GetDirectPingToPOP(u, pop);
                let code = pop_code(pop);
                let name = pop_location(pop).unwrap_or_else(|| code.clone());
                RelayPing { code, name, ping_ms }
            })
            .collect::<Vec<_>>()
    };
    pings.sort_by_key(|r| if r.ping_ms < 0 { i32::MAX } else { r.ping_ms });
    pings
}

/// Valve's relay clusters, from the public GetSDRConfig list (CS2's 52 plus Dota 2's Multiplay
/// sites). A numbered variant not listed here falls back to its base city plus the number.
fn pop_city(code: &str) -> Option<&'static str> {
    Some(match code {
        "ams" => "Amsterdam",
        "atl" => "Atlanta",
        "bom" => "Mumbai",
        "cph" => "Copenhagen",
        "ctu" => "Chengdu",
        "ctum" => "Chengdu (Mobile)",
        "ctut" => "Chengdu (Telecom)",
        "ctuu" => "Chengdu (Unicom)",
        "dfra" => "Frankfurt (Datapacket)",
        "dfjr" => "Fujairah (Datapacket)",
        "dfw" => "Dallas",
        "dlhr" => "London (Datapacket)",
        "dsto" => "Stockholm (Datapacket)",
        "dvie" => "Vienna (Datapacket)",
        "dxb" => "Dubai",
        "eat" => "Wenatchee",
        "eze" => "Buenos Aires",
        "fra" => "Frankfurt",
        "fsn" => "Falkenstein",
        "gru" | "sao" => "Sao Paulo",
        "gum" => "Guam",
        "hel" => "Helsinki",
        "hkg" => "Hong Kong",
        "iad" | "ash" => "Sterling",
        "jnb" | "jhb" => "Johannesburg",
        "lax" => "Los Angeles",
        "lhr" | "lon" => "London",
        "lim" => "Lima",
        "maa" => "Chennai",
        "mad" => "Madrid",
        "ord" => "Chicago",
        "par" => "Paris",
        "pek" => "Beijing",
        "pekm" => "Beijing (Mobile)",
        "pekt" => "Beijing (Telecom)",
        "peku" => "Beijing (Unicom)",
        "pvg" | "sha" => "Shanghai",
        "pvgm" => "Shanghai (Mobile)",
        "pvgt" => "Shanghai (Telecom)",
        "pvgu" => "Shanghai (Unicom)",
        "scl" => "Santiago",
        "sea" => "Seattle",
        "seo" => "Seoul",
        "sgp" => "Singapore",
        "sto" => "Stockholm",
        "syd" => "Sydney",
        "tgd" => "Guangzhou",
        "tgdm" => "Guangzhou (Mobile)",
        "tgdt" => "Guangzhou (Telecom)",
        "tgdu" => "Guangzhou (Unicom)",
        "tyo" | "nrt" => "Tokyo",
        "vie" => "Vienna",
        "waw" => "Warsaw",
        "mam1" | "ams4" => "Amsterdam (Multiplay)",
        "mas1" => "Ashburn (Multiplay)",
        "mat1" => "Atlanta (Multiplay)",
        "mch1" => "Chicago (Multiplay)",
        "mdb1" => "Dubai (Multiplay)",
        "mdc1" => "Washington DC (Multiplay)",
        "mdf1" | "dfwm" => "Dallas (Multiplay)",
        "mfr1" => "Frankfurt (Multiplay)",
        "mhk1" | "hkg4" => "Hong Kong (Multiplay)",
        "mla1" => "Los Angeles (Multiplay)",
        "mln1" => "London (Multiplay)",
        "mlx1" => "Luxembourg (Multiplay)",
        "mmi1" => "Miami (Multiplay)",
        "mmo1" => "Montreal (Multiplay)",
        "mny1" => "New York (Multiplay)",
        "mpx1" => "Phoenix (Multiplay)",
        "msa1" => "Salt Lake City (Multiplay)",
        "msg1" => "Singapore (Multiplay)",
        "msj1" => "San Jose (Multiplay)",
        "msl1" => "St. Louis (Multiplay)",
        "msp1" => "Sao Paulo (Multiplay)",
        "mst1" => "Strasbourg (Multiplay)",
        "msy1" => "Sydney (Multiplay)",
        "mto1" => "Toronto (Multiplay)",
        "mtp1" => "Taiwan (Multiplay)",
        "mty1" => "Tokyo (Multiplay)",
        _ => return None,
    })
}
pub const PRESETS_FILE: &str = "presets.toml";
/// The settings that follow the player between machines (the app decides which).
pub const SETTINGS_FILE: &str = "settings.toml";
// Idle poll interval. The pump only sleeps this long when there was no work;
// under load it spins so latency is not floored by the poll period.
pub(crate) const IDLE_POLL: Duration = Duration::from_millis(1);
pub(crate) const RECEIVE_BATCH: usize = 256;
pub(crate) const PUMP_EVENTS_PER_PASS: usize = 32;
const METADATA_EVENTS_PER_PASS: usize = 4;

pub(crate) struct PumpTiming {
    stage_start: std::time::Instant,
    last_warning: Option<std::time::Instant>,
}

impl PumpTiming {
    pub(crate) fn new() -> Self {
        Self { stage_start: std::time::Instant::now(), last_warning: None }
    }

    pub(crate) fn restart(&mut self) {
        self.stage_start = std::time::Instant::now();
    }

    pub(crate) fn mark(&mut self, stage: &str) {
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(self.stage_start);
        self.stage_start = now;
        if elapsed >= Duration::from_millis(100)
            && self.last_warning.is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5))
        {
            self.last_warning = Some(now);
            eprintln!("steam pump: {stage} took {} ms", elapsed.as_millis());
        }
    }
}
// Once this many events are queued for the app, stop draining GNS so its recv
// buffer fills and reliable senders get flow-controlled (end-to-end backpressure).
pub(crate) const BACKLOG_CAP: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobbyVisibility {
    Public,
    FriendsOnly,
    Private,
}

pub const VIS_KEY: &str = "vis";

impl LobbyVisibility {
    fn as_str(self) -> &'static str {
        match self {
            LobbyVisibility::Public => "public",
            LobbyVisibility::FriendsOnly => "friends",
            LobbyVisibility::Private => "private",
        }
    }

    /// Unknown values map to Private (the safe default: never leak a code).
    pub fn from_str(s: &str) -> LobbyVisibility {
        match s {
            "public" => LobbyVisibility::Public,
            "friends" => LobbyVisibility::FriendsOnly,
            _ => LobbyVisibility::Private,
        }
    }
}

#[derive(Debug, Clone)]
pub enum SteamMode {
    JoinLobby { lobby_id: u64 },
    DirectConnect { steam_id: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    BadLobbyId,
    BadSteamId,
    NotACode,
}

impl SteamMode {
    pub fn parse(target: &str) -> Result<SteamMode, TargetError> {
        // The join field upper-cases what it is given, as share codes are.
        let after = |prefix: &str| {
            target.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).map(|_| target[prefix.len()..].trim())
        };
        if let Some(id) = after("lobby:") {
            return id
                .parse()
                .map(|lobby_id| SteamMode::JoinLobby { lobby_id })
                .map_err(|_| TargetError::BadLobbyId);
        }
        if let Some(id) = after("peer:") {
            return id
                .parse()
                .map(|steam_id| SteamMode::DirectConnect { steam_id })
                .map_err(|_| TargetError::BadSteamId);
        }
        if let Some(lobby_id) = crate::share_code::decode_lobby_code(target) {
            return Ok(SteamMode::JoinLobby { lobby_id });
        }
        // A static (permanent) code carries the host's Steam id, so it decodes to
        // a direct P2P connect rather than a lobby join.
        if let Some(steam_id) = crate::share_code::decode_static_code(target) {
            return Ok(SteamMode::DirectConnect { steam_id });
        }
        // A headless host's code carries its game server id; same direct connect.
        if let Some(steam_id) = crate::share_code::decode_server_code(target) {
            return Ok(SteamMode::DirectConnect { steam_id });
        }
        Err(TargetError::NotACode)
    }
}

/// "Prefer" biases with a ping penalty but keeps the other route as fallback; ForceRelay disables direct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayMode {
    #[default]
    Default,
    /// Helps when a provider throttles the relay.
    PreferDirect,
    PreferRelay,
    /// Also what the e2e harness uses to prove relayed operation.
    ForceRelay,
}

#[derive(Debug, Clone)]
pub struct SteamConfig {
    pub app_id: u32,
    pub relay_mode: RelayMode,
    pub ice: crate::ice::IceConfig,
    pub send_buffer_bytes: i32,
    pub send_rate_min: i32,
    pub send_rate_max: i32,
    /// GNS retries reliable data losslessly during this window, so above the 10s default a transient
    /// stall recovers instead of dropping. Kept under a typical game read-timeout (~30s).
    pub timeout_connected_ms: i32,
    /// None/empty = automatic. Applied at start via set_force_relay_cluster.
    pub force_relay_cluster: Option<String>,
    /// Whole-tunnel budget, split evenly across active connections (each socket is its own stream). 0 = no cap.
    pub upload_limit_kbps: u32,
    /// GNS's ~5ms Nagle window. Off removes the hold so ping matches a plain tunnel at the cost of
    /// overhead; UDP never waits either way.
    pub group_packets: bool,
    /// Bytes/sec from a rate the app paced fine last session, so a join burst doesn't ramp from cold. 0 = default.
    pub seed_rate: i32,
}

impl Default for SteamConfig {
    fn default() -> Self {
        Self {
            app_id: DEFAULT_APP_ID,
            relay_mode: RelayMode::Default,
            ice: Default::default(),
            // kept modest on purpose: a large send buffer just queues data and
            // inflates latency (bufferbloat) without helping a relay-limited link
            send_buffer_bytes: 512 * 1024,
            // Floor and ceiling for our adaptive rate controller (GNS has no working congestion control).
            send_rate_min: 32 * 1024,
            send_rate_max: 64 * 1024 * 1024,
            // Always 5s beyond the core write-stall: connected-timeout MUST exceed write-stall or a stuck
            // write tears down the whole link. See porthole_core::DEFAULT_WRITE_STALL.
            timeout_connected_ms: porthole_core::DEFAULT_WRITE_STALL.as_millis() as i32 + 5_000,
            force_relay_cluster: None,
            upload_limit_kbps: 0,
            // On by default: coalescing small writes keeps a burst (a game join) and a slow uplink
            // from inflating into many tiny paced packets. A user can turn it off for lowest ping.
            group_packets: true,
            seed_rate: 0,
            // Drop rather than queue a datagram under load, so a game's own UDP cannot bloat.
        }
    }
}

/// Global; takes effect on connections opened after the call.
pub fn set_force_relay_cluster(code: Option<&str>) {
    let Ok(value) = code.map(str::trim).filter(|s| !s.is_empty()).map(std::ffi::CString::new).transpose() else {
        return;
    };
    // Steam copies a cluster name; null restores its default.
    unsafe {
        let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        if !utils.is_null() {
            sys::SteamAPI_ISteamNetworkingUtils_SetConfigValue(
                utils,
                sys::ESteamNetworkingConfigValue::k_ESteamNetworkingConfig_SDRClient_ForceRelayCluster,
                sys::ESteamNetworkingConfigScope::k_ESteamNetworkingConfig_Global,
                0,
                sys::ESteamNetworkingConfigDataType::k_ESteamNetworkingConfig_String,
                value.as_ref().map_or(std::ptr::null(), |c| c.as_ptr().cast()),
            );
        }
    }
}

pub fn mode_command(mode: SteamMode, show_game: bool) -> SteamCommand {
    match mode {
        SteamMode::JoinLobby { lobby_id } => SteamCommand::Join { lobby_id, show_game },
        SteamMode::DirectConnect { steam_id } => SteamCommand::DirectConnect { steam_id, show_game },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FriendStatus {
    Online,
    Away,
    InGame,
    InLobby,
    Hosting,
    /// Kept so they can be invited: an invite reaches an invisible friend.
    Offline,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FriendInfo {
    pub steam_id: u64,
    pub name: String,
    pub status: FriendStatus,
    pub joinable_lobby: Option<u64>,
    pub game: Option<String>,
    /// None until Steam has fetched the lobby data (a couple of seconds after request_lobby_data).
    pub has_password: Option<bool>,
    pub avatar: Option<Vec<u8>>,
    /// Running Porthole now, in a lobby or not.
    pub in_porthole: bool,
    /// The addons a hosting friend's lobby uses, as published in its lobby data; untrusted.
    pub addons: String,
    pub players: Option<Players>,
}

/// Every text field is self-published by the host and untrusted; the SteamID is the only authority.
#[derive(Debug, Clone, PartialEq)]
pub struct LobbyBrowseEntry {
    pub lobby_id: u64,
    pub owner_id: u64,
    pub owner_name: String,
    pub game: String,
    pub description: String,
    pub has_password: bool,
    pub version: String,
    pub addons: String,
    pub players: Option<Players>,
}

struct FriendScan {
    session: u64,
    invited: HashMap<u64, u64>,
    avatars_sent: HashSet<u64>,
}

struct FriendScanResult {
    session: u64,
    friends: Vec<FriendInfo>,
    expired_invites: Vec<(u64, u64)>,
    lobby_ids: Option<HashSet<u64>>,
}

#[derive(Clone, Copy)]
struct FriendLobby {
    id: u64,
    addons_from_lobby: bool,
}

enum FriendJob {
    Scan(FriendScan),
    Lobbies { session: u64, request_data: bool },
}

fn friend_scan_due(elapsed: Duration, dirty: bool) -> bool {
    elapsed >= FRIEND_SCAN_FALLBACK || (dirty && elapsed >= FRIEND_SCAN_DEBOUNCE)
}

enum SteamBackground {
    LoadCloud,
    SaveCloud(&'static str, String),
    ListLobbies(Vec<u64>),
    CheckLobby { owner: u64, lobby: u64, exists: bool },
    Avatar { session: u64, steam_id: u64 },
}

struct MemberAvatar {
    session: u64,
    steam_id: u64,
    image: Option<Vec<u8>>,
}

fn steam_background(
    client: &Client,
    status: &mpsc::Sender<SteamStatus>,
    avatars: &std::sync::mpsc::Sender<MemberAvatar>,
    work: SteamBackground,
) {
    match work {
        SteamBackground::LoadCloud => {
            if let Some(blob) = read_cloud_file(client, PRESETS_FILE) {
                let _ = status.try_send(SteamStatus::Presets(blob));
            }
            if cloud_ready(client) {
                let _ = status.try_send(SteamStatus::CloudSettings(read_cloud_file(client, SETTINGS_FILE)));
            }
        }
        SteamBackground::SaveCloud(name, blob) => write_cloud_file(client, name, &blob),
        SteamBackground::ListLobbies(ids) => {
            let entries = ids.into_iter().map(|id| read_browse_entry(client, LobbyId::from_raw(id))).collect();
            let _ = status.try_send(SteamStatus::LobbyList(entries));
        }
        SteamBackground::CheckLobby { owner, lobby, exists } => {
            let entry = exists.then(|| checked_lobby(client, owner, LobbyId::from_raw(lobby))).flatten();
            let _ = status.try_send(SteamStatus::LobbyChecked { owner, entry });
        }
        SteamBackground::Avatar { session, steam_id } => {
            let id = SteamId::from_raw(steam_id);
            let friends = client.friends();
            let image = friends.get_friend(id).small_avatar();
            if image.is_none() && id != client.user().steam_id() {
                friends.request_user_information(id, false);
            }
            let _ = avatars.send(MemberAvatar { session, steam_id, image });
        }
    }
}

fn cloud_ready(client: &Client) -> bool {
    let rs = client.remote_storage();
    rs.is_cloud_enabled_for_account() && rs.is_cloud_enabled_for_app()
}

fn read_cloud_file(client: &Client, name: &str) -> Option<String> {
    use std::io::Read;
    let rs = client.remote_storage();
    if !cloud_ready(client) || !rs.file(name).exists() {
        return None;
    }
    let mut buf = String::new();
    rs.file(name).read().read_to_string(&mut buf).ok()?;
    (!buf.is_empty()).then_some(buf)
}

fn write_cloud_file(client: &Client, name: &str, blob: &str) {
    use std::io::Write;
    if !cloud_ready(client) {
        return;
    }
    let mut writer = client.remote_storage().file(name).write();
    let _ = writer.write_all(blob.as_bytes());
}

/// Owner name falls back to what Steam has CACHED, never a blocking request. Text is left raw;
/// the app sanitizes it.
/// An unjoined lobby may not name its owner; a live Porthole lobby under the id we kept is taken as theirs.
fn checked_lobby(client: &Client, owner: u64, lobby: LobbyId) -> Option<LobbyBrowseEntry> {
    let mm = client.matchmaking();
    // A host who took the lobby off the browser, or made it friends-only, is not shown to whoever starred them.
    if mm.lobby_data(lobby, LOBBY_KEY).as_deref() != Some("1") || mm.lobby_data(lobby, BROWSE_KEY).as_deref() != Some("1") {
        return None;
    }
    let mut entry = read_browse_entry(client, lobby);
    if entry.owner_id != 0 && entry.owner_id != owner {
        return None;
    }
    entry.owner_id = owner;
    Some(entry)
}

fn read_browse_entry(client: &Client, lobby: LobbyId) -> LobbyBrowseEntry {
    let mm = client.matchmaking();
    let data = |k: &str| mm.lobby_data(lobby, k).unwrap_or_default();
    // Prefer the host's self-published Steam id: `lobby_owner` is nil for a lobby that was only
    // listed (not joined), which left the browser connecting to Steam id 0.
    let owner = data(BROWSE_OWNERID_KEY).parse::<u64>().ok().filter(|&id| id != 0);
    let owner = owner.unwrap_or_else(|| mm.lobby_owner(lobby).raw());
    let mut owner_name = data(BROWSE_OWNER_KEY);
    if owner_name.is_empty() {
        owner_name = client.friends().get_friend(SteamId::from_raw(owner)).name();
    }
    // Every field is set by whoever made the lobby; the CLI prints them as they are.
    use porthole_core::text::{sanitize_chat, sanitize_name};
    LobbyBrowseEntry {
        lobby_id: lobby.raw(),
        owner_id: owner,
        owner_name: sanitize_name(&owner_name),
        game: sanitize_name(&data(GAME_KEY)),
        description: sanitize_chat(&data(BROWSE_DESC_KEY)),
        has_password: data(HASPW_KEY) == "1",
        version: sanitize_name(&data(BROWSE_VER_KEY)),
        addons: sanitize_chat(&data(ADDONS_KEY)),
        players: lobby_players(client, lobby),
    }
}

fn lobby_players(client: &Client, lobby: LobbyId) -> Option<Players> {
    let mm = client.matchmaking();
    if let Some(players) = mm.lobby_data(lobby, PLAYERS_KEY).and_then(|v| Players::parse(&v)) {
        return Some(players);
    }
    let count = mm.lobby_member_count(lobby);
    let limit = mm.lobby_member_limit(lobby)?;
    (count > 0).then(|| Players::parse(&format!("{count}/{limit}"))).flatten()
}

/// Steam's friend lookups can block on client IPC, so they run away from the packet pump.
fn scan_friends(
    client: &Client,
    app_id: u32,
    request: FriendScan,
    shutdown: &AtomicBool,
    lobbies: &mut HashMap<u64, FriendLobby>,
) -> Option<FriendScanResult> {
    lobbies.clear();
    let mut expired_invites = Vec::new();
    let friends = client.friends();
    let mut list = Vec::new();
    for f in friends.get_friends(FriendFlags::IMMEDIATE) {
        if shutdown.load(Ordering::Relaxed) {
            return None;
        }
        let id = f.id().raw();
        let state = f.state();
        let offline = matches!(state, FriendState::Offline | FriendState::Invisible);
        let invite = request.invited.get(&id).copied();
        if offline && let Some(lobby) = invite {
            // Their lobby is gone with them, so drop any now-dead invite they sent us;
            // they still appear in the list (as Offline) purely so we can invite them.
            expired_invites.push((id, lobby));
        }
        let game = f.game_played();
        let in_porthole = game.as_ref().is_some_and(|g| g.game.app_id().0 == app_id);
        // Only a friend actively hosting publishes "connect"; game_played().lobby is also set for plain
        // members and lingers in stale lobbies. A private lobby publishes no "connect", so fall back to
        // an invite they sent us.
        let joinable_lobby = in_porthole
            .then(|| f.rich_presence("connect"))
            .flatten()
            .as_deref()
            .and_then(parse_connect_lobby)
            .or(invite.filter(|_| !offline));
        // A friend in a lobby (member or host) has game_played().lobby set.
        let in_lobby = in_porthole && game.as_ref().is_some_and(|g| g.lobby.raw() != 0);
        let shared_game = in_porthole
            .then(|| f.rich_presence(GAME_KEY))
            .flatten()
            .map(|g| porthole_core::text::sanitize_name(&g))
            .filter(|g| !g.is_empty());
        let status = if offline {
            FriendStatus::Offline
        } else if joinable_lobby.is_some() {
            FriendStatus::Hosting
        } else if in_lobby {
            FriendStatus::InLobby
        } else if game.is_some() && !in_porthole {
            FriendStatus::InGame
        } else if matches!(state, FriendState::Away | FriendState::Snooze | FriendState::Busy) {
            FriendStatus::Away
        } else {
            FriendStatus::Online
        };
        let name = name_or_id(f.name(), id);
        let seen_lobby = joinable_lobby.or_else(|| in_lobby.then(|| game.as_ref().map(|g| g.lobby.raw())).flatten());
        // Not a member, so ask Steam to fetch the data (async, deduped); None until LobbyDataUpdate lands.
        let has_password = joinable_lobby.map(|l| {
            let lobby = LobbyId::from_raw(l);
            let mm = client.matchmaking();
            match mm.lobby_data(lobby, HASPW_KEY) {
                Some(v) => v == "1",
                None => {
                    mm.request_lobby_data(lobby);
                    false
                }
            }
        });
        // Send the avatar only the first time it is available; afterwards the
        // app keeps its own cached handle.
        let avatar = if request.avatars_sent.contains(&id) { None } else { f.small_avatar() };
        let presence_addons = in_porthole.then(|| f.rich_presence(ADDONS_KEY)).flatten();
        if let Some(lobby) = seen_lobby {
            lobbies.insert(id, FriendLobby { id: lobby, addons_from_lobby: presence_addons.is_none() });
        }
        list.push(FriendInfo {
            steam_id: id,
            name,
            status,
            joinable_lobby,
            game: shared_game,
            has_password,
            avatar,
            in_porthole: in_porthole && !offline,
            // A member's presence carries no addons; the lobby's data does.
            addons: presence_addons
                .or_else(|| seen_lobby.and_then(|l| client.matchmaking().lobby_data(LobbyId::from_raw(l), ADDONS_KEY)))
                .map(|a| porthole_core::text::sanitize_chat(&a))
                .unwrap_or_default(),
            players: seen_lobby.and_then(|l| lobby_players(client, LobbyId::from_raw(l))),
        });
    }
    list.sort_by_cached_key(|f| (friend_rank(f), f.name.to_lowercase()));
    let lobby_ids = Some(lobbies.values().map(|lobby| lobby.id).collect());
    Some(FriendScanResult { session: request.session, friends: list, expired_invites, lobby_ids })
}

fn refresh_friend_lobbies(client: &Client, friends: &mut [FriendInfo], lobbies: &HashMap<u64, FriendLobby>, request_data: bool) {
    let mm = client.matchmaking();
    let mut seen = HashMap::new();
    for friend in friends {
        friend.avatar = None;
        let Some(info) = lobbies.get(&friend.steam_id) else { continue };
        let (players, password, addons) = seen.entry(info.id).or_insert_with(|| {
            let lobby = LobbyId::from_raw(info.id);
            if request_data {
                mm.request_lobby_data(lobby);
            }
            (
                lobby_players(client, lobby),
                mm.lobby_data(lobby, HASPW_KEY).map(|value| value == "1"),
                mm.lobby_data(lobby, ADDONS_KEY).map(|value| porthole_core::text::sanitize_chat(&value)),
            )
        });
        friend.players = *players;
        if friend.joinable_lobby.is_some() {
            friend.has_password = *password;
        }
        if info.addons_from_lobby {
            friend.addons = addons.clone().unwrap_or_default();
        }
    }
}

/// A lobby's members, the host counted, and its limit. Host-published, so untrusted; capped at
/// what a Steam lobby can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Players {
    pub count: u32,
    pub limit: u32,
}

impl Players {
    pub fn parse(value: &str) -> Option<Self> {
        let (count, limit) = value.split_once('/')?;
        let count: u32 = count.trim().parse().ok()?;
        let limit: u32 = limit.trim().parse().ok()?;
        (limit > 0).then(|| Players {
            count: count.min(STEAM_MAX_LOBBY_MEMBERS),
            limit: limit.min(STEAM_MAX_LOBBY_MEMBERS),
        })
    }

    pub fn full(&self) -> bool {
        self.count >= self.limit
    }
}

impl std::fmt::Display for Players {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.count, self.limit)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SwapStage {
    Asking,
    Dialing,
    Switching,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub enum SteamStatus {
    /// `peer` None: there was no link to move.
    LinkSwap { peer: Option<u64>, stage: SwapStage },
    LobbyReady { lobby_id: u64, visibility: LobbyVisibility },
    /// While hosting: the connection to Steam went (false) or is back (true). The tunnel lives on
    /// either way, but nobody finds the lobby while it is gone.
    SteamLink(bool),
    VisibilityChanged(LobbyVisibility),
    LobbyList(Vec<LobbyBrowseEntry>),
    /// None: that lobby is gone, or not this host's.
    LobbyChecked { owner: u64, entry: Option<LobbyBrowseEntry> },
    OwnVersion(String),
    RelayPings(Vec<RelayPing>),
    /// Emitted only on change.
    RelayAvailable(bool),
    Error(String),
    Link(LinkStats),
    /// What the rate controller saw and did on one control tick, for the lab's --json log.
    Tick(TickStats),
    Member {
        steam_id: u64,
        name: String,
        present: bool,
        is_owner: bool,
        is_you: bool,
        /// Badge, golden frame, golden name; each independently toggleable.
        supporter: bool,
        supporter_frame: bool,
        supporter_banner: bool,
        supporter_name: bool,
        supporter_since: Option<u64>,
        /// Which banner, avatar-frame, name and badge design; 0 = the first.
        banner_style: u8,
        frame_style: u8,
        name_style: u8,
        badge_style: u32,
        /// The banner's tint, an index into the app's list; 0 = as drawn.
        banner_tint: u8,
        version: Option<String>,
        relays: RelayPolicy,
        addons: String,
        avatar: Option<Vec<u8>>,
    },
    Chat { steam_id: u64, name: String, text: String },
    /// `reason` is a stable token ("banned" / "friends only" / "invite only").
    /// `friend`: a Steam friend of ours, whose failed join the host will want to know about.
    PeerRefused { id: u64, name: String, reason: String, friend: bool },
    /// Member side: a Steam friend of ours is in the Steam lobby and not in the session yet.
    FriendInLobby(u64),
    Ticket { for_id: u64, bytes: Vec<u8> },
    TicketResult { member: u64, ok: bool },
    /// (member, us to them, them to host), best first; None where a ping location is missing.
    RelayRanking { host: u64, direct_ms: Option<i32>, ranked: Vec<(u64, i32, i32)> },
    MembersMayInvite(bool),
    LobbyAddons(String),
    Friends(Vec<FriendInfo>),
    JoinRequested { lobby_id: u64, host_id: u64 },
    Presets(String),
    /// Sent once per start, so the app knows the cloud was read even when it holds nothing.
    CloudSettings(Option<String>),
    /// Only ever reports a flip to owned.
    DlcOwnership { supporter: bool, since: Option<u64>, halloween: bool, neon: bool, winter: bool },
    /// Our own avatar (RGBA), at start and again whenever Steam loads a fresh image for us.
    OwnAvatar(Option<Vec<u8>>),
    /// Answer to LookUpAvatars.
    MemberAvatar { steam_id: u64, avatar: Vec<u8> },
    /// Persisted to seed the next launch, so a join burst flushes at the right rate.
    SettledRate(i32),
}

#[derive(Debug, Clone)]
pub enum SteamCommand {
    Host { visibility: LobbyVisibility, max_peers: u32, game: Option<String> },
    /// Live, no recreation; members already in are unaffected.
    SetVisibility(LobbyVisibility),
    /// The whole lobby, host included; members already in stay when it drops below their count.
    SetMaxPlayers(u32),
    Join { lobby_id: u64, show_game: bool },
    DirectConnect { steam_id: u64, show_game: bool },
    /// Ignored outside a session or when that link already exists.
    ConnectMember(u64),
    SetSessionMembers(Vec<u64>),
    /// Cancelled when the session ends.
    MakeTicket { host: u64 },
    ValidateTicket { member: u64, ticket: Vec<u8> },
    /// From published ping locations.
    RankRelays { host: u64, candidates: Vec<u64> },
    /// A Steam invite only reaches the host's own friends; a member's invite goes this way.
    Allow(u64),
    /// A member's invite: a pass of its own, which never lifts the host's revoke.
    AllowFromMember(u64),
    /// Takes back only the member's pass; the host's own choices stand.
    WithdrawMemberInvite(u64),
    SetMembersMayInvite(bool),
    /// Host: whether game-server (anonymous) logins may connect at all.
    SetAllowAnonymous(bool),
    SetLobbyAddons(String),
    SetRelayPolicy(RelayPolicy),
    SetTestUnreachable(bool),
    /// Test: what the host says on the current link is thrown away, as a route gone silent.
    /// First flag: nothing the host says on the first link is heard. Second: nothing reliable
    /// is sent to anyone.
    TestDeafen(bool, bool),
    /// Test: a second link to the host is dialed although the first one answers.
    TestStandby,
    /// As the core's request after ten seconds of a direct route that carries no data.
    TestRelayRedial,
    SetMyAddons(String),
    /// Members the app has no avatar for; each is reported once Steam has it (MemberAvatar).
    LookUpAvatars(Vec<u64>),
    SetGame(Option<String>),
    /// For a headless host, which has no lobby data to carry it.
    SetPeerGame(Option<String>),
    /// Member side: the lobby the host says it has now, 0 for none.
    HostLobby(u64),
    StopSession,
    Chat(String),
    Ban(u64),
    Unban(u64),
    Invite(u64),
    Uninvite(u64),
    /// 0 clears; None hides the "since" variant.
    SetSupporterCosmetics { flags: u8, since: Option<u64>, banner: u8, frame: u8, name: u8, badge: u32, tint: u8 },
    /// The pump only lists a PUBLIC lobby, clearing the listing otherwise.
    SetBrowserListing { show: bool, description: String, has_password: bool },
    QueryLobbyList,
    /// (owner, last lobby id) of starred hosts the list lacks; each gets a LobbyChecked.
    CheckLobbies(Vec<(u64, u64)>),
    SavePresets(String),
    SaveSettings(String),
    /// Steam's floating keyboard beside a text field (window pixels), on a Deck or in Big Picture only.
    ShowKeyboard { x: i32, y: i32, width: i32, height: i32 },
    SetRelayMode(RelayMode),
    SetConnectionRoute(RelayMode, crate::ice::IceConfig),
    /// Effective on the next connection: a live session must reconnect to re-route.
    SetRelayCluster(Option<String>),
    /// Applied on the next control tick (~1.5s), no reconnect.
    SetUploadLimit(u32),
    SetGroupPackets(bool),
    /// Effective on the next connection or listen socket; a live session keeps its value.
    SetConnectionTimeout(i32),
    /// Reconnect so relay mode, relay cluster and timeout changes take effect; see Pump::redial.
    Redial,
    /// So the picker shows pings without a second Steam client.
    QueryRelayPings,
    /// A cheap local call; no-op once owned.
    RecheckSupporter,
}

#[derive(Debug, Clone)]
pub struct LinkStats {
    pub peer: u64,
    pub ping_ms: i32,
    pub jitter_ms: f32,
    /// DOWN direction; 1.0 - quality is our incoming loss fraction.
    pub quality: f32,
    pub quality_remote: f32,
    pub out_bytes_per_sec: f32,
    pub in_bytes_per_sec: f32,
    pub send_rate_bytes_per_sec: i32,
    pub pending_reliable: i32,
    pub target_rate_bytes_per_sec: i32,
    /// Relayed/direct is not meaningful until this is false.
    pub connecting: bool,
    pub relayed: bool,
    pub relay_location: Option<String>,
    pub relay_ping_ms: i32,
    /// Ours and the one nearest the peer; 0 for none. Raw so a link report stays small.
    pub relay_pop: u32,
    pub remote_pop: u32,
    /// Datagrams our own queue bound refused for this peer since it connected; not wire loss.
    pub dgram_drops: u64,
    /// LAN frames the parking bound refused for this peer since it connected; not wire loss.
    pub frame_drops: u64,
    pub pending_unreliable: i32,
}

#[derive(Debug, Clone)]
pub struct TickStats {
    pub relayed: bool,
    pub out_bytes_per_sec: f32,
    /// Our send at the moment the worst peer's report measured, and what it received, when it reported.
    pub report: Option<(f32, f32)>,
    /// Our own send now, payload bytes per second, beside the library's wire figure above.
    pub sent_now: f32,
    /// Fraction of our send the worst peer received, the controller's loss signal.
    pub remote_received: f32,
    pub excess_ms: f32,
    pub rate: i32,
    pub budget: Option<f32>,
}

#[derive(Debug, thiserror::Error)]
pub enum SteamTransportError {
    #[error("steam init failed: {0} (is Steam running and logged in?)")]
    Init(String),
    /// Kept distinct from Init so the GUI can prompt to report it next launch: a handled failure
    /// leaves no crash report, so this is exactly the case we would stay blind to.
    #[error(
        "Steam did not provide the {0} interface (client out of date or not fully started); \
         make sure Steam is running, signed in and updated, then try again. If Steam says it is \
         up to date, its self-update is probably blocked and reinstalling Steam fixes it"
    )]
    InterfaceMissing(String),
    #[error("steam setup failed: {0}")]
    Setup(String),
}

pub struct SteamTransport {
    pub sender: Arc<SteamSender>,
    pub own_steam_id: u64,
    pub own_name: String,
    pub own_version: String,
    pub own_language: String,
    pub own_avatar: Option<Vec<u8>>,
    pub owns_supporter: bool,
    pub supporter_since: Option<u64>,
    pub owns_halloween: bool,
    pub owns_neon: bool,
    pub owns_winter: bool,
    events: Option<mpsc::Receiver<TransportEvent>>,
    status: Option<mpsc::Receiver<SteamStatus>>,
    commands: mpsc::UnboundedSender<SteamCommand>,
    shutdown: Arc<AtomicBool>,
    pump: Option<PumpDone>,
}

fn supporter_purchase_time() -> Option<u64> {
    let secs = crate::apps::Apps::find().map_or(0, |apps| apps.earliest_purchase_unix_time(SUPPORTER_DLC));
    (secs != 0).then(|| u64::from(secs))
}

fn owns_now(dlc: u32) -> bool {
    crate::apps::Apps::find().is_some_and(|apps| apps.is_subscribed_app(dlc))
}

/// One Steam client for a process that starts transport after transport: the command-line
/// joiner makes a new one for every redirect and every retry of a lost host. Shutting Steam's
/// library down and starting it again in one process crashed inside steamclient now and then.
static KEPT_CLIENT: Mutex<Option<Client>> = Mutex::new(None);
static KEEP_CLIENT: AtomicBool = AtomicBool::new(false);

/// From here on the first client started is kept for the transports after it, until `shut_down`.
pub fn keep_client() {
    KEEP_CLIENT.store(true, Ordering::SeqCst);
}

/// Ends the kept client: before the process exits, or before an accountless login takes over.
pub fn shut_down() {
    KEEP_CLIENT.store(false, Ordering::SeqCst);
    KEPT_CLIENT.lock().unwrap_or_else(|e| e.into_inner()).take();
}

pub fn client_kept() -> bool {
    KEPT_CLIENT.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

fn steam_client(app_id: u32) -> Result<Client, SteamTransportError> {
    let mut kept = KEPT_CLIENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(client) = kept.as_ref() {
        return Ok(client.clone());
    }
    let client = Client::init_app(app_id).map_err(|e| SteamTransportError::Init(e.to_string()))?;
    crate::input::start(&client);
    if KEEP_CLIENT.load(Ordering::SeqCst) {
        *kept = Some(client.clone());
    }
    Ok(client)
}

impl SteamTransport {
    pub fn start(cfg: SteamConfig) -> Result<SteamTransport, SteamTransportError> {
        Self::start_for_account(cfg, |_| None)
    }

    pub fn start_for_account(mut cfg: SteamConfig, route_for: impl FnOnce(u64) -> Option<(RelayMode, crate::ice::IceConfig)>) -> Result<SteamTransport, SteamTransportError> {
        set_steam_app_env(cfg.app_id);
        let init_guard = init_lock();
        let client = steam_client(cfg.app_id)?;
        // init_app can report success while the client isn't serving interfaces yet; touching one would
        // crash inside steam_api64.dll.
        if let Err(iface) = steam_interfaces_ready() {
            return Err(SteamTransportError::InterfaceMissing(iface.to_string()));
        }
        let own_steam_id = client.user().steam_id().raw();
        if let Some((relay, ice)) = route_for(own_steam_id) {
            cfg.relay_mode = relay;
            cfg.ice = ice;
        }
        cfg.ice.validate()?;
        let apps = crate::apps::Apps::find()
            .ok_or_else(|| SteamTransportError::InterfaceMissing("STEAMAPPS_INTERFACE_VERSION009 (nor 008)".into()))?;
        if apps.fallback() {
            eprintln!("porthole: Steam withheld ISteamApps 009, using 008");
        }
        client.networking_utils().init_relay_network_access();
        steam_net_log();
        drop(init_guard);
        // Relay cluster override: the PORTHOLE_FORCE_RELAY env var wins (a debug/power-user
        // escape hatch, logged), otherwise the persisted setting. Empty/None = automatic.
        match std::env::var("PORTHOLE_FORCE_RELAY").ok().map(|s| s.trim().to_owned()) {
            Some(code) if !code.is_empty() => {
                set_force_relay_cluster(Some(&code));
                eprintln!("porthole: PORTHOLE_FORCE_RELAY forcing relay cluster '{code}'");
            }
            _ => set_force_relay_cluster(cfg.force_relay_cluster.as_deref()),
        }
        let own_name = client.friends().name();
        let own_language = client.utils().ui_language();
        let own_avatar = client.friends().get_friend(SteamId::from_raw(own_steam_id)).small_avatar();
        let owns_supporter = apps.is_subscribed_app(SUPPORTER_DLC);
        let supporter_since = owns_supporter.then(supporter_purchase_time).flatten();
        let owns_halloween = apps.is_subscribed_app(HALLOWEEN_DLC);
        let owns_neon = apps.is_subscribed_app(NEON_DLC);
        let owns_winter = apps.is_subscribed_app(WINTER_DLC);

        let shared = Shared::new(cfg.group_packets);
        let (events_tx, events_rx) = mpsc::channel(4096);
        let (status_tx, status_rx) = mpsc::channel(256);
        let (commands_tx, commands_rx) = mpsc::unbounded_channel();
        let shutdown = Arc::new(AtomicBool::new(false));

        // Learns the relay's per-connection budget (rate::PeerRate), seeded from last session's settled rate.
        let budget = crate::rate::PeerRate::with_seed(cfg.send_rate_min, cfg.send_rate_max, cfg.seed_rate);
        let initial_rate = budget.rate();
        let cfg = cfg;
        crate::rate::apply_global_rate(initial_rate);
        // Branch-decorated ("2.0.0-beta"), used everywhere, so two beta branches of one base version
        // read as different.
        let own_version = match apps.current_beta_name() {
            Some(b) if !b.is_empty() && b != "default" => format!("{OWN_VERSION}-{b}"),
            _ => OWN_VERSION.to_string(),
        };
        let pump = Pump {
            client,
            cfg,
            shared: shared.clone(),
            status: status_tx,
            commands: commands_rx,
            shutdown: shutdown.clone(),
            connected: HashSet::new(),
            conn_gen: HashMap::new(),
            next_conn_gen: 1,
            swaps: crate::swap::Swaps::default(),
            standby: crate::standby::Standby::default(),
            door: None,
            redial_next: Vec::new(),
            queue: EventQueue::new(events_tx, BACKLOG_CAP),
            last_relay_ok: None,
            relay_pings_pending: false,
            last_control: std::time::Instant::now(),
            census_at: std::time::Instant::now(),
            meter: crate::link::LinkMeter::new(),
            budget,
            last_applied_rate: initial_rate,
            per_conn_rate: HashMap::new(),
            lobby: None,
            members: HashMap::new(),
            member_versions: HashMap::new(),
            last_member_refresh: std::time::Instant::now(),
            member_refresh: VecDeque::new(),
            last_friends: std::time::Instant::now(),
            friends_dirty: true,
            friend_lobbies_asked: None,
            friend_lobbies_dirty: false,
            friend_lobby_ids: HashSet::new(),
            friends_sent: Vec::new(),
            avatars_sent: HashSet::new(),
            avatars_wanted: HashSet::new(),
            avatar_requests: HashSet::new(),
            member_avatars: HashMap::new(),
            background: None,
            hosting: false,
            steam_dropped: false,
            recreate_check_at: None,
            hosting_game: None,
            tunnel_game: None,
            host_visibility: LobbyVisibility::Public,
            browse_show: false,
            browse_desc: String::new(),
            browse_haspw: false,
            own_version: own_version.clone(),
            host_invited: HashSet::new(),
            member_invited: HashSet::new(),
            host_revoked: HashSet::new(),
            peer_show_game: true,
            joined_host: None,
            dial_since: None,
            ping_republish_in: PING_REPUBLISH_TICKS,
            members_may_invite: false,
            allow_anonymous: true,
            members_may_invite_seen: None,
            lobby_addons: String::new(),
            lobby_addons_seen: None,
            relay_policy: RelayPolicy::default(),
            session_members: HashSet::new(),
            test_unreachable: false,
            test_unreachable_host: None,
            own_addons: String::new(),
            own_tickets: HashMap::new(),
            auth_sessions: HashSet::new(),
            pending_direct: None,
            lobby_join_deadline: None,
            lobby_followed: std::time::Instant::now(),
            lobby_vouched: HashSet::new(),
            host_lobby: None,
            announce_back: false,
            session: 0,
            pending_lobby_resolve: None,
            lobby_checks: HashMap::new(),
            invited: HashMap::new(),
            join_hops: 0,
            create_pending: None,
            had_lobby: false,
            host_capacity: 0,
            broadcast_flags: 0,
            broadcast_since: None,
            broadcast_styles: (0, 0, 0, 0, 0),
            owns_supporter,
            owns_halloween,
            owns_neon,
            owns_winter,
        };
        let handle = run_pump(move || pump.run()).map_err(|e| SteamTransportError::Setup(e.to_string()))?;

        Ok(SteamTransport {
            sender: Arc::new(SteamSender { shared }),
            events: Some(events_rx),
            status: Some(status_rx),
            commands: commands_tx,
            own_steam_id,
            own_name,
            own_version,
            own_language,
            own_avatar,
            owns_supporter,
            supporter_since,
            owns_halloween,
            owns_neon,
            owns_winter,
            shutdown,
            pump: Some(handle),
        })
    }

    pub fn take_events(&mut self) -> mpsc::Receiver<TransportEvent> {
        self.events.take().expect("events receiver already taken")
    }

    pub fn take_status(&mut self) -> mpsc::Receiver<SteamStatus> {
        self.status.take().expect("status receiver already taken")
    }

    pub fn command(&self, cmd: SteamCommand) {
        let _ = self.commands.send(cmd);
    }

    /// The mesh's admission rule runs on the controller thread and checks tickets through this.
    pub fn command_sender(&self) -> mpsc::UnboundedSender<SteamCommand> {
        self.commands.clone()
    }
}

impl Drop for SteamTransport {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(pump) = self.pump.take() {
            pump.wait();
        }
    }
}

pub(crate) struct Shared {
    pub(crate) conns: Mutex<HashMap<PeerId, steamworks::networking_sockets::NetConnection>>,
    pub(crate) writable: Arc<Notify>,
    /// With the reason the close carries.
    pub(crate) to_disconnect: Mutex<Vec<(PeerId, &'static str)>>,
    pub(crate) relay_redials: Mutex<Vec<PeerId>>,
    pub(crate) standby_asks: Mutex<Vec<PeerId>>,
    pub(crate) banned: Mutex<HashSet<PeerId>>,
    /// Members the host's core let in this session; see TransportSender::remember_member.
    pub(crate) remembered: Mutex<HashSet<PeerId>>,
    /// Live "Group packets" toggle read on every reliable send; see [`SteamConfig::group_packets`].
    pub(crate) group_packets: AtomicBool,
    /// Readable off the pump thread: the host's mesh admits a relayed member only if the lobby gate let them in.
    pub(crate) lobby_members: Mutex<HashSet<PeerId>>,
    /// Written by set_send_cap off the pump thread, read each control tick. No entry = uncapped.
    pub(crate) send_caps: Mutex<HashMap<PeerId, u32>>,
    /// Each peer's last receive report (packets and bytes per second it gets from us, its loss
    /// figure, packets per second it sends us) and when it came.
    pub(crate) peer_in_pps: Mutex<HashMap<PeerId, (u32, u32, f32, u32, std::time::Instant)>>,
    /// The rate every connection is paced at right now, for the datagram queue bound.
    pub(crate) paced_rate: std::sync::atomic::AtomicI32,
    /// Each connected peer's actual send rate: `paced_rate`, unless a download cap from that peer
    /// (apply_send_caps) pins its connection lower. Lane and datagram queue bounds key off this,
    /// not `paced_rate`, or a capped connection's queue would be sized for a rate it never gets.
    /// Written by apply_send_caps off the pump thread. Locked after `conns`.
    pub(crate) peer_rate: Mutex<HashMap<PeerId, i32>>,
    /// Each peer's ping, ms, as of the last control tick.
    pub(crate) peer_ping: Mutex<HashMap<PeerId, i32>>,
    /// Datagrams that bound refused, per peer: our own drops, apart from the wire's.
    pub(crate) dgram_drops: Mutex<HashMap<PeerId, u64>>,
    /// LAN flows seen lately, for the lane choice.
    pub(crate) flows: Mutex<HashMap<u32, Flow>>,
    /// LAN frames waiting for room on their lane, per peer and lane. Locked after `conns`.
    pub(crate) parked: Mutex<HashMap<(PeerId, u16), Parked>>,
    pub(crate) frame_drops: Mutex<HashMap<PeerId, u64>>,
    /// Bytes, estimated packets and reliable bytes handed to each peer's connection so far. On a
    /// direct route GNS counts almost none of what it sends (its own totals and rates stay near
    /// zero), so the meter falls back on these for our side of the link; the reliable bytes, less
    /// what GNS still holds, are what the peer has acknowledged.
    pub(crate) handed: Mutex<HashMap<PeerId, Handed>>,
    /// What each peer has not confirmed yet. Locked after `conns`, before `parked`.
    pub(crate) resume: Mutex<crate::resume::Links>,
}

impl Shared {
    pub(crate) fn new(group_packets: bool) -> Arc<Shared> {
        Arc::new(Shared {
            conns: Mutex::new(HashMap::new()),
            writable: Arc::new(Notify::new()),
            to_disconnect: Mutex::new(Vec::new()),
            relay_redials: Mutex::new(Vec::new()),
            standby_asks: Mutex::new(Vec::new()),
            banned: Mutex::new(HashSet::new()),
            remembered: Mutex::new(HashSet::new()),
            group_packets: AtomicBool::new(group_packets),
            lobby_members: Mutex::new(HashSet::new()),
            send_caps: Mutex::new(HashMap::new()),
            peer_in_pps: Mutex::new(HashMap::new()),
            paced_rate: std::sync::atomic::AtomicI32::new(RateController::START_RATE),
            peer_rate: Mutex::new(HashMap::new()),
            peer_ping: Mutex::new(HashMap::new()),
            dgram_drops: Mutex::new(HashMap::new()),
            flows: Mutex::new(HashMap::new()),
            parked: Mutex::new(HashMap::new()),
            frame_drops: Mutex::new(HashMap::new()),
            handed: Mutex::new(HashMap::new()),
            resume: Mutex::new(crate::resume::Links::default()),
        })
    }

    pub(crate) fn count_handed(&self, peer: PeerId, bytes: usize, reliable: bool) {
        let mut handed = self.handed.lock().unwrap_or_else(|e| e.into_inner());
        let entry = handed.entry(peer).or_default();
        entry.bytes += bytes as u64;
        entry.packets += bytes.div_ceil(PACKET_PAYLOAD).max(1) as u64;
        if reliable {
            entry.reliable += bytes as u64;
        }
    }

    /// Off flushes each reliable message (NO_NAGLE) for lowest ping at the cost of overhead.
    pub(crate) fn reliable_flags(&self) -> SendFlags {
        if self.group_packets.load(Ordering::Relaxed) { SendFlags::RELIABLE } else { SendFlags::RELIABLE_NO_NAGLE }
    }

    /// `peer`'s actual send rate right now: its own cap if one applies, else the global paced rate.
    pub(crate) fn rate_for(&self, peer: PeerId) -> i32 {
        self.peer_rate.lock().unwrap_or_else(|e| e.into_inner()).get(&peer).copied()
            .unwrap_or_else(|| self.paced_rate.load(Ordering::Relaxed))
    }

    /// Locks one map at a time, so the order against the send path never matters.
    pub(crate) fn census(&self) -> Vec<(&'static str, usize)> {
        fn len<T>(m: &Mutex<T>, f: impl Fn(&T) -> usize) -> usize {
            f(&m.lock().unwrap_or_else(|e| e.into_inner()))
        }
        vec![
            ("steam.connections", len(&self.conns, |m| m.len())),
            ("steam.flows", len(&self.flows, |m| m.len())),
            ("steam.parked_frames", len(&self.parked, |m| m.values().map(|p| p.frames.len()).sum())),
            ("steam.parked_bytes", len(&self.parked, |m| m.values().map(|p| p.bytes).sum())),
            ("steam.send_caps", len(&self.send_caps, |m| m.len())),
            ("steam.peer_reports", len(&self.peer_in_pps, |m| m.len())),
            ("steam.send_counts", len(&self.handed, |m| m.len())),
            ("steam.unconfirmed", self.resume.lock().unwrap_or_else(|e| e.into_inner()).tracked()),
            ("steam.drop_counters", len(&self.dgram_drops, |m| m.len()) + len(&self.frame_drops, |m| m.len())),
            ("steam.peer_rates", len(&self.peer_rate, |m| m.len())),
            ("steam.banned", len(&self.banned, |m| m.len())),
            ("steam.lobby_members", len(&self.lobby_members, |m| m.len())),
        ]
    }

    /// Sends the parked frames their lanes have room for now, oldest first, after the queue
    /// management's drops.
    pub(crate) fn flush_parked(&self) {
        let conns = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        let mut links = self.resume.lock().unwrap_or_else(|e| e.into_inner());
        let mut parked = self.parked.lock().unwrap_or_else(|e| e.into_inner());
        if parked.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let global = self.paced_rate.load(Ordering::Relaxed);
        let peer_rate = self.peer_rate.lock().unwrap_or_else(|e| e.into_inner());
        let flags = self.reliable_flags();
        let mut frame_drops = self.frame_drops.lock().unwrap_or_else(|e| e.into_inner());
        let pings = self.peer_ping.lock().unwrap_or_else(|e| e.into_inner()).clone();
        parked.retain(|(peer, lane), slot| {
            let Some(conn) = conns.get(peer) else { return false };
            let rtt = Duration::from_millis(pings.get(peer).copied().unwrap_or(0).max(0) as u64);
            let shed = slot.shed(now, *lane, rtt);
            if shed > 0 {
                *frame_drops.entry(*peer).or_default() += shed;
            }
            if links.paused(*peer) || links.mute {
                return true;
            }
            let Ok(lanes) = conn.lane_status(LANES) else { return true };
            let mut pending = lanes.get(*lane as usize).map_or(0, |l| l.pending_reliable());
            let paced = peer_rate.get(peer).copied().unwrap_or(global) as f32;
            let cap = lane_cap(*lane, paced);
            while let Some((_, frame)) = slot.frames.front() {
                if pending >= cap {
                    break;
                }
                match conn.send_message_on_lane(frame, flags, *lane) {
                    Ok(_) => {
                        self.count_handed(*peer, frame.len(), true);
                        links.record(*peer, *lane, frame, false);
                        pending += frame.len() as i32;
                        slot.bytes -= frame.len();
                        slot.frames.pop_front();
                    }
                    Err(SteamError::LimitExceeded | SteamError::Ignored) => break,
                    Err(_) => return false,
                }
            }
            !slot.frames.is_empty()
        });
    }
}

/// Touches GNS only on a change. A cap lifted mid-session hands that connection back to `base`
/// as it stands and doesn't re-track adaptive moves until the peer reconnects; never over the safe rate.
pub(crate) fn apply_send_caps(shared: &Shared, base: i32, last: &mut HashMap<PeerId, i32>) {
    let mut caps = shared.send_caps.lock().unwrap_or_else(|e| e.into_inner());
    let conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    // A host that runs for days sees thousands of players come and go; both ends resend the cap at the handshake.
    caps.retain(|peer, _| conns.contains_key(peer));
    shared.peer_in_pps.lock().unwrap_or_else(|e| e.into_inner()).retain(|peer, _| conns.contains_key(peer));
    shared.handed.lock().unwrap_or_else(|e| e.into_inner()).retain(|peer, _| conns.contains_key(peer));
    shared.dgram_drops.lock().unwrap_or_else(|e| e.into_inner()).retain(|peer, _| conns.contains_key(peer));
    shared.frame_drops.lock().unwrap_or_else(|e| e.into_inner()).retain(|peer, _| conns.contains_key(peer));
    last.retain(|peer, _| conns.contains_key(peer));
    let mut peer_rate = shared.peer_rate.lock().unwrap_or_else(|e| e.into_inner());
    peer_rate.retain(|peer, _| conns.contains_key(peer));
    for (peer, conn) in conns.iter() {
        let rate = match caps.get(peer).copied() {
            Some(kbps) if kbps > 0 => {
                let want = crate::rate::peer_send_rate(kbps, base);
                if last.get(peer) != Some(&want) {
                    conn.set_send_rate(want);
                    last.insert(*peer, want);
                }
                want
            }
            _ => {
                if last.remove(peer).is_some() {
                    conn.set_send_rate(base);
                }
                base
            }
        };
        peer_rate.insert(*peer, rate);
    }
}

pub struct SteamSender {
    pub(crate) shared: Arc<Shared>,
}

fn local_ping_location() -> Option<String> {
    unsafe {
        let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        let mut location: sys::SteamNetworkPingLocation_t = std::mem::zeroed();
        if sys::SteamAPI_ISteamNetworkingUtils_GetLocalPingLocation(utils, &mut location) < 0.0 {
            return None;
        }
        let mut buf = [0 as std::os::raw::c_char; 1024];
        sys::SteamAPI_ISteamNetworkingUtils_ConvertPingLocationToString(
            utils,
            &location,
            buf.as_mut_ptr(),
            buf.len() as i32,
        );
        let text = std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
        if text.is_empty() { None } else { Some(text) }
    }
}

/// Either string may be junk from another client; Steam's parser refuses it and this returns None.
fn estimate_ping(a: &str, b: &str) -> Option<i32> {
    let a = std::ffi::CString::new(a).ok()?;
    let b = std::ffi::CString::new(b).ok()?;
    unsafe {
        let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        let mut la: sys::SteamNetworkPingLocation_t = std::mem::zeroed();
        let mut lb: sys::SteamNetworkPingLocation_t = std::mem::zeroed();
        if !sys::SteamAPI_ISteamNetworkingUtils_ParsePingLocationString(utils, a.as_ptr(), &mut la)
            || !sys::SteamAPI_ISteamNetworkingUtils_ParsePingLocationString(utils, b.as_ptr(), &mut lb)
        {
            return None;
        }
        let ms = sys::SteamAPI_ISteamNetworkingUtils_EstimatePingTimeBetweenTwoLocations(utils, &la, &lb);
        (ms >= 0).then_some(ms)
    }
}

impl SteamSender {
    pub fn is_lobby_member(&self, peer: PeerId) -> bool {
        self.shared.lobby_members.lock().unwrap_or_else(|e| e.into_inner()).contains(&peer)
    }
}

impl SteamSender {
    fn count_drop(&self, peer: PeerId) {
        *self.shared.dgram_drops.lock().unwrap_or_else(|e| e.into_inner()).entry(peer).or_default() += 1;
    }

    fn count_frame_drop(&self, peer: PeerId) {
        *self.shared.frame_drops.lock().unwrap_or_else(|e| e.into_inner()).entry(peer).or_default() += 1;
    }
}

impl TransportSender for SteamSender {
    fn send(&self, peer: PeerId, data: Bytes, delivery: Delivery) -> Result<(), SendError> {
        self.send_on(peer, data, delivery, 0)
    }

    fn send_on(&self, peer: PeerId, data: Bytes, delivery: Delivery, stream: u32) -> Result<(), SendError> {
        let frame = delivery == Delivery::Reliable && stream & FRAME_STREAM != 0;
        // GNS Nagles every message for up to 5 ms unless told not to. A datagram or a LAN frame is
        // already one packet from its sender, so holding it only adds latency.
        let flags = match delivery {
            Delivery::Reliable if frame => SendFlags::RELIABLE_NO_NAGLE,
            Delivery::Reliable => self.shared.reliable_flags(),
            // The queue bound for datagrams is ours (DATAGRAM_QUEUE), tighter than NoDelay's ~200 ms.
            Delivery::Unreliable => SendFlags::UNRELIABLE_NO_NAGLE,
        };
        let flow = stream & !FRAME_STREAM;
        let (bulk, moved, urgent) = if frame {
            let mut flows = self.shared.flows.lock().unwrap_or_else(|e| e.into_inner());
            let bulk = classify(&mut flows, flow, data.len(), std::time::Instant::now());
            let urgent = addon_dgram_frame(&data).and_then(frame_tcp_data).is_some_and(|(seq, len)| resent(&mut flows, flow, seq, len));
            (bulk, flows.get(&flow).is_some_and(|f| f.moved), urgent)
        } else {
            (false, false, false)
        };
        let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
        let Some(conn) = conns.get(&peer) else {
            return Err(SendError::NotConnected);
        };
        // Keep a recoverable logical session alive without accepting bytes that
        // have not been queued. The pump and senders use conns -> resume order.
        let mut links = self.shared.resume.lock().unwrap_or_else(|e| e.into_inner());
        if links.recovering(peer) || links.awaiting(peer) {
            return Err(SendError::Backpressure);
        }
        let lanes = conn.lane_status(LANES).ok();
        let on_bulk = moved || (bulk && {
            let quick = lane_for(delivery, stream, false);
            let drained = lanes.as_ref().and_then(|l| l.get(quick as usize)).is_none_or(|l| l.pending_reliable() == 0)
                && self.shared.parked.lock().unwrap_or_else(|e| e.into_inner()).get(&(peer, quick)).is_none_or(|p| p.frames.is_empty());
            if drained && let Some(f) = self.shared.flows.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&flow) {
                f.moved = true;
            }
            drained
        });
        let lane = lane_for(delivery, stream, on_bulk && !urgent);
        let queued = lanes.as_ref().and_then(|l| l.get(lane as usize)).map(|l| (l.pending_reliable(), l.pending_unreliable()));
        match delivery {
            Delivery::Reliable => {
                let paced = self.shared.rate_for(peer) as f32;
                // Behind the messages a moved link sends again.
                let full = queued.is_some_and(|(r, _)| r >= lane_cap(lane, paced)) || links.paused(peer);
                if frame {
                    let mut parked = self.shared.parked.lock().unwrap_or_else(|e| e.into_inner());
                    let slot = parked.entry((peer, lane)).or_default();
                    if full || !slot.frames.is_empty() {
                        if urgent {
                            // First in line, but inside the same bound: the frame's bytes come from a member.
                            while slot.bytes + data.len() > PARK_BYTES {
                                let Some((_, newest)) = slot.frames.pop_back() else { break };
                                slot.bytes -= newest.len();
                                self.count_frame_drop(peer);
                            }
                            if slot.bytes + data.len() > PARK_BYTES {
                                self.count_frame_drop(peer);
                                return Err(SendError::Backpressure);
                            }
                            slot.bytes += data.len();
                            slot.frames.push_front((std::time::Instant::now(), data));
                            return Ok(());
                        }
                        if slot.bytes + data.len() > PARK_BYTES {
                            self.count_frame_drop(peer);
                            return Err(SendError::Backpressure);
                        }
                        slot.bytes += data.len();
                        slot.frames.push_back((std::time::Instant::now(), data));
                        return Ok(());
                    }
                } else if full {
                    return Err(SendError::Backpressure);
                }
            }
            Delivery::Unreliable => {
                let bound = (self.shared.rate_for(peer) as f32 * DATAGRAM_QUEUE) as i32;
                if queued.is_some_and(|(_, u)| u >= bound.max(4096)) {
                    self.count_drop(peer);
                    return Err(SendError::Backpressure);
                }
            }
        }
        if delivery == Delivery::Reliable && links.mute {
            links.record(peer, lane, &data, !frame);
            return Ok(());
        }
        match conn.send_message_on_lane(&data, flags, lane) {
            Ok(_) => {
                self.shared.count_handed(peer, data.len(), delivery == Delivery::Reliable);
                if delivery == Delivery::Reliable {
                    links.record(peer, lane, &data, !frame);
                }
                Ok(())
            }
            // Ignored = a NoDelay unreliable drop; treat it as backpressure (the
            // caller drops the packet), never as a closed connection.
            Err(SteamError::LimitExceeded | SteamError::Ignored) => {
                if delivery == Delivery::Unreliable {
                    self.count_drop(peer);
                }
                Err(SendError::Backpressure)
            }
            Err(SteamError::NoConnection | SteamError::InvalidState) => {
                // A sender can observe the terminal SDK state before the pump's
                // callback. Bind recovery to this exact handle, so a concurrent
                // handoff cannot transfer the old failure to its new generation.
                let info = conn.info().ok();
                let network_failure = info.as_ref().and_then(|i| i.end_reason())
                    .is_none_or(|end| end_reason_text(end) == "connection problem");
                let generation = info.as_ref().map(|i| i.user_data())
                    .filter(|id| *id >= 0)
                    .or_else(|| conn.connection_user_data().ok().filter(|id| *id >= 0));
                if network_failure && generation.is_some_and(|id| links.suspend_on_send_error(peer, id)) {
                    Err(SendError::Backpressure)
                } else {
                    Err(SendError::NotConnected)
                }
            }
            Err(_) => Err(SendError::Closed),
        }
    }

    fn writable(&self, _peer: PeerId) -> Arc<Notify> {
        self.shared.writable.clone()
    }

    fn disconnect(&self, peer: PeerId) {
        self.shared.to_disconnect.lock().unwrap_or_else(|e| e.into_inner()).push((peer, "disconnected"));
    }

    fn refuse(&self, peer: PeerId, why: &'static str) {
        self.shared.to_disconnect.lock().unwrap_or_else(|e| e.into_inner()).push((peer, why));
    }

    fn redial_relayed(&self, peer: PeerId) {
        self.shared.relay_redials.lock().unwrap_or_else(|e| e.into_inner()).push(peer);
    }

    fn standby(&self, peer: PeerId) {
        self.shared.standby_asks.lock().unwrap_or_else(|e| e.into_inner()).push(peer);
    }

    fn moves_keep_streams(&self, peer: PeerId) -> bool {
        self.shared.resume_can_go_on(peer)
    }

    fn remember_member(&self, peer: PeerId, keep: bool) {
        let mut remembered = self.shared.remembered.lock().unwrap_or_else(|e| e.into_inner());
        if keep {
            remembered.insert(peer);
        } else {
            remembered.remove(&peer);
        }
    }

    fn set_send_cap(&self, peer: PeerId, kbps: u32) {
        let mut caps = self.shared.send_caps.lock().unwrap_or_else(|e| e.into_inner());
        if kbps == 0 {
            caps.remove(&peer);
        } else {
            caps.insert(peer, kbps);
        }
    }

    fn lanes(&self) -> usize {
        LANES
    }

    fn send_on_lane(&self, peer: PeerId, data: Bytes, lane: usize) -> Result<(), SendError> {
        let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
        let conn = conns.get(&peer).ok_or(SendError::NotConnected)?;
        let mut links = self.shared.resume.lock().unwrap_or_else(|e| e.into_inner());
        if links.paused(peer) {
            return Err(SendError::Backpressure);
        }
        // Behind the messages a moved link sends again, in its turn.
        if !links.mute {
            if let Err(error) = conn.send_message_on_lane(&data, SendFlags::RELIABLE_NO_NAGLE, lane as u16) {
                if matches!(error, SteamError::NoConnection | SteamError::InvalidState) {
                    let info = conn.info().ok();
                    let network_failure = info.as_ref().and_then(|i| i.end_reason())
                        .is_none_or(|end| end_reason_text(end) == "connection problem");
                    let generation = info.as_ref().map(|i| i.user_data())
                        .filter(|id| *id >= 0)
                        .or_else(|| conn.connection_user_data().ok().filter(|id| *id >= 0));
                    return Err(if network_failure
                        && generation.is_some_and(|id| links.suspend_on_send_error(peer, id))
                    { SendError::Backpressure } else { SendError::NotConnected });
                }
                return Err(SendError::Backpressure);
            }
            self.shared.count_handed(peer, data.len(), true);
        }
        links.record(peer, lane as u16, &data, true);
        Ok(())
    }

    fn peer_received(&self, peer: PeerId, packets_per_sec: u32, bytes_per_sec: u32, quality: f32, out_packets_per_sec: u32) {
        let now = std::time::Instant::now();
        self.shared
            .peer_in_pps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(peer, (packets_per_sec, bytes_per_sec, quality, out_packets_per_sec, now));
    }
}

enum LobbyEvent {
    Created(Result<LobbyId, SteamError>),
    Joined(Result<LobbyId, ChatRoomEnterResponse>),
    /// Steam's own word on a host's lobby after its connection to Steam came back.
    Verified(LobbyId, Result<LobbyId, ChatRoomEnterResponse>),
}

/// Never blocks the pump. At `cap` the pump stops draining GNS, which flow-controls reliable
/// senders instead of buffering without bound.
pub(crate) struct EventQueue {
    backlog: VecDeque<TransportEvent>,
    tx: mpsc::Sender<TransportEvent>,
    cap: usize,
}

impl EventQueue {
    pub(crate) fn new(tx: mpsc::Sender<TransportEvent>, cap: usize) -> Self {
        Self { backlog: VecDeque::new(), tx, cap }
    }

    pub(crate) fn backlog_len(&self) -> usize {
        self.backlog.len()
    }

    pub(crate) fn emit(&mut self, ev: TransportEvent) {
        self.backlog.push_back(ev);
    }

    pub(crate) fn can_receive(&self) -> bool {
        self.backlog.len() < self.cap
    }

    #[cfg(test)]
    fn pending(&self) -> usize {
        self.backlog.len()
    }

    pub(crate) fn flush(&mut self) -> bool {
        while let Some(ev) = self.backlog.pop_front() {
            match self.tx.try_send(ev) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(ev)) => {
                    self.backlog.push_front(ev);
                    return true;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => return false,
            }
        }
        true
    }
}

pub(crate) fn connection_options(cfg: &SteamConfig) -> Vec<NetworkingConfigEntry> {
    // Send rate is controlled globally at runtime (see control_tick), not
    // per connection, so it is not set here.
    let mut options = vec![
        NetworkingConfigEntry::new_int32(
            NetworkingConfigValue::SendBufferSize,
            cfg.send_buffer_bytes,
        ),
        // Past these GNS drops a message it has already acknowledged, without a word, so an app
        // that is slow to drain gets room for seconds of data, not its default one megabyte.
        NetworkingConfigEntry::new_int32(NetworkingConfigValue::RecvBufferSize, RECV_BUFFER_BYTES),
        NetworkingConfigEntry::new_int32(NetworkingConfigValue::RecvBufferMessages, RECV_BUFFER_MESSAGES),
        // GNS retries reliable data this long before declaring the link dead, so a blip recovers on its own.
        NetworkingConfigEntry::new_int32(
            NetworkingConfigValue::TimeoutConnected,
            cfg.timeout_connected_ms,
        ),
    ];
    cfg.ice.add_options(&mut options);
    for (value, arg) in route_options(cfg.relay_mode, cfg.ice.mode) {
        if let Some(arg) = arg {
            options.push(NetworkingConfigEntry::new_int32(value, arg));
        }
    }
    options
}

/// For a host whose direct route went quiet: relays only, whatever the relay mode.
pub(crate) fn relayed_options(cfg: &SteamConfig) -> Vec<NetworkingConfigEntry> {
    connection_options(&SteamConfig { relay_mode: RelayMode::ForceRelay, ..cfg.clone() })
}

pub(crate) fn direct_options(cfg: &SteamConfig) -> Vec<NetworkingConfigEntry> {
    let relay_mode = if cfg.relay_mode == RelayMode::PreferDirect { RelayMode::PreferDirect } else { RelayMode::Default };
    connection_options(&SteamConfig { relay_mode, ..cfg.clone() })
}

fn door_mode(mode: RelayMode) -> RelayMode {
    if mode == RelayMode::ForceRelay { RelayMode::ForceRelay } else { RelayMode::Default }
}

pub(crate) fn open_door(sockets: &NetworkingSockets, cfg: &SteamConfig) -> Option<ListenSocket> {
    let options = connection_options(&SteamConfig { relay_mode: door_mode(cfg.relay_mode), ..cfg.clone() });
    sockets.create_listen_socket_p2p(DIRECT_DOOR, options).ok()
}

pub(crate) fn retune_door(socket: &ListenSocket, cfg: &SteamConfig) -> bool {
    retune_listen(socket, &SteamConfig { relay_mode: door_mode(cfg.relay_mode), ..cfg.clone() })
}

#[derive(Debug, PartialEq)]
pub(crate) struct DialPlan {
    pub(crate) port: i32,
    pub(crate) direct: bool,
}

/// Where a dial to the host goes. Direct is switched off outright, never weighed against the
/// relays: with a penalty each end picked its own sending route, and a link could be direct one
/// way and relayed the other.
pub(crate) fn dial_plan(mode: RelayMode, relay_only: bool, by_door: bool) -> DialPlan {
    if relay_only || mode == RelayMode::ForceRelay {
        DialPlan { port: VIRTUAL_PORT, direct: false }
    } else if by_door {
        DialPlan { port: DIRECT_DOOR, direct: true }
    } else {
        DialPlan { port: VIRTUAL_PORT, direct: mode != RelayMode::PreferRelay }
    }
}

/// Only the link to the host watches for a direct route that carries keepalives and no data, so a
/// link to another member is relayed.
pub(crate) fn dial_to(cfg: &SteamConfig, host: Option<PeerId>, peer: PeerId) -> (i32, Vec<NetworkingConfigEntry>) {
    if host.is_some_and(|h| h != peer) {
        return (VIRTUAL_PORT, relayed_options(cfg));
    }
    let plan = dial_plan(cfg.relay_mode, relay_only_to(host), host == Some(peer) && by_door(peer));
    (plan.port, if plan.direct { direct_options(cfg) } else { relayed_options(cfg) })
}

/// The host that gave a link only at its direct door; its later dials start there.
static DOOR_HOST: Mutex<Option<PeerId>> = Mutex::new(None);

pub(crate) fn by_door(host: PeerId) -> bool {
    *DOOR_HOST.lock().unwrap_or_else(|e| e.into_inner()) == Some(host)
}

/// False when the door was tried already, or direct is off for this host. With the relays out of
/// reach, direct is the only way left, so a relay-only host gets the door again.
pub(crate) fn fall_back_to_door(mode: RelayMode, host: PeerId, relays_reachable: Option<bool>) -> bool {
    if relays_reachable == Some(false) && relay_only_to(Some(host)) {
        eprintln!("porthole: the relays cannot be reached, host {host} may take a direct route again");
        forget_relay_only();
    }
    mode != RelayMode::ForceRelay && !relay_only_to(Some(host)) && DOOR_HOST.lock().unwrap_or_else(|e| e.into_inner()).replace(host) != Some(host)
}

pub(crate) fn forget_door() {
    *DOOR_HOST.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The host whose direct route half-died, and when. Process-wide, so the app's own reconnect (a new
/// session, in anonymous mode a new pump) dials it through relays too; another host's, a relay mode
/// the user picks, or RELAY_ONLY_FOR running out ends it.
static RELAY_ONLY_HOST: Mutex<Option<(PeerId, std::time::Instant)>> = Mutex::new(None);

/// One bad spell should not cost the ping of a direct route for the rest of the run: after this a
/// new link may go direct again, with the same checks watching it.
const RELAY_ONLY_FOR: Duration = Duration::from_secs(30 * 60);

pub(crate) fn relay_only_to(host: Option<PeerId>) -> bool {
    let Some(host) = host else { return false };
    let mut mark = RELAY_ONLY_HOST.lock().unwrap_or_else(|e| e.into_inner());
    match *mark {
        Some((marked, since)) if marked == host && since.elapsed() >= RELAY_ONLY_FOR => {
            eprintln!("porthole: host {host} may take a direct route again ({} min on relays only)", RELAY_ONLY_FOR.as_secs() / 60);
            *mark = None;
            false
        }
        Some((marked, _)) => marked == host,
        None => false,
    }
}

/// False when the host was marked already: a link to it redials once.
pub(crate) fn mark_relay_only(host: PeerId) -> bool {
    if relay_only_to(Some(host)) {
        return false;
    }
    *RELAY_ONLY_HOST.lock().unwrap_or_else(|e| e.into_inner()) = Some((host, std::time::Instant::now()));
    true
}

pub(crate) fn forget_relay_only() {
    *RELAY_ONLY_HOST.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

type PumpJob = Box<dyn FnOnce() + Send>;

/// Pump threads between sessions, each waiting for its next one.
static PARKED_PUMPS: Mutex<Vec<std::sync::mpsc::Sender<PumpJob>>> = Mutex::new(Vec::new());

/// Runs a session's pump on a parked pump thread, or on a new one that parks after it. Steam keeps
/// about 80 KB for every thread that calls into it (its call buffer, set up on the first call) and
/// never frees it when the thread ends: with a thread per session, each host and join cost that.
pub(crate) fn run_pump(pump: impl FnOnce() + Send + 'static) -> std::io::Result<PumpDone> {
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let mut job: PumpJob = Box::new(move || {
        // Dropped on return or unwind: the session's end is waited on either way.
        let _done = done_tx;
        pump();
    });
    while let Some(parked) = PARKED_PUMPS.lock().unwrap_or_else(|e| e.into_inner()).pop() {
        match parked.send(job) {
            Ok(()) => return Ok(PumpDone(Mutex::new(done_rx))),
            Err(back) => job = back.0,
        }
    }
    std::thread::Builder::new().name("steam-pump".into()).spawn(move || {
        let (next_tx, next_rx) = std::sync::mpsc::channel::<PumpJob>();
        let mut next = Some(job);
        while let Some(job) = next.take() {
            job();
            PARKED_PUMPS.lock().unwrap_or_else(|e| e.into_inner()).push(next_tx.clone());
            next = next_rx.recv().ok();
        }
    })?;
    Ok(PumpDone(Mutex::new(done_rx)))
}

/// A session's pump, running on a pump thread. The lock only makes it Sync, as the thread's
/// handle was: a transport is held across awaits.
pub(crate) struct PumpDone(Mutex<std::sync::mpsc::Receiver<()>>);

impl PumpDone {
    /// Back once the pump has returned.
    pub(crate) fn wait(self) {
        let _ = self.0.into_inner().unwrap_or_else(|e| e.into_inner()).recv();
    }
}

/// PORTHOLE_STEAM_NET_LOG set: Steam's networking log, the connect rendezvous included, goes to
/// stderr. For test runs: it shows whether a dial's request went out and what came back.
pub(crate) fn steam_net_log() {
    static ON: AtomicBool = AtomicBool::new(false);
    if std::env::var_os("PORTHOLE_STEAM_NET_LOG").is_none() || ON.load(Ordering::Relaxed) {
        return;
    }
    use sys::ESteamNetworkingSocketsDebugOutputType::k_ESteamNetworkingSocketsDebugOutputType_Verbose as VERBOSE;
    // SAFETY: the utils singleton is valid once Steam is up (null before, then tried again later).
    unsafe {
        let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        if utils.is_null() {
            return;
        }
        sys::SteamAPI_ISteamNetworkingUtils_SetGlobalConfigValueInt32(
            utils,
            sys::ESteamNetworkingConfigValue::k_ESteamNetworkingConfig_LogLevel_P2PRendezvous,
            VERBOSE as i32,
        );
        sys::SteamAPI_ISteamNetworkingUtils_SetDebugOutputFunction(utils, VERBOSE, Some(steam_net_line));
    }
    ON.store(true, Ordering::Relaxed);
}

unsafe extern "C" fn steam_net_line(_kind: sys::ESteamNetworkingSocketsDebugOutputType, msg: *const std::os::raw::c_char) {
    if !msg.is_null() {
        // SAFETY: Steam passes a NUL-terminated string valid for the call.
        eprintln!("steam net: {}", unsafe { std::ffi::CStr::from_ptr(msg) }.to_string_lossy().trim_end());
    }
}

/// What Steam still waited for when a dial got no link: the host's log alone cannot tell a dial
/// that never reached it from one that found no route.
pub(crate) fn log_unanswered_dial(shared: &Shared, sockets: &NetworkingSockets, host: PeerId) {
    let conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    match conns.get(&host).and_then(|c| sockets.get_detailed_connection_status(c)) {
        Some(text) => {
            eprintln!("porthole: Steam's view of the dial to {host}:");
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                eprintln!("  {}", line.trim_end());
            }
        }
        None => eprintln!("porthole: Steam has no state for the dial to {host}"),
    }
}

/// A relay-only redial helps only a link that is direct now: over a relay it would land on the same
/// kind of route, and a congested relay can starve our data for seconds without being dead.
pub(crate) fn direct_now(shared: &Shared, sockets: &NetworkingSockets, peer: PeerId) -> bool {
    let conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    conns.get(&peer).is_some_and(|c| !relays_only(c) && sockets.get_connection_info(c).is_ok_and(|i| !i.is_relayed()))
}

pub(crate) fn using_native_turn(shared: &Shared, sockets: &NetworkingSockets, peer: PeerId) -> bool {
    let conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    conns.get(&peer).is_some_and(|conn| {
        conn.config_int32(NetworkingConfigValue::P2PTransportICEEnable)
            == Some(sys::k_nSteamNetworkingConfig_P2P_Transport_ICE_Enable_Relay)
            && sockets.get_connection_info(conn).is_ok_and(|info| info.relay_pop() == 0)
    })
}

/// Dialled or accepted with direct switched off. Steam drops the relayed flag while such a link's
/// relay route is down, so the flag alone reads it as direct.
pub(crate) fn relays_only(conn: &steamworks::networking_sockets::NetConnection) -> bool {
    matches!(
        conn.config_int32(NetworkingConfigValue::P2PTransportICEEnable),
        Some(0) | Some(sys::k_nSteamNetworkingConfig_P2P_Transport_ICE_Enable_Relay)
    )
}

/// None leaves the library default. Direct is switched off outright, never penalised: a
/// penalty on one end only moves that end's sending route.
fn route_options(mode: RelayMode, ice: crate::ice::IceMode) -> [(NetworkingConfigValue, Option<i32>); 2] {
    if let Some(mask) = ice.mask(mode) {
        return [
            (NetworkingConfigValue::P2PTransportICEEnable, Some(mask)),
            (NetworkingConfigValue::P2PTransportSDRPenalty, (mask != 0).then_some(10_000)),
        ];
    }
    let relays_only = matches!(mode, RelayMode::PreferRelay | RelayMode::ForceRelay);
    [
        (NetworkingConfigValue::P2PTransportICEEnable, relays_only.then_some(0)),
        (NetworkingConfigValue::P2PTransportSDRPenalty, (mode == RelayMode::PreferDirect).then_some(RELAY_PENALTY_MS)),
    ]
}

/// On the scale of a ping: the relays must be this much faster to win over a direct route. Well
/// under the 10 000 Steam adds to a route it cannot confirm, so a dead direct route still loses.
const RELAY_PENALTY_MS: i32 = 1000;

/// A listener passes these settings to future connections. Closing it would disrupt its peers.
pub(crate) fn retune_listen(socket: &ListenSocket, cfg: &SteamConfig) -> bool {
    let mut applied = cfg.ice.retune(socket);
    applied &= socket.set_config_int32(NetworkingConfigValue::TimeoutConnected, Some(cfg.timeout_connected_ms));
    for (value, arg) in route_options(cfg.relay_mode, cfg.ice.mode) {
        applied &= socket.set_config_int32(value, arg);
    }
    applied
}

pub(crate) fn change_route(
    cfg: &mut SteamConfig,
    mode: RelayMode,
    ice: crate::ice::IceConfig,
    listen: Option<&ListenSocket>,
    door: Option<&ListenSocket>,
    hosting: bool,
) -> Result<(), SteamTransportError> {
    ice.validate()?;
    let next = SteamConfig { relay_mode: mode, ice, ..cfg.clone() };
    let update = |settings: &SteamConfig| {
        let ordinary = if hosting { settings.relay_mode } else { RelayMode::ForceRelay };
        let mut applied = true;
        if let Some(socket) = listen {
            applied &= retune_listen(socket, &SteamConfig { relay_mode: ordinary, ..settings.clone() });
        }
        if let Some(socket) = door {
            applied &= retune_door(socket, settings);
        }
        applied
    };
    if !update(&next) {
        let restored = update(cfg);
        let reason = if restored { "Steam declined the new listener settings" }
            else { "Steam declined the listener settings and their restoration; reopen the session" };
        return Err(SteamTransportError::Setup(reason.into()));
    }
    *cfg = next;
    forget_relay_only();
    forget_door();
    Ok(())
}

struct Pump {
    client: Client,
    cfg: SteamConfig,
    shared: Arc<Shared>,
    status: mpsc::Sender<SteamStatus>,
    commands: mpsc::UnboundedReceiver<SteamCommand>,
    shutdown: Arc<AtomicBool>,
    connected: HashSet<PeerId>,
    /// A Disconnected event only reports this id, so the stale close of a replaced connection can be ignored.
    conn_gen: HashMap<PeerId, i64>,
    next_conn_gen: i64,
    swaps: crate::swap::Swaps,
    standby: crate::standby::Standby,
    door: Option<ListenSocket>,
    /// Hosts to close and dial again on the next pass.
    redial_next: Vec<(PeerId, String, Option<i64>)>,
    queue: EventQueue,
    last_relay_ok: Option<bool>,
    /// A query before the mesh is Current is answered once it is, so the picker isn't empty when opened early.
    relay_pings_pending: bool,
    last_control: std::time::Instant,
    census_at: std::time::Instant,
    meter: crate::link::LinkMeter,
    budget: crate::rate::PeerRate,
    /// Re-applied whenever the capped result changes (a peer count change under a cap too).
    last_applied_rate: i32,
    /// Only capped peers; uncapped ones follow the global rate.
    per_conn_rate: HashMap<PeerId, i32>,
    lobby: Option<LobbyId>,
    members: HashMap<u64, String>,
    /// A momentary empty VERSION_KEY read during a Steam reconnect must not erase a known-good version
    /// and trip a false kick.
    member_versions: HashMap<u64, String>,
    /// The periodic re-emit re-evaluates a silent client past the grace and self-heals a missed data callback.
    last_member_refresh: std::time::Instant,
    member_refresh: VecDeque<(u64, bool)>,
    last_friends: std::time::Instant,
    friends_dirty: bool,
    /// Steam refreshes a lobby we are not in only when asked, so friends' counts would stay as first read.
    friend_lobbies_asked: Option<std::time::Instant>,
    friend_lobbies_dirty: bool,
    friend_lobby_ids: HashSet<u64>,
    /// So the refresh only pushes (and the GUI only re-renders) on a change.
    friends_sent: Vec<FriendInfo>,
    /// An avatar only needs to travel once.
    avatars_sent: HashSet<u64>,
    /// Members known only from the tunnel roster, whose avatars we look up ourselves.
    avatars_wanted: HashSet<u64>,
    avatar_requests: HashSet<u64>,
    member_avatars: HashMap<u64, Vec<u8>>,
    background: Option<std::sync::mpsc::Sender<SteamBackground>>,
    hosting: bool,
    /// Steam does NOT restore a lobby after a servers-disconnect, so the host recreates it on reconnect.
    steam_dropped: bool,
    /// A brief blip usually leaves the lobby intact, and recreating a live one tears down the peer,
    /// so verify after a short grace instead of recreating on every reconnect.
    recreate_check_at: Option<std::time::Instant>,
    hosting_game: Option<String>,
    /// Preferred over lobby data when set (a headless host has none).
    tunnel_game: Option<String>,
    host_visibility: LobbyVisibility,
    /// Only published for a PUBLIC lobby with it on; otherwise BROWSE_KEY is cleared.
    browse_show: bool,
    browse_desc: String,
    browse_haspw: bool,
    /// Compat still uses the plain OWN_VERSION.
    own_version: String,
    /// An invite grants a pass past the visibility gate, and covers an invitee whose lobby-join
    /// hasn't propagated yet (connect race). See peer_allowed.
    host_invited: HashSet<u64>,
    /// Steam invites cannot be un-sent, so peer_allowed must reject an un-invited friend who accepts the old one.
    host_revoked: HashSet<u64>,
    member_invited: HashSet<u64>,
    peer_show_game: bool,
    /// If Steam migrates ownership to us during a host blip, hand it straight back.
    joined_host: Option<u64>,
    /// Steam keeps a dial to a host without Porthole running open forever, so we give up.
    dial_since: Option<(u64, std::time::Instant)>,
    ping_republish_in: u32,
    members_may_invite: bool,
    allow_anonymous: bool,
    members_may_invite_seen: Option<bool>,
    lobby_addons: String,
    lobby_addons_seen: Option<String>,
    relay_policy: RelayPolicy,
    session_members: HashSet<u64>,
    test_unreachable: bool,
    /// The one host the test keeps out of reach: the first dialed with it on. A member dialed
    /// after it, to be asked about that host, is reached as usual.
    test_unreachable_host: Option<PeerId>,
    own_addons: String,
    own_tickets: HashMap<u64, steamworks::AuthTicket>,
    auth_sessions: HashSet<u64>,
    /// A private lobby publishes no joinable presence, so a personal invite is the only way its host
    /// earns a join button.
    invited: HashMap<u64, u64>,
    /// Reset on each Join / DirectConnect.
    join_hops: u8,
    /// If the lobby is gone (recreated, or we were left owning the dead one) fall back to bare P2P to this id.
    pending_direct: Option<u64>,
    /// When a host's lobby has not answered a join by then, the host is dialed without it.
    lobby_join_deadline: Option<std::time::Instant>,
    lobby_followed: std::time::Instant,
    lobby_vouched: HashSet<u64>,
    /// From the host over its own link; a host that is no Steam friend publishes it nowhere else.
    host_lobby: Option<u64>,
    /// The host is owed the word that its lobby can be found again.
    announce_back: bool,
    /// Counts sessions, so Steam's answer about a lobby is matched to the session that asked.
    session: u64,
    /// (lobby_id, show_game, deadline). A raw lobby id is cold (join_lobby says DoesntExist), so
    /// request_lobby_data first, then connect DIRECTLY to the owner.
    pending_lobby_resolve: Option<(u64, bool, std::time::Instant)>,
    /// Lobby id to (owner, asked at) for CheckLobbies.
    lobby_checks: HashMap<u64, (u64, std::time::Instant)>,
    /// The watchdog re-issues the create while this stays pending (callback lost to a drop or sleep-wake).
    create_pending: Option<std::time::Instant>,
    /// A lobby landed this hosting session, so a failed create is a re-create the watchdog retries.
    had_lobby: bool,
    host_capacity: u32,
    broadcast_flags: u8,
    broadcast_since: Option<u64>,
    broadcast_styles: (u8, u8, u8, u32, u8),
    /// So RecheckSupporter only reports a one-way flip to owned, not every poll.
    owns_supporter: bool,
    owns_halloween: bool,
    owns_neon: bool,
    owns_winter: bool,
}

impl Pump {
    fn connection_options(&self) -> Vec<NetworkingConfigEntry> {
        connection_options(&self.cfg)
    }

    fn dial_to(&self, peer: PeerId) -> (i32, Vec<NetworkingConfigEntry>) {
        dial_to(&self.cfg, self.joined_host, peer)
    }

    fn error(&self, msg: String) {
        let _ = self.status.try_send(SteamStatus::Error(msg));
    }

    /// The persona name resolves for a non-friend too when cached; the app sanitizes it.
    fn emit_refused(&self, id: u64, reason: &str) {
        let name = self.client.friends().get_friend(SteamId::from_raw(id)).name();
        let _ =
            self.status.try_send(SteamStatus::PeerRefused { id, name, reason: reason.to_string(), friend: self.is_friend(id) });
    }

    fn emit(&mut self, ev: TransportEvent) {
        // A member that left keeps no open Steam auth session behind it.
        if let TransportEvent::PeerDisconnected(peer, _) = &ev {
            self.end_auth_session(*peer);
        }
        self.queue.emit(ev);
    }

    fn end_auth_session(&mut self, member: u64) {
        if self.auth_sessions.remove(&member) {
            self.client.user().end_authentication_session(SteamId::from_raw(member));
        }
        if let Some(ticket) = self.own_tickets.remove(&member) {
            self.client.user().cancel_authentication_ticket(ticket);
        }
    }

    fn control_tick(&mut self, sockets: &NetworkingSockets) {
        // Slow enough that the lagging quality/out-rate signals reflect the last change; faster lets the
        // target run away above what the path delivers.
        if self.last_control.elapsed() < Duration::from_millis(1500) {
            return;
        }
        self.last_control = std::time::Instant::now();
        if porthole_core::census::due(&mut self.census_at) {
            self.publish_census();
        }

        // Reclaim lobby ownership for the host if Steam migrated it to us on a blip. Periodic so a
        // missed owner-change callback still self-heals within one tick.
        self.keep_host_ownership();

        // availability() is Ok while working OR starting, Err once it hits a real problem (what a DPI/VPN
        // tool blocking the relays produces). Emit on change only.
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
        // A picker query landed before the mesh was ready; now that it is Current, resend the
        // measured clusters so the list fills in on its own.
        if self.relay_pings_pending && relay_network_current(&self.client) {
            self.relay_pings_pending = false;
            let _ = self.status.try_send(SteamStatus::RelayPings(collect_relay_pings()));
        }

        let control_rate = self.budget.rate();
        let (worst_remote, relayed, total_out, backlogged, worst_out, excess_ms, report, repeat, relay_changed, active_conns, receiving) = {
            let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
            let reports = self.shared.peer_in_pps.lock().unwrap_or_else(|e| e.into_inner()).clone();
            // What we are actually pacing at once a manual cap is folded in, so the reported
            // target matches reality instead of the uncapped adaptive figure.
            let display_rate =
                crate::rate::split_upload_cap(self.cfg.upload_limit_kbps, conns.len(), control_rate);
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
            self.emit(event);
        }
        if relay_changed {
            self.budget.forget_route();
        }
        forget_idle_flows(&mut self.shared.flows.lock().unwrap_or_else(|e| e.into_inner()), std::time::Instant::now());

        // worst_out, not total_out: SendRateMin/Max paces each connection on its own, so the
        // policer-budget search must judge against the one connection `report`/`worst_remote`
        // speak of, not the sum of however many peers happen to be connected.
        self.budget.set_backlogged(backlogged);
        let after = self.budget.update_with(relayed, worst_remote, worst_out, excess_ms, report, repeat);
        let _ = self.status.try_send(SteamStatus::Tick(TickStats {
            relayed,
            out_bytes_per_sec: total_out,
            report: report.map(|(sent, got, _)| (sent, got)),
            sent_now: report.map_or(0.0, |(_, _, now)| now),
            remote_received: worst_remote,
            excess_ms,
            rate: after,
            budget: self.budget.budget(),
        }));
        let applied = self.capped_rate(after, active_conns);
        if applied != self.last_applied_rate {
            crate::rate::apply_global_rate(applied);
            self.last_applied_rate = applied;
            self.shared.paced_rate.store(applied, Ordering::Relaxed);
        }
        // Honour any peer's request to pace our send to it (its download cap), overriding the global
        // rate for just that connection.
        apply_send_caps(&self.shared, applied, &mut self.per_conn_rate);
    }

    fn publish_census(&self) {
        let mut gauges = self.shared.census();
        gauges.extend([
            ("steam.event_backlog", self.queue.backlog_len()),
            ("steam.conn_ids", self.conn_gen.len()),
            ("steam.swaps", self.swaps.tracked()),
            ("steam.standby", self.standby.tracked()),
            ("steam.members", self.members.len()),
            ("steam.member_versions", self.member_versions.len()),
            ("steam.avatars_sent", self.avatars_sent.len()),
            ("steam.avatars_wanted", self.avatars_wanted.len()),
            ("steam.invited", self.host_invited.len() + self.member_invited.len() + self.invited.len()),
            ("steam.revoked", self.host_revoked.len()),
            ("steam.session_members", self.session_members.len()),
            ("steam.auth_tickets", self.own_tickets.len()),
            ("steam.auth_sessions", self.auth_sessions.len()),
        ]);
        porthole_core::census::publish(&gauges);
        let relays = self.last_relay_ok.map_or("not known yet", |ok| if ok { "reachable" } else { "unreachable" });
        let host = self.joined_host.map_or("nobody".to_owned(), |h| format!("{h}, relays only {}", relay_only_to(Some(h))));
        porthole_core::census::describe(
            "steam.links",
            format!(
                "in a lobby {}, joined to {host}, relay mode {:?}, relay network {relays}, paced at {} B/s\n{}",
                self.lobby.is_some(),
                self.cfg.relay_mode,
                self.last_applied_rate,
                self.meter.describe(),
            ),
        );
    }

    fn capped_rate(&self, adaptive: i32, active: usize) -> i32 {
        crate::rate::split_upload_cap(self.cfg.upload_limit_kbps, active, adaptive)
    }

    fn persona_name(&self, steam_id: u64) -> String {
        let id = SteamId::from_raw(steam_id);
        let name = self.client.friends().get_friend(id).name();
        if name.is_empty() {
            // A non-friend's persona isn't cached (name() empty); request it so PersonaStateChange re-resolves it.
            self.client.friends().request_user_information(id, true);
        }
        name_or_id(name, steam_id)
    }

    fn member_data(&self, steam_id: u64, key: &str) -> Option<String> {
        self.lobby.and_then(|l| {
            self.client.matchmaking().get_lobby_member_data(l, SteamId::from_raw(steam_id), key)
        })
    }

    fn emit_member(&mut self, steam_id: u64, present: bool) {
        let name = self.persona_name(steam_id);
        let is_you = steam_id == self.client.user().steam_id().raw();
        let is_owner = self
            .lobby
            .is_some_and(|l| self.client.matchmaking().lobby_owner(l).raw() == steam_id);
        let flags = self.member_data(steam_id, SUPPORTER_KEY).and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
        let supporter = flags & SUP_BADGE != 0;
        let supporter_frame = flags & SUP_FRAME != 0;
        let supporter_banner = flags & SUP_BANNER != 0;
        let supporter_name = flags & SUP_NAME != 0;
        let supporter_since =
            self.member_data(steam_id, SUPPORTER_SINCE_KEY).and_then(|v| v.parse::<u64>().ok());
        // The fourth value (badge) and fifth (banner tint) are absent from an older client's key
        // and read as 0; an older client reading ours stops after the values it knows.
        let (banner_style, frame_style, name_style, badge_style, banner_tint) = self
            .member_data(steam_id, SUPPORTER_STYLE_KEY)
            .map(|v| {
                let mut parts = v.split(',').map(|p| p.trim().parse::<u8>().unwrap_or(0));
                let mut next = || parts.next().unwrap_or(0);
                let (banner, frame, name, text, tint) = (next(), next(), next(), next(), next());
                (banner, frame, name, u32::from_le_bytes([text, next(), next(), 0]), tint)
            })
            .unwrap_or((0, 0, 0, 0, 0));
        // Another client sets this key: attacker-controlled like a persona name, sanitize before output.
        // A crafted value just fails the exact match.
        let fresh_version = self
            .member_data(steam_id, VERSION_KEY)
            .map(|v| porthole_core::text::sanitize_name(&v))
            .filter(|v| !v.is_empty());
        // Sticky: a member never blanks its version, so an empty read is a propagation blip around a Steam
        // reconnect, not an old client. Keep the last non-empty value or it false-kicks.
        let version = match (present, &fresh_version) {
            (true, Some(v)) => {
                self.member_versions.insert(steam_id, v.clone());
                Some(v.clone())
            }
            (true, None) => self.member_versions.get(&steam_id).cloned(),
            (false, _) => {
                self.member_versions.remove(&steam_id);
                fresh_version
            }
        };
        if present && !is_game_server(steam_id) && !self.member_avatars.contains_key(&steam_id) {
            self.look_up_avatar(steam_id);
        } else if !present {
            self.avatars_wanted.remove(&steam_id);
            self.member_avatars.remove(&steam_id);
        }
        {
            let mut shared = self.shared.lobby_members.lock().unwrap_or_else(|e| e.into_inner());
            if present {
                shared.insert(steam_id);
            } else {
                shared.remove(&steam_id);
            }
        }
        if present {
            self.members.insert(steam_id, name.clone());
        } else {
            self.members.remove(&steam_id);
            self.member_refresh.retain(|&(id, _)| id != steam_id);
        }
        let relays = RelayPolicy::from_data(self.member_data(steam_id, RELAY_KEY).as_deref().unwrap_or(""));
        let addons = self.member_data(steam_id, ADDONS_KEY).unwrap_or_default();
        let _ = self.status.try_send(SteamStatus::Member {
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
            avatar: self.member_avatars.get(&steam_id).cloned(),
        });
    }

    /// A direct (static-code) link has no Steam lobby; without this both ends sit on "Members (0)".
    /// Lobby members are left to the lobby events. Idempotent per steam_id.
    /// A member-to-member link is not membership; losing it must not drop them.
    fn sync_direct_member(&mut self, peer: u64, present: bool) {
        if !self.hosting && self.joined_host != Some(peer) {
            return;
        }
        if !self.is_lobby_member(peer) {
            self.emit_member(peer, present);
        }
    }

    fn is_lobby_member(&self, peer: u64) -> bool {
        self.lobby.is_some_and(|l| {
            self.client.matchmaking().lobby_members(l).iter().any(|m| m.raw() == peer)
        })
    }

    /// Steam migrates ownership to another member the moment the owner's backend link blips, even
    /// though the GNS tunnel survives. Only a joiner can hand it back (the demoted host can't).
    fn keep_host_ownership(&self) {
        let Some(lobby) = self.lobby else { return };
        if self.hosting {
            return;
        }
        let Some(host) = self.joined_host else { return };
        let me = self.client.user().steam_id().raw();
        let owner = self.client.matchmaking().lobby_owner(lobby).raw();
        if owner == me && host != me && self.is_lobby_member(host) {
            self.client.matchmaking().set_lobby_owner(lobby, SteamId::from_raw(host));
        }
    }

    /// GetFriendRelationship, not a get_friends() scan: the scan can momentarily miss a real friend
    /// while Steam loads, which would reject a friend at the gate. Security decision, must not be racy.
    fn is_friend(&self, peer: u64) -> bool {
        self.client.friends().get_friend(SteamId::from_raw(peer)).relationship() == FriendRelationship::Friend
    }

    fn has_live_connection(&self, peer: u64) -> bool {
        self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&peer)
    }

    /// Steam's lobby type only gates discovery; a direct P2P connect from a share code would walk
    /// straight in, so the host's own gate decides (see `gate`).
    fn has_pass(&self, peer: u64) -> bool {
        self.host_invited.contains(&peer) || self.member_invited.contains(&peer)
    }

    fn peer_allowed(&self, peer: u64) -> bool {
        // An explicit uninvite wins over everything, including an existing lobby membership the
        // peer gained by accepting an invite we could not un-send.
        if self.host_revoked.contains(&peer) {
            return false;
        }
        if !self.allow_anonymous && is_game_server(peer) {
            return false;
        }
        // Someone already in this session gets back in after a drop, whatever the lobby became since.
        if self.shared.remembered.lock().unwrap_or_else(|e| e.into_inner()).contains(&peer) {
            return true;
        }
        gate(self.host_visibility, self.is_friend(peer), self.has_pass(peer), self.members_may_invite && self.is_lobby_member(peer))
    }

    /// Whether the host of this join is being dialed or is connected already.
    fn dialed_host(&self) -> bool {
        self.joined_host.is_some_and(|host| self.connected.contains(&host) || self.dial_since.is_some_and(|(dialed, _)| dialed == host))
    }

    /// From the host's "connect" presence or an invite they sent us; None falls back to a direct link.
    fn resolve_host_lobby(&self, steam_id: u64) -> Option<u64> {
        self.connect_lobby(steam_id).or_else(|| self.invited.get(&steam_id).copied())
    }

    /// The lobby a friend says it hosts.
    fn connect_lobby(&self, steam_id: u64) -> Option<u64> {
        self.client
            .friends()
            .get_friend(SteamId::from_raw(steam_id))
            .rich_presence("connect")
            .as_deref()
            .and_then(parse_connect_lobby)
    }

    /// What a member writes into the Steam lobby about itself: only what a player needs BEFORE the
    /// host has let them in, to find a member to go through. Anyone Steam lets into the lobby can
    /// read it, so decorations, version and addons travel inside the session instead.
    fn publish_member_data(&self, lobby: LobbyId) {
        self.publish_relay_flag(lobby);
    }

    fn publish_relay_flag(&self, lobby: LobbyId) {
        self.client.matchmaking().set_lobby_member_data(lobby, RELAY_KEY, self.relay_policy.as_data());
        if let Some(location) = local_ping_location() {
            self.client.matchmaking().set_lobby_member_data(lobby, PING_KEY, &location);
        }
    }

    fn look_up_avatar(&mut self, steam_id: u64) {
        let Some(background) = &self.background else { return };
        if self.avatars_wanted.len() >= MAX_AVATARS_WANTED && !self.avatars_wanted.contains(&steam_id) {
            return;
        }
        self.avatars_wanted.insert(steam_id);
        if self.avatar_requests.len() < MAX_AVATARS_WANTED
            && self.avatar_requests.insert(steam_id)
            && background.send(SteamBackground::Avatar { session: self.session, steam_id }).is_err()
        {
            self.avatar_requests.remove(&steam_id);
        }
    }

    fn finish_member_avatar(&mut self, result: MemberAvatar) {
        self.avatar_requests.remove(&result.steam_id);
        if result.session != self.session || !self.avatars_wanted.contains(&result.steam_id) {
            return;
        }
        if let Some(avatar) = result.image {
            let own = result.steam_id == self.client.user().steam_id().raw();
            let status = if own {
                SteamStatus::OwnAvatar(Some(avatar.clone()))
            } else {
                SteamStatus::MemberAvatar { steam_id: result.steam_id, avatar: avatar.clone() }
            };
            if self.status.try_send(status).is_ok() {
                self.avatars_wanted.remove(&result.steam_id);
                if self.member_avatars.len() < MAX_AVATARS_WANTED {
                    self.member_avatars.insert(result.steam_id, avatar);
                }
            }
        }
    }

    fn enumerate_members(&mut self, lobby: LobbyId) {
        self.member_refresh = self.client.matchmaking().lobby_members(lobby).into_iter().map(|peer| (peer.raw(), true)).collect();
    }

    /// A host that lost Steam cannot see who is in its lobby; a member that can says so for its
    /// own friends, once each.
    fn vouch_in_lobby(&mut self, friend: u64) {
        let Some(host) = self.joined_host.filter(|h| !self.hosting && self.connected.contains(h)) else { return };
        let ours = friend != host && friend != self.client.user().steam_id().raw() && !self.session_members.contains(&friend);
        if ours && self.is_friend(friend) && self.lobby_vouched.insert(friend) {
            let _ = self.status.try_send(SteamStatus::FriendInLobby(friend));
        }
    }

    /// The single tick that lets GUI and CLI re-check a silent member against the grace; a re-emit
    /// of an unchanged member is a no-op past the app boundary.
    fn refresh_members_periodically(&mut self) {
        if let Some((peer, in_lobby)) = self.member_refresh.pop_front() {
            if in_lobby {
                self.emit_member(peer, true);
                self.vouch_in_lobby(peer);
            } else if self.connected.contains(&peer) {
                self.sync_direct_member(peer, true);
            }
        }
        if self.last_member_refresh.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.last_member_refresh = std::time::Instant::now();
        let wanted: Vec<u64> = self.avatars_wanted.iter().copied().collect();
        for id in wanted {
            self.look_up_avatar(id);
        }
        if let Some(lobby) = self.lobby {
            self.enumerate_members(lobby);
            // The host publishes whether members may invite their friends; a member reads it.
            // Published from here (not the create handler) so a recreated lobby carries it too.
            if self.hosting {
                if self.members_may_invite_seen != Some(self.members_may_invite) {
                    self.members_may_invite_seen = Some(self.members_may_invite);
                    let flag = if self.members_may_invite { "1" } else { "0" };
                    self.client.matchmaking().set_lobby_data(lobby, INVITE_KEY, flag);
                }
                if self.lobby_addons_seen.as_deref() != Some(self.lobby_addons.as_str()) {
                    self.lobby_addons_seen = Some(self.lobby_addons.clone());
                    self.client.matchmaking().set_lobby_data(lobby, ADDONS_KEY, &self.lobby_addons);
                    // Friends read it before they join, even of a private lobby whose data they cannot fetch.
                    let list = Some(self.lobby_addons.as_str()).filter(|l| !l.is_empty());
                    self.client.friends().set_rich_presence(ADDONS_KEY, list);
                }
            } else {
                let may = self.client.matchmaking().lobby_data(lobby, INVITE_KEY).as_deref() == Some("1");
                if self.members_may_invite_seen != Some(may) {
                    self.members_may_invite_seen = Some(may);
                    let _ = self.status.try_send(SteamStatus::MembersMayInvite(may));
                }
                let addons = self.client.matchmaking().lobby_data(lobby, ADDONS_KEY).unwrap_or_default();
                if self.lobby_addons_seen.as_deref() != Some(addons.as_str()) {
                    self.lobby_addons_seen = Some(addons.clone());
                    let _ = self.status.try_send(SteamStatus::LobbyAddons(addons));
                }
            }
            // Our ping location drifts as Steam remeasures it; a stale one misranks relays.
            self.ping_republish_in = self.ping_republish_in.saturating_sub(1);
            if self.ping_republish_in == 0 {
                self.ping_republish_in = PING_REPUBLISH_TICKS;
                if let Some(location) = local_ping_location() {
                    self.client.matchmaking().set_lobby_member_data(lobby, PING_KEY, &location);
                }
            }
        }
        // Direct peers still need the version grace to be rechecked.
        let roster: HashSet<_> = self.member_refresh.iter().map(|&(peer, _)| peer).collect();
        let direct = self.connected.iter().copied()
            .filter(|peer| !roster.contains(peer))
            .map(|peer| (peer, false))
            .collect::<Vec<_>>();
        self.member_refresh.extend(direct);
    }

    fn end_session(&mut self) {
        self.session += 1;
        // Whoever was a member of this session has no claim on the next one's listen socket.
        self.session_members.clear();
        self.lobby_vouched.clear();
        self.host_lobby = None;
        self.shared.remembered.lock().unwrap_or_else(|e| e.into_inner()).clear();
        // Report the rate we settled at so the app can remember it and pre-warm the next launch.
        let settled = self.budget.rate();
        let _ = self.status.try_send(SteamStatus::SettledRate(settled));
        self.pending_lobby_resolve = None;
        if let Some(lobby) = self.lobby.take() {
            self.client.matchmaking().leave_lobby(lobby);
        }
        for (_, ticket) in self.own_tickets.drain() {
            self.client.user().cancel_authentication_ticket(ticket);
        }
        for member in self.auth_sessions.drain() {
            self.client.user().end_authentication_session(SteamId::from_raw(member));
        }
        // Both host and peer publish a status now, so always clear on teardown.
        self.client.friends().clear_rich_presence();
        // Disconnect requests from the old core must not surface as events in
        // the next session.
        self.shared.to_disconnect.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.shared.relay_redials.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.shared.standby_asks.lock().unwrap_or_else(|e| e.into_inner()).clear();
        // Linger, not a bare drop: a Bye the host core queued right before this is still in the send
        // buffer, and the peer must learn the host closed on purpose.
        {
            let mut conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
            for (_, conn) in conns.drain() {
                conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, true);
            }
        }
        self.connected.clear();
        self.conn_gen.clear();
        self.members.clear();
        self.member_refresh.clear();
        self.shared.lobby_members.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.members_may_invite_seen = None;
        // The next lobby may carry the same list we last saw; it must still be reported.
        self.lobby_addons_seen = None;
        self.swaps.clear();
        self.standby.clear();
        self.redial_next.clear();
        self.shared.resume_clear();
        self.member_versions.clear();
        // Clear the "avatar already delivered" set so the next session re-emits avatars to a fresh app.
        self.avatars_sent.clear();
        self.friends_dirty = true;
        self.avatars_wanted.clear();
        self.member_avatars.clear();
        self.meter.clear();
        self.host_invited.clear();
        self.host_revoked.clear();
        self.member_invited.clear();
        self.hosting = false;
        self.joined_host = None;
        self.pending_direct = None;
        self.lobby_join_deadline = None;
        self.announce_back = false;
        self.create_pending = None;
        self.emit(TransportEvent::SessionBoundary);
    }

    fn publish_host_game(&self, lobby: LobbyId) {
        let game = self.hosting_game.as_deref().filter(|g| !g.is_empty());
        self.client.matchmaking().set_lobby_data(lobby, GAME_KEY, game.unwrap_or(""));
        self.publish_presence(game, true);
    }

    /// Lists only a PUBLIC lobby with listing on; otherwise clears BROWSE_KEY so it drops out live.
    fn publish_browser(&self, lobby: LobbyId) {
        let mm = self.client.matchmaking();
        let listed = self.browse_show && self.host_visibility == LobbyVisibility::Public;
        if listed {
            let me = self.client.user().steam_id().raw();
            let owner_name = self.persona_name(me);
            mm.set_lobby_data(lobby, BROWSE_KEY, "1");
            mm.set_lobby_data(lobby, BROWSE_DESC_KEY, &self.browse_desc);
            mm.set_lobby_data(lobby, BROWSE_OWNER_KEY, &owner_name);
            mm.set_lobby_data(lobby, BROWSE_OWNERID_KEY, &me.to_string());
            mm.set_lobby_data(lobby, BROWSE_VER_KEY, &self.own_version);
        } else {
            // Empty value drops it from the `br = "1"` filter; clearing the rest keeps stale data
            // from lingering if the lobby is re-listed later with different settings.
            mm.set_lobby_data(lobby, BROWSE_KEY, "");
        }
    }

    /// Every hosted lobby, so friends' rows show it too. Written only when it changed: the roster
    /// that triggers it comes again for every name or cosmetics change.
    fn publish_players(&self, lobby: LobbyId) {
        let mm = self.client.matchmaking();
        let players = Players { count: self.session_members.len().max(1) as u32, limit: self.host_capacity }.to_string();
        if mm.lobby_data(lobby, PLAYERS_KEY).as_deref() != Some(players.as_str()) {
            mm.set_lobby_data(lobby, PLAYERS_KEY, &players);
        }
    }

    /// Every hosted lobby, not only listed ones, so a friend's client can show the lock.
    fn publish_password(&self, lobby: LobbyId) {
        self.client.matchmaking().set_lobby_data(
            lobby,
            HASPW_KEY,
            if self.browse_haspw { "1" } else { "0" },
        );
    }

    fn lobby_owner_id(&self, lobby: LobbyId) -> u64 {
        let mm = self.client.matchmaking();
        let owner = mm.lobby_owner(lobby).raw();
        if owner != 0 {
            return owner;
        }
        mm.lobby_data(lobby, BROWSE_OWNERID_KEY).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Called at join and whenever the host renames the lobby's game, so a rename reaches everyone live.
    fn republish_peer_game(&self) {
        if self.hosting {
            return;
        }
        // Host-set and untrusted either way; sanitize before our own presence.
        let game = if let Some(name) = &self.tunnel_game {
            name.clone()
        } else if let Some(lobby) = self.lobby {
            let raw = self.client.matchmaking().lobby_data(lobby, GAME_KEY).unwrap_or_default();
            porthole_core::text::sanitize_name(&raw)
        } else {
            return;
        };
        let show = self.peer_show_game && !game.is_empty();
        self.publish_presence(show.then_some(game.as_str()), false);
    }

    fn publish_presence(&self, game: Option<&str>, host: bool) {
        let friends = self.client.friends();
        friends.set_rich_presence(GAME_KEY, game);
        friends.set_rich_presence("steam_display", Some(DISPLAY_TOKEN));
        let pstate = match (host, game.is_some()) {
            (true, true) => "host_named",
            (true, false) => "host",
            (false, true) => "peer_named",
            (false, false) => "peer",
        };
        friends.set_rich_presence("pstate", Some(pstate));
        let status = match (host, game) {
            (true, Some(g)) => format!("Hosting {g}"),
            (true, None) => "Hosting".to_string(),
            (false, Some(g)) => format!("Playing {g}"),
            (false, None) => "Connected".to_string(),
        };
        friends.set_rich_presence("status", Some(&status));
    }

    /// A host that lost Steam makes a new lobby, and whoever came back over the bare link is in
    /// none. Friends of a member find the session through the lobby that member is in, and the
    /// host's gate knows them by it, so a member moves to the lobby its host publishes now.
    fn follow_host_lobby(&mut self, lobby_tx: &std::sync::mpsc::Sender<(u64, LobbyEvent)>) {
        if self.hosting || self.lobby_followed.elapsed() < LOBBY_FOLLOW_EVERY {
            return;
        }
        let joining = self.pending_direct.is_some() || self.lobby_join_deadline.is_some();
        let Some(host) = self.joined_host.filter(|h| !joining && self.connected.contains(h)) else { return };
        self.lobby_followed = std::time::Instant::now();
        let Some(current) = self.host_lobby.or_else(|| self.connect_lobby(host)).filter(|c| self.lobby.map(|l| l.raw()) != Some(*c)) else { return };
        eprintln!("porthole: host {host} has a new lobby; joining it");
        self.lobby_followed += LOBBY_FOLLOW_AGAIN;
        if let Some(old) = self.lobby.take() {
            self.client.matchmaking().leave_lobby(old);
        }
        let (tx, session) = (lobby_tx.clone(), self.session);
        self.client.matchmaking().join_lobby(LobbyId::from_raw(current), move |res| {
            let _ = tx.send((session, LobbyEvent::Joined(res)));
        });
    }

    /// Joins the host's current lobby when it can be resolved, else a bare P2P link (public hosts
    /// accept anyone). Bare P2P survives the host recreating its lobby: the Steam id never changes.
    fn start_direct(
        &mut self,
        sockets: &NetworkingSockets,
        poll_group: &NetPollGroup,
        lobby_tx: &std::sync::mpsc::Sender<(u64, LobbyEvent)>,
        listen: &mut Option<ListenSocket>,
        steam_id: u64,
        show_game: bool,
    ) {
        // The lobby we sit in when a member sends us on to its host is that host's too.
        let carried = self.lobby.filter(|l| self.client.matchmaking().lobby_members(*l).iter().any(|m| m.raw() == steam_id)).map(|l| l.raw());
        self.end_session();
        self.join_hops = 0;
        self.peer_show_game = show_game;
        // Named before the listen socket opens, so no link that comes in can pass for the host's.
        self.emit(TransportEvent::Host(steam_id));
        // The old one first: Steam gives a virtual port one listener, so the new one would fail
        // beside it and a member that dialed its host again took no more links from the others.
        *listen = None;
        *listen = self.member_listen_socket(sockets);
        if listen.is_none() {
            eprintln!("member link: no listen socket, other members cannot dial in");
        }
        // The lobby is joined first where one is known, for a few seconds at most: being in it
        // is one of the things a host goes by. Whom to dial never comes from it: Steam hands a
        // lobby to another member whenever its host blips. A friend who turns out to be a member
        // names its host and vouches for us over its own link.
        let lobby = self.connect_lobby(steam_id).or_else(|| self.invited.get(&steam_id).copied()).or(carried);
        eprintln!("porthole: direct connect to {steam_id}: {}", if lobby.is_some() { "joining its lobby first" } else { "no lobby, P2P link" });
        if let Some(lobby_id) = lobby {
            self.pending_direct = Some(steam_id);
            self.lobby_join_deadline = Some(std::time::Instant::now() + LOBBY_JOIN_WAIT);
            let (tx, session) = (lobby_tx.clone(), self.session);
            self.client.matchmaking().join_lobby(LobbyId::from_raw(lobby_id), move |res| {
                let _ = tx.send((session, LobbyEvent::Joined(res)));
            });
        } else {
            // No lobby to join: direct P2P. Show ourselves right away; the host appears via
            // sync_direct_member once the link is up.
            self.pending_direct = None;
            self.joined_host = Some(steam_id);
            let me = self.client.user().steam_id().raw();
            self.emit_member(me, true);
            self.emit(TransportEvent::Host(steam_id));
            self.connect_to_host(sockets, poll_group, steam_id);
        }
    }

    fn process_commands(
        &mut self,
        sockets: &NetworkingSockets,
        poll_group: &NetPollGroup,
        lobby_tx: &std::sync::mpsc::Sender<(u64, LobbyEvent)>,
        lobby_list_tx: &std::sync::mpsc::Sender<Vec<u64>>,
        listen: &mut Option<ListenSocket>,
        background: &std::sync::mpsc::Sender<SteamBackground>,
    ) {
        for _ in 0..PUMP_EVENTS_PER_PASS {
            let Ok(cmd) = self.commands.try_recv() else { break };
            match cmd {
                SteamCommand::Host { visibility, max_peers, game } => {
                    self.end_session();
                    self.hosting_game = sanitize_game(game);
                    self.host_visibility = visibility;
                    *listen = None;
                    match sockets.create_listen_socket_p2p(VIRTUAL_PORT, self.connection_options()) {
                        Ok(socket) => *listen = Some(socket),
                        Err(_) => {
                            self.error("failed to create p2p listen socket".into());
                            continue;
                        }
                    }
                    self.hosting = true;
                    self.had_lobby = false;
                    let ty = match visibility {
                        LobbyVisibility::Public => LobbyType::Public,
                        LobbyVisibility::FriendsOnly => LobbyType::FriendsOnly,
                        LobbyVisibility::Private => LobbyType::Private,
                    };
                    // max_peers IS the whole lobby size, host included. Over Steam's cap create_lobby fails with
                    // no callback and hangs the host on Connecting.
                    let capacity = max_peers.clamp(1, STEAM_MAX_LOBBY_MEMBERS);
                    self.host_capacity = capacity;
                    self.create_pending = Some(std::time::Instant::now());
                    let (tx, session) = (lobby_tx.clone(), self.session);
                    self.client.matchmaking().create_lobby(ty, capacity, move |res| {
                        let _ = tx.send((session, LobbyEvent::Created(res)));
                    });
                }
                SteamCommand::SetMaxPlayers(limit) => {
                    self.host_capacity = limit.clamp(1, STEAM_MAX_LOBBY_MEMBERS);
                    if self.hosting
                        && let Some(lobby) = self.lobby
                    {
                        if !self.client.matchmaking().set_lobby_member_limit(lobby, self.host_capacity as usize) {
                            eprintln!("porthole: Steam kept the lobby's old player limit");
                        }
                        self.publish_players(lobby);
                    }
                }
                SteamCommand::SetVisibility(visibility) => {
                    // No recreation, so members stay. Mirroring creation on the "connect" presence is what makes
                    // "invite only" take effect for friends' Join Game entries.
                    self.host_visibility = visibility;
                    if let Some(lobby) = self.lobby {
                        let ty = match visibility {
                            LobbyVisibility::Public => LobbyType::Public,
                            LobbyVisibility::FriendsOnly => LobbyType::FriendsOnly,
                            LobbyVisibility::Private => LobbyType::Private,
                        };
                        let mm = self.client.matchmaking();
                        mm.set_lobby_type(lobby, ty);
                        mm.set_lobby_data(lobby, VIS_KEY, visibility.as_str());
                        let connect = (visibility != LobbyVisibility::Private)
                            .then(|| connect_string(lobby.raw(), self.client.user().steam_id().raw()));
                        self.client.friends().set_rich_presence("connect", connect.as_deref());
                        // A switch away from public must drop the lobby from the browser (and a
                        // switch back to public re-lists it if listing is on).
                        self.publish_browser(lobby);
                    }
                }
                SteamCommand::SetBrowserListing { show, description, has_password } => {
                    self.browse_show = show;
                    self.browse_desc = description;
                    self.browse_haspw = has_password;
                    if let Some(lobby) = self.lobby {
                        self.publish_password(lobby);
                        self.publish_browser(lobby);
                    }
                }
                SteamCommand::CheckLobbies(pairs) => {
                    let mm = self.client.matchmaking();
                    for (owner, lobby) in pairs.into_iter().take(LOBBY_CHECKS_MAX) {
                        if lobby != 0 && mm.request_lobby_data(LobbyId::from_raw(lobby)) {
                            self.lobby_checks.insert(lobby, (owner, std::time::Instant::now()));
                        } else {
                            let _ = self.status.try_send(SteamStatus::LobbyChecked { owner, entry: None });
                        }
                    }
                }
                SteamCommand::QueryLobbyList => {
                    let mm = self.client.matchmaking();
                    mm.add_request_lobby_list_string_filter(steamworks::StringFilter(
                        steamworks::LobbyKey::new(BROWSE_KEY),
                        "1",
                        steamworks::StringFilterKind::Equal,
                    ));
                    mm.set_request_lobby_list_result_count_filter(LOBBY_LIST_MAX);
                    let tx = lobby_list_tx.clone();
                    mm.request_lobby_list(move |res| {
                        let ids = res.map(|v| v.into_iter().map(|l| l.raw()).collect()).unwrap_or_default();
                        let _ = tx.send(ids);
                    });
                }
                SteamCommand::Join { lobby_id, show_game } => {
                    // A raw lobby id from a code is COLD: join_lobby returns DoesntExist even for a live public lobby.
                    // Load its data first, then connect DIRECTLY to the owner (see data_rx).
                    self.end_session();
                    self.join_hops = 0;
                    self.pending_direct = None;
                    self.peer_show_game = show_game;
                    // No listen socket until the owner is known (start_direct opens it): a link that
                    // came in first would be taken for the host's.
                    *listen = None;
                    self.client.matchmaking().request_lobby_data(LobbyId::from_raw(lobby_id));
                    self.pending_lobby_resolve =
                        Some((lobby_id, show_game, std::time::Instant::now() + LOBBY_RESOLVE_TIMEOUT));
                }
                SteamCommand::DirectConnect { steam_id, show_game } => {
                    self.pending_lobby_resolve = None;
                    self.start_direct(sockets, poll_group, lobby_tx, listen, steam_id, show_game);
                }
                SteamCommand::ConnectMember(steam_id) => {
                    // A link to another member of the session, for the mesh to route through. Only
                    // inside a session, and never a second connection to someone already linked.
                    let in_session = self.hosting || self.joined_host.is_some() || self.lobby.is_some();
                    let linked = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&steam_id);
                    if in_session && !linked {
                        eprintln!("member link: dialing {steam_id}");
                        self.connect_to(sockets, poll_group, steam_id);
                    } else {
                        eprintln!("member link: not dialing {steam_id} (in session {in_session}, linked {linked})");
                    }
                }
                SteamCommand::SetSessionMembers(members) => {
                    self.session_members = members.into_iter().collect();
                    if let Some(lobby) = self.lobby.filter(|_| self.hosting) {
                        self.publish_players(lobby);
                    }
                }
                SteamCommand::SetGame(game) => {
                    self.hosting_game = sanitize_game(game);
                    if let Some(lobby) = self.lobby.filter(|_| self.hosting) {
                        self.publish_host_game(lobby);
                    }
                }
                SteamCommand::HostLobby(lobby) => self.host_lobby = (lobby != 0).then_some(lobby),
                SteamCommand::SetPeerGame(game) => {
                    self.tunnel_game = sanitize_game(game);
                    self.republish_peer_game();
                }
                SteamCommand::StopSession => {
                    self.end_session();
                    *listen = None;
                }
                SteamCommand::Chat(text) => {
                    if let Some(lobby) = self.lobby {
                        let _ = self
                            .client
                            .matchmaking()
                            .send_lobby_chat_message(lobby, text.as_bytes());
                    }
                }
                // The host core sends a Bye and drops the tunnel after a grace;
                // this only records the ban so a rejoin is refused at connect.
                SteamCommand::Ban(peer) => {
                    self.shared.banned.lock().unwrap_or_else(|e| e.into_inner()).insert(peer);
                }
                SteamCommand::Unban(peer) => {
                    self.shared.banned.lock().unwrap_or_else(|e| e.into_inner()).remove(&peer);
                }
                SteamCommand::Invite(friend) => {
                    // A pass so an invite-only lobby accepts them before their lobby-join reaches us. Re-inviting clears a revoke.
                    self.host_invited.insert(friend);
                    self.host_revoked.remove(&friend);
                    let me = self.client.user().steam_id().raw();
                    let host = if self.hosting { Some(me) } else { self.joined_host };
                    if let Some(lobby) = self.lobby {
                        // A real lobby invite grants a join pass, unlike a bare connect string subject to the visibility gate.
                        unsafe {
                            let mm = sys::SteamAPI_SteamMatchmaking_v009();
                            sys::SteamAPI_ISteamMatchmaking_InviteUserToLobby(mm, lobby.raw(), friend);
                        }
                    } else if let Some(host) = host
                        && let Ok(connect) = std::ffi::CString::new(connect_string(0, host))
                    {
                        // Between lobbies, or joined with none: the invite names the host itself.
                        unsafe {
                            let friends = sys::SteamAPI_SteamFriends_v018();
                            sys::SteamAPI_ISteamFriends_InviteUserToGame(friends, friend, connect.as_ptr());
                        }
                    }
                }
                SteamCommand::Allow(id) => {
                    self.host_invited.insert(id);
                    self.host_revoked.remove(&id);
                }
                SteamCommand::AllowFromMember(id) => {
                    if !self.host_revoked.contains(&id) {
                        self.member_invited.insert(id);
                    }
                }
                SteamCommand::WithdrawMemberInvite(id) => {
                    self.member_invited.remove(&id);
                }
                SteamCommand::SetMembersMayInvite(on) => {
                    self.members_may_invite = on;
                    // Published on the next member refresh (see refresh_members_periodically).
                }
                SteamCommand::SetAllowAnonymous(on) => {
                    self.allow_anonymous = on;
                }
                SteamCommand::SetLobbyAddons(list) => {
                    self.lobby_addons = list;
                }
                SteamCommand::SetRelayPolicy(policy) => {
                    self.relay_policy = policy;
                    if let Some(lobby) = self.lobby {
                        self.publish_relay_flag(lobby);
                    }
                }
                SteamCommand::SetTestUnreachable(on) => {
                    self.test_unreachable = on;
                    // Sent again with every join while it is on: only switching it off forgets the host.
                    if !on {
                        self.test_unreachable_host = None;
                    }
                }
                SteamCommand::TestDeafen(deaf, mute) => {
                    self.standby.deaf = deaf;
                    self.shared.resume_mute(mute);
                }
                SteamCommand::TestRelayRedial => {
                    if let Some(host) = self.joined_host {
                        self.shared.relay_redials.lock().unwrap_or_else(|e| e.into_inner()).push(host);
                    }
                }
                SteamCommand::TestStandby => {
                    if let Some(host) = self.joined_host {
                        self.shared.standby_asks.lock().unwrap_or_else(|e| e.into_inner()).push(host);
                    }
                }
                SteamCommand::LookUpAvatars(ids) => {
                    for id in ids.into_iter().filter(|id| !is_game_server(*id)) {
                        if !self.member_avatars.contains_key(&id) {
                            self.look_up_avatar(id);
                        }
                    }
                }
                SteamCommand::SetMyAddons(list) => {
                    self.own_addons = list;
                }
                SteamCommand::Uninvite(friend) => {
                    // Mark revoked too: Steam invites can't be un-sent, so accepting the old one must still fail.
                    // Someone already in stays until kicked or banned.
                    self.host_invited.remove(&friend);
                    self.member_invited.remove(&friend);
                    self.host_revoked.insert(friend);
                }
                SteamCommand::SetSupporterCosmetics { flags, since, banner, frame, name, badge, tint } => {
                    self.broadcast_flags = flags;
                    self.broadcast_since = since;
                    self.broadcast_styles = (banner, frame, name, badge, tint);
                    if let Some(lobby) = self.lobby {
                        self.publish_member_data(lobby);
                    }
                }
                SteamCommand::MakeTicket { host } => {
                    let (handle, bytes) =
                        self.client.user().authentication_session_ticket_with_steam_id(SteamId::from_raw(host));
                    if let Some(old) = self.own_tickets.insert(host, handle) {
                        self.client.user().cancel_authentication_ticket(old);
                    }
                    let _ = self.status.try_send(SteamStatus::Ticket { for_id: host, bytes });
                }
                SteamCommand::RankRelays { host, candidates } => {
                    let me = local_ping_location();
                    let location = |id: u64| self.member_data(id, PING_KEY).filter(|s| !s.is_empty() && s.len() <= 512);
                    let host_loc = location(host);
                    let between = |a: &Option<String>, b: &Option<String>| match (a, b) {
                        (Some(a), Some(b)) => estimate_ping(a, b),
                        _ => None,
                    };
                    let direct_ms = between(&me, &host_loc);
                    let mut ranked: Vec<(u64, i32, i32)> = candidates
                        .into_iter()
                        .filter_map(|c| {
                            let c_loc = location(c);
                            Some((c, between(&me, &c_loc)?, between(&c_loc, &host_loc)?))
                        })
                        .collect();
                    ranked.sort_by_key(|(_, a, b)| a + b);
                    let _ = self.status.try_send(SteamStatus::RelayRanking { host, direct_ms, ranked });
                }
                SteamCommand::ValidateTicket { member, ticket } => {
                    // A member arriving through another passes the gate a direct link would.
                    let barred = self.shared.banned.lock().unwrap_or_else(|e| e.into_inner()).contains(&member);
                    if self.hosting && (barred || !self.peer_allowed(member)) {
                        let _ = self.status.try_send(SteamStatus::TicketResult { member, ok: false });
                        continue;
                    }
                    // An anonymous id has no rights to prove; the gate and lobby password are its check.
                    if ticket.is_empty() {
                        let ok = self.hosting && is_game_server(member);
                        let _ = self.status.try_send(SteamStatus::TicketResult { member, ok });
                        continue;
                    }
                    // Steam answers through ValidateAuthTicketResponse; a ticket it will not even
                    // look at is a refusal right away.
                    // Steam refuses a second session for the same id; a rejoin ends the old one first.
                    self.end_auth_session(member);
                    match self.client.user().begin_authentication_session(SteamId::from_raw(member), &ticket) {
                        Ok(()) => {
                            self.auth_sessions.insert(member);
                        }
                        Err(_) => {
                            let _ = self.status.try_send(SteamStatus::TicketResult { member, ok: false });
                        }
                    }
                }
                SteamCommand::SavePresets(blob) => {
                    let _ = background.send(SteamBackground::SaveCloud(PRESETS_FILE, blob));
                }
                SteamCommand::SaveSettings(blob) => {
                    let _ = background.send(SteamBackground::SaveCloud(SETTINGS_FILE, blob));
                }
                SteamCommand::ShowKeyboard { x, y, width, height } => {
                    let utils = self.client.utils();
                    if utils.is_steam_running_on_steam_deck() || utils.is_steam_in_big_picture_mode() {
                        utils.show_floating_gamepad_text_input(
                            steamworks::FloatingGamepadTextInputMode::SingleLine,
                            x,
                            y,
                            width,
                            height,
                            || {},
                        );
                    }
                }
                SteamCommand::SetRelayMode(m) => {
                    let ice = self.cfg.ice.clone();
                    if let Err(e) = change_route(&mut self.cfg, m, ice, listen.as_ref(), self.door.as_ref(), self.hosting) {
                        self.error(e.to_string());
                    }
                }
                SteamCommand::SetConnectionRoute(mode, ice) => {
                    if let Err(e) = change_route(&mut self.cfg, mode, ice, listen.as_ref(), self.door.as_ref(), self.hosting) {
                        self.error(e.to_string());
                    }
                }
                SteamCommand::SetRelayCluster(code) => set_force_relay_cluster(code.as_deref()),
                SteamCommand::SetUploadLimit(kbps) => self.cfg.upload_limit_kbps = kbps,
                SteamCommand::SetGroupPackets(on) => {
                    self.shared.group_packets.store(on, Ordering::Relaxed)
                }
                SteamCommand::Redial => self.redial(sockets, poll_group, listen),
                SteamCommand::SetConnectionTimeout(ms) => {
                    // connection_options() reads this per connection, so the new value applies to the
                    // next connect/listen (a reconnect or a host recreate), not the live session.
                    self.cfg.timeout_connected_ms = ms;
                }
                SteamCommand::QueryRelayPings => {
                    // Partial on a cold mesh; re-emitted once Current so an early picker isn't empty.
                    let _ = self.status.try_send(SteamStatus::RelayPings(collect_relay_pings()));
                    self.relay_pings_pending = !relay_network_current(&self.client);
                }
                SteamCommand::RecheckSupporter => {
                    let supporter = self.owns_supporter || owns_now(SUPPORTER_DLC);
                    let halloween = self.owns_halloween || owns_now(HALLOWEEN_DLC);
                    let neon = self.owns_neon || owns_now(NEON_DLC);
                    let winter = self.owns_winter || owns_now(WINTER_DLC);
                    if (supporter, halloween, neon, winter) != (self.owns_supporter, self.owns_halloween, self.owns_neon, self.owns_winter) {
                        self.owns_supporter = supporter;
                        self.owns_halloween = halloween;
                        self.owns_neon = neon;
                        self.owns_winter = winter;
                        let since = supporter.then(supporter_purchase_time).flatten();
                        let _ = self.status.try_send(SteamStatus::DlcOwnership { supporter, since, halloween, neon, winter });
                    }
                }
            }
        }
    }

    fn finish_friend_scan(&mut self, scan: FriendScanResult) {
        if scan.session != self.session {
            return;
        }
        if let Some(ids) = scan.lobby_ids {
            self.friend_lobby_ids = ids;
        }
        for (player, lobby) in scan.expired_invites {
            if self.invited.get(&player) == Some(&lobby) {
                self.invited.remove(&player);
            }
        }
        if scan.friends != self.friends_sent
            && self.status.try_send(SteamStatus::Friends(scan.friends.clone())).is_err()
        {
            return;
        }
        if !self.friends_dirty {
            self.avatars_sent.extend(scan.friends.iter().filter(|friend| friend.avatar.is_some()).map(|friend| friend.steam_id));
        }
        self.friends_sent = scan.friends;
    }

    /// Relay mode and timeout are fixed at connect time, so each link is replaced; the lobby stays.
    fn redial(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, listen: &mut Option<ListenSocket>) {
        let before = self.swaps.progress.len();
        self.start_swaps(sockets, poll_group, listen);
        if self.swaps.progress.len() == before {
            let _ = self.status.try_send(SteamStatus::LinkSwap { peer: None, stage: SwapStage::Done });
        }
    }

    fn start_swaps(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, listen: &mut Option<ListenSocket>) {
        if self.hosting {
            if let Some(socket) = listen.as_ref() {
                retune_listen(socket, &self.cfg);
            }
            if let Some(door) = &self.door {
                retune_door(door, &self.cfg);
            }
            let peers: Vec<PeerId> = self.connected.iter().copied().collect();
            for peer in peers {
                self.swaps.invite(&self.shared, peer);
            }
        } else if let Some(host) = self.joined_host {
            if self.connected.contains(&host) {
                self.swaps.ask(&self.shared, host);
                return;
            }
            let conn = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).remove(&host);
            // No link of ours at all: the host is reached through a member, which a dial of our own
            // beside it would break. That player rejoins instead.
            let Some(conn) = conn else {
                self.swaps.progress.push((host, SwapStage::Failed));
                return;
            };
            conn.close(redial_end(), Some(REDIAL), true);
            self.connect_to_host(sockets, poll_group, host);
        }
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
        let identity = steamworks::networking_types::NetworkingIdentity::new_steam_id(SteamId::from_raw(host));
        let (port, options) = self.dial_to(host);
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

    /// A new link from `peer`; one it already had counts as a reconnect.
    fn take_link(&mut self, peer: PeerId, conn: steamworks::networking_sockets::NetConnection, cid: i64) {
        let old = self.shared.link_start(peer, conn, self.conn_gen.insert(peer, cid));
        self.per_conn_rate.remove(&peer);
        self.meter.forget(peer);
        if old.is_some() && self.connected.remove(&peer) {
            self.emit(TransportEvent::PeerDisconnected(peer, "reconnected".into()));
        }
        self.connected.insert(peer);
        self.emit(TransportEvent::PeerConnected(peer));
        self.sync_direct_member(peer, true);
    }

    fn standby_tick(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup) {
        let asks: Vec<PeerId> = self.shared.standby_asks.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        for host in asks {
            let ours = !self.hosting && self.joined_host == Some(host) && self.connected.contains(&host);
            if ours && self.standby.wanted(host) {
                if self.standby.again(host) && self.last_relay_ok != Some(false) && mark_relay_only(host) {
                    eprintln!("standby link: host {host} went silent again after a second link, staying on relays from here");
                }
                self.standby_dial(sockets, poll_group, host, false);
            }
        }
        // A scheduled replacement begins while the old TURN permission is
        // still valid. It must not depend on Steam's separate SDR reachability.
        if let Some(host) = self.joined_host
            && !self.hosting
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
            Step::Unanswered(host, said) => self.redial_next.push((host, said.unwrap_or_else(|| REDIAL.to_string()), self.conn_gen.get(&host).copied())),
        }
    }

    fn standby_dial(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: PeerId, forced: bool) -> bool {
        if self.test_unreachable || self.swaps.busy(host) {
            return false;
        }
        // A direct route that died is not tried a second time.
        let (port, options) = if forced || direct_now(&self.shared, sockets, host) { (VIRTUAL_PORT, relayed_options(&self.cfg)) } else { self.dial_to(host) };
        let identity = steamworks::networking_types::NetworkingIdentity::new_steam_id(SteamId::from_raw(host));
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

    /// The move off a direct route that stopped carrying data, without a drop: a relayed link
    /// beside it that the player goes on with. False when only closing and dialing again is left.
    fn relay_move(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: PeerId) -> bool {
        if self.swaps.busy(host) || !self.shared.resume_can_go_on(host) || !self.standby.answered_by(host) {
            return false;
        }
        self.standby.force(host) || (self.standby.wanted(host) && self.standby_dial(sockets, poll_group, host, true))
    }

    /// The second link as a reconnect: the core says hello again on it and keeps its ports.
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
        self.emit(TransportEvent::PeerDisconnected(host, REDIAL.to_string()));
        self.emit(TransportEvent::PeerConnected(host));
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

    /// Admits session members only (see the Connecting handler). Failure isn't fatal: the member still reaches the host.
    fn member_listen_socket(&self, sockets: &NetworkingSockets) -> Option<ListenSocket> {
        sockets.create_listen_socket_p2p(VIRTUAL_PORT, relayed_options(&self.cfg)).ok()
    }

    /// With the relay test on, no link is tried and the host counts as unreachable at once.
    fn connect_to_host(&mut self, sockets: &NetworkingSockets, poll_group: &NetPollGroup, host: u64) {
        if self.test_unreachable && *self.test_unreachable_host.get_or_insert(host) == host {
            eprintln!("porthole: relay test on, not connecting to host {host}; reporting it unreachable");
            self.emit(TransportEvent::PeerDisconnected(host, "connection problem (relay test)".into()));
            return;
        }
        self.connect_to(sockets, poll_group, host);
        self.dial_since = Some((host, std::time::Instant::now()));
    }

    fn connect_to(
        &mut self,
        sockets: &NetworkingSockets,
        poll_group: &NetPollGroup,
        steam_id: u64,
    ) {
        if steam_id == self.client.user().steam_id().raw() {
            self.error(
                "host and peer are the same Steam account (both processes bound \
                 to the same Steam client?)"
                    .into(),
            );
            return;
        }
        let identity =
            steamworks::networking_types::NetworkingIdentity::new_steam_id(SteamId::from_raw(
                steam_id,
            ));
        let (port, options) = self.dial_to(steam_id);
        match sockets.connect_p2p(identity, port, options) {
            Ok(conn) => {
                conn.set_poll_group(poll_group);
                split_lanes(&conn);
                let id = self.stamp(&conn);
                self.shared.link_start(steam_id, conn, self.conn_gen.insert(steam_id, id));
            }
            Err(_) => self.error("failed to start p2p connection".into()),
        }
    }

    fn run(mut self) {
        let sockets = self.client.networking_sockets();
        let matchmaking = self.client.matchmaking();
        let mut poll_group = sockets.create_poll_group();
        let (lobby_tx, lobby_rx) = std::sync::mpsc::channel();
        // Results of a browser QueryLobbyList: the RequestLobbyList callback (which cannot borrow
        // self) forwards the matched lobby ids here, and the pump loop reads their data + emits.
        let (lobby_list_tx, lobby_list_rx) = std::sync::mpsc::channel::<Vec<u64>>();

        // Steam delivers lobby chat and membership via callbacks on this thread
        // during run_callbacks; forward the ids out and read the details below.
        let (chat_tx, chat_rx) = std::sync::mpsc::channel::<(LobbyId, SteamId, i32)>();
        let (member_tx, member_rx) = std::sync::mpsc::channel::<(SteamId, bool)>();
        let _chat_cb = self.client.register_callback(move |m: LobbyChatMsg| {
            let _ = chat_tx.send((m.lobby, m.user, m.chat_id));
        });
        let _member_cb = self.client.register_callback(move |u: LobbyChatUpdate| {
            let entered = matches!(u.member_state_change, ChatMemberStateChange::Entered);
            let _ = member_tx.send((u.user_changed, entered));
        });
        // fires when a member's name or avatar finishes loading, so we refresh
        let (persona_tx, persona_rx) = std::sync::mpsc::channel::<(SteamId, bool)>();
        let avatar_tx = persona_tx.clone();
        let _persona_cb = self.client.register_callback(move |p: steamworks::PersonaStateChange| {
            let _ = persona_tx.send((p.steam_id, p.flags.contains(steamworks::PersonaChange::RELATIONSHIP_CHANGE)));
        });
        // The image lands later than the persona; PersonaStateChange alone left a slow avatar on the placeholder.
        let _avatar_cb = self.client.register_callback(move |a: steamworks::AvatarImageLoaded| {
            let _ = avatar_tx.send((a.steam_id, false));
        });
        let (rich_tx, rich_rx) = std::sync::mpsc::sync_channel(1);
        let app_id = self.cfg.app_id;
        let _rich_cb = self.client.register_callback(move |event: steamworks::FriendRichPresenceUpdate| {
            if event.app_id == app_id {
                let _ = rich_tx.try_send(());
            }
        });
        // Steam's verdict on a relayed joiner's ticket (see SteamCommand::ValidateTicket).
        let (ticket_tx, ticket_rx) = std::sync::mpsc::channel::<(u64, bool)>();
        let _ticket_cb = self.client.register_callback(move |r: steamworks::ValidateAuthTicketResponse| {
            let _ = ticket_tx.send((r.steam_id.raw(), r.response.is_ok()));
        });

        // host_id: accepting an invite also tells us WHO invited, so the app can connect by SteamID and
        // self-heal a stale lobby id. 0 = unknown.
        let (join_tx, join_rx) = std::sync::mpsc::channel::<(u64, u64)>();
        let lobby_join_tx = join_tx.clone();
        let _lobby_join_cb = self.client.register_callback(move |r: GameLobbyJoinRequested| {
            let _ = lobby_join_tx.send((r.lobby_steam_id.raw(), r.friend_steam_id.raw()));
        });
        let _rp_join_cb = self.client.register_callback(move |r: GameRichPresenceJoinRequested| {
            if let Some(lobby_id) = parse_connect_lobby(&r.connect) {
                let _ = join_tx.send((lobby_id, parse_connect_host(&r.connect)));
            }
        });
        // Received, not accepted: lets the friends list offer an in-app join. Only invites carry a private lobby's id.
        let (invite_tx, invite_rx) = std::sync::mpsc::channel::<(u64, u64)>();
        let _invite_cb = self.client.register_callback(move |r: LobbyInvite| {
            let _ = invite_tx.send((r.user.raw(), r.lobby.raw()));
        });
        // A member changing their own data (e.g. toggling the Supporter badge)
        // fires this; re-read that member so their badge updates for everyone.
        let (data_tx, data_rx) = std::sync::mpsc::channel::<(u64, u64, bool)>();
        let _data_cb = self.client.register_callback(move |u: LobbyDataUpdate| {
            let _ = data_tx.send((u.lobby.raw(), u.member.raw(), u.success));
        });
        // Steam does NOT restore the host's lobby after a backend drop; watch for the edge (true = up) and recreate.
        let (srv_tx, srv_rx) = std::sync::mpsc::channel::<bool>();
        let srv_tx_down = srv_tx.clone();
        let _srv_down_cb = self
            .client
            .register_callback(move |_: steamworks::SteamServersDisconnected| {
                let _ = srv_tx_down.send(false);
            });
        let _srv_up_cb = self
            .client
            .register_callback(move |_: steamworks::SteamServersConnected| {
                let _ = srv_tx.send(true);
            });

        let mut listen: Option<ListenSocket> = None;
        // Report our branch-decorated version once, so the app logs it and the browser can compare.
        let _ = self.status.try_send(SteamStatus::OwnVersion(self.own_version.clone()));
        let (friend_requests, requests) = std::sync::mpsc::sync_channel(1);
        let (results, friend_results) = std::sync::mpsc::sync_channel(1);
        let client = self.client.clone();
        let app_id = self.cfg.app_id;
        let shutdown = self.shutdown.clone();
        let friend_worker = run_pump(move || {
            let mut lobbies = HashMap::new();
            let mut friends = Vec::new();
            let mut scanned_session = None;
            while let Ok(job) = requests.recv() {
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                let result = match job {
                    FriendJob::Scan(request) => {
                        let Some(scan) = scan_friends(&client, app_id, request, &shutdown, &mut lobbies) else { break };
                        scanned_session = Some(scan.session);
                        friends = scan.friends.clone();
                        scan
                    }
                    FriendJob::Lobbies { session, request_data } => {
                        refresh_friend_lobbies(&client, &mut friends, &lobbies, request_data);
                        FriendScanResult {
                            session: scanned_session.unwrap_or(session),
                            friends: friends.clone(),
                            expired_invites: Vec::new(),
                            lobby_ids: None,
                        }
                    }
                };
                if results.send(result).is_err() {
                    break;
                }
            }
        });
        if let Err(error) = &friend_worker {
            eprintln!("porthole: could not start Steam friends scan: {error}");
        }
        let mut friend_job_pending = false;
        let mut first_friend_scan = true;
        let (background, background_jobs) = std::sync::mpsc::channel();
        let (avatar_sender, avatar_results) = std::sync::mpsc::channel();
        self.background = Some(background.clone());
        let client = self.client.clone();
        let status = self.status.clone();
        let shutdown = self.shutdown.clone();
        let background_worker = run_pump(move || {
            for work in background_jobs {
                if !shutdown.load(Ordering::Relaxed) || matches!(work, SteamBackground::SaveCloud(..)) {
                    steam_background(&client, &status, &avatar_sender, work);
                }
            }
        });
        if let Err(error) = &background_worker {
            eprintln!("porthole: could not start Steam metadata worker: {error}");
        }
        let _ = background.send(SteamBackground::LoadCloud);

        let mut timing = PumpTiming::new();
        while !self.shutdown.load(Ordering::SeqCst) {
            timing.restart();
            self.client.run_callbacks_limited(PUMP_EVENTS_PER_PASS);
            timing.mark("callback dispatch");
            self.process_commands(&sockets, &poll_group, &lobby_tx, &lobby_list_tx, &mut listen, &background);
            timing.mark("commands");

            // The pre-drop lobby is dead: leave it and clear the handle; the watchdog rebuilds the listen
            // socket and creates afresh, and the Created handler republishes everything.
            for connected in srv_rx.try_iter().take(PUMP_EVENTS_PER_PASS) {
                if !connected {
                    // Can't create a lobby while disconnected; just remember to VERIFY on the way
                    // back up. Only matters while hosting.
                    self.steam_dropped = self.hosting;
                    if self.hosting {
                        eprintln!("porthole: the connection to Steam dropped; the lobby is checked when it is back");
                        let _ = self.status.try_send(SteamStatus::SteamLink(false));
                    }
                } else if self.hosting && self.steam_dropped {
                    self.steam_dropped = false;
                    // Said to the host once the lobby is known to be there again, not before.
                    self.announce_back = true;
                    // Not straight away: a brief blip usually leaves the lobby intact, and recreating a live one tears
                    // down the peer (and can trip a version re-kick). Verify after a grace.
                    self.recreate_check_at = Some(std::time::Instant::now() + LOBBY_VERIFY_GRACE);
                }
            }
            // Grace elapsed: ask Steam. What this client remembers of the lobby is no proof: Steam
            // drops a disconnected host from it, and the lobby then lives only as long as a player
            // stays, while here everything still reads as before. Joining it again answers for sure
            // and puts the host back in.
            if self.recreate_check_at.is_some_and(|at| std::time::Instant::now() >= at) {
                self.recreate_check_at = None;
                match self.lobby {
                    Some(lobby) => {
                        let (tx, session) = (lobby_tx.clone(), self.session);
                        self.client.matchmaking().join_lobby(lobby, move |res| {
                            let _ = tx.send((session, LobbyEvent::Verified(lobby, res)));
                        });
                    }
                    None => self.create_pending = None, // the watchdog recreates
                }
            }
            for (lobby_id, host_id) in join_rx.try_iter().take(PUMP_EVENTS_PER_PASS) {
                // Steam named the lobby to join with that friend; the join goes by the friend's id
                // and takes this lobby along.
                if host_id != 0 && lobby_id != 0 && (self.invited.len() < MAX_INVITED || self.invited.contains_key(&host_id)) {
                    self.invited.insert(host_id, lobby_id);
                    self.friends_dirty = true;
                }
                let _ = self.status.try_send(SteamStatus::JoinRequested { lobby_id, host_id });
            }

            for (user, lobby) in invite_rx.try_iter().take(PUMP_EVENTS_PER_PASS) {
                // Re-invites from a known inviter just update; ignore a NEW inviter once full, so
                // invite spam from throwaway accounts cannot grow the map without bound.
                if self.invited.len() >= MAX_INVITED && !self.invited.contains_key(&user) {
                    continue;
                }
                self.invited.insert(user, lobby);
                self.friends_dirty = true;
            }

            for (lobby, member, exists) in data_rx.try_iter().take(METADATA_EVENTS_PER_PASS) {
                if member == lobby && self.friend_lobby_ids.contains(&lobby) {
                    self.friend_lobbies_dirty = true;
                }
                if member == lobby
                    && let Some((owner, _)) = self.lobby_checks.remove(&lobby)
                {
                    // A closed lobby still answers from Steam's cache; only the flag says it is gone.
                    let _ = background.send(SteamBackground::CheckLobby { owner, lobby, exists });
                }
                // A share-code lobby we asked to resolve just loaded: read its owner and connect
                // directly (see SteamCommand::Join). member == lobby marks a room-level update.
                if member == lobby
                    && let Some((pending, show_game, _)) = self.pending_lobby_resolve
                    && pending == lobby
                {
                    self.pending_lobby_resolve = None;
                    let owner = self.lobby_owner_id(LobbyId::from_raw(lobby));
                    if owner != 0 {
                        self.start_direct(&sockets, &poll_group, &lobby_tx, &mut listen, owner, show_game);
                    } else {
                        self.error(
                            "that lobby no longer exists (the host may have closed it or is offline)"
                                .into(),
                        );
                    }
                    continue;
                }
                if self.lobby.map(|l| l.raw()) != Some(lobby) {
                    continue;
                }
                if member == lobby {
                    // Room data changed (the host renamed the app): republish our presence so it reaches everyone live.
                    self.republish_peer_game();
                    // Visibility may have changed live; push VIS_KEY so a peer's share-code display updates at once.
                    let visibility = LobbyVisibility::from_str(
                        &self.client.matchmaking().lobby_data(LobbyId::from_raw(lobby), VIS_KEY).unwrap_or_default(),
                    );
                    let _ = self.status.try_send(SteamStatus::VisibilityChanged(visibility));
                    // An owner change lands here too; snap ownership back to the host at once if
                    // Steam just migrated it to us during a host blip.
                    self.keep_host_ownership();
                } else if self.members.contains_key(&member) {
                    // A member changed their own data (e.g. the Supporter badge); re-read
                    // that member so it updates for everyone.
                    self.emit_member(member, true);
                }
            }

            if self.lobby_join_deadline.is_some_and(|at| std::time::Instant::now() >= at) {
                self.lobby_join_deadline = None;
                let me = self.client.user().steam_id().raw();
                if let Some(host) = self.pending_direct.take().filter(|&h| h != me) {
                    eprintln!("porthole: no answer about the lobby of {host}, connecting to it directly");
                    self.joined_host = Some(host);
                    self.emit_member(me, true);
                    self.emit(TransportEvent::Host(host));
                    self.connect_to_host(&sockets, &poll_group, host);
                }
            }

            // Give up resolving a share-code lobby whose data never arrived: it does not exist.
            if let Some((_, _, deadline)) = self.pending_lobby_resolve
                && std::time::Instant::now() >= deadline
            {
                self.pending_lobby_resolve = None;
                self.error(
                    "that lobby no longer exists (the host may have closed it or is offline)".into(),
                );
            }

            for (member, ok) in ticket_rx.try_iter().take(PUMP_EVENTS_PER_PASS) {
                if !ok {
                    self.end_auth_session(member);
                }
                let _ = self.status.try_send(SteamStatus::TicketResult { member, ok });
            }

            for (lobby, user, chat_id) in chat_rx.try_iter().take(METADATA_EVENTS_PER_PASS) {
                let mut buf = [0u8; 4096];
                let bytes = self.client.matchmaking().get_lobby_chat_entry(lobby, chat_id, &mut buf);
                let text = porthole_core::text::sanitize_chat(&String::from_utf8_lossy(bytes));
                if !text.is_empty() {
                    let name = self.persona_name(user.raw());
                    let _ = self.status.try_send(SteamStatus::Chat {
                        steam_id: user.raw(),
                        name,
                        text,
                    });
                }
            }
            for (user, entered) in member_rx.try_iter().take(METADATA_EVENTS_PER_PASS) {
                let peer = user.raw();
                // Never drop OURSELF on a lobby blip: a "you left" while the session runs is a transient backend
                // hiccup (a real stop clears the roster via end_session).
                if !entered && peer == self.client.user().steam_id().raw() {
                    continue;
                }
                // A member leaving the Steam lobby while their tunnel is connected is a lobby blip, not a leave;
                // the connection-drop paths handle real leaves.
                if !entered && self.has_live_connection(peer) {
                    continue;
                }
                // A member reached through a relay has no link of ours to drop; leaving the lobby is
                // its only leave, and the only moment to end its auth session.
                if !entered {
                    self.end_auth_session(peer);
                }
                self.emit_member(peer, entered);
                if entered {
                    self.vouch_in_lobby(peer);
                } else {
                    self.lobby_vouched.remove(&peer);
                }
            }
            if rich_rx.try_recv().is_ok() {
                self.friends_dirty = true;
            }
            for (user, relationship_changed) in persona_rx.try_iter().take(METADATA_EVENTS_PER_PASS) {
                self.friends_dirty |= relationship_changed || self.friends_sent.iter().any(|friend| friend.steam_id == user.raw());
                // avatar may have changed; let the next refresh resend it
                self.avatars_sent.remove(&user.raw());
                if user.raw() == self.client.user().steam_id().raw()
                    || self.avatars_wanted.contains(&user.raw())
                    || self.member_avatars.remove(&user.raw()).is_some()
                {
                    self.look_up_avatar(user.raw());
                }
                if self.members.contains_key(&user.raw()) {
                    self.emit_member(user.raw(), true);
                }
            }
            for result in avatar_results.try_iter().take(PUMP_EVENTS_PER_PASS) {
                self.finish_member_avatar(result);
            }
            let status = &self.status;
            self.lobby_checks.retain(|_, (owner, at)| {
                let waiting = at.elapsed() < LOBBY_CHECK_WAIT;
                if !waiting {
                    let _ = status.try_send(SteamStatus::LobbyChecked { owner: *owner, entry: None });
                }
                waiting
            });
            for ids in lobby_list_rx.try_iter().take(PUMP_EVENTS_PER_PASS) {
                let _ = background.send(SteamBackground::ListLobbies(ids));
            }
            if let Ok(result) = friend_results.try_recv() {
                friend_job_pending = false;
                self.finish_friend_scan(result);
            }
            let now = std::time::Instant::now();
            if !friend_job_pending {
                if first_friend_scan || friend_scan_due(now.duration_since(self.last_friends), self.friends_dirty) {
                    let request = FriendScan {
                        session: self.session,
                        invited: self.invited.clone(),
                        avatars_sent: self.avatars_sent.clone(),
                    };
                    friend_job_pending = true;
                    if friend_requests.try_send(FriendJob::Scan(request)).is_ok() {
                        first_friend_scan = false;
                        self.friends_dirty = false;
                        self.last_friends = now;
                    }
                } else {
                    let request_data = self.friend_lobbies_asked.is_none_or(|at| now.duration_since(at) >= FRIEND_LOBBIES_EVERY);
                    if !self.friend_lobby_ids.is_empty() && (request_data || self.friend_lobbies_dirty) {
                        self.friend_lobbies_dirty = false;
                        if request_data {
                            self.friend_lobbies_asked = Some(now);
                        }
                        friend_job_pending = true;
                        let _ = friend_requests.try_send(FriendJob::Lobbies { session: self.session, request_data });
                    }
                }
            }

            for (asked_in, ev) in lobby_rx.try_iter().take(PUMP_EVENTS_PER_PASS) {
                // An answer for a session that has ended since: the lobby it brings is nobody's.
                if asked_in != self.session {
                    if let LobbyEvent::Created(Ok(lobby)) | LobbyEvent::Joined(Ok(lobby)) = ev {
                        eprintln!("porthole: Steam answered about a lobby after that session ended; leaving it");
                        matchmaking.leave_lobby(lobby);
                    }
                    continue;
                }
                match ev {
                    LobbyEvent::Created(Ok(lobby)) => {
                        // A slow first create plus a watchdog re-create can both succeed: keep the first (peers may hold its
                        // code) and leave the extra, or the host stays a member of an orphaned lobby.
                        if let Some(existing) = self.lobby {
                            if existing != lobby {
                                matchmaking.leave_lobby(lobby);
                            }
                            self.create_pending = None;
                            continue;
                        }
                        matchmaking.set_lobby_data(lobby, LOBBY_KEY, "1");
                        matchmaking.set_lobby_data(lobby, VIS_KEY, self.host_visibility.as_str());
                        self.lobby = Some(lobby);
                        self.had_lobby = true;
                        self.create_pending = None; // landed - stop the watchdog retrying
                        if std::mem::take(&mut self.announce_back) {
                            let _ = self.status.try_send(SteamStatus::SteamLink(true));
                        }
                        self.publish_member_data(lobby);
                        // Private lobbies publish no joinable "connect"; the only way in is an invite.
                        if self.host_visibility != LobbyVisibility::Private {
                            let connect = connect_string(lobby.raw(), self.client.user().steam_id().raw());
                            self.client.friends().set_rich_presence("connect", Some(&connect));
                        }
                        self.publish_host_game(lobby);
                        // Password flag (for the browser + friends' locks) and the browser listing,
                        // re-applied to the (possibly recreated) lobby.
                        self.publish_password(lobby);
                        self.publish_players(lobby);
                        self.publish_browser(lobby);
                        // No auto re-invite on recreate: a reconnecting peer self-heals via the host's SteamID, and
                        // replaying lobby invites was disruptive. Manual invites still work.
                        let _ = self.status.try_send(SteamStatus::LobbyReady {
                            lobby_id: lobby.raw(),
                            visibility: self.host_visibility,
                        });
                        self.enumerate_members(lobby);
                    }
                    // Players already in stay on their links; the watchdog tries again after CREATE_RETRY.
                    LobbyEvent::Created(Err(e)) if self.had_lobby => eprintln!("porthole: lobby re-create failed: {e}"),
                    LobbyEvent::Created(Err(e)) => {
                        self.hosting = false;
                        self.error(format!("lobby creation failed: {e}"));
                    }
                    LobbyEvent::Verified(asked, _) if !self.hosting || self.lobby != Some(asked) => {}
                    LobbyEvent::Verified(lobby, Ok(_)) => {
                        eprintln!("porthole: the lobby is still there after the Steam reconnect");
                        if std::mem::take(&mut self.announce_back) {
                            let _ = self.status.try_send(SteamStatus::SteamLink(true));
                        }
                        // A reconnect clears what the host had published about itself.
                        if self.host_visibility != LobbyVisibility::Private {
                            let connect = connect_string(lobby.raw(), self.client.user().steam_id().raw());
                            self.client.friends().set_rich_presence("connect", Some(&connect));
                        }
                        self.publish_member_data(lobby);
                        self.publish_host_game(lobby);
                        self.publish_password(lobby);
                        self.publish_browser(lobby);
                        self.keep_host_ownership();
                        self.enumerate_members(lobby);
                    }
                    LobbyEvent::Verified(lobby, Err(response)) => {
                        let me = self.client.user().steam_id().raw();
                        // Any answer but "gone" leaves what this client knows as the only evidence.
                        let dead = matches!(response, ChatRoomEnterResponse::DoesntExist)
                            || !self.is_lobby_member(me)
                            || matchmaking.lobby_owner(lobby).raw() != me;
                        eprintln!("porthole: lobby check after the Steam reconnect: {} ({})", join_error_message(response), if dead { "making a new one" } else { "kept" });
                        if !dead && std::mem::take(&mut self.announce_back) {
                            let _ = self.status.try_send(SteamStatus::SteamLink(true));
                        }
                        if dead {
                            matchmaking.leave_lobby(lobby);
                            self.lobby = None;
                            self.create_pending = None; // the watchdog recreates
                        }
                    }
                    LobbyEvent::Joined(Ok(lobby)) => {
                        self.lobby_join_deadline = None;
                        // The lobby may answer after its host was dialed without it.
                        let dialed = self.dialed_host();
                        let me = self.client.user().steam_id().raw();
                        let owner = matchmaking.lobby_owner(lobby).raw();
                        // Whom we set out to reach, not whom Steam calls the owner right now.
                        let wanted = self.pending_direct.take().or(self.joined_host.filter(|_| dialed)).filter(|&h| h != me);
                        let host = wanted.unwrap_or(owner);
                        let ours = matchmaking.lobby_data(lobby, LOBBY_KEY).as_deref() == Some("1");
                        let theirs = owner == host || matchmaking.lobby_members(lobby).iter().any(|m| m.raw() == host);
                        if !ours || !theirs || host == me {
                            // No use as a lobby; whoever we set out to reach is still dialed.
                            matchmaking.leave_lobby(lobby);
                            match wanted {
                                Some(_) if dialed => {}
                                Some(host) => {
                                    eprintln!("porthole: that lobby is not the one {host} is in, connecting to it directly");
                                    self.joined_host = Some(host);
                                    self.emit_member(me, true);
                                    self.emit(TransportEvent::Host(host));
                                    self.connect_to_host(&sockets, &poll_group, host);
                                }
                                None if !ours => self.error("lobby exists but is not a porthole lobby".into()),
                                None => self.error("that lobby no longer has a host (it may have closed or is offline)".into()),
                            }
                            continue;
                        }
                        // Stale-invite recovery: a friends-menu invite can drop us into the host's old lobby.
                        // If they publish a different current lobby, hop to it (bounded by join_hops).
                        if self.join_hops < 2
                            && let Some(current) = self.resolve_host_lobby(host)
                            && current != lobby.raw()
                        {
                            self.join_hops += 1;
                            matchmaking.leave_lobby(lobby);
                            self.pending_direct = wanted.filter(|_| !dialed);
                            self.lobby_join_deadline = self.pending_direct.map(|_| std::time::Instant::now() + LOBBY_JOIN_WAIT);
                            let (tx, session) = (lobby_tx.clone(), self.session);
                            matchmaking
                                .join_lobby(LobbyId::from_raw(current), move |res| {
                                    let _ = tx.send((session, LobbyEvent::Joined(res)));
                                });
                            continue;
                        }
                        self.lobby = Some(lobby);
                        self.joined_host = Some(host);
                        self.publish_member_data(lobby);
                        let visibility = LobbyVisibility::from_str(
                            &matchmaking.lobby_data(lobby, VIS_KEY).unwrap_or_default(),
                        );
                        let _ = self.status.try_send(SteamStatus::LobbyReady {
                            lobby_id: lobby.raw(),
                            visibility,
                        });
                        self.emit(TransportEvent::Host(host));
                        // Already dialed when the lobby took too long to answer.
                        if !self.connected.contains(&host) && self.dial_since.is_none_or(|(dialed, _)| dialed != host) {
                            self.connect_to_host(&sockets, &poll_group, host);
                        }
                        self.enumerate_members(lobby);
                        self.republish_peer_game();
                    }
                    LobbyEvent::Joined(Err(response)) => {
                        // The lobby is how friends find a host and how an invited player proves the invite; it
                        // is never what carries the session. Whatever went wrong with it (gone, full, Steam
                        // limiting joins), the host is still reachable by its id and says itself who gets in.
                        // Only a refusal aimed at this account is final.
                        let me = self.client.user().steam_id().raw();
                        self.lobby_join_deadline = None;
                        let recoverable = !lasting_join_error(join_error_message(response));
                        match self.pending_direct.filter(|&h| recoverable && h != me) {
                            Some(host) => {
                                self.pending_direct = None;
                                eprintln!("porthole: that lobby is gone, trying {host} directly");
                                self.joined_host = Some(host);
                                self.emit_member(me, true);
                                self.emit(TransportEvent::Host(host));
                                self.connect_to_host(&sockets, &poll_group, host);
                            }
                            None if self.dialed_host() => {
                                eprintln!("porthole: the lobby did not take us ({}); the direct link goes on", join_error_message(response));
                            }
                            None => {
                                self.pending_direct = None;
                                self.error(join_error_message(response).into());
                            }
                        }
                    }
                }
            }

            if !self.hosting || listen.is_none() {
                self.door = None;
            } else if self.door.is_none() {
                self.door = open_door(&sockets, &self.cfg);
            }
            let door = self.door.take();
            for socket in listen.iter().chain(door.iter()) {
                while let Some(ev) = socket.try_receive_event() {
                    match ev {
                        ListenSocketEvent::Connecting(req) => {
                            match req.remote().steam_id().map(|s| s.raw()) {
                                // Whom we carry is ours to say; whether they may join is the host's.
                                Some(id) if !self.hosting => {
                                    let carries = match self.relay_policy {
                                        RelayPolicy::Off => false,
                                        RelayPolicy::Friends => self.is_friend(id),
                                        RelayPolicy::Anyone => true,
                                    };
                                    // A friend is let dial even by a member that carries nobody: it is told whom to join.
                                    if carries || self.is_friend(id) || self.joined_host == Some(id) || self.session_members.contains(&id) {
                                        let _ = req.accept();
                                    } else {
                                        req.reject(
                                        refused_end("not relaying"),
                                        Some("not relaying"),
                                        );
                                    }
                                }
                                Some(id)
                                    if self.shared.banned.lock().unwrap_or_else(|e| e.into_inner()).contains(&id) =>
                                {
                                    req.reject(
                                        refused_end("banned"),
                                        Some("banned"),
                                    );
                                    self.emit_refused(id, "banned");
                                }
                                // Steam's lobby type doesn't gate the connection: this is what blocks a direct P2P connect made
                                // from the host's permanent share code.
                                Some(id) if !self.peer_allowed(id) => {
                                    let why = if !self.allow_anonymous && is_game_server(id) {
                                        "no accountless players"
                                    } else if self.host_visibility == LobbyVisibility::Private {
                                        "invite only"
                                    } else {
                                        "friends only"
                                    };
                                    req.reject(
                                        refused_end(why),
                                        Some(why),
                                    );
                                    self.emit_refused(id, why);
                                }
                                Some(_) => {
                                    let _ = req.accept();
                                }
                                None => {
                                    req.reject(
                                        refused_end("steam id required"),
                                        Some("steam id required"),
                                    );
                                }
                            }
                        }
                        ListenSocketEvent::Connected(ev) => {
                            let Some(peer) = ev.remote().steam_id().map(|s| s.raw()) else {
                                continue;
                            };
                            let conn = ev.take_connection();
                            conn.set_poll_group(&poll_group);
                            split_lanes(&conn);
                            // Disconnected reports only user data, not the handle; a fresh id per connection lets the stale
                            // close of a replaced one be ignored.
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
                            // A player's second link beside a live one: taken at its first message,
                            // so one dialed for a silent route costs nothing if the first recovers.
                            if self.hosting && self.connected.contains(&peer) {
                                self.standby.hold(peer, conn, cid);
                                continue;
                            }
                            self.take_link(peer, conn, cid);
                        }
                        ListenSocketEvent::Disconnected(ev) => {
                            let Some(peer) = ev.remote().steam_id().map(|s| s.raw()) else {
                                continue;
                            };
                            // Only for the connection we currently hold: on a reconnect the old one's Disconnected arrives
                            // after the new one replaced it, and would otherwise kick a peer that just reconnected.
                            if self.conn_gen.get(&peer).copied() != Some(ev.user_data()) {
                                self.standby.ended(peer, ev.user_data());
                                if ev.user_data() == -1 {
                                    ev.close();
                                }
                                continue;
                            }
                            let reason = end_reason_text(ev.end_reason());
                            if reason == "connection problem"
                                && self.hosting
                                && self.connected.contains(&peer)
                                && !self.swaps.busy(peer)
                                && self.shared.resume_suspend(peer, ev.user_data())
                            {
                                // Keep the logical peer, generation and history until its
                                // replacement proves it can resume or recovery expires.
                                continue;
                            }
                            self.conn_gen.remove(&peer);
                            // A swap's new link may be the one that ended: nothing of it may be installed later.
                            self.swaps.cancel(peer);
                            self.standby.forget(peer);
                            self.shared.link_end(peer);
                            if self.connected.remove(&peer) {
                                self.emit(TransportEvent::PeerDisconnected(peer, reason));
                                self.sync_direct_member(peer, false);
                            }
                        }
                    }
                }
            }
            self.door = door;

            let mut newly_connected = Vec::new();
            // Network failures are tied to the generation that failed. Explicit
            // application closes apply to the logical peer, even if it resumes.
            let mut dropped: Vec<(PeerId, String, Option<i64>)> = Vec::new();
            {
                let conns = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner());
                for (peer, conn) in conns.iter() {
                    while let Some(ev) = conn.try_receive_event() {
                        match ev.new_state {
                            NetworkingConnectionState::Connected => newly_connected.push(*peer),
                            state @ (NetworkingConnectionState::ClosedByPeer
                            | NetworkingConnectionState::ProblemDetectedLocally) => {
                                // A gate rejection carries its reason in the end-debug string; otherwise a state-based reason
                                // ("connection problem" = network/relay failure the peer core maps to Unreachable).
                                let info = conn.info().ok();
                                let dbg = info.as_ref().map(|i| i.end_debug()).unwrap_or_default();
                                let dbg_l = dbg.to_ascii_lowercase();
                                // Only the keyword: the rest of the string is the remote side's to write.
                                let known = ["banned", "invite only", "friends only"]
                                    .into_iter()
                                    .find(|k| dbg_l.contains(k));
                                // The close code says it where the text did not survive.
                                let coded = info.as_ref().and_then(|i| i.end_reason()).map(end_reason_text).filter(|text| REFUSALS.iter().any(|(_, t)| t == text));
                                let reason = if info.as_ref().is_some_and(closed_for_redial) {
                                    REDIAL.to_string()
                                } else if let Some(k) = known {
                                    k.to_string()
                                } else if let Some(text) = coded {
                                    text
                                } else if matches!(
                                    state,
                                    NetworkingConnectionState::ProblemDetectedLocally
                                ) {
                                    "connection problem".to_string()
                                } else {
                                    // A peer that never got through (no relay) also ends as closed;
                                    // its end code tells a network failure from the host's own close.
                                    info.and_then(|i| i.end_reason()).map_or_else(|| "closed by peer".to_string(), end_reason_text)
                                };
                                // For the log: which of the ways a link ends this was, as Steam reports it.
                                let code = conn.info().ok().and_then(|i| i.end_reason());
                                let generation = self.conn_gen.get(peer).copied();
                                let network_failure = reason == "connection problem";
                                let can_wait = self.hosting
                                    && self.connected.contains(peer)
                                    && !self.swaps.busy(*peer);
                                let can_dial = !self.hosting
                                    && self.joined_host == Some(*peer)
                                    && self.connected.contains(peer)
                                    && self.standby.answered_by(*peer)
                                    && !self.swaps.busy(*peer);
                                let retained = network_failure
                                    && (can_wait || can_dial)
                                    && generation.is_some_and(|id| self.shared.resume_suspend(*peer, id));
                                let held = retained || ((network_failure || reason == REDIAL)
                                    && self.standby.first_ended(*peer, &reason, false));
                                eprintln!("porthole: link to {peer} ended: {reason} ({state:?}, {code:?}){}", if retained { ", retaining the session for recovery" } else if held { ", a second link is being tried" } else { "" });
                                // The host closes the first link as it takes the second: its answer decides, not this.
                                if !held {
                                    dropped.push((*peer, reason, if network_failure { generation } else { None }));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            {
                let mut pending = self.shared.to_disconnect.lock().unwrap_or_else(|e| e.into_inner());
                for (peer, why) in pending.drain(..) {
                    dropped.push((peer, why.to_string(), None));
                }
            }
            for (host, reason, generation) in std::mem::take(&mut self.redial_next) {
                if !self.hosting && self.joined_host == Some(host)
                    && self.conn_gen.get(&host).copied() == generation
                {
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
                let can_wait = self.hosting
                    && self.connected.contains(&peer)
                    && !self.swaps.busy(peer);
                let can_dial = !self.hosting
                    && self.joined_host == Some(peer)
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
                let ours = !self.hosting && self.joined_host == Some(host) && self.connected.contains(&host);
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
            for peer in newly_connected {
                if self.connected.insert(peer) {
                    self.emit(TransportEvent::PeerConnected(peer));
                    self.sync_direct_member(peer, true);
                }
            }
            if let Some((host, since)) = self.dial_since {
                let dialing = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&host);
                if self.connected.contains(&host) || !dialing {
                    self.dial_since = None;
                } else if since.elapsed() > door_after(self.last_relay_ok)
                    && self.joined_host == Some(host)
                    && !dropped.iter().any(|(p, _, _)| *p == host)
                    && self.cfg.ice.mode != crate::ice::IceMode::Turn
                    && fall_back_to_door(self.cfg.relay_mode, host, self.last_relay_ok)
                {
                    eprintln!("porthole: no link to host {host} in {} s, dialing the door that allows a direct route", since.elapsed().as_secs());
                    log_unanswered_dial(&self.shared, &sockets, host);
                    if let Some(conn) = self.shared.link_end(host) {
                        conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
                    }
                    self.connect_to_host(&sockets, &poll_group, host);
                    self.dial_since = Some((host, since));
                } else if since.elapsed() > crate::server::DIAL_TIMEOUT && !dropped.iter().any(|(p, _, _)| *p == host) {
                    forget_door();
                    self.dial_since = None;
                    eprintln!("porthole: host {host} did not answer in {}s", crate::server::DIAL_TIMEOUT.as_secs());
                    log_unanswered_dial(&self.shared, &sockets, host);
                    dropped.push((host, "connection problem".to_string(), self.conn_gen.get(&host).copied()));
                }
            }
            // Drain BEFORE closing dropped connections: a Bye the host sent just before disconnecting
            // (BadPassword, kicked) is already queued here and closing would discard it.
            timing.mark("lobby and connection events");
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
                    let host = self.joined_host.filter(|_| !self.hosting);
                    if self.hosting
                        && crate::standby::Standby::is_ping(&data)
                        && let Some((conn, old_id)) = self.swaps.not_a_swap(peer, conn_id)
                    {
                        self.conn_gen.insert(peer, old_id);
                        self.standby.hold(peer, conn, conn_id);
                    }
                    match self.standby.receive(&self.shared, host, peer, conn_id, &data) {
                        Seen::Pass => {}
                        Seen::Consumed => continue,
                        Seen::Promote => {
                            if let Some((conn, cid)) = self.standby.take_held(peer) {
                                eprintln!("standby link: {peer} moved to its second link (first link {})", if self.connected.contains(&peer) { "still up" } else { "already gone" });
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
                        Received::Message(data) => self.emit(TransportEvent::Message(peer, data)),
                        Received::Released(held) => {
                            for data in held {
                                self.emit(TransportEvent::Message(peer, data));
                            }
                        }
                        Received::DialAgain if !self.hosting && self.joined_host == Some(peer) => {
                            dial_again.push(peer)
                        }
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
                    self.emit(TransportEvent::Message(peer, data));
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
                // Linger so a Bye the core queued just before still flushes; ignored on a dead connection.
                if let Some(conn) = conn {
                    if reason == REDIAL {
                        conn.close(redial_end(), Some(REDIAL), true);
                    } else {
                        conn.close(refused_end(&reason), None, true);
                    }
                }
                // Even for a connection that never reached Connected, so a refused peer is told instead of waiting.
                self.conn_gen.remove(&peer);
                self.connected.remove(&peer);
                // The host reopened its socket with new settings and asked us back: dial it again at
                // once, without leaving the lobby.
                let redial = reason == REDIAL && !self.hosting && self.joined_host == Some(peer);
                self.emit(TransportEvent::PeerDisconnected(peer, reason));
                self.sync_direct_member(peer, false);
                if redial {
                    self.connect_to_host(&sockets, &poll_group, peer);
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
            self.refresh_members_periodically();
            self.follow_host_lobby(&lobby_tx);
            timing.mark("packets and maintenance");

            // Watchdog: hosting with no lobby (a create callback lost to a drop or sleep-wake, or a lobby Steam
            // dropped) rebuilds the listen socket and re-issues the create.
            if self.hosting && self.lobby.is_none() {
                let due = self.create_pending.map_or(true, |t| t.elapsed() > CREATE_RETRY);
                if due {
                    // GNS allows one listener per virtual port: a second create_listen_socket_p2p fails with
                    // port-in-use and the .ok() would leave NO listener, so every reconnect times out forever.
                    if listen.is_none() {
                        listen = sockets
                            .create_listen_socket_p2p(VIRTUAL_PORT, self.connection_options())
                            .ok();
                    }
                    let ty = match self.host_visibility {
                        LobbyVisibility::Public => LobbyType::Public,
                        LobbyVisibility::FriendsOnly => LobbyType::FriendsOnly,
                        LobbyVisibility::Private => LobbyType::Private,
                    };
                    let (tx, session) = (lobby_tx.clone(), self.session);
                    self.client.matchmaking().create_lobby(ty, self.host_capacity, move |res| {
                        let _ = tx.send((session, LobbyEvent::Created(res)));
                    });
                    self.create_pending = Some(std::time::Instant::now());
                }
            }

            // Spin while data keeps arriving so latency isn't capped by the poll interval; sleep otherwise
            // (also when the app is behind). Idle with no connection backs off to keep CPU low.
            if received == 0 {
                let idle = self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                // Group packets off: poll tighter so a sparse packet waits ~250us instead of up to 1ms; a few
                // thousand harmless idle wakes/sec. No connection still backs off to 50ms.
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

        self.close_for_exit(&sockets);
        self.end_session();
        self.background = None;
        drop(background);
        drop(friend_requests);
        drop(friend_results);
        if let Ok(worker) = friend_worker {
            worker.wait();
        }
        if let Ok(worker) = background_worker {
            worker.wait();
        }
        porthole_core::census::clear("steam.");
    }

    /// SteamAPI_Shutdown crashes inside steamclient while a connection closed with linger is still
    /// flushing, so wait for the peers to acknowledge what we sent (the core's Bye among it) and close
    /// without lingering.
    fn close_for_exit(&mut self, sockets: &NetworkingSockets) {
        self.shared.resume_clear();
        let conns: Vec<_> =
            self.shared.conns.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, c)| c).collect();
        for conn in &conns {
            let _ = conn.flush_messages();
        }
        let deadline = std::time::Instant::now() + EXIT_FLUSH;
        while std::time::Instant::now() < deadline
            && conns.iter().any(|c| {
                sockets
                    .get_realtime_connection_status(c, 0)
                    .is_ok_and(|(info, _)| info.pending_reliable() > 0 || info.sent_unacked_reliable() > 0)
            })
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        for conn in conns {
            conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
        }
    }
}

/// Same treatment as persona names; the receive side sanitizes again against a modified client.
fn sanitize_game(game: Option<String>) -> Option<String> {
    game.map(|g| porthole_core::text::sanitize_name(&g)).filter(|g| !g.is_empty())
}

/// Steam reports an empty persona name until loaded. Names are attacker-controlled: sanitize before display.
pub(crate) fn name_or_id(name: String, id: u64) -> String {
    let clean = porthole_core::text::sanitize_name(&name);
    if clean.is_empty() { id.to_string() } else { clean }
}

fn friend_rank(f: &FriendInfo) -> u8 {
    match f.status {
        FriendStatus::Hosting => 0,
        FriendStatus::InLobby => 1,
        FriendStatus::InGame => 2,
        FriendStatus::Online => 3,
        FriendStatus::Away => 4,
        FriendStatus::Offline => 5,
    }
}

/// Who a host lets connect. `invited`: by the host, or by a member while members may invite.
/// `brought_in`: in the Steam lobby with members allowed to invite, which is how a member's friend
/// arrives who pressed Join on that member or took an invite from Steam's own overlay. Being in the
/// Steam lobby is otherwise no pass: Steam, not the host, decides who gets into that.
fn gate(visibility: LobbyVisibility, friend: bool, invited: bool, brought_in: bool) -> bool {
    match visibility {
        LobbyVisibility::Public => true,
        LobbyVisibility::FriendsOnly => friend || invited || brought_in,
        LobbyVisibility::Private => invited || brought_in,
    }
}

const CONNECT_PREFIX: &str = "+connect_lobby ";

/// The host's id rides behind the lobby's: the lobby can be gone or handed to someone else by
/// the time a friend presses Join, the host is still where it was.
fn connect_string(lobby: u64, host: u64) -> String {
    format!("{CONNECT_PREFIX}{lobby} {host}")
}

fn parse_connect_host(connect: &str) -> u64 {
    connect.strip_prefix(CONNECT_PREFIX).and_then(|rest| rest.split_whitespace().nth(1)).and_then(|id| id.parse().ok()).unwrap_or(0)
}

pub fn parse_connect_lobby(connect: &str) -> Option<u64> {
    connect
        .strip_prefix(CONNECT_PREFIX)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|id| id.parse().ok())
}

/// A refusal a retry cannot fix: the host or Steam keeps this account out.
pub fn lasting_join_error(error: &str) -> bool {
    use ChatRoomEnterResponse::*;
    [Banned, NotAllowed, Limited, CommunityBan, MemberBlockedYou, YouBlockedMember, ClanDisabled]
        .into_iter()
        .any(|r| error.contains(join_error_message(r)))
}

/// English only, like the other transport error strings.
fn join_error_message(response: ChatRoomEnterResponse) -> &'static str {
    match response {
        ChatRoomEnterResponse::Full => "the lobby is full",
        ChatRoomEnterResponse::Banned => "you were banned from this lobby",
        ChatRoomEnterResponse::NotAllowed => "you are not allowed to join this lobby",
        ChatRoomEnterResponse::DoesntExist => {
            "that lobby no longer exists (the host may have closed it or is offline)"
        }
        ChatRoomEnterResponse::Limited => {
            "your Steam account is limited and cannot join lobbies (see Steam's limited-account help)"
        }
        ChatRoomEnterResponse::RatelimitExceeded => {
            "Steam is rate-limiting lobby joins; wait a minute and try again"
        }
        ChatRoomEnterResponse::CommunityBan => "a Steam Community ban is blocking this",
        ChatRoomEnterResponse::MemberBlockedYou => "the host has you blocked on Steam",
        ChatRoomEnterResponse::YouBlockedMember => "you have the host blocked on Steam",
        ChatRoomEnterResponse::ClanDisabled => "that group's lobbies are disabled",
        ChatRoomEnterResponse::Success | ChatRoomEnterResponse::Error => {
            "couldn't join the lobby (it may be gone, or Steam is unreachable)"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_live_ice_keeps_the_previous_route() {
        let mut cfg = SteamConfig { relay_mode: RelayMode::PreferRelay, ..SteamConfig::default() };
        let invalid = crate::ice::IceConfig { mode: crate::ice::IceMode::Turn, ..Default::default() };
        assert!(change_route(&mut cfg, RelayMode::PreferDirect, invalid, None, None, true).is_err());
        assert_eq!(cfg.relay_mode, RelayMode::PreferRelay);
        assert_eq!(cfg.ice.mode, crate::ice::IceMode::Automatic);
    }

    #[test]
    fn friend_scans_wait_for_changes_without_polling_the_roster_every_few_seconds() {
        use std::time::Duration;

        assert!(!super::friend_scan_due(Duration::from_secs(3), false));
        assert!(!super::friend_scan_due(Duration::from_millis(500), true));
        assert!(super::friend_scan_due(Duration::from_secs(2), true));
        assert!(!super::friend_scan_due(Duration::from_secs(59), false));
        assert!(super::friend_scan_due(Duration::from_secs(60), false));
    }

    #[test]
    fn a_lobby_says_how_many_are_in_it() {
        assert_eq!(Players::parse("3/8"), Some(Players { count: 3, limit: 8 }));
        assert_eq!(Players::parse(" 1 / 250 ").map(|p| p.to_string()).as_deref(), Some("1/250"));
        assert_eq!(Players::parse("9999/9999"), Some(Players { count: 250, limit: 250 }), "a host claiming more than Steam holds");
        assert!(Players::parse("8/8").is_some_and(|p| p.full()));
        for bad in ["", "3", "3/0", "-1/8", "3/eight", "3/8/9"] {
            assert_eq!(Players::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_steam_lobby_alone_lets_nobody_in() {
        use LobbyVisibility::*;
        // (friend of the host, invited, in the Steam lobby while members may invite)
        assert!(gate(Public, false, false, false));
        assert!(gate(FriendsOnly, true, false, false));
        assert!(gate(FriendsOnly, false, true, false));
        assert!(!gate(FriendsOnly, false, false, false), "a member's friend, with members not allowed to invite");
        assert!(gate(FriendsOnly, false, false, true), "the same friend once members may invite");
        assert!(gate(Private, false, true, false));
        assert!(!gate(Private, true, false, false), "a friend of the host is not invited by being one");
        assert!(!gate(Private, false, false, false), "nor is whoever Steam let into the lobby");
        assert!(gate(Private, false, false, true));
    }

    #[test]
    fn a_ban_ends_a_reconnect_and_a_busy_lobby_does_not() {
        use ChatRoomEnterResponse::*;
        for r in [Banned, NotAllowed, Limited, CommunityBan, MemberBlockedYou, YouBlockedMember, ClanDisabled] {
            assert!(lasting_join_error(join_error_message(r)), "{r:?}");
        }
        for r in [Full, DoesntExist, RatelimitExceeded, Error] {
            assert!(!lasting_join_error(join_error_message(r)), "{r:?}");
        }
    }

    #[test]
    fn a_steam_id_or_lobby_id_joins_whatever_the_case() {
        for typed in ["peer:76561197960287930", "PEER:76561197960287930", "Peer: 76561197960287930"] {
            assert!(matches!(SteamMode::parse(typed), Ok(SteamMode::DirectConnect { steam_id: 76561197960287930 })), "{typed}");
        }
        assert!(matches!(SteamMode::parse("LOBBY:109775241058543776"), Ok(SteamMode::JoinLobby { lobby_id: 109775241058543776 })));
        assert_eq!(SteamMode::parse("PEER:abc").err(), Some(TargetError::BadSteamId));
        assert_eq!(SteamMode::parse("PÉER:1").err(), Some(TargetError::NotACode));
    }

    #[test]
    fn a_dial_is_direct_or_relayed_outright() {
        use RelayMode::*;
        let relayed = DialPlan { port: VIRTUAL_PORT, direct: false };
        let direct = DialPlan { port: VIRTUAL_PORT, direct: true };
        let door = DialPlan { port: DIRECT_DOOR, direct: true };
        for (mode, plain) in [(Default, &direct), (PreferDirect, &direct), (PreferRelay, &relayed), (ForceRelay, &relayed)] {
            assert_eq!(&dial_plan(mode, false, false), plain, "{mode:?}");
            assert_eq!(dial_plan(mode, true, false), relayed, "{mode:?}, host marked relay-only");
            assert_eq!(dial_plan(mode, true, true), relayed, "{mode:?}, relay-only beats the door");
        }
        for mode in [Default, PreferDirect, PreferRelay] {
            assert_eq!(dial_plan(mode, false, true), door, "{mode:?}");
        }
        assert_eq!(dial_plan(ForceRelay, false, true), relayed, "relays only never takes the door");
        assert_eq!(route_options(PreferRelay, crate::ice::IceMode::Automatic).map(|o| o.1), [Some(0), None]);
        assert_eq!(route_options(ForceRelay, crate::ice::IceMode::Automatic).map(|o| o.1), [Some(0), None]);
        assert_eq!(route_options(Default, crate::ice::IceMode::Automatic).map(|o| o.1), [None, None]);
        assert_eq!(route_options(PreferDirect, crate::ice::IceMode::Automatic).map(|o| o.1), [None, Some(RELAY_PENALTY_MS)]);
        assert_eq!(door_mode(PreferRelay), Default, "the door allows direct for a host that prefers relays");
        assert_eq!(door_mode(ForceRelay), ForceRelay);
    }

    #[test]
    fn the_door_waits_longer_while_the_relays_answer() {
        assert_eq!(door_after(Some(true)).as_secs(), 7);
        assert_eq!(door_after(Some(false)).as_secs(), 5);
        assert_eq!(door_after(None).as_secs(), 5);
        assert!(door_after(Some(true)) < crate::server::DIAL_TIMEOUT);
    }

    /// The door and the relay-only mark are process-wide.
    static DIAL_MARKS: Mutex<()> = Mutex::new(());

    #[test]
    fn the_door_is_tried_once_and_not_past_relays_only() {
        let _marks = DIAL_MARKS.lock().unwrap_or_else(|e| e.into_inner());
        forget_door();
        assert!(!fall_back_to_door(RelayMode::ForceRelay, 21, None));
        assert!(fall_back_to_door(RelayMode::PreferRelay, 21, None));
        assert!(by_door(21) && !by_door(22));
        assert!(!fall_back_to_door(RelayMode::PreferRelay, 21, None), "tried already");
        forget_door();
        assert!(!by_door(21));
    }

    #[test]
    fn a_half_dead_host_stays_relay_only_for_a_while() {
        let _marks = DIAL_MARKS.lock().unwrap_or_else(|e| e.into_inner());
        forget_relay_only();
        assert!(!relay_only_to(Some(7)));
        assert!(mark_relay_only(7));
        assert!(!mark_relay_only(7), "a link to it redials once");
        assert!(relay_only_to(Some(7)) && !relay_only_to(Some(8)) && !relay_only_to(None));
        assert!(mark_relay_only(8));
        assert!(!relay_only_to(Some(7)));
        *RELAY_ONLY_HOST.lock().unwrap() = Some((8, std::time::Instant::now() - RELAY_ONLY_FOR));
        assert!(!relay_only_to(Some(8)), "the mark runs out");
        assert!(mark_relay_only(8), "and a new bad spell marks it again");
        assert!(!fall_back_to_door(RelayMode::Default, 8, Some(true)), "no door past the mark while the relays answer");
        assert!(fall_back_to_door(RelayMode::Default, 8, Some(false)), "with the relays gone direct is the only way left");
        assert!(!relay_only_to(Some(8)));
        forget_door();
        forget_relay_only();
    }

    #[test]
    fn a_dropped_member_reads_as_lost_and_a_redial_as_back() {
        assert_eq!(end_reason_text(NetConnectionEnd::MiscTimeout), "connection problem");
        assert_eq!(end_reason_text(NetConnectionEnd::RemoteTimeout), "connection problem");
        assert_eq!(end_reason_text(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal())), "closed by peer");
        assert_eq!(end_reason_text(redial_end()), "reconnected");
        for why in ["banned", "invite only", "friends only", "no accountless players", "not relaying"] {
            assert_eq!(end_reason_text(refused_end(why)), why, "a refusal's reason rides its close code");
        }
        assert_eq!(end_reason_text(refused_end("steam id required")), "closed by peer");
        assert_eq!(end_reason_text(refused_end(porthole_core::transport::FULL)), porthole_core::transport::FULL);
    }

    // --- version compatibility (the version-kick safety core) ---

    #[test]
    fn own_version_is_never_incompatible() {
        // Whatever the elapsed time, a member reporting our own version is compatible.
        // This is what protects a slow client the instant their version reaches us.
        assert!(!version_incompatible(Some(OWN_VERSION), OWN_VERSION, Duration::ZERO));
        assert!(!version_incompatible(Some(OWN_VERSION), OWN_VERSION, VERSION_GRACE));
        assert!(!version_incompatible(Some(OWN_VERSION), OWN_VERSION, Duration::from_secs(86_400)));
    }

    #[test]
    fn a_reported_different_version_needs_the_grace_before_it_counts() {
        // A positive mismatch must PERSIST past the grace, so a transient bad read during a Steam
        // reconnect never false-kicks a good client. Within the window it reads compatible.
        assert!(!version_incompatible(Some("0.0.0-not-ours"), OWN_VERSION, Duration::ZERO));
        assert!(!version_incompatible(
            Some("0.0.0-not-ours"),
            OWN_VERSION,
            VERSION_GRACE - Duration::from_millis(1)
        ));
        assert!(version_incompatible(Some("0.0.0-not-ours"), OWN_VERSION, VERSION_GRACE));
    }

    #[test]
    fn only_another_major_or_minor_is_incompatible() {
        // A branch name and a patch release never are: they only show as a warning on the member.
        let base = OWN_VERSION;
        let beta = format!("{OWN_VERSION}-beta");
        assert!(!version_incompatible(Some(&beta), base, VERSION_GRACE));
        assert!(!version_incompatible(Some(base), &beta, VERSION_GRACE));
        assert!(!same_version(&beta, base, false), "the warning still shows");
        assert!(!version_incompatible(Some("3.1.7"), "3.1.0-unstable", VERSION_GRACE));
        assert!(version_incompatible(Some("3.2.0"), "3.1.0", VERSION_GRACE));
        assert!(version_incompatible(Some("4.1.0"), "3.1.0", VERSION_GRACE));
        assert!(!version_incompatible(Some("3.2.0"), "3.1.0", Duration::ZERO), "only once it persists");
        assert_eq!((major_minor("3.1.4-unstable"), major_minor("3.10"), major_minor("odd")), ("3.1", "3.10", "odd"));
    }

    #[test]
    fn no_version_within_grace_is_compatible() {
        // The member-data load race and slow propagation live here: never kick.
        assert!(!version_incompatible(None, OWN_VERSION, Duration::ZERO));
        assert!(!version_incompatible(None, OWN_VERSION, VERSION_GRACE - Duration::from_millis(1)));
    }

    #[test]
    fn a_headless_host_compares_the_release_number_only() {
        assert!(same_version("2.1.0", "2.1.0", false));
        assert!(!same_version("2.1.0-unstable", "2.1.0", false));
        assert!(same_version("2.1.0-unstable", "2.1.0", true));
        assert!(same_version("2.1.0", "2.1.0-unstable", true));
        assert!(!same_version("2.2.0", "2.1.0", true));
        // An anonymous game server id seen from a real run, and a person's id.
        assert!(is_game_server(90293634334720042));
        assert!(!is_game_server(76561198000000001));
    }

    #[test]
    fn no_version_past_grace_is_incompatible() {
        assert!(version_incompatible(None, OWN_VERSION, VERSION_GRACE));
        assert!(version_incompatible(None, OWN_VERSION, VERSION_GRACE + Duration::from_secs(5)));
    }

    fn msg(id: u8) -> TransportEvent {
        TransportEvent::Message(1, Bytes::from(vec![id]))
    }

    fn popid(code: &str) -> u32 {
        pop_id(code)
    }

    #[test]
    fn scrambled_cluster_codes_are_put_right() {
        assert_eq!(unscramble_cluster("rdlh"), "dlhr");
        assert_eq!(unscramble_cluster("adfr"), "dfra");
        assert_eq!(unscramble_cluster("dlhr"), "dlhr");
        assert_eq!(unscramble_cluster("fra"), "fra");
        assert_eq!(unscramble_cluster("zzzz"), "zzzz");
        assert_eq!(unscramble_cluster(""), "");
    }

    #[test]
    fn pop_ids_use_valves_packing() {
        assert_eq!(pop_id("ams"), 0x0061_6d73);
        assert_eq!(pop_id("dlhr"), 0x7264_6c68);
        for code in ["ams", "sto2", "dlhr", "mam1"] {
            assert_eq!(pop_code(pop_id(code)), code);
        }
    }

    #[test]
    fn pop_location_decodes_and_names_clusters() {
        assert_eq!(pop_location(0), None);
        assert_eq!(pop_location(popid("sto")).as_deref(), Some("Stockholm"));
        // numbered sub-cluster keeps the number so two clusters in one city stay distinct
        assert_eq!(pop_location(popid("2sto")).as_deref(), Some("Stockholm-2"));
        // unmapped cluster falls back to the raw code, still keeping any cluster number
        assert_eq!(pop_location(popid("zzz")).as_deref(), Some("zzz"));
        assert_eq!(pop_location(popid("2zzz")).as_deref(), Some("zzz-2"));
        assert_eq!(pop_location(popid("dfra")).as_deref(), Some("Frankfurt (Datapacket)"));
        assert_eq!(pop_location(popid("ctum")).as_deref(), Some("Chengdu (Mobile)"));
        assert_eq!(pop_location(popid("mam1")).as_deref(), Some("Amsterdam (Multiplay)"));
        assert_eq!(pop_location(popid("bom2")).as_deref(), Some("Mumbai-2"));
    }

    fn id_of(ev: &TransportEvent) -> u8 {
        match ev {
            TransportEvent::Message(_, data) => data[0],
            _ => panic!("not a message"),
        }
    }

    #[tokio::test]
    async fn flush_stops_at_channel_capacity_and_resumes() {
        let (tx, mut rx) = mpsc::channel(2);
        let mut q = EventQueue::new(tx, 8);

        for i in 0..5 {
            q.emit(msg(i));
        }
        // channel holds 2; the rest stay in the backlog, pump never blocks
        assert!(q.flush());
        assert_eq!(q.pending(), 3);

        // app consumes one, flush moves one more in, order preserved
        assert_eq!(id_of(&rx.recv().await.unwrap()), 0);
        assert!(q.flush());
        assert_eq!(q.pending(), 2);

        for expected in 1..5 {
            let got = rx.recv().await.unwrap();
            assert_eq!(id_of(&got), expected);
            q.flush();
        }
    }

    #[test]
    fn lanes_keep_connections_apart() {
        assert_eq!(lane_for(Delivery::Unreliable, 0, false), LANE_UNRELIABLE);
        assert_eq!(lane_for(Delivery::Unreliable, 7, true), LANE_UNRELIABLE);
        assert_eq!(lane_for(Delivery::Reliable, 0, false), LANE_CONTROL);
        let a = lane_for(Delivery::Reliable, 1, false);
        let b = lane_for(Delivery::Reliable, 2, false);
        assert_ne!(a, b);
        assert_eq!(a, lane_for(Delivery::Reliable, 1, false));
        let bulk = lane_for(Delivery::Reliable, FRAME_STREAM | 7, true);
        assert!(bulk as u32 >= 2 + QUICK_LANES && (bulk as usize) < LANES, "a bulk flow on lane {bulk}");
        assert!((lane_for(Delivery::Reliable, FRAME_STREAM | 7, false) as u32) < 2 + QUICK_LANES);
        let mut flows = HashMap::new();
        let t0 = std::time::Instant::now();
        assert!(!classify(&mut flows, 9, 12_000, t0));
        assert!(!classify(&mut flows, 9, 12_000, t0 + Duration::from_secs(3)), "a window apart: a slow flow");
        assert!(classify(&mut flows, 9, 12_000, t0 + Duration::from_millis(3100)), "past the window's bytes");
        assert!(classify(&mut flows, 9, 60, t0 + Duration::from_secs(20)), "bulk sticks");
        assert!(!classify(&mut flows, 10, 1000, t0), "another flow is judged on its own");
        assert!(!resent(&mut flows, 9, 1000, 500));
        assert!(!resent(&mut flows, 9, 1500, 500), "the next segment");
        assert!(resent(&mut flows, 9, 1000, 500), "sent before: a retransmission");
        assert!(resent(&mut flows, 9, 1500, 500), "the last one again");
        assert!(!resent(&mut flows, 9, 2000, 100));
        assert!(!resent(&mut flows, 11, 7, 7), "an unseen flow is never a retransmission");
        forget_idle_flows(&mut flows, t0 + Duration::from_secs(90));
        assert!(flows.is_empty());
        for stream in 1..100 {
            let lane = lane_for(Delivery::Reliable, stream, false);
            assert!(lane >= 2 && (lane as u32) < 2 + QUICK_LANES, "stream {stream} on lane {lane}");
        }
    }

    #[tokio::test]
    async fn can_receive_reflects_backpressure_cap() {
        let (tx, _rx) = mpsc::channel(1);
        let mut q = EventQueue::new(tx, 3);
        assert!(q.can_receive());
        q.emit(msg(0));
        q.emit(msg(1));
        q.emit(msg(2));
        // one drained into the channel, two remain -> below cap 3 still ok
        q.flush();
        assert!(q.can_receive());
        q.emit(msg(3));
        // channel full (1), backlog now holds 3 == cap -> stop receiving
        assert_eq!(q.pending(), 3);
        assert!(!q.can_receive());
    }

    #[tokio::test]
    async fn flush_reports_shutdown_when_receiver_dropped() {
        let (tx, rx) = mpsc::channel(4);
        let mut q = EventQueue::new(tx, 8);
        q.emit(msg(0));
        drop(rx);
        assert!(!q.flush());
    }

    #[test]
    fn parses_connect_lobby_string() {
        assert_eq!(parse_connect_lobby("+connect_lobby 12345"), Some(12345));
        assert_eq!(parse_connect_lobby("+connect_lobby 999 extra"), Some(999));
        assert_eq!(parse_connect_lobby(&connect_string(12, 34)), Some(12));
        assert_eq!(parse_connect_host(&connect_string(12, 34)), 34);
        assert_eq!(parse_connect_host("+connect_lobby 12345"), 0, "a string from before the host id");
        assert_eq!(parse_connect_lobby("+connect 12345"), None);
        assert_eq!(parse_connect_lobby("garbage"), None);
    }
}
