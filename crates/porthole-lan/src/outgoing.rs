//! Picks game announcements out of outgoing packets and holds copies against duplicates.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// Gives the game's own send on the virtual LAN time to show up before we copy.
pub(crate) const HOLD: Duration = Duration::from_millis(150);
/// Repeats within this are one announcement; a broadcast is also seen coming back.
const SAME_FOR: Duration = Duration::from_millis(300);

use crate::framer::SYSTEM_PORTS;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Announcement {
    pub dst: Ipv4Addr,
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: Vec<u8>,
}

/// The real network's subnet broadcast becomes 255.255.255.255 on the virtual LAN.
pub(crate) fn announcement(packet: &[u8], local: Ipv4Addr, mask: Ipv4Addr) -> Option<Announcement> {
    if packet.len() < 28 || packet[0] >> 4 != 4 || packet[9] != 17 {
        return None;
    }
    let header = usize::from(packet[0] & 0x0F) * 4;
    let total = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    // A fragment carries no whole datagram; announcements fit one packet.
    let fragmented = u16::from_be_bytes([packet[6], packet[7]]) & 0x3FFF != 0;
    if header < 20 || total < header + 8 || total > packet.len() || fragmented {
        return None;
    }
    let src = Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]);
    let dst = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
    if src != local {
        return None;
    }
    let subnet_broadcast = Ipv4Addr::from(u32::from(local) | !u32::from(mask));
    let dst = if dst == Ipv4Addr::BROADCAST || (dst == subnet_broadcast && mask != Ipv4Addr::BROADCAST) {
        Ipv4Addr::BROADCAST
    } else if dst.is_multicast() && !link_local_or_system_group(dst) {
        dst
    } else {
        return None;
    };
    let udp = &packet[header..total];
    let src_port = u16::from_be_bytes([udp[0], udp[1]]);
    let dst_port = u16::from_be_bytes([udp[2], udp[3]]);
    if SYSTEM_PORTS.contains(&dst_port) || SYSTEM_PORTS.contains(&src_port) {
        return None;
    }
    Some(Announcement { dst, src_port, dst_port, payload: udp[8..].to_vec() })
}

/// Requires a local socket match: others on the network can forge our address, not our sockets.
pub(crate) fn sent_by_a_program(src: Ipv4Addr, src_port: u16, sockets: &[(Ipv4Addr, u16, u32)], mut system: impl FnMut(u32) -> bool) -> bool {
    sockets
        .iter()
        .find(|(addr, port, _)| *port == src_port && (*addr == src || addr.is_unspecified()))
        .is_some_and(|(_, _, pid)| !system(*pid))
}

/// 224.0.0.x never leaves its link; 239.255.255.250 and .253 belong to the system.
pub(crate) fn link_local_or_system_group(group: Ipv4Addr) -> bool {
    let o = group.octets();
    (o[0] == 224 && o[1] == 0 && o[2] == 0) || [Ipv4Addr::new(239, 255, 255, 250), Ipv4Addr::new(239, 255, 255, 253)].contains(&group)
}

#[derive(Default)]
pub(crate) struct Hold {
    waiting: Vec<(Instant, Announcement)>,
    seen: HashMap<Announcement, Instant>,
}

impl Hold {
    pub(crate) fn on_lan(&mut self, a: Announcement, now: Instant) {
        self.waiting.retain(|(_, w)| *w != a);
        self.seen.insert(a, now);
    }

    pub(crate) fn elsewhere(&mut self, a: Announcement, now: Instant) {
        if self.seen.get(&a).is_some_and(|at| now.duration_since(*at) < SAME_FOR) || self.waiting.iter().any(|(_, w)| *w == a) {
            return;
        }
        self.waiting.push((now + HOLD, a));
    }

    pub(crate) fn due(&mut self, now: Instant) -> Vec<Announcement> {
        self.seen.retain(|_, at| now.duration_since(*at) < SAME_FOR);
        let (ready, wait): (Vec<_>, Vec<_>) = self.waiting.drain(..).partition(|(at, _)| *at <= now);
        self.waiting = wait;
        ready
            .into_iter()
            .map(|(_, a)| {
                self.seen.insert(a.clone(), now);
                a
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 174);
    const MASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);

    fn udp(src: Ipv4Addr, dst: Ipv4Addr, sport: u16, dport: u16, payload: &[u8]) -> Vec<u8> {
        let total = (28 + payload.len()) as u16;
        let mut p = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 1, 17, 0, 0];
        p[2..4].copy_from_slice(&total.to_be_bytes());
        p.extend_from_slice(&src.octets());
        p.extend_from_slice(&dst.octets());
        p.extend_from_slice(&sport.to_be_bytes());
        p.extend_from_slice(&dport.to_be_bytes());
        p.extend_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
        p.extend_from_slice(&[0, 0]);
        p.extend_from_slice(payload);
        p
    }

