//! Local socket tables. The ordinary consumers receive only port numbers
//! and counts. The VPN can match its own confirmed server against a local cache.
#[path = "monitor_adapters.rs"]
mod adapters;
#[path = "monitor.rs"]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod monitor;
use std::{
    cmp::Reverse,
    collections::HashMap,
    mem::{size_of, size_of_val},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, INVALID_HANDLE_VALUE},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_ESTAB, MIB_TCP6ROW_OWNER_PID,
        MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
        UDP_TABLE_OWNER_PID,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

type Counts = HashMap<u32, (usize, usize)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub(super) struct Endpoint {
    pid: u32,
    local: SocketAddr,
    peer: Option<SocketAddr>,
    state: u32,
}
impl Endpoint {
    fn established(&self) -> bool {
        self.state == MIB_TCP_STATE_ESTAB as u32
            && self
                .peer
                .is_some_and(|p| !p.ip().to_canonical().is_unspecified())
    }
    fn loopback(&self) -> bool {
        self.peer
            .is_some_and(|p| p.ip().to_canonical().is_loopback())
    }
}
/// Accept only one distinct, established peer of the owned Xray process.
/// No resolver call, addresses from other processes or arbitrary first socket.
pub(crate) fn verified_peer(
    pid: u32,
    port: u16,
    expected: &[std::net::IpAddr],
) -> Option<std::net::IpAddr> {
    if expected.is_empty() || pid == 0 || port == 0 {
        return None;
    }
    let mut peers = std::collections::BTreeSet::new();
    for family in [AF_INET, AF_INET6] {
        if !endpoints(family, false, |row| {
            if row.pid == pid
                && row.established()
                && !row.loopback()
                && let Some(remote) = row.peer
                && remote.port() == port
                && expected.contains(&remote.ip().to_canonical())
            {
                peers.insert(remote.ip().to_canonical());
            }
        }) {
            return None;
        }
    }
    (peers.len() == 1).then(|| peers.pop_first()).flatten()
}
/// Keep the same contract for game recording, VPN review and connection counts.
pub(crate) fn table(
    family: u16,
    udp: bool,
    mut row: impl FnMut(u32, u16, Option<(u16, bool)>),
) -> bool {
    endpoints(family, udp, |entry| {
        if udp || entry.established() {
            row(
                entry.pid,
                entry.local.port(),
                entry.peer.map(|remote| (remote.port(), entry.loopback())),
            )
        }
    })
}
fn endpoints(family: u16, udp: bool, mut visit: impl FnMut(Endpoint)) -> bool {
    let port = |n: u32| u16::from_be(n as u16);
    let v4 = |ip: u32, n: u32| SocketAddr::new(Ipv4Addr::from(ip.to_ne_bytes()).into(), port(n));
    let v6 = |ip: [u8; 16], n: u32, scope: u32| {
        SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(ip), port(n), 0, scope))
    };
    let mut buffer = vec![0u32; 4096];
    for _ in 0..4 {
        let mut bytes = size_of_val(buffer.as_slice()) as u32;
        // SAFETY: the initialized DWORD buffer covers the supplied byte count.
        let result = unsafe {
            if udp {
                GetExtendedUdpTable(
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                    0,
                    family.into(),
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            } else {
                GetExtendedTcpTable(
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                    0,
                    family.into(),
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                )
            }
        };
        if result == ERROR_INSUFFICIENT_BUFFER && (1..=64 * 1024 * 1024).contains(&bytes) {
            // The socket count can change between the sizing and data calls.
            buffer.resize((bytes as usize).div_ceil(4), 0);
            continue;
        }
        if result != 0 || bytes < 4 || bytes as usize > size_of_val(buffer.as_slice()) {
            return false;
        }
        let stride = match (udp, family == AF_INET) {
            (false, true) => size_of::<MIB_TCPROW_OWNER_PID>(),
            (false, false) => size_of::<MIB_TCP6ROW_OWNER_PID>(),
            (true, true) => size_of::<MIB_UDPROW_OWNER_PID>(),
            (true, false) => size_of::<MIB_UDP6ROW_OWNER_PID>(),
        };
        if buffer[0] as usize > (bytes as usize - 4) / stride {
            return false;
        }
        // Each table begins with a DWORD count. Both row structures consist
        // exclusively of DWORDs and byte arrays, with DWORD alignment.
        for words in buffer[1..]
            .chunks_exact(stride / 4)
            .take(buffer[0] as usize)
        {
            // SAFETY: stride, count and the matching OWNER_PID structures
            // were checked above. A UDP row has no remote endpoint.
            let entry = unsafe {
                match (udp, family == AF_INET) {
                    (true, true) => {
                        let r = words
                            .as_ptr()
                            .cast::<MIB_UDPROW_OWNER_PID>()
                            .read_unaligned();
                        Endpoint {
                            pid: r.dwOwningPid,
                            local: v4(r.dwLocalAddr, r.dwLocalPort),
                            peer: None,
                            state: 0,
                        }
                    }
                    (true, false) => {
                        let r = words
                            .as_ptr()
                            .cast::<MIB_UDP6ROW_OWNER_PID>()
                            .read_unaligned();
                        Endpoint {
                            pid: r.dwOwningPid,
                            local: v6(r.ucLocalAddr, r.dwLocalPort, r.dwLocalScopeId),
                            peer: None,
                            state: 0,
                        }
                    }
                    (false, true) => {
                        let r = words
                            .as_ptr()
                            .cast::<MIB_TCPROW_OWNER_PID>()
                            .read_unaligned();
                        Endpoint {
                            pid: r.dwOwningPid,
                            local: v4(r.dwLocalAddr, r.dwLocalPort),
                            peer: Some(v4(r.dwRemoteAddr, r.dwRemotePort)),
                            state: r.dwState,
                        }
                    }
                    (false, false) => {
                        let r = words
                            .as_ptr()
                            .cast::<MIB_TCP6ROW_OWNER_PID>()
                            .read_unaligned();
                        Endpoint {
                            pid: r.dwOwningPid,
                            local: v6(r.ucLocalAddr, r.dwLocalPort, r.dwLocalScopeId),
                            peer: Some(v6(r.ucRemoteAddr, r.dwRemotePort, r.dwRemoteScopeId)),
                            state: r.dwState,
                        }
                    }
                }
            };
            if entry.pid != 0 {
                visit(entry)
            }
        }
        return true;
    }
    false
}
fn count_family(family: u16, counts: &mut Counts) {
    table(family, false, |pid, _, remote| {
        let v = counts.entry(pid).or_default();
        if matches!(remote, Some((_, true))) {
            v.1 += 1;
        } else {
            v.0 += 1;
        }
    });
}
pub(crate) fn ports(mut f: impl FnMut(u32, u16, Option<(u16, bool)>)) -> bool {
    [AF_INET, AF_INET6]
        .into_iter()
        .all(|family| table(family, false, &mut f) && table(family, true, &mut f))
}

