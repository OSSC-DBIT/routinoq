//! Channel choice: which channels may beacon (from the kernel's per-channel flags after the
//! country is set and a scan has collected beacon hints), how wide, and in which order to try them.

use crate::config::{BandPref, Config};
use nl80211::{Band, Wiphy, channel_to_freq};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub band: BandPref,
    pub channel: u32,
    pub freq: u32,
    /// 20, 40 or 80 MHz.
    pub width: u32,
    /// HT40 secondary channel: +1 above, -1 below, 0 none (20 MHz).
    pub ht40: i8,
    /// Centre frequency of the 40/80 MHz channel (None at 20 MHz).
    pub center_freq: Option<u32>,
    /// BSSes heard on the channels this choice occupies.
    pub crowd: usize,
}

impl Choice {
    pub fn describe(&self) -> String {
        let band = match self.band {
            BandPref::G5 => "5 GHz",
            BandPref::G2_4 => "2.4 GHz",
        };
        let center = self
            .center_freq
            .map_or(String::new(), |c| format!(", centre {c} MHz"));
        format!(
            "ch {} {} MHz ({band}, {} MHz{center}; {} BSS nearby)",
            self.channel, self.freq, self.width, self.crowd
        )
    }
}

/// The 80 MHz block of a 5 GHz channel: its four channels and the centre channel.
pub fn block80(ch: u32) -> Option<([u32; 4], u32)> {
    const BLOCKS: [[u32; 4]; 6] = [
        [36, 40, 44, 48],
        [52, 56, 60, 64],
        [100, 104, 108, 112],
        [116, 120, 124, 128],
        [132, 136, 140, 144],
        [149, 153, 157, 161],
    ];
    BLOCKS
        .iter()
        .find(|b| b.contains(&ch))
        .map(|b| (*b, b[0] + 6))
}

/// The 40 MHz pair of a 5 GHz channel: both channels, the centre channel, and the direction of
/// the secondary channel seen from `ch` (+1 above, -1 below).
pub fn pair40(ch: u32) -> Option<([u32; 2], u32, i8)> {
    let (block, _) = block80(ch)?;
    let lower = if ch == block[0] || ch == block[1] {
        block[0]
    } else {
        block[2]
    };
    let pair = [lower, lower + 4];
    Some((pair, lower + 2, if ch == lower { 1 } else { -1 }))
}

fn freq5(ch: u32) -> u32 {
    5000 + 5 * ch
}

fn ap_ok(w: &Wiphy, freq: u32) -> bool {
    w.channel(freq).is_some_and(|c| c.ap_ok())
}

/// Widest allowed width (<= `max`) for primary channel `ch`: every 20 MHz piece must be allowed
/// to beacon (cfg80211 checks the whole channel), none may be on the avoid list, and the
/// primary's HT40/80 MHz restrictions must permit it.
fn width_for(
    w: &Wiphy,
    band: BandPref,
    ch: u32,
    max: u32,
    avoid: &[u32],
) -> Option<(u32, i8, Option<u32>)> {
    let freq = channel_to_freq(
        if band == BandPref::G5 {
            Band::G5
        } else {
            Band::G2_4
        },
        ch,
    )?;
    let primary = w.channel(freq)?;
    if !primary.ap_ok() || avoid.contains(&ch) {
        return None;
    }
    if band == BandPref::G2_4 {
        return Some((20, 0, None)); // 40 MHz in 2.4 GHz takes most of the band; not worth it
    }
    let pair = pair40(ch).filter(|(p, _, dir)| {
        p.iter().all(|c| ap_ok(w, freq5(*c)) && !avoid.contains(c))
            && !(*dir > 0 && primary.no_ht40_plus)
            && !(*dir < 0 && primary.no_ht40_minus)
    });
    if max >= 80 {
        if let (Some((block, center)), Some((_, _, dir))) = (block80(ch), pair) {
            if !primary.no_80mhz
                && block
                    .iter()
                    .all(|c| ap_ok(w, freq5(*c)) && !avoid.contains(c))
            {
                return Some((80, dir, Some(freq5(center))));
            }
        }
    }
    if max >= 40 {
        if let Some((_, center, dir)) = pair {
            return Some((40, dir, Some(freq5(center))));
        }
    }
    Some((20, 0, None))
}

