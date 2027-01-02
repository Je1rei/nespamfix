enum BackupEvent {
    List(u64, Vec<profile::Entry>),
    Initial(Result<bool, String>),
    Wrote(Result<String, String>, Vec<String>),
    Preview(u64, profile::Entry, Result<profile::Preview, String>),
    Restored(updates::services::Restoring, Vec<String>),
    Windows(Result<profile::network::RestoredSection, String>),
}
impl Ui {
    fn check_initial_backup(&mut self) {
        if self.read_only_settings
            || Plan::read_settings(&self.conf).is_err()
            || !self.scene.backups.start_initial()
        {
            return;
        }
        let (settings, account) = (self.conf.clone(), self.account.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = profile::ensure_baseline(&settings, account);
            let _ = tx.send(Event::Extra(ExtraEvent::Backup(BackupEvent::Initial(
                result,
            ))));
        });
    }
    fn load_history(&mut self) {
        self.scene.backups.list_epoch += 1;
        let epoch = self.scene.backups.list_epoch;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Extra(ExtraEvent::Backup(BackupEvent::List(
                epoch,
                profile::history(),
            ))));
        });
    }
    fn receive_backup(&mut self, ev: BackupEvent) {
        if let BackupEvent::Initial(result) = ev {
            if !self.scene.backups.finish_initial() {
                return;
            }
            if let Err(e) = result {
                self.log(format!("Исходная копия не создана. {e}"));
            } else if self.side == Side::Tool(Tool::Versions) {
                self.load_history();
            }
            // Respect subsequent navigation. Completing the snapshot must
            // never reopen a panel the user has left.
            if self.side == Side::Services {
                self.service_status();
            }
            if self.page == Page::Mods && self.side == Side::Off {
                self.offer_mods_on_first_visit();
            }
            return;
        }
        if let BackupEvent::List(epoch, items) = ev {
            if epoch == self.scene.backups.list_epoch {
                self.scene.backups.items = items;
            }
            return;
        }
        if let BackupEvent::Preview(epoch, ..) = &ev
            && !self.scene.backups.finish_preview(*epoch)
        {
            return;
        }
        self.scene.backups.busy = false;
        self.scene.backups.steps.clear();
        self.scene.backups.expanded = false;
        let result = match ev {
            BackupEvent::Initial(..) | BackupEvent::List(..) => unreachable!(),
            BackupEvent::Wrote(out, steps) => {
                self.scene.backups.steps = steps;
                self.load_history();
                out
            }
            BackupEvent::Preview(_, entry, res) => match res {
                Ok(preview) => {
                    if self.side == Side::Tool(Tool::Versions)
                        && self.scene.updates.picker.is_none()
                        && self.scene.updates.batch.is_none()
                    {
                        self.scene.backups.preview = Some((entry, preview));
                        self.scene
                            .scroll("sideTool(Versions)")
                            .set_offset(point(px(0.), px(0.)));
                    }
                    self.scene.backups.note.clear();
                    return;
                }
                Err(e) => Err(e),
            },
            BackupEvent::Windows(result) => {
                self.load_history();
                self.scene.backups.preview = None;
                self.scene
                    .scroll("sideTool(Versions)")
                    .set_offset(point(px(0.), px(0.)));
                result.map(|change| {
                    if let Some(active) = change.active {
                        self.conf["activeHosts"] = json!(active);
                        self.scene.hosts = active;
                    }
                    self.extra.dns = Default::default();
                    self.scene.hosts_status.clear();
                    self.scene.hosts_available = false;
                    self.scene.stock_hosts.clear();
                    change.message
                })
            }
            BackupEvent::Restored(out, mut steps) => {
                if let Some(report) = out.running {
                    self.update_owners(*report)
                }
                if let Some(text) = &out.warning {
                    steps.push(text.clone());
                }
                self.scene.backups.steps = steps;
                self.load_history();
                match out.result {
                    Ok((c, a)) => {
                        self.scene.backups.preview = None;
                        self.accept_profile(c, a);
                        self.scan_versions();
                        Ok(match out.warning {
                            Some(w) => format!("Данные восстановлены. {w}"),
                            None => "Настройки и данные восстановлены".into(),
                        })
                    }
                    Err(e) => Err(match out.warning {
                        Some(w) => format!("{e} {w}"),
                        None => e,
                    }),
                }
            }
        };
        self.scene.backups.note = result.unwrap_or_else(|e| e);
        self.log(self.scene.backups.note.clone());
    }
    fn accept_profile(&mut self, c: Value, a: Option<store::Account>) {
        self.conf = c;
        self.read_only_settings = false;
        self.economy
            .store(self.flag("reduceMotion"), Ordering::Relaxed);
        self.scene.subscriptions.invalidate();
        self.account = a;
        self.ping = None;
        self.scene.details.library.clear();
        self.extra.dns = Default::default();
        self.scene.updates.invalidate_profile();
        self.scene.pending_ip = None;
        if let Some(t) = &self.tray {
            t.dns_enabled(self.flag("trayDns"));
        }
        self.go(Page::Home);
    }
    fn restore_profile_command(&mut self, mode: &str, confirmed: bool) {
        let full = mode == "complete";
        let restart = self.service_restart([Package::Z1, Package::Z2, Package::Tg]);
        let local = if !full && !restart.any() && !self.read_only_settings {
            self.scene.backups.preview.as_ref().and_then(|(_, view)| view.local_settings.clone())
        } else {
            None
        };
        let access = if local.is_some() {
            RestoreAccess::SettingsOnly
        } else {
            RestoreAccess::PauseOwned
        };
        if !self.may_restore_profile(access) {
            return;
        }
        if full && (self.read_only_settings || !self.admin_prompt()) {
            return;
        }
        let Some((entry, view)) = &self.scene.backups.preview else {
            return;
        };
        if full && view.bundle.is_none() {
            self.log("Состав копии изменился. Сравните её заново.");
            return;
        }
        let entry = entry.clone();
        let review = full.then(|| view.bundle.clone()).flatten();
        if !confirmed && (full || restart.any()) {
            let info = if full {
                let hosts = view.windows.iter().any(|r| r.hosts());
                let dns = view.windows.iter().filter(|r| !r.hosts()).count();
                format!(
                    "Вернуть профиль, версии компонентов и изменения Windows из копии от {}? DNS · адаптеров {dns}. Блоки hosts · {}. Сначала сохранится копия.",
                    entry.date,
                    if hosts { "да" } else { "нет" }
                )
            } else {
                format!(
                    "Вернуть {} из копии от {}? Перед восстановлением сохраним текущее состояние.",
                    if mode == "all" {
                        "профиль и компоненты"
                    } else {
                        "профиль"
                    },
                    entry.date
                )
            };
            let pause = if restart.any() {
                " Остановим свои службы и снова запустим включённые."
            } else {
                ""
            };
            self.scene.backups.restart = Some((mode.to_owned(), restart));
            self.prompt(format!("{info}{pause}"), "backup-restore-accepted");
            return;
        }
        let tx = self.tx.clone();
        let owners = self.extra.owners.clone();
        let current = self.conf.clone();
        let account = self.account.clone();
        let packages = mode != "profile";
        self.scene.backups.busy = true;
        self.scene.backups.note = "Сверяю копию и сохраняю текущее состояние…".into();
        std::thread::spawn(move || {
            let mut steps = Vec::new();
            let operation = updates::services::Request { owners, restart };
            let result = operation.restore(|| match (review, local) {
                (None, Some(token)) => profile::bundle::restore_settings(
                    &entry, &token, &current, account, &mut steps,
                ),
                (Some(token), _) => {
                    profile::bundle::restore(&entry, &token, &current, account, &mut steps)
                }
                (None, None) => profile::restore_entry(&entry, &current, account, packages, &mut steps),
            });
            let _ = tx.send(Event::Extra(ExtraEvent::Backup(BackupEvent::Restored(
                result, steps,
            ))));
        });
    }
    fn confirm_restore(&mut self, accepted: bool) {
        let Some((mode, before)) = self.scene.backups.restart.take() else {
            return;
        };
        if !accepted {
            return;
        }
        if before != self.service_restart([Package::Z1, Package::Z2, Package::Tg]) {
            self.log("Состав работающих компонентов изменился. Сравните копию повторно.");
            return;
        }
        self.restore_profile_command(&mode, true);
    }
    fn backup_action(&mut self, key: &str) {
        if self.scene.backups.busy {
            return;
        }
        if key == "backup-details" {
            let b = &mut self.scene.backups;
            b.expanded = !b.expanded;
            return;
        }
        if self.scene.updates.picker.is_some() {
            self.close_version_picker();
        }
        let get = |prefix: &str| {
            key.strip_prefix(prefix)
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|i| self.scene.backups.items.get(i).cloned())
        };
        let tx = self.tx.clone();
        let send = move |ev| {
            let _ = tx.send(Event::Extra(ExtraEvent::Backup(ev)));
        };
        if let Some((id, confirmed)) = key
            .strip_prefix("backup-network-")
            .map(|v| (v, false))
            .or_else(|| {
                key.strip_prefix("backup-return-network-")
                    .map(|v| (v, true))
            })
        {
            let Some((entry, view)) = &self.scene.backups.preview else {
                return;
            };
            let Some((i, row)) = id.parse::<usize>().ok().and_then(|i| {
                view.windows
                    .get(i)
                    .filter(|r| r.enabled())
                    .map(|r| (i, r.clone()))
            }) else {
                return;
            };
            let entry = entry.clone();
            if !confirmed {
                self.prompt(row.confirm, &format!("backup-return-network-{i}"));
                return;
            }
            if self.read_only_settings {
                self.repair_prompt();
                return;
            }
            if !self.may_restore() || !self.admin_prompt() {
                return;
            }
            self.scene.backups.busy = true;
            self.scene.backups.note = "Проверяю состояние сети и создаю копию…".into();
            let (settings, account) = (self.conf.clone(), self.account.clone());
            std::thread::spawn(move || {
                send(BackupEvent::Windows(profile::network::restore(
                    &entry, &row, &settings, account,
                )));
            });
            return;
        }
        if let Some(item) = get("backup-preview-") {
            if self.busy || self.refreshing {
                return;
            }
            let epoch = self.scene.backups.start_preview();
            let (settings, account) = (self.conf.clone(), self.account.clone());
            std::thread::spawn(move || {
                let preview = profile::compare(&item, &settings, account);
                send(BackupEvent::Preview(epoch, item, preview));
            });
        } else if let Some(item) = get("backup-delete-") {
            let text = format!(
                "Удалить копию от {}? Восстановить её после удаления будет нельзя.",
                item.date
            );
            self.scene.backups.pending = Some(item);
            self.prompt(text, "backup-delete-confirm");
        } else {
            match key {
                "version-backup" => {
                    if self.read_only_settings || Plan::read_settings(&self.conf).is_err() {
                        self.repair_prompt();
                        return;
                    }
                    if self.busy || self.refreshing {
                        self.log("Дождитесь завершения операции");
                        return;
                    }
                    self.scene.backups.busy = true;
                    self.scene.backups.note = "Создаю и проверяю копию…".into();
                    let (settings, account) = (self.conf.clone(), self.account.clone());
                    std::thread::spawn(move || {
                        let mut steps = Vec::new();
                        let result = profile::backup(&settings, account, &mut steps);
                        send(BackupEvent::Wrote(result, steps))
                    });
                }
                "backup-close" => {
                    self.scene.backups.preview = None;
                    self.scene.backups.note.clear();
                }
                "backup-delete-confirm" => {
                    if let Some(item) = self.scene.backups.pending.take() {
                        self.receive_backup(BackupEvent::Wrote(
                            item.delete().map(|_| "Копия удалена".into()),
                            Vec::new(),
                        ));
                    }
                }
                "backup-restore-all" | "backup-restore-profile" | "backup-restore-complete" => {
                    self.restore_profile_command(key.trim_start_matches("backup-restore-"), false)
                }
                _ => {}
            }
        }
    }
}
impl Board<'_, '_, '_> {
    fn backup_details(&mut self, mut y: f32) -> f32 {
        let b = &self.ui.scene.backups;
        self.outline(
            17.,
            y,
            125.,
            27.,
            if b.expanded {
                "Скрыть"
            } else {
                "Подробнее"
            },
            "backup-details",
        );
        y += 35.;
        if b.expanded {
            let steps = &b.steps[b.steps.len().saturating_sub(6)..];
            self.card(17., y, 327., 16. + 23. * steps.len() as f32);
            for (i, line) in steps.iter().enumerate() {
                self.label(
                    28.,
                    y + 8. + i as f32 * 23.,
                    305.,
                    line.clone(),
                    12.,
                    TEXT,
                    false,
                );
            }
            y += 24. + 23. * steps.len() as f32;
        }
        y
    }
    fn backup_rows(&mut self, mut y: f32) -> f32 {
        let b = &self.ui.scene.backups;
        self.action_heading(Face::new(25., y, 195., 28.), "РЕЗЕРВНЫЕ КОПИИ", 11.);
        self.outline(
            227.,
            y,
            117.,
            28.,
            if b.busy {
                "Подождите…"
            } else {
                "Создать копию"
            },
            "version-backup",
        );
        y += 34.;
        if !b.note.is_empty() {
            self.body(25., y + 3., 309., 56., b.note.clone());
            y += if b.note.chars().count() > 40 {
                55.
            } else {
                29.
            };
        }
        if !b.note.is_empty() && !b.busy && b.steps.len() > 1 {
            y = self.backup_details(y);
        }
        if b.items.is_empty() {
            self.card(17., y, 327., 40.);
            self.sub(32., y + 12., 288., "Пока нет сохранённых копий");
            y += 49.;
        } else {
            for (i, item) in b.items.iter().enumerate() {
                let mut wrapper = self
                    .cx
                    .text_system()
                    .line_wrapper(font(self.ui.scene.text_face), px(12.));
                let lines = item
                    .contents
                    .iter()
                    .map(|text| {
                        let breaks = wrapper
                            .wrap_line(
                                &[LineFragment::text(text)],
                                px(296.),
                                IndentAdjustment::NoIndent,
                            )
                            .count();
                        (text, (breaks + 1) as f32 * 16.7)
                    })
                    .collect::<Vec<_>>();
                let height = 62. + lines.iter().map(|(_, h)| *h).sum::<f32>();
                self.card(17., y, 327., height);
                let (kind, color) = if item.baseline {
                    ("Исходная", GREEN)
                } else if item.automatic {
                    ("Авто", 0xe9a64a)
                } else {
                    ("Вручную", BLUE)
                };
                self.strong(
                    32.,
                    y + 10.,
                    195.,
                    item.title,
                    13.5,
                    if item.readable { FG } else { 0xe9a64a },
                );
                self.add_text(
                    rect(32., y + 31., 288., 19.)
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.7))
                                .text_color(rgb(self.color(TEXT)))
                                .child(format!(
                                    "{}  ·  {} КБ  ·  ",
                                    item.date,
                                    item.size.div_ceil(1024)
                                )),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .line_height(px(16.7))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(self.color(color)))
                                .child(kind),
                        ),
                );
                let mut line_y = y + 51.;
                for (text, h) in lines {
                    self.add_text(
                        rect(32., line_y, 296., h + 1.)
                            .text_size(px(12.))
                            .line_height(px(16.7))
                            .text_color(rgb(self.color(TEXT)))
                            .overflow_hidden()
                            .child(text.clone()),
                    );
                    line_y += h;
                }
                if item.readable {
                    self.actions.subject((item.selection_key(), "compare"));
                    self.outline(
                        232.,
                        y + 10.,
                        75.,
                        28.,
                        "Сравнить",
                        &format!("backup-preview-{i}"),
                    );
                    self.actions.subject((item.selection_key(), "row"));
                    self.hit(
                        20.,
                        y + 4.,
                        205.,
                        height - 8.,
                        format!("backup-preview-{i}"),
                    );
                }
                self.actions.subject((item.selection_key(), "delete"));
                self.icon_action(
                    Face::new(307., y + 10., 29., 30.), 16., "Trash", format!("backup-delete-{i}"),
                );
                self.actions.clear_subject();
                y += height + 7.;
            }
        }
        self.body(25.,y+4.,310.,76.,"В копии хранятся настройки, подписки, моды, списки IP и версии компонентов. Свои изменения DNS и hosts можно вернуть отдельно.");
        y + 77.
    }
    fn backup_diff(&mut self, entry: &profile::Entry, preview: &profile::Preview) -> f32 {
        self.title(23., 23., 308., "Восстановление копии");
        self.sub(23., 49., 308., entry.date.clone());
        let mut y = 87.;
        if preview.lines.is_empty() && preview.packages.is_empty() {
            if preview.windows.is_empty() {
                self.title(23., y, 308., "Восстанавливать нечего");
                self.sub(23., y + 25., 310., "Текущие данные совпадают с копией.");
                y += 67.;
            }
        } else {
            for (title, items) in [
                ("ИЗМЕНИТСЯ В ПРОФИЛЕ", &preview.lines),
                ("ВЕРСИИ КОМПОНЕНТОВ", &preview.packages),
            ] {
                if items.is_empty() {
                    continue;
                }
                self.section(25., y, title);
                y += 23.;
                let h = items.len() as f32 * 35. + 12.;
                self.card(17., y, 327., h);
                for (i, line) in items.iter().enumerate() {
                    let top = y + 13. + 35. * i as f32;
                    self.label(32., top, 296., line.clone(), 12.5, FG, false);
                    if i > 0 {
                        self.line(32., top - 8., 295.);
                    }
                }
                y += h + 18.;
            }
            self.body(23.,y,311.,80.,"Сначала сохранится копия текущего профиля. Настройки запуска, системные DNS и hosts останутся без изменений.");
            y += 74.;
            if !self.ui.scene.backups.busy {
                self.solid(
                    17.,
                    y,
                    327.,
                    34.,
                    if preview.packages.is_empty() {
                        "Восстановить"
                    } else {
                        "Восстановить с компонентами"
                    },
                    "backup-restore-all",
                );
                y += 43.;
                if !preview.packages.is_empty() && !preview.lines.is_empty() {
                    self.outline(
                        17.,
                        y,
                        327.,
                        34.,
                        "Восстановить только профиль",
                        "backup-restore-profile",
                    );
                    y += 43.;
                }
            }
        }
        y += 11.;
        self.section(25., y, "СЕТЕВЫЕ НАСТРОЙКИ WINDOWS");
        y += 25.;
        if preview.windows.is_empty() {
            self.body(
                24.,
                y,
                310.,
                52.,
                if preview.with_windows {
                    "Сохранённые сетевые параметры совпадают."
                } else {
                    "В этой копии нет системных параметров DNS и hosts."
                },
            );
            y += 52.;
        } else {
            for (i, row) in preview.windows.iter().enumerate() {
                let height = if row.enabled() { 122. } else { 80. };
                self.card(17., y, 327., height);
                self.label(31., y + 11., 299., row.label.clone(), 13.2, FG, true);
                self.body(31., y + 34., 299., 46., row.detail.clone());
                if row.enabled() && !self.ui.scene.backups.busy {
                    self.outline(
                        31.,
                        y + 80.,
                        299.,
                        30.,
                        if row.hosts() {
                            "Вернуть записи hosts…"
                        } else {
                            "Вернуть DNS адаптера…"
                        },
                        &format!("backup-network-{i}"),
                    );
                }
                y += height + 9.;
            }
            if preview.bundle.is_some() {
                self.body(24.,y+2.,310.,76.,"Можно вернуть всё вместе или только выбранный раздел. Автозапуск, сценарии и публичный статус останутся без изменений.");
                y += 82.;
                if !self.ui.scene.backups.busy {
                    self.solid(
                        17.,
                        y,
                        327.,
                        34.,
                        "Восстановить всё вместе…",
                        "backup-restore-complete",
                    );
                    y += 48.;
                }
            } else {
                let warning = preview.bundle_warning.as_deref().unwrap_or(
                    "Для части параметров нет подтверждённой истории. Доступные разделы можно вернуть отдельно."
                );
                self.body(24., y + 2., 310., 96., warning);
                y += 100.;
            }
        }
        let b = &self.ui.scene.backups;
        if !b.note.is_empty() {
            self.body(23., y, 310., 97., b.note.clone());
            y += 98.;
            if !b.busy && b.steps.len() > 1 {
                y = self.backup_details(y);
            }
        }
        self.outline(17., y, 327., 34., "Назад к копиям", "backup-close");
        y + 56.
    }
}
