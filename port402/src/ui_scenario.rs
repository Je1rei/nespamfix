use crate::scenario::{self, Channel, Scenario, Start as StartStep, Stop as StopStep, Targets, Watch};
use std::collections::VecDeque;

#[derive(Clone)]
struct StopIntent {
    config: Scenario,
    ids: scenario::InstanceIds,
    restart: bool,
    enabled: scenario::Group,
}
struct Stopping {
    intent: StopIntent,
    selected: scenario::Group,
    steps: VecDeque<StopStep>,
    wait: Option<StopStep>,
    due: Instant,
    custom: bool,
}
struct ScenarioApprovals([scenario::approval::Local; 5]);
impl Default for ScenarioApprovals {
    fn default() -> Self {
        Self(Channel::ALL.map(scenario::approval::Local::for_channel))
    }
}
#[derive(Default)]
struct HomeFlow {
    epoch: u64,
    start: Option<HomeStart>,
    stopping: Option<Stopping>,
    menu: Option<(f32, f32)>,
    menu_focus: scenario::MenuFocus,
    external: bool,
    close_request: Option<(Watch, Vec<review::Row>)>,
    steps: VecDeque<StartStep>,
    step_due: Option<Instant>,
    pending: Option<StartStep>,
    programs: Vec<(Channel,String, std::process::Child)>,
    approved: ScenarioApprovals,
    channel: Channel,
    request: Option<(Channel, bool, bool)>,
    watched_channels: Vec<Channel>,
    triggers: VecDeque<Channel>,
    background: bool,
    watched: Vec<Watch>,
    watch_at: Option<Instant>,
    watching: bool,
    edges: scenario::Edges,
}
struct HomeStart {
    epoch: u64,
    targets: Targets,
    required: Targets,
    before: scenario::InstanceIds,
    at: Instant,
    cancel: Arc<AtomicBool>,
    plan: Option<(updates::home::Plan, ServiceRestart)>,
    installing: bool,
    settings: Value,
    checking: bool,
    remind_at: Option<Instant>,
    acknowledgements: usize,
    automatic: bool,
}

