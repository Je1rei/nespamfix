//! Direct, bounded HTTPS for the compiled service catalogue. Keep original
//! hostname for SNI and certificate checks, pin only the resolution address.
use super::{Response, Target, public};
use std::{
    ffi::c_void,
    net::{SocketAddr, ToSocketAddrs},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{Foundation::GetLastError, Networking::WinHttp::*},
    core::w,
};

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then(|| Self(raw))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
type Reply = Result<(Response, Duration), u32>;

pub(super) fn failure(code: u32) -> (String, bool) {
    let (label, definitive) = match code {
        ERROR_WINHTTP_TIMEOUT => ("HTTPS · время истекло", false),
        ERROR_WINHTTP_CANNOT_CONNECT => ("TCP · нет соединения", false),
        ERROR_WINHTTP_CONNECTION_ERROR => ("HTTPS · обрыв соединения", false),
        ERROR_WINHTTP_NAME_NOT_RESOLVED => ("DNS · адрес не найден", true),
        ERROR_WINHTTP_SECURE_CERT_REV_FAILED => ("TLS · недоступна проверка отзыва", true),
        ERROR_WINHTTP_SECURE_CERT_CN_INVALID
        | ERROR_WINHTTP_SECURE_CERT_DATE_INVALID
        | ERROR_WINHTTP_SECURE_CERT_REVOKED
        | ERROR_WINHTTP_SECURE_CERT_WRONG_USAGE
        | ERROR_WINHTTP_SECURE_INVALID_CA
        | ERROR_WINHTTP_SECURE_INVALID_CERT => ("TLS · ошибка сертификата", true),
        ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_CHANNEL_ERROR => {
            ("TLS · ошибка согласования", false)
        }
        ERROR_WINHTTP_OPERATION_CANCELLED => return ("Остановлено".into(), true),
        _ => ("Ошибка HTTPS", false),
    };
    (format!("{label} · WinHTTP {code}"), definitive)
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

// None means no native request was sent (e.g. Windows lacks address
// pinning). The caller can still use the original validated curl transport.
pub(super) fn get(t: &Target, cap: u64, stop: &AtomicBool) -> Option<Reply> {
    let known = super::super::find(&t.key)?;
    if known.url != t.url || known.kind != t.kind {
        return None;
    }
    let url = url::Url::parse(&t.url).ok()?;
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    let addr = (host, 443).to_socket_addrs().ok()?.find_map(|s| match s {
        SocketAddr::V4(a) if public(*a.ip()) => Some(a.ip().to_string()),
        _ => None,
    })?;
    let pin = wide(&addr);
    let name = wide(host);
    let path = wide(&url[url::Position::BeforePath..]);
    // SAFETY: handles are scoped in reverse creation order. UTF-16 strings
    // and fixed-size option buffers stay live for each synchronous call.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Mozilla/5.0 Nespamfix"),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 3000, 5000, 5000, 6000) == 0 {
            return None;
        }
        let server = Handle::new(WinHttpConnect(session.0, name.as_ptr(), 443, 0))?;
        let req = Handle::new(WinHttpOpenRequest(
            server.0,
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
            || WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_RESOLUTION_HOSTNAME,
                pin.as_ptr().cast(),
                std::mem::size_of_val(pin.as_slice()) as u32,
            ) == 0
        {
            return None;
        }
        if t.kind == "range"
            && WinHttpAddRequestHeaders(
                req.0,
                w!("Range: bytes=0-65535"),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD,
            ) == 0
        {
            return None;
        }
        if stop.load(Ordering::Acquire) {
            return Some(Err(ERROR_WINHTTP_OPERATION_CANCELLED));
        }
        if WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            return Some(Err(GetLastError()));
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
        ) == 0
        {
            return Some(Err(GetLastError()));
        }
        let mut raw = vec![0u16; 32768];
        let mut bytes = std::mem::size_of_val(raw.as_slice()) as u32;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_RAW_HEADERS_CRLF,
            null(),
            raw.as_mut_ptr().cast(),
            &mut bytes,
            null_mut(),
        ) == 0
        {
            return Some(Err(GetLastError()));
        }
        let mut resp = Response {
            code: code as u16,
            headers: String::from_utf16_lossy(&raw[..bytes as usize / 2]),
            body: vec![],
        };
        let start = Instant::now();
        let limit = Duration::from_secs(if t.kind == "speed" { 16 } else { 10 });
        let mut chunk = [0u8; 16384];
        while resp.body.len() < cap as usize {
            if stop.load(Ordering::Acquire) {
                return Some(Err(ERROR_WINHTTP_OPERATION_CANCELLED));
            }
            if start.elapsed() >= limit {
                return Some(Err(ERROR_WINHTTP_TIMEOUT));
            }
            let want = chunk.len().min(cap as usize - resp.body.len());
            let mut n = 0u32;
            if WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), want as u32, &mut n) == 0 {
                return Some(Err(GetLastError()));
            }
            if n == 0 {
                break;
            }
            resp.body.extend_from_slice(&chunk[..n as usize]);
        }
        Some(Ok((resp, start.elapsed())))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_failure_retains_the_transport_and_error() {
        assert!(failure(ERROR_WINHTTP_SECURE_CERT_REVOKED).1);
        assert!(failure(ERROR_WINHTTP_SECURE_CERT_REV_FAILED).1);
        assert!(!failure(ERROR_WINHTTP_TIMEOUT).1);
        assert!(failure(ERROR_WINHTTP_SECURE_FAILURE).0.contains("12175"));
    }
    #[test]
    #[ignore = "Public HTTPS comparison in isolated Windows guest only"]
    fn vm_compare_transports_416() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let stop = AtomicBool::new(false);
        for kind in ["html", "css", "small", "s3", "azure", "speed"] {
            let t = super::super::super::targets(true)
                .into_iter()
                .find(|t| t.kind == kind)
                .unwrap();
            let a = super::super::request(t, &stop, false);
            let b = super::super::request(t, &stop, true);
            println!("{kind}: native={} {} / curl={} {}", a.0, a.1, b.0, b.1);
            assert!(a.1.contains("WinHTTP"));
        }
    }
    #[test]
    fn only_compiled_targets_are_eligible() {
        let mut t:Target=serde_json::from_str(r#"{"key":"CloudS3","url":"https://127.0.0.1/","kind":"s3","title":"","group":"","mode":0,"quick":false}"#).unwrap();
        assert!(get(&t, 0, &AtomicBool::new(false)).is_none());
        t.url = super::super::super::find("CloudS3").unwrap().url.clone();
        t.kind = "transport".into();
        assert!(get(&t, 0, &AtomicBool::new(false)).is_none());
    }
}
