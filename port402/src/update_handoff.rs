//! Transfer the single GUI instance through child-specific pipes.
//! The existing GUI owns the lock until the verified new program has
//! successfully opened its profile read-only. No PID/name based shutdown.
use super::{Candidate, Res, VERSION, isolated_guest, newer, runtime};
use crate::{
    assets,
    selection::{self, Plan},
    store,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
const UPDATE: &str = "--rust-update-v3";
pub const RECOVERY: &str = "--rust-return";
const NO_START: &str = "Не удалось открыть новую версию. Текущая версия сохранена.";
const CHANGED: &str = "Профиль изменился во время обновления. Повторите запуск.";
const BUSY: u8 = b'B';
const READY: u8 = b'R';
const START: u8 = b'S';
const FRAME: u8 = b'F';
const COMMIT: u8 = b'C';
const OPEN: u8 = b'O';
const MAGIC: &[u8; 4] = b"NFU3";
const WAIT: Duration = Duration::from_secs(60);

/// Exclude writes and renames while hashing and creating the process image.
pub(crate) fn keep(path: &Path) -> Res<File> {
    assets::ordinary(path, false)?;
    File::options()
        .read(true)
        .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
        .open(path)
        .map_err(|_| NO_START.into())
}
fn snapshot_at(root: &Path) -> Res<[u8; 32]> {
    let mut sha = Sha256::new();
    for file in ["settings.json", "servers.dat"] {
        let path = root.join(file);
        match fs::symlink_metadata(&path) {
            Err(e) if file == "servers.dat" && e.kind() == std::io::ErrorKind::NotFound => {
                sha.update([0]);
                continue;
            }
            Ok(meta) if meta.len() <= 16 * 1024 * 1024 => {}
            _ => return Err(CHANGED.into()),
        }
        assets::ordinary(&path, false)?;
        let data = fs::read(path).map_err(|_| CHANGED)?;
        sha.update([1]);
        sha.update((data.len() as u64).to_le_bytes());
        sha.update(&data);
        if file == "settings.json" {
            let saved = selection::decode_settings(Ok(data))
                .map_err(str::to_string)?
                .ok_or(CHANGED)?;
            Plan::read_settings(&saved).map_err(str::to_string)?;
        }
    }
    Ok(sha.finalize().into())
}
fn snapshot() -> Res<[u8; 32]> {
    snapshot_at(&store::root())
}
fn listen(mut reader: impl Read + Send + 'static, n: usize) -> Receiver<u8> {
    let (tx, rx) = mpsc::sync_channel(n);
    thread::spawn(move || {
        for _ in 0..n {
            let mut b = [0];
            if reader.read_exact(&mut b).is_err() || tx.send(b[0]).is_err() {
                break;
            }
        }
    });
    rx
}
fn reply(code: u8) -> Res<()> {
    let mut output = std::io::stdout().lock();
    output
        .write_all(&[code])
        .and_then(|_| output.flush())
        .map_err(|_| NO_START.into())
}
/// This side cannot request any executable, profile path, or network action.
pub struct Incoming {
    requests: Receiver<u8>,
    data: runtime::Prepared,
}
impl Incoming {
    pub fn accept() -> Res<Option<Self>> {
        if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(UPDATE)) {
            return Ok(None);
        }
        if crate::tunnel::admin() {
            return Err(NO_START.into());
        }
        // magic + isolation flag + profile + opaque previous slot + component state
        const HEADER: usize = 4 + 1 + 32 + 12 + 32;
        let requests = listen(std::io::stdin(), HEADER + 2);
        let mut header = [0; HEADER];
        let deadline = Instant::now() + Duration::from_secs(12);
        for b in &mut header {
            *b = requests
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| NO_START)?;
        }
        let same = || snapshot().is_ok_and(|digest| digest[..] == header[5..37]);
        if &header[..4] != MAGIC || header[4] != u8::from(isolated_guest()) || !same() {
            return Err(CHANGED.into());
        }
        store::Account::load()?;
        let data = runtime::Prepared::receive(
            header[37..49].try_into().map_err(|_| CHANGED)?,
            header[49..].try_into().map_err(|_| CHANGED)?,
        )?;
        reply(READY)?;
        if requests.recv_timeout(WAIT) != Ok(START) || !same() {
            return Err(CHANGED.into());
        }
        Ok(Some(Self { requests, data }))
    }
    pub fn mount(&mut self) -> Res<()> {
        self.data.mount()
    }
    pub fn busy(self) {
        let _ = reply(BUSY);
    }
    pub fn frame(self) -> bool {
        if reply(FRAME).is_err() || self.requests.recv_timeout(Duration::from_secs(8)) != Ok(COMMIT)
        {
            return false;
        }
        if self.data.commit().is_err() {
            return false;
        }
        let _ = reply(OPEN);
        true
    }
}
pub enum Transfer {
    Portable(Portable),
    #[cfg(not(test))]
    Edition(super::edition::Switch),
}
pub struct Portable {
    child: Child,
    messages: Receiver<u8>,
    profile: [u8; 32],
    components: (runtime::Key, [u8; 32]),
    original: PathBuf,
    next: PathBuf,
    _old: File,
    _image: File,
    _index: File,
}
impl Candidate {
    pub fn prepare(&self, stop: &AtomicBool) -> Res<Transfer> {
        #[cfg(not(test))]
        if crate::classic::root().is_some() {
            return super::edition::prepare(self,stop).map(Transfer::Edition);
        }
        if crate::tunnel::admin()
            || self.dir.parent() != assets::base()?.parent()
            || !newer(&self.version, VERSION)
        {
            return Err("Переход на эту версию недоступен.".into());
        }
        let original = std::env::current_exe().map_err(|_| NO_START)?;
        let old = keep(&original)?;
        let image = keep(&self.dir.join("nespam402.exe"))?;
        let index = keep(&self.dir.join("SHA256SUMS.txt"))?;
        let exe = self.checked()?;
        let profile = snapshot()?;
        let components = runtime::origin()?;
        if stop.load(Ordering::Acquire) {
            return Err(super::CANCEL.into());
        }
        let mut child = Command::new(&exe)
            .current_dir(&self.dir)
            .arg(UPDATE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| NO_START)?;
        let messages = listen(child.stdout.take().ok_or(NO_START)?, 3);
        let mut pending = Portable {
            child,
            messages,
            profile,
            components,
            original,
            next: exe,
            _old: old,
            _image: image,
            _index: index,
        };
        pending.send(MAGIC)?;
        pending.send(&[u8::from(isolated_guest())])?;
        pending.send(&profile)?;
        pending.send(&components.0)?;
        pending.send(&components.1)?;
        let start = Instant::now();
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(super::CANCEL.into());
            }
            match pending.messages.recv_timeout(Duration::from_millis(100)) {
                Ok(READY) => break,
                Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed() < WAIT => continue,
                _ => return Err(NO_START.into()),
            }
        }
        pending.recheck()?;
        Ok(Transfer::Portable(pending))
    }
}

