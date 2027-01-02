// UI state is confined to the window. Mouse input is captured once per
// window, so leaving a small track still releases the same gesture.
use crate::glass_switch::{
    HEIGHT as SWITCH_HEIGHT, TRACK as SWITCH_WIDTH, TRAVEL as SWITCH_TRAVEL,
};
#[derive(Clone, Default)]
struct SwitchPanel(
    std::rc::Rc<std::cell::RefCell<crate::glass_switch::Switches>>,
    std::rc::Rc<std::cell::RefCell<SwitchKeys>>,
    std::rc::Rc<std::cell::RefCell<crate::glass_interaction::Reactions>>,
);

// Only painted tracks can receive keyboard focus. A long GPUI scroller
// still lays out out-of-view rows, so a plain tab index is not sufficient.
#[derive(Default)]
struct SwitchKeys {
    previous: Vec<(String, FocusHandle)>,
    visible: Vec<(String, FocusHandle)>,
}
impl SwitchKeys {
    fn begin(&mut self) {
        self.previous.clear();
        std::mem::swap(&mut self.visible, &mut self.previous);
    }
    fn handle(&self, id: &str, cx: &App) -> FocusHandle {
        self.previous
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, h)| h.clone())
            .unwrap_or_else(|| cx.focus_handle())
    }
    fn has(&self, handle: &FocusHandle) -> bool {
        self.visible.iter().any(|(_, h)| h == handle)
    }
    fn step(&self, window: &Window, back: bool) -> Option<FocusHandle> {
        let current = self.visible.iter().position(|(_, h)| h.is_focused(window));
        let next = crate::glass_switch::tab_target(self.visible.len(), current, back)?;
        Some(self.visible[next].1.clone())
    }
}

#[derive(Clone)]
struct SwitchTarget {
    owner: WeakEntity<Ui>,
    child: Option<WeakEntity<AuxUi>>,
}
impl SwitchTarget {
    fn send(&self, action: &str, w: &mut Window, cx: &mut App) {
        if let Some(child) = &self.child {
            let _ = child.update(cx, |v, cx| {
                if !v.waiting_for_restore {
                    v.action(action, w, cx);
                    cx.notify()
                }
            });
        } else {
            let _ = self.owner.update(cx, |v, cx| {
                if !v.switch_locked(action) {
                    v.click(action, w, cx);
                    cx.notify()
                }
            });
        }
    }
}

