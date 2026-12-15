//! Constants from the Linux uapi headers (linux/netlink.h, genetlink.h, rtnetlink.h, if_addr.h,
//! if.h, nl80211.h). Generated from the headers and checked against them; do not edit by hand.
#![allow(missing_docs)]

// netlink header (linux/netlink.h)
pub const NLM_F_REQUEST: u16 = 1;
pub const NLM_F_MULTI: u16 = 2;
pub const NLM_F_ACK: u16 = 4;
pub const NLM_F_DUMP: u16 = 768;
pub const NLM_F_REPLACE: u16 = 256;
pub const NLM_F_EXCL: u16 = 512;
pub const NLM_F_CREATE: u16 = 1024;
pub const NLMSG_NOOP: u16 = 1;
pub const NLMSG_ERROR: u16 = 2;
pub const NLMSG_DONE: u16 = 3;
pub const NLMSG_OVERRUN: u16 = 4;
pub const NLA_F_NESTED: u16 = 32768;
pub const NLA_F_NET_BYTEORDER: u16 = 16384;

// netlink protocols and socket options (linux/netlink.h)
pub const NETLINK_ROUTE: i32 = 0;
pub const NETLINK_GENERIC: i32 = 16;
pub const NETLINK_ADD_MEMBERSHIP: i32 = 1;
pub const NETLINK_CAP_ACK: i32 = 10;
pub const NETLINK_EXT_ACK: i32 = 11;

// generic netlink controller (linux/genetlink.h)
pub const GENL_ID_CTRL: u16 = 16;
pub const CTRL_ATTR_FAMILY_ID: u16 = 1;
pub const CTRL_ATTR_FAMILY_NAME: u16 = 2;
pub const CTRL_ATTR_MCAST_GROUPS: u16 = 7;
pub const CTRL_ATTR_MCAST_GRP_NAME: u16 = 1;
pub const CTRL_ATTR_MCAST_GRP_ID: u16 = 2;

// generic netlink controller commands
pub const CTRL_CMD_GETFAMILY: u8 = 3;

// rtnetlink (linux/rtnetlink.h, linux/if_addr.h, linux/if.h)
pub const RTM_NEWLINK: u16 = 16;
pub const RTM_NEWADDR: u16 = 20;
pub const RTM_DELADDR: u16 = 21;
pub const IFA_ADDRESS: u16 = 1;
pub const IFA_LOCAL: u16 = 2;
pub const IFA_BROADCAST: u16 = 4;

// rtnetlink scope / link flags
pub const RT_SCOPE_UNIVERSE: u32 = 0;
pub const IFF_UP: u32 = 1;

// nl80211 commands
pub const CMD_GET_WIPHY: u8 = 1;
pub const CMD_NEW_WIPHY: u8 = 3;
pub const CMD_GET_INTERFACE: u8 = 5;
pub const CMD_SET_INTERFACE: u8 = 6;
pub const CMD_NEW_INTERFACE: u8 = 7;
pub const CMD_DEL_INTERFACE: u8 = 8;
pub const CMD_GET_STATION: u8 = 17;
pub const CMD_NEW_STATION: u8 = 19;
pub const CMD_SET_BSS: u8 = 25;
pub const CMD_REQ_SET_REG: u8 = 27;
pub const CMD_GET_REG: u8 = 31;
pub const CMD_GET_SCAN: u8 = 32;
pub const CMD_TRIGGER_SCAN: u8 = 33;
pub const CMD_NEW_SCAN_RESULTS: u8 = 34;
pub const CMD_SCAN_ABORTED: u8 = 35;
pub const CMD_REG_CHANGE: u8 = 36;
pub const CMD_WIPHY_REG_CHANGE: u8 = 113;
pub const CMD_ABORT_SCAN: u8 = 114;

