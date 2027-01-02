//! TgWsProxy is a one-file Python program. Killing the worker and its
//! unpacker together can leave a complete Python runtime on every stop.
//! Only the child uses this private TEMP. A lock and a named Windows job
//! let a later launch distinguish interrupted runs from active sessions.
use super::FAILED;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    mem::size_of_val,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
        ERROR_SHARING_VIOLATION, GetLastError,
    },
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    Storage::FileSystem::*,
    System::{
        JobObjects::{
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
            OpenJobObjectW, QueryInformationJobObject,
        },
        SystemServices::JOB_OBJECT_QUERY,
    },
};

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn tag() -> io::Result<String> {
    let mut random = [0u8; 16];
    // SAFETY: the provider writes exactly the length of the local buffer.
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            random.as_mut_ptr(),
            random.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(invalid());
    }
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

fn job_name(token: &str) -> String {
    format!(r"Global\Nespamfix.TgTemp.{token}")
}

fn job_gone(token: &str) -> bool {
    let name: Vec<_> = job_name(token).encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated name. Do not retain a handle to another job,
    // since that would delay KILL_ON_JOB_CLOSE. Denied access is not absence.
    unsafe {
        let handle = OpenJobObjectW(JOB_OBJECT_QUERY, 0, name.as_ptr());
        if handle.is_null() {
            return GetLastError() == ERROR_FILE_NOT_FOUND;
        }
        drop(OwnedHandle::from_raw_handle(handle));
    }
    false
}

fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut v = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the File owns the handle and v is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut v) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if v.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (v.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && v.nNumberOfLinks != 1)
        || (v.nFileIndexLow == 0 && v.nFileIndexHigh == 0)
    {
        return Err(invalid());
    }
    Ok(v)
}

// A pinned parent cannot be renamed while resolving the next component.
// Open the entry itself, never follow a junction, even during recovery.
fn pin(path: &Path, disposable: bool) -> io::Result<File> {
    File::options()
        .access_mode(FILE_READ_ATTRIBUTES | if disposable { DELETE } else { 0 })
        .share_mode(FILE_SHARE_READ | if disposable { 0 } else { FILE_SHARE_WRITE })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn folder(path: &Path, disposable: bool) -> io::Result<File> {
    let guard = pin(path, disposable)?;
    if info(&guard)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(invalid());
    }
    Ok(guard)
}

fn lock(base: &Path, token: &str, fresh: bool) -> io::Result<File> {
    let f = File::options()
        .create_new(fresh)
        .read(true)
        .write(fresh)
        .access_mode(DELETE | FILE_GENERIC_READ | if fresh { FILE_GENERIC_WRITE } else { 0 })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(0)
        .open(base.join(format!("{token}.lease")))?;
    info(&f)?;
    Ok(f)
}

fn marker(token: &str, dir: &File) -> io::Result<String> {
    let i = info(dir)?;
    Ok(format!(
        "Nespamfix.TgTemp/1 {token} {:08x}:{:08x}{:08x}\n",
        i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow
    ))
}

fn unlink(file: File) -> io::Result<()> {
    mark_deleted(&file)
}

fn mark_deleted(file: &File) -> io::Result<()> {
    let flags = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the verified handle has DELETE access. No name is looked up
    // again between checking the identity and deleting the object.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&flags).cast(),
            size_of_val(&flags) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// Original leases have only the directory identity. A partial write or
// anything except one canonical PID line must fail closed on recovery.
fn parse_launcher(saved: &[u8], identity: &str) -> io::Result<Option<u32>> {
    let extra = saved
        .strip_prefix(identity.as_bytes())
        .ok_or_else(invalid)?;
    if extra.is_empty() {
        return Ok(None);
    }
    let pid = std::str::from_utf8(extra)
        .ok()
        .and_then(|s| s.strip_prefix("pid="))
        .and_then(|s| s.strip_suffix('\n'))
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&p| p != 0 && format!("pid={p}\n").as_bytes() == extra)
        .ok_or_else(invalid)?;
    Ok(Some(pid))
}

