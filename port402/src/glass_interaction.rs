//! Transient, per-window feedback. The application owns the selected value
//! and GPUI owns the hit rectangles. Neither depends on a frame completing.
use crate::glass_motion::Face;
use crate::glass_switch::Spring;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Response {
    pub hover: f32,
    pub press: f32,
    pub moving: bool,
}

impl Response {
    /// Move the glass only. A compact row has less headroom than a free pill.
    pub fn raise(self, base: Face) -> Face {
        let p = self.press.clamp(0., 1.07);
        let h = self.hover.clamp(0., 1.);
        let y = base.h.min(base.w).min(36.) * (0.014 * h + 0.051 * p);
        let x = (y + (base.w - base.h).max(0.) * (0.003 * h + 0.01 * p)).min(3.2);
        expand(base, x, y)
    }
}

fn expand(base: Face, dx: f32, dy: f32) -> Face {
    Face::new(base.x - dx, base.y - dy, base.w + 2. * dx, base.h + 2. * dy)
}

struct Touch {
    over: bool,
    down: bool,
    inside: bool,
    heat: Spring,
    lift: Spring,
    until: Instant,
    last: Instant,
    seen: bool,
}

impl Touch {
    fn new(now: Instant) -> Self {
        Self {
            over: false,
            down: false,
            inside: false,
            heat: Spring::default(),
            lift: Spring::default(),
            last: now,
            until: now,
            seen: true,
        }
    }

