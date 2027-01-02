//! Emit only fixed categories and numeric status codes. Xray and curl output
//! can contain private server names, credentials and application destinations.
pub(super) fn entry(channel: &str, site: &str, why: &str, elapsed: std::time::Duration) -> String {
    format!(
        "VPN · {channel} · {site} · {why} · {} мс",
        elapsed.as_millis()
    )
}

pub(super) fn curl(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> String {
    let status = std::str::from_utf8(stdout)
        .ok()
        .filter(|s| s.len() == 3 && s.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| (100..600).contains(n));
    let Some(code) = code else {
        return "curl прерван".into();
    };
    let reason = match code {
        0 | 22 if status.is_some() => return format!("HTTP {}", status.unwrap()),
        5 | 6 => "DNS",
        7 => "нет соединения с локальным SOCKS",
        28 => "таймаут",
        35 | 60
            if stderr
                .windows(8)
                .any(|s| s.eq_ignore_ascii_case(b"80092013")) =>
        {
            "недоступна проверка отзыва сертификата (0x80092013)"
        }
        35 => "ошибка TLS при проверке HTTPS",
        52 => "пустой ответ",
        55 | 56 => "передача прервана",
        60 => "сертификат не прошёл проверку",
        97 => "ошибка SOCKS",
        _ => "нет ожидаемого ответа",
    };
    format!("{reason} (curl {code})")
}

pub(crate) fn core(line: &str) -> Option<&'static str> {
    if !line.contains("[Error]") && !line.contains("[Warning]") {
        return None;
    }
    let low = line.to_ascii_lowercase();
    let has = |s: &str| low.contains(s);
    Some(match () {
        _ if has("failed to set interface")
            || has("falied to set interface")
            || has("failed to bind")
            || has("cannot assign requested address") =>
        {
            "привязка сетевого интерфейса"
        }
        _ if has("access permissions") || has("permission denied") => "нет доступа к сокету",
        _ if has("failed to retrieve response for") && has("context deadline exceeded") =>
            "таймаут DNS по HTTPS (DoH)",
        _ if has("failed to retrieve response for") || has("failed to handle doh response") =>
            "ошибка DNS по HTTPS (DoH)",
        _ if has("failed to lookup")
            || has("lookup failed")
            || has("failed to resolve")
            || has("no such host")
            || has("empty response from dns") =>
        {
            "ошибка DNS"
        }
        _ if has("x509:") || has("failed to verify certificate") => "проверка сертификата",
        _ if has("reality") && has("invalid connection") => "ошибка REALITY",
        _ if has("connection reset") || has("forcibly closed") => "соединение сброшено",
        _ if has("connection refused") || has("actively refused") => "соединение отклонено",
        _ if has("no route to host")
            || has("network is unreachable")
            || has("host is unreachable") =>
        {
            "нет маршрута"
        }
        _ if has("tls handshake") || has("tls:") => "ошибка TLS",
        _ if has("i/o timeout") || has("timed out") || has("context deadline exceeded") => {
            "таймаут"
        }
        _ if has("unexpected eof") => "ответ оборвался",
        _ if has("failed to dial") || has("failed to find an available destination") => {
            "нет исходящего соединения"
        }
        _ if has("failed to process outbound") => "ошибка исходящего соединения",
        _ if has("[error]") => "другая ошибка ядра",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sanitized_probe_failures() {
        assert_eq!(core("[Error] app/dns: failed to retrieve response for private > context deadline exceeded"),
            Some("таймаут DNS по HTTPS (DoH)"));
        let line = entry(
            "SOCKS Xray",
            "Cloudflare",
            &curl(Some(35), b"000", b"private 0x80092013"),
            std::time::Duration::from_millis(615),
        );
        assert_eq!(crate::journal::export_line(&line), line);
        assert!(crate::journal::matches(3, &line));
        assert!(line.contains("615 мс") && !line.contains("private"));
        assert_eq!(curl(Some(22), b"403", b"private"), "HTTP 403");
        assert!(curl(Some(35), b"000", b"private 0x80092013").contains("отзыва"));
        assert!(!curl(Some(35), b"private", b"private").contains("private"));
        assert!(curl(Some(28), b"", b"").contains("таймаут"));
        assert_eq!(
            core("[Warning] failed to dial > lookup failed: private"),
            Some("ошибка DNS")
        );
        assert_eq!(core("[Error] x509: private"), Some("проверка сертификата"));
        assert_eq!(core("[Error] private"), Some("другая ошибка ядра"));
        assert_eq!(core("accepted tcp:private [direct]"), None);
    }
}