fn unpacker(name: &std::ffi::OsStr, launcher: Option<u32>) -> bool {
    name.to_str()
        .and_then(|n| n.strip_prefix("_MEI"))
        .is_some_and(|id| {
            // The bundled launcher uses _MEI<PID>2. Short names are only
            // allowed for this specific suspended process, never by length.
            (5..=12).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
                || launcher.is_some_and(|p| (1..1000).contains(&p) && id == format!("{p}2"))
        })
}

// First validate the complete tree, retaining its handles. A foreign
// top-level entry, link, busy file or oversized tree aborts before deletion.
fn collect(
    dir: &Path,
    depth: usize,
    files: &mut Vec<File>,
    launcher: Option<u32>,
) -> io::Result<()> {
    if depth > 16 {
        return Err(invalid());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if files.len() >= 2048
            || (depth == 0 && (!files.is_empty() || !unpacker(&entry.file_name(), launcher)))
        {
            return Err(invalid());
        }
        let path = entry.path();
        let f = pin(&path, true)?;
        if info(&f)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            collect(&path, depth + 1, files, launcher)?;
        } else if depth == 0 {
            return Err(invalid());
        }
        files.push(f);
    }
    Ok(())
}

struct Lease {
    path: PathBuf,
    dir: File,
    lock: File,
    launcher: Option<u32>,
}

impl Lease {
    fn create(base: &Path, token: &str) -> io::Result<Self> {
        let path = base.join(token);
        let mut lease = lock(base, token, true)?;
        if let Err(e) = fs::create_dir(&path) {
            let _ = unlink(lease);
            return Err(e);
        }
        let dir = folder(&path, true)?;
        let identity = marker(token, &dir)?;
        if let Err(e) = lease
            .write_all(identity.as_bytes())
            .and_then(|_| lease.sync_data())
        {
            let _ = unlink(dir);
            let _ = unlink(lease);
            return Err(e);
        }
        Ok(Self {
            path,
            dir,
            lock: lease,
            launcher: None,
        })
    }

    fn recover(base: &Path, token: &str) -> io::Result<()> {
        let lease = lock(base, token, false)?;
        if !job_gone(token) {
            return Ok(());
        }
        let path = base.join(token);
        let dir = folder(&path, true)?;
        let mut saved = Vec::new();
        (&lease).take(256).read_to_end(&mut saved)?;
        let launcher = parse_launcher(&saved, &marker(token, &dir)?)?;
        Self {
            path,
            dir,
            lock: lease,
            launcher,
        }
        .finish(false)
    }

    // Keep the slot pinned through the last disposition. An earlier pass can
    // have deleted part of the tree, or marked a child for delayed deletion.
    // Re-open and recheck all remaining entries before touching any of them.
    fn retire_slot(&self) -> io::Result<()> {
        let mut files = Vec::new();
        collect(&self.path, 0, &mut files, self.launcher)?;
        for f in files {
            unlink(f)?;
        }
        mark_deleted(&self.dir)
    }

    fn finish(self, just_stopped: bool) -> io::Result<()> {
        self.finish_with(just_stopped, |_, delay| std::thread::sleep(delay))
    }

    fn finish_with(
        self,
        just_stopped: bool,
        mut pause: impl FnMut(&io::Error, std::time::Duration),
    ) -> io::Result<()> {
        // A tray icon can be shared, a DLL can still be mapped, and removing
        // a directory may need to wait for a delete-pending child. Never force
        // removal, change permissions or retry an invalid identity or link.
        let began = std::time::Instant::now();
        let mut delays = [25, 50, 100, 200, 400, 500].into_iter();
        while let Err(e) = self.retire_slot() {
            if just_stopped
                && matches!(
                    e.raw_os_error().map(|n| n as u32),
                    Some(
                        ERROR_SHARING_VIOLATION
                            | ERROR_LOCK_VIOLATION
                            | ERROR_ACCESS_DENIED
                            | ERROR_DIR_NOT_EMPTY
                    )
                )
                && let Some(ms) = delays.next()
                && began.elapsed() + std::time::Duration::from_millis(ms)
                    <= std::time::Duration::from_secs(2)
            {
                pause(&e, std::time::Duration::from_millis(ms));
                continue;
            }
            return Err(e);
        }
        drop(self.dir);
        unlink(self.lock)
    }
}

struct Area {
    base: PathBuf,
    _profile: File,
    _root: File,
}