/// (basename, non-loopback sockets, loopback sockets), busiest first.
/// A process that exits between snapshots is skipped. No paths or command
/// lines are requested, and no socket addresses leave count_family.
pub fn snapshot() -> Vec<(String, usize, usize)> {
    let mut counts = Counts::new();
    count_family(AF_INET, &mut counts);
    count_family(AF_INET6, &mut counts);
    if counts.is_empty() {
        return vec![];
    }
    let mut totals: HashMap<String, (String, usize, usize)> = HashMap::new();
    // SAFETY: the Toolhelp handle is checked, closed once, and only the
    // initialized entries returned by successful calls are inspected.
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return vec![];
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut valid = Process32FirstW(handle, &mut entry);
        while valid != 0 {
            if let Some((remote, local)) = counts.remove(&entry.th32ProcessID) {
                let raw = &entry.szExeFile;
                let end = raw.iter().position(|&x| x == 0).unwrap_or(raw.len());
                if end > 0 {
                    let name = String::from_utf16_lossy(&raw[..end]);
                    let row = totals.entry(name.to_lowercase()).or_insert((name, 0, 0));
                    row.1 += remote;
                    row.2 += local;
                }
            }
            if counts.is_empty() {
                break;
            }
            valid = Process32NextW(handle, &mut entry);
        }
        CloseHandle(handle);
    }
    let mut rows: Vec<_> = totals.into_values().collect();
    rows.sort_unstable_by(|a, b| (Reverse(a.1 + a.2), &a.0).cmp(&(Reverse(b.1 + b.2), &b.0)));
    rows
}
