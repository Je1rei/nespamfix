// Input, timing and paint stay independent. In particular, mouse-up must be
// observed even when it happens over another element, over a different HWND,
// or between two GPU frames. Commands still go through GPUI's click dispatch.
use crate::glass_interaction::{LensPose, Response};

impl SwitchPanel {
    fn response_events(&self) -> impl IntoElement + use<> {
        let changes = self.2.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let scroll = changes.clone();
                window.on_mouse_event(move |_: &ScrollEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture && scroll.borrow_mut().cancel() {
                        w.refresh();
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture
                        && e.button == MouseButton::Left
                        && changes.borrow_mut().release(Instant::now())
                    {
                        w.refresh();
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

impl Board<'_, '_, '_> {
    fn quiet_glass(&self) -> bool {
        self.ui.flag("reduceMotion") || self.ui.flag("lowQuality")
    }

    // Mark the boundary between the material and its content. A matching
    // input region can then insert light behind the text and icons.
    fn mark_ink(&mut self, key: &str) {
        self.actions.before_ink(key, self.els.len());
    }

    fn interaction(&mut self, id: u64) -> Response {
        let pose = self
            .switches
            .2
            .borrow_mut()
            .response(id, self.draw_time, self.quiet_glass());
        self.animate_lens |= pose.moving;
        pose
    }

    /// Keep a single atlas entry throughout a press, even if the temporarily
    /// enlarged face crosses an aspect-ratio threshold.
    fn action_glass(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        primary: bool,
        opacity: f32,
        key: &str,
    ) -> Face {
        let base = Face::new(x, y, w, h);
        let face = if self.quiet_glass() || key.is_empty() {
            base
        } else {
            self.interaction(self.actions.peek(key)).raise(base)
        };
        let name = crate::glass_motion::control(w, h, primary);
        self.glass(face.x, face.y, face.w, face.h, name, opacity);
        if !key.is_empty() {
            self.actions.before_ink(key, self.els.len());
        }
        face
    }

    fn respond_to_press(
        &self,
        hit: Stateful<Div>,
        id: u64,
        pick: Face,
        anchor: Option<(u64, f32, f32)>,
    ) -> Stateful<Div> {
        let changes = self.switches.2.clone();
        let held = changes.borrow().holding(id);
        let hit = hit.on_mouse_down(MouseButton::Left, move |_, w, _| {
            let now = Instant::now();
            let mut changes = changes.borrow_mut();
            changes.down(id, now);
            if let Some((group, offset, width)) = anchor {
                changes.preview(group, offset, width, now);
            }
            w.refresh();
        });
        if !held {
            return hit;
        }
        // The layout pass gives us final coordinates, after any drawer
        // translation. A drag out and back uses the original pick rectangle.
        let changes = self.switches.2.clone();
        hit.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    if changes.borrow_mut().inside(
                        id,
                        bounds.contains(&window.mouse_position()),
                        Instant::now(),
                    ) {
                        window.refresh();
                    }
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, _| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let mut changes = changes.borrow_mut();
                        let changed = if e.pressed_button == Some(MouseButton::Left) {
                            changes.inside(id, bounds.contains(&e.position), Instant::now())
                        } else {
                            changes.cancel()
                        };
                        if changed {
                            w.refresh();
                        }
                    });
                },
            )
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .w(px(pick.w))
            .h(px(pick.h)),
        )
    }

    fn reaction_layer(
        &self,
        face: Face,
        r: f32,
        response: Response,
        dense: bool,
        menu: bool,
    ) -> Option<Div> {
        let quiet = self.quiet_glass();
        let light = self.ui.flag("light");
        let p = response.press.clamp(0., 1.);
        let h = if menu {
            0.
        } else {
            response.hover.clamp(0., 1.)
        };
        if h == 0. && p == 0. {
            return None;
        }
        if dense {
            // The moving lens is the only raised contour on this rail.
            // A diffuse wash inside the item acknowledges the initial touch.
            let halo = if light { "halo3b82f6" } else { "halocbd5e1" };
            let lift = 0.135 * h + 0.19 * p;
            return Some(
                rect(face.x, face.y, face.w, face.h)
                    .rounded(px(r))
                    .overflow_hidden()
                    .child(
                        img(self.ui.art[halo].clone())
                            .object_fit(ObjectFit::Fill)
                            .absolute()
                            .left(px(0.))
                            .top(px(0.))
                            .w(px(face.w))
                            .h(px(face.h))
                            .opacity(lift),
                    ),
            );
        }
        let grow = !quiet && !menu && face.h >= 22. && face.h <= 54. && face.w >= 22.;
        let shape = if grow { response.raise(face) } else { face };
        let radius = (r + (shape.h - face.h) * 0.5).min(shape.radius());
        let hover = if light { 0x2266a3 } else { 0xe4f6ff };
        let amount = if light { 0.071 } else { 0.082 };
        let mut layer = rect(shape.x, shape.y, shape.w, shape.h)
            .rounded(px(radius))
            .bg(self.ink(hover, h * amount * (1. - 0.48 * p)));
        if p > 0. {
            // Light within the rim, deeper tint on its far side. The label
            // remains sharp and fixed at the optical centre of the base face.
            let (top, bottom, rim) = if light {
                (0xffffff, 0x124b94, 0x27659e)
            } else {
                (0xc7efff, 0x00264a, 0xa2e6ff)
            };
            layer = layer.child(
                rect(0., 0., shape.w, shape.h)
                    .rounded(px(radius))
                    .bg(linear_gradient(
                        173.,
                        linear_color_stop(self.ink(top, p * 0.20), 0.),
                        linear_color_stop(self.ink(bottom, p * 0.24), 1.),
                    ))
                    .border_1()
                    .border_color(self.ink(rim, p * 0.33)),
            );
        }
        if quiet
            || menu
            || r < 11.
            || !(22.0..=340.).contains(&face.w)
            || !(22.0..=54.).contains(&face.h)
        {
            return Some(layer);
        }
        Some(
            layer.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, win, _| {
                        if !win.is_window_active() {
                            return;
                        }
                        let pointer = win.mouse_position();
                        let dx = f32::from(pointer.x - bounds.origin.x) / shape.w - 0.5;
                        let dy = f32::from(pointer.y - bounds.origin.y) / shape.h - 0.5;
                        let gain = h * (1. + p * 0.6);
                        for (angle, offset) in [(90., dx), (180., dy)] {
                            let [start, end] = crate::glass_motion::sheen_axis(offset, light).map(
                                |[r, g, b, a]| Rgba {
                                    r,
                                    g,
                                    b,
                                    a: a * gain,
                                },
                            );
                            let sheen = linear_gradient(
                                angle,
                                linear_color_stop(start, 0.),
                                linear_color_stop(end, 1.),
                            );
                            win.paint_quad(fill(bounds, sheen).corner_radii(px(radius)));
                        }
                    },
                )
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w(px(shape.w))
                .h(px(shape.h)),
            ),
        )
    }
}