// nl80211 attributes
pub const ATTR_WIPHY: u16 = 1;
pub const ATTR_WIPHY_NAME: u16 = 2;
pub const ATTR_IFINDEX: u16 = 3;
pub const ATTR_IFNAME: u16 = 4;
pub const ATTR_IFTYPE: u16 = 5;
pub const ATTR_MAC: u16 = 6;
pub const ATTR_STA_INFO: u16 = 21;
pub const ATTR_WIPHY_BANDS: u16 = 22;
pub const ATTR_SUPPORTED_IFTYPES: u16 = 32;
pub const ATTR_REG_ALPHA2: u16 = 33;
pub const ATTR_REG_RULES: u16 = 34;
pub const ATTR_WIPHY_FREQ: u16 = 38;
pub const ATTR_GENERATION: u16 = 46;
pub const ATTR_BSS: u16 = 47;
pub const ATTR_REG_INITIATOR: u16 = 48;
pub const ATTR_REG_TYPE: u16 = 49;
pub const ATTR_SSID: u16 = 52;
pub const ATTR_SCAN_FREQUENCIES: u16 = 44;
pub const ATTR_SCAN_SSIDS: u16 = 45;
pub const ATTR_WIPHY_ANTENNA_AVAIL_TX: u16 = 113;
pub const ATTR_WIPHY_ANTENNA_AVAIL_RX: u16 = 114;
pub const ATTR_INTERFACE_COMBINATIONS: u16 = 120;
pub const ATTR_SOFTWARE_IFTYPES: u16 = 121;
pub const ATTR_SPLIT_WIPHY_DUMP: u16 = 174;
pub const ATTR_WDEV: u16 = 153;
pub const ATTR_USER_REG_HINT_TYPE: u16 = 154;
pub const ATTR_CHANNEL_WIDTH: u16 = 159;
pub const ATTR_CENTER_FREQ1: u16 = 160;
pub const ATTR_CENTER_FREQ2: u16 = 161;
pub const ATTR_WIPHY_TX_POWER_LEVEL: u16 = 98;
pub const ATTR_WIPHY_SELF_MANAGED_REG: u16 = 216;
pub const ATTR_SCAN_FLAGS: u16 = 158;
pub const ATTR_AP_ISOLATE: u16 = 96;

// nl80211 scan flags (enum nl80211_scan_flags)
pub const SCAN_FLAG_AP: u32 = 4;

// address family (sys/socket.h)
pub const AF_INET: u8 = 2;
pub const AF_UNSPEC: u8 = 0;

// nl80211 band attributes
pub const BAND_ATTR_FREQS: u16 = 1;
pub const BAND_ATTR_HT_CAPA: u16 = 4;
pub const BAND_ATTR_VHT_CAPA: u16 = 8;
pub const BAND_ATTR_IFTYPE_DATA: u16 = 9;

// nl80211 frequency attributes
pub const FREQUENCY_ATTR_FREQ: u16 = 1;
pub const FREQUENCY_ATTR_DISABLED: u16 = 2;
pub const FREQUENCY_ATTR_NO_IR: u16 = 3;
pub const FREQUENCY_ATTR_RADAR: u16 = 5;
pub const FREQUENCY_ATTR_MAX_TX_POWER: u16 = 6;
pub const FREQUENCY_ATTR_NO_HT40_MINUS: u16 = 9;
pub const FREQUENCY_ATTR_NO_HT40_PLUS: u16 = 10;
pub const FREQUENCY_ATTR_NO_80MHZ: u16 = 11;
pub const FREQUENCY_ATTR_NO_160MHZ: u16 = 12;
pub const FREQUENCY_ATTR_INDOOR_ONLY: u16 = 14;

// nl80211 interface combination attributes
pub const IFACE_COMB_LIMITS: u16 = 1;
pub const IFACE_COMB_MAXNUM: u16 = 2;
pub const IFACE_COMB_STA_AP_BI_MATCH: u16 = 3;
pub const IFACE_COMB_NUM_CHANNELS: u16 = 4;
pub const IFACE_LIMIT_MAX: u16 = 1;
pub const IFACE_LIMIT_TYPES: u16 = 2;

