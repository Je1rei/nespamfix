//! Read-only service indicators and on-demand reachability checks.
//! The UI calls these functions on a worker. Polling never sends network requests.
use std::{
    ffi::c_void,
    net::ToSocketAddrs,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, INVALID_HANDLE_VALUE},
        NetworkManagement::IpHelper::GetNetworkConnectivityHint,
        Networking::{
            WinHttp::*,
            WinSock::{NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintInternetAccess},
        },
        System::{
            Diagnostics::ToolHelp::*,
            RemoteDesktop::ProcessIdToSessionId,
            Services::*,
            Threading::{
                OpenMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW, SYNCHRONIZATION_SYNCHRONIZE,
            },
        },
    },
    core::w,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Absent,
    Stopped,
    Running,
    Changing,
    Unknown,
}
impl ServiceState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Absent => "не установлена",
            Self::Stopped => "остановлена",
            Self::Running => "работает",
            Self::Changing => "меняет состояние",
            Self::Unknown => "нет доступа",
        }
    }
}
fn service(name: windows_sys::core::PCWSTR) -> ServiceState {
    use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;
    // SAFETY: this is read-only. Only static service names are passed, both
    // handles are released exactly once, and errors are copied before close.
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return ServiceState::Unknown;
        }
        let handle = OpenServiceW(scm, name, SERVICE_QUERY_STATUS);
        let last = GetLastError();
        CloseServiceHandle(scm);
        if handle.is_null() {
            return if last == ERROR_SERVICE_DOES_NOT_EXIST {
                ServiceState::Absent
            } else {
                ServiceState::Unknown
            };
        }
        let mut info = SERVICE_STATUS::default();
        let ok = QueryServiceStatus(handle, &mut info) != 0;
        CloseServiceHandle(handle);
        if !ok {
            return ServiceState::Unknown;
        }
        match info.dwCurrentState {
            SERVICE_RUNNING => ServiceState::Running,
            SERVICE_STOPPED => ServiceState::Stopped,
            _ => ServiceState::Changing,
        }
    }
}
pub fn services() -> [ServiceState; 2] {
    [service(w!("NespamfixZapret")), service(w!("zapret"))]
}
pub(crate) fn service_running() -> bool {
    services().contains(&ServiceState::Running)
}

pub(crate) fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0).then_some(id)
}

fn proxy_mutex() -> bool {
    // 402's TgWsProxySettingsService also recognises the per-session mutex
    // when an elevated instance is not visible via the process snapshot.
    unsafe {
        let mutex = OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE,
            0,
            w!("Local\\TgWsProxy_SingleInstance"),
        );
        if mutex.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        CloseHandle(mutex);
        true
    }
}

fn managed_zapret(pid: u32) -> bool {
    // ForkIdentity.OwnedProcesses ignores other installations of winws.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        let read = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        read != 0
            && String::from_utf16_lossy(&path[..len as usize])
                .to_ascii_lowercase()
                .starts_with("c:\\nespamfix\\zapret\\")
    }
}

