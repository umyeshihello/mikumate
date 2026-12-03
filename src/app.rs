//! Application state and the per-frame update.
//!
//! One plain struct instead of an ECS: every frame runs the same steps in a fixed order
//! (input → commands → behaviour → physics → posing → window → hit test → render).

use crate::apps::Apps;
use crate::character::{self, Character, Loader, bundled_animations};
use crate::config::Config;
use crate::desktop::{self, Desktop, frame_for, window_size};
use crate::geom::Rect;
use crate::mascot::{self, Body, Button, Buttons, Cmd, Ctx, HitState, Mate, Say, Senses, State, size_units};
use crate::menu::{self, NativeMenu};
use crate::platform;
use crate::ragdoll::{self, Ragdoll};
use crate::render::{Camera, OverlayDraw, Renderer};
use crate::selftest::Script;
use crate::ui;
use crate::voice::{self, Audio, Voices};
use glam::{Quat, Vec2, Vec3};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use vrm::{HumanBone, VrmAnimation};
use winit::window::Window;

/// Overlay key of the heart image (bubbles count up from 1; `u64::MAX` marks an empty slot).
const HEART_KEY: u64 = u64::MAX - 1;

pub struct App {
    pub cfg: Config,
    pub desk: Desktop,
    /// The desktop rectangle (y down) the overlay window covers.
    pub frame: Rect,
    /// Global cursor in desktop units, y down.
    pub cursor: Option<Vec2>,
    pub hit: HitState,
    pub mate: Mate,
    /// Other apps' windows (platforms to sit on).
    pub apps: Apps,
    pub rag: Ragdoll,
    pub ch: Option<Character>,
    /// Bumped on every model load (the ragdoll's captured skeleton refers to one model).
    pub generation: u32,
    pub loader: Loader,
    anims: Arc<Vec<(&'static str, VrmAnimation)>>,
    pub buttons: Buttons,
    pub cmds: Vec<Cmd>,
    pub says: Vec<Say>,
    voices: Voices,
    audio: Audio,
    bubble: Option<(ui::Image, u64)>,
    bubble_serial: u64,
    hint: Option<ui::Image>,
    heart: Option<ui::Image>,
    pub window: Option<Arc<Window>>,
    pub renderer: Option<Renderer>,
    menu: Option<NativeMenu>,
    tweaked: bool,
    hittest: Option<bool>,
    start: Instant,
    last: Instant,
    next_watch: f32,
    pub script: Option<Script>,
    pub shot: Option<PathBuf>,
    /// Set to quit; the value is the exit code.
    pub exit: Option<i32>,
}

impl App {
    #[must_use]
    pub fn new(cfg: Config, desk: Desktop, test_dir: Option<PathBuf>) -> Self {
        let anims = Arc::new(bundled_animations());
        let voices = Voices(voice::list(&cfg));
        Self {
            cfg,
            desk,
            frame: Rect::default(),
            cursor: None,
            hit: HitState::default(),
            mate: Mate::default(),
            apps: Apps::default(),
            rag: Ragdoll::default(),
            ch: None,
            generation: 0,
            loader: Loader::default(),
            anims,
            buttons: Buttons::default(),
            cmds: Vec::new(),
            says: Vec::new(),
            voices,
            audio: Audio::default(),
            bubble: None,
            bubble_serial: 0,
            hint: None,
            heart: None,
            window: None,
            renderer: None,
            menu: None,
            tweaked: false,
            hittest: None,
            start: Instant::now(),
            last: Instant::now(),
            next_watch: 2.0,
            script: test_dir.map(Script::new),
            shot: None,
            exit: None,
        }
    }

    #[must_use]
    pub fn testing(&self) -> bool {
        self.script.is_some()
    }

    /// Called once the window and renderer exist.
    pub fn started(&mut self) {
        self.menu = Some(NativeMenu::new(&self.cfg));
        if let Some(path) = self.cfg.model_path.clone() {
            self.load(&path);
        }
    }

    #[must_use]
    pub fn elapsed(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }

    /// Texture cap for the current size setting and display scale.
    fn texture_cap(&self) -> u32 {
        crate::character::texture_cap(size_units(&self.cfg, &self.desk) * desktop::physical_per_unit(&self.desk))
    }

    fn load(&mut self, path: &std::path::Path) {
        let cap = self.texture_cap();
        self.loader.start(path, self.anims.clone(), cap);
    }

    fn sit_ratio(&self) -> f32 {
        self.anims.iter().find(|(k, _)| *k == "sit").and_then(|(_, a)| crate::assets::sit_hips_ratio(a)).unwrap_or(0.55)
    }

