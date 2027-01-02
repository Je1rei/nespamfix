use crate::processes::review;
#[derive(Default)]
struct FamilyUi {
    name: String,
    loading: bool,
    nodes: Vec<review::Node>,
    past: Vec<String>,
    message: String,
}
#[derive(Default)]
struct DisconnectUi {
    exiting: bool,
    report: Option<review::Report>,
    selected: std::collections::HashSet<review::Id>,
    open: std::collections::HashSet<String>,
    confirm: bool,
    message: String,
    loading: bool,
    preview: bool,
    preview_id: u64,
}
impl DisconnectUi {
    fn invalidate(&mut self) {
        let id = self.preview_id.wrapping_add(1);
        *self = Self {
            preview_id: id,
            ..Default::default()
        }
    }
}
impl Ui {
    fn expand_family(&mut self, name: &str) {
        if self.side != Side::Routing || !crate::selection::app_name(name) {
            return;
        }
        let close = self.scene.family.name == name;
        self.scene.family = Default::default();
        if !close {
            self.scene.family.name = name.into();
            self.refresh_family()
        }
    }
    fn refresh_family(&mut self) {
        let family = &mut self.scene.family;
        if self.side != Side::Routing || family.name.is_empty() || family.loading {
            return;
        }
        family.loading = true;
        let tx = self.tx.clone();
        let name = family.name.clone();
        std::thread::spawn(move || {
            let nodes = review::details(&name);
            let _ = tx.send(Event::Family(name, nodes));
        });
    }
    fn receive_family(&mut self, name: String, result: Result<Vec<review::Node>, String>) {
        let state = &mut self.scene.family;
        if self.side != Side::Routing || state.name != name {
            return;
        }
        state.loading = false;
        state.message.clear();
        match result {
            Ok(nodes) => {
                for n in nodes.iter().filter(|n| n.depth > 0) {
                    if !state.past.contains(&n.name) && state.past.len() < 64 {
                        state.past.push(n.name.clone())
                    }
                }
                state.nodes = nodes;
            }
            Err(e) => {
                state.nodes.clear();
                state.message = e;
            }
        }
    }
    fn start_review(&mut self, stop: Option<StopIntent>) {
        if self.busy || self.scene.review.loading && !self.scene.review.preview {
            return;
        }
        self.scene.review.invalidate();
        self.show(Side::Review);
        self.scene.stop_after_disconnect = stop;
        self.send_review(review::Action::Inspect)
    }
    fn send_review(&mut self, action: review::Action) {
        let r = &mut self.scene.review;
        if self.busy || r.loading || r.preview || self.side != Side::Review {
            return;
        }
        let inspect = matches!(action, review::Action::Inspect);
        if !inspect && r.report.is_none() {
            return;
        }
        let epoch = r.report.as_ref().map_or(0, |v| v.epoch);
        let intent = matches!(action, review::Action::Keep | review::Action::Proceed(_))
            .then(|| self.scene.stop_after_disconnect.clone())
            .flatten();
        let req = review::Request {
            epoch,
            active: self.vpn_active,
            action,
        };
        r.loading = self.commands.send(Cmd::Review(req, intent)).is_ok();
        self.busy = r.loading;
        r.message = if r.loading {
            "Проверяю процессы…".into()
        } else {
            "Движок недоступен".into()
        };
        r.confirm = false;
    }
    fn preview_review(&mut self) {
        if self.busy || self.vpn_active || self.guard == Some(true) {
            return;
        }
        let Ok(plan) = Plan::read_settings(&self.conf) else {
            self.log("Проверьте настройки туннеля");
            return;
        };
        self.scene.review.invalidate();
        self.show(Side::Review);
        let r = &mut self.scene.review;
        r.preview = true;
        r.loading = true;
        let tx = self.tx.clone();
        let id = r.preview_id;
        std::thread::spawn(move || {
            let _ = tx.send(Event::Preview(id, review::read(&plan)));
        });
    }
    fn apply_review(&mut self, result: Result<review::Report, String>) {
        let r = &mut self.scene.review;
        r.confirm = false;
        r.selected.clear();
        match result {
            Err(e) => {
                r.message = e;
                r.report = None;
            }
            Ok(mut report) => {
                // Both preview and disconnect supply a verified process snapshot.
                // Reuse its exact paths instead of enumerating all processes again.
                let mut seen = std::collections::HashSet::new();
                let paths: Vec<_> = report.rows.iter()
                    .map(|row| &row.id.path)
                    .filter(|path| seen.insert(path.as_str()))
                    .cloned()
                    .collect();
                if !paths.is_empty() {
                    self.app_icons.request(&self.tx, paths, false);
                }
                if report.rows.len() <= 9 {
                    r.open
                        .extend(report.rows.iter().map(|row| row.family.clone()))
                }
                r.message = std::mem::take(&mut report.message);
                r.report = Some(report);
            }
        }
    }
    fn review_action(&mut self, k: &str) {
        if self.side == Side::Tunnel && k == "review-preview" {
            self.preview_review();
            return;
        }
        if self.side != Side::Review || self.scene.review.loading || self.busy {
            return;
        }
        if k == "review-cancel" {
            self.back();
            return;
        }
        if k == "review-refresh" {
            if self.scene.review.preview {
                self.preview_review()
            } else {
                self.send_review(review::Action::Inspect)
            }
            return;
        }
        let r = &mut self.scene.review;
        let Some(report) = &r.report else { return };
        let read = |prefix: &str| {
            k.strip_prefix(prefix)
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|i| report.rows.get(i))
        };
        if let Some(row) = read("review-family-") {
            if !r.open.remove(&row.family) {
                r.open.insert(row.family.clone());
            }
            r.confirm = false;
            return;
        }
        if r.preview {
            return;
        }
        if let Some(row) = read("review-group-") {
            review::toggle_family(&report.rows, &row.family, &mut r.selected);
            r.confirm = false;
            r.message.clear();
            return;
        }
        if let Some(row) = read("review-row-") {
            if !r.selected.remove(&row.id) {
                r.selected.insert(row.id.clone());
            }
            r.confirm = false;
            r.message.clear();
            return;
        }
        let action = match k {
            "review-keep" if report.active && report.held && r.selected.is_empty() => {
                review::Action::Keep
            }
            "review-close" if !r.selected.is_empty() && !r.confirm => {
                r.confirm = true;
                return;
            }
            "review-end" if !r.selected.is_empty() && r.confirm => {
                review::Action::End(r.selected.iter().cloned().collect())
            }
            "review-proceed"
                if r.selected.is_empty()
                    && !report.awaiting_exit
                    && !report.rows.iter().any(|v| v.required) =>
            {
                review::Action::Proceed(report.rows.iter().map(|v| v.id.clone()).collect())
            }
            _ => return,
        };
        self.send_review(action)
    }
}
impl Board<'_, '_, '_> {
    fn family_details(&mut self, mut y: f32) -> f32 {
        let f = &self.ui.scene.family;
        let inactive = if f.message.is_empty() {
            "Не запущено"
        } else {
            f.message.as_str()
        };
        if f.nodes.is_empty() {
            self.sub(
                48.,
                y + 1.,
                365.,
                if f.loading {
                    "Читаю список процессов…"
                } else {
                    inactive
                }
                .to_owned(),
            );
            y += 25.;
        }
        for n in &f.nodes {
            let x = 47. + (n.depth.min(5) as f32) * 14.;
            self.application_icon(x,y+2.,14.,&n.name);
            self.label(x+20., y, 287. - x, n.name.clone(), 12., TEXT, false);
            self.right(309., y, 102., format!("PID {}", n.pid), 11.5, TEXT, false);
            y += 23.;
        }
        for name in f
            .past
            .iter()
            .filter(|n| !f.nodes.iter().any(|r| &r.name == *n))
        {
            self.sub(62., y, 341., format!("{name}  ·  не запущен"));
            y += 23.;
        }
        y + 5.
    }
    fn review_view(&mut self) -> f32 {
        let r = &self.ui.scene.review;
        let report = r.report.as_ref();
        let rows = report.map(|v| v.rows.as_slice()).unwrap_or_default();
        let held = report.is_some_and(|v| v.held);
        let keep = held && report.is_some_and(|v| v.active);
        let parked_guard =
            r.exiting && !self.ui.vpn_active && !self.ui.recovering && self.ui.guard == Some(true);
        let required = rows.iter().filter(|row| row.required).count();
        let heading = if r.exiting {
            "Выход из Nespamfix"
        } else if r.preview {
            "При отключении VPN"
        } else if self.ui.vpn_active {
            "Отключение VPN"
        } else {
            "Снятие блокировки"
        };
        self.label(18., 12., 313., heading, 17., FG, true);
        if !r.loading {
            self.outline(341., 8., 121., 30., "Обновить", "review-refresh")
        }
        self.body(19.,48.,434.,49.,if r.preview{
       "Предпросмотр по текущим настройкам. Здесь нельзя завершить процесс или изменить подключение."
    }else if parked_guard {
       "После выхода можно оставить блокировку. Для её снятия сначала закройте обязательные процессы."
    }else if r.exiting && keep {
       "При выходе VPN отключится. Можно сохранить блокировку. Чтобы снять её, сначала закройте обязательные процессы."
    }else if keep{
       "Можно оставить выбранные приложения без сети. Чтобы снять блокировку, сначала закройте обязательные процессы."
    }else{
       "Сначала закройте обязательные процессы. Остальные приложения смогут подключаться напрямую."
    });
        let count = if r.loading {
            "Проверяю процессы…".to_string()
        } else if report.is_none() {
            "Нужна повторная проверка".into()
        } else if rows.is_empty() {
            "Активных приложений нет".into()
        } else {
            format!(
                "Выбрано {} из {}   ·   Обязательных {required}",
                r.selected.len(),
                rows.len()
            )
        };
        self.label(19., 101., 444., count, 13., FG, true);
        let list_height = (self.height - 381.).clamp(115., 375.);
        self.card(17., 130., 446., list_height);
        let p = self.clip_start();
        let mut y = 0.;
        let mut group = "";
        let mut expanded = false;
        for (i, row) in rows.iter().enumerate() {
            if group != row.family {
                let n = rows[i..]
                    .iter()
                    .take_while(|r| r.family == row.family)
                    .count();
                group = &row.family;
                expanded = r.open.contains(group);
                if y > 0. {
                    self.line(11., y, 403.);
                }
                self.face_glyph(
                    Face::new(4., y, 29., 37.),
                    16.,
                    if expanded {
                        "ChevronDown"
                    } else {
                        "ChevronRight"
                    },
                    TEXT,
                    1.,
                );
                let selected = rows[i..i + n]
                    .iter()
                    .filter(|row| r.selected.contains(&row.id))
                    .count();
                if !r.preview {
                    self.glass_check(
                        37.,
                        y + 10.,
                        17.,
                        selected == n,
                        selected > 0 && selected < n,
                    );
                }
                let icon_x = if r.preview { 36. } else { 63. };
                let artwork = review::family_icon_path(&rows[i..i + n]);
                self.application_icon(icon_x, y + 9.5, 18., artwork);
                let x = icon_x + 25.;
                let title = if selected == 0 {
                    format!("{group} · {n}")
                } else {
                    format!("{group} · {selected}/{n}")
                };
                self.label(x, y + 9., 247. - x, title, 13., FG, true);
                self.right(
                    251.,
                    y + 9.,
                    165.,
                    if row.required {
                        "Обязательно"
                    } else {
                        "Можно оставить"
                    },
                    12.,
                    if row.required { 0xf6ac60 } else { TEXT },
                    false,
                );
                if r.preview {
                    self.hit(4., y, 417., 37., format!("review-family-{i}"));
                } else {
                    self.hit(4., y, 29., 37., format!("review-family-{i}"));
                    self.hit(33., y, 388., 37., format!("review-group-{i}"));
                }
                y += 38.;
            }
            if expanded {
                let checked = r.selected.contains(&row.id);
                if !r.preview {
                    self.glass_check(39., y + 4., 17., checked, false);
                    self.hit(27., y, 389., 28., format!("review-row-{i}"));
                }
                let icon_x = if r.preview { 39. } else { 66. };
                self.application_icon(icon_x, y + 6., 14., &row.id.path);
                self.label(
                    icon_x + 21.,
                    y + 2.,
                    209.,
                    row.name.clone(),
                    12.5,
                    TEXT,
                    false,
                );
                self.right(
                    301.,
                    y + 2.,
                    114.,
                    format!("PID {}", row.id.pid),
                    12.,
                    TEXT,
                    false,
                );
                y += 29.;
            }
        }
        if y == 0. {
            self.body(
                19.,
                18.,
                382.,
                66.,
                if r.loading {
                    "Читаю список приложений…"
                } else if report.is_some() {
                    "Перед отключением список будет проверен ещё раз."
                } else {
                    "Проверить список не удалось. Защита не изменена."
                },
            );
        }
        self.clip_end(p, 23., 136., 434., list_height - 12., y + 4., "review-list");
        let mut dy = 142. + list_height;
        let msg = if r.confirm {
            format!(
                "Завершить выбранные процессы ({})? Несохранённые данные будут потеряны. Подключение пока не изменится.",
                r.selected.len()
            )
        } else if !r.message.is_empty() {
            r.message.clone()
        } else if r.preview {
            "Список открывается только для просмотра.".into()
        } else if !r.selected.is_empty() {
            "Сохраните работу. После подтверждения завершатся только выбранные процессы.".to_owned()
        } else if required > 0 {
            "Закройте приложения сами или отметьте процессы для завершения и подтвердите выбор."
                .into()
        } else {
            "После подтверждения проверим список ещё раз.".into()
        };
        self.body(20., dy, 436., 54., msg);
        dy += 57.;
        if !r.loading {
            if (keep || parked_guard) && r.selected.is_empty() {
                self.outline(
                    18.,
                    dy,
                    443.,
                    33.,
                    if r.exiting {
                        "Выйти и сохранить блокировку"
                    } else {
                        "Отключить и сохранить блокировку"
                    },
                    if parked_guard {
                        "review-preserve-exit"
                    } else {
                        "review-keep"
                    },
                );
                dy += 43.
            }
            self.outline(
                18.,
                dy,
                121.,
                35.,
                if r.preview {
                    "Назад"
                } else {
                    "Отмена"
                },
                "review-cancel",
            );
            if !r.preview && report.is_some() {
                if !r.selected.is_empty() {
                    self.outline(
                        147.,
                        dy,
                        314.,
                        35.,
                        if r.confirm {
                            "Подтвердить завершение"
                        } else {
                            "Завершить выбранные…"
                        },
                        if r.confirm {
                            "review-end"
                        } else {
                            "review-close"
                        },
                    )
                } else if required == 0 && !report.is_some_and(|v| v.awaiting_exit) {
                    let title = if r.exiting && held {
                        "Снять блокировку и выйти"
                    } else if r.exiting {
                        "Отключить VPN и выйти"
                    } else if keep {
                        "Отключить и снять блокировку"
                    } else if held {
                        "Снять блокировку"
                    } else {
                        "Отключить VPN"
                    };
                    self.outline(147., dy, 314., 35., title, "review-proceed")
                } else {
                    self.outline(147., dy, 314., 35., "Проверить ещё раз", "review-refresh")
                }
            }
        }
        dy + 53.
    }
}
