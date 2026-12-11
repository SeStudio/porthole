//! Moves a peer onto a fresh connection without the core seeing a drop.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use bytes::Bytes;
use steamworks::networking_sockets::NetConnection;
use steamworks::networking_types::{AppNetConnectionEnd, NetConnectionEnd, NetworkingConnectionState, SendFlags};

use crate::transport::{LANES, Shared, SwapStage};
use porthole_core::transport::PeerId;

/// Core frames start with the protocol version, never this.
const CONTROL: u8 = 0xFF;
const SWAP_NEXT: &[u8] = &[CONTROL, b'S', b'N'];
const DIAL_AGAIN: &[u8] = &[CONTROL, b'D', b'A'];
const SWAPPED: &[u8] = &[CONTROL, b'S', b'W'];

/// A host forgets an asked-for swap the player never dialed.
const EXPECT_FOR: Duration = Duration::from_secs(30);
/// Past this the old link's last messages count as lost and held ones go out.
const MARKS_WAIT: Duration = Duration::from_secs(8);
/// Retry interval; the player gives up after ASK_FOR.
const ASK_AGAIN: Duration = Duration::from_secs(5);
const ASK_FOR: Duration = Duration::from_secs(15);
/// A repeated ask from the same player is answered at most this often.
const ASK_ANSWER_EVERY: Duration = Duration::from_secs(2);
/// What the new link may bring before the old one finishes; past it the swap moves on, as it
/// does when MARKS_WAIT runs out.
const HELD_MAX: usize = 4 << 20;
/// A host sends on a link it accepted once the player used it or marked the old one, or after
/// this: a link dialed for a silent host looks the same until its first message.
const FIRST_WORD_WAIT: Duration = Duration::from_secs(1);

pub(crate) enum Received {
    Message(Bytes),
    Held,
    /// Held messages from the new link, in order.
    Released(Vec<Bytes>),
    /// Player side.
    DialAgain,
    /// Host side; DIAL_AGAIN was sent.
    Asked,
}

struct Swap {
    old_id: i64,
    new_id: i64,
    pending: Option<NetConnection>,
    /// Kept open until its last messages are in.
    old: Option<NetConnection>,
    up_at: Option<Instant>,
    /// One bit per old-link lane our SWAPPED went out on.
    marked: u32,
    marks: usize,
    held: Vec<Bytes>,
    held_bytes: usize,
    since: Instant,
    wait_first_word: bool,
}

#[derive(Default)]
pub(crate) struct Swaps {
    /// A player answers each DIAL_AGAIN with its own new link, so dials are counted.
    expected: HashMap<PeerId, (Instant, u32)>,
    /// (first asked, last asked).
    asked: HashMap<PeerId, (Instant, Instant)>,
    live: HashMap<PeerId, Swap>,
    /// SWAPPED that arrived before our end of the new link was up, by connection.
    early: HashMap<PeerId, (i64, usize)>,
    deferred: HashSet<PeerId>,
    pub(crate) progress: Vec<(PeerId, SwapStage)>,
    /// Peers whose swap may have lost messages: what each end counted no longer matches.
    pub(crate) lossy: Vec<PeerId>,
}

pub(crate) fn send_control(shared: &Shared, peer: PeerId, what: &[u8]) -> bool {
    let conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
    conns.get(&peer).is_some_and(|c| c.send_message_on_lane(what, SendFlags::RELIABLE_NO_NAGLE, 0).is_ok())
}

impl Swaps {
    /// Swaps in any stage, for a memory report.
    pub(crate) fn tracked(&self) -> usize {
        self.expected.len() + self.asked.len() + self.live.len() + self.early.len() + self.deferred.len()
    }

