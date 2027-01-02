//! Hosts mods affect the whole computer and require a separate confirmation.
//! Normal merges preserve unrelated bytes. Only the separate reset/undo
//! dialog can replace an entire file, with a second explicit confirmation.
use crate::{assets, mods, store, zapret};
use std::{
    collections::BTreeMap,
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
};
type Res<T> = Result<T, String>;
const BOM: &[u8] = b"\xef\xbb\xbf";
const BEGIN: &[u8] = b"# >>> Nespamfix Rust Lab managed hosts";
const END: &[u8] = b"# <<< Nespamfix Rust Lab managed hosts";
const BROKEN: &str = "Границы записей Rust в hosts повреждены. Файл не изменён.";
const IO: &str = "Не удалось безопасно заменить hosts. Проверьте права и доступность файла.";
#[path = "hosts_history.rs"]
mod history;
pub(crate) use history::{SavedBlock, apply_archived, apply_copy, saved_block};
pub type Entries = BTreeMap<String, Vec<IpAddr>>;
fn parse(inputs: impl IntoIterator<Item = String>) -> Res<Entries> {
    let mut result = Entries::new();
    let mut total = 0;
    for input in inputs {
        let mut own = Entries::new();
        for (i, line) in input.lines().enumerate() {
            let mut words = line.split('#').next().unwrap_or("").split_whitespace();
            let Some(first) = words.next() else { continue };
            let ip = first
                .parse::<IpAddr>()
                .map_err(|_| format!("Ожидается IP-адрес в строке {}", i + 1))?;
            let mut count = 0;
            for word in words {
                count += 1;
                // Standard hosts packs may contain copies of OS-local aliases.
                // Leave the system aliases alone, and reject any redirection.
                if word.eq_ignore_ascii_case("localhost")
                    || word.eq_ignore_ascii_case("ip6-localhost")
                {
                    if !ip.is_loopback() {
                        return Err("Переопределение localhost запрещено".into());
                    }
                    continue;
                }
                let domain = zapret::domain(word)?;
                let ips = own.entry(domain).or_default();
                if ips.contains(&ip) {
                    continue;
                }
                if ips.len() >= 64
                    || ips.iter().any(|a| {
                        (a.is_loopback() || a.is_unspecified())
                            != (ip.is_loopback() || ip.is_unspecified())
                    })
                {
                    return Err("Для домена указаны несовместимые адреса".into());
                }
                total += 1;
                if total > 32768 {
                    return Err("Слишком много записей hosts".into());
                }
                ips.push(ip);
            }
            if count == 0 {
                return Err(format!("Нет домена в строке {}", i + 1));
            }
        }
        // A single provider can intentionally publish several IPs per domain.
        // Never silently combine conflicting answers from two different mods.
        for (name, ips) in own {
            if let Some(old) = result.get(&name) {
                if old.len() != ips.len() || old.iter().any(|ip| !ips.contains(ip)) {
                    return Err("В разных модах указаны разные IP для одного домена".into());
                }
            } else {
                result.insert(name, ips);
            }
        }
    }
    Ok(result)
}
fn merge(previous: &[u8], items: &Entries) -> Res<Vec<u8>> {
    let source = items
        .iter()
        .flat_map(|(d, ips)| ips.iter().map(|ip| (d.clone(), *ip)))
        .collect::<Vec<_>>();
    merge_block(previous, &source, BEGIN, END)
}
// Upstream lists several addresses for the same Discord domain. This is a
// separate block from custom mods, with the original WPF delimiters.
const STOCK_BEGIN: &[u8] = b"# --- NESPAMFIX / ZAPRET HOSTS BLOCK START ---";
const STOCK_END: &[u8] = b"# --- NESPAMFIX / ZAPRET HOSTS BLOCK END ---";
pub type Stock = Vec<(String, IpAddr)>;
fn merge_block(
    previous: &[u8],
    items: &[(String, IpAddr)],
    begin: &[u8],
    end: &[u8],
) -> Res<Vec<u8>> {
    let names = items
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    if previous.contains(&0) {
        return Err("Формат hosts не поддерживается".into());
    }
    let (bom, body) = match previous.strip_prefix(BOM) {
        Some(body) => (BOM, body),
        None => (&[][..], previous),
    };
    let mut out = bom.to_vec();
    let mut inside = false;
    let mut seen = false;
    for bytes in body.split_inclusive(|c| *c == b'\n') {
        let line = bytes.trim_ascii();
        if line == begin {
            if seen {
                return Err(BROKEN.into());
            }
            inside = true;
            seen = true;
        } else if line == end {
            if !inside {
                return Err(BROKEN.into());
            }
            inside = false;
        } else if !inside {
            if let Ok(existing) = std::str::from_utf8(line) {
                let fields = existing.split('#').next().unwrap_or("").split_whitespace();
                for name in fields.skip(1) {
                    if names.contains(name.trim_end_matches('.').to_ascii_lowercase().as_str()) {
                        return Err("Домен уже записан в hosts вне блока Rust. Существующие записи сохранены.".into());
                    }
                }
            }
            out.extend_from_slice(bytes)
        }
    }
    if inside {
        return Err(BROKEN.into());
    }
    if !items.is_empty() {
        // A missing final newline belongs to the original file. Do not
        // insert a separator that would survive removal of our block.
        let tail = if !out.ends_with(b"\n") {
            out.split_off(bom.len())
        } else {
            Vec::new()
        };
        out.extend_from_slice(begin);
        out.extend_from_slice(b"\r\n");
        for (domain, ip) in items {
            out.extend_from_slice(format!("{ip} {domain}\r\n").as_bytes())
        }
        out.extend_from_slice(end);
        out.extend_from_slice(b"\r\n");
        out.extend(tail);
    }
    Ok(out)
}
pub fn entries(names: &[String]) -> Res<Entries> {
    selected_entries(names, |name| mods::read(&store::root(), 2, name))
}
pub(crate) fn selected_entries(
    names: &[String],
    mut read: impl FnMut(&str) -> Res<String>,
) -> Res<Entries> {
    if names.len() > 4096 {
        return Err(BROKEN.into());
    }
    let mut content = vec![];
    let mut total = 0;
    for name in names {
        mods::valid(name)?;
        let text = read(name)?;
        total += text.len();
        if total > 8 * 1024 * 1024 {
            return Err("Размер модов превышает 8 МБ".into());
        }
        content.push(text)
    }
    let items = parse(content)?;
    if !names.is_empty() && items.is_empty() {
        return Err("Список hosts пуст".into());
    }
    Ok(items)
}
#[path = "hosts_replace.rs"]
mod file_replace;
use file_replace::replace;

