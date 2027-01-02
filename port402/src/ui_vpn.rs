// The VPN cards have a 14 DIP content inset. Keep the switches and the
// application list on the same axis as the network fields and core actions.
const VPN_SWITCH_X: f32 = 440. - 44.;

impl Ui {
    fn choose_application(&mut self, cx: &mut Context<Self>) {
        if !self.search.trim().is_empty()
            && (crate::routing::app_name(self.search.trim())
                || crate::processes::local_image(self.search.trim().trim_matches('"')).is_some())
        {
            self.edit_plan(&self.search.trim().to_owned());
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Выбрать приложение".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(files))) = dialog.await
                && let Some(file) = files.first()
            {
                let file = file.to_string_lossy().to_string();
                let _ = weak.update(cx, |v, cx| {
                    if v.side == Side::Routing {
                        v.edit_plan(&file);
                        cx.notify()
                    }
                });
            }
        })
        .detach()
    }
    fn apply_vpn_pref(&mut self, s: &str) {
        let p = Plan::from_settings(&self.conf);
        match s {
            "dns-0" | "dns-1" if p.google_dns == s.ends_with('0') => self.edit_plan("dns"),
            "mtu-0" | "mtu-1" if p.low_mtu == s.ends_with('0') => self.edit_plan("mtu"),
            "hours-0" | "hours-1" | "hours-2" | "hours-3" => {
                let i = s.as_bytes()[6] - b'0';
                self.conf["subscriptionUpdateHours"] = json!([1, 2, 6, 12][i as usize]);
                self.save()
            }
            _ => {}
        }
    }
}
impl Board<'_, '_, '_> {
    fn server_label(&mut self, x: f32, y: f32, w: f32, raw: String, size: f32, color: u32, bold: bool) {
        use std::{collections::HashMap, io::{Cursor, Read}, sync::{Mutex, OnceLock}};
        type Flag = Arc<gpui::Image>;
        static FLAGS: OnceLock<Mutex<HashMap<&'static str, Option<Flag>>>> = OnceLock::new();
        let label = crate::server_label::parse(&raw);
        let flag = label.country.and_then(|code| {
            let mut cache = FLAGS.get_or_init(Default::default).lock().ok()?;
            cache.entry(code).or_insert_with(|| {
                let mut archive = zip::ZipArchive::new(Cursor::new(include_bytes!("../data/flags.zip").as_slice())).ok()?;
                let mut data = Vec::new();
                archive.by_name(&format!("{}.png",code.to_ascii_lowercase())).ok()?.read_to_end(&mut data).ok()?;
                Some(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, data)))
            }).clone()
        });
        let inset = if let Some(flag) = flag {
            self.add(img(flag).absolute().left(px(x)).top(px(y + 3.)).w(px(18.)).h(px(13.)).object_fit(ObjectFit::Contain));
            23.
        } else { 0. };
        self.label(x + inset, y, (w - inset).max(0.), label.name, size, color, bold);
    }
    fn field_box(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        placeholder: &str,
        button: &str,
        icon: bool,
    ) {
        let u = self.ui;
        let focus = if button == "findfaq" {
            u.field == Field::Faq
        } else {
            u.field == Field::Settings
        };
        self.field_surface(x, y, w, h, focus);
        let inset = if icon { 46. } else { 14. };
        if icon {
            self.icon(x + 17., y + (h - 18.) / 2., 18., "Search")
        }
        let text = if u.search.is_empty() {
            placeholder.to_owned()
        } else if u.side == Side::ServerTools {
            "•".repeat(u.search.chars().count().min(24))
        } else {
            u.search.clone()
        };
        self.label(
            x + inset,
            y + (h - 19.) / 2.,
            w - inset - 32.,
            text,
            if icon { 14. } else { 13. },
            if u.search.is_empty() { TEXT } else { FG },
            false,
        );
        if focus && u.search.is_empty() {
            self.panel(x + inset - 1., y + (h - 19.) / 2., 1., 19., 0., FG)
        }
        self.hit_round(x, y, w, h, if icon { h / 2. } else { 16. }, button);
        if !u.search.is_empty() {
            self.icon_action(
                Face::new(x + w - 38., y, 38., h), 16., "X",
                if button == "findfaq" {
                    "clear-faq"
                } else {
                    "clear-search"
                },
            )
        }
    }
    fn vpn(&mut self) -> f32 {
        let u = self.ui;
        let probes = &u.scene.subscriptions;
        if probes.cancel.is_some() {
            self.sub(
                23.,
                17.,
                132.,
                format!("Осталось · {}", probes.waiting.len()),
            );
            self.outline(149., 11., 78., 29., "Стоп", "sub-stop");
        } else if u.refreshing {
            self.sub(23., 17., 186., "Обновляю подписки…")
        } else {
            self.action_heading(Face::new(25., 11., 200., 32.), "СЕРВЕРЫ", 11.);
        }
        for (x, k, icon) in [
            (247., "server-search", "Search"),
            (277., "refresh", "RefreshCw"),
            (308., "server-tools", "Plus"),
        ] {
            let action = Face::new(x - 7., 11., 31., 32.);
            self.mark_ink(k);
            self.face_glyph(
                action,
                17.,
                icon,
                if u.scene.search_servers && icon == "Search" {
                    FG
                } else {
                    TEXT
                },
                0.86,
            );
            self.hit_face(action, action, 12., k)
        }
        let mut y = 49.;
        if u.scene.search_servers {
            self.field_box(17., y, 317., 40., "Найти сервер", "findsettings", true);
            y += 50.
        }
        if u.guard == Some(true) && !u.vpn_active {
            self.card(17., y, 317., 88.);
            self.glyph(30., y + 13., 20., "Shield", GREEN, 1.);
            self.title(59., y + 12., 259., "Приложения заблокированы");
            self.outline(
                32.,
                y + 43.,
                284.,
                31.,
                "Снять блокировку Kill Switch…",
                "unlock",
            );
            y += 98.;
        }
        if u.busy || u.recovering || u.vpn_active || !u.vpn_message.is_empty() {
            let status = if u.busy {
                "Подождите…"
            } else if u.recovering {
                "Восстановление соединения…"
            } else {
                &u.vpn_message
            };
            let connected = !u.busy && !u.recovering && u.vpn_active;
            let height = if connected { 60. } else if status.chars().count() > 35 { 63. } else { 39. };
            self.card(17., y, 317., height);
            self.panel(
                31.,
                y + 16.,
                7.,
                7.,
                3.5,
                if u.recovering || u.busy {
                    0xeab308
                } else if u.vpn_active {
                    GREEN
                } else {
                    TEXT
                },
            );
            if connected {
                let caption = if status.is_empty() { "VPN подключён" } else { status };
                self.label(47., y + 9., 272., caption.to_owned(), 13., FG, true);
                self.server_label(47., y + 31., 272., u.raw_server_name(), 12.5, TEXT, false);
            } else {
                self.paragraph(47., y + 9., 273., height - 12., status.to_owned());
            }
            y += height + 10.;
        }
        let (server_changed, settings_changed) = u.session_changes();
        if (server_changed || settings_changed)
            && let Some(live) = u.connected_vpn()
        {
            let h = if server_changed {
                if settings_changed { 108. } else { 79. }
            } else {
                57.
            };
            self.card(17., y, 317., h);
            if server_changed {
                self.sub(
                    31.,
                    y + 11.,
                    151.,
                    if u.recovering {
                        "Восстановление"
                    } else {
                        "Сейчас подключён"
                    },
                );
                self.server_label(
                    181.,
                    y + 11.,
                    142.,
                    live.profile.name.clone(),
                    12.5,
                    FG,
                    true,
                );
                self.sub(31., y + 44., 151., "После переподключения");
                self.server_label(
                    181.,
                    y + 44.,
                    142.,
                    u.selected_server()
                        .map(|p| p.name.as_str())
                        .unwrap_or("Не выбран")
                        .to_owned(),
                    12.5,
                    FG,
                    true,
                );
            }
            if settings_changed {
                if server_changed {
                    self.sub(
                        31.,
                        y + 77.,
                        289.,
                        "Новые настройки применятся вместе с сервером.",
                    );
                } else {
                    self.body(
                        31.,
                        y + 11.,
                        288.,
                        40.,
                        "Изменения настроек применятся при следующем подключении VPN.",
                    );
                }
            }
            y += h + 10.;
        }
        if let Some(port) = u.port {
            self.card(17., y, 317., 48.);
            self.title(32., y + 14., 229., format!("SOCKS5  ·  127.0.0.1:{port}"));
            self.hit_row(17., y, 317., 48., 246., "copyport");
            self.toggle(275., y + 11., true, "proxy");
            y += 58.
        }
        if let Some(a) = &u.account {
            y = self.subscription_list(a, y);
        } else {
            self.card(17., y, 317., 69.);
            self.paragraph(
                33.,
                y + 17.,
                285.,
                44.,
                "Добавьте подписку или ссылку VLESS, чтобы выбрать сервер.",
            );
            self.hit_round(17., y, 317., 69., 20., "server-tools");
            y += 79.
        }
        y + 8.
    }
    fn guard_action(&mut self, y: f32) -> f32 {
        if self.ui.guard.is_none() && !crate::tunnel::admin() {
            self.outline(
                17.,
                y + 2.,
                317.,
                30.,
                "Проверить защиту от администратора",
                "elevate",
            );
            y + 42.
        } else {
            y
        }
    }
    fn server_tools(&mut self) -> f32 {
        let u = self.ui;
        self.section(25., 15., "СЕРВЕРЫ И ПОДПИСКИ");
        self.card(17., 37., 317., 126.);
        self.title(32., 49., 274., "Добавить сервер");
        self.field_box(
            31.,
            74.,
            288.,
            35.,
            "Ссылка VLESS или HTTPS",
            "findsettings",
            false,
        );
        self.outline(32., 118., 161., 32., "Из буфера обмена", "import");
        self.outline(201., 118., 118., 32., "Добавить", "sub-add");
        if u.account.is_none() {
            return self.guard_action(173.);
        }
        self.section(25., 181., "ЛОКАЛЬНЫЙ ПРОКСИ");
        self.card(17., 204., 317., if u.port.is_some() { 103. } else { 64. });
        self.title(32., 215., 219., "SOCKS5");
        self.sub(
            32.,
            238.,
            230.,
            u.port
                .map(|p| format!("127.0.0.1:{p}"))
                .unwrap_or("Только на этом компьютере".into()),
        );
        self.toggle(275., 222., u.port.is_some(), "proxy");
        let mut y = 282.;
        if u.port.is_some() {
            self.outline(32., 263., 286., 30., "Копировать адрес", "copyport");
            y += 39.
        }
        for (name, k) in [
            ("Проверить конфигурацию", "validate"),
            ("Проверить пинг", "ping"),
            ("Обновить подписку", "refresh"),
            ("Удалить подписку…", "forget"),
        ] {
            self.outline(17., y, 317., 34., name, k);
            y += 43.
        }
        self.guard_action(y) + 12.
    }
    fn vpn_chevron(&mut self, top: f32, height: f32) {
        self.icon(417., top + (height - 18.) * 0.5, 18., "ChevronRight");
    }

    fn choice_popup(&mut self, face: Face, group: &str, options: &[&str], selected: usize) {
        let open = self.ui.scene.dropdown.as_deref() == Some(group);
        let (x, y, w) = (face.x, face.y, face.w);
        self.choice_plate(x, y, w, face.h, face.radius(), open);
        let hit_key = format!("drop:{group}");
        self.mark_ink(&hit_key);
        self.label(
            x + 12.,
            face.label_top(12.5),
            w - 40.,
            options[selected].to_owned(),
            12.5,
            FG,
            false,
        );
        let arrow = if open { "ChevronUp" } else { "ChevronDown" };
        self.face_glyph(Face::new(x + w - 35., y, 35., face.h), 21., arrow, TEXT, 1.);
        self.hit_face(face, face, face.radius(), hit_key);
        let visible = self.disclosure(("selector", group), open, 44.);
        if open || visible > 0. {
            let from = self.els.len();
            // The hours menu fits between the two selectors with 4 DIP
            // clearance. Open MTU upwards, away from the review action.
            let row = if group == "hours" { 29. } else { 32. };
            let h = options.len() as f32 * row + 8.;
            let dy = if group == "dns" { y + face.h + 4. } else { y - h - 4. };
            if open { self.add(rect(x, dy, w, h).occlude()); }
            self.glass_plate(x, dy, w, h, 15., true);
            for (i, s) in options.iter().enumerate() {
                let sy = dy + 4. + row * i as f32;
                let hit_key = format!("set-pref:{group}-{i}");
                self.mark_ink(&hit_key);
                if i == selected {
                    self.glyph(x + 7., sy + (row - 16.) * 0.5, 16., "Check", FG, 1.);
                }
                self.label(
                    x + 26.,
                    sy + (row - 18.) * 0.5,
                    w - 30.,
                    (*s).to_string(),
                    12.,
                    FG,
                    i == selected,
                );
                if open {
                    self.hit_round(x + 3., sy, w - 6., row, 12., hit_key);
                }
            }
            self.fade_from(from, visible);
        }
    }
    fn vpn_preferences(&mut self) -> f32 {
        let u = self.ui;
        let plan = Plan::read_settings(&u.conf);
        let invalid = u.read_only_settings || plan.is_err();
        let p = plan.unwrap_or_else(|_| Plan::initial());
        let chosen = !invalid && p.guarded();
        let supported = p.mode == Mode::OnlySelected;
        let blocking = u.guard == Some(true) && !u.vpn_active;
        let current = if blocking {
            Some("Блокировка активна.")
        } else if u.vpn_active {
            match u.guard {
                Some(true) if !chosen => Some("В текущем подключении защита активна."),
                Some(false) if chosen => Some("В текущем подключении защита выключена."),
                None => Some("Состояние защиты не подтверждено."),
                _ => None,
            }
        } else {
            None
        };
        let extra = if blocking {
            46.
        } else if current.is_some() {
            28.
        } else {
            0.
        };
        let top = if u.vpn_active { 52. } else { 0. };
        let outer = self.clip_start();
        self.card(17., 14., 437., 66.);
        self.label(31., 29., 363., "Туннель", 13., FG, true);
        self.sub(31., 50., 390., "Приложения, маршруты и параметры TUN");
        self.vpn_chevron(14., 66.);
        self.hit_round(17., 14., 437., 66., 20., "tunnel");
        self.sub(17., 98., 325., "Соединение");
        self.card(17., 121., 437., 95. + extra);
        self.label(31., 140., 264., "Киллсвитч", 13., FG, true);
        self.right(
            272.,
            140.,
            114.,
            if invalid {
                "Проверить"
            } else if !supported {
                "Недоступен"
            } else if chosen {
                "Включён"
            } else {
                "Выключен"
            },
            12.5,
            if invalid {
                0xeab308
            } else if chosen {
                GREEN
            } else {
                TEXT
            },
            false,
        );
        let enabled = !u.busy && (invalid || supported);
        self.toggle(
            VPN_SWITCH_X,
            137.,
            chosen,
            if enabled { "kill-toggle" } else { "" },
        );
        if enabled {
            self.hit_row(17., 121., 437., 95., 368., "kill-toggle");
        }
        let message = if invalid {
            "Не удалось прочитать настройки туннеля. Восстановите их перед подключением."
        } else if p.mode != Mode::OnlySelected {
            "Доступен только в режиме «Через VPN». Выберите приложения в настройках туннеля."
        } else if !chosen {
            "При обрыве VPN выбранные программы могут выйти в сеть напрямую. Для блокировки включите киллсвитч."
        } else if p.applications.is_empty() {
            "Список пуст. Откройте «Туннель» и выберите приложения, которые должны подключаться только через VPN."
        } else {
            "Только выбранные приложения и их дочерние процессы. Прямой выход запрещён даже по правилам подписки."
        };
        self.body(31., 171., 409., 41., message);
        if let Some(note) = current {
            self.label(
                31.,
                if blocking { 223. } else { 214. },
                if blocking { 233. } else { 408. },
                note,
                12.5,
                if blocking { 0xeab308 } else { TEXT },
                false,
            );
            if blocking {
                self.outline(277., 218., 163., 30., "Снять блокировку", "unlock");
            }
        }
        let connection = self.clip_start();
        self.sub(17., 233., 120., "DNS");
        self.card(17., 257., 437., 77.);
        self.label(31., 269., 230., "DNS через VPN", 13., FG, true);
        self.body(
            31.,
            290.,
            253.,
            40.,
            "Сервер, который разрешает домены в туннеле.",
        );
        self.sub(17., 351., 301., "Подписки и ядро");
        self.card(17., 375., 437., u.scene.core.height());
        self.label(31., 400., 294., "Автообновление подписок", 13., FG, true);
        self.toggle(
            VPN_SWITCH_X,
            397.,
            u.flag("autoUpdateSubscriptions"),
            "flag:autoUpdateSubscriptions",
        );
        let interval = Face::new(331., 442., 109., 29.);
        self.sub(31., interval.label_top(12.), 227., "Обновлять каждые");
        self.line(31., 480., 409.);
        let bottom = self.core_row();
        let h = match u.hours() {
            1 => 0,
            2 => 1,
            12 => 3,
            _ => 2,
        };
        self.choice_popup(
            Face::new(300., 281., 140., 29.),
            "dns",
            &["Cloudflare", "Google"],
            p.google_dns as usize,
        );
        self.choice_popup(
            interval,
            "hours",
            &["1 час", "2 часа", "6 часов", "12 часов"],
            h,
        );
        let height = bottom.max(545.);
        let rest = std::mem::replace(&mut self.els, connection);
        if extra > 0. {
            self.add(rect(0., extra, 470., height).children(rest));
        } else {
            self.els.extend(rest);
        }
        let body = std::mem::replace(&mut self.els, outer);
        if u.vpn_active {
            self.card(17., 12., 437., 48.);
            self.body(
                31.,
                19.,
                409.,
                37.,
                "Изменения туннеля, DNS и киллсвитча применятся при следующем подключении VPN.",
            );
            self.add(rect(0., top, 470., height + extra).children(body));
        } else {
            self.els.extend(body);
        }
        height + top + extra
    }
    fn body(&mut self, x: f32, y: f32, w: f32, h: f32, s: impl Into<SharedString>) {
        self.add_text(
            rect(x, y, w, h)
                .text_size(px(12.5))
                .line_height(px(16.7))
                .text_color(rgb(self.color(TEXT)))
                .overflow_hidden()
                .child(s.into()),
        )
    }
    fn tunnel_page(&mut self) -> f32 {
        let u = self.ui;
        let p = Plan::from_settings(&u.conf);
        let mode = match p.mode {
            Mode::All => "Все приложения",
            Mode::ExceptSelected => "Кроме выбранных",
            Mode::OnlySelected => "Только выбранные",
        };
        self.sub(17., 14., 360., "Как направлять трафик");
        self.card(17., 38., 437., 125.);
        self.label(31., 52., 243., "Раздельное туннелирование", 13., FG, true);
        self.body(
            31.,
            73.,
            242.,
            40.,
            "Выбрать приложения для VPN или прямого подключения",
        );
        self.right(269., 67., 140., mode, 12.5, TEXT, false);
        self.vpn_chevron(38., 76.);
        self.hit(19., 38., 432., 76., "routes");
        self.line(31., 114., 409.);
        self.label(31., 120., 347., "Правила маршрутизации", 13., FG, true);
        let route = u
            .account
            .as_ref()
            .and_then(|a| a.rules())
            .map(|r| r.name.clone())
            .unwrap_or("Профиль не добавлен".into());
        self.sub(31., 136., 338., route);
        self.vpn_chevron(114., 48.);
        self.hit(19., 114., 432., 48., "routing-rules");
        self.sub(17., 180., 301., "Дополнительные параметры");
        self.card(17., 205., 437., 154.);
        self.label(31., 218., 328., "Распознавание доменов", 13., FG, true);
        self.body(31.,238.,332.,76.,"Если приложение подключается по IP, Xray может узнать домен из начала соединения. Тогда правила для сайтов работают и в этом случае. Содержимое HTTPS не расшифровывается.");
        self.toggle(VPN_SWITCH_X, 215., p.sniff_domains, "route:sniff");
        self.line(31., 312., 409.);
        // Snap the semibold caption upwards to a whole logical pixel.
        // At 125% a half-DIP origin otherwise places the baseline below
        // the adjacent digits even though the row centers agree.
        let mtu = Face::new(331., 321., 109., 29.);
        self.label(31., mtu.label_top(13.).floor(), 224., "MTU туннеля", 13., FG, true);
        let height = if !u.vpn_active && u.guard != Some(true) {
            self.outline(
                17.,
                377.,
                437.,
                34.,
                "Какие процессы проверяются при отключении",
                "review-preview",
            );
            427.
        } else {
            373.
        };
        // Paint the selector and its hit regions last, above all sibling actions.
        self.choice_popup(mtu, "mtu", &["1500", "1280"], p.low_mtu as usize);
        height
    }
    fn routing_help(&mut self) {
        if !self.ui.scene.split_hint {
            return;
        }
        // Anchor immediately below the help icon. Keep it outside the
        // scrolled list and occlude controls behind the floating text.
        let x = 43.;
        let y = 62.;
        self.add(rect(x, y, 394., 153.).rounded(px(18.)).occlude());
        self.glass_plate(x, y, 394., 153., 18., true);
        self.strong(x + 17., y + 13., 362., "Как выбрать маршрут", 14., FG);
        self.body(x+17.,y+39.,360.,57.,"«Через VPN» направляет в туннель только выбранные программы. В режиме «Напрямую» эти программы обходят VPN. У каждого режима свой список.");
        self.line(x + 17., y + 101., 360.);
        self.body(x+17.,y+111.,360.,39.,"Переключатель действует на всю группу. Нажмите стрелку, чтобы увидеть дочерние процессы.");
    }
    fn route_view(&mut self) -> f32 {
        let u = self.ui;
        let p = Plan::from_settings(&u.conf);
        let split = p.mode != Mode::All;
        self.card(17., 14., 447., 72.);
        self.label(31., 31., 273., "Раздельное туннелирование", 13., FG, true);
        self.icon_action(Face::new(211., 25., 30., 34.), 18., "CircleQuestionMark", "split-help");
        self.sub(
            31.,
            56.,
            407.,
            "Когда выключено, все приложения идут через VPN.",
        );
        self.toggle(
            VPN_SWITCH_X,
            37.,
            split,
            if split {
                "route:all"
            } else if p.direct_selected {
                "route:except"
            } else {
                "route:only"
            },
        );
        if !split {
            self.routing_help();
            return if self.ui.scene.split_hint { 224. } else { 96. };
        }
        self.surface(17., 94., 447., 42., 20., BG, 1., LINE);
        let rail = Face::new(20., 98., 441., 34.);
        let group = "routing-mode";
        let items = [
            ("route:except", "Напрямую", p.mode == Mode::ExceptSelected),
            ("route:only", "Через VPN", p.mode == Mode::OnlySelected),
        ];
        let option = |i: usize| Face::new(rail.x + i as f32 * 221., rail.y, 220., rail.h);
        let lens = items.iter().position(|item| item.2)
            .map(|i| self.select_face(group, rail, option(i), true));
        for (i, (key, text, _)) in items.into_iter().enumerate() {
            let face = option(i);
            self.actions.before_ink(key, self.els.len());
            self.choice_ink(face, text, 12.5, TEXT, ON_GLASS_BLUE, lens, false);
            self.hit_choice(group, rail, face, face, key);
        }
        self.field_box(
            17.,
            145.,
            447.,
            40.,
            "Найти приложение или .exe",
            "findsettings",
            false,
        );
        self.icon_action(Face::new(303., 193., 33., 36.), 17., "RefreshCw", "refresh-apps");
        self.outline(341., 197., 123., 28., "+ Добавить .exe", "find-exe");
        let h = self.height - 342.;
        self.surface(17., 234., 447., h, 16., CARD, 1., LINE);
        let mut names = p.applications.clone();
        let needle = u.search.to_lowercase();
        let mut loaded = std::collections::BTreeSet::new();
        for exe in u
            .connections
            .iter()
            .map(|(exe, _, _)| exe)
            .chain(&u.running)
        {
            if crate::routing::app_name(exe) && !names.iter().any(|n| n.eq_ignore_ascii_case(exe)) {
                loaded.insert(exe.clone());
            }
        }
        names.extend(loaded);
        let parent = self.clip_start();
        let mut y = 0.;
        for name in names
            .into_iter()
            .filter(|n| n.to_lowercase().contains(&needle))
        {
            let selected = p.applications.iter().any(|n| n.eq_ignore_ascii_case(&name));
            if y > 0. {
                self.line(12., y, 403.)
            }
            let opened = u.scene.family.name == name;
            self.icon_action(
                Face::new(0., y, 38., 40.), 17.,
                if opened { "ChevronDown" } else { "ChevronRight" },
                format!("tree:{name}"),
            );
            self.application_icon(42., y + 10., 20., &name);
            self.label(71., y + 10., 281., name.clone(), 13., FG, true);
            let k = format!("route:{name}");
            self.toggle(VPN_SWITCH_X - 23., y + 7., selected, &k);
            self.hit_face(Face::new(38., y, 328., 40.), Face::new(3., y + 2., 423., 36.), 14., k);
            y += 41.;
            if opened {
                y = self.family_details(y)
            }
        }
        if y == 0. {
            self.body(
                16.,
                13.,
                393.,
                49.,
                if needle.is_empty() {
                    "Загрузка приложений…"
                } else {
                    "Введите полное имя .exe или выберите файл через «Добавить .exe»."
                },
            );
        }
        self.clip_end(parent, 23., 240., 435., h - 12., y + 6., "side-apps");
        self.routing_help();
        234. + h + 4.
    }
    fn rules_panel(&mut self) -> f32 {
        let u = self.ui;
        let p = Plan::from_settings(&u.conf);
        self.sub(17., 14., 371., "Маршрутизация подписки");
        self.card(17., 38., 437., 147.);
        self.title(31., 53., 313., "Использовать правила подписки");
        self.toggle(VPN_SWITCH_X, 50., u.flag("useRouting"), "flag:useRouting");
        let label = u
            .account
            .as_ref()
            .and_then(|a| a.rules())
            .map(|r| r.name.clone())
            .unwrap_or("Профиль не добавлен".into());
        self.sub(31., 77., 387., label);
        if p.guarded() {
            self.sub(31., 98., 404., "Киллсвитч запрещает прямые исключения.")
        }
        self.outline(31., 137., 241., 31., "Импорт HAPP из буфера", "importhapp");
        if u.account.as_ref().is_some_and(|a| a.imported.is_some()) {
            self.outline(280., 137., 160., 31., "Удалить профиль", "removehapp")
        }
        self.sub(17., 202., 408., "Локальные правила");
        let mut y = 226.;
        for (group, name, rules) in [
            ("direct", "Напрямую", p.direct),
            ("proxy", "Через VPN", p.proxy),
            ("block", "Блокировать", p.block),
        ] {
            if p.mode == Mode::OnlySelected && group != "block" {
                continue;
            }
            self.card(17., y, 437., 105.);
            self.title(31., y + 9., 394., format!("{name}  ·  {}", rules.len()));
            self.sub(
                31.,
                y + 33.,
                396.,
                if rules.is_empty() {
                    "Нет правил".to_owned()
                } else {
                    rules.join(", ")
                },
            );
            for (x, w, text, suffix) in [
                (31., 153., "Добавить из буфера", "add"),
                (192., 120., "Копировать", "copy"),
                (320., 120., "Очистить", "clear"),
            ] {
                self.outline(x, y + 60., w, 30., text, &format!("rules-{group}-{suffix}"))
            }
            y += 116.;
        }
        self.outline(
            17.,
            y,
            437.,
            34.,
            if u.validating {
                "Проверка…"
            } else {
                "Проверить конфигурацию"
            },
            "validate",
        );
        y + 46.
    }
}
