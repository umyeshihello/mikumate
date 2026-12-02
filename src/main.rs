//! `MikuMate`: a free Desktop Mate-style desktop mascot for any VRM model.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod config;
mod desktop;
mod hit;
mod mascot;
mod menu;
mod platform;
mod ragdoll;
mod selftest;
mod ui;
mod voice;
mod vrm0;

use bevy::prelude::*;
use bevy::window::{CompositeAlphaMode, CursorOptions, PresentMode, WindowLevel};
use bevy_vrm1::prelude::*;
use desktop::{Desktop, Frame};
use mascot::{CursorPos, HitState, Mate, Model, TestMode};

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
    let desk = Desktop::detect();
    let (position, resolution) = desktop::initial_window(&desk, &cfg);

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
                    position: WindowPosition::At(position),
                    resolution,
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
    .add_plugins((VrmPlugin, VrmaPlugin, menu::MenuPlugin, ragdoll::RagdollPlugin))
    .insert_resource(ClearColor(Color::NONE))
    .insert_resource(GlobalAmbientLight { color: Color::WHITE, brightness: 600.0, ..default() })
    .insert_resource(voice::Voices(voice::list(&cfg)))
    .insert_resource(cfg)
    .insert_resource(desk)
    .insert_resource(TestMode(test_dir.is_some()))
    .init_resource::<Frame>()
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
            (
                desktop::watch,
                desktop::tweak,
                poll_cursor,
                ragdoll::input,
                mascot::mouse_input,
                mascot::handle_cmds,
                mascot::behaviour,
                ragdoll::simulate,
                mascot::finish_loading,
            )
                .chain(),
            (ui::show, voice::speak, voice::lip_sync, mascot::sync_transforms, mascot::apply_expressions, mascot::reverse_sit_clip).chain(),
            (
                desktop::place_window,
                desktop::sync_camera,
                hit::follow_cursor,
                hit::evaluate,
                ui::hint,
                mascot::click_through,
                ui::place_bubble,
            )
                .chain(),
        )
            .chain(),
    );
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    app.add_systems(Last, mascot::trim_heap);
    if let Some(dir) = test_dir {
        app.insert_resource(selftest::Script::new(dir)).add_systems(Update, selftest::run.after(poll_cursor).before(ragdoll::input));
    }
    app.run();
}

/// Cursor and display queries go through `AppKit` on macOS, which requires the main thread.
fn poll_cursor(_main: NonSend<menu::MainThread>, cursor: ResMut<CursorPos>, test: Res<TestMode>) {
    mascot::poll_cursor(cursor, test);
}
