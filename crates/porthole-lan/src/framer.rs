//! An L3 member's Ethernet side: a tun hands over bare IP packets, but the other members are
//! Ethernet endpoints, so this wraps each packet in a frame from a MAC of our own, resolves
//! destinations with ARP, and answers ARP for our own address. A tap member sees a normal host.

use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

const ETH_IPV4: [u8; 2] = [0x08, 0x00];
const ETH_ARP: [u8; 2] = [0x08, 0x06];
const BROADCAST_MAC: [u8; 6] = [0xFF; 6];
/// How long packets wait for an answer, asking again every third of a second meanwhile: a
/// question or its answer lost on a lossy link costs that, not a whole second.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(2);
const ASK_INTERVAL: Duration = Duration::from_millis(300);
/// An address nobody answered for is left alone this long: a game probing the whole subnet
/// would otherwise keep every member busy with ARP.
const UNANSWERED_FOR: Duration = Duration::from_secs(5);
/// Packets kept per unresolved address; a burst past it loses its oldest.
const QUEUE_PER_ADDRESS: usize = 8;

/// Locally administered and unique per member, since the address is. A tap member's adapter
/// gets the same MAC, so a rejoin keeps the others' caches valid.
pub(crate) fn mac_for(ip: Ipv4Addr) -> [u8; 6] {
    let o = ip.octets();
    [0x02, 0x50, o[0], o[1], o[2], o[3]]
}

pub(crate) fn mac_text(mac: [u8; 6]) -> String {
    mac.map(|b| format!("{b:02x}")).join(":")
}

/// A gratuitous ARP: tells everyone which MAC the address lives at, asked of nobody.
pub(crate) fn announce(mac: [u8; 6], ip: Ipv4Addr) -> Vec<u8> {
    arp(mac, ip, 1, BROADCAST_MAC, [0; 6], ip)
}

struct Pending {
    packets: VecDeque<Vec<u8>>,
    since: Instant,
    asked: Instant,
}

pub struct Framer {
    mac: [u8; 6],
    ip: Ipv4Addr,
    mask: u32,
    broadcast: Ipv4Addr,
    /// A tun with no broadcast address (macOS utun) drops packets to the subnet's broadcast
    /// address; rewriting those to the limited broadcast keeps discovery working.
    rewrite_directed_broadcast: bool,
    neighbours: HashMap<Ipv4Addr, [u8; 6]>,
    waiting: HashMap<Ipv4Addr, Pending>,
    unanswered: HashMap<Ipv4Addr, Instant>,
}

