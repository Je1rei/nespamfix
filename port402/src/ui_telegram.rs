use crate::tg_meter::{Meter, Progress as MediaProgress};
include!("ui_tg_edit.rs");
impl AuxUi {
    fn tg_action(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let u = main.read(cx);
        self.status.clear();
        match action {
            "measure" if self.tg.probe.is_some() => {
                self.status = "Сначала завершите сравнение пресетов.".into();
            }
            "measure" if self.tg.measurement.is_some() => {
                self.tg.measurement = None;
                self.tg.progress = "Замер остановлен".into();
            }
            "measure" => {
                let Some(pid) = u.tg_pid.filter(|_| !u.tg_busy) else {
                    self.tg.progress = "Сначала запустите TgWsProxy в разделе «Сервисы».".into();
                    return;
                };
                let port = u.tg_port();
                let stamp = Instant::now();
                self.tg.measurement = Some(stamp);
                self.tg.progress = "Ожидание загрузки в Telegram…".into();
                cx.spawn(async move |weak, cx| {
                    let mut meter = Meter::new(pid, port);
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(210))
                            .await;
                        let ok = weak
                            .update(cx, |v, cx| {
                                if v.tg.measurement != Some(stamp) {
                                    return false;
                                }
                                let running = v
                                    .owner
                                    .upgrade()
                                    .is_some_and(|o| o.read(cx).tg_pid == Some(pid));
                                if !running {
                                    v.tg.measurement = None;
                                    v.tg.progress = "Прокси остановлен. Повторите замер.".into();
                                    cx.notify();
                                }
                                running
                            })
                            .unwrap_or(false);
                        if !ok {
                            break;
                        }
                        let result;
                        (meter, result) = cx
                            .background_executor()
                            .spawn(async move {
                                let result = meter.advance();
                                (meter, result)
                            })
                            .await;
                        let more = weak
                            .update(cx, |v, cx| {
                                if v.tg.measurement != Some(stamp) {
                                    return false;
                                }
                                let done = matches!(result, Err(_) | Ok(MediaProgress::Done(..)));
                                v.tg.progress = match result {
                                    Err(e) => e,
                                    Ok(MediaProgress::Waiting) => {
                                        "Ожидание загрузки в Telegram…".into()
                                    }
                                    Ok(MediaProgress::Running(dc, mb)) => {
                                        format!("DC{dc}    ·    {mb:.1} из 32 МБ")
                                    }
                                    Ok(MediaProgress::Done(dc, rate)) => {
                                        format!("DC{dc}    ·    {rate:.2} МБ/с    ·    32 МБ")
                                    }
                                };
                                if done {
                                    v.tg.measurement = None;
                                }
                                cx.notify();
                                !done
                            })
                            .unwrap_or(false);
                        if !more {
                            break;
                        }
                    }
                })
                .detach()
            }
            "copy" if !u.tg_busy => {
                if self.tg.dirty() {
                    self.status = "Сохраните изменения перед копированием.".into();
                    return;
                }
                let exists = self.tg.form.as_ref().is_some_and(|f| f.has_file());
                match crate::tg::link(u.tg_port(), u.flag("tgWsProxyCheckUpdates"), false) {
                    Ok(url) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                        if !exists {
                            self.tg = TgDialog::load(&u.conf);
                        }
                        self.status = "Ссылка с секретом скопирована".into();
                    }
                    Err(e) => self.status = e,
                }
            }
            _ => {
                if let Err(e) = self.tg_settings_action(action, cx) {
                    self.status = e
                }
            }
        }
    }
}
impl Board<'_, '_, '_> {
    fn telegram_dialog(&mut self, d: &AuxUi) {
        let u = self.ui;
        self.strong(23., 19., 110., "TgWsProxy", 19.3, FG);
        let version = u.scene.updates.data[Package::Tg as usize]
            .installed
            .as_ref()
            .unwrap_or(&d.tg.version);
        self.label(131., 25., 170., version.clone(), 12.1, TEXT, false);
        self.aux_close(512., 24.);
        // Child controls are tab-specific. The selector itself is not.
        self.actions.layer("telegram-tabs");
        self.segments(
            23.,
            58.,
            506.,
            &["Стратегии", "Все настройки"],
            d.tab,
            "tab",
        );
        self.actions.layer(("aux", d.kind, d.tab, d.waiting_for_restore));
        if d.tab == 0 {
            let progress = &d.tg;
            self.tg_presets(d);
            self.glass_plate(23., 410., 496., 145., 16., true);
            self.label(38., 424., 349., "Скорость загрузки · 32 МБ", 14.5, FG, true);
            self.label(
                38.,
                445.,
                352.,
                format!(
                    "Стратегия · {}",
                    progress
                        .active
                        .and_then(|i| progress.presets.get(i).map(|p| p.title.as_str()))
                        .unwrap_or("Свои настройки")
                ),
                12.4,
                TEXT,
                false,
            );
            self.outline(
                395.,
                430.,
                109.,
                28.,
                if progress.measurement.is_none() {
                    "Начать замер"
                } else {
                    "Остановить"
                },
                "measure",
            );
            self.label(
                38.,
                469.,
                469.,
                "В Telegram скачивайте один и тот же файл от 50 МБ. Не запускайте видео в",
                12.3,
                TEXT,
                false,
            );
            self.label(
                38.,
                487.,
                469.,
                "плеере и приостановите другие загрузки.",
                12.3,
                TEXT,
                false,
            );
            self.add(rect(38., 515., 466., 1.).bg(self.ink(TEXT, 0.22)));
            self.label(
                38.,
                524.,
                467.,
                if progress.progress.is_empty() {
                    "Для этой стратегии ещё нет замеров.".into()
                } else {
                    progress.progress.clone()
                },
                12.4,
                TEXT,
                false,
            );
        } else {
            self.tg_fields(d)
        }
        let status = if !d.tg.failure.is_empty() {
            &d.tg.failure
        } else {
            &d.status
        };
        if !status.is_empty() {
            self.body(23., 631., 506., 41., status.clone())
        }
    }
}
