//! Manual unregistration for a known standalone package. This never runs
//! service.bat, writes startup preferences or manipulates any driver.
//! The operator must select the original folder, then confirm the exact item.
use super::{CHANGED, Handle, QUERY, Res, assets, processes, win_error, write_access};
use std::{
    fs::File,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE, GetLastError},
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        },
        System::Services::*,
    },
    core::w,
};
const NO_MATCH: &str = "Не удалось подтвердить отдельную установку Zapret. Регистрацию можно проверить в «Службах» Windows.";
const DENIED: &str = "Для изменения старой службы откройте Nespamfix с правами администратора.";
const EXPIRED: &str = "Подтверждение устарело. Проверьте службу заново.";
const DELETE_RIGHT: u32 = 0x0001_0000;
// Paired with bin/winws[2].exe from the same signed-off distribution.
// Neither file is ever interpreted as commands by this migration path.
const SCRIPTS: [&str; 2] = [
    "968cca9bd0ae685f0dababeb75cb9181950da3b64fd4948fb53ee39291baf413",
    "b3882e9b22b4015c0415cf7a6541a9c9378e4e86f43ed3a3f82c5cf396f01acb",
];
fn find(rights: u32) -> Res<Option<Handle>> {
    let manager = Handle::manager(SC_MANAGER_CONNECT)?;
    let raw = unsafe { OpenServiceW(manager.0, w!("zapret"), rights) };
    if !raw.is_null() {
        return Ok(Some(Handle(raw)));
    }
    match unsafe { GetLastError() } {
        ERROR_SERVICE_DOES_NOT_EXIST => Ok(None),
        ERROR_SERVICE_MARKED_FOR_DELETE => Err("Служба zapret уже помечена на удаление.".into()),
        _ => Err(DENIED.into()),
    }
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Registration {
    slot: String,
    command: String,
    start: u32,
    root: PathBuf,
    v2: bool,
    running: Option<(u32, u64)>,
}
fn target(display: &str, command: &str) -> Option<(PathBuf, bool)> {
    if display != "zapret" || command.chars().any(char::is_control) {
        return None;
    }
    let (path, rest) = command.strip_prefix('"')?.split_once('"')?;
    if !rest.starts_with(' ') || !rest.contains("--wf-") || !rest.contains("--filter-") {
        return None;
    }
    let file = processes::local_image(path)?;
    let v2 = match file.to_lowercase().as_str() {
        "winws.exe" => false,
        "winws2.exe" => true,
        _ => return None,
    };
    let bin = Path::new(path).parent()?;
    if !bin.file_name()?.to_str()?.eq_ignore_ascii_case("bin") {
        return None;
    }
    let root = bin.parent()?;
    root.parent()?;
    if path.len() > 240 || path.split('\\').any(|part| part.ends_with(['.', ' '])) {
        return None;
    }
    Some((root.to_owned(), v2))
}
impl Registration {
    pub(crate) fn path(&self) -> String {
        self.root.display().to_string()
    }
    pub(crate) fn running(&self) -> bool {
        self.running.is_some()
    }
    pub(crate) fn description(&self) -> String {
        let generation = if self.v2 { "Zapret 2" } else { "Zapret 1" };
        let state = self.running.map_or_else(
            || "остановлена".to_owned(),
            |(pid, _)| format!("работает · PID {pid}"),
        );
        format!("{generation} · {state}")
    }
    fn read(service: &Handle) -> Res<Self> {
        let (display, command, start) = service.configuration()?;
        let (root, v2) = target(&display, &command).ok_or(NO_MATCH)?;
        if !matches!(
            start,
            SERVICE_AUTO_START | SERVICE_DEMAND_START | SERVICE_DISABLED
        ) {
            return Err(NO_MATCH.into());
        }
        let status = service.status()?;
        let running = match (status.dwCurrentState, status.dwProcessId) {
            (SERVICE_STOPPED, 0) => None,
            (SERVICE_RUNNING, pid) if pid != 0 => {
                let entry = processes::snapshot()?
                    .into_iter()
                    .find(|e| e.pid == pid)
                    .ok_or(CHANGED)?;
                let image = processes::image(&entry).ok_or(CHANGED)?;
                let expected = root
                    .join("bin")
                    .join(if v2 { "winws2.exe" } else { "winws.exe" });
                if image.born == 0
                    || !image
                        .path
                        .eq_ignore_ascii_case(expected.to_str().ok_or(NO_MATCH)?)
                {
                    return Err(NO_MATCH.into());
                }
                Some((pid, image.born))
            }
            _ => return Err(CHANGED.into()),
        };
        Ok(Self {
            slot: crate::updates::runtime::slot()?,
            command,
            start,
            root,
            v2,
            running,
        })
    }
    fn pins(&self) -> Res<Vec<File>> {
        let mut files = vec![];
        let bin = self.root.join("bin");
        for dir in bin.ancestors().take_while(|d| d.parent().is_some()) {
            assets::ordinary(dir, true)?;
            files.push(
                File::options()
                    .read(true)
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                    .open(dir)
                    .map_err(|_| NO_MATCH)?,
            );
            assets::ordinary(dir, true)?;
        }
        let stock = super::super::stock(self.v2);
        let executable = super::executable(self.v2);
        let digest = stock.files.get(executable).ok_or(NO_MATCH)?;
        for (rel, want, limit) in [
            (executable, digest.as_str(), 32 * 1024 * 1024),
            (
                "service.bat",
                SCRIPTS[usize::from(self.v2)],
                2 * 1024 * 1024,
            ),
        ] {
            let path = self.root.join(rel);
            assets::ordinary(&path, false)?;
            let held = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&path)
                .map_err(|_| NO_MATCH)?;
            assets::ordinary(&path, false)?;
            if held.metadata().map_err(|_| NO_MATCH)?.len() > limit
                || assets::check(&path, want).is_err()
            {
                return Err(NO_MATCH.into());
            }
            files.push(held);
        }
        Ok(files)
    }
}
pub(crate) fn inspect() -> Option<Registration> {
    if crate::updates::isolated_guest() {
        return None;
    }
    let service = find(QUERY).ok()??;
    Registration::read(&service).ok()
}
pub(crate) struct Permit {
    item: Registration,
    expires: Instant,
}
pub(crate) fn prepare(item: Registration, picked: PathBuf) -> Res<Permit> {
    write_access()?;
    let chosen = picked.to_str().ok_or(NO_MATCH)?;
    let chosen = chosen.strip_prefix(r"\\?\").unwrap_or(chosen);
    if !chosen.eq_ignore_ascii_case(item.root.to_str().ok_or(NO_MATCH)?) {
        return Err("Папка не совпадает с путём службы zapret.".into());
    }
    let _pins = item.pins()?;
    if inspect().as_ref() != Some(&item) {
        return Err(CHANGED.into());
    }
    Ok(Permit {
        item,
        expires: Instant::now() + Duration::from_secs(90),
    })
}
pub(crate) fn remove(permit: Permit) -> Res<String> {
    use crate::diagnostics::ServiceState;
    write_access()?;
    if Instant::now() >= permit.expires {
        return Err(EXPIRED.into());
    }
    let _operation = super::super::repair::reserve()?;
    let _vpn = crate::tunnel::reserve_for_restore()?;
    if !matches!(
        crate::diagnostics::services()[0],
        ServiceState::Absent | ServiceState::Stopped
    ) {
        return Err("Сначала завершите работу установленного Nespamfix.".into());
    }
    let item = permit.item;
    let _pins = item.pins()?;
    let mut rights = QUERY | DELETE_RIGHT;
    if item.running() {
        rights |= SERVICE_STOP
    }
    let Some(service) = find(rights)? else {
        return Ok("Служба zapret уже отсутствует".into());
    };
    if Registration::read(&service)? != item || Instant::now() >= permit.expires {
        return Err(CHANGED.into());
    }
    let mut stopped = item;
    if stopped.running() {
        if unsafe {
            ControlService(
                service.0,
                SERVICE_CONTROL_STOP,
                &mut SERVICE_STATUS::default(),
            )
        } == 0
        {
            return Err(win_error("Не удалось остановить службу zapret."));
        }
        service.wait(SERVICE_STOPPED)?;
        stopped.running = None;
    }
    if Registration::read(&service)? != stopped {
        return Err("Регистрация изменилась. Удаление отменено.".into());
    }
    if unsafe { DeleteService(service.0) } == 0 {
        return Err(win_error(
            "Служба остановлена. Не удалось удалить регистрацию zapret.",
        ));
    }
    drop(service);
    // Do not touch a newly created registration if the name is reused.
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        match find(QUERY){
            Ok(None)=>return Ok("Регистрация zapret удалена. Файлы и драйверы сохранены.".into()),
            Ok(Some(h)) if Registration::read(&h).as_ref().is_ok_and(|new|new!=&stopped)=>return Err(CHANGED.into()),
            _ if Instant::now()>=until=>return Err("Служба zapret помечена на удаление. Закройте «Службы» Windows и повторите проверку.".into()),
            _=>std::thread::sleep(Duration::from_millis(150))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_separate_registered_installation_can_be_reviewed() {
        let cmd =
            r#""D:\Программы\старый zapret\bin\winws2.exe" --wf-tcp-out=443 --filter-tcp=443"#;
        assert_eq!(
            target("zapret", cmd),
            Some((PathBuf::from(r"D:\Программы\старый zapret"), true))
        );
        for name in ["NespamfixZapret", "Nespamfix RustLab · Zapret", "unrelated"] {
            assert!(target(name, cmd).is_none());
        }
        for other in [
            cmd.replace("winws2.exe", "different.exe"),
            cmd.replace(r"\bin\", r"\bin\..\"),
            cmd.replace("D:", r"\\share"),
            cmd.replace("bin", "misc"),
            cmd.replace(" --wf-", " --other-"),
            cmd.replace("winws2.exe", "winws2.exe:other"),
            cmd.replace(" --filter-", "\r\n--filter-"),
        ] {
            assert!(target("zapret", &other).is_none());
        }
        for v2 in [false, true] {
            assert!(
                super::super::super::stock(v2)
                    .files
                    .contains_key(super::super::executable(v2))
            );
        }
    }
}
