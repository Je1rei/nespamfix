use crate::mods::standard as standard_mods;
type ModRow = (usize, String);
const RECOMMENDED: [(usize, &str, &str, &str); 8] = [
    (2, "YouTube превью", "Превью YouTube", "Картинки к видео"),
    (
        2,
        "dns_malw_link",
        "ChatGPT, Gemini, Claude, Spotify",
        "Список dns.malw.link",
    ),
    (
        2,
        "Блокировка IP-логгеров",
        "Защита от IP-логгеров",
        "Ссылки, которые узнают ваш IP",
    ),
    (
        1,
        "Meta - Instagram, Facebook, WhatsApp, Threads",
        "Instagram, Facebook, WhatsApp",
        "И Threads",
    ),
    (1, "X (Twitter)", "X (Twitter)", "Лента, картинки и видео"),
    (1, "SoundCloud", "SoundCloud", "Музыка и плеер"),
    (1, "Rutracker", "Rutracker", "Сайт и картинки fastpic"),
    (
        1,
        "Сайты модов - Nexus Mods, Modrinth, itch.io",
        "Сайты модов для игр",
        "Nexus Mods, Modrinth, itch.io",
    ),
];
#[derive(Default)]
struct RestoreMods {
    proposal: Option<standard_mods::Preview>,
    replace: bool,
    selected: [bool; 8],
    available: [bool; 8],
    status: String,
    home: Vec<ModRow>,
    pending: Option<ModChanges>,
    matched_dns: bool,
    reading: bool,
    active_only: bool,
    lists_dirty: bool,
    lists_restarting: bool,
    reset: Option<(hosts::Reset, Vec<String>)>,
    template403: bool,
    can_undo_reset: bool,
}
struct ModChanges {
    before: Value,
    next: Value,
    hosts: Option<hosts::Entries>,
    names: Vec<String>,
}
fn set_membership(cfg: &mut Value, key: &str, name: &str, on: bool) {
    let mut names = zapret::strings(cfg, key);
    if on {
        if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return;
        }
        names.push(name.to_owned())
    } else {
        names.retain(|n| !n.eq_ignore_ascii_case(name));
    }
    cfg[key] = json!(names);
}
fn strategy_mod_key(v2: bool) -> &'static str {
    if v2 {
        "strategyModsV2"
    } else {
        "strategyModsV1"
    }
}
fn active_strategies(cfg: &Value, v2: bool) -> Vec<String> {
    let mut names = zapret::strings(cfg, strategy_mod_key(v2));
    if let Some(name) = cfg[if v2 { "customV2" } else { "customV1" }]
        .as_str()
        .filter(|v| !v.is_empty())
        && !names.iter().any(|n| n.eq_ignore_ascii_case(name))
    {
        names.push(name.into());
    }
    names
}
impl Ui {
    fn mods_home(&mut self) {
        self.go(Page::Mods);
        self.reload_library();
        // Offering the pack persists a preference. Opening the list does not.
        if !self.scene.backups.initializing() {
            self.offer_mods_on_first_visit();
        }
    }
    fn offer_mods_on_first_visit(&mut self) {
        if self.conf["recommendedModsOffered"] != true && !self.read_only_settings {
            self.conf["recommendedModsOffered"] = json!(true);
            self.save();
            if RECOMMENDED.iter().any(|(kind, name, _, _)| {
                self.scene
                    .details
                    .library
                    .iter()
                    .any(|(k, n, _)| kind == k && name.eq_ignore_ascii_case(n))
                    && !self.mod_active(*kind, name)
            }) {
                self.recommend_mods()
            }
        }
    }
    fn recommend_mods(&mut self) {
        self.reload_library();
        let available = RECOMMENDED.map(|(kind, name, _, _)| {
            self.scene
                .details
                .library
                .iter()
                .any(|(k, n, _)| *k == kind && name.eq_ignore_ascii_case(n))
        });
        let selected = std::array::from_fn(|i| {
            available[i] && !self.mod_active(RECOMMENDED[i].0, RECOMMENDED[i].1)
        });
        let m = &mut self.scene.mods;
        m.available = available;
        m.selected = selected;
        m.status.clear();
        m.matched_dns = false;
        m.pending = None;
        if available[1] && !m.reading {
            m.reading = true;
            let servers = dns::presets(&self.conf)
                .into_iter()
                .filter(|p| p.name.to_lowercase().contains("malw"))
                .flat_map(|p| p.addresses())
                .collect::<Vec<_>>();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let found = !servers.is_empty()
                    && crate::traffic::uplinks().into_iter().any(|(i, _)| {
                        dns::read(i).is_ok_and(|s| s.servers.iter().any(|v| servers.contains(v)))
                    });
                let _ = tx.send(Event::Extra(ExtraEvent::RecommendedDns(found)));
            });
        }
        self.show(Side::Tool(Tool::Recommended))
    }
    fn restore_standard(&mut self) {
        match standard_mods::preview(&store::root()) {
            Err(e) => self.log(e),
            Ok(preview) => {
                let s = &mut self.scene.mods;
                s.proposal = Some(preview);
                s.replace = false;
                s.status.clear();
                self.show(Side::Tool(Tool::Standard))
            }
        }
    }
    fn do_restore_mods(&mut self) {
        if self.read_only_settings
            || self.scene.backups.busy
            || self.extra.working
            || self.scene.transfer.visible
            || self.editor_dirty() && self.page == Page::Editor
        {
            self.log("Сначала завершите редактирование и операции с профилем");
            return;
        }
        let Some(p) = self.scene.mods.proposal.take() else {
            return;
        };
        let replace = self.scene.mods.replace;
        let result = standard_mods::apply(&store::root(), &p, replace);
        self.restore_standard();
        self.reload_library();
        self.scene.mods.status = match result {
            Ok(n) => format!(
                "Восстановлено · {n}. Переключатели сохранены. Списки применятся при следующем запуске Zapret."
            ),
            Err(e) => e,
        };
        if self.page == Page::Mods {
            self.scene.mods.home = self.enabled_mods();
        }
    }
    fn set_mod(
        &mut self,
        kind: usize,
        name: &str,
        on: bool,
        exclude: bool,
        choose: bool,
    ) -> Result<(), String> {
        if self.read_only_settings {
            return Err("Профиль доступен только для чтения".into());
        }
        let mut next = self.conf.clone();
        match kind {
            0 => {
                if on {
                    let source = mods::read(&store::root(), 0, name)?;
                    let v2 = zapret::mod_generation(&source, Choice::from(&next).v2)?;
                    if choose && v2 != Choice::from(&next).v2 {
                        return Err(format!(
                            "Для этого мода выберите Zapret {}",
                            if v2 { 2 } else { 1 }
                        ));
                    }
                    set_membership(&mut next, strategy_mod_key(v2), name, true);
                    if choose {
                        next[if v2 { "customV2" } else { "customV1" }] = json!(name)
                    }
                } else {
                    for v2 in [false, true] {
                        set_membership(&mut next, strategy_mod_key(v2), name, false);
                        let key = if v2 { "customV2" } else { "customV1" };
                        if next[key]
                            .as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case(name))
                        {
                            next[key] = Value::Null;
                        }
                    }
                }
            }
            1 => {
                set_membership(&mut next, "excludeMods", name, on && exclude);
                set_membership(&mut next, "domainMods", name, on && !exclude);
                if on {
                    zapret::check_lists(&next)?
                }
            }
            2 => {
                set_membership(&mut next, "activeHosts", name, on);
                return self.preview_mod_changes(next);
            }
            _ => return Err("Неизвестный тип мода".into()),
        }
        self.write_settings(&next)?;
        self.conf = next;
        self.log(if kind == 0 {
            if choose {
                "Стратегия выбрана. Запустите её в разделе Zapret."
            } else if on {
                "Мод добавлен в список стратегий"
            } else {
                "Мод убран из списка стратегий"
            }
        } else {
            "Списки будут применены при следующем запуске Zapret"
        });
        Ok(())
    }
    fn preview_mod_changes(&mut self, next: Value) -> Result<(), String> {
        if self.read_only_settings {
            return Err("Профиль доступен только для чтения".into());
        }
        let names = zapret::strings(&next, "activeHosts");
        let change = self.side == Side::Tool(Tool::Hosts)
            || names != zapret::strings(&self.conf, "activeHosts");
        let hosts = if change {
            Some(hosts::entries(&names)?)
        } else {
            None
        };
        let msg = if let Some(items) = &hosts {
            let sample = items.keys().take(3).cloned().collect::<Vec<_>>().join(", ");
            if items.is_empty() {
                "Убрать записи модов Nespamfix из системного файла hosts? Остальные записи сохранятся.".to_owned()
            } else {
                format!(
                    "Изменить системный файл hosts? Доменных имён · {}. Среди них {sample}. Будет создана резервная копия. Списки доменов применятся при запуске Zapret.",
                    items.len()
                )
            }
        } else {
            "Включить выбранные списки? Изменения применятся при следующем запуске Zapret.".into()
        };
        self.scene.mods.pending = Some(ModChanges {
            before: self.conf.clone(),
            next,
            hosts,
            names,
        });
        self.prompt(msg, "pack-commit");
        Ok(())
    }
    fn commit_mod_changes(&mut self) -> Result<(), String> {
        let p = self
            .scene
            .mods
            .pending
            .take()
            .ok_or("Повторите выбор модов")?;
        if self.read_only_settings || self.conf != p.before {
            return Err("Настройки изменились. Проверьте выбор ещё раз.".into());
        }
        if p.before["domainMods"] != p.next["domainMods"] {
            zapret::check_lists(&p.next)?
        }
        if let Some(entries) = p.hosts {
            if hosts::entries(&p.names)? != entries {
                return Err("Файлы изменились. Проверьте выбор ещё раз.".into());
            }
            if !self.admin_prompt() {
                return Ok(());
            }
            profile::checkpoint(&self.conf, self.account.clone(), profile::Reason::Hosts)?;
            self.write_settings(&p.next)?;
            if let Err(e) = hosts::apply(&entries) {
                if self.write_settings(&p.before).is_err() {
                    return Err(
                        "Не удалось вернуть настройки. Проверьте активные моды hosts.".into(),
                    );
                }
                return Err(e);
            }
        } else {
            self.write_settings(&p.next)?
        }
        self.conf = p.next;
        if self.page == Page::Mods && self.side == Side::Tool(Tool::Recommended) {
            self.scene.mods.home = self.enabled_mods()
        }
        if self.side == Side::Tool(Tool::Recommended) {
            self.show(Side::Off);
        }
        self.log("Выбор модов сохранён");
        Ok(())
    }
    fn install_choice(&mut self) -> Result<(), String> {
        let mut next = self.conf.clone();
        for (i, &(kind, name, _, _)) in RECOMMENDED.iter().enumerate() {
            if self.scene.mods.available[i]
                && self.scene.mods.selected[i]
                && !self.mod_active(kind, name)
            {
                set_membership(
                    &mut next,
                    if kind == 2 {
                        "activeHosts"
                    } else {
                        "domainMods"
                    },
                    name,
                    true,
                );
            }
        }
        if next == self.conf {
            return Err("Новых модов не выбрано".into());
        }
        if next["domainMods"] != self.conf["domainMods"] {
            zapret::check_lists(&next)?
        }
        self.preview_mod_changes(next)
    }
    fn pack_action(&mut self, k: &str) {
        let parse = |s: &str| k.strip_prefix(s).and_then(|i| i.parse::<usize>().ok());
        let outcome = match k {
            "pack-only-active" | "pack-show-all" => {
                self.scene.mods.active_only = k == "pack-only-active";
                self.scene
                    .scroll("mod-list")
                    .set_offset(point(px(0.), px(0.)));
                return;
            }
            "pack-restart" => {
                if let Some(mut c) = self.extra.active.clone() {
                    let new = Choice::from(&self.conf);
                    c.lists = new.lists;
                    c.exclude = new.exclude;
                    if !self.extra.working {
                        self.zap_job(ZJob::Apply(c));
                        self.scene.mods.lists_restarting = self.extra.working;
                    }
                }
                return;
            }
            "pack-hosts-help" => {
                self.scene.hosts_help_seen = true;
                self.show(Side::Tool(Tool::HostsInfo));
                return;
            }
            "pack-hosts-dismiss" => {
                self.conf["showHostsInfoDialog"] = json!(false);
                self.save();
                self.show(Side::Off);
                return;
            }
            "pack-hosts-open" => hosts::folder().and_then(|path| desktop::open_folder(&path)),
            "pack-hosts-options" => {
                self.scene.mods.can_undo_reset = hosts::Reset::has_backup();
                self.scene.mods.template403 = false;
                self.scene.mods.reset = None;
                self.show(Side::Tool(Tool::ResetHosts));
                return;
            }
            "pack-hosts-template" => {
                self.scene.mods.template403 = !self.scene.mods.template403;
                return;
            }
            "pack-hosts-reset" | "pack-hosts-undo" => self.request_reset(k == "pack-hosts-undo"),
            "pack-hosts-write" => self.confirm_reset(),
            "pack-view" => {
                self.restore_standard();
                return;
            }
            "pack-recommend" => {
                self.recommend_mods();
                return;
            }
            "pack-dismiss" => {
                self.show(Side::Off);
                return;
            }
            "pack-replace" => {
                self.scene.mods.replace = !self.scene.mods.replace;
                return;
            }
            "pack-restore" => {
                let Some(p) = &self.scene.mods.proposal else {
                    return;
                };
                let n = p.missing
                    + if self.scene.mods.replace {
                        p.conflict
                    } else {
                        0
                    };
                if n != 0 {
                    self.prompt(format!("Восстановить моды ({n})? Старые версии изменённых папок сохранятся в Archive. Системный hosts не изменится."),"pack-install")
                }
                return;
            }
            "pack-install" => {
                self.do_restore_mods();
                return;
            }
            "pack-enable" => self.install_choice(),
            "pack-commit" => self.commit_mod_changes(),
            _ if k.starts_with("pack-check-") => {
                let Some(i) = parse("pack-check-").filter(|i| *i < 8) else {
                    return;
                };
                let (kind, name, _, _) = RECOMMENDED[i];
                if self.scene.mods.available[i]
                    && !self.mod_active(kind, name)
                    && !(i == 1 && self.scene.mods.reading)
                {
                    self.scene.mods.selected[i] = !self.scene.mods.selected[i];
                }
                return;
            }
            _ => {
                let home = parse("pack-home-").and_then(|i| self.scene.mods.home.get(i).cloned());
                let menu = parse("pack-edit-").and_then(|i| self.scene.mods.home.get(i).cloned());
                if let Some((kind, name)) = menu {
                    self.open_mod(kind, name, true);
                    return;
                }
                let item = parse("pack-item-")
                    .and_then(|i| self.files.get(i).map(|name| (self.kind, name.clone())));
                let library = parse("pack-lib-").and_then(|i| {
                    self.scene
                        .details
                        .library
                        .get(i)
                        .map(|(k, name, _)| (*k, name.clone()))
                });
                let Some((kind, name)) = home.or(item).or(library) else {
                    return;
                };
                self.set_mod(kind, &name, !self.mod_active(kind, &name), false, false)
            }
        };
        if let Err(e) = outcome {
            self.log(e)
        }
    }
}

