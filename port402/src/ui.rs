use crate::ui_ids as ids;
#[path = "input.rs"]
mod input;
#[path = "app_icons.rs"]
mod app_icons;
use crate::{
    atlas,
    backup_panel::BackupPanel,
    diagnostics,
    engine::Engine,
    glass_motion::Face,
    hosts, mods, profile,
    store::{self, Account},
    traffic,
    ui_text::{
        ActionNotice, HomeServices, ServiceHealth, conflict_origin, dns_system_matches, release_caption,
        rich_hint,
    },
};
use gpui::{prelude::*, *};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
const BG: u32 = 0x161616;
const CARD: u32 = 0x1e1e1e;
const LINE: u32 = 0x313131;
const FG: u32 = 0xf4f4f5;
const TEXT: u32 = 0xa1a1aa;
const GRAY: u32 = 0x888888;
const GREEN: u32 = 0x22c55e;
const BLUE: u32 = 0x38bdf8;
type Art = std::collections::HashMap<&'static str, Arc<gpui::Image>>;
#[derive(Deserialize)]
struct Question {
    title: String,
    steps: Vec<String>,
    button: String,
    action: String,
}
#[derive(Deserialize)]
struct Section {
    title: String,
    keywords: Vec<String>,
    questions: Vec<Question>,
}
type Checks = Vec<(String, String, bool)>;
enum Event {
    VpnDiagnostic(String),
    AppIcons(app_icons::Batch),
    Extra(ExtraEvent),
    ScenarioPackages(u64,Result<updates::home::Plan,String>),
    ScenarioInstalled(u64,Result<Vec<updates::Release>,String>),
    ScenarioChecked(u64, Result<(), String>),
    ScenarioReady(u64),
    ScenarioClose(u64,Watch, Result<Vec<review::Row>,String>),
    ScenarioAction(u64,Result<String,String>),
    StepVerified(u64,StartStep,Result<scenario::approval::Checked,String>),
    StepOpened(u64,Result<Option<(String,std::process::Child)>,String>),
    Watched(Vec<crate::scenario::Watch>, Option<Vec<bool>>),
    VpnStopped(StopIntent),
    Reviewed(Result<review::Report, String>),
    ReviewComplete {confirmed:bool, keep:bool},
    Family(String, Result<Vec<review::Node>, String>),
    Preview(u64, Result<Vec<review::Row>, String>),
    Guard(Option<bool>),
    Vpn(bool, Option<bool>, bool, String),
    Recovery(Option<bool>, String),
    Health(Option<u128>),
    Status(((bool, bool, bool), diagnostics::Nearby), [bool; 3]),
    Connections(Vec<(String, usize, usize)>, Vec<String>),
    Port(Result<Option<u16>, String>),
    Telegram(Result<Option<u32>, String>, Option<u32>),
    TelegramAttached(Option<u32>,bool),
    Imported(Result<Account, String>),
    Refreshed(BatchRefresh),
    CheckProgress(usize, Option<(String, String, bool)>),
    ChecksDone(String, Box<diagnostics::overview::Overview>),
    Latency(u64, usize, usize, Result<Option<u128>, String>),
    Probed(u64, Result<(), String>),
    Validation(Result<(), String>),
}
enum Cmd {
    ProbeActive(Box<crate::vpn::Profile>, Sender<u16>),
    Speed(diagnostics::SpeedPath, crate::ui_text::MeterJob, bool),
    Vpn(Account, Plan, bool),
    Review(review::Request, Option<StopIntent>),
    HomeBarrier(u64),
    Connect(Account, bool, u16),
    Telegram(bool, bool, u16, bool, Option<u8>, std::net::Ipv4Addr),
    TrayTelegram(u32, bool),
    Stop,
}
#[derive(Clone, Copy, PartialEq, Debug, Hash)]
enum Page {
    Home,
    Mods,
    Faq,
    Diag,
    Checks,
    Monitor,
    Log,
    Files(usize),
    Editor,
    Mobile,
    AllMods,
    Category(usize),
}
#[derive(Clone, Copy, PartialEq, Debug, Hash)]
enum Side {
    Tool(Tool),
    Off,
    Services,
    Settings(usize),
    Routing,
    Review,
    VpnPreferences,
    Tunnel,
    Rules,
    ServerTools,
    Vpn,
    Zapret,
    Tg,
    Info,
}
#[derive(Default, Clone, Copy, PartialEq)]
enum Field {
    #[default]
    None,
    Faq,
    Settings,
    Dns(usize),
    Mod(usize),
    File,
    Content,
}
struct Ui {
    dialogs: [Option<WindowHandle<AuxUi>>; 6],
    tg_pid: Option<u32>,
    scene: Scene,
    extra: Extra,
    focus: FocusHandle,
    tray: Option<crate::tray::Tray>,
    tray_panel: TrayPanel,
    season: bool,
    connections: Vec<(String, usize, usize)>,
    running: Vec<String>,
    app_icons: app_icons::Cache,
    watching: Arc<std::sync::atomic::AtomicBool>,
    economy: Arc<AtomicBool>,
    art: Art,
    page: Page,
    side: Side,
    field: Field,
    marked: Option<std::ops::Range<usize>>,
    select_all: bool,
    search: String,
    faq: Vec<Section>,
    conf: Value,
    read_only_settings: bool,
    logs: Vec<String>,
    journal_status: crate::journal::Status,
    status: (bool, bool, bool),
    sample: traffic::Sample,
    rx: Receiver<Event>,
    tx: Sender<Event>,
    traffic: Receiver<traffic::Sample>,
    observer: traffic::Observer,
    commands: Sender<Cmd>,
    account: Option<Account>,
    refreshing: bool,
    refresh_check: Option<Instant>,
    attempts: std::collections::HashMap<String, Instant>,
    port: Option<u16>,
    vpn_active: bool,
    recovering: bool,
    guard: Option<bool>,
    vpn_message: String,
    clock: Option<Instant>,
    busy: bool,
    tg_busy: bool,
    tg_owned: bool,
    checks: Checks,
    check_total: usize,
    discord_udp: String,
    availability: Option<Box<diagnostics::overview::Overview>>,
    checking: bool,
    validating: bool,
    ping: Option<u128>,
    files: Vec<String>,
    kind: usize,
    name: String,
    content: String,
    info: String,
    selected: String,
    placing: bool,
    flash: Option<ActionNotice>,
    last_tick: u64,
    counts: [usize; 3],
}
impl Ui {
    fn new(cx: &mut Context<Self>,resume:updates::services::Resume) -> Self {
        let dir = store::root();
        let _ = fs::create_dir_all(&dir);
        crate::tg::recover_temp(&dir);
        let startup = crate::selection::decode_settings(fs::read(dir.join("settings.json")));
        let first_run = matches!(startup, Ok(None));
        // A fresh portable install gets the same inactive files as the WPF installer.
        // Never reinterpret a missing individual mod as a request to reinstall it.
        if first_run && !dir.join("Mods").try_exists().unwrap_or(true) {
            if let Err(e) =
                standard_mods::preview(&dir).and_then(|p| standard_mods::apply(&dir, &p, false))
            {
                eprintln!("Не удалось распаковать стандартные моды: {e}");
            }
        }
        let issue = startup.as_ref().err().copied();
        let mut conf = startup.ok().flatten().unwrap_or_else(profile::defaults);
        // Preserve the single mod selected in versions through 405 when switching to stock.
        for v2 in [false, true] {
            let names = active_strategies(&conf, v2);
            if !names.is_empty() {
                conf[strategy_mod_key(v2)] = json!(names)
            }
        }
        if conf.get("routing").is_none() {
            conf["routing"] = json!(Plan::initial());
        }
        let side = match std::env::args().nth(1).as_deref() {
            _ if crate::classic::action() == Some("--vpn") => Side::Vpn,
            Some("--vpn-window") => Side::Vpn,
            Some("--zapret-window") => Side::Zapret,
            Some("--repair-window") => Side::Tool(Tool::Repair),
            Some("--dns-window") => Side::Tool(Tool::Dns),
            Some("--settings-window") => Side::Settings(0),
            Some("--hosts-window") => Side::Tool(Tool::Hosts),
            _ if first_run => Side::Tool(Tool::Welcome),
            _ => Side::Off,
        };
        let mut scene = Scene::new(cx);
        // A direct launch (including the elevated relaunch) has no previous
        // frame. The first hit targets and the painted drawer must agree.
        scene.move_to(Side::Off, side, true);
        scene.welcome = Welcome::new(&conf, cx);
        if conf["followSystem"] == true {
            conf["light"] = json!(scene.welcome.system_light)
        }
        let (tx, rx) = mpsc::channel();
        let (commands, cmds) = mpsc::channel();
        let feed = tx.clone();
        let observer = traffic::Observer::default();
        let map = observer.clone();
        let owners = Owners::default();
        let resume=if issue.is_none() && !first_run && Plan::read_settings(&conf).is_ok() {resume} else {Default::default()};
        let restart_zap=resume.zap.then(||Choice::from(&conf));
        let telegram = proxy_worker(owners.clone(), feed.clone(), conf.clone(),resume.telegram);
        std::thread::spawn(move || {
            let mut session = Engine::default();
            let mut active = false;
            let mut vpn: Option<crate::tunnel::Supervisor> = None;
            let mut vpn_startup=crate::tunnel::StartupMemory::default();
            let mut reviews = review::Gate::default();
            let mut vpn_epoch = 1u64;
            let mut meter = diagnostics::SpeedTask::default();
            let _ = feed.send(Event::Guard(crate::tunnel::armed().ok()));
            let report = |connected: bool, confirmed: bool, message: String| {
                let state = crate::tunnel::armed();
                let text = match state {
                    Ok(true) if !connected => {
                        format!("{message}. Выбранные приложения заблокированы")
                    }
                    Err(ref e) => format!("{message}. {e}"),
                    _ => message,
                };
                let _ = feed.send(Event::Vpn(connected, state.ok(), confirmed, text));
            };
            loop {
                if let Some(tunnel) = &vpn {
                    map.attach(tunnel.map_network(),tunnel.map_routes());
                } else if active {
                    map.attach(traffic::Network::Unconfirmed,session.routes());
                } else {
                    map.set(traffic::Network::Idle);
                }
                let result = match cmds.recv_timeout(Duration::from_secs(1)) {
                    Ok(Cmd::Vpn(a, plan, include)) => {
                        meter.stop();
                        map.set(traffic::Network::Unconfirmed);
                        let outcome = if vpn.is_some() || session.port().is_some() {
                            Err("Соединение уже открыто".into())
                        } else {
                            crate::tunnel::Supervisor::start(
                                plan,
                                &a.sub.profiles[a.selected],
                                a.rules().filter(|_| include),
                                &mut vpn_startup,
                            )
                        };
                        for detail in vpn_startup.diagnostics.drain(..) {
                            let _ = feed.send(Event::VpnDiagnostic(detail));
                        }
                        match outcome {
                            Ok(v) => {
                                vpn_epoch = vpn_epoch.wrapping_add(1);
                                let message=if v.using_tcp_dns() {"VPN подключён · DNS через VPN по TCP"} else {"VPN подключён"};
                                vpn = Some(v);
                                report(true, true, message.into())
                            }
                            Err(e) => report(vpn.is_some(), false, e),
                        }
                        continue;
                    }
                    Ok(Cmd::HomeBarrier(epoch)) => {
                        if telegram.send(ProxyMessage::After(epoch)).is_err() {
                            let _ = feed.send(Event::Telegram(Err("TgWsProxy недоступен".into()), None));
                            let _ = feed.send(Event::ScenarioReady(epoch));
                        }
                        continue;
                    }
                    Ok(Cmd::Review(req, others)) => {
                        let keep = matches!(req.action,review::Action::Keep);
                        let plan = vpn.as_ref().map(|v| v.review_plan());
                        match reviews.check(plan.as_ref(), vpn_epoch, req) {
                            Ok(review::Decision::Show(r)) => {
                                let _ = feed.send(Event::Reviewed(Ok(r)));
                            }
                            Err(e) => {
                                let _ = feed.send(Event::Reviewed(Err(e)));
                            }
                            Ok(review::Decision::Stop { release }) => {
                                let active = vpn.is_some();
                                let _reservation = if release {
                                    match crate::tunnel::Supervisor::reserve_stop(vpn.as_ref()) {
                                        Ok(handle) => Some(handle),
                                        Err(e) => {
                                            let _ = feed.send(Event::Reviewed(Err(e)));
                                            continue;
                                        }
                                    }
                                } else {
                                    None
                                };
                                map.set(traffic::Network::Unconfirmed);
                                meter.stop();
                                drop(vpn.take());
                                let result = if release {
                                    reviews.release(plan.as_ref(), vpn_epoch)
                                } else {
                                    Ok(())
                                };
                                vpn_epoch = vpn_epoch.wrapping_add(1);
                                let confirmed = result.is_ok();
                                report(
                                    false,
                                    confirmed && !keep,
                                    result.err().unwrap_or_else(|| {
                                        if active {
                                            "VPN отключён".into()
                                        } else {
                                            "Блокировка снята".into()
                                        }
                                    }),
                                );
                                let _ = feed.send(Event::ReviewComplete{confirmed,keep});
                                if active
                                    && confirmed
                                    && let Some(stop) = others
                                {
                                    let _ = feed.send(Event::VpnStopped(stop));
                                }
                            }
                        }
                        continue;
                    }
                    Ok(Cmd::Connect(a, r, port)) => {
                        meter.stop();
                        map.set(traffic::Network::Unconfirmed);
                        session
                            .start_on(&a.sub.profiles[a.selected], a.rules().filter(|_| r),port)
                            .map(Some)
                    }
                    Ok(Cmd::TrayTelegram(expected, restart)) => {
                        if telegram
                            .send(ProxyMessage::Tray(expected, restart))
                            .is_err()
                        {
                            let _ = feed.send(Event::Telegram(Err("TgWsProxy недоступен".into()), None));
                        }
                        continue;
                    }
                    Ok(Cmd::Telegram(start, updates, port, no_secure, preset, bind)) => {
                        let options = start.then_some(ProxyOptions {
                            port,
                            updates,
                            no_secure,
                            preset,
                            bind,
                        });
                        if telegram.send(ProxyMessage::Set(options)).is_err() {
                            let _ = feed.send(Event::Telegram(Err("TgWsProxy недоступен".into()), None));
                        }
                        continue;
                    }
                    Ok(Cmd::ProbeActive(profile, reply)) => {
                        if let Some(port) = vpn.as_mut().and_then(|v| v.probe_port(&profile)) {
                            let _ = reply.send(port);
                        }
                        continue;
                    }
                    Ok(Cmd::Speed(path, job, automatic)) => {
                        let feed = feed.clone();
                        let proxy = path.checked_endpoint(
                            vpn.as_mut().map(|v| v.speed_port()),
                            session.port(),
                            automatic,
                            || crate::tunnel::armed().ok(),
                        );
                        meter.replace(job.clone(), move || {
                            let result = proxy.and_then(|proxy| {
                                diagnostics::speed(proxy, &job, |reading| {
                                    feed.send(Event::Extra(ExtraEvent::MeterProgress(job.clone(), reading))).is_ok()
                                }, |detail| {
                                    let _ = feed.send(Event::Extra(ExtraEvent::MeterDetail(job.clone(), path.label(), detail)));
                                })
                            });
                            let _ = feed.send(Event::Extra(ExtraEvent::Speed(job, result, path.label())));
                        });
                        continue;
                    }
                    Ok(Cmd::Stop) => {
                        meter.stop();
                        session.stop();
                        Ok(None)
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(_) => {
                        if let Some(notice) = vpn.as_mut().and_then(|v| v.tick(&mut vpn_startup)) {
                            use crate::tunnel::Notice;
                            for detail in vpn_startup.diagnostics.drain(..) {
                                let _ = feed.send(Event::VpnDiagnostic(detail));
                            }
                            if matches!(&notice, Notice::Retry(_) | Notice::Restored) {
                                meter.stop();
                                vpn_epoch = vpn_epoch.wrapping_add(1)
                            }
                            match notice {
                                Notice::Retry(reason) => {
                                    let _ = feed
                                        .send(Event::Recovery(crate::tunnel::armed().ok(), reason));
                                }
                                Notice::Restored => report(true, true, if vpn.as_ref().is_some_and(|v|v.using_tcp_dns()) {"VPN восстановлен · DNS через VPN по TCP".into()} else {"VPN восстановлен".into()}),
                                Notice::Latency(ms) => {
                                    let _ = feed.send(Event::Health(ms));
                                }
                            }
                        }
                        if !active || session.port().is_some() {
                            continue;
                        }
                        meter.stop();
                        Err("Процесс Xray завершился".to_owned())
                    }
                };
                active = session.port().is_some();
                if feed.send(Event::Port(result)).is_err() {
                    break;
                }
            }
        });
        let feed = tx.clone();
        let watching = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let active_view = watching.clone();
        let economy = Arc::new(AtomicBool::new(conf["reduceMotion"] == true));
        let slow = economy.clone();
        std::thread::spawn(move || {
            while feed
                .send(Event::Status(diagnostics::poll(), Scene::components()))
                .is_ok()
            {
                if active_view.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = feed.send(Event::Connections(
                        crate::connections::snapshot(),
                        crate::processes::running(),
                    ));
                }
                for _ in 0..4 {
                    std::thread::sleep(Duration::from_secs(3));
                    if !slow.load(Ordering::Relaxed) || active_view.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
        });
        let (mut journal_status, mut logs) = crate::journal::Status::open(&store::root());
        logs.push(format!("{}  Nespamfix запущен", desktop::local_clock()));
        if let Some(msg) = issue.or_else(|| Plan::read_settings(&conf).err()) {
            logs.push(msg.to_owned())
        }
        let account = store::Account::load().unwrap_or_else(|e| {
            logs.push(e);
            None
        });
        let resume_socks=resume.socks!=0 && account.as_ref().is_some_and(|a| {
            a.selected<a.sub.profiles.len() && commands.send(Cmd::Connect(a.clone(),conf["useRouting"].as_bool().unwrap_or(true),resume.socks)).is_ok()
        });
        if resume.socks!=0 && !resume_socks {logs.push("Не удалось восстановить SOCKS5 после обновления".into());}
        logs.drain(..logs.len().saturating_sub(crate::journal::LIMIT));
        journal_status.flush(&store::root(), &logs);
        Self {
            journal_status,
            dialogs: [None; 6],
            tg_pid: None,
            scene,
            extra: Extra::new(tx.clone(), owners,restart_zap),
            focus: cx.focus_handle(),
            tray_panel: TrayPanel::default(),
            tray: crate::tray::Tray::new(conf["trayDns"].as_bool().unwrap_or(false)),
            season: winter(),
            watching,
            economy,
            connections: vec![],
            running: vec![],
            app_icons: app_icons::Cache::default(),
            art: atlas::art(),
            page: Page::Home,
            side,
            field: Field::None,
            marked: None,
            select_all: false,
            search: String::new(),
            faq: serde_json::from_str(include_str!("../data/faq.json")).unwrap(),
            conf,
            read_only_settings: issue.is_some(),
            logs,
            status: (false, false, false),
            sample: Default::default(),
            tx,
            rx,
            traffic: traffic::start(observer.clone()),
            observer,
            commands,
            account,
            refreshing: false,
            refresh_check: None,
            attempts: Default::default(),
            port: None,
            vpn_active: false,
            recovering: false,
            guard: None,
            vpn_message: String::new(),
            clock: None,
            busy: resume_socks,
            tg_busy: resume.telegram || crate::classic::was_running().1,
            tg_owned: false,
            checks: vec![],
            check_total: 0,
            discord_udp: String::new(),
            availability: None,
            checking: false,
            validating: false,
            ping: None,
            files: vec![],
            kind: 0,
            name: String::new(),
            content: String::new(),
            info: String::new(),
            selected: String::new(),
            placing: false,
            flash: None,
            last_tick: 0,
            counts: [0; 3],
        }
    }
    fn flag(&self, key: &str) -> bool {
        if key=="zapretBoot" {return self.extra.boot==Some(true)}
        self.conf[key].as_bool().unwrap_or(
            key == "autoUpdateSubscriptions"
                || key == "tgWsProxyCheckUpdates"
                || key == "notifyZapExit"
                || key == "showConflictWarning"
                || key == "noTelegramWindow"
                || key == "youtubeWs"
                || key == "useRouting"
                || key == "showActivityFeed"
                || key == "newYearAtmosphere" && self.season,
        )
    }
    fn save(&mut self) {
        if self.read_only_settings {
            self.log(
                "Настройки доступны только для чтения. Восстановите профиль в разделе «Данные»",
            );
            return;
        }
        self.economy
            .store(self.flag("reduceMotion"), Ordering::Relaxed);
        if let Err(e) = self.write_settings(&self.conf) {
            self.log(e)
        }
    }
    fn elapsed(&self) -> u64 {
        self.clock.map_or(0, |t| t.elapsed().as_secs())
    }
    fn append_event(&mut self, s: impl Into<String>) -> String {
        let line = format!("{}  {}", desktop::local_clock(), s.into());
        self.logs.push(line.clone());
        if self.logs.len() > crate::journal::LIMIT {
            self.logs.remove(0);
        }
        line
    }
    fn record(&mut self, s: impl Into<String>) -> String {
        let line = self.append_event(s);
        self.journal_status.flush(&store::root(), &self.logs);
        line
    }
    fn log(&mut self, s: impl Into<String>) {
        let line = self.record(s);
        self.flash = Some(ActionNotice::new(line, Instant::now()))
    }
    fn poll(&mut self, cx:&mut Context<Self>) -> bool {
        self.on_tick();
        self.scenario_tick();
        self.strategy_watch_tick();
        self.commit_window_size();
        if self.scene.zoom_changed.is_some_and(|t|t.elapsed()>=Duration::from_millis(330)){
            self.scene.zoom_changed=None;
            self.save();
        }
        self.maybe_refresh();
        let mut dirty = self.elapsed() != self.last_tick;
        dirty |= self.refresh_glass(false);
        dirty |= self.scene.map_hover.poll(Instant::now());
        self.last_tick = self.elapsed();
        if self.side==Side::Tool(Tool::Servers) && self.scene.servers.clock.as_mut().is_some_and(servers::Clock::changed){dirty=true}
        if self.flash.as_ref().is_some_and(|n| n.expired(Instant::now())) {
            dirty = true;
            self.flash = None
        }
        while let Ok(s) = self.traffic.try_recv() {
            dirty |= s != self.sample && (self.page == Page::Home || self.page == Page::Monitor);
            if !self.selected.is_empty() && !s.points.iter().any(|p| p.name == self.selected) {
                self.selected.clear()
            }
            self.sample = s
        }
        while let Ok(ev) = self.rx.try_recv() {
            dirty = true;
            match ev {
                Event::Extra(e) => self.tool_event(e),
                Event::ScenarioPackages(epoch,result)=>self.package_reply(epoch,result),
                Event::ScenarioInstalled(epoch,result)=>self.home_installed(epoch,result),
                Event::ScenarioChecked(epoch, result) => self.checked_start(epoch, result),
                Event::ScenarioReady(epoch) => self.scenario_ready(epoch),
                Event::ScenarioClose(epoch,which,rows)=>self.scenario_close(epoch,which,rows),
                Event::StepVerified(epoch,step,result)=>self.approval_reply(epoch,step,result),
                Event::StepOpened(epoch,result)=>{
                    if epoch==self.scene.flow.epoch{
                        self.scene.flow.external=false;
                        self.scene.flow.step_due=Some(Instant::now()+Duration::from_millis(500));
                        match result{
                            Ok(Some(child))=>{self.scene.flow.programs.push((self.scene.flow.channel,child.0,child.1));self.log("Программа из схемы запущена");}
                            Ok(None)=>self.log("Проводник принял команду запуска"),
                            Err(e)=>self.log(e),
                        }
                    }
                }
                Event::ScenarioAction(epoch,result)=>{
                    if epoch==self.scene.flow.epoch {
                        self.scene.flow.external=false;
                        if self.scene.flow.stopping.is_none() {
                            self.scene.flow.step_due=Some(Instant::now()+Duration::from_millis(500));
                        }
                        if result.is_err() {self.scene.flow.stopping=None}
                        self.log(result.unwrap_or_else(|e|e));
                    }
                }
                Event::Watched(keys, seen) => self.watched_apps(keys, seen),
                Event::Family(name, rows) => self.receive_family(name, rows),
                Event::Preview(id, r) => {
                    if self.side == Side::Review
                        && self.scene.review.preview
                        && id == self.scene.review.preview_id
                    {
                        self.scene.review.loading = false;
                        self.apply_review(r.map(|rows| review::Report {
                            rows,
                            ..Default::default()
                        }))
                    }
                }
                Event::Reviewed(r) => {
                    self.busy = false;
                    self.scene.review.loading = false;
                    if self.side == Side::Review && !self.scene.review.preview {
                        self.apply_review(r);
                    }
                }
                Event::ReviewComplete {confirmed,keep} => self.finish_review(confirmed,keep,cx),
                Event::VpnStopped(stop) => {
                    if !self.vpn_active {
                        self.stop_owned_services(stop)
                    }
                }
                Event::Guard(v) => {
                    self.scene.meter.guard_checked = true;
                    self.guard = v;
                }
                Event::Health(ms) => {
                    if self.vpn_active && !self.recovering {
                        self.ping = ms
                    }
                }
                Event::Recovery(guard, msg) => {
                    self.scene.subscriptions.end();
                    self.scene.meter.route(false);
                    self.recovering = true;
                    self.guard = guard;
                    self.clock = None;
                    self.ping = None;
                    self.vpn_message = msg.clone();
                    self.log(msg);
                }
                Event::VpnDiagnostic(detail) => { self.record(detail); }
                Event::Vpn(on, g, confirmed, msg) => {
                    self.scene.subscriptions.end();
                    self.scene.meter.route(confirmed);
                    self.ping = None;
                    self.play(if on {
                        Sound::Good
                    } else if self.vpn_active {
                        Sound::PowerOff
                    } else {
                        Sound::Error
                    });
                    self.recovering = false;
                    if !on {
                        self.scene.subscriptions.connected = None;
                    }
                    self.vpn_active = on;
                    self.busy = false;
                    self.guard = g;
                    self.clock = on.then(Instant::now);
                    self.vpn_message = msg.clone();
                    self.log(msg);
                    self.component_reply(Channel::Vpn,on && confirmed);
                }
                Event::Status((s, nearby), installed) => {
                    self.observe_services(s, nearby);
                    let u = &self.scene.updates;
                    self.scene.installed = if u.checked {
                        std::array::from_fn(|i| {
                            installed[i]
                                && u.data[[Package::Z1, Package::Z2, Package::Tg][i] as usize]
                                    .installed
                                    .is_some()
                        })
                    } else {
                        installed
                    };
                }
                Event::Validation(r) => {
                    self.validating = false;
                    self.log(
                        r.err().unwrap_or(
                            "Xray принял конфигурацию. Маршруты Windows не менялись".into(),
                        ),
                    )
                }
                Event::TelegramAttached(pid,resumed) => {
                    self.tg_busy = false;
                    if let Some(pid) = pid {
                        self.tg_pid = Some(pid);
                        self.tg_owned = true;
                        self.status.2 = true;
                        self.log(if resumed {"TgWsProxy восстановлен после обновления"} else {"Подключено управление работающим TgWsProxy из Classic"});
                    }
                }
                Event::Telegram(r, live) => {
                    if r.is_err() && self.scene.flow.stopping.as_ref().is_some_and(|s|matches!(s.wait,Some(StopStep::Telegram))) {
                        self.scene.flow.stopping=None;
                    }
                    if self.tg_owned && matches!(&r, Ok(None)) {self.status.2=false;}
                    self.tg_busy = false;
                    self.tg_pid = live;
                    self.tg_owned = self.tg_pid.is_some();
                    if r.is_err() || self.tg_owned {
                        self.scene.health.telegram_failed = r.is_err();
                    }
                    if r.is_ok() && self.tg_owned && self.scene.flow.start.is_none() && !self.flag("noTelegramWindow") && !updates::isolated_guest()
                    {
                        self.scene.open_telegram = true
                    }
                    let ok=r.is_ok();
                    self.log(match r {
                        Ok(Some(_)) => "Запущена отдельная копия TgWsProxy".into(),
                        Ok(None) => "TgWsProxy остановлен".into(),
                        Err(e) => e,
                    });
                    self.component_reply(Channel::Telegram,ok);
                }
                Event::AppIcons(batch) => self.app_icons.insert(batch),
                Event::Connections(v, names) => {
                    if self.side == Side::Routing && names!=self.running {
                        self.app_icons.request(&self.tx,vec![],true);
                    }
                    self.connections = v;
                    self.running = names;
                    self.refresh_family();
                }
                Event::CheckProgress(total, row) => {
                    self.check_total = total;
                    if let Some(row) = row {
                        self.checks.push(row);
                    }
                }
                Event::ChecksDone(udp, overview) => {
                    self.availability = Some(overview);
                    self.discord_udp = udp;
                    let v = &self.checks;
                    self.play(Sound::Completion);
                    self.checking = false;
                    self.log(format!(
                        "Проверки завершены · {} из {} успешно",
                        v.iter().filter(|r| r.2).count(),
                        v.len()
                    ));
                }
                Event::Port(r) => {
                    self.scene.meter.route(r.is_ok());
                    self.ping = None;
                    self.busy = false;
                    self.port = r.as_ref().ok().copied().flatten();
                    self.clock = self.port.map(|_| Instant::now());
                    self.log(match r {
                        Ok(Some(p)) => format!("SOCKS5 · 127.0.0.1:{p} · Системный VPN выключен"),
                        Ok(None) => "Локальный прокси остановлен".into(),
                        Err(e) => e,
                    });
                }
                Event::Refreshed(result) => self.refresh_result(result),
                Event::Imported(r) => {
                    self.busy = false;
                    match r {
                        Ok(mut a) => {
                            if let Some(old) = self.account.as_ref() {
                                a.incorporate(old);
                            }
                            match a.save() {
                                Ok(()) => {
                                    self.log(format!(
                                        "Серверов в подписке · {}",
                                        a.sub.profiles.len()
                                    ));
                                    self.saved_servers(Some(a))
                                }
                                Err(e) => self.log(e),
                            }
                        }
                        Err(e) => self.log(e),
                    }
                }
                Event::Latency(epoch, g, i, v) => self.accept_latency(epoch, g, i, v),
                Event::Probed(epoch, result) => self.finish_latency(epoch, result),
            }
        }
        // All pending route changes and startup decisions precede the probe.
        dirty |= self.poll_meter();
        dirty
    }
    fn go(&mut self, p: Page) {
        if p != Page::Monitor || self.page != p {
            let seq = self.scene.details.monitor.seq.wrapping_add(1);
            self.scene.details.monitor = Inspector {
                seq,
                ..Default::default()
            };
            if self.extra.confirm.1 == "inspect-accept" {
                self.extra.confirm = (String::new(), String::new(), Side::Off)
            }
        }
        if p == Page::Mods {
            self.scene.mods.home = self.enabled_mods();
        }
        self.page = p;
        self.scene.question = None;
        self.set_log(false, true);
        self.scene.scrolls.borrow_mut().retain(|k, _| k.starts_with("side"));
        self.watching
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.show(Side::Off);
        self.placing = false
    }
    fn show(&mut self, s: Side) {
        self.scene.split_hint=false;
        self.scene.map_hover=Default::default();
        if !matches!(s, Side::Tool(Tool::Dns | Tool::DnsDetails)) {
            self.extra.dns.cancel()
        }
        // The first service query may initialize the component directory.
        // Show the panel immediately and let the initial snapshot finish first.
        if s == Side::Services && !self.scene.backups.initializing() {
            self.service_status()
        }
        self.cancel_volume();
        if self.side != s {
            self.play(if s == Side::Off {
                Sound::PanelClose
            } else {
                Sound::PanelOpen
            });
        }
        let wizard = Side::Tool(Tool::Welcome);
        let keep_settings = Scene::settings_confirmation(self.side, s);
        let keep_dns = Scene::keep_dns_list(self.side, s);
        self.scene.move_to(
            self.side,
            s,
            self.flag("reduceMotion") || self.flag("lowQuality") || self.side == wizard || s == wizard,
        );
        if self.side == Side::Tool(Tool::Versions) && self.side != s {
            self.scene.backups.cancel_preview();
            self.scene.updates.inline_app=None;
        }
        if self.side == Side::Tool(Tool::Confirm)
            && s != self.side
            && matches!(
                self.extra.confirm.1.as_str(),
                "install-confirm" | "update-batch-go"
            )
        {
            self.scene.updates.cancel_confirmation();
            self.extra.confirm = (String::new(), String::new(), Side::Off);
        }
        if self.side == Side::Tool(Tool::Confirm)
            && s != self.side
            && self.scene.flow.pending.is_some()
        {
            self.clear_home_steps();
        }
        if self.side==Side::Tool(Tool::Confirm) && s!=self.side && self.extra.confirm.1=="legacy-accept" {
            self.extra.confirm=(String::new(),String::new(),Side::Off);
            self.extra.service.pending=None;
        }
        if self.side==Side::Tool(Tool::Confirm) && s!=self.side && self.extra.confirm.1=="backup-restore-accepted" {
            self.extra.confirm=(String::new(),String::new(),Side::Off);
            self.scene.backups.restart=None;
        }
        if self.side==Side::Tool(Tool::Confirm) && s!=self.side && self.extra.confirm.1=="home-install" {
            self.extra.confirm=(String::new(),String::new(),Side::Off);
            self.clear_home_steps();
        }
        if self.side==Side::Tool(Tool::Confirm) && s!=self.side && self.scene.flow.close_request.take().is_some() {
            self.scene.flow.stopping=None;
        }
        self.side = s;
        if s == Side::Routing {
            self.app_icons.request(&self.tx,Plan::from_settings(&self.conf).protected_paths,true);
        }
        if s != Side::Routing {
            self.scene.family = Default::default();
        }
        if s != Side::Review {
            self.scene.review.exiting=false;
            if self.scene.review.report.is_some() {
                self.scene.review.invalidate();
            }
            self.scene.stop_after_disconnect = None
        }
        self.scene.search_servers = false;
        self.scene.dropdown = None;
        if s != Side::Off {
            self.set_log(false, true);
        }
        self.watching
            .store(s == Side::Routing, std::sync::atomic::Ordering::Relaxed);
        if !keep_settings && !keep_dns {
            self.search.clear();
        }
        self.field = Field::None;
        self.marked = None;
        self.select_all = false;
        self.flash = None;
    }
    fn back(&mut self) {
        if self.side == Side::Tool(Tool::Servers) && self.server_back() {
            return;
        }
        if self.side == Side::Tool(Tool::Versions) && self.scene.updates.batch.take().is_some() {
            return;
        }
        if self.side == Side::Tool(Tool::Versions) && self.scene.backups.preview.take().is_some() {
            self.scene.backups.note.clear();
            return;
        }
        if self.side == Side::Tool(Tool::Versions) && self.scene.updates.picker.is_some() {
            self.close_version_picker();
            return;
        }
        if self.side == Side::Tool(Tool::Welcome) {
            self.wizard_action("setup-back");
            return;
        }
        if self.scene.log_slide.open() {
            self.set_log(false, false);
            return;
        }
        if self.side != Side::Off {
            self.show(match self.side {
                Side::Review if self.scene.review.preview => Side::Tunnel,
                Side::Review => Side::Vpn,
                Side::Routing | Side::Rules => Side::Tunnel,
                Side::Tunnel => Side::VpnPreferences,
                Side::ServerTools | Side::VpnPreferences => Side::Vpn,
                Side::Tool(Tool::Support) => Side::Settings(5),
                Side::Tool(Tool::Startup) => Side::Settings(1),
                Side::Tool(Tool::Sbp) => Side::Tool(Tool::Support),
                Side::Tool(Tool::Confirm) => self.extra.confirm.2,
                Side::Tool(Tool::DnsDetails | Tool::DnsCustom | Tool::DnsReset) => {
                    Side::Tool(Tool::Dns)
                }
                Side::Tool(
                    Tool::Dns | Tool::Advanced | Tool::Versions | Tool::Servers | Tool::Repair,
                ) => Side::Services,
                Side::Vpn | Side::Zapret | Side::Tg | Side::Info => Side::Services,
                _ => Side::Off,
            });
            return;
        }
        if self.page == Page::Editor {
            self.finish_editor();
            return;
        }
        let p = match self.page {
            Page::Files(_) => Page::Mods,
            Page::Category(_) => Page::Faq,
            Page::Mobile => Page::Faq,
            Page::AllMods => Page::Mods,
            Page::Checks | Page::Monitor | Page::Log => Page::Diag,
            _ => Page::Home,
        };
        self.go(p)
    }
    fn pick(&mut self, kind: usize) {
        if self.kind != kind || self.page == Page::Mods {
            self.scene.mods.active_only = false;
        }
        self.kind = kind;
        self.reload_library();
        self.files = self
            .scene
            .details
            .library
            .iter()
            .filter(|(k, _, _)| *k == kind)
            .map(|(_, n, _)| n.clone())
            .collect();
        self.go(Page::Files(kind));
    }
    fn note(&mut self, text: &str) {
        self.info = text.to_owned();
        self.show(Side::Info)
    }
    fn import(&mut self, text: String) {
        if self.refreshing {
            self.log("Дождитесь обновления подписок");
            return;
        }
        if self.busy || self.port.is_some() {
            self.log("Дождитесь окончания операции и отключите SOCKS5");
            return;
        }
        self.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Imported(Account::import(text)));
        });
    }
    fn vpn_cmd(&mut self, cmd: Cmd) {
        if self.busy {
            return;
        }
        self.scene.meter.route(false);
        self.busy = self.commands.send(cmd).is_ok();
        self.vpn_message = if self.busy {
            "Подождите…".into()
        } else {
            "Движок недоступен".into()
        };
        // Starting an existing profile must not change the current page or drawer.
        if !self.busy {
            self.log(self.vpn_message.clone());
        }
    }
    fn switch_vpn(&mut self) {
        if self.busy {
            return;
        }
        if self.scene.subscriptions.cancel.is_some() {
            self.scene.subscriptions.end()
        }
        if self.extra.dns.pending || self.extra.scanning {
            self.log("Сначала завершите проверку сети");
            return;
        }
        if self.vpn_active {
            self.start_review(None);
            return;
        }
        self.connect_vpn(true);
    }
    // A scenario must never turn off an existing connection or open a
    // foreground prompt in response to a background process notification.
    fn connect_vpn(&mut self, interactive: bool) {
        if self.busy || self.vpn_active || self.recovering { return; }
        if self.extra.dns.pending || self.extra.scanning {
            self.log("Сначала завершите проверку сети");
            return;
        }
        if self.scene.subscriptions.cancel.is_some() { self.scene.subscriptions.end() }
        if !self.flag("enableVpn") {
            self.log("Включите VPN в настройках");
            return;
        }
        if self.port.is_some() {
            self.log("Сначала отключите локальный SOCKS5");
            return;
        }
        let Some(a) = self.account.as_ref().filter(|a| a.selected < a.sub.profiles.len()).cloned() else {
            if interactive { self.show(Side::Vpn); }
            return;
        };
        let Some(plan) = self.ready_plan(interactive) else {
            return;
        };
        if !crate::tunnel::admin() {
            if interactive {
                self.note("VPN требует прав администратора. После перезапуска нажмите переключатель VPN ещё раз.");
            } else {
                self.log("Для подключения VPN нужны права администратора");
            }
            return;
        }
        let include = self.flag("useRouting");
        let requested = ConnectedVpn::new(&a, &plan, include);
        self.vpn_cmd(Cmd::Vpn(a, plan, include));
        if self.busy {
            self.scene.subscriptions.connected = Some(requested);
        }
    }
    fn proxy(&mut self) {
        if self.vpn_active || self.guard == Some(true) {
            self.log("Сначала отключите VPN и снимите блокировку");
            return;
        }
        if self.busy {
            return;
        }
        let cmd = if self.port.is_some() {
            Cmd::Stop
        } else if let Some(a) = self.account.clone() {
            Cmd::Connect(a, self.flag("useRouting"),0)
        } else {
            return;
        };
        self.scene.meter.route(false);
        if self.commands.send(cmd).is_ok() {
            self.busy = true
        } else {
            self.log("Движок недоступен")
        }
    }
    fn ping(&mut self) {
        let index = self.account.as_ref().map(|a| a.selected);
        self.show(Side::Vpn);
        if let Some(i) = index {
            self.start_latency(0, Some(i))
        }
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
}
type TrailExclusions = std::rc::Rc<std::cell::RefCell<Vec<Bounds<Pixels>>>>;

