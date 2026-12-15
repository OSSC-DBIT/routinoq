//! The WPA2 authenticator for one station: the 4-way handshake and the group key handshake
//! (IEEE 802.11-2020 12.7.6 and 12.7.7) for WPA2-PSK with CCMP, on an injected clock.
//!
//! Like hostapd: the ANonce stays the same for every retransmission of message 1 within one
//! handshake; every (re)transmission gets a new replay counter, and a reply is accepted for any
//! counter sent in the current stage; each message is sent at most [`MAX_SENDS`] times,
//! [`RETRY_MS`] apart. The PMKID KDE is never put in message 1 (it would let anyone who hears
//! message 1 attack the passphrase offline). Message 2 and 4 MICs are compared in constant time;
//! [`MAX_MIC_FAILURES`] wrong MICs end the handshake (a station with another passphrase).

use crate::native::crypto::{self, Gtk, NONCE_LEN, Pmk, Ptk, Secret, TK_LEN};
use crate::native::eapol::{self, KeyFrame};
use crate::native::frame;

/// Milliseconds on a monotonic clock (the caller's).
pub type Ms = u64;

/// Time to wait for the reply to an EAPOL-Key message before sending it again.
pub const RETRY_MS: Ms = 1000;
/// dot11RSNAConfigPairwiseUpdateCount / GroupUpdateCount (hostapd's default 4).
pub const MAX_SENDS: u8 = 4;
/// Wrong MICs in one handshake before giving up (each one is a passphrase guess).
pub const MAX_MIC_FAILURES: u8 = 2;

/// The group key as the authenticator hands it out.
pub struct GroupKey<'a> {
    /// Key index, 1 or 2.
    pub id: u8,
    pub key: &'a Gtk,
    /// The GTK's current transmit sequence counter (RSC), little-endian as in the frame.
    pub rsc: [u8; 8],
}

/// What the BSS supplies for message 3.
pub struct Keys<'a> {
    pub pmk: &'a Pmk,
    /// The AP's RSNE, byte for byte as in its beacons and probe responses.
    pub ap_rsne: &'a [u8],
    pub gtk: GroupKey<'a>,
}

/// Why a handshake ended without success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// No valid reply to message 1 or 3 after [`MAX_SENDS`] transmissions. `bad_mic`: at least
    /// one reply had a wrong MIC (most likely a wrong passphrase).
    Timeout { bad_mic: bool },
    /// [`MAX_MIC_FAILURES`] replies with a wrong MIC.
    WrongPassphrase,
    /// The RSNE in message 2 is not the one from the (re)association request.
    RsneMismatch,
    /// No valid reply to group message 1.
    GroupTimeout,
}

