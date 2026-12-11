//! GNS has no working congestion control (a fixed paced rate that never ramps or backs off), so
//! we drive it: probe up while clean, cut on loss. Applied via SetGlobalConfigValueInt32 each tick.

use steamworks_sys as sys;

// AIMD: gentle additive increase so overshoot past path capacity is small, multiplicative cut on
// loss. The quality signal lags (a moving average), so after a cut we hold a cooldown before
// reacting again; otherwise one loss event cuts repeatedly all the way to the floor.
const STEP_UP: i32 = 128 * 1024;
const DOWN: f32 = 0.8;
const GOOD_QUALITY: f32 = 0.95;
const BAD_QUALITY: f32 = 0.90;
// Only raise the target when we are achieving most of the current one: if out_rate fell well below
// it the path can't deliver more, so raising further just overshoots into loss.
const SATURATED: f32 = 0.8;
// need at least this much flowing before quality is a meaningful signal
const ACTIVE_BYTES_PER_SEC: f32 = 32.0 * 1024.0;
// ticks to hold after a cut (control runs every ~1.5s, so this is ~3s)
const COOLDOWN_TICKS: u32 = 2;
// Ping this far above the path's base is queue we built: cut before the queue overflows into
// loss. Relay pings jitter tens of ms, so the signal is a median and the slack generous.
const DELAY_CUT_MS: f32 = 60.0;
const DELAY_DOWN: f32 = 0.85;
// A sender using at least this much of its budget shares the blame for a queue; below it the
// queue is someone else's and cutting would only starve us.
const DELAY_PUSHING: f32 = 0.5;

#[derive(Debug, Clone, Copy)]
pub struct RateController {
    rate: i32,
    floor: i32,
    ceiling: i32,
    cooldown: u32,
    // Slow start: double the rate each clean tick to find path capacity in a few seconds (the old
    // additive ramp took ~40s from the floor, so a game join burst sat behind it as a ping spike).
    // Ends at the first loss (capacity found) or the ceiling, then AIMD takes over.
    slow_start: bool,
    /// Where the last cut left the rate: the queue began not far above it, and the ping shows a
    /// queue seconds late, so a full step from here is past the line before the cut that answers it.
    knee: Option<i32>,
}

impl RateController {
    /// Above the floor so a join burst isn't paced through several slow-start ticks (a ping spike the
    /// moment a player joins); an overshoot on a slow uplink self-corrects on the first quality cut.
    /// A relayed link starts here too: the relay's budget is usually just above it, and the first
    /// loss now shows within a few seconds.
    pub const START_RATE: i32 = 1024 * 1024;

    pub fn new(floor: i32, ceiling: i32) -> Self {
        Self::with_seed(floor, ceiling, 0)
    }

    /// From a rate the app paced fine last time, so a join burst flushes at once.
    pub fn with_seed(floor: i32, ceiling: i32, seed: i32) -> Self {
        let floor = floor.max(1024);
        let ceiling = ceiling.max(floor);
        let seeded = seed > 0;
        let start = if seeded { seed } else { Self::START_RATE };
        let rate = start.clamp(floor, ceiling);
        Self { rate, floor, ceiling, cooldown: 0, slow_start: !seeded, knee: None }
    }

    pub fn rate(&self) -> i32 {
        self.rate
    }

    /// `quality` is connection_quality_local (0..1, negative = unknown); `out_rate` is send bytes/sec;
    /// `excess_ms` is how far the ping sits above the path's base.
    pub fn update(&mut self, quality: f32, out_rate: f32, excess_ms: f32) -> i32 {
        if out_rate < ACTIVE_BYTES_PER_SEC {
            return self.rate; // no demand or no signal, hold
        }
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return self.rate; // let the lagging quality settle after a cut
        }
        let pushing = out_rate >= DELAY_PUSHING * self.rate as f32;
        if (0.0..BAD_QUALITY).contains(&quality) {
            self.rate = ((self.rate as f32 * DOWN) as i32).max(self.floor);
            self.cooldown = COOLDOWN_TICKS;
            self.slow_start = false; // capacity found; hold near it with AIMD
            self.knee = Some(self.rate);
        } else if pushing && excess_ms > DELAY_CUT_MS {
            // Bounded to the loss cut's size: one tick's delay reading is not worth more.
            self.rate = ((out_rate * DELAY_DOWN) as i32).clamp(((self.rate as f32 * DOWN) as i32).max(self.floor), self.rate);
            self.cooldown = COOLDOWN_TICKS;
            self.slow_start = false;
            self.knee = Some(self.rate);
        } else if quality >= GOOD_QUALITY && out_rate >= SATURATED * self.rate as f32 {
            if self.slow_start {
                self.rate = self.rate.saturating_mul(2).min(self.ceiling);
                if self.rate >= self.ceiling {
                    self.slow_start = false;
                }
            } else {
                // Additive near the top (small overshoot), proportional when high so a fast link still ramps.
                // Past half again the knee, the line has room it did not have then.
                let near_knee = self.knee.is_some_and(|knee| self.rate < knee + knee / 2);
                let step = if near_knee { (self.rate / 16).max(1024) } else { STEP_UP.max(self.rate / 16) };
                self.rate = (self.rate + step).min(self.ceiling);
            }
        }
        self.rate
    }
}

impl RateController {
    pub fn floor(&self) -> i32 {
        self.floor
    }
    pub fn ceiling(&self) -> i32 {
        self.ceiling
    }
    pub fn set_ceiling(&mut self, ceiling: i32) {
        self.ceiling = ceiling.max(self.floor);
        if self.rate > self.ceiling {
            self.rate = self.ceiling;
        }
    }
    /// On a relayed link the overshoot before the policer budget is found is then one small step, not a doubling.
    pub fn end_slow_start(&mut self) {
        self.slow_start = false;
    }

    /// Ignores the quality gate: actively probes for a policer budget.
    pub fn probe_up(&mut self, step: i32) {
        self.slow_start = false;
        self.rate = (self.rate + step.max(1)).min(self.ceiling);
    }

    /// So the rate lands at the budget without a sawtooth of fractional cuts.
    pub fn pin_to_ceiling(&mut self) {
        self.rate = self.ceiling;
        self.cooldown = COOLDOWN_TICKS;
        self.slow_start = false;
    }
}