static PENDING: Mutex<Option<Transfer>> = Mutex::new(None);
#[derive(Debug, PartialEq, Eq)]
enum ResultState {
    Opened,
    Occupied,
    Return,
    Waiting,
}
impl Portable {
    fn send(&mut self, bytes: &[u8]) -> Res<()> {
        self.child
            .stdin
            .as_mut()
            .ok_or(NO_START)?
            .write_all(bytes)
            .map_err(|_| NO_START.into())
    }
    fn recheck(&mut self) -> Res<()> {
        if snapshot()? != self.profile || runtime::origin()? != self.components {
            return Err(CHANGED.into());
        }
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            _ => Err(NO_START.into()),
        }
    }
}
impl Transfer {
    /// Called by the original GUI thread after the worker's preflight.
    pub fn queue(mut self,resume:super::services::Resume) -> Res<()> {
        match &mut self {
            #[cfg(not(test))]
            Self::Edition(e)=>e.resume=resume,
            Self::Portable(_) if resume!=Default::default()=>return Err(CHANGED.into()),
            _=>{}
        }
        match &mut self {
            Self::Portable(p)=>p.recheck()?,
            #[cfg(not(test))]
            Self::Edition(e)=>e.check()?,
        }
        let mut slot = PENDING.lock().map_err(|_| NO_START)?;
        if slot.is_some() {
            return Err(NO_START.into());
        }
        *slot = Some(self);
        Ok(())
    }
}
impl Portable {
    fn supervise(&mut self) -> ResultState {
        if self.recheck().is_ok() && self.send(&[START]).is_ok() {
            match self.messages.recv_timeout(WAIT) {
                Ok(BUSY) => return ResultState::Occupied,
                Ok(FRAME) if self.send(&[COMMIT]).is_ok() => {
                    if self.messages.recv_timeout(Duration::from_secs(8)) == Ok(OPEN) {
                        return ResultState::Opened;
                    }
                }
                _ => {}
            }
        }
        // EOF asks only this candidate to abandon an uncommitted start.
        // Never start a second writer while it is still alive.
        drop(self.child.stdin.take());
        let start = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return ResultState::Return,
                Ok(None) if start.elapsed() < Duration::from_secs(10) => {
                    thread::sleep(Duration::from_millis(100))
                }
                _ => return ResultState::Waiting,
            }
        }
    }
}
/// GPUI has returned and released the old singleton. Stay alive solely to
/// observe this exact child. A failed transfer can start our own image once.
pub fn after_gui() {
    let Some(transfer) = PENDING.lock().ok().and_then(|mut slot| slot.take()) else {
        return;
    };
    let mut pending = match transfer {
        Transfer::Portable(p)=>p,
        #[cfg(not(test))]
        Transfer::Edition(e)=>return e.activate(),
    };
    let state = pending.supervise();
    if state == ResultState::Opened {
        let _ = crate::desktop::follow_update(&pending.original, &pending.next);
    }
    if state == ResultState::Return {
        let Some(dir) = pending.original.parent() else {
            return;
        };
        let _ = Command::new(&pending.original)
            .current_dir(dir)
            .arg(RECOVERY)
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detect_changes_before_instance_transfer() {
        let dir = std::env::temp_dir().join(format!(
            "test-nf-restart-{}-{}",
            std::process::id(),
            super::super::tick()
        ));
        fs::create_dir(&dir).unwrap();
        assert!(snapshot_at(&dir).is_err());
        let settings = dir.join("settings.json");
        fs::write(&settings,br#"{"routing":{"mode":"OnlySelected","applications":["Example.exe"],"killSwitch":true}}"#).unwrap();
        let one = snapshot_at(&dir).unwrap();
        let accounts = dir.join("servers.dat");
        fs::write(&accounts, "sample").unwrap();
        let two = snapshot_at(&dir).unwrap();
        assert_ne!(one, two);
        fs::write(&accounts, "changed").unwrap();
        assert_ne!(two, snapshot_at(&dir).unwrap());
        fs::remove_file(accounts).unwrap();
        assert_eq!(one, snapshot_at(&dir).unwrap());
        let file = keep(&settings).unwrap();
        assert!(fs::write(&settings, b"x").is_err());
        drop(file);
        fs::write(&settings, b"{").unwrap();
        assert!(snapshot_at(&dir).is_err());
        fs::remove_file(settings).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
