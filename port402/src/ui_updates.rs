use crate::updates::{self, KINDS, Kind as Package};
include!("ui_group_update.rs");
use crate::update_panel::{GroupSelection, UpdatePanel};
enum UpdateEvent {
    Service(u64, String, [Option<String>; 3]),
    Group(Result<Vec<updates::Release>, String>),
    Report(u64, Box<updates::Report>),
    Progress(updates::Progress),
    Complete(Result<updates::Done, String>),
    Prepared(Result<Box<updates::handoff::Transfer>, String>),
}
impl Ui {
    fn service_status(&mut self) {
        let s = &mut self.scene.updates;
        if s.reading
            || s.when
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            return;
        }
        s.reading = true;
        let seq = s.read_id;
        let tx = self.tx.clone();
        let presets = dns::presets(&self.conf);
        std::thread::spawn(move || {
            let local = [Package::Z1, Package::Z2, Package::Tg].map(|k| updates::installed(k).ok());
            let state = crate::traffic::uplinks()
                .into_iter()
                .next()
                .and_then(|(i, _)| dns::read(i).ok());
            let label = state
                .map(|s| s.friendly_name(&presets))
                .unwrap_or_else(|| "Нет данных".into());
            let _ = tx.send(Event::Extra(ExtraEvent::Updates(UpdateEvent::Service(
                seq, label, local,
            ))));
        });
    }
    fn fetch_versions(&mut self) {
        let s = &mut self.scene.updates;
        if s.checking || s.stop.is_some() {
            return;
        }
        let seq = s.scan_id;
        s.checking = true;
        s.note.clear();
        s.failed = false;
        s.close_picker();
        s.cancel_confirmation();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let report = updates::scan();
            let _ = tx.send(Event::Extra(ExtraEvent::Updates(UpdateEvent::Report(
                seq,
                Box::new(report),
            ))));
        });
    }
    fn update_switch_error(&mut self, e: String) {
        self.scene.updates.finish();
        self.scene.updates.failed = true;
        self.scene.updates.note = e.clone();
        self.log(e)
    }
    fn update_received(&mut self, ev: UpdateEvent) {
        let s = &mut self.scene.updates;
        match ev {
            UpdateEvent::Group(result) => {
                s.finish();
                s.failed = result.as_ref().is_err_and(|e| e != updates::CANCEL);
                s.invalidate_local();
                match result {
                    Ok(changed) => {
                        let names = changed
                            .iter()
                            .map(|r| format!("{} {}", r.kind.name(), r.version))
                            .collect::<Vec<_>>()
                            .join(", ");
                        s.note = format!("Установлено · {names}");
                        for r in &changed {
                            let row = &mut s.data[r.kind as usize];
                            row.installed = Some(r.version.clone());
                            row.pinned = false;
                            if let Some(i) = [Package::Z1, Package::Z2, Package::Tg]
                                .iter()
                                .position(|k| *k == r.kind)
                            {
                                self.scene.installed[i] = true;
                            }
                        }
                        for r in changed {
                            self.choose_after_update(r.kind)
                        }
                    }
                    Err(e) => s.note = e,
                }
                self.log(self.scene.updates.note.clone());
                self.load_history();
            }
            UpdateEvent::Service(seq, dns, v) => {
                let Some(installed) = s.receive_local(seq, dns, v) else {
                    return;
                };
                self.scene.installed = installed;
            }
            UpdateEvent::Report(seq, data) => {
                if seq != s.scan_id {
                    return;
                }
                s.invalidate_local();
                s.data = *data;
                s.checked = true;
                s.checking = false;
                s.finish_startup_scan();
                self.scene.installed = [Package::Z1, Package::Z2, Package::Tg]
                    .map(|k| s.data[k as usize].installed.is_some());
                let summary = s.summary();
                let mut lines = Vec::new();
                for kind in KINDS {
                    let row = &s.data[kind as usize];
                    if let Some(reason) = &row.error {
                        lines.push(format!("Обновления · {} · {reason}",kind.name()));
                    }
                    if let Some(note) = &row.source_note {
                        let found = row.latest.as_ref().map(|r| r.version.as_str()).unwrap_or("—");
                        lines.push(format!("Обновления · {} {found} · {note}",kind.name()));
                    }
                }
                let important = !lines.is_empty() || s.available_count() > 0;
                for line in lines { self.record(line); }
                if important { self.log(summary); } else { self.record(summary); }
            }
            UpdateEvent::Progress(updates::Progress::Running(report)) => {
                self.update_owners(*report)
            }
            UpdateEvent::Progress(event) => {
                let step=match &event {updates::Progress::Step(msg)=>Some(msg.clone()),_=>None};
                s.receive_progress(event);
                if let Some(step)=step {self.record(step);}
            }
            UpdateEvent::Prepared(result) => {
                if s.stop.as_ref().is_some_and(|v| v.load(Ordering::Acquire)) {
                    self.update_switch_error("Перезапуск отменён".into())
                } else {
                    match result {
                        Ok(pending) => s.switch = Some(pending),
                        Err(e) => self.update_switch_error(e),
                    }
                }
            }
            UpdateEvent::Complete(result) => {
                s.invalidate_local();
                s.finish();
                s.failed = result.as_ref().is_err_and(|e| e != updates::CANCEL);
                match result {
                    Ok(updates::Done::Component(k, v, pinned)) => {
                        let row = &mut s.data[k as usize];
                        row.installed = Some(v.clone());
                        row.pinned = pinned;
                        s.note = format!("{} {v} установлен", k.name());
                        self.scene.installed[match k {
                            Package::Z1 => 0,
                            Package::Z2 => 1,
                            _ => 2,
                        }] = true;
                        self.choose_after_update(k);
                    }
                    Ok(updates::Done::Client(build)) => {
                        s.staged = Some(build);
                        self.record("Файлы Nespamfix проверены. Подготовка перезапуска.".to_owned());
                        self.restart_checked_client();
                        return;
                    }
                    Err(e) => s.note = e,
                }
                self.log(self.scene.updates.note.clone());
                self.load_history();
            }
        }
    }
    fn prepare_update(&mut self, r: updates::Release) {
        let k = r.kind;
        let row = &self.scene.updates.data[k as usize];
        let older = row.older(&r);
        let pin = older && matches!(k, Package::Z1 | Package::Z2);
        if k==Package::App {
            if !self.scene.updates.checking && self.scene.updates.stop.is_none() && self.scene.updates.batch.is_none()
                && row.latest.as_ref()==Some(&r) && row.available() {
                self.close_version_picker();
                self.scene.updates.inline_app=Some(r);
                self.scene.updates.failed=false;
                self.scene.updates.note.clear();
            }
            return;
        }
        let note = if pin {
            "Эта версия будет закреплена. Обновить её можно вручную."
        } else if older {
            "Старая версия может повлиять на подключение Telegram."
        } else {
            "Сначала будут проверены файлы. Настройки сохранятся."
        };
        let restart = self.service_restart([k]);
        let text = format!(
            "Установить {} {}? {note}{}",
            k.name(),
            r.version,
            restart.notice()
        );
        self.scene.updates.restart = restart;
        self.scene.updates.request = Some(updates::Job { release: r, pin });
        self.prompt(text, "install-confirm");
    }
    fn close_version_picker(&mut self) {
        self.scene.updates.close_picker();
        self.scene.reveal_release.set(false);
        self.scene
            .scroll("sideTool(Versions)")
            .set_offset(point(px(0.), px(0.)));
    }
    fn can_restart_client(&mut self)->bool {
        // App slots are immutable, so updating the client never replaces
        // a running component. Do not apply the profile restore idle gate.
        let problem=if self.vpn_active || self.guard==Some(true) || self.recovering {
            Some("Отключите VPN и снимите блокировку в разделе VPN. Zapret и TgWsProxy можно оставить включёнными.")
        } else if self.read_only_settings || self.extra.report.is_some() || self.refreshing
            || self.scene.meter.busy() && !self.scene.meter.background()
            || self.scene.transfer.visible || self.close_state().changing {
            Some("Дождитесь завершения текущей операции и повторите обновление.")
        } else if crate::classic::root().is_none() && (self.extra.active.is_some() || self.tg_owned || self.port.is_some()) {
            Some("Для смены переносной сборки остановите её локальные процессы.")
        } else {None};
        if let Some(reason)=problem {
            self.scene.updates.note=reason.into();
            self.log(reason);
            return false;
        }
        self.scene.meter.cancel_background();
        true
    }
    fn restart_checked_client(&mut self) {
        if self.scene.updates.stop.is_some() || !self.can_restart_client(){return;}
        let Some(build) = self.scene.updates.staged.clone() else {
            return;
        };
        let flag = Arc::new(AtomicBool::new(false));
        self.scene
            .updates
            .begin(flag.clone(), "Проверяю запуск новой версии…");
        let settings = self.conf.clone();
        let account = self.account.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let ready =
                profile::checkpoint(&settings, account, profile::Reason::Client)
                    .and_then(|_| build.prepare(&flag));
            let _ = tx.send(Event::Extra(ExtraEvent::Updates(UpdateEvent::Prepared(
                ready.map(Box::new),
            ))));
        });
    }
    fn update_click(&mut self, key: &str, cx: &mut Context<Self>) {
        let confirm=self.scene.updates.inline_app.take();
        if key=="update-app-cancel" {return;}
        if key=="update-app-confirm" {
            let Some(release)=confirm else {return;};
            let s=&mut self.scene.updates;
            let row=&s.data[Package::App as usize];
            if self.side!=Side::Tool(Tool::Versions) || s.checking || s.stop.is_some() || !s.checked
                || s.batch.is_some() || s.staged.is_some() || !row.available() || row.latest.as_ref()!=Some(&release){return;}
            s.restart=Default::default();
            s.request=Some(updates::Job{release,pin:false});
            return self.update_click("install-confirm",cx);
        }
        if key.starts_with("update-batch") {
            self.group_click(key);
            return;
        }
        if key == "update-releases" {
            cx.open_url("https://github.com/Je1rei/nespamfix/releases");
            return;
        }
        if matches!(key, "update-notes" | "update-version-notes") {
            let s = &self.scene.updates;
            let source = if key == "update-version-notes" {
                s.selected_release()
            } else {
                s.data[Package::App as usize].latest.as_ref()
            };
            if let Some(r) = source {
                cx.open_url(&r.notes_url())
            }
            return;
        }
        let choose = |p: &str| key.strip_prefix(p).and_then(|n| n.parse::<usize>().ok());
        if let Some(i) = choose("update-versions-")
            && let Some(&k) = KINDS.get(i)
        {
            let s = &mut self.scene.updates;
            if k == Package::App
                || s.checking
                || s.stop.is_some()
                || !s.checked
                || s.batch.is_some()
            {
                return;
            }
            if s.picker == Some(k) {
                self.close_version_picker();
                return;
            }
            self.scene.backups.cancel_preview();
            s.open_picker(k);
            self.scene.reveal_release.set(true);
            self.scene
                .scroll("release-choices")
                .set_offset(point(px(0.), px(0.)));
        } else if let Some(i) = choose("update-choose-") {
            if self.scene.updates.select_release(i) {
                self.scene.reveal_release.set(true);
            }
        } else if let Some(i) = choose("update-latest-")
            && let Some(s) = self.scene.updates.data.get(i)
        {
            if let Some(r) = s.latest.clone() {
                self.prepare_update(r)
            }
        } else if let Some(i) = choose("update-unpin-")
            && let Some(&k) = KINDS.get(i)
        {
            match updates::unpin(k) {
                Ok(()) => {
                    self.scene.updates.data[i].pinned = false;
                    self.scene.updates.note = "Закрепление снято".into();
                }
                Err(e) => self.log(e),
            }
        } else {
            match key {
                "update-close" => self.close_version_picker(),
                "update-selected" | "update-reinstall" => {
                    if let Some(r) = self
                        .scene
                        .updates
                        .install_selection(key == "update-reinstall")
                        .cloned()
                    {
                        self.prepare_update(r)
                    }
                }
                "install-confirm" => {
                    let Some(job) = self.scene.updates.request.take() else {
                        return;
                    };
                    let k = job.release.kind;
                    let restart = std::mem::take(&mut self.scene.updates.restart);
                    self.close_version_picker();
                    if restart != self.service_restart([k]) {
                        self.update_switch_error(
                            "Состояние служб изменилось. Повторите выбор версии.".into(),
                        );
                        return;
                    }
                    let running = restart.any().then(|| updates::services::Request {
                        owners: self.extra.owners.clone(),
                        restart,
                    });
                    let blocked = self.extra.report.is_some()
                        || self.read_only_settings
                        || self.busy
                        || self.refreshing
                        || self.scene.flow.start.is_some()
                        || self.extra.working
                        || self.extra.scanning
                        || self.tg_busy
                        || self.scene.ip_refresh
                        || self.extra.dns.pending
                        || self.scene.core.changing
                        || self.scene.backups.busy
                        || !self.scene.flow.steps.is_empty()
                        || self.scene.transfer.visible;
                    if k==Package::App && !self.can_restart_client(){return;}
                    if blocked || self.scene.updates.stop.is_some() {
                        self.update_switch_error("Дождитесь завершения текущей операции.".into());
                        return;
                    }
                    let s = &mut self.scene.updates;
                    let flag = Arc::new(AtomicBool::new(false));
                    s.begin(flag.clone(), "Подготовка пакета…");
                    let tx = self.tx.clone();
                    let settings = self.conf.clone();
                    let account = self.account.clone();
                    std::thread::spawn(move || {
                        let send = |ev| {
                            let _ = tx.send(Event::Extra(ExtraEvent::Updates(ev)));
                        };
                        let result = updates::install_checked(
                            &job,
                            &flag,
                            |s| send(UpdateEvent::Progress(s)),
                            running,
                            || {
                                profile::checkpoint(
                                    &settings,
                                    account,
                                    profile::Reason::component(k),
                                )
                                .map(drop)
                            },
                        );
                        send(UpdateEvent::Complete(result))
                    });
                }
                "update-cancel" => self.scene.updates.cancel(),
                "update-restart" => self.restart_checked_client(),
                _ => {}
            }
        }
    }
}
// Release picker and component rows share the Versions scroller. The list
// of tags has its own viewport. Reveal the actions only when opening or
// changing the selection, so normal scrolling never fights a redraw.
impl Board<'_, '_, '_> {
    fn version_choices(&mut self, k: Package, y: f32) -> f32 {
        let state = &self.ui.scene.updates;
        let data = &state.data[k as usize];
        let selected = state.selected.and_then(|i| data.versions.get(i));
        let current = selected.is_some_and(|r| data.installed.as_ref() == Some(&r.version));
        let older = !current && selected.is_some_and(|r| data.older(r));
        self.label(
            25.,
            y + 6.,
            245.,
            format!("ВЕРСИИ {}", k.name().to_uppercase()),
            11.5,
            TEXT,
            true,
        );
        self.right(256., y + 5., 72., "Закрыть", 12.5, TEXT, true);
        self.hit(260., y, 75., 28., "update-close");
        let card = y + 35.;
        let alert = if data.error.is_some() { 50. } else { 0. };
        let height = (data.versions.len() as f32 * 43. - 1.).clamp(42., 252.);
        let list = card + 5. + alert;
        let warn = list + height + 15.;
        let controls = warn + if older { 80. } else { 0. };
        let bottom = controls + 43.;
        if self.ui.scene.reveal_release.replace(false) {
            let scroll = (bottom + 8. - (self.height - 54.)).clamp(0., y);
            self.ui
                .scene
                .scroll("sideTool(Versions)")
                .set_offset(point(px(0.), px(-scroll)));
        }
        self.card(17., card, 317., bottom - card);
        if alert > 0. {
            self.body(
                32.,
                card + 10.,
                290.,
                40.,
                data.error.as_deref().unwrap_or("Проверить версии не удалось."),
            );
        }
        let parent = self.clip_start();
        let mut top = 0.;
        let inner = if data.versions.len() > 5 { 297. } else { 307. };
        for (i, r) in data.versions.iter().enumerate() {
            if i > 0 {
                self.line(10., top - 1., inner - 20.)
            }
            let hit_key = format!("update-choose-{i}");
            self.mark_ink(&hit_key);
            if state.selected == Some(i) {
                self.glyph(10., top + 12., 18., "Check", FG, 1.);
            }
            let installed = data.installed.as_ref() == Some(&r.version);
            let badge = if installed {
                "Установлена"
            } else if data.latest.as_ref() == Some(r) {
                "Последняя"
            } else if r.bundled() {
                "Встроенная"
            } else {
                ""
            };
            // WPF prints the date in the same line as the release number.
            let date = release_caption(&r.date, r.bundled());
            self.add_text(
                rect(40., top + 10., inner - 138., 22.)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(14.5))
                            .line_height(px(19.3))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(self.color(FG)))
                            .child(r.version.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(16.7))
                            .text_color(rgb(self.color(TEXT)))
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(date),
                    ),
            );
            self.right(
                inner - 100.,
                top + 12.,
                90.,
                badge,
                12.,
                if installed { GREEN } else { TEXT },
                true,
            );
            self.hit_round(0., top, inner, 42., 10., hit_key);
            top += 43.;
        }
        if data.versions.is_empty() {
            self.sub(12., 12., 290., "Нет доступных версий")
        }
        self.clip_end(
            parent,
            22.,
            list,
            307.,
            height,
            (top - 1.).max(0.),
            "release-choices",
        );
        self.line(32., list + height + 4., 287.);
        if older {
            let (background, stroke) = if self.ui.flag("light") {
                (0xfff5dc, 0xf2da89)
            } else {
                (0x302a1b, 0x64501e)
            };
            self.surface(30., warn, 291., 70., 16., background, 1., stroke);
            self.glyph(40., warn + 12., 16., "TriangleAlert", 0xeab308, 1.);
            let message = if k == Package::Tg {
                "После установки старой версии TgWsProxy ваш Telegram может перестать подключаться."
            } else {
                "Это не последняя версия: напоминать об обновлении не буду, пока не нажмёте «Обновить»."
            };
            self.add_text(
                rect(65., warn + 10., 245., 52.)
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgb(self.color(FG)))
                    .overflow_hidden()
                    .child(message),
            );
        }
        let version = selected.map(|r| r.version.as_str()).unwrap_or("");
        let width = if version.is_empty() {
            112.
        } else if version.len() > 7 {
            163.
        } else {
            128.
        };
        let caption = if version.is_empty() || version.len() > 11 {
            "Установить".to_owned()
        } else {
            format!("Установить {version}")
        };
        if selected.is_none() || current || self.ui.scene.backups.busy {
            self.add(
                rect(34., controls, width, 28.)
                    .rounded(px(14.))
                    .bg(self.ink(TEXT, 0.2)),
            );
            self.center(
                34.,
                controls + 5.,
                width,
                caption,
                12.5,
                TEXT,
                FontWeight::SEMIBOLD,
            );
        } else {
            self.solid(34., controls, width, 28., &caption, "update-selected");
        }
        self.outline(42. + width, controls, 96., 28., "Закрыть", "update-close");
        let mut end = bottom + 10.;
        if current && !self.ui.scene.backups.busy {
            self.outline(
                17.,
                end,
                317.,
                31.,
                &format!("Переустановить {version}"),
                "update-reinstall",
            );
            end += 39.;
        }
        if selected.is_some() {
            self.outline(
                17.,
                end,
                317.,
                31.,
                "Что нового в этой версии",
                "update-version-notes",
            );
            end += 39.;
        }
        if data.pinned {
            self.outline(
                17.,
                end,
                317.,
                31.,
                "Снять закрепление",
                &format!("update-unpin-{}", k as usize),
            );
            end += 39.;
        }
        end + 5.
    }
    fn version_rows(&mut self) -> f32 {
        let u = self.ui;
        let state = &u.scene.updates;
        let gutter = if state.picker.is_some() { 10. } else { 0. };
        self.action_heading(Face::new(25., 5., 170., 27.), "КОМПОНЕНТЫ", 11.5);
        if !state.checking && state.checked && state.stop.is_none() {
            self.outline(209. - gutter, 5., 135., 27., "Обновить…", "update-batch");
        }
        self.card(17., 36., 327. - gutter, 261.);
        let pending = state.checking || !state.checked;
        for k in KINDS {
            let i = k as usize;
            let data = &state.data[i];
            let y = 41. + 63. * i as f32;
            let active = matches!(k, Package::Z1 | Package::Z2)
                && (k == Package::Z2) == (u.conf["zapretGeneration"] == 2);
            if i > 0 {
                self.line(32., y - 1., 297. - gutter)
            }
            if k == Package::Tg {
                self.art_at(31., y + 20., 22., 22., "TelegramLogoIcon", 1.);
            } else {
                let glyph = match k {
                    Package::Z1 => "History",
                    Package::Z2 => "Layers",
                    _ if pending => "Info",
                    _ if data.error.is_some() => "CircleAlert",
                    _ if data.available() => "Download",
                    _ if data.latest.is_none() => "Info",
                    _ => "CircleCheck",
                };
                self.icon(31., y + 20., 22., glyph)
            }
            self.label(66., y + 11., 135., k.name(), 14.5, FG, true);
            if active {
                self.glyph(
                    if k == Package::Z2 { 129. } else { 127. },
                    y + 10.,
                    21.,
                    "CircleCheck",
                    FG,
                    1.,
                );
            }
            let ver = data.installed.as_deref().unwrap_or("");
            let (msg, color, detail) = if pending {
                ("Проверяю…", TEXT, ver)
            } else if data.installed.is_none() {
                ("Не установлен", TEXT, "")
            } else if let Some(error) = &data.error {
                let reason = if error.contains("HTTP 429") { "Лимит API" }
                    else if error.contains("HTTP 403") { "Доступ закрыт" }
                    else if error.contains("TLS") { "Ошибка TLS" }
                    else if error.contains("DNS") { "Ошибка DNS" }
                    else if error.contains("ожидания") { "Тайм-аут" }
                    else if error.contains("пакет") { "Нет пакета" }
                    else { "Сбой проверки" };
                (
                    reason,
                    if u.flag("light") { 0x885601 } else { 0xeab308 },
                    ver,
                )
            } else if data.available() {
                (
                    "Есть обновление",
                    if u.flag("light") { 0xa6430b } else { 0xfb923c },
                    "",
                )
            } else if data.pinned {
                ("Версия закреплена", TEXT, "")
            } else if k == Package::App && data.latest.is_none() {
                ("Rust", TEXT, ver)
            } else {
                ("Актуально", GREEN, ver)
            };
            self.panel(66., y + 39., 6., 6., 3., color);
            // Details on hover retain both numbers and the pin state, including
            // rows where the WPF layout only fits the short update label.
            let has_pair = k == Package::App
                && data.available()
                && !pending
                && data.error.is_none()
                && data.installed.is_some();
            let subtitle = if has_pair {
                format!("{ver} → {}", data.latest.as_ref().unwrap().version)
            } else if !detail.is_empty() {
                format!("  ·  {detail}")
            } else {
                String::new()
            };
            let retry_proxy = k == Package::Tg && data.error.is_some();
            let inline=k==Package::App && state.inline_app.is_some() && state.staged.is_none();
            let room = if inline {115.} else if k == Package::App && state.staged.is_some() {
                129.
            } else if (data.available() && k != Package::App) || retry_proxy {
                116.
            } else {
                150.
            } - gutter;
            if has_pair {
                self.label(78., y + 33., room, subtitle, 12.5, color, false);
            } else {
                self.add_text(
                    rect(78., y + 33., room, 19.)
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.5))
                                .line_height(px(17.))
                                .text_color(rgb(self.color(color)))
                                .child(msg),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(17.))
                                .text_color(rgb(self.color(TEXT)))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(subtitle),
                        ),
                );
            }
            if !pending {
                let mut summary = if ver.is_empty() {
                    "Не установлен".to_owned()
                } else {
                    format!("Установлена версия {ver}.")
                };
                if let Some(latest) = &data.latest {
                    summary.push_str(&format!(" Последняя версия {}.", latest.version));
                } else if let Some(why) = &data.error {
                    summary.push_str(&format!(" {why}"));
                }
                if let Some(note) = &data.source_note {
                    summary.push_str(&format!(" {note}"));
                }
                if data.pinned {
                    summary.push_str(
                        " Версия закреплена. Для обновления выберите «Обновить» вручную.",
                    );
                }
                self.actions.subject((k.name(), summary.as_str()));
                let message = SharedString::from(summary);
                let light = u.flag("light");
                let face = u.scene.text_face;
                let details = ElementId::NamedInteger(
                    "component-hint".into(), self.actions.next(k.name()),
                );
                self.add(Hint::attach(
                    rect(31., y + 5., room + 47., 52.).id(details),
                    Some(k.name()),
                    message,
                    face,
                    light,
                    self.quiet_glass(),
                ));
            }
            if state.stop.is_some() || pending {
                continue;
            }
            if inline {
                self.solid(196.-gutter,y+17.,107.,28.,"Подтвердить","update-app-confirm");
                self.icon_action(Face::new(305.-gutter,y+14.,33.,34.),16.,"X","update-app-cancel");
            } else if k == Package::App && state.staged.is_some() {
                self.solid(
                    212. - gutter,
                    y + 17.,
                    121.,
                    28.,
                    "Перезапустить",
                    "update-restart",
                )
            } else if data.available() || retry_proxy {
                if retry_proxy {
                    self.outline(198. - gutter, y + 17., 95., 28., "Повторить", "updates");
                } else {
                    let primary = if data.installed.is_none() {
                        "Установить"
                    } else {
                        "Обновить"
                    };
                    self.solid(
                        if i == 0 { 232. - gutter } else { 198. - gutter },
                        y + 17.,
                        if i == 0 { 97. } else { 95. },
                        28.,
                        primary,
                        &format!("update-latest-{i}"),
                    );
                }
                if i != 0 {
                    self.icon_action(
                        Face::new(294. - gutter, y + 10., 41., 42.),
                        17.,
                        "Ellipsis",
                        format!("update-versions-{i}"),
                    );
                }
            } else if k == Package::App {
                self.outline(
                    233. - gutter,
                    y + 17.,
                    96.,
                    28.,
                    if data.error.is_some() {
                        "Повторить"
                    } else {
                        "Проверить"
                    },
                    "updates",
                );
            } else {
                self.outline(
                    233. - gutter,
                    y + 17.,
                    96.,
                    28.,
                    "Версии",
                    &format!("update-versions-{i}"),
                );
            }
        }
        self.actions.clear_subject();
        let mut y = 313.;
        if let Some(k) = state.picker {
            y = self.version_choices(k, y);
        }
        let app_error = state.data[0].error.is_some();
        if state.inline_app.is_some(){
            self.body(23.,y,309.,46.,"После установки Nespamfix перезапустится и восстановит работающие компоненты.");
            y+=52.;
        }
        if (state.data[0].available() || app_error) && state.stop.is_none() && !state.failed {
            if app_error {
                self.outline(17., y, 327., 32., "Релизы на GitHub", "update-releases");
            } else {
                self.outline(17., y, 327., 32., "Что нового в Nespamfix", "update-notes");
            }
            y += 42.;
        }
        if state.stop.is_some() {
            let cancellable = !state.applying
                && state
                    .stop
                    .as_ref()
                    .is_some_and(|s| !s.load(Ordering::Acquire));
            if cancellable {
                self.outline(239., y, 99., 28., "Отмена", "update-cancel");
            }
            if let Some(value) = state.download {
                self.strong(25., y + 5., 205., state.note.clone(), 13., FG);
                self.add(
                    rect(25., y + 37., 312., 6.)
                        .rounded(px(3.))
                        .bg(self.ink(LINE, 1.)),
                );
                let fill = 312. * value.bytes as f32 / value.total.max(1) as f32;
                if fill > 0. {
                    self.add(
                        rect(25., y + 37., fill, 6.)
                            .rounded(px(3.))
                            .bg(self.ink(GREEN, 1.)),
                    );
                }
                let amount = format!(
                    "{:.1} из {:.1} МБ",
                    value.bytes as f64 / 1048576.,
                    value.total as f64 / 1048576.
                );
                self.label(25., y + 50., 188., amount, 12., TEXT, false);
                self.right(
                    214.,
                    y + 50.,
                    123.,
                    format!("{:.1} МБ/с", value.speed),
                    12.,
                    TEXT,
                    false,
                );
                y += 82.;
            } else {
                self.body(
                    25.,
                    y,
                    if cancellable { 199. } else { 308. },
                    48.,
                    state.note.clone(),
                );
                y += 57.;
            }
        } else if !state.note.is_empty() {
            if state.failed {
                self.label(25., y, 308., "Установка не завершена", 12.5, 0xe9a64a, true);
                y += 21.;
            }
            self.body(25., y, 308., 56., state.note.clone());
            y += 58.;
            if state.failed && !state.checking {
                self.outline(17., y, 168., 32., "Повторить проверку", "updates");
                self.outline(193., y, 151., 32., "Релизы на GitHub", "update-releases");
                y += 43.;
            }
        } else if !state.checking && state.data.iter().any(|d| d.error.is_some()) {
            self.body(23., y + 1., 173., 42., "Подробности в журнале.");
            self.outline(204., y, 140., 32., "Проверить снова", "updates");
            y += 51.;
        }
        y
    }
}

