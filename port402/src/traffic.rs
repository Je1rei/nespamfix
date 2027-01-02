//! Read-only HomeMap sampler. Only aggregate country counts leave the sampler.
#[path="traffic_routes.rs"]
mod routes;
pub(crate) use routes::Routes;
use flate2::read::GzDecoder;
use std::{
    collections::HashMap,
    io::Read,
    mem::{size_of, size_of_val},
    ptr,
    sync::mpsc::{self, Receiver, TrySendError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::ERROR_INSUFFICIENT_BUFFER,
    NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetExtendedTcpTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK,
            IF_TYPE_TUNNEL, MIB_IF_ROW2, MIB_IF_TABLE2, MIB_TCP_STATE_ESTAB, MIB_TCP6ROW_OWNER_PID,
            MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
        },
        Ndis::{IfOperStatusUp, NIIF_FILTER_INTERFACE, NIIF_HARDWARE_INTERFACE},
    },
    Networking::WinSock::{AF_INET, AF_INET6},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    /// Actual traffic averaged over the last sampling interval, in Mbit/s.
    pub down: f64,
    pub up: f64,
    /// 800 x 334 logical map units. Most frequent destination country first.
    pub points: Vec<MapPoint>,
}

use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex},
};
use windows_sys::Win32::{
    NetworkManagement::IpHelper::{
        GetPerTcp6ConnectionEStats, GetPerTcpConnectionEStats, GetUnicastIpAddressTable,
        MIB_TCP6ROW, MIB_TCPROW_LH, MIB_TCPROW_LH_0, MIB_UNICASTIPADDRESS_ROW,
        TCP_ESTATS_DATA_ROD_v0, TCP_ESTATS_DATA_RW_v0, TcpConnectionEstatsData,
    },
    Networking::WinSock::{AF_UNSPEC, IN6_ADDR, IN6_ADDR_0},
};
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Network {
    Idle,
    #[default]
    Unconfirmed,
    // This is the peer of the owned VPN core, not the route of every
    // connection made by an application on this machine.
    Transport(u32, IpAddr, u16),
}
#[derive(Clone, Default)]
pub struct Observer(Arc<Mutex<(Network,Option<Routes>)>>);
impl Observer {
    pub fn set(&self, network: Network) {
        self.attach(network,None)
    }
    pub(crate) fn attach(&self,network:Network,routes:Option<Routes>){
        if let Ok(mut mode) = self.0.lock() {
            *mode = (network,routes);
        }
    }
    pub(crate) fn current(&self) -> Network {
        self.0.lock().map(|value| value.0).unwrap_or_default()
    }
}
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Flow {
    pid: u32,
    local: IpAddr,
    port: u16,
    peer: IpAddr,
    remote: u16,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapPoint {
    pub x: f32,
    pub y: f32,
    pub name: String,
    // physical source, unconfirmed, matching VPN transport
    pub counts: [usize; 3],
    pub moving: [bool; 3],
}
impl MapPoint {
    pub fn label(&self) -> String {
        let n = self.counts.iter().sum::<usize>();
        let mut text = format!("{} · TCP {n}", self.name);
        for (i, key) in ["напрямую", "не подтверждено", "через VPN"]
            .into_iter()
            .enumerate()
        {
            if self.counts[i] > 0 {
                text.push_str(&format!("  ·  {key} {}", self.counts[i]))
            }
        }
        text
    }
}
fn classify(flow: &Flow, network: Network, sources: &HashSet<IpAddr>) -> usize {
    match network {
        Network::Transport(pid, host, port)
            if (pid, host, port) == (flow.pid, flow.peer.to_canonical(), flow.remote) =>
        {
            2
        }
        Network::Idle if sources.contains(&flow.local.to_canonical()) => 0,
        _ => 1,
    }
}
fn physical_ips() -> HashSet<IpAddr> {
    let uplink = uplinks();
    let mut list = HashMap::<IpAddr, Option<u32>>::new();
    let mut table = ptr::null_mut();
    // SAFETY: IP Helper supplies a variable-length, DWORD-counted array
    // and the address family selects the active field of SOCKADDR_INET.
    unsafe {
        if GetUnicastIpAddressTable(AF_UNSPEC, &mut table) != 0 || table.is_null() {
            return HashSet::new();
        }
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
            (*table).NumEntries as usize,
        );
        for row in rows {
            let address = match row.Address.si_family {
                AF_INET => IpAddr::V4(Ipv4Addr::from(
                    row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes(),
                )),
                AF_INET6 => {
                    IpAddr::V6(Ipv6Addr::from(row.Address.Ipv6.sin6_addr.u.Byte)).to_canonical()
                }
                _ => continue,
            };
            let index = row.InterfaceIndex;
            list.entry(address)
                .and_modify(|previous| {
                    if *previous != Some(index) {
                        *previous = None
                    }
                })
                .or_insert(Some(index));
        }
        FreeMibTable(table.cast());
    }
    list.into_iter()
        .filter_map(|(addr, id)| {
            if addr.is_loopback() || addr.is_unspecified() {
                return None;
            }
            id.filter(|n| uplink.iter().any(|(i, _)| i == n))
                .map(|_| addr)
        })
        .collect()
}
type FlowCounters = HashMap<Flow, (u64, u64)>;
fn advanced(old: Option<&(u64, u64)>, new: (u64, u64)) -> bool {
    old.is_some_and(|p| p.0 <= new.0 && p.1 <= new.1 && *p != new)
}
/// Read existing per-row counters only. A missing or reset counter never
/// causes animation. In particular this sampler never enables tracking.
pub(crate) fn endpoint_bytes(
    pid: u32,
    local: std::net::SocketAddr,
    peer: std::net::SocketAddr,
) -> Option<(u64, u64)> {
    // Do not collapse a scoped IPv6 address to a different interface.
    if [local, peer]
        .into_iter()
        .any(|a| matches!(a,std::net::SocketAddr::V6(s) if s.scope_id()!=0))
    {
        return None;
    }
    flow_bytes(&Flow {
        pid,
        local: local.ip(),
        port: local.port(),
        peer: peer.ip(),
        remote: peer.port(),
    })
}
fn flow_bytes(flow: &Flow) -> Option<(u64, u64)> {
    let mut flag = TCP_ESTATS_DATA_RW_v0::default();
    let mut data = TCP_ESTATS_DATA_ROD_v0::default();
    let rw = (&raw mut flag).cast();
    let rod = (&raw mut data).cast();
    let rw_len = size_of_val(&flag) as u32;
    let rod_len = size_of_val(&data) as u32;
    let local = flow.port.to_be().into();
    let remote = flow.remote.to_be().into();
    // SAFETY: matching table family and v0 parameter sizes. The row and
    // both output structs are initialized and valid throughout each call.
    let status = unsafe {
        match (flow.local, flow.peer) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                let row = MIB_TCPROW_LH {
                    Anonymous: MIB_TCPROW_LH_0 {
                        State: MIB_TCP_STATE_ESTAB,
                    },
                    dwLocalAddr: u32::from_ne_bytes(a.octets()),
                    dwRemoteAddr: u32::from_ne_bytes(b.octets()),
                    dwLocalPort: local,
                    dwRemotePort: remote,
                };
                GetPerTcpConnectionEStats(
                    &row,
                    TcpConnectionEstatsData,
                    rw,
                    0,
                    rw_len,
                    ptr::null_mut(),
                    0,
                    0,
                    rod,
                    0,
                    rod_len,
                )
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                let addr = |ip: Ipv6Addr| IN6_ADDR {
                    u: IN6_ADDR_0 { Byte: ip.octets() },
                };
                let row = MIB_TCP6ROW {
                    State: MIB_TCP_STATE_ESTAB,
                    LocalAddr: addr(a),
                    RemoteAddr: addr(b),
                    dwLocalPort: local,
                    dwRemotePort: remote,
                    dwLocalScopeId: 0,
                    dwRemoteScopeId: 0,
                };
                GetPerTcp6ConnectionEStats(
                    &row,
                    TcpConnectionEstatsData,
                    rw,
                    0,
                    rw_len,
                    ptr::null_mut(),
                    0,
                    0,
                    rod,
                    0,
                    rod_len,
                )
            }
            _ => return None,
        }
    };
    (status == 0 && flag.EnableCollection).then_some((data.DataBytesIn, data.DataBytesOut))
}

