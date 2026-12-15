//! The responder itself (RFC 6762 + RFC 6763), with no I/O and no clock of its own: the caller
//! passes `now`, hands in received datagrams and the current interface addresses, and sends what
//! `take_output` returns. That keeps every protocol decision testable on any OS, with a fake clock.
//!
//! One *link* is one (interface, address family) socket. Each link probes (3 queries 250 ms apart,
//! after a random 0-250 ms wait), then announces (3 times, 1 s then 2 s apart), then answers.
//! A name conflict on any link renames globally (host "OSSC" -> "OSSC-2"; instance
//! "OSSC SSH" -> "OSSC SSH (2)") and every link probes again.

use crate::records::{self, IfAddrs, Identity, Kind, Rec, Service};
use crate::wire::{
    CLASS_ANY, CLASS_IN, CLASS_TOP, FLAG_AA, FLAG_QR, FLAG_RD, FLAG_TC, Message, Name, Question, RData, Record,
    Section, Writer, rtype,
};
use crate::{debug, info, warn};
use std::cmp::Ordering;
use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

pub const MDNS_PORT: u16 = 5353;
pub const PROBE_COUNT: u8 = 3;
pub const PROBE_INTERVAL: Duration = Duration::from_millis(250);
pub const ANNOUNCE_COUNT: u8 = 3;
/// RFC 6762 §6.7: TTL cap in legacy unicast responses.
pub const LEGACY_TTL: u32 = 10;
/// Multicast and QU response payload limit: fits a 1500-byte MTU over IPv4 and IPv6.
pub const PACKET_LIMIT: usize = 1440;
/// Legacy (plain DNS) clients without EDNS accept 512 bytes.
pub const LEGACY_LIMIT: usize = 512;
/// RFC 6762 §6: a record is multicast at most once per second per interface...
const RATE_LIMIT: Duration = Duration::from_secs(1);
/// ...except in answer to a probe (defending our name), at most every 250 ms.
const PROBE_DEFENCE_LIMIT: Duration = Duration::from_millis(250);
/// RFC 6762 §8.1: after 15 conflicts within 10 s, wait 5 s before each further probe.
const CONFLICT_WINDOW: Duration = Duration::from_secs(10);
const CONFLICT_MAX: usize = 15;
const CONFLICT_BACKOFF: Duration = Duration::from_secs(5);
/// RFC 6762 §8.2: the loser of a simultaneous-probe tiebreak waits 1 s, then probes again.
const TIEBREAK_DEFER: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LinkId {
    pub ifindex: u32,
    pub v6: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dest {
    /// 224.0.0.251:5353 or [ff02::fb]:5353 on the link
    Multicast,
    Unicast(SocketAddr),
}

#[derive(Clone, Debug)]
pub struct Out {
    pub link: LinkId,
    pub dest: Dest,
    pub data: Vec<u8>,
}

/// One link as the I/O layer sees it: a socket is open for it and the interface has these
/// addresses (both families; the records are per interface, whichever family carries them).
#[derive(Clone, Debug)]
pub struct LinkInfo {
    pub id: LinkId,
    /// for logs, e.g. "wlan0/ipv4"
    pub name: String,
    pub addrs: IfAddrs,
}

#[derive(Clone, Debug)]
pub struct ServiceConf {
    /// instance name; "{hostname}" is replaced by the current host label
    pub template: String,
    pub stype: Name,
    pub port: u16,
    pub txt: Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Probing { sent: u8, next: Instant },
    Announcing { sent: u8, next: Instant },
    Running,
    /// lost a simultaneous-probe tiebreak: probe again at `until`
    Deferred { until: Instant },
}

impl Phase {
    fn verified(&self) -> bool {
        matches!(self, Phase::Announcing { .. } | Phase::Running)
    }
}

struct Pending {
    idx: usize,
    due: Instant,
    /// set when only a truncated (TC) query from this host asked for it: its follow-up
    /// known-answer packets may still cancel it (RFC 6762 §7.2)
    tc_from: Option<IpAddr>,
}

struct Link {
    name: String,
    addrs: IfAddrs,
    recs: Vec<Rec>,
    /// when each record in `recs` was last multicast on this link
    last_mcast: Vec<Option<Instant>>,
    phase: Phase,
    /// records other hosts may have cached from us here: these get goodbye packets
    live: Vec<Record>,
    pending: Vec<Pending>,
}

/// xorshift64*: the random delays RFC 6762 asks for; nothing here needs to be unpredictable.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// uniform in [lo, hi) milliseconds
    fn ms(&mut self, lo: u64, hi: u64) -> Duration {
        Duration::from_millis(lo + self.next() % (hi - lo).max(1))
    }
}

