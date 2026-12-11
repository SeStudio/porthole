use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use porthole_core::transport::{PeerId, TransportEvent};
use steamworks::networking_sockets::{NetConnection, NetworkingSockets};
use steamworks::networking_types::NetworkingConnectionState;

use crate::transport::{Handed, LinkStats, ping_to_pop, pop_location};

pub(crate) struct LinkMeter {
    last_sample: Instant,
    ping_samples: HashMap<PeerId, VecDeque<i32>>,
    quality_samples: HashMap<PeerId, VecDeque<(f32, f32)>>,
    /// GNS reports -1 when idle; hold the last real value instead of flapping to "unknown".
    last_quality: HashMap<PeerId, f32>,
    last_quality_remote: HashMap<PeerId, f32>,
    /// The last report per peer; the next goes out only once the link has moved past sampling noise.
    reported: HashMap<PeerId, LinkStats>,
    /// Every peer's newest figures, moved or not, for a snapshot.
    latest: HashMap<PeerId, LinkStats>,
    /// The lowest ping seen per peer and route, creeping up slowly so a changed path is forgotten in
    /// minutes: what the ping rises above it is queue, the controller's delay signal. Per route because
    /// Steam moves a congested direct link to a relay and back, and a base learned again after each
    /// move is the queue itself.
    base_ping: HashMap<(PeerId, Route), f32>,
    /// Our send rate per peer over the last six seconds, in packets and bytes, per 250 ms sample:
    /// a receive report is read against our rate at the moment it was measured.
    out_pps: HashMap<PeerId, VecDeque<f32>>,
    out_bps: HashMap<PeerId, VecDeque<f32>>,
    /// The library's lifetime packet counts per peer (sent, received, received in sequence,
    /// dropped), per 250 ms sample. Its rate figures refresh only every five seconds, so two
    /// ends' figures compared at a change in demand spoke of windows up to five seconds apart;
    /// the counts give each end its own window, and the receiver's own drop count is the loss.
    counts: HashMap<PeerId, VecDeque<(Instant, Totals)>>,
    /// Reliable bytes each peer's connection holds unsent, per 250 ms sample: data waiting behind
    /// our pace, the sign a higher rate would be used.
    queued: HashMap<PeerId, VecDeque<i32>>,
    /// Since when each peer has acknowledged none of our reliable data while some was waiting,
    /// the acknowledged total then, and whether that was logged: a direct route can carry GNS's
    /// keepalives but none of our data, and the link then never times out.
    unacked: HashMap<PeerId, (Instant, u64, bool)>,
    /// Since when each peer's reports have said it gets under a quarter of the packets we send: the
    /// same half-dead route the other way, where its keepalives reach us and our data does not reach it.
    undelivered: HashMap<PeerId, (Instant, bool)>,
    /// What we handed each connection (bytes, estimated packets) and what it still held unsent,
    /// per sample: our own send rate where the library's reads near zero (a direct route).
    own_out: HashMap<PeerId, VecDeque<(Instant, u64, u64, i32)>>,
    /// What we receive from each peer: packets and bytes per second over the window, and the
    /// fraction of its packets that arrived over the last MIN_LOSS_PACKETS at least (None
    /// before that many; the library's own figure at a trickle counts its few keepalives and
    /// reads as heavy loss).
    in_rate: HashMap<PeerId, (f32, f32, Option<f32>)>,
    /// Which way each peer is reached; a change resets the base ping and the learned budget.
    route: HashMap<PeerId, Route>,
    /// Whether each peer's connection, by handle, runs with direct switched off.
    relays_only: HashMap<PeerId, (u32, bool)>,
    /// The report each peer's last tick judged, so the next tick knows a repeat from news.
    judged: HashMap<PeerId, Instant>,
}

/// Packets sent, bytes sent, packets received, bytes received, packets received in sequence,
/// packets dropped: the library's lifetime totals for one connection.
type Totals = [u64; 6];

/// Six seconds of 250 ms samples: a receive report is never older than REPORT_FRESH plus a round trip.
const OUT_RING: usize = 24;
/// Twelve samples of 250 ms: the three-second window both ends measure their rates and loss
/// over. A transfer through the relay moves in waves a second or two long (the policer's loss
/// and the retransmits it brings come in bursts), which a one-second window read as reports
/// alternating between clean and half lost, so no two in a row agreed.
const RATE_WINDOW: usize = 12;
/// A connection that held this many bytes unsent in each of this many samples (a second and a
/// half) is held back by our pace, not by its own demand.
const BACKLOG_SAMPLES: usize = 6;
const BACKLOG_BYTES: i32 = 2048;
/// Thirty seconds of totals: at a trickle the loss is read over however many samples it takes
/// to see MIN_LOSS_PACKETS, so a quiet link shows a recent figure rather than a stale or a
/// borrowed one.
const TOTALS_RING: usize = 120;
const MIN_LOSS_PACKETS: f32 = 60.0;

const UNACKED_LOG_SECS: u32 = 10;

/// A receive report older than this is from before the last rate change.
const REPORT_FRESH: Duration = Duration::from_secs(4);

/// Per 250 ms sample: a base that never refreshes grows about 5 % a minute.
const BASE_PING_CREEP: f32 = 1.0002;
/// Steps of ping allowed above the base before it counts as queue.
const JITTER_SLACK: f32 = 2.0;

