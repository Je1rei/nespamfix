//! Optional machine startup for the Rust client. The user's profile, shortcuts
//! and update selectors are never used as evidence of machine consent.
//! The Classic bridge can control a verified existing service, but never
//! inherits permission to change its registration or its startup mode.
//! An explicitly requested legacy migration is handled in its own module.
#[path = "zapret_legacy.rs"]
pub(crate) mod legacy;
#[path = "zapret_classic.rs"]
pub(super) mod classic;
use super::{Choice, Prepared, Res, Work, assets, processes};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    hash::{BuildHasher, RandomState},
    mem::size_of,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, GetLastError, LocalFree},
        Security::{
            ACCESS_ALLOWED_ACE, ACL,
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl,
            IsValidAcl, IsWellKnownSid, OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION,
            SE_DACL_PROTECTED, SECURITY_ATTRIBUTES, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        },
        Storage::FileSystem::{CreateDirectoryW, FILE_ALL_ACCESS},
        System::{Com::CoTaskMemFree, Services::*},
        UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath},
    },
    core::w,
};

const NAME: *const u16 = w!("NespamfixRustLabZapret");
const TITLE: *const u16 = w!("Nespamfix RustLab · Zapret");
const OWNERSHIP: &str =
    "Служба Zapret принадлежит другой копии или её параметры изменились. Служба не изменена.";
const FILES: &str = "Не удалось подготовить защищённую копию Zapret в Program Files.";
const SCM: &str = "Нет доступа к службе Zapret. Откройте клиент с правами администратора.";
const CHANGED: &str =
    "Состояние службы Zapret изменилось. Обновите состояние и повторите действие.";
const PARAMS: &str =
    "Не удалось проверить параметры службы Zapret. Сохранён прежний режим запуска.";
const QUERY: u32 = SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS;
const MANAGE: u32 = QUERY | SERVICE_START | SERVICE_STOP | SERVICE_CHANGE_CONFIG | 0x0001_0000; // DELETE
const PERSONAL: [&str; 4] = [
    "list-general-user.txt",
    "list-exclude-user.txt",
    "ipset-exclude-user.txt",
    "ipset-all.txt",
];

fn write_access() -> Res<()> {
    if !crate::tunnel::admin() || crate::updates::isolated_guest() {
        return Err(SCM.into());
    }
    Ok(())
}
pub(crate) fn programs() -> Res<PathBuf> {
    // Resolve a machine known folder, never a user-controlled environment
    // variable. The shell owns the terminated string until CoTaskMemFree.
    unsafe {
        let mut p = ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, ptr::null_mut(), &mut p);
        if hr < 0 || p.is_null() {
            if !p.is_null() {
                CoTaskMemFree(p.cast())
            }
            return Err(FILES.into());
        }
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1
        }
        let text = String::from_utf16(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p.cast());
        let root = PathBuf::from(text.map_err(|_| FILES)?);
        if root.to_string_lossy().as_bytes().get(1..3) != Some(b":\\") {
            return Err(FILES.into());
        }
        assets::ordinary(&root, true)?;
        Ok(root)
    }
}
fn home() -> Res<PathBuf> {
    Ok(programs()?.join(format!(
        "Nespamfix RustLab Zapret {}",
        crate::updates::runtime::slot()?
    )))
}
// A previous directory, including a previous consent marker, only counts
// while Windows still reports the protected owner and both inheritable grants.
// Never fix the ACL of a pre-existing directory on behalf of this application.
fn protected_directory(dir: &Path) -> Res<()> {
    assets::ordinary(dir, true)?;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let (mut owner, mut acl, mut sd) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        let code = GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut sd,
        );
        if code != 0 || sd.is_null() {
            return Err(FILES.into());
        }
        // owner and acl are interior pointers to sd.
        let (mut flags, mut version) = (0, 0);
        let ok = !owner.is_null()
            && IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0
            && GetSecurityDescriptorControl(sd, &mut flags, &mut version) != 0
            && flags & SE_DACL_PROTECTED != 0
            && private_grants(acl);
        LocalFree(sd);
        if !ok {
            return Err(OWNERSHIP.into());
        }
    }
    Ok(())
}

