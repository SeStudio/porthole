//! Sits between a core and its transports: the core addresses "the host" / "peer X", the mesh
//! sends over a direct link or inside a Routed envelope through a member that has one. It never
//! opens connections of its own.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::rand::SecureRandom;
use tokio::sync::Notify;

use super::{Delivery, PeerId, SendError, TransportEvent, TransportSender};
use crate::protocol::{self, Message};

const BODY_PLAIN: u8 = 0;
/// Envelope body byte 0: an 8-byte sequence number, then the message sealed with the key both ends
/// derived.
const BODY_SEALED: u8 = 1;
/// Sealed datagrams may arrive out of order; a sequence this far behind the newest is still taken,
/// older ones (a relay replay) are not.
/// Wide enough for a reliable message that waited out a retransmit while thousands of datagrams
/// sealed after it went ahead.
const REPLAY_WINDOW: u64 = 4096;
const WINDOW_WORDS: usize = (REPLAY_WINDOW / 64) as usize;
const LINK_RETRY: Duration = Duration::from_secs(10);
/// Past this many members, a pair links only once addon datagrams flow between them.
const LINK_EVERYONE_UP_TO: usize = 16;

pub type WantLink = Arc<dyn Fn(PeerId) + Send + Sync>;
/// Whether a player who dialed us is someone we answer for to our host: a Steam friend.
pub type Vouches = Arc<dyn Fn(PeerId) -> bool + Send + Sync>;

pub struct Mesh {
    me: PeerId,
    state: Mutex<State>,
    /// Write-held during a path change so no send slips past a path marker.
    path_gate: std::sync::RwLock<()>,
    /// Handed out for peers with no path, already notified so a waiter never parks forever.
    idle: Arc<Notify>,
    this: Weak<Mesh>,
}

/// Present while its flush task runs.
#[derive(Default)]
struct Held {
    queue: VecDeque<Bytes>,
    bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Host,
    /// None until the first peer connects, unless joining through a relay.
    Member { host: Option<PeerId> },
}

#[derive(Default)]
struct State {
    role: Option<Role>,
    /// Host: first envelopes that no secret opened, counted as wrong passwords are. Each is a
    /// guess that costs its sender one message.
    tries: crate::tries::Tries,
    direct: HashMap<PeerId, Arc<dyn TransportSender>>,
    held: HashMap<PeerId, Held>,
    via: HashMap<PeerId, PeerId>,
    /// Relayed members bound to the neighbour that introduced them; the same `from` through
    /// anyone else is dropped.
    bound: HashMap<PeerId, PeerId>,
    relay: bool,
    admission: Option<Admission>,
    awaiting: HashMap<PeerId, Awaiting>,
    ticket: Option<Bytes>,
    /// Hold the host back from the core so the proof is always the first envelope.
    expect_ticket: bool,
    host_pending: bool,
    /// None takes the host at its word (tests, direct links).
    verify: Option<Admission>,
    host_queue: Option<Vec<Bytes>>,
    /// Core doesn't see the host until the proof passes, so even its Hello travels sealed.
    host_held: bool,
    /// Member: the link to the host is up and says nothing. A player sent on to the host must not
    /// take us for a way in meanwhile.
    host_quiet: bool,
    /// A link without CAP_MESH never gets an envelope: an older side would drop the link.
    caps: HashMap<PeerId, u32>,
    /// Key sources for sealing against the relay. Both empty: the relay can read envelopes.
    password: Vec<u8>,
    token: Vec<u8>,
    my_salt: [u8; 16],
    sealing: HashMap<PeerId, Sealing>,
    salts: HashMap<PeerId, Pending>,
    /// Member side, until the host's Introduce answers ours.
    eph: HashMap<PeerId, (EphemeralPrivateKey, [u8; 32])>,
    members: HashSet<PeerId>,
    /// The peer acknowledged our hello on the current link.
    peer_links: HashSet<PeerId>,
    asked_link: HashMap<PeerId, Instant>,
    want_link: Option<WantLink>,
    vouches: Option<Vouches>,
    moves: HashMap<PeerId, Move>,
    /// Ready to switch; run outside the lock.
    to_switch: Vec<PeerId>,
    failed_moves: Vec<PeerId>,
}

impl State {
    /// All-zero means the RNG failed; the open-lobby key agreement then just doesn't happen.
    fn ensure_eph(&mut self, peer: PeerId) -> [u8; 32] {
        if let Some((_, public)) = self.eph.get(&peer) {
            return *public;
        }
        match gen_eph() {
            Some((private, public)) => {
                self.eph.insert(peer, (private, public));
                public
            }
            None => [0u8; 32],
        }
    }
}

struct Pending {
    salt: [u8; 16],
    epk: [u8; 32],
}

enum Sealing {
    Plain,
    /// Host side, our Introduce is out: the member's first body picks one of these with a sealed
    /// body or, when no password is required, settles for plain.
    Candidates(Vec<KeyPair>),
    Keyed(Keys),
}

struct KeyPair {
    to_them: LessSafeKey,
    from_them: LessSafeKey,
}

struct Keys {
    pair: KeyPair,
    seq_out: u64,
    /// The newest sequence opened from them, and which of the REPLAY_WINDOW before it were seen.
    seq_in: u64,
    seen: [u64; WINDOW_WORDS],
}

impl Keys {
    fn new(pair: KeyPair) -> Keys {
        Keys { pair, seq_out: 0, seq_in: 0, seen: [0; WINDOW_WORDS] }
    }

    fn fresh(&self, seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        if seq > self.seq_in {
            return true;
        }
        let back = self.seq_in - seq;
        back < REPLAY_WINDOW && self.seen[(back / 64) as usize] & (1 << (back % 64)) == 0
    }

    fn mark(&mut self, seq: u64) {
        if seq > self.seq_in {
            let shift = seq - self.seq_in;
            if shift >= REPLAY_WINDOW {
                self.seen = [0; WINDOW_WORDS];
            } else {
                let words = (shift / 64) as usize;
                let bits = shift % 64;
                for i in (0..WINDOW_WORDS).rev() {
                    let mut v = 0;
                    if i >= words {
                        v = self.seen[i - words] << bits;
                        if bits > 0 && i > words {
                            v |= self.seen[i - words - 1] >> (64 - bits);
                        }
                    }
                    self.seen[i] = v;
                }
            }
            self.seq_in = seq;
        }
        let back = self.seq_in - seq;
        self.seen[(back / 64) as usize] |= 1 << (back % 64);
    }
}

pub type Admission = Arc<dyn Fn(PeerId, PeerId, &[u8]) -> Verdict + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny,
    Pending,
}

struct Awaiting {
    via: PeerId,
    queue: Vec<Bytes>,
}

/// First to switch marks every old lane; the other holds new traffic until all marks arrive.
struct Move {
    /// None: the direct link.
    new_via: Option<PeerId>,
    old_via: Option<PeerId>,
    phase: MovePhase,
    marks: u32,
    lanes: Option<u8>,
    held: Vec<Bytes>,
    since: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MovePhase {
    Preparing,
    Switched,
    /// Host side: waiting for the member's markers.
    Admitted,
}

const MOVE_WAIT: Duration = Duration::from_secs(8);
pub enum MoveStart {
    Started(Vec<TransportEvent>),
    Already,
    Busy,
    /// Not between the direct link and one relay; rejoin instead.
    Unsupported,
}

const MOVE_HELD: usize = 4096;

impl Move {
    fn new(new_via: Option<PeerId>, old_via: Option<PeerId>, phase: MovePhase) -> Move {
        Move { new_via, old_via, phase, marks: 0, lanes: None, held: Vec::new(), since: Instant::now() }
    }
}

/// Envelopes held for a member while its proof is checked; a Hello and a little more.
const AWAIT_QUEUE: usize = 8;
/// Relayed reliable envelopes waiting for room on one next hop. Each tunnelled connection is
/// held to 2 MB in flight end to end, so this is only reached by many at once or a dead hop.
const HELD_MAX: usize = 8 << 20;
const HELD_RETRY: Duration = Duration::from_millis(50);

/// Sends what waits for `next` as its lane drains; gone with the hop's entry or the mesh.
async fn flush_held(mesh: Weak<Mesh>, next: PeerId, link: Arc<dyn TransportSender>) {
    loop {
        let writable = link.writable(next);
        loop {
            let Some(mesh) = mesh.upgrade() else { return };
            let bytes = {
                let mut s = mesh.lock();
                let Some(held) = s.held.get_mut(&next) else { return };
                let Some(bytes) = held.queue.pop_front() else {
                    s.held.remove(&next);
                    return;
                };
                held.bytes -= bytes.len();
                bytes
            };
            match link.send(next, bytes.clone(), Delivery::Reliable) {
                Ok(()) => {}
                Err(SendError::Backpressure) => {
                    let mut s = mesh.lock();
                    let Some(held) = s.held.get_mut(&next) else { return };
                    held.bytes += bytes.len();
                    held.queue.push_front(bytes);
                    break;
                }
                Err(_) => {
                    mesh.lock().held.remove(&next);
                    return;
                }
            }
        }
        let _ = tokio::time::timeout(HELD_RETRY, writable.notified()).await;
    }
}

impl Mesh {
    pub fn new(me: PeerId, host: Option<PeerId>) -> Arc<Mesh> {
        Self::with_role(me, Role::Member { host })
    }

    pub fn for_host(me: PeerId) -> Arc<Mesh> {
        Self::with_role(me, Role::Host)
    }

    fn with_role(me: PeerId, role: Role) -> Arc<Mesh> {
        let idle = Arc::new(Notify::new());
        idle.notify_one();
        let mut my_salt = [0u8; 16];
        let _ = ring::rand::SystemRandom::new().fill(&mut my_salt);
        Arc::new_cyclic(|this| Mesh {
            me,
            state: Mutex::new(State { role: Some(role), relay: true, my_salt, ..State::default() }),
            path_gate: std::sync::RwLock::new(()),
            idle,
            this: this.clone(),
        })
    }

    /// The host's limits on wrong passwords, for players who come in through a member.
    pub fn set_limits(&self, limits: crate::Limits) {
        self.lock().tries = crate::tries::Tries::new(limits);
    }

    /// With one set, relayed envelopes are sealed with a key derived from it.
    pub fn set_password(&self, password: &str) {
        self.lock().password = crate::protocol::password_text(password).into_bytes();
    }

    /// Second key source. Unlike the password it doesn't oblige members to seal: an open
    /// lobby's members may hold nothing at all.
    pub fn set_token(&self, token: &str) {
        self.lock().token = token.as_bytes().to_vec();
    }

    fn host_of(s: &State) -> Option<PeerId> {
        match s.role {
            Some(Role::Member { host }) => host,
            _ => None,
        }
    }

    fn is_host_role(s: &State) -> bool {
        matches!(s.role, Some(Role::Host))
    }

    pub fn set_relay(&self, on: bool) {
        self.lock().relay = on;
    }

    pub fn set_members(&self, members: impl IntoIterator<Item = PeerId>) {
        let (want, ask, left) = {
            let mut s = self.lock();
            let before = std::mem::take(&mut s.members);
            s.members = members.into_iter().filter(|m| *m != self.me).collect();
            let State { members, peer_links, .. } = &mut *s;
            peer_links.retain(|p| members.contains(p));
            let host = Self::host_of(&s);
            // A member that left comes back as a new session: the link we still hold to it is
            // dead, and kept, it would pass for the new one until it timed out.
            let left: Vec<(PeerId, Arc<dyn TransportSender>)> = before
                .iter()
                .filter(|m| !s.members.contains(*m) && Some(**m) != host)
                .filter_map(|m| s.direct.get(m).map(|link| (*m, link.clone())))
                .collect();
            for (m, _) in &left {
                s.asked_link.remove(m);
            }
            // Under an older host the other members may be older too, and cannot take a member link.
            let host_meshes = host.and_then(|h| s.caps.get(&h)).is_some_and(|c| c & protocol::CAP_MESH != 0);
            let mut want = Vec::new();
            if host_meshes && s.members.len() <= LINK_EVERYONE_UP_TO {
                let candidates: Vec<PeerId> = s.members.iter().copied().filter(|m| Some(*m) != host).collect();
                for m in candidates {
                    if Self::should_ask(&mut s, self.me, m) {
                        want.push(m);
                    }
                }
            }
            (want, s.want_link.clone(), left)
        };
        for (m, link) in left {
            link.disconnect(m);
        }
        if let Some(ask) = ask {
            for m in want {
                ask(m);
            }
        }
    }

    /// Only the lower id asks, so a pair never opens two links.
    fn should_ask(s: &mut State, me: PeerId, to: PeerId) -> bool {
        if s.want_link.is_none() || me >= to || s.direct.contains_key(&to) || s.asked_link.get(&to).is_some_and(|t| t.elapsed() <= LINK_RETRY) {
            return false;
        }
        s.asked_link.insert(to, Instant::now());
        true
    }

    pub fn set_want_link(&self, want: WantLink) {
        self.lock().want_link = Some(want);
    }

    pub fn set_vouches(&self, rule: Vouches) {
        self.lock().vouches = Some(rule);
    }

    /// A Steam friend of ours is in the Steam lobby: said to the host, which may not see it.
    pub fn vouch_seen(&self, friend: PeerId) {
        let host = {
            let s = self.lock();
            Self::host_of(&s).filter(|h| *h != friend && s.caps.get(h).is_some_and(|c| c & protocol::CAP_VOUCH != 0))
        };
        if let Some(host) = host
            && let Ok(vouch) = (Message::Vouch { member: friend, in_lobby: true }).encode()
        {
            let _ = TransportSender::send(self, host, vouch, Delivery::Reliable);
        }
    }

    pub fn member_links(&self) -> Vec<PeerId> {
        self.lock().peer_links.iter().copied().collect()
    }