pub(crate) struct Measured {
    /// Worst fraction a peer received of what we sent (the controller's signal); relayed = policed, not direct.
    pub(crate) worst_remote: f32,
    pub(crate) relayed: bool,
    /// What the library sends, retransmits included: the pressure on the path, for the demand gates.
    pub(crate) total_out: f32,
    /// Some peer's connection kept data waiting behind our pace through the last samples.
    pub(crate) backlogged: bool,
    /// The worst (loss-selected) peer's OWN current send, same scale as `report` and as the
    /// per-connection rate it is judged against: SendRateMin/Max paces each connection on its
    /// own, so a multi-peer sum here would read as "pushing" a connection nowhere near its cap.
    pub(crate) worst_out: f32,
    /// How far the worst peer's ping sits above its base: queueing on the path, in ms.
    pub(crate) excess_ms: f32,
    /// Our send at the moment the worst peer's fresh report measured, what it received, and our
    /// send now, payload bytes per second of our own count (None without a fresh report).
    pub(crate) report: Option<(f32, f32, f32)>,
    /// The worst peer's report is the one the last tick already judged.
    pub(crate) repeat: bool,
    /// The worst peer's relay (or direct versus relayed) changed this tick: its budget is void. A
    /// change of the far end's relay alone is not that; the learned budget is ours to keep.
    pub(crate) relay_changed: bool,
    /// What we receive from each peer right now and what we send it, to report back to it.
    pub(crate) receiving: Vec<TransportEvent>,
    pub(crate) stats: Vec<LinkStats>,
}

impl LinkMeter {
    pub(crate) fn new() -> Self {
        Self {
            last_sample: Instant::now(),
            ping_samples: HashMap::new(),
            quality_samples: HashMap::new(),
            last_quality: HashMap::new(),
            last_quality_remote: HashMap::new(),
            reported: HashMap::new(),
            latest: HashMap::new(),
            base_ping: HashMap::new(),
            out_pps: HashMap::new(),
            out_bps: HashMap::new(),
            counts: HashMap::new(),
            queued: HashMap::new(),
            unacked: HashMap::new(),
            undelivered: HashMap::new(),
            own_out: HashMap::new(),
            in_rate: HashMap::new(),
            route: HashMap::new(),
            relays_only: HashMap::new(),
            judged: HashMap::new(),
        }
    }

    /// At most 4x/sec: the control loop is too slow to see jitter, and 8 samples cover its 2s stats interval.
    /// `handed`: what was given to each connection so far (Shared::handed).
    pub(crate) fn sample(&mut self, sockets: &NetworkingSockets, conns: &HashMap<PeerId, NetConnection>, handed: &HashMap<PeerId, Handed>) {
        if self.last_sample.elapsed() < Duration::from_millis(250) {
            return;
        }
        let now = Instant::now();
        self.last_sample = now;
        for (peer, conn) in conns {
            if let Ok((info, _)) = sockets.get_realtime_connection_status(conn, 0) {
                self.note_ping(*peer, info.ping());
                // The library's own figures stand in where its text dump cannot be read. A miss
                // must not reuse the old window (nothing fresh came in to age it out of the RATE_WINDOW).
                let queued = self.queued.entry(*peer).or_default();
                queued.push_back(info.pending_reliable() + info.pending_unreliable());
                while queued.len() > BACKLOG_SAMPLES {
                    queued.pop_front();
                }
                let counts = self.counts.entry(*peer).or_default();
                let fresh = conn.detailed_status().as_deref().and_then(parse_totals).map(|totals| counts.push_back((now, totals)));
                while counts.len() > TOTALS_RING + 1 {
                    counts.pop_front();
                }
                let rates = fresh.and(window_rates(counts));
                let (out_pps, out_bps) = rates.map_or((info.out_packets_per_sec(), info.out_bytes_per_sec()), |r| (r[0], r[1]));
                let own = self.own_out.entry(*peer).or_default();
                let given = handed.get(peer).copied().unwrap_or_default();
                own.push_back((now, given.bytes, given.packets, info.pending_reliable() + info.pending_unreliable()));
                while own.len() > RATE_WINDOW + 1 {
                    own.pop_front();
                }
                // Over a relay the library counts what it sends, headers and resends included; on a
                // direct route it misses nearly all of it.
                let (own_pps, own_bps) = own_rates(own);
                let (out_pps, out_bps) = if out_bps * 4.0 < own_bps { (own_pps, own_bps) } else { (out_pps, out_bps) };
                let out = self.out_pps.entry(*peer).or_default();
                out.push_back(out_pps);
                while out.len() > OUT_RING {
                    out.pop_front();
                }
                let out_b = self.out_bps.entry(*peer).or_default();
                out_b.push_back(out_bps);
                while out_b.len() > OUT_RING {
                    out_b.pop_front();
                }
                if let Some([_, _, in_pps, in_bps, _, _]) = rates {
                    self.in_rate.insert(*peer, (in_pps, in_bps, received_fraction(counts)));
                }
                let qring = self.quality_samples.entry(*peer).or_default();
                qring.push_back((info.connection_quality_local(), info.connection_quality_remote()));
                while qring.len() > 8 {
                    qring.pop_front();
                }
            }
        }
        self.ping_samples.retain(|peer, _| conns.contains_key(peer));
        self.quality_samples.retain(|peer, _| conns.contains_key(peer));
        self.last_quality.retain(|peer, _| conns.contains_key(peer));
        self.last_quality_remote.retain(|peer, _| conns.contains_key(peer));
        self.reported.retain(|peer, _| conns.contains_key(peer));
        self.latest.retain(|peer, _| conns.contains_key(peer));
        self.counts.retain(|peer, _| conns.contains_key(peer));
        self.queued.retain(|peer, _| conns.contains_key(peer));
        self.base_ping.retain(|(peer, _), _| conns.contains_key(peer));
        self.out_pps.retain(|peer, _| conns.contains_key(peer));
        self.out_bps.retain(|peer, _| conns.contains_key(peer));
        self.in_rate.retain(|peer, _| conns.contains_key(peer));
        self.undelivered.retain(|peer, _| conns.contains_key(peer));
        self.own_out.retain(|peer, _| conns.contains_key(peer));
        self.route.retain(|peer, _| conns.contains_key(peer));
        self.relays_only.retain(|peer, _| conns.contains_key(peer));
        self.judged.retain(|peer, _| conns.contains_key(peer));
        // A peer back after a drop starts a fresh count, not one from before it left.
        self.unacked.retain(|peer, _| conns.contains_key(peer));
    }