// Steam's relays POLICE the rate (drop over a per-session budget rather than queue), so plain AIMD
// probing causes steady loss. Learn the budget from delivered = out_rate * remote-received-fraction
// (a policer holds delivered at the budget however far we overshoot) and hold just under it. A
// direct link has no budget and falls to plain AIMD. Everything here only LOWERS the rate.
const BUDGET_SAFETY: f32 = 0.88;
// remote-received fraction at/above this reads as "no loss" (clean at the cap); below OUTAGE it is
// an outage/blip, excluded from learning so a --blip recovery is never read as a real over-budget.
const LOSS_ONSET: f32 = 0.98;
const OUTAGE_QUALITY: f32 = 0.05;
// Commit a budget only when the send clearly exceeds what was delivered: a policer signature, not
// the small delivered<out gap of ordinary uncongested wire loss (which must never crush the rate).
const OVER_FACTOR: f32 = 1.15;
const BUDGET_ALPHA: f32 = 0.35;
// Freeze after a cut for longer than the AIMD cooldown, since the remote signal sticks worse.
const SETTLE_TICKS: u32 = 3;
// Over-budget reads that go on this long past the settle window are the path itself, not the
// sticky signal: the latch below must not hold the rate above what the peer receives.
const STUCK_TICKS: u32 = 2;
// Below this the peer gets less than half of what we send: no sticky average reads like that
// after a cut that worked, so the settle window runs at double speed and one read is enough.
const SEVERE_QUALITY: f32 = 0.5;
// Creep the budget back up occasionally in case the path widened. A reprobe is an experiment:
// loss inside its window rolls it back and doubles the wait before the next, up to this cap.
const REPROBE_TICKS: u32 = 40;
const REPROBE_STEP: f32 = 0.10;
const REPROBE_BACKOFF_MAX: u32 = 8;
// Far under what this route has carried clean, or what a link is expected to carry when it may never
// have read clean, a budget remembers a bad spell (a relay policing a flood for a minute, a lossy
// blip), not the path's limit: 10 % steps would take most of an hour. A step that meets loss waits
// as long as a reprobe in the end, so a path that really is this slow is seldom pushed.
const RECOVER_BELOW: f32 = 0.5;
const RECOVER_TICKS: u32 = 2;
const RECOVER_EXPECTED: f32 = RateController::START_RATE as f32;
// A first cut goes no deeper than this share of the rate; only repeated evidence cuts further.
const FIRST_CUT_FLOOR: f32 = 0.7;
// A delay cut that did not shrink the queue by this much was not our queue.
const QUEUE_OURS: f32 = 0.66;
// Until the route/budget is known, hold a relayed link to a modest ceiling rather than the hard one.
const RELAYED_PRIOR_CEILING: i32 = 2 * 1024 * 1024;
// The budget search climbs only while data waits behind our pace AND the send fills most of the
// rate: a rate ahead of what goes out is headroom a TCP stream over a long path grows into all at
// once, and the library resends the policer's losses from that burst ahead of every datagram.
// A send this far above the best ever delivered, twice at a steady demand, is a policer; a link's
// own loss under 7 % keeps delivered within it. OVER_FACTOR guards the cuts, which act on one read.
const PLATEAU_FACTOR: f32 = 1.08;
// While no budget is known, one read with the send this far over what arrived is enough (a seed
// from a faster relay, say): the receiver's count is exact, and every tick spent waiting at the
// first overshoot is a tick of datagrams lost.
const FIRST_OVER_FACTOR: f32 = 1.12;
// A reprobe stands unless the peer receives this much less of our send than before it: a link's
// own steady loss must not freeze the budget below what the link carries.
const PROBE_WORSE: f32 = 0.03;
// The search holds when the peer receives this much less of our send than at the step before: loss
// that grows with the rate is the policer starting to bite, and one more step past it is a burst
// whose resends starve every datagram for seconds. A link's own steady loss does not grow.
const CLIMB_WORSE: f32 = 0.02;
// Grown loss that lasts this many reads at a send that fills the rate is the policer, though under
// the cut factors: what arrived is the budget. A cut that does not shrink it names the link's own.
const CLIMB_HOLD_READS: u32 = 2;
// A step waits until the peer's count covers a send this close to the rate the last step set: on a
// long path its window lags by seconds, and a clean read of the old rate is no word on the new one.
const CLIMB_SEEN: f32 = 0.9;
// The search never paces more than this far above the most the peer has received (less the link's
// own loss): a stream fills any headroom within a round trip, so the step is all it overshoots by.
const PROBE_AHEAD: f32 = 1.06;
// With a budget known, loss this far above the path's own that lasts at a steady demand is an
// overshoot too, though under OVER_FACTOR: the library resends it ahead of every lane, and game
// datagrams starve behind the resends. A cut that does not shrink it names the path's own loss.
const SHORTFALL: f32 = 0.05;
const LOSS_OURS: f32 = 0.02;
// A report from a moment our send has since left behind by more than this (a transfer that began
// or ended) compares two different states of the path; it says nothing and is skipped.
const STEADY_SLACK: f32 = 0.3;

#[derive(Debug, Clone, Copy)]
pub struct PeerRate {
    ctl: RateController,
    hard_ceiling: i32,
    relayed: Option<bool>,
    budget: Option<f32>,
    settle: u32,
    clean: u32,
    /// Requires a clean remote read between commits, so the laggy signal can't ratchet the rate down.
    armed: bool,
    /// Over-budget reads in a row since the last settle window ended.
    stuck: u32,
    /// A policer caps delivered at its budget however high we raise; the plateau is the budget.
    best_delivered: f32,
    /// Plateau reads in a row: the two ends update their rate figures out of step, so one read
    /// around a change in demand can show the old delivered against the new send.
    plateau: u32,
    /// The budget before the running reprobe, with the ticks left to judge it, and the current wait.
    probe_from: Option<f32>,
    probe_window: u32,
    reprobe_every: u32,
    /// Excess ping at the last delay cut, judged once the settle window ends; a queue that did not
    /// drain is not ours, and `delay_zero_ms` is where our own queue then starts.
    delay_pending: Option<f32>,
    delay_zero_ms: f32,
    /// The received fraction at the last shortfall cut, judged once its settle window ends; loss
    /// that stayed is the path's own, and `own_loss` is where an overshoot then starts.
    shortfall_pending: Option<f32>,
    own_loss: f32,
    /// The route is gone (another relay): what was learned is about the old one.
    route_changed: bool,
    /// The send at the last judged report, so a plateau is only read at a steady demand.
    last_sent: f32,
    /// What the peer received as the running reprobe began.
    probe_q: f32,
    /// The last commit stopped at the first-cut floor; the next over read takes the whole cut.
    bounded_cut: bool,
    /// Data waits behind our pace on some connection; see `set_backlogged`.
    backlogged: bool,
    /// What the peer received at the rate the last search step left; 0 before the first step.
    climb_q: f32,
    climb_held: u32,
    /// The most this route has delivered on a clean read.
    clean_best: f32,
    /// Clean reads between recovery steps, longer after each that met loss.
    recover_wait: u32,
}

impl PeerRate {
    pub fn new(floor: i32, ceiling: i32) -> Self {
        Self::with_seed(floor, ceiling, 0)
    }

    pub fn with_seed(floor: i32, ceiling: i32, seed: i32) -> Self {
        Self {
            ctl: RateController::with_seed(floor, ceiling, seed),
            hard_ceiling: ceiling.max(floor.max(1024)),
            relayed: None,
            budget: None,
            settle: 0,
            clean: 0,
            armed: true,
            stuck: 0,
            best_delivered: 0.0,
            plateau: 0,
            probe_from: None,
            probe_window: 0,
            reprobe_every: REPROBE_TICKS,
            delay_pending: None,
            delay_zero_ms: 0.0,
            shortfall_pending: None,
            own_loss: 0.0,
            route_changed: false,
            last_sent: 0.0,
            probe_q: 1.0,
            bounded_cut: false,
            backlogged: false,
            climb_q: 0.0,
            climb_held: 0,
            clean_best: 0.0,
            recover_wait: RECOVER_TICKS,
        }
    }

    pub fn rate(&self) -> i32 {
        self.ctl.rate()
    }

    /// Whether a connection keeps data waiting behind the paced rate, measured by the caller.
    pub fn set_backlogged(&mut self, backlogged: bool) {
        self.backlogged = backlogged;
    }

    pub fn budget(&self) -> Option<f32> {
        self.budget
    }

    /// The path changed (a different relay): what was learned is about the old one.
    pub fn forget_route(&mut self) {
        self.route_changed = true;
    }

    /// `q_remote` is the fraction of our send the peer received (negative = unknown); `excess_ms` is
    /// how far the ping sits above the path's base.
    pub fn update(&mut self, relayed: bool, q_remote: f32, out_rate: f32, excess_ms: f32) -> i32 {
        self.update_with(relayed, q_remote, out_rate, excess_ms, None, false)
    }

