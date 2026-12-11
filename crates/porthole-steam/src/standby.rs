//! A second link to a host that went silent, dialed beside the first: the player moves to it only
//! once it has carried a ping there and back while the first stayed silent. The move goes on
//! where the first link stopped when both ends kept count (see resume.rs), else it is a reconnect.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use steamworks::networking_sockets::NetConnection;
use steamworks::networking_types::{AppNetConnectionEnd, NetConnectionEnd, NetworkingConnectionState, SendFlags};

use crate::swap::send_control;
use crate::transport::Shared;
use porthole_core::transport::PeerId;

const PING: &[u8] = &[0xFF, b'P', b'I'];
const PONG: &[u8] = &[0xFF, b'P', b'O'];

/// A host keeps a second link it has heard nothing on this long.
const HELD_FOR: Duration = Duration::from_secs(30);
const HELD_MAX: usize = 64;
const PING_AGAIN: Duration = Duration::from_secs(1);
/// How long the host has to answer an ask to go on with the second link.
const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// A host silent again this soon after a move to a second link was not cured by it.
const AGAIN_WITHIN: Duration = Duration::from_secs(60);

struct Dial {
    host: PeerId,
    conn: NetConnection,
    id: i64,
    since: Instant,
    up: bool,
    proved: bool,
    first_spoke: bool,
    pinged: Instant,
    /// The one resume snapshot, kept until the SDK accepts it into its reliable queue.
    pending_ask: Option<Vec<u8>>,
    asked: Option<Instant>,
    /// A terminal enqueue error is handled by step(), which owns closing the candidate.
    ask_failed: bool,
    /// The second link must finish or report failure: the first is unusable or has ended.
    forced: bool,
    /// Why the first link ended while this replacement was connecting or awaiting an answer.
    first_ended: Option<String>,
    /// The caller retained the original session within its fixed recovery deadline.
    retained_session: bool,
    /// A scheduled TURN rotation, rather than recovery after an observed failure.
    /// If this candidate fails while the old link is alive, only it is closed.
    proactive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskSend {
    Queued,
    Backpressure,
    Failed,
}

/// A rejected enqueue must neither consume the snapshot nor start the answer clock.
/// Returns true only for an error that cannot be retried on this candidate.
fn flush_pending_ask(
    pending: &mut Option<Vec<u8>>,
    asked: &mut Option<Instant>,
    now: Instant,
    send: impl FnOnce(&[u8]) -> AskSend,
) -> bool {
    let Some(bytes) = pending.as_deref() else { return false };
    match send(bytes) {
        AskSend::Queued => {
            *pending = None;
            *asked = Some(now);
            false
        }
        AskSend::Backpressure => false,
        AskSend::Failed => true,
    }
}

impl Dial {
    fn flush_ask(&mut self, now: Instant) {
        if self.ask_failed {
            return;
        }
        let conn = &self.conn;
        self.ask_failed = flush_pending_ask(&mut self.pending_ask, &mut self.asked, now, |bytes| {
            match conn.send_message_on_lane(bytes, SendFlags::RELIABLE_NO_NAGLE, 0) {
                Ok(_) => AskSend::Queued,
                Err(steamworks::SteamError::LimitExceeded | steamworks::SteamError::Ignored) => AskSend::Backpressure,
                Err(_) => AskSend::Failed,
            }
        });
    }
}

pub(crate) struct Taken {
    pub(crate) conn: NetConnection,
    pub(crate) id: i64,
}

pub(crate) enum Seen {
    /// Not ours to judge: the message goes on as usual.
    Pass,
    Consumed,
    /// The first real message on a held link: it replaces the peer's link, then the message goes on.
    Promote,
    /// The host's answer to an ask, on the second link.
    Answer,
}

pub(crate) enum Step {
    Wait,
    /// The second link is proved while the first stayed silent: the caller asks or moves.
    Proved(PeerId),
    /// The first link failed without retained session state; use the proved second link as
    /// a fresh application connection. The host may already have discarded the old session.
    Reconnect(PeerId),
    /// The ask got no answer; the second link is closed and neither can be trusted. With the
    /// host's own reason when it closed the first link meanwhile, as for a kick.
    Unanswered(PeerId, Option<String>),
    /// A background ICE dial failed before a resume request was even staged;
    /// the first connection and its reliable-message counters are untouched.
    RotationFailed(PeerId),
}

#[derive(Default)]
pub(crate) struct Standby {
    /// Hosts that answer pings. An older host takes any second link for a rejoin at once.
    answers: HashSet<PeerId>,
    probed: HashSet<i64>,
    dial: Option<Dial>,
    held: HashMap<PeerId, (NetConnection, i64, Instant)>,
    moved: Option<(PeerId, Instant)>,
    /// Test switch: what the host says on the first link is thrown away.
    pub(crate) deaf: bool,
}

fn close(conn: NetConnection) {
    conn.close(NetConnectionEnd::App(AppNetConnectionEnd::generic_normal()), None, false);
}

impl Standby {
    pub(crate) fn tracked(&self) -> usize {
        self.answers.len() + self.probed.len() + self.held.len() + usize::from(self.dial.is_some())
    }