    fn sample(&mut self, now: Instant, quiet: bool) -> Response {
        self.seen = true;
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        let held = self.down && self.inside;
        let hover = if self.over || held { 1. } else { 0. };
        let pulse = !quiet && self.inside && now < self.until;
        let press = if held || pulse { 1. } else { 0. };
        let moving = if quiet {
            self.heat = Spring::at(hover);
            self.lift = Spring::at(press);
            self.until = now;
            false
        } else {
            // Integrate both even on the first frame of a fast click. The
            // minimum pulse only affects the paint, never the action.
            let hot = self.heat.step(hover, 40., 1., dt);
            let raised = self
                .lift
                .step(press, if held || pulse { 48. } else { 32. }, 0.8, dt);
            hot || raised || (!held && pulse)
        };
        self.last = self.last.max(now);
        Response {
            hover: self.heat.x,
            press: self.lift.x,
            moving,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LensPose {
    pub face: Face,
    pub open: f32,
    pub light: f32,
    pub moving: bool,
}

struct Selection {
    center: Spring,
    width: Spring,
    to: (f32, f32),
    open: Spring,
    opened: bool,
    glow: Spring,
    last: Instant,
    traveling: bool,
    seen: bool,
}

impl Selection {
    fn new(to: (f32, f32), now: Instant) -> Self {
        Self {
            center: Spring::at(to.0),
            width: Spring::at(to.1),
            open: Spring::default(),
            opened: false,
            glow: Spring::default(),
            to,
            last: now,
            traveling: false,
            seen: true,
        }
    }

    fn pose(&mut self, rail: Face, target: Face, held: bool, now: Instant) -> LensPose {
        self.seen = true;
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        // Advance the OLD destination up to this event. Retargeting keeps
        // both instantaneous velocities, even when width and direction change.
        let mut x = self.center.step(self.to.0, 27., 1., dt);
        let mut w = self.width.step(self.to.1, 27., 1., dt);
        let to = relative(rail, target);
        self.to = to;
        self.last = self.last.max(now);
        let distance = (self.center.x - to.0).abs();
        if distance < 0.025 && self.center.v.abs() < 0.48 {
            self.center = Spring::at(to.0);
            x = false;
        }
        if (self.width.x - to.1).abs() < 0.025 && self.width.v.abs() < 0.48 {
            self.width = Spring::at(to.1);
            w = false;
        }
        let travel = distance > 0.06 * to.1;
        let goal = if self.opened { 1. } else { 0. };
        let lift = self.open.step(goal, 35., 0.85, dt) || self.opened != (travel || held);
        self.opened = travel || held;
        if self.traveling && !travel && !held {
            self.glow.v = 49.;
        }
        self.traveling = travel;
        let light = self.glow.step(0., 24., 1., dt.min(0.05));
        let p = self.open.x.clamp(0., 1.08);
        let width = self.width.x;
        let raw = Face::new(
            rail.x + self.center.x - width * 0.5,
            target.y,
            width,
            target.h,
        );
        let dy = (target.h * 0.1).min(3.2) * p;
        let dx = (width * 0.06).min(6.) * p;
        let mut face = expand(raw, dx, dy.min(dx + (width - target.h).max(0.) * 0.5));
        // Respect the end caps of the rail without moving the label.
        let left = rail.x - 2.;
        let right = rail.x + rail.w + 2.;
        face.x = face.x.clamp(left, (right - face.w).max(left));
        let moving = x || w || self.center.x != to.0 || self.width.x != to.1 || lift || light;
        LensPose {
            face: if moving || held { face } else { target },
            open: p,
            light: self.glow.x.clamp(0., 1.),
            moving,
        }
    }
}

// Use the local rail origin, independent of scrolling and drawer translation.
fn relative(rail: Face, target: Face) -> (f32, f32) {
    (target.x - rail.x + 0.5 * target.w, target.w)
}

struct Reveal {
    value: Spring,
    last: Instant,
    open: bool,
    seen: bool,
}

#[derive(Default)]
pub(crate) struct Reactions {
    touches: HashMap<u64, Touch>,
    rails: HashMap<u64, Selection>,
    reveals: HashMap<u64, Reveal>,
    pressed: Option<u64>,
    preview: Option<(u64, f32, f32, Instant)>,
    cancelled: bool,
}

impl Reactions {
    pub fn begin(&mut self, active: bool) {
        if !active {
            self.cancel();
            self.touches.clear();
        }
        for item in self.touches.values_mut() {
            item.seen = false;
        }
        for item in self.rails.values_mut() {
            item.seen = false;
        }
        for item in self.reveals.values_mut() {
            item.seen = false;
        }
    }

    pub fn finish(&mut self) {
        self.rails.retain(|_, v| v.seen);
        self.reveals
            .retain(|_, v| v.seen && (v.open || v.value.x > 0.));
        self.touches.retain(|_, v| {
            v.seen
                && (v.over
                    || v.down
                    || v.heat.x != 0.
                    || v.lift.x != 0.
                    || v.heat.v != 0.
                    || v.lift.v != 0.
                    || v.until > v.last)
        });
        if self
            .pressed
            .is_some_and(|id| !self.touches.contains_key(&id))
        {
            self.cancel();
        }
    }

    /// Only present or leaving panels need storage. Closing a parent
    /// releases the state of all its children at the end of that frame.
    pub fn reveal(
        &mut self,
        id: u64,
        open: bool,
        now: Instant,
        quiet: bool,
        frequency: f32,
    ) -> (f32, bool) {
        if !open && !self.reveals.contains_key(&id) {
            return (0., false);
        }
        let state = self.reveals.entry(id).or_insert_with(|| Reveal {
            value: Spring::at(0.),
            last: now,
            open,
            seen: true,
        });
        state.seen = true;
        let dt = now.saturating_duration_since(state.last).as_secs_f32();
        let goal = if open { 1. } else { 0. };
        let old = if state.open { 1. } else { 0. };
        let mut moving = state.value.step(old, frequency, 1., dt) || state.open != open;
        if quiet || ((state.value.x - goal).abs() <= 0.001 && state.value.v.abs() < 0.06) {
            state.value = Spring::at(goal);
            moving = false;
        }
        state.last = now;
        state.open = open;
        (state.value.x.clamp(0., 1.), moving)
    }

    pub fn hover(&mut self, id: u64, over: bool, now: Instant) {
        if !over && !self.touches.contains_key(&id) {
            return;
        }
        let v = self.touches.entry(id).or_insert_with(|| Touch::new(now));
        v.sample(now, false);
        v.over = over;
        if !over && !v.down {
            v.until = now;
        }
    }

    pub fn down(&mut self, id: u64, now: Instant) {
        self.cancel();
        self.cancelled = false;
        self.pressed = Some(id);
        self.preview = None;
        let v = self.touches.entry(id).or_insert_with(|| Touch::new(now));
        v.sample(now, false);
        v.down = true;
        v.inside = true;
        v.until = now + Duration::from_millis(78);
        // A small initial lift also reads on a slow first paint.
        v.lift.x = v.lift.x.max(0.21);
    }

    pub fn preview(&mut self, group: u64, offset: f32, width: f32, now: Instant) {
        self.preview = Some((group, offset, width, now));
    }

    pub fn holding(&self, id: u64) -> bool {
        self.pressed == Some(id)
    }

    pub fn inside(&mut self, id: u64, inside: bool, now: Instant) -> bool {
        let Some(v) = self.touches.get_mut(&id) else {
            return false;
        };
        if !v.down || v.inside == inside {
            return false;
        }
        v.sample(now, false);
        v.inside = inside;
        v.over = inside;
        if !inside {
            v.until = now;
        }
        true
    }

    pub fn release(&mut self, now: Instant) -> bool {
        let Some(id) = self.pressed.take() else {
            return false;
        };
        if let Some(v) = self.touches.get_mut(&id) {
            v.sample(now, false);
            v.down = false;
        }
        true
    }

    pub fn cancel(&mut self) -> bool {
        let Some(id) = self.pressed.take() else {
            return false;
        };
        self.cancelled = true;
        self.touches.remove(&id);
        true
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn response(&mut self, id: u64, now: Instant, quiet: bool) -> Response {
        let Some(v) = self.touches.get_mut(&id) else {
            return Response::default();
        };
        v.sample(now, quiet)
    }

    pub fn lens(
        &mut self,
        id: u64,
        rail: Face,
        target: Face,
        now: Instant,
        quiet: bool,
    ) -> LensPose {
        if quiet {
            self.rails.remove(&id);
            return LensPose {
                face: target,
                open: 0.,
                light: 0.,
                moving: false,
            };
        }
        let mut aim = target;
        let mut held = false;
        let mut pending = false;
        if let Some((group, offset, width, start)) = self.preview
            && id == group
            && self
                .pressed
                .and_then(|key| self.touches.get(&key))
                .is_some_and(|v| v.inside)
        {
            // A short tap only changes selection on click. Holding a different
            // choice moves the lens there temporarily, with no business action.
            pending = (target.x - rail.x - offset).abs() > 0.1
                && now.saturating_duration_since(start) < Duration::from_millis(135);
            if !pending && offset >= -0.01 && offset + width <= rail.w + 0.01 {
                aim.x = rail.x + offset;
                aim.w = width;
                held = true;
            }
        }
        let mut pose = self
            .rails
            .entry(id)
            .or_insert_with(|| Selection::new(relative(rail, target), now))
            .pose(rail, aim, held, now);
        pose.moving |= pending;
        pose
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }
    fn rail() -> Face {
        Face::new(0., 4., 300., 32.)
    }
    fn first() -> Face {
        Face::new(0., 4., 50., 32.)
    }
    fn last() -> Face {
        Face::new(210., 4., 90., 32.)
    }

    #[test]
    fn idle_does_not_forget_selection_and_direction_changes_keep_velocity() {
        let start = Instant::now();
        let mut r = Reactions::default();
        assert_eq!(r.lens(3, rail(), first(), start, false).face, first());
        r.finish();
        r.begin(true);
        let t = at(start, 60_000);
        let beginning = r.lens(3, rail(), last(), t, false);
        assert!(beginning.moving);
        assert_eq!(beginning.face, first());
        let mid = r.lens(3, rail(), last(), at(t, 56), false);
        assert!(mid.face.x > 0. && mid.face.x < last().x);
        assert!(mid.face.w > first().w && mid.face.h > first().h);
        let v = r.rails[&3].center.v;
        assert!(v > 0.);
        let turn = r.lens(3, rail(), first(), at(t, 56), false);
        assert_eq!(turn.face, mid.face);
        assert_eq!(r.rails[&3].center.v, v);
        let mut end = turn;
        for i in 1..=64 {
            end = r.lens(3, rail(), first(), at(t, 56 + i * 16), false);
        }
        assert_eq!(end.face, first());
        assert!(!end.moving);
    }

    #[test]
    fn quick_tap_has_a_visible_pulse_then_completely_rests() {
        let t = Instant::now();
        let mut r = Reactions::default();
        r.down(9, t);
        assert!(r.release(at(t, 3)));
        assert!(!r.release(at(t, 4)));
        let pulse = r.response(9, at(t, 52), false);
        assert!(pulse.press > 0.65 && pulse.moving);
        let end = r.response(9, at(t, 900), false);
        assert!(!end.moving && end.press == 0.);
        r.finish();
        assert!(r.touches.is_empty());
    }

    #[test]
    fn glass_swells_around_the_optical_center_without_changing_pick_geometry() {
        let p = Response {
            hover: 1.,
            press: 1.,
            moving: false,
        };
        for (w, h) in [(32., 32.), (135., 27.), (48., 34.), (330., 40.)] {
            let face = Face::new(483.25, 12.5, w, h);
            let raised = p.raise(face);
            assert!(raised.w > w && raised.h > h);
            assert!(raised.w <= w + 6.41 && raised.h <= h + 5.2);
            let (x, y) = face.icon(17.);
            let (a, b) = raised.icon(17.);
            assert!((x - a).abs() < 0.0001 && (y - b).abs() < 0.0001);
            if w == h {
                assert_eq!(raised.w, raised.h);
            }
            assert_eq!(Response::default().raise(face), face);
        }
    }

    #[test]
    fn focus_loss_escape_and_hidden_rows_cannot_transfer_a_press() {
        let t = Instant::now();
        let mut r = Reactions::default();
        r.down(2, t);
        r.begin(false);
        assert!(r.cancelled() && !r.holding(2));
        assert_eq!(r.response(2, at(t, 20), false).press, 0.);
        r.begin(true);
        r.down(4, at(t, 22));
        assert!(!r.cancelled() && r.holding(4));
        assert!(r.cancel());
        assert!(!r.release(at(t, 40)) && r.cancelled());
        r.down(6, at(t, 45));
        r.begin(true);
        assert_eq!(r.response(5, at(t, 62), false).press, 0.);
        r.finish();
        assert!(!r.holding(6) && r.cancelled());
        assert!(r.touches.is_empty());
    }

    #[test]
    fn held_preview_never_selects_and_retreats_when_leaving() {
        let t = Instant::now();
        let mut r = Reactions::default();
        r.lens(8, rail(), first(), t, false);
        r.down(55, t);
        r.preview(8, last().x, last().w, t);
        let early = r.lens(8, rail(), first(), at(t, 76), false);
        assert!(early.moving);
        assert_eq!(early.face, first());
        r.lens(8, rail(), first(), at(t, 139), false);
        let peek = r.lens(8, rail(), first(), at(t, 274), false);
        assert!(peek.face.x > 150.);
        assert!(r.inside(55, false, at(t, 280)));
        r.lens(8, rail(), first(), at(t, 281), false);
        assert!(r.release(at(t, 292)));
        let mut pose = peek;
        for i in 1..80 {
            pose = r.lens(8, rail(), first(), at(t, 292 + i * 16), false);
        }
        assert_eq!(pose.face, first());
        assert!(!pose.moving);
    }

    #[test]
    fn reduced_motion_responds_without_springs_or_stale_previews() {
        let t = Instant::now();
        let mut r = Reactions::default();
        r.lens(7, rail(), first(), t, false);
        r.down(55, t);
        r.preview(7, last().x, last().w, t);
        let selected = r.lens(7, rail(), last(), at(t, 1), true);
        assert_eq!(selected.face, last());
        assert!(!selected.moving && r.rails.is_empty());
        let pressed = r.response(55, t, true);
        assert!(!pressed.moving && pressed.press == 1.);
        r.release(at(t, 5));
        let end = r.response(55, at(t, 6), true);
        assert!(!end.moving && end.press == 0.);
        assert_eq!(r.reveal(2, true, t, true, 36.), (1., false));
        assert_eq!(r.reveal(2, false, t, true, 36.), (0., false));
    }

    #[test]
    fn collapsed_answers_take_no_space_and_reverse_continuously() {
        let t = Instant::now();
        let mut r = Reactions::default();
        for key in 0..256 {
            assert_eq!(r.reveal(key, false, t, false, 33.), (0., false));
        }
        assert!(r.reveals.is_empty());
        assert_eq!(r.reveal(4, true, t, false, 33.), (0., true));
        let mid = r.reveal(4, true, at(t, 66), false, 33.);
        assert!(mid.0 > 0. && mid.0 < 1.);
        assert_eq!(mid, r.reveal(4, false, at(t, 66), false, 33.));
        assert_eq!(r.reveal(4, false, at(t, 600), false, 33.), (0., false));
        r.finish();
        assert!(r.reveals.is_empty());
    }

    #[test]
    fn drawer_translation_is_local_and_reopening_discards_the_old_lens() {
        let t = Instant::now();
        let mut r = Reactions::default();
        r.lens(4, rail(), first(), t, false);
        let shift = |f: Face| Face::new(f.x + 157., f.y - 48., f.w, f.h);
        let next = r.lens(4, shift(rail()), shift(first()), at(t, 15), false);
        assert_eq!(next.face, shift(first()));
        assert!(!next.moving);
        r.begin(true);
        r.finish();
        let reopen = r.lens(4, rail(), last(), at(t, 100), false);
        assert_eq!(reopen.face, last());
        assert!(!reopen.moving);
    }

    #[test]
    fn dense_input_stays_in_its_rail_and_finishes_at_all_frame_rates() {
        for step in [4, 8, 16, 33, 75, 120] {
            let t = Instant::now();
            let mut r = Reactions::default();
            let mut pose = r.lens(4, rail(), first(), t, false);
            let narrow = Face::new(105., 4., 33.4, 32.);
            for i in 1..80 {
                let to = [first(), last(), narrow, first()][i % 4];
                pose = r.lens(4, rail(), to, at(t, i as u64 * step), false);
                let f = pose.face;
                assert!(f.x >= -2.01 && f.x + f.w <= 302.01);
                assert!(f.w >= f.h - 0.001 && f.h >= 32.);
            }
            for i in 80..(80 + 1600 / step) {
                pose = r.lens(4, rail(), last(), at(t, i * step), false);
            }
            assert!(!pose.moving, "frame step {step}");
            assert_eq!(pose.face, last());
        }
    }
}