// The ACL is borrowed from a live Windows descriptor returned by the OS.
// Restrict the two ACEs to conventional ACCESS_ALLOWED entries with no
// object-specific flags, deny/conditional entries or extra trustees.
unsafe fn private_grants(acl: *const ACL) -> bool {
    unsafe {
        if acl.is_null() || IsValidAcl(acl) == 0 || (*acl).AceCount != 2 {
            return false;
        }
        let mut trustees = 0;
        for i in 0..2 {
            let mut raw = ptr::null_mut();
            if GetAce(acl, i, &mut raw) == 0 || raw.is_null() {
                return false;
            }
            let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
            if (*ace).Header.AceType != 0
                || u32::from((*ace).Header.AceFlags) != (CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE)
                || usize::from((*ace).Header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() + 8
                || (*ace).Mask != FILE_ALL_ACCESS
            {
                return false;
            }
            let sid = ptr::addr_of_mut!((*ace).SidStart).cast();
            if IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0 {
                trustees |= 1
            } else if IsWellKnownSid(sid, WinLocalSystemSid) != 0 {
                trustees |= 2
            } else {
                return false;
            }
        }
        trustees == 3
    }
}
fn private(dir: &Path) -> Res<()> {
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    // Set the protected owner and inheritable ACL at creation. Do not repair
    // or reuse a directory that appeared while the user was confirming.
    unsafe {
        let mut sd = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)"),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
        {
            return Err(FILES.into());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let made = CreateDirectoryW(path.as_ptr(), &sa);
        LocalFree(sd);
        if made == 0 {
            return Err(FILES.into());
        }
    }
    protected_directory(dir)
}

pub(super) fn allowed() -> Res<bool> {
    let dir = home()?;
    if !dir.try_exists().map_err(|_| SCM)? {
        return Ok(false);
    }
    protected_directory(&dir)?;
    let rule = dir.join("auto-start");
    if !rule.try_exists().map_err(|_| SCM)? {
        return Ok(false);
    }
    assets::ordinary(&rule, false)?;
    if fs::read_to_string(rule).map_err(|_| SCM)? != crate::updates::runtime::slot()? {
        return Err(OWNERSHIP.into());
    }
    Ok(true)
}
pub(super) fn consent(enable: bool) -> Res<()> {
    use std::io::Write;
    write_access()?;
    let dir = home()?;
    if allowed()? == enable {
        return Ok(());
    }
    let file = dir.join("auto-start");
    if enable {
        if !dir.try_exists().map_err(|_| FILES)? {
            private(&dir)?
        }
        protected_directory(&dir)?;
        let slot = crate::updates::runtime::slot()?;
        let mut f = fs::File::create_new(&file).map_err(|_| FILES)?;
        if f.write_all(slot.as_bytes())
            .and_then(|_| f.sync_all())
            .is_err()
        {
            drop(f);
            let _ = fs::remove_file(file);
            return Err(FILES.into());
        }
    } else {
        fs::remove_file(file).map_err(|_| FILES)?;
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    choice: Choice,
    args: Vec<String>,
    files: BTreeMap<String, String>,
}
fn relative(rel: &str) -> bool {
    let Some((folder, file)) = rel.split_once('/') else {
        return false;
    };
    (matches!(folder, "bin" | "lua" | "lists") || (folder == "private" && PERSONAL.contains(&file)))
        && !file.is_empty()
        && !file.contains("..")
        && !file.starts_with('.')
        && !file.ends_with('.')
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && !matches!(
            file.split('.')
                .next()
                .unwrap_or("")
                .to_ascii_uppercase()
                .as_str(),
            "AUX"
                | "CON"
                | "PRN"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}
fn slash(p: &Path) -> Res<String> {
    Ok(p.to_str().ok_or(PARAMS)?.replace('\\', "/"))
}
fn config(args: &[String], dir: &Path, files: &BTreeMap<String, String>) -> Res<String> {
    // WinWS reads one quoted option per line. Reject command expansion even
    // for package names, option values and embedded paths. No cmd/bat runner.
    let prefix = format!("{}/", slash(dir)?);
    let mut body = String::new();
    for arg in args {
        if !arg.starts_with("--")
            || arg
                .chars()
                .any(|c| c.is_control() || "\"'\\\x60$%;&|<>".contains(c))
            || arg.contains("../")
        {
            return Err(PARAMS.into());
        }
        if let Some(code) = arg.strip_prefix("--lua-init=")
            && code != "zero256=string.rep(string.char(0),256)"
        {
            let rel = code
                .strip_prefix('@')
                .and_then(|p| p.strip_prefix(&prefix))
                .ok_or(PARAMS)?;
            if !rel.starts_with("lua/") || !rel.ends_with(".lua") || !files.contains_key(rel) {
                return Err(PARAMS.into());
            }
        }
        let mut tail = arg.as_str();
        while let Some(i) = tail.find(":/") {
            let n = i.checked_sub(1).ok_or(PARAMS)?;
            let rest = tail
                .get(n..)
                .and_then(|s| s.strip_prefix(&prefix))
                .ok_or(PARAMS)?;
            if !files.keys().any(|f| {
                rest.strip_prefix(f)
                    .is_some_and(|s| s.is_empty() || s.starts_with([',', ':', '+']))
            }) {
                return Err(PARAMS.into());
            }
            tail = rest;
        }
        body.push('"');
        body.push_str(arg);
        body.push_str("\"\n");
    }
    if body.is_empty() || body.len() > 60000 {
        return Err(PARAMS.into());
    }
    Ok(body)
}
fn executable(v2: bool) -> &'static str {
    if v2 {
        "bin/winws2.exe"
    } else {
        "bin/winws.exe"
    }
}
// The bundled Cygwin runtime expands @"path with spaces" before WinWS
// parses its options. Quoting the leading @ instead bypasses expansion.
fn response(dir: &Path) -> Res<String> {
    let cfg = slash(&dir.join("arguments.conf"))?;
    if cfg.contains(['%', '"', '\r', '\n', '\0']) {
        return Err(PARAMS.into());
    }
    Ok(format!("@\"{cfg}\""))
}
fn command(dir: &Path, v2: bool) -> Res<String> {
    let exe = dir
        .join("bin")
        .join(if v2 { "winws2.exe" } else { "winws.exe" });
    Ok(format!("\"{}\" {}", exe.display(), response(dir)?))
}
fn known_command(cmd: &str, dir: &Path, v2: bool) -> Res<bool> {
    let expected = command(dir, v2)?;
    // Older builds stored the @ inside the quotes. Still recognize the
    // exact previous spelling for verified attachment and cleanup only.
    Ok(cmd == expected || cmd == expected.replacen("\" @\"", "\" \"@", 1))
}
fn revision_home(cmd: &str, parent: &Path) -> Res<PathBuf> {
    let exe = Path::new(
        cmd.strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .ok_or(OWNERSHIP)?
            .0,
    );
    let dir = exe.parent().and_then(Path::parent).ok_or(OWNERSHIP)?;
    let nonce = dir.file_name().and_then(|s| s.to_str()).ok_or(OWNERSHIP)?;
    if dir.parent() != Some(parent)
        || nonce.len() != 16
        || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
        || (!known_command(cmd, dir, true)? && !known_command(cmd, dir, false)?)
    {
        return Err(OWNERSHIP.into());
    }
    Ok(dir.to_owned())
}

pub(super) struct Revision {
    dir: PathBuf,
    files: BTreeMap<String, String>,
    keep: bool,
}
impl Drop for Revision {
    fn drop(&mut self) {
        if self.keep || write_access().is_err() || protected_directory(&self.dir).is_err() {
            return;
        }
        // Never recurse, even into a directory which was created by this run.
        // Leave unexpected files untouched, including a revision still in use.
        let Ok(current) = Handle::find(QUERY) else {
            return;
        };
        if let Some(h) = current {
            let Ok(cmd) = h.command() else { return };
            let Some(parent) = self.dir.parent() else {
                return;
            };
            if !revision_home(&cmd, parent).is_ok_and(|p| p != self.dir) {
                return;
            }
        }
        for f in ["arguments.conf", "instance.json"] {
            let _ = fs::remove_file(self.dir.join(f));
        }
        for folder in ["private", "bin", "lua", "lists"] {
            let sub = self.dir.join(folder);
            if assets::ordinary(&sub, true).is_err() {
                continue;
            }
            for f in self
                .files
                .keys()
                .filter(|s| relative(s) && s.starts_with(&format!("{folder}/")))
            {
                let _ = fs::remove_file(self.dir.join(f));
            }
            let _ = fs::remove_dir(sub);
        }
        let _ = fs::remove_dir(&self.dir);
        if let Some(parent) = self.dir.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}
impl Revision {
    pub(super) fn response_arg(&self) -> Res<String> {
        response(&self.dir)
    }
    fn load(cmd: &str) -> Res<Prepared> {
        let root = home()?;
        let dir = revision_home(cmd, &root)?;
        protected_directory(&root)?;
        protected_directory(&dir)?;
        let meta = dir.join("instance.json");
        assets::ordinary(&meta, false)?;
        if fs::metadata(&meta).map_err(|_| FILES)?.len() > 8 * 1024 * 1024 {
            return Err(FILES.into());
        }
        let Manifest {
            files,
            args,
            choice,
        } = serde_json::from_slice(&fs::read(meta).map_err(|_| SCM)?).map_err(|_| OWNERSHIP)?;
        let exe = executable(choice.v2);
        if !files.contains_key(exe) || !known_command(cmd, &dir, choice.v2)? || choice.testing {
            return Err(OWNERSHIP.into());
        }
        for folder in ["private", "bin", "lua", "lists"] {
            let sub = dir.join(folder);
            assets::ordinary(&sub, true)?;
            for item in fs::read_dir(sub).map_err(|_| FILES)? {
                let name = item.map_err(|_| FILES)?.file_name();
                if !files.contains_key(&format!("{folder}/{}", name.to_str().ok_or(FILES)?)) {
                    return Err(OWNERSHIP.into());
                }
            }
        }
        for (f, hash) in &files {
            if !relative(f) {
                return Err(OWNERSHIP.into());
            }
            assets::check(&dir.join(f), hash)?;
        }
        let path = dir.join("arguments.conf");
        assets::ordinary(&path, false)?;
        if fs::read_to_string(path).map_err(|_| FILES)? != config(&args, &dir, &files)? {
            return Err(OWNERSHIP.into());
        }
        Ok(Prepared {
            scoped: None,
            choice,
            exe: dir.join(exe),
            args,
            _work: Work(dir.join("private"), false),
            hashes: BTreeMap::new(),
            service: Some(Self {
                dir,
                files,
                keep: true,
            }),
        })
    }
}
fn relocate(args: &mut [String], root: &Path, work: &Path, dir: &Path) -> Res<()> {
    let old = format!("{}/", slash(root)?);
    let work = format!("{}/", slash(work)?);
    let new = format!("{}/", slash(dir)?);
    for a in args {
        *a = a
            .replace(&work, &format!("{new}private/"))
            .replace(&old, &new);
    }
    Ok(())
}
pub(super) fn stage(mut plan: Prepared) -> Res<Prepared> {
    write_access()?;
    if plan.choice.testing || !allowed()? {
        return Err(SCM.into());
    }
    let root = plan.exe.parent().and_then(Path::parent).ok_or(FILES)?;
    let dir = home()?.join(format!(
        "{:016x}",
        RandomState::new().hash_one(std::process::id())
    ));
    private(&dir)?;
    let mut revision = Revision {
        dir: dir.clone(),
        files: BTreeMap::new(),
        keep: false,
    };
    for f in ["private", "bin", "lua", "lists"] {
        fs::create_dir(dir.join(f)).map_err(|_| FILES)?
    }
    for (rel, hash) in &plan.hashes {
        if !relative(rel) || rel.starts_with("private/") {
            return Err(FILES.into());
        }
        // Do not preserve a source ACL, streams or filesystem links.
        let path = root.join(rel);
        assets::ordinary(&path, false)?;
        let data = fs::read(path).map_err(|_| FILES)?;
        revision.files.insert(rel.clone(), hash.clone());
        fs::write(dir.join(rel), data).map_err(|_| FILES)?;
        assets::check(&dir.join(rel), hash)?;
    }
    for name in PERSONAL {
        let path = plan._work.0.join(name);
        if name == "ipset-all.txt" && !path.try_exists().map_err(|_| FILES)? {
            continue;
        }
        assets::ordinary(&path, false)?;
        let rel = format!("private/{name}");
        let bytes = fs::read(&path).map_err(|_| FILES)?;
        revision.files.insert(rel.clone(), assets::digest(&path)?);
        fs::write(dir.join(&rel), bytes).map_err(|_| FILES)?;
        assets::check(&dir.join(&rel), &revision.files[&rel])?;
    }
    relocate(&mut plan.args, root, &plan._work.0, &dir)?;
    let args = config(&plan.args, &dir, &revision.files)?;
    let meta = Manifest {
        choice: plan.choice.clone(),
        args: plan.args.clone(),
        files: revision.files.clone(),
    };
    let raw = serde_json::to_vec(&meta).map_err(|_| FILES)?;
    if raw.len() > 8 * 1024 * 1024 {
        return Err(FILES.into());
    }
    fs::write(dir.join("arguments.conf"), args).map_err(|_| FILES)?;
    fs::write(dir.join("instance.json"), raw).map_err(|_| FILES)?;
    let mut prepared = Revision::load(&command(&dir, plan.choice.v2)?)?;
    prepared.service = Some(revision);
    // Keep the existing process alive until the exact copied binary and its
    // relocated, fully rendered option list have passed validation.
    prepared.validate()?;
    Ok(prepared)
}
struct Handle(SC_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}
fn win_error(reason: &str) -> String {
    format!(
        "{reason} Windows · {}",
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or_default()
    )
}
impl Handle {
    fn manager(rights: u32) -> Res<Self> {
        let h = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), rights) };
        if h.is_null() {
            Err(win_error(SCM))
        } else {
            Ok(Self(h))
        }
    }
    fn find(rights: u32) -> Res<Option<Self>> {
        let scm = Self::manager(SC_MANAGER_CONNECT)?;
        let h = unsafe { OpenServiceW(scm.0, NAME, rights) };
        if !h.is_null() {
            Ok(Some(Self(h)))
        } else if unsafe { GetLastError() } == ERROR_SERVICE_DOES_NOT_EXIST {
            Ok(None)
        } else {
            Err(win_error(SCM))
        }
    }
    fn create(cmd: &str) -> Res<Self> {
        write_access()?;
        let scm = Self::manager(SC_MANAGER_CREATE_SERVICE)?;
        let text: Vec<_> = cmd.encode_utf16().chain([0]).collect();
        let h = unsafe {
            CreateServiceW(
                scm.0,
                NAME,
                TITLE,
                MANAGE,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                text.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        };
        if h.is_null() {
            Err(win_error("Не удалось создать службу Zapret."))
        } else {
            Ok(Self(h))
        }
    }
    fn configuration(&self) -> Res<(String, String, u32)> {
        // The returned pointers lie within the aligned buffer. Reject any
        // change of executable, service type or account before taking action.
        let mut words = [0u64; 1024];
        let mut needed = 0;
        let p = words.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        if unsafe { QueryServiceConfigW(self.0, p, 8192, &mut needed) } == 0 {
            return Err(win_error(SCM));
        }
        let cfg = unsafe { &*p };
        let read = |s: *const u16| -> Res<String> {
            let start = words.as_ptr() as usize;
            let at = s as usize;
            if at < start || at >= start + 8192 || at % 2 != 0 {
                return Err(OWNERSHIP.into());
            }
            let buf = unsafe { std::slice::from_raw_parts(s, (start + 8192 - at) / 2) };
            let n = buf.iter().position(|v| *v == 0).ok_or(OWNERSHIP)?;
            String::from_utf16(&buf[..n]).map_err(|_| OWNERSHIP.into())
        };
        if cfg.dwServiceType != SERVICE_WIN32_OWN_PROCESS
            || !read(cfg.lpServiceStartName)?.eq_ignore_ascii_case("LocalSystem")
        {
            return Err(OWNERSHIP.into());
        }
        Ok((
            read(cfg.lpDisplayName)?,
            read(cfg.lpBinaryPathName)?,
            cfg.dwStartType,
        ))
    }
    fn command(&self) -> Res<String> {
        let (display, command, _) = self.configuration()?;
        if display != "Nespamfix RustLab · Zapret" {
            return Err(OWNERSHIP.into());
        }
        Ok(command)
    }
    fn status(&self) -> Res<SERVICE_STATUS_PROCESS> {
        let mut info = SERVICE_STATUS_PROCESS::default();
        let mut n = 0;
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&mut info as *mut SERVICE_STATUS_PROCESS).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut n,
            )
        } == 0
        {
            return Err(win_error(SCM));
        }
        Ok(info)
    }
    fn expect(&self, cmd: &str) -> Res<()> {
        if self.command()? != cmd {
            return Err(OWNERSHIP.into());
        }
        Ok(())
    }
    fn auto(&self, cmd: &str, enabled: bool) -> Res<()> {
        write_access()?;
        self.expect(cmd)?;
        let start = if enabled {
            SERVICE_AUTO_START
        } else {
            SERVICE_DEMAND_START
        };
        if unsafe {
            ChangeServiceConfigW(
                self.0,
                SERVICE_NO_CHANGE,
                start,
                SERVICE_NO_CHANGE,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        } == 0
        {
            return Err(win_error(SCM));
        }
        Ok(())
    }
    fn wait(&self, state: u32) -> Res<SERVICE_STATUS_PROCESS> {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let status = self.status()?;
            if status.dwCurrentState == state {
                return Ok(status);
            }
            if status.dwCurrentState == SERVICE_STOPPED || Instant::now() >= until {
                return Err(format!(
                    "Служба Zapret не перешла в нужное состояние. Windows · {}, код службы · {}.",
                    status.dwWin32ExitCode, status.dwServiceSpecificExitCode
                ));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    fn delete_stopped(&self, cmd: &str) -> Res<()> {
        write_access()?;
        self.expect(cmd)?;
        if self.status()?.dwCurrentState != SERVICE_STOPPED {
            return Err(CHANGED.into());
        }
        if unsafe { DeleteService(self.0) } == 0 {
            return Err(win_error(SCM));
        }
        Ok(())
    }
}

pub(super) struct Instance {
    pub(super) pid: u32,
    born: u64,
    cmd: String,
}
impl Instance {
    fn identify(h: &Handle, cmd: &str, pid: u32) -> Res<Self> {
        h.expect(cmd)?;
        let status = h.status()?;
        if status.dwCurrentState != SERVICE_RUNNING || pid == 0 || status.dwProcessId != pid {
            return Err(CHANGED.into());
        }
        let entry = processes::snapshot()?
            .into_iter()
            .find(|x| x.pid == pid)
            .ok_or(CHANGED)?;
        let image = processes::image(&entry).ok_or(CHANGED)?;
        let exe = cmd
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .ok_or(OWNERSHIP)?
            .0;
        if !image.path.eq_ignore_ascii_case(exe) || image.born == 0 {
            return Err(OWNERSHIP.into());
        }
        Ok(Self {
            pid,
            born: image.born,
            cmd: cmd.to_owned(),
        })
    }
    pub(super) fn live(&self) -> bool {
        Handle::find(QUERY)
            .ok()
            .flatten()
            .and_then(|h| {
                let s = h.status().ok()?;
                Some(
                    s.dwCurrentState == SERVICE_RUNNING
                        && s.dwProcessId == self.pid
                        && h.expect(&self.cmd).is_ok(),
                )
            })
            .unwrap_or(false)
    }
    fn checked(&self, h: &Handle) -> Res<()> {
        if Self::identify(h, &self.cmd, self.pid)?.born != self.born {
            return Err(CHANGED.into());
        }
        Ok(())
    }
    pub(super) fn stop(&self) -> Res<()> {
        write_access()?;
        let h = Handle::find(MANAGE)?.ok_or(CHANGED)?;
        self.checked(&h)?;
        h.auto(&self.cmd, false)?;
        self.checked(&h)?;
        if unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) } == 0
        {
            let error = win_error("Не удалось остановить службу Zapret.");
            if self.checked(&h).is_ok() && allowed().unwrap_or(false) {
                h.auto(&self.cmd, true)?
            }
            return Err(error);
        }
        h.wait(SERVICE_STOPPED)?;
        h.delete_stopped(&self.cmd)
    }
}

