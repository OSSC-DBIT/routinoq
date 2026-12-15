//! Protocol tests for the engine with an injected clock: probing/announcing schedule, conflicts,
//! tiebreaks, legacy unicast, QU/QM, known-answer suppression, rate limits, goodbyes, address
//! changes, two responders on one simulated link, and garbage input.

use crate::engine::*;
use crate::records::IfAddrs;
use crate::wire::*;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

const LAN: LinkId = LinkId { ifindex: 3, v6: false };

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn n(s: &str) -> Name {
    Name::dotted(s).unwrap()
}

fn inst(i: &str, t: &str) -> Name {
    n(t).child(i.as_bytes()).unwrap()
}

fn services() -> Vec<ServiceConf> {
    vec![
        ServiceConf { template: "{hostname} SSH".into(), stype: n("_ssh._tcp"), port: 22, txt: vec![] },
        ServiceConf { template: "{hostname} Web".into(), stype: n("_http._tcp"), port: 80, txt: vec![b"path=/".to_vec()] },
    ]
}

fn engine(seed: u64) -> Engine {
    Engine::new("OSSC".into(), services(), seed)
}

fn addrs(ips: &[&str]) -> IfAddrs {
    IfAddrs { v4: ips.iter().map(|ip| (ip.parse().unwrap(), 24)).collect(), v6: vec![] }
}

fn info(ips: &[&str]) -> LinkInfo {
    LinkInfo { id: LAN, name: "wlan0/ipv4".into(), addrs: addrs(ips) }
}