/// Only known display names are retained. The app does not record process
/// paths, command lines or a list of unrelated running software.
fn label(name: &str) -> Option<&'static str> {
    Some(match name {
        "goodbyedpi.exe" => "GoodbyeDPI",
        "ciadpi.exe" => "ByeDPI",
        "spoofdpi.exe" => "SpoofDPI",
        "exitlag.exe" => "ExitLag",
        "noping.exe" => "NoPing",
        "wtfast.exe" => "WTFast",
        "v2rayn.exe" => "v2rayN",
        "nekoray.exe" => "NekoRay",
        "nekobox.exe" => "NekoBox",
        "throne.exe" => "Throne",
        "hiddify.exe" | "hiddifycli.exe" => "Hiddify",
        "happ.exe" => "Happ",
        "amneziavpn.exe" => "AmneziaVPN",
        "outline.exe" => "Outline",
        "clash-verge.exe" | "verge-mihomo.exe" => "Clash Verge",
        "mihomo.exe" => "Mihomo (Clash)",
        _ => return None,
    })
}
#[derive(Default)]
pub struct Nearby {
    pub known: std::collections::BTreeSet<&'static str>,
    pub winws: Vec<u32>,
}
impl Nearby {
    pub fn warning(
        &self,
        status: (bool, bool, bool),
        zapret: Option<u32>,
        proxy: bool,
    ) -> Vec<&'static str> {
        let mut names = self.known.clone();
        if (status.1 && zapret.is_none()) || self.winws.iter().any(|pid| Some(*pid) != zapret) {
            names.insert("Другая копия Zapret");
        }
        if status.2 && !proxy {
            names.insert("Другая копия TgWsProxy");
        }
        names.into_iter().collect()
    }
}
fn processes(mut nearby: Option<&mut Nearby>) -> (bool, bool) {
    let current = session(std::process::id());
    let (mut zapret, mut proxy) = (false, false);
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return (false, false);
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut valid = Process32FirstW(snap, &mut entry);
        while valid != 0 && (nearby.is_some() || !(zapret && proxy)) {
            let raw = &entry.szExeFile;
            let end = raw.iter().position(|&x| x == 0).unwrap_or(raw.len());
            let name = String::from_utf16_lossy(&raw[..end]);
            let lower = name.to_ascii_lowercase();
            if let Some(list) = nearby.as_mut()
                && let Some(title) = label(&lower)
            {
                list.known.insert(title);
            }
            match lower.as_str() {
                "winws.exe" | "winws2.exe" => {
                    zapret |= managed_zapret(entry.th32ProcessID);
                    if let Some(list) = nearby.as_mut() {
                        list.winws.push(entry.th32ProcessID);
                    }
                }
                "tgwsproxy.exe" | "tg-ws-proxy.exe" | "tg_ws_proxy.exe" => {
                    proxy |= current.is_some() && session(entry.th32ProcessID) == current;
                }
                _ => {}
            }
            valid = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    (zapret, proxy)
}

/// Windows internet indicator, Zapret, TgWsProxy. These booleans indicate
/// availability, not ownership of a process or permission to stop it.
pub fn status() -> (bool, bool, bool) {
    observe(None)
}
#[cfg(not(test))]
pub fn poll() -> ((bool, bool, bool), Nearby) {
    let mut nearby = Nearby::default();
    let state = observe(Some(&mut nearby));
    if crate::traffic::warp_active() {
        nearby.known.insert("Cloudflare WARP");
    }
    (state, nearby)
}
fn observe(nearby: Option<&mut Nearby>) -> (bool, bool, bool) {
    let mut hint = NL_NETWORK_CONNECTIVITY_HINT::default();
    let connected = unsafe { GetNetworkConnectivityHint(&mut hint) } == 0
        && hint.ConnectivityLevel == NetworkConnectivityLevelHintInternetAccess;
    let (zapret, proxy) = processes(nearby);
    (
        connected,
        zapret || service_running(),
        proxy || proxy_mutex(),
    )
}

struct HttpHandle(*mut c_void);

impl HttpHandle {
    fn checked(ptr: *mut c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }
}

impl Drop for HttpHandle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

// Keep the default certificate and hostname checks, and read headers only.
// No cookies, credentials, proxy discovery, redirect hops, or response bodies.
pub(crate) fn https(host: &str, path: &str) -> Option<u32> {
    https_config(host, path, None)
}
pub(crate) fn protocol(host: &str, path: &str, tls13: bool) -> Option<u32> {
    https_config(
        host,
        path,
        Some(if tls13 {
            WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3
        } else {
            WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2
        }),
    )
}
fn https_config(host: &str, path: &str, protocol: Option<u32>) -> Option<u32> {
    https_detailed(host, path, protocol, &mut false)
}
/// Separate failed name resolution from certificate, timeout and HTTP errors.
/// Only two explicit Windows resolver failures qualify for the DNS retry.
pub(crate) fn windows_probe(host: &str, path: &str) -> (Option<u32>, bool) {
    let mut name_failure = false;
    let code = https_detailed(host, path, None, &mut name_failure);
    (code, name_failure)
}
fn https_detailed(
    host: &str,
    path: &str,
    protocol: Option<u32>,
    name_failure: &mut bool,
) -> Option<u32> {
    https_request(host, path, protocol, name_failure, None, None)
}

/// Fixed public release metadata only, with the same TLS, cookie and
/// redirect policy as the diagnostic probe. No arbitrary download URLs.
pub(crate) fn release_metadata(
    host: &str, path: &str, stop: &std::sync::atomic::AtomicBool, limit: u64,
) -> Result<Vec<u8>, String> {
    if !matches!(host, "api.github.com" | "github.com") || !path.starts_with('/') {
        return Err("Недопустимый источник".into());
    }
    let mut bytes = Vec::new();
    let mut dns = false;
    let code = https_request(host, path, None, &mut dns, Some((&mut bytes, stop, limit, false)),None);
    match code {
        Some(200) => Ok(bytes),
        Some(n) => Err(format!("HTTP {n}")),
        None if dns => Err("Ошибка DNS".into()),
        None => Err("WinHTTP не получил ответ".into()),
    }
}
pub(crate) fn report_image(url: &'static str, minimum: usize, stop: &std::sync::atomic::AtomicBool) -> Option<(u16,usize,bool)> {
    if stop.load(std::sync::atomic::Ordering::Acquire) { return None; }
    let (host,path) = url.strip_prefix("https://")?.split_once('/')?;
    if ![".steamstatic.com", ".steampowered.com", ".akamaihd.net", ".steamusercontent.com"]
        .iter().any(|suffix|host.ends_with(suffix)) || host.contains([':', '@']) { return None; }
    let mut bytes=Vec::new();
    let status=https_request(host,&format!("/{path}"),None,&mut false,Some((&mut bytes,stop,524288,true)),None)?;
    Some((status as u16, bytes.len(), status==200 && bytes.len()>minimum))
}

#[path = "release_download.rs"]
pub(crate) mod release_download;

fn https_request(
    host: &str, path: &str, protocol: Option<u32>, name_failure: &mut bool,
    body: Option<(&mut Vec<u8>, &std::sync::atomic::AtomicBool, u64, bool)>,
    mut asset: Option<&mut release_download::Transfer<'_>>,
) -> Option<u32> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (host, path) = (wide(host), wide(path));
    unsafe {
        let http = HttpHandle::checked(WinHttpOpen(
            w!("Nespamfix/402"),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(http.0, 3000, 3000, 3000, if asset.is_some(){8500}else{4000}) == 0 {
            return None;
        }
        if let Some(version) = protocol
            && WinHttpSetOption(
                http.0,
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                std::ptr::from_ref(&version).cast(),
                size_of::<u32>() as u32,
            ) == 0
        {
            return None;
        }
        let conn = HttpHandle::checked(WinHttpConnect(http.0, host.as_ptr(), 443, 0))?;
        let req = HttpHandle::checked(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        ))?;
        let disabled =
            WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            std::ptr::from_ref(&disabled).cast(),
            size_of::<u32>() as u32,
        ) == 0
        {
            return None;
        }
        if WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            let error=GetLastError();
            *name_failure = error == ERROR_WINHTTP_NAME_NOT_RESOLVED;
            if let Some(a)=asset.as_mut(){ a.error=Some(error); }
            return None;
        }
        let mut code = 0u32;
        let mut len = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            std::ptr::from_mut(&mut code).cast(),
            &mut len,
            null_mut(),
        ) == 0 { return None; }
        if matches!(code,301|302|303|307|308) && let Some(a)=asset.as_mut() {
            let mut field = [0u16;8192];
            let mut len = size_of_val(&field) as u32;
            if WinHttpQueryHeaders(req.0,WINHTTP_QUERY_LOCATION,null(),field.as_mut_ptr().cast(),&mut len,null_mut())==0 {
                return None;
            }
            a.redirect=Some(String::from_utf16(field.get(..len as usize / 2)?).ok()?);
        }
        if code == 200 && let Some((bytes, stop, limit, image)) = body {
            let mut size = 0u32;
            let mut length = size_of::<u32>() as u32;
            let declared = (image || asset.is_some()) && WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
                null(), std::ptr::from_mut(&mut size).cast(), &mut length, null_mut()) != 0;
            if declared && u64::from(size)>limit {return None;}
            if image {
                let mut mime=[0u16;128];
                let mut length=size_of_val(&mime) as u32;
                if WinHttpQueryHeaders(req.0, WINHTTP_QUERY_CONTENT_TYPE,null(),mime.as_mut_ptr().cast(),&mut length,null_mut())==0 ||
                    !String::from_utf16_lossy(&mime).to_ascii_lowercase().starts_with("image/") {
                    return Some(code);
                }
            }
            let start = std::time::Instant::now();
            let mut chunk = [0u8; 16384];
            loop {
                if stop.load(std::sync::atomic::Ordering::Acquire)
                    || asset.as_ref().map_or_else(|| start.elapsed()>std::time::Duration::from_secs(12), |a| a.expired()) {
                    return None;
                }
                let mut n = 0u32;
                if WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut n) == 0 {
                    return None;
                }
                if n == 0 { break; }
                if bytes.len() as u64 + n as u64 > limit { return None; }
                bytes.extend_from_slice(&chunk[..n as usize]);
                if let Some(a)=asset.as_mut(){(a.progress)(bytes.len() as u64);}
            }
            if declared && size as usize != bytes.len() {return None;}
        }
        Some(code)
    }
}

