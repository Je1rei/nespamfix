//! Only presentation values are interpolated. The stored service state and the
//! hit targets always belong to the controller, even on a reversed transition.
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// One presentation value per layer. A new target can arrive between two
/// frames. Reverse from the sampled position, never from an endpoint.
#[derive(Default)]
pub(crate) struct Slide {
    open: bool,
    position: f32,
    travel: Option<(Instant, f32, f32)>,
}
impl Slide {
    pub fn open(&self) -> bool {
        self.open
    }
    pub fn present(&self) -> bool {
        self.open || self.travel.is_some()
    }
    pub fn closing(&self) -> bool {
        !self.open && self.travel.is_some()
    }
    pub fn position(&self) -> f32 {
        self.position
    }
    fn goal(&self) -> f32 {
        if self.open { 1. } else { 0. }
    }
    pub fn aim(&mut self, open: bool, now: Instant, immediate: bool) {
        if immediate {
            self.open = open;
            self.advance(now, true);
            return;
        }
        if self.open == open {
            return;
        }
        self.advance(now, false);
        self.open = open;
        let distance = (self.goal() - self.position).abs();
        if distance <= 0.0001 {
            self.advance(now, true);
            return;
        }
        // Short reversals also need time to decelerate.
        let seconds = (if open { 0.28 } else { 0.22 }) * distance.sqrt();
        self.travel = Some((now, self.position, seconds));
    }
    /// True only when the caller must request another frame.
    pub fn advance(&mut self, now: Instant, immediate: bool) -> bool {
        let goal = self.goal();
        if !immediate && let Some((at, start, span)) = self.travel {
            let t = now.saturating_duration_since(at).as_secs_f32() / span;
            if t < 1. {
                self.position = start + (goal - start) * (1. - (1. - t).powi(3));
                return true;
            }
        }
        self.position = goal;
        self.travel = None;
        false
    }
}

const DURATION: f32 = 0.185;
const LIMIT: usize = 96;
#[derive(Default)]
pub(crate) struct Motion {
    slots: HashMap<String, Lens>,
}
struct Lens {
    start: Instant,
    last: Instant,
    from: (f32, f32),
    to: (f32, f32),
}
impl Lens {
    fn sample(&self, now: Instant) -> (f32, f32) {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / DURATION).min(1.);
        if t >= 1. || self.from == self.to {
            return self.to;
        }
        let ease = 1. - (1. - t).powi(3);
        (
            self.from.0 + (self.to.0 - self.from.0) * ease,
            self.from.1 + (self.to.1 - self.from.1) * ease,
        )
    }
}
impl Motion {
    pub fn clear(&mut self) {
        self.slots.clear()
    }
    pub fn position(&mut self, id: &str, to: (f32, f32), now: Instant) -> (f32, f32) {
        if id.is_empty() {
            return to;
        }
        if let Some(lens) = self.slots.get_mut(id) {
            if now.saturating_duration_since(lens.last) > Duration::from_secs(2) {
                lens.from = to;
                lens.to = to;
            } else if lens.to != to {
                lens.from = lens.sample(now);
                lens.start = now;
                lens.to = to;
            }
            lens.last = now;
            return lens.sample(now);
        }
        // Rules and profiles are user data. Never retain one slot per list item.
        if self.slots.len() == LIMIT {
            self.slots
                .retain(|_, l| now.saturating_duration_since(l.last) < Duration::from_millis(450));
            if self.slots.len() == LIMIT {
                return to;
            }
        }
        self.slots.insert(
            id.into(),
            Lens {
                start: now,
                last: now,
                from: to,
                to,
            },
        );
        to
    }
}
/// A horizontal slice of a baked material. The endpoints are in physical
/// pixels. Using a shared boundary avoids fractional-DPI hairlines when the
/// drawer is moving or the active tab is changing width.
#[derive(Clone, Copy, Debug)]
pub struct Slice {
    pub left: f32,
    pub right: f32,
    pub source: f32,
    pub span: f32,
}

pub fn device_edge(value: f32, scale: f32) -> f32 {
    // Match GPUI's final window snap, including half-pixel ties.
    let p = value * scale;
    (p.abs() - 0.5).ceil().copysign(p)
}

