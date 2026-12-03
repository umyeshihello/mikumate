//! The few OS calls winit does not cover: every display with its work area (to stand on
//! the taskbar/Dock of whichever display she is on), other apps' windows and which one is
//! active (to sit on them), the global cursor position (needed while the window is
//! click-through and receives no mouse events), moving the overlay window across displays,
//! and overlay window tweaks.
//!
//! Positions use one global "desktop" coordinate space per OS, y pointing down:
//! physical pixels of the virtual screen on Windows and X11, points relative to the
//! primary display's top-left on macOS.

use crate::geom::Rect;
use glam::Vec2;

/// One display, in desktop units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// Full display bounds.
    pub rect: Rect,
    /// Bounds minus taskbar/Dock/menu bar.
    pub work: Rect,
    /// Window logical pixels per desktop unit.
    pub ui_scale: f32,
    /// Physical pixels per logical pixel.
    pub scale_factor: f32,
}

#[cfg(windows)]
mod imp {
    use super::{Display, Rect, Vec2};
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
        GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, IsWindowVisible, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        WS_EX_TOOLWINDOW,
    };
    use windows::core::BOOL;

    const MONITORINFOF_PRIMARY: u32 = 1;

    unsafe extern "system" fn collect(mon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `&mut Vec<HMONITOR>` passed to EnumDisplayMonitors below.
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        list.push(mon);
        BOOL(1)
    }

    #[allow(clippy::cast_precision_loss)]
    fn rect(r: RECT) -> Rect {
        Rect::new(r.left as f32, r.top as f32, r.right as f32, r.bottom as f32)
    }

    pub fn displays() -> Vec<(bool, Display)> {
        let mut mons: Vec<HMONITOR> = Vec::new();
        // SAFETY: plain Win32 queries; the callback only pushes into the Vec we own.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(std::ptr::from_mut(&mut mons) as isize));
        }
        mons.into_iter()
            .filter_map(|mon| {
                let mut info = MONITORINFO { cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).ok()?, ..Default::default() };
                let (mut dx, mut dy) = (96u32, 96u32);
                // SAFETY: out-pointers are valid locals; `mon` came from EnumDisplayMonitors.
                unsafe {
                    if !GetMonitorInfoW(mon, &raw mut info).as_bool() {
                        return None;
                    }
                    let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &raw mut dx, &raw mut dy);
                }
                #[allow(clippy::cast_precision_loss)]
                let scale = dx as f32 / 96.0;
                let d = Display { rect: rect(info.rcMonitor), work: rect(info.rcWork), ui_scale: 1.0 / scale, scale_factor: scale };
                Some((info.dwFlags & MONITORINFOF_PRIMARY != 0, d))
            })
            .collect()
    }

    pub fn cursor() -> Option<Vec2> {
        let mut p = POINT::default();
        // SAFETY: GetCursorPos writes into a valid local POINT.
        unsafe { GetCursorPos(&raw mut p).ok()? };
        #[allow(clippy::cast_precision_loss)]
        Some(Vec2::new(p.x as f32, p.y as f32))
    }

    pub fn tweak_window(handle: raw_window_handle::RawWindowHandle) {
        if let raw_window_handle::RawWindowHandle::Win32(h) = handle {
            // SAFETY: the HWND comes from winit's live window.
            unsafe {
                let _ =
                    SetWindowPos(HWND(h.hwnd.get() as *mut _), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `&mut Vec<HWND>` passed to EnumWindows below.
        let list = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        list.push(hwnd);
        BOOL(1)
    }

    /// A real, visible application window: not ours, not minimized, not cloaked (other
    /// virtual desktops, suspended UWP apps), not a tool window, has a title, and not the
    /// taskbar or the desktop itself.
    fn is_app_window(hwnd: HWND, own_pid: u32) -> bool {
        // SAFETY: plain queries on a window handle from EnumWindows; out-pointers are locals.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || GetWindowTextLengthW(hwnd) == 0 {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
            if pid == own_pid {
                return false;
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
                return false;
            }
            let mut cloaked = 0u32;
            let size = u32::try_from(std::mem::size_of::<u32>()).unwrap_or(4);
            if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, std::ptr::from_mut(&mut cloaked).cast(), size).is_ok() && cloaked != 0 {
                return false;
            }
            let mut class = [0u16; 64];
            let n = usize::try_from(GetClassNameW(hwnd, &mut class)).unwrap_or(0);
            let class = String::from_utf16_lossy(&class[..n.min(class.len())]);
            !matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW")
        }
    }

    /// The visible frame (without the invisible resize borders DWM adds around it).
    fn frame(hwnd: HWND) -> Option<Rect> {
        let mut r = RECT::default();
        let size = u32::try_from(std::mem::size_of::<RECT>()).ok()?;
        // SAFETY: `r` is a valid local RECT of the size we pass.
        unsafe {
            if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, std::ptr::from_mut(&mut r).cast(), size).is_err() {
                GetWindowRect(hwnd, &raw mut r).ok()?;
            }
        }
        Some(rect(r))
    }

    pub fn app_windows() -> Vec<(u64, Rect)> {
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: the callback only pushes into the Vec we own; EnumWindows walks top-level
        // windows in z-order, front to back.
        let own = unsafe {
            let _ = EnumWindows(Some(collect_window), LPARAM(std::ptr::from_mut(&mut all) as isize));
            GetCurrentProcessId()
        };
        all.into_iter().filter(|&h| is_app_window(h, own)).filter_map(|h| Some((h.0 as usize as u64, frame(h)?))).collect()
    }

    pub fn foreground_window() -> Option<u64> {
        // SAFETY: no arguments; returns a possibly-null handle.
        let h = unsafe { GetForegroundWindow() };
        (!h.is_invalid()).then_some(h.0 as usize as u64)
    }

    /// Desktop units are physical pixels here, so the rectangle maps 1:1.
    #[allow(clippy::cast_possible_truncation)]
    pub fn move_window(handle: raw_window_handle::RawWindowHandle, r: Rect, resize: bool) {
        if let raw_window_handle::RawWindowHandle::Win32(h) = handle {
            let flags = if resize { SWP_NOACTIVATE } else { SWP_NOACTIVATE | SWP_NOSIZE };
            // SAFETY: the HWND comes from winit's live window; called on the main thread.
            unsafe {
                let _ = SetWindowPos(
                    HWND(h.hwnd.get() as *mut _),
                    Some(HWND_TOPMOST),
                    r.min.x as i32,
                    r.min.y as i32,
                    r.width() as i32,
                    r.height() as i32,
                    flags,
                );
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{Display, Rect, Vec2};
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEvent, NSScreen, NSView, NSWindowCollectionBehavior};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    /// Height of the primary screen: Cocoa's global y axis starts at its bottom edge.
    fn primary_height(mtm: MainThreadMarker) -> Option<f64> {
        Some(NSScreen::screens(mtm).firstObject()?.frame().size.height)
    }

    #[allow(clippy::cast_possible_truncation)]
    fn to_desktop(r: NSRect, ph: f64) -> Rect {
        let top = ph - (r.origin.y + r.size.height);
        Rect::new(r.origin.x as f32, top as f32, (r.origin.x + r.size.width) as f32, (top + r.size.height) as f32)
    }

    pub fn displays() -> Vec<(bool, Display)> {
        let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
        let Some(ph) = primary_height(mtm) else { return Vec::new() };
        NSScreen::screens(mtm)
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (f, v) = (s.frame(), s.visibleFrame());
                let scale = s.backingScaleFactor();
                #[allow(clippy::cast_possible_truncation)]
                let d = Display { rect: to_desktop(f, ph), work: to_desktop(v, ph), ui_scale: 1.0, scale_factor: scale as f32 };
                (i == 0, d)
            })
            .collect()
    }

    use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGRect};
    use objc2_core_graphics::{
        CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowBounds,
        kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
    };

    /// On-screen windows of other apps (normal layer), front to back, with their owner's
    /// pid. Bounds are global points with y down from the primary display's top-left, which
    /// is exactly the desktop space. Bounds need no Screen Recording permission (titles would).
    fn windows_with_pid() -> Vec<(u64, i64, Rect)> {
        let Some(list) = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            kCGNullWindowID,
        ) else {
            return Vec::new();
        };
        let own = i64::from(std::process::id());
        // SAFETY: CGWindowListCopyWindowInfo returns an array of CFDictionary<CFString, CFType>.
        let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
        let num = |d: &CFDictionary<CFString, CFType>, k: &CFString| d.get(k)?.downcast::<CFNumber>().ok()?.as_i64();
        let mut out = Vec::new();
        for d in list {
            // SAFETY: the keys are CoreGraphics' constant strings, valid for the process lifetime.
            let (layer, pid, id, bounds) =
                unsafe { (num(&d, kCGWindowLayer), num(&d, kCGWindowOwnerPID), num(&d, kCGWindowNumber), d.get(kCGWindowBounds)) };
            let (Some(0), Some(pid), Some(id), Some(bounds)) = (layer, pid, id, bounds) else { continue };
            if pid == own {
                continue;
            }
            let Ok(bounds) = bounds.downcast::<CFDictionary>() else { continue };
            let mut r = CGRect::default();
            // SAFETY: `bounds` is a CGRect dictionary representation; `r` is a valid local.
            if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &raw mut r) } {
                continue;
            }
            #[allow(clippy::cast_possible_truncation)]
            let rect =
                Rect::new(r.origin.x as f32, r.origin.y as f32, (r.origin.x + r.size.width) as f32, (r.origin.y + r.size.height) as f32);
            #[allow(clippy::cast_sign_loss)]
            out.push((id as u64, pid, rect));
        }
        out
    }

    pub fn app_windows() -> Vec<(u64, Rect)> {
        windows_with_pid().into_iter().map(|(id, _, r)| (id, r)).collect()
    }

    /// The front window of the frontmost app.
    pub fn foreground_window() -> Option<u64> {
        let app = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = i64::from(app.processIdentifier());
        windows_with_pid().into_iter().find(|w| w.1 == pid).map(|w| w.0)
    }

    pub fn cursor() -> Option<Vec2> {
        let ph = primary_height(MainThreadMarker::new()?)?;
        let p = NSEvent::mouseLocation();
        #[allow(clippy::cast_possible_truncation)]
        Some(Vec2::new(p.x as f32, (ph - p.y) as f32))
    }

    fn ns_window(handle: raw_window_handle::RawWindowHandle) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
        let raw_window_handle::RawWindowHandle::AppKit(h) = handle else { return None };
        // SAFETY: the NSView pointer comes from winit's live window, on the main thread.
        let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
        view.window()
    }

    pub fn tweak_window(handle: raw_window_handle::RawWindowHandle) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // Live in the menu bar like a mascot, not in the Dock or the app switcher.
        NSApplication::sharedApplication(mtm).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let Some(window) = ns_window(handle) else { return };
        window.setLevel(1000); // NSScreenSaverWindowLevel, like Electron's 'screen-saver' level
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        window.setHasShadow(false);
    }

    /// Desktop units are points with y down from the primary's top; Cocoa wants y up.
    /// Setting the frame directly also lets the window cover menu bars and Docks.
    pub fn move_window(handle: raw_window_handle::RawWindowHandle, r: Rect, resize: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let (Some(ph), Some(window)) = (primary_height(mtm), ns_window(handle)) else { return };
        let origin = NSPoint::new(f64::from(r.min.x), ph - f64::from(r.max.y));
        if resize {
            window.setFrame_display(NSRect::new(origin, NSSize::new(f64::from(r.width()), f64::from(r.height()))), true);
        } else {
            window.setFrameOrigin(origin);
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    //! X11 implementation, used for development and the headless self-test.
    use super::{Display, Rect, Vec2};
    use std::sync::OnceLock;
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::rust_connection::RustConnection;

    fn conn() -> Option<&'static (RustConnection, usize)> {
        static CONN: OnceLock<Option<(RustConnection, usize)>> = OnceLock::new();
        CONN.get_or_init(|| x11rb::connect(None).ok()).as_ref()
    }

    fn display(x: i16, y: i16, w: u16, h: u16) -> Display {
        let rect = Rect::new(f32::from(x), f32::from(y), f32::from(x) + f32::from(w), f32::from(y) + f32::from(h));
        Display { rect, work: rect, ui_scale: 1.0, scale_factor: 1.0 }
    }

    /// `MIKU_DISPLAYS=1600x900+0+0,1600x700+1600+200` fakes a layout (first is primary):
    /// Xvfb cannot split its screen into `RandR` monitors, and the self-test needs several.
    fn from_env() -> Option<Vec<(bool, Display)>> {
        let spec = std::env::var("MIKU_DISPLAYS").ok()?;
        spec.split(',')
            .enumerate()
            .map(|(i, m)| {
                let (size, pos) = m.trim().split_once('+')?;
                let (w, h) = size.split_once('x')?;
                let (x, y) = pos.split_once('+')?;
                Some((i == 0, display(x.parse().ok()?, y.parse().ok()?, w.parse().ok()?, h.parse().ok()?)))
            })
            .collect()
    }

    pub fn displays() -> Vec<(bool, Display)> {
        if let Some(fake) = from_env() {
            return fake;
        }
        let Some((c, s)) = conn() else { return vec![(true, display(0, 0, 1600, 900))] };
        let root = &c.setup().roots[*s];
        let monitors = c.randr_get_monitors(root.root, true).ok().and_then(|r| r.reply().ok()).map_or_else(Vec::new, |r| r.monitors);
        if monitors.is_empty() {
            return vec![(true, display(0, 0, root.width_in_pixels, root.height_in_pixels))];
        }
        monitors.iter().map(|m| (m.primary, display(m.x, m.y, m.width, m.height))).collect()
    }

    pub fn cursor() -> Option<Vec2> {
        let (c, s) = conn()?;
        let p = c.query_pointer(c.setup().roots[*s].root).ok()?.reply().ok()?;
        Some(Vec2::new(f32::from(p.root_x), f32::from(p.root_y)))
    }

    /// Other apps' windows are not tracked on X11 (development only); the self-test
    /// injects windows through `Apps::set`.
    pub fn app_windows() -> Vec<(u64, Rect)> {
        Vec::new()
    }

    pub fn foreground_window() -> Option<u64> {
        None
    }

    pub fn tweak_window(_handle: raw_window_handle::RawWindowHandle) {}

    /// Unused: on X11 the window is moved through winit (see `desktop::place_window`).
    pub fn move_window(_handle: raw_window_handle::RawWindowHandle, _r: Rect, _resize: bool) {}
}

pub use imp::{app_windows, cursor, foreground_window, move_window, tweak_window};

/// All displays, primary first, then left to right.
#[must_use]
pub fn displays() -> Vec<Display> {
    let mut all = imp::displays();
    all.sort_by(|(pa, a), (pb, b)| pb.cmp(pa).then(a.rect.min.x.total_cmp(&b.rect.min.x)).then(a.rect.min.y.total_cmp(&b.rect.min.y)));
    let mut out: Vec<Display> = all.into_iter().map(|(_, d)| d).collect();
    if out.is_empty() {
        let rect = Rect::new(0.0, 0.0, 1600.0, 900.0);
        out.push(Display { rect, work: rect, ui_scale: 1.0, scale_factor: 1.0 });
    }
    out
}