fn parse_stock(bytes: &[u8]) -> Res<Stock> {
    let err = "Файл hosts из репозитория не прошёл проверку";
    if bytes.len() > 1024 * 1024 {
        return Err(err.into());
    }
    let mut list = vec![];
    for line in std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
        .map_err(|_| err)?
        .lines()
    {
        let fields = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>();
        if fields.is_empty() {
            continue;
        }
        if fields.len() != 2 || list.len() >= 4096 {
            return Err(err.into());
        }
        let domain = zapret::domain(fields[1])?;
        let addr = fields[0].parse::<std::net::Ipv4Addr>().map_err(|_| err)?;
        if addr.is_private()
            || addr.is_unspecified()
            || addr.is_broadcast()
            || addr.is_loopback()
            || addr.is_multicast()
            || addr.is_link_local()
            || ![
                "telegram.org",
                "telegram.me",
                "telegram.dog",
                "telegram.space",
                "tg.dev",
                "telesco.pe",
                "t.me",
                "discord.com",
                "discordapp.com",
                "discordapp.net",
            ]
            .iter()
            .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
        {
            return Err(err.into());
        }
        list.push((domain, IpAddr::V4(addr)));
    }
    if list.is_empty() {
        return Err(err.into());
    }
    Ok(list)
}
pub fn download() -> Res<Stock> {
    let err = "Не удалось загрузить hosts с GitHub";
    let out=crate::dns::system("curl.exe")?.args(["-q","--silent","--fail","--proto","=https","--max-filesize","1048576","--max-time","18","https://raw.githubusercontent.com/Flowseal/zapret-discord-youtube/refs/heads/main/.service/hosts"]).output().map_err(|_|err)?;
    if !out.status.success() {
        return Err(err.into());
    }
    parse_stock(&out.stdout)
}
pub fn folder() -> Res<PathBuf> {
    system_path()?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| IO.into())
}
pub(crate) fn system_path() -> Res<PathBuf> {
    let file = file_replace::windows_path()?;
    assets::ordinary(&file, false)?;
    if fs::metadata(&file).map_err(|_| IO)?.len() > 8 * 1024 * 1024 {
        return Err("Слишком большой файл hosts".into());
    }
    Ok(file)
}
pub fn check_stock() -> Res<(Stock, bool)> {
    let list = download()?;
    let previous = fs::read(system_path()?).map_err(|_| IO)?;
    let needed = merge_block(&previous, &list, STOCK_BEGIN, STOCK_END)? != previous;
    Ok((list, needed))
}
pub fn apply(items: &Entries) -> Res<String> {
    install(
        |before| merge(before, items),
        items.values().map(Vec::len).sum(),
    )
}
pub fn apply_stock(items: &Stock) -> Res<String> {
    if items.is_empty() {
        return Err("Обновите список hosts ещё раз".into());
    }
    install(
        |before| merge_block(before, items, STOCK_BEGIN, STOCK_END),
        items.len(),
    )
}
fn install(merge: impl FnOnce(&[u8]) -> Res<Vec<u8>>, count: usize) -> Res<String> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Нужны права администратора".into());
    }
    let file = system_path()?;
    let previous = fs::read(&file).map_err(|_| IO)?;
    let merged = merge(&previous)?;
    if merged == previous {
        return Ok("Записи hosts уже совпадают".into());
    }
    store::save(
        &store::root().join("hosts.before.dat"),
        &store::dpapi(&previous, true)?,
    )?;
    replace(&file, &previous, &merged)?;
    let linked = history::note_change(&file, &previous, &merged).is_ok();
    let _ = crate::dns::flush();
    Ok(if linked {
        format!("Файл hosts обновлён · {count} записей")
    } else {
        "Файл hosts заменён. История изменений недоступна".into()
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stock_preserves_mods_and_multi_ip() {
        let before = b"# my hosts\r\n127.0.0.1 localhost\r\n";
        let mods = merge(before, &parse(["192.0.2.1 custom.test".into()]).unwrap()).unwrap();
        let data =
            parse_stock(b"162.159.137.232 discord.com\n162.159.128.233 discord.com\n").unwrap();
        assert_eq!(data.len(), 2);
        let remote = merge_block(&mods, &data, STOCK_BEGIN, STOCK_END).unwrap();
        assert_eq!(
            merge_block(&remote, &data, STOCK_BEGIN, STOCK_END).unwrap(),
            remote
        );
        assert!(remote.starts_with(&mods));
        assert_eq!(
            merge_block(&remote, &[], STOCK_BEGIN, STOCK_END).unwrap(),
            mods
        );
        assert!(parse_stock(b"127.0.0.1 discord.com").is_err());
        assert!(parse_stock(b"1.2.3.4 notdiscord.com").is_err());
        assert!(merge_block(STOCK_BEGIN, &data, STOCK_BEGIN, STOCK_END).is_err());
    }
    #[test]
    fn provider_addresses_coexist_without_rewriting_system_aliases() {
        let text="127.0.0.1 localhost\n::1 ip6-localhost\n192.0.2.1 demo.test\n192.0.2.2 demo.test\n::ffff:c000:201 demo.test".to_owned();
        let data = parse([text.clone(), text.clone()]).unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data["demo.test"].len(), 3);
        let before = b"127.0.0.1 localhost\r\n";
        let after = merge(before, &data).unwrap();
        assert!(after.starts_with(before));
        assert_eq!(merge(&after, &data).unwrap(), after);
        assert!(parse([text, "192.0.2.7 demo.test".into()]).is_err());
        assert!(parse(["192.0.2.1 localhost".into()]).is_err());
    }
    #[test]
    fn managed_blocks_leave_bom_and_unterminated_lines_intact() {
        let own = parse(["127.0.0.1 local-alias.test".into()]).unwrap();
        let other = [("stock.test".to_owned(), "192.0.2.18".parse().unwrap())];
        for before in [
            b"# no final newline".as_slice(),
            b"# one line\r\n# last line without end",
            b"\xef\xbb\xbf# utf8 comment",
            b"\xef\xbb\xbf# comment\r\n",
            b"\xef\xbb\xbf",
            b"\x80\r\n\xfa",
        ] {
            let custom = merge(before, &own).unwrap();
            assert_eq!(merge(&custom, &own).unwrap(), custom);
            let mixed = merge_block(&custom, &other, STOCK_BEGIN, STOCK_END).unwrap();
            assert_eq!(mixed.starts_with(BOM), before.starts_with(BOM));
            let original = merge_block(
                &merge(&mixed, &Entries::new()).unwrap(),
                &[],
                STOCK_BEGIN,
                STOCK_END,
            )
            .unwrap();
            assert_eq!(original, before);
            assert_eq!(
                merge_block(&mixed, &[], STOCK_BEGIN, STOCK_END).unwrap(),
                custom
            );
        }
        assert!(merge(b"\xef\xbb\xbf192.0.2.1 LOCAL-ALIAS.TEST", &own).is_err());
    }
    #[test]
    fn hosts_roundtrip_isolated_file() {
        use std::io::Write;
        let previous = b"# owner \xff\r\n127.0.0.1 localhost\r\n";
        let map = parse(["192.0.2.1 a.test b.test # lab\n::1 c.test".into()]).unwrap();
        let data = merge(previous, &map).unwrap();
        assert_eq!(merge(&data, &map).unwrap(), data);
        assert_eq!(merge(&data, &BTreeMap::new()).unwrap(), previous);
        assert!(merge(BEGIN, &map).is_err());
        assert!(merge(END, &map).is_err());
        assert!(merge(b"192.0.2.1 A.test\n", &map).is_err());
        assert!(parse(["127.0.0.1 a.test\n192.0.2.1 a.test".into()]).is_err());
        let file = std::env::temp_dir().join(format!("nf-{}-hosts.fixture", std::process::id()));
        fs::File::create_new(&file)
            .unwrap()
            .write_all(previous)
            .unwrap();
        replace(&file, previous, &data).unwrap();
        assert_eq!(fs::read(&file).unwrap(), data);
        assert!(replace(&file, previous, &data).is_err());
        fs::remove_file(&file).unwrap();
    }
}

