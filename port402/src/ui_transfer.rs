use crate::profile::transfer::{self, Bundle};
#[derive(Default)]
struct TransferPanel {
    visible: bool,
    importing: bool,
    busy: bool,
    message: String,
    bundle: Option<Bundle>,
}
enum TransferEvent {
    Ready(Result<Box<Bundle>, String>),
    Wrote(Result<String, String>),
    Applied(Result<(profile::Restored, String), String>),
}
impl Ui {
    fn transfer_received(&mut self, ev: TransferEvent) {
        self.scene.transfer.busy = false;
        let msg = match ev {
            TransferEvent::Ready(Ok(bundle)) => {
                self.scene.transfer.message.clear();
                self.scene.transfer.bundle = Some(*bundle);
                return;
            }
            TransferEvent::Ready(Err(e))
            | TransferEvent::Wrote(Err(e))
            | TransferEvent::Applied(Err(e)) => e,
            TransferEvent::Wrote(Ok(text)) => {
                self.scene.transfer.bundle = None;
                text
            }
            TransferEvent::Applied(Ok(((mut c, a), text))) => {
                self.scene.transfer.bundle = None;
                if c["followSystem"] == true {
                    c["light"] = self.conf["light"].clone();
                }
                self.accept_profile(c, a);
                self.load_history();
                text
            }
        };
        self.scene.transfer.message = msg.clone();
        self.log(msg)
    }
    fn begin_transfer(&mut self, path: Option<std::path::PathBuf>) {
        if self.scene.transfer.busy {
            return;
        }
        self.field = Field::None;
        self.scene.transfer = TransferPanel {
            visible: true,
            busy: true,
            importing: path.is_some(),
            message: if path.is_some() {
                "Проверяю архив…"
            } else {
                "Собираю данные…"
            }
            .into(),
            bundle: None,
        };
        let tx = self.tx.clone();
        let c = self.conf.clone();
        std::thread::spawn(move || {
            let result = if let Some(file) = path {
                Bundle::read(&file, c["zapretGeneration"] == 2)
            } else {
                Bundle::export(&c)
            };
            let _ = tx.send(Event::Extra(ExtraEvent::Transfer(TransferEvent::Ready(
                result.map(Box::new),
            ))));
        });
    }
    fn transfer_click(&mut self, k: &str, cx: &mut Context<Self>) {
        if self.scene.transfer.busy {
            return;
        }
        if k == "transfer-close" {
            self.scene.transfer = Default::default();
            self.flash = None;
            self.play(Sound::PanelClose);
            return;
        }
        if let Some(i) = k
            .strip_prefix("transfer-part-")
            .and_then(|v| v.parse::<usize>().ok())
        {
            if let Some(bundle) = &mut self.scene.transfer.bundle {
                bundle.toggle(i);
                self.scene.transfer.message.clear();
            }
            return;
        }
        if self.busy
            || self.refreshing
            || self.extra.working
            || self.tg_busy
            || self.scene.ip_refresh
            || self.scene.updates.stop.is_some()
        {
            self.log("Дождитесь завершения операции");
            return;
        }
        match k {
            "backup" => self.begin_transfer(None),
            "restore" => {
                let file = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Импортировать .netfix или результаты .json".into()),
                });
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(files))) = file.await
                        && let Some(file) = files.into_iter().next()
                    {
                        let _ = weak.update(cx, |v, cx| {
                            v.begin_transfer(Some(file));
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            "transfer-go" => {
                if self
                    .scene
                    .transfer
                    .bundle
                    .as_ref()
                    .is_none_or(|b| !b.selected.contains(&true))
                {
                    self.scene.transfer.message = "Выберите хотя бы один раздел".into();
                    return;
                }
                if self.scene.transfer.importing {
                    if !self.may_restore() {
                        self.scene.transfer.message =
                            "Сначала остановите компоненты клиента и снимите блокировку.".into();
                        return;
                    }
                    if self.read_only_settings || Plan::read_settings(&self.conf).is_err() {
                        self.scene.transfer.message =
                            "Сначала восстановите текущий профиль в разделе «Данные».".into();
                        return;
                    }
                    let Some(bundle) = self.scene.transfer.bundle.take() else {
                        return;
                    };
                    self.scene.transfer.busy = true;
                    self.scene.transfer.message =
                        "Делаю резервную копию и переношу выбранные данные…".into();
                    let tx = self.tx.clone();
                    let (c, a) = (self.conf.clone(), self.account.clone());
                    std::thread::spawn(move || {
                        let result = bundle.apply(&c, a);
                        let _ = tx.send(Event::Extra(ExtraEvent::Transfer(
                            TransferEvent::Applied(result),
                        )));
                    });
                } else {
                    let Some(bundle) = self.scene.transfer.bundle.as_ref() else {
                        return;
                    };
                    let name = format!(
                        "NetFix_{}.netfix",
                        bundle.date.trim_end_matches('Z').replace(['T', ':'], "-")
                    );
                    let file = cx.prompt_for_new_path(&store::root(), Some(&name));
                    cx.spawn(async move |weak, cx| {
                        if let Ok(Ok(Some(path))) = file.await {
                            let _ = weak.update(cx, |v, cx| {
                                let Some(bundle) = v.scene.transfer.bundle.take() else {
                                    return;
                                };
                                if bundle.importing {
                                    return;
                                }
                                v.scene.transfer.busy = true;
                                v.scene.transfer.message = "Записываю и проверяю архив…".into();
                                let tx = v.tx.clone();
                                std::thread::spawn(move || {
                                    let result = bundle.write(&path);
                                    let _ = tx.send(Event::Extra(ExtraEvent::Transfer(
                                        TransferEvent::Wrote(result),
                                    )));
                                });
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
            }
            _ => {}
        }
    }
}
impl Board<'_, '_, '_> {
    fn transfer_dialog(&mut self) {
        let t = &self.ui.scene.transfer;
        if !t.visible {
            return;
        }
        let x = (self.width - 500.) / 2.;
        let count = t.bundle.as_ref().map_or(0, |b| {
            (0..transfer::COUNT)
                .filter(|i| b.size(*i).is_some())
                .count()
        });
        let row = if count == 6 { 54. } else { 63. };
        let mut h = 221.;
        if let Some(b) = &t.bundle {
            h += count as f32 * row;
            if !b.note.is_empty() {
                h += 49.;
            }
        }
        if !t.message.is_empty() && t.bundle.is_some() {
            h += 45.;
        }
        let y = (self.height - h) / 2.;
        self.add(
            rect(0., 0., self.width, self.height)
                .bg(rgba(0x000000a6))
                .id("transfer-scrim")
                .occlude(),
        );
        self.surface(x, y, 500., h, 24., BG, 1., LINE);
        let title = if t.importing {
            "Импорт данных NetFix"
        } else {
            "Экспорт данных NetFix"
        };
        self.icon(
            x + 24.,
            y + 26.,
            24.,
            if t.importing { "Download" } else { "Upload" },
        );
        self.strong(x + 61., y + 23., 412., title, 20., FG);
        if let Some(b) = &t.bundle {
            if b.importing {
                let version = if b.version == "JSON" {
                    "Файл JSON".into()
                } else {
                    format!(
                        "NetFix v{} · {}",
                        b.version,
                        b.date.chars().take(10).collect::<String>()
                    )
                };
                self.title(x + 25., y + 61., 451., version);
                self.sub(
                    x + 25.,
                    y + 85.,
                    451.,
                    "Перед импортом сохранится зашифрованная копия профиля.",
                );
            } else {
                self.title(
                    x + 25.,
                    y + 61.,
                    450.,
                    "Выберите, что сохранить в файле .netfix",
                );
                self.sub(
                    x + 25.,
                    y + 85.,
                    454.,
                    "Ключи VPN, подписки и команды автозапуска остаются на ПК.",
                );
            }
            let mut top = y + 118.;
            let labels = if b.importing {
                [
                    "Оформление, звуки, компоненты и свои DNS",
                    "Выбор, результаты тестов и избранное для Zapret 1 и 2",
                    "Только новые моды. Одноимённые останутся",
                    "Домены, исключения, список IP и игровой фильтр",
                    "Заменит ключ и порт локального прокси",
                    "Файлы для переноса обратно в WPF",
                ]
            } else {
                [
                    "Оформление, звуки, компоненты и свои DNS",
                    "Выбор, результаты тестов и избранное для Zapret 1 и 2",
                    "Стратегии, списки доменов и hosts",
                    "Домены, исключения, список IP и игровой фильтр",
                    "Включает секретный ключ. Не передавайте архив другим",
                    "Импортированные уровни и файлы треков",
                ]
            };
            self.card(x + 20., top, 460., count as f32 * row);
            let mut index = 0;
            for (i, hint) in labels.iter().enumerate() {
                if let Some(n) = b.size(i) {
                    if index > 0 {
                        self.line(x + 36., top, 428.);
                    }
                    index += 1;
                    self.title(x + 36., top + (row - 43.) / 2., 273., transfer::LABELS[i]);
                    let size = if n >= 1024 * 1024 {
                        format!("{:.1} МБ", n as f64 / 1048576.)
                    } else {
                        format!("{} КБ", n.div_ceil(1024))
                    };
                    self.right(
                        x + 292.,
                        top + (row - 37.) / 2.,
                        104.,
                        size,
                        12.,
                        TEXT,
                        false,
                    );
                    self.label(
                        x + 36.,
                        top + (row + 5.) / 2.,
                        364.,
                        *hint,
                        12.,
                        if i == 4 { 0xd19a4f } else { TEXT },
                        false,
                    );
                    let key = format!("transfer-part-{i}");
                    self.hit_row(x + 21., top, 449., row, 380., key.clone());
                    self.toggle(x + 412., top + (row - 27.) / 2., b.selected[i], &key);
                    top += row;
                }
            }
            if !b.note.is_empty() {
                self.body(x + 27., top + 9., 451., 47., b.note.clone());
                top += 49.;
            }
            if !t.message.is_empty() {
                self.body(x + 27., top + 9., 451., 43., t.message.clone());
            }
            let action = if b.importing {
                "Импортировать"
            } else {
                "Экспортировать"
            };
            self.solid(x + 186., y + h - 61., 164., 36., action, "transfer-go");
        } else {
            self.body(x + 26., y + 69., 445., 82., t.message.clone());
        }
        if !t.busy {
            self.outline(
                x + 358.,
                y + h - 61.,
                117.,
                36.,
                if t.bundle.is_some() {
                    "Отмена"
                } else {
                    "Готово"
                },
                "transfer-close",
            );
        }
    }
}
