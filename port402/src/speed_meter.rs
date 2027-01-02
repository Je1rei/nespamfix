//! The meter is local to the currently displayed connection. Failed phases
//! never switch to the system route, and a partial transfer is not a result.
use std::{
    io::Write,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const CHUNK: usize = 4 * 1024 * 1024;
const NORMAL: usize = 768 * 1024;
const SHORT: usize = 128 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Probe {
    Delay,
    Gstatic,
    Trace,
    Download,
    Selectel,
    LibreDownload,
    Upload,
    Libre,
    Sample,
}

impl Probe {
    fn timeout(self) -> u64 {
        match self {
            Self::Delay | Self::Gstatic | Self::Trace => 4,
            Self::Download | Self::Selectel => 8,
            Self::LibreDownload => 6,
            Self::Upload | Self::Libre | Self::Sample => 7,
        }
    }

    fn upload(self) -> usize {
        match self {
            Self::Upload | Self::Libre => NORMAL,
            Self::Sample => SHORT,
            _ => 0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Delay => "Пинг Cloudflare",
            Self::Gstatic => "Пинг Google",
            Self::Trace => "Пинг Cloudflare Trace",
            Self::Download => "Загрузка Cloudflare",
            Self::Selectel => "Загрузка Selectel",
            Self::LibreDownload => "Загрузка LibreSpeed",
            Self::Upload => "Отдача Cloudflare",
            Self::Libre => "Отдача LibreSpeed",
            Self::Sample => "Короткая отдача Cloudflare",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct SpeedReading {
    pub download: Option<f64>,
    pub upload: Option<f64>,
    pub latency: Option<u128>,
    pub download_done: bool,
    pub via_selectel: bool,
    pub via_libre: bool,
    pub short_upload: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    latency: Option<u128>,
    mbps: Option<f64>,
}

// Only successful HTTP responses with the intended payload count. A threshold
// error, redirect, HTML block page or truncated transfer is never a speed.
fn interpret(probe: Probe, raw: &[u8]) -> Option<Sample> {
    let rows = std::str::from_utf8(raw).ok()?.lines().collect::<Vec<_>>();
    if rows.len() != 1 {
        return None;
    }
    let mut seconds = 0.;
    let mut bytes = 0;
    let mut latency = None;
    for row in rows {
        let [status, received, sent, first, ready, elapsed, kind, range]: [&str; 8] =
            row.split('|').collect::<Vec<_>>().try_into().ok()?;
        let received = received.parse::<usize>().ok()?;
        let sent = sent.parse::<usize>().ok()?;
        let first = first.parse::<f64>().ok()?;
        let ready = ready.parse::<f64>().ok()?;
        let elapsed = elapsed.parse::<f64>().ok()?;
        if !(ready >= 0. && first >= ready && first > 0. && elapsed >= first && elapsed <= 8.) {
            return None;
        }
        let mime = kind.split(';').next()?.trim();
        if sent != probe.upload() {
            return None;
        }
        match probe {
            Probe::Trace => {
                if status != "200" || !(1..=8192).contains(&received) || !mime.eq_ignore_ascii_case("text/plain") {
                    return None;
                }
            }
            Probe::Delay | Probe::Gstatic => {
                if status != "204" || received != 0 {
                    return None;
                }
            }
            Probe::Download | Probe::Selectel | Probe::LibreDownload => {
                let expected = if probe == Probe::LibreDownload { 1 << 20 } else { CHUNK };
                if !mime.eq_ignore_ascii_case("application/octet-stream") || received != expected {
                    return None;
                }
                if probe == Probe::Selectel {
                    let prefix = format!("bytes 0-{}/", CHUNK - 1);
                    let total = range.strip_prefix(&prefix)?.parse::<u64>().ok()?;
                    if status != "206" || total < CHUNK as u64 {
                        return None;
                    }
                } else if status != "200" {
                    return None;
                }
                bytes += received;
            }
            Probe::Libre => {
                // LibreSpeed's empty.php sends no body and may declare text/html.
                if status != "200" || received != 0 || !range.is_empty() {
                    return None;
                }
                bytes += sent;
            }
            Probe::Upload | Probe::Sample => {
                if !matches!(status, "200" | "201" | "204")
                    || mime.eq_ignore_ascii_case("text/html")
                    || received > 8192
                {
                    return None;
                }
                bytes += sent;
            }
        }
        if sent == 0 {
            // HTTP response delay after TCP/TLS, independent of the selected
            // profile's own latency check. Never include a POST body here.
            latency = Some(((first - ready) * 1000.).round().max(1.) as u128);
        }
        seconds += elapsed - ready;
    }
    let mbps = if bytes > 0 {
        if seconds <= 0. {
            return None;
        }
        Some(bytes as f64 * 8. / 1e6 / seconds)
    } else {
        None
    };
    Some(Sample { latency, mbps })
}

fn verified_meter() -> Result<(std::path::PathBuf, std::fs::File), String> {
    use std::os::windows::fs::OpenOptionsExt;
    let base = crate::assets::base()?;
    crate::assets::ordinary(&base, true)?;
    let path = base.join("NespamfixMeter.exe");
    crate::assets::ordinary(&path, false)?;
    let pin = std::fs::File::options().read(true)
        .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
        .open(&path).map_err(|_| "Не удалось открыть измеритель скорости")?;
    crate::assets::check(&path, env!("NESPAMFIX_METER_SHA256"))?;
    Ok((path, pin))
}

fn failure(raw: &str) -> String {
    match raw.trim() {
        "ERR tls" => "ошибка сертификата TLS".into(),
        "ERR dns" => "ошибка DNS".into(),
        "ERR timeout" => "тайм-аут".into(),
        "ERR connection" => "соединение не установлено".into(),
        "ERR partial" => "передача прервана".into(),
        "ERR size" => "превышен размер ответа".into(),
        s if s.starts_with("ERR HTTP") && s.len() == 11 && s[8..].bytes().all(|b| b.is_ascii_digit()) => format!("HTTP {}", &s[8..]),
        _ => "неожиданный ответ".into(),
    }
}

fn measure(path: &std::path::Path, probe: Probe, proxy: Option<u16>, cancel: &AtomicBool) -> Result<Sample, String> {
    use std::os::windows::process::CommandExt;
    if cancel.load(Ordering::Acquire) || proxy == Some(0) {
        return Err("нет активного маршрута".into());
    }
    let mut cmd = std::process::Command::new(path);
    cmd.creation_flags(0x08000000);
    let deadline = Instant::now() + Duration::from_secs(probe.timeout()+1);
    let (_job, mut child) = waiting_probe(cmd).ok_or("измеритель не запустился")?;
    // The helper has no network access until attached to our kill-on-close
    // job and given a phase and a verified port. No URLs or secrets on stdin.
    if !child.stdin.take().is_some_and(|mut f| writeln!(f, "{probe:?} {}", proxy.unwrap_or(0)).is_ok()) {
        return Err("не удалось передать задание".into());
    }
    while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {return Err("измеритель остановлен".into())}
                let out = child.wait_with_output().map_err(|_| "нет результата")?;
                return interpret(probe, &out.stdout).ok_or_else(|| failure(&String::from_utf8_lossy(&out.stdout)));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("тайм-аут".into())
}

fn waiting_probe(
    mut cmd: std::process::Command,
) -> Option<(std::os::windows::io::OwnedHandle, std::process::Child)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    let job = crate::engine::new_job().ok()?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // SAFETY: both owned handles outlive the call. Even if assignment fails,
    // a child waiting for its empty configuration cannot initiate a request.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    Some((job, child))
}

#[cfg(test)]
#[test]
fn meter_child_cannot_survive_its_owner() {
    // No address or network activity. Keep stdin open across job closure.
    let (path, _pin) = verified_meter().unwrap();
    let cmd = std::process::Command::new(path);
    let (job, mut child) = waiting_probe(cmd).unwrap();
    let _pipe = child.stdin.take().unwrap();
    std::thread::sleep(Duration::from_millis(40));
    let before = child.try_wait().unwrap();
    drop(job);
    let deadline = Instant::now() + Duration::from_secs(3);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("meter child survived job closure");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(before.is_none());
    assert!(child.try_wait().unwrap().is_some());
}

fn run(
    mut phase: impl FnMut(Probe) -> Option<Sample>,
    mut progress: impl FnMut(SpeedReading) -> bool,
    stopped: impl Fn() -> bool,
) -> Result<SpeedReading, String> {
    const CANCELLED: &str = "Замер отменён";
    let mut result = SpeedReading::default();
    for probe in [
        Probe::Delay,
        // Same route and SOCKS listener as the transfer. These targets are
        // also used by the VPN connectivity check, independently of speed.
        Probe::Gstatic,
        Probe::Trace,
        Probe::Download,
        Probe::Selectel,
        Probe::LibreDownload,
        Probe::Upload,
        Probe::Libre,
        Probe::Sample,
    ] {
        // If Cloudflare download failed, try the independent endpoint first.
        let probe = match probe {
            Probe::Upload if result.via_selectel || result.via_libre || result.download.is_none() => Probe::Libre,
            Probe::Libre if result.via_selectel || result.via_libre || result.download.is_none() => Probe::Upload,
            other => other,
        };
        if stopped() {
            return Err(CANCELLED.into());
        }
        if matches!(probe, Probe::Gstatic | Probe::Trace) && result.latency.is_some()
            || matches!(probe, Probe::Selectel | Probe::LibreDownload) && result.download.is_some()
            || matches!(probe, Probe::Upload | Probe::Libre | Probe::Sample) && result.upload.is_some()
        {
            continue;
        }
        let sample = phase(probe);
        if stopped() {
            return Err(CANCELLED.into());
        }
        match probe {
            Probe::Delay | Probe::Gstatic | Probe::Trace => {
                result.latency = sample.and_then(|s| s.latency);
                if result.latency.is_none() {
                    continue;
                }
            }
            Probe::Download | Probe::Selectel | Probe::LibreDownload => {
                result.download = sample.and_then(|s| s.mbps);
                result.download_done = result.download.is_some() || probe == Probe::LibreDownload;
                result.via_libre = probe == Probe::LibreDownload && result.download.is_some();
                result.via_selectel = probe == Probe::Selectel && result.download.is_some();
                result.latency = result.latency.or_else(|| sample.and_then(|s| s.latency));
            }
            Probe::Upload | Probe::Libre | Probe::Sample => {
                result.upload = sample.and_then(|s| s.mbps);
                result.short_upload = probe == Probe::Sample && result.upload.is_some();
                continue;
            }
        }
        if !progress(result) {
            return Err(CANCELLED.into());
        }
    }
    if result.download.is_none() && result.upload.is_none() && result.latency.is_none() {
        return Err("Не удалось измерить скорость и задержку".into());
    }
    Ok(result)
}

/// Runs off the UI thread. The owner joins its own measurement worker before it
/// changes a route, so cancelling an in-flight direct test is a real barrier.
#[derive(Default)]
pub(crate) struct SpeedTask(Option<(std::sync::Arc<AtomicBool>, std::thread::JoinHandle<()>)>);

impl SpeedTask {
    pub fn replace(
        &mut self,
        job: std::sync::Arc<AtomicBool>,
        work: impl FnOnce() + Send + 'static,
    ) {
        self.stop();
        self.0 = Some((job, std::thread::spawn(work)));
    }
    pub fn stop(&mut self) {
        if let Some((job, worker)) = self.0.take() {
            job.store(true, Ordering::Release);
            let _ = worker.join();
        }
    }
}

impl Drop for SpeedTask {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[test]
#[ignore = "Explicit opt-in, public HTTPS speed test, no client or profile"]
fn isolated_public_speed() {
    assert_eq!(std::env::var("NESPAMFIX_PUBLIC_PROBES").as_deref(), Ok("direct-only"));
    let result = speed(None, &AtomicBool::new(false), |_| true, |line| println!("{line}"));
    let sample = result.unwrap();
    assert!(sample.download.is_some() && sample.upload.is_some() && sample.latency.is_some());
}

#[test]
fn meter_stops_old_transfer_before_new_route() {
    use std::sync::Arc;
    let mut tasks = SpeedTask::default();
    let stopped = Arc::new(AtomicBool::new(false));
    let job = Arc::new(AtomicBool::new(false));
    let seen = stopped.clone();
    tasks.replace(job.clone(), move || {
        while !job.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(1));
        }
        seen.store(true, Ordering::Release);
    });
    tasks.replace(Arc::new(AtomicBool::new(false)), || {});
    assert!(stopped.load(Ordering::Acquire));
    tasks.stop();
    tasks.stop();
}

pub(crate) fn speed(
    proxy: Option<u16>,
    cancel: &AtomicBool,
    progress: impl FnMut(SpeedReading) -> bool,
    mut detail: impl FnMut(String),
) -> Result<SpeedReading, String> {
    let (path, _pin) = verified_meter()?;
    run(
        |probe| {
            let start = Instant::now();
            let result = measure(&path, probe, proxy, cancel);
            let text = match &result {
                Ok(s) => if let Some(rate) = s.mbps {
                    format!("{rate:.1} Мбит/с")
                } else { format!("{} мс", s.latency.unwrap_or(0)) },
                Err(e) => e.clone(),
            };
            detail(format!("{} · {text} · {} мс всего", probe.label(), start.elapsed().as_millis()));
            result.ok()
        },
        progress,
        || cancel.load(Ordering::Acquire),
    )
}

/// One meter update is bound to the connection shown when it was requested.
/// In particular a disappearing local listener never means "measure direct".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SpeedPath {
    System,
    Socks(u16),
    Vpn,
}

impl SpeedPath {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "системное подключение",
            Self::Socks(_) => "локальный SOCKS5",
            Self::Vpn => "VPN",
        }
    }

    pub fn checked_endpoint(
        self,
        tunnel: Option<Option<u16>>,
        socks: Option<u16>,
        automatic: bool,
        guard: impl FnOnce() -> Option<bool>,
    ) -> Result<Option<u16>, String> {
        let endpoint = self.endpoint(tunnel, socks)?;
        if self != Self::Vpn {
            let state = guard();
            if state == Some(true) || (automatic && state.is_none()) {
                return Err("Замер приостановлен до проверки блокировки".into());
            }
        }
        Ok(endpoint)
    }

    pub fn endpoint(
        self,
        tunnel: Option<Option<u16>>,
        socks: Option<u16>,
    ) -> Result<Option<u16>, String> {
        match (self, tunnel, socks) {
            (Self::Vpn, Some(Some(p)), _) if p != 0 => Ok(Some(p)),
            (Self::Socks(p), None, Some(current)) if p == current && p != 0 => Ok(Some(p)),
            (Self::System, None, None) => Ok(None),
            _ => Err("Подключение изменилось. Повторите замер.".into()),
        }
    }
}

