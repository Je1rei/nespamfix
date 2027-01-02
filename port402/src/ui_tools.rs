// Secondary panels. Work with drivers runs outside GPUI's event loop.
use crate::zapret::{self, Choice};
include!("ui_repair.rs");
include!("ui_conflicts.rs");
use std::sync::atomic::{AtomicBool, Ordering};
#[derive(Clone, Copy, PartialEq, Debug, Hash)]
enum Tool {
    Welcome,
    Startup,
    Presence,
    Hosts,
    HostsInfo,
    ResetHosts,
    Cities,
    Advanced,
    Repair,
    Servers,
    Versions,
    About,
    Support,
    Sbp,
    Standard,
    Recommended,
    Dns,
    DnsDetails,
    DnsReset,
    DnsCustom,
    Confirm,
    LongCheck,
    VideoHint,
    Conflicts,
    Mod,
}
impl Tool {
    fn title(self) -> &'static str {
        match self {
            Tool::Welcome => "Добро пожаловать",
            Tool::Startup => "Автозапуск",
            Tool::Presence => "Discord",
            Tool::Hosts => "Файлы hosts",
            Tool::HostsInfo => "Как работает hosts",
            Tool::ResetHosts => "Пересоздать файл hosts",
            Tool::Cities => "Положение ПК",
            Tool::Advanced => "Дополнительно",
            Tool::Repair => "Исправить службу",
            Tool::Servers => "Связь с серверами",
            Tool::Versions => "Версии и откат",
            Tool::About => "О проекте и авторах",
            Tool::Support => "Поддержать проект",
            Tool::Standard => "Стандартные моды",
            Tool::Recommended => "Рекомендуемые моды",
            Tool::Sbp => "Перевод по СБП",
            Tool::Dns => "Настройка DNS",
            Tool::DnsDetails => "Сервер DNS",
            Tool::DnsReset => "Сброс DNS",
            Tool::DnsCustom => "Свой DNS",
            Tool::Confirm => "Подтверждение",
            Tool::Conflicts => "Мешающие программы",
            Tool::VideoHint => "YouTube не грузится?",
            Tool::LongCheck => "Проверка продолжается",
            Tool::Mod => "Управление модом",
        }
    }
}
enum ZJob {
    Tray(u32, bool),
    Apply(Choice),
    RestartChecked(Choice, Option<u32>),
    Exclusion(zapret::exceptions::Edit, Option<u32>),
    Stop,
    Boot(Option<u32>, bool),
    HomeBarrier(u64),
    Check(Choice),
    Scan(Choice, bool, Option<Vec<share::Item>>),
    Steam(zapret::steam::Job, Arc<AtomicBool>),
    Compare(zapret::search::Request, Arc<AtomicBool>),
    Repair(Choice, Vec<Score>, Arc<AtomicBool>),
}
enum ExtraEvent {
    Report(bool, Result<std::path::PathBuf, String>),
    Updates(UpdateEvent),
    Backup(BackupEvent),
    Transfer(TransferEvent),
    StrategyHealth(u64, u8),
    RepairStatus(u64, Box<zapret::repair::Inspection>),
    LegacyFinished(Result<String, String>),
    Session(Box<search::Run>),
    IpList(Result<crate::ipsets::Download, String>),
    StockHosts(Result<(hosts::Stock, bool), String>),
    IpDetails(bool, Result<(usize, String), String>),
    CoreUpdate(CoreEvent),
    Servers(ServerEvent),
    Steam(SteamEvent),
    DnsCatalog(u32, Option<Result<String, String>>),
    DnsProgress(u64, Option<Box<dns::check::Report>>),
    DnsApplied(Result<dns::Outcome, String>),
    RecommendedDns(bool),
    ResetPreview(Vec<DnsResetItem>),
    ResetApplied(Result<String, String>),
    DnsState(Result<dns::State, String>),
    Message(String),
    Location(Option<(f64, f64)>),
    Welcome(Vec<(String, Result<(), String>)>),
    VersionStatus((String, Option<versions::Previous>)),
    MeterProgress(crate::ui_text::MeterJob, diagnostics::SpeedReading),
    MeterDetail(crate::ui_text::MeterJob, &'static str, String),
    Speed(crate::ui_text::MeterJob, Result<diagnostics::SpeedReading, String>, &'static str),
    Startup(Result<bool, String>),
    BootStatus(
        bool,
        Option<Choice>,
        Option<u32>,
        Option<Arc<zapret::matches::Rules>>,
        Option<String>,
    ),
    BootChanged(bool),
    Progress(String, bool),
    Scored(Value),
    Monitor(u64, Result<Box<monitor::View>, String>),
    Zap(
        Option<Arc<zapret::matches::Rules>>,
        Option<Choice>,
        Option<u32>,
        Result<String, String>,
        Option<String>,
    ),
}
struct Extra {
    report: Option<(bool, Arc<crate::support_report::Progress>)>,
    video_hint: Option<Instant>,
    generation: GenerationState,
    desk: DeskPanel,
    dns: DnsPanel,
    service: RepairPanel,
    conflict: ConflictUi,
    transition: &'static str,
    owners: Owners,
    zap: Sender<ZJob>,
    cancel: Arc<AtomicBool>,
    active: Option<Choice>,
    active_pid: Option<u32>,
    boot: Option<bool>,
    next_selection: Option<(Choice, share::Item)>,
    rules: Option<Arc<zapret::matches::Rules>>,
    working: bool,
    scanning: bool,
    scan_choice: Option<Choice>,
    scan_items: Vec<share::Item>,
    rows: Vec<(String, bool)>,
    measurements: Vec<Value>,
    saved_results: bool,
    result: String,
    best: Option<String>,
    confirm: (String, String, Side),
}
impl Extra {
    fn new(tx: Sender<Event>, owners: Owners,restart:Option<Choice>) -> Self {
        let shared = owners.zap.clone();
        let (zap, queue) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            let mut budget = zapret::search::RepairBudget::default();
            let mut on = false;
            let mut last_classic_pid = None;
            if let Ok(mut agent) = shared.lock() {
                let mut error = agent.attach_boot().err();
                if let Some(choice)=restart && error.is_none() && agent.state().is_none(){
                    error=agent.apply(choice).err().map(|e|format!("Не удалось восстановить Zapret после обновления. {e}"));
                }
                let state = agent.state();
                on = state.is_some();
                if tx
                    .send(Event::Extra(ExtraEvent::BootStatus(
                        agent.boot_enabled(),
                        state,
                        agent.pid(),
                        agent.report_rules(),
                        error,
                    )))
                    .is_err()
                {
                    return;
                }
            }
            loop {
                let mut best = None;
                let command = queue.recv_timeout(Duration::from_secs(1));
                let Ok(mut agent) = shared.lock() else { break };
                let result = match command {
                    Ok(ZJob::Steam(job, token)) => {
                        let send = |e| tx.send(Event::Extra(ExtraEvent::Steam(e))).is_ok();
                        let result = agent.steam_job(job, &token, |text| {
                            if !send(SteamEvent::Progress(text)) {
                                token.store(true, Ordering::Release)
                            }
                        });
                        let state = agent.state();
                        on = state.is_some();
                        if !send(SteamEvent::Done(
                            result,
                            state,
                            agent.pid(),
                            agent.report_rules(),
                        )) {
                            break;
                        }
                        continue;
                    }
                    Ok(ZJob::Compare(request, token)) => agent.compare(request, &token, |score| {
                        if tx
                            .send(Event::Extra(ExtraEvent::Session(Box::new(score))))
                            .is_err()
                        {
                            token.store(true, Ordering::Release)
                        }
                    }),
                    Ok(ZJob::Repair(before, name, token)) => {
                        agent.repair(before, name, &token, &mut budget)
                    }
                    Ok(ZJob::HomeBarrier(epoch)) => {
                        let _ = tx.send(Event::ScenarioReady(epoch));
                        continue;
                    }
                    Ok(ZJob::Exclusion(edit, pid)) => agent.edit_exclusion(edit, pid),
                    Ok(ZJob::RestartChecked(c, pid)) => agent.restart_checked(c, pid),
                    Ok(ZJob::Apply(c)) => agent.apply(c).map(|_| "Стратегия применена".to_owned()),
                    Ok(ZJob::Tray(expected, restart)) => match agent.state() {
                        Some(_) if agent.pid() != Some(expected) => {
                            Err("Экземпляр Zapret изменился".into())
                        }
                        Some(current) if restart => {
                            agent.apply(current).map(|_| "Zapret перезапущен".into())
                        }
                        Some(_) => agent.stop().map(|_| "Zapret остановлен".into()),
                        None => Err("Этот экземпляр Zapret уже завершился".into()),
                    },
                    Ok(ZJob::Stop) => agent.stop().map(|_| "Zapret остановлен".into()),
                    Ok(ZJob::Boot(expected, enable)) => {
                        let result = agent.set_boot(expected, enable);
                        let _ =
                            tx.send(Event::Extra(ExtraEvent::BootChanged(agent.boot_enabled())));
                        result
                    }
                    Ok(ZJob::Check(c)) => {
                        zapret::validate(c).map(|_| "Параметры приняты. Трафик не менялся".into())
                    }
                    Ok(ZJob::Scan(c, live, name)) => zapret::scan_selected(
                        c,
                        live,
                        name.clone(),
                        &flag,
                        |line, ok| {
                            if tx
                                .send(Event::Extra(ExtraEvent::Progress(line, ok)))
                                .is_err()
                            {
                                flag.store(true, Ordering::Release)
                            }
                        },
                        |row| {
                            if tx.send(Event::Extra(ExtraEvent::Scored(row))).is_err() {
                                flag.store(true, Ordering::Release)
                            }
                        },
                    )
                    .map(|winner| {
                        best = winner;
                        if name.as_ref().is_some_and(|v| v.len() == 1) && !live {
                            "Параметры стратегии приняты".to_string()
                        } else if name.as_ref().is_some_and(|v| v.len() == 1) {
                            "Проверка завершена".to_string()
                        } else if live {
                            "Подбор завершён".to_owned()
                        } else {
                            "Параметры выбранных стратегий приняты".to_owned()
                        }
                    }),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !on {
                            // Classic can start the service after the original migration.
                            // Retry only once per verified process, off the UI thread.
                            let pid = zapret::classic_pid();
                            if pid.is_none() || pid == last_classic_pid {
                                last_classic_pid = pid;
                                continue;
                            }
                            last_classic_pid = pid;
                            let error = agent.attach_boot().err();
                            let state = agent.state();
                            on = state.is_some();
                            if tx.send(Event::Extra(ExtraEvent::BootStatus(
                                agent.boot_enabled(), state, agent.pid(), agent.report_rules(), error,
                            ))).is_err() { break; }
                            continue;
                        }
                        if agent.state().is_some() { continue; }
                        last_classic_pid = None;
                        Err("Процесс Zapret завершился".to_owned())
                    }
                };
                let state = agent.state();
                on = state.is_some();
                if tx
                    .send(Event::Extra(ExtraEvent::Zap(
                        agent.report_rules(),
                        state,
                        agent.pid(),
                        result,
                        best,
                    )))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            report: None,
            video_hint: None,
            generation: Default::default(),
            desk: Default::default(),
            dns: Default::default(),
            service: Default::default(),
            conflict: Default::default(),
            transition: "Выполняется…",
            owners,
            zap,
            cancel,
            active: None,
            active_pid: None,
            boot: None,
            next_selection: None,
            rules: None,
            working: false,
            scanning: false,
            scan_choice: None,
            scan_items: vec![],
            rows: vec![],
            measurements: vec![],
            saved_results: false,
            result: String::new(),
            best: None,
            confirm: (String::new(), String::new(), Side::Off),
        }
    }
}
impl Drop for Extra {
    fn drop(&mut self) {
        if let Some((_, p)) = &self.report {
            p.cancel.store(true, Ordering::Release)
        }
        self.cancel.store(true, Ordering::Release)
    }
}

impl Ui {
    fn tg_port(&self) -> u16 {
        self.conf["tgPort"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p > 0)
            .unwrap_or(1443)
    }
    fn prompt(&mut self, text: impl Into<String>, action: &str) {
        self.extra.confirm = (text.into(), action.into(), self.side);
        self.show(Side::Tool(Tool::Confirm))
    }
    fn admin_prompt(&mut self) -> bool {
        // The isolated UI harness may inspect all previews, but cannot apply changes to Windows.
        if crate::updates::isolated_guest() {
            self.log("Системные действия отключены в проверке интерфейса");
            return false;
        }
        if crate::tunnel::admin() {
            return true;
        }
        self.prompt("Нужны права администратора. Перезапустить Rust-клиент? После перезапуска повторите действие.","elevate");
        false
    }
    fn tool_event(&mut self, e: ExtraEvent) {
        match e {
            ExtraEvent::StrategyHealth(epoch, mask) => self.strategy_health(epoch, mask),
            ExtraEvent::Session(session) => self.generation_update(*session),
            ExtraEvent::BootStatus(enabled, choice, pid, rules, error) => {
                self.extra.boot = Some(enabled);
                if pid.is_some() {
                    self.extra.active = choice;
                    self.extra.active_pid = pid;
                    self.extra.rules = rules;
                    self.status.1 = true;
                    self.scene.health.zapret_failed = false;
                    self.log("Служба Zapret уже работает");
                }
                if let Some(e) = error {
                    self.log(e)
                }
            }
            ExtraEvent::BootChanged(enabled) => {
                self.extra.boot = Some(enabled);
            }
            ExtraEvent::Startup(result) => match result {
                Ok(on) => self.extra.desk.autorun = Some(on),
                Err(e) => {
                    self.extra.desk.autorun = Some(desktop::registered());
                    self.log(e)
                }
            },
            ExtraEvent::Message(s) => self.log(s),
            ExtraEvent::Report(support, result) => self.report_ready(support, result),
            ExtraEvent::CoreUpdate(result) => self.core_received(result),
            ExtraEvent::Servers(result) => self.server_received(result),
            ExtraEvent::Welcome(rows) => {
                self.scene.welcome.results = rows;
                self.scene.welcome.busy = false;
            }
            ExtraEvent::Location(pos) => {
                self.scene.location_busy = false;
                if let Some((lat, lon)) = pos {
                    self.set_position(lat, lon, "Через Windows")
                } else {
                    self.log("Нет свежей позиции Windows. Можно выбрать город вручную.")
                }
            }
            ExtraEvent::StockHosts(result) => {
                self.scene.hosts_busy = false;
                let requested = std::mem::take(&mut self.scene.hosts_requested)
                    && self.side == Side::Tool(Tool::Advanced);
                match result {
                    Ok((list, needed)) => {
                        self.scene.hosts_available = needed;
                        self.scene.hosts_status = if needed {
                            "Есть обновление"
                        } else {
                            "Актуален"
                        }
                        .into();
                        self.scene.stock_hosts = list;
                        if requested {
                            self.confirm_stock_hosts();
                        }
                    }
                    Err(e) => {
                        self.scene.hosts_status = "Не удалось проверить".into();
                        if requested {
                            self.log(e);
                        }
                    }
                }
            }
            ExtraEvent::IpDetails(v2, result) => {
                if v2 == (self.conf["zapretGeneration"] == 2) && !self.scene.ip_refresh {
                    self.scene.ip_check = false;
                    match result {
                        Ok((n, date)) => {
                            self.scene.ip_lines = Some(n);
                            self.scene.ip_date = date;
                        }
                        Err(_) => {
                            self.scene.ip_lines = None;
                            self.scene.ip_date.clear();
                        }
                    }
                }
            }
            ExtraEvent::IpList(result) => {
                self.scene.ip_refresh = false;
                match result {
                    Ok(mut data) => {
                        let n = data.count;
                        self.scene.ip_failure = false;
                        if data.v2 != (self.conf["zapretGeneration"] == 2) {
                            self.log(format!("Список IP обновлён · {n} записей"));
                            return;
                        }
                        self.conf["fullIps"] = json!(true);
                        self.conf["allIps"] = json!(false);
                        self.save();
                        self.scene.ip_lines = Some(n);
                        self.refresh_ip_details();
                        if self.extra.active.is_some() {
                            if let Some(earlier) =
                                self.scene.pending_ip.take().filter(|p| p.v2 == data.v2)
                            {
                                data.before = earlier.before;
                            }
                            self.scene.pending_ip = Some(data);
                            self.scene
                                .scroll("sideTool(Advanced)")
                                .set_offset(point(px(0.), px(0.)));
                        }
                        self.log(format!("Список IP обновлён · {n} записей"))
                    }
                    Err(e) => {
                        self.scene.ip_failure = true;
                        self.log(e)
                    }
                }
            }
            ExtraEvent::Updates(e) => self.update_received(e),
            ExtraEvent::Backup(e) => self.receive_backup(e),
            ExtraEvent::Transfer(e) => self.transfer_received(e),
            ExtraEvent::VersionStatus((s, path)) => {
                self.scene.version_status = s;
                self.scene.previous = path;
                self.scene.checking_versions = false;
            }
            ExtraEvent::MeterProgress(job, reading) => {
                self.scene.meter.accept(&job, reading, false);
            }
            ExtraEvent::MeterDetail(job, route, detail) => {
                if !job.load(std::sync::atomic::Ordering::Acquire) {
                    self.append_event(format!("Замер · {route} · {detail}"));
                }
            }
            ExtraEvent::Speed(job, result, route) => {
                let automatic = self.scene.meter.background();
                let reading = result.as_ref().copied().unwrap_or_default();
                if !self.scene.meter.accept(&job, reading, true) {
                    return;
                }
                if let Err(e) = result {
                    let e = format!("{e} · {route}");
                    if automatic { self.record(e); } else { self.log(e); }
                    return;
                }
                let (down, up) = self.scene.meter.rates();
                let ms = reading.latency.map(|n| format!(" · {n} мс")).unwrap_or_default();
                let mut summary = if reading.download.is_none() && reading.upload.is_none() {
                    format!("Скорость недоступна{ms}")
                } else {
                    format!("Скорость  ↓ {down}  ↑ {up} Мбит/с{ms}")
                };
                if reading.via_selectel {
                    summary.push_str(" · загрузка Selectel");
                }
                if reading.via_libre {
                    summary.push_str(" · загрузка LibreSpeed по 1 МиБ");
                }
                if reading.short_upload {
                    summary.push_str(" · оценка отдачи по 128 КиБ");
                }
                summary.push_str(&format!(" · {route}"));
                if automatic { self.record(summary); } else { self.log(summary); }
            }
            ExtraEvent::RecommendedDns(found) => {
                let m = &mut self.scene.mods;
                m.reading = false;
                m.matched_dns = found;
                if found {
                    m.selected[1] = false;
                }
            }
            ExtraEvent::ResetPreview(entries) => {
                self.extra.dns.pending = false;
                self.extra.dns.reset = entries;
            }
            ExtraEvent::ResetApplied(result) => {
                self.extra.dns.pending = false;
                self.scene.updates.invalidate_local();
                self.dns_load(false);
                self.extra.dns.status = result.unwrap_or_else(|e| e);
                self.log(self.extra.dns.status.clone())
            }
            ExtraEvent::DnsState(r) => {
                self.scene.updates.invalidate_local();
                let net = &mut self.extra.dns;
                net.pending = false;
                match r {
                    Ok(s) => {
                        if s.recovery_available() {
                            net.status = "Смена DNS прервалась. Можно вернуть прежний DNS".into()
                        }
                        net.message = s.label();
                        net.state = Some(s);
                    }
                    Err(e) => {
                        net.message = "Повторить чтение".into();
                        net.state = None;
                        net.status = e.clone();
                        self.log(e)
                    }
                }
            }
            ExtraEvent::DnsCatalog(old, res) => {
                let net = &mut self.extra.dns;
                net.refreshing = false;
                if let Some(r) = res {
                    if old != dns::catalog::revision() {
                        net.cancel();
                        net.reports.clear()
                    }
                    net.status = r.unwrap_or_else(|e| e);
                    self.log(self.extra.dns.status.clone())
                }
            }
            ExtraEvent::DnsApplied(r) => self.dns_result(r),
            ExtraEvent::DnsProgress(id, next) => self.dns_progress(id, next),
            ExtraEvent::Scored(row) => self.extra.measurements.push(row),
            ExtraEvent::Progress(s, ok) => self.extra.rows.push((s, ok)),
            ExtraEvent::Steam(ev) => self.steam_received(ev),
            ExtraEvent::LegacyFinished(result) => {
                let text = result.unwrap_or_else(|e| e);
                self.extra.service.migrating = false;
                self.extra.service.result = text.clone();
                self.log(text);
                if self.side == Side::Tool(Tool::Repair) {
                    self.inspect_zapret()
                }
            }
            ExtraEvent::RepairStatus(id, info) => {
                if self.extra.service.epoch == id {
                    self.extra.service.inspecting = false;
                    self.extra.service.info = Some(*info)
                }
            }
            ExtraEvent::Monitor(seq, result) => self.monitor_received(seq, result),
            ExtraEvent::Zap(rules, state, pid, mut result, best) => {
                self.save_applied_selection(state.as_ref(), &mut result);
                self.extra.rules = rules;
                if self.page == Page::Monitor {
                    self.monitor_refresh(true);
                }
                let fresh_launch = pid.is_some()
                    && self.extra.active_pid != pid
                    && result.is_ok()
                    && state.as_ref().is_some_and(|s| s.v2)
                    && !self.extra.scanning
                    && self.extra.generation.search.is_none();
                if result.is_err()
                    && self
                        .scene
                        .flow
                        .stopping
                        .as_ref()
                        .is_some_and(|s| matches!(s.wait, Some(StopStep::Zapret)))
                {
                    self.scene.flow.stopping = None;
                }
                if self.extra.active_pid.is_some() && pid.is_none() && result.is_ok() {
                    self.status.1 = false;
                }
                self.extra.active_pid = pid;
                if state.is_none() {
                    self.extra.video_hint = None;
                }
                if fresh_launch
                    && !self.flag("youtubeWsModeTouched")
                    && zapret::modes::video(true) != 0
                {
                    let starts = self.conf["zapretV2SuccessfulStarts"]
                        .as_u64()
                        .unwrap_or(0)
                        .saturating_add(1);
                    self.conf["zapretV2SuccessfulStarts"] = starts.into();
                    self.save();
                    self.log("Если YouTube не грузится, выберите другой режим YouTube WS в «Сервисы → Дополнительно».");
                    if matches!(starts, 1 | 3) {
                        self.extra.video_hint = Some(Instant::now() + Duration::from_millis(2500));
                    }
                }
                self.scene.servers.trial.invalidate();
                let unexpected =
                    self.extra.active.is_some() && state.is_none() && !self.extra.working;
                if self.extra.generation.search.take().is_some() {
                    self.extra.generation.message = result.clone().unwrap_or_else(|e| e);
                }
                self.extra.generation.repair = None;
                if state.is_none() || result.is_ok() && self.scene.applying_extras {
                    self.scene.pending_ip = None;
                }
                self.scene.applying_extras = false;
                if state.is_none() || result.is_ok() && self.scene.mods.lists_restarting {
                    self.scene.mods.lists_dirty = false;
                }
                self.scene.mods.lists_restarting = false;
                self.scene
                    .health
                    .finish_zapret(state.is_some(), result.is_err(), unexpected);
                self.extra.active = state;
                self.extra.working = false;
                // Keep completed results when their dialog closes. A later close only
                // signals cancellation to the worker, never invalidates finished data.
                if self.extra.scanning
                    && (result.is_err() || self.extra.cancel.load(Ordering::Acquire))
                {
                    self.extra.measurements.clear();
                }
                self.extra.scanning = false;
                self.extra.best = best;
                let ok = result.is_ok();
                let s = result.unwrap_or_else(|e| e);
                if std::mem::take(&mut self.extra.service.busy) {
                    self.extra.service.result = s.clone();
                    if self.side == Side::Tool(Tool::Repair) {
                        self.inspect_zapret()
                    }
                }
                self.extra.result = s.clone();
                self.log(s);
                self.component_reply(Channel::Zapret,ok);
                if unexpected && !self.flag("notifyZapExit") {
                    self.flash = None
                }
            }
        }
    }
    fn zap_job(&mut self, job: ZJob) {
        if (self.scene.updates.stop.is_some() || self.scene.backups.busy)
            && !matches!(job, ZJob::Stop)
        {
            self.log("Дождитесь завершения установки или восстановления");
            return;
        }
        if matches!(job, ZJob::Check(_) | ZJob::Scan(_, false, _)) && !crate::tunnel::admin() {
            self.show(Side::Zapret);
            self.prompt("Даже для проверки параметров winws требует права администратора. Перезапустить клиент и вернуться в Zapret?","elevate");
            return;
        }
        if self.extra.working {
            self.log("Дождитесь окончания операции Zapret");
            return;
        }
        if matches!(
            job,
            ZJob::Apply(_) | ZJob::RestartChecked(_, _) | ZJob::Scan(_, true, _)
        ) {
            if !self.flag("enableZapret") {
                self.log("Включите компонент Zapret в настройках");
                return;
            }
            if self.extra.active.is_none() && self.status.1 {
                self.note("Уже работает другой Zapret. Rust-клиент не будет его останавливать. Проверка параметров доступна при работающей службе.");
                return;
            }
            if !self.admin_prompt() {
                return;
            }
        }
        let scan_choice = match &job {
            ZJob::Scan(c, _, _) => Some(c.clone()),
            _ => None,
        };
        let scan_items = match &job {
            ZJob::Scan(_, _, Some(items)) => items.clone(),
            _ => vec![],
        };
        self.extra.cancel.store(false, Ordering::Release);
        self.extra.transition = match &job {
            ZJob::Stop => "Выключается…",
            ZJob::Boot(..) => "Настройка службы…",
            ZJob::RestartChecked(..) => "Перезапускается…",
            ZJob::Exclusion(..) => "Обновление исключений…",
            ZJob::Apply(_) if self.extra.active.is_some() => "Перезапускается…",
            ZJob::Apply(_) => "Запускается…",
            ZJob::Scan(..) => "Подбор стратегии…",
            _ => "Проверяется…",
        };
        self.scene.health.zapret_launch_pending = matches!(
            job,
            ZJob::Apply(_) | ZJob::RestartChecked(..) | ZJob::Tray(_, true)
        );
        if self.extra.zap.send(job).is_err() {
            self.scene.health.finish_zapret(false, true, false);
            self.log("Управление Zapret недоступно");
            return;
        }
        self.extra.working = true;
        self.extra.scanning = scan_choice.is_some();
        self.extra.scan_choice = scan_choice;
        self.extra.scan_items = scan_items;
        self.extra.result = "Выполняется проверка…".into();
        self.extra.rows.clear();
        self.extra.measurements.clear();
        self.extra.saved_results = false;
        self.extra.best = None;
    }
    fn choose(&mut self, name: &str) {
        if !zapret::names(self.conf["zapretGeneration"] == 2).any(|s| s == name)
            && !(self.conf["zapretGeneration"] == 2
                && zapret::recipes::saved(&self.conf, name).is_some())
        {
            self.log("Выберите стратегию из каталога");
            return;
        }
        let key = self.strategy_key();
        self.conf[key] = json!(name);
        self.conf[if key == "strategyV2" {
            "customV2"
        } else {
            "customV1"
        }] = Value::Null;
        self.save();
        if self.extra.active.is_some() {
            self.log("Нажмите «Применить», чтобы сменить стратегию")
        } else {
            self.log("Стратегия сохранена")
        }
    }
    fn tool_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        let choice = Choice::from(&self.conf);
        match k {
            "conflicts" => self.show(Side::Tool(Tool::Conflicts)),
            "ack-conflicts" => self.acknowledge(false),
            "quiet-conflicts" => self.acknowledge(true),
            "wait-check" => self.show(Side::Off),
            "stop-check" if self.side == Side::Tool(Tool::LongCheck) => {
                if self.scene.flow.start.as_ref().is_some_and(|v| v.checking) {
                    self.home_power()
                } else {
                    self.show(Side::Off)
                }
            }
            "confirm" | "cancel-confirm" => {
                let (_, action, old) = self.extra.confirm.clone();
                if action == "inspect-accept" {
                    self.extra.confirm = (String::new(), String::new(), Side::Off);
                    if k != "confirm" {
                        self.scene.details.monitor.pending = None;
                    }
                }
                if action == "close-scenario-app" {
                    self.confirm_scenario_close(
                        k == "confirm" && self.side == Side::Tool(Tool::Confirm),
                    );
                    self.extra.confirm = (String::new(), String::new(), Side::Off);
                    self.show(old);
                    return;
                }
                if action == "legacy-accept" {
                    let accept = k == "confirm" && self.side == Side::Tool(Tool::Confirm);
                    self.extra.confirm = (String::new(), String::new(), Side::Off);
                    self.show(old);
                    self.finish_legacy_confirmation(accept);
                    return;
                }
                if action == "backup-restore-accepted" {
                    let accept = k == "confirm" && self.side == Side::Tool(Tool::Confirm);
                    self.extra.confirm = (String::new(), String::new(), Side::Off);
                    self.show(old);
                    self.confirm_restore(accept);
                    return;
                }
                if action == "home-install" {
                    let yes = k == "confirm" && self.side == Side::Tool(Tool::Confirm);
                    self.extra.confirm = (String::new(), String::new(), Side::Off);
                    self.show(old);
                    if yes {
                        self.install_for_home()
                    } else {
                        self.clear_home_steps();
                        self.log("Установка и запуск отменены")
                    }
                    return;
                }
                if action == "run-scenario-step" {
                    if k == "confirm" && self.side == Side::Tool(Tool::Confirm) {
                        self.open_step(cx)
                    } else {
                        self.clear_home_steps()
                    }
                    self.show(old);
                    return;
                }
                if k == "confirm"
                    && matches!(action.as_str(), "install-confirm" | "update-batch-go")
                {
                    // Consume this confirmation exactly once. Other exits cancel the prepared job in show().
                    self.extra.confirm = (String::new(), String::new(), Side::Off);
                }
                self.show(old);
                if k == "confirm" && !action.is_empty() {
                    self.click(&action, w, cx)
                }
            }
            "tg-port" => {
                if self.tg_owned || self.tg_busy {
                    self.log("Сначала остановите TgWsProxy");
                    return;
                }
                let Ok(port) = clip(cx).trim().parse::<u16>() else {
                    self.log("Скопируйте номер порта от 1 до 65535");
                    return;
                };
                if port == 0 {
                    self.log("Нулевой порт недопустим");
                    return;
                }
                self.conf["tgPort"] = json!(port);
                self.save();
                self.log("Новый порт будет использован при запуске")
            }
            "tg-reset" => self.prompt(
                "Создать новый секрет TgWsProxy? В Telegram потребуется добавить прокси заново.",
                "tg-rotate",
            ),
            "tg-copy" | "tg-rotate" => {
                if self.tg_busy || k == "tg-rotate" && self.tg_owned {
                    self.log("Сначала остановите прокси");
                    return;
                }
                match crate::tg::link(
                    self.tg_port(),
                    self.flag("tgWsProxyCheckUpdates"),
                    k == "tg-rotate",
                ) {
                    Ok(link) if k == "tg-copy" => {
                        cx.write_to_clipboard(ClipboardItem::new_string(link));
                        self.log("Ссылка с секретом скопирована. Не передавайте её другим.")
                    }
                    Ok(_) => self.log("Создан новый секрет"),
                    Err(e) => self.log(e),
                }
            }
            "toggle-z" => self.component_toggle(Channel::Zapret,false),
            "apply-z" if self.extra.active.is_none() => self.component_toggle(Channel::Zapret,false),
            "apply-z" => self.zap_job(ZJob::Apply(choice)),
            "check-z" => self.zap_job(ZJob::Check(choice)),
            "repair-z" | "repair-read" => {
                self.show(Side::Tool(Tool::Repair));
                if !self.extra.service.busy {
                    self.extra.service.result.clear();
                    self.inspect_zapret()
                }
            }
            "legacy-choose" => self.choose_legacy_folder(cx),
            "legacy-services" if self.side == Side::Tool(Tool::Repair) => {
                if let Err(e) = desktop::open_services() {
                    self.log(e)
                }
            }
            "repair-start" => self.repair_zapret(false),
            "repair-z-yes" => self.repair_zapret(true),
            "OpenYoutubeWs" => self.app_action("adv-youtube", w, cx),
            "quiet-ws" => {
                self.conf["youtubeWsModeTouched"] = true.into();
                self.save();
                self.show(Side::Off);
            }
            "later-ws" => self.show(Side::Off),
            "gamefilter" => {
                self.conf["gameFilter"] = json!((choice.games + 1) % 4);
                self.save()
            }
            "duplicate-strategy" => match zapret::strategy_text(&choice) {
                Ok(text) => {
                    self.scene.editor = Default::default();
                    self.reload_library();
                    self.scene.details.from_library = false;
                    self.content = text;
                    self.name = format!("{} · копия", choice.name);
                    self.kind = 0;
                    self.go(Page::Editor)
                }
                Err(e) => self.log(e),
            },
            "mod-menu" => {
                if self.name.is_empty() {
                    self.log("Сохраните файл с именем")
                } else {
                    self.show(Side::Tool(Tool::Mod))
                }
            }
            "activate-mod" | "exclude-mod" | "disable-mod" | "use-mod" => {
                if mods::read(&store::root(), self.kind, &self.name).as_deref()
                    != Ok(self.content.as_str())
                {
                    self.log("Сначала сохраните изменения и откройте мод");
                    return;
                }
                let enable = k != "disable-mod";
                let run = k == "use-mod" && self.kind == 0;
                match self.set_mod(
                    self.kind,
                    &self.name.clone(),
                    enable,
                    k == "exclude-mod",
                    enable && self.kind == 0,
                ) {
                    Err(e) => self.log(e),
                    Ok(()) => {
                        self.show(Side::Zapret);
                        if run {
                            self.zap_job(ZJob::Apply(Choice::from(&self.conf)))
                        }
                    }
                }
            }
            _ if k.starts_with("dns") || k.starts_with("flush") || k == "OpenDns" => {
                self.dns_action(k, cx)
            }
            _ => self.desktop_action(k),
        }
    }
}