    /// `display_rate` is the rate actually being paced (cap included), so the reported target matches reality.
    /// GNS has no stats callback, so the link is polled here, but a report only goes out when it changed:
    /// a link that died quietly stops reporting instead of repeating its last good numbers until the timeout.
    pub(crate) fn measure(
        &mut self,
        sockets: &NetworkingSockets,
        conns: &HashMap<PeerId, NetConnection>,
        display_rate: i32,
        reports: &HashMap<PeerId, (u32, u32, f32, u32, Instant)>,
        drops: &HashMap<PeerId, u64>,
        frame_drops: &HashMap<PeerId, u64>,
        handed: &HashMap<PeerId, Handed>,
    ) -> Measured {
        let mut worst_remote = 1.0f32;
        // Any relayed peer makes the lobby's one paced rate a relayed one: following the worst
        // peer instead flipped it with every bit of noise on a direct peer and lost the budget.
        let mut relayed = false;
        let mut total_out = 0.0f32;
        let backlogged = self.queued.values().any(|q| q.len() == BACKLOG_SAMPLES && q.iter().all(|b| *b >= BACKLOG_BYTES));
        let mut worst_out = 0.0f32;
        let mut excess_ms = 0.0f32;
        let mut report = None;
        let mut repeat = false;
        let mut relay_changed = false;
        let mut receiving = Vec::new();
        let mut stats = Vec::new();
        for (peer, conn) in conns {
            let Ok((info, _)) = sockets.get_realtime_connection_status(conn, 0) else {
                continue;
            };
            let conn_info = sockets.get_connection_info(conn).ok();
            let relays_only = self.relays_only(*peer, conn);
            // A failed read is not a new route.
            let route = match conn_info.as_ref() {
                Some(i) => (i.is_relayed() || relays_only, i.relay_pop(), i.remote_pop()),
                None => self.route.get(peer).copied().unwrap_or((false, 0, 0)),
            };
            relayed |= route.0;
            if self.set_route(*peer, route).is_some_and(|was| (was.0, was.1) != (route.0, route.1)) {
                relay_changed = true;
            }
            if let Some(queue) = self.queue_ms(*peer) {
                excess_ms = excess_ms.max(queue);
            }
            // Local quality is our RECEIVE loss, for the display average only; we drive our SEND
            // rate, whose loss shows as REMOTE (peer-received) quality - that is what feeds the controller.
            let raw = info.connection_quality_local();
            if raw >= 0.0 {
                self.last_quality.insert(*peer, raw);
            }
            let raw_remote = info.connection_quality_remote();
            if raw_remote >= 0.0 {
                self.last_quality_remote.insert(*peer, raw_remote);
            }
            let (in_pps, in_bps, received) = self
                .in_rate
                .get(peer)
                .copied()
                .unwrap_or((info.in_packets_per_sec(), info.in_bytes_per_sec(), None));
            let out_now = |ring: &HashMap<PeerId, VecDeque<f32>>| ring.get(peer).and_then(|r| r.back().copied()).unwrap_or(0.0);
            // Idle links carry mostly keepalives whose sequence gaps read as ~50 % loss; judge only real flows.
            let flowing_in = in_pps >= LOSS_MIN_PPS;
            let flowing_out = out_now(&self.out_pps) >= LOSS_MIN_PPS;
            let received = if flowing_in { received } else { Some(1.0) };
            // Queued counts too: past a route that half-died GNS can stop sending at all, with
            // nothing in flight.
            let waiting = info.pending_reliable().max(0) + info.sent_unacked_reliable().max(0);
            let reliable = handed.get(peer).map_or(0, |h| h.reliable);
            let acked = reliable.saturating_sub(waiting as u64);
            let unacked_secs = self.unacked_secs(*peer, waiting, acked);
            // The peer's count of what arrives from us is the loss signal whenever it is fresh: GNS's
            // quality counts a reordered packet as lost (a jittery link reads as 80 % loss) and the
            // figure it relays back has sat at 97 % through 25 s of real loss. What it received is
            // of a moment about the report's age plus half a round trip ago, and is read against
            // our own send from that same moment.
            let fresh = reports.get(peer).filter(|(_, _, _, _, at)| at.elapsed() < REPORT_FRESH);
            // A peer that reports but is late is no evidence either way: the GNS figure counts
            // reordering as loss, so it is never a stand-in for a report.
            let judged_before = fresh.is_some_and(|(_, _, _, _, at)| self.judged.get(peer) == Some(at))
                || (fresh.is_none() && reports.contains_key(peer));
            if let Some((_, _, _, _, at)) = fresh {
                self.judged.insert(*peer, *at);
            }
            let back = fresh.map(|(_, _, _, _, at)| {
                (at.elapsed().as_millis() as usize + info.ping().max(0) as usize / 2) / 250
            });
            let sent_pps = self.out_pps.get(peer).and_then(|r| sample_ago(r, back?));
            let undelivered_secs = self.undelivered_secs(*peer, fresh.map(|(got, _, _, _, _)| *got), sent_pps);
            receiving.push(TransportEvent::Receiving {
                peer: *peer,
                packets_per_sec: in_pps as u32,
                bytes_per_sec: in_bps as u32,
                quality: received.unwrap_or(raw),
                out_packets_per_sec: out_now(&self.out_pps) as u32,
                unacked_secs,
                undelivered_secs,
            });
            let reported = if flowing_out { fresh.map(|(_, _, q, _, _)| *q).filter(|q| *q >= 0.0) } else { Some(1.0) };
            let held_remote = reported.unwrap_or_else(|| self.last_quality_remote.get(peer).copied().unwrap_or(1.0));
            if held_remote <= worst_remote {
                worst_remote = held_remote;
                repeat = judged_before;
                worst_out = out_now(&self.out_bps);
                let sent_bps = self.out_bps.get(peer).and_then(|r| sample_ago(r, back?));
                report = match (fresh.map(|(_, bps, _, _, _)| *bps as f32), sent_bps) {
                    (Some(got), Some(sent)) if sent > 0.0 => Some((sent, got, worst_out)),
                    _ => None,
                };
            }
            total_out += out_now(&self.out_bps);
            let held = (
                self.last_quality.get(peer).copied().unwrap_or(1.0),
                self.last_quality_remote.get(peer).copied().unwrap_or(1.0),
            );
            let (quality, quality_remote) = avg_quality(self.quality_samples.get(peer), held);
            let quality_remote = if flowing_out { quality_remote } else { 1.0 };
            // Shown loss is counted where it can be: GNS's own figure counts a reordered packet as
            // lost, so a jittery link reads as heavy loss there.
            let quality = received.unwrap_or(quality);
            let quality_remote = reported.unwrap_or(quality_remote);
            // Connection info (not realtime status) carries the relay POP and relayed flag.
            let relay_pop = conn_info.as_ref().map_or(0, |i| i.relay_pop());
            // A P2P link sits in the map before it reaches Connected; its route isn't settled, so
            // report "connecting" rather than a bogus "direct".
            let connecting = !matches!(
                conn_info.as_ref().and_then(|i| i.state().ok()),
                Some(NetworkingConnectionState::Connected)
            );
            let report = LinkStats {
                peer: *peer,
                ping_ms: info.ping(),
                jitter_ms: jitter_ms(self.ping_samples.get(peer)),
                quality,
                quality_remote,
                out_bytes_per_sec: info.out_bytes_per_sec(),
                in_bytes_per_sec: info.in_bytes_per_sec(),
                send_rate_bytes_per_sec: info.send_rate_bytes_per_sec(),
                pending_reliable: info.pending_reliable(),
                pending_unreliable: info.pending_unreliable(),
                target_rate_bytes_per_sec: display_rate,
                connecting,
                relayed: route.0,
                relay_location: pop_location(relay_pop),
                relay_ping_ms: ping_to_pop(relay_pop),
                relay_pop,
                remote_pop: conn_info.as_ref().map_or(0, |i| i.remote_pop()),
                dgram_drops: drops.get(peer).copied().unwrap_or(0),
                frame_drops: frame_drops.get(peer).copied().unwrap_or(0),
            };
            self.latest.insert(*peer, report.clone());
            if self.reported.get(peer).is_none_or(|last| moved(last, &report)) {
                self.reported.insert(*peer, report.clone());
                stats.push(report);
            }
        }
        Measured { worst_remote, relayed, total_out, backlogged, worst_out, excess_ms, report, repeat, relay_changed, receiving, stats }
    }

