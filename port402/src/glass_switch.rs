//! Window-local switch kinetics, independent of platform input and render rate.
//! The caller owns the checked value. A gesture can only request a change.
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

pub(crate) const TRACK: f32 = 137.;
pub(crate) const HEIGHT: f32 = 60.;
// Round the track once in device pixels. In both resting positions the
// thumb shares a single integer inset on its three adjacent edges.
pub(crate) struct TrackGeometry {
    pub track: [f32; 4],
    pub thumb: [f32; 4],
    pub travel: f32,
}
pub(crate) fn geometry(bounds: [f32; 4], dpi: f32, pose: Pose) -> TrackGeometry {
    let [x, y, w, h] = bounds;
    let dpi = dpi.max(1.);
    let unit = (w / TRACK).min(h / HEIGHT) * dpi;
    let tw = (TRACK * unit).round();
    let th = (HEIGHT * unit).round();
    let tx = ((x + w * 0.5) * dpi - tw * 0.5).round();
    let ty = ((y + h * 0.5) * dpi - th * 0.5).round();
    let inset = (th * 0.095).round().max(1.);
    let width = (81. * unit).round();
    let travel = tw - width - 2. * inset;
    let kw = width * pose.scale();
    let kh = (th - 2. * inset) * pose.scale();
    let left = tx + inset + travel * pose.position + (width - kw) * 0.5;
    let top = ty + (th - kh) * 0.5;
    TrackGeometry {
        track: [tx, ty, tw, th].map(|v| v / dpi),
        thumb: [left, top, kw, kh].map(|v| v / dpi),
        travel: travel / dpi,
    }
}
const LIMIT: usize = 96;
const FLICK: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pose {
    pub position: f32,
    pub press: f32,
    pub moving: bool,
}
impl Pose {
    pub fn rest(on: bool) -> Self {
        Self {
            position: value(on),
            press: 0.,
            moving: false,
        }
    }
    pub fn scale(self) -> f32 {
        1. + 0.55 * self.press.clamp(-0.12, 1.15)
    }
    pub fn optics(self) -> (usize, usize, f32) {
        let col = (self.position.clamp(0., 1.) * 12.).round() as usize;
        let row = self.press.clamp(0., 1.) * 4.;
        (col, row.floor() as usize, row.fract())
    }
    pub fn color(self, light: bool) -> u32 {
        let a = if light {
            [198., 197., 201.]
        } else {
            [52., 53., 59.]
        };
        let b = [50., 145., 255.];
        let mix = self.position.clamp(0., 1.);
        let channel = |i: usize| (a[i] + (b[i] - a[i]) * mix).round() as u32;
        channel(0) << 16 | channel(1) << 8 | channel(2)
    }
}
fn value(on: bool) -> f32 {
    if on { 1. } else { 0. }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Spring {
    pub(crate) x: f32,
    pub(crate) v: f32,
}
impl Spring {
    pub(crate) fn at(x: f32) -> Self {
        Self { x, v: 0. }
    }
    pub(crate) fn step(&mut self, to: f32, frequency: f32, damping: f32, dt: f32) -> bool {
        if self.x == to && self.v == 0. {
            return false;
        }
        let d = self.x - to;
        let decay = frequency * damping;
        let k = (-decay * dt).exp();
        let initial = self.v + decay * d;
        let (offset, speed) = if damping >= 1. {
            (
                (d + initial * dt) * k,
                (self.v - frequency * initial * dt) * k,
            )
        } else {
            let wave = frequency * (1. - damping * damping).sqrt();
            let (s, c) = (wave * dt).sin_cos();
            let offset = k * (d * c + initial * s / wave);
            (offset, k * (initial * c - wave * d * s) - decay * offset)
        };
        if offset.abs() < 0.0005 && speed.abs() < 0.005 {
            *self = Self::at(to);
            false
        } else {
            self.x = to + offset;
            self.v = speed;
            true
        }
    }
}
struct Lens {
    pos: Spring,
    press: Spring,
    goal: f32,
    held: bool,
    drag: bool,
    last: Instant,
}
impl Lens {
    fn new(on: bool, now: Instant) -> Self {
        Self {
            pos: Spring::at(value(on)),
            press: Spring::default(),
            goal: value(on),
            held: false,
            drag: false,
            last: now,
        }
    }
    fn sample(&mut self, on: bool, gesture: Option<&Gesture>, now: Instant, reduced: bool) -> Pose {
        let next = gesture.and_then(Gesture::progress);
        let goal = next.unwrap_or(value(on));
        let held = gesture.is_some();
        let drag = next.is_some();
        let elapsed = now.saturating_duration_since(self.last);
        self.last = now;
        if reduced || (elapsed > Duration::from_secs(2) && held == self.held && goal == self.goal) {
            self.pos = Spring::at(goal);
            self.press = Spring::at(value(held));
        } else {
            // An idle window might have gone many minutes without rendering.
            // Never attribute that idle time to a newly requested transition.
            let changed = self.held != held || self.goal != goal || self.drag != drag;
            let mut left = elapsed
                .as_secs_f32()
                .min(if changed { 1. / 30. } else { 1. });
            while left > 0. {
                let dt = left.min(1. / 120.);
                let swelling = held || (!drag && (self.pos.x - goal).abs() > 0.08);
                let (frequency, damping) = if drag { (40., 1.) } else { (15., 0.7) };
                let a = self.pos.step(goal, frequency, damping, dt);
                let b = self.press.step(value(swelling), 16., 0.6, dt);
                if !a && !b {
                    break;
                }
                left -= dt;
            }
        }
        self.held = held;
        self.goal = goal;
        self.drag = drag;
        Pose {
            position: self.pos.x.clamp(-0.08, 1.08),
            press: self.press.x,
            moving: self.pos.x != goal
                || self.pos.v != 0.
                || self.press.x != value(held)
                || self.press.v != 0.,
        }
    }
}
struct Gesture {
    id: String,
    action: String,
    was: bool,
    origin: (f32, f32),
    travel: f32,
    position: f32,
    dragging: bool,
    samples: VecDeque<(Instant, f32)>,
}
impl Gesture {
    fn progress(&self) -> Option<f32> {
        self.dragging.then_some(self.position)
    }
    fn point(&mut self, xy: (f32, f32), now: Instant) -> bool {
        let dx = xy.0 - self.origin.0;
        let dy = (xy.1 - self.origin.1).abs();
        if (!self.dragging && dy >= 6. && dy > dx.abs()) || dy > 30. {
            return false;
        }
        if dx.abs() >= 3. {
            self.dragging = true
        }
        if self.dragging {
            self.position = (value(self.was) + dx / self.travel).clamp(0., 1.);
        }
        if self.samples.back().is_some_and(|p| p.0 == now) {
            self.samples.pop_back();
        }
        self.samples.push_back((now, xy.0));
        while self.samples.len() > 2
            && (now.saturating_duration_since(self.samples[0].0) > FLICK
                || self.samples.len() > 128)
        {
            self.samples.pop_front();
        }
        true
    }
    fn wants(&self) -> bool {
        if !self.dragging {
            return !self.was;
        }
        let (t0, x0) = self.samples[0];
        let (t1, x1) = *self.samples.back().unwrap();
        let span = t1.saturating_duration_since(t0);
        if !span.is_zero() && span <= FLICK * 2 {
            let speed = (x1 - x0) / (1000. * span.as_secs_f32());
            if speed.abs() >= 0.11 {
                return speed > 0.;
            }
        }
        self.position > 0.5
    }
}

pub(crate) fn tab_target(len: usize, current: Option<usize>, back: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match current.filter(|&i| i < len) {
        Some(0) | None if back => len - 1,
        Some(i) if back => i - 1,
        Some(i) => (i + 1) % len,
        None => 0,
    })
}

