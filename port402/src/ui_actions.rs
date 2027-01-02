use crate::versions;
#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreAccess {
    Idle,
    PauseOwned,
    SettingsOnly,
}
fn restore_window_size(size: Size<Pixels>, cx: &App) -> Bounds<Pixels> {
    let normal = Bounds::centered(None, size, cx);
    let Some(conf) = fs::read(store::root().join("settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return normal;
    };
    if conf["rememberWindow"] != true {
        return normal;
    }
    let Ok([x, y, w, h]) = serde_json::from_value::<[f32; 4]>(conf["windowBounds"].clone()) else {
        return normal;
    };
    if w < 880. || h < 680. || ![x, y, w, h].iter().all(|v| v.is_finite()) {
        return normal;
    }
    for display in cx.displays() {
        let screen = display.bounds();
        let left = f32::from(screen.origin.x);
        let top = f32::from(screen.origin.y);
        let width = f32::from(screen.size.width);
        let height = f32::from(screen.size.height);
        if x >= left - 12.
            && y >= top - 12.
            && x + 100. < left + width
            && y + 80. < top + height
            && width >= 880.
            && height >= 680.
        {
            let width2 = w.min(width);
            let height2 = h.min(height);
            return Bounds::new(
                point(
                    px(x.clamp(left, left + (width - width2))),
                    px(y.clamp(top, top + (height - height2))),
                ),
                gpui::size(px(width2), px(height2)),
            );
        }
    }
    normal
}
impl Ui {
    fn capture_window_size(&mut self, w: &Window) {
        if !self.flag("rememberWindow") {
            self.scene.pending_size = None;
            self.scene.last_size = None;
            return;
        }
        if let WindowBounds::Windowed(b) = w.window_bounds() {
            let bounds = [
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ];
            if bounds[2] >= 880.
                && bounds[3] >= 680.
                && bounds[0] > -32000.
                && bounds[1] > -32000.
                && self.scene.last_size != Some(bounds)
            {
                self.scene.last_size = Some(bounds);
                self.scene.pending_size = Some((bounds, Instant::now()));
            }
        }
    }
    fn commit_window_size(&mut self) {
        if let Some((b, t)) = self.scene.pending_size
            && t.elapsed() > Duration::from_millis(450)
        {
            self.scene.pending_size = None;
            if self.flag("rememberWindow") && self.conf["windowBounds"] != json!(b) {
                self.conf["windowBounds"] = json!(b);
                self.save()
            }
        }
    }
    fn set_position(&mut self, lat: f64, lon: f64, label: &str) {
        self.conf["cityLabel"] = json!(label);
        self.conf["pinX"] = json!((14. + (lon + 179.) * 2.15).clamp(0., 800.));
        self.conf["pinY"] = json!((10. + (89. - lat) * 2.).clamp(0., 334.));
        self.save();
        self.go(Page::Home);
    }
    fn scan_versions(&mut self) {
        self.fetch_versions();
        if self.scene.checking_versions {
            return;
        }
        self.scene.checking_versions = true;
        self.scene.version_status = "Проверяем сборки и контрольные суммы…".into();
        self.scene.previous = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Extra(ExtraEvent::VersionStatus(versions::scan())));
        });
    }
    fn may_restore(&mut self) -> bool {
        self.may_restore_profile(RestoreAccess::Idle)
    }
    fn may_restore_profile(&mut self, access: RestoreAccess) -> bool {
        self.scene.meter.cancel_background();
        if access == RestoreAccess::PauseOwned && (self.outside_z() || self.outside_tg()) {
            self.log("Компонент работает в другой установке. Дождитесь его остановки перед восстановлением профиля или пакетов.");
            return false;
        }
        if self.extra.report.is_some()
            || self.busy
            || self.vpn_active
            || self.port.is_some()
            || self.guard == Some(true)
            || self.extra.working
            || access != RestoreAccess::PauseOwned && (self.extra.active.is_some() || self.tg_owned)
            || access == RestoreAccess::SettingsOnly && self.read_only_settings
            || access != RestoreAccess::Idle
                && (self.recovering || self.scene.flow.start.is_some()
                    || self.scene.flow.stopping.is_some() || self.scene.updates.stop.is_some())
            || self.tg_busy
            || self.refreshing
            || self.scene.ip_refresh
            || self.scene.core.changing
            || self.extra.dns.pending
            || self.scene.meter.busy()
        {
            self.log("Сначала остановите компоненты клиента и снимите блокировку");
            return false;
        }
        true
    }
    fn enabled_mods(&self) -> Vec<(usize, String)> {
        let mut active = Vec::new();
        for (kind, key) in [
            (0, "customV1"),
            (0, "customV2"),
            (1, "domainMods"),
            (1, "excludeMods"),
            (2, "activeHosts"),
        ] {
            let entries = if kind == 0 {
                active_strategies(&self.conf, key == "customV2")
            } else {
                zapret::strings(&self.conf, key)
            };
            for name in entries {
                if !name.is_empty()
                    && !active
                        .iter()
                        .any(|(i, n): &(usize, String)| *i == kind && n.eq_ignore_ascii_case(&name))
                {
                    active.push((kind, name))
                }
            }
        }
        active
    }
    fn mod_active(&self, kind: usize, name: &str) -> bool {
        match kind {
            0 => [false, true].into_iter().any(|v2| {
                active_strategies(&self.conf, v2)
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name))
            }),
            1 => ["domainMods", "excludeMods"].iter().any(|key| {
                zapret::strings(&self.conf, key)
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name))
            }),
            2 => zapret::strings(&self.conf, "activeHosts")
                .iter()
                .any(|n| n.eq_ignore_ascii_case(name)),
            _ => false,
        }
    }
    fn read_hosts(&mut self) {
        self.scene.hosts = zapret::strings(&self.conf, "activeHosts");

        self.files = mods::list(&store::root(), 2);
    }
    fn refresh_ip_details(&mut self) {
        let v2 = self.conf["zapretGeneration"] == 2;
        self.scene.ip_check = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Extra(ExtraEvent::IpDetails(
                v2,
                crate::ipsets::summary(v2),
            )));
        });
    }
    fn check_hosts(&mut self, activate: bool) {
        self.scene.hosts_requested = activate;
        if self.scene.hosts_busy {
            return;
        }
        if activate && !self.scene.stock_hosts.is_empty() {
            self.confirm_stock_hosts();
            return;
        }
        self.scene.hosts_busy = true;
        self.scene.hosts_available = false;
        self.scene.stock_hosts.clear();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Extra(ExtraEvent::StockHosts(hosts::check_stock())));
        });
    }
    fn confirm_stock_hosts(&mut self) {
        self.prompt(format!("Добавить в системный hosts адреса Telegram и Discord из Flowseal на GitHub? Загружено {} записей. Сохраним резервную копию и обновим кеш DNS. Личные записи останутся на месте.",self.scene.stock_hosts.len()),"adv-hosts-commit");
    }
    fn pending_options(&self) -> Option<&Choice> {
        let active = self.extra.active.as_ref()?;
        let current = Choice::from(&self.conf);
        (active.v2 == current.v2
            && (self.scene.pending_ip.is_some() || active.with_options(&current) != *active))
            .then_some(active)
    }
    fn save_options(&mut self) {
        self.save();
        if self.pending_options().is_some() {
            self.scene
                .scroll("sideTool(Advanced)")
                .set_offset(point(px(0.), px(0.)));
        }
    }
    fn app_action(&mut self, k: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.scene.applying_extras && (k.starts_with("adv-") || k == "update-ip-list") {
            return;
        }
        match k {
            "welcome"=>self.start_welcome(cx),
            k if k.starts_with("setup-")=>self.wizard_action(k),
            "clear-faq"=>{self.search.clear();self.field=Field::Faq}
            "launch-mode-0"=>{self.conf["fullMode"]=json!(false);self.save();}
            "launch-mode-1" if !self.flag("fullModeConfirmed")=>self.prompt("В режиме «Полностью» проверим интернет, версии компонентов и параметры стратегии. Перед установкой покажем список пакетов и запросим подтверждение.","accept-full"),
            "launch-mode-1"|"accept-full"=>{self.conf["fullMode"]=json!(true);self.conf["fullModeConfirmed"]=json!(true);self.save();}
            "theme-light"|"theme-dark"=>{self.conf["followSystem"]=json!(false);self.conf["light"]=json!(k=="theme-light");self.save();}
            "glass-live"|"glass-wallpaper"|"glass-original"=>{
                self.conf["glassBackground"]=json!(&k["glass-".len()..]);
                self.save();
            }
            "tint-clear"|"tint-balanced"|"tint-dense"=>{
                self.conf["glassDensity"]=json!(&k["tint-".len()..]);
                self.save();
            }
            "reset-window"=>{self.conf["windowBounds"]=Value::Null;self.save();self.scene.pending_size=None;w.resize(size(px(880.),px(680.)));crate::tray::center_current();}
            "cities"=>self.show(Side::Tool(Tool::Cities)),
            _ if k.starts_with("city-")=>{
                if let Ok(index)=k[5..].parse::<usize>()&&let Some((lat,lon,name))=self.scene.cities.get(index).cloned(){self.set_position(lat,lon,&name)}
            }
            "windows-location"=>{
                if self.scene.location_busy{return}
                self.scene.location_busy=true;
                let tx=self.tx.clone();
                std::thread::spawn(move||{let _=tx.send(Event::Extra(ExtraEvent::Location(desktop::position())));});
            }
            "speed" => self.refresh_meter(),
            "advanced"|"adv-youtube"=>{
                self.extra.video_hint=None;
                self.show(Side::Tool(Tool::Advanced));
                self.scene.scroll("sideTool(Advanced)").set_offset(point(px(0.),px(0.)));
                self.scene.ip_failure=false;
                self.refresh_ip_details();
                self.check_hosts(false);
                if k=="adv-youtube" && zapret::modes::video(self.conf["zapretGeneration"]==2)==0{
                    self.log("У текущей версии Zapret нет режимов YouTube WS. Выбор поколения доступен в настройках.");
                }
            }
            "adv-profiles" => self.clear_service_profiles(None),
            _ if k.starts_with("adv-clear-profiles-") => self.clear_service_profiles(k.strip_prefix("adv-clear-profiles-")),
            "adv-hosts"=>self.check_hosts(true),
            "adv-hosts-commit"=>{
                if !self.admin_prompt(){return}
                if let Err(e)=profile::checkpoint(&self.conf,self.account.clone(),profile::Reason::Hosts){self.log(e);return}
                match hosts::apply_stock(&self.scene.stock_hosts){
                    Ok(msg)=>{self.scene.hosts_status="Актуален".into();self.scene.hosts_available=false;self.log(msg);}
                    Err(e)=>{self.scene.hosts_status="Не удалось записать".into();self.log(e);}
                }
            }
            "adv-apply"=>{
                if self.extra.working || self.scene.ip_refresh {self.log("Дождитесь окончания операции Zapret");return;}
                if let Some(active)=self.pending_options(){
                    let new=active.with_options(&Choice::from(&self.conf));
                    self.zap_job(ZJob::Apply(new));
                    self.scene.applying_extras=self.extra.working;
                }
            }
            "adv-cancel"=>{
                if self.extra.working {return;}
                if let Some(active)=self.pending_options().cloned() {
                    if let Some(change)=self.scene.pending_ip.as_ref() {
                        if let Err(e)=change.undo(&store::root()) {self.log(e); return;}
                        self.scene.pending_ip=None;
                        self.refresh_ip_details();
                    }
                    active.copy_options(&mut self.conf);
                    self.save();
                    self.log("Восстановлены настройки работающего Zapret");
                }
            }
            "adv-steam-0"|"adv-steam-1"|"adv-steam-2"|"adv-steam-3" if self.conf["zapretGeneration"]==2=>{
                self.conf["steam"]=json!(k.as_bytes().last().unwrap()-b'0'); self.save_options();
            }
            "adv-ws-0"|"adv-ws-1"|"adv-ws-2"|"adv-ws-3"|"adv-ws-4" if self.conf["zapretGeneration"]==2=>{
                let mode=k.as_bytes().last().unwrap()-b'0';
                if zapret::modes::video(true)&(1<<mode)==0{return;}
                self.conf["youtubeWsModeTouched"]=true.into();
                self.extra.video_hint=None;
                self.conf["youtubeWs"]=json!(mode!=0);
                if mode!=0 {self.conf["youtubeWsMode"]=json!(mode);}
                self.save_options();
            }
            "update-ip-list" if !self.scene.ip_refresh=>{
                self.scene.ip_refresh=true;
                let v2=self.conf["zapretGeneration"]==2;
                let tx=self.tx.clone();
                std::thread::spawn(move||{let _=tx.send(Event::Extra(ExtraEvent::IpList(crate::ipsets::update(v2))));});
            }
            "update-ip-list"=>{}
            "check-xray"|"core-install"|"core-accept"|"core-revert"|"core-return"|"core-previous"|"core-previous-accept"|"core-cancel"=>self.core_action(k),
            "adv-game-0"|"adv-game-1"|"adv-game-2"|"adv-game-3"=>{
                self.conf["gameFilter"]=json!(k.as_bytes().last().unwrap()-b'0');self.save_options();
            }
            "adv-ip-0"|"adv-ip-1"|"adv-ip-2"=>{
                self.conf["fullIps"]=json!(k.ends_with('1'));self.conf["allIps"]=json!(k.ends_with('2'));self.save_options();
            }
            "services-recheck"=>{
                let s=&mut self.scene.updates;
                if !s.checking && s.stop.is_none() && s.switch.is_none() {
                    s.startup_scan=false;
                    s.offer=None;
                    self.scan_versions()
                }
            }
            "versions"|"updates"=>{
                self.scene.updates.startup_scan=false;
                self.scene.updates.offer=None;
                self.scene.updates.batch=None;
                self.close_version_picker();
                self.scene.backups.cancel_preview();
                self.scene.backups.preview=None;
                self.scene.backups.note.clear();
                self.show(Side::Tool(Tool::Versions));
                self.scene.scroll("sideTool(Versions)").set_offset(point(px(0.),px(0.)));
                self.load_history();
                self.scan_versions()
            }
            "run-previous" if self.read_only_settings || Plan::read_settings(&self.conf).is_err()=>self.repair_prompt(),
            "previous-version"=>if let Some(build)=&self.scene.previous{
                self.prompt(format!("Запустить Rust {}? Версия 406 сохранит отдельный снимок профиля. Установленная программа останется без изменений.",build.version()),"run-previous")
            },
            "run-previous"=>{
                if !self.may_restore() || !self.may_pass_to_new_client(cx){return}
                let Some(dir)=self.scene.previous.clone()else{return};
                if crate::tunnel::admin(){self.log("Для отката запустите 406 без повышения прав");return}
                if let Err(e)=profile::checkpoint(&self.conf,self.account.clone(),profile::Reason::Earlier).and_then(|_|versions::launch_previous(&dir)){self.log(e)}else{cx.quit()}
            }
            "about-inline"=>self.scene.about_open=!self.scene.about_open,
            "about-client"=>self.show(Side::Tool(Tool::About)),
            "support-project"=>self.show(Side::Tool(Tool::Support)),
            "support-sbp" if self.side==Side::Tool(Tool::Support)=>self.show(Side::Tool(Tool::Sbp)),
            "support-phone" if self.side==Side::Tool(Tool::Sbp)=>{
               cx.write_to_clipboard(ClipboardItem::new_string(support403::PHONE.replace(' ',"")));
               self.log("Номер скопирован");
            }
            "support-tbank" if self.side==Side::Tool(Tool::Sbp)=>{cx.open_url(support403::BANK_URL);self.show(Side::Off);}
            "support-ton" if self.side==Side::Tool(Tool::Support)=>{cx.open_url(support403::TON_URL);self.show(Side::Off);}
            "support-exit"=>self.show(Side::Settings(5)),
            "faq-mobile"=>self.go(Page::Mobile),
            "web-mobile-download"=>cx.open_url("https://github.com/rupleide/NetFixMobile/releases/latest"),
            "web-help"=>cx.open_url("https://t.me/sofirka_hanabi"),
            "web-issues"=>cx.open_url("https://github.com/Je1rei/nespamfix/issues"),
            "web-guide"=>cx.open_url("https://github.com/Flowseal/zapret-discord-youtube/issues"),
            "web-fork"=>cx.open_url("https://github.com/Je1rei/nespamfix"),
            "web-original"=>cx.open_url("https://github.com/rupleide/NetFix"),
            "web-mobile"=>cx.open_url("https://github.com/rupleide/NetFixMobile"),
            "web-zapret"=>cx.open_url("https://github.com/Flowseal/zapret-discord-youtube"),
            "web-tg"=>cx.open_url("https://github.com/Flowseal/tg-ws-proxy"),
            "web-community"=>cx.open_url("https://t.me/NetFixRuBi"),
            "web-author"=>cx.open_url("https://github.com/rupleide"),
            "support-report"=>self.write_report(true),
            "backup" if self.read_only_settings=>self.repair_prompt(),
            "backup"|"restore"=>self.transfer_click(k,cx),
            "repair-selection"=>self.repair_selection(),
            "reset-settings" if self.read_only_settings=>self.repair_prompt(),
            "reset-settings"=>self.prompt("Вернуть начальные настройки? Подписки и моды останутся. Текущие параметры сохранятся в зашифрованной копии.","reset-confirm"),
            "reset-confirm"=>{
                if !self.may_restore(){return}
                if let Err(e)=profile::checkpoint(&self.conf,self.account.clone(),profile::Reason::Reset){self.log(e);return}
                let mut defaults=profile::defaults();
                defaults["activeHosts"]=self.conf["activeHosts"].clone();self.conf=defaults;
                self.save();if let Some(t)=&self.tray{t.dns_enabled(false)}self.go(Page::Home);self.log("Настройки сброшены")
            }
            "hosts"=>{self.read_hosts();self.show(Side::Tool(Tool::Hosts))}
            _ if k.starts_with("host-file-")=>{
                if let Ok(id)=k[10..].parse::<usize>()&&let Some(name)=self.files.get(id).cloned(){
                    let selected=&mut self.scene.hosts;
                    if selected.contains(&name){selected.retain(|v|v!=&name)}else{selected.push(name)}

                }
            }
            "hosts-preview"=>{
                let mut next=self.conf.clone();
                next["activeHosts"]=json!(self.scene.hosts);
                if let Err(e)=self.preview_mod_changes(next){self.log(e)}
            }
            "export-mod"=>match mods::export(&store::root(),self.kind,&self.name){
                Ok(path)=>{self.log("Файл .netfix-mod сохранён");if let Some(folder)=path.parent(){let _=desktop::open_folder(folder);}}
                Err(e)=>self.log(e)
            }
            "archive-mod"=>self.prompt("Переместить этот мод в папку Archive? Его можно будет импортировать снова.","archive-confirm"),
            "archive-confirm"=>{
                if self.mod_active(self.kind,&self.name){self.log("Сначала отключите этот мод");return}
                match mods::archive(&store::root(),self.kind,&self.name){
                    Ok(())=>{self.pick(self.kind);self.log("Мод перемещён в архив")}
                    Err(e)=>self.log(e)
                }
            }
            _=>self.tool_action(k,w,cx)
        }
    }
}
impl Board<'_, '_, '_> {
    fn advanced_panel(&mut self) -> f32 {
        let u = self.ui;
        let c = Choice::from(&u.conf);
        let mut y = 24.;
        // WPF reserves ten DIPs for its scrollbar only when needed. The v1
        // panel usually fits, while the two extra groups in v2 need to scroll.
        let choices=zapret::modes::display_modes(c.v2);
        let video = !choices.ids.is_empty() || !choices.unsupported.is_empty();
        let extra_height=if choices.unsupported.is_empty(){0.}else{24.+20.*choices.unsupported.len() as f32};
        let pending = u.pending_options().is_some();
        let content = 525.2
            + if video { 168. + extra_height } else { 0. }
            + if c.v2 { 168. } else { 0. }
            + if pending { 122. } else { 0. }
            + if c.steam_presets.is_empty(){0.}else{133.};
        let gutter = if content + 54. > self.height { 10. } else { 0. };
        let card_w = 327. - gutter;
        if pending {
            self.card(17., 14., card_w, 118.);
            self.panel(32., 34., 6., 6., 3., 0xeab308);
            self.title(45., 27., 271., "Изменения ещё не действуют");
            self.label(
                45.,
                47.,
                277.,
                "Нажмите «Применить», чтобы перезапустить",
                12.5,
                TEXT,
                false,
            );
            self.label(
                45.,
                64.,
                277.,
                "Zapret с новыми настройками.",
                12.5,
                TEXT,
                false,
            );
            self.solid(
                45.,
                91.,
                112.,
                28.,
                if u.extra.working {
                    "Применяю…"
                } else {
                    "Применить"
                },
                "adv-apply",
            );
            self.outline(165., 91., 73., 28., "Отмена", "adv-cancel");
            y += 122.;
        }
        let mut group = |y: f32,
                         title: &str,
                         status: &str,
                         lines: &[&str],
                         labels: &[&str],
                         index: usize,
                         key: &str| {
            self.label(25., y, 301., title.to_owned(), 11.5, TEXT, true);
            self.right(
                207. - gutter,
                y - 1.,
                129.,
                status,
                12.,
                if index == 0 { TEXT } else { FG },
                false,
            );
            let at = y + 46. + lines.len() as f32 * 17.;
            self.card(17., y + 23., card_w, at - y + 30.);
            for (n, line) in lines.iter().enumerate() {
                self.label(
                    32.,
                    y + 36. + 17. * n as f32,
                    297. - gutter,
                    *line,
                    12.5,
                    TEXT,
                    false,
                );
            }
            if key == "adv-ws-" {
                let widths = [53.8, 45.2, 69.9, 80.7, 33.4];
                let sum:f32=choices.ids.iter().map(|&i|widths[i]).sum();
                self.segment_rail(30.,at,301.-gutter);
                let scale=(293.-gutter)/sum.max(1.);
                let rail = Face::new(34., at + 4., 293. - gutter, 32.);
                let mut x = rail.x;
                let lens = choices.ids.iter().position(|&i| i == index).map(|pos| {
                    let offset = choices.ids[..pos].iter().map(|&i| widths[i]).sum::<f32>() * scale;
                    let face = Face::new(x + offset, rail.y, widths[index] * scale, rail.h);
                    self.select_face(key, rail, face, true)
                });
                for &i in &choices.ids {
                    let face = Face::new(x, rail.y, widths[i] * scale, rail.h);
                    let action = format!("{key}{i}");
                    self.actions.before_ink(&action, self.els.len());
                    self.choice_ink(face, labels[i], 12.5, TEXT, ON_GLASS_BLUE, lens, true);
                    self.hit_choice(key, rail, face, face, action);
                    x += face.w;
                }
                if !choices.unsupported.is_empty(){
                    self.sub(30.,at+47.,295.-gutter,"Требуется обновление клиента");
                    for (n,id) in choices.unsupported.iter().enumerate(){
                        self.label(30.,at+69.+20.*n as f32,295.-gutter,id.strip_prefix("ws-").unwrap_or(id).to_owned(),12.,TEXT,false);
                    }
                }
            } else {
                self.segments(30., at, 301. - gutter, labels, index, key);
            }
            at + match key {
                "adv-ws-" => 71. + extra_height,
                "adv-game-" if c.v2 => 63.,
                "adv-steam-" => 79.,
                "adv-ip-" => 70.3,
                _ => 71.,
            }
        };
        if video {
            y = group(
                y,
                "ЗАГРУЗКА ВИДЕО YOUTUBE",
                ["выключен", "ws-fake", "ws-disorder", "ws-disorder2", "4K"][c.video as usize],
                &[
                    "Режим YouTube WS помогает, когда ролики не",
                    "прогружаются. Видео становится стабильнее, но",
                    "скорость может стать ниже.",
                ],
                &zapret::modes::VIDEO_NAMES,
                c.video as usize,
                "adv-ws-",
            );
        }
        y = group(
            y,
            "ИГРОВОЙ ФИЛЬТР",
            ["выключен", "только TCP", "только UDP", "TCP и UDP"][c.games as usize],
            &[
                "Включает обход для игр и голосовых звонков.",
                "Нужен, если в Discord или игре нет звука или не",
                "получается зайти на сервер. Всё работает -",
                "оставьте «Выкл.».",
            ],
            &["Выкл.", "TCP", "UDP", "TCP и UDP"],
            c.games as usize,
            "adv-game-",
        );
        if c.v2 {
            y = group(
                y,
                "STEAM",
                c.steam_label(),
                &[
                    "Если не грузятся обложки и аватары, выберите",
                    "«Медиа». Если зависает синхронизация",
                    "сохранений, выберите «Облако».",
                ],
                &["Выкл.", "Медиа", "Облако", "Все"],
                c.steam as usize,
                "adv-steam-",
            );
        }
        let ip = if c.any { 2 } else { usize::from(c.full) };
        let number = |n: usize| {
            if n > 999 {
                format!("{} {:03}", n / 1000, n % 1000)
            } else {
                n.to_string()
            }
        };
        let ip_label = match (ip, u.scene.ip_lines) {
            (1, Some(n)) => format!("по списку · {}", number(n)),
            _ => ["выключен", "по списку", "все IP"][ip].into(),
        };
        y = group(
            y,
            "ОБХОД ПО IP-АДРЕСАМ",
            &ip_label,
            &[
                "Для сайтов и игр, которых обход не узнаёт по",
                "названию. Обычно менять не нужно.",
            ],
            &["Нет", "По списку", "Все IP"],
            ip,
            "adv-ip-",
        );
        self.label(25., y, 301., "АДРЕСА", 11.5, TEXT, true);
        self.card(17., y + 22.7, card_w, 127.);
        self.line(32., y + 85.7, 297. - gutter);
        self.icon(31., y + 44., 21., "List");
        self.icon(31., y + 104., 21., "FileText");
        self.title(66., y + 38., 169. - gutter, "Список IP-адресов");
        self.sub(
            66.,
            y + 58.7,
            169. - gutter,
            if u.scene.ip_refresh {
                "Загружаю список…".into()
            } else if u.scene.ip_failure {
                "Сбой обновления · повторить".into()
            } else if u.scene.ip_check {
                "Загружаю сведения…".into()
            } else if let Some(n) = u.scene.ip_lines {
                format!("{} записей · {}", number(n), u.scene.ip_date)
            } else {
                "Файла нет. Нажмите «Обновить»".into()
            },
        );
        self.outline(
            243. - gutter,
            y + 42.7,
            86.,
            28.,
            if u.scene.ip_refresh {
                "Ждите…"
            } else {
                "Обновить"
            },
            "update-ip-list",
        );
        self.title(66., y + 97., 169. - gutter, "Файл hosts");
        self.sub(
            66.,
            y + 117.7,
            169. - gutter,
            if u.scene.hosts_busy {
                "Проверяю…"
            } else {
                &u.scene.hosts_status
            },
        );
        if u.scene.hosts_available {
            self.solid(243. - gutter, y + 101.7, 86., 28., "Обновить", "adv-hosts");
        } else {
            self.outline(
                243. - gutter,
                y + 101.7,
                86.,
                28.,
                if u.scene.hosts_busy && u.scene.hosts_requested {
                    "Ждите…"
                } else {
                    "Обновить"
                },
                "adv-hosts",
            );
        }
        y += 165.7;
        if !c.steam_presets.is_empty(){
            self.section(24.,y,"СЕТЕВЫЕ ПРОФИЛИ");
            self.card(17.,y+23.,card_w,96.);
            self.title(31.,y+34.,177.,format!("Сохранено · {}",c.steam_presets.len()));
            self.outline(219.-gutter,y+32.,110.,28.,"Сбросить…","adv-profiles");
            let info=if u.extra.boot==Some(true) {
                "Служба Windows использует общие настройки. Профили хранятся для запуска в приложении."
            } else {
                "Подбор для Steam и сайтов привязан к сети и выбранной стратегии."
            };
            self.body(31.,y+63.,card_w-28.,52.,info);
            y+=133.;
        }
        y
    }
    fn preferences_panel(&mut self, t: Tool) -> f32 {
        let u = self.ui;
        match t {
            Tool::Cities => {
                self.field_box(16., 14., 318., 42., "Найти город", "findsettings", true);
                self.outline(16., 68., 318., 31., "Москва по умолчанию", "resetpin");
                let mut y = 112.;
                for (i, (_, _, city)) in u
                    .scene
                    .cities
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.2.to_lowercase().contains(&u.search.to_lowercase()))
                {
                    self.icon(31., y + 11., 17., "MapPin");
                    self.title(61., y + 10., 251., city.to_owned());
                    self.hit(16., y, 318., 40., format!("city-{i}"));
                    y += 41.;
                    self.line(33., y, 282.)
                }
                y + 12.
            }
            Tool::Advanced => self.advanced_panel(),
            Tool::Versions => {
                if let Some(batch) = &u.scene.updates.batch {
                    return self.group_versions(batch);
                }
                if let Some((entry, preview)) = &u.scene.backups.preview {
                    return self.backup_diff(entry, preview);
                }
                let y = self.version_rows();
                let mut y = self.backup_rows(y);
                self.section(25., y, "ДРУГИЕ ВЕРСИИ");
                self.body(25., y + 24., 309., 93., u.scene.version_status.clone());
                y += 124.;
                if let Some(build) = &u.scene.previous {
                    self.outline(
                        17.,
                        y,
                        327.,
                        34.,
                        &format!("Откатиться на Rust {}", build.version()),
                        "previous-version",
                    );
                    y += 47.
                }
                self.outline(
                    17.,
                    y,
                    327.,
                    34.,
                    "Обновление Xray в настройках VPN",
                    "vpnprefs",
                );
                self.outline(
                    17.,
                    y + 44.,
                    327.,
                    34.,
                    "Открыть папку профиля",
                    "profile-folder",
                );
                y + 98.
            }
            Tool::Hosts => {
                self.section(24., 15., "СИСТЕМНЫЙ ФАЙЛ HOSTS");
                self.body(24.,42.,304.,75.,"Выберите моды и проверьте список. Записи других программ сохранятся. Для изменения потребуются права администратора.");
                self.outline(17., 127., 317., 34., "Открыть файлы модов", "files2");
                let mut y = 177.;
                for (i, name) in u.files.iter().enumerate() {
                    self.card(17., y, 317., 48.);
                    self.title(33., y + 13., 215., name.clone());
                    self.switch_for(275.,y+11.,44.,26.,u.scene.hosts.contains(name),&format!("host-file-{i}"),&format!("host-file/{name}"));
                    y += 55.;
                }
                if u.files.is_empty() {
                    self.sub(25., y + 5., 302., "Файлы hosts не добавлены");
                    y += 38.
                }
                self.outline(
                    17.,
                    y + 10.,
                    317.,
                    34.,
                    "Проверить и применить…",
                    "hosts-preview",
                );
                y + 62.
            }
            Tool::Support | Tool::Sbp => self.support_panel(t),
            Tool::About => {
                self.strong(24., 20., 307., "Nespamfix", 20., FG);
                self.body(24.,57.,298.,104.,"Основан на NetFix от rupleide. Проект Je1rei объединяет Zapret, TgWsProxy и VPN. В этой версии интерфейс и управление компонентами перенесены на Rust.");
                for (i, (name, action)) in [
                    ("Репозиторий Nespamfix", "web-fork"),
                    ("NetFix на GitHub", "web-original"),
                    ("Автор NetFix", "web-author"),
                    ("Канал NetFix", "web-community"),
                    ("Папка данных", "profile-folder"),
                ]
                .into_iter()
                .enumerate()
                {
                    self.outline(17., 170. + i as f32 * 44., 317., 34., name, action)
                }
                417.
            }
            _ => 0.,
        }
    }
}