impl Ui {
    fn scenario(&self) -> Scenario {
        Channel::Shared.plan(&self.conf)
    }
    fn service_ids(&self) -> scenario::InstanceIds {
        scenario::InstanceIds {
            zap: self
                .extra
                .active_pid
                .filter(|_| self.extra.active.is_some()),
            tg: self.tg_pid.filter(|_| self.tg_owned),
        }
    }
    fn enabled_services(&self) -> scenario::Group {
        scenario::Group {
            zap: self.flag("enableZapret"),
            tg: self.flag("enableTgWsProxy"),
        }
    }
    fn power_action(&self) -> scenario::MainAction {
        scenario::main_action(
            self.enabled_services(),
            self.service_ids().group(),
            self.flag("enableVpn") || self.vpn_active,
        )
    }
    fn targets(&self) -> Targets {
        let missing = self.enabled_services().missing(self.service_ids().group());
        Targets {
            zap: missing.zap && !self.outside_z(),
            tg: missing.tg && !self.outside_tg(),
            vpn: self.power_action() == scenario::MainAction::Vpn
                && self.account.is_some()
                && self.port.is_none()
                && !self.vpn_active,
        }
    }
    fn owned(&self) -> Targets {
        Targets {
            zap: self.extra.active.is_some(),
            tg: self.tg_owned,
            vpn: self.vpn_active,
        }
    }
    fn home_power(&mut self) {
        if self.scene.flow.start.is_some() {
            self.cancel_home();
            return;
        }
        if self.busy
            || self.tg_busy
            || self.extra.working
            || self.extra.dns.pending
            || self.scene.flow.stopping.is_some()
            || self.scene.flow.external
        {
            return;
        }
        match self.power_action() {
            scenario::MainAction::Stop => self.group_command(false),
            scenario::MainAction::Connect(_) => self.begin_home(false),
            scenario::MainAction::Vpn if self.vpn_active => self.start_review(None),
            scenario::MainAction::Vpn => self.begin_home(false),
            scenario::MainAction::Settings => {
                self.log("Включите компонент в настройках");
                self.show(Side::Settings(0))
            }
        }
    }
    fn group_command(&mut self, restart: bool) {
        if self.busy
            || self.tg_busy
            || self.extra.working
            || self.extra.dns.pending
            || self.scene.flow.start.is_some()
            || self.scene.flow.stopping.is_some()
            || self.tray_modal()
            || self.recovering
            || self.scene.core.changing
            || self.scene.servers.trial.cancel.is_some()
        {
            return;
        }
        let enabled = self.enabled_services();
        let ids = self.service_ids();
        if restart {
            if !enabled.any() {
                self.log("Выберите Zapret или TgWsProxy в настройках");
                self.show(Side::Settings(0));
                return;
            }
            if enabled.zap && self.outside_z() || enabled.tg && self.outside_tg() {
                self.show(Side::Tool(Tool::Conflicts));
                return;
            }
            if enabled.zap && !self.admin_prompt() {
                return;
            }
        }
        self.clear_home_steps();
        if restart && !ids.group().any() {
            self.begin_home(false);
            return;
        }
        let config = if restart {
            Scenario::default()
        } else {
            self.scenario()
        };
        // Only a separate, explicit Rust VPN step requests disconnect. The
        // ordinary WPF stop/restart actions never change the active VPN.
        let vpn = self.vpn_active && config.stop.contains(&StopStep::Vpn);
        let intent = StopIntent {
            config,
            ids,
            restart,
            enabled,
        };
        if vpn {
            self.start_review(Some(intent))
        } else {
            self.stop_owned_services(intent)
        }
    }
    fn stop_owned_services(&mut self, intent: StopIntent) {
        if self.scene.flow.channel!=Channel::Shared && !intent.config.stop.is_empty() {
            self.record(format!("Сценарий {} · после выключения",self.scene.flow.channel.label()));
        }
        let selected = intent.ids.group().stop(&intent.config, intent.restart);
        if !intent.ids.still_same(selected, self.service_ids()) {
            self.log("Состав работающих служб изменился. Повторите действие");
            return;
        }
        let custom = !intent.config.stop.is_empty();
        let mut steps = if custom {
            VecDeque::from(intent.config.stop.clone())
        } else {
            VecDeque::from([StopStep::Zapret, StopStep::Telegram])
        };
        steps.retain(|s| match s {
            StopStep::Zapret => selected.zap,
            StopStep::Telegram => selected.tg,
            StopStep::Vpn => false,
            _ => true,
        });
        self.scene.flow.stopping = Some(Stopping {
            intent,
            selected,
            steps,
            wait: None,
            due: Instant::now(),
            custom,
        });
        self.advance_stopping();
    }
    fn advance_stopping(&mut self) {
        if self.extra.working
            || self.tg_busy
            || self.busy
            || self.scene.flow.stopping.is_none()
            || self.scene.flow.close_request.is_some()
            || self.scene.flow.external
            || self.tray_modal()
        {
            return;
        }
        let mut work = self.scene.flow.stopping.take().unwrap();
        let ids = self.service_ids();
        if let Some(step) = work.wait.take() {
            let failed = match step {
                StopStep::Zapret => ids.zap.is_some() || self.extra.active.is_some(),
                StopStep::Telegram => ids.tg.is_some() || self.tg_owned,
                _ => false,
            };
            if failed {
                self.log("Не удалось подтвердить остановку. Проверьте раздел «Сервисы»");
                return;
            }
        }
        if work.due > Instant::now() && !work.steps.is_empty() {
            self.scene.flow.stopping = Some(work);
            return;
        }
        let Some(step) = work.steps.pop_front() else {
            if work.intent.restart {
                if !work.intent.ids.stopped(work.selected, ids)
                    || ids.group().any()
                    || work.intent.enabled != self.enabled_services()
                    || self.tray_modal()
                {
                    self.log("Состояние служб изменилось. Перезапуск отменён");
                    return;
                }
                self.begin_home(false);
            }
            return;
        };
        match &step {
            StopStep::Zapret => {
                if ids.zap.is_none() || ids.zap != work.intent.ids.zap {
                    self.log("Экземпляр Zapret изменился. Остановка отменена");
                    return;
                }
                self.zap_job(ZJob::Tray(ids.zap.unwrap(), false));
                if !self.extra.working {
                    return;
                }
                work.wait = Some(step);
            }
            StopStep::Telegram => {
                if ids.tg.is_none() || ids.tg != work.intent.ids.tg {
                    self.log("Экземпляр TgWsProxy изменился. Остановка отменена");
                    return;
                }
                self.tg_busy = self
                    .commands
                    .send(Cmd::TrayTelegram(ids.tg.unwrap(), false))
                    .is_ok();
                if !self.tg_busy {
                    self.log("TgWsProxy недоступен");
                    return;
                }
                work.wait = Some(step);
            }
            StopStep::Close(which) => {
                self.scene.flow.external = true;
                let tx = self.tx.clone();
                let which = which.clone();
                let epoch = self.scene.flow.epoch;
                std::thread::spawn(move || {
                    let list = review::scenario_rows(&which);
                    let _ = tx.send(Event::ScenarioClose(epoch, which, list));
                });
            }
            StopStep::Program(path) => {
                let mut asked = false;
                let channel=self.scene.flow.channel;
                for (owner,file, child) in &mut self.scene.flow.programs {
                    if *owner!=channel {continue}
                    if file.eq_ignore_ascii_case(path) && matches!(child.try_wait(), Ok(None)) {
                        ask_child_to_close(child);
                        asked = true;
                    }
                }
                if !asked {
                    self.log("Своего окна нет. Для программы, открытой через Проводник, добавьте «Закрыть другую программу…»");
                }
                self.scene
                    .flow
                    .programs
                    .retain_mut(|(_, _, child)| matches!(child.try_wait(), Ok(None)));
            }
            StopStep::Vpn => unreachable!(),
        }
        if work.custom {
            work.due = Instant::now() + Duration::from_millis(500)
        }
        self.scene.flow.stopping = Some(work);
    }
    fn clear_home_steps(&mut self) {
        let flow = &mut self.scene.flow;
        if let Some(req) = flow.start.take() {
            req.cancel.store(true, Ordering::Release)
        }
        flow.steps.clear();
        flow.channel = Channel::Shared;
        flow.request = None;
        flow.step_due = None;
        flow.pending = None;
        flow.external = false;
        flow.close_request = None;
        flow.epoch = flow.epoch.wrapping_add(1)
    }
    fn begin_home(&mut self, automatic: bool) {
        if self.scene.flow.stopping.is_some()
            || self.scene.updates.stop.is_some()
            || self.busy
            || self.tg_busy
            || self.extra.working
            || self.extra.dns.pending
            || self.recovering
            || self.scene.flow.start.is_some()
        {
            return;
        }
        if let scenario::MainAction::Connect(missing) = self.power_action()
            && (missing.zap && self.outside_z() || missing.tg && self.outside_tg())
        {
            if !automatic {
                self.show(Side::Tool(Tool::Conflicts))
            }
            return;
        }
        let targets = self.targets();
        if !targets.any() {
            if !automatic {
                self.show(
                    if !self.status.1 && !self.status.2 && self.flag("enableVpn") {
                        Side::Vpn
                    } else {
                        Side::Services
                    },
                )
            }
            return;
        }
        if targets.vpn && self.ready_plan(!automatic).is_none() {
            return;
        }
        if (targets.zap || targets.vpn) && !crate::tunnel::admin() {
            if automatic {
                self.log("Для запуска по программе откройте Nespamfix с правами администратора")
            } else {
                self.prompt("Для запуска компонентов нужны права администратора. Перезапустить Nespamfix? После перезапуска откройте «Сервисы» и повторите запуск.","elevate-home")
            }
            return;
        }
        self.clear_home_steps();
        let epoch = self.scene.flow.epoch;
        let full = self.flag("fullMode");
        let v2 = Choice::from(&self.conf).v2;
        let need_files = targets.zap && !self.scene.installed[usize::from(v2)]
            || targets.tg && !self.scene.installed[2];
        let checking = full || need_files && !automatic && !updates::isolated_guest();
        let enabled = self.enabled_services();
        self.scene.flow.start = Some(HomeStart {
            epoch,
            targets,
            before: self.service_ids(),
            required: Targets {
                zap: enabled.zap,
                tg: enabled.tg,
                vpn: targets.vpn,
            },
            at: Instant::now(),
            cancel: Arc::new(AtomicBool::new(false)),
            installing: false,
            plan: None,
            settings: self.conf.clone(),
            checking,
            remind_at: (checking && !automatic && self.flag("remindServices"))
                .then(|| Instant::now() + Duration::from_secs(10)),
            acknowledgements: 0,
            automatic,
        });
        if checking {
            let kinds = updates::home::selected(
                if full { enabled.zap } else { targets.zap },
                v2,
                if full { enabled.tg } else { targets.tg },
            );
            if !kinds.is_empty() && !updates::isolated_guest() {
                self.begin_preflight(epoch, kinds, full)
            } else {
                self.validate_for_home(epoch)
            }
        } else {
            self.checked_start(epoch, Ok(()))
        }
    }
    fn checked_start(&mut self, epoch: u64, result: Result<(), String>) {
        let Some(mut req) = self.scene.flow.start.take() else {
            return;
        };
        if req.epoch != epoch {
            self.scene.flow.start = Some(req);
            return;
        }
        if self.side == Side::Tool(Tool::LongCheck) {
            self.show(Side::Off)
        }
        if let Err(e) = result {
            self.log(format!("Запуск отменён. {e}"));
            return;
        }
        if !self.preflight_current(&req) {
            self.log("Параметры изменились. Повторите запуск в «Сервисах»");
            return;
        }
        if req.checking {
            self.log("Файлы и параметры выбранных компонентов проверены")
        }
        req.checking = false;
        let t = req.targets;
        if t.zap {
            self.zap_job(ZJob::Apply(Choice::from(&self.conf)));
            if !self.extra.working || self.extra.zap.send(ZJob::HomeBarrier(epoch)).is_err() {
                self.log("Не удалось начать запуск Zapret");
                return;
            }
            req.acknowledgements += 1;
        }
        if t.tg {
            self.tg_busy = self
                .commands
                .send(Cmd::Telegram(
                    true,
                    self.flag("tgWsProxyCheckUpdates"),
                    self.tg_port(),
                    self.flag("tgNoTls"),
                    self.tg_preset(),
                    crate::tg_profile::bind(&self.conf),
                ))
                .is_ok();
            if !self.tg_busy {
                self.log("Не удалось начать запуск TgWsProxy");
                return;
            }
        }
        if t.vpn {
            self.switch_vpn();
            if !self.busy {
                return;
            }
        }
        if t.tg || t.vpn {
            if self.commands.send(Cmd::HomeBarrier(epoch)).is_err() {
                self.log("Нет связи с компонентами");
                return;
            }
            req.acknowledgements += 1;
        }
        self.scene.flow.start = Some(req)
    }
    fn scenario_ready(&mut self, epoch: u64) {
        // Each queue posts this only after its preceding command has replied.
        // Status samples and autonomous recovery never advance the scenario.
        let Some(req) = &mut self.scene.flow.start else {
            return;
        };
        if req.epoch != epoch || req.checking {
            return;
        }
        req.acknowledgements = req.acknowledgements.saturating_sub(1);
        if req.acknowledgements > 0 {
            return;
        }
        let req = self.scene.flow.start.take().unwrap();
        if req.cancel.load(Ordering::Acquire) {
            let ids = req.before.just_started(req.targets, self.service_ids());
            self.log("Запуск отменён. Возвращаю прежнее состояние компонентов.");
            if ids.group().any() {
                self.stop_owned_services(StopIntent {
                    ids,
                    config: Scenario::default(),
                    restart: false,
                    enabled: self.enabled_services(),
                });
            }
            return;
        }
        if !req.required.reached(self.owned()) || self.recovering {
            let missed = req.required.remaining(self.owned());
            let missing = [
                (missed.zap, "Zapret"),
                (missed.tg, "TgWsProxy"),
                (missed.vpn || self.recovering, "VPN"),
            ]
            .into_iter()
            .filter_map(|(off, name)| off.then_some(name))
            .collect::<Vec<_>>()
            .join(", ");
            self.log(format!(
                "Сценарий приостановлен. Нет подключения к {missing}"
            ));
            return;
        }
        if req.targets.tg
            && self.tg_owned
            && !self.flag("noTelegramWindow")
            && !updates::isolated_guest()
            && !req.automatic
        {
            self.scene.open_telegram = true;
        }
        let scenario = Scenario::load(&req.settings["buttonScenario"]);
        if scenario != self.scenario() {
            self.log("Схема изменилась во время запуска");
            return;
        }
        // Only a local, explicitly approved step can run without a prompt.
        // Imported settings never contain grants or executable fingerprints.
        self.scene.flow.background = req.automatic;
        self.scene.flow.steps = scenario
            .start
            .into_iter()
            .filter(|s| {
                !req.automatic
                    || matches!(s, StartStep::Telegram)
                    || self.scene.flow.approved.0[Channel::Shared.index()].find(s).is_some()
            })
            .collect();
        self.scene.flow.step_due = Some(Instant::now() + Duration::from_millis(800));
    }
    fn scenario_tick(&mut self) {
        self.advance_stopping();
        if self.extra.video_hint.is_some_and(|t| t <= Instant::now())
            && self.side == Side::Off
            && self.page == Page::Home
            && self.scene.flow.start.is_none()
            && !self.scene.log_slide.present()
            && !self.extra.working
        {
            self.extra.video_hint = None;
            if self.extra.active.as_ref().is_some_and(|c| c.v2)
                && !self.flag("youtubeWsModeTouched")
            {
                self.show(Side::Tool(Tool::VideoHint));
            }
        }
        if self.side == Side::Off
            && self.page == Page::Home
            && let Some(s) = self.scene.flow.start.as_mut()
            && s.checking
            && s.remind_at.is_some_and(|at| Instant::now() >= at)
        {
            s.remind_at = None;
            self.show(Side::Tool(Tool::LongCheck));
        }
        if !self.scene.flow.triggers.is_empty() && !self.group_locked()
            && self.scene.flow.menu.is_none() && !self.scene.transfer.visible
            && !self.scene.mod_dialog.visible && !self.refreshing && !self.scene.backups.busy {
            let channel = self.scene.flow.triggers.pop_front().unwrap();
            if channel != Channel::Shared {
                self.component_toggle(channel, true);
            } else if matches!(self.power_action(),scenario::MainAction::Connect(_) | scenario::MainAction::Vpn)
                && self.port.is_none() && self.targets().can_trigger(self.guard) {
                self.begin_home(true);
            }
        }
        let mut watched = Vec::new();
        let mut channels = Vec::new();
        for channel in Channel::ALL {
            if channel.value(&self.conf)["watch"].as_array().is_some_and(|v| !v.is_empty()) {
                for key in channel.plan(&self.conf).watch {
                    watched.push(key);
                    channels.push(channel);
                }
            }
        }
        let flow = &mut self.scene.flow;
        if flow.watched != watched || flow.watched_channels != channels {
            flow.watched_channels = channels;
            flow.triggers.clear();
            flow.watched = watched.clone();
            flow.watch_at = None;
            flow.edges = Default::default();
        }
        if !watched.is_empty()
            && !flow.watching
            && flow
                .watch_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3))
        {
            flow.watch_at = Some(Instant::now());
            flow.watching = true;
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let seen = crate::processes::watched(&watched);
                let _ = tx.send(Event::Watched(watched, seen));
            });
        }
        if flow.steps.is_empty()
            || flow.pending.is_some()
            || flow.external
            || self.busy
            || self.tg_busy
            || self.extra.working
            || self.side == Side::Info
            || self.side == Side::Tool(Tool::Confirm)
            || flow.step_due.is_some_and(|t| t > Instant::now())
        {
            return;
        }
        if !self.scenario_online() || self.recovering {
            self.clear_home_steps();
            return;
        }
        let Some(step) = self.scene.flow.steps.pop_front() else {
            return;
        };
        self.scene.flow.step_due = Some(Instant::now() + Duration::from_millis(500));
        match &step {
            StartStep::Vpn => {
                if !self.vpn_active && self.guard==Some(false) && self.port.is_none() {
                    self.connect_vpn(false);
                }
            }
            StartStep::Zapret => {
                if self.extra.active.is_none() && !self.outside_z() && self.flag("enableZapret")
                    && crate::tunnel::admin() {
                    self.zap_job(ZJob::Apply(Choice::from(&self.conf)));
                }
            }
            StartStep::Telegram => {
                if !self.tg_owned && !self.status.2 && self.flag("enableTgWsProxy") {
                    self.scene.flow.step_due = Some(Instant::now() + Duration::from_millis(2000));
                    self.tg_busy = self
                        .commands
                        .send(Cmd::Telegram(
                            true,
                            self.flag("tgWsProxyCheckUpdates"),
                            self.tg_port(),
                            self.flag("tgNoTls"),
                            self.tg_preset(),
                            crate::tg_profile::bind(&self.conf),
                        ))
                        .is_ok();
                }
            }
            StartStep::Site(_) | StartStep::Program(_) => {
                if let Some(proof) = self.scene.flow.approved.0[self.scene.flow.channel.index()].find(&step).cloned() {
                    let tx = self.tx.clone();
                    self.scene.flow.external = true;
                    let epoch = self.scene.flow.epoch;
                    std::thread::spawn(move || {
                        let _ = tx.send(Event::StepVerified(epoch, step, proof.check()));
                    });
                } else if !self.scene.flow.background {
                    self.confirm_start_step(step);
                }
            }
        }
    }
    fn approval_reply(
        &mut self,
        epoch: u64,
        step: StartStep,
        verified: Result<scenario::approval::Checked, String>,
    ) {
        if self.scene.flow.epoch != epoch {
            return;
        }
        self.scene.flow.external = false;
        if self.recovering
            || !self.scenario_online()
            || !self.active_plan().start.contains(&step)
            || self.scene.flow.approved.0[self.scene.flow.channel.index()].find(&step).is_none()
        {
            self.clear_home_steps();
            return;
        }
        let guard = match verified {
            Ok(guard) => guard,
            Err(e) => {
                let mut steps = self.active_plan().start;
                steps.retain(|v| v != &step);
                if let Err(why) = self.scene.flow.approved.0[self.scene.flow.channel.index()].retain(&steps) {
                    self.log(why)
                }
                self.log(e);
                if !self.scene.flow.background {
                    self.confirm_start_step(step);
                }
                return;
            }
        };
        let tx = self.tx.clone();
        self.scene.flow.external = true;
        std::thread::spawn(move || {
            let outcome = guard.run(|| {
                if let StartStep::Program(p) = &step
                    && !crate::tunnel::admin()
                {
                    return spawn_step(p).map(|child| Some((p.clone(), child)));
                }
                scenario::open(&step).map(|_| None)
            });
            let _ = tx.send(Event::StepOpened(epoch, outcome));
        });
    }
    fn confirm_start_step(&mut self, step: StartStep) {
        let msg = match &step {
            StartStep::Site(s) => format!("Открыть сайт из сценария запуска?\n\n{s}"),
            StartStep::Program(p) => format!("Запустить программу из сценария запуска?\n\n{p}"),
            StartStep::Telegram|StartStep::Zapret|StartStep::Vpn => return,
        };
        self.scene.flow.pending = Some(step);
        self.prompt(msg, "run-scenario-step");
    }
    fn open_step(&mut self, cx: &mut Context<Self>) {
        let Some(step) = self.scene.flow.pending.take() else {
            return;
        };
        if !self.scenario_online() || self.recovering || !self.active_plan().start.contains(&step) {
            return;
        }
        if updates::isolated_guest() {
            self.log("Проверочный профиль не открывает внешние программы и сайты.");
            return;
        }
        if crate::tunnel::admin() {
            let tx = self.tx.clone();
            let epoch = self.scene.flow.epoch;
            self.scene.flow.external = true;
            std::thread::spawn(move || {
                let result =
                    scenario::open(&step).map(|_| "Проводник принял команду запуска".to_owned());
                let _ = tx.send(Event::ScenarioAction(epoch, result));
            });
            return;
        }
        self.scene.flow.step_due = Some(Instant::now() + Duration::from_millis(500));
        match step {
            StartStep::Site(s) => {
                if let Ok(link) = scenario::site(&s) {
                    cx.open_url(&link)
                }
            }
            StartStep::Program(s) => {
                let result = spawn_step(&s);
                match result {
                    Ok(child) => self.scene.flow.programs.push((self.scene.flow.channel,s, child)),
                    Err(e) => self.log(e),
                }
            }
            _ => {}
        }
    }
    fn scenario_close(
        &mut self,
        epoch: u64,
        which: Watch,
        result: Result<Vec<review::Row>, String>,
    ) {
        if epoch != self.scene.flow.epoch || self.scene.flow.stopping.is_none() {
            return;
        }
        self.scene.flow.external = false;
        let name = which.file();
        match result {
            Err(e) => self.log(e),
            Ok(rows) if rows.is_empty() => self.log(format!("{name} не запущен")),
            Ok(_) if self.tray_modal() => {
                self.scene.flow.stopping = None;
                self.log("Схема прервана. Программы оставлены открытыми");
            }
            Ok(rows) => {
                let text = format!(
                    "Завершить {name} по схеме выключения? Процессов — {}. Сохраните работу. Несохранённые данные могут быть потеряны.",
                    rows.len()
                );
                self.scene.flow.close_request = Some((which, rows));
                self.prompt(text, "close-scenario-app");
            }
        }
    }
    fn confirm_scenario_close(&mut self, accepted: bool) {
        let Some((which, rows)) = self.scene.flow.close_request.take() else {
            return;
        };
        if !accepted
            || !self
                .active_plan()
                .stop
                .contains(&StopStep::Close(which.clone()))
        {
            self.scene.flow.stopping = None;
            self.log("Оставшиеся шаги отменены");
            return;
        }
        let epoch = self.scene.flow.epoch;
        let tx = self.tx.clone();
        self.scene.flow.external = true;
        std::thread::spawn(move || {
            let result = review::close_confirmed_scenario(&which, rows)
                .map(|n| format!("Завершено процессов — {n}"));
            let _ = tx.send(Event::ScenarioAction(epoch, result));
        });
    }
    fn watched_apps(&mut self, keys: Vec<Watch>, seen: Option<Vec<bool>>) {
        let flow = &mut self.scene.flow;
        flow.watching = false;
        if flow.watched != keys { return; }
        for i in flow.edges.rising(seen) {
            if let Some(&ch) = flow.watched_channels.get(i) {
                if !flow.triggers.contains(&ch) { flow.triggers.push_back(ch); }
            }
        }
    }
    fn active_plan(&self) -> Scenario {
        self.scene.flow.channel.plan(&self.conf)
    }
    fn scenario_online(&self) -> bool {
        self.component_active(self.scene.flow.channel)
    }
    fn component_active(&self, ch: Channel) -> bool {
        match ch {
            Channel::Shared => self.owned().any(),
            Channel::Vpn => self.vpn_active && !self.recovering,
            Channel::Socks => self.port.is_some(),
            Channel::Telegram => self.tg_owned,
            Channel::Zapret => self.extra.active.is_some(),
        }
    }
    fn component_toggle(&mut self, ch: Channel, automatic: bool) {
        let on = !self.component_active(ch);
        if self.scene.flow.start.is_some() || self.scene.flow.stopping.is_some()
            || self.scene.flow.request.is_some() || self.scene.flow.external
            || self.scene.stop_after_disconnect.is_some() || self.recovering {
            if !automatic { self.log("Дождитесь завершения текущего действия"); }
            return;
        }
        if automatic && (!on || self.guard != Some(false)
            || (matches!(ch, Channel::Vpn | Channel::Zapret) && !crate::tunnel::admin())) {
            return;
        }
        let mut plan = ch.plan(&self.conf);
        plan.stop.retain(|step|ch.accepts_stop(step));
        let configured = if on { !plan.start.is_empty() } else { !plan.stop.is_empty() };
        if configured || (!on && self.scene.flow.channel == ch) {
            self.clear_home_steps();
        }
        let sent = match ch {
            Channel::Shared => return,
            Channel::Vpn | Channel::Socks if self.busy => return,
            Channel::Vpn if !on => {
                if configured {
                    self.start_component_stop(ch,plan);
                } else { self.switch_vpn() }
                return;
            }
            Channel::Vpn => { self.connect_vpn(!automatic); self.busy }
            Channel::Socks => {
                if on && !self.flag("enableVpn") { self.log("Включите VPN в настройках"); return; }
                self.proxy();
                self.busy
            }
            Channel::Telegram => {
                if self.tg_busy {return}
                if self.outside_tg(){
                    if !automatic {self.show(Side::Tool(Tool::Conflicts))}
                    return;
                }
                if on && !self.flag("enableTgWsProxy"){self.log("Включите компонент в настройках");return}
                self.tg_busy=self.commands.send(Cmd::Telegram(on,self.flag("tgWsProxyCheckUpdates"),self.tg_port(),self.flag("tgNoTls"),self.tg_preset(),crate::tg_profile::bind(&self.conf))).is_ok();
                self.tg_busy
            }
            Channel::Zapret => {
                if self.extra.working {return}
                if !on {self.zap_job(ZJob::Stop)}
                else if self.outside_z() {
                    if !automatic {self.show(Side::Tool(Tool::Conflicts))}
                    return;
                } else if !automatic || self.flag("enableZapret") {
                    self.zap_job(ZJob::Apply(Choice::from(&self.conf)))
                }
                self.extra.working
            }
        };
        if sent && configured {
            self.scene.flow.request = Some((ch,on,automatic));
        }
    }
    fn start_component_stop(&mut self, ch:Channel, plan:Scenario) {
        if plan.stop.is_empty() {return}
        self.scene.flow.channel = ch;
        let review = self.vpn_active && (ch==Channel::Vpn || plan.stop.contains(&StopStep::Vpn));
        let intent=StopIntent{ config:plan, ids:self.service_ids(), restart:false, enabled:self.enabled_services() };
        if review { self.start_review(Some(intent)) } else { self.stop_owned_services(intent) }
    }
    fn component_reply(&mut self, ch:Channel, ok:bool) {
        let Some((source,on,automatic))=self.scene.flow.request else{return};
        if source!=ch {return}
        self.scene.flow.request=None;
        if !ok || self.component_active(ch)!=on {return}
        let mut plan=ch.plan(&self.conf);
        if !on {
            plan.stop.retain(|step|ch.accepts_stop(step));
            self.start_component_stop(ch,plan);
            return
        }
        let f=&mut self.scene.flow;
        f.channel=ch;
        f.background=automatic;
        f.steps=plan.start.into_iter().filter(|s|ch.accepts_start(s) &&
            (!automatic || matches!(s,StartStep::Telegram|StartStep::Zapret|StartStep::Vpn) || f.approved.0[ch.index()].find(s).is_some())).collect();
        f.step_due=Some(Instant::now()+Duration::from_millis(800));
        if !f.steps.is_empty(){self.record(format!("Сценарий {} · после включения",ch.label()));}
    }
}

fn spawn_step(s: &str) -> Result<std::process::Child, String> {
    if crate::tunnel::admin() || updates::isolated_guest() {
        return Err("Запуск программы в этом режиме не разрешён".into());
    }
    let path = scenario::program(s)?;
    let parent = std::path::Path::new(path)
        .parent()
        .ok_or("Нет папки программы")?;
    std::process::Command::new(path)
        .current_dir(parent)
        .spawn()
        .map_err(|_| "Не удалось открыть выбранное приложение".to_owned())
}

// Request an ordinary window close, never force a process to exit. The held
// Child handle and the liveness check exclude earlier sessions and other apps
// with an identical executable name.
fn ask_child_to_close(child: &mut std::process::Child) {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::*,
    };
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        let mut id = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut id);
            let child = &mut *(param as *mut std::process::Child);
            if id == child.id()
                && IsWindowVisible(hwnd) != 0
                && matches!(child.try_wait(), Ok(None))
            {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    if !crate::tunnel::admin() && matches!(child.try_wait(), Ok(None)) {
        unsafe {
            EnumWindows(Some(visit), child as *mut std::process::Child as LPARAM);
        }
    }
}
