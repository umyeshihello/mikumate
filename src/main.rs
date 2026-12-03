//! `MikuMate`: a free Desktop Mate-style desktop mascot for any VRM model.
//!
//! winit window + wgpu renderer + the `vrm` crate (a Rust port of @pixiv/three-vrm).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apps;
mod assets;
mod character;
mod config;
mod desktop;
mod geom;
mod hit;
mod mascot;
mod menu;
mod platform;
mod ragdoll;
mod render;
mod selftest;
mod ui;
mod voice;

use app::App;
use desktop::Desktop;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{WindowAttributes, WindowId, WindowLevel};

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
    init_logging();
    install_crash_log();
    let test_dir = std::env::var_os("MIKU_TEST").map(std::path::PathBuf::from);
    let cfg = config::Config::load();
    let desk = Desktop::detect();
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            log::error!("no event loop: {e}");
            std::process::exit(1);
        }
    };
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut handler = Handler { app: App::new(cfg, desk, test_dir), instance: None };
    if let Err(e) = event_loop.run_app(&mut handler) {
        log::error!("event loop: {e}");
    }
    let code = handler.app.exit.unwrap_or(0);
    // Drop GPU resources before the window goes away.
    handler.app.renderer = None;
    std::process::exit(code);
}

struct Handler {
    app: App,
    instance: Option<wgpu::Instance>,
}

impl ApplicationHandler for Handler {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.app.window.is_some() {
            return;
        }
        let ((x, y), (w, h)) = desktop::initial_window(&self.app.desk, &self.app.cfg);
        #[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_mut))]
        let mut attrs = WindowAttributes::default()
            .with_title("MikuMate")
            .with_transparent(true)
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_position(winit::dpi::PhysicalPosition::new(x, y))
            .with_inner_size(winit::dpi::PhysicalSize::new(w, h));
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowAttributesExtWindows as _;
            attrs = attrs.with_skip_taskbar(true).with_no_redirection_bitmap(true);
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS as _;
            attrs = attrs.with_has_shadow(false);
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                log::error!("cannot create the window: {e}");
                self.app.exit = Some(1);
                event_loop.exit();
                return;
            }
        };
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(event_loop.owned_display_handle())));
        let size = window.inner_size();
        let renderer = instance
            .create_surface(window.clone())
            .map_err(anyhow::Error::from)
            .and_then(|surface| render::Renderer::new(&instance, surface, size.width, size.height));
        match renderer {
            Ok(r) => self.app.renderer = Some(r),
            Err(e) => {
                log::error!("no GPU renderer: {e:#}");
                self.app.exit = Some(1);
                event_loop.exit();
                return;
            }
        }
        self.instance = Some(instance);
        self.app.window = Some(window);
        self.app.started();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                self.app.tick();
                if self.app.exit.is_some() {
                    event_loop.exit();
                }
            }
            WindowEvent::Resized(s) => {
                if let Some(r) = self.app.renderer.as_mut() {
                    r.resize(s.width, s.height);
                }
            }
            WindowEvent::MouseInput { state, button, .. } if !self.app.testing() => {
                let b = match button {
                    MouseButton::Left => mascot::Button::Left,
                    MouseButton::Right => mascot::Button::Right,
                    MouseButton::Middle => mascot::Button::Middle,
                    _ => return,
                };
                match state {
                    ElementState::Pressed => self.app.buttons.press(b),
                    ElementState::Released => self.app.buttons.release(b),
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(w) = &self.app.window {
            w.request_redraw();
        }
    }
}

/// Logs go to stderr and to `<settings folder>/mikumate.log` (release builds have no
/// console on Windows). The previous run's log is kept as `mikumate.prev.log`.
struct Logger {
    file: Option<std::sync::Mutex<std::fs::File>>,
}

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        let t = m.target();
        if t.starts_with("wgpu") {
            m.level() <= log::Level::Error
        } else if t.starts_with("naga") || t.starts_with("symphonia") || t.starts_with("winit") {
            m.level() <= log::Level::Warn
        } else {
            m.level() <= log::Level::Info
        }
    }

    fn log(&self, r: &log::Record<'_>) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let line = format!("{secs:.3} {:5} {}: {}\n", r.level(), r.target(), r.args());
        eprint!("{line}");
        if let Some(f) = &self.file
            && let Ok(mut f) = f.lock()
        {
            use std::io::Write as _;
            let _ = f.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

fn init_logging() {
    let dir = config::user_data_dir();
    let file = std::fs::create_dir_all(&dir).ok().and_then(|()| {
        let path = dir.join("mikumate.log");
        let _ = std::fs::rename(&path, dir.join("mikumate.prev.log"));
        std::fs::File::create(path).ok()
    });
    let logger = Box::leak(Box::new(Logger { file: file.map(std::sync::Mutex::new) }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// Append every panic (message, location, backtrace) to `<settings folder>/crash.log`.
fn install_crash_log() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = config::user_data_dir().join("crash.log");
        let _ = std::fs::create_dir_all(config::user_data_dir());
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let thread = std::thread::current();
        let text = format!(
            "---- MikuMate {} crashed (unix time {secs}, thread {:?})\n{info}\n{}\n",
            env!("CARGO_PKG_VERSION"),
            thread.name().unwrap_or("?"),
            std::backtrace::Backtrace::force_capture()
        );
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write as _;
            let _ = f.write_all(text.as_bytes());
        }
        previous(info);
    }));
}
