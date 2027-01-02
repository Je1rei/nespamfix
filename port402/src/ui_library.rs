const MOD_TITLES: [&str; 3] = [".bat-стратегии", "Списки доменов", "Hosts-файлы"];
const MOD_GROUPS: [&str; 3] = ["СТРАТЕГИИ", "СПИСКИ ДОМЕНОВ", "HOSTS-ФАЙЛЫ"];
const MOD_HINTS: [&str; 3] = [
    "Включённая стратегия появляется в списке «Стратегия» в «Сервисах». Применить её можно в разделе Zapret.",
    "Укажите домены по одному на строку. Списки можно подключить к Zapret или добавить в исключения.",
    "Записи добавляются в hosts только после проверки и подтверждения в разделе управления hosts.",
];
impl Ui {
    fn new_mod(&mut self) {
        let standalone = self.page == Page::Editor;
        self.reload_library();
        self.scene.details.from_library = self.page == Page::AllMods;
        self.content.clear();
        self.name.clear();
        self.scene.editor = Default::default();
        self.scene.editor.standalone = standalone;
        self.go(Page::Editor);
        self.field = Field::File
    }
    fn finish_editor(&mut self) {
        let standalone = self.scene.editor.standalone;
        self.scene.editor = Default::default();
        self.name.clear();
        self.content.clear();
        if standalone {
            self.go(Page::Mods)
        } else if self.scene.details.from_library {
            self.open_library()
        } else {
            self.pick(self.kind)
        }
    }
    fn save_mod(&mut self) {
        if self.scene.editor.empty || !self.editor_dirty() {
            return;
        }
        let original = self
            .scene
            .editor
            .original
            .as_ref()
            .filter(|(name, _)| name.eq_ignore_ascii_case(&self.name));
        let root = store::root();
        let result = if let Some((name, prior)) = original {
            if mods::read(&root, self.kind, name).as_ref() != Ok(prior) {
                self.log("Файл на диске изменился. Укажите другое имя для сохранения копии.");
                return;
            }
            mods::save(&root, self.kind, name, &self.content)
        } else {
            mods::create(&root, self.kind, &self.name, &self.content)
        };
        match result {
            Ok(_) => {
                if self.kind == 1 && self.mod_active(1, &self.name) && self.extra.active.is_some() {
                    self.scene.mods.lists_dirty = true;
                }
                if self.scene.editor.standalone {
                    self.scene.editor.original = Some((self.name.clone(), self.content.clone()));
                    self.reload_library();
                } else {
                    self.finish_editor();
                }
                self.log("Файл сохранён")
            }
            Err(e) => self.log(e),
        }
    }
}
impl Board<'_, '_, '_> {
    fn files_page(&mut self) {
        let u = self.ui;
        let all = u.page == Page::AllMods;
        let w = self.width - 64.;
        let k = u.kind;
        self.heading(if all {
            "Все моды"
        } else {
            MOD_TITLES[k]
        });
        self.outline(
            self.width - 189.,
            71.,
            74.,
            28.,
            "Создать",
            if all { "choose-kind-new" } else { "newfile" },
        );
        self.outline(
            self.width - 107.,
            71.,
            75.,
            28.,
            "Импорт",
            if all {
                "choose-kind-import"
            } else {
                "importmod"
            },
        );
        let y = if all { 237. } else { 221. };
        if all {
            let items = [
                ("Все", u.scene.details.library.len(), 58., "mod-tab-0"),
                ("Стратегии", u.counts[0], 97., "mod-tab-1"),
                ("Списки", u.counts[1], 81., "mod-tab-2"),
                ("Hosts", u.counts[2], 70., "mod-tab-3"),
            ].map(|(t, n, width, key)| {
                (width + (n.to_string().len() - 1) as f32 * 8., format!("{t} {n}"), key)
            });
            self.pill_choices("mod-library", 32., 132., 28., 8., &items, u.scene.selected_mod);
            self.field_box(
                32.,
                170.,
                w,
                44.,
                "Поиск по названию, автору или описанию",
                "search-mod",
                true,
            );
        } else {
            let n = u.files.iter().filter(|name| u.mod_active(k, name)).count();
            let only = n > 0 && u.scene.mods.active_only;
            let name = format!("Все {}", u.files.len());
            let count_width = 70. + (u.files.len().to_string().len().saturating_sub(3) as f32) * 8.;
            let items = [
                (count_width, name, "pack-show-all"),
                (139. + count_width - 70., format!("Включённые {n}"), "pack-only-active"),
            ];
            self.pill_choices("pack-filter", 33., 133., 26., 8., &items[..1 + usize::from(n > 0)], only as usize);
            if k == 1 && u.changed_lists() {
                self.label(
                    40.,
                    179.,
                    w - 224.,
                    "Списки изменены. Перезапустите Zapret, чтобы они заработали.",
                    12.5,
                    TEXT,
                    false,
                );
                self.outline(
                    w - 166.,
                    172.,
                    197.,
                    32.,
                    "Перезапустить Zapret",
                    "pack-restart",
                )
            } else {
                self.label(40., 179., w - 16., MOD_HINTS[k], 12.5, TEXT, false);
            }
        }
        let parent = self.clip_start();
        self.section(8., 0., if all { "МОДЫ" } else { MOD_GROUPS[k] });
        let mut top = 21.;
        let filter = u.search.trim().to_lowercase();
        let mut row = |b: &mut Self, i: usize, kind: usize, name: &str, description: &str| {
            let enabled = u.mod_active(kind, name);
            let col = [BLUE, 0x818cf8, 0x2dd4bf][kind];
            b.tile(0., top, w - 10., 64., col, 0.07);
            b.glyph(
                19.,
                top + 22.,
                20.,
                u.scene
                    .details
                    .icons
                    .get(&(kind, name.to_owned()))
                    .copied()
                    .unwrap_or(["Layers", "List", "FileText"][kind]),
                col,
                1.,
            );
            b.title(53., top + 10., w - 277., name.to_owned());
            b.sub(
                53.,
                top + 32.,
                w - 277.,
                if description.is_empty() {
                    MOD_TITLES[kind]
                } else {
                    description
                }
                .to_owned(),
            );
            let toggle = if all {
                format!("pack-lib-{i}")
            } else {
                format!("pack-item-{i}")
            };
            b.switch_for(
                w - 208.,
                top + 19.,
                44.,
                26.,
                enabled,
                &toggle,
                &format!("mod-{all}/{kind}/{name}"),
            );
            b.hit(
                1.,
                top,
                w - 237.,
                64.,
                if all {
                    format!("lib-{i}")
                } else {
                    format!("file{i}")
                },
            );
            let menu = if all {
                format!("menu-lib-{i}")
            } else {
                format!("menu-item-{i}")
            };
            b.outline(w - 137., top + 18., 109., 28., "Управление", &menu);
            top += 71.;
        };
        if all {
            for (i, (kind, name, desc)) in u.scene.details.library.iter().enumerate() {
                if u.scene.selected_mod != 0 && u.scene.selected_mod != kind + 1 {
                    continue;
                }
                if !name.to_lowercase().contains(&filter) && !desc.to_lowercase().contains(&filter)
                {
                    continue;
                }
                row(self, i, *kind, name, desc)
            }
        } else {
            let only = u.scene.mods.active_only && u.files.iter().any(|name| u.mod_active(k, name));
            for (i, (kind, name, desc)) in u
                .scene
                .details
                .library
                .iter()
                .filter(|(kind, _, _)| *kind == k)
                .enumerate()
            {
                if only && !u.mod_active(*kind, name) {
                    continue;
                }
                row(self, i, *kind, name, desc)
            }
        }
        if top < 22. {
            self.tile(
                0.,
                top,
                w,
                52.,
                if all {
                    FG
                } else {
                    [BLUE, 0x818cf8, 0x2dd4bf][k]
                },
                0.064,
            );
            self.label(
                19.,
                top + 17.,
                w - 40.,
                if all && !filter.is_empty() {
                    "Ничего не найдено"
                } else {
                    "Модов пока нет. Нажмите «Создать» или «Импорт» сверху."
                },
                12.5,
                TEXT,
                false,
            );
            top += 66.
        }
        if !all {
            if k == 2 {
                self.section(8., top + 6., "ФАЙЛ HOSTS");
                top += 32.;
                self.card(0., top, w - 10., 181.);
                self.link_row(
                    0.,
                    top,
                    w - 10.,
                    60.,
                    "FileText",
                    "Показать файл hosts",
                    "Открыть папку с системным файлом в проводнике",
                    "pack-hosts-open",
                );
                self.line(14., top + 60., w - 39.);
                self.link_row(
                    0.,
                    top + 60.,
                    w - 10.,
                    60.,
                    "RotateCcw",
                    "Пересоздать файл hosts",
                    "Выключить моды и заменить записи выбранным шаблоном",
                    "pack-hosts-options",
                );
                self.line(14., top + 120., w - 39.);
                self.link_row(
                    0.,
                    top + 120.,
                    w - 10.,
                    60.,
                    "BookOpen",
                    "Как работает hosts",
                    "Проверить настройки и очистить кеш DNS",
                    "pack-hosts-help",
                );
                top += 198.;
            }
            self.tile(0., top, w, 66., BLUE, 0.071);
            self.link_row(
                0.,
                top,
                w,
                66.,
                "TelegramLogoIcon",
                if k == 0 {
                    "Ещё стратегии - в Telegram-канале NetFix"
                } else {
                    "Ещё моды - в Telegram-канале NetFix"
                },
                "В комментариях пользователи делятся модами",
                "web-community",
            );
            top += 78.
        }
        self.clip_end(
            parent,
            32.,
            y,
            w + 5.,
            self.height - 36. - y,
            top,
            "mod-list",
        );
        if let Some(action @ ("choose-kind-new" | "choose-kind-import")) =
            u.scene.dropdown.as_deref()
        {
            let x = self.width - 259.;
            let import = action.ends_with("import");
            self.hit(0., 54., self.width, self.height - 86., "dismiss");
            self.surface(x, 107., 227., 151., 16., CARD, 1., LINE);
            for (i, t) in MOD_TITLES.iter().enumerate() {
                let y = 112. + i as f32 * 47.;
                self.icon(x + 17., y + 15., 17., ["Layers", "List", "FileText"][i]);
                self.title(x + 47., y + 14., 164., *t);
                self.hit(
                    x + 5.,
                    y,
                    217.,
                    46.,
                    format!("mod-{}-{i}", if import { "import" } else { "new" }),
                )
            }
        }
    }
}
