//! Keeps what a peer has not confirmed yet, so a link that died mid-stream is replaced without
//! the core seeing a drop: both ends say what they got, and the rest is sent again on the new link.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use bytes::Bytes;
use steamworks::networking_sockets::NetConnection;
use steamworks::networking_types::{AppNetConnectionEnd, NetConnectionEnd, SendFlags};

use crate::standby::Standby;
use crate::swap::Swaps;
use crate::transport::{LANES, Shared};
use porthole_core::transport::PeerId;

const CONTROL: u8 = 0xFF;
const ACK: &[u8] = &[CONTROL, b'A', b'K'];
const ASK: &[u8] = &[CONTROL, b'R', b'S'];
const OK: &[u8] = &[CONTROL, b'R', b'K'];
const NO: &[u8] = &[CONTROL, b'R', b'N'];

/// Past this the oldest unconfirmed messages are let go, and a link that needs them reconnects
/// the old way.
const KEPT_MAX: usize = 4 << 20;
/// What a message costs beside its bytes, so that small ones are bounded too.
const ENTRY_COST: usize = 64;
const ACK_EVERY: Duration = Duration::from_millis(200);
const ACK_BYTES: u64 = 256 << 10;
const RETIRED_FOR: Duration = Duration::from_secs(5);
/// A peer that has confirmed nothing this long after the first message does not keep count.
const ACKS_WITHIN: Duration = Duration::from_secs(5);
/// Retry an unsuccessful proactive replacement at most once per 30 seconds; the
/// expiry margin from the 180-second default still leaves room for retries.
const TURN_ROTATE_RETRY: Duration = Duration::from_secs(30);
/// A terminal network failure may keep its session while a replacement proves itself.
/// This matches the dial budget; repeated failures never extend the original deadline.
const RECOVERY_GRACE: Duration = Duration::from_secs(75);

#[derive(Clone, Default)]
struct Lane {
    /// Messages before the first one kept, and the mark of the stream up to there.
    first: u64,
    first_mark: u64,
    /// With its print; None stands for a LAN frame, counted but never sent again (the TCP
    /// inside it resends by itself).
    sent: VecDeque<(Option<Bytes>, u64)>,
    held: usize,
    resent: usize,
    got: u64,
    got_mark: u64,
}

fn cost(entry: &(Option<Bytes>, u64)) -> usize {
    ENTRY_COST + entry.0.as_ref().map_or(0, |d| d.len())
}

