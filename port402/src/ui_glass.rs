// Static WebGL artwork is baked with the original Liquid Glass controls.
// GPUI owns all text, input routing, state, accessibility and clipping. The
// embedded app does not load a webview, start JS, or contact a theme service.
const ON_GLASS_BLUE: u32 = 0xfffeff;

// The bytes are in the executable. Only the displayed preset gets an Image
// and cache key. Reopening a drawer or switching themes can reuse that handle.
const GLASS_SUBTITLE: u32 = 0xecf7ff;
macro_rules! glass_resource {
    ($mode:literal,$name:literal) => {{
        static SLOT: std::sync::OnceLock<Arc<gpui::Image>> = std::sync::OnceLock::new();
        SLOT.get_or_init(|| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!(concat!("../data/glass/", $mode, "-", $name, ".png")).to_vec(),
            ))
        })
        .clone()
    }};
}
macro_rules! baked_glass {
    ($($name:literal),+ $(,)?)=>{
        fn glass_art(name:&str,light:bool)->Arc<gpui::Image> {
            match (name,light) {
                $(
                    ($name,false)=>glass_resource!("dark",$name),
                    ($name,true)=>glass_resource!("light",$name),
                )+
                _=>{
                    debug_assert!(false,"Unknown glass material {name}");
                    if light {glass_resource!("light","control")} else {glass_resource!("dark","control")}
                }
            }
        }
    }
}
baked_glass!(
    "field",
    "swatch",
    "input",
    "tabs",
    "left",
    "center",
    "right",
    "notice",
    "stats",
    "feed",
    "panel",
    "control",
    "long",
    "short",
    "dot",
    "accent",
    "accentLong",
    "accentCompact",
    "knob",
    "checked",
    "unchecked",
    "switchLens",
    "on",
    "off"
);