#[derive(Default)]
pub(crate) struct Switches {
    lenses: HashMap<String, Lens>,
    held: Option<Gesture>,
    seen: bool,
}
impl Switches {
    pub fn start_frame(&mut self, active: bool) {
        self.seen = false;
        if !active {
            self.cancel();
        }
    }
    pub fn finish_frame(&mut self, now: Instant) {
        if !self.seen {
            self.cancel();
        }
        // Off-screen rows never accumulate or animate from a previous page.
        self.lenses.retain(|_, l| l.last == now);
    }
    pub fn cancel(&mut self) -> bool {
        self.held.take().is_some()
    }
    pub fn active(&self) -> bool {
        self.held.is_some()
    }
    pub fn begin(
        &mut self,
        id: &str,
        action: &str,
        was: bool,
        xy: (f32, f32),
        travel: f32,
        now: Instant,
    ) {
        if action.is_empty() || travel <= 0. || self.active() {
            return;
        }
        self.held = Some(Gesture {
            id: id.to_owned(),
            action: action.to_owned(),
            was,
            origin: xy,
            travel,
            position: value(was),
            dragging: false,
            samples: VecDeque::from([(now, xy.0)]),
        });
    }
    pub fn track(&mut self, xy: (f32, f32), now: Instant) -> bool {
        let Some(g) = self.held.as_mut() else {
            return false;
        };
        if !g.point(xy, now) {
            self.cancel();
        }
        true
    }
    pub fn release(&mut self, xy: (f32, f32), now: Instant) -> Option<String> {
        let mut g = self.held.take()?;
        if !g.point(xy, now) || g.wants() == g.was {
            return None;
        }
        Some(g.action)
    }
    pub fn frame(&mut self, id: &str, action: &str, on: bool, now: Instant, reduced: bool) -> Pose {
        let held = self
            .held
            .as_ref()
            .filter(|g| g.id == id && g.action == action && g.was == on);
        self.seen |= held.is_some();
        if !self.lenses.contains_key(id) {
            if self.lenses.len() >= LIMIT {
                self.lenses.retain(|_, l| l.last == now);
                if self.lenses.len() >= LIMIT && held.is_none() {
                    return Pose::rest(on);
                }
            }
            self.lenses.insert(id.to_owned(), Lens::new(on, now));
        }
        self.lenses
            .get_mut(id)
            .unwrap()
            .sample(on, held, now, reduced)
    }
}