/// BSSes sharing airtime with a choice: on any 20 MHz piece of a 5 GHz choice; within 20 MHz of
/// the primary in 2.4 GHz (channels there overlap).
fn crowd_for(band: BandPref, ch: u32, width: u32, crowd: &BTreeMap<u32, usize>) -> usize {
    match band {
        BandPref::G2_4 => {
            let f = 2407 + 5 * ch;
            crowd
                .iter()
                .filter(|(fr, _)| (2400..2500).contains(*fr) && fr.abs_diff(f) < 25)
                .map(|(_, n)| n)
                .sum()
        }
        BandPref::G5 => {
            let chans: Vec<u32> = match width {
                80 => block80(ch).map_or(vec![ch], |(b, _)| b.to_vec()),
                40 => pair40(ch).map_or(vec![ch], |(p, _, _)| p.to_vec()),
                _ => vec![ch],
            };
            chans
                .iter()
                .map(|c| crowd.get(&freq5(*c)).copied().unwrap_or(0))
                .sum()
        }
    }
}

/// Everything worth trying, best first: per band in the configured order, channels ranked by
/// width (wider first), then crowding (fewer BSSes first), then the configured preference;
/// each channel is followed by its narrower fallbacks (if a width is refused at start-up).
pub fn candidates(cfg: &Config, w: &Wiphy, crowd: &BTreeMap<u32, usize>) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    for &band in &cfg.bands {
        let (chans, max) = match band {
            BandPref::G5 => (&cfg.channels_5, cfg.width_5),
            BandPref::G2_4 => (&cfg.channels_24, 20),
        };
        let make = |ch: u32, max: u32| -> Option<Choice> {
            let (width, ht40, center_freq) = width_for(w, band, ch, max, &cfg.avoid_channels)?;
            let freq = channel_to_freq(
                if band == BandPref::G5 {
                    Band::G5
                } else {
                    Band::G2_4
                },
                ch,
            )?;
            Some(Choice {
                band,
                channel: ch,
                freq,
                width,
                ht40,
                center_freq,
                crowd: crowd_for(band, ch, width, crowd),
            })
        };
        let mut ranked: Vec<(usize, Choice)> = chans
            .iter()
            .enumerate()
            .filter_map(|(i, ch)| Some((i, make(*ch, max)?)))
            .collect();
        ranked.sort_by_key(|(i, c)| (std::cmp::Reverse(c.width), c.crowd, *i));
        for (_, c) in ranked {
            let ch = c.channel;
            let w0 = c.width;
            if !out.contains(&c) {
                out.push(c);
            }
            for narrower in [40, 20] {
                if narrower < w0 {
                    if let Some(n) = make(ch, narrower) {
                        if !out.contains(&n) {
                            out.push(n);
                        }
                    }
                }
            }
        }
    }
    out
}

/// The frequencies worth scanning: every 20 MHz piece of the 40/80 MHz blocks that the
/// configured 5 GHz channels could use (a beacon heard on any of them lifts "no-IR" there), and
/// the 2.4 GHz channels only when 2.4 GHz is the preferred band (they never need beacon hints;
/// scanning them only measures crowding). Only frequencies the phy has and that are not disabled.
/// Empty = nothing worth scanning.
pub fn scan_freqs(cfg: &Config, w: &Wiphy) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    for (i, &band) in cfg.bands.iter().enumerate() {
        match band {
            BandPref::G5 => {
                for &ch in &cfg.channels_5 {
                    let pieces: Vec<u32> = match cfg.width_5 {
                        80 => block80(ch).map_or(vec![ch], |(b, _)| b.to_vec()),
                        40 => pair40(ch).map_or(vec![ch], |(p, _, _)| p.to_vec()),
                        _ => vec![ch],
                    };
                    out.extend(pieces.into_iter().map(freq5));
                }
            }
            BandPref::G2_4 if i == 0 => {
                out.extend((1..=13).map(|ch| 2407 + 5 * ch));
            }
            BandPref::G2_4 => {}
        }
    }
    out.retain(|f| w.channel(*f).is_some_and(|c| !c.disabled));
    out.sort_unstable();
    out.dedup();
    out
}

/// In `scan = "auto"`: can the scan be skipped? Yes when, with the flags as they are before any
/// scan, the best candidate is already the first configured channel of the preferred band at
/// the full configured width: a scan could only lift "no-IR" elsewhere (never giving anything
/// wider on the preferred channel) or reorder equally wide channels by crowding.
pub fn scan_skippable(cfg: &Config, before: &[Choice]) -> bool {
    let Some(first) = before.first() else {
        return false;
    };
    let Some(&band) = cfg.bands.first() else {
        return false;
    };
    let (preferred, full) = match band {
        BandPref::G5 => (cfg.channels_5.first(), cfg.width_5),
        BandPref::G2_4 => (cfg.channels_24.first(), 20),
    };
    first.band == band && Some(&first.channel) == preferred && first.width == full
}

