// An editing dialog retains a checked identity, never an index into a re-sorted list.
struct StrategyEdit {
    row: strategy_labels::Row,
    title: String,
}
impl AuxUi {
    fn available_strategy_actions(&self, u: &Ui) -> Result<(), String> {
        if u.scene.updates.stop.is_some()
            || u.scene.backups.busy
            || u.scene.transfer.visible
            || u.extra.working
            || u.extra.generation.search.is_some()
            || u.extra.generation.repair.is_some()
        {
            return Err("Дождитесь окончания операции с профилем или компонентами".into());
        }
        Ok(())
    }
    fn current_item(&self, u: &Ui, item: &share::Item, v2: bool) -> bool {
        (u.conf["zapretGeneration"] == 2) == v2
            && !strategy_labels::hidden(&u.conf, v2, &item.name)
            && share::Item::from_settings(&u.conf, &item.name).as_ref() == Some(item)
    }
    fn effective_filter(&self, u: &Ui, c: &Choice) -> usize {
        if self.picker.filter == 2 && !config_results::partial(&u.conf, c.v2, self.display_steam(c))
        {
            0
        } else {
            self.picker.filter
        }
    }
    fn mutate_row(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Value) -> Result<(), String>,
    ) -> bool {
        let Some(main) = self.owner.upgrade() else {
            return false;
        };
        let u = main.read(cx);
        if u.read_only_settings {
            self.status = "Настройки доступны только для чтения".into();
            return false;
        }
        if let Err(e) = self.available_strategy_actions(u) {
            self.status = e;
            return false;
        }
        let mut next = u.conf.clone();
        if let Err(e) = change(&mut next).and_then(|_| u.write_settings(&next)) {
            self.status = e;
            return false;
        }
        main.update(cx, |v, cx| {
            v.conf = next;
            cx.notify()
        });
        let u = main.read(cx);
        self.picker.filter = self.effective_filter(u, &Choice::from(&u.conf));
        true
    }
    fn edit_strategy_row(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let u = main.read(cx);
        let c = Choice::from(&u.conf);
        if action == "labels-back" {
            self.tab = if self.picker.edit.take().is_some_and(|e| e.row.is_mod()) {
                6
            } else {
                4
            };
            self.text.clear();
            self.editing = false;
            self.select_all = false;
            self.marked = None;
            return;
        }
        if action == "labels-all" && self.tab == 2 {
            if self.mutate_row(cx, |cfg| strategy_labels::show_all(cfg, c.v2)) {
                self.picker.filter = 0;
                self.offset = 0;
                self.status = "Штатные стратегии возвращены в список".into();
            }
            return;
        }
        if matches!(action, "labels-save" | "labels-reset" | "labels-confirm") {
            let Some(edit) = self.picker.edit.as_ref() else {
                return;
            };
            let row = edit.row.clone();
            let valid = if row.is_mod() {
                c.v2 == row.v2
                    && active_strategies(&u.conf, c.v2).contains(&row.name)
                    && mods::read(&store::root(), 0, &row.name).is_ok()
            } else {
                self.picker
                    .detail
                    .as_ref()
                    .is_some_and(|item| item.name == row.name && self.current_item(u, item, row.v2))
            };
            if !valid {
                self.status = "Список изменился. Вернитесь и выберите стратегию заново.".into();
                return;
            }
            if action == "labels-confirm" && self.tab == 8 && row.removable() {
                if self.mutate_row(cx, |cfg| row.hide(cfg)) {
                    self.picker.edit = None;
                    self.picker.detail = None;
                    self.picker.marked = None;
                    self.picker.deleting = false;
                    self.tab = 2;
                    self.offset = 0;
                    self.status = "Убрано из списка. Настройки запуска сохранены.".into();
                }
            } else if self.tab == 7 && action != "labels-confirm" {
                let label = if action == "labels-reset" || self.text.trim() == edit.title {
                    String::new()
                } else {
                    self.text.trim().to_owned()
                };
                if self.mutate_row(cx, |cfg| row.rename(cfg, &label)) {
                    self.edit_strategy_row("labels-back", cx);
                    self.status = if label.is_empty() {
                        "Возвращено исходное имя"
                    } else {
                        "Имя сохранено"
                    }
                    .into();
                }
            }
            return;
        }
        let (row, title) = if self.tab == 6 {
            let Some(index) = action
                .split_once(':')
                .and_then(|(_, i)| i.parse::<usize>().ok())
            else {
                return;
            };
            let Some(name) = Self::strategy_mod_rows(u, c.v2).get(index).cloned() else {
                return;
            };
            if mods::read(&store::root(), 0, &name).is_err() {
                self.status = "Файл мода недоступен".into();
                return;
            }
            (strategy_labels::Row::local(c.v2, &name), name)
        } else if self.tab == 4 {
            let Some(item) = &self.picker.detail else {
                return;
            };
            if !self.current_item(u, item, self.picker.detail_v2) {
                self.status = "Список изменился. Выберите строку заново.".into();
                return;
            }
            (strategy_labels::Row::item(c.v2, item), item.title())
        } else {
            return;
        };
        if action.starts_with("labels-star") {
            self.mutate_row(cx, |cfg| row.star(cfg));
            return;
        }
        if action == "labels-remove" && !row.removable() {
            return;
        }
        self.tab = if action == "labels-remove" { 8 } else { 7 };
        if self.tab == 7 {
            self.text = row.title(&u.conf, title.clone());
            self.editing = true;
            self.select_all = true;
        }
        self.picker.deleting = false;
        self.picker.edit = Some(StrategyEdit { row, title });
    }
    fn strategy_mod_rows(u: &Ui, v2: bool) -> Vec<String> {
        let mut names = active_strategies(&u.conf, v2);
        names.sort_by_key(|name| !strategy_labels::Row::local(v2, name).favorite(&u.conf));
        names
    }
}
impl Board<'_, '_, '_> {
    fn strategy_editor(&mut self, d: &AuxUi) {
        let Some(edit) = &d.picker.edit else {
            return;
        };
        let remove = d.tab == 8;
        let row = &edit.row;
        let title = if remove {
            "Удалить из списка?"
        } else {
            "Переименовать стратегию"
        };
        self.strong(33., 88., 566., title, 19., FG);
        self.sub(
            33.,
            124.,
            558.,
            format!("Zapret {}   ·   {}", if row.v2 { 2 } else { 1 }, edit.title),
        );
        if remove {
            self.card(25., 169., 590., 167.);
            self.title(
                42.,
                187.,
                554.,
                row.title(&self.ui.conf, edit.title.clone()),
            );
            self.body(42.,224.,550.,91.,"Строка, её имя, результат и отметка «Избранное» будут удалены из списка. Файлы и выбранная для запуска стратегия сохранятся. Вернуть строку можно кнопкой «Вернуть» в списке.");
            self.aux_button(
                335.,
                597.,
                167.,
                "Удалить из списка",
                "labels-confirm",
                true,
                true,
            );
        } else {
            self.aux_input(d, 32., 170., 576., 46., false);
            self.body(34.,238.,565.,64.,"Это имя будет видно только в программе. Исходный файл останется прежним. Очистите поле, чтобы вернуть исходное имя.");
            self.outline(25., 597., 166., 28., "Сбросить имя", "labels-reset");
            self.solid(378., 597., 123., 28., "Сохранить", "labels-save");
        }
        self.outline(510., 597., 104., 28., "Отмена", "labels-back");
    }
}