    pub(crate) fn ask(&mut self, shared: &Shared, host: PeerId) {
        if self.live.contains_key(&host) {
            return;
        }
        if send_control(shared, host, SWAP_NEXT) {
            eprintln!("link swap: asked host {host} to take a new link");
            let first = self.asked.get(&host).map_or_else(Instant::now, |(first, _)| *first);
            self.asked.insert(host, (first, Instant::now()));
            self.progress.push((host, SwapStage::Asking));
        } else {
            self.progress.push((host, SwapStage::Failed));
        }
    }

    /// Host side: the next connection from `peer` replaces its current one.
    pub(crate) fn invite(&mut self, shared: &Shared, peer: PeerId) {
        if send_control(shared, peer, DIAL_AGAIN) {
            eprintln!("link swap: told {peer} to dial a new link");
            let waiting = self.expected.get(&peer).map_or(0, |(_, n)| *n);
            self.expected.insert(peer, (Instant::now(), waiting + 1));
            self.progress.push((peer, SwapStage::Asking));
        } else {
            self.progress.push((peer, SwapStage::Failed));
        }
    }

    pub(crate) fn expects(&mut self, peer: PeerId) -> bool {
        match self.expected.get_mut(&peer) {
            Some((_, n)) if *n > 1 => {
                *n -= 1;
                true
            }
            Some(_) => self.expected.remove(&peer).is_some(),
            None => false,
        }
    }

    pub(crate) fn busy(&self, peer: PeerId) -> bool {
        self.live.contains_key(&peer)
    }

    /// Answered once the running swap ends.
    pub(crate) fn defer(&mut self, host: PeerId) {
        self.deferred.insert(host);
    }

    pub(crate) fn take_deferred(&mut self) -> Vec<PeerId> {
        let ready: Vec<PeerId> = self.deferred.iter().copied().filter(|p| !self.live.contains_key(p)).collect();
        for p in &ready {
            self.deferred.remove(p);
        }
        ready
    }

    /// Replaces link `old_id` once `new` is up.
    pub(crate) fn dialed(&mut self, peer: PeerId, old_id: i64, new: NetConnection, new_id: i64) {
        eprintln!("link swap: new link to {peer} opening");
        self.asked.remove(&peer);
        self.progress.push((peer, SwapStage::Dialing));
        let marks = self.early.remove(&peer).filter(|(id, _)| *id == old_id).map_or(0, |(_, n)| n);
        self.live.insert(peer, Swap {
            old_id,
            new_id,
            pending: Some(new),
            old: None,
            up_at: None,
            marked: 0,
            marks,
            held: Vec::new(),
            held_bytes: 0,
            since: Instant::now(),
            wait_first_word: false,
        });
    }

    pub(crate) fn accepted(&mut self, peer: PeerId, old_id: i64, new: NetConnection, new_id: i64) {
        self.dialed(peer, old_id, new, new_id);
        if let Some(swap) = self.live.get_mut(&peer) {
            swap.up_at = Some(Instant::now());
            // Its marks can be here before the link is.
            swap.wait_first_word = swap.marks == 0;
        }
    }

    /// Host side: the link just accepted as `peer`'s new one is its second link for a silent
    /// host instead. Nothing was sent on it yet; the swap it was taken for is still expected.
    pub(crate) fn not_a_swap(&mut self, peer: PeerId, conn_id: i64) -> Option<(NetConnection, i64)> {
        let swap = self.live.get(&peer).filter(|s| s.new_id == conn_id && s.wait_first_word && s.pending.is_some())?;
        let old_id = swap.old_id;
        let conn = self.live.remove(&peer)?.pending?;
        self.expected.insert(peer, (Instant::now(), 1));
        Some((conn, old_id))
    }

