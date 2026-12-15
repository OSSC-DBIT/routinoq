//! Health hysteresis and the choice of the active WAN (OpenWrt mwan3's job, simplified).
//!
//! Model: every WAN with a lease keeps its own default route. The active WAN's route has the
//! lowest metric (`failover.active_metric`), the others keep their configured backup metric,
//! so failing over is a metric swap and the backups' routes stay ready.

/// Probe hysteresis. A fresh lease starts "up" (optimistic: no 20 s wait at boot); it goes down
/// after `down_after` failures in a row and comes back after `up_after` successes in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    pub up: bool,
    fails: u32,
    oks: u32,
}

impl Default for Health {
    fn default() -> Self {
        Health {
            up: true,
            fails: 0,
            oks: 0,
        }
    }
}

impl Health {
    /// Record one probe round; returns the new state if it changed.
    pub fn record(&mut self, ok: bool, down_after: u32, up_after: u32) -> Option<bool> {
        if ok {
            self.fails = 0;
            self.oks = self.oks.saturating_add(1);
            if !self.up && self.oks >= up_after {
                self.up = true;
                return Some(true);
            }
        } else {
            self.oks = 0;
            self.fails = self.fails.saturating_add(1);
            if self.up && self.fails >= down_after {
                self.up = false;
                return Some(false);
            }
        }
        None
    }
    pub fn failures(&self) -> u32 {
        self.fails
    }
}

/// What the chooser needs to know about one WAN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    /// Has an address and a gateway.
    pub usable: bool,
    pub carrier: bool,
    pub healthy: bool,
}

/// The active WAN: the first (in config order) that is usable, has carrier and passes its probes.
/// If none passes its probes, the first usable one with carrier (a degraded uplink beats none).
pub fn choose_active(c: &[Candidate]) -> Option<usize> {
    c.iter()
        .position(|w| w.usable && w.carrier && w.healthy)
        .or_else(|| c.iter().position(|w| w.usable && w.carrier))
}

/// The route metric a WAN should have.
pub fn metric_for(i: usize, active: Option<usize>, backup_metric: u32, active_metric: u32) -> u32 {
    if Some(i) == active {
        active_metric
    } else {
        backup_metric
    }
}

/// What the IPv6 uplink choice needs to know about one WAN.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V6Candidate {
    pub carrier: bool,
    /// An RA default route or a delegated prefix.
    pub has_v6: bool,
    /// Holds a delegated prefix that is still valid.
    pub has_pd: bool,
}

/// The WAN whose IPv6 the LANs follow (its delegated prefix and its default route at the active
/// metric): the active WAN if it has IPv6, else the first other WAN with carrier and IPv6 (so the
/// LANs' source addresses always match the path their packets take). While no WAN qualifies, the
/// previous one is kept as long as it still holds a prefix (a USB re-plug must not renumber).
pub fn choose_v6_uplink(active: Option<usize>, c: &[V6Candidate], prev: Option<usize>) -> Option<usize> {
    if let Some(a) = active.filter(|&a| c.get(a).is_some_and(|w| w.carrier && w.has_v6)) {
        return Some(a);
    }
    c.iter().position(|w| w.carrier && w.has_v6).or_else(|| prev.filter(|&p| c.get(p).is_some_and(|w| w.has_pd)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hysteresis_table() {
        // (probe results, down_after, up_after) -> state after each step
        let cases: &[(&[bool], u32, u32, &[bool])] = &[
            (&[true, true], 3, 2, &[true, true]),
            (&[false, false, false], 3, 2, &[true, true, false]),
            (
                &[false, true, false, false],
                3,
                2,
                &[true, true, true, true],
            ), // a success resets the count
            (
                &[false, false, false, true, true],
                3,
                2,
                &[true, true, false, false, true],
            ),
            (
                &[false, false, false, true, false, true, true],
                3,
                2,
                &[true, true, false, false, false, false, true],
            ),
            (&[false], 1, 1, &[false]),
        ];
        for (input, down, up, want) in cases {
            let mut h = Health::default();
            let got: Vec<bool> = input
                .iter()
                .map(|&ok| {
                    h.record(ok, *down, *up);
                    h.up
                })
                .collect();
            assert_eq!(&got[..], *want, "input {input:?}");
        }
    }

    #[test]
    fn record_reports_changes_only() {
        let mut h = Health::default();
        assert_eq!(h.record(false, 2, 1), None);
        assert_eq!(h.record(false, 2, 1), Some(false));
        assert_eq!(h.record(false, 2, 1), None);
        assert_eq!(h.failures(), 3);
        assert_eq!(h.record(true, 2, 1), Some(true));
    }

    #[test]
    fn active_choice() {
        let ok = Candidate {
            usable: true,
            carrier: true,
            healthy: true,
        };
        let sick = Candidate {
            healthy: false,
            ..ok
        };
        let unplugged = Candidate {
            carrier: false,
            ..ok
        };
        let no_lease = Candidate {
            usable: false,
            ..ok
        };
        assert_eq!(choose_active(&[ok, ok]), Some(0));
        assert_eq!(
            choose_active(&[sick, ok]),
            Some(1),
            "fail over to the healthy backup"
        );
        assert_eq!(choose_active(&[unplugged, ok]), Some(1));
        assert_eq!(
            choose_active(&[no_lease, sick]),
            Some(1),
            "degraded beats nothing"
        );
        assert_eq!(choose_active(&[sick, sick]), Some(0));
        assert_eq!(choose_active(&[unplugged, no_lease]), None);
        assert_eq!(choose_active(&[]), None);
    }

    #[test]
    fn v6_uplink_choice() {
        let full = V6Candidate { carrier: true, has_v6: true, has_pd: true };
        let ra_only = V6Candidate { has_pd: false, ..full };
        let none = V6Candidate { carrier: true, ..Default::default() };
        let unplugged_pd = V6Candidate { carrier: false, has_v6: true, has_pd: true };
        assert_eq!(choose_v6_uplink(Some(0), &[full, full], None), Some(0), "the active WAN");
        assert_eq!(choose_v6_uplink(Some(1), &[full, full], Some(0)), Some(1), "failover moves IPv6 too");
        assert_eq!(choose_v6_uplink(Some(0), &[none, full], None), Some(1), "active without IPv6: a backup that has it");
        assert_eq!(choose_v6_uplink(Some(0), &[ra_only, full], None), Some(0), "RA-only active WAN still counts");
        assert_eq!(choose_v6_uplink(None, &[unplugged_pd, none], Some(0)), Some(0), "carrier blip: keep the prefix");
        assert_eq!(choose_v6_uplink(None, &[unplugged_pd, none], None), None);
        assert_eq!(choose_v6_uplink(Some(1), &[V6Candidate::default(), none], Some(0)), None, "prefix gone: none");
        assert_eq!(choose_v6_uplink(None, &[], Some(3)), None);
    }

    #[test]
    fn metric_swap() {
        assert_eq!(metric_for(0, Some(0), 100, 10), 10);
        assert_eq!(metric_for(1, Some(0), 200, 10), 200);
        assert_eq!(metric_for(1, None, 200, 10), 200);
    }
}