    /// Returned events go to the core like anything from `filter`.
    pub fn set_route(&self, member: PeerId, via: PeerId) -> Vec<TransportEvent> {
        let reach = {
            let mut s = self.lock();
            s.via.insert(member, via);
            if let Some(Role::Member { host: None }) = s.role {
                s.role = Some(Role::Member { host: Some(member) });
            }
            Self::host_of(&s) == Some(member) && s.direct.contains_key(&via)
        };
        if reach { self.reach_host(member, via) } else { Vec::new() }
    }

    pub fn clear_route(&self, member: PeerId) {
        self.lock().via.remove(&member);
    }

    pub fn links(&self) -> Vec<PeerId> {
        self.lock().direct.keys().copied().collect()
    }

    pub fn relay_of(&self, member: PeerId) -> Option<PeerId> {
        self.lock().bound.get(&member).copied()
    }

    pub fn route_of(&self, member: PeerId) -> Option<PeerId> {
        self.lock().via.get(&member).copied()
    }

    /// Called with (member, relay, proof). Without a rule (tests) the first envelope binds.
    pub fn set_admission(&self, rule: Admission) {
        self.lock().admission = Some(rule);
    }

    pub fn admit(&self, member: PeerId, ok: bool) -> Vec<TransportEvent> {
        let mut s = self.lock();
        let Some(waiting) = s.awaiting.remove(&member) else { return Vec::new() };
        if !ok || !s.direct.contains_key(&waiting.via) {
            s.sealing.remove(&member);
            s.salts.remove(&member);
            return Vec::new();
        }
        s.bound.insert(member, waiting.via);
        let mut out = vec![TransportEvent::PeerConnected(member)];
        out.extend(waiting.queue.into_iter().map(|inner| TransportEvent::Message(member, inner)));
        out
    }

    pub fn expect_ticket(&self) {
        self.lock().expect_ticket = true;
    }

    pub fn host(&self) -> Option<PeerId> {
        Self::host_of(&self.lock())
    }

    pub fn is_host(&self) -> bool {
        Self::is_host_role(&self.lock())
    }

    pub fn set_link_caps(&self, peer: PeerId, capabilities: u32) {
        self.lock().caps.insert(peer, capabilities);
    }

    /// With a rule set, nothing the host says reaches the core until its proof passes.
    pub fn set_verify(&self, rule: Admission) {
        self.lock().verify = Some(rule);
    }

    /// Must go out before anything the core says; call `admit` right after.
    pub fn introduce_to(&self, member: PeerId, ticket: Bytes) {
        let (target, salt, my_epk) = {
            let mut s = self.lock();
            let via = s.awaiting.get(&member).map(|w| w.via).or_else(|| s.bound.get(&member).copied());
            let target = via.and_then(|v| s.direct.get(&v).cloned().map(|link| (v, link)));
            let my_epk = self.key_member(&mut s, member);
            (target, s.my_salt, my_epk)
        };
        let Some((via, link)) = target else { return };
        let Ok(inner) = (Message::Introduce { ticket, salt, epk: my_epk }).encode() else { return };
        let envelope = Message::Routed { from: self.me, to: member, hops: protocol::MAX_HOPS, delivery: Delivery::Reliable, inner: plain_body(&inner) };
        if let Ok(bytes) = envelope.encode() {
            let _ = link.send(via, bytes, Delivery::Reliable);
        }
    }

    /// One key pair per secret the member might hold, until its first sealed envelope says which.
    fn key_member(&self, s: &mut State, member: PeerId) -> [u8; 32] {
        let mut my_epk = [0u8; 32];
        if let Some(Pending { salt: their_salt, epk: their_epk }) = s.salts.remove(&member) {
            let my_salt = s.my_salt;
            let mut pairs: Vec<KeyPair> = [&s.password, &s.token]
                .into_iter()
                .filter(|secret| !secret.is_empty())
                .map(|secret| derive_keys(secret, &their_salt, &my_salt, member, self.me, true))
                .collect();
            // Open lobby: key on the X25519 secret so a relay cannot read or forge envelopes.
            if let Some((private, public)) = gen_eph() {
                my_epk = public;
                if s.password.is_empty() {
                    if let Some(dh) = agree_dh(private, &their_epk) {
                        pairs.push(derive_keys(&dh, &their_salt, &my_salt, member, self.me, true));
                    }
                }
            }
            let sealing = if pairs.is_empty() { Sealing::Plain } else { Sealing::Candidates(pairs) };
            s.sealing.insert(member, sealing);
        }
        my_epk
    }

    /// Introduces go over the Steam-authenticated direct link, so the relay never sees salts or keys.
    fn on_move_introduce(&self, peer: PeerId, data: Bytes) -> Vec<TransportEvent> {
        let Ok(Message::Introduce { ticket, salt, epk }) = Message::decode(data) else { return Vec::new() };
        let mut s = self.lock();
        if Self::is_host_role(&s) {
            let Some(via) = <[u8; 8]>::try_from(&ticket[..]).ok().map(u64::from_be_bytes) else { return Vec::new() };
            if via == peer || !s.direct.contains_key(&via) || s.bound.contains_key(&peer) || s.moves.contains_key(&peer) {
                return Vec::new();
            }
            s.salts.insert(peer, Pending { salt, epk });
            let my_epk = self.key_member(&mut s, peer);
            let my_salt = s.my_salt;
            s.moves.insert(peer, Move::new(Some(via), None, MovePhase::Admitted));
            let link = s.direct.get(&peer).cloned();
            drop(s);
            if let (Some(link), Ok(back)) = (link, (Message::Introduce { ticket: Bytes::new(), salt: my_salt, epk: my_epk }).encode()) {
                let _ = link.send(peer, back, Delivery::Reliable);
            }
        } else if Self::host_of(&s) == Some(peer) && s.moves.get(&peer).is_some_and(|m| m.phase == MovePhase::Preparing && m.new_via.is_some()) {
            let sealing = self.host_sealing(&mut s, peer, &salt, &epk);
            s.sealing.insert(peer, sealing);
            s.to_switch.push(peer);
        }
        Vec::new()
    }

    pub fn admit_host(&self, ok: bool) -> Vec<TransportEvent> {
        let mut s = self.lock();
        let Some(host) = Self::host_of(&s) else { return Vec::new() };
        if s.host_queue.is_none() {
            return Vec::new();
        }
        Self::host_verdict(&mut s, host, ok)
    }

    fn host_verdict(s: &mut State, host: PeerId, ok: bool) -> Vec<TransportEvent> {
        let queue = s.host_queue.take().unwrap_or_default();
        let held = std::mem::take(&mut s.host_held);
        if ok {
            let mut out = Vec::new();
            if held {
                out.push(TransportEvent::PeerConnected(host));
            }
            out.extend(queue.into_iter().map(|inner| TransportEvent::Message(host, inner)));
            out
        } else {
            s.via.remove(&host);
            s.sealing.remove(&host);
            vec![TransportEvent::PeerDisconnected(host, "host proof refused".into())]
        }
    }

    pub fn set_ticket(&self, ticket: Bytes) -> Vec<TransportEvent> {
        let (pending, host, via) = {
            let mut s = self.lock();
            s.ticket = Some(ticket);
            let host = Self::host_of(&s);
            let via = host.and_then(|h| s.via.get(&h).copied());
            (std::mem::take(&mut s.host_pending), host, via)
        };
        match (pending, host, via) {
            (true, Some(host), Some(via)) => self.reach_host(host, via),
            _ => Vec::new(),
        }
    }

    fn reach_host(&self, host: PeerId, via: PeerId) -> Vec<TransportEvent> {
        let (ticket, link, salt, held, my_epk) = {
            let mut s = self.lock();
            if s.expect_ticket && s.ticket.is_none() {
                s.host_pending = true;
                return Vec::new();
            }
            // With a rule for the host's proof, the core meets the host only once it has proven
            // itself, and what the host says before that waits.
            let held = s.verify.is_some();
            if held && s.host_queue.is_none() {
                s.host_queue = Some(Vec::new());
                s.host_held = true;
            }
            let my_epk = s.ensure_eph(host);
            (s.ticket.clone(), s.direct.get(&via).cloned(), s.my_salt, held, my_epk)
        };
        if let (Some(ticket), Some(link)) = (ticket, link) {
            let inner = match (Message::Introduce { ticket, salt, epk: my_epk }).encode() {
                Ok(inner) => inner,
                Err(_) => return Vec::new(),
            };
            let envelope = Message::Routed { from: self.me, to: host, hops: protocol::MAX_HOPS, delivery: Delivery::Reliable, inner: plain_body(&inner) };
            if let Ok(bytes) = envelope.encode() {
                let _ = link.send(via, bytes, Delivery::Reliable);
            }
        }
        if held { Vec::new() } else { vec![TransportEvent::PeerConnected(host)] }
    }

    pub fn filter(&self, ev: TransportEvent, link: &Arc<dyn TransportSender>) -> Vec<TransportEvent> {
        self.expire_moves();
        let mut out = self.filter_event(ev, link);
        out.extend(self.run_switches());
        out
    }

    fn filter_event(&self, ev: TransportEvent, link: &Arc<dyn TransportSender>) -> Vec<TransportEvent> {
        match ev {
            TransportEvent::PeerConnected(peer) => {
                {
                    let mut s = self.lock();
                    if Self::host_of(&s) == Some(peer) {
                        s.host_quiet = false;
                    }
                }
                self.on_connected(peer, link)
            }
            TransportEvent::Host(host) => {
                // The id dialed was a member's. Left as it is, the real host's link would be taken
                // for one more member's and the core would never greet it.
                let mut s = self.lock();
                if let Some(Role::Member { host: named }) = &mut s.role {
                    *named = Some(host);
                }
                Vec::new()
            }
            TransportEvent::PeerDisconnected(peer, reason) => self.on_disconnected(peer, reason),
            TransportEvent::Message(peer, data) => {
                if protocol::is_routed(&data) {
                    self.on_routed(peer, data)
                } else if protocol::is_link_down(&data) {
                    self.on_link_down(peer, data)
                } else if protocol::is_cap_toward(&data) {
                    self.on_cap_toward(peer, data)
                } else if protocol::is_introduce(&data) {
                    self.on_move_introduce(peer, data)
                } else if let Some(lanes) = protocol::path_mark_lanes(&data) {
                    let mut s = self.lock();
                    let is_host = Self::is_host_role(&s);
                    Self::note_mark(&mut s, is_host, peer, None, lanes);
                    Vec::new()
                } else if {
                    let mut s = self.lock();
                    let is_host = Self::is_host_role(&s);
                    let from_host = Self::host_of(&s) == Some(peer);
                    (is_host || from_host) && Self::hold_if_moving(&mut s, is_host, peer, None, &data)
                } {
                    Vec::new()
                } else if protocol::is_peer_link(&data) {
                    self.on_peer_link(peer, protocol::is_peer_link_ack(&data))
                } else if let Some(out) = self.redirect_stray_hello(peer, &data) {
                    out
                } else if let Some(out) = self.from_member(peer, &data) {
                    out
                } else if self.core_visible(peer) {
                    vec![TransportEvent::Message(peer, data)]
                } else {
                    Vec::new()
                }
            }
            TransportEvent::SessionBoundary => vec![TransportEvent::SessionBoundary],
            // A receive rate is about a direct link; only a peer the core can see gets to hear it.
            TransportEvent::Receiving { peer, unacked_secs, .. } => {
                if self.core_visible(peer) {
                    return vec![ev];
                }
                // The host's traffic rides this member's link, so one that takes none of our data has
                // lost the host; dropping it lets the core hear that and reconnect.
                if unacked_secs >= crate::REDIAL_AFTER_SILENT.as_secs() as u32 && self.carries_host(peer) {
                    link.disconnect(peer);
                }
                Vec::new()
            }
        }
    }

    fn on_connected(&self, peer: PeerId, link: &Arc<dyn TransportSender>) -> Vec<TransportEvent> {
        let routed_host = {
            let mut s = self.lock();
            s.direct.insert(peer, link.clone());
            s.peer_links.remove(&peer);
            let role = s.role;
            match role {
                Some(Role::Host) | None => return vec![TransportEvent::PeerConnected(peer)],
                Some(Role::Member { host: None }) => {
                    s.role = Some(Role::Member { host: Some(peer) });
                    return vec![TransportEvent::PeerConnected(peer)];
                }
                Some(Role::Member { host: Some(host) }) if host == peer => {
                    return vec![TransportEvent::PeerConnected(peer)];
                }
                Some(Role::Member { host: Some(host) }) if s.via.get(&host) == Some(&peer) => host,
                Some(Role::Member { host }) => {
                    let move_to = host.filter(|h| s.moves.get(h).is_some_and(|m| m.phase == MovePhase::Preparing && m.new_via == Some(peer)));
                    drop(s);
                    let _ = link.send(peer, protocol::peer_link_hello(), Delivery::Reliable);
                    if let Some(host) = move_to {
                        self.introduce_move(host, peer);
                    }
                    return Vec::new();
                }
            }
        };
        let _ = link.send(peer, protocol::peer_link_hello(), Delivery::Reliable);
        self.reach_host(routed_host, peer)
    }

    fn on_peer_link(&self, peer: PeerId, ack: bool) -> Vec<TransportEvent> {
        let reply = {
            let mut s = self.lock();
            if Self::host_of(&s).is_none_or(|host| host == peer) || !s.members.contains(&peer) {
                return Vec::new();
            }
            let Some(link) = s.direct.get(&peer).cloned() else { return Vec::new() };
            if ack {
                s.peer_links.insert(peer);
                return Vec::new();
            }
            link
        };
        let _ = reply.send(peer, protocol::peer_link_ack(), Delivery::Reliable);
        Vec::new()
    }

