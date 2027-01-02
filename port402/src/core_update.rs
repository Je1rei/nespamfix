//! The upstream Xray is eligible for the loopback SOCKS server only. System
//! VPN, WFP, Relay and live rules stay on the Nespamfix-patched executable.
#[path = "core_binding.rs"]
mod binding;
use super::{BAD, CANCEL, IO, Res, Stage, assets, fetch, sha, store, unpack, versions_dir};
use crate::versions::{CORE_VERSION, numeric_tag};
pub(crate) use binding::{SocksCore, SystemCore, system_executable};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const REPO: &str = "XTLS/Xray-core";
const FILE: &str = "Xray-windows-64.zip";
pub(super) const MARKER: &str = "socks-core.json";
const MANIFEST: &str = "Не удалось проверить источник ядра. Выполните проверку обновлений или верните встроенную версию.";
const INVALID: &str = "Проверка Xray не пройдена. Выбор ядра не изменён.";
const REQUIRED: [&str; 6] = [
    "xray.exe",
    "wintun.dll",
    "geoip.dat",
    "geosite.dat",
    "LICENSE",
    "LICENSE-Wintun",
];
const LIMIT: u64 = 128 * 1024 * 1024;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Package {
    pub version: String,
    digest: String,
    size: u64,
}
impl Package {
    fn url(&self) -> String {
        format!(
            "https://github.com/{REPO}/releases/download/v{}/{FILE}",
            self.version
        )
    }
    fn trusted(&self) -> bool {
        pinned().contains(self) || seen().read().is_ok_and(|v| v.contains(self))
    }
    fn validate(&self, data: &[u8]) -> Res<()> {
        if !self.trusted() || data.len() as u64 != self.size || sha(data) != self.digest {
            return Err(BAD.into());
        }
        Ok(())
    }
}
fn pinned() -> &'static [Package] {
    static KNOWN: OnceLock<Vec<Package>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        serde_json::from_slice(include_bytes!("../data/xray-pins.json"))
            .expect("verified Xray releases")
    })
}
fn seen() -> &'static RwLock<Vec<Package>> {
    static ONLINE: OnceLock<RwLock<Vec<Package>>> = OnceLock::new();
    ONLINE.get_or_init(Default::default)
}
fn parse(raw: &[u8]) -> Res<Package> {
    let row: super::Row = serde_json::from_slice(raw).map_err(|_| MANIFEST)?;
    if row.draft || row.prerelease {
        return Err(MANIFEST.into());
    }
    let version = row.tag_name.strip_prefix('v').ok_or(MANIFEST)?;
    let [a, b, c] = numeric_tag(version).ok_or(MANIFEST)?;
    if version != format!("{a}.{b}.{c}") {
        return Err(MANIFEST.into());
    }
    let mut assets = row.assets.into_iter().filter(|v| v.name == FILE);
    let a = assets.next().ok_or(MANIFEST)?;
    if assets.next().is_some() || a.size == 0 || a.size > LIMIT || a.state != "uploaded" {
        return Err(MANIFEST.into());
    }
    let digest = a
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(MANIFEST)?;
    let item = Package {
        version: version.into(),
        digest: digest.to_ascii_lowercase(),
        size: a.size,
    };
    if a.browser_download_url != item.url()
        || pinned()
            .iter()
            .any(|r| r.version == item.version && r != &item)
    {
        return Err(MANIFEST.into());
    }
    Ok(item)
}
fn verify_online(tag: Option<&str>, stop: &AtomicBool) -> Res<Package> {
    let endpoint = match tag {
        None => "latest".to_owned(),
        Some(version) if numeric_tag(version).is_some() => format!("tags/v{version}"),
        _ => return Err(MANIFEST.into()),
    };
    let url = format!("https://api.github.com/repos/{REPO}/releases/{endpoint}");
    let release = parse(&fetch(&url, 2 * 1024 * 1024, false, stop, |_| {})?)?;
    if tag.is_some_and(|s| s != release.version) {
        return Err(MANIFEST.into());
    }
    let mut list = seen().write().map_err(|_| MANIFEST)?;
    if list
        .iter()
        .any(|r| r.version == release.version && r != &release)
    {
        return Err(MANIFEST.into());
    }
    if !list.contains(&release) {
        list.push(release.clone())
    }
    Ok(release)
}
pub fn latest(stop: &AtomicBool) -> Res<Package> {
    verify_online(None, stop)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Previous {
    release: Package,
    folder: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Selected {
    release: Package,
    folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<Previous>,
}
fn valid_slot(folder: &str, r: &Package) -> bool {
    folder
        .strip_prefix("xray-")
        .is_some_and(|k| (12..=32).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_digit()))
        && numeric_tag(&r.version).is_some()
        && !r.version.starts_with('v')
        && super::newer(&r.version, CORE_VERSION)
        && (1..=LIMIT).contains(&r.size)
        && r.digest.len() == 64
        && r.digest.bytes().all(|c| c.is_ascii_hexdigit())
}
fn valid_selection(s: &Selected) -> bool {
    valid_slot(&s.folder, &s.release)
        && s.previous.as_ref().is_none_or(|p| {
            p.folder != s.folder
                && valid_slot(&p.folder, &p.release)
                && super::newer(&s.release.version, &p.release.version)
        })
}
fn marker() -> Res<Option<Selected>> {
    read_marker(&super::runtime::components()?.join("Versions"))
}
fn read_marker(versions: &Path) -> Res<Option<Selected>> {
    if !versions.try_exists().map_err(|_| MANIFEST)? {
        return Ok(None);
    }
    assets::ordinary(&versions, true)?;
    let path = versions.join(MARKER);
    if !path.try_exists().map_err(|_| MANIFEST)? {
        return Ok(None);
    }
    assets::ordinary(&path, false)?;
    if fs::metadata(&path).map_err(|_| MANIFEST)?.len() > 4096 {
        return Err(MANIFEST.into());
    }
    let value: Option<Selected> =
        serde_json::from_slice(&fs::read(path).map_err(|_| MANIFEST)?).map_err(|_| MANIFEST)?;
    if value.as_ref().is_some_and(|s| !valid_selection(s)) {
        return Err(MANIFEST.into());
    }
    Ok(value)
}
pub fn version() -> Res<String> {
    Ok(match marker()? {
        None => CORE_VERSION.into(),
        Some(s) if s.release.trusted() => s.release.version,
        _ => return Err(MANIFEST.into()),
    })
}
pub fn system() -> Res<PathBuf> {
    Ok(SystemCore::verify()?.dir().to_owned())
}
fn inspect(dir: &Path, r: &Package, data: &[u8], write: bool) -> Res<()> {
    r.validate(data)?;
    assets::ordinary(dir, true)?;
    let mut entries = BTreeSet::new();
    unpack(data, 384 * 1024 * 1024, |name, bytes| {
        if !REQUIRED.contains(&name) {
            return Ok(());
        }
        if bytes.is_empty() || bytes.len() as u64 > LIMIT {
            return Err(BAD.into());
        }
        let path = dir.join(name);
        if write {
            store::save(&path, bytes)?;
        }
        assets::check(&path, &sha(bytes))?;
        entries.insert(name.to_owned());
        Ok(())
    })?;
    if entries.len() != REQUIRED.len() {
        return Err("В пакете Xray отсутствуют нужные файлы или лицензии.".into());
    }
    if write {
        store::save(&dir.join("package.zip"), data)?;
    }
    entries.insert("package.zip".into());
    for item in fs::read_dir(dir).map_err(|_| BAD)? {
        let name = item
            .map_err(|_| BAD)?
            .file_name()
            .into_string()
            .map_err(|_| BAD)?;
        if !entries.remove(&name) {
            return Err(BAD.into());
        }
    }
    if !entries.is_empty() {
        return Err(BAD.into());
    }
    Ok(())
}
pub(crate) fn socks_image() -> Res<SocksCore> {
    SocksCore::acquire()
}
#[cfg(test)]
pub fn socks() -> Res<PathBuf> {
    Ok(socks_image()?.dir().to_owned())
}
pub(crate) fn previous_version() -> Option<String> {
    marker().ok().flatten()?.previous.map(|p| p.release.version)
}
/// Reconstruct only the six permitted upstream files. This is a package
/// transfer, not a launch. The TUN engine is never a migration candidate.
pub(super) fn migrate(old: &Path, new: &Path) -> Res<()> {
    let Some(s) = read_marker(old)? else {
        return Ok(());
    };
    let copy = |folder: &str, r: &Package| -> Res<()> {
        let path = old.join(folder);
        let _held = SocksCore::package(&path, r)?;
        let data = fs::read(path.join("package.zip")).map_err(|_| BAD)?;
        let mut stage = Stage::new(new, "xray")?;
        inspect(stage.path(), r, &data, true)?;
        select(stage.path(), new, r)?;
        stage.commit();
        Ok(())
    };
    if let Some(previous) = &s.previous {
        copy(&previous.folder, &previous.release)?;
    }
    copy(&s.folder, &s.release)
}
fn preflight(dir: &Path, r: &Package, stop: &AtomicBool) -> Res<SocksCore> {
    let image = SocksCore::package(dir, r)?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let mut child = Command::new(dir.join("xray.exe"))
        .current_dir(dir)
        .arg("version")
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| INVALID)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if stop.load(Ordering::Acquire) {
                CANCEL
            } else {
                INVALID
            }
            .into());
        }
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(INVALID.into());
            }
        }
    }
    let mut response = String::new();
    child
        .stdout
        .take()
        .ok_or(INVALID)?
        .take(4096)
        .read_to_string(&mut response)
        .map_err(|_| INVALID)?;
    let mut words = response.split_whitespace();
    if words.next() != Some("Xray") || words.next() != Some(&r.version) {
        return Err(INVALID.into());
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|_| INVALID)?;
    let port = listener.local_addr().map_err(|_| INVALID)?.port();
    // Exercise our actual VLESS schema, not just a bare SOCKS listener. A
    // loopback-only fake destination and no CONNECT request keep this local.
    let profile = crate::vpn::parse_subscription(
        "vless://00000000-0000-4000-8000-000000000001@127.0.0.1:1",
        None,
    )
    .map_err(|_| INVALID)?
    .profiles
    .into_iter()
    .next()
    .ok_or(INVALID)?;
    let cfg = crate::vpn::config_with_routing(&profile, port, None)?;
    let mut test = crate::engine::Engine::default();
    let actual = test.launch_from(dir, listener, cfg, Duration::from_secs(8), None, dir)?;
    test.stop();
    if actual != port {
        return Err(INVALID.into());
    }
    Ok(image)
}
fn activate(
    r: &Package,
    data: &[u8],
    stop: &AtomicBool,
    mut notice: impl FnMut(String),
) -> Res<String> {
    if !super::newer(&r.version, CORE_VERSION) {
        return Err(INVALID.into());
    }
    r.validate(data)?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let root = versions_dir(true)?;
    let mut stage = Stage::new(&root, "xray")?;
    notice("Проверяю файлы Xray…".into());
    inspect(stage.path(), r, data, true)?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    notice("Проверяю версию и порт SOCKS5…".into());
    let _image = preflight(stage.path(), r, stop)?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    select(stage.path(), &root, r)?;
    stage.commit();
    Ok(format!("Для SOCKS5 установлен Xray {}", r.version))
}
fn select(path: &Path, root: &Path, r: &Package) -> Res<()> {
    let old = read_marker(root)?;
    if old
        .as_ref()
        .is_some_and(|s| !super::newer(&r.version, &s.release.version))
    {
        return Err("Версия Xray уже изменилась. Проверьте обновления заново.".into());
    }
    let previous = old.map(|s| Previous {
        release: s.release,
        folder: s.folder,
    });
    let info = Selected {
        previous,
        release: r.clone(),
        folder: path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(INVALID)?
            .to_string(),
    };
    if !valid_selection(&info) {
        return Err(INVALID.into());
    }
    // The old folder is never overwritten. Change the selector only after
    // both process and archive validation pass.
    store::save(
        &root.join(MARKER),
        &serde_json::to_vec(&info).map_err(|_| IO)?,
    )?;
    Ok(())
}
pub fn install(
    release: &Package,
    stop: &AtomicBool,
    mut notice: impl FnMut(String),
) -> Res<String> {
    if !release.trusted() {
        return Err(MANIFEST.into());
    }
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let previous = version()?;
    if !super::newer(&release.version, &previous) {
        return Err("Уже установлена эта или более новая версия Xray.".into());
    }
    // Avoid re-downloading a previously verified build after rollback.
    if let Ok(root) = versions_dir(false)
        && let Ok(folders) = fs::read_dir(&root)
    {
        for entry in folders.flatten().take(256) {
            if stop.load(Ordering::Acquire) {
                return Err(CANCEL.into());
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.strip_prefix("xray-").is_some_and(|s| {
                (12..=32).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit())
            }) {
                continue;
            }
            let dir = entry.path();
            let archive = dir.join("package.zip");
            if assets::ordinary(&dir, true).is_err()
                || assets::ordinary(&archive, false).is_err()
                || !fs::metadata(&archive).is_ok_and(|m| m.len() == release.size)
            {
                continue;
            }
            let Ok(bytes) = fs::read(&archive) else {
                continue;
            };
            if inspect(&dir, release, &bytes, false).is_err() {
                continue;
            }
            notice("Проверяю сохранённое ядро…".into());
            let _image = preflight(&dir, release, stop)?;
            if stop.load(Ordering::Acquire) {
                return Err(CANCEL.into());
            }
            select(&dir, &root, release)?;
            return Ok(format!("Для SOCKS5 восстановлен Xray {}", release.version));
        }
    }
    let mut last = 0;
    notice(format!("Загружаю Xray {}…", release.version));
    let bytes = fetch(&release.url(), release.size, true, stop, |n| {
        let percent = n.saturating_mul(100) / release.size;
        if percent >= last + 2 {
            last = percent;
            notice(format!("Загрузка Xray · {percent} %"))
        }
    })?;
    activate(release, &bytes, stop, notice)
}
/// Only an explicit user choice can downgrade a loopback core. Both the
/// selector and the cached package are rechecked before the atomic switch.
pub(crate) fn rollback_previous(version: &str, stop: &AtomicBool) -> Res<String> {
    let root = versions_dir(false)?;
    let before = read_marker(&root)?.ok_or(MANIFEST)?;
    let target = before
        .previous
        .as_ref()
        .filter(|v| v.release.version == version)
        .ok_or("Предыдущая версия изменилась. Откройте настройки заново.")?;
    if !target.release.trusted() && verify_online(Some(version), stop)? != target.release {
        return Err(MANIFEST.into());
    }
    let _held = preflight(&root.join(&target.folder), &target.release, stop)?;
    let next = Selected {
        release: target.release.clone(),
        folder: target.folder.clone(),
        previous: None,
    };
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    if read_marker(&root)?.as_ref() != Some(&before) {
        return Err(MANIFEST.into());
    }
    store::save(
        &root.join(MARKER),
        &serde_json::to_vec(&next).map_err(|_| IO)?,
    )?;
    Ok(format!("Для SOCKS5 возвращён Xray {version}"))
}
pub fn rollback() -> Res<String> {
    system()?;
    let root = versions_dir(true)?;
    store::save(&root.join(MARKER), b"null")?;
    Ok(format!("Для SOCKS5 возвращён Xray {CORE_VERSION}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_selection_is_one_local_older_revision_and_compatible_with_old_files() {
        let old = Previous {
            release: pinned()[0].clone(),
            folder: "xray-012345678901234".into(),
        };
        let mut current = old.release.clone();
        current.version = "99.12.29".into();
        let mut s = Selected {
            release: current.clone(),
            folder: "xray-012345678901235".into(),
            previous: Some(old.clone()),
        };
        assert!(valid_selection(&s));
        let raw = serde_json::to_value(&s).unwrap();
        assert_eq!(serde_json::from_value::<Selected>(raw).unwrap(), s);
        s.previous.as_mut().unwrap().folder = s.folder.clone();
        assert!(!valid_selection(&s));
        s.previous = Some(old.clone());
        s.previous.as_mut().unwrap().folder = "xray-012345678901/../tmp".into();
        assert!(!valid_selection(&s));
        s.previous = Some(old);
        s.previous.as_mut().unwrap().release = current;
        assert!(!valid_selection(&s));
        s.previous = None;
        let raw = serde_json::to_value(&s).unwrap();
        assert!(raw.get("previous").is_none());
        assert!(valid_selection(&serde_json::from_value(raw).unwrap()));
    }
    #[test]
    fn release_is_exact_and_checks_digest() {
        let r = pinned()[0].clone();
        let data = serde_json::json!({"draft":false,"prerelease":false,"tag_name":format!("v{}",r.version),"assets":[{"name":FILE,"state":"uploaded","size":r.size,"digest":format!("sha256:{}",r.digest),"browser_download_url":r.url()}]});
        let read = |v: &serde_json::Value| parse(&serde_json::to_vec(v).unwrap());
        assert_eq!(read(&data).unwrap(), r);
        for (k, v) in [
            ("size", 0.into()),
            ("state", "new".into()),
            (
                "browser_download_url",
                "https://example.test/other.zip".into(),
            ),
            ("digest", format!("sha256:{}", "0".repeat(64)).into()),
        ] {
            let mut other = data.clone();
            other["assets"][0][k] = v;
            assert!(read(&other).is_err());
        }
        for k in ["draft", "prerelease"] {
            let mut other = data.clone();
            other[k] = true.into();
            assert!(read(&other).is_err());
        }
        assert!(r.validate(b"wrong zip").is_err());
    }
    #[test]
    #[ignore = "Dedicated offline/profile-isolated Windows guest with access to official releases"]
    fn vm_xray() {
        assert!(super::super::isolated_guest());
        let root = assets::base().unwrap();
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngine")
        );
        let builtin = system().unwrap();
        let hash = assets::digest(&builtin.join("xray.exe")).unwrap();
        let stop = AtomicBool::new(false);
        let release = latest(&stop).unwrap();
        assert!(super::super::newer(&release.version, CORE_VERSION));
        println!("Official release {} ({})", release.version, release.size);
        assert!(install(&release, &AtomicBool::new(true), |_| {}).is_err());
        assert_eq!(socks().unwrap(), builtin);
        install(&release, &stop, |_| {}).unwrap();
        let selected = socks().unwrap();
        assert_ne!(selected, builtin);
        assert_eq!(version().unwrap(), release.version);
        assert_eq!(system().unwrap(), builtin);
        {
            let image = socks_image().unwrap();
            assert_eq!(image.dir(), selected);
            for name in REQUIRED.into_iter().chain(["package.zip"]) {
                assert!(
                    fs::OpenOptions::new()
                        .write(true)
                        .open(selected.join(name))
                        .is_err(),
                    "{name}"
                );
            }
            assert!(rollback_previous("99.12.31", &stop).is_err());
        }
        crate::engine::tests::bundled_xray_forwards_loopback_and_stops();
        println!("New Xray accepted a SOCKS handshake and forwarded local test bytes");
        let archive = fs::read(selected.join("package.zip")).unwrap();
        let mut wrong = release.clone();
        wrong.version = "99.9.9".into();
        assert!(activate(&wrong, &archive, &stop, |_| {}).is_err());
        assert_eq!(socks().unwrap(), selected);
        let p = selected.join("geosite.dat");
        let original = fs::read(&p).unwrap();
        store::save(&p, b"bad").unwrap();
        assert!(socks().is_err());
        store::save(&p, &original).unwrap();
        assert_eq!(socks().unwrap(), selected);
        rollback().unwrap();
        assert_eq!(socks().unwrap(), builtin);
        install(&release, &stop, |_| {}).unwrap();
        assert_eq!(socks().unwrap(), selected);
        rollback().unwrap();
        assert_eq!(assets::digest(&builtin.join("xray.exe")).unwrap(), hash);
        println!(
            "Tamper rejection, rollback, offline reuse and unmodified system VPN core verified."
        );
    }
}
