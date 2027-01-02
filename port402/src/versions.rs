//! Side-by-side portable clients. The WPF installation, updater and release
//! channel are deliberately out of scope. An adjacent checksum list alone is
//! insufficient authority to execute a file.
use crate::assets;

// Pinned patched Windows core. Official updates are scoped to SOCKS5.
pub const CORE_VERSION: &str = "26.11.9";
#[cfg(test)]
const CORE_FAILURE: &str = "Не удалось проверить версию";
pub(crate) fn numeric_tag(tag: &str) -> Option<[u32; 3]> {
    let mut nums = [0; 3];
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    for n in &mut nums {
        let part = parts.next()?;
        if part.len() > 5 || !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(nums)
}
#[cfg(test)]
fn compare_core(data: &[u8]) -> Result<String, String> {
    if data.len() > 1024 * 1024 {
        return Err(CORE_FAILURE.into());
    }
    let release: serde_json::Value = serde_json::from_slice(data).map_err(|_| CORE_FAILURE)?;
    if release["draft"] != false || release["prerelease"] != false {
        return Err(CORE_FAILURE.into());
    }
    let latest = release["tag_name"]
        .as_str()
        .and_then(numeric_tag)
        .ok_or(CORE_FAILURE)?;
    let installed = numeric_tag(CORE_VERSION).ok_or(CORE_FAILURE)?;
    if latest > installed {
        let [a, b, c] = latest;
        Ok(format!("Вышла версия {a}.{b}.{c}"))
    } else {
        Ok(format!("Xray {CORE_VERSION} · обновлений нет"))
    }
}
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
type Res<T> = Result<T, String>;
#[derive(Debug)]
struct Release {
    version: &'static str,
    manifest: &'static str,
    exe: &'static str,
}
// Ordered by preference. Folder names and manifests supplied by the user
// never grant permission to execute a new build.
const TRUSTED: &[Release] = &[
    Release {
        version: "0.2.0.405",
        manifest: "0e1b32251ca4cea325163d62752cb0f1eb08a958cb0a540b51fe79b6ada9d429",
        exe: "741a784ce4449577b09627d24343ddd0f3a084d1c7d1e68566d5e84328f6cdc3",
    },
    Release {
        version: "0.2.0.404",
        manifest: "1e8966a870018c54fbf173e28bba0bae94b157c438cbb71bec10a33b977b4c4d",
        exe: "25fa06dee9f3a21ba174fa7a1e8a5c89c0f4deb40ee41748525ac63db9e807c8",
    },
    Release {
        version: "0.1.0.403",
        manifest: "cc222185e4695edb85a3ccbaf6013c43d0a44bf9972c3f6cae96069d8b243f62",
        exe: "d30d361250bf489219ffb222a211d988245906aadf71b7d49a55c8293466c5a9",
    },
];
#[derive(Clone, Debug)]
pub struct Previous {
    dir: PathBuf,
    release: &'static Release,
}
impl Previous {
    pub fn version(&self) -> &'static str {
        self.release.version
    }
}
const INDEX: &str = "SHA256SUMS.txt";
const APP: &str = "nespam402.exe";
const CHANGED: &str = "Состав сборки не совпадает с проверенной версией Rust";
fn paths(dir: &Path, root: &Path, found: &mut BTreeSet<PathBuf>) -> Res<()> {
    assets::ordinary(dir, true)?;
    let relative = dir.strip_prefix(root).map_err(|_| CHANGED)?;
    if relative.components().count() > 10 {
        return Err(CHANGED.into());
    }
    for entry in fs::read_dir(dir).map_err(|_| CHANGED)? {
        let file = entry.map_err(|_| CHANGED)?.path();
        if file.is_dir() {
            paths(&file, root, found)?
        } else {
            assets::ordinary(&file, false)?;
            if found.len() > 512 {
                return Err(CHANGED.into());
            }
            found.insert(file.strip_prefix(root).map_err(|_| CHANGED)?.to_owned());
        }
    }
    Ok(())
}
fn verify(dir: &Path, release: &Release) -> Res<PathBuf> {
    verify_hashes(dir, release.manifest, release.exe)
}
pub(crate) fn verify_hashes(dir: &Path, manifest: &str, expected_exe: &str) -> Res<PathBuf> {
    assets::ordinary(dir, true)?;
    let index = dir.join(INDEX);
    assets::check(&index, manifest)?;
    let bytes = fs::read(&index).map_err(|_| CHANGED)?;
    use sha2::{Digest, Sha256};
    let got = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if !got.eq_ignore_ascii_case(manifest) {
        return Err(CHANGED.into());
    }
    let mut found = BTreeSet::new();
    paths(dir, dir, &mut found)?;
    found.remove(Path::new(INDEX));
    for line in std::str::from_utf8(&bytes).map_err(|_| CHANGED)?.lines() {
        let (hash, file) = line.split_once("  ").ok_or(CHANGED)?;
        let rel = Path::new(file);
        if file.contains(':')
            || file.contains('/')
            || !rel
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            || !found.remove(rel)
        {
            return Err(CHANGED.into());
        }
        assets::check(&dir.join(rel), hash)?;
    }
    if !found.is_empty() {
        return Err(CHANGED.into());
    }
    let exe = dir.join(APP);
    assets::check(&exe, expected_exe)?;
    Ok(exe)
}
pub fn scan() -> (String, Option<Previous>) {
    let Ok(here) = assets::base() else {
        return ("Папка клиента недоступна".into(), None);
    };
    scan_at(&here)
}
fn scan_at(here: &Path) -> (String, Option<Previous>) {
    let Ok(siblings) = fs::read_dir(here.parent().unwrap_or(here)) else {
        return ("Соседние папки недоступны".into(), None);
    };
    let mut candidate = None;
    let mut best = TRUSTED.len();
    let mut unknown = BTreeSet::new();
    let this = assets::digest(&here.join(APP)).unwrap_or_default();
    for dir in siblings.flatten().take(512).map(|d| d.path()) {
        if dir == here || assets::ordinary(&dir, true).is_err() {
            continue;
        }
        let manifest = dir.join(INDEX);
        if !dir.join(APP).is_file()
            || assets::ordinary(&manifest, false).is_err()
            || !fs::metadata(&manifest).is_ok_and(|v| v.len() <= 256 * 1024)
        {
            continue;
        }
        let Ok(digest) = assets::digest(&manifest) else {
            continue;
        };
        if let Some((rank, release)) = TRUSTED
            .iter()
            .enumerate()
            .find(|(_, r)| digest.eq_ignore_ascii_case(r.manifest))
        {
            if rank < best && verify(&dir, release).is_ok() {
                candidate = Some(Previous { dir, release });
                best = rank;
            }
        } else if fs::metadata(dir.join(APP)).is_ok_and(|v| v.len() < 128 * 1024 * 1024)
            && let Ok(sha) = assets::digest(&dir.join(APP))
            && sha != this
        {
            unknown.insert(sha);
        }
    }
    let mut text = if let Some(build) = &candidate {
        format!("Доступна проверенная версия {}.", build.version())
    } else {
        "Проверенных сборок для отката рядом нет.".to_owned()
    };
    if !unknown.is_empty() {
        text.push_str(&format!(
            " Пропущено непроверенных сборок · {}.",
            unknown.len()
        ));
    }
    (text, candidate)
}
pub fn launch_previous(build: &Previous) -> Res<()> {
    if crate::updates::isolated_guest() {
        return Err("Переход к установленному клиенту в тесте отключён".into());
    }
    let dir = &build.dir;
    if crate::tunnel::admin() {
        return Err("Откройте клиент без повышения прав, чтобы сменить версию.".into());
    }
    let here = assets::base()?;
    if dir.parent() != here.parent() || dir == &here {
        return Err(CHANGED.into());
    }
    let _image = crate::updates::handoff::keep(&dir.join(APP))?;
    let _index = crate::updates::handoff::keep(&dir.join(INDEX))?;
    let exe = verify(dir, build.release)?;
    std::process::Command::new(exe)
        .current_dir(dir)
        .arg("--vpn-window")
        .arg(std::process::id().to_string())
        .spawn()
        .map(|_| ())
        .map_err(|_| format!("Не удалось запустить Rust {}", build.version()))
}
#[cfg(test)]
mod tests {
    #[test]
    fn stable_core_comparison_is_numeric() {
        let check = |tag: &str| {
            let bytes = serde_json::to_vec(
                &serde_json::json!({"tag_name":tag,"draft":false,"prerelease":false}),
            )
            .unwrap();
            super::compare_core(&bytes)
        };
        assert_eq!(check("v26.11.10").unwrap(), "Вышла версия 26.11.10");
        for old in ["v26.9.30", "26.11.9"] {
            assert!(check(old).unwrap().ends_with("обновлений нет"))
        }
        for bad in [
            "v26.12.1-preview",
            "v26.1",
            "v26.1.v2",
            "v26.1.1.5",
            "v+26.12.2",
            "v27.2.\n3",
        ] {
            assert!(check(bad).is_err())
        }
        let preview = serde_json::json!({"tag_name":"v27.1.1","draft":false,"prerelease":true});
        assert!(super::compare_core(preview.to_string().as_bytes()).is_err());
        assert!(super::compare_core(br#"{"tag_name":"v27.1.2"}"#).is_err());
    }
    #[test]
    #[ignore = "requires two verified historical packages in the dedicated VM"]
    fn previous_packages() {
        use super::*;
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let root = assets::base().unwrap().join("packages");
        let old = root.join("old");
        let recent = root.join("recent");
        let here = root.join("current");
        assert!(verify(&old, &TRUSTED[2]).is_ok());
        assert!(verify(&recent, &TRUSTED[1]).is_ok());
        assert!(verify(&old, &TRUSTED[1]).is_err());
        assert!(verify(&recent, &TRUSTED[2]).is_err());
        let chosen = scan_at(&here).1.unwrap();
        assert_eq!(chosen.version(), "0.2.0.404");
        assert_eq!(chosen.dir, recent);
        let extra = recent.join("test-extra.tmp");
        let _file = fs::File::create_new(&extra).unwrap();
        drop(_file);
        assert!(verify(&chosen.dir, chosen.release).is_err());
        assert_eq!(scan_at(&here).1.unwrap().version(), "0.1.0.403");
        fs::remove_file(extra).unwrap();
    }
    #[test]
    fn no_trust_in_sibling_checksum() {
        let dir = std::env::temp_dir().join(format!("nf-test-version-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(super::APP), b"fixture").unwrap();
        let digest = crate::assets::digest(&dir.join(super::APP)).unwrap();
        std::fs::write(
            dir.join(super::INDEX),
            format!("{digest}  nespam402.exe\r\n"),
        )
        .unwrap();
        for release in super::TRUSTED {
            assert!(super::verify(&dir, release).is_err());
        }
        for name in [super::APP, super::INDEX] {
            std::fs::remove_file(dir.join(name)).unwrap()
        }
        std::fs::remove_dir(dir).unwrap()
    }
}