    pub(crate) fn is_ping(data: &[u8]) -> bool {
        data == PING
    }

    pub(crate) fn wanted(&self, host: PeerId) -> bool {
        self.dial.is_none() && self.answers.contains(&host)
    }

    /// Whether `host` answers pings, so a second link to it is not taken for a rejoin.
    pub(crate) fn answered_by(&self, host: PeerId) -> bool {
        self.answers.contains(&host)
    }

    /// A dial to `host` already on its way goes through with it whatever the first link does.
    /// Mark a newly dialed forced standby as background rotation. Only an
    /// attempt with no original-link failure may be discarded harmlessly.
    pub(crate) fn mark_proactive(&mut self, host: PeerId) {
        if let Some(dial) = self.dial.as_mut().filter(|d| d.host == host) {
            dial.proactive = true;
        }
    }

    /// Only call before `resume_ask` has advanced the replay counters.
    /// Once the ASK is staged or sent, the peer might have committed the move,
    /// so failure must follow normal terminal-recovery handling.
    pub(crate) fn abort_proactive_if_first_alive(&mut self, host: PeerId) -> bool {
        if !self.dial.as_ref().is_some_and(|d| d.host == host && d.proactive && d.first_ended.is_none()) {
            return false;
        }
        if let Some(dial) = self.dial.take() {
            close(dial.conn);
        }
        true
    }

    pub(crate) fn force(&mut self, host: PeerId) -> bool {
        match self.dial.as_mut().filter(|d| d.host == host) {
            Some(dial) => {
                dial.forced = true;
                true
            }
            None => false,
        }
    }

    /// The host can send over a direct route this end does not see as direct: when a move to a
    /// second link did not cure the silence, the next ones go through relays. A second link that
    /// was never moved to says nothing about the route: the host was simply away.
    pub(crate) fn again(&self, host: PeerId) -> bool {
        self.moved.is_some_and(|(to, at)| to == host && at.elapsed() < AGAIN_WITHIN)
    }

    pub(crate) fn start(&mut self, host: PeerId, conn: NetConnection, id: i64, forced: bool) {
        if forced {
            eprintln!("standby link: dialing a second link to host {host} through a relay, to move to");
        } else {
            eprintln!("standby link: host {host} went silent, dialing a second link beside the first");
        }
        self.dial = Some(Dial {
            host,
            conn,
            id,
            since: Instant::now(),
            up: false,
            proved: false,
            first_spoke: false,
            pinged: Instant::now(),
            pending_ask: None,
            asked: None,
            ask_failed: false,
            forced,
            first_ended: None,
            retained_session: false,
            proactive: false,
        });
    }

    /// Host side: a second link from a player already connected waits here for its first message.
    pub(crate) fn hold(&mut self, peer: PeerId, conn: NetConnection, id: i64) {
        if self.held.len() >= HELD_MAX && !self.held.contains_key(&peer) {
            close(conn);
            return;
        }
        if let Some((old, ..)) = self.held.insert(peer, (conn, id, Instant::now())) {
            close(old);
        }
    }

