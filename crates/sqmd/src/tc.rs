//! tc over rtnetlink: the request bodies (struct tcmsg / struct ifinfomsg + attributes) for every
//! qdisc, class, filter and link sqmd creates, the qdisc dump parser, and the netlink error parser
//! (errno + extended ACK message). Pure functions, tested on any OS.
//!
//! Numbers and layouts are from the Linux uapi headers: rtnetlink.h (struct tcmsg, RTM_*),
//! pkt_sched.h (TC_H_*, struct tc_ratespec, struct tc_htb_opt/glob, TCA_HTB_*, TCA_FQ_CODEL_*,
//! TCA_CAKE_*), pkt_cls.h (TCA_ACT_*, TCA_MATCHALL_*, TCA_U32_*, struct tc_u32_sel/key, tc_gen,
//! TC_ACT_STOLEN), tc_act/tc_mirred.h (struct tc_mirred, TCA_EGRESS_REDIR), gen_stats.h
//! (TCA_STATS_*, struct gnet_stats_basic/queue), if_link.h (IFLA_*), netlink.h (struct nlmsgerr,
//! NLM_F_CAPPED/ACK_TLVS, NLMSGERR_ATTR_MSG). Units were checked against the kernel
//! (net/sched/sch_cake.c: base rate in bytes/s, rtt in µs; sch_htb.c: rate in bytes/s, buffer in
//! psched ticks = PSCHED_TICKS2NS(x) = x << 6 ns; sch_fq_codel.c: target/interval in µs) and against
//! what iproute2's tc sends (q_cake.c, q_htb.c, m_mirred.c, m_action.c, f_matchall.c, f_u32.c).
//! Nesting follows iproute2 exactly: TCA_OPTIONS and the action list without NLA_F_NESTED,
//! TCA_ACT_OPTIONS with it (the kernel parses action options strictly).

use nl80211::attr::{Attrs, Builder};

pub const RTM_NEWLINK: u16 = 16;
pub const RTM_DELLINK: u16 = 17;
pub const RTM_NEWQDISC: u16 = 36;
pub const RTM_DELQDISC: u16 = 37;
pub const RTM_GETQDISC: u16 = 38;
pub const RTM_NEWTCLASS: u16 = 40;
pub const RTM_NEWTFILTER: u16 = 44;

pub const TC_H_ROOT: u32 = 0xFFFF_FFFF;
pub const TC_H_INGRESS: u32 = 0xFFFF_FFF1;
/// "ffff:", the ingress qdisc's handle (and the parent of its filters)
pub const INGRESS_HANDLE: u32 = 0xFFFF_0000;
/// "5351:", sqmd's root qdisc (cake or htb) on the WAN and on the ifb. A distinctive major number,
/// so stale-state cleanup can never delete a root qdisc that someone else installed.
pub const ROOT_HANDLE: u32 = 0x5351_0000;
/// "5351:1", the single htb class of the fallback
pub const HTB_CLASS: u32 = 0x5351_0001;
/// "5352:", fq_codel under that class
pub const LEAF_HANDLE: u32 = 0x5352_0000;
/// filter priority (tc "prio 10", as sqm-scripts)
pub const FILTER_PRIO: u16 = 10;

const NLA_F_NESTED: u16 = 0x8000;
const TCA_KIND: u16 = 1;
const TCA_OPTIONS: u16 = 2;
const TCA_STATS: u16 = 3;
const TCA_STATS2: u16 = 7;
const TCA_STATS_BASIC: u16 = 1;
const TCA_STATS_QUEUE: u16 = 3;

pub const TCA_CAKE_BASE_RATE64: u16 = 2;
pub const TCA_CAKE_DIFFSERV_MODE: u16 = 3;
pub const TCA_CAKE_ATM: u16 = 4;
pub const TCA_CAKE_FLOW_MODE: u16 = 5;
pub const TCA_CAKE_OVERHEAD: u16 = 6;
pub const TCA_CAKE_RTT: u16 = 7;
pub const TCA_CAKE_NAT: u16 = 11;
pub const TCA_CAKE_RAW: u16 = 12;
pub const TCA_CAKE_WASH: u16 = 13;
pub const TCA_CAKE_MPU: u16 = 14;
pub const TCA_CAKE_INGRESS: u16 = 15;
pub const TCA_CAKE_ACK_FILTER: u16 = 16;
pub const CAKE_FLOW_DUAL_SRC: u32 = 5;
pub const CAKE_FLOW_DUAL_DST: u32 = 6;
pub const CAKE_FLOW_TRIPLE: u32 = 7;
pub const CAKE_ATM_NONE: u32 = 0;
pub const CAKE_ATM_ATM: u32 = 1;
pub const CAKE_ATM_PTM: u32 = 2;

pub const TCA_HTB_PARMS: u16 = 1;
pub const TCA_HTB_INIT: u16 = 2;
pub const TCA_HTB_RATE64: u16 = 6;
pub const TCA_HTB_CEIL64: u16 = 7;
pub const TC_HTB_PROTOVER: u32 = 3;
pub const TC_LINKLAYER_ETHERNET: u8 = 1;
pub const TC_LINKLAYER_ATM: u8 = 2;

pub const TCA_FQ_CODEL_TARGET: u16 = 1;
pub const TCA_FQ_CODEL_LIMIT: u16 = 2;
pub const TCA_FQ_CODEL_INTERVAL: u16 = 3;
pub const TCA_FQ_CODEL_ECN: u16 = 4;