    /// Like `update`, with the peer's fresh report when there is one: what we were sending at the
    /// moment it measured, what it received, and what we send now, wire bytes per second from the
    /// library's packet counts over a three-second window (`out_rate` is that last figure too). A
    /// report already judged last tick (`repeat`) is no new evidence: the rate holds.
    pub fn update_with(&mut self, relayed: bool, q_remote: f32, out_rate: f32, excess_ms: f32, report: Option<(f32, f32, f32)>, repeat: bool) -> i32 {
        if self.relayed != Some(relayed) || self.route_changed {
            // A route change (relay<->direct, or a different relay) invalidates a learned budget.
            // The rate stays: it was fine a moment ago, and a cut on no evidence would overflow
            // the queues behind it. Not from direct onto a relay: a direct route's rate says
            // nothing of the relay's budget, and a relay drops what is over it instead of queueing.
            let onto_relay = relayed && self.relayed == Some(false);
            self.relayed = Some(relayed);
            self.route_changed = false;
            self.budget = None;
            self.settle = 0;
            self.clean = 0;
            self.armed = true;
            self.stuck = 0;
            self.best_delivered = 0.0;
            self.plateau = 0;
            self.probe_from = None;
            self.probe_window = 0;
            self.reprobe_every = REPROBE_TICKS;
            self.delay_pending = None;
            self.delay_zero_ms = 0.0;
            self.shortfall_pending = None;
            self.own_loss = 0.0;
            self.last_sent = 0.0;
            self.probe_q = 1.0;
            self.bounded_cut = false;
            self.climb_q = 0.0;
            self.climb_held = 0;
            // recover_wait stays: a slow line of the player's own is under every route, and its
            // queue is what makes Steam hop between them.
            let carried = std::mem::take(&mut self.clean_best);
            let ceiling =
                if relayed { RELAYED_PRIOR_CEILING.min(self.hard_ceiling) } else { self.hard_ceiling };
            // Never under the rate it already runs at: the prior is for a start, not a switch.
            self.ctl.set_ceiling(if onto_relay { ceiling } else { ceiling.max(self.ctl.rate()) });
            // Unless a bad spell had already cut it far under what worked: without a budget only
            // queued data lifts the rate, and a game's datagrams are dropped rather than queued.
            let restart = (carried * RECOVER_BELOW) as i32 - self.ctl.rate();
            if restart > 0 {
                self.ctl.probe_up(restart);
            }
            // Probe additively, not doubling into a big overshoot: a relay's policer drops it
            // (decimating game datagrams) until the cut lands, and a direct route's deep router
            // queue holds it for hundreds of ms before any loss or delay shows.
            self.ctl.end_slow_start();
        }
        // Data waiting in the library is demand however little of it goes out: on a direct route
        // a line full of resends takes almost nothing new, and holding keeps the rate that made them.
        let out_rate = if !relayed && self.backlogged { out_rate.max(SATURATED * self.ctl.rate() as f32) } else { out_rate };
        if out_rate < ACTIVE_BYTES_PER_SEC {
            return self.ctl.rate(); // no demand or no signal, hold
        }
        if !relayed && excess_ms > DELAY_CUT_MS {
            // The ping is our own measure: a stale or repeated report makes the queue no less real.
            return self.ctl.update(q_remote, out_rate, excess_ms);
        }
        if repeat {
            return self.ctl.rate();
        }
        if let Some((sent, _, now)) = report
            && (sent - now).abs() > STEADY_SLACK * sent.max(now)
        {
            return self.ctl.rate();
        }
        if !relayed {
            return self.ctl.update(q_remote, out_rate, excess_ms); // direct: plain AIMD, keep probing
        }
        // Relayed: learn the policer budget from delivered = out * q_remote. The GNS quality signal
        // LAGS AND STICKS (holds a low value for seconds after loss stops), so a commit ARMS a latch
        // (needs a fresh clean read before another commit) and, once a budget is known, the rate is
        // HELD at the cap, never cut by the inner AIMD on a stale read - making a ratchet-to-floor impossible.
        let q = q_remote.clamp(0.0, 1.0);
        let (sent, delivered) = match report {
            // The receiver's own count of what went missing bounds the shortfall: a byte figure
            // below it is two rate windows out of step (a long path's ramp), not a policer.
            Some((sent, got, _)) => (sent, got.min(sent).max(sent * q)),
            None => (out_rate, out_rate * q),
        };
        // A read right after a change in demand compares the two ends' rate windows out of step (a
        // stream's first second arrives late at the far end), not the path: no plateau from it.
        let steady = (sent - self.last_sent).abs() <= STEADY_SLACK * sent.max(self.last_sent);
        self.last_sent = sent;
        if q_remote >= LOSS_ONSET {
            self.armed = true; // the signal read clean: a later cut would be fresh evidence
            self.bounded_cut = false;
            self.clean_best = self.clean_best.max(delivered);
        }
        // A shortfall is ours to answer for when we push the budget, or while none is known yet (a
        // flow with congestion control of its own settles under the rate and must still teach
        // it), and only past what counts as traffic at all.
        let pushing = out_rate >= DELAY_PUSHING * self.ctl.rate() as f32;
        let over = q_remote >= OUTAGE_QUALITY
            && q_remote < LOSS_ONSET
            && sent > delivered * OVER_FACTOR
            && sent - delivered >= ACTIVE_BYTES_PER_SEC
            && (pushing || self.budget.is_none());
        let stuck_at = if q_remote < SEVERE_QUALITY { 1 } else { STUCK_TICKS };
        // Commit `target` as the budget, cap just under it; EWMA a re-commit so one noisy tick doesn't
        // move it far, unless the evidence has repeated (`whole`).
        // The peer's own count of what arrived already bounds the target from below (delivered is
        // never under sent * q), so a read it backs of a send that filled the rate takes the whole
        // cut: a bounded one left a long path over its policer for a settle window while the
        // datagram queue overflowed. A light send's loss says nothing of a budget.
        let exact = report.is_some_and(|(sent, _, _)| sent >= SATURATED * self.ctl.rate() as f32);
        let commit_to = |me: &mut Self, target: f32, whole: bool| {
            // One read, however bad, buys at most a 30 % cut; the floor lifts once reads repeat,
            // a settle window apart or not.
            let least = me.ctl.rate() as f32 * FIRST_CUT_FLOOR / BUDGET_SAFETY;
            let bounded = if exact || me.stuck >= STUCK_TICKS || me.bounded_cut { target } else { target.max(least) };
            me.bounded_cut = bounded > target;
            let b = match me.budget {
                Some(p) if !whole && (p - bounded).abs() > 1.0 => p + BUDGET_ALPHA * (bounded - p),
                _ => bounded,
            };
            me.budget = Some(b);
            me.probe_from = None;
            me.probe_window = 0;
            me.ctl.set_ceiling(((b * BUDGET_SAFETY) as i32).clamp(me.ctl.floor(), me.hard_ceiling));
            me.ctl.pin_to_ceiling();
            me.settle = SETTLE_TICKS;
            me.clean = 0;
            me.armed = false;
            me.stuck = 0;
            me.plateau = 0;
        };
        if self.settle > 0 {
            let severe = (OUTAGE_QUALITY..SEVERE_QUALITY).contains(&q_remote);
            self.settle = self.settle.saturating_sub(if severe { 2 } else { 1 });
            if let Some(b) = self.budget {
                self.ctl.set_ceiling(((b * BUDGET_SAFETY) as i32).clamp(self.ctl.floor(), self.hard_ceiling));
                self.ctl.pin_to_ceiling();
            }
            return self.ctl.rate(); // hold through the sticky signal after a commit
        }
        // The queue a delay cut was meant to drain: still there once the cut has had its settle
        // window, it is someone else's, and cutting further would only starve us. One that drained
        // was ours, and the next one will be judged from zero again.
        if let Some(before) = self.delay_pending.take() {
            self.delay_zero_ms = if excess_ms > before * QUEUE_OURS { excess_ms } else { 0.0 };
        }
        if let Some(before) = self.shortfall_pending.take() {
            self.own_loss = if q_remote <= before + LOSS_OURS { 1.0 - q_remote } else { 0.0 };
        }
        let raw_excess = excess_ms;
        let excess_ms = (excess_ms - self.delay_zero_ms).max(0.0);
        // Queue building on the path while we push: back off before it turns into loss. The budget
        // learned from it holds, and the usual creep probes back up later.
        if excess_ms > DELAY_CUT_MS && pushing {
            self.delay_pending = Some(raw_excess);
            if self.probe_from.is_some() {
                // The running reprobe built this queue: it failed as surely as one that met loss.
                self.wait_longer_to_probe();
            }
            commit_to(self, (delivered * DELAY_DOWN).max(self.ctl.floor() as f32), true);
            return self.ctl.rate();
        }
        match self.budget {
            // No budget yet: probe UP additively and watch delivered for the policer's plateau.
            None => {
                if delivered > self.best_delivered {
                    self.best_delivered = delivered;
                }
                self.stuck = if over { self.stuck + 1 } else { 0 };
                // Send now well above the best delivered ever seen, but delivered didn't follow: a
                // policer at the budget. Plain wire loss keeps delivered growing with the rate, so this never fires for it.
                let plateaued = steady && sent > self.best_delivered * PLATEAU_FACTOR && q_remote >= OUTAGE_QUALITY && q_remote < LOSS_ONSET;
                self.plateau = if plateaued { self.plateau + 1 } else { 0 };
                let clear = steady
                    && q_remote >= OUTAGE_QUALITY
                    && sent > delivered * FIRST_OVER_FACTOR
                    && sent - delivered >= ACTIVE_BYTES_PER_SEC;
                if self.plateau >= STUCK_TICKS {
                    let target = self.best_delivered.max(self.ctl.floor() as f32);
                    commit_to(self, target, false);
                } else if clear || (over && self.stuck >= stuck_at) {
                    // What arrived while the send was over is the budget: at once on a clear read,
                    // else once the shortfall has lasted (the plateau test never fires at a
                    // ceiling the probe cannot climb past).
                    commit_to(self, delivered.max(self.ctl.floor() as f32), true);
                } else if self.backlogged
                    && match report {
                        Some((sent, _, _)) => sent >= CLIMB_SEEN * self.ctl.rate() as f32,
                        None => out_rate >= SATURATED * self.ctl.rate() as f32,
                    }
                {
                    let worse = report.is_some() && q < self.climb_q - CLIMB_WORSE;
                    self.climb_held = if worse { self.climb_held + 1 } else { 0 };
                    if self.climb_held >= CLIMB_HOLD_READS {
                        self.climb_held = 0;
                        self.shortfall_pending = Some(q_remote);
                        commit_to(self, delivered.max(self.ctl.floor() as f32), true);
                    } else if !worse {
                        // The step is small so the send rises just past the delivered plateau and
                        // the policer shows.
                        if report.is_some() {
                            self.climb_q = q;
                        }
                        // Only a peer's report shows loss growing early enough to stop a small
                        // overshoot; the link's own loss is not headroom spent.
                        let ahead = match report {
                            Some(_) => (self.best_delivered * PROBE_AHEAD / self.climb_q.max(0.5)) as i32 - self.ctl.rate(),
                            None => i32::MAX,
                        };
                        let step = STEP_UP.max(self.ctl.rate() / 16).min(ahead);
                        if step > 0 {
                            self.ctl.probe_up(step);
                        }
                    }
                }
                self.ctl.rate()
            }
            // Budget known: HOLD at the cap. Only a fresh (armed) overshoot lowers it; a run of clean
            // ticks creeps it back up. The inner AIMD never runs here, so a sticky low read can't cut the rate.
            Some(mut b) => {
                let shortfall = report.is_some()
                    && steady
                    && pushing
                    && q_remote >= OUTAGE_QUALITY
                    && q_remote < 1.0 - self.own_loss - SHORTFALL;
                let over = over || shortfall;
                self.stuck = if over { self.stuck + 1 } else { 0 };
                // A running reprobe is judged first: any loss inside its window rolls it back, and
                // the next one waits longer. Past the window it stands and the wait resets.
                if self.probe_window > 0 {
                    self.probe_window -= 1;
                    if over || q_remote < self.probe_q - PROBE_WORSE {
                        b = self.probe_from.take().unwrap_or(b);
                        self.budget = Some(b);
                        self.probe_window = 0;
                        self.clean = 0;
                        self.stuck = 0;
                        self.wait_longer_to_probe();
                        self.ctl.set_ceiling(((b * BUDGET_SAFETY) as i32).clamp(self.ctl.floor(), self.hard_ceiling));
                        self.ctl.pin_to_ceiling();
                        return self.ctl.rate();
                    }
                    if self.probe_window == 0 {
                        self.probe_from = None;
                        self.reprobe_every = REPROBE_TICKS;
                        self.recover_wait = RECOVER_TICKS;
                    }
                }
                if over && self.stuck >= stuck_at {
                    // Loss that lasts: a fresh (armed) read lowers the budget by a share, one that
                    // outlived a cut takes the peer's word for what it receives.
                    let whole = !self.armed;
                    if shortfall {
                        self.shortfall_pending = Some(q_remote);
                    }
                    commit_to(self, delivered, whole);
                } else {
                    if !over {
                        self.clean += 1;
                        let carried = self.clean_best.max(RECOVER_EXPECTED);
                        let recovering = pushing && b < carried * RECOVER_BELOW;
                        let wait = if recovering { self.recover_wait } else { self.reprobe_every };
                        if self.clean >= wait && self.probe_window == 0 {
                            self.clean = 0;
                            self.probe_from = Some(b);
                            self.probe_q = q;
                            self.probe_window = SETTLE_TICKS + 2;
                            b = if recovering { (b * 2.0).min(carried) } else { b * (1.0 + REPROBE_STEP) };
                            self.budget = Some(b);
                        }
                    }
                    self.ctl.set_ceiling(((b * BUDGET_SAFETY) as i32).clamp(self.ctl.floor(), self.hard_ceiling));
                    self.ctl.pin_to_ceiling();
                }
                self.ctl.rate()
            }
        }
    }
}

