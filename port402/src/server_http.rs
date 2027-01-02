//! Network measurement only. No shell, browser data, files or credentials.
//! Curl's output is bounded and stays in memory. All endpoints except an
//! explicit TGWS preset and an explicit DoH provider come from verified catalogs.
use super::Target;
#[path = "server_winhttp.rs"]
mod native;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    io::{self, BufRead, BufReader, Read},
    net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket},
    process::{ChildStdout, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_SHA1_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash,
};

pub(crate) fn random(bytes: &mut [u8]) -> bool {
    let Ok(n) = u32::try_from(bytes.len()) else {
        return false;
    };
    // SAFETY: n is the exact length of this exclusive buffer.
    unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            n,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        ) == 0
    }
}
pub(crate) fn public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && a != 0
        && a < 224
        && !(a == 100 && (64..=127).contains(&b))
        && !(a == 198 && matches!(b, 18 | 19))
        && !(a == 192 && (b == 0 || b == 88 && c == 99))
}
fn resolve(host: &str) -> Option<Ipv4Addr> {
    (host, 443).to_socket_addrs().ok()?.find_map(|s| {
        if let std::net::IpAddr::V4(ip) = s.ip()
            && public(ip)
        {
            Some(ip)
        } else {
            None
        }
    })
}
fn curl(url: &str, address: Option<Ipv4Addr>) -> Option<Command> {
    curl_for(url, address, false)
}
fn curl_for(url: &str, address: Option<Ipv4Addr>, plain_ws: bool) -> Option<Command> {
    checked_curl(url, address, plain_ws).ok()
}

