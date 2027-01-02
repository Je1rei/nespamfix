use crate::updates::xray;
struct CorePanel {
    installed: Option<String>,
    previous: Option<String>,
    latest: Option<xray::Package>,
    stop: Option<Arc<AtomicBool>>,
    changing: bool,
    note: String,
}
impl Default for CorePanel {
    fn default() -> Self {
        Self {
            installed: xray::version().ok(),
            previous: xray::previous_version(),
            latest: None,
            stop: None,
            changing: false,
            note: String::new(),
        }
    }
}
impl CorePanel {
    fn custom(&self) -> bool {
        self.installed.as_deref() != Some(versions::CORE_VERSION)
    }
    fn note_height(&self) -> f32 {
        match self.note.chars().count() {
            0 => 0.,
            1..=49 => 22.,
            50..=98 => 39.,
            _ => 56.,
        }
    }
    fn height(&self) -> f32 {
        160. + if self.custom() { 30. } else { 0. }
            + if self.previous.is_some() { 32. } else { 0. }
            + self.note_height()
    }
    fn available(&self) -> bool {
        self.latest.as_ref().is_some_and(|p| {
            self.installed
                .as_ref()
                .is_some_and(|s| updates::newer(&p.version, s))
        })
    }
}
enum CoreEvent {
    Check(Result<xray::Package, String>),
    Progress(String),
    Installed(Result<String, String>),
}
impl Ui {
    fn core_received(&mut self, ev: CoreEvent) {
        let s = &mut self.scene.core;
        match ev {
            CoreEvent::Progress(text) => {
                s.note = text;
                return;
            }
            CoreEvent::Check(res) => {
                s.installed = xray::version().ok();
                match res {
                    Ok(r) => {
                        let current = r.version.clone();
                        s.latest = Some(r);
                        s.note = if s.installed.is_none() {
                            "Верните встроенное ядро и проверьте снова".into()
                        } else if s.available() {
                            format!("Доступен Xray {current}")
                        } else {
                            "Обновлений для SOCKS5 нет".into()
                        };
                    }
                    Err(e) => {
                        s.latest = None;
                        s.note = e;
                    }
                }
            }
            CoreEvent::Installed(res) => {
                s.note = res.unwrap_or_else(|e| e);
                s.installed = xray::version().ok();
            }
        }
        s.previous = xray::previous_version();
        s.stop = None;
        s.changing = false;
        self.log(self.scene.core.note.clone());
        if self.side == Side::VpnPreferences {
            self.flash = None;
        }
    }
    fn core_action(&mut self, k: &str) {
        if let Some(flag) = &self.scene.core.stop {
            if k == "core-cancel" {
                flag.store(true, Ordering::Release);
                self.scene.core.note = "Останавливаю…".into();
            }
            return;
        }
        if self.vpn_active || self.busy || self.recovering {
            self.log("Проверка ядра доступна после отключения VPN.");
            return;
        }
        if k == "core-install" {
            if let Some(r) = &self.scene.core.latest {
                self.prompt(format!("Установить Xray {} для локального SOCKS5? Системный VPN и киллсвитч продолжат использовать ядро {} с исправлениями Nespamfix.",r.version,versions::CORE_VERSION),"core-accept")
            }
            return;
        }
        if k == "core-revert" {
            self.prompt(format!("Вернуть встроенное ядро {} для SOCKS5? Загруженные файлы останутся для повторной установки.",versions::CORE_VERSION),"core-return");
            return;
        }
        if k == "core-previous" {
            if let Some(v) = self.scene.core.previous.as_ref() {
                self.prompt(format!("Вернуть предыдущую версию Xray {v} для SOCKS5? Сначала проверим её файлы и локальный порт."),"core-previous-accept");
            }
            return;
        }
        let change = matches!(k, "core-accept" | "core-return" | "core-previous-accept");
        if !change && k != "check-xray" {
            return;
        }
        if change {
            self.scene.meter.cancel_background();
        }
        if change
            && (self.extra.report.is_some()
                || self.busy
                || self.validating
                || self.vpn_active
                || self.port.is_some()
                || self.recovering
                || self.scene.meter.busy()
                || self.scene.updates.stop.is_some()
                || self.scene.backups.busy)
        {
            self.log("Перед установкой завершите проверку, отключите VPN и SOCKS5.");
            return;
        }
        let panel = &mut self.scene.core;
        let release = panel.latest.clone();
        let revert = k == "core-return";
        let previous = if k == "core-previous-accept" {
            let Some(v) = panel.previous.clone() else {
                return;
            };
            Some(v)
        } else {
            None
        };
        if change && !revert && previous.is_none() && (release.is_none() || !panel.available()) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        panel.changing = change;
        panel.note = if change {
            "Проверяю пакет…"
        } else {
            "Проверяю GitHub…"
        }
        .into();
        panel.stop = Some(stop.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let send = |ev| {
                let _ = tx.send(Event::Extra(ExtraEvent::CoreUpdate(ev)));
            };
            if !change {
                send(CoreEvent::Check(xray::latest(&stop)));
                return;
            }
            let result = if let Some(version) = previous {
                xray::rollback_previous(&version, &stop)
            } else if revert {
                xray::rollback()
            } else {
                xray::install(&release.unwrap(), &stop, |s| send(CoreEvent::Progress(s)))
            };
            send(CoreEvent::Installed(result));
        });
    }
}
impl Board<'_, '_, '_> {
    fn disabled_core(&mut self, y: f32, label: &str) {
        self.add(
            rect(272., y, 168., 28.)
                .rounded(px(14.))
                .border_1()
                .border_color(rgb(self.color(LINE))),
        );
        self.center(
            273.,
            y + 5.,
            166.,
            label.to_owned(),
            12.5,
            GRAY,
            FontWeight::SEMIBOLD,
        );
    }
    fn core_row(&mut self) -> f32 {
        let state = &self.ui.scene.core;
        let label = match &state.installed {
            Some(v) => format!("SOCKS5 · {v}"),
            None => "SOCKS5 · нужна проверка".into(),
        };
        self.label(31., 490., 217., "Ядро Xray", 13., FG, true);
        self.sub(31., 510., 238., label);
        if state.stop.is_some() {
            self.outline(272., 493., 168., 28., "Отменить", "core-cancel");
        } else if self.ui.vpn_active || self.ui.busy || self.ui.recovering {
            self.disabled_core(493., "Проверить обновления");
        } else if state.available() {
            self.solid(
                272.,
                493.,
                168.,
                28.,
                &format!("Установить {}", state.latest.as_ref().unwrap().version),
                "core-install",
            );
        } else {
            self.outline(272., 493., 168., 28., "Проверить обновления", "check-xray");
        }
        let mut y = 529.;
        if state.custom() {
            self.sub(
                31.,
                y + 1.,
                235.,
                format!("VPN · {} · Nespamfix", versions::CORE_VERSION),
            );
            if state.stop.is_none() {
                if self.ui.vpn_active || self.ui.busy || self.ui.recovering {
                    self.disabled_core(y - 3., "Вернуть встроенное");
                } else {
                    self.outline(272., y - 3., 168., 27., "Вернуть встроенное", "core-revert");
                }
            }
            y += 30.;
        }
        if let Some(v) = &state.previous {
            self.sub(31., y + 1., 235., format!("Предыдущая · {v}"));
            if state.stop.is_none() {
                if self.ui.vpn_active || self.ui.busy || self.ui.recovering {
                    self.disabled_core(y - 3., "Вернуть предыдущую");
                } else {
                    self.outline(
                        272.,
                        y - 3.,
                        168.,
                        27.,
                        "Вернуть предыдущую",
                        "core-previous",
                    );
                }
            }
            y += 32.;
        }
        if !state.note.is_empty() {
            self.body(31., y, 408., state.note_height(), state.note.clone());
        }
        375. + state.height() + 10.
    }
}