impl PeerRate {
    fn wait_longer_to_probe(&mut self) {
        self.reprobe_every = (self.reprobe_every * 2).min(REPROBE_TICKS * REPROBE_BACKOFF_MAX);
        self.recover_wait = (self.recover_wait * 2).min(REPROBE_TICKS * REPROBE_BACKOFF_MAX);
    }
}

/// A split too thin starves keepalives and drops the link into a timeout.
pub const MIN_CAPPED_RATE: i32 = 4 * 1024;

/// Kilobits of 1000 bits, split evenly across `active`. 0 = no cap.
pub fn split_upload_cap(cap_kbps: u32, active: usize, adaptive: i32) -> i32 {
    if cap_kbps == 0 {
        return adaptive;
    }
    // saturate rather than wrap: the field is public, so an absurd kbps must not fold negative.
    let total_bytes = (cap_kbps as i64 * 1000 / 8).min(i32::MAX as i64) as i32;
    let per_conn = total_bytes / active.max(1) as i32;
    per_conn.min(adaptive).max(MIN_CAPPED_RATE)
}

/// Never above `base` (our adaptive rate) or below MIN_CAPPED_RATE. 0 = follow `base`.
pub fn peer_send_rate(cap_kbps: u32, base: i32) -> i32 {
    if cap_kbps == 0 {
        return base;
    }
    let cap_bytes = (cap_kbps as i64 * 1000 / 8).min(i32::MAX as i64) as i32;
    cap_bytes.min(base).max(MIN_CAPPED_RATE)
}

