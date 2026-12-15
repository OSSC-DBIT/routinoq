//! The native AP backend (`backend = "native"`): a hostapd-equivalent for WPA2-Personal inside
//! apd, so one process runs both BSSes without wpa_supplicant.
//!
//! Pure parts (tested on any OS): [`crypto`] (PSK, PTK, MIC, key wrap), [`eapol`] (EAPOL-Key
//! frames), [`handshake`] (4-way and group key handshake per station), [`ie`] (information
//! elements: beacon, probe response, association response), [`frame`] (802.11 management
//! frames), [`bss`] (one BSS: station table, authentication, association, keys, timers, behind
//! the [`bss::Driver`] trait). Linux only: [`linux`] (nl80211 driver, EAPOL transports, event
//! loop) and [`daemon`] (apd's start-up and supervision with this backend).

pub mod bss;
pub mod crypto;
pub mod eapol;
pub mod frame;
pub mod handshake;
pub mod ie;
pub mod plan;

#[cfg(target_os = "linux")]
pub mod daemon;
#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(test)]
pub mod testutil;

/// A MAC address.
pub type Mac = [u8; 6];