pub fn slices(w: f32, h: f32, sw: f32, sh: f32) -> [Slice; 3] {
    // The full height at either end of the artwork is never stretched along
    // x. When the diameter is odd, one half gets the extra device pixel.
    let diameter = w.min(h);
    let half = (diameter * 0.5).floor();
    let far = w - (diameter - half);
    let cap = sh * 0.5;
    [
        Slice {
            left: 0.,
            right: half,
            source: 0.,
            span: cap,
        },
        Slice {
            left: half,
            right: far,
            source: cap,
            span: sw - sh,
        },
        Slice {
            left: far,
            right: w,
            source: sw - cap,
            span: cap,
        },
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Face {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn radius(self) -> f32 {
        self.w.min(self.h) * 0.5
    }
    pub fn centered(self, w: f32, h: f32) -> (f32, f32) {
        (self.x + (self.w - w) * 0.5, self.y + (self.h - h) * 0.5)
    }
    pub fn icon(self, side: f32) -> (f32, f32) {
        self.centered(side, side)
    }
    pub fn label_top(self, font: f32) -> f32 {
        // All button rows use the same Segoe UI optical baseline, including
        // lowercase Cyrillic descenders. Match text_at's font + 5 line height.
        self.y + (self.h - (font + 5.)) * 0.5 - 1.
    }
}

pub fn control(w: f32, h: f32, primary: bool) -> &'static str {
    // The preset selects the tint and reflection. The caps use the actual height.
    let ratio = w / h.max(1.);
    if primary {
        if ratio < 2.8 {
            "accentCompact"
        } else if ratio < 5.1 {
            "accent"
        } else {
            "accentLong"
        }
    } else if ratio <= 1.0 {
        "dot"
    } else if ratio < 2.8 {
        "short"
    } else if ratio < 5.1 {
        "control"
    } else {
        "long"
    }
}

/// Two fixed gradients share the tint. The moving highlight crosses the
/// centre continuously, even when a pointer travels through it on one axis.
/// Each stop is straight RGBA with half the original alpha per layer.
pub(crate) fn sheen_axis(offset: f32, light: bool) -> [[f32; 4]; 2] {
    let (near, far) = if light {
        ([255., 255., 255., 26.5], [86., 159., 236., 2.])
    } else {
        ([188., 231., 255., 17.], [174., 218., 255., 0.])
    };
    let t = offset.clamp(-0.5, 0.5);
    [t, -t].map(|d| {
        std::array::from_fn(|i| (near[i] * (0.5 - d) + far[i] * (0.5 + d)) / 255.)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slide_reverses_at_the_drawn_position_and_rests_exactly() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut slide = Slide::default();
        assert!(!slide.present());
        slide.aim(true, t, false);
        assert!(slide.present() && slide.open());
        let mut last = 0.;
        for ms in [1, 16, 33, 72, 80] {
            assert!(slide.advance(at(ms), false));
            assert!(slide.position() > last && slide.position() < 1.);
            last = slide.position();
        }
        slide.aim(false, at(80), false);
        assert!(slide.closing() && slide.present() && !slide.open());
        assert_eq!(last, slide.position());
        assert!(slide.advance(at(110), false));
        assert!(slide.position() < last);
        let back = slide.position();
        slide.aim(true, at(110), false);
        assert_eq!(slide.position(), back);
        assert!(slide.advance(at(126), false));
        assert!(slide.position() > back);
        assert!(!slide.advance(at(410), false));
        assert_eq!(slide.position(), 1.);
        slide.aim(false, at(430), false);
        assert!(slide.advance(at(470), false));
        assert!(slide.closing());
        assert!(!slide.advance(at(650), false));
        assert_eq!(slide.position(), 0.);
        assert!(!slide.present());
    }
    #[test]
    fn muted_or_hidden_slide_never_leaves_a_live_overlay_or_timer() {
        let t = Instant::now();
        let mut slide = Slide::default();
        slide.aim(true, t, true);
        assert!(slide.open() && slide.present());
        assert_eq!(slide.position(), 1.);
        assert!(!slide.advance(t, false));
        slide.aim(false, t, false);
        assert!(slide.closing());
        assert!(!slide.advance(t + Duration::from_millis(32), true));
        assert_eq!(slide.position(), 0.);
        assert!(!slide.present());
        slide.aim(true, t, false);
        slide.aim(false, t, false);
        assert!(!slide.present());
        slide.aim(true, t, false);
        assert!(!slide.advance(t + Duration::from_secs(8), false));
        assert_eq!(slide.position(), 1.);
        slide.aim(false, t + Duration::from_secs(8), true);
        assert!(!slide.present());
    }
    #[test]
    fn lens_starts_at_rest_and_reverses_without_a_jump() {
        let mut m = Motion::default();
        let now = Instant::now();
        let a = (0., 60.);
        let b = (125., 81.);
        assert_eq!(m.position("one", a, now), a);
        assert_eq!(m.position("one", b, now), a);
        let half = now + Duration::from_millis(78);
        let p = m.position("one", b, half);
        assert!(p.0 > a.0 && p.0 < b.0 && p.1 > a.1 && p.1 < b.1);
        assert_eq!(m.position("one", a, half), p);
        assert_eq!(m.position("one", a, now + Duration::from_millis(320)), a);
        m.clear();
        assert_eq!(m.position("one", b, now), b);
    }
    #[test]
    fn moving_rows_cannot_accumulate_or_replay_old_switches() {
        let mut m = Motion::default();
        let now = Instant::now();
        for n in 0..2000 {
            m.position(&n.to_string(), (1., 0.), now);
        }
        assert_eq!(m.slots.len(), LIMIT);
        assert_eq!(
            m.position("2", (0., 0.), now + Duration::from_secs(3)),
            (0., 0.)
        );
        m.position("next", (1., 0.), now + Duration::from_secs(4));
        assert_eq!(m.slots.len(), 1);
    }

    #[test]
    fn capsules_keep_both_caps_at_fractional_dpi_without_overlaps() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for (w, h) in [
                (19., 19.),
                (32., 32.),
                (33., 32.),
                (53., 32.),
                (71.5, 32.),
                (78., 32.),
                (90., 32.),
                (98., 21.),
                (113., 20.),
                (135., 27.),
                (146., 32.),
                (165., 32.),
                (178., 38.),
                (222., 40.),
                (318., 34.),
                (459., 28.),
                (797., 42.),
            ] {
                for inset in [-0.5, 0., 0.25, 0.5, 1.25, 12.75] {
                    let x = 209. + inset;
                    let y = 5. - inset;
                    let dx = device_edge(x + w, scale) - device_edge(x, scale);
                    let dy = device_edge(y + h, scale) - device_edge(y, scale);
                    for sw in [164., 168., 290., 292., 554., 584., 640.] {
                        let [a, b, c] = slices(dx, dy, sw, 80.);
                        assert_eq!(
                            (a.left, a.right, b.right, c.right),
                            (0., b.left, c.left, dx)
                        );
                        assert_eq!(
                            (a.source, b.source, c.source),
                            (0., a.span, a.span + b.span)
                        );
                        assert_eq!(c.source + c.span, sw);
                        assert_eq!(a.span, c.span);
                        assert!(b.right >= b.left);
                        for cap in [a, c] {
                            assert!(((cap.right - cap.left) - dy * 0.5).abs() <= 1.);
                        }
                    }
                }
            }
        }
        let [a, b, c] = slices(168., 34., 290., 80.);
        assert_eq!((a.right, b.left, b.right, c.left), (17., 17., 151., 151.));
        assert_eq!(control(42., 32., false), "short");
    }

    #[test]
    fn round_icons_and_button_labels_follow_their_own_face() {
        for (x, y, w, icon) in [
            (10., 10., 32., 21.),
            (14., 10., 32., 21.),
            (313., 10., 32., 23.),
            (294., 62., 34., 19.),
            (11., 5., 30., 20.),
            (200., 6., 19., 15.),
        ] {
            let face = Face::new(x, y, w, w);
            let (ix, iy) = face.icon(icon);
            assert_eq!(ix + icon * 0.5, x + face.radius());
            assert_eq!(iy + icon * 0.5, y + face.radius());
            for scale in [1., 1.25, 1.5, 2.] {
                for (p, q) in [(ix, x), (iy, y)] {
                    let error = device_edge(p, scale) + device_edge(p + icon, scale)
                        - device_edge(q, scale)
                        - device_edge(q + w, scale);
                    assert!(error.abs() <= 1.);
                }
            }
        }
        for (face, size, center) in [
            (Face::new(764., 6., 37., 40.), 20.5, (782.5, 26.)),
            (Face::new(835., 6., 30., 40.), 22., (850., 26.)),
            (Face::new(294., 10., 41., 42.), 17., (314.5, 31.)),
            (Face::new(0., 0., 36., 33.), 18., (18., 16.5)),
            (Face::new(24., 597., 41., 28.), 18., (44.5, 611.)),
            (Face::new(70., 597., 41., 28.), 18., (90.5, 611.)),
            (Face::new(150., 6., 36., 41.), 23., (168., 26.5)),
        ] {
            let (ix, iy) = face.icon(size);
            assert_eq!((ix + size / 2., iy + size / 2.), center);
        }
        let minimize = Face::new(805., 6., 30., 40.);
        assert_eq!(minimize.centered(12., 2.), (814., 25.));
        let update = Face::new(209., 5., 135., 27.);
        assert_eq!(update.radius(), 13.5);
        assert_eq!(update.label_top(12.5), 8.75);
    }

    #[test]
    fn both_themes_include_all_button_sizes_and_switch_states() {
        let catalog: serde_json::Value =
            serde_json::from_str(include_str!("../data/glass/materials.json")).unwrap();
        let data = catalog["images"].as_object().unwrap();
        assert_eq!(data.len(), 48);
        for (width, primary, name) in [
            (32., false, "dot"),
            (78., false, "short"),
            (119., false, "control"),
            (306., false, "long"),
            (67., true, "accentCompact"),
            (120., true, "accent"),
            (238., true, "accentLong"),
        ] {
            assert_eq!(control(width, 32., primary), name);
        }
        for (key, image) in data {
            let Some(name) = key.strip_prefix("dark-") else {
                continue;
            };
            let other = &data[&format!("light-{name}")];
            assert_eq!(image["width"], other["width"]);
            assert_eq!(image["height"], other["height"]);
        }
        for mode in ["light", "dark"] {
            let read = |name: &str| &data[&format!("{mode}-{name}")];
            for (name, width, height) in [
                ("dot", 80, 80),
                ("switchLens", 1638, 410),
                ("knob", 1638, 410),
                ("checked", 56, 56),
                ("unchecked", 56, 56),
                ("on", 128, 56),
                ("off", 128, 56),
                ("swatch", 110, 80),
                ("field", 990, 765),
                ("tabs", 584, 80),
                ("input", 640, 80),
            ] {
                assert_eq!(read(name)["width"], width, "{mode}-{name}");
                assert_eq!(read(name)["height"], height, "{mode}-{name}");
            }
            assert_ne!(read("on")["sha256"], read("off")["sha256"]);
            for retired in ["power", "waiting", "connected"] {
                assert!(!data.contains_key(&format!("{mode}-{retired}")));
            }
            for name in ["checked", "unchecked", "dot"] {
                assert_eq!(read(name)["width"], read(name)["height"]);
            }
        }
        for light in [false, true] {
            let [left, right] = sheen_axis(-0.5, light);
            assert!(left[3] > right[3]);
            assert_eq!(sheen_axis(1., light), [right, left]);
            let [a, b] = sheen_axis(0., light);
            assert_eq!(a, b);
            let mut last = left[3];
            for px in -84..=84 {
                let x = px as f32 / 168.;
                let [a, b] = sheen_axis(x, light);
                assert_eq!(sheen_axis(-x, light), [b, a]);
                assert!((a[3] + b[3] - left[3] - right[3]).abs() < 1e-6);
                assert!(last >= a[3] && last - a[3] < 0.001);
                last = a[3];
            }
        }
    }
}
