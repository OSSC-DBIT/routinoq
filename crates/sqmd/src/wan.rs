//! Following the active WAN: observations (from route dumps after rtnetlink events, or the periodic
//! check) go through a settle time, so a failover's burst of route changes leads to one move, and
//! the decision what to do with the shaping is a pure function. Both are tested with an injected
//! clock and sequence of observations.

use crate::shaper::Link;

/// Debounces observations: a new value counts once it has been seen unchanged for `settle_ms`.
#[derive(Debug)]
pub struct Follower {
    settle_ms: u64,
    stable: Option<Link>,
    pending: Option<(Option<Link>, u64)>,
    started: bool,
}

impl Follower {
    pub fn new(settle_ms: u64) -> Follower {
        Follower { settle_ms, stable: None, pending: None, started: false }
    }

    /// The settled WAN (None: no default route through a WAN interface).
    pub fn stable(&self) -> Option<&Link> {
        self.stable.as_ref()
    }

    /// When the pending observation settles (for the poll timeout), if one is pending.
    pub fn deadline(&self) -> Option<u64> {
        self.pending.as_ref().map(|(_, since)| since + self.settle_ms)
    }

    /// Feed what the routes say now; true when the settled WAN changed.
    pub fn observe(&mut self, now_ms: u64, seen: Option<Link>) -> bool {
        if !self.started {
            // the first observation at start needs no settling
            self.started = true;
            self.stable = seen;
            return true;
        }
        if seen == self.stable {
            self.pending = None;
            return false;
        }
        match &self.pending {
            Some((p, _)) if *p == seen => {}
            _ => self.pending = Some((seen, now_ms)),
        }
        self.tick(now_ms)
    }

    /// Settle a pending observation whose time has come; true when the settled WAN changed.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        match self.pending.take() {
            Some((p, since)) if now_ms >= since + self.settle_ms => {
                let changed = p != self.stable;
                self.stable = p;
                changed
            }
            other => {
                self.pending = other;
                false
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// nothing to do
    Keep,
    /// shape `to` (and take it off `from` first, if set)
    Move { from: Option<Link>, to: Link },
    /// shaping is on, but should not be (disabled)
    Remove(Link),
}

/// What to do, given what is shaped now and the settled WAN. Losing the default route does not
/// remove shaping: the old interface keeps it (harmless) until another WAN takes over, and the
/// qdiscs vanish with the interface if it goes away. A new interface under the old name (new
/// ifindex, e.g. the USB gadget re-enumerated) counts as a move.
pub fn decide(enabled: bool, applied: Option<&Link>, wan: Option<&Link>) -> Action {
    match (enabled, applied, wan) {
        (false, Some(a), _) => Action::Remove(a.clone()),
        (false, None, _) => Action::Keep,
        (true, _, None) => Action::Keep,
        (true, Some(a), Some(w)) if a == w => Action::Keep,
        (true, a, Some(w)) => Action::Move { from: a.cloned(), to: w.clone() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(name: &str, i: u32) -> Option<Link> {
        Some(Link { name: name.into(), ifindex: i })
    }

    #[test]
    fn first_observation_is_immediate_then_changes_settle() {
        let mut f = Follower::new(1000);
        assert!(f.observe(0, l("usb0", 3)));
        assert_eq!(f.stable(), l("usb0", 3).as_ref());
        assert!(!f.observe(100, l("usb0", 3)));
        // failover: the default route moves to the USB Ethernet adapter
        assert!(!f.observe(200, l("enx0", 7)));
        assert_eq!(f.deadline(), Some(1200));
        assert!(!f.tick(1100));
        assert!(!f.observe(1150, l("enx0", 7)), "same pending value keeps its start time");
        assert!(f.tick(1200));
        assert_eq!(f.stable(), l("enx0", 7).as_ref());
        assert_eq!(f.deadline(), None);
    }

    #[test]
    fn flapping_routes_cause_no_move() {
        let mut f = Follower::new(1000);
        f.observe(0, l("usb0", 3));
        // route deleted and re-added within the settle time (DHCP renew, wand rewriting routes)
        assert!(!f.observe(10, None));
        assert!(!f.observe(400, l("usb0", 3)));
        assert_eq!(f.deadline(), None, "back to the stable value: nothing pending");
        assert!(!f.tick(5000));
        assert_eq!(f.stable(), l("usb0", 3).as_ref());
        // a burst of changes: only the last one counts, timed from its first sighting
        f.observe(6000, l("enx0", 7));
        f.observe(6100, None);
        f.observe(6200, l("enx1", 8));
        assert!(!f.tick(7100));
        assert!(f.tick(7200));
        assert_eq!(f.stable(), l("enx1", 8).as_ref());
    }

    #[test]
    fn losing_the_wan_settles_to_none() {
        let mut f = Follower::new(500);
        f.observe(0, l("usb0", 3));
        f.observe(100, None);
        assert!(f.tick(600));
        assert_eq!(f.stable(), None);
    }

    #[test]
    fn decisions() {
        let usb = l("usb0", 3);
        let enx = l("enx0", 7);
        assert_eq!(decide(true, None, usb.as_ref()), Action::Move { from: None, to: usb.clone().unwrap() });
        assert_eq!(decide(true, usb.as_ref(), usb.as_ref()), Action::Keep);
        assert_eq!(decide(true, usb.as_ref(), enx.as_ref()), Action::Move { from: usb.clone(), to: enx.clone().unwrap() });
        assert_eq!(decide(true, usb.as_ref(), None), Action::Keep, "no default route: keep shaping where it is");
        assert_eq!(decide(true, None, None), Action::Keep);
        // re-enumerated USB gadget: same name, new ifindex
        let usb_new = l("usb0", 12);
        assert_eq!(decide(true, usb.as_ref(), usb_new.as_ref()), Action::Move { from: usb.clone(), to: usb_new.unwrap() });
        assert_eq!(decide(false, usb.as_ref(), usb.as_ref()), Action::Remove(usb.clone().unwrap()));
        assert_eq!(decide(false, None, usb.as_ref()), Action::Keep);
    }
}
