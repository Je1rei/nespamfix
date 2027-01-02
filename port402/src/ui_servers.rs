// Services → server checks. This panel is independent of the diagnostic report.
use crate::servers;
struct ServerPanel {
    trial: SteamPanel,
    clock: Option<servers::Clock>,
    trials_open: bool,
    quick: bool,
    epoch: u64,
    stop: Option<Arc<AtomicBool>>,
    current: Option<servers::Report>,
    history: Vec<servers::Report>,
    read_error: bool,
    archive: bool,
    selected: Option<usize>,
    expanded: std::collections::BTreeSet<String>,
    running: std::collections::BTreeMap<String,bool>,
    note: String,
}
impl Default for ServerPanel {
    fn default() -> Self {
        let saved = servers::history(&store::root());
        let read_error = saved.is_err();
        Self {
            quick: true,
            trial: SteamPanel::default(),
            clock: None,
            trials_open: false,
            epoch: 0,
            stop: None,
            current: None,
            history: saved.unwrap_or_default(),
            read_error,
            archive: false,
            selected: None,
            expanded: Default::default(),
            running: Default::default(),
            note: if read_error {
                "Не удалось прочитать историю. Копия сохранена.".into()
            } else {
                String::new()
            },
        }
    }
}
impl Drop for ServerPanel {
    fn drop(&mut self) {
        if let Some(token) = &self.stop {
            token.store(true, Ordering::Release)
        }
    }
}
impl ServerPanel {
    fn save_result(&mut self) -> Option<&'static str> {
        if self.read_error {
            return Some("Исходная история повреждена. Файл оставлен без изменений.");
        }
        let mut copy = self.current.clone()?;
        // Never restore a live owner or its network authorization from history.
        copy.context.clear();
        copy.proxy = None;
        if !copy.valid() {
            return Some("Неполный результат не сохранён.");
        }
        self.history.insert(0, copy);
        self.history.truncate(servers::LIMIT);
        self.flush()
    }
    fn flush(&self) -> Option<&'static str> {
        if self.read_error || servers::save_history(&store::root(), &self.history).is_err() {
            return Some("Изменения истории доступны до выхода из программы.");
        }
        None
    }
    fn mark_trial(
        &mut self,
        id: u64,
        state: servers::Outcome,
        reason: &str,
    ) -> Option<&'static str> {
        let mut saved = false;
        for r in self.current.iter_mut().chain(self.history.iter_mut()) {
            if let Some(t) = r.trial.as_mut().filter(|t| t.id == id) {
                t.outcome = state;
                t.reason = reason.into();
                saved = true;
            }
        }
        if saved { self.flush() } else { None }
    }
    fn report(&self) -> Option<&servers::Report> {
        if let Some(i) = self.selected {
            return self.history.get(i);
        }
        self.current.as_ref().filter(|v| v.quick == self.quick)
    }
    fn busy(&self) -> bool {
        self.stop.is_some()
    }
    fn stopping(&self) -> bool {
        self.stop
            .as_ref()
            .is_some_and(|s| s.load(Ordering::Acquire))
    }
}
enum ServerEvent {
    Started(u64, String, bool),
    Row(u64, servers::Row),
    End(u64, String, Option<servers::Proxy>),
}
impl Ui {
    fn reset_server_scroll(&self) {
        self.scene
            .scroll("sideTool(Servers)")
            .set_offset(point(px(0.), px(0.)));
    }
    fn server_received(&mut self, ev: ServerEvent) {
        let s = &mut self.scene.servers;
        match ev {
            ServerEvent::Started(epoch,key,repeat) => {
                if epoch==s.epoch && s.busy() && !s.stopping() {
                    s.running.insert(key,repeat);
                }
            }
            ServerEvent::Row(epoch, row) => {
                if epoch == s.epoch
                    && s.busy()
                    && !s.stopping()
                    && let Some(r) = &mut s.current
                {
                    s.running.remove(&row.key);
                    r.rows.push(row);
                    if let Some(timer) = &mut s.clock {
                        timer.progress(
                            r.rows.len(),
                            servers::catalog()
                                .iter()
                                .filter(|t| !r.quick || t.quick)
                                .count(),
                        )
                    }
                }
            }
            ServerEvent::End(epoch, context, proxy) => {
                if epoch != s.epoch || !s.busy() {
                    return;
                }
                s.running.clear();
                let seconds = s.clock.take().map_or(0, |t| t.elapsed());
                let cancelled = s.stopping();
                s.stop = None;
                if cancelled || !s.current.as_ref().is_some_and(servers::Report::valid) {
                    s.current = None;
                    s.note = if cancelled {
                        "Проверка остановлена. История не изменилась."
                    } else {
                        "Не все этапы проверки завершились."
                    }
                    .into();
                    return;
                }
                let report = s.current.as_mut().unwrap();
                report.time = servers::stamp();
                report.context = context;
                report.proxy = proxy;
                report.seconds = seconds;
                s.trial.finished = Some(Instant::now());
                let (ok, total) = report.counts();
                let skipped=report.skipped();
                let unstable=report.unstable();
                let optional=report.optional_count();
                let failed=total.saturating_sub(ok+unstable);
                if let Some(warning) = s.save_result() {
                    s.note = warning.into()
                }
                self.log(format!("Связь с серверами · успешно {ok} из {total} · сбоев {failed} · нестабильно {unstable} · пропущено {skipped} · дополнительных {optional}"));
                if self.side == Side::Tool(Tool::Servers) {
                    self.flash = None
                }
                self.play(Sound::Completion);
            }
        }
    }
    fn server_back(&mut self) -> bool {
        let s = &mut self.scene.servers;
        if s.selected.take().is_some() {
            s.archive = true
        } else if s.archive {
            s.archive = false
        } else {
            return false;
        }
        s.expanded.clear();
        s.trials_open = false;
        self.reset_server_scroll();
        true
    }
    fn server_action(&mut self, k: &str) {
        if matches!(
            k,
            "srv-trial"
                | "srv-start-trial"
                | "srv-stop-trial"
                | "srv-accept-mode"
                | "srv-revert-mode"
                | "srv-save-mode"
                | "srv-undo-mode"
        ) {
            self.steam_action(k);
            return;
        }
        let s = &mut self.scene.servers;
        if k == "srv-trials" {
            if !s.busy() && !s.archive && s.report().is_some_and(|r| !r.trials.is_empty()) {
                s.trials_open = !s.trials_open;
            }
            return;
        }
        if let Some(n) = k.strip_prefix("srv-group:") {
            if let Some(t) = n
                .parse::<usize>()
                .ok()
                .and_then(|i| servers::catalog().get(i))
            {
                if !s.expanded.remove(&t.group) {
                    s.expanded.insert(t.group.clone());
                }
            }
            return;
        }
        if k == "srv-open" {
            self.show(Side::Tool(Tool::Servers));
            return;
        }
        if s.busy() {
            if k == "srv-run"
                && let Some(stop) = &s.stop
            {
                stop.store(true, Ordering::Release);
            }
            return;
        }
        s.expanded.clear();
        s.trials_open = false;
        s.note.clear();
        match k {
            "srv-history" => {
                s.selected = None;
                s.archive = !s.archive;
            }
            "srv-quick" | "srv-full" => {
                s.archive = false;
                s.selected = None;
                if s.quick != (k == "srv-quick") {
                    s.trial.finished = None;
                    s.trial.proposal = None;
                }
                s.quick = k == "srv-quick";
                if s.current.as_ref().is_none_or(|v| v.quick != s.quick) {
                    s.current = s.history.iter().find(|r| r.quick == s.quick).cloned();
                }
            }
            "srv-run" => {
                s.archive = false;
                s.selected = None;
                let quick = s.quick;
                let active = self.extra.active.clone().filter(|c| {
                    !self.extra.working
                        && c == &Choice::from(&self.conf)
                        && c.v2
                        && c.custom.is_none()
                });
                s.trial.pid = self.extra.active_pid;
                s.trial.finished = None;
                s.trial.proposal = None;
                let pid = self.tg_pid.filter(|_| self.tg_owned && !self.tg_busy);
                s.epoch = s.epoch.wrapping_add(1);
                let id = s.epoch;
                let token = Arc::new(AtomicBool::new(false));
                s.stop = Some(token.clone());
                s.clock = Some(servers::Clock::start(&s.history, quick, false));
                s.current = Some(servers::Report {
                    strategy: self
                        .extra
                        .active
                        .as_ref()
                        .map(Choice::label)
                        .unwrap_or_else(|| "Текущее соединение".into())
                        .chars()
                        .filter(|x| !x.is_control())
                        .take(260)
                        .collect(),
                    quick,
                    ..Default::default()
                });
                let tx = self.tx.clone();
                if std::thread::Builder::new()
                    .spawn(move || {
                        let send = |e| tx.send(Event::Extra(ExtraEvent::Servers(e))).is_ok();
                        let fingerprint = || {
                            active
                                .as_ref()
                                .filter(|c| zapret::steam::slot(c).is_ok())
                                .and_then(|c| zapret::steam::fingerprint(c).ok())
                                .unwrap_or_default()
                        };
                        let before = fingerprint();
                        let proxy = pid.and_then(servers::Proxy::capture);
                        servers::run_with_progress(
                            &servers::targets(quick),
                            proxy.map(|p| p.pid),
                            &token,
                            true,
                            |key,repeat| {
                                if !send(ServerEvent::Started(id,key.to_owned(),repeat)) {
                                    token.store(true,Ordering::Release);
                                }
                            },
                            |r| {
                                if !send(ServerEvent::Row(id, r)) {
                                    token.store(true, Ordering::Release)
                                }
                            },
                        );
                        send(ServerEvent::End(
                            id,
                            if before == fingerprint() && proxy.is_some_and(servers::Proxy::live) {
                                before
                            } else {
                                String::new()
                            },
                            proxy,
                        ));
                    })
                    .is_err()
                {
                    s.stop = None;
                    s.clock = None;
                    s.current = None;
                    s.note = "Не удалось запустить проверку".into();
                }
            }
            _ if k.starts_with("srv-report:") => {
                if let Some(i) = k[11..]
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n < s.history.len())
                {
                    s.selected = Some(i);
                    s.archive = false;
                }
            }
            _ => return,
        }
        self.reset_server_scroll();
    }
}
impl Board<'_, '_, '_> {
    fn server_panel(&mut self) -> f32 {
        let u = self.ui;
        let s = &u.scene.servers;
        if s.archive {
            self.title(19., 18., 210., "История проверок");
            self.outline(245., 12., 86., 29., "Закрыть", "srv-history");
            self.body(19.,54.,309.,40.,"Последние 20 проверок на этом устройстве. Выберите строку, чтобы увидеть подробности.");
            let mut y = 106.;
            if s.history.is_empty() {
                self.sub(20., y, 309., "Завершённых проверок пока нет");
                return y + 45.;
            }
            for (i, r) in s.history.iter().enumerate() {
                let (ok, n) = r.counts();
                let details = r.seconds > 0 || !r.strategy.is_empty();
                let h = if details { 87. } else { 62. };
                self.card(17., y, 317., h);
                self.label(32., y + 11., 202., r.caption(), 12.9, FG, true);
                self.sub(32., y + 32., 243., r.time.clone());
                if details {
                    let mut line = vec![];
                    if r.seconds > 0 {
                        line.push(servers::duration(r.seconds))
                    }
                    if r.unstable() > 0 {
                        line.push(format!("Нестабильно {}", r.unstable()))
                    }
                    if !r.strategy.is_empty() {
                        line.push(r.strategy.clone())
                    }
                    self.sub(32., y + 54., 285., line.join(" · "));
                }
                self.right(
                    235.,
                    y + 18.,
                    64.,
                    format!("{ok}/{n}"),
                    13.,
                    if n>0 && ok == n { GREEN } else { TEXT },
                    true,
                );
                self.icon(306., y + 21., 13., "ChevronRight");
                self.hit(17., y, 317., h, format!("srv-report:{i}"));
                y += h + 7.;
            }
            return y + 17.;
        }
        let report = s.report();
        let from_archive = s.selected.is_some();
        let comparing = !from_archive && s.trial.cancel.is_some();
        let quick = report.map_or(s.quick, |r| r.quick);
        let entries = servers::targets(quick);
        let total = entries.len();
        let mut y = 14.;
        if from_archive {
            self.title(
                19.,
                y + 3.,
                192.,
                if quick {
                    "Быстрая проверка"
                } else {
                    "Полная проверка"
                },
            );
            self.outline(229., y, 103., 30., "К истории", "back");
            y += 38.;
        } else if comparing {
            self.section(24., y + 8., "ПОДБОР СТРАТЕГИИ");
            y += 38.;
        } else {
            let items = [
                (true, "srv-quick", "Быстрая"),
                (false, "srv-full", "Полная"),
            ].map(|(quick, key, label)| (129., format!("{label} · {}", servers::targets(quick).len()), key));
            self.pill_choices("server-depth", 17., y, 34., 7., &items, (!s.quick) as usize);
            self.icon_button(
                Face::new(294., y, 34., 34.),
                Face::new(289., y, 45., 34.),
                "History",
                19.,
                FG,
                0.86,
                "srv-history",
            );
            y += 46.;
        }
        let n = report.map_or(0, |r| r.rows.len());
        let (ok, count) = report.map_or((0, 0), |r| r.counts());
        let done = report.is_some() && !s.busy();
        self.card(17., y, 317., 85.);
        let label = if comparing {
            if s.trial.recovering {
                "Возврат настроек".into()
            } else if !s.trial.comparing {
                "Применение режима".into()
            } else {
                "Сравнение режимов".into()
            }
        } else if s.stopping() {
            "Останавливаю…".into()
        } else if s.busy() {
            format!("Проверено {n} из {total}")
        } else if done {
            if count==0 {"Нет измерений".to_owned()}else{format!("Проверки · {ok} из {count}")}
        } else {
            "Проверка связи".into()
        };
        self.title(31., y + 15., 184., label);
        let sub = if comparing {
            "Исходная проверка ниже".into()
        } else if done {
            report.unwrap().time.clone()
        } else if s.busy() {
            format!("{} %", 100 * n / total)
        } else if quick {
            "Основные адреса".into()
        } else {
            "Все адреса и файлы".into()
        };
        self.sub(31., y + 38., if from_archive { 271. } else { 172. }, sub);
        if !from_archive && !comparing {
            if s.busy() {
                self.outline(210., y + 21., 110., 30., "Остановить", "srv-run")
            } else {
                self.solid(
                    210.,
                    y + 21.,
                    110.,
                    30.,
                    if done {
                        "Повторить"
                    } else {
                        "Проверить"
                    },
                    "srv-run",
                )
            }
        }
        self.panel(31., y + 67., 289., 4., 2., LINE);
        if n > 0 && !comparing {
            self.panel(
                31.,
                y + 67.,
                289. * n as f32 / total as f32,
                4.,
                2.,
                if !done { BLUE } else if count==0 || ok<count { 0xeab308 } else { GREEN },
            );
        }
        y += 93.;
        if let Some(clock) = &s.clock {
            self.sub(24., y, 304., clock.label());
            y += 27.;
        }
        if !s.note.is_empty() && !from_archive {
            let h = if s.note.chars().count() > 81 {
                68.
            } else {
                44.
            };
            self.body(24., y, 303., h, s.note.clone());
            y += h + 4.;
        }
        if report.is_none() {
            self.card(17., y, 317., 153.);
            self.title(31., y + 13., 281., "Что проверяем");
            self.body(31.,y+39.,285.,51.,"Steam, лаунчер Epic Games, Discord, YouTube, Telegram, Twitch, GitHub и соединение по UDP.");
            self.body(
                31.,
                y + 92.,
                285.,
                55.,
                "Используем открытые файлы. Сохранения и переписка остаются на устройстве.",
            );
            y += 164.;
        }
        if let Some(r) = report {
            if done {
                let failures=count.saturating_sub(ok+r.unstable());
                if failures>0 {
                    self.label(24.,y,304.,format!("Не прошли проверку · {failures}"),13.,0xfbbf24,true);
                    y+=24.;
                    for row in r.rows.iter().filter(|v| !v.passed() && !v.skipped && !v.unstable()
                        && v.target().is_some_and(|t|!t.optional() && t.kind!="speed")).take(3) {
                        if let Some(t)=row.target() {
                            self.label(24.,y,302.,format!("{} · {}",t.group,t.title),12.5,FG,true);
                            self.sub(24.,y+19.,302.,row.detail.clone());
                            y+=43.;
                        }
                    }
                }
                if r.optional_count()!=0 {
                    self.sub(24.,y,302.,format!("Вне общей оценки · {}",r.optional_count()));
                    y+=24.;
                }
                if r.seconds > 0 || !r.strategy.is_empty() {
                    let prefix = if r.seconds > 0 {
                        format!("{} · ", servers::duration(r.seconds))
                    } else {
                        String::new()
                    };
                    self.sub(24., y, 302., format!("{prefix}{}", r.strategy));
                    y += 25.;
                }
                if r.unstable() > 0 {
                    self.label(
                        24.,
                        y,
                        304.,
                        format!("Нестабильно · {}. Успешна 1 из 2 попыток", r.unstable()),
                        12.2,
                        0xeab308,
                        true,
                    );
                    y += 26.;
                }
                if let Some(t) = &r.trial
                    && (from_archive || s.note.is_empty())
                {
                    self.body(24., y, 302., 45., t.reason.clone());
                    y += 48.;
                }
            }
            if done && r.skipped() != 0 {
                self.body(
                    23.,
                    y + 3.,
                    if from_archive { 300. } else { 174. },
                    45.,
                    format!("TgWsProxy · пропущено {}", r.skipped()),
                );
                if !from_archive && !u.tg_owned && !u.status.2 && !u.tg_busy {
                    self.outline(193., y + 2., 140., 31., "Включить TGWS", "srv-tg")
                }
                y += 50.;
            }
            if let Some(speed) = r
                .rows
                .iter()
                .find(|v| v.target().is_some_and(|t| t.kind == "speed"))
            {
                let extra=if speed.first.is_some(){22.}else{0.};
                self.card(17., y, 317., 56.+extra);
                self.label(31., y + 8., 272., "Загрузка · 256 КБ", 12., TEXT, false);
                if let Some(first)=&speed.first {
                    self.label(31.,y+28.,283.,format!("1 · {}",first.detail),12.5,if first.ok {GREEN}else{TEXT},false);
                }
                let detail=if speed.first.is_some(){format!("2 · {}",speed.detail)}else{speed.detail.clone()};
                self.label(31.,y+28.+extra,283.,detail,12.5,if speed.ok || speed.recovered {GREEN}else{TEXT},true);
                y += 65.+extra;
            }
        }
        if done && let Some(r) = report {
            y = self.steam_controls(y, r, from_archive);
        }
        for section in 0..3 {
            let mut groups = Vec::<&str>::new();
            for t in &entries {
                let part = if t.mode > 0
                    || matches!(
                        t.group.as_str(),
                        "Облако и сохранения" | "Вход, чат и площадки"
                    ) {
                    0
                } else if t.group == "Необязательные" {
                    2
                } else {
                    1
                };
                if section == part && !groups.contains(&t.group.as_str()) {
                    groups.push(&t.group);
                }
            }
            if groups.is_empty() {
                continue;
            }
            self.section(
                24.,
                y + 10.,
                ["STEAM", "САЙТЫ И СЕРВИСЫ", "НЕОБЯЗАТЕЛЬНЫЕ"][section],
            );
            y += 34.;
            for group in groups {
                let open = s.expanded.contains(group);
                let list = entries
                    .iter()
                    .copied()
                    .filter(|t| t.group == group)
                    .collect::<Vec<_>>();
                let i = servers::catalog()
                    .iter()
                    .position(|t| t.key == list[0].key)
                    .unwrap();
                let rows = report.map_or(&[][..], |r| r.rows.as_slice());
                let completed = rows
                    .iter()
                    .filter(|r| r.target().is_some_and(|t| t.group == group))
                    .collect::<Vec<_>>();
                let good = completed.iter().filter(|v| v.passed()).count();
                let measured = completed.iter().filter(|v| !v.skipped).count();
                let h = 46.
                    + if open {
                        58. * list.len() as f32
                            + completed.iter().filter(|v| v.first.is_some()).count() as f32 * 23.
                            + 6.
                    } else {
                        0.
                    };
                self.card(17., y, 317., h);
                self.label(31., y + 14., 200., group.to_string(), 12.7, FG, true);
                let color = if measured == 0 {
                    TEXT
                } else if good == measured {
                    GREEN
                } else {
                    0xeab308
                };
                let text = if completed.is_empty() {
                    format!("{} ", list.len())
                } else if measured == 0 {
                    "—".into()
                } else {
                    format!("{good}/{measured}")
                };
                self.right(235., y + 14., 60., text, 12.5, color, true);
                self.icon(
                    305.,
                    y + 14.,
                    15.,
                    if open { "ChevronDown" } else { "ChevronRight" },
                );
                self.hit_row(17., y, 317., 46., 317., format!("srv-group:{i}"));
                y += 46.;
                if open {
                    for t in list {
                        self.line(31., y, 287.);
                        let row = rows.iter().find(|v| v.key == t.key);
                        let color = match row {
                            Some(v) if v.unstable() => 0xeab308,
                            Some(v) if v.passed() => GREEN,
                            Some(v) if !v.skipped => 0xf87171,
                            _ => TEXT,
                        };
                        self.panel(32., y + 16., 6., 6., 3., color);
                        let name = if row.is_some_and(|r| r.unstable()) {
                            format!("1 из 2 · {}", t.title)
                        } else {
                            t.title.clone()
                        };
                        self.label(48., y + 9., 272., name, 12.5, FG, true);
                        if let Some(r) = row
                            && let Some(first) = &r.first
                        {
                            self.sub(48., y + 29., 272., format!("1 · {}", first.detail));
                            self.sub(48., y + 52., 272., format!("2 · {}", r.detail));
                            y += 81.;
                            continue;
                        }
                        let detail = row.map(|v| v.detail.clone()).unwrap_or_else(|| {
                            if s.busy() {
                                match s.running.get(&t.key) {
                                    Some(true) => "Повторная проверка…",
                                    Some(false) => "Проверяем…",
                                    None => "Ожидает проверки",
                                }.into()
                            } else if t.kind == "tgws" {
                                "Через локальный TgWsProxy".into()
                            } else {
                                t.url.split('/').nth(2).unwrap_or(&t.url).to_string()
                            }
                        });
                        self.sub(48., y + 29., 272., detail);
                        y += 58.
                    }
                    y += 6.;
                }
                y += 6.
            }
        }
        y + 14.
    }
}
