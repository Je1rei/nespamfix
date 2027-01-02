include!("ui_generation_runs.rs");
use crate::zapret::search::{self, Score};
#[derive(Default)]
struct GenerationState {
    search: Option<Arc<AtomicBool>>,
    repair: Option<Arc<AtomicBool>>,
    selected: Option<Choice>,
    results: Vec<Score>,
    run: Option<search::Run>,
    pause: Arc<AtomicBool>,
    tick: Option<Instant>,
    message: String,
    sampling: bool,
    next_sample: Option<Instant>,
    epoch: u64,
    observed: Option<Choice>,
    health: search::WatchState,
}
impl Drop for GenerationState {
    fn drop(&mut self) {
        for flag in [&self.search, &self.repair].into_iter().flatten() {
            flag.store(true, Ordering::Release)
        }
    }
}
struct GenerationDialog {
    minutes: u8,
    prior: bool,
    runs: Vec<search::Run>,
    past: Option<usize>,
    resume: bool,
}
impl GenerationDialog {
    fn new(u: &Ui) -> Self {
        Self {
            minutes: u.conf["strategyMinutes"]
                .as_u64()
                .filter(|n| matches!(n, 0 | 1 | 5 | 15))
                .unwrap_or(5) as u8,
            prior: u.conf["strategyReuse"].as_bool().unwrap_or(true),
            runs: vec![],
            past: None,
            resume: false,
        }
    }
}
impl Ui {
    fn search_choice(&self) -> Choice {
        let mut settings = self.conf.clone();
        zapret::generation(&mut settings, true);
        let mut choice = Choice::from(&settings);
        choice.custom = None;
        choice.generated = None;
        choice
    }
    fn can_compare(&self) -> bool {
        self.extra.report.is_none()
            && self.scene.updates.stop.is_none()
            && !self.scene.backups.busy
            && !self.vpn_active
            && self.guard == Some(false)
            && !self.recovering
            && self.port.is_none()
            && !self.busy
            && !self.extra.working
            && !self.extra.dns.pending
            && !self.tg_busy
            && self.scene.flow.start.is_none()
            && !self.extra.service.migrating
            && self.scene.flow.stopping.is_none()
            && self.scene.flow.steps.is_empty()
            && !self.scene.flow.external
            && self.scene.flow.pending.is_none()
            && self.scene.stop_after_disconnect.is_none()
            && self.flag("enableZapret")
    }
    fn compare_strategies(
        &mut self,
        options: &GenerationDialog,
    ) -> Result<Arc<AtomicBool>, String> {
        if !self.can_compare() {
            return Err(
                "Проверьте, что Zapret разрешён, VPN и SOCKS5 выключены и нет активной блокировки."
                    .into(),
            );
        }
        if self.status.1 && self.extra.active.is_none() {
            return Err(
                "Уже работает другой Zapret. Его настройки останутся без изменений.".into(),
            );
        }
        if !crate::tunnel::admin() {
            return Err("Для проверки нужны права администратора.".into());
        }
        let choice = self.search_choice();
        let pause = Arc::new(AtomicBool::new(false));
        let resume = if options.resume {
            let run = self
                .extra
                .generation
                .run
                .clone()
                .filter(search::Run::can_resume)
                .ok_or("Нет приостановленного поиска")?;
            if self.extra.generation.selected.as_ref() != Some(&choice) {
                return Err("Параметры изменились. Начните новый поиск".into());
            }
            Some(run)
        } else {
            None
        };
        let request = search::Request {
            choice: choice.clone(),
            pause: pause.clone(),
            resume,
            minutes: options.minutes,
            skip: options.prior,
            history: search::history(&self.conf["strategyHistory"]),
            previous: self.extra.active.clone(),
        };
        let token = Arc::new(AtomicBool::new(false));
        self.extra
            .zap
            .send(ZJob::Compare(request, token.clone()))
            .map_err(|_| "Нет связи с компонентом Zapret")?;
        self.extra.generation.search = Some(token.clone());
        self.extra.generation.selected = Some(choice);
        self.extra.generation.message.clear();
        self.extra.generation.pause = pause;
        self.extra.generation.tick = Some(Instant::now());
        if !options.resume {
            self.extra.generation.results.clear();
            self.extra.generation.run = None;
        }
        self.extra.working = true;
        self.extra.scanning = true;
        Ok(token)
    }
    fn strategy_watch_tick(&mut self) {
        let enabled = self.flag("watchStrategy");
        if !enabled && let Some(flag) = &self.extra.generation.repair {
            flag.store(true, Ordering::Release)
        }
        let observed = if enabled && self.can_compare() && crate::tunnel::admin() {
            self.extra
                .active
                .as_ref()
                .filter(|c| c.v2 && c.custom.is_none())
                .cloned()
        } else {
            None
        };
        let state = &mut self.extra.generation;
        if state.observed != observed {
            state.observed = observed;
            state.health = Default::default();
            state.epoch = state.epoch.wrapping_add(1);
            state.next_sample = None;
        }
        if state.observed.is_none()
            || state.sampling
            || state.next_sample.is_some_and(|t| t > Instant::now())
        {
            return;
        }
        let tx = self.tx.clone();
        let epoch = state.epoch;
        state.sampling = true;
        std::thread::spawn(move || {
            let _ = tx.send(Event::Extra(ExtraEvent::StrategyHealth(
                epoch,
                search::health(),
            )));
        });
    }
    fn strategy_health(&mut self, epoch: u64, mask: u8) {
        self.extra.generation.sampling = false;
        if epoch != self.extra.generation.epoch
            || !self.flag("watchStrategy")
            || !self.can_compare()
            || self.extra.active != self.extra.generation.observed
        {
            return;
        }
        let Some(old) = self.extra.active.clone() else {
            return;
        };
        let (delay, repair) = self.extra.generation.health.update(mask);
        self.extra.generation.next_sample = Some(Instant::now() + delay);
        if !repair {
            return;
        }
        let history = search::history(&self.conf["strategyHistory"]);
        if history.is_empty() {
            self.log("Для этой сети ещё нет проверенных альтернатив");
            return;
        }
        let token = Arc::new(AtomicBool::new(false));
        if self
            .extra
            .zap
            .send(ZJob::Repair(old, history, token.clone()))
            .is_ok()
        {
            self.extra.generation.repair = Some(token);
            self.extra.working = true;
            self.extra.scanning = true;
            self.log("Повторный сбой. Проверяю стратегию из истории")
        }
    }
}
impl AuxUi {
    fn generation_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            w.remove_window();
            return;
        };
        self.status.clear();
        match k {
            "history" => {
                match search::history_runs(&store::root()) {
                    Ok(runs) => self.generation.runs = runs,
                    Err(e) => self.status = e,
                }
                self.tab = 1;
                self.offset = 0;
                self.generation.past = None;
            }
            "run-report" | "run-export" | "run-list" | "run-diagnosis" | "run-folder"
            | "run-back" | "show-current" => {
                self.generation_result_action(k, w, cx);
                return;
            }
            _ if k.starts_with("run-history-") => {
                if let Some(i) = k[12..]
                    .parse::<usize>()
                    .ok()
                    .filter(|i| *i < self.generation.runs.len())
                {
                    self.generation.past = Some(i);
                    self.tab = 3;
                    self.offset = 0
                }
            }
            "source" => {
                self.tab = 0;
                self.offset = 0;
                self.generation.past = None;
                self.generation.resume = false;
            }
            "back-six" => self.offset = self.offset.saturating_sub(6),
            "more-six" => {
                let count = if self.tab == 4 {
                    self.generation_run(main.read(cx))
                        .map(|r| r.scores.len())
                        .unwrap_or_default()
                } else {
                    self.generation
                        .runs
                        .len()
                        .max(if self.generation.runs.is_empty() {
                            search::history(&main.read(cx).conf["strategyHistory"]).len()
                        } else {
                            0
                        })
                };
                if self.offset + 6 < count {
                    self.offset += 6
                }
            }
            "reuse" => {
                self.generation.prior = !self.generation.prior;
            }
            "begin-search" | "resume-search" => {
                self.generation.resume = k == "resume-search";
                self.generation.past = None;
                let u = main.read(cx);
                if u.extra.generation.search.is_some() {
                    self.tab = 3;
                    return;
                }
                if u.status.1 && u.extra.active.is_none() {
                    self.status =
                        "Работает другой Zapret. Проверки с заменой его стратегии недоступны."
                            .into();
                    return;
                }
                if !crate::tunnel::admin() {
                    main.update(cx, |u, cx| {
                        u.admin_prompt();
                        cx.notify()
                    });
                    w.remove_window();
                    return;
                }
                if !u.can_compare() {
                    self.status="Разрешите Zapret и отключите VPN и SOCKS5. Нужна свободная сеть без активной блокировки.".into();
                    return;
                }
                self.tab = 2;
            }
            "confirm-search" => {
                let job = main.update(cx, |u, cx| {
                    let r = u.compare_strategies(&self.generation);
                    cx.notify();
                    r
                });
                match job {
                    Ok(flag) => {
                        self.scan_cancel = Some(flag);
                        self.tab = 3;
                    }
                    Err(e) => {
                        self.status = e;
                        self.tab = 0;
                    }
                }
            }
            "stop-search" | "pause-search" => {
                main.read(cx)
                    .extra
                    .generation
                    .pause
                    .store(k == "pause-search", Ordering::Release);
                if let Some(flag) = &main.read(cx).extra.generation.search {
                    flag.store(true, Ordering::Release);
                }
                self.status = "Возвращаем исходную стратегию…".into();
            }
            _ if k.starts_with("duration-") => {
                let Some(&value) = k[9..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| [1u8, 5, 15, 0].get(i))
                else {
                    return;
                };
                self.generation.minutes = value
            }
            _ if k.starts_with("pick-result-") => {
                let u = main.read(cx);
                if u.extra.working
                    || self.generation.past.is_some()
                    || u.extra.generation.run.as_ref().is_none_or(|r| !r.ready())
                    || u.extra.generation.selected.as_ref() != Some(&u.search_choice())
                {
                    self.status = "Параметры изменились. Повторите проверку.".into();
                    return;
                }
                if let Ok(ix) = k[12..].parse::<usize>()
                    && let Some(r) = search::rank(u.extra.generation.results.clone()).get(ix)
                {
                    let mut next = u.conf.clone();
                    zapret::generation(&mut next, true);
                    if let Some(v) = &r.recipe
                        && let Err(e) = zapret::recipes::add(&mut next, &r.name, v)
                    {
                        self.status = e;
                        return;
                    }
                    next["strategyV2"] = json!(r.name);
                    next["customV2"] = Value::Null;
                    if u.read_only_settings || u.write_settings(&next).is_err() {
                        self.status = "Не удалось сохранить стратегию".into();
                        return;
                    }
                    main.update(cx, |v, cx| {
                        v.conf = next;
                        v.log(if v.extra.active.is_some() {
                            "Выбор сохранён. Нажмите «Применить» в Zapret."
                        } else {
                            "Стратегия сохранена"
                        });
                        cx.notify()
                    });
                    w.remove_window();
                }
            }
            _ => return,
        }
        if k.starts_with("duration-") || k == "reuse" {
            main.update(cx, |u, cx| {
                u.conf["strategyMinutes"] = json!(self.generation.minutes);
                u.conf["strategyReuse"] = json!(self.generation.prior);
                u.save();
                cx.notify()
            });
        }
    }
}
impl Board<'_, '_, '_> {
    fn generation_dialog(&mut self, d: &AuxUi) {
        self.strong(23., 20., 345., "Автогенерация 2.0", 19., FG);
        let state = &self.ui.extra.generation;
        let running = state.search.is_some();
        let tab = if running { 3 } else { d.tab };
        if !running {
            self.outline(
                423.,
                20.,
                77.,
                27.,
                if tab == 0 {
                    "История"
                } else {
                    "Назад"
                },
                if tab == 0 {
                    "history"
                } else if tab == 3 || tab == 4 {
                    "run-back"
                } else {
                    "source"
                },
            );
        }
        self.aux_close(512., 25.);
        self.sub(
            23.,
            53.,
            492.,
            format!(
                "Zapret 2   ·   Steam {}   ·   {} проверок за замер",
                ["выключен", "медиа", "облако", "медиа и облако"][if matches!(tab, 3 | 4) {
                    d.generation_run(self.ui)
                        .map(|r| r.steam)
                        .unwrap_or_else(|| self.ui.search_choice().steam)
                } else {
                    self.ui.search_choice().steam
                } as usize],
                search::visible_count(if matches!(tab, 3 | 4) {
                    d.generation_run(self.ui)
                        .map(|r| r.steam)
                        .unwrap_or_else(|| self.ui.search_choice().steam)
                } else {
                    self.ui.search_choice().steam
                })
            ),
        );
        match tab {
            0 => {
                self.surface(23., 81., 506., 120., 17., CARD, 1., LINE);
                self.title(38., 94., 397., "Время поиска");
                let ix = match d.generation.minutes {
                    1 => 0,
                    15 => 2,
                    0 => 3,
                    _ => 1,
                };
                self.segments(
                    38.,
                    123.,
                    476.,
                    &["1 мин", "5 мин", "15 мин", "Без лимита"],
                    ix,
                    "duration-",
                );
                let note = match ix {
                    0 => {
                        "Быстрый поиск. Остановимся, когда один вариант пройдёт все проверки дважды."
                    }
                    1 => "Стандартный поиск. Найдём до трёх стратегий и проверим каждую повторно.",
                    2 => "Глубокий поиск. За 15 минут выберем три лучших варианта из каталога.",
                    _ => "До остановки вручную или проверки всех вариантов из каталога.",
                };
                self.label(38., 171., 480., note, 12.5, TEXT, false);
                self.surface(23., 214., 506., 84., 17., CARD, 1., LINE);
                self.title(38., 227., 420., "Учитывать прошлые проверки");
                self.body(38.,249.,408.,41.,"Сначала проверим новые варианты. Пропустим те, что не прошли тесты за последние сутки.");
                self.toggle(470., 243., d.generation.prior, "reuse");
                if d.status.is_empty() {
                    self.body(23.,313.,506.,45.,"На время проверки Zapret приостановится. При остановке или завершении поиска вернём исходную стратегию.")
                } else {
                    self.body(23., 313., 506., 45., d.status.clone())
                }
                if let Some(r) = &state.run {
                    self.outline(23., 366., 140., 27., "Результаты", "show-current");
                    if r.can_resume() {
                        self.outline(274., 366., 134., 27., "Продолжить", "resume-search")
                    }
                }
                self.solid(418., 366., 111., 27., "Начать", "begin-search");
            }
            1 if !d.generation.runs.is_empty() => self.generation_history(d),
            1 => {
                self.title(23., 87., 466., "История проверок");
                let history = search::history(&self.ui.conf["strategyHistory"]);
                if history.is_empty() {
                    self.card(23., 121., 506., 110.);
                    self.center(
                        23.,
                        167.,
                        506.,
                        "Проверок пока нет",
                        14.,
                        TEXT,
                        FontWeight::MEDIUM,
                    );
                }
                for (i, s) in history.iter().skip(d.offset).take(6).enumerate() {
                    let y = 120. + i as f32 * 38.;
                    self.line(24., y, 504.);
                    self.label(30., y + 10., 239., s.name.clone(), 13., FG, true);
                    self.right(
                        268.,
                        y + 10.,
                        253.,
                        format!(
                            "{} / {}  ·  повтор {}  ·  {} с",
                            s.first,
                            search::PROBES,
                            s.repeat.map_or("—".into(), |n| n.to_string()),
                            s.ms / 1000
                        ),
                        12.,
                        if s.stable() { GREEN } else { TEXT },
                        false,
                    )
                }
                if d.offset > 0 {
                    self.outline(23., 362., 98., 28., "Раньше", "back-six")
                }
                if history.len() > d.offset + 6 {
                    self.outline(427., 362., 102., 28., "Ещё", "more-six")
                }
            }
            2 => {
                self.card(23., 95., 506., 171.);
                self.title(39., 113., 465., "Начать проверку подключения?");
                self.paragraph(39.,145.,466.,100.,"Nespamfix по очереди проверит шаблоны Zapret 2 на публичных сайтах. Это временно затронет подключения Windows. Свою предыдущую стратегию клиент вернёт после проверки.");
                self.outline(278., 358., 116., 33., "Отмена", "source");
                self.solid(405., 358., 124., 33., "Начать", "confirm-search");
            }
            4 => self.generation_list(d),
            _ => self.generation_results(d, running),
        }
    }
}