fn sa(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

fn parse(o: &Out) -> Message {
    Message::parse(&o.data).expect("engine output parses")
}

/// Step the engine through every deadline up to `until`; all output with its send time.
fn run_until(e: &mut Engine, from: Instant, until: Instant) -> Vec<(Instant, Out)> {
    let mut t = from;
    let mut all = Vec::new();
    for _ in 0..10_000 {
        let next = e.tick(t);
        all.extend(e.take_output().into_iter().map(|o| (t, o)));
        match next {
            Some(x) if x <= until => t = if x > t { x } else { t + ms(1) },
            _ => break,
        }
    }
    all
}

/// An engine that has probed and announced 10.42.0.1 on LAN; returns it and a quiet moment.
fn running() -> (Engine, Instant) {
    let t0 = Instant::now();
    let mut e = engine(1);
    e.set_links(t0, vec![info(&["10.42.0.1"])]);
    run_until(&mut e, t0, t0 + ms(10_000));
    assert_eq!(e.phase(LAN), Some(Phase::Running));
    (e, t0 + ms(10_000))
}

fn query(id: u16, flags: u16, qs: &[(Name, u16, bool)], known: &[Record], authority: &[Record]) -> Vec<u8> {
    let mut w = Writer::new(id, flags, 9000);
    for (name, qtype, qu) in qs {
        assert!(w.question(&Question { name: name.clone(), qtype: *qtype, qclass: CLASS_IN | if *qu { CLASS_TOP } else { 0 } }));
    }
    for k in known {
        assert!(w.record(Section::Answer, k));
    }
    for a in authority {
        assert!(w.record(Section::Authority, a));
    }
    w.finish()
}

fn response(records: &[Record]) -> Vec<u8> {
    let mut w = Writer::new(0, FLAG_QR | FLAG_AA, 9000);
    for r in records {
        assert!(w.record(Section::Answer, r));
    }
    w.finish()
}

fn a_rec(name: &str, ip: &str, ttl: u32) -> Record {
    Record { name: n(name), rtype: rtype::A, class: CLASS_IN, flush: true, ttl, rdata: RData::A(ip.parse().unwrap()) }
}

fn ssh_ptr(ttl: u32) -> Record {
    Record { name: n("_ssh._tcp.local"), rtype: rtype::PTR, class: CLASS_IN, flush: false, ttl, rdata: RData::Ptr(inst("OSSC SSH", "_ssh._tcp.local")) }
}

fn show(rs: &[Record]) -> Vec<String> {
    rs.iter().map(|r| format!("{} {} {}", r.name, type_name(r.rtype), r.rdata)).collect()
}

#[test]
fn probe_and_announce_schedule() {
    let t0 = Instant::now();
    let mut e = engine(7);
    e.set_links(t0, vec![info(&["10.42.0.1"])]);
    assert!(e.take_output().is_empty());
    let outs = run_until(&mut e, t0, t0 + ms(10_000));
    assert_eq!(outs.len(), 6, "3 probes + 3 announcements");
    let d = outs[0].0 - t0;
    assert!(d < ms(250), "random initial wait {d:?}");
    let rel: Vec<Duration> = outs.iter().map(|(t, _)| *t - t0 - d).collect();
    assert_eq!(rel, vec![ms(0), ms(250), ms(500), ms(750), ms(1750), ms(3750)]);

    for (i, (_, o)) in outs[..3].iter().enumerate() {
        assert_eq!(o.dest, Dest::Multicast);
        let m = parse(o);
        assert!(!m.is_response());
        let qs: Vec<String> = m.questions.iter().map(|q| format!("{} {}", q.name, type_name(q.qtype))).collect();
        assert_eq!(qs, vec!["OSSC.local ANY", "OSSC SSH._ssh._tcp.local ANY", "OSSC Web._http._tcp.local ANY"]);
        assert!(m.questions.iter().all(|q| q.unicast() == (i == 0)), "QU on the first probe only");
        assert_eq!(
            show(&m.authority),
            vec![
                "OSSC.local A 10.42.0.1",
                "OSSC SSH._ssh._tcp.local SRV 0 0 22 OSSC.local",
                "OSSC SSH._ssh._tcp.local TXT \"\"",
                "OSSC Web._http._tcp.local SRV 0 0 80 OSSC.local",
                "OSSC Web._http._tcp.local TXT \"path=/\"",
            ]
        );
        assert!(m.authority.iter().all(|r| !r.flush), "no cache-flush in probes");
    }
    for (_, o) in &outs[3..] {
        let m = parse(o);
        assert!(m.is_response() && m.flags & FLAG_AA != 0);
        assert_eq!(m.id, 0);
        assert!(m.questions.is_empty());
        assert_eq!(m.answers.len(), 10);
        for r in &m.answers {
            assert_eq!(r.flush, r.rtype != rtype::PTR || r.name.to_string().ends_with("in-addr.arpa"), "{r:?}");
            assert!(r.rtype != rtype::NSEC, "NSEC is not announced");
        }
    }
    assert_eq!(e.phase(LAN), Some(Phase::Running));
    assert_eq!(e.next_deadline(), None, "idle when running");
}

#[test]
fn nothing_is_answered_before_probing_completes() {
    let t0 = Instant::now();
    let mut e = engine(1);
    e.set_links(t0, vec![info(&["10.42.0.1"])]);
    e.on_packet(t0, LAN, sa("10.42.0.105:40000"), &query(1, 0, &[(n("OSSC.local"), rtype::A, false)], &[], &[]));
    e.tick(t0);
    assert!(e.take_output().iter().all(|o| o.dest == Dest::Multicast && !parse(o).is_response()));
}

#[test]
fn legacy_unicast_reply_shape() {
    let (mut e, t) = running();
    let q = query(0x1234, FLAG_RD, &[(n("ossc.LOCAL"), rtype::A, false)], &[], &[]);
    let src = sa("10.42.0.105:40000");
    e.on_packet(t, LAN, src, &q);
    e.tick(t);
    let out = e.take_output();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].dest, Dest::Unicast(src));
    assert!(out[0].data.len() <= LEGACY_LIMIT);
    let m = parse(&out[0]);
    assert_eq!(m.id, 0x1234);
    assert_eq!(m.flags, FLAG_QR | FLAG_AA | FLAG_RD);
    // the question is echoed byte for byte (a plain DNS resolver checks it)
    assert_eq!(&out[0].data[12..q.len()], &q[12..]);
    assert_eq!(show(&m.answers), vec!["OSSC.local A 10.42.0.1"]);
    assert_eq!(show(&m.additional), vec!["OSSC.local NSEC OSSC.local A"]);
    for r in m.answers.iter().chain(&m.additional) {
        assert_eq!(r.ttl, LEGACY_TTL);
        assert!(!r.flush, "no cache-flush bit in legacy replies");
    }
    assert!(run_until(&mut e, t, t + ms(2000)).is_empty(), "nothing multicast for a legacy query");
}