    pub(crate) fn holds(&self, peer: PeerId, id: i64) -> bool {
        self.held.get(&peer).is_some_and(|(_, held, _)| *held == id)
    }

    pub(crate) fn say(&self, peer: PeerId, what: &[u8]) -> bool {
        self.held.get(&peer).is_some_and(|(conn, ..)| {
            conn.send_message_on_lane(what, SendFlags::RELIABLE_NO_NAGLE, 0).is_ok()
        })
    }

    pub(crate) fn take_held(&mut self, peer: PeerId) -> Option<(NetConnection, i64)> {
        self.held.remove(&peer).map(|(conn, id, _)| (conn, id))
    }

    /// A held link's own end.
    pub(crate) fn ended(&mut self, peer: PeerId, id: i64) -> bool {
        if self.held.get(&peer).is_some_and(|(_, held, _)| *held == id) {
            self.held.remove(&peer);
            return true;
        }
        false
    }

    /// The peer is gone for good (dropped, kicked, the session over): nothing of it stays.
    pub(crate) fn forget(&mut self, peer: PeerId) {
        if self.answers.remove(&peer) {
            self.probed.clear();
        }
        if let Some((conn, ..)) = self.held.remove(&peer) {
            close(conn);
        }
        if self.dial.as_ref().is_some_and(|d| d.host == peer)
            && let Some(dial) = self.dial.take()
        {
            close(dial.conn);
        }
    }

    pub(crate) fn clear(&mut self) {
        for (_, (conn, ..)) in self.held.drain() {
            close(conn);
        }
        if let Some(dial) = self.dial.take() {
            close(dial.conn);
        }
        *self = Standby::default();
    }

    /// `host` is the host this end dialed, None on a host.
    pub(crate) fn receive(&mut self, shared: &Shared, host: Option<PeerId>, peer: PeerId, conn_id: i64, data: &[u8]) -> Seen {
        if let Some((conn, id, at)) = self.held.get_mut(&peer)
            && *id == conn_id
        {
            if data.first() != Some(&0xFF) {
                return Seen::Promote;
            }
            if data == PING {
                *at = Instant::now();
                let _ = conn.send_message_on_lane(PONG, SendFlags::RELIABLE_NO_NAGLE, 0);
            }
            return Seen::Consumed;
        }
        if let Some(dial) = self.dial.as_mut()
            && dial.id == conn_id
        {
            dial.proved |= data == PONG;
            return match dial.asked {
                Some(_) if crate::resume::answer(data).is_some() => Seen::Answer,
                // The host may send on lanes that outrun its answer.
                Some(_) if data.first() != Some(&0xFF) => Seen::Pass,
                _ => Seen::Consumed,
            };
        }
        if self.deaf && host == Some(peer) {
            return Seen::Consumed;
        }
        if let Some(dial) = self.dial.as_mut()
            && dial.host == peer
        {
            dial.first_spoke = true;
        }
        if data == PING {
            // One from a link not stamped yet may be a second link's: an answer on the first
            // would prove nothing, and the ping comes again.
            if conn_id != -1 {
                send_control(shared, peer, PONG);
            }
            return Seen::Consumed;
        }
        if data == PONG {
            if host == Some(peer) {
                self.answers.insert(peer);
            }
            return Seen::Consumed;
        }
        // One ping per link, after the host's first word: its answer is what tells a host that
        // holds a second link from one that would take it for a rejoin.
        if host == Some(peer) && self.probed.insert(conn_id) {
            send_control(shared, peer, PING);
        }
        Seen::Pass
    }

