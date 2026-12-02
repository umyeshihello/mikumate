//! Multi-display support with a single overlay window that follows the character.
//!
//! Every display (and its taskbar/Dock work area) is known in one global desktop space
//! (see `platform.rs`); behaviour runs in that space with y up. The overlay window is just
//! big enough for her and her speech bubble and is moved with her every frame, so she can
//! walk on any display's taskbar and be dragged across displays, whatever their layout.
//! The camera renders exactly the desktop rectangle the window covers.

use crate::config::Config;
use crate::hit::set_fixed;
use crate::mascot::{Mate, Model, TestMode, size_units};
use crate::platform::{self, Display};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, RawHandleWrapper, WindowResolution};

#[derive(Resource, Clone, Debug, PartialEq)]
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

    /// Displays `a` and `b` touch side by side, so she can walk from one to the other.
    #[must_use]
    pub fn adjacent(&self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.displays[a].rect, self.displays[b].rect);
        let touching = (ra.max.x - rb.min.x).abs() < 2.0 || (rb.max.x - ra.min.x).abs() < 2.0;
        touching && ra.min.y < rb.max.y && rb.min.y < ra.max.y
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

/// The desktop rectangle (y down) the overlay window currently covers.
#[derive(Resource, Clone, Copy, Default, PartialEq)]
pub struct Frame(pub Rect);

/// Window size in desktop units for a character of `s` units: room for wide poses,
/// tilting while dragged, legs dangling below the feet, and the bubble above the head.
#[must_use]
pub fn window_size(s: f32, unit: f32) -> Vec2 {
    Vec2::new((s * 1.8).max(480.0 * unit), s * 1.35 + 130.0 * unit).round()
}

/// Where the window goes: around the character's feet, or centred on the primary
/// display while there is no model (for the "choose a model" hint).
#[must_use]
pub fn frame_for(mate: &Mate, model_ready: bool, size: Vec2, desk: &Desktop) -> Rect {
    let min = if model_ready {
        Vec2::new(mate.p.x - size.x / 2.0, -mate.p.y + size.y * 0.15 - size.y)
    } else {
        desk.primary().rect.center() - size / 2.0
    };
    let min = min.round();
    Rect::from_corners(min, min + size)
}

/// Initial window settings (primary display, final size) so the first frame is right.
#[must_use]
pub fn initial_window(desk: &Desktop, cfg: &Config) -> (IVec2, WindowResolution) {
    let size = window_size(size_units(cfg, desk), desk.unit());
    let d = desk.primary();
    let phys = size * d.scale_factor * d.ui_scale;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut res = WindowResolution::new(phys.x as u32, phys.y as u32);
    if cfg!(windows) {
        // Keep the window's logical size fixed when it crosses displays with a different
        // DPI; we size and place it in physical pixels ourselves.
        res = res.with_scale_factor_override(d.scale_factor);
    }
    let pos = (d.rect.center() - size / 2.0) * d.scale_factor * d.ui_scale;
    #[allow(clippy::cast_possible_truncation)]
    (IVec2::new(pos.x as i32, pos.y as i32), res)
}

/// Move (and when the size setting changes, resize) the window to follow her.
pub fn place_window(
    _main: NonSend<crate::menu::MainThread>,
    mate: Res<Mate>,
    model: Res<Model>,
    cfg: Res<Config>,
    desk: Res<Desktop>,
    mut frame: ResMut<Frame>,
    mut windows: Query<(&mut Window, Option<&RawHandleWrapper>), With<PrimaryWindow>>,
) {
    let Ok((mut window, handle)) = windows.single_mut() else { return };
    let size = window_size(size_units(&cfg, &desk), desk.unit());
    let r = frame_for(&mate, model.ready, size, &desk);
    if frame.0 == r {
        return;
    }
    let resized = frame.0.size() != r.size();
    if cfg!(all(unix, not(target_os = "macos"))) || handle.is_none() {
        // X11 (development): winit handles physical positions directly.
        #[allow(clippy::cast_possible_truncation)]
        let pos = IVec2::new(r.min.x as i32, r.min.y as i32);
        window.position = WindowPosition::At(pos);
        if resized {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            window.resolution.set_physical_resolution(r.width() as u32, r.height() as u32);
        }
    } else if let Some(h) = handle {
        platform::move_window(h.get_window_handle(), r, resized);
    }
    frame.0 = r;
}

/// The camera renders exactly the desktop rectangle under the window.
pub fn sync_camera(mate: Res<Mate>, frame: Res<Frame>, mut q: Query<(&mut Transform, &mut Projection), With<crate::mascot::MainCamera>>) {
    let Ok((mut t, mut proj)) = q.single_mut() else { return };
    let (r, ppm) = (frame.0, mate.ppm);
    let pos = Vec3::new(r.min.x / ppm, -r.max.y / ppm, 10.0);
    if t.translation != pos {
        t.translation = pos;
    }
    if let Projection::Orthographic(o) = proj.as_mut() {
        set_fixed(o, r.width() / ppm, r.height() / ppm);
    }
}

/// Pick up display changes (plugged in/out, rearranged, rescaled, taskbar moved).
pub fn watch(
    _main: NonSend<crate::menu::MainThread>,
    time: Res<Time<Real>>,
    mut next: Local<f32>,
    mut desk: ResMut<Desktop>,
    test: Res<TestMode>,
) {
    if test.0 || time.elapsed_secs() < *next {
        return;
    }
    *next = time.elapsed_secs() + 2.0;
    let now = Desktop::detect();
    if now != *desk {
        info!("displays changed: {:?}", now.displays.iter().map(|d| d.rect).collect::<Vec<_>>());
        *desk = now;
    }
}

/// Apply overlay tweaks (window level, Dock/menu bar behaviour) once the native window exists.
pub fn tweak(_main: NonSend<crate::menu::MainThread>, mut done: Local<bool>, windows: Query<&RawHandleWrapper, With<PrimaryWindow>>) {
    if *done {
        return;
    }
    if let Ok(h) = windows.single() {
        platform::tweak_window(h.get_window_handle());
        *done = true;
    }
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
        assert!(desk.adjacent(0, 1) && desk.adjacent(1, 0));
        assert!(!desk.adjacent(0, 2), "stacked vertically: reachable by dragging only");
    }

    #[test]
    fn window_follows_the_feet() {
        let desk = Desktop { displays: vec![d(0.0, 0.0, 1920.0, 1080.0, 40.0)] };
        let mate = Mate { p: Vec2::new(1000.0, -1040.0), ..Mate::default() };
        let size = window_size(380.0, 1.0);
        let r = frame_for(&mate, true, size, &desk);
        assert!((r.center().x - 1000.0).abs() < 1.0);
        assert!(r.max.y > 1040.0 && r.min.y < 1040.0 - 380.0, "feet and head inside: {r:?}");
        let hint = frame_for(&mate, false, size, &desk);
        assert!((hint.center() - Vec2::new(960.0, 540.0)).length() < 1.0);
    }
}
