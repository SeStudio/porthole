//! Limits password guesses against a host. A guess costs a guesser one connection and nothing
//! else, so the host counts the wrong ones: per Steam account, for all players without an account
//! together (their ids are free to make), and for everyone together. The count for everyone only
//! ever holds up players with a wrong password of their own on record: a player who has made no
//! mistake is never made to wait for somebody else's. Every wait starts short and doubles.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::transport::PeerId;

/// One limit: the wrong password that starts the first wait, how long that is, and where the
/// doubling stops. `after` 0 turns the limit off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub after: u32,
    pub first: Duration,
    pub longest: Duration,
}

impl Step {
    /// The wait once `over` further misses have followed the one that started it.
    fn wait(&self, over: u32) -> Duration {
        self.first.saturating_mul(1 << over.min(16)).min(self.longest)
    }
}

/// A host's limits on wrong passwords. A Steam account is somebody; a player without one is
/// nobody in particular, so those are counted together and may be held to stricter numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub steam: Step,
    pub accountless: Step,
    /// Wrong passwords from all players together, within `everyone_within`.
    pub everyone: Step,
    pub everyone_within: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        let secs = Duration::from_secs;
        Limits {
            steam: Step { after: 3, first: secs(15), longest: secs(5 * 60) },
            accountless: Step { after: 3, first: secs(30), longest: secs(10 * 60) },
            everyone: Step { after: 20, first: secs(30), longest: secs(5 * 60) },
            everyone_within: secs(10 * 60),
        }
    }
}

const FORGET_AFTER: Duration = Duration::from_secs(60 * 60);
const PLAYERS_MAX: usize = 4096;
/// Answers still compared against a share code's token while a player waits: enough for whoever
/// gives up on the password and pastes the code, far too few to walk through a short token.
const CODE_LOOKS: u32 = 3;

struct Count {
    wrong: u32,
    last: Instant,
    until: Option<Instant>,
    /// Answers compared against the token since the wait began.
    code_looks: u32,
}

#[derive(Default)]
pub(crate) struct Tries {
    limits: Limits,
    players: HashMap<PeerId, Count>,
    /// Every wrong password of the window, oldest first.
    recent: VecDeque<Instant>,
    closed_until: Option<Instant>,
    /// Pauses for everyone in a row, and when the last began: each is twice the one before.
    closures: (u32, Option<Instant>),
}

/// Whether `peer` is a game-server login (account type 3 or 4 in bits 52-55): no Steam account
/// stands behind it, and a new one is made in a second.
fn accountless(peer: PeerId) -> bool {
    matches!((peer >> 52) & 0xF, 3 | 4)
}

/// One count for every player without an account.
fn counted_as(peer: PeerId) -> PeerId {
    if accountless(peer) { 0 } else { peer }
}

fn left(until: Option<Instant>, now: Instant) -> Option<Duration> {
    until.and_then(|t| t.checked_duration_since(now)).filter(|d| !d.is_zero())
}

impl Tries {
    pub(crate) fn new(limits: Limits) -> Tries {
        Tries { limits, ..Default::default() }
    }

    pub(crate) fn tracked(&self) -> usize {
        self.players.len() + self.recent.len()
    }

    /// How long `peer` must still wait before a password of its is looked at.
    pub(crate) fn wait(&self, peer: PeerId, now: Instant) -> Option<Duration> {
        let record = self.players.get(&counted_as(peer));
        let own = record.and_then(|c| left(c.until, now));
        own.max(record.and_then(|_| left(self.closed_until, now)))
    }

    /// Counts a wrong password; the wait it starts, if any.
    pub(crate) fn wrong(&mut self, peer: PeerId, now: Instant) -> Option<Duration> {
        self.players.retain(|_, c| now.duration_since(c.last) < FORGET_AFTER);
        if self.players.len() >= PLAYERS_MAX
            && let Some(oldest) = self.players.iter().min_by_key(|(_, c)| c.last).map(|(p, _)| *p)
        {
            self.players.remove(&oldest);
        }
        let step = if accountless(peer) { self.limits.accountless } else { self.limits.steam };
        let count = self.players.entry(counted_as(peer)).or_insert(Count { wrong: 0, last: now, until: None, code_looks: 0 });
        count.wrong += 1;
        count.last = now;
        let mut wait = None;
        if step.after > 0 && count.wrong >= step.after {
            let own = step.wait(count.wrong - step.after);
            count.until = Some(now + own);
            count.code_looks = 0;
            wait = Some(own);
        }
        let all = self.limits.everyone;
        while self.recent.front().is_some_and(|t| now.duration_since(*t) >= self.limits.everyone_within) {
            self.recent.pop_front();
        }
        self.recent.push_back(now);
        if all.after > 0 && self.recent.len() >= all.after as usize {
            self.recent.clear();
            // A pause long after the last one starts short again.
            let (mut row, last) = self.closures;
            if last.is_none_or(|at| now.duration_since(at) >= self.limits.everyone_within * 2) {
                row = 0;
            }
            let pause = all.wait(row);
            self.closures = (row + 1, Some(now));
            self.closed_until = Some(now + pause);
            wait = wait.max(Some(pause));
        }
        wait
    }