/// A quick availability check. A successful HTTPS response alone says
/// nothing about voice chat, Telegram DCs or video stream playback.
// These additional requests are only made after the user starts diagnostics.
// Strategy validation uses the short, stable set below.
type ProbeTask = (
    String,
    std::io::Result<std::thread::JoinHandle<(String, bool)>>,
);
#[path = "diagnostics_status.rs"]
pub(crate) mod overview;
fn platform_probes(centers: &overview::Centers) -> Vec<ProbeTask> {
    let mut tasks = overview::platform_probes(centers);
    tasks.push((
        "Discord · шлюз".to_string(),
        std::thread::Builder::new().spawn(|| {
            let now = Instant::now();
            match https("discord.com", "/api/v10/gateway") {
                Some(code) => (
                    format!("HTTPS {code} · {} мс", now.elapsed().as_millis()),
                    (200..300).contains(&code),
                ),
                _ => ("Нет ответа HTTPS".into(), false),
            }
        }),
    ));
    tasks
}
fn web_probes() -> Vec<ProbeTask> {
    let targets = [
        ("DNS", "www.youtube.com", ""),
        ("Telegram · веб", "web.telegram.org", "/"),
        ("Discord · веб-клиент", "discord.com", "/app"),
        (
            "Discord · статус",
            "discordstatus.com",
            "/api/v2/status.json",
        ),
        ("YouTube", "www.youtube.com", "/"),
        (
            "YouTube · превью",
            "i.ytimg.com",
            "/vi/jNQXAC9IVRw/mqdefault.jpg",
        ),
        ("Steam · магазин", "store.steampowered.com", "/"),
    ];
    let jobs: Vec<_> = targets
        .into_iter()
        .map(|(name, host, path)| {
            let job = std::thread::Builder::new().spawn(move || {
                let t = Instant::now();
                let (summary, passed) = if path.is_empty() {
                    let resolved = (host, 443).to_socket_addrs().ok().is_some_and(|mut addrs| {
                        addrs.any(|a| !a.ip().is_loopback() && !a.ip().is_unspecified())
                    });
                    let detail = if resolved {
                        "Адрес получен"
                    } else {
                        "Нет доступного адреса"
                    };
                    (detail.to_owned(), resolved)
                } else {
                    match https(host, path) {
                        Some(code) => (format!("HTTPS {code}"), (200..400).contains(&code)),
                        None => ("Нет ответа HTTPS".to_owned(), false),
                    }
                };
                (
                    format!("{summary} · {} мс", t.elapsed().as_millis()),
                    passed,
                )
            });
            (name.to_owned(), job)
        })
        .collect();
    jobs
}
// Only the interactive diagnostics screen runs the extra checks. Strategy scores
// and automatic health monitoring use the unchanged fixed-size probe set.
fn public_dns() -> (String, bool) {
    use std::net::IpAddr;
    let system = ("telegram.org", 443)
        .to_socket_addrs()
        .ok()
        .into_iter()
        .flatten()
        .map(|v| v.ip())
        .filter(IpAddr::is_ipv4)
        .collect::<Vec<_>>();
    if system.is_empty() {
        return ("Нет ответа системного DNS".into(), false);
    }
    let result = crate::dns::system("curl.exe")
        .ok()
        .and_then(|mut cmd| {
            cmd.args([
                "-q",
                "--silent",
                "--fail",
                "--proto",
                "=https",
                "--max-filesize",
                "65536",
                "--max-time",
                "6",
                "-H",
                "accept: application/dns-json",
                "https://cloudflare-dns.com/dns-query?name=telegram.org&type=A",
            ])
            .output()
            .ok()
        })
        .filter(|r| r.status.success())
        .and_then(|r| serde_json::from_slice::<serde_json::Value>(&r.stdout).ok());
    let reference = result
        .as_ref()
        .and_then(|r| r["Answer"].as_array())
        .into_iter()
        .flatten()
        .filter(|v| v["type"] == 1)
        .filter_map(|v| v["data"].as_str()?.parse::<IpAddr>().ok())
        .collect::<Vec<_>>();
    if reference.is_empty() {
        return ("Нет ответа Cloudflare DoH".into(), false);
    }
    if system.iter().any(|ip| reference.contains(ip)) {
        ("Есть совпадающие адреса".into(), true)
    } else {
        ("Адреса различаются · возможен другой узел CDN".into(), true)
    }
}
fn telegram_media() -> (String, bool) {
    let output = crate::dns::system("curl.exe")
        .ok()
        .and_then(|mut cmd| {
            cmd.args([
                "-q",
                "--silent",
                "--fail",
                "--proto",
                "=https",
                "--max-filesize",
                "2097152",
                "--max-time",
                "10",
                "--output",
                "NUL",
                "--write-out",
                "%{http_code} %{size_download} %{speed_download}",
                "https://web.telegram.org/a/runtime.js",
            ])
            .output()
            .ok()
        })
        .filter(|r| r.status.success());
    if let Some(output) = output
        && let Ok(line) = std::str::from_utf8(&output.stdout)
    {
        let mut fields = line.split_whitespace();
        if fields.next() == Some("200")
            && let Some(n) = fields.next().and_then(|v| v.parse::<u64>().ok())
            && n > 0
            && let Some(speed) = fields
                .next()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.)
        {
            return (
                format!(
                    "{} КБ · {:.2} Мбит/с",
                    n.div_ceil(1024),
                    speed * 8. / 1_000_000.
                ),
                true,
            );
        }
    }
    ("Не удалось измерить загрузку".into(), false)
}
pub fn detailed(
    mut notify: impl FnMut(usize, Option<(String, String, bool)>),
) -> overview::Overview {
    let centers = overview::Centers::default();
    let mut tasks = platform_probes(&centers);
    tasks.extend(web_probes());
    tasks.push((
        "DNS · telegram.org".into(),
        std::thread::Builder::new().spawn(public_dns),
    ));
    tasks.push((
        "Telegram · загрузка файла".into(),
        std::thread::Builder::new().spawn(telegram_media),
    ));
    let total = tasks.len();
    notify(total, None);
    while !tasks.is_empty() {
        if let Some(i) = tasks
            .iter()
            .position(|(_, job)| job.as_ref().map_or(true, |t| t.is_finished()))
        {
            let (name, job) = tasks.remove(i);
            let (detail, ok) = job
                .ok()
                .and_then(|t| t.join().ok())
                .unwrap_or_else(|| ("Проверка прервана".into(), false));
            notify(total, Some((name, detail, ok)));
        } else {
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
    overview::Overview::capture(&centers)
}
#[path = "speed_meter.rs"]
mod speed_meter;
pub(crate) use speed_meter::SpeedReading;
#[cfg(not(test))]
pub(crate) use speed_meter::{SpeedPath, SpeedTask, speed};

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "Только гостевая Windows с изолированным профилем"]
    fn vm_detailed() {
        assert!(crate::updates::isolated_guest());
        let mut done = 0;
        let mut sites = std::collections::BTreeSet::new();
        let overview = super::detailed(|total, row| {
            assert_eq!(total, 19);
            if let Some((name, detail, ok)) = row {
                println!("{} | {name} | {detail}", if ok { "OK" } else { "--" });
                assert!(!detail.is_empty() && sites.insert(name));
                done += 1;
            }
        });
        assert_eq!(done, 19);
        assert!(overview.apps.is_some());
        println!(
            "{} of 5 Telegram DCs responded on a service port. Four application indicators. No names recorded.",
            overview.responding()
        );
    }
}

#[cfg(test)]
mod conflict_tests {
    use super::*;
    #[test]
    fn only_known_programs_and_external_components() {
        let mut s = Nearby::default();
        for name in [
            "chrome.exe",
            "discord.exe",
            "clash-verge.exe",
            "verge-mihomo.exe",
        ] {
            if let Some(v) = label(name) {
                s.known.insert(v);
            }
        }
        s.winws = vec![42];
        assert_eq!(
            s.warning((true, false, true), Some(42), true),
            ["Clash Verge"]
        );
        s.winws.push(7);
        assert_eq!(s.warning((false, false, true), Some(42), false).len(), 3);
        s.winws.clear();
        assert_eq!(s.warning((false, true, false), None, false).len(), 2);
    }
}
