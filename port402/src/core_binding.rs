//! A system connection uses one authenticated Windows image, including the
//! routing CLI, WFP exclusions and all reconnects. A package that passed the
//! SOCKS loopback test does not automatically qualify for TUN or Relay.
use super::{INVALID, Res, assets};
use std::{
    fs::File,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

#[derive(Clone)]
pub(crate) struct SystemCore(Arc<Bound>);
struct Bound {
    exe: PathBuf,
    _handles: Vec<File>,
}
/// Resolve the path without waiting for the asset hashes. Install the guard
/// before doing the slower work and require an exact match when binding.
pub(crate) fn system_executable() -> Res<PathBuf> {
    Ok(assets::base()?.join("Vpn").join("Xray").join("xray.exe"))
}
fn hold_dir(path: &Path) -> Res<File> {
    assets::ordinary(path, true)?;
    let dir = File::options()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|_| INVALID)?;
    assets::ordinary(path, true)?;
    Ok(dir)
}
fn hold_file(path: &Path) -> Res<File> {
    assets::ordinary(path, false)?;
    let handle = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|_| INVALID)?;
    assets::ordinary(path, false)?;
    Ok(handle)
}

/// A package authorized for loopback SOCKS is deliberately not a SystemCore.
/// Keep the ZIP, images and data open from verification to process exit.
pub(crate) struct SocksCore(Arc<Bound>);
impl SocksCore {
    pub(super) fn acquire() -> Res<Self> {
        let Some(s) = super::marker()? else {
            return Ok(Self(SystemCore::verify()?.0));
        };
        if !s.release.trusted() {
            let attested =
                super::verify_online(Some(&s.release.version), &super::AtomicBool::new(false))?;
            if attested != s.release {
                return Err(super::MANIFEST.into());
            }
        }
        let dir = super::versions_dir(false)?.join(&s.folder);
        Self::package(&dir, &s.release)
    }
    pub(super) fn package(dir: &Path, release: &super::Package) -> Res<Self> {
        if !release.trusted() || release.size > super::LIMIT {
            return Err(INVALID.into());
        }
        let mut handles = vec![hold_dir(dir.parent().ok_or(INVALID)?)?, hold_dir(dir)?];
        for entry in super::REQUIRED.into_iter().chain(["package.zip"]) {
            handles.push(hold_file(&dir.join(entry))?);
        }
        let path = dir.join("package.zip");
        if std::fs::metadata(&path).map_err(|_| INVALID)?.len() != release.size {
            return Err(INVALID.into());
        }
        super::inspect(
            dir,
            release,
            &std::fs::read(path).map_err(|_| INVALID)?,
            false,
        )?;
        Ok(Self(Arc::new(Bound {
            exe: dir.join("xray.exe"),
            _handles: handles,
        })))
    }
    pub(crate) fn dir(&self) -> &Path {
        self.0.exe.parent().expect("authenticated SOCKS directory")
    }
}
impl SystemCore {
    pub(crate) fn verify() -> Res<Self> {
        Self::bind(&system_executable()?)
    }
    pub(crate) fn bind(expected: &Path) -> Res<Self> {
        let exe = system_executable()?;
        if expected != exe {
            return Err(INVALID.into());
        }
        let dir = exe.parent().ok_or(INVALID)?;
        let mut handles = vec![hold_dir(dir.parent().ok_or(INVALID)?)?, hold_dir(dir)?];
        let mut pinned = false;
        for line in include_str!("../data/vpn-sha256.txt").lines() {
            let (rel, digest) = line.split_once(' ').ok_or(INVALID)?;
            let Some(name) = rel.strip_prefix("Xray/") else {
                continue;
            };
            let path = dir.join(name);
            let file = hold_file(&path)?;
            assets::check(&path, digest)?;
            pinned |= path == exe;
            handles.push(file);
        }
        if !pinned {
            return Err(INVALID.into());
        }
        Ok(Self(Arc::new(Bound {
            exe,
            _handles: handles,
        })))
    }
    pub(crate) fn exe(&self) -> &Path {
        &self.0.exe
    }
    pub(crate) fn dir(&self) -> &Path {
        self.exe().parent().expect("authenticated core directory")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_system_core_is_eligible_for_the_guard() {
        let path = system_executable().unwrap();
        assert!(path.ends_with("Vpn/Xray/xray.exe"));
        let other = path.with_file_name("other.exe");
        assert!(SystemCore::bind(&other).is_err());
        let pins = include_str!("../data/vpn-sha256.txt");
        for name in ["xray.exe", "wintun.dll", "geoip.dat", "geosite.dat"] {
            assert_eq!(
                pins.lines()
                    .filter(|s| s.starts_with(&format!("Xray/{name} ")))
                    .count(),
                1
            );
        }
    }
}
