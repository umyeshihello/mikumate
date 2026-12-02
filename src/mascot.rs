//! The mascot: the behaviour state machine (a port of the Electron renderer),
//! expressions, and mouse interaction.
//!
//! World units are metres. Behaviour runs in global desktop units with y up (`Mate::p`,
//! see `desktop.rs`), and the window's orthographic camera maps metres to desktop units
//! via `ppm`. The VRM itself is never scaled: spring-bone hair physics works in
//! world units and breaks when the model is scaled up to pixels.

use crate::character::Character;
use crate::config::Config;
use crate::desktop::Desktop;
use glam::Vec2;
use std::collections::HashMap;
use std::path::PathBuf;

/// Commands from the menu, tray, double-click, and self-test.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug)]
pub struct Say {
    /// Line category (`greet`, `click`, ...); voice files are matched on it.
    pub cat: String,
    pub text: String,
}

/// Whether the cursor is over an opaque pixel of the character (from `hit.rs`).
#[derive(Default)]
pub struct HitState {
    pub over_char: bool,
    pub over_hint: bool,
}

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
    /// The sit clips are seated loops (cross-fade in and out) rather than a sit-down motion.
    pub sit_pose: bool,
    pub current: &'static str,
    pub once_left: Option<f32>,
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
            sit_pose: false,
            current: "",
            once_left: None,
            click_count: 0,
            click_reset: 0.0,
            last_click: None,
            dance_left: None,
            bubble_t: 0.0,
        }
    }
}

/// Cross-fade time into and out of a seated loop.
const SIT_FADE: f32 = 0.6;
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

/// Everything a behaviour step may need to touch: the character (clips) and the lines
/// to say this frame.
pub struct Ctx<'a> {
    pub ch: &'a mut Character,
    pub say: &'a mut Vec<Say>,
}

impl Mate {
    fn set_state(&mut self, s: State) {
        self.state = s;
        self.state_time = 0.0;
    }

    /// Start a clip. `once` clips report completion through `once_left`.
    pub fn play(&mut self, cx: &mut Ctx<'_>, name: &'static str, once: bool, fade: f32) -> bool {
        if !cx.ch.has(name) {
            return false;
        }
        if self.current == name && !once && self.once_left.is_none() {
            return true;
        }
        let Some(d) = cx.ch.play(name, once, fade) else { return false };
        self.current = name;
        self.once_left = once.then_some(d);
        true
    }

    pub fn say(cx: &mut Ctx<'_>, cat: &str) {
        let pool = lines(cat);
        let text = if pool.is_empty() { cat.to_owned() } else { pick(pool).to_owned() };
        cx.say.push(Say { cat: cat.to_owned(), text });
    }

    pub fn go_idle(&mut self, cx: &mut Ctx<'_>) {
        self.set_state(State::Idle);
        self.facing_goal = 0.0;
        self.play(cx, if rnd() < 0.8 { "idle" } else { "idle2" }, false, 0.35);
        self.next_think = 4.0 + rnd() * 7.0;
        self.expr = HashMap::new();
        self.dance_left = None;
    }