impl Board<'_, '_, '_> {
    fn option(&mut self, y: f32, title: &str, detail: &str, action: &str) {
        self.card(16., y, 318., 53.);
        self.title(31., y + 6., 268., title.to_owned());
        self.sub(31., y + 26., 266., detail.to_owned());
        self.icon(303., y + 20., 13., "ChevronRight");
        self.hit(16., y, 318., 53., action);
    }
    fn switch_row(&mut self, y: f32, name: &str, key: &str) {
        self.title(27., y + 8., 229., name.to_owned());
        self.toggle(274., y + 6., self.ui.flag(key), &format!("flag:{key}"));
        self.hit_row(16., y, 318., 38., 250., format!("flag:{key}"))
    }
    fn tg_panel(&mut self) -> f32 {
        let u = self.ui;
        self.section(24., 14., "ЛОКАЛЬНЫЙ ПРОКСИ");
        self.card(16., 36., 318., 72.);
        self.icon(31., 60., 20., "TelegramLogoIcon");
        self.title(
            64.,
            48.,
            260.,
            if u.tg_busy {
                "Подождите…"
            } else if u.tg_owned {
                "Работает"
            } else if u.status.2 {
                "Другая копия запущена"
            } else {
                "Выключен"
            },
        );
        self.sub(
            64.,
            73.,
            252.,
            format!(
                "{} · порт {}",
                crate::tg_profile::bind(&u.conf),
                u.tg_port()
            ),
        );
        self.button(
            16.,
            120.,
            318.,
            if u.outside_tg() {
                "Показать конфликт"
            } else if u.tg_owned {
                "Выключить прокси"
            } else {
                "Запустить прокси"
            },
            "runtg",
        );
        self.option(
            167.,
            "Изменить порт",
            "Скопируйте номер и нажмите сюда",
            "tg-port",
        );
        self.switch_row(238., "Проверять обновления", "tgWsProxyCheckUpdates");
        self.section(24., 300., "ПОДКЛЮЧЕНИЕ TELEGRAM");
        self.paragraph(24.,329.,301.,93.,"Запустите прокси и скопируйте личную ссылку. Откройте её в Telegram на этом ПК и подтвердите подключение.");
        self.button(16., 425., 318., "Скопировать ссылку tg://", "tg-copy");
        self.button(16., 469., 318., "Сменить секрет", "tg-reset");
        self.button(16., 525., 318., "Диагностика подключения", "checks");
        580.
    }
    fn zap_panel(&mut self) -> f32 {
        let u = self.ui;
        let c = Choice::from(&u.conf);
        let x = &u.extra;
        let external = u.outside_z();
        let state = if let Some(active) = &x.active {
            strategy_labels::Row::choice(active).title(&u.conf, active.label())
        } else if external {
            "Другая установка запущена".into()
        } else {
            "Выключен".into()
        };
        self.section(24., 14., "СОСТОЯНИЕ");
        self.card(16., 36., 318., 64.);
        self.icon(31., 57., 20., "Zap");
        self.title(63., 43., 251., state);
        self.sub(
            63.,
            66.,
            260.,
            if external {
                "Управляется другой программой"
            } else {
                "При выходе процесс остановится"
            },
        );
        if !external {
            if x.active.is_some() {
                self.button(16., 110., 150., "Выключить", "toggle-z");
                self.button(174., 110., 160., "Применить", "apply-z");
            } else {
                self.button(
                    16.,
                    110.,
                    318.,
                    if x.working {
                        "Подождите…"
                    } else {
                        "Запустить Zapret"
                    },
                    "apply-z",
                );
            }
        } else {
            self.button(16., 110., 318., "Показать конфликт", "conflicts")
        }
        self.section(24., 161., "НАСТРОЙКИ СТРАТЕГИИ");
        self.option(
            185.,
            "Стратегия",
            &strategy_labels::Row::choice(&c).title(&u.conf, c.label()),
            "stock-z",
        );
        self.option(
            245.,
            "Игровой фильтр",
            ["Выключен", "Только TCP", "Только UDP", "TCP и UDP"][c.games as usize],
            "gamefilter",
        );
        self.option(
            306.,
            "Обход по IP-адресам",
            if c.any {
                "Все IP"
            } else if c.full {
                "По списку"
            } else {
                "Нет"
            },
            "advanced",
        );
        if zapret::modes::video(c.v2) != 0 {
            self.option(
                360.,
                "Режим YouTube WS",
                zapret::modes::VIDEO_NAMES[c.video as usize],
                "adv-youtube",
            );
        } else {
            self.option(
                360.,
                "Версия компонента",
                if c.v2 {
                    "Zapret 2 · изменить"
                } else {
                    "Zapret 1 · изменить"
                },
                "settings",
            )
        }
        self.button(16., 416., 154., "Проверить", "check-z");
        self.button(178., 416., 156., "Подобрать", "scan-z");
        self.button(
            16.,
            458.,
            318.,
            "Скопировать стратегию в редактор",
            "duplicate-strategy",
        );
        self.option(
            504.,
            "Списки и исключения",
            &format!("Подключено списков · {}", c.lists.len() + c.exclude.len()),
            "files1",
        );
        if !x.result.is_empty() {
            self.paragraph(24., 570., 299., 102., x.result.clone())
        }
        690.
    }
    fn tools(&mut self, t: Tool) -> f32 {
        let u = self.ui;
        let x = &u.extra;
        match t {
            Tool::Hosts
            | Tool::Cities
            | Tool::Advanced
            | Tool::Versions
            | Tool::About
            | Tool::Support
            | Tool::Sbp => self.preferences_panel(t),
            Tool::Startup | Tool::Welcome | Tool::Presence => self.desktop_panel(t),
            Tool::Dns | Tool::DnsDetails => self.dns_view(t == Tool::DnsDetails),
            Tool::DnsCustom => self.custom_dns(),
            Tool::DnsReset => self.dns_reset_panel(),
            Tool::Repair => self.repair_panel(),
            Tool::Standard => self.standard_mods(),
            Tool::HostsInfo => self.hosts_info(),
            Tool::ResetHosts => self.hosts_reset(),
            Tool::Recommended => self.recommended_mods(),
            Tool::Servers => self.server_panel(),
            Tool::Conflicts => self.conflict_panel(),
            Tool::VideoHint => {
                self.paragraph(24.,20.,302.,135.,"Если ролики останавливаются на загрузке, попробуйте другой режим YouTube WS. Его можно изменить в разделе «Сервисы → Дополнительно».");
                self.button(16., 160., 318., "Открыть настройку", "adv-youtube");
                self.button(16., 204., 98., "Позже", "later-ws");
                self.button(121., 204., 213., "Больше не показывать", "quiet-ws");
                260.
            }
            Tool::LongCheck => {
                self.paragraph(24.,20.,302.,172.,"Отменить запуск можно здесь или в «Сервисах». Чтобы пропустить общую проверку перед запуском, откройте «Настройки» и выберите «Быстро» в разделе «Запуск сервисов».");
                self.title(25., 199., 232., "Больше не показывать");
                self.toggle(279., 196., !u.flag("remindServices"), "flag:remindServices");
                self.hit_row(16., 191., 318., 36., 254., "flag:remindServices");
                self.button(16., 244., 132., "Понятно", "wait-check");
                self.button(156., 244., 178., "Отменить запуск", "stop-check");
                295.
            }
            Tool::Confirm => {
                self.paragraph(24., 26., 302., 172., x.confirm.0.clone());
                self.button(16., 204., 154., "Продолжить", "confirm");
                self.button(178., 204., 156., "Отмена", "cancel-confirm");
                260.
            }
            Tool::Mod => {
                self.title(24., 18., 312., u.name.clone());
                self.paragraph(24.,60.,300.,94.,"Стратегии проверяются по каталогу выбранной версии. После изменения списков заново примените стратегию.");
                if u.kind < 2 {
                    if u.kind == 0 {
                        self.button(
                            16.,
                            160.,
                            318.,
                            "Использовать и запустить Zapret",
                            "use-mod",
                        );
                        self.button(16., 204., 318., "Выбрать без запуска", "activate-mod")
                    } else {
                        self.button(16., 160., 318., "Использовать в Zapret", "activate-mod");
                        self.button(16., 204., 318., "Добавить в исключения", "exclude-mod")
                    }
                    self.button(16., 248., 318., "Отключить", "disable-mod")
                }
                if u.kind == 2 {
                    self.button(16., 160., 318., "Управление hosts…", "hosts")
                }
                self.button(16., 300., 318., "Экспортировать .netfix-mod", "export-mod");
                self.button(16., 344., 318., "Переместить в архив…", "archive-mod");
                400.
            }
        }
    }
}