impl SwitchPanel {
    fn begin(&self, w: &Window) -> Self {
        self.0.borrow_mut().start_frame(w.is_window_active());
        self.1.borrow_mut().begin();
        self.2.borrow_mut().begin(w.is_window_active());
        self.clone()
    }
    fn cancel(&self, w: &mut Window) {
        if self.0.borrow_mut().cancel() {
            w.refresh()
        }
    }
    fn keys(&self, allow_tab: bool) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + use<> {
        let panel = self.clone();
        move |e, w, cx| {
            let key = &e.keystroke;
            if key.key == "escape" && panel.2.borrow_mut().cancel() {
                w.refresh();
                // The existing dialog or drawer escape handler still runs.
            }
            if key.key == "escape" && panel.0.borrow().active() {
                panel.cancel(w);
            } else if allow_tab
                && key.key == "tab"
                && key.modifiers.number_of_modifiers() == u8::from(key.modifiers.shift)
            {
                let Some(next) = panel.1.borrow().step(w, key.modifiers.shift) else {
                    return;
                };
                panel.cancel(w);
                next.focus(w, cx);
            } else {
                return;
            }
            w.prevent_default();
            cx.stop_propagation();
        }
    }
    fn events(self, target: SwitchTarget, root: FocusHandle) -> impl IntoElement + use<> {
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                // A tab, filter, modal or a scroll can hide the focused row.
                // Restore keyboard access to the window even when this was
                // the last available switch. Never override a newer focus.
                let nav = self.1.borrow();
                if let Some((_, lost)) = nav.previous.iter().find(|(_, h)| h.is_focused(window))
                    && !nav.has(lost)
                {
                    let lost = lost.clone();
                    window.defer(cx, move |w, cx| {
                        if lost.is_focused(w) {
                            root.focus(w, cx)
                        }
                    });
                }
                drop(nav);
                let motion = self.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, _| {
                    if phase != DispatchPhase::Capture || !motion.0.borrow().active() {
                        return;
                    }
                    if !w.is_window_active() || e.pressed_button != Some(MouseButton::Left) {
                        motion.cancel(w);
                    } else {
                        motion
                            .0
                            .borrow_mut()
                            .track((e.position.x.into(), e.position.y.into()), Instant::now());
                        w.refresh();
                    }
                });
                let wheel = self.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture {
                        wheel.cancel(w)
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, w, cx| {
                    if phase != DispatchPhase::Capture
                        || e.button != MouseButton::Left
                        || !self.0.borrow().active()
                    {
                        return;
                    }
                    if !w.is_window_active() || !Ui::owns_release(w) {
                        self.cancel(w);
                        return;
                    }
                    let action = self
                        .0
                        .borrow_mut()
                        .release((e.position.x.into(), e.position.y.into()), Instant::now());
                    w.refresh();
                    // Do not swallow mouse-up. GPUI still needs to clear its
                    // pending mouse-down. Mouse clicks below are deliberately inert.
                    if let Some(key) = action {
                        target.send(&key, w, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}
impl Ui {
    fn switch_locked(&self, action: &str) -> bool {
        let action = action.strip_prefix("tray:").unwrap_or(action);
        let service_busy = self.scene.flow.start.is_some() || self.scene.flow.stopping.is_some();
        match action {
            "toggle-z" => service_busy || self.extra.working || self.outside_z(),
            "runtg" => service_busy || self.tg_busy || self.outside_tg(),
            "switchvpn" => service_busy || self.busy || self.recovering,
            _ => false,
        }
    }
}
impl Board<'_, '_, '_> {
    fn switch_target(&self) -> SwitchTarget {
        SwitchTarget {
            owner: self.cx.weak_entity(),
            child: self.child.clone(),
        }
    }
    fn finish_switches(&mut self, root: &FocusHandle) {
        self.switches.0.borrow_mut().finish_frame(self.draw_time);
        self.switches.2.borrow_mut().finish();
        self.add(self.switches.response_events());
        if self.switch_count > 0 || !self.switches.1.borrow().previous.is_empty() {
            self.add(
                self.switches
                    .clone()
                    .events(self.switch_target(), root.clone()),
            );
        }
    }
    fn switch_front(&self) -> bool {
        let u = self.ui;
        match self.switch_scope {
            "blocked" => false,
            "tray" | "aux" => true,
            _ if u.show_app_offer() || u.scene.flow.menu.is_some() => false,
            _ if u.scene.mod_dialog.visible => self.switch_scope == "mod",
            _ if u.scene.transfer.visible => self.switch_scope == "transfer",
            _ if u.side == Side::Tool(Tool::Welcome) => self.switch_scope == "main",
            _ if u.scene.visible_side != Side::Off => {
                self.switch_scope == "drawer" && u.side == u.scene.visible_side
            }
            _ => self.switch_scope == "main" && !u.scene.log_slide.present(),
        }
    }
    // Paint the rail inside the larger hit target. The pressure spring
    // hands feedback over to the lens without a second animation clock.
    fn rail_highlight(
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        light: bool,
        press: f32,
    ) -> Stateful<Div> {
        let color = if light { 0x095b9e00 } else { 0xd8f3ff00 };
        let amount = 1. - press.clamp(0., 1.);
        let fill = rgba(color | (amount * 26.).round() as u32);
        let edge = rgba(color | (amount * 83.).round() as u32);
        rect(left, top, width, height)
            .id("rail-highlight")
            .rounded(px(height * 0.5))
            .group_hover("glass-rail", move |s| {
                s.bg(fill).border_1().border_color(edge)
            })
    }
    fn optical_lens(
        &mut self,
        left: f32,
        top: f32,
        kw: f32,
        kh: f32,
        pose: crate::glass_switch::Pose,
        unit: f32,
        alpha: f32,
        sheet: &str,
    ) {
        let light = self.ui.flag("light");
        let low = self.ui.flag("lowQuality");
        let (col, row, mix) = pose.optics();
        // Each cell has a two-texel transparent gutter. Crop the optical
        // layer alone. Translation, shape and travel remain continuous.
        let layer = |row: usize, weight: f32| {
            let sx = kw / 122.;
            let sy = kh / 78.;
            img(glass_art(sheet, light))
                .absolute()
                .left(px(-(2. + col as f32 * 126.) * sx))
                .top(px(-(2. + row as f32 * 82.) * sy))
                .w(px(1638. * sx))
                .h(px(410. * sy))
                .object_fit(ObjectFit::Fill)
                .opacity(weight)
        };
        let mut knob = rect(left, top, kw, kh)
            .overflow_hidden()
            .opacity(alpha)
            .child(layer(row, 1.));
        if mix > 0. && row < 4 {
            knob = knob.child(layer(row + 1, mix))
        }
        if pose.press > 0.01 && !low {
            self.add(
                rect(left, top, kw, kh)
                    .rounded(px(kh * 0.5))
                    .shadow(vec![BoxShadow {
                        inset: false,
                        color: rgba(0x00143100 | (37. * pose.press.min(1.)) as u32).into(),
                        offset: point(px(0.), px(7. * unit)),
                        blur_radius: px(19. * unit),
                        spread_radius: px(0.),
                    }]),
            );
        }
        // A clear lens can merge with the inactive end of a dark track.
        // Leave the resting artwork untouched, even during spring settling.
        if pose.press > 0.01 {
            let color = if light { 0x10487900 } else { 0xdcf5ff00 };
            let strength = pose.press.min(1.);
            knob = knob.child(
                rect(0., 0., kw, kh)
                    .rounded(px(kh * 0.5))
                    .bg(rgba(color | (strength * 15.).round() as u32))
                    .border_1()
                    .border_color(rgba(color | (strength * 83.).round() as u32)),
            );
        }
        self.add(knob);
    }
    fn lens_switch(&mut self, x: f32, y: f32, w: f32, h: f32, on: bool, key: &str) {
        // Routing's master switch changes action when checked. Its identity
        // does not change, even if the user's last mode was “except”.
        let id = match key {
            "route:all" | "route:except" | "route:only" => "split-mode",
            _ => key,
        };
        self.switch_for(x, y, w, h, on, key, id);
    }
    fn switch_for(&mut self, x: f32, y: f32, w: f32, h: f32, on: bool, key: &str, item: &str) {
        let u = self.ui;
        let light = u.flag("light");
        let low = u.flag("lowQuality");
        let visible = self.switch_front();
        let locked = key.is_empty() || u.switch_locked(key);
        let id = format!("switch/{}/{item}", self.switch_scope);
        let unit = (w / SWITCH_WIDTH).min(h / SWITCH_HEIGHT);
        let tw = SWITCH_WIDTH * unit;
        let th = SWITCH_HEIGHT * unit;
        let tx = x + (w - tw) * 0.5;
        let ty = y + (h - th) * 0.5;
        let pose = if locked || !visible {
            crate::glass_switch::Pose::rest(on)
        } else {
            self.switches.0.borrow_mut().frame(
                &id,
                key,
                on,
                self.draw_time,
                low || u.flag("reduceMotion"),
            )
        };
        self.animate_lens |= pose.moving;
        let alpha = if locked { 0.52 } else { 1. };
        if low && pose.press == 0. {
            self.glass(tx, ty, tw, th, if on { "on" } else { "off" }, alpha);
        } else {
            self.add(
                rect(tx, ty, tw, th)
                    .rounded(px(th * 0.5))
                    .bg(rgb(pose.color(light)))
                    .opacity(alpha),
            );

            let kw = unit * 81. * pose.scale();
            let kh = unit * 51. * pose.scale();
            let left = tx + unit * (45. + SWITCH_TRAVEL * pose.position) - kw * 0.5;
            let top = ty + (th - kh) * 0.5;
            self.optical_lens(left, top, kw, kh, pose, unit, alpha, "switchLens");
        }
        if !visible || locked {
            return;
        }
        self.switch_count += 1;
        let panel = self.switches.clone();
        let callbacks = self.switch_target();
        let (press, release) = (key.to_string(), key.to_string());
        let stroke = if light { 0x005fad } else { 0x85d4ff };
        let focus = panel.1.borrow().handle(&id, self.cx);
        let painted = panel.1.clone();
        let painted_key = (id.clone(), focus.clone());
        let hit = rect(x - 2., y - 3., w + 4., h + 6.)
            .id(SharedString::from(id.clone()))
            .rounded(px(h / 2. + 3.))
            .block_mouse_except_scroll()
            .track_focus(&focus)
            .group("glass-rail")
            .child(Self::rail_highlight(
                tx - x + 2.,
                ty - y + 3.,
                tw,
                th,
                light,
                pose.press,
            ))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        if w.content_mask().bounds.contains(&bounds.center()) {
                            painted.borrow_mut().visible.push(painted_key)
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .focus_visible(move |s| s.border_2().border_color(rgb(stroke)))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |e, w, cx| {
                panel.0.borrow_mut().begin(
                    &id,
                    &press,
                    on,
                    (e.position.x.into(), e.position.y.into()),
                    unit * SWITCH_TRAVEL,
                    Instant::now(),
                );
                w.prevent_default();
                w.refresh();
                cx.stop_propagation();
            });
        let hit = self.with_hint(hit, key);
        let input = self.switches.clone();
        self.add(hit.on_click(move |e, w, cx| {
            if matches!(e, ClickEvent::Keyboard(_) | ClickEvent::Touch(_))
                && !input.0.borrow().active()
            {
                let keyboard = matches!(e, ClickEvent::Keyboard(_));
                if keyboard && !input.1.borrow().has(&focus) {
                    return;
                }
                callbacks.send(&release, w, cx);
                if keyboard {
                    focus.focus(w, cx)
                }
            }
        }));
    }
}
