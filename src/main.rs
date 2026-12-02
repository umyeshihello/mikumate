//! `MikuMate`: a free Desktop Mate-style desktop mascot for any VRM model.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod config;
mod hit;
mod mascot;
mod menu;
mod platform;
mod selftest;
mod ui;
mod voice;
mod vrm0;

use bevy::prelude::*;
use bevy::window::{CompositeAlphaMode, CursorOptions, PresentMode, PrimaryWindow, RawHandleWrapper, WindowLevel, WindowResolution};
use bevy_vrm1::prelude::*;
use mascot::{CursorPos, HitState, Mate, Model, Screen, TestMode};

fn main() {
    #[cfg(windows)]
    {
        // Transparent windows on Windows need a DirectComposition swapchain: DX12 with a
        // visual-based presentation system. Vulkan/GL often show a black background
        // (e.g. on NVIDIA) unless the user changes driver settings.
        for (k, v) in [("WGPU_BACKEND", "dx12"), ("WGPU_DX12_PRESENTATION_SYSTEM", "Visual")] {
            if std::env::var_os(k).is_none() {
                // SAFETY: set before any other thread exists.
                unsafe { std::env::set_var(k, v) };
            }
        }
    }
    let test_dir = std::env::var_os("MIKU_TEST").map(std::path::PathBuf::from);
    let cfg = config::Config::load();
    let display = platform::primary_display();
    #[allow(clippy::cast_possible_truncation)]
    let screen = Screen {
        display,
        w: (f64::from(display.size.0) / display.scale) as f32,
        h: (f64::from(display.size.1) / display.scale) as f32,
        ground: display.ground,
    };

    let mut app = App::new();
    assets::register(&mut app);
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "MikuMate".into(),
                    transparent: true,
                    decorations: false,
                    resizable: false,
                    has_shadow: false,
                    skip_taskbar: true,
                    window_level: WindowLevel::AlwaysOnTop,
                    position: WindowPosition::At(IVec2::new(display.origin.0, display.origin.1)),
                    resolution: WindowResolution::new(display.size.0, display.size.1),
                    composite_alpha_mode: if cfg!(windows) {
                        CompositeAlphaMode::PreMultiplied
                    } else if cfg!(target_os = "macos") {
                        CompositeAlphaMode::PostMultiplied
                    } else {
                        CompositeAlphaMode::Auto
                    },
                    present_mode: PresentMode::AutoVsync,
                    ..default()
                }),
                primary_cursor_options: Some(CursorOptions { hit_test: false, ..default() }),
                ..default()
            })
            .set(bevy::log::LogPlugin { filter: "wgpu=error,naga=warn,bevy_vrm1=warn".into(), ..default() }),
    )
    .add_plugins((VrmPlugin, VrmaPlugin, menu::MenuPlugin))
    .insert_resource(ClearColor(Color::NONE))
    .insert_resource(GlobalAmbientLight { color: Color::WHITE, brightness: 600.0, ..default() })
    .insert_resource(voice::Voices(voice::list(&cfg)))
    .insert_resource(cfg)
    .insert_resource(screen)
    .insert_resource(TestMode(test_dir.is_some()))
    .init_resource::<CursorPos>()
    .init_resource::<HitState>()
    .init_resource::<hit::HitPatch>()
    .init_resource::<Mate>()
    .init_resource::<Model>()
    .init_non_send::<voice::Audio>()
    .add_message::<mascot::Cmd>()
    .add_message::<mascot::Say>()
    .add_observer(mascot::on_vrma_loaded)
    .add_systems(Startup, (mascot::setup_scene, hit::setup, ui::setup))
    .add_systems(
        Update,
        (
            (update_screen, tweak_window, poll_cursor, mascot::mouse_input, mascot::handle_cmds, mascot::behaviour, mascot::finish_loading)
                .chain(),
            (ui::show, voice::speak, voice::lip_sync, mascot::sync_transforms, mascot::apply_expressions, mascot::reverse_sit_clip).chain(),
            (hit::follow_cursor, hit::evaluate, ui::hint, mascot::click_through, ui::place_bubble).chain(),
        )
            .chain(),
    );
    if let Some(dir) = test_dir {
        app.insert_resource(selftest::Script::new(dir)).add_systems(Update, selftest::run.after(poll_cursor).before(mascot::mouse_input));
    }
    app.run();
}

fn poll_cursor(_main: NonSend<menu::MainThread>, cursor: ResMut<CursorPos>, screen: Res<Screen>, test: Res<TestMode>) {
    mascot::poll_cursor(cursor, screen, test);
}

fn update_screen(mut screen: ResMut<Screen>, windows: Query<&Window, With<PrimaryWindow>>) {
    if let Ok(w) = windows.single()
        && (screen.w - w.width()).abs() + (screen.h - w.height()).abs() > 0.5
    {
        screen.w = w.width();
        screen.h = w.height();
    }
}

/// Apply overlay tweaks (window level, Dock/menu bar behaviour) once the native window exists.
fn tweak_window(
    _main: NonSend<menu::MainThread>,
    mut done: Local<bool>,
    screen: Res<Screen>,
    windows: Query<&RawHandleWrapper, With<PrimaryWindow>>,
) {
    if *done {
        return;
    }
    if let Ok(h) = windows.single() {
        platform::tweak_window(h.get_window_handle(), &screen.display);
        *done = true;
    }
}