    /// One line per link for a snapshot.
    pub(crate) fn describe(&self) -> String {
        let mut links: Vec<&LinkStats> = self.latest.values().collect();
        links.sort_by_key(|l| l.peer);
        links.iter().map(|l| link_line(l)).collect()
    }

    /// Each peer's typical ping, ms: the median of the recent samples.
    pub(crate) fn pings(&self) -> HashMap<PeerId, i32> {
        self.ping_samples.iter().filter_map(|(peer, ring)| Some((*peer, median_ping(Some(ring))? as i32))).collect()
    }

    /// Counts while data waits (queued or in flight) and the acknowledged total stands still. A
    /// count of what waits alone would also climb under a healthy upload that speeds up.
    fn unacked_secs(&mut self, peer: PeerId, waiting: i32, acked: u64) -> u32 {
        if waiting <= 0 {
            self.unacked.remove(&peer);
            return 0;
        }
        let now = Instant::now();
        let entry = self.unacked.entry(peer).or_insert((now, acked, false));
        if acked > entry.1 {
            *entry = (now, acked, false);
        }
        let secs = entry.0.elapsed().as_secs() as u32;
        if secs >= UNACKED_LOG_SECS && !entry.2 {
            entry.2 = true;
            eprintln!("porthole: {peer} has acknowledged none of our data for {secs} s ({waiting} bytes waiting)");
        }
        secs
    }

    fn undelivered_secs(&mut self, peer: PeerId, got_pps: Option<u32>, sent_pps: Option<f32>) -> u32 {
        let starved = matches!((got_pps, sent_pps), (Some(got), Some(sent)) if sent >= LOSS_MIN_PPS && (got as f32) * 4.0 < sent);
        if !starved {
            self.undelivered.remove(&peer);
            return 0;
        }
        let entry = self.undelivered.entry(peer).or_insert((Instant::now(), false));
        let secs = entry.0.elapsed().as_secs() as u32;
        if secs >= UNACKED_LOG_SECS && !entry.1 {
            entry.1 = true;
            eprintln!(
                "porthole: {peer} has received under a quarter of what we send for {secs} s ({} of {} packets/s)",
                got_pps.unwrap_or(0),
                sent_pps.unwrap_or(0.0) as u32
            );
        }
        secs
    }