impl Framer {
    pub fn new(ip: Ipv4Addr, prefix: u8, rewrite_directed_broadcast: bool) -> Framer {
        let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix.min(32)) };
        Framer {
            mac: mac_for(ip),
            ip,
            mask,
            broadcast: Ipv4Addr::from(u32::from(ip) | !mask),
            rewrite_directed_broadcast,
            neighbours: HashMap::new(),
            waiting: HashMap::new(),
            unanswered: HashMap::new(),
        }
    }

    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    pub fn announce(&self) -> Vec<u8> {
        announce(self.mac, self.ip)
    }

    /// A tun routes packets for its own address into itself (macOS), where no neighbour answers.
    pub fn to_self(&self, packet: &[u8]) -> bool {
        packet.len() >= 20 && packet[0] >> 4 == 4 && packet[16..20] == self.ip.octets()
    }

    pub fn wrap(&mut self, packet: &[u8]) -> Vec<Vec<u8>> {
        self.wrap_at(packet, Instant::now())
    }

    fn wrap_at(&mut self, packet: &[u8], now: Instant) -> Vec<Vec<u8>> {
        self.expire(now);
        if packet.len() < 20 || packet[0] >> 4 != 4 {
            return Vec::new();
        }
        let dst = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
        if dst == Ipv4Addr::BROADCAST || dst == self.broadcast {
            return vec![frame(BROADCAST_MAC, self.mac, ETH_IPV4, packet)];
        }
        if dst.is_multicast() {
            let o = dst.octets();
            return vec![frame([0x01, 0x00, 0x5E, o[1] & 0x7F, o[2], o[3]], self.mac, ETH_IPV4, packet)];
        }
        if !self.same_subnet(dst) {
            return Vec::new();
        }
        if let Some(mac) = self.neighbours.get(&dst) {
            return vec![frame(*mac, self.mac, ETH_IPV4, packet)];
        }
        if self.unanswered.contains_key(&dst) {
            return Vec::new();
        }
        match self.waiting.get_mut(&dst) {
            Some(pending) => {
                if pending.packets.len() == QUEUE_PER_ADDRESS {
                    pending.packets.pop_front();
                }
                pending.packets.push_back(packet.to_vec());
                if now.duration_since(pending.asked) < ASK_INTERVAL {
                    return Vec::new();
                }
                pending.asked = now;
            }
            None => {
                let packets = VecDeque::from([packet.to_vec()]);
                self.waiting.insert(dst, Pending { packets, since: now, asked: now });
            }
        }
        vec![self.arp(1, BROADCAST_MAC, [0; 6], dst)]
    }

    pub fn unwrap(&mut self, frame: &[u8]) -> (Option<Vec<u8>>, Vec<Vec<u8>>) {
        if frame.len() < 14 {
            return (None, Vec::new());
        }
        let mut src_mac = [0u8; 6];
        src_mac.copy_from_slice(&frame[6..12]);
        match [frame[12], frame[13]] {
            ETH_ARP => (None, self.on_arp(&frame[14..])),
            ETH_IPV4 => {
                let packet = &frame[14..];
                if packet.len() < 20 || packet[0] >> 4 != 4 {
                    return (None, Vec::new());
                }
                let src = Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]);
                let mut out = Vec::new();
                if self.same_subnet(src) && src != self.ip {
                    out.extend(self.learn(src, src_mac));
                }
                let mut packet = packet.to_vec();
                if !broadcast_to_self(&mut packet, self.ip, self.broadcast)
                    && self.rewrite_directed_broadcast
                    && packet[16..20] == self.broadcast.octets()
                {
                    to_limited_broadcast(&mut packet);
                }
                (Some(packet), out)
            }
            _ => (None, Vec::new()),
        }
    }

    fn on_arp(&mut self, arp: &[u8]) -> Vec<Vec<u8>> {
        // htype 1, ptype IPv4, hlen 6, plen 4, then op, sha, spa, tha, tpa.
        if arp.len() < 28 || arp[..6] != [0, 1, 8, 0, 6, 4] {
            return Vec::new();
        }
        let op = u16::from_be_bytes([arp[6], arp[7]]);
        let mut sha = [0u8; 6];
        sha.copy_from_slice(&arp[8..14]);
        let spa = Ipv4Addr::new(arp[14], arp[15], arp[16], arp[17]);
        let tpa = Ipv4Addr::new(arp[24], arp[25], arp[26], arp[27]);
        let mut out = Vec::new();
        if spa != Ipv4Addr::UNSPECIFIED && spa != self.ip && self.same_subnet(spa) {
            out.extend(self.learn(spa, sha));
        }
        if op == 1 && tpa == self.ip {
            out.push(self.arp(2, sha, sha, spa));
        }
        out
    }

    fn learn(&mut self, ip: Ipv4Addr, mac: [u8; 6]) -> Vec<Vec<u8>> {
        self.neighbours.insert(ip, mac);
        self.unanswered.remove(&ip);
        match self.waiting.remove(&ip) {
            Some(pending) => pending.packets.iter().map(|p| frame(mac, self.mac, ETH_IPV4, p)).collect(),
            None => Vec::new(),
        }
    }

    fn arp(&self, op: u16, to: [u8; 6], target_mac: [u8; 6], target_ip: Ipv4Addr) -> Vec<u8> {
        arp(self.mac, self.ip, op, to, target_mac, target_ip)
    }

    /// Questions due again for addresses still waiting, so a lost question or answer costs one
    /// interval rather than lasting until the next packet for that address.
    pub fn poll(&mut self, now: Instant) -> Vec<Vec<u8>> {
        self.expire(now);
        let mut due = Vec::new();
        for (ip, pending) in self.waiting.iter_mut() {
            if now.duration_since(pending.asked) >= ASK_INTERVAL {
                pending.asked = now;
                due.push(*ip);
            }
        }
        due.into_iter().map(|ip| self.arp(1, BROADCAST_MAC, [0; 6], ip)).collect()
    }

    fn same_subnet(&self, ip: Ipv4Addr) -> bool {
        (u32::from(ip) ^ u32::from(self.ip)) & self.mask == 0
    }

    fn expire(&mut self, now: Instant) {
        if !self.waiting.is_empty() {
            let unanswered = &mut self.unanswered;
            self.waiting.retain(|ip, pending| {
                let keep = now.duration_since(pending.since) < RESOLVE_TIMEOUT;
                if !keep {
                    unanswered.insert(*ip, now);
                }
                keep
            });
        }
        if !self.unanswered.is_empty() {
            self.unanswered.retain(|_, since| now.duration_since(*since) < UNANSWERED_FOR);
        }
    }
}

