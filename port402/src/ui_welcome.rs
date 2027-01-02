// First-run wizard. Applying these choices only writes the Rust profile.
// The portable build includes the two Zapret trees and the Telegram proxy.
#[derive(Default)]
struct Welcome {
    screen: usize,
    theme: usize,
    system_light: bool,
    manual: bool,
    picking: bool,
    v2: bool,
    services: [bool; 3],
    busy: bool,
    results: Vec<(String, Result<(), String>)>,
}
impl Welcome {
    fn new(conf: &Value, cx: &App) -> Self {
        Self {
            theme: if conf["followSystem"]
                .as_bool()
                .unwrap_or(conf["light"].is_null())
            {
                0
            } else if conf["light"] == true {
                2
            } else {
                1
            },
            system_light: matches!(
                cx.window_appearance(),
                WindowAppearance::Light | WindowAppearance::VibrantLight
            ),
            services: ["enableZapret", "enableTgWsProxy", "enableVpn"]
                .map(|key| conf[key].as_bool().unwrap_or(true)),
            v2: conf["zapretGeneration"] != 1,
            ..Default::default()
        }
    }
    fn check(&mut self, tx: Sender<Event>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.results.clear();
        self.screen = 6;
        let v2 = self.v2;
        let [z, tg, vpn] = self.services;
        std::thread::spawn(move || {
            let mut rows = vec![];
            if z {
                rows.push((
                    if v2 { "Zapret 2" } else { "Zapret 1" }.into(),
                    zapret::verify(v2).map(|_| ()),
                ))
            }
            if tg {
                rows.push(("TgWsProxy".into(), crate::assets::verify_telegram()))
            }
            if vpn {
                rows.push(("VPN".into(), crate::assets::verify_vpn()))
            }
            let _ = tx.send(Event::Extra(ExtraEvent::Welcome(rows)));
        });
    }
}
impl Ui {
    fn start_welcome(&mut self, cx: &App) {
        if self.busy
            || self.vpn_active
            || self.port.is_some()
            || self.tg_owned
            || self.tg_busy
            || self.extra.working
            || self.extra.active.is_some()
            || self.scene.welcome.busy
        {
            self.log("Сначала завершите операции и отключите компоненты Rust");
            return;
        }
        self.scene.welcome = Welcome::new(&self.conf, cx);
        self.show(Side::Tool(Tool::Welcome))
    }
    fn wizard_action(&mut self, key: &str) {
        let s = &mut self.scene.welcome;
        if s.busy {
            return;
        }
        match key {
            "setup-next" => match s.screen {
                5 if s.manual && !s.picking => s.picking = true,
                5 => s.check(self.tx.clone()),
                6 if s.results.iter().any(|r| r.1.is_err()) => s.check(self.tx.clone()),
                7 => {
                    let [z, tg, vpn] = s.services;
                    for (k, on) in [
                        ("enableZapret", z),
                        ("enableTgWsProxy", tg),
                        ("enableVpn", vpn),
                    ] {
                        self.conf[k] = json!(on)
                    }
                    zapret::generation(&mut self.conf, s.v2);
                    self.conf["light"] = json!(s.theme == 2 || s.theme == 0 && s.system_light);
                    self.conf["followSystem"] = json!(s.theme == 0);
                    self.conf["configured"] = json!(true);
                    self.save();
                    self.go(Page::Home);
                    self.startup_check();
                    self.log("Настройка завершена")
                }
                _ => s.screen += 1,
            },
            "setup-back" => {
                if s.screen == 5 && s.picking {
                    s.picking = false
                } else if s.screen > 0 {
                    s.screen -= 1
                } else if self.conf["configured"] == true {
                    self.show(Side::Off)
                }
            }
            "setup-auto" => {
                s.manual = false;
                s.picking = false;
                s.services = [true, true, true]
            }
            "setup-manual" => s.manual = true,
            "setup-theme-0" => s.theme = 0,
            "setup-theme-1" => s.theme = 1,
            "setup-theme-2" => s.theme = 2,
            "setup-z2" | "setup-version-0" => s.v2 = true,
            "setup-z1" | "setup-version-1" => s.v2 = false,
            "setup-service-0" | "setup-service-1" | "setup-service-2" => {
                let i = (key.as_bytes()[14] - b'0') as usize;
                if !s.services[i] || s.services.iter().filter(|v| **v).count() > 1 {
                    s.services[i] = !s.services[i]
                }
            }
            _ => {}
        }
    }
}
impl Board<'_, '_, '_> {
    fn wizard_icon(&mut self, cx: f32, y: f32, icon: &str, big: bool) {
        let scale = if big { 1. } else { 0.66 };
        for r in [111., 80., 48.] {
            let r = r * scale;
            self.surface(
                cx - r,
                y - r,
                2. * r,
                2. * r,
                r,
                CARD,
                0.,
                if self.ui.flag("light") {
                    LINE
                } else if r < 37. {
                    0x222222
                } else {
                    0x292929
                },
            );
        }
        if big {
            let t = if self.ui.flag("reduceMotion") {
                0.
            } else {
                self.ui.scene.started.elapsed().as_secs_f32()
            };
            for (i, key) in ["Globe", "TelegramLogoIcon", "DiscordLogoIcon"]
                .into_iter()
                .enumerate()
            {
                let a = -2.618 + i as f32 * std::f32::consts::TAU / 3.;
                let x = cx + 80. * a.cos();
                let top = y + 80. * a.sin();
                let lit = (t * 1.6 + i as f32 * 2.0944).sin() * 0.16 + 0.58;
                let origin = (cx, y);
                self.add(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let mut line = PathBuilder::stroke(px(1.3));
                            line.move_to(point(
                                bounds.origin.x + px(origin.0),
                                bounds.origin.y + px(origin.1),
                            ));
                            line.line_to(point(bounds.origin.x + px(x), bounds.origin.y + px(top)));
                            if let Ok(path) = line.build() {
                                w.paint_path(path, rgba(0x85859700 + (lit * 255.) as u32))
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                );
                self.surface(x - 20., top - 20., 40., 40., 20., CARD, 1., LINE);
                self.glyph(x - 10., top - 10., 20., key, FG, 1.);
            }
            self.panel(
                cx - 38.,
                y - 38.,
                76.,
                76.,
                38.,
                if self.ui.flag("light") {
                    0x118348
                } else {
                    0x1c8045
                },
            );
        }
        let r = if big { 36. } else { 28. };
        let size = if big { 32. } else { 26. };
        self.surface(cx - r, y - r, 2. * r, 2. * r, r, CARD, 1., LINE);
        self.glyph(
            cx - size / 2.,
            y - size / 2.,
            size,
            icon,
            if big { GREEN } else { FG },
            1.,
        );
        if icon == "Shield" {
            self.glyph(cx - 5., y - 5., 10., "Check", GREEN, 1.)
        }
    }
    fn wizard_option(
        &mut self,
        x: f32,
        y: f32,
        h: f32,
        icon: &str,
        title: &str,
        description: &str,
        action: &str,
        selected: bool,
    ) {
        let light = self.ui.flag("light");
        self.choice_plate(x, y, 480., h, 20., selected);
        let cy = y + h / 2.;
        let text_x = if icon.starts_with("theme") {
            let dark = icon == "theme1";
            let divided = icon == "theme0";
            self.theme_sample(x + 19., cy - 20., !dark, divided);
            x + 88.
        } else {
            self.glass_control(x + 19., cy - 20., 40., 40., false, 1.);
            self.face_glyph(Face::new(x + 19., cy - 20., 40., 40.), 20., icon, FG, 1.);
            x + 72.
        };
        let ty = if h > 85. { y + 16. } else { y + 15. };
        self.label(text_x, ty, 343., title.to_owned(), 15., FG, true);
        self.body(
            text_x,
            ty + 22.,
            x + 437. - text_x,
            h - ty + y - 22.,
            description.to_owned(),
        );
        if title == "Zapret 2" {
            self.add(
                rect(text_x + 66., ty - 1., 94., 20.)
                    .rounded(px(9.))
                    .bg(self.ink(GREEN, 0.12)),
            );
            self.center(
                text_x + 67.,
                ty,
                92.,
                "Рекомендуется",
                11.,
                GREEN,
                FontWeight::SEMIBOLD,
            );
        }
        if selected {
            self.panel(x + 444., y + 14., 22., 22., 11., FG);
            self.glyph(
                x + 449.,
                y + 19.,
                12.,
                "Check",
                if light { 0xffffff } else { 0x1c2024 },
                1.,
            );
        }
        if !action.is_empty() {
            self.hit_round(x, y, 480., h, 20., action.to_owned())
        }
    }
    fn wizard(&mut self) {
        let s = &self.ui.scene.welcome;
        let step = s.screen;
        let cx = self.width / 2.;
        let x = cx - 240.;
        let dy = (self.height - 680.) / 2.;
        self.add(
            rect(0., 0., self.width, 58.)
                .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move()),
        );
        self.decorative(
            self.width - 216.,
            -205.,
            410.,
            418.,
            if step == 0 { GREEN } else { 0xffffff },
            if step == 0 { 0.095 } else { 0.045 },
        );
        for i in 0..8 {
            self.panel(
                cx - 180. + i as f32 * 45.65,
                28.,
                40.5,
                4.,
                2.,
                if i < step {
                    TEXT
                } else if i == step {
                    FG
                } else if self.ui.flag("light") {
                    LINE
                } else {
                    0x414141
                },
            )
        }
        let failed = s.results.iter().any(|r| r.1.is_err());
        let (hero, icon, head, title, hint, button, next) = match step {
            0 => (
                260.,
                "Zap",
                397.,
                "Добро пожаловать в Nespamfix",
                "Настроим доступ к сайтам и Telegram на этом компьютере. Это\nзаймёт пару минут.",
                510.,
                "Начать настройку",
            ),
            1 => (
                174.,
                "Globe",
                263.,
                "Что настроит Nespamfix",
                "Два компонента, каждый отвечает за своё.",
                559.,
                "Продолжить",
            ),
            2 => (
                134.,
                "Shield",
                223.,
                "Что важно знать",
                "Коротко о правах и приватности.",
                599.,
                "Продолжить",
            ),
            3 => (
                118.,
                "SunMoon",
                207.,
                "Тема оформления",
                "Тему можно сменить в настройках.",
                614.,
                "Продолжить",
            ),
            4 => (
                158.,
                "Download",
                247.,
                "Как установить компоненты?",
                "Компоненты уже в комплекте. Можно подключить все сразу\nили выбрать нужные.",
                574.,
                "Продолжить",
            ),
            5 if s.manual && !s.picking => (
                254.,
                "FolderOpen",
                342.,
                "Ручная настройка",
                "Выберите нужные компоненты и версию Zapret.\nВсе файлы уже в комплекте.",
                480.,
                "Начать",
            ),
            5 if s.manual => (
                127.,
                "FolderOpen",
                216.,
                "Ручная настройка",
                "Выберите компоненты. Изменить их можно в настройках.",
                604.,
                "Продолжить",
            ),
            5 => (
                179.,
                "Layers",
                268.,
                "Выберите версию Zapret",
                "Версию можно сменить в настройках.",
                554.,
                "Установить",
            ),
            6 => (
                162.,
                if failed { "TriangleAlert" } else { "Download" },
                251.,
                if failed {
                    "Проверьте файлы сборки"
                } else if s.busy {
                    "Проверка компонентов"
                } else {
                    "Компоненты готовы"
                },
                "Проверяем локальные файлы программы.",
                566.,
                if s.busy {
                    "Проверяем…"
                } else if failed {
                    "Повторить"
                } else {
                    "Продолжить"
                },
            ),
            _ => (
                178.,
                "CircleCheck",
                267.,
                "Всё готово",
                "Подключайте нужные сервисы с главной страницы.",
                547.,
                "Открыть Nespamfix",
            ),
        };
        self.wizard_icon(cx, dy + hero, icon, step == 0);
        self.center(
            x - 15.,
            head + dy,
            510.,
            title,
            27.6,
            FG,
            FontWeight::SEMIBOLD,
        );
        for (i, line) in hint.lines().enumerate() {
            self.center(
                x - 6.,
                head + 44. + dy + i as f32 * 21.,
                492.,
                line.to_owned(),
                14.,
                TEXT,
                FontWeight::NORMAL,
            )
        }
        match step {
            1 => {
                self.wizard_option(
                    x,
                    352. + dy,
                    93.,
                    "Globe",
                    "Сайты и приложения",
                    "Zapret помогает открывать сайты и приложения, например Discord и YouTube.",
                    "",
                    false,
                );
                self.wizard_option(
                    x,
                    457. + dy,
                    75.,
                    "TelegramLogoIcon",
                    "Telegram",
                    "Отдельный прокси помогает Telegram подключиться.",
                    "",
                    false,
                )
            }
            2 => {
                self.card(x, 312. + dy, 480., 193.);
                for (i,(key,t,body))in [
                    ("Shield","Права администратора","Они нужны для установки и запуска сетевых компонентов Windows."),
                    ("Eye","Приватность","Профиль Rust хранится отдельно. Программа не отправляет отчёты и журналы без вашего участия.")
                ].into_iter().enumerate(){
                    let top=332.+dy+i as f32*92.;
                    self.surface(x+21.,top,40.,40.,13.,0x303036,1.,LINE);
                    self.glyph(x+31.,top+10.,20.,key,FG,1.);
                    self.title(x+75.,top+1.,360.,t);
                    self.body(x+75.,top+24.,380.,47.,body);
                }
                self.line(x + 21., 408. + dy, 438.);
                for (i, (t, key)) in [
                    ("Исходный код Nespamfix на GitHub", "web-fork"),
                    ("Автор NetFix — rupleide", "web-author"),
                ]
                .into_iter()
                .enumerate()
                {
                    let y = 520. + dy + i as f32 * 30.;
                    self.center(x, y, 480., t, 13., TEXT, FontWeight::SEMIBOLD);
                    self.hit(x + 105., y - 3., 270., 26., key)
                }
            }
            3 => {
                let system = if s.system_light {
                    "Возьмёт тему Windows, сейчас там светлая. Потом её можно сменить в настройках."
                } else {
                    "Возьмёт тему Windows, сейчас там тёмная. Потом её можно сменить в настройках."
                };
                for (i, (y, h, name, desc)) in [
                    (296., 91., "Как в системе", system),
                    (399., 73., "Тёмная", "Спокойный тёмный вид."),
                    (
                        484.,
                        91.,
                        "Светлая",
                        "Для яркого освещения. Тема применится в конце настройки.",
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    self.wizard_option(
                        x,
                        y + dy,
                        h,
                        &format!("theme{i}"),
                        name,
                        desc,
                        &format!("setup-theme-{i}"),
                        s.theme == i,
                    )
                }
            }
            4 => {
                self.wizard_option(
                    x,
                    357. + dy,
                    73.,
                    "Download",
                    "Установить автоматически",
                    "Nespamfix проверит и подготовит компоненты.",
                    "setup-auto",
                    !s.manual,
                );
                self.wizard_option(
                    x,
                    442. + dy,
                    73.,
                    "FolderOpen",
                    "Выбрать компоненты вручную",
                    "Оставьте только те сервисы, которые вам нужны.",
                    "setup-manual",
                    s.manual,
                );
                self.center(
                    x,
                    530. + dy,
                    480.,
                    "Файлы уже в сборке, скачивание не требуется",
                    12.5,
                    TEXT,
                    FontWeight::NORMAL,
                );
            }
            5 if s.manual && !s.picking => {}
            5 if s.manual => {
                self.card(x, 308. + dy, 480., 176.);
                for (i, (name, icon)) in [
                    ("Zapret", "Layers"),
                    ("TgWsProxy", "TelegramLogoIcon"),
                    ("VPN", "Shield"),
                ]
                .into_iter()
                .enumerate()
                {
                    let y = 312. + dy + 55. * i as f32;
                    if i > 0 {
                        self.line(x + 20., y, 440.)
                    }
                    self.icon(x + 21., y + 17., 20., icon);
                    self.title(x + 56., y + 18., 305., name);
                    self.toggle(
                        x + 412.,
                        y + 14.,
                        s.services[i],
                        &format!("setup-service-{i}"),
                    )
                }
                if s.services[0] {
                    self.segments(
                        cx - 153.,
                        506. + dy,
                        306.,
                        &["Zapret 2", "Zapret 1"],
                        (!s.v2) as usize,
                        "setup-version-",
                    )
                }
            }
            5 => {
                self.wizard_option(
                    x,
                    357. + dy,
                    73.,
                    "Layers",
                    "Zapret 2",
                    "Новая версия с поддержкой Lua. Начните с неё.",
                    "setup-z2",
                    s.v2,
                );
                self.wizard_option(
                    x,
                    442. + dy,
                    73.,
                    "History",
                    "Zapret 1",
                    "Запасной вариант, если Zapret 2 у вас не заработает.",
                    "setup-z1",
                    !s.v2,
                )
            }
            6 | 7 => {
                let mut y = 343. + dy;
                for (name, result) in &s.results {
                    self.card(x, y, 480., 58.);
                    let c = if result.is_ok() { GREEN } else { 0xef4444 };
                    self.glyph(
                        x + 19.,
                        y + 19.,
                        20.,
                        if result.is_ok() {
                            "CircleCheck"
                        } else {
                            "CircleAlert"
                        },
                        c,
                        1.,
                    );
                    self.title(x + 56., y + 10., 382., name.clone());
                    self.sub(
                        x + 56.,
                        y + 29.,
                        405.,
                        result
                            .as_ref()
                            .map(|_| "Готов к запуску")
                            .unwrap_or_else(|e| e.as_str())
                            .to_owned(),
                    );
                    y += 64.
                }
            }
            _ => {}
        }
        let y = button + dy;
        self.action_glass(cx - 89., y, 178., 38., true, if s.busy { 0.65 } else { 1. }, if s.busy { "" } else { "setup-next" });
        self.button_caption(Face::new(cx - 89., y, 178., 38.), next, 14., ON_GLASS_BLUE);
        if !s.busy {
            self.hit_round(cx - 89., y, 178., 38., 19., "setup-next");
            if step > 0 || self.ui.conf["configured"] == true {
                self.center(
                    cx - 85.,
                    y + 49.,
                    170.,
                    if step > 0 {
                        "Назад"
                    } else {
                        "Отмена"
                    },
                    12.5,
                    TEXT,
                    FontWeight::SEMIBOLD,
                );
                self.hit(cx - 65., y + 42., 130., 23., "setup-back")
            }
        }
    }
}