pub fn apply_global_rate(bytes_per_sec: i32) {
    unsafe {
        let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
        if utils.is_null() {
            return;
        }
        sys::SteamAPI_ISteamNetworkingUtils_SetGlobalConfigValueInt32(
            utils,
            sys::ESteamNetworkingConfigValue::k_ESteamNetworkingConfig_SendRateMin,
            bytes_per_sec,
        );
        sys::SteamAPI_ISteamNetworkingUtils_SetGlobalConfigValueInt32(
            utils,
            sys::ESteamNetworkingConfigValue::k_ESteamNetworkingConfig_SendRateMax,
            bytes_per_sec,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: i32 = 1024 * 1024;

    fn saturating(ctl: &RateController) -> f32 {
        ctl.rate() as f32
    }

    #[test]
    fn ramps_up_on_clean_saturated_link() {
        let mut ctl = RateController::new(256 * 1024, 64 * MB);
        let start = ctl.rate();
        for _ in 0..5 {
            ctl.update(1.0, saturating(&ctl), 0.0);
        }
        assert!(ctl.rate() > start, "rate should climb");
        assert!(ctl.rate() <= 64 * MB);
    }

    #[test]
    fn backs_off_on_loss() {
        let mut ctl = RateController::new(256 * 1024, 64 * MB);
        for _ in 0..10 {
            ctl.update(1.0, saturating(&ctl), 0.0);
        }
        let high = ctl.rate();
        ctl.update(0.5, saturating(&ctl), 0.0);
        assert!(ctl.rate() < high, "rate should drop on loss");
        assert!(ctl.rate() >= 256 * 1024, "never below floor");
    }

    #[test]
    fn converges_around_a_capacity_limit() {
        // a path clean up to ~1 MB/s, lossy above it
        let cap = MB;
        let mut ctl = RateController::new(256 * 1024, 64 * MB);
        for _ in 0..200 {
            let quality = if ctl.rate() > cap { 0.4 } else { 1.0 };
            ctl.update(quality, saturating(&ctl), 0.0);
        }
        assert!(ctl.rate() > cap * 3 / 4, "settled near cap: {}", ctl.rate());
        assert!(ctl.rate() < cap * 3 / 2, "did not overshoot: {}", ctl.rate());
    }

    #[test]
    fn cooldown_prevents_crash_to_floor_on_lagging_quality() {
        // Quality lags: it stays bad for several ticks after the cut and the real loss has stopped.
        // Without the cooldown this cuts all the way to the floor (the observed sawtooth crash).
        let mut ctl = RateController::new(256 * 1024, 64 * MB);
        for _ in 0..20 {
            ctl.update(1.0, saturating(&ctl), 0.0);
        }
        let high = ctl.rate();
        for _ in 0..3 {
            ctl.update(0.6, saturating(&ctl), 0.0);
        }
        let expected = ((high as f32 * DOWN) as i32).max(256 * 1024);
        assert_eq!(ctl.rate(), expected);
        assert!(ctl.rate() > high / 2, "did not crash to floor: {}", ctl.rate());
    }

    #[test]
    fn slow_start_reaches_a_high_rate_in_few_ticks() {
        let mut ctl = RateController::new(256 * 1024, 64 * MB);
        for _ in 0..5 {
            ctl.update(1.0, saturating(&ctl), 0.0);
        }
        assert!(ctl.rate() >= 8 * MB, "slow start too slow: {}", ctl.rate());
    }

    #[test]
    fn holds_when_idle() {
        let mut ctl = RateController::new(MB, 64 * MB);
        let r = ctl.rate();
        ctl.update(1.0, 0.0, 0.0);
        ctl.update(0.2, 1000.0, 0.0);
        assert_eq!(ctl.rate(), r);
    }

    #[test]
    fn no_cap_passes_adaptive_through() {
        assert_eq!(split_upload_cap(0, 4, 10 * MB), 10 * MB);
        assert_eq!(split_upload_cap(0, 0, 256 * 1024), 256 * 1024);
    }

    #[test]
    fn cap_splits_total_budget_across_connections() {
        // 8000 kbps = 1_000_000 bytes/sec total, split total/N across N connections.
        let adaptive = 64 * MB;
        assert_eq!(split_upload_cap(8000, 1, adaptive), 1_000_000);
        assert_eq!(split_upload_cap(8000, 2, adaptive), 500_000);
        assert_eq!(split_upload_cap(8000, 4, adaptive), 250_000);
    }

    #[test]
    fn cap_never_exceeds_adaptive() {
        let adaptive = 300 * 1024;
        assert_eq!(split_upload_cap(1_000_000, 1, adaptive), adaptive);
    }

    #[test]
    fn peer_send_rate_caps_download() {
        let base = 4 * MB;
        // 2000 kbps = 250_000 bytes/sec.
        assert_eq!(peer_send_rate(2000, base), 250_000);
        assert_eq!(peer_send_rate(0, base), base);
        assert_eq!(peer_send_rate(1_000_000, 200 * 1024), 200 * 1024);
        assert_eq!(peer_send_rate(8, base), MIN_CAPPED_RATE);
    }

    #[test]
    fn tiny_budget_is_floored_not_stalled() {
        // 8 kbps / 4 peers would be ~250 bytes/sec each; the floor keeps the link off a timeout.
        assert_eq!(split_upload_cap(8, 4, 64 * MB), MIN_CAPPED_RATE);
    }

    #[test]
    fn zero_connections_does_not_divide_by_zero() {
        assert_eq!(split_upload_cap(8000, 0, 64 * MB), 1_000_000);
    }

    #[test]
    fn respects_floor_and_ceiling() {
        let mut ctl = RateController::new(MB, 2 * MB);
        for _ in 0..50 {
            ctl.update(1.0, saturating(&ctl), 0.0);
        }
        assert!(ctl.rate() <= 2 * MB);
        for _ in 0..50 {
            ctl.update(0.1, saturating(&ctl), 0.0);
        }
        assert!(ctl.rate() >= MB);
    }

    // A relay policing at `budget`: delivers min(sent, budget), so the remote fraction is budget/sent once we overshoot.
    fn policed(sent: f32, budget: f32) -> f32 {
        (budget / sent).min(1.0)
    }

    #[test]
    fn learns_the_budget_and_holds_without_sawtooth() {
        let budget = 1_500_000.0;
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        let mut rates = Vec::new();
        for _ in 0..30 {
            let sent = pr.rate() as f32;
            pr.update(true, policed(sent, budget), sent, 0.0);
            rates.push(pr.rate());
        }
        let settled = pr.rate() as f32;
        // Settles just under the budget (the 0.88 safety margin).
        assert!(settled > budget * 0.7 && settled < budget, "settled at {settled}");
        // No sawtooth: once learned, the last several ticks barely move.
        let last = &rates[rates.len() - 5..];
        let spread = *last.iter().max().unwrap() - *last.iter().min().unwrap();
        assert!(spread < budget as i32 / 5, "held steady, spread {spread}");
    }

    #[test]
    fn loss_that_outlasts_the_settle_window_cuts_again() {
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        // The path takes a third less than we send, and keeps doing so however far we cut.
        let before = pr.rate();
        // The learner wants to see the send clear the delivered plateau before it commits, so the
        // first cut can take a probe step or two.
        for _ in 0..4 {
            if pr.rate() < before {
                break;
            }
            pr.update(true, 0.67, pr.rate() as f32, 0.0);
        }
        let first_cut = pr.rate();
        assert!(first_cut < before, "first cut: {first_cut} vs {before}");
        for _ in 0..(SETTLE_TICKS + STUCK_TICKS + 1) {
            let sent = pr.rate() as f32;
            pr.update(true, 0.67, sent, 0.0);
        }
        assert!(pr.rate() < first_cut * 9 / 10, "kept cutting while the loss stayed: {} vs {first_cut}", pr.rate());
    }

    #[test]
    fn one_stale_low_read_after_a_commit_does_not_cut_again() {
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        let before = pr.rate();
        for _ in 0..4 {
            if pr.rate() < before {
                break;
            }
            pr.update(true, 0.67, pr.rate() as f32, 0.0);
        }
        let first_cut = pr.rate();
        assert!(first_cut < before, "first cut: {first_cut} vs {before}");
        for _ in 0..SETTLE_TICKS {
            pr.update(true, 0.67, pr.rate() as f32, 0.0);
        }
        // One more low read past the settle window, then the signal clears: the latch holds.
        pr.update(true, 0.67, pr.rate() as f32, 0.0);
        pr.update(true, 1.0, pr.rate() as f32, 0.0);
        assert_eq!(pr.rate(), first_cut);
    }

    #[test]
    fn severe_loss_converges_in_a_few_ticks() {
        // A path that takes a third of what we send: every tick above it loses two thirds.
        let capacity = 400_000.0f32;
        let mut pr = PeerRate::new(64 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..3 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        let mut ticks = 0;
        while pr.rate() as f32 > capacity * 1.1 && ticks < 40 {
            let sent = pr.rate() as f32;
            pr.update(true, policed(sent, capacity), sent, 0.0);
            ticks += 1;
        }
        assert!(ticks <= 8, "took {ticks} ticks to get down to {}", pr.rate());
    }

    /// A path that carried `carried`, then lost half of whatever was sent for `bad` reads.
    fn collapsed(carried: f32, bad: u32) -> PeerRate {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        r.update(true, 1.0, 0.0, 0.0);
        for _ in 0..40 {
            let sent = r.rate() as f32;
            let got = sent.min(carried);
            r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
        }
        for _ in 0..bad {
            let sent = r.rate() as f32;
            r.update_with(true, 0.5, sent, 0.0, Some((sent, sent * 0.5, sent)), false);
        }
        r
    }

    #[test]
    fn a_rate_cut_by_a_bad_spell_comes_back_when_the_path_is_clean() {
        let carried = 1_100_000.0;
        let mut r = collapsed(carried, 60);
        let low = r.rate() as f32;
        assert!(low < carried * 0.2, "the spell should have cut it: {low}");
        let mut ticks = 0;
        let mut highest = 0.0f32;
        while (r.rate() as f32) < carried * 0.5 && ticks < 120 {
            let sent = r.rate() as f32;
            let got = sent.min(carried);
            r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
            highest = highest.max(r.rate() as f32);
            ticks += 1;
        }
        assert!(ticks < 80, "still at {} after {ticks} clean reads", r.rate());
        assert!(highest <= carried * 1.1, "overshot what the path carries: {highest}");
    }

    #[test]
    fn recovery_steps_back_while_the_path_stays_bad() {
        let carried = 1_100_000.0;
        let mut r = collapsed(carried, 60);
        let low = r.rate();
        // Clean at this low rate, losing half of anything above it: the policer has not let go yet.
        let mut highest = 0;
        for _ in 0..200 {
            let sent = r.rate() as f32;
            let q = if r.rate() > low { 0.5 } else { 1.0 };
            r.update_with(true, q, sent, 0.0, Some((sent, sent * q, sent)), false);
            highest = highest.max(r.rate());
        }
        assert!(highest <= low * 2 + 1024, "stepped past one doubling: {highest} from {low}");
        assert!(r.rate() <= low * 2, "did not roll back: {} from {low}", r.rate());
    }

    #[test]
    fn a_link_that_never_read_clean_still_comes_back() {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        r.update(true, 1.0, 0.0, 0.0);
        for _ in 0..60 {
            let sent = r.rate() as f32;
            r.update_with(true, 0.5, sent, 0.0, Some((sent, sent * 0.5, sent)), false);
        }
        assert!(r.rate() < 100 * 1024, "the spell should have cut it: {}", r.rate());
        let carries = 1_100_000.0;
        for _ in 0..80 {
            let sent = r.rate() as f32;
            let got = sent.min(carries);
            r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
        }
        assert!(r.rate() > 400 * 1024, "still at {}", r.rate());
    }

    #[test]
    fn a_path_that_really_is_slow_is_seldom_pushed() {
        let carries = 100_000.0;
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        r.update(true, 1.0, 0.0, 0.0);
        for _ in 0..60 {
            let sent = r.rate() as f32;
            let got = sent.min(carries);
            r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
        }
        let mut over = 0;
        for _ in 0..600 {
            let sent = r.rate() as f32;
            let got = sent.min(carries);
            r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
            if sent > carries * 1.2 {
                over += 1;
            }
        }
        assert!(over < 40, "over the path's limit for {over} of 600 reads");
    }

    #[test]
    fn a_slow_uplink_that_queues_is_seldom_pushed() {
        // Under the rate a link is expected to carry, and queueing up to 400 ms before it drops.
        let carries = 500_000.0;
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        r.update(true, 1.0, 0.0, 0.0);
        let mut queue_ms = 0.0f32;
        let mut over = 0;
        for tick in 0..660 {
            let sent = r.rate() as f32;
            queue_ms = (queue_ms + (sent - carries) / carries * 1500.0).clamp(0.0, 400.0);
            let q = if queue_ms >= 400.0 { carries / sent } else { 1.0 };
            r.update_with(true, q, sent, queue_ms, Some((sent, sent * q, sent)), false);
            if tick >= 60 && sent > carries * 1.2 {
                over += 1;
            }
        }
        assert!(over < 40, "over the path's limit for {over} of 600 reads");
    }

    #[test]
    fn a_slow_uplink_is_seldom_pushed_though_steam_keeps_changing_relays() {
        // The bloated line is under every route, so its ping makes Steam move between relays often.
        let carries = 500_000.0;
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        r.update(true, 1.0, 0.0, 0.0);
        let mut queue_ms = 0.0f32;
        let mut over = 0;
        for tick in 0..660 {
            if tick % 20 == 19 {
                r.forget_route();
            }
            let sent = r.rate() as f32;
            queue_ms = (queue_ms + (sent - carries) / carries * 1500.0).clamp(0.0, 400.0);
            let q = if queue_ms >= 400.0 { carries / sent } else { 1.0 };
            r.update_with(true, q, sent, queue_ms, Some((sent, sent * q, sent)), false);
            if tick >= 60 && sent > carries * 1.2 {
                over += 1;
            }
        }
        assert!(over < 40, "over the path's limit for {over} of 600 reads");
    }

    #[test]
    fn light_traffic_is_not_probed() {
        let carries = 200_000.0;
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        r.update(true, 1.0, 0.0, 0.0);
        for _ in 0..60 {
            let sent = r.rate() as f32;
            let got = sent.min(carries);
            r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
        }
        let before = r.rate();
        assert!(before < 300 * 1024, "should have learned the limit: {before}");
        // A game well under the rate: nothing says more is wanted, so no recovery steps.
        for _ in 0..30 {
            let sent = 40_000.0;
            r.update_with(true, 1.0, sent, 0.0, Some((sent, sent, sent)), false);
        }
        assert!((r.rate() as f32) < before as f32 * 1.3, "stepped up with no demand: {} from {before}", r.rate());
    }

    #[test]
    fn a_new_route_lifts_a_rate_a_bad_spell_left_behind() {
        let carried = 1_100_000.0;
        let mut r = collapsed(carried, 60);
        r.forget_route();
        r.set_backlogged(false);
        // A game's datagrams: nothing queues behind the pace, so only this start can lift it.
        let sent = r.rate() as f32;
        r.update_with(true, 1.0, sent, 0.0, Some((sent, sent, sent)), false);
        assert!(r.rate() as f32 >= carried * 0.45, "still at {}", r.rate());
    }

    #[test]
    fn a_reprobe_that_meets_loss_rolls_back() {
        let budget = 1_500_000.0;
        let mut pr = PeerRate::new(32 * 1024, 64 * MB);
        pr.set_backlogged(true);
        let mut worst_over = 0.0f32;
        for tick in 0..240 {
            let sent = pr.rate() as f32;
            pr.update(true, policed(sent, budget), sent, 0.0);
            if tick > 30 {
                worst_over = worst_over.max(pr.rate() as f32 / budget);
            }
        }
        // A reprobe may touch the budget for its window, never sit above it for good.
        assert!(worst_over <= 1.07, "sat above the budget: {worst_over}");
        assert!(pr.rate() as f32 <= budget, "ended above the budget: {}", pr.rate());
    }

    #[test]
    fn one_bad_read_cuts_at_most_a_third() {
        let mut pr = PeerRate::new(32 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        let before = pr.rate();
        pr.update(true, 0.3, before as f32, 0.0);
        pr.update(true, 0.3, pr.rate() as f32, 0.0);
        assert!(pr.rate() >= before * 7 / 10 - 64, "first cut too deep: {} vs {before}", pr.rate());
    }

    #[test]
    fn a_queue_that_is_not_ours_stops_the_delay_cuts() {
        let mut pr = PeerRate::new(32 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        let start = pr.rate();
        // Someone else's queue: 150 ms of excess that no cut of ours ever reduces.
        for _ in 0..30 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 150.0);
        }
        assert!(pr.rate() >= start * 6 / 10, "starved by a queue we did not build: {} vs {start}", pr.rate());
    }

    #[test]
    fn an_unseeded_relayed_link_starts_at_the_start_rate() {
        let mut pr = PeerRate::new(32 * 1024, 64 * MB);
        pr.set_backlogged(true);
        pr.update(true, 1.0, 100_000.0, 0.0);
        assert_eq!(pr.rate(), RateController::START_RATE);
        let mut seeded = PeerRate::with_seed(32 * 1024, 64 * MB, 900 * 1024);
        seeded.set_backlogged(true);
        seeded.update(true, 1.0, 100_000.0, 0.0);
        assert_eq!(seeded.rate(), 900 * 1024);
    }

    #[test]
    fn a_growing_queue_cuts_before_any_loss() {
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        let before = pr.rate();
        let sent = before as f32;
        pr.update(true, 1.0, sent, 120.0);
        assert!(pr.rate() < before, "relayed: {} vs {before}", pr.rate());
        let mut ctl = RateController::new(256 * 1024, 64 * MB);
        for _ in 0..4 {
            ctl.update(1.0, saturating(&ctl), 0.0);
        }
        let before = ctl.rate();
        ctl.update(1.0, saturating(&ctl), 120.0);
        assert!(ctl.rate() < before, "direct: {} vs {before}", ctl.rate());
        // A spike within the slack, or delay while we are not the one pushing, changes nothing.
        let held = ctl.rate();
        ctl.update(1.0, saturating(&ctl), 0.0);
        ctl.update(1.0, saturating(&ctl), 0.0);
        ctl.update(1.0, 1000.0, 300.0);
        assert!(ctl.rate() >= held);
    }

    #[test]
    fn a_report_from_before_a_demand_change_is_skipped() {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let rate = r.update(true, 1.0, 900_000.0, 0.0);
        // The transfer just ended: the peer measured 0.6 of our old 0.9 while we now send 0.3.
        assert_eq!(r.update_with(true, 0.67, 300_000.0, 0.0, Some((900_000.0, 600_000.0, 300_000.0)), false), rate);
        // A new one started: its report still speaks of the idle time.
        assert_eq!(r.update_with(true, 0.5, 900_000.0, 0.0, Some((40_000.0, 20_000.0, 900_000.0)), false), rate);
        // Of the same moment, a shortfall that lasts counts.
        r.update_with(true, 0.67, 900_000.0, 0.0, Some((900_000.0, 600_000.0, 900_000.0)), false);
        assert!(r.update_with(true, 0.67, 900_000.0, 0.0, Some((900_000.0, 600_000.0, 900_000.0)), false) < rate);
    }

    #[test]
    fn a_clear_policer_read_is_a_budget_at_once_and_a_repeat_adds_nothing() {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let mut rate = r.update(true, 1.0, 900_000.0, 0.0);
        for _ in 0..3 {
            rate = r.update_with(true, 1.0, rate as f32, 0.0, Some((rate as f32, rate as f32, rate as f32)), false);
        }
        // Half of the send arrives, at a demand that has been steady: the policer, on one read.
        let out = rate as f32;
        let cut = r.update_with(true, 0.5, out, 0.0, Some((out, out * 0.5, out)), false);
        assert!(cut < rate, "a clear read before any budget: cut at once");
        assert!(r.budget().is_some());
        // Judged again from the same report: nothing more.
        assert_eq!(r.update_with(true, 0.5, out, 0.0, Some((out, out * 0.5, out)), true), cut);
        // A small overshoot still needs two reads.
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let mut rate = r.update(true, 1.0, 900_000.0, 0.0);
        for _ in 0..3 {
            rate = r.update_with(true, 1.0, rate as f32, 0.0, Some((rate as f32, rate as f32, rate as f32)), false);
        }
        let out = rate as f32;
        let same = r.update_with(true, 0.91, out, 0.0, Some((out, out * 0.91, out)), false);
        assert!(r.budget().is_none(), "one read of 9 % over: not yet");
        assert!(r.update_with(true, 0.91, same as f32, 0.0, Some((same as f32, out * 0.91, same as f32)), false) < rate);
        assert!(r.budget().is_some());
    }

    #[test]
    fn a_lossy_but_uncongested_link_is_not_mistaken_for_over_budget() {
        // 6% steady wire loss with NO policer: delivered ~= sent (gap well under OVER_FACTOR), so no budget commits.
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..20 {
            let sent = pr.rate() as f32;
            pr.update(true, 0.94, sent, 0.0); // delivered = 0.94*sent, gap 1.06x < 1.15x
        }
        assert!(pr.rate() >= MB, "not crushed by plain wire loss: {}", pr.rate());
    }

    #[test]
    fn a_seed_starts_the_rate_near_the_remembered_value() {
        // Seeded: start at the seed (no cold default, no slow-start doubling).
        let ctl = RateController::with_seed(256 * 1024, 64 * MB, 3 * MB);
        assert_eq!(ctl.rate(), 3 * MB);
        assert_eq!(RateController::with_seed(256 * 1024, 2 * MB, 8 * MB).rate(), 2 * MB);
        assert_eq!(RateController::with_seed(256 * 1024, 64 * MB, 0).rate(), RateController::new(256 * 1024, 64 * MB).rate());
        // A too-high seed self-corrects down on the first loss rather than sticking.
        let mut ctl = RateController::with_seed(256 * 1024, 64 * MB, 8 * MB);
        ctl.update(0.5, saturating(&ctl), 0.0);
        assert!(ctl.rate() < 8 * MB, "a too-high seed backs off: {}", ctl.rate());
    }

    #[test]
    fn a_direct_link_keeps_probing_like_plain_aimd() {
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        let start = pr.rate();
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(false, 1.0, sent, 0.0);
        }
        assert!(pr.rate() > start, "direct link ramps up");
    }

    #[test]
    fn a_direct_link_that_queues_is_held_near_what_it_carries() {
        // A home uplink that queues up to 400 ms, and a ping median that shows it two ticks late.
        let carries = 500_000.0;
        let mut ctl = RateController::new(32 * 1024, 64 * MB);
        let mut queue = std::collections::VecDeque::from([0.0f32; 3]);
        let (mut over, mut sum) = (0, 0.0);
        for tick in 0..660 {
            let sent = ctl.rate() as f32;
            let now = (queue.back().unwrap() + (sent - carries) / carries * 1500.0).clamp(0.0, 400.0);
            queue.push_back(now);
            queue.pop_front();
            let q = if now >= 400.0 { carries / sent } else { 1.0 };
            ctl.update(q, sent.min(carries), queue[0]);
            if tick >= 60 {
                over += (sent > carries * 1.2) as u32;
                sum += sent.min(carries);
            }
        }
        assert!(over < 60, "over the line's limit for {over} of 600 reads");
        assert!(sum / 600.0 > carries * 0.8, "carried {:.0} of {carries}", sum / 600.0);
    }

    #[test]
    fn a_direct_link_choked_by_resends_still_comes_down() {
        // A slow uplink paced at twice what it carries: the library's resends fill the line and it
        // takes almost nothing new from us, though data waits.
        let mut pr = PeerRate::new(32 * 1024, 64 * MB);
        pr.update(false, 1.0, 0.0, 0.0);
        pr.set_backlogged(true);
        let start = pr.rate();
        for _ in 0..12 {
            pr.update(false, 0.57, 10_000.0, 400.0);
        }
        assert!(pr.rate() <= start / 2, "held at {} from {start}", pr.rate());
        // Without a backlog the same trickle is a quiet app: nothing to learn from it.
        let mut quiet = PeerRate::new(32 * 1024, 64 * MB);
        quiet.update(false, 1.0, 0.0, 0.0);
        for _ in 0..12 {
            quiet.update(false, 0.57, 10_000.0, 400.0);
        }
        assert_eq!(quiet.rate(), start);
    }

    #[test]
    fn a_queue_on_a_direct_link_is_cut_whatever_the_report() {
        // The send swings while resends choke the line, so the peer's report is never from a steady
        // moment; the ping is our own measure and needs none.
        let mut pr = PeerRate::new(32 * 1024, 64 * MB);
        pr.update(false, 1.0, 0.0, 0.0);
        pr.set_backlogged(true);
        let start = pr.rate();
        for _ in 0..3 {
            pr.update_with(false, 0.57, 50_000.0, 400.0, Some((400_000.0, 228_000.0, 50_000.0)), false);
        }
        assert!(pr.rate() < start, "held at {start}");
        let held = pr.rate();
        for _ in 0..3 {
            pr.update_with(false, 1.0, 50_000.0, 400.0, None, true);
        }
        assert!(pr.rate() < held, "held at {held} on a repeated report");
    }

    #[test]
    fn an_outage_does_not_learn_a_tiny_budget() {
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(true, 1.0, sent, 0.0);
        }
        let before = pr.rate();
        // A blip: near-total loss for a couple of ticks. Below OUTAGE_QUALITY, so excluded from learning.
        pr.update(true, 0.05, before as f32, 0.0);
        pr.update(true, 0.05, before as f32, 0.0);
        assert!(pr.rate() >= before / 2, "outage did not crash the rate: {}", pr.rate());
    }

    #[test]
    fn a_route_change_clears_a_learned_budget() {
        let budget = 1_200_000.0;
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..20 {
            let sent = pr.rate() as f32;
            pr.update(true, policed(sent, budget), sent, 0.0);
        }
        assert!((pr.rate() as f32) < budget, "learned the relay budget");
        let low = pr.rate();
        for _ in 0..6 {
            let sent = pr.rate() as f32;
            pr.update(false, 1.0, sent, 0.0);
        }
        assert!(pr.rate() > low, "direct leg is not held to the stale relay budget");
    }

    #[test]
    fn a_small_lasting_overshoot_past_the_budget_is_cut() {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let budget = 1_170_000.0;
        let mut rate = r.update(true, 1.0, 0.0, 0.0);
        for _ in 0..40 {
            let sent = rate as f32;
            let got = sent.min(budget);
            rate = r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
        }
        assert!(r.budget().is_some());
        assert!((rate as f32) <= budget, "held over the relay's budget: {rate}");
    }

    #[test]
    fn a_path_with_its_own_loss_is_not_cut_again_and_again() {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let mut rate = r.update(true, 1.0, 0.0, 0.0);
        let policer = 1_200_000.0;
        for _ in 0..30 {
            let sent = rate as f32;
            let got = sent.min(policer);
            rate = r.update_with(true, got / sent, sent, 0.0, Some((sent, got, sent)), false);
        }
        let learned = rate;
        // The path starts losing 8 % of whatever is sent.
        for _ in 0..60 {
            let sent = rate as f32;
            let got = sent * 0.92;
            rate = r.update_with(true, 0.92, sent, 0.0, Some((sent, got, sent)), false);
        }
        assert!(rate as f32 > learned as f32 * 0.6, "ratcheted down on the path's own loss: {rate} from {learned}");
    }

    #[test]
    fn a_fast_direct_link_that_moves_onto_a_relay_starts_at_the_relay_ceiling() {
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..40 {
            let sent = pr.rate() as f32;
            pr.update(false, 1.0, sent, 0.0);
        }
        assert!(pr.rate() > RELAYED_PRIOR_CEILING, "the direct leg climbed: {}", pr.rate());
        let sent = pr.rate() as f32;
        assert!(pr.update(true, 1.0, sent, 0.0) <= RELAYED_PRIOR_CEILING);
    }

    #[test]
    fn a_later_route_change_keeps_the_rate() {
        let budget = 1_200_000.0;
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..20 {
            let sent = pr.rate() as f32;
            pr.update(true, policed(sent, budget), sent, 0.0);
        }
        let learned = pr.rate();
        assert!(pr.budget().is_some());
        pr.forget_route();
        assert!(pr.update(true, 1.0, learned as f32, 0.0) >= learned, "cut on no evidence");
        assert!(pr.budget().is_none());
    }

    #[test]
    fn the_first_report_after_a_change_in_demand_is_not_judged() {
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let rate = r.update(true, 1.0, 0.0, 0.0);
        // Idle, then a stream: the first report has no steady demand behind it.
        assert!(r.update_with(true, 0.71, 410_000.0, 0.0, Some((410_000.0, 290_000.0, 410_000.0)), false) >= rate);
        assert!(r.budget().is_none());
        // The next one, at the same demand, is evidence.
        r.update_with(true, 0.71, 410_000.0, 0.0, Some((410_000.0, 290_000.0, 410_000.0)), false);
        assert!(r.budget().is_some());
    }

    #[test]
    fn a_reprobe_on_a_link_with_its_own_loss_stands() {
        let budget = 1_500_000.0;
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        for _ in 0..20 {
            let sent = pr.rate() as f32;
            pr.update(true, policed(sent, budget), sent, 0.0);
        }
        let learned = pr.rate();
        assert!((learned as f32) < budget);
        // The policer is gone; 3 % of wire loss stays.
        for _ in 0..200 {
            let sent = pr.rate() as f32;
            pr.update(true, 0.97, sent, 0.0);
        }
        assert!(pr.rate() > learned, "the budget never crept back up: {}", pr.rate());
    }

    #[test]
    fn a_reported_overshoot_lands_under_the_policer_on_the_first_cut() {
        // A long path: the search ran to 1.84 MB/s, the policer passes 1.19 and the peer counts 16 %
        // missing. The first cut must land under what arrived, not stop 30 % down and above it.
        let mut r = PeerRate::with_seed(32 * 1024, 4 << 20, 1_840_000);
        r.set_backlogged(true);
        r.update(true, 1.0, 1_400_000.0, 0.0);
        let sent = 1_520_000.0;
        let cut = r.update_with(true, 0.84, sent, 0.0, Some((sent, 1_190_000.0, sent)), false);
        assert!((cut as f32) < sent * 0.84, "first cut {cut} stayed over the {} that arrived", sent * 0.84);
    }

    #[test]
    fn a_backlog_alone_does_not_climb_past_what_goes_out() {
        // A window-limited stream on a long path: data waits, but the send fills two thirds of the
        // rate. Headroom over that is what its next burst would overshoot the policer with.
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let start = r.update(true, 1.0, 700_000.0, 0.0);
        for _ in 0..10 {
            let out = start as f32 * 0.66;
            assert_eq!(r.update_with(true, 1.0, out, 0.0, Some((out, out, out)), false), start);
        }
    }

    #[test]
    fn loss_that_grows_with_the_rate_stops_the_search() {
        // The policer starts to bite: 2 % missing at the last step, 5 % now. Hold, do not step on.
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let mut rate = r.update(true, 1.0, 1_000_000.0, 0.0);
        let mut out = rate as f32 * 0.95;
        rate = r.update_with(true, 0.98, out, 0.0, Some((out, out * 0.98, out)), false);
        out = rate as f32 * 0.95;
        assert_eq!(r.update_with(true, 0.95, out, 0.0, Some((out, out * 0.95, out)), false), rate);
        // Lasting, it is the policer: what arrived becomes the budget.
        assert!(r.update_with(true, 0.95, out, 0.0, Some((out, out * 0.95, out)), false) < rate);
        assert!(r.budget().is_some());
        // A link's own steady loss keeps the search going.
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let mut rate = r.update(true, 1.0, 1_000_000.0, 0.0);
        for _ in 0..2 {
            let out = rate as f32 * 0.95;
            let next = r.update_with(true, 0.97, out, 0.0, Some((out, out * 0.97, out)), false);
            assert!(next > rate, "steady 3 % loss froze the search at {rate}");
            rate = next;
        }
    }

    #[test]
    fn a_step_waits_for_a_report_of_the_rate_it_set() {
        // A long path: the peer's clean count still speaks of a send 15 % under the current rate.
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let rate = r.update(true, 1.0, 1_000_000.0, 0.0);
        let then = rate as f32 * 0.85;
        assert_eq!(r.update_with(true, 1.0, rate as f32, 0.0, Some((then, then, rate as f32 * 0.9)), false), rate);
        let seen = rate as f32 * 0.95;
        assert!(r.update_with(true, 1.0, seen, 0.0, Some((seen, seen, seen)), false) > rate);
    }

    #[test]
    fn a_light_send_with_loss_is_no_budget() {
        // A relay hiccup while only a trickle goes out: 14 % of 60 KB/s missing names no policer.
        let mut r = PeerRate::new(32 * 1024, 4 << 20);
        r.set_backlogged(true);
        let rate = r.update(true, 1.0, 900_000.0, 0.0);
        let after = r.update_with(true, 0.86, 60_000.0, 0.0, Some((60_000.0, 51_600.0, 60_000.0)), false);
        assert!(after as f32 >= rate as f32 * 0.7, "a trickle's loss cut {rate} to {after}");
    }

    #[test]
    fn a_reported_search_never_paces_far_past_the_policer() {
        // A stream that fills whatever rate it gets, through a relay that passes 1.2 MB/s.
        let budget = 1_200_000.0;
        let mut pr = PeerRate::new(256 * 1024, 64 * MB);
        pr.set_backlogged(true);
        // The peer's count speaks of the send two reads back, as on a long path.
        let mut history = std::collections::VecDeque::from([pr.rate() as f32; 2]);
        let mut highest = 0;
        for _ in 0..40 {
            let now = pr.rate() as f32;
            history.push_back(now);
            let then = history.pop_front().unwrap();
            let got = then.min(budget);
            pr.update_with(true, got / then, now, 0.0, Some((then, got, now)), false);
            highest = highest.max(pr.rate());
        }
        assert!((highest as f32) < budget * 1.15, "paced up to {highest}");
        assert!(pr.budget().is_some(), "never learned the budget");
    }
}