fn arp(mac: [u8; 6], ip: Ipv4Addr, op: u16, to: [u8; 6], target_mac: [u8; 6], target_ip: Ipv4Addr) -> Vec<u8> {
    let mut body = Vec::with_capacity(28);
    body.extend_from_slice(&[0, 1, 8, 0, 6, 4]);
    body.extend_from_slice(&op.to_be_bytes());
    body.extend_from_slice(&mac);
    body.extend_from_slice(&ip.octets());
    body.extend_from_slice(&target_mac);
    body.extend_from_slice(&target_ip.octets());
    frame(to, mac, ETH_ARP, &body)
}

fn frame(dst: [u8; 6], src: [u8; 6], ethertype: [u8; 2], payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(14 + payload.len());
    f.extend_from_slice(&dst);
    f.extend_from_slice(&src);
    f.extend_from_slice(&ethertype);
    f.extend_from_slice(payload);
    f
}

/// Rewrites the destination to 255.255.255.255 and fixes the checksums covering it: the IP
/// header's is recomputed; UDP's is optional over IPv4, so it is simply zeroed.
fn to_limited_broadcast(packet: &mut [u8]) {
    let header_len = ((packet[0] & 0x0F) as usize) * 4;
    if packet.len() < header_len || header_len < 20 {
        return;
    }
    packet[16..20].copy_from_slice(&[255; 4]);
    packet[10] = 0;
    packet[11] = 0;
    let sum = checksum(&packet[..header_len]);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    if packet[9] == 17 && packet.len() >= header_len + 8 {
        packet[header_len + 6] = 0;
        packet[header_len + 7] = 0;
    }
}

/// Linux and macOS give broadcasts only to 0.0.0.0-bound sockets; unicast also reaches LAN-bound ones.
pub(crate) fn broadcast_to_self(packet: &mut [u8], own: Ipv4Addr, subnet_broadcast: Ipv4Addr) -> bool {
    if packet.len() < 20 || packet[0] >> 4 != 4 || packet[9] != 17 {
        return false;
    }
    let header_len = ((packet[0] & 0x0F) as usize) * 4;
    if header_len < 20 || packet.len() < header_len {
        return false;
    }
    if packet[16..20] != [255; 4] && packet[16..20] != subnet_broadcast.octets() {
        return false;
    }
    packet[16..20].copy_from_slice(&own.octets());
    packet[10..12].copy_from_slice(&[0, 0]);
    let sum = checksum(&packet[..header_len]);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    // Only a first fragment carries the UDP header, whose checksum covered the old address.
    let first_fragment = u16::from_be_bytes([packet[6], packet[7]]) & 0x1FFF == 0;
    if first_fragment && packet.len() >= header_len + 8 {
        packet[header_len + 6..header_len + 8].copy_from_slice(&[0, 0]);
    }
    true
}