    /// A player who dialed us as if we were the host learns whom to join instead.
    fn redirect_stray_hello(&self, peer: PeerId, data: &[u8]) -> Option<Vec<TransportEvent>> {
        if !protocol::is_hello(data) {
            return None;
        }
        let (host, link, vouches) = {
            let s = self.lock();
            let host = Self::host_of(&s).filter(|h| *h != peer)?;
            let vouches = s.vouches.clone().filter(|_| s.caps.get(&host).is_some_and(|c| c & protocol::CAP_VOUCH != 0));
            (host, s.direct.get(&peer).cloned()?, vouches)
        };
        // Before the redirect, so the host knows the player by the time it dials.
        if vouches.is_some_and(|ours| ours(peer))
            && let Ok(vouch) = (Message::Vouch { member: peer, in_lobby: false }).encode()
        {
            let _ = TransportSender::send(self, host, vouch, Delivery::Reliable);
        }
        // With no link to the host ourselves we are no way in for the player, only the one who
        // knows whom to dial.
        let knows_away = matches!(Message::decode(Bytes::copy_from_slice(data)), Ok(Message::Hello { capabilities }) if capabilities & protocol::CAP_HOST_AWAY != 0);
        let away = self.next_hop(host).is_none() || self.lock().host_quiet;
        let reply = if knows_away && away { Message::HostAway { host } } else { Message::Redirect { host } };
        if let Ok(reply) = reply.encode() {
            let _ = link.send(peer, reply, Delivery::Reliable);
        }
        Some(Vec::new())
    }

    fn from_member(&self, peer: PeerId, data: &[u8]) -> Option<Vec<TransportEvent>> {
        let host = {
            let s = self.lock();
            let host = Self::host_of(&s).filter(|h| *h != peer)?;
            // Older members can start sending after they see a hello or ack.
            (s.direct.contains_key(&peer) && s.members.contains(&peer)).then_some(host)?
        };
        if protocol::addon_dgram_to(data)? != self.me {
            return Some(Vec::new());
        }
        Some(vec![TransportEvent::Message(host, protocol::addon_dgram_from(data, peer)?)])
    }

    fn member_shortcut(&self, peer: PeerId, data: &Bytes, delivery: Delivery, stream: u32) -> Option<Result<(), SendError>> {
        let to = protocol::addon_dgram_to(data).filter(|to| *to != 0 && *to != self.me)?;
        let (link, ask) = {
            let mut s = self.lock();
            if Self::host_of(&s) != Some(peer) || !s.members.contains(&to) {
                return None;
            }
            if s.peer_links.contains(&to) {
                (s.direct.get(&to).cloned(), None)
            } else if Self::should_ask(&mut s, self.me, to) {
                (None, s.want_link.clone())
            } else {
                (None, None)
            }
        };
        if let Some(ask) = ask {
            ask(to);
        }
        match link?.send_on(to, data.clone(), delivery, stream) {
            Err(SendError::NotConnected | SendError::Closed) => None,
            sent => Some(sent),
        }
    }

    fn on_disconnected(&self, peer: PeerId, reason: String) -> Vec<TransportEvent> {
        let (out, others) = {
            let mut s = self.lock();
            s.direct.remove(&peer);
            s.peer_links.remove(&peer);
            s.held.remove(&peer);
            let mut out = Vec::new();
            if self.core_visible_locked(&s, peer) && !Self::routed_around(&s, peer) {
                out.push(TransportEvent::PeerDisconnected(peer, reason.clone()));
            }
            out.extend(self.lost_through(&mut s, peer, &reason));
            let others: Vec<(PeerId, Arc<dyn TransportSender>)> =
                s.direct.iter().map(|(n, link)| (*n, link.clone())).collect();
            // A member link that ended while the member is still in the session is asked for
            // again: nothing else would, until the next change of the roster.
            let again = s.members.contains(&peer) && Self::host_of(&s) != Some(peer) && Self::should_ask(&mut s, self.me, peer);
            if again && let Some(ask) = s.want_link.clone() {
                drop(s);
                ask(peer);
            }
            (out, others)
        };
        // Anyone reaching `peer` through us has lost it too; they decide what that means for them.
        if let Ok(notice) = (Message::LinkDown { member: peer }).encode() {
            for (n, link) in others {
                self.send_or_hold(n, link, notice.clone());
            }
        }
        out
    }

    fn on_link_down(&self, neighbour: PeerId, data: Bytes) -> Vec<TransportEvent> {
        let Ok(Message::LinkDown { member }) = Message::decode(data) else { return Vec::new() };
        if member == self.me {
            return Vec::new();
        }
        let mut s = self.lock();
        let reason = format!("{neighbour} lost its link");
        let mut out = Vec::new();
        if s.awaiting.get(&member).is_some_and(|w| w.via == neighbour) {
            s.awaiting.remove(&member);
            s.salts.remove(&member);
            s.sealing.remove(&member);
        }
        if s.bound.get(&member) == Some(&neighbour) {
            s.bound.remove(&member);
            s.sealing.remove(&member);
            out.push(TransportEvent::PeerDisconnected(member, reason.clone()));
        }
        if s.via.get(&member) == Some(&neighbour) {
            s.via.remove(&member);
            if Self::host_of(&s) == Some(member) {
                Self::forget_host(&mut s, member);
                out.push(TransportEvent::PeerDisconnected(member, reason));
            }
        }
        out
    }

    fn forget_host(s: &mut State, host: PeerId) {
        s.host_queue = None;
        s.host_held = false;
        s.sealing.remove(&host);
    }

    fn lost_through(&self, s: &mut State, peer: PeerId, reason: &str) -> Vec<TransportEvent> {
        let mut out = Vec::new();
        let unanswered: Vec<PeerId> = s.awaiting.iter().filter(|(_, w)| w.via == peer).map(|(m, _)| *m).collect();
        for m in unanswered {
            s.awaiting.remove(&m);
            s.salts.remove(&m);
            s.sealing.remove(&m);
        }
        let orphans: Vec<PeerId> = s.bound.iter().filter(|(_, via)| **via == peer).map(|(m, _)| *m).collect();
        for m in orphans {
            s.bound.remove(&m);
            s.sealing.remove(&m);
            s.moves.remove(&m);
            // One that moved onto the relay still has its old link.
            if !s.direct.contains_key(&m) {
                out.push(TransportEvent::PeerDisconnected(m, format!("relay {peer} lost: {reason}")));
            }
        }
        let unrouted: Vec<PeerId> = s.via.iter().filter(|(_, via)| **via == peer).map(|(m, _)| *m).collect();
        for m in unrouted {
            s.via.remove(&m);
            s.moves.remove(&m);
            if Self::host_of(s) == Some(m) && !s.direct.contains_key(&m) {
                Self::forget_host(s, m);
                out.push(TransportEvent::PeerDisconnected(m, format!("relay {peer} lost: {reason}")));
            }
        }
        out
    }

    fn on_routed(&self, neighbour: PeerId, data: Bytes) -> Vec<TransportEvent> {
        let Ok(Message::Routed { from, to, hops, delivery, inner }) = Message::decode(data) else {
            return Vec::new();
        };
        if inner.is_empty() {
            return Vec::new();
        }
        if from == self.me || from == 0 {
            return Vec::new();
        }
        if to == self.me {
            return self.unwrap(neighbour, from, inner);
        }
        self.forward(neighbour, from, to, hops, delivery, inner);
        Vec::new()
    }

    /// The first envelope from a member binds it to its neighbour; on a member only the host
    /// may speak through a relay.
    fn unwrap(&self, neighbour: PeerId, from: PeerId, body: Bytes) -> Vec<TransportEvent> {
        let mut out = Vec::new();
        let mut s = self.lock();
        // A plain body is only taken while nothing from them has been sealed yet.
        let Some(inner) = open_body(&mut s, from, self.me, body) else { return out };
        let introduce = protocol::is_introduce(&inner);
        if Self::is_host_role(&s) {
            match s.bound.get(&from) {
                Some(via) if *via != neighbour => return out,
                Some(_) => {}
                None => {
                    // A member with a direct link arrives here only by a move.
                    if s.direct.contains_key(&from) {
                        if let Some(mv) = s.moves.get_mut(&from).filter(|m| m.new_via == Some(neighbour))
                            && !introduce
                            && mv.held.len() < MOVE_HELD
                        {
                            mv.held.push(inner);
                        }
                        return out;
                    }
                    if let Some(waiting) = s.awaiting.get_mut(&from) {
                        if waiting.via == neighbour && !introduce && waiting.queue.len() < AWAIT_QUEUE {
                            waiting.queue.push(inner);
                        }
                        return out;
                    }
                    match s.admission.clone() {
                        None => {}
                        Some(rule) => {
                            if !introduce {
                                return out;
                            }
                            let Ok(Message::Introduce { ticket, salt, epk }) = Message::decode(inner.clone()) else { return out };
                            s.salts.insert(from, Pending { salt, epk });
                            match rule(from, neighbour, &ticket) {
                                Verdict::Allow => {}
                                Verdict::Deny => {
                                    s.salts.remove(&from);
                                    return out;
                                }
                                Verdict::Pending => {
                                    s.awaiting.insert(from, Awaiting { via: neighbour, queue: Vec::new() });
                                    return out;
                                }
                            }
                        }
                    }
                    s.bound.insert(from, neighbour);
                    out.push(TransportEvent::PeerConnected(from));
                }
            }
            if let Some(lanes) = protocol::path_mark_lanes(&inner) {
                Self::note_mark(&mut s, true, from, Some(neighbour), lanes);
                return out;
            }
        } else {
            let host = Self::host_of(&s);
            let leaving = s.moves.get(&from).is_some_and(|m| m.old_via == Some(neighbour));
            if host != Some(from) || !(s.via.get(&from) == Some(&neighbour) || leaving) {
                return out;
            }
            if let Some(lanes) = protocol::path_mark_lanes(&inner) {
                Self::note_mark(&mut s, false, from, Some(neighbour), lanes);
                return out;
            }
            if Self::hold_if_moving(&mut s, false, from, Some(neighbour), &inner) {
                return out;
            }
            // The host's own proof, then everything it says until the proof is checked.
            if let Some(queue) = s.host_queue.as_mut() {
                if introduce {
                    let Ok(Message::Introduce { ticket, salt, epk }) = Message::decode(inner) else { return out };
                    let Some(rule) = s.verify.clone() else { return out };
                    let sealing = self.host_sealing(&mut s, from, &salt, &epk);
                    if matches!(sealing, Sealing::Keyed(_)) {
                        // Nothing from before the proof counts.
                        s.host_queue = Some(Vec::new());
                    }
                    s.sealing.insert(from, sealing);
                    match rule(from, neighbour, &ticket) {
                        Verdict::Allow => out.extend(Self::host_verdict(&mut s, from, true)),
                        Verdict::Deny => out.extend(Self::host_verdict(&mut s, from, false)),
                        Verdict::Pending => {}
                    }
                    return out;
                }
                if queue.len() < AWAIT_QUEUE {
                    queue.push(inner);
                }
                return out;
            }
        }
        // A proof is for the mesh, never for the core.
        if !introduce {
            out.push(TransportEvent::Message(from, inner));
        }
        out
    }

    /// No password: the X25519 secret, so an open lobby still seals against the relay.
    fn host_sealing(&self, s: &mut State, host: PeerId, salt: &[u8; 16], epk: &[u8; 32]) -> Sealing {
        let secret = if !s.password.is_empty() {
            Some(s.password.clone())
        } else {
            s.eph.remove(&host).and_then(|(private, _)| agree_dh(private, epk)).map(|dh| dh.to_vec())
        };
        match secret {
            Some(secret) => Sealing::Keyed(Keys::new(derive_keys(&secret, &s.my_salt, salt, self.me, host, false))),
            None => Sealing::Plain,
        }
    }

    fn forward(&self, neighbour: PeerId, from: PeerId, to: PeerId, hops: u8, delivery: Delivery, inner: Bytes) {
        if hops == 0 {
            return;
        }
        let Some((next, link)) = self.next_hop(to) else { return };
        {
            let s = self.lock();
            if !s.relay || next == from || !Self::can_carry(&s, next) {
                return;
            }
            // The claimed origin of an envelope we relay, when it is one of our own direct
            // neighbours (the host, or a member behind us), must have arrived on that neighbour's
            // link. Otherwise it is a member on this relay forging another's or the host's `from`.
            if s.direct.contains_key(&from) && from != neighbour {
                return;
            }
        }
        let Ok(bytes) = (Message::Routed { from, to, hops: hops - 1, delivery, inner }).encode() else { return };
        match delivery {
            Delivery::Reliable => self.send_or_hold(next, link, bytes),
            _ => {
                let _ = link.send(next, bytes, delivery);
            }
        }
    }

    /// A reliable envelope for someone else is never dropped on a full lane: it waits, in order,
    /// behind any already waiting for that hop.
    fn send_or_hold(&self, next: PeerId, link: Arc<dyn TransportSender>, bytes: Bytes) {
        {
            let mut s = self.lock();
            if let Some(held) = s.held.get_mut(&next) {
                Self::hold(held, bytes);
                return;
            }
        }
        if let Err(SendError::Backpressure) = link.send(next, bytes.clone(), Delivery::Reliable) {
            let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
            let mut s = self.lock();
            let fresh = !s.held.contains_key(&next);
            Self::hold(s.held.entry(next).or_default(), bytes);
            if fresh {
                runtime.spawn(flush_held(self.this.clone(), next, link));
            }
        }
    }

    fn hold(held: &mut Held, bytes: Bytes) {
        if held.bytes + bytes.len() > HELD_MAX {
            return;
        }
        held.bytes += bytes.len();
        held.queue.push_back(bytes);
    }