pub struct Engine {
    host_base: String,
    services: Vec<ServiceConf>,
    /// 1 = the configured name; n > 1 = "-n" after conflicts
    host_n: u32,
    inst_n: Vec<u32>,
    links: BTreeMap<LinkId, Link>,
    /// every address of ours on every link: packets from these are our own (looped back) or a
    /// second responder on this host, and are never treated as conflicts
    own: Vec<IpAddr>,
    rng: Rng,
    conflicts: VecDeque<Instant>,
    out: Vec<Out>,
}

/// An instance label from its template: "{hostname} SSH" -> "OSSC SSH", plus " (n)" after
/// conflicts; cut (at a character boundary) to fit the 63-byte label limit.
pub fn instance_label(template: &str, host: &str, n: u32) -> String {
    let mut base = template.replace("{hostname}", host);
    let suffix = if n > 1 { format!(" ({n})") } else { String::new() };
    while base.len() + suffix.len() > 63 {
        base.pop();
    }
    base + &suffix
}

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(a) => a.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// A record already known to the asker with at least half our TTL is left out (RFC 6762 §7.1).
fn suppressed(r: &Record, known: &[Record]) -> bool {
    known.iter().any(|k| k.same_rr(r) && k.ttl >= r.ttl / 2)
}

/// RFC 6762 §8.2: compare two record sets as sorted (class, type, rdata) lists.
fn compare_sets(ours: &[&Record], theirs: &[&Record]) -> Ordering {
    let key = |r: &&Record| (r.class, r.rtype, r.rdata.canonical());
    let mut a: Vec<_> = ours.iter().map(key).collect();
    let mut b: Vec<_> = theirs.iter().map(key).collect();
    a.sort();
    b.sort();
    a.cmp(&b)
}

fn probe_names(recs: &[Rec]) -> Vec<Name> {
    let mut names: Vec<Name> = Vec::new();
    for r in recs.iter().filter(|r| r.probed()) {
        if !names.contains(&r.rr.name) {
            names.push(r.rr.name.clone());
        }
    }
    names
}

/// Some(name) if a simultaneous probe in `msg` beats ours for that name.
fn lost_tiebreak(recs: &[Rec], msg: &Message) -> Option<Name> {
    for name in probe_names(recs) {
        let theirs: Vec<&Record> = msg.authority.iter().filter(|r| r.class == CLASS_IN && r.name == name).collect();
        if theirs.is_empty() {
            continue;
        }
        let ours: Vec<&Record> = recs.iter().filter(|r| r.probed() && r.rr.name == name).map(|r| &r.rr).collect();
        if compare_sets(&ours, &theirs) == Ordering::Less {
            return Some(name);
        }
    }
    None
}

fn probe_packet(recs: &[Rec], first: bool) -> Vec<u8> {
    let mut w = Writer::new(0, 0, PACKET_LIMIT);
    // the first probe asks for unicast replies (QU), the next two for multicast ones
    let qclass = CLASS_IN | if first { CLASS_TOP } else { 0 };
    for name in probe_names(recs) {
        w.question(&Question { name, qtype: rtype::ANY, qclass });
    }
    for r in recs.iter().filter(|r| r.probed()) {
        // proposed records go in the authority section, without the cache-flush bit
        let mut rr = r.rr.clone();
        rr.flush = false;
        w.record(Section::Authority, &rr);
    }
    w.finish()
}

/// Responses (QR, AA; ID 0 for multicast) split over as many packets as needed; additional
/// records go into the last packet as far as they fit.
fn push_packets(out: &mut Vec<Out>, link: LinkId, dest: &Dest, id: u16, answers: &[Record], additional: &[Record]) {
    let flags = FLAG_QR | FLAG_AA;
    let mut w = Writer::new(id, flags, PACKET_LIMIT);
    for a in answers {
        if w.record(Section::Answer, a) {
            continue;
        }
        if w.records() > 0 {
            let full = std::mem::replace(&mut w, Writer::new(id, flags, PACKET_LIMIT));
            out.push(Out { link, dest: dest.clone(), data: full.finish() });
            if w.record(Section::Answer, a) {
                continue;
            }
        }
        debug!("record {} does not fit in one packet; not sent", a.name);
    }
    for a in additional {
        w.record(Section::Additional, a);
    }
    if w.records() > 0 {
        out.push(Out { link, dest: dest.clone(), data: w.finish() });
    }
}

