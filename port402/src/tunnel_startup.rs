//! Bound startup recovery to the same controller, plan and core image.
//! No fallback to a different VPN scope, an unguarded mode or a direct route.
use super::{GuardSnapshot, Mode, Plan, Profile, Res, Uplink, Vpn};
use crate::engine::LaunchError;
use sha2::{Digest, Sha256};
use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) enum Failure {
    Tun(String),
    Dns,
    Proxy,
    Other(String),
}
impl From<String> for Failure {
    fn from(v: String) -> Self {
        Self::Other(v)
    }
}
impl From<&str> for Failure {
    fn from(v: &str) -> Self {
        Self::Other(v.to_string())
    }
}
impl From<Failure> for String {
    fn from(v: Failure) -> String {
        match v {
            Failure::Tun(s) | Failure::Other(s) => s,
            Failure::Dns => "Сервер VPN ответил, но Windows не смогла разрешить имена сайтов через VPN. Проверьте DNS через VPN.".into(),
            Failure::Proxy => "Сервер VPN не прошёл проверку HTTPS".into(),
        }
    }
}
impl From<LaunchError> for Failure {
    fn from(e: LaunchError) -> Self {
        match e {
            LaunchError::TunSetup => Self::Tun(e.into()),
            LaunchError::Other(s) => Self::Other(s),
        }
    }
}

#[derive(Default)]
struct Attempts {
    tcp: bool,
    restarted: bool,
    switched: bool,
    peer: Option<IpAddr>,
}
impl Attempts {
    fn repeat(&mut self, reason: &Failure, plan: &Plan) -> bool {
        match reason {
            Failure::Tun(_) if !plan.relay() && !self.restarted => {
                self.restarted = true;
            }
            Failure::Dns if plan.allows_tcp_dns() && !self.switched => {
                self.switched = true;
                self.restarted = false;
                self.tcp = !self.tcp;
            }
            Failure::Proxy if plan.guarded() && self.peer.is_some() => {
                self.peer = None;
            }
            _ => return false,
        }
        true
    }
}
type Key = [u8; 32];
#[derive(Default)]
pub(crate) struct Memory {
    pub(crate) diagnostics: Vec<String>,
    peer: Option<(Key, IpAddr, Instant)>,
    tcp: Option<(Key, bool, bool, Uplink)>,
}
impl Memory {
    fn known_peer(&self, key: &Key, guarded: bool, held: bool, now: Instant) -> Option<IpAddr> {
        self.peer.and_then(|(server, ip, end)| {
            (guarded && held && server == *key && now < end).then_some(ip)
        })
    }
    fn prefer_tcp(&self, key: &Key, plan: &Plan, up: Option<&Uplink>) -> bool {
        plan.allows_tcp_dns()
            && self
                .tcp
                .as_ref()
                .is_some_and(|(server, google, relay, physical)| {
                    key == server
                        && *google == plan.google_dns
                        && *relay == plan.relay()
                        && Some(physical) == up
                })
    }
}

