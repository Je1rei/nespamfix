const SECTIONS: [(&str, u32); 5] = [
    ("TelegramLogoIcon", 0x38bdf8),
    ("DiscordLogoIcon", 0x818cf8),
    ("MonitorPlay", 0xf87171),
    ("Layers", 0xe4e4e7),
    ("Info", 0xa78bfa),
];
fn question_count(n: usize) -> String {
    format!(
        "{n} {}",
        match (n % 10, n % 100) {
            (_, 11..=14) => "вопросов",
            (1, _) => "вопрос",
            (2..=4, _) => "вопроса",
            _ => "вопросов",
        }
    )
}
impl Board<'_, '_, '_> {
    fn badge(&mut self, x: f32, y: f32, diameter: f32, icon: &str, c: u32) {
        self.add(
            rect(x, y, diameter, diameter)
                .rounded(px(diameter * 0.5))
                .bg(self.ink(c, if self.ui.flag("light") { 0.12 } else { 0.17 })),
        );
        let size = diameter
            * if icon.ends_with("LogoIcon") {
                0.53
            } else {
                0.51
            };
        self.glyph(
            x + (diameter - size) * 0.5,
            y + (diameter - size) * 0.5,
            size,
            icon,
            c,
            1.,
        );
    }
    fn watermark(&mut self, x: f32, y: f32, size: f32, icon: &str, c: u32) {
        let s = if icon.ends_with("LogoIcon") {
            size * 1.03
        } else {
            size
        };
        self.glyph(x, y, s, icon, c, 0.085)
    }
    fn link_row(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        icon: &str,
        title: &str,
        hint: &str,
        action: &str,
    ) {
        self.icon(x + 21., y + h / 2. - 11., 22., icon);
        self.title(x + 49., y + h / 2. - 20., w - 85., title.to_owned());
        self.label(
            x + 49.,
            y + h / 2. + 2.,
            w - 85.,
            hint.to_owned(),
            12.5,
            TEXT,
            false,
        );
        self.icon(x + w - 30., y + h / 2. - 7., 14., "ChevronRight");
        self.hit_round(x + 3., y, w - 6., h, 16., action)
    }
    fn faq(&mut self) {
        let u = self.ui;
        let width = self.width - 64.;
        let w = width - 10.;
        let default = u.search.is_empty() && u.page == Page::Faq;
        let category = if u.search.is_empty()
            && let Page::Category(i) = u.page
        {
            Some(i)
        } else {
            None
        };
        let mobile = u.search.is_empty() && u.page == Page::Mobile;
        self.heading(if !u.search.is_empty() {
            "Поиск"
        } else if let Some(i) = category {
            &u.faq[i].title
        } else if mobile {
            "NetFix Mobile"
        } else {
            "Частые вопросы"
        });
        self.field_box(32., 117., width, 44., "Поиск по вопросам", "findfaq", true);
        self.line(32., 172., width);
        let parent = self.clip_start();
        let mut y: f32;
        if mobile {
            let banner = w * 882. / 1892.;
            self.surface(0., 12., w, banner, 20., BG, 0., LINE);
            self.icon(w / 2. - 16., banner / 2. - 4., 32., "ExternalLink");
            self.hit(0., 12., w, banner, "web-mobile");
            y = banner + 25.;
            self.card(0., y, w, 99.);
            self.title(17., y + 14., w - 194., "NetFix для Android и Smart TV");
            self.body(17.,y+37.,w-187.,57.,"Сам проверяет сеть, подбирает настройку под провайдера и запускает обход одним нажатием. Управляется пальцем и пультом.");
            self.solid(
                w - 150.,
                y + 30.,
                134.,
                28.,
                "Скачать на GitHub",
                "web-mobile-download",
            );
            y += 118.;
            for (icon, title, hint) in [
                (
                    "Smartphone",
                    "Android",
                    "Установка APK на телефон или планшет",
                ),
                ("MonitorPlay", "Smart TV", "Управление с пульта телевизора"),
            ] {
                self.card(0., y, w, 64.);
                self.link_row(0., y, w, 64., icon, title, hint, "web-mobile");
                y += 74.
            }
            self.clip_end(
                parent,
                32.,
                178.,
                width + 4.,
                self.height - 210.,
                y + 16.,
                "faq-mobile",
            );
            return;
        }
        let mut list = vec![];
        if default {
            self.section(8., 13., "РАЗДЕЛЫ");
            for (i, s) in u.faq.iter().enumerate() {
                let cols = if i < 3 { 3. } else { 2. };
                let cw = (w + 10.) / cols - 10.;
                let (x, top) = if i < 3 {
                    (i as f32 * (cw + 10.), 36.)
                } else {
                    ((i - 3) as f32 * (cw + 10.), 165.)
                };
                let (icon, c) = SECTIONS[i];
                self.tile(x, top, cw, 119., c, 0.125);
                self.watermark(x + cw - 86., top + 13., 72., icon, c);
                self.badge(x + 16., top + 14., 40., icon, c);
                self.label(
                    x + 16.,
                    top + 66.,
                    cw - 27.,
                    s.title.clone(),
                    14.5,
                    FG,
                    true,
                );
                self.label(
                    x + 16.,
                    top + 88.,
                    cw - 26.,
                    question_count(s.questions.len()),
                    12.5,
                    TEXT,
                    false,
                );
                self.hit_round(x, top, cw, 119., 20., format!("category{i}"))
            }
            self.section(8., 312., "ЧАЩЕ ВСЕГО ИЩУТ");
            y = 335.;
            list.extend([(2, 0), (2, 5), (3, 1), (0, 0), (1, 0)]);
        } else if let Some(i) = category {
            let s = &u.faq[i];
            let (icon, c) = SECTIONS[i];
            self.tile(0., 12., w, 134., c, 0.125);
            self.badge(19., 51., 56., icon, c);
            self.strong(91., 55., w - 250., s.title.clone(), 20., FG);
            self.label(
                91.,
                84.,
                w - 234.,
                format!(
                    "{} · нажмите на вопрос, чтобы раскрыть ответ",
                    question_count(s.questions.len())
                ),
                12.5,
                TEXT,
                false,
            );
            self.watermark(w - 124., 20., 111., icon, c);
            self.section(8., 163., "ВОПРОСЫ");
            y = 186.;
            list.extend((0..s.questions.len()).map(|j| (i, j)));
        } else {
            for (i, s) in u.faq.iter().enumerate() {
                for (j, q) in s.questions.iter().enumerate() {
                    let text = format!(
                        "{} {} {} {}",
                        s.title,
                        s.keywords.join(" "),
                        q.title,
                        q.steps.join(" ")
                    )
                    .to_lowercase();
                    if u.search
                        .to_lowercase()
                        .split_whitespace()
                        .all(|word| text.contains(word))
                    {
                        list.push((i, j))
                    }
                }
            }
            self.section(8., 13., &format!("НАЙДЕНО · {}", list.len()));
            y = 36.;
        }
        if list.is_empty() {
            self.sub(12., y, 360., "Ничего не найдено")
        }
        let row = if category.is_some() { 47. } else { 57. };
        let list_top = y;
        let frame = self.clip_start();
        y += 4.;
        for (index, (i, j)) in list.iter().copied().enumerate() {
            let section = &u.faq[i];
            let q = &section.questions[j];
            if index > 0 {
                self.line(15., y, w - 30.)
            }
            let expanded = u.scene.question == Some((i, j));
            self.title(
                15.,
                y + if category.is_some() { 13. } else { 9. },
                w - 59.,
                q.title.clone(),
            );
            if category.is_none() {
                self.sub(15., y + 30., w - 57., section.title.clone())
            }
            let fraction = self.disclosure(("answer", i, j), expanded, 33.);
            self.fold_icon(w - 31., y + (row - 15.) / 2., fraction);
            self.hit(4., y, w - 8., row, format!("question{i}-{j}"));
            y += row;
            if fraction > 0. {
                let origin = y;
                let before = self.clip_start();
                y = 0.;
                for (n, step) in q.steps.iter().enumerate() {
                    let h = (step.chars().count() as f32 * 7.9 / (w - 75.))
                        .ceil()
                        .max(1.)
                        * 19.
                        + 6.;
                    self.label(17., y, 22., format!("{}.", n + 1), 13., TEXT, true);
                    self.paragraph(43., y, w - 66., h, step.clone());
                    y += h + 5.;
                }
                if !q.button.is_empty() {
                    if expanded {
                        self.outline(43., y + 3., 257., 31., &q.button, &q.action);
                    } else {
                        // A collapsing answer may still be visible, but its
                        // external link must retire as soon as it is dismissed.
                        let face = Face::new(43., y + 3., 257., 31.);
                        self.glass_control(face.x, face.y, 257., 31., false, 1.);
                        self.button_caption(face, q.button.clone(), 12.5, FG);
                    }
                    y += 43.
                }
                let height = (y + 9.) * fraction;
                let content = std::mem::replace(&mut self.els, before);
                self.add(rect(0., origin, w, height)
                    .overflow_hidden()
                    .opacity((fraction * 1.24).min(1.))
                    .child(rect(0., 6. * (1. - fraction), w, y + 9.).children(content)));
                y = origin + height;
            }
        }
        let items = std::mem::replace(&mut self.els, frame);
        if !list.is_empty() {
            self.tile(
                0.,
                list_top,
                w,
                y - list_top + 5.,
                category.map_or(0xffffff, |i| SECTIONS[i].1),
                if category.is_some() { 0.10 } else { 0.035 },
            );
            self.els.extend(items)
        }
        if default {
            y += 29.;
            self.section(8., y, "NETFIX MOBILE");
            y += 23.;
            self.card(0., y, w, 104.);
            self.glyph(63., y + 36., 32., "ExternalLink", TEXT, 1.);
            self.add(
                rect(14., y + 11., 132., 82.)
                    .rounded(px(14.))
                    .border_1()
                    .border_color(rgb(self.color(LINE))),
            );
            self.title(165., y + 28., 500., "NetFix Mobile");
            self.sub(165., y + 51., w - 202., "NetFix для Android и Smart TV");
            self.icon(w - 33., y + 44., 16., "ChevronRight");
            self.hit(0., y, w, 104., "faq-mobile");
            y += 129.;
            self.section(8., y, "НЕ НАШЛИ ОТВЕТ?");
            y += 23.;
            self.card(0., y, w, 182.);
            for (i, (icon, title, sub, action)) in [
                (
                    "TelegramLogoIcon",
                    "Написать в поддержку в Telegram",
                    "Поможем разобраться с проблемой",
                    "web-help",
                ),
                (
                    "ExternalLink",
                    "Создать обращение на GitHub Nespamfix",
                    "Опишите проблему или предложите идею",
                    "web-issues",
                ),
                (
                    "BookOpen",
                    "База решений Flowseal на GitHub",
                    "Сотни разобранных проблем с Zapret и TgWsProxy",
                    "web-guide",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                if i > 0 {
                    self.line(15., y, w - 30.)
                }
                self.link_row(0., y, w, 60., icon, title, sub, action);
                y += 60.
            }
        }
        self.clip_end(
            parent,
            32.,
            178.,
            width + 4.,
            self.height - 210.,
            y + 22.,
            "faq-list",
        )
    }
    fn diag(&mut self) {
        let w = self.width - 64.;
        let cw = (w - 20.) / 3.;
        self.heading("Диагностика");
        self.section(40., 133., "ВЫБЕРИТЕ ПРОВЕРКУ");
        for (j,(icon,t,description,c,action))in[
            ("ScanSearch","Диагностика доступности","Проверит доступность серверов Telegram, Discord, DNS и HTTPS. Около минуты.",0x38bdf8,"checks"),
            ("Activity","Анализ соединений","Покажет в реальном времени, какие приложения открыли соединения, и общую скорость сети.",0xa78bfa,"monitor"),
            ("FileText","Журнал работы","Подробные логи Nespamfix, Zapret и TgWsProxy. Можно скопировать или сохранить для поддержки.",0x2dd4bf,"log")
        ].into_iter().enumerate(){
            let x=32.+j as f32*(cw+10.);
            self.tile(x,156.,cw,166.,c,0.115);
            self.badge(x+18.,172.,44.,icon,c);
            self.watermark(x+cw-99.,172.,84.,icon,c);
            self.label(x+18.,228.,cw-32.,t,16.,FG,true);
            self.add_text(rect(x+18.,253.,cw-34.,62.).text_color(rgb(self.color(TEXT))).line_height(px(17.5)).text_size(px(12.5)).overflow_hidden().child(description));
            self.hit_round(x,156.,cw,166.,20.,action)
        }
        self.section(40., 340., "БЫСТРЫЕ ИСПРАВЛЕНИЯ");
        self.card(32., 362., w, 181.);
        for (j, (icon, title, sub, action)) in [
            (
                "RotateCw",
                "Исправить службу Zapret",
                "Проверить файлы и перезапустить свою копию Zapret, если она не запускается",
                "repair-z",
            ),
            (
                "Globe",
                "Очистить кеш DNS",
                "Если сайт не открывается после смены DNS или hosts",
                "flush",
            ),
            (
                "FlaskConical",
                "Проверить все стратегии",
                "Подберёт рабочую стратегию под вашего провайдера, около 10 минут",
                "scan-z",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 366. + 57.5 * j as f32;
            if j > 0 {
                self.line(47., y, w - 30.)
            }
            self.link_row(32., y, w, 57.5, icon, title, sub, action)
        }
    }
    fn mods(&mut self) {
        let u = self.ui;
        let width = self.width - 64.;
        let w = width - 10.;
        let cw = (w - 10.) * 0.5;
        self.heading("Моды");
        let parent = self.clip_start();
        self.section(8., 18., "ВЫБЕРИТЕ РАЗДЕЛ");
        for (n, (icon, title, detail, action, c)) in [
            (
                "Layers",
                ".bat-стратегии",
                "Готовые способы обхода для игр и сервисов",
                "files0",
                0x38bdf8,
            ),
            (
                "List",
                "Списки доменов",
                "Какие сайты пускать через Zapret или исключать",
                "files1",
                0x818cf8,
            ),
            (
                "FileText",
                "Hosts-файлы",
                "Подмена адресов сайтов и сервисов",
                "files2",
                0x2dd4bf,
            ),
            (
                "SlidersHorizontal",
                "Редактор файлов",
                "Правка .bat и .txt прямо в Nespamfix",
                "open-editor",
                0xe4e4e7,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let x = (n % 2) as f32 * (cw + 10.);
            let y = 41. + (n / 2) as f32 * 122.;
            self.tile(x, y, cw, 112., c, 0.11);
            self.badge(x + 16., y + 34., 44., icon, c);
            self.watermark(x + cw - 116., y + 18., 76., icon, c);
            // The compact domain caption fits one line even at the minimum
            // window width. Keep both columns on the same three baselines.
            let detail = if n == 1 && cw < 450. {
                "Сайты для Zapret и исключения"
            } else {
                detail
            };
            self.label(x + 74., y + 23., cw - 106., title, 15., FG, true);
            self.body(x + 74., y + 44., cw - 113., 21., detail);
            let count = if n < 3 { u.counts[n] } else { 0 };
            let text = if n == 3 {
                "Списки и стратегии Zapret".into()
            } else if count == 0 {
                "Пока нет модов".into()
            } else {
                format!("Модов · {count}")
            };
            let badge = if n == 3 {
                158.
            } else if count == 0 {
                103.
            } else {
                89.
            };
            let by = y + 69.;
            self.add(
                rect(x + 74., by, badge, 20.)
                    .rounded(px(8.))
                    .bg(self.ink(c, 0.105)),
            );
            self.center(
                x + 76.,
                by + 1.,
                badge - 4.,
                text,
                11.5,
                match n {
                    3 => FG,
                    1 if !u.flag("light") => 0xc3c8ff,
                    _ => c,
                },
                FontWeight::SEMIBOLD,
            );
            self.icon(x + cw - 29., y + 49., 14., "ChevronRight");
            self.hit_round(x, y, cw, 112., 20., action);
        }
        self.card(0., 286., w, 66.);
        self.link_row(
            0.,
            286.,
            w,
            66.,
            "Gamepad2",
            "Диагностика игр",
            "Записать соединения в лобби и отметить сбой",
            "games",
        );
        self.section(8., 370., "ВКЛЮЧЁННЫЕ МОДЫ");
        let selected = &u.scene.mods.home;
        let mut y = 392.;
        self.card(
            0.,
            y,
            w,
            110. + (selected.len().min(5).saturating_sub(1) as f32) * 47.,
        );
        if selected.is_empty() {
            self.label(
                19.,
                y + 17.,
                w - 46.,
                "Ни один мод не включён. Включить можно в разделах выше.",
                12.5,
                TEXT,
                false,
            );
            y += 47.
        } else {
            for (i, (kind, name)) in selected.iter().take(5).enumerate() {
                self.title(48., y + 14., w - 132., name.clone());
                self.icon(20., y + 15., 17., ["Layers", "List", "FileText"][*kind]);
                self.hit_row(0., y, w, 47., w - 78., format!("pack-edit-{i}"));
                self.switch_for(
                    w - 63.,
                    y + 11.,
                    44.,
                    26.,
                    u.mod_active(*kind, name),
                    &format!("pack-home-{i}"),
                    &format!("mod-home/{kind}/{name}"),
                );
                y += 47.
            }
        }
        self.line(15., y, w - 30.);
        let more = if selected.len() > 5 {
            format!("Все моды · ещё {}", selected.len() - 5)
        } else {
            "Все моды".into()
        };
        self.link_row(
            0.,
            y,
            w,
            58.,
            "LayoutGrid",
            &more,
            "Включённые моды всех разделов",
            "all-mods",
        );
        y += 81.;
        self.section(8., y, "ПОМОЩЬ");
        y += 23.;
        self.card(0., y, w, 245.);
        self.link_row(
            0.,
            y,
            w,
            61.,
            "BookOpen",
            "Как использовать моды",
            "Открыть справку Nespamfix",
            "category3",
        );
        self.line(15., y + 61., w - 30.);
        self.link_row(
            0.,
            y + 61.,
            w,
            61.,
            "Star",
            "Добавить рекомендуемые моды",
            "Выбрать списки доменов и hosts-файлы",
            "pack-recommend",
        );
        self.line(15., y + 122., w - 30.);
        self.link_row(
            0.,
            y + 122.,
            w,
            61.,
            "RotateCcw",
            "Восстановить стандартные моды",
            "Вернуть исходный набор из комплекта Nespamfix",
            "pack-view",
        );
        self.line(15., y + 183., w - 30.);
        self.link_row(
            0.,
            y + 183.,
            w,
            60.,
            "TelegramLogoIcon",
            "Сообщество NetFix",
            "Моды и обсуждение в Telegram",
            "web-community",
        );
        self.clip_end(
            parent,
            32.,
            115.,
            width + 4.,
            self.height - 147.,
            y + 268.,
            "mods-home",
        )
    }
}
