//! Minimal DNS message parsing and building (RFC 1035, EDNS0 per RFC 6891).
//!
//! Every read is bounds-checked. Compression pointers must point strictly before the start of
//! the name segment being read, so a pointer chain always moves backwards and cannot loop;
//! names longer than 255 octets, labels over 63 and the reserved label types are rejected.

pub const HEADER: usize = 12;
pub const MAX_NAME: usize = 255;
/// EDNS UDP payload size routerd advertises and accepts (DNS flag day 2020 value).
pub const EDNS_SIZE: u16 = 1232;

pub mod rtype {
    pub const A: u16 = 1;
    pub const SOA: u16 = 6;
    pub const PTR: u16 = 12;
    pub const AAAA: u16 = 28;
    pub const OPT: u16 = 41;
    pub const ANY: u16 = 255;
}

pub mod rcode {
    pub const NOERROR: u8 = 0;
    pub const SERVFAIL: u8 = 2;
    pub const NXDOMAIN: u8 = 3;
    pub const NOTIMP: u8 = 4;
    pub const REFUSED: u8 = 5;
}

pub const CLASS_IN: u16 = 1;

const QR: u16 = 0x8000;
const AA: u16 = 0x0400;
const TC: u16 = 0x0200;
const RD: u16 = 0x0100;
const RA: u16 = 0x0080;
const CD: u16 = 0x0010;
const DO: u32 = 0x8000;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum WireError {
    Short,
    BadLabel,
    NameTooLong,
    BadPointer,
    PointerLoop,
    BadCount,
    NotQuery,
    BadRecord,
}

fn u16_at(m: &[u8], at: usize) -> Result<u16, WireError> {
    m.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or(WireError::Short)
}

fn u32_at(m: &[u8], at: usize) -> Result<u32, WireError> {
    m.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or(WireError::Short)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    pub id: u16,
    pub flags: u16,
    pub qd: u16,
    pub an: u16,
    pub ns: u16,
    pub ar: u16,
}

impl Header {
    pub fn parse(m: &[u8]) -> Result<Header, WireError> {
        if m.len() < HEADER {
            return Err(WireError::Short);
        }
        Ok(Header {
            id: u16_at(m, 0)?,
            flags: u16_at(m, 2)?,
            qd: u16_at(m, 4)?,
            an: u16_at(m, 6)?,
            ns: u16_at(m, 8)?,
            ar: u16_at(m, 10)?,
        })
    }
    pub fn qr(&self) -> bool {
        self.flags & QR != 0
    }
    pub fn opcode(&self) -> u8 {
        ((self.flags >> 11) & 0xF) as u8
    }
    pub fn tc(&self) -> bool {
        self.flags & TC != 0
    }
    pub fn rd(&self) -> bool {
        self.flags & RD != 0
    }
    pub fn cd(&self) -> bool {
        self.flags & CD != 0
    }
    pub fn rcode(&self) -> u8 {
        (self.flags & 0xF) as u8
    }
}

/// Reads a possibly compressed name at `pos`. If `out` is given, appends the uncompressed,
/// lowercased wire form (length-prefixed labels and the root 0). Returns the offset just past
/// the name in the original byte stream.
pub fn read_name(m: &[u8], pos: usize, mut out: Option<&mut Vec<u8>>) -> Result<usize, WireError> {
    let mut p = pos;
    let mut segment_start = pos;
    let mut end = None;
    let mut total = 0usize;
    let mut jumps = 0;
    loop {
        let len = *m.get(p).ok_or(WireError::Short)? as usize;
        match len & 0xC0 {
            0x00 => {
                total += 1 + len;
                if total > MAX_NAME {
                    return Err(WireError::NameTooLong);
                }
                if len == 0 {
                    if let Some(o) = out.as_deref_mut() {
                        o.push(0);
                    }
                    return Ok(end.unwrap_or(p + 1));
                }
                let label = m.get(p + 1..p + 1 + len).ok_or(WireError::Short)?;
                if let Some(o) = out.as_deref_mut() {
                    o.push(len as u8);
                    o.extend(label.iter().map(u8::to_ascii_lowercase));
                }
                p += 1 + len;
            }
            0xC0 => {
                let lo = *m.get(p + 1).ok_or(WireError::Short)? as usize;
                let target = ((len & 0x3F) << 8) | lo;
                if target >= segment_start {
                    return Err(WireError::BadPointer);
                }
                jumps += 1;
                if jumps > 64 {
                    return Err(WireError::PointerLoop);
                }
                end.get_or_insert(p + 2);
                p = target;
                segment_start = target;
            }
            _ => return Err(WireError::BadLabel),
        }
    }
}

