//! Addresses are local, transient UI data. Enumeration never sends requests.
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr,
};
use windows_sys::Win32::{
    Foundation::ERROR_BUFFER_OVERFLOW,
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
    },
};
#[derive(Clone, Debug, Default)]
pub(crate) struct Adapter {
    pub index: u32,
    pub name: String,
    pub sources: Vec<IpAddr>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    pub physical: bool,
    pub routes_known: bool,
}
fn address(a: SOCKET_ADDRESS) -> Option<IpAddr> {
    if a.lpSockaddr.is_null() || a.iSockaddrLength < 2 {
        return None;
    }
    // SAFETY: the OS owns these addresses inside the live adapter array.
    // Check address family and length before selecting a concrete layout.
    unsafe {
        match (*a.lpSockaddr).sa_family {
            AF_INET if a.iSockaddrLength >= size_of::<SOCKADDR_IN>() as i32 => Some(
                Ipv4Addr::from(
                    (*a.lpSockaddr.cast::<SOCKADDR_IN>())
                        .sin_addr
                        .S_un
                        .S_addr
                        .to_ne_bytes(),
                )
                .into(),
            ),
            AF_INET6 if a.iSockaddrLength >= size_of::<SOCKADDR_IN6>() as i32 => {
                Some(Ipv6Addr::from((*a.lpSockaddr.cast::<SOCKADDR_IN6>()).sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}
fn default_gateways() -> Option<Vec<(u32, IpAddr)>> {
    let mut list = ptr::null_mut();
    let mut routes = vec![];
    // SAFETY: FreeMibTable releases the snapshot once, after all copies.
    unsafe {
        if GetIpForwardTable2(AF_UNSPEC, &mut list) != 0 || list.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*list).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*list).NumEntries as usize,
        );
        for row in rows {
            if row.DestinationPrefix.PrefixLength != 0 {
                continue;
            }
            let ip: IpAddr = match row.NextHop.si_family {
                AF_INET => {
                    Ipv4Addr::from(row.NextHop.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes()).into()
                }
                AF_INET6 => Ipv6Addr::from(row.NextHop.Ipv6.sin6_addr.u.Byte).into(),
                _ => continue,
            };
            routes.push((row.InterfaceIndex, ip));
        }
        FreeMibTable(list.cast());
    }
    Some(routes)
}
pub(super) fn read() -> Option<Vec<Adapter>> {
    let up = crate::traffic::uplinks();
    let routes = default_gateways();
    let flags = GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_ANYCAST;
    let mut length = 16384u32;
    for _ in 0..4 {
        if length == 0 || length > 8 * 1024 * 1024 {
            return None;
        }
        let mut bytes = vec![0u64; (length as usize).div_ceil(8)];
        let mut entry = bytes.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let mut rows = vec![];
        // SAFETY: the linked lists and UTF-16 names belong to this initialized,
        // aligned allocation until the last iteration. No pointer escapes.
        unsafe {
            let rc = GetAdaptersAddresses(AF_UNSPEC as _, flags, ptr::null(), entry, &mut length);
            if rc == ERROR_BUFFER_OVERFLOW {
                continue;
            }
            if rc != 0 {
                return None;
            }
            while let Some(a) = entry.as_ref() {
                entry = a.Next;
                if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                    continue;
                }
                let index = a.Anonymous1.Anonymous.IfIndex;
                let physical = up.iter().any(|(i, _)| *i == index);
                let mut n = 0usize;
                if !a.FriendlyName.is_null() {
                    while n < 256 && *a.FriendlyName.add(n) != 0 {
                        n += 1;
                    }
                }
                let name = if n == 0 {
                    format!("Интерфейс {index}")
                } else {
                    String::from_utf16_lossy(std::slice::from_raw_parts(a.FriendlyName, n))
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect()
                };
                let mut info = Adapter {
                    index,
                    name,
                    physical,
                    routes_known: routes.is_some(),
                    ..Adapter::default()
                };
                let mut uni = a.FirstUnicastAddress;
                while let Some(u) = uni.as_ref() {
                    if let Some(ip) = address(u.Address) {
                        info.sources.push(ip.to_canonical())
                    }
                    uni = u.Next;
                }
                let mut dns = a.FirstDnsServerAddress;
                while let Some(d) = dns.as_ref() {
                    if let Some(ip) = address(d.Address) {
                        info.dns.push(ip)
                    }
                    dns = d.Next;
                }
                for &(i, ip) in routes.iter().flatten() {
                    if i != 0
                        && i == if ip.is_ipv4() { index } else { a.Ipv6IfIndex }
                        && !info.gateways.contains(&ip)
                    {
                        info.gateways.push(ip)
                    }
                }
                rows.push(info)
            }
        }
        rows.sort_by_key(|r| (r.gateways.is_empty(), !r.physical, r.index));
        return Some(rows);
    }
    None
}
