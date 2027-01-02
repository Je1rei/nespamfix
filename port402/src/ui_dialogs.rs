// The WPF tool windows share the main controller, never a second
// profile, tray, network worker, or VPN guard.
use crate::{games, share};
include!("ui_sites.rs");
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum AuxKind {
    Strategy,
    Telegram,
    Game,
    Scenario,
    Generation,
    Sites,
}
impl AuxKind {
    fn dimensions(self) -> (f32, f32, &'static str) {
        match self {
            Self::Strategy => (640., 640., "Zapret · настройка конфига"),
            Self::Telegram => (552., 678., "TgWsProxy"),
            Self::Sites => (520., 570., "Проверка сайтов"),
            Self::Game => (552., 616., "Диагностика игр"),
            Self::Scenario => (720., 700., "Сценарии"),
            Self::Generation => (552., 412., "Автогенерация 2.0"),
        }
    }
}
struct AuxUi {
    surface: crate::glass_backdrop::Surface,
    switches: SwitchPanel,
    owner: WeakEntity<Ui>,
    kind: AuxKind,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
    tab: usize,
    offset: usize,
    text: String,
    editing: bool,
    select_all: bool,
    marked: Option<std::ops::Range<usize>>,
    status: String,
    step_target: Option<StartStep>,
    scenario_apps: ScenarioApps,
    imported: Vec<share::Item>,
    picker: StrategyPicker,
    import_v2: bool,
    recording: games::Recording,
    sites: SiteDialog,
    tg: TgDialog,
    generation: GenerationDialog,
    scan_cancel: Option<Arc<AtomicBool>>,
    waiting_for_restore: bool,
}
impl Drop for AuxUi {
    fn drop(&mut self) {
        // Also covers Alt+F4. Never keep trying other strategies after the user closes this window.
        if let Some(flag) = self.scan_cancel.take() {
            flag.store(true, Ordering::Release)
        }
    }
}
impl Ui {
    fn tg_preset(&self) -> Option<u8> {
        if self.conf["tgManualRoutes"] == true {
            return None;
        }
        self.conf["tgPreset"]
            .as_u64()
            .filter(|v| *v <= 3)
            .map(|v| v as u8)
    }
    fn open_dialog(&mut self, kind: AuxKind, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.play(Sound::PanelOpen);
        if kind == AuxKind::Strategy
            && (self.extra.generation.search.is_some() || self.extra.generation.repair.is_some())
        {
            self.log("Сначала завершите проверку стратегии");
            return;
        }
        let slot = kind as usize;
        let existing = self.dialogs[slot];
        let switch_tab = matches!(action, "scan-z" | "stock-z");
        let strategy_tab = match action {
            _ if kind == AuxKind::Generation
                && self
                    .extra
                    .generation
                    .run
                    .as_ref()
                    .is_some_and(search::Run::can_resume) =>
            {
                3
            }
            _ if kind != AuxKind::Strategy => 0,
            _ if self.extra.scanning => 3,
            "scan-z" => 1,
            "stock-z" => 2,
            _ if self.extra.scan_choice.as_ref() == Some(&Choice::from(&self.conf)) => 3,
            _ if self.conf[self.strategy_key()]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty()) =>
            {
                2
            }
            _ => 0,
        };
        let scan_cancel =
            (kind == AuxKind::Strategy && self.extra.scanning).then(|| self.extra.cancel.clone());
        let generation = GenerationDialog::new(self);
        let tg = if kind == AuxKind::Telegram {
            TgDialog::load(&self.conf)
        } else {
            TgDialog::default()
        };
        let main = cx.entity();
        let (width, height, title) = kind.dimensions();
        let size = size(px(width), px(height));
        let scale = w.scale_factor();
        let area = w
            .display(cx)
            .map(|d| d.visible_bounds())
            .unwrap_or_else(|| w.bounds());
        let center = if matches!(kind, AuxKind::Telegram | AuxKind::Scenario) {
            w.bounds().center()
        } else {
            area.center()
        };
        let mut bounds = Bounds::centered_at(center, size);
        bounds.origin.x = bounds
            .origin
            .x
            .min(area.right() - size.width)
            .max(area.left());
        bounds.origin.y = bounds
            .origin
            .y
            .min(area.bottom() - size.height)
            .max(area.top());
        let text = match kind {
            AuxKind::Game => games::DEFAULT.into(),
            AuxKind::Telegram => self.tg_port().to_string(),
            _ => String::new(),
        };
        cx.defer(move |cx| {
            if let Some(window) = existing
                && window
                    .update(cx, |v, w, cx| {
                        if switch_tab {
                            v.tab = strategy_tab;
                            v.imported.clear();
                            v.picker = StrategyPicker::default();
                            v.offset = 0;
                            v.status.clear();
                            cx.notify();
                        }
                        w.activate_window();
                    })
                    .is_ok()
            {
                return;
            }
            let target = main.downgrade();
            let handle = cx.open_window(
                WindowOptions {
                    kind: if kind == AuxKind::Telegram {
                        WindowKind::Dialog
                    } else {
                        WindowKind::Normal
                    },
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(title.into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    is_resizable: false,
                    is_minimizable: kind != AuxKind::Telegram,
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| {
                        let focus = cx.focus_handle();
                        focus.focus(window, cx);
                        // Native Alt+F4, the in-window cross and Escape follow the
                        // same cancellation path. Keep the dialog until the owner
                        // receives the worker's final restore/cleanup result.
                        let close_target = cx.weak_entity();
                        window.on_window_should_close(cx, move |_, app| {
                            close_target
                                .update(app, |d: &mut AuxUi, cx| {
                                    let close = d.ready_to_close(cx);
                                    if !close {
                                        cx.notify()
                                    }
                                    close
                                })
                                .unwrap_or(true)
                        });
                        let changed =
                            cx.observe_in(&main, window, |d: &mut AuxUi, owner, win, cx| {
                                if d.waiting_for_restore && !d.owns_scan(owner.read(cx)) {
                                    d.scan_cancel = None;
                                    win.remove_window()
                                } else {
                                    cx.notify()
                                }
                            });
                        let released =
                            cx.observe_release_in(&main, window, |_, _, w, _| w.remove_window());
                        if kind == AuxKind::Game {
                            cx.spawn(async move |weak, cx| {
                                loop {
                                    cx.background_executor()
                                        .timer(Duration::from_millis(850))
                                        .await;
                                    let Ok(Some((target, start))) =
                                        weak.update(cx, |v: &mut AuxUi, _| {
                                            v.recording
                                                .started
                                                .map(|s| (v.recording.target.clone(), s))
                                        })
                                    else {
                                        if weak.upgrade().is_none() {
                                            break;
                                        }
                                        continue;
                                    };
                                    let result = cx
                                        .background_executor()
                                        .spawn(async move { games::sample(&target) })
                                        .await;
                                    if weak
                                        .update(cx, |v, cx| {
                                            if v.recording.started == Some(start) {
                                                v.recording.record(result);
                                                cx.notify()
                                            }
                                        })
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            })
                            .detach()
                        }
                        AuxUi {
                            surface: Default::default(),
                            switches: SwitchPanel::default(),
                            generation,
                            owner: main.downgrade(),
                            kind,
                            focus,
                            _subscriptions: [changed, released],
                            tab: strategy_tab,
                            scan_cancel,
                            waiting_for_restore: false,
                            offset: 0,
                            text,
                            editing: false,
                            select_all: false,
                            marked: None,
                            status: String::new(),
                            step_target: None,
                            scenario_apps: ScenarioApps::default(),
                            imported: vec![],
                            picker: StrategyPicker::default(),
                            import_v2: false,
                            recording: games::Recording::default(),
                            sites: if kind == AuxKind::Sites {
                                SiteDialog::start(cx)
                            } else {
                                Default::default()
                            },
                            tg,
                        }
                    })
                },
            );
            cx.spawn(async move |cx: &mut AsyncApp| {
                let result = handle.await;
                if result.is_ok() {
                    cx.background_executor()
                        .timer(Duration::from_millis(32))
                        .await;
                    crate::tray::fit_dialog(
                        title,
                        (width * scale).round() as i32,
                        (height * scale).round() as i32,
                    );
                }
                let _ = target.update(cx, |v, cx| {
                    match result {
                        Ok(h) => v.dialogs[slot] = Some(h),
                        Err(_) => v.log("Не удалось открыть окно"),
                    }
                    cx.notify()
                });
            })
            .detach()
        });
    }
}
impl AuxUi {
    fn owns_scan(&self, owner: &Ui) -> bool {
        let Some(token) = self.scan_cancel.as_ref() else {
            return false;
        };
        match self.kind {
            AuxKind::Generation => owner
                .extra
                .generation
                .search
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, token)),
            AuxKind::Strategy => owner.extra.scanning && Arc::ptr_eq(&owner.extra.cancel, token),
            _ => false,
        }
    }
    fn ready_to_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .owner
            .upgrade()
            .is_some_and(|o| self.owns_scan(o.read(cx)))
        {
            if let Some(token) = &self.scan_cancel {
                token.store(true, Ordering::Release)
            }
            self.waiting_for_restore = true;
            self.status = "Останавливаю проверку и возвращаю исходное состояние…".into();
            return false;
        }
        if self.kind == AuxKind::Telegram
            && (self.tg.dirty() || self.tg.edit_key.is_some())
            && !self.tg.pending_close
        {
            self.tg.pending_close = true;
            self.status = "Изменения не сохранены. Нажмите закрыть ещё раз для выхода.".into();
            return false;
        }
        self.recording.stop();
        true
    }
    fn action(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.waiting_for_restore && !matches!(action, "close" | "min") {
            return;
        }
        if let Some(owner) = self.owner.upgrade() {
            owner.read(cx).play(if action == "close" {
                Sound::PanelClose
            } else {
                Sound::Click
            })
        }
        self.focus.focus(w, cx);
        self.editing = false;
        self.select_all = false;
        self.marked = None;
        match action {
            "close" => {
                if self.ready_to_close(cx) {
                    w.remove_window()
                } else {
                    cx.notify()
                }
            }
            "min" => w.minimize_window(),
            "input" => {
                self.editing = true;
                self.select_all = true;
            }
            _ => match self.kind {
                AuxKind::Sites => {
                    if action == "sites-again" {
                        self.sites = SiteDialog::start(cx);
                        cx.notify()
                    }
                }
                AuxKind::Game => self.game_action(action, cx),
                AuxKind::Scenario => self.scenario_action(action, cx),
                AuxKind::Generation => self.generation_action(action, w, cx),
                AuxKind::Strategy => self.strategy_action(action, w, cx),
                AuxKind::Telegram => self.tg_action(action, cx),
            },
        }
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        if matches!(key.key.as_str(), "enter" | "space") && !self.focus.is_focused(w) {
            return;
        }
        match key.key.as_str() {
            "escape" if self.kind == AuxKind::Strategy && matches!(self.tab, 7 | 8) => {
                self.action("labels-back", w, cx)
            }
            "enter" if self.kind == AuxKind::Strategy && self.tab == 7 => {
                self.action("labels-save", w, cx)
            }
            "escape" if self.kind == AuxKind::Telegram && self.tg.edit_key.is_some() => {
                self.action("field-cancel", w, cx)
            }
            "escape" if self.editing => {
                self.editing = false;
                self.select_all = false;
                self.marked = None;
            }
            "escape"
                if self.kind == AuxKind::Strategy
                    && self.tab == 3
                    && self
                        .owner
                        .upgrade()
                        .is_some_and(|u| u.read(cx).extra.scanning) =>
            {
                self.strategy_action("stop", w, cx)
            }
            "escape" if self.kind == AuxKind::Strategy && self.tab == 5 => self.close_exchange(),
            "escape" if self.kind == AuxKind::Strategy && self.tab == 4 => {
                self.strategy_action("close-detail", w, cx)
            }
            "escape" if self.kind == AuxKind::Strategy && self.tab != 0 => {
                self.tab = 0;
                self.offset = 0;
                self.status.clear();
            }
            "escape" if self.kind == AuxKind::Generation && matches!(self.tab, 3 | 4) => {
                self.generation_action("run-back", w, cx)
            }
            "escape"
                if matches!(self.kind, AuxKind::Scenario | AuxKind::Generation)
                    && self.tab != 0 =>
            {
                self.tab = 0;
                self.status.clear();
            }
            "escape" => self.action("close", w, cx),
            "enter" if self.kind == AuxKind::Scenario && self.tab == 4 => {
                self.action("add-site", w, cx)
            }
            "enter" if self.kind == AuxKind::Telegram && self.editing => {
                self.action("field-ok", w, cx)
            }
            "enter" if self.editing => {
                self.editing = false;
                self.select_all = false;
            }
            "a" if self.editing && key.modifiers.control => self.select_all = true,
            "v" if self.editing && key.modifiers.control => {
                self.insert_text(None, &clip(cx), false)
            }
            "c" if self.editing && self.select_all => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text.clone()))
            }
            "backspace" | "delete" if self.editing => {
                if self.select_all {
                    self.text.clear()
                } else {
                    self.text.pop();
                }
                self.marked = None;
                self.select_all = false;
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn input_text(&mut self) -> Option<&mut String> {
        if self.editing {
            Some(&mut self.text)
        } else {
            None
        }
    }
    fn insert_text(&mut self, range: Option<std::ops::Range<usize>>, s: &str, mark: bool) {
        if !self.editing {
            return;
        }
        let sel = range.or(self.marked.take());
        let all = std::mem::take(&mut self.select_all);
        let text = &mut self.text;
        let edit = if let Some(r) = sel {
            input::offset(text, r.start)..input::offset(text, r.end.max(r.start))
        } else if all {
            0..text.len()
        } else {
            text.len()..text.len()
        };
        let max: usize = match self.kind {
            AuxKind::Telegram => {
                if self.tg.edit_key.as_deref() == Some("port") {
                    5
                } else {
                    16384
                }
            }
            AuxKind::Scenario => 512,
            AuxKind::Strategy => 96,
            _ => 155,
        };
        let room = max.saturating_sub(text.chars().count() - text[edit.clone()].chars().count());
        let clean: String = s
            .chars()
            .filter(|c| {
                !c.is_control()
                    && (self.kind != AuxKind::Telegram
                        || self.tg.edit_key.as_deref() != Some("port")
                        || c.is_ascii_digit())
            })
            .take(room)
            .collect();
        let i = text[..edit.start].encode_utf16().count();
        text.replace_range(edit, &clean);
        self.marked = (mark && !clean.is_empty()).then_some(i..i + clean.encode_utf16().count());
    }
    fn game_action(&mut self, k: &str, cx: &mut Context<Self>) {
        self.status.clear();
        let r = &mut self.recording;
        match k {
            "browse" if r.started.is_none() => {
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Выбрать .exe".into()),
                });
                cx.spawn(async move |weak, cx| {
                    if let Ok(Ok(Some(list))) = paths.await
                        && let Some(file) = list.first()
                    {
                        let _ = weak.update(cx, |v, cx| {
                            if v.recording.started.is_some() {
                                return;
                            }
                            if file
                                .extension()
                                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                                && let Some(name) = file.file_name()
                            {
                                v.text = name.to_string_lossy().to_string();
                            } else {
                                v.status = "Выберите исполняемый файл .exe".into();
                            }
                            cx.notify()
                        });
                    }
                })
                .detach()
            }
            "start" if r.started.is_some() => r.stop(),
            "start" => {
                if let Err(e) = r.start(&self.text) {
                    self.status = e
                }
            }
            "lobby" => r.mark("В лобби"),
            "match" => r.mark("Начался матч"),
            "failed" if r.started.is_some() => {
                r.mark("Сбой");
                r.failure = Some(r.elapsed);
            }
            "folder" => {
                if let Err(e) = games::folder().and_then(|dir| desktop::open_folder(&dir)) {
                    self.status = e
                }
            }
            "report" => {
                if let Some(file) = &r.path {
                    cx.reveal_path(file)
                }
            }
            _ => {}
        }
    }
}
impl Render for AuxUi {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let (width, height, _) = self.kind.dimensions();
        let (mut elements, base, face) = self
            .owner
            .clone()
            .update(cx, |u, owner_cx| {
                let style = self.surface.apply(win, u.glass_style(), false);
                let mut b = Board {
                    trail_exclusions: None,
                    draw_time: Instant::now(),
                    animate_lens: false,
                    switches: self.switches.begin(win),
                    switch_scope: if self.waiting_for_restore {
                        "blocked"
                    } else {
                        "aux"
                    },
                    switch_count: 0,
                    child: Some(weak),
                    ui: u,
                    cx: owner_cx,
                    els: vec![],
                    actions: ids::Actions::new(("aux", self.kind, self.tab, self.waiting_for_restore)),
                    width,
                    height,
                };
                b.backdrop(false, style);
                b.add(
                    rect(0., 0., width, 52.)
                        .window_control_area(WindowControlArea::Drag),
                );
                let start = b.els.len();
                match self.kind {
                    AuxKind::Sites => b.sites_dialog(self),
                    AuxKind::Game => b.game_dialog(self),
                    AuxKind::Scenario => b.scenario_dialog(self),
                    AuxKind::Generation => b.generation_dialog(self),
                    AuxKind::Strategy => b.strategy_dialog(self),
                    AuxKind::Telegram => b.telegram_dialog(self),
                }
                b.arrive("dialog", start, 0.66);
                if self.waiting_for_restore {
                    b.add(rect(0., 0., width, height).bg(rgba(0x02091270)).occlude());
                    let x = (width - 392.) / 2.;
                    let y = (height - 82.) / 2.;
                    b.card(x, y, 392., 82.);
                    b.title(x + 18., y + 13., 356., "Завершаю проверку");
                    b.sub(
                        x + 18.,
                        y + 42.,
                        356.,
                        "Окно закроется после возврата настроек.",
                    );
                }
                b.finish_switches(&self.focus);
                if b.animate_lens {
                    win.request_animation_frame();
                }
                let base = if style.material == crate::glass_backdrop::Material::Original {
                    rgb(b.color(BG))
                } else {
                    rgba(0)
                };
                (b.els, base, u.scene.text_face)
            })
            .unwrap_or((vec![], rgb(BG), "Segoe UI"));
        if self.editing {
            let view = cx.entity();
            let focus = self.focus.clone();
            elements.push(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, cx| {
                        w.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                    },
                )
                .absolute()
                .size_full()
                .into_any_element(),
            );
        }
        div()
            .relative()
            .tab_group()
            .track_focus(&self.focus)
            .capture_key_down(
                self.switches
                    .keys(!self.editing && !self.waiting_for_restore),
            )
            .on_key_down(cx.listener(Self::key))
            .bg(base)
            .size_full()
            .overflow_hidden()
            .font_family(face)
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                if v.kind == AuxKind::Telegram
                    && v.tab == 1
                    && v.tg.edit_key.is_none()
                    && let Some(f) = &v.tg.form
                {
                    let dy = f32::from(e.delta.pixel_delta(px(28.)).y);
                    v.tg.page = if dy < 0. {
                        (v.tg.page + 1).min(f.fields.len().saturating_sub(1) / 7)
                    } else {
                        v.tg.page.saturating_sub(1)
                    };
                    cx.notify()
                }
                if v.kind == AuxKind::Strategy && matches!(v.tab, 2 | 3 | 5) {
                    let dy = f32::from(e.delta.pixel_delta(px(28.)).y);
                    let _ = v.owner.clone().update(cx, |u, _| {
                        // Results follow the most recent row until scrolled up.
                        let (down, limit) = if v.tab == 3 {
                            (dy > 0., u.extra.rows.len().saturating_sub(16))
                        } else {
                            (dy < 0., v.stock(u).len().saturating_sub(10))
                        };
                        v.offset = if down {
                            (v.offset + 2).min(limit)
                        } else {
                            v.offset.saturating_sub(2)
                        };
                    });
                    cx.notify()
                }
            }))
            .child(rect(0., 0., width, height).children(elements))
    }
}
impl Board<'_, '_, '_> {
    fn aux_close(&mut self, x: f32, y: f32) {
        let face = Face::new(x - 5., y - 5., 30., 30.);
        self.icon_button(face, face, "X", 20., FG, if self.ui.flag("light") { 0.85 } else { 0.94 }, "close")
    }
    fn aux_input(&mut self, d: &AuxUi, x: f32, y: f32, w: f32, h: f32, disabled: bool) {
        self.field_surface(x, y, w, h, d.editing && !disabled);
        if d.editing && d.select_all {
            self.add(
                rect(
                    x + 12.,
                    y + 7.,
                    (d.text.chars().count() as f32 * 7.4).min(w - 24.),
                    h - 14.,
                )
                .bg(rgba(0x2983f580)),
            )
        }
        self.label(
            x + 13.,
            y + (h - 18.) / 2.,
            w - 24.,
            format!(
                "{}{}",
                if d.kind == AuxKind::Telegram && d.tg.hidden() {
                    "•".repeat(d.text.chars().count().min(42))
                } else {
                    d.text.clone()
                },
                if d.editing && !d.select_all {
                    "│"
                } else {
                    ""
                }
            ),
            12.8,
            if disabled { TEXT } else { FG },
            false,
        );
        if !disabled {
            self.hit_round(x, y, w, h, 16., "input")
        }
    }
    fn aux_button(&mut self, x: f32, y: f32, w: f32, t: &str, k: &str, enabled: bool, red: bool) {
        let face = self.action_glass(x, y, w, 28., false, if enabled { 1. } else { 0.52 }, if enabled { k } else { "" });
        if red && enabled {
            self.add(
                rect(face.x, face.y, face.w, face.h)
                    .rounded(px(face.radius()))
                    .bg(self.ink(0xef4444, 0.065))
                    .border_1()
                    .border_color(self.ink(0xef4444, 0.48)),
            );
        }
        let c = if !enabled {
            GRAY
        } else if red {
            if self.ui.flag("light") {
                0xa71b2b
            } else {
                0xffadb2
            }
        } else {
            FG
        };
        self.button_caption(Face::new(x, y, w, 28.), t.to_owned(), 12.4, c);
        if enabled {
            self.hit_round(x, y, w, 28., 14., k)
        }
    }
    fn game_dialog(&mut self, d: &AuxUi) {
        let r = &d.recording;
        let active = r.started.is_some();
        self.strong(23., 20., 360., "Диагностика игр", 19.6, FG);
        self.outline(419., 19., 82., 28., "Свернуть", "min");
        self.aux_close(512., 25.);
        self.label(
            23.,
            54.,
            508.,
            "Начните запись до входа в группу. Если связь пропадёт, нажмите «Сбой» и подождите",
            12.35,
            TEXT,
            false,
        );
        self.label(23., 72., 500., "ещё 30 секунд.", 12.35, TEXT, false);
        self.surface(23., 101., 506., 116., 16., CARD, 1., LINE);
        self.title(38., 115., 454., "Игра");
        self.aux_input(d, 38., 142., 364., 36., active);
        self.aux_button(410., 146., 104., "Выбрать .exe", "browse", !active, false);
        self.label(
            38.,
            186.,
            477.,
            "Можно ввести имя процесса. Запись охватит и дочерние процессы игры.",
            12.3,
            TEXT,
            false,
        );
        self.surface(23., 229., 506., 128., 16., CARD, 1., LINE);
        self.title(
            38.,
            243.,
            385.,
            if active {
                "Идёт запись"
            } else if r.path.is_some() {
                "Запись завершена"
            } else {
                "Готово к записи"
            },
        );
        self.right(433., 243., 81., games::elapsed(r.elapsed), 14., FG, true);
        self.label(
            38.,
            268.,
            473.,
            if let Some(last) = &r.last {
                format!(
                    "Подключения TCP   {}    ·    Локальные порты UDP   {}",
                    last.tcp, last.udp
                )
            } else {
                "Подключения TCP и локальные порты UDP".into()
            },
            12.4,
            TEXT,
            false,
        );
        self.label(
            38.,
            286.,
            477.,
            if let Some(t) = r.failure {
                format!(
                    "До остановки записи {} с",
                    30u64.saturating_sub(r.elapsed.saturating_sub(t))
                )
            } else {
                "Запуск ExitLag сам по себе не подтверждает маршрут игры.".into()
            },
            12.4,
            TEXT,
            false,
        );
        for (i, (label, key)) in [
            ("В лобби", "lobby"),
            ("Начался матч", "match"),
            ("Сбой", "failed"),
        ]
        .into_iter()
        .enumerate()
        {
            self.aux_button(
                38. + 160.5 * i as f32,
                316.,
                154.5,
                label,
                key,
                active,
                i == 2,
            )
        }
        self.label(25., 373., 482., "ПОСЛЕДНИЕ СОБЫТИЯ", 12.3, TEXT, true);
        if r.events.is_empty() {
            self.label(
                23.,
                395.,
                498.,
                "Здесь появятся изменения соединений и ваши отметки.",
                12.4,
                TEXT,
                false,
            );
        }
        for (i, item) in r.events.iter().take(6).enumerate() {
            self.label(
                23.,
                395. + i as f32 * 18.,
                505.,
                item.clone(),
                12.3,
                TEXT,
                false,
            )
        }
        let status = if d.status.is_empty() {
            &r.status
        } else {
            &d.status
        };
        self.label(
            23.,
            521.,
            509.,
            if status.is_empty() {
                "Локальный отчёт содержит имена процессов и порты. IP-адреса не сохраняются.".into()
            } else {
                status.clone()
            },
            12.4,
            if status.is_empty() { TEXT } else { 0xef6565 },
            false,
        );
        self.label(
            23.,
            539.,
            507.,
            "Запись до 2 часов. Закрытие окна её остановит.",
            12.4,
            TEXT,
            false,
        );
        self.aux_button(23., 569., 62., "Отчёт", "report", r.path.is_some(), false);
        self.aux_button(93., 569., 92., "Все записи", "folder", true, false);
        self.solid(
            417.,
            569.,
            112.,
            28.,
            if active {
                "Остановить"
            } else {
                "Начать запись"
            },
            "start",
        )
    }
}
include!("ui_strategies.rs");
include!("ui_telegram.rs");