// RangeSlider sm. The application stores volume separately; spring values
// are transient so a frame is never rounded back into the user's setting.
#[derive(Default)]
pub(crate) struct Slider {
    last: Option<Instant>,
    value: Spring,
    pressure: Spring,
    goal: (f32, bool),
    stretch: f32,
}
pub(crate) struct Thumb {
    pub pose: Pose,
    pub centre: f32,
    pub width: f32,
    pub height: f32,
}
impl Slider {
    pub fn frame(&mut self, volume: u8, pressed: bool, reduced: bool, now: Instant) -> Thumb {
        let amount = f32::from(volume.min(100)) / 100.;
        let previous = self.last.replace(now);
        let dt = previous
            .map(|t| now.saturating_duration_since(t).as_secs_f32())
            .unwrap_or_default();
        let changed = self.goal != (amount, pressed);
        self.goal = (amount, pressed);
        let mut moving = false;
        if reduced || previous.is_none() || (!changed && dt > 2.) {
            self.value = Spring::at(amount);
            self.pressure = Spring::at(value(pressed));
            self.stretch = 0.;
        } else {
            let dt = dt.min(if changed { 1. / 30. } else { 1. });
            moving |= self.value.step(amount, 30., 1., dt);
            moving |= self.pressure.step(value(pressed), 16., 0.6, dt);
            let target = (self.value.v * 572. * 0.00009).clamp(-0.04, 0.04);
            self.stretch += (target - self.stretch) * (dt * 18.).min(1.);
            moving |= self.stretch.abs() > 1.0e-4;
        }
        let p = self.pressure.x.clamp(-0.12, 1.15);
        let clear = p.clamp(0., 1.);
        let width = (132. + 113. * p) * 0.25;
        let height = (68. + 52. * p) * 0.25;
        let inset = width * 0.5 * (1. - 0.44 * clear);
        let centre = (16.5 + 110. * self.value.x - 5.5 * clear).clamp(inset, 143. - inset);
        Thumb {
            pose: Pose {
                position: self.value.x,
                press: p,
                moving,
            },
            centre,
            width: width * (1. + self.stretch.abs()),
            height: height * (1. - self.stretch.abs() * 0.45),
        }
    }
}

