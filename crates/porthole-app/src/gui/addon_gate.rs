//! Which addons may talk in the lobby being joined. An addon that is on here still waits for the
//! player's yes for that lobby: it could otherwise act the moment the lobby starts (Virtual LAN
//! joins the lobby's network), before the player knew the lobby uses it. Until the lobby has said
//! which addons it uses, every message waits; then only those the player has not answered for wait.

use std::collections::{BTreeSet, VecDeque};

/// Per direction; past it the oldest go. An addon that must wait this long is resent to anyway.
const HELD_MAX: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonMessage {
    pub addon: String,
    /// Who sent it (incoming) or who it is for (outgoing).
    pub peer: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct AddonGate {
    guarding: bool,
    lobby_known: bool,
    allowed: BTreeSet<String>,
    refused: BTreeSet<String>,
    asking: BTreeSet<String>,
    held_in: VecDeque<AddonMessage>,
    held_out: VecDeque<AddonMessage>,
}

/// What a change lets through: messages to deliver here and messages to send.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Released {
    pub incoming: Vec<AddonMessage>,
    pub outgoing: Vec<AddonMessage>,
}

enum Verdict {
    Pass,
    Wait,
    Drop,
}

impl AddonGate {
    /// No lobby joined (idle or hosting): every addon talks.
    pub fn open(&mut self) {
        *self = Self::default();
    }

    /// A guest session starts. `allowed` and `refused` are the player's answers for this lobby so far.
    pub fn guard(&mut self, allowed: &BTreeSet<String>, refused: &BTreeSet<String>) {
        *self = Self { guarding: true, allowed: allowed.clone(), refused: refused.clone(), ..Self::default() };
    }

    /// The lobby's addon list arrived or changed. `in_use` are those of its addons that run here and
    /// do something in a lobby; the ones not answered yet are returned, to be asked about.
    pub fn lobby_uses(&mut self, in_use: &BTreeSet<String>) -> (BTreeSet<String>, Released) {
        self.lobby_known = true;
        self.asking = in_use.iter().filter(|a| !self.allowed.contains(*a) && !self.refused.contains(*a)).cloned().collect();
        (self.asking.clone(), self.release())
    }

    #[cfg_attr(not(feature = "addons"), allow(dead_code))]
    pub fn answer(&mut self, yes: &BTreeSet<String>, no: &BTreeSet<String>) -> Released {
        self.allowed.extend(yes.iter().cloned());
        self.refused.extend(no.iter().filter(|a| !yes.contains(*a)).cloned());
        self.asking.retain(|a| !yes.contains(a) && !no.contains(a));
        self.release()
    }

    pub fn incoming(&mut self, message: AddonMessage) -> Option<AddonMessage> {
        let verdict = self.verdict(&message.addon);
        Self::admit(verdict, message, &mut self.held_in)
    }

    pub fn outgoing(&mut self, message: AddonMessage) -> Option<AddonMessage> {
        let verdict = self.verdict(&message.addon);
        Self::admit(verdict, message, &mut self.held_out)
    }

    fn verdict(&self, addon: &str) -> Verdict {
        if !self.guarding || self.allowed.contains(addon) {
            Verdict::Pass
        } else if self.refused.contains(addon) {
            Verdict::Drop
        } else if !self.lobby_known || self.asking.contains(addon) {
            Verdict::Wait
        } else {
            // The lobby does not use it: the player's own business, as without the gate.
            Verdict::Pass
        }
    }

    fn admit(verdict: Verdict, message: AddonMessage, held: &mut VecDeque<AddonMessage>) -> Option<AddonMessage> {
        match verdict {
            Verdict::Pass => Some(message),
            Verdict::Drop => None,
            Verdict::Wait => {
                if held.len() == HELD_MAX {
                    held.pop_front();
                }
                held.push_back(message);
                None
            }
        }
    }

