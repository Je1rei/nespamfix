impl AuxUi {
    fn scenario_action(&mut self, action: &str, cx: &mut Context<Self>) {
        self.status.clear();
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let channel = Channel::ALL[self.offset.min(Channel::ALL.len() - 1)];
        let mut plan = channel.plan(&main.read(cx).conf);
        let original = plan.clone();
        match action {
            _ if action.starts_with("channel-") && self.tab==0 => {
                if let Ok(index) = action[8..].parse::<usize>() && index < Channel::ALL.len() {
                    self.offset=index;
                    self.step_target=None;
                    cx.notify();
                }
                return;
            }
            "add-0" => self.tab = 1,
            "add-1" => self.tab = 2,
            "add-2" => self.tab = 3,
            "dismiss" => {
                self.tab = 0;
                self.step_target = None;
            }
            _ if action.starts_with("approval-") => {
                if let Ok(n) = action[9..].parse::<usize>()
                    && let Some(step @ (StartStep::Site(_) | StartStep::Program(_))) =
                        plan.start.get(n)
                {
                    self.step_target = Some(step.clone());
                    self.tab = 5;
                }
            }
            "ask-every-time" => {
                let Some(step) = self.step_target.take() else {
                    return;
                };
                main.update(cx, |ui, cx| {
                    if let Err(e) = ui.set_step_consent(channel,&step, None) {
                        self.status = e
                    }
                    cx.notify()
                });
                self.tab = 0;
            }
            "allow-unattended" if self.tab == 5 => {
                let Some(step) = self.step_target.clone() else {
                    return;
                };
                self.tab = 6;
                cx.spawn(async move |weak, cx| {
                    let selected = step.clone();
                    let proof = cx
                        .background_executor()
                        .spawn(async move { scenario::approval::Approval::prepare(selected) })
                        .await;
                    let _ = weak.update(cx, |v, cx| {
                        if v.tab != 6 || v.step_target.as_ref() != Some(&step) {
                            return;
                        }
                        match proof {
                            Ok(proof) => {
                                let _ = v.owner.update(cx, |ui, cx| {
                                    if let Err(e) = ui.set_step_consent(channel,&step, Some(proof)) {
                                        v.status = e
                                    }
                                    cx.notify()
                                });
                            }
                            Err(e) => v.status = e,
                        }
                        v.tab = 0;
                        v.step_target = None;
                        cx.notify()
                    });
                })
                .detach();
                return;
            }

            "site" => {
                self.tab = 4;
                self.text.clear();
                self.editing = true;
            }
            "add-site" => match scenario::site(&self.text) {
                Ok(site) => {
                    plan.start.push(StartStep::Site(site));
                    self.tab = 0;
                }
                Err(e) => {
                    self.status = e;
                    self.editing = true;
                }
            },
            "start-vpn" => {plan.start.push(StartStep::Vpn);self.tab=0}
            "start-z" => {plan.start.push(StartStep::Zapret);self.tab=0}
            "start-tg" => {
                plan.start.push(StartStep::Telegram);
                self.tab = 0
            }
            "stop-z" => {
                plan.stop.push(StopStep::Zapret);
                self.tab = 0
            }
            "stop-tg" => {
                plan.stop.push(StopStep::Telegram);
                self.tab = 0
            }
            "stop-vpn" => {
                plan.stop.push(StopStep::Vpn);
                self.tab = 0
            }
            "watch-discord" => {
                plan.watch.push(Watch::Discord);
                self.tab = 0
            }
            "watch-tg" => {
                plan.watch.push(Watch::Telegram);
                self.tab = 0
            }
            "close-discord" | "close-telegram" => {
                let w = if action == "close-discord" {
                    Watch::Discord
                } else {
                    Watch::Telegram
                };
                plan.stop.push(StopStep::Close(w));
                self.tab = 0;
            }
            "program" | "watch-path" | "close-path" => {
                let watch = action == "watch-path";
                let close = action == "close-path";
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Выбрать приложение".into()),
                });
                self.tab = 0;
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(files))) = paths.await
                        && let Some(file) = files.first()
                    {
                        let path = file.to_string_lossy().to_string();
                        let resolved = cx
                            .background_executor()
                            .spawn(async move { scenario::pick(&path) })
                            .await;
                        let _ = weak.update(cx, |v, cx| {
                            match resolved {
                                Err(e) => v.status = e,
                                Ok(path) => {
                                    let _ = v.owner.update(cx, |ui, cx| {
                                        let mut settings = channel.plan(&ui.conf);
                                        if close {
                                            settings.stop.push(StopStep::Close(Watch::Path(path)))
                                        } else if watch {
                                            settings.watch.push(Watch::Path(path))
                                        } else {
                                            settings.start.push(StartStep::Program(path))
                                        }
                                        if let Err(e) = ui.save_scenario(channel,settings) {
                                            v.status = e
                                        }
                                        cx.notify();
                                    });
                                }
                            }
                            cx.notify()
                        });
                    }
                })
                .detach();
            }
            _ if action.starts_with("remove-") => {
                if let Some((part, index)) = action[7..].split_once('-')
                    && let (Ok(part), Ok(index)) = (part.parse(), index.parse())
                {
                    plan.remove(part, index);
                }
            }
            _ if action.starts_with("close-own-") => {
                if let Ok(i) = action[10..].parse::<usize>()
                    && let Some(StartStep::Program(path)) = plan.start.get(i)
                {
                    // Explorer launches a normal-user process on behalf of an elevated
                    // client and cannot return a child handle. A separate path-bound
                    // request always shows a second confirmation before closing.
                    if crate::tunnel::admin() {
                        plan.stop.push(StopStep::Close(Watch::Path(path.clone())));
                    } else {
                        plan.stop.push(StopStep::Program(path.clone()));
                    }
                }
                self.tab = 0;
            }
            _ => {}
        }
        if plan != original {
            main.update(cx, |ui, cx| {
                if let Err(e) = ui.save_scenario(channel,plan) {
                    self.status = e
                }
                cx.notify()
            });
        }
    }
}
impl Ui {
    fn set_step_consent(
        &mut self,
        channel: Channel,
        step: &StartStep,
        proof: Option<scenario::approval::Approval>,
    ) -> Result<(), String> {
        if self.scene.flow.request.is_some() || self.scene.flow.start.is_some()
            || self.scene.flow.stopping.is_some()
            || self.scene.flow.external
            || self.scene.flow.pending.is_some()
            || self.read_only_settings
            || self.scene.backups.busy
        {
            return Err("Дождитесь завершения операции".into());
        }
        let scenario = channel.plan(&self.conf);
        self.scene.flow.approved.0[channel.index()].set(step, proof, &scenario.start)
    }
    fn save_scenario(&mut self, channel: Channel, plan: Scenario) -> Result<(), String> {
        fn valid<T: PartialEq>(steps: &[T]) -> bool {
            steps.len() <= scenario::MAX
                && steps
                    .iter()
                    .enumerate()
                    .all(|(i, s)| !steps[..i].contains(s))
        }
        if !valid(&plan.start) || !valid(&plan.stop) || !valid(&plan.watch) {
            return Err("Этот шаг уже есть или список заполнен".into());
        }
        if self.scene.flow.request.is_some() || self.scene.flow.start.is_some()
            || self.scene.flow.stopping.is_some()
            || self.scene.stop_after_disconnect.is_some()
        {
            return Err("Дождитесь завершения операции".into());
        }
        let mut conf = self.conf.clone();
        if plan.start.iter().any(|a| !channel.accepts_start(a)) || plan.stop.iter().any(|a| !channel.accepts_stop(a)) {
            return Err("Компонент уже переключён".into());
        }
        channel.write(&mut conf,&plan)?;
        if self.read_only_settings
            || self.scene.backups.busy
            || self.scene.updates.stop.is_some()
            || self.scene.flow.external
        {
            return Err("Профиль сейчас недоступен для записи".into());
        }
        self.scene.flow.approved.0[channel.index()].retain(&plan.start)?;
        self.write_settings(&conf)?;
        self.clear_home_steps();
        self.scene.flow.triggers.clear();
        self.conf = conf;
        Ok(())
    }
}
fn short_program(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}
impl Board<'_, '_, '_> {
    fn scenario_dialog(&mut self, d: &AuxUi) {
        let channel=Channel::ALL[d.offset.min(Channel::ALL.len() - 1)];
        let s=channel.plan(&self.ui.conf);
        self.strong(24., 14., 190., "Сценарии", 20., FG);
        self.aux_close(678., 18.);
        self.segments(24., 56., 672., &Channel::ALL.map(Channel::label), channel.index(), "channel-");
        let subject=if channel==Channel::Shared { "группы сервисов" } else {channel.label()};
        if channel==Channel::Vpn {
            self.label(30., 111., 142., "Выбранный сервер", 13., TEXT,false);
            self.server_label(179.,110.,505.,self.ui.raw_server_name(),14.,FG,true);
        } else {
            let text=if channel==Channel::Shared {"Общий запуск из меню сервисов. Переключатели используют свои сценарии."}
                else {"Эти действия выполняются только для выбранного компонента."};
            self.label(30.,111.,650.,text,13.,TEXT,false);
        }
        let parent=self.clip_start();
        let mut y=8.;
        for (i,(heading,help,glyph)) in [
            (format!("После включения {subject}"),"Включить другой сервис, открыть сайт или программу".to_owned(),"Power"),
            (format!("После выключения {subject}"),"Закрыть программу или отключить другой компонент".to_owned(),"Power"),
            ("При запуске программы".to_owned(),if channel==Channel::Shared {"Автоматически запустить группу".into()} else {format!("Автоматически включить {subject}, когда откроется приложение")},"Workflow"),
        ].into_iter().enumerate() {
            let mut cards: Vec<(usize,usize,String,String,&str)>=vec![];
            let len = match i {
                0 => {
                    for (n, a) in s.start.iter().enumerate() {
                        let (name, hint, icon) = match a {
                            StartStep::Program(p) => {
                                (short_program(p), "Открыть программу".into(), "LayoutGrid")
                            }
                            StartStep::Site(link) => (
                                url::Url::parse(link)
                                    .ok()
                                    .and_then(|u| u.host_str().map(str::to_owned))
                                    .unwrap_or_else(|| "Сайт".into()),
                                "Открыть сайт".into(),
                                "Globe",
                            ),
                            StartStep::Vpn => ("VPN".into(),"Подключить выбранный сервер".into(),"Shield"),
                            StartStep::Zapret => ("Zapret".into(),"Включить".into(),"Zap"),
                            StartStep::Telegram => {
                                ("TgWsProxy".into(), "Запустить".into(), "TelegramLogoIcon")
                            }
                        };
                        let hint = if matches!(a, StartStep::Telegram|StartStep::Vpn|StartStep::Zapret) {
                            hint
                        } else if self.ui.scene.flow.approved.0[channel.index()].find(a).is_some() {
                            "Открывать сразу".into()
                        } else {
                            "С подтверждением".into()
                        };
                        cards.push((i, n, name, hint, icon))
                    }
                    s.start.len()
                }
                1 => {
                    for (n, a) in s.stop.iter().enumerate() {
                        let (name, hint, icon) = match a {
                            StopStep::Zapret => ("Zapret".into(), "Выключить", "Zap"),
                            StopStep::Telegram => {
                                ("TgWsProxy".into(), "Выключить", "TelegramLogoIcon")
                            }
                            StopStep::Vpn => ("VPN".into(), "Отключить", "Shield"),
                            StopStep::Close(w) => (
                                w.file().trim_end_matches(".exe").to_owned(),
                                "Закрыть программу",
                                match w {
                                    Watch::Discord => "DiscordLogoIcon",
                                    Watch::Telegram => "TelegramLogoIcon",
                                    _ => "LayoutGrid",
                                },
                            ),
                            StopStep::Program(p) => {
                                (short_program(p), "Закрыть своё окно", "LayoutGrid")
                            }
                        };
                        cards.push((i, n, name, hint.into(), icon))
                    }
                    s.stop.len()
                }
                _ => {
                    for (n, a) in s.watch.iter().enumerate() {
                        cards.push((
                            i,
                            n,
                            a.file().trim_end_matches(".exe").to_owned(),
                            "При запуске".to_owned(),
                            match a {
                                Watch::Telegram => "TelegramLogoIcon",
                                Watch::Discord => "DiscordLogoIcon",
                                _ => "LayoutGrid",
                            },
                        ))
                    }
                    s.watch.len()
                }
            };
            let h = 88. + len as f32 * 46.;
            self.card(24.,y,672.,h);
            self.face_glyph(Face::new(39.,y+21.,40.,40.),23.,glyph,if i==0 {GREEN} else {FG},1.);
            self.strong(88.,y+19.,445.,&heading,16.,FG);
            self.label(88.,y+45.,457.,help,13.,TEXT,false);
            if len < scenario::MAX {
                self.outline(552.,y+25.,123.,34.,"+ Добавить",&format!("add-{i}"));
            }
            for (section,index,name,hint,icon) in cards {
                let row=y+80.+index as f32*46.;
                self.line(45.,row,630.);
                self.icon(50.,row+13.,20.,icon);
                self.label(88.,row+12.,294.,name,14.,FG,true);
                let consent=section==0 && !matches!(s.start.get(index),None|Some(StartStep::Telegram|StartStep::Zapret|StartStep::Vpn));
                self.right(389.,row+13.,if consent{214.}else{239.},hint,13.,TEXT,false);
                if consent {
                    self.icon(615.,row+15.,14.,"ChevronRight");
                    self.hit_round(37.,row+2.,603.,42.,14.,format!("approval-{index}"));
                }
                self.icon_action(Face::new(644.,row+6.,34.,34.),16.,"X",format!("remove-{section}-{index}"));
            }
            y+=h+14.;
        }
        self.clip_end(parent,0.,139.,719.,498.,y,&format!("scenario-{}",channel.key()));
        self.line(24.,640.,672.);
        let line = if d.status.is_empty() {
            "Изменения сохраняются автоматически".to_owned()
        } else { d.status.clone() };
        self.label(25.,659.,532.,line,12.5,if d.status.is_empty(){TEXT}else{0xfbbf24},false);
        self.solid(577.,650.,119.,34.,"Готово","close");
        if d.tab == 0 {
            return;
        }
        self.add(rect(0., 0., 720., 700.).bg(rgba(0x00000068)));
        self.hit_round(0., 0., 720., 700., 0., "dismiss");
        if d.tab == 5 || d.tab == 6 {
            let Some(target @ (StartStep::Program(path) | StartStep::Site(path))) =
                d.step_target.as_ref()
            else {
                return;
            };
            let enabled = self.ui.scene.flow.approved.0[channel.index()].find(target).is_some();
            let rows = path
                .chars()
                .collect::<Vec<_>>()
                .chunks(36)
                .map(|row| row.iter().collect::<String>())
                .collect::<Vec<_>>();
            let h = 228. + rows.len() as f32 * 18.;
            let y = (690. - h) * 0.5;
            self.surface(101., y, 518., h, 18., CARD, 1., LINE);
            self.hit(101., y, 518., h, "noop");
            self.strong(124., y + 18., 465., "Открытие по схеме", 18., FG);
            self.body(124.,y+56.,470.,85.,if enabled{
                "Этот шаг выполняется без запроса при ручном запуске и при запуске программы. Чтобы вернуть подтверждение, нажмите «Спрашивать»."
            }else{
                "Разрешить открытие при ручном запуске и при запуске программы? Разрешение действует только на этом компьютере. При замене файла потребуется новое подтверждение."
            });
            for (i, line) in rows.iter().enumerate() {
                self.label(
                    124.,
                    y + 149. + i as f32 * 18.,
                    472.,
                    line.clone(),
                    12.5,
                    TEXT,
                    false,
                );
            }
            self.outline(270., y + h - 53., 122., 33., "Назад", "dismiss");
            if d.tab == 6 {
                self.sub(414., y + h - 45., 178., "Проверяю файл…")
            } else if enabled {
                self.solid(400., y + h - 53., 196., 33., "Спрашивать", "ask-every-time")
            } else {
                self.solid(
                    400.,
                    y + h - 53.,
                    196.,
                    33.,
                    "Открывать сразу",
                    "allow-unattended",
                )
            }
            return;
        }
        if d.tab == 4 {
            self.surface(126., 248., 468., 199., 18., CARD, 1., LINE);
            self.hit(126., 248., 468., 199., "noop");
            self.strong(147., 266., 370., "Открыть сайт", 18., FG);
            self.aux_input(d, 146., 306., 428., 38., false);
            if d.text.is_empty() {
                self.sub(163., 316., 392., "web.telegram.org")
            }
            self.body(
                148.,
                350.,
                422.,
                35.,
                if d.status.is_empty() {
                    "Можно указать домен без https://. Сайт откроется в обычном браузере."
                        .to_owned()
                } else {
                    d.status.clone()
                },
            );
            self.outline(331., 396., 115., 32., "Отмена", "dismiss");
            self.solid(456., 396., 118., 32., "Добавить", "add-site");
            return;
        }
        let base = match d.tab {
            1 => vec![
                ("Открыть сайт…", "site"),
                ("Открыть программу…", "program"),
                ("Подключить VPN", "start-vpn"),
                ("Включить Zapret", "start-z"),
                ("Включить TgWsProxy", "start-tg"),
            ],
            2 => vec![
                ("Выключить Zapret", "stop-z"),
                ("Выключить TgWsProxy", "stop-tg"),
                ("Закрыть Discord", "close-discord"),
                ("Закрыть Telegram", "close-telegram"),
                ("Закрыть другую программу…", "close-path"),
                ("Отключить VPN", "stop-vpn"),
            ],
            _ => vec![
                ("Discord", "watch-discord"),
                ("Telegram", "watch-tg"),
                ("Другая программа…", "watch-path"),
            ],
        };
        let mut options = base
            .into_iter()
            .filter(|(_,key)| !matches!((channel,*key),
                (Channel::Vpn|Channel::Shared,"start-vpn") | (Channel::Zapret|Channel::Shared,"start-z") |
                (Channel::Vpn,"stop-vpn") | (Channel::Telegram,"start-tg"|"stop-tg") | (Channel::Zapret,"stop-z")))
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect::<Vec<_>>();
        if d.tab == 2 {
            for (i, item) in s.start.iter().enumerate() {
                if let StartStep::Program(p) = item {
                    options.push((
                        format!(
                            "Закрыть {}{}",
                            short_program(p),
                            if crate::tunnel::admin() { "…" } else { "" }
                        ),
                        format!("close-own-{i}"),
                    ))
                }
            }
        }
        let h = options.len() as f32 * 38. + 16.;
        let y = match d.tab {
            1 => 200.,
            2 => (357.0f32).min(648. - h),
            _ => 412.,
        };
        let x = if d.tab == 3 { 27. } else { 218. };
        self.surface(x, y, 262., h, 16., CARD, 1., LINE);
        for (i, (text, key)) in options.iter().enumerate() {
            let row = y + 8. + 38. * i as f32;
            self.label(x + 17., row + 10., 229., text.clone(), 13., FG, true);
            self.hit(x + 5., row, 252., 38., key.clone())
        }
    }
}
