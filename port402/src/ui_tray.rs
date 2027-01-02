use crate::tray_layout;

#[derive(Default)]
struct TrayPanel {
    main: Option<WindowHandle<Ui>>,
    popup: Option<WindowHandle<TrayView>>,
    opening: bool,
    dns_height: f32,
    cursor_y: i32,
    closed: Option<Instant>,
}
struct TrayView {
    surface: crate::glass_backdrop::Surface,
    switches: SwitchPanel,
    owner: WeakEntity<Ui>,
    focus: FocusHandle,
    dns: bool,
    _subscriptions: [Subscription; 3],
}
impl Ui {
    // A tray click must not retarget an outstanding DNS confirmation, skip
    // onboarding or dismiss the guard decision of a pending shutdown.
    fn tray_modal(&self) -> bool {
        self.show_app_offer()
            || self.scene.flow.start.is_some()
            || self.scene.updates.stop.is_some()
            || self.scene.backups.busy
            || matches!(
                self.side,
                Side::Info | Side::Review | Side::Tool(Tool::Confirm | Tool::Welcome)
            )
    }
    fn popup_tray(&mut self, x: i32, y: i32, cx: &mut Context<Self>) {
        if self.tray_panel.opening
            || self
                .tray_panel
                .closed
                .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            return;
        }
        let monitor = crate::tray::monitor_at(x, y).and_then(|(id, width)| {
            let display = cx
                .displays()
                .into_iter()
                .find(|d| d.id() == DisplayId::new(id))?;
            let scale = width / f32::from(display.bounds().size.width);
            (scale.is_finite() && scale > 0.).then_some((display, scale))
        });
        let Some((display, scale)) = monitor.filter(|_| self.tray_panel.main.is_some()) else {
            if let Some(t) = &mut self.tray {
                t.fallback()
            }
            return;
        };
        let area = display.visible_bounds();
        let dns = self.flag("trayDns") && !self.tray_modal();
        self.tray_panel.cursor_y = y;
        self.tray_panel.dns_height = 0.;
        if dns && !self.extra.dns.pending {
            self.dns_load(false);
        }
        let (width, height) = (tray_layout::WIDTH, tray_layout::height(dns));
        let left = tray_layout::origin(x, scale, area.left().into(), area.right().into(), width);
        let top = tray_layout::origin(y, scale, area.top().into(), area.bottom().into(), height);
        let bounds = Bounds::new(point(px(left), px(top)), size(px(width), px(height)));
        let existing = self.tray_panel.popup.take();
        self.tray_panel.opening = true;
        let parent = cx.entity();
        cx.defer(move |cx| {
            if let Some(old) = existing
                && old.update(cx, |_, w, _| w.remove_window()).is_ok()
            {
                parent.update(cx, |v, _| v.tray_panel.opening = false);
                return;
            }
            let target = parent.downgrade();
            let open = cx.open_window(
                WindowOptions {
                    kind: WindowKind::PopUp,
                    display_id: Some(display.id()),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Nespamfix · меню".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    window_background: WindowBackgroundAppearance::Transparent,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    focus: true,
                    ..Default::default()
                },
                move |w, cx| {
                    cx.new(|cx| {
                        let focus = cx.focus_handle();
                        focus.focus(w, cx);
                        let changed = cx.observe(&parent, |_, _, cx| cx.notify());
                        let released =
                            cx.observe_release_in(&parent, w, |_, _, w, _| w.remove_window());
                        let active = cx.observe_window_activation(w, |v: &mut TrayView, w, cx| {
                            if !w.is_window_active() {
                                let _ = v
                                    .owner
                                    .update(cx, |u, _| u.tray_panel.closed = Some(Instant::now()));
                                w.remove_window();
                            }
                        });
                        TrayView {
                            surface: Default::default(),
                            switches: SwitchPanel::default(),
                            owner: parent.downgrade(),
                            focus,
                            dns,
                            _subscriptions: [changed, released, active],
                        }
                    })
                },
            );
            cx.spawn(async move |cx: &mut AsyncApp| {
                let result = open.await;
                let _ = target.update(cx, |u, _| {
                    u.tray_panel.opening = false;
                    match result {
                        Ok(h) => u.tray_panel.popup = Some(h),
                        Err(_) => {
                            if let Some(t) = &mut u.tray {
                                t.fallback()
                            }
                        }
                    }
                });
            })
            .detach()
        });
    }
    fn tray_action(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if key == "dns"
            && self.flag("trayDns")
            && let Some(d) = w.display(cx)
        {
            let bounds = d.visible_bounds();
            let scale = w.scale_factor();
            let available = tray_layout::list_height(bounds.size.height.into());
            let extra = if self.tray_panel.dns_height > 0. {
                0.
            } else {
                available
            };
            let height = tray_layout::height(true) + extra;
            let top = tray_layout::origin(
                self.tray_panel.cursor_y,
                scale,
                bounds.top().into(),
                bounds.bottom().into(),
                height,
            );
            // Leave room for a scrollable list. Fall back to the full DNS panel on small displays.
            if available >= 68. && crate::tray::move_popup((top * scale).round() as i32) {
                // Let GPUI handle WM_SIZE after this click handler releases the
                // window. A nested Win32 resize leaves its viewport at the old height.
                w.resize(size(px(tray_layout::WIDTH), px(height)));
                self.tray_panel.dns_height = extra;
                self.scene
                    .scroll("tray-dns")
                    .set_offset(point(px(0.), px(0.)));
                cx.notify();
                return;
            }
        }
        self.tray_panel.closed = Some(Instant::now());
        w.remove_window();
        let Some(main) = self.tray_panel.main else {
            return;
        };
        if let Some(t) = self.tray.as_ref() {
            t.reveal()
        }
        let key = key.to_owned();
        cx.defer(move |cx| {
            let _ = main.update(cx, |u, w, cx| {
                w.activate_window();
                if u.tray_modal() {
                    cx.notify();
                    return;
                }
                match key.as_str() {
                    "open" => {}
                    "exit" => u.request_quit(false, cx),
                    "dns-auto" if u.flag("trayDns") => {
                        u.show(Side::Tool(Tool::Dns));
                        u.dns_action("dns-auto", cx)
                    }
                    item if u.flag("trayDns") && item.starts_with("dns-item-") => {
                        u.dns_action(item, cx)
                    }
                    "dns" if u.flag("trayDns") => {
                        u.show(Side::Tool(Tool::Dns));
                        u.dns_load(false)
                    }
                    "restart" | "scenario" => u.service_action(&key, w, cx),
                    "strategies" | "vpn" | "zapret" | "tg" | "toggle-z" | "switchvpn" | "runtg" => {
                        u.click(&key, w, cx)
                    }
                    _ => {}
                }
                cx.notify()
            });
        })
    }
}
impl Render for TrayView {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (elements, face) = self
            .owner
            .update(cx, |u, owner_cx| {
                let style = self.surface.apply(win, u.glass_style(), true);
                let mut board = Board {
                    trail_exclusions: None,
                    draw_time: Instant::now(),
                    animate_lens: false,
                    switches: self.switches.begin(win),
                    switch_scope: "tray",
                    switch_count: 0,
                    child: None,
                    ui: u,
                    cx: owner_cx,
                    els: vec![],
                    actions: ids::Actions::new(("tray", self.dns)),
                    width: tray_layout::WIDTH,
                    height: tray_layout::height(self.dns) + u.tray_panel.dns_height,
                };
                let start = board.els.len();
                board.tray_content(self.dns, style);
                board.arrive("tray", start, 0.7);
                board.finish_switches(&self.focus);
                if board.animate_lens {
                    win.request_animation_frame();
                }
                (board.els, u.scene.text_face)
            })
            .unwrap_or((vec![], "Segoe UI"));
        div()
            .relative()
            .tab_group()
            .track_focus(&self.focus)
            .capture_key_down(self.switches.keys(true))
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, w, _| {
                if e.keystroke.key == "escape" {
                    w.remove_window()
                }
            }))
            .size_full()
            .overflow_hidden()
            .font_family(face)
            .children(elements)
    }
}
impl Board<'_, '_, '_> {
    fn tray_content(&mut self, dns: bool, style: crate::glass_backdrop::Style) {
        let u = self.ui;
        if style.material == crate::glass_backdrop::Material::Original {
            self.glass_plate(0., 0., self.width, self.height, 20., true);
        } else {
            self.frost(style, false, true, 10.);
        }
        self.strong(18., 12., 94., "Nespamfix", 15., FG);
        self.label(108., 15., 78., "1.2.1.416", 11., TEXT, false);
        self.icon(190., 13., 16., "Activity");
        let ping = u
            .meter_latency()
            .map(|ms| format!("{ms} мс"))
            .unwrap_or_else(|| "—".into());
        self.label(
            211.,
            12.,
            61.,
            ping,
            12.,
            match u.meter_latency() {
                Some(100..) => 0xeab308,
                Some(_) => GREEN,
                None => TEXT,
            },
            false,
        );
        self.line(16., 41., 250.);
        let mut y = 45.;
        for (title, icon, on, busy, foreign, view, key) in [
            (
                "Zapret",
                "DiscordLogoIcon",
                u.extra.active.is_some(),
                u.extra.working,
                u.outside_z(),
                "zapret",
                "toggle-z",
            ),
            (
                "TgWsProxy",
                "TelegramLogoIcon",
                u.tg_owned,
                u.tg_busy,
                u.outside_tg(),
                "tg",
                "runtg",
            ),
            (
                "VPN",
                "Shield",
                u.vpn_active,
                u.busy || u.recovering,
                false,
                "vpn",
                "switchvpn",
            ),
        ] {
            let hit_key = format!("tray:{view}");
            self.mark_ink(&hit_key);
            if icon.ends_with("Icon") {
                self.art_at(18., y + 15., 20., 20., icon, 1.)
            } else {
                self.icon(18., y + 15., 20., icon)
            }
            self.label(50., y + 5., 148., title, 14., FG, true);
            let (desc, color) = if busy {
                ("Выполняется…", 0xeab308)
            } else if foreign {
                ("Другой экземпляр", SERVICE_WARNING)
            } else if on {
                ("Работает", GREEN)
            } else if view == "vpn" && u.guard == Some(true) {
                ("Блокировка", 0xeab308)
            } else {
                ("Выключен", TEXT)
            };
            self.panel(50., y + 31., 6., 6., 3., color);
            self.label(62., y + 25., 149., desc, 12., color, false);
            self.hit_face(Face::new(6., y, 202., 49.), Face::new(6., y, 270., 49.), 10., hit_key);
            if busy || foreign {
                self.switch_at(221., y + 13., 42., 24., on, "");
                self.hit_round(219., y + 10., 46., 30., 15., format!("tray:{view}"));
            } else {
                self.switch_at(221., y + 13., 42., 24., on, &format!("tray:{key}"));
            }
            y += 50.;
        }
        if dns {
            self.mark_ink("tray:dns");
            self.icon(18., y + 13., 20., "Globe");
            let current = u.extra.dns.state.as_ref();
            let extra = u.tray_panel.dns_height;
            let automatic = current.is_some_and(dns::State::fully_automatic);
            let presets = dns::presets(&u.conf);
            let name = if let Some(state) = current {
                state.friendly_name(&presets)
            } else if u.extra.dns.pending {
                "Читаю параметры…".into()
            } else {
                "Выбрать сервер".into()
            };
            self.label(50., y + 4., 172., "DNS", 14., FG, true);
            self.label(50., y + 23., 172., name, 12., TEXT, false);
            self.icon(
                239.,
                y + 15.,
                16.,
                if extra > 0. {
                    "ChevronUp"
                } else {
                    "ChevronDown"
                },
            );
            self.hit_round(6., y, 270., 46., 10., "tray:dns");
            y += 46.;
            if extra > 0. {
                let parent = self.clip_start();
                let mut row = 0.;
                for p in std::iter::once(None).chain(presets.iter().map(Some)) {
                    let (name, active, key) = if let Some(p) = p {
                        (
                            p.name.clone(),
                            current.is_some_and(|s| s.matches_preset(p)),
                            format!("tray:dns-item-{}", p.primary),
                        )
                    } else {
                        (
                            "Автоматически (DHCP)".into(),
                            automatic,
                            "tray:dns-auto".into(),
                        )
                    };
                    self.mark_ink(&key);
                    self.label(
                        12.,
                        row + 7.,
                        203.,
                        name,
                        12.5,
                        if active { GREEN } else { FG },
                        active,
                    );
                    if active {
                        self.icon(222., row + 9., 14., "Check");
                    }
                    self.hit_round(2., row + 1., 242., 32., 10., key);
                    row += 34.;
                }
                self.clip_end(parent, 13., y, 256., extra, row, "tray-dns");
                y += extra;
            }
        }
        self.line(16., y + 2., 250.);
        y += 10.;
        for (key, title, icon) in [
            ("restart", "Перезапустить всё", "RotateCw"),
            ("scenario", "Сценарии", "Workflow"),
            ("strategies", "Выбрать конфиг", "SlidersHorizontal"),
            ("vpn", "Выбрать сервер", "Server"),
            ("open", "Открыть Nespamfix", "ExternalLink"),
            ("exit", "Выйти из Nespamfix", "LogOut"),
        ] {
            if key == "strategies" {
                self.line(16., y + 5., 250.);
                y += 12.;
            }
            let enabled = !matches!(key, "restart" | "scenario") || u.service_action_enabled(key);
            let hit_key = format!("tray:{key}");
            self.mark_ink(&hit_key);
            self.icon(18., y + 11., 18., icon);
            self.label(
                50.,
                y + 10.,
                212.,
                title,
                14.,
                if !enabled {
                    GRAY
                } else if key == "stop" {
                    0xef4444
                } else {
                    FG
                },
                false,
            );
            if enabled {
                self.hit_round(6., y, 270., 40., 10., hit_key)
            }
            y += 40.;
        }
    }
}
