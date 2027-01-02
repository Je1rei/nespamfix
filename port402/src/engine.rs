//! A private Xray child with a loopback-only probe listener. A ready listener
//! does not imply a live upstream, a TUN adapter, or system-wide protection.
use crate::vpn::{Profile, Routing, config_with_routing};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{JobObjects::*, Threading::CREATE_NO_WINDOW};

const NO_CORE: &str = "Не найден Vpn\\Xray\\xray.exe рядом с приложением.";
const NO_JOB: &str = "Не удалось настроить автоматическую остановку Xray.";
const START_ERROR: &str = "Xray не запустился. Проверьте конфигурацию сервера и правила подписки.";

#[derive(Debug)]
pub(crate) enum LaunchError {
    TunSetup,
    Other(String),
}
impl From<&str> for LaunchError {
    fn from(s: &str) -> Self {
        Self::Other(s.into())
    }
}
impl From<String> for LaunchError {
    fn from(s: String) -> Self {
        Self::Other(s)
    }
}
impl From<LaunchError> for String {
    fn from(error: LaunchError) -> Self {
        match error {
            LaunchError::TunSetup => "Xray не смог настроить интерфейс TUN в Windows".into(),
            LaunchError::Other(text) => text,
        }
    }
}
fn interface_failed(tun: bool, code: Option<i32>, elapsed: Duration) -> bool {
    tun && code == Some(-1) && elapsed >= Duration::from_secs(14)
}
#[cfg(test)]
#[test]
fn retry_only_on_late_tun_setup_failure() {
    assert!(!interface_failed(
        true,
        Some(-1),
        Duration::from_millis(13999)
    ));
    assert!(interface_failed(true, Some(-1), Duration::from_secs(14)));
    assert!(!interface_failed(false, Some(-1), Duration::from_secs(20)));
    assert!(!interface_failed(true, Some(1), Duration::from_secs(20)));
    assert!(!interface_failed(true, None, Duration::from_secs(20)));
}
pub(crate) fn new_job() -> Result<OwnedHandle, String> {
    private_job(None)
}

// Xray uses an anonymous job. A portable proxy can supply a random name
// for crash recovery. Never adopt or change an existing job.
pub(crate) fn private_job(name: Option<&str>) -> Result<OwnedHandle, String> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError};
    let label = name.map(|n| n.encode_utf16().chain([0]).collect::<Vec<_>>());
    // SAFETY: non-inheritable handle, optional string lives through the call.
    unsafe {
        if label.is_some() {
            SetLastError(0);
        }
        let raw = CreateJobObjectW(
            ptr::null(),
            label.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
        );
        if raw.is_null() {
            return Err(NO_JOB.into());
        }
        let exists = label.is_some() && GetLastError() == ERROR_ALREADY_EXISTS;
        let job = OwnedHandle::from_raw_handle(raw);
        if exists {
            return Err(NO_JOB.into());
        }
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
        {
            return Err(NO_JOB.into());
        }
        Ok(job)
    }
}

#[cfg(test)]
fn handshake(port: u16, timeout: Duration) -> io::Result<TcpStream> {
    negotiate(port, timeout, 0)
}
fn negotiate(port: u16, timeout: Duration, method: u8) -> io::Result<TcpStream> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut socket = TcpStream::connect_timeout(&address, timeout)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    socket.write_all(&[5, 1, method])?;
    let mut response = [0; 2];
    socket.read_exact(&mut response)?;
    if response != [5, method] {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(socket)
}