impl Failure {
    /// The deauthentication reason code (IEEE 802.11-2020 Table 9-49).
    pub fn reason(self) -> u16 {
        match self {
            Failure::Timeout { .. } | Failure::WrongPassphrase => frame::REASON_4WAY_TIMEOUT,
            Failure::RsneMismatch => frame::REASON_IE_IN_4WAY_DIFFERS,
            Failure::GroupTimeout => frame::REASON_GROUP_TIMEOUT,
        }
    }
    /// Does this failure count against the station for the brute-force backoff?
    pub fn suspicious(self) -> bool {
        matches!(
            self,
            Failure::WrongPassphrase | Failure::Timeout { bad_mic: true }
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    /// Send this EAPOL PDU to the station.
    Send(Vec<u8>),
    /// Message 4 is valid: install `tk` as the station's pairwise key, then authorize it.
    Complete(Secret<TK_LEN>),
    /// Group message 2 is valid.
    GroupDone,
    /// The frame was dropped (logged at debug).
    Ignored(&'static str),
    Failed(Failure),
}

#[derive(Debug)]
enum Phase {
    Idle,
    /// Message 1 sent; `template` is re-sent with a new replay counter on timeout.
    Msg1,
    /// Message 3 sent (PTK derived from the accepted message 2).
    Msg3,
    Done,
    /// Group message 1 sent with key id `id`.
    Group {
        id: u8,
    },
    Failed,
}

pub struct Authenticator {
    aa: [u8; 6],
    spa: [u8; 6],
    anonce: [u8; NONCE_LEN],
    /// The station's RSNE from its (re)association request.
    sta_rsne: Vec<u8>,
    next_replay: u64,
    phase: Phase,
    /// The message of the current stage, re-signed for every retransmission.
    template: Option<KeyFrame>,
    /// Replay counters sent in the current stage.
    replays: Vec<u64>,
    sends: u8,
    deadline: Option<Ms>,
    mic_failures: u8,
    ptk: Option<Ptk>,
    /// Key id of the GTK in the last message 3 (or group message 1).
    gtk_id: Option<u8>,
}

impl Authenticator {
    pub fn new(aa: [u8; 6], spa: [u8; 6], sta_rsne: Vec<u8>, anonce: [u8; NONCE_LEN]) -> Self {
        Authenticator {
            aa,
            spa,
            anonce,
            sta_rsne,
            next_replay: 1,
            phase: Phase::Idle,
            template: None,
            replays: Vec::new(),
            sends: 0,
            deadline: None,
            mic_failures: 0,
            ptk: None,
            gtk_id: None,
        }
    }

    /// Message 1: Pairwise, Ack, key length 16, ANonce, no MIC, no key data.
    pub fn start(&mut self, now: Ms) -> Vec<u8> {
        let mut m1 = KeyFrame::new(eapol::KI_VERSION_2 | eapol::KI_PAIRWISE | eapol::KI_ACK, 0);
        m1.key_len = TK_LEN as u16;
        m1.nonce = self.anonce;
        self.phase = Phase::Msg1;
        self.enter_stage(m1);
        self.transmit(now)
    }

    pub fn deadline(&self) -> Option<Ms> {
        self.deadline
    }

    #[cfg(test)]
    pub fn is_done(&self) -> bool {
        matches!(self.phase, Phase::Done)
    }

    pub fn in_group_handshake(&self) -> bool {
        matches!(self.phase, Phase::Group { .. })
    }

    /// Key id of the GTK the station was last given.
    pub fn gtk_id(&self) -> Option<u8> {
        self.gtk_id
    }

    fn enter_stage(&mut self, template: KeyFrame) {
        self.template = Some(template);
        self.replays.clear();
        self.sends = 0;
    }

    /// (Re)send the current stage's message with a fresh replay counter.
    fn transmit(&mut self, now: Ms) -> Vec<u8> {
        let replay = self.next_replay;
        self.next_replay += 1;
        self.replays.push(replay);
        self.sends += 1;
        self.deadline = Some(now + RETRY_MS);
        let Some(t) = self.template.as_mut() else {
            return Vec::new();
        };
        t.replay = replay;
        match (&self.ptk, t.has(eapol::KI_MIC)) {
            (Some(ptk), true) => t.encode_signed(&ptk.kck),
            _ => t.encode(),
        }
    }

    /// Retransmit or give up once the deadline has passed.
    pub fn on_timer(&mut self, now: Ms) -> Outcome {
        match self.deadline {
            Some(d) if now >= d => {}
            _ => return Outcome::Nothing,
        }
        if self.sends < MAX_SENDS {
            return Outcome::Send(self.transmit(now));
        }
        let failure = match self.phase {
            Phase::Group { .. } => Failure::GroupTimeout,
            _ => Failure::Timeout {
                bad_mic: self.mic_failures > 0,
            },
        };
        self.fail();
        Outcome::Failed(failure)
    }

    /// An EAPOL-Start from the station while it waits for message 1: send it again now
    /// (within the same retransmission budget).
    pub fn on_start(&mut self, now: Ms) -> Outcome {
        if matches!(self.phase, Phase::Msg1) && self.sends < MAX_SENDS {
            Outcome::Send(self.transmit(now))
        } else {
            Outcome::Ignored("EAPOL-Start outside message 1")
        }
    }

    fn fail(&mut self) {
        self.phase = Phase::Failed;
        self.deadline = None;
        self.template = None;
    }

    /// A message 2 whose MIC does not verify: a passphrase guess.
    fn mic_failure(&mut self) -> Outcome {
        self.mic_failures += 1;
        if self.mic_failures >= MAX_MIC_FAILURES {
            self.fail();
            Outcome::Failed(Failure::WrongPassphrase)
        } else {
            Outcome::Ignored("wrong MIC")
        }
    }

    /// An EAPOL-Key frame from the station.
    pub fn on_eapol(&mut self, now: Ms, pdu: &[u8], keys: &Keys) -> Outcome {
        let Ok(k) = KeyFrame::parse(pdu) else {
            return Outcome::Ignored("not a valid EAPOL-Key frame");
        };
        if k.descriptor_version() != eapol::KI_VERSION_2 {
            return Outcome::Ignored("key descriptor version is not 2");
        }
        if k.has(eapol::KI_REQUEST) {
            return Outcome::Ignored("EAPOL-Key request (not supported)");
        }
        if k.has(eapol::KI_ACK) || !k.has(eapol::KI_MIC) {
            return Outcome::Ignored("not a supplicant message (Ack set or MIC clear)");
        }
        if !self.replays.contains(&k.replay) {
            return Outcome::Ignored("unexpected replay counter");
        }
        let pairwise = k.has(eapol::KI_PAIRWISE);
        match self.phase {
            Phase::Msg1 if pairwise && !k.data.is_empty() => self.on_msg2(now, pdu, &k, keys),
            Phase::Msg3 if pairwise && k.data.is_empty() => {
                let Some(ptk) = self.ptk.as_ref() else {
                    return Outcome::Ignored("no PTK");
                };
                if !k.has(eapol::KI_SECURE) {
                    return Outcome::Ignored("message 4 without Secure");
                }
                // after a valid message 2 a wrong MIC is corruption or forgery, not a guess:
                // dropped, and message 3 is retransmitted on its timer
                if !eapol::verify_mic(pdu, &ptk.kck) {
                    return Outcome::Ignored("wrong MIC");
                }
                let tk = ptk.tk.clone();
                self.phase = Phase::Done;
                self.deadline = None;
                self.template = None;
                self.replays.clear();
                Outcome::Complete(tk)
            }
            Phase::Group { id } if !pairwise => {
                let Some(ptk) = self.ptk.as_ref() else {
                    return Outcome::Ignored("no PTK");
                };
                if !k.has(eapol::KI_SECURE) {
                    return Outcome::Ignored("group message 2 without Secure");
                }
                if !eapol::verify_mic(pdu, &ptk.kck) {
                    return Outcome::Ignored("wrong MIC");
                }
                self.phase = Phase::Done;
                self.gtk_id = Some(id);
                self.deadline = None;
                self.template = None;
                self.replays.clear();
                Outcome::GroupDone
            }
            _ => Outcome::Ignored("message not expected in this state"),
        }
    }

    fn on_msg2(&mut self, now: Ms, pdu: &[u8], k: &KeyFrame, keys: &Keys) -> Outcome {
        let ptk = crypto::derive_ptk(keys.pmk, &self.aa, &self.spa, &self.anonce, &k.nonce);
        if !eapol::verify_mic(pdu, &ptk.kck) {
            return self.mic_failure();
        }
        // only after the MIC: otherwise anyone could end the handshake with a forged frame
        if eapol::find_element(&k.data, 48) != Some(&self.sta_rsne[..]) {
            self.fail();
            return Outcome::Failed(Failure::RsneMismatch);
        }
        let mut data = keys.ap_rsne.to_vec();
        data.extend_from_slice(&eapol::gtk_kde(keys.gtk.id, keys.gtk.key.bytes()));
        eapol::pad(&mut data);
        let Some(wrapped) = crypto::aes_wrap(&ptk.kek, &data) else {
            self.fail();
            return Outcome::Failed(Failure::Timeout { bad_mic: false });
        };
        let mut m3 = KeyFrame::new(
            eapol::KI_VERSION_2
                | eapol::KI_PAIRWISE
                | eapol::KI_INSTALL
                | eapol::KI_ACK
                | eapol::KI_MIC
                | eapol::KI_SECURE
                | eapol::KI_ENCRYPTED,
            0,
        );
        m3.key_len = TK_LEN as u16;
        m3.nonce = self.anonce;
        m3.rsc = keys.gtk.rsc;
        m3.data = wrapped;
        self.ptk = Some(ptk);
        self.gtk_id = Some(keys.gtk.id);
        self.phase = Phase::Msg3;
        self.enter_stage(m3);
        Outcome::Send(self.transmit(now))
    }

    /// Group message 1 with a new GTK (only once the 4-way handshake is done); None otherwise.
    /// Key length 0 (the GTK length is in the KDE), as hostapd sends for RSN.
    pub fn start_group(&mut self, now: Ms, gtk: &GroupKey) -> Option<Vec<u8>> {
        if !matches!(self.phase, Phase::Done | Phase::Group { .. }) {
            return None;
        }
        let ptk = self.ptk.as_ref()?;
        let mut data = eapol::gtk_kde(gtk.id, gtk.key.bytes());
        eapol::pad(&mut data);
        let wrapped = crypto::aes_wrap(&ptk.kek, &data)?;
        let mut g1 = KeyFrame::new(
            eapol::KI_VERSION_2
                | eapol::KI_ACK
                | eapol::KI_MIC
                | eapol::KI_SECURE
                | eapol::KI_ENCRYPTED,
            0,
        );
        g1.rsc = gtk.rsc;
        g1.data = wrapped;
        self.phase = Phase::Group { id: gtk.id };
        self.enter_stage(g1);
        Some(self.transmit(now))
    }
}

/// A test-only supplicant (the station side), enough to run complete handshakes against the
/// authenticator: it checks everything a real supplicant checks on messages 1 and 3 and on group
/// message 1.
#[cfg(test)]
pub mod supplicant {
    use super::*;
    use crate::native::crypto::Pmk;

    pub struct Supplicant {
        pub pmk: Pmk,
        pub aa: [u8; 6],
        pub spa: [u8; 6],
        pub snonce: [u8; NONCE_LEN],
        pub rsne: Vec<u8>,
        /// The AP's RSNE from its beacon (msg 3 must carry the same).
        pub ap_rsne: Vec<u8>,
        pub anonce: Option<[u8; NONCE_LEN]>,
        pub ptk: Option<Ptk>,
        pub last_replay: Option<u64>,
        pub gtk: Option<(u8, Vec<u8>)>,
        pub rsc: Option<[u8; 8]>,
    }

    impl Supplicant {
        pub fn new(pmk: Pmk, aa: [u8; 6], spa: [u8; 6], rsne: Vec<u8>, ap_rsne: Vec<u8>) -> Self {
            Supplicant {
                pmk,
                aa,
                spa,
                snonce: [0x5a; NONCE_LEN],
                rsne,
                ap_rsne,
                anonce: None,
                ptk: None,
                last_replay: None,
                gtk: None,
                rsc: None,
            }
        }

        fn check_replay(&mut self, r: u64) -> Result<(), String> {
            if self.last_replay.is_some_and(|l| r <= l) {
                return Err(format!("replay counter {r} not increasing"));
            }
            self.last_replay = Some(r);
            Ok(())
        }

        pub fn on_msg1(&mut self, pdu: &[u8]) -> Result<Vec<u8>, String> {
            let k = KeyFrame::parse(pdu).map_err(|e| e.to_string())?;
            let want = eapol::KI_VERSION_2 | eapol::KI_PAIRWISE | eapol::KI_ACK;
            if k.key_info != want {
                return Err(format!("msg 1 key info {:#06x}", k.key_info));
            }
            if !k.data.is_empty() {
                return Err("msg 1 carries key data (PMKID?)".into());
            }
            self.check_replay(k.replay)?;
            self.anonce = Some(k.nonce);
            let ptk = crypto::derive_ptk(&self.pmk, &self.aa, &self.spa, &k.nonce, &self.snonce);
            let mut m2 = KeyFrame::new(
                eapol::KI_VERSION_2 | eapol::KI_PAIRWISE | eapol::KI_MIC,
                k.replay,
            );
            m2.version = 1;
            m2.nonce = self.snonce;
            m2.data = self.rsne.clone();
            let out = m2.encode_signed(&ptk.kck);
            self.ptk = Some(ptk);
            Ok(out)
        }

        pub fn on_msg3(&mut self, pdu: &[u8]) -> Result<Vec<u8>, String> {
            let k = KeyFrame::parse(pdu).map_err(|e| e.to_string())?;
            let ptk = self.ptk.clone().ok_or("msg 3 before msg 1")?;
            let want = eapol::KI_VERSION_2
                | eapol::KI_PAIRWISE
                | eapol::KI_INSTALL
                | eapol::KI_ACK
                | eapol::KI_MIC
                | eapol::KI_SECURE
                | eapol::KI_ENCRYPTED;
            if k.key_info != want {
                return Err(format!("msg 3 key info {:#06x}", k.key_info));
            }
            if Some(k.nonce) != self.anonce {
                return Err("msg 3 ANonce differs from msg 1".into());
            }
            if !eapol::verify_mic(pdu, &ptk.kck) {
                return Err("msg 3 MIC".into());
            }
            self.check_replay(k.replay)?;
            let plain = crypto::aes_unwrap(&ptk.kek, &k.data).ok_or("msg 3 key data unwrap")?;
            if eapol::find_element(&plain, 48) != Some(&self.ap_rsne[..]) {
                return Err("msg 3 RSNE differs from the beacon's".into());
            }
            self.gtk = Some(eapol::find_gtk(&plain).ok_or("msg 3 without GTK KDE")?);
            self.rsc = Some(k.rsc);
            let m4 = KeyFrame::new(
                eapol::KI_VERSION_2 | eapol::KI_PAIRWISE | eapol::KI_MIC | eapol::KI_SECURE,
                k.replay,
            );
            Ok(m4.encode_signed(&ptk.kck))
        }

        pub fn on_group1(&mut self, pdu: &[u8]) -> Result<Vec<u8>, String> {
            let k = KeyFrame::parse(pdu).map_err(|e| e.to_string())?;
            let ptk = self.ptk.clone().ok_or("group msg before the PTK")?;
            let want = eapol::KI_VERSION_2
                | eapol::KI_ACK
                | eapol::KI_MIC
                | eapol::KI_SECURE
                | eapol::KI_ENCRYPTED;
            if k.key_info != want {
                return Err(format!("group msg 1 key info {:#06x}", k.key_info));
            }
            if !eapol::verify_mic(pdu, &ptk.kck) {
                return Err("group msg 1 MIC".into());
            }
            self.check_replay(k.replay)?;
            let plain = crypto::aes_unwrap(&ptk.kek, &k.data).ok_or("group key data unwrap")?;
            self.gtk = Some(eapol::find_gtk(&plain).ok_or("no GTK KDE")?);
            let g2 = KeyFrame::new(
                eapol::KI_VERSION_2 | eapol::KI_MIC | eapol::KI_SECURE,
                k.replay,
            );
            Ok(g2.encode_signed(&ptk.kck))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::supplicant::Supplicant;
    use super::*;
    use crate::native::crypto::pmk_from_passphrase;
    use crate::native::testutil::*;

    const AA: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
    const SPA: [u8; 6] = [0x86, 0xd9, 0x87, 0xe8, 0x88, 0x80];
    const AP_RSNE: &str = "30140100000fac040100000fac040100000fac020c00";

    struct Fixture {
        pmk: Pmk,
        gtk: Gtk,
        ap_rsne: Vec<u8>,
    }

    impl Fixture {
        fn new() -> Self {
            Fixture {
                pmk: pmk_from_passphrase(b"correct horse", b"ardn5"),
                gtk: Secret::new([0x47; 16]),
                ap_rsne: hex(AP_RSNE),
            }
        }
        fn keys(&self) -> Keys<'_> {
            Keys {
                pmk: &self.pmk,
                ap_rsne: &self.ap_rsne,
                gtk: GroupKey {
                    id: 1,
                    key: &self.gtk,
                    rsc: [3, 0, 0, 0, 0, 0, 0, 0],
                },
            }
        }
        fn sta(&self, passphrase: &[u8]) -> Supplicant {
            Supplicant::new(
                pmk_from_passphrase(passphrase, b"ardn5"),
                AA,
                SPA,
                hex(HARKONEN_RSNE),
                self.ap_rsne.clone(),
            )
        }
    }

    fn sent(o: Outcome) -> Vec<u8> {
        match o {
            Outcome::Send(f) => f,
            other => panic!("expected a frame, got {other:?}"),
        }
    }

    #[test]
    fn full_four_way_and_group_handshake() {
        let fx = Fixture::new();
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"correct horse");
        let m1 = a.start(0);
        assert_eq!(a.deadline(), Some(RETRY_MS));
        let m2 = s.on_msg1(&m1).unwrap();
        let m3 = sent(a.on_eapol(5, &m2, &fx.keys()));
        let m4 = s.on_msg3(&m3).unwrap();
        // both sides hold the same PTK; the station got the GTK, its id and the RSC
        let tk = match a.on_eapol(10, &m4, &fx.keys()) {
            Outcome::Complete(tk) => tk,
            o => panic!("{o:?}"),
        };
        assert_eq!(&tk, &s.ptk.as_ref().unwrap().tk);
        assert_eq!(s.gtk, Some((1, vec![0x47; 16])));
        assert_eq!(s.rsc, Some([3, 0, 0, 0, 0, 0, 0, 0]));
        assert!(a.is_done() && a.deadline().is_none());
        // key info and key length on the wire, as hostapd sends them
        let k1 = KeyFrame::parse(&m1).unwrap();
        assert_eq!((k1.key_info, k1.key_len, k1.version), (0x008a, 16, 2));
        let k3 = KeyFrame::parse(&m3).unwrap();
        assert_eq!((k3.key_info, k3.key_len), (0x13ca, 16));
        assert!(k3.replay > k1.replay);
        // a late duplicate of message 4 is ignored
        assert!(matches!(
            a.on_eapol(11, &m4, &fx.keys()),
            Outcome::Ignored(_)
        ));

        // group key handshake with a new GTK at index 2
        let new = Secret::new([0x99; 16]);
        let g1 = a
            .start_group(
                20,
                &GroupKey {
                    id: 2,
                    key: &new,
                    rsc: [0; 8],
                },
            )
            .unwrap();
        assert!(a.in_group_handshake());
        let kg = KeyFrame::parse(&g1).unwrap();
        assert_eq!((kg.key_info, kg.key_len), (0x1382, 0));
        let g2 = s.on_group1(&g1).unwrap();
        assert_eq!(a.on_eapol(25, &g2, &fx.keys()), Outcome::GroupDone);
        assert_eq!(s.gtk, Some((2, vec![0x99; 16])));
        assert_eq!(a.gtk_id(), Some(2));
        assert!(a.is_done());
    }

    #[test]
    fn wrong_passphrase_is_rejected_and_ends_the_handshake() {
        let fx = Fixture::new();
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"wrong horse");
        let m1 = a.start(0);
        let m2 = s.on_msg1(&m1).unwrap();
        assert_eq!(
            a.on_eapol(1, &m2, &fx.keys()),
            Outcome::Ignored("wrong MIC")
        );
        // the station tries again after the retransmission of message 1
        let m1b = sent(a.on_timer(RETRY_MS));
        assert_eq!(KeyFrame::parse(&m1b).unwrap().nonce, [0xa1; 32]); // same ANonce
        let m2b = s.on_msg1(&m1b).unwrap();
        assert_eq!(
            a.on_eapol(RETRY_MS + 1, &m2b, &fx.keys()),
            Outcome::Failed(Failure::WrongPassphrase)
        );
        assert!(Failure::WrongPassphrase.suspicious());
        assert_eq!(Failure::WrongPassphrase.reason(), 15);
        // nothing more is sent afterwards
        assert_eq!(a.on_timer(10 * RETRY_MS), Outcome::Nothing);
    }

    #[test]
    fn tampered_mic_and_replay_counter_are_ignored() {
        let fx = Fixture::new();
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"correct horse");
        let m1 = a.start(0);
        let m2 = s.on_msg1(&m1).unwrap();
        // tampered: one bit of the SNonce
        let mut bad = m2.clone();
        bad[20] ^= 1;
        assert_eq!(
            a.on_eapol(1, &bad, &fx.keys()),
            Outcome::Ignored("wrong MIC")
        );
        // a replay counter the authenticator never sent
        let mut k = KeyFrame::parse(&m2).unwrap();
        k.replay = 99;
        let ptk = s.ptk.clone().unwrap();
        assert_eq!(
            a.on_eapol(2, &k.encode_signed(&ptk.kck), &fx.keys()),
            Outcome::Ignored("unexpected replay counter")
        );
        // the genuine message 2 still completes the stage
        let m3 = sent(a.on_eapol(3, &m2, &fx.keys()));
        let m4 = s.on_msg3(&m3).unwrap();
        // message 4 with a stale replay counter (message 1's) is ignored
        let mut k4 = KeyFrame::parse(&m4).unwrap();
        k4.replay = KeyFrame::parse(&m1).unwrap().replay;
        assert_eq!(
            a.on_eapol(4, &k4.encode_signed(&ptk.kck), &fx.keys()),
            Outcome::Ignored("unexpected replay counter")
        );
        // message 4 with a broken MIC is ignored once
        let mut b4 = m4.clone();
        b4[85] ^= 0x10;
        assert_eq!(
            a.on_eapol(5, &b4, &fx.keys()),
            Outcome::Ignored("wrong MIC")
        );
        assert!(matches!(
            a.on_eapol(6, &m4, &fx.keys()),
            Outcome::Complete(_)
        ));
    }

    #[test]
    fn rsne_mismatch_after_a_valid_mic_fails_with_reason_17() {
        let fx = Fixture::new();
        // the association request carried RSN capabilities 0x000c, message 2 says 0x0001
        let mut a = Authenticator::new(AA, SPA, hex(AP_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"correct horse");
        let m2 = s.on_msg1(&a.start(0)).unwrap();
        assert_eq!(
            a.on_eapol(1, &m2, &fx.keys()),
            Outcome::Failed(Failure::RsneMismatch)
        );
        assert_eq!(Failure::RsneMismatch.reason(), 17);
    }

    #[test]
    fn retransmissions_and_timeouts() {
        let fx = Fixture::new();
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut replays = vec![KeyFrame::parse(&a.start(0)).unwrap().replay];
        assert_eq!(a.on_timer(RETRY_MS - 1), Outcome::Nothing);
        for i in 1..MAX_SENDS as u64 {
            let f = sent(a.on_timer(i * RETRY_MS));
            replays.push(KeyFrame::parse(&f).unwrap().replay);
        }
        replays.dedup();
        assert_eq!(replays.len(), MAX_SENDS as usize); // a new counter every time
        assert_eq!(
            a.on_timer(MAX_SENDS as u64 * RETRY_MS),
            Outcome::Failed(Failure::Timeout { bad_mic: false })
        );
        assert!(!Failure::Timeout { bad_mic: false }.suspicious());

        // a reply to the first message 1 is still accepted after retransmissions
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"correct horse");
        let first = a.start(0);
        let _second = sent(a.on_timer(RETRY_MS));
        let m2 = s.on_msg1(&first).unwrap();
        let m3 = sent(a.on_eapol(RETRY_MS + 5, &m2, &fx.keys()));
        // message 3 is retransmitted with new counters and a valid MIC; the station accepts
        // the retransmission
        let m3b = sent(a.on_timer(2 * RETRY_MS + 5));
        assert!(KeyFrame::parse(&m3b).unwrap().replay > KeyFrame::parse(&m3).unwrap().replay);
        let m4 = s.on_msg3(&m3b).unwrap();
        assert!(matches!(
            a.on_eapol(2 * RETRY_MS + 6, &m4, &fx.keys()),
            Outcome::Complete(_)
        ));

        // no message 4 at all: message 3 is sent MAX_SENDS times, then the handshake fails
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"correct horse");
        let m2 = s.on_msg1(&a.start(0)).unwrap();
        sent(a.on_eapol(1, &m2, &fx.keys()));
        let mut t = 1;
        for _ in 1..MAX_SENDS {
            t += RETRY_MS;
            sent(a.on_timer(t));
        }
        t += RETRY_MS;
        assert_eq!(
            a.on_timer(t),
            Outcome::Failed(Failure::Timeout { bad_mic: false })
        );

        // group handshake timeout
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        let mut s = fx.sta(b"correct horse");
        let m2 = s.on_msg1(&a.start(0)).unwrap();
        let m4 = s.on_msg3(&sent(a.on_eapol(1, &m2, &fx.keys()))).unwrap();
        assert!(matches!(
            a.on_eapol(2, &m4, &fx.keys()),
            Outcome::Complete(_)
        ));
        let g = GroupKey {
            id: 2,
            key: &fx.gtk,
            rsc: [0; 8],
        };
        a.start_group(10, &g).unwrap();
        let mut t = 10;
        for _ in 1..MAX_SENDS {
            t += RETRY_MS;
            sent(a.on_timer(t));
        }
        assert_eq!(
            a.on_timer(t + RETRY_MS),
            Outcome::Failed(Failure::GroupTimeout)
        );
        assert_eq!(Failure::GroupTimeout.reason(), 16);
    }