// nl80211 regulatory rule attributes
pub const ATTR_REG_RULE_FLAGS: u16 = 1;
pub const ATTR_FREQ_RANGE_START: u16 = 2;
pub const ATTR_FREQ_RANGE_END: u16 = 3;
pub const ATTR_FREQ_RANGE_MAX_BW: u16 = 4;
pub const ATTR_POWER_RULE_MAX_ANT_GAIN: u16 = 5;
pub const ATTR_POWER_RULE_MAX_EIRP: u16 = 6;

// nl80211 regulatory rule flags
pub const RRF_NO_OFDM: u32 = 1;
pub const RRF_NO_OUTDOOR: u32 = 8;
pub const RRF_DFS: u32 = 16;
pub const RRF_PTP_ONLY: u32 = 32;
pub const RRF_PTMP_ONLY: u32 = 64;
pub const RRF_NO_IR: u32 = 128;
pub const RRF_AUTO_BW: u32 = 2048;
pub const RRF_NO_HT40MINUS: u32 = 8192;
pub const RRF_NO_HT40PLUS: u32 = 16384;
pub const RRF_NO_80MHZ: u32 = 32768;
pub const RRF_NO_160MHZ: u32 = 65536;

// nl80211 BSS attributes
pub const BSS_BSSID: u16 = 1;
pub const BSS_FREQUENCY: u16 = 2;
pub const BSS_TSF: u16 = 3;
pub const BSS_BEACON_INTERVAL: u16 = 4;
pub const BSS_CAPABILITY: u16 = 5;
pub const BSS_INFORMATION_ELEMENTS: u16 = 6;
pub const BSS_SIGNAL_MBM: u16 = 7;
pub const BSS_SIGNAL_UNSPEC: u16 = 8;
pub const BSS_STATUS: u16 = 9;
pub const BSS_SEEN_MS_AGO: u16 = 10;
pub const BSS_BEACON_IES: u16 = 11;

// nl80211 station info attributes
pub const STA_INFO_INACTIVE_TIME: u16 = 1;
pub const STA_INFO_RX_BYTES: u16 = 2;
pub const STA_INFO_TX_BYTES: u16 = 3;
pub const STA_INFO_SIGNAL: u16 = 7;
pub const STA_INFO_TX_BITRATE: u16 = 8;
pub const STA_INFO_RX_BITRATE: u16 = 14;
pub const STA_INFO_CONNECTED_TIME: u16 = 16;
pub const STA_INFO_RX_BYTES64: u16 = 23;
pub const STA_INFO_TX_BYTES64: u16 = 24;
pub const STA_INFO_SIGNAL_AVG: u16 = 13;

// nl80211 rate info attributes
pub const RATE_INFO_BITRATE: u16 = 1;
pub const RATE_INFO_MCS: u16 = 2;
pub const RATE_INFO_40_MHZ_WIDTH: u16 = 3;
pub const RATE_INFO_SHORT_GI: u16 = 4;
pub const RATE_INFO_BITRATE32: u16 = 5;
pub const RATE_INFO_VHT_MCS: u16 = 6;
pub const RATE_INFO_VHT_NSS: u16 = 7;
pub const RATE_INFO_80_MHZ_WIDTH: u16 = 8;
pub const RATE_INFO_80P80_MHZ_WIDTH: u16 = 9;
pub const RATE_INFO_160_MHZ_WIDTH: u16 = 10;
pub const RATE_INFO_10_MHZ_WIDTH: u16 = 11;
pub const RATE_INFO_5_MHZ_WIDTH: u16 = 12;