    /// Whether an answer from `peer` is still compared against a share code's token. Always, for a
    /// player who is not waiting; a few times per wait for one who is.
    pub(crate) fn looks_at_code(&mut self, peer: PeerId, now: Instant) -> bool {
        if self.wait(peer, now).is_none() {
            return true;
        }
        let Some(count) = self.players.get_mut(&counted_as(peer)) else { return true };
        count.code_looks += 1;
        count.code_looks <= CODE_LOOKS
    }

    pub(crate) fn everyone_waits(&self, now: Instant) -> bool {
        left(self.closed_until, now).is_some()
    }

    pub(crate) fn right(&mut self, peer: PeerId) {
        self.players.remove(&counted_as(peer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANON_A: PeerId = 4 << 52 | 1;
    const ANON_B: PeerId = 4 << 52 | 2;

    fn limits() -> Limits {
        Limits::default()
    }

    #[test]
    fn typos_cost_nothing_then_each_miss_doubles_the_wait() {
        let (mut tries, l) = (Tries::new(limits()), limits().steam);
        let t = Instant::now();
        assert_eq!(tries.wrong(7, t), None);
        assert_eq!(tries.wrong(7, t), None);
        assert_eq!(tries.wait(7, t), None);
        assert_eq!(tries.wrong(7, t), Some(l.first));
        assert!(tries.wait(7, t + l.first - Duration::from_secs(1)).is_some());
        assert_eq!(tries.wait(7, t + l.first), None);
        assert_eq!(tries.wrong(7, t + l.first), Some(l.first * 2));
        let mut at = t + l.first;
        for _ in 0..10 {
            at += l.longest;
            tries.wrong(7, at);
        }
        assert_eq!(tries.wait(7, at), Some(l.longest));
        assert_eq!(tries.wait(8, at), None, "another player is not held up by it");
    }

    #[test]
    fn a_waiting_player_gets_only_a_few_looks_at_the_share_code() {
        let (mut tries, l) = (Tries::new(limits()), limits().steam);
        let t = Instant::now();
        assert!(tries.looks_at_code(7, t), "no limit for a player who is not waiting");
        for _ in 0..l.after {
            tries.wrong(7, t);
        }
        for _ in 0..CODE_LOOKS {
            assert!(tries.looks_at_code(7, t));
        }
        assert!(!tries.looks_at_code(7, t), "a short token cannot be walked through from behind a wait");
        assert!(tries.looks_at_code(8, t), "another player is not held up by it");
        assert!(tries.looks_at_code(7, t + l.first), "nor this one once the wait is over");
    }

    #[test]
    fn the_right_password_clears_a_player() {
        let mut tries = Tries::new(limits());
        let t = Instant::now();
        tries.wrong(7, t);
        tries.wrong(7, t);
        tries.right(7);
        assert_eq!(tries.wrong(7, t), None);
    }

    #[test]
    fn players_without_an_account_share_one_count_and_their_own_numbers() {
        let mut tries = Tries::new(limits());
        let t = Instant::now();
        tries.wrong(ANON_A, t);
        tries.wrong(ANON_B, t);
        assert_eq!(tries.wrong(4 << 52 | 3, t), Some(limits().accountless.first));
        assert!(tries.wait(4 << 52 | 99, t).is_some());
        assert_eq!(tries.wait(7, t), None);
    }

    #[test]
    fn many_wrong_passwords_pause_those_who_made_one_and_each_pause_in_a_row_is_longer() {
        let (mut tries, l) = (Tries::new(limits()), limits());
        let t = Instant::now();
        for player in 1..l.everyone.after as u64 {
            assert_eq!(tries.wrong(100 + player, t), None);
        }
        assert!(!tries.everyone_waits(t));
        assert_eq!(tries.wrong(999, t), Some(l.everyone.first), "the first pause is the short one");
        let later = Duration::from_secs(10);
        assert_eq!(tries.wait(101, t + later), Some(l.everyone.first - later));
        assert_eq!(tries.wait(101, t + l.everyone.first), None);
        assert_eq!(tries.wait(5, t + later), None, "a player with no wrong password of their own never waits for the others");
        let again = t + l.everyone.first;
        for player in 0..l.everyone.after as u64 {
            tries.wrong(200 + player, again);
        }
        assert_eq!(tries.wait(101, again), Some(l.everyone.first * 2), "straight after the first, the next is twice as long");
    }

    #[test]
    fn a_limit_set_to_zero_is_off() {
        let off = Step { after: 0, ..limits().steam };
        let mut tries = Tries::new(Limits { steam: off, everyone: off, ..limits() });
        let t = Instant::now();
        for _ in 0..100 {
            assert_eq!(tries.wrong(7, t), None);
        }
        assert_eq!(tries.wait(7, t), None);
    }

    #[test]
    fn old_misses_are_forgotten() {
        let (mut tries, l) = (Tries::new(limits()), limits());
        let t = Instant::now();
        tries.wrong(7, t);
        tries.wrong(7, t);
        assert_eq!(tries.wrong(7, t + FORGET_AFTER), None);
        // Spread out, they never pause everyone either.
        let mut tries = Tries::new(limits());
        for n in 0..100u64 {
            tries.wrong(1000 + n, t + l.everyone_within * n as u32);
        }
        assert!(!tries.everyone_waits(t + l.everyone_within * 100));
        assert!(tries.tracked() < 20);
    }
}
