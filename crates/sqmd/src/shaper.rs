//! What sqmd does to the kernel: put shaping on a WAN interface (cake, or htb + fq_codel when cake
//! is refused), the ifb for downloads with the redirect from the WAN's ingress, and take it all
//! away again. Written against the `Kernel` trait, so the tests run every path (including each
//! fallback) against a recording fake that can refuse requests the way a kernel without sch_cake,
//! ifb, act_mirred or cls_matchall would.
//!
//! Fallback decisions come from the kernel's answer to the actual request (any error, errno and
//! extack message logged), never from guessing which modules exist.

use crate::config::{Config, LinkLayer, Qdisc};
use crate::tc::{self, CakeOpts, FilterKind, FqCodelOpts, HtbClass, NlError};
use nl80211::consts::{NLM_F_CREATE, NLM_F_EXCL, NLM_F_REPLACE};

/// One netlink request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Req {
    pub ty: u16,
    pub flags: u16,
    pub payload: Vec<u8>,
    /// for logs: "cake root on usb0", ...
    pub what: String,
}

pub trait Kernel {
    /// Send one request and wait for its ACK (or its error).
    fn exec(&mut self, req: &Req) -> Result<(), NlError>;
    /// Interface index by name (None if there is no such interface).
    fn ifindex(&self, name: &str) -> Option<u32>;
    /// The interface's alias (`/sys/class/net/NAME/ifalias`), if any.
    fn ifalias(&self, name: &str) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    pub ifindex: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Cake,
    HtbFqCodel,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Cake => "cake",
            Kind::HtbFqCodel => "htb+fq_codel",
        }
    }
}

/// One shaped direction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    /// the device whose root qdisc shapes this direction (the WAN, or the ifb for downloads)
    pub device: Link,
    pub kbit: u64,
    pub kind: Kind,
}

/// What is in place on one WAN.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub wan: Link,
    pub egress: Option<Side>,
    pub ingress: Option<Side>,
    /// the classifier used for the ingress redirect
    pub filter: Option<FilterKind>,
    /// why cake is not used (None when it is, or when htb + fq_codel was configured)
    pub fallback_reason: Option<String>,
    /// why downloads are not shaped although download_kbit > 0
    pub ingress_note: Option<String>,
}

impl Applied {
    /// "cake" when every shaped direction uses cake, "fallback" otherwise.
    pub fn mode(&self) -> &'static str {
        let kinds = [self.egress.as_ref(), self.ingress.as_ref()];
        if kinds.iter().flatten().all(|s| s.kind == Kind::Cake) && kinds.iter().any(Option::is_some) {
            "cake"
        } else {
            "fallback"
        }
    }
}

fn req(ty: u16, flags: u16, payload: Vec<u8>, what: String) -> Req {
    Req { ty, flags, payload, what }
}

fn rate_bytes(kbit: u64) -> u64 {
    kbit * 1000 / 8
}

/// cake on `dev` for one direction. Upload (egress): per-source-host fairness, ACK filter.
/// Download (ingress, on the ifb): per-destination-host fairness, "ingress" mode, wash.
pub fn cake_opts(cfg: &Config, ingress: bool) -> CakeOpts {
    let kbit = if ingress { cfg.download_kbit } else { cfg.upload_kbit };
    CakeOpts {
        rate_bytes: rate_bytes(kbit),
        diffserv: cfg.diffserv.cake_mode(),
        flow_mode: match (cfg.per_host_fairness, ingress) {
            (false, _) => tc::CAKE_FLOW_TRIPLE,
            (true, false) => tc::CAKE_FLOW_DUAL_SRC,
            (true, true) => tc::CAKE_FLOW_DUAL_DST,
        },
        atm: match cfg.linklayer {
            LinkLayer::Atm => tc::CAKE_ATM_ATM,
            LinkLayer::Ptm => tc::CAKE_ATM_PTM,
            LinkLayer::None | LinkLayer::Ethernet => tc::CAKE_ATM_NONE,
        },
        overhead: cfg.overhead,
        mpu: cfg.mpu,
        rtt_us: cfg.rtt_ms * 1000,
        nat: cfg.nat,
        wash: ingress && cfg.wash,
        ingress,
        ack_filter: if ingress { 0 } else { cfg.ack_filter.cake_mode() },
    }
}