impl Area {
    fn open(profile: &Path, create: bool) -> io::Result<Self> {
        let parent = folder(profile, false)?;
        let base = profile.join("TgTemp");
        if create {
            match fs::create_dir(&base) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        let root = folder(&base, false)?;
        Ok(Self {
            base,
            _profile: parent,
            _root: root,
        })
    }

    fn sweep(&self) {
        let Ok(entries) = fs::read_dir(&self.base) else {
            return;
        };
        for entry in entries.flatten().take(128) {
            let name = entry.file_name();
            if let Some(token) = name.to_str().and_then(|s| s.strip_suffix(".lease"))
                && token.len() == 32
                && token
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                let _ = Lease::recover(&self.base, token);
            }
        }
    }
}

pub(crate) fn recover(profile: &Path) {
    if let Ok(area) = Area::open(profile, false) {
        area.sweep();
    }
}

pub(super) struct ProxyJob {
    handle: OwnedHandle,
    lease: Option<Lease>,
    _area: Area,
}

impl AsRawHandle for ProxyJob {
    fn as_raw_handle(&self) -> RawHandle {
        self.handle.as_raw_handle()
    }
}

impl ProxyJob {
    pub(super) fn create(profile: &Path) -> Result<Self, String> {
        let area = Area::open(profile, true).map_err(|_| FAILED)?;
        area.sweep();
        let token = tag().map_err(|_| FAILED)?;
        let handle = crate::engine::private_job(Some(&job_name(&token))).map_err(|_| FAILED)?;
        let lease = Some(Lease::create(&area.base, &token).map_err(|_| FAILED)?);
        Ok(Self {
            handle,
            lease,
            _area: area,
        })
    }

    pub(super) fn bind_launcher(&mut self, pid: u32) -> io::Result<()> {
        let lease = self.lease.as_mut().ok_or_else(invalid)?;
        if pid == 0 || lease.launcher.is_some() {
            return Err(invalid());
        }
        writeln!(lease.lock, "pid={pid}")?;
        lease.lock.sync_data()?;
        lease.launcher = Some(pid);
        Ok(())
    }

    pub(super) fn environment(&self) -> Result<Vec<u16>, String> {
        let dir = &self.lease.as_ref().ok_or(FAILED)?.path;
        super::env::environment(dir).map_err(|_| FAILED.into())
    }

    pub(super) fn active_processes(&self) -> Result<u32, String> {
        let mut stats = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: this job remains owned through the query.
        if unsafe {
            QueryInformationJobObject(
                self.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut stats).cast(),
                size_of_val(&stats) as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err("Не удалось проверить процессы TgWsProxy.".into());
        }
        Ok(stats.ActiveProcesses)
    }

    pub(super) fn empty(&self) -> Result<bool, String> {
        Ok(self.active_processes()? == 0)
    }
}

