use zapret::steam;
#[derive(Default)]
struct SteamPanel {
    pid: Option<u32>,
    finished: Option<Instant>,
    cancel: Option<Arc<AtomicBool>>,
    proposal: Option<steam::Change>,
    undo: Option<steam::Change>,
    recovering: bool,
    comparing: bool,
}
impl Drop for SteamPanel {
    fn drop(&mut self) {
        if let Some(token) = &self.cancel {
            token.store(true, Ordering::Release)
        }
    }
}
impl SteamPanel {
    fn fresh(&self) -> bool {
        self.finished
            .is_some_and(|t| t.elapsed() < Duration::from_secs(600))
    }
    fn invalidate(&mut self) {
        self.pid = None;
        self.finished = None;
        self.proposal = None;
        self.undo = None;
    }
}
enum SteamEvent {
    Progress(String),
    Done(
        Result<steam::ResultState, String>,
        Option<Choice>,
        Option<u32>,
        Option<Arc<zapret::matches::Rules>>,
    ),
}
impl Ui {
    fn clear_service_profiles(&mut self, approved: Option<&str>) {
        use sha2::{Digest, Sha256};
        let active = Choice::from(&self.conf);
        if !active.v2 || active.steam_presets.is_empty() || self.side != Side::Tool(Tool::Advanced)
        {
            return;
        }
        if self.read_only_settings
            || self.extra.working
            || self.scene.ip_refresh
            || self.scene.backups.busy
            || self.scene.servers.busy()
            || self.scene.servers.trial.cancel.is_some()
        {
            self.log("Сейчас изменить сетевые профили нельзя.");
            return;
        }
        let stamp = Sha256::digest(self.conf["steamPresetsV3"].to_string().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let Some(expected) = approved else {
            self.prompt(format!("Сбросить подбор для сайтов и Steam во всех сетях? Профилей · {}. Перед сбросом сохраним копию. Режим Steam, настройки VPN и история проверок останутся прежними.",active.steam_presets.len()),&format!("adv-clear-profiles-{stamp}"));
            return;
        };
        if expected != stamp {
            self.log("Состав профилей изменился. Откройте подтверждение заново.");
            return;
        }
        let mut next = self.conf.clone();
        next["steamPresetsV3"] = json!([]);
        if let Err(e) =
            profile::checkpoint(&self.conf, self.account.clone(), profile::Reason::Reset)
                .and_then(|_| self.write_settings(&next))
        {
            self.log(e);
            return;
        }
        self.conf = next;
        self.scene.servers.trial.invalidate();
        if self.pending_options().is_some() {
            self.scene
                .scroll("sideTool(Advanced)")
                .set_offset(point(px(0.), px(0.)));
            self.log(
                "Профили сброшены. Нажмите «Применить» для перезапуска или «Отмена» для возврата.",
            )
        } else {
            self.log("Сетевые профили сброшены.")
        }
    }
    fn steam_action(&mut self, k: &str) {
        let s = &self.scene.servers;
        if let Some(token) = &s.trial.cancel {
            if s.trial.comparing && k == "srv-stop-trial" {
                token.store(true, Ordering::Release);
                self.scene.servers.note = "Завершаю пробу и возвращаю прежний режим…".into();
            }
            return;
        }
        if self.side != Side::Tool(Tool::Servers) || s.archive || s.selected.is_some() || s.busy() {
            return;
        }
        let Some(active) = self.extra.active.as_ref() else {
            self.scene.servers.note =
                "Подбор доступен для Zapret 2, запущенного из этой копии приложения.".into();
            return;
        };
        if self.extra.boot == Some(true) {
            self.scene.servers.note =
                "Для сетевого подбора запустите Zapret в приложении, без службы Windows.".into();
            return;
        }
        if self.read_only_settings
            || !self.can_compare()
            || !(active.v2 && active.custom.is_none())
            || !crate::tunnel::admin()
            || self.scene.pending_ip.is_some()
            || active != &Choice::from(&self.conf)
        {
            self.scene.servers.note =
                "Нужен штатный Zapret 2 без несохранённых изменений. Отключите VPN и SOCKS5."
                    .into();
            return;
        }
        let undo = matches!(k, "srv-revert-mode" | "srv-undo-mode");
        if !undo && !s.trial.fresh() {
            self.scene.servers.note =
                "Выполните новую проверку. Результаты действуют 10 минут.".into();
            return;
        }
        let job = if matches!(k, "srv-trial" | "srv-start-trial") {
            let Some(report) = s.current.as_ref().filter(|r| {
                r.can_compare()
                    && r.proxy.is_some_and(|p| {
                        self.tg_owned && !self.tg_busy && Some(p.pid) == self.tg_pid && p.live()
                    })
            }) else {
                self.scene.servers.note =
                    "Включите TGWS и повторите проверку всех адресов выбранного режима.".into();
                return;
            };
            let Some(pid) = s.trial.pid.filter(|&p| Some(p) == self.extra.active_pid) else {
                return;
            };
            if k == "srv-trial" {
                self.prompt("Сравнить встроенные варианты для Steam и недоступных сайтов? Возможны краткие обрывы. После полной проверки вернётся прежний режим. Применить новый можно отдельно.","srv-start-trial");
                return;
            }
            steam::Job::Evaluate(steam::Request {
                original: active.clone(),
                report: report.clone(),
                pid,
            })
        } else {
            let Some(change) = (if undo {
                &s.trial.undo
            } else {
                &s.trial.proposal
            })
            .as_ref()
            .filter(|v| v.before == *active && Some(v.pid) == self.extra.active_pid) else {
                return;
            };
            if matches!(k, "srv-accept-mode" | "srv-revert-mode") {
                let target = if undo {
                    "srv-undo-mode"
                } else {
                    "srv-save-mode"
                };
                self.prompt(format!("Перезапустить текущую стратегию с вариантом «{}»? Настройки сайтов сохраняются для этой сети.",change.label()),target);
                return;
            }
            change.clone().job(undo)
        };
        let token = Arc::new(AtomicBool::new(false));
        let comparing = matches!(&job, steam::Job::Evaluate(_));
        if self
            .extra
            .zap
            .send(ZJob::Steam(job, token.clone()))
            .is_err()
        {
            self.scene.servers.note = "Нет связи с компонентом Zapret".into();
            return;
        }
        self.extra.working = true;
        let s = &mut self.scene.servers;
        if comparing {
            s.clock = Some(servers::Clock::start(&s.history, false, true));
            s.trials_open = false;
        }
        s.trial.comparing = comparing;
        s.trial.cancel = Some(token);
        s.trial.recovering = false;
        s.note = "Проверяю текущую стратегию…".into();
        self.reset_server_scroll();
    }
    fn steam_received(&mut self, ev: SteamEvent) {
        let (result, state, pid, rules) = match ev {
            SteamEvent::Progress(text) => {
                self.scene.servers.note = text;
                return;
            }
            SteamEvent::Done(result, state, pid, rules) => (result, state, pid, rules),
        };
        if self.page == Page::Monitor {
            self.monitor_refresh(true);
        }
        self.extra.rules = rules;
        if state.is_some() && result.is_ok() {
            self.scene.health.zapret_failed = false;
        }
        self.extra.active = state;
        self.extra.active_pid = pid;
        self.extra.working = false;
        let recovering = self.scene.servers.trial.recovering;
        self.scene.servers.trial.cancel = None;
        self.scene.servers.trial.recovering = false;
        let seconds = self.scene.servers.clock.take().map_or(0, |t| t.elapsed());
        let note = match result {
            Ok(steam::ResultState::Measured(v)) => {
                let s = &mut self.scene.servers;
                s.trial.pid = pid;
                s.trial.finished = Some(Instant::now());
                s.trial.proposal = v.proposed;
                let mut r = v.report;
                r.seconds = seconds;
                r.trials = v.lines;
                let mut message = r
                    .trial
                    .as_ref()
                    .map(|t| t.reason.clone())
                    .unwrap_or_default();
                s.quick = r.quick;
                s.current = Some(r);
                if let Some(warning) = s.save_result() {
                    message.push(' ');
                    message.push_str(warning)
                }
                message
            }
            Ok(steam::ResultState::Applied(reverse, undo)) => {
                self.scene.servers.trial.invalidate();
                if recovering {
                    "Настройки не сохранились. Предыдущий режим восстановлен.".into()
                } else {
                    let mut next = self.conf.clone();
                    next["steam"] = json!(reverse.before.steam);
                    if !reverse.before.steam_presets.is_empty()
                        || self.conf.get("steamPresetsV3").is_some()
                    {
                        next["steamPresetsV3"] = json!(reverse.before.steam_presets);
                    }
                    if Choice::from(&next) != reverse.before || self.write_settings(&next).is_err()
                    {
                        let token = Arc::new(AtomicBool::new(false));
                        if self
                            .extra
                            .zap
                            .send(ZJob::Steam(reverse.job(true), token.clone()))
                            .is_ok()
                        {
                            self.scene.servers.trial.recovering = true;
                            self.scene.servers.trial.cancel = Some(token);
                            self.extra.working = true;
                            self.scene.servers.note =
                                "Ошибка записи. Возвращаю предыдущий режим…".into();
                            return;
                        }
                        "Ошибка сохранения и возврата режима. Проверьте Zapret.".into()
                    } else {
                        self.conf = next;
                        let (outcome, why) = if undo {
                            (servers::Outcome::Restored, "Возвращён прежний режим.")
                        } else {
                            (servers::Outcome::Applied, "Настройки применены.")
                        };
                        let label = reverse.active_label();
                        let mut text =
                            format!("Вариант «{label}». Повторите проверку для нового результата.");
                        let reason = format!("{why} Режим «{label}».");
                        if let Some(warning) =
                            self.scene
                                .servers
                                .mark_trial(reverse.trial_id, outcome, &reason)
                        {
                            text.push(' ');
                            text.push_str(warning)
                        }
                        if !undo {
                            self.scene.servers.trial.undo = Some(reverse);
                        }
                        text
                    }
                }
            }
            Err(e) => {
                self.scene.servers.trial.invalidate();
                if recovering {
                    format!("Не удалось сохранить или вернуть режим. {e}")
                } else {
                    e
                }
            }
        };
        self.extra.result = note.clone();
        self.scene.servers.note = note.clone();
        self.log(note);
        if self.side == Side::Tool(Tool::Servers) {
            self.flash = None
        }
    }
}
impl Board<'_, '_, '_> {
    fn proposed_sites(&mut self, mut y: f32, choice: &steam::Change) -> f32 {
        let rows = choice.site_changes();
        if rows.is_empty() {
            return y;
        }
        self.section(24., y + 4., "ПРАВИЛА ДЛЯ ЭТОЙ СЕТИ");
        y += 27.;
        let height = rows.len() as f32 * 46. + 8.;
        self.card(17., y, 317., height);
        y += 4.;
        for (i, (host, method)) in rows.into_iter().enumerate() {
            if i > 0 {
                self.line(30., y, 289.)
            }
            self.label(31., y + 4., 287., host, 12.5, FG, true);
            self.sub(31., y + 23., 287., format!("Вариант · {method}"));
            y += 46.;
        }
        y + 14.
    }
    fn steam_controls(&mut self, mut y: f32, r: &servers::Report, archive: bool) -> f32 {
        let u = self.ui;
        let s = &u.scene.servers;
        let t = &s.trial;
        if !archive {
            if t.cancel.is_some() {
                if t.comparing {
                    self.outline(17., y, 317., 32., "Остановить подбор", "srv-stop-trial");
                    y += 42.
                }
            } else if let Some(undo) = t
                .undo
                .as_ref()
                .filter(|c| Some(c.pid) == u.extra.active_pid)
            {
                self.body(
                    28.,
                    y + 3.,
                    295.,
                    36.,
                    format!("До подбора · {}", undo.label()),
                );
                y += 41.;
                y = self.proposed_sites(y, undo);
                self.outline(
                    17.,
                    y,
                    317.,
                    32.,
                    "Вернуть прежний режим",
                    "srv-revert-mode",
                );
                y += 42.;
            } else if let Some(c) = &t.proposal {
                if !t.fresh()
                    || Some(c.pid) != u.extra.active_pid
                    || u.extra.active.as_ref() != Some(&c.before)
                {
                    self.body(
                        28.,
                        y + 3.,
                        295.,
                        48.,
                        "Предложение устарело. Повторите проверку, прежде чем менять режим.",
                    );
                    return y + 53.;
                }
                self.body(28., y + 3., 295., 52., c.label());
                y += 56.;
                y = self.proposed_sites(y, c);
                self.solid(
                    17.,
                    y,
                    317.,
                    32.,
                    "Применить проверенный вариант",
                    "srv-accept-mode",
                );
                y += 42.;
            } else if r.can_compare() && t.fresh() && t.pid.is_some() && t.pid == u.extra.active_pid
            {
                if u.extra.boot == Some(true) {
                    self.body(24.,y+2.,301.,57.,"Для подбора по сети запустите Zapret в приложении. Служба Windows использует общие настройки.");
                    y += 64.;
                } else {
                    self.outline(17., y, 317., 32., "Оптимизировать стратегию", "srv-trial");
                    y += 42.;
                }
            }
        }
        if !r.trials.is_empty() {
            let open = s.trials_open;
            self.card(
                17.,
                y,
                317.,
                if open {
                    51. + r.trials.len() as f32 * 58.
                } else {
                    42.
                },
            );
            self.label(
                31.,
                y + 12.,
                259.,
                format!("Результаты подбора · {}", r.trials.len()),
                12.7,
                FG,
                true,
            );
            self.icon(
                305.,
                y + 13.,
                15.,
                if open { "ChevronDown" } else { "ChevronRight" },
            );
            self.hit(17., y, 317., 42., "srv-trials");
            y += 42.;
            if open {
                for l in &r.trials {
                    self.line(31., y, 287.);
                    self.body(31., y + 2., 284., 54., l.clone());
                    y += 58.;
                }
                y += 9.
            }
            y += 7.
        }
        y
    }
}