struct CountryIndex {
    countries: Vec<(f32, f32, String)>,
    ranges: Vec<u8>,
    v4_end: usize,
}

impl CountryIndex {
    fn load() -> Option<Self> {
        let mut reader = GzDecoder::new(&include_bytes!("../data/countries.gz")[..]);
        let mut header = [0; 9];
        reader.read_exact(&mut header).ok()?;
        let v4_end = u32::from_le_bytes(header[..4].try_into().ok()?) as usize * 5;
        let len = v4_end + u32::from_le_bytes(header[4..8].try_into().ok()?) as usize * 17;
        if len > 64 * 1024 * 1024 {
            return None;
        }
        let names: HashMap<_, _> = include_str!("../data/names.txt")
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|line| {
                let mut cols = line.split('|');
                Some((cols.next()?, cols.next()?))
            })
            .collect();
        let mut countries = Vec::new();
        for _ in 0..header[8] {
            let mut row = [0; 6];
            reader.read_exact(&mut row).ok()?;
            let code = std::str::from_utf8(&row[..2]).ok()?;
            let lat = i16::from_le_bytes([row[2], row[3]]) as f32 / 100.;
            let lon = i16::from_le_bytes([row[4], row[5]]) as f32 / 100.;
            countries.push((
                14. + (lon + 179.) * 2.15,
                10. + (89. - lat) * 2.,
                names.get(code).copied().unwrap_or(code).to_owned(),
            ));
        }
        let mut ranges = Vec::with_capacity(len);
        reader.take(len as u64 + 1).read_to_end(&mut ranges).ok()?;
        (ranges.len() == len).then_some(Self {
            countries,
            ranges,
            v4_end,
        })
    }

    fn lookup(&self, mut addr: &[u8]) -> Option<usize> {
        if addr.len() == 16 && addr[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255] {
            addr = &addr[12..];
        }
        // Same private/reserved ranges as Services/HomeCountryIndex.cs in 402.
        let table = match addr {
            [0 | 10 | 127 | 224..=255, ..] if addr.len() == 4 => return None,
            [100, 64..=127, _, _]
            | [169, 254, _, _]
            | [172, 16..=31, _, _]
            | [192, 168, _, _]
            | [192, 0, 0 | 2, _]
            | [198, 18 | 19, _, _]
            | [198, 51, 100, _]
            | [203, 0, 113, _] => return None,
            [_, _, _, _] => &self.ranges[..self.v4_end],
            [0x20, 1, 0x0d, 0xb8, ..] => return None,
            [0x20..=0x3f, ..] if addr.len() == 16 => &self.ranges[self.v4_end..],
            _ => return None,
        };
        // Each record is a network-order inclusive range start and a one-based
        // country ID (0 means unknown). Find the last start <= addr.
        let stride = addr.len() + 1;
        let (mut lo, mut hi) = (0, table.len() / stride);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let offset = mid * stride;
            if &table[offset..offset + addr.len()] <= addr {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let id = table[(lo * stride).checked_sub(1)?] as usize;
        id.checked_sub(1).filter(|&i| i < self.countries.len())
    }

    fn points(&self, network: Network, previous: &mut FlowCounters, routes:Option<&Routes>, live:&mut routes::Live) -> Vec<MapPoint> {
        let mut totals: HashMap<usize, MapPoint> = HashMap::new();
        let mut next_live=live.begin(routes);
        let sample=routes.map(Routes::snapshot);
        let physical = if network == Network::Idle || sample.is_some() {
            physical_ips()
        } else {
            HashSet::new()
        };
        let mut next = FlowCounters::new();
        let mut allowance = 512usize;
        for family in [AF_INET, AF_INET6] {
            for_each_peer(family, |flow| {
                let (peer,class)=sample.as_ref().and_then(|s|next_live.route(live,flow,s,&physical))
                    .unwrap_or_else(||(flow.peer,classify(&flow,network,&physical)));
                let id = match peer {
                    IpAddr::V4(peer) => self.lookup(&peer.octets()),
                    IpAddr::V6(peer) => self.lookup(&peer.octets()),
                };
                let Some(i) = id else { return };

                let dest = totals.entry(i).or_insert_with(|| {
                    let (x, y, name) = self.countries[i].clone();
                    MapPoint {
                        x,
                        y,
                        name,
                        ..Default::default()
                    }
                });
                dest.counts[class] += 1;
                if allowance > 0 {
                    allowance -= 1;
                    if let Some(total) = flow_bytes(&flow) {
                        dest.moving[class] |= advanced(previous.get(&flow), total);
                        next.insert(flow, total);
                    }
                }
            });
        }
        *live=next_live;
        *previous = next;
        let mut points = totals.into_values().collect::<Vec<_>>();
        points.sort_by(|a, b| {
            (
                a.counts[2] == 0,
                std::cmp::Reverse(a.counts.iter().sum::<usize>()),
                &a.name,
            )
                .cmp(&(
                    b.counts[2] == 0,
                    std::cmp::Reverse(b.counts.iter().sum::<usize>()),
                    &b.name,
                ))
        });
        points
    }
}
fn for_each_peer(family: u16, mut visit: impl FnMut(Flow)) {
    // Both OWNER_PID tables have a DWORD count and DWORD-aligned records.
    // Connections can appear between calls, so allow the table to grow.
    let mut buffer = vec![0u32; 1024];
    for _ in 0..4 {
        let mut bytes = size_of_val(buffer.as_slice()) as u32;
        // SAFETY: bytes describes the entire initialized output buffer.
        let status = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast(),
                &mut bytes,
                0,
                family.into(),
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER && bytes > 0 && bytes <= 64 * 1024 * 1024 {
            buffer.resize((bytes as usize).div_ceil(4), 0);
            continue;
        }
        if status != 0 {
            return;
        }
        let count = buffer[0] as usize;
        let established = MIB_TCP_STATE_ESTAB as u32;
        let rows = &buffer[1..];
        if family == AF_INET {
            for words in rows
                .chunks_exact(size_of::<MIB_TCPROW_OWNER_PID>() / 4)
                .take(count)
            {
                // SAFETY: each complete chunk has the exact C row size, and
                // the row contains only DWORDs. Windows stores IPv4 in network order.
                let row = unsafe {
                    words
                        .as_ptr()
                        .cast::<MIB_TCPROW_OWNER_PID>()
                        .read_unaligned()
                };
                if row.dwState == established {
                    visit(Flow {
                        pid: row.dwOwningPid,
                        port: u16::from_be(row.dwLocalPort as u16),
                        remote: u16::from_be(row.dwRemotePort as u16),
                        local: IpAddr::from(row.dwLocalAddr.to_ne_bytes()),
                        peer: IpAddr::from(row.dwRemoteAddr.to_ne_bytes()),
                    });
                }
            }
        } else {
            for words in rows
                .chunks_exact(size_of::<MIB_TCP6ROW_OWNER_PID>() / 4)
                .take(count)
            {
                // SAFETY: complete IPv6 OWNER_PID row with only integer/byte fields.
                let row = unsafe {
                    words
                        .as_ptr()
                        .cast::<MIB_TCP6ROW_OWNER_PID>()
                        .read_unaligned()
                };
                if row.dwState == established {
                    visit(Flow {
                        pid: row.dwOwningPid,
                        port: u16::from_be(row.dwLocalPort as u16),
                        remote: u16::from_be(row.dwRemotePort as u16),
                        local: IpAddr::from(row.ucLocalAddr),
                        peer: IpAddr::from(row.ucRemoteAddr),
                    });
                }
            }
        }
        return;
    }
}