#[test]
fn legacy_dns_sd_browse_and_reverse() {
    let (mut e, t) = running();
    let src = sa("10.42.0.105:40001");
    let ask = |e: &mut Engine, name: Name, qtype: u16| {
        e.on_packet(t, LAN, src, &query(9, 0, &[(name, qtype, false)], &[], &[]));
        e.tick(t);
        let out = e.take_output();
        assert_eq!(out.len(), 1);
        parse(&out[0])
    };
    let m = ask(&mut e, n("_ssh._tcp.local"), rtype::PTR);
    assert_eq!(show(&m.answers), vec!["_ssh._tcp.local PTR OSSC SSH._ssh._tcp.local"]);
    assert_eq!(
        show(&m.additional),
        vec![
            "OSSC SSH._ssh._tcp.local SRV 0 0 22 OSSC.local",
            "OSSC SSH._ssh._tcp.local TXT \"\"",
            "OSSC.local A 10.42.0.1",
            "OSSC.local NSEC OSSC.local A",
        ]
    );
    let m = ask(&mut e, n("_services._dns-sd._udp.local"), rtype::PTR);
    assert_eq!(
        show(&m.answers),
        vec!["_services._dns-sd._udp.local PTR _ssh._tcp.local", "_services._dns-sd._udp.local PTR _http._tcp.local"]
    );
    let m = ask(&mut e, inst("OSSC Web", "_http._tcp.local"), rtype::SRV);
    assert_eq!(show(&m.answers), vec!["OSSC Web._http._tcp.local SRV 0 0 80 OSSC.local"]);
    assert_eq!(show(&m.additional)[0], "OSSC.local A 10.42.0.1");
    let m = ask(&mut e, n("1.0.42.10.in-addr.arpa"), rtype::PTR);
    assert_eq!(show(&m.answers), vec!["1.0.42.10.in-addr.arpa PTR OSSC.local"]);
    let m = ask(&mut e, n("OSSC.local"), rtype::ANY);
    assert_eq!(show(&m.answers), vec!["OSSC.local A 10.42.0.1"]);
    // names that are not ours: silence (mDNS never says NXDOMAIN)
    e.on_packet(t, LAN, src, &query(9, 0, &[(n("other.local"), rtype::A, false)], &[], &[]));
    e.on_packet(t, LAN, src, &query(9, 0, &[(n("2.0.42.10.in-addr.arpa"), rtype::PTR, false)], &[], &[]));
    e.tick(t);
    assert!(e.take_output().is_empty());
}

#[test]
fn missing_type_gets_nsec() {
    let (mut e, t) = running();
    e.on_packet(t, LAN, sa("10.42.0.105:5353"), &query(0, 0, &[(n("OSSC.local"), rtype::AAAA, false)], &[], &[]));
    e.tick(t);
    let out = e.take_output();
    assert_eq!(out.len(), 1, "unique: answered at once");
    assert_eq!(out[0].dest, Dest::Multicast);
    let m = parse(&out[0]);
    assert_eq!(show(&m.answers), vec!["OSSC.local NSEC OSSC.local A"]);
    assert!(m.answers[0].flush);
}

#[test]
fn known_answer_suppression() {
    let (mut e, t) = running();
    let src = sa("10.42.0.105:5353");
    let q = |known: &[Record]| query(0, 0, &[(n("_ssh._tcp.local"), rtype::PTR, false)], known, &[]);
    e.on_packet(t, LAN, src, &q(&[ssh_ptr(4500)]));
    assert!(run_until(&mut e, t, t + ms(2000)).is_empty(), "the asker already has it");
    e.on_packet(t, LAN, src, &q(&[ssh_ptr(2249)]));
    assert!(run_until(&mut e, t, t + ms(2000)).iter().any(|(_, o)| show(&parse(o).answers) == show(&[ssh_ptr(0)])), "TTL under half: answered");
    // a known answer with different rdata does not suppress ours
    let mut other = ssh_ptr(4500);
    other.rdata = RData::Ptr(inst("Other SSH", "_ssh._tcp.local"));
    let t2 = t + ms(5000);
    e.on_packet(t2, LAN, src, &q(&[other]));
    assert_eq!(run_until(&mut e, t2, t2 + ms(2000)).len(), 1);
}

