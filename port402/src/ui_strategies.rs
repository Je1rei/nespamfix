include!("ui_exchange.rs");
include!("ui_strategy_rows.rs");
use transfer::strategies::results as config_results;
#[derive(Default)]
struct StrategyPicker {
    checked: Vec<bool>,
    exporting: bool,
    return_tab: usize,
    filter: usize,
    order: usize,
    ignore_steam: bool,
    detail: Option<share::Item>,
    detail_v2: bool,
    edit: Option<StrategyEdit>,
    marked: Option<(bool, share::Item, Instant)>,
    checks_page: usize,
    deleting: bool,
}
impl AuxUi {
    fn display_steam(&self, c: &Choice) -> u8 {
        if self.picker.ignore_steam { 0 } else { c.steam }
    }
    fn stock(&self, u: &Ui) -> Vec<share::Item> {
        if !self.imported.is_empty() {
            return self.imported.clone();
        }
        let choice = Choice::from(&u.conf);
        config_results::visible(
            &u.conf,
            choice.v2,
            self.display_steam(&choice),
            self.effective_filter(u, &choice),
            self.picker.order,
        )
        .into_iter()
        .filter_map(|name| share::Item::from_settings(&u.conf, &name))
        .collect()
    }
    fn strategy_action(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            w.remove_window();
            return;
        };
        let u = main.read(cx);
        let c = Choice::from(&u.conf);
        self.status.clear();
        if u.extra.scanning && action != "stop" {
            self.tab = 3;
            self.status = "Дождитесь завершения проверки или остановите её".into();
            return;
        }
        if action.starts_with("labels-") {
            self.edit_strategy_row(action, cx);
            return;
        }
        if matches!(self.tab, 7 | 8) {
            return;
        }
        if !matches!(
            action,
            "close-detail" | "stop" | "cancel" | "mod-back" | "exchange-back"
        ) && let Err(e) = self.available_strategy_actions(u)
        {
            self.status = e;
            return;
        }
        if self.tab == 4
            && action != "close-detail"
            && self
                .picker
                .detail
                .as_ref()
                .is_none_or(|i| !self.current_item(u, i, self.picker.detail_v2))
        {
            self.status = "Стратегия или комплект изменились. Откройте строку заново.".into();
            return;
        }
        if self.tab == 5 && action.starts_with("exchange-") {
            self.exchange_action(action, w, cx);
            return;
        }
        if self.tab == 5 && matches!(action, "import" | "export") {
            return;
        }
        match action {
            "mod-list" if self.tab < 3 => {
                self.picker.return_tab = self.tab;
                self.tab = 6;
                self.offset = 0;
            }
            "mod-back" if self.tab == 6 => {
                self.tab = self.picker.return_tab;
                self.offset = 0;
            }
            "mod-prev" if self.tab == 6 => {
                self.offset = self.offset.saturating_sub(9);
            }
            "mod-next" if self.tab == 6 => {
                if active_strategies(&u.conf, c.v2).len() > self.offset + 9 {
                    self.offset += 9;
                }
            }
            key if self.tab == 6 && key.starts_with("use-item:") => {
                let Some(name) = key[9..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| Self::strategy_mod_rows(u, c.v2).get(i).cloned())
                else {
                    return;
                };
                let r = main.update(cx, |v, cx| {
                    let result = v.set_mod(0, &name, true, false, true);
                    cx.notify();
                    result
                });
                match r {
                    Ok(()) => w.remove_window(),
                    Err(e) => self.status = e,
                }
            }
            "filter-all" | "filter-fav" | "filter-part" => {
                self.picker.filter = match action {
                    "filter-fav" => 1,
                    "filter-part" => 2,
                    _ => 0,
                };
                self.offset = 0;
            }
            "order" => {
                self.picker.order =
                    (self.picker.order + 1) % if self.display_steam(&c) > 0 { 4 } else { 3 };
                self.offset = 0;
            }
            "include-steam" => {
                self.picker.ignore_steam = !self.picker.ignore_steam;
                self.picker.filter = self.effective_filter(u, &c);
                if self.picker.ignore_steam && self.picker.order == 3 {
                    self.picker.order = 0
                }
                self.offset = 0;
            }
            k if k.starts_with("detail:") => {
                let Some(item) = k[7..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.stock(u).get(i).cloned())
                else {
                    return;
                };
                self.picker.detail_v2 = c.v2;
                self.picker.checks_page = 0;
                self.picker.detail = Some(item);
                self.picker.deleting = false;
                self.tab = 4;
            }
            "checks-prev" if self.tab == 4 => {
                self.picker.checks_page = self.picker.checks_page.saturating_sub(1)
            }
            "checks-next" if self.tab == 4 => {
                self.picker.checks_page = (self.picker.checks_page + 1).min(16)
            }
            "close-detail" => {
                self.tab = 2;
                self.picker.detail = None;
                self.picker.deleting = false;
            }
            "detail-select" => {
                if let Some(item) = self.picker.detail.clone() {
                    self.choose_checked(item, w, cx)
                }
            }
            "forget-score" => {
                let Some(item) = self.picker.detail.as_ref() else {
                    return;
                };
                if !self.picker.deleting {
                    self.picker.deleting = true;
                    self.status =
                        "Удалить результат из списка? Повторите нажатие для подтверждения.".into();
                    return;
                }
                let mut next = u.conf.clone();
                config_results::forget(&mut next, c.v2, &item.name);
                if u.read_only_settings || u.write_settings(&next).is_err() {
                    self.status = "Не удалось записать настройки".into();
                    return;
                }
                main.update(cx, |v, cx| {
                    v.conf = next;
                    cx.notify()
                });
                self.picker.deleting = false;
                self.picker.filter = self.effective_filter(main.read(cx), &c);
                self.status = "Результат удалён. Стратегия сохранена.".into()
            }
            "save-results" => {
                if u.extra.scan_choice.as_ref() != Some(&c)
                    || u.extra.measurements.is_empty()
                    || u.extra.saved_results
                    || u.extra.scanning
                {
                    self.status =
                        "Для записи нужна завершённая проверка текущего комплекта.".into();
                    return;
                }
                let mut next = u.conf.clone();
                for item in &u.extra.scan_items {
                    if let Err(e) = item.add(&mut next, c.v2) {
                        self.status = e;
                        return;
                    }
                }
                if let Err(e) = config_results::save(&mut next, c.v2, &u.extra.measurements) {
                    self.status = e;
                    return;
                }
                if u.read_only_settings || u.write_settings(&next).is_err() {
                    self.status = "Не удалось записать результат".into();
                    return;
                }
                main.update(cx, |v, cx| {
                    v.conf = next;
                    v.extra.saved_results = true;
                    cx.notify()
                });
                self.status = "Результаты сохранены в списке стратегий".into()
            }
            "intro" => {
                self.tab = 1;
                self.offset = 0;
            }
            "stock" => {
                self.tab = 2;
                self.offset = 0;
                self.imported.clear();
                self.import_v2 = c.v2;
            }
            k if k.starts_with("star:") && self.imported.is_empty() => {
                let Some(item) = k[5..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.stock(u).get(i).cloned())
                else {
                    return;
                };
                let row = strategy_labels::Row::item(c.v2, &item);
                self.mutate_row(cx, |cfg| row.star(cfg));
            }
            "prev" => self.offset = self.offset.saturating_sub(10),
            "next" => self.offset = (self.offset + 10).min(self.stock(u).len().saturating_sub(10)),
            "cancel" => {
                self.offset = 0;
                self.tab = if u.extra.scan_choice.as_ref() == Some(&c) {
                    3
                } else {
                    0
                };
                self.imported.clear();
            }
            "winner" => {
                if u.extra.scan_choice.as_ref() != Some(&c) {
                    self.status = "Параметры Zapret изменились. Повторите проверку.".into();
                    return;
                }
                if let Some(name) = u.extra.best.clone() {
                    if let Some(item) = u.extra.scan_items.iter().find(|i| i.name == name) {
                        let mut next = u.conf.clone();
                        if let Err(e) = item.assign(&mut next) {
                            self.status = e;
                            return;
                        }
                        if u.read_only_settings || u.write_settings(&next).is_err() {
                            self.status = "Не удалось записать параметры".into();
                            return;
                        }
                        main.update(cx, |v, cx| {
                            v.conf = next;
                            v.log("Стратегия сохранена");
                            cx.notify()
                        });
                    } else {
                        main.update(cx, |v, cx| {
                            v.choose(&name);
                            cx.notify()
                        });
                    }
                    w.remove_window();
                }
            }
            "open-service-review" if self.tab == 4 => {
                main.update(cx, |v, cx| {
                    v.show(Side::Tool(Tool::Repair));
                    v.extra.service.result.clear();
                    v.inspect_zapret();
                    cx.notify()
                });
                w.remove_window();
            }
            "test" | "dry" | "test-single" | "dry-single" | "test-selected" | "dry-selected" => {
                let live = action.starts_with("test");
                let single = if action.ends_with("single") {
                    let Some(item) = self.picker.detail.as_ref() else {
                        return;
                    };
                    Some(vec![item.clone()])
                } else if action.ends_with("selected") {
                    if self.tab != 5 || self.import_v2 != c.v2 {
                        return;
                    }
                    let chosen = self.exchange_selection();
                    if chosen.is_empty() {
                        return;
                    }
                    Some(chosen)
                } else {
                    None
                };
                if u.extra.working {
                    self.status = "Дождитесь окончания операции Zapret".into();
                    return;
                }
                if live && (u.extra.active.is_some() || u.status.1 || !u.can_compare()) {
                    self.status =
                        "Сначала отключите Zapret, VPN и SOCKS5. Доступна проверка параметров."
                            .into();
                    return;
                }
                if live && !u.flag("enableZapret") {
                    self.status = "Включите компонент Zapret в настройках".into();
                    return;
                }
                if !crate::tunnel::admin() {
                    main.update(cx, |v, cx| {
                        v.zap_job(ZJob::Scan(c, live, single));
                        cx.notify()
                    });
                    w.remove_window();
                    return;
                }
                main.update(cx, |v, cx| {
                    v.zap_job(ZJob::Scan(c, live, single));
                    cx.notify()
                });
                let u = main.read(cx);
                if u.extra.scanning {
                    self.scan_cancel = Some(u.extra.cancel.clone());
                    self.tab = 3;
                    self.offset = 0;
                    self.imported.clear();
                    self.picker.checked.clear();
                }
            }
            "stop" => {
                u.extra.cancel.store(true, Ordering::Release);
                self.status = "Останавливаем проверку…".into();
            }
            "export" => {
                let name = if self.tab == 4 {
                    self.picker
                        .detail
                        .as_ref()
                        .map(|v| v.name.clone())
                        .unwrap_or(c.name.clone())
                } else if let Some((v2, item, _)) = &self.picker.marked
                    && self.current_item(u, item, *v2)
                {
                    item.name.clone()
                } else if c.custom.is_some() {
                    String::new()
                } else {
                    c.name.clone()
                };
                let all = config_results::visible(&u.conf, c.v2, c.steam, 0, 0)
                    .into_iter()
                    .filter_map(|s| share::Item::from_settings(&u.conf, &s))
                    .collect();
                let all: Vec<share::Item> = all;
                if all.is_empty() {
                    self.status = "Пока нет стратегий для экспорта".into();
                    return;
                }
                self.begin_exchange(all, c.v2, Some(&name))
            }
            "import" => {
                let file = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: true,
                    prompt: Some("Импортировать .nespam".into()),
                });
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(paths))) = file.await {
                        let result = share::load_many(&paths, c.v2);
                        let _ = weak.update(cx, |v, cx| {
                            match result {
                                Ok(items) => {
                                    v.begin_exchange(items, c.v2, None);
                                }
                                Err(e) => v.status = e,
                            }
                            cx.notify();
                        });
                    }
                })
                .detach()
            }
            "marked-use" if self.tab == 2 => {
                let Some((v2, item, _)) = self.picker.marked.clone() else {
                    return;
                };
                if !self.current_item(u, &item, v2) {
                    self.status = "Повторите выбор стратегии".into();
                    self.picker.marked = None;
                    return;
                }
                self.choose_checked(item, w, cx);
            }
            k if k.starts_with("item:") || k.starts_with("mark:") => {
                if !self.imported.is_empty() && c.v2 != self.import_v2 {
                    self.status = "Поколение Zapret изменилось. Повторите импорт.".into();
                    return;
                }
                let Some(item) = k[5..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.stock(u).get(i).cloned())
                else {
                    return;
                };
                if k.starts_with("mark:") {
                    let double = self.picker.marked.as_ref().is_some_and(|(v2, prev, t)| {
                        *v2 == c.v2 && prev == &item && t.elapsed() < Duration::from_millis(440)
                    });
                    self.picker.marked = Some((c.v2, item.clone(), Instant::now()));
                    if !double {
                        return;
                    }
                }
                self.choose_checked(item, w, cx);
            }
            _ => {}
        }
    }
}
impl Board<'_, '_, '_> {
    fn strategy_dialog(&mut self, d: &AuxUi) {
        let x = &self.ui.extra;
        self.strong(25., 15., 74., "Zapret", 19.6, FG);
        self.label(91., 22., 244., "настройка конфига", 12.3, TEXT, false);
        let c = Choice::from(&self.ui.conf);
        let mods = AuxUi::strategy_mod_rows(self.ui, c.v2);
        if d.tab < 3 && !mods.is_empty() {
            self.outline(306., 13., 82., 28., "Моды", "mod-list")
        }
        if d.tab < 5 {
            self.outline(396., 13., 76., 28., "Экспорт", "export");
            self.outline(479., 13., 74., 28., "Импорт", "import");
        }
        let minimize = Face::new(565., 11., 30., 32.);
        self.mark_ink("min");
        self.face_glyph(minimize, 17., "Minus", TEXT, 0.96);
        self.hit_face(Face::new(565., 10., 30., 33.), minimize, 12., "min");
        self.aux_close(598., 17.);
        self.panel(0., 54., 640., 1., 0., LINE);
        self.panel(0., 582., 640., 1., 0., LINE);
        self.decorative(-154., 486., 300., 250., 0xffffff, 0.055);
        let tip = |s: &mut Self, y: f32, text: &str| {
            s.label(75., y, 542., text.to_owned(), 12.65, TEXT, false)
        };
        match d.tab {
            7 | 8 => self.strategy_editor(d),
            6 => {
                self.strong(
                    25.,
                    73.,
                    570.,
                    format!("Включённые моды · Zapret {}", if c.v2 { 2 } else { 1 }),
                    18.,
                    FG,
                );
                self.sub(
                    25.,
                    103.,
                    585.,
                    "Выберите стратегию. Запуск и проверка параметров доступны в «Сервисах».",
                );
                for (i, name) in mods.iter().enumerate().skip(d.offset).take(9) {
                    self.actions.subject(("local", c.v2, name));
                    let y = 138. + 45. * (i - d.offset) as f32;
                    let chosen = c.custom.as_ref() == Some(name);
                    self.card(25., y, 590., 41.);
                    let row = strategy_labels::Row::local(c.v2, name);
                    let star = row.favorite(&self.ui.conf);
                    let favorite = Face::new(25., y, 42., 41.);
                    let hit_key = format!("labels-star:{i}");
                    self.mark_ink(&hit_key);
                    self.center(
                        favorite.x,
                        favorite.label_top(19.),
                        favorite.w,
                        if star { "★" } else { "☆" },
                        19.,
                        if star { 0xf2bc59 } else { TEXT },
                        FontWeight::NORMAL,
                    );
                    self.hit_face(favorite, favorite, 12., hit_key);
                    self.title(68., y + 10., 307., row.title(&self.ui.conf, name.clone()));
                    self.outline(
                        376.,
                        y + 6.,
                        109.,
                        29.,
                        "Изменить имя",
                        &format!("labels-name:{i}"),
                    );
                    self.outline(
                        493.,
                        y + 6.,
                        111.,
                        29.,
                        if chosen {
                            "Выбрано"
                        } else {
                            "Выбрать"
                        },
                        &format!("use-item:{i}"),
                    );
                }
                self.actions.clear_subject();
                self.outline(25., 597., 141., 28., "Назад", "mod-back");
                if d.offset > 0 {
                    self.outline(180., 597., 82., 28., "Ранее", "mod-prev")
                }
                if mods.len() > d.offset + 9 {
                    self.outline(270., 597., 82., 28., "Далее", "mod-next")
                }
                self.outline(519., 597., 96., 28., "Закрыть", "close");
            }
            0 | 1 => {
                let intro = d.tab == 1;
                self.add(rect(25., 77., 36., 36.).rounded(px(12.)).bg(if intro {
                    self.ink(0x262626, 1.)
                } else {
                    rgba(0xfbbf241a)
                }));
                self.glyph(
                    33.,
                    85.,
                    20.,
                    if intro {
                        "FlaskConical"
                    } else {
                        "TriangleAlert"
                    },
                    if intro { TEXT } else { 0xfbbf24 },
                    1.,
                );
                self.label(
                    75.,
                    78.,
                    536.,
                    if intro {
                        "Сначала проверим все конфиги"
                    } else {
                        "Конфиги ещё не проверены"
                    },
                    16.,
                    FG,
                    true,
                );
                if intro {
                    tip(
                        self,
                        105.,
                        "Nespamfix по очереди запустит каждый конфиг, проверит Discord, YouTube и другие",
                    );
                    tip(
                        self,
                        125.,
                        "сайты. Когда закончится проверка, результат можно будет записать в список и",
                    );
                    tip(self, 145., "выбрать подходящую стратегию.");
                    tip(
                        self,
                        185.,
                        "Бывает, что конфиг работает частично. Discord открывается, а часть сайтов не грузится.",
                    );
                    tip(
                        self,
                        205.,
                        "Если уже работает другая копия Zapret, доступна проверка параметров без запуска",
                    );
                    tip(
                        self,
                        225.,
                        "фильтрации. Она не показывает, открываются ли сайты.",
                    );
                    self.outline(25., 597., 158., 28., "Только параметры", "dry");
                    self.outline(191., 597., 154., 28., "Список стратегий", "stock");
                    self.solid(383., 597., 128., 28., "Начать проверку", "test");
                    self.outline(519., 597., 96., 28., "Отмена", "cancel")
                } else {
                    tip(
                        self,
                        105.,
                        "Можно импортировать стратегию из файла .nespam или пройти полный тест. Проверка",
                    );
                    tip(self, 125., "займёт около 10 минут.");
                    self.solid(400., 597., 111., 28., "Пройти тест", "intro");
                    self.outline(519., 597., 96., 28., "Закрыть", "close");
                }
            }
            2 => {
                let all = d.stock(self.ui);
                let first = d.offset.min(all.len().saturating_sub(1));
                let imported = !d.imported.is_empty();
                let c = Choice::from(&self.ui.conf);
                if imported {
                    self.label(25., 72., 439., "Выберите стратегию из файла", 16., FG, true);
                } else {
                    let partial = config_results::partial(&self.ui.conf, c.v2, d.display_steam(&c));
                    let filter = d.effective_filter(self.ui, &c);
                    for (i, (x, w, label, key)) in [
                        (25., 60., "Все", "filter-all"),
                        (90., 105., "Избранные", "filter-fav"),
                        (200., 100., "Частичные", "filter-part"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if i == 2 && !partial {
                            continue;
                        }
                        if filter == i {
                            self.solid(x, 67., w, 28., label, key)
                        } else {
                            self.outline(x, 67., w, 28., label, key)
                        }
                    }
                    if c.v2 && c.steam > 0 {
                        self.label(315., 72., 51., "Steam", 12., TEXT, false);
                        self.switch_at(
                            362.,
                            71.,
                            37.,
                            20.,
                            !d.picker.ignore_steam,
                            "include-steam",
                        );
                    }
                    let order = if d.picker.order == 3 && d.display_steam(&c) == 0 {
                        0
                    } else {
                        d.picker.order
                    };
                    self.outline(
                        412.,
                        67.,
                        111.,
                        28.,
                        ["По тестам", "По пингу", "По имени", "По Steam"][order],
                        "order",
                    );
                }
                let position = if all.is_empty() {
                    "0".into()
                } else {
                    format!(
                        "{}–{} из {}",
                        first + 1,
                        (first + 10).min(all.len()),
                        all.len()
                    )
                };
                self.right(525., 73., 90., position, 12., TEXT, false);
                if all.is_empty() {
                    self.title(
                        42.,
                        152.,
                        536.,
                        if d.picker.filter == 1 {
                            "Избранных стратегий пока нет"
                        } else {
                            "Нет частичных результатов"
                        },
                    );
                    self.sub(
                        42.,
                        179.,
                        536.,
                        if d.picker.filter == 1 {
                            "Нажмите звезду рядом с нужной стратегией."
                        } else {
                            "Запустите проверку, чтобы получить результаты."
                        },
                    );
                }
                for (i, item) in all.iter().enumerate().skip(first).take(10) {
                    self.actions.subject(("strategy", c.v2, imported, item.selection_key()));
                    let y = 108. + (i - first) as f32 * 44.;
                    let marked = !imported
                        && d.picker
                            .marked
                            .as_ref()
                            .is_some_and(|(v2, prev, _)| *v2 == c.v2 && prev == item);
                    let active = c.custom.is_none()
                        && c.name == item.name
                        && (!imported || (item.games == c.games && item.steam == c.steam));
                    self.surface(
                        25.,
                        y,
                        590.,
                        39.,
                        13.,
                        CARD,
                        1.,
                        if marked {
                            BLUE
                        } else if active {
                            GREEN
                        } else {
                            LINE
                        },
                    );
                    self.label(
                        if imported { 41. } else { 71. },
                        y + 10.,
                        if imported { 293. } else { 270. },
                        if imported {
                            item.title()
                        } else {
                            strategy_labels::Row::item(c.v2, item)
                                .title(&self.ui.conf, item.title())
                        },
                        13.,
                        FG,
                        true,
                    );
                    if imported {
                        self.right(
                            335.,
                            y + 10.,
                            152.,
                            format!(
                                "{}{}",
                                ["Без фильтра", "TCP", "UDP", "TCP и UDP"][item.games as usize],
                                ["", " · Медиа", " · Облако", " · Steam"][item.steam as usize]
                            ),
                            12.,
                            TEXT,
                            false,
                        )
                    }
                    self.right(
                        497.,
                        y + 10.,
                        100.,
                        if active {
                            "Выбрано"
                        } else if x.active.is_some() {
                            "Применить"
                        } else {
                            "Выбрать"
                        },
                        12.4,
                        if active { GREEN } else { FG },
                        true,
                    );
                    if imported {
                        self.hit(25., y, 590., 39., format!("item:{i}"));
                    } else {
                        let star = transfer::strategies::favorite(&self.ui.conf, c.v2, &item.name);
                        let favorite = Face::new(25., y, 42., 39.);
                        let hit_key = format!("star:{i}");
                        self.mark_ink(&hit_key);
                        self.center(
                            favorite.x,
                            favorite.label_top(19.),
                            favorite.w,
                            if star { "★" } else { "☆" },
                            19.,
                            if star { 0xf2bc59 } else { TEXT },
                            FontWeight::NORMAL,
                        );
                        self.hit_face(favorite, favorite, 12., hit_key);
                        self.hit(67., y, 392., 39., format!("mark:{i}"));
                        self.hit(506., y, 109., 39., format!("item:{i}"));
                        self.icon_action(
                            Face::new(459., y, 47., 39.), 17., "Ellipsis", format!("detail:{i}"),
                        );
                        if let Some(s) = config_results::display(
                            &self.ui.conf,
                            c.v2,
                            &item.name,
                            d.display_steam(&c),
                        ) {
                            let ms = if s.ping > 0 {
                                format!("{} мс", s.ping)
                            } else {
                                "—".into()
                            };
                            self.right(
                                343.,
                                y + 11.,
                                114.,
                                format!("{}/{} · {ms}", s.ok, s.count),
                                11.5,
                                if s.valid { GREEN } else { 0xeab308 },
                                false,
                            );
                        }
                    }
                }
                self.actions.clear_subject();
                self.aux_button(25., 597., 94., "Назад", "prev", first > 0, false);
                self.aux_button(
                    126.,
                    597.,
                    94.,
                    "Дальше",
                    "next",
                    first + 10 < all.len(),
                    false,
                );
                if !imported {
                    let hidden = strategy_labels::hidden_count(&self.ui.conf, c.v2);
                    if hidden != 0 {
                        self.outline(
                            227.,
                            597.,
                            119.,
                            28.,
                            &format!("Вернуть · {hidden}"),
                            "labels-all",
                        )
                    }
                    if d.status.is_empty() {
                        let running = x.active.as_ref().map(|active| {
                            format!(
                                "Работает · {}",
                                strategy_labels::Row::choice(active)
                                    .title(&self.ui.conf, active.display_name())
                            )
                        });
                        if let Some((v2, item, _)) = &d.picker.marked
                            && d.current_item(self.ui, item, *v2)
                            && all.contains(item)
                        {
                            let name = strategy_labels::Row::item(c.v2, item)
                                .title(&self.ui.conf, item.title());
                            self.sub(28., 554., 448., format!("Выбор · {name}"));
                            self.solid(
                                483.,
                                548.,
                                132.,
                                28.,
                                if x.active.is_some() {
                                    "Применить"
                                } else {
                                    "Выбрать"
                                },
                                "marked-use",
                            );
                        } else if let Some(note) = running {
                            self.sub(28., 554., 557., note)
                        } else if c.custom.is_some()
                            || self.ui.conf[self.ui.strategy_key()]
                                .as_str()
                                .is_some_and(|s| !s.is_empty())
                        {
                            self.sub(
                                28.,
                                554.,
                                562.,
                                format!("Сохранено · {}", self.ui.strategy_name()),
                            )
                        }
                    }
                }
                self.outline(353., 597., 156., 28., "Пройти тест", "intro");
                self.outline(519., 597., 96., 28., "Отмена", "cancel")
            }
            4 => self.strategy_details(d),
            5 => self.exchange_dialog(d),
            _ => {
                self.label(
                    25.,
                    73.,
                    410.,
                    if x.scanning {
                        "Идёт проверка…".into()
                    } else {
                        x.result.clone()
                    },
                    15.,
                    FG,
                    true,
                );
                let first = x.rows.len().saturating_sub(16).saturating_sub(d.offset);
                if x.rows.len() > 16 && (x.scanning || x.measurements.is_empty()) {
                    self.right(
                        441.,
                        77.,
                        168.,
                        format!("{}–{} из {}", first + 1, first + 16, x.rows.len()),
                        12.,
                        TEXT,
                        false,
                    );
                }
                for (i, (line, ok)) in x.rows.iter().skip(first).take(16).enumerate() {
                    self.label(
                        25.,
                        111. + i as f32 * 27.,
                        585.,
                        line.clone(),
                        12.4,
                        if *ok { GREEN } else { TEXT },
                        false,
                    );
                }
                if !x.scanning && !x.measurements.is_empty() {
                    self.aux_button(
                        433.,
                        71.,
                        180.,
                        if x.saved_results {
                            "Записано"
                        } else {
                            "Записать результат"
                        },
                        "save-results",
                        !x.saved_results,
                        false,
                    );
                }
                if x.scanning {
                    self.outline(473., 597., 142., 28., "Остановить", "stop")
                } else {
                    self.outline(25., 597., 154., 28., "Список стратегий", "stock");
                    self.outline(187., 597., 152., 28., "Проверить снова", "intro");
                    if x.best.is_some() {
                        self.solid(347., 597., 164., 28., "Выбрать лучшую", "winner")
                    }
                    self.outline(519., 597., 96., 28., "Закрыть", "close")
                }
            }
        }
        if !d.status.is_empty() {
            if d.tab == 4 {
                self.body(188., 541., 427., 49., &d.status);
            } else {
                self.label(25., 555., 590., d.status.clone(), 12.3, TEXT, false)
            }
        }
    }
}