    #[test]
    fn frames_in_the_wrong_state_or_shape_are_ignored() {
        let fx = Fixture::new();
        let mut a = Authenticator::new(AA, SPA, hex(HARKONEN_RSNE), [0xa1; 32]);
        // nothing sent yet: every counter is unexpected
        assert!(matches!(
            a.on_eapol(0, &harkonen_msg2(), &fx.keys()),
            Outcome::Ignored(_)
        ));
        // no group handshake before the 4-way handshake is done
        let g = GroupKey {
            id: 2,
            key: &fx.gtk,
            rsc: [0; 8],
        };
        assert!(a.start_group(0, &g).is_none());
        let mut s = fx.sta(b"correct horse");
        let m1 = a.start(0);
        let m2 = s.on_msg1(&m1).unwrap();
        // an Ack-bit frame (an authenticator's), a request, junk
        let mut k = KeyFrame::parse(&m2).unwrap();
        k.key_info |= eapol::KI_ACK;
        assert!(matches!(
            a.on_eapol(1, &k.encode(), &fx.keys()),
            Outcome::Ignored(_)
        ));
        let mut r = KeyFrame::parse(&m2).unwrap();
        r.key_info |= eapol::KI_REQUEST;
        assert!(matches!(
            a.on_eapol(1, &r.encode(), &fx.keys()),
            Outcome::Ignored(_)
        ));
        let mut v1 = KeyFrame::parse(&m2).unwrap();
        v1.key_info = (v1.key_info & !eapol::KI_VERSION_MASK) | 1; // HMAC-MD5/RC4 (TKIP)
        assert!(matches!(
            a.on_eapol(1, &v1.encode(), &fx.keys()),
            Outcome::Ignored(_)
        ));
        assert!(matches!(
            a.on_eapol(1, b"\x02\x03\x00", &fx.keys()),
            Outcome::Ignored(_)
        ));
        // EAPOL-Start while waiting for message 2 re-sends message 1 at once
        let again = sent(a.on_start(2));
        assert_eq!(KeyFrame::parse(&again).unwrap().nonce, [0xa1; 32]);
        // the real message 2 (for the first counter) still works
        let m3 = sent(a.on_eapol(3, &m2, &fx.keys()));
        // message 2 again while waiting for message 4: ignored
        assert!(matches!(
            a.on_eapol(4, &m2, &fx.keys()),
            Outcome::Ignored(_)
        ));
        assert!(matches!(a.on_start(4), Outcome::Ignored(_)));
        let m4 = s.on_msg3(&m3).unwrap();
        assert!(matches!(
            a.on_eapol(5, &m4, &fx.keys()),
            Outcome::Complete(_)
        ));
    }
}
