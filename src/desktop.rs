//! Multi-display support with a single overlay window that follows the character.
//!
//! Every display (and its taskbar/Dock work area) is known in one global desktop space
//! (see `platform.rs`); behaviour runs in that space with y up. The overlay window is just
//! big enough for her and her speech bubble and is moved with her every frame, so she can
//! sit on any display's taskbar and be dragged across displays, whatever their layout.
//! The camera renders exactly the desktop rectangle the window covers.

use crate::config::Config;
use crate::geom::Rect;
use crate::mascot::{Mate, size_units};
use crate::platform::{self, Display};
use glam::Vec2;

#[derive(Clone, Debug, PartialEq)]
pub struct Desktop {
    /// Primary first.
    pub displays: Vec<Display>,
}

impl Desktop {
    #[must_use]
    pub fn detect() -> Self {
        Self { displays: platform::displays() }
    }

    #[must_use]
    pub fn primary(&self) -> &Display {
        &self.displays[0]
    }

    /// Desktop units per logical pixel of the primary display; sizes in settings are
    /// logical pixels.
    #[must_use]
    pub fn unit(&self) -> f32 {
        1.0 / self.primary().ui_scale
    }

    /// Display containing a desktop point (y down).
    #[must_use]
    pub fn at(&self, p: Vec2) -> Option<usize> {
        self.displays.iter().position(|d| d.rect.contains(p))
    }

    /// The display whose ground a character at desktop `x`, `y` (y down) stands on: one
    /// spanning that x (the one containing y, else the vertically nearest), otherwise
    /// the horizontally nearest display.
    #[must_use]
    pub fn ground_display(&self, x: f32, y: f32) -> usize {
        let dist = |lo: f32, hi: f32, v: f32| {
            if v < lo {
                lo - v
            } else if v > hi {
                v - hi
            } else {
                0.0
            }
        };
        let mut best = (0usize, f32::MAX, f32::MAX);
        for (i, d) in self.displays.iter().enumerate() {
            let key = (dist(d.rect.min.x, d.rect.max.x, x), dist(d.rect.min.y, d.rect.max.y, y));
            if key.0 < best.1 || ((key.0 - best.1).abs() < f32::EPSILON && key.1 < best.2) {
                best = (i, key.0, key.1);
            }
        }
        best.0
    }

    /// The left (or right) edge of display `i` is an outer edge of the desktop: no other
    /// display continues past it (she can hide behind it).
    #[must_use]
    pub fn outer_edge(&self, i: usize, left: bool) -> bool {
        let r = self.displays[i].rect;
        let x = if left { r.min.x } else { r.max.x };
        !self.displays.iter().enumerate().any(|(j, o)| {
            let other = if left { o.rect.max.x } else { o.rect.min.x };
            j != i && (other - x).abs() < 2.0 && o.rect.min.y < r.max.y && r.min.y < o.rect.max.y
        })
    }

    /// Where she can be, for physics: every display's work area in y-up desktop units,
    /// shrunk by `side`/`vert` (a body radius) except along edges where another display
    /// continues, so there is a wall at every outer edge and an open seam between
    /// displays that touch.
    #[must_use]
    pub fn rooms(&self, side: f32, vert: f32) -> Vec<Rect> {
        let up = |r: Rect| Rect::new(r.min.x, -r.max.y, r.max.x, -r.min.y);
        let all: Vec<Rect> = self.displays.iter().map(|d| up(d.work)).collect();
        all.iter()
            .enumerate()
            .map(|(i, r)| {
                let touches = |x: f32| {
                    all.iter().enumerate().any(|(j, o)| {
                        j != i && ((o.max.x - x).abs() < 2.0 || (o.min.x - x).abs() < 2.0) && o.min.y < r.max.y && r.min.y < o.max.y
                    })
                };
                let l = if touches(r.min.x) { 0.0 } else { side };
                let rr = if touches(r.max.x) { 0.0 } else { side };
                Rect::new(r.min.x + l, r.min.y + vert, r.max.x - rr, (r.max.y - vert).max(r.min.y + vert))
            })
            .collect()
    }

    /// `None` if `p` (y up) is inside a room, else the nearest point that is.
    #[must_use]
    pub fn confine(rooms: &[Rect], p: Vec2) -> Option<Vec2> {
        if rooms.iter().any(|r| r.contains(p)) {
            return None;
        }
        rooms.iter().map(|r| p.clamp(r.min, r.max)).min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)))
    }

    /// Ground height (y up) of display `i`: the top of its taskbar/Dock.
    #[must_use]
    pub fn ground(&self, i: usize) -> f32 {
        -self.displays[i].work.max.y
    }
}

/// Window size in desktop units for a character of `s` units: room for wide poses,
/// tilting while dragged, legs dangling below the feet, and the bubble above the head.
#[must_use]
pub fn window_size(s: f32, unit: f32) -> Vec2 {
    Vec2::new((s * 1.8).max(480.0 * unit), s * 1.35 + 130.0 * unit).round()
}

