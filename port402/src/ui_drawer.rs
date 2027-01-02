impl Side {
    fn dimensions(self) -> (f32, &'static str) {
        match self {
            Side::Tool(t) => (360., t.title()),
            Side::Settings(_) => (360., "Настройки"),
            Side::Services => (360., "Сервисы"),
            Side::Tg => (360., "TgWsProxy"),
            Side::Routing => (480., "Приложения"),
            Side::Review => (480., "Проверка приложений"),
            Side::Tunnel => (480., "Туннель"),
            Side::Rules => (480., "Правила маршрутизации"),
            Side::VpnPreferences => (480., "Настройки VPN"),
            Side::ServerTools => (360., "Подключение"),
            Side::Zapret => (360., "Zapret"),
            Side::Vpn => (360., "VPN"),
            _ => (360., "Nespamfix"),
        }
    }
}
impl Board<'_, '_, '_> {
    fn outline(&mut self, x: f32, y: f32, w: f32, h: f32, name: &str, k: &str) {
        self.action_glass(x, y, w, h, false, 1., k);
        self.button_caption(Face::new(x, y, w, h), name.to_owned(), 12.5, FG);
        self.hit_round(x, y, w, h, h / 2., k)
    }
    fn drawer(&mut self) {
        let u = self.ui;
        let side = u.scene.visible_side;
        if side == Side::Off {
            return;
        }
        let (width, title) = side.dimensions();
        let f = u.scene.openness();
        let left = self.width - width * f;
        let h = self.height;
        let alpha = if u.flag("light") { 68. } else { 123. };
        self.add(
            rect(0., 0., self.width, h)
                .bg(rgba(0x00091600 | ((alpha * f) as u32)))
                .id("scrim")
                .occlude()
                .on_click(self.cx.listener(|v, event, win, cx| {
                    if !Ui::accepts_click(event, win) {
                        return;
                    }
                    v.show(Side::Off);
                    cx.notify()
                })),
        );
        let old = self.clip_start();
        if let Side::Settings(group) = side {
            self.add(
                rect(-44., 92., 58., 240.)
                    .rounded(px(14.))
                    .bg(rgb(self.color(BG)))
                    .border_1()
                    .border_color(rgb(self.color(0x252525)))
                    .occlude(),
            );
            let mut selected = group;
            if u.search.is_empty() {
                let dy = -f32::from(u.scene.scroll("side-settings").offset().y);
                selected = u
                    .scene
                    .sections
                    .get()
                    .iter()
                    .rposition(|offset| *offset <= dy + 56.)
                    .unwrap_or(0);
            }
            self.actions.layer("settings-index");
            let axis = Face::new(99., -40., 226., 36.);
            let to = Face::new(99. + 38. * selected.min(5) as f32, axis.y, 36., axis.h);
            let mut cursor = self.choice_pose("settings-spine", axis, to);
            let at = cursor.face.x + cursor.face.w * 0.5;
            cursor.face = Face::new(cursor.face.y, cursor.face.x, cursor.face.h, cursor.face.w);
            self.draw_selection(cursor, false);
            self.panel(-43., at - 11., 2., 22., 1., GREEN);
            for (n, i) in [
                "Zap",
                "Power",
                "Palette",
                "LayoutPanel",
                "FolderOpen",
                "Info",
            ]
            .into_iter()
            .enumerate()
            {
                let cy = 117. + 38. * n as f32;
                let tab = Face::new(-41., cy - 18., 39., 36.);
                let key = format!("group{n}");
                self.actions.before_ink(&key, self.els.len());
                self.face_glyph(tab, 22., i, FG, 1.);
                let anchor = (self.actions.rail("settings-spine"), tab.y - axis.x, tab.h);
                self.action_region(tab, tab, 12., key, Some(anchor));
            }
            self.actions.layer(("drawer", side));
        }
        self.inspector(width, h);
        let parent = self.clip_start();
        let footer = match side {
            Side::Services => 48.,
            Side::Routing | Side::Tunnel | Side::Rules | Side::VpnPreferences => 50.,
            _ => 0.,
        };
        let full = match side {
            Side::Services => self.services(),
            Side::Settings(n) => self.settings(n),
            Side::Vpn => self.vpn(),
            Side::Routing => self.route_view(),
            Side::Review => self.review_view(),
            Side::VpnPreferences => self.vpn_preferences(),
            Side::Tunnel => self.tunnel_page(),
            Side::Rules => self.rules_panel(),
            Side::ServerTools => self.server_tools(),
            Side::Tool(t) => self.tools(t),
            Side::Zapret => self.zap_panel(),
            Side::Tg => self.tg_panel(),
            Side::Info => self.info_panel(),
            Side::Off => 0.,
        };
        let id = if matches!(side, Side::Settings(_)) {
            "side-settings".to_owned()
        } else {
            format!("side{side:?}")
        };
        self.clip_end(parent, 0., 54., width, h - 54. - footer, full, &id);
        let back = !matches!(
            side,
            Side::Services | Side::Settings(_) | Side::Tool(Tool::Welcome)
        );
        if back {
            let inset = matches!(
                side,
                Side::Tool(Tool::Dns | Tool::DnsCustom | Tool::DnsDetails | Tool::Versions)
            );
            let face = Face::new(if inset { 14. } else { 10. }, 10., 32., 32.);
            // Preserve the original pointer area and include the whole disc.
            let pick = Face::new(8., 6., if inset { 40. } else { 36. }, 41.);
            self.icon_button(face, pick, "ChevronLeft", 21., FG, if u.flag("light") { 0.82 } else { 0.96 }, "back");
        }
        self.strong(
            if matches!(
                side,
                Side::Tool(Tool::Dns | Tool::DnsCustom | Tool::DnsDetails | Tool::Versions)
            ) {
                57.
            } else if back {
                49.
            } else {
                22.
            },
            13.8,
            if side == Side::Services { 110. } else { width - 102. },
            title,
            19.,
            FG,
        );
        if side == Side::Vpn {
            self.toggle(100., 13.5, u.vpn_active && !u.recovering, "switchvpn");
            self.icon_action(Face::new(150., 6., 36., 41.), 23., "SettingsIcon", "vpnprefs");
        }
        self.icon_button(
            Face::new(width - 47., 10., 32., 32.),
            Face::new(width - 51., 6., 40., 41.),
            "X",
            22.,
            FG,
            if u.flag("light") { 0.80 } else { 0.94 },
            "close",
        );
        self.line(0., 53., width);
        if side == Side::Services {
            self.launch_controls();
            self.line(0., h - 48., width);
            self.sub(23., h - 32., 139., "Не запускается Zapret?");
            self.outline(166., h - 39., 167., 30., "Исправить службу", "repair-z");
        } else if footer > 0. {
            self.outline(width - 89., h - 41., 69., 28., "Готово", "back");
        }
        let children = std::mem::replace(&mut self.els, old);
        self.add(rect(left, 0., width, h).children(children));
    }
    fn launch_controls(&mut self) {
        let u = self.ui;
        let cancelling = u.scene.flow.start.is_some();
        let ready = if cancelling { u.can_cancel_home() } else { !u.group_locked() };
        let caption = if !ready {
            "Подождите…"
        } else if cancelling {
            "Отменить"
        } else {
            match u.power_action() {
                scenario::MainAction::Connect(_) => "Запустить",
                scenario::MainAction::Stop => "Остановить",
                scenario::MainAction::Vpn if u.vpn_active => "Отключить VPN",
                scenario::MainAction::Vpn => "Включить VPN",
                scenario::MainAction::Settings => "Настроить",
            }
        };
        let run = Face::new(139., 10., 123., 32.);
        if ready {
            // Cancel a pending press if the group changes during a refresh.
            self.actions.subject(("service-run", caption, u.service_ids().zap, u.service_ids().tg));
            self.outline(139., 10., 123., 32., caption, "service-run");
            self.actions.clear_subject();
        } else {
            self.recess(run.x, run.y, run.w, run.h, run.radius());
            self.button_caption(run, caption.to_owned(), 12.5, TEXT);
        }
        let menu = Face::new(270., 10., 32., 32.);
        if u.can_show_power_menu() {
            self.icon_button(menu, Face::new(266., 6., 40., 41.), "Ellipsis", 20., FG, 0.9, "service-menu");
        } else {
            self.recess(menu.x, menu.y, menu.w, menu.h, menu.radius());
            self.face_glyph(menu, 20., "Ellipsis", TEXT, 0.7);
        }
    }
    fn services(&mut self) -> f32 {
        let u = self.ui;
        let p = Plan::from_settings(&u.conf);
        self.section(25., 14., "КОМПОНЕНТЫ");
        self.card(17., 36., 317., 150.);
        self.card(17., 194., 317., 108.);
        for (cy, label, icon, on, action, toggle) in [
            (
                64.,
                "Zapret",
                "DiscordLogoIcon",
                u.extra.active.is_some(),
                "zapret",
                "toggle-z",
            ),
            (
                158.,
                "TgWsProxy",
                "TelegramLogoIcon",
                u.tg_owned,
                "tg",
                "runtg",
            ),
            (
                224.,
                "VPN",
                "Shield",
                u.vpn_active && !u.recovering,
                "vpn",
                "switchvpn",
            ),
        ] {
            if on {
                self.art_at(23., cy - 21., 306., 42., "sideGreen", 1.);
                self.panel(22., cy - 11., 2., 22., 1., GREEN);
            }
            self.mark_ink(action);
            if icon.ends_with("Icon") {
                self.art_at(32., cy - 10., 20., 20., icon, 1.)
            } else {
                self.icon(31., cy - 11., 22., icon);
            }
            self.title(66., cy - 19., 120., label);
            if action != "vpn" {
                let (package, x) = if action == "tg" {
                    (Package::Tg, 155.)
                } else if u.conf["zapretGeneration"] == 2 {
                    (Package::Z2, 127.)
                } else {
                    (Package::Z1, 127.)
                };
                let s = &u.scene.updates;
                let data = &s.data[package as usize];
                let version = data.installed.as_ref();
                if let Some(v) = version {
                    self.label(
                        x,
                        cy - 17.,
                        230. - x,
                        format!("v{v}"),
                        11.5,
                        if data.available() && !data.pinned {
                            0xfb923c
                        } else {
                            TEXT
                        },
                        false,
                    );
                }
            }
            let (desc, tint, busy) = u.switch_label(action);
            let external =
                (action == "zapret" && u.outside_z()) || (action == "tg" && u.outside_tg());
            self.panel(66., cy + 8., 6., 6., 3., tint);
            self.label(78., cy + 2., 164., desc, 12.5, tint, false);

            if busy {
                let phase = u.scene.started.elapsed().as_millis() % 1800;
                self.panel(66., cy + 21., 147., 2., 1., LINE);
                let left = if u.flag("reduceMotion") {
                    0.
                } else {
                    (phase.abs_diff(900) as f32) * 0.112
                };
                self.panel(66. + left, cy + 21., 45., 2., 1., tint);
            }
            if action == "vpn" {
                let tunnel = on && !p.relay();
                self.label(
                    110.,
                    cy - 17.,
                    31.,
                    "TUN",
                    11.8,
                    if tunnel { GREEN } else { TEXT },
                    false,
                );
                self.label(
                    141.,
                    cy - 17.,
                    86.,
                    "·  Kill Switch",
                    11.8,
                    if u.guard == Some(true) || on && p.guarded() {
                        GREEN
                    } else {
                        TEXT
                    },
                    false,
                );
            }
            self.hit_row(17., cy - 24., 317., 48., if label == "Zapret" {250.} else {217.}, action);
            if label != "Zapret" {
                let prefs = Face::new(234., cy - 19., 38., 38.);
                let (gx, gy) = prefs.icon(21.);
                let key = if action == "vpn" { "vpnprefs" } else { "tg-config" };
                self.mark_ink(key);
                self.settings_glyph(gx, gy, 21.);
                self.hit_face(prefs, prefs, 12., key);
            }
            if external {
                let alert = Face::new(269., cy - 22., 57., 44.);
                self.mark_ink("conflicts");
                self.face_glyph(alert, 22., "CircleAlert", TEXT, 1.);
                self.hit_face(alert, alert, 15., "conflicts");
            } else {
                self.toggle(
                    275.,
                    cy - 13.,
                    on,
                    if busy || desc == "Отключён в настройках" {
                        ""
                    } else {
                        toggle
                    },
                );
            }
        }
        for y in [87.5, 134.5, 249.5] {
            self.line(32., y, 287.);
        }
        for (cy, i, s, detail, k) in [
            (111., "Layers", "Стратегия", u.strategy_name(), "strategies"),
            (273., "Server", "Сервер", u.raw_server_name(), "vpn"),
        ] {
            self.icon(31., cy - 11., 22., i);
            self.title(66., cy - 10., 100., s);
            if k == "vpn" {
                self.server_label(151., cy - 8.5, 146., detail, 12.5, TEXT, false);
            } else {
                self.right(151., cy - 8.5, 146., detail, 12.5, TEXT, false);
            }
            self.icon(303., cy - 7., 14., "ChevronRight");
            self.hit(20., cy - 23., 310., 46., k)
        }
        self.section(25., 316., "ОБНОВЛЕНИЯ");
        let updates = &u.scene.updates;
        let active = if u.conf["zapretGeneration"] == 2 {
            Package::Z2
        } else {
            Package::Z1
        };
        let available = |kind: Package| {
            let row = &updates.data[kind as usize];
            row.available() && !row.pinned
        };
        let extra = if available(active) || available(Package::Tg) {
            46.
        } else {
            0.
        };
        self.card(17., 338., 317., 109. + extra);
        let (heading, icon, highlight) = if updates.checking {
            ("Проверяю обновления…", "RefreshCw", false)
        } else if available(Package::App) {
            ("Обновление Nespamfix", "Download", true)
        } else if updates.available_count() > 0 {
            ("Есть обновления", "Download", true)
        } else if updates.checked && updates.data.iter().any(|d| d.error.is_some()) {
            ("Не удалось проверить", "CircleAlert", false)
        } else if updates.checked && updates.data.iter().all(|d| !d.available()) {
            ("Всё обновлено", "Check", false)
        } else {
            ("Проверить обновления", "RefreshCw", false)
        };
        self.mark_ink("updates");
        self.glyph(
            31.,
            357.,
            22.,
            icon,
            if highlight { 0xfb923c } else { TEXT },
            1.,
        );
        self.title(66., 350., 245., heading);
        self.sub(66., 371., 230., updates.summary());
        self.hit_row(17., 340., 317., 56., 266., "updates");
        let enabled = !updates.checking && updates.stop.is_none() && updates.switch.is_none();
        let refresh = Face::new(285., 346., 43., 44.);
        if enabled { self.mark_ink("services-recheck"); }
        self.face_glyph(refresh, 16., "RotateCw", TEXT, if enabled { 1. } else { 0.42 });
        if enabled {
            self.hit_face(refresh, refresh, 12., "services-recheck");
        }
        if extra > 0. {
            let names = if available(active) && available(Package::Tg) {
                "Zapret и TgWsProxy"
            } else if available(active) {
                "Zapret"
            } else {
                "TgWsProxy"
            };
            self.title(32., 404., 178., names);
            self.solid(216., 399., 103., 30., "Обновить", "update-batch");
        }
        self.line(32., 395. + extra, 287.);
        self.section(25., 461. + extra, "НАСТРОЙКИ");
        self.card(17., 483. + extra, 317., 199.);
        for (cy, icon, label, key, detail) in [
            (419., "History", "Версии и откат", "versions", ""),
            (
                511.,
                "SlidersHorizontal",
                "Дополнительно",
                "advanced",
                "Фильтры и списки",
            ),
            (558., "Activity", "Связь с серверами", "srv-open", ""),
            (
                605.,
                "Globe",
                "DNS",
                "dns",
                if updates.dns.is_empty() {
                    "…"
                } else {
                    updates.dns.as_str()
                },
            ),
            (
                653.,
                "ListChecks",
                "Проверить все стратегии",
                "scan-z",
                "~10 минут",
            ),
        ] {
            let cy = cy + extra;
            if cy >= 550. + extra {
                self.line(32., cy - 24., 287.)
            }
            self.icon(31., cy - 11., 22., icon);
            self.title(
                66.,
                cy - 10.,
                if detail.is_empty() {
                    239.
                } else if key == "scan-z" {
                    191.
                } else {
                    128.
                },
                label,
            );
            let width = if key == "scan-z" {
                73.
            } else if key == "dns" {
                153.
            } else {
                109.
            };
            self.right(297. - width, cy - 8.5, width, detail, 12., TEXT, false);
            self.icon(303., cy - 7., 14., "ChevronRight");
            self.hit(20., cy - 23., 310., 46., key)
        }
        697. + extra
    }
}