pub const TCA_MATCHALL_ACT: u16 = 2;
pub const TCA_U32_SEL: u16 = 5;
pub const TCA_U32_ACT: u16 = 7;
pub const TC_U32_TERMINAL: u8 = 1;
pub const TCA_ACT_KIND: u16 = 1;
pub const TCA_ACT_OPTIONS: u16 = 2;
pub const TCA_MIRRED_PARMS: u16 = 2;
pub const TCA_EGRESS_REDIR: i32 = 1;
pub const TC_ACT_STOLEN: i32 = 4;
pub const ETH_P_ALL: u16 = 0x0003;

pub const IFLA_IFNAME: u16 = 3;
pub const IFLA_LINKINFO: u16 = 18;
pub const IFLA_IFALIAS: u16 = 20;
pub const IFLA_INFO_KIND: u16 = 1;
pub const IFF_UP: u32 = 1;
/// The ifalias sqmd puts on the ifb it creates; it only ever deletes an ifb carrying it.
pub const IFB_ALIAS: &str = "sqmd";

/// struct tcmsg: family, 3 pad bytes, ifindex, handle, parent, info (20 bytes).
pub fn tcmsg(ifindex: u32, handle: u32, parent: u32, info: u32) -> Vec<u8> {
    let mut v = vec![0u8; 4]; // AF_UNSPEC + padding
    v.extend_from_slice(&(ifindex as i32).to_ne_bytes());
    v.extend_from_slice(&handle.to_ne_bytes());
    v.extend_from_slice(&parent.to_ne_bytes());
    v.extend_from_slice(&info.to_ne_bytes());
    v
}

/// tcm_info for a filter: priority in the upper 16 bits, the protocol (network byte order, like
/// skb->protocol) in the lower 16 bits: TC_H_MAKE(prio << 16, htons(proto)).
pub fn filter_info(prio: u16, proto: u16) -> u32 {
    (u32::from(prio) << 16) | u32::from(proto.to_be())
}

fn with_kind(mut head: Vec<u8>, kind: &str, options: Option<&[u8]>) -> Vec<u8> {
    let mut b = Builder::new();
    b.string(TCA_KIND, kind);
    if let Some(o) = options {
        b.put(TCA_OPTIONS, o); // like iproute2: no NLA_F_NESTED on TCA_OPTIONS
    }
    head.extend_from_slice(b.bytes());
    head
}

/// RTM_NEWQDISC / RTM_NEWTCLASS body.
pub fn qdisc(ifindex: u32, parent: u32, handle: u32, kind: &str, options: Option<&[u8]>) -> Vec<u8> {
    with_kind(tcmsg(ifindex, handle, parent, 0), kind, options)
}

/// RTM_DELQDISC body: the qdisc at `parent`, only if its handle is `handle` (the kernel answers
/// EINVAL "Invalid handle" for someone else's qdisc and ENOENT for the default one).
pub fn del_qdisc(ifindex: u32, parent: u32, handle: u32) -> Vec<u8> {
    tcmsg(ifindex, handle, parent, 0)
}