#[test]
fn shared_answers_wait_and_aggregate() {
    let (mut e, t) = running();
    e.on_packet(t, LAN, sa("10.42.0.105:5353"), &query(0, 0, &[(n("_ssh._tcp.local"), rtype::PTR, false)], &[], &[]));
    e.on_packet(t, LAN, sa("10.42.0.106:5353"), &query(0, 0, &[(n("_ssh._tcp.local"), rtype::PTR, false)], &[], &[]));
    assert!(e.take_output().is_empty());
    let due = e.next_deadline().unwrap() - t;
    assert!((ms(20)..ms(120)).contains(&due), "{due:?}");
    let outs = run_until(&mut e, t, t + ms(2000));
    assert_eq!(outs.len(), 1, "two askers, one multicast answer");
    let m = parse(&outs[0].1);
    assert_eq!(m.id, 0);
    assert_eq!(show(&m.answers), vec!["_ssh._tcp.local PTR OSSC SSH._ssh._tcp.local"]);
    assert!(show(&m.additional).contains(&"OSSC.local A 10.42.0.1".to_string()));
}

#[test]
fn multicast_rate_limit_and_probe_defence() {
    let t0 = Instant::now();
    let mut e = engine(1);
    e.set_links(t0, vec![info(&["10.42.0.1"])]);
    let outs = run_until(&mut e, t0, t0 + ms(2500));
    let second_announce = outs[4].0;
    let t = second_announce + ms(100);
    e.on_packet(t, LAN, sa("10.42.0.105:5353"), &query(0, 0, &[(n("OSSC.local"), rtype::A, false)], &[], &[]));
    assert_eq!(e.next_deadline(), Some(second_announce + ms(1000)), "once per second per record");
    // a probe for our name is answered after 250 ms, not 1 s
    let probe = query(0, 0, &[(n("OSSC.local"), rtype::ANY, false)], &[], &[a_rec("OSSC.local", "10.42.0.105", 120)]);
    e.on_packet(t, LAN, sa("10.42.0.105:5353"), &probe);
    assert_eq!(e.next_deadline(), Some(second_announce + ms(250)));
}

#[test]
fn qu_questions_get_unicast_when_recently_multicast() {
    let (mut e, t) = running();
    let src = sa("10.42.0.105:5353");
    let qu = query(77, 0, &[(n("OSSC.local"), rtype::A, true)], &[], &[]);
    e.on_packet(t, LAN, src, &qu);
    let out = e.take_output();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].dest, Dest::Unicast(src));
    let m = parse(&out[0]);
    assert_eq!(m.id, 77);
    assert!(m.questions.is_empty());
    assert_eq!(show(&m.answers), vec!["OSSC.local A 10.42.0.1"]);
    assert!(m.answers[0].flush && m.answers[0].ttl == 120);
    // 40 s later the A record (TTL 120) was not multicast within a quarter of its TTL: multicast
    let later = t + ms(40_000);
    e.on_packet(later, LAN, src, &qu);
    e.tick(later);
    let out = e.take_output();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].dest, Dest::Multicast);
}

#[test]
fn off_link_and_odd_packets_are_ignored() {
    let (mut e, t) = running();
    let q = query(1, 0, &[(n("OSSC.local"), rtype::A, false)], &[], &[]);
    for src in ["192.0.2.7:40000", "10.43.0.5:5353", "[2001:db8::1]:5353"] {
        e.on_packet(t, LAN, sa(src), &q);
    }
    let mut notquery = q.clone();
    notquery[2] |= 0x08; // opcode 1
    e.on_packet(t, LAN, sa("10.42.0.105:5353"), &notquery);
    let mut rcode = q.clone();
    rcode[3] |= 2;
    e.on_packet(t, LAN, sa("10.42.0.105:5353"), &rcode);
    e.on_packet(t, LinkId { ifindex: 9, v6: false }, sa("10.42.0.105:40000"), &q);
    assert!(run_until(&mut e, t, t + ms(2000)).is_empty());
    // an IPv4-mapped on-link source is fine
    e.on_packet(t, LAN, sa("[::ffff:10.42.0.105]:40000"), &q);
    assert_eq!(e.take_output().len(), 1);
}

