//! Right-click/tray menu (native menus via `muda`/`tray-icon` on Windows and macOS),
//! the model file dialog, and the voice folder actions.

use crate::config::Config;
use crate::mascot::Cmd;
use crate::voice::Voices;
use bevy::prelude::*;

/// Ask for the context menu at the cursor.
#[derive(Message, Clone, Copy)]
pub struct OpenMenu;

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Wave,
    Dance,
    Sit,
    Bow,
    Flip,
    ToggleWalk,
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
pub fn apply(action: Action, cfg: &mut Config, voices: &mut Voices, cmds: &mut MessageWriter<Cmd>, exit: &mut MessageWriter<AppExit>) {
    match action {
        Action::Wave => {
            cmds.write(Cmd::Wave);
        }
        Action::Dance => {
            cmds.write(Cmd::Dance);
        }
        Action::Sit => {
            cmds.write(Cmd::Sit);
        }
        Action::Bow => {
            cmds.write(Cmd::Bow);
        }
        Action::Flip => {
            cmds.write(Cmd::Flip);
        }
        Action::ToggleWalk => cfg.walk = !cfg.walk,
        Action::ToggleBubbles => cfg.bubbles = !cfg.bubbles,
        Action::ToggleMute => cfg.muted = !cfg.muted,
        Action::Size(s) => cfg.size = s,
        Action::LoadModel => {
            cmds.write(Cmd::ChooseModel);
        }
        Action::OpenVoices => open_folder(&cfg.voice_dir()),
        Action::ReloadVoices => voices.0 = crate::voice::list(cfg),
        Action::Quit => {
            exit.write(AppExit::Success);
        }
    }
    if matches!(action, Action::ToggleWalk | Action::ToggleBubbles | Action::ToggleMute | Action::Size(_)) {
        cfg.save();
        cmds.write(Cmd::ConfigChanged);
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

/// The file dialog is modal and must run on the main thread (macOS requirement),
/// hence the `NonSend` marker parameter.
pub fn choose_model(_main_thread: NonSend<MainThread>, mut want: ResMut<WantDialog>, mut out: MessageWriter<Cmd>) {
    if !std::mem::take(&mut want.0) {
        return;
    }
    if let Some(path) = rfd::FileDialog::new().set_title("Choose a VRM model").add_filter("VRM", &["vrm"]).pick_file() {
        out.write(Cmd::LoadModel(path));
    }
}

/// Set by `Cmd::ChooseModel`; the dialog system cannot read and write `Cmd` itself.
#[derive(Resource, Default)]
pub struct WantDialog(pub bool);

/// Zero-sized marker that pins systems to the main thread.
#[derive(Default)]
pub struct MainThread;

#[cfg(any(windows, target_os = "macos"))]
mod native {
    use super::{Action, OpenMenu, SIZES, apply};
    use crate::assets::ICON_PNG;
    use crate::config::Config;
    use crate::mascot::Cmd;
    use crate::voice::Voices;
    use bevy::prelude::*;
    use bevy::window::{PrimaryWindow, RawHandleWrapper};
    use muda::{CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
    use std::collections::HashMap;

    pub struct NativeMenu {
        menu: Menu,
        actions: HashMap<MenuId, Action>,
        walk: CheckMenuItem,
        bubbles: CheckMenuItem,
        mute: CheckMenuItem,
        sizes: Vec<(u32, CheckMenuItem)>,
        _tray: Option<tray_icon::TrayIcon>,
    }

    pub fn setup(world: &mut World) {
        let cfg = world.resource::<Config>().clone();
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
        let walk = check("Walk around", cfg.walk, Action::ToggleWalk, &mut actions);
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
        let _ = menu.append_items(&[&sep(), &walk, &bubbles, &mute, &size_menu, &sep(), &load, &voices, &reload, &sep(), &quit]);

        let tray = image::load_from_memory(ICON_PNG).ok().and_then(|img| {
            let img = img
                .resize(
                    if cfg!(target_os = "macos") { 36 } else { 32 },
                    if cfg!(target_os = "macos") { 36 } else { 32 },
                    image::imageops::FilterType::Lanczos3,
                )
                .to_rgba8();
            let (w, h) = img.dimensions();
            let icon = tray_icon::Icon::from_rgba(img.into_raw(), w, h).ok()?;
            tray_icon::TrayIconBuilder::new().with_tooltip("MikuMate").with_icon(icon).with_menu(Box::new(menu.clone())).build().ok()
        });
        world.insert_non_send(NativeMenu { menu, actions, walk, bubbles, mute, sizes, _tray: tray });
    }

    pub fn popup(mut reader: MessageReader<OpenMenu>, menu: NonSend<NativeMenu>, windows: Query<&RawHandleWrapper, With<PrimaryWindow>>) {
        if reader.read().count() == 0 {
            return;
        }
        let Ok(handle) = windows.single() else { return };
        match handle.get_window_handle() {
            #[cfg(windows)]
            raw_window_handle::RawWindowHandle::Win32(h) => {
                // SAFETY: the HWND belongs to our live winit window; called on the main thread.
                unsafe { menu.menu.show_context_menu_for_hwnd(h.hwnd.get(), None) };
            }
            #[cfg(target_os = "macos")]
            raw_window_handle::RawWindowHandle::AppKit(h) => {
                // SAFETY: the NSView belongs to our live winit window; called on the main thread.
                unsafe { menu.menu.show_context_menu_for_nsview(h.ns_view.as_ptr(), None) };
            }
            _ => {}
        }
    }

    pub fn poll(
        menu: NonSend<NativeMenu>,
        mut cfg: ResMut<Config>,
        mut voices: ResMut<Voices>,
        mut cmds: MessageWriter<Cmd>,
        mut exit: MessageWriter<AppExit>,
    ) {
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if let Some(&a) = menu.actions.get(&ev.id) {
                apply(a, &mut cfg, &mut voices, &mut cmds, &mut exit);
            }
        }
        // Keep check marks in sync with the config (muda toggles them itself on click,
        // radio behaviour for sizes is ours).
        menu.walk.set_checked(cfg.walk);
        menu.bubbles.set_checked(cfg.bubbles);
        menu.mute.set_checked(cfg.muted);
        for (s, c) in &menu.sizes {
            c.set_checked(cfg.size == *s);
        }
    }
}

pub struct MenuPlugin;

impl Plugin for MenuPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OpenMenu>().init_resource::<WantDialog>().insert_non_send(MainThread).add_systems(Update, choose_model);
        #[cfg(any(windows, target_os = "macos"))]
        app.add_systems(Startup, native::setup).add_systems(Update, (native::popup, native::poll));
    }
}
