use crate::connections::monitor;
#[derive(Default)]
struct Inspector {
    seq: u64,
    shown: u64,
    waiting: bool,
    next: Option<Instant>,
    data: Option<Box<monitor::View>>,
    selected: Option<monitor::App>,
    system: bool,
    picker: bool,
    open: Option<monitor::Key>,
    filter: usize,
    local: bool,
    addresses: bool,
    exceptions: bool,
    pending: Option<(monitor::Edit, Option<u32>)>,
    problem: String,
}
impl Inspector {
    fn clear(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.waiting = false;
        self.next = None;
        self.problem.clear();
        self.data = None;
        self.open = None;
        self.pending = None;
    }
    fn index(&self, action: &str, tag: &str) -> Option<usize> {
        let (ticket, id) = action.strip_prefix(tag)?.split_once('-')?;
        (self.shown == ticket.parse::<u64>().ok()?)
            .then(|| id.parse::<usize>().ok())
            .flatten()
    }
}
impl Ui {
    fn monitor_refresh(&mut self, clear: bool) {
        let inspector = &mut self.scene.details.monitor;
        if clear {
            inspector.clear()
        } else {
            inspector.next = None
        }
        self.scene.scroll("watch").set_offset(point(px(0.), px(0.)));
        self.field = Field::None;
        self.search.clear();
    }
    fn monitor_tick(&mut self) {
        if self.page != Page::Monitor || self.side != Side::Off || self.extra.working {
            return;
        }
        let d = &mut self.scene.details.monitor;
        if d.waiting || d.next.is_some_and(|t| t > Instant::now()) {
            return;
        }
        d.waiting = true;
        d.seq = d.seq.wrapping_add(1);
        let seq = d.seq;
        let q = monitor::Query {
            app: if d.picker || d.exceptions {
                None
            } else {
                d.selected.clone()
            },
            system: d.system && !d.exceptions,
            v2: self.conf["zapretGeneration"] == 2,
            network: self.observer.current(),
            proxy: self.tg_pid.filter(|_| self.tg_owned),
            rules: self.extra.rules.clone(),
            vpn: self.vpn_active || self.recovering || self.port.is_some(),
            guard: self.guard != Some(false),
        };
        let tx = self.tx.clone();
        let launch = std::thread::Builder::new().spawn(move || {
            let result = monitor::capture(q).map(Box::new);
            let _ = tx.send(Event::Extra(ExtraEvent::Monitor(seq, result)));
        });
        if launch.is_err() {
            self.monitor_received(seq, Err("Не удалось запустить анализ соединений".into()))
        }
    }
    fn monitor_received(&mut self, seq: u64, result: Result<Box<monitor::View>, String>) {
        let d = &mut self.scene.details.monitor;
        if self.page != Page::Monitor || d.seq != seq {
            return;
        }
        d.waiting = false;
        d.shown = seq;
        d.next = Some(
            Instant::now() + Duration::from_secs(if d.exceptions || d.picker { 8 } else { 3 }),
        );
        match result {
            Ok(data) => {
                d.problem.clear();
                if d.open
                    .as_ref()
                    .is_some_and(|k| !data.rows.iter().any(|r| &r.key == k))
                {
                    d.open = None;
                }
                d.data = Some(data)
            }
            Err(e) => {
                d.problem = e;
                d.data = None
            }
        }
    }
    fn inspect_confirm(&mut self, edit: monitor::Edit) {
        if self.read_only_settings || self.extra.working {
            self.log("Список исключений сейчас недоступен");
            return;
        }
        let pid = self.extra.active_pid;
        let action = if edit.remove {
            "Убрать из исключений"
        } else {
            "Добавить в исключения"
        };
        let how = if pid.is_some() {
            "Эта копия Zapret будет перезапущена."
        } else {
            "Изменение вступит в силу при следующем запуске этой копии."
        };
        let prefix = if edit.v2 { 2 } else { 1 };
        let text = format!(
            "{action} Zapret {prefix} адрес {}? Изменение затронет все приложения. Один IP может обслуживать несколько сайтов. {how}",
            edit.value
        );
        self.scene.details.monitor.pending = Some((edit, pid));
        self.prompt(text, "inspect-accept")
    }
    fn monitor_action(&mut self, k: &str, cx: &mut Context<Self>) {
        if self.page != Page::Monitor {
            return;
        }
        let d = &mut self.scene.details.monitor;
        match k {
            "mode-0" | "mode-1" => {
                d.system = k == "mode-1";
                d.picker = false;
                d.exceptions = false;
                self.monitor_refresh(true)
            }
            "process-picker" => {
                d.picker = !d.picker;
                self.monitor_refresh(true)
            }
            "inspect-private" => d.addresses = !d.addresses,
            "inspect-local" => {
                d.local = !d.local;
                d.open = None;
            }
            "inspect-exceptions" => {
                d.exceptions = !d.exceptions;
                d.picker = false;
                self.monitor_refresh(true)
            }
            "inspect-refresh" => self.monitor_refresh(true),
            "inspect-accept" => {
                if let Some((change, pid)) = d.pending.take() {
                    if self.read_only_settings
                        || self.extra.active_pid != pid
                        || change.v2 != (self.conf["zapretGeneration"] == 2)
                    {
                        self.log("Состояние изменилось. Обновите список исключений.");
                        return;
                    }
                    self.zap_job(ZJob::Exclusion(change, pid))
                }
            }
            _ if k.starts_with("inspect-filter-") => {
                if let Some(n) = k
                    .strip_prefix("inspect-filter-")
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|&v| v < 6)
                {
                    d.filter = n;
                    d.open = None;
                }
            }
            _ => {
                let Some(data) = d.data.as_ref() else { return };
                if let Some(i) = d.index(k, "inspect-choose-") {
                    if let Some((app, _)) = data.apps.get(i) {
                        d.selected = Some(app.clone());
                        d.picker = false;
                        d.system = false;
                        d.filter = 0;
                        d.local = false;
                        self.monitor_refresh(true)
                    }
                } else if let Some(i) = d.index(k, "inspect-row-") {
                    if let Some(row) = data.rows.get(i) {
                        d.open = if d.open.as_ref() == Some(&row.key) {
                            None
                        } else {
                            Some(row.key.clone())
                        };
                    }
                } else if let Some(i) = d.index(k, "inspect-copy-") {
                    if let Some(row) = data.rows.get(i) {
                        cx.write_to_clipboard(ClipboardItem::new_string(row.label()));
                        self.log("Адрес скопирован");
                    }
                } else if let (Some(i), Some(lists)) =
                    (d.index(k, "inspect-exclude-"), data.lists.as_ref())
                {
                    if let Some(change) = data.rows.get(i).and_then(|r| r.change(lists)) {
                        self.inspect_confirm(change)
                    }
                } else if let (Some(i), Some(lists)) =
                    (d.index(k, "inspect-remove-"), data.lists.as_ref())
                {
                    if let Some(change) = lists.remove(i) {
                        self.inspect_confirm(change)
                    }
                }
            }
        }
    }
}
fn volume(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} Б"),
        1024..=1048575 => format!("{:.1} КБ", n as f64 / 1024.),
        1048576..=1073741823 => format!("{:.1} МБ", n as f64 / 1048576.),
        _ => format!("{:.2} ГБ", n as f64 / 1073741824.),
    }
}
fn program_icon(name: &str) -> &'static str {
    match name.to_ascii_lowercase().as_str() {
        "discord.exe" | "discordcanary.exe" | "discordptb.exe" => "DiscordLogoIcon",
        "telegram.exe" | "ayugram.exe" | "tgwsproxy.exe" => "TelegramLogoIcon",
        "winws.exe" | "winws2.exe" => "Layers",
        "chrome.exe" | "msedge.exe" | "opera.exe" | "firefox.exe" | "brave.exe" => "Globe",
        "xray.exe" | "nespam402.exe" => "Shield",
        _ => "LayoutGrid",
    }
}
impl Board<'_, '_, '_> {
    fn monitor_page(&mut self) {
        let u = self.ui;
        let d = &u.scene.details.monitor;
        let w = self.width - 64.;
        self.heading("Анализ соединений");
        self.outline(
            self.width - 440.,
            72.,
            149.,
            28.,
            if d.exceptions {
                "К соединениям"
            } else {
                "Исключения Zapret"
            },
            "inspect-exceptions",
        );
        self.segments(
            self.width - 282.,
            66.,
            250.,
            &["Приложение", "Система"],
            d.system as usize,
            "mode-",
        );
        self.tile(
            32.,
            135.,
            w,
            65.,
            if d.system { BLUE } else { FG },
            if d.system { 0.107 } else { 0.04 },
        );
        if d.exceptions {
            self.icon(49., 157., 19., "List");
            self.title(
                81.,
                149.,
                w - 132.,
                format!(
                    "Исключения Zapret {}",
                    if u.conf["zapretGeneration"] == 2 {
                        2
                    } else {
                        1
                    }
                ),
            );
            self.sub(
                81.,
                171.,
                w - 96.,
                "Адреса и домены из личных списков. Удаление вернёт их под правила Zapret.",
            );
        } else if d.system {
            self.icon(49., 157., 19., "Activity");
            self.title(
                81.,
                149.,
                w - 241.,
                format!(
                    "Загрузка  {:.2} Мбит/с        Отдача  {:.2} Мбит/с",
                    u.sample.down, u.sample.up
                ),
            );
            self.sub(81., 171., w - 228., "Службы, сетевые адаптеры и приложения");
            self.outline(
                self.width - 194.,
                153.,
                145.,
                28.,
                if d.addresses {
                    "Скрыть адреса"
                } else {
                    "Показать адреса"
                },
                "inspect-private",
            );
        } else {
            self.icon(
                49.,
                157.,
                19.,
                d.selected
                    .as_ref()
                    .map_or("LayoutGrid", |a| program_icon(&a.name)),
            );
            self.title(
                81.,
                149.,
                w - 107.,
                d.selected
                    .as_ref()
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| "Выберите приложение".into()),
            );
            self.sub(
                81.,
                171.,
                w - 101.,
                if d.picker {
                    "Выберите процесс из списка ниже"
                } else if d.selected.is_some() {
                    "Данные Windows · адреса не сохраняются в журнале"
                } else {
                    "Показать соединения программы и её процессы"
                },
            );
            self.icon(
                self.width - 63.,
                160.,
                16.,
                if d.picker { "ChevronUp" } else { "ChevronDown" },
            );
            self.hit(32., 135., w, 65., "process-picker")
        }
        let p = self.clip_start();
        let y = if let Some(view) = &d.data {
            if d.exceptions {
                self.inspect_exceptions(d, view, w - 11.)
            } else if d.system {
                self.inspect_system(d, view, w - 11.)
            } else if d.picker {
                self.inspect_picker(d, view, w - 11.)
            } else if let Some(app) = &d.selected {
                self.inspect_app(d, view, app, w - 11.)
            } else {
                self.sub(
                    13.,
                    12.,
                    w - 27.,
                    "Выберите приложение, чтобы увидеть его подключения.",
                );
                54.
            }
        } else if !d.problem.is_empty() {
            self.sub(13., 12., w - 183., d.problem.clone());
            self.outline(w - 146., 8., 131., 28., "Обновить", "inspect-refresh");
            51.
        } else {
            self.sub(13., 12., w - 30., "Читаю данные Windows…");
            51.
        };
        self.clip_end(p, 32., 215., w, self.height - 249., y + 8., "watch")
    }
    fn inspect_exceptions(&mut self, d: &Inspector, v: &monitor::View, w: f32) -> f32 {
        let Some(list) = &v.lists else {
            self.sub(
                13.,
                12.,
                w - 26.,
                "Не удалось прочитать личные списки. Проверьте файлы профиля.",
            );
            return 51.;
        };
        if list.len() == 0 {
            self.sub(
                13.,
                12.,
                w - 27.,
                "Список пользовательских исключений пуст.",
            );
            return 51.;
        }
        self.field_box(
            0.,
            0.,
            w,
            44.,
            "Найти адрес или домен",
            "search-process",
            true,
        );
        let search = self.ui.search.to_lowercase();
        let mut y = 57.;
        for (i, s) in list
            .entries()
            .filter(|(_, name)| name.to_lowercase().contains(&search))
            .take(250)
        {
            self.card(0., y, w, 53.);
            self.icon(16., y + 17., 17., "Globe");
            self.title(46., y + 16., w - 231., s.to_owned());
            self.outline(
                w - 168.,
                y + 13.,
                154.,
                27.,
                "Убрать исключение",
                &format!("inspect-remove-{}-{i}", d.shown),
            );
            y += 59.
        }
        if y == 57. {
            self.sub(13., y + 8., w - 28., "Ничего не найдено");
            y += 49.
        } else if list.len() > 250 {
            self.sub(
                13.,
                y + 8.,
                w - 28.,
                "Показано до 250 совпадений. Уточните поиск.",
            );
            y += 45.
        }
        y
    }
    fn inspect_picker(&mut self, d: &Inspector, v: &monitor::View, w: f32) -> f32 {
        self.field_box(0., 0., w, 44., "Поиск приложения", "search-process", true);
        let mut y = 54.;
        let search = self.ui.search.to_lowercase();
        for (i, (app, _)) in v.apps.iter().enumerate() {
            if !app.name.to_lowercase().contains(&search) {
                continue;
            }
            let duplicate = [i.checked_sub(1), Some(i + 1)]
                .into_iter()
                .flatten()
                .any(|j| {
                    v.apps
                        .get(j)
                        .is_some_and(|(a, _)| a.name.eq_ignore_ascii_case(&app.name))
                });
            let height = if duplicate { 60. } else { 44. };
            self.card(0., y, w, height);
            self.icon(16., y + (height - 18.) / 2., 18., program_icon(&app.name));
            self.title(
                48.,
                y + if duplicate { 8. } else { 12. },
                w - 97.,
                app.name.clone(),
            );
            if duplicate {
                self.sub(48., y + 31., w - 101., app.path.clone())
            }
            self.icon(w - 32., y + (height - 14.) / 2., 14., "ChevronRight");
            self.hit(0., y, w, height, format!("inspect-choose-{}-{i}", d.shown));
            y += height + 5.
        }
        if y == 54. {
            self.sub(13., y + 8., w - 28., "Подходящих приложений не найдено");
            y += 48.
        }
        y
    }

    fn inspect_system(&mut self, d: &Inspector, v: &monitor::View, w: f32) -> f32 {
        let u = self.ui;
        let mut y = 5.;
        self.section(8., y, "СЛУЖБЫ");
        y += 21.;
        self.card(0., y, w, 115.);
        for (i, (icon, title, on, other)) in [
            ("Layers", "Zapret", u.extra.active.is_some(), u.status.1),
            ("TelegramLogoIcon", "TgWsProxy", u.tg_owned, u.status.2),
        ]
        .into_iter()
        .enumerate()
        {
            let row = y + i as f32 * 57.;
            if i > 0 {
                self.line(47., row, w - 62.)
            }
            self.icon(15., row + 19., 19., icon);
            self.title(49., row + 10., w * 0.4, title);
            let detail = if i == 0 {
                format!(
                    "Служба Nespamfix · {}     Служба zapret · {}",
                    v.services[0].label(),
                    v.services[1].label()
                )
            } else if on {
                format!("Локальный прокси · порт {}", u.tg_port())
            } else {
                "Локальный прокси Telegram".to_string()
            };
            self.sub(49., row + 31., w - 208., detail);
            let (dot, text) = if on {
                (GREEN, "Работает")
            } else if other {
                (0xeab308, "Другая установка")
            } else {
                (GRAY, "Выключен")
            };
            self.panel(w - 144., row + 24., 8., 8., 4., dot);
            self.label(w - 128., row + 19., 123., text, 12., TEXT, false);
        }
        y += 133.;
        self.section(8., y, "ВЫХОД В ИНТЕРНЕТ");
        y += 21.;
        if let Some(cards) = v.adapters.as_ref().filter(|v| !v.is_empty()) {
            for a in cards.iter().take(32) {
                let route = if a.routes_known {
                    match (
                        a.gateways.iter().any(|ip| ip.is_ipv4()),
                        a.gateways.iter().any(|ip| ip.is_ipv6()),
                    ) {
                        (true, true) => "Маршрут по умолчанию · IPv4 и IPv6",
                        (true, false) => "Маршрут по умолчанию · IPv4",
                        (false, true) => "Маршрут по умолчанию · IPv6",
                        _ => "Нет маршрута по умолчанию",
                    }
                } else {
                    "Нет данных о маршрутах"
                };
                let values = |ips: &[std::net::IpAddr]| {
                    let mut parts = ips
                        .iter()
                        .take(4)
                        .map(|p| {
                            if p.is_unspecified() {
                                "напрямую в сеть".to_string()
                            } else {
                                p.to_string()
                            }
                        })
                        .collect::<Vec<_>>();
                    if parts.is_empty() {
                        parts.push("—".into())
                    }
                    if ips.len() > 4 {
                        parts.push(format!("+{}", ips.len() - 4))
                    }
                    parts.join(", ")
                };
                let networks = if d.addresses {
                    format!(
                        "IP · {}     Шлюз · {}     DNS · {}",
                        values(&a.sources),
                        values(&a.gateways),
                        values(&a.dns)
                    )
                } else {
                    format!(
                        "Адресов · {}      Шлюзов · {}      DNS · {}",
                        a.sources.len(),
                        a.gateways.len(),
                        a.dns.len()
                    )
                };
                let h = if d.addresses {
                    45. + ((networks.chars().count() as f32 * 7.7) / (w - 72.))
                        .ceil()
                        .max(1.)
                        * 20.
                } else {
                    60.
                };
                self.card(0., y, w, h);
                self.icon(15., y + 18., 19., if a.physical { "Wifi" } else { "Globe" });
                self.title(49., y + 10., w - 338., a.name.clone());
                self.label(
                    w - 280.,
                    y + 11.,
                    271.,
                    route,
                    12.,
                    if a.gateways.is_empty() { TEXT } else { GREEN },
                    false,
                );
                self.body(49., y + 31., w - 73., h - 32., networks);
                y += h + 6.;
            }
        } else {
            self.sub(
                13.,
                y + 4.,
                w - 26.,
                if v.adapters.is_some() {
                    "Нет активных сетевых адаптеров"
                } else {
                    "Данные об адаптерах недоступны"
                },
            );
            y += 41.
        }
        y += 10.;
        self.section(8., y, "ПРИЛОЖЕНИЯ С СЕТЬЮ");
        self.sub(
            w - 265.,
            y,
            254.,
            if v.partial {
                "Часть сведений недоступна"
            } else {
                "Нажмите для просмотра подключений"
            },
        );
        y += 21.;
        for (i, (app, stats)) in v.apps.iter().enumerate().take(150) {
            let mut labels = vec![];
            if stats.vpn > 0 {
                labels.push("VPN")
            }
            if stats.direct > 0 {
                labels.push("Физический адаптер")
            }
            if stats.proxy > 0 {
                labels.push("TgWsProxy")
            }
            if stats.hosts > 0 {
                labels.push("hosts")
            }
            if stats.rules > 0 {
                labels.push("Правило Zapret")
            }
            if labels.is_empty() && stats.external == 0 {
                labels.push("Локально")
            }
            self.card(0., y, w, 58.);
            self.icon(16., y + 20., 18., program_icon(&app.name));
            self.title(49., y + 9., w * 0.54, app.name.clone());
            self.sub(
                49.,
                y + 31.,
                w - 96.,
                format!(
                    "Внешних TCP · {}     Локальных · {}     UDP · {}{}",
                    stats.external,
                    stats.local,
                    stats.udp,
                    if stats.measured > 0 {
                        format!(
                            "     ↓ {}  ↑ {}",
                            volume(stats.received),
                            volume(stats.sent)
                        )
                    } else {
                        String::new()
                    }
                ),
            );
            self.label(
                w * 0.58,
                y + 10.,
                w * 0.42 - 45.,
                labels.join(" · "),
                12.,
                BLUE,
                false,
            );
            self.icon(w - 33., y + 22., 14., "ChevronRight");
            self.hit(0., y, w, 58., format!("inspect-choose-{}-{i}", d.shown));
            y += 64.
        }
        if v.apps.is_empty() {
            self.sub(
                12.,
                y + 4.,
                w - 26.,
                "Нет доступных приложений с подключениями",
            );
            y += 45.
        }
        y += 12.;
        if let Some(rows) = &v.hosts {
            self.section(8., y, &format!("ФАЙЛ HOSTS · {}", rows.len()));
            y += 25.;
            if rows.is_empty() {
                self.sub(15., y + 7., w - 35., "В файле hosts нет записей");
                y += 42.
            } else if !d.addresses {
                self.sub(
                    15.,
                    y + 5.,
                    w - 35.,
                    "Адреса скрыты. Нажмите «Показать адреса» в верхней части экрана.",
                );
                y += 45.
            } else {
                for (ip, name) in rows.iter().take(12) {
                    self.card(0., y, w, 39.);
                    self.title(17., y + 10., w * 0.55 - 19., name.clone());
                    self.sub(w * 0.56, y + 11., w * 0.44 - 12., ip.to_string());
                    y += 43.
                }
                if rows.len() > 12 {
                    self.sub(16., y + 4., w - 27., format!("И ещё {}", rows.len() - 12));
                    y += 39.
                }
            }
        } else {
            self.sub(13., y, w - 27., "Не удалось прочитать файл hosts");
            y += 40.
        }
        y
    }
    fn inspect_app(&mut self, d: &Inspector, v: &monitor::View, app: &monitor::App, w: f32) -> f32 {
        let mut y = 5.;
        self.section(8., y, "СЕЙЧАС");
        self.sub(
            w - 198.,
            y,
            188.,
            if v.partial {
                "Неполная выборка"
            } else {
                "Обновляется автоматически"
            },
        );
        y += 21.;
        let n = &v.totals;
        self.card(0., y, w, 93.);
        self.icon(16., y + 16., 18., "Activity");
        self.title(
            49.,
            y + 11.,
            w - 65.,
            format!(
                "В интернет · {}     Локальные TCP · {}     Порты UDP · {}",
                n.external, n.local, n.udp
            ),
        );
        self.sub(49.,y+35.,w-70.,format!("Установка соединения · {}    Закрытие · {}    VPN · {}    TgWsProxy · {}    hosts · {}    Zapret · {}",n.opening,n.ending,n.vpn,n.proxy,n.hosts,n.rules));
        self.sub(
            49.,
            y + 60.,
            w - 68.,
            "* Напрямую — у сокета адрес физического адаптера. Внешний IP этим не подтверждается.",
        );
        y += 111.;
        if !v.present {
            self.sub(
                13.,
                y + 8.,
                w - 24.,
                "Процесс завершился или данные о нём недоступны. Выберите запущенное приложение.",
            );
            return y + 44.;
        }
        if let Some(p) = v.primary() {
            self.section(8., y, "ГЛАВНОЕ СОЕДИНЕНИЕ");
            y += 22.;
            self.card(0., y, w, 77.);
            self.icon(16., y + 17., 19., "Globe");
            self.title(
                49.,
                y + 12.,
                w - 76.,
                format!("{}  →  {}  →  {}", app.name, p.label(), p.kind.title()),
            );
            self.sub(49.,y+41.,w-80.,match p.kind{
                monitor::Exit::Physical=>"Соединение привязано к физическому адаптеру. Дальнейший путь не проверялся.",
                monitor::Exit::Transport=>"Совпали процесс ядра VPN, IP и порт его сервера.",
                monitor::Exit::Proxy=>"Найден ответный сокет локального TgWsProxy этой копии.",
                _=>"Windows показывает соединение. Дальнейший путь не подтверждён."
            });
            if let Some(i) = v.rows.iter().position(|r| r.key == p.key) {
                self.hit(0., y, w, 77., format!("inspect-row-{}-{i}", d.shown))
            }
            y += 88.;
        }
        let mut x = 1.;
        for (index, title) in ["Все", "Zapret", "VPN", "Напрямую", "TgWsProxy", "hosts"]
            .iter()
            .enumerate()
        {
            let count = v.rows.iter().filter(|r| r.filter(index, d.local)).count();
            if count == 0 && index != 0 && d.filter != index {
                continue;
            }
            let width = [79., 89., 76., 114., 119., 79.][index];
            if x + width > w {
                y += 35.;
                x = 1.
            }
            let action = format!("inspect-filter-{index}");
            let label = format!("{title} · {count}");
            if index == d.filter {
                self.solid(x, y, width, 27., &label, &action)
            } else {
                self.outline(x, y, width, 27., &label, &action)
            }
            x += width + 6.
        }
        if x + 175. > w {
            y += 35.;
        }
        self.outline(
            w - 171.,
            y,
            170.,
            27.,
            if d.local {
                "Скрыть локальные"
            } else {
                "Показать локальные"
            },
            "inspect-local",
        );
        y += 41.;
        let mut matched = 0;
        for (i, r) in v
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.filter(d.filter, d.local))
        {
            matched += 1;
            if matched > monitor::MAX_ROWS {
                continue;
            }
            let open = d.open.as_ref() == Some(&r.key);
            let title = if let [single] = r.hosts.as_slice() {
                format!("{} · {single}", r.label())
            } else {
                r.label()
            };
            self.card(0., y, w, if open { 268. } else { 60. });
            self.title(17., y + 10., w - 227., title);
            self.sub(
                17.,
                y + 32.,
                w - 69.,
                format!(
                    "{}    PID {}{}{}",
                    r.state(),
                    r.pid(),
                    if r.rule.is_some() {
                        "     Правило Zapret"
                    } else if r.excluded {
                        "     Исключение Zapret"
                    } else {
                        ""
                    },
                    if r.hosts.is_empty() { "" } else { "     hosts" }
                ),
            );
            self.label(
                w - 189.,
                y + 19.,
                154.,
                r.kind.title(),
                12.5,
                if r.hidden() { TEXT } else { BLUE },
                true,
            );
            self.icon(
                w - 30.,
                y + 22.,
                14.,
                if open { "ChevronUp" } else { "ChevronDown" },
            );
            self.hit(0., y, w, 60., format!("inspect-row-{}-{i}", d.shown));
            if open {
                self.line(17., y + 58., w - 34.);
                let addr = if let Some(peer) = r.peer() {
                    format!("{}  →  {peer}", r.local())
                } else {
                    format!("{} · Windows не показывает удалённый адрес UDP", r.local())
                };
                let detail = if r.excluded {
                    "Есть совпадение со списком исключений"
                } else if let Some(rule) = r.rule {
                    rule
                } else if self.ui.extra.active.is_none() {
                    "Правила этой копии не активны"
                } else {
                    "Совпадение по спискам не подтверждено"
                };
                let transfer = if let Some((down, up)) = r.bytes {
                    format!("Получено {} · отправлено {}", volume(down), volume(up))
                } else {
                    "Windows не предоставила объём по этому соединению".into()
                };
                let route = if r.kind == monitor::Exit::Proxy {
                    "К локальному TgWsProxy. Дальнейший выход не подтверждён".into()
                } else {
                    format!(
                        "{} · {}",
                        r.interface.as_deref().unwrap_or("Нет данных об адаптере"),
                        r.kind.title()
                    )
                };
                let aliases = if r.hosts.is_empty() {
                    "Совпадений нет".to_string()
                } else {
                    format!("Возможные имена · {}", r.hosts.join(", "))
                };
                for (j, (field, text)) in [
                    ("Приложение", format!("{} · PID {}", app.name, r.pid())),
                    ("Адрес", addr),
                    ("Zapret", detail.to_string()),
                    ("hosts", aliases),
                    ("Выход в сеть", route),
                    ("Соединение", transfer),
                ]
                .into_iter()
                .enumerate()
                {
                    let top = y + 69. + (j as f32 * 23.);
                    self.label(18., top, 123., field, 12.5, TEXT, false);
                    self.label(148., top, w - 166., text, 12.5, FG, false);
                }
                self.outline(
                    17.,
                    y + 222.,
                    155.,
                    28.,
                    "Копировать адрес",
                    &format!("inspect-copy-{}-{i}", d.shown),
                );
                if let Some(change) = v.lists.as_ref().and_then(|list| r.change(list)) {
                    self.outline(
                        183.,
                        y + 222.,
                        206.,
                        28.,
                        if change.remove {
                            "Убрать из исключений"
                        } else {
                            "Исключить из Zapret"
                        },
                        &format!("inspect-exclude-{}-{i}", d.shown),
                    )
                }
            }
            y += if open { 275. } else { 67. }
        }
        if matched == 0 {
            self.sub(
                13.,
                y + 9.,
                w - 30.,
                if n.total() == 0 {
                    "Нет активных соединений"
                } else if d.local {
                    "По этому фильтру нет соединений"
                } else {
                    "Нет совпадений. Локальные подключения и порты UDP скрыты."
                },
            );
            y += 49.
        }
        if matched > monitor::MAX_ROWS {
            self.sub(
                13.,
                y + 4.,
                w - 30.,
                format!("Показаны первые {} из {matched}", monitor::MAX_ROWS),
            );
            y += 43.
        }
        y
    }
}
