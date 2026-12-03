//! Other applications' windows: the platforms she can sit on.
//!
//! A port of Desktop Mate's `WindowList`: every visible top-level window of other apps,
//! front to back, polled ten times a second. A window covering its display's work area is
//! "maximized" (she cannot sit on it and moves to the taskbar instead). The window the
//! user most recently activated is remembered (`changed`, Desktop Mate's `changedWindow`):
//! while she sits on another window and the cursor is over it, she hops across.

use crate::desktop::Desktop;
use crate::geom::Rect;
use crate::platform;
use glam::Vec2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppWindow {
    pub id: u64,
    /// Visible frame in desktop units, y down.
    pub rect: Rect,
    pub maximized: bool,
}

#[derive(Default)]
pub struct Apps {
    /// Front to back.
    pub list: Vec<AppWindow>,
    pub active: Option<u64>,
    /// The window activated most recently (cleared when she is picked up).
    pub changed: Option<u64>,
    next_poll: f32,
}

/// Windows smaller than this (desktop units) are tooltips, toasts and the like.
const MIN_SIDE: f32 = 80.0;

impl Apps {
    /// Re-read the window list from the OS (at most every 0.1 s).
    pub fn poll(&mut self, now: f32, desk: &Desktop) {
        if now < self.next_poll {
            return;
        }
        self.next_poll = now + 0.1;
        self.set(platform::app_windows(), platform::foreground_window(), desk);
    }

    /// Replace the list (front to back) and the active window. Also used by the self-test.
    pub fn set(&mut self, windows: Vec<(u64, Rect)>, active: Option<u64>, desk: &Desktop) {
        self.list = windows
            .into_iter()
            .filter(|(_, r)| r.width() >= MIN_SIDE && r.height() >= MIN_SIDE)
            .map(|(id, rect)| AppWindow { id, rect, maximized: covers_work_area(rect, desk) })
            .collect();
        if active != self.active {
            if let Some(a) = active
                && self.get(a).is_some()
            {
                self.changed = Some(a);
            }
            self.active = active;
        }
        if self.changed.is_some_and(|c| self.get(c).is_none()) {
            self.changed = None;
        }
    }

    #[must_use]
    pub fn get(&self, id: u64) -> Option<&AppWindow> {
        self.list.iter().find(|w| w.id == id)
    }

    /// Whether the top edge of window `id` is visible at desktop `x` (no window in front
    /// of it covers that point).
    #[must_use]
    pub fn edge_visible(&self, id: u64, x: f32) -> bool {
        let Some(i) = self.list.iter().position(|w| w.id == id) else { return false };
        let w = &self.list[i];
        if x < w.rect.min.x || x > w.rect.max.x {
            return false;
        }
        let p = Vec2::new(x, w.rect.min.y + 2.0);
        !self.list[..i].iter().any(|f| f.rect.contains(p))
    }
}

/// Maximized or full screen: the window covers (almost) all of its display's work area.
fn covers_work_area(r: Rect, desk: &Desktop) -> bool {
    desk.displays.iter().any(|d| {
        let w = d.work;
        r.min.x <= w.min.x + 8.0 && r.min.y <= w.min.y + 8.0 && r.max.x >= w.max.x - 8.0 && r.max.y >= w.max.y - 8.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Display;

    fn desk() -> Desktop {
        let rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        Desktop { displays: vec![Display { rect, work: Rect::new(0.0, 0.0, 1920.0, 1040.0), ui_scale: 1.0, scale_factor: 1.0 }] }
    }

    #[test]
    fn tracks_windows_edges_and_activation() {
        let d = desk();
        let mut apps = Apps::default();
        let a = (1, Rect::new(100.0, 300.0, 900.0, 900.0));
        let b = (2, Rect::new(600.0, 200.0, 1400.0, 800.0)); // in front, overlaps a's top edge on 600..900
        apps.set(vec![b, a, (3, Rect::new(0.0, 0.0, 1920.0, 1040.0)), (4, Rect::new(0.0, 0.0, 20.0, 20.0))], Some(1), &d);
        assert_eq!(apps.list.len(), 3, "tiny window dropped");
        assert!(apps.get(3).unwrap().maximized && !apps.get(1).unwrap().maximized);
        assert!(apps.edge_visible(1, 300.0));
        assert!(!apps.edge_visible(1, 700.0), "covered by window 2");
        assert!(!apps.edge_visible(1, 950.0), "past the window's right edge");
        assert!(apps.edge_visible(2, 700.0));
        assert_eq!(apps.changed, Some(1));
        apps.set(vec![b, a], Some(2), &d);
        assert_eq!(apps.changed, Some(2));
        apps.set(vec![a], Some(1), &d);
        assert_eq!(apps.changed, Some(1), "closed window forgotten, new activation remembered");
    }
}