    /// False while the old lanes have no room; `force` once the far side stopped waiting for marks.
    fn install(&mut self, shared: &Shared, peer: PeerId, force: bool) -> bool {
        let Some(swap) = self.live.get_mut(&peer) else { return false };
        if swap.pending.is_none() {
            return true;
        }
        let mut conns = shared.conns.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = conns.get(&peer) {
            for lane in 0..LANES as u16 {
                if swap.marked & (1 << lane) == 0 && old.send_message_on_lane(SWAPPED, SendFlags::RELIABLE_NO_NAGLE, lane).is_ok() {
                    swap.marked |= 1 << lane;
                }
            }
            if swap.marked != (1 << LANES) - 1 {
                if !force {
                    return false;
                }
                self.lossy.push(peer);
            }
        }
        let new = swap.pending.take().expect("checked above");
        swap.old = conns.insert(peer, new);
        eprintln!("link swap: {peer} sends on the new link now");
        self.progress.push((peer, SwapStage::Switching));
        swap.since = Instant::now();
        true
    }

    pub(crate) fn clear(&mut self) {
        for (_, swap) in self.live.drain() {
            for conn in [swap.pending, swap.old].into_iter().flatten() {
                conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
            }
        }
        *self = Swaps::default();
    }

    /// The old link stays as it is.
    pub(crate) fn cancel(&mut self, peer: PeerId) -> Vec<Bytes> {
        self.early.remove(&peer);
        let waiting = self.asked.remove(&peer).is_some() | self.expected.remove(&peer).is_some();
        let Some(swap) = self.live.remove(&peer) else {
            if waiting {
                self.progress.push((peer, SwapStage::Failed));
            }
            return Vec::new();
        };
        eprintln!("link swap: {peer} stays on its old link");
        self.progress.push((peer, SwapStage::Failed));
        for conn in [swap.pending, swap.old].into_iter().flatten() {
            conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
        }
        swap.held
    }

    pub(crate) fn receive(&mut self, shared: &Shared, peer: PeerId, conn_id: i64, data: Bytes) -> Received {
        if let Some(swap) = self.live.get_mut(&peer)
            && swap.wait_first_word
            && (conn_id == swap.new_id || &data[..] == SWAPPED)
        {
            swap.wait_first_word = false;
        }
        if data.first() == Some(&CONTROL) {
            match &data[..] {
                SWAP_NEXT => {
                    // Anyone linked can send this; a repeat only resends the answer, now and then.
                    let answered_lately = self.expected.get(&peer).is_some_and(|(at, _)| at.elapsed() < ASK_ANSWER_EVERY);
                    if self.live.contains_key(&peer) || answered_lately {
                        return Received::Asked;
                    }
                    if self.expected.contains_key(&peer) {
                        send_control(shared, peer, DIAL_AGAIN);
                        if let Some((at, _)) = self.expected.get_mut(&peer) {
                            *at = Instant::now();
                        }
                        return Received::Asked;
                    }
                    self.invite(shared, peer);
                    return Received::Asked;
                }
                DIAL_AGAIN => return Received::DialAgain,
                SWAPPED => {
                    let Some(s) = self.live.get_mut(&peer) else {
                        let early = self.early.entry(peer).or_insert((conn_id, 0));
                        if early.0 != conn_id {
                            *early = (conn_id, 0);
                        }
                        early.1 += 1;
                        return Received::Held;
                    };
                    if conn_id == s.old_id {
                        s.marks += 1;
                    }
                    if s.marks >= LANES && s.old.is_some() {
                        return Received::Released(self.finish(peer));
                    }
                    return Received::Held;
                }
                _ => return Received::Held,
            }
        }
        match self.live.get_mut(&peer) {
            Some(swap) if conn_id != swap.old_id => {
                swap.held_bytes += data.len();
                swap.held.push(data);
                if swap.held_bytes > HELD_MAX {
                    eprintln!("link swap: {peer} sent {} MB on its new link before the old one finished, moving anyway", HELD_MAX >> 20);
                    return Received::Released(self.finish(peer));
                }
                Received::Held
            }
            _ => Received::Message(data),
        }
    }