    pub fn emote(&mut self, cx: &mut Ctx<'_>, name: &'static str, line: Option<&str>, ex: HashMap<&'static str, f32>) {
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

    pub fn sit_down(&mut self, cx: &mut Ctx<'_>) {
        if !cx.ch.has("sit") {
            return;
        }
        self.set_state(State::SittingDown);
        self.facing_goal = 0.0;
        if self.sit_pose {
            self.play(cx, "sit", false, SIT_FADE);
            self.once_left = Some(SIT_FADE);
        } else {
            self.play(cx, "sit", true, 0.25);
        }
        self.expr = expr(&[("relaxed", 0.6)]);
        Self::say(cx, "sit");
    }

    /// Stand up: cross-fade out of a seated loop, or play the sit-down clip backwards.
    pub fn stand_up(&mut self, cx: &mut Ctx<'_>) {
        if self.sit_pose {
            self.play(cx, "idle", false, SIT_FADE);
            self.once_left = Some(SIT_FADE);
        } else {
            cx.ch.reverse_current(1.3);
            self.once_left = cx.ch.current_duration().map(|d| d / 1.3);
        }
        self.set_state(State::StandingUp);
    }

    fn on_finished(&mut self, cx: &mut Ctx<'_>) {
        match self.state {
            State::Emote | State::Dance | State::Land | State::StandingUp => self.go_idle(cx),
            State::SittingDown => {
                self.set_state(State::Sitting);
                self.next_think = 8.0 + rnd() * 12.0;
            }
            _ => {}
        }
    }

    fn think(&mut self, cx: &mut Ctx<'_>, cfg: &Config, desk: &Desktop) {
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

    pub fn on_click(&mut self, cx: &mut Ctx<'_>) {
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

    pub fn command(&mut self, cx: &mut Ctx<'_>, cmd: &Cmd) {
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

    pub fn start_drag(&mut self, cx: &mut Ctx<'_>, cursor_world: Vec2) {
        self.grab = cursor_world - self.p;
        self.set_state(State::Held);
        let clip = if cx.ch.has("bashful") { "bashful" } else { "idle" };
        self.play(cx, clip, false, 0.2);
        self.expr = expr(&[("surprised", 0.8)]);
        Self::say(cx, "drag");
    }

    pub fn drop_now(&mut self) {
        self.set_state(State::Fall);
        self.vel *= 0.35;
    }

    /// One behaviour step (Electron's `update(dt)`).
    #[allow(clippy::too_many_lines)] // one match over the behaviour states
    pub fn step(&mut self, cx: &mut Ctx<'_>, dt: f32, cfg: &Config, desk: &Desktop, cursor: Option<Vec2>, hips_local_y: f32) {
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
                    if self.sit_pose && rnd() < 0.5 {
                        // Another seated loop (stretch, swing legs, ...) before getting up.
                        cx.ch.play("sit", false, SIT_FADE);
                        self.state_time = 0.0;
                        self.next_think = 6.0 + rnd() * 8.0;
                    } else {
                        self.stand_up(cx);
                    }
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

/// Mouse buttons this frame (winit events, or the self-test).
#[derive(Default, Clone, Copy)]
pub struct Buttons {
    down: [bool; 3],
    pressed: [bool; 3],
    released: [bool; 3],
}

#[derive(Clone, Copy)]
pub enum Button {
    Left = 0,
    Right = 1,
    Middle = 2,
}

impl Buttons {
    pub fn press(&mut self, b: Button) {
        let i = b as usize;
        if !self.down[i] {
            self.pressed[i] = true;
        }
        self.down[i] = true;
    }

    pub fn release(&mut self, b: Button) {
        let i = b as usize;
        if self.down[i] {
            self.released[i] = true;
        }
        self.down[i] = false;
    }

    #[must_use]
    pub fn just_pressed(&self, b: Button) -> bool {
        self.pressed[b as usize]
    }

    #[must_use]
    pub fn just_released(&self, b: Button) -> bool {
        self.released[b as usize]
    }

    /// Call at the end of every frame.
    pub fn end_frame(&mut self) {
        self.pressed = [false; 3];
        self.released = [false; 3];
    }
}

/// What the left/right buttons do this frame (the middle button is `ragdoll::input`).
/// `now` is seconds since start; `cursor` is desktop units, y down.
#[allow(clippy::too_many_arguments)]
pub fn mouse_input(
    cx: &mut Ctx<'_>,
    mate: &mut Mate,
    buttons: &Buttons,
    now: f64,
    cursor: Option<Vec2>,
    hit: &HitState,
    out: &mut Vec<Cmd>,
    open_menu: &mut bool,
) {
    let Some(c) = cursor else { return };
    if buttons.just_pressed(Button::Right) && hit.over_char {
        *open_menu = true;
    }
    if mate.state == State::Ragdoll {
        return; // left button is handled by `ragdoll::input`
    }
    if buttons.just_pressed(Button::Left) && hit.over_char {
        mate.press = Some((now, c));
    }
    if let Some((_, at)) = mate.press
        && mate.state != State::Held
        && c.distance(at) > 6.0
    {
        mate.start_drag(cx, Vec2::new(c.x, -c.y));
    }
    if buttons.just_released(Button::Left)
        && let Some((t0, _)) = mate.press.take()
    {
        if mate.state == State::Held {
            mate.drop_now();
        } else if now - t0 < 0.4 {
            mate.on_click(cx);
            if let Some((t1, p1)) = mate.last_click
                && now - t1 < 0.5
                && p1.distance(c) < 6.0
            {
                mate.last_click = None;
                out.push(Cmd::Dance);
            } else {
                mate.last_click = Some((now, c));
            }
        }
    }
}

/// Greet after a model has loaded and been measured.
pub fn greet(cx: &mut Ctx<'_>, mate: &mut Mate, cfg: &Config, desk: &Desktop) {
    mate.model_height = cx.ch.height;
    mate.hips_rest = cx.ch.hips_rest;
    mate.ppm = size_units(cfg, desk) / mate.model_height;
    mate.current = "";
    if !mate.placed {
        let d = desk.primary().rect;
        mate.p = Vec2::new(d.min.x + d.width() * 0.78, desk.ground(0));
        mate.placed = true;
    }
    mate.go_idle(cx);
    mate.play(cx, "wave", true, 0.35);
    mate.set_state(State::Emote);
    mate.expr = expr(&[("happy", 0.8)]);
    Mate::say(cx, "greet");
}
