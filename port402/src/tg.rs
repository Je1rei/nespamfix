//! Private portable instance of the TgWsProxy bundled with 402.
//! Never send tg:// links, modify Telegram, or control a different instance.
#[path = "tg_classic.rs"]
mod classic;
static CLASSIC_LISTENER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn classic_listener() -> bool {
    CLASSIC_LISTENER.load(std::sync::atomic::Ordering::Acquire)
}
#[path = "tg_env.rs"]
mod env;
#[cfg(test)]
#[path = "../measure/tg-start.rs"]
mod startup_probe;
#[path = "tg_temp.rs"]
mod temp;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr, thread,
    time::{Duration, Instant},
};
#[cfg(not(test))]
pub(crate) use temp::recover as recover_temp;
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, WAIT_TIMEOUT},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::AF_INET,
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    System::{
        JobObjects::{AssignProcessToJobObject, IsProcessInJob, TerminateJobObject},
        Threading::*,
    },
};

const MISSING: &str = "Не найден Components\\TgWsProxy\\TgWsProxy.exe.";
const INVALID: &str = "Проверьте папку и настройки тестовой копии TgWsProxy.";
const FAILED: &str = "Не удалось запустить тестовую копию TgWsProxy.";
const REPARSE_POINT: u32 = 0x400;

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & REPARSE_POINT == 0)
}

