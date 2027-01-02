//! Attach in place. Never execute a command taken from the service registry.
use super::*;
const CLASSIC: *const u16 = w!("NespamfixZapret");
const V1: &str = r"C:\Nespamfix\Zapret\bin\winws.exe";
const V2: &str = r"C:\Nespamfix\Zapret\v2\bin\winws2.exe";

fn open(rights: u32) -> Res<Handle> {
    let scm = Handle::manager(SC_MANAGER_CONNECT)?;
    let h = unsafe { OpenServiceW(scm.0, CLASSIC, QUERY | rights) };
    if h.is_null() {
        return Err(win_error(SCM));
    }
    Ok(Handle(h))
}

// Classic strategies can exceed the 8192-byte QueryServiceConfigW limit.
// Read the unexpanded SCM values from this one fixed machine key. The live
// service handle, PID, creation time and image remain mandatory below.
fn registered_command() -> Res<String> {
    use windows_sys::Win32::System::Registry::*;
    const KEY: *const u16 = w!("SYSTEM\\CurrentControlSet\\Services\\NespamfixZapret");
    let read = |name, capacity| -> Res<String> {
        let mut data = vec![0u16; capacity];
        let mut bytes = (data.len() * 2) as u32;
        // SAFETY: all names are constant wide strings. The buffer is sized
        // in bytes and is never read past the returned count.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                KEY,
                name,
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc != 0 || bytes < 2 || bytes % 2 != 0 || bytes as usize > data.len() * 2 {
            return Err(OWNERSHIP.into());
        }
        let value = &data[..bytes as usize / 2];
        if value.last() != Some(&0) || value[..value.len() - 1].contains(&0) {
            return Err(OWNERSHIP.into());
        }
        String::from_utf16(&value[..value.len() - 1]).map_err(|_| OWNERSHIP.into())
    };
    if !read(w!("ObjectName"), 128)?.eq_ignore_ascii_case("LocalSystem") {
        return Err(OWNERSHIP.into());
    }
    read(w!("ImagePath"), 32768)
}

fn binary(command: &str) -> Option<&str> {
    let line = command.trim_start_matches([' ', '\t']);
    let (exe, args) = if let Some(quoted) = line.strip_prefix('"') {
        quoted.split_once('"')?
    } else {
        line.split_at(line.find([' ', '\t'])?)
    };
    (args.starts_with([' ', '\t']) && [V1, V2].iter().any(|e| exe.eq_ignore_ascii_case(e)))
        .then_some(exe)
}

#[derive(PartialEq)]
pub(in crate::zapret) struct Existing {
    pub(in crate::zapret) pid: u32,
    born: u64,
    command: String,
}
impl Existing {
    fn identify(h: &Handle) -> Res<Self> {
        let s = h.status()?;
        let pid = s.dwProcessId;
        if s.dwServiceType != SERVICE_WIN32_OWN_PROCESS
            || s.dwCurrentState != SERVICE_RUNNING
            || pid == 0
        {
            return Err(CHANGED.into());
        }
        let command = registered_command()?;
        let exe = binary(&command).ok_or(OWNERSHIP)?;
        let row = processes::snapshot()?
            .into_iter()
            .find(|p| p.pid == pid)
            .ok_or(CHANGED)?;
        let img = processes::image(&row).ok_or(CHANGED)?;
        if !img.path.eq_ignore_ascii_case(exe) || img.born == 0 {
            return Err(OWNERSHIP.into());
        }
        let path = Path::new(exe);
        assets::ordinary(path, false)?;
        for dir in path.ancestors().skip(1) {
            assets::ordinary(dir, true)?;
        }
        Ok(Self {
            pid,
            born: img.born,
            command,
        })
    }
    pub(in crate::zapret) fn attach() -> Option<Self> {
        if crate::classic::root().is_none() || crate::updates::isolated_guest() {
            return None;
        }
        Self::identify(&open(0).ok()?).ok()
    }
    pub(in crate::zapret) fn v2(&self) -> bool {
        binary(&self.command).is_some_and(|s| s.eq_ignore_ascii_case(V2))
    }
    pub(in crate::zapret) fn live(&self) -> bool {
        open(0)
            .and_then(|h| Self::identify(&h))
            .is_ok_and(|other| other == *self)
    }
    pub(in crate::zapret) fn stop(&self) -> Res<()> {
        write_access()?;
        let h = open(SERVICE_STOP)?;
        if Self::identify(&h)? != *self {
            return Err(CHANGED.into());
        }
        if unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) } == 0
        {
            return Err(win_error("Не удалось остановить Zapret Classic."));
        }
        h.wait(SERVICE_STOPPED)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classic_service_requires_exact_installation() {
        let long = format!("\"{V2}\" {}", "--new ".repeat(1000));
        assert_eq!(binary(&long), Some(V2));
        for exe in [V1, V2] {
            assert_eq!(binary(&format!("{exe} --chdir --wf-tcp=443")), Some(exe));
            assert_eq!(binary(&format!("{exe}\t--wf-tcp=443")), Some(exe));
            for bad in [
                format!("{exe}.bak --chdir"),
                format!("{exe}\" --chdir"),
                format!("\"{exe}\"suffix --chdir"),
                format!("\"{exe} --chdir"),
            ] {
                assert!(binary(&bad).is_none());
            }
            assert_eq!(binary(&format!("\"{exe}\" --wf-tcp=443")), Some(exe));
        }
        for exe in [
            r"D:\Other\bin\winws.exe",
            r"C:\Nespamfix\Zapret\bin\winws2.exe",
            r"C:\Nespamfix\Zapret\bin\winws.exe.bak",
        ] {
            assert!(binary(&format!("\"{exe}\" --wf-tcp=443")).is_none());
        }
    }
}