    fn finish(&mut self, peer: PeerId) -> Vec<Bytes> {
        let Some(swap) = self.live.remove(&peer) else { return Vec::new() };
        eprintln!("link swap: {peer} done ({} of {LANES} lanes marked, {} held messages)", swap.marks, swap.held.len());
        self.progress.push((peer, SwapStage::Done));
        if swap.marks < LANES {
            self.lossy.push(peer);
        }
        // Linger: our own SWAPPED marks may still be on their way.
        if let Some(old) = swap.old {
            old.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, true);
        }
        swap.held
    }

    /// Returns peers whose new link took over (settings need reapplying) and released messages.
    pub(crate) fn tick(&mut self, shared: &Shared) -> (Vec<(PeerId, i64)>, Vec<(PeerId, Vec<Bytes>)>) {
        let mut installed = Vec::new();
        let mut released = Vec::new();
        let peers: Vec<PeerId> = self.live.keys().copied().collect();
        for peer in peers {
            let Some(swap) = self.live.get_mut(&peer) else { continue };
            if let Some(new) = &swap.pending {
                let mut up = false;
                let mut failed = false;
                while let Some(ev) = new.try_receive_event() {
                    match ev.new_state {
                        NetworkingConnectionState::Connected => up = true,
                        NetworkingConnectionState::ClosedByPeer | NetworkingConnectionState::ProblemDetectedLocally => {
                            failed = true
                        }
                        _ => {}
                    }
                }
                if swap.up_at.is_none() && (up || swap.connected()) {
                    swap.up_at = Some(Instant::now());
                }
                if failed || (swap.up_at.is_none() && swap.since.elapsed() > crate::server::DIAL_TIMEOUT) {
                    eprintln!("link swap: new link to {peer} {}", if failed { "failed" } else { "timed out" });
                    // The far side may have sent on it already.
                    self.lossy.push(peer);
                    released.push((peer, self.cancel(peer)));
                    continue;
                }
                let new_id = swap.new_id;
                let Some(up_at) = swap.up_at else { continue };
                if swap.wait_first_word && up_at.elapsed() < FIRST_WORD_WAIT {
                    continue;
                }
                swap.wait_first_word = false;
                let force = up_at.elapsed() > MARKS_WAIT;
                if force && swap.marked != (1 << LANES) - 1 {
                    eprintln!("link swap: old link to {peer} took no last messages for {MARKS_WAIT:?}, moving anyway");
                }
                if self.install(shared, peer, force) {
                    installed.push((peer, new_id));
                }
                continue;
            }
            if let Some(old) = &swap.old {
                while old.try_receive_event().is_some() {}
            }
            // The other side's marks can all land before our new link is up.
            if swap.marks >= LANES || swap.since.elapsed() > MARKS_WAIT {
                released.push((peer, self.finish(peer)));
            }
        }
        let asked: Vec<PeerId> = self.asked.iter().filter(|(_, (_, last))| last.elapsed() > ASK_AGAIN).map(|(p, _)| *p).collect();
        for host in asked {
            if self.asked.get(&host).is_some_and(|(first, _)| first.elapsed() > ASK_FOR) {
                eprintln!("link swap: host {host} never answered");
                self.asked.remove(&host);
                self.progress.push((host, SwapStage::Failed));
            } else {
                self.ask(shared, host);
            }
        }
        let progress = &mut self.progress;
        self.expected.retain(|peer, (at, _)| {
            let waiting = at.elapsed() < EXPECT_FOR;
            if !waiting {
                eprintln!("link swap: {peer} never dialed");
                progress.push((*peer, SwapStage::Failed));
            }
            waiting
        });
        (installed, released)
    }
}

impl Swap {
    /// The host's new connection reports Connected via its listen socket, not here.
    fn connected(&self) -> bool {
        self.pending.as_ref().is_some_and(|c| {
            c.info().is_ok_and(|i| i.state().is_ok_and(|s| s == NetworkingConnectionState::Connected))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_payloads_never_look_like_core_frames() {
        for c in [SWAP_NEXT, DIAL_AGAIN, SWAPPED] {
            assert_ne!(c[0], porthole_core::protocol::VERSION);
        }
    }
}
