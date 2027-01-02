// The service drawer, map shortcuts and tray share one command path.
const POWER_ROWS: [&str; 8] = [
    "launch-group",
    "restart",
    "toggle-z",
    "restart-z",
    "runtg",
    "restart-tg",
    "strategies",
    "scenario",
];

impl Ui {
    fn group_locked(&self) -> bool {
        let f = &self.scene.flow;
        self.tray_modal()
            || self.extra.service.migrating
            || self.busy
            || self.tg_busy
            || self.extra.working
            || self.recovering
            || self.extra.dns.pending
            || self.scene.core.changing
            || self.scene.servers.trial.cancel.is_some()
            || f.request.is_some() || f.start.is_some()
            || f.stopping.is_some()
            || !f.steps.is_empty()
            || f.pending.is_some()
            || f.external
            || self.scene.stop_after_disconnect.is_some()
    }
    fn service_action_enabled(&self, k: &str) -> bool {
        if self.group_locked() {
            return false;
        }
        let ids = self.service_ids();
        let enabled = self.enabled_services();
        match k {
            "launch-group" => matches!(self.power_action(),scenario::MainAction::Connect(_)),
            "restart" => enabled.any(),
            "toggle-z" => ids.zap.is_some() || enabled.zap,
            "restart-z" => ids.zap.is_some(),
            "runtg" => ids.tg.is_some() || enabled.tg,
            "restart-tg" => ids.tg.is_some(),
            "strategies" => enabled.zap || ids.zap.is_some(),
            "scenario" => true,
            _ => false,
        }
    }
    fn service_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.scene.flow.menu = None;
        if !self.service_action_enabled(k) {
            return;
        }
        match k {
            "launch-group" => self.begin_home(false),
            "restart" => {
                if self.side == Side::Services {
                    self.go(Page::Home);
                }
                self.group_command(k == "restart")
            }
            "restart-z" => {
                if let Some(pid) = self.service_ids().zap {
                    self.zap_job(ZJob::Tray(pid, true))
                }
            }
            "restart-tg" => {
                if let Some(pid) = self.service_ids().tg {
                    self.tg_busy = self.commands.send(Cmd::TrayTelegram(pid, true)).is_ok();
                    if !self.tg_busy {
                        self.log("TgWsProxy недоступен")
                    }
                }
            }
            "toggle-z" | "runtg" | "strategies" | "scenario" => self.click(k, w, cx),
            _ => {}
        }
    }
    fn can_show_power_menu(&self) -> bool {
        (self.side == Side::Services || self.page == Page::Home && self.side == Side::Off)
            && self.scene.visible_side == self.side
            && !self.scene.log_slide.present()
            && !self.placing
            && !self.tray_modal()
            && !self.scene.transfer.visible
            && !self.scene.mod_dialog.visible
    }
    fn open_service_menu(&mut self, window: &Window) {
        let width = f32::from(window.viewport_size().width);
        let x = if self.side == Side::Services {
            width - 331.
        } else {
            width - 390.
        };
        self.show_power_menu(x, 54.);
    }
    fn show_power_menu(&mut self, x: f32, y: f32) {
        if !self.can_show_power_menu() {
            return;
        }
        self.scene.flow.menu = Some((x, y));
        self.scene.flow.menu_focus = scenario::MenuFocus::None;
    }
    fn focus_service_action(&mut self, forward: bool) {
        self.scene.flow.menu_focus = self.scene.flow.menu_focus.step(
            forward,
            POWER_ROWS.len(),
            |i| self.service_action_enabled(POWER_ROWS[i]),
        );
    }
    fn power_menu_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        if self.scene.flow.menu.is_none() {
            if (key.key == "f10" && key.modifiers.shift || key.key == "contextmenu")
                && self.can_show_power_menu()
            {
                self.open_service_menu(w);
                self.focus_service_action(true);
                return true;
            }
            return false;
        }
        match key.key.as_str() {
            "escape" => self.scene.flow.menu = None,
            "enter" | "space" => {
                if let Some(idx) = self.scene.flow.menu_focus.index() {
                    self.service_action(POWER_ROWS[idx], w, cx)
                }
            }
            "up" | "down" | "tab" | "right" | "left" => {
                let forward = matches!(key.key.as_str(), "right" | "down")
                    || key.key == "tab" && !key.modifiers.shift;
                self.focus_service_action(forward);
            }
            _ => {}
        }
        true
    }
}
impl Board<'_, '_, '_> {
    fn power_menu(&mut self) {
        let u = self.ui;
        let Some(p) = u.scene.flow.menu else { return };
        let (x, y) = scenario::menu_origin(p, (self.width, self.height));
        self.add(
            rect(0., 0., self.width, self.height)
                .id("power-scrim")
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    self.cx.listener(|v, _, _, cx| {
                        v.scene.flow.menu = None;
                        cx.stop_propagation();
                        cx.notify()
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    self.cx.listener(|v, _, _, cx| {
                        v.scene.flow.menu = None;
                        cx.stop_propagation();
                        cx.notify()
                    }),
                ),
        );
        self.add(
            rect(x, y, 276., 284.)
                .rounded(px(20.))
                .bg(rgb(self.color(BG)))
                .shadow_lg()
                .occlude(),
        );
        self.glass_plate(x, y, 276., 284., 20., true);
        let focused = u.scene.flow.menu_focus.index().map(|i| POWER_ROWS[i]);
        let ids = u.service_ids();
        let rows = [
            ("launch-group", "Запустить группу", "Power"),
            ("restart", "Перезапустить всё", "RotateCw"),
            (
                "toggle-z",
                if ids.zap.is_some() {
                    "Выключить Zapret"
                } else {
                    "Включить Zapret"
                },
                "Zap",
            ),
            (
                "runtg",
                if ids.tg.is_some() {
                    "Выключить TgWsProxy"
                } else {
                    "Включить TgWsProxy"
                },
                "Send",
            ),
            ("strategies", "Сменить стратегию…", "SlidersHorizontal"),
            ("scenario", "Сценарии…", "Settings"),
        ];
        for (i, (key, label, icon)) in rows.into_iter().enumerate() {
            let top = y + 9. + i as f32 * 41. + (i / 2) as f32 * 10.;
            if i == 2 || i == 4 {
                self.line(x + 14., top - 5., 248.)
            }
            let active = u.service_action_enabled(key);
            let restart = match key {
                "toggle-z" if ids.zap.is_some() => Some("restart-z"),
                "runtg" if ids.tg.is_some() => Some("restart-tg"),
                _ => None,
            };
            let width = if restart.is_some() { 218. } else { 260. };
            if focused == Some(key) && active {
                self.choice_plate(x + 8., top, width, 40., 14., true);
            }
            let hit_key = format!("service-action:{key}");
            self.mark_ink(&hit_key);
            self.icon(x + 17., top + 11., 18., icon);
            self.label(
                x + 44.,
                top + 10.,
                width - 39.,
                label,
                13.2,
                if !active {
                    GRAY
                } else if key == "stop" {
                    0xef4444
                } else {
                    FG
                },
                false,
            );
            if active {
                self.hit_round(x + 8., top, width, 40., 14., hit_key)
            }
            if let Some(extra) = restart {
                if active && focused == Some(extra) {
                    self.choice_plate(x + 228., top, 40., 40., 18., true)
                }
                let hit_key = format!("service-action:{extra}");
                self.mark_ink(&hit_key);
                self.icon(x + 239., top + 11., 18., "RotateCw");
                if u.service_action_enabled(extra) {
                    self.hit_round(x + 228., top, 40., 40., 18., hit_key)
                }
            }
        }
    }
}
