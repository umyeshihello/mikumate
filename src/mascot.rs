//! The mascot: model loading, the behaviour state machine (a port of the Electron
//! renderer), expressions, gaze, and mouse interaction.
//!
//! World units are metres. Behaviour runs in global desktop units with y up (`Mate::p`,
//! see `desktop.rs`), and each display's orthographic camera maps metres to desktop
//! units via `ppm`. The VRM itself is never scaled: spring-bone hair physics works in
//! world units and breaks when the model is scaled up to pixels.

use crate::assets::{self, ANIMS, AnimKey, MemDir};
use crate::config::Config;
use crate::desktop::Desktop;
use crate::vrm0;
use bevy::animation::{AnimationPlayer, RepeatAnimation};
use bevy::camera::ScalingMode;
use bevy::prelude::*;
use bevy::window::CursorOptions;
use bevy_vrm1::prelude::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// Commands from the menu, tray, double-click, and self-test.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Message, Clone, Debug, PartialEq)]
pub enum Cmd {
    Wave,
    Dance,
    Sit,
    Bow,
    Flip,
    LoadModel(PathBuf),
    ChooseModel,
    ConfigChanged,
}

/// A line to show in the bubble and, if a matching voice file exists, to speak.
#[derive(Message, Clone, Debug)]
pub struct Say {
    /// Line category (`greet`, `click`, ...); voice files are matched on it.
    pub cat: String,
    pub text: String,
}

/// Global cursor in desktop units, y down. `None` when unknown.
#[derive(Resource, Default, Clone, Copy)]
pub struct CursorPos(pub Option<Vec2>);

/// Whether the cursor is over an opaque pixel of the character (from `hit.rs`).
#[derive(Resource, Default)]
pub struct HitState {
    pub over_char: bool,
    pub over_hint: bool,
}

/// True while running the scripted self-test.
#[derive(Resource, Default, Clone, Copy)]
pub struct TestMode(pub bool);

#[derive(Component)]
pub struct MainCamera;

#[derive(Component)]
pub struct GazeTarget;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Walk,
    Emote,
    Dance,
    SittingDown,
    Sitting,
    StandingUp,
    Held,
    Fall,
    Land,
    /// Limp physics body, see `ragdoll.rs`.
    Ragdoll,
}

/// The loaded model and its animation entities.
#[derive(Resource, Default)]
pub struct Model {
    pub vrm: Option<Entity>,
    pub anims: HashMap<&'static str, Entity>,
    pub loaded_anims: usize,
    pub ready: bool,
    pub measured: bool,
    pub title: String,
    pub generation: u32,
    pub sit_ratio: f32,
}

#[derive(Resource)]
pub struct Mate {
    pub state: State,
    pub state_time: f32,
    pub next_think: f32,
    pub walk_target: f32,
    pub facing: f32,
    pub facing_goal: f32,
    pub tilt: f32,
    pub vel: Vec2,
    pub grab: Vec2,
    pub press: Option<(f64, Vec2)>,
    pub expr: HashMap<&'static str, f32>,
    pub expr_now: HashMap<&'static str, f32>,
    pub blink_t: f32,
    pub talk: f32,
    pub look_weight: f32,
    pub p: Vec2,
    pub placed: bool,
    pub ppm: f32,
    pub model_height: f32,
    pub hips_rest: f32,
    pub hips_sit: f32,
    pub current: &'static str,
    pub once_left: Option<f32>,
    pub reverse_sit: bool,
    pub click_count: u32,
    pub click_reset: f32,
    pub last_click: Option<(f64, Vec2)>,
    pub dance_left: Option<f32>,
    pub bubble_t: f32,
}

impl Default for Mate {
    fn default() -> Self {
        Self {
            state: State::Idle,
            state_time: 0.0,
            next_think: 3.0,
            walk_target: 0.0,
            facing: 0.0,
            facing_goal: 0.0,
            tilt: 0.0,
            vel: Vec2::ZERO,
            grab: Vec2::ZERO,
            press: None,
            expr: HashMap::new(),
            expr_now: HashMap::new(),
            blink_t: 2.5,
            talk: 0.0,
            look_weight: 1.0,
            p: Vec2::ZERO,
            placed: false,
            ppm: 200.0,
            model_height: 1.5,
            hips_rest: 0.9,
            hips_sit: 0.5,
            current: "",
            once_left: None,
            reverse_sit: false,
            click_count: 0,
            click_reset: 0.0,
            last_click: None,
            dance_left: None,
            bubble_t: 0.0,
        }
    }
}