/// The htb class for the fallback: same rate, the overhead as far as htb can express it
/// (no negative overhead; PTM's 64b/65b coding as a 1/65 lower rate).
pub fn htb_class(cfg: &Config, kbit: u64) -> HtbClass {
    let mut rate = rate_bytes(kbit);
    if cfg.linklayer == LinkLayer::Ptm {
        rate = rate * 64 / 65;
    }
    HtbClass {
        rate_bytes: rate,
        linklayer: if cfg.linklayer == LinkLayer::Atm { tc::TC_LINKLAYER_ATM } else { tc::TC_LINKLAYER_ETHERNET },
        overhead: cfg.overhead.unwrap_or(0).clamp(0, 256) as u16,
        mpu: cfg.mpu.min(256) as u16,
    }
}

/// The requests that put `kind` shaping at `kbit` as the root qdisc of `dev`.
pub fn root_reqs(cfg: &Config, dev: &Link, kbit: u64, kind: Kind, ingress: bool) -> Vec<Req> {
    let create = NLM_F_CREATE | NLM_F_REPLACE;
    let dir = if ingress { "download" } else { "upload" };
    match kind {
        Kind::Cake => vec![req(
            tc::RTM_NEWQDISC,
            create,
            tc::qdisc(dev.ifindex, tc::TC_H_ROOT, tc::ROOT_HANDLE, "cake", Some(&tc::cake_options(&cake_opts(cfg, ingress)))),
            format!("cake {kbit} kbit/s ({dir}) on {}", dev.name),
        )],
        Kind::HtbFqCodel => {
            let class = htb_class(cfg, kbit);
            vec![
                req(
                    tc::RTM_NEWQDISC,
                    create,
                    tc::qdisc(dev.ifindex, tc::TC_H_ROOT, tc::ROOT_HANDLE, "htb", Some(&tc::htb_root_options())),
                    format!("htb root ({dir}) on {}", dev.name),
                ),
                req(
                    tc::RTM_NEWTCLASS,
                    NLM_F_CREATE | NLM_F_EXCL,
                    tc::qdisc(dev.ifindex, tc::ROOT_HANDLE, tc::HTB_CLASS, "htb", Some(&tc::htb_class_options(&class))),
                    format!("htb class {kbit} kbit/s ({dir}) on {}", dev.name),
                ),
                req(
                    tc::RTM_NEWQDISC,
                    create,
                    tc::qdisc(
                        dev.ifindex,
                        tc::HTB_CLASS,
                        tc::LEAF_HANDLE,
                        "fq_codel",
                        Some(&tc::fq_codel_options(&FqCodelOpts::for_rate(class.rate_bytes, ingress))),
                    ),
                    format!("fq_codel ({dir}) on {}", dev.name),
                ),
            ]
        }
    }
}

/// Change the rate of a direction that is in place. The qdisc stays, with its queue and counters:
/// these are changes (no NLM_F_CREATE), so they fail when it is gone.
pub fn set_rate(k: &mut dyn Kernel, cfg: &Config, a: &mut Applied, ingress: bool, kbit: u64) -> Result<(), String> {
    let Some(side) = (if ingress { &mut a.ingress } else { &mut a.egress }) else { return Ok(()) };
    let dev = &side.device;
    let what = |q: &str| format!("change {q} to {kbit} kbit/s on {}", dev.name);
    let reqs = match side.kind {
        Kind::Cake => vec![req(
            tc::RTM_NEWQDISC,
            0,
            tc::qdisc(dev.ifindex, tc::TC_H_ROOT, tc::ROOT_HANDLE, "cake", Some(&tc::cake_rate_options(rate_bytes(kbit)))),
            what("cake"),
        )],
        Kind::HtbFqCodel => {
            let class = htb_class(cfg, kbit);
            let leaf = FqCodelOpts::for_rate(class.rate_bytes, ingress);
            vec![
                req(
                    tc::RTM_NEWTCLASS,
                    0,
                    tc::qdisc(dev.ifindex, tc::ROOT_HANDLE, tc::HTB_CLASS, "htb", Some(&tc::htb_class_options(&class))),
                    what("htb class"),
                ),
                req(
                    tc::RTM_NEWQDISC,
                    0,
                    tc::qdisc(dev.ifindex, tc::HTB_CLASS, tc::LEAF_HANDLE, "fq_codel", Some(&tc::fq_codel_options(&leaf))),
                    what("fq_codel"),
                ),
            ]
        }
    };
    run(k, &reqs).map_err(|(what, e)| format!("{what}: {e}"))?;
    side.kbit = kbit;
    Ok(())
}

