// Manual repairs are separate from trying alternative strategies in the background.
#[derive(Default)]
struct RepairPanel {
    epoch: u64,
    busy: bool,
    migrating: bool,
    pending: Option<zapret::legacy::Permit>,
    inspecting: bool,
    info: Option<zapret::repair::Inspection>,
    result: String,
}
impl Ui {
    fn may_remove_legacy(&self) -> bool {
        self.side == Side::Tool(Tool::Repair)
            && !self.group_locked()
            && !self.extra.service.busy
            && !self.extra.service.inspecting
            && !self.extra.service.migrating
            && self.extra.active_pid.is_none()
            && self.extra.active.is_none()
            && !self.vpn_active
            && self.port.is_none()
            && !self.scene.ip_refresh
            && !self.scene.mod_dialog.visible
            && !self.scene.transfer.visible
    }
    fn choose_legacy_folder(&mut self, cx: &mut Context<Self>) {
        if !self.may_remove_legacy() {
            self.log(
                "Сначала отключите собственные Zapret, VPN и SOCKS5 и завершите текущую операцию.",
            );
            return;
        }
        let Some(item) = self
            .extra
            .service
            .info
            .as_ref()
            .and_then(|i| i.legacy.clone())
        else {
            return;
        };
        if !self.admin_prompt() {
            return;
        }
        let origin = self.extra.service.epoch;
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Выбрать старую папку Zapret".into()),
        });
        self.extra.service.migrating = true;
        self.extra.service.result = "Сверяю папку с регистрацией службы zapret…".into();
        cx.spawn(async move |weak,cx|{
            let running=item.running();
            let reply=match paths.await{
                Ok(Ok(Some(mut items))) if items.len()==1=>{
                    let selected=items.remove(0);
                    Some(cx.background_executor().spawn(async move{zapret::legacy::prepare(item,selected)}).await)
                }
                _=>None,
            };
            let _=weak.update(cx,|v,cx|{
                v.extra.service.migrating=false;
                v.extra.service.result.clear();
                if v.extra.service.epoch != origin || !v.may_remove_legacy() {cx.notify();return}
                match reply {
                    Some(Ok(token))=>{
                        let action=if running{"Остановить и удалить"}else{"Удалить"};
                        v.extra.service.pending=Some(token);
                        v.prompt(format!("{action} службу Windows «zapret» из выбранной папки? Она перестанет запускаться для всех пользователей. Файлы и драйверы останутся. Для возврата понадобится установщик старого пакета."),"legacy-accept");
                    }
                    Some(Err(e))=>{v.extra.service.result=e.clone();v.log(e)}
                    None=>{}
                }
                cx.notify()
            });
        }).detach()
    }
    fn finish_legacy_confirmation(&mut self, accepted: bool) {
        let Some(permit) = self.extra.service.pending.take() else {
            return;
        };
        if !accepted {
            return;
        }
        if !self.may_remove_legacy() {
            self.log("Состояние компонентов изменилось. Повторите проверку службы.");
            return;
        }
        self.extra.service.migrating = true;
        self.extra.service.result = "Проверяю службу zapret перед удалением…".into();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = zapret::legacy::remove(permit);
            let _ = tx.send(Event::Extra(ExtraEvent::LegacyFinished(result)));
        });
    }
    fn inspect_zapret(&mut self) {
        if self.extra.service.migrating {
            return;
        }
        self.extra.service.pending = None;
        if self.scene.updates.stop.is_some()
            || self.scene.backups.busy
            || self.extra.working
            || self.scene.ip_refresh
        {
            self.log("Дождитесь завершения текущей операции Zapret");
            return;
        }
        let choice = Choice::from(&self.conf);
        let selected = choice.custom.is_some()
            || self.conf[self.strategy_key()]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty());
        let pid = self.extra.active_pid;
        let repair = &mut self.extra.service;
        repair.inspecting = true;
        repair.info = None;
        repair.epoch = repair.epoch.wrapping_add(1);
        let id = repair.epoch;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let report = zapret::repair::Inspection::read(choice, pid, selected);
            let _ = tx.send(Event::Extra(ExtraEvent::RepairStatus(id, Box::new(report))));
        });
    }
    fn repair_zapret(&mut self, confirmed: bool) {
        if self.extra.working
            || self.extra.service.busy
            || self.scene.updates.stop.is_some()
            || self.scene.backups.busy
            || self.scene.ip_refresh
        {
            self.log("Дождитесь завершения текущей операции Zapret");
            return;
        }
        let Some(info) = self.extra.service.info.as_ref() else {
            return;
        };
        if info.owned != self.extra.active_pid
            || info.choice != Choice::from(&self.conf)
            || !info.ready()
            || !self.flag("enableZapret")
        {
            self.log("Настройки изменились. Проверьте Zapret заново");
            self.inspect_zapret();
            return;
        }
        let choice = info.choice.clone();
        let pid = info.owned;
        if !confirmed {
            let act = if pid.is_some() {
                "Перезапустить"
            } else {
                "Запустить"
            };
            self.prompt(format!("{act} Zapret с текущей стратегией «{}»? Будут проверены файлы и параметры. Действие относится только к этой копии Nespamfix.",choice.display_name()),"repair-z-yes");
            return;
        }
        if !self.admin_prompt() {
            return;
        }
        self.extra.service.result.clear();
        self.zap_job(ZJob::RestartChecked(choice, pid));
        self.extra.service.busy = self.extra.working;
    }
}
impl Board<'_, '_, '_> {
    fn repair_panel(&mut self) -> f32 {
        let u = self.ui;
        let r = &u.extra.service;
        if r.inspecting || r.info.is_none() {
            self.body(
                24.,
                30.,
                306.,
                80.,
                "Проверяю файлы, процессы и службы Windows…",
            );
            if !r.inspecting {
                self.outline(17., 112., 326., 33., "Проверить ещё раз", "repair-read")
            }
            return 178.;
        }
        let info = r.info.as_ref().unwrap();
        self.section(24., 21., "ТЕКУЩАЯ УСТАНОВКА");
        self.card(17., 45., 326., 138.);
        self.strong(
            33.,
            59.,
            178.,
            if info.choice.v2 {
                "Zapret 2"
            } else {
                "Zapret 1"
            },
            15.,
            FG,
        );
        self.right(
            141.,
            61.,
            184.,
            if info.verified {
                "Файлы проверены"
            } else {
                "Ошибка файлов"
            }
            .to_owned(),
            12.,
            if info.verified { GREEN } else { 0xef7676 },
            true,
        );
        self.sub(33., 85., 291., format!("Стратегия · {}", u.strategy_name()));
        self.line(32., 113., 293.);
        self.label(
            33.,
            129.,
            287.,
            if let Some(pid) = u.extra.active_pid {
                format!("Свой процесс работает · PID {pid}")
            } else {
                "Свой процесс выключен".into()
            },
            13.1,
            FG,
            true,
        );
        self.sub(
            33.,
            151.,
            289.,
            format!("Других процессов winws · {}", info.external),
        );
        self.section(24., 210., "СЛУЖБЫ WINDOWS");
        self.card(17., 234., 326., 94.);
        for (i, key) in ["NespamfixZapret", "zapret"].iter().enumerate() {
            let y = 249. + i as f32 * 42.;
            self.label(33., y, 140., *key, 12.9, FG, true);
            self.right(
                172.,
                y,
                152.,
                info.services[i].label().to_owned(),
                12.5,
                TEXT,
                false,
            );
        }
        self.line(32., 281., 293.);
        let (message, label, action) = if let Some(conflict) = &info.conflict {
            (conflict.as_str(), "Проверить ещё раз", "repair-read")
        } else if !info.verified {
            (
                "В пакете не хватает файлов или они изменились. Переустановите это поколение Zapret через менеджер обновлений.",
                "Перейти к компонентам",
                "updates",
            )
        } else if !u.flag("enableZapret") {
            (
                "Компонент Zapret выключен в настройках.",
                "Открыть настройки",
                "settings",
            )
        } else if !info.configured {
            (
                "Сначала выберите стратегию для этой версии Zapret.",
                "Выбрать стратегию",
                "strategies",
            )
        } else if info.owned != u.extra.active_pid || info.choice != Choice::from(&u.conf) {
            (
                "Состояние изменилось. Нужна повторная проверка.",
                "Проверить ещё раз",
                "repair-read",
            )
        } else {
            (
                "Клиент проверит стратегию и запустит свою копию Zapret. Службы других установок останутся без изменений.",
                if info.owned.is_some() {
                    "Проверить и перезапустить"
                } else {
                    "Исправить и запустить"
                },
                "repair-start",
            )
        };
        let mut y = 350.;
        self.body(
            24.,
            y,
            303.,
            94.,
            if r.busy {
                "Проверяю параметры и запускаю Zapret…"
            } else {
                message
            },
        );
        y += 94.;
        if !r.busy {
            self.button(17., y, 326., label, action);
            y += 46.;
            if action != "repair-read" {
                self.outline(17., y, 326., 31., "Проверить ещё раз", "repair-read");
                y += 39.
            }
            if action != "updates" {
                self.outline(17., y, 326., 31., "Версии и переустановка", "updates");
                y += 39.
            }
        }
        if info.services[1] != diagnostics::ServiceState::Absent {
            y += 13.;
            self.section(24., y, "ОТДЕЛЬНАЯ СЛУЖБА ZAPRET");
            y += 25.;
            if let Some(item) = info.legacy.as_ref() {
                self.label(24., y, 310., item.description(), 13., FG, true);
                y += 25.;
                let path = item.path().chars().collect::<Vec<_>>();
                for part in path.chunks(29) {
                    self.label(
                        24.,
                        y,
                        310.,
                        part.iter().collect::<String>(),
                        12.,
                        TEXT,
                        false,
                    );
                    y += 17.;
                }
                y += 10.;
                self.body(24.,y,302.,80.,"Если вы устанавливали этот пакет, выберите его папку. Проверим EXE и service.bat. Перед удалением запросим подтверждение.");
                y += 85.;
                if !r.migrating && !r.busy {
                    self.outline(
                        17.,
                        y,
                        326.,
                        32.,
                        "Выбрать папку старого Zapret…",
                        "legacy-choose",
                    );
                    y += 41.;
                }
            } else {
                self.body(24.,y,303.,72.,"Не удалось определить владельца службы. Проверьте путь и состояние в оснастке Windows.");
                y += 73.;
            }
            if !r.migrating && !r.busy {
                self.outline(
                    17.,
                    y,
                    326.,
                    32.,
                    "Открыть «Службы» Windows",
                    "legacy-services",
                );
                y += 43.;
            }
        }
        if !r.result.is_empty() {
            self.paragraph(24., y + 10., 306., 105., r.result.clone());
            y += 119.
        }
        y + 25.
    }
}
