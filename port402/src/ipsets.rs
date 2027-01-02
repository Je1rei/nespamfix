//! Optional data-only update, initiated by the address list button.
//! The pinned package is immutable. A running strategy keeps its own copy.
use crate::{assets, dns, store};
use std::{fs, net::IpAddr, path::Path};
pub(crate) const NAME: &str = "ipset-downloaded.txt";
pub(crate) const NAME_V1: &str = "ipset-downloaded-v1.txt";
pub fn name(v2: bool) -> &'static str {
    if v2 { NAME } else { NAME_V1 }
}
const SOURCE: &str = "https://raw.githubusercontent.com/Flowseal/zapret-discord-youtube/refs/heads/main/.service/ipset-service.txt";
const INVALID: &str = "Список IP-адресов повреждён. Используйте обновление списка.";
const FAILED: &str = "Не удалось обновить список IP. Прежняя версия сохранена.";
pub(crate) fn validate(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(INVALID.into());
    }
    let mut result = String::new();
    for line in std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map_err(|_| INVALID)?
        .lines()
    {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (addr, bits) = line
            .split_once('/')
            .map_or((line, None), |(a, b)| (a, Some(b)));
        let addr = addr.parse::<IpAddr>().map_err(|_| INVALID)?;
        if let Some(bits) = bits {
            let bits = bits.parse::<u8>().map_err(|_| INVALID)?;
            if bits == 0 || bits > if addr.is_ipv4() { 32 } else { 128 } {
                return Err(INVALID.into());
            }
            result.push_str(&format!("{addr}/{bits}\n"));
        } else {
            result.push_str(&format!("{addr}\n"))
        }
    }
    if result.is_empty() {
        return Err(INVALID.into());
    }
    Ok(result)
}
pub fn read(profile: &Path, v2: bool) -> Result<Option<String>, String> {
    let file = profile.join(name(v2));
    if !file.try_exists().map_err(|_| INVALID)? {
        return Ok(None);
    }
    assets::ordinary(profile, true)?;
    assets::ordinary(&file, false)?;
    if fs::metadata(&file).map_err(|_| INVALID)?.len() > 4 * 1024 * 1024 {
        return Err(INVALID.into());
    }
    validate(&fs::read(file).map_err(|_| INVALID)?).map(Some)
}
pub fn summary(v2: bool) -> Result<(usize, String), String> {
    let profile = store::root();
    let (path, count) = if let Some(text) = read(&profile, v2)? {
        (profile.join(name(v2)), text.lines().count())
    } else {
        let lists = crate::zapret::verify(v2)?.join("lists");
        let p = lists.join("ipset-all.txt.backup");
        let path = if p.is_file() {
            p
        } else {
            lists.join("ipset-all.txt")
        };
        assets::ordinary(&path, false)?;
        let text = validate(&fs::read(&path).map_err(|_| INVALID)?)?;
        (path, text.lines().count())
    };
    let meta = fs::metadata(path).map_err(|_| INVALID)?;
    Ok((count, assets::local_stamp(&meta, false)))
}
pub struct Download {
    pub count: usize,
    pub before: Option<String>,
    current: String,
    pub v2: bool,
}
impl Download {
    pub fn undo(&self, root: &Path) -> Result<(), String> {
        if read(root, self.v2)?.as_ref() != Some(&self.current) {
            return Err("Файл уже изменился. Повторите проверку.".into());
        }
        let path = root.join(name(self.v2));
        if let Some(text) = &self.before {
            store::save(&path, text.as_bytes())
        } else {
            fs::remove_file(path).map_err(|_| "Не удалось вернуть список из комплекта".into())
        }
    }
}
pub fn update(v2: bool) -> Result<Download, String> {
    let profile = store::root();
    assets::ordinary(&profile, true)?;
    let result = dns::system("curl.exe")?
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--max-filesize",
            "4194304",
            "--max-time",
            "24",
            SOURCE,
        ])
        .output()
        .map_err(|_| FAILED)?;
    if !result.status.success() {
        return Err(FAILED.into());
    }
    let text = validate(&result.stdout)?;
    let n = text.lines().count();
    if n < 100 {
        return Err(FAILED.into());
    }
    let before = read(&profile, v2)?;
    store::save(&profile.join(name(v2)), text.as_bytes())?;
    Ok(Download {
        count: n,
        before,
        current: text,
        v2,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_only_addresses_and_masks() {
        assert_eq!(
            validate(b"# comment\n192.0.2.0/24\r\n2001:db8::1").unwrap(),
            "192.0.2.0/24\n2001:db8::1\n"
        );
        for bad in [
            "",
            "--anything",
            "0.0.0.0/0",
            "::/0",
            "host",
            "127.0.0.1/33",
            "127.0.0.1 -x",
            "192.0.2.0/1/1",
        ] {
            assert!(validate(bad.as_bytes()).is_err())
        }
    }
}
