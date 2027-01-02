//! Windows VPN controller. All blocking operations run on the controller
//! thread. Only this process holds the session lock and both control pipes.
use crate::{
    engine::Engine,
    routing::{self, Mode, Plan},
    vpn::{Profile, Routing},
};
use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener},
    os::windows::{
        io::{FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    ptr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    NetworkManagement::{
        IpHelper::{FreeMibTable, GetBestInterface, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2},
        Ndis::IfOperStatusUp,
    },
    System::Threading::{CREATE_NO_WINDOW, CreateMutexW},
};
#[path = "tunnel_startup.rs"]
mod startup;
#[path = "vpn_diagnostic.rs"]
pub(crate) mod diagnostic;
use startup::Failure as StartupFailure;
pub(crate) use startup::Memory as StartupMemory;
#[path = "guard_policy.rs"]
pub(crate) mod guard_policy;
pub(crate) use guard_policy::{Snapshot as GuardSnapshot, UNREADABLE};
type Res<T> = Result<T, String>;
const ADMIN: &str = "Для VPN запустите тестовую версию от имени администратора.";
const GUARD: &str = "Не удалось проверить Kill Switch. Состояние блокировки неизвестно.";
const LOST: &str = "Соединение VPN прервано";
const BINDING: &str =
    "Не удалось привязать приложения к VPN. Проверьте драйвер и отключите другие VPN.";
const RELAY: &str = "Не удалось запустить фильтр приложений";
const TUN: &str = "Windows не подтвердила маршрут через адаптер VPN";
const APP: &str = "Нет файлов модуля VPN";
const ALIAS: &str = "Nespamfix Rust Lab";
const TEST_IP: [u8; 4] = [104, 16, 0, 1];

#[link(name = "shell32")]
unsafe extern "system" {
    fn IsUserAnAdmin() -> i32;
}
pub fn admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

fn exclusive() -> Res<OwnedHandle> {
    if !admin() {
        return Err(ADMIN.into());
    }
    let name: Vec<_> = "Global\\NespamfixRust402Vpn"
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        // Only existence matters. The last close releases this reservation
        // even on abnormal exit. No thread-affine mutex ownership.
        let raw = CreateMutexW(ptr::null(), 0, name.as_ptr());
        let err = GetLastError();
        if raw.is_null() {
            return Err("Нет доступа к сеансу VPN".into());
        }
        let h = OwnedHandle::from_raw_handle(raw);
        if err == ERROR_ALREADY_EXISTS {
            return Err("VPN уже запущен в другом окне".into());
        }
        Ok(h)
    }
}
/// Prevent a second window from connecting while Windows state is restored.
/// A leftover or unqueryable guard must be resolved through VPN recovery first.
pub(crate) fn reserve_for_restore() -> Res<OwnedHandle> {
    let permit = exclusive()?;
    if armed()? {
        return Err("Сначала завершите восстановление защиты VPN".into());
    }
    Ok(permit)
}
fn app() -> Res<PathBuf> {
    std::env::current_exe().map_err(|_| APP.into())
}
fn binary(name: &str) -> Res<PathBuf> {
    Ok(app()?.with_file_name("Vpn").join(name))
}
fn helper(name: &str) -> Res<Command> {
    let file = binary(name)?;
    let mut c = Command::new(&file);
    c.current_dir(file.parent().ok_or(APP)?)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(c)
}
fn guard() -> Res<Command> {
    let mut c = helper("Rust402Guard.exe")?;
    let out = c.arg("identity").output().map_err(|_| GUARD)?;
    if !out.status.success() || String::from_utf8_lossy(&out.stdout).trim() != "Rust402-c58263ce" {
        return Err(GUARD.into());
    }
    helper("Rust402Guard.exe")
}
pub fn armed() -> Res<bool> {
    if !admin() {
        return Err(ADMIN.into());
    }
    match guard()?.arg("status").status().map_err(|_| GUARD)?.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        _ => Err(GUARD.into()),
    }
}
fn change_guard(action: &str, plan: Option<&Plan>) -> Res<()> {
    guard_paths(
        action,
        plan,
        &[],
        &crate::updates::xray::system_executable()?,
    )
}
fn guard_paths(
    action: &str,
    plan: Option<&Plan>,
    paths: &[String],
    exe: &std::path::Path,
) -> Res<()> {
    let mut c = guard()?;
    c.arg(action);
    if let Some(p) = plan {
        c.arg("only").arg(exe).arg(app()?).args(&p.applications);
        for path in paths {
            c.arg("--path").arg(path);
        }
    }
    if !c.status().map_err(|_| GUARD)?.success() || armed()? != plan.is_some() {
        return Err("Не удалось изменить правила Kill Switch".into());
    }
    Ok(())
}
#[cfg(test)]
pub fn release() -> Res<()> {
    let _lock = exclusive()?;
    change_guard("release", None)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerKind {
    Guard,
    Relay,
    Binding,
}
impl WorkerKind {
    fn error(self) -> &'static str {
        match self {
            Self::Guard => GUARD,
            Self::Relay => RELAY,
            Self::Binding => BINDING,
        }
    }
}
struct Worker {
    child: Child,
    kind: WorkerKind,
}
impl Worker {
    fn spawn(mut c: Command, kind: WorkerKind, input: Option<String>) -> Res<Self> {
        let (ready, seconds) = match kind {
            WorkerKind::Binding => ("READY-SELECTED", 40),
            WorkerKind::Guard | WorkerKind::Relay => ("OK", 14),
        };
        let child = c.stdin(Stdio::piped()).spawn().map_err(|_| kind.error())?;
        let mut w = Self { child, kind };
        w.exchange(input, ready, seconds)?;
        Ok(w)
    }
    fn exchange(&mut self, input: Option<String>, expected: &str, seconds: u64) -> Res<()> {
        let err = self.kind.error();
        let mut pipe = self.child.stdin.take().ok_or(err)?;
        let out = self.child.stdout.take().ok_or(err)?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            if let Some(msg) = input {
                if pipe.write_all(msg.as_bytes()).is_err() {
                    return;
                }
            }
            let mut answer = String::new();
            let mut reader = BufReader::new(out);
            if reader.read_line(&mut answer).is_ok() {
                let _ = tx.send((answer, pipe, reader.into_inner()));
            }
        });
        let (answer, pipe, out) = rx
            .recv_timeout(Duration::from_secs(seconds))
            .map_err(|_| err)?;
        if answer.trim() != expected {
            return Err(match answer.trim() {
                "BUSY" => "Фильтр уже используется другим сеансом",
                "PACKAGE" => "Проверьте файлы ProxyBridge версии 402",
                "PORTS" => "Порты фильтра 34010 или 34011 заняты",
                "FIREWALL" | "RULE_CONFLICT" => "Не удалось настроить правила брандмауэра",
                "START" => "Windows не запустила ProxyBridge",
                _ => err,
            }
            .into());
        }
        self.child.stdin = Some(pipe);
        self.child.stdout = Some(out);
        Ok(())
    }
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let until = Instant::now()
            + Duration::from_secs(if self.kind == WorkerKind::Binding {
                25
            } else {
                4
            });
        while self.alive() && Instant::now() < until {
            thread::sleep(Duration::from_millis(40))
        }
        if self.alive() {
            let _ = self.child.kill();
        }
        let clean = self.child.wait().is_ok_and(|s| s.success());
        if self.kind == WorkerKind::Relay && !clean {
            if let Ok(mut c) = helper("Rust402Relay.exe") {
                if let Ok(mut child) = c.stdin(Stdio::piped()).spawn() {
                    if let Some(mut pipe) = child.stdin.take() {
                        let _ = pipe.write_all(b"cleanup\n");
                    }
                    let _ = child.wait();
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Uplink {
    index: u32,
    v4: Ipv4Addr,
    v6: Option<Ipv6Addr>,
}
impl Uplink {
    fn read() -> Res<Self> {
        let output = guard()?.arg("uplink").output().map_err(|_| TUN)?;
        if !output.status.success() {
            return Err("Нет основного подключения IPv4".into());
        }
        Self::parse(&String::from_utf8_lossy(&output.stdout))
    }
    fn parse(text: &str) -> Res<Self> {
        let mut parts = text.split_ascii_whitespace();
        let index = parts.next().ok_or(TUN)?.parse::<u32>().map_err(|_| TUN)?;
        let v4 = parts
            .next()
            .ok_or(TUN)?
            .parse::<Ipv4Addr>()
            .map_err(|_| TUN)?;
        let v6 = parts
            .next()
            .map(str::parse::<Ipv6Addr>)
            .transpose()
            .map_err(|_| TUN)?;
        if index == 0
            || parts.next().is_some()
            || v4.is_loopback()
            || v4.is_unspecified()
            || v6
                .is_some_and(|a| a.is_loopback() || a.is_unspecified() || a.is_unicast_link_local())
        {
            return Err(TUN.into());
        }
        Ok(Self { index, v4, v6 })
    }
}
/// The standalone latency worker needs the same physical adapter for both
/// bootstrap DNS and the remote endpoint if this client has a tunnel open.
pub(crate) fn probe_uplink(active: bool) -> Res<Option<String>> {
    if !active && adapter()?.is_none() {
        return Ok(None);
    }
    let i = Uplink::read()?.index;
    crate::traffic::uplinks()
        .into_iter()
        .find(|(index, name)| *index == i && !name.is_empty())
        .map(|(_, name)| Some(name))
        .ok_or_else(|| "Не удалось определить основной адаптер для проверки".into())
}
struct Binding {
    worker: Worker,
    physical: Uplink,
    roots: Vec<String>,
}
impl Binding {
    fn start(physical: Uplink, roots: Vec<String>, children: &[String]) -> Res<Self> {
        let mut cmd = helper("Rust402Binding.exe")?;
        cmd.args(["-selected", "-internet4", &physical.v4.to_string()]);
        if let Some(v6) = physical.v6 {
            cmd.args(["-internet6", &v6.to_string()]);
        }
        cmd.arg("--").args(&roots).args(children);
        let worker = Worker::spawn(cmd, WorkerKind::Binding, None)?;
        Ok(Self {
            worker,
            physical,
            roots,
        })
    }
    fn update(&mut self, roots: Vec<String>, children: &[String]) -> Res<()> {
        let paths: Vec<_> = roots.iter().chain(children).collect();
        let json = serde_json::to_string(&paths).map_err(|_| BINDING)?;
        self.worker
            .exchange(Some(format!("{json}\n")), "UPDATED", 8)?;
        self.roots = roots;
        Ok(())
    }
}
pub(crate) fn protected_roots(plan: &Plan) -> Res<Vec<String>> {
    let roots = crate::processes::selected_images(&plan.applications, &plan.protected_paths)?;
    for name in &plan.applications {
        if !roots.iter().any(|p| {
            crate::processes::local_image(p)
                .is_some_and(|n| n.to_lowercase() == name.to_lowercase())
        }) {
            return Err(format!(
                "Не найден {name}. Запустите приложение или добавьте полный путь к EXE."
            ));
        }
    }
    Ok(roots)
}

fn adapter() -> Res<Option<u32>> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return Err(TUN.into());
        }
        // GetIfTable2 allocates NumEntries rows in a flexible array.
        let rows = std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        let mut found = Ok(None);
        for row in rows.iter().filter(|r| r.OperStatus == IfOperStatusUp) {
            let name = String::from_utf16_lossy(
                &row.Alias[..row
                    .Alias
                    .iter()
                    .position(|v| *v == 0)
                    .unwrap_or(row.Alias.len())],
            );
            if name == ALIAS {
                found = Ok(Some(row.InterfaceIndex))
            } else if name.to_ascii_lowercase().contains("nespamfix") {
                found = Err("Сначала отключите другой VPN Nespamfix".into());
                break;
            }
        }
        FreeMibTable(table.cast());
        found
    }
}
fn best(ip: [u8; 4]) -> Option<u32> {
    let mut index = 0;
    (unsafe { GetBestInterface(u32::from_ne_bytes(ip), &mut index) } == 0).then_some(index)
}
fn route(ip: [u8; 4], physical: Option<u32>) -> Res<u32> {
    let end = Instant::now() + Duration::from_secs(16);
    let mut previous = None;
    while Instant::now() < end {
        let now = adapter()?.filter(|&i| match physical {
            Some(original) => i != original && best(ip) == Some(original),
            None => best(ip) == Some(i),
        });
        if let Some(i) = now {
            if previous == now {
                return Ok(i);
            }
        }
        previous = now;
        thread::sleep(Duration::from_millis(200));
    }
    Err(TUN.into())
}
fn verify_internet(port: u16, system: bool, details: &mut Vec<String>) -> Result<(), StartupFailure> {
    let curl = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or(APP)?
        .join("System32/curl.exe");
    let proxy = format!("socks5h://127.0.0.1:{port}");
    let checks = [
        ("Google", "www.gstatic.com", "/generate_204", 204),
        ("Cloudflare", "www.cloudflare.com", "/cdn-cgi/trace", 200),
    ];
    let mut through_core = || {
        let mut errors = Vec::new();
        for (site, host, path, code) in checks {
            let started = Instant::now();
            let result = Command::new(&curl)
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "-q",
                    "--noproxy",
                    "",
                    "--proxy",
                    &proxy,
                    "--silent",
                    "--show-error",
                    "--fail",
                    "--max-time",
                    "6",
                    "--output",
                    "NUL",
                    "--write-out",
                    "%{http_code}",
                    &format!("https://{host}{path}"),
                ])
                .output();
            let why = match result {
                Ok(o) if o.status.success() && o.stdout == code.to_string().as_bytes() => return true,
                Ok(o) => diagnostic::curl(o.status.code(), &o.stdout, &o.stderr),
                Err(e) => format!("не удалось запустить curl ({:?})", e.kind()),
            };
            errors.push(diagnostic::entry("SOCKS Xray", site, &why, started.elapsed()));
        }
        details.extend(errors);
        false
    };
    let mut windows_errors = Vec::new();
    let through_windows = || {
        let mut failures = 0;
        for (site, host, path, expected) in checks {
            let started = Instant::now();
            let (response, dns_failed) = crate::diagnostics::windows_probe(host, path);
            if response == Some(expected) {
                windows_errors.clear();
                return Ok(());
            }
            let why = match response {
                Some(code) => format!("HTTP {code}"),
                None if dns_failed => "ошибка DNS".into(),
                None => "нет ответа HTTPS".into(),
            };
            windows_errors.push(diagnostic::entry("Windows", site, &why, started.elapsed()));
            failures += usize::from(dns_failed);
        }
        if failures == checks.len() {
            return Err(StartupFailure::Dns);
        }
        Err(StartupFailure::Other(
            "Сеть Windows недоступна через VPN".into(),
        ))
    };
    if !system {
        return through_core().then_some(()).ok_or(StartupFailure::Proxy);
    }
    // Both checks must pass. A DNS retry is meaningful only if the independent
    // loopback probe reached the remote service through the same Xray.
    let result = thread::scope(|scope| {
        let task = thread::Builder::new()
            .spawn_scoped(scope, through_windows)
            .map_err(|_| "Не удалось запустить проверку сети Windows")?;
        let answered = through_core();
        let reply = task
            .join()
            .map_err(|_| "Не удалось проверить сеть Windows")?;
        if !answered {
            return Err(StartupFailure::Proxy);
        }
        reply
    });
    details.extend(windows_errors);
    result
}
use crate::updates::xray::SystemCore;
struct Prepared {
    image: SystemCore,
    assets: PathBuf,
    plan: Plan,
    probe: TcpListener,
    relay: Option<TcpListener>,
    cfg: serde_json::Value,
}
fn reserve() -> Res<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "Нет свободного порта".into())
}
fn port(s: &TcpListener) -> Res<u16> {
    s.local_addr()
        .map(|a| a.port())
        .map_err(|_| "Нет локального порта".into())
}
impl Prepared {
    #[cfg(test)]
    fn new(plan: Plan, profile: &Profile, rules: Option<&Routing>) -> Res<Self> {
        Self::with_image(plan, profile, rules, SystemCore::verify()?, false)
    }
    fn with_image(
        plan: Plan,
        profile: &Profile,
        rules: Option<&Routing>,
        image: SystemCore,
        tcp_dns: bool,
    ) -> Res<Self> {
        let probe = reserve()?;
        let relay = plan.relay().then(reserve).transpose()?;
        let cfg = plan.build_with_dns(
            profile,
            rules,
            port(&probe)?,
            relay.as_ref().map(port).transpose()?,
            tcp_dns,
        )?;
        Ok(Self {
            assets: crate::geo::prepare_for(rules, image.dir())?,
            image,
            plan,
            probe,
            relay,
            cfg,
        })
    }
}
fn relay_list(plan: &Plan, children: &[String]) -> Res<String> {
    let list = plan
        .applications
        .iter()
        .chain(children)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(";");
    if list.len() >= 24576 {
        return Err("Слишком много приложений для фильтра".into());
    }
    Ok(list)
}
pub struct Vpn {
    image: SystemCore,
    plan: Plan,
    tree: crate::processes::Tree,
    children: Vec<String>,
    live: Option<crate::live::Routes>,
    worker: Option<Worker>,
    binding: Option<Binding>,
    core: Engine,
    index: Option<u32>,
    ip: [u8; 4],
    guarded: bool,
    empty_layer: bool,
    last_check: Instant,
    _lock: OwnedHandle,
    verified_peer: Option<std::net::IpAddr>,
    tcp_dns: bool,
}
impl Vpn {
    fn open_session(
        plan: Plan,
        profile: &Profile,
        rules: Option<&Routing>,
        previous: Option<SystemCore>,
        lock: &OwnedHandle,
        memory: &mut StartupMemory,
    ) -> Res<Self> {
        let exe = match &previous {
            Some(core) => core.exe().to_owned(),
            None => crate::updates::xray::system_executable()?,
        };
        // Closing the setup gap matters when subscription assets take time.
        // On retries leave any previous, more complete filter set intact
        // until the new transaction can be committed.
        let held = GuardSnapshot::read()?;
        if !held.accepts(&plan) {
            return Err(
                "Для смены списка сначала проверьте приложения и снимите предыдущую блокировку."
                    .into(),
            );
        }
        if plan.guarded() && !held.held() {
            if plan.applications.is_empty()
                || plan.applications.iter().any(|n| !routing::app_name(n))
            {
                return Err("Проверьте выбранные приложения".into());
            }
            let roots =
                crate::processes::selected_images(&plan.applications, &plan.protected_paths)?;
            let mut initial = crate::processes::family(&roots);
            crate::processes::keep(
                &mut initial,
                crate::processes::Tree::default().children(&plan.applications)?,
            );
            crate::processes::keep(&mut initial, plan.learned.clone());
            guard_paths("arm", Some(&plan), &initial, &exe)?;
        }
        let image = match previous {
            Some(core) => core,
            None => SystemCore::bind(&exe)?,
        };
        startup::open(plan, profile, rules, image, lock, held.held(), memory)
    }
    #[cfg(test)]
    fn open(prep: Prepared, ip: [u8; 4]) -> Res<Self> {
        Self::open_locked(prep, ip, exclusive()?).map_err(Into::into)
    }
    fn open_locked(prep: Prepared, ip: [u8; 4], lock: OwnedHandle) -> Result<Self, StartupFailure> {
        if adapter()?.is_some() {
            return Err("Тестовый адаптер VPN уже используется".into());
        }
        let Prepared {
            image,
            assets,
            plan,
            probe,
            relay,
            mut cfg,
        } = prep;
        let guarded = plan.guarded();
        if armed()? && !guarded {
            return Err("Сначала снимите блокировку Kill Switch".into());
        }
        let protected = if guarded {
            Some((Uplink::read()?, protected_roots(&plan)?))
        } else {
            None
        };
        let mut tree = crate::processes::Tree::default();
        let mut children = if guarded || plan.relay() {
            tree.children(&plan.applications)?
        } else {
            vec![]
        };
        if let Some((_, roots)) = &protected {
            crate::processes::keep(&mut children, crate::processes::family(roots));
            crate::processes::keep(&mut children, plan.learned.clone());
        }
        let live = if guarded {
            let live = crate::live::Routes::create(&mut cfg, &assets, &image)?;
            cfg["routing"] = live.table(&plan, &children);
            Some(live)
        } else {
            None
        };
        routing::validate_with(&cfg, &assets, &image)?;
        let mut s = Self {
            image,
            plan: plan.clone(),
            tree,
            children,
            live,
            worker: None,
            binding: None,
            core: Engine::default(),
            index: None,
            guarded,
            ip,
            empty_layer: false,
            last_check: Instant::now(),
            _lock: lock,
            tcp_dns: false,
            verified_peer: None,
        };
        let relay_port = relay.as_ref().map(port).transpose()?;
        if guarded {
            guard_paths("arm", Some(&plan), &s.children, s.image.exe())?;
        } else if relay_port.is_none() {
            change_guard("disarm", None)?;
            s.empty_layer = true;
        }
        drop(relay);
        s.core.launch_from(
            s.image.dir(),
            probe,
            cfg,
            Duration::from_secs(25),
            s.live.as_ref().map(|l| l.dir.as_path()),
            &assets,
        )?;
        if let Some(p) = relay_port {
            let scope = if plan.mode == Mode::OnlySelected {
                "only"
            } else {
                "except"
            };
            let input = format!("start\n{scope}\n{p}\n{}\n", relay_list(&plan, &s.children)?);
            let name = "Rust402Relay.exe";
            #[cfg(test)]
            let name = if plan.mode == Mode::ExceptSelected {
                "Rust402RelayScoped.exe"
            } else {
                name
            };
            let mut worker = helper(name)?;
            worker.env("NESPAMFIX_RELAY_SLOT", crate::updates::runtime::slot()?);
            worker.env_remove("NESPAMFIX_RELAY_PROFILE").env_remove("NESPAMFIX_CLASSIC_TG");
            if let Some(root) = crate::classic::root() {
                let id = root.parent().and_then(|p| p.file_name()).ok_or(APP)?;
                worker.env("NESPAMFIX_RELAY_PROFILE", id);
                if crate::tg::classic_listener() {
                    worker.env("NESPAMFIX_CLASSIC_TG", "1");
                }
            }
            s.worker = Some(Worker::spawn(worker, WorkerKind::Relay, Some(input))?);
        } else {
            let index = route(ip, protected.as_ref().map(|(up, _)| up.index)).map_err(|why| {
                if why == TUN {
                    StartupFailure::Tun(why)
                } else {
                    StartupFailure::Other(why)
                }
            })?;
            let mut cmd = guard()?;
            let pid = s.core.pid().ok_or(LOST)?.to_string();
            if let Some((up, roots)) = protected {
                let families = if up.v6.is_some() { "46" } else { "4" };
                s.binding = Some(Binding::start(up, roots, &s.children)?);
                cmd.args(["permit-selected", &index.to_string(), &pid, families]);
            } else {
                cmd.args(["permit", &index.to_string(), &pid]);
            }
            s.worker = Some(Worker::spawn(cmd, WorkerKind::Guard, None)?);
            s.index = Some(index);
        }
        s.check()?;
        Ok(s)
    }
    fn update_children(&mut self) -> Res<()> {
        if !self.guarded && !self.plan.relay() {
            return Ok(());
        }
        let mut current = self.tree.children(&self.plan.applications)?;
        let mut roots = vec![];
        if let Some(binding) = &self.binding {
            // Keep the original paths while the app is closed and pick up
            // additional running copies after an update or a restart.
            roots = crate::processes::selected_images(&self.plan.applications, &binding.roots)?;
            if roots != binding.roots
                && self.plan.applications.iter().any(|name| {
                    !roots.iter().any(|p| {
                        crate::processes::local_image(p)
                            .is_some_and(|n| n.to_lowercase() == name.to_lowercase())
                    })
                })
            {
                return Err(BINDING.into());
            }
            crate::processes::keep(&mut current, self.children.clone());
            if roots != binding.roots {
                crate::processes::keep(&mut current, crate::processes::family(&roots));
            }
            if current == self.children && roots == binding.roots {
                return Ok(());
            }
        } else if current == self.children {
            return Ok(());
        }
        if let Some(live) = &self.live {
            // Extend the deny list before refreshing live routes or bindings.
            // Never drop an already discovered path during this session.
            guard_paths("arm", Some(&self.plan), &current, self.image.exe())?;
            self.plan.learned = current.clone();
            live.update(&self.plan, &current)?;
            self.binding
                .as_mut()
                .ok_or(BINDING)?
                .update(roots, &current)?;
        } else {
            let text = relay_list(&self.plan, &current)?;
            self.worker
                .as_mut()
                .ok_or(RELAY)?
                .exchange(Some(format!("{text}\n")), "UPDATED", 5)?;
        }
        self.children = current;
        Ok(())
    }
    pub fn check(&mut self) -> Res<()> {
        if self.core.port().is_none() || !self.worker.as_mut().is_some_and(Worker::alive) {
            return Err(LOST.into());
        }
        if let Some(index) = self.index {
            if let Some(binding) = self.binding.as_mut() {
                if !binding.worker.alive()
                    || adapter()? != Some(index)
                    || best(self.ip) != Some(binding.physical.index)
                {
                    return Err(BINDING.into());
                }
            } else if self.guarded || best(self.ip) != Some(index) {
                return Err(TUN.into());
            }
        }
        self.update_children()?;
        if self.guarded && self.last_check.elapsed() >= Duration::from_secs(8) {
            self.last_check = Instant::now();
            if Uplink::read()? != self.binding.as_ref().ok_or(BINDING)?.physical {
                return Err("Изменилось сетевое подключение".into());
            }
            if !armed()? {
                return Err("Блокировка Kill Switch снята вне приложения".into());
            }
        }
        Ok(())
    }
}
impl Drop for Vpn {
    fn drop(&mut self) {
        // Revoke the temporary allow before closing Xray. Never remove the
        // persistent block on disconnect, failed startup, or controller exit.
        self.worker.take();
        self.binding.take();
        self.core.stop();
        if self.empty_layer && armed() == Ok(false) {
            let _ = change_guard("cleanup-empty", None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::split_traffic::core, vpn};
    use serde_json::json;
    use std::{
        io::Read,
        net::{SocketAddr, TcpStream},
        sync::Arc,
        sync::atomic::{AtomicBool, Ordering},
    };
    const SELECTED: &str = "Rust402Selected.exe";
    const OTHER: &str = "Rust402Other.exe";
    const TARGET: [u8; 4] = [198, 51, 100, 10];
    const UUID: &str = "00000000-0000-4000-8000-000000000001";
    include!("vm_apps.rs");
    fn guest() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        assert_eq!(
            std::env::var("RUST402_VM_INTEGRATION").as_deref(),
            Ok("local-fixture")
        );
        assert!(admin())
    }
    #[test]
    fn verify_uplink_format() {
        assert_eq!(Uplink::parse("8 192.0.2.4  ").unwrap().v6, None);
        assert!(
            Uplink::parse("8 192.0.2.4 2001:db8::4")
                .unwrap()
                .v6
                .is_some()
        );
        for v in [
            "",
            "8 127.0.0.1",
            "0 192.0.2.4",
            "8 192.0.2.4 fe80::2",
            "8 192.0.2.4 ::1 bad",
        ] {
            assert!(Uplink::parse(v).is_err());
        }
    }
    #[test]
    fn separate_selections_survive_disabled_and_restart() {
        let mut p = Plan::default();
        p.select(Mode::OnlySelected);
        p.applications.push("chrome.exe".into());
        assert!(p.guarded() && !p.relay());
        p.select(Mode::All);
        assert!(!p.guarded() && !p.relay());
        p.select(Mode::ExceptSelected);
        assert!(p.applications.is_empty());
        p.applications.push("other.exe".into());
        assert!(p.relay() && !p.guarded());
        p.select(Mode::All);
        let mut p = Plan::from_settings(&json!({"routing":p}));
        p.select(Mode::OnlySelected);
        assert_eq!(p.applications, ["chrome.exe"]);
        p.kill_switch = false;
        assert!(p.relay() && !p.guarded());
        p.applications.clear();
        p.select(Mode::ExceptSelected);
        assert_eq!(p.applications, ["other.exe"]);
        p.select(Mode::OnlySelected);
        assert!(p.applications.is_empty());
        let old = Plan::from_settings(
            &json!({"routing":{"mode":"OnlySelected","applications":["chrome.exe"]}}),
        );
        assert!(old.guarded());
    }
    #[test]
    #[ignore = "guest child process"]
    fn request() {
        guest();
        let kind = std::env::var("RUST402_REQUEST").unwrap();
        if std::env::var_os("RUST402_CHILD").is_some() {
            let mut input = String::new();
            std::io::stdin().read_line(&mut input).unwrap();
            assert_eq!(input.trim(), "go");
        }
        if kind == "stun" {
            // Compare the same public endpoint from the protected and control
            // EXEs. Winsock may accept send_to even when WFP drops the packet.
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
            let peer = SocketAddr::from(([162, 159, 207, 0], 3478));
            socket
                .set_read_timeout(Some(Duration::from_millis(1300)))
                .unwrap();
            let mut answer = [0u8; 1024];
            let mut result = "no-reply";
            for attempt in 0..2u32 {
                let mut packet = [0u8; 20];
                packet[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
                packet[8..12].copy_from_slice(&std::process::id().to_be_bytes());
                let nonce =
                    std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), attempt);
                packet[12..].copy_from_slice(&nonce.to_be_bytes());
                if let Err(e) = socket.send_to(&packet, peer) {
                    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
                    break;
                }
                if let Ok((n, from)) = socket.recv_from(&mut answer) {
                    if n >= 20
                        && from == peer
                        && answer[..2] == [1, 1]
                        && answer[4..20] == packet[4..20]
                    {
                        result = "stun-ok";
                        break;
                    }
                }
            }
            println!("RESULT[{result}]");
            return;
        }
        if kind == "udp" {
            let client = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut buf = [0; 32];
            let got = match client.send_to(b"lab-request", (Ipv4Addr::from(TARGET), 5354)) {
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "denied",
                Err(_) => "error",
                Ok(_) => match client.recv_from(&mut buf) {
                    Ok((n, _)) if &buf[..n] == b"lab-response" => "udp-proxy",
                    _ => "timeout",
                },
            };
            println!("RESULT[{got}]");
            return;
        }
        let egress = kind == "egress";
        let dest: SocketAddr = if egress {
            ([1, 1, 1, 1], 443).into()
        } else {
            (TARGET, 80).into()
        };
        let result = match TcpStream::connect_timeout(&dest, Duration::from_secs(3)) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "denied",
            Err(_) => "unreachable",
            Ok(_) if egress => "connected",
            Ok(mut s) => {
                s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
                write!(
                    s,
                    "GET / HTTP/1.1\r\nHost: {kind}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                let mut buf = [0; 12];
                let _ = s.read_exact(&mut buf);
                if buf.starts_with(b"HTTP/1.") && buf.ends_with(b" 403") {
                    "proxy"
                } else if &buf == b"HTTP/1.1 200" {
                    "direct"
                } else {
                    "closed"
                }
            }
        };
        println!("RESULT[{result}]");
    }
    #[test]
    #[ignore = "guest child process"]
    fn launcher() {
        guest();
        let code = Command::new(app().unwrap().with_file_name("Rust402Helper.exe"))
            .args([
                "--ignored",
                "--exact",
                "tunnel::tests::request",
                "--nocapture",
            ])
            .env("RUST402_REQUEST", "other.test")
            .env("RUST402_CHILD", "1")
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .unwrap();
        assert!(code.success())
    }
    fn check_live_child(s: &mut Vpn) {
        let mut parent = Command::new(app().unwrap().with_file_name(SELECTED))
            .args([
                "--ignored",
                "--exact",
                "tunnel::tests::launcher",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && s.children.is_empty() {
            thread::sleep(Duration::from_millis(100));
            s.check().unwrap();
        }
        assert!(
            s.children
                .iter()
                .any(|name| name.ends_with("Rust402Helper.exe")),
            "did not see the child"
        );
        parent.stdin.take().unwrap().write_all(b"go\n").unwrap();
        let out = parent.wait_with_output().unwrap();
        let reply = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && reply.contains("RESULT[proxy]"),
            "child route: {reply}"
        );
        s.check().unwrap();
        if s.guarded {
            assert!(s.children.iter().any(|p| p.ends_with("Rust402Helper.exe")));
            println!("live child update -> proxy, path protected until release");
        } else {
            assert!(s.children.is_empty(), "stale child route");
            println!("live child update -> proxy, removed on exit")
        }
    }
    fn probe(exe: &str, domain: &str, want: &str) {
        let run = Command::new(app().unwrap().with_file_name(exe))
            .args([
                "--ignored",
                "--exact",
                "tunnel::tests::request",
                "--nocapture",
            ])
            .env("RUST402_REQUEST", domain)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        let got = String::from_utf8_lossy(&run.stdout);
        println!(
            "{exe} {domain} -> {}",
            got.split("RESULT[")
                .nth(1)
                .unwrap_or("unknown")
                .split(']')
                .next()
                .unwrap()
        );
        assert!(
            run.status.success() && got.contains(&format!("RESULT[{want}]")),
            "unexpected route for {exe} {domain}, expected {want}: {got}"
        );
    }
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = release();
        }
    }
    fn preflight() -> Cleanup {
        guest();
        assert_eq!(armed(), Ok(false));
        assert_eq!(adapter(), Ok(None));
        assert_ne!(best(TARGET), None);
        Cleanup
    }
    #[test]
    #[ignore = "interactive VMware only"]
    fn gui_server() {
        guest();
        let base = crate::store::root();
        assert_eq!(base.parent().unwrap(), app().unwrap().parent().unwrap());
        assert!(base.with_file_name("smoke.ps1").exists());
        std::fs::create_dir(&base).unwrap();
        let socket = reserve().unwrap();
        let n = port(&socket).unwrap();
        let _server = core(
            json!({
                "log":{"loglevel":"none"},"inbounds":[{"listen":"127.0.0.1","port":n,"protocol":"vless","settings":{"clients":[{"id":UUID}],"decryption":"none"}}],
                "outbounds":[{"tag":"blocked","protocol":"blackhole"},{"tag":"direct","protocol":"freedom"}],
                "routing":{"domainStrategy":"AsIs","rules":[{"type":"field","domain":["full:www.gstatic.com","full:www.cloudflare.com"],"port":"443","outboundTag":"direct"}]}
            }),
            socket,
        );
        let mut a =
            crate::store::Account::import(format!("vless://{UUID}@127.0.0.1:{n}#Lab%20402"))
                .unwrap();
        a.sub.routing=vpn::parse_routing(r#"{"Name":"Lab 402","DomainStrategy":"AsIs","GlobalProxy":true,"DirectSites":["regexp:\\.ru$"]}"#).unwrap();
        a.save().unwrap();
        let guarded = std::env::var("RUST402_GUI_GUARDED").as_deref() == Ok("1");
        let settings = json!({"routing":plan(Mode::OnlySelected,guarded),"enableVpn":true,"useRouting":true,"enableTgWsProxy":true,"enableZapret":true,"newYearAtmosphere":false});
        crate::store::save(
            &base.join("settings.json"),
            &serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(240);
        while Instant::now() < deadline && !base.join("done").exists() {
            thread::sleep(Duration::from_millis(150))
        }
    }
    fn plan(mode: Mode, kill_switch: bool) -> Plan {
        Plan {
            mode,
            kill_switch,
            applications: vec![SELECTED.into()],
            protected_paths: vec![
                app()
                    .unwrap()
                    .with_file_name(SELECTED)
                    .to_string_lossy()
                    .into_owned(),
            ],
            ..Default::default()
        }
    }
    #[test]
    #[ignore = "only in disposable VMware guest"]
    fn vm_guard() {
        let _cleanup = preflight();
        probe(SELECTED, "egress", "connected");
        change_guard("arm", Some(&plan(Mode::OnlySelected, true))).unwrap();
        assert_eq!(armed(), Ok(true));
        probe(SELECTED, "egress", "denied");
        probe(OTHER, "egress", "connected");
        release().unwrap();
        probe(SELECTED, "egress", "connected");
    }
    #[test]
    #[ignore = "explicit short full-route VMware test only"]
    fn vm_default_tun() {
        let _cleanup = preflight();
        assert_eq!(
            std::env::var("RUST402_FULL_ROUTE").as_deref(),
            Ok("vm-lan-8")
        );
        let before = best(TEST_IP);
        assert_eq!(before, Some(8));
        assert_eq!(best([192, 168, 1, 65]), before);
        // The local server answers the HTTP marker itself and only forwards
        // DNS to this VM's pre-existing resolver. No user account is loaded.
        let endpoint = reserve().unwrap();
        let upstream_port = port(&endpoint).unwrap();
        let _server = core(
            json!({
                "log":{"loglevel":"none"},"inbounds":[{"listen":"127.0.0.1","port":upstream_port,"protocol":"vless","settings":{"clients":[{"id":UUID}],"decryption":"none"}}],
                "outbounds":[{"protocol":"blackhole","tag":"marker","settings":{"response":{"type":"http"}}},
                    {"protocol":"freedom","tag":"resolver","settings":{"redirect":"192.168.1.1:53"}}],
                "routing":{"domainStrategy":"AsIs","rules":[{"type":"field","port":"53","outboundTag":"resolver"}]}
            }),
            endpoint,
        );
        let profile = vpn::parse(&format!("vless://{UUID}@127.0.0.1:{upstream_port}"))
            .unwrap()
            .remove(0);
        let p = plan(Mode::All, false);
        let prep = Prepared::new(p, &profile, None).unwrap();
        assert_eq!(
            prep.cfg["inbounds"][1]["settings"]["autoSystemRoutingTable"],
            json!(["0.0.0.0/0", "::/0"])
        );
        // Use the unmodified production routing table, DNS and WFP settings.
        let mut s = Vpn::open(prep, TEST_IP).unwrap();
        let index = s.index.unwrap();
        println!("TUN up on index {index}");
        assert_ne!(before, Some(index));
        assert_eq!(best([142, 250, 0, 1]), Some(index));
        assert_eq!(best([1, 1, 1, 1]), Some(index));
        assert_eq!(best([192, 168, 1, 65]), before);
        probe(SELECTED, "other.test", "proxy");
        probe(OTHER, "other.test", "proxy");
        s.check().unwrap();
        s.core.stop();
        assert!(s.check().is_err());
        drop(s);
        let deadline = Instant::now() + Duration::from_secs(8);
        while (best(TEST_IP) != before || adapter().unwrap().is_some()) && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(100))
        }
        assert_eq!(best(TEST_IP), before);
        assert_eq!(adapter(), Ok(None));
        assert_eq!(armed(), Ok(false));
        probe(OTHER, "egress", "connected");
        println!("physical route restored");
    }
    // Windows reports this same legacy IPv6 placeholder trio on loopback and
    // newly created interfaces without custom resolvers. Exclude only the
    // lab adapter's exact placeholder list, never a DNS change on the uplink.
    fn physical_dns() -> Vec<u8> {
        guest();
        let ps = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let o=Command::new(ps).creation_flags(CREATE_NO_WINDOW).args(["-NoProfile","-NonInteractive","-Command",
            "$ErrorActionPreference='Stop'; Get-DnsClientServerAddress | Where-Object { $_.ServerAddresses -and !($_.InterfaceAlias -eq 'Nespamfix Rust Lab' -and $_.AddressFamily -eq 23 -and ($_.ServerAddresses -join ',') -eq 'fec0:0:0:ffff::1,fec0:0:0:ffff::2,fec0:0:0:ffff::3') } | Sort-Object InterfaceIndex,AddressFamily | ForEach-Object { $_.InterfaceIndex; $_.AddressFamily; $_.ServerAddresses }"
        ]).output().unwrap();
        assert!(o.status.success() && !o.stdout.is_empty());
        o.stdout
    }
    fn exercise(p: Plan, lose_binding: bool) {
        let _cleanup = preflight();
        let only = p.mode == Mode::OnlySelected;
        let guarded = p.guarded();
        let dns = guarded.then(physical_dns);
        if guarded {
            actual_apps("before");
            probe(SELECTED, "stun", "stun-ok");
        }
        let relay = p.relay();
        let endpoint = reserve().unwrap();
        let upstream_port = port(&endpoint).unwrap();
        let echo = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let echo_dest = echo.local_addr().unwrap();
        // Xray blocks private destinations for inbound VLESS. The synthetic
        // server may reach only our loopback UDP responder on its ephemeral port.
        echo.set_read_timeout(Some(Duration::from_secs(45)))
            .unwrap();
        if guarded {
            thread::spawn(move || {
                let mut buf = [0; 32];
                if let Ok((n, peer)) = echo.recv_from(&mut buf) {
                    if &buf[..n] == b"lab-request" {
                        println!(
                            "UDP marker received at server, reply {:?}",
                            echo.send_to(b"lab-response", peer)
                        );
                    }
                }
            });
        }
        let _server = core(
            json!({
                "log":{"loglevel":"none"},"inbounds":[{"listen":"127.0.0.1","port":upstream_port,"protocol":"vless","settings":{"clients":[{"id":UUID}],"decryption":"none"}}],
                "outbounds":[{"protocol":"blackhole","tag":"marker","settings":{"response":{"type":"http"}}},
                    {"protocol":"freedom","tag":"echo","settings":{"redirect":echo_dest.to_string(),"finalRules":[{"action":"allow","network":"udp","ip":["127.0.0.1/32"],"port":echo_dest.port()}]}}],
                "routing":{"domainStrategy":"AsIs","rules":[{"type":"field","network":"udp","port":"5354","outboundTag":"echo"}]}
            }),
            endpoint,
        );
        let direct = reserve().unwrap();
        let dest = port(&direct).unwrap();
        direct.set_nonblocking(true).unwrap();
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let responder = thread::spawn(move || {
            while flag.load(Ordering::Relaxed) {
                if let Ok((mut c, _)) = direct.accept() {
                    c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let _ = c.read(&mut [0; 512]);
                    let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                } else {
                    thread::sleep(Duration::from_millis(20))
                }
            }
        });
        let profile = vpn::parse(&format!("vless://{UUID}@127.0.0.1:{upstream_port}"))
            .unwrap()
            .remove(0);
        let sub=vpn::parse_routing(r#"{"DomainStrategy":"AsIs","GlobalProxy":true,"DirectSites":["regexp:\\.ru$"],"BlockSites":["blocked.test"]}"#).unwrap();
        let mut sub = sub;
        if relay && only && std::env::var("RUST409_GEO_TEST").as_deref() == Ok("local-cache") {
            crate::geo::vm_fixture(sub.as_mut().unwrap());
        }
        let mut prep = Prepared::new(p, &profile, sub.as_ref()).unwrap();
        // One documentation address only. Retain the guest default routes,
        // DNS and control channel. Both destinations are local fixtures.
        if !relay && !guarded {
            let opts = prep.cfg["inbounds"][1]["settings"].as_object_mut().unwrap();
            opts.remove("dns");
            opts.remove("autoSystemWfpBlockLeak");
            opts.insert("autoSystemRoutingTable".into(), json!(["198.51.100.10/32"]));
        }
        prep.cfg["outbounds"][1]["settings"] = json!({"redirect":format!("127.0.0.1:{dest}")});
        let previous = best(TEST_IP);
        let mut s = Vpn::open(prep, TARGET).unwrap();
        assert_eq!(previous, best(TEST_IP));
        assert!(release().is_err(), "competing controller");
        assert_eq!(armed(), Ok(guarded));
        if guarded {
            actual_apps("tunnel up");
            assert!(dns.unwrap() == physical_dns(), "Windows resolvers changed");
            println!("DNS unchanged");
            assert_eq!(previous, best(TARGET));
            assert_eq!(previous, best([1, 1, 1, 1]));
            assert_ne!(s.index, previous);
            probe(OTHER, "egress", "connected");
        }
        if only {
            check_live_child(&mut s);
        }
        let via = if relay && !only { OTHER } else { SELECTED };
        probe(via, "other.test", "proxy");
        probe(via, "fixture.ru", if guarded { "proxy" } else { "direct" });
        probe(via, "blocked.test", "closed");
        if !relay && !guarded {
            probe(OTHER, "other.test", if only { "direct" } else { "proxy" });
        } else {
            probe(
                if only { OTHER } else { SELECTED },
                "other.test",
                "unreachable",
            );
        }
        if guarded {
            probe(SELECTED, "udp", "udp-proxy");
        }
        s.check().unwrap();
        if lose_binding {
            let w = &mut s.binding.as_mut().unwrap().worker;
            drop(w.child.stdin.take());
            assert!(w.child.wait().unwrap().success());
        } else {
            s.core.stop();
        }
        assert!(s.check().is_err());
        drop(s);
        if guarded {
            assert_eq!(armed(), Ok(true));
            probe(SELECTED, "stun", "no-reply");
            actual_apps("core lost");
            probe("Rust402Helper.exe", "egress", "denied");
            probe("Rust402Helper.exe", "stun", "no-reply");
            probe(OTHER, "stun", "stun-ok");
            probe(SELECTED, "egress", "denied");
            probe(OTHER, "egress", "connected");
            release().unwrap();
            probe(SELECTED, "egress", "connected");
            probe(SELECTED, "stun", "stun-ok");
        }
        alive.store(false, Ordering::Relaxed);
        responder.join().unwrap();
        assert_eq!(armed(), Ok(false));
        assert_eq!(best(TEST_IP), previous);
    }
    #[test]
    #[ignore = "only in disposable VMware guest"]
    fn vm_tun_selected() {
        exercise(plan(Mode::OnlySelected, true), false)
    }
    #[test]
    #[ignore = "only in disposable VMware guest"]
    fn vm_binding_failure() {
        exercise(plan(Mode::OnlySelected, true), true)
    }
    #[test]
    #[ignore = "only in disposable VMware guest"]
    fn vm_tun_all() {
        exercise(plan(Mode::All, false), false)
    }
    #[test]
    #[ignore = "only in disposable VMware guest"]
    fn vm_relay_except() {
        exercise(plan(Mode::ExceptSelected, false), false)
    }
    #[test]
    #[ignore = "only in disposable VMware guest"]
    fn vm_relay_selected() {
        exercise(plan(Mode::OnlySelected, false), false)
    }
}