/// RTM_GETQDISC dump request (all devices; filtered by ifindex when parsed).
pub fn dump_qdiscs() -> Vec<u8> {
    tcmsg(0, 0, 0, 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CakeOpts {
    /// bytes per second (tc "bandwidth" / 8)
    pub rate_bytes: u64,
    pub diffserv: u32,
    pub flow_mode: u32,
    pub atm: u32,
    /// None = raw (no overhead compensation)
    pub overhead: Option<i32>,
    pub mpu: u32,
    pub rtt_us: u32,
    pub nat: bool,
    pub wash: bool,
    pub ingress: bool,
    pub ack_filter: u32,
}

/// The contents of TCA_OPTIONS for cake, in iproute2's order.
pub fn cake_options(o: &CakeOpts) -> Vec<u8> {
    let mut b = Builder::new();
    b.put(TCA_CAKE_BASE_RATE64, &o.rate_bytes.to_ne_bytes())
        .u32(TCA_CAKE_DIFFSERV_MODE, o.diffserv)
        .u32(TCA_CAKE_ATM, o.atm)
        .u32(TCA_CAKE_FLOW_MODE, o.flow_mode);
    match o.overhead {
        Some(ov) => b.put(TCA_CAKE_OVERHEAD, &ov.to_ne_bytes()),
        None => b.u32(TCA_CAKE_RAW, 0),
    };
    if o.mpu > 0 {
        b.u32(TCA_CAKE_MPU, o.mpu);
    }
    b.u32(TCA_CAKE_RTT, o.rtt_us)
        .u32(TCA_CAKE_NAT, u32::from(o.nat))
        .u32(TCA_CAKE_WASH, u32::from(o.wash))
        .u32(TCA_CAKE_INGRESS, u32::from(o.ingress))
        .u32(TCA_CAKE_ACK_FILTER, o.ack_filter);
    b.into_vec()
}

/// TCA_OPTIONS that change only the rate of a cake that is there; the kernel keeps the rest.
pub fn cake_rate_options(rate_bytes: u64) -> Vec<u8> {
    let mut b = Builder::new();
    b.put(TCA_CAKE_BASE_RATE64, &rate_bytes.to_ne_bytes());
    b.into_vec()
}

/// struct tc_ratespec (12 bytes). `rate` is bytes/s, saturated to u32 (the 64-bit value then
/// goes into TCA_HTB_RATE64/CEIL64). cell_log and cell_align only matter for rate tables, which
/// the kernel ignores when linklayer is set.
pub fn ratespec(rate_bytes: u64, linklayer: u8, overhead: u16, mpu: u16) -> [u8; 12] {
    let mut r = [0u8; 12];
    r[0] = 0; // cell_log
    r[1] = linklayer;
    r[2..4].copy_from_slice(&overhead.to_ne_bytes());
    r[4..6].copy_from_slice(&(-1i16).to_ne_bytes()); // cell_align, as tc_calc_rtable sets it
    r[6..8].copy_from_slice(&mpu.to_ne_bytes());
    r[8..12].copy_from_slice(&(rate_bytes.min(u64::from(u32::MAX)) as u32).to_ne_bytes());
    r
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HtbClass {
    pub rate_bytes: u64,
    pub linklayer: u8,
    pub overhead: u16,
    pub mpu: u16,
}

impl HtbClass {
    /// Token bucket depth in bytes: 1 ms at the rate, at least 1600 (one MTU plus some, as tc's
    /// default `rate / HZ + mtu` and sqm-scripts' 1000 µs burst duration).
    pub fn burst_bytes(&self) -> u64 {
        (self.rate_bytes / 1000).max(1600)
    }
    /// The bucket depth as transmission time in psched ticks (64 ns each): what tc's
    /// tc_calc_xmittime(rate, burst) sends in tc_htb_opt.buffer.
    pub fn buffer_ticks(&self) -> u32 {
        let ns = u128::from(self.burst_bytes()) * 1_000_000_000 / u128::from(self.rate_bytes.max(1));
        (ns >> 6).min(u128::from(u32::MAX)) as u32
    }
    /// DRR quantum: 1 ms worth of bytes, between one MTU-sized frame and htb's 200000 limit.
    pub fn quantum(&self) -> u32 {
        (self.rate_bytes / 1000).clamp(1514, 200_000) as u32
    }
}

/// TCA_OPTIONS of the htb root: TCA_HTB_INIT (struct tc_htb_glob, 20 bytes), unclassified traffic
/// to class minor 1.
pub fn htb_root_options() -> Vec<u8> {
    let mut g = Vec::with_capacity(20);
    for v in [TC_HTB_PROTOVER, 10 /* rate2quantum */, HTB_CLASS & 0xFFFF /* defcls */, 0 /* debug */, 0 /* direct_pkts */] {
        g.extend_from_slice(&v.to_ne_bytes());
    }
    let mut b = Builder::new();
    b.put(TCA_HTB_INIT, &g);
    b.into_vec()
}

/// TCA_OPTIONS of the htb class: TCA_HTB_PARMS (struct tc_htb_opt, 44 bytes), rate = ceil.
pub fn htb_class_options(c: &HtbClass) -> Vec<u8> {
    let rs = ratespec(c.rate_bytes, c.linklayer, c.overhead, c.mpu);
    let mut p = Vec::with_capacity(44);
    p.extend_from_slice(&rs); // rate
    p.extend_from_slice(&rs); // ceil
    let ticks = c.buffer_ticks();
    for v in [ticks, ticks, c.quantum(), 0 /* level, out only */, 0 /* prio */] {
        p.extend_from_slice(&v.to_ne_bytes());
    }
    let mut b = Builder::new();
    b.put(TCA_HTB_PARMS, &p);
    if c.rate_bytes > u64::from(u32::MAX) {
        b.put(TCA_HTB_RATE64, &c.rate_bytes.to_ne_bytes()).put(TCA_HTB_CEIL64, &c.rate_bytes.to_ne_bytes());
    }
    b.into_vec()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FqCodelOpts {
    pub target_us: u32,
    pub interval_us: u32,
    pub limit: u32,
    pub ecn: bool,
}

impl FqCodelOpts {
    /// sqm-scripts' adaptation for slow links: the target is at least 1.5 times the time one
    /// full-size frame takes at the rate, and the interval grows by the same amount.
    pub fn for_rate(rate_bytes: u64, ecn: bool) -> FqCodelOpts {
        let frame_us = 1514u64 * 1_000_000 / rate_bytes.max(1);
        let target_us = (frame_us * 3 / 2).clamp(5000, 1_000_000) as u32;
        FqCodelOpts { target_us, interval_us: 100_000 + (target_us - 5000), limit: 10240, ecn }
    }
}

pub fn fq_codel_options(o: &FqCodelOpts) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(TCA_FQ_CODEL_TARGET, o.target_us)
        .u32(TCA_FQ_CODEL_LIMIT, o.limit)
        .u32(TCA_FQ_CODEL_INTERVAL, o.interval_us)
        .u32(TCA_FQ_CODEL_ECN, u32::from(o.ecn));
    b.into_vec()
}

/// struct tc_mirred (28 bytes): tc_gen (index, capab, action, refcnt, bindcnt) + eaction + ifindex,
/// for "action mirred egress redirect dev IFB" (action TC_ACT_STOLEN, as tc sets for redirects).
pub fn mirred_redirect_parms(target_ifindex: u32) -> [u8; 28] {
    let mut p = [0u8; 28];
    p[8..12].copy_from_slice(&TC_ACT_STOLEN.to_ne_bytes());
    p[20..24].copy_from_slice(&TCA_EGRESS_REDIR.to_ne_bytes());
    p[24..28].copy_from_slice(&target_ifindex.to_ne_bytes());
    p
}

/// The action list (one mirred redirect) as the payload of TCA_MATCHALL_ACT / TCA_U32_ACT.
pub fn redirect_action_list(target_ifindex: u32) -> Vec<u8> {
    let mut opts = Builder::new();
    opts.put(TCA_MIRRED_PARMS, &mirred_redirect_parms(target_ifindex));
    let mut act = Builder::new();
    act.string(TCA_ACT_KIND, "mirred").put(TCA_ACT_OPTIONS | NLA_F_NESTED, opts.bytes());
    let mut list = Builder::new();
    list.put(1, act.bytes()); // action order 1 (no NLA_F_NESTED, as iproute2)
    list.into_vec()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    /// cls_matchall (Linux >= 4.8): the simplest match-everything classifier
    Matchall,
    /// cls_u32 "match u32 0 0": the classic sqm-scripts form, for kernels without matchall
    U32,
}

impl FilterKind {
    pub fn name(self) -> &'static str {
        match self {
            FilterKind::Matchall => "matchall",
            FilterKind::U32 => "u32",
        }
    }
}

/// struct tc_u32_sel (16 bytes) + one struct tc_u32_key (16 bytes) matching everything
/// (mask 0, value 0), terminal so the action runs.
pub fn u32_match_all_sel() -> [u8; 32] {
    let mut s = [0u8; 32];
    s[0] = TC_U32_TERMINAL; // flags
    s[2] = 1; // nkeys
    s
}

/// RTM_NEWTFILTER body: on `ifindex`'s ingress qdisc (parent ffff:), every protocol, redirect
/// every packet to `target_ifindex` (the ifb).
pub fn redirect_filter(ifindex: u32, target_ifindex: u32, kind: FilterKind) -> Vec<u8> {
    let mut opts = Builder::new();
    match kind {
        FilterKind::Matchall => {
            opts.put(TCA_MATCHALL_ACT, &redirect_action_list(target_ifindex));
        }
        FilterKind::U32 => {
            opts.put(TCA_U32_SEL, &u32_match_all_sel()).put(TCA_U32_ACT, &redirect_action_list(target_ifindex));
        }
    }
    with_kind(tcmsg(ifindex, 0, INGRESS_HANDLE, filter_info(FILTER_PRIO, ETH_P_ALL)), kind.name(), Some(opts.bytes()))
}

/// struct ifinfomsg (16 bytes): family, pad, type, index, flags, change.
pub fn ifinfomsg(index: u32, flags: u32, change: u32) -> Vec<u8> {
    let mut v = vec![0u8; 4];
    v.extend_from_slice(&(index as i32).to_ne_bytes());
    v.extend_from_slice(&flags.to_ne_bytes());
    v.extend_from_slice(&change.to_ne_bytes());
    v
}

/// RTM_NEWLINK body for `ip link add NAME up type ifb` (IFLA_INFO_KIND without NUL, as iproute2).
pub fn new_ifb(name: &str) -> Vec<u8> {
    let mut v = ifinfomsg(0, IFF_UP, IFF_UP);
    let mut info = Builder::new();
    info.put(IFLA_INFO_KIND, b"ifb");
    let mut b = Builder::new();
    b.string(IFLA_IFNAME, name).put(IFLA_LINKINFO, info.bytes());
    v.extend_from_slice(b.bytes());
    v
}

/// RTM_NEWLINK (set) body: bring `index` up and set its alias.
pub fn set_up_with_alias(index: u32, alias: &str) -> Vec<u8> {
    let mut v = ifinfomsg(index, IFF_UP, IFF_UP);
    let mut b = Builder::new();
    b.string(IFLA_IFALIAS, alias);
    v.extend_from_slice(b.bytes());
    v
}

/// RTM_DELLINK body.
pub fn del_link(index: u32) -> Vec<u8> {
    ifinfomsg(index, 0, 0)
}

/// One qdisc from an RTM_GETQDISC dump, with its counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QdiscInfo {
    pub ifindex: u32,
    pub handle: u32,
    pub parent: u32,
    pub kind: String,
    pub bytes: u64,
    pub packets: u64,
    pub qlen: u32,
    pub backlog: u32,
    pub drops: u32,
    pub requeues: u32,
    pub overlimits: u32,
}

/// Parse an RTM_NEWQDISC payload (a dump entry). Counters come from TCA_STATS2
/// (gnet_stats_basic: u64 bytes, u32 packets; gnet_stats_queue: 5 x u32), or from the old
/// struct tc_stats in TCA_STATS when there is no TCA_STATS2.
pub fn parse_qdisc(p: &[u8]) -> Option<QdiscInfo> {
    let h = p.get(..20)?;
    let u = |i: usize| u32::from_ne_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let a = Attrs::parse(&p[20..]);
    let mut q = QdiscInfo { ifindex: u(4), handle: u(8), parent: u(12), kind: a.string(TCA_KIND)?, ..Default::default() };
    let s2 = a.nested(TCA_STATS2);
    let r32 = |b: &[u8], i: usize| b.get(i..i + 4).map(|x| u32::from_ne_bytes([x[0], x[1], x[2], x[3]])).unwrap_or(0);
    if let Some(b) = s2.get(TCA_STATS_BASIC) {
        q.bytes = b.get(..8).map(|x| u64::from_ne_bytes(x.try_into().unwrap_or([0; 8]))).unwrap_or(0);
        q.packets = u64::from(r32(b, 8));
        if let Some(qs) = s2.get(TCA_STATS_QUEUE) {
            (q.qlen, q.backlog, q.drops, q.requeues, q.overlimits) = (r32(qs, 0), r32(qs, 4), r32(qs, 8), r32(qs, 12), r32(qs, 16));
        }
    } else if let Some(s) = a.get(TCA_STATS) {
        // struct tc_stats: u64 bytes, u32 packets, drops, overlimits, bps, pps, qlen, backlog
        q.bytes = s.get(..8).map(|x| u64::from_ne_bytes(x.try_into().unwrap_or([0; 8]))).unwrap_or(0);
        q.packets = u64::from(r32(s, 8));
        q.drops = r32(s, 12);
        q.overlimits = r32(s, 16);
        q.qlen = r32(s, 28);
        q.backlog = r32(s, 32);
    }
    Some(q)
}

/// A netlink error: the errno and, when the kernel sent one, its extended-ACK message
/// (e.g. "Specified qdisc kind is unknown").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NlError {
    pub errno: i32,
    pub msg: Option<String>,
}