#[test]
fn conflict_while_probing_renames_the_host() {
    let t0 = Instant::now();
    let mut e = engine(3);
    e.set_links(t0, vec![info(&["10.42.0.105"])]);
    let first = e.next_deadline().unwrap();
    e.tick(first);
    e.take_output();
    // the host that owns OSSC.local defends it
    let defence = response(&[a_rec("OSSC.local", "10.42.0.1", 120)]);
    e.on_packet(first + ms(5), LAN, sa("10.42.0.1:40000"), &defence);
    assert_eq!(e.host_fqdn(), "OSSC.local", "responses from a port other than 5353 are ignored");
    e.on_packet(first + ms(5), LAN, sa("10.42.0.1:5353"), &defence);
    assert_eq!(e.host_fqdn(), "OSSC-2.local");
    assert_eq!(e.identity().services[0].instance, "OSSC-2 SSH");
    assert!(matches!(e.phase(LAN), Some(Phase::Probing { sent: 0, .. })));
    let outs = run_until(&mut e, first + ms(5), first + ms(5000));
    let m = parse(&outs[0].1);
    assert_eq!(m.questions[0].name, n("OSSC-2.local"));
    assert_eq!(m.questions[1].name, inst("OSSC-2 SSH", "_ssh._tcp.local"));
    assert_eq!(e.phase(LAN), Some(Phase::Running));
    // a second conflict on the new name moves on to -3
    e.on_packet(first + ms(6000), LAN, sa("10.42.0.1:5353"), &response(&[a_rec("OSSC-2.local", "10.42.0.1", 120)]));
    assert!(matches!(e.phase(LAN), Some(Phase::Probing { .. })), "running: probe again first");
    let t = e.next_deadline().unwrap();
    e.tick(t);
    e.on_packet(t + ms(1), LAN, sa("10.42.0.1:5353"), &response(&[a_rec("OSSC-2.local", "10.42.0.1", 120)]));
    assert_eq!(e.host_fqdn(), "OSSC-3.local");
}

#[test]
fn instance_conflict_renames_only_the_instance() {
    let t0 = Instant::now();
    let mut e = engine(3);
    e.set_links(t0, vec![info(&["10.42.0.105"])]);
    let first = e.next_deadline().unwrap();
    e.tick(first);
    let srv = Record {
        name: inst("OSSC SSH", "_ssh._tcp.local"),
        rtype: rtype::SRV,
        class: CLASS_IN,
        flush: true,
        ttl: 120,
        rdata: RData::Srv { priority: 0, weight: 0, port: 22, target: n("other.local") },
    };
    e.on_packet(first + ms(5), LAN, sa("10.42.0.1:5353"), &response(&[srv]));
    let id = e.identity();
    assert_eq!(id.host, "OSSC");
    assert_eq!(id.services[0].instance, "OSSC SSH (2)");
    assert_eq!(id.services[1].instance, "OSSC Web");
}

#[test]
fn identical_or_own_records_are_not_conflicts() {
    let t0 = Instant::now();
    let mut e = engine(3);
    e.set_links(t0, vec![info(&["10.42.0.105"])]);
    let first = e.next_deadline().unwrap();
    e.tick(first);
    // another responder with exactly our data (RFC 6762 §9: not a conflict)
    e.on_packet(first, LAN, sa("10.42.0.2:5353"), &response(&[a_rec("OSSC.local", "10.42.0.105", 120)]));
    // our own looped-back packets, or a second responder on this host
    e.on_packet(first, LAN, sa("10.42.0.105:5353"), &response(&[a_rec("OSSC.local", "10.42.0.9", 120)]));
    // goodbyes from someone else
    e.on_packet(first, LAN, sa("10.42.0.2:5353"), &response(&[a_rec("OSSC.local", "10.42.0.9", 0)]));
    // shared records: never conflicts
    let mut other_ptr = ssh_ptr(4500);
    other_ptr.rdata = RData::Ptr(inst("Other SSH", "_ssh._tcp.local"));
    e.on_packet(first, LAN, sa("10.42.0.2:5353"), &response(&[other_ptr]));
    assert_eq!(e.host_fqdn(), "OSSC.local");
    assert_eq!(e.identity().services[0].instance, "OSSC SSH");
    run_until(&mut e, first, first + ms(5000));
    assert_eq!(e.phase(LAN), Some(Phase::Running));
}

