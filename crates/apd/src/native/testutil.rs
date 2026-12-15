//! Shared test data and helpers for the native backend's tests.

pub fn hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

pub fn arr<const N: usize>(s: &str) -> [u8; N] {
    hex(s).try_into().unwrap()
}

/// A real WPA2-PSK/CCMP handshake: aircrack-ng's test/cryptounittest/test-calc-ptk.c and
/// test-calc-mic.c (capture "Harkonen", passphrase "12345678"; AP 00:14:6c:7e:40:80,
/// STA 00:13:46:fe:32:0c). PMK, PTK (first 48 octets: KCK|KEK|TK) and the MIC of message 2.
pub const HARKONEN_AA: &str = "00146c7e4080";
pub const HARKONEN_SPA: &str = "001346fe320c";
pub const HARKONEN_ANONCE: &str =
    "225854b0444de3af06d1492b852984f04cf6274c0e3218b8681756864db7a055";
pub const HARKONEN_SNONCE: &str =
    "59168bc3a5df18d71efb6423f340088dab9e1ba2bbc58659e07b3764b0de8570";
/// The station's RSNE in that message 2 (CCMP/CCMP/PSK, RSN capabilities 0x0001).
pub const HARKONEN_RSNE: &str = "30140100000fac040100000fac040100000fac020100";
pub const HARKONEN_MIC: &str = "d5355382b8a9b806dcaf99cdaf564eb6";

/// Message 2 of 4 as captured (121 octets), MIC field zeroed.
pub fn harkonen_msg2_zero_mic() -> Vec<u8> {
    hex(&format!(
        "0103007502010a00100000000000000001{HARKONEN_SNONCE}{}{}{}{}0016{HARKONEN_RSNE}",
        "00".repeat(16),
        "00".repeat(8),
        "00".repeat(8),
        "00".repeat(16),
    ))
}

/// The same message 2 with its captured MIC in place.
pub fn harkonen_msg2() -> Vec<u8> {
    let mut f = harkonen_msg2_zero_mic();
    f[81..97].copy_from_slice(&hex(HARKONEN_MIC));
    f
}

/// Management frames captured on the air, from aircrack-ng's test captures
/// (github.com/aircrack-ng/aircrack-ng, test/*.cap, *.pcap); radiotap headers removed and,
/// where the capture kept it, the 4-octet FCS stripped.
pub mod captured {
    /// wpa2-psk-linksys.cap: open-system Authentication request (alg 0, seq 1).
    pub const AUTH_REQ_LINKSYS: &str =
        "b0003a01000b86c2a4850013ce5598ef000b86c2a485309f000001000000";
    /// wpa2-psk-linksys.cap: Association Request from an 802.11b-only WPA2 station (rates 1, 2,
    /// 5.5, 11 Mbit/s; RSNE CCMP/PSK, capabilities 0x0028).
    pub const ASSOC_REQ_LINKSYS_11B: &str = concat!(
        "00003a01000b86c2a4850013ce5598ef000b86c2a485409f11040a0000076c696e6b737973",
        "010482840b1630140100000fac040100000fac040100000fac022800"
    );
    /// test1.pcap: Association Request from a 2.4 GHz HT station to SSID "Smile)" (rates and
    /// extended rates, RSNE CCMP/PSK, HT Capabilities, WMM Information). FCS stripped.
    pub const ASSOC_REQ_SMILE: &str = concat!(
        "00003a01f81a67e505627c64568ad67cf81a67e505625083311401000006536d696c6529",
        "010882848b960c12182432043048606c30140100000fac040100000fac040100000fac020000",
        "2d1aad011fffff000000000000000000000000000000000000000000dd070050f202000100"
    );
    /// n-02.cap: Association Request from a 5 GHz VHT station that picked AKM 00-0f-ac:6
    /// (PSK-SHA256) with MFP capable (RSN capabilities 0x008c).
    pub const ASSOC_REQ_N02_PSK_SHA256: &str = concat!(
        "00003c00b0b98a568dea2cf0a2ddbcd0b0b98a568dea308e1101140000054e65686562",
        "01088c129824b048606c21020213240a24043404640c9504a501",
        "30140100000fac040100000fac040100000fac068c00",
        "2d1a630017ff000000000000000000000000000000000000000000007f080400000000000040",
        "bf0c3250800ffeff0000feff0000dd0b0017f20a00010400000000dd09001018020000100000",
        "dd070050f202000100"
    );
    /// n-02.cap: the same station's Reassociation Request (current AP b0:b9:8a:56:8d:eb).
    pub const REASSOC_REQ_N02: &str = concat!(
        "20003c00b0b98a568dea2cf0a2ddbcd0b0b98a568dea009311011400b0b98a568deb00054e65686562",
        "01088c129824b048606c21020213240a24043404640c9504a501",
        "30140100000fac040100000fac040100000fac068c00",
        "2d1a630017ff000000000000000000000000000000000000000000007f080400000000000040",
        "bf0c3250800ffeff0000feff0000dd0b0017f20a00010400000000dd09001018020100100000",
        "dd070050f202000100"
    );
    /// capture_wds-01.cap: Association Request from a 5 GHz HT station to SSID "test1"
    /// (OFDM rates, power capability, supported channels, RSNE CCMP/PSK, HT, Extended
    /// Capabilities, Supported Operating Classes, WMM Information).
    pub const ASSOC_REQ_WDS_5G: &str = concat!(
        "00003c00001122000000001122000001001122000000a01611010a000005746573743101080c1218243048606c",
        "210200152430240128012c013001340138013c014001640168016c017001740178017c018001840188018c01",
        "950199019d01a101a501",
        "30140100000fac040100000fac040100000fac020000",
        "2d1aef111bffffff00000000000000000001000000000000000000007f080000000000000040",
        "3b0e79737475767778797a7b7c7d7e7fdd070050f202000100"
    );
    /// wpa3-psk.pcap: Association Request from a WPA3-only station (AKM SAE, MFP required).
    pub const ASSOC_REQ_WPA3: &str = concat!(
        "00003a01020000000000020000000100020000000000d00031040500000c575041332d4e6574776f726b",
        "010802040b160c12182432043048606c301a0100000fac040100000fac040100000fac08c0000000000fac06",
        "7f0804000000000000403b155151525354737475767778797a7b7c7d7e7f808182"
    );
}