/// Where the window goes: around the posed character, or centred on the primary
/// display while there is no model (for the "choose a model" hint).
#[must_use]
pub fn frame_for(mate: &Mate, model_ready: bool, size: Vec2, desk: &Desktop) -> Rect {
    let min = if model_ready {
        // Seated animations can put the feet well below the lowered model root.
        let below_root = size.y * if mate.seated() { 0.30 } else { 0.15 };
        Vec2::new(mate.p.x - size.x / 2.0, -mate.p.y + mate.sit_drop + below_root - size.y)
    } else {
        desk.primary().rect.center() - size / 2.0
    };
    let min = min.round();
    Rect::from_corners(min, min + size)
}

/// Initial window placement on the primary display, in physical pixels: (position, size).
#[must_use]
pub fn initial_window(desk: &Desktop, cfg: &Config) -> ((i32, i32), (u32, u32)) {
    let size = window_size(size_units(cfg, desk), desk.unit());
    let k = physical_per_unit(desk);
    let phys = size * k;
    let pos = (desk.primary().rect.center() - size / 2.0) * k;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    ((pos.x as i32, pos.y as i32), (phys.x as u32, phys.y as u32))
}

/// Physical pixels per desktop unit for the window (1 on Windows/X11, the backing scale on macOS).
#[must_use]
pub fn physical_per_unit(desk: &Desktop) -> f32 {
    let d = desk.primary();
    d.scale_factor * d.ui_scale
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(x: f32, y: f32, w: f32, h: f32, taskbar: f32) -> Display {
        Display { rect: Rect::new(x, y, x + w, y + h), work: Rect::new(x, y, x + w, y + h - taskbar), ui_scale: 1.0, scale_factor: 1.0 }
    }

    #[test]
    fn picks_the_display_under_the_character() {
        // Primary 1920x1080 with a 40 px taskbar; a 1280x1024 display to its right,
        // 200 px lower; a display above the primary.
        let desk = Desktop {
            displays: vec![d(0.0, 0.0, 1920.0, 1080.0, 40.0), d(1920.0, 200.0, 1280.0, 1024.0, 0.0), d(0.0, -900.0, 1600.0, 900.0, 0.0)],
        };
        assert_eq!(desk.ground_display(500.0, 1040.0), 0);
        assert_eq!(desk.ground_display(2500.0, 900.0), 1);
        assert_eq!(desk.ground_display(500.0, -300.0), 2, "dropped high up lands on the display above");
        assert_eq!(desk.ground_display(-100.0, 500.0), 0, "left of everything: nearest display");
        assert_eq!(desk.ground_display(3500.0, 500.0), 1);
        assert!((desk.ground(0) + 1040.0).abs() < 1e-3);
        assert!((desk.ground(1) + 1224.0).abs() < 1e-3);
        assert_eq!(desk.at(Vec2::new(2000.0, 300.0)), Some(1));
        assert_eq!(desk.at(Vec2::new(2000.0, 100.0)), None, "gap above the lower display");
        assert!(desk.outer_edge(0, true) && !desk.outer_edge(0, false), "right edge of the primary continues into display 2");
        assert!(desk.outer_edge(1, false) && !desk.outer_edge(1, true));
    }

    #[test]
    fn window_follows_the_feet() {
        let desk = Desktop { displays: vec![d(0.0, 0.0, 1920.0, 1080.0, 40.0)] };
        let mut mate = Mate::default();
        mate.p = Vec2::new(1000.0, -1040.0);
        let size = window_size(380.0, 1.0);
        let r = frame_for(&mate, true, size, &desk);
        assert!((r.center().x - 1000.0).abs() < 1.0);
        assert!(r.max.y > 1040.0 && r.min.y < 1040.0 - 380.0, "feet and head inside: {r:?}");
        let hint = frame_for(&mate, false, size, &desk);
        assert!((hint.center() - Vec2::new(960.0, 540.0)).length() < 1.0);
    }

    #[test]
    fn seated_window_fits_dangling_feet() {
        let desk = Desktop { displays: vec![d(0.0, 0.0, 1920.0, 1080.0, 40.0)] };
        let mut mate = Mate::default();
        mate.place = crate::mascot::PlaceType::WindowTop;
        mate.spot = Some(crate::mascot::Spot::Window(1));
        for (_, height) in crate::menu::SIZES {
            let height = height as f32;
            let size = window_size(height, desk.unit());
            mate.p = Vec2::new(1000.0, -500.0);
            mate.sit_drop = height * 0.2;
            let root_y = -mate.p.y + mate.sit_drop;
            for clip in ["sit", "picked_sit", "stroked_sit"] {
                mate.current = clip;
                let r = frame_for(&mate, true, size, &desk);
                assert_eq!(r.size(), size);
                assert!(r.max.y > root_y + height * 0.4, "{clip} at height {height}: {r:?}");
                assert!(r.min.y < root_y - height, "{clip} at height {height}: {r:?}");
            }
        }
    }
}