    /// Keep a pending replacement when the first link fails before ICE completes, within
    /// the replacement's original dial deadline. A staged resume request already owns its
    /// count snapshot; after enqueueing it, the answer decides. Neither case resets a deadline.
    pub(crate) fn first_ended(&mut self, host: PeerId, reason: &str, retained_session: bool) -> bool {
        let Some(dial) = self.dial.as_mut().filter(|d| d.host == host) else {
            return false;
        };

        if dial.asked.is_none() && dial.pending_ask.is_none() {
            // Only a network failure extends protection to a still-connecting replacement.
            // Refusals and intentional closes retain their existing immediate cleanup.
            if reason != "connection problem"
                || dial.since.elapsed() >= crate::server::DIAL_TIMEOUT
            {
                return false;
            }

            // There is no live first link to fall back to. Do not let queued late messages
            // from it cancel recovery; step() reports Unanswered if the replacement fails.
            dial.forced = true;
            if dial.first_ended.is_none() {
                eprintln!("standby link: first link to {host} failed; keeping its pending second link");
            }
        }

        // Before enqueueing, the host cannot have accepted this request. An intentional
        // end must therefore terminate the staged handshake, preserving its reason,
        // rather than keep retrying it against a peer that has refused or closed us.
        if dial.pending_ask.is_some() && reason != "connection problem" {
            dial.ask_failed = true;
        }
        dial.retained_session = retained_session;
        dial.first_ended = Some(reason.to_owned());
        true
    }

    /// Player: stages one resume snapshot and queues it when the candidate has room.
    /// The snapshot is never regenerated; the caller has already advanced its resume state.
    pub(crate) fn ask(&mut self, ask: &[u8]) {
        if let Some(dial) = self.dial.as_mut() {
            if dial.asked.is_some() || dial.ask_failed {
                return;
            }
            if dial.pending_ask.is_none() {
                dial.pending_ask = Some(ask.to_vec());
            }
            if dial.since.elapsed() >= crate::server::DIAL_TIMEOUT {
                dial.ask_failed = true;
                return;
            }
            dial.flush_ask(Instant::now());
        }
    }

    /// The second link, for the caller to install.
    pub(crate) fn take(&mut self) -> Option<Taken> {
        let dial = self.dial.take()?;
        self.moved = Some((dial.host, Instant::now()));
        eprintln!("standby link: moving to the second link to {} after {:.1} s", dial.host, dial.since.elapsed().as_secs_f32());
        Some(Taken { conn: dial.conn, id: dial.id })
    }

    pub(crate) fn tick(&mut self) -> Step {
        self.step().unwrap_or(Step::Wait)
    }