#[cfg(not(test))]
pub fn elevate(target: &str) -> bool {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            parent: *mut std::ffi::c_void,
            verb: *const u16,
            file: *const u16,
            args: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    let Ok(path) = app() else { return false };
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    if !matches!(
        target,
        "--vpn-window"
            | "--zapret-window"
            | "--repair-window"
            | "--dns-window"
            | "--startup"
            | "--settings-window"
            | "--hosts-window"
            | "--home-window"
    ) {
        return false;
    }
    let args: Vec<_> = format!("{target} {}", std::process::id())
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            windows_sys::core::w!("runas"),
            file.as_ptr(),
            args.as_ptr(),
            ptr::null(),
            1,
        ) > 32
    }
}
#[cfg(not(test))]
pub fn wait_for_relaunch() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let mut args = std::env::args().skip(1);
    if !matches!(
        args.next().as_deref(),
        Some(
            "--vpn-window"
                | "--zapret-window"
                | "--repair-window"
                | "--dns-window"
                | "--startup"
                | "--settings-window"
                | "--hosts-window"
                | "--home-window"
                | "--updated"
        )
    ) {
        return;
    }
    let Some(pid) = args.next().and_then(|v| v.parse().ok()) else {
        return;
    };
    unsafe {
        let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !raw.is_null() {
            let old = OwnedHandle::from_raw_handle(raw);
            WaitForSingleObject(old.as_raw_handle(), 7000);
        }
    }
}