fn del_root(dev: &Link) -> Req {
    req(tc::RTM_DELQDISC, 0, tc::del_qdisc(dev.ifindex, tc::TC_H_ROOT, tc::ROOT_HANDLE), format!("remove root qdisc on {}", dev.name))
}

fn del_ingress(dev: &Link) -> Req {
    req(tc::RTM_DELQDISC, 0, tc::del_qdisc(dev.ifindex, tc::TC_H_INGRESS, tc::INGRESS_HANDLE), format!("remove ingress qdisc on {}", dev.name))
}

/// Errors that mean "nothing of ours was there" when deleting.
fn absent(e: &NlError) -> bool {
    matches!(e.errno, tc::ENOENT | tc::EINVAL | tc::ENODEV)
}

fn run(k: &mut dyn Kernel, reqs: &[Req]) -> Result<(), (String, NlError)> {
    for r in reqs {
        k.exec(r).map_err(|e| (r.what.clone(), e))?;
    }
    Ok(())
}

/// Remove sqmd's root and ingress qdiscs from `dev` (each only if it is there).
pub fn clear(k: &mut dyn Kernel, dev: &Link) -> Vec<String> {
    let mut errs = Vec::new();
    for r in [del_root(dev), del_ingress(dev)] {
        if let Err(e) = k.exec(&r) {
            if !absent(&e) {
                errs.push(format!("{}: {e}", r.what));
            }
        }
    }
    errs
}

/// Put `kind` on `dev`, falling back from cake to htb + fq_codel when the kernel refuses cake.
/// `cake_ok` is cleared on the first refusal, so the other direction does not try again.
fn shape(k: &mut dyn Kernel, cfg: &Config, dev: &Link, kbit: u64, ingress: bool, cake_ok: &mut bool, reason: &mut Option<String>) -> Result<Kind, String> {
    if cfg.qdisc == Qdisc::Cake && *cake_ok {
        match run(k, &root_reqs(cfg, dev, kbit, Kind::Cake, ingress)) {
            Ok(()) => return Ok(Kind::Cake),
            Err((what, e)) => {
                *cake_ok = false;
                *reason = Some(format!("{what}: {e}"));
                let _ = k.exec(&del_root(dev));
            }
        }
    }
    match run(k, &root_reqs(cfg, dev, kbit, Kind::HtbFqCodel, ingress)) {
        Ok(()) => Ok(Kind::HtbFqCodel),
        Err((what, e)) => {
            let _ = k.exec(&del_root(dev));
            Err(format!("{what}: {e}"))
        }
    }
}

/// Find or create the ifb (up, alias "sqmd"); refuses an existing one sqmd did not create.
pub fn ensure_ifb(k: &mut dyn Kernel, name: &str) -> Result<Link, String> {
    if k.ifindex(name).is_some() && k.ifalias(name).as_deref() != Some(tc::IFB_ALIAS) {
        return Err(format!("{name} exists but was not created by sqmd (no ifalias \"{}\"); set another `ifb` name", tc::IFB_ALIAS));
    }
    if k.ifindex(name).is_none() {
        let r = req(tc::RTM_NEWLINK, NLM_F_CREATE | NLM_F_EXCL, tc::new_ifb(name), format!("create {name} (ifb)"));
        match k.exec(&r) {
            Ok(()) => {}
            Err(e) if e.errno == tc::EEXIST => {}
            Err(e) => return Err(format!("{}: {e}", r.what)),
        }
    }
    let ifindex = k.ifindex(name).ok_or_else(|| format!("{name}: created, but it has no ifindex"))?;
    let up = req(tc::RTM_NEWLINK, 0, tc::set_up_with_alias(ifindex, tc::IFB_ALIAS), format!("set {name} up"));
    k.exec(&up).map_err(|e| format!("{}: {e}", up.what))?;
    Ok(Link { name: name.to_string(), ifindex })
}