/// A stopped configuration may remain after a crash. Only remove it after
/// verifying the protected manifest in this installation, on an explicit
/// start/disable request. Read-only startup never deletes a registration.
pub(super) fn remove_inactive() -> Res<()> {
    write_access()?;
    let Some(h) = Handle::find(MANAGE)? else {
        return Ok(());
    };
    let cmd = h.command()?;
    let mut plan = Revision::load(&cmd)?;
    h.delete_stopped(&cmd)?;
    drop(h);
    if let Some(rev) = plan.service.as_mut() {
        rev.keep = false
    }
    Ok(())
}
pub(super) fn attach() -> Res<Option<(Instance, Prepared)>> {
    let Some(h) = Handle::find(QUERY)? else {
        return Ok(None);
    };
    let cmd = h.command()?;
    revision_home(&cmd, &home()?)?;
    let s = h.status()?;
    let s = if s.dwCurrentState == SERVICE_START_PENDING {
        h.wait(SERVICE_RUNNING)?
    } else {
        s
    };
    if s.dwCurrentState == SERVICE_STOPPED {
        return Ok(None);
    }
    if !crate::tunnel::admin() {
        return Err(SCM.into());
    }
    let mut plan = Revision::load(&cmd)?;
    let owner = Instance::identify(&h, &cmd, s.dwProcessId)?;
    if let Some(rev) = plan.service.as_mut() {
        rev.keep = false
    }
    Ok(Some((owner, plan)))
}