    /// Wire a finished background load in.
    fn finish_loading(&mut self) {
        let Some((path, result)) = self.loader.poll() else { return };
        let mut ch = match result {
            Ok(ch) => ch,
            Err(e) => {
                log::error!("load failed: {e:#}");
                return;
            }
        };
        if let Some(r) = self.renderer.as_mut() {
            r.load_model(&ch);
        }
        ch.release_cpu_data();
        self.generation += 1;
        if self.cfg.model_path.as_deref() != Some(path.as_path()) {
            self.cfg.model_path = Some(path);
            self.cfg.save();
        }
        log::info!("model loaded {} height {:.2} clips {}", ch.title, ch.height, self.anims.len());
        self.mate.hips_sit = ch.hips_rest * self.sit_ratio();
        self.mate.sit_pose = self.anims.iter().find(|(k, _)| *k == "sit").is_some_and(|(_, a)| crate::assets::starts_seated(a));
        let mut cx = Ctx { ch: &mut ch, say: &mut self.says };
        mascot::greet(&mut cx, &mut self.mate, &self.cfg, &self.desk, &self.apps);
        self.ch = Some(ch);
    }

    fn handle_cmds(&mut self) {
        for c in std::mem::take(&mut self.cmds) {
            match c {
                Cmd::ChooseModel => {
                    if let Some(p) = menu::choose_model() {
                        self.cmds.push(Cmd::LoadModel(p));
                    }
                }
                Cmd::LoadModel(path) => self.load(&path),
                Cmd::Quit => match self.ch.as_mut() {
                    // Jump out first; `tick` exits once she is gone.
                    Some(ch) if !matches!(self.mate.state, State::Exit | State::Ragdoll) => {
                        self.mate.exit(&mut Ctx { ch, say: &mut self.says });
                    }
                    _ => self.exit = Some(0),
                },
                Cmd::ConfigChanged => {
                    if let Some(ch) = &self.ch {
                        self.mate.ppm = size_units(&self.cfg, &self.desk) / ch.height;
                        // Grown past what the textures were sized for: reload them sharper.
                        if self.texture_cap() > ch.texture_cap
                            && let Some(p) = self.cfg.model_path.clone()
                        {
                            self.load(&p);
                        }
                    }
                }
                other => {
                    if let Some(ch) = self.ch.as_mut() {
                        self.mate.command(&mut Ctx { ch, say: &mut self.says }, &other);
                    }
                }
            }
        }
    }