fn wash(angle: f32, a: u32, b: u32) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(rgba(a), 0.),
        linear_color_stop(rgba(b), 1.),
    )
}
impl Board<'_, '_, '_> {
    fn glass(&mut self, x: f32, y: f32, w: f32, h: f32, name: &str, opacity: f32) {
        let icon = glass_art(name, self.ui.flag("light"));
        if matches!(
            name,
            "short"
                | "control"
                | "long"
                | "accent"
                | "accentCompact"
                | "accentLong"
                | "tabs"
                | "input"
                | "stats"
                | "feed"
                | "notice"
                | "left"
                | "center"
                | "right"
                | "panel"
        ) {
            self.glass_strip(
                Face::new(x, y, w, h),
                icon,
                opacity,
                name.starts_with("accent"),
            );
            return;
        }
        self.add(
            img(icon)
                .object_fit(ObjectFit::Fill)
                .absolute()
                .top(px(y))
                .left(px(x))
                .w(px(w))
                .h(px(h))
                .opacity(opacity.clamp(0., 1.)),
        )
    }

    // A material has two round ends and a stretchable middle. Sample the
    // same atlas entry three times, with no CPU resizes, per-size textures
    // or extra child views. All three rectangles share snapped edges.
    fn glass_strip(&mut self, face: Face, icon: Arc<gpui::Image>, opacity: f32, primary: bool) {
        use crate::glass_motion::{device_edge, slices};
        let light = self.ui.flag("light");
        let material = canvas(
            move |_, window, cx| icon.use_render_image(window, cx),
            move |bounds, image, window, _| {
                let Some(image) = image else {
                    // The asset cache may still be decoding on first paint.
                    let tint = match (primary, light) {
                        (true, _) => 0x0955bd,
                        (false, true) => 0xd5ecfe,
                        (false, false) => 0x153559,
                    };
                    window.paint_quad(fill(bounds, rgb(tint)).corner_radii(px(face.radius())));
                    return;
                };
                let scale = window.scale_factor();
                let edge = |p: Pixels| device_edge(f32::from(p), scale);
                let left = edge(bounds.left());
                let top = edge(bounds.top());
                let right = edge(bounds.right());
                let bottom = edge(bounds.bottom());
                let w = right - left;
                let h = bottom - top;
                if w <= 0. || h <= 0. {
                    return;
                }
                let src = image.size(0);
                let (sw, sh) = (src.width.0 as f32, src.height.0 as f32);
                let strip = |a: f32, b: f32| {
                    Bounds::from_corners(
                        point(px((left + a) / scale), px(top / scale)),
                        point(px((left + b) / scale), px(bottom / scale)),
                    )
                };
                if sw <= sh || (w * sh - h * sw).abs() <= 0.5 * sh {
                    let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
                    return;
                }
                for part in slices(w, h, sw, sh) {
                    let width = part.right - part.left;
                    if width <= 0. || part.span <= 0. {
                        continue;
                    }
                    let factor = width / part.span;
                    let source_left = part.left - part.source * factor;
                    let source_right = part.right + (sw - part.source - part.span) * factor;
                    let _ = window.paint_image(
                        strip(part.left, part.right),
                        strip(source_left, source_right),
                        Corners::default(),
                        image.clone(),
                        0,
                        false,
                    );
                }
            },
        )
        .absolute()
        .w(px(face.w))
        .h(px(face.h));
        if opacity >= 1. {
            self.add(material.left(px(face.x)).top(px(face.y)));
        } else if opacity > 0. {
            // In GPUI the parent Div pushes opacity for low-level canvas
            // paints. Opacity on Canvas alone does not affect paint_image.
            self.add(
                rect(face.x, face.y, face.w, face.h)
                    .opacity(opacity)
                    .child(material.left_0().top_0()),
            );
        }
    }

    fn frost(
        &mut self,
        style: crate::glass_backdrop::Style,
        home: bool,
        auxiliary: bool,
        radius: f32,
    ) {
        let a = u32::from(style.alpha(home, auxiliary));
        let base = if style.light {
            wash(145., 0xf6faff00 | (a + 11), 0xe5f1ff00 | (a - 3))
        } else {
            wash(145., 0x10192700 | (a + 12), 0x07132500 | (a - 4))
        };
        let plate = rect(0., 0., self.width, self.height)
            .rounded(px(radius))
            .bg(base);
        if radius > 0. {
            self.add(plate.border_1().border_color(rgba(if style.light {
                0xffffffbf
            } else {
                0xcde1ff55
            })));
        } else {
            self.add(plate);
            // Only a subtle glint remains. Windows continuously composites
            // the actual background, including when our render loop is idle.
            self.glass(
                0.,
                0.,
                self.width,
                self.height,
                "field",
                if home { 0.12 } else { 0.065 },
            );
        }
    }

    fn backdrop(&mut self, main: bool, style: crate::glass_backdrop::Style) {
        let light = style.light;
        let home = main && self.ui.page == Page::Home && self.ui.side != Side::Tool(Tool::Welcome);
        if style.material != crate::glass_backdrop::Material::Original {
            self.frost(style, home, !main, 0.);
            return;
        }
        let opacity = if home {
            1.
        } else if main {
            0.51
        } else {
            0.38
        };
        if self.ui.flag("lowQuality") {
            let base = if light {
                wash(150., 0xd0e7fdff, 0xe3f5faff)
            } else {
                wash(154., 0x162f52ff, 0x08182eff)
            };
            self.add(rect(0., 0., self.width, self.height).bg(base));
        } else {
            self.glass(0., 0., self.width, self.height, "field", opacity);
        }
    }

    /// On top of a Windows material let the surface underneath provide the
    /// hue. Keep the baked edge highlights of the bundled Glass artwork.
    fn floating_glass(&mut self, x: f32, y: f32, w: f32, h: f32, name: &str, radius: f32) {
        if self.ui.scene.glass_active == crate::glass_backdrop::Material::Original {
            self.glass(x, y, w, h, name, 1.);
            return;
        }
        let (body, rim, shine) = if self.ui.flag("light") {
            (wash(145., 0xffffff9e, 0xf2f9ff62), 0xffffffc0, 0.26)
        } else {
            (wash(145., 0x2d37495e, 0x0e182674), 0xe7f4ff3d, 0.19)
        };
        let plate = rect(x, y, w, h).rounded(px(radius));
        self.add(plate.bg(body).shadow_sm());
        if w / h < 4.8 || name == "feed" || name == "notice" || name == "tabs" {
            self.glass(x, y, w, h, name, shine);
        }
        self.add(
            rect(x, y, w, h)
                .rounded(px(radius))
                .border_1()
                .border_color(rgba(rim)),
        );
    }

    fn glass_chrome(&mut self) {
        let light = self.ui.flag("light");
        let tint = if light {
            wash(106., 0xf5fbffd9, 0xffffff9e)
        } else {
            wash(106., 0x0b192cba, 0x1025418a)
        };
        let line = if light { 0x33639727 } else { 0xc3e6ff2b };
        self.add(
            rect(0., 0., self.width, 54.)
                .bg(tint)
                .border_b_1()
                .border_color(rgba(line)),
        );
        self.add(
            rect(0., self.height - 32., self.width, 32.)
                .bg(tint)
                .border_t_1()
                .border_color(rgba(line)),
        );
        let x = 486. + self.width - 880.;
        if self.ui.scene.glass_active == crate::glass_backdrop::Material::Original {
            self.segment_rail(x, 6.5, 264.);
        } else {
            self.floating_glass(x, 6.5, 264., 40., "tabs", 20.);
        }
    }

    fn theme_sample(&mut self, x: f32, y: f32, light: bool, system: bool) {
        let dark = glass_art("swatch", false);
        let day = glass_art("swatch", true);
        let picture = |icon| {
            img(icon)
                .absolute()
                .top_0()
                .left_0()
                .w(px(55.))
                .h(px(40.))
                .object_fit(ObjectFit::Fill)
        };
        let mut sample = rect(x, y, 55., 40.)
            .rounded(px(11.))
            .overflow_hidden()
            .child(picture(if light || system { day } else { dark.clone() }));
        if system {
            sample = sample.child(
                rect(0., 0., 27.5, 40.)
                    .overflow_hidden()
                    .child(picture(dark)),
            );
        }
        for (i, len) in [21., 35.].into_iter().enumerate() {
            let shade = if light || system {
                if i == 0 { 0x223d5dff } else { 0x456482ee }
            } else if i == 0 {
                0xffffffff
            } else {
                0xb3d6ffff
            };
            let bar = rect(8., 10. + 9. * i as f32, len, if i == 0 { 4. } else { 3. })
                .bg(rgba(shade))
                .rounded(px(2.));
            sample = sample.child(bar);
            if system {
                sample = sample.child(
                    rect(8., 10. + 9. * i as f32, 19.5, if i == 0 { 4. } else { 3. })
                        .bg(rgba(0xffffffea))
                        .rounded_l(px(2.)),
                );
            }
        }
        self.add(sample);
    }
    fn choice_plate(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, selected: bool) {
        if selected {
            let (top, base, edge) = if self.ui.flag("light") {
                (0xf6fdffff, 0xcdeaffff, 0x4695edff)
            } else {
                (0x244d75ff, 0x18365fff, 0x67c7ffff)
            };
            self.add(
                rect(x, y, w, h)
                    .rounded(px(r))
                    .bg(wash(148., top, base))
                    .border_1()
                    .border_color(rgba(edge)),
            );
        } else {
            self.recess(x, y, w, h, r);
        }
    }
    fn field_surface(&mut self, x: f32, y: f32, w: f32, h: f32, focus: bool) {
        let radius = (h / 2.).min(21.);
        if (4.0..=12.0).contains(&(w / h)) && !self.ui.flag("lowQuality") {
            self.glass(x, y, w, h, "input", 1.);
        } else {
            self.recess(x, y, w, h, radius);
        }
        if focus {
            self.add(
                rect(x, y, w, h)
                    .rounded(px(radius))
                    .border_1()
                    .border_color(self.ink(BLUE, 1.)),
            );
        }
    }
    fn segment_rail(&mut self, x: f32, y: f32, w: f32) {
        if (209.0..=400.0).contains(&w) && !self.ui.flag("lowQuality") {
            self.glass(x, y, w, 40., "tabs", 1.);
        } else {
            self.recess(x, y, w, 40., 20.);
        }
    }
    fn inspector(&mut self, w: f32, h: f32) {
        // A quiet opaque reading surface. Nothing scrolled underneath it can
        // show through a password, a service state or a confirmation.
        let light = self.ui.flag("light");
        let tint = if light {
            wash(150., 0xeff8ffff, 0xe2eef9ff)
        } else {
            wash(150., 0x10253fff, 0x081526ff)
        };
        let rect = rect(0., 0., w, h).rounded_l(px(22.)).bg(tint).occlude();
        self.add(if self.ui.flag("lowQuality") {
            rect
        } else {
            rect.shadow_xl()
        });
        self.panel(0., 22., 1., h - 44., 0., LINE);
    }

    fn recess(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let light = self.ui.flag("light");
        let fill = if light {
            wash(130., 0x213f671b, 0x6786a518)
        } else {
            wash(130., 0x020d20a8, 0x172b4877)
        };
        let edge = if light { 0x16416a23 } else { 0xd3efff24 };
        self.add(
            rect(x, y, w, h)
                .rounded(px(r))
                .bg(fill)
                .border_1()
                .border_color(rgba(edge)),
        );
    }

    fn glass_plate(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, raised: bool) {
        if !raised
            && (1.3..=1.94).contains(&(w / h))
            && (114.0..=166.).contains(&h)
            && r >= 15.
            && !self.ui.flag("lowQuality")
        {
            self.glass(x, y, w, h, "panel", 1.);
            return;
        }
        let light = self.ui.flag("light");
        let (fill, edge) = match (light, raised) {
            (false, true) => (wash(152., 0x254469fc, 0x142946fe), 0xb9dbff50),
            (false, false) => (wash(154., 0x294969bf, 0x192f4bad), 0xb9deff35),
            (true, true) => (wash(154., 0xffffffff, 0xe3f3ffff), 0xffffffff),
            (true, false) => (wash(150., 0xffffffdf, 0xeef9ffcf), 0xfffffffa),
        };
        let plate = rect(x, y, w, h)
            .rounded(px(r))
            .bg(fill)
            .border_1()
            .border_color(rgba(edge));
        self.add(if self.ui.flag("lowQuality") {
            plate
        } else if raised {
            plate.shadow_lg()
        } else if light {
            plate.shadow_sm()
        } else {
            plate
        });
    }

    // A heading next to a button or row of icons shares the optical
    // baseline of the controls even while a remote action is loading.
    fn action_heading(&mut self, row: Face, name: &'static str, font: f32) {
        self.label(row.x, row.label_top(font), row.w, name, font, TEXT, true);
    }

    fn button_caption(&mut self, face: Face, name: impl Into<SharedString>, font: f32, color: u32) {
        self.center(
            face.x + 1.,
            face.label_top(font),
            face.w - 2.,
            name,
            font,
            color,
            FontWeight::SEMIBOLD,
        );
    }

    fn face_glyph(&mut self, face: Face, side: f32, name: &str, color: u32, opacity: f32) {
        let (x, y) = face.icon(side);
        self.glyph(x, y, side, name, color, opacity);
    }

    // A standalone glyph shares a center with the feedback rectangle, even
    // when the hit target is rectangular or the icon has an odd pixel size.
    fn icon_action(&mut self, face: Face, side: f32, name: &str, key: impl Into<String>) {
        let key = key.into();
        self.mark_ink(&key);
        self.face_glyph(face, side, name, TEXT, 1.);
        self.hit_face(face, face, 12., key);
    }

    fn icon_button(
        &mut self,
        face: Face,
        pick: Face,
        name: &str,
        size: f32,
        color: u32,
        alpha: f32,
        key: &str,
    ) {
        self.action_glass(face.x, face.y, face.w, face.h, false, 1., key);
        self.face_glyph(face, size, name, color, alpha);
        self.hit_face(pick, face, face.radius(), key);
    }

    fn glass_control(&mut self, x: f32, y: f32, w: f32, h: f32, primary: bool, opacity: f32) {
        let name = crate::glass_motion::control(w, h, primary);
        self.glass(x, y, w, h, name, opacity);
    }
    fn lens_at(&mut self, id: &str, to: (f32, f32)) -> (f32, f32) {
        if self.ui.flag("reduceMotion") || self.ui.flag("lowQuality") || id.is_empty() {
            return to;
        }
        let current = self
            .ui
            .scene
            .lenses
            .borrow_mut()
            .position(id, to, self.draw_time);
        if current != to {
            self.animate_lens = true;
        }
        current
    }
    fn glass_check(&mut self, x: f32, y: f32, size: f32, checked: bool, mixed: bool) {
        if mixed {
            self.add(
                rect(x, y, size, size)
                    .rounded(px(0.3 * size))
                    .bg(wash(150., 0x4ca3ffff, 0x1e75eaff)),
            );
            self.add(
                rect(x + size * 0.21, y + size * 0.435, size * 0.58, size * 0.13)
                    .rounded(px(1.5))
                    .bg(rgb(0xffffff)),
            );
        } else {
            self.glass(
                x,
                y,
                size,
                size,
                if checked { "checked" } else { "unchecked" },
                1.,
            );
            if !checked {
                self.add(
                    rect(x, y, size, size)
                        .rounded(px(0.3 * size))
                        .border_1()
                        .border_color(self.ink(TEXT, 0.68)),
                );
            }
        }
    }
    fn service_tile(&mut self, x: f32, y: f32, w: f32, slot: usize) {
        let material = ["left", "center", "right"][slot.min(2)];
        if self.ui.scene.glass_active != crate::glass_backdrop::Material::Original {
            self.floating_glass(x, y, w, 82., material, 22.);
        } else if w <= 335. && !self.ui.flag("lowQuality") {
            self.glass(x, y, w, 82., material, 1.);
        } else {
            self.glass_plate(x, y, w, 82., 22., false);
        }
    }
    fn meter_box(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.floating_glass(x, y, w, h, "stats", 21.);
    }
    fn clock_section(&mut self, x: f32, y: f32, w: f32, h: f32, divider: f32) {
        self.meter_box(x, y, w, h);
        self.panel(divider, y + 13., 1., h - 26., 0., LINE);
    }
}
