// The navigation rail and settings search refer to the same scroll view.
// Offsets are measured in layout units as groups are added, including optional rows.
struct SettingRow {
    icon: &'static str,
    text: &'static str,
    hint: &'static str,
    action: &'static str,
    height: f32,
}
fn setting(
    icon: &'static str,
    text: &'static str,
    hint: &'static str,
    action: &'static str,
    height: f32,
) -> SettingRow {
    SettingRow {
        icon,
        text,
        hint,
        action,
        height,
    }
}
impl Board<'_, '_, '_> {
    fn selector_caption(&mut self, x: f32, y: f32, selected: bool, key: &str) {
        if selected {
            self.glass_control(x, y, 113., 20., true, 1.);
            self.glyph(x + 8., y + 3., 14., "CircleCheck", ON_GLASS_BLUE, 1.);
            self.label(
                x + 27.,
                y + 1.,
                86.,
                "Используется",
                12.,
                ON_GLASS_BLUE,
                true,
            );
        } else {
            self.outline(x, y, 98., 21., "Переключить", key)
        }
    }
    fn generation_choice(&mut self, y: f32) -> f32 {
        let generation = self.ui.conf["zapretGeneration"].as_u64().unwrap_or(1);
        self.section(24., y, "ZAPRET");
        self.card(16., y + 22., 318., 108.);
        self.two_cards("generation", y + 27., 4., 61., 16., generation == 1);
        for (x, n, key) in [(21., 2, "gen2"), (176., 1, "gen1")] {
            let active = generation == n;
            self.glyph(
                x + 37.,
                y + 35.,
                17.,
                "Layers",
                if active {
                    if self.ui.flag("light") { 0x2656ff } else { FG }
                } else {
                    TEXT
                },
                1.,
            );
            self.title(x + 60., y + 34., 89., format!("Zapret {n}"));
            self.selector_caption(x + if active { 19. } else { 27. }, y + 59., active, key);
            let item = Face::new(x, y + 27., 151., 61.);
            let anchor = (self.actions.rail("generation"), x - 21., item.w);
            self.action_region(item, item, 16., key.into(), Some(anchor))
        }
        let status = if self
            .ui
            .extra
            .active
            .as_ref()
            .is_some_and(|c| c.v2 == (generation == 2))
        {
            format!("Zapret {generation}  ·  работает")
        } else if self.ui.scene.installed[(generation == 2) as usize] {
            format!("Zapret {generation}  ·  в комплекте")
        } else {
            "Zapret не установлен".to_owned()
        };
        self.sub(33., y + 98., 285., status);
        y + 145.
    }
    fn theme_choice(&mut self, top: f32) -> f32 {
        use crate::glass_backdrop::{Material, Style, Tint};
        let u = self.ui;
        let style = Style::from_settings(&u.conf);
        let env = u.scene.glass_environment;
        let requested = style.material;
        let active = u.scene.glass_active;
        let note = if requested == Material::Original {
            "Фирменный градиент без прозрачности"
        } else if active == Material::Original {
            if u.flag("lowQuality") || u.flag("reduceMotion") {
                "Эффект приостановлен для экономии"
            } else if env.contrast {
                "Включена контрастная тема Windows"
            } else if env.saving {
                "Включена экономия энергии Windows"
            } else if !env.effects {
                "Включите прозрачность в Windows"
            } else {
                "Эффект недоступен в этом сеансе"
            }
        } else if active == Material::Wallpaper {
            "Оттенок обоев рабочего стола"
        } else {
            "Цвет меняется вместе с окнами позади"
        };
        self.section(24., top, "ОФОРМЛЕНИЕ");
        self.icon(31., top + 31., 21., "Palette");
        self.title(65., top + 22., 263., "Тема и фон");
        self.sub(65., top + 43., 263., note);
        self.card(16., top + 70., 318., 168.);
        self.two_cards("theme", top + 75., 5., 59., 15., style.light);
        for (x, light, title, key) in [
            (21., false, "Тёмная", "theme-dark"),
            (177., true, "Светлая", "theme-light"),
        ] {
            let selected = style.light == light;
            self.actions.before_ink(key, self.els.len());
            self.theme_sample(x + 9., top + 84., light, false);
            if selected {
                self.glass_control(x + 48., top + 108., 19., 19., true, 1.);
                self.face_glyph(
                    Face::new(x + 48., top + 108., 19., 19.),
                    15.,
                    "CircleCheck",
                    ON_GLASS_BLUE,
                    1.,
                );
            }
            self.strong(x + 72., top + 94., 70., title, 13., FG);
            let item = Face::new(x, top + 75., 151., 59.);
            let anchor = (self.actions.rail("theme"), x - 21., item.w);
            self.action_region(item, item, 15., key.into(), Some(anchor));
        }
        let material = [
            ("Живой", requested == Material::Live, "glass-live"),
            ("Обои", requested == Material::Wallpaper, "glass-wallpaper"),
            ("Обычный", requested == Material::Original, "glass-original"),
        ];
        let tint = [
            ("Лёгкая", style.tint == Tint::Clear, "tint-clear"),
            ("Средняя", style.tint == Tint::Balanced, "tint-balanced"),
            ("Высокая", style.tint == Tint::Dense, "tint-dense"),
        ];
        for (y, caption, items, enabled) in [
            (top + 141., "Фон", material, true),
            (top + 188., "Плотность", tint, active != Material::Original),
        ] {
            self.label(
                28.,
                y + 10.,
                78.,
                caption,
                12.5,
                if enabled { FG } else { TEXT },
                true,
            );
            self.segment_rail(105., y, 222.);
            let group = items[0].2;
            let rail = Face::new(109., y + 4., 214., 32.);
            let width = rail.w / 3.;
            let option = |i: usize| Face::new(rail.x + i as f32 * width, rail.y, width, rail.h);
            let lens = items.iter().position(|item| item.1 && enabled)
                .map(|i| self.select_face(group, rail, option(i), true));
            for (i, (name, _, key)) in items.into_iter().enumerate() {
                let face = option(i);
                self.actions.before_ink(key, self.els.len());
                self.choice_ink(face, name, 12., TEXT, ON_GLASS_BLUE, lens, false);
                if enabled {
                    self.hit_choice(group, rail, Face::new(face.x, y + 3., width, 34.), face, key);
                }
            }
        }
        top + 246.
    }
    fn home_preferences(&mut self, mut top: f32) -> f32 {
        let u = self.ui;
        let needle = u.search.trim().to_lowercase();
        if "карта подключений положение пк город адрес местоположение указать на карте через windows"
            .contains(&needle)
        {
            self.section(24., top, "КАРТА ПОДКЛЮЧЕНИЙ");
            self.card(16., top + 22., 318., 151.);
            self.title(33., top + 34., 282., "Положение ПК на карте");
            let city = u.conf["cityLabel"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(if u.conf["pinX"].is_number() {
                    "Точка на карте"
                } else {
                    "Москва (по умолчанию)"
                });
            self.field_surface(33., top + 68., 200., 32., false);
            self.mark_ink("cities");
            self.label(47., top + 74., 151., city.to_owned(), 12.5, FG, false);
            self.face_glyph(Face::new(199., top + 68., 32., 32.), 17., "ChevronDown", TEXT, 1.);
            self.hit_round(33., top + 68., 200., 32., 16., "cities");
            self.outline(240., top + 68., 77., 32., "Выбрать", "cities");
            self.outline(33., top + 122., 139., 32., "Указать на карте", "place");
            self.outline(179., top + 122., 138., 32., "Через Windows", "windows-location");
            top += 194.;
        }
        if "запуск сервисов режим быстро полностью сценарий запуска сценарии vpn zapret tgwsproxy socks5 действия программы сайты выключение остановка".contains(&needle) {
            self.section(24., top, "ЗАПУСК СЕРВИСОВ");
            self.card(16., top + 22., 318., 162.);
            let full = u.flag("fullMode");
            self.segments(29., top + 35., 292., &["Быстро", "Полностью"], full as usize, "launch-mode-");
            self.sub(33., top + 83., 286., if full {
                "Сначала проверить сеть и компоненты"
            } else {
                "Сразу запустить выбранные сервисы"
            });
            self.line(31., top + 114., 287.);
            self.icon(31., top + 138., 20., "Workflow");
            self.title(65., top + 125., 235., "Сценарии");
            self.sub(65., top + 148., 235., "VPN, Zapret, TgWsProxy и SOCKS5");
            self.icon(304., top + 142., 13., "ChevronRight");
            self.hit_round(20., top + 116., 310., 63., 16., "scenario");
            top += 206.;
        }
        top
    }
    fn settings_group(&mut self, mut y: f32, title: &str, rows: &[SettingRow]) -> f32 {
        let u = self.ui;
        let needle = u.search.to_lowercase();
        let filtered: Vec<_> = rows
            .iter()
            .filter(|row| {
                needle.is_empty()
                    || format!("{} {} {}", title, row.text, row.hint)
                        .replace('\n', " ")
                        .to_lowercase()
                        .contains(&needle)
            })
            .collect();
        if filtered.is_empty() {
            return y;
        }
        if !title.is_empty() {
            self.section(24., y, title);
            y += 22.;
        }
        self.card(
            16.,
            y,
            318.,
            filtered
                .iter()
                .map(|r| {
                    r.height
                        + if r.action == "about-inline" && u.scene.about_open {
                            240.
                        } else if r.action == "audio:setup" {
                            u.scene.audio.height()
                        } else {
                            0.
                        }
                })
                .sum::<f32>()
                + 8.,
        );
        y += 4.;
        for (i, r) in filtered.iter().enumerate() {
            let h = r.height;
            if i > 0 && r.icon != "branch" && r.action != "generation" {
                self.line(31., y, 288.)
            }
            let selected = r
                .action
                .strip_prefix("flag:")
                .map(|k| u.flag(k))
                .or_else(|| {
                    (r.action == "startup-change").then_some(u.extra.desk.autorun.unwrap_or(false))
                });
            let color = if r.action == "reset-settings" {
                0xef4444
            } else {
                FG
            };
            self.mark_ink(if r.action == "updates" && r.icon == "Info" { "versions" } else { r.action });
            let text_width = if selected.is_some() { 207. } else { 236. };
            let mut title_height = if r.text.contains('\n') { 37. } else { 19. };
            if r.hint.is_empty() && h < 45. {
                title_height = 18.
            }
            let sy = if r.hint.is_empty() {
                y + (h - title_height) / 2.
            } else {
                y + (h
                    - title_height
                    - if h >= 112. {
                        68.
                    } else if h >= 85. && title_height < 30. || h >= 98. {
                        51.
                    } else if h >= 64. {
                        35.
                    } else {
                        18.
                    })
                    / 2.
            };
            if r.icon == "branch" {
                self.panel(41., y, 1.5, h / 2., 0., 0x42424a);
                self.panel(42., y + h / 2., 14., 1.5, 0.7, 0x42424a);
            } else {
                if r.icon == "Snowflake" {
                    self.decorative(20., y + h / 2. - 21., 42., 42., 0x60a5fa, 0.22);
                }
                self.glyph(
                    30.,
                    y + h / 2. - 11.,
                    22.,
                    r.icon,
                    if r.icon == "Snowflake" {
                        0x60a5fa
                    } else if color == FG {
                        TEXT
                    } else {
                        color
                    },
                    1.,
                );
            }
            let title = if r.action == "updates" && r.icon == "Info" {
                "Nespamfix Rust 1.2.1.413"
            } else {
                r.text
            };
            for (j, line) in title.split('\n').enumerate() {
                self.label(
                    65.,
                    sy + j as f32 * 18.5,
                    text_width,
                    line,
                    if line.starts_with("Запускать ") {
                        13.8
                    } else {
                        14.
                    },
                    color,
                    true,
                );
            }
            if !r.hint.is_empty() {
                self.body(
                    65.,
                    sy + title_height + 1.,
                    text_width,
                    (y + h - sy - title_height - 2.).max(17.),
                    r.hint,
                )
            }
            if let Some(on) = selected {
                self.hit_row(17., y, 317., h, 250., r.action);
                self.toggle(275., y + (h - 26.) / 2., on, r.action);
            } else if r.action == "updates" && r.icon == "Info" {
                self.hit_row(17., y, 317., h, 200., "versions");
                self.solid(227., y + (h - 27.) / 2., 92., 27., "Проверить", r.action)
            } else {
                if r.action == "about-inline" && u.scene.about_open
                    || r.action == "audio:setup" && u.scene.audio.open
                {
                    self.icon(304., y + (h - 14.) / 2., 14., "ChevronUp");
                } else {
                    self.icon(
                        304.,
                        y + (h - 14.) / 2.,
                        14.,
                        if matches!(r.action, "about-inline" | "audio:setup") {
                            "ChevronDown"
                        } else {
                            "ChevronRight"
                        },
                    );
                }
                self.hit_row(17., y, 317., h, 317., r.action)
            }
            y += h;
            if r.action == "audio:setup" && u.scene.audio.open {
                y = self.sound_setup(y)
            }
            if r.action == "about-inline" && u.scene.about_open {
                let mut text_y = y + 1.;
                for line in [
                    "NetFix сделал rupleide, чтобы обход блокировок",
                    "на Windows настраивался в пару нажатий.",
                    "Интерфейс, логика и дизайн - авторская работа.",
                    "",
                    "Zapret и TgWsProxy - инструменты",
                    "разработчика Flowseal. NetFix не претендует на",
                    "их авторство и использует их как основу.",
                    "Заслуга обхода блокировок принадлежит ему.",
                    "",
                    "В Telegram-канале @NetFixRuBi выходят новые",
                    "обходы и новости об обновлениях Zapret,",
                    "TgWsProxy и NetFix.",
                    "",
                    "Есть и NetFix Mobile, для телефонов и Smart TV",
                    "на Android.",
                ] {
                    if line.is_empty() {
                        text_y += 8.;
                        continue;
                    }
                    self.label(35., text_y, 284., line, 12.25, TEXT, false);
                    text_y += 16.7;
                }
                y += 240.;
            }
        }
        y + 21.
    }
    fn settings(&mut self, _section: usize) -> f32 {
        let u = self.ui;
        self.field_box(
            16.,
            14.,
            318.,
            44.,
            "Поиск по настройкам",
            "findsettings",
            true,
        );
        let filter = !u.search.is_empty();
        let mut top = 72.;
        let mut offsets = [0.; 6];
        if !filter || "zapret zapret 1 zapret 2 поколение".contains(&u.search.to_lowercase())
        {
            top = self.generation_choice(top);
        }
        top = self.settings_group(
            top,
            "КОМПОНЕНТЫ",
            &[
                setting(
                    "Layers",
                    "Использовать Zapret",
                    "",
                    "flag:enableZapret",
                    47.,
                ),
                setting(
                    "TelegramLogoIcon",
                    "Использовать TgWsProxy",
                    "",
                    "flag:enableTgWsProxy",
                    47.,
                ),
                setting(
                    "branch",
                    "Не открывать окно\nподключения в Telegram",
                    "",
                    "flag:noTelegramWindow",
                    52.,
                ),
                setting("Shield", "Использовать VPN", "", "flag:enableVpn", 47.),
                setting(
                    "Shield",
                    "Уведомлять об остановке\nZapret",
                    "Показать сообщение, если процесс неожиданно завершился",
                    "flag:notifyZapExit",
                    87.,
                ),
                setting(
                    "Bell",
                    "Уведомления об обновлении\nTgWsProxy",
                    "",
                    "flag:tgWsProxyCheckUpdates",
                    52.,
                ),
                setting(
                    "Cloud",
                    "Выключить TLS для CF-\nпрокси в TgWsProxy",
                    "Для подключения Telegram. Изменение вступит в силу после перезапуска прокси.",
                    "flag:tgNoTls",
                    98.,
                ),
            ],
        );
        offsets[1] = top;
        top = self.settings_group(
            top,
            "ЗАПУСК",
            &[
                setting(
                    "LayoutGrid",
                    "Запускать Nespamfix вместе с\nWindows",
                    "",
                    "startup-change",
                    52.,
                ),
                setting(
                    "Layers",
                    "Запускать Zapret как\nслужбу Windows",
                    "",
                    "flag:zapretBoot",
                    52.,
                ),
                setting(
                    "TelegramLogoIcon",
                    "Запускать TgWsProxy вместе с\nWindows",
                    "",
                    "flag:startTelegram",
                    52.,
                ),
                setting(
                    "Shield",
                    "Запускать VPN вместе с\nWindows",
                    "",
                    "flag:startVpn",
                    52.,
                ),
                setting(
                    "Power",
                    "Параметры запуска",
                    "Компоненты при входе и запуск в трее",
                    "startup",
                    67.,
                ),
            ],
        );
        offsets[2] = top;
        if !filter || "тема оформления тёмная светлая фон прозрачность стекло живой обои плотность размытие".contains(&u.search.to_lowercase())
        {
            top = self.theme_choice(top);
        }
        top = self.settings_group(
            top,
            "",
            &[
                setting(
                    "Snowflake",
                    "Новогодняя атмосфера",
                    "Снег, гирлянда, шары и Санта на карте. Включается с 15 декабря по 14 января",
                    "flag:newYearAtmosphere",
                    86.,
                ),
                setting(
                    "Download",
                    "Проверять обновления\nNespamfix при запуске",
                    "При запуске проверять Nespamfix, Zapret и TgWsProxy. Устанавливать обновления можно вручную.",
                    "flag:checkAppUpdates",
                    104.,
                ),
                setting(
                    "Maximize2",
                    "Запоминать размер окна",
                    "Nespamfix откроется того же размера и на том же месте",
                    "flag:rememberWindow",
                    69.,
                ),
                setting(
                    "RotateCcw",
                    "Сбросить размер окна",
                    "Вернуть стандартный размер 880 × 680",
                    "reset-window",
                    59.,
                ),
                setting(
                    "Globe",
                    "Смена DNS из трея",
                    "Список DNS-серверов в меню значка у часов",
                    "flag:trayDns",
                    70.,
                ),
                setting(
                    "Volume2",
                    "Звуки интерфейса",
                    "Тихие звуки кнопок, переключателей, раскрытия списков и ошибок",
                    "flag:soundsEnabled",
                    85.,
                ),
                setting("branch", "Настроить звуки", "", "audio:setup", 46.),
                setting(
                    "DiscordLogoIcon",
                    "Статус в Discord",
                    "Показывает в профиле, что вы в Nespamfix или в игре",
                    "flag:discordRpc",
                    69.,
                ),
                setting(
                    "List",
                    "Показывать последнее\nсобытие в строке лога",
                    "",
                    "flag:showActivityFeed",
                    52.,
                ),
                setting(
                    "Zap",
                    "Максимальная
производительность",
                    "Без прозрачности и анимации. Замер скорости только вручную.",
                    "flag:reduceMotion",
                    121.,
                ),
                setting(
                    "Gauge",
                    "Экономить видеокарту",
                    "Реже обновлять фон и отключить прозрачность окна",
                    "flag:lowQuality",
                    69.,
                ),
                setting(
                    "Wifi",
                    "Считать сеть рабочей, даже\nесли проверка не прошла",
                    "",
                    "flag:assumeNetwork",
                    52.,
                ),
                setting(
                    "Bell",
                    "Напоминать про сервисы при\nпроверке",
                    "",
                    "flag:remindServices",
                    52.,
                ),
                setting("CircleAlert","Предупреждать о конфликте\nсетевых программ","","flag:showConflictWarning",52.),
                setting(
                    "MousePointer2",
                    "След за мышью",
                    "Нули и единицы тянутся за курсором, по клику расходятся волны",
                    "flag:mouseTrail",
                    85.,
                ),
            ],
        );
        offsets[3] = top;
        top = self.home_preferences(top);
        offsets[4] = top;
        top = self.settings_group(
            top,
            "ДАННЫЕ",
            &[
                setting(
                    "Globe",
                    "Проверка сайтов",
                    "Что открывается прямо сейчас",
                    "site-check",
                    59.,
                ),
                setting(
                    "FileText",
                    if u.collecting_report() {
                        "Отменить сбор отчёта"
                    } else {
                        "Отчёт для поддержки"
                    },
                    if u.collecting_report() {
                        "Идёт проверка сайтов и изображений Steam"
                    } else {
                        "Файл без ключей и адресов серверов"
                    },
                    "support-report",
                    59.,
                ),
                setting("Upload", "Экспорт данных", "", "backup", 47.),
                setting("Download", "Импорт данных", "", "restore", 47.),
                setting("RotateCcw", "Пройти знакомство заново", "", "welcome", 47.),
                setting("Trash", "Сбросить все настройки", "", "reset-settings", 47.),
                setting("LogOut", "Выйти из Nespamfix", "", "quit-client", 47.),
            ],
        );
        offsets[5] = top;
        if crate::classic::root().is_some() {
            top = self.settings_group(top, "ВЕРСИЯ ПРИЛОЖЕНИЯ", &[
                setting("RotateCcw", "Вернуться к Classic", "Перенести текущие настройки и выйти", "return-classic", 59.),
                setting("Download", "Проверить обновления Rust", "Установить новую версию с сохранением настроек", "updates", 59.),
            ]);
        }
        top = self.settings_group(
            top,
            "О NESPAMFIX",
            &[
                setting("Info", "Nespamfix Rust 1.2.1.413", "", "updates", 47.),
                setting(
                    "ExternalLink",
                    "Nespamfix на GitHub",
                    "Исходный код и обновления",
                    "web-fork",
                    47.,
                ),
                setting(
                    "ExternalLink",
                    "Оригинальный NetFix на GitHub",
                    "",
                    "web-original",
                    47.,
                ),
                setting("ExternalLink", "NetFix Mobile", "", "web-mobile", 47.),
                setting("ExternalLink", "Zapret на GitHub", "", "web-zapret", 47.),
                setting("ExternalLink", "TgWsProxy на GitHub", "", "web-tg", 47.),
                setting("FileText", "О проекте и авторах", "", "about-inline", 47.),
            ],
        );
        if !filter || "поддержать проект".contains(&u.search.to_lowercase()) {
            top -= 4.;
            self.action_glass(16., top, 318., 34., true, 1., "support-project");
            self.art_at(104., top + 9., 16., 16., "inkHeart", 1.);
            self.label(
                128.,
                top + 8.,
                185.,
                "Поддержать проект",
                12.5,
                ON_GLASS_BLUE,
                true,
            );
            self.hit_round(16., top, 318., 34., 17., "support-project");
            top += 53.;
        }
        top = self.settings_group(
            top,
            "ЭКСПЕРИМЕНТАЛЬНОЕ",
            &[
                setting("RotateCcw","Автопочинка стратегии","Проверяет Discord и YouTube раз в 3 минуты. При повторном сбое пробует стратегию из истории.","flag:watchStrategy",106.),
                setting("FlaskConical","Автогенерация 2.0","Найти стабильные стратегии и сравнить результаты","generation",69.),
            ],
        );
        if !filter
            || "telegram-канал netfix новые обходы и обновления открыть телеграм"
                .contains(&u.search.to_lowercase())
        {
            self.card(16., top, 318., 66.);
            self.icon(31., top + 23., 20., "TelegramLogoIcon");
            self.title(65., top + 14., 181., "Telegram-канал NetFix");
            self.sub(65., top + 34., 185., "Новые обходы и обновления");
            self.outline(248., top + 17., 75., 32., "Открыть", "web-community");
            top += 71.;
        }
        if !filter {
            u.scene.sections.set(offsets);
        }
        if top == 72. {
            self.sub(32., 95., 299., "Ничего не найдено")
        }
        top + 23.
    }
}