/// Splits an uncompressed wire name into its labels.
pub fn labels(name: &[u8]) -> Vec<&[u8]> {
    let mut v = Vec::new();
    let mut i = 0;
    while let Some(&len) = name.get(i) {
        if len == 0 {
            break;
        }
        let Some(l) = name.get(i + 1..i + 1 + len as usize) else { break };
        v.push(l);
        i += 1 + len as usize;
    }
    v
}

/// Wire form of a dotted name ("router.lan" -> 6router3lan0). Labels must already be valid.
pub fn encode_name(dotted: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(dotted.len() + 2);
    for l in dotted.split('.').filter(|l| !l.is_empty()) {
        v.push(l.len() as u8);
        v.extend(l.bytes().map(|b| b.to_ascii_lowercase()));
    }
    v.push(0);
    v
}

pub fn name_to_string(name: &[u8]) -> String {
    let ls = labels(name);
    if ls.is_empty() {
        return ".".into();
    }
    ls.iter().map(|l| String::from_utf8_lossy(l)).collect::<Vec<_>>().join(".")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// lowercased, uncompressed wire form
    pub name: Vec<u8>,
    pub qtype: u16,
    pub qclass: u16,
    /// offset just past the question in the message it was read from
    pub end: usize,
}

pub fn read_question(m: &[u8], pos: usize) -> Result<Question, WireError> {
    let mut name = Vec::with_capacity(32);
    let p = read_name(m, pos, Some(&mut name))?;
    Ok(Question { name, qtype: u16_at(m, p)?, qclass: u16_at(m, p + 2)?, end: p + 4 })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edns {
    pub udp_size: u16,
    pub do_bit: bool,
}

/// A client query: exactly one question, optional EDNS OPT record.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub header: Header,
    pub q: Question,
    pub edns: Option<Edns>,
}

impl Query {
    /// Largest UDP response this client accepts.
    pub fn udp_limit(&self) -> usize {
        match self.edns {
            Some(e) => usize::from(e.udp_size.clamp(512, EDNS_SIZE)),
            None => 512,
        }
    }
}

pub fn parse_query(m: &[u8]) -> Result<Query, WireError> {
    let header = Header::parse(m)?;
    if header.qr() {
        return Err(WireError::NotQuery);
    }
    if header.qd != 1 {
        return Err(WireError::BadCount);
    }
    let q = read_question(m, HEADER)?;
    let mut p = q.end;
    let mut edns = None;
    let total = usize::from(header.an) + usize::from(header.ns) + usize::from(header.ar);
    for i in 0..total {
        let rr = read_rr(m, p)?;
        if rr.rtype == rtype::OPT && i >= usize::from(header.an) + usize::from(header.ns) {
            edns = Some(Edns { udp_size: rr.class, do_bit: rr.ttl & DO != 0 });
        }
        p = rr.end;
    }
    Ok(Query { header, q, edns })
}

struct Rr {
    rtype: u16,
    class: u16,
    ttl: u32,
    ttl_at: usize,
    rdata: usize,
    end: usize,
}

fn read_rr(m: &[u8], pos: usize) -> Result<Rr, WireError> {
    let p = read_name(m, pos, None)?;
    let rtype = u16_at(m, p)?;
    let class = u16_at(m, p + 2)?;
    let ttl = u32_at(m, p + 4)?;
    let rdlen = usize::from(u16_at(m, p + 8)?);
    let rdata = p + 10;
    let end = rdata + rdlen;
    if end > m.len() {
        return Err(WireError::Short);
    }
    Ok(Rr { rtype, class, ttl, ttl_at: p + 4, rdata, end })
}