    fn release(&mut self) -> Released {
        let mut released = Released::default();
        for message in std::mem::take(&mut self.held_in) {
            if let Some(message) = self.incoming(message) {
                released.incoming.push(message);
            }
        }
        for message in std::mem::take(&mut self.held_out) {
            if let Some(message) = self.outgoing(message) {
                released.outgoing.push(message);
            }
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(addon: &str, data: &str) -> AddonMessage {
        AddonMessage { addon: addon.into(), peer: 7, data: data.as_bytes().to_vec() }
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_addon_that_is_on_waits_for_the_players_yes() {
        let mut gate = AddonGate::default();
        gate.guard(&BTreeSet::new(), &BTreeSet::new());
        // The host's "lan on" can come before the lobby's addon list.
        assert_eq!(gate.incoming(msg("virtual-lan", "lan on")), None);
        assert_eq!(gate.outgoing(msg("virtual-lan", "hello")), None);
        let (asking, released) = gate.lobby_uses(&names(&["virtual-lan"]));
        assert_eq!(asking, names(&["virtual-lan"]));
        assert_eq!(released, Released::default(), "nothing of an addon still asked about goes through");
        assert_eq!(gate.incoming(msg("virtual-lan", "lan on")), None);

        let released = gate.answer(&names(&["virtual-lan"]), &BTreeSet::new());
        assert_eq!(released.incoming, [msg("virtual-lan", "lan on"), msg("virtual-lan", "lan on")]);
        assert_eq!(released.outgoing, [msg("virtual-lan", "hello")]);
        assert_eq!(gate.incoming(msg("virtual-lan", "lan off")), Some(msg("virtual-lan", "lan off")));
    }

    #[test]
    fn a_refused_addon_hears_nothing_and_says_nothing() {
        let mut gate = AddonGate::default();
        gate.guard(&BTreeSet::new(), &BTreeSet::new());
        gate.incoming(msg("virtual-lan", "lan on"));
        gate.outgoing(msg("virtual-lan", "hello"));
        gate.lobby_uses(&names(&["virtual-lan"]));
        assert_eq!(gate.answer(&BTreeSet::new(), &names(&["virtual-lan"])), Released::default());
        assert_eq!(gate.incoming(msg("virtual-lan", "lan on")), None);
        assert_eq!(gate.outgoing(msg("virtual-lan", "hello")), None);
        // Still refused when the host changes the list later.
        let (asking, _) = gate.lobby_uses(&names(&["virtual-lan", "openvpn-lan"]));
        assert_eq!(asking, names(&["openvpn-lan"]));
    }

    #[test]
    fn answers_from_before_the_join_count() {
        let mut gate = AddonGate::default();
        gate.guard(&names(&["virtual-lan"]), &names(&["openvpn-lan"]));
        assert_eq!(gate.incoming(msg("virtual-lan", "lan on")), Some(msg("virtual-lan", "lan on")));
        assert_eq!(gate.incoming(msg("openvpn-lan", "x")), None);
        let (asking, _) = gate.lobby_uses(&names(&["virtual-lan", "openvpn-lan"]));
        assert!(asking.is_empty());
    }

    #[test]
    fn an_addon_the_lobby_does_not_use_talks_once_the_list_is_known() {
        let mut gate = AddonGate::default();
        gate.guard(&BTreeSet::new(), &BTreeSet::new());
        assert_eq!(gate.incoming(msg("emotes", "wave")), None);
        let (asking, released) = gate.lobby_uses(&BTreeSet::new());
        assert!(asking.is_empty());
        assert_eq!(released.incoming, [msg("emotes", "wave")]);
    }

    #[test]
    fn hosting_lets_everything_through_and_waiting_is_bounded() {
        let mut gate = AddonGate::default();
        assert!(gate.incoming(msg("virtual-lan", "lan on")).is_some());
        gate.guard(&BTreeSet::new(), &BTreeSet::new());
        for n in 0..HELD_MAX + 10 {
            gate.incoming(msg("virtual-lan", &n.to_string()));
        }
        let (_, _) = gate.lobby_uses(&names(&["virtual-lan"]));
        let released = gate.answer(&names(&["virtual-lan"]), &BTreeSet::new());
        assert_eq!(released.incoming.len(), HELD_MAX);
        assert_eq!(released.incoming[0], msg("virtual-lan", "10"), "the oldest went first");
        gate.open();
        assert!(gate.outgoing(msg("virtual-lan", "x")).is_some());
    }
}
