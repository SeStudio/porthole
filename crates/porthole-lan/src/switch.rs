//! MAC learning like a hardware switch, keyed by member instead of by port: a frame goes to the
//! one member whose MAC was seen as a source before, or to everyone otherwise (broadcast,
//! multicast, and MACs not seen yet).

use std::collections::HashMap;

pub enum Target {
    Member(u64),
    Everyone,
}

/// The LAN is IPv4 only and its firewall rules name IPv4 addresses, so IPv6 (link-local SMB,
/// LLMNR, mDNS) would reach members past them. Dropped at both ends, which also covers members
/// on older versions that still send it.
pub fn is_ipv6(frame: &[u8]) -> bool {
    frame.len() >= 14 && frame[12..14] == [0x86, 0xDD]
}

/// A PC with a few VMs bridged in; a member inventing source MACs gets no further.
const MACS_PER_MEMBER: usize = 16;

#[derive(Default)]
pub struct Switch {
    by_mac: HashMap<[u8; 6], u64>,
    per_member: HashMap<u64, usize>,
}

impl Switch {
    pub fn learn(&mut self, frame: &[u8], member: u64) {
        if member == 0 || frame.len() < 14 {
            return;
        }
        let src: [u8; 6] = frame[6..12].try_into().unwrap();
        if src[0] & 1 == 1 || self.by_mac.get(&src) == Some(&member) {
            return;
        }
        if self.per_member.get(&member).copied().unwrap_or(0) >= MACS_PER_MEMBER {
            return;
        }
        if let Some(before) = self.by_mac.insert(src, member)
            && let Some(n) = self.per_member.get_mut(&before)
        {
            *n = n.saturating_sub(1);
        }
        *self.per_member.entry(member).or_default() += 1;
    }

    pub fn target(&self, frame: &[u8]) -> Target {
        if frame.len() < 14 || frame[0] & 1 == 1 {
            return Target::Everyone;
        }
        let dst: [u8; 6] = frame[..6].try_into().unwrap();
        match self.by_mac.get(&dst) {
            Some(id) => Target::Member(*id),
            None => Target::Everyone,
        }
    }

    pub fn keep_only(&mut self, members: &[u64]) {
        self.by_mac.retain(|_, id| members.contains(id));
        self.per_member.clear();
        for id in self.by_mac.values() {
            *self.per_member.entry(*id).or_default() += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_inventing_source_macs_stops_at_its_share() {
        let mut switch = Switch::default();
        for i in 0..10_000u32 {
            let b = i.to_be_bytes();
            switch.learn(&frame([0xff; 6], [0x02, 0, b[0], b[1], b[2], b[3]]), 7);
        }
        switch.learn(&frame([0xff; 6], [0x02, 9, 9, 9, 9, 9]), 8);
        assert_eq!(switch.by_mac.len(), MACS_PER_MEMBER + 1);
        assert!(matches!(switch.target(&frame([0x02, 9, 9, 9, 9, 9], [0x02, 1, 1, 1, 1, 1])), Target::Member(8)), "another member still learns");
        switch.keep_only(&[8]);
        assert_eq!(switch.per_member.get(&7), None);
    }

    fn frame(dst: [u8; 6], src: [u8; 6]) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&dst);
        f.extend_from_slice(&src);
        f.extend_from_slice(&[0x08, 0x00, 0xAA]);
        f
    }

    #[test]
    fn learns_unicast_and_floods_the_rest() {
        let a = [0x02, 1, 1, 1, 1, 1];
        let b = [0x02, 2, 2, 2, 2, 2];
        let bcast = [0xFF; 6];
        let mcast = [0x01, 0x00, 0x5E, 0, 0, 1];
        let mut s = Switch::default();
        assert!(matches!(s.target(&frame(a, b)), Target::Everyone));
        s.learn(&frame(b, a), 7);
        assert!(matches!(s.target(&frame(a, b)), Target::Member(7)));
        assert!(matches!(s.target(&frame(bcast, b)), Target::Everyone));
        assert!(matches!(s.target(&frame(mcast, b)), Target::Everyone));
        s.learn(&frame(a, mcast), 9);
        s.learn(&frame(a, b), 0);
        assert!(matches!(s.target(&frame(mcast, a)), Target::Everyone));
        assert!(matches!(s.target(&frame(b, a)), Target::Everyone));
        s.keep_only(&[8]);
        assert!(matches!(s.target(&frame(a, b)), Target::Everyone));
    }

    #[test]
    fn only_ipv6_is_dropped() {
        let mut f = frame([0x33, 0x33, 0, 0, 0, 1], [0x02, 1, 1, 1, 1, 1]);
        assert!(!is_ipv6(&f));
        f[12..14].copy_from_slice(&[0x86, 0xDD]);
        assert!(is_ipv6(&f));
        f[12..14].copy_from_slice(&[0x08, 0x06]);
        assert!(!is_ipv6(&f));
        assert!(!is_ipv6(&f[..13]));
    }
}
