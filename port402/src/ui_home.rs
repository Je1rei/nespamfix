impl Ui {
    fn raw_server_name(&self) -> String {
        self.connected_vpn()
            .map(|s| &s.profile)
            .or_else(|| self.selected_server())
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "не выбран".into())
    }
    fn strategy_name(&self) -> String {
        let c = Choice::from(&self.conf);
        if c.custom.is_some()
            || self.conf[self.strategy_key()]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        {
            if c.custom.is_none() && c.name.starts_with("autogen_") && c.generated.is_none() {
                return "проверьте стратегию".into();
            }
            strategy_labels::Row::choice(&c).title(&self.conf, c.display_name())
        } else {
            "не выбрана".into()
        }
    }
    fn meter_path(&self) -> diagnostics::SpeedPath {
        if self.vpn_active {
            diagnostics::SpeedPath::Vpn
        } else if let Some(port) = self.port {
            diagnostics::SpeedPath::Socks(port)
        } else {
            diagnostics::SpeedPath::System
        }
    }

    fn poll_meter(&mut self) -> bool {
        self.scene.meter.economy(self.flag("reduceMotion"));
        if !self.scene.meter.due()
            || self.extra.desk.manual_speed
            || self.extra.desk.autostart
            || self.extra.desk.hide_on_start
            || self.read_only_settings
            || self.conf["configured"] != true
            || self.side == Side::Tool(Tool::Welcome)
            || self.tray.as_ref().is_some_and(|t| t.parked())
            || self.recovering
            || !self.vpn_active && self.guard != Some(false)
            || self.checking
            || self.validating
            || self.refreshing
            || self.scene.subscriptions.cancel.is_some()
        {
            return false;
        }
        let state = self.close_state();
        if state.changing || state.checking_servers || state.reviewing {
            return false;
        }
        self.start_meter(true)
    }

    fn refresh_meter(&mut self) {
        if self.recovering || self.guard == Some(true) && !self.vpn_active {
            self.log("Дождитесь восстановления VPN или снимите блокировку");
            return;
        }
        if !self.scene.meter.guard_checked || self.busy || self.scene.meter.busy() {
            self.log("Дождитесь окончания подключения или замера");
            return;
        }
        self.start_meter(false);
    }

    fn start_meter(&mut self, automatic: bool) -> bool {
        let path = self.meter_path();
        let Some(job) = self.scene.meter.begin(automatic, Instant::now()) else {
            return false;
        };
        if self.commands.send(Cmd::Speed(path, job, automatic)).is_ok() {
            if automatic {
                self.record(format!("Автозамер · {}", path.label()));
            } else {
                self.log(format!("Измеряю скорость и задержку · {}",path.label()));
            }
        } else {
            self.scene.meter.invalidate();
            self.log("Движок недоступен");
        }
        true
    }

    fn meter_latency(&self) -> Option<u128> {
        if self.recovering || self.guard == Some(true) && !self.vpn_active {
            return None;
        }
        // A server-list probe can be older or follow a different route.
        // Display only the latency sampled by this speed measurement.
        self.scene.meter.reading.latency
    }
}
impl Board<'_, '_, '_> {
    fn sleigh(&mut self, left: f32, top: f32, scale: f32, t: f32) {
        fn sample(t: f32, keys: &[(f32, f32)]) -> f32 {
            for pair in keys.windows(2) {
                let (t0, x) = pair[0];
                let (t1, y) = pair[1];
                if t <= t1 {
                    return x + (y - x) * ((t - t0) / (t1 - t0)).max(0.);
                }
            }
            keys.last().unwrap().1
        }
        let x = |t| {
            sample(
                t,
                &[
                    (0., -115.),
                    (16., 820.),
                    (18., 820.),
                    (34., -115.),
                    (42., -115.),
                ],
            )
        };
        let y = |t| {
            sample(
                t,
                &[
                    (0., 40.),
                    (4., 82.),
                    (8., 24.),
                    (12., 118.),
                    (16., 165.),
                    (18., 232.),
                    (22., 185.),
                    (26., 245.),
                    (30., 142.),
                    (34., 224.),
                    (42., 40.),
                ],
            )
        };
        let prev = self.clip_start();
        for (i, drop) in [4., 8., 12., 22., 26., 30.].into_iter().enumerate() {
            let age = t - drop;
            if !(-0.02..9.8).contains(&age) {
                continue;
            }
            let returning = i >= 3;
            let x0 = x(drop) + if returning { 96. } else { 10. };
            let y0 = y(drop) + 24.;
            let stop = (x0 + if returning { -18. } else { 18. }).clamp(12., 788.);
            let px = sample(age, &[(0., x0), (1.65, stop)]);
            let py = sample(
                age,
                &[(0., y0), (0.55, y0 + 8.), (1.65, (y0 + 52.).min(318.))],
            );
            let alpha = sample(age, &[(-0.02, 0.), (0., 1.), (9., 1.), (9.8, 0.)]);
            self.art_at(
                (px - 7.) * scale,
                (py - 9.) * scale,
                14. * scale,
                16. * scale,
                &format!("parcel{}", [0, 1, 2, 1, 0, 2][i]),
                alpha,
            )
        }
        self.art_at(
            (x(t) - 2.) * scale,
            (y(t) - 12.) * scale,
            112. * scale,
            50. * scale,
            if (17.0..35.0).contains(&t) {
                "sleighLeft"
            } else {
                "sleighRight"
            },
            1.,
        );
        let sprites = std::mem::replace(&mut self.els, prev);
        self.add(
            rect(left, top, 800. * scale, 334. * scale)
                .overflow_hidden()
                .children(sprites),
        )
    }
    fn cap(&mut self, x: f32, y: f32, width: f32, i: usize) {
        if self.ui.flag("newYearAtmosphere") {
            if width < 354. {
                self.art_at(x, y - 7.5, width, 28., &format!("cap{}", i % 5), 1.)
            } else {
                // Preserve the rounded ends even on wide cards.
                self.art_at(x, y - 7.5, width, 25., &format!("cap{}", i % 5), 0.94);
            }
        }
    }
    fn home(&mut self) {
        self.map_home();
        let y = self.height - 86.;
        let w = self.width - 80.;
        self.floating_glass(40., y, w, 42., "feed", 21.);
        self.mark_ink("open-log");
        self.icon(58., y + 13., 16., "FileText");
        self.strong(84., y + 11., 38., "Лог", 13., FG);
        self.panel(121., y + 12., 1., 18., 0., LINE);
        if self.ui.flag("showActivityFeed") {
            self.label(
                136.,
                y + 11.5,
                w - 205.,
                crate::ui_text::activity_line(self.ui.flash.as_ref(), &self.ui.logs)
                    .cloned()
                    .unwrap_or_default(),
                12.5,
                TEXT,
                true,
            );
        }
        self.right(
            self.width - 148.,
            y + 11.5,
            80.,
            "Развернуть",
            12.5,
            TEXT,
            true,
        );
        self.icon(self.width - 66., y + 13., 16., "ChevronRight");
        self.hit_round(40., y, w, 42., 21., "open-log");
        self.cap(40., y, w, 4);
    }
    fn map_info(&mut self, meter_x: f32) {
        let u = self.ui;
        let wanted = u.placing || u.scene.map_hover.shown;
        let fraction = self
            .lens_at("map-info", (if wanted { 1. } else { 0. }, 0.))
            .0;
        if fraction <= 0. {
            return;
        }
        let shift = 1. - fraction;
        let prev = self.clip_start();
        let top = 73. - 24. * shift;
        let (left, span) = crate::ui_text::map_caption(meter_x, self.conflict_visible());
        let title = if u.placing {
            "Положение ПК"
        } else if u.recovering {
            "Восстановление VPN…"
        } else if u.busy {
            if u.vpn_active {
                "Отключение VPN…"
            } else {
                "Подключение VPN…"
            }
        } else if u.vpn_active {
            "VPN подключён"
        } else if u.guard == Some(true) {
            "Блокировка"
        } else if !u.flag("enableVpn") {
            "VPN отключён"
        } else {
            "VPN выключен"
        };
        let size = if span < 260. && u.recovering {
            17.
        } else {
            22.
        };
        self.strong(left, top, span, title, size, FG);
        if u.placing {
            self.label(
                left + 1.,
                top + 31.,
                span,
                "Щёлкните на карте в нужном месте",
                13.,
                TEXT,
                false,
            );
        } else {
            self.icon(left + 1., top + 33., 15., "Shield");
            self.server_label(
                left + 22.,
                top + 29.,
                span - 25.,
                u.raw_server_name(),
                13.,
                TEXT,
                true,
            );
            if wanted {
                self.hit_round(left - 4., top + 27., span, 26., 13., "vpn");
            }
        }
        let y = self.height - 214. + 34. * shift;
        let edge = self.width - 282.;
        let mut x = 45.;
        if u.placing {
            self.outline(40., y - 1., 88., 27., "Отмена", "cancel-place");
            x = 139.;
            self.sub(x, y + 3., edge - x - 12., "Для отмены можно нажать Esc");
        } else if let Some(p) = u.sample.points.iter().find(|p| p.name == u.selected) {
            self.sub(x, y + 3., edge - x - 12., p.label());
        }
        for (dx, color, name, width) in [
            (0., GREEN, "Напрямую", 77.),
            (91., BLUE, "VPN", 38.),
            (146., 0xe3b55c, "Остальное", 82.),
        ] {
            self.panel(edge + dx, y + 9., 7., 7., 3.5, color);
            self.label(edge + dx + 12., y + 4., width, name, 11.5, TEXT, true);
        }
        if wanted {
            let legend = rect(edge - 4., y, 242., 25.).id("map-legend");
            let hint = self.with_hint(legend, "map-legend");
            self.add(hint);
        }
        let parts = std::mem::replace(&mut self.els, prev);
        self.add(
            rect(0., 0., self.width, self.height)
                .opacity(fraction)
                .children(parts),
        );
    }
    fn map_meter(&mut self, meter: crate::ui_text::MapMeter) {
        use crate::ui_text::meter_clock;
        let u = self.ui;
        let busy = u.scene.meter.busy();
        let paused = u.recovering || u.guard == Some(true) && !u.vpn_active;
        let plate = meter.plate;
        self.clock_section(plate.x, plate.y, plate.w, plate.h, meter.divider);
        let clock = meter.clock;
        let rates = meter.rates;
        let top = plate.y + 6.5;
        let bottom = plate.y + 26.5;
        let time = meter_clock(u.elapsed());
        let latency = match u.meter_latency() {
            Some(ms) => format!("{ms} мс"),
            None if busy => "… мс".into(),
            None => "— мс".into(),
        };
        let (down, up) = u.scene.meter.rates();
        let reading_font = match down.chars().count().max(up.chars().count()) {
            7.. => 10.,
            6 => 11.5,
            5 => 13.,
            _ => 14.,
        };
        self.center(clock.x, top, clock.w, time, 14., FG, FontWeight::SEMIBOLD);
        self.center(
            clock.x,
            bottom,
            clock.w,
            latency,
            12.5,
            TEXT,
            FontWeight::MEDIUM,
        );
        let half = rates.w * 0.5;
        for (x, arrow, text) in [(rates.x, '↓', down), (rates.x + half, '↑', up)] {
            self.center(
                x,
                top + 14. - reading_font,
                half,
                format!("{arrow}\u{2009}{text}"),
                reading_font,
                FG,
                FontWeight::SEMIBOLD,
            );
        }
        self.center(
            rates.x,
            bottom,
            rates.w,
            "Мбит/с",
            12.5,
            TEXT,
            FontWeight::MEDIUM,
        );
        let face = meter.refresh;
        let alpha = if paused { 0.52 } else { 1. };
        self.action_glass(face.x, face.y, face.w, face.h, false, alpha, if paused || busy || u.busy || !u.scene.meter.guard_checked { "" } else { "speed" });
        if busy && !u.flag("reduceMotion") && !u.flag("lowQuality") && u.side == Side::Off {
            self.animate_lens = true;
            let turn = self
                .draw_time
                .saturating_duration_since(u.scene.started)
                .subsec_nanos();
            self.meter_spinner(face, turn as f32 * (std::f32::consts::TAU / 1e9));
        } else {
            self.face_glyph(face, 16., "RotateCw", FG, alpha);
        }
        self.hit_face(meter.refresh_hit, face, face.radius(), "speed");
    }

    fn meter_spinner(&mut self, face: Face, angle: f32) {
        let color = self.ink(FG, 1.);
        let (sin, cos) = angle.sin_cos();
        self.add(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    let center = bounds.center();
                    let p = |x: f32, y: f32| {
                        point(
                            center.x + px(x * cos - y * sin),
                            center.y + px(x * sin + y * cos),
                        )
                    };
                    let mut path = PathBuilder::stroke(px(1.55));
                    path.move_to(p(6.5, 0.));
                    path.arc_to(point(px(6.5), px(6.5)), px(0.), true, true, p(5.2, -3.9));
                    path.line_to(p(6.25, -2.5));
                    path.move_to(p(2., -2.5));
                    path.line_to(p(6.25, -2.5));
                    path.line_to(p(6.25, -6.75));
                    if let Ok(geo) = path.build() {
                        win.paint_path(geo, color);
                    }
                },
            )
            .absolute()
            .left(px(face.x))
            .top(px(face.y))
            .w(px(face.w))
            .h(px(face.h)),
        );
    }

    fn map_home(&mut self) {
        let u = self.ui;
        let tw = self.width - 80.;
        let available = self.height - 346.;
        let zoom = (tw / 800.).min(available / 334.);
        let left = (self.width - 800. * zoom) / 2.;
        let top = 132. + (available - 334. * zoom) / 2.;
        self.image(
            left,
            top,
            800. * zoom,
            334. * zoom,
            if u.flag("light") { "mapLight" } else { "map" },
        );
        let ox = u.conf["pinX"].as_f64().unwrap_or(479.8).clamp(0., 800.) as f32;
        let oy = crate::ui_text::pin_y(u.conf["pinY"].as_f64().unwrap_or(76.5));
        let colors = [self.color(GREEN), 0xe3b55c, 0x64b5ff];
        let rise = |x: f32, y: f32| (oy.min(y) - ((x - ox).abs() * 0.28).clamp(12., 95.)).max(0.);
        let points = u
            .sample
            .points
            .iter()
            .take(32)
            .map(|p| (p.x, p.y, p.counts, rise(p.x, p.y)))
            .collect::<Vec<_>>();
        self.add(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    let p = |x: f32, y: f32| {
                        point(
                            bounds.origin.x + px(x * zoom),
                            bounds.origin.y + px(y * zoom),
                        )
                    };
                    for (class, stroke, alpha) in
                        [(0usize, 1.45, 166), (1, 1.2, 166), (2, 2.2, 242)]
                    {
                        let mut path = PathBuilder::stroke(px(stroke * zoom));
                        if class == 1 {
                            path = path.dash_array(&[px(3.6 * zoom), px(3.6 * zoom)]);
                        }
                        let mut any = false;
                        for &(x, y, counts, control_y) in &points {
                            if counts[class] == 0 || (x - ox).hypot(y - oy) < 0.2 {
                                continue;
                            }
                            path.move_to(p(ox, oy));
                            path.curve_to(p(x, y), p((x + ox) * 0.5, control_y));
                            any = true;
                        }
                        if any && let Ok(geo) = path.build() {
                            win.paint_path(geo, rgba((colors[class] << 8) | alpha))
                        }
                    }
                },
            )
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(800. * zoom))
            .h(px(334. * zoom)),
        );
        let clock = u.scene.started.elapsed().as_secs_f32();
        let mut particles = 0;
        for (n, p) in u.sample.points.iter().take(32).enumerate() {
            let (x, y) = (left + p.x * zoom, top + p.y * zoom);
            let tint = if p.counts[2] > 0 {
                colors[2]
            } else if p.counts[0] > 0 {
                colors[0]
            } else {
                colors[1]
            };
            if !u.flag("reduceMotion") {
                for (i, &active) in p.moving.iter().enumerate() {
                    if !active || particles >= 24 {
                        continue;
                    }
                    particles += 1;
                    let a = (clock * 0.43 + n as f32 * 0.173).fract();
                    let b = 1. - a;
                    let (dx, dy) = (
                        ox * b + p.x * a,
                        oy * b * b + 2. * a * b * rise(p.x, p.y) + p.y * a * a,
                    );
                    self.panel(
                        left + dx * zoom - 1.9,
                        top + dy * zoom - 1.9,
                        3.8,
                        3.8,
                        1.9,
                        colors[i],
                    );
                }
            }
            if p.counts[2] > 0 {
                self.panel(x - 7., y - 7., 14., 14., 7., 0xfefefe);
            }
            let radius = if p.counts[2] > 0 { 5. } else { 4. };
            self.panel(
                x - radius,
                y - radius,
                2. * radius,
                2. * radius,
                radius,
                tint,
            );
            self.actions
                .subject(("country", &p.name, p.x.to_bits(), p.y.to_bits()));
            self.hit(x - 9., y - 9., 18., 18., format!("country{n}"));
            self.actions.clear_subject();
        }
        let (x, y) = (left + ox * zoom, top + oy * zoom);
        self.decorative(x - 13., y - 13., 26., 26., 0x3b82f6, 0.38);
        self.panel(x - 7., y - 7., 14., 14., 7., 0xfefefe);
        self.panel(x - 5., y - 5., 10., 10., 5., 0x368bff);
        self.hit(x - 10., y - 10., 20., 20., "place");
        if !u.placing
            && let Some(start) = u.scene.flight_start
        {
            self.sleigh(left, top, zoom, start.elapsed().as_secs_f32() % 42.);
        }
        if u.placing {
            self.add(
                rect(left, top, 800. * zoom, 334. * zoom)
                    .occlude()
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        self.cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            let (x, y) = crate::ui_text::map_point(
                                ((f32::from(e.position.x) - left) / zoom) as f64,
                                ((f32::from(e.position.y) - top) / zoom) as f64,
                            );
                            let mut next = v.conf.clone();
                            next["cityLabel"] = Value::Null;
                            next["pinX"] = json!(x);
                            next["pinY"] = json!(y);
                            if let Err(e) = v.write_settings(&next) {
                                v.log(e);
                                cx.notify();
                                return;
                            }
                            v.conf = next;
                            v.placing = false;
                            cx.notify()
                        }),
                    ),
            );
        }
        let meter = crate::ui_text::MapMeter::new(self.width);
        self.map_info(meter.plate.x);
        self.map_meter(meter);
        let tg = u.tg_owned || u.status.2;
        let z = u.extra.active.is_some() || u.status.1;
        let vpn = u.vpn_active && !u.recovering;
        let server = if u.recovering {
            "Восстановление…".into()
        } else if u.guard == Some(true) && !u.vpn_active {
            "Доступ заблокирован".into()
        } else if let Some(p) = u.port {
            format!("SOCKS5 · {p}")
        } else {
            u.raw_server_name()
        };
        let mut tiles = vec![];
        if u.flag("enableZapret") || z {
            tiles.push((
                "strategies",
                "Zapret",
                "Zap",
                if u.outside_z() || u.extra.working {
                    u.switch_label("zapret").0.to_owned()
                } else {
                    format!("Стратегия: {}", u.strategy_name())
                },
                u.extra.active.is_some(),
                if u.outside_z() {
                    "conflicts"
                } else {
                    "toggle-z"
                },
            ));
        }
        if u.flag("enableTgWsProxy") || tg {
            tiles.push((
                "services",
                "TgWsProxy",
                "Send",
                u.switch_label("tg").0.to_owned(),
                u.tg_owned,
                if u.outside_tg() { "conflicts" } else { "runtg" },
            ));
        }
        if u.flag("enableVpn") || vpn || u.guard == Some(true) {
            tiles.push(("vpn", "VPN", "Shield", server, vpn, "switchvpn"));
        }
        let y = self.height - 180.;
        if tiles.is_empty() {
            self.card(40., y, tw, 82.);
            self.center(
                40.,
                y + 31.,
                tw,
                "Выбрать компоненты",
                15.,
                FG,
                FontWeight::SEMIBOLD,
            );
            self.hit(40., y, tw, 82., "settings");
        }
        let cw = (tw + 10.) / tiles.len().max(1) as f32 - 10.;
        // Share space only between adjacent proxy and VPN tiles.
        let transfer = if tiles.windows(2).any(|p| p[0].0 == "services" && p[1].0 == "vpn") {
            (cw * 0.16).min(60.).min((cw - 211.).max(0.))
        } else { 0. };
        let mut next_x = 40.;
        for (i, (key, name, icon, desc, on, toggle)) in tiles.into_iter().enumerate() {
            let x = next_x;
            let cw = match key {
                "services" => cw - transfer,
                "vpn" => cw + transfer,
                _ => cw,
            };
            next_x += cw + 10.;
            self.service_tile(x, y, cw, i);
            self.mark_ink(key);
            self.action_glass(x + 10., y + 24., 34., 34., false, 0.82, key);
            self.face_glyph(Face::new(x + 10., y + 24., 34., 34.), 22., icon, FG, 1.);
            self.label(x + 53., y + 21., cw - 118., name, 15., FG, true);
            if key == "vpn" {
                self.server_label(x + 53., y + 45., cw - 118., desc, 12., GLASS_SUBTITLE, false);
            } else {
                self.label(x + 53., y + 45., cw - 118., desc, 12., GLASS_SUBTITLE, false);
            }
            // Paint the entire tile, keeping the interactive switch independent.
            self.hit_face(Face::new(x, y, cw - 65., 82.), Face::new(x, y, cw, 82.), 22., key);
            if toggle == "conflicts" {
                let alert = Face::new(x + cw - 65., y + 14., 60., 54.);
                self.mark_ink(toggle);
                self.face_glyph(alert, 24., "CircleAlert", SERVICE_WARNING, 1.);
                self.hit_face(alert, alert, 16., toggle);
            } else {
                self.switch_at(x + cw - 61.5, y + 26.5, 49., 29., on, toggle);
            }
            self.cap(x, y, cw, 0)
        }
    }
    fn log_overlay(&mut self) {
        let f = self.ui.scene.log_slide.position();
        self.add(
            rect(0., 0., self.width, self.height)
                .bg(rgba((146. * f) as u32))
                .id("log-scrim")
                .occlude()
                .on_click(self.cx.listener(|v, event, win, cx| {
                    if !Ui::accepts_click(event, win) {
                        return;
                    }
                    v.set_log(false, false);
                    cx.notify()
                })),
        );
        let y = self.height - 432. * f;
        self.add(
            rect(0., y, self.width, 432.)
                .rounded_t(px(25.))
                .bg(if self.ui.flag("light") {
                    wash(142., 0xf5fbffff, 0xe5f2ffff)
                } else {
                    wash(142., 0x192f4cff, 0x0b1c33ff)
                })
                .border_t_1()
                .border_color(self.ink(LINE, 1.))
                .occlude(),
        );
        self.strong(24., y + 15., 85., "Лог", 17., FG);
        if let Some(warning) = self.ui.journal_status.warning() {
            self.label(86., y + 17., self.width - 357., warning, 12., 0xeab308, true);
        }
        for (dx, w, k, text) in [
            (249., 82., "copylog", "Скопировать"),
            (151., 64., "clear", "Очистить"),
            (76., 58., "open-log", "Свернуть"),
        ] {
            self.label(self.width - dx, y + 18., w + 5., text, 12.5, TEXT, true);
            self.hit(self.width - dx - 7., y + 6., w + 14., 41., k)
        }
        self.line(24., y + 52., self.width - 48.);
        let parent = self.clip_start();
        let mut top = 11.;
        for text in self.ui.logs.iter().rev() {
            let h =
                ((text.chars().count() as f32 * 7. / (self.width - 65.)).ceil() + 1.).max(2.) * 19.;
            self.paragraph(24., top, self.width - 62., h, text.clone());
            top += h;
        }
        if self.ui.logs.is_empty() {
            self.sub(25., 22., 300., "Записей пока нет")
        }
        self.clip_end(
            parent,
            0.,
            y + 58.,
            self.width,
            362.,
            top + 12.,
            "log-overlay",
        );
    }
}