/// Keeps a frozen server and rule set for the lifetime of one user request.
/// Dropping the controller cancels retries, including a scheduled backoff.
#[cfg(not(test))]
pub enum Notice {
    Retry(String),
    Restored,
    Latency(Option<u128>),
}
#[cfg(not(test))]
pub struct Supervisor {
    lease: OwnedHandle,
    image: SystemCore,
    active: Option<Vpn>,
    plan: Plan,
    profile: Profile,
    rules: Option<Routing>,
    next: Instant,
    delay: u64,
    failures: u8,
    previous_tick: std::time::SystemTime,
    probe: Option<mpsc::Receiver<Result<u128, Vec<String>>>>,
}
#[cfg(not(test))]
impl Supervisor {
    /// Keep the native reservation even as the last dynamic allowance
    /// disappears. No other controller may enter between review and release.
    pub(crate) fn reserve_stop(session: Option<&Self>) -> Res<OwnedHandle> {
        if let Some(controller) = session {
            return controller.lease.try_clone().map_err(|_| GUARD.into());
        }
        exclusive()
    }
    /// The effective policy can differ from the draft currently open in Settings.
    pub fn review_plan(&self) -> Plan {
        let mut plan = self.plan.clone();
        if let Some(v) = &self.active {
            crate::processes::keep(&mut plan.learned, v.plan.learned.clone());
            crate::processes::keep(&mut plan.learned, v.children.clone());
            if let Some(b) = &v.binding {
                plan.protected_paths = b.roots.clone()
            }
        }
        plan
    }
    pub(crate) fn map_routes(&self)->Option<crate::traffic::Routes>{
        let active=self.active.as_ref()?;
        Some(active.core.routes()?.vpn(&active.plan,&active.children))
    }
    pub fn map_network(&self) -> crate::traffic::Network {
        use crate::traffic::Network;
        // Never resolve a profile hostname separately for the map.
        let pid = self.active.as_ref().and_then(|v| v.core.pid());
        let addr = self
            .profile
            .host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>();
        let confirmed = addr
            .ok()
            .or_else(|| self.active.as_ref().and_then(|v| v.verified_peer));
        match (pid, confirmed) {
            (Some(id), Some(ip)) => Network::Transport(id, ip.to_canonical(), self.profile.port),
            _ => Network::Unconfirmed,
        }
    }
    pub fn probe_port(&mut self, profile: &Profile) -> Option<u16> {
        if profile != &self.profile { return None; }
        self.speed_port()
    }
    pub fn speed_port(&mut self) -> Option<u16> {
        self.active.as_mut().and_then(|v| v.core.port())
    }
    pub fn using_tcp_dns(&self) -> bool {
        self.active.as_ref().is_some_and(|s| s.tcp_dns)
    }
    pub fn start(
        plan: Plan,
        profile: &Profile,
        rules: Option<&Routing>,
        memory: &mut StartupMemory,
    ) -> Res<Self> {
        let lease = exclusive()?;
        let active = Vpn::open_session(plan.clone(), profile, rules, None, &lease, memory)?;
        Ok(Self {
            lease,
            image: active.image.clone(),
            active: Some(active),
            plan,
            profile: profile.clone(),
            rules: rules.cloned(),
            next: Instant::now() + Duration::from_secs(5),
            delay: 5,
            failures: 0,
            previous_tick: std::time::SystemTime::now(),
            probe: None,
        })
    }
    fn retry(&mut self, reason: String) -> Notice {
        self.probe = None;
        if let Some(v) = self.active.take() {
            if v.guarded {
                crate::processes::keep(&mut self.plan.learned, v.children.clone());
                crate::processes::keep(&mut self.plan.learned, v.plan.learned.clone());
                if let Some(binding) = &v.binding {
                    self.plan.protected_paths = binding.roots.clone();
                }
            }
            drop(v);
        }
        let delay = self.delay;
        self.next = Instant::now() + Duration::from_secs(delay);
        self.delay = (delay * 2).min(60);
        Notice::Retry(format!(
            "{}. Повтор через {delay} с.",
            reason.trim_end_matches('.')
        ))
    }
    pub fn tick(&mut self, memory: &mut StartupMemory) -> Option<Notice> {
        let now = std::time::SystemTime::now();
        let resumed = now
            .duration_since(self.previous_tick)
            .is_ok_and(|d| d >= Duration::from_secs(30));
        self.previous_tick = now;
        if resumed {
            // A suspended machine can resume on another Wi-Fi network. Drop
            // stale probe results and compare the uplink immediately.
            self.probe = None;
            self.next = Instant::now();
            if let Some(binding) = self.active.as_ref().and_then(|v| v.binding.as_ref()) {
                if !Uplink::read().is_ok_and(|up| up == binding.physical) {
                    return Some(self.retry("Сеть после пробуждения изменилась".into()));
                }
            }
        }
        let Some(v) = self.active.as_mut() else {
            if Instant::now() < self.next {
                return None;
            }
            return Some(
                match Vpn::open_session(
                    self.plan.clone(),
                    &self.profile,
                    self.rules.as_ref(),
                    Some(self.image.clone()),
                    &self.lease,
                    memory,
                ) {
                    Ok(v) => {
                        self.active = Some(v);
                        self.failures = 0;
                        self.delay = 5;
                        self.next = Instant::now() + Duration::from_secs(5);
                        Notice::Restored
                    }
                    Err(e) => self.retry(e),
                },
            );
        };
        if let Err(e) = v.check() {
            return Some(self.retry(e));
        }
        if let Some(rx) = &self.probe {
            let answer = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err(vec!["VPN · проверка прервана".into()]),
                Ok(a) => a,
            };
            self.probe = None;
            self.next = Instant::now() + Duration::from_secs(5);
            if answer.is_err() {
                self.failures += 1
            } else {
                self.failures = 0
            }
            if self.failures >= 3 {
                if let Err(details) = answer { memory.diagnostics.extend(details); }
                return Some(self.retry("Сервер VPN не отвечает".into()));
            }
            return Some(Notice::Latency(answer.ok()));
        }
        if Instant::now() >= self.next {
            let Some(port) = v.core.port() else {
                return Some(self.retry(LOST.into()));
            };
            let (tx, rx) = mpsc::channel();
            self.probe = Some(rx);
            thread::spawn(move || {
                let started = Instant::now();
                let mut details = Vec::new();
                let ms = verify_internet(port, false, &mut details)
                    .map(|_| started.elapsed().as_millis())
                    .map_err(|_| details);
                let _ = tx.send(ms);
            });
        }
        None
    }
}
