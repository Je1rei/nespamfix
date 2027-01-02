use crate::desktop;
const LOGIN_ITEMS: [(&str, &str, &str); 3] = [
    ("startZapret", "Zapret", "enableZapret"),
    ("startTelegram", "TgWsProxy", "enableTgWsProxy"),
    ("startVpn", "VPN", "enableVpn"),
];
struct DeskPanel {
    initial: bool,
    autorun: Option<bool>,
    rpc: desktop::Rpc,
    hide_on_start: bool,
    started_at: Instant,
    last_action: Instant,
    autostart: bool,
    manual_speed: bool,
}
impl Default for DeskPanel {
    fn default() -> Self {
        Self {
            initial: true,
            autorun: None,
            rpc: Default::default(),
            hide_on_start: false,
            started_at: Instant::now(),
            last_action: Instant::now(),
            manual_speed: std::env::var("NESPAMFIX_MANUAL_SPEED").as_deref() == Ok("1"),
            autostart: crate::classic::action() == Some("--startup") || std::env::args().nth(1).as_deref() == Some("--startup"),
        }
    }
}
impl Ui {
    fn on_tick(&mut self) {
        let visible = !self.tray.as_ref().is_some_and(|t| t.parked());
        if visible {
            self.monitor_tick();
        }
        if visible
            && self.page == Page::Log
            && self.scene.details.log_tab == 2
            && self
                .scene
                .details
                .proxy_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            self.scene.details.proxy_at = Some(Instant::now());
            self.scene.details.proxy_tail = crate::journal::proxy();
        }
        if self.extra.desk.initial {
            self.extra.desk.initial = false;
            if self.read_only_settings {
                self.extra.desk.autostart = false;
                self.repair_prompt();
            }
            self.check_initial_backup();
            if self.conf["configured"] == true {
                self.startup_check();
            }
            if self.side == Side::Tool(Tool::Hosts) {
                self.read_hosts()
            }
            if self.side == Side::Tool(Tool::Repair) {
                self.inspect_zapret()
            }
            if self.side == Side::Tool(Tool::Dns) {
                self.dns_load(false)
            }
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Event::Extra(ExtraEvent::Startup(Ok(desktop::registered()))));
            });
        }
        let enabled = self.flag("discordRpc") && !updates::isolated_guest();
        if enabled {
            // Fixed captions only. No account, server, process or strategy names.
            let elapsed = self.extra.desk.last_action.elapsed().as_secs();
            let caption = if self.checking {
                format!(
                    "Проверяет подключение\nВыполнено {} из {}",
                    self.checks.len(),
                    self.check_total
                )
            } else if self.extra.scanning || self.extra.generation.search.is_some() {
                "Подбирает стратегию\nПроверяет подключение".into()
            } else if elapsed >= 180 {
                let choices = [
                    "Ничего не делает\nПрофессионально",
                    "На перекуре\nПакеты курят вместе с ним",
                    "Ушёл за чаем\nИнтернет обещал не падать",
                    "Всё работает\nНикто не знает почему",
                ];
                choices[(elapsed / 60) as usize % choices.len()].to_owned()
            } else {
                let location = match self.page {
                    Page::Mods | Page::AllMods | Page::Files(_) | Page::Editor => {
                        "Настраивает моды"
                    }
                    Page::Faq | Page::Category(_) | Page::Mobile => "Читает справку",
                    Page::Log => "Читает журнал",
                    Page::Monitor => "Смотрит подключения",
                    Page::Diag | Page::Checks => "Изучает диагностику",
                    _ => "В Nespamfix",
                };
                format!(
                    "{location}\nЗапущен {} мин",
                    self.extra.desk.started_at.elapsed().as_secs() / 60
                )
            };
            self.extra.desk.rpc.update(true, caption);
        } else {
            self.extra.desk.rpc.update(false, String::new());
        }
        if self.extra.desk.autostart
            && self.scene.flow.start.is_none()
            && self.scene.flow.stopping.is_none()
            && self.extra.boot.is_some()
            && self.scene.updates.stop.is_none()
            && !self.scene.backups.busy
            && self.extra.desk.started_at.elapsed() > Duration::from_secs(2)
        {
            self.extra.desk.autostart = false;
            let zap = self.flag("startZapret")
                && self.flag("enableZapret")
                && self.extra.boot == Some(false)
                && self.extra.active.is_none()
                && !self.status.1;
            let vpn = self.flag("startVpn") && self.flag("enableVpn");
            if vpn {
                // A failed or deferred login must not initiate a system test.
                self.scene.meter.route(false);
                if self.account.is_none() {
                    self.show(Side::Vpn);
                    return;
                }
                if self.ready_plan(true).is_none() {
                    return;
                }
            }
            if (vpn || zap) && !crate::tunnel::admin() {
                self.show(Side::Tool(Tool::Startup));
                self.prompt("Для выбранных компонентов нужны права администратора. Перезапустить клиент и подключить их?","elevate");
                return;
            }
            if zap {
                self.zap_job(ZJob::Apply(Choice::from(&self.conf)))
            }
            if self.flag("startTelegram") && self.flag("enableTgWsProxy") && !self.status.2 {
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
                    .is_ok()
            }
            if vpn {
                self.switch_vpn()
            }
            self.extra.desk.hide_on_start = self.flag("startHidden");
        }
        if self.extra.desk.hide_on_start && !self.busy && !self.tg_busy && !self.extra.working {
            self.extra.desk.hide_on_start = false;
            if let Some(t) = self.tray.as_mut() {
                t.hide_on_login();
            }
        }
    }
    fn login_component(&mut self, key: &str, agreed: bool) {
        let Some((_, name, enabled)) = LOGIN_ITEMS.iter().find(|row| row.0 == key) else {
            return;
        };
        if self.read_only_settings || self.extra.desk.autorun.is_none() {
            self.log("Сначала проверьте настройки автозапуска.");
            return;
        }
        let start = !self.flag(key);
        if key == "startZapret" && start && self.extra.boot != Some(false) {
            self.note("Zapret уже запускается как служба. Для запуска при входе сначала отключите службу в настройках.");
            return;
        }
        if agreed && !start {
            return;
        }
        if start && !self.flag(enabled) {
            self.log(format!("Сначала включите {name} в разделе «Компоненты»."));
            return;
        }
        let mut next = self.conf.clone();
        next[key] = json!(start);
        let mut registered_here = false;
        if start && !desktop::registered() {
            if !agreed {
                let items = LOGIN_ITEMS
                    .iter()
                    .filter(|(k, _, flag)| next[*k] == true && self.flag(flag))
                    .map(|&(_, n, _)| n)
                    .collect::<Vec<_>>()
                    .join(", ");
                self.prompt(format!("Для запуска при входе в Windows нужен Nespamfix. Включить автозапуск этой копии и выбранных компонентов ({items})?"),&format!("login-accept-{key}"));
                return;
            }
            if let Err(e) = desktop::startup(true) {
                self.extra.desk.autorun = Some(desktop::registered());
                self.log(e);
                return;
            }
            self.extra.desk.autorun = Some(true);
            registered_here = true;
        }
        if let Err(e) = self.write_settings(&next) {
            if registered_here {
                let rollback = desktop::startup(false);
                self.extra.desk.autorun = Some(desktop::registered());
                if rollback.is_err() {
                    self.log(format!("{e}. Проверьте автозапуск Windows."));
                    return;
                }
            }
            self.log(e);
            return;
        }
        self.conf = next;
        if start {
            self.extra.desk.autorun = Some(true);
        }
    }
    fn boot_dialog(&mut self) {
        if self.extra.working || self.extra.boot.is_none() {
            self.log("Дождитесь проверки состояния Zapret");
            return;
        }
        let enable = !self.flag("zapretBoot");
        if enable && !self.flag("enableZapret") {
            self.log("Сначала включите компонент Zapret");
            return;
        }
        if enable && self.flag("startZapret") {
            self.note("В «Параметрах запуска» выключите Zapret в списке «Подключать при входе», затем включите службу Windows.");
            return;
        }
        if !self.admin_prompt() {
            return;
        }
        let pid = self.extra.active_pid.unwrap_or(0);
        let text = match (enable, pid != 0) {
            (true, true) => {
                "Перезапустить Zapret как службу Windows? Копия в Program Files будет запускаться до входа пользователя и работать после закрытия окна."
            }
            (true, false) => {
                "Разрешить при следующем запуске Zapret создать службу Windows? Копия в Program Files будет запускаться до входа в систему и работать после закрытия окна."
            }
            (false, true) => {
                "Отключить автозапуск службы и перезапустить Zapret в окне приложения? При выходе из клиента он остановится."
            }
            (false, false) => {
                "Отключить автозапуск службы Zapret? Запуск при входе настраивается отдельно."
            }
        };
        let note = if enable && !zapret::steam::saved(&self.conf).is_empty() {
            " Служба использует общие настройки без профиля конкретной сети."
        } else {
            ""
        };
        self.prompt(
            format!("{text}{note}"),
            &format!("accept-boot-{}-{pid}", u8::from(enable)),
        );
    }
    fn boot_confirm(&mut self, k: &str) {
        let Some((value, id)) = k
            .strip_prefix("accept-boot-")
            .and_then(|s| s.split_once('-'))
        else {
            return;
        };
        let Ok(pid) = id.parse::<u32>() else { return };
        let expected = (pid != 0).then_some(pid);
        let enable = value == "1";
        if self.extra.active_pid != expected
            || self.extra.boot != Some(!enable)
            || enable && (!self.flag("enableZapret") || self.flag("startZapret"))
        {
            self.log("Параметры запуска уже изменились. Повторите действие.");
            return;
        }
        if self.admin_prompt() {
            self.zap_job(ZJob::Boot(expected, enable))
        }
    }
    fn desktop_action(&mut self, k: &str) {
        match k {
            "startup" => {
                if self.extra.desk.autorun.is_some() {
                    self.extra.desk.autorun = Some(desktop::registered())
                }
                self.show(Side::Tool(Tool::Startup))
            }
            "startup-change" | "login-disable" => {
                let Some(old) = self.extra.desk.autorun else {
                    return;
                };
                if k == "login-disable" && !old {
                    return;
                }
                if old
                    && k == "startup-change"
                    && LOGIN_ITEMS.iter().any(|(key, _, _)| self.flag(key))
                {
                    self.prompt("Отключить запуск Nespamfix при входе в Windows? Выбор компонентов сохранится. Настройка службы Windows останется прежней.","login-disable");
                    return;
                }
                self.extra.desk.autorun = None;
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let result = desktop::startup(!old).map(|_| !old);
                    let _ = tx.send(Event::Extra(ExtraEvent::Startup(result)));
                });
            }
            "rpc-settings" => self.show(Side::Tool(Tool::Presence)),
            "profile-folder" => {
                if let Err(e) = desktop::open_folder(&store::root()) {
                    self.log(e)
                }
            }
            _ => self.log("Действие недоступно в текущем разделе"),
        }
    }
}
impl Board<'_, '_, '_> {
    fn desktop_panel(&mut self, t: Tool) -> f32 {
        let u = self.ui;
        match t {
            Tool::Startup => {
                self.section(24., 16., "ВХОД В WINDOWS");
                self.card(16., 40., 318., 100.);
                self.title(30., 54., 234., "Запускать Nespamfix");
                if let Some(on) = u.extra.desk.autorun {
                    self.toggle(274., 51., on, "startup-change");
                    self.hit_row(16., 40., 318., 44., 244., "startup-change")
                } else {
                    self.sub(274., 54., 48., "…")
                }
                self.switch_row(92., "Сворачивать в трей", "startHidden");
                self.section(24., 164., "ПОДКЛЮЧАТЬ ПРИ ВХОДЕ");
                self.card(16., 187., 318., 145.);
                for (i, (name, key)) in [
                    ("Zapret", "startZapret"),
                    ("TgWsProxy", "startTelegram"),
                    ("VPN", "startVpn"),
                ]
                .into_iter()
                .enumerate()
                {
                    self.switch_row(195. + i as f32 * 45., name, key)
                }
                self.paragraph(24.,359.,301.,106.,"Для VPN и Zapret Windows запросит права администратора. Подключение использует сохранённый сервер и выбор приложений.");
                self.option(469., "Серверы и маршруты", "Настроить VPN", "vpn");
                self.button(16., 549., 318., "Назад к настройкам", "group1");
                600.
            }
            Tool::Presence => {
                self.switch_row(16., "Статус в Discord", "discordRpc");
                self.paragraph(24.,92.,302.,154.,"При включении Discord сможет показывать, что вы используете Nespamfix. Адреса серверов, имена выбранных программ и состояние VPN не передаются.");
                self.button(16., 252., 318., "Назад к настройкам", "group3");
                340.
            }
            _ => 0.,
        }
    }
}
