use crate::vpn::{self, Subscription};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

pub fn root() -> PathBuf {
    if let Some(path)=crate::classic::root(){return path.to_owned()}
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("NespamfixRust402")
}
pub fn save(path: &Path, data: &[u8]) -> Result<(), String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{id}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&tmp).map_err(|_| "Не удалось создать временный файл")?;
    let result = f.write_all(data).and_then(|_| f.sync_all());
    drop(f);
    if result.and_then(|_| fs::rename(&tmp, path)).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err("Не удалось сохранить данные профиля".into());
    }
    Ok(())
}
pub(crate) fn dpapi(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    protected_bytes(data,protect,16*1024*1024)
}
pub(crate) fn protected_bytes(data:&[u8], protect:bool, limit:usize)->Result<Vec<u8>,String>{
    if data.is_empty() || data.len() > limit {
        return Err("Некорректный размер профиля".into());
    }
    let blob = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut dst = CRYPT_INTEGER_BLOB::default();
    // DPAPI reads the input synchronously and returns a LocalAlloc buffer owned by us.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &blob,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &blob,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        };
        if ok == 0 || dst.pbData.is_null() {
            return Err("Профиль недоступен для этой учётной записи Windows".into());
        }
        let result = std::slice::from_raw_parts(dst.pbData, dst.cbData as usize).to_vec();
        LocalFree(dst.pbData.cast());
        Ok(result)
    }
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Group {
    pub sub: Subscription,
    pub source: Option<String>,
    pub selected: usize,
    #[serde(default)]
    pub updated: u64,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Account {
    // The active group retains the field names used by older RustLab profiles.
    #[serde(flatten)]
    pub current: Group,
    #[serde(default)]
    pub others: Vec<Group>,
    #[serde(default)]
    pub imported: Option<vpn::Routing>,
}
impl std::ops::Deref for Account {
    type Target = Group;
    fn deref(&self) -> &Group {
        &self.current
    }
}
impl std::ops::DerefMut for Account {
    fn deref_mut(&mut self) -> &mut Group {
        &mut self.current
    }
}
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Group {
    fn matching(&self, g: &Self) -> bool {
        match (&self.source, &g.source) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.sub.profiles == g.sub.profiles,
            _ => false,
        }
    }
    fn keep_selection(&mut self, old: &Self) {
        let prev = &old.sub.profiles[old.selected];
        self.selected =
            self.sub
                .profiles
                .iter()
                .position(|p| p == prev)
                .or_else(|| {
                    self.sub.profiles.iter().position(|p| {
                        p.host == prev.host && p.port == prev.port && p.name == prev.name
                    })
                })
                .or_else(|| self.sub.profiles.iter().position(|p| p.name == prev.name))
                .unwrap_or(0);
    }
    pub fn standalone(&self) -> bool {
        self.source.is_none()
            && self.sub.title.is_none()
            && self.sub.routing.is_none()
            && self.sub.details == vpn::Details::default()
    }
    pub fn label(&self) -> String {
        self.sub
            .title
            .clone()
            .or_else(|| {
                self.source
                    .as_deref()
                    .and_then(vpn::website)
                    .and_then(|u| u.host_str().map(str::to_owned))
            })
            .unwrap_or_else(|| "Отдельные профили".into())
    }
    pub fn due(&self, hours: u64) -> Option<&str> {
        self.source
            .as_deref()
            .filter(|_| now().saturating_sub(self.updated) >= hours.clamp(1, 12) * 3600)
    }
}
impl Account {
    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        std::iter::once(&self.current).chain(&self.others)
    }
    pub fn rules(&self) -> Option<&vpn::Routing> {
        self.imported.as_ref().or(self.sub.routing.as_ref())
    }
    pub fn incorporate(&mut self, old: &Self) {
        self.imported = old.imported.clone();
        for g in old.groups() {
            if !self.current.matching(g) {
                self.others.push(g.clone())
            }
        }
        self.combine_standalone()
    }
    fn combine_standalone(&mut self) {
        let mut first = self.current.standalone().then_some(0);
        let mut j = 0;
        while j < self.others.len() {
            if !self.others[j].standalone() {
                j += 1;
                continue;
            }
            let Some(i) = first else {
                first = Some(j + 1);
                j += 1;
                continue;
            };
            let other = self.others.remove(j);
            let target = if i == 0 {
                &mut self.current
            } else {
                &mut self.others[i - 1]
            };
            for profile in other.sub.profiles {
                if !target.sub.profiles.contains(&profile) {
                    target.sub.profiles.push(profile)
                }
            }
        }
    }
    pub fn choose(&mut self, group: usize, index: usize) -> bool {
        if !self
            .groups()
            .nth(group)
            .is_some_and(|g| index < g.sub.profiles.len())
        {
            return false;
        }
        if group != 0 && !self.select_group(group - 1) {
            return false;
        }
        self.selected = index;
        true
    }
    /// Propose the edit without touching storage, including removal of the last profile.
    pub fn removing(&self, index: usize, row: Option<usize>) -> Result<Option<Self>, String> {
        const BAD: &str = "Список серверов изменился";
        let mut next = self.clone();
        let g = if index == 0 {
            &mut next.current
        } else {
            next.others.get_mut(index - 1).ok_or(BAD)?
        };
        if let Some(i) = row {
            if g.source.is_some() || i >= g.sub.profiles.len() {
                return Err(BAD.into());
            }
            g.sub.profiles.remove(i);
            if !g.sub.profiles.is_empty() {
                g.selected = if g.selected == i {
                    0
                } else if g.selected > i {
                    g.selected - 1
                } else {
                    g.selected
                };
                return Ok(Some(next));
            }
        }
        if index == 0 {
            if next.others.is_empty() {
                return Ok(None);
            }
            next.current = next.others.remove(0);
        } else {
            next.others.remove(index - 1);
        }
        Ok(Some(next))
    }
    pub fn refresh(&mut self, mut fresh: Group) -> bool {
        for g in std::iter::once(&mut self.current).chain(&mut self.others) {
            if fresh.source.is_some() && g.matching(&fresh) && fresh.updated >= g.updated {
                fresh.keep_selection(g);
                *g = fresh;
                return true;
            }
        }
        false
    }
    pub fn select_group(&mut self, i: usize) -> bool {
        let Some(g) = self.others.get_mut(i) else {
            return false;
        };
        std::mem::swap(g, &mut self.current);
        true
    }
    pub fn remove_current(mut self) -> Result<Option<Self>, String> {
        if self.others.is_empty() {
            if crate::classic::root().is_some() {
                // A sealed null is an intentional deletion. A missing file is data loss.
                save(&root().join("servers.dat"), &dpapi(b"null", true)?)?;
                return Ok(None);
            }
            fs::remove_file(root().join("servers.dat"))
                .map_err(|_| "Не удалось удалить подписку")?;
            return Ok(None);
        }
        self.current = self.others.remove(0);
        self.save()?;
        Ok(Some(self))
    }
    pub fn save(&self) -> Result<(), String> {
        let data = serde_json::to_vec(self).map_err(|_| "Не удалось записать профиль")?;
        save(&root().join("servers.dat"), &dpapi(&data, true)?)
    }
    pub fn load() -> Result<Option<Self>, String> {
        let path = root().join("servers.dat");
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read(path).map_err(|_| "Не удалось прочитать профиль")?;
        let plain = dpapi(&data, false)?;
        if crate::classic::root().is_some() && plain == b"null" {
            return Ok(None);
        }
        let mut a: Self = serde_json::from_slice(&plain).map_err(|_| "Профиль повреждён")?;
        if a.groups().any(|g| g.selected >= g.sub.profiles.len()) {
            return Err("Сервер не найден".into());
        }
        if crate::classic::root().is_none(){ a.combine_standalone(); }
        Ok(Some(a))
    }
    pub fn import(input: String) -> Result<Self, String> {
        let text = input.trim();
        let (sub, source) = if text.starts_with("https://") {
            let (body, header) = download(text)?;
            (vpn::parse_response(&body, header)?, Some(text.to_owned()))
        } else {
            (vpn::parse_subscription(text, None)?, None)
        };
        if sub.profiles.is_empty() {
            return Err("Список серверов пуст".into());
        }
        Ok(Self {
            current: Group {
                sub,
                source,
                selected: 0,
                updated: now(),
            },
            others: Vec::new(),
            imported: None,
        })
    }
}
fn download(text: &str) -> Result<(String, vpn::Headers), String> {
    let url = url::Url::parse(text).map_err(|_| "Некорректная ссылка подписки")?;
    if text.len() > 8192
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host().is_none()
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\'))
    {
        return Err("Некорректная ссылка подписки".into());
    }
    // Avoid exposing the subscription URL in the process command line, log or a file.
    let mut child = Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows")?).join("System32/curl.exe"),
    )
    .args([
        "-q",
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        "20",
        "--max-filesize",
        "2097152",
        "--suppress-connect-headers",
        "--include",
        "--user-agent",
        "Nespamfix/1.2.1.412",
        "--config",
        "-",
    ])
    .creation_flags(0x08000000)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .map_err(|_| "Недоступен curl Windows")?;
    writeln!(
        child.stdin.take().ok_or("Нет канала загрузки")?,
        "url = \"{}\"",
        url.as_str()
    )
    .map_err(|_| "Ошибка загрузки")?;
    let out = child.wait_with_output().map_err(|_| "Ошибка загрузки")?;
    if !out.status.success() {
        return Err("Не удалось загрузить подписку по HTTPS".into());
    }
    parse_http(&out.stdout)
}
// Only an interim response can precede the final set of headers. A string
// beginning with "HTTP/" in the actual body cannot become metadata.
fn parse_http(raw: &[u8]) -> Result<(String, vpn::Headers), String> {
    let mut body = std::str::from_utf8(raw).map_err(|_| "Подписка не в UTF-8")?;
    for _ in 0..5 {
        let (h, b) = body
            .split_once("\r\n\r\n")
            .ok_or("Ответ сервера повреждён")?;
        let mut lines = h.lines();
        let status = lines
            .next()
            .filter(|s| s.starts_with("HTTP/"))
            .ok_or("Некорректный ответ подписки")?;
        let code = status
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or("Нет кода ответа сервера")?;
        if (100..200).contains(&code) {
            body = b;
            continue;
        }
        if !(200..300).contains(&code) {
            return Err(format!("Сервер подписки вернул HTTP {code}"));
        }
        let mut headers = vpn::Headers::new();
        for (k, v) in lines.filter_map(|s| s.split_once(':')) {
            vpn::metadata(&mut headers, k, v)
        }
        return Ok((b.to_string(), headers));
    }
    Err("Ответ подписки не завершён".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn subscription_response_boundaries() {
        let(body,h)=super::parse_http(b"HTTP/1.1 103 Early\r\nannounce: wrong\r\n\r\nHTTP/2 200\r\nprofile-title: Remote\r\nSet-cookie: secret\r\n\r\nHTTP/2 200\r\nannounce: spoof\r\n\r\nbody").unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h["profile-title"], "Remote");
        assert!(body.starts_with("HTTP/2"));
        assert!(
            super::parse_http(b"HTTP/1.1 302 Moved\r\nLocation: https://another.example\r\n\r\n")
                .is_err()
        );
        assert!(super::download("https://account:pass@bad.invalid/sub").is_err());
    }
    #[test]
    fn private_profile() {
        let sample = b"fake-local-profile-402";
        let bytes = super::dpapi(sample, true).unwrap();
        assert_ne!(bytes, sample);
        assert_eq!(super::dpapi(&bytes, false).unwrap(), sample);
        assert!(super::dpapi(&bytes[..8], false).is_err());
    }
}