impl Board<'_, '_, '_> {
    fn strategy_details(&mut self, d: &AuxUi) {
        let Some(item) = &d.picker.detail else { return };
        let u = self.ui;
        let c = Choice::from(&u.conf);
        let row = strategy_labels::Row::item(d.picker.detail_v2, item);
        self.title(25., 76., 485., row.title(&u.conf, item.title()));
        self.outline(522., 70., 93., 28., "К списку", "close-detail");
        self.surface(25., 115., 590., 99., 15., CARD, 1., LINE);
        let result = config_results::display(&u.conf, c.v2, &item.name, d.display_steam(&c));
        self.title(
            41.,
            131.,
            366.,
            if result.is_some() {
                "Последняя проверка"
            } else {
                "Проверок пока нет"
            },
        );
        let status = result
            .map(|s| {
                format!(
                    "Пройдено {} из {} · средний отклик {} мс",
                    s.ok, s.count, s.ping
                )
            })
            .unwrap_or_else(|| "Можно проверить только этот конфиг.".into());
        self.sub(41., 157., 400., status);
        self.sub(
            41.,
            180.,
            512.,
            if d.display_steam(&c) > 0 {
                "В оценку включены выбранные группы Steam."
            } else {
                "Проверки Steam исключены из оценки."
            },
        );
        if result.is_some() {
            self.outline(
                445.,
                132.,
                155.,
                28.,
                if d.picker.deleting {
                    "Подтвердить"
                } else {
                    "Удалить результат"
                },
                "forget-score",
            );
        }
        let mut y = 230.;
        if let Some(record) = config_results::find(&u.conf, c.v2, &item.name)
            && let Some(tests) = record["Tests"].as_object()
        {
            let mut rows = std::collections::BTreeMap::<String, (usize, usize)>::new();
            for (key, entry) in tests {
                let (title, ok) = if let Some(done) = entry["TransferOk"].as_bool() {
                    let Some(t) = key
                        .strip_prefix("Steam")
                        .and_then(servers::find)
                        .filter(|t| t.steam(d.display_steam(&c)))
                    else {
                        continue;
                    };
                    (format!("Steam · {}", t.group), done)
                } else {
                    (
                        entry["ServiceName"].as_str().unwrap_or(key).to_owned(),
                        entry["HttpStatus"] == "OK"
                            && (entry["Tls12Status"] == "OK"
                                || entry["Tls13Status"] == "OK"
                                || entry["Ping"].as_u64().unwrap_or(0) > 0),
                    )
                };
                let row = rows.entry(title).or_default();
                row.0 += ok as usize;
                row.1 += 1;
            }
            let pages = rows.len().div_ceil(11);
            let page = d.picker.checks_page.min(pages.saturating_sub(1));
            if pages > 1 {
                if page > 0 {
                    self.outline(289., 468., 97., 26., "Ранее", "checks-prev")
                }
                self.center(
                    389.,
                    472.,
                    78.,
                    format!("{} / {}", page + 1, pages),
                    12.,
                    TEXT,
                    FontWeight::NORMAL,
                );
                if page + 1 < pages {
                    self.outline(471., 468., 122., 26., "Дальше", "checks-next")
                }
            }
            for (key, (ok, total)) in rows.into_iter().skip(page * 11).take(11) {
                self.label(39., y, 414., key, 12., TEXT, false);
                self.right(
                    469.,
                    y,
                    127.,
                    format!("{ok} из {total}"),
                    12.,
                    if ok == total { GREEN } else { 0xeab308 },
                    false,
                );
                y += 21.;
            }
        }
        if y == 230. {
            self.body(32.,245.,568.,75.,"«Только параметры» проверит запуск конфигурации без фильтрации. Полная проверка временно запускает Zapret для тестирования сайтов. Если уже работает другая копия, остановите её в той программе, где она запущена.");
        }
        self.outline(25., 505., 137., 29., "Переименовать", "labels-name");
        self.outline(
            169.,
            505.,
            155.,
            29.,
            if row.favorite(&u.conf) {
                "Убрать из избранного"
            } else {
                "В избранное"
            },
            "labels-star",
        );
        self.outline(331., 505., 119., 29., "Поделиться", "export");
        if row.removable() {
            self.outline(457., 505., 158., 29., "Удалить из списка", "labels-remove");
        }
        // An installed but stopped system service has no process in the monitor.
        // Keep the entry visible before inspection and leave room for errors.
        self.outline(
            25.,
            544.,
            150.,
            32.,
            "Служба Zapret…",
            "open-service-review",
        );
        self.outline(25., 597., 156., 28., "Только параметры", "dry-single");
        self.outline(189., 597., 142., 28., "Проверить все", "intro");
        self.solid(340., 597., 163., 28., "Проверить конфиг", "test-single");
        self.outline(
            511.,
            597.,
            104.,
            28.,
            if u.extra.active.is_some() {
                "Применить"
            } else {
                "Выбрать"
            },
            "detail-select",
        );
    }
}
