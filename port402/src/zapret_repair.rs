//! Only the exact Classic service verified by the bridge can be handed over.
use super::{
    Choice, Controller, Res,
    diagnostics::{self, ServiceState},
    processes, verify,
};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
const BLOCKED: &str = "В другой установке уже запущен Zapret. Остановите его в той программе, если хотите запустить эту копию.";
pub(super) fn reserve() -> Res<OwnedHandle> {
    use windows_sys::{
        Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::CreateMutexW,
        },
        core::w,
    };
    // SAFETY: initial ownership is false. Existence until the last close is
    // sufficient to serialize starts, independent of which thread drops it.
    unsafe {
        let raw = CreateMutexW(
            std::ptr::null(),
            0,
            w!("Global\\NespamfixRustZapretStarting"),
        );
        let error = GetLastError();
        if raw.is_null() {
            return Err("Не удалось проверить запуск другой копии Zapret".into());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        if error == ERROR_ALREADY_EXISTS {
            return Err(BLOCKED.into());
        }
        Ok(handle)
    }
}
pub(super) fn check(services: [ServiceState; 2], pids: &[u32], own: Option<u32>) -> Res<()> {
    use ServiceState::*;
    let classic = services[0] == Running && own.is_some()
        && super::boot::classic::Existing::attach().is_some_and(|s| Some(s.pid) == own);
    if (services[0] == Running && !classic) || services[1] == Running
        || pids.iter().any(|&p| Some(p) != own) {
        return Err(BLOCKED.into());
    }
    if services.contains(&Changing) {
        return Err("Состояние службы меняется. Дождитесь окончания операции.".into());
    }
    if services.contains(&Unknown) {
        return Err(
            "Не удалось проверить службы Windows. Повторите проверку с правами администратора."
                .into(),
        );
    }
    Ok(())
}
pub struct Inspection {
    pub choice: Choice,
    pub owned: Option<u32>,
    pub services: [ServiceState; 2],
    pub legacy: Option<super::legacy::Registration>,
    pub external: usize,
    pub conflict: Option<String>,
    pub verified: bool,
    pub configured: bool,
}
impl Inspection {
    pub fn read(choice: Choice, owned: Option<u32>, configured: bool) -> Self {
        let services = diagnostics::services();
        let list = processes::winws_pids();
        let external = list
            .as_ref()
            .map(|p| p.iter().filter(|&&id| Some(id) != owned).count())
            .unwrap_or_default();
        let conflict = list.and_then(|p| check(services, &p, owned)).err();
        let verified = verify(choice.v2).is_ok();
        Self {
            choice,
            owned,
            legacy: matches!(services[1], ServiceState::Running | ServiceState::Stopped)
                .then(super::legacy::inspect)
                .flatten(),
            services,
            external,
            conflict,
            verified,
            configured,
        }
    }
    pub fn ready(&self) -> bool {
        self.configured && self.verified && self.conflict.is_none()
    }
}
impl Controller {
    pub fn restart_checked(&mut self, c: Choice, expected_pid: Option<u32>) -> Res<String> {
        let _ = self.state();
        if self.pid() != expected_pid {
            return Err("Состояние Zapret изменилось. Повторите проверку".into());
        }
        if crate::updates::isolated_guest() {
            return Err("В режиме проверки разрешён только просмотр состояния".into());
        }
        let name = c.display_name();
        self.apply(c)?;
        Ok(format!("Zapret запущен · {name}"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ServiceState::*;
    #[test]
    fn no_foreign_or_unverifiable_process() {
        for states in [
            [Running, Absent],
            [Absent, Running],
            [Stopped, Changing],
            [Unknown, Stopped],
            [Changing, Unknown],
        ] {
            assert!(check(states, &[], None).is_err());
        }
        let inactive = [Stopped, Absent];
        assert!(check(inactive, &[], None).is_ok());
        assert!(check(inactive, &[155], Some(155)).is_ok());
        assert!(check(inactive, &[155, 788], Some(155)).is_err());
        assert!(check(inactive, &[155], None).is_err());
    }
    #[test]
    #[ignore = "Read-only service check in guest, no control handles"]
    fn vm_repair() {
        assert!(crate::updates::isolated_guest());
        let initial = processes::winws_pids().unwrap();
        let choice =
            Choice::from(&serde_json::json!({"zapretGeneration":2,"strategyV2":"general"}));
        let info = Inspection::read(choice.clone(), None, true);
        println!(
            "SCM {:?}, external processes {}, package verified {}",
            info.services, info.external, info.verified
        );
        assert!(info.verified);
        assert_eq!(
            info.ready(),
            initial.is_empty() && check(info.services, &initial, None).is_ok()
        );
        let mut controller = Controller::default();
        assert!(controller.restart_checked(choice, None).is_err());
        assert!(controller.state().is_none());
        assert_eq!(initial, processes::winws_pids().unwrap());
        assert_eq!(info.services, diagnostics::services())
    }
}
