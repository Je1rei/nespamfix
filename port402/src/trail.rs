//! Window-local pointer decoration. No cursor hooks, process queries or timers.
//! Keep only nonzero cells, plus nine pairs of expanding waves.
use std::{
    collections::{HashMap, VecDeque},
    time::Instant,
};
#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub x: f32,
    pub y: f32,
    pub index: usize,
    pub color: u32,
}
type Cell = (i32, i32);
type Position = (f32, f32);
#[derive(Default)]
pub struct Trail {
    cell: Position,
    last: Option<(Instant, Position)>,
    heat: HashMap<Cell, (Instant, f32)>,
    rings: VecDeque<(Instant, Position)>,
}
impl Trail {
    pub fn reset(&mut self) {
        self.last = None;
        self.heat.clear();
        self.rings.clear();
    }
    pub fn scale(&mut self, dpi: f32) {
        let v = (
            (7. * dpi).round_ties_even() / dpi,
            (10. * dpi).round_ties_even() / dpi,
        );
        if self.cell != v {
            self.reset();
            self.cell = v
        }
    }
    pub fn down(&mut self, point: Position, at: Instant) {
        self.last = None;
        if self.rings.len() >= 9 {
            self.rings.pop_front();
        }
        self.rings.push_back((at, point));
    }
    pub fn motion(&mut self, (x, y): Position, now: Instant) {
        let (w, h) = self.cell;
        if w < 1. || h < 1. || !x.is_finite() || !y.is_finite() {
            return;
        }
        let (a, b) = self
            .last
            .filter(|(t, (px, py))| {
                now.duration_since(*t).as_secs_f32() < 0.1 && (px - x).hypot(py - y) < 320.
            })
            .map_or((x, y), |(_, p)| p);
        self.last = Some((now, (x, y)));
        let (dx, dy) = (x - a, y - b);
        let len = dx * dx + dy * dy;
        for row in ((y.min(b) - 17.) / h).floor().max(0.) as i32..=((y.max(b) + 17.) / h) as i32 {
            for col in ((x.min(a) - 17.) / w).floor().max(0.) as i32..=((x.max(a) + 17.) / w) as i32
            {
                let (u, v) = ((col as f32 + 0.5) * w - a, (row as f32 + 0.5) * h - b);
                let along = if len < 0.01 {
                    0.
                } else {
                    ((u * dx + v * dy) / len).clamp(0., 1.)
                };
                let level = ((1. - (u - dx * along).hypot(v - dy * along) / 17.) * 1.35).min(1.);
                if level < 0.05 {
                    continue;
                }
                let cur = self.heat.entry((col, row)).or_insert((now, level));
                if level > cur.1 - now.duration_since(cur.0).as_secs_f32() * 1.7 {
                    *cur = (now, level)
                }
            }
        }
    }
    pub fn active(&mut self, now: Instant) -> bool {
        self.heat
            .retain(|_, (t, v)| *v - now.duration_since(*t).as_secs_f32() * 1.7 >= 0.05);
        self.rings
            .retain(|(t, _)| now.duration_since(*t).as_secs_f32() <= 0.9);
        !self.is_empty()
    }
    pub fn is_empty(&self) -> bool {
        self.heat.is_empty() && self.rings.is_empty()
    }
    pub fn frame(
        &self,
        now: Instant,
        secs: f32,
        light: bool,
        width: f32,
        height: f32,
    ) -> Vec<Tile> {
        let (w, h) = self.cell;
        if w < 1. || h < 1. || self.is_empty() {
            return Vec::new();
        }
        let mut pixels =
            HashMap::<Cell, f32>::with_capacity(self.heat.len() + self.rings.len() * 420);
        let cols = (width / w) as i32;
        let rows = (height / h) as i32;
        for (&cell, &(t, level)) in &self.heat {
            if cell.0 < cols && cell.1 < rows {
                pixels.insert(cell, level - now.duration_since(t).as_secs_f32() * 1.7);
            }
        }
        for &(t, (x, y)) in &self.rings {
            for (lag, speed, max, band, strength) in
                [(0., 380., 300., 11., 1.), (0.12, 270., 210., 8., 0.65)]
            {
                let radius = (now.duration_since(t).as_secs_f32() - lag) * speed;
                if radius < 0. || radius > max {
                    continue;
                }
                let span = radius + band * 2.;
                for r in ((y - span) / h).floor().max(0.) as i32
                    ..=(((y + span) / h) as i32).min(rows - 1)
                {
                    for c in ((x - span) / w).floor().max(0.) as i32
                        ..=(((x + span) / w) as i32).min(cols - 1)
                    {
                        let d = (((c as f32 + 0.5) * w - x).hypot((r as f32 + 0.5) * h - y)
                            - radius)
                            / band;
                        if d.abs() > 2. {
                            continue;
                        }
                        let level = (-d * d).exp() * (1. - radius / max) * strength;
                        if level >= 0.05 {
                            let v = pixels.entry((c, r)).or_default();
                            *v = level.max(*v)
                        }
                    }
                }
            }
        }
        let (faint, strong) = if light {
            ([91., 100., 117.], [11., 16., 28.])
        } else {
            ([156., 160., 170.], [255.; 3])
        };
        let tones: [u32; 14] = std::array::from_fn(|i| {
            let k = (i + 1) as f32 / 14.;
            let mut rgb = 0;
            for j in 0..3 {
                rgb = (rgb << 8) | (faint[j] + (strong[j] - faint[j]) * k).round() as u32;
            }
            (rgb << 8) | (22. + 228. * k.powf(1.25)).round() as u32
        });
        pixels
            .into_iter()
            .filter(|(_, level)| *level >= 0.05)
            .map(|((col, row), level)| {
                let hash = (col.wrapping_mul(73856093) ^ row.wrapping_mul(19349663)) & 0x7fff_ffff;
                let index = if level < 0.18 {
                    2
                } else {
                    (((hash >> 3) as u32 + (secs * 2.5 + (hash % 7) as f32 / 7.) as u32) % 2)
                        as usize
                };
                Tile {
                    x: (col as f32 + 0.5) * w,
                    y: (row as f32 + 0.5) * h,
                    index,
                    color: tones[((level * 14.) as usize).min(13)],
                }
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn cursor_gap_ripples_and_idle() {
        let mut t = Trail::default();
        t.scale(1.25);
        assert_eq!(t.cell, (7.2, 9.6));
        let at = Instant::now();
        t.motion((50., 50.), at);
        t.motion((600., 50.), at);
        assert!(t.active(at));
        assert!(
            t.frame(at, 0., false, 880., 680.)
                .iter()
                .all(|p| p.x < 70. || p.x > 580.)
        );
        assert!(!t.active(at + Duration::from_secs(1)));
        for _ in 0..20 {
            t.down((200., 200.), at)
        }
        assert_eq!(t.rings.len(), 9);
        let time = at + Duration::from_millis(330);
        let visible = t.frame(time, 0.33, true, 880., 680.);
        assert!(
            visible
                .iter()
                .any(|t| ((t.x - 200.).hypot(t.y - 200.) - 125.).abs() < 5.)
        );
        assert!(
            visible
                .iter()
                .any(|t| ((t.x - 200.).hypot(t.y - 200.) - 57.).abs() < 5.)
        );
        assert!(!t.active(at + Duration::from_secs(2)));
    }
}