    /// -1 is "not measured yet"; 0 is a real ping on a LAN, and the base the delay signal needs there.
    fn note_ping(&mut self, peer: PeerId, ping: i32) {
        if ping < 0 {
            return;
        }
        let ring = self.ping_samples.entry(peer).or_default();
        ring.push_back(ping);
        while ring.len() > 16 {
            ring.pop_front();
        }
        if let Some(route) = self.route.get(&peer) {
            let base = self.base_ping.entry((peer, *route)).or_insert(ping as f32);
            *base = (*base * BASE_PING_CREEP).min(ping as f32);
        }
    }

    /// Whether the link was dialled with the direct route off, read once per connection handle.
    fn relays_only(&mut self, peer: PeerId, conn: &NetConnection) -> bool {
        let handle = conn.raw_handle();
        match self.relays_only.get(&peer) {
            Some(&(seen, only)) if seen == handle => only,
            _ => {
                let only = crate::transport::relays_only(conn);
                self.relays_only.insert(peer, (handle, only));
                only
            }
        }
    }

    /// The previous route, when it differs; its pings say nothing about this one.
    fn set_route(&mut self, peer: PeerId, route: Route) -> Option<Route> {
        let was = self.route.insert(peer, route).filter(|was| *was != route)?;
        self.ping_samples.remove(&peer);
        Some(was)
    }

    /// The base is the lowest ping seen, a lucky sample on a jittery link: a queue is only what the
    /// median sits above it by more than the jitter can explain, and only while the latest ping
    /// agrees, since the median outlives a drained queue by seconds. The jitter here is the step
    /// from one ping to the next: a growing queue raises every sample a little, so the spread of
    /// the window would read its own growth as jitter and hide it.
    fn queue_ms(&self, peer: PeerId) -> Option<f32> {
        let samples = self.ping_samples.get(&peer)?;
        let base = self.base_ping.get(&(peer, *self.route.get(&peer)?))?;
        let now = median_ping(Some(samples))?.min(*samples.back()? as f32);
        Some(now - base - JITTER_SLACK * mean_step_ms(samples))
    }

    /// Nothing measured on the old connection applies.
    pub(crate) fn forget(&mut self, peer: PeerId) {
        self.unacked.remove(&peer);
        self.undelivered.remove(&peer);
        self.own_out.remove(&peer);
        self.base_ping.retain(|(p, _), _| *p != peer);
        self.out_pps.remove(&peer);
        self.out_bps.remove(&peer);
        self.counts.remove(&peer);
        self.in_rate.remove(&peer);
        self.route.remove(&peer);
        self.ping_samples.remove(&peer);
        self.quality_samples.remove(&peer);
        self.last_quality.remove(&peer);
        self.last_quality_remote.remove(&peer);
        self.queued.remove(&peer);
    }

    pub(crate) fn clear(&mut self) {
        self.unacked.clear();
        self.undelivered.clear();
        self.own_out.clear();
        self.base_ping.clear();
        self.out_pps.clear();
        self.out_bps.clear();
        self.counts.clear();
        self.in_rate.clear();
        self.route.clear();
        self.ping_samples.clear();
        self.quality_samples.clear();
        self.last_quality.clear();
        self.last_quality_remote.clear();
        self.reported.clear();
        self.latest.clear();
    }
}

/// Whether a link changed enough to show: the route, a ping step of 3ms or 10%, a loss step of half a
/// percent, or a rate step of 10% (at least 1 KB/s, so an idle link does not report every byte).
fn link_line(l: &LinkStats) -> String {
    let route = match (l.connecting, l.relayed) {
        (true, _) => "connecting".to_owned(),
        (false, false) => "direct".to_owned(),
        (false, true) => format!("relay {} ({} ms to it)", l.relay_location.as_deref().unwrap_or("?"), l.relay_ping_ms),
    };
    format!(
        "{}: {route}, ping {} ms, jitter {:.0} ms, received {:.1}% here and {:.1}% there, out {:.0} and in {:.0} B/s, \
         rate {} of {} B/s, waiting {} reliable and {} other bytes, refused {} datagrams and {} frames\n",
        l.peer,
        l.ping_ms,
        l.jitter_ms,
        l.quality * 100.0,
        l.quality_remote * 100.0,
        l.out_bytes_per_sec,
        l.in_bytes_per_sec,
        l.send_rate_bytes_per_sec,
        l.target_rate_bytes_per_sec,
        l.pending_reliable,
        l.pending_unreliable,
        l.dgram_drops,
        l.frame_drops,
    )
}

fn moved(last: &LinkStats, next: &LinkStats) -> bool {
    let rate = |a: f32, b: f32| (a - b).abs() >= (a.max(b) * 0.1).max(1024.0);
    let irate = |a: i32, b: i32| rate(a as f32, b as f32);
    last.connecting != next.connecting
        || last.relayed != next.relayed
        || last.relay_pop != next.relay_pop
        || last.remote_pop != next.remote_pop
        || last.relay_location != next.relay_location
        || (last.ping_ms - next.ping_ms).abs() >= (last.ping_ms / 10).max(3)
        || (last.jitter_ms - next.jitter_ms).abs() >= 1.5
        || (last.quality - next.quality).abs() >= 0.005
        || (last.quality_remote - next.quality_remote).abs() >= 0.005
        || rate(last.out_bytes_per_sec, next.out_bytes_per_sec)
        || rate(last.in_bytes_per_sec, next.in_bytes_per_sec)
        || irate(last.send_rate_bytes_per_sec, next.send_rate_bytes_per_sec)
        || irate(last.target_rate_bytes_per_sec, next.target_rate_bytes_per_sec)
        || irate(last.pending_reliable, next.pending_reliable)
}