// Give curl a bounded, prevalidated list. It can race IPv4 and IPv6 and
// retry a failed TCP connection under the same deadline, without re-resolving.
fn pins(addresses: impl IntoIterator<Item = IpAddr>) -> Option<String> {
    let mut families = [Vec::new(), Vec::new()];
    let mut first = None;
    for addr in addresses {
        let (family, pin) = match addr {
            IpAddr::V4(ip) if public(ip) => (0, ip.to_string()),
            IpAddr::V6(ip) => {
                let [a, b, ..] = ip.segments();
                // Global unicast only. Exclude special use, transition and documentation ranges.
                if a & 0xe000 != 0x2000
                    || a == 0x2002
                    || a == 0x2001 && (b < 0x200 || b == 0xdb8)
                    || a == 0x3fff && b < 0x1000
                {
                    continue;
                }
                (1, format!("[{ip}]"))
            }
            _ => continue,
        };
        first.get_or_insert(family);
        if families[family].len() < 4 && !families[family].contains(&pin) {
            families[family].push(pin);
        }
    }
    let i = first?;
    let mut list = Vec::new();
    for index in 0..4 {
        for family in [i, 1 - i] {
            if let Some(ip) = families[family].get(index) {
                list.push(ip.as_str());
            }
        }
    }
    list.truncate(4);
    Some(list.join(","))
}
fn checked_curl(
    url: &str,
    address: Option<Ipv4Addr>,
    plain_ws: bool,
) -> Result<Command, &'static str> {
    const BAD: &str = "Некорректный адрес проверки";
    let target = url::Url::parse(url).map_err(|_| BAD)?;
    let port = if plain_ws { 80 } else { 443 };
    if target.scheme() != (if plain_ws { "http" } else { "https" })
        || target.port_or_known_default() != Some(port)
        || !target.username().is_empty()
        || target.password().is_some()
    {
        return Err(BAD);
    }
    let host = target.host_str().ok_or(BAD)?;
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'.'))
    {
        return Err(BAD);
    }
    let ip = match address {
        Some(ip) => pins([IpAddr::V4(ip)]),
        None => pins(
            (host, port)
                .to_socket_addrs()
                .map_err(|_| "DNS · адрес не найден")?
                .map(|s| s.ip()),
        ),
    }
    .ok_or("DNS · нет публичного адреса")?;
    let mut c = crate::dns::system("curl.exe").map_err(|_| "Не найден системный curl")?;
    c.args([
        "-q",
        "--silent",
        "--noproxy",
        "*",
        "--proto",
        if plain_ws { "=http" } else { "=https" },
        "--http1.1",
        "--connect-timeout",
        "4",
        "--max-time",
        "8",
        "--max-filesize",
        "4194304",
        "--user-agent",
        "Mozilla/5.0 Nespamfix",
        "--resolve",
        &format!("{host}:{port}:{ip}"),
        "--dump-header",
        "-",
        "--no-buffer",
        "--url",
        url,
    ]);
    Ok(c)
}
fn read_process<R: Send + 'static>(
    cmd: Command,
    stop: &AtomicBool,
    duration: u64,
    work: impl FnOnce(BufReader<ChildStdout>) -> Option<R> + Send + 'static,
) -> Option<R> {
    with_input(cmd, stop, duration, None, work)
}
fn with_input<R: Send + 'static>(
    cmd: Command,
    stop: &AtomicBool,
    duration: u64,
    input: Option<&[u8]>,
    work: impl FnOnce(BufReader<ChildStdout>) -> Option<R> + Send + 'static,
) -> Option<R> {
    monitored(cmd, stop, duration, input, &mut None, work)
}
fn monitored<R: Send + 'static>(
    mut cmd: Command,
    stop: &AtomicBool,
    duration: u64,
    input: Option<&[u8]>,
    exit: &mut Option<i32>,
    work: impl FnOnce(BufReader<ChildStdout>) -> Option<R> + Send + 'static,
) -> Option<R> {
    if stop.load(Ordering::Acquire) {
        return None;
    }
    if let Some(b) = input {
        if b.len() > 512 {
            return None;
        }
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| *exit = Some(-1))
        .ok()?;
    if let Some(b) = input {
        use std::io::Write;
        if !child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(b).is_ok())
        {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(duration);
    let out = child.stdout.take().and_then(|pipe| {
        let thread = std::thread::Builder::new()
            .spawn(move || work(BufReader::new(pipe)))
            .ok()?;
        while !thread.is_finished() && Instant::now() < deadline && !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(12))
        }
        if !thread.is_finished() {
            *exit = Some(28);
            let _ = child.kill();
        }
        thread.join().ok().flatten()
    });
    // A header or complete WebSocket greeting is sufficient. Do not retain the
    // socket while reading a long/streaming response from a public service.
    // At EOF the child may be just about to return its transport code.
    for _ in 0..5 {
        if let Ok(Some(status)) = child.try_wait() {
            if exit.is_none() {
                *exit = status.code();
            }
            break;
        }
        if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    if exit.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    if stop.load(Ordering::Acquire) {
        None
    } else {
        out
    }
}
struct Response {
    code: u16,
    headers: String,
    body: Vec<u8>,
}
impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .lines()
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    }
    fn mime(&self) -> String {
        self.header("content-type")
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    }
    fn valid(&self, t: &Target) -> bool {
        let b = &self.body;
        let code = self.code;
        let ty = self.mime();
        let n = b.len();
        match t.kind.as_str() {
            "transport" => matches!(code,200..=401|403..=405),
            "204" => code == 204,
            "s3" => code == 403 && n > 0 && self.header("x-amz-request-id").is_some(),
            "google" => code == 403 && n > 0 && self.header("x-guploader-uploadid").is_some(),
            "azure" => {
                matches!(code, 400 | 403) && self.header("x-ms-request-id").is_some() && n > 0
            }
            "range" => {
                code == 206
                    && n == 65536
                    && self.header("x-amz-request-id").is_some()
                    && self
                        .header("content-range")
                        .is_some_and(|s| s.starts_with("bytes 0-65535/"))
            }
            "site" if matches!(code, 301 | 302 | 303 | 307 | 308) => self
                .header("location")
                .and_then(|loc| url::Url::parse(&t.url).ok()?.join(loc).ok())
                .is_some_and(|next| {
                    let host = next.host_str().unwrap_or("");
                    let orig = url::Url::parse(&t.url).ok();
                    let base = orig
                        .as_ref()
                        .and_then(|u| u.host_str())
                        .unwrap_or("")
                        .trim_start_matches("www.");
                    let allowed = match t.url.as_str() {
                        "https://steamcommunity.com/chat/" => {
                            host == "steamcommunity.com" && next.path().starts_with("/login/")
                        }
                        "https://store.steampowered.com/login/" => false,
                        _ => {
                            host == base
                                || host.ends_with(&format!(".{base}"))
                                || base == "youtu.be"
                                    && matches!(host, "youtube.com" | "www.youtube.com")
                                || base == "steamcommunity.com" && host == "store.steampowered.com"
                        }
                    };
                    allowed
                        && next.scheme() == "https"
                        && next.port().is_none()
                        && next.username().is_empty()
                        && next.password().is_none()
                }),
            _ if code != 200 => false,
            "html" => {
                n >= 4096
                    && ty == "text/html"
                    && self.headers.lines().any(|l| {
                        l.split_once(':').is_some_and(|(k, v)| {
                            k.eq_ignore_ascii_case("set-cookie")
                                && ["sessionid=", "steamcountry=", "browserid="]
                                    .iter()
                                    .any(|name| v.trim().to_ascii_lowercase().starts_with(name))
                        })
                    })
            }
            "api" => n > 20 && ty == "application/json",
            "css" => n > 1024 && ty == "text/css",
            "js" => n > 1024 && matches!(ty.as_str(), "application/javascript" | "text/javascript"),
            "small" | "image" => {
                n > if t.kind == "image" { 20480 } else { 512 } && ty.starts_with("image/")
            }
            "jpeg" => {
                n >= 512
                    && n < 131072
                    && ty == "image/jpeg"
                    && b.starts_with(&[255, 216, 255])
                    && b.ends_with(&[255, 217])
                    && self
                        .header("content-length")
                        .is_none_or(|v| v.parse::<usize>() == Ok(n))
            }
            "png" => n >= 128 && b.starts_with(b"\x89PNG\r\n\x1a\n"),
            "speed" => {
                n == 262144
                    && !matches!(ty.as_str(), "text/html" | "application/xhtml+xml")
                    && self
                        .header("content-length")
                        .is_none_or(|v| v.parse::<usize>() == Ok(n))
            }
            "json" | "gateway" => {
                let Ok(j) = serde_json::from_slice::<serde_json::Value>(b) else {
                    return false;
                };
                if t.kind == "gateway" {
                    j["url"]
                        .as_str()
                        .and_then(|s| url::Url::parse(s).ok())
                        .is_some_and(|u| {
                            u.scheme() == "wss"
                                && u.host_str() == Some("gateway.discord.gg")
                                && u.username().is_empty()
                                && u.password().is_none()
                                && u.port().is_none()
                        })
                } else if t.url.contains("api.github.com/") {
                    j["tag_name"].is_string() && j["assets"].is_array()
                } else if t.url.contains("discordstatus.com/") {
                    j["status"].is_object()
                } else if t.url.contains("appdetails") {
                    j["730"]["success"] == true
                } else {
                    j["response"][if t.url.contains("GetCMList") {
                        "serverlist"
                    } else {
                        "servers"
                    }]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())
                }
            }
            "file" => {
                let s = String::from_utf8_lossy(b).to_ascii_lowercase();
                if t.url.contains("cdn-cgi/trace") {
                    s.contains("h=www.cloudflare.com") && s.contains("tls=")
                } else {
                    s.contains("win32") && s.contains("version")
                }
            }
            "site" => {
                let html = String::from_utf8_lossy(b).to_ascii_lowercase();
                let steam = matches!(
                    t.url.as_str(),
                    "https://store.steampowered.com/login/" | "https://steamcommunity.com/chat/"
                );
                n >= 64
                    && matches!(ty.as_str(), "text/html" | "application/xhtml+xml")
                    && html.contains("<html")
                    && (!steam || n >= 1024 && html.contains("steamstatic.com/"))
            }
            _ => false,
        }
    }
}
fn headers(r: &mut impl BufRead) -> Option<Response> {
    let mut data = Vec::new();
    let mut input = r.take(32768);
    loop {
        let n = input.read_until(b'\n', &mut data).ok()?;
        if n == 0 {
            return None;
        }
        if data.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let headers = String::from_utf8_lossy(&data).into_owned();
    let code = headers
        .strip_prefix("HTTP/")?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    Some(Response {
        code,
        headers,
        body: vec![],
    })
}
/// HTTPS to one validated answer, with the original host and TLS checks intact.
pub(crate) fn dns_service(host: &str, ip: Ipv4Addr, stop: &AtomicBool) -> Option<u16> {
    let cmd = curl(&format!("https://{host}/"), Some(ip))?;
    read_process(cmd, stop, 8, |mut r| Some(headers(&mut r)?.code))
}
pub(crate) fn dns_message(
    template: &str,
    ip: Ipv4Addr,
    wire: &[u8],
    stop: &AtomicBool,
) -> Option<Vec<u8>> {
    let mut cmd = curl(template, Some(ip))?;
    cmd.args([
        "--globoff",
        "--header",
        "Accept: application/dns-message",
        "--header",
        "Content-Type: application/dns-message",
        "--data-binary",
        "@-",
        "--max-filesize",
        "65535",
        "--max-time",
        "5",
    ]);
    with_input(cmd, stop, 5, Some(wire), |mut r| {
        let response = headers(&mut r)?;
        if response.code != 200 || response.mime() != "application/dns-message" {
            return None;
        }
        let mut bytes = Vec::new();
        r.take(65536).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 65535
            || response
                .header("content-length")
                .is_some_and(|s| s.parse::<usize>() != Ok(bytes.len()))
        {
            return None;
        }
        Some(bytes)
    })
}
fn transfer_error(code: Option<i32>) -> (String, bool) {
    match code {
        Some(-1) => ("Не удалось запустить curl".into(), true),
        Some(6) => ("DNS · адрес не найден".into(), true),
        Some(7) => ("TCP · нет соединения".into(), true),
        Some(28) => ("HTTPS · время истекло".into(), false),
        Some(35) => ("TLS · ошибка согласования (curl 35)".into(), false),
        Some(51 | 60 | 77) => ("TLS · ошибка сертификата".into(), true),
        Some(52) => ("HTTPS · пустой ответ".into(), false),
        Some(56) => ("HTTPS · ошибка приёма".into(), false),
        Some(63) => ("Превышен размер ответа".into(), true),
        Some(code) if code > 0 => (format!("HTTPS · код curl {code}"), false),
        _ => ("Нет заголовков HTTP".into(), false),
    }
}
fn download_issue(resp: &Response, exit: Option<i32>) -> (String, bool) {
    if matches!(resp.mime().as_str(), "text/html" | "application/xhtml+xml") {
        return ("HTML вместо файла".into(), true);
    }
    let bytes = resp.body.len();
    let expected = resp
        .header("content-length")
        .and_then(|n| n.parse::<usize>().ok());
    if bytes < 262144 && (expected.is_some_and(|n| n > bytes) || matches!(exit, Some(18 | 28 | 56)))
    {
        let reason = if exit == Some(28) {
            "Тайм-аут"
        } else {
            "Обрыв"
        };
        return (format!("{reason} · {} из 256 КБ", bytes / 1024), false);
    }
    (format!("Другой размер · {bytes} Б"), true)
}
pub(super) fn request(t: &Target, stop: &AtomicBool, alternate: bool) -> (bool, String, bool) {
    if stop.load(Ordering::Acquire) {
        return (false, "Остановлено".into(), true);
    }
    let now = Instant::now();
    let cap = match t.kind.as_str() {
        "transport" | "204" => 0,
        "site" => 8192,
        "speed" => 262145,
        "range" => 65537,
        "html" | "small" | "image" | "api" | "css" | "js" => 2 * 1024 * 1024,
        _ => 131072,
    };
    if !alternate && let Some(result) = native::get(t, cap, stop) {
        return match result {
            Ok((resp, elapsed)) => {
                let (ok, detail, definitive) = evaluate(t, resp, elapsed, now, None);
                (ok, format!("{detail} · WinHTTP"), definitive)
            }
            Err(code) => {
                let (detail, definitive) = native::failure(code);
                (false, detail, definitive)
            }
        };
    }
    let mut cmd = match checked_curl(&t.url, None, false) {
        Ok(cmd) => cmd,
        Err(e) => return (false, e.into(), true),
    };
    if t.kind == "range" {
        cmd.args(["--range", "0-65535"]);
    }
    let mut exit = None;
    let budget = if t.kind == "speed" { 17 } else { 11 };
    cmd.args(["--connect-timeout", "6", "--max-time", &budget.to_string()]);
    let Some((resp, body_time)) = monitored(cmd, stop, budget+1, None, &mut exit, move |mut rd| {
        let mut resp = headers(&mut rd)?;
        let started = Instant::now();
        rd.take(cap).read_to_end(&mut resp.body).ok()?;
        Some((resp, started.elapsed()))
    }) else {
        let (detail, definitive) = transfer_error(exit);
        return (false, detail, definitive);
    };
    evaluate(t, resp, body_time, now, exit)
}
fn evaluate(t: &Target, resp: Response, body_time: Duration, now: Instant, exit: Option<i32>) -> (bool, String, bool) {
    let ms = now.elapsed().as_millis().max(1);
    let ok = resp.valid(t);
    let detail = if ok && t.kind == "speed" {
        format!(
            "{:.1} Мбит/с · 256 КБ",
            2.097152 / body_time.as_secs_f64().max(0.001)
        )
    } else if !ok && t.kind == "speed" && resp.code == 200 {
        let (reason, definitive) = download_issue(&resp, exit);
        return (false, reason, definitive);
    } else if ok && t.kind == "transport" {
        format!("HTTPS · {ms} мс")
    } else if !ok && resp.code == 200 {
        "Неожиданный ответ".into()
    } else {
        format!("HTTP {} · {ms} мс", resp.code)
    };
    // A truncated body, rate limit or server error is not conclusive.
    // The caller records both attempts and marks intermittent results.
    let transient =
        matches!(resp.code, 408 | 425 | 429 | 500..=599) || matches!(exit, Some(18 | 28 | 56));
    (ok, detail, !ok && !transient)
}
pub(super) fn ping(ip: &str, stop: &AtomicBool) -> (bool, String) {
    let start = Instant::now();
    let ok = (|| {
        if !public(ip.parse().ok()?) {
            return None;
        }
        let mut cmd = crate::dns::system("ping.exe").ok()?;
        cmd.args(["-4", "-n", "1", "-w", "2500", ip]);
        read_process(cmd, stop, 4, |r| {
            let mut b = vec![];
            r.take(8192).read_to_end(&mut b).ok()?;
            Some(b.windows(4).any(|s| s.eq_ignore_ascii_case(b"ttl=")))
        })
    })()
    .unwrap_or(false);
    (
        ok,
        if ok {
            format!("ICMP · {} мс", start.elapsed().as_millis())
        } else {
            "Нет ответа ICMP".into()
        },
    )
}
fn valid_binding(sent: &[u8; 20], b: &[u8]) -> bool {
    if b.len() < 32
        || !b.len().is_multiple_of(4)
        || b[..2] != [1, 1]
        || u16::from_be_bytes([b[2], b[3]]) as usize != b.len() - 20
        || b[4..20] != sent[4..]
    {
        return false;
    }
    let mut found = false;
    let mut pos = 20;
    while pos < b.len() {
        if pos + 4 > b.len() {
            return false;
        }
        let ty = u16::from_be_bytes([b[pos], b[pos + 1]]);
        let n = u16::from_be_bytes([b[pos + 2], b[pos + 3]]) as usize;
        pos += 4;
        if pos + n > b.len() {
            return false;
        }
        if matches!(ty, 1 | 0x20) {
            if !matches!((n, b.get(pos + 1)), (8, Some(1)) | (20, Some(2))) {
                return false;
            }
            let mut port = u16::from_be_bytes([b[pos + 2], b[pos + 3]]);
            if ty == 0x20 {
                port ^= 0x2112
            }
            if port == 0 {
                return false;
            }
            found = true;
        }
        pos += n.next_multiple_of(4);
    }
    found && pos == b.len()
}
pub(super) fn stun(url: &str, stop: &AtomicBool) -> (bool, String) {
    let now = Instant::now();
    let ok = (|| {
        let u = url::Url::parse(url).ok()?;
        let ip = resolve(u.host_str()?)?;
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((ip, u.port()?)).ok()?;
        socket
            .set_read_timeout(Some(Duration::from_millis(200)))
            .ok()?;
        let mut q = [0u8; 20];
        q[1] = 1;
        q[4..8].copy_from_slice(&0x2112a442u32.to_be_bytes());
        if !random(&mut q[8..]) {
            return None;
        }
        let mut b = [0u8; 2048];
        for _ in 0..2 {
            if stop.load(Ordering::Acquire) {
                return None;
            }
            socket.send(&q).ok()?;
            for _ in 0..8 {
                if stop.load(Ordering::Acquire) {
                    return None;
                }
                match socket.recv(&mut b) {
                    Ok(n) if valid_binding(&q, &b[..n]) => return Some(()),
                    Err(e)
                        if !matches!(
                            e.kind(),
                            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        return None;
                    }
                    _ => {}
                }
            }
        }
        None
    })()
    .is_some();
    (
        ok,
        if ok {
            format!("UDP · STUN · {} мс", now.elapsed().as_millis())
        } else {
            "Нет ответа UDP".into()
        },
    )
}
fn accept(key: &str) -> Option<String> {
    // RFC 6455 specifies SHA-1 over this public challenge and protocol GUID.
    let msg = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut hash = [0u8; 20];
    // SAFETY: the source slice is live, output has the SHA-1 digest size.
    if unsafe {
        BCryptHash(
            BCRYPT_SHA1_ALG_HANDLE,
            std::ptr::null(),
            0,
            msg.as_ptr(),
            msg.len() as u32,
            hash.as_mut_ptr(),
            20,
        )
    } != 0
    {
        return None;
    }
    Some(STANDARD.encode(hash))
}
fn hello(r: &mut impl Read) -> Option<()> {
    let mut b = vec![];
    for i in 0..8 {
        let mut head = [0u8; 2];
        r.read_exact(&mut head).ok()?;
        if head[0] & 0x7f != if i == 0 { 1 } else { 0 } || head[1] & 0x80 != 0 {
            return None;
        }
        let n = match head[1] {
            127 => return None,
            126 => {
                let mut full = [0; 2];
                r.read_exact(&mut full).ok()?;
                u16::from_be_bytes(full) as usize
            }
            n => n as usize,
        };
        let pos = b.len();
        if pos + n > 8192 {
            return None;
        }
        b.resize(pos + n, 0);
        r.read_exact(&mut b[pos..]).ok()?;
        if head[0] & 0x80 != 0 {
            return (serde_json::from_slice::<serde_json::Value>(&b).ok()?["op"] == 10)
                .then_some(());
        }
    }
    None
}
pub(crate) fn socket(
    url: &str,
    pin: Option<Ipv4Addr>,
    binary: bool,
    stop: &AtomicBool,
) -> Option<u32> {
    let start = Instant::now();
    // Only the explicit non-TLS Cloudflare setting permits an anonymous
    // Upgrade handshake over port 80. Never send a secret to a remote host.
    let mut cmd = curl_for(
        url,
        pin,
        binary && pin.is_none() && url.starts_with("http://"),
    )?;
    let mut nonce = [0u8; 16];
    if !random(&mut nonce) {
        return None;
    }
    let key = STANDARD.encode(nonce);
    let expected = accept(&key)?;
    cmd.args([
        "--max-time",
        "5",
        "-H",
        "Connection: Upgrade",
        "-H",
        "Upgrade: websocket",
        "-H",
        "Sec-WebSocket-Version: 13",
        "-H",
        &format!("Sec-WebSocket-Key: {key}"),
    ]);
    if binary {
        cmd.args(["-H", "Sec-WebSocket-Protocol: binary"]);
    }
    let discord = url.starts_with("https://gateway.discord.gg/");
    read_process(cmd, stop, 6, move |mut r| {
        let resp = headers(&mut r)?;
        if resp.code != 101
            || !resp.header("upgrade")?.eq_ignore_ascii_case("websocket")
            || !resp
                .header("connection")?
                .split(',')
                .any(|v| v.trim().eq_ignore_ascii_case("upgrade"))
            || resp.header("sec-websocket-accept")? != expected
            || resp
                .header("sec-websocket-protocol")
                .is_some_and(|s| !binary || s != "binary")
        {
            return None;
        }
        if discord {
            hello(&mut r)?
        }
        Some(start.elapsed().as_millis() as u32)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_only() {
        for ip in [
            "127.0.0.1",
            "0.1.1.1",
            "10.1.1.2",
            "100.64.1.2",
            "169.254.169.254",
            "172.20.1.2",
            "192.168.10.2",
            "198.18.1.1",
            "192.0.2.1",
            "255.255.255.255",
        ] {
            assert!(!public(ip.parse().unwrap()))
        }
        assert!(public("1.1.1.1".parse().unwrap()));
    }
    #[test]
    fn socket_greeting() {
        assert_eq!(
            accept("dGhlIHNhbXBsZSBub25jZQ==").as_deref(),
            Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
        );
        assert!(hello(&mut &b"\x81\x09{\"op\":10}"[..]).is_some());
        assert!(hello(&mut &b"\x81\x09{\"op\":11}"[..]).is_none());
        assert!(hello(&mut &b"\x81\x7e\x20\x01"[..]).is_none())
    }
    #[test]
    fn stun_requires_matching_transaction() {
        let mut q = [0u8; 20];
        q[4..8].copy_from_slice(&0x2112a442u32.to_be_bytes());
        let mut b = q.to_vec();
        b[0] = 1;
        b[1] = 1;
        b[3] = 12;
        b.extend([0, 32, 0, 8, 0, 1, 1, 2, 4, 5, 6, 7]);
        assert!(valid_binding(&q, &b));
        b[13] = 5;
        assert!(!valid_binding(&q, &b));
        b[13] = 0;
        b[23] = 12;
        assert!(!valid_binding(&q, &b))
    }
    #[test]
    fn fallback_only_uses_public_addresses() {
        let list = |v: &[&str]| pins(v.iter().map(|s| s.parse().unwrap()));
        assert_eq!(
            list(&[
                "127.0.0.1",
                "192.168.1.1",
                "::1",
                "fc00::1",
                "::ffff:8.8.8.8",
                "2001:db8::1",
                "fe80::1"
            ]),
            None
        );
        assert_eq!(
            list(&[
                "1.1.1.1",
                "1.1.1.1",
                "8.8.8.8",
                "2606:4700:4700::1111",
                "9.9.9.9",
                "8.8.4.4"
            ])
            .as_deref(),
            Some("1.1.1.1,[2606:4700:4700::1111],8.8.8.8,9.9.9.9")
        );
        assert!(transfer_error(Some(7)).1);
        assert!(!transfer_error(Some(28)).1);
    }
    #[test]
    fn detect_wrong_content_and_incomplete_body() {
        let mut r = Response {
            code: 200,
            headers: "Content-Type: text/html\r\n".into(),
            body: vec![0; 22464],
        };
        assert_eq!(
            download_issue(&r, Some(0)),
            ("HTML вместо файла".to_string(), true)
        );
        r.headers = "Content-Length: 22464\r\n".into();
        assert!(download_issue(&r, Some(0)).1);
        r.headers = "Content-Length: 262144\r\n".into();
        assert_eq!(
            download_issue(&r, Some(28)),
            ("Тайм-аут · 21 из 256 КБ".to_string(), false)
        );
        let target = super::super::catalog()
            .iter()
            .find(|t| t.kind == "gateway")
            .unwrap();
        r.body = br#"{"url":"wss://gateway.discord.gg.example"}"#.to_vec();
        assert!(!r.valid(target));
        r.body = br#"{"url":"wss://gateway.discord.gg"}"#.to_vec();
        assert!(r.valid(target));
        let chat = super::super::find("site:https://steamcommunity.com/chat/").unwrap();
        r.headers = "Content-Type: text/html\r\n".into();
        r.body = format!("<html>{}", "x".repeat(1500)).into_bytes();
        assert!(!r.valid(chat));
        r.body.extend_from_slice(b"steamstatic.com/");
        assert!(r.valid(chat));
        r.code = 302;
        r.headers = "Location: https://store.steampowered.com/\r\n".into();
        assert!(!r.valid(chat));
        r.headers = "Location: /login/home/\r\n".into();
        assert!(r.valid(chat));
    }
    #[test]
    fn require_actual_downloads() {
        let mut r = Response {
            code: 200,
            headers: "content-type: text/html\r\n".into(),
            body: vec![0; 65536],
        };
        let t = super::super::find("S3Transfer").unwrap();
        assert!(!r.valid(t));
        r.code = 206;
        assert!(!r.valid(t));
        r.headers = "X-Amz-Request-ID: ok\r\nContent-Range: bytes 0-65535/300000".into();
        assert!(r.valid(t));
        r.body.truncate(5000);
        assert!(!r.valid(t));
    }
}

pub(crate) fn published_domains(stop: &AtomicBool) -> Option<String> {
    let cmd = curl(
        "https://raw.githubusercontent.com/Flowseal/tg-ws-proxy/main/.github/cfproxy-domains.txt",
        None,
    )?;
    read_process(cmd, stop, 8, |mut reader| {
        if headers(&mut reader)?.code != 200 {
            return None;
        }
        let mut data = String::new();
        reader.take(32769).read_to_string(&mut data).ok()?;
        (data.len() <= 32768).then_some(data)
    })
}

pub(crate) fn generation_probe(i: usize, cancel: &AtomicBool) -> Option<(bool, u64)> {
    let (url, expected) = [
        ("https://example.com/", 200),
        ("https://www.youtube.com/generate_204", 204),
        ("https://discord.com/api/v10/gateway", 200),
        ("https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg", 200),
        ("https://cdn.discordapp.com/embed/avatars/0.png", 200),
    ]
    .get(i)
    .copied()?;
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let at = Instant::now();
    let ok = curl(url, None)
        .and_then(|cmd| {
            read_process(cmd, cancel, 9, move |mut r| {
                let mut res = headers(&mut r)?;
                if res.code != expected {
                    return Some(false);
                }
                if i != 3 {
                    return Some(true);
                }
                r.take(131072).read_to_end(&mut res.body).ok()?;
                Some(res.valid(&Target {
                    key: "thumb".into(),
                    url: url.into(),
                    title: String::new(),
                    kind: "jpeg".into(),
                    group: String::new(),
                    mode: 0,
                    quick: false,
                }))
            })
        })
        .unwrap_or(false);
    (!cancel.load(Ordering::Acquire)).then_some((ok, at.elapsed().as_millis().max(1) as u64))
}

/// Services/SiteProbe.cs. A response here measures the HTTPS connection,
/// not account access. Keep the specific HTTP status for the user.
pub const SITES: [(&str, &str); 7] = [
    ("YouTube", "www.youtube.com"),
    ("Discord", "discord.com"),
    ("Telegram Web", "web.telegram.org"),
    ("WhatsApp", "web.whatsapp.com"),
    ("Instagram", "www.instagram.com"),
    ("X (Twitter)", "x.com"),
    ("Facebook", "www.facebook.com"),
];
pub fn measure_site(i: usize, cancel: &AtomicBool) -> Option<(u16, u64)> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let host = SITES.get(i)?.1;
    let start = Instant::now();
    let code = curl(&format!("https://{host}/"), None)
        .and_then(|cmd| read_process(cmd, cancel, 9, |mut r| Some(headers(&mut r)?.code)))
        .or_else(|| {
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            crate::diagnostics::https(host, "/").and_then(|status| u16::try_from(status).ok())
        })?;
    (200..600)
        .contains(&code)
        .then_some((code, start.elapsed().as_millis() as u64))
}
#[cfg(test)]
mod site_tests {
    use super::*;
    #[test]
    fn cancel_before_resolving() {
        assert_eq!(SITES.len(), 7);
        for i in 0..SITES.len() {
            assert_eq!(measure_site(i, &AtomicBool::new(true)), None)
        }
        assert_eq!(measure_site(SITES.len(), &AtomicBool::new(false)), None)
    }
    #[test]
    #[ignore = "Read-only HTTPS in Windows guest"]
    fn vm_seven() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let stop = AtomicBool::new(false);
        let counts = std::thread::scope(|s| {
            let stop = &stop;
            let workers =
                std::array::from_fn::<_, 7, _>(|i| s.spawn(move || measure_site(i, stop)));
            let mut ok = 0;
            for (i, h) in workers.into_iter().enumerate() {
                let result = h.join().unwrap();
                println!("{} {result:?}", SITES[i].0);
                if result.is_some() {
                    ok += 1
                }
            }
            ok
        });
        assert!(counts > 0)
    }
}

/// A report probes fixed public thumbnails. Never expose a body, a cookie, a
/// redirect target, an IP address, or a request URL outside this check.
pub(crate) fn report_image(
    url: &'static str,
    minimum: usize,
    stop: &AtomicBool,
) -> Option<(u16, usize, bool)> {
    if stop.load(Ordering::Acquire) {
        return None;
    }
    crate::diagnostics::report_image(url, minimum, stop)
}
