use crate::dns;
include!("ui_dns_reset.rs");
#[derive(Default)]
struct DnsPanel {
    draft: [String; 5],
    adapters: Vec<(u32, String)>,
    selected: usize,
    picked: Option<dns::Preset>,
    state: Option<dns::State>,
    pending: bool,
    catalog_attempted: bool,
    refreshing: bool,
    status: String,
    message: String,
    browser_hint: bool,
    reset: Vec<DnsResetItem>,
    reset_flush: bool,
    run: u64,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    scope: Vec<std::net::Ipv4Addr>,
    done: usize,
    reports: Vec<dns::check::Report>,
    consent: Option<(dns::State, dns::Change)>,
}
impl DnsPanel {
    fn cancel(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, std::sync::atomic::Ordering::Release);
            self.run = self.run.wrapping_add(1);
            self.status = format!(
                "Проверка остановлена · {} из {}",
                self.done,
                self.scope.len()
            );
            self.scope.clear();
        }
    }
    fn checked(&self, p: &dns::Preset) -> Option<&dns::check::Report> {
        self.reports.iter().find(|r| &r.server == p)
    }
}
impl Ui {
    fn dns_refresh(&mut self, manual: bool) {
        let net = &mut self.extra.dns;
        if net.refreshing || (!manual && net.catalog_attempted) {
            return;
        }
        net.catalog_attempted = true;
        net.refreshing = true;
        let tx = self.tx.clone();
        let revision = dns::catalog::revision();
        std::thread::spawn(move || {
            let result = (manual || dns::catalog::due()).then(dns::catalog::refresh);
            let _ = tx.send(Event::Extra(ExtraEvent::DnsCatalog(revision, result)));
        });
    }
    fn dns_probe(&mut self, list: Vec<dns::Preset>) {
        let net = &mut self.extra.dns;
        net.cancel();
        if list.is_empty() {
            return;
        }
        net.done = 0;
        net.status.clear();
        net.scope = list.iter().map(|p| p.primary).collect();
        net.reports
            .retain(|r| !net.scope.contains(&r.server.primary));
        net.run = net.run.wrapping_add(1);
        let id = net.run;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        net.stop = Some(stop.clone());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for chunk in list.chunks(2) {
                if stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                std::thread::scope(|s| {
                    for p in chunk {
                        s.spawn(|| {
                            if let Some(report) = dns::check::run(p, &stop) {
                                let _ = tx.send(Event::Extra(ExtraEvent::DnsProgress(
                                    id,
                                    Some(Box::new(report)),
                                )));
                            }
                        });
                    }
                });
            }
            let _ = tx.send(Event::Extra(ExtraEvent::DnsProgress(id, None)));
        });
    }
    fn dns_progress(&mut self, id: u64, next: Option<Box<dns::check::Report>>) {
        let net = &mut self.extra.dns;
        if id != net.run || net.stop.is_none() {
            return;
        }
        if let Some(report) = next {
            net.done += 1;
            net.reports.push(*report);
            return;
        }
        net.stop = None;
        let ok = net
            .reports
            .iter()
            .filter(|r| {
                net.scope.contains(&r.server.primary)
                    && matches!(r.latency, dns::check::Latency::Ok(_))
            })
            .count();
        net.status = format!("Ответили по UDP · {ok} из {} DNS", net.scope.len());
        net.scope.clear();
        self.log(self.extra.dns.status.clone());
    }
    fn dns_result(&mut self, result: Result<dns::Outcome, String>) {
        self.scene.updates.invalidate_local();
        let net = &mut self.extra.dns;
        net.pending = false;
        match result {
            Ok(dns::Outcome::Applied(s)) => {
                net.message = s.label();
                net.state = Some(s);
                net.status = "Настройки DNS сохранены и проверены".into();
                net.browser_hint = self.conf["showDnsBrowserHint"] != false;
                self.log("Настройки DNS проверены")
            }
            Ok(dns::Outcome::Ask(p)) => {
                if self.side != Side::Tool(Tool::Dns) {
                    net.status = format!("{} Настройки не изменены", p.unverified_message());
                    return;
                }
                let Some(before) = net.state.clone() else {
                    return;
                };
                let summary = p.summary();
                let reason = p.unverified_message();
                net.consent = Some((before, dns::Change::Set(p)));
                self.prompt(format!("{reason}\n\n{summary}\n\nВсё равно применить и проверить? При ошибке разрешения имён программа попытается вернуть прежний DNS."),"dns-force-yes")
            }
            Err(e) => {
                self.log(&e);
                self.dns_load(false);
                self.extra.dns.status = e;
            }
        }
    }
    fn dns_load(&mut self, cycle: bool) {
        if self.side == Side::Tool(Tool::Dns) {
            self.dns_refresh(false)
        }
        let net = &mut self.extra.dns;
        if net.pending {
            return;
        }
        net.adapters = crate::traffic::uplinks();
        net.state = None;
        if net.adapters.is_empty() {
            net.message = "Нет физического подключения".into();
            return;
        }
        net.selected = (net.selected + usize::from(cycle)) % net.adapters.len();
        let index = net.adapters[net.selected].0;
        net.pending = true;
        net.message = "Читаю параметры сети…".into();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Extra(ExtraEvent::DnsState(dns::read(index))));
        });
    }
    fn merge_dns(&mut self, incoming: Vec<dns::Preset>) {
        let items = dns::presets(&self.conf);
        let mut out = self.conf["customDns"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let old = out.len();
        for p in incoming {
            if !items.iter().any(|a| a.primary == p.primary)
                && !out.iter().any(|v| v["primary"] == json!(p.primary))
            {
                out.push(json!(p))
            }
        }
        if out.len() == old {
            self.log("Эти адреса уже есть в списке");
            return;
        }
        if out.len() > 40 {
            self.log("Максимум 40 своих DNS");
            return;
        }
        self.conf["customDns"] = json!(out);
        self.save();
        self.show(Side::Tool(Tool::Dns));
        self.log("Список DNS сохранён")
    }
    fn dns_action(&mut self, k: &str, cx: &mut Context<Self>) {
        let items = dns::presets(&self.conf);
        let picked = self.extra.dns.picked.clone();
        match k {
            "dns" | "OpenDns" => {
                self.show(Side::Tool(Tool::Dns));
                self.dns_load(false)
            }
            _ if k.starts_with("dns-reset-") => self.dns_reset_action(k),
            "dns-adapter" => self.dns_load(true),
            "dns-refresh" => {
                self.dns_refresh(true);
                self.dns_load(false);
            }
            "dns-custom" => {
                self.extra.dns.draft = Default::default();
                self.show(Side::Tool(Tool::DnsCustom));
                self.field = Field::Dns(0);
            }
            "dns-field-0" | "dns-field-1" | "dns-field-2" | "dns-field-3" | "dns-field-4" => {
                self.field = Field::Dns((k.as_bytes().last().unwrap() - b'0') as usize)
            }
            "dns-check" => {
                if self.extra.dns.stop.is_some() {
                    self.extra.dns.cancel()
                } else {
                    self.dns_probe(items)
                }
            }
            "dns-test" => {
                if self.extra.dns.stop.is_some() {
                    self.extra.dns.cancel()
                } else if let Some(p) = picked {
                    self.dns_probe(vec![p])
                }
            }
            "dns-nohint" => {
                self.extra.dns.browser_hint = false;
                self.conf["showDnsBrowserHint"] = json!(false);
                self.save()
            }
            "dns-read" => self.dns_load(false),
            "dns-copy" | "dns-export" => {
                let text = match dns::export(&self.conf) {
                    Ok(t) => t,
                    Err(e) => {
                        self.log(e);
                        return;
                    }
                };
                if k == "dns-copy" {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.log("Свои DNS скопированы в JSON");
                    return;
                }
                let file = cx.prompt_for_new_path(&store::root(), Some("netfix-dns.json"));
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(path))) = file.await {
                        let result = dns::write_list(&path, &text);
                        let _ = weak.update(cx, |v, cx| {
                            v.log(
                                result
                                    .err()
                                    .unwrap_or_else(|| "Список DNS сохранён в файл".into()),
                            );
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            "dns-import" => {
                let file = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Импортировать список DNS".into()),
                });
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(paths))) = file.await
                        && let Some(path) = paths.first()
                    {
                        let result = dns::read_list(path);
                        let _ = weak.update(cx, |v, cx| {
                            match result {
                                Ok(items) => v.merge_dns(items),
                                Err(e) => v.log(e),
                            }
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            "dns-add" | "dns-create" => {
                let data = if k == "dns-create" {
                    let [name, first, second, doh, description] = &self.extra.dns.draft;
                    json!([{"name":name.trim(),"primary":first.trim(),"secondary":second.trim(),"doh":doh.trim(),"description":description.trim()}]).to_string()
                } else {
                    clip(cx)
                };
                let incoming = match dns::parse(&data) {
                    Ok(a) => a,
                    Err(e) => {
                        self.log(e);
                        return;
                    }
                };
                self.merge_dns(incoming);
            }
            "dns-remove" => {
                if let Some(p) = picked {
                    self.prompt(format!("Убрать «{}» из своих DNS? Настройки сетевого адаптера останутся прежними.",p.name),"dns-remove-yes")
                }
            }
            "dns-remove-yes" => {
                if let Some(p) = picked
                    && let Some(list) = self.conf["customDns"].as_array_mut()
                {
                    list.retain(|v| {
                        serde_json::from_value::<dns::Preset>(v.clone()).ok() != Some(p.clone())
                    });
                    self.save();
                    self.show(Side::Tool(Tool::Dns));
                    self.extra.dns.status = "Запись удалена из своих DNS".into()
                }
            }
            "dns-apply" | "dns-auto" | "dns-undo" => {
                let Some(before) = self
                    .extra
                    .dns
                    .state
                    .clone()
                    .filter(|_| !self.extra.dns.pending)
                else {
                    self.log("Обновите сведения об адаптере");
                    return;
                };
                if self.vpn_active || self.busy || self.guard == Some(true) {
                    self.log("Сначала отключите VPN и защиту");
                    return;
                }
                let Some((_, label)) = self.extra.dns.adapters.get(self.extra.dns.selected) else {
                    return;
                };
                let (action, description) = match k {
                    "dns-apply" => {
                        let Some(p) = picked.filter(|p| items.contains(p)) else {
                            self.log("Список изменился. Выберите сервер заново");
                            return;
                        };
                        let mut label = p.summary();
                        if p.primary6.is_none() {
                            label.push_str("\nНастройки IPv6 останутся прежними.")
                        }
                        if p.tags.iter().any(|t| t == "unstable") {
                            label.push_str("\nЭтот сервер может работать нестабильно.")
                        }
                        (dns::Change::Set(p), label)
                    }
                    "dns-auto" => (
                        dns::Change::Auto,
                        "Получать IPv4 и IPv6 автоматически".to_owned(),
                    ),
                    _ => {
                        let summary = match before.undo_summary() {
                            Ok(s) => s,
                            Err(e) => {
                                self.extra.dns.status = e.clone();
                                self.log(e);
                                return;
                            }
                        };
                        (dns::Change::Restore, summary)
                    }
                };
                self.extra.dns.consent = Some((before, action));
                self.prompt(format!("Изменить DNS для «{label}»? Это затронет все приложения на этом адаптере.\n\n{description}"),"dns-apply-yes")
            }
            "dns-apply-yes" | "dns-force-yes" => {
                let Some((before, change)) = self.extra.dns.consent.take() else {
                    return;
                };
                if self.vpn_active
                    || self.busy
                    || self.extra.dns.pending
                    || self.guard == Some(true)
                    || self.extra.dns.state.as_ref() != Some(&before)
                {
                    self.log("Состояние сети изменилось. Повторите выбор");
                    return;
                }
                if !self.admin_prompt() {
                    return;
                }
                self.extra.dns.cancel();
                self.extra.dns.pending = true;
                self.extra.dns.message = "Проверяю изменение…".into();
                self.extra.dns.browser_hint = false;
                let tx = self.tx.clone();
                let settings = self.conf.clone();
                let account = self.account.clone();
                let force = k == "dns-force-yes";
                self.show(Side::Tool(Tool::Dns));
                std::thread::spawn(move || {
                    let result = dns::apply(&before, change, force, || {
                        profile::checkpoint(&settings, account, profile::Reason::Dns).map(drop)
                    });
                    let _ = tx.send(Event::Extra(ExtraEvent::DnsApplied(result)));
                });
            }
            "flush" => self.prompt(
                "Очистить общий кеш DNS Windows? Адреса DNS и маршруты останутся прежними.",
                "flush-yes",
            ),
            "flush-yes" => {
                if crate::updates::isolated_guest() {
                    self.log("Системные действия отключены в проверке интерфейса");
                    return;
                }
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(Event::Extra(ExtraEvent::Message(
                        dns::flush().unwrap_or_else(|e| e),
                    )));
                });
            }
            _ => {
                if let Some(ip) = k
                    .strip_prefix("dns-item-")
                    .or_else(|| k.strip_prefix("dns-one-"))
                    .or_else(|| k.strip_prefix("dns-forget-"))
                    .and_then(|v| v.parse::<std::net::Ipv4Addr>().ok())
                    && let Some(p) = items.into_iter().find(|p| p.primary == ip)
                {
                    if k.starts_with("dns-one-") {
                        self.dns_probe(vec![p])
                    } else if k.starts_with("dns-forget-") {
                        if is_custom_dns(&self.conf, &p) {
                            self.extra.dns.picked = Some(p);
                            self.dns_action("dns-remove", cx);
                        }
                    } else {
                        self.extra.dns.picked = Some(p);
                        self.show(Side::Tool(Tool::DnsDetails))
                    }
                }
            }
        }
    }
}
fn is_custom_dns(conf: &Value, p: &dns::Preset) -> bool {
    conf["customDns"].as_array().is_some_and(|a| {
        a.iter()
            .any(|v| serde_json::from_value::<dns::Preset>(v.clone()).is_ok_and(|q| q == *p))
    })
}
fn dns_tags(p: &dns::Preset) -> String {
    let mut parts = vec![];
    if !p.doh.is_empty() {
        parts.push("DoH")
    }
    if p.primary6.is_some() {
        parts.push("IPv6")
    }
    for tag in &p.tags {
        if let Some(label) = match tag.as_str() {
            "ai" => Some("для ИИ"),
            "adblock" => Some("без рекламы"),
            "family" => Some("семейный"),
            "unstable" => Some("часто подменяется"),
            "private" => Some("приватность"),
            "fast" => Some("быстрый"),
            _ => None,
        } {
            parts.push(label)
        }
    }
    parts.join(" · ")
}
impl Board<'_, '_, '_> {
    fn dns_details(&mut self) -> f32 {
        let u = self.ui;
        let net = &u.extra.dns;
        let Some(p) = net.picked.as_ref() else {
            return 60.;
        };
        self.title(23., 17., 309., p.name.clone());
        self.sub(23., 45., 310., p.text());
        let tags = dns_tags(p);
        self.label(
            24.,
            66.,
            306.,
            if tags.is_empty() {
                "Обычный DNS · IPv4".into()
            } else {
                tags
            },
            12.,
            BLUE,
            true,
        );
        let mut y = 94.;
        if !p.description.is_empty() {
            let h = if p.description.chars().count() > 88 {
                84.
            } else if p.description.chars().count() > 40 {
                57.
            } else {
                35.
            };
            self.body(24., y, 308., h, p.description.clone());
            y += h;
        }
        if !p.doh.is_empty() {
            self.sub(24., y, 307., p.doh.clone());
            y += 22.;
        }
        for ip in p.addresses6() {
            self.sub(24., y, 308., ip.to_string());
            y += 20.
        }
        y += 9.;
        let report = net.checked(p);
        let checking = net.stop.is_some();
        let caption = if checking {
            "Остановить"
        } else if report.is_some() {
            "Повторить"
        } else {
            "Проверить"
        };
        self.action_heading(Face::new(25., y, 188., 30.), "СВЯЗЬ С СЕРВИСАМИ", 11.);
        self.outline(218., y, 125., 30., caption, "dns-test");
        y += 40.;
        self.card(17., y, 327., 167.);
        self.label(32., y + 11., 132., "Обычный DNS", 12.5, FG, true);
        let pending = checking && net.scope.contains(&p.primary);
        self.right(
            149.,
            y + 11.,
            177.,
            report.map(|r| r.latency.text()).unwrap_or_else(|| {
                if pending {
                    "Проверяю…".into()
                } else {
                    "Нет замера".into()
                }
            }),
            12.,
            TEXT,
            false,
        );
        self.line(31., y + 37., 298.);
        for (i, (site, _)) in dns::check::TARGETS.iter().enumerate() {
            let top = y + 47. + i as f32 * 29.;
            let label = if report.is_some_and(|r| r.secure[i]) {
                format!("{site} · DoH")
            } else {
                (*site).into()
            };
            self.label(32., top, 118., label, 12.3, FG, false);
            let (summary, color) = if let Some(r) = report {
                use dns::check::Status;
                (
                    r.status[i].summary(),
                    match r.status[i] {
                        Status::Ok(_) => GREEN,
                        Status::Limited(_) => 0xeab308,
                        _ => 0xef7676,
                    },
                )
            } else {
                (
                    if pending {
                        "Проверяю…"
                    } else {
                        "—"
                    }
                    .into(),
                    GRAY,
                )
            };
            self.right(149., top, 177., summary, 11.9, color, false);
        }
        y += 181.;
        let description = if !p.can_probe() {
            "Автопроверка доступна только для публичных DNS. Для локального DNS проверьте настройки вручную."
        } else if p.doh.is_empty() {
            "Проверка использует обычный DNS. Системные настройки изменятся только после подтверждения."
        } else {
            "Проверка использует UDP и при отсутствии ответа пробует DoH. Windows получит шаблон DoH без перехода на обычный DNS."
        };
        self.body(24., y, 309., 70., description);
        y += 74.;
        self.button(16., y, 327., "Применить к адаптеру", "dns-apply");
        y += 46.;
        if is_custom_dns(&u.conf, p) {
            self.outline(17., y, 327., 32., "Убрать из своих DNS", "dns-remove");
            y += 40.;
        }
        self.outline(17., y, 327., 32., "Назад к списку", "dns");
        y + 57.
    }
    fn dns_view(&mut self, details: bool) -> f32 {
        let u = self.ui;
        let net = &u.extra.dns;
        if details {
            return self.dns_details();
        }
        let (items, builtin) = dns::presets_with_source(&u.conf);
        let name = net
            .adapters
            .get(net.selected)
            .map(|p| p.1.as_str())
            .unwrap_or("Адаптер");
        self.action_heading(Face::new(25., 14., 85., 28.), "DNS-СЕРВЕРЫ", 11.5);
        self.outline(110., 14., 86., 28., "Свой DNS", "dns-custom");
        self.outline(
            205.,
            14.,
            129.,
            28.,
            if net.refreshing {
                "Обновляю…"
            } else {
                "Обновить список"
            },
            "dns-refresh",
        );
        self.label(25., 49., 101., name.to_string(), 12., TEXT, true);
        self.right(128., 49., 199., net.message.clone(), 11.8, TEXT, false);
        self.hit(17., 46., 110., 22., "dns-adapter");
        self.hit(128., 46., 206., 22., "dns-read");
        let probing = net.stop.is_some();
        let text = if probing {
            format!("Остановить · {} из {}", net.done, net.scope.len())
        } else {
            "Проверить все и показать, что открывается".to_owned()
        };
        self.label(
            27.,
            71.,
            300.,
            text,
            12.5,
            if probing { BLUE } else { TEXT },
            true,
        );
        self.hit(17., 69., 317., 25., "dns-check");
        self.field_box(
            17.,
            98.,
            317.,
            36.,
            "Поиск по названию, адресу или тегу",
            "findsettings",
            true,
        );
        let search = u.search.trim().to_lowercase();
        let mut order = items
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                search.is_empty()
                    || format!(
                        "{} {} {} {} {} {} {}",
                        p.name,
                        p.text(),
                        p.tags.join(" "),
                        dns_tags(p),
                        p.description,
                        p.doh,
                        p.addresses6()
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                    .to_lowercase()
                    .contains(&search)
            })
            .collect::<Vec<_>>();
        if !probing {
            order.sort_by_key(|(_, p)| match net.checked(p).map(|r| r.latency) {
                Some(dns::check::Latency::Ok(ms)) => ms,
                Some(_) => u64::MAX - 1,
                _ => u64::MAX,
            })
        }
        // A single scroller keeps the list, description and transfer controls
        // together. Measure with the same font and line height used by body().
        let system = dns_system_matches(&search);
        let mut wrapper = self
            .cx
            .text_system()
            .line_wrapper(font(u.scene.text_face), px(12.5));
        let rows = order
            .into_iter()
            .map(|(index, p)| {
                let desc = if p.description.is_empty() {
                    0.
                } else {
                    let breaks = wrapper
                        .wrap_line(
                            &[LineFragment::text(&p.description)],
                            px(186.),
                            IndentAdjustment::NoIndent,
                        )
                        .count();
                    (breaks + 1) as f32 * 16.7
                };
                let report = net.checked(p);
                let custom = index >= builtin;
                let height = 58.7 + desc + if report.is_some() { 18. } else { 0. };
                (p, desc, report, custom, height)
            })
            .collect::<Vec<_>>();
        let mut y = 147.;
        let full = (rows.iter().map(|r| r.4).sum::<f32>() + if system { 58. } else { 0. }).max(45.);
        self.card(17., 142., 317., full + 10.);
        if system {
            self.label(32., y + 9.5, 185., "Системный (DHCP)", 14., FG, true);
            if net.state.as_ref().is_some_and(dns::State::fully_automatic) {
                self.glyph(165., y + 8., 21., "CircleCheck", FG, 1.);
            }
            self.body(32., y + 31.5, 283., 18., "DNS от роутера или провайдера");
            self.hit_round(22., y, 307., 58., 12., "dns-auto");
            y += 58.;
        }
        for (p, desc, report, custom, height) in rows {
            if y > 147. {
                self.line(32., y - 1., 287.)
            }
            let current = net.state.as_ref().is_some_and(|s| s.matches_preset(p));
            let checking = probing && net.scope.contains(&p.primary) && report.is_none();
            self.label(
                32.,
                y + 9.5,
                if current { 162. } else { 186. },
                p.name.clone(),
                14.,
                FG,
                true,
            );
            if current {
                self.glyph(196., y + 8., 21., "CircleCheck", FG, 1.);
            }
            if desc > 0. {
                self.body(32., y + 31., 186., desc + 1., p.description.clone());
            }
            let mut meta = p.text().replace(", ", " · ");
            let tags = dns_tags(p);
            if !tags.is_empty() {
                meta.push_str("  ·  ");
                meta.push_str(&tags.replace(" · ", ", "));
            } else if custom {
                meta.push_str("  ·  Свой DNS");
            }
            self.label(32., y + 34. + desc, 186., meta, 11.5, GRAY, false);
            if let Some(r) = report {
                self.label(
                    32.,
                    y + 52. + desc,
                    186.,
                    format!("{} · Сервисы {}/4", r.latency.text(), r.count()),
                    11.5,
                    if r.count() == 4 { GREEN } else { TEXT },
                    true,
                );
            }
            self.hit_row(17., y, 317., height, 207., format!("dns-item-{}", p.primary));
            let text = if checking {
                "Проверяю…"
            } else if report.is_some() {
                "Повторить"
            } else {
                "Проверить"
            };
            let center = y + height / 2.;
            let button = center - 14. - if custom { 11. } else { 0. };
            if !probing {
                self.outline(
                    227.,
                    button,
                    92.,
                    28.,
                    text,
                    &format!("dns-one-{}", p.primary),
                );
            } else {
                self.center(
                    227.,
                    button + 5.,
                    92.,
                    text,
                    12.,
                    TEXT,
                    FontWeight::SEMIBOLD,
                );
            }
            if custom {
                let forget = Face::new(250., center + 3., 46., 24.);
                let hit_key = format!("dns-forget-{}", p.primary);
                self.mark_ink(&hit_key);
                self.face_glyph(forget, 16., "Trash", TEXT, 1.);
                self.hit_face(
                    forget, forget, 10.,
                    hit_key,
                );
            }
            y += height;
        }
        if y == 147. {
            self.sub(32., 159., 285., "Ничего не найдено")
        }
        y = 147. + full + 13.;
        if net.browser_hint {
            self.body(25.,y,307.,42.,"Перезапустите браузер. Защищённый DNS в браузере может работать отдельно от Windows.");
            self.label(25., y + 41., 288., "Больше не показывать", 11.8, BLUE, true);
            self.hit(18., y + 37., 262., 23., "dns-nohint");
            y += 63.;
        } else if net.status.is_empty() {
            self.body(
                25.,
                y,
                303.,
                51.,
                "Проверка не меняет DNS Windows. Для выбора адаптера нажмите на его имя вверху.",
            );
            y += 54.;
        } else {
            let h = if net.status.chars().count() > 80 {
                85.
            } else {
                46.
            };
            self.body(25., y, 307., h, net.status.clone());
            y += h + 4.;
        }
        self.label(
            25.,
            y,
            300.,
            format!("Версия списка DNS · {}", dns::catalog::revision()),
            11.5,
            TEXT,
            false,
        );
        y = (y + 25.).max(self.height - 204.);
        self.label(27., y, 139., "Экспорт своих DNS", 12.3, TEXT, true);
        self.hit(19., y - 4., 141., 26., "dns-export");
        self.label(169., y, 169., "Импорт из файла", 12.3, TEXT, true);
        self.hit(163., y - 4., 174., 26., "dns-import");
        y += 28.;
        self.label(27., y, 139., "Скопировать", 12.3, TEXT, true);
        self.hit(19., y - 4., 141., 26., "dns-copy");
        self.label(169., y, 169., "Импорт из буфера", 12.3, TEXT, true);
        self.hit(163., y - 4., 174., 26., "dns-add");
        y += 28.;
        self.outline(17., y, 156., 29., "Автоматически", "dns-auto");
        self.outline(181., y, 153., 29., "Вернуть прежний", "dns-undo");
        y += 40.;
        self.center(
            17.,
            y,
            327.,
            "Сбросить DNS на всех адаптерах".to_string(),
            12.3,
            TEXT,
            FontWeight::SEMIBOLD,
        );
        self.hit(17., y - 4., 317., 28., "dns-reset-many");
        y + 54.
    }
    fn custom_dns(&mut self) -> f32 {
        let d = &self.ui.extra.dns;
        self.section(25., 18., "ДОБАВЛЕНИЕ СЕРВЕРА");
        self.card(17., 42., 327., 389.);
        for (i, (label, hint)) in [
            ("Название", "Мой DNS"),
            ("Основной IPv4", "Адрес сервера"),
            ("Дополнительный IPv4", "Необязательно"),
            ("DNS-over-HTTPS", "https://…/dns-query · необязательно"),
            ("Описание", "Необязательно"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 54. + 75. * i as f32;
            let chosen = self.ui.field == Field::Dns(i);
            self.label(32., y, 299., label, 13.4, FG, true);
            self.surface(
                30.,
                y + 25.,
                301.,
                38.,
                17.,
                BG,
                1.,
                if chosen { BLUE } else { LINE },
            );
            let value = &d.draft[i];
            if chosen && self.ui.select_all && !value.is_empty() {
                self.add(
                    rect(
                        42.,
                        y + 33.,
                        (value.chars().count() as f32 * 7.).min(271.),
                        21.,
                    )
                    .bg(rgba(0x2983f580)),
                )
            }
            self.label(
                43.,
                y + 35.,
                273.,
                if value.is_empty() && !chosen {
                    hint.into()
                } else {
                    format!(
                        "{}{}",
                        value,
                        if chosen && !self.ui.select_all {
                            "│"
                        } else {
                            ""
                        }
                    )
                },
                12.5,
                if value.is_empty() { TEXT } else { FG },
                false,
            );
            self.hit(30., y + 25., 301., 38., format!("dns-field-{i}"))
        }
        self.solid(17., 447., 327., 34., "Добавить в список", "dns-create");
        self.body(25.,498.,304.,69.,"Добавление сохранит адреса в приложении. Чтобы изменить DNS в Windows, выберите сервер из списка и подтвердите применение.");
        582.
    }
}