// nl80211 interface types (enum nl80211_iftype)
pub const IFTYPE_UNSPECIFIED: u32 = 0;
pub const IFTYPE_ADHOC: u32 = 1;
pub const IFTYPE_STATION: u32 = 2;
pub const IFTYPE_AP: u32 = 3;
pub const IFTYPE_AP_VLAN: u32 = 4;
pub const IFTYPE_WDS: u32 = 5;
pub const IFTYPE_MONITOR: u32 = 6;
pub const IFTYPE_MESH_POINT: u32 = 7;
pub const IFTYPE_P2P_CLIENT: u32 = 8;
pub const IFTYPE_P2P_GO: u32 = 9;
pub const IFTYPE_P2P_DEVICE: u32 = 10;
pub const IFTYPE_OCB: u32 = 11;
pub const IFTYPE_NAN: u32 = 12;

// nl80211 bands (enum nl80211_band)
pub const BAND_2GHZ: u16 = 0;
pub const BAND_5GHZ: u16 = 1;
pub const BAND_60GHZ: u16 = 2;
pub const BAND_6GHZ: u16 = 3;

// nl80211 channel widths (enum nl80211_chan_width)
pub const CHAN_WIDTH_20_NOHT: u32 = 0;
pub const CHAN_WIDTH_20: u32 = 1;
pub const CHAN_WIDTH_40: u32 = 2;
pub const CHAN_WIDTH_80: u32 = 3;
pub const CHAN_WIDTH_80P80: u32 = 4;
pub const CHAN_WIDTH_160: u32 = 5;
pub const CHAN_WIDTH_5: u32 = 6;
pub const CHAN_WIDTH_10: u32 = 7;

// nl80211 regulatory initiators and user hint types
pub const REGDOM_SET_BY_CORE: u8 = 0;
pub const REGDOM_SET_BY_USER: u8 = 1;
pub const REGDOM_SET_BY_DRIVER: u8 = 2;
pub const REGDOM_SET_BY_COUNTRY_IE: u8 = 3;
pub const USER_REG_HINT_USER: u8 = 0;

// multicast group names (NL80211_MULTICAST_GROUP_*)
pub const MCGRP_CONFIG: &str = "config";
pub const MCGRP_SCAN: &str = "scan";
pub const MCGRP_REGULATORY: &str = "regulatory";
pub const MCGRP_MLME: &str = "mlme";

// ---------------------------------------------------------------------------------------------
// AP mode (apd's native backend). Checked against include/uapi/linux/nl80211.h (Linux master,
// 2026-12): enum nl80211_commands, nl80211_attrs, nl80211_key_attributes, nl80211_sta_flags,
// nl80211_sta_wme_attr, nl80211_band_attr, nl80211_bitrate_attr, nl80211_attr_cqm,
// nl80211_ext_feature_index, nl80211_feature_flags.

// nl80211 commands
pub const CMD_GET_KEY: u8 = 9;
pub const CMD_SET_KEY: u8 = 10;
pub const CMD_NEW_KEY: u8 = 11;
pub const CMD_DEL_KEY: u8 = 12;
pub const CMD_SET_BEACON: u8 = 14;
pub const CMD_START_AP: u8 = 15;
pub const CMD_STOP_AP: u8 = 16;
pub const CMD_SET_STATION: u8 = 18;
pub const CMD_DEL_STATION: u8 = 20;
pub const CMD_REGISTER_FRAME: u8 = 58;
pub const CMD_FRAME: u8 = 59;
pub const CMD_FRAME_TX_STATUS: u8 = 60;
pub const CMD_NOTIFY_CQM: u8 = 64;
pub const CMD_UNEXPECTED_FRAME: u8 = 83;
pub const CMD_PROBE_CLIENT: u8 = 84;
pub const CMD_UNEXPECTED_4ADDR_FRAME: u8 = 86;
pub const CMD_CH_SWITCH_NOTIFY: u8 = 88;
pub const CMD_CONN_FAILED: u8 = 91;
pub const CMD_CONTROL_PORT_FRAME: u8 = 129;
pub const CMD_CONTROL_PORT_FRAME_TX_STATUS: u8 = 139;

