// Window measurements and artwork shared by all pages. All lengths are DIPs.
// The platform supplies the monitor scale, including when dragged between displays.
struct Scene {
    started: Instant,
    flight_start: Option<Instant>,
    text_face: &'static str,
    animating: bool,
    lenses: std::cell::RefCell<crate::glass_motion::Motion>,
    switches: SwitchPanel,
    map_hover: crate::ui_text::MapHover,
    split_hint: bool,
    visible_side: Side,
    drawer_slide: crate::glass_motion::Slide,
    scrolls: std::cell::RefCell<std::collections::HashMap<String, ScrollHandle>>,
    dragging: Option<(ScrollHandle, f32, f32, f32, u64)>,
    audio: AudioPanel,
    trail: crate::trail::Trail,
    main_surface: crate::glass_backdrop::Surface,
    glass_environment: crate::glass_backdrop::Environment,
    glass_checked: Instant,
    glass_active: crate::glass_backdrop::Material,
    pixel_scale: f32,
    about_open: bool,
    log_slide: crate::glass_motion::Slide,
    meter: crate::ui_text::MeterState,
    stop_after_disconnect: Option<StopIntent>,
    review: DisconnectUi,
    family: FamilyUi,
    flow: HomeFlow,
    open_telegram: bool,
    pending_size: Option<([f32; 4], Instant)>,
    zoom_changed: Option<Instant>,
    last_size: Option<[f32; 4]>,
    cities: Vec<(f64, f64, String)>,
    hosts: Vec<String>,
    question: Option<(usize, usize)>,
    welcome: Welcome,
    details: Details,
    editor: Editor,
    selected_mod: usize,
    applying_extras: bool,
    health: ServiceHealth,
    pending_ip: Option<crate::ipsets::Download>,
    ip_failure: bool,
    hosts_busy: bool,
    hosts_requested: bool,
    hosts_help_seen: bool,
    hosts_available: bool,
    ip_date: String,
    ip_check: bool,
    stock_hosts: hosts::Stock,
    hosts_status: String,
    ip_refresh: bool,
    ip_lines: Option<usize>,
    backups: BackupPanel,
    transfer: TransferPanel,
    mod_dialog: ModDialog,
    mods: RestoreMods,
    version_status: String,
    previous: Option<versions::Previous>,
    checking_versions: bool,
    updates: UpdatePanel,
    core: CorePanel,
    servers: ServerPanel,
    installed: [bool; 3],
    location_busy: bool,
    reveal_release: std::cell::Cell<bool>,
    sections: std::cell::Cell<[f32; 6]>,
    search_servers: bool,
    subscriptions: SubscriptionUi,
    dropdown: Option<String>,
}
impl Scene {
    fn components() -> [bool; 3] {
        [
            crate::zapret::present(false),
            crate::zapret::present(true),
            crate::updates::tg_exe()
                .and_then(|path| crate::assets::ordinary(&path, false))
                .is_ok(),
        ]
    }
    fn new(cx: &App) -> Self {
        let fonts = cx.text_system().all_font_names();
        let fallback = |name: &'static str| {
            if fonts.iter().any(|f| f == name) {
                name
            } else {
                "Segoe UI"
            }
        };
        Self {
            started: Instant::now(),
            flight_start: None,
            text_face: fallback("Segoe UI Variable Text"),
            animating: false,
            lenses: std::cell::RefCell::default(),
            switches: SwitchPanel::default(),
            map_hover: Default::default(),
            split_hint: false,
            visible_side: Side::Off,
            drawer_slide: Default::default(),
            scrolls: Default::default(),
            dragging: None,
            audio: AudioPanel::default(),
            trail: Default::default(),
            pixel_scale: 1.,
            main_surface: Default::default(),
            glass_environment: crate::glass_backdrop::Environment::read(),
            glass_checked: Instant::now(),
            glass_active: crate::glass_backdrop::Material::Original,
            about_open: false,
            log_slide: Default::default(),
            meter: Default::default(),
            stop_after_disconnect: None,
            review: Default::default(),
            family: Default::default(),
            flow: HomeFlow::default(),
            open_telegram: false,
            pending_size: None,
            zoom_changed: None,
            last_size: None,
            cities: serde_json::from_str(include_str!("../data/cities.json")).unwrap(),
            hosts: vec![],
            question: None,
            welcome: Default::default(),
            details: Default::default(),
            editor: Default::default(),
            selected_mod: 0,
            applying_extras: false,
            health: ServiceHealth::default(),
            pending_ip: None,
            ip_failure: false,
            hosts_busy: false,
            hosts_requested: false,
            hosts_help_seen: false,
            hosts_available: false,
            ip_date: String::new(),
            ip_check: false,
            stock_hosts: vec![],
            hosts_status: "Адреса из GitHub".into(),
            ip_refresh: false,
            ip_lines: None,
            backups: BackupPanel::default(),
            transfer: TransferPanel::default(),
            mod_dialog: ModDialog::default(),
            mods: RestoreMods::default(),
            version_status: String::new(),
            previous: None,
            checking_versions: false,
            updates: Default::default(),
            core: CorePanel::default(),
            servers: ServerPanel::default(),
            installed: Self::components(),
            location_busy: false,
            reveal_release: Default::default(),
            sections: std::cell::Cell::new([0., 350., 610., 1100., 1420., 1830.]),
            search_servers: false,
            subscriptions: Default::default(),
            dropdown: None,
        }
    }
    fn openness(&self) -> f32 {
        self.drawer_slide.position()
    }
    fn leaving(&self) -> bool {
        self.drawer_slide.closing() || self.log_slide.closing()
    }
    fn settle_layers(&mut self, now: Instant, immediate: bool, side: Side) -> bool {
        let drawer = self.drawer_slide.advance(now, immediate);
        let log = self.log_slide.advance(now, immediate);
        // Keep the departing drawer's ScrollHandle until its last visible
        // frame. Dropping it earlier replaces a scrolled list with its top.
        if !self.drawer_slide.present() && self.visible_side != Side::Off {
            self.scrolls.borrow_mut().retain(|k, _| !k.starts_with("side"));
        }
        if !drawer {
            self.visible_side = side;
        }
        drawer || log
    }
    fn settings_confirmation(old: Side, new: Side) -> bool {
        matches!(
            (old, new),
            (Side::Settings(_), Side::Tool(Tool::Confirm))
                | (Side::Tool(Tool::Confirm), Side::Settings(_))
        )
    }
    fn keep_dns_list(old: Side, new: Side) -> bool {
        let local = |s| {
            matches!(
                s,
                Side::Tool(Tool::Dns | Tool::DnsDetails | Tool::DnsReset | Tool::Confirm)
            )
        };
        local(old)
            && local(new)
            && !matches!(
                (old, new),
                (Side::Tool(Tool::Confirm), Side::Tool(Tool::Confirm))
            )
    }
    fn move_to(&mut self, old: Side, new: Side, reduce: bool) {
        if new == old {
            return;
        }
        self.dragging = None;
        let keep_settings = Self::settings_confirmation(old, new);
        let keep_versions = self.updates.picker.is_some()
            && matches!(
                (old, new),
                (Side::Tool(Tool::Versions), Side::Tool(Tool::Confirm))
                    | (Side::Tool(Tool::Confirm), Side::Tool(Tool::Versions))
            );
        let reverse = self.drawer_slide.closing() && self.visible_side == new;
        self.drawer_slide.aim(new != Side::Off, Instant::now(), reduce);
        if !self.drawer_slide.closing() && !reverse {
            self.scrolls.borrow_mut().retain(|k, _| {
                !k.starts_with("side")
                    || (keep_settings && k == "side-settings")
                    || (keep_versions && k == "sideTool(Versions)")
                    || (Self::keep_dns_list(old, new) && k == "sideTool(Dns)")
            });
        }
        self.visible_side = if self.drawer_slide.closing() { old } else { new };
    }
    fn scroll(&self, id: &str) -> ScrollHandle {
        self.scrolls
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .clone()
    }
}
impl Ui {
    fn glass_style(&self) -> crate::glass_backdrop::Style {
        self.scene.glass_environment.choose(
            crate::glass_backdrop::Style::from_settings(&self.conf),
            self.flag("lowQuality") || self.flag("reduceMotion"),
        )
    }