/// Averages a peer's recent samples for the DISPLAYED loss (smooths a brief spike); skips -1,
/// falls back to `held` per direction. Never fed to the rate controller, which needs the prompt instant.
fn avg_quality(ring: Option<&VecDeque<(f32, f32)>>, held: (f32, f32)) -> (f32, f32) {
    let Some(ring) = ring else { return held };
    let (mut ls, mut lc, mut rs, mut rc) = (0.0f32, 0u32, 0.0f32, 0u32);
    for &(l, r) in ring {
        if l >= 0.0 {
            ls += l;
            lc += 1;
        }
        if r >= 0.0 {
            rs += r;
            rc += 1;
        }
    }
    let local = if lc > 0 { ls / lc as f32 } else { held.0 };
    let remote = if rc > 0 { rs / rc as f32 } else { held.1 };
    (local, remote)
}

/// The end-to-end totals of the library's text dump (its first "Lifetime stats" block; the relay
/// hop has one of its own further down). The sequence and drop lines are left out while nothing
/// sequenced has arrived.
fn parse_totals(text: &str) -> Option<Totals> {
    let num = |tok: Option<&str>| tok?.replace(',', "").parse::<u64>().ok();
    let mut totals = [None, None, None, None, Some(0), Some(0)];
    for line in text[text.find("Lifetime stats:")?..].lines().skip(1).take(8) {
        let Some((key, rest)) = line.split_once(':') else { continue };
        let mut words = rest.split_whitespace();
        match key.trim() {
            "Sent" => (totals[0], totals[1]) = (num(words.next()), num(words.nth(1))),
            "Recv" => (totals[2], totals[3]) = (num(words.next()), num(words.nth(1))),
            "Recv w seq" => totals[4] = num(words.next()),
            "Dropped" => totals[5] = num(words.next()),
            _ => {}
        }
    }
    let mut out = [0; 6];
    for (slot, total) in out.iter_mut().zip(totals) {
        *slot = total?;
    }
    Some(out)
}

const LOSS_MIN_PPS: f32 = 25.0;

/// The fraction of sequenced packets that arrived, over the window or however much further
/// back it takes to see MIN_LOSS_PACKETS of them.
fn received_fraction(counts: &VecDeque<(Instant, Totals)>) -> Option<f32> {
    let newest = counts.len().checked_sub(1)?;
    let to = counts[newest].1;
    (RATE_WINDOW..=newest).find_map(|back| {
        let from = counts[newest - back].1;
        let seq = to[4].saturating_sub(from[4]) as f32;
        let dropped = to[5].saturating_sub(from[5]) as f32;
        (seq + dropped >= MIN_LOSS_PACKETS).then(|| seq / (seq + dropped))
    })
}

/// Our send rate over the ring: what went to the connection less what it still holds, at the
/// packets per byte of what we handed.
fn own_rates(ring: &VecDeque<(Instant, u64, u64, i32)>) -> (f32, f32) {
    let (Some(&(then, bytes_then, packets_then, held_then)), Some(&(now, bytes_now, packets_now, held_now))) = (ring.front(), ring.back()) else {
        return (0.0, 0.0);
    };
    let secs = now.duration_since(then).as_secs_f32();
    let handed = bytes_now.saturating_sub(bytes_then) as f32;
    if secs <= 0.0 || handed <= 0.0 {
        return (0.0, 0.0);
    }
    let left = (handed - (held_now - held_then) as f32).clamp(0.0, handed + held_then.max(0) as f32);
    let packets = packets_now.saturating_sub(packets_then) as f32 * left / handed;
    (packets / secs, left / secs)
}

/// Each total's rate per second over the last RATE_WINDOW samples.
fn window_rates(counts: &VecDeque<(Instant, Totals)>) -> Option<[f32; 6]> {
    let (then, from) = *counts.get(counts.len().checked_sub(RATE_WINDOW + 1)?)?;
    let (now, to) = *counts.back()?;
    let secs = now.duration_since(then).as_secs_f32();
    (secs > 0.0).then(|| std::array::from_fn(|i| to[i].saturating_sub(from[i]) as f32 / secs))
}

/// The sample `back` places before the newest; the oldest kept when the ring is shorter.
fn sample_ago(ring: &VecDeque<f32>, back: usize) -> Option<f32> {
    let newest = ring.len().checked_sub(1)?;
    ring.get(newest.saturating_sub(back)).copied()
}

/// Relayed, relay POP, remote POP.
type Route = (bool, u32, u32);

/// The middle of the ring (about four seconds), so a jitter spike is not read as queueing.
fn median_ping(ring: Option<&VecDeque<i32>>) -> Option<f32> {
    let mut pings: Vec<i32> = ring?.iter().copied().collect();
    if pings.len() < 4 {
        return None;
    }
    pings.sort_unstable();
    Some(pings[pings.len() / 2] as f32)
}

fn mean_step_ms(samples: &VecDeque<i32>) -> f32 {
    if samples.len() < 2 {
        return 0.0;
    }
    let steps: i32 = samples.iter().zip(samples.iter().skip(1)).map(|(a, b)| (b - a).abs()).sum();
    steps as f32 / (samples.len() - 1) as f32
}