impl Board<'_, '_, '_> {
    fn standard_mods(&mut self) -> f32 {
        let m = &self.ui.scene.mods;
        let Some(p) = &m.proposal else { return 80. };
        let count = p.missing + if m.replace { p.conflict } else { 0 };
        self.section(24., 14., "ОРИГИНАЛЬНЫЙ НАБОР NETFIX");
        self.card(16., 38., 318., 116.);
        self.title(
            29.,
            49.,
            292.,
            format!(
                "В комплекте · {} модов",
                p.missing + p.same + p.conflict + p.skipped
            ),
        );
        self.sub(
            29.,
            73.,
            292.,
            format!("Отсутствуют · {}     На месте · {}", p.missing, p.same),
        );
        self.sub(
            29.,
            96.,
            292.,
            format!("Изменены · {}     Пропущены · {}", p.conflict, p.skipped),
        );
        self.sub(29., 119., 292., "6 стратегий, 17 списков, 7 файлов hosts");
        self.title(24., 169., 238., "Заменить изменённые");
        self.toggle(274., 166., m.replace, "pack-replace");
        self.hit_row(16., 160., 318., 38., 249., "pack-replace");
        self.body(
            24.,
            200.,
            300.,
            52.,
            if m.replace {
                "Заменённые папки останутся в Archive. Системный hosts не изменится."
            } else {
                "Вернём только недостающие файлы. Ваши правки и состояние модов сохранятся."
            },
        );
        if count > 0 {
            self.button(
                16.,
                260.,
                318.,
                &format!("Восстановить · {count}"),
                "pack-restore",
            )
        } else {
            self.card(16., 260., 318., 36.);
            self.sub(
                30.,
                269.,
                280.,
                if p.conflict == 0 && p.skipped == 0 {
                    "Все исходные моды на месте"
                } else {
                    "Нечего добавлять при этом выборе"
                },
            );
        }
        self.outline(
            16.,
            307.,
            318.,
            36.,
            "Добавить рекомендуемые моды",
            "pack-recommend",
        );
        let mut y = 360.;
        if !m.status.is_empty() {
            self.body(24., y, 300., 74., m.status.clone());
            y += 80.;
        }
        let rows = p.differences();
        if !rows.is_empty() {
            self.section(24., y, "ИЗМЕНЕНИЯ");
            y += 25.;
            self.card(16., y, 318., rows.len() as f32 * 45.);
            for (name, change) in rows {
                self.label(28., y + 13., 201., name, 12., FG, true);
                self.label(
                    231.,
                    y + 13.,
                    94.,
                    if change == "Изменён" && m.replace {
                        "Заменить"
                    } else {
                        change
                    },
                    12.,
                    if change == "Добавить" {
                        GREEN
                    } else {
                        TEXT
                    },
                    false,
                );
                y += 45.;
            }
        }
        y + 22.
    }
    fn recommended_mods(&mut self) -> f32 {
        let u = self.ui;
        let m = &u.scene.mods;
        let already = RECOMMENDED
            .iter()
            .filter(|(k, n, _, _)| u.mod_active(*k, n))
            .count();
        let count = m.selected.iter().filter(|s| **s).count();
        self.section(24., 14., "HOSTS-ФАЙЛЫ · РАБОТАЮТ СРАЗУ");
        self.card(16., 36., 318., 3. * 51.);
        self.section(24., 202., "СПИСКИ ДОМЕНОВ · ПОСЛЕ ЗАПУСКА");
        self.card(16., 225., 318., 5. * 51.);
        for (i, &(kind, name, title, hint)) in RECOMMENDED.iter().enumerate() {
            let y = if i < 3 {
                36. + 51. * i as f32
            } else {
                225. + 51. * (i - 3) as f32
            };
            if i != 0 && i != 3 {
                self.line(30., y, 290.)
            }
            let enabled = u.mod_active(kind, name);
            let text = if !m.available[i] {
                "Нет в папке Mods"
            } else if enabled {
                "Уже включён"
            } else if i == 1 && m.reading {
                "Проверка DNS…"
            } else if i == 1 && m.matched_dns {
                "Уже используется DNS malw"
            } else {
                hint
            };
            self.label(28., y + 5., 243., title, 12.6, FG, true);
            self.label(28., y + 26., 241., text, 11.8, TEXT, false);
            if !enabled && m.available[i] && !(i == 1 && m.reading) {
                let key = format!("pack-check-{i}");
                self.toggle(274., y + 13., m.selected[i], &key);
                self.hit_row(16., y, 318., 51., 249., key);
            } else if enabled {
                self.glyph(285., y + 17., 16., "Check", GREEN, 1.)
            }
        }
        self.sub(
            24.,
            492.,
            300.,
            format!("Выбрано · {count}      Уже включено · {already}"),
        );
        let missing = m.available.iter().any(|a| !*a);
        if m.reading {
            self.card(16., 523., 169., 36.);
            self.sub(37., 531., 143., "Проверка DNS…");
        } else if count > 0 {
            self.outline(16., 523., 169., 36., "Включить", "pack-enable")
        } else if missing {
            self.outline(16., 523., 169., 36., "Восстановить…", "pack-view")
        } else {
            self.sub(28., 531., 153., "Новых не выбрано");
        }
        self.outline(
            193.,
            523.,
            141.,
            36.,
            if count > 0 {
                "Позже"
            } else {
                "Закрыть"
            },
            "pack-dismiss",
        );
        if m.available.iter().any(|a| !*a) {
            self.body(
                24.,
                574.,
                302.,
                63.,
                "Вернуть отсутствующие моды можно в разделе «Восстановить стандартные моды».",
            );
            645.
        } else {
            578.
        }
    }
}