    fn refresh_glass(&mut self, force: bool) -> bool {
        // The transparency switch can change independently of the OS color
        // scheme. Coalesce checks on the existing idle tick, never on a frame.
        if !force && self.scene.glass_checked.elapsed() < Duration::from_secs(3) {
            return false;
        }
        let state = crate::glass_backdrop::Environment::read();
        self.scene.glass_checked = Instant::now();
        std::mem::replace(&mut self.scene.glass_environment, state) != state
    }

    fn set_log(&mut self, open: bool, immediate: bool) {
        self.scene.dragging = None;
        self.scene.map_hover = Default::default();
        let skip = immediate || self.flag("reduceMotion") || self.flag("lowQuality");
        if open { self.scene.scroll("log-overlay").set_offset(point(px(0.), px(0.))); }
        self.scene.log_slide.aim(open, Instant::now(), skip);
    }
    fn scene_update(&mut self, w: &mut Window) -> bool {
        let now = Instant::now();
        if !w.is_window_active() {
            self.scene.dragging = None;
            self.scene.map_hover.hover(false, now);
            self.scene.split_hint = false;
            self.cancel_volume();
        }
        let muted = self.flag("reduceMotion");
        if muted || self.flag("lowQuality") {
            self.scene.lenses.get_mut().clear();
        }
        let wizard = self.side == Side::Tool(Tool::Welcome);
        let holiday = !wizard && self.flag("newYearAtmosphere");
        if holiday && !muted && self.page == Page::Home && w.is_visible() {
            self.scene.flight_start.get_or_insert(now);
        } else {
            self.scene.flight_start = None
        }
        let visible = w.is_visible() && !self.tray.as_ref().is_some_and(|t| t.parked());
        self.scene.meter.foreground(visible && w.is_window_active(), now);
        let immediate = !visible || muted || self.flag("lowQuality");
        let moving = self.scene.settle_layers(now, immediate, self.side);
        if !self.flag("mouseTrail") || muted || !visible {
            self.scene.trail.reset()
        }
        self.scene.pixel_scale = w.scale_factor();
        self.scene.trail.scale(w.scale_factor());
        let trail = self.scene.trail.active(now);
        self.scene.animating = visible
            && !muted
            && (trail
                || self.side == Side::Services
                    && (self.extra.working || self.tg_busy || self.busy || self.recovering)
                || holiday
                || !wizard
                    && self.page == Page::Home
                    && self.sample.points.iter().any(|p| p.moving.contains(&true))
                || wizard && self.scene.welcome.screen == 0);
        // A 125 ms idle poll would skip most of the opening animation. Only
        // transient layers and optical controls need display-paced updates.
        moving
    }
    fn services_state(&self) -> HomeServices {
        let updates = &self.scene.updates;
        HomeServices {
            vpn: self.vpn_active && !self.recovering,
            guarded: self.guard == Some(true),
            zapret: self.extra.active.is_some(),
            telegram: self.tg_owned,
            outside_z: self.outside_z(),
            outside_tg: self.outside_tg(),
            error: self.scene.health.zapret_failed || self.scene.health.telegram_failed,
            available: updates.checked
                && !updates.checking
                && updates.stop.is_none()
                && updates.available_count() > 0,
        }
    }
    fn pointer_input(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let target = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let down = target.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, _, app| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let _ = down.update(app, |v, cx| {
                        v.scene.audio.volume.focused = false;
                        if v.flag("mouseTrail") && !v.flag("reduceMotion") {
                            v.scene
                                .trail
                                .down((e.position.x.into(), e.position.y.into()), Instant::now());
                            cx.notify();
                        }
                    });
                });
                let wheel = target.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, w, app| {
                    if phase == DispatchPhase::Capture {
                        let _ = wheel.update(app, |v, cx| {
                            if v.scene.audio.volume.active() {
                                v.cancel_volume();
                                cx.notify();
                            }
                        });
                    }
                    if phase != DispatchPhase::Capture
                        || !e.modifiers.control
                        || e.modifiers.number_of_modifiers() != 1
                    {
                        return;
                    }
                    let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
                    let x = f32::from(e.position.x);
                    let y = f32::from(e.position.y);
                    let viewport = w.viewport_size();
                    if dy == 0.
                        || x < 281.
                        || x > f32::from(viewport.width) - 38.
                        || y < 181.
                        || y > f32::from(viewport.height) - 103.
                    {
                        return;
                    }
                    let _ = wheel.update(app, |v, cx| {
                        if v.page != Page::Editor
                            || v.side != Side::Off
                            || v.scene.visible_side != Side::Off
                            || v.scene.log_slide.present()
                            || v.scene.transfer.visible
                            || v.scene.mod_dialog.visible
                            || v.show_app_offer()
                        {
                            return;
                        }
                        v.editor_action(if dy > 0. { "ed-more" } else { "ed-less" });
                        cx.stop_propagation();
                        cx.notify()
                    });
                });
                let exit = target.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, app| {
                    if phase == DispatchPhase::Capture {
                        let _ = exit.update(app, |v, cx| {
                            v.scene.map_hover.hover(false, Instant::now());
                            if std::mem::take(&mut v.scene.split_hint) {
                                cx.notify()
                            }
                        });
                    }
                });
                let moving = target.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, app| {
                    if phase == DispatchPhase::Capture {
                        let _ = moving.update(app, |v, cx| v.drag_scroll(e, w, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, w, app| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = target
                            .update(app, |v, cx| v.finish_drag(Some(e.position.x.into()), w, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
    // GPUI may deliver the activation observer after a captured mouse-up.
    // Ask Windows which window owns this release. Cursor coordinates may
    // be outside the track, so testing the hovered window would be wrong.
    fn owns_release(w: &Window) -> bool {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let Some(RawWindowHandle::Win32(handle)) =
            HasWindowHandle::window_handle(w).ok().map(|x| x.as_raw())
        else {
            return false;
        };
        // SAFETY: compare opaque HWND values without accessing their contents.
        unsafe { GetForegroundWindow() == handle.hwnd.get() as _ }
    }
    // Captured mouse-up can produce a click even after another HWND took
    // focus. Check this window (including an auxiliary dialog), not its
    // parent process. Keyboard activation and touch taps have no mouse-up.
    fn accepts_click(event: &ClickEvent, w: &Window) -> bool {
        !matches!(event, ClickEvent::Mouse(_)) || Self::owns_release(w)
    }
    fn finish_drag(&mut self, x: Option<f32>, w: &Window, cx: &mut Context<Self>) {
        if self.scene.audio.volume.active() || (x.is_none() && self.scene.audio.volume.focused) {
            let release = x.filter(|_| w.is_window_active() && Self::owns_release(w));
            let level = release.map(|x| self.volume_at(x, w));
            if self.scene.audio.volume.finish(&mut self.conf, level) {
                self.save();
                self.preview(Sound::Click);
            }
            cx.notify();
        }
        self.scene.editor.dragging = false;
        if self.scene.dragging.take().is_some() {
            cx.notify();
        }
    }
    fn drag_scroll(&mut self, e: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.scene.leaving() {
            return;
        }
        let viewport = w.viewport_size();
        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
        let map = self.page == Page::Home
            && self.side == Side::Off
            && self.scene.visible_side == Side::Off
            && !self.scene.log_slide.present()
            && w.is_window_active()
            && x >= 0.
            && x < f32::from(viewport.width)
            && y >= 54.
            && y < f32::from(viewport.height) - 32.;
        if self.scene.map_hover.hover(map, Instant::now()) {
            cx.notify()
        }
        if self.flag("mouseTrail") && !self.flag("reduceMotion") {
            self.scene
                .trail
                .motion((e.position.x.into(), e.position.y.into()), Instant::now());
            if !self.scene.animating {
                cx.notify()
            }
        }
        if self.scene.audio.volume.active() {
            if w.is_window_active() && e.pressed_button == Some(MouseButton::Left) {
                let level = self.volume_at(x, w);
                self.scene.audio.volume.drag(level);
            } else {
                self.cancel_volume();
            }
            cx.notify();
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            if self.scene.dragging.take().is_some() {
                cx.notify();
            }
            self.scene.editor.dragging = false;
            return;
        }
        if self.scene.dragging.is_none() {
            self.drag_code(e.position, cx);
        }
        if let Some((h, origin, offset, factor, _)) = &self.scene.dragging {
            let v = (*offset - (f32::from(e.position.y) - *origin) * factor)
                .clamp(-f32::from(h.max_offset().y).abs(), 0.);
            h.set_offset(point(px(0.), px(v)));
            cx.notify()
        }
    }
}
impl Board<'_, '_, '_> {
    fn ink(&self, c: u32, opacity: f32) -> gpui::Rgba {
        rgba((self.color(c) << 8) | (255. * opacity.clamp(0., 1.)).round() as u32)
    }
    fn art_at(&mut self, x: f32, y: f32, w: f32, h: f32, name: &str, a: f32) {
        let icon = self
            .ui
            .art
            .get(name)
            .unwrap_or_else(|| &self.ui.art["Info"])
            .clone();
        self.add(
            img(icon)
                .object_fit(ObjectFit::Fill)
                .absolute()
                .top(px(y))
                .left(px(x))
                .w(px(w))
                .h(px(h))
                .opacity(a.clamp(0., 1.)),
        )
    }
    fn decorative(&mut self, x: f32, y: f32, w: f32, h: f32, c: u32, a: f32) {
        let key = format!("halo{c:06x}");
        self.art_at(x, y, w, h, &key, a)
    }
    fn settings_glyph(&mut self, x: f32, y: f32, side: f32) {
        let (asset, alpha) = if self.ui.flag("light") {
            ("gearLight", 1.)
        } else {
            ("inkSettingsIcon", 0.93)
        };
        self.art_at(x, y, side, side, asset, alpha);
    }
    fn glyph(&mut self, x: f32, y: f32, s: f32, name: &str, c: u32, a: f32) {
        let light = self.ui.flag("light");
        // Muted grey sprites lose their contrast on bright glass. Keep
        // their original paths and use the matching high-contrast ink.
        let mut alpha = a;
        let key = match (c, name) {
            (0x2656ff, "Layers" | "CircleCheck") => format!("choice{name}"),
            (0x2dd4bf, "Globe") | (0xa78bfa, "Shield") => format!("diag{name}"),
            _ => match c {
                ON_GLASS_BLUE => format!("ink{name}"),
                FG | 0xffffff | 0xe4e4e7 => format!("{}{name}", if light { "dark" } else { "ink" }),
                TEXT | GRAY => {
                    if light {
                        format!("light{name}")
                    } else {
                        alpha *= if c == TEXT { 0.90 } else { 0.86 };
                        format!("ink{name}")
                    }
                }
                0x1c2024 => format!("dark{name}"),
                _ => format!("accent{name}"),
            },
        };
        let key = if self.ui.art.contains_key(key.as_str()) {
            &key
        } else {
            name
        };
        self.art_at(x, y, s, s, key, alpha)
    }
    fn text_at(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        s: impl Into<SharedString>,
        fs: f32,
        c: u32,
        weight: FontWeight,
        align: TextAlign,
    ) {
        self.add(self.text_face(x, y, w, s, fs, c, weight, align))
    }
    fn text_face(
        &self,
        x: f32,
        y: f32,
        w: f32,
        s: impl Into<SharedString>,
        fs: f32,
        c: u32,
        weight: FontWeight,
        align: TextAlign,
    ) -> Div {
        let mut label = rect(x, y, w.max(1.), fs + 7.)
            .text_size(px(fs))
            .line_height(px(fs + 5.))
            .font_weight(weight)
            .text_color(rgb(self.color(c)))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis();
        if align == TextAlign::Center {
            label = label.text_center()
        } else if align == TextAlign::Right {
            label = label.text_right()
        }
        self.protect_text(label.child(s.into()))
    }

    // Only the main window paints pointer digits. Use the actual, clipped
    // text positions after layout, including nested scrolling and DPI.
    // In a stationary frame no collection or prepaint hooks are needed.
    fn protect_text(&self, label: Div) -> Div {
        let Some(regions) = self.trail_exclusions.clone() else {
            return label;
        };
        label.on_children_prepainted(move |children, win, _| {
            let clip = win.content_mask().bounds;
            let mut list = regions.borrow_mut();
            for child in children {
                let visible = child.intersect(&clip);
                if !visible.is_empty() {
                    // A digit is about 6 by 10 DIP, centred on one trail cell.
                    list.push(visible.dilate(px(5.)));
                }
            }
        })
    }

    fn add_text(&mut self, label: Div) {
        self.add(self.protect_text(label))
    }

    fn center(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        s: impl Into<SharedString>,
        fs: f32,
        c: u32,
        weight: FontWeight,
    ) {
        self.text_at(x, y, w, s, fs, c, weight, TextAlign::Center)
    }
    fn right(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        s: impl Into<SharedString>,
        fs: f32,
        c: u32,
        strong: bool,
    ) {
        self.text_at(
            x,
            y,
            w,
            s,
            fs,
            c,
            if strong {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            },
            TextAlign::Right,
        )
    }
    fn strong(&mut self, x: f32, y: f32, w: f32, s: impl Into<SharedString>, fs: f32, c: u32) {
        self.text_at(x, y, w, s, fs, c, FontWeight::BOLD, TextAlign::Left)
    }
    fn surface(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32, alpha: f32, border: u32) {
        if c == BG && r >= 13. && (20.0..=50.0).contains(&h) && alpha > 0.95 && border == LINE {
            self.recess(x, y, w, h, r);
            return;
        }
        if matches!(c, CARD | 0x28282a)
            && r >= 12.
            && alpha > 0.94
            && matches!(border, LINE | 0x393939)
        {
            self.glass_plate(x, y, w, h, r, true);
            return;
        }
        self.add(
            rect(x, y, w, h)
                .rounded(px(r))
                .bg(self.ink(c, alpha))
                .border_1()
                .border_color(rgb(self.color(border))),
        )
    }
    fn tile(&mut self, x: f32, y: f32, w: f32, h: f32, accent: u32, strength: f32) {
        self.glass_plate(x, y, w, h, 20., false);
        if accent != 0xffffff && strength > 0. && !self.ui.flag("lowQuality") {
            let key = format!("corner{accent:06x}");
            if self.ui.art.contains_key(key.as_str()) {
                let edge = (h - 2.).min(110.).min(w - 2.);
                self.art_at(x + 1., y + h - edge - 1., edge, edge, &key, strength);
            }
        }
    }
    fn switch_at(&mut self, x: f32, y: f32, w: f32, h: f32, on: bool, key: &str) {
        self.lens_switch(x, y, w, h, on, key);
    }
    fn with_hint(&mut self, hit: Stateful<Div>, k: &str) -> Stateful<Div> {
        self.hint_and_response(hit, k, None)
    }
    fn hint_and_response(&mut self, hit: Stateful<Div>, k: &str, action: Option<u64>) -> Stateful<Div> {
        let reactions = self.switches.2.clone();
        if k == "split-help" {
            return hit.on_hover(self.cx.listener(move |v, over: &bool, win, cx| {
                if let Some(id) = action {
                    reactions.borrow_mut().hover(id, *over, Instant::now());
                    win.refresh();
                }
                if *over && v.flag("soundsEnabled") {
                    v.play(Sound::Hover)
                }
                let show = *over && v.side == Side::Routing;
                if v.scene.split_hint != show {
                    v.scene.split_hint = show;
                    cx.notify()
                }
            }));
        }
        let hint: Option<(Option<&'static str>, SharedString)> = if let Some(country) = k
            .strip_prefix("country")
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|i| self.ui.sample.points.get(i))
        {
            Some((Some("Соединения по TCP"), country.label().into()))
        } else if k == "speed" && !self.ui.scene.meter.busy() && !self.ui.recovering
            && !self.ui.vpn_active && self.ui.guard.is_none()
        {
            let ui = self.ui;
            let info = if !ui.scene.meter.guard_checked {
                "Сначала проверим состояние блокировки."
            } else if ui.flag("reduceMotion") {
                "В экономном режиме скорость измеряется только по кнопке."
            } else {
                "Windows не подтвердила состояние блокировки. Автозамер приостановлен. Нажмите для ручной проверки."
            };
            let title = if ui.port.is_some() {
                "Замер через SOCKS5"
            } else {
                "Замер через системное подключение"
            };
            Some((Some(title), info.into()))
        } else if k == "map-legend" {
            Some((Some("Что показывает карта"), "Зелёные линии показывают соединения с физического адаптера, синие ведут к серверу VPN. У остальных маршрут не подтверждён.".into()))
        } else if k == "tg-tile" {
            Some((Some("TgWsProxy"), format!("{}\nДействия по правому клику или Shift+F10.", self.ui.switch_label("tg").0).into()))
        } else if k == "services" {
            let state = self.ui.services_state().text();
            let summary = if state.foreign { state.tooltip } else { state.note };
            Some((Some(state.title), format!("{summary}\nДействия по правому клику или Shift+F10.").into()))
        } else {
            rich_hint(k)
                .map(|(title, msg)| (Some(title), msg.into()))
                .or_else(|| self.ui.hint(k).map(|msg| (None, msg.into())))
        };
        let hit = if let Some((title, message)) = hint {
            let face = self.ui.scene.text_face;
            let light = self.ui.flag("light");
            Hint::attach(hit, title, message, face, light, self.quiet_glass())
        } else {
            hit
        };
        // A newly opened page can paint a hovered control before its first
        // mouse move. GPUI's style tracker may then miss the first departure
        // into empty space. The hover listener also follows layout changes.
        hit.on_hover(self.cx.listener(move |v, over: &bool, win, _| {
            if let Some(id) = action {
                reactions.borrow_mut().hover(id, *over, Instant::now());
            }
            if *over && v.flag("soundsEnabled") {
                v.play(Sound::Hover)
            }
            win.refresh();
        }))
    }
    fn hit_round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, k: impl Into<String>) {
        let face = Face::new(x, y, w, h);
        self.hit_face(face, face, r, k)
    }
    // A row owns the wash behind both lines and the trailing controls.
    // Only the leading section is clickable here. Buttons and switches retain
    // their own hover, press, keyboard and right-click behaviour.
    fn hit_row(&mut self, x: f32, y: f32, width: f32, height: f32, pick_width: f32, key: impl Into<String>) {
        self.hit_face(
            Face::new(x, y, pick_width.min(width), height),
            Face::new(x + 3., y + 2.5, width - 6., height - 5.),
            15., key,
        );
    }
    fn hit_face(&mut self, pick: Face, face: Face, r: f32, k: impl Into<String>) {
        self.action_region(pick, face, r, k.into(), None);
    }
    fn hit_choice(&mut self, name: &str, rail: Face, pick: Face, face: Face, k: impl Into<String>) {
        let anchor = (self.actions.rail(name), face.x - rail.x, face.w);
        self.action_region(pick, face, face.radius(), k.into(), Some(anchor));
    }
    fn action_region(&mut self, pick: Face, face: Face, r: f32, k: String, anchor: Option<(u64, f32, f32)>) {
        let r = r.min(face.radius()).max(0.);
        let id = self.actions.next(&k);
        let element = ElementId::NamedInteger("action".into(), id);
        let response = self.interaction(id);
        let hit = rect(pick.x, pick.y, pick.w, pick.h)
            .rounded(px(r.min(pick.radius())))
            .id(element)
            .cursor_pointer();
        // Windows consults every hitbox under the pointer for native caption
        // dragging. Stop at caption buttons, but keep wheel events in lists.
        let hit = if self.actions.is_header() || (self.child.is_some() && pick.y < 52.) {
            hit.occlude()
        } else {
            hit.block_mouse_except_scroll()
        };
        // Keep generous pointer bounds separate from the painted surface.
        // Hover, active and the moving glint use the same face as the icon.
        // The menu owns a single highlight. Keep keyboard navigation
        // visible until the pointer actually moves to another action.
        let menu = k.strip_prefix("service-action:")
            .and_then(|action| POWER_ROWS.iter().position(|row| *row == action));
        let hit = if let Some(index) = menu {
            hit.on_mouse_move(self.cx.listener(move |v, _: &MouseMoveEvent, _, cx| {
                if v.scene.flow.menu.is_some() && v.scene.flow.menu_focus.pointer(index, true) {
                    cx.notify()
                }
            }))
            .on_hover(self.cx.listener(move |v, over: &bool, _, cx| {
                if v.scene.flow.menu.is_some() {
                    if *over && v.flag("soundsEnabled") {
                        v.play(Sound::Hover);
                    }
                    if v.scene.flow.menu_focus.pointer(index, *over) {
                        cx.notify()
                    }
                }
            }))
        } else {
            let hint_key = if k == "services" && face.h == 82. { "tg-tile" } else { &k };
            self.hint_and_response(hit, hint_key, Some(id))
        };
        let hit = self.respond_to_press(hit, id, pick, anchor);
        let paused = k == "speed" && (self.ui.busy || self.ui.recovering || self.ui.scene.meter.busy()
            || !self.ui.scene.meter.guard_checked || self.ui.guard == Some(true) && !self.ui.vpn_active);
        let ink = self.actions.take_ink(id);
        let hit = if !paused && let Some(layer) = self.reaction_layer(face, r, response, anchor.is_some(), menu.is_some()) {
            // Insert light after the glass and before the fixed label/icon.
            // The transparent input surface remains at its original bounds.
            let index = ink.unwrap_or(self.els.len()).min(self.els.len());
            self.els.insert(index, layer.into_any_element());
            if !self.quiet_glass() && anchor.is_none() && menu.is_none() && r >= 11.
                && (22.0..=340.).contains(&face.w) && (22.0..=54.).contains(&face.h) {
                hit.on_mouse_move(|_, win, _| win.refresh())
            } else {
                hit
            }
        } else {
            hit
        };
        let hit = if matches!(k.as_str(), "services" | "service-run" | "service-menu") {
            hit.on_mouse_down(
                MouseButton::Right,
                self.cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.show_power_menu(e.position.x.into(), e.position.y.into());
                    cx.stop_propagation();
                    cx.notify()
                }),
            )
        } else {
            hit
        };
        let changes = self.switches.2.clone();
        if let Some(child) = self.child.clone() {
            self.add(hit.on_click(move |event, w, cx| {
                if (matches!(event, ClickEvent::Mouse(_)) && changes.borrow().cancelled())
                    || !Ui::accepts_click(event, w) {
                    return;
                }
                let _ = child.update(cx, |v, cx| {
                    v.action(&k, w, cx);
                    cx.notify()
                });
            }))
        } else {
            let main_layer = matches!(self.switch_scope, "main" | "drawer");
            self.add(hit.on_click(self.cx.listener(move |v, event, win, cx| {
                let allowed = if main_layer {
                    !v.scene.leaving() && Ui::owns_release(win)
                } else {
                    Ui::accepts_click(event, win)
                };
                if !allowed || (matches!(event, ClickEvent::Mouse(_)) && changes.borrow().cancelled()) {
                    return;
                }
                v.click(&k, win, cx);
                cx.notify()
            })))
        }
    }
    fn noise(&mut self) {
        if self.ui.flag("noTexture") || self.ui.flag("lowQuality") {
            return;
        }
        let welcome = self.ui.side == Side::Tool(Tool::Welcome);
        let mut area = if welcome {
            rect(0., 0., self.width, self.height)
        } else {
            rect(0., 54., self.width, self.height - 86.)
        }
        .overflow_hidden();
        let mut y = 0.;
        while y < self.height - if welcome { 0. } else { 86. } {
            let mut x = 0.;
            while x < self.width {
                area = area.child(
                    img(self.ui.art["noise"].clone())
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(512.))
                        .h(px(512.))
                        .opacity(0.013),
                );
                x += 512.;
            }
            y += 512.;
        }
        self.add(area)
    }
    fn winter_decor(&mut self) {
        let w = self.width;
        let h = self.height;
        let t = if self.ui.flag("reduceMotion") {
            4.
        } else {
            self.ui.scene.started.elapsed().as_secs_f32()
        };
        let tau = std::f32::consts::TAU;
        let count = (w / 130.).round().max(1.) as usize;
        let segment = w / count as f32;
        let drop = -34. * (1. - (t / 0.9).min(1.)).powi(3);
        let sag = (w * 0.011).clamp(6., 10.);
        let y = |k: f32| drop + 3. + 4. * sag * k * (1. - k);
        let colors = [0xef4444, 0x22c55e, 0xeab308, 0x3b82f6];
        for i in 0..count {
            self.art_at(i as f32 * segment, drop, segment, 16., "wire", 1.);
            self.panel(
                i as f32 * segment - 2.6,
                drop + 0.4,
                5.2,
                5.2,
                2.6,
                0x2a2a30,
            );
            self.panel(i as f32 * segment - 1.6, drop + 1.3, 1.8, 1.8, 1., 0x8c8c8e);
            let per = (segment / 44.).round().max(2.) as usize;
            for k in 0..per {
                let j = i * per + k;
                let frac = (k as f32 + 0.5) / per as f32;
                let x = (i as f32 + frac) * segment;
                let y = y(frac);
                self.panel(x - 1.8, y - 0.5, 3.6, 4., 0.8, 0x2a2a30);
                let a = ((t - 0.45 - 1.1 * x / w) / 0.32).clamp(0., 1.);
                let intensity = (0.60 + 0.4 * (t * 2.35 + 1.7 * j as f32).sin()) * a;
                self.decorative(x - 14., y - 6., 28., 28., colors[j % 4], intensity * 0.65);
                self.art_at(
                    x - 4.,
                    y + 2.5,
                    8.,
                    11.,
                    &format!("bulb{}", j % 4),
                    intensity,
                );
            }
        }
        for i in 0..2 {
            let x = if i == 0 { 13. } else { w - 13. };
            let a = ((t - 0.7 - i as f32 * 0.18) / 1.1).clamp(0., 1.);
            let length = if i == 0 { 56. } else { 76. } * (1. - (1. - a).powi(3));
            let x1 = x + (t * tau / if i == 0 { 3.4 } else { 4.1 } + i as f32 * 1.9).sin() * 2.2;
            let y0 = y(13. / segment);
            self.add(
                canvas(
                    |_, _, _| (),
                    move |b, _, win, _| {
                        let mut line = PathBuilder::stroke(px(0.8));
                        line.move_to(point(b.origin.x + px(x), b.origin.y + px(y0)));
                        line.line_to(point(b.origin.x + px(x1), b.origin.y + px(y0 + length)));
                        if let Ok(p) = line.build() {
                            win.paint_path(p, rgba(0xa1a1aac0));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
            self.panel(x1 - 2.6, y0 + length - 0.8, 5.2, 3.5, 1., 0xca8a04);
            self.art_at(x1 - 9., y0 + length, 18., 18., &format!("ball{}", i * 2), a)
        }
        let count = ((w * h / 630000.) * 90.).round().min(240.) as usize;
        let light = self.ui.flag("light");
        for i in 0..count {
            let seed = |salt: u32| {
                let v = (i as u32 + salt).wrapping_mul(2654435761);
                let n = (v ^ (v >> 16)).wrapping_mul(2246822519);
                (n >> 8) as f32 / 16777216.
            };
            let a = ((t - 1.6 * (i as f32 * 0.381966).fract()) * 2.).clamp(0., 1.);
            let layer = if seed(390) > 0.88 {
                2
            } else if seed(390) > 0.6 {
                1
            } else {
                0
            };
            let r = ([1.2, 2., 3.4][layer] + seed(47) * [0.6, 0.8, 1.1][layer]) * a;
            let v = [18., 35., 60.][layer] + seed(95) * [12., 15., 25.][layer];
            let y = (seed(113) * h + v * t).rem_euclid(h + 12.) - 6.;
            let x = (seed(33) * w + (t * 0.86 + seed(67) * tau).sin() * 10. + t * 5.)
                .rem_euclid(w + 8.)
                - 4.;
            let c = if light {
                [0x9db6f22e, 0x7fa2f052, 0x60a5fa77][layer]
            } else {
                [0xe4eeff28, 0xeef4ff68, 0xffffffb0][layer]
            };
            if light {
                self.add(
                    rect(x - r, y - r, 2. * r, 2. * r)
                        .rounded(px(r))
                        .bg(rgba(c)),
                );
            } else {
                self.art_at(
                    x - r,
                    y - r,
                    2. * r,
                    2. * r,
                    "flake",
                    [0.47, 0.69, 0.94][layer],
                );
            }
        }
    }
}

impl Board<'_, '_, '_> {
    fn mouse_trail(&mut self) {
        if !self.ui.flag("mouseTrail") || self.ui.flag("reduceMotion") {
            return;
        }
        let tiles = self.ui.scene.trail.frame(
            Instant::now(),
            self.ui.scene.started.elapsed().as_secs_f32(),
            self.ui.flag("light"),
            self.width,
            self.height,
        );
        if tiles.is_empty() {
            return;
        }
        let Some(regions) = self.trail_exclusions.clone() else {
            return;
        };
        self.add(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    let size = px(9.5);
                    let mut face = font("Consolas");
                    face.weight = FontWeight::BOLD;
                    let glyphs = ["0", "1", "·"].map(|s| {
                        let run = TextRun {
                            len: s.len(),
                            font: face.clone(),
                            ..Default::default()
                        };
                        let line = win.text_system().shape_line(s.into(), size, &[run], None);
                        let run = line.runs.first()?;
                        Some((run.font_id, run.glyphs.iter().next()?.id))
                    });
                    let protected = regions.borrow();
                    for t in tiles {
                        let at = bounds.origin + point(px(t.x), px(t.y));
                        if protected.iter().any(|area| area.contains(&at)) {
                            continue;
                        }
                        if let Some((face, glyph)) = glyphs[t.index] {
                            let _ = win.paint_glyph(
                                bounds.origin + point(px(t.x - 2.6), px(t.y + 3.1)),
                                face,
                                glyph,
                                size,
                                rgba(t.color).into(),
                            );
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }
}