#[test]
fn simultaneous_probe_tiebreak() {
    let probe_from_105 = query(0, 0, &[(n("OSSC.local"), rtype::ANY, true)], &[], &[a_rec("OSSC.local", "10.42.0.105", 120)]);
    // lexicographically earlier data loses; later wins; identical data is no conflict at all
    for (ours, loses) in [("10.42.0.1", true), ("10.42.0.200", false), ("10.42.0.105", false)] {
        let t0 = Instant::now();
        let mut e = engine(3);
        e.set_links(t0, vec![info(&[ours])]);
        let first = e.next_deadline().unwrap();
        e.tick(first);
        e.take_output();
        // from .106 (not one of our addresses), proposing .105
        e.on_packet(first + ms(10), LAN, sa("10.42.0.106:5353"), &probe_from_105);
        if loses {
            assert_eq!(e.phase(LAN), Some(Phase::Deferred { until: first + ms(1010) }), "{ours}");
            assert_eq!(e.host_fqdn(), "OSSC.local", "a lost tiebreak is no rename");
            let outs = run_until(&mut e, first + ms(10), first + ms(1010));
            assert_eq!(outs.len(), 1, "probing restarts after 1 s");
            assert_eq!(outs[0].0, first + ms(1010));
        } else {
            assert!(matches!(e.phase(LAN), Some(Phase::Probing { sent: 1, .. })), "{ours}");
        }
    }
}

#[test]
fn truncated_query_waits_for_known_answers() {
    let (mut e, t) = running();
    let src = sa("10.42.0.105:5353");
    e.on_packet(t, LAN, src, &query(0, FLAG_TC, &[(n("_ssh._tcp.local"), rtype::PTR, false)], &[], &[]));
    let due = e.next_deadline().unwrap() - t;
    assert!((ms(400)..ms(500)).contains(&due), "{due:?}");
    // the follow-up packet: no questions, the rest of the known answers
    let mut w = Writer::new(0, 0, 9000);
    w.record(Section::Answer, &ssh_ptr(4500));
    e.on_packet(t + ms(50), LAN, src, &w.finish());
    assert!(run_until(&mut e, t, t + ms(1000)).is_empty());
}

#[test]
fn goodbye_on_shutdown() {
    let (mut e, _) = running();
    assert_eq!(e.shutdown(), 1);
    let out = e.take_output();
    assert!(!out.is_empty());
    let mut n = 0;
    for o in &out {
        assert_eq!(o.dest, Dest::Multicast);
        for r in &parse(o).answers {
            assert_eq!(r.ttl, 0);
            n += 1;
        }
    }
    assert_eq!(n, 10);
    assert_eq!(e.shutdown(), 0, "only once");
    let mut fresh = engine(1);
    fresh.set_links(Instant::now(), vec![info(&["10.42.0.1"])]);
    assert_eq!(fresh.shutdown(), 0, "nothing announced yet: nothing to retract");
}

#[test]
fn address_changes() {
    let (mut e, t) = running();
    e.set_links(t, vec![info(&["10.42.0.1", "10.42.0.2"])]);
    assert!(e.take_output().is_empty());
    assert!(matches!(e.phase(LAN), Some(Phase::Probing { .. })), "a new address: probe again");
    let outs = run_until(&mut e, t, t + ms(10_000));
    let ann = parse(&outs[3].1);
    assert!(show(&ann.answers).contains(&"OSSC.local A 10.42.0.2".to_string()));
    let t = t + ms(10_000);
    e.set_links(t, vec![info(&["10.42.0.2"])]);
    let out = e.take_output();
    assert_eq!(out.len(), 1);
    let bye = parse(&out[0]);
    assert_eq!(show(&bye.answers), vec!["OSSC.local A 10.42.0.1", "1.0.42.10.in-addr.arpa PTR OSSC.local"]);
    assert!(bye.answers.iter().all(|r| r.ttl == 0));
    assert_eq!(e.phase(LAN), Some(Phase::Running), "only a removal: no new probing");
    e.on_packet(t, LAN, sa("10.42.0.105:40000"), &query(1, 0, &[(n("OSSC.local"), rtype::A, false)], &[], &[]));
    e.tick(t);
    assert_eq!(show(&parse(&e.take_output()[0]).answers), vec!["OSSC.local A 10.42.0.2"]);
    // the interface goes away: goodbye for everything
    e.set_links(t, vec![]);
    let out = e.take_output();
    assert_eq!(out.len(), 1);
    assert_eq!(parse(&out[0]).answers.len(), 10);
    assert_eq!(e.phase(LAN), None);
}

