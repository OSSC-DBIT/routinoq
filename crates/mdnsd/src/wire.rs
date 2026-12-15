//! DNS wire format as Multicast DNS uses it (RFC 1035, RFC 6762 §18): names, questions, records,
//! whole messages, and a size-limited writer with name compression.
//!
//! Every packet is untrusted. Every read is bounds-checked. A compression pointer must point
//! strictly before the start of the name segment that contains it, so a chain only moves
//! backwards and cannot loop; the number of jumps is capped too. Names over 255 octets, labels over
//! 63 and the reserved label types (0x40, 0x80) are rejected, as are messages with more than
//! `MAX_QUESTIONS` questions or `MAX_RECORDS` records. Nothing in here panics on any input.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::net::{Ipv4Addr, Ipv6Addr};

pub const HEADER: usize = 12;
pub const MAX_NAME: usize = 255;
pub const MAX_LABEL: usize = 63;
/// Compression pointers followed per name (a real message needs one or two).
const MAX_JUMPS: usize = 32;
/// Questions and records accepted per message: far above any real mDNS packet, and it bounds the
/// work one datagram can cause.
pub const MAX_QUESTIONS: usize = 64;
pub const MAX_RECORDS: usize = 256;

pub mod rtype {
    pub const A: u16 = 1;
    pub const PTR: u16 = 12;
    pub const HINFO: u16 = 13;
    pub const TXT: u16 = 16;
    pub const AAAA: u16 = 28;
    pub const SRV: u16 = 33;
    pub const OPT: u16 = 41;
    pub const NSEC: u16 = 47;
    pub const ANY: u16 = 255;
}

pub const CLASS_IN: u16 = 1;
pub const CLASS_ANY: u16 = 255;
/// Top bit of the class: "unicast response" (QU) in questions, "cache flush" in records.
pub const CLASS_TOP: u16 = 0x8000;

pub const FLAG_QR: u16 = 0x8000;
pub const FLAG_AA: u16 = 0x0400;
pub const FLAG_TC: u16 = 0x0200;
pub const FLAG_RD: u16 = 0x0100;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum WireError {
    Short,
    BadLabel,
    NameTooLong,
    BadPointer,
    PointerLoop,
    TooMany,
    BadRecord,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let s = match self {
            WireError::Short => "truncated",
            WireError::BadLabel => "bad label",
            WireError::NameTooLong => "name too long",
            WireError::BadPointer => "bad compression pointer",
            WireError::PointerLoop => "too many compression pointers",
            WireError::TooMany => "too many questions or records",
            WireError::BadRecord => "malformed record data",
        };
        f.write_str(s)
    }
}

fn u16_at(m: &[u8], at: usize) -> Result<u16, WireError> {
    m.get(at..at.checked_add(2).ok_or(WireError::Short)?)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or(WireError::Short)
}

fn u32_at(m: &[u8], at: usize) -> Result<u32, WireError> {
    m.get(at..at.checked_add(4).ok_or(WireError::Short)?)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(WireError::Short)
}

// ------------------------------------------------------------------------------------------ names

/// A domain name as a list of labels, case preserved. Labels are arbitrary bytes (DNS-SD instance
/// names contain spaces and UTF-8). Equality and hashing ignore ASCII case, as DNS does.
#[derive(Clone, Default)]
pub struct Name {
    labels: Vec<Vec<u8>>,
}

impl Name {
    /// A name from labels; fails if a label is empty or over 63 bytes or the name is over 255.
    pub fn new<I, L>(labels: I) -> Result<Name, WireError>
    where
        I: IntoIterator<Item = L>,
        L: AsRef<[u8]>,
    {
        let labels: Vec<Vec<u8>> = labels.into_iter().map(|l| l.as_ref().to_vec()).collect();
        if labels.iter().any(|l| l.is_empty() || l.len() > MAX_LABEL) {
            return Err(WireError::BadLabel);
        }
        let n = Name { labels };
        if n.wire_len() > MAX_NAME {
            return Err(WireError::NameTooLong);
        }
        Ok(n)
    }