pub(super) fn start(plan: &Prepared) -> Res<Instance> {
    write_access()?;
    if !allowed()? {
        return Err(SCM.into());
    }
    let rev = plan.service.as_ref().ok_or(FILES)?;
    let cmd = command(&rev.dir, plan.choice.v2)?;
    let checked = Revision::load(&cmd)?;
    if checked.args != plan.args || checked.choice != plan.choice || checked.exe != plan.exe {
        return Err(CHANGED.into());
    }
    remove_inactive()?;
    let h = Handle::create(&cmd)?;
    let start = (|| {
        h.expect(&cmd)?;
        if unsafe { StartServiceW(h.0, 0, ptr::null()) } == 0 {
            return Err(win_error("Не удалось запустить службу Zapret."));
        }
        let s = h.wait(SERVICE_RUNNING)?;
        thread::sleep(Duration::from_millis(1150));
        let after = h.status()?;
        if after.dwCurrentState == SERVICE_STOPPED {
            return Err(format!(
                "Служба Zapret завершилась при запуске. Windows · {}, код службы · {}.",
                after.dwWin32ExitCode, after.dwServiceSpecificExitCode
            ));
        }
        let instance = Instance::identify(&h, &cmd, s.dwProcessId)?;
        super::available(Some(instance.pid))?;
        h.auto(&cmd, true)?;
        instance.checked(&h)?;
        Ok(instance)
    })();
    if let Err(e) = start {
        let cleanup = (|| {
            let status = h.status()?;
            match status.dwCurrentState {
                SERVICE_STOPPED => h.delete_stopped(&cmd),
                SERVICE_RUNNING => Instance::identify(&h, &cmd, status.dwProcessId)?.stop(),
                _ => Err(CHANGED.into()),
            }
        })();
        if let Err(error) = cleanup {
            return Err(format!(
                "{e} Не удалось убрать незавершённую регистрацию. {error}"
            ));
        }
        return Err(e);
    }
    start
}
#[cfg(test)]
pub(super) fn check_packaged_response(mut plan: Prepared) {
    // No SCM access or registration. Validate the real response file parser
    // on an isolated guest with a path containing spaces, for both binaries.
    let dir = plan._work.0.join("service with spaces");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("arguments.conf");
    let option = if plan.choice.v2 {
        "--wf-tcp-out=443"
    } else {
        "--wf-tcp=443"
    };
    let body = config(&[option.into()], &dir, &BTreeMap::new()).unwrap();
    fs::write(&path, &body).unwrap();
    plan.service = Some(Revision {
        dir: dir.clone(),
        files: BTreeMap::new(),
        keep: true,
    });
    plan.validate().unwrap();
    fs::write(&path, format!("{body}\"--invalid-test-option\"\n")).unwrap();
    assert!(plan.validate().unwrap_err().contains("кодом 1"));
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_protected_service_grants_are_accepted() {
        use windows_sys::Win32::Security::GetSecurityDescriptorDacl;
        for (text, accepted) in [
            (w!("O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)"), true),
            (w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), true),
            (w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;WD)"), false),
            (w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;SY)"), false),
            (
                w!("O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)(A;OICI;FR;;;BU)"),
                false,
            ),
            (w!("O:BAD:P(A;OICI;FA;;;BA)(A;;FA;;;SY)"), false),
            (w!("O:BAD:P(D;OICI;FA;;;BA)(A;OICI;FA;;;SY)"), false),
        ] {
            unsafe {
                let mut sd = ptr::null_mut();
                assert_ne!(
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        text,
                        SDDL_REVISION_1,
                        &mut sd,
                        ptr::null_mut()
                    ),
                    0
                );
                let mut acl = ptr::null_mut();
                let (mut present, mut defaulted) = (0, 0);
                let ok = GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) != 0
                    && present != 0
                    && private_grants(acl);
                LocalFree(sd);
                assert_eq!(ok, accepted)
            }
        }
    }
    #[test]
    fn response_filename_is_quoted_but_cygwin_marker_is_not() {
        let base = Path::new(r"C:\Program Files\Nespamfix RustLab Zapret 12345678");
        let dir = base.join("0246813579abcdef");
        let file =
            "C:/Program Files/Nespamfix RustLab Zapret 12345678/0246813579abcdef/arguments.conf";
        assert_eq!(response(&dir).unwrap(), format!("@\"{file}\""));
        for v2 in [false, true] {
            let cmd = command(&dir, v2).unwrap();
            assert!(cmd.ends_with(&format!("\" @\"{file}\"")));
            let legacy = cmd.replacen("\" @\"", "\" \"@", 1);
            assert_ne!(cmd, legacy);
            assert_eq!(revision_home(&legacy, base).unwrap(), dir);
            assert!(!known_command(&legacy, &dir, !v2).unwrap());
            assert!(revision_home(&format!("{legacy} extra"), base).is_err());
            assert!(revision_home(&legacy.replace("conf", "bak"), base).is_err());
        }
        for name in ["\"", "%path%", "bad\r", "bad\n", "a\0b"] {
            assert!(response(&dir.join(name)).is_err());
        }
    }
    #[test]
    fn only_own_canonical_service_image_is_accepted() {
        let base = Path::new(r"C:\Program Files\Nespamfix RustLab Zapret 12345678");
        let dir = base.join("0246813579abcdef");
        for v2 in [false, true] {
            let cmd = command(&dir, v2).unwrap();
            assert_eq!(revision_home(&cmd, base).unwrap(), dir);
            for wrong in [
                cmd.replace("0246813579abcdef", ".."),
                cmd.replace("winws", "cmd"),
                cmd.replace("arguments.conf", "other.conf"),
                format!("{cmd} --extra"),
                cmd.replace("12345678", "12345679"),
            ] {
                assert!(revision_home(&wrong, base).is_err());
            }
        }
    }
    #[test]
    fn catalog_service_plans_are_complete_and_independent_of_the_source_folder() {
        use super::super::{absolute_options, render, stock};
        let base =
            Path::new(r"C:\Program Files\Nespamfix RustLab Zapret 12345678\0246813579abcdef");
        let root = Path::new(r"D:\Пример с пробелами\Components\Zapret");
        let work = Path::new(r"D:\Профиль пользователя\файлы");
        for v2 in [false, true] {
            let catalog = stock(v2);
            let mut files = catalog.files.clone();
            for name in PERSONAL {
                files.insert(format!("private/{name}"), String::new());
            }
            for (name, template) in &catalog.strategies {
                for mode in if v2 { 0..=4 } else { 0..=0 } {
                    for steam in if v2 { 0..=3 } else { 0..=0 } {
                        let settings = serde_json::json!({
                            "zapretGeneration": if v2 {2} else {1},
                            "gameFilter":3,"allIps":true,"youtubeWsMode":mode,
                            "youtubeWs":mode!=0,"steam":steam,
                        });
                        let mut choice = Choice::from(&settings);
                        choice.name = name.clone();
                        choice.any = true;
                        let raw = render(&choice, template.clone(), work, &[4, 17]).unwrap();
                        let mut args = absolute_options(root, raw);
                        relocate(&mut args, root, work, base).unwrap();
                        let body = config(&args, base, &files)
                            .unwrap_or_else(|e| panic!("{name} · {mode}/{steam} · {e}"));
                        assert_eq!(body.lines().count(), args.len());
                        assert!(!body.contains("D:/"));
                        assert!(!body.contains("../"));
                        assert!(!body.contains('%'));
                        assert!(body.contains("private/list-general-user.txt"), "{name}");
                        assert_eq!(body.contains("ifIdx == 4 or ifIdx == 17"), v2);
                    }
                }
            }
        }
    }
    #[test]
    fn boot_paths_and_config_do_not_expand_external_input() {
        let base =
            Path::new(r"C:\Program Files\Nespamfix RustLab Zapret 12345678\0246813579abcdef");
        let files = BTreeMap::from([("lua/a.lua".into(), String::new())]);
        let good = format!("--lua-init=@{}/lua/a.lua", slash(base).unwrap());
        assert!(config(&[good.clone(), "--name=Discord Media".into()], base, &files).is_ok());
        for arg in [
            good.replace("a.lua", "x.lua"),
            "--lua-init=other()".into(),
            "--name=$(foo)".into(),
            "--name=a\n--extra".into(),
            "--name=../test".into(),
            "--hostlist=C:/Users/other/path".into(),
        ] {
            assert!(config(&[arg], base, &files).is_err());
        }
        for f in [
            "bin/x/a",
            "lists/..",
            "lua/../x",
            "private/evil.exe",
            "bin/aux.dll",
            "bin/other.dll:stream",
            "../a",
            "bin/a\\b",
        ] {
            assert!(!relative(f))
        }
        for v2 in [false, true] {
            for rel in super::super::stock(v2).files.keys() {
                assert!(relative(rel), "{rel}")
            }
        }
    }
}