/// Java on macOS joins groups on Wi-Fi, never a utun, so a game group's packet also goes to us.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn multicast_copy_to_self(packet: &[u8], own: Ipv4Addr) -> Option<Vec<u8>> {
    if packet.len() < 28 || packet[0] >> 4 != 4 || packet[9] != 17 {
        return None;
    }
    let header_len = ((packet[0] & 0x0F) as usize) * 4;
    let group = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
    if header_len < 20 || packet.len() < header_len + 8 || !group.is_multicast() || crate::outgoing::link_local_or_system_group(group) {
        return None;
    }
    let mut copy = packet.to_vec();
    copy[16..20].copy_from_slice(&own.octets());
    copy[10..12].copy_from_slice(&[0, 0]);
    let sum = checksum(&copy[..header_len]);
    copy[10..12].copy_from_slice(&sum.to_be_bytes());
    if u16::from_be_bytes([copy[6], copy[7]]) & 0x1FFF == 0 {
        copy[header_len + 6..header_len + 8].copy_from_slice(&[0, 0]);
    }
    Some(copy)
}

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn broadcast_frame_to_self(frame: &mut [u8], mac: [u8; 6], own: Ipv4Addr, subnet_broadcast: Ipv4Addr) {
    if frame.len() >= 34 && frame[12..14] == ETH_IPV4 && broadcast_to_self(&mut frame[14..], own, subnet_broadcast) {
        frame[..6].copy_from_slice(&mac);
    }
}

/// UDP checksum left zero, which IPv4 allows.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn udp_frame(src_mac: [u8; 6], src: std::net::SocketAddrV4, dst: std::net::SocketAddrV4, payload: &[u8]) -> Vec<u8> {
    let udp_len = 8 + payload.len();
    let mut packet = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 1, 17, 0, 0];
    packet[2..4].copy_from_slice(&((20 + udp_len) as u16).to_be_bytes());
    packet.extend_from_slice(&src.ip().octets());
    packet.extend_from_slice(&dst.ip().octets());
    let sum = checksum(&packet);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    packet.extend_from_slice(&src.port().to_be_bytes());
    packet.extend_from_slice(&dst.port().to_be_bytes());
    packet.extend_from_slice(&(udp_len as u16).to_be_bytes());
    packet.extend_from_slice(&[0, 0]);
    packet.extend_from_slice(payload);
    let o = dst.ip().octets();
    let dst_mac = if dst.ip().is_multicast() { [0x01, 0x00, 0x5E, o[1] & 0x7F, o[2], o[3]] } else { BROADCAST_MAC };
    frame(dst_mac, src_mac, ETH_IPV4, &packet)
}