#[cfg(test)]
mod guest {
    use super::*;
    #[test]
    fn encrypted_account_roundtrip() {
        let a = Account::import(
            "vless://00000000-0000-4000-8000-000000000001@127.0.0.1:1#Lab%20402".to_owned(),
        )
        .unwrap();
        let data = serde_json::to_vec(&a).unwrap();
        let cipher = dpapi(&data, true).unwrap();
        let decoded: Account = serde_json::from_slice(&dpapi(&cipher, false).unwrap()).unwrap();
        assert_eq!(decoded.sub.profiles[0].name, "Lab 402");
    }
    #[test]
    fn groups_survive_reordering_and_refresh() {
        let one =
            Account::import("vless://00000000-0000-4000-8000-000000000001@127.0.0.1:1#A".into())
                .unwrap();
        let mut two =
            Account::import("vless://00000000-0000-4000-8000-000000000002@127.0.0.1:2#B".into())
                .unwrap();
        let legacy = serde_json::to_value(&one.current).unwrap();
        let one = serde_json::from_value::<Account>(legacy).unwrap();
        two.source = Some("https://example.invalid/sub".into());
        two.updated = 0;
        assert!(two.due(6).is_some());
        two.incorporate(&one);
        assert!(two.select_group(0));
        assert_eq!(two.sub.profiles[0].name, "A");
        let mut newer = two.others[0].clone();
        newer.sub.profiles.insert(0, one.sub.profiles[0].clone());
        newer.updated = now();
        assert!(two.refresh(newer));
        assert_eq!(two.selected, 0);
        assert_eq!(two.others[0].selected, 1);
        assert!(two.others[0].due(6).is_none());
        let mut repeated = one.clone();
        repeated.incorporate(&two);
        assert_eq!(repeated.others.len(), 1);
    }
    #[test]
    fn subscription_groups_choose_and_remove_independently() {
        let make = |i: usize| {
            Account::import(format!(
                "vless://00000000-0000-4000-8000-000000000001@127.0.0.1:{i}#Item{i}"
            ))
            .unwrap()
        };
        let mut a = make(2);
        a.incorporate(&make(1));
        assert_eq!(a.groups().count(), 1);
        assert_eq!(a.sub.profiles.len(), 2);
        let mut b = make(3);
        b.source = Some("https://lab.invalid/test".into());
        b.incorporate(&a);
        assert_eq!(b.groups().count(), 2);
        assert_eq!(b.label(), "lab.invalid");
        assert!(b.removing(0, Some(0)).is_err());
        let mut c = b.removing(1, Some(0)).unwrap().unwrap();
        assert_eq!(c.sub.profiles[0].name, "Item3");
        assert!(c.choose(1, 0));
        assert_eq!(c.sub.profiles[0].name, "Item1");
        assert!(!c.choose(0, 99));
        assert_eq!(c.groups().count(), 2);
        let c = c.removing(1, None).unwrap().unwrap();
        assert!(c.removing(0, Some(0)).unwrap().is_none());
        let mut d = make(6);
        d.source = b.source.clone();
        d.sub.profiles[0].name = "Item3".into();
        d.sub.profiles.insert(0, make(4).sub.profiles[0].clone());
        assert!(b.refresh(d.current));
        assert_eq!(b.selected, 1);
        let mut single = make(1);
        single.incorporate(&a);
        assert_eq!(single.sub.profiles.len(), 2);
        assert_eq!(single.sub.profiles[single.selected].name, "Item1");
    }
    #[test]
    #[ignore = "Fictional group metadata, local-only demo addresses in the UI guest"]
    fn vm_server_examples() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let parent = root().parent().unwrap().to_path_buf();
        assert!(
            parent
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesViewGroups")
        );
        assert_eq!(parent, std::env::current_dir().unwrap());
        assert!(!root().join("servers.dat").exists());
        let make = |i: u16, title: &str| {
            format!("vless://00000000-0000-4000-8000-000000000001@127.0.0.1:{i}#{title}")
        };
        let mut a =
            Account::import(format!("{}\n{}", make(1, "Harbour"), make(2, "Quartz"))).unwrap();
        let demo = Account::import(make(3, "Museum")).unwrap();
        a.incorporate(&demo);
        let mut group=Account::import(format!("#profile-title: Nord Lab\n#announce: Новые серверы добавляются автоматически.\n#profile-web-page-url: https://website.invalid/sub\n#subscription-userinfo: upload=1073741824; download=2147483648; total=10737418240\n#profile-update-interval: 12\n{}\n{}",make(4,"Glacier"),make(5,"Tundra"))).unwrap();
        group.source = Some("https://lab.invalid/test".into());
        group.incorporate(&a);
        group.save().unwrap();
        assert_eq!(group.groups().count(), 2);
        assert_eq!(group.others[0].sub.profiles.len(), 3);
    }
    #[test]
    #[ignore = "Read only the synthetic group selection from this test directory"]
    fn vm_check_selection() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        assert!(
            root()
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesViewGroups")
        );
        let a = Account::load().unwrap().unwrap();
        assert_eq!(
            a.sub.profiles[a.selected].name,
            std::env::var("LAB_CHOICE").unwrap()
        );
        assert_eq!(
            a.groups().count(),
            std::env::var("LAB_GROUPS")
                .unwrap()
                .parse::<usize>()
                .unwrap()
        );
        assert_eq!(
            a.groups().map(|g| g.sub.profiles.len()).sum::<usize>(),
            std::env::var("LAB_COUNT")
                .unwrap()
                .parse::<usize>()
                .unwrap()
        );
    }
    #[test]
    fn status_and_connections() {
        let _ = crate::diagnostics::status();
        for (name, remote, local) in crate::connections::snapshot() {
            assert!(!name.contains(['\\', '/']));
            assert!(remote + local > 0)
        }
    }
    #[test]
    #[ignore = "Interactive lab fixture only"]
    fn prepare_isolated_gui() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        assert!(root().parent().unwrap().join("smoke.ps1").exists());
        assert!(!root().exists());
        fs::create_dir(&root()).unwrap();
        let a = Account::import(
            "vless://00000000-0000-4000-8000-000000000001@127.0.0.1:1#Lab%20402".into(),
        )
        .unwrap();
        a.save().unwrap();
        let stored = Account::load().unwrap().unwrap();
        assert_eq!(stored.sub.profiles[0].host, "127.0.0.1");
    }
}