    /// Caps only flow down from the host, so one is taken only from the neighbour we reach the
    /// host through; otherwise a member could throttle someone else.
    fn on_cap_toward(&self, from: PeerId, data: Bytes) -> Vec<TransportEvent> {
        let Ok(Message::CapToward { member, kbps }) = Message::decode(data) else {
            return Vec::new();
        };
        let host = match self.lock().role {
            Some(Role::Member { host: Some(h) }) => h,
            _ => return Vec::new(),
        };
        if self.next_hop(host).map(|(up, _)| up) != Some(from) {
            return Vec::new();
        }
        if let Some((next, link)) = self.next_hop(member) {
            if next == member {
                link.set_send_cap(member, kbps);
            } else if let Ok(bytes) = (Message::CapToward { member, kbps }).encode() {
                self.send_or_hold(next, link, bytes);
            }
        }
        Vec::new()
    }

    /// A peer moved onto a relay keeps its idle direct link, so the picked route must win.
    fn next_hop(&self, to: PeerId) -> Option<(PeerId, Arc<dyn TransportSender>)> {
        let s = self.lock();
        if let Some(via) = s.via.get(&to).or_else(|| s.bound.get(&to))
            && let Some(link) = s.direct.get(via)
        {
            return Some((*via, link.clone()));
        }
        s.direct.get(&to).map(|link| (to, link.clone()))
    }

    fn routed_around(s: &State, peer: PeerId) -> bool {
        s.via.get(&peer).or_else(|| s.bound.get(&peer)).is_some_and(|v| *v != peer && s.direct.contains_key(v))
    }

    /// `None` moves back onto the direct link.
    pub fn begin_move(&self, via: Option<PeerId>) -> MoveStart {
        {
            let mut s = self.lock();
            let Some(host) = Self::host_of(&s) else { return MoveStart::Unsupported };
            if s.moves.contains_key(&host) {
                return MoveStart::Busy;
            }
            if !s.direct.contains_key(&host) {
                return MoveStart::Unsupported;
            }
            let now = s.via.get(&host).copied();
            if now == via {
                return MoveStart::Already;
            }
            match (now, via) {
                (None, Some(relay)) if relay != host => {
                    s.moves.insert(host, Move::new(Some(relay), None, MovePhase::Preparing));
                }
                (Some(relay), None) => {
                    s.moves.insert(host, Move::new(None, Some(relay), MovePhase::Preparing));
                    s.to_switch.push(host);
                }
                _ => return MoveStart::Unsupported,
            }
        }
        if let Some(relay) = via {
            self.introduce_move(self.host().unwrap_or_default(), relay);
        }
        MoveStart::Started(self.run_switches())
    }

    fn introduce_move(&self, host: PeerId, via: PeerId) {
        let (link, salt, my_epk) = {
            let mut s = self.lock();
            if !s.direct.contains_key(&via) {
                return;
            }
            let my_epk = s.ensure_eph(host);
            (s.direct.get(&host).cloned(), s.my_salt, my_epk)
        };
        let Some(link) = link else { return };
        let Ok(intro) = (Message::Introduce { ticket: Bytes::copy_from_slice(&via.to_be_bytes()), salt, epk: my_epk }).encode() else { return };
        let _ = link.send(host, intro, Delivery::Reliable);
    }

    fn note_mark(s: &mut State, is_host: bool, peer: PeerId, arrived: Option<PeerId>, lanes: u8) {
        if is_host && !s.moves.contains_key(&peer) {
            // Marked on the relay path: the member is moving back to its direct link.
            let Some(via) = s.bound.get(&peer).copied().filter(|v| Some(*v) == arrived) else { return };
            s.moves.insert(peer, Move::new(None, Some(via), MovePhase::Admitted));
        }
        let Some(mv) = s.moves.get_mut(&peer) else { return };
        if mv.old_via != arrived || mv.phase == MovePhase::Preparing {
            return;
        }
        mv.marks += 1;
        mv.lanes = Some(lanes);
        if mv.marks >= u32::from(lanes) {
            s.to_switch.push(peer);
        }
    }

    /// Held until the old path drains, so nothing overtakes.
    fn hold_if_moving(s: &mut State, is_host: bool, peer: PeerId, arrived: Option<PeerId>, data: &Bytes) -> bool {
        if is_host && arrived.is_none() && !s.moves.contains_key(&peer) {
            if let Some(via) = s.bound.get(&peer).copied().filter(|_| s.direct.contains_key(&peer)) {
                s.moves.insert(peer, Move::new(None, Some(via), MovePhase::Admitted));
            }
        }
        match s.moves.get_mut(&peer) {
            Some(mv) if mv.new_via == arrived && mv.phase != MovePhase::Preparing => {
                if mv.held.len() < MOVE_HELD {
                    mv.held.push(data.clone());
                }
                true
            }
            _ => false,
        }
    }

    fn send_marks(&self, peer: PeerId, path: Option<PeerId>) {
        let hop = path.unwrap_or(peer);
        let Some(link) = self.lock().direct.get(&hop).cloned() else { return };
        let lanes = link.lanes().clamp(1, u8::MAX as usize);
        let mark = protocol::path_mark(lanes as u8);
        for lane in 0..lanes {
            let bytes = if hop == peer {
                mark.clone()
            } else {
                let inner = seal_body(&mut self.lock(), self.me, peer, &mark);
                match (Message::Routed { from: self.me, to: peer, hops: protocol::MAX_HOPS, delivery: Delivery::Reliable, inner }).encode() {
                    Ok(bytes) => bytes,
                    Err(_) => return,
                }
            };
            let _ = link.send_on_lane(hop, bytes, lane);
        }
    }

    fn run_switches(&self) -> Vec<TransportEvent> {
        let mut out = Vec::new();
        let ready = std::mem::take(&mut self.lock().to_switch);
        for peer in ready {
            let (is_host, phase, new_via) = {
                let s = self.lock();
                let Some(mv) = s.moves.get(&peer) else { continue };
                (Self::is_host_role(&s), mv.phase, mv.new_via)
            };
            let switch_ours = matches!((is_host, phase), (false, MovePhase::Preparing) | (true, MovePhase::Admitted));
            if switch_ours {
                let _gate = self.path_gate.write().unwrap_or_else(|p| p.into_inner());
                let old = {
                    let s = self.lock();
                    if is_host { s.bound.get(&peer).copied() } else { s.via.get(&peer).copied() }
                };
                self.send_marks(peer, old);
                let mut s = self.lock();
                let routes = if is_host { &mut s.bound } else { &mut s.via };
                match new_via {
                    Some(v) => routes.insert(peer, v),
                    None => routes.remove(&peer),
                };
                if !is_host {
                    if let Some(mv) = s.moves.get_mut(&peer) {
                        mv.phase = MovePhase::Switched;
                        mv.since = Instant::now();
                    }
                    continue;
                }
            }
            if let Some(mv) = self.lock().moves.remove(&peer) {
                out.extend(mv.held.into_iter().map(|inner| TransportEvent::Message(peer, inner)));
            }
        }
        out
    }

    /// Past MOVE_WAIT a move finishes anyway; one never proven is dropped.
    fn expire_moves(&self) {
        let mut s = self.lock();
        let mut dropped = Vec::new();
        let mut due = Vec::new();
        for (peer, mv) in &s.moves {
            if mv.since.elapsed() < MOVE_WAIT {
                continue;
            }
            match mv.phase {
                MovePhase::Preparing => dropped.push(*peer),
                MovePhase::Admitted if mv.new_via.is_some() && mv.marks == 0 => dropped.push(*peer),
                _ => due.push(*peer),
            }
        }
        for peer in dropped {
            if s.moves.remove(&peer).is_some_and(|m| m.phase == MovePhase::Preparing) {
                s.failed_moves.push(peer);
            }
        }
        for peer in due {
            if !s.to_switch.contains(&peer) {
                s.to_switch.push(peer);
            }
        }
    }

    pub fn take_failed_moves(&self) -> Vec<PeerId> {
        std::mem::take(&mut self.lock().failed_moves)
    }

    pub fn routes(&self) -> Vec<(PeerId, PeerId)> {
        let s = self.lock();
        s.via.iter().chain(s.bound.iter()).map(|(p, v)| (*p, *v)).collect()
    }

    /// True when `member`'s link is the only way to our host.
    fn carries_host(&self, member: PeerId) -> bool {
        let host = Self::host_of(&self.lock());
        host.and_then(|h| self.carries_host_via(h)).is_some_and(|(via, _)| via == member)
    }

    /// The member and its link our host is reached through, when `host` is ours and not linked directly.
    fn carries_host_via(&self, host: PeerId) -> Option<(PeerId, Arc<dyn TransportSender>)> {
        let s = self.lock();
        if Self::host_of(&s) != Some(host) || s.direct.contains_key(&host) {
            return None;
        }
        let via = *s.via.get(&host)?;
        Some((via, s.direct.get(&via)?.clone()))
    }

    fn core_visible(&self, peer: PeerId) -> bool {
        self.core_visible_locked(&self.lock(), peer)
    }

    /// Unknown caps are fine: a relay link has no handshake.
    fn can_carry(s: &State, next: PeerId) -> bool {
        s.caps.get(&next).is_none_or(|c| c & protocol::CAP_MESH != 0)
    }

    fn core_visible_locked(&self, s: &State, peer: PeerId) -> bool {
        match s.role {
            Some(Role::Host) | None => true,
            // Unknown host: the dialed peer is the host-to-be, else a failed dial hangs the join.
            Some(Role::Member { host }) => host.is_none_or(|h| h == peer),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Mesh {
    fn end_link(&self, peer: PeerId, why: Option<&'static str>) {
        // Only the relaying member's link can end a host reached through it, and its loss reaches the core.
        if let Some((via, link)) = self.carries_host_via(peer) {
            link.disconnect(via);
            return;
        }
        let link = {
            let mut s = self.lock();
            s.bound.remove(&peer);
            s.via.remove(&peer);
            s.sealing.remove(&peer);
            s.direct.get(&peer).cloned()
        };
        match (link, why) {
            (Some(link), Some(why)) => link.refuse(peer, why),
            (Some(link), None) => link.disconnect(peer),
            (None, _) => {}
        }
    }
}

impl TransportSender for Mesh {
    fn send(&self, peer: PeerId, data: Bytes, delivery: Delivery) -> Result<(), SendError> {
        self.send_on(peer, data, delivery, 0)
    }

    fn send_on(&self, peer: PeerId, data: Bytes, delivery: Delivery, stream: u32) -> Result<(), SendError> {
        if let Some(sent) = self.member_shortcut(peer, &data, delivery, stream) {
            return sent;
        }
        let _gate = self.path_gate.read().unwrap_or_else(|p| p.into_inner());
        let Some((next, link)) = self.next_hop(peer) else { return Err(SendError::NotConnected) };
        if next == peer {
            return link.send_on(peer, data, delivery, stream);
        }
        let inner = {
            let mut s = self.lock();
            if !Self::can_carry(&s, next) {
                return Err(SendError::NotConnected);
            }
            seal_body(&mut s, self.me, peer, &data)
        };
        let envelope = Message::Routed { from: self.me, to: peer, hops: protocol::MAX_HOPS, delivery, inner };
        let bytes = envelope.encode().map_err(|_| SendError::Closed)?;
        link.send_on(next, bytes, delivery, stream)
    }

    fn writable(&self, peer: PeerId) -> Arc<Notify> {
        match self.next_hop(peer) {
            Some((next, link)) => link.writable(next),
            None => {
                self.idle.notify_one();
                self.idle.clone()
            }
        }
    }

    fn disconnect(&self, peer: PeerId) {
        self.end_link(peer, None);
    }

    fn refuse(&self, peer: PeerId, why: &'static str) {
        self.end_link(peer, Some(why));
    }

    fn remember_member(&self, peer: PeerId, keep: bool) {
        // Every direct link is the one transport; a relayed member may later come back on it.
        let link = {
            let s = self.lock();
            s.direct.get(&peer).or_else(|| s.direct.values().next()).cloned()
        };
        if let Some(link) = link {
            link.remember_member(peer, keep);
        }
    }

    fn host_quiet(&self, quiet: bool) {
        self.lock().host_quiet = quiet;
    }

    fn standby(&self, peer: PeerId) {
        if let Some((next, link)) = self.next_hop(peer)
            && next == peer
        {
            link.standby(peer);
        }
    }

    fn moves_keep_streams(&self, peer: PeerId) -> bool {
        self.next_hop(peer).is_some_and(|(next, link)| next == peer && link.moves_keep_streams(peer))
    }

    fn redial_relayed(&self, peer: PeerId) {
        // A relayed peer's silence is the relayer's leg, not a link of ours to dial again.
        if let Some((next, link)) = self.next_hop(peer)
            && next == peer
        {
            link.redial_relayed(peer);
        }
    }

    fn set_send_cap(&self, peer: PeerId, kbps: u32) {
        let Some((next, link)) = self.next_hop(peer) else { return };
        if next == peer {
            link.set_send_cap(peer, kbps);
            return;
        }
        // The last leg to a relayed peer belongs to whoever links it directly: a host capping
        // a relayed member hands the request down the chain; a member capping the host paces
        // its own upload link, the one leg its host-bound traffic leaves on.
        let is_host = matches!(self.lock().role, Some(Role::Host));
        if is_host {
            if let Ok(bytes) = (Message::CapToward { member: peer, kbps }).encode() {
                let _ = link.send(next, bytes, Delivery::Reliable);
            }
        } else {
            link.set_send_cap(next, kbps);
        }
    }

    fn peer_received(&self, peer: PeerId, packets_per_sec: u32, bytes_per_sec: u32, quality: f32, out_packets_per_sec: u32) {
        // A relayed member's report describes the relayer's leg to it, not a link of ours.
        if let Some((next, link)) = self.next_hop(peer)
            && next == peer
        {
            link.peer_received(peer, packets_per_sec, bytes_per_sec, quality, out_packets_per_sec);
        }
    }
}

// ---- sealing envelopes against the relay ----

fn plain_body(inner: &[u8]) -> Bytes {
    let mut body = Vec::with_capacity(inner.len() + 1);
    body.push(BODY_PLAIN);
    body.extend_from_slice(inner);
    Bytes::from(body)
}

fn gen_eph() -> Option<(EphemeralPrivateKey, [u8; 32])> {
    let rng = ring::rand::SystemRandom::new();
    let private = EphemeralPrivateKey::generate(&X25519, &rng).ok()?;
    let public = private.compute_public_key().ok()?;
    let bytes: [u8; 32] = public.as_ref().try_into().ok()?;
    Some((private, bytes))
}

/// An all-zero secret (low-order public key, allowed by RFC 7748) is rejected so a relay can't
/// force a key it knows.
fn agree_dh(private: EphemeralPrivateKey, their_public: &[u8; 32]) -> Option<[u8; 32]> {
    let peer = UnparsedPublicKey::new(&X25519, their_public.as_slice());
    agreement::agree_ephemeral(private, &peer, |material| material.try_into().ok())
        .ok()
        .flatten()
        .filter(|secret: &[u8; 32]| secret != &[0u8; 32])
}

/// One key per direction so a message can never be reflected.
fn derive_keys(secret: &[u8], salt_member: &[u8; 16], salt_host: &[u8; 16], member: PeerId, host: PeerId, i_am_host: bool) -> KeyPair {
    struct Len(usize);
    impl ring::hkdf::KeyType for Len {
        fn len(&self) -> usize {
            self.0
        }
    }
    let mut salt = [0u8; 32];
    salt[..16].copy_from_slice(salt_member);
    salt[16..].copy_from_slice(salt_host);
    let member_be = member.to_be_bytes();
    let host_be = host.to_be_bytes();
    let info: [&[u8]; 3] = [b"porthole relay v1", &member_be, &host_be];
    let prk = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, &salt).extract(secret);
    let mut okm = [0u8; 64];
    prk.expand(&info, Len(64)).and_then(|o| o.fill(&mut okm)).expect("hkdf output length is fixed");
    let key = |bytes: &[u8]| LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, bytes).expect("32-byte key"));
    let member_to_host = key(&okm[..32]);
    let host_to_member = key(&okm[32..]);
    if i_am_host {
        KeyPair { to_them: host_to_member, from_them: member_to_host }
    } else {
        KeyPair { to_them: member_to_host, from_them: host_to_member }
    }
}

fn nonce_for(seq: u64, from: PeerId) -> Nonce {
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(&seq.to_be_bytes());
    n[8..].copy_from_slice(&(from as u32).to_be_bytes());
    Nonce::assume_unique_for_key(n)
}

fn aad_for(from: PeerId, to: PeerId) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[..8].copy_from_slice(&from.to_be_bytes());
    a[8..].copy_from_slice(&to.to_be_bytes());
    a
}