/// Delete the ifb, only if sqmd created it.
pub fn remove_ifb(k: &mut dyn Kernel, name: &str) -> Result<bool, String> {
    let Some(ifindex) = k.ifindex(name) else { return Ok(false) };
    if k.ifalias(name).as_deref() != Some(tc::IFB_ALIAS) {
        return Ok(false);
    }
    match k.exec(&req(tc::RTM_DELLINK, 0, tc::del_link(ifindex), format!("delete {name}"))) {
        Ok(()) => Ok(true),
        Err(e) if absent(&e) => Ok(false),
        Err(e) => Err(format!("delete {name}: {e}")),
    }
}

/// Shape `wan` as configured. Ok even when only one direction could be set up (the other is
/// explained in `ingress_note` / logged); Err only when nothing at all could be put in place.
pub fn apply(k: &mut dyn Kernel, cfg: &Config, wan: &Link) -> Result<Applied, String> {
    // a clean start: sqmd's own qdiscs from a previous run or another WAN mode go first
    // (replacing a root qdisc with one of another kind under the same handle is refused)
    clear(k, wan);
    let mut cake_ok = true;
    let mut out = Applied { wan: wan.clone(), egress: None, ingress: None, filter: None, fallback_reason: None, ingress_note: None };
    let mut errors = Vec::new();
    if cfg.upload_kbit > 0 {
        match shape(k, cfg, wan, cfg.upload_kbit, false, &mut cake_ok, &mut out.fallback_reason) {
            Ok(kind) => out.egress = Some(Side { device: wan.clone(), kbit: cfg.upload_kbit, kind }),
            Err(e) => errors.push(format!("upload: {e}")),
        }
    }
    if cfg.download_kbit > 0 {
        match apply_ingress(k, cfg, wan, &mut cake_ok, &mut out) {
            Ok(()) => {}
            Err(e) => {
                out.ingress_note = Some(e.clone());
                errors.push(format!("download: {e}"));
            }
        }
    }
    if out.egress.is_none() && out.ingress.is_none() {
        clear(k, wan);
        return Err(errors.join("; "));
    }
    Ok(out)
}

fn apply_ingress(k: &mut dyn Kernel, cfg: &Config, wan: &Link, cake_ok: &mut bool, out: &mut Applied) -> Result<(), String> {
    let ifb = ensure_ifb(k, &cfg.ifb)?;
    clear(k, &ifb);
    let kind = shape(k, cfg, &ifb, cfg.download_kbit, true, cake_ok, &mut out.fallback_reason)?;
    let ing = req(tc::RTM_NEWQDISC, NLM_F_CREATE | NLM_F_EXCL, tc::qdisc(wan.ifindex, tc::TC_H_INGRESS, tc::INGRESS_HANDLE, "ingress", None), format!("ingress qdisc on {}", wan.name));
    if let Err(e) = k.exec(&ing) {
        let _ = k.exec(&del_root(&ifb));
        return Err(format!("{}: {e}", ing.what));
    }
    let mut last = None;
    for fk in [FilterKind::Matchall, FilterKind::U32] {
        let f = req(
            tc::RTM_NEWTFILTER,
            NLM_F_CREATE | NLM_F_EXCL,
            tc::redirect_filter(wan.ifindex, ifb.ifindex, fk),
            format!("{} filter redirecting {} ingress to {}", fk.name(), wan.name, ifb.name),
        );
        match k.exec(&f) {
            Ok(()) => {
                out.filter = Some(fk);
                out.ingress = Some(Side { device: ifb, kbit: cfg.download_kbit, kind });
                return Ok(());
            }
            Err(e) => last = Some(format!("{}: {e}", f.what)),
        }
    }
    let _ = k.exec(&del_ingress(wan));
    let _ = k.exec(&del_root(&ifb));
    Err(last.unwrap_or_default())
}

