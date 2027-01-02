//! Content pins are compiled into the client. A checksum file next to a
//! downloaded EXE is never used as authority to run that EXE elevated.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
type Res<T> = Result<T, String>;
pub fn base() -> Res<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
        .ok_or_else(|| "Не найден каталог программы".into())
}
pub fn ordinary(path: &Path, dir: bool) -> Res<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| {
        m.file_attributes() & 0x400 == 0 && if dir { m.is_dir() } else { m.is_file() }
    }) {
        return Ok(());
    }
    Err(format!(
        "Недоступен файл или каталог {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    ))
}
pub fn local_stamp(meta: &fs::Metadata, with_time: bool) -> String {
    filetime_stamp(meta.last_write_time(), with_time)
}
pub fn filetime_stamp(t: u64, with_time: bool) -> String {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    let stamp = FILETIME {
        dwHighDateTime: (t >> 32) as u32,
        dwLowDateTime: t as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: separate initialized structs. Null selects the machine's time zone.
    if unsafe {
        FileTimeToSystemTime(&stamp, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
    } {
        return String::new();
    }
    let mut date = format!("{:02}.{:02}.{}", local.wDay, local.wMonth, local.wYear);
    if with_time {
        date.push_str(&format!(" · {:02}:{:02}", local.wHour, local.wMinute));
    }
    date
}
pub fn digest(path: &Path) -> Res<String> {
    ordinary(path, false)?;
    let mut file = fs::File::open(path).map_err(|_| "Не удалось открыть компонент")?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|_| "Ошибка чтения компонента")?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
pub fn check(path: &Path, expected: &str) -> Res<()> {
    if !digest(path)?.eq_ignore_ascii_case(expected) {
        return Err(format!(
            "Контрольная сумма {} не совпала. Восстановите сборку.",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    Ok(())
}
pub const TG: &str = "859575ced24c65fadfa189bef8c75611f3f0a149633e553320434625fa84d67a";

/// Only the verified executable and its private data folder belong beside
/// the launcher. Do not execute from a directory with an extra DLL or link.
pub(crate) fn telegram_directory(dir: &Path) -> Res<()> {
    const UNSAFE: &str = "В каталоге TgWsProxy есть посторонние файлы. Проверьте папку компонента.";
    ordinary(dir, true)?;
    for item in fs::read_dir(dir).map_err(|_| UNSAFE)? {
        let entry = item.map_err(|_| UNSAFE)?;
        let name = entry.file_name();
        let data = name.eq_ignore_ascii_case("TgWsProxy_data");
        if !data && !name.eq_ignore_ascii_case("TgWsProxy.exe") {
            return Err(UNSAFE.into());
        }
        ordinary(&entry.path(), data)?;
        if data {
            for item in fs::read_dir(entry.path()).map_err(|_| UNSAFE)? {
                let file = item.map_err(|_| UNSAFE)?.path();
                ordinary(&file, false)?;
                let ext = file
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "exe"
                        | "com"
                        | "dll"
                        | "ocx"
                        | "pyd"
                        | "py"
                        | "pyc"
                        | "zip"
                        | "manifest"
                        | "bat"
                        | "cmd"
                        | "ps1"
                ) {
                    return Err(UNSAFE.into());
                }
            }
        }
    }
    Ok(())
}
pub fn verify_telegram() -> Res<()> {
    let path = crate::updates::tg_exe()?;
    telegram_directory(path.parent().ok_or("Недоступен каталог TgWsProxy")?)?;
    crate::updates::telegram_version(&path).map(|_| ())
}
// Trusted resources from the exact 1.2.1.403 release used by package.ps1.
// Native helpers are compiled separately by the Rust workspace.
pub fn verify_vpn() -> Res<()> {
    let dir = base()?.join("Vpn");
    ordinary(&dir, true)?;
    for line in include_str!("../data/vpn-sha256.txt").lines() {
        let (rel, hash) = line.split_once(' ').ok_or("Ошибка каталога VPN")?;
        let path = dir.join(rel);
        ordinary(path.parent().unwrap(), true)?;
        check(&path, hash)?;
    }
    for name in ["Rust402Binding.exe", "Rust402Guard.exe", "Rust402Relay.exe"] {
        ordinary(&dir.join(name), false)?;
    }
    Ok(())
}