fn seal_body(s: &mut State, me: PeerId, to: PeerId, inner: &[u8]) -> Bytes {
    let Some(Sealing::Keyed(keys)) = s.sealing.get_mut(&to) else { return plain_body(inner) };
    keys.seq_out += 1;
    let seq = keys.seq_out;
    let mut buf = Vec::with_capacity(inner.len() + 9 + CHACHA20_POLY1305.tag_len());
    buf.push(BODY_SEALED);
    buf.extend_from_slice(&seq.to_be_bytes());
    let mut ct = inner.to_vec();
    if keys.pair.to_them.seal_in_place_append_tag(nonce_for(seq, me), Aad::from(aad_for(me, to)), &mut ct).is_err() {
        return plain_body(inner);
    }
    buf.extend_from_slice(&ct);
    Bytes::from(buf)
}

/// None: no key opens it, a replay, or plain where sealed is due.
fn open_body(s: &mut State, from: PeerId, me: PeerId, body: Bytes) -> Option<Bytes> {
    match body.first().copied() {
        Some(BODY_PLAIN) => match s.sealing.get(&from) {
            None | Some(Sealing::Plain) => Some(body.slice(1..)),
            // Once a sealing key is set up (even just candidates), a plain body is a downgrade:
            // drop it, so a relay cannot strip the seal and a relay-mate cannot forge in the clear.
            Some(_) => None,
        },
        Some(BODY_SEALED) if body.len() >= 9 => {
            let seq = u64::from_be_bytes(body[1..9].try_into().ok()?);
            let mut ct = body[9..].to_vec();
            let aad = aad_for(from, me);
            if let Some(Sealing::Candidates(pairs)) = s.sealing.get(&from) {
                let guarded = matches!(s.role, Some(Role::Host));
                let now = std::time::Instant::now();
                if guarded && s.tries.wait(from, now).is_some() {
                    return None;
                }
                let chosen = pairs.iter().position(|pair| {
                    let mut trial = ct.clone();
                    pair.from_them.open_in_place(nonce_for(seq, from), Aad::from(aad), &mut trial).is_ok()
                });
                // Nothing opens it: the member holds the wrong secret, and stays unheard.
                let Some(i) = chosen else {
                    if guarded {
                        s.tries.wrong(from, now);
                    }
                    return None;
                };
                s.tries.right(from);
                let Some(Sealing::Candidates(mut pairs)) = s.sealing.remove(&from) else { return None };
                s.sealing.insert(from, Sealing::Keyed(Keys::new(pairs.swap_remove(i))));
            }
            let Some(Sealing::Keyed(keys)) = s.sealing.get_mut(&from) else { return None };
            if !keys.fresh(seq) {
                return None;
            }
            let plain = keys.pair.from_them.open_in_place(nonce_for(seq, from), Aad::from(aad), &mut ct).ok()?;
            let plain = Bytes::copy_from_slice(plain);
            keys.mark(seq);
            Some(plain)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_dial_that_fails_before_connecting_reaches_the_core() {
        let member = Mesh::new(2, None);
        let dyn_link: Arc<dyn TransportSender> = link(&[1]);
        let out = member.filter(TransportEvent::PeerDisconnected(1, "connection problem".into()), &dyn_link);
        assert!(matches!(&out[..], [TransportEvent::PeerDisconnected(1, _)]), "{out:?}");
    }

    use super::*;

    #[derive(Default)]
    struct Recorder {
        sent: Mutex<Vec<(PeerId, Message, Delivery)>>,
        /// Frames the core never decodes.
        raw: Mutex<Vec<(PeerId, Bytes)>>,
        caps: Mutex<Vec<(PeerId, u32)>>,
        reports: Mutex<Vec<PeerId>>,
        redials: Mutex<Vec<PeerId>>,
        disconnects: Mutex<Vec<PeerId>>,
        peers: Vec<PeerId>,
        /// This many sends from now on find the lane full.
        full_for: std::sync::atomic::AtomicUsize,
    }

    impl TransportSender for Recorder {
        fn send(&self, peer: PeerId, data: Bytes, delivery: Delivery) -> Result<(), SendError> {
            if !self.peers.contains(&peer) {
                return Err(SendError::NotConnected);
            }
            let full = self.full_for.load(std::sync::atomic::Ordering::Relaxed);
            if full > 0 {
                self.full_for.store(full - 1, std::sync::atomic::Ordering::Relaxed);
                return Err(SendError::Backpressure);
            }
            match Message::decode(data.clone()) {
                Ok(msg) => self.sent.lock().unwrap().push((peer, msg, delivery)),
                Err(_) => self.raw.lock().unwrap().push((peer, data)),
            }
            Ok(())
        }
        fn writable(&self, _peer: PeerId) -> Arc<Notify> {
            Arc::new(Notify::new())
        }
        fn disconnect(&self, peer: PeerId) {
            self.disconnects.lock().unwrap().push(peer);
        }
        fn set_send_cap(&self, peer: PeerId, kbps: u32) {
            self.caps.lock().unwrap().push((peer, kbps));
        }
        fn peer_received(&self, peer: PeerId, _pps: u32, _bps: u32, _quality: f32, _out_pps: u32) {
            self.reports.lock().unwrap().push(peer);
        }
        fn redial_relayed(&self, peer: PeerId) {
            self.redials.lock().unwrap().push(peer);
        }
    }

    fn link(peers: &[PeerId]) -> Arc<Recorder> {
        Arc::new(Recorder { peers: peers.to_vec(), ..Default::default() })
    }

    fn chat(text: &str) -> Bytes {
        Message::Chat { from: 0, text: text.into() }.encode().unwrap()
    }

    fn routed(from: PeerId, to: PeerId, hops: u8, inner: Bytes) -> Bytes {
        Message::Routed { from, to, hops, delivery: Delivery::Reliable, inner: plain_body(&inner) }.encode().unwrap()
    }

    // A zero epk makes agree_dh reject, so these raw-frame tests run in the clear; sealing is
    // covered by the Introduced-based tests.
    fn intro(ticket: &[u8]) -> Bytes {
        Message::Introduce { ticket: Bytes::copy_from_slice(ticket), salt: [7; 16], epk: [0; 32] }.encode().unwrap()
    }

    fn dgram(to: PeerId) -> Bytes {
        Message::AddonDgram { addon: "virtual-lan".into(), from: 0, to, data: Bytes::from_static(b"frame") }.encode().unwrap()
    }

    #[test]
    fn a_receive_report_reaches_the_direct_link_it_describes() {
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.peer_received(1, 100, 100_000, 1.0, 100);
        member.peer_received(9, 100, 100_000, 1.0, 100);
        assert_eq!(*to_host.reports.lock().unwrap(), vec![1], "rate control needs it; an unknown peer has no link");
    }

    #[test]
    fn a_join_through_a_friend_in_the_lobby_greets_the_lobbys_real_host() {
        // The friend dialed (2) is a member; the transport finds the lobby's owner (1) and dials that.
        let member = Mesh::new(3, Some(2));
        let l: Arc<dyn TransportSender> = link(&[1]);
        assert!(member.filter(TransportEvent::PeerConnected(1), &l).is_empty(), "taken for a member's link while 2 is named host");
        let member = Mesh::new(3, Some(2));
        assert!(member.filter(TransportEvent::Host(1), &l).is_empty(), "the core never sees it");
        let out = member.filter(TransportEvent::PeerConnected(1), &l);
        assert!(matches!(out.as_slice(), [TransportEvent::PeerConnected(1)]), "{out:?}");
    }

    #[test]
    fn a_relay_redial_reaches_only_a_link_of_our_own() {
        let host = Mesh::for_host(1);
        let l = link(&[2, 4]);
        let dyn_link: Arc<dyn TransportSender> = l.clone();
        host.filter(TransportEvent::PeerConnected(2), &dyn_link);
        host.filter(TransportEvent::PeerConnected(4), &dyn_link);
        host.filter(TransportEvent::Message(2, routed(3, 1, 3, chat("hi"))), &dyn_link);
        host.redial_relayed(4);
        host.redial_relayed(3);
        assert_eq!(*l.redials.lock().unwrap(), vec![4], "3 sits behind relayer 2");
    }

    #[test]
    fn a_host_reached_through_a_member_is_dropped_by_dropping_that_members_link() {
        let member = Mesh::new(3, Some(1));
        let to_relay = link(&[2]);
        let l: Arc<dyn TransportSender> = to_relay.clone();
        member.filter(TransportEvent::PeerConnected(2), &l);
        member.set_route(1, 2);
        member.disconnect(1);
        assert_eq!(*to_relay.disconnects.lock().unwrap(), vec![2], "nothing else would tell the core the host is gone");
        let out = member.filter(TransportEvent::PeerDisconnected(2, "closed".into()), &l);
        assert!(out.iter().any(|e| matches!(e, TransportEvent::PeerDisconnected(1, _))), "{out:?}");
    }

    #[test]
    fn a_relaying_link_that_takes_none_of_our_data_is_dropped() {
        let member = Mesh::new(3, Some(1));
        let to_relay = link(&[2]);
        let l: Arc<dyn TransportSender> = to_relay.clone();
        member.filter(TransportEvent::PeerConnected(2), &l);
        member.set_route(1, 2);
        let receiving = |peer, unacked_secs| TransportEvent::Receiving {
            peer,
            packets_per_sec: 0,
            bytes_per_sec: 0,
            quality: 1.0,
            out_packets_per_sec: 50,
            unacked_secs,
            undelivered_secs: 0,
        };
        assert!(member.filter(receiving(2, 9), &l).is_empty());
        assert!(to_relay.disconnects.lock().unwrap().is_empty(), "an idle or slow link stays");
        member.filter(receiving(2, 10), &l);
        assert_eq!(*to_relay.disconnects.lock().unwrap(), vec![2]);

        let other = Mesh::new(3, Some(1));
        let to_member = link(&[4]);
        let m: Arc<dyn TransportSender> = to_member.clone();
        other.filter(TransportEvent::PeerConnected(4), &m);
        other.filter(receiving(4, 30), &m);
        assert!(to_member.disconnects.lock().unwrap().is_empty(), "a member that does not carry our host");
    }

    #[test]
    fn a_member_dialed_as_the_host_names_its_host() {
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let to_player = link(&[3]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        let p: Arc<dyn TransportSender> = to_player.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.filter(TransportEvent::PeerConnected(3), &p);
        let hello = Message::Hello { capabilities: 0 }.encode().unwrap();
        assert!(member.filter(TransportEvent::Message(3, hello.clone()), &p).is_empty(), "never reaches our core");
        assert!(matches!(&to_player.sent.lock().unwrap()[..], [(3, Message::Redirect { host: 1 }, _)]));
        member.filter(TransportEvent::Message(1, hello), &h);
        assert_eq!(to_host.sent.lock().unwrap().len(), 0, "our own host is never redirected");
    }

    #[test]
    fn a_member_vouches_for_a_friend_who_dialed_it_before_sending_it_on() {
        for (friend, host_caps, vouched) in [(true, protocol::CAP_VOUCH, true), (false, protocol::CAP_VOUCH, false), (true, 0, false)] {
            let member = Mesh::new(2, None);
            member.set_vouches(Arc::new(move |id| friend && id == 3));
            let to_host = link(&[1]);
            let to_player = link(&[3]);
            let h: Arc<dyn TransportSender> = to_host.clone();
            let p: Arc<dyn TransportSender> = to_player.clone();
            member.filter(TransportEvent::PeerConnected(1), &h);
            member.set_link_caps(1, host_caps);
            member.filter(TransportEvent::PeerConnected(3), &p);
            let hello = Message::Hello { capabilities: 0 }.encode().unwrap();
            member.filter(TransportEvent::Message(3, hello), &p);
            let told = to_host.sent.lock().unwrap().iter().any(|(to, m, _)| *to == 1 && matches!(m, Message::Vouch { member: 3, in_lobby: false }));
            assert_eq!(told, vouched, "friend {friend}, host caps {host_caps:#x}");
            assert!(matches!(&to_player.sent.lock().unwrap()[..], [(3, Message::Redirect { host: 1 }, _)]));
        }
    }

    #[test]
    fn a_member_that_lost_its_host_says_so_before_naming_it() {
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let to_player = link(&[3]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        let p: Arc<dyn TransportSender> = to_player.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.filter(TransportEvent::PeerDisconnected(1, "connection problem".into()), &h);
        member.filter(TransportEvent::PeerConnected(3), &p);
        let old = Message::Hello { capabilities: 0 }.encode().unwrap();
        member.filter(TransportEvent::Message(3, old), &p);
        let hello = Message::Hello { capabilities: protocol::CAP_HOST_AWAY }.encode().unwrap();
        member.filter(TransportEvent::Message(3, hello), &p);
        let sent = to_player.sent.lock().unwrap();
        assert!(matches!(&sent[..], [(3, Message::Redirect { host: 1 }, _), (3, Message::HostAway { host: 1 }, _)]), "an older player gets the redirect it knows");
    }

    #[test]
    fn a_member_whose_host_went_quiet_is_no_way_in() {
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let to_player = link(&[3]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        let p: Arc<dyn TransportSender> = to_player.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.filter(TransportEvent::PeerConnected(3), &p);
        let hello = Message::Hello { capabilities: protocol::CAP_HOST_AWAY }.encode().unwrap();
        TransportSender::host_quiet(&*member, true);
        member.filter(TransportEvent::Message(3, hello.clone()), &p);
        TransportSender::host_quiet(&*member, false);
        member.filter(TransportEvent::Message(3, hello.clone()), &p);
        TransportSender::host_quiet(&*member, true);
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.filter(TransportEvent::Message(3, hello), &p);
        let sent = to_player.sent.lock().unwrap();
        assert!(
            matches!(&sent[..], [(3, Message::HostAway { host: 1 }, _), (3, Message::Redirect { host: 1 }, _), (3, Message::Redirect { host: 1 }, _)]),
            "quiet, heard again, and a new link to the host"
        );
    }

    #[test]
    fn a_member_link_that_ended_is_asked_for_again_and_one_to_a_member_that_left_is_closed() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let to_three = link(&[3]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        let t: Arc<dyn TransportSender> = to_three.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.set_link_caps(1, protocol::CAP_MESH);
        let record = asked.clone();
        member.set_want_link(Arc::new(move |peer| record.lock().unwrap().push(peer)));
        member.set_members([1, 2, 3]);
        member.filter(TransportEvent::PeerConnected(3), &t);
        assert_eq!(*asked.lock().unwrap(), vec![3]);

        // The other end started over while the roster still named it: our link times out.
        member.lock().asked_link.clear();
        member.filter(TransportEvent::PeerDisconnected(3, "connection problem".into()), &t);
        assert_eq!(*asked.lock().unwrap(), vec![3, 3], "asked for again");
        member.filter(TransportEvent::PeerDisconnected(3, "connection problem".into()), &t);
        assert_eq!(asked.lock().unwrap().len(), 2, "not twice in a row");

        // It leaves the roster with our link to it still up.
        member.filter(TransportEvent::PeerConnected(3), &t);
        member.set_members([1, 2]);
        assert_eq!(*to_three.disconnects.lock().unwrap(), vec![3], "the old link is closed");
        assert!(to_host.disconnects.lock().unwrap().is_empty());
        member.filter(TransportEvent::PeerDisconnected(3, "disconnected".into()), &t);
        assert_eq!(asked.lock().unwrap().len(), 2, "a member that left is not asked for");
        member.set_members([1, 2, 3]);
        assert_eq!(asked.lock().unwrap().len(), 3, "back in the roster, asked for at once");
    }

    #[test]
    fn member_datagrams_take_a_direct_link_once_both_sides_said_hello() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let to_three = link(&[3]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        let t: Arc<dyn TransportSender> = to_three.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.set_members([1, 2, 3]);
        let record = asked.clone();
        member.set_want_link(Arc::new(move |peer| record.lock().unwrap().push(peer)));

        member.send(1, dgram(3), Delivery::Unreliable).unwrap();
        assert_eq!(*asked.lock().unwrap(), vec![3], "the lower id asks for a link");
        assert_eq!(to_host.sent.lock().unwrap().len(), 1, "meanwhile through the host");

        assert!(member.filter(TransportEvent::PeerConnected(3), &t).is_empty(), "a member link stays out of the core");
        assert!(protocol::is_peer_link(&to_three.raw.lock().unwrap()[0].1), "our hello goes out on it");
        member.send(1, dgram(3), Delivery::Unreliable).unwrap();
        assert_eq!(to_host.sent.lock().unwrap().len(), 2, "not used before their hello");

        member.filter(TransportEvent::Message(3, protocol::peer_link_hello()), &t);
        assert!(protocol::is_peer_link_ack(&to_three.raw.lock().unwrap()[1].1));
        member.send(1, dgram(3), Delivery::Unreliable).unwrap();
        assert_eq!(to_host.sent.lock().unwrap().len(), 3, "a hello does not prove the other side received ours");
        let got = member.filter(TransportEvent::Message(3, dgram(2)), &t);
        assert_eq!(got.len(), 1, "an authenticated member on an older build can still send to us");

        member.filter(TransportEvent::Message(3, protocol::peer_link_ack()), &t);
        member.send(1, dgram(3), Delivery::Unreliable).unwrap();
        assert_eq!(to_host.sent.lock().unwrap().len(), 3);
        assert!(matches!(&to_three.sent.lock().unwrap()[..], [(3, Message::AddonDgram { to: 3, .. }, _)]));

        let got = member.filter(TransportEvent::Message(3, dgram(2)), &t);
        assert!(matches!(&got[..], [TransportEvent::Message(1, b)] if matches!(Message::decode(b.clone()), Ok(Message::AddonDgram { from: 3, .. }))), "seen as the host passing it on, from the link's own peer");
        assert!(member.filter(TransportEvent::Message(3, chat("x")), &t).is_empty(), "nothing else crosses a member link");

        member.filter(TransportEvent::PeerDisconnected(3, "gone".into()), &t);
        member.send(1, dgram(3), Delivery::Unreliable).unwrap();
        let via_host = to_host.sent.lock().unwrap().iter().filter(|(_, m, _)| matches!(m, Message::AddonDgram { .. })).count();
        assert_eq!(via_host, 4, "back through the host");

        member.filter(TransportEvent::PeerConnected(3), &t);
        member.filter(TransportEvent::Message(3, protocol::peer_link_ack()), &t);
        member.set_members([1, 2]);
        assert!(member.filter(TransportEvent::Message(3, dgram(2)), &t).is_empty(), "a former member cannot send on its old connection");
    }

    fn chats(out: &[TransportEvent]) -> Vec<String> {
        out.iter()
            .filter_map(|e| match e {
                TransportEvent::Message(_, b) => match Message::decode(b.clone()) {
                    Ok(Message::Chat { text, .. }) => Some(text),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_member_moves_onto_a_relay_and_back_without_reordering() {
        let member = Mesh::new(2, None);
        let to_host = link(&[1]);
        let to_relay = link(&[3]);
        let h: Arc<dyn TransportSender> = to_host.clone();
        let r: Arc<dyn TransportSender> = to_relay.clone();
        member.filter(TransportEvent::PeerConnected(1), &h);

        assert!(matches!(member.begin_move(Some(3)), MoveStart::Started(_)));
        member.filter(TransportEvent::PeerConnected(3), &r);
        let named = to_host.sent.lock().unwrap().iter().any(|(_, m, _)| matches!(m, Message::Introduce { ticket, .. } if ticket[..] == 3u64.to_be_bytes()));
        assert!(named, "introduced on the direct link, naming the relay");
        member.send(1, chat("still direct"), Delivery::Reliable).unwrap();

        let out = member.filter(TransportEvent::Message(1, intro(b"")), &h);
        assert!(out.is_empty());
        assert!(to_host.raw.lock().unwrap().iter().any(|(_, b)| protocol::path_mark_lanes(b).is_some()), "the old path is marked");
        member.send(1, chat("through the relay"), Delivery::Reliable).unwrap();
        assert!(to_relay.sent.lock().unwrap().iter().any(|(_, m, _)| matches!(m, Message::Routed { to: 1, .. })));

        assert!(member.filter(TransportEvent::Message(3, routed(1, 2, 3, chat("new path"))), &r).is_empty(), "held until the host's markers");
        assert_eq!(chats(&member.filter(TransportEvent::Message(1, chat("old path")), &h)), ["old path"]);
        assert_eq!(chats(&member.filter(TransportEvent::Message(1, protocol::path_mark(1)), &h)), ["new path"]);
        assert!(member.filter(TransportEvent::PeerDisconnected(1, "gone".into()), &h).is_empty(), "the old link going is no news");

        member.filter(TransportEvent::PeerConnected(1), &h);
        assert!(matches!(member.begin_move(None), MoveStart::Started(_)));
        assert!(member.filter(TransportEvent::Message(1, chat("direct again")), &h).is_empty(), "held until the relay path drains");
        assert_eq!(chats(&member.filter(TransportEvent::Message(3, routed(1, 2, 3, chat("relay tail"))), &r)), ["relay tail"]);
        let out = member.filter(TransportEvent::Message(3, routed(1, 2, 3, protocol::path_mark(1))), &r);
        assert_eq!(chats(&out), ["direct again"]);
    }

    #[test]
    fn the_host_moves_a_member_onto_a_relay_once_its_old_path_drained() {
        let host = Mesh::for_host(1);
        let to_member = link(&[2]);
        let to_relay = link(&[3]);
        let m: Arc<dyn TransportSender> = to_member.clone();
        let r: Arc<dyn TransportSender> = to_relay.clone();
        host.filter(TransportEvent::PeerConnected(2), &m);
        host.filter(TransportEvent::PeerConnected(3), &r);

        assert!(host.filter(TransportEvent::Message(2, intro(&3u64.to_be_bytes())), &m).is_empty(), "a move, not a second member");
        assert!(to_member.sent.lock().unwrap().iter().any(|(_, msg, _)| matches!(msg, Message::Introduce { .. })), "answered on the direct link");
        assert!(host.filter(TransportEvent::Message(3, routed(2, 1, 3, chat("new path"))), &r).is_empty());
        assert_eq!(chats(&host.filter(TransportEvent::Message(2, chat("old path")), &m)), ["old path"]);
        assert_eq!(chats(&host.filter(TransportEvent::Message(2, protocol::path_mark(1)), &m)), ["new path"]);
        assert!(to_member.raw.lock().unwrap().iter().any(|(_, b)| protocol::path_mark_lanes(b).is_some()), "its own end of the old path");
        host.send(2, chat("x"), Delivery::Reliable).unwrap();
        assert!(to_relay.sent.lock().unwrap().iter().any(|(_, msg, _)| matches!(msg, Message::Routed { to: 2, .. })));
        assert!(host.filter(TransportEvent::PeerDisconnected(2, "idle".into()), &m).is_empty(), "still reached through the relay");
    }

    #[test]
    fn a_small_session_links_every_pair_up_front_and_never_the_host() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let member = Mesh::new(2, None);
        let h: Arc<dyn TransportSender> = link(&[1]);
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.set_link_caps(1, protocol::CAP_MESH);
        let record = asked.clone();
        member.set_want_link(Arc::new(move |peer| record.lock().unwrap().push(peer)));
        member.set_members([1, 2, 3, 4, 0x10]);
        let mut got = asked.lock().unwrap().clone();
        got.sort_unstable();
        assert_eq!(got, vec![3, 4, 0x10]);
        member.set_members([1, 2, 3, 4, 0x10]);
        assert_eq!(asked.lock().unwrap().len(), 3, "a roster repeat does not ask again so soon");
    }

    #[test]
    fn under_an_older_host_members_are_not_dialed() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let member = Mesh::new(2, None);
        let h: Arc<dyn TransportSender> = link(&[1]);
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.set_link_caps(1, protocol::CAP_TUNNEL_LOBBY | protocol::CAP_HOST_NOTICE | protocol::CAP_HOST_COSMETICS);
        let record = asked.clone();
        member.set_want_link(Arc::new(move |peer| record.lock().unwrap().push(peer)));
        member.set_members([1, 2, 3]);
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_stranger_on_a_member_link_is_not_heard_and_the_higher_id_waits() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let member = Mesh::new(5, None);
        let h: Arc<dyn TransportSender> = link(&[1]);
        let t: Arc<dyn TransportSender> = link(&[3, 9]);
        member.filter(TransportEvent::PeerConnected(1), &h);
        member.set_members([1, 3, 5]);
        let record = asked.clone();
        member.set_want_link(Arc::new(move |peer| record.lock().unwrap().push(peer)));
        member.send(1, dgram(3), Delivery::Unreliable).unwrap();
        assert!(asked.lock().unwrap().is_empty(), "3 dials 5, not the other way round");

        member.filter(TransportEvent::PeerConnected(9), &t);
        member.filter(TransportEvent::Message(9, protocol::peer_link_hello()), &t);
        assert!(member.filter(TransportEvent::Message(9, dgram(5)), &t).is_empty(), "9 is not in the session");
    }

    #[test]
    fn a_direct_member_takes_its_first_peer_as_the_host() {
        let member = Mesh::new(3, None);
        let l: Arc<dyn TransportSender> = link(&[1, 2]);
        assert!(matches!(member.filter(TransportEvent::PeerConnected(1), &l)[..], [TransportEvent::PeerConnected(1)]));
        assert!(member.filter(TransportEvent::PeerConnected(2), &l).is_empty());
        assert!(matches!(member.filter(TransportEvent::Message(1, chat("x")), &l)[..], [TransportEvent::Message(1, _)]));
        assert!(member.filter(TransportEvent::Message(2, chat("x")), &l).is_empty());
    }

    #[test]
    fn send_cap_reaches_a_direct_link_and_rides_the_chain_to_a_relayed_member() {
        let host = Mesh::for_host(1);
        let l = link(&[2, 4]);
        let dyn_link: Arc<dyn TransportSender> = l.clone();
        host.filter(TransportEvent::PeerConnected(2), &dyn_link);
        host.filter(TransportEvent::PeerConnected(4), &dyn_link);
        host.filter(TransportEvent::Message(2, routed(3, 1, 3, chat("hi"))), &dyn_link);

        host.set_send_cap(4, 8000); // direct: applied on the link
        host.set_send_cap(3, 8000); // relayed via 2: handed down the chain as a CapToward to 2
        assert_eq!(l.caps.lock().unwrap().as_slice(), &[(4, 8000)]);
        let sent = l.sent.lock().unwrap();
        assert!(matches!(
            sent.last(),
            Some((2, Message::CapToward { member: 3, kbps: 8000 }, _))
        ));
    }

    #[test]
    fn a_relay_applies_a_cap_toward_from_upstream_and_rejects_a_forged_one() {
        // R (id 5) is a member of host 1 and relays guest 6. H and 6 share one recorder link here.
        let relay = Mesh::new(5, None);
        let l = link(&[1, 6]);
        let dl: Arc<dyn TransportSender> = l.clone();
        relay.filter(TransportEvent::PeerConnected(1), &dl); // first peer is the host
        relay.filter(TransportEvent::PeerConnected(6), &dl); // a second link: a guest we relay

        relay.filter(TransportEvent::Message(1, Message::CapToward { member: 6, kbps: 4000 }.encode().unwrap()), &dl);
        assert_eq!(l.caps.lock().unwrap().as_slice(), &[(6, 4000)]);

        // From the guest itself (not upstream): rejected, so a peer cannot throttle another.
        relay.filter(TransportEvent::Message(6, Message::CapToward { member: 6, kbps: 1 }.encode().unwrap()), &dl);
        assert_eq!(l.caps.lock().unwrap().as_slice(), &[(6, 4000)]);
    }

    #[test]
    fn host_binds_a_relayed_member_to_its_relay() {
        let host = Mesh::for_host(1);
        let l = link(&[2, 4]);
        let dyn_link: Arc<dyn TransportSender> = l.clone();
        assert!(matches!(host.filter(TransportEvent::PeerConnected(2), &dyn_link)[..], [TransportEvent::PeerConnected(2)]));
        host.filter(TransportEvent::PeerConnected(4), &dyn_link);

        let out = host.filter(TransportEvent::Message(2, routed(3, 1, 3, chat("hi"))), &dyn_link);
        assert!(matches!(out[..], [TransportEvent::PeerConnected(3), TransportEvent::Message(3, _)]));
        assert_eq!(host.relay_of(3), Some(2));
        // The same id through 4 is dropped: 4 cannot speak as 3.
        assert!(host.filter(TransportEvent::Message(4, routed(3, 1, 3, chat("fake"))), &dyn_link).is_empty());
        // A direct member cannot be impersonated through a relay either.
        assert!(host.filter(TransportEvent::Message(2, routed(4, 1, 3, chat("fake"))), &dyn_link).is_empty());

        host.send(3, chat("yo"), Delivery::Reliable).unwrap();
        host.send(4, chat("direct"), Delivery::Unreliable).unwrap();
        let sent = l.sent.lock().unwrap();
        assert!(matches!(&sent[0], (2, Message::Routed { from: 1, to: 3, hops: 3, .. }, Delivery::Reliable)));
        assert!(matches!(&sent[1], (4, Message::Chat { .. }, Delivery::Unreliable)));
        drop(sent);
        assert_eq!(host.send(9, chat("nobody"), Delivery::Reliable), Err(SendError::NotConnected));

        let out = host.filter(TransportEvent::PeerDisconnected(2, "gone".into()), &dyn_link);
        assert!(matches!(out[..], [TransportEvent::PeerDisconnected(2, _), TransportEvent::PeerDisconnected(3, _)]));
        assert_eq!(host.relay_of(3), None);

        // With an admission rule, a member must introduce itself, and the rule decides.
        host.filter(TransportEvent::PeerConnected(2), &dyn_link);
        host.set_admission(Arc::new(|member, _via, ticket| if member == 5 && ticket == b"ok" { Verdict::Allow } else { Verdict::Deny }));
        assert!(host.filter(TransportEvent::Message(2, routed(3, 1, 3, chat("no intro"))), &dyn_link).is_empty());
        assert!(host.filter(TransportEvent::Message(2, routed(5, 1, 3, intro(b"bad"))), &dyn_link).is_empty());
        let out = host.filter(TransportEvent::Message(2, routed(5, 1, 3, intro(b"ok"))), &dyn_link);
        assert!(matches!(out[..], [TransportEvent::PeerConnected(5)]));
        let out = host.filter(TransportEvent::Message(2, routed(5, 1, 3, chat("yes"))), &dyn_link);
        assert!(matches!(out[..], [TransportEvent::Message(5, _)]));
    }

    #[test]
    fn a_pending_proof_holds_the_member_until_admitted() {
        let host = Mesh::for_host(1);
        let dl: Arc<dyn TransportSender> = link(&[2]);
        host.filter(TransportEvent::PeerConnected(2), &dl);
        host.set_admission(Arc::new(|_, _, _| Verdict::Pending));
        assert!(host.filter(TransportEvent::Message(2, routed(3, 1, 3, intro(b"t"))), &dl).is_empty());
        assert!(host.filter(TransportEvent::Message(2, routed(3, 1, 3, chat("hello"))), &dl).is_empty());
        assert_eq!(host.relay_of(3), None);
        let out = host.admit(3, true);
        assert!(matches!(out[..], [TransportEvent::PeerConnected(3), TransportEvent::Message(3, _)]));
        assert_eq!(host.relay_of(3), Some(2));
        // A refused member leaves nothing behind, and a second answer is a no-op.
        host.filter(TransportEvent::Message(2, routed(4, 1, 3, intro(b"t"))), &dl);
        assert!(host.admit(4, false).is_empty());
        assert!(host.admit(4, true).is_empty());
        assert!(host.filter(TransportEvent::Message(2, routed(4, 1, 3, chat("x"))), &dl).is_empty());
    }

    #[test]
    fn the_host_proves_itself_back_and_old_links_get_no_envelopes() {
        let member = Mesh::new(3, Some(1));
        let l = link(&[2]);
        let dl: Arc<dyn TransportSender> = l.clone();
        member.set_verify(Arc::new(|host, _via, ticket| if host == 1 && ticket == b"host-proof" { Verdict::Allow } else { Verdict::Deny }));
        member.filter(TransportEvent::PeerConnected(2), &dl);
        assert!(member.set_route(1, 2).is_empty());
        assert!(member.filter(TransportEvent::Message(2, routed(1, 3, 3, chat("ack"))), &dl).is_empty());
        let out = member.filter(TransportEvent::Message(2, routed(1, 3, 3, intro(b"host-proof"))), &dl);
        assert!(matches!(out[..], [TransportEvent::PeerConnected(1), TransportEvent::Message(1, _)]), "the held message follows the proof");
        assert!(matches!(member.filter(TransportEvent::Message(2, routed(1, 3, 3, chat("more"))), &dl)[..], [TransportEvent::Message(1, _)]));

        let member2 = Mesh::new(4, Some(1));
        member2.set_verify(Arc::new(|_, _, _| Verdict::Deny));
        member2.filter(TransportEvent::PeerConnected(2), &dl);
        member2.set_route(1, 2);
        let out = member2.filter(TransportEvent::Message(2, routed(1, 4, 3, intro(b"forged"))), &dl);
        assert!(matches!(out[..], [TransportEvent::PeerDisconnected(1, _)]));

        let member3 = Mesh::new(5, Some(1));
        member3.set_verify(Arc::new(|_, _, _| Verdict::Pending));
        member3.filter(TransportEvent::PeerConnected(2), &dl);
        member3.set_route(1, 2);
        member3.filter(TransportEvent::Message(2, routed(1, 5, 3, intro(b"x"))), &dl);
        assert!(member3.filter(TransportEvent::Message(2, routed(1, 5, 3, chat("held"))), &dl).is_empty());
        assert!(matches!(member3.admit_host(true)[..], [TransportEvent::PeerConnected(1), TransportEvent::Message(1, _)]));

        // A link whose other side lacks CAP_MESH is never handed an envelope.
        let relay = Mesh::new(2, Some(1));
        let to_host = link(&[1]);
        let dh: Arc<dyn TransportSender> = to_host.clone();
        relay.filter(TransportEvent::PeerConnected(1), &dh);
        relay.filter(TransportEvent::PeerConnected(3), &dl);
        relay.set_link_caps(1, 0);
        relay.filter(TransportEvent::Message(3, routed(3, 1, 3, chat("up"))), &dl);
        assert!(to_host.sent.lock().unwrap().is_empty());
        relay.set_link_caps(1, protocol::CAP_MESH);
        relay.filter(TransportEvent::Message(3, routed(3, 1, 3, chat("up"))), &dl);
        assert_eq!(to_host.sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_member_introduces_itself_before_the_core_sees_the_host() {
        let member = Mesh::new(3, Some(1));
        let l = link(&[2]);
        let dl: Arc<dyn TransportSender> = l.clone();
        member.expect_ticket();
        member.filter(TransportEvent::PeerConnected(2), &dl);
        assert!(member.set_route(1, 2).is_empty());
        assert!(l.sent.lock().unwrap().is_empty());
        let out = member.set_ticket(Bytes::from_static(b"proof"));
        assert!(matches!(out[..], [TransportEvent::PeerConnected(1)]));
        let sent = l.sent.lock().unwrap();
        let (to, first, _) = &sent[0];
        assert_eq!(*to, 2);
        let Message::Routed { from: 3, to: 1, inner, .. } = first else { panic!("expected an envelope to the host") };
        assert_eq!(inner[0], BODY_PLAIN);
        assert!(matches!(Message::decode(inner.slice(1..)).unwrap(), Message::Introduce { ticket, .. } if &ticket[..] == b"proof"));
    }

    struct Introduced {
        host: Arc<Mesh>,
        member: Arc<Mesh>,
        host_link: Arc<Recorder>,
        member_link: Arc<Recorder>,
    }

    impl Introduced {
        fn new(host: Arc<Mesh>, member: Arc<Mesh>) -> (Introduced, Vec<TransportEvent>, Vec<TransportEvent>) {
            let host_link = link(&[2]);
            let member_link = link(&[2]);
            let dh: Arc<dyn TransportSender> = host_link.clone();
            let dm: Arc<dyn TransportSender> = member_link.clone();
            host.filter(TransportEvent::PeerConnected(2), &dh);
            host.set_admission(Arc::new(|_, _, _| Verdict::Pending));
            member.set_verify(Arc::new(|_, _, _| Verdict::Allow));
            member.expect_ticket();
            member.filter(TransportEvent::PeerConnected(2), &dm);
            member.set_route(1, 2);
            let mut member_saw = member.set_ticket(Bytes::from_static(b"m"));
            let (_, envelope, _) = member_link.sent.lock().unwrap().remove(0);
            let mut host_saw = host.filter(TransportEvent::Message(2, envelope.encode().unwrap()), &dh);
            host.introduce_to(3, Bytes::from_static(b"h"));
            host_saw.extend(host.admit(3, true));
            let (_, envelope, _) = host_link.sent.lock().unwrap().remove(0);
            member_saw.extend(member.filter(TransportEvent::Message(2, envelope.encode().unwrap()), &dm));
            (Introduced { host, member, host_link, member_link }, host_saw, member_saw)
        }

        fn up(&self, inner: Bytes) -> (Bytes, Bytes) {
            self.member.send(1, inner, Delivery::Reliable).unwrap();
            take_envelope(&self.member_link)
        }

        fn down(&self, inner: Bytes) -> (Bytes, Bytes) {
            self.host.send(3, inner, Delivery::Reliable).unwrap();
            take_envelope(&self.host_link)
        }

        fn host_hears(&self, frame: Bytes) -> Vec<TransportEvent> {
            let dl: Arc<dyn TransportSender> = self.host_link.clone();
            self.host.filter(TransportEvent::Message(2, frame), &dl)
        }

        fn member_hears(&self, frame: Bytes) -> Vec<TransportEvent> {
            let dl: Arc<dyn TransportSender> = self.member_link.clone();
            self.member.filter(TransportEvent::Message(2, frame), &dl)
        }
    }

    fn take_envelope(l: &Recorder) -> (Bytes, Bytes) {
        let (_, envelope, _) = l.sent.lock().unwrap().remove(0);
        let Message::Routed { inner, .. } = &envelope else { panic!("expected an envelope") };
        (envelope.encode().unwrap(), inner.clone())
    }

    fn says(out: &[TransportEvent], from: PeerId, text: &str) -> bool {
        matches!(out, [TransportEvent::Message(f, m)] if *f == from && matches!(Message::decode(m.clone()), Ok(Message::Chat { text: t, .. }) if t == text))
    }

    #[test]
    fn a_shared_password_seals_envelopes_against_the_relay() {
        let host = Mesh::for_host(1);
        host.set_password("pw");
        host.set_token("share-token");
        let member = Mesh::new(3, Some(1));
        member.set_password("share-token");
        let (pair, host_saw, member_saw) = Introduced::new(host, member);
        assert!(matches!(host_saw[..], [TransportEvent::PeerConnected(3)]));
        assert!(matches!(member_saw[..], [TransportEvent::PeerConnected(1)]));

        let (frame, body) = pair.up(chat("secret"));
        assert_eq!(body[0], BODY_SEALED);
        assert!(Message::decode(body.slice(9..)).is_err());
        assert!(says(&pair.host_hears(frame.clone()), 3, "secret"));
        // Played back by the relay, it is dropped; so is anything plain claiming to be the member.
        assert!(pair.host_hears(frame).is_empty());
        assert!(pair.host_hears(routed(3, 1, 3, chat("plain forgery"))).is_empty());

        let (frame, body) = pair.down(chat("back"));
        assert_eq!(body[0], BODY_SEALED);
        assert!(says(&pair.member_hears(frame), 1, "back"));
        assert!(pair.member_hears(routed(1, 3, 3, chat("plain forgery"))).is_empty());

        // Out of order within the window is fine; a repeat never is.
        let frames: Vec<Bytes> = (0..3).map(|i| pair.down(chat(&i.to_string())).0).collect();
        assert!(says(&pair.member_hears(frames[2].clone()), 1, "2"));
        assert!(says(&pair.member_hears(frames[0].clone()), 1, "0"));
        assert!(says(&pair.member_hears(frames[1].clone()), 1, "1"));
        assert!(pair.member_hears(frames[0].clone()).is_empty());
        assert!(pair.member_hears(frames[2].clone()).is_empty());
    }

    #[test]
    fn a_host_stops_trying_envelopes_from_a_member_that_keeps_guessing() {
        let mut host = State { role: Some(Role::Host), ..State::default() };
        let (member, me) = (7u64, 1u64);
        let salts = ([1u8; 16], [2u8; 16]);
        let sealed_by = |who: PeerId, secret: &[u8]| {
            let mut theirs = State::default();
            theirs.sealing.insert(me, Sealing::Keyed(Keys::new(derive_keys(secret, &salts.0, &salts.1, who, me, false))));
            seal_body(&mut theirs, who, me, b"hello")
        };
        host.sealing.insert(member, Sealing::Candidates(vec![derive_keys(b"opensesame", &salts.0, &salts.1, member, me, true)]));
        for guess in [&b"000000"[..], b"000001", b"000002"] {
            assert!(open_body(&mut host, member, me, sealed_by(member, guess)).is_none());
        }
        assert!(open_body(&mut host, member, me, sealed_by(member, b"opensesame")).is_none(), "the right one is not tried while the member waits");
        // Another member is not held up, and gets in with the right secret.
        let other = 8u64;
        host.sealing.insert(other, Sealing::Candidates(vec![derive_keys(b"opensesame", &salts.0, &salts.1, other, me, true)]));
        assert!(open_body(&mut host, other, me, sealed_by(other, b"opensesame")).is_some());
    }

    #[test]
    fn a_wrong_password_opens_nothing_and_an_open_lobby_seals_with_x25519() {
        let host = Mesh::for_host(1);
        host.set_password("pw");
        let member = Mesh::new(3, Some(1));
        member.set_password("guess");
        let (pair, _, _) = Introduced::new(host, member);
        let (frame, _) = pair.up(chat("hello?"));
        assert!(pair.host_hears(frame).is_empty());
        assert!(pair.host_hears(routed(3, 1, 3, chat("plain then"))).is_empty());

        // No password on the host: a member holding nothing now seals on the X25519 secret, not
        // in the clear, so the relay reads nothing and a plain body claiming to be it is dropped.
        let open = Mesh::for_host(1);
        open.set_token("share-token");
        let (pair, _, _) = Introduced::new(open, Mesh::new(3, Some(1)));
        let (frame, body) = pair.up(chat("open up"));
        assert_eq!(body[0], BODY_SEALED);
        assert!(Message::decode(body.slice(9..)).is_err());
        assert!(says(&pair.host_hears(frame), 3, "open up"));
        assert!(pair.host_hears(routed(3, 1, 3, chat("plain forgery"))).is_empty());
        let (frame, body) = pair.down(chat("open back"));
        assert_eq!(body[0], BODY_SEALED);
        assert!(says(&pair.member_hears(frame), 1, "open back"));
        assert!(pair.member_hears(routed(1, 3, 3, chat("plain forgery"))).is_empty());

        let open = Mesh::for_host(1);
        open.set_token("share-token");
        let coded = Mesh::new(3, Some(1));
        coded.set_password("share-token");
        let (pair, _, _) = Introduced::new(open, coded);
        let (frame, body) = pair.up(chat("sealed"));
        assert_eq!(body[0], BODY_SEALED);
        assert!(says(&pair.host_hears(frame), 3, "sealed"));
        let (frame, body) = pair.down(chat("sealed back"));
        assert_eq!(body[0], BODY_SEALED);
        assert!(says(&pair.member_hears(frame), 1, "sealed back"));
    }

    #[test]
    fn the_replay_window_slides() {
        let pair = derive_keys(b"k", &[1; 16], &[2; 16], 3, 1, false);
        let mut keys = Keys::new(pair);
        for seq in [5u64, 3, 4, 300, 299, 45, 5000, 2000] {
            assert!(keys.fresh(seq), "{seq}");
            keys.mark(seq);
            assert!(!keys.fresh(seq), "{seq} again");
        }
        assert!(!keys.fresh(6), "fell out of the window");
        assert!(keys.fresh(1001), "a message held back by a retransmit still opens");
        assert!(!keys.fresh(0));
    }

    #[test]
    fn member_reaches_the_host_through_a_neighbour() {
        let member = Mesh::new(3, Some(1));
        let l = link(&[2]);
        let dyn_link: Arc<dyn TransportSender> = l.clone();
        assert!(member.filter(TransportEvent::PeerConnected(2), &dyn_link).is_empty());
        assert!(matches!(member.set_route(1, 2)[..], [TransportEvent::PeerConnected(1)]));

        member.send(1, chat("hello"), Delivery::Reliable).unwrap();
        assert!(matches!(&l.sent.lock().unwrap()[0], (2, Message::Routed { from: 3, to: 1, .. }, _)));

        let out = member.filter(TransportEvent::Message(2, routed(1, 3, 3, chat("ack"))), &dyn_link);
        assert!(matches!(out[..], [TransportEvent::Message(1, _)]));
        assert!(member.filter(TransportEvent::Message(2, routed(5, 3, 3, chat("stranger"))), &dyn_link).is_empty());
        assert!(member.filter(TransportEvent::Message(2, chat("plain from relay")), &dyn_link).is_empty());

        let out = member.filter(TransportEvent::PeerDisconnected(2, "gone".into()), &dyn_link);
        assert!(matches!(out[..], [TransportEvent::PeerDisconnected(1, _)]));
    }

    #[test]
    fn a_relay_losing_its_link_tells_its_neighbours() {
        let relay = Mesh::new(2, Some(1));
        let to_member = link(&[3]);
        let dm: Arc<dyn TransportSender> = to_member.clone();
        let dh: Arc<dyn TransportSender> = link(&[1]);
        relay.filter(TransportEvent::PeerConnected(1), &dh);
        relay.filter(TransportEvent::PeerConnected(3), &dm);
        relay.filter(TransportEvent::PeerDisconnected(1, "gone".into()), &dm);
        let sent = to_member.sent.lock().unwrap();
        assert!(matches!(&sent[0], (3, Message::LinkDown { member: 1 }, _)));
        drop(sent);

        let member = Mesh::new(3, Some(1));
        let dl: Arc<dyn TransportSender> = link(&[2]);
        member.filter(TransportEvent::PeerConnected(2), &dl);
        member.set_route(1, 2);
        let notice = Message::LinkDown { member: 1 }.encode().unwrap();
        assert!(member.filter(TransportEvent::Message(9, notice.clone()), &dl).is_empty());
        let out = member.filter(TransportEvent::Message(2, notice), &dl);
        assert!(matches!(out[..], [TransportEvent::PeerDisconnected(1, _)]));

        let host = Mesh::for_host(1);
        host.filter(TransportEvent::PeerConnected(2), &dl);
        host.filter(TransportEvent::Message(2, routed(3, 1, 3, chat("hi"))), &dl);
        let out = host.filter(TransportEvent::Message(2, Message::LinkDown { member: 3 }.encode().unwrap()), &dl);
        assert!(matches!(out[..], [TransportEvent::PeerDisconnected(3, _)]));
        assert_eq!(host.relay_of(3), None);
    }

    #[test]
    fn relay_forwards_and_counts_hops() {
        let relay = Mesh::new(2, Some(1));
        let to_host = link(&[1]);
        let to_member = link(&[3]);
        let dh: Arc<dyn TransportSender> = to_host.clone();
        let dm: Arc<dyn TransportSender> = to_member.clone();
        relay.filter(TransportEvent::PeerConnected(1), &dh);
        relay.filter(TransportEvent::PeerConnected(3), &dm);

        assert!(relay.filter(TransportEvent::Message(3, routed(3, 1, 3, chat("up"))), &dm).is_empty());
        assert!(matches!(&to_host.sent.lock().unwrap()[0], (1, Message::Routed { from: 3, to: 1, hops: 2, .. }, _)));
        relay.filter(TransportEvent::Message(1, routed(1, 3, 2, chat("down"))), &dh);
        assert!(matches!(&to_member.sent.lock().unwrap()[0], (3, Message::Routed { from: 1, to: 3, hops: 1, .. }, _)));
        // Exhausted hops, unknown destinations, and a relay that opted out all stop here.
        relay.filter(TransportEvent::Message(1, routed(1, 3, 0, chat("dead"))), &dh);
        relay.filter(TransportEvent::Message(1, routed(1, 7, 3, chat("nobody"))), &dh);
        relay.set_relay(false);
        relay.filter(TransportEvent::Message(1, routed(1, 3, 3, chat("closed"))), &dh);
        assert_eq!(to_member.sent.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_relay_keeps_what_its_next_hop_cannot_take_yet_in_order() {
        let relay = Mesh::new(2, Some(1));
        let to_host = link(&[1]);
        let to_member = link(&[3]);
        let dh: Arc<dyn TransportSender> = to_host.clone();
        let dm: Arc<dyn TransportSender> = to_member.clone();
        relay.filter(TransportEvent::PeerConnected(1), &dh);
        relay.filter(TransportEvent::PeerConnected(3), &dm);
        to_host.sent.lock().unwrap().clear();

        to_host.full_for.store(3, std::sync::atomic::Ordering::Relaxed);
        let texts: Vec<String> = (0..6).map(|i| format!("part {i}")).collect();
        for text in &texts {
            relay.filter(TransportEvent::Message(3, routed(3, 1, 3, chat(text))), &dm);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let arrived: Vec<Bytes> = to_host
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(_, m, _)| match m {
                Message::Routed { inner, .. } => Some(inner.clone()),
                _ => None,
            })
            .collect();
        let expected: Vec<Bytes> = texts.iter().map(|t| plain_body(&chat(t))).collect();
        assert_eq!(arrived, expected, "every envelope, in the order it came");
        assert!(relay.lock().held.is_empty(), "the queue goes once it drains");
    }

    #[test]
    fn a_relay_will_not_carry_a_neighbours_identity_from_the_wrong_link() {
        let relay = Mesh::new(2, Some(1));
        let to_host = link(&[1]);
        let to_member = link(&[3]);
        let to_other = link(&[4]);
        let dh: Arc<dyn TransportSender> = to_host.clone();
        let dm: Arc<dyn TransportSender> = to_member.clone();
        let do_: Arc<dyn TransportSender> = to_other.clone();
        relay.filter(TransportEvent::PeerConnected(1), &dh);
        relay.filter(TransportEvent::PeerConnected(3), &dm);
        relay.filter(TransportEvent::PeerConnected(4), &do_);

        // Member 4 forges the host toward 3, and member 3 toward the host: both are the relay's own
        // direct neighbours, so an envelope claiming to be them from 4's link is dropped unsent.
        assert!(relay.filter(TransportEvent::Message(4, routed(1, 3, 3, chat("fake host"))), &do_).is_empty());
        assert!(relay.filter(TransportEvent::Message(4, routed(3, 1, 3, chat("fake member"))), &do_).is_empty());
        assert!(to_member.sent.lock().unwrap().is_empty());
        assert!(to_host.sent.lock().unwrap().is_empty());

        relay.filter(TransportEvent::Message(4, routed(4, 1, 3, chat("real"))), &do_);
        assert!(matches!(&to_host.sent.lock().unwrap()[0], (1, Message::Routed { from: 4, to: 1, .. }, _)));
    }
}
