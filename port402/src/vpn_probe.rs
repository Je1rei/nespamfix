//! Measure HTTPS response headers through the connected server's own listener.
//! Other profiles use temporary authenticated listeners without subscription rules.
use crate::{engine::Engine, vpn::Profile};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
type Res<T> = Result<T, String>;
const ERROR: &str = "Не удалось проверить сервер через Xray";
const SITES: [(&str, &str); 3] = [
    ("https://www.gstatic.com/generate_204", "204"),
    ("https://www.cloudflare.com/cdn-cgi/trace", "200"),
    ("https://cp.cloudflare.com/generate_204", "204"),
];
fn secret() -> Res<String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut raw = [0u8; 16];
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            raw.as_mut_ptr(),
            raw.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err(ERROR.into());
    }
    Ok(format!("{:032x}", u128::from_be_bytes(raw)))
}
fn configuration(
    profile: &Profile,
    port: u16,
    pass: &str,
    google: bool,
    uplink: Option<&str>,
) -> Res<Value> {
    let mut cfg = crate::vpn::config_with_routing(profile, port, None)?;
    cfg["log"]["loglevel"] = json!("none");
    cfg["inbounds"][0]["settings"] =
        json!({"auth":"password","users":[{"user":"probe","pass":pass}],"udp":false});
    let proxy = &mut cfg["outbounds"][0]["streamSettings"]["sockopt"];
    if let Some(name) = uplink {
        proxy["interface"] = json!(name)
    }
    let host = profile.host.trim_end_matches('.');
    if host.parse::<std::net::IpAddr>().is_err() {
        if !host.contains('.') || host.to_ascii_lowercase().ends_with(".local") {
            if uplink.is_some() {
                return Err(
                    "У этого сервера локальный адрес. Не удаётся проверить его при включённом VPN"
                        .into(),
                );
            }
            return Ok(cfg);
        }
        proxy["domainStrategy"] = json!("ForceIP");
        let resolvers = crate::routing::server_resolvers(host, google, uplink.is_some());
        cfg["dns"] = json!({"disableFallbackIfMatch":true,"servers":resolvers});
        if let Some(name) = uplink {
            cfg["outbounds"].as_array_mut().ok_or(ERROR)?.push(json!({
            "protocol":"freedom","tag":"direct-dns","streamSettings":{"sockopt":{"interface":name}}
         }));
            cfg["routing"]["rules"].as_array_mut().ok_or(ERROR)?.insert(
                0,
                json!({
                   "type":"field","inboundTag":["relay-dns"],"outboundTag":"direct-dns"
                }),
            );
        }
    }
    Ok(cfg)
}
fn site(
    i: usize,
    port: u16,
    pass: Option<&str>,
    stop: &AtomicBool,
    won: &AtomicBool,
    until: Instant,
) -> Option<u128> {
    let stopped =
        || stop.load(Ordering::Acquire) || won.load(Ordering::Acquire) || Instant::now() >= until;
    if i > 0 {
        for _ in 0..(14 * i) {
            if stopped() {
                return None;
            }
            thread::sleep(Duration::from_millis(25))
        }
    }
    if stopped() {
        return None;
    }
    let (endpoint, code) = SITES[i];
    let exe = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/curl.exe");
    let mut child = Command::new(exe)
        .creation_flags(0x08000000)
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--noproxy",
            "",
            "--proxy",
            &format!("socks5h://127.0.0.1:{port}"),
            "--max-time",
            "8",
            "--max-filesize",
            "65536",
            "--output",
            "NUL",
            "--write-out",
            "%{http_code}:%{time_starttransfer}",
            "--config",
            "-",
            endpoint,
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let supplied = child
        .stdin
        .take()
        .is_some_and(|mut f| pass.is_none_or(|pass| writeln!(f, "proxy-user = \"probe:{pass}\"").is_ok()));
    loop {
        if !supplied || stopped() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut reply = String::new();
                child
                    .stdout
                    .take()?
                    .take(64)
                    .read_to_string(&mut reply)
                    .ok()?;
                let (got, seconds) = reply.split_once(':')?;
                let ms = (seconds.parse::<f64>().ok()? * 1000.).round();
                if got == code && (0.0..=8500.0).contains(&ms) && !won.swap(true, Ordering::AcqRel)
                {
                    return Some((ms as u128).max(1));
                }
                return None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
#[cfg(test)]
fn measure(
    profile: &Profile,
    google: bool,
    uplink: Option<&str>,
    stop: &AtomicBool,
) -> Res<Option<u128>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    measure_with(
        &crate::updates::xray::SystemCore::verify()?,
        profile,
        google,
        uplink,
        stop,
    )
}
fn measure_with(
    core: &crate::updates::xray::SystemCore,
    profile: &Profile,
    google: bool,
    uplink: Option<&str>,
    stop: &AtomicBool,
) -> Res<Option<u128>> {
    let until = Instant::now() + Duration::from_secs(8);
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let pass = secret()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ERROR)?;
    let port = listener.local_addr().map_err(|_| ERROR)?.port();
    let cfg = configuration(profile, port, &pass, google, uplink)?;
    // Match the system VPN core, not a local SOCKS-only replacement.
    let dir = core.dir();
    let mut engine = Engine::default();
    let timeout = until
        .saturating_duration_since(Instant::now())
        .min(Duration::from_secs(4));
    engine.launch_from(dir, listener, cfg, timeout, None, dir)?;
    let result = through_listener(port, Some(&pass), stop, until);
    engine.stop();
    Ok(result)
}

