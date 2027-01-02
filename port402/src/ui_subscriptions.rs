// Server groups can be expanded, filtered, pinged or refreshed without
// selecting one. Results are discarded as soon as the saved profile changes.
type GroupPoint = (usize, usize);
type BatchRefresh = (u64, Vec<Result<Account, String>>);
// This immutable copy follows the worker, including automatic retries.
// The account on disk may already refer to the next manual connection.
struct ConnectedVpn {
    profile: crate::vpn::Profile,
    plan: Plan,
    include: bool,
    rules: Option<crate::vpn::Routing>,
}
impl ConnectedVpn {
    fn new(a: &Account, plan: &Plan, include: bool) -> Self {
        Self {
            profile: a.sub.profiles[a.selected].clone(),
            plan: plan.clone(),
            include,
            rules: a.rules().filter(|_| include).cloned(),
        }
    }
}
#[derive(Default)]
struct SubscriptionUi {
    connected: Option<ConnectedVpn>,
    revision: u64,
    epoch: u64,
    expanded: std::collections::BTreeMap<usize, bool>,
    latencies: std::collections::HashMap<GroupPoint, Option<u128>>,
    waiting: std::collections::HashSet<GroupPoint>,
    cancel: Option<Arc<AtomicBool>>,
    manual: bool,
    problem: Option<String>,
    measured:usize,
    attempts:usize,
}
impl SubscriptionUi {
    fn expanded(&self, g: usize) -> bool {
        self.expanded.get(&g).copied().unwrap_or(g == 0)
    }
    fn end(&mut self) {
        if let Some(token) = self.cancel.take() {
            token.store(true, Ordering::Release)
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.waiting.clear();
    }
    fn invalidate(&mut self) {
        self.end();
        self.revision = self.revision.wrapping_add(1);
        self.latencies.clear();
        self.expanded.clear();
        self.problem = None;
    }
}
impl Drop for SubscriptionUi {
    fn drop(&mut self) {
        self.end()
    }
}
impl Ui {
    fn connected_vpn(&self) -> Option<&ConnectedVpn> {
        self.scene
            .subscriptions
            .connected
            .as_ref()
            .filter(|_| self.vpn_active)
    }
    fn selected_server(&self) -> Option<&crate::vpn::Profile> {
        self.account
            .as_ref()
            .and_then(|a| a.sub.profiles.get(a.selected))
    }
    fn session_changes(&self) -> (bool, bool) {
        let Some(current) = self.connected_vpn() else {
            return (false, false);
        };
        let other_profile = self.selected_server() != Some(&current.profile);
        let include = self.flag("useRouting");
        let rules = self
            .account
            .as_ref()
            .and_then(|a| a.rules())
            .filter(|_| include);
        let changed = current.include != include
            || current.rules.as_ref() != rules
            || Plan::read_settings(&self.conf).as_ref().ok() != Some(&current.plan);
        (other_profile, changed)
    }
    fn saved_servers(&mut self, a: Option<Account>) {
        self.scene.subscriptions.invalidate();
        self.account = a;
        if !self.vpn_active {
            self.ping = None;
            self.vpn_message.clear();
        }
    }
    fn update_subscriptions(&mut self, sources: Vec<String>, manual: bool) {
        if self.refreshing || self.busy || self.port.is_some() {
            if manual {
                self.log("Дождитесь окончания операции и отключите SOCKS5")
            }
            return;
        }
        if sources.is_empty() {
            if manual {
                self.log("Нет адреса подписки")
            }
            return;
        }
        self.refreshing = true;
        let panel = &mut self.scene.subscriptions;
        panel.manual = manual;
        let rev = panel.revision;
        for url in &sources {
            self.attempts.insert(url.clone(), Instant::now());
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let list = sources.into_iter().map(Account::import).collect();
            let _ = tx.send(Event::Refreshed((rev, list)));
        });
    }
    fn refresh_result(&mut self, (rev, results): BatchRefresh) {
        self.refreshing = false;
        let manual = std::mem::take(&mut self.scene.subscriptions.manual);
        if self.scene.subscriptions.revision != rev || self.busy || self.port.is_some() {
            if manual {
                self.log("Список изменился. Повторите обновление подписок")
            }
            return;
        }
        let Some(mut account) = self.account.clone() else {
            return;
        };
        let n = results.len();
        let mut count = 0;
        for fresh in results.into_iter().flatten() {
            if account.refresh(fresh.current) {
                count += 1
            }
        }
        if count == 0 {
            self.vpn_message = "Не удалось обновить подписки. Сохранены предыдущие серверы.".into();
            self.log(self.vpn_message.clone());
            return;
        }
        let open = self.scene.subscriptions.expanded.clone();
        if self.commit_account(account) {
            self.scene.subscriptions.expanded = open;
            let msg = if count == n {
                format!("Обновлено подписок · {count}")
            } else {
                format!("Обновлено {count} из {n}. Остальные оставлены без изменений.")
            };
            if manual || count < n {
                self.vpn_message = msg.clone()
            }
            self.log(msg)
        }
    }
    fn start_latency(&mut self, group: usize, index: Option<usize>) {
        if self.busy
            || self.recovering
            || self.scene.core.changing
            || self.scene.subscriptions.cancel.is_some()
        {
            self.log("Сначала завершите текущую проверку");
            return;
        }
        let Some(g) = self.account.as_ref().and_then(|a| a.groups().nth(group)) else {
            return;
        };
        let rows = g
            .sub
            .profiles
            .iter()
            .enumerate()
            .filter(|(i, _)| index.is_none_or(|k| k == *i))
            .map(|(i, p)| (group, i, p.clone()))
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return;
        }
        // The connected profile may differ from the current selection.
        let (live, rows): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(_, _, profile)| {
            self.connected_vpn().is_some_and(|v| &v.profile == profile)
        });
        let listener = live.first().map(|(_, _, profile)| {
            let (send, recv) = mpsc::channel();
            let _ = self.commands.send(Cmd::ProbeActive(Box::new(profile.clone()), send));
            recv
        });
        let state = &mut self.scene.subscriptions;
        state.end();
        state.expanded.insert(group, true);
        state.problem = None;
        state.measured=0;
        state.attempts=live.len()+rows.len();
        state.waiting.extend(live.iter().chain(&rows).map(|(g, i, _)| (*g, *i)));
        let token = Arc::new(AtomicBool::new(false));
        state.cancel = Some(token.clone());
        let epoch = state.epoch;
        let active = self.vpn_active;
        let google = Plan::from_settings(&self.conf).google_dns;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = std::thread::scope(|scope| {
                if let Some(listener) = listener {
                    let token = token.clone();
                    let tx = tx.clone();
                    scope.spawn(move || {
                        let value = listener.recv_timeout(Duration::from_secs(3))
                            .map_err(|_| "Подключение изменилось. Повторите проверку пинга.".to_owned())
                            .map(|port| crate::vpn_probe::active(port, &token));
                        for (g, i, _) in live {
                            let _ = tx.send(Event::Latency(epoch, g, i, value.clone()));
                        }
                    });
                }
                crate::vpn_probe::group(rows, active, google, &token, |g, i, v| {
                    let _ = tx.send(Event::Latency(epoch, g, i, v));
                })
            });
            let _ = tx.send(Event::Probed(epoch, result));
        });
    }
    fn accept_latency(
        &mut self,
        epoch: u64,
        g: usize,
        i: usize,
        value: Result<Option<u128>, String>,
    ) {
        let state = &mut self.scene.subscriptions;
        if epoch != state.epoch || !state.waiting.remove(&(g, i)) {
            return;
        }
        let result = match value {
            Ok(Some(v)) => Some(v),
            Ok(None) => {
                state.problem.get_or_insert_with(|| "Не все серверы ответили на проверку пинга через VPN".to_owned());
                None
            }
            Err(e) => {
                state.problem = Some(e);
                None
            }
        };
        state.measured+=usize::from(result.is_some());
        state.latencies.insert((g, i), result);
        if self.vpn_active && self.account.as_ref().and_then(|a| a.groups().nth(g))
            .and_then(|a| a.sub.profiles.get(i))
            .is_some_and(|p| state.connected.as_ref().is_some_and(|v| &v.profile == p)) {
            self.ping = result;
        }
        if g == 0 && self.account.as_ref().is_some_and(|a| a.selected == i) && !self.vpn_active {
            self.ping = result
        }
    }
    fn finish_latency(&mut self, epoch: u64, result: Result<(), String>) {
        let state = &mut self.scene.subscriptions;
        if state.epoch != epoch {
            return;
        }
        state.end();
        let detail=format!("Пинг VPN · ответили {} из {}",state.measured,state.attempts);
        if let Some(e)=result.err().or_else(||state.problem.take()){
            self.log(format!("{detail} · {e}"))
        }else{self.log(detail)}
    }
    fn manual_refresh(&mut self, group: Option<usize>) {
        let sources = self
            .account
            .iter()
            .flat_map(|a| a.groups())
            .enumerate()
            .filter(|(i, _)| group.is_none_or(|g| g == *i))
            .filter_map(|(_, g)| g.source.clone())
            .collect::<Vec<_>>();
        self.update_subscriptions(sources, true)
    }
    fn can_edit_servers(&mut self) -> bool {
        if self.busy || self.port.is_some() || self.refreshing {
            self.log("Дождитесь обновления и отключите SOCKS5");
            return false;
        }
        true
    }
    fn subscription_action(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "sub-add" => {
                if self.side != Side::ServerTools || !self.can_edit_servers() {
                    return;
                }
                let text = std::mem::take(&mut self.search);
                self.show(Side::Vpn);
                self.import(text);
                return;
            }
            "sub-stop" => {
                self.scene.subscriptions.end();
                self.log("Проверка пинга остановлена");
                return;
            }
            _ => (),
        }
        let mut fields = key.split(':');
        let Some(op) = fields.next() else { return };
        let Some(rev) = fields.next().and_then(|s| s.parse::<u64>().ok()) else {
            return;
        };
        if rev != self.scene.subscriptions.revision {
            self.log("Список изменился. Повторите выбор");
            return;
        }
        let Some(index) = fields.next().and_then(|s| s.parse::<usize>().ok()) else {
            return;
        };
        let Some(a) = self.account.as_ref() else {
            return;
        };
        let Some(g) = a.groups().nth(index) else {
            return;
        };
        let row = match fields.next() {
            Some(v) => match v.parse::<usize>() {
                Ok(i) if i < g.sub.profiles.len() => Some(i),
                _ => return,
            },
            None => None,
        };
        if fields.next().is_some() {
            return;
        }
        match op {
            "sub-fold" => {
                let s = &mut self.scene.subscriptions;
                let value = !s.expanded(index);
                s.expanded.insert(index, value);
            }
            "sub-choose" => {
                let Some(i) = row else { return };
                if index == 0 && i == a.selected {
                    return;
                }
                let mut next = a.clone();
                if !self.can_edit_servers() || !next.choose(index, i) {
                    return;
                }
                let mut latency = self.scene.subscriptions.latencies.clone();
                let mut expanded = self.scene.subscriptions.expanded.clone();
                let old_open = self.scene.subscriptions.expanded(0);
                expanded.insert(0, true);
                if index > 0 {
                    expanded.insert(index, old_open);
                }
                if self.commit_account(next) {
                    let state = &mut self.scene.subscriptions;
                    state.expanded = expanded;
                    state.latencies = latency
                        .drain()
                        .map(|((n, j), v)| {
                            (
                                (
                                    if n == 0 {
                                        index
                                    } else if n == index {
                                        0
                                    } else {
                                        n
                                    },
                                    j,
                                ),
                                v,
                            )
                        })
                        .collect();
                    if !self.vpn_active {
                        self.ping = state.latencies.get(&(0, i)).copied().flatten();
                    }
                }
            }
            "sub-refresh" => self.manual_refresh(Some(index)),
            "sub-ping" => self.start_latency(index, row),
            "sub-site" | "sub-open" => {
                if let Some(url) = g
                    .sub
                    .details
                    .website
                    .as_deref()
                    .and_then(crate::vpn::website)
                {
                    if op == "sub-site" {
                        let host = url.host_str().unwrap_or_default();
                        self.prompt(format!("Открыть в браузере сайт подписки {}://{host}? Адрес предоставлен провайдером.",url.scheme()),&key.replacen("sub-site","sub-open",1));
                    } else {
                        cx.open_url(url.as_str())
                    }
                }
            }
            "sub-remove" => {
                let kind = if row.is_some() {
                    "Удалить эту ссылку VLESS из списка?"
                } else if g.source.is_some() {
                    "Удалить подписку и все её серверы?"
                } else {
                    "Удалить все отдельные профили этой группы?"
                };
                if self.can_edit_servers() {
                    self.prompt(kind, &key.replacen("sub-remove", "sub-confirm", 1))
                }
            }
            "sub-confirm" => {
                let copy = a.clone();
                if !self.can_edit_servers() {
                    return;
                }
                match copy.removing(index, row) {
                    Ok(Some(next)) => {
                        if self.commit_account(next) {
                            self.show(Side::Vpn)
                        }
                    }
                    Ok(None) => match copy.remove_current() {
                        Ok(other) => {
                            self.saved_servers(other);
                            self.show(Side::Vpn)
                        }
                        Err(e) => self.log(e),
                    },
                    Err(e) => self.log(e),
                }
            }
            _ => (),
        }
    }
}

