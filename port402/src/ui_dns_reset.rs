// An explicit list of active physical adapters replaces the old global
// PowerShell reset. Never change tunnel, loopback or provider policies.
struct DnsResetItem {
    label: String,
    state: Result<dns::State, String>,
    selected: bool,
}
impl Ui {
    fn dns_reset_action(&mut self, k: &str) {
        if self.extra.dns.pending {
            return;
        }
        match k {
            "dns-reset-many" => {
                let net = &mut self.extra.dns;
                net.reset.clear();
                net.reset_flush = true;
                net.pending = true;
                net.browser_hint = false;
                self.show(Side::Tool(Tool::DnsReset));
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let entries = traffic::uplinks()
                        .into_iter()
                        .map(|(i, label)| {
                            let state = dns::read(i);
                            let selected = state.as_ref().is_ok_and(|s| s.can_reset());
                            DnsResetItem {
                                label,
                                state,
                                selected,
                            }
                        })
                        .collect();
                    let _ = tx.send(Event::Extra(ExtraEvent::ResetPreview(entries)));
                });
            }
            "dns-reset-flush" => self.extra.dns.reset_flush = !self.extra.dns.reset_flush,
            "dns-reset-ask" => {
                let count = self.extra.dns.reset.iter().filter(|e| e.selected).count();
                if count == 0 {
                    self.log("Сначала выберите адаптеры");
                    return;
                }
                let cache = if self.extra.dns.reset_flush {
                    " Системный кеш DNS будет очищен."
                } else {
                    ""
                };
                self.prompt(format!("Вернуть автоматический DNS? Выбрано адаптеров — {count}. Ручные адреса IPv4, IPv6 и их настройки DoH будут сброшены.{cache}\n\nДля каждого изменённого адаптера сохранится копия."),"dns-reset-yes")
            }
            "dns-reset-yes" => {
                if self.vpn_active || self.busy || self.guard == Some(true) {
                    self.log("Сначала отключите VPN и защиту");
                    return;
                }
                let cards = self
                    .extra
                    .dns
                    .reset
                    .iter()
                    .filter(|e| e.selected)
                    .filter_map(|e| e.state.as_ref().ok().cloned())
                    .collect::<Vec<_>>();
                if cards.is_empty() || !self.admin_prompt() {
                    return;
                }
                let flush = self.extra.dns.reset_flush;
                self.extra.dns.pending = true;
                self.extra.dns.message = "Возвращаю DNS…".into();
                let tx = self.tx.clone();
                let settings = self.conf.clone();
                let account = self.account.clone();
                self.show(Side::Tool(Tool::Dns));
                std::thread::spawn(move || {
                    let result = dns::reset_selected(cards, flush, || {
                        profile::checkpoint(&settings, account, profile::Reason::DnsReset).map(drop)
                    });
                    let _ = tx.send(Event::Extra(ExtraEvent::ResetApplied(result)));
                });
            }
            _ => {
                if let Some(row) = k
                    .strip_prefix("dns-reset-item-")
                    .and_then(|v| v.parse::<usize>().ok())
                    .and_then(|i| self.extra.dns.reset.get_mut(i))
                    && row.state.as_ref().is_ok_and(|s| s.can_reset())
                {
                    row.selected = !row.selected
                }
            }
        }
    }
}
impl Board<'_, '_, '_> {
    fn dns_reset_panel(&mut self) -> f32 {
        let d = &self.ui.extra.dns;
        self.section(24., 20., "СЕТЕВЫЕ АДАПТЕРЫ");
        self.body(24.,51.,309.,92.,"Вернуть автоматический DNS на выбранных активных адаптерах. VPN, отключённые устройства и общие шаблоны DoH останутся без изменений.");
        let mut y = 143.;
        if d.pending || d.reset.is_empty() {
            self.body(
                24.,
                y,
                308.,
                45.,
                if d.pending {
                    "Проверяю состояние сети…"
                } else {
                    "Не найдено активных физических адаптеров."
                },
            );
            y += 57.;
        }
        for (i, item) in d.reset.iter().enumerate() {
            let can = item.state.as_ref().is_ok_and(|s| s.can_reset());
            let text = match &item.state {
                Ok(s) if can => s.reset_description(),
                Ok(_) => "Проверьте профиль или прерванную смену DNS".into(),
                Err(e) => e.clone(),
            };
            self.card(17., y, 326., 79.);
            self.strong(33., y + 14., 225., item.label.clone(), 14., FG);
            self.sub(33., y + 44., 287., text);
            if can {
                if let Ok(state) = &item.state {
                    self.switch_for(
                        279.,
                        y + 12.,
                        44.,
                        26.,
                        item.selected,
                        &format!("dns-reset-item-{i}"),
                        &format!("dns-reset-{}", state.guid),
                    );
                }
                self.hit_row(17., y, 326., 79., 254., format!("dns-reset-item-{i}"))
            }
            y += 91.;
        }
        self.card(17., y, 326., 54.);
        self.label(
            32.,
            y + 17.,
            240.,
            "Очистить системный кеш DNS",
            13.1,
            FG,
            true,
        );
        self.toggle(279., y + 14., d.reset_flush, "dns-reset-flush");
        self.hit_row(17., y, 326., 54., 255., "dns-reset-flush");
        y += 75.;
        let count = d.reset.iter().filter(|e| e.selected).count();
        if count > 0 {
            self.button(
                17.,
                y,
                326.,
                &format!("Вернуть автоматический DNS · {count}"),
                "dns-reset-ask",
            )
        } else {
            self.sub(36., y + 10., 281., "Выберите хотя бы один адаптер")
        }
        y += 45.;
        self.outline(17., y, 326., 32., "Назад", "back");
        y + 57.
    }
}