fn goodbye(out: &mut Vec<Out>, link: LinkId, recs: &[Record]) {
    let bye: Vec<Record> = recs.iter().map(|r| Record { ttl: 0, ..r.clone() }).collect();
    push_packets(out, link, &Dest::Multicast, 0, &bye, &[]);
}

/// Records to add to a response (RFC 6763 §12, RFC 6762 §6.2): an instance PTR brings its SRV,
/// TXT and the host addresses; SRV brings the addresses; an address brings the other family's
/// addresses, or an NSEC saying there are none. Minus the answers and what the asker knows.
fn additionals(recs: &[Rec], answers: &[usize], known: &[Record]) -> Vec<usize> {
    let has = |t: u16| recs.iter().any(|r| r.kind == Kind::Host && r.rr.rtype == t);
    let host_nsec = recs.iter().position(|r| r.kind == Kind::Negative && r.rr.rtype == rtype::NSEC && recs.iter().any(|h| h.kind == Kind::Host && h.rr.name == r.rr.name));
    let addresses = |want: &mut Vec<usize>, of: Option<u16>| {
        for (j, r) in recs.iter().enumerate() {
            if r.kind == Kind::Host && of.is_none_or(|t| r.rr.rtype == t) {
                want.push(j);
            }
        }
        let missing = match of {
            Some(t) => !has(t),
            None => !has(rtype::A) || !has(rtype::AAAA),
        };
        if missing {
            want.extend(host_nsec);
        }
    };
    let mut want = Vec::new();
    for &i in answers {
        let r = &recs[i];
        match (r.kind, &r.rr.rdata) {
            (Kind::Browse, RData::Ptr(target)) => {
                let before = want.len();
                for (j, x) in recs.iter().enumerate() {
                    if x.kind == Kind::Instance && x.rr.name == *target {
                        want.push(j);
                    }
                }
                if want.len() > before {
                    addresses(&mut want, None);
                }
            }
            (Kind::Instance, RData::Srv { .. }) => addresses(&mut want, None),
            (Kind::Host, RData::A(_)) => addresses(&mut want, Some(rtype::AAAA)),
            (Kind::Host, RData::Aaaa(_)) => addresses(&mut want, Some(rtype::A)),
            _ => {}
        }
    }
    let mut out: Vec<usize> = Vec::new();
    for j in want {
        if !out.contains(&j) && !answers.contains(&j) && !suppressed(&recs[j].rr, known) {
            out.push(j);
        }
    }
    out
}

fn legacy_rr(r: &Record) -> Record {
    Record { ttl: r.ttl.min(LEGACY_TTL), flush: false, ..r.clone() }
}

/// RFC 6762 §6.7: a unicast reply to the querier's port with its ID and question, TTLs capped
/// at 10 s, no cache-flush bits. NSEC (negative) records go in the additional section.
fn legacy_reply(recs: &[Rec], msg: &Message, answers: &[usize], extra: &[usize]) -> Vec<u8> {
    let mut w = Writer::new(msg.id, FLAG_QR | FLAG_AA | (msg.flags & FLAG_RD), LEGACY_LIMIT);
    for q in &msg.questions {
        if !w.question(q) {
            w.set_flags(w.flags() | FLAG_TC);
            return w.finish();
        }
    }
    let (neg, pos): (Vec<usize>, Vec<usize>) = answers.iter().partition(|&&i| recs[i].kind == Kind::Negative);
    for &i in &pos {
        if !w.record(Section::Answer, &legacy_rr(&recs[i].rr)) {
            w.set_flags(w.flags() | FLAG_TC);
            return w.finish();
        }
    }
    for &i in neg.iter().chain(extra) {
        w.record(Section::Additional, &legacy_rr(&recs[i].rr));
    }
    w.finish()
}