impl Drop for ProxyJob {
    fn drop(&mut self) {
        // Dropping a handle is not proof of process exit. Leave the marker
        // for the next launch if the job is busy or a DLL is still locked.
        if matches!(self.empty(), Ok(true))
            && let Some(lease) = self.lease.take()
        {
            let _ = lease.finish(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile() -> PathBuf {
        let p = std::env::temp_dir().join(format!("nf-proxy-scope-{}", tag().unwrap()));
        fs::create_dir(&p).unwrap();
        p
    }
    fn check_empty(p: &Path) {
        fs::remove_dir(p.join("TgTemp")).unwrap();
        fs::remove_dir(p).unwrap();
    }
    fn runtime(job: &ProxyJob) -> PathBuf {
        let path = job.lease.as_ref().unwrap().path.join("_MEI12345");
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("lib")).unwrap();
        let image = path.join("lib/runtime.dll");
        fs::write(&image, b"fixture").unwrap();
        image
    }

    #[test]
    fn only_a_drained_job_releases_its_own_runtime() {
        let root = profile();
        let a = ProxyJob::create(&root).unwrap();
        let path = runtime(&a);
        let b = ProxyJob::create(&root).unwrap();
        let other = runtime(&b);
        recover(&root);
        assert!(path.exists() && other.exists());
        drop(a);
        assert!(!path.exists() && other.exists());
        drop(b);
        check_empty(&root);
    }

    #[test]
    fn short_runtime_requires_its_launcher_even_after_recovery() {
        assert_eq!(parse_launcher(b"lease\n", "lease\n").unwrap(), None);
        assert!(parse_launcher(b"wrong\npid=972\n", "lease\n").is_err());
        for extra in [
            "pid=972",
            "pid=0\n",
            "pid=+972\n",
            "pid=0972\n",
            "pid=972\npid=1\n",
        ] {
            assert!(parse_launcher(extra.as_bytes(), "").is_err());
        }
        assert!(parse_launcher(b"pid=\xff\n", "").is_err());
        assert!(unpacker("_MEI12345".as_ref(), None));
        assert!(!unpacker("_MEI9722".as_ref(), None));
        assert!(!unpacker("_MEI9722".as_ref(), Some(974)));
        assert!(!unpacker("_MEI9723".as_ref(), Some(972)));
        assert!(!unpacker("_MEI12x2".as_ref(), Some(972)));
        let root = profile();
        for interrupted in [false, true] {
            let mut job = ProxyJob::create(&root).unwrap();
            assert!(job.bind_launcher(0).is_err());
            job.bind_launcher(972).unwrap();
            assert!(job.bind_launcher(974).is_err());
            let dir = job.lease.as_ref().unwrap().path.clone();
            let payload = dir.join("_MEI9722");
            let image = payload.join("runtime.dll");
            fs::create_dir(&payload).unwrap();
            fs::write(&image, b"fixture").unwrap();
            if interrupted {
                let other = dir.join("_MEI9742");
                fs::create_dir(&other).unwrap();
                drop(job.lease.take());
                drop(job);
                recover(&root);
                assert!(image.is_file() && other.is_dir());
                fs::remove_dir(&other).unwrap();
                recover(&root);
            } else {
                drop(job);
            }
            assert!(!dir.exists());
        }
        check_empty(&root);
    }

    #[test]
    fn abandoned_directory_requires_a_gone_job_and_the_original_file_id() {
        let root = profile();
        let mut job = ProxyJob::create(&root).unwrap();
        let image = runtime(&job);
        let dir = job.lease.as_ref().unwrap().path.clone();
        let saved = root.join("saved");
        // Even without a lock, a live job name must exclude recovery.
        drop(job.lease.take());
        recover(&root);
        assert!(image.exists());
        drop(job);
        fs::rename(&dir, &saved).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("_MEI12345")).unwrap();
        recover(&root);
        assert!(dir.join("_MEI12345").is_dir());
        fs::remove_dir(dir.join("_MEI12345")).unwrap();
        fs::remove_dir(&dir).unwrap();
        fs::rename(saved, &dir).unwrap();
        recover(&root);
        check_empty(&root);
    }

    #[test]
    fn foreign_files_and_hardlinks_block_cleanup_before_any_unlink() {
        let root = profile();
        let job = ProxyJob::create(&root).unwrap();
        let image = runtime(&job);
        let foreign = job.lease.as_ref().unwrap().path.join("keep.txt");
        fs::write(&foreign, b"other").unwrap();
        drop(job);
        assert_eq!(fs::read(&foreign).unwrap(), b"other");
        assert!(image.is_file());
        fs::remove_file(foreign).unwrap();
        let alias = root.join("outside.dll");
        fs::hard_link(&image, &alias).unwrap();
        recover(&root);
        assert_eq!(fs::read(&alias).unwrap(), b"fixture");
        assert!(image.is_file());
        fs::remove_file(alias).unwrap();
        recover(&root);
        check_empty(&root);
    }

    #[test]
    fn pending_child_or_unpacker_waits_for_last_reader() {
        for hold_dir in [false, true] {
            let root = profile();
            let mut job = ProxyJob::create(&root).unwrap();
            let image = runtime(&job);
            let dir = image.parent().unwrap().parent().unwrap();
            let mut reader = Some(
                File::options()
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(if hold_dir { dir } else { &image })
                    .unwrap(),
            );
            let lease = job.lease.take().unwrap();
            assert!(job.empty().unwrap());
            let mut retries = 0;
            lease
                .finish_with(true, |e, delay| {
                    let code = e.raw_os_error().unwrap() as u32;
                    eprintln!("Deferred Windows deletion (directory={hold_dir}) Win32={code}");
                    if matches!(code, ERROR_DIR_NOT_EMPTY | ERROR_ACCESS_DENIED) {
                        retries += 1;
                        drop(reader.take());
                    }
                    std::thread::sleep(delay);
                })
                .unwrap();
            drop(job);
            assert!(retries > 0);
            check_empty(&root);
        }
    }

    #[test]
    fn release_of_mapped_image_allows_cleanup_without_a_relaunch() {
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READONLY, SEC_IMAGE, UnmapViewOfFile,
        };
        struct ImageView(MEMORY_MAPPED_VIEW_ADDRESS);
        impl Drop for ImageView {
            fn drop(&mut self) {
                // SAFETY: this live view is unmapped exactly once.
                unsafe { UnmapViewOfFile(self.0) };
            }
        }
        let root = profile();
        let mut job = ProxyJob::create(&root).unwrap();
        let image = runtime(&job);
        // The test maps a private copy of its own executable as an image. No
        // entry point is called. No DLL from the machine or the user is loaded.
        fs::copy(std::env::current_exe().unwrap(), &image).unwrap();
        let mut view = {
            let input = File::open(&image).unwrap();
            // SAFETY: input is a valid, open PE. The unnamed mapping and its
            // read-only view are both owned by this scope and the test.
            unsafe {
                let raw = CreateFileMappingW(
                    input.as_raw_handle(),
                    std::ptr::null(),
                    PAGE_READONLY | SEC_IMAGE,
                    0,
                    0,
                    std::ptr::null(),
                );
                assert!(!raw.is_null(), "{}", io::Error::last_os_error());
                let section = OwnedHandle::from_raw_handle(raw);
                let addr = MapViewOfFile(section.as_raw_handle(), FILE_MAP_READ, 0, 0, 0);
                assert!(!addr.Value.is_null(), "{}", io::Error::last_os_error());
                Some(ImageView(addr))
            }
        };
        let lease = job.lease.take().unwrap();
        assert!(job.empty().unwrap());
        lease
            .finish_with(true, |e, delay| {
                let code = e.raw_os_error().unwrap() as u32;
                eprintln!("Mapped image cleanup Win32={code}");
                // After unmapping, Windows may still return DIR_NOT_EMPTY
                // until the last delete-pending child has been released.
                if code == ERROR_ACCESS_DENIED {
                    drop(view.take());
                }
                std::thread::sleep(delay);
            })
            .unwrap();
        assert!(view.is_none());
        drop(job);
        check_empty(&root);
    }