    #[test]
    fn a_games_multicast_and_broadcasts_are_announcements() {
        let mc = announcement(&udp(ME, Ipv4Addr::new(224, 0, 2, 60), 50000, 4445, b"[MOTD]w"), ME, MASK).unwrap();
        assert_eq!((mc.dst, mc.dst_port, &mc.payload[..]), (Ipv4Addr::new(224, 0, 2, 60), 4445, &b"[MOTD]w"[..]));
        let limited = announcement(&udp(ME, Ipv4Addr::BROADCAST, 6112, 6112, b"w3"), ME, MASK).unwrap();
        assert_eq!(limited.dst, Ipv4Addr::BROADCAST);
        let directed = announcement(&udp(ME, Ipv4Addr::new(192, 168, 1, 255), 50000, 27015, b"q"), ME, MASK).unwrap();
        assert_eq!(directed.dst, Ipv4Addr::BROADCAST, "the real network's broadcast is the LAN's");
    }

    #[test]
    fn the_systems_own_discovery_unicast_and_others_packets_are_not() {
        for (dst, port) in [
            (Ipv4Addr::new(224, 0, 0, 251), 5353),
            (Ipv4Addr::new(224, 0, 0, 252), 5355),
            (Ipv4Addr::new(239, 255, 255, 250), 1900),
            (Ipv4Addr::BROADCAST, 27036),
            (Ipv4Addr::new(192, 168, 1, 255), 137),
            (Ipv4Addr::new(192, 168, 1, 20), 4445),
        ] {
            assert_eq!(announcement(&udp(ME, dst, 50000, port, b"x"), ME, MASK), None, "{dst}:{port}");
        }
        let from_another_pc = udp(Ipv4Addr::new(192, 168, 1, 30), Ipv4Addr::new(224, 0, 2, 60), 50000, 4445, b"x");
        assert_eq!(announcement(&from_another_pc, ME, MASK), None);
        let mut fragment = udp(ME, Ipv4Addr::BROADCAST, 6112, 6112, b"x");
        fragment[6] = 0x20;
        assert_eq!(announcement(&fragment, ME, MASK), None);
    }

    #[test]
    fn only_a_programs_own_socket_counts_and_windows_own_programs_do_not() {
        let sockets = [(Ipv4Addr::UNSPECIFIED, 50000, 100), (ME, 6112, 200), (Ipv4Addr::UNSPECIFIED, 1901, 4)];
        let system = |pid: u32| pid == 4;
        assert!(sent_by_a_program(ME, 50000, &sockets, system), "a socket on every address");
        assert!(sent_by_a_program(ME, 6112, &sockets, system), "a socket on this address");
        assert!(!sent_by_a_program(ME, 40000, &sockets, system), "no such socket: forged");
        assert!(!sent_by_a_program(Ipv4Addr::new(10, 0, 0, 5), 6112, &sockets, system), "bound to another address");
        assert!(!sent_by_a_program(ME, 1901, &sockets, system), "Windows' own");
    }

    #[test]
    fn a_copy_waits_and_is_dropped_when_the_lan_had_it_or_it_repeats() {
        let a = announcement(&udp(ME, Ipv4Addr::new(224, 0, 2, 60), 50000, 4445, b"w"), ME, MASK).unwrap();
        let t = Instant::now();
        let mut hold = Hold::default();
        hold.elsewhere(a.clone(), t);
        assert!(hold.due(t + HOLD / 2).is_empty(), "still waiting");
        assert_eq!(hold.due(t + HOLD), vec![a.clone()]);
        hold.elsewhere(a.clone(), t + HOLD * 2);
        assert!(hold.due(t + HOLD * 4).is_empty());
        let later = t + SAME_FOR * 3;
        hold.elsewhere(a.clone(), later);
        hold.on_lan(a.clone(), later + HOLD / 3);
        assert!(hold.due(later + HOLD * 2).is_empty());
        let again = later + SAME_FOR * 3;
        hold.elsewhere(a.clone(), again);
        assert_eq!(hold.due(again + HOLD).len(), 1);
    }
}
