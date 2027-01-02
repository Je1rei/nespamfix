// Service startup performs checks off the GPUI thread. A response belongs to
// exactly one press. It may not advance a newer startup or a changed profile.
impl Ui {
    fn can_cancel_home(&self) -> bool {
        self.scene.flow.start.as_ref().is_some_and(|req| {
            req.at.elapsed() >= Duration::from_secs(1)
                && !(req.installing && self.scene.updates.applying)
                && (!req.targets.vpn || req.checking)
        })
    }
    fn cancel_home(&mut self) {
        let Some(req) = self.scene.flow.start.as_ref().filter(|_| self.can_cancel_home()) else {
            return;
        };
        req.cancel.store(true, Ordering::Release);
        if req.installing {
            self.scene.updates.cancel();
            self.log("Отменяю загрузку компонентов…");
            return;
        }
        if req.acknowledgements > 0 {
            // The queue barriers give us the PIDs of what actually started.
            self.log("Отменяю запуск…");
            return;
        }
        self.clear_home_steps();
        if self.side == Side::Tool(Tool::LongCheck) {
            self.show(Side::Off)
        }
        self.log("Проверка отменена. Работавшие компоненты оставлены включёнными");
    }
    fn begin_preflight(&mut self, epoch: u64, kinds: Vec<Package>, full: bool) {
        let Some(req) = &self.scene.flow.start else {
            return;
        };
        let cancel = req.cancel.clone();
        let tx = self.tx.clone();
        self.log(if full {
            "Проверяю интернет и версии выбранных компонентов…"
        } else {
            "Проверяю доступность отсутствующих файлов…"
        });
        std::thread::spawn(move || {
            let result = updates::home::check(&kinds, full, &cancel);
            if !cancel.load(Ordering::Acquire) {
                let _ = tx.send(Event::ScenarioPackages(epoch, result));
            }
        });
    }
    fn preflight_current(&self, req: &HomeStart) -> bool {
        req.settings == self.conf
            && req.targets == self.targets()
            && req.before == self.service_ids()
            && self.scene.flow.stopping.is_none()
            && !self.busy
            && !self.tg_busy
            && !self.extra.working
            && !self.recovering
            && !self.extra.dns.pending
            && !self.scene.backups.busy
            && !self.scene.core.changing
            && self.scene.updates.stop.is_none()
            && self.scene.servers.trial.cancel.is_none()
            && !req.cancel.load(Ordering::Acquire)
    }
    fn package_reply(&mut self, epoch: u64, reply: Result<updates::home::Plan, String>) {
        let Some(req) = self
            .scene
            .flow
            .start
            .as_ref()
            .filter(|s| s.epoch == epoch && s.checking && !s.installing)
        else {
            return;
        };
        if !self.preflight_current(req) {
            self.clear_home_steps();
            self.log("Состав компонентов изменился. Повторите запуск в «Сервисах».");
            return;
        }
        let plan = match reply {
            Ok(v) => v,
            Err(e) => {
                self.checked_start(epoch, Err(e));
                return;
            }
        };
        let automatic = req.automatic;
        let unavailable = plan
            .items
            .iter()
            .filter(|i| i.status.error.is_some())
            .map(|i| i.kind.name())
            .collect::<Vec<_>>();
        let s = &mut self.scene.updates;
        s.invalidate_local();
        for row in &plan.items {
            s.data[row.kind as usize] = row.status.clone();
            self.scene.installed[match row.kind {
                Package::Z1 => 0,
                Package::Z2 => 1,
                Package::Tg => 2,
                _ => continue,
            }] = row.status.installed.is_some();
        }
        if !unavailable.is_empty() {
            self.log(format!(
                "Список версий недоступен для {}. Использую проверенные локальные файлы.",
                unavailable.join(", ")
            ));
        }
        if plan.releases.is_empty() || automatic {
            if automatic && !plan.releases.is_empty() {
                self.log(format!(
                    "Доступно обновление · {}. Автоматический сценарий не меняет версии.",
                    plan.names()
                ));
            }
            self.validate_for_home(epoch);
            return;
        }
        if self.side == Side::Tool(Tool::LongCheck) {
            self.show(Side::Off)
        }
        if !matches!(self.side, Side::Off | Side::Services)
            || self.page != Page::Home
            || self.read_only_settings
            || self.scene.transfer.visible
            || self.scene.mod_dialog.visible
        {
            self.clear_home_steps();
            self.log(format!(
                "Доступно · {}. Откройте «Сервисы» для установки.",
                plan.names()
            ));
            return;
        }
        let restart = ServiceRestart::selected(
            plan.releases.iter().map(|r| r.kind),
            self.extra.active.as_ref(),
            self.extra.active_pid,
            self.tg_pid,
        );
        let text = format!(
            "Установить {} и продолжить запуск? Создадим резервную копию. Личные списки сохранятся.{}",
            plan.names(),
            restart.notice()
        );
        let Some(req) = &mut self.scene.flow.start else {
            return;
        };
        req.plan = Some((plan, restart));
        req.remind_at = None;
        self.prompt(text, "home-install")
    }
    fn install_for_home(&mut self) {
        let Some(req) = self.scene.flow.start.as_ref() else {
            return;
        };
        if !self.preflight_current(req)
            || self.read_only_settings
            || self.refreshing
            || self.extra.report.is_some()
            || self.scene.ip_refresh
            || self.scene.transfer.visible
        {
            self.clear_home_steps();
            self.log("Параметры изменились. Установка отменена.");
            return;
        }
        let req = self.scene.flow.start.as_mut().unwrap();
        let Some((plan, restart)) = req.plan.take() else {
            return;
        };
        if restart
            != ServiceRestart::selected(
                plan.releases.iter().map(|r| r.kind),
                self.extra.active.as_ref(),
                self.extra.active_pid,
                self.tg_pid,
            )
        {
            self.clear_home_steps();
            self.log("Изменились запущенные компоненты. Установка отменена.");
            return;
        }
        let running = restart.any().then(|| updates::services::Request {
            owners: self.extra.owners.clone(),
            restart,
        });
        let cancel = req.cancel.clone();
        let epoch = req.epoch;
        req.installing = true;
        let settings = req.settings.clone();
        let account = self.account.clone();
        let tx = self.tx.clone();
        let s = &mut self.scene.updates;
        s.scan_id = s.scan_id.wrapping_add(1);
        s.checking = false;
        s.startup_scan = false;
        s.invalidate_local();
        s.cancel_confirmation();
        s.begin(cancel.clone(), "Проверяю пакеты…");
        self.log("Устанавливаю компоненты. Личные списки сохранятся.");
        std::thread::spawn(move || {
            let result = updates::home::install(
                &plan,
                &cancel,
                |event| {
                    let _ = tx.send(Event::Extra(ExtraEvent::Updates(UpdateEvent::Progress(
                        event,
                    ))));
                },
                running,
                || profile::checkpoint(&settings, account, profile::Reason::Components).map(drop),
            );
            let _ = tx.send(Event::ScenarioInstalled(
                epoch,
                result.map(|_| plan.releases),
            ));
        });
    }
    fn home_installed(&mut self, epoch: u64, reply: Result<Vec<updates::Release>, String>) {
        let resume = self.scene.flow.start.as_ref().is_some_and(|req| {
            req.epoch == epoch
                && req.installing
                && req.settings == self.conf
                && !req.cancel.load(Ordering::Acquire)
        });
        let ok = reply.is_ok();
        self.update_received(UpdateEvent::Group(reply));
        if !ok || !resume {
            self.clear_home_steps();
            if ok {
                self.log("Компоненты обновлены. Автоматический запуск отменён.")
            }
            self.service_status();
            return;
        }
        let ids = self.service_ids();
        let req = self.scene.flow.start.as_mut().unwrap();
        req.before = ids;
        req.settings = self.conf.clone();
        req.installing = false;
        self.validate_for_home(epoch)
    }
    fn validate_for_home(&mut self, epoch: u64) {
        let Some(req) = self.scene.flow.start.as_ref().filter(|s| s.epoch == epoch) else {
            return;
        };
        let targets = req.targets;
        let choice = Choice::from(&req.settings);
        let cancel = req.cancel.clone();
        let tx = self.tx.clone();
        self.log("Проверяю файлы выбранных компонентов…");
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                if cancel.load(Ordering::Acquire) {
                    return Err(updates::CANCEL.into());
                }
                if targets.zap {
                    zapret::validate(choice)?
                }
                if targets.tg {
                    crate::assets::verify_telegram()?
                }
                if targets.vpn {
                    crate::assets::verify_vpn()?
                }
                Ok(())
            })();
            if !cancel.load(Ordering::Acquire) {
                let _ = tx.send(Event::ScenarioChecked(epoch, result));
            }
        });
    }
}
