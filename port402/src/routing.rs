//! 402 VpnProfiles.BuildConfig. Plans are *validated* with Xray -test.
//! Installing the Windows routes is a separate, privileged operation.
use crate::vpn::{Profile, Routing};
use serde_json::{Value, json};
use std::net::IpAddr;

pub use crate::selection::{Mode, Plan, app_name};
// Only the VPN endpoint matches these rules. Serial DoH attempts share
// the six-second HTTPS probe budget and stay with the selected provider.
pub(crate) fn server_resolvers(host: &str, google: bool, bound: bool) -> Vec<Value> {
    let ips = if google { ["8.8.8.8", "8.8.4.4"] } else { ["1.1.1.1", "1.0.0.1"] };
    let scheme = if bound { "https" } else { "https+local" };
    ips.into_iter().zip([1850, 3000]).map(|(ip, timeout)| {
        let mut resolver = json!({
            "address":format!("{scheme}://{ip}/dns-query"),
            "domains":[format!("full:{host}")],
            "skipFallback":true,
            "timeoutMs":timeout
        });
        if bound {
            resolver["tag"] = json!("relay-dns");
        }
        resolver
    }).collect()
}
fn tcp_resolver(tag: &str, server: &str) -> Value {
    json!({
        "tag":tag, "protocol":"dns",
        "settings":{"rewriteNetwork":"tcp","rewriteAddress":server,"rewritePort":53,
                    "rules":[{"action":"direct"}]},
        "streamSettings":{"sockopt":{"dialerProxy":"proxy"}}
    })
}
impl Plan {
    pub(crate) fn allows_tcp_dns(&self) -> bool {
        matches!(
            (self.mode, self.relay()),
            (Mode::All, false) | (Mode::ExceptSelected, true)
        )
    }
    pub fn build(
        &self,
        p: &Profile,
        subscription: Option<&Routing>,
        probe: u16,
        relay: Option<u16>,
    ) -> Result<Value, String> {
        self.build_with_dns(p, subscription, probe, relay, false)
    }
    pub(crate) fn build_with_dns(
        &self,
        p: &Profile,
        subscription: Option<&Routing>,
        probe: u16,
        relay: Option<u16>,
        tcp_dns: bool,
    ) -> Result<Value, String> {
        let tcp_dns = tcp_dns && self.allows_tcp_dns() && relay.is_some() == self.relay();
        if self.mode != Mode::All
            && (self.applications.iter().any(|n| !app_name(n))
                || self.applications.join(";").len() > 22000)
        {
            return Err("Проверьте имена и количество выбранных приложений".into());
        }
        let apps = self.names();
        let only = self.mode == Mode::OnlySelected;
        if only && apps.is_empty() {
            return Err("Добавьте хотя бы одно приложение".into());
        }
        if self.guarded() && relay.is_some() {
            return Err("Для Kill Switch нужен отдельный туннель".into());
        }
        if relay == Some(probe) || relay == Some(0) {
            return Err("Некорректный порт".into());
        }
        let mut doc = crate::vpn::config(p, probe)?;
        let dns = if self.google_dns {
            ["8.8.8.8", "2001:4860:4860::8888"]
        } else {
            ["1.1.1.1", "2606:4700:4700::1111"]
        };
        let sniff = json!({"enabled":self.sniff_domains,"destOverride":["http","tls","quic"],"routeOnly":true});
        let mut rules =
            vec![json!({"type":"field","outboundTag":"proxy","inboundTag":["local-probe"]})];
        let input = if let Some(port) = relay {
            rules.push(json!({"type":"field","inboundTag":["local-app-relay"],"outboundTag":"app-dns","network":"tcp,udp","port":"53"}));
            let dns_out = if tcp_dns {
                tcp_resolver("app-dns", dns[0])
            } else {
                json!({
                    "tag":"app-dns","protocol":"freedom","settings":{"redirect":format!("{}:53",dns[0])},
                    "streamSettings":{"sockopt":{"dialerProxy":"proxy"}}
                })
            };
            doc["outbounds"].as_array_mut().unwrap().push(dns_out);
            json!({"tag":"local-app-relay","protocol":"socks","listen":"127.0.0.1","port":port,"settings":{"udp":true},"sniffing":sniff})
        } else {
            let mut resolver = json!({"type":"field","outboundTag":"proxy","ip":dns,"port":"53"});
            if self.guarded() {
                resolver["process"] = json!(apps);
            }
            if tcp_dns {
                resolver["inboundTag"] = json!(["windows-tun"]);
                resolver["outboundTag"] = json!("tun-dns-tcp");
                doc["outbounds"]
                    .as_array_mut()
                    .unwrap()
                    .push(tcp_resolver("tun-dns-tcp", dns[0]));
            }
            rules.push(resolver);
            if !only {
                let base = std::env::current_exe()
                    .map_err(|_| "Не найден каталог приложения")?
                    .parent()
                    .ok_or("Нет папки")?
                    .join("Components");
                let mut services = vec![];
                for f in [
                    base.join("Zapret/bin/winws.exe"),
                    base.join("Zapret/v2/bin/winws2.exe"),
                    crate::updates::runtime::proxy_path()?,
                ]
                .into_iter()
                .chain(
                    [false, true]
                        .into_iter()
                        .filter_map(crate::zapret::selected_path),
                ) {
                    let path = f.to_string_lossy().replace('\\', "/");
                    services.extend([path.to_lowercase(), path]);
                }
                rules.push(json!({"type":"field","outboundTag":"direct","inboundTag":["windows-tun"],"process":services}));
            }
            if self.mode == Mode::ExceptSelected && !apps.is_empty() {
                rules.push(json!({"type":"field","outboundTag":"direct","process":apps}))
            }
            let mut tun = json!({"tag":"windows-tun","port":0,"protocol":"tun","sniffing":sniff,"settings":{
                "name":"Nespamfix Rust Lab","mtu":if self.low_mtu{1280}else{1500},
                "gateway":["198.18.96.1/30","fd73:796e:1::1/64"],"dns":dns,
                "autoSystemRoutingTable":["0.0.0.0/0","::/0"],"autoSystemWfpBlockLeak":["dns","misconfigtun"]
            }});
            if self.guarded() {
                for key in ["dns", "autoSystemRoutingTable", "autoSystemWfpBlockLeak"] {
                    tun["settings"][key] = json!([]);
                }
            }
            tun
        };
        doc["inbounds"].as_array_mut().unwrap().push(input);
        let mut routing = subscription.cloned().unwrap_or_else(|| Routing {
            geoip: None,
            geosite: None,
            name: String::new(),
            order: vec!["block".into(), "proxy".into(), "direct".into()],
            strategy: "IPIfNonMatch".into(),
            direct: vec![],
            block: vec![],
            proxy: vec![],
            global_proxy: true,
        });
        if self.guarded() {
            // Profile overrides cannot bypass the persistent application block.
            routing.direct.clear();
            routing.global_proxy = true;
        }
        let default = if routing.global_proxy {
            "proxy"
        } else {
            "direct"
        };
        routing.global_proxy = true;
        routing.block.extend_from_slice(&self.block);
        if !only {
            routing.proxy.extend_from_slice(&self.proxy);
            routing.direct.extend_from_slice(&self.direct)
        }
        for mut rule in crate::vpn::route_rules(&routing)? {
            if only {
                if relay.is_some() {
                    rule["inboundTag"] = json!(["local-app-relay"])
                } else {
                    rule["process"] = json!(apps)
                }
            }
            rules.push(rule)
        }
        if only && relay.is_some() {
            rules.push(
                json!({"type":"field","outboundTag":default,"inboundTag":["local-app-relay"]}),
            );
        } else if only {
            rules.push(json!({"type":"field","outboundTag":default,"process":apps}));
            if !self.guarded() {
                let roots: Vec<_> = ('A'..='Z')
                    .flat_map(|x| [format!("{x}:/"), format!("{}:/", x.to_ascii_lowercase())])
                    .collect();
                rules.push(json!({"type":"field","outboundTag":"direct","process":roots}));
            }
            rules.push(json!({"type":"field","outboundTag":"block","network":"tcp,udp"}));
        } else if default == "direct" {
            rules.push(json!({"type":"field","outboundTag":"direct","network":"tcp,udp"}))
        }
        doc["routing"] = json!({"domainStrategy":routing.strategy,"rules":rules});
        let host = p.host.trim_end_matches('.');
        if host.contains('.')
            && host.parse::<IpAddr>().is_err()
            && !host.to_lowercase().ends_with(".local")
        {
            doc["outbounds"][0]["streamSettings"]["sockopt"] = json!({"domainStrategy":"ForceIP","happyEyeballs":{"tryDelayMs":250,"interleave":1,"maxConcurrentTry":2}});
            let mut servers = server_resolvers(host, self.google_dns, false);
            servers.push(json!("localhost"));
            doc["dns"] = json!({"useSystemHosts":true,"disableFallbackIfMatch":true,"servers":servers});
        }
        Ok(doc)
    }
}
#[cfg(test)]
pub fn validate(config: &Value, assets: &std::path::Path) -> Result<(), String> {
    validate_with(config, assets, &crate::updates::xray::SystemCore::verify()?)
}
pub(crate) fn validate_with(
    config: &Value,
    assets: &std::path::Path,
    core: &crate::updates::xray::SystemCore,
) -> Result<(), String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let exe = core.exe();
    let mut child = Command::new(&exe)
        .args(["run", "-test", "-format", "json", "-config", "stdin:"])
        .current_dir(exe.parent().unwrap())
        .env("XRAY_LOCATION_ASSET", assets)
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|_| "Не найден Xray")?;
    let input = child.stdin.take().expect("piped Xray configuration");
    // A stalled validator must neither block reconnect forever nor keep a
    // worker stuck writing a large subscription to the child's stdin.
    std::thread::scope(|s| {
        let wrote = s.spawn(move || serde_json::to_writer(input, config).is_ok());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if wrote.join().unwrap_or(false) && status.success() {
                        return Ok(());
                    }
                    return Err("Xray отклонил конфигурацию".into());
                }
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(30))
                }
                state => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = wrote.join();
                    return Err(if state.is_err() {
                        "Ошибка проверки Xray"
                    } else {
                        "Проверка Xray не завершилась за 12 секунд"
                    }
                    .into());
                }
            }
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guarded_plan_keeps_windows_routes_and_dns_private_to_windows() {
        let p = crate::vpn::parse("vless://00000000-0000-4000-8000-000000000001@edge.example:443")
            .unwrap()
            .remove(0);
        let sub = crate::vpn::parse_routing(r#"{"DomainStrategy":"AsIs","GlobalProxy":false,"DirectSites":["example.org"],"DirectIp":["192.0.2.0/24"],"BlockSites":["blocked.test"]}"#).unwrap();
        let plan = Plan {
            mode: Mode::OnlySelected,
            applications: vec!["browser.exe".into()],
            ..Default::default()
        };
        assert!(plan.build(&p, sub.as_ref(), 10800, Some(10801)).is_err());
        let cfg = plan.build(&p, sub.as_ref(), 10800, None).unwrap();
        for key in ["dns", "autoSystemRoutingTable", "autoSystemWfpBlockLeak"] {
            assert_eq!(cfg["inbounds"][1]["settings"][key], json!([]));
        }
        let rules = cfg["routing"]["rules"].as_array().unwrap();
        assert!(rules.iter().all(|r| r["outboundTag"] != "direct"));
        assert!(
            rules
                .iter()
                .any(|r| r["domain"][0] == "domain:blocked.test" && r["outboundTag"] == "block")
        );
        assert_eq!(rules[1]["port"], "53");
        assert!(
            rules[1..rules.len() - 1]
                .iter()
                .all(|r| r["process"][0] == "browser.exe")
        );
        assert_eq!(rules[rules.len() - 2]["outboundTag"], "proxy");
        assert_eq!(rules.last().unwrap()["outboundTag"], "block");
        validate(&cfg, &crate::geo::prepare(None).unwrap()).unwrap();
    }
    #[test]
    fn endpoint_dns_retry_is_scoped_and_fits_the_probe_budget() {
        let profile = crate::vpn::parse("vless://00000000-0000-4000-8000-000000000001@edge.example:443")
            .unwrap().remove(0);
        for (google, primary, backup) in [(false,"1.1.1.1","1.0.0.1"), (true,"8.8.8.8","8.8.4.4")] {
            for kill_switch in [true, false] {
                let plan = Plan { mode: Mode::OnlySelected, applications: vec!["demo.exe".into()],
                    google_dns: google, kill_switch, ..Default::default() };
                let cfg = plan.build(&profile, None, 10800, plan.relay().then_some(10801)).unwrap();
                let servers = cfg["dns"]["servers"].as_array().unwrap();
                assert_eq!(servers.len(), 3);
                assert_eq!(servers[2], "localhost");
                assert_eq!(cfg["dns"]["disableFallbackIfMatch"], true);
                for (i, ip) in [primary, backup].into_iter().enumerate() {
                    assert_eq!(servers[i]["address"], format!("https+local://{ip}/dns-query"));
                    assert_eq!(servers[i]["domains"], json!(["full:edge.example"]));
                    assert_eq!(servers[i]["skipFallback"], true);
                }
                assert!(servers[..2].iter().map(|r| r["timeoutMs"].as_u64().unwrap()).sum::<u64>() < 6000);
                assert_eq!(cfg["routing"]["rules"][0]["outboundTag"], "proxy");
            }
        }
    }
    #[test]
    fn tcp_dns_recovery_stays_inside_the_requested_scope() {
        let p = crate::vpn::parse("vless://00000000-0000-4000-8000-000000000001@edge.example:443")
            .unwrap()
            .remove(0);
        for (mode, kill, relay_allowed) in [
            (Mode::OnlySelected, true, false),
            (Mode::OnlySelected, false, false),
            (Mode::ExceptSelected, false, true),
            (Mode::All, false, true),
        ] {
            for google in [false, true] {
                let plan = Plan {
                    mode,
                    kill_switch: kill,
                    google_dns: google,
                    applications: vec!["demo.exe".into()],
                    ..Default::default()
                };
                let relay = plan.relay().then_some(10801);
                let before = plan.build(&p, None, 10800, relay).unwrap();
                let after = plan.build_with_dns(&p, None, 10800, relay, true).unwrap();
                assert_eq!(before["inbounds"], after["inbounds"]);
                if !relay_allowed {
                    assert_eq!(before, after);
                    continue;
                }
                let name = if relay.is_some() {
                    "app-dns"
                } else {
                    "tun-dns-tcp"
                };
                let rule = &after["routing"]["rules"][1];
                assert_eq!(rule["outboundTag"], name);
                assert_eq!(rule["port"], "53");
                assert_eq!(
                    rule["inboundTag"][0],
                    if relay.is_some() {
                        "local-app-relay"
                    } else {
                        "windows-tun"
                    }
                );
                let dns = after["outbounds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|o| o["tag"] == name)
                    .unwrap();
                assert_eq!(dns["settings"]["rewriteNetwork"], "tcp");
                assert_eq!(
                    dns["settings"]["rewriteAddress"],
                    if google { "8.8.8.8" } else { "1.1.1.1" }
                );
                assert_eq!(dns["streamSettings"]["sockopt"]["dialerProxy"], "proxy");
                validate(&after, &crate::geo::prepare(None).unwrap()).unwrap();
            }
        }
        let no_relay = Plan {
            mode: Mode::ExceptSelected,
            ..Default::default()
        };
        assert!(!no_relay.allows_tcp_dns());
    }
    #[test]
    fn validate_scopes_with_bundled_core() {
        let profile =
            crate::vpn::parse("vless://00000000-0000-4000-8000-000000000001@edge.example:443")
                .unwrap()
                .remove(0);
        let sub=crate::vpn::parse_routing(r#"{"Name":"Fixture","DirectSites":["regexp:\\.ru$"],"DirectIp":["192.0.2.0/24"],"BlockSites":["blocked.example"]}"#).unwrap();
        let mut plan = Plan {
            mode: Mode::OnlySelected,
            ..Default::default()
        };
        assert!(plan.build(&profile, sub.as_ref(), 10800, None).is_err());
        assert!(!app_name("C:/chrome.exe"));
        plan.applications.push("chrome.exe".into());
        plan.direct.push("local.example".into());
        for mode in [Mode::All, Mode::ExceptSelected, Mode::OnlySelected] {
            plan.mode = mode;
            for relay in [None, Some(10801)] {
                plan.kill_switch = false;
                let cfg = plan.build(&profile, sub.as_ref(), 10800, relay).unwrap();
                let rules = cfg["routing"]["rules"].as_array().unwrap();
                assert_eq!(rules[0]["inboundTag"][0], "local-probe");
                let ru = rules
                    .iter()
                    .find(|r| r["domain"].to_string().contains(".ru"))
                    .unwrap();
                assert_eq!(ru["outboundTag"], "direct");
                assert_eq!(
                    rules
                        .iter()
                        .any(|r| r["domain"].to_string().contains("local.example")),
                    mode != Mode::OnlySelected
                );
                if mode == Mode::OnlySelected {
                    if relay.is_some() {
                        assert_eq!(ru["inboundTag"][0], "local-app-relay")
                    } else {
                        assert_eq!(ru["process"][0], "chrome.exe");
                        assert_eq!(rules.last().unwrap()["outboundTag"], "block")
                    }
                }
                validate(&cfg, &crate::geo::prepare(None).unwrap())
                    .unwrap_or_else(|e| panic!("{mode:?} relay={relay:?}: {e}"));
            }
        }
    }
}