impl Ui {
    fn request_reset(&mut self, undo: bool) -> Result<(), String> {
        if self.side != Side::Tool(Tool::ResetHosts) || self.read_only_settings {
            return Err("Профиль недоступен для записи".into());
        }
        let wpf = self.scene.mods.template403;
        let pending = hosts::Reset::preview(undo, wpf)?;
        let question = if undo {
            format!(
                "Вернуть hosts из резервной копии и прежний набор модов ({})? Записи текущего шаблона будут заменены.",
                pending.names.len()
            )
        } else {
            format!(
                "Пересоздать системный hosts? Будут удалены ВСЕ записи (строк · {}), в том числе добавленные вручную и другими программами. {} Появится резервная копия, моды hosts выключатся.",
                pending.rows,
                if wpf {
                    "Добавятся адреса Telegram и GitHub из WPF."
                } else {
                    "Останутся только комментарии."
                }
            )
        };
        self.scene.mods.reset = Some((pending, zapret::strings(&self.conf, "activeHosts")));
        self.prompt(question, "pack-hosts-write");
        Ok(())
    }
    fn confirm_reset(&mut self) -> Result<(), String> {
        let (reset, names) = self
            .scene
            .mods
            .reset
            .take()
            .ok_or("Повторите предпросмотр")?;
        if self.side != Side::Tool(Tool::ResetHosts)
            || self.read_only_settings
            || names != zapret::strings(&self.conf, "activeHosts")
        {
            return Err("Проверьте выбранные моды ещё раз".into());
        }
        if !self.admin_prompt() {
            return Ok(());
        }
        let mut next = self.conf.clone();
        next["activeHosts"] = json!(reset.names);
        self.write_settings(&next)?;
        match reset.commit(&names) {
            Ok(msg) => {
                self.conf = next;
                self.scene.hosts_status = "Проверьте обновления hosts".into();
                self.scene.mods.home = self.enabled_mods();
                self.show(Side::Off);
                self.log(msg);
                Ok(())
            }
            Err(e) => {
                self.write_settings(&self.conf)
                    .map_err(|_| "Не удалось восстановить выбор модов в профиле")?;
                Err(e)
            }
        }
    }
    fn changed_lists(&self) -> bool {
        self.extra.active.as_ref().is_some_and(|active| {
            self.scene.mods.lists_dirty
                || active.lists != zapret::strings(&self.conf, "domainMods")
                || active.exclude != zapret::strings(&self.conf, "excludeMods")
        })
    }
}
impl Board<'_, '_, '_> {
    fn hosts_info(&mut self) -> f32 {
        self.section(24., 14., "ПЕРЕД ВКЛЮЧЕНИЕМ");
        self.card(16., 36., 318., 138.);
        self.title(29., 49., 291., "Подмена адреса для всей Windows");
        self.body(29.,78.,289.,87.,"Файл hosts связывает домен с заданным IP. Включайте только знакомые моды. Для изменения файла понадобятся права администратора.");
        self.section(24., 193., "ЕСЛИ САЙТ НЕ ОТКРЫЛСЯ");
        self.body(24.,221.,300.,94.,"Перезапустите браузер и проверьте, не устарел ли IP. При блокировке по адресу одного hosts может быть недостаточно.");
        self.outline(16., 313., 318., 34., "Очистить кеш DNS…", "flush");
        self.section(24., 368., "АДРЕСА И ПРАВИЛА");
        self.card(16., 392., 318., 100.);
        self.link_row(
            16.,
            392.,
            318.,
            50.,
            "ExternalLink",
            "dns.malw.link/hosts",
            "Списки и правила для hosts",
            "help-malw",
        );
        self.line(30., 442., 290.);
        self.link_row(
            16.,
            442.,
            318.,
            50.,
            "ExternalLink",
            "Зеркало Geohide DNS",
            "Актуальные адреса",
            "help-geohide",
        );
        self.outline(16., 512., 112., 35., "Понятно", "pack-dismiss");
        self.outline(
            136.,
            512.,
            198.,
            35.,
            "Не показывать снова",
            "pack-hosts-dismiss",
        );
        566.
    }
    fn hosts_reset(&mut self) -> f32 {
        let wpf = self.ui.scene.mods.template403;
        self.section(24., 14., "ВЫБЕРИТЕ ШАБЛОН");
        self.card(16., 38., 318., 155.);
        self.title(28., 53., 230., "Адреса из Nespamfix WPF");
        self.toggle(276., 49., wpf, "pack-hosts-template");
        self.body(28.,91.,294.,97.,if wpf{"Из версии 403 добавятся 36 записей Telegram и GitHub. Их адреса статичны и могут устареть."}else{"Пустой шаблон Windows. Останутся только комментарии. Дополнительных адресов не будет."});
        self.body(24.,216.,302.,98.,"Пересоздание удалит все текущие записи hosts и выключит моды. Перед записью Nespamfix сохранит защищённую копию текущего файла.");
        self.button(16., 325., 318., "Пересоздать…", "pack-hosts-reset");
        self.outline(16., 373., 318., 36., "Отмена", "pack-dismiss");
        if self.ui.scene.mods.can_undo_reset {
            self.section(24., 435., "ПОСЛЕДНЯЯ КОПИЯ");
            self.body(
                24.,
                462.,
                302.,
                56.,
                "Вернуть прежний hosts можно до следующего изменения файла.",
            );
            self.outline(16., 532., 318., 36., "Вернуть из копии…", "pack-hosts-undo");
            595.
        } else {
            437.
        }
    }
}
