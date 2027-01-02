//! Volatile, opt-in connection inspector. Samples come from Windows only.
//! No DNS queries, tracing, sniffing, persistence, or network reconfiguration.
use super::{Endpoint, adapters, endpoints};
pub(crate) use crate::zapret::exceptions::{Edit, Lists};
use crate::{diagnostics, hosts, processes, routing, traffic, zapret};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
pub(crate) const MAX_ROWS: usize = 150;
const FAILED: &str = "Windows не предоставила таблицу соединений";
/// A path is compared locally, never logged, exported or used as a command.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct App {
    pub name: String,
    pub path: String,
}
#[derive(Clone, Default)]
pub struct Query {
    pub app: Option<App>,
    pub system: bool,
    pub v2: bool,
    pub network: traffic::Network,
    pub proxy: Option<u32>,
    pub rules: Option<Arc<zapret::matches::Rules>>,
    pub vpn: bool,
    pub guard: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub external: usize,
    pub local: usize,
    pub udp: usize,
    pub opening: usize,
    pub ending: usize,
    pub direct: usize,
    pub vpn: usize,
    pub proxy: usize,
    pub rules: usize,
    pub hosts: usize,
    pub received: u64,
    pub sent: u64,
    pub measured: usize,
}
impl Summary {
    pub fn total(&self) -> usize {
        self.external + self.local + self.udp + self.opening + self.ending
    }
    fn update(&mut self, entry: &Row) {
        if let Some((down, up)) = entry.bytes {
            self.received = self.received.saturating_add(down);
            self.sent = self.sent.saturating_add(up);
            self.measured += 1
        }
        let e = entry.key.0;
        if e.peer.is_none() {
            self.udp += 1;
            return;
        }
        if e.established() {
            if e.loopback() {
                self.local += 1
            } else {
                self.external += 1
            }
        } else if matches!(e.state, 3 | 4) {
            self.opening += 1
        } else {
            self.ending += 1
        }
        if entry.rule.is_some() {
            self.rules += 1
        }
        if !entry.hosts.is_empty() {
            self.hosts += 1
        }
        match entry.kind {
            Exit::Physical => self.direct += 1,
            Exit::Transport => self.vpn += 1,
            Exit::Proxy => self.proxy += 1,
            _ => {}
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Key(Endpoint, u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exit {
    Transport,
    Physical,
    Proxy,
    Local,
    Unknown,
    Bound,
}
impl Exit {
    pub fn title(self) -> &'static str {
        match self {
            Self::Transport => "Транспорт VPN",
            Self::Physical => "Напрямую*",
            Self::Proxy => "TgWsProxy",
            Self::Local => "Локально",
            Self::Unknown => "Не подтверждено",
            Self::Bound => "Локальный UDP",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Row {
    pub key: Key,
    pub kind: Exit,
    pub interface: Option<String>,
    pub hosts: Vec<String>,
    pub rule: Option<&'static str>,
    pub excluded: bool,
    pub bytes: Option<(u64, u64)>,
}
impl Row {
    pub fn pid(&self) -> u32 {
        self.key.0.pid
    }
    pub fn peer(&self) -> Option<SocketAddr> {
        self.key.0.peer
    }
    pub fn local(&self) -> SocketAddr {
        self.key.0.local
    }
    pub fn hidden(&self) -> bool {
        matches!(self.kind, Exit::Bound | Exit::Local)
    }
    pub fn remote(&self) -> bool {
        self.key.0.established() && !self.key.0.loopback()
    }
    pub fn state(&self) -> &'static str {
        match self.key.0.state {
            0 => "UDP · локальный порт",
            3 => "Установка соединения",
            4 => "Ожидание ответа",
            5 => "TCP · установлено",
            6 | 7 | 9 | 10 => "Завершение",
            8 => "Ожидание закрытия",
            11 => "Завершено",
            _ => "TCP",
        }
    }
    pub fn label(&self) -> String {
        self.peer().unwrap_or_else(|| self.local()).to_string()
    }
    pub fn filter(&self, n: usize, local: bool) -> bool {
        if !local && self.hidden() {
            return false;
        }
        match n {
            0 => true,
            1 => self.rule.is_some(),
            2 => self.kind == Exit::Transport,
            3 => self.kind == Exit::Physical,
            4 => self.kind == Exit::Proxy,
            5 => !self.hosts.is_empty(),
            _ => false,
        }
    }
    pub fn change(&self, lists: &Lists) -> Option<Edit> {
        if !self.remote() {
            return None;
        }
        let ip = self.peer()?.ip().to_canonical();
        lists.for_peer(ip, &self.hosts, self.kind == Exit::Physical)
    }
}
pub struct View {
    pub apps: Vec<(App, Summary)>,
    pub adapters: Option<Vec<adapters::Adapter>>,
    pub hosts: Option<Vec<(IpAddr, String)>>,
    pub services: [diagnostics::ServiceState; 2],
    pub lists: Option<Lists>,
    pub rows: Vec<Row>,
    pub totals: Summary,
    pub present: bool,
    pub partial: bool,
}
impl View {
    pub fn primary(&self) -> Option<&Row> {
        self.rows
            .iter()
            .find(|r| r.remote() || r.kind == Exit::Proxy)
    }
}
fn hosts_at(bytes: &[u8]) -> Vec<(IpAddr, String)> {
    let mut list = Vec::new();
    for line in String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let mut words = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace();
        let Some(ip) = words.next().and_then(|v| v.parse::<IpAddr>().ok()) else {
            continue;
        };
        for token in words {
            if let Ok(domain) = zapret::domain(token.trim_end_matches('.')) {
                list.push((ip.to_canonical(), domain));
                if list.len() >= 65536 {
                    return list;
                }
            }
        }
    }
    list
}
#[derive(Debug)]
struct Owner {
    app: App,
    born: u64,
}
fn owners(selected: Option<&App>) -> Result<HashMap<u32, Owner>, String> {
    let sid = diagnostics::session(std::process::id()).ok_or(FAILED)?;
    let mut result = HashMap::new();
    for row in processes::snapshot()? {
        if !routing::app_name(&row.name) || diagnostics::session(row.pid) != Some(sid) {
            continue;
        }
        if selected.is_some_and(|app| !app.name.eq_ignore_ascii_case(&row.name)) {
            continue;
        }
        let Some(image) = processes::image(&row) else {
            continue;
        };
        let app = App {
            name: row.name,
            path: image.path,
        };
        if selected.is_some_and(|a| a != &app) {
            continue;
        }
        result.insert(
            row.pid,
            Owner {
                app,
                born: image.born,
            },
        );
    }
    Ok(result)
}
fn same(a: &Owner, b: &Owner) -> bool {
    a.born == b.born && a.app == b.app
}
fn net_type(
    e: Endpoint,
    q: &Query,
    card: Option<&adapters::Adapter>,
    matching_proxy: bool,
) -> Exit {
    let Some(peer) = e.peer else {
        return Exit::Bound;
    };
    if e.loopback() {
        return if e.established() && matching_proxy {
            Exit::Proxy
        } else {
            Exit::Local
        };
    }
    if !e.established() {
        return Exit::Unknown;
    }
    if let traffic::Network::Transport(pid, host, port) = q.network
        && (e.pid, peer.ip().to_canonical(), peer.port()) == (pid, host, port)
    {
        return Exit::Transport;
    }
    // A physical source is evidence about the local socket, not proof of
    // the external IP. A VPN, pending lock or an ambiguous owner prevents
    // labelling an app as direct on this evidence alone.
    if !q.vpn
        && !q.guard
        && matches!(q.network, traffic::Network::Idle)
        && card.is_some_and(|a| {
            a.physical
                && a.routes_known
                && a.gateways
                    .iter()
                    .any(|ip| ip.is_ipv4() == peer.ip().to_canonical().is_ipv4())
        })
    {
        Exit::Physical
    } else {
        Exit::Unknown
    }
}
fn matching_adapter(rows: &[adapters::Adapter], local: SocketAddr) -> Option<&adapters::Adapter> {
    let mut matches = rows.iter().filter(|a| {
        a.sources.contains(&local.ip().to_canonical())
            && !matches!(local,SocketAddr::V6(v) if v.scope_id()!=0 && v.scope_id()!=a.index)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}
fn useful(e: Endpoint) -> bool {
    e.peer.is_none_or(|peer| {
        peer.port() != 0 && !peer.ip().to_canonical().is_unspecified() && matches!(e.state, 3..=11)
    })
}
pub fn capture(q: Query) -> Result<View, String> {
    let selected = q.app.as_ref().filter(|_| !q.system);
    let list = Lists::load(q.v2).ok();
    let services = diagnostics::services();
    let mut before = owners(selected)?;
    let owner = || {
        let pid = q.proxy?;
        let file = crate::updates::runtime::proxy_path().ok()?;
        let image = processes::image(&processes::Entry {
            pid,
            parent: 0,
            name: "TgWsProxy.exe".into(),
        })?;
        (std::path::Path::new(&image.path) == file.as_path()).then_some(image.born)
    };
    let proxy = owner();
    let inspect = selected.is_some() || q.system;
    if !inspect {
        let sorted = before.into_values().map(|o| o.app).collect::<BTreeSet<_>>();
        let apps = sorted
            .into_iter()
            .map(|v| (v, Summary::default()))
            .collect();
        return Ok(View {
            apps,
            hosts: None,
            services,
            adapters: None,
            lists: list,
            rows: vec![],
            totals: Summary::default(),
            present: false,
            partial: false,
        });
    }
    let mut raw = Vec::new();
    let mut partial = false;
    let mut paired = BTreeSet::new();
    let mut success = 0;
    for family in [AF_INET, AF_INET6] {
        for udp in [false, true] {
            let read = endpoints(family, udp, |e| {
                if !useful(e) {
                    return;
                }
                if q.proxy == Some(e.pid)
                    && e.established()
                    && e.loopback()
                    && let Some(peer) = e.peer
                {
                    paired.insert((peer, e.local));
                }
                if !before.contains_key(&e.pid) {
                    return;
                }
                if raw.len() >= 32768 {
                    partial = true;
                    return;
                }
                raw.push(e)
            });
            if read && !udp {
                success += 1
            }
            partial |= !read
        }
    }
    if success == 0 {
        return Err(FAILED.into());
    }
    let cards = adapters::read();
    let file = hosts::system_path()
        .ok()
        .and_then(|path| std::fs::read(path).ok())
        .map(|bytes| hosts_at(&bytes));
    let needed = raw
        .iter()
        .filter_map(|v| v.peer.map(|p| p.ip().to_canonical()))
        .collect::<BTreeSet<_>>();
    let mut by_ip: BTreeMap<IpAddr, Vec<String>> = BTreeMap::new();
    for (ip, name) in file.iter().flatten() {
        if needed.contains(ip) {
            let bucket = by_ip.entry(*ip).or_default();
            if bucket.len() < 16 && !bucket.contains(name) {
                bucket.push(name.clone())
            }
        }
    }
    let after = owners(selected)?;
    if proxy.is_none() || owner() != proxy {
        paired.clear()
    }
    before.retain(|pid, a| after.get(pid).is_some_and(|b| same(a, b)));
    let present = !before.is_empty();
    let mut groups = BTreeMap::<App, Summary>::new();
    let mut rows = vec![];
    let mut totals = Summary::default();
    let mut samples = 0;
    for e in raw {
        let Some(process) = before.get(&e.pid) else {
            continue;
        };
        let card = matching_adapter(cards.as_deref().unwrap_or(&[]), e.local);
        let matching = e.peer.is_some_and(|peer| paired.contains(&(e.local, peer)));
        let kind = net_type(e, &q, card, matching);
        let ip = e.peer.map(|p| p.ip().to_canonical());
        let names = ip.and_then(|i| by_ip.get(&i)).cloned().unwrap_or_default();
        let (rule, excluded) = match (q.rules.as_ref(), e.peer) {
            (Some(r), Some(p)) if !e.loopback() => {
                r.matches(p.ip().to_canonical(), p.port(), &names)
            }
            _ => (None, false),
        };
        let bytes = if e.established() && samples < 512 {
            samples += 1;
            e.peer
                .and_then(|peer| traffic::endpoint_bytes(e.pid, e.local, peer))
        } else {
            None
        };
        let row = Row {
            key: Key(e, process.born),
            kind,
            interface: card.map(|v| v.name.clone()),
            hosts: names,
            rule,
            excluded,
            bytes,
        };
        if q.system {
            groups.entry(process.app.clone()).or_default().update(&row)
        } else {
            totals.update(&row);
            rows.push(row)
        }
    }
    let mut apps = groups.into_iter().collect::<Vec<_>>();
    apps.sort_by_key(|(app, n)| {
        (
            Reverse(n.external),
            Reverse(n.total()),
            app.name.to_lowercase(),
        )
    });
    rows.sort_by(|a, b| {
        let rank = |r: &Row| {
            (
                if r.remote() || r.kind == Exit::Proxy {
                    0
                } else if !r.hidden() {
                    1
                } else {
                    2
                },
                Reverse(
                    r.bytes
                        .map(|(x, y)| x.saturating_add(y))
                        .unwrap_or_default(),
                ),
            )
        };
        rank(a).cmp(&rank(b)).then_with(|| a.key.cmp(&b.key))
    });
    let hosts = if q.system { file } else { None };
    Ok(View {
        apps,
        adapters: cards,
        services,
        hosts,
        lists: list,
        rows,
        totals,
        present,
        partial,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{TcpListener, TcpStream, UdpSocket},
        time::{Duration, Instant},
    };
    fn external() -> Endpoint {
        Endpoint {
            pid: 507,
            local: "192.0.2.3:51209".parse().unwrap(),
            peer: Some("198.51.100.27:443".parse().unwrap()),
            state: 5,
        }
    }
    #[test]
    fn only_observed_socket_evidence_classifies_an_exit() {
        let mut q = Query::default();
        let card = adapters::Adapter {
            physical: true,
            routes_known: true,
            gateways: vec!["192.0.2.1".parse().unwrap()],
            ..Default::default()
        };
        let mut e = external();
        assert_eq!(net_type(e, &q, Some(&card), false), Exit::Unknown);
        q.network = traffic::Network::Idle;
        assert_eq!(net_type(e, &q, Some(&card), false), Exit::Physical);
        q.guard = true;
        assert_eq!(net_type(e, &q, Some(&card), false), Exit::Unknown);
        q.network = traffic::Network::Transport(508, e.peer.unwrap().ip(), 443);
        assert_eq!(net_type(e, &q, None, false), Exit::Unknown);
        e.pid = 508;
        assert_eq!(net_type(e, &q, None, false), Exit::Transport);
        e.peer = Some("127.0.0.1:1443".parse().unwrap());
        assert_eq!(net_type(e, &q, Some(&card), false), Exit::Local);
        assert_eq!(net_type(e, &q, None, true), Exit::Proxy);
        e.peer = None;
        assert_eq!(net_type(e, &q, None, true), Exit::Bound);
    }
    #[test]
    fn separate_programs_pid_reuse_shared_cdn_and_ipv6_scope() {
        let a = |path: &str, born| Owner {
            app: App {
                name: "App.exe".into(),
                path: path.into(),
            },
            born,
        };
        assert!(!same(&a(r"C:\One\App.exe", 30), &a(r"C:\Two\App.exe", 30)));
        assert!(!same(&a(r"C:\One\App.exe", 30), &a(r"C:\One\App.exe", 40)));
        let mapping = hosts_at(b"# note\n192.0.2.1 a.test b.test # c.test\n::1 localhost\n");
        assert_eq!(mapping.len(), 2);
        let source = "fe80::12".parse().unwrap();
        let cards = [1, 2].map(|index| adapters::Adapter {
            index,
            sources: vec![source],
            ..Default::default()
        });
        let peer: SocketAddr = "[fe80::12%2]:443".parse().unwrap();
        assert_eq!(matching_adapter(&cards, peer).unwrap().index, 2);
        assert!(matching_adapter(&cards, "[fe80::12]:443".parse().unwrap()).is_none());
    }
    fn sockets() -> (TcpStream, TcpStream, UdpSocket) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let caller = TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
        let other = listener.accept().unwrap().0;
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        (caller, other, udp)
    }
    #[test]
    #[ignore = "Read-only Windows guest sample of own sockets"]
    fn vm_inspect() {
        assert!(crate::updates::isolated_guest());
        let (a, b, udp) = sockets();
        let exe = std::env::current_exe().unwrap();
        let app = App {
            name: exe.file_name().unwrap().to_string_lossy().to_string(),
            path: exe.to_string_lossy().to_string(),
        };
        let v = capture(Query {
            app: Some(app.clone()),
            v2: true,
            ..Default::default()
        })
        .unwrap();
        assert!(v.present && !v.partial);
        assert!(v.rows.iter().any(|r| r.kind == Exit::Local
            && r.peer() == Some(b.local_addr().unwrap())
            && r.local() == a.local_addr().unwrap()));
        assert!(v.rows.iter().any(|r| r.kind == Exit::Bound
            && r.peer().is_none()
            && r.local() == udp.local_addr().unwrap()));
        assert!(!v.rows.iter().any(|r| r.kind == Exit::Proxy));
        assert!(v.rows.iter().all(|r| r.pid() == std::process::id()));
        let view = capture(Query {
            system: true,
            ..Default::default()
        })
        .unwrap();
        assert!(
            view.apps
                .iter()
                .any(|(who, n)| who == &app && n.local >= 2 && n.udp >= 1)
        );
        assert!(
            view.adapters.unwrap().iter().any(|a| a.physical
                && a.routes_known
                && !a.gateways.is_empty()
                && !a.dns.is_empty())
        );
        assert!(view.hosts.is_some() && view.rows.is_empty());
        println!(
            "2 observed loopback sockets, local UDP without remote peer, correct process, system summary, physical default gateway and DNS. No address output."
        )
    }
    #[test]
    #[ignore = "Dedicated visible-inspector fixture with only synthetic local sockets"]
    fn vm_example() {
        assert!(crate::updates::isolated_guest());
        let path = std::env::current_exe().unwrap();
        assert!(path.ends_with("Viewer406.exe"));
        let end = path.with_file_name("end.qa");
        let (a, b, u) = sockets();
        let start = Instant::now();
        std::fs::write(path.with_file_name("ready.qa"), "1").unwrap();
        while !end.exists() && start.elapsed() < Duration::from_secs(110) {
            std::thread::sleep(Duration::from_millis(150))
        }
        drop((a, b, u));
    }
}
