// The preview holds resolved items and SHA-256 values, never local file paths.
impl AuxUi {
    fn exchange_selection(&self) -> Vec<share::Item> {
        self.imported
            .iter()
            .zip(&self.picker.checked)
            .filter(|(_, selected)| **selected)
            .map(|(item, _)| item.clone())
            .collect()
    }
    fn begin_exchange(&mut self, items: Vec<share::Item>, v2: bool, chosen: Option<&str>) {
        self.picker.return_tab = self.tab;
        self.picker.exporting = chosen.is_some();
        self.picker.checked = items
            .iter()
            .map(|item| chosen.is_none_or(|n| n == item.name))
            .collect();
        self.offset = items
            .iter()
            .position(|v| Some(v.name.as_str()) == chosen)
            .map(|i| (i / 10) * 10)
            .unwrap_or_default();
        self.imported = items;
        self.import_v2 = v2;
        self.tab = 5;
        self.status.clear();
    }
    fn close_exchange(&mut self) {
        self.tab = self.picker.return_tab;
        self.picker.checked.clear();
        self.imported.clear();
        self.offset = 0;
        self.status.clear()
    }
    fn exchange_action(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            w.remove_window();
            return;
        };
        let u = main.read(cx);
        let c = Choice::from(&u.conf);
        if action == "exchange-close" {
            self.close_exchange();
            return;
        }
        if c.v2 != self.import_v2 {
            self.status = "Поколение Zapret изменилось. Откройте список заново.".into();
            return;
        }
        let chosen = self.exchange_selection();
        match action {
            "exchange-all" => {
                let value = !self.picker.checked.iter().all(|v| *v);
                self.picker.checked.fill(value);
            }
            k if k.starts_with("exchange-mark:") => {
                if let Some(value) = k[14..]
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.picker.checked.get_mut(i))
                {
                    *value = !*value
                }
            }
            "exchange-save" if self.picker.exporting => {
                let bytes = match share::encode_many(c.v2, &chosen) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        self.status = e;
                        return;
                    }
                };
                let name = if chosen.len() == 1 {
                    format!("{}.nespam", chosen[0].name)
                } else {
                    "Nespamfix.nespam".to_string()
                };
                let dialog = cx.prompt_for_new_path(&store::root(), Some(&name));
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(path))) = dialog.await {
                        let res = share::save(&path, &bytes);
                        let _ = weak.update(cx, |v, cx| {
                            v.status = res.err().unwrap_or_else(|| {
                                format!("Сохранено в .nespam · {}", chosen.len())
                            });
                            cx.notify()
                        });
                    }
                })
                .detach()
            }
            "exchange-pick" if !self.picker.exporting && chosen.len() == 1 => {
                self.choose_checked(chosen[0].clone(), w, cx);
            }
            "exchange-add" if !self.picker.exporting && !chosen.is_empty() => {
                let mut next = u.conf.clone();
                for item in &chosen {
                    if let Err(e) = item
                        .add(&mut next, c.v2)
                        .and_then(|_| strategy_labels::unhide(&mut next, c.v2, &item.name))
                    {
                        self.status = e;
                        return;
                    }
                    let row = strategy_labels::Row::item(c.v2, item);
                    if !row.favorite(&next)
                        && let Err(e) = row.star(&mut next)
                    {
                        self.status = e;
                        return;
                    }
                }
                if u.read_only_settings || u.write_settings(&next).is_err() {
                    self.status = "Не удалось сохранить список".into();
                    return;
                }
                main.update(cx, |v, cx| {
                    v.conf = next;
                    cx.notify()
                });
                self.status = format!("Добавлено в избранное · {}", chosen.len())
            }
            _ => (),
        }
    }
}
impl Board<'_, '_, '_> {
    fn exchange_dialog(&mut self, d: &AuxUi) {
        let export = d.picker.exporting;
        let count = d.picker.checked.iter().filter(|x| **x).count();
        let n = d.imported.len();
        let first = d.offset.min(n.saturating_sub(1));
        self.title(
            25.,
            70.,
            209.,
            if export {
                "Экспорт стратегий"
            } else {
                "Стратегии из файла"
            },
        );
        self.aux_button(
            237.,
            66.,
            120.,
            if count == n {
                "Снять все"
            } else {
                "Выбрать все"
            },
            "exchange-all",
            true,
            false,
        );
        self.right(
            364.,
            72.,
            248.,
            format!(
                "Выбрано {count} из {n} · {}–{}",
                first + 1,
                (first + 10).min(n)
            ),
            12.,
            TEXT,
            false,
        );
        for (i, item) in d.imported.iter().enumerate().skip(first).take(10) {
            let y = 104. + (i - first) as f32 * 44.;
            let on = d.picker.checked.get(i).copied().unwrap_or(false);
            self.surface(
                25.,
                y,
                590.,
                39.,
                13.,
                CARD,
                1.,
                if on { 0x4b566c } else { LINE },
            );
            self.surface(
                38.,
                y + 10.,
                18.,
                18.,
                5.,
                if on { BLUE } else { CARD },
                1.,
                if on { BLUE } else { TEXT },
            );
            if on {
                self.center(38., y + 8., 18., "✓", 14., 0xffffff, FontWeight::BOLD)
            }
            self.label(
                67.,
                y + 11.,
                270.,
                mod_one_line(&item.title(), 34),
                12.8,
                FG,
                true,
            );
            let mode = ["Без фильтра", "TCP", "UDP", "TCP и UDP"][item.games as usize];
            let value = if d.import_v2 {
                format!(
                    "{mode} · Steam {}",
                    ["выкл.", "медиа", "облако", "все"][item.steam as usize]
                )
            } else {
                mode.into()
            };
            self.right(333., y + 11., 266., value, 12., TEXT, false);
            self.hit(25., y, 590., 39., format!("exchange-mark:{i}"))
        }
        if d.status.is_empty() {
            let text = if export {
                "В .nespam войдут выбранные стратегии и их настройки."
            } else if count == 1 {
                "Выбор сохранит игровой фильтр и режим Steam выбранной стратегии."
            } else {
                "Для применения оставьте одну стратегию. Тест проверит все отмеченные."
            };
            self.sub(26., 552., 583., text)
        }
        // Match the drawer arrows. Text glyphs here were only a few
        // physical pixels wide and had different side bearings.
        for (x, icon, key, enabled) in [
            (24., "ChevronLeft", "prev", first > 0),
            (70., "ChevronRight", "next", first + 10 < n),
        ] {
            let face = Face::new(x, 597., 41., 28.);
            if enabled {
                self.icon_button(face, face, icon, 18., FG, 1., key);
            } else {
                self.glass_control(face.x, face.y, face.w, face.h, false, 0.52);
                self.face_glyph(face, 18., icon, GRAY, 0.73);
            }
        }
        if export {
            self.aux_button(334., 597., 143., "Отмена", "exchange-close", true, false);
            self.aux_button(
                485.,
                597.,
                130.,
                "Сохранить",
                "exchange-save",
                (1..=64).contains(&count),
                false,
            )
        } else {
            self.aux_button(119., 597., 86., "Отмена", "exchange-close", true, false);
            self.aux_button(
                211.,
                597.,
                102.,
                "В список",
                "exchange-add",
                count > 0,
                false,
            );
            self.aux_button(
                319.,
                597.,
                99.,
                "Параметры",
                "dry-selected",
                count > 0,
                false,
            );
            self.aux_button(424., 597., 82., "Тест", "test-selected", count > 0, false);
            self.aux_button(
                512.,
                597.,
                104.,
                "Выбрать",
                "exchange-pick",
                count == 1,
                false,
            )
        }
    }
}
