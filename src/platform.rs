//! The few OS calls winit does not cover: the primary display's work area (to stand on
//! the taskbar/Dock), the global cursor position (needed while the window is
//! click-through and receives no mouse events), and overlay window tweaks.

use bevy::math::Vec2;

/// The primary display, in the units the window is created with.
#[derive(Clone, Copy, Debug)]
pub struct Display {
    /// Top-left corner of the display in physical pixels.
    pub origin: (i32, i32),
    /// Display size in physical pixels.
    pub size: (u32, u32),
    /// Physical pixels per logical pixel.
    pub scale: f64,
    /// Height of the taskbar/Dock at the bottom of the display, in logical pixels.
    pub ground: f32,
}

#[cfg(windows)]
mod imp {
    use super::{Display, Vec2};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};

    pub fn primary_display() -> Display {
        // SAFETY: plain Win32 queries on the primary monitor; all out-pointers are valid locals.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(40), ..Default::default() };
            let _ = GetMonitorInfoW(mon, &raw mut info);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &raw mut dx, &raw mut dy);
            let scale = f64::from(dx) / 96.0;
            let m = info.rcMonitor;
            let w = info.rcWork;
            #[allow(clippy::cast_possible_truncation)]
            let ground = (f64::from(m.bottom - w.bottom) / scale) as f32;
            Display {
                origin: (m.left, m.top),
                size: (u32::try_from(m.right - m.left).unwrap_or(1920), u32::try_from(m.bottom - m.top).unwrap_or(1080)),
                scale,
                ground,
            }
        }
    }

    pub fn cursor(d: &Display) -> Option<Vec2> {
        let mut p = POINT::default();
        // SAFETY: GetCursorPos writes into a valid local POINT.
        unsafe { GetCursorPos(&raw mut p).ok()? };
        #[allow(clippy::cast_possible_truncation)]
        Some(Vec2::new((f64::from(p.x - d.origin.0) / d.scale) as f32, (f64::from(p.y - d.origin.1) / d.scale) as f32))
    }

    pub fn tweak_window(handle: raw_window_handle::RawWindowHandle, _d: &Display) {
        if let raw_window_handle::RawWindowHandle::Win32(h) = handle {
            // SAFETY: the HWND comes from winit's live window.
            unsafe {
                let _ =
                    SetWindowPos(HWND(h.hwnd.get() as *mut _), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Display, Vec2};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEvent, NSScreen, NSView, NSWindowCollectionBehavior};

    fn primary_frame(mtm: MainThreadMarker) -> Option<(objc2_foundation::NSRect, objc2_foundation::NSRect, f64)> {
        let screen = NSScreen::screens(mtm).firstObject()?;
        Some((screen.frame(), screen.visibleFrame(), screen.backingScaleFactor()))
    }

    pub fn primary_display() -> Display {
        let fallback = Display { origin: (0, 0), size: (1440, 900), scale: 1.0, ground: 0.0 };
        let Some(mtm) = MainThreadMarker::new() else { return fallback };
        let Some((frame, visible, scale)) = primary_frame(mtm) else { return fallback };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Display {
            origin: (0, 0),
            size: ((frame.size.width * scale).round() as u32, (frame.size.height * scale).round() as u32),
            scale,
            // Dock at the bottom: the visible frame starts above it.
            ground: (visible.origin.y - frame.origin.y).max(0.0) as f32,
        }
    }

    pub fn cursor(_d: &Display) -> Option<Vec2> {
        let mtm = MainThreadMarker::new()?;
        let (frame, _, _) = primary_frame(mtm)?;
        let p = NSEvent::mouseLocation();
        #[allow(clippy::cast_possible_truncation)]
        Some(Vec2::new((p.x - frame.origin.x) as f32, (frame.size.height - (p.y - frame.origin.y)) as f32))
    }

    pub fn tweak_window(handle: raw_window_handle::RawWindowHandle, _d: &Display) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // Live in the menu bar like a mascot, not in the Dock or the app switcher.
        NSApplication::sharedApplication(mtm).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let raw_window_handle::RawWindowHandle::AppKit(h) = handle else { return };
        // SAFETY: the NSView pointer comes from winit's live window, on the main thread.
        let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
        let Some(window) = view.window() else { return };
        let Some((frame, _, _)) = primary_frame(mtm) else { return };
        window.setLevel(1000); // NSScreenSaverWindowLevel, like Electron's 'screen-saver' level
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        window.setHasShadow(false);
        // Cover the menu bar and the Dock too (winit keeps windows below the menu bar).
        window.setFrame_display(frame, true);
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    //! X11 implementation, used for development and the headless self-test.
    use super::{Display, Vec2};
    use std::sync::OnceLock;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    fn conn() -> Option<&'static (RustConnection, usize)> {
        static CONN: OnceLock<Option<(RustConnection, usize)>> = OnceLock::new();
        CONN.get_or_init(|| x11rb::connect(None).ok()).as_ref()
    }

    pub fn primary_display() -> Display {
        let size = conn().map_or((1600, 900), |(c, s)| {
            let r = &c.setup().roots[*s];
            (u32::from(r.width_in_pixels), u32::from(r.height_in_pixels))
        });
        Display { origin: (0, 0), size, scale: 1.0, ground: 0.0 }
    }

    pub fn cursor(_d: &Display) -> Option<Vec2> {
        let (c, s) = conn()?;
        let p = c.query_pointer(c.setup().roots[*s].root).ok()?.reply().ok()?;
        Some(Vec2::new(f32::from(p.root_x), f32::from(p.root_y)))
    }

    pub fn tweak_window(_handle: raw_window_handle::RawWindowHandle, _d: &Display) {}
}

pub use imp::{cursor, primary_display, tweak_window};
