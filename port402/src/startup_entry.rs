//! User-scoped startup. A portable copy can only modify a value it owns.
use std::path::Path;
use windows_sys::{
    Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
    core::{PCWSTR, w},
};
const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("NespamfixRustLab");
const ERROR: &str = "Не удалось проверить автозапуск текущего пользователя";
const OTHER: &str =
    "Автозапуск настроен для другой копии Nespamfix. Сначала выключите его в той копии.";
type Res<T> = Result<T, String>;
fn command(exe: &Path) -> Res<String> {
    let s = exe
        .to_str()
        .filter(|s| !s.contains('"') && s.chars().all(|c| !c.is_control()))
        .ok_or(ERROR)?;
    let v = format!("\"{s}\" --startup");
    if !exe.is_absolute() || v.encode_utf16().count() > 258 {
        return Err("Для автозапуска распакуйте клиент по более короткому пути".into());
    }
    Ok(v)
}
trait Entry {
    fn read(&self) -> Res<Option<String>>;
    fn set(&mut self, expected: Option<&str>, value: Option<&str>) -> Res<()>;
}
struct Windows;
impl Entry for Windows {
    fn read(&self) -> Res<Option<String>> {
        let mut data = [0u16; 520];
        let mut bytes = std::mem::size_of_val(&data) as u32;
        // SAFETY: the predefined current-user handle and static name are valid;
        // the size is in bytes and the buffer is kept live until we return.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                KEY,
                NAME,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        let length = bytes as usize / 2;
        if rc != 0
            || bytes % 2 != 0
            || length == 0
            || length > data.len()
            || data[length - 1] != 0
            || data[..length - 1].contains(&0)
        {
            return Err(ERROR.into());
        }
        String::from_utf16(&data[..length - 1])
            .map(Some)
            .map_err(|_| ERROR.into())
    }
    fn set(&mut self, expected: Option<&str>, value: Option<&str>) -> Res<()> {
        if crate::updates::isolated_guest() {
            return Err("Проверка интерфейса не меняет автозапуск Windows".into());
        }
        if self.read()?.as_deref() != expected {
            return Err(OTHER.into());
        }
        // SAFETY: only this user's exact named value is written or removed.
        // Never delete a key. The UTF-16 string includes the terminator.
        let rc = if let Some(v) = value {
            let bytes = v.encode_utf16().chain([0]).collect::<Vec<_>>();
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    NAME,
                    REG_SZ,
                    bytes.as_ptr().cast(),
                    (bytes.len() * 2) as _,
                )
            }
        } else {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) }
        };
        if rc != 0 || self.read()?.as_deref() != value {
            return Err("Не удалось сохранить автозапуск".into());
        }
        Ok(())
    }
}
enum Action<'a> {
    Enable,
    Disable,
    Move(&'a Path),
}
fn change(entry: &mut impl Entry, exe: &Path, change: Action<'_>) -> Res<()> {
    let own = command(exe)?;
    let existing = entry.read()?;
    match existing.as_deref() {
        None => {
            if matches!(change, Action::Enable) {
                entry.set(None, Some(&own))
            } else {
                Ok(())
            }
        }
        Some(s) if s != own => Err(OTHER.into()),
        Some(_) => match change {
            Action::Enable => Ok(()),
            Action::Disable => entry.set(Some(&own), None),
            Action::Move(path) => entry.set(Some(&own), Some(&command(path)?)),
        },
    }
}
pub fn registered() -> bool {
    if let Some(p)=crate::classic::root(){return std::fs::read(p.join("settings.json")).ok().and_then(|b|serde_json::from_slice::<serde_json::Value>(&b).ok()).is_some_and(|c|c["classicStartup"]==true)}
    let Some(own) = std::env::current_exe().ok().and_then(|p| command(&p).ok()) else {
        return false;
    };
    Windows.read().ok().flatten().is_some_and(|v| v == own)
}
pub fn startup(enabled: bool) -> Res<()> {
    if crate::classic::root().is_some(){return Err("Автозапуск управляется установленной версией Classic".into())}
    let path = std::env::current_exe().map_err(|_| ERROR)?;
    change(
        &mut Windows,
        &path,
        if enabled {
            Action::Enable
        } else {
            Action::Disable
        },
    )
}
pub(crate) fn follow_update(old: &Path, new: &Path) -> Res<()> {
    if crate::updates::isolated_guest() {
        return Ok(());
    }
    if std::env::current_exe().ok().as_deref() != Some(old)
        || old.parent().and_then(Path::parent) != new.parent().and_then(Path::parent)
        || old.file_name() != new.file_name()
    {
        return Err(OTHER.into());
    }
    change(&mut Windows, old, Action::Move(new))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake(Option<String>, bool);
    impl Entry for Fake {
        fn read(&self) -> Res<Option<String>> {
            Ok(self.0.clone())
        }
        fn set(&mut self, prior: Option<&str>, next: Option<&str>) -> Res<()> {
            if self.1 {
                self.0 = Some("different owner".into())
            }
            if self.0.as_deref() != prior {
                return Err(OTHER.into());
            }
            self.0 = next.map(ToOwned::to_owned);
            Ok(())
        }
    }
    #[test]
    fn settings_and_updates_are_owner_scoped() {
        let mut test = Fake::default();
        let old = Path::new(r"C:\первый клиент\nespam402.exe");
        let next = Path::new(r"C:\client\nespam402.exe");
        change(&mut test, old, Action::Move(next)).unwrap();
        assert_eq!(test.0, None);
        change(&mut test, old, Action::Enable).unwrap();
        assert_eq!(
            test.0.as_deref(),
            Some(r#""C:\первый клиент\nespam402.exe" --startup"#)
        );
        for op in [Action::Enable, Action::Disable, Action::Move(old)] {
            assert!(change(&mut test, next, op).is_err())
        }
        change(&mut test, old, Action::Move(next)).unwrap();
        assert_eq!(test.0, Some(command(next).unwrap()));
        change(&mut test, next, Action::Disable).unwrap();
        assert_eq!(test.0, None);
        test.1 = true;
        assert!(change(&mut test, old, Action::Enable).is_err());
        assert_eq!(test.0.as_deref(), Some("different owner"));
        assert!(command(Path::new("program.exe")).is_err());
        assert!(command(Path::new(&format!(r"C:\{}\x.exe", "a".repeat(252)))).is_err());
    }
}