    /// "a.b.c" (no escapes: for names built from config and code, whose labels have no dots).
    pub fn dotted(s: &str) -> Result<Name, WireError> {
        Name::new(s.trim_end_matches('.').split('.').filter(|l| !l.is_empty()))
    }

    pub fn labels(&self) -> &[Vec<u8>] {
        &self.labels
    }

    /// Length in uncompressed wire form, including the root label.
    pub fn wire_len(&self) -> usize {
        self.labels.iter().map(|l| l.len() + 1).sum::<usize>() + 1
    }

    /// A new name with `label` prepended.
    pub fn child(&self, label: &[u8]) -> Result<Name, WireError> {
        Name::new(std::iter::once(label).chain(self.labels.iter().map(Vec::as_slice)))
    }

    /// Uncompressed wire form, lowercased (for hashing).
    fn lower_wire(labels: &[Vec<u8>]) -> Vec<u8> {
        let mut v = Vec::with_capacity(64);
        for l in labels {
            v.push(l.len() as u8);
            v.extend(l.iter().map(u8::to_ascii_lowercase));
        }
        v.push(0);
        v
    }

    /// Uncompressed wire form, case preserved.
    pub fn wire(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.wire_len());
        for l in &self.labels {
            v.push(l.len() as u8);
            v.extend_from_slice(l);
        }
        v.push(0);
        v
    }
}

impl PartialEq for Name {
    fn eq(&self, o: &Name) -> bool {
        self.labels.len() == o.labels.len()
            && self.labels.iter().zip(&o.labels).all(|(a, b)| a.eq_ignore_ascii_case(b))
    }
}
impl Eq for Name {}

impl Hash for Name {
    fn hash<H: Hasher>(&self, h: &mut H) {
        Name::lower_wire(&self.labels).hash(h)
    }
}

impl fmt::Display for Name {
    /// Labels joined by dots; dots and backslashes inside a label are escaped, other bytes
    /// outside printable ASCII are shown as \DDD (UTF-8 instance names come out escaped).
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.labels.is_empty() {
            return f.write_str(".");
        }
        for (i, l) in self.labels.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            for &b in l {
                match b {
                    b'.' | b'\\' => write!(f, "\\{}", b as char)?,
                    0x20..=0x7E => write!(f, "{}", b as char)?,
                    _ => write!(f, "\\{b:03}")?,
                }
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Name({self})")
    }
}