/// Length and both ends of a message: cheap, and two streams that differ by a lost or doubled
/// message stop agreeing.
fn print(data: &[u8]) -> u64 {
    let end = |bytes: &[u8]| bytes.iter().fold(0u64, |v, b| v << 8 | *b as u64);
    let head = end(&data[..data.len().min(8)]);
    let tail = end(&data[data.len().saturating_sub(8)..]);
    (data.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ head ^ tail.rotate_left(32)
}

/// A sum, so the order of arrival does not matter: during a link swap a lane's new link can
/// be read before the old one has drained, and the swap puts that right before delivery.
fn mark(so_far: u64, print: u64) -> u64 {
    let mixed = (print ^ print >> 29).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    so_far.wrapping_add(mixed ^ mixed >> 32)
}

impl Lane {
    fn pop(&mut self) -> usize {
        let Some(entry) = self.sent.pop_front() else { return 0 };
        self.first += 1;
        self.first_mark = mark(self.first_mark, entry.1);
        self.resent = self.resent.saturating_sub(1);
        let cost = cost(&entry);
        self.held -= cost;
        cost
    }

    /// Whether the peer's count and mark describe a point of what was sent here.
    fn matches(&self, got: u64, got_mark: u64) -> bool {
        let Some(ahead) = got.checked_sub(self.first).filter(|n| *n <= self.sent.len() as u64) else { return false };
        self.sent.iter().take(ahead as usize).fold(self.first_mark, |so_far, e| mark(so_far, e.1)) == got_mark
    }

    /// Starts over from what the peer has: the rest is what goes on the new link.
    fn rebase(&mut self, got: u64) {
        for _ in self.first..got {
            self.pop();
        }
        self.sent.retain(|e| e.0.is_some());
        self.held = self.sent.iter().map(cost).sum();
        self.first = 0;
        self.first_mark = 0;
        self.resent = 0;
    }
}

#[derive(Clone)]
struct Recovery {
    /// The failed SDK handle's stamped generation; None is reserved for provisional state.
    generation: Option<i64>,
    deadline: Instant,
}

#[derive(Clone, Default)]
pub(crate) struct Link {
    lanes: [Lane; LANES],
    kept: usize,
    /// Counts start over at each move; an ack from before it says nothing about after.
    epoch: u8,
    resending: bool,
    /// Asked the host to take the second link; its answer decides.
    awaiting: bool,
    /// The counts stopped describing the stream (a link swap that lost messages, a peer that
    /// never confirms): the next move reconnects the old way.
    spoiled: bool,
    peer_acks: bool,
    first_sent: Option<Instant>,
    unacked: bool,
    unacked_bytes: u64,
    acked_at: Option<Instant>,
    /// The link this one replaced: what still arrives from it is sent again on the new one.
    dead: Option<i64>,
    /// Age of this installed GNS connection. Reset only after a validated resume
    /// or after the core deliberately starts a fresh logical session.
    active_since: Option<Instant>,
    /// Limits repeated background attempts if ICE or the resume exchange fails.
    rotate_attempted_at: Option<Instant>,
    /// Keeps the old session and its history, but offers no new bytes to its dead connection.
    recovery: Option<Recovery>,
}

enum Acceptance {
    Accepted,
    Refused,
    ReplyFailed,
}

fn put(out: &mut Vec<u8>, values: &[u64]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn numbers<const N: usize>(data: &[u8]) -> Option<[u64; N]> {
    if data.len() != N * 8 {
        return None;
    }
    let mut out = [0u64; N];
    for (v, chunk) in out.iter_mut().zip(data.chunks_exact(8)) {
        *v = u64::from_le_bytes(chunk.try_into().ok()?);
    }
    Some(out)
}

impl Link {
    fn recovery_usable(&self) -> bool {
        self.peer_acks && !self.spoiled && !self.resending
    }

    /// Request a background TURN replacement when the *currently installed*
    /// link is old enough. This is a Steam native-ICE workaround: it does not
    /// extend TURN permissions (which only Steam's ICE implementation owns).
    /// It uses the same replay eligibility as terminal recovery and never
    /// interrupts an awaiting, suspended, or replaying session.
    fn turn_rotation_due(&mut self, now: Instant, interval: Duration) -> Option<Duration> {
        if !self.recovery_usable() || self.recovery.is_some() || self.awaiting {
            return None;
        }
        let age = now.saturating_duration_since(self.active_since?);
        if age < interval
            || self.rotate_attempted_at.is_some_and(|at| now.saturating_duration_since(at) < TURN_ROTATE_RETRY)
        {
            return None;
        }
        self.rotate_attempted_at = Some(now);
        Some(age)
    }

    fn recovery_expired(&self, now: Instant) -> bool {
        self.recovery.as_ref().is_some_and(|r| now >= r.deadline)
    }

    fn recovery_matches(&self, generation: i64) -> bool {
        self.recovery.as_ref().and_then(|r| r.generation).is_none_or(|old| old == generation)
    }

    /// Freezes only transport use, not the counters or epoch used by the resume handshake.
    fn suspend(&mut self, generation: Option<i64>, now: Instant) -> bool {
        if !self.recovery_usable() {
            return false;
        }
        match self.recovery.as_mut() {
            Some(recovery) => {
                if now >= recovery.deadline {
                    return false;
                }
                match (recovery.generation, generation) {
                    (Some(old), Some(new)) if old != new => return false,
                    (None, Some(generation)) => recovery.generation = Some(generation),
                    _ => {}
                }
            }
            None => {
                self.recovery = Some(Recovery { generation, deadline: now + RECOVERY_GRACE });
            }
        }
        true
    }

    fn consumes_generation(&self, generation: i64) -> bool {
        self.dead == Some(generation)
            || self.recovery.as_ref().is_some_and(|r| r.generation == Some(generation))
    }

    fn record(&mut self, lane: usize, data: &Bytes, keep: bool) {
        if !self.resending {
            if self.spoiled {
                return;
            }
            if !self.peer_acks && self.first_sent.get_or_insert_with(Instant::now).elapsed() > ACKS_WITHIN {
                self.spoil();
                return;
            }
        }
        let entry = (keep.then(|| data.clone()), print(data));
        let cost = cost(&entry);
        let l = &mut self.lanes[lane];
        l.sent.push_back(entry);
        l.held += cost;
        self.kept += cost;
        // What a moved link is still sending again is never let go.
        if self.kept <= KEPT_MAX || self.resending {
            return;
        }
        if !self.peer_acks {
            self.spoil();
            return;
        }
        while self.kept > KEPT_MAX {
            let Some(fullest) = self.lanes.iter_mut().max_by_key(|l| l.held) else { break };
            match fullest.pop() {
                0 => break,
                freed => self.kept -= freed,
            }
        }
    }

    fn spoil(&mut self) {
        self.spoiled = true;
        // The other end was promised what a moved link is still sending again.
        if self.resending {
            return;
        }
        self.kept = 0;
        for l in &mut self.lanes {
            l.sent = VecDeque::new();
            l.held = 0;
        }
    }

    fn got(&mut self, lane: usize, data: &[u8]) {
        let l = &mut self.lanes[lane];
        l.got += 1;
        l.got_mark = mark(l.got_mark, print(data));
        self.unacked = true;
        self.unacked_bytes += data.len() as u64;
    }

    fn ack_due(&mut self, now: Instant) -> Option<Vec<u8>> {
        let waited = self.acked_at.is_none_or(|at| now.duration_since(at) >= ACK_EVERY);
        if !self.unacked || !(waited || self.unacked_bytes >= ACK_BYTES) {
            return None;
        }
        self.unacked = false;
        self.unacked_bytes = 0;
        self.acked_at = Some(now);
        let mut out = ACK.to_vec();
        out.push(self.epoch);
        put(&mut out, &self.lanes.each_ref().map(|l| l.got));
        Some(out)
    }

    fn on_ack(&mut self, data: &[u8]) {
        let Some((epoch, counts)) = data.split_first() else { return };
        let Some(counts) = numbers::<LANES>(counts) else { return };
        if *epoch != self.epoch || self.awaiting || self.spoiled {
            return;
        }
        self.peer_acks = true;
        for (l, got) in self.lanes.iter_mut().zip(counts) {
            if got > l.first + l.sent.len() as u64 {
                continue;
            }
            for _ in l.first..got {
                self.kept -= l.pop();
            }
        }
    }

    fn next_epoch(&mut self) -> Vec<u64> {
        let mut counts = Vec::with_capacity(LANES * 2);
        for l in &mut self.lanes {
            counts.extend([l.got, l.got_mark]);
            l.got = 0;
            l.got_mark = 0;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.unacked = false;
        self.unacked_bytes = 0;
        counts
    }

    /// Player: what goes to the host on the second link. From here on nothing of the first counts.
    fn ask(&mut self, dead: i64) -> Option<Vec<u8>> {
        if self.spoiled || !self.peer_acks || self.resending || self.awaiting
            || self.recovery_expired(Instant::now()) || !self.recovery_matches(dead)
        {
            return None;
        }
        let mut out = ASK.to_vec();
        let firsts = self.lanes.each_ref().map(|l| l.first);
        put(&mut out, &self.next_epoch());
        put(&mut out, &firsts);
        self.awaiting = true;
        self.dead = Some(dead);
        Some(out)
    }

    /// Host: the answer, once both ends can make the other whole.
    fn accept(&mut self, ask: &[u8], dead: i64) -> Option<Vec<u8>> {
        if self.spoiled || self.resending || self.awaiting
            || self.recovery_expired(Instant::now()) || !self.recovery_matches(dead)
        {
            return None;
        }
        let [got, firsts] = [ask.get(..LANES * 16)?, ask.get(LANES * 16..)?];
        let got = numbers::<{ LANES * 2 }>(got)?;
        let firsts = numbers::<LANES>(firsts)?;
        let fits = self.lanes.iter().enumerate().all(|(i, l)| l.matches(got[i * 2], got[i * 2 + 1]) && firsts[i] <= l.got);
        if !fits {
            return None;
        }
        let mut out = OK.to_vec();
        put(&mut out, &self.next_epoch());
        self.rebase(|i| got[i * 2]);
        self.dead = Some(dead);
        self.recovery = None;
        self.active_since = Some(Instant::now());
        Some(out)
    }

    /// Commit the new epoch and replay state only after the answer was accepted for sending.
    fn accept_and_reply(&mut self, ask: &[u8], dead: i64, reply: impl FnOnce(&[u8]) -> bool) -> Acceptance {
        let mut accepted = self.clone();
        let Some(ok) = accepted.accept(ask, dead) else { return Acceptance::Refused };
        if !reply(&ok) {
            return Acceptance::ReplyFailed;
        }
        *self = accepted;
        Acceptance::Accepted
    }

    /// Player: the host's answer. False when its counts do not fit what was sent.
    fn confirmed(&mut self, ok: &[u8]) -> bool {
        let Some(got) = numbers::<{ LANES * 2 }>(ok)
            .filter(|_| self.awaiting && !self.spoiled && !self.recovery_expired(Instant::now()))
        else { return false };
        if !self.lanes.iter().enumerate().all(|(i, l)| l.matches(got[i * 2], got[i * 2 + 1])) {
            return false;
        }
        self.awaiting = false;
        self.rebase(|i| got[i * 2]);
        self.recovery = None;
        self.active_since = Some(Instant::now());
        true
    }

    fn rebase(&mut self, got: impl Fn(usize) -> u64) {
        for (i, l) in self.lanes.iter_mut().enumerate() {
            l.rebase(got(i));
        }
        self.kept = self.lanes.iter().map(|l| l.held).sum();
        self.resending = self.lanes.iter().any(|l| !l.sent.is_empty());
    }

    /// Hands the kept messages to `send` in order, each lane as far as it has room.
    fn drain(&mut self, mut send: impl FnMut(usize, &Bytes) -> bool) {
        for (i, l) in self.lanes.iter_mut().enumerate() {
            while let Some((data, _)) = l.sent.get(l.resent) {
                if data.as_ref().is_some_and(|d| !send(i, d)) {
                    break;
                }
                l.resent += 1;
            }
        }
        self.resending = self.lanes.iter().any(|l| l.resent < l.sent.len());
        if self.spoiled && !self.resending {
            self.spoil();
        }
    }
}

#[derive(Default)]
pub(crate) struct Links {
    map: HashMap<PeerId, Link>,
    /// Test switch: reliable messages are kept but not sent, as on a link that carries nothing.
    pub(crate) mute: bool,
    /// First links a host moved off. The player closes its end once it has the answer; closing
    /// here first would look like a drop to a player still sending on it.
    retired: Vec<(Instant, NetConnection)>,
}

impl Links {
    pub(crate) fn tracked(&self) -> usize {
        self.map.values().map(|l| 1 + l.lanes.iter().map(|lane| lane.sent.len()).sum::<usize>()).sum()
    }

    pub(crate) fn can_go_on(&self, peer: PeerId) -> bool {
        self.map.get(&peer).is_some_and(|l| l.peer_acks && !l.spoiled)
    }

    /// Reliable sends wait while recovery is undecided or kept messages go out ahead of them.
    pub(crate) fn paused(&self, peer: PeerId) -> bool {
        self.map.get(&peer).is_some_and(|l| l.recovery.is_some() || l.awaiting || l.resending)
    }

    /// A terminal failure retains history until a validated move or explicit pump cleanup.
    pub(crate) fn recovering(&self, peer: PeerId) -> bool {
        self.map.get(&peer).is_some_and(|l| l.recovery.is_some())
    }

    /// A worker may observe a terminal send error before the pump handles its callback.
    /// Bind it to that exact SDK handle while the sender still holds `conns`; an old
    /// failure must never become a suspension of a concurrently installed replacement.
    /// The caller returns backpressure without recording the rejected message as sent.
    pub(crate) fn suspend_on_send_error(&mut self, peer: PeerId, generation: i64) -> bool {
        self.map.get_mut(&peer).is_some_and(|l| l.suspend(Some(generation), Instant::now()))
    }

    /// The first link may be gone while the host's answer is on its way. New sends wait
    /// until that answer validates the retained history for the second link.
    pub(crate) fn awaiting(&self, peer: PeerId) -> bool {
        self.map.get(&peer).is_some_and(|l| l.awaiting)
    }

    pub(crate) fn record(&mut self, peer: PeerId, lane: u16, data: &Bytes, keep: bool) {
        if data.first() != Some(&CONTROL) && (lane as usize) < LANES {
            self.map.entry(peer).or_default().record(lane as usize, data, keep);
        }
    }
}

fn close(conn: NetConnection) {
    conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
}

impl Shared {
    fn links(&self) -> std::sync::MutexGuard<'_, Links> {
        self.resume.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True for what the core must not see: a message of a replaced link, or a confirmation.
    pub(crate) fn resume_consumes(&self, peer: PeerId, conn_id: i64, data: &[u8]) -> bool {
        let mut links = self.links();
        let Some(link) = links.map.get_mut(&peer) else { return data.starts_with(ACK) };
        if link.consumes_generation(conn_id) {
            return true;
        }
        match data.strip_prefix(ACK) {
            Some(ack) => {
                link.on_ack(ack);
                true
            }
            None => false,
        }
    }

    pub(crate) fn resume_got(&self, peer: PeerId, lane: u16, data: &[u8]) {
        if data.first() != Some(&CONTROL) && (lane as usize) < LANES {
            self.links().map.entry(peer).or_default().got(lane as usize, data);
        }
    }

    /// `conn` becomes the peer's link and starts from nothing; what `dead` still delivers is
    /// not part of it. One step for the senders: none can send on the new link and be counted
    /// on the old.
    pub(crate) fn link_start(&self, peer: PeerId, conn: NetConnection, dead: Option<i64>) -> Option<NetConnection> {
        let mut conns = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        self.links().map.insert(peer, Link { dead, active_since: Some(Instant::now()), ..Link::default() });
        conns.insert(peer, conn)
    }

    pub(crate) fn link_end(&self, peer: PeerId) -> Option<NetConnection> {
        let mut conns = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        self.links().map.remove(&peer);
        conns.remove(&peer)
    }

    pub(crate) fn resume_clear(&self) {
        for (_, conn) in std::mem::take(&mut *self.links()).retired {
            close(conn);
        }
    }

    pub(crate) fn resume_spoil(&self, peer: PeerId) {
        if let Some(link) = self.links().map.get_mut(&peer) {
            link.spoil();
        }
    }

    pub(crate) fn resume_can_go_on(&self, peer: PeerId) -> bool {
        self.links().can_go_on(peer)
    }

    /// Called only by the dialing side after checking that no other standby
    /// attempt is running. Recording the attempt before starting it rate-limits
    /// failures without changing the age of the working connection.
    pub(crate) fn resume_turn_rotation_due(&self, peer: PeerId, interval: Duration) -> Option<Duration> {
        let mut links = self.links();
        links.map.get_mut(&peer)?.turn_rotation_due(Instant::now(), interval)
    }

    /// Called while a pump may already hold `conns`: acquire only the resume lock here.
    /// Validate the failed generation, or bind provisional state without extending its deadline.
    pub(crate) fn resume_suspend(&self, peer: PeerId, generation: i64) -> bool {
        self.links().map.get_mut(&peer).is_some_and(|l| l.suspend(Some(generation), Instant::now()))
    }

    pub(crate) fn resume_is_suspended(&self, peer: PeerId) -> bool {
        self.links().recovering(peer)
    }

    /// An independent handoff installed a different generation. Discard only the old
    /// generation's suspension; neither its stream ledger nor the new connection is reset.
    pub(crate) fn resume_discard_recovery(&self, peer: PeerId, expected_generation: i64) -> bool {
        let mut links = self.links();
        let Some(link) = links.map.get_mut(&peer) else { return false };
        if !link.recovery.as_ref().is_some_and(|r| r.generation == Some(expected_generation)) {
            return false;
        }
        link.recovery = None;
        true
    }

    /// The pump binds provisional failures and performs generation-checked expiry cleanup.
    /// Returning an expired entry does not remove its history or make its handle writable.
    pub(crate) fn resume_recoveries(&self) -> Vec<(PeerId, Option<i64>, bool)> {
        let now = Instant::now();
        self.links().map.iter().filter_map(|(&peer, link)| {
            let recovery = link.recovery.as_ref()?;
            Some((peer, recovery.generation, now >= recovery.deadline || !link.recovery_usable()))
        }).collect()
    }

    pub(crate) fn resume_mute(&self, on: bool) {
        self.links().mute = on;
    }

    /// Once per pump pass: kept messages go out as the new link takes them, and peers hear what arrived.
    pub(crate) fn resume_tick(&self) {
        let conns = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        let mut links = self.links();
        let now = Instant::now();
        while links.retired.first().is_some_and(|(at, _)| now.duration_since(*at) >= RETIRED_FOR) {
            close(links.retired.remove(0).1);
        }
        links.map.retain(|peer, _| conns.contains_key(peer));
        for (peer, link) in links.map.iter_mut() {
            if link.recovery.is_some() || link.awaiting {
                continue;
            }
            let Some(conn) = conns.get(peer) else { continue };
            if link.resending {
                link.drain(|lane, data| {
                    let sent = conn.send_message_on_lane(data, SendFlags::RELIABLE_NO_NAGLE, lane as u16).is_ok();
                    if sent {
                        self.count_handed(*peer, data.len(), true);
                    }
                    sent
                });
            }
            if let Some(ack) = link.ack_due(now) {
                let _ = conn.send_message_on_lane(&ack, SendFlags::UNRELIABLE_NO_NAGLE, crate::transport::LANE_UNRELIABLE);
            }
        }
    }

    /// Player: the second link works while the first stays silent. None when this link cannot
    /// say what it is missing, and the move is a reconnect.
    pub(crate) fn resume_ask(&self, host: PeerId, first_link: i64) -> Option<Vec<u8>> {
        self.links().map.get_mut(&host)?.ask(first_link)
    }
}

pub(crate) fn is_ask(data: &[u8]) -> bool {
    data.starts_with(ASK)
}

/// Some(accepted) for the host's answer to an ask.
pub(crate) fn answer(data: &[u8]) -> Option<bool> {
    if data.starts_with(OK) {
        Some(true)
    } else {
        (data == NO).then_some(false)
    }
}

/// Host: a player asks to go on with its held second link. True once that link is the player's.
pub(crate) fn asked(
    shared: &Shared,
    standby: &mut Standby,
    swaps: &mut Swaps,
    conn_gen: &mut HashMap<PeerId, i64>,
    peer: PeerId,
    conn_id: i64,
    data: &[u8],
) -> bool {
    if !standby.holds(peer, conn_id) {
        return false;
    }
    let mut conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    let first_link = conn_gen.get(&peer).copied();
    let mut links = shared.links();
    let accepted = match (first_link, swaps.busy(peer)) {
        (Some(first_link), false) => links.map.get_mut(&peer).map_or(Acceptance::Refused, |link| {
            link.accept_and_reply(&data[ASK.len()..], first_link, |ok| standby.say(peer, ok))
        }),
        _ => Acceptance::Refused,
    };
    match accepted {
        Acceptance::Refused => {
            eprintln!("standby link: {peer} moves to its second link as a reconnect");
            let _ = standby.say(peer, NO);
            return false;
        }
        Acceptance::ReplyFailed => {
            eprintln!("standby link: could not queue the resume answer to {peer}; retaining the previous session state");
            return false;
        }
        Acceptance::Accepted => {}
    }
    let Some((conn, id)) = standby.take_held(peer) else { return false };
    swaps.cancel(peer);
    if let Some(old) = conns.insert(peer, conn) {
        links.retired.push((Instant::now(), old));
    }
    conn_gen.insert(peer, id);
    eprintln!("standby link: {peer} goes on with its second link");
    true
}

pub(crate) enum Answered {
    /// The second link is the host's link now.
    Moved,
    /// The host takes it as a reconnect.
    Refused,
    /// Nothing sure is left of either link: both close and the host is dialed again.
    Broken,
}

/// Player: the host answered the ask.
pub(crate) fn answered(
    shared: &Shared,
    standby: &mut Standby,
    swaps: &mut Swaps,
    conn_gen: &mut HashMap<PeerId, i64>,
    host: PeerId,
    data: &[u8],
) -> Answered {
    if answer(data) != Some(true) {
        return Answered::Refused;
    }
    let mut conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    let mut links = shared.links();
    // Validate on a clone first. A rejected or malformed answer must not
    // advance the old live link's epoch or discard its replay history.
    let staged = if swaps.busy(host) {
        None
    } else {
        links.map.get(&host).cloned().and_then(|mut link| {
            link.confirmed(&data[OK.len()..]).then_some(link)
        })
    };
    let Some(staged) = staged else {
        eprintln!("standby link: the answer of host {host} does not fit what was sent, dialing it again");
        return Answered::Broken;
    };
    let Some(taken) = standby.take() else { return Answered::Broken };
    links.map.insert(host, staged);
    links.mute = false;
    swaps.cancel(host);
    if let Some(old) = conns.insert(host, taken.conn) {
        close(old);
    }
    conn_gen.insert(host, taken.id);
    eprintln!("standby link: going on with the second link to {host}");
    Answered::Moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_rotation_happens_before_expiry_and_retries_without_resetting_age() {
        let interval = Duration::from_secs(180);
        let now = Instant::now();
        let mut link = Link {
            peer_acks: true,
            active_since: Some(now - Duration::from_secs(179)),
            ..Link::default()
        };
        assert_eq!(link.turn_rotation_due(now, interval), None);
        let due = now + Duration::from_secs(1);
        assert_eq!(link.turn_rotation_due(due, interval), Some(interval));
        assert_eq!(link.turn_rotation_due(due + Duration::from_secs(29), interval), None);
        assert_eq!(link.turn_rotation_due(due + Duration::from_secs(30), interval), Some(Duration::from_secs(210)));
        // Only a *successful* handover resets the connection age.
        link.active_since = Some(due + Duration::from_secs(30));
        assert_eq!(link.turn_rotation_due(due + Duration::from_secs(31), interval), None);
    }

    #[test]
    fn turn_rotation_never_interrupts_an_unreplayable_session() {
        let now = Instant::now();
        let mut link = Link {
            active_since: Some(now - Duration::from_secs(240)),
            ..Link::default()
        };
        let interval = Duration::from_secs(180);
        assert_eq!(link.turn_rotation_due(now, interval), None, "no peer ACKs");
        link.peer_acks = true;
        link.awaiting = true;
        assert_eq!(link.turn_rotation_due(now, interval), None, "already awaiting a move");
        link.awaiting = false;
        link.resending = true;
        assert_eq!(link.turn_rotation_due(now, interval), None, "still replaying");
        link.resending = false;
        link.spoiled = true;
        assert_eq!(link.turn_rotation_due(now, interval), None, "retained history spoiled");
        link.spoiled = false;
        assert_eq!(link.turn_rotation_due(now, interval), Some(Duration::from_secs(240)));
    }

    fn msg(lane: usize, n: u64) -> Bytes {
        let mut v = vec![1u8, lane as u8];
        v.extend_from_slice(&n.to_le_bytes());
        v.resize(10 + (n % 7) as usize, 0);
        Bytes::from(v)
    }

    /// One direction of a link: what `from` sent and how much of each lane the wire carried.
    fn send(from: &mut Link, lane: usize, n: u64) -> Bytes {
        let data = msg(lane, n);
        from.record(lane, &data, true);
        data
    }

    fn deliver(to: &mut Link, out: &mut Vec<Bytes>, lane: usize, data: Bytes) {
        to.got(lane, &data);
        out.push(data);
    }

    #[test]
    fn a_move_sends_exactly_what_the_other_end_missed() {
        let (mut player, mut host) = (Link::default(), Link::default());
        let (mut at_host, mut at_player) = (Vec::new(), Vec::new());
        // The first link carries the first messages of each lane, then nothing.
        for lane in 1..4 {
            for n in 0..20 {
                let up = send(&mut player, lane, n);
                let down = send(&mut host, lane, n);
                if n < 5 + lane as u64 {
                    deliver(&mut host, &mut at_host, lane, up);
                    deliver(&mut player, &mut at_player, lane, down);
                }
            }
        }
        let now = Instant::now();
        let ack = host.ack_due(now).expect("the host heard something");
        player.on_ack(&ack[ACK.len()..]);
        let ack = player.ack_due(now).expect("the player heard something");
        host.on_ack(&ack[ACK.len()..]);
        assert!(player.kept < 3 * 20 * 90);

        let ask = player.ask(7).expect("the host confirms, so the player can ask");
        // Sent on the first link after the ask: still the player's to send again.
        let late = send(&mut player, 1, 20);
        let ok = host.accept(&ask[ASK.len()..], 3).expect("the counts fit");
        assert!(player.confirmed(&ok[OK.len()..]));
        assert!(host.resending && player.resending);

        host.drain(|lane, data| {
            deliver(&mut player, &mut at_player, lane, data.clone());
            true
        });
        player.drain(|lane, data| {
            deliver(&mut host, &mut at_host, lane, data.clone());
            true
        });
        assert!(!host.resending && !player.resending);
        for lane in 1..4 {
            let want: Vec<Bytes> = (0..20).map(|n| msg(lane, n)).collect();
            let got: Vec<Bytes> = at_player.iter().filter(|m| m[1] == lane as u8).cloned().collect();
            assert_eq!(got, want, "lane {lane} down");
            let mut want = want;
            if lane == 1 {
                want.push(late.clone());
            }
            let got: Vec<Bytes> = at_host.iter().filter(|m| m[1] == lane as u8).cloned().collect();
            assert_eq!(got, want, "lane {lane} up");
        }
        // A second move starts from the new counts.
        let ack = host.ack_due(now + ACK_EVERY).expect("the host heard the rest");
        player.on_ack(&ack[ACK.len()..]);
        assert_eq!(player.kept, 0);
        let ask = player.ask(8).expect("asks again");
        assert!(host.accept(&ask[ASK.len()..], 4).is_some());
    }

    #[test]
    fn a_drain_stops_where_the_link_is_full_and_goes_on_later() {
        let (mut player, mut host) = (Link::default(), Link::default());
        for n in 0..6 {
            send(&mut host, 2, n);
        }
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        let ok = host.accept(&ask[ASK.len()..], 1).unwrap();
        assert!(player.confirmed(&ok[OK.len()..]));
        let mut out = Vec::new();
        let mut room = 2;
        host.drain(|_, data| {
            let fits = room > 0;
            if fits {
                room -= 1;
                out.push(data.clone());
            }
            fits
        });
        assert!(host.resending);
        host.drain(|_, data| {
            out.push(data.clone());
            true
        });
        assert!(!host.resending);
        assert_eq!(out, (0..6).map(|n| msg(2, n)).collect::<Vec<_>>());
    }

    #[test]
    fn counts_that_do_not_fit_are_refused() {
        let (mut player, mut host) = (Link::default(), Link::default());
        for n in 0..4 {
            let data = send(&mut host, 1, n);
            player.got(1, &data);
        }
        player.peer_acks = true;
        // The player counted a message the host never sent.
        player.got(1, &msg(1, 4));
        let ask = player.ask(1).unwrap();
        assert!(host.accept(&ask[ASK.len()..], 1).is_none());

        // Same count, but one message went missing and a later one of the same length came.
        let (mut player, mut host) = (Link::default(), Link::default());
        for n in [0, 7, 14] {
            send(&mut host, 1, n);
        }
        player.got(1, &msg(1, 0));
        player.got(1, &msg(1, 14));
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        assert!(host.accept(&ask[ASK.len()..], 1).is_none());
    }

    #[test]
    fn a_link_whose_oldest_messages_were_let_go_cannot_go_on() {
        let (mut player, mut host) = (Link::default(), Link::default());
        host.peer_acks = true;
        let big = Bytes::from(vec![1u8; 1 << 20]);
        for _ in 0..6 {
            host.record(1, &big, true);
        }
        assert!(host.kept <= KEPT_MAX && host.lanes[1].first > 0);
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        assert!(host.accept(&ask[ASK.len()..], 1).is_none());
    }

    #[test]
    fn a_peer_that_never_confirms_is_not_kept_for() {
        let mut link = Link::default();
        let big = Bytes::from(vec![1u8; 1 << 20]);
        for _ in 0..6 {
            link.record(1, &big, true);
        }
        assert!(link.spoiled && link.kept == 0);
        assert!(link.ask(1).is_none());
    }

    #[test]
    fn lan_frames_count_but_are_not_sent_again() {
        let (mut player, mut host) = (Link::default(), Link::default());
        let frame = msg(3, 99);
        send(&mut host, 3, 0);
        host.record(3, &frame, false);
        send(&mut host, 3, 1);
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        let ok = host.accept(&ask[ASK.len()..], 1).unwrap();
        assert!(player.confirmed(&ok[OK.len()..]));
        let mut out = Vec::new();
        host.drain(|_, data| {
            out.push(data.clone());
            true
        });
        assert_eq!(out, vec![msg(3, 0), msg(3, 1)]);
    }

    #[test]
    fn a_swapped_link_read_out_of_order_still_fits() {
        let (mut player, mut host) = (Link::default(), Link::default());
        let sent: Vec<Bytes> = (0..6).map(|n| send(&mut host, 2, n)).collect();
        // The new link's messages are read before the old link's last ones.
        for n in [0, 1, 4, 5, 2, 3] {
            player.got(2, &sent[n]);
        }
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        assert!(host.accept(&ask[ASK.len()..], 1).is_some());
    }

    #[test]
    fn a_link_spoiled_mid_move_still_sends_the_rest_again() {
        let (mut player, mut host) = (Link::default(), Link::default());
        for n in 0..5 {
            send(&mut host, 1, n);
        }
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        let ok = host.accept(&ask[ASK.len()..], 1).unwrap();
        assert!(player.confirmed(&ok[OK.len()..]));
        let mut out = Vec::new();
        let mut room = 2;
        host.drain(|_, data| {
            let fits = room > 0;
            if fits {
                room -= 1;
                out.push(data.clone());
            }
            fits
        });
        host.spoil();
        // A path mark the mesh sends meanwhile goes out behind them.
        host.record(1, &msg(1, 5), true);
        host.drain(|_, data| {
            out.push(data.clone());
            true
        });
        assert!(!host.resending && host.kept == 0);
        assert_eq!(out, (0..6).map(|n| msg(1, n)).collect::<Vec<_>>());
        assert!(host.ask(1).is_none());
    }

    #[test]
    fn an_ack_from_before_the_move_changes_nothing() {
        let (mut player, mut host) = (Link::default(), Link::default());
        for n in 0..3 {
            let data = send(&mut host, 1, n);
            player.got(1, &data);
        }
        let stale = player.ack_due(Instant::now()).unwrap();
        host.on_ack(&stale[ACK.len()..]);
        assert_eq!(host.lanes[1].sent.len(), 0);
        player.peer_acks = true;
        let ask = player.ask(1).unwrap();
        let _ = host.accept(&ask[ASK.len()..], 1).unwrap();
        for n in 0..3 {
            send(&mut host, 1, n);
        }
        host.on_ack(&stale[ACK.len()..]);
        assert_eq!(host.lanes[1].sent.len(), 3);
    }

    #[test]
    fn terminal_recovery_replays_only_the_missing_suffix_on_each_lane() {
        let (mut player, mut host) = (Link::default(), Link::default());
        let (mut at_host, mut at_player) = (Vec::new(), Vec::new());
        for lane in 1..4 {
            for n in 0..12 {
                let up = send(&mut player, lane, n);
                let down = send(&mut host, lane, n);
                if n < lane as u64 + 2 {
                    deliver(&mut host, &mut at_host, lane, up);
                    deliver(&mut player, &mut at_player, lane, down);
                }
            }
        }
        let now = Instant::now();
        let ack = host.ack_due(now).unwrap();
        player.on_ack(&ack[ACK.len()..]);
        let ack = player.ack_due(now).unwrap();
        host.on_ack(&ack[ACK.len()..]);

        assert!(player.suspend(Some(7), now));
        assert!(host.suspend(Some(3), now));
        assert_eq!((player.epoch, host.epoch), (0, 0), "failure must not start a new stream epoch");
        let counts = player.lanes.each_ref().map(|lane| (lane.got, lane.got_mark));
        // A message queued on the dead link must not enter the core after its snapshot freezes.
        if !player.consumes_generation(7) {
            deliver(&mut player, &mut at_player, 1, msg(1, 3));
        }
        assert_eq!(player.lanes.each_ref().map(|lane| (lane.got, lane.got_mark)), counts);

        let ask = player.ask(7).unwrap();
        let mut reply = None;
        assert!(matches!(host.accept_and_reply(&ask[ASK.len()..], 3, |ok| {
            reply = Some(ok.to_vec());
            true
        }), Acceptance::Accepted));
        assert!(host.recovery.is_none());
        assert!(player.recovery.is_some(), "the player's answer is still in flight");
        assert!(player.confirmed(&reply.unwrap()[OK.len()..]));
        assert!(player.recovery.is_none());
        assert!(host.consumes_generation(3) && player.consumes_generation(7));

        host.drain(|lane, data| {
            deliver(&mut player, &mut at_player, lane, data.clone());
            true
        });
        player.drain(|lane, data| {
            deliver(&mut host, &mut at_host, lane, data.clone());
            true
        });
        for lane in 1..4 {
            let want: Vec<Bytes> = (0..12).map(|n| msg(lane, n)).collect();
            let up: Vec<Bytes> = at_host.iter().filter(|m| m[1] == lane as u8).cloned().collect();
            let down: Vec<Bytes> = at_player.iter().filter(|m| m[1] == lane as u8).cloned().collect();
            assert_eq!(up, want, "lane {lane} up must have neither a gap nor a duplicate");
            assert_eq!(down, want, "lane {lane} down must have neither a gap nor a duplicate");
        }
    }

    #[test]
    fn sender_recovery_stays_bound_without_extending_its_deadline() {
        let mut links = Links::default();
        links.map.insert(42, Link { peer_acks: true, dead: Some(5), ..Link::default() });
        assert!(links.suspend_on_send_error(42, 7));
        assert!(links.recovering(42) && links.paused(42));
        let link = links.map.get_mut(&42).unwrap();
        let deadline = link.recovery.as_ref().unwrap().deadline;
        assert_eq!(link.recovery.as_ref().unwrap().generation, Some(7));
        let before_expiry = deadline - Duration::from_secs(1);
        assert!(link.suspend(Some(7), before_expiry));
        assert!(link.suspend(Some(7), before_expiry));
        assert!(link.suspend(None, before_expiry));
        assert!(!link.suspend(Some(8), before_expiry));
        assert_eq!(link.recovery.as_ref().unwrap().generation, Some(7));
        assert_eq!(link.recovery.as_ref().unwrap().deadline, deadline);
        assert!(link.consumes_generation(5) && link.consumes_generation(7));
        assert!(!link.consumes_generation(8));
        assert!(!link.suspend(Some(7), deadline));
        assert!(link.recovery.is_some(), "expiry must stay paused until pump cleanup");
    }

    #[test]
    fn expired_recovery_cannot_start_accept_or_complete_a_move() {
        let mut expired = Link { peer_acks: true, ..Link::default() };
        assert!(expired.suspend(Some(7), Instant::now()));
        expired.recovery.as_mut().unwrap().deadline = Instant::now();
        assert!(expired.ask(7).is_none());
        assert_eq!(expired.epoch, 0);

        let (mut player, mut host) = (
            Link { peer_acks: true, ..Link::default() },
            Link { peer_acks: true, ..Link::default() },
        );
        assert!(player.suspend(Some(7), Instant::now()));
        let ask = player.ask(7).unwrap();
        assert!(expired.accept(&ask[ASK.len()..], 7).is_none());
        let ok = host.accept(&ask[ASK.len()..], 3).unwrap();
        player.recovery.as_mut().unwrap().deadline = Instant::now();
        assert!(!player.confirmed(&ok[OK.len()..]));
        assert!(player.awaiting && player.recovery.is_some());
    }

    #[test]
    fn a_failed_ok_enqueue_does_not_commit_epoch_history_or_recovery() {
        let (mut player, mut host) = (
            Link { peer_acks: true, ..Link::default() },
            Link { peer_acks: true, ..Link::default() },
        );
        for n in 0..6 {
            let data = send(&mut host, 2, n);
            if n < 2 {
                player.got(2, &data);
            }
        }
        assert!(host.suspend(Some(3), Instant::now()));
        let deadline = host.recovery.as_ref().unwrap().deadline;
        let kept = host.kept;
        let ask = player.ask(7).unwrap();
        let mut attempted = false;
        assert!(matches!(host.accept_and_reply(&ask[ASK.len()..], 3, |ok| {
            attempted = true;
            assert!(ok.starts_with(OK));
            false
        }), Acceptance::ReplyFailed));
        assert!(attempted);
        assert_eq!(host.epoch, 0);
        assert_eq!(host.kept, kept);
        assert_eq!(host.lanes[2].first, 0);
        assert_eq!(host.lanes[2].sent.len(), 6);
        assert_eq!(host.recovery.as_ref().unwrap().deadline, deadline);
        assert_eq!(host.recovery.as_ref().unwrap().generation, Some(3));
        assert!(!host.resending && host.dead.is_none());

        let mut reply = None;
        assert!(matches!(host.accept_and_reply(&ask[ASK.len()..], 3, |ok| {
            reply = Some(ok.to_vec());
            true
        }), Acceptance::Accepted));
        assert!(player.confirmed(&reply.unwrap()[OK.len()..]));
        let mut replayed = Vec::new();
        host.drain(|_, data| {
            replayed.push(data.clone());
            true
        });
        assert_eq!(replayed, (2..6).map(|n| msg(2, n)).collect::<Vec<_>>());
    }

    #[test]
    fn unusable_history_cannot_be_held_for_terminal_recovery() {
        let now = Instant::now();
        assert!(!Link::default().suspend(Some(1), now));
        let mut spoiled = Link { peer_acks: true, spoiled: true, ..Link::default() };
        assert!(!spoiled.suspend(Some(1), now));
        let mut replaying = Link { peer_acks: true, resending: true, ..Link::default() };
        assert!(!replaying.suspend(Some(1), now));
        let mut awaiting = Link { peer_acks: true, awaiting: true, ..Link::default() };
        assert!(awaiting.suspend(Some(1), now), "an answer already in flight can finish recovery");
    }

    #[test]
    fn clearing_a_stale_marker_requires_its_bound_generation_and_keeps_history() {
        let shared = Shared::new(true);
        let mut link = Link { peer_acks: true, dead: Some(5), epoch: 4, ..Link::default() };
        send(&mut link, 2, 9);
        let kept = link.kept;
        assert!(link.suspend(None, Instant::now()));
        shared.links().map.insert(42, link);
        assert!(!shared.resume_discard_recovery(42, 7), "a provisional marker must be bound first");
        assert!(shared.resume_suspend(42, 7));
        assert!(!shared.resume_discard_recovery(42, 8), "an unrelated generation cannot clear it");
        assert!(shared.resume_is_suspended(42));
        assert!(shared.resume_discard_recovery(42, 7));
        let links = shared.links();
        let link = links.map.get(&42).unwrap();
        assert!(link.recovery.is_none());
        assert_eq!(link.kept, kept);
        assert_eq!(link.lanes[2].sent.len(), 1);
        assert_eq!(link.epoch, 4);
        assert_eq!(link.dead, Some(5));
    }

    #[test]
    fn control_payloads_never_look_like_core_frames() {
        for c in [ACK, ASK, OK, NO] {
            assert_ne!(c[0], porthole_core::protocol::VERSION);
        }
    }
}