    #[test]
    fn retry_revalidates_the_entire_slot_and_preserves_a_foreign_link() {
        let root = profile();
        let mut job = ProxyJob::create(&root).unwrap();
        let image = runtime(&job);
        let mut guard = Some(
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&image)
                .unwrap(),
        );
        let outside = root.join("outside.dll");
        let lease = job.lease.take().unwrap();
        let mut retries = 0;
        let result = lease.finish_with(true, |_, _| {
            retries += 1;
            drop(guard.take());
            fs::hard_link(&image, &outside).unwrap();
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(retries, 1);
        assert_eq!(fs::read(&outside).unwrap(), b"fixture");
        assert!(image.is_file());
        drop(job);
        fs::remove_file(outside).unwrap();
        recover(&root);
        check_empty(&root);
    }

    #[test]
    fn short_icon_lock_is_released_during_stop_without_a_restart() {
        let root = profile();
        let job = ProxyJob::create(&root).unwrap();
        let image = runtime(&job);
        let icon = image.with_file_name("icon.ico");
        fs::write(&icon, b"icon").unwrap();
        let held = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&icon)
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(115));
                drop(held);
            });
            drop(job);
        });
        assert!(!image.exists() && !icon.exists());
        check_empty(&root);
    }

    #[test]
    fn locked_runtime_is_retried_without_touching_shared_temp() {
        let root = profile();
        let job = ProxyJob::create(&root).unwrap();
        let image = runtime(&job);
        let other = root.join("_MEI99999");
        fs::create_dir(&other).unwrap();
        let busy = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&image)
            .unwrap();
        drop(job);
        assert!(image.exists());
        drop(busy);
        recover(&root);
        assert!(!image.exists());
        fs::remove_dir(other).unwrap();
        check_empty(&root);
    }
}