/// Reads a possibly compressed name at `pos`. Returns the name and the offset just past it in
/// the original byte stream.
pub fn read_name(m: &[u8], pos: usize) -> Result<(Name, usize), WireError> {
    let mut labels = Vec::new();
    let mut p = pos;
    let mut segment_start = pos;
    let mut end = None;
    let mut total = 1usize; // the root label
    let mut jumps = 0;
    loop {
        let len = *m.get(p).ok_or(WireError::Short)? as usize;
        match len & 0xC0 {
            0x00 => {
                if len == 0 {
                    return Ok((Name { labels }, end.unwrap_or(p + 1)));
                }
                total += 1 + len;
                if total > MAX_NAME {
                    return Err(WireError::NameTooLong);
                }
                let label = m.get(p + 1..p + 1 + len).ok_or(WireError::Short)?;
                labels.push(label.to_vec());
                p += 1 + len;
            }
            0xC0 => {
                let lo = *m.get(p + 1).ok_or(WireError::Short)? as usize;
                let target = ((len & 0x3F) << 8) | lo;
                if target >= segment_start {
                    return Err(WireError::BadPointer);
                }
                jumps += 1;
                if jumps > MAX_JUMPS {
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

// ------------------------------------------------------------------------------------------ records

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RData {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Ptr(Name),
    Srv { priority: u16, weight: u16, port: u16, target: Name },
    /// TXT strings; an empty list is written as the single empty string RFC 6763 §6.1 requires.
    Txt(Vec<Vec<u8>>),
    /// mDNS-style NSEC (RFC 6762 §6.1): the next name is the owner name, types < 256 only.
    Nsec { next: Name, types: Vec<u16> },
    /// Any other type, kept as raw bytes.
    Other(Vec<u8>),
}

impl RData {
    /// Uncompressed rdata bytes (names in their original case), as compared in RFC 6762 §8.2.
    pub fn canonical(&self) -> Vec<u8> {
        let mut v = Vec::new();
        match self {
            RData::A(a) => v.extend_from_slice(&a.octets()),
            RData::Aaaa(a) => v.extend_from_slice(&a.octets()),
            RData::Ptr(n) => v.extend(n.wire()),
            RData::Srv { priority, weight, port, target } => {
                v.extend_from_slice(&priority.to_be_bytes());
                v.extend_from_slice(&weight.to_be_bytes());
                v.extend_from_slice(&port.to_be_bytes());
                v.extend(target.wire());
            }
            RData::Txt(strings) => put_txt(&mut v, strings),
            RData::Nsec { next, types } => {
                v.extend(next.wire());
                put_type_bitmap(&mut v, types);
            }
            RData::Other(b) => v.extend_from_slice(b),
        }
        v
    }
}

fn put_txt(v: &mut Vec<u8>, strings: &[Vec<u8>]) {
    if strings.is_empty() {
        v.push(0);
    }
    for s in strings {
        let s = &s[..s.len().min(255)];
        v.push(s.len() as u8);
        v.extend_from_slice(s);
    }
}

/// RFC 4034 §4.1.2 type bitmap: one block per 256-type window, bits most significant first.
fn put_type_bitmap(v: &mut Vec<u8>, types: &[u16]) {
    let mut t: Vec<u16> = types.to_vec();
    t.sort_unstable();
    t.dedup();
    let mut i = 0;
    while i < t.len() {
        let window = (t[i] >> 8) as u8;
        let mut bitmap = [0u8; 32];
        let mut used = 0;
        while i < t.len() && (t[i] >> 8) as u8 == window {
            let low = (t[i] & 0xFF) as usize;
            bitmap[low / 8] |= 0x80 >> (low % 8);
            used = used.max(low / 8 + 1);
            i += 1;
        }
        v.push(window);
        v.push(used as u8);
        v.extend_from_slice(&bitmap[..used]);
    }
}

fn read_type_bitmap(b: &[u8]) -> Result<Vec<u16>, WireError> {
    let mut types = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let window = u16::from(*b.get(i).ok_or(WireError::BadRecord)?);
        let len = usize::from(*b.get(i + 1).ok_or(WireError::BadRecord)?);
        if len == 0 || len > 32 {
            return Err(WireError::BadRecord);
        }
        let bits = b.get(i + 2..i + 2 + len).ok_or(WireError::BadRecord)?;
        for (byte, &x) in bits.iter().enumerate() {
            for bit in 0..8 {
                if x & (0x80 >> bit) != 0 {
                    types.push((window << 8) | (byte * 8 + bit) as u16);
                }
            }
        }
        i += 2 + len;
    }
    Ok(types)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub name: Name,
    pub rtype: u16,
    /// class without the cache-flush bit
    pub class: u16,
    /// the cache-flush bit (RFC 6762 §10.2): set on records of a unique RRset
    pub flush: bool,
    pub ttl: u32,
    pub rdata: RData,
}

impl Record {
    /// Same resource record: name, type, class and rdata (TTL and cache-flush bit ignored).
    pub fn same_rr(&self, o: &Record) -> bool {
        self.rtype == o.rtype && self.class == o.class && self.name == o.name && self.rdata == o.rdata
    }
}

/// Parses rdata of `rtype` at m[start..start+len]; names may point anywhere earlier in `m`.
fn read_rdata(m: &[u8], rtype: u16, start: usize, len: usize) -> Result<RData, WireError> {
    let end = start + len;
    let raw = m.get(start..end).ok_or(WireError::Short)?;
    let name_in_rdata = |at: usize| -> Result<(Name, usize), WireError> {
        let (n, next) = read_name(m, at)?;
        if next > end {
            return Err(WireError::BadRecord);
        }
        Ok((n, next))
    };
    Ok(match rtype {
        rtype::A => RData::A(Ipv4Addr::from(<[u8; 4]>::try_from(raw).map_err(|_| WireError::BadRecord)?)),
        rtype::AAAA => RData::Aaaa(Ipv6Addr::from(<[u8; 16]>::try_from(raw).map_err(|_| WireError::BadRecord)?)),
        rtype::PTR => {
            let (n, next) = name_in_rdata(start)?;
            if next != end {
                return Err(WireError::BadRecord);
            }
            RData::Ptr(n)
        }
        rtype::SRV => {
            if len < 7 {
                return Err(WireError::BadRecord);
            }
            let (target, next) = name_in_rdata(start + 6)?;
            if next != end {
                return Err(WireError::BadRecord);
            }
            RData::Srv {
                priority: u16_at(m, start)?,
                weight: u16_at(m, start + 2)?,
                port: u16_at(m, start + 4)?,
                target,
            }
        }
        rtype::TXT => {
            let mut strings = Vec::new();
            let mut i = 0;
            while i < raw.len() {
                let l = usize::from(raw[i]);
                strings.push(raw.get(i + 1..i + 1 + l).ok_or(WireError::BadRecord)?.to_vec());
                i += 1 + l;
            }
            // the single empty string is the same TXT record as no strings at all
            if strings.len() == 1 && strings[0].is_empty() {
                strings.clear();
            }
            RData::Txt(strings)
        }
        rtype::NSEC => {
            let (next, after) = name_in_rdata(start)?;
            let types = read_type_bitmap(m.get(after..end).ok_or(WireError::BadRecord)?)?;
            RData::Nsec { next, types }
        }
        _ => RData::Other(raw.to_vec()),
    })
}

fn read_record(m: &[u8], pos: usize) -> Result<(Record, usize), WireError> {
    let (name, p) = read_name(m, pos)?;
    let rtype = u16_at(m, p)?;
    let class = u16_at(m, p + 2)?;
    let ttl = u32_at(m, p + 4)?;
    let len = usize::from(u16_at(m, p + 8)?);
    let start = p + 10;
    if start + len > m.len() {
        return Err(WireError::Short);
    }
    let rdata = read_rdata(m, rtype, start, len)?;
    let (class, flush) = if rtype == rtype::OPT { (class, false) } else { (class & !CLASS_TOP, class & CLASS_TOP != 0) };
    Ok((Record { name, rtype, class, flush, ttl, rdata }, start + len))
}

// ------------------------------------------------------------------------------------------ messages

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub name: Name,
    pub qtype: u16,
    /// raw class, including the QU bit
    pub qclass: u16,
}

impl Question {
    /// The QU ("unicast response requested") bit.
    pub fn unicast(&self) -> bool {
        self.qclass & CLASS_TOP != 0
    }
    pub fn class(&self) -> u16 {
        self.qclass & !CLASS_TOP
    }
}

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub id: u16,
    pub flags: u16,
    pub questions: Vec<Question>,
    pub answers: Vec<Record>,
    pub authority: Vec<Record>,
    pub additional: Vec<Record>,
}

impl Message {
    pub fn parse(m: &[u8]) -> Result<Message, WireError> {
        if m.len() < HEADER {
            return Err(WireError::Short);
        }
        let id = u16_at(m, 0)?;
        let flags = u16_at(m, 2)?;
        let qd = usize::from(u16_at(m, 4)?);
        let an = usize::from(u16_at(m, 6)?);
        let ns = usize::from(u16_at(m, 8)?);
        let ar = usize::from(u16_at(m, 10)?);
        if qd > MAX_QUESTIONS || an + ns + ar > MAX_RECORDS {
            return Err(WireError::TooMany);
        }
        let mut msg = Message { id, flags, ..Message::default() };
        let mut p = HEADER;
        for _ in 0..qd {
            let (name, next) = read_name(m, p)?;
            msg.questions.push(Question { name, qtype: u16_at(m, next)?, qclass: u16_at(m, next + 2)? });
            p = next + 4;
        }
        for (count, list) in [(an, &mut msg.answers), (ns, &mut msg.authority), (ar, &mut msg.additional)] {
            for _ in 0..count {
                let (r, next) = read_record(m, p)?;
                list.push(r);
                p = next;
            }
        }
        Ok(msg)
    }

    pub fn is_response(&self) -> bool {
        self.flags & FLAG_QR != 0
    }
    pub fn opcode(&self) -> u8 {
        ((self.flags >> 11) & 0xF) as u8
    }
    pub fn rcode(&self) -> u8 {
        (self.flags & 0xF) as u8
    }
    pub fn truncated(&self) -> bool {
        self.flags & FLAG_TC != 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Section {
    Answer = 1,
    Authority = 2,
    Additional = 3,
}

/// Builds one message no larger than `limit` bytes, with name compression. Sections must be
/// filled in order; `question`/`record` return false (and leave the message unchanged) when the
/// item does not fit or would be out of order.
pub struct Writer {
    buf: Vec<u8>,
    limit: usize,
    /// uncompressed suffixes already written (case preserved), and their offsets
    names: Vec<(Vec<u8>, u16)>,
    counts: [u16; 4],
    section: usize,
}

impl Writer {
    pub fn new(id: u16, flags: u16, limit: usize) -> Writer {
        let mut buf = Vec::with_capacity(limit.min(1500));
        buf.extend_from_slice(&id.to_be_bytes());
        buf.extend_from_slice(&flags.to_be_bytes());
        buf.extend_from_slice(&[0; 8]);
        Writer { buf, limit: limit.max(HEADER), names: Vec::new(), counts: [0; 4], section: 0 }
    }

    pub fn set_flags(&mut self, flags: u16) {
        self.buf[2..4].copy_from_slice(&flags.to_be_bytes());
    }

    pub fn flags(&self) -> u16 {
        u16::from_be_bytes([self.buf[2], self.buf[3]])
    }

    fn put_name(&mut self, n: &Name, compress: bool) {
        let labels = n.labels();
        for i in 0..labels.len() {
            // exact bytes: a pointer to the asker's "ossc.LOCAL" would change our name's case
            let key = Name { labels: labels[i..].to_vec() }.wire();
            if compress {
                if let Some(&(_, off)) = self.names.iter().find(|(k, _)| *k == key) {
                    self.buf.extend_from_slice(&(0xC000 | off).to_be_bytes());
                    return;
                }
            }
            let here = self.buf.len();
            if here < 0x3FFF {
                self.names.push((key, here as u16));
            }
            self.buf.push(labels[i].len() as u8);
            self.buf.extend_from_slice(&labels[i]);
        }
        self.buf.push(0);
    }

    fn commit_or_rollback(&mut self, mark: (usize, usize), count_index: usize) -> bool {
        if self.buf.len() > self.limit || self.counts[count_index] == u16::MAX {
            self.buf.truncate(mark.0);
            self.names.truncate(mark.1);
            return false;
        }
        self.counts[count_index] += 1;
        true
    }

    pub fn question(&mut self, q: &Question) -> bool {
        if self.section > 0 {
            return false;
        }
        let mark = (self.buf.len(), self.names.len());
        self.put_name(&q.name, true);
        self.buf.extend_from_slice(&q.qtype.to_be_bytes());
        self.buf.extend_from_slice(&q.qclass.to_be_bytes());
        self.commit_or_rollback(mark, 0)
    }

    pub fn record(&mut self, section: Section, r: &Record) -> bool {
        let s = section as usize;
        if s < self.section {
            return false;
        }
        let mark = (self.buf.len(), self.names.len());
        self.put_name(&r.name, true);
        self.buf.extend_from_slice(&r.rtype.to_be_bytes());
        let class = if r.flush { r.class | CLASS_TOP } else { r.class };
        self.buf.extend_from_slice(&class.to_be_bytes());
        self.buf.extend_from_slice(&r.ttl.to_be_bytes());
        let len_at = self.buf.len();
        self.buf.extend_from_slice(&[0, 0]);
        match &r.rdata {
            RData::A(a) => self.buf.extend_from_slice(&a.octets()),
            RData::Aaaa(a) => self.buf.extend_from_slice(&a.octets()),
            // PTR targets are compressed (allowed in all DNS); SRV and NSEC names are written in
            // full so that legacy (non-mDNS) resolvers can always read them (RFC 2782).
            RData::Ptr(n) => self.put_name(n, true),
            RData::Srv { priority, weight, port, target } => {
                self.buf.extend_from_slice(&priority.to_be_bytes());
                self.buf.extend_from_slice(&weight.to_be_bytes());
                self.buf.extend_from_slice(&port.to_be_bytes());
                self.put_name(target, false);
            }
            RData::Txt(strings) => put_txt(&mut self.buf, strings),
            RData::Nsec { next, types } => {
                self.put_name(next, false);
                put_type_bitmap(&mut self.buf, types);
            }
            RData::Other(b) => self.buf.extend_from_slice(b),
        }
        let rdlen = self.buf.len() - len_at - 2;
        if rdlen > usize::from(u16::MAX) {
            self.buf.truncate(mark.0);
            self.names.truncate(mark.1);
            return false;
        }
        self.buf[len_at..len_at + 2].copy_from_slice(&(rdlen as u16).to_be_bytes());
        if !self.commit_or_rollback(mark, s) {
            return false;
        }
        self.section = s;
        true
    }

    /// Records written in the answer, authority and additional sections.
    pub fn records(&self) -> usize {
        usize::from(self.counts[1]) + usize::from(self.counts[2]) + usize::from(self.counts[3])
    }

    pub fn finish(mut self) -> Vec<u8> {
        for i in 0..4 {
            self.buf[4 + 2 * i..6 + 2 * i].copy_from_slice(&self.counts[i].to_be_bytes());
        }
        self.buf
    }
}

pub fn type_name(t: u16) -> String {
    match t {
        rtype::A => "A".into(),
        rtype::PTR => "PTR".into(),
        rtype::HINFO => "HINFO".into(),
        rtype::TXT => "TXT".into(),
        rtype::AAAA => "AAAA".into(),
        rtype::SRV => "SRV".into(),
        rtype::OPT => "OPT".into(),
        rtype::NSEC => "NSEC".into(),
        rtype::ANY => "ANY".into(),
        _ => format!("TYPE{t}"),
    }
}

impl fmt::Display for RData {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            RData::A(a) => write!(f, "{a}"),
            RData::Aaaa(a) => write!(f, "{a}"),
            RData::Ptr(n) => write!(f, "{n}"),
            RData::Srv { priority, weight, port, target } => write!(f, "{priority} {weight} {port} {target}"),
            RData::Txt(s) => {
                let parts: Vec<String> = s.iter().map(|x| format!("{:?}", String::from_utf8_lossy(x))).collect();
                write!(f, "{}", if parts.is_empty() { "\"\"".to_string() } else { parts.join(" ") })
            }
            RData::Nsec { next, types } => {
                let t: Vec<String> = types.iter().map(|&t| type_name(t)).collect();
                write!(f, "{next} {}", t.join(" "))
            }
            RData::Other(b) => write!(f, "({} bytes)", b.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Name {
        Name::dotted(s).unwrap()
    }

    fn rec(name: &str, rtype: u16, rdata: RData) -> Record {
        Record { name: n(name), rtype, class: CLASS_IN, flush: true, ttl: 120, rdata }
    }

    #[test]
    fn names_compare_without_case_and_print_escaped() {
        assert_eq!(n("OSSC.local"), n("ossc.LOCAL"));
        assert_ne!(n("OSSC.local"), n("OSSC2.local"));
        let inst = Name::new([&b"OSSC SSH"[..], b"_ssh", b"_tcp", b"local"]).unwrap();
        assert_eq!(inst.to_string(), "OSSC SSH._ssh._tcp.local");
        let odd = Name::new([&b"a.b\\c\x01"[..], b"local"]).unwrap();
        assert_eq!(odd.to_string(), "a\\.b\\\\c\\001.local");
        assert!(Name::new([vec![b'x'; 64]]).is_err());
        assert!(Name::new([&b""[..]]).is_err());
        let long: Vec<Vec<u8>> = (0..5).map(|_| vec![b'x'; 63]).collect();
        assert_eq!(Name::new(long), Err(WireError::NameTooLong));
    }

    #[test]
    fn record_round_trips_for_every_type() {
        let records = vec![
            rec("OSSC.local", rtype::A, RData::A(Ipv4Addr::new(10, 42, 0, 1))),
            rec("OSSC.local", rtype::AAAA, RData::Aaaa("fe80::1".parse().unwrap())),
            rec("_ssh._tcp.local", rtype::PTR, RData::Ptr(Name::new([&b"OSSC SSH"[..], b"_ssh", b"_tcp", b"local"]).unwrap())),
            rec("x._ssh._tcp.local", rtype::SRV, RData::Srv { priority: 1, weight: 2, port: 22, target: n("OSSC.local") }),
            rec("x._ssh._tcp.local", rtype::TXT, RData::Txt(vec![b"path=/".to_vec(), b"v".to_vec()])),
            rec("x._ssh._tcp.local", rtype::TXT, RData::Txt(vec![])),
            rec("OSSC.local", rtype::NSEC, RData::Nsec { next: n("OSSC.local"), types: vec![rtype::A, rtype::AAAA, 300] }),
            rec("OSSC.local", 99, RData::Other(vec![1, 2, 3])),
        ];
        let mut w = Writer::new(0x1234, FLAG_QR | FLAG_AA, 9000);
        assert!(w.question(&Question { name: n("OSSC.local"), qtype: rtype::ANY, qclass: CLASS_IN | CLASS_TOP }));
        for r in &records {
            assert!(w.record(Section::Answer, r));
        }
        let mut extra = records[0].clone();
        extra.flush = false;
        extra.ttl = 0;
        assert!(w.record(Section::Additional, &extra));
        assert!(!w.record(Section::Answer, &records[0]), "sections must stay in order");
        assert!(!w.question(&Question { name: n("a"), qtype: 1, qclass: 1 }));
        let bytes = w.finish();
        let m = Message::parse(&bytes).unwrap();
        assert_eq!((m.id, m.flags), (0x1234, FLAG_QR | FLAG_AA));
        assert!(m.is_response());
        assert_eq!(m.questions.len(), 1);
        assert!(m.questions[0].unicast());
        assert_eq!(m.questions[0].class(), CLASS_IN);
        assert_eq!(m.answers, records);
        assert_eq!(m.additional, vec![extra]);
        assert!(m.authority.is_empty());
    }

    #[test]
    fn writer_compresses_repeated_suffixes() {
        let mut w = Writer::new(0, 0, 9000);
        w.record(Section::Answer, &rec("OSSC.local", rtype::A, RData::A(Ipv4Addr::LOCALHOST)));
        let after_first = w.buf.len();
        w.record(Section::Answer, &rec("OSSC.local", rtype::A, RData::A(Ipv4Addr::BROADCAST)));
        // the second owner name is a 2-byte pointer to offset 12
        assert_eq!(&w.buf[after_first..after_first + 2], &[0xC0, 12]);
        w.record(Section::Answer, &rec("_http._tcp.local", rtype::PTR, RData::Ptr(n("Web._http._tcp.local"))));
        // same name in other case: written out, so each record keeps its case
        w.record(Section::Answer, &rec("ossc.LOCAL", rtype::A, RData::A(Ipv4Addr::BROADCAST)));
        let bytes = w.finish();
        // 12 header + (12 name + 10 + 4) + (2 pointer + 10 + 4) + (6 "_http" + 5 "_tcp" + 2 pointer
        // to "local" + 10 + 4 "Web" + 2 pointer to "_http._tcp.local") + (12 name + 10 + 4)
        assert_eq!(bytes.len(), 12 + 26 + 16 + 29 + 26);
        let m = Message::parse(&bytes).unwrap();
        assert_eq!(m.answers[2].rdata, RData::Ptr(n("Web._http._tcp.local")));
        assert_eq!(m.answers[1].name.to_string(), "OSSC.local");
        assert_eq!(m.answers[3].name.to_string(), "ossc.LOCAL", "case kept as written");
    }

    #[test]
    fn writer_respects_the_size_limit() {
        let mut w = Writer::new(0, 0, 12 + 30);
        assert!(w.record(Section::Answer, &rec("OSSC.local", rtype::A, RData::A(Ipv4Addr::LOCALHOST))));
        let before = w.buf.len();
        assert!(!w.record(Section::Answer, &rec("other.local", rtype::A, RData::A(Ipv4Addr::LOCALHOST))));
        assert_eq!(w.buf.len(), before, "a record that does not fit is rolled back");
        assert_eq!(w.records(), 1);
        assert_eq!(Message::parse(&w.finish()).unwrap().answers.len(), 1);
    }

    #[test]
    fn pointer_rules() {
        // a name at 12, then a pointer to it at 24
        let mut m = vec![0u8; 12];
        m.extend_from_slice(b"\x04OSSC\x05local\x00");
        let at = m.len();
        m.extend_from_slice(&[0xC0, 12]);
        assert_eq!(read_name(&m, at).unwrap(), (n("OSSC.local"), at + 2));
        // pointer to itself, forwards, and past the end
        for target in [at as u8, (at + 1) as u8, 200] {
            let mut b = m.clone();
            b[at + 1] = target;
            assert!(read_name(&b, at).is_err(), "target {target}");
        }
        // a backwards chain that loops: 12 -> pointer -> 12 is impossible because pointers must
        // move strictly backwards; check two pointers pointing at each other
        let mut lp = vec![0u8; 12];
        lp.extend_from_slice(&[0xC0, 14, 0xC0, 12]);
        assert!(read_name(&lp, 12).is_err());
        assert!(read_name(&lp, 14).is_err());
        // reserved label types
        let mut r = vec![0u8; 12];
        r.extend_from_slice(&[0x40, 1, 0]);
        assert_eq!(read_name(&r, 12).unwrap_err(), WireError::BadLabel);
        // overlong names via a chain of pointers to long labels
        let mut long = vec![0u8; 12];
        let mut prev: Option<usize> = None;
        for _ in 0..6 {
            let here = long.len();
            long.push(63);
            long.extend_from_slice(&[b'a'; 63]);
            match prev {
                Some(p) => long.extend_from_slice(&[0xC0 | (p >> 8) as u8, p as u8]),
                None => long.push(0),
            }
            prev = Some(here);
        }
        assert_eq!(read_name(&long, prev.unwrap()).unwrap_err(), WireError::NameTooLong);
    }

    #[test]
    fn rejects_inconsistent_rdata() {
        let mut w = Writer::new(0, FLAG_QR, 9000);
        w.record(Section::Answer, &rec("a.local", rtype::A, RData::A(Ipv4Addr::LOCALHOST)));
        let mut b = w.finish();
        // rdlength 4 -> 5 (and one more byte): an A record must have exactly 4 bytes
        let len_at = b.len() - 6;
        b[len_at + 1] = 5;
        b.push(0);
        assert_eq!(Message::parse(&b).unwrap_err(), WireError::BadRecord);
        // TXT whose string runs past rdlength
        let mut t = Writer::new(0, FLAG_QR, 9000);
        t.record(Section::Answer, &rec("a.local", rtype::TXT, RData::Txt(vec![b"abc".to_vec()])));
        let mut tb = t.finish();
        let s = tb.len() - 4;
        tb[s] = 9;
        assert_eq!(Message::parse(&tb).unwrap_err(), WireError::BadRecord);
        // counts larger than the content
        let mut c = Writer::new(0, FLAG_QR, 9000).finish();
        c[7] = 1;
        assert_eq!(Message::parse(&c).unwrap_err(), WireError::Short);
        c[6] = 0xFF;
        assert_eq!(Message::parse(&c).unwrap_err(), WireError::TooMany);
    }

    #[test]
    fn nsec_bitmap_layout() {
        let mut v = Vec::new();
        put_type_bitmap(&mut v, &[rtype::AAAA, rtype::A, rtype::A]);
        // window 0, 4 bytes: A = bit 1 of byte 0, AAAA (28) = bit 4 of byte 3
        assert_eq!(v, vec![0, 4, 0x40, 0, 0, 0x08]);
        assert_eq!(read_type_bitmap(&v).unwrap(), vec![rtype::A, rtype::AAAA]);
        assert!(read_type_bitmap(&[0, 0]).is_err());
        assert!(read_type_bitmap(&[0, 33]).is_err());
        assert!(read_type_bitmap(&[0, 4, 1]).is_err());
    }
}