#[test]
fn ipv6_link_answers_with_both_families() {
    let t0 = Instant::now();
    let v6 = LinkId { ifindex: 3, v6: true };
    let addrs = IfAddrs { v4: vec![("10.42.0.1".parse().unwrap(), 24)], v6: vec![("fe80::1".parse().unwrap(), 64)] };
    let mut e = engine(5);
    e.set_links(t0, vec![LinkInfo { id: v6, name: "wlan0/ipv6".into(), addrs }]);
    run_until(&mut e, t0, t0 + ms(10_000));
    let t = t0 + ms(10_000);
    let src = SocketAddr::new("fe80::2".parse().unwrap(), 40000);
    e.on_packet(t, v6, src, &query(5, 0, &[(n("OSSC.local"), rtype::AAAA, false)], &[], &[]));
    e.tick(t);
    let out = e.take_output();
    assert_eq!(out[0].dest, Dest::Unicast(src));
    let m = parse(&out[0]);
    assert_eq!(show(&m.answers), vec!["OSSC.local AAAA fe80::1"]);
    assert_eq!(show(&m.additional), vec!["OSSC.local A 10.42.0.1"], "no NSEC when both families exist");
    // off-link IPv6 sources are ignored
    e.on_packet(t, v6, sa("[2001:db8::5]:40000"), &query(5, 0, &[(n("OSSC.local"), rtype::AAAA, false)], &[], &[]));
    assert!(e.take_output().is_empty());
}

/// Two responders with the same configured name on one simulated link: the one already
/// running keeps "OSSC", the newcomer probes, is answered, and renames itself to "OSSC-2".
#[test]
fn two_responders_on_one_link() {
    let ip_a: IpAddr = "10.42.0.1".parse().unwrap();
    let ip_b: IpAddr = "10.42.0.105".parse().unwrap();
    let t0 = Instant::now();
    let mut a = engine(11);
    a.set_links(t0, vec![info(&["10.42.0.1"])]);
    run_until(&mut a, t0, t0 + ms(10_000));
    let mut b = engine(12);
    let start = t0 + ms(10_000);
    b.set_links(start, vec![info(&["10.42.0.105"])]);
    fn deliver(outs: Vec<Out>, from: IpAddr, to: &mut Engine, to_ip: IpAddr, t: Instant) {
        for o in outs {
            match o.dest {
                Dest::Multicast => to.on_packet(t, LAN, SocketAddr::new(from, MDNS_PORT), &o.data),
                Dest::Unicast(d) if d.ip() == to_ip => to.on_packet(t, LAN, SocketAddr::new(from, MDNS_PORT), &o.data),
                Dest::Unicast(_) => {}
            }
        }
    }
    let end = start + ms(15_000);
    let mut t = start;
    for _ in 0..10_000 {
        a.tick(t);
        b.tick(t);
        let (oa, ob) = (a.take_output(), b.take_output());
        let quiet = oa.is_empty() && ob.is_empty();
        deliver(oa, ip_a, &mut b, ip_b, t);
        deliver(ob, ip_b, &mut a, ip_a, t);
        if !quiet {
            continue; // deliveries may have made something due right now
        }
        match [a.next_deadline(), b.next_deadline()].into_iter().flatten().min() {
            Some(x) if x <= end => t = x.max(t + ms(1)),
            _ => break,
        }
    }
    assert_eq!(a.host_fqdn(), "OSSC.local");
    assert_eq!(b.host_fqdn(), "OSSC-2.local");
    assert_eq!(b.identity().services[0].instance, "OSSC-2 SSH");
    assert_eq!(a.phase(LAN), Some(Phase::Running));
    assert_eq!(b.phase(LAN), Some(Phase::Running));
}