    /// Run one frame (sets `exit` to quit).
    #[allow(clippy::too_many_lines)] // the frame, step by step, in one place
    pub fn tick(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32();
        self.last = now;
        let elapsed = self.elapsed();
        let test = self.testing();

        // Displays (plugged in/out, rearranged, rescaled, taskbar moved).
        if !test && elapsed >= self.next_watch {
            self.next_watch = elapsed + 2.0;
            let now = Desktop::detect();
            if now != self.desk {
                log::info!("displays changed: {:?}", now.displays.iter().map(|d| d.rect).collect::<Vec<_>>());
                self.desk = now;
            }
        }
        if !self.tweaked
            && let Some(h) = self.raw_handle()
        {
            platform::tweak_window(h);
            self.tweaked = true;
        }
        self.finish_loading();
        if !test {
            self.cursor = platform::cursor();
            self.apps.poll(elapsed, &self.desk);
        }
        if let Some(mut script) = self.script.take() {
            script.run(self, dt);
            self.script = Some(script);
        }

        // Input.
        let size = size_units(&self.cfg, &self.desk);
        let body = self.body();
        self.mate.unit = self.desk.unit();
        let mut open_menu = false;
        if let Some(ch) = self.ch.as_mut() {
            let mut cx = Ctx { ch, say: &mut self.says };
            ragdoll::input(
                &mut cx,
                self.generation,
                &mut self.rag,
                &mut self.mate,
                &self.buttons,
                &self.hit,
                self.cursor,
                &self.desk,
                size,
            );
            mascot::mouse_input(&mut cx, &mut self.mate, &mut self.apps, &self.buttons, self.cursor, &body, &self.hit, &mut open_menu);
        } else if self.buttons.just_pressed(Button::Left) && self.hit.over_hint {
            self.cmds.push(Cmd::ChooseModel);
        }
        if let (true, Some(m), Some(h)) = (open_menu, self.menu.as_ref(), self.raw_handle()) {
            m.popup(h);
        }
        if let Some(m) = self.menu.as_ref() {
            for a in m.poll(&self.cfg) {
                menu::apply(a, &mut self.cfg, &mut self.voices, &mut self.cmds);
            }
        }
        self.handle_cmds();

        // Behaviour and physics.
        let step = dt.min(0.05);
        if let Some(ch) = self.ch.as_mut() {
            let root_y = ch.vrm.model.scene.world_position(ch.root()).y;
            let hips_y = ch.bone_world(HumanBone::Hips).map_or(self.mate.hips_rest, |h| h.y - root_y);
            let mut cx = Ctx { ch, say: &mut self.says };
            let senses = Senses { cursor: self.cursor, body, hips_local_y: hips_y };
            self.mate.step(&mut cx, step, &self.cfg, &self.desk, &self.apps, &senses);
            ragdoll::simulate(dt, &self.desk, size, self.cursor, &mut self.rag, &mut self.mate);
        }
        if self.mate.quit {
            self.exit = Some(0);
        }

        // Lines: bubble and voice.
        for s in &self.says {
            if self.cfg.bubbles && !s.text.is_empty() {
                let scale = self.desk.primary().scale_factor;
                if let Some(img) = ui::bubble(&s.text, scale) {
                    self.bubble_serial += 1;
                    self.bubble = Some((img, self.bubble_serial));
                    self.mate.bubble_t = 3.2;
                }
            }
        }
        voice::speak(&self.says, &self.cfg, &self.voices, &mut self.audio);
        self.says.clear();
        voice::lip_sync(&mut self.mate, &self.audio);

        // Posing.
        if let Some(ch) = self.ch.as_mut() {
            let ppm = self.mate.ppm;
            ch.set_transform(
                Vec3::new(self.mate.p.x / ppm, (self.mate.p.y - self.mate.sit_drop) / ppm, 0.0),
                Quat::from_rotation_y(self.mate.facing) * Quat::from_rotation_z(self.mate.tilt),
            );
            // The eyes follow the cursor; it sits 1.2 m "in front of the screen", or close
            // to her face while she reaches for it (Desktop Mate's look target at -1.5/-0.3).
            let lean = self.mate.reach[0].max(self.mate.reach[1]);
            if let Some(c) = self.cursor {
                ch.gaze = Some(Vec3::new(c.x / ppm, -c.y / ppm, 1.2 - 0.9 * lean));
            }
            ch.head_weight = self.mate.look_weight;
            for (name, w) in self.mate.expression_weights(step) {
                ch.set_expression(name, w);
            }
            let (rag, generation) = (&self.rag, self.generation);
            let root = ch.root();
            // Hands reach for the cursor: a little in front of the shoulder.
            let arms = [ch.arm_chain(false), ch.arm_chain(true)];
            let (weights, target) = (self.mate.reach, self.mate.reach_target / ppm);
            ch.update(dt.min(0.1), |scene| {
                rag.apply_pose(generation, root, scene);
                for (chain, w) in arms.into_iter().zip(weights) {
                    if let Some(chain) = chain {
                        let z = scene.world_position(chain[0]).z + 0.3;
                        character::reach(scene, chain, Vec3::new(target.x, target.y, z), w);
                    }
                }
            });
        }

        // Window follows her; camera covers the window.
        self.place_window();
        let ppm = self.mate.ppm;
        let r = self.frame;
        let (pw, ph) = self.renderer.as_ref().map_or((1, 1), Renderer::size);
        let cam = Camera::ortho(r.min.x / ppm, r.max.x / ppm, -r.max.y / ppm, -r.min.y / ppm, (pw as f32, ph as f32));
        let patch_cam = self.cursor.map(|c| {
            let side = crate::hit::PATCH as f32 / ppm;
            let (cx, cy) = (c.x / ppm, -c.y / ppm);
            Camera::ortho(cx - side / 2.0, cx + side / 2.0, cy - side / 2.0, cy + side / 2.0, (side, side))
        });
        if let Some(rd) = self.renderer.as_ref() {
            self.hit.over_char = crate::hit::over_character(rd.patch(), self.cursor, &self.desk);
        }

        // Overlays: the hint while no model is loaded, the bubble over her head.
        let show_hint = self.ch.is_none() && !self.loader.busy();
        if show_hint && self.hint.is_none() {
            self.hint = ui::hint(self.desk.primary().scale_factor);
        }
        let k = self.desk.primary().ui_scale; // logical px per desktop unit
        let win_logical = r.size() * k;
        let to_ndc = |x: f32, y: f32, w: f32, h: f32| {
            [
                x / win_logical.x * 2.0 - 1.0,
                1.0 - (y + h) / win_logical.y * 2.0,
                (x + w) / win_logical.x * 2.0 - 1.0,
                1.0 - y / win_logical.y * 2.0,
            ]
        };
        let mut overlays: Vec<OverlayDraw<'_>> = Vec::new();
        self.hit.over_hint = false;
        if show_hint && let Some(img) = &self.hint {
            let (w, h) = img.logical_size();
            let (x, y) = (win_logical.x * 0.5 - img.anchor.0, win_logical.y * 0.4 - img.anchor.1);
            let body = Rect::new(x + img.body.0, y + img.body.1, x + img.body.0 + img.body.2, y + img.body.1 + img.body.3);
            self.hit.over_hint = self.cursor.is_some_and(|c| body.contains((c - r.min) * k));
            overlays.push(OverlayDraw { image: img, key: 0, ndc: to_ndc(x, y, w, h), opacity: 1.0 });
        }
        if self.mate.bubble_t > 0.0
            && let (Some(ch), Some((img, serial))) = (&self.ch, &self.bubble)
            && let Some(head) = ch.bone_world(HumanBone::Head)
        {
            self.mate.bubble_t -= dt;
            let h = Vec2::new(head.x * ppm, -head.y * ppm);
            let local = (h - r.min) * k;
            let top = local.y - self.cfg.size as f32 * 0.17;
            let (w, hh) = img.logical_size();
            let (x, y) = (local.x - img.anchor.0, top - img.anchor.1);
            overlays.push(OverlayDraw {
                image: img,
                key: *serial,
                ndc: to_ndc(x, y, w, hh),
                opacity: (self.mate.bubble_t * 3.0).clamp(0.0, 1.0),
            });
        }

        // Hearts from head pats: float up and fade.
        if !self.mate.hearts.is_empty() && self.heart.is_none() {
            self.heart = ui::heart(self.desk.primary().scale_factor);
        }
        if let Some(img) = &self.heart {
            for &(age, at) in &self.mate.hearts {
                let local = (Vec2::new(at.x, -at.y - age * 60.0 * self.desk.unit()) - r.min) * k;
                let (w, h) = img.logical_size();
                overlays.push(OverlayDraw {
                    image: img,
                    key: HEART_KEY,
                    ndc: to_ndc(local.x - img.anchor.0, local.y - img.anchor.1, w, h),
                    opacity: (1.4 - age).clamp(0.0, 1.0),
                });
            }
        }

        // Click-through except over her (or the hint).
        let over = self.mate.state == State::Dragged
            || self.mate.press.is_some()
            || ragdoll::holding(&self.rag)
            || self.hit.over_char
            || self.hit.over_hint;
        if self.hittest != Some(over)
            && let Some(w) = &self.window
        {
            let _ = w.set_cursor_hittest(over);
            self.hittest = Some(over);
        }

        if let Some(rd) = self.renderer.as_mut() {
            let ch = self.ch.as_ref();
            rd.render(ch, &cam, if ch.is_some() { patch_cam.as_ref() } else { None }, &overlays);
            if let Some(path) = self.shot.take()
                && let Err(e) = rd.screenshot(ch, &cam, &overlays, &path)
            {
                log::error!("screenshot {}: {e:#}", path.display());
            }
        }
        self.buttons.end_frame();
    }

