//! Local WPF-style diagnostics. The probes only fetch fixed public objects.
//! Aside from those HTTPS requests, nothing leaves this machine.
use crate::{assets, desktop, hosts, ipsets, journal, servers::http, store, updates};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Instant,
};
include!("report_probes.rs");
pub(crate) const TOTAL: usize = IMAGES.len() + http::SITES.len();
const CANCELED: &str = "Сбор отчёта отменён";
const REPORT_LINES: usize = 600;
const ERROR: &str = "Не удалось сохранить файл. Проверьте права на запись и свободное место.";
#[derive(Default)]
pub(crate) struct Progress {
    pub done: AtomicUsize,
    pub cancel: AtomicBool,
}
#[derive(Default)]
pub(crate) struct Snapshot {
    pub v2: bool,
    pub settings: String,
    pub checks: String,
    pub lines: Vec<String>,
    pub journal_root: Option<PathBuf>,
    pub steam: String,
}
fn version(info: &Option<updates::Saved>) -> String {
    match info {
        Some(saved) => format!(
            "{}{}",
            saved.version,
            if saved.pinned {
                " (закреплена)"
            } else {
                ""
            }
        ),
        None => "не подтверждена".into(),
    }
}
fn windows() -> String {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .and_then(|d| updates::binary_version(&d.join("System32/kernel32.dll")).ok())
        .map_or_else(
            || "Windows x64".into(),
            |[a, b, c, d]| format!("Windows {a}.{b}.{c}.{d} x64"),
        )
}
fn time() -> String {
    let t = desktop::local_time();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}