const DANCES: [&str; 3] = ["samba", "wavedance", "uprock"];
const EXPRESSIONS: [&str; 5] = ["happy", "relaxed", "surprised", "sad", "angry"];

pub fn lines(cat: &str) -> &'static [&'static str] {
    match cat {
        "greet" => &["Hi there! ♪", "Miku, ready to go~!", "Let's work hard today!"],
        "click" => &["Hehe, that tickles!", "Yes? ♪", "Need something?", "Leek break, maybe?", "Mi~ku mi~ku!"],
        "drag" => &["W-whoa!", "Put me down~!", "So high!"],
        "drop" => &["Safe landing!", "Ta-da!", "Phew~"],
        "idle" => &["♪ ~ ♪", "Don't forget to drink water!", "Take a little stretch break?", "La la la~"],
        "dance" => &["Let's dance! ♪", "Music time!"],
        "sit" => &["I'll sit here for a bit~"],
        "ragdoll" => &["Waaah~!", "I-I'm all floppy...", "Eep!", "Nooo my legs~"],
        "getup" => &["I-I'm okay!", "That was scary...", "Hehe, again?"],
        _ => &[],
    }
}

fn rnd() -> f32 {
    rand::random::<f32>()
}

pub fn pick<T: Copy>(items: &[T]) -> T {
    let n = items.len();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
    let i = ((rnd() * n as f32) as usize).min(n - 1);
    items[i]
}

/// Character size (settings are logical pixels of the primary display) in desktop units.
#[must_use]
pub fn size_units(cfg: &Config, desk: &Desktop) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let s = cfg.size as f32;
    s * desk.unit()
}