    /// Head and hands in desktop units (y up), from the last posed frame.
    fn body(&self) -> Body {
        let Some(ch) = &self.ch else { return Body::default() };
        let ppm = self.mate.ppm;
        let at = |b| ch.bone_world(b).map(|v| Vec2::new(v.x, v.y) * ppm);
        Body { head: at(HumanBone::Head), hands: [at(HumanBone::RightHand), at(HumanBone::LeftHand)] }
    }

    fn raw_handle(&self) -> Option<raw_window_handle::RawWindowHandle> {
        use raw_window_handle::HasWindowHandle as _;
        self.window.as_ref()?.window_handle().ok().map(|h| h.as_raw())
    }

    /// Move (and when the size setting changes, resize) the window to follow her.
    fn place_window(&mut self) {
        let size = window_size(size_units(&self.cfg, &self.desk), self.desk.unit());
        let r = frame_for(&self.mate, self.ch.is_some(), size, &self.desk);
        if self.frame == r {
            return;
        }
        let resized = self.frame.size() != r.size();
        let phys = desktop::physical_per_unit(&self.desk);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (pw, ph) = ((r.width() * phys).round() as u32, (r.height() * phys).round() as u32);
        if cfg!(all(unix, not(target_os = "macos"))) {
            // X11 (development): winit handles physical positions directly.
            if let Some(w) = &self.window {
                #[allow(clippy::cast_possible_truncation)]
                w.set_outer_position(winit::dpi::PhysicalPosition::new(r.min.x as i32, r.min.y as i32));
                if resized {
                    let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(pw, ph));
                }
            }
        } else if let Some(h) = self.raw_handle() {
            platform::move_window(h, r, resized);
        }
        if resized && let Some(rd) = self.renderer.as_mut() {
            rd.resize(pw, ph);
        }
        self.frame = r;
    }
}