#[test]
fn instance_labels_fit() {
    assert_eq!(instance_label("{hostname} SSH", "OSSC", 1), "OSSC SSH");
    assert_eq!(instance_label("{hostname} SSH", "OSSC", 3), "OSSC SSH (3)");
    let long = instance_label(&"é".repeat(40), "x", 12);
    assert!(long.len() <= 63 && long.ends_with(" (12)"), "{long}");
}

/// Random bytes and mutated real packets (bit flips, truncation, extension, bogus counts,
/// planted compression pointers) into the parser and into engines in every phase: no panics,
/// and everything the engine sends stays well-formed and within its size limits.
#[test]
fn garbage_input() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let (mut run_e, t) = running();
    let mut probe_e = engine(2);
    probe_e.set_links(t, vec![info(&["10.42.0.1"])]);
    let mut seeds: Vec<Vec<u8>> = vec![
        query(1, 0, &[(n("OSSC.local"), rtype::A, false)], &[], &[]),
        query(0, 0, &[(n("_ssh._tcp.local"), rtype::PTR, true), (n("OSSC.local"), rtype::ANY, false)], &[ssh_ptr(4500)], &[]),
        query(0, 0, &[(n("OSSC.local"), rtype::ANY, true)], &[], &[a_rec("OSSC.local", "10.42.0.105", 120)]),
        query(0, FLAG_TC, &[(n("_services._dns-sd._udp.local"), rtype::PTR, false)], &[], &[]),
        response(&[a_rec("OSSC.local", "10.42.0.9", 120), ssh_ptr(4500)]),
    ];
    let mut ann = engine(9);
    ann.set_links(t, vec![info(&["10.42.0.1"])]);
    seeds.extend(run_until(&mut ann, t, t + ms(5000)).into_iter().map(|(_, o)| o.data));
    let srcs = ["10.42.0.105:5353", "10.42.0.105:40000", "10.42.0.1:5353", "192.0.2.1:5353", "[fe80::1]:5353"];
    for i in 0..30_000u32 {
        let mut p = if i % 7 == 0 {
            (0..rnd() % 600).map(|_| rnd() as u8).collect()
        } else {
            seeds[(rnd() as usize) % seeds.len()].clone()
        };
        match rnd() % 6 {
            0 => p.truncate((rnd() as usize) % (p.len() + 1)),
            1 => p.extend((0..rnd() % 64).map(|_| rnd() as u8)),
            2 if p.len() >= 12 => {
                let at = 4 + 2 * (rnd() as usize % 4);
                p[at] = (rnd() % 3) as u8;
                p[at + 1] = rnd() as u8;
            }
            3 if p.len() > 13 => {
                let at = 12 + (rnd() as usize) % (p.len() - 13);
                p[at] = 0xC0 | (rnd() as u8 & 0x3F);
                p[at + 1] = rnd() as u8;
            }
            _ => {}
        }
        for _ in 0..rnd() % 6 {
            if !p.is_empty() {
                let at = (rnd() as usize) % p.len();
                p[at] ^= 1 << (rnd() % 8);
            }
        }
        let _ = Message::parse(&p);
        let src = sa(srcs[(rnd() as usize) % srcs.len()]);
        let now = t + ms(u64::from(i / 100));
        for e in [&mut run_e, &mut probe_e] {
            e.on_packet(now, LAN, src, &p);
            e.tick(now);
            for o in e.take_output() {
                let limit = match o.dest {
                    Dest::Unicast(d) if d.port() != MDNS_PORT => LEGACY_LIMIT,
                    _ => PACKET_LIMIT,
                };
                assert!(o.data.len() <= limit);
                Message::parse(&o.data).expect("own output parses");
            }
        }
    }
    // still a working responder afterwards (possibly renamed by random "conflicts")
    let later = t + ms(400_000);
    run_until(&mut run_e, later, later + ms(30_000));
    let at = later + ms(30_000);
    let name = Name::dotted(&run_e.host_fqdn()).unwrap();
    run_e.on_packet(at, LAN, sa("10.42.0.105:40000"), &query(1, 0, &[(name, rtype::A, false)], &[], &[]));
    run_e.tick(at);
    let out = run_e.take_output();
    assert_eq!(show(&parse(&out[0]).answers), vec![format!("{} A 10.42.0.1", run_e.host_fqdn())]);
}