struct Board<'a, 'b, 'c> {
    trail_exclusions: Option<TrailExclusions>,
    child: Option<WeakEntity<AuxUi>>,
    animate_lens: bool,
    switches:SwitchPanel,
    switch_scope:&'static str,
    switch_count:usize,
    draw_time: Instant,
    ui: &'a Ui,
    cx: &'b mut Context<'c, Ui>,
    els: Vec<AnyElement>,
    actions: ids::Actions,
    width: f32,
    height: f32,
}
impl Board<'_, '_, '_> {
    fn color(&self, c: u32) -> u32 {
        let light = self.ui.flag("light");
        let (dark, day) = match c {
            BG => (0x09182c, 0xe9f3fd),
            CARD => (0x172d4a, 0xf8fcff),
            LINE | 0x38383b | 0x393939 | 0x252525 | 0x3f3f46 => (0x39516c, 0xc3d7e8),
            0x272727 | 0x28282a | 0x262626 | 0x303036 => (0x213b58, 0xe0edf8),
            0x111113 | 0x141414 => (0x0b1c34, 0xd7e6f4),
            FG | 0xffffff | 0xcccccc | 0xe4e4e7 => (0xf4f9ff, 0x102541),
            TEXT | 0x8a8a90 => (0xcbdcef, 0x405773),
            GLASS_SUBTITLE => (0xecf7ff, 0x405773),
            GRAY => (0xbcd0e5, 0x506684),
            0x818181 | 0x5b5b62 => (0x9db4ca, 0x6d8294),
            GREEN => (0x42e599, 0x087448),
            BLUE => (0x72ccff, 0x005fad),
            0xeab308 | SERVICE_WARNING | 0xe9a64a => (0xffc15c, 0x985100),
            0xef4444 | 0xf45c57 => (0xff8279, 0xc12d33),
            _ => return c,
        };
        if light { day } else { dark }
    }
    fn add(&mut self, el: impl IntoElement) {
        self.els.push(el.into_any_element())
    }
    fn panel(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        self.add(rect(x, y, w, h).rounded(px(r)).bg(rgb(self.color(c))))
    }
    fn card(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.tile(x, y, w, h, 0xffffff, 0.038)
    }
    fn line(&mut self, x: f32, y: f32, w: f32) {
        self.panel(x, y, w, 1., 0., LINE)
    }
    fn label(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        s: impl Into<SharedString>,
        fs: f32,
        c: u32,
        bold: bool,
    ) {
        self.text_at(
            x,
            y,
            w,
            s,
            fs,
            c,
            if bold {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            },
            TextAlign::Left,
        )
    }
    fn title(&mut self, x: f32, y: f32, w: f32, s: impl Into<SharedString>) {
        self.label(x, y, w, s, 14., FG, true)
    }
    fn sub(&mut self, x: f32, y: f32, w: f32, s: impl Into<SharedString>) {
        self.label(x, y, w, s, 12., TEXT, false)
    }
    fn section(&mut self, x: f32, y: f32, s: &str) {
        self.label(x, y, 300., s.to_owned(), 11., TEXT, true)
    }
    fn application_icon(&mut self, x:f32,y:f32,size:f32,key:&str) {
        if let Some(icon)=self.ui.app_icons.get(key) {
            self.add(img(icon).absolute().left(px(x)).top(px(y)).w(px(size)).h(px(size)).object_fit(ObjectFit::Contain));
        } else {
            self.icon(x,y,size,"Box");
        }
    }
    fn icon(&mut self, x: f32, y: f32, size: f32, name: &str) {
        self.glyph(x, y, size, name, TEXT, 1.)
    }
    fn image(&mut self, x: f32, y: f32, w: f32, h: f32, name: &str) {
        self.add(
            img(self.ui.art[name].clone())
                .object_fit(ObjectFit::Fill)
                .absolute()
                .top(px(y))
                .left(px(x))
                .w(px(w))
                .h(px(h)),
        )
    }
    fn hit(&mut self, x: f32, y: f32, w: f32, h: f32, k: impl Into<String>) {
        self.hit_round(x, y, w, h, 12., k)
    }
    fn button(&mut self, x: f32, y: f32, w: f32, name: &str, key: &str) {
        self.action_glass(x, y, w, 32., false, 1., key);
        self.button_caption(Face::new(x, y, w, 32.), name.to_owned(), 12., FG);
        self.hit_round(x, y, w, 32., 16., key)
    }
    fn toggle(&mut self, x: f32, y: f32, on: bool, key: &str) {
        self.switch_at(x, y, 44., 26., on, key)
    }
    fn brand(&mut self) {
        self.strong(18., 14.5, 110., "Nespamfix", 19., 0xffffff);
        self.label(120., 19., 50., "by je1rei", 11., GRAY, false);
    }
    fn caption_drag(&mut self, left: f32, top: f32, right: f32) {
        if right > left {
            self.add(rect(left, top, right - left, 52.)
                .window_control_area(WindowControlArea::Drag));
        }
    }
    fn header(&mut self) {
        let dw = self.width - 880.;
        self.glass_chrome();
        self.caption_drag(0., 0., self.width);
        self.brand();
        if self.ui.page != Page::Home || self.ui.side != Side::Off || self.ui.placing {
            self.hit(8., 4., 159., 44., "home");
        }
        for x in [175., 753. + dw] {
            self.panel(x, 15.5, 1., 22., 0., LINE)
        }
        let network = self.ui.status.0;
        for (x, w, name, on, k) in [
            (
                190.9,
                49.,
                "Сеть",
                network || self.ui.flag("assumeNetwork"),
                "diag",
            ),
            (
                244.2,
                48.,
                "VPN",
                self.ui.vpn_active && !self.ui.recovering,
                "vpn",
            ),
            (
                296.2,
                60.,
                "Zapret",
                self.ui.extra.active.is_some(),
                "zapret",
            ),
            (359.8, 93., "TgWsProxy", self.ui.tg_owned, "tg"),
        ] {
            let alert =
                (k == "zapret" && self.ui.outside_z()) || (k == "tg" && self.ui.outside_tg());
            self.panel(
                x,
                22.5,
                8.,
                8.,
                4.,
                if alert {
                    0xe9a64a
                } else if on {
                    GREEN
                } else {
                    GRAY
                },
            );
            self.label(x + 13., 18., w - 11., name, 12., GRAY, true);
            self.hit(x - 2., 11., w, 30., k);
        }
        let page = self.ui.page;
        let has_services = matches!(
            self.ui.side,
            Side::Services
                | Side::Zapret
                | Side::Tg
                | Side::Vpn
                | Side::VpnPreferences
                | Side::Routing
                | Side::Review
        );
        let tabs = [
            (516.2, 54., "Сервисы", "services", has_services),
            (
                580.,
                37.2,
                "Моды",
                "mods",
                matches!(
                    page,
                    Page::Mods | Page::AllMods | Page::Files(_) | Page::Editor
                ),
            ),
            (
                627.15,
                26.,
                "FAQ",
                "faq",
                matches!(page, Page::Faq | Page::Category(_) | Page::Mobile),
            ),
            (
                663.15,
                77.85,
                "Диагностика",
                "diag",
                matches!(page, Page::Diag | Page::Log | Page::Monitor | Page::Checks),
            ),
        ];
        let rail = Face::new(491.2 + dw, 10., 254.8, 33.);
        let tab = |x: f32, w: f32, k: &str| {
            let left = x + dw - 5. - if k == "services" { 20. } else { 0. };
            Face::new(left, rail.y, x + dw + w + 5. - left, rail.h)
        };
        // A service drawer may be open on top of another page. Its command
        // is the only selected tab for as long as it owns the foreground.
        let group = "app-navigation";
        let lens = tabs.iter().find(|t| t.4).map(|&(x,w,_,k,_)| {
            self.select_face(group, rail, tab(x,w,k), false)
        });
        for (x, w, name, k, _) in tabs {
            let face = tab(x,w,k);
            self.actions.before_ink(k, self.els.len());
            let x = x + dw;
            if k == "services" {
                self.art_at(
                    x - 20.,
                    18.,
                    16.,
                    17.,
                    if self.ui.flag("light") {
                        "boltLight"
                    } else {
                        "inkBoltIcon"
                    },
                    if self.ui.flag("light") { 1. } else { 0.86 },
                )
            }
            // The bolt takes its own space. Center each caption in the
            // remaining face, at the same optical height as other pills.
            self.choice_ink(Face::new(x - 5., 10., w + 10., 33.), name, 13., TEXT, FG, lens, false);
            self.hit_choice(group, rail, Face::new(face.x, 9., face.w, 34.), face, k);
        }
        let settings = Face::new(764. + dw, 6., 37., 40.);
        let (x, y) = settings.icon(20.5);
        self.mark_ink("settings");
        self.settings_glyph(x, y, 20.5);
        self.hit_face(settings, settings, 12., "settings");
        let minimize = Face::new(805. + dw, 6., 30., 40.);
        let (x, y) = minimize.centered(12., 2.);
        self.mark_ink("min");
        self.panel(x, y, 12., 2., 1., GRAY);
        self.hit_face(minimize, minimize, 12., "min");
        let exit = Face::new(835. + dw, 6., 30., 40.);
        self.mark_ink("exit");
        self.face_glyph(exit, 22., "X", GRAY, if self.ui.flag("light") { 0.89 } else { 1. });
        self.hit_face(exit, exit, 12., "exit");
    }
    fn heading(&mut self, name: &str) {
        self.decorative(self.width - 240., -65., 440., 380., 0xffffff, 0.052);
        self.mark_ink("back");
        self.face_glyph(Face::new(24., 62., 38., 44.), 22., "ChevronLeft", TEXT, 1.);
        self.hit(24., 62., 38., 44., "back");
        self.strong(68., 68., self.width - 98., name.to_owned(), 26., FG);
        self.line(32., 114., self.width - 64.);
    }
    fn paragraph(&mut self, x: f32, y: f32, w: f32, h: f32, s: impl Into<SharedString>) {
        self.add_text(
            rect(x, y, w, h)
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(rgb(self.color(TEXT)))
                .overflow_hidden()
                .child(s.into()),
        );
    }
    fn clip_start(&mut self) -> Vec<AnyElement> {
        std::mem::take(&mut self.els)
    }
    fn clip_end(
        &mut self,
        mut parent: Vec<AnyElement>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        full: f32,
        id: &str,
    ) {
        let handle = self.ui.scene.scroll(id);
        let full = full.max(h);
        let content = div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(full))
            .children(std::mem::take(&mut self.els));
        parent.push(
            rect(x, y, w, h)
                .id(SharedString::from(id.to_owned()))
                .overflow_y_scroll()
                .track_scroll(&handle)
                .on_scroll(self.cx.listener(|_, _, _, cx| cx.notify()))
                .child(content)
                .into_any_element(),
        );
        self.els = parent;
        if full > h + 1. {
            let track = h - 8.;
            let thumb = (track * h / full).clamp(28., track);
            let max = full - h;
            let delta = (-f32::from(handle.offset().y) / max).clamp(0., 1.);
            let ty = y + 4. + delta * (track - thumb);
            let fx = max / (track - thumb).max(1.);
            let key = self.actions.next(id);
            let id = ElementId::NamedInteger("scroll-thumb".into(), key);
            let down = self.ui.scene.dragging.as_ref().is_some_and(|s| s.4 == key);
            let light = self.ui.flag("light");
            let color = match (light, down) {
                (true, false) => 0x93afc9,
                (false, false) => 0x4d718f,
                (true, true) => 0x084d88,
                (false, true) => 0x99deff,
            };
            let hovered = if down { color } else { self.color(BLUE) };
            // Keep the grab area fixed when the pressed thumb expands.
            let (left, size) = if down { (2., 7.) } else { (3., 5.) };
            self.add(
                rect(x + w - 10., ty, 10., thumb)
                    .id(id)
                    .group("scroll-grip")
                    .cursor_pointer()
                    .occlude()
                    .child(rect(left, 0., size, thumb)
                        .id("grip")
                        .rounded(px(size / 2.))
                        .bg(rgb(color))
                        .group_hover("scroll-grip", move |s| s.bg(rgb(hovered))))
                    .on_mouse_down(
                        MouseButton::Left,
                        self.cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.scene.dragging = Some((
                                handle.clone(),
                                f32::from(e.position.y),
                                f32::from(handle.offset().y),
                                fx,
                                key,
                            ));
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
    }
    fn info_panel(&mut self) -> f32 {
        let u = self.ui;
        self.paragraph(24., 25., 300., 330., u.info.clone());
        if u.info.starts_with("VPN требует") {
            self.button(
                16.,
                135.,
                318.,
                "Перезапустить от администратора",
                "elevate",
            );
            self.button(16., 179., 318., "Отмена", "vpn");
        }
        400.
    }
}

fn clip(cx: &mut App) -> String {
    cx.read_from_clipboard()
        .and_then(|i| i.text())
        .unwrap_or_default()
}
impl Ui {
    fn click(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.extra.desk.last_action = Instant::now();
        // Esc and the back arrow dismiss the innermost menu first. The
        // general action dispatcher clears it before calling back().
        if k == "back" && self.scene.dropdown.take().is_some() {
            self.play(Sound::Collapse);
            return;
        }
        match k {
            "exit" if !self.show_app_offer()=>return self.park_main(w,CloseIntent::Caption,cx),
            "quit-client"|"quit-discard"=>return self.request_quit(k=="quit-discard",cx),
            "return-classic" if crate::classic::root().is_some()=>{
                if self.may_pass_to_new_client(cx) {
                    if self.read_only_settings || self.close_state().armed {
                        self.log("Проверьте доступ к настройкам и отключите защиту VPN.");
                    } else if let Err(e)=self.write_settings(&self.conf).and_then(|_|crate::classic::reopen()) {
                        self.log(e)
                    } else {
                        cx.quit()
                    }
                }
                return;
            }
            "tray:exit"=>return self.tray_action("exit",w,cx),
            "review-preserve-exit"=>{
                let state=self.close_state();
                if self.side==Side::Review && self.scene.review.exiting && !self.scene.review.loading
                    && !state.active && !state.changing && !state.checking_servers && state.armed {
                    // Keeping an existing block on an already disconnected VPN
                    // needs no network change and cannot release a guard.
                    cx.quit()
                }
                return;
            }
            _=>{}
        }
        if self.extra.service.migrating && !matches!(k,"close"|"min"|"back"|"open-log") {
            self.log("Дождитесь завершения проверки старой службы.");
            return;
        }
        if let Some(action)=k.strip_prefix("service-action:") {
            if self.scene.flow.menu.is_some() && self.can_show_power_menu() {
                self.service_action(action,w,cx)
            }
            return;
        }
        if self.scene.flow.menu.take().is_some() && !k.starts_with("tray:") {return}
        if self.scene.flow.start.is_some() {
            if k=="service-run" && self.side==Side::Services {self.cancel_home();return}
            if k=="services" && !matches!(self.side, Side::Off|Side::Services) {return}
            if !matches!(k,"services"|"close"|"min"|"back"|"open-log"|"confirm"|"cancel-confirm"|"wait-check"|"stop-check"|"update-cancel"|"exit") {
                self.log("Для отмены запуска откройте «Сервисы» и нажмите «Отменить»");
                return;
            }
        }
        if self.scene.flow.stopping.is_some() && !matches!(k,"exit"|"min"|"close"|"back"|"open-log"|"confirm"|"cancel-confirm") {
            self.log("Дождитесь завершения схемы выключения");
            return;
        }
        if self.show_app_offer() {
            self.offer_action(k, w, cx);
            return;
        }
        if self.scene.servers.trial.cancel.is_some()
            && !matches!(
                k,
                "back" | "close" | "min" | "services" | "srv-open" | "srv-stop-trial"
            )
        {
            self.log("Сначала завершите подбор стратегии");
            return;
        }
        if self.scene.core.changing
            && !matches!(
                k,
                "back" | "close" | "min" | "core-cancel" | "services" | "vpnprefs"
            )
        {
            self.log("Дождитесь окончания установки Xray");
            return;
        }
        if self.scene.mod_dialog.visible {
            self.mod_pack_action(k, cx);
            return;
        }
        if self.scene.transfer.visible {
            if k.starts_with("transfer-") {
                self.transfer_click(k, cx);
            }
            return;
        }
        if self.scene.backups.blocks_click(k) {
            self.log("Дождитесь завершения операции с копией");
            return;
        }
        if self.scene.updates.stop.is_some()
            && k != "update-cancel"
            && k != "versions"
            && k != "updates"
            && k != "services"
            && k != "back"
            && k != "close"
        {
            self.log("Дождитесь окончания установки");
            return;
        }
        if k.starts_with("pack-") {
            self.pack_action(k);
            return;
        }
        if k.starts_with("srv-") {
            if k == "srv-tg" {
                if self.side == Side::Tool(Tool::Servers)
                    && !self.tg_owned
                    && !self.tg_busy
                    && !self.status.2
                {
                    self.click("runtg", w, cx)
                }
            } else {
                self.server_action(k)
            }
            return;
        }
        if let Some(name) = k.strip_prefix("tree:") {
            self.expand_family(name);
            return;
        }
        if k.starts_with("sub-") {
            self.subscription_action(k, cx);
            return;
        }
        if k.starts_with("review-") {
            self.review_action(k);
            return;
        }
        if k.starts_with("backup-") || k == "version-backup" {
            self.backup_action(k);
            return;
        }
        if k.starts_with("update-") && k != "update-ip-list" || k == "install-confirm" {
            self.update_click(k, cx);
            return;
        }
        if let Some(key) = k.strip_prefix("tray:") {
            self.tray_action(key, w, cx);
            return;
        }
        if self.page == Page::Editor
            && self.side == Side::Off
            && self.editor_dirty()
            && (matches!(
                k,
                "back"
                    | "home"
                    | "faq"
                    | "diag"
                    | "mods"
                    | "log"
                    | "checks"
                    | "monitor"
                    | "games"
                    | "ed-template"
            ) || k.starts_with("ed-open-")
                || k.starts_with("ed-new-"))
        {
            self.scene.editor.pending = Some(k.into());
            self.prompt(
                "Закрыть редактор и потерять несохранённые изменения?",
                "discard-edit",
            );
            return;
        }
        self.focus.focus(w, cx);
        if let Some(action) = k.strip_prefix("audio:") {
            self.audio_action(action);
            return;
        }
        if k != "flag:panelsSwoosh" {
            self.play(if let Some(key) = k.strip_prefix("flag:") {
                if self.flag(key) {
                    Sound::Off
                } else {
                    Sound::On
                }
            } else if let Some(key) = k.strip_prefix("drop:") {
                if self.scene.dropdown.as_deref() == Some(key) {
                    Sound::Collapse
                } else {
                    Sound::Expand
                }
            } else if k == "about-inline" {
                if self.scene.about_open {
                    Sound::Collapse
                } else {
                    Sound::Expand
                }
            } else {
                Sound::Click
            });
        }
        self.field = Field::None;
        self.marked = None;
        self.select_all = false;
        if !k.starts_with("drop:") && !k.starts_with("set-pref:") {
            self.scene.dropdown = None;
        }
        let number = |prefix: &str| {
            k.strip_prefix(prefix)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
        };
        match k{
            "min"=>w.minimize_window(),"close"=>self.show(Side::Off),"back"=>self.back(),"home"=>self.go(Page::Home),
            "services"|"OpenServices"=>self.show(Side::Services),"settings"|"OpenSettings"=>self.show(Side::Settings(0)),
            "vpn"=>self.show(Side::Vpn),"tg"=>self.show(Side::Tg),"zapret"=>self.show(Side::Zapret),
            "faq"=>self.go(Page::Faq),"diag"=>self.go(Page::Diag),"monitor"=>self.go(Page::Monitor),"checks"=>self.go(Page::Checks),
            "mods"=>self.mods_home(),
            "log"|"OpenLog"=>self.go(Page::Log),"clear"=>{if crate::journal::save(&store::root(),&[]).is_ok(){
                self.flash=None;self.logs.clear();self.journal_status=Default::default();
            }else{self.log("Не удалось очистить сохранённый журнал");}},
            "run" if !self.checking=>{
                self.checking=true;self.check_total=0;self.checks.clear();self.availability=None;self.discord_udp.clear();
                self.scene.scroll("checks").set_offset(point(px(0.),px(0.)));
                let tx=self.tx.clone();
                std::thread::spawn(move||{
                    let overview=diagnostics::detailed(|total,row|{let _=tx.send(Event::CheckProgress(total,row));});
                    let udp=match crate::games::sample("Discord.exe"){
                        Ok(s) if s.processes>0=>format!("UDP-сокетов на этом компьютере · {}",s.udp),
                        Ok(_)=>"Приложение не запущено".into(),
                        Err(_)=>"Нет данных о локальных подключениях".into(),
                    };
                    let _=tx.send(Event::ChecksDone(udp,Box::new(overview)));
                });
            }
            "run"=>{}
            "copylog"=>{cx.write_to_clipboard(ClipboardItem::new_string(self.journal().into_iter().map(crate::journal::export_line).collect::<Vec<_>>().join("\r\n")));self.log("Журнал скопирован")}
            "place"=>{self.go(Page::Home);self.placing=true;}
            "cancel-place"=>self.placing=false,
            "resetpin"=>{self.conf["cityLabel"]=Value::Null;self.conf["pinX"]=Value::Null;self.conf["pinY"]=Value::Null;self.save()}
            "findfaq"=>{if self.page!=Page::Faq{self.go(Page::Faq)}self.scene.scroll("faq-list").set_offset(point(px(0.),px(0.)));self.field=Field::Faq}
            "findsettings"=>self.field=Field::Settings,
            "gen1"|"gen2"=>{if self.extra.working||self.extra.active.is_some(){self.log("Сначала остановите Zapret");return}if self.scene.ip_refresh {self.log("Дождитесь загрузки списка IP");return}
            zapret::generation(&mut self.conf,k=="gen2");self.save();self.log("Версия Zapret выбрана")}
            "ping"=>self.ping(),
            "open-log"=>self.set_log(!self.scene.log_slide.open(),false),
            "service-run" if self.side==Side::Services && !self.group_locked()=>{
                // Run from the map, where the install and long-check prompts are allowed.
                self.go(Page::Home);
                self.home_power();
            }
            "service-menu" if self.side==Side::Services=>self.open_service_menu(w),
            "scenario"=>self.open_dialog(AuxKind::Scenario,k,w,cx),
            "generation"=>self.open_dialog(AuxKind::Generation,k,w,cx),
            "flag:watchStrategy" if !self.flag("watchStrategy")=>self.prompt("Проверять Discord и YouTube раз в 3 минуты? После повторного сбоя через 40 секунд клиент сможет попробовать другую стратегию Zapret 2 из истории. До трёх попыток в час, только при выключенных VPN и SOCKS5.","allow-watch"),
            "flag:zapretBoot"=>self.boot_dialog(),
            _ if k.starts_with("accept-boot-")=>self.boot_confirm(k),
            "allow-watch"=>{self.conf["watchStrategy"]=json!(true);self.save();}
            "elevate-home"=>{if !self.may_pass_to_new_client(cx){return}
                if crate::tunnel::elevate("--home-window"){cx.quit()}else{self.log("Перезапуск отменён")}}
            "import"=>{self.show(Side::Vpn);self.import(clip(cx))},
            "refresh"=>{self.show(Side::Vpn);self.manual_refresh(None)}
            "strategies"|"scan-z"|"stock-z"=>self.open_dialog(AuxKind::Strategy,k,w,cx),
            "tg-config"=>self.open_dialog(AuxKind::Telegram,k,w,cx),
            "games"=>self.open_dialog(AuxKind::Game,k,w,cx),
            "site-check"=>self.open_dialog(AuxKind::Sites,k,w,cx),
            "kill-toggle"|"routes" if self.read_only_settings||Plan::read_settings(&self.conf).is_err()=>self.repair_prompt(),
            "routes"=>self.show(Side::Routing),
            "tunnel"=>self.show(Side::Tunnel),
            "routing-rules"=>self.show(Side::Rules),
            "server-tools"=>self.show(Side::ServerTools),
            "server-search"=>{self.scene.search_servers=!self.scene.search_servers;self.search.clear();if self.scene.search_servers{self.field=Field::Settings}},
            "clear-search"=>{self.search.clear();self.field=Field::Settings;}
            "find-exe"=>self.choose_application(cx),
            "refresh-apps"=>{self.search.clear();self.refresh_family();let tx=self.tx.clone();std::thread::spawn(move||{let _=tx.send(Event::Connections(crate::connections::snapshot(),crate::processes::running()));});}
            "split-help"=>self.scene.split_hint=self.side==Side::Routing,
            "kill-toggle"=>{let plan=Plan::from_settings(&self.conf);if plan.mode==Mode::OnlySelected{self.edit_plan("kill")}else{
                self.prompt("Киллсвитч действует только на выбранные приложения. Перейти в режим «Через VPN» и выбрать программы?","choose-protected")
            }}
            "choose-protected"=>{self.edit_plan("protect");if !self.read_only_settings && Plan::read_settings(&self.conf).is_ok_and(|p|p.guarded()) {self.show(Side::Routing)}}
            _ if k.starts_with("drop:")=>{let name=&k[5..];self.scene.dropdown=if self.scene.dropdown.as_deref()==Some(name){None}else{Some(name.into())};}
            _ if k.starts_with("set-pref:")=>{self.scene.dropdown=None;self.apply_vpn_pref(&k[9..]);}

            "vpnprefs"=>self.show(Side::VpnPreferences),
            "interval"=>{self.conf["subscriptionUpdateHours"]=json!(match self.hours(){1=>2,2=>6,6=>12,_=>1});self.save()}
            "importhapp"|"removehapp"=>{if self.busy || self.port.is_some(){self.log("Дождитесь окончания операции и отключите SOCKS5");return}
                if let Some(mut a)=self.account.clone(){
                    let route=if k=="importhapp"{crate::vpn::parse_routing(&clip(cx))}else{Ok(None)};
                    match route{Ok(v)=>{a.imported=v;if self.commit_account(a){self.log("Правила маршрутизации сохранены")}},Err(e)=>self.log(e)}
                }
            }
            _ if k.starts_with("rules-")=>self.local_rules(k,clip(cx),cx),
            "switchvpn"=>self.component_toggle(Channel::Vpn,false),
            "unlock"=>{ if self.guard==Some(true)&&!self.vpn_active&&!self.busy&&!self.recovering{self.start_review(None)}},
            "elevate"=>{if !self.may_pass_to_new_client(cx){return}
                if self.tg_owned||self.port.is_some()||self.busy||self.tg_busy||self.vpn_active||self.extra.active.is_some()||self.extra.working{self.log("Остановите тестовые компоненты перед перезапуском");return}
                let target=match self.side{
                    Side::Zapret=>"--zapret-window",
                    Side::Tool(Tool::Repair)=>"--repair-window",
                    Side::Tool(Tool::Dns|Tool::DnsDetails|Tool::DnsReset)=>"--dns-window",
                    Side::Tool(Tool::Startup)=>"--startup",
                    Side::Tool(Tool::Hosts|Tool::Mod)=>"--hosts-window",
                    Side::Settings(_)=>"--settings-window",
                    _=>"--vpn-window"
                };
                if crate::tunnel::elevate(target){cx.quit()}else{self.log("Перезапуск отменён")}
            }
            "validate"=>self.check_plan(),
            _ if k.starts_with("route:")=>self.edit_plan(&k[6..]),
            "runtg"=>self.component_toggle(Channel::Telegram,false),
            "proxy"=> {
                if !self.flag("enableVpn") && self.port.is_none() {
                    self.log("Включите VPN в настройках")
                } else {
                    self.proxy()
                }
            },
            "copyport"=>if let Some(port)=self.port{cx.write_to_clipboard(ClipboardItem::new_string(format!("127.0.0.1:{port}")));self.log("Адрес скопирован")}else{self.log("Локальный прокси выключен")},
            "forget"=>{let rev=self.scene.subscriptions.revision;self.subscription_action(&format!("sub-remove:{rev}:0"),cx)}
            "OpenHostsMods"|"files2"=>{
                self.pick(2);
                if !self.scene.hosts_help_seen && self.conf["showHostsInfoDialog"]!=false {
                    self.scene.hosts_help_seen=true;
                    self.show(Side::Tool(Tool::HostsInfo));
                }
            }
            "importmod"=>self.choose_mod(cx),
            "newfile"=>self.create_form(),
            "filename"=>self.field=Field::File,
            "copyfile"=>cx.write_to_clipboard(ClipboardItem::new_string(self.content.clone())),
            "pastefile"=>{self.field=Field::Content;self.insert_text(None,&clip(cx),false)}
            "savefile"=>self.save_mod(),
            "discard-edit"=>{let action=self.scene.editor.pending.take().unwrap_or_default();self.reset_editor();if !action.is_empty(){self.click(&action,w,cx)}}
            k if k.starts_with("ed-")=>self.editor_action(k),
            _ if k.starts_with("group")=>{
                let n=number("group").min(5);
                self.search.clear();self.side=Side::Settings(n);
                let top=self.scene.sections.get()[n];
                self.scene.scroll("side-settings").set_offset(point(px(0.),px(if n==0{0.}else{10.-top})));
            }
            _ if k.starts_with("category")=>self.go(Page::Category(number("category"))),
            _ if k.starts_with("question")=>{let (a,b)=k[8..].split_once('-').unwrap();let key=Some((a.parse().unwrap(),b.parse().unwrap()));self.scene.question=if self.scene.question==key{None}else{key};}
            _ if k.starts_with("country")=>if let Some(p)=self.sample.points.get(number("country")){if self.selected==p.name{self.selected.clear()}else{self.selected=p.name.clone()}},
            _ if k.starts_with("login-accept-")=>self.login_component(&k["login-accept-".len()..],true),
            _ if k.starts_with("flag:")=>{
                let key=&k[5..];
                if LOGIN_ITEMS.iter().any(|row|row.0==key){self.login_component(key,false);return;}
                if (key=="useRouting"||key=="enableVpn")&&(self.port.is_some()||self.busy||(key=="enableVpn"&&self.vpn_active)){self.log("Сначала отключите VPN или SOCKS5");return}
                if (key=="enableZapret"&&(self.extra.active.is_some()||self.extra.working))||(key=="enableTgWsProxy"&&(self.tg_owned||self.tg_busy)){self.log("Сначала остановите компонент");return}
                if key=="checkAppUpdates" && self.flag(key){self.scene.updates.offer=None;self.scene.updates.startup_scan=false;}
                if key=="fullIps"{self.conf["allIps"]=json!(false);}
                if key=="showConflictWarning" {
                    self.extra.conflict.dismissed=false;
                    self.conf["acknowledgedConflicts"]=json!("");
                }
                self.conf[key]=json!(!self.flag(key));self.save();
                if key=="panelsSwoosh"{self.preview(if self.flag(key){Sound::PanelOpen}else{Sound::Expand})}
                if key=="reduceMotion"{self.scene.meter.economy(self.flag("reduceMotion"))}
                if key=="trayDns" && let Some(t)=self.tray.as_ref(){t.dns_enabled(self.flag("trayDns"))}
            }
            "help-malw"=>cx.open_url("https://info.dns.malw.link/hosts"),
            "help-geohide"=>cx.open_url("https://dns.geohide.ru:8443/"),
            _ if k.starts_with("files")=>self.pick(number("files")),
            _ if k.starts_with("file")=>{if let Some(n)=self.files.get(number("file")).cloned(){self.open_mod(self.kind,n,false)}},
            _ if self.detail_action(k,cx)=>{},
            _=>self.app_action(k,w,cx)
        }
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        if self.scene.leaving() && !self.scene.transfer.visible && !self.scene.mod_dialog.visible && !self.show_app_offer() {
            cx.stop_propagation();
            return;
        }
        if matches!(key.key.as_str(),"enter"|"space") && !self.focus.is_focused(w) {return}
        if key.key=="escape" && self.scene.audio.volume.active() {
            self.cancel_volume();
            cx.stop_propagation();
            cx.notify();
            return
        }
        if std::mem::take(&mut self.scene.split_hint){
            cx.notify();
            if key.key=="escape" {cx.stop_propagation();return;}
        }
        if self.power_menu_key(e,w,cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.show_app_offer() {
            if key.key == "escape" {
                self.offer_action("offer-later", w, cx);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if self.scene.mod_dialog.visible && self.mod_key(e, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.scene.transfer.visible {
            if key.key == "escape" {
                self.transfer_click("transfer-close", cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.volume_key(key) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.side == Side::Tool(Tool::Welcome) && matches!(key.key.as_str(), "enter" | "escape")
        {
            self.wizard_action(if key.key == "enter" {
                "setup-next"
            } else {
                "setup-back"
            });
            cx.notify();
            return;
        }
        if key.key == "escape" {
            if self.page==Page::Monitor && self.side==Side::Off && self.scene.details.monitor.picker {
                self.scene.details.monitor.picker=false;
                self.field=Field::None;
                self.search.clear();
                self.select_all=false;
                self.monitor_refresh(true);
                cx.stop_propagation();
            } else if self.page==Page::Home && self.side==Side::Off && self.placing{
                self.placing=false;
                cx.stop_propagation();
            } else if self.field != Field::None {
                self.search.clear();
                self.field = Field::None
            } else {
                self.click("back", w, cx)
            }
            cx.notify();
            return;
        }
        if key.key == "enter" && self.side == Side::ServerTools && self.field == Field::Settings {
            self.subscription_action("sub-add", cx);
            return;
        }
        if key.key == "enter" && self.side == Side::Routing && self.field == Field::Settings {
            let name = self.search.trim().to_owned();
            if !name.is_empty() {
                self.edit_plan(&name)
            }
            cx.notify();
            return;
        }
        if self.page == Page::Editor && self.side == Side::Off && self.edit_key(e, w, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Field::Dns(index) = self.field
            && matches!(key.key.as_str(), "enter" | "tab")
        {
            if index >= 2 && key.key == "enter" {
                self.dns_action("dns-create", cx)
            } else {
                self.field = Field::Dns((index + if key.modifiers.shift { 4 } else { 1 }) % 5);
                self.select_all = true;
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.field == Field::None {
            return;
        }
        match key.key.as_str() {
            "backspace" => {
                let all = self.select_all;
                if let Some(text) = self.input_text() {
                    if all {
                        text.clear()
                    } else {
                        text.pop();
                    }
                }
                self.select_all = false;
                self.marked = None;
            }
            "v" if key.modifiers.control => self.insert_text(None, &clip(cx), false),
            "a" if key.modifiers.control => self.select_all = true,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify()
    }
}
impl Render for Ui {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = w.viewport_size();
        let width = f32::from(viewport.width).max(880.);
        let height = f32::from(viewport.height).max(680.);
        self.capture_window_size(w);
        let sliding = self.scene_update(w);
        let style = self.glass_style();
        let style = self.scene.main_surface.apply(w, style, false);
        self.scene.glass_active = style.material;
        if self.scene.flow.menu.is_some() && (!w.is_window_active() || !self.can_show_power_menu()) {
            self.scene.flow.menu=None;
        }
        let mut b = Board {
            trail_exclusions: (!self.scene.trail.is_empty()).then(TrailExclusions::default),
            draw_time: Instant::now(),
            animate_lens: false,
            switches:self.scene.switches.begin(w),switch_scope:"main",switch_count:0,
            child: None,
            ui: self,
            cx,
            els: vec![],
            actions: ids::Actions::new(("page", self.page)),
            width,
            height,
        };
        b.backdrop(true, style);
        b.noise();
        if self.side == Side::Tool(Tool::Welcome) {
            b.actions.layer("wizard");
            b.wizard()
        } else {
            let page_start = b.els.len();
            match self.page {
                Page::Home => b.home(),
                Page::Diag => b.diag(),
                Page::Mods => b.mods(),
                Page::Faq | Page::Mobile | Page::Category(_) => b.faq(),
                _ => b.other(),
            }
            if self.page != Page::Home {
                b.arrive("page", page_start, 0.76);
            }
            // Optional map and network rows can vanish while a caption hint
            // is waiting. The header's identity must be independent of them.
            b.actions.layer("header");
            b.header();
            b.actions.layer("notice");
            let start = b.els.len();
            b.conflict_notice();
            b.arrive("conflict-note", start, 0.38);
            if self.scene.log_slide.present() {
                b.actions.layer("log");
                b.log_overlay()
            }
            b.switch_scope="drawer";
            b.actions.layer(("drawer", self.scene.visible_side));
            b.drawer();
            if self.flag("newYearAtmosphere") {
                b.winter_decor()
            }
            // Scrim, buttons, scrolling and keyboard focus retire together.
            // A click while an old layer is sliding out must never reach the
            // old action or the components about to appear underneath.
            if self.scene.leaving() {
                b.add(rect(0., 0., width, height).id("leaving-layer").occlude());
            }
        }
        if let Some(notice) = &self.flash
            && (self.side != Side::Off || self.page != Page::Home || !self.flag("showActivityFeed"))
        {
            let s = &notice.text;
            // Keep status text on the backdrop, clear of the active drawer.
            let room = if self.side == Side::Off {
                width
            } else {
                width - self.side.dimensions().0
            };
            let span = (room - 55.).clamp(280., 469.);
            let lines = ((s.chars().count() as f32 * 7.5) / (span - 30.))
                .ceil()
                .clamp(1., 3.);
            let h = 25. + 17. * lines;
            let y = height - 44. - h;
            let start = b.els.len();
            b.surface(39., y, span, h, 16., 0x28282a, 1., 0x393939);
            b.body(54., y + 11., span - 30., h - 20., s.clone());
            b.arrive("notice", start, 0.48);
        }
        b.actions.layer("power");
        let start = b.els.len();
        b.power_menu();
        b.arrive("service-menu", start, 0.32);
        b.switch_scope="transfer";
        b.actions.layer("transfer");
        let start = b.els.len();
        b.transfer_dialog();
        b.arrive("transfer", start, 0.38);
        b.switch_scope="mod";
        b.actions.layer("mod");
        let start = b.els.len();
        b.mod_pack_dialog();
        b.arrive("mod-pack", start, 0.38);
        b.actions.layer("offer");
        let start = b.els.len();
        b.app_offer();
        b.arrive("app-offer", start, 0.38);
        b.finish_switches(&self.focus);
        b.mouse_trail();
        if sliding || (b.animate_lens && w.is_visible() && !self.tray.as_ref().is_some_and(|t| t.parked())) {
            w.request_animation_frame();
        }
        let mut elements = b.els;
        // An occluding child doesn't count as a hovered root div. Track an
        // ongoing drag at window level even when the pointer leaves its track.
        elements.push(Self::pointer_input(cx).into_any_element());
        if self.field != Field::None {
            let view = cx.entity();
            let focus = self.focus.clone();
            elements.push(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                    },
                )
                .absolute()
                .size_full()
                .into_any_element(),
            );
        }
        let base = if style.material != crate::glass_backdrop::Material::Original {
            rgba(0)
        } else if style.light {
            rgb(0xe9f3fd)
        } else {
            rgb(0x09182c)
        };
        div()
            .relative()
            .track_focus(&self.focus)
            .capture_key_down(self.scene.switches.keys(self.field==Field::None && self.page!=Page::Editor))
            .tab_group()
            .on_key_down(cx.listener(Self::key))
            .bg(base)
            .size_full()
            .overflow_hidden()
            .font_family(self.scene.text_face)
            .child(rect(0., 0., width, height).children(elements))
    }
}
pub fn run() {
    std::panic::set_hook(Box::new(|p| {
        if let Some(loc) = p.location() {
            let _ = fs::write(
                store::root().join("failure.txt"),
                format!("{} {}", loc.file(), loc.line()),
            );
        }
    }));
    // A guest test must fail closed even if unpacked into the wrong folder.
    if std::env::var("RUST406_UI_CHECK").as_deref() == Ok("updates-only")
        && !crate::updates::isolated_guest()
    {
        return;
    }
    let bridge = match crate::classic::enter() {
        Ok(v) => v,
        Err(_) => return,
    };
    let Ok(mut incoming) = updates::handoff::Incoming::accept() else {
        return;
    };
    let recovering = std::env::args().nth(1).as_deref() == Some(updates::handoff::RECOVERY);
    crate::tunnel::wait_for_relaunch();
    let startup = std::env::args().nth(1).as_deref() == Some("--startup");
    let Some(singleton) = bridge.or_else(|| {
        crate::tray::Instance::first(incoming.is_none() && !recovering && !startup)
    }) else {
        if let Some(boot) = incoming {
            boot.busy()
        }
        return;
    };
    if let Some(boot) = incoming.as_mut()
        && boot.mount().is_err()
    {
        return;
    }
    let lock = std::rc::Rc::new(singleton);
    let instance = std::rc::Rc::downgrade(&lock);
    crate::updates::initialize();
    gpui_platform::application().run(move |cx| {
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let size = size(px(880.), px(680.));
        let bounds = restore_window_size(size, cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size),
                titlebar: Some(TitlebarOptions {
                    title: Some("Nespamfix · Rust 417".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |w, cx| {
                cx.new(|cx| {
                    let Ok(resume)=crate::classic::commit() else {std::process::exit(2)};
                    let mut view = Ui::new(cx,resume);
                    if let Some(boot) = incoming {
                        let valid =
                            !view.read_only_settings && Plan::read_settings(&view.conf).is_ok();
                        w.on_next_frame(move |_, cx| {
                            if !valid || !boot.frame() {
                                cx.quit()
                            }
                        });
                    }
                    if recovering {
                        view.log("Обновление не запустилось. Возвращена предыдущая версия.")
                    }
                    view.tray_panel.main = w.window_handle().downcast::<Ui>();
                    if let Some(tray) = view.tray.as_mut() {
                        tray.remember_main(w);
                    }
                    view.focus.focus(w, cx);
                    let close_owner=cx.weak_entity();
                    w.on_window_should_close(cx,move |w,app|{
                        let _=close_owner.update(app,|v:&mut Ui,cx|{
                            v.park_main(w,CloseIntent::NativeClose,cx);
                            cx.notify();
                        });
                        false
                    });
                    cx.observe_window_appearance(w, |v, w, cx| {
                        let light = matches!(w.appearance(), WindowAppearance::Light | WindowAppearance::VibrantLight);
                        v.scene.welcome.system_light = light;
                        if v.flag("followSystem") { v.conf["light"] = json!(light); }
                        v.refresh_glass(true);
                        cx.notify();
                    }).detach();
                    cx.observe_window_activation(w, |v, w, cx| {
                        v.scene.meter.foreground(w.is_window_active() && w.is_visible(), Instant::now());
                        if w.is_window_active() && v.refresh_glass(true) {
                            cx.notify();
                        }
                        if !w.is_window_active() {
                            v.scene.switches.cancel(w);
                            v.finish_drag(None, w, cx);
                        }
                    })
                    .detach();
                    cx.spawn(async move |this, cx| {
                        let mut animated = false;
                        let mut tick = Instant::now() - Duration::from_secs(1);
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(if animated { 32 } else { 125 }))
                                .await;
                            if this
                                .update(cx, |v: &mut Ui, cx| {
                                    animated = v.scene.animating && !v.tray.as_ref().is_some_and(|t| t.parked());
                                    if animated {
                                        cx.notify()
                                    }
                                    if tick.elapsed() < Duration::from_millis(235) {
                                        return;
                                    }
                                    tick = Instant::now();
                                    if let Some(tray) = v.tray.as_mut() {
                                        match tray
                                            .poll(instance.upgrade().is_some_and(|p| p.requested()))
                                        {
                                            crate::tray::Action::Popup(x, y) => {
                                                v.popup_tray(x, y, cx)
                                            }
                                            crate::tray::Action::Dns
                                            | crate::tray::Action::Vpn
                                            | crate::tray::Action::Exit
                                                if v.tray_modal() =>
                                            {
                                                if let Some(t) = v.tray.as_ref() {
                                                    t.reveal()
                                                }
                                                cx.activate(true);
                                                cx.notify()
                                            }
                                            crate::tray::Action::Dns => {
                                                v.show(Side::Tool(Tool::Dns));
                                                v.dns_load(false);
                                                cx.activate(true);
                                                cx.notify()
                                            }
                                            crate::tray::Action::Exit => {
                                                v.request_quit(false,cx);
                                                return;
                                            }
                                            crate::tray::Action::Vpn => {
                                                v.show(Side::Vpn);
                                                cx.activate(true);
                                                cx.notify()
                                            }
                                            crate::tray::Action::Open => {
                                                cx.activate(true);
                                                cx.notify()
                                            }
                                            _ => {}
                                        }
                                    }
                                    if v.scene.open_telegram {
                                        v.scene.open_telegram = false;
                                        if let Ok(url) = crate::tg::link(
                                            v.tg_port(),
                                            v.flag("tgWsProxyCheckUpdates"),
                                            false,
                                        ) {
                                            cx.open_url(&url);
                                        }
                                    }
                                    if v.poll(cx) {
                                        cx.notify()
                                    }
                                    if let Some(pending) = v.scene.updates.switch.take() {
                                        v.scene.updates.finish();
                                        if v.can_restart_client() && v.may_pass_to_new_client(cx) {
                                            let result=v.extra.owners.client_resume(&v.conf,v.extra.active_pid,v.tg_pid,v.port)
                                                .and_then(|resume|pending.queue(resume));
                                            match result {
                                                Ok(()) => cx.quit(),
                                                Err(e) => v.update_switch_error(e),
                                            }
                                        } else {
                                            v.update_switch_error(
                                                "Завершите операции с профилем перед переходом."
                                                    .into(),
                                            )
                                        }
                                    }
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                    view
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true)
    });
    drop(lock);
    updates::handoff::after_gui();
}

use crate::routing::{Mode, Plan};
impl Ui {
    fn edit_plan(&mut self, change: &str) {
        if self.busy {
            self.log("Дождитесь окончания операции");
            return;
        }
        let Some(mut plan) = self.editable_plan() else {
            return;
        };
        match change {
            "all" => plan.select(Mode::All),
            "kill" if plan.mode == Mode::OnlySelected => plan.kill_switch = !plan.kill_switch,
            "only" => plan.select(Mode::OnlySelected),
            "protect" => plan.protect_selected(),
            "except" => plan.select(Mode::ExceptSelected),
            "mtu" => plan.low_mtu = !plan.low_mtu,
            "sniff" => plan.sniff_domains = !plan.sniff_domains,
            "dns" => plan.google_dns = !plan.google_dns,
            path if plan.mode != Mode::All
                && crate::processes::local_image(path.trim_matches('"')).is_some() =>
            {
                let path = path.trim_matches('"');
                let name = crate::processes::local_image(path).unwrap();
                if !std::path::Path::new(path).is_file() {
                    self.log("Проверьте путь к EXE");
                    return;
                }
                if !plan
                    .applications
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(name))
                {
                    plan.applications.push(name.to_owned());
                }
                if plan.mode == Mode::OnlySelected
                    && !plan
                        .protected_paths
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(path))
                {
                    plan.protected_paths.push(path.to_owned());
                }
                self.app_icons.request(&self.tx,vec![path.to_owned()],false);
                self.search.clear();
            }
            name if crate::routing::app_name(name) => {
                if let Some(i) = plan
                    .applications
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(name))
                {
                    plan.applications.remove(i);
                    if plan.mode == Mode::OnlySelected {
                        plan.protected_paths.retain(|p| {
                            !crate::processes::local_image(p)
                                .is_some_and(|n| n.eq_ignore_ascii_case(name))
                        });
                    }
                } else {
                    if plan.mode == Mode::OnlySelected {
                        if let Ok(files) =
                            crate::processes::selected_images(&[name.to_owned()], &[])
                        {
                            plan.protected_paths.extend(files);
                        }
                    }
                    plan.applications.push(name.to_owned())
                }
                self.search.clear()
            }
            _ => {
                self.log("Укажите имя приложения с расширением .exe");
                return;
            }
        }
        self.commit_plan(plan);
    }
    fn check_plan(&mut self) {
        if self.validating {
            return;
        }
        let Some(a) = self.account.clone() else {
            return;
        };
        let Some(plan) = self.ready_plan(true) else {
            return;
        };
        let include = self.flag("useRouting");
        let feed = self.tx.clone();
        self.validating = true;
        std::thread::spawn(move || {
            let result = plan
                .build(
                    &a.sub.profiles[a.selected],
                    a.rules().filter(|_| include),
                    10800,
                    if plan.relay() { Some(10801) } else { None },
                )
                .and_then(|cfg| {
                    if plan.guarded() {
                        crate::tunnel::protected_roots(&plan)?;
                    }
                    let core=crate::updates::xray::SystemCore::verify()?;
                    crate::routing::validate_with(
                        &cfg,
                        &crate::geo::prepare_for(a.rules().filter(|_| include),core.dir())?,
                        &core,
                    )
                });
            let _ = feed.send(Event::Validation(result));
        });
    }
}
fn winter() -> bool {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(now: *mut SYSTEMTIME);
    }
    let mut now = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut now) }
    (now.wMonth == 12 && now.wDay >= 15) || (now.wMonth == 1 && now.wDay <= 14)
}

impl Ui {
    fn strategy_key(&self) -> &'static str {
        if self.conf["zapretGeneration"] == 2 {
            "strategyV2"
        } else {
            "strategy"
        }
    }
}
impl Ui {
    fn hours(&self) -> u64 {
        self.conf["subscriptionUpdateHours"]
            .as_u64()
            .unwrap_or(6)
            .clamp(1, 12)
    }
    fn maybe_refresh(&mut self) {
        if self.refreshing
            || self.busy
            || self.port.is_some()
            || self.recovering
            || !self.flag("autoUpdateSubscriptions")
            || self
                .refresh_check
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            return;
        }
        self.refresh_check = Some(Instant::now());
        let Some(account) = self.account.as_ref() else {
            return;
        };
        let source = account
            .groups()
            .filter_map(|g| g.due(self.hours()))
            .find(|s| !self.attempts.contains_key(*s))
            .map(str::to_owned);
        self.attempts
            .retain(|_, t| t.elapsed() < Duration::from_secs(900));
        let Some(source) = source else { return };
        self.update_subscriptions(vec![source], false);
    }
    fn commit_account(&mut self, a: Account) -> bool {
        if let Err(e) = a.save() {
            self.log(e);
            return false;
        }
        self.saved_servers(Some(a));
        true
    }
    fn local_rules(&mut self, key: &str, text: String, cx: &mut Context<Self>) {
        let Some((group, action)) = key[6..].split_once('-') else {
            return;
        };
        let Some(mut p) = self.editable_plan() else {
            return;
        };
        let list = match group {
            "direct" => &mut p.direct,
            "proxy" => &mut p.proxy,
            "block" => &mut p.block,
            _ => return,
        };
        if action == "copy" {
            cx.write_to_clipboard(ClipboardItem::new_string(list.join("\r\n")));
            self.log("Правила скопированы");
            return;
        }
        if self.busy {
            self.log("Дождитесь окончания операции");
            return;
        }
        if action == "clear" {
            list.clear()
        } else if action == "add" {
            if text.len() > 262144 || text.trim().is_empty() {
                self.log("Скопируйте список доменов или IP");
                return;
            }
            for rule in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
                if rule.len() > 1024
                    || rule.contains("://")
                    || rule.contains(char::is_control)
                    || list.len() >= 4096
                {
                    self.log("Проверьте список правил. Каждый домен или IP укажите с новой строки");
                    return;
                }
                if !list.iter().any(|r| r.eq_ignore_ascii_case(rule)) {
                    list.push(rule.to_owned())
                }
            }
        } else {
            return;
        }
        self.commit_plan(p);
    }
}
include!("ui_tray.rs");
include!("ui_power_menu.rs");
use transfer::strategies::labels as strategy_labels;
include!("ui_dialogs.rs");
include!("ui_pages.rs");
include!("ui_welcome.rs");
include!("ui_details.rs");
include!("ui_availability.rs");
include!("ui_monitor.rs");
include!("ui_report.rs");
include!("ui_library.rs");
include!("ui_mod_pack.rs");
include!("ui_editor.rs");
include!("ui_settings.rs");
include!("ui_updates.rs");
include!("ui_backups.rs");
include!("ui_service_updates.rs");
include!("ui_transfer.rs");
include!("ui_core.rs");
include!("ui_servers.rs");
include!("ui_steam.rs");
include!("ui_actions.rs");
include!("ui_drawer.rs");
include!("ui_vpn.rs");
include!("ui_disconnect.rs");
include!("ui_closing.rs");
include!("ui_subscriptions.rs");
#[path = "support403.rs"]
mod support403;
include!("ui_support.rs");
include!("ui_mod_standard.rs");
include!("ui_scene.rs");
include!("ui_glass.rs");
include!("ui_switch.rs");
include!("ui_response.rs");
include!("ui_home.rs");
include!("ui_scenario.rs");
include!("ui_home_update.rs");
include!("ui_scenario_dialog.rs");
include!("ui_scenario_apps.rs");
include!("ui_generation.rs");
include!("ui_tools.rs");
include!("ui_dns.rs");
include!("ui_desktop.rs");
include!("ui_sounds.rs");
include!("ui_hints.rs");
include!("ui_selection.rs");
