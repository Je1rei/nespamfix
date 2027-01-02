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
const SHORT: usize = 16 * 1024;
const COUNT: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Probe {
    Delay,
    Gstatic,
    Trace,
    Download,
    Selectel,
    Upload,
    Sample,
}

impl Probe {
    fn timeout(self) -> u64 {
        match self {
            Self::Delay | Self::Gstatic | Self::Trace => 3,
            Self::Download | Self::Upload => 5,
            Self::Selectel | Self::Sample => 6,
        }
    }

    fn upload(self) -> usize {
        match self {
            Self::Upload => NORMAL,
            Self::Sample => SHORT,
            _ => 0,
        }
    }

    fn count(self) -> usize {
        if self == Self::Sample { COUNT } else { 1 }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct SpeedReading {
    pub download: Option<f64>,
    pub upload: Option<f64>,
    pub latency: Option<u128>,
    pub download_done: bool,
    pub via_selectel: bool,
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
    if rows.len() != probe.count() {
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
            Probe::Download | Probe::Selectel => {
                if !mime.eq_ignore_ascii_case("application/octet-stream") || received != CHUNK {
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

fn measure(probe: Probe, proxy: Option<u16>, cancel: &AtomicBool) -> Option<Sample> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let mut cmd = crate::dns::system("curl.exe").ok()?;
    // The total response-body budget of both downloads is 8 MiB. On the
    // Selectel file the range and the client-side size limit both apply.
    let max = if matches!(probe, Probe::Download | Probe::Selectel) {
        CHUNK
    } else {
        8192
    };
    let format = if probe == Probe::Selectel {
        "%{http_code}|%{size_download}|%{size_upload}|%{time_starttransfer}|%{time_pretransfer}|%{time_total}|%{content_type}|%header{content-range}\n"
    } else {
        "%{http_code}|%{size_download}|%{size_upload}|%{time_starttransfer}|%{time_pretransfer}|%{time_total}|%{content_type}|\n"
    };
    cmd.args([
        "-q",
        "--silent",
        "--fail",
        "--fail-early",
        "--proto",
        "=https",
        "--connect-timeout",
        "3",
        "--max-time",
        &probe.timeout().to_string(),
        "--max-filesize",
        &max.to_string(),
        "--write-out",
        format,
    ]);
    if let Some(port) = proxy {
        cmd.args([
            "--noproxy",
            "",
            "--proxy",
            &format!("socks5h://127.0.0.1:{port}"),
        ]);
    } else {
        cmd.args(["--noproxy", "*"]);
    }
    let address = match probe {
        Probe::Delay => "https://cp.cloudflare.com/generate_204".to_owned(),
        Probe::Gstatic => "https://www.gstatic.com/generate_204".to_owned(),
        Probe::Trace => "https://www.cloudflare.com/cdn-cgi/trace".to_owned(),
        Probe::Download => format!("https://speed.cloudflare.com/__down?bytes={CHUNK}"),
        Probe::Selectel => {
            cmd.args(["--range", &format!("0-{}", CHUNK - 1)]);
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_millis();
            format!("https://speedtest.selectel.ru/100MB?nocache={nonce}")
        }
        Probe::Upload | Probe::Sample => {
            if probe == Probe::Sample {
                cmd.args(["--http1.1", "-H", "Connection: close"]);
            }
            cmd.args(["-H", "Content-Type: application/octet-stream"]);
            "https://speed.cloudflare.com/__up".to_owned()
        }
    };
    // Do not hand over an address until curl has joined a private Windows
    // job. The process cannot continue a probe after a crash or force-quit.
    // These are fixed HTTPS endpoints plus integer counters, never user data.
    let mut request = String::new();
    if probe.upload() != 0 {
        request.push_str("data-binary = \"");
        request.extend(std::iter::repeat_n('0', probe.upload()));
        request.push_str("\"\n");
    }
    for _ in 0..probe.count() {
        request.push_str(&format!("output = \"NUL\"\nurl = \"{address}\"\n"));
    }
    let deadline =
        Instant::now() + Duration::from_secs(probe.timeout()) + Duration::from_millis(400);
    let (_job, mut child) = waiting_probe(cmd)?;
    let mut input = child.stdin.take()?;
    let writer = std::thread::Builder::new()
        .spawn(move || input.write_all(request.as_bytes()).is_ok())
        .ok()?;
    // The total deadline covers writing stdin as well as all connections.
    while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !writer.join().unwrap_or(false) || !status.success() {
                    return None;
                }
                return interpret(probe, &child.wait_with_output().ok()?.stdout);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(35)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = writer.join();
    None
}

fn waiting_probe(
    mut cmd: std::process::Command,
) -> Option<(std::os::windows::io::OwnedHandle, std::process::Child)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
    let job = crate::engine::new_job().ok()?;
    let mut child = cmd
        .args(["--config", "-"])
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
    let mut cmd = crate::dns::system("curl.exe").unwrap();
    cmd.arg("-q");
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
        Probe::Upload,
        Probe::Sample,
    ] {
        if stopped() {
            return Err(CANCELLED.into());
        }
        if matches!(probe, Probe::Gstatic | Probe::Trace) && result.latency.is_some()
            || probe == Probe::Selectel && result.download.is_some()
            || probe == Probe::Sample && result.upload.is_some()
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
            Probe::Download | Probe::Selectel => {
                result.download = sample.and_then(|s| s.mbps);
                result.download_done = result.download.is_some() || probe == Probe::Selectel;
                result.via_selectel = probe == Probe::Selectel && result.download.is_some();
                result.latency = result.latency.or_else(|| sample.and_then(|s| s.latency));
            }
            Probe::Upload | Probe::Sample => {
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

/// Runs off the UI thread. The owner joins its own curl worker before it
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
) -> Result<SpeedReading, String> {
    run(
        |probe| measure(probe, proxy, cancel),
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
        let block = "200|0|16384|0.15|0.1|0.2|text/plain;charset=UTF-8|\r\n";
        let batch = block.repeat(COUNT);
        let upload = interpret(Probe::Sample, batch.as_bytes()).unwrap();
        assert_eq!(upload.latency, None);
        assert!((upload.mbps.unwrap() - 1.31072).abs() < 1e-6);
        for bad in [
            block.to_owned(),
            batch.replacen("200", "307", 1),
            batch.replacen("16384", "8192", 1),
            batch.replacen("text/plain", "text/html", 1),
            batch.replacen("0.1|", "inf|", 1),
        ] {
            assert!(interpret(Probe::Sample, bad.as_bytes()).is_none());
        }
        assert!(CHUNK * 2 + NORMAL + COUNT * SHORT + 8192 * (2 + COUNT) <= 9 * 1024 * 1024);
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