/// What routerd needs to know about an upstream response.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub header: Header,
    pub q: Question,
    /// offsets of every TTL field except OPT's
    pub ttl_offsets: Vec<usize>,
    /// smallest TTL in the answer and authority sections
    pub min_ttl: Option<u32>,
    /// negative-caching TTL from an authority SOA: min(SOA TTL, SOA MINIMUM)
    pub soa_negative: Option<u32>,
}

pub fn scan_response(m: &[u8]) -> Result<Scan, WireError> {
    let header = Header::parse(m)?;
    if header.qd != 1 {
        return Err(WireError::BadCount);
    }
    let q = read_question(m, HEADER)?;
    let mut p = q.end;
    let (an, ns, ar) = (usize::from(header.an), usize::from(header.ns), usize::from(header.ar));
    let mut ttl_offsets = Vec::new();
    let mut min_ttl: Option<u32> = None;
    let mut soa_negative = None;
    for i in 0..an + ns + ar {
        let rr = read_rr(m, p)?;
        let in_additional = i >= an + ns;
        if rr.rtype == rtype::OPT {
            if !in_additional {
                return Err(WireError::BadRecord);
            }
        } else {
            ttl_offsets.push(rr.ttl_at);
            if !in_additional {
                min_ttl = Some(min_ttl.map_or(rr.ttl, |t| t.min(rr.ttl)));
            }
            if i >= an && !in_additional && rr.rtype == rtype::SOA {
                let mname_end = read_name(m, rr.rdata, None)?;
                let rname_end = read_name(m, mname_end, None)?;
                if rname_end + 20 > rr.end {
                    return Err(WireError::BadRecord);
                }
                let minimum = u32_at(m, rname_end + 16)?;
                soa_negative = Some(rr.ttl.min(minimum));
            }
        }
        p = rr.end;
    }
    Ok(Scan { header, q, ttl_offsets, min_ttl, soa_negative })
}

pub fn set_id(m: &mut [u8], id: u16) {
    if m.len() >= 2 {
        m[..2].copy_from_slice(&id.to_be_bytes());
    }
}

/// Sets every TTL at `offsets` to min(its value, `cap`).
pub fn cap_ttls(m: &mut [u8], offsets: &[usize], cap: u32) {
    for &o in offsets {
        if let Ok(t) = u32_at(m, o) {
            m[o..o + 4].copy_from_slice(&t.min(cap).to_be_bytes());
        }
    }
}

fn response_flags(query: &Header, rcode: u8, aa: bool) -> u16 {
    let mut f = QR | (query.flags & (0x7800 | RD | CD)) | RA | u16::from(rcode & 0xF);
    if aa {
        f |= AA;
    }
    f
}