fn through_listener(port: u16, pass: Option<&str>, stop: &AtomicBool, until: Instant) -> Option<u128> {
    let won = AtomicBool::new(false);
    thread::scope(|s| {
        let a = s.spawn(|| site(0, port, pass, stop, &won, until));
        let b = s.spawn(|| site(1, port, pass, stop, &won, until));
        let c = site(2, port, pass, stop, &won, until);
        a.join().ok().flatten().or(b.join().ok().flatten()).or(c)
    })
}

/// The active connection already owns its uplink and DNS configuration.
/// Use its live listener only. A missing listener must never mean direct.
pub(crate) fn active(port: u16, stop: &AtomicBool) -> Option<u128> {
    if port == 0 { return None; }
    through_listener(port, None, stop, Instant::now() + Duration::from_secs(8))
}

pub type Target = (usize, usize, Profile);
pub fn group(
    rows: Vec<Target>,
    active: bool,
    google: bool,
    stop: &AtomicBool,
    record: impl Fn(usize, usize, Res<Option<u128>>) + Sync,
) -> Res<()> {
    if rows.is_empty() || stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let uplink = crate::tunnel::probe_uplink(active)?;
    let core = crate::updates::xray::SystemCore::verify()?;
    let workers = rows.len().min(3);
    let next = std::sync::Mutex::new(rows.into_iter());
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    let Some((g, i, p)) = next.lock().ok().and_then(|mut items| items.next())
                    else {
                        break;
                    };
                    let result = measure_with(&core, &p, google, uplink.as_deref(), stop);
                    if !stop.load(Ordering::Acquire) {
                        record(g, i, result)
                    }
                }
            });
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server(port: u16, host: &str) -> Profile {
        crate::vpn::parse(&format!(
            "vless://00000000-0000-4000-8000-000000000001@{host}:{port}"
        ))
        .unwrap()
        .remove(0)
    }
    #[test]
    fn protected_probe_has_no_subscription_rules_or_open_socks() {
        let cfg = configuration(
            &server(80, "vpn.example"),
            10933,
            "probe-only",
            true,
            Some("Ethernet0"),
        )
        .unwrap();
        assert_eq!(cfg["inbounds"][0]["settings"]["auth"], "password");
        assert_eq!(
            cfg["inbounds"][0]["settings"]["users"][0]["pass"],
            "probe-only"
        );
        assert_eq!(cfg["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(cfg["inbounds"].as_array().unwrap().len(), 1);
        assert_eq!(
            cfg["dns"]["servers"][0]["address"],
            "https://8.8.8.8/dns-query"
        );
        assert_eq!(cfg["dns"]["servers"][1]["address"], "https://8.8.4.4/dns-query");
        let resolvers = cfg["dns"]["servers"].as_array().unwrap();
        assert_eq!(resolvers.len(), 2);
        assert!(resolvers.iter().all(|r| r["tag"] == "relay-dns" && r["skipFallback"] == true));
        assert_eq!(cfg["routing"]["rules"][0]["outboundTag"], "direct-dns");
        assert_eq!(cfg["routing"]["rules"][1]["outboundTag"], "proxy");
        for i in [0, 3] {
            assert_eq!(
                cfg["outbounds"][i]["streamSettings"]["sockopt"]["interface"],
                "Ethernet0"
            )
        }
        assert!(
            configuration(
                &server(80, "local.test.local"),
                10933,
                "test",
                false,
                Some("e")
            )
            .is_err()
        );
        let cfg = configuration(&server(81, "127.0.0.1"), 10933, "test", false, None).unwrap();
        assert!(cfg["dns"].is_null());
        assert_eq!(cfg["routing"]["rules"][0]["outboundTag"], "proxy");
        assert_ne!(secret().unwrap(), secret().unwrap());
    }
    #[test]
    #[ignore = "Dedicated loopback VLESS fixture, HTTPS to the two public WPF check sites only"]
    fn vm_probe() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        assert!(
            std::env::current_dir()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngine")
        );
        let stop = AtomicBool::new(false);
        let listener = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let socket = listener();
        let port = socket.local_addr().unwrap().port();
        let uuid = secret().unwrap();
        let id = format!(
            "{}-{}-{}-{}-{}",
            &uuid[..8],
            &uuid[8..12],
            &uuid[12..16],
            &uuid[16..20],
            &uuid[20..]
        );
        let cfg = json!({"log":{"loglevel":"none"},"inbounds":[{"listen":"127.0.0.1","port":port,"protocol":"vless","settings":{"clients":[{"id":id}],"decryption":"none"}}],
     "outbounds":[{"tag":"deny","protocol":"blackhole"},{"tag":"site","protocol":"freedom"}],
     "routing":{"domainStrategy":"AsIs","rules":[{"type":"field","network":"tcp","port":"443","domain":["full:www.gstatic.com","full:www.cloudflare.com"],"outboundTag":"site"}]}});
        let fixture = crate::engine::split_traffic::core(cfg, socket);
        let p = crate::vpn::parse(&format!("vless://{id}@127.0.0.1:{port}"))
            .unwrap()
            .remove(0);
        assert_eq!(active(0, &stop), None);
        let mut connected = Engine::default();
        let port = connected.start(&p, None).unwrap();
        let connected_ms = active(port, &stop);
        println!("Running listener: {connected_ms:?} ms");
        assert!(connected_ms.is_some());
        connected.stop();
        assert_eq!(active(port, &stop), None);
        let ms = measure(&p, false, None, &stop).unwrap();
        println!("Authenticated SOCKS5 + loopback VLESS + public HTTPS headers: {ms:?} ms");
        assert!(ms.is_some());
        drop(fixture);
        let accept_only = listener();
        let fault = server(accept_only.local_addr().unwrap().port(), "127.0.0.1");
        accept_only.set_nonblocking(true).unwrap();
        let ended = AtomicBool::new(false);
        let count = thread::scope(|s| {
            let t = s.spawn(|| {
                let mut count = 0;
                while !ended.load(Ordering::Acquire) {
                    if let Ok((c, _)) = accept_only.accept() {
                        count += 1;
                        drop(c)
                    }
                    thread::sleep(Duration::from_millis(5))
                }
                count
            });
            let result = measure(&fault, false, None, &stop);
            ended.store(true, Ordering::Release);
            assert!(result.unwrap().is_none());
            t.join().unwrap()
        });
        println!(
            "Accepted {count} TCP connections but VLESS failed, correctly shown as no response"
        );
        assert!(count > 0);
        stop.store(true, Ordering::Release);
        assert_eq!(measure(&p, false, None, &stop).unwrap(), None);
    }
}
