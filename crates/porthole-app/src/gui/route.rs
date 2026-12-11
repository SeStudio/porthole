//! The hop-by-hop path from this machine to a member, built from the links everyone reported
//! (see `Message::Graph`). Links are direct or through Steam relays. A member is reached through
//! the host, unless it is the host; the host itself may sit behind a member that relays for us.

use std::collections::HashMap;

use porthole_core::protocol::Link;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub member: u64,
    /// Steam relay clusters crossed, as POP ids; empty for a direct link.
    pub pops: Vec<u32>,
    pub ms: Option<u16>,
    pub unknown: bool,
    /// Set when only our own link knows it went through a relay.
    pub relay: Option<String>,
}

impl Hop {
    pub fn relayed(&self) -> bool {
        !self.pops.is_empty() || self.relay.is_some()
    }

    pub fn places(&self) -> Vec<String> {
        if self.pops.is_empty() {
            return self.relay.iter().cloned().collect();
        }
        self.pops
            .iter()
            .map(|pop| porthole_steam::transport::pop_location(*pop).unwrap_or_else(|| porthole_steam::transport::pop_code(*pop)))
            .collect()
    }
}

fn link(graph: &[(u64, Link)], a: u64, b: u64) -> Option<(u64, Link)> {
    graph
        .iter()
        .find(|(from, l)| *from == a && l.peer == b)
        .or_else(|| graph.iter().find(|(from, l)| *from == b && l.peer == a))
        .copied()
}

fn hop(graph: &[(u64, Link)], from: u64, to: u64) -> Hop {
    match link(graph, from, to) {
        Some((owner, l)) => {
            let mut pops = Vec::new();
            if l.relayed {
                // Keep pops in from->to order: the owner's cluster is the near one, so swap when the owner is the far end.
                let (near, far) = if owner == from { (l.pop, l.remote_pop) } else { (l.remote_pop, l.pop) };
                if near != 0 {
                    pops.push(near);
                }
                if far != 0 && far != near {
                    pops.push(far);
                }
            }
            Hop { member: to, pops, ms: Some(l.ms), unknown: false, relay: None }
        }
        None => Hop { member: to, pops: Vec::new(), ms: None, unknown: true, relay: None },
    }
}

/// As the link's owner reported it.
pub fn link_ms(graph: &[(u64, Link)], a: u64, b: u64) -> Option<u16> {
    link(graph, a, b).map(|(_, l)| l.ms)
}

fn relay_for(graph: &[(u64, Link)], host: u64, member: u64) -> Option<u64> {
    if link(graph, host, member).is_some() {
        return None;
    }
    graph.iter().find(|(from, l)| l.peer == member && *from != host).map(|(from, _)| *from)
}

/// Hops from `me` to `target`. `via` maps a peer to the member we reach it through, when not direct.
pub fn route(graph: &[(u64, Link)], me: u64, host: u64, via: &HashMap<u64, u64>, target: u64) -> Vec<Hop> {
    let mut hops = Vec::new();
    if target == me {
        return hops;
    }
    let mut at = me;
    if me != host {
        if let Some(relay) = via.get(&host).copied().filter(|r| *r != me) {
            hops.push(hop(graph, at, relay));
            at = relay;
            if target == relay {
                return hops;
            }
        }
        hops.push(hop(graph, at, host));
        at = host;
        if target == host {
            return hops;
        }
    }
    if let Some(relay) = relay_for(graph, host, target).filter(|r| *r != me) {
        hops.push(hop(graph, at, relay));
        at = relay;
    }
    hops.push(hop(graph, at, target));
    hops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(peer: u64, relayed: bool, pop: u32, remote: u32, ms: u16) -> Link {
        Link { peer, relayed, pop, remote_pop: remote, ms }
    }

    #[test]
    fn routes_follow_the_graph() {
        const STO: u32 = 1;
        const HAM: u32 = 2;
        let (host, me, relay, other, guest) = (1, 2, 3, 4, 5);
        // me -> relay (via Stockholm/Hamburg) -> host; host -> other direct; guest hangs off other.
        let graph = vec![
            (me, l(relay, true, STO, HAM, 30)),
            (relay, l(host, false, 0, 0, 12)),
            (relay, l(me, true, HAM, STO, 31)),
            (host, l(other, false, 0, 0, 9)),
            (other, l(guest, true, HAM, 0, 40)),
        ];
        let via: HashMap<u64, u64> = [(host, relay)].into();
        let to_host = route(&graph, me, host, &via, host);
        assert_eq!(to_host.iter().map(|h| h.member).collect::<Vec<_>>(), [relay, host]);
        assert_eq!(to_host[0].pops, [STO, HAM]);
        assert_eq!((to_host[1].pops.len(), to_host[1].ms), (0, Some(12)));

        let to_guest = route(&graph, me, host, &via, guest);
        assert_eq!(to_guest.iter().map(|h| h.member).collect::<Vec<_>>(), [relay, host, other, guest]);
        assert_eq!(to_guest[3].pops, [HAM]);

        let host_view = route(&graph, host, host, &HashMap::new(), guest);
        assert_eq!(host_view.iter().map(|h| h.member).collect::<Vec<_>>(), [other, guest]);
        assert!(route(&graph, host, host, &HashMap::new(), host).is_empty());

        let fresh = route(&[], me, host, &HashMap::new(), host);
        assert!(fresh.len() == 1 && fresh[0].unknown);
        // Only the far side reported, so the pops read in reverse.
        let reversed = vec![(host, l(me, true, HAM, STO, 20))];
        assert_eq!(route(&reversed, me, host, &HashMap::new(), host)[0].pops, [STO, HAM]);
    }
}