type Counters = HashMap<u64, (u64, u64)>;

/// Active physical interfaces only. VPN and loopback interfaces must never
/// enter the WinDivert filter or the adapter settings picker.
pub fn uplinks() -> Vec<(u32, String)> {
    adapters(false)
}
#[cfg(not(test))]
pub fn warp_active() -> bool {
    !adapters(true).is_empty()
}
fn adapters(warp_only: bool) -> Vec<(u32, String)> {
    let mut result = vec![];
    let mut table = ptr::null_mut();
    // SAFETY: IP Helper supplies NumEntries initialized rows until FreeMibTable.
    unsafe {
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return result;
        }
        for row in std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        ) {
            let flags = row.InterfaceAndOperStatusFlags._bitfield as u32;
            if row.OperStatus != IfOperStatusUp
                || flags & NIIF_FILTER_INTERFACE != 0
                || (!warp_only
                    && (flags & NIIF_HARDWARE_INTERFACE == 0
                        || matches!(row.Type, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL)))
            {
                continue;
            }
            let end = row
                .Alias
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(row.Alias.len());
            let alias = String::from_utf16_lossy(&row.Alias[..end]);
            if !warp_only
                || alias
                    .to_ascii_lowercase()
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|name| name == "warp")
            {
                result.push((row.InterfaceIndex, alias));
            }
        }
        FreeMibTable(table.cast());
    }
    result.sort();
    result
}
fn counters() -> Counters {
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    let mut physical = Counters::new();
    let mut virtual_only = Counters::new();
    // SAFETY: successful GetIfTable2 allocates a table with NumEntries rows.
    // Iterate in place, copy integers only and free once with FreeMibTable.
    unsafe {
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return physical;
        }
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        for row in rows {
            let flags = row.InterfaceAndOperStatusFlags._bitfield as u32;
            if row.OperStatus != IfOperStatusUp
                || flags & NIIF_FILTER_INTERFACE != 0
                || matches!(row.Type, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL)
            {
                continue;
            }
            let target = if flags & NIIF_HARDWARE_INTERFACE != 0 {
                &mut physical
            } else {
                &mut virtual_only
            };
            target.insert(row.InterfaceLuid.Value, (row.InOctets, row.OutOctets));
        }
        FreeMibTable(table.cast());
    }
    if physical.is_empty() {
        virtual_only
    } else {
        physical
    }
}