/// Read the local DNS cache only. Never resolve a server outside the tunnel
/// just to decorate the map, and never query even that cache under a prior block.
fn candidates(host: &str, held: bool) -> Vec<IpAddr> {
    use windows_sys::Win32::NetworkManagement::Dns::*;
    if held
        || !host.contains('.')
        || host.len() > 254
        || host.contains('\0')
        || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok()
        || host
            .trim_end_matches('.')
            .to_ascii_lowercase()
            .ends_with(".local")
    {
        return vec![];
    }
    let wide: Vec<_> = host
        .trim_end_matches('.')
        .encode_utf16()
        .chain([0])
        .collect();
    let mut list = Vec::new();
    for kind in [DNS_TYPE_A, DNS_TYPE_AAAA] {
        let options = DNS_QUERY_NO_WIRE_QUERY
            | DNS_QUERY_TREAT_AS_FQDN
            | DNS_QUERY_NO_MULTICAST
            | DNS_QUERY_NO_NETBT;
        let mut records = std::ptr::null_mut();
        // DnsQuery_W returns an owned list with the same data layout for
        // address records as DNS_RECORDA. No string member is dereferenced.
        unsafe {
            let code = DnsQuery_W(
                wide.as_ptr(),
                kind,
                options,
                std::ptr::null_mut(),
                &mut records,
                std::ptr::null_mut(),
            );
            if records.is_null() {
                continue;
            }
            if code == 0 {
                let mut next = records;
                for _ in 0..256 {
                    let Some(rr) = next.as_ref() else { break };
                    next = rr.pNext;
                    if rr.wType != kind {
                        continue;
                    }
                    let ip = match kind {
                        DNS_TYPE_A if usize::from(rr.wDataLength) >= size_of::<DNS_A_DATA>() => {
                            IpAddr::from(rr.Data.A.IpAddress.to_ne_bytes())
                        }
                        DNS_TYPE_AAAA
                            if usize::from(rr.wDataLength) >= size_of::<DNS_AAAA_DATA>() =>
                        {
                            IpAddr::from(rr.Data.AAAA.Ip6Address.IP6Byte)
                        }
                        _ => continue,
                    }
                    .to_canonical();
                    if !ip.is_unspecified()
                        && !ip.is_multicast()
                        && !ip.is_loopback()
                        && !list.contains(&ip)
                    {
                        list.push(ip);
                    }
                }
            }
            DnsFree(records.cast(), DnsFreeRecordList);
        }
    }
    list
}
fn wait_gone() -> Res<()> {
    let until = Instant::now() + Duration::from_secs(3);
    while super::adapter()?.is_some() {
        if Instant::now() >= until {
            return Err(
                "Адаптер от предыдущей попытки ещё активен. Подключение остановлено.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(120))
    }
    Ok(())
}
pub(super) fn open(
    mut plan: Plan,
    profile: &Profile,
    rules: Option<&super::Routing>,
    image: super::SystemCore,
    lock: &std::os::windows::io::OwnedHandle,
    had_block: bool,
    memo: &mut Memory,
) -> Res<Vpn> {
    let key: Key = Sha256::digest(
        serde_json::to_vec(profile).map_err(|_| "Не удалось проверить параметры сервера")?,
    )
    .into();
    let up = plan.allows_tcp_dns().then(|| Uplink::read().ok()).flatten();
    let mut hints = candidates(&profile.host, had_block);
    let mut attempts = Attempts {
        tcp: memo.prefer_tcp(&key, &plan, up.as_ref()),
        peer: memo.known_peer(&key, plan.guarded(), had_block, Instant::now()),
        ..Default::default()
    };
    let mut repeated = false;
    loop {
        if repeated {
            if !plan.relay() {
                wait_gone()?;
            }
            let held = GuardSnapshot::read()?;
            if !held.accepts(&plan) || plan.guarded() != held.held() {
                return Err(
                    "Защита изменилась во время повторного подключения. Проверьте состояние VPN."
                        .into(),
                );
            }
        }
        let mut prepared =
            super::Prepared::with_image(plan.clone(), profile, rules, image.clone(), attempts.tcp)?;
        if let Some(ip) = attempts.peer {
            // Change the dial address only. All other fields, including SNI,
            // transport hosts, certificate checking and authentication, stay intact.
            let endpoint = &mut prepared.cfg["outbounds"][0]["settings"]["address"];
            if endpoint.as_str() != Some(profile.host.as_str()) {
                return Err("Параметры адреса VPN изменились".into());
            }
            *endpoint = serde_json::Value::String(ip.to_string());
            hints = vec![ip];
        }
        let lease = lock.try_clone().map_err(|_| super::GUARD)?;
        let outcome = Vpn::open_locked(prepared, super::TEST_IP, lease).and_then(|mut vpn| {
            let check = super::verify_internet(
                vpn.core.port().ok_or(super::LOST)?,
                plan.mode != Mode::OnlySelected,
                &mut memo.diagnostics,
            );
            if let Some(routes) = vpn.core.routes() {
                let hints = routes.take_hints();
                if check.is_err() && !hints.is_empty() {
                    memo.diagnostics.push(format!("VPN · сообщения Xray при запуске · {}", hints.join(", ")));
                } else if check.is_ok() && hints.iter().any(|h| h.contains("(DoH)")) {
                    memo.diagnostics.push("VPN · после ошибки DNS по HTTPS проверка соединения прошла".into());
                }
            }
            if plan.guarded() {
                crate::processes::keep(&mut plan.learned, vpn.children.clone());
                if let Some(b) = &vpn.binding {
                    plan.protected_paths = b.roots.clone()
                }
            }
            check?;
            vpn.check()?;
            Ok(vpn)
        });
        match outcome {
            Ok(mut vpn) => {
                if plan.allows_tcp_dns() {
                    memo.tcp = up
                        .filter(|_| attempts.tcp)
                        .map(|p| (key, plan.google_dns, plan.relay(), p));
                }
                let verified = vpn
                    .core
                    .pid()
                    .and_then(|pid| crate::connections::verified_peer(pid, profile.port, &hints));
                if plan.guarded()
                    && let Some(ip) = verified
                    && attempts.peer.is_none()
                {
                    memo.peer = Some((key, ip, Instant::now() + Duration::from_secs(600)));
                }
                vpn.verified_peer = verified;
                vpn.tcp_dns = attempts.tcp;
                return Ok(vpn);
            }
            Err(error) => {
                if matches!(error, Failure::Dns) {
                    memo.tcp = None
                }
                if attempts.peer.is_some() && matches!(error, Failure::Proxy) {
                    memo.peer = None;
                    hints.clear();
                }
                if !attempts.repeat(&error, &plan) {
                    return Err(error.into());
                }
                repeated = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::TUN;
    use super::*;
    #[test]
    fn one_restart_per_transport_and_only_one_change() {
        let all = Plan::default();
        let tun = Failure::Tun(TUN.into());
        let mut retry = Attempts::default();
        assert!(retry.repeat(&tun, &all));
        assert!(!retry.repeat(&tun, &all));
        assert!(retry.repeat(&Failure::Dns, &all));
        assert!(retry.tcp && !retry.restarted);
        assert!(retry.repeat(&tun, &all));
        assert!(!retry.repeat(&Failure::Dns, &all));
        assert!(!retry.repeat(&tun, &all));
        assert!(!retry.repeat(&Failure::Proxy, &all));
        assert!(!retry.repeat(&Failure::Other("changed".into()), &all));
        let mut relay = Plan::initial();
        relay.mode = Mode::ExceptSelected;
        relay.applications = vec!["demo.exe".into()];
        let mut retry = Attempts {
            tcp: true,
            ..Default::default()
        };
        assert!(!retry.repeat(&tun, &relay));
        assert!(retry.repeat(&Failure::Dns, &relay));
        assert!(!retry.tcp);
        assert!(!retry.repeat(&Failure::Dns, &relay));
    }
    #[test]
    fn selected_never_enters_a_system_dns_retry_or_a_different_scope() {
        let mut selected = Plan {
            mode: Mode::OnlySelected,
            applications: vec!["demo.exe".into()],
            kill_switch: true,
            ..Default::default()
        };
        let mut retry = Attempts {
            peer: Some("192.0.2.3".parse().unwrap()),
            ..Default::default()
        };
        assert!(!retry.repeat(&Failure::Dns, &selected));
        assert!(!retry.repeat(&Failure::Other("guard".into()), &selected));
        assert!(retry.repeat(&Failure::Proxy, &selected));
        assert!(!retry.repeat(&Failure::Proxy, &selected));
        assert_eq!(retry.peer, None);
        assert!(selected.guarded());
        selected.kill_switch = false;
        assert!(!retry.repeat(&Failure::Dns, &selected));
        assert!(!retry.repeat(&Failure::Tun(TUN.into()), &selected));
        assert!(candidates("server.example", true).is_empty());
    }
    #[test]
    fn peer_and_dns_hints_are_short_lived_and_scoped() {
        let now = Instant::now();
        let ip = "192.0.2.10".parse().unwrap();
        let key = [1; 32];
        let first = Uplink::parse("8 192.0.2.4").unwrap();
        let second = Uplink::parse("8 192.0.2.5").unwrap();
        let memo = Memory {
            diagnostics: Vec::new(),
            peer: Some((key, ip, now + Duration::from_secs(600))),
            tcp: Some((key, false, false, first)),
        };
        assert_eq!(memo.known_peer(&key, true, true, now), Some(ip));
        assert!(memo.known_peer(&key, true, false, now).is_none());
        assert!(memo.known_peer(&key, false, true, now).is_none());
        assert!(memo.known_peer(&[2; 32], true, true, now).is_none());
        assert!(
            memo.known_peer(&key, true, true, now + Duration::from_secs(600))
                .is_none()
        );
        let mut plan = Plan::default();
        assert!(!memo.prefer_tcp(&key, &plan, None));
        assert!(!memo.prefer_tcp(&key, &plan, Some(&second)));
        let first = Uplink::parse("8 192.0.2.4").unwrap();
        assert!(memo.prefer_tcp(&key, &plan, Some(&first)));
        plan.google_dns = true;
        assert!(!memo.prefer_tcp(&key, &plan, Some(&first)));
    }
}