fn push_header(out: &mut Vec<u8>, id: u16, flags: u16, qd: u16, an: u16, ns: u16, ar: u16) {
    for v in [id, flags, qd, an, ns, ar] {
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn push_opt(out: &mut Vec<u8>, do_bit: bool) {
    out.push(0);
    out.extend_from_slice(&rtype::OPT.to_be_bytes());
    out.extend_from_slice(&EDNS_SIZE.to_be_bytes());
    out.extend_from_slice(&(if do_bit { DO } else { 0 }).to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
}

/// A record for a locally built answer; the owner is always the question name.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalRr {
    pub rtype: u16,
    pub ttl: u32,
    pub rdata: Vec<u8>,
}

/// SOA for negative local answers (RFC 2308), owner = the local zone.
#[derive(Debug, Clone, PartialEq)]
pub struct Soa {
    pub zone: Vec<u8>,
    pub mname: Vec<u8>,
    pub rname: Vec<u8>,
    pub minimum: u32,
}

/// Builds a response to `query` (raw bytes `raw`): the client's question is echoed verbatim,
/// answers use a pointer to it, and an OPT record is added if the query had one.
pub fn build_response(raw: &[u8], query: &Query, rcode: u8, aa: bool, answers: &[LocalRr], soa: Option<&Soa>) -> Vec<u8> {
    let mut out = Vec::with_capacity(query.q.end + 64);
    let flags = response_flags(&query.header, rcode, aa);
    push_header(
        &mut out,
        query.header.id,
        flags,
        1,
        answers.len() as u16,
        u16::from(soa.is_some()),
        u16::from(query.edns.is_some()),
    );
    out.extend_from_slice(&raw[HEADER..query.q.end]);
    for a in answers {
        out.extend_from_slice(&[0xC0, HEADER as u8]);
        out.extend_from_slice(&a.rtype.to_be_bytes());
        out.extend_from_slice(&CLASS_IN.to_be_bytes());
        out.extend_from_slice(&a.ttl.to_be_bytes());
        out.extend_from_slice(&(a.rdata.len() as u16).to_be_bytes());
        out.extend_from_slice(&a.rdata);
    }
    if let Some(s) = soa {
        let mut rdata = Vec::with_capacity(s.mname.len() + s.rname.len() + 20);
        rdata.extend_from_slice(&s.mname);
        rdata.extend_from_slice(&s.rname);
        for v in [1u32, 3600, 600, 86400, s.minimum] {
            rdata.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&s.zone);
        out.extend_from_slice(&rtype::SOA.to_be_bytes());
        out.extend_from_slice(&CLASS_IN.to_be_bytes());
        out.extend_from_slice(&s.minimum.to_be_bytes());
        out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        out.extend_from_slice(&rdata);
    }
    if let Some(e) = query.edns {
        push_opt(&mut out, e.do_bit);
    }
    out
}

pub const CNAME: u16 = 5;

/// An address record: (type A/AAAA, TTL, address bytes).
pub type AddrRec = (u16, u32, Vec<u8>);

/// The rcode and the A/AAAA records (type, TTL, address bytes) of a response's answer section,
/// whatever their owner (a CNAME chain is followed by taking every address record).
pub fn address_records(m: &[u8]) -> Result<(u8, Vec<AddrRec>), WireError> {
    let h = Header::parse(m)?;
    if h.qd != 1 {
        return Err(WireError::BadCount);
    }
    let q = read_question(m, HEADER)?;
    let mut p = q.end;
    let mut out = Vec::new();
    for _ in 0..h.an {
        let rr = read_rr(m, p)?;
        let len = rr.end - rr.rdata;
        if (rr.rtype == rtype::A && len == 4) || (rr.rtype == rtype::AAAA && len == 16) {
            out.push((rr.rtype, rr.ttl, m[rr.rdata..rr.end].to_vec()));
        }
        p = rr.end;
    }
    Ok((h.rcode(), out))
}

/// A SafeSearch answer: the client's question, `question name CNAME target` and the target's
/// address records (owner: the target, by a pointer into the CNAME's data), plus OPT if asked.
pub fn build_cname_response(raw: &[u8], query: &Query, target: &[u8], cname_ttl: u32, recs: &[AddrRec]) -> Vec<u8> {
    let mut out = Vec::with_capacity(query.q.end + target.len() + 16 + recs.len() * 28);
    let flags = response_flags(&query.header, rcode::NOERROR, false);
    push_header(&mut out, query.header.id, flags, 1, 1 + recs.len() as u16, 0, u16::from(query.edns.is_some()));
    out.extend_from_slice(&raw[HEADER..query.q.end]);
    out.extend_from_slice(&[0xC0, HEADER as u8]);
    out.extend_from_slice(&CNAME.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    out.extend_from_slice(&cname_ttl.to_be_bytes());
    out.extend_from_slice(&(target.len() as u16).to_be_bytes());
    let at = out.len();
    out.extend_from_slice(target);
    for (ty, ttl, rdata) in recs {
        out.extend_from_slice(&(0xC000 | at as u16).to_be_bytes());
        out.extend_from_slice(&ty.to_be_bytes());
        out.extend_from_slice(&CLASS_IN.to_be_bytes());
        out.extend_from_slice(&ttl.to_be_bytes());
        out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        out.extend_from_slice(rdata);
    }
    if let Some(e) = query.edns {
        push_opt(&mut out, e.do_bit);
    }
    out
}

/// Header + question only, with TC set: tells a UDP client to retry over TCP.
pub fn build_truncated(raw: &[u8], query: &Query) -> Vec<u8> {
    let mut out = build_response(raw, query, rcode::NOERROR, false, &[], None);
    let f = u16_at(&out, 2).unwrap_or(0) | TC;
    out[2..4].copy_from_slice(&f.to_be_bytes());
    out
}

/// The query routerd sends upstream: fresh ID, the client's RD/CD bits and DO bit, one question
/// and our own OPT record. Client-supplied EDNS options (cookies, ECS) are not passed on.
pub fn build_upstream_query(id: u16, q: &Question, rd: bool, cd: bool, do_bit: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + q.name.len() + 4 + 11);
    let mut flags = 0u16;
    if rd {
        flags |= RD;
    }
    if cd {
        flags |= CD;
    }
    push_header(&mut out, id, flags, 1, 0, 0, 1);
    out.extend_from_slice(&q.name);
    out.extend_from_slice(&q.qtype.to_be_bytes());
    out.extend_from_slice(&q.qclass.to_be_bytes());
    push_opt(&mut out, do_bit);
    out
}

/// Whether `resp` answers the upstream query (`id`, `q`): QR set, standard opcode, same ID and
/// the same question (name compared case-insensitively).
pub fn response_matches(resp: &[u8], id: u16, q: &Question) -> bool {
    let Ok(h) = Header::parse(resp) else { return false };
    if !h.qr() || h.opcode() != 0 || h.id != id || h.qd != 1 {
        return false;
    }
    matches!(read_question(resp, HEADER), Ok(rq) if rq.name == q.name && rq.qtype == q.qtype && rq.qclass == q.qclass)
}

/// Prepares a stored/upstream response for the client: client's ID, client's question bytes
/// (same name, so same length, possibly different letter case) and TTLs capped to `ttl_cap`.
/// Returns None if the question does not line up.
pub fn for_client(resp: &[u8], scan: &Scan, raw_query: &[u8], query: &Query, ttl_cap: Option<u32>) -> Option<Vec<u8>> {
    if scan.q.name != query.q.name || scan.q.end != query.q.end {
        return None;
    }
    let mut out = resp.to_vec();
    set_id(&mut out, query.header.id);
    out[HEADER..query.q.end].copy_from_slice(&raw_query[HEADER..query.q.end]);
    if let Some(cap) = ttl_cap {
        cap_ttls(&mut out, &scan.ttl_offsets, cap);
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A client query for `name`/`qtype`, optionally with EDNS.
    pub fn query(id: u16, name: &str, qtype: u16, edns: Option<u16>) -> Vec<u8> {
        let mut m = Vec::new();
        push_header(&mut m, id, RD, 1, 0, 0, u16::from(edns.is_some()));
        m.extend_from_slice(&encode_name(name));
        m.extend_from_slice(&qtype.to_be_bytes());
        m.extend_from_slice(&CLASS_IN.to_be_bytes());
        if let Some(size) = edns {
            m.push(0);
            m.extend_from_slice(&rtype::OPT.to_be_bytes());
            m.extend_from_slice(&size.to_be_bytes());
            m.extend_from_slice(&0u32.to_be_bytes());
            m.extend_from_slice(&0u16.to_be_bytes());
        }
        m
    }

    /// An upstream-style response with compressed answers (CNAME-free): `n` A records with
    /// the given TTLs, optionally an authority SOA.
    pub fn response(id: u16, name: &str, ttls: &[u32], rcode: u8, soa: Option<(u32, u32)>) -> Vec<u8> {
        let mut m = Vec::new();
        push_header(&mut m, id, QR | RD | RA | u16::from(rcode), 1, ttls.len() as u16, u16::from(soa.is_some()), 0);
        m.extend_from_slice(&encode_name(name));
        m.extend_from_slice(&rtype::A.to_be_bytes());
        m.extend_from_slice(&CLASS_IN.to_be_bytes());
        for (i, t) in ttls.iter().enumerate() {
            m.extend_from_slice(&[0xC0, 12]);
            m.extend_from_slice(&rtype::A.to_be_bytes());
            m.extend_from_slice(&CLASS_IN.to_be_bytes());
            m.extend_from_slice(&t.to_be_bytes());
            m.extend_from_slice(&4u16.to_be_bytes());
            m.extend_from_slice(&[192, 0, 2, i as u8]);
        }
        if let Some((ttl, minimum)) = soa {
            m.extend_from_slice(&[0xC0, 12]);
            m.extend_from_slice(&rtype::SOA.to_be_bytes());
            m.extend_from_slice(&CLASS_IN.to_be_bytes());
            m.extend_from_slice(&ttl.to_be_bytes());
            let mut rd = vec![0xC0, 12, 0xC0, 12]; // mname, rname compressed
            for v in [1u32, 2, 3, 4, minimum] {
                rd.extend_from_slice(&v.to_be_bytes());
            }
            m.extend_from_slice(&(rd.len() as u16).to_be_bytes());
            m.extend_from_slice(&rd);
        }
        m
    }

    #[test]
    fn parses_query_with_edns() {
        let raw = query(0x1234, "WWW.Example.com", rtype::AAAA, Some(4096));
        let q = parse_query(&raw).unwrap();
        assert_eq!(q.header.id, 0x1234);
        assert!(q.header.rd());
        assert_eq!(name_to_string(&q.q.name), "www.example.com");
        assert_eq!(q.q.qtype, rtype::AAAA);
        assert_eq!(q.edns, Some(Edns { udp_size: 4096, do_bit: false }));
        assert_eq!(q.udp_limit(), EDNS_SIZE as usize);
        let plain = parse_query(&query(1, "a.b", rtype::A, None)).unwrap();
        assert_eq!(plain.udp_limit(), 512);
    }

    #[test]
    fn rejects_bad_queries() {
        assert_eq!(parse_query(&[0; 5]), Err(WireError::Short));
        let mut two = query(1, "a.b", rtype::A, None);
        two[5] = 2;
        assert_eq!(parse_query(&two), Err(WireError::BadCount));
        let mut resp = query(1, "a.b", rtype::A, None);
        resp[2] |= 0x80;
        assert_eq!(parse_query(&resp), Err(WireError::NotQuery));
    }

    #[test]
    fn compressed_names_and_scan() {
        let m = response(7, "example.com", &[300, 60, 120], rcode::NOERROR, None);
        let s = scan_response(&m).unwrap();
        assert_eq!(s.min_ttl, Some(60));
        assert_eq!(s.ttl_offsets.len(), 3);
        let mut name = Vec::new();
        let end = read_name(&m, s.q.end, Some(&mut name)).unwrap(); // first answer's owner
        assert_eq!(end, s.q.end + 2);
        assert_eq!(name, encode_name("example.com"));
    }

    #[test]
    fn soa_negative_ttl() {
        let m = response(7, "nope.example.com", &[], rcode::NXDOMAIN, Some((900, 300)));
        let s = scan_response(&m).unwrap();
        assert_eq!(s.soa_negative, Some(300));
        assert_eq!(s.min_ttl, Some(900));
        let m = response(7, "nope.example.com", &[], rcode::NXDOMAIN, Some((30, 300)));
        assert_eq!(scan_response(&m).unwrap().soa_negative, Some(30));
    }

    #[test]
    fn pointer_loops_and_forward_pointers_rejected() {
        // self-pointer at offset 12
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[0xC0, 12]);
        assert_eq!(read_name(&m, 12, None), Err(WireError::BadPointer));
        // label then pointer back to that label (would loop forever without the segment rule)
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[1, b'a', 0xC0, 12]);
        assert_eq!(read_name(&m, 12, None), Err(WireError::BadPointer));
        // forward pointer
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[0xC0, 20, 0, 0, 0, 0, 0, 0, 1, b'a', 0]);
        assert_eq!(read_name(&m, 12, None), Err(WireError::BadPointer));
        // two names pointing at each other
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[1, b'a', 0xC0, 16, 1, b'b', 0xC0, 12]);
        assert_eq!(read_name(&m, 16, None), Err(WireError::BadPointer));
        // a valid backward chain
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[1, b'a', 0, 1, b'b', 0xC0, 12]);
        let mut out = Vec::new();
        assert_eq!(read_name(&m, 15, Some(&mut out)), Ok(19));
        assert_eq!(name_to_string(&out), "b.a");
    }

    #[test]
    fn long_names_bad_labels_and_truncation() {
        let mut m = vec![0u8; 12];
        for _ in 0..5 {
            m.push(63);
            m.extend_from_slice(&[b'x'; 63]);
        }
        m.push(0);
        assert_eq!(read_name(&m, 12, None), Err(WireError::NameTooLong));
        let mut m = vec![0u8; 12];
        m.extend_from_slice(&[0x40, 0]);
        assert_eq!(read_name(&m, 12, None), Err(WireError::BadLabel));
        // every prefix of a valid response fails cleanly (no panic, no success)
        let full = response(7, "example.com", &[300, 60], rcode::NOERROR, Some((900, 300)));
        assert!(scan_response(&full).is_ok());
        for n in 0..full.len() {
            assert!(scan_response(&full[..n]).is_err(), "prefix {n} parsed");
        }
        // rdlength pointing past the end
        let mut bad = full.clone();
        let rdlen_at = 12 + encode_name("example.com").len() + 4 + 2 + 2 + 2 + 4;
        bad[rdlen_at..rdlen_at + 2].copy_from_slice(&1000u16.to_be_bytes());
        assert_eq!(scan_response(&bad), Err(WireError::Short));
    }

    #[test]
    fn oversized_and_random_input_never_panics() {
        let mut seed = 0x1234_5678u32;
        for len in [0usize, 1, 11, 12, 13, 40, 512, 4096, 65535] {
            let mut m = vec![0u8; len];
            for b in m.iter_mut() {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                *b = seed as u8;
            }
            let _ = parse_query(&m);
            let _ = scan_response(&m);
            // a huge count with no data must fail fast
            if len >= 12 {
                m[4..12].copy_from_slice(&[0, 1, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
                let _ = scan_response(&m);
            }
        }
    }

    #[test]
    fn upstream_query_id_rewrite_and_matching() {
        let raw = query(0xAAAA, "Example.COM", rtype::A, Some(512));
        let q = parse_query(&raw).unwrap();
        let up = build_upstream_query(0x5555, &q.q, true, false, false);
        let uq = parse_query(&up).unwrap();
        assert_eq!(uq.header.id, 0x5555);
        assert_eq!(uq.edns, Some(Edns { udp_size: EDNS_SIZE, do_bit: false }));
        let resp = response(0x5555, "example.com", &[60], rcode::NOERROR, None);
        assert!(response_matches(&resp, 0x5555, &q.q));
        assert!(!response_matches(&resp, 0x5556, &q.q), "wrong id");
        let other = response(0x5555, "evil.com", &[60], rcode::NOERROR, None);
        assert!(!response_matches(&other, 0x5555, &q.q), "wrong question");
        let mut not_resp = resp.clone();
        not_resp[2] &= 0x7f;
        assert!(!response_matches(&not_resp, 0x5555, &q.q), "QR not set");
        // back to the client: client's id and letter case
        let s = scan_response(&resp).unwrap();
        let out = for_client(&resp, &s, &raw, &q, Some(30)).unwrap();
        assert_eq!(&out[..2], &0xAAAAu16.to_be_bytes());
        assert_eq!(&out[12..q.q.end], &raw[12..q.q.end]);
        let s2 = scan_response(&out).unwrap();
        assert_eq!(s2.min_ttl, Some(30));
    }

    #[test]
    fn built_responses_parse() {
        let raw = query(9, "router.lan", rtype::A, Some(1232));
        let q = parse_query(&raw).unwrap();
        let a = LocalRr { rtype: rtype::A, ttl: 60, rdata: vec![10, 42, 0, 1] };
        let r = build_response(&raw, &q, rcode::NOERROR, true, &[a], None);
        let s = scan_response(&r).unwrap();
        assert_eq!(s.header.an, 1);
        assert_eq!(s.header.ar, 1);
        assert!(s.header.qr());
        assert_eq!(s.min_ttl, Some(60));
        let soa = Soa { zone: encode_name("lan"), mname: encode_name("router.lan"), rname: encode_name("hostmaster.lan"), minimum: 60 };
        let nx = build_response(&raw, &q, rcode::NXDOMAIN, true, &[], Some(&soa));
        let s = scan_response(&nx).unwrap();
        assert_eq!(s.header.rcode(), rcode::NXDOMAIN);
        assert_eq!(s.soa_negative, Some(60));
        let tc = build_truncated(&raw, &q);
        assert!(Header::parse(&tc).unwrap().tc());
    }
}
