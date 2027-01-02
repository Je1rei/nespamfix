//! Describe a possible match with the committed Zapret inputs without
//! claiming that WinDivert actually processed a packet. Keep only the
//! verified list arguments of this instance, never an external BAT.
use super::{Controller, Prepared, assets, domain};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};
#[derive(Default)]
struct Set {
    networks: BTreeMap<(bool, u8), BTreeSet<u128>>,
    names: BTreeSet<String>,
}
fn prefix(ip: IpAddr, bits: u8) -> u128 {
    let (n, len) = match ip {
        IpAddr::V4(v) => (u32::from(v) as u128, 32),
        IpAddr::V6(v) => (u128::from(v), 128),
    };
    n.checked_shr((len - bits) as u32).unwrap_or_default()
}
impl Set {
    fn add(&mut self, raw: &str, ip: bool) {
        let s = raw
            .split('#')
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('\u{feff}');
        if s.is_empty() || s.starts_with(';') {
            return;
        }
        if ip {
            let (s, len) = s.split_once('/').map_or((s, None), |(a, b)| (a, Some(b)));
            let Ok(addr) = s.parse::<IpAddr>() else {
                return;
            };
            let max = if addr.is_ipv4() { 32 } else { 128 };
            let Some(bits) = len.map_or(Some(max), |v| v.parse::<u8>().ok().filter(|n| *n <= max))
            else {
                return;
            };
            self.networks
                .entry((addr.is_ipv4(), bits))
                .or_default()
                .insert(prefix(addr, bits));
        } else if let Ok(name) = domain(s) {
            self.names.insert(name);
        }
    }
    fn ip(&self, addr: IpAddr) -> bool {
        self.networks
            .iter()
            .any(|(&(v4, len), items)| v4 == addr.is_ipv4() && items.contains(&prefix(addr, len)))
    }
    fn host(&self, aliases: &[String]) -> bool {
        aliases.iter().any(|alias| {
            let mut s = alias.as_str();
            loop {
                if self.names.contains(s) {
                    return true;
                }
                if let Some((_, tail)) = s.split_once('.') {
                    s = tail
                } else {
                    return false;
                }
            }
        })
    }
}
#[derive(Default)]
pub(crate) struct Rules {
    included: Set,
    excluded: Set,
    tcp: Vec<(u16, u16)>,
    all_ips: bool,
}
impl Rules {
    pub fn matches(&self, ip: IpAddr, port: u16, hosts: &[String]) -> (Option<&'static str>, bool) {
        if self.excluded.ip(ip) || self.excluded.host(hosts) {
            return (None, true);
        }
        if !self
            .tcp
            .iter()
            .any(|&(first, last)| port >= first && port <= last)
        {
            return (None, false);
        }
        let rule = if self.included.ip(ip) {
            Some("Совпали IP-список и порт")
        } else if self.included.host(hosts) {
            Some("Совпали имя из hosts и порт")
        } else if self.all_ips {
            Some("Включены все IP, порт совпал")
        } else {
            None
        };
        (rule, false)
    }
    fn add_ports(&mut self, values: &str) {
        for s in values.split(',') {
            let (a, b) = s.split_once('-').unwrap_or((s, s));
            if let (Ok(first), Ok(last)) = (a.parse::<u16>(), b.parse::<u16>())
                && first > 0
                && first <= last
            {
                self.tcp.push((first, last))
            }
        }
    }
    fn load(p: &Prepared) -> Self {
        let mut rules = Self {
            all_ips: p.choice.any,
            ..Self::default()
        };
        let base = p
            .exe
            .parent()
            .and_then(Path::parent)
            .map(|d| d.join("lists"));
        let mut known = BTreeSet::new();
        let mut budget = 16 * 1024 * 1024u64;
        for param in &p.args {
            let Some((flag, value)) = param.split_once('=') else {
                continue;
            };
            let (exclude, ip) = match flag {
                "--filter-tcp" => {
                    rules.add_ports(value);
                    continue;
                }
                "--hostlist" => (false, false),
                "--hostlist-exclude" => (true, false),
                "--ipset" => (false, true),
                "--ipset-exclude" => (true, true),
                _ => continue,
            };
            let file = PathBuf::from(value);
            let Some(dir) = file.parent() else { continue };
            if Some(dir) != base.as_deref() && dir != p._work.0.as_path() {
                continue;
            }
            if !known.insert((exclude, ip, file.clone()))
                || assets::ordinary(dir, true).is_err()
                || assets::ordinary(&file, false).is_err()
            {
                continue;
            }
            let Ok(meta) = file.metadata() else { continue };
            if meta.len() > budget || meta.len() > 5 * 1024 * 1024 {
                continue;
            }
            budget -= meta.len();
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            let target = if exclude {
                &mut rules.excluded
            } else {
                &mut rules.included
            };
            for line in String::from_utf8_lossy(&bytes).lines().take(250000) {
                target.add(line, ip)
            }
        }
        rules
    }
}
impl Controller {
    pub(crate) fn report_rules(&self) -> Option<Arc<Rules>> {
        self.0
            .as_ref()
            .map(|(_, prepared)| Arc::new(Rules::load(prepared)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_only_intersects_real_inputs() {
        let mut rules = Rules::default();
        rules.add_ports("443,2050-3000");
        for s in [
            "2001:db8:1::/48",
            "192.0.2.128/25",
            "198.51.100.10",
            "198.51.100.99/36",
        ] {
            rules.included.add(s, true)
        }
        rules.included.add("demo.test", false);
        rules.excluded.add("192.0.2.200", true);
        let hit = |s: &str, p, aliases: &[String]| rules.matches(s.parse().unwrap(), p, aliases);
        assert!(hit("192.0.2.128", 443, &[]).0.is_some());
        assert_eq!(hit("192.0.2.200", 443, &[]), (None, true));
        assert_eq!(hit("192.0.2.128", 80, &[]), (None, false));
        assert_eq!(hit("192.0.2.127", 443, &[]), (None, false));
        assert!(hit("2001:db8:1::1", 2065, &[]).0.is_some());
        assert!(hit("198.51.100.10", 443, &[]).0.is_some());
        assert!(
            hit("198.51.100.99", 443, &["www.demo.test".into()])
                .0
                .is_some()
        );
        assert!(
            hit("198.51.100.99", 443, &["notdemo.test".into()])
                .0
                .is_none()
        );
        let mut all = Set::default();
        all.add("::/0", true);
        assert!(all.ip("2001:db8::1".parse().unwrap()));
        assert!(!all.ip("192.0.2.1".parse().unwrap()));
    }
}