pub(crate) struct Session {
    routes: Option<crate::traffic::Routes>,
    _socks_image: Option<crate::updates::xray::SocksCore>,
    job: OwnedHandle,
    child: Child,
    port: u16,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Also covers failures before assignment to the job.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Engine(Option<Session>);

impl Engine {
    /// Call on the controller worker. No profile contents appear on the
    /// command line, in a temporary file, or in process diagnostics.
    #[cfg(test)]
    pub fn start(&mut self, profile: &Profile, routing: Option<&Routing>) -> Result<u16, String> {
        self.start_on(profile,routing,0)
    }
    pub(crate) fn start_on(&mut self,profile:&Profile,routing:Option<&Routing>,requested:u16)->Result<u16,String>{
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, requested)).map_err(|_| START_ERROR)?;
        let port = listener.local_addr().map_err(|_| START_ERROR)?.port();
        let cfg = config_with_routing(profile, port, routing)?;
        let image = crate::updates::xray::socks_image()?;
        let dir = image.dir();
        let data = crate::geo::prepare_for(routing, dir)?;
        let port = self.launch_from(dir, listener, cfg, Duration::from_secs(8), None, &data)?;
        self.0.as_mut().ok_or(START_ERROR)?._socks_image = Some(image);
        Ok(port)
    }
    pub(crate) fn routes(&self) -> Option<crate::traffic::Routes>{
        self.0.as_ref()?.routes.clone()
    }
    pub(crate) fn pid(&self) -> Option<u32> {
        self.0.as_ref().map(|s| s.child.id())
    }
    pub(crate) fn launch_from(
        &mut self,
        dir: &std::path::Path,
        listener: TcpListener,
        cfg: serde_json::Value,
        timeout: Duration,
        working: Option<&std::path::Path>,
        assets: &std::path::Path,
    ) -> Result<u16, LaunchError> {
        let tun = cfg["inbounds"]
            .as_array()
            .is_some_and(|items| items.iter().any(|b| b["protocol"] == "tun"));
        let port = listener.local_addr().map_err(|_| START_ERROR)?.port();
        let exe = dir.join("xray.exe");
        if !exe.is_file() {
            return Err(NO_CORE.into());
        }
        let method = if cfg["inbounds"][0]["settings"]["auth"] == "password" {
            2
        } else {
            0
        };
        let job = new_job()?;
        let mut child = Command::new(exe)
            .current_dir(working.unwrap_or(dir))
            .env("XRAY_LOCATION_ASSET", assets)
            .args(["run", "-format", "json", "-config", "stdin:"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|_| START_ERROR)?;
        let mut session = Session {
            routes: crate::traffic::Routes::capture(&mut child,&cfg),
            _socks_image: None,
            job,
            child,
            port,
        };
        // SAFETY: Both handles stay alive through the call. Xray is waiting
        // for its JSON on stdin and cannot open the endpoint before assignment.
        if unsafe {
            AssignProcessToJobObject(session.job.as_raw_handle(), session.child.as_raw_handle())
        } == 0
        {
            return Err(NO_JOB.into());
        }
        let input = session.child.stdin.take().ok_or(START_ERROR)?;
        let started = Instant::now();
        let deadline = started + timeout;
        drop(listener);
        // Bound startup even when the child stops reading a large input.
        let written = thread::Builder::new()
            .spawn(move || serde_json::to_writer(input, &cfg).is_ok())
            .map_err(|_| START_ERROR)?;
        while !written.is_finished() {
            if Instant::now() >= deadline {
                return Err(START_ERROR.into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !written.join().unwrap_or(false) {
            return Err(START_ERROR.into());
        }
        while Instant::now() < deadline {
            if let Some(status) = session.child.try_wait().map_err(|_| START_ERROR)? {
                if interface_failed(tun, status.code(), started.elapsed()) {
                    return Err(LaunchError::TunSetup);
                }
                return Err(START_ERROR.into());
            }
            if negotiate(port, Duration::from_millis(150), method).is_ok()
                && session.child.try_wait().map_err(|_| START_ERROR)?.is_none()
            {
                self.0 = Some(session);
                return Ok(port);
            }
            thread::sleep(Duration::from_millis(50));
        }
        Err("Xray не открыл локальный порт вовремя.".into())
    }

    pub fn stop(&mut self) {
        self.0 = None;
    }

    pub fn port(&mut self) -> Option<u16> {
        let session = self.0.as_mut()?;
        if matches!(session.child.try_wait(), Ok(None)) {
            return Some(session.port);
        }
        self.stop();
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[test]
    pub(crate) fn bundled_xray_forwards_loopback_and_stops() {
        // A HAPP direct rule must reach the local fixture. The dummy proxy is
        // deliberately unusable. No DNS, external server or account involved.
        let rule = STANDARD
            .encode(r#"{"DomainStrategy":"AsIs","GlobalProxy":true,"DirectIp":["127.0.0.1/32"]}"#);
        let text = format!(
            "vless://00000000-0000-4000-8000-000000000001@127.0.0.1:1\n#routing: happ://routing/onadd/{rule}"
        );
        let sub = crate::vpn::parse_subscription(&text, None).unwrap();
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        server.set_nonblocking(true).unwrap();
        let [hi, lo] = server.local_addr().unwrap().port().to_be_bytes();
        let mut engine = Engine::default();
        let port = engine
            .start(&sub.profiles[0], sub.routing.as_ref())
            .unwrap();
        assert_eq!(engine.port(), Some(port));
        let timeout = Duration::from_secs(4);
        let mut client = handshake(port, timeout).unwrap();
        client
            .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, hi, lo])
            .unwrap();
        let mut reply = [0; 4];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(&reply[..3], &[5, 0, 0]);
        let bound_size = match reply[3] {
            1 => 4,
            4 => 16,
            3 => {
                let mut len = [0];
                client.read_exact(&mut len).unwrap();
                len[0] as usize
            }
            _ => panic!("Invalid SOCKS address type"),
        };
        client.read_exact(&mut vec![0; bound_size + 2]).unwrap();
        client.write_all(b"ping").unwrap();
        let deadline = Instant::now() + timeout;
        let mut peer = loop {
            match server.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("Local connection failed: {e}"),
            }
        };
        // Windows inherits FIONBIO from the listening socket.
        peer.set_nonblocking(false).unwrap();
        peer.set_read_timeout(Some(timeout)).unwrap();
        peer.set_write_timeout(Some(timeout)).unwrap();
        let mut payload = [0; 4];
        peer.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"ping");
        peer.write_all(b"pong").unwrap();
        client.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"pong");
        let routes=engine.routes().unwrap();
        let direct=||routes.observed(client.local_addr().unwrap(),server.local_addr().unwrap(),0);
        for _ in 0..50 {
            if direct(){break}
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(direct(),"Xray direct decision did not match the live client socket");
        engine.stop();
        assert_eq!(engine.port(), None);
        assert!(handshake(port, Duration::from_millis(250)).is_err());
    }
}

#[cfg(test)]
pub(crate) mod split_traffic {
    use super::*;
    use crate::{
        routing::{Mode, Plan},
        vpn,
    };
    use serde_json::{Value, json};
    const UUID: &str = "00000000-0000-4000-8000-000000000001";
    fn socket() -> TcpListener {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()
    }
    fn port(s: &TcpListener) -> u16 {
        s.local_addr().unwrap().port()
    }
    pub(crate) fn core(doc: Value, listener: TcpListener) -> Session {
        let dir = std::env::current_exe()
            .unwrap()
            .with_file_name("Vpn")
            .join("Xray");
        let job = new_job().unwrap();
        let child = Command::new(dir.join("xray.exe"))
            .current_dir(dir)
            .args(["run", "-format", "json", "-config", "stdin:"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut session = Session {
            routes: None,
            _socks_image: None,
            job,
            child,
            port: port(&listener),
        };
        unsafe {
            assert_ne!(
                AssignProcessToJobObject(
                    session.job.as_raw_handle(),
                    session.child.as_raw_handle()
                ),
                0
            )
        }
        drop(listener);
        serde_json::to_writer(session.child.stdin.take().unwrap(), &doc).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, session.port).into(),
            Duration::from_millis(100),
        )
        .is_err()
        {
            assert!(
                session.child.try_wait().unwrap().is_none(),
                "Xray rejected loopback setup"
            );
            assert!(Instant::now() < deadline, "Xray failed to listen");
            thread::sleep(Duration::from_millis(40))
        }
        session
    }
    fn send(port: u16, target: u16, host: &str) -> TcpStream {
        let mut stream = handshake(port, Duration::from_secs(4)).unwrap();
        let [hi, lo] = target.to_be_bytes();
        stream
            .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, hi, lo])
            .unwrap();
        let mut reply = [0; 10];
        stream.read_exact(&mut reply).unwrap();
        assert_eq!(&reply[..4], &[5, 0, 0, 1]);
        write!(
            stream,
            "GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream
    }
    fn expect(route: &TcpListener, mut client: TcpStream, host: &str) {
        route.set_nonblocking(true).unwrap();
        let end = Instant::now() + Duration::from_secs(4);
        let mut peer = loop {
            if let Ok((s, _)) = route.accept() {
                break s;
            }
            assert!(Instant::now() < end, "unexpected route for {host}");
            thread::sleep(Duration::from_millis(20));
        };
        peer.set_nonblocking(false).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        let mut got = vec![0; request.len()];
        peer.read_exact(&mut got).unwrap();
        assert_eq!(got, request.as_bytes());
        peer.write_all(b"OK").unwrap();
        let mut response = [0; 2];
        client.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"OK");
    }
    #[test]
    fn only_selected_happ_ru_direct_other_proxy_and_block() {
        // All destinations, including the mock VLESS server, are loopback.
        // The VLESS fixture replies with HTTP 403 without any outgoing sockets.
        // A direct request instead reaches our echo listener and returns OK.
        let direct = socket();
        let through_vless = |mut client: TcpStream| {
            let mut prefix = [0; 12];
            client
                .read_exact(&mut prefix)
                .expect("no HTTP response from the VLESS fixture");
            assert!(
                prefix.starts_with(b"HTTP/1.") && prefix.ends_with(b" 403"),
                "invalid response {prefix:?}"
            );
        };
        let endpoint = socket();
        let upstream = core(
            json!({
                "log":{"loglevel":"none"},
                "inbounds":[{"listen":"127.0.0.1","port":port(&endpoint),"protocol":"vless","settings":{"clients":[{"id":UUID}],"decryption":"none"}}],
                "outbounds":[{"protocol":"blackhole","settings":{"response":{"type":"http"}}}]
            }),
            endpoint,
        );
        let p = vpn::parse(&format!("vless://{UUID}@127.0.0.1:{}", upstream.port))
            .unwrap()
            .remove(0);
        let sub=vpn::parse_routing(r#"{"DomainStrategy":"AsIs","GlobalProxy":true,"DirectSites":["regexp:\\.ru$"],"BlockSites":["blocked.test"]}"#).unwrap();
        let plan = Plan {
            mode: Mode::OnlySelected,
            applications: vec!["chrome.exe".into()],
            kill_switch: false,
            ..Default::default()
        };
        let probe = socket();
        let relay = socket();
        let config = plan
            .build(&p, sub.as_ref(), port(&probe), Some(port(&relay)))
            .unwrap();
        let probe_port = port(&probe);
        drop(probe);
        let receiver = core(config, relay);
        let target = port(&direct);
        expect(
            &direct,
            send(receiver.port, target, "fixture.ru"),
            "fixture.ru",
        );
        through_vless(send(receiver.port, target, "other.test"));
        through_vless(send(probe_port, target, "fixture.ru"));
        let mut denied = send(receiver.port, target, "blocked.test");
        denied
            .set_read_timeout(Some(Duration::from_millis(700)))
            .unwrap();
        let mut byte = [0];
        assert!(!matches!(denied.read(&mut byte),Ok(n) if n>0));
        assert!(direct.accept().is_err());
    }
}
