//! Small per-user history kept outside backup/export packages. The desktop
//! never reads the WPF log, a global Telegram directory or another user.
use crate::{assets, store};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
const FILE: &str = "events.dat";
pub const LIMIT: usize = 1500;
pub(crate) fn private_line(text: &str) -> String {
    let low = text.to_ascii_lowercase();
    if [
        "://",
        "secret",
        "password",
        "token=",
        "authorization",
        "proxy?",
        "private_key",
        "access_key",
        "uuid=",
    ]
    .iter()
    .any(|key| low.contains(key))
        || text.split_whitespace().any(|s| s.len() >= 64)
    {
        return "Скрыта запись с параметрами подключения".into();
    }
    text.chars()
        .take(640)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
pub fn load(root: &Path) -> Result<Vec<String>, String> {
    let file = root.join(FILE);
    assets::ordinary(root, true)?;
    const BAD: &str = "Не удалось прочитать журнал. Исходный файл сохранён.";
    if !file.try_exists().map_err(|_| BAD)? { return Ok(Vec::new()); }
    assets::ordinary(&file, false)?;
    if file.metadata().map_err(|_| BAD)?.len() > 4 * 1024 * 1024 {
        return Err(BAD.into());
    }
    let bytes = std::fs::read(file).map_err(|_| BAD)?;
    let plain = store::dpapi(&bytes, false).map_err(|_| BAD)?;
    let rows = serde_json::from_slice::<Vec<String>>(&plain).map_err(|_| BAD)?;
    if rows.len() > LIMIT { return Err(BAD.into()); }
    Ok(rows)
}

#[derive(Default)]
pub struct Status {
    unreadable: bool,
    failed: bool,
}
impl Status {
    pub fn open(root: &Path) -> (Self, Vec<String>) {
        match load(root) {
            Ok(rows) => (Self::default(), rows),
            Err(_) => (Self { unreadable: true, failed: false }, vec![]),
        }
    }
    pub fn flush(&mut self, root: &Path, rows: &[String]) {
        if !self.unreadable {
            self.failed = save(root, rows).is_err();
        }
    }
    pub fn warning(&self) -> Option<&'static str> {
        if self.unreadable { Some("Старый журнал не прочитан. Новые записи только в памяти.") }
        else if self.failed { Some("Не удалось сохранить журнал. Новые записи только в памяти.") }
        else { None }
    }
}
pub fn save(root: &Path, lines: &[String]) -> Result<(), String> {
    assets::ordinary(root, true)?;
    let file = root.join(FILE);
    if file.exists() {
        assets::ordinary(&file, false)?;
    }
    let safe = lines[lines.len().saturating_sub(LIMIT)..]
        .iter()
        .map(|s| private_line(s))
        .collect::<Vec<_>>();
    let data = serde_json::to_vec(&safe).map_err(|_| "Ошибка сохранения журнала")?;
    store::save(&file, &store::dpapi(&data, true)?)
}
fn tail(path: &Path) -> Option<Vec<String>> {
    assets::ordinary(path, false).ok()?;
    let mut f = std::fs::File::open(path).ok()?;
    let start = f.metadata().ok()?.len().saturating_sub(128 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = vec![];
    f.take(128 * 1024).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if start != 0 {
        lines.next();
    }
    let mut result = lines
        .rev()
        .filter(|line| {
            !line.trim().is_empty()
                && !(line.contains("stats: total=0") && line.contains("active=0"))
        })
        .take(LIMIT)
        .map(private_line)
        .collect::<Vec<_>>();
    result.reverse();
    Some(result)
}
pub fn proxy() -> Vec<String> {
    let Ok(mut path) = crate::updates::runtime::active() else {
        return vec![];
    };
    for d in ["Components", "TgWsProxy", "TgWsProxy_data"] {
        path.push(d);
        if assets::ordinary(&path, true).is_err() {
            return vec![];
        }
    }
    tail(&path.join("proxy.log")).unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_history_clear_and_tail() {
        let folder = std::env::temp_dir().join(format!("log-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let data = vec!["Zapret · проверка".into(), "tg://proxy?secret=fake".into()];
        save(&folder, &data).unwrap();
        let read = load(&folder).unwrap();
        assert_eq!(read[0], data[0]);
        assert!(!read.join(" ").contains("fake"));
        assert!(
            !String::from_utf8_lossy(&std::fs::read(folder.join(FILE)).unwrap()).contains("Zapret")
        );
        save(&folder, &[]).unwrap();
        assert!(load(&folder).unwrap().is_empty());
        std::fs::write(folder.join(FILE), b"bad history").unwrap();
        let (mut status, _) = Status::open(&folder);
        status.flush(&folder, &data);
        assert!(status.warning().is_some());
        assert_eq!(std::fs::read(folder.join(FILE)).unwrap(), b"bad history");
        let target = folder.join("proxy.log");
        std::fs::write(
            &target,
            "stats: total=0 active=0\nListening\nhttps://example.test/abc\n",
        )
        .unwrap();
        let last = tail(&target).unwrap();
        assert_eq!(last.len(), 2);
        assert!(!last.join("").contains("example.test"));
        std::fs::remove_file(target).unwrap();
        std::fs::remove_file(folder.join(FILE)).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
}

/// A report can be sent to a third party. Suppress the whole line on any
/// connection data instead of accidentally retaining another field from it.
pub(crate) fn export_line(text: &str) -> String {
    let line = private_line(text);
    let s = line.to_lowercase();
    let user = std::env::var("USERNAME").unwrap_or_default().to_lowercase();
    let private = (!user.is_empty() && s.contains(&user))
        || [
            "\\",
            "@",
            "-----begin",
            "key=",
            "password",
            "token",
            "secret",
            "uuid",
            "auth",
            "ключ=",
            "пароль",
            "vless",
            "vmess",
            "bearer ",
            "socks5:",
            "/users/",
            "/home/",
            "?",
            "=",
        ]
        .iter()
        .any(|v| s.contains(v))
        || s.split_whitespace().any(|token| {
            let word = token.trim_matches(|c: char| {
                matches!(
                    c,
                    '[' | ']' | '(' | ')' | ',' | '!' | '"' | '\'' | '.' | ';'
                )
            });
            word.matches(':').count() >= 3
                || word.starts_with("::")
                || word != "мбит/с" && word.contains('/') && word.chars().any(|c| c.is_alphabetic())
                || word.split('.').count() >= 4
                || word
                    .split('.')
                    .skip(1)
                    .any(|p| p.chars().any(|c| c.is_alphabetic()))
                || word.is_ascii() && word.len() >= 24
        });
    if private {
        let prefix = line
            .split_whitespace()
            .next()
            .filter(|v| {
                v.len() == 8
                    && v.bytes().enumerate().all(|(i, b)| {
                        if i == 2 || i == 5 {
                            b == b':'
                        } else {
                            b.is_ascii_digit()
                        }
                    })
            })
            .unwrap_or("");
        return format!("{prefix}  [Параметры подключения или личные данные скрыты]")
            .trim()
            .to_string();
    }
    line
}
pub(crate) fn matches(tab: usize, line: &str) -> bool {
    let terms: &[&str] = match tab {
        0 => return true,
        1 => &["zapret", "winws", "стратег", "запрет"],
        2 => &["tgwsproxy", "telegram"],
        _ => &[
            "vpn",
            "socks",
            "xray",
            "туннел",
            "подписк",
            "блокировк",
            "киллсвитч",
        ],
    };
    let line = line.to_lowercase();
    terms.iter().any(|s| line.contains(s))
}

#[cfg(test)]
#[test]
fn vpn_speed_is_exportable_without_allowing_paths() {
    let row = "12:01:02  Скорость ↓ 66,1 ↑ 9,5 Мбит/с · VPN";
    assert!(matches(3, row));
    assert_eq!(export_line(row), row);
    assert!(!export_line("VPN · Documents/private").contains("private"));
}