// nl80211 attributes
pub const ATTR_KEY_DATA: u16 = 7;
pub const ATTR_KEY_IDX: u16 = 8;
pub const ATTR_KEY_CIPHER: u16 = 9;
pub const ATTR_KEY_SEQ: u16 = 10;
pub const ATTR_KEY_DEFAULT: u16 = 11;
pub const ATTR_BEACON_INTERVAL: u16 = 12;
pub const ATTR_DTIM_PERIOD: u16 = 13;
pub const ATTR_BEACON_HEAD: u16 = 14;
pub const ATTR_BEACON_TAIL: u16 = 15;
pub const ATTR_STA_AID: u16 = 16;
pub const ATTR_STA_FLAGS: u16 = 17;
pub const ATTR_STA_LISTEN_INTERVAL: u16 = 18;
pub const ATTR_STA_SUPPORTED_RATES: u16 = 19;
pub const ATTR_BSS_CTS_PROT: u16 = 28;
pub const ATTR_BSS_SHORT_PREAMBLE: u16 = 29;
pub const ATTR_BSS_SHORT_SLOT_TIME: u16 = 30;
pub const ATTR_HT_CAPABILITY: u16 = 31;
pub const ATTR_BSS_BASIC_RATES: u16 = 36;
pub const ATTR_MGMT_SUBTYPE: u16 = 41;
pub const ATTR_IE: u16 = 42;
pub const ATTR_FRAME: u16 = 51;
pub const ATTR_AUTH_TYPE: u16 = 53;
pub const ATTR_REASON_CODE: u16 = 54;
pub const ATTR_KEY_TYPE: u16 = 55;
pub const ATTR_CIPHER_SUITES: u16 = 57;
pub const ATTR_STA_FLAGS2: u16 = 67;
pub const ATTR_CONTROL_PORT: u16 = 68;
pub const ATTR_PRIVACY: u16 = 70;
pub const ATTR_STATUS_CODE: u16 = 72;
pub const ATTR_CIPHER_SUITES_PAIRWISE: u16 = 73;
pub const ATTR_CIPHER_SUITE_GROUP: u16 = 74;
pub const ATTR_WPA_VERSIONS: u16 = 75;
pub const ATTR_AKM_SUITES: u16 = 76;
pub const ATTR_KEY: u16 = 80;
pub const ATTR_COOKIE: u16 = 88;
pub const ATTR_FRAME_MATCH: u16 = 91;
pub const ATTR_ACK: u16 = 92;
pub const ATTR_CQM: u16 = 94;
pub const ATTR_FRAME_TYPE: u16 = 101;
pub const ATTR_CONTROL_PORT_ETHERTYPE: u16 = 102;
pub const ATTR_CONTROL_PORT_NO_ENCRYPT: u16 = 103;
pub const ATTR_BSS_HT_OPMODE: u16 = 109;
pub const ATTR_KEY_DEFAULT_TYPES: u16 = 110;
pub const ATTR_HIDDEN_SSID: u16 = 126;
pub const ATTR_IE_PROBE_RESP: u16 = 127;
pub const ATTR_IE_ASSOC_RESP: u16 = 128;
pub const ATTR_STA_WME: u16 = 129;
pub const ATTR_SUPPORT_AP_UAPSD: u16 = 130;
pub const ATTR_DEVICE_AP_SME: u16 = 141;
pub const ATTR_DONT_WAIT_FOR_ACK: u16 = 142;
pub const ATTR_FEATURE_FLAGS: u16 = 143;
pub const ATTR_PROBE_RESP_OFFLOAD: u16 = 144;
pub const ATTR_PROBE_RESP: u16 = 145;
pub const ATTR_INACTIVITY_TIMEOUT: u16 = 150;
pub const ATTR_RX_SIGNAL_DBM: u16 = 151;
pub const ATTR_VHT_CAPABILITY: u16 = 157;
pub const ATTR_STA_CAPABILITY: u16 = 171;
pub const ATTR_STA_EXT_CAPABILITY: u16 = 172;
pub const ATTR_MAX_AP_ASSOC_STA: u16 = 202;
pub const ATTR_SOCKET_OWNER: u16 = 204;
pub const ATTR_EXT_FEATURES: u16 = 217;
pub const ATTR_STA_SUPPORT_P2P_PS: u16 = 228;
pub const ATTR_PAD: u16 = 229;
pub const ATTR_CONTROL_PORT_OVER_NL80211: u16 = 264;
pub const ATTR_CONTROL_PORT_NO_PREAUTH: u16 = 286;