fn probe_delay(rng: &mut Rng, conflicts: &VecDeque<Instant>, now: Instant) -> Duration {
    let recent = conflicts.iter().filter(|&&t| now.saturating_duration_since(t) < CONFLICT_WINDOW).count();
    if recent >= CONFLICT_MAX { CONFLICT_BACKOFF } else { rng.ms(0, 250) }
}

impl Engine {
    pub fn new(host: String, services: Vec<ServiceConf>, seed: u64) -> Engine {
        let inst_n = vec![1; services.len()];
        Engine {
            host_base: host,
            services,
            host_n: 1,
            inst_n,
            links: BTreeMap::new(),
            own: Vec::new(),
            rng: Rng::new(seed),
            conflicts: VecDeque::new(),
            out: Vec::new(),
        }
    }

    pub fn host_label(&self) -> String {
        if self.host_n <= 1 { self.host_base.clone() } else { format!("{}-{}", self.host_base, self.host_n) }
    }

    pub fn host_fqdn(&self) -> String {
        format!("{}.local", self.host_label())
    }

    pub fn identity(&self) -> Identity {
        let host = self.host_label();
        let services = self
            .services
            .iter()
            .zip(&self.inst_n)
            .map(|(s, &n)| Service {
                instance: instance_label(&s.template, &host, n),
                stype: s.stype.clone(),
                port: s.port,
                txt: s.txt.clone(),
            })
            .collect();
        Identity { host, services }
    }

    #[cfg(test)]
    pub fn phase(&self, link: LinkId) -> Option<Phase> {
        self.links.get(&link).map(|l| l.phase)
    }

