//! Borrow only Classic's existing portable listener. Closing the window does
//! not close the proxy. The original process handle is held until explicit stop.
use super::*;
use crate::{assets, diagnostics, processes};
use std::net::Ipv4Addr;
const IMAGE: &str = r"C:\Nespamfix\Zapret\TgWsProxy.exe";
const CHANGED: &str = "Экземпляр TgWsProxy Classic изменился. Остановка отменена.";

fn config_matches(port: u16) -> Option<()> {
    let exe = Path::new(IMAGE);
    for folder in exe.ancestors().skip(1) {
        assets::ordinary(folder, true).ok()?;
    }
    assets::ordinary(exe, false).ok()?;
    let data = exe.parent()?.join("TgWsProxy_data");
    assets::ordinary(&data, true).ok()?;
    let path = data.join("config.json");
    assets::ordinary(&path, false).ok()?;
    if path.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    let source: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    let root = crate::updates::runtime::active().ok()?;
    let ours: Value = serde_json::from_str(&read_config(&root).ok()?).ok()?;
    (valid_secret(&source)
        && source["secret"] == ours["secret"]
        && source["port"] == port
        && ours["port"] == port)
        .then_some(())
}

// Only ask for a boolean about an already pinned process. Do not copy its
// command line into logs or accept paths/arguments from the imported profile.
fn portable(pid: u32) -> bool {
    let Ok(mut cmd) = crate::dns::system(r"WindowsPowerShell\v1.0\powershell.exe") else {
        return false;
    };
    let check = format!(
        r#"$p=Get-CimInstance Win32_Process -Filter 'ProcessId={pid}' -ErrorAction Stop; if($p.CommandLine -match '(?:^|\s)"?--portable"?(?:\s|$)'){{exit 0}};exit 1"#
    );
    let Ok(mut child) = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", &check])
        .stdout(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => thread::sleep(Duration::from_millis(40)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

pub(super) struct Existing {
    pub(super) pid: u32,
    port: u16,
    process: OwnedHandle,
}
impl Drop for Existing {
    fn drop(&mut self) {
        CLASSIC_LISTENER.store(false, std::sync::atomic::Ordering::Release);
    }
}
impl Existing {
    pub(super) fn attach(port: u16) -> Option<Self> {
        if !crate::classic::was_running().1 || crate::updates::isolated_guest() || port == 0 {
            return None;
        }
        let listeners = listener_ids(port, Ipv4Addr::LOCALHOST);
        let &[pid] = listeners.as_slice() else {
            return None;
        };
        if diagnostics::session(pid)? != diagnostics::session(std::process::id())? {
            return None;
        }
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                pid,
            )
        };
        if raw.is_null() {
            return None;
        }
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let rows = processes::snapshot().ok()?;
        let row = rows.iter().find(|r| r.pid == pid)?;
        let img = processes::image(row)?;
        if !img.path.eq_ignore_ascii_case(IMAGE) || img.born == 0 || !crate::classic::same_user(raw)
        {
            return None;
        }
        config_matches(port)?;
        if !portable(pid) {
            return None;
        }
        let instance = Self { pid, port, process };
        instance.alive().then_some(instance)
    }
    pub(super) fn alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
    pub(super) fn stop(&self) -> Result<(), String> {
        if !self.alive()
            || listener_ids(self.port, Ipv4Addr::LOCALHOST) != [self.pid]
            || config_matches(self.port).is_none()
        {
            return Err(CHANGED.into());
        }
        // A PyInstaller parent only waits for this worker to finish. Never
        // terminate a parent, a process found by name, or a replacement PID.
        let h = self.process.as_raw_handle();
        if unsafe { TerminateProcess(h, 0) } == 0 || unsafe { WaitForSingleObject(h, 5000) } != 0 {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}
