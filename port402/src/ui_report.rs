// Only aggregate settings enter this snapshot. No account data, command
// lines, server addresses or process lists are passed to the report worker.
impl Ui {
    fn collecting_report(&self) -> bool {
        self.extra
            .report
            .as_ref()
            .is_some_and(|(support, _)| *support)
    }
    fn support_label(&self) -> String {
        match self.extra.report.as_ref() {
            Some((true, p)) if p.cancel.load(Ordering::Acquire) => "Отменяю…".into(),
            Some((true, p)) => format!(
                "Отмена · {}/{}",
                p.done.load(Ordering::Acquire),
                crate::support_report::TOTAL
            ),
            _ => "Отчёт для поддержки".into(),
        }
    }
    fn report_snapshot(&self) -> crate::support_report::Snapshot {
        let plan = Plan::from_settings(&self.conf);
        let c = Choice::from(&self.conf);
        let mode = match plan.mode {
            crate::selection::Mode::All => "все приложения",
            crate::selection::Mode::OnlySelected => "только выбранные",
            crate::selection::Mode::ExceptSelected => "кроме выбранных",
        };
        let checked = &self.conf[if c.v2 {
            "strategyCacheV2"
        } else {
            "strategyCacheV1"
        }];
        let count = |key: &str| checked[key].as_array().map_or(0, Vec::len);
        let yes = |flag: bool| if flag { "да" } else { "нет" };
        let state = |ours: bool, other: bool| {
            if ours {
                "запущен"
            } else if other {
                "другая установка"
            } else {
                "не запущен"
            }
        };
        let enabled = |key: &str| yes(self.flag(key));
        let strategy = if c.custom.is_some() {
            "пользовательская".into()
        } else if c.generated.is_some() {
            "подобрана автоматически".into()
        } else {
            zapret::names(c.v2)
                .find(|n| n == &c.name)
                .unwrap_or_else(|| "не выбрана".into())
        };
        let mods = self.enabled_mods();
        let active = |index: usize| mods.iter().filter(|(k, _)| *k == index).count();
        let scenario = self.scenario();
        let steam = if !c.v2 {
            "Режим Steam доступен в Zapret 2".into()
        } else {
            format!(
                "Выбран режим «{}». В процессе этой установки · {}.",
                c.steam_label(),
                self.extra
                    .active
                    .as_ref()
                    .filter(|v| v.v2)
                    .map(|v| v.steam_label())
                    .unwrap_or("нет данных")
            )
        };
        let mut settings = format!(
            "Сеть доступна · {}\nZapret {} · {}\nTgWsProxy · {}\nСтратегия · {strategy}\nПроверенных стратегий · {} рабочих, {} частично\n\
        \n== Настройки ==\nZapret · {}   TgWsProxy · {}   VPN · {}\n\
        Автопочинка · {}   Макс. производительность · {}   Экономия видеокарты · {}\n\
        Игровой фильтр · {}   YouTube WS · {}   Steam · {}\n\
        Режим IPSet · {}\nМоды · стратегии {}   списки {}   hosts {}\nСхема · при включении {}   при выключении {}   по запуску программ {}\n",
            yes(self.status.0),
            if c.v2 { 2 } else { 1 },
            state(self.extra.active.is_some(), self.status.1),
            state(self.tg_owned, self.status.2),
            count("ValidConfigs"),
            count("PartialConfigs"),
            enabled("enableZapret"),
            enabled("enableTgWsProxy"),
            enabled("enableVpn"),
            enabled("watchStrategy"),
            enabled("reduceMotion"),
            enabled("lowQuality"),
            ["выключен", "TCP", "UDP", "TCP и UDP"][c.games as usize],
            if c.v2 {
                zapret::modes::VIDEO_NAMES[c.video as usize]
            } else {
                "недоступен"
            },
            c.steam_label(),
            if c.any {
                "все адреса"
            } else if c.full {
                "по списку"
            } else {
                "выключен"
            },
            active(0),
            active(1),
            active(2),
            scenario.start.len(),
            scenario.stop.len(),
            scenario.watch.len()
        );
        settings.push_str(&format!("VPN подключён · {}   Режим · {mode}\nПриложений · {}   Киллсвитч · {}   Блокировка активна · {}   Подписок · {}",
          yes(self.vpn_active),plan.applications.len(),yes(plan.guarded()),self.guard.map(yes).unwrap_or("не проверялась"),
          self.account.as_ref().map_or(0,|a|1+a.others.len())));
        let mut checks: Vec<_> = self
            .checks
            .iter()
            .map(|(name, msg, ok)| {
                crate::journal::export_line(&format!(
                    "{} · {name} · {msg}",
                    if *ok { "OK" } else { "—" }
                ))
            })
            .collect();
        if !self.discord_udp.is_empty() {
            checks.push(crate::journal::export_line(&format!(
                "Discord · {}",
                self.discord_udp
            )))
        }
        crate::support_report::Snapshot {
            v2: c.v2,
            settings,
            checks: checks.join("\n"),
            lines: self.logs.clone(),
            journal_root: self.journal_status.warning().is_none().then(store::root),
            steam,
        }
    }
    fn write_report(&mut self, support: bool) {
        if let Some((running, p)) = &self.extra.report {
            if support && *running {
                p.cancel.store(true, Ordering::Release)
            } else {
                self.log("Сначала завершите сохранение текущего файла")
            }
            return;
        }
        if self.scene.updates.stop.is_some()
            || self.scene.core.changing
            || self.extra.working
            || self.scene.backups.busy
        {
            self.log("Дождитесь окончания операции с компонентами");
            return;
        }
        let tx = self.tx.clone();
        let progress = Arc::new(crate::support_report::Progress::default());
        self.extra.report = Some((support, progress.clone()));
        self.log(if support {
            "Собираю отчёт и проверяю сайты. Файл останется на компьютере."
        } else {
            "Сохраняю журналы компонентов…"
        });
        let snapshot = self.report_snapshot();
        std::thread::spawn(move || {
            let result = snapshot.save(support, &progress);
            let _ = tx.send(Event::Extra(ExtraEvent::Report(support, result)));
        });
    }
    fn report_ready(&mut self, support: bool, result: Result<std::path::PathBuf, String>) {
        self.extra.report = None;
        match result {
            Ok(path) => {
                let title = if support {
                    "Отчёт"
                } else {
                    "Журнал"
                };
                let place = if updates::isolated_guest() {
                    "в тестовой папке"
                } else {
                    "на рабочем столе"
                };
                self.log(format!(
                    "{title} сохранён {place} · {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
                if support && !updates::isolated_guest() {
                    let _ = desktop::reveal(&path);
                }
            }
            Err(e) => self.log(e),
        }
    }
}