impl Ui {
    fn startup_check(&mut self) {
        if self.read_only_settings
            || !self.flag("checkAppUpdates")
            || self.scene.updates.checking
            || self.scene.updates.stop.is_some()
        {
            return;
        }
        self.scene.updates.startup_scan = true;
        self.log("Проверяю обновления Nespamfix и компонентов…");
        self.scan_versions()
    }
    fn show_app_offer(&self) -> bool {
        let s = &self.scene.updates;
        s.offer.is_some()
            && self.page == Page::Home
            && self.side == Side::Off
            && !self.scene.mod_dialog.visible
            && !self.scene.transfer.visible
            && !self.scene.backups.busy
            && !self.scene.core.changing
            && !self.busy
            && !self.recovering
            && !self.extra.working
            && !self.tg_busy
            && self.scene.servers.trial.cancel.is_none()
            && self.scene.flow.start.is_none()
            && self.scene.flow.pending.is_none()
            && self.scene.flow.stopping.is_none()
            && self.scene.stop_after_disconnect.is_none()
            && !self.scene.flow.external
            && self.scene.flow.menu.is_none()
            && self.scene.flow.steps.is_empty()
            && s.staged.is_none()
            && !s.checking
            && s.stop.is_none()
    }
    fn offer_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.scene.updates.offer.as_ref() else {
            return;
        };
        match k {
            "offer-min" | "min" => w.minimize_window(),
            "offer-notes" => cx.open_url(&release.notes_url()),
            "offer-later" | "close" | "exit" => {
                self.scene.updates.offer = None;
            }
            "offer-install" | "offer-versions" => {
                let Some(release) = self.scene.updates.offer.take() else {
                    return;
                };
                if self.scene.updates.data[Package::App as usize]
                    .latest
                    .as_ref()
                    != Some(&release)
                {
                    return;
                }
                self.close_version_picker();
                self.scene.updates.batch = None;
                self.scene.backups.preview = None;
                self.scene.backups.note.clear();
                self.show(Side::Tool(Tool::Versions));
                self.scene
                    .scroll("sideTool(Versions)")
                    .set_offset(point(px(0.), px(0.)));
                self.load_history();
                if k == "offer-install" {
                    self.scene.updates.restart = Default::default();
                    self.scene.updates.request = Some(updates::Job {
                        release,
                        pin: false,
                    });
                    self.update_click("install-confirm", cx);
                }
            }
            _ => {}
        }
    }
}
impl Board<'_, '_, '_> {
    fn app_offer(&mut self) {
        if !self.ui.show_app_offer() {
            return;
        }
        let Some(r) = &self.ui.scene.updates.offer else {
            return;
        };
        let x = (self.width - 440.) / 2.;
        let y = (self.height - 306.) / 2.;
        self.add(
            rect(0., 0., self.width, self.height)
                .bg(rgba(0x000000a6))
                .id("app-update-offer")
                .occlude(),
        );
        self.surface(x, y, 440., 306., 9., BG, 1., LINE);
        self.strong(x + 24., y + 14., 106., "Nespamfix", 19., FG);
        self.label(x + 129., y + 22., 185., "обновление", 12.5, TEXT, false);
        for (i, key, icon) in [(0, "offer-min", "Minus"), (1, "offer-later", "X")] {
            let at = x + 366. + 28. * i as f32;
            self.mark_ink(key);
            self.icon(at + 5., y + 18., 18., icon);
            self.hit_round(at, y + 10., 28., 34., 12., key);
        }
        self.line(x + 1., y + 54., 438.);
        for pad in [4., 8., 12., 16., 20.] {
            self.add(
                rect(x + 25. - pad, y + 79. - pad, 52. + 2. * pad, 52. + 2. * pad)
                    .rounded(px(16. + pad))
                    .bg(self.ink(GREEN, 0.012)),
            );
        }
        self.add(
            rect(x + 25., y + 79., 52., 52.)
                .rounded(px(16.))
                .bg(self.ink(GREEN, 0.12))
                .border_1()
                .border_color(self.ink(GREEN, 0.25)),
        );
        self.center(x + 25., y + 85., 52., "↓", 26., GREEN, FontWeight::SEMIBOLD);
        self.add(
            rect(x + 42.5, y + 115., 17., 2.)
                .rounded(px(1.))
                .bg(self.ink(GREEN, 1.)),
        );
        self.strong(x + 93., y + 81., 323., "Доступна новая версия", 16.5, FG);
        self.label(
            x + 93.,
            y + 109.,
            320.,
            "Nespamfix проверит архив и перезапустится.",
            12.7,
            TEXT,
            false,
        );
        self.label(
            x + 93.,
            y + 127.,
            320.,
            "Включённые компоненты возобновят работу.",
            12.7,
            TEXT,
            false,
        );
        self.surface(x + 25., y + 164., 390., 69., 16., CARD, 1., LINE);
        for (offset, title, version, color) in [
            (33., "СЕЙЧАС", updates::VERSION, TEXT),
            (237., "НОВАЯ", r.version.as_str(), GREEN),
        ] {
            self.center(
                x + offset,
                y + 177.,
                169.,
                title,
                10.,
                color,
                FontWeight::SEMIBOLD,
            );
            self.center(
                x + offset,
                y + 194.,
                169.,
                version.to_owned(),
                19.,
                color,
                FontWeight::SEMIBOLD,
            );
        }
        self.center(
            x + 205.,
            y + 190.,
            30.,
            "→",
            19.,
            GREEN,
            FontWeight::SEMIBOLD,
        );
        self.hit_round(x + 25., y + 164., 390., 69., 16., "offer-versions");
        self.mark_ink("offer-notes");
        self.strong(x + 31., y + 261., 74., "Что нового", 12.5, TEXT);
        self.icon(x + 105., y + 263., 13., "ExternalLink");
        self.hit_round(x + 23., y + 256., 105., 28., 12., "offer-notes");
        self.solid(x + 200., y + 256., 111., 28., "Обновить", "offer-install");
        self.outline(x + 319., y + 256., 96., 28., "Не сейчас", "offer-later");
    }
}
