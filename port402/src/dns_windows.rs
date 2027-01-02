//! Windows interface DNS settings. The caller deliberately binds writes to the
//! verified interface GUID; indices and friendly names can be recycled.
use super::{Res, traffic};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use windows_sys::{
    Win32::{
        Foundation::ERROR_BUFFER_OVERFLOW,
        NetworkManagement::{IpHelper::*, Ndis::NET_LUID_LH},
        Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6},
    },
    core::GUID,
};
const UNREADABLE: &str = "Не удалось безопасно прочитать параметры DNS адаптера";
const UNSUPPORTED: &str =
    "На этом адаптере заданы дополнительные правила DNS. Проверьте их в Windows";
const GONE: &str = "Сетевой адаптер изменился. Обновите список";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Property {
    index: u32,
    flags: u64,
    template: String,
}
#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Family {
    // Empty means automatic (DHCP/RA), independently for each family.
    pub fixed: Vec<IpAddr>,
    pub properties: Vec<Property>,
    pub profile: bool,
}
impl Family {
    pub fn encrypted(&self) -> bool {
        self.properties.iter().any(|p| p.flags & 3 != 0)
    }
    pub fn validate(&self, v6: bool) -> Res<()> {
        if self.fixed.len() > 16
            || self.properties.len() > self.fixed.len()
            || self
                .fixed
                .iter()
                .any(|ip| ip.is_ipv6() != v6 || ip.is_unspecified() || ip.is_multicast())
        {
            return Err(UNSUPPORTED.into());
        }
        let mut last = None;
        for p in &self.properties {
            if p.index as usize >= self.fixed.len()
                || last.is_some_and(|v| v >= p.index)
                || p.flags & !31 != 0
                || p.flags & 3 == 3
                || (p.flags & 2 != 0 && p.template.is_empty())
                || p.template.len() > 4096
                || p.template
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace())
                || (!p.template.is_empty()
                    && !url::Url::parse(&p.template).is_ok_and(|v| {
                        v.scheme() == "https"
                            && v.has_host()
                            && v.username().is_empty()
                            && v.password().is_none()
                            && v.fragment().is_none()
                    }))
            {
                return Err(UNSUPPORTED.into());
            }
            last = Some(p.index);
        }
        Ok(())
    }
}
pub fn id(index: u32) -> Res<(String, GUID)> {
    if index == 0 || !traffic::uplinks().iter().any(|a| a.0 == index) {
        return Err(GONE.into());
    }
    let mut luid = NET_LUID_LH::default();
    let mut guid = GUID::default();
    // SAFETY: IP Helper fills the two caller-owned outputs in order.
    unsafe {
        if ConvertInterfaceIndexToLuid(index, &mut luid) != 0
            || ConvertInterfaceLuidToGuid(&luid, &mut guid) != 0
        {
            return Err(GONE.into());
        }
    }
    let b = guid.data4;
    Ok((
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            guid.data1, guid.data2, guid.data3, b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
        ),
        guid,
    ))
}
// SAFETY: only called on NUL-terminated strings retained by the getter.
unsafe fn copy(value: *const u16) -> Res<String> {
    if value.is_null() {
        return Ok(String::new());
    }
    for n in 0..=4096 {
        unsafe {
            if *value.add(n) == 0 {
                return String::from_utf16(std::slice::from_raw_parts(value, n))
                    .map_err(|_| UNREADABLE.to_owned());
            }
        }
    }
    Err(UNSUPPORTED.into())
}
pub fn family(guid: GUID, v6: bool) -> Res<Family> {
    let mut raw = DNS_INTERFACE_SETTINGS3 {
        Version: DNS_INTERFACE_SETTINGS_VERSION3,
        Flags: if v6 { DNS_SETTING_IPV6 as u64 } else { 0 },
        ..Default::default()
    };
    let ptr = std::ptr::addr_of_mut!(raw).cast::<DNS_INTERFACE_SETTINGS>();
    // SAFETY: the Version field selects the larger v3 struct, which starts
    // with DNS_INTERFACE_SETTINGS. Free all fields after copying, even on error.
    unsafe {
        let error = GetInterfaceDnsSettings(guid, ptr);
        if error != 0 {
            return Err(format!("Windows не вернула настройки DNS ({error})"));
        }
        let result = (|| -> Res<Family> {
            let mut family = Family {
                profile: !copy(raw.ProfileNameServer)?.trim().is_empty()
                    || raw.cProfileServerProperties > 0,
                ..Default::default()
            };
            for part in copy(raw.NameServer)?
                .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                .filter(|v| !v.is_empty())
            {
                family.fixed.push(part.parse().map_err(|_| UNSUPPORTED)?);
            }
            if raw.cServerProperties as usize > family.fixed.len() || raw.cServerProperties > 16 {
                return Err(UNSUPPORTED.into());
            }
            for i in 0..raw.cServerProperties as usize {
                if raw.ServerProperties.is_null() {
                    return Err(UNREADABLE.into());
                }
                let p = &*raw.ServerProperties.add(i);
                if p.Version != DNS_SERVER_PROPERTY_VERSION1 || p.Type != DnsServerDohProperty {
                    return Err(UNSUPPORTED.into());
                }
                let d = p.Property.DohSettings.as_ref().ok_or(UNREADABLE)?;
                let template = copy(d.Template)?;
                if d.Flags != 0 || !template.is_empty() {
                    family.properties.push(Property {
                        index: p.ServerIndex,
                        flags: d.Flags,
                        template,
                    })
                }
            }
            family.properties.sort_by_key(|p| p.index);
            family.validate(v6)?;
            Ok(family)
        })();
        FreeInterfaceDnsSettings(ptr);
        result
    }
}
pub fn effective(index: u32) -> Res<(Vec<Ipv4Addr>, Vec<Ipv6Addr>)> {
    // The static configuration is empty for DHCP. Retrieve the actual server
    // addresses independently and never write them back as static values.
    let flags = GAA_FLAG_SKIP_UNICAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_FRIENDLY_NAME;
    let mut size = 16384u32;
    for _ in 0..3 {
        if size == 0 || size > 4 * 1024 * 1024 {
            return Err(UNREADABLE.into());
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        let mut row = data.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: the aligned buffer owns this linked list. The successful
        // Win32 call supplies valid pointers only for the life of data.
        unsafe {
            let rc = GetAdaptersAddresses(AF_UNSPEC as _, flags, std::ptr::null(), row, &mut size);
            if rc == ERROR_BUFFER_OVERFLOW {
                continue;
            }
            if rc != 0 {
                return Err(UNREADABLE.into());
            }
            while let Some(a) = row.as_ref() {
                if a.Anonymous1.Anonymous.IfIndex == index {
                    let mut v4 = vec![];
                    let mut v6 = vec![];
                    let mut entry = a.FirstDnsServerAddress;
                    while let Some(d) = entry.as_ref() {
                        let addr = d.Address.lpSockaddr;
                        let size = d.Address.iSockaddrLength;
                        if !addr.is_null() && size >= 2 {
                            match (*addr).sa_family {
                                AF_INET if size >= size_of::<SOCKADDR_IN>() as i32 => {
                                    v4.push(Ipv4Addr::from(
                                        (*addr.cast::<SOCKADDR_IN>())
                                            .sin_addr
                                            .S_un
                                            .S_addr
                                            .to_ne_bytes(),
                                    ))
                                }
                                AF_INET6 if size >= size_of::<SOCKADDR_IN6>() as i32 => v6.push(
                                    Ipv6Addr::from((*addr.cast::<SOCKADDR_IN6>()).sin6_addr.u.Byte),
                                ),
                                _ => {}
                            }
                        }
                        entry = d.Next;
                    }
                    return Ok((v4, v6));
                }
                row = a.Next;
            }
        }
        return Err(GONE.into());
    }
    Err(UNREADABLE.into())
}

impl Family {
    pub fn from_settings(fixed: Vec<IpAddr>, template: &str) -> Self {
        let properties = if template.is_empty() {
            vec![]
        } else {
            (0..fixed.len() as u32)
                .map(|index| Property {
                    index,
                    flags: DNS_DOH_SERVER_SETTINGS_ENABLE as _,
                    template: template.to_owned(),
                })
                .collect()
        };
        Self {
            fixed,
            properties,
            profile: false,
        }
    }
}
/// Keep every pointer valid for exactly one synchronous API call. The same
/// builder is exercised by guest tests with a recording, read-only consumer.
fn with_settings<T>(
    f: &Family,
    v6: bool,
    use_settings: impl FnOnce(&DNS_INTERFACE_SETTINGS3) -> T,
) -> Res<T> {
    if f.profile {
        return Err(UNSUPPORTED.into());
    }
    f.validate(v6)?;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut list = wide(
        &f.fixed
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(","),
    );
    let mut names = f
        .properties
        .iter()
        .map(|p| wide(&p.template))
        .collect::<Vec<_>>();
    let mut settings = f
        .properties
        .iter()
        .zip(names.iter_mut())
        .map(|(p, name)| DNS_DOH_SERVER_SETTINGS {
            Template: if p.template.is_empty() {
                std::ptr::null_mut()
            } else {
                name.as_mut_ptr()
            },
            Flags: p.flags,
        })
        .collect::<Vec<_>>();
    let mut properties = f
        .properties
        .iter()
        .zip(settings.iter_mut())
        .map(|(p, item)| DNS_SERVER_PROPERTY {
            Version: DNS_SERVER_PROPERTY_VERSION1,
            ServerIndex: p.index,
            Type: DnsServerDohProperty,
            Property: DNS_SERVER_PROPERTY_TYPES { DohSettings: item },
        })
        .collect::<Vec<_>>();
    let flags = DNS_SETTING_NAMESERVER
        | if v6 { DNS_SETTING_IPV6 } else { 0 }
        | if f.fixed.is_empty() {
            0
        } else {
            DNS_SETTING_DOH
        };
    let raw = DNS_INTERFACE_SETTINGS3 {
        Version: DNS_INTERFACE_SETTINGS_VERSION3,
        Flags: flags as _,
        NameServer: list.as_mut_ptr(),
        cServerProperties: properties.len() as _,
        ServerProperties: if properties.is_empty() {
            std::ptr::null_mut()
        } else {
            properties.as_mut_ptr()
        },
        ..Default::default()
    };
    Ok(use_settings(&raw))
}
pub(super) fn set(
    index: u32,
    expected_id: &str,
    v6: bool,
    expected: &Family,
    next: &Family,
) -> Res<()> {
    if crate::updates::isolated_guest() {
        return Err("Проверка DNS работает без записи в Windows".into());
    }
    if !crate::tunnel::admin() {
        return Err("Для смены DNS нужны права администратора".into());
    }
    let (key, guid) = id(index)?;
    if key != expected_id || family(guid, v6)? != *expected {
        return Err(GONE.into());
    }
    let rc = with_settings(next, v6, |raw| {
        // SAFETY: v3 starts with the v1 fields. All data buffers are live for
        // this call; only the selected adapter/family and DNS fields are set.
        unsafe { SetInterfaceDnsSettings(guid, std::ptr::from_ref(raw).cast()) }
    })?;
    if rc != 0 {
        return Err(format!(
            "Windows отклонила DNS для IPv{} (код {rc})",
            if v6 { 6 } else { 4 }
        ));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_per_server_properties() {
        let template = "https://dns.google/dns-query";
        let f = Family::from_settings(
            ["2001:4860:4860::8888", "2001:4860:4860::8844"]
                .map(|v| v.parse().unwrap())
                .to_vec(),
            template,
        );
        with_settings(&f, true, |r| unsafe {
            assert_eq!(
                r.Flags,
                (DNS_SETTING_NAMESERVER | DNS_SETTING_IPV6 | DNS_SETTING_DOH) as u64
            );
            assert!(r.ProfileNameServer.is_null() && r.SearchList.is_null());
            assert_eq!(
                copy(r.NameServer).unwrap(),
                "2001:4860:4860::8888,2001:4860:4860::8844"
            );
            assert_eq!(r.cServerProperties, 2);
            for i in 0..2 {
                let p = &*r.ServerProperties.add(i);
                let d = &*p.Property.DohSettings;
                assert_eq!(p.ServerIndex, i as u32);
                assert_eq!(p.Type, DnsServerDohProperty);
                assert_eq!(d.Flags, DNS_DOH_SERVER_SETTINGS_ENABLE as u64);
                assert_eq!(copy(d.Template).unwrap(), template);
            }
        })
        .unwrap();
        assert!(with_settings(&f, false, |_| ()).is_err());
        with_settings(&Family::default(), false, |r| unsafe {
            assert_eq!(r.Flags, DNS_SETTING_NAMESERVER as u64);
            assert_eq!(copy(r.NameServer).unwrap(), "");
            assert_eq!(r.cServerProperties, 0);
        })
        .unwrap();
        let mut bad = f.clone();
        bad.properties[1].index = 0;
        assert!(bad.validate(true).is_err());
        bad = f;
        bad.properties[1].template = "http://bad.test".into();
        assert!(bad.validate(true).is_err());
    }
}