/// Take shaping off `applied.wan` (if that interface still exists) and the ifb's root qdisc.
/// The ifb itself stays (it is reused on the next WAN) unless `delete_ifb`.
pub fn remove(k: &mut dyn Kernel, applied: &Applied, ifb_name: &str, delete_ifb: bool) -> Vec<String> {
    let mut errs = Vec::new();
    if k.ifindex(&applied.wan.name) == Some(applied.wan.ifindex) {
        errs.extend(clear(k, &applied.wan));
    }
    if let Some(i) = k.ifindex(ifb_name) {
        errs.extend(clear(k, &Link { name: ifb_name.to_string(), ifindex: i }));
    }
    if delete_ifb {
        if let Err(e) = remove_ifb(k, ifb_name) {
            errs.push(e);
        }
    }
    errs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use nl80211::attr::Attrs;
    use std::collections::BTreeMap;

    /// A kernel that records requests, keeps a tiny link table, and refuses what it is told to.
    #[derive(Default)]
    struct Fake {
        log: Vec<Req>,
        links: BTreeMap<String, (u32, Option<String>)>,
        /// TCA_KIND / IFLA_INFO_KIND values the kernel does not know (every RTM_DELQDISC gets
        /// ENOENT, like a kernel with only default qdiscs)
        unknown: Vec<&'static str>,
        next_index: u32,
    }

    impl Fake {
        fn new() -> Fake {
            let mut f = Fake { next_index: 20, ..Default::default() };
            f.links.insert("usb0".into(), (3, None));
            f.links.insert("enx00e04c680001".into(), (7, None));
            f
        }
        fn kinds(&self) -> Vec<String> {
            self.log.iter().filter_map(kind_of).collect()
        }
        fn whats(&self) -> Vec<&str> {
            self.log.iter().map(|r| r.what.as_str()).collect()
        }
    }

    fn kind_of(r: &Req) -> Option<String> {
        match r.ty {
            tc::RTM_NEWQDISC | tc::RTM_NEWTCLASS | tc::RTM_NEWTFILTER => Attrs::parse(&r.payload[20..]).string(1),
            tc::RTM_NEWLINK => {
                let a = Attrs::parse(&r.payload[16..]);
                a.nested(tc::IFLA_LINKINFO).get(tc::IFLA_INFO_KIND).map(|k| String::from_utf8_lossy(k).into_owned())
            }
            _ => None,
        }
    }

    impl Kernel for Fake {
        fn exec(&mut self, r: &Req) -> Result<(), NlError> {
            self.log.push(r.clone());
            if let Some(k) = kind_of(r) {
                if self.unknown.contains(&k.as_str()) {
                    return Err(NlError { errno: tc::ENOENT, msg: Some(format!("Specified {k} kind is unknown")) });
                }
            }
            match r.ty {
                tc::RTM_DELQDISC => Err(NlError { errno: tc::ENOENT, msg: Some("Cannot find specified qdisc on specified device".into()) }),
                tc::RTM_NEWLINK if kind_of(r).is_some() => {
                    let a = Attrs::parse(&r.payload[16..]);
                    let name = a.string(tc::IFLA_IFNAME).unwrap();
                    if self.links.contains_key(&name) {
                        return Err(NlError { errno: tc::EEXIST, msg: None });
                    }
                    self.next_index += 1;
                    self.links.insert(name, (self.next_index, None));
                    Ok(())
                }
                tc::RTM_NEWLINK => {
                    let idx = u32::from_ne_bytes(r.payload[4..8].try_into().unwrap());
                    let alias = Attrs::parse(&r.payload[16..]).string(tc::IFLA_IFALIAS);
                    for (i, a) in self.links.values_mut() {
                        if *i == idx {
                            *a = alias.clone();
                        }
                    }
                    Ok(())
                }
                tc::RTM_DELLINK => {
                    let idx = u32::from_ne_bytes(r.payload[4..8].try_into().unwrap());
                    self.links.retain(|_, (i, _)| *i != idx);
                    Ok(())
                }
                _ => Ok(()),
            }
        }
        fn ifindex(&self, name: &str) -> Option<u32> {
            self.links.get(name).map(|(i, _)| *i)
        }
        fn ifalias(&self, name: &str) -> Option<String> {
            self.links.get(name).and_then(|(_, a)| a.clone())
        }
    }

    /// enabled, 20 Mbit/s down, 10 Mbit/s up, plus `extra` (which may override the rates)
    fn cfg(extra: &str) -> Config {
        let mut text = String::from("enabled = true\n");
        for (k, v) in [("download_kbit", 20000), ("upload_kbit", 10000)] {
            if !extra.contains(k) {
                text.push_str(&format!("{k} = {v}\n"));
            }
        }
        Config::parse(&(text + extra)).unwrap()
    }

    fn usb0() -> Link {
        Link { name: "usb0".into(), ifindex: 3 }
    }

    #[test]
    fn cake_both_directions() {
        let mut k = Fake::new();
        let a = apply(&mut k, &cfg(""), &usb0()).unwrap();
        assert_eq!(a.mode(), "cake");
        assert_eq!(a.fallback_reason, None);
        assert_eq!(a.egress.as_ref().map(|s| (s.device.name.as_str(), s.kbit, s.kind)), Some(("usb0", 10000, Kind::Cake)));
        let ing = a.ingress.as_ref().unwrap();
        assert_eq!((ing.device.name.as_str(), ing.kbit, ing.kind), ("ifb4wan", 20000, Kind::Cake));
        assert_eq!(a.filter, Some(FilterKind::Matchall));
        assert_eq!(k.kinds(), vec!["cake", "ifb", "cake", "ingress", "matchall"]);
        assert_eq!(k.ifalias("ifb4wan").as_deref(), Some("sqmd"), "the ifb is marked as ours");
        // the cake requests carry each direction's options
        let cakes: Vec<&Req> = k.log.iter().filter(|r| kind_of(r).as_deref() == Some("cake")).collect();
        let up = Attrs::parse(&cakes[0].payload[20..]).nested(2).u32(tc::TCA_CAKE_FLOW_MODE);
        let down = Attrs::parse(&cakes[1].payload[20..]).nested(2);
        assert_eq!(up, Some(tc::CAKE_FLOW_DUAL_SRC));
        assert_eq!(down.u32(tc::TCA_CAKE_FLOW_MODE), Some(tc::CAKE_FLOW_DUAL_DST));
        assert_eq!((down.u32(tc::TCA_CAKE_INGRESS), down.u32(tc::TCA_CAKE_WASH)), (Some(1), Some(1)));
        assert_eq!(down.u64(tc::TCA_CAKE_BASE_RATE64), Some(2_500_000));
        // the cake on the ifb is the ifb's root; the redirect points at the ifb
        let ifb = k.ifindex("ifb4wan").unwrap();
        assert_eq!(u32::from_ne_bytes(cakes[1].payload[4..8].try_into().unwrap()), ifb);
        let filt = k.log.iter().find(|r| r.ty == tc::RTM_NEWTFILTER).unwrap();
        assert_eq!(u32::from_ne_bytes(filt.payload[4..8].try_into().unwrap()), 3, "filter on usb0");
        assert!(filt.payload.windows(4).any(|w| w == ifb.to_ne_bytes()), "mirred target");
        // stale qdiscs are cleared first, on both devices
        assert!(k.whats().starts_with(&["remove root qdisc on usb0", "remove ingress qdisc on usb0"]));
    }

    #[test]
    fn falls_back_to_htb_fq_codel_without_cake() {
        let mut k = Fake::new();
        k.unknown = vec!["cake"];
        let a = apply(&mut k, &cfg(""), &usb0()).unwrap();
        assert_eq!(a.mode(), "fallback");
        let r = a.fallback_reason.as_deref().unwrap();
        assert!(r.contains("cake 10000 kbit/s (upload) on usb0") && r.contains("ENOENT"), "{r}");
        assert_eq!(a.egress.as_ref().unwrap().kind, Kind::HtbFqCodel);
        assert_eq!(a.ingress.as_ref().unwrap().kind, Kind::HtbFqCodel);
        // cake is tried once, not again for the download side
        assert_eq!(k.kinds(), vec!["cake", "htb", "htb", "fq_codel", "ifb", "htb", "htb", "fq_codel", "ingress", "matchall"]);
        // same rates in the fallback
        let class = k.log.iter().filter(|r| r.ty == tc::RTM_NEWTCLASS).collect::<Vec<_>>();
        let rate = |r: &Req| {
            let p = Attrs::parse(&r.payload[20..]).nested(2).get(tc::TCA_HTB_PARMS).unwrap().to_vec();
            u32::from_ne_bytes(p[8..12].try_into().unwrap())
        };
        assert_eq!((rate(class[0]), rate(class[1])), (1_250_000, 2_500_000));
    }

    #[test]
    fn a_new_rate_changes_only_the_rate() {
        let c = cfg("");
        let mut k = Fake::new();
        let mut a = apply(&mut k, &c, &usb0()).unwrap();
        k.log.clear();
        set_rate(&mut k, &c, &mut a, true, 50_000).unwrap();
        set_rate(&mut k, &c, &mut a, false, 9_000).unwrap();
        assert_eq!((a.ingress.as_ref().unwrap().kbit, a.egress.as_ref().unwrap().kbit), (50_000, 9_000));
        assert_eq!(k.whats(), vec!["change cake to 50000 kbit/s on ifb4wan", "change cake to 9000 kbit/s on usb0"]);
        for (r, bytes) in k.log.iter().zip([6_250_000u64, 1_125_000]) {
            assert_eq!((r.ty, r.flags), (tc::RTM_NEWQDISC, 0), "a change, never a new qdisc");
            let o = Attrs::parse(&r.payload[20..]).nested(2);
            assert_eq!(o.get(tc::TCA_CAKE_BASE_RATE64), Some(&bytes.to_ne_bytes()[..]));
            assert_eq!(o.u32(tc::TCA_CAKE_FLOW_MODE), None, "nothing but the rate");
        }
        // the fallback: its class and the leaf, whose target depends on the rate
        let mut k = Fake::new();
        k.unknown = vec!["cake"];
        let mut a = apply(&mut k, &c, &usb0()).unwrap();
        k.log.clear();
        set_rate(&mut k, &c, &mut a, false, 700).unwrap();
        assert_eq!(k.whats(), vec!["change htb class to 700 kbit/s on usb0", "change fq_codel to 700 kbit/s on usb0"]);
        assert!(k.log.iter().all(|r| r.flags == 0));
        // a direction that is not shaped, and a kernel that says no: the rate in place is kept
        k.unknown = vec!["fq_codel"];
        assert!(set_rate(&mut k, &c, &mut a, false, 800).is_err());
        assert_eq!(a.egress.as_ref().unwrap().kbit, 700);
        a.ingress = None;
        assert_eq!(set_rate(&mut k, &c, &mut a, true, 800), Ok(()));
    }

    #[test]
    fn configured_fq_codel_never_tries_cake() {
        let mut k = Fake::new();
        let a = apply(&mut k, &cfg("qdisc = \"fq_codel\"\n"), &usb0()).unwrap();
        assert_eq!((a.mode(), a.fallback_reason.as_deref()), ("fallback", None));
        assert!(!k.kinds().contains(&"cake".to_string()));
    }

    #[test]
    fn no_ifb_means_upload_only() {
        let mut k = Fake::new();
        k.unknown = vec!["ifb"];
        let a = apply(&mut k, &cfg(""), &usb0()).unwrap();
        assert!(a.egress.is_some() && a.ingress.is_none());
        assert!(a.ingress_note.as_deref().unwrap().contains("create ifb4wan (ifb): ENOENT"), "{:?}", a.ingress_note);
        assert_eq!(a.mode(), "cake");
        assert!(!k.kinds().contains(&"ingress".to_string()), "no ingress qdisc without an ifb");
    }

    #[test]
    fn u32_when_matchall_is_missing_and_cleanup_when_mirred_is() {
        let mut k = Fake::new();
        k.unknown = vec!["matchall"];
        let a = apply(&mut k, &cfg(""), &usb0()).unwrap();
        assert_eq!(a.filter, Some(FilterKind::U32));
        assert!(a.ingress.is_some());
        // without act_mirred the kernel refuses both classifiers (the action inside them fails):
        // no half setup is left behind
        let mut k = Fake::new();
        k.unknown = vec!["matchall", "u32"];
        let a = apply(&mut k, &cfg(""), &usb0()).unwrap();
        assert!(a.ingress.is_none() && a.filter.is_none());
        assert!(a.ingress_note.as_deref().unwrap().contains("u32 filter"));
        let last: Vec<&str> = k.whats().into_iter().rev().take(2).collect();
        assert_eq!(last, vec!["remove root qdisc on ifb4wan", "remove ingress qdisc on usb0"], "rolled back");
    }

    #[test]
    fn nothing_possible_is_an_error() {
        let mut k = Fake::new();
        k.unknown = vec!["cake", "htb", "ifb"];
        let e = apply(&mut k, &cfg(""), &usb0()).unwrap_err();
        assert!(e.contains("upload:") && e.contains("download:"), "{e}");
    }

    #[test]
    fn one_direction_only() {
        let mut k = Fake::new();
        let a = apply(&mut k, &cfg("download_kbit = 0\n"), &usb0()).unwrap();
        assert!(a.egress.is_some() && a.ingress.is_none() && a.ingress_note.is_none());
        assert!(!k.kinds().contains(&"ifb".to_string()));
        let mut k = Fake::new();
        let a = apply(&mut k, &cfg("upload_kbit = 0\n"), &usb0()).unwrap();
        assert!(a.egress.is_none() && a.ingress.is_some());
    }

    #[test]
    fn foreign_ifb_is_left_alone() {
        let mut k = Fake::new();
        k.links.insert("ifb4wan".into(), (30, Some("someone else".into())));
        let a = apply(&mut k, &cfg(""), &usb0()).unwrap();
        assert!(a.ingress.is_none());
        assert!(a.ingress_note.unwrap().contains("not created by sqmd"));
        assert_eq!(remove_ifb(&mut k, "ifb4wan"), Ok(false));
        assert!(k.links.contains_key("ifb4wan"), "never deleted");
    }

    #[test]
    fn remove_and_move() {
        let mut k = Fake::new();
        let c = cfg("");
        let a = apply(&mut k, &c, &usb0()).unwrap();
        k.log.clear();
        assert!(remove(&mut k, &a, &c.ifb, false).is_empty(), "ENOENT on delete is not an error");
        assert_eq!(k.whats(), vec!["remove root qdisc on usb0", "remove ingress qdisc on usb0", "remove root qdisc on ifb4wan", "remove ingress qdisc on ifb4wan"]);
        assert!(k.links.contains_key("ifb4wan"), "kept for the next WAN");
        // WAN change: the ifb is reused (no second create), the redirect comes from the new WAN
        let enx = Link { name: "enx00e04c680001".into(), ifindex: 7 };
        k.log.clear();
        let b = apply(&mut k, &c, &enx).unwrap();
        assert_eq!(b.ingress.as_ref().unwrap().device.ifindex, a.ingress.as_ref().unwrap().device.ifindex);
        assert_eq!(k.kinds(), vec!["cake", "cake", "ingress", "matchall"]);
        // the old WAN vanished (USB unplugged): nothing is sent to it
        k.links.remove("usb0");
        k.log.clear();
        remove(&mut k, &a, &c.ifb, true);
        assert!(!k.whats().iter().any(|w| w.contains("usb0")));
        assert!(!k.links.contains_key("ifb4wan"), "stop deletes our ifb");
        // a new interface with the old name is not mistaken for the old one
        k.links.insert("usb0".into(), (44, None));
        k.log.clear();
        remove(&mut k, &a, &c.ifb, false);
        assert!(!k.whats().iter().any(|w| w.contains("usb0")));
    }

    #[test]
    fn fallback_overhead_and_ptm() {
        let c = cfg("linklayer = \"ptm\"\noverhead = 30\n");
        let h = htb_class(&c, 65_000);
        assert_eq!((h.rate_bytes, h.overhead, h.linklayer), (8_000_000, 30, tc::TC_LINKLAYER_ETHERNET));
        let atm = htb_class(&cfg("linklayer = \"atm\"\noverhead = 44\n"), 8000);
        assert_eq!(atm.linklayer, tc::TC_LINKLAYER_ATM);
        let neg = htb_class(&cfg("linklayer = \"none\"\noverhead = -10\n"), 8000);
        assert_eq!(neg.overhead, 0, "htb has no negative overhead");
        let raw = cake_opts(&cfg("linklayer = \"none\"\n"), false);
        assert_eq!(raw.overhead, None);
        let triple = cake_opts(&cfg("per_host_fairness = false\nack_filter = \"on\"\n"), false);
        assert_eq!((triple.flow_mode, triple.ack_filter, triple.wash), (tc::CAKE_FLOW_TRIPLE, 1, false));
        assert_eq!(cake_opts(&cfg("ack_filter = \"on\"\n"), true).ack_filter, 0, "never on downloads");
    }
}
