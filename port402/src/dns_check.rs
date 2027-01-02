//! Explicit DNS measurements without changing the system resolver. HTTPS is
//! pinned to a public address returned for the requested host. No redirects.
use super::{Duration, Instant, Ipv4Addr, Preset, UdpSocket};
use crate::servers::http;
use std::sync::atomic::{AtomicBool, Ordering};
pub const TARGETS: [(&str, &str); 4] = [
    ("YouTube", "www.youtube.com"),
    ("Discord", "discord.com"),
    ("ChatGPT", "chatgpt.com"),
    ("Gemini", "gemini.google.com"),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok(u16),
    Limited(u16),
    Http(u16),
    Nx,
    Blocked,
    Timeout,
    Connect,
    Malformed,
}
impl Status {
    pub fn summary(self) -> String {
        match self {
            Self::Ok(code) => format!("Открывается · {code}"),
            Self::Limited(code) => format!("Ограничен доступ · {code}"),
            Self::Http(code) => format!("HTTP {code}"),
            Self::Nx => "Домен не найден".into(),
            Self::Blocked => "Ответ-заглушка".into(),
            Self::Timeout => "Нет ответа DNS".into(),
            Self::Connect => "Нет связи по HTTPS".into(),
            Self::Malformed => "Нет адреса в ответе".into(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Latency {
    Ok(u64),
    Suspicious,
    NoAnswer,
    Invalid,
}
impl Latency {
    pub fn text(self) -> String {
        match self {
            Self::Ok(ms) => format!("{ms} мс"),
            Self::Suspicious => "Возможна подмена".into(),
            Self::NoAnswer => "Нет ответа".into(),
            Self::Invalid => "Ошибка DNS".into(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Report {
    pub server: Preset,
    pub latency: Latency,
    pub status: [Status; 4],
    pub secure: [bool; 4],
}
impl Report {
    pub fn count(&self) -> usize {
        self.status
            .iter()
            .filter(|s| matches!(s, Status::Ok(_)))
            .count()
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Ip(Ipv4Addr),
    Missing(bool),
    Stub,
    Other,
}
fn packet(name: &str) -> Option<Vec<u8>> {
    let mut q = b"\0\0\x01\0\0\x01\0\0\0\0\0\0".to_vec();
    if !http::random(&mut q[..2]) || name.len() > 253 {
        return None;
    }
    for l in name.split('.') {
        if l.is_empty() || l.len() > 63 {
            return None;
        }
        q.push(l.len() as u8);
        q.extend_from_slice(l.as_bytes());
    }
    q.extend_from_slice(b"\0\0\x01\0\x01");
    Some(q)
}
fn short(data: &[u8], pos: usize) -> Option<usize> {
    Some(u16::from_be_bytes(data.get(pos..pos + 2)?.try_into().ok()?) as usize)
}
// Follow backward compression references only. The returned cursor is the
// end of the wire representation, even for chains of compressed names.
fn name(bytes: &[u8], cursor: &mut usize) -> Option<Vec<u8>> {
    let mut pos = *cursor;
    let mut jumped = false;
    let mut labels = Vec::new();
    for _ in 0..128 {
        let n = *bytes.get(pos)? as usize;
        if n & 0xc0 == 0xc0 {
            let at = short(bytes, pos)? & 0x3fff;
            if at >= pos || at < 12 {
                return None;
            }
            if !jumped {
                *cursor = pos + 2;
                jumped = true
            }
            pos = at;
            continue;
        }
        if n > 63 || labels.len() + 1 + n > 255 {
            return None;
        }
        pos += 1;
        if n == 0 {
            if !jumped {
                *cursor = pos
            }
            return Some(labels);
        }
        labels.push(n as u8);
        labels.extend(bytes.get(pos..pos + n)?.iter().map(u8::to_ascii_lowercase));
        pos += n;
    }
    None
}
fn answer(query: &[u8], reply: &[u8]) -> Option<Reply> {
    if query.len() < 17
        || reply.len() < query.len()
        || reply[..2] != query[..2]
        || reply[2] & 0xfa != 0x80
        || reply[3] & 0x40 != 0
        || reply[4..6] != [0, 1]
        || !reply[12..query.len()].eq_ignore_ascii_case(&query[12..])
    {
        return None;
    }
    let mut pos = 12;
    let mut owner = name(query, &mut pos)?;
    if pos + 4 != query.len() || query[pos..] != [0, 1, 0, 1] {
        return None;
    }
    match reply[3] & 15 {
        0 => {}
        3 => return Some(Reply::Missing(reply[2] & 4 != 0 || short(reply, 8)? == 0)),
        _ => return Some(Reply::Other),
    }
    pos = query.len();
    let n = short(reply, 6)?;
    if n > 128 {
        return None;
    }
    let mut aliases = Vec::new();
    let mut ips = Vec::new();
    for _ in 0..n {
        let record = name(reply, &mut pos)?;
        let ty = short(reply, pos)?;
        let class = short(reply, pos + 2)?;
        let size = short(reply, pos + 8)?;
        pos += 10;
        let value = reply.get(pos..pos + size)?;
        if class == 1 {
            match ty {
                1 if size == 4 => ips.push((
                    record,
                    Ipv4Addr::new(value[0], value[1], value[2], value[3]),
                )),
                5 => {
                    let mut p = pos;
                    let alias = name(reply, &mut p)?;
                    if p != pos + size {
                        return None;
                    }
                    aliases.push((record, alias))
                }
                _ => {}
            }
        }
        pos += size;
    }
    for _ in 0..=aliases.len().min(16) {
        let mut blocked = false;
        for (domain, ip) in &ips {
            if *domain != owner {
                continue;
            }
            if http::public(*ip) {
                return Some(Reply::Ip(*ip));
            }
            blocked = true;
        }
        if blocked {
            return Some(Reply::Stub);
        }
        let Some((_, target)) = aliases.iter().find(|(domain, _)| *domain == owner) else {
            return Some(Reply::Other);
        };
        owner = target.clone();
    }
    None
}
fn udp(ip: Ipv4Addr, q: &[u8], seconds: u64, stop: &AtomicBool) -> Option<Reply> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect((ip, 53)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(125))).ok()?;
    if stop.load(Ordering::Acquire) {
        return None;
    }
    s.send(q).ok()?;
    let mut buf = [0; 4096];
    let time = Instant::now();
    while time.elapsed() < Duration::from_secs(seconds) && !stop.load(Ordering::Acquire) {
        match s.recv(&mut buf) {
            Ok(n) => {
                if let Some(r) = answer(q, &buf[..n]) {
                    return Some(r);
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            _ => return None,
        }
    }
    None
}
fn probe(server: Ipv4Addr, stop: &AtomicBool) -> Latency {
    let mut best = u64::MAX;
    let mut invalid = false;
    for _ in 0..2 {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Some(q) = packet(TARGETS[0].1) else {
            return Latency::Invalid;
        };
        let now = Instant::now();
        match udp(server, &q, 2, stop) {
            Some(Reply::Ip(_)) => best = best.min((now.elapsed().as_millis() as u64).max(1)),
            Some(Reply::Missing(true) | Reply::Stub) => return Latency::Suspicious,
            Some(_) => invalid = true,
            None => {}
        }
    }
    if best != u64::MAX {
        Latency::Ok(best)
    } else if invalid {
        Latency::Invalid
    } else {
        Latency::NoAnswer
    }
}
#[cfg(test)]
pub fn reachable(server: Ipv4Addr) -> Option<u64> {
    if let Latency::Ok(ms) = probe(server, &AtomicBool::new(false)) {
        Some(ms)
    } else {
        None
    }
}
fn lookup(p: &Preset, domain: &str, encrypted: bool, stop: &AtomicBool) -> Option<Reply> {
    for ip in p.addresses() {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        if !http::public(ip) {
            continue;
        }
        let q = packet(domain)?;
        let reply = if encrypted {
            http::dns_message(&p.doh, ip, &q, stop).and_then(|b| answer(&q, &b))
        } else {
            udp(ip, &q, 3, stop)
        };
        if reply.is_some() {
            return reply;
        }
    }
    None
}
pub fn preflight(p: &Preset) -> bool {
    let stop = AtomicBool::new(false);
    matches!(
        lookup(p, TARGETS[0].1, !p.doh.is_empty(), &stop),
        Some(Reply::Ip(_))
    )
}
fn site(p: &Preset, domain: &str, stop: &AtomicBool) -> (Status, bool) {
    let mut encrypted = false;
    let reply = lookup(p, domain, false, stop).or_else(|| {
        if p.doh.is_empty() {
            return None;
        }
        encrypted = true;
        lookup(p, domain, true, stop)
    });
    let outcome = match reply {
        Some(Reply::Ip(address)) => match http::dns_service(domain, address, stop) {
            Some(v @ 200..=399) => Status::Ok(v),
            Some(v @ (403 | 429 | 451)) => Status::Limited(v),
            Some(v) => Status::Http(v),
            None => Status::Connect,
        },
        Some(Reply::Missing(_)) => Status::Nx,
        Some(Reply::Stub) => Status::Blocked,
        Some(Reply::Other) => Status::Malformed,
        None => Status::Timeout,
    };
    (outcome, encrypted)
}
pub fn run(server: &Preset, stop: &AtomicBool) -> Option<Report> {
    if stop.load(Ordering::Acquire) || server.validate().is_err() {
        return None;
    }
    std::thread::scope(|s| {
        let probe = s.spawn(|| {
            if http::public(server.primary) {
                probe(server.primary, stop)
            } else {
                Latency::Invalid
            }
        });
        let checks = TARGETS.map(|(_, host)| s.spawn(move || site(server, host, stop)));
        let results = checks.map(|h| h.join().unwrap_or((Status::Connect, false)));
        let latency = probe.join().ok()?;
        (!stop.load(Ordering::Acquire)).then(|| Report {
            server: server.clone(),
            latency,
            status: results.map(|a| a.0),
            secure: results.map(|a| a.1),
        })
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> (Vec<u8>, Vec<u8>) {
        let q = packet("www.youtube.com").unwrap();
        let mut reply = q.clone();
        reply[2] = 0x81;
        reply[7] = 1;
        reply.extend_from_slice(b"\xc0\x0c\0\x01\0\x01\0\0\0\x3c\0\x04\x08\x08\x08\x08");
        (q, reply)
    }
    #[test]
    fn question_owner_stub_and_size() {
        let (q, r) = pair();
        assert_eq!(answer(&q, &r), Some(Reply::Ip(Ipv4Addr::new(8, 8, 8, 8))));
        for i in 0..r.len() {
            assert_eq!(answer(&q, &r[..i]), None)
        }
        for i in [0, 1, 15, 16, 19, 21] {
            let mut b = r.clone();
            b[i] ^= 7;
            assert_eq!(answer(&q, &b), None)
        }
        let mut b = r.clone();
        let last = b.len() - 4;
        b[last] = 127;
        assert_eq!(answer(&q, &b), Some(Reply::Stub));
        b = r.clone();
        b[q.len() + 1] = 16;
        assert_eq!(answer(&q, &b), Some(Reply::Other));
        b[q.len() + 1] = q.len() as _;
        assert!(answer(&q, &b).is_none());
        let mut b = q.clone();
        b[2] = 0x81;
        b[3] = 3;
        assert_eq!(answer(&q, &b), Some(Reply::Missing(true)));
        b[2] = 0x83;
        assert_eq!(answer(&q, &b), None);
    }
    #[test]
    fn bounded_cname_chain() {
        let (q, r) = pair();
        let mut b = r[..q.len()].to_vec();
        b[7] = 2;
        b.extend_from_slice(b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x06\x03foo\xc0\x10");
        let p = b.len() - 6;
        b.extend_from_slice(&r[q.len()..]);
        b[p + 7] = p as u8;
        assert!(matches!(answer(&q, &b), Some(Reply::Ip(_))));
        b[p + 5] = 12;
        b[p] = 0xc0;
        b[p + 1] = 12;
        assert!(answer(&q, &b).is_none());
    }
    #[test]
    fn cancelled_never_contacts_server() {
        let p = super::super::catalog::items().pop().unwrap();
        assert!(run(&p, &AtomicBool::new(true)).is_none());
    }
    #[test]
    #[ignore = "Read-only DNS and HTTPS in Windows guest"]
    fn vm_sites() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let p = super::super::catalog::items()
            .into_iter()
            .find(|p| p.name == "Cloudflare")
            .unwrap();
        let report = run(&p, &AtomicBool::new(false)).unwrap();
        println!(
            "{} probe {:?} · {} open",
            p.name,
            report.latency,
            report.count()
        );
        for (i, (site, _)) in TARGETS.iter().enumerate() {
            println!(
                "{site} via {} {}",
                if report.secure[i] { "DoH" } else { "UDP" },
                report.status[i].summary()
            )
        }
        let encrypted = preflight(&p);
        println!("DoH {} verified answer {encrypted}", p.name);
        assert!(
            encrypted
                || report
                    .status
                    .iter()
                    .any(|r| matches!(r, Status::Ok(_) | Status::Limited(_)))
        );
    }
}
