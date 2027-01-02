// Read-only conflict advice. An observed process is never treated as a
// component owned by this GUI. Only an explicit acknowledgement is saved.
const SERVICE_WARNING: u32 = 0xe6a43d;
#[derive(Default)]
struct ConflictUi {
    labels: Vec<&'static str>,
    dismissed: bool,
    initial: bool,
}
impl Ui {
    fn observe_services(&mut self, state: (bool, bool, bool), nearby: diagnostics::Nearby) {
        self.status = state;
        if self.extra.working || self.tg_busy
            || (crate::classic::was_running().0 && self.extra.boot.is_none())
        {
            return;
        }
        let labels = nearby.warning(state, self.extra.active_pid, self.tg_owned);
        let x = &mut self.extra.conflict;
        if x.initial && labels == x.labels {
            return;
        }
        let signature = labels.join(" · ");
        x.dismissed =
            !x.initial && self.conf["acknowledgedConflicts"].as_str() == Some(signature.as_str());
        x.initial = true;
        x.labels = labels;
        if !x.labels.is_empty() {
            self.logs.push(format!(
                "{}  Возможный конфликт · {signature}",
                desktop::local_clock()
            ));
            if self.logs.len() > crate::journal::LIMIT {
                self.logs.remove(0);
            }
            let _ = crate::journal::save(&store::root(), &self.logs);
        }
    }
    fn outside_z(&self) -> bool {
        self.extra.active.is_none()
            && (self.extra.boot.is_some() || !crate::classic::was_running().0)
            && !self.extra.working
            && (self.status.1 || self.extra.conflict.labels.contains(&"Другая копия Zapret"))
    }
    fn outside_tg(&self) -> bool {
        self.status.2 && !self.tg_owned && !self.tg_busy
    }
    fn acknowledge(&mut self, disable: bool) {
        self.conf["acknowledgedConflicts"] = json!(self.extra.conflict.labels.join(" · "));
        if disable {
            self.conf["showConflictWarning"] = false.into();
        }
        self.extra.conflict.dismissed = true;
        self.save();
        if self.side == Side::Tool(Tool::Conflicts) {
            self.show(Side::Off);
        }
    }
    fn switch_label(&self, which: &str) -> (&'static str, u32, bool) {
        let (on, busy, foreign, enabled) = match which {
            "zapret" => (
                self.extra.active.is_some(),
                self.extra.working,
                self.outside_z(),
                self.flag("enableZapret"),
            ),
            "tg" => (
                self.tg_owned,
                self.tg_busy,
                self.outside_tg(),
                self.flag("enableTgWsProxy"),
            ),
            _ => (self.vpn_active, self.busy, false, self.flag("enableVpn")),
        };
        if which == "vpn" && self.recovering {
            return ("Восстановление…", SERVICE_WARNING, true);
        }
        if busy {
            let text = if which == "zapret" {
                self.extra.transition
            } else if on {
                "Отключение…"
            } else {
                "Подключение…"
            };
            (text, SERVICE_WARNING, true)
        } else if foreign {
            ("Другая установка", SERVICE_WARNING, false)
        } else if on {
            ("Работает", GREEN, false)
        } else if which == "vpn" && self.guard == Some(true) {
            ("Блокировка", SERVICE_WARNING, false)
        } else if !enabled {
            ("Отключён в настройках", TEXT, false)
        } else {
            ("Выключен", TEXT, false)
        }
    }
}
impl Board<'_, '_, '_> {
    fn conflict_visible(&self) -> bool {
        let u = self.ui;
        let c = &u.extra.conflict;
        !c.labels.is_empty()
            && !c.dismissed
            && u.flag("showConflictWarning")
            && u.page == Page::Home
            && u.side == Side::Off
            && u.scene.visible_side == Side::Off
            && !u.scene.log_slide.present()
            && !u.placing
            && u.scene.flow.start.is_none()
    }
    fn conflict_notice(&mut self) {
        if !self.conflict_visible() {
            return;
        }
        let u = self.ui;
        let c = &u.extra.conflict;
        let text = if c.labels.len() == 1 {
            c.labels[0].to_owned()
        } else {
            format!("Конфликты · {}", c.labels.len())
        };
        let (x, y) = conflict_origin();
        self.floating_glass(x, y, crate::ui_text::NOTICE_WIDTH, 42., "notice", 16.);
        self.mark_ink("conflicts");
        self.icon(x + 14., y + 12., 18., "CircleAlert");
        self.strong(x + 41., y + 11., 171., text, 13., 0xe9a64a);
        self.icon(x + 217., y + 14., 14., "ChevronRight");
        self.hit_round(x, y, 239., 42., 16., "conflicts");
        let close = Face::new(x + 239., y, 43., 42.);
        self.mark_ink("ack-conflicts");
        self.face_glyph(close, 14., "X", TEXT, 1.);
        self.hit_face(close, close, 16., "ack-conflicts");
    }
    fn conflict_panel(&mut self) -> f32 {
        let u = self.ui;
        self.section(24., 17., "ПРОГРАММЫ И СЛУЖБЫ");
        let labels = &u.extra.conflict.labels;
        let mut y = 45.;
        if labels.is_empty() {
            self.body(
                24.,
                y,
                300.,
                65.,
                "Других программ, которые могут влиять на соединение, сейчас не видно.",
            );
            y += 82.;
        } else {
            self.card(17., y, 317., 20. + 32. * labels.len() as f32);
            y += 10.;
            for entry in labels {
                self.panel(31., y + 13., 6., 6., 3., 0xe9a64a);
                self.label(47., y + 6., 270., *entry, 13.5, FG, true);
                y += 32.;
            }
            y += 27.;
            self.paragraph(24.,y,301.,128.,"Эти программы тоже могут менять сетевые подключения. Если сайты не открываются, проверьте, какой клиент управляет трафиком. Nespamfix оставит другие программы и службы включёнными.");
            y += 123.;
        }
        if u.outside_z() {
            self.button(16., y, 318., "Проверить службу Zapret", "repair-z");
            y += 44.;
        }
        self.button(16., y, 318., "Понятно", "ack-conflicts");
        y += 44.;
        self.button(16., y, 318., "Больше не показывать", "quiet-conflicts");
        y + 62.
    }
}