fn prepare(dir: &Path, updates: bool, port: u16, rotate: bool) -> io::Result<u16> {
    prepare_profile(dir, updates, port, rotate, None, None)
}
fn prepare_profile(
    dir: &Path,
    updates: bool,
    port: u16,
    rotate: bool,
    no_secure: Option<bool>,
    preset: Option<u8>,
) -> io::Result<u16> {
    prepare_bound(
        dir,
        updates,
        port,
        rotate,
        no_secure,
        preset,
        std::net::Ipv4Addr::LOCALHOST,
    )
}
fn prepare_bound(
    dir: &Path,
    updates: bool,
    port: u16,
    rotate: bool,
    no_secure: Option<bool>,
    preset: Option<u8>,
    bind: std::net::Ipv4Addr,
) -> io::Result<u16> {
    if bind != std::net::Ipv4Addr::LOCALHOST && !bind.is_private() && !bind.is_unspecified() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let data = dir.join("TgWsProxy_data");
    if !data.try_exists()? {
        fs::create_dir(&data)?;
    }
    if !regular(&data) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // TgWsProxy imports its normal profile when its portable directory is
    // empty. Seed our own configuration BEFORE starting the executable.
    let file = data.join("config.json");
    let mut cfg = if file.try_exists()? {
        if !regular(&file) || fs::metadata(&file)?.len() > 1024 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = fs::read(&file)?;
        let cfg: Value =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
        if !cfg.is_object() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        cfg
    } else {
        json!({})
    };
    if rotate || cfg["secret"].is_null() {
        let mut secret = [0u8; 16];
        // SAFETY: the OS RNG fills exactly the supplied fixed-size array.
        if unsafe {
            BCryptGenRandom(
                ptr::null_mut(),
                secret.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        } != 0
        {
            return Err(io::ErrorKind::Other.into());
        }
        cfg["secret"] = json!(format!("{:032x}", u128::from_be_bytes(secret)));
    }
    if !valid_secret(&cfg) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    cfg["port"] = json!(port);
    let port = cfg["port"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&n| n != 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    cfg["host"] = json!(bind.to_string());
    cfg["autostart"] = json!(false);
    cfg["check_updates"] = json!(updates);
    if let Some(value) = no_secure {
        cfg["no_secure"] = json!(value);
    }
    if let Some(selected) = preset {
        if selected > 3 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Same initial routes as the 403 preset chooser. Preserve a manual
        // profile unless an explicit choice was made in this instance.
        let mut routes = Vec::new();
        if selected & 1 == 0 {
            routes.push("2:149.154.167.220");
        }
        if selected & 2 == 0 {
            routes.push("4:149.154.167.220");
        }
        cfg["dc_ip"] = json!(routes);
        cfg["cfproxy"] = json!(true);
        cfg["h2"] = json!(false);
    }
    let tmp = data.join(format!("config.{}.tmp", std::process::id()));
    let mut f = File::create_new(&tmp)?;
    let result = (|| -> io::Result<()> {
        f.write_all(&serde_json::to_vec_pretty(&cfg)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    let marker = data.join(".first_run_done_mtproto");
    if !marker.try_exists()? {
        File::create_new(marker)?;
    }
    Ok(port)
}

struct Session {
    process: OwnedHandle,
    listener: Option<OwnedHandle>,
    job: temp::ProxyJob,
    shutdown_requested: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.shutdown_requested {
            // Best effort on shutdown. The job also has KILL_ON_JOB_CLOSE.
            let _ = self.terminate_and_wait();
        }
    }
}

impl Session {
    fn launch(dir: &Path, exe: &Path) -> Result<Self, String> {
        let mut job = temp::ProxyJob::create(&crate::store::root())?;
        let environment = job.environment()?;
        let image: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
        let cwd: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut cmd: Vec<_> = std::iter::once(b'"' as u16)
            .chain(exe.as_os_str().encode_wide())
            .chain("\" --portable".encode_utf16())
            .chain([0])
            .collect();
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: all buffers are NUL-terminated, placed in live allocations.
        // Start suspended so a bundled Python launcher cannot spawn a child
        // outside our job before we attach the initial process.
        unsafe {
            if CreateProcessW(
                image.as_ptr(),
                cmd.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                cwd.as_ptr(),
                &si,
                &mut pi,
            ) == 0
            {
                return Err(FAILED.into());
            }
            let process = OwnedHandle::from_raw_handle(pi.hProcess);
            let main_thread = OwnedHandle::from_raw_handle(pi.hThread);
            if AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) == 0
                || job.bind_launcher(pi.dwProcessId).is_err()
                || ResumeThread(main_thread.as_raw_handle()) == u32::MAX
            {
                TerminateProcess(process.as_raw_handle(), 1);
                WaitForSingleObject(process.as_raw_handle(), 2000);
                return Err(FAILED.into());
            }
            Ok(Self {
                job,
                process,
                listener: None,
                shutdown_requested: false,
            })
        }
    }

    fn terminate_and_wait(&mut self) -> Result<(), String> {
        // The launcher and the process that owns the listening socket may
        // differ. Keep our job open until the last member has exited.
        self.shutdown_requested = true;
        let job = self.job.as_raw_handle();
        // SAFETY: this is the private job created by Session::launch.
        if unsafe { TerminateJobObject(job, 0) } == 0 {
            return Err("Не удалось остановить свою копию TgWsProxy.".into());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if self.job.empty()? {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("Процессы TgWsProxy ещё завершаются. Повторите запуск позже.".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn alive(&self) -> bool {
        // The signed distribution can be a launcher with a worker process.
        // Keep a handle to the actual bound worker as well, so its PID cannot
        // be mistaken for a recycled process during a later diagnostic.
        unsafe {
            WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT
                && self
                    .listener
                    .as_ref()
                    .is_none_or(|h| WaitForSingleObject(h.as_raw_handle(), 0) == WAIT_TIMEOUT)
        }
    }

    fn listening(&mut self, port: u16, bind: std::net::Ipv4Addr) -> bool {
        for pid in listener_ids(port, bind) {
            // SAFETY: a query-only process handle, closed by OwnedHandle.
            unsafe {
                let raw = OpenProcess(
                    PROCESS_QUERY_INFORMATION
                        | windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE,
                    0,
                    pid,
                );
                if !raw.is_null() {
                    let process = OwnedHandle::from_raw_handle(raw);
                    let mut owned = 0;
                    if IsProcessInJob(
                        process.as_raw_handle(),
                        self.job.as_raw_handle(),
                        &mut owned,
                    ) != 0
                        && owned != 0
                        && WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT
                    {
                        self.listener = Some(process);
                        return true;
                    }
                }
            }
        }
        false
    }
}

fn listener_ids(port: u16, bind: std::net::Ipv4Addr) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut buf = vec![0u32; 2048];
    for _ in 0..3 {
        let mut size = (buf.len() * 4) as u32;
        // SAFETY: size covers the initialized storage passed to IP Helper.
        let status = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
                AF_INET.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER && size > 0 && size <= 16 * 1024 * 1024 {
            buf.resize((size as usize).div_ceil(4), 0);
            continue;
        }
        if status != 0 {
            return Vec::new();
        }
        for entry in buf[1..]
            .chunks_exact(size_of::<MIB_TCPROW_OWNER_PID>() / 4)
            .take(buf[0] as usize)
        {
            // SAFETY: full-sized chunks only. Rows are plain DWORD fields.
            let row = unsafe {
                entry
                    .as_ptr()
                    .cast::<MIB_TCPROW_OWNER_PID>()
                    .read_unaligned()
            };
            if row.dwLocalAddr.to_ne_bytes() != bind.octets()
                || u16::from_be(row.dwLocalPort as u16) != port
            {
                continue;
            }
            ids.push(row.dwOwningPid);
        }
        break;
    }
    ids
}
// The portable launcher extracts first, then creates a worker. Windows may
// spend much of that interval closing/scanning extracted files. Only a
// launcher that has actually written data gets one extra extraction window.
// A worker gets its own ten seconds once. The total is always below 25s.
#[derive(Default)]
struct StartupBudget {
    worker_seen: Option<Duration>,
    unpacking: bool,
}

impl StartupBudget {
    fn next_poll(
        &mut self,
        elapsed: Duration,
        worker: bool,
        wrote_data: impl FnOnce() -> bool,
    ) -> Option<Duration> {
        const PHASE: Duration = Duration::from_secs(10);
        const EXTRACTION_LIMIT: Duration = Duration::from_secs(15);
        let deadline = if let Some(at) = self.worker_seen {
            at + PHASE
        } else {
            if elapsed >= EXTRACTION_LIMIT {
                return None;
            }
            if elapsed >= PHASE && !self.unpacking {
                if !wrote_data() {
                    return None;
                }
                self.unpacking = true;
            }
            if worker {
                self.worker_seen = Some(elapsed);
                elapsed + PHASE
            } else if self.unpacking {
                EXTRACTION_LIMIT
            } else {
                PHASE
            }
        };
        let left = deadline.saturating_sub(elapsed);
        (!left.is_zero()).then(|| left.min(Duration::from_millis(200)))
    }
}

impl Session {
    fn wrote_data(&self) -> bool {
        let mut io = IO_COUNTERS::default();
        // SAFETY: this is our launcher's owned handle. Failure never grants
        // extra time. No file names, process lists or file contents are read.
        let ok = unsafe { GetProcessIoCounters(self.process.as_raw_handle(), &mut io) };
        ok != 0 && io.WriteTransferCount > 0
    }

    fn wait_for_listener(
        &mut self,
        port: u16,
        bind: std::net::Ipv4Addr,
        start: Instant,
    ) -> Result<(), String> {
        let mut budget = StartupBudget::default();
        loop {
            if !self.alive() {
                return Err(FAILED.into());
            }
            // Probe once more at the deadline, even if the last sleep was
            // delayed. Only the exact bind and an owned live process qualify.
            if self.listening(port, bind) {
                return Ok(());
            }
            let worker =
                budget.worker_seen.is_none() && self.job.active_processes().is_ok_and(|n| n > 1);
            let Some(delay) = budget.next_poll(start.elapsed(), worker, || self.wrote_data())
            else {
                return Err(format!("TgWsProxy не открыл локальный порт {port}."));
            };
            thread::sleep(delay);
        }
    }
}

#[derive(Default)]
pub struct Proxy(Option<Session>, Option<classic::Existing>);

impl Proxy {
    pub(crate) fn local_process(&self)->bool { self.0.is_some() }
    pub(crate) fn attach_classic(&mut self, port: u16) -> Option<u32> {
        if self.0.is_some() || self.1.is_some() {
            return None;
        }
        self.1 = classic::Existing::attach(port);
        CLASSIC_LISTENER.store(self.1.is_some(), std::sync::atomic::Ordering::Release);
        self.1.as_ref().map(|p| p.pid)
    }
    pub fn start(
        &mut self,
        requested_port: u16,
        check_updates: bool,
        no_secure: bool,
        preset: Option<u8>,
        bind: std::net::Ipv4Addr,
    ) -> Result<(), String> {
        if self.running() {
            return Ok(());
        }
        if crate::diagnostics::status().2 {
            return Err("Уже работает другая копия TgWsProxy. Повторный запуск отменён.".into());
        }
        let components = crate::updates::runtime::components()?;
        let dir = components.join("TgWsProxy");
        let exe = dir.join("TgWsProxy.exe");
        if !exe.is_file() || !regular(&components) || !regular(&dir) || !regular(&exe) {
            return Err(MISSING.into());
        }
        crate::assets::verify_telegram()?;
        let port = prepare_bound(
            &dir,
            check_updates,
            requested_port,
            false,
            Some(no_secure),
            preset,
            bind,
        )
        .map_err(|_| INVALID)?;
        let mut session = Session::launch(&dir, &exe)?;
        session.wait_for_listener(port, bind, Instant::now())?;
        self.0 = Some(session);
        Ok(())
    }

    pub fn pid(&self) -> Option<u32> {
        if let Some(p) = &self.1 {
            return Some(p.pid);
        }
        let session = self.0.as_ref()?;
        // SAFETY: the proxy job keeps this process handle open while borrowed.
        let id = unsafe {
            windows_sys::Win32::System::Threading::GetProcessId(
                session.listener.as_ref()?.as_raw_handle(),
            )
        };
        (id != 0).then_some(id)
    }
    pub fn stop(&mut self) -> Result<(), String> {
        if let Some(p) = &self.1 {
            p.stop()?;
            // The portable unpacker outlives its listener briefly. Keep the
            // switch busy until it exits instead of reporting a false conflict.
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until && crate::diagnostics::status().2 {
                thread::sleep(Duration::from_millis(80));
            }
        }
        self.1 = None;
        self.0 = None;
        Ok(())
    }

    pub fn stop_for_restart(&mut self) -> Result<(), String> {
        if self.1.is_some() {
            self.stop()?;
        } else {
            let mut session = self.0.take().ok_or("TgWsProxy уже остановлен.")?;
            let stopped = session.terminate_and_wait();
            // Drop the job handle before checking the per-session mutex. On a
            // timeout KILL_ON_JOB_CLOSE still applies and we must not relaunch.
            drop(session);
            stopped?;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while crate::diagnostics::status().2 {
            if Instant::now() >= deadline {
                return Err("Другая копия TgWsProxy ещё активна. Перезапуск отменён.".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    pub fn running(&mut self) -> bool {
        if self.0.as_ref().is_some_and(Session::alive)
            || self.1.as_ref().is_some_and(classic::Existing::alive)
        {
            return true;
        }
        self.0 = None;
        self.1 = None;
        false
    }
}

// Config is stored next to the executable by TgWsProxy. It must not be
// copied into the Rust settings JSON or included in a support log.
fn data_dir(base: &Path, create: bool) -> Result<std::path::PathBuf, String> {
    let components = base.join("Components");
    let dir = components.join("TgWsProxy");
    let data = dir.join("TgWsProxy_data");
    for folder in [base, &components, &dir] {
        crate::assets::ordinary(folder, true)?;
    }
    if !data.try_exists().map_err(|_| INVALID)? {
        if create {
            fs::create_dir(&data).map_err(|_| INVALID)?;
        } else {
            return Ok(data);
        }
    }
    crate::assets::ordinary(&data, true)?;
    Ok(data)
}
pub(crate) fn read_config(base: &Path) -> Result<String, String> {
    let file = data_dir(base, false)?.join("config.json");
    if !file.try_exists().map_err(|_| INVALID)? {
        return Ok(String::new());
    }
    crate::assets::ordinary(&file, false)?;
    if fs::metadata(&file).map_err(|_| INVALID)?.len() > 1024 * 1024 {
        return Err(INVALID.into());
    }
    fs::read_to_string(file).map_err(|_| INVALID.into())
}
pub(crate) fn save_config(base: &Path, data: &str) -> Result<(), String> {
    if data.len() > 1024 * 1024 {
        return Err(INVALID.into());
    }
    if read_config(base)? == data {
        return Ok(());
    }
    let path = data_dir(base, !data.is_empty())?.join("config.json");
    if data.is_empty() {
        fs::remove_file(path).map_err(|_| INVALID.into())
    } else {
        crate::store::save(&path, data.as_bytes())
    }
}
pub(crate) fn valid_secret(cfg: &Value) -> bool {
    cfg["secret"]
        .as_str()
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn link(port: u16, updates: bool, rotate: bool) -> Result<String, String> {
    let comp = crate::updates::runtime::components()?;
    let dir = comp.join("TgWsProxy");
    if !regular(&comp) || !regular(&dir) {
        return Err(MISSING.into());
    }
    let cfg = dir.join("TgWsProxy_data").join("config.json");
    if rotate || !cfg.exists() {
        prepare(&dir, updates, port, rotate).map_err(|_| INVALID)?;
    }
    if !regular(&dir.join("TgWsProxy_data"))
        || !regular(&cfg)
        || !fs::metadata(&cfg).is_ok_and(|m| m.len() <= 1024 * 1024)
    {
        return Err(INVALID.into());
    }
    let data = fs::read(cfg).map_err(|_| INVALID)?;
    let v: Value = serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data))
        .map_err(|_| INVALID)?;
    if !valid_secret(&v) {
        return Err(INVALID.into());
    }
    let ip = v["host"]
        .as_str()
        .and_then(|v| v.parse::<std::net::Ipv4Addr>().ok())
        .ok_or(INVALID)?;
    let server = if ip.is_unspecified() || ip == std::net::Ipv4Addr::LOCALHOST {
        std::net::Ipv4Addr::LOCALHOST
    } else if ip.is_private() {
        ip
    } else {
        return Err(INVALID.into());
    };
    Ok(format!(
        "tg://proxy?server={server}&port={port}&secret=dd{}",
        v["secret"].as_str().unwrap()
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_new_worker_earns_one_bounded_initialization_period() {
        let ms = Duration::from_millis;
        let unused = || panic!("unexpected I/O check");
        let mut stalled = StartupBudget::default();
        assert_eq!(stalled.next_poll(ms(0), false, unused), Some(ms(200)));
        assert_eq!(stalled.next_poll(ms(9990), false, unused), Some(ms(10)));
        assert_eq!(stalled.next_poll(ms(10_000), true, || false), None);
        assert_eq!(stalled.next_poll(ms(10_031), false, || false), None);
        let mut slow = StartupBudget::default();
        assert_eq!(slow.next_poll(ms(5000), false, unused), Some(ms(200)));
        assert_eq!(slow.next_poll(ms(5175), true, unused), Some(ms(200)));
        assert_eq!(slow.next_poll(ms(9000), true, unused), Some(ms(200)));
        assert_eq!(slow.next_poll(ms(10_000), false, unused), Some(ms(200)));
        assert_eq!(slow.next_poll(ms(15_123), false, unused), Some(ms(52)));
        assert_eq!(slow.next_poll(ms(15_175), true, unused), None);
        let mut late = StartupBudget::default();
        assert_eq!(late.next_poll(ms(9999), true, unused), Some(ms(200)));
        assert_eq!(late.next_poll(ms(19_999), true, unused), None);
    }

    #[test]
    fn active_extraction_gets_one_bounded_grace_period() {
        let ms = Duration::from_millis;
        let unused = || panic!("unexpected repeat I/O check");
        let mut unpacking = StartupBudget::default();
        assert_eq!(
            unpacking.next_poll(ms(10_000), false, || true),
            Some(ms(200))
        );
        assert_eq!(unpacking.next_poll(ms(14_989), false, unused), Some(ms(11)));
        assert_eq!(unpacking.next_poll(ms(15_000), true, unused), None);
        assert_eq!(unpacking.next_poll(ms(15_011), false, unused), None);
        let mut worker = StartupBudget::default();
        assert_eq!(worker.next_poll(ms(10_060), false, || true), Some(ms(200)));
        assert_eq!(worker.next_poll(ms(14_999), true, unused), Some(ms(200)));
        assert_eq!(worker.next_poll(ms(15_001), true, unused), Some(ms(200)));
        assert_eq!(worker.next_poll(ms(24_990), false, unused), Some(ms(9)));
        assert_eq!(worker.next_poll(ms(24_999), true, unused), None);
        let mut delayed = StartupBudget::default();
        assert_eq!(delayed.next_poll(ms(10_250), true, || true), Some(ms(200)));
        assert_eq!(delayed.next_poll(ms(20_250), true, unused), None);
        assert_eq!(
            StartupBudget::default().next_poll(ms(15_000), true, unused),
            None
        );
    }

    #[test]
    fn seeded_proxy_profile() {
        let dir = std::env::temp_dir().join(format!("proxy404-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("TgWsProxy_data/config.json");
        let load = || serde_json::from_slice::<Value>(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(prepare(&dir, false, 1443, false).unwrap(), 1443);
        let one = load();
        assert!(valid_secret(&one));
        assert_eq!(one["host"], "127.0.0.1");
        prepare(&dir, true, 2443, false).unwrap();
        assert_eq!(one["secret"], load()["secret"]);
        assert_eq!(load()["port"], 2443);
        prepare(&dir, false, 1443, true).unwrap();
        assert_ne!(one["secret"], load()["secret"]);
        assert!(prepare(&dir, false, 0, false).is_err());
        for (i, expected) in [
            json!(["2:149.154.167.220", "4:149.154.167.220"]),
            json!(["4:149.154.167.220"]),
            json!(["2:149.154.167.220"]),
            json!([]),
        ]
        .into_iter()
        .enumerate()
        {
            prepare_profile(&dir, false, 1443, false, Some(false), Some(i as u8)).unwrap();
            let cfg = load();
            assert_eq!(cfg["dc_ip"], expected);
            assert_eq!(cfg["h2"], false);
            assert_eq!(cfg["cfproxy"], true);
            prepare(&dir, false, 1443, false).unwrap();
            assert_eq!(load()["dc_ip"], expected);
        }
        assert!(prepare_profile(&dir, false, 1443, false, None, Some(4)).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "Только собранный пакет в гостевой Windows, свободный локальный порт"]
    fn vm_loopback() {
        assert!(crate::updates::isolated_guest());
        let root = crate::assets::base().unwrap();
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngine")
        );
        assert!(
            !crate::diagnostics::status().2,
            "another proxy is already running"
        );
        let sock = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        drop(sock);
        let mut proxy = Proxy::default();
        for preset in [0, 3] {
            let start = Instant::now();
            proxy
                .start(
                    port,
                    false,
                    false,
                    Some(preset),
                    std::net::Ipv4Addr::LOCALHOST,
                )
                .unwrap();
            assert!(proxy.pid().is_some() && proxy.running());
            println!(
                "Confirmed owned listener in {} ms",
                start.elapsed().as_millis()
            );
            let v: Value = serde_json::from_str(
                &read_config(&crate::updates::runtime::active().unwrap()).unwrap(),
            )
            .unwrap();
            assert!(valid_secret(&v) && v["host"] == "127.0.0.1" && v["port"] == port);
            assert_eq!(
                v["dc_ip"].as_array().unwrap().len(),
                if preset == 0 { 2 } else { 0 }
            );
            let socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let exe = std::env::current_exe().unwrap();
            let q = crate::connections::monitor::Query {
                app: Some(crate::connections::monitor::App {
                    name: exe.file_name().unwrap().to_string_lossy().to_string(),
                    path: exe.to_string_lossy().to_string(),
                }),
                proxy: proxy.pid(),
                ..Default::default()
            };
            let view = crate::connections::monitor::capture(q).unwrap();
            assert!(
                view.rows
                    .iter()
                    .any(|r| r.kind == crate::connections::monitor::Exit::Proxy
                        && r.local() == socket.local_addr().unwrap()),
                "owned TCP peer must be identified"
            );
            println!(
                "The inspector paired the TCP connection with the listening member of the private proxy job"
            );
            drop(socket);
            proxy.stop_for_restart().unwrap();
            assert!(proxy.pid().is_none() && !proxy.running());
            assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
            println!(
                "Local TgWsProxy preset {preset}: process, owned listening socket, TCP connection and stop passed"
            );
        }
    }
}
