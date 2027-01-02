//! Mutable component data belongs to a single installation. Its manifest, EXE,
//! built-in Zapret, TUN engine and reserve archives always remain read-only.
//! Never accept an installation path, release digest or command from a pipe.
use super::{
    BAD, IO, Res, Stage, Tg, Z1, Z2, assets, by_digest, catalog, checked_file, selection, sha,
    state_file, store, xray,
};
use crate::tg;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(super) type Key = [u8; 12];
const DIFFERENT: &str =
    "Версии компонентов или настройки Telegram изменились. Повторите обновление.";
const INCOMPATIBLE: &str =
    "Не удалось перенести компоненты. Проверьте версии и целостность файлов.";

fn key_at(base: &Path) -> Res<Key> {
    if crate::classic::root().is_some(){return Ok(*b"Classic-v1.0")}
    assets::ordinary(base, true)?;
    let path = fs::canonicalize(base).map_err(|_| IO)?;
    let mut sha = Sha256::new();
    for unit in path.as_os_str().encode_wide() {
        sha.update(unit.to_le_bytes());
    }
    let mut id = [0; 12];
    id.copy_from_slice(&sha.finalize()[..12]);
    Ok(id)
}
fn label(id: Key) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}
pub(crate) fn slot() -> Res<String> {
    Ok(label(key_at(&assets::base()?)?))
}
pub(crate) fn proxy_path() -> Res<PathBuf> {
    Ok(store::root()
        .join("Runs")
        .join(slot()?)
        .join("Components/TgWsProxy/TgWsProxy.exe"))
}
fn directory(parent: &Path, name: &str) -> Res<PathBuf> {
    assets::ordinary(parent, true)?;
    let dir = parent.join(name);
    if !dir.try_exists().map_err(|_| IO)? {
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            _ => return Err(IO.into()),
        }
    }
    assets::ordinary(&dir, true)?;
    Ok(dir)
}
fn runs() -> Res<PathBuf> {
    let root = store::root();
    if !root.try_exists().map_err(|_| IO)? {
        fs::create_dir(&root).map_err(|_| IO)?;
    }
    directory(&root, "Runs")
}
pub(super) fn cache(digest: &str) -> Res<PathBuf> {
    if digest.len() != 64 || !digest.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err(BAD.into());
    }
    Ok(directory(&store::root(), "Packages")?.join(format!("{digest}.pkg")))
}
fn fresh(root: &Path) -> Res<(PathBuf, PathBuf)> {
    let dir = directory(root, "Components")?;
    let tg = directory(&dir, "TgWsProxy")?;
    let versions = directory(&dir, "Versions")?;
    Ok((tg, versions))
}
fn proxy_dir(root: &Path) -> Res<PathBuf> {
    assets::ordinary(root, true)?;
    let components = root.join("Components");
    assets::ordinary(&components, true)?;
    let dir = components.join("TgWsProxy");
    assets::ordinary(&dir, true)?;
    Ok(dir)
}
fn proxy_profile(root: &Path) -> Res<String> {
    let raw = tg::read_config(root)?;
    if !raw.is_empty() {
        let v: serde_json::Value =
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|_| INCOMPATIBLE)?;
        if !v.is_object() || (!v["secret"].is_null() && !tg::valid_secret(&v)) {
            return Err(INCOMPATIBLE.into());
        }
    }
    Ok(raw)
}
fn copy_proxy(from: &Path, to: &Path, folder: &Path) -> Res<()> {
    let source = proxy_dir(from)?.join("TgWsProxy.exe");
    let hash = assets::digest(&source)?;
    let release = by_digest(Tg, &hash).ok_or(INCOMPATIBLE)?;
    let data = checked_file(&source, &release)?;
    let dest = folder.join("TgWsProxy.exe");
    store::save(&dest, &data)?;
    assets::check(&dest, &hash)?;
    let text = proxy_profile(from)?;
    tg::save_config(to, &text)?;
    if tg::read_config(to)? != text {
        return Err(DIFFERENT.into());
    }
    Ok(())
}
/// Only a verified archive may supply files to a new runtime. In particular,
/// do not copy the installed tree, logs, arbitrary DLLs, or an unpacked script.
fn import(from: &Path, to: &Path, first: bool) -> Res<()> {
    let (telegram, versions) = fresh(to)?;
    if first {
        // A missing bundled proxy can be repaired from the manager. It must
        // never prevent reading Zapret or Xray state, or lose a valid config.
        let folder = from.join("Components/TgWsProxy");
        if folder.try_exists().map_err(|_| IO)? {
            let path = proxy_dir(from)?.join("TgWsProxy.exe");
            let config = proxy_profile(from)?;
            if path.try_exists().map_err(|_| IO)?
                && assets::ordinary(&path, false).is_ok()
                && path.metadata().is_ok_and(|m| m.len() <= Tg.limit())
                && assets::digest(&path)
                    .ok()
                    .is_some_and(|hash| by_digest(Tg, &hash).is_some())
            {
                copy_proxy(from, to, &telegram)?;
            } else {
                tg::save_config(to, &config)?;
                if tg::read_config(to)? != config {
                    return Err(DIFFERENT.into());
                }
            }
        }
    } else {
        // During handoff, the receiver must prove the exact old state.
        assets::telegram_directory(&proxy_dir(from)?)?;
        copy_proxy(from, to, &telegram)?;
    }
    let dir = from.join("Components").join("Versions");
    if !dir.try_exists().map_err(|_| IO)? {
        return Ok(());
    }
    assets::ordinary(&dir, true)?;
    for kind in [Z1, Z2] {
        if !state_file(&dir, kind).try_exists().map_err(|_| IO)? {
            continue;
        }
        let sel = selection(&dir, kind)?;
        let release = by_digest(kind, &sel.digest).ok_or(INCOMPATIBLE)?;
        let original = super::selected_folder(&dir, kind, &sel)?;
        let bytes = checked_file(&original.join("package.zip"), &release)?;
        catalog(&release, &bytes, &original, false)?;
        super::stage_zapret(&release, &bytes, &versions, sel.pinned)?;
    }
    xray::migrate(&dir, &versions)
}
/// Lazy initialization is serialized with the component scan. A broken
/// selection must never silently fall back to a different active build.
pub(crate) fn active() -> Res<PathBuf> {
    static INIT: Mutex<()> = Mutex::new(());
    let _guard = INIT.lock().map_err(|_| IO)?;
    let here = assets::base()?;
    let parent = runs()?;
    let path = parent.join(label(key_at(&here)?));
    if !path.try_exists().map_err(|_| IO)? {
        let mut stage = Stage::new(&parent, "first")?;
        import(&here, stage.path(), true)?;
        fs::rename(stage.path(), &path).map_err(|_| IO)?;
        stage.commit();
    }
    assets::ordinary(&path, true)?;
    Ok(path)
}
pub(crate) fn components() -> Res<PathBuf> {
    let dir = active()?.join("Components");
    assets::ordinary(&dir, true)?;
    Ok(dir)
}
fn fingerprint(root: &Path) -> Res<[u8; 32]> {
    let dir = proxy_dir(root)?;
    let mut sum = Sha256::new();
    sum.update(assets::digest(&dir.join("TgWsProxy.exe"))?);
    sum.update(sha(proxy_profile(root)?.as_bytes()));
    let versions = root.join("Components").join("Versions");
    assets::ordinary(&versions, true)?;
    for file in [
        state_file(&versions, Z1),
        state_file(&versions, Z2),
        versions.join(xray::MARKER),
    ] {
        if !file.try_exists().map_err(|_| IO)? {
            sum.update([0]);
            continue;
        }
        assets::ordinary(&file, false)?;
        if fs::metadata(&file).map_err(|_| IO)?.len() > 4096 {
            return Err(BAD.into());
        }
        sum.update([1]);
        sum.update(sha(&fs::read(file).map_err(|_| IO)?));
    }
    Ok(sum.finalize().into())
}
pub(super) fn origin() -> Res<(Key, [u8; 32])> {
    Ok((key_at(&assets::base()?)?, fingerprint(&active()?)?))
}