fn checksum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for pair in bytes.chunks(2) {
        let word = if pair.len() == 2 { u16::from_be_bytes([pair[0], pair[1]]) } else { (pair[0] as u16) << 8 };
        sum += word as u32;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// OS and app device discovery (DHCP, NetBIOS, KDE Connect, SSDP, mDNS, Dropbox, Syncthing, Steam,
/// Spotify): this PC's own network chatter, which is no game's and not the lobby's to hear.
pub(crate) const SYSTEM_PORTS: [u16; 14] = [67, 68, 137, 138, 1716, 1900, 3702, 5353, 5355, 6771, 17500, 21027, 27036, 57621];

/// The IPv4 packet in an Ethernet frame, sent again from `lan` to the limited broadcast: how a
/// broadcast this machine sent on its real network reaches the LAN (macOS discovery routing).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn rebroadcast(frame: &[u8], lan: Ipv4Addr) -> Option<Vec<u8>> {
    let ip = frame.get(14..)?;
    let header = usize::from(ip.first()? & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([*ip.get(2)?, *ip.get(3)?]));
    if header < 20 || total < header + 8 || total > ip.len() {
        return None;
    }
    let port = |at: usize| u16::from_be_bytes([ip[header + at], ip[header + at + 1]]);
    if SYSTEM_PORTS.contains(&port(0)) || SYSTEM_PORTS.contains(&port(2)) {
        return None;
    }
    let mut packet = ip[..total].to_vec();
    packet[12..16].copy_from_slice(&lan.octets());
    packet[16..20].copy_from_slice(&[255; 4]);
    packet[10..12].copy_from_slice(&[0, 0]);
    let sum = packet[..header].chunks(2).map(|w| u32::from(u16::from_be_bytes([w[0], w[1]]))).sum::<u32>();
    let sum = (sum & 0xffff) + (sum >> 16);
    let sum = !(((sum & 0xffff) + (sum >> 16)) as u16);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    // The UDP checksum covered the old addresses; zero means none, which IPv4 allows.
    packet[header + 6..header + 8].copy_from_slice(&[0, 0]);
    Some(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ipv4(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, proto, 0, 0];
        p.extend_from_slice(&src.octets());
        p.extend_from_slice(&dst.octets());
        let len = (p.len() + payload.len()) as u16;
        p[2..4].copy_from_slice(&len.to_be_bytes());
        let sum = checksum(&p);
        p[10..12].copy_from_slice(&sum.to_be_bytes());
        p.extend_from_slice(payload);
        p
    }

    const ME: Ipv4Addr = Ipv4Addr::new(10, 99, 0, 7);
    const PEER: Ipv4Addr = Ipv4Addr::new(10, 99, 0, 20);
    const PEER_MAC: [u8; 6] = [0x02, 1, 2, 3, 4, 5];

    fn arp_reply(f: &Framer) -> Vec<u8> {
        let mut reply = frame(f.mac(), PEER_MAC, ETH_ARP, &[0, 1, 8, 0, 6, 4, 0, 2]);
        reply.extend_from_slice(&PEER_MAC);
        reply.extend_from_slice(&PEER.octets());
        reply.extend_from_slice(&f.mac());
        reply.extend_from_slice(&ME.octets());
        reply
    }

    #[test]
    fn a_broadcast_is_sent_again_from_the_lan_address() {
        // Ethernet + IPv4 (20) + UDP (8) + 4 bytes, from 192.168.2.222 to 192.168.2.255.
        let mut frame = vec![0u8; 14];
        frame[12..14].copy_from_slice(&[0x08, 0x00]);
        let mut ip = vec![0x45, 0, 0, 32, 0, 0, 0, 0, 64, 17, 0, 0, 192, 168, 2, 222, 192, 168, 2, 255];
        ip.extend_from_slice(&[0x69, 0x87, 0x69, 0x87, 0, 12, 0xab, 0xcd, b'q', b'u', b'e', b'r']);
        frame.extend_from_slice(&ip);
        frame.extend_from_slice(&[0; 6]); // Ethernet padding, not part of the packet
        let out = rebroadcast(&frame, Ipv4Addr::new(10, 99, 0, 7)).unwrap();
        assert_eq!(out.len(), 32);
        assert_eq!((&out[12..16], &out[16..20]), (&[10, 99, 0, 7][..], &[255, 255, 255, 255][..]));
        let sum: u32 = out[..20].chunks(2).map(|w| u32::from(u16::from_be_bytes([w[0], w[1]]))).sum();
        assert_eq!(((sum & 0xffff) + (sum >> 16)) as u16, 0xffff, "header checksum valid");
        assert_eq!(&out[26..28], &[0, 0], "no UDP checksum");
        assert_eq!(&out[28..], b"quer");
        assert!(rebroadcast(&frame[..30], Ipv4Addr::new(10, 99, 0, 7)).is_none(), "cut short");
        let mut steam = frame.clone();
        steam[14 + 22..14 + 24].copy_from_slice(&27036u16.to_be_bytes());
        assert!(rebroadcast(&steam, Ipv4Addr::new(10, 99, 0, 7)).is_none(), "the Steam client's own discovery stays home");
    }

    #[test]
    fn packets_to_our_own_address_are_ours() {
        let f = Framer::new(Ipv4Addr::new(10, 99, 0, 7), 24, true);
        let mut packet = vec![0x45; 20];
        packet[16..20].copy_from_slice(&[10, 99, 0, 7]);
        assert!(f.to_self(&packet));
        packet[19] = 8;
        assert!(!f.to_self(&packet));
    }

    #[test]
    fn resolves_a_neighbour_before_sending_to_it() {
        let mut f = Framer::new(ME, 24, false);
        let packet = ipv4(ME, PEER, 17, b"hello");
        let out = f.wrap(&packet);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0][..6], BROADCAST_MAC);
        assert_eq!(out[0][12..14], ETH_ARP);
        assert_eq!(&out[0][14 + 24..14 + 28], &PEER.octets());
        let second = ipv4(ME, PEER, 17, b"again");
        assert!(f.wrap(&second).is_empty(), "queued behind the first, asked once");
        let (packet_in, out) = f.unwrap(&arp_reply(&f));
        assert!(packet_in.is_none());
        assert_eq!(out.len(), 2);
        assert_eq!(out[0][..6], PEER_MAC);
        assert_eq!(out[0][12..14], ETH_IPV4);
        assert_eq!(&out[0][14..], &packet[..]);
        assert_eq!(&out[1][14..], &second[..]);
        assert_eq!(f.wrap(&packet)[0][..6], PEER_MAC);
    }

    #[test]
    fn asks_again_every_third_of_a_second_then_rests_an_address_nobody_answers_for() {
        let mut f = Framer::new(ME, 24, false);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let packet = ipv4(ME, PEER, 17, b"x");
        assert_eq!(f.wrap_at(&packet, t0).len(), 1);
        assert!(f.wrap_at(&packet, at(200)).is_empty());
        assert_eq!(f.wrap_at(&packet, at(350)).len(), 1);
        assert!(f.wrap_at(&packet, at(2100)).is_empty(), "given up: dropped without asking");
        assert!(f.wrap_at(&packet, at(4000)).is_empty());
        assert_eq!(f.wrap_at(&packet, at(7200)).len(), 1, "rest over, asked again");
        let (_, out) = f.unwrap(&arp_reply(&f));
        assert_eq!(out.len(), 1);
        assert_eq!(f.wrap_at(&packet, at(7300))[0][..6], PEER_MAC);
    }

    #[test]
    fn asks_again_on_time_without_new_packets() {
        let mut f = Framer::new(ME, 24, false);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert_eq!(f.wrap_at(&ipv4(ME, PEER, 17, b"x"), t0).len(), 1);
        assert!(f.poll(at(100)).is_empty(), "too soon");
        assert_eq!(f.poll(at(350)).len(), 1, "asked again");
        assert!(f.poll(at(400)).is_empty());
        assert!(f.poll(at(2100)).is_empty(), "given up");
    }

    #[test]
    fn keeps_the_last_eight_packets_for_an_address() {
        let mut f = Framer::new(ME, 24, false);
        let t0 = Instant::now();
        for i in 0..10u8 {
            assert_eq!(f.wrap_at(&ipv4(ME, PEER, 17, &[i]), t0).len(), usize::from(i == 0));
        }
        let (_, out) = f.unwrap(&arp_reply(&f));
        assert_eq!(out.len(), 8);
        assert_eq!(out[0][14 + 20], 2);
        assert_eq!(out[7][14 + 20], 9);
    }

    #[test]
    fn an_announcement_teaches_the_others_without_a_question() {
        let f = Framer::new(ME, 24, false);
        let hello = f.announce();
        assert_eq!(hello[..6], BROADCAST_MAC);
        assert_eq!(hello[12..14], ETH_ARP);
        assert_eq!(&hello[14 + 14..14 + 18], &ME.octets());
        assert_eq!(&hello[14 + 24..14 + 28], &ME.octets());
        let mut other = Framer::new(PEER, 24, false);
        let (packet, replies) = other.unwrap(&hello);
        assert!(packet.is_none() && replies.is_empty());
        assert_eq!(other.wrap(&ipv4(PEER, ME, 17, b""))[0][..6], f.mac());
        assert_eq!(mac_text(mac_for(ME)), "02:50:0a:63:00:07");
    }

    #[test]
    fn answers_arp_for_its_own_address_and_learns_from_traffic() {
        let mut f = Framer::new(ME, 24, false);
        let mut request = frame(BROADCAST_MAC, PEER_MAC, ETH_ARP, &[0, 1, 8, 0, 6, 4, 0, 1]);
        request.extend_from_slice(&PEER_MAC);
        request.extend_from_slice(&PEER.octets());
        request.extend_from_slice(&[0; 6]);
        request.extend_from_slice(&ME.octets());
        let (_, out) = f.unwrap(&request);
        assert_eq!(out.len(), 1);
        let reply = &out[0];
        assert_eq!(reply[..6], PEER_MAC);
        assert_eq!(reply[6..12], f.mac());
        assert_eq!(reply[14 + 6..14 + 8], [0, 2]);
        assert_eq!(&reply[14 + 14..14 + 18], &ME.octets());
        let mut other = request.clone();
        other[14 + 24..14 + 28].copy_from_slice(&[10, 99, 0, 9]);
        assert!(f.unwrap(&other).1.is_empty());
        let data = frame(f.mac(), [0x02, 9, 9, 9, 9, 9], ETH_IPV4, &ipv4(Ipv4Addr::new(10, 99, 0, 9), ME, 17, b"x"));
        let (packet, _) = f.unwrap(&data);
        assert_eq!(packet.unwrap(), data[14..]);
        assert_eq!(f.wrap(&ipv4(ME, Ipv4Addr::new(10, 99, 0, 9), 17, b"y"))[0][..6], [0x02, 9, 9, 9, 9, 9]);
    }

    #[test]
    fn broadcast_and_multicast_need_no_resolving() {
        let mut f = Framer::new(ME, 24, false);
        let limited = f.wrap(&ipv4(ME, Ipv4Addr::BROADCAST, 17, b""));
        let directed = f.wrap(&ipv4(ME, Ipv4Addr::new(10, 99, 0, 255), 17, b""));
        let multicast = f.wrap(&ipv4(ME, Ipv4Addr::new(239, 255, 255, 250), 17, b""));
        assert_eq!(limited[0][..6], BROADCAST_MAC);
        assert_eq!(directed[0][..6], BROADCAST_MAC);
        assert_eq!(multicast[0][..6], [0x01, 0x00, 0x5E, 0x7F, 0xFF, 0xFA]);
        assert!(f.wrap(&ipv4(ME, Ipv4Addr::new(8, 8, 8, 8), 17, b"")).is_empty());
        assert!(f.wrap(b"\x60").is_empty());
    }

    #[test]
    fn a_directed_broadcast_becomes_limited_where_the_tun_needs_it() {
        let mut f = Framer::new(ME, 24, true);
        let ping = [8, 0, 0xF7, 0xFF, 0, 0, 0, 0];
        let packet = ipv4(PEER, Ipv4Addr::new(10, 99, 0, 255), 1, &ping);
        let (out, _) = f.unwrap(&frame(BROADCAST_MAC, PEER_MAC, ETH_IPV4, &packet));
        let out = out.unwrap();
        assert_eq!(out[16..20], [255; 4]);
        assert_eq!(checksum(&out[..20]), 0, "header checksum valid again");
        assert_eq!(out[20..], ping, "not udp: no udp header to touch");
        let mut plain = Framer::new(ME, 24, false);
        let (out, _) = plain.unwrap(&frame(BROADCAST_MAC, PEER_MAC, ETH_IPV4, &packet));
        assert_eq!(out.unwrap(), packet);
    }

    #[test]
    fn builds_an_announcement_frame_for_a_multicast_group() {
        use std::net::SocketAddrV4;
        let mac = mac_for(ME);
        let f = udp_frame(mac, SocketAddrV4::new(ME, 50123), SocketAddrV4::new(Ipv4Addr::new(224, 0, 2, 60), 4445), b"[MOTD]w[/MOTD]");
        assert_eq!(f[..6], [0x01, 0x00, 0x5E, 0x00, 0x02, 0x3C]);
        assert_eq!(f[6..12], mac);
        let ip = &f[14..];
        assert_eq!(checksum(&ip[..20]), 0, "valid header checksum");
        assert_eq!(u16::from_be_bytes([ip[2], ip[3]]) as usize, ip.len());
        assert_eq!((ip[9], &ip[12..16], &ip[16..20]), (17, &ME.octets()[..], &[224, 0, 2, 60][..]));
        assert_eq!(u16::from_be_bytes([ip[22], ip[23]]), 4445);
        assert_eq!(&ip[28..], b"[MOTD]w[/MOTD]");
        let b = udp_frame(mac, SocketAddrV4::new(ME, 6112), SocketAddrV4::new(Ipv4Addr::BROADCAST, 6112), b"x");
        assert_eq!(b[..6], BROADCAST_MAC);
    }

    #[test]
    fn a_game_groups_packet_is_also_copied_to_our_own_address() {
        let udp = [0x1F, 0x90, 0x11, 0x5D, 0, 12, 0xAB, 0xCD, 1, 2, 3, 4];
        let packet = ipv4(PEER, Ipv4Addr::new(224, 0, 2, 60), 17, &udp);
        let copy = multicast_copy_to_self(&packet, ME).unwrap();
        assert_eq!(copy[16..20], ME.octets());
        assert_eq!(copy[12..16], PEER.octets());
        assert_eq!(checksum(&copy[..20]), 0);
        assert_eq!(copy[20..26], udp[..6]);
        for group in [Ipv4Addr::new(224, 0, 0, 251), Ipv4Addr::new(239, 255, 255, 250), Ipv4Addr::BROADCAST, ME] {
            assert_eq!(multicast_copy_to_self(&ipv4(PEER, group, 17, &udp), ME), None, "{group}");
        }
        assert_eq!(multicast_copy_to_self(&ipv4(PEER, Ipv4Addr::new(224, 0, 2, 60), 6, &udp), ME), None, "tcp");
    }

    #[test]
    fn a_udp_broadcast_is_delivered_to_our_own_address() {
        let mut udp = vec![0x1F, 0x90, 0x69, 0x87, 0, 12, 0xAB, 0xCD, 1, 2, 3, 4];
        for dst in [Ipv4Addr::BROADCAST, Ipv4Addr::new(10, 99, 0, 255)] {
            let mut f = Framer::new(ME, 24, true);
            let packet = ipv4(PEER, dst, 17, &udp);
            let (out, _) = f.unwrap(&frame(BROADCAST_MAC, PEER_MAC, ETH_IPV4, &packet));
            let out = out.unwrap();
            assert_eq!(out[16..20], ME.octets());
            assert_eq!(out[12..16], PEER.octets(), "the reply still goes to the asker");
            assert_eq!(checksum(&out[..20]), 0);
            let mut expected = udp.clone();
            expected[6..8].copy_from_slice(&[0, 0]);
            assert_eq!(out[20..], expected[..]);
        }
        udp[0] = 0;
        let unicast = ipv4(PEER, ME, 17, &udp);
        let multicast = ipv4(PEER, Ipv4Addr::new(224, 0, 2, 60), 17, &udp);
        let tcp = ipv4(PEER, Ipv4Addr::BROADCAST, 6, &udp);
        for packet in [unicast, multicast, tcp] {
            let mut copy = packet.clone();
            assert!(!broadcast_to_self(&mut copy, ME, Ipv4Addr::new(10, 99, 0, 255)));
            assert_eq!(copy, packet);
        }
    }

    #[test]
    fn a_tap_frame_goes_to_our_own_mac_and_later_fragments_keep_their_payload() {
        let mac = mac_for(ME);
        let udp = [0x1F, 0x90, 0x69, 0x87, 0, 12, 0xAB, 0xCD, 1, 2, 3, 4];
        let mut f = frame(BROADCAST_MAC, PEER_MAC, ETH_IPV4, &ipv4(PEER, Ipv4Addr::BROADCAST, 17, &udp));
        broadcast_frame_to_self(&mut f, mac, ME, Ipv4Addr::new(10, 99, 0, 255));
        assert_eq!(f[..6], mac);
        assert_eq!(f[30..34], ME.octets());
        let mut later = ipv4(PEER, Ipv4Addr::BROADCAST, 17, &udp);
        later[6..8].copy_from_slice(&[0x00, 0x10]);
        assert!(broadcast_to_self(&mut later, ME, Ipv4Addr::new(10, 99, 0, 255)));
        assert_eq!(later[20..], udp, "a later fragment's bytes are payload, not a header");
        let mut arp = frame(BROADCAST_MAC, PEER_MAC, ETH_ARP, &[0; 28]);
        let before = arp.clone();
        broadcast_frame_to_self(&mut arp, mac, ME, Ipv4Addr::new(10, 99, 0, 255));
        assert_eq!(arp, before);
    }
}