fn jitter_ms(samples: Option<&VecDeque<i32>>) -> f32 {
    let Some(samples) = samples else { return 0.0 };
    if samples.len() < 2 {
        return 0.0;
    }
    let n = samples.len() as f32;
    let mean = samples.iter().map(|&p| p as f32).sum::<f32>() / n;
    let variance = samples.iter().map(|&p| (p as f32 - mean).powi(2)).sum::<f32>() / n;
    variance.sqrt()
}

#[cfg(test)]
mod tests {
    #[test]
    fn data_nobody_acknowledges_counts_up_and_an_ack_resets_it() {
        let mut m = LinkMeter::new();
        assert_eq!(m.unacked_secs(1, 0, 0), 0);
        assert_eq!(m.unacked_secs(1, 500, 1000), 0);
        m.unacked.get_mut(&1).unwrap().0 -= Duration::from_secs(12);
        assert_eq!(m.unacked_secs(1, 900, 1000), 12, "more waiting, none acknowledged");
        assert_eq!(m.unacked_secs(1, 1400, 1100), 0, "more waiting, but acks came");
        m.unacked.get_mut(&1).unwrap().0 -= Duration::from_secs(12);
        assert_eq!(m.unacked_secs(1, 400, 1050), 12, "a lower reading is no progress");
        assert_eq!(m.unacked_secs(1, 0, 1050), 0);
        assert!(m.unacked.is_empty());
    }

    #[test]
    fn our_own_send_rate_leaves_out_what_the_connection_still_holds() {
        let t0 = Instant::now();
        let ring = |held_now: i32| VecDeque::from([(t0, 0, 0, 0), (t0 + Duration::from_secs(1), 1_200_000, 1000, held_now)]);
        assert_eq!(own_rates(&ring(0)), (1000.0, 1_200_000.0));
        assert_eq!(own_rates(&ring(600_000)), (500.0, 600_000.0), "half of it still queued");
        let drained = VecDeque::from([(t0, 0, 0, 600_000), (t0 + Duration::from_secs(1), 1_200_000, 1000, 0)]);
        assert_eq!(own_rates(&drained), (1500.0, 1_800_000.0), "the queue emptied too");
        assert_eq!(own_rates(&VecDeque::from([(t0, 5, 1, 0)])), (0.0, 0.0));
    }

    #[test]
    fn a_peer_that_gets_little_of_what_we_send_counts_up() {
        let mut m = LinkMeter::new();
        assert_eq!(m.undelivered_secs(1, Some(3), Some(300.0)), 0);
        m.undelivered.get_mut(&1).unwrap().0 -= Duration::from_secs(11);
        assert_eq!(m.undelivered_secs(1, Some(5), Some(300.0)), 11, "keepalives arrive, data does not");
        assert_eq!(m.undelivered_secs(1, Some(150), Some(300.0)), 0, "half arrives: loss, not a dead route");
        assert_eq!(m.undelivered_secs(1, Some(0), Some(10.0)), 0, "we send too little to judge");
        assert_eq!(m.undelivered_secs(1, None, Some(300.0)), 0, "no fresh report");
        assert!(m.undelivered.is_empty());
    }

    use super::*;

    #[test]
    fn a_report_is_read_against_the_rate_of_its_own_moment() {
        let ring: VecDeque<f32> = [100.0, 200.0, 300.0, 400.0].into();
        assert_eq!(sample_ago(&ring, 0), Some(400.0));
        assert_eq!(sample_ago(&ring, 2), Some(200.0));
        assert_eq!(sample_ago(&ring, 9), Some(100.0), "older than the ring: its oldest");
        assert_eq!(sample_ago(&VecDeque::new(), 0), None);
    }

    #[test]
    fn the_dump_gives_the_end_to_end_totals() {
        let text = "End-to-end connection: connected\n    Lifetime stats:\n        Totals\n            Sent:      1,009 pkts         746,331 bytes\n            Recv:          9 pkts           1,117 bytes\n            Recv w seq:          8 pkts\n            Dropped   :          1 pkts  11.11%\n            OutOfOrder:          0 pkts   0.00%\n        Ping histogram: (7 total samples)\nPrimary router: sto#2\n    Lifetime stats:\n        Totals\n            Sent:         99 pkts             827 bytes\n";
        assert_eq!(parse_totals(text), Some([1009, 746_331, 9, 1117, 8, 1]));
        let quiet = "    Lifetime stats:\n        Totals\n            Sent:          9 pkts             746 bytes\n            Recv:          0 pkts               0 bytes\n        Ping histogram\n";
        assert_eq!(parse_totals(quiet), Some([9, 746, 0, 0, 0, 0]));
        assert_eq!(parse_totals("Router network: Attempting\n"), None);
    }

    #[test]
    fn loss_at_a_trickle_is_read_over_enough_packets() {
        let now = Instant::now();
        // Five packets a sample, one of them dropped in each of the last three samples.
        let ring: VecDeque<(Instant, Totals)> =
            (0..40u64).map(|i| (now, [0, 0, 0, 0, i * 5 - i.saturating_sub(36), i.saturating_sub(36)])).collect();
        // The window holds sixty packets, three of them dropped.
        assert!((received_fraction(&ring).unwrap() - 57.0 / 60.0).abs() < 0.001);
        // One packet a sample: the window is too few, the ring's thirty-nine are too.
        let quiet: VecDeque<(Instant, Totals)> = (0..40u64).map(|i| (now, [0, 0, 0, 0, i, 0])).collect();
        assert_eq!(received_fraction(&quiet), None);
        // Two a sample with none lost: the window's twenty-four are too few, going further back is enough.
        let slow: VecDeque<(Instant, Totals)> = (0..40u64).map(|i| (now, [0, 0, 0, 0, i * 2, 0])).collect();
        assert_eq!(received_fraction(&slow), Some(1.0));
    }

