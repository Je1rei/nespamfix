impl Ui {
    fn group_click(&mut self, action: &str) {
        let zap = if Choice::from(&self.conf).v2 {
            Package::Z2
        } else {
            Package::Z1
        };
        let s = &mut self.scene.updates;
        if s.stop.is_some() {
            return;
        }
        match action {
            "update-batch" => {
                if !s.checked || s.checking {
                    return;
                }
                let rows = [zap, Package::Tg];
                let changed = rows.iter().any(|&k| {
                    s.data[k as usize].available() && GroupSelection::candidate(s, k).is_some()
                });
                let selected = rows.map(|k| {
                    GroupSelection::candidate(s, k).is_some()
                        && (!changed || s.data[k as usize].available())
                });
                self.scene.backups.cancel_preview();
                s.close_picker();
                s.batch = Some(GroupSelection {
                    rows,
                    selected,
                    preserve: true,
                    pending: vec![],
                });
                self.scene.backups.preview = None;
                self.show(Side::Tool(Tool::Versions));
                self.scene
                    .scroll("sideTool(Versions)")
                    .set_offset(point(px(0.), px(0.)));
            }
            "update-batch-back" => {
                s.batch = None;
            }
            "update-batch-0" | "update-batch-1" => {
                let i = usize::from(action.ends_with('1'));
                let Some(k) = s.batch.as_ref().map(|b| b.rows[i]) else {
                    return;
                };
                if GroupSelection::candidate(s, k).is_some() {
                    let b = s.batch.as_mut().unwrap();
                    b.selected[i] = !b.selected[i];
                }
            }
            "update-batch-preserve" => {
                if let Some(b) = &mut s.batch {
                    if b.selected[0] {
                        b.preserve = !b.preserve;
                    }
                }
            }
            "update-batch-stage" => {
                let Some(b) = &s.batch else { return };
                let targets = b.targets(s);
                if targets.is_empty() {
                    return;
                }
                let names = targets
                    .iter()
                    .map(|r| format!("{} {}", r.kind.name(), r.version))
                    .collect::<Vec<_>>()
                    .join(", ");
                let note = if b.selected[0] && !b.preserve {
                    "Три личных списка -user выбранной версии будут очищены. Перед установкой сохранится резервная копия."
                } else {
                    "Личные списки и настройки сохранятся. Перед заменой создадим резервную копию."
                };
                let restart = ServiceRestart::selected(
                    targets.iter().map(|r| r.kind),
                    self.extra.active.as_ref(),
                    self.extra.active_pid,
                    self.tg_pid,
                );
                let notice = restart.notice();
                s.restart = restart;
                s.batch.as_mut().unwrap().pending = targets;
                self.prompt(
                    format!("Установить {names}? {note}{notice}"),
                    "update-batch-go",
                )
            }
            "update-batch-go" => {
                let Some(b) = &s.batch else { return };
                if b.rows[0] != zap || b.pending.is_empty() || b.targets(s) != b.pending {
                    self.update_switch_error(
                        "Доступные версии изменились. Проверьте обновления ещё раз.".into(),
                    );
                    return;
                }
                let Some(b) = s.batch.take() else { return };
                let restart = std::mem::take(&mut s.restart);
                if restart
                    != ServiceRestart::selected(
                        b.pending.iter().map(|r| r.kind),
                        self.extra.active.as_ref(),
                        self.extra.active_pid,
                        self.tg_pid,
                    )
                {
                    self.update_switch_error(
                        "Состояние служб изменилось. Проверьте версии повторно.".into(),
                    );
                    return;
                }
                let running = restart.any().then(|| updates::services::Request {
                    owners: self.extra.owners.clone(),
                    restart,
                });
                if self.read_only_settings
                    || self.busy
                    || !self.scene.flow.steps.is_empty()
                    || self.scene.core.changing
                    || self.extra.dns.pending
                    || self.refreshing
                    || self.scene.flow.start.is_some()
                    || self.extra.report.is_some()
                    || self.extra.working
                    || self.extra.scanning
                    || self.tg_busy
                    || self.scene.ip_refresh
                    || self.scene.transfer.visible
                    || self.scene.backups.busy
                {
                    self.update_switch_error(
                        "Завершите текущие операции с профилем и компонентами.".into(),
                    );
                    return;
                }
                let flag = Arc::new(AtomicBool::new(false));
                s.begin(flag.clone(), "Проверяю пакеты…");
                let tx = self.tx.clone();
                let settings = self.conf.clone();
                let account = self.account.clone();
                std::thread::spawn(move || {
                    let send = |ev| {
                        let _ = tx.send(Event::Extra(ExtraEvent::Updates(ev)));
                    };
                    let result = updates::install_group(
                        &b.pending,
                        b.preserve,
                        &flag,
                        |v| send(UpdateEvent::Progress(v)),
                        running,
                        || {
                            profile::checkpoint(&settings, account, profile::Reason::Components)
                                .map(drop)
                        },
                    );
                    send(UpdateEvent::Group(result.map(|_| b.pending)))
                });
            }
            _ => {}
        }
    }
    fn choose_after_update(&mut self, k: Package) {
        if matches!(k, Package::Z1 | Package::Z2) {
            let v2 = k == Package::Z2;
            let key = if v2 { "strategyV2" } else { "strategy" };
            if let Some(name) = self.conf[key].as_str()
                && !zapret::names(v2).any(|s| s == name)
                && !(v2 && zapret::recipes::saved(&self.conf, name).is_some())
            {
                self.conf[key] = json!("general");
                self.scene.updates.note.push_str(" · выбрана general");
                self.save()
            }
        }
    }
}
impl Board<'_, '_, '_> {
    fn group_versions(&mut self, b: &GroupSelection) -> f32 {
        let s = &self.ui.scene.updates;
        self.section(25., 14., "ОБНОВИТЬ КОМПОНЕНТЫ");
        self.body(25.,40.,297.,71.,"Выберите компоненты. Если версия уже установлена, программа проверит и переустановит её.");
        self.card(17., 118., 321., 151.);
        for (i, k) in b.rows.into_iter().enumerate() {
            let y = 118. + 75. * i as f32;
            let row = &s.data[k as usize];
            if i == 1 {
                self.line(33., y, 289.)
            }
            self.icon(
                31.,
                y + 26.,
                21.,
                if i == 0 { "Layers" } else { "TelegramLogoIcon" },
            );
            self.title(66., y + 14., 192., k.name());
            if let Some(r) = GroupSelection::candidate(s, k) {
                let next = if row.available() {
                    format!(
                        "{} → {}",
                        row.installed.as_deref().unwrap_or("—"),
                        r.version
                    )
                } else {
                    format!("{} · переустановка", r.version)
                };
                self.sub(66., y + 38., 202., next);
                let key = format!("update-batch-{i}");
                self.switch_for(
                    276.,
                    y + 24.,
                    44.,
                    26.,
                    b.selected[i],
                    &key,
                    &format!("batch/{i}/{}", r.version),
                );
                self.hit_row(17., y, 321., 75., 247., key);
            } else {
                self.sub(
                    66.,
                    y + 38.,
                    250.,
                    if row.pinned {
                        "Версия закреплена"
                    } else if row.installed.is_none() {
                        "Нужна отдельная установка"
                    } else {
                        "Нет подходящей версии"
                    },
                );
            }
        }
        if b.selected[0] {
            self.title(25., 292., 235., "Сохранить файлы -user");
            self.toggle(276., 290., b.preserve, "update-batch-preserve");
            self.hit_row(17., 279., 321., 46., 248., "update-batch-preserve");
            self.body(25.,326.,300.,86.,if b.preserve{"Личные списки доменов и исключений, включая ipset-exclude-user.txt, не изменятся."}else{"Три личных списка -user будут очищены для этой версии Zapret. Их можно вернуть из резервной копии."});
        } else {
            self.body(25.,301.,300.,82.,"Ключ и настройки TgWsProxy сохранятся. Другие версии доступны в меню каждого компонента.");
        }
        self.body(25.,418.,301.,68.,"Сначала проверим пакеты. Перезапустятся только выбранные службы, работающие в этой копии Nespamfix.");
        if b.selected.contains(&true) {
            self.outline(17., 502., 160., 35., "Продолжить", "update-batch-stage");
        }
        self.outline(185., 502., 153., 35., "Назад", "update-batch-back");
        558.
    }
}
