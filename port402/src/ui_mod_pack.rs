use crate::mods::package as modpkg;

#[derive(Default)]
struct ModDialog {
    visible: bool,
    kind: usize,
    fields: [String; 5],
    icon: usize,
    selected: Option<modpkg::File>,
    preview: Option<modpkg::Preview>,
    installed: bool,
    error: String,
}
impl Ui {
    fn mod_focus(&mut self, field: Field) {
        self.marked = None;
        self.select_all = matches!(field, Field::Mod(1 | 2)) && field != self.field;
        self.field = field;
    }
    fn create_form(&mut self) {
        self.scene.dropdown = None;
        self.scene.mod_dialog = ModDialog {
            visible: true,
            kind: self.kind,
            ..Default::default()
        };
        let author = std::env::var("USERNAME").unwrap_or_default();
        self.scene.mod_dialog.fields[1] = author.chars().take(10).collect();
        self.scene.mod_dialog.fields[2] = "v1.0".into();
        self.mod_focus(Field::Mod(0));
    }
    fn preview_mod(&mut self, file: &std::path::Path) {
        match modpkg::Preview::read(self.kind, file, false) {
            Ok(preview) => {
                let installed = mods::list(&store::root(), preview.id)
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&preview.name));
                self.scene.dropdown = None;
                self.scene.mod_dialog = ModDialog {
                    visible: true,
                    kind: preview.id,
                    preview: Some(preview),
                    installed,
                    ..Default::default()
                };
                self.mod_focus(Field::None);
            }
            Err(e) => self.log(e),
        }
    }
    fn mod_file(&mut self, cx: &mut Context<Self>) {
        let kind = self.scene.mod_dialog.kind;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                if kind == 0 {
                    "Выбрать стратегию"
                } else {
                    "Выбрать список"
                }
                .into(),
            ),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(files))) = dialog.await
                && let Some(path) = files.first()
            {
                let _ = weak.update(cx, |v, cx| {
                    let d = &mut v.scene.mod_dialog;
                    if d.visible && d.kind == kind && d.preview.is_none() {
                        match modpkg::File::select(kind, path) {
                            Ok(file) => {
                                d.error.clear();
                                d.selected = Some(file)
                            }
                            Err(e) => d.error = e,
                        }
                        cx.notify()
                    }
                });
            }
        })
        .detach()
    }
    fn mod_pack_action(&mut self, k: &str, cx: &mut Context<Self>) {
        let d = &mut self.scene.mod_dialog;
        match k {
            "mp-cancel" => {
                *d = Default::default();
                self.mod_focus(Field::None);
            }
            "mp-save" => {
                let kind = d.kind;
                let result = if let Some(preview) = &d.preview {
                    if d.installed {
                        return;
                    }
                    preview.copy_to(&store::root()).map(|_| "Мод импортирован")
                } else {
                    modpkg::make(&store::root(), kind, &d.fields, d.icon, d.selected.as_ref())
                        .map(|_| "Мод создан")
                };
                match result {
                    Ok(s) => {
                        *d = Default::default();
                        self.mod_focus(Field::None);
                        if self.page == Page::AllMods {
                            self.reload_library()
                        } else {
                            self.pick(kind)
                        }
                        self.log(s)
                    }
                    Err(e) => d.error = e,
                }
            }
            "mp-file" if d.preview.is_none() => {
                self.mod_focus(Field::None);
                self.mod_file(cx)
            }
            s if s.starts_with("mp-icon-") && d.preview.is_none() => {
                if let Ok(index @ 0..=19) = s[8..].parse() {
                    d.icon = index
                }
            }
            s if s.starts_with("mp-field-") && d.preview.is_none() => {
                if let Ok(index @ 0..=4) = s[9..].parse() {
                    self.mod_focus(Field::Mod(index))
                }
            }
            _ => (),
        }
    }
    fn mod_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = &e.keystroke;
        if key.key == "escape" {
            self.mod_pack_action("mp-cancel", cx);
            return true;
        }
        let d = &self.scene.mod_dialog;
        if d.preview.is_some() {
            return true;
        }
        let n = if d.kind == 0 { 4 } else { 5 };
        if key.key == "tab" || key.key == "enter" {
            if key.key == "enter" && matches!(self.field, Field::Mod(4) | Field::Mod(3)) {
                self.insert_text(None, "\n", false)
            } else {
                let next = match self.field {
                    Field::Mod(i) if key.modifiers.shift => (i + n - 1) % n,
                    Field::Mod(i) => (i + 1) % n,
                    _ => 0,
                };
                self.mod_focus(Field::Mod(next))
            }
            return true;
        }
        let Field::Mod(i) = self.field else {
            return true;
        };
        if key.key == "backspace" && i == 2 {
            let value = &mut self.scene.mod_dialog.fields[i];
            if self.select_all {
                value.clear()
            } else {
                value.pop();
                *value = modpkg::version(value)
            }
            self.select_all = false;
            self.marked = None;
            return true;
        }
        false
    }
}
fn mod_lines(n: usize) -> String {
    let noun = match (n % 100, n % 10) {
        (11..=14, _) => "строк",
        (_, 1) => "строка",
        (_, 2..=4) => "строки",
        _ => "строк",
    };
    format!("{n} {noun}")
}
fn mod_one_line(s: &str, n: usize) -> String {
    let mut chars = s.chars().filter(|c| !c.is_control());
    let mut text = chars.by_ref().take(n).collect::<String>();
    if chars.next().is_some() {
        text.push('…')
    }
    text
}
impl Board<'_, '_, '_> {
    fn mod_pack_dialog(&mut self) {
        let u = self.ui;
        let d = &u.scene.mod_dialog;
        if !d.visible {
            return;
        }
        let preview = d.preview.as_ref();
        let k = d.kind;
        let h = if preview.is_some() {
            460.
        } else if k == 0 {
            558.
        } else {
            650.
        };
        let x = (self.width - 480.) * 0.5;
        let y = (self.height - h) * 0.5;
        self.add(
            rect(0., 0., self.width, self.height)
                .bg(rgba(0x000000a6))
                .id("mod-scrim")
                .occlude(),
        );
        self.surface(x, y, 480., h, 20., BG, 1., LINE);
        let title = if preview.is_some() {
            "Импорт мода"
        } else {
            "Создание мода"
        };
        self.strong(x + 21., y + 17., 190., title, 19., FG);
        self.sub(
            x + 183.,
            y + 21.,
            240.,
            ["Стратегия .bat", "Список доменов", "Список hosts"][k],
        );
        self.icon_action(Face::new(x + 423., y + 6., 48., 40.), 14., "X", "mp-cancel");
        self.line(x + 1., y + 55., 478.);
        if let Some(p) = preview {
            let meta = &p.meta;
            let get = |key: &str| meta[key].as_str().unwrap_or("").trim();
            let ico = modpkg::icon(meta).unwrap_or(["Layers", "List", "FileText"][k]);
            self.surface(x + 19., y + 74., 442., 121., 15., CARD, 1., LINE);
            self.badge(x + 34., y + 89., 41., ico, BLUE);
            self.title(x + 89., y + 87., 350., mod_one_line(&p.name, 40));
            let version = get("version").trim_start_matches(['v', 'V']);
            let byline = if version.is_empty() {
                String::new()
            } else {
                format!("v{}  ", mod_one_line(version, 9))
            } + &mod_one_line(get("author"), 35);
            self.sub(
                x + 89.,
                y + 111.,
                350.,
                if byline.trim().is_empty() {
                    "Локальный файл".into()
                } else {
                    byline
                },
            );
            self.body(
                x + 35.,
                y + 140.,
                412.,
                44.,
                mod_one_line(get("description"), 100),
            );
            self.section(x + 24., y + 215., "СОДЕРЖИМОЕ");
            self.title(x + 25., y + 239., 421., mod_one_line(p.source(), 55));
            self.sub(
                x + 25.,
                y + 262.,
                421.,
                format!(
                    "{} · {} · без бинарных файлов",
                    MOD_TITLES[k],
                    mod_lines(p.lines)
                ),
            );
            let detail = if d.installed {
                "Мод с таким именем уже установлен. Оригинал сохранён.".into()
            } else if !p.warnings.is_empty() {
                format!(
                    "Проверьте содержимое .bat перед включением. {}",
                    p.warnings.join(" · ")
                )
            } else if k == 0 {
                "Внутри есть .bat-файл. Проверьте источник. Импорт сохранит только текст стратегии."
                    .into()
            } else {
                "Перед включением проверьте источник и список записей. Сам импорт не изменит сетевые настройки.".into()
            };
            self.tile(x + 20., y + 296., 440., 72., 0xfb923c, 0.10);
            self.glyph(x + 35., y + 317., 19., "TriangleAlert", 0xfb923c, 1.);
            self.body(x + 65., y + 306., 380., 52., detail);
        } else {
            self.section(x + 24., y + 69., "О МОДЕ");
            self.mod_field(x + 21., y + 88., 438., 0, "Название", "Например, для игр");
            self.mod_field(x + 21., y + 150., 292., 1, "Автор", "Ваш ник");
            self.mod_field(x + 325., y + 150., 134., 2, "Версия", "v1.0");
            self.mod_field(
                x + 21.,
                y + 212.,
                438.,
                3,
                "Описание",
                "Кратко опишите, что делает мод",
            );
            self.section(x + 24., y + 303., "ЗНАЧОК");
            for (i, key) in modpkg::ICONS.iter().enumerate() {
                let left = x + 24. + (i % 10) as f32 * 43.5;
                let top = y + 322. + (i / 10) as f32 * 36.;
                if d.icon == i {
                    self.surface(left, top, 36., 33., 9., CARD, 1., FG)
                }
                let choice = Face::new(left, top, 36., 33.);
                let hit_key = format!("mp-icon-{i}");
                self.mark_ink(&hit_key);
                self.face_glyph(
                    choice,
                    18.,
                    key,
                    if d.icon == i { FG } else { TEXT },
                    1.,
                );
                self.hit_face(choice, choice, 12., hit_key);
            }
            self.surface(x + 21., y + 402., 438., 68., 14., CARD, 1., LINE);
            self.title(
                x + 35.,
                y + 412.,
                285.,
                if k == 0 {
                    "Файл стратегии (.bat)"
                } else if k == 1 {
                    "Файл списка"
                } else {
                    "Файл hosts"
                },
            );
            self.sub(
                x + 35.,
                y + 435.,
                292.,
                d.selected
                    .as_ref()
                    .map(|f| mod_one_line(&f.name, 37))
                    .unwrap_or_else(|| "Файл не выбран".into()),
            );
            self.outline(
                x + 332.,
                y + 421.,
                112.,
                29.,
                if d.selected.is_none() {
                    "Выбрать"
                } else {
                    "Заменить"
                },
                "mp-file",
            );
            if k != 0 {
                self.mod_field(
                    x + 21.,
                    y + 480.,
                    438.,
                    4,
                    if k == 1 {
                        "Дополнительные домены"
                    } else {
                        "Дополнительные записи"
                    },
                    if k == 1 {
                        "По одному домену в строке"
                    } else {
                        "127.0.0.1 example.org"
                    },
                );
            }
        }
        let bottom = y + h;
        if !d.error.is_empty() {
            self.label(
                x + 23.,
                bottom - 79.,
                438.,
                mod_one_line(&d.error, 57),
                12.,
                0xfb923c,
                true,
            )
        } else if preview.is_none() {
            self.sub(
                x + 24.,
                bottom - 79.,
                430.,
                if k == 0 {
                    "При создании мода файл не запускается."
                } else {
                    "Строки из файла и поля объединятся без повторов."
                },
            )
        }
        self.outline(x + 21., bottom - 51., 207., 34., "Отмена", "mp-cancel");
        if !d.installed {
            self.solid(
                x + 239.,
                bottom - 51.,
                220.,
                34.,
                if preview.is_some() {
                    "Импортировать"
                } else {
                    "Создать"
                },
                "mp-save",
            )
        }
    }
    fn mod_field(&mut self, x: f32, y: f32, w: f32, i: usize, label: &str, hint: &str) {
        let u = self.ui;
        let value = &u.scene.mod_dialog.fields[i];
        let focus = u.field == Field::Mod(i);
        let height = if i < 3 { 33. } else { 58. };
        self.label(x + 3., y, w - 4., label, 12.5, TEXT, false);
        if i != 2 {
            let count = value.encode_utf16().count();
            let limit = modpkg::LIMITS[i];
            let counter = if i == 4 {
                mod_lines(value.lines().count())
            } else {
                format!("{count} / {limit}")
            };
            self.right(
                x + w - 100.,
                y,
                96.,
                counter,
                12.,
                if count * 10 >= limit * 9 {
                    0xfb923c
                } else {
                    TEXT
                },
                false,
            );
        }
        self.surface(
            x,
            y + 21.,
            w,
            height,
            10.,
            CARD,
            1.,
            if focus { BLUE } else { LINE },
        );
        let mut text = if value.is_empty() {
            hint.to_owned()
        } else {
            let tail = if i >= 3 {
                value
                    .lines()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                value.clone()
            };
            tail.chars()
                .rev()
                .take(98)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        };
        if focus && !value.is_empty() {
            text.push('│')
        }
        if i < 3 {
            self.label(
                x + 11.,
                y + 28.,
                w - 21.,
                text,
                13.,
                if value.is_empty() { TEXT } else { FG },
                false,
            )
        } else {
            self.body(x + 11., y + 31., w - 21., 41., text)
        }
        self.hit(x, y + 21., w, height, format!("mp-field-{i}"))
    }
}
