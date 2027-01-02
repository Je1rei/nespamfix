#[derive(Default)]
struct Details {
    log_tab: usize,
    proxy_tail: Vec<String>,
    proxy_at: Option<Instant>,
    monitor: Inspector,
    library: Vec<(usize, String, String)>,
    icons: std::collections::BTreeMap<(usize, String), &'static str>,
    from_library: bool,
}
impl Ui {
    fn journal(&self) -> Vec<&str> {
        let tab = if self.scene.log_slide.present() { 0 } else { self.scene.details.log_tab };
        let remote = self
            .scene
            .details
            .proxy_tail
            .iter()
            .filter(move |_| tab == 2)
            .map(String::as_str);
        self.logs
            .iter()
            .map(String::as_str)
            .filter(|s| crate::journal::matches(tab, s))
            .chain(remote)
            .collect()
    }
    fn open_library(&mut self) {
        self.reload_library();
        self.scene.selected_mod = 0;
        self.go(Page::AllMods);
    }
    fn reload_library(&mut self) {
        let mut library = vec![];
        self.scene.details.icons.clear();
        let root = store::root();
        for kind in 0..3 {
            let names = mods::list(&root, kind);
            self.counts[kind] = names.len();
            for name in names {
                let meta = mods::metadata(&root, kind, &name).unwrap_or_default();
                if let Some(icon) = modpkg::icon(&meta) {
                    self.scene.details.icons.insert((kind, name.clone()), icon);
                }
                let info = mods::byline(&meta);
                let desc =
                    if let Some(v) = meta["version"].as_str().filter(|s| !s.trim().is_empty()) {
                        let version = mod_one_line(v.trim_start_matches(['v', 'V']), 12);
                        if info.is_empty() {
                            format!("v{version}")
                        } else {
                            format!("v{version} · {info}")
                        }
                    } else {
                        info
                    };
                library.push((kind, name, desc));
            }
        }
        self.scene.details.library = library;
    }
    fn open_mod(&mut self, kind: usize, name: String, manage: bool) {
        match mods::read(&store::root(), kind, &name) {
            Ok(content) => {
                let standalone = self.page == Page::Editor;
                self.scene.details.from_library = self.page == Page::AllMods;
                if !standalone {
                    self.reload_library();
                }
                self.name = name;
                self.kind = kind;
                self.content = content;
                self.scene.editor = Default::default();
                self.scene.editor.standalone = standalone;
                self.scene.editor.original = Some((self.name.clone(), self.content.clone()));
                self.go(Page::Editor);
                if manage {
                    self.show(Side::Tool(Tool::Mod))
                }
            }
            Err(e) => self.log(e),
        }
    }
    fn choose_mod(&mut self, cx: &mut Context<Self>) {
        let page = self.page;
        let kind = self.kind;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Импортировать мод".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(files))) = dialog.await
                && let Some(file) = files.first()
            {
                let _ = weak.update(cx, |v, cx| {
                    if v.page != page || v.kind != kind {
                        return;
                    }
                    v.preview_mod(file);
                    cx.notify()
                });
            }
        })
        .detach()
    }
    fn detail_action(&mut self, k: &str, cx: &mut Context<Self>) -> bool {
        let number = |prefix: &str| {
            k.strip_prefix(prefix)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or_default()
        };
        match k {
            _ if k.starts_with("inspect-")
                || matches!(k, "mode-0" | "mode-1" | "process-picker") =>
            {
                self.monitor_action(k, cx)
            }
            "search-process" | "search-mod" => self.field = Field::Settings,
            "save-log" => self.write_report(false),
            "all-mods" => self.open_library(),
            "open-editor" => self.editor_workspace(),
            "choose-kind-new" | "choose-kind-import" => {
                let importing = k == "choose-kind-import";
                if self.scene.selected_mod > 0 {
                    self.kind = self.scene.selected_mod - 1;
                    if importing {
                        self.choose_mod(cx)
                    } else {
                        self.create_form()
                    }
                } else {
                    self.scene.dropdown = Some(k.into())
                }
            }
            _ if k.starts_with("mod-new-") || k.starts_with("mod-import-") => {
                let import = k.starts_with("mod-import-");
                self.kind = number(if import { "mod-import-" } else { "mod-new-" }).min(2);
                if import {
                    self.choose_mod(cx)
                } else {
                    self.create_form()
                }
            }
            _ if k.starts_with("mod-tab-") => {
                self.scene.selected_mod = number("mod-tab-").min(3);
                self.scene
                    .scroll("mod-list")
                    .set_offset(point(px(0.), px(0.)))
            }
            _ if k.starts_with("lib-") || k.starts_with("menu-lib-") => {
                let menu = k.starts_with("menu-");
                if let Some((kind, name, _)) = self
                    .scene
                    .details
                    .library
                    .get(number(if menu { "menu-lib-" } else { "lib-" }))
                    .cloned()
                {
                    self.open_mod(kind, name, menu)
                }
            }
            _ if k.starts_with("menu-item-") => {
                if let Some(name) = self.files.get(number("menu-item-")).cloned() {
                    self.open_mod(self.kind, name, true)
                }
            }
            _ if k.starts_with("journal-") => {
                self.scene.details.log_tab = number("journal-").min(3);
                self.scene
                    .scroll("journal")
                    .set_offset(point(px(0.), px(0.)))
            }
            _ => return false,
        }
        true
    }
}
impl Board<'_, '_, '_> {
    fn solid(&mut self, x: f32, y: f32, w: f32, h: f32, t: &str, k: &str) {
        self.action_glass(x, y, w, h, true, 1., k);
        self.button_caption(Face::new(x, y, w, h), t.to_owned(), 12.5, ON_GLASS_BLUE);
        self.hit_round(x, y, w, h, h / 2., k)
    }
    fn segments(&mut self, x: f32, y: f32, w: f32, labels: &[&str], active: usize, key: &str) {
        if labels.is_empty() {
            return;
        }
        self.segment_rail(x, y, w);
        let width = (w - 8.) / labels.len() as f32;
        let rail = Face::new(x + 4., y + 4., w - 8., 32.);
        let option = |i: usize| Face::new(rail.x + width * i as f32, rail.y, width, rail.h);
        let lens = (active < labels.len()).then(|| self.select_face(key, rail, option(active), true));
        for (i, t) in labels.iter().enumerate() {
            let face = option(i);
            let action = format!("{key}{i}");
            self.actions.before_ink(&action, self.els.len());
            self.choice_ink(face, *t, 12.5, TEXT, ON_GLASS_BLUE, lens, true);
            self.hit_choice(key, rail, face, face, action);
        }
    }
    fn other(&mut self) {
        match self.ui.page {
            Page::Checks => self.checks_page(),
            Page::Monitor => self.monitor_page(),
            Page::Log => self.journal_page(),
            Page::Files(_) | Page::AllMods => self.files_page(),
            Page::Editor => self.editor_page(),
            _ => {}
        }
    }
    fn checks_page(&mut self) {
        let u = self.ui;
        let w = self.width - 64.;
        self.heading("Диагностика доступности");
        self.tile(32., 132., w, 67., FG, 0.038);
        self.icon(47., 155., 20., "ScanSearch");
        self.title(81., 147., w - 232., "Telegram, Discord, DNS и HTTPS");
        self.sub(
            81.,
            168.,
            w - 232.,
            if u.checking {
                if u.check_total == 0 {
                    "Начинаю проверку…".into()
                } else {
                    format!(
                        "Проверено {} из {} · {} %",
                        u.checks.len(),
                        u.check_total,
                        100 * u.checks.len() / u.check_total
                    )
                }
            } else if u.checks.is_empty() {
                "Проверка займёт около минуты".to_string()
            } else {
                format!(
                    "Успешно · {} из {}",
                    u.checks.iter().filter(|v| v.2).count(),
                    u.checks.len()
                )
            },
        );
        self.solid(
            self.width - 192.,
            152.,
            144.,
            27.,
            if u.checking {
                "Проверяем…"
            } else if u.checks.is_empty() {
                "Запустить проверку"
            } else {
                "Проверить ещё раз"
            },
            "run",
        );
        let p = self.clip_start();
        let mut y = 8.;
        if u.checks.is_empty() {
            self.section(8., y, "ЧТО ПРОВЕРИМ");
            let cw = (w - 10.) * 0.5;
            for (i, (icon, color, title, hint)) in [
                (
                    "TelegramLogoIcon",
                    BLUE,
                    "Серверы Telegram",
                    "Пять дата-центров, порты 443, 80 и 5222 и задержка до каждого.",
                ),
                (
                    "DiscordLogoIcon",
                    0x818cf8,
                    "Голос Discord",
                    "Шлюз, загрузка медиа, события чата и доступность UDP.",
                ),
                (
                    "Globe",
                    0x2dd4bf,
                    "DNS",
                    "Сравнение ответа системы с защищённым DNS.",
                ),
                (
                    "Shield",
                    0xa78bfa,
                    "Доступность и скорость",
                    "Загрузка файла Telegram, превью YouTube и магазина Steam.",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let x = (i % 2) as f32 * (cw + 10.);
                let top = 28. + (i / 2) as f32 * 102.;
                self.tile(x, top, cw, 91., color, 0.113);
                self.badge(x + 17., top + 17., 40., icon, color);
                self.label(x + 71., top + 18., cw - 83., title, 14.5, FG, true);
                self.body(x + 71., top + 39., cw - 90., 48., hint);
            }
            y = 234.
        } else {
            if let Some(done) = &u.availability {
                y = self.availability(done, w - 10., y);
            }
            self.section(
                8.,
                y,
                if u.checking {
                    "ИДЁТ ПРОВЕРКА"
                } else {
                    "ПОДРОБНОСТИ"
                },
            );
            y += 21.;
            if !u.discord_udp.is_empty() {
                self.card(0., y, w - 10., 72.);
                self.panel(19., y + 22., 8., 8., 4., BLUE);
                self.title(43., y + 14., w * 0.48, "Discord · UDP");
                self.sub(w * 0.54, y + 16., w * 0.44 - 20., u.discord_udp.clone());
                self.sub(
                    43.,
                    y + 40.,
                    w - 74.,
                    "Число сокетов не подтверждает, что голос и трансляция работают.",
                );
                y += 79.;
            }
            for (name, description, ok) in &u.checks {
                if u.availability.is_some() && name.starts_with("Telegram · DC ") {
                    continue;
                }
                self.card(0., y, w - 10., 51.);
                self.panel(19., y + 22., 8., 8., 4., if *ok { GREEN } else { 0xef5350 });
                self.title(43., y + 15., w * 0.48, name.clone());
                self.sub(w * 0.54, y + 17., w * 0.44 - 20., description.clone());
                y += 58.
            }
        }
        self.clip_end(p, 32., 200., w + 5., self.height - 234., y, "checks")
    }
    fn journal_page(&mut self) {
        let u = self.ui;
        let w = self.width - 64.;
        self.heading("Журнал работы");
        self.solid(
            self.width - 188.,
            71.,
            155.,
            26.,
            &u.support_label(),
            "support-report",
        );
        self.segments(
            32.,
            132.,
            360.,
            &["Nespamfix", "Zapret", "TgWsProxy", "VPN"],
            u.scene.details.log_tab,
            "journal-",
        );
        self.outline(self.width - 400., 138., 97., 28., "Копировать", "copylog");
        self.outline(
            self.width - 295.,
            138.,
            116.,
            28.,
            "Открыть папку",
            "profile-folder",
        );
        self.outline(
            self.width - 171.,
            138.,
            139.,
            28.,
            if u.extra.report.as_ref().is_some_and(|(s, _)| !*s) {
                "Сохраняю…"
            } else {
                "Сохранить журнал"
            },
            "save-log",
        );
        let rows = u.journal();
        if let Some(message) = u.journal_status.warning() {
            self.label(36., 178., w - 12., message, 12., 0xeab308, true);
        } else {
            self.sub(36., 178., w - 12., format!("Записей в разделе · {}   ·   Сначала новые", rows.len()));
        }
        self.tile(32., 206., w, self.height - 258., FG, 0.033);
        let p = self.clip_start();
        let mut y = 0.;
        if rows.is_empty() {
            self.sub(0., 4., w - 42., "В этом разделе пока нет записей");
            y += 28.;
        }
        for line in rows.into_iter().rev() {
            let h = (line.chars().count() as f32 * 7.9 / (w - 42.))
                .ceil()
                .max(1.)
                * 19.
                + 6.;
            self.body(0., y, w - 42., h, line.to_owned());
            y += h;
        }
        self.clip_end(p, 50., 221., w - 26., self.height - 286., y, "journal")
    }
}