fn rates(prev: &Counters, now: &Counters, elapsed: Duration) -> (f64, f64) {
    let mut rx = 0.;
    let mut tx = 0.;
    for (id, &(received, sent)) in now {
        if let Some(&(old_rx, old_tx)) = prev.get(id) {
            rx += received.saturating_sub(old_rx) as f64;
            tx += sent.saturating_sub(old_tx) as f64;
        }
    }
    let factor = 8. / 1_000_000. / elapsed.as_secs_f64().max(0.001);
    (rx * factor, tx * factor)
}

pub fn start(observer: Observer) -> Receiver<Sample> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let index = CountryIndex::load();
        let mut last = (Instant::now(), Counters::new());
        let mut previous = FlowCounters::new();
        let mut live=routes::Live::default();
        loop {
            let now = (Instant::now(), counters());
            let (down, up) = rates(&last.1, &now.1, now.0.duration_since(last.0));
            last = now;
            let (network,routes)=observer.0.lock().map(|x|x.clone()).unwrap_or_default();
            let mut points = index
                .as_ref()
                .map(|idx| idx.points(network, &mut previous,routes.as_ref(),&mut live))
                .unwrap_or_default();
            if observer.current() != network {
                previous.clear();
                points.clear();
            }
            if let Err(TrySendError::Disconnected(_)) = sender.try_send(Sample { down, up, points })
            {
                break;
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_index_and_reserved_ranges() {
        let index = CountryIndex::load().expect("402 country database");
        assert!(index.countries.len() > 200);
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.3.8",
            "100.80.0.1",
            "203.0.113.1",
        ] {
            assert_eq!(
                index.lookup(&ip.parse::<std::net::Ipv4Addr>().unwrap().octets()),
                None
            );
        }
        let v6 = |ip: &str| ip.parse::<std::net::Ipv6Addr>().unwrap().octets();
        assert_eq!(index.lookup(&v6("2001:db8::1")), None);
        assert_eq!(index.lookup(&v6("::ffff:10.0.0.1")), None);
        let dns = index.lookup(&[8, 8, 8, 8]).unwrap();
        assert_eq!(index.lookup(&v6("::ffff:8.8.8.8")), Some(dns));
        assert!(index.lookup(&v6("2001:4860:4860::8888")).is_some());
        let (x, y, name) = &index.countries[dns];
        assert!((0.0..800.0).contains(x) && (0.0..334.0).contains(y) && !name.is_empty());
    }

    #[test]
    fn map_only_labels_observed_connections() {
        let flow = Flow {
            local: "192.168.10.8".parse().unwrap(),
            peer: "192.0.2.6".parse().unwrap(),
            pid: 400,
            port: 3322,
            remote: 443,
        };
        let sources = HashSet::from([flow.local]);
        assert_eq!(classify(&flow, Network::Idle, &sources), 0);
        assert_eq!(classify(&flow, Network::Idle, &HashSet::new()), 1);
        assert_eq!(classify(&flow, Network::Unconfirmed, &sources), 1);
        assert_eq!(
            classify(&flow, Network::Transport(400, flow.peer, 443), &sources),
            2
        );
        for other in [
            Network::Transport(401, flow.peer, 443),
            Network::Transport(400, flow.local, 443),
            Network::Transport(400, flow.peer, 80),
        ] {
            assert_eq!(classify(&flow, other, &sources), 1);
        }
        assert!(!advanced(None, (11, 4)));
        assert!(!advanced(Some(&(4, 5)), (11, 4)));
        assert!(advanced(Some(&(4, 5)), (4, 6)));
    }
    #[test]
    fn rates_ignore_resets_and_new_adapters() {
        let old = Counters::from([(1, (100, 200)), (2, (800, 900))]);
        let new = Counters::from([
            (1, (250_100, 500_200)),
            (2, (0, 5)),
            (3, (900_000, 900_000)),
        ]);
        assert_eq!(rates(&old, &new, Duration::from_secs(2)), (1., 2.));
    }
}