    #[test]
    fn a_route_steam_moves_away_from_and_back_keeps_its_base() {
        let mut m = LinkMeter::new();
        let (direct, relay) = ((false, 0, 7), (true, 3, 7));
        m.set_route(1, direct);
        for _ in 0..8 {
            m.note_ping(1, 0);
        }
        assert_eq!(m.queue_ms(1), Some(0.0));
        m.set_route(1, relay);
        for _ in 0..8 {
            m.note_ping(1, 400);
        }
        m.set_route(1, direct);
        for _ in 0..8 {
            m.note_ping(1, 400);
        }
        assert_eq!(m.queue_ms(1), Some(400.0), "the queue on the direct route, read against its own base");
        m.forget(1);
        assert!(m.base_ping.is_empty());
    }

    fn queue_after(pings: &[i32]) -> f32 {
        let mut m = LinkMeter::new();
        m.set_route(1, (true, 3, 7));
        for &p in pings {
            m.note_ping(1, p);
        }
        m.queue_ms(1).unwrap()
    }

    #[test]
    fn a_queue_shows_while_it_grows() {
        // A quarter over a slow uplink: about 60 ms more queue every sample.
        let mut pings = vec![60; 4];
        pings.extend((1..=12).map(|i| 60 + 60 * i));
        assert!(queue_after(&pings) > 60.0, "hidden: {}", queue_after(&pings));
    }

    #[test]
    fn a_drained_queue_stops_counting_at_once() {
        let mut pings = vec![60; 2];
        pings.extend([460; 12]);
        pings.extend([62, 60]);
        assert!(queue_after(&pings) <= 0.0, "still read: {}", queue_after(&pings));
    }

    #[test]
    fn relay_jitter_is_not_a_queue() {
        let pings: Vec<i32> = (0..16).map(|i| if i % 2 == 0 { 60 } else { 140 + (i % 3) * 10 }).collect();
        assert!(queue_after(&pings) <= 0.0, "read as queue: {}", queue_after(&pings));
        let spikes: Vec<i32> = (0..16).map(|i| if i % 4 == 3 { 300 } else { 60 + i % 2 * 5 }).collect();
        assert!(queue_after(&spikes) <= 0.0, "spikes read as queue: {}", queue_after(&spikes));
    }

    #[test]
    fn a_lan_ping_of_zero_counts() {
        let lan: VecDeque<i32> = [0, 0, 0, 1].into();
        assert_eq!(median_ping(Some(&lan)), Some(0.0));
    }

    #[test]
    fn jitter_is_the_spread_of_recent_pings() {
        assert_eq!(jitter_ms(None), 0.0);
        let steady: VecDeque<i32> = [20, 20, 20].into();
        assert_eq!(jitter_ms(Some(&steady)), 0.0);
        let wobbly: VecDeque<i32> = [10, 30].into();
        assert_eq!(jitter_ms(Some(&wobbly)), 10.0);
    }

    #[test]
    fn a_snapshot_line_tells_the_route_and_the_waiting_bytes() {
        let line = link_line(&LinkStats { relayed: true, relay_location: Some("fra".into()), relay_ping_ms: 12, pending_reliable: 4096, ..steady() });
        assert!(line.contains("relay fra (12 ms to it)") && line.contains("waiting 4096 reliable"), "{line}");
        assert!(link_line(&LinkStats { relayed: false, ..steady() }).contains(": direct, ping"));
        assert!(link_line(&LinkStats { connecting: true, ..steady() }).contains(": connecting, "));
    }

    fn steady() -> LinkStats {
        LinkStats {
            peer: 1,
            ping_ms: 27,
            jitter_ms: 2.0,
            quality: 1.0,
            quality_remote: 1.0,
            out_bytes_per_sec: 50_000.0,
            in_bytes_per_sec: 0.0,
            send_rate_bytes_per_sec: 1_000_000,
            pending_reliable: 0,
            target_rate_bytes_per_sec: 1_000_000,
            connecting: false,
            relayed: false,
            relay_location: None,
            relay_ping_ms: 0,
            relay_pop: 0,
            remote_pop: 0,
            dgram_drops: 0,
            frame_drops: 0,
            pending_unreliable: 0,
        }
    }

    #[test]
    fn a_report_goes_out_only_when_the_link_moved() {
        let last = steady();
        assert!(!moved(&last, &steady()));
        assert!(!moved(&last, &LinkStats { ping_ms: 29, ..steady() }));
        assert!(moved(&last, &LinkStats { ping_ms: 31, ..steady() }));
        assert!(!moved(&last, &LinkStats { out_bytes_per_sec: 53_000.0, ..steady() }));
        assert!(moved(&last, &LinkStats { out_bytes_per_sec: 0.0, ..steady() }));
        assert!(!moved(&last, &LinkStats { in_bytes_per_sec: 800.0, ..steady() }));
        assert!(moved(&last, &LinkStats { quality: 0.99, ..steady() }));
        assert!(moved(&last, &LinkStats { relayed: true, ..steady() }));
        assert!(moved(&last, &LinkStats { connecting: true, ..steady() }));
    }

    #[test]
    fn averages_skip_unknown_samples_and_fall_back_to_the_held_value() {
        let ring: VecDeque<(f32, f32)> = [(1.0, -1.0), (0.5, -1.0)].into();
        assert_eq!(avg_quality(Some(&ring), (0.2, 0.9)), (0.75, 0.9));
        assert_eq!(avg_quality(None, (0.2, 0.9)), (0.2, 0.9));
    }
}