fn desktop_path() -> Result<PathBuf, String> {
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath},
    };
    // No shell folder, even a redirected one, may be touched by a QA run.
    if std::env::var_os("RUST406_UI_CHECK").is_some() {
        if !updates::isolated_guest() {
            return Err(ERROR.into());
        }
        let dst = store::root().join("Reports");
        fs::create_dir_all(&dst).map_err(|_| ERROR)?;
        assets::ordinary(&dst, true)?;
        return Ok(dst);
    }
    let mut raw = std::ptr::null_mut();
    // SAFETY: the shell returns a NUL-terminated allocated string on success.
    // Copy it before releasing it, including on an unsuccessful return.
    unsafe {
        let hr = SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut raw);
        if raw.is_null() {
            return Err(ERROR.into());
        }
        let value = if hr >= 0 {
            let mut n = 0usize;
            while n < 32768 && *raw.add(n) != 0 {
                n += 1;
            }
            (n > 0 && n < 32768)
                .then(|| PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, n))))
        } else {
            None
        };
        CoTaskMemFree(raw.cast());
        value
            .filter(|v| v.is_absolute() && v.is_dir())
            .ok_or(ERROR.into())
    }
}
fn write_new(folder: &Path, kind: &str, text: &str, stamp: &str) -> Result<PathBuf, String> {
    let stamp = stamp.replace(':', "-").replace(' ', "_");
    for n in 0..50 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!("_{n}")
        };
        let path = folder.join(format!("Nespamfix_{kind}_{stamp}{suffix}.txt"));
        let mut file = match OpenOptions::new().create_new(true).write(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ERROR.into()),
        };
        let body = format!(
            "\u{feff}{}\r\n",
            text.lines().collect::<Vec<_>>().join("\r\n")
        );
        if file
            .write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .is_err()
        {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(ERROR.into());
        }
        return Ok(path);
    }
    Err(ERROR.into())
}
fn image_host(url: &str) -> &str {
    url.strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .map(|s| s.0)
        .unwrap_or("")
}
fn probe(i: usize, pinned: &[Option<bool>; IMAGES.len()], stop: &AtomicBool) -> String {
    if i < http::SITES.len() {
        let name = http::SITES[i].0;
        return match http::measure_site(i, stop) {
            Some((code, ms)) if code < 400 => {
                format!("{name} · открывается · HTTP {code} · {ms} мс")
            }
            Some((code, ms)) => format!("{name} · получен HTTP {code} · {ms} мс"),
            None => format!("{name} · нет ответа HTTPS"),
        };
    }
    let i = i - http::SITES.len();
    let (label, url, min) = IMAGES[i];
    let local = match pinned[i] {
        Some(true) => "есть в hosts",
        Some(false) => "нет в hosts",
        None => "hosts не проверен",
    };
    let start = Instant::now();
    let msg = match http::report_image(url, min, stop) {
        Some((404 | 410, _, _)) => "тестовый файл недоступен".to_owned(),
        Some((status, bytes, ok)) => format!(
            "{} · HTTP {status} · {bytes} Б",
            if ok { "OK" } else { "ошибка" }
        ),
        None => "нет полного ответа HTTPS".into(),
    };
    format!(
        "{label} · {} ({local}) · {msg} · {} мс",
        image_host(url),
        start.elapsed().as_millis()
    )
}
fn measurements(progress: &Progress) -> Result<Vec<String>, String> {
    let pinned = hosts::presence(IMAGES.map(|(_, url, _)| image_host(url)));
    let next = AtomicUsize::new(0);
    let mut result = vec![String::new(); TOTAL];
    std::thread::scope(|s| {
        // Keep the number of curl processes bounded, even with a slow endpoint.
        let mut jobs = Vec::new();
        for _ in 0..6 {
            jobs.push(s.spawn(|| {
                let mut out = vec![];
                while !progress.cancel.load(Ordering::Acquire) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= TOTAL {
                        break;
                    }
                    out.push((i, probe(i, &pinned, &progress.cancel)));
                    progress.done.fetch_add(1, Ordering::Release);
                }
                out
            }))
        }
        for job in jobs {
            for (i, text) in job.join().unwrap_or_default() {
                result[i] = text
            }
        }
    });
    if progress.cancel.load(Ordering::Acquire) {
        return Err(CANCELED.into());
    }
    if result.iter().any(String::is_empty) {
        return Err("Проверка прервалась. Попробуйте ещё раз.".into());
    }
    Ok(result)
}
fn section(out: &mut String, label: &str, items: &[String], max: usize) {
    out.push_str(&format!("\n== {label} ==\n"));
    if items.is_empty() {
        out.push_str("Записей пока нет\n");
        return;
    }
    let first = items.len().saturating_sub(max);
    for line in &items[first..] {
        out.push_str(&journal::export_line(line));
        out.push('\n')
    }
}
impl Snapshot {
    fn render(self, support: bool, progress: &Progress, stamp: &str) -> Result<String, String> {
        if progress.cancel.load(Ordering::Acquire) {
            return Err(CANCELED.into());
        }
        let [a, b, t] = updates::saved_components();
        let core = updates::xray::version().unwrap_or_else(|_| "не подтверждена".into());
        let title = if support {
            "Отчёт для поддержки"
        } else {
            "Журнал работы"
        };
        let ips = ipsets::summary(self.v2)
            .map(|(n, t)| format!("{n} записей · {t}"))
            .unwrap_or_else(|_| "данных нет".into());
        let mut out = format!(
            "{title} · Nespamfix Rust {}\n{stamp}\n{}\n\n== Компоненты ==\nZapret 1 · {}\nZapret 2 · {}\nTgWsProxy · {}\nXray (SOCKS5) · {core}\nIPSet · {ips}\n{}\n",
            updates::VERSION,
            windows(),
            version(&a),
            version(&b),
            version(&t),
            self.settings
        );
        if support {
            let rows = measurements(progress)?;
            out.push_str(&format!("\n== Steam ==\n{}\nПроверены только публичные изображения Steam. Личная лента и сеанс Steam не используются.\n{}\n\n== Сайты ==\n{}\n",
              self.steam,rows[http::SITES.len()..].join("\n"),rows[..http::SITES.len()].join("\n")));
            if !self.checks.is_empty() {
                out.push_str(&format!("\n== Последняя диагностика ==\n{}\n", self.checks))
            }
            // Public probes may take time. Include results completed during
            // report generation, but never mix profiles or revive a cleared log.
            let latest = self.journal_root.as_deref().and_then(|root| journal::load(root).ok());
            section(&mut out, "Журнал служб", latest.as_deref().unwrap_or(&self.lines), REPORT_LINES);
        } else {
            for (title, tab) in [("Zapret", 1), ("TgWsProxy", 2), ("VPN", 3)] {
                let mut rows: Vec<_> = self
                    .lines
                    .iter()
                    .filter(|v| journal::matches(tab, v))
                    .cloned()
                    .collect();
                if tab == 2 {
                    rows.extend(journal::proxy());
                }
                section(&mut out, title, &rows, journal::LIMIT);
            }
            section(&mut out, "Nespamfix", &self.lines, journal::LIMIT);
        }
        Ok(out)
    }
    pub fn save(self, support: bool, p: &Progress) -> Result<PathBuf, String> {
        let stamp = time();
        let text = self.render(support, p, &stamp)?;
        if p.cancel.load(Ordering::Acquire) {
            return Err(CANCELED.into());
        }
        write_new(
            &desktop_path()?,
            if support {
                "отчёт"
            } else {
                "журнал"
            },
            &text,
            &stamp,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Explicit opt-in, only fixed public report endpoints, no profile"]
    fn isolated_public_sites() {
        assert_eq!(std::env::var("NESPAMFIX_PUBLIC_PROBES").as_deref(), Ok("direct-only"));
        let lines = measurements(&Progress::default()).unwrap();
        assert_eq!(lines.len(), TOTAL);
        for line in &lines {
            println!("{line}");
        }
        assert!(lines.iter().any(|line| line.contains("OK · HTTP 200")));
    }
    #[test]
    fn report_log_is_safe_and_capped() {
        for secret in [
            r"C:\Users\private\connection.dat",
            "server-secret",
            "vless://key@example.com:443",
            "10.19.87.1:433",
            "[2001:db8::1]:443",
            "::1",
            "Alice@company.test",
            "tunnel.example",
            "super-long-authorization-token",
            "password=never",
            "a25a55aa-b8ab-4455-adca-fbcaeae5584a",
            "my-subscription.invalid/profile",
            "aBcDefghijklmnop1234567890",
        ] {
            let message = format!("15:41:58  Telegram · {secret}");
            assert!(!journal::export_line(&message).contains(secret), "{secret}")
        }
        let lines: Vec<String> = (0..700).map(|i| format!("Строка {i}")).collect();
        let mut out = String::new();
        section(&mut out, "Тест", &lines, REPORT_LINES);
        assert!(
            out.contains("Строка 100\n")
                && out.contains("Строка 699\n")
                && !out.contains("Строка 99\n")
        );
        assert_eq!(
            journal::export_line("12:31:56  Zapret запущен"),
            "12:31:56  Zapret запущен"
        );
    }
    #[test]
    fn ordered_static_public_targets_and_cancel() {
        assert_eq!(TOTAL, 34);
        let mut seen = std::collections::BTreeSet::new();
        for (kind, url, size) in IMAGES {
            assert!(
                url.starts_with("https://")
                    && !url.contains('@')
                    && image_host(url).contains('.')
                    && seen.insert(url)
            );
            assert!(!kind.is_empty() && (256..=20480).contains(&size));
        }
        let p = Progress::default();
        p.cancel.store(true, Ordering::Release);
        assert_eq!(Snapshot::default().save(true, &p).unwrap_err(), CANCELED)
    }
    #[test]
    fn export_creates_unique_files() {
        let folder = std::env::temp_dir().join(format!("nf-reports-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let a = write_new(&folder, "тест", "Сеть\nend", "2026-01-02 12:45:06").unwrap();
        let b = write_new(&folder, "тест", "Тест", "2026-01-02 12:45:06").unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read_to_string(&a).unwrap(), "\u{feff}Сеть\r\nend\r\n");
        fs::remove_file(a).unwrap();
        fs::remove_file(b).unwrap();
        fs::remove_dir(&folder).unwrap()
    }
    #[test]
    #[ignore = "Read-only measurements of public HTTPS resources inside the designated VM"]
    fn vm_report() {
        assert!(updates::isolated_guest());
        let progress = Progress::default();
        let data = Snapshot {
            lines: vec![
                "Zapret запущен".into(),
                "TgWsProxy · пароль=данные".into(),
                "VPN · 192.0.2.111".into(),
            ],
            ..Default::default()
        };
        let path = data.save(true, &progress).unwrap();
        assert!(path.starts_with(store::root().join("Reports")));
        let body = fs::read_to_string(&path).unwrap();
        assert_eq!(progress.done.load(Ordering::Acquire), TOTAL);
        assert!(
            body.contains("Zapret запущен")
                && !body.contains("данные\r\n")
                && !body.contains("192.0.2.111")
        );
        assert!(
            body.contains("Zapret 1 · 1.")
                && body.contains("TgWsProxy · 1.")
                && body.contains("Zapret 2 · 2.")
        );
        assert_eq!(
            body.lines().filter(|s| s.contains("hosts)")).count()
                + body.matches("hosts не проверен)").count(),
            IMAGES.len()
        );
        let hits = body.matches(") · OK · HTTP 200").count();
        let sites = body.matches("открывается · HTTP").count();
        assert!(hits > 0 && sites > 0);
        println!(
            "{} images and {} sites measured. {} images loaded, {} sites reachable. No raw proxy data or private addresses.",
            IMAGES.len(),
            http::SITES.len(),
            hits,
            sites
        );
    }
}