/// BSS count per frequency from scan results.
pub fn crowding(freqs: impl IntoIterator<Item = u32>) -> BTreeMap<u32, usize> {
    let mut m = BTreeMap::new();
    for f in freqs {
        *m.entry(f).or_default() += 1;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use nl80211::consts::{BAND_2GHZ, BAND_5GHZ};
    use nl80211::{BandInfo, Channel};

    /// A phy where only the listed 5 GHz channels may beacon; `radar` ones are DFS.
    fn phy(ok5: &[u32], radar: &[u32], tweak: impl Fn(&mut Channel)) -> Wiphy {
        let mut w = Wiphy::default();
        let mut b24 = BandInfo {
            id: BAND_2GHZ,
            ht: true,
            ..Default::default()
        };
        for ch in 1..=13u32 {
            let f = 2407 + 5 * ch;
            b24.channels.insert(
                f,
                Channel {
                    freq: f,
                    no_ir: ch > 11,
                    ..Default::default()
                },
            );
        }
        let mut b5 = BandInfo {
            id: BAND_5GHZ,
            ht: true,
            vht: true,
            ..Default::default()
        };
        for ch in crate::config::CHANNELS_5 {
            let f = 5000 + 5 * ch;
            let mut c = Channel {
                freq: f,
                no_ir: !ok5.contains(&ch),
                radar: radar.contains(&ch),
                ..Default::default()
            };
            tweak(&mut c);
            b5.channels.insert(f, c);
        }
        w.bands.insert(BAND_2GHZ, b24);
        w.bands.insert(BAND_5GHZ, b5);
        w
    }

    fn cfg(extra: &str) -> Config {
        Config::parse(&format!("country = \"IN\"\nssid = \"t\"\n{extra}")).unwrap()
    }

    fn short(c: &[Choice]) -> Vec<(u32, u32)> {
        c.iter().map(|c| (c.channel, c.width)).collect()
    }

    #[test]
    fn board_after_country_in_only_36_and_149_open() {
        // what the board showed: 36 and 149 usable, the home AP on 149
        let w = phy(&[36, 149], &[], |_| {});
        let c = candidates(&cfg("avoid_channels = [149]"), &w, &BTreeMap::new());
        assert_eq!(short(&c)[0], (36, 20));
        assert_eq!(short(&c)[1..], [(1, 20), (6, 20), (11, 20)]);
        assert!(c.iter().all(|c| c.channel != 149));
    }

    #[test]
    fn full_block_gives_80_mhz_then_narrower_fallbacks() {
        let w = phy(&[36, 40, 44, 48], &[], |_| {});
        let c = candidates(&cfg(""), &w, &BTreeMap::new());
        assert_eq!(
            c[0],
            Choice {
                band: BandPref::G5,
                channel: 36,
                freq: 5180,
                width: 80,
                ht40: 1,
                center_freq: Some(5210),
                crowd: 0
            }
        );
        assert_eq!(short(&c)[..3], [(36, 80), (36, 40), (36, 20)]);
        assert_eq!(c[1].center_freq, Some(5190));
        // 40 is the upper channel of its pair: secondary below
        let c40 = c.iter().find(|c| c.channel == 40 && c.width == 80).unwrap();
        assert_eq!((c40.ht40, c40.center_freq), (-1, Some(5210)));
    }

    #[test]
    fn crowding_breaks_ties_between_equal_widths() {
        let w = phy(&[36, 40, 44, 48, 149, 153, 157, 161], &[], |_| {});
        let crowd = crowding([5180, 5180, 5200, 5745]);
        let c = candidates(&cfg(""), &w, &crowd);
        assert_eq!((c[0].channel, c[0].width, c[0].crowd), (149, 80, 1));
        // without crowding the configured order wins
        assert_eq!(candidates(&cfg(""), &w, &BTreeMap::new())[0].channel, 36);
    }

    #[test]
    fn avoided_channel_narrows_its_block() {
        let w = phy(&[36, 40, 44, 48], &[], |_| {});
        let c = candidates(&cfg("avoid_channels = [44]"), &w, &BTreeMap::new());
        assert_eq!(short(&c)[0], (36, 40));
        assert!(!c.iter().any(|c| c.channel == 44));
    }

    #[test]
    fn radar_and_no_ir_are_never_used() {
        let w = phy(&[52, 56, 60, 64], &[52, 56, 60, 64], |_| {});
        let c = candidates(&cfg(""), &w, &BTreeMap::new());
        assert!(c.iter().all(|c| c.band == BandPref::G2_4));
    }

    #[test]
    fn two_four_picks_least_crowded_counting_overlap() {
        let w = phy(&[], &[], |_| {});
        // two BSSes on ch 1, one on ch 3 (overlaps 1 and 6), none near 11
        let crowd = crowding([2412, 2412, 2422]);
        let c = candidates(&cfg("bands = [\"2.4\"]"), &w, &crowd);
        assert_eq!(short(&c), vec![(11, 20), (6, 20), (1, 20)]);
        assert_eq!(c[2].crowd, 3);
    }

    #[test]
    fn nothing_usable_gives_no_candidates() {
        let w = phy(&[], &[], |_| {});
        assert!(candidates(&cfg("bands = [\"5\"]"), &w, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn primary_ht40_and_80_restrictions() {
        let w = phy(&[36, 40, 44, 48], &[], |c| {
            if c.freq == 5200 {
                c.no_ht40_minus = true;
            }
            if c.freq == 5220 {
                c.no_80mhz = true;
            }
        });
        let c = candidates(&cfg("channels_5 = [40]"), &w, &BTreeMap::new());
        assert_eq!(short(&c)[0], (40, 20)); // its pair needs the secondary below
        let c = candidates(&cfg("channels_5 = [44]"), &w, &BTreeMap::new());
        assert_eq!(short(&c)[0], (44, 40)); // no 80 MHz with 44 as primary
        assert_eq!(c[0].ht40, 1);
    }

    #[test]
    fn width_limit_from_config() {
        let w = phy(&[36, 40, 44, 48], &[], |_| {});
        assert_eq!(
            short(&candidates(&cfg("width_5 = 20"), &w, &BTreeMap::new()))[0],
            (36, 20)
        );
        assert_eq!(
            short(&candidates(&cfg("width_5 = 40"), &w, &BTreeMap::new()))[0],
            (36, 40)
        );
    }

    #[test]
    fn scan_only_the_candidate_blocks() {
        let w = phy(&[], &[], |_| {});
        // defaults: 5 GHz first at 80 MHz: blocks 36-48 and 149-161, plus 165 alone; no 2.4 GHz
        let f = scan_freqs(&cfg(""), &w);
        let chans: Vec<u32> = f.iter().map(|f| (f - 5000) / 5).collect();
        assert_eq!(chans, vec![36, 40, 44, 48, 149, 153, 157, 161, 165]);
        // 20 MHz: just the configured channels
        let f = scan_freqs(&cfg("width_5 = 20\nchannels_5 = [36, 149]"), &w);
        assert_eq!(f, vec![5180, 5745]);
        // 40 MHz: the pairs
        let f = scan_freqs(&cfg("width_5 = 40\nchannels_5 = [44]"), &w);
        assert_eq!(f, vec![5220, 5240]);
        // 2.4 GHz preferred: its channels (all of them, for overlap crowding), 5 GHz blocks too
        let f = scan_freqs(
            &cfg("bands = [\"2.4\", \"5\"]\nwidth_5 = 20\nchannels_5 = [36]"),
            &w,
        );
        assert_eq!(f.first(), Some(&2412));
        assert!(f.contains(&5180) && !f.contains(&2484));
        // disabled channels are never scanned
        let w = phy(&[], &[], |c| {
            if c.freq == 5200 {
                c.disabled = true;
            }
        });
        assert!(!scan_freqs(&cfg(""), &w).contains(&5200));
    }

    #[test]
    fn scan_skipped_only_when_the_preferred_choice_is_already_complete() {
        // nothing open yet (the board at boot): scan
        let w = phy(&[], &[], |_| {});
        let c = cfg("");
        assert!(!scan_skippable(&c, &candidates(&c, &w, &BTreeMap::new())));
        // 36 open but only at 20 MHz (no hints for 40/44/48): scan
        let w = phy(&[36, 149], &[], |_| {});
        assert!(!scan_skippable(&c, &candidates(&c, &w, &BTreeMap::new())));
        // the whole block open: skip
        let w = phy(&[36, 40, 44, 48], &[], |_| {});
        assert!(scan_skippable(&c, &candidates(&c, &w, &BTreeMap::new())));
        // configured for 20 MHz and 36 open: skip
        let c20 = cfg("width_5 = 20");
        let w = phy(&[36], &[], |_| {});
        assert!(scan_skippable(
            &c20,
            &candidates(&c20, &w, &BTreeMap::new())
        ));
        // preferred channel blocked, another one open at full width: scan (36 might open)
        let w = phy(&[149, 153, 157, 161], &[], |_| {});
        assert!(!scan_skippable(&c, &candidates(&c, &w, &BTreeMap::new())));
        // 2.4 GHz preferred: channel 1 always ok at 20 MHz
        let c24 = cfg("bands = [\"2.4\"]");
        let w = phy(&[], &[], |_| {});
        assert!(scan_skippable(
            &c24,
            &candidates(&c24, &w, &BTreeMap::new())
        ));
        assert!(!scan_skippable(&c, &[]));
    }

    #[test]
    fn blocks_and_pairs() {
        assert_eq!(block80(157), Some(([149, 153, 157, 161], 155)));
        assert_eq!(block80(165), None);
        assert_eq!(pair40(153), Some(([149, 153], 151, -1)));
        assert_eq!(pair40(44), Some(([44, 48], 46, 1)));
    }
}