// Clip the paint, not the layout. With nested fractional offsets the
// layout engine can round the left and right halves of a word differently.
// Each coloured run owns a full-size label; its origin never moves.
struct CaptionMask {
    child: AnyElement,
    start: f32,
    end: f32,
}

impl Element for CaptionMask {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        win: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(win, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        win: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(win, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        win: &mut Window,
        cx: &mut App,
    ) {
        // Both neighbouring clips meet on the same physical pixel, even
        // inside a translated panel on a display scaled to 125 or 150%.
        let scale = win.scale_factor();
        let edge = |at: f32| px(((f32::from(bounds.left()) + at) * scale).round() / scale);
        let (left, right) = (edge(self.start), edge(self.end));
        if left < right {
            let mask = ContentMask {
                bounds: Bounds::from_corners(
                    point(left, bounds.top()),
                    point(right, bounds.bottom()),
                ),
            };
            win.with_content_mask(Some(mask), |win| self.child.paint(win, cx));
        }
    }
}

// Render a single active surface first. Its moving edge splits the ink of
// stationary labels; later tabs can never paint over an earlier caption.
impl Board<'_, '_, '_> {
    fn choice_pose(&mut self, name: &str, rail: Face, target: Face) -> LensPose {
        let id = self.actions.rail(name);
        let pose =
            self.switches
                .2
                .borrow_mut()
                .lens(id, rail, target, self.draw_time, self.quiet_glass());
        self.animate_lens |= pose.moving;
        pose
    }

    fn draw_selection(&mut self, pose: LensPose, accent: bool) {
        let face = pose.face;
        self.glass_control(
            face.x,
            face.y,
            face.w,
            face.h,
            accent,
            1. - 0.12 * pose.open,
        );
        if pose.open > 0. || pose.light > 0. {
            let shine = (0.15 * pose.open + 0.19 * pose.light).min(0.28);
            self.add(
                rect(face.x, face.y, face.w, face.h)
                    .rounded(px(face.radius()))
                    .bg(linear_gradient(
                        162.,
                        linear_color_stop(self.ink(0xc0ecff, shine), 0.),
                        linear_color_stop(self.ink(0x97deff, shine * 0.2), 1.),
                    ))
                    .border_1()
                    .border_color(self.ink(0xbdeeff, shine * 2.)),
            );
        }
    }

    fn select_face(&mut self, name: &str, rail: Face, target: Face, accent: bool) -> Face {
        let pose = self.choice_pose(name, rail, target);
        self.draw_selection(pose, accent);
        pose.face
    }

