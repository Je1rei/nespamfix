use crate::{tg_compare as comparison, tg_profile as proxy_form};
#[derive(Default)]
struct TgDialog {
    form: Option<proxy_form::Draft>,
    presets: Vec<comparison::Preset>,
    version: String,
    active: Option<usize>,
    failure: String,
    page: usize,
    edit_key: Option<String>,
    confirmed: Option<String>,
    pending_close: bool,
    probe: Option<Arc<AtomicBool>>,
    checking: Option<usize>,
    scores: Vec<Option<comparison::Score>>,
    best: Option<usize>,
    when: String,
    measurement: Option<Instant>,
    progress: String,
    start: usize,
}
impl Drop for TgDialog {
    fn drop(&mut self) {
        if let Some(token) = &self.probe {
            token.store(true, Ordering::Release)
        }
    }
}
impl TgDialog {
    fn load(c: &Value) -> Self {
        let mut d = Self::default();
        d.version = updates::installed(Package::Tg).unwrap_or_else(|_| "не установлен".into());
        match proxy_form::Draft::open(c) {
            Ok(form) => {
                d.presets = comparison::presets(&form.data, None).unwrap_or_default();
                if c["tgManualRoutes"] == true || form.has_file() {
                    d.active = d.presets.iter().position(|p| p.active(&form.data));
                } else {
                    d.active = c["tgPreset"]
                        .as_u64()
                        .map(|n| n as usize)
                        .filter(|&n| n < d.presets.len());
                }
                let id = comparison::route_id(&form.data, &d.presets);
                let history = &c["tgComparison"];
                if history["id"] == id
                    && let Ok(scores) =
                        serde_json::from_value::<Vec<comparison::Score>>(history["rows"].clone())
                    && scores.len() == d.presets.len()
                {
                    d.best = comparison::winner(&scores);
                    d.when = history["time"].as_str().unwrap_or("").into();
                    d.scores = scores.into_iter().map(Some).collect();
                }
                d.form = Some(form);
            }
            Err(e) => d.failure = e,
        }
        d
    }
    fn hidden(&self) -> bool {
        self.edit_key.as_deref().is_some_and(proxy_form::sensitive)
    }
    fn dirty(&self) -> bool {
        self.form.as_ref().is_some_and(|f| f.dirty)
    }
    fn store_result(&self, u: &mut Ui) {
        if u.read_only_settings {
            return;
        }
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let Some(scores) = self.scores.iter().cloned().collect::<Option<Vec<_>>>() else {
            return;
        };
        u.conf["tgComparison"] = json!({"time":self.when,"id":comparison::route_id(&form.data,&self.presets),"rows":scores});
        u.save();
    }
    fn persist(
        &mut self,
        main: &Entity<Ui>,
        undo: bool,
        cx: &mut Context<AuxUi>,
    ) -> Result<(), String> {
        let u = main.read(cx);
        if u.read_only_settings {
            return Err("Настройки доступны только для чтения.".into());
        }
        if u.tg_busy
            || u.tg_owned
            || u.scene.updates.stop.is_some()
            || u.scene.backups.busy
            || u.scene.transfer.visible
        {
            return Err("Сначала остановите TgWsProxy и завершите операции с файлами.".into());
        }
        let form = self.form.as_mut().ok_or("Профиль недоступен")?;
        let next = form.save(&u.conf, undo, |v| u.write_settings(v))?;
        let old = self.presets.first().map(|p| &p.direct);
        let current = comparison::presets(
            &form.data,
            if self.edit_key.as_deref() == Some("dc_ip") {
                None
            } else {
                old
            },
        )
        .unwrap_or_default();
        self.active = current.iter().position(|p| p.active(&form.data));
        self.presets = current;
        self.start = 0;
        let id = comparison::route_id(&form.data, &self.presets);
        if next["tgComparison"]["id"] != id {
            self.scores.clear();
            self.best = None;
            self.when.clear();
        }
        main.update(cx, |v, cx| {
            v.conf = next;
            cx.notify();
        });
        Ok(())
    }
}
enum CompareEvent {
    Status(usize, Option<comparison::Score>),
    Complete(Result<Vec<comparison::Score>, String>),
}
impl AuxUi {
    fn compare_proxies(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(flag) = &self.tg.probe {
            flag.store(true, Ordering::Release);
            self.status = "Останавливаю проверку…".into();
            return Ok(());
        }
        let form = self.tg.form.as_ref().ok_or("Перечитайте настройки.")?;
        if form.dirty {
            return Err("Сохраните изменения перед проверкой.".into());
        }
        let plan = comparison::Plan::new(&form.data, self.tg.presets.clone())?;
        let token = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let flag = token.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let result = comparison::compare(plan, &flag, |i, r| {
                    if tx.send(CompareEvent::Status(i, r)).is_err() {
                        flag.store(true, Ordering::Release)
                    }
                });
                let _ = tx.send(CompareEvent::Complete(result));
            })
            .map_err(|_| "Не удалось начать проверку")?;
        self.tg.probe = Some(token);
        self.tg.scores = vec![None; self.tg.presets.len()];
        self.tg.best = None;
        self.tg.when.clear();
        cx.spawn(async move|weak,cx|{
   loop{
    cx.background_executor().timer(Duration::from_millis(100)).await;
    if !weak.update(cx,|v,cx|{
     let mut more=true;
     loop{
      match rx.try_recv(){
       Ok(CompareEvent::Status(i,score))=>{
        v.tg.checking=Some(i);
        if let Some(r)=score{if let Some(row)=v.tg.scores.get_mut(i){*row=Some(r)}}
       }
       Ok(CompareEvent::Complete(res))=>{
        let stopped=v.tg.probe.take().is_some_and(|t|t.load(Ordering::Acquire));
        v.tg.checking=None;more=false;
        if stopped{v.status="Проверка остановлена. Настройки не изменены.".into()}
        else{match res{
         Ok(scores)=>{
          v.tg.best=comparison::winner(&scores);v.tg.scores=scores.into_iter().map(Some).collect();v.tg.when=servers::stamp();
          if let Some(owner)=v.owner.upgrade(){owner.update(cx,|u,cx|{v.tg.store_result(u);cx.notify()});}
          v.status=if v.tg.best.is_none(){"Нет единственного лучшего результата. Настройки не изменены.".into()}else{"Сравнение завершено. Выберите подходящий вариант.".into()};
         },
         Err(e)=>v.status=e,
        }}
        break;
       }
       Err(mpsc::TryRecvError::Disconnected)=>{v.tg.probe=None;v.tg.checking=None;v.status="Проверка прервана".into();more=false;break}
       Err(mpsc::TryRecvError::Empty)=>break
      }
     }
     cx.notify();more
    }).unwrap_or(false){break}
   }
  }).detach();
        Ok(())
    }
    fn tg_settings_action(&mut self, k: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(main) = self.owner.upgrade() else {
            return Ok(());
        };
        let busy = main.read(cx).tg_owned || main.read(cx).tg_busy;
        let confirmation = self.tg.confirmed.take().as_deref() == Some(k);
        self.tg.pending_close = false;
        if k == "probe" {
            return self.compare_proxies(cx);
        }
        if let Some(token) = &self.tg.probe {
            if k == "stop-domains" {
                token.store(true, Ordering::Release);
                return Ok(());
            }
            return Err("Дождитесь окончания проверки или остановите её.".into());
        }
        if k == "tab0" || k == "tab1" {
            if self.tg.edit_key.is_some() {
                return Err("Подтвердите значение поля или нажмите «Отмена».".into());
            }
            self.tab = usize::from(k == "tab1");
            self.offset = 0;
            self.text.clear();
            return Ok(());
        }
        if k == "tg-read" {
            if self.tg.dirty() && !confirmation {
                self.tg.confirmed = Some(k.into());
                return Err("Есть несохранённые изменения. Нажмите ещё раз для сброса.".into());
            }
            self.tg = TgDialog::load(&main.read(cx).conf);
            self.text.clear();
            self.status = "Настройки прочитаны".into();
            return Ok(());
        }
        if k == "tg-update" {
            main.update(cx, |u, cx| {
                u.fetch_versions();
                cx.notify()
            });
            self.status.clear();
            return Ok(());
        }
        if !self.tg.failure.is_empty() {
            return Err(self.tg.failure.clone());
        }
        let form = self.tg.form.as_mut().ok_or("Нет профиля TgWsProxy")?;
        match k {
            "tg-prev" => self.tg.page = self.tg.page.saturating_sub(1),
            "tg-next" => {
                self.tg.page = (self.tg.page + 1).min(form.fields.len().saturating_sub(1) / 7)
            }
            "preset-prev" => self.tg.start = self.tg.start.saturating_sub(4),
            "preset-next" => {
                self.tg.start =
                    (self.tg.start + 4).min(self.tg.presets.len().saturating_sub(1) / 4 * 4)
            }
            "field-cancel" => {
                self.tg.edit_key = None;
                self.text.clear();
            }
            "secret-copy" if self.tg.edit_key.as_deref() == Some("secret") => {
                if self.text.len() != 32 || !self.text.bytes().all(|v| v.is_ascii_hexdigit()) {
                    return Err("Сначала создайте секрет".into());
                }
                cx.write_to_clipboard(ClipboardItem::new_string(self.text.clone()));
                self.status = "Секрет скопирован. Не передавайте его другим.".into()
            }
            "domain-probe" => {
                let key = self.tg.edit_key.as_deref().ok_or("Выберите поле")?;
                let list = proxy_form::parse_field(key, &form.data[key], &self.text)?;
                let names = serde_json::from_value(list).map_err(|_| "Проверьте домены")?;
                let worker = key == "cfproxy_worker_domain";
                let tls = form.data["no_secure"] != true;
                let token = Arc::new(AtomicBool::new(false));
                self.tg.probe = Some(token.clone());
                cx.spawn(async move |weak, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { comparison::test_domains(names, worker, tls, &token) })
                        .await;
                    let _ = weak.update(cx, |v, cx| {
                        v.tg.probe = None;
                        v.status = result.unwrap_or_else(|e| e);
                        cx.notify()
                    });
                })
                .detach();
            }
            _ if busy => return Err("Перед изменением настроек остановите TgWsProxy.".into()),
            "secret-new" if self.tg.edit_key.as_deref() == Some("secret") => {
                self.text = proxy_form::new_secret()?;
                self.status = "Новый секрет пока не сохранён.".into()
            }
            "field-ok" => {
                let key = self.tg.edit_key.as_ref().ok_or("Выберите поле")?;
                let val = proxy_form::parse_field(key, &form.data[key], &self.text)?;
                form.changed(key, val);
                self.tg.edit_key = None;
                self.text.clear();
                self.status = "Изменения не сохранены".into();
            }
            "tg-save" | "tg-undo" => {
                if k == "tg-save" && !form.dirty {
                    self.status = "Нет изменений".into();
                    return Ok(());
                }
                if !confirmation {
                    if k == "tg-undo" {
                        self.tg.confirmed = Some(k.into());
                        return Err(
                            "Вернуть состояние до последнего сохранения? Нажмите ещё раз.".into(),
                        );
                    }
                    if let Some(w) = form.warning() {
                        self.tg.confirmed = Some(k.into());
                        return Err(w.into());
                    }
                }
                self.tg.persist(&main, k == "tg-undo", cx)?;
                self.status = if k == "tg-undo" {
                    "Предыдущие настройки восстановлены"
                } else {
                    "Настройки сохранены. Изменения вступят в силу при запуске."
                }
                .into();
            }
            _ if k.starts_with("apply:") => {
                if form.dirty {
                    return Err("Сначала сохраните или сбросьте изменения.".into());
                }
                let i = k[6..].parse::<usize>().map_err(|_| "Нет варианта")?;
                let preset = self.tg.presets.get(i).ok_or("Нет варианта")?;
                comparison::allowed(&form.data)?;
                if !confirmation && let Some(w) = form.warning() {
                    self.tg.confirmed = Some(k.into());
                    return Err(w.into());
                }
                let old = form.data.clone();
                preset.apply(&mut form.data);
                form.dirty = true;
                if let Err(e) = self.tg.persist(&main, false, cx) {
                    if let Some(d) = &mut self.tg.form {
                        d.data = old;
                        d.dirty = false;
                    }
                    return Err(e);
                }
                self.tg.progress.clear();
                self.status = "Стратегия сохранена. Она применится при запуске прокси.".into()
            }
            _ if k.starts_with("field:") => {
                let i = k[6..].parse::<usize>().map_err(|_| "Выберите поле")?;
                let key = form.fields.get(i).ok_or("Выберите поле")?.clone();
                if proxy_form::boolean(&key) || form.data[&key].is_boolean() {
                    form.changed(&key, json!(form.data[&key] != true));
                    self.status = "Изменения не сохранены".into();
                } else {
                    self.text = proxy_form::shown(&form.data[&key], &key);
                    self.tg.edit_key = Some(key);
                    self.editing = true;
                    self.select_all = true;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Board<'_, '_, '_> {
    fn tg_fields(&mut self, d: &AuxUi) {
        let Some(f) = &d.tg.form else { return };
        let busy = self.ui.tg_busy || self.ui.tg_owned;
        if let Some(key) = &d.tg.edit_key {
            self.title(25., 118., 492., proxy_form::label(key).to_string());
            self.surface(23., 150., 506., 222., 16., CARD, 1., LINE);
            self.sub(38., 164., 469., key.clone());
            let hint = match key.as_str() {
                "secret" => {
                    "32 шестнадцатеричных символа. После смены добавьте прокси в Telegram заново."
                }
                "host" => {
                    "127.0.0.1 доступен только на этом компьютере. 0.0.0.0 открывает порт на всех интерфейсах. Можно указать частный IPv4-адрес этого ПК."
                }
                "port" => {
                    "Введите номер порта от 1 до 65535. После изменения обновите ссылку в Telegram."
                }
                "dc_ip" => {
                    "Укажите адреса в формате DC:IP через запятую. У каждого дата-центра должен быть только один адрес."
                }
                "cfproxy_worker_domain" | "cfproxy_user_domain" => {
                    "Введите домены через запятую, без протокола и пути."
                }
                "pool_size" => {
                    "Укажите размер пула WebSocket. Значение 0 отключает прямое подключение."
                }
                "appearance" => "Укажите тему, которую поддерживает установленный TgWsProxy.",
                "language" => "Язык интерфейса установленного TgWsProxy.",
                _ => {
                    "Значение будет записано после нажатия «Сохранить». Для объектов и списков используйте JSON."
                }
            };
            self.body(38., 192., 468., 64., hint);
            self.aux_input(d, 38., 258., 476., 40., busy);
            if key == "secret" {
                self.outline(38., 316., 116., 30., "Создать", "secret-new");
                self.outline(163., 316., 130., 30., "Копировать", "secret-copy");
            } else if matches!(
                key.as_str(),
                "cfproxy_worker_domain" | "cfproxy_user_domain"
            ) {
                if d.tg.probe.is_some() {
                    self.outline(38., 316., 145., 30., "Остановить", "stop-domains")
                } else {
                    self.outline(38., 316., 145., 30., "Проверить", "domain-probe")
                }
            }
            self.outline(282., 396., 114., 31., "Отмена", "field-cancel");
            self.solid(406., 396., 120., 31., "Готово", "field-ok");
            return;
        }
        self.title(
            23.,
            111.,
            260.,
            match d.tg.page {
                0 => "Подключение",
                1 => "Домены и соединения",
                2 => "Журнал и приложение",
                _ => "Другие параметры",
            },
        );
        self.outline(388., 106., 140., 28., "Перечитать", "tg-read");
        let first = d.tg.page * 7;
        for (i, key) in f.fields.iter().enumerate().skip(first).take(7) {
            let y = 146. + (i - first) as f32 * 49.;
            let raw = &f.data[key];
            self.surface(23., y, 506., 44., 13., CARD, 1., LINE);
            if raw.is_boolean() || proxy_form::boolean(key) {
                self.label(
                    38.,
                    y + 13.,
                    398.,
                    proxy_form::label(key).to_string(),
                    13.,
                    FG,
                    true,
                );
                self.switch_for(
                    474.,
                    y + 12.,
                    38.,
                    21.,
                    raw == true,
                    &format!("field:{i}"),
                    &format!("tg-field:{key}"),
                );
                self.hit_row(23., y, 506., 44., 435., format!("field:{i}"));
            } else {
                self.label(
                    38.,
                    y + 13.,
                    205.,
                    proxy_form::label(key).to_string(),
                    13.,
                    FG,
                    true,
                );
                let value = if raw.is_null() {
                    "По умолчанию".into()
                } else if proxy_form::sensitive(key) {
                    "••••••••".into()
                } else {
                    let txt = proxy_form::shown(raw, key);
                    if txt.is_empty() {
                        "Не задано".into()
                    } else if txt.chars().count() > 31 {
                        format!("{}…", txt.chars().take(28).collect::<String>())
                    } else {
                        txt
                    }
                };
                self.right(244., y + 13., 243., value, 12., TEXT, false);
                self.icon(497., y + 14., 14., "ChevronRight");
                self.hit(23., y, 506., 44., format!("field:{i}"));
            }
        }
        self.aux_button(23., 494., 78., "Назад", "tg-prev", first != 0, false);
        self.aux_button(
            109.,
            494.,
            84.,
            "Дальше",
            "tg-next",
            first + 7 < f.fields.len(),
            false,
        );
        self.sub(
            208.,
            499.,
            66.,
            format!("{} / {}", d.tg.page + 1, f.fields.len().div_ceil(7)),
        );
        self.aux_button(
            290.,
            494.,
            115.,
            if d.tg.confirmed.as_deref() == Some("tg-undo") {
                "Подтвердить"
            } else {
                "Вернуть"
            },
            "tg-undo",
            !busy && f.can_undo(),
            false,
        );
        if f.dirty && !busy {
            self.solid(
                413.,
                494.,
                116.,
                28.,
                if d.tg.confirmed.as_deref() == Some("tg-save") {
                    "Подтвердить"
                } else {
                    "Сохранить"
                },
                "tg-save",
            )
        } else {
            self.aux_button(413., 494., 116., "Сохранить", "tg-save", false, false)
        }
        self.outline(23., 538., 229., 30., "Скопировать ссылку прокси", "copy");
        self.outline(262., 538., 267., 30., "Проверить обновления", "tg-update");
        let updates = &self.ui.scene.updates;
        let row = &updates.data[Package::Tg as usize];
        let info = if busy {
            "Перед изменением настроек остановите TgWsProxy.".into()
        } else if updates.checking {
            "Проверяю обновления…".into()
        } else if updates.checked && row.error.is_some() {
            "Не удалось проверить версию. Повторите позже.".into()
        } else if updates.checked && row.available() {
            format!(
                "Доступна версия {}. Установите её в разделе «Сервисы → Проверить обновления».",
                row.latest.as_ref().unwrap().version
            )
        } else if updates.checked {
            "Установлена последняя версия TgWsProxy.".into()
        } else {
            "Изменения вступят в силу при следующем запуске прокси.".into()
        };
        self.body(23., 583., 506., 43., info);
    }
    fn tg_presets(&mut self, d: &AuxUi) {
        let t = &d.tg;
        let info = if let Some(i) = t.checking {
            format!("Проверяю вариант {} из {}…", i + 1, t.presets.len())
        } else if !t.when.is_empty() {
            format!("Проверено · {}", t.when)
        } else {
            "Проверка подключения".into()
        };
        self.label(23., 115., 370., info, 12.4, TEXT, false);
        self.solid(
            404.,
            111.,
            115.,
            27.,
            if t.probe.is_some() {
                "Остановить"
            } else {
                "Проверить все"
            },
            "probe",
        );
        for (i, p) in t.presets.iter().enumerate().skip(t.start).take(4) {
            let top = 148. + (i - t.start) as f32 * 64.;
            let active = t.active == Some(i);
            let best = t.best == Some(i);
            self.surface(
                23.,
                top,
                496.,
                54.,
                16.,
                CARD,
                1.,
                if active { GREEN } else { LINE },
            );
            let score = t.scores.get(i).and_then(Option::as_ref);
            self.label(
                38.,
                top + if score.is_some() { 6. } else { 17.5 },
                353.,
                p.title.clone(),
                14.,
                FG,
                true,
            );
            if let Some(s) = score {
                let status = if s.ok == 0 {
                    format!("0 / {} · нет соединения", s.total)
                } else {
                    format!(
                        "{} / {} · {} мс{}",
                        s.ok,
                        s.total,
                        s.ms,
                        if best {
                            " · лучший результат"
                        } else {
                            ""
                        }
                    )
                };
                self.label(
                    38.,
                    top + 28.,
                    349.,
                    status,
                    12.,
                    if best { GREEN } else { TEXT },
                    false,
                );
            }
            self.outline(
                409.,
                top + 13.,
                95.,
                28.,
                if active {
                    "Выбрано"
                } else {
                    "Применить"
                },
                &format!("apply:{i}"),
            );
        }
        if t.presets.len() > 4 {
            self.aux_button(23., 565., 85., "Назад", "preset-prev", t.start > 0, false);
            self.aux_button(
                118.,
                565.,
                85.,
                "Дальше",
                "preset-next",
                t.start + 4 < t.presets.len(),
                false,
            );
        }
        if t.form.as_ref().is_some_and(|f| f.can_undo()) {
            self.outline(
                316.,
                565.,
                204.,
                28.,
                if t.confirmed.as_deref() == Some("tg-undo") {
                    "Подтвердить возврат"
                } else {
                    "Вернуть как было"
                },
                "tg-undo",
            )
        }
        if !t.scores.is_empty() {
            self.sub(
                23.,
                606.,
                500.,
                "По две попытки WebSocket на каждый DC. Проверка не меняет прокси.",
            );
        }
    }
}