impl AuxUi {
    fn choose_checked(&mut self, item: share::Item, w: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.owner.upgrade() else {
            return;
        };
        let u = main.read(cx);
        if let Err(e) = self.available_strategy_actions(u) {
            self.status = e;
            return;
        }
        if u.read_only_settings {
            self.status = "Настройки доступны только для чтения".into();
            return;
        }
        let c = Choice::from(&u.conf);
        let mut next = u.conf.clone();
        if let Err(e) = item
            .assign(&mut next)
            .and_then(|_| strategy_labels::unhide(&mut next, c.v2, &item.name))
        {
            self.status = e;
            return;
        }
        let desired = Choice::from(&next);
        if let Some(active) = &u.extra.active
            && *active != desired
        {
            if u.pending_options().is_some() || u.scene.ip_refresh || u.scene.mods.lists_dirty {
                self.status =
                    "Сначала примените или отмените изменения в «Дополнительно» и списках.".into();
                return;
            }
            let Some(pid) = u.extra.active_pid.filter(|_| active.v2 == c.v2) else {
                self.status = "Обновите состояние Zapret".into();
                return;
            };
            let sent = main.update(cx, |v, cx| {
                v.zap_job(ZJob::RestartChecked(desired.clone(), Some(pid)));
                if v.extra.working {
                    v.extra.next_selection = Some((desired, item));
                }
                cx.notify();
                v.extra.working
            });
            if !sent {
                self.status = "Не удалось начать смену стратегии".into();
                return;
            }
        } else {
            if let Err(e) = u.write_settings(&next) {
                self.status = e;
                return;
            }
            main.update(cx, |v, cx| {
                v.conf = next;
                v.log("Стратегия сохранена");
                cx.notify()
            });
        }
        w.remove_window();
    }
}
impl Ui {
    fn save_applied_selection(
        &mut self,
        active: Option<&Choice>,
        result: &mut Result<String, String>,
    ) {
        let Some((wanted, item)) = self.extra.next_selection.take() else {
            return;
        };
        if result.is_err() {
            return;
        }
        if active != Some(&wanted) || (self.conf["zapretGeneration"] == 2) != wanted.v2 {
            *result = Err("Состояние Zapret изменилось. Сохранён прежний выбор.".into());
            return;
        }
        let mut next = self.conf.clone();
        let write = item
            .assign(&mut next)
            .and_then(|_| strategy_labels::unhide(&mut next, wanted.v2, &item.name))
            .and_then(|_| self.write_settings(&next));
        if write.is_ok() {
            self.conf = next;
        } else {
            *result=Err("Zapret запущен с новой стратегией, но выбор не сохранён. Проверьте права на профиль.".into());
        }
    }
}