#[cfg(test)]
#[test]
fn meter_background_never_probes_an_unknown_or_retained_direct_route() {
    use SpeedPath::*;
    assert_eq!(
        System.checked_endpoint(None, None, true, || Some(false)),
        Ok(None)
    );
    for state in [Some(true), None] {
        assert!(System.checked_endpoint(None, None, true, || state).is_err());
        assert!(
            Socks(9050)
                .checked_endpoint(None, Some(9050), true, || state)
                .is_err()
        );
    }
    assert!(
        System
            .checked_endpoint(None, None, false, || Some(true))
            .is_err()
    );
    assert!(
        System
            .checked_endpoint(Some(None), None, true, || panic!())
            .is_err()
    );
    assert_eq!(
        Vpn.checked_endpoint(Some(Some(1080)), None, true, || panic!()),
        Ok(Some(1080))
    );
    assert!(Vpn.checked_endpoint(None, None, true, || panic!()).is_err());
    assert!(
        Socks(9050)
            .checked_endpoint(None, None, true, || panic!())
            .is_err()
    );
    assert_ne!(System.label(), Vpn.label());
}

#[cfg(test)]
#[test]
fn meter_rejects_disappeared_proxies() {
    use SpeedPath::*;
    assert_eq!(System.endpoint(None, None), Ok(None));
    assert!(System.endpoint(None, Some(9050)).is_err());
    assert!(System.endpoint(Some(None), None).is_err());
    assert!(System.endpoint(Some(Some(1080)), None).is_err());
    assert!(Vpn.endpoint(None, None).is_err());
    assert!(Vpn.endpoint(Some(None), Some(9050)).is_err());
    assert_eq!(Vpn.endpoint(Some(Some(1080)), None), Ok(Some(1080)));
    assert_eq!(Socks(9050).endpoint(None, Some(9050)), Ok(Some(9050)));
    assert!(Socks(9050).endpoint(None, None).is_err());
    assert!(Socks(9050).endpoint(None, Some(9051)).is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_responses_are_required_for_each_phase() {
        let delay = b"204|0|0|0.129|0.087|0.129||\n";
        assert_eq!(
            interpret(Probe::Delay, delay),
            Some(Sample {
                latency: Some(42),
                mbps: None
            })
        );
        let range =
            "206|4194304|0|0.41|0.3|1.3|application/octet-stream|bytes 0-4194303/104857636\n";
        let result = interpret(Probe::Selectel, range.as_bytes()).unwrap();
        assert_eq!(result.latency, Some(110));
        assert_eq!(result.mbps, Some(33.554432));
        for bad in [
            range.replace("206", "200"),
            range.replace("0-4194303", "1-4194304"),
            range.replace("4194304", "22464"),
            range.replace("application/octet-stream", "text/html"),
            range.replace("0.41", "NaN"),
            range.replace("1.3", "0.1"),
        ] {
            assert!(interpret(Probe::Selectel, bad.as_bytes()).is_none());
        }
        let block = "200|0|131072|0.15|0.1|0.2|text/plain;charset=UTF-8|\r\n";
        let batch = block.to_owned();
        let upload = interpret(Probe::Sample, batch.as_bytes()).unwrap();
        assert_eq!(upload.latency, None);
        assert!((upload.mbps.unwrap() - 10.48576).abs() < 1e-6);
        for bad in [
            block.repeat(2),
            batch.replacen("200", "307", 1),
            batch.replacen("131072", "8192", 1),
            batch.replacen("text/plain", "text/html", 1),
            batch.replacen("0.1|", "inf|", 1),
        ] {
            assert!(interpret(Probe::Sample, bad.as_bytes()).is_none());
        }
        assert!(CHUNK * 2 + NORMAL + SHORT + 8192 * 5 <= 9 * 1024 * 1024);
    }

    #[test]
    fn short_download_only_after_both_large_transfers_fail() {
        let wire = "200|1048576|0|0.3|0.1|0.5|application/octet-stream|";
        let sample = interpret(Probe::LibreDownload, wire.as_bytes()).unwrap();
        assert!(interpret(Probe::Download, wire.as_bytes()).is_none());
        assert!(interpret(Probe::LibreDownload, wire.replace("1048576", "1048575").as_bytes()).is_none());
        let mut phases = Vec::new();
        let result = run(|p| {
            phases.push(p);
            matches!(p, Probe::Delay | Probe::LibreDownload | Probe::Libre).then_some(sample)
        }, |_| true, || false).unwrap();
        assert_eq!(phases, [Probe::Delay, Probe::Download, Probe::Selectel, Probe::LibreDownload, Probe::Libre]);
        assert!(result.via_libre && result.download_done && result.upload.is_some());
    }

    #[test]
    fn backup_upload_requires_a_completed_empty_response() {
        let response = "200|0|786432|0.45|0.12|0.45|text/html|";
        assert!(interpret(Probe::Libre, response.as_bytes()).is_some());
        assert!(interpret(Probe::Upload, response.as_bytes()).is_none());
        for bad in ["200|5|786432", "200|0|600000", "302|0|786432"] {
            assert!(interpret(Probe::Libre, response.replace("200|0|786432", bad).as_bytes()).is_none());
        }
    }

    #[test]
    fn ping_survives_unavailable_speed_hosts_and_rejects_portals() {
        let delay = b"204|0|0|0.127|0.082|0.128||\n";
        let trace = b"200|220|0|0.127|0.082|0.128|text/plain; charset=UTF-8|\n";
        let portal = b"200|220|0|0.127|0.082|0.128|text/html|\n";
        for (target, reply) in [(Probe::Gstatic, delay.as_slice()), (Probe::Trace, trace.as_slice())] {
            assert!(interpret(target, portal).is_none());
            let mut tried = Vec::new();
            let result = run(|probe| {
                tried.push(probe);
                if probe == target { interpret(target, reply) } else { None }
            }, |_| true, || false).unwrap();
            assert_eq!(result.latency, Some(45));
            assert!(result.download.is_none() && result.upload.is_none());
            assert_eq!(tried.contains(&Probe::Trace), target == Probe::Trace);
        }
    }

    #[test]
    fn missing_directions_do_not_erase_successes_or_restart_a_cancelled_job() {
        let delay = Sample {
            latency: Some(17),
            mbps: None,
        };
        let rate = Sample {
            latency: None,
            mbps: Some(120.),
        };
        for mask in 0..8 {
            let mut observed = vec![];
            let result = run(
                |p| match p {
                    Probe::Delay if mask & 1 != 0 => Some(delay),
                    Probe::Selectel if mask & 2 != 0 => Some(rate),
                    Probe::Sample if mask & 4 != 0 => Some(rate),
                    _ => None,
                },
                |r| {
                    observed.push(r);
                    true
                },
                || false,
            );
            if mask == 0 {
                assert!(result.is_err());
                continue;
            }
            let r = result.unwrap();
            assert!(r.download_done && observed.last().unwrap().download_done);
            assert_eq!(r.latency.is_some(), mask & 1 != 0);
            assert_eq!(r.via_selectel, mask & 2 != 0);
            assert_eq!(r.download.is_some(), mask & 2 != 0);
            assert_eq!(r.short_upload, mask & 4 != 0);
            assert_eq!(r.upload.is_some(), mask & 4 != 0);
        }
        let mut phases = vec![];
        let answer = run(
            |p| {
                phases.push(p);
                Some(if p == Probe::Delay { delay } else { rate })
            },
            |_| true,
            || false,
        )
        .unwrap();
        assert_eq!(phases, [Probe::Delay, Probe::Download, Probe::Upload]);
        assert!(!answer.via_selectel && !answer.short_upload);
        let stop = AtomicBool::new(false);
        phases.clear();
        let aborted = run(
            |p| {
                phases.push(p);
                stop.store(true, Ordering::Release);
                None
            },
            |_| panic!("cancelled results must not be sent"),
            || stop.load(Ordering::Acquire),
        );
        assert!(aborted.is_err());
        assert_eq!(phases, [Probe::Delay]);
    }
}

// Explicit guest-only smoke test. Never save a subscription or reveal its
// names, endpoints, credentials, response body or transport errors.
#[cfg(test)]
#[test]
#[ignore = "Requires an authorised HTTPS subscription on stdin in the isolated VM"]
fn private_subscription_meter() {
    assert!(crate::updates::isolated_guest());
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    assert!(line.trim().starts_with("https://"));
    let account = crate::store::Account::import(line).ok().expect("HTTPS import failed");
    let profiles = &account.current.sub.profiles;
    println!("Imported {} profiles into memory", profiles.len());
    let preferred = profiles.iter().position(|p| {
        let n = p.name.to_lowercase();
        (n.contains("эстон") || n.contains("estonia")) && n.contains("discord")
    }).unwrap_or(0);
    let cancel = AtomicBool::new(false);
    for index in [preferred, 0].into_iter().take(if preferred == 0 { 1 } else { 2 }) {
        let mut engine = crate::engine::Engine::default();
        let Ok(port) = engine.start(&profiles[index], None) else {
            println!("Listener unavailable");
            continue;
        };
        println!("Profile #{} listener started", index + 1);
        let ping = crate::vpn_probe::active(port, &cancel);
        println!("HTTPS ping {ping:?} ms");
        let reading = speed(Some(port), &cancel, |_| true, |detail| println!("{detail}"));
        engine.stop();
        assert!(crate::vpn_probe::active(port, &cancel).is_none());
        if let Ok(value) = reading {
            if value.download.is_some() && value.upload.is_some() && value.latency.is_some() {
                println!("Meter and shutdown OK");
                return;
            }
        }
    }
    panic!("No complete measurement through this subscription");
}
