include!("editor.rs");
const CHAR_W: f32 = 6.875;
const ROW_H: f32 = 21.;
impl Ui {
    fn editor_dirty(&self) -> bool {
        match &self.scene.editor.original {
            None => !self.name.is_empty() || !self.content.is_empty(),
            Some((name, content)) => name != &self.name || content != &self.content,
        }
    }
    fn insert_code(&mut self, range: Option<std::ops::Range<usize>>, s: &str, mark: bool) {
        let e = &mut self.scene.editor;
        let selection = if let Some(r) = range.or(self.marked.take()) {
            input::offset(&self.content, r.start)..input::offset(&self.content, r.start.max(r.end))
        } else {
            e.select()
        };
        if s.len() > FILE_BYTES {
            self.log("Файл больше 8 МБ");
            return;
        }
        let clean: String = s
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
            .collect();
        let start = if mark {
            self.content[..selection.start].encode_utf16().count()
        } else {
            0
        };
        if !e.replace(&mut self.content, selection, &clean) {
            self.log("Файл больше 8 МБ");
            return;
        }
        self.marked =
            (mark && !clean.is_empty()).then(|| start..start + clean.encode_utf16().count())
    }
    fn edit_key(&mut self, ev: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = &ev.keystroke;
        let ctrl = key.modifiers.control;
        let shift = key.modifiers.shift;
        if ctrl && matches!(key.key.as_str(), "-" | "=" | "+" | "0") {
            self.editor_action(match key.key.as_str() {
                "-" => "ed-less",
                "0" => "ed-default",
                _ => "ed-more",
            });
            return true;
        }
        if ctrl && key.key == "s" {
            self.save_mod();
            return true;
        }
        if self.field == Field::File && matches!(key.key.as_str(), "enter" | "tab") {
            self.field = Field::Content;
            self.marked = None;
            self.select_all = false;
            return true;
        }
        if self.field != Field::Content {
            return false;
        }
        let e = &mut self.scene.editor;
        let range = e.select();
        let pos = e.cursor;
        match key.key.as_str() {
            "a" if ctrl => {
                e.anchor = 0;
                e.position(self.content.len(), true)
            }
            "x" | "c" if ctrl => {
                if !range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.content[range.clone()].to_owned(),
                    ));
                    if key.key == "x" {
                        e.replace(&mut self.content, range, "");
                    }
                }
            }
            "z" | "y" if ctrl => e.replay(&mut self.content, key.key == "y" || shift),
            "v" if ctrl => self.insert_code(None, &clip(cx), false),
            "enter" => {
                let newline = if self.content.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                self.insert_code(None, newline, false)
            }
            "tab" => self.insert_code(None, "\t", false),
            "delete" | "backspace" => {
                let range = if !range.is_empty() {
                    range
                } else if key.key == "backspace" {
                    prev_char(&self.content, pos)..pos
                } else {
                    pos..next_char(&self.content, pos)
                };
                e.replace(&mut self.content, range, "");
            }
            "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown" => {
                let at = {
                    let rows = &e.layout.borrow().1;
                    if rows.is_empty() || e.layout.borrow().0 == 0 {
                        return false;
                    }
                    let (i, col) = line_col(&self.content, rows, pos);
                    match key.key.as_str() {
                        "left" => {
                            if !shift && !range.is_empty() {
                                range.start
                            } else {
                                prev_char(&self.content, pos)
                            }
                        }
                        "right" => {
                            if !shift && !range.is_empty() {
                                range.end
                            } else {
                                next_char(&self.content, pos)
                            }
                        }
                        "home" if ctrl => 0,
                        "end" if ctrl => self.content.len(),
                        "home" => rows[i] as usize,
                        "end" => at_col(&self.content, rows, i, usize::MAX),
                        "up" => at_col(&self.content, rows, i.saturating_sub(1), col),
                        "pageup" => at_col(&self.content, rows, i.saturating_sub(14), col),
                        "pagedown" => at_col(&self.content, rows, i + 14, col),
                        _ => at_col(&self.content, rows, i + 1, col),
                    }
                };
                e.position(at, shift)
            }
            _ => return false,
        }
        self.marked = None;
        w.notify_text_input_changed(&self.focus);
        true
    }
}
impl Ui {
    fn editor_workspace(&mut self) {
        self.reload_library();
        self.scene.editor = Default::default();
        self.scene.editor.standalone = true;
        self.scene.editor.empty = true;
        self.content.clear();
        self.name.clear();
        self.go(Page::Editor);
        if let Some((kind, name, _)) = self.scene.details.library.first().cloned() {
            self.open_mod(kind, name, false)
        }
    }
    fn reset_editor(&mut self) {
        let e = &mut self.scene.editor;
        if let Some((name, body)) = &e.original {
            self.name = name.clone();
            self.content = body.clone();
        } else {
            self.name.clear();
            self.content.clear();
        }
        let original = e.original.take();
        let standalone = e.standalone;
        *e = Editor {
            original,
            standalone,
            ..Default::default()
        };
        self.scene
            .scroll("editor")
            .set_offset(point(px(0.), px(0.)));
        self.marked = None;
        self.select_all = false;
        self.field = Field::None;
    }
    fn editor_zoom(&self) -> u64 {
        crate::ui_text::editor_scale(self.conf["editorZoom"].as_u64().unwrap_or(100), 0)
    }
    fn editor_action(&mut self, key: &str) {
        if self.page != Page::Editor {
            return;
        }
        match key {
            "ed-less" | "ed-more" | "ed-default" => {
                let n = self.editor_zoom();
                let next = match key {
                    "ed-less" => crate::ui_text::editor_scale(n, -1),
                    "ed-more" => crate::ui_text::editor_scale(n, 1),
                    _ => 100,
                };
                if n != next {
                    self.conf["editorZoom"] = json!(next);
                    self.scene.editor.reveal.set(true);
                    self.scene.zoom_changed = Some(Instant::now());
                }
            }
            "ed-reset" => self.prompt("Сбросить несохранённые изменения файла?", "ed-reset-yes"),
            "ed-reset-yes" => self.reset_editor(),
            "ed-folder" => {
                let current = self
                    .scene
                    .editor
                    .original
                    .as_ref()
                    .map(|(name, _)| name.as_str());
                let dir = if self.scene.editor.empty {
                    Ok(store::root())
                } else {
                    mods::location(&store::root(), self.kind, current)
                };
                if let Err(e) = dir.and_then(|path| desktop::open_folder(&path)) {
                    self.log(e)
                }
            }
            "ed-new" => self.scene.dropdown = Some("ed-new".into()),
            "ed-template" => {
                let c = Choice::from(&self.conf);
                match zapret::strategy_text(&c) {
                    Err(e) => self.log(e),
                    Ok(text) => {
                        self.kind = 0;
                        self.new_mod();
                        self.content = text;
                        self.name = format!("{} · копия", c.name);
                        self.field = Field::Content;
                    }
                }
            }
            k if k.starts_with("ed-new-") => {
                let Ok(kind @ 0..=2) = k[7..].parse() else {
                    return;
                };
                self.kind = kind;
                self.new_mod();
            }
            k if k.starts_with("ed-open-") => {
                if let Ok(index) = k[8..].parse::<usize>()
                    && let Some((kind, name, _)) = self.scene.details.library.get(index).cloned()
                {
                    self.open_mod(kind, name, false)
                }
            }
            _ => {}
        }
    }
    fn drag_code(&mut self, point: Point<Pixels>, cx: &mut Context<Self>) {
        if self.page != Page::Editor
            || self.side != Side::Off
            || self.field != Field::Content
            || !self.scene.editor.dragging
        {
            return;
        }
        let ratio = self.editor_zoom() as f32 / 100.;
        let offset = f32::from(self.scene.scroll("editor").offset().y);
        let e = &mut self.scene.editor;
        let y = (f32::from(point.y) - 191. - offset) / (ROW_H * ratio);
        let x = (f32::from(point.x) - 324.) / (CHAR_W * ratio);
        let at = {
            let layout = e.layout.borrow();
            if layout.1.is_empty() || layout.0 == 0 {
                return;
            }
            at_col(
                &self.content,
                &layout.1,
                y.floor() as usize,
                x.round() as usize,
            )
        };
        if e.cursor != at {
            e.position(at, true);
            cx.notify()
        }
    }
}
impl Board<'_, '_, '_> {
    fn editor_page(&mut self) {
        let u = self.ui;
        let e = &u.scene.editor;
        let right = self.width - 32.;
        let bottom = self.height - 52.;
        self.heading("Редактор файлов");
        self.outline(right - 101., 71., 101., 28., "Новый файл", "ed-new");
        self.card(32., 132., 232., bottom - 132.);
        self.field_box(37., 137., 222., 36., "Поиск файла", "findsettings", true);
        let side = self.clip_start();
        let mut y = 0.;
        let term = u.search.trim().to_lowercase();
        let mut last = None;
        for (i, (kind, name, _)) in u.scene.details.library.iter().enumerate() {
            let ext = if *kind == 0 { "bat" } else { "txt" };
            let label = format!("{name}.{ext}");
            if !label.to_lowercase().contains(&term) {
                continue;
            }
            if last != Some(*kind) {
                self.label(11., y + 7., 200., MOD_GROUPS[*kind], 10.6, TEXT, true);
                last = Some(*kind);
                y += 31.;
            }
            let active = *kind == u.kind
                && e.original
                    .as_ref()
                    .is_some_and(|(current, _)| current == name);
            if active {
                self.surface(4., y, 210., 34., 12., 0x28282a, 1., LINE);
            }
            self.icon(11., y + 9., 16., "FileText");
            self.label(
                34.,
                y + 7.,
                if active { 145. } else { 170. },
                label,
                12.5,
                FG,
                active,
            );
            self.hit(
                4.,
                y,
                if active { 174. } else { 209. },
                34.,
                format!("ed-open-{i}"),
            );
            if active {
                self.icon_action(Face::new(178., y, 32., 34.), 16., "Ellipsis", "mod-menu");
            }
            y += 37.;
        }
        if y == 0. && !term.is_empty() {
            self.sub(12., 7., 196., "Ничего не найдено")
        }
        self.clip_end(side, 37., 177., 222., bottom - 189., y, "editor-library");
        self.card(276., 132., right - 276., bottom - 132.);
        if e.empty {
            self.title(295., 151., 303., "Файл не выбран")
        } else {
            let input = u.field == Field::File;
            let name = if u.name.is_empty() {
                if input {
                    "│ Имя файла".to_string()
                } else {
                    "Имя файла".to_string()
                }
            } else if input {
                format!("{}│", u.name)
            } else {
                format!(
                    "{}.{}{}",
                    u.name,
                    if u.kind == 0 { "bat" } else { "txt" },
                    if u.editor_dirty() { " *" } else { "" }
                )
            };
            self.label(
                295.,
                151.,
                right - 451.,
                name,
                14.,
                if u.name.is_empty() { TEXT } else { FG },
                true,
            );
            self.hit(289., 139., right - 443., 37., "filename");
        }
        for (x, icon, key) in [
            (right - 140., "Minus", "ed-less"),
            (right - 66., "Plus", "ed-more"),
            (right - 36., "FolderOpen", "ed-folder"),
        ] {
            self.mark_ink(key);
            self.glyph(x, 151., 16., icon, TEXT, 0.8);
            self.hit_round(x - 5., 144., 26., 30., 10., key);
        }
        self.center(
            right - 117.,
            Face::new(right - 117., 144., 43., 30.).label_top(12.2),
            43.,
            format!("{:.1}", u.editor_zoom() as f32 / 8.),
            12.2,
            TEXT,
            FontWeight::NORMAL,
        );
        self.hit(right - 117., 144., 43., 30., "ed-default");
        let body_w = right - 287.;
        let h = bottom - 232.;
        self.surface(
            281.,
            181.,
            body_w,
            h,
            16.,
            if u.flag("light") { CARD } else { BG },
            1.,
            if u.field == Field::Content { BLUE } else { LINE },
        );
        let ratio = u.editor_zoom() as f32 / 100.;
        let char_w = CHAR_W * ratio;
        let row_h = ROW_H * ratio;
        let cols = ((body_w - 63.) / char_w).floor().max(1.) as usize;
        let mut layout = e.layout.borrow_mut();
        if layout.0 != cols {
            *layout = (cols, wrapped(&u.content, cols))
        }
        let rows = &layout.1;
        let (cursor_row, cursor_col) = line_col(&u.content, rows, e.cursor);
        let sel = e.select();
        let scroll = u.scene.scroll("editor");
        let view = h - 20.;
        let full = rows.len() as f32 * row_h + 4.;
        let mut offset = -f32::from(scroll.offset().y);
        if e.reveal.replace(false) {
            let top = cursor_row as f32 * row_h;
            offset = offset.min(top).max(top + row_h - view).max(0.);
            scroll.set_offset(point(px(0.), px(-offset)));
        }
        let first = (offset / row_h) as usize;
        let parent = self.clip_start();
        let mut number = 1 + u.content.as_bytes()
            [..rows[first.saturating_sub(1).min(rows.len() - 1)] as usize]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        for row in first.saturating_sub(1)..rows.len().min(first + 4 + (view / row_h) as usize) {
            let y = row as f32 * row_h;
            let (start, line) = line_at(&u.content, rows, row);
            if start == 0 || u.content.as_bytes()[start - 1] == b'\n' {
                if row > first.saturating_sub(1) {
                    number += 1;
                }
                self.right(
                    0.,
                    y,
                    18.,
                    number.to_string(),
                    12.3 * ratio.min(1.25),
                    TEXT,
                    false,
                );
            }
            if u.field == Field::Content {
                let end = start + line.len();
                let a = sel.start.clamp(start, end) - start;
                let b = sel.end.clamp(start, end) - start;
                if b > a {
                    self.panel(
                        35. + line[..a].chars().count() as f32 * char_w,
                        y,
                        line[a..b].chars().count() as f32 * char_w,
                        row_h - 1.,
                        2.,
                        if u.flag("light") { 0xc7e4ff } else { 0x304966 },
                    );
                }
                if row == cursor_row {
                    self.panel(
                        35. + cursor_col as f32 * char_w,
                        y + 1.,
                        1.3,
                        row_h - 3.,
                        0.,
                        FG,
                    )
                }
            }
            self.add_text(
                rect(35., y, body_w - 54., row_h)
                    .font_family("Consolas")
                    .text_size(px(12.5 * ratio))
                    .line_height(px(row_h - 1.))
                    .text_color(rgb(self.color(FG)))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(line.replace('\t', " ")),
            );
        }
        if !e.empty {
            self.add(
                rect(0., 0., body_w - 22., full.max(view))
                    .id("file-editor-content")
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        self.cx.listener(move |v, ev: &MouseDownEvent, win, cx| {
                            let row =
                                ((f32::from(ev.position.y) - 191. - f32::from(scroll.offset().y))
                                    / row_h)
                                    .floor() as usize;
                            let col = ((f32::from(ev.position.x) - 324.) / char_w).round() as usize;
                            v.field = Field::Content;
                            v.select_all = false;
                            v.marked = None;
                            v.focus.focus(win, cx);
                            let e = &mut v.scene.editor;
                            let at = at_col(&v.content, &e.layout.borrow().1, row, col);
                            e.position(at, ev.modifiers.shift);
                            e.dragging = true;
                            cx.stop_propagation();
                            cx.notify()
                        }),
                    ),
            );
        }
        self.clip_end(parent, 289., 191., body_w - 12., view, full, "editor");
        if !e.empty {
            self.sub(
                295.,
                bottom - 36.,
                right - 498.,
                format!(
                    "{}   ·   UTF-8   ·   {}:{}",
                    MOD_TITLES[u.kind],
                    cursor_row + 1,
                    cursor_col + 1
                ),
            );
        }
        let dirty = u.editor_dirty() && !e.empty;
        if dirty {
            self.solid(
                right - 192.,
                bottom - 41.,
                88.,
                28.,
                "Сохранить",
                "savefile",
            )
        } else {
            self.add(
                rect(right - 192., bottom - 41., 88., 28.)
                    .rounded(px(14.))
                    .bg(self.ink(FG, 0.44)),
            );
            self.center(
                right - 192.,
                bottom - 36.,
                88.,
                "Сохранить",
                12.5,
                BG,
                FontWeight::SEMIBOLD,
            );
        }
        self.aux_button(
            right - 95.,
            bottom - 41.,
            84.,
            "Сбросить",
            "ed-reset",
            dirty,
            false,
        );
        if u.scene.dropdown.as_deref() == Some("ed-new") {
            self.hit_round(0., 55., self.width, self.height - 55., 0., "ed-dismiss");
            self.surface(right - 230., 105., 230., 171., 17., CARD, 1., LINE);
            for (i, (name, key)) in [
                ("Стратегия .bat", "ed-new-0"),
                ("Список доменов", "ed-new-1"),
                ("Записи hosts", "ed-new-2"),
                ("Копия текущей стратегии", "ed-template"),
            ]
            .into_iter()
            .enumerate()
            {
                let y = 111. + i as f32 * 40.;
                self.label(right - 213., y + 10., 201., name, 12.8, FG, true);
                self.hit(right - 223., y, 216., 40., key)
            }
        }
    }
}