pub const ENOENT: i32 = 2;
pub const EEXIST: i32 = 17;
pub const ENODEV: i32 = 19;
pub const EINVAL: i32 = 22;
#[cfg(test)]
pub const EOPNOTSUPP: i32 = 95;

fn errno_name(e: i32) -> &'static str {
    match e {
        1 => "EPERM",
        2 => "ENOENT",
        12 => "ENOMEM",
        16 => "EBUSY",
        17 => "EEXIST",
        19 => "ENODEV",
        22 => "EINVAL",
        34 => "ERANGE",
        95 => "EOPNOTSUPP",
        105 => "ENOBUFS",
        110 => "ETIMEDOUT",
        _ => "error",
    }
}

impl std::fmt::Display for NlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", errno_name(self.errno), self.errno)?;
        if let Some(m) = &self.msg {
            write!(f, ": {m}")?;
        }
        Ok(())
    }
}

impl NlError {
    pub fn io(e: &std::io::Error) -> NlError {
        NlError { errno: e.raw_os_error().unwrap_or(5), msg: Some(e.to_string()) }
    }
}

const NLM_F_CAPPED: u16 = 0x100;
const NLM_F_ACK_TLVS: u16 = 0x200;
const NLMSGERR_ATTR_MSG: u16 = 1;