    pub fn take_output(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// The links the I/O layer has sockets for, with their interfaces' addresses. New links start
    /// probing; links that are gone get goodbyes (sent while their socket still exists: flush the
    /// output before closing it); changed addresses send goodbyes for what went away and, when
    /// something was added, probe again.
    pub fn set_links(&mut self, now: Instant, infos: Vec<LinkInfo>) {
        let id = self.identity();
        let fqdn = self.host_fqdn();
        let gone: Vec<LinkId> = self.links.keys().filter(|k| !infos.iter().any(|i| i.id == **k)).copied().collect();
        for g in gone {
            if let Some(l) = self.links.remove(&g) {
                info!("{}: no longer used", l.name);
                if !l.live.is_empty() {
                    goodbye(&mut self.out, g, &l.live);
                }
            }
        }
        for info in infos {
            let delay = probe_delay(&mut self.rng, &self.conflicts, now);
            match self.links.get_mut(&info.id) {
                None => {
                    let recs = records::link_records(&id, &info.addrs);
                    info!("{}: probing for {fqdn} ({})", info.name, info.addrs.describe());
                    self.links.insert(
                        info.id,
                        Link {
                            name: info.name,
                            addrs: info.addrs,
                            last_mcast: vec![None; recs.len()],
                            recs,
                            phase: Phase::Probing { sent: 0, next: now + delay },
                            live: Vec::new(),
                            pending: Vec::new(),
                        },
                    );
                }
                Some(l) if l.addrs == info.addrs => l.name = info.name,
                Some(l) => {
                    let new = records::link_records(&id, &info.addrs);
                    let added = new.iter().any(|r| r.kind != Kind::Negative && !l.recs.iter().any(|o| o.rr.same_rr(&r.rr)));
                    let removed: Vec<Record> = l.live.iter().filter(|o| !new.iter().any(|r| r.rr.same_rr(o))).cloned().collect();
                    if !removed.is_empty() {
                        goodbye(&mut self.out, info.id, &removed);
                    }
                    l.live.retain(|o| new.iter().any(|r| r.rr.same_rr(o)));
                    l.name = info.name;
                    l.addrs = info.addrs;
                    l.last_mcast = vec![None; new.len()];
                    l.recs = new;
                    l.pending.clear();
                    if added || !l.phase.verified() {
                        info!("{}: addresses now {}; probing again", l.name, l.addrs.describe());
                        l.phase = Phase::Probing { sent: 0, next: now + delay };
                    } else {
                        info!("{}: addresses now {}", l.name, l.addrs.describe());
                    }
                }
            }
        }
        let mut own: Vec<IpAddr> = Vec::new();
        for l in self.links.values() {
            own.extend(l.addrs.v4.iter().map(|(a, _)| IpAddr::V4(*a)));
            own.extend(l.addrs.v6.iter().map(|(a, _)| IpAddr::V6(*a)));
        }
        own.sort();
        own.dedup();
        self.own = own;
    }

    /// One received datagram from `src` on `link`.
    pub fn on_packet(&mut self, now: Instant, link: LinkId, src: SocketAddr, data: &[u8]) {
        let Some(l) = self.links.get(&link) else { return };
        let ip = canonical_ip(src.ip());
        let from_self = self.own.contains(&ip);
        if !from_self && !l.addrs.on_link(ip) {
            debug!("{}: ignoring a packet from off-link {src}", l.name);
            return;
        }
        let msg = match Message::parse(data) {
            Ok(m) => m,
            Err(e) => {
                debug!("{}: bad packet from {src} ({} bytes): {e}", l.name, data.len());
                return;
            }
        };
        if msg.opcode() != 0 || msg.rcode() != 0 {
            return;
        }
        if msg.is_response() {
            // RFC 6762 §11: responses must come from port 5353; our own are not conflicts
            if src.port() == MDNS_PORT && !from_self {
                self.on_response(now, link, &msg, ip);
            }
        } else {
            self.on_query(now, link, src, from_self, &msg);
        }
    }

    fn note_conflict(&mut self, now: Instant) {
        self.conflicts.push_back(now);
        while self.conflicts.front().is_some_and(|&t| now.saturating_duration_since(t) >= CONFLICT_WINDOW) {
            self.conflicts.pop_front();
        }
    }

    fn on_response(&mut self, now: Instant, link: LinkId, msg: &Message, from: IpAddr) {
        let Some(l) = self.links.get_mut(&link) else { return };
        let probing = !l.phase.verified();
        let mut conflicts: Vec<Name> = Vec::new();
        for r in msg.answers.iter().chain(&msg.additional) {
            if r.class != CLASS_IN || r.ttl == 0 {
                continue;
            }
            // duplicate answer suppression (§7.4): someone else just multicast it
            let recs = &l.recs;
            l.pending.retain(|p| {
                let mine = &recs[p.idx].rr;
                !(mine.same_rr(r) && r.ttl >= mine.ttl / 2)
            });
            let ours: Vec<&Rec> = l.recs.iter().filter(|x| x.probed() && x.rr.name == r.name).collect();
            if ours.is_empty() || l.recs.iter().any(|x| x.rr.same_rr(r)) {
                continue; // not a name we claim, or identical data (no conflict, RFC 6762 §9)
            }
            // while probing any record for the name is a conflict; once ours, only a different
            // record of a type we publish (§9)
            let conflict = probing || ours.iter().any(|x| x.rr.rtype == r.rtype);
            if conflict && !conflicts.contains(&r.name) {
                conflicts.push(r.name.clone());
            }
        }
        if conflicts.is_empty() {
            return;
        }
        let names: Vec<String> = conflicts.iter().map(Name::to_string).collect();
        let name = l.name.clone();
        if probing {
            warn!("{name}: name conflict while probing: {} already used by {from}", names.join(", "));
            self.rename(now, &conflicts);
        } else {
            warn!("{name}: {from} sent records conflicting with ours for {}; probing again", names.join(", "));
            self.note_conflict(now);
            // §9: back to probing at once (the conflicts deque only holds the last 10 s)
            let delay = if self.conflicts.len() >= CONFLICT_MAX { CONFLICT_BACKOFF } else { Duration::ZERO };
            if let Some(l) = self.links.get_mut(&link) {
                l.phase = Phase::Probing { sent: 0, next: now + delay };
                l.pending.clear();
            }
        }
    }

    /// A conflict while probing: pick the next name and probe again everywhere.
    fn rename(&mut self, now: Instant, names: &[Name]) {
        let old = self.identity();
        if records::host_name(&old.host).is_some_and(|h| names.contains(&h)) {
            self.host_n = self.host_n.saturating_add(1).max(2);
            self.inst_n.iter_mut().for_each(|n| *n = 1);
            warn!("{}.local is taken by another host; now using {}", old.host, self.host_fqdn());
        } else {
            for (i, s) in old.services.iter().enumerate() {
                if records::instance_name(s).is_some_and(|n| names.contains(&n)) {
                    self.inst_n[i] = self.inst_n[i].saturating_add(1).max(2);
                    let new = instance_label(&self.services[i].template, &old.host, self.inst_n[i]);
                    warn!("service name \"{}\" is taken by another host; now using \"{new}\"", s.instance);
                }
            }
        }
        self.note_conflict(now);
        let id = self.identity();
        let Engine { links, rng, conflicts, out, .. } = self;
        for (&lid, l) in links.iter_mut() {
            let new = records::link_records(&id, &l.addrs);
            let removed: Vec<Record> = l.live.iter().filter(|o| !new.iter().any(|r| r.rr.same_rr(o))).cloned().collect();
            if !removed.is_empty() {
                goodbye(out, lid, &removed);
            }
            l.live.retain(|o| new.iter().any(|r| r.rr.same_rr(o)));
            l.last_mcast = vec![None; new.len()];
            l.recs = new;
            l.pending.clear();
            l.phase = Phase::Probing { sent: 0, next: now + probe_delay(rng, conflicts, now) };
        }
    }

    fn on_query(&mut self, now: Instant, link: LinkId, src: SocketAddr, from_self: bool, msg: &Message) {
        let Engine { links, rng, out, .. } = self;
        let Some(l) = links.get_mut(&link) else { return };
        let ip = canonical_ip(src.ip());
        let legacy = src.port() != MDNS_PORT;
        let is_probe = !msg.authority.is_empty();

        if msg.questions.is_empty() {
            // a follow-up known-answer packet of a truncated query (§7.2)
            if !msg.answers.is_empty() {
                let recs = &l.recs;
                l.pending.retain(|p| !(p.tc_from == Some(ip) && suppressed(&recs[p.idx].rr, &msg.answers)));
            }
            return;
        }
        if matches!(l.phase, Phase::Probing { .. }) && is_probe && !from_self {
            if let Some(name) = lost_tiebreak(&l.recs, msg) {
                info!("{}: {src} is probing for {name} too and wins the tiebreak; probing again in 1 s", l.name);
                l.phase = Phase::Deferred { until: now + TIEBREAK_DEFER };
            }
            return;
        }
        if !l.phase.verified() {
            return; // nothing is ours yet
        }

        // (record index, asked with QU)
        let mut answers: Vec<(usize, bool)> = Vec::new();
        let mut add = |i: usize, qu: bool| match answers.iter_mut().find(|(j, _)| *j == i) {
            Some(a) => a.1 &= qu, // any QM question for it means multicast
            None => answers.push((i, qu)),
        };
        for q in &msg.questions {
            if q.class() != CLASS_IN && q.class() != CLASS_ANY {
                continue;
            }
            let mut matched = false;
            for (i, r) in l.recs.iter().enumerate() {
                if r.kind == Kind::Negative || r.rr.name != q.name || (q.qtype != rtype::ANY && q.qtype != r.rr.rtype) {
                    continue;
                }
                matched = true;
                if !suppressed(&r.rr, &msg.answers) {
                    add(i, q.unicast());
                }
            }
            if !matched && q.qtype != rtype::ANY {
                // a unique name of ours without that type: say so with NSEC (§6.1)
                if let Some(i) = l.recs.iter().position(|r| r.kind == Kind::Negative && r.rr.name == q.name) {
                    if !suppressed(&l.recs[i].rr, &msg.answers) {
                        add(i, q.unicast());
                    }
                }
            }
        }
        if answers.is_empty() {
            return;
        }

        if legacy {
            let idx: Vec<usize> = answers.iter().map(|a| a.0).collect();
            let extra = additionals(&l.recs, &idx, &[]);
            out.push(Out { link, dest: Dest::Unicast(src), data: legacy_reply(&l.recs, msg, &idx, &extra) });
            return;
        }

        // QU: unicast if we multicast the record within the last quarter of its TTL (§5.4)
        let (mut uni, mut multi) = (Vec::new(), Vec::new());
        for (i, qu) in answers {
            let quarter = Duration::from_secs(u64::from(l.recs[i].rr.ttl) / 4);
            if qu && l.last_mcast[i].is_some_and(|t| now.saturating_duration_since(t) < quarter) {
                uni.push(i);
            } else {
                multi.push(i);
            }
        }
        if !uni.is_empty() {
            let extra = additionals(&l.recs, &uni, &msg.answers);
            let a: Vec<Record> = uni.iter().map(|&i| l.recs[i].rr.clone()).collect();
            let e: Vec<Record> = extra.iter().map(|&i| l.recs[i].rr.clone()).collect();
            push_packets(out, link, &Dest::Unicast(src), msg.id, &a, &e);
        }
        if multi.is_empty() {
            return;
        }
        let all_unique = multi.iter().all(|&i| l.recs[i].rr.flush);
        let delay = if is_probe || (all_unique && !msg.truncated()) {
            Duration::ZERO // only we can answer: no reason to wait (§6)
        } else if msg.truncated() {
            rng.ms(400, 500) // more known answers follow (§7.2)
        } else {
            rng.ms(20, 120) // shared records: other responders may answer too (§6)
        };
        let gap = if is_probe { PROBE_DEFENCE_LIMIT } else { RATE_LIMIT };
        let tc_from = msg.truncated().then_some(ip);
        for i in multi {
            let mut due = now + delay;
            if let Some(t) = l.last_mcast[i] {
                due = due.max(t + gap);
            }
            match l.pending.iter_mut().find(|p| p.idx == i) {
                Some(p) => {
                    p.due = p.due.min(due);
                    if p.tc_from != tc_from {
                        p.tc_from = None;
                    }
                }
                None => l.pending.push(Pending { idx: i, due, tc_from }),
            }
        }
    }

    /// Run everything that is due at `now`; returns when to call again.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let fqdn = self.host_fqdn();
        let Engine { links, out, .. } = self;
        for (&id, l) in links.iter_mut() {
            loop {
                match l.phase {
                    Phase::Deferred { until } if now >= until => l.phase = Phase::Probing { sent: 0, next: now },
                    Phase::Probing { sent, next } if now >= next => {
                        if sent < PROBE_COUNT {
                            out.push(Out { link: id, dest: Dest::Multicast, data: probe_packet(&l.recs, sent == 0) });
                            l.phase = Phase::Probing { sent: sent + 1, next: now + PROBE_INTERVAL };
                        } else {
                            info!("{}: {fqdn} is ours ({}); announcing", l.name, l.addrs.describe());
                            l.phase = Phase::Announcing { sent: 0, next: now };
                        }
                    }
                    Phase::Announcing { sent, next } if now >= next => {
                        let all: Vec<Record> = l.recs.iter().filter(|r| r.kind != Kind::Negative).map(|r| r.rr.clone()).collect();
                        push_packets(out, id, &Dest::Multicast, 0, &all, &[]);
                        for (i, r) in l.recs.iter().enumerate() {
                            if r.kind != Kind::Negative {
                                l.last_mcast[i] = Some(now);
                            }
                        }
                        l.live = all;
                        l.pending.clear();
                        let sent = sent + 1;
                        l.phase = if sent >= ANNOUNCE_COUNT {
                            Phase::Running
                        } else {
                            Phase::Announcing { sent, next: now + Duration::from_secs(1 << (sent - 1)) }
                        };
                    }
                    _ => break,
                }
            }
            if !l.phase.verified() {
                l.pending.clear();
                continue;
            }
            let due: Vec<usize> = l.pending.iter().filter(|p| p.due <= now).map(|p| p.idx).collect();
            if due.is_empty() {
                continue;
            }
            l.pending.retain(|p| p.due > now);
            let extra = additionals(&l.recs, &due, &[]);
            let a: Vec<Record> = due.iter().map(|&i| l.recs[i].rr.clone()).collect();
            let e: Vec<Record> = extra.iter().map(|&i| l.recs[i].rr.clone()).collect();
            push_packets(out, id, &Dest::Multicast, 0, &a, &e);
            for &i in due.iter().chain(&extra) {
                l.last_mcast[i] = Some(now);
            }
        }
        self.next_deadline()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.links
            .values()
            .flat_map(|l| {
                let phase = match l.phase {
                    Phase::Probing { next, .. } | Phase::Announcing { next, .. } => Some(next),
                    Phase::Deferred { until } => Some(until),
                    Phase::Running => None,
                };
                phase.into_iter().chain(l.pending.iter().map(|p| p.due))
            })
            .min()
    }

    /// Goodbye packets (TTL 0) for everything we announced; returns the number of links.
    pub fn shutdown(&mut self) -> usize {
        let mut n = 0;
        for (&id, l) in self.links.iter_mut() {
            if !l.live.is_empty() {
                goodbye(&mut self.out, id, &l.live);
                l.live.clear();
                n += 1;
            }
            l.pending.clear();
        }
        n
    }
}