    fn step(&mut self) -> Option<Step> {
        self.held.retain(|peer, (_, _, at)| {
            let keep = at.elapsed() < HELD_FOR;
            if !keep {
                eprintln!("standby link: {peer} never used its second link");
            }
            keep
        });
        let dial = self.dial.as_mut()?;
        let mut failed = dial.ask_failed;
        while let Some(ev) = dial.conn.try_receive_event() {
            match ev.new_state {
                NetworkingConnectionState::Connected if !dial.up => {
                    dial.up = true;
                    dial.pinged = Instant::now();
                    let _ = dial.conn.send_message_on_lane(PING, SendFlags::RELIABLE_NO_NAGLE, 0);
                }
                NetworkingConnectionState::ClosedByPeer | NetworkingConnectionState::ProblemDetectedLocally => failed = true,
                _ => {}
            }
        }
        let host = dial.host;
        if let Some(asked) = dial.asked {
            if !failed && asked.elapsed() < ANSWER_WAIT {
                return None;
            }
            let dial = self.dial.take()?;
            close(dial.conn);
            // A link that failed is dialed again; a host that closed it said why.
            let said = dial.first_ended.filter(|r| r != porthole_core::transport::REDIAL && !r.contains("problem"));
            match &said {
                Some(why) => eprintln!("standby link: host {host} closed the link ({why})"),
                None => eprintln!("standby link: host {host} did not answer on the second link, dialing it again"),
            }
            return Some(Step::Unanswered(host, said));
        }
        if dial.pending_ask.is_some() {
            // Even before enqueueing, the resume counters have been snapshotted. Late
            // traffic on the first link must not abandon this attempt or regenerate ASK.
            if !failed && dial.since.elapsed() < crate::server::DIAL_TIMEOUT {
                dial.flush_ask(Instant::now());
                if !dial.ask_failed {
                    return None;
                }
            }
            let dial = self.dial.take()?;
            close(dial.conn);
            let said = dial.first_ended.filter(|r| r != porthole_core::transport::REDIAL && !r.contains("problem"));
            eprintln!("standby link: could not queue the resume request to host {host} within this attempt, dialing it again");
            return Some(Step::Unanswered(host, said));
        }
        if dial.forced && (failed || dial.since.elapsed() > crate::server::DIAL_TIMEOUT) {
            eprintln!("standby link: the second link to {host} did not come up, dialing it again");
            let dial = self.dial.take()?;
            close(dial.conn);
            return Some(if dial.proactive && dial.first_ended.is_none() {
                Step::RotationFailed(host)
            } else {
                Step::Unanswered(host, None)
            });
        }
        let why = if dial.first_spoke && !dial.forced {
            Some("the first link answered again")
        } else if failed {
            Some("the second link failed")
        } else if dial.since.elapsed() > crate::server::DIAL_TIMEOUT {
            Some("the second link did not come up")
        } else {
            None
        };
        if let Some(why) = why {
            eprintln!("standby link: staying on the first link to {host}: {why}");
            if let Some(dial) = self.dial.take() {
                close(dial.conn);
            }
            return None;
        }
        if !dial.proved {
            if dial.up && dial.pinged.elapsed() > PING_AGAIN {
                dial.pinged = Instant::now();
                let _ = dial.conn.send_message_on_lane(PING, SendFlags::RELIABLE_NO_NAGLE, 0);
            }
            return None;
        }
        if dial.first_ended.as_deref() == Some("connection problem") && !dial.retained_session {
            // No resume request is staged or sent: both branches above always return.
            // Without retained state, the host may already treat this as a fresh link.
            eprintln!("standby link: first link to {host} failed; using its proved second link for a fresh handshake");
            return Some(Step::Reconnect(host));
        }
        Some(Step::Proved(host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pings_never_look_like_core_frames() {
        assert_eq!(PING[0], 0xFF);
        assert_eq!(PONG[0], 0xFF);
        assert_ne!(PING, PONG);
    }

    #[test]
    fn a_backpressured_ask_retries_the_same_snapshot_before_starting_the_answer_clock() {
        let snapshot = vec![0xFF, b'R', b'S', 3, 5, 8, 13];
        let mut pending = Some(snapshot.clone());
        let mut asked = None;
        let started = Instant::now();
        for offset in [0, 1, 2] {
            assert!(!flush_pending_ask(&mut pending, &mut asked, started + Duration::from_secs(offset), |bytes| {
                assert_eq!(bytes, snapshot.as_slice());
                AskSend::Backpressure
            }));
            assert_eq!(pending.as_deref(), Some(snapshot.as_slice()));
            assert!(asked.is_none());
        }
        let queued_at = started + Duration::from_secs(3);
        assert!(!flush_pending_ask(&mut pending, &mut asked, queued_at, |bytes| {
            assert_eq!(bytes, snapshot.as_slice());
            AskSend::Queued
        }));
        assert!(pending.is_none());
        assert_eq!(asked, Some(queued_at));
    }

    #[test]
    fn a_queued_ask_is_not_sent_again_or_given_a_new_answer_deadline() {
        let mut pending = Some(vec![0xFF, b'R', b'S']);
        let mut asked = None;
        let queued_at = Instant::now();
        assert!(!flush_pending_ask(&mut pending, &mut asked, queued_at, |_| AskSend::Queued));
        assert!(!flush_pending_ask(&mut pending, &mut asked, queued_at + ANSWER_WAIT, |_| {
            panic!("a queued request must not be sent a second time");
        }));
        assert_eq!(asked, Some(queued_at));
    }

    #[test]
    fn a_fatal_ask_enqueue_does_not_claim_the_host_was_asked() {
        let snapshot = vec![0xFF, b'R', b'S', 21];
        let mut pending = Some(snapshot.clone());
        let mut asked = None;
        assert!(flush_pending_ask(&mut pending, &mut asked, Instant::now(), |_| AskSend::Failed));
        assert_eq!(pending, Some(snapshot));
        assert!(asked.is_none());
    }
}
