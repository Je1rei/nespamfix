//! Classic v1. A verified installation gets a private profile per migration.
//! Only the verified, pinned original parent can reopen the Classic launcher.
#![cfg_attr(test, allow(dead_code))]
#[cfg(not(test))]
use crate::profile::transfer::classic_files as files;
use crate::{assets, store};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
pub(crate) type Res<T> = Result<T, String>;
pub(crate) const BAD: &str = "Не удалось безопасно перенести профиль";
const MAX: usize = 256 * 1024 * 1024 + 4096;
static PROFILE: OnceLock<PathBuf> = OnceLock::new();
static ACTION: OnceLock<String> = OnceLock::new();
// The snapshot is a hint, never a grant to control a process. Each controller
// must also establish the live service/process identity independently.
static RUNNING: OnceLock<(bool, bool)> = OnceLock::new();
pub(crate) fn was_running() -> (bool, bool) {
    RUNNING.get().copied().unwrap_or_default()
}
#[cfg(test)]
pub(crate) static TEST_LAUNCHER: OnceLock<PathBuf> = OnceLock::new();
#[cfg(test)]
pub(crate) fn vm_profile(exe: &Path) {
    let dir = exe.parent().unwrap();
    if dir.file_name().unwrap() != "client" {
        return;
    }
    let owner = dir.parent().unwrap().parent().unwrap();
    assert_eq!(owner.parent().unwrap().file_name().unwrap(), "Nespamfix Editions");
    let profile = owner.join("40900000000000000000000000000409").join("profile");
    assert!(!profile.exists());
    fs::create_dir_all(&profile).unwrap();
    PROFILE.set(profile).unwrap();
    println!("Classic client and profile in distinct slots");
}
#[cfg(test)]
pub(crate) fn launcher_dir() -> Option<&'static Path> {
    TEST_LAUNCHER.get().map(PathBuf::as_path)
}
#[cfg(test)]
pub(crate) fn same_user(_: windows_sys::Win32::Foundation::HANDLE) -> bool { false }
pub(crate) fn root() -> Option<&'static Path> {
    PROFILE.get().map(PathBuf::as_path)
}
pub(crate) fn action() -> Option<&'static str> {
    ACTION.get().map(String::as_str)
}
pub(crate) fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|n| format!("{n:02X}"))
        .collect()
}
fn read(p: &Path, max: usize) -> Res<Vec<u8>> {
    assets::ordinary(p, false)?;
    if fs::metadata(p).map_err(|_| BAD)?.len() > max as u64 {
        return Err(BAD.into());
    }
    fs::read(p).map_err(|_| BAD.into())
}
fn object(p: &Path) -> Res<Value> {
    serde_json::from_slice(&read(p, 8192)?).map_err(|_| BAD.into())
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub(crate) fn seal(v: &Value) -> Res<Vec<u8>> {
    let raw = serde_json::to_vec(v).map_err(|_| BAD)?;
    store::protected_bytes(&raw, true, MAX)
}
pub(crate) fn unseal(b: &[u8]) -> Res<Value> {
    serde_json::from_slice(&store::protected_bytes(b, false, MAX)?).map_err(|_| BAD.into())
}
#[cfg(not(test))]
mod ipc {
    use super::*;
    use std::io::{BufRead, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::System::Threading::*;
    struct Launcher {
        path: PathBuf,
        _lock: fs::File,
    }
    static LAUNCHER: OnceLock<Launcher> = OnceLock::new();
    pub(crate) fn launcher_dir() -> Option<&'static Path> {
        LAUNCHER.get()?.path.parent()
    }
    pub(crate) fn same_user(handle: windows_sys::Win32::Foundation::HANDLE) -> bool {
        user(handle).is_ok_and(|sid| user(unsafe { GetCurrentProcess() }).is_ok_and(|me| sid == me))
    }
    fn user(process: windows_sys::Win32::Foundation::HANDLE) -> Res<String> {
        unsafe {
            let mut h = std::ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut h) == 0 {
                return Err(BAD.into());
            }
            let _owned = OwnedHandle::from_raw_handle(h);
            let mut len = 0u32;
            GetTokenInformation(h, TokenUser, std::ptr::null_mut(), 0, &mut len);
            if len < std::mem::size_of::<TOKEN_USER>() as u32 || len > 65536 {
                return Err(BAD.into());
            }
            let mut data = vec![0usize; (len as usize).div_ceil(std::mem::size_of::<usize>())];
            if GetTokenInformation(h, TokenUser, data.as_mut_ptr().cast(), len, &mut len) == 0 {
                return Err(BAD.into());
            }
            let mut s = std::ptr::null_mut();
            if ConvertSidToStringSidW((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut s) == 0 {
                return Err(BAD.into());
            }
            let mut n = 0;
            while *s.add(n) != 0 {
                n += 1;
            }
            let sid = String::from_utf16(std::slice::from_raw_parts(s, n));
            windows_sys::Win32::Foundation::LocalFree(s.cast());
            sid.map_err(|_| BAD.into())
        }
    }
    pub(crate) fn launcher() -> Res<&'static Path> {
        Ok(&LAUNCHER.get().ok_or(BAD)?.path)
    }
    pub(crate) fn reopen() -> Res<()> {
        let l = LAUNCHER.get().ok_or(BAD)?;
        if crate::tunnel::armed()? {
            return Err("Сначала отключите защиту VPN.".into());
        }
        std::process::Command::new(&l.path)
            .current_dir(l.path.parent().ok_or(BAD)?)
            .arg("--classic")
            .arg("--after-rust")
            .arg(std::process::id().to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| "Не удалось открыть Classic. Проверьте установку приложения.")?;
        Ok(())
    }
    struct Pending {
        native: bool,
        parent: OwnedHandle,
        dir: PathBuf,
        ticket: Value,
    }
    static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);
    fn parent(pid: u32, path: &Path) -> Res<OwnedHandle> {
        let me = std::process::id();
        if !crate::processes::snapshot()?
            .iter()
            .any(|e| e.pid == me && e.parent == pid)
        {
            return Err(BAD.into());
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | 0x100000, 0, pid);
            if h.is_null() {
                return Err(BAD.into());
            }
            let owner = OwnedHandle::from_raw_handle(h);
            let mut name = vec![0u16; 32768];
            let mut len = name.len() as u32;
            if QueryFullProcessImageNameW(h, 0, name.as_mut_ptr(), &mut len) == 0
                || Path::new(&String::from_utf16(&name[..len as usize]).map_err(|_| BAD)?) != path
                || WaitForSingleObject(h, 0) != 258
            {
                return Err(BAD.into());
            }
            Ok(owner)
        }
    }
    fn active(dir: &Path, t: &Value) -> Res<()> {
        let v = object(&dir.parent().ok_or(BAD)?.join("active.json"))?;
        if v["Id"] != t["Id"]
            || v["Version"] != t["Version"]
            || v["ClientId"].as_str().or_else(|| v["Id"].as_str()) != t["ClientId"].as_str()
        {
            return Err(BAD.into());
        }
        Ok(())
    }
    fn reply(msg: String) -> Res<()> {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{msg}")
            .and_then(|_| out.flush())
            .map_err(|_| BAD.into())
    }
    fn ticket(a: &[String], exe: &Path) -> Res<Pending> {
        if !(7..=8).contains(&a.len())
            || !hex(&a[4], 32)
            || !hex(&a[5], 32)
            || !crate::tunnel::admin()
        {
            return Err(BAD.into());
        }
        let pid = a[6].parse::<u32>().map_err(|_| BAD)?;
        let dir = PathBuf::from(&a[3]);
        let owner = dir.parent().ok_or(BAD)?;
        let base = owner.parent().ok_or(BAD)?;
        let native = a[1]=="--classic-update-v1" && a.len()==8 && a[7]=="--from-rust";
        let parent = if native {
            // Bind the child to the exact active Rust image and installation,
            // not just a process name or a PID supplied on the command line.
            let marker = object(&owner.join("active.json"))?;
            let old=marker["ClientId"].as_str().or_else(||marker["Id"].as_str())
                .filter(|s|hex(s,32)).ok_or(BAD)?;
            if marker["Id"]!=a[4] {return Err(BAD.into())}
            parent(pid,&owner.join(old).join("client").join("NespamfixRust.exe"))?
        } else { parent(pid,Path::new(&a[2]))? };
        let sid = user(parent.as_raw_handle())?;
        if sid != user(unsafe { GetCurrentProcess() })? {
            return Err(BAD.into());
        }
        let key = sha(format!("{sid}|{}", a[2].to_uppercase()).as_bytes());
        if base != crate::zapret::programs()?.join("Nespamfix Editions")
            || dir != owner.join(&a[4])
            || owner != base.join(&key[..32])
        {
            return Err(BAD.into());
        }
        for p in [base, owner, &dir] {
            assets::ordinary(p, true)?
        }
        let t = object(&dir.join(format!("request-{}.json", a[5])))?;
        let cid = t["ClientId"].as_str().filter(|s| hex(s, 32)).ok_or(BAD)?;
        let slot = owner.join(cid);
        let client = slot.join("client");
        assets::ordinary(&slot, true)?;
        assets::ordinary(&client, true)?;
        let contract = object(&client.join("classic-bridge-v1.json"))?;
        if exe != client.join("NespamfixRust.exe")
            || t["Pid"] != pid
            || t["Host"] != a[2]
            || t["Id"] != a[4]
            || t["Nonce"] != a[5]
            || t["Action"].as_str() != a.get(7).filter(|_| !native).map(String::as_str)
            || a[1] != format!("--classic-{}-v1", t["Command"].as_str().ok_or(BAD)?)
            || contract["protocol"] != 1
            || contract["returnToClassic"] != true
            || contract["tag"] != format!("v{}", t["Version"].as_str().ok_or(BAD)?)
        {
            return Err(BAD.into());
        }
        if let Some(action) = a.get(7).filter(|_| !native) {
            if t["Command"] != "run" || !matches!(action.as_str(), "--startup" | "--vpn") {
                return Err(BAD.into());
            }
            ACTION.set(action.clone()).map_err(|_| BAD)?;
        }
        if matches!(t["Command"].as_str(), Some("run" | "export")) {
            active(&dir, &t)?
        }
        if t["Command"] != "export" {
            let path = PathBuf::from(&a[2]);
            assets::ordinary(&path, false)?;
            for p in path.ancestors().skip(1) {
                assets::ordinary(p, true)?
            }
            let lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .map_err(|_| BAD)?;
            LAUNCHER
                .set(Launcher { path, _lock: lock })
                .map_err(|_| BAD)?;
        }
        Ok(Pending {
            native,
            parent,
            dir,
            ticket: t,
        })
    }
    fn enter_inner(a: &[String], stage: &mut &'static str) -> Res<Option<crate::tray::Instance>> {
        let exe = std::env::current_exe().map_err(|_| BAD)?;
        if !a.get(1).is_some_and(|s| s.starts_with("--classic-")) {
            if exe
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("NespamfixRust.exe"))
                || exe
                    .parent()
                    .is_some_and(|p| p.join("classic-bridge-v1.json").exists())
            {
                return Err(BAD.into());
            }
            return Ok(None);
        }
        let pending = ticket(a, &exe)?;
        if a.get(7).is_some_and(|s|s=="--from-rust") &&
            pending.ticket["Version"]!=format!("{}rust",crate::updates::VERSION) {
            return Err(BAD.into())
        }
        let dir = &pending.dir;
        let cmd = pending.ticket["Command"].as_str().ok_or(BAD)?;
        let nonce = &a[5];
        let path = dir.join("profile");
        PROFILE.set(path.clone()).map_err(|_| BAD)?;
        // A repeated Windows logon task must acknowledge the existing client
        // without waking its window. Explicit launches still reveal it.
        let announce = cmd == "run" && action() != Some("--startup");
        *stage = "INSTANCE";
        let Some(instance) = crate::tray::Instance::first(announce) else {
            if cmd == "run" {
                reply(format!("FORWARDED {nonce}"))?
            }
            return Err(BAD.into());
        };
        *stage = "GUARD_CHECK";
        if crate::tunnel::armed()? {
            *stage = "GUARD_ACTIVE";
            return Err(BAD.into());
        }
        *stage = "SNAPSHOT";
        let raw = read(&dir.join("classic.dat"), MAX)?;
        let doc = unseal(&raw)?;
        if doc["Protocol"] != 1 || doc["Id"] != a[4] || !doc["Files"].is_object() {
            return Err(BAD.into());
        }
        let running = |name: &str| doc["Running"].as_array().is_some_and(|list| list.iter().any(|v| v == name));
        RUNNING.set((running("zapret"), running("tgwsproxy"))).map_err(|_| BAD)?;
        match cmd {
            "import" => {
                *stage = "DIRECTORY";
                fs::create_dir(&path).map_err(|_| BAD)?;
                files::import(&doc, stage)?;
            }
            "run" | "update" | "export" => {
                assets::ordinary(&path, true)?;
                files::validate(&doc)?;
                if cmd == "export" {
                    let patch = files::export(&doc, nonce)?;
                    let dest = dir.join(format!("return-{nonce}.dat"));
                    let bytes = seal(&patch)?;
                    if unseal(&bytes)? != patch {
                        return Err(BAD.into());
                    }
                    store::save(&dest, &bytes)?;
                    reply(format!("EXPORTED {nonce} {}", sha(&bytes)))?;
                    return Err(BAD.into());
                }
                if cmd == "update" {
                    files::checkpoint()?;
                }
            }
            _ => return Err(BAD.into()),
        }
        *PENDING.lock().map_err(|_| BAD)? = Some(pending);
        Ok(Some(instance))
    }
    pub(crate) fn enter() -> Res<Option<crate::tray::Instance>> {
        let args: Vec<_> = std::env::args().collect();
        let mut stage = "TICKET";
        let result = enter_inner(&args, &mut stage);
        // Never forward the underlying error: it can contain profile data.
        if result.is_err() && args.get(1).is_some_and(|s| s == "--classic-import-v1")
            && let Some(nonce) = args.get(5).filter(|n| hex(n, 32))
        {
            let _ = reply(format!("FAILED {nonce} {stage}"));
        }
        result
    }
    pub(crate) fn commit() -> Res<crate::updates::services::Resume> {
        let Some(p) = PENDING.lock().map_err(|_| BAD)?.take() else {
            return Ok(Default::default());
        };
        let n = p.ticket["Nonce"].as_str().ok_or(BAD)?;
        let d = if p.ticket["Command"] == "import" {
            sha(&read(&p.dir.join("classic.dat"), MAX)?)
        } else {
            "-".into()
        };
        reply(format!("READY {n} {d}"))?;
        let mut s = String::new();
        std::io::stdin()
            .lock()
            .take(100)
            .read_line(&mut s)
            .map_err(|_| BAD)?;
        let resume=crate::updates::services::Resume::parse(s.trim_end(),n,p.native).ok_or(BAD)?;
        reply(format!("ACCEPTED {n}"))?;
        if unsafe { WaitForSingleObject(p.parent.as_raw_handle(), 60000) } != 0 {
            return Err(BAD.into());
        }
        active(&p.dir, &p.ticket)?;
        Ok(resume)
    }
}
#[cfg(not(test))]
pub(crate) use ipc::{commit, enter, launcher, launcher_dir, reopen, same_user};