fn traffic_value(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "Б";
    for suffix in ["КБ", "МБ", "ГБ", "ТБ", "ПБ"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = suffix;
    }
    if value.fract() < 0.05 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}").replace('.', ",")
    }
}
impl Board<'_, '_, '_> {
    fn subscription_list(&mut self, account: &Account, mut y: f32) -> f32 {
        let u = self.ui;
        let panel = &u.scene.subscriptions;
        let filter = if u.scene.search_servers {
            u.search.trim().to_lowercase()
        } else {
            String::new()
        };
        let rev = panel.revision;
        let mut seen = false;
        for (index, g) in account.groups().enumerate() {
            let label = g.label();
            let matched = label.to_lowercase().contains(&filter);
            let profiles = g
                .sub
                .profiles
                .iter()
                .enumerate()
                .filter(|(_, p)| matched || p.name.to_lowercase().contains(&filter)
                    || crate::server_label::parse(&p.name).name.to_lowercase().contains(&filter))
                .collect::<Vec<_>>();
            if profiles.is_empty() {
                continue;
            }
            seen = true;
            let shown = !filter.is_empty() || panel.expanded(index);
            let details = &g.sub.details;
            let interval = if g.source.is_some() && u.flag("autoUpdateSubscriptions") {
                Some(format!("Автообновление каждые {} ч", u.hours()))
            } else {
                details
                    .update_hours
                    .map(|h| format!("Интервал провайдера · {h} ч"))
            };
            let usage = details.used.is_some() || details.total.is_some();
            let news = crate::server_label::announcement(details.announcement.as_deref().unwrap_or(""));
            let notice_h = if news.is_empty() {
                0.
            } else {
                ((news.chars().count().div_ceil(32) + 1) as f32 * 17.).clamp(34., 140.)
            };
            let head = if interval.is_some() { 64. } else { 49. };
            let meta = if shown {
                (if usage { 33. } else { 0. })
                    + notice_h
                    + if details.invalid_rules { 42. } else { 0. }
            } else {
                0.
            };
            let height = head
                + meta
                + if shown {
                    profiles.len() as f32 * 46. + 6.
                } else {
                    0.
                };
            self.card(17., y, 317., height);
            let mut x = 304.;
            let mut tools = vec![("Trash", "remove")];
            if g.source.is_some() {
                tools.push(("RefreshCw", "refresh"))
            }
            tools.push(("Gauge", "ping"));
            if details
                .website
                .as_deref()
                .and_then(crate::vpn::website)
                .is_some()
            {
                tools.push(("ExternalLink", "site"))
            }
            let fold = format!("sub-fold:{rev}:{index}");
            self.mark_ink(&fold);
            let text_end = x - 29. * (tools.len() - 1) as f32 - 10.;
            self.icon(
                28.,
                y + 16.,
                17.,
                if shown { "ChevronDown" } else { "ChevronRight" },
            );
            self.label(
                52.,
                y + 14.,
                text_end - 52.,
                format!("{} · {}", label, g.sub.profiles.len()),
                13.,
                FG,
                true,
            );
            if let Some(text) = interval {
                self.sub(52., y + 36., 262., text)
            }
            self.hit_row(17., y, 317., head, 317., fold);
            for (glyph, action) in tools {
                self.icon_action(
                    Face::new(x - 6., y + 7., 28., 35.), 16., glyph,
                    format!("sub-{action}:{rev}:{index}"),
                );
                x -= 29.;
            }
            let mut top = y + head;
            if shown {
                if usage {
                    let ratio = match (details.used, details.total) {
                        (Some(a), Some(b)) if b > 0 => (a as f64 / b as f64).min(1.) as f32,
                        _ => 0.,
                    };
                    let value = details
                        .used
                        .map(traffic_value)
                        .unwrap_or_else(|| "—".into());
                    let total = details
                        .total
                        .filter(|&t| t != 0)
                        .map(traffic_value)
                        .unwrap_or_else(|| "без лимита".into());
                    self.recess(31., top, 289., 21., 10.5);
                    if ratio > 0. {
                        let fill = Face::new(31., top, (289. * ratio).max(5.), 21.);
                        self.add(
                            rect(fill.x, fill.y, fill.w, fill.h)
                                .bg(self.ink(if ratio < 1. { BLUE } else { 0xe98452 }, 0.22))
                                .rounded(px(fill.radius())),
                        )
                    }
                    self.center(
                        32.,
                        top + 1.,
                        287.,
                        format!("{value} / {total}"),
                        11.5,
                        FG,
                        FontWeight::MEDIUM,
                    );
                    top += 33.;
                }
                if !news.is_empty() {
                    self.body(32., top, 286., notice_h - 2., news.to_owned());
                    top += notice_h;
                }
                if details.invalid_rules {
                    self.body(
                        32.,
                        top,
                        286.,
                        38.,
                        "Не удалось прочитать правила подписки. Проверьте их перед подключением.",
                    );
                    top += 42.;
                }
                self.line(30., top, 291.);
                for (i, p) in profiles {
                    let selected = index == 0 && i == account.selected;
                    let connected = u.connected_vpn().is_some_and(|s| &s.profile == p);
                    let row = Face::new(26., top + 2., 299., 42.);
                    if selected || connected {
                        // The selection can change while the previous connection is live.
                        // Keep both outlines visible and tint only the selected row.
                        self.surface(
                            row.x, row.y, row.w, row.h, 14., GREEN,
                            if selected { 0.095 } else { 0. }, GREEN,
                        );
                    }
                    let right = if g.source.is_some() { 317. } else { 290. };
                    let measured = panel.latencies.get(&(index, i)).copied();
                    let ms = if connected {
                        // A new health reply supersedes any older manual timeout.
                        u.ping.map(Some).or(measured)
                    } else if selected && !u.vpn_active {
                        measured.or_else(|| u.ping.map(Some))
                    } else {
                        measured
                    };
                    let pending = panel.waiting.contains(&(index, i));
                    let has_value = pending || ms.is_some();
                    let end = if has_value { right - 80. } else { right - 29. };
                    let hit_key = format!("sub-choose:{rev}:{index}:{i}");
                    self.mark_ink(&hit_key);
                    self.server_label(
                        40.,
                        top + 13.,
                        end - 42.,
                        p.name.clone(),
                        13.,
                        if selected { FG } else { TEXT },
                        selected,
                    );
                    self.hit_face(
                        Face::new(28., top, end - 28., 45.),
                        row,
                        14.,
                        hit_key,
                    );
                    if has_value {
                        let (s, c) = if pending {
                            ("…".to_string(), TEXT)
                        } else if let Some(Some(t)) = ms {
                            (format!("{t} мс"), if t < 500 { GREEN } else { 0xeab308 })
                        } else {
                            ("Нет ответа".to_string(), TEXT)
                        };
                        self.right(end, top + 14., right - end - 5., s, 11.5, c, false)
                    } else {
                        self.face_glyph(
                            Face::new(end, top + 3., right - end, 40.), 16., "Gauge", TEXT, 0.72,
                        );
                    }
                    self.hit(
                        end,
                        top + 3.,
                        right - end,
                        40.,
                        format!("sub-ping:{rev}:{index}:{i}"),
                    );
                    if g.source.is_none() {
                        self.icon_action(
                            Face::new(293., top + 3., 31., 40.), 15., "Trash",
                            format!("sub-remove:{rev}:{index}:{i}"),
                        )
                    }
                    top += 46.;
                }
            }
            y += height + 10.;
        }
        if !seen {
            self.sub(30., y + 12., 280., "Серверы не найдены");
            y += 49.
        }
        y
    }
}