/// The payload of an NLMSG_ERROR message (struct nlmsgerr + TLVs): Ok(()) for an ACK.
/// `flags` are that message's nlmsg_flags.
pub fn parse_error(flags: u16, p: &[u8]) -> Result<(), NlError> {
    let Some(e) = p.get(..4) else { return Err(NlError { errno: 71, msg: Some("short netlink error".into()) }) };
    let code = i32::from_ne_bytes([e[0], e[1], e[2], e[3]]);
    if code == 0 {
        return Ok(());
    }
    let mut msg = None;
    if flags & NLM_F_ACK_TLVS != 0 {
        // after the error code: the original header (16 bytes), plus its payload unless capped
        let skip = if flags & NLM_F_CAPPED != 0 {
            4 + 16
        } else {
            let orig = p.get(4..8).map_or(16, |b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize);
            4 + ((orig + 3) & !3)
        };
        if let Some(tlv) = p.get(skip..) {
            msg = Attrs::parse(tlv).string(NLMSGERR_ATTR_MSG).filter(|s| !s.is_empty());
        }
    }
    Err(NlError { errno: -code, msg })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nl80211::attr::iter;

    fn u32_at(b: &[u8], i: usize) -> u32 {
        u32::from_ne_bytes(b[i..i + 4].try_into().unwrap())
    }

    #[test]
    fn tcmsg_layout() {
        let t = tcmsg(7, ROOT_HANDLE, TC_H_ROOT, 0);
        assert_eq!(t.len(), 20, "sizeof(struct tcmsg)");
        assert_eq!(&t[..4], &[0, 0, 0, 0], "AF_UNSPEC + padding");
        assert_eq!(u32_at(&t, 4), 7);
        assert_eq!(u32_at(&t, 8), 0x5351_0000);
        assert_eq!(u32_at(&t, 12), 0xFFFF_FFFF);
    }

    #[test]
    fn filter_info_matches_a_tc_capture() {
        // netlink-packet-route's capture of `tc filter add ... matchall` (auto prio 0xc000):
        // tcm_info bytes 00 03 00 c0, i.e. ETH_P_ALL in network order in the low half.
        if cfg!(target_endian = "little") {
            assert_eq!(filter_info(0xC000, ETH_P_ALL).to_ne_bytes(), [0x00, 0x03, 0x00, 0xC0]);
        }
        assert_eq!(filter_info(10, ETH_P_ALL) >> 16, 10);
        assert_eq!((filter_info(10, ETH_P_ALL) as u16).to_ne_bytes(), ETH_P_ALL.to_be_bytes());
    }

    #[test]
    fn cake_request() {
        let o = CakeOpts {
            rate_bytes: 225_000_000 / 8,
            diffserv: 1,
            flow_mode: CAKE_FLOW_DUAL_SRC,
            atm: CAKE_ATM_NONE,
            overhead: Some(38),
            mpu: 84,
            rtt_us: 100_000,
            nat: true,
            wash: false,
            ingress: false,
            ack_filter: 0,
        };
        let m = qdisc(3, TC_H_ROOT, ROOT_HANDLE, "cake", Some(&cake_options(&o)));
        assert_eq!(u32_at(&m, 12), TC_H_ROOT);
        let a = Attrs::parse(&m[20..]);
        assert_eq!(a.string(TCA_KIND).as_deref(), Some("cake"));
        // TCA_OPTIONS without NLA_F_NESTED, as iproute2 sends it
        let ty_raw = u16::from_ne_bytes([m[20 + 12 + 2], m[20 + 12 + 3]]);
        assert_eq!(ty_raw, TCA_OPTIONS, "the kind attribute is 4 + 5 bytes, padded to 12");
        let c = a.nested(TCA_OPTIONS);
        assert_eq!(c.u64(TCA_CAKE_BASE_RATE64), Some(28_125_000), "bytes per second");
        assert_eq!(c.get(TCA_CAKE_BASE_RATE64).map(<[u8]>::len), Some(8));
        assert_eq!(c.u32(TCA_CAKE_DIFFSERV_MODE), Some(1));
        assert_eq!(c.u32(TCA_CAKE_FLOW_MODE), Some(5));
        assert_eq!(c.i32(TCA_CAKE_OVERHEAD), Some(38));
        assert_eq!(c.u32(TCA_CAKE_MPU), Some(84));
        assert_eq!(c.u32(TCA_CAKE_RTT), Some(100_000), "µs");
        assert_eq!((c.u32(TCA_CAKE_NAT), c.u32(TCA_CAKE_WASH), c.u32(TCA_CAKE_INGRESS)), (Some(1), Some(0), Some(0)));
        assert!(!c.has(TCA_CAKE_RAW));
        // every attribute is a u32 except the u64 rate; types are inside cake's policy range
        for (t, p) in c.iter() {
            assert!((2..=16).contains(&t), "type {t}");
            assert_eq!(p.len(), if t == TCA_CAKE_BASE_RATE64 { 8 } else { 4 }, "type {t}");
        }
        let raw = cake_options(&CakeOpts { overhead: None, mpu: 0, ingress: true, ..o });
        let r = Attrs::parse(&raw);
        assert_eq!(r.u32(TCA_CAKE_RAW), Some(0));
        assert!(!r.has(TCA_CAKE_OVERHEAD) && !r.has(TCA_CAKE_MPU));
        assert_eq!(r.u32(TCA_CAKE_INGRESS), Some(1));
        let neg = cake_options(&CakeOpts { overhead: Some(-4), ..o });
        assert_eq!(Attrs::parse(&neg).get(TCA_CAKE_OVERHEAD), Some(&(-4i32).to_ne_bytes()[..]));
    }

    #[test]
    fn htb_requests() {
        let root = qdisc(3, TC_H_ROOT, ROOT_HANDLE, "htb", Some(&htb_root_options()));
        let a = Attrs::parse(&root[20..]);
        let init = a.nested(TCA_OPTIONS).get(TCA_HTB_INIT).unwrap().to_vec();
        assert_eq!(init.len(), 20, "sizeof(struct tc_htb_glob)");
        assert_eq!(u32_at(&init, 0), 3, "TC_HTB_PROTOVER");
        assert_eq!(u32_at(&init, 4), 10, "r2q");
        assert_eq!(u32_at(&init, 8), 1, "defcls = class 5351:1");
        // 20 Mbit/s with ethernet overhead
        let c = HtbClass { rate_bytes: 2_500_000, linklayer: TC_LINKLAYER_ETHERNET, overhead: 38, mpu: 84 };
        let m = qdisc(3, ROOT_HANDLE, HTB_CLASS, "htb", Some(&htb_class_options(&c)));
        assert_eq!((u32_at(&m, 8), u32_at(&m, 12)), (0x5351_0001, 0x5351_0000), "handle 5351:1, parent 5351:");
        let o = Attrs::parse(&m[20..]).nested(TCA_OPTIONS);
        let p = o.get(TCA_HTB_PARMS).unwrap();
        assert_eq!(p.len(), 44, "sizeof(struct tc_htb_opt)");
        for rs in [&p[0..12], &p[12..24]] {
            assert_eq!(rs[1], TC_LINKLAYER_ETHERNET, "linklayer set: the kernel needs no rate table");
            assert_eq!(u16::from_ne_bytes([rs[2], rs[3]]), 38, "overhead");
            assert_eq!(u16::from_ne_bytes([rs[6], rs[7]]), 84, "mpu");
            assert_eq!(u32_at(rs, 8), 2_500_000, "bytes per second");
        }
        // burst max(1 ms = 2500 B, 1600) = 2500 B = 1 ms = 15625 ticks of 64 ns
        assert_eq!(u32_at(p, 24), 15_625, "buffer");
        assert_eq!(u32_at(p, 28), 15_625, "cbuffer");
        assert_eq!(u32_at(p, 32), 2500, "quantum");
        assert!(!o.has(TCA_HTB_RATE64));
        // slow: 1 Mbit/s -> 1600 B burst = 12.8 ms = 200000 ticks; quantum floor 1514
        let slow = HtbClass { rate_bytes: 125_000, ..c };
        assert_eq!((slow.buffer_ticks(), slow.quantum()), (200_000, 1514));
        // > 4 GB/s needs the 64-bit attributes
        let fast = htb_class_options(&HtbClass { rate_bytes: 5_000_000_000, ..c });
        let f = Attrs::parse(&fast);
        assert_eq!(f.u64(TCA_HTB_RATE64), Some(5_000_000_000));
        assert_eq!(u32_at(f.get(TCA_HTB_PARMS).unwrap(), 8), u32::MAX);
    }

    #[test]
    fn fq_codel_request() {
        let o = FqCodelOpts::for_rate(2_500_000, true);
        assert_eq!((o.target_us, o.interval_us, o.limit, o.ecn), (5000, 100_000, 10240, true));
        // 1 Mbit/s: one 1514-byte frame takes 12.1 ms, so the target is 18.2 ms
        let slow = FqCodelOpts::for_rate(125_000, false);
        assert_eq!((slow.target_us, slow.interval_us), (18_168, 113_168));
        let m = qdisc(3, HTB_CLASS, LEAF_HANDLE, "fq_codel", Some(&fq_codel_options(&slow)));
        assert_eq!((u32_at(&m, 8), u32_at(&m, 12)), (0x5352_0000, 0x5351_0001));
        let a = Attrs::parse(&m[20..]).nested(TCA_OPTIONS);
        assert_eq!(a.u32(TCA_FQ_CODEL_TARGET), Some(18_168));
        assert_eq!(a.u32(TCA_FQ_CODEL_INTERVAL), Some(113_168));
        assert_eq!(a.u32(TCA_FQ_CODEL_LIMIT), Some(10240));
        assert_eq!(a.u32(TCA_FQ_CODEL_ECN), Some(0));
    }

    #[test]
    fn ingress_qdisc_and_deletes() {
        let m = qdisc(3, TC_H_INGRESS, INGRESS_HANDLE, "ingress", None);
        assert_eq!((u32_at(&m, 8), u32_at(&m, 12)), (0xFFFF_0000, 0xFFFF_FFF1));
        let a = Attrs::parse(&m[20..]);
        assert_eq!(a.string(TCA_KIND).as_deref(), Some("ingress"));
        assert!(!a.has(TCA_OPTIONS), "tc sends none for ingress");
        assert_eq!(del_qdisc(3, TC_H_ROOT, ROOT_HANDLE), tcmsg(3, ROOT_HANDLE, TC_H_ROOT, 0));
        assert_eq!(dump_qdiscs(), vec![0u8; 20]);
    }

    fn check_mirred(list: &[u8], target: u32) {
        let actions: Vec<(u16, &[u8])> = iter(list).collect();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, 1, "action order 1");
        let act = Attrs::parse(actions[0].1);
        assert_eq!(act.string(TCA_ACT_KIND).as_deref(), Some("mirred"));
        // TCA_ACT_OPTIONS carries NLA_F_NESTED (raw type 0x8002), like the capture's "0x02, 0x80"
        let raw_types: Vec<u16> = {
            let mut v = Vec::new();
            let mut b = actions[0].1;
            while b.len() >= 4 {
                let len = u16::from_ne_bytes([b[0], b[1]]) as usize;
                v.push(u16::from_ne_bytes([b[2], b[3]]));
                b = &b[((len + 3) & !3).min(b.len())..];
            }
            v
        };
        assert_eq!(raw_types, vec![TCA_ACT_KIND, TCA_ACT_OPTIONS | 0x8000]);
        let parms = act.nested(TCA_ACT_OPTIONS).get(TCA_MIRRED_PARMS).unwrap().to_vec();
        assert_eq!(parms.len(), 28, "sizeof(struct tc_mirred)");
        assert_eq!(u32_at(&parms, 0), 0, "index 0: a new action");
        assert_eq!(u32_at(&parms, 8) as i32, TC_ACT_STOLEN);
        assert_eq!(u32_at(&parms, 20) as i32, TCA_EGRESS_REDIR);
        assert_eq!(u32_at(&parms, 24), target, "ifindex of the ifb");
    }

    #[test]
    fn matchall_redirect_filter() {
        let m = redirect_filter(3, 9, FilterKind::Matchall);
        assert_eq!(u32_at(&m, 4), 3);
        assert_eq!(u32_at(&m, 8), 0, "handle chosen by the kernel");
        assert_eq!(u32_at(&m, 12), INGRESS_HANDLE, "parent ffff: (the ingress qdisc)");
        assert_eq!(u32_at(&m, 16), filter_info(10, ETH_P_ALL));
        let a = Attrs::parse(&m[20..]);
        assert_eq!(a.string(TCA_KIND).as_deref(), Some("matchall"));
        let o = a.nested(TCA_OPTIONS);
        assert_eq!(o.iter().count(), 1);
        check_mirred(o.get(TCA_MATCHALL_ACT).unwrap(), 9);
    }

    #[test]
    fn u32_redirect_filter() {
        let m = redirect_filter(3, 9, FilterKind::U32);
        let a = Attrs::parse(&m[20..]);
        assert_eq!(a.string(TCA_KIND).as_deref(), Some("u32"));
        let o = a.nested(TCA_OPTIONS);
        let sel = o.get(TCA_U32_SEL).unwrap();
        // layout as in netlink-packet-route's u32 capture: flags, offshift, nkeys, pad, offmask,
        // off, offoff, hoff, hmask, then keys of mask/val/off/offmask
        assert_eq!(sel.len(), 32);
        assert_eq!(&sel[..4], &[TC_U32_TERMINAL, 0, 1, 0]);
        assert!(sel[4..].iter().all(|&b| b == 0), "match u32 0 0");
        check_mirred(o.get(TCA_U32_ACT).unwrap(), 9);
    }

    #[test]
    fn link_requests() {
        let m = new_ifb("ifb4wan");
        assert_eq!(m.len() % 4, 0);
        assert_eq!(u32_at(&m, 4), 0, "new link: index 0");
        assert_eq!((u32_at(&m, 8), u32_at(&m, 12)), (IFF_UP, IFF_UP));
        let a = Attrs::parse(&m[16..]);
        assert_eq!(a.string(IFLA_IFNAME).as_deref(), Some("ifb4wan"));
        assert_eq!(a.nested(IFLA_LINKINFO).get(IFLA_INFO_KIND), Some(&b"ifb"[..]));
        let s = set_up_with_alias(12, IFB_ALIAS);
        assert_eq!(u32_at(&s, 4), 12);
        assert_eq!(Attrs::parse(&s[16..]).string(IFLA_IFALIAS).as_deref(), Some("sqmd"));
        assert_eq!(del_link(12), ifinfomsg(12, 0, 0));
        assert_eq!(del_link(12).len(), 16);
    }

    #[test]
    fn parses_qdisc_dumps() {
        // netlink-packet-route's capture of `tc -s qdisc show` for an ingress qdisc on ifindex 31
        let raw: Vec<u8> = vec![
            0x00, 0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xf1, 0xff, 0xff, 0xff, 0x01, 0x00, 0x00,
            0x00, 0x0c, 0x00, 0x01, 0x00, 0x69, 0x6e, 0x67, 0x72, 0x65, 0x73, 0x73, 0x00, 0x04, 0x00, 0x02, 0x00, 0x05, 0x00,
            0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x30, 0x00, 0x07, 0x00, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x03,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let q = parse_qdisc(&raw).unwrap();
        assert_eq!((q.ifindex, q.handle, q.parent, q.kind.as_str()), (31, INGRESS_HANDLE, TC_H_INGRESS, "ingress"));
        assert_eq!((q.bytes, q.drops), (0, 0));
        // our own cake root with counters
        let mut b = Builder::new();
        b.string(TCA_KIND, "cake");
        let mut basic = 123_456_789_012u64.to_ne_bytes().to_vec();
        basic.extend_from_slice(&4242u32.to_ne_bytes());
        basic.extend_from_slice(&[0; 4]); // padding to sizeof(struct gnet_stats_basic) = 16
        let mut queue = Vec::new();
        for v in [3u32, 4500, 17, 1, 99] {
            queue.extend_from_slice(&v.to_ne_bytes());
        }
        let mut s2 = Builder::new();
        s2.put(TCA_STATS_BASIC, &basic).put(TCA_STATS_QUEUE, &queue);
        b.put(TCA_STATS2, s2.bytes());
        let mut m = tcmsg(3, ROOT_HANDLE, TC_H_ROOT, 1);
        m.extend_from_slice(b.bytes());
        let q = parse_qdisc(&m).unwrap();
        assert_eq!((q.bytes, q.packets), (123_456_789_012, 4242));
        assert_eq!((q.qlen, q.backlog, q.drops, q.requeues, q.overlimits), (3, 4500, 17, 1, 99));
        // old-style TCA_STATS only
        let mut st = 5000u64.to_ne_bytes().to_vec();
        for v in [10u32, 2, 3, 0, 0, 1, 1500] {
            st.extend_from_slice(&v.to_ne_bytes());
        }
        let mut b = Builder::new();
        b.string(TCA_KIND, "htb").put(TCA_STATS, &st);
        let mut m = tcmsg(3, ROOT_HANDLE, TC_H_ROOT, 1);
        m.extend_from_slice(b.bytes());
        let q = parse_qdisc(&m).unwrap();
        assert_eq!((q.bytes, q.packets, q.drops, q.overlimits, q.qlen, q.backlog), (5000, 10, 2, 3, 1, 1500));
        // no kind / short header / garbage
        assert!(parse_qdisc(&tcmsg(1, 0, 0, 0)).is_none());
        assert!(parse_qdisc(&[0; 10]).is_none());
        let mut x = 0xC0FF_EE11u32;
        for len in 0..200 {
            let v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            let _ = parse_qdisc(&v);
            let _ = parse_error(0x300, &v);
        }
    }

    #[test]
    fn parses_netlink_errors() {
        assert_eq!(parse_error(0, &0i32.to_ne_bytes()), Ok(()));
        // capped error with an extack message, as sent with NETLINK_CAP_ACK + NETLINK_EXT_ACK
        let mut p = (-2i32).to_ne_bytes().to_vec();
        p.extend_from_slice(&[0u8; 16]); // the original nlmsghdr
        let mut t = Builder::new();
        t.string(NLMSGERR_ATTR_MSG, "Specified qdisc kind is unknown");
        p.extend_from_slice(t.bytes());
        let e = parse_error(NLM_F_CAPPED | NLM_F_ACK_TLVS, &p).unwrap_err();
        assert_eq!(e.errno, ENOENT);
        assert_eq!(e.msg.as_deref(), Some("Specified qdisc kind is unknown"));
        assert_eq!(e.to_string(), "ENOENT (2): Specified qdisc kind is unknown");
        // not capped: the original message (header + 4 payload bytes) comes first
        let mut p = (-22i32).to_ne_bytes().to_vec();
        p.extend_from_slice(&20u32.to_ne_bytes());
        p.extend_from_slice(&[0u8; 16]);
        p.extend_from_slice(t.bytes());
        assert_eq!(parse_error(NLM_F_ACK_TLVS, &p).unwrap_err().msg.as_deref(), Some("Specified qdisc kind is unknown"));
        // no TLVs
        let e = parse_error(0, &(-95i32).to_ne_bytes()).unwrap_err();
        assert_eq!((e.errno, e.msg), (EOPNOTSUPP, None));
        assert_eq!(parse_error(0, &[1]).unwrap_err().errno, 71);
    }
}