fn expr(pairs: &[(&'static str, f32)]) -> HashMap<&'static str, f32> {
    pairs.iter().copied().collect()
}

/// Everything a behaviour step may need to touch.
pub struct Ctx<'a, 'cw, 'cs, 'qw, 'qs, 'mw> {
    pub commands: &'a mut Commands<'cw, 'cs>,
    pub model: &'a Model,
    pub durations: &'a Query<'qw, 'qs, &'static VrmaDuration>,
    pub say: &'a mut MessageWriter<'mw, Say>,
}

impl Ctx<'_, '_, '_, '_, '_, '_> {
    fn duration(&self, key: &str) -> Option<f32> {
        let e = self.model.anims.get(key)?;
        self.durations.get(*e).ok().map(|d| d.0.as_secs_f32())
    }
}

impl Mate {
    fn set_state(&mut self, s: State) {
        self.state = s;
        self.state_time = 0.0;
    }

    /// Start a clip. `once` clips report completion through `once_left`.
    pub fn play(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>, name: &'static str, once: bool, fade: f32) -> bool {
        let Some(&entity) = cx.model.anims.get(name) else { return false };
        if self.current == name && !once && self.once_left.is_none() {
            return true;
        }
        cx.commands.trigger(PlayVrma {
            vrma: entity,
            repeat: if once { RepeatAnimation::Never } else { RepeatAnimation::Forever },
            transition_duration: Duration::from_secs_f32(fade),
            reset_spring_bones: false,
        });
        self.current = name;
        self.once_left = if once { cx.duration(name) } else { None };
        true
    }

    pub fn say(cx: &mut Ctx<'_, '_, '_, '_, '_, '_>, cat: &str) {
        let pool = lines(cat);
        let text = if pool.is_empty() { cat.to_owned() } else { pick(pool).to_owned() };
        cx.say.write(Say { cat: cat.to_owned(), text });
    }

    pub fn go_idle(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>) {
        self.set_state(State::Idle);
        self.facing_goal = 0.0;
        self.play(cx, if rnd() < 0.8 { "idle" } else { "idle2" }, false, 0.35);
        self.next_think = 4.0 + rnd() * 7.0;
        self.expr = HashMap::new();
        self.dance_left = None;
    }

    pub fn emote(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>, name: &'static str, line: Option<&str>, ex: HashMap<&'static str, f32>) {
        let dance = DANCES.contains(&name);
        self.set_state(if dance { State::Dance } else { State::Emote });
        self.facing_goal = 0.0;
        self.play(cx, name, !dance, 0.35);
        self.dance_left = dance.then_some(12.0);
        self.expr = ex;
        if let Some(l) = line {
            Self::say(cx, l);
        }
    }

    pub fn sit_down(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>) {
        if !cx.model.anims.contains_key("sit") {
            return;
        }
        self.set_state(State::SittingDown);
        self.facing_goal = 0.0;
        self.play(cx, "sit", true, 0.25);
        self.expr = expr(&[("relaxed", 0.6)]);
        Self::say(cx, "sit");
    }

    /// Stand up by playing the sit clip backwards (applied in `reverse_sit_clip`).
    pub fn stand_up(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>) {
        self.reverse_sit = true;
        self.once_left = cx.duration("sit").map(|d| d / 1.3);
        self.set_state(State::StandingUp);
    }

    fn on_finished(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>) {
        match self.state {
            State::Emote | State::Dance | State::Land | State::StandingUp => self.go_idle(cx),
            State::SittingDown => {
                self.set_state(State::Sitting);
                self.next_think = 8.0 + rnd() * 12.0;
            }
            _ => {}
        }
    }

    fn think(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>, cfg: &Config, desk: &Desktop) {
        let r = rnd();
        let size = size_units(cfg, desk);
        if cfg.walk && r < 0.45 {
            // Walk along the taskbar of the display she is on, or now and then over to a
            // display right next to it.
            let here = desk.ground_display(self.p.x, -self.p.y);
            let near: Vec<usize> = (0..desk.displays.len()).filter(|&i| i != here && desk.adjacent(here, i)).collect();
            let target = if !near.is_empty() && rnd() < 0.3 { pick(&near) } else { here };
            let d = desk.displays[target].rect;
            let margin = size * 0.4;
            self.walk_target = d.min.x + margin + rnd() * (d.width() - 2.0 * margin).max(0.0);
            if (self.walk_target - self.p.x).abs() < 60.0 {
                return self.go_idle(cx);
            }
            self.set_state(State::Walk);
            self.play(cx, "walk", false, 0.25);
            self.expr = HashMap::new();
        } else if r < 0.6 {
            let line = (rnd() < 0.5).then_some("idle");
            self.emote(cx, pick(&["wave", "happy", "bashful", "catwalk"]), line, expr(&[("happy", 0.5)]));
        } else if r < 0.72 {
            self.sit_down(cx);
        } else if r < 0.78 {
            self.emote(cx, pick(&DANCES), Some("dance"), expr(&[("happy", 0.8)]));
        } else {
            if rnd() < 0.4 {
                Self::say(cx, "idle");
            }
            self.go_idle(cx);
        }
    }

    pub fn on_click(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>) {
        if self.state == State::Sitting {
            self.stand_up(cx);
            Self::say(cx, "click");
            return;
        }
        if !matches!(self.state, State::Idle | State::Walk | State::Emote) {
            return;
        }
        self.click_count += 1;
        self.click_reset = 2.0;
        if self.click_count >= 5 {
            self.click_count = 0;
            self.emote(cx, "flip", Some("Watch this!"), expr(&[("happy", 1.0)]));
            return;
        }
        self.emote(cx, pick(&["wave", "happy", "bashful", "bow"]), Some("click"), expr(&[("happy", 0.9)]));
    }

    pub fn command(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>, cmd: &Cmd) {
        if self.state == State::Ragdoll {
            return; // middle-click her again first
        }
        match cmd {
            Cmd::Wave => self.emote(cx, "wave", Some("greet"), expr(&[("happy", 0.8)])),
            Cmd::Dance => self.emote(cx, pick(&DANCES), Some("dance"), expr(&[("happy", 0.8)])),
            Cmd::Sit => self.sit_down(cx),
            Cmd::Bow => self.emote(cx, "bow", None, expr(&[("happy", 0.6)])),
            Cmd::Flip => self.emote(cx, "flip", Some("Watch this!"), expr(&[("happy", 1.0)])),
            _ => {}
        }
    }

    pub fn start_drag(&mut self, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>, cursor_world: Vec2) {
        self.grab = cursor_world - self.p;
        self.set_state(State::Held);
        let clip = if cx.model.anims.contains_key("bashful") { "bashful" } else { "idle" };
        self.play(cx, clip, false, 0.2);
        self.expr = expr(&[("surprised", 0.8)]);
        Self::say(cx, "drag");
    }

    pub fn drop_now(&mut self) {
        self.set_state(State::Fall);
        self.vel *= 0.35;
    }

    /// One behaviour step (Electron's `update(dt)`).
    pub fn step(
        &mut self,
        cx: &mut Ctx<'_, '_, '_, '_, '_, '_>,
        dt: f32,
        cfg: &Config,
        desk: &Desktop,
        cursor: Option<Vec2>,
        hips_local_y: f32,
    ) {
        self.state_time += dt;
        if let Some(left) = self.once_left.as_mut() {
            *left -= dt;
            if *left <= 0.0 {
                self.once_left = None;
                self.on_finished(cx);
            }
        }
        if let Some(left) = self.dance_left.as_mut() {
            *left -= dt;
            if *left <= 0.0 && self.state == State::Dance {
                self.go_idle(cx);
            }
        }
        self.click_reset -= dt;
        if self.click_reset < 0.0 {
            self.click_count = 0;
        }
        let c = cursor.map_or(Vec2::splat(-9999.0), |c| Vec2::new(c.x, -c.y));
        let walk_speed = 0.85 * self.ppm;
        let ppm = self.ppm;
        match self.state {
            State::Idle => {
                if self.state_time > self.next_think {
                    self.think(cx, cfg, desk);
                }
            }
            State::Walk => {
                let dir = (self.walk_target - self.p.x).signum();
                self.facing_goal = dir * 1.25;
                if (self.facing - self.facing_goal).abs() < 0.35 {
                    self.p.x += dir * walk_speed * dt;
                }
                if (self.walk_target - self.p.x).abs() < 4.0 {
                    self.go_idle(cx);
                }
            }
            State::Sitting => {
                if self.state_time > self.next_think {
                    self.stand_up(cx);
                }
            }
            State::Held => {
                let target = c - self.grab;
                self.vel = (target - self.p) / dt.max(1e-3);
                self.p += (target - self.p) * (dt * 18.0).min(1.0);
                self.tilt += ((-self.vel.x * 0.0006).clamp(-0.5, 0.5) - self.tilt) * (dt * 6.0).min(1.0);
            }
            State::Fall => {
                self.vel.y -= 9.8 * ppm * dt;
                self.vel.x *= 0.4f32.powf(dt);
                self.p += self.vel * dt;
                self.tilt *= 0.05f32.powf(dt);
                // Walls and ceilings at the outer edges of the displays: bounce off them.
                let size = size_units(cfg, desk);
                let centre = self.p + Vec2::new(0.0, size * 0.5);
                if let Some(q) = Desktop::confine(&desk.rooms(size * 0.2, size * 0.5), centre) {
                    if (q.x - centre.x).abs() > f32::EPSILON {
                        self.p.x = q.x;
                        self.vel.x = -self.vel.x * 0.45;
                    }
                    if q.y < centre.y {
                        self.p.y = q.y - size * 0.5;
                        self.vel.y = -self.vel.y.abs() * 0.3;
                    }
                }
                let ground = desk.ground(desk.ground_display(self.p.x, -self.p.y));
                if self.p.y <= ground {
                    self.p.y = ground;
                    self.tilt = 0.0;
                    self.set_state(State::Land);
                    self.play(cx, if rnd() < 0.5 { "happy" } else { "bow" }, true, 0.15);
                    self.expr = expr(&[("happy", 0.9)]);
                    Self::say(cx, "drop");
                }
            }
            _ => {}
        }
        if !matches!(self.state, State::Held | State::Fall | State::Ragdoll) {
            let gi = desk.ground_display(self.p.x, -self.p.y);
            if self.state != State::Walk {
                // Stay on the display she stands on (walking and dragging may cross displays).
                let d = desk.displays[gi].rect;
                let m = size_units(cfg, desk) * 0.25;
                self.p.x = self.p.x.clamp(d.min.x + m, (d.max.x - m).max(d.min.x + m));
            }
            let ground = desk.ground(gi);
            // Sitting: lower the body so she sits on the taskbar edge with legs dangling.
            let mut sit_drop = 0.0;
            if matches!(self.state, State::SittingDown | State::Sitting | State::StandingUp) {
                let f = ((self.hips_rest - hips_local_y) / (self.hips_rest - self.hips_sit).max(0.05)).clamp(0.0, 1.0);
                sit_drop = f * (self.hips_sit - 0.06).max(0.0) * ppm;
            }
            self.p.y += (ground - sit_drop - self.p.y) * (dt * 12.0).min(1.0);
        }
        self.facing += (self.facing_goal - self.facing) * (dt * 7.0).min(1.0);
        let want_look = matches!(self.state, State::Idle | State::Sitting | State::Land | State::Emote) && cursor.is_some();
        self.look_weight += (f32::from(u8::from(want_look)) - self.look_weight) * (dt * 4.0).min(1.0);
    }

    /// Blink and smoothed expression weights for this frame.
    pub fn expression_weights(&mut self, dt: f32) -> Vec<(&'static str, f32)> {
        let mut out = Vec::new();
        for name in EXPRESSIONS {
            let cur = self.expr_now.get(name).copied().unwrap_or(0.0);
            let goal = self.expr.get(name).copied().unwrap_or(0.0);
            let v = cur + (goal - cur) * (dt * 8.0).min(1.0);
            self.expr_now.insert(name, v);
            out.push((name, v));
        }
        self.blink_t -= dt;
        let mut blink = 0.0;
        if self.blink_t < 0.15 {
            blink = (self.blink_t.max(0.0) / 0.15 * std::f32::consts::PI).sin();
        }
        if self.blink_t <= 0.0 {
            self.blink_t = 2.0 + rnd() * 4.0;
        }
        if self.expr.get("happy").copied().unwrap_or(0.0) > 0.5 {
            blink *= 0.3; // happy eyes are already closed-ish on most VRoid models
        }
        out.push(("blink", blink));
        out.push(("aa", self.talk));
        out
    }
}

// ---------------------------------------------------------------- loading

pub fn load_model(
    path: &std::path::Path,
    commands: &mut Commands,
    server: &AssetServer,
    mem: &MemDir,
    model: &mut Model,
    gaze: Entity,
) -> anyhow::Result<()> {
    let bytes = std::fs::read(path)?;
    let conv = vrm0::convert(&bytes)?;
    info!("model {} ({}), VRM {}", path.display(), conv.title, if conv.was_vrm0 { "0.x converted to 1.0" } else { "1.0" });
    if let Some(old) = model.vrm.take() {
        commands.entity(old).despawn();
    }
    model.generation += 1;
    let name = format!("model-{}.vrm", model.generation);
    mem.0.insert_asset(std::path::Path::new(&name), conv.bytes);
    let vrm = commands
        .spawn((
            VrmHandle(server.load(format!("mem://{name}"))),
            LookAt::Target(gaze),
            BodyTracking {
                head_weight: 0.7,
                neck_weight: 0.0,
                chest_weight: 0.0,
                spine_weight: 0.0,
                head_yaw_max: 40.0,
                head_pitch_max: 26.0,
                smoothing: 6.0,
                ..default()
            },
        ))
        .id();
    model.anims.clear();
    for (key, file, _) in ANIMS {
        let e = commands.spawn((AnimKey, VrmaHandle(server.load(format!("mem://anims/{file}"))), ChildOf(vrm))).id();
        model.anims.insert(key, e);
    }
    model.vrm = Some(vrm);
    model.loaded_anims = 0;
    model.ready = false;
    model.measured = false;
    model.title = conv.title;
    Ok(())
}

// ---------------------------------------------------------------- systems

pub fn on_vrma_loaded(trigger: On<LoadedVrma>, mut model: ResMut<Model>, keys: Query<&AnimKey>) {
    if model.vrm == Some(trigger.vrm) && keys.get(trigger.vrma).is_ok() {
        model.loaded_anims += 1;
    }
}

/// Once every clip is ready: measure the model, size it, and greet.
pub fn finish_loading(
    mut commands: Commands,
    mut model: ResMut<Model>,
    mut mate: ResMut<Mate>,
    cfg: Res<Config>,
    desk: Res<Desktop>,
    mut assets: (ResMut<Assets<Mesh>>, ResMut<Assets<Image>>, Res<AssetServer>, Res<MemDir>),
    mesh_q: Query<(&Mesh3d, &GlobalTransform)>,
    children: Query<&Children>,
    hips_q: Query<&HipsBoneEntity>,
    gt: Query<&GlobalTransform>,
    initialized: Query<(), With<Initialized>>,
    durations: Query<&'static VrmaDuration>,
    mut say: MessageWriter<Say>,
) {
    let Some(vrm) = model.vrm else { return };
    if model.ready || initialized.get(vrm).is_err() || model.loaded_anims < model.anims.len() {
        return;
    }
    // Bounding box of the bind-pose geometry, like three's Box3.setFromObject.
    let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
    let root_y = gt.get(vrm).map_or(0.0, |g| g.translation().y);
    for e in children.iter_descendants(vrm) {
        let Ok((mesh, g)) = mesh_q.get(e) else { continue };
        let Some(m) = assets.0.get(&mesh.0) else { continue };
        if let Some(bevy::mesh::VertexAttributeValues::Float32x3(ps)) = m.attribute(Mesh::ATTRIBUTE_POSITION) {
            for p in ps {
                let y = g.transform_point(Vec3::from(*p)).y - root_y;
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if max_y < min_y {
        return; // meshes not uploaded yet
    }
    mate.model_height = (max_y - min_y.min(0.0)).max(0.5);
    if let Ok(h) = hips_q.get(vrm).and_then(|h| gt.get(h.0)) {
        mate.hips_rest = h.translation().y - root_y;
    }
    mate.hips_sit = mate.hips_rest * model.sit_ratio;
    model.ready = true;
    let meshes: Vec<Entity> = children.iter_descendants(vrm).filter(|e| mesh_q.contains(*e)).collect();
    release_cpu_copies(&mut commands, &model, &meshes, &mut assets);
    mate.ppm = size_units(&cfg, &desk) / mate.model_height;
    if !mate.placed {
        let d = desk.primary().rect;
        mate.p = Vec2::new(d.min.x + d.width() * 0.78, desk.ground(0));
        mate.placed = true;
    }
    info!("model loaded {} height {:.2} clips {}", model.title, mate.model_height, model.anims.len());
    let mut cx = Ctx { commands: &mut commands, model: &model, durations: &durations, say: &mut say };
    mate.go_idle(&mut cx);
    mate.play(&mut cx, "wave", true, 0.35);
    mate.set_state(State::Emote);
    mate.expr = expr(&[("happy", 0.8)]);
    Mate::say(&mut cx, "greet");
}

/// Free what is only needed while loading: the converted `.vrm` bytes and the CPU-side
/// copies of the model's meshes and textures (the GPU keeps its own). Halves RAM use with
/// texture-heavy models. Meshes then have no CPU data for culling bounds, and she is
/// always on screen anyway, so culling is turned off for them.
fn release_cpu_copies(
    commands: &mut Commands,
    model: &Model,
    meshes: &[Entity],
    (mesh_assets, images, server, mem): &mut (ResMut<Assets<Mesh>>, ResMut<Assets<Image>>, Res<AssetServer>, Res<MemDir>),
) {
    use bevy::asset::RenderAssetUsages;
    let name = format!("model-{}.vrm", model.generation);
    mem.0.remove_asset(std::path::Path::new(&name));
    let ours = |id: bevy::asset::UntypedAssetId| server.get_path(id).is_some_and(|p| p.path().to_str() == Some(name.as_str()));
    let ids: Vec<_> = images.ids().filter(|id| ours(id.untyped())).collect();
    let n_img = ids.len();
    let bytes: usize = ids.iter().filter_map(|id| images.get(*id)).map(|i| i.data.as_ref().map_or(0, Vec::len)).sum();
    for id in ids {
        if let Some(mut img) = images.get_mut(id) {
            img.asset_usage = RenderAssetUsages::RENDER_WORLD;
        }
    }
    let ids: Vec<_> = mesh_assets.ids().filter(|id| ours(id.untyped())).collect();
    let n_mesh = ids.len();
    for id in ids {
        if let Some(mut m) = mesh_assets.get_mut(id) {
            m.asset_usage = RenderAssetUsages::RENDER_WORLD;
        }
    }
    info!("released CPU copies of {n_img} textures ({} MB) and {n_mesh} meshes", bytes >> 20);
    for &e in meshes {
        commands.entity(e).insert(bevy::camera::visibility::NoFrustumCulling);
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn trim_heap(time: Res<Time<Real>>, mut next: Local<f32>) {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    if time.elapsed_secs() > *next {
        *next = time.elapsed_secs() + 5.0;
        // SAFETY: glibc call with no preconditions.
        unsafe { malloc_trim(0) };
    }
}

pub fn poll_cursor(mut cursor: ResMut<CursorPos>, test: Res<TestMode>) {
    if !test.0 {
        cursor.0 = crate::platform::cursor();
    }
}

pub fn behaviour(
    mut commands: Commands,
    time: Res<Time>,
    model: Res<Model>,
    mut mate: ResMut<Mate>,
    cfg: Res<Config>,
    desk: Res<Desktop>,
    cursor: Res<CursorPos>,
    durations: Query<&'static VrmaDuration>,
    hips_q: Query<&HipsBoneEntity>,
    gt: Query<&GlobalTransform>,
    mut cmds: MessageReader<Cmd>,
    mut say: MessageWriter<Say>,
) {
    let Some(vrm) = model.vrm.filter(|_| model.ready) else {
        cmds.clear();
        return;
    };
    let dt = time.delta_secs().min(0.05);
    let root_y = gt.get(vrm).map_or(0.0, |g| g.translation().y);
    let hips_y = hips_q.get(vrm).and_then(|h| gt.get(h.0)).map_or(mate.hips_rest, |g| g.translation().y - root_y);
    let mut cx = Ctx { commands: &mut commands, model: &model, durations: &durations, say: &mut say };
    for c in cmds.read() {
        mate.command(&mut cx, c);
    }
    mate.step(&mut cx, dt, &cfg, &desk, cursor.0, hips_y);
}

/// Place the model and aim the gaze (cameras follow in `desktop::sync_cameras`).
pub fn sync_transforms(
    mate: Res<Mate>,
    model: Res<Model>,
    cursor: Res<CursorPos>,
    mut q: Query<&mut Transform, (Without<MainCamera>, Without<GazeTarget>)>,
    mut gaze: Query<&mut Transform, With<GazeTarget>>,
    mut tracking: Query<&mut BodyTracking>,
) {
    let Some(vrm) = model.vrm.filter(|_| model.ready) else { return };
    let ppm = mate.ppm;
    if let Ok(mut t) = q.get_mut(vrm) {
        t.translation = Vec3::new(mate.p.x / ppm, mate.p.y / ppm, 0.0);
        t.rotation = Quat::from_rotation_y(mate.facing) * Quat::from_rotation_z(mate.tilt);
    }
    // The eyes follow the cursor; it sits 1.2 m "in front of the screen".
    if let Some(c) = cursor.0
        && let Ok(mut g) = gaze.single_mut()
    {
        g.translation = Vec3::new(c.x / ppm, -c.y / ppm, 1.2);
    }
    if let Ok(mut b) = tracking.get_mut(vrm) {
        let w = 0.7 * mate.look_weight;
        if (b.head_weight - w).abs() > 1e-3 {
            b.head_weight = w;
        }
    }
}

pub fn apply_expressions(mut commands: Commands, time: Res<Time>, model: Res<Model>, mut mate: ResMut<Mate>) {
    let Some(vrm) = model.vrm.filter(|_| model.ready) else { return };
    let weights = mate.expression_weights(time.delta_secs().min(0.05));
    commands.trigger(SetExpressions::from_iter(vrm, weights));
}

/// Run the sit clip backwards for standing up (Electron used a negative timeScale).
pub fn reverse_sit_clip(mut mate: ResMut<Mate>, model: Res<Model>, mut players: Query<&mut AnimationPlayer>, children: Query<&Children>) {
    if !mate.reverse_sit {
        return;
    }
    let Some(vrm) = model.vrm else { return };
    mate.reverse_sit = false;
    for e in children.iter_descendants(vrm) {
        let Ok(mut player) = players.get_mut(e) else { continue };
        for (_, anim) in player.playing_animations_mut() {
            let end = anim.seek_time();
            anim.replay();
            anim.seek_to(end);
            anim.set_speed(-1.3);
        }
    }
}

pub fn mouse_input(
    mut commands: Commands,
    buttons: Res<ButtonInput<MouseButton>>,
    time: Res<Time<Real>>,
    model: Res<Model>,
    mut mate: ResMut<Mate>,
    cursor: Res<CursorPos>,
    hit: Res<HitState>,
    durations: Query<&'static VrmaDuration>,
    mut say: MessageWriter<Say>,
    mut out: MessageWriter<Cmd>,
    mut menu: MessageWriter<crate::menu::OpenMenu>,
) {
    let Some(c) = cursor.0 else { return };
    let now = time.elapsed_secs_f64();
    if !model.ready {
        if buttons.just_pressed(MouseButton::Left) && hit.over_hint {
            out.write(Cmd::ChooseModel);
        }
        return;
    }
    let mut cx = Ctx { commands: &mut commands, model: &model, durations: &durations, say: &mut say };
    if buttons.just_pressed(MouseButton::Right) && hit.over_char {
        menu.write(crate::menu::OpenMenu);
    }
    if mate.state == State::Ragdoll {
        return; // left button is handled by `ragdoll::input`
    }
    if buttons.just_pressed(MouseButton::Left) && hit.over_char {
        mate.press = Some((now, c));
    }
    if let Some((_, at)) = mate.press
        && mate.state != State::Held
        && c.distance(at) > 6.0
    {
        mate.start_drag(&mut cx, Vec2::new(c.x, -c.y));
    }
    if buttons.just_released(MouseButton::Left)
        && let Some((t0, _)) = mate.press.take()
    {
        if mate.state == State::Held {
            mate.drop_now();
        } else if now - t0 < 0.4 {
            mate.on_click(&mut cx);
            if let Some((t1, p1)) = mate.last_click
                && now - t1 < 0.5
                && p1.distance(c) < 6.0
            {
                mate.last_click = None;
                out.write(Cmd::Dance);
            } else {
                mate.last_click = Some((now, c));
            }
        }
    }
}

/// Make the windows clickable only over the character (or the no-model hint).
pub fn click_through(mate: Res<Mate>, hit: Res<HitState>, rag: Res<crate::ragdoll::Ragdoll>, mut windows: Query<&mut CursorOptions>) {
    let over = mate.state == State::Held || mate.press.is_some() || crate::ragdoll::holding(&rag) || hit.over_char || hit.over_hint;
    for mut opts in &mut windows {
        if opts.hit_test != over {
            opts.hit_test = over;
        }
    }
}

pub fn handle_cmds(
    mut commands: Commands,
    mut cmds: MessageReader<Cmd>,
    mut cfg: ResMut<Config>,
    desk: Res<Desktop>,
    mut model: ResMut<Model>,
    mut mate: ResMut<Mate>,
    server: Res<AssetServer>,
    mem: Res<MemDir>,
    gaze: Query<Entity, With<GazeTarget>>,
    mut want_dialog: ResMut<crate::menu::WantDialog>,
) {
    for c in cmds.read() {
        match c {
            Cmd::ChooseModel => want_dialog.0 = true,
            Cmd::LoadModel(path) => {
                let Ok(g) = gaze.single() else { continue };
                match load_model(path, &mut commands, &server, &mem, &mut model, g) {
                    Ok(()) => {
                        cfg.model_path = Some(path.clone());
                        cfg.save();
                    }
                    Err(e) => error!("load failed: {e:#}"),
                }
            }
            Cmd::ConfigChanged if model.ready => mate.ppm = size_units(&cfg, &desk) / mate.model_height,
            _ => {}
        }
    }
}

pub fn setup_scene(mut commands: Commands, cfg: Res<Config>, server: Res<AssetServer>, mem: Res<MemDir>, mut model: ResMut<Model>) {
    commands.spawn((
        MainCamera,
        Camera3d::default(),
        Camera { clear_color: ClearColorConfig::Custom(Color::NONE), ..default() },
        Projection::Orthographic(OrthographicProjection {
            near: -50.0,
            far: 50.0,
            viewport_origin: Vec2::ZERO,
            scaling_mode: ScalingMode::Fixed { width: 2.0, height: 2.0 },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(0.0, 0.0, 10.0),
    ));
    commands.spawn((
        DirectionalLight { illuminance: 2.2 * 1000.0, ..default() },
        Transform::from_xyz(0.4, 1.0, 1.2).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let gaze = commands.spawn((GazeTarget, Transform::from_xyz(0.0, 1.4, 1.2))).id();
    model.sit_ratio = assets::sit_hips_ratio().unwrap_or(0.55);
    if let Some(path) = cfg.model_path.clone()
        && let Err(e) = load_model(&path, &mut commands, &server, &mem, &mut model, gaze)
    {
        error!("load failed: {e:#}");
    }
}