// The WPF 403 template also contains static Telegram and GitHub addresses.
// Explicitly distinguish that option from an empty Windows hosts file.
const RESET_WPF: &str = include_str!("../data/hosts-reset-wpf403.txt");
const RESET_BACKUP: &str = "hosts.before-reset.dat";
const RESET_ERR: &str = "Нет подходящей копии hosts. Проверьте, не изменился ли текущий файл.";
fn template(wpf: bool) -> &'static [u8] {
    if wpf {
        RESET_WPF.as_bytes()
    } else {
        RESET_WPF
            .split_once("149.154.167.220")
            .unwrap()
            .0
            .as_bytes()
    }
}
pub struct Reset {
    before: Vec<u8>,
    replacement: Vec<u8>,
    undo: bool,
    pub names: Vec<String>,
    pub rows: usize,
}
impl Reset {
    fn prepare(file: &Path, backup: &Path, undo: bool, wpf: bool) -> Res<Self> {
        assets::ordinary(file, false)?;
        if fs::metadata(file).map_err(|_| IO)?.len() > 8 * 1024 * 1024 {
            return Err(IO.into());
        }
        let before = fs::read(file).map_err(|_| IO)?;
        let rows = before
            .split(|b| *b == b'\n')
            .filter(|l| {
                l.iter()
                    .find(|b| !b.is_ascii_whitespace())
                    .is_some_and(|b| *b != b'#')
            })
            .count();
        let (replacement, names) = if undo {
            assets::ordinary(backup, false).map_err(|_| RESET_ERR)?;
            if fs::metadata(backup).map_err(|_| RESET_ERR)?.len() > 10 * 1024 * 1024 {
                return Err(RESET_ERR.into());
            }
            let saved = store::dpapi(&fs::read(backup).map_err(|_| RESET_ERR)?, false)?;
            let len = u32::from_le_bytes(
                saved
                    .get(..4)
                    .ok_or(RESET_ERR)?
                    .try_into()
                    .map_err(|_| RESET_ERR)?,
            ) as usize;
            if len > 1024 * 1024 {
                return Err(RESET_ERR.into());
            }
            let (with, names): (bool, Vec<String>) =
                serde_json::from_slice(saved.get(4..4 + len).ok_or(RESET_ERR)?)
                    .map_err(|_| RESET_ERR)?;
            if before != template(with)
                || names.len() > 4096
                || names.iter().any(|name| mods::valid(name).is_err())
            {
                return Err(RESET_ERR.into());
            }
            (saved[4 + len..].to_vec(), names)
        } else {
            (template(wpf).to_vec(), vec![])
        };
        if before == replacement {
            return Err("Файл hosts уже совпадает с шаблоном".into());
        }
        if replacement.len() > 8 * 1024 * 1024 {
            return Err(IO.into());
        }
        Ok(Self {
            before,
            replacement,
            undo,
            names,
            rows,
        })
    }
    pub fn preview(undo: bool, wpf: bool) -> Res<Self> {
        Self::prepare(
            &system_path()?,
            &store::root().join(RESET_BACKUP),
            undo,
            wpf,
        )
    }
    pub fn has_backup() -> bool {
        assets::ordinary(&store::root().join(RESET_BACKUP), false).is_ok()
    }
    fn commit_at(&self, file: &Path, backup: &Path, active: &[String]) -> Res<()> {
        assets::ordinary(file, false)?;
        if fs::read(file).map_err(|_| IO)? != self.before {
            return Err("Файл hosts изменился после предпросмотра".into());
        }
        if !self.undo {
            let meta = serde_json::to_vec(&(self.replacement == template(true), active))
                .map_err(|_| IO)?;
            if meta.len() > 1024 * 1024
                || active.len() > 4096
                || active.iter().any(|name| mods::valid(name).is_err())
            {
                return Err(IO.into());
            }
            let mut plain = (meta.len() as u32).to_le_bytes().to_vec();
            plain.extend(meta);
            plain.extend(&self.before);
            let encrypted = store::dpapi(&plain, true)?;
            if backup.try_exists().map_err(|_| IO)? {
                assets::ordinary(backup, false)?
            }
            store::save(backup, &encrypted)?;
            if store::dpapi(&fs::read(backup).map_err(|_| IO)?, false)? != plain {
                return Err(IO.into());
            }
        }
        replace(file, &self.before, &self.replacement)
    }
    pub fn commit(self, active: &[String]) -> Res<String> {
        if crate::updates::isolated_guest() || !crate::tunnel::admin() {
            return Err("Нужны права администратора".into());
        }
        self.commit_at(&system_path()?, &store::root().join(RESET_BACKUP), active)?;
        let _ = crate::dns::flush();
        Ok(if self.undo {
            "Файл hosts восстановлен из копии"
        } else {
            "Файл hosts пересоздан. Моды hosts выключены"
        }
        .into())
    }
}
#[cfg(test)]
mod reset_tests {
    use super::*;
    #[test]
    fn reset_roundtrip_is_local_versioned_and_keeps_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "hosts-roundtrip-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("hosts-test");
        let backup = dir.join(RESET_BACKUP);
        let before = b"# my app\r\n127.0.0.1 local.invalid\r\n# non utf-8 \xfc\r\n";
        let names = vec!["Example".to_string()];
        fs::write(&file, before).unwrap();
        for wpf in [false, true] {
            let p = Reset::prepare(&file, &backup, false, wpf).unwrap();
            assert_eq!(p.rows, 1);
            fs::write(&file, "different").unwrap();
            assert!(p.commit_at(&file, &backup, &names).is_err());
            fs::write(&file, before).unwrap();
            p.commit_at(&file, &backup, &names).unwrap();
            assert_eq!(fs::read(&file).unwrap(), template(wpf));
            assert_ne!(fs::read(&backup).unwrap(), before);
            let r = Reset::prepare(&file, &backup, true, false).unwrap();
            assert_eq!(r.names, names);
            assert_eq!(r.rows, if wpf { 36 } else { 0 });
            fs::write(&file, "new local address").unwrap();
            assert!(Reset::prepare(&file, &backup, true, false).is_err());
            fs::write(&file, template(wpf)).unwrap();
            r.commit_at(&file, &backup, &[]).unwrap();
            assert_eq!(fs::read(&file).unwrap(), before);
        }
        fs::remove_file(backup).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

/// Return only the presence of the supplied report hosts. Never include a
/// user's file or any local mappings in an exported support report.
pub(crate) fn presence<const N: usize>(names: [&str; N]) -> [Option<bool>; N] {
    let Some(bytes) = system_path().ok().and_then(|path| fs::read(path).ok()) else {
        return [None; N];
    };
    let mut seen = [Some(false); N];
    for line in String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let mut tokens = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace();
        if tokens
            .next()
            .and_then(|s| s.parse::<std::net::IpAddr>().ok())
            .is_none()
        {
            continue;
        }
        for word in tokens {
            for (i, &name) in names.iter().enumerate() {
                if name.eq_ignore_ascii_case(word.trim_end_matches('.')) {
                    seen[i] = Some(true)
                }
            }
        }
    }
    seen
}