/// A new path is used even if an old and new client share a profile. No
/// mutable selector or proxy key of the sender is ever replaced here.
pub(super) struct Prepared {
    stage: Stage,
    destination: PathBuf,
    origin: PathBuf,
    expected: [u8; 32],
    prepared: [u8; 32],
}
impl Prepared {
    pub(super) fn receive(key: Key, expected: [u8; 32]) -> Res<Self> {
        let parent = runs()?;
        let source = parent.join(label(key));
        let target = parent.join(label(key_at(&assets::base()?)?));
        Self::build(&parent, source, target, expected)
    }
    fn build(
        parent: &Path,
        source: PathBuf,
        destination: PathBuf,
        expected: [u8; 32],
    ) -> Res<Self> {
        if destination.try_exists().map_err(|_| IO)? || fingerprint(&source)? != expected {
            return Err(DIFFERENT.into());
        }
        let stage = Stage::new(parent, "incoming")?;
        import(&source, stage.path(), false)?;
        let prepared = fingerprint(stage.path())?;
        let result = Self {
            stage,
            destination,
            origin: source,
            expected,
            prepared,
        };
        result.recheck()?;
        Ok(result)
    }
    fn recheck(&self) -> Res<()> {
        if fingerprint(&self.origin)? != self.expected
            || fingerprint(self.stage.path())? != self.prepared
        {
            return Err(DIFFERENT.into());
        }
        Ok(())
    }
    pub(super) fn mount(&mut self) -> Res<()> {
        self.recheck()?;
        if self.destination.try_exists().map_err(|_| IO)? {
            return Err(DIFFERENT.into());
        }
        fs::rename(self.stage.path(), &self.destination).map_err(|_| IO)?;
        self.stage.0 = Some(self.destination.clone());
        Ok(())
    }
    pub(super) fn commit(mut self) -> Res<()> {
        if self.stage.path() != self.destination {
            return Err(DIFFERENT.into());
        }
        self.recheck()?;
        self.stage.commit();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{updates, zapret};
    use std::{
        io::Write,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        sync::atomic::AtomicBool,
    };
    #[test]
    fn fixed_width_slots() {
        let one = label([0; 12]);
        assert_eq!(one, "000000000000000000000000");
        assert_ne!(one, label([1; 12]));
        assert_eq!(label([0xff; 12]), "f".repeat(24));
        assert!(cache("../zapret").is_err());
    }
    #[test]
    #[ignore = "Recovery in an isolated fresh guest package only"]
    fn vm_recover() {
        assert!(updates::isolated_guest());
        let base = assets::base().unwrap();
        assert!(
            base.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngineRecover")
        );
        let original = base.join("Components/TgWsProxy/TgWsProxy.exe");
        let reserve = base.join("saved.sample");
        assert!(!reserve.exists());
        assets::check(&original, assets::TG).unwrap();
        fs::rename(&original, &reserve).unwrap();
        updates::initialize();
        let working = active().unwrap();
        assert_eq!(updates::installed(Z1).unwrap(), "1.10.4");
        assert_eq!(updates::installed(Z2).unwrap(), "2.0.0");
        assert!(updates::installed(Tg).is_err());
        let secret =
            r#"{"host":"127.0.0.1","port":31445,"secret":"0102030405060708090a0b0c0d0e0f10"}"#;
        tg::save_config(&working, secret).unwrap();
        fs::rename(&reserve, &original).unwrap();
        let replace = || {
            updates::install_checked(
                &updates::Job {
                    release: updates::pin(Tg, Tg.bundled()).unwrap().clone(),
                    pin: false,
                },
                &AtomicBool::new(false),
                |_| {},
                None,
                || {
                    crate::profile::checkpoint(
                        &serde_json::json!({"configured":true}),
                        None,
                        crate::profile::Reason::Client,
                    )
                    .map(drop)
                },
            )
        };
        replace().unwrap();
        assert_eq!(tg::read_config(&working).unwrap(), secret);
        let installed = updates::tg_exe().unwrap();
        let occupant = installed.with_file_name("other.dll");
        fs::write(&occupant, b"dummy").unwrap();
        assert!(assets::verify_telegram().is_err());
        assert!(replace().is_err());
        assert_eq!(fs::read(&occupant).unwrap(), b"dummy");
        fs::remove_file(occupant).unwrap();
        assets::verify_telegram().unwrap();
        let bytes = fs::read(&installed).unwrap();
        fs::write(&installed, b"truncated").unwrap();
        assert!(updates::installed(Tg).is_err());
        replace().unwrap();
        assert_eq!(fs::read(&installed).unwrap(), bytes);
        assert_eq!(tg::read_config(&working).unwrap(), secret);
        println!(
            "Fresh package missing TgWsProxy: both Zapret branches available. Local repair preserved proxy settings. Unexpected library blocked. Truncated proxy repaired."
        );
        let directory = updates::versions_dir(false).unwrap();
        let file = state_file(&directory, Z1);
        assert!(!file.exists());
        fs::write(&file, b"{invalid").unwrap();
        updates::initialize();
        assert!(
            zapret::names(false).next().is_none()
                && !zapret::present(false)
                && zapret::verify(false).is_err()
        );
        assert!(zapret::present(true) && zapret::verify(true).is_ok());
        fs::remove_file(file).unwrap();
        updates::initialize();
        assert_eq!(updates::installed(Z1).unwrap(), "1.10.4");
        let saved = directory.with_file_name("versions-checkpoint");
        assert!(!saved.exists());
        fs::rename(&directory, &saved).unwrap();
        updates::initialize();
        assert!(!zapret::present(true) && !zapret::present(false));
        fs::rename(&saved, &directory).unwrap();
        updates::initialize();
        assert!(zapret::present(true) && zapret::present(false));
        println!(
            "Unavailable selector blocks fallback to a different build. A malformed branch leaves its sibling independent."
        );
    }
    #[test]
    #[ignore = "Only the dedicated Windows guest; no relay or driver startup"]
    fn vm_slot() {
        assert!(updates::isolated_guest());
        let base = assets::base().unwrap();
        assert!(
            base.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngineSlot")
        );
        let root = active().unwrap();
        assert!(!root.starts_with(base.join("Components")));
        let exe = updates::tg_exe().unwrap();
        assert_eq!(exe, proxy_path().unwrap());
        assert_eq!(assets::digest(&exe).unwrap(), assets::TG);
        let relay = |id: &str| {
            let mut child = Command::new(base.join("Vpn/Rust402Relay.exe"))
                .env("NESPAMFIX_RELAY_SLOT", id)
                .creation_flags(0x08000000)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"proxy-path\n")
                .unwrap();
            child.wait_with_output().unwrap()
        };
        let printed = relay(&slot().unwrap());
        assert!(printed.status.success());
        assert_eq!(
            Path::new(std::str::from_utf8(&printed.stdout).unwrap().trim()),
            exe
        );
        assert!(!relay("../other").status.success());
        assert!(!relay("abc;chrome.exe").status.success());
        println!(
            "Rust and relay agree on the exact portable path. Invalid slots rejected without starting the driver."
        );
        let parent = runs().unwrap();
        let other = parent.join("test-second-install");
        let stop = AtomicBool::new(false);
        let r = updates::pin(Z1, Z1.bundled()).unwrap();
        updates::install(
            &updates::Job {
                release: r.clone(),
                pin: true,
            },
            &stop,
            |_| {},
        )
        .unwrap();
        assert!(updates::is_pinned(Z1));
        assert_eq!(
            zapret::selected_path(false).unwrap(),
            zapret::verify(false).unwrap().join("bin/winws.exe")
        );
        let _ = tg::link(31321, false, true).unwrap();
        let text = tg::read_config(&root).unwrap();
        assert!(!text.is_empty());
        let digest = fingerprint(&root).unwrap();
        let build = || Prepared::build(&parent, root.clone(), other.clone(), digest);
        assert!(Prepared::build(&parent, root.clone(), root.clone(), digest).is_err());
        assert!(Prepared::build(&parent, root.clone(), other.clone(), [0; 32]).is_err());
        let mut prepared = build().unwrap();
        tg::save_config(&root, "{}").unwrap();
        assert!(prepared.mount().is_err());
        drop(prepared);
        assert!(!other.exists());
        tg::save_config(&root, &text).unwrap();
        let dir = proxy_dir(&root).unwrap();
        let extra = dir.join("unrelated.txt");
        fs::write(&extra, "keep").unwrap();
        // A foreign sibling must block a launch or handoff without being removed.
        assert!(build().is_err());
        assert_eq!(fs::read_to_string(&extra).unwrap(), "keep");
        assert!(!other.exists());
        let log = Path::new("TgWsProxy_data").join("local.log");
        fs::rename(&extra, dir.join(&log)).unwrap();
        let mut pending = build().unwrap();
        pending.mount().unwrap();
        assert_eq!(tg::read_config(&other).unwrap(), text);
        assert!(!proxy_dir(&other).unwrap().join(&log).exists());
        drop(pending);
        assert!(!other.exists());
        let mut done = build().unwrap();
        done.mount().unwrap();
        done.commit().unwrap();
        assert_eq!(tg::read_config(&other).unwrap(), text);
        assert_eq!(fingerprint(&root).unwrap(), digest);
        let versions = other.join("Components/Versions");
        assert!(selection(&versions, Z1).unwrap().pinned);
        assert!(updates::restore(&versions, Z1).is_ok());
        assert!(!base.join("Components/TgWsProxy/TgWsProxy_data").exists());
        assert!(!base.join("Components/Versions").exists());
        assert_eq!(fs::read_to_string(dir.join(&log)).unwrap(), "keep");
        println!(
            "Preserved pinned selection, portable configuration and immutable app files. Rejected changed source, dropped uncommitted state, refused extra launcher files and left local data intact."
        );
    }
    #[test]
    #[ignore = "Seed isolated upgrade fixture with public packages on Windows guest"]
    fn vm_old_install() {
        assert!(updates::isolated_guest());
        let base = assets::base().unwrap();
        assert!(
            base.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesViewSwitchRetain")
        );
        let old = base.join("Nespamfix-RustLab-0.2.0.400-Test");
        assets::ordinary(&old, true).unwrap();
        let dest = runs().unwrap().join(label(key_at(&old).unwrap()));
        assert!(!dest.exists());
        let root = active().unwrap();
        let stop = AtomicBool::new(false);
        for (kind, v, pin) in [
            (Z1, "1.10.3", true),
            (Z2, "2.0.0", false),
            (Tg, "1.11.4", false),
        ] {
            let release = updates::pin(kind, v).unwrap().clone();
            updates::install(&updates::Job { release, pin }, &stop, |_| {}).unwrap();
            assert_eq!(updates::installed(kind).unwrap(), v);
            assert_eq!(updates::is_pinned(kind), pin);
        }
        let _ = tg::link(31444, false, true).unwrap();
        let r = xray::latest(&stop).unwrap();
        xray::install(&r, &stop, |_| {}).unwrap();
        assert_ne!(xray::socks().unwrap(), xray::system().unwrap());
        assert!(!base.join("Components/TgWsProxy/TgWsProxy_data").exists());
        assert!(!base.join("Components/Versions").exists());
        fs::rename(root, dest).unwrap();
        println!(
            "Installed Zapret 1.10.3 (pin), 2.0.0, Telegram 1.11.4 with temporary profile, SOCKS5 {}.",
            r.version
        );
    }
}
