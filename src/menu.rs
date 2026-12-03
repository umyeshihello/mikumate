//! Right-click/tray menu (native menus via `muda`/`tray-icon` on Windows and macOS),
//! the model file dialog, and the voice folder actions.

use crate::config::Config;
use crate::mascot::Cmd;
use crate::voice::Voices;

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Wave,
    Dance,
    Sit,
    Bow,
    Flip,
    ToggleWindows,
    ToggleBubbles,
    ToggleMute,
    Size(u32),
    LoadModel,
    OpenVoices,
    ReloadVoices,
    Quit,
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub const SIZES: [(&str, u32); 4] = [("Small", 260), ("Medium", 380), ("Large", 520), ("Huge", 720)];

/// Apply a menu action. Shared by every platform so behaviour is identical.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn apply(action: Action, cfg: &mut Config, voices: &mut Voices, cmds: &mut Vec<Cmd>) {
    match action {
        Action::Wave => {
            cmds.push(Cmd::Wave);
        }
        Action::Dance => {
            cmds.push(Cmd::Dance);
        }
        Action::Sit => {
            cmds.push(Cmd::Sit);
        }
        Action::Bow => {
            cmds.push(Cmd::Bow);
        }
        Action::Flip => {
            cmds.push(Cmd::Flip);
        }
        Action::ToggleWindows => cfg.windows = !cfg.windows,
        Action::ToggleBubbles => cfg.bubbles = !cfg.bubbles,
        Action::ToggleMute => cfg.muted = !cfg.muted,
        Action::Size(s) => cfg.size = s,
        Action::LoadModel => {
            cmds.push(Cmd::ChooseModel);
        }
        Action::OpenVoices => open_folder(&cfg.voice_dir()),
        Action::ReloadVoices => voices.0 = crate::voice::list(cfg),
        Action::Quit => cmds.push(Cmd::Quit),
    }
    if matches!(action, Action::ToggleWindows | Action::ToggleBubbles | Action::ToggleMute | Action::Size(_)) {
        cfg.save();
        cmds.push(Cmd::ConfigChanged);
    }
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn open_folder(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(dir).spawn();
}

/// The modal model file dialog (call on the main thread; macOS requires it).
#[must_use]
pub fn choose_model() -> Option<std::path::PathBuf> {
    rfd::FileDialog::new().set_title("Choose a VRM model").add_filter("VRM", &["vrm"]).pick_file()
}

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{Action, SIZES};
    use crate::assets::ICON_PNG;
    use crate::config::Config;
    use muda::{CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
    use std::collections::HashMap;

    pub struct NativeMenu {
        menu: Menu,
        actions: HashMap<MenuId, Action>,
        windows: CheckMenuItem,
        bubbles: CheckMenuItem,
        mute: CheckMenuItem,
        sizes: Vec<(u32, CheckMenuItem)>,
        _tray: Option<tray_icon::TrayIcon>,
    }

    impl NativeMenu {
        /// Build the context menu and the tray icon (after the event loop has started).
        pub fn new(cfg: &Config) -> Self {
            let menu = Menu::new();
            let mut actions = HashMap::new();
            let mut item = |label: &str, a: Action| {
                let i = MenuItem::new(label, true, None);
                actions.insert(i.id().clone(), a);
                i
            };
            let items = [
                item("Wave", Action::Wave),
                item("Dance", Action::Dance),
                item("Sit down", Action::Sit),
                item("Bow", Action::Bow),
                item("Backflip", Action::Flip),
            ];
            let load = item("Load VRM model…", Action::LoadModel);
            let voices = item("Open voice folder", Action::OpenVoices);
            let reload = item("Reload voices", Action::ReloadVoices);
            let quit = item("Quit MikuMate", Action::Quit);
            let check = |label: &str, on: bool, a: Action, actions: &mut HashMap<MenuId, Action>| {
                let c = CheckMenuItem::new(label, true, on, None);
                actions.insert(c.id().clone(), a);
                c
            };
            let windows = check("Sit on windows", cfg.windows, Action::ToggleWindows, &mut actions);
            let bubbles = check("Speech bubbles", cfg.bubbles, Action::ToggleBubbles, &mut actions);
            let mute = check("Mute voice", cfg.muted, Action::ToggleMute, &mut actions);
            let size_menu = Submenu::new("Size", true);
            let mut sizes = Vec::new();
            for (label, s) in SIZES {
                let c = check(label, cfg.size == s, Action::Size(s), &mut actions);
                let _ = size_menu.append(&c);
                sizes.push((s, c));
            }
            for i in &items {
                let _ = menu.append(i);
            }
            let sep = || PredefinedMenuItem::separator();
            let _ = menu.append_items(&[&sep(), &windows, &bubbles, &mute, &size_menu, &sep(), &load, &voices, &reload, &sep(), &quit]);

            let tray = image::load_from_memory(ICON_PNG).ok().and_then(|img| {
                let side = if cfg!(target_os = "macos") { 36 } else { 32 };
                let img = img.resize(side, side, image::imageops::FilterType::Lanczos3).to_rgba8();
                let (w, h) = img.dimensions();
                let icon = tray_icon::Icon::from_rgba(img.into_raw(), w, h).ok()?;
                tray_icon::TrayIconBuilder::new().with_tooltip("MikuMate").with_icon(icon).with_menu(Box::new(menu.clone())).build().ok()
            });
            Self { menu, actions, windows, bubbles, mute, sizes, _tray: tray }
        }

        /// Show the context menu at the cursor over our window.
        pub fn popup(&self, handle: raw_window_handle::RawWindowHandle) {
            match handle {
                #[cfg(windows)]
                raw_window_handle::RawWindowHandle::Win32(h) => {
                    // SAFETY: the HWND belongs to our live winit window; called on the main thread.
                    unsafe { self.menu.show_context_menu_for_hwnd(h.hwnd.get(), None) };
                }
                #[cfg(target_os = "macos")]
                raw_window_handle::RawWindowHandle::AppKit(h) => {
                    // SAFETY: the NSView belongs to our live winit window; called on the main thread.
                    unsafe { self.menu.show_context_menu_for_nsview(h.ns_view.as_ptr(), None) };
                }
                _ => {}
            }
        }

        /// Actions clicked since the last call; also keeps check marks in sync.
        pub fn poll(&self, cfg: &Config) -> Vec<Action> {
            let mut out = Vec::new();
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if let Some(&a) = self.actions.get(&ev.id) {
                    out.push(a);
                }
            }
            self.windows.set_checked(cfg.windows);
            self.bubbles.set_checked(cfg.bubbles);
            self.mute.set_checked(cfg.muted);
            for (s, c) in &self.sizes {
                c.set_checked(cfg.size == *s);
            }
            out
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub use native::NativeMenu;

/// No native context menu on Linux (development platform).
#[cfg(not(any(windows, target_os = "macos")))]
pub struct NativeMenu;

#[cfg(not(any(windows, target_os = "macos")))]
impl NativeMenu {
    pub fn new(_cfg: &Config) -> Self {
        Self
    }

    #[allow(clippy::unused_self)]
    pub fn popup(&self, _handle: raw_window_handle::RawWindowHandle) {}

    #[allow(clippy::unused_self)]
    pub fn poll(&self, _cfg: &Config) -> Vec<Action> {
        Vec::new()
    }
}
