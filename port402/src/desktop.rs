//! User-session preferences. No elevation is persisted, and no existing
//! desktop client, VPN entry or startup task can be replaced by this code.
use crate::{assets, dns};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::{
    fs,
    sync::mpsc,
    time::{Duration, Instant},
};

#[path = "startup_entry.rs"]
mod startup_entry;
pub(crate) use startup_entry::follow_update;
#[cfg(not(test))]
pub use startup_entry::{registered, startup};
pub fn open_folder(path: &std::path::Path) -> Result<(), String> {
    assets::ordinary(path, true)?;
    let shell = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows")?)
        .join("explorer.exe");
    std::process::Command::new(shell)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|_| "Не удалось открыть папку".into())
}
/// Only an explicit click opens the standard Windows console. Both paths
/// are fixed and resolved using the operating system, without shell input.
pub(crate) fn open_services() -> Result<(), String> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    const ERROR: &str = "Не удалось открыть «Службы» Windows.";
    if crate::updates::isolated_guest() {
        return Err("Проверочный профиль не открывает системные окна.".into());
    }
    let mut name = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(name.as_mut_ptr(), name.len() as u32) } as usize;
    if len == 0 || len >= name.len() {
        return Err(ERROR.into());
    }
    let sys = std::path::PathBuf::from(String::from_utf16(&name[..len]).map_err(|_| ERROR)?);
    let snap = sys.join("services.msc");
    let mmc = sys.join("mmc.exe");
    assets::ordinary(&snap, false)?;
    assets::ordinary(&mmc, false)?;
    std::process::Command::new(mmc)
        .current_dir(&sys)
        .arg(snap)
        .spawn()
        .map(|_| ())
        .map_err(|_| ERROR.into())
}
/// Optional local Discord IPC. Explicit opt-in only. Do not send server
/// names, app selections, account information, routes, or connection data.
fn frame(writer: &mut impl Write, opcode: u32, body: &[u8]) -> io::Result<()> {
    writer.write_all(&opcode.to_le_bytes())?;
    writer.write_all(&(body.len() as u32).to_le_bytes())?;
    writer.write_all(body)?;
    writer.flush()
}
fn receive(reader: &mut impl Read) -> io::Result<(u32, Vec<u8>)> {
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes(header[..4].try_into().unwrap());
    let size = u32::from_le_bytes(header[4..].try_into().unwrap());
    if size > 65536 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut buf = vec![0; size as usize];
    reader.read_exact(&mut buf)?;
    Ok((opcode, buf))
}
fn activity(status: Option<&str>, since: u64) -> Vec<u8> {
    let data = status.map(|caption| {
        let (details, state) = caption.split_once('\n').unwrap_or((caption, "Nespamfix"));
        json!({"details":details,"state":state,"timestamps":{"start":since},
            "buttons":[{"label":"Nespamfix на GitHub","url":"https://github.com/Je1rei/nespamfix"},
                       {"label":"Оригинальный NetFix","url":"https://github.com/rupleide/NetFix"}]})
    });
    json!({"cmd":"SET_ACTIVITY","args":{"pid":std::process::id(),"activity":data},"nonce":format!("{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos())}).to_string().into_bytes()
}
fn rpc() -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    for i in 0..10 {
        // SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION prevents a local
        // named-pipe server from impersonating an elevated client.
        let Ok(mut pipe) = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(0x110000)
            .open(format!(r"\\.\pipe\discord-ipc-{i}"))
        else {
            continue;
        };
        frame(
            &mut pipe,
            0,
            br#"{"v":1,"client_id":"1503332623546716240"}"#,
        )?;
        let (op, reply) = receive(&mut pipe)?;
        if op == 1 && serde_json::from_slice::<Value>(&reply).is_ok_and(|r| r["evt"] == "READY") {
            return Ok(pipe);
        }
    }
    Err(io::ErrorKind::NotConnected.into())
}
fn send(pipe: &mut fs::File, text: Option<&str>, since: u64) -> io::Result<()> {
    frame(pipe, 1, &activity(text, since))?;
    for _ in 0..8 {
        let (op, reply) = receive(pipe)?;
        match op {
            3 => frame(pipe, 4, &reply)?,
            1 => {
                let reply: Value = serde_json::from_slice(&reply)?;
                if reply["evt"] == "ERROR" {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if reply["cmd"] == "SET_ACTIVITY" {
                    return Ok(());
                }
            }
            _ => return Err(io::ErrorKind::ConnectionAborted.into()),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}
#[derive(Default)]
pub struct Rpc {
    pipe: Option<mpsc::Sender<String>>,
    last: String,
    last_sent: Option<Instant>,
}
impl Rpc {
    pub fn update(&mut self, enabled: bool, text: String) {
        if !enabled {
            self.pipe = None;
            self.last_sent = None;
            self.last.clear();
            return;
        }
        if self.last_sent.is_some_and(|t| {
            t.elapsed() < Duration::from_secs(if text == self.last { 30 } else { 5 })
        }) {
            return;
        }
        self.last_sent = Some(Instant::now());
        self.last = text.clone();
        let tx = self.pipe.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<String>();
            std::thread::spawn(move || {
                let since = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let mut pipe = None;
                while let Ok(status) = rx.recv() {
                    if pipe.is_none() {
                        pipe = rpc().ok()
                    }
                    if let Some(p) = pipe.as_mut() {
                        if send(p, Some(&status), since).is_err() {
                            pipe = None
                        }
                    }
                }
                if let Some(mut p) = pipe {
                    let _ = send(&mut p, None, since);
                }
            });
            tx
        });
        let _ = tx.send(text);
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn ipc_frames_are_bounded_and_do_not_include_user_data() {
        let mut bytes = vec![];
        super::frame(&mut bytes, 1, &super::activity(Some("Nespamfix"), 123)).unwrap();
        let (opcode, body) = super::receive(&mut bytes.as_slice()).unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(opcode, 1);
        assert_eq!(payload["cmd"], "SET_ACTIVITY");
        assert_eq!(payload["args"]["activity"]["details"], "Nespamfix");
        assert_eq!(
            payload["args"]["activity"]["buttons"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let check: serde_json::Value =
            serde_json::from_slice(&super::activity(Some("Проверка\n2 из 16"), 123)).unwrap();
        assert_eq!(check["args"]["activity"]["state"], "2 из 16");
        let disabled: serde_json::Value =
            serde_json::from_slice(&super::activity(None, 123)).unwrap();
        assert!(disabled["args"]["activity"].is_null());
        assert!(super::receive(&mut [0xffu8; 8].as_slice()).is_err());
    }
}

pub(crate) fn local_time() -> windows_sys::Win32::Foundation::SYSTEMTIME {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(now: *mut SYSTEMTIME);
    }
    let mut time = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut time) };
    time
}
pub fn local_clock() -> String {
    let time = local_time();
    format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond)
}
/// Read an existing Windows Location report only on an explicit click. No
/// permission request, IP geolocation service or fallback based on the exit IP.
pub fn position() -> Option<(f64, f64)> {
    let mut cmd = dns::system(r"WindowsPowerShell\v1.0\powershell.exe").ok()?;
    let code = include_str!("../native/location.cs");
    let script = format!("Add-Type -TypeDefinition @'\n{code}\n'@\n[NespamfixPosition]::Read()");
    let r = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    if !r.status.success() {
        return None;
    }
    let s = String::from_utf8(r.stdout).ok()?;
    let (a, b) = s.trim().split_once(' ')?;
    let (lat, lon) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

pub fn reveal(file: &std::path::Path) -> Result<(), String> {
    assets::ordinary(file, false)?;
    if std::env::var_os("RUST406_UI_CHECK").is_some() {
        return Ok(());
    }
    let shell = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows")?)
        .join("explorer.exe");
    std::process::Command::new(shell)
        .arg("/select,")
        .arg(file)
        .spawn()
        .map(|_| ())
        .map_err(|_| "Не удалось показать файл в Проводнике".into())
}
