use scenario::apps::Action as AppAction;

#[derive(Default)]
struct ScenarioApps {
    rows: Vec<String>,
    epoch: u64,
    busy: bool,
    expanded: Option<usize>,
    query: std::cell::RefCell<String>,
}
impl AuxUi {
    fn app_action(&self) -> AppAction {
        match self.tab {
            7 => AppAction::Open,
            8 => AppAction::Close,
            _ => AppAction::Trigger,
        }
    }
    fn load_scenario_apps(&mut self, plan: &Scenario, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let ui = main.read(cx);
        ui.scene
            .scroll("scenario-apps")
            .set_offset(point(px(0.), px(0.)));
        let mut hints = Plan::from_settings(&ui.conf).protected_paths;
        for kind in [AppAction::Open, AppAction::Close, AppAction::Trigger] {
            hints.extend(kind.selected(plan));
        }
        let selected = self.app_action().selected(plan);
        let epoch = self.scenario_apps.epoch.wrapping_add(1);
        self.scenario_apps = ScenarioApps {
            busy: true,
            epoch,
            ..Default::default()
        };
        let tab = self.tab;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let (rows, error) = cx
                .background_executor()
                .spawn(async move {
                    let mut error = None;
                    hints.retain(|p| {
                        crate::processes::local_image(p).is_some()
                            && std::path::Path::new(p).is_file()
                    });
                    match crate::processes::snapshot() {
                        Ok(list) => hints.extend(
                            list.iter()
                                .filter(|e| crate::routing::app_name(&e.name))
                                .filter_map(crate::processes::image)
                                .map(|im| im.path),
                        ),
                        Err(e) => error = Some(e),
                    }
                    (scenario::apps::catalog(&selected, hints), error)
                })
                .await;
            let _ = weak.update(cx, |v, cx| {
                if v.tab == tab && v.scenario_apps.epoch == epoch {
                    let _ = v
                        .owner
                        .update(cx, |u, _| u.app_icons.request(&u.tx, rows.clone(), false));
                    v.scenario_apps.rows = rows;
                    v.scenario_apps.busy = false;
                    if let Some(e) = error {
                        v.status = e;
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }

    fn scenario_app_action(
        &mut self,
        key: &str,
        channel: Channel,
        mut plan: Scenario,
        cx: &mut Context<Self>,
    ) {
        let action = self.app_action();
        if self.scenario_apps.busy {
            return;
        }
        if key == "apps-refresh" {
            return self.load_scenario_apps(&plan, cx);
        }
        let epoch = self.scenario_apps.epoch;
        let mut file = None;
        let mut dialog = None;
        if key == "apps-file" {
            dialog = Some(cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Выбрать приложение".into()),
            }));
        } else {
            let Some((kind, token)) = key.split_once(':') else {
                return;
            };
            let Some((e, i)) = token.split_once(':') else {
                return;
            };
            let Ok(i) = i.parse::<usize>() else { return };
            if e.parse::<u64>() != Ok(epoch) {
                return;
            }
            let Some(path) = self.scenario_apps.rows.get(i).cloned() else {
                return;
            };
            if kind == "app-info" {
                self.scenario_apps.expanded = (self.scenario_apps.expanded != Some(i)).then_some(i);
                cx.notify();
                return;
            }
            if kind != "app-toggle" {
                return;
            }
            if action.selected(&plan).contains(&path) {
                action.set(&mut plan, path, false);
                let _ = self.owner.clone().update(cx, |u, cx| {
                    if let Err(e) = u.save_scenario(channel, plan) {
                        self.status = e;
                    }
                    cx.notify();
                });
                cx.notify();
                return;
            }
            file = Some(path);
        }
        self.scenario_apps.busy = true;
        let manual = dialog.is_some();
        let tab = self.tab;
        cx.spawn(async move |weak, cx| {
            if let Some(paths) = dialog {
                file = paths
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten()
                    .and_then(|files| files.first().map(|p| p.to_string_lossy().to_string()));
            }
            let checked = if let Some(path) = file {
                Some(
                    cx.background_executor()
                        .spawn(async move { scenario::pick(&path) })
                        .await,
                )
            } else {
                None
            };
            let _ = weak.update(cx, |v, cx| {
                if v.tab != tab || v.scenario_apps.epoch != epoch {
                    return;
                }
                v.scenario_apps.busy = false;
                match checked {
                    Some(Ok(path)) => {
                        let _ = v.owner.clone().update(cx, |u, cx| {
                            let mut latest = channel.plan(&u.conf);
                            if latest != plan {
                                v.status = "Сценарий изменился. Обновите список.".into();
                                return;
                            }
                            action.set(&mut latest, path, true);
                            if latest != plan
                                && let Err(e) = u.save_scenario(channel, latest)
                            {
                                v.status = e;
                                return;
                            }
                            if manual {
                                v.text.clear();
                                let pinned = action.selected(&channel.plan(&u.conf));
                                u.app_icons.request(&u.tx, pinned.clone(), false);
                                let rows = std::mem::take(&mut v.scenario_apps.rows);
                                v.scenario_apps.rows = scenario::apps::catalog(&pinned, rows);
                                v.scenario_apps.epoch += 1;
                                v.scenario_apps.expanded = None;
                                u.scene
                                    .scroll("scenario-apps")
                                    .set_offset(point(px(0.), px(0.)));
                            }
                            cx.notify();
                        });
                    }
                    Some(Err(e)) => v.status = e,
                    None => {}
                }
                cx.notify()
            });
        })
        .detach();
    }
}
impl Board<'_, '_, '_> {
    fn scenario_app_list(&mut self, d: &AuxUi, channel: Channel, plan: &Scenario) {
        let action = d.app_action();
        let title = match action {
            AppAction::Open => "Открыть после включения",
            AppAction::Close => "Закрыть после выключения",
            AppAction::Trigger => "Включать при запуске",
        };
        let apps = &d.scenario_apps;
        self.icon_action(Face::new(21., 10., 34., 34.), 18., "ChevronLeft", "dismiss");
        self.strong(
            66.,
            14.,
            590.,
            &format!("{title} · {}", channel.label()),
            19.,
            FG,
        );
        self.aux_close(678., 18.);
        self.aux_input(d, 24., 66., 466., 38., false);
        if d.text.is_empty() && !d.editing {
            self.label(
                38.,
                76.,
                422.,
                "Найти приложение или .exe",
                13.,
                TEXT,
                false,
            );
        }
        self.icon_action(
            Face::new(500., 66., 38., 38.),
            18.,
            "RefreshCw",
            "apps-refresh",
        );
        self.outline(548., 68., 148., 34., "+ Добавить .exe", "apps-file");
        self.surface(24., 120., 672., 514., 16., CARD, 1., LINE);
        let selected = action.selected(plan);
        let needle = d.text.trim().to_lowercase();
        if *apps.query.borrow() != needle {
            self.ui
                .scene
                .scroll("scenario-apps")
                .set_offset(point(px(0.), px(0.)));
            *apps.query.borrow_mut() = needle.clone();
        }
        let parent = self.clip_start();
        let mut y = 0.;
        for (i, path) in apps
            .rows
            .iter()
            .enumerate()
            .filter(|(_, path)| path.to_lowercase().contains(&needle))
        {
            if y > 0. {
                self.line(16., y, 622.);
            }
            let expanded = apps.expanded == Some(i);
            let name = short_program(path);
            self.icon_action(
                Face::new(1., y + 3., 38., 40.),
                17.,
                if expanded {
                    "ChevronDown"
                } else {
                    "ChevronRight"
                },
                format!("app-info:{}:{i}", apps.epoch),
            );
            self.application_icon(43., y + 12., 22., path);
            self.label(77., y + 13., 495., name, 14., FG, true);
            let key = format!("app-toggle:{}:{i}", apps.epoch);
            self.toggle(596., y + 10., selected.contains(path), &key);
            self.hit_face(
                Face::new(39., y, 550., 46.),
                Face::new(4., y + 2., 649., 42.),
                15.,
                key,
            );
            y += 46.;
            if expanded {
                let h = 24. + (path.chars().count() / 70) as f32 * 19.;
                self.body(76., y, 557., h, path.clone());
                y += h + 9.;
            }
        }
        if y == 0. {
            self.label(
                24.,
                23.,
                595.,
                if apps.busy {
                    "Читаем список приложений…"
                } else {
                    "Ничего не найдено. Выберите файл через «Добавить .exe»."
                },
                14.,
                TEXT,
                false,
            );
        }
        self.clip_end(parent, 30., 126., 660., 502., y, "scenario-apps");
        let text = if !d.status.is_empty() {
            d.status.clone()
        } else {
            format!(
                "Выбрано приложений  ·  {}     Изменения сохраняются сразу",
                selected.len()
            )
        };
        self.label(
            26.,
            658.,
            538.,
            text,
            13.,
            if d.status.is_empty() { TEXT } else { 0xfbbf24 },
            false,
        );
        self.solid(577., 650., 119., 34., "Готово", "dismiss");
    }
}
