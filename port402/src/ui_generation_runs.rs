impl Ui {
    fn generation_update(&mut self, run: search::Run) {
        let active = run.phase == search::Phase::Running;
        let mut changed = false;
        let mut warning = None;
        if !active && run.ready() {
            let mut list = search::history(&self.conf["strategyHistory"]);
            for score in &run.scores {
                list.retain(|v| !(v.name == score.name && v.profile == score.profile));
                list.insert(0, score.clone());
                if score.stable()
                    && let Some(recipe) = &score.recipe
                {
                    let mut candidate = self.conf.clone();
                    let record = json!({"Name":format!("{}.bat",score.name),"IsGenerated":true,"CustomName":score.title(),
                "SteamRulesTested":(["Off","Media","Cloud","All"][recipe.mode() as usize]),
                "AveragePing":score.ms,"SuccessCount":score.expected(),"ErrorCount":0,"IsValid":true,"Tests":{}});
                    match zapret::recipes::add(&mut candidate, &score.name, recipe)
                        .and_then(|_| config_results::save(&mut candidate, true, &[record]))
                    {
                        Ok(()) => self.conf = candidate,
                        Err(e) => warning = Some(e),
                    }
                }
                changed = true;
            }
            if changed {
                list.truncate(96);
                self.conf["strategyHistory"] = json!(list);
                self.save()
            }
        }
        let state = &mut self.extra.generation;
        state.tick = active.then(Instant::now);
        state.message = warning.unwrap_or_else(|| run.summary.clone());
        state.results = run.scores.clone();
        state.run = Some(run)
    }
}
impl AuxUi {
    fn generation_run<'a>(&'a self, u: &'a Ui) -> Option<&'a search::Run> {
        if let Some(i) = self.generation.past {
            self.generation.runs.get(i)
        } else {
            u.extra.generation.run.as_ref()
        }
    }
    fn generation_result_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let u = main.read(cx);
        if u.extra.generation.search.is_some() {
            return;
        }
        match k {
            "run-back" => {
                self.offset = 0;
                self.tab = if self.tab == 4 {
                    3
                } else if self.generation.past.take().is_some() {
                    1
                } else {
                    0
                };
            }
            "show-current" => {
                self.tab = 3;
                self.offset = 0;
                self.generation.past = None
            }
            "run-list" => {
                self.tab = 4;
                self.offset = 0
            }
            "run-folder" => {
                if let Err(e) = desktop::open_folder(&store::root()) {
                    self.status = e
                }
            }
            "run-report" => {
                if let Some(run) = self.generation_run(u) {
                    self.status = run
                        .export()
                        .map(|name| format!("Сохранено в папке данных · {name}"))
                        .unwrap_or_else(|e| e);
                }
            }
            "run-diagnosis" => {
                main.update(cx, |v, cx| {
                    v.show(Side::Off);
                    v.go(Page::Checks);
                    cx.notify()
                });
                w.remove_window()
            }
            "run-export" => {
                let Some(run) = self.generation_run(u) else {
                    return;
                };
                let mut profile = u.conf.clone();
                zapret::generation(&mut profile, true);
                profile["steam"] = json!(run.steam);
                profile["gameFilter"] = json!(run.games);
                let list = search::rank(run.scores.clone())
                    .into_iter()
                    .filter_map(|s| {
                        zapret::recipes::add(&mut profile, &s.name, s.recipe.as_ref()?).ok()?;
                        share::Item::from_settings(&profile, &s.name)
                    })
                    .collect::<Vec<_>>();
                let bytes = match share::encode_many(true, &list) {
                    Ok(b) => b,
                    Err(e) => {
                        self.status = e;
                        return;
                    }
                };
                let dialog = cx.prompt_for_new_path(&store::root(), Some("Nespamfix-Auto.nespam"));
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(path))) = dialog.await {
                        let res = share::save(&path, &bytes);
                        let _ = weak.update(cx, |v, cx| {
                            v.status = res.err().unwrap_or_else(|| "Стратегии сохранены".into());
                            cx.notify()
                        });
                    }
                })
                .detach()
            }
            _ => (),
        }
    }
}
impl Board<'_, '_, '_> {
    fn generation_history(&mut self, d: &AuxUi) {
        self.title(23., 84., 481., "История проверок");
        for (i, r) in d.generation.runs.iter().enumerate().skip(d.offset).take(6) {
            let y = 111. + 43. * (i - d.offset) as f32;
            self.line(24., y, 504.);
            self.label(29., y + 4., 265., r.stamp.clone(), 12.5, FG, true);
            self.right(
                286.,
                y + 5.,
                223.,
                format!("{} · {}", r.phase.label(), r.time()),
                12.,
                TEXT,
                false,
            );
            self.sub(
                30.,
                y + 22.,
                471.,
                format!(
                    "Steam {} · {} из {} · подтверждено {}",
                    ["выкл.", "медиа", "облако", "все"][r.steam as usize],
                    r.scores.len(),
                    r.total,
                    r.scores.iter().filter(|s| s.stable()).count()
                ),
            );
            self.icon(509., y + 14., 14., "ChevronRight");
            self.hit(24., y, 508., 43., format!("run-history-{i}"))
        }
        self.generation_paging(d, d.generation.runs.len())
    }
    fn generation_paging(&mut self, d: &AuxUi, n: usize) {
        let i = d.offset;
        self.aux_button(23., 373., 88., "Назад", "back-six", i > 0, false);
        self.center(
            122.,
            376.,
            305.,
            format!("{}–{} из {n}", (i + 1).min(n), (i + 6).min(n)),
            12.,
            TEXT,
            FontWeight::NORMAL,
        );
        self.aux_button(438., 373., 91., "Дальше", "more-six", i + 6 < n, false)
    }
    fn generation_list(&mut self, d: &AuxUi) {
        let Some(r) = d.generation_run(self.ui) else {
            return;
        };
        self.title(23., 86., 500., "Все проверенные варианты");
        for (i, s) in r.scores.iter().enumerate().skip(d.offset).take(6) {
            let y = 113. + 42. * (i - d.offset) as f32;
            self.line(24., y, 503.);
            self.label(28., y + 4., 385., s.title(), 12.8, FG, true);
            self.right(
                415.,
                y + 4.,
                105.,
                format!("{} мс", s.ms),
                12.,
                if s.stable() { GREEN } else { TEXT },
                false,
            );
            let repeat = s
                .repeat
                .map(|n| format!(" · повтор {}/{}", n, s.expected()))
                .unwrap_or_default();
            let issues = s
                .detail
                .as_ref()
                .map(|d| {
                    let mut missed = vec![];
                    for (i, n) in d.checks.iter().enumerate() {
                        if *n < 3 {
                            missed
                                .push(["контроль", "YouTube", "Discord", "миниатюры", "аватары"][i])
                        }
                    }
                    if !d.steam_failed.is_empty() {
                        missed.push("Steam")
                    }
                    if missed.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", missed.join(", "))
                    }
                })
                .unwrap_or_default();
            self.sub(
                28.,
                y + 22.,
                486.,
                format!("Первый замер {}/{}{repeat}{issues}", s.first, s.expected()),
            )
        }
        self.generation_paging(d, r.scores.len())
    }
    fn generation_results(&mut self, d: &AuxUi, running: bool) {
        let state = &self.ui.extra.generation;
        let Some(run) = d.generation_run(self.ui) else {
            self.body(
                26.,
                127.,
                487.,
                110.,
                if running {
                    "Подготовка проверки…".to_owned()
                } else {
                    state.message.clone()
                },
            );
            self.aux_button(
                404.,
                365.,
                125.,
                if running {
                    "Остановить"
                } else {
                    "Готово"
                },
                if running { "stop-search" } else { "source" },
                true,
                false,
            );
            return;
        };
        let winners = search::rank(run.scores.clone());
        let seconds = (run.elapsed / 1000)
            + if running {
                state
                    .tick
                    .map(|t| t.elapsed().as_secs())
                    .unwrap_or_default()
            } else {
                0
            };
        self.title(
            23.,
            84.,
            413.,
            if running {
                run.summary.clone()
            } else {
                run.summary_text()
            },
        );
        self.right(
            425.,
            86.,
            99.,
            format!("{:02}:{:02}", seconds / 60, seconds % 60),
            13.,
            TEXT,
            true,
        );
        let status = |label: &str, r: &Option<search::Reading>| {
            r.as_ref()
                .map(|v| format!("{label} {}/{}", v.success, v.count))
                .unwrap_or_else(|| format!("{label} —"))
        };
        self.sub(
            24.,
            109.,
            496.,
            format!(
                "{} · {} · пропущено {}",
                status("Исходная", &run.prior),
                status("Напрямую", &run.direct),
                run.skipped
            ),
        );
        for (i, s) in winners.iter().enumerate() {
            let y = 135. + 54. * i as f32;
            self.card(23., y, 506., 48.);
            self.label(37., y + 5., 354., s.title(), 13., FG, true);
            self.sub(
                37.,
                y + 24.,
                347.,
                format!("{} из {} · 2 замера · {} мс", s.first, s.expected(), s.ms),
            );
            if !running && d.generation.past.is_none() && run.ready() {
                self.solid(
                    403.,
                    y + 10.,
                    111.,
                    28.,
                    "Выбрать",
                    &format!("pick-result-{i}"),
                )
            }
        }
        if winners.is_empty() {
            let detail = if running {
                "Для подтверждения нужно два полных замера на отдельных запусках. При паузе вернём исходное подключение.".into()
            } else if !run.ready() {
                run.summary.clone()
            } else if run.can_resume() && run.pending.is_some() {
                "Первый замер успешен. После возобновления выполним повторный замер этого варианта."
                    .into()
            } else {
                "Нет дважды подтверждённых вариантов. Откройте список, чтобы увидеть результаты каждого замера.".into()
            };
            self.body(26., 151., 486., 93., detail)
        }
        if !d.status.is_empty() {
            self.sub(23., 301., 505., d.status.clone())
        } else if !running
            && d.generation.past.is_none()
            && !state.message.is_empty()
            && state.message != run.summary_text()
        {
            self.sub(23., 301., 505., state.message.clone())
        }
        if running {
            self.aux_button(260., 364., 119., "Пауза", "pause-search", true, false);
            self.aux_button(389., 364., 140., "Остановить", "stop-search", true, false)
        } else {
            self.aux_button(23., 327., 101., "Отчёт", "run-report", true, false);
            self.aux_button(132., 327., 95., "Папка", "run-folder", true, false);
            self.aux_button(
                235.,
                327.,
                120.,
                "Все варианты",
                "run-list",
                !run.scores.is_empty(),
                false,
            );
            self.aux_button(
                364.,
                327.,
                165.,
                "Экспорт .nespam",
                "run-export",
                !winners.is_empty() && run.ready(),
                false,
            );
            self.aux_button(23., 368., 141., "Диагностика", "run-diagnosis", true, false);
            if run.can_resume() && d.generation.past.is_none() {
                self.aux_button(238., 368., 146., "Продолжить", "resume-search", true, false)
            }
            self.solid(398., 368., 131., 28., "Готово", "close")
        }
    }
}