// nested key attributes (enum nl80211_key_attributes)
pub const KEY_DATA: u16 = 1;
pub const KEY_IDX: u16 = 2;
pub const KEY_CIPHER: u16 = 3;
pub const KEY_SEQ: u16 = 4;
pub const KEY_DEFAULT: u16 = 5;
pub const KEY_DEFAULT_MGMT: u16 = 6;
pub const KEY_TYPE: u16 = 7;
pub const KEY_DEFAULT_TYPES: u16 = 8;
pub const KEY_DEFAULT_TYPE_UNICAST: u16 = 1;
pub const KEY_DEFAULT_TYPE_MULTICAST: u16 = 2;
pub const KEYTYPE_GROUP: u32 = 0;
pub const KEYTYPE_PAIRWISE: u32 = 1;

// station flags (enum nl80211_sta_flags; bits of struct nl80211_sta_flag_update)
pub const STA_FLAG_AUTHORIZED: u32 = 1;
pub const STA_FLAG_SHORT_PREAMBLE: u32 = 2;
pub const STA_FLAG_WME: u32 = 3;
pub const STA_FLAG_MFP: u32 = 4;
pub const STA_FLAG_AUTHENTICATED: u32 = 5;
pub const STA_FLAG_TDLS_PEER: u32 = 6;
pub const STA_FLAG_ASSOCIATED: u32 = 7;
pub const STA_WME_UAPSD_QUEUES: u16 = 1;
pub const STA_WME_MAX_SP: u16 = 2;
/// NL80211_P2P_PS_UNSUPPORTED
pub const P2P_PS_UNSUPPORTED: u8 = 0;

// authentication, WPA versions, hidden SSID
pub const AUTHTYPE_OPEN_SYSTEM: u32 = 0;
pub const WPA_VERSION_2: u32 = 2;
pub const HIDDEN_SSID_NOT_IN_USE: u32 = 0;

// band and bitrate attributes not listed above
pub const BAND_ATTR_RATES: u16 = 2;
pub const BAND_ATTR_HT_MCS_SET: u16 = 3;
pub const BAND_ATTR_HT_AMPDU_FACTOR: u16 = 5;
pub const BAND_ATTR_HT_AMPDU_DENSITY: u16 = 6;
pub const BAND_ATTR_VHT_MCS_SET: u16 = 7;
pub const BITRATE_ATTR_RATE: u16 = 1;

// CQM (connection quality monitor) attributes
pub const ATTR_CQM_PKT_LOSS_EVENT: u16 = 4;

// extended features (bit index into NL80211_ATTR_EXT_FEATURES)
pub const EXT_FEATURE_CONTROL_PORT_OVER_NL80211: u32 = 26;
pub const EXT_FEATURE_CONTROL_PORT_NO_PREAUTH: u32 = 42;
pub const EXT_FEATURE_CONTROL_PORT_OVER_NL80211_TX_STATUS: u32 = 48;

// feature flags (NL80211_ATTR_FEATURE_FLAGS)
pub const FEATURE_SK_TX_STATUS: u32 = 1 << 0;
pub const FEATURE_INACTIVITY_TIMER: u32 = 1 << 2;
pub const FEATURE_FULL_AP_CLIENT_STATE: u32 = 1 << 15;

// cipher suites (OUI 00-0f-ac)
pub const CIPHER_CCMP: u32 = 0x000f_ac04;
pub const AKM_PSK: u32 = 0x000f_ac02;

// ethertype of EAPOL (ETH_P_PAE)
pub const ETH_P_PAE: u16 = 0x888e;