#[cfg(test)]
#[test]
fn volume_lens_keeps_the_same_mouse_and_keyboard_endpoints() {
    let now = Instant::now();
    for level in [0, 20, 50, 80, 100] {
        let mut slider = Slider::default();
        let thumb = slider.frame(level, false, false, now);
        assert_eq!((thumb.width, thumb.height), (33., 17.));
        assert_eq!(crate::sounds::track_volume(thumb.centre - 16.5), level);
        let held = slider.frame(level, true, true, now);
        assert_eq!((held.width, held.height), (61.25, 30.));
        assert!((17.0..126.).contains(&held.centre));
        assert!(!held.pose.moving);
        let out = slider.frame(level, false, true, now);
        assert_eq!(out.centre, thumb.centre);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resting_thumb_has_equal_pixel_insets_at_windows_scales() {
        for dpi in [1., 1.25, 1.5, 1.75, 2., 2.25, 2.5, 3.] {
            for (w, h) in [(49., 29.), (44., 22.), (39., 20.), (54., 26.)] {
                for on in [false, true] {
                    let g = geometry([238.65, 26.5, w, h], dpi, Pose::rest(on));
                    let [x, y, tw, th] = g.track.map(|v| (v * dpi).round());
                    let [l, t, kw, kh] = g.thumb.map(|v| (v * dpi).round());
                    assert!(t > y && g.travel > 0.);
                    assert_eq!(t - y, y + th - t - kh);
                    assert_eq!(t - y, if on { x + tw - l - kw } else { l - x });
                }
            }
        }
    }
    fn press(s: &mut Switches, t: Instant, on: bool) {
        s.begin("switch", "test", on, (0., 0.), 18., t);
    }
    #[test]
    fn tab_skips_hidden_rows_and_wraps_both_ways() {
        for back in [false, true] {
            assert_eq!(tab_target(0, Some(0), back), None);
            assert_eq!(tab_target(1, None, back), Some(0));
            assert_eq!(tab_target(1, Some(0), back), Some(0));
            assert_eq!(tab_target(3, Some(9), back), Some(if back { 2 } else { 0 }));
        }
        assert_eq!(tab_target(3, Some(2), false), Some(0));
        assert_eq!(tab_target(3, Some(0), true), Some(2));
        assert_eq!(tab_target(3, Some(1), false), Some(2));
        assert_eq!(tab_target(3, Some(1), true), Some(0));
    }
    #[test]
    fn tap_flick_return_and_vertical_cancel_have_one_decision() {
        let t = Instant::now();
        let ms = |m| t + Duration::from_millis(m);
        let mut s = Switches::default();
        for on in [false, true] {
            press(&mut s, t, on);
            assert_eq!(s.release((1., 1.), ms(70)).as_deref(), Some("test"));
            assert!(s.release((1., 1.), ms(71)).is_none());
            press(&mut s, t, on);
            let dir = if on { -1. } else { 1. };
            s.track((4. * dir, 0.), ms(14));
            assert_eq!(s.release((5. * dir, 0.), ms(25)).as_deref(), Some("test"));
            press(&mut s, t, on);
            s.track((5. * dir, 0.), ms(25));
            assert!(s.release((5. * dir, 0.), ms(260)).is_none());
            press(&mut s, t, on);
            s.track((14. * dir, 0.), ms(30));
            assert_eq!(s.release((14. * dir, 0.), ms(350)).as_deref(), Some("test"));
            press(&mut s, t, on);
            s.track((14. * dir, 0.), ms(30));
            assert!(s.release((2. * dir, 0.), ms(240)).is_none());
            press(&mut s, t, on);
            assert!(s.track((1., 9.), ms(12)));
            assert!(!s.active());
            assert!(s.release((14. * dir, 0.), ms(30)).is_none());
        }
    }

    #[test]
    fn changed_state_missing_row_and_lost_focus_cancel_press() {
        let t = Instant::now();
        let mut s = Switches::default();
        for (id, action, checked, focused) in [
            ("another", "test", false, true),
            ("switch", "different", false, true),
            ("switch", "test", true, true),
            ("switch", "test", false, false),
        ] {
            press(&mut s, t, false);
            s.start_frame(focused);
            s.frame(id, action, checked, t, false);
            s.finish_frame(t);
            assert!(s.release((0., 0.), t).is_none());
        }
        press(&mut s, t, false);
        s.start_frame(true);
        s.finish_frame(t);
        assert!(s.release((0., 0.), t).is_none());
        s.begin("switch", "", false, (0., 0.), 18., t);
        assert!(!s.active());
    }

    #[test]
    fn kit_switch_springs_settle_on_the_exact_frosted_endpoints() {
        let t = Instant::now();
        for interval in [7, 16, 33, 50] {
            let mut s = Switches::default();
            let at = |n: u64| t + Duration::from_millis(n * interval);
            let pose = |s: &mut Switches, n, on| s.frame("switch", "test", on, at(n), false);
            assert_eq!(pose(&mut s, 0, false).scale(), 1.);
            let mut peak = 0.0_f32;
            for n in 1..=240 {
                let frame = pose(&mut s, n, true);
                peak = peak.max(frame.scale());
                let (x, y, alpha) = frame.optics();
                assert!(x <= 12 && y <= 4 && (0.0..1.).contains(&alpha));
            }
            assert!((1.45..1.64).contains(&peak));
            let complete = pose(&mut s, 241, true);
            assert!(!complete.moving);
            assert_eq!((complete.position, complete.press), (1., 0.));
            assert_eq!(complete.color(true), 0x3291ff);
            assert_eq!(complete.color(false), 0x3291ff);
            assert_eq!(pose(&mut s, 241, false).position, 1.);
            for n in 242..=481 {
                pose(&mut s, n, false);
            }
            let rest = pose(&mut s, 482, false);
            assert_eq!((rest.position, rest.press), (0., 0.));
            assert_eq!(rest.color(false), 0x34353b);
            assert_eq!(rest.color(true), 0xc6c5c9);
        }
    }
    #[test]
    fn reduced_motion_tracks_the_finger_without_inertia_or_idle_frames() {
        let t = Instant::now();
        let mut s = Switches::default();
        press(&mut s, t, false);
        assert!(s.track((9., 0.), t));
        let p = s.frame("switch", "test", false, t, true);
        assert_eq!((p.position, p.scale(), p.moving), (0.5, 1.55, false));
        assert!(s.cancel());
        let p = s.frame("switch", "test", false, t, true);
        assert_eq!((p.position, p.scale(), p.moving), (0., 1., false));
        let g = geometry([0., 0., TRACK, HEIGHT], 1., p);
        assert_eq!(g.thumb, [6., 6., 81., 48.]);
        assert_eq!(g.travel, 44.);
    }
}