    fn choice_ink(
        &mut self,
        face: Face,
        name: impl Into<SharedString>,
        font: f32,
        idle: u32,
        active: u32,
        lens: Option<Face>,
        legacy_row: bool,
    ) {
        let (x, y, w) = if legacy_row {
            (face.x, face.y + 7., face.w)
        } else {
            (face.x + 1., face.label_top(font), face.w - 2.)
        };
        let Some(lens) = lens else {
            return self.center(x, y, w, name, font, idle, FontWeight::SEMIBOLD);
        };
        let first = (lens.x - x).clamp(0., w);
        let last = (lens.x + lens.w - x).clamp(0., w);
        if first >= last || (first == 0. && last == w) {
            let color = if first >= last { idle } else { active };
            return self.center(x, y, w, name, font, color, FontWeight::SEMIBOLD);
        }
        let text = name.into();
        for (start, end, color) in [(0., first, idle), (first, last, active), (last, w, idle)] {
            if end <= start {
                continue;
            }
            let child = self
                .text_face(
                    x,
                    y,
                    w,
                    text.clone(),
                    font,
                    color,
                    FontWeight::SEMIBOLD,
                    TextAlign::Center,
                )
                .into_any_element();
            self.add(CaptionMask { child, start, end });
        }
    }

    /// The standing plates are separated by a small gap in the mod library
    /// and in server checks. The moving accent travels over those gaps.
    fn pill_choices(
        &mut self,
        group: &str,
        x: f32,
        y: f32,
        h: f32,
        gap: f32,
        items: &[(f32, String, &str)],
        active: usize,
    ) {
        if items.is_empty() {
            return;
        }
        let width = items.iter().map(|(w, _, _)| w + gap).sum::<f32>() - gap;
        let rail = Face::new(x, y, width, h);
        let pose = items.get(active).map(|(width, _, _)| {
            let at = x + items[..active].iter().map(|(w, _, _)| w + gap).sum::<f32>();
            self.choice_pose(group, rail, Face::new(at, y, *width, h))
        });
        let mut left = x;
        for (width, _, _) in items {
            let opacity = pose.map_or(1., |p| {
                let overlap =
                    ((p.face.x + p.face.w).min(left + width) - p.face.x.max(left)).max(0.);
                (1. - overlap / width).clamp(0., 1.)
            });
            if opacity > 0.001 {
                self.glass_control(left, y, *width, h, false, opacity);
            }
            left += *width + gap;
        }
        let lens = pose.map(|p| {
            self.draw_selection(p, true);
            p.face
        });
        let mut left = x;
        for (w, text, key) in items {
            let face = Face::new(left, y, *w, h);
            self.actions.before_ink(key, self.els.len());
            self.choice_ink(face, text.clone(), 12.5, FG, ON_GLASS_BLUE, lens, false);
            self.hit_choice(group, rail, face, face, *key);
            left += *w + gap;
        }
    }

    fn two_cards(&mut self, group: &str, y: f32, gap: f32, height: f32, radius: f32, second: bool) {
        let x = 21.;
        let w = 151.;
        let active = x + if second { w + gap } else { 0. };
        let other = x + if second { 0. } else { w + gap };
        let rail = Face::new(x, y, 2. * w + gap, height);
        let pose = self.choice_pose(group, rail, Face::new(active, y, w, height));
        self.choice_plate(other, y, w, height, radius, false);
        let f = pose.face;
        self.choice_plate(f.x, f.y, f.w, f.h, radius, true);
    }
}

impl Board<'_, '_, '_> {
    fn disclosure(&mut self, name: impl std::hash::Hash, open: bool, frequency: f32) -> f32 {
        let id = self.actions.reveal(name);
        let (fraction, moving) = self.switches.2.borrow_mut().reveal(
            id,
            open,
            self.draw_time,
            self.quiet_glass(),
            frequency,
        );
        self.animate_lens |= moving;
        fraction
    }

    fn fade_from(&mut self, start: usize, opacity: f32) {
        if opacity >= 1. || start == self.els.len() {
            return;
        }
        let parts = self.els.split_off(start);
        self.add(
            rect(0., 0., self.width, self.height)
                .opacity(opacity)
                .children(parts),
        );
    }

    // Only the entering window's material and ink fade. Input stays in the
    // normal layout at full size, and dismissal releases its hitboxes at once.
    fn arrive(&mut self, name: &'static str, start: usize, minimum: f32) {
        if start >= self.els.len() {
            return;
        }
        let f = self.disclosure(name, true, 42.);
        self.fade_from(start, minimum + (1. - minimum) * f);
    }

    fn fold_icon(&mut self, x: f32, y: f32, fraction: f32) {
        let color = self.ink(TEXT, 1.);
        let (sin, cos) = (fraction * std::f32::consts::PI).sin_cos();
        self.add(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    let center = bounds.center();
                    let p = |x: f32, y: f32| {
                        point(
                            center.x + px(x * cos - y * sin),
                            center.y + px(x * sin + y * cos),
                        )
                    };
                    let mut path = PathBuilder::stroke(px(1.6));
                    path.move_to(p(-4.3, -2.0));
                    path.line_to(p(0., 2.2));
                    path.line_to(p(4.3, -2.0));
                    if let Ok(geo) = path.build() {
                        win.paint_path(geo, color);
                    }
                },
            )
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(15.))
            .h(px(15.)),
        );
    }
}
