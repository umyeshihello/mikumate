//! The mascot's behaviour: a port of Desktop Mate's character state machine
//! (`MainManager` + `KStateMachine<MainManager>`), with `MikuMate`'s lines and voices.
//!
//! She never wanders off on her own. Dragging her snaps her onto the top edge of a window
//! or a taskbar (she sits there and rides along when the window moves), or onto the outer
//! left/right edge of a display (she hides behind it and peeks out when the cursor comes
//! to that edge). Let go anywhere else (or throw her) and she falls (`MikuMate`'s gravity,
//! not Desktop Mate's): she bounces off the outer screen edges and lands on a window top
//! she falls onto (and sits) or on the taskbar (and stands). Clicking her plays a reaction; patting her head ten times makes her happy;
//! after either, her hand reaches for the cursor when it hovers over it. Activating
//! another window while the cursor is over it makes her hop across from the window she
//! sits on.
//!
//! World units are metres. Behaviour runs in global desktop units with y up (`Mate::p`
//! is her feet, see `desktop.rs`), and the window's orthographic camera maps metres to
//! desktop units via `ppm`. The VRM itself is never scaled: spring-bone hair physics works
//! in world units and breaks when the model is scaled up to pixels.

use crate::apps::Apps;
use crate::character::Character;
use crate::config::Config;
use crate::desktop::Desktop;
use crate::geom::Rect;
use glam::Vec2;
use std::collections::HashMap;
use std::path::PathBuf;

/// Commands from the menu, tray and self-test.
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
    /// Jump out, then quit.
    Quit,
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

/// Desktop Mate's `MainStateType` (minus the alarm), plus the ragdoll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Jumping in after launch or a model change.
    Appearance,
    Stand,
    /// Sitting on a window's or taskbar's top edge.
    Sit,
    Dragged,
    /// Clicked (or a menu emote): a one-shot reaction, then back to Stand/Sit.
    Picked,
    /// Head-patted: a one-shot reaction, then back to Stand/Sit.
    Stroked,
    /// Hopping to the window the user activated.
    JumpWindow,
    /// Hiding behind the left/right edge of a display.
    SideHide,
    /// Jumping out before quitting.
    Exit,
    /// Falling (let go in mid-air, thrown, or her window went away).
    Fall,
    /// Limp physics body, see `ragdoll.rs`.
    Ragdoll,
}

/// Where she is attached (Desktop Mate's `PlaceType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceType {
    /// Free: standing on the ground, or falling.
    None,
    /// Sitting on a window's (or taskbar's) top edge.
    WindowTop,
    LeftEdge,
    RightEdge,
}

/// What she is attached to (Desktop Mate's `opponentWindow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// Another app's window (see `apps.rs`).
    Window(u64),
    /// The taskbar/Dock strip of display `i` (its work area's bottom edge).
    Taskbar(usize),
    /// The bounds of display `i` (for the side edges).
    Edge(usize),
}

/// `SideHideState.HideState`, plus the peek-out phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hide {
    /// Out (Desktop Mate's `None`): visible until the cursor leaves the edge.
    Out,
    /// Ducking behind the edge (3 s).
    Hiding,
    Hidden,
    /// Peeking out (3 s).
    Showing,
}

/// Head, hands (raw bones) in desktop units, y up, from the last posed frame.
#[derive(Clone, Copy, Default)]
pub struct Body {
    pub head: Option<Vec2>,
    /// Right, left.
    pub hands: [Option<Vec2>; 2],
}

/// Re-roll the standing idle every 10 s (`StandState.loopTime`).
const IDLE_LOOP: f32 = 10.0;
/// After a click or pats her hands may reach for the cursor for this long (`armIkTime`).
const ARM_IK_TIME: f32 = 10.0;
/// The appearance sequence: jump in, then decide after 3 s (`AppearanceState`).
const APPEAR_DROP: f32 = 0.6;
const APPEAR_TIME: f32 = 3.0;
const HOP_TIME: f32 = 0.9;
const EXIT_TIME: f32 = 0.9;
/// `SideHideState`: each peek/hide animation holds for 3 s.
const HIDE_TIME: f32 = 3.0;
/// Sitting reactions have no clip of their own (only expressions): this long.
const SIT_REACTION: f32 = 2.2;

/// Cross-fade time into and out of a seated loop.
const SIT_FADE: f32 = 0.6;

const STAND_IDLES: [&str; 2] = ["idle", "catwalk"];
/// Reactions (`CharaData` roles); each falls back to `MikuMate`'s own clips.
const PICKED: [&str; 4] = ["picked", "happy", "bashful", "bow"];
const STROKED: [&str; 2] = ["stroked", "happy"];
const DANGLE: [&str; 2] = ["dangle", "bashful"];
const SIT: &str = "sit";
const SEATED: [&str; 3] = [SIT, "picked_sit", "stroked_sit"];
const DANCES: [&str; 3] = ["samba", "wavedance", "uprock"];
const EXPRESSIONS: [&str; 5] = ["happy", "relaxed", "surprised", "sad", "angry"];

#[allow(clippy::struct_excessive_bools)] // independent flags, as in Desktop Mate
pub struct Mate {
    pub state: State,
    pub state_time: f32,
    pub facing: f32,
    pub facing_goal: f32,
    pub tilt: f32,
    /// Drag velocity (the ragdoll inherits it).
    pub vel: Vec2,
    /// Cursor offset from her feet while dragged. Starts where she was actually grabbed
    /// and eases to `grab_goal`, so picking her up never makes her jump.
    pub grab: Vec2,
    /// Where she hangs from the cursor (by the head or the body).
    pub grab_goal: Vec2,
    /// Desktop units per logical pixel (the drag threshold is in logical pixels).
    pub unit: f32,
    /// Cursor (y down) where the left button went down over her (`clickPoint`).
    pub press: Option<Vec2>,
    pub expr: HashMap<&'static str, f32>,
    pub expr_now: HashMap<&'static str, f32>,
    pub blink_t: f32,
    pub talk: f32,
    pub look_weight: f32,
    /// Feet, desktop units, y up.
    pub p: Vec2,
    pub placed: bool,
    pub ppm: f32,
    pub model_height: f32,
    pub hips_rest: f32,
    pub hips_sit: f32,
    /// The sit clips are seated loops (cross-fade in and out) rather than a sit-down motion.
    pub sit_pose: bool,
    /// Length of the clip started last.
    clip_len: f32,
    /// How far the body is lowered below `p` so she sits on the edge with legs dangling.
    pub sit_drop: f32,
    pub current: &'static str,
    pub bubble_t: f32,

    pub place: PlaceType,
    pub spot: Option<Spot>,
    /// Position on the spot's rectangle, 0..1 (`opponentAnchorX/Y`).
    pub anchor: Vec2,
    /// Hop target: spot and anchor (`toJumpWindow`, `toJumpAnchorX`), and where it started.
    pub hop: Option<(Spot, Vec2, Vec2)>,
    pub hide: Hide,
    hide_t: f32,
    hide_out: f32,
    idle_t: f32,
    react_left: f32,
    appear_from: Vec2,
    appear_to: Vec2,
    greeted: bool,
    /// Head-pat edge counter (`nadenadeCount`).
    pub pats: u32,
    head_over: bool,
    pat_quiet: f32,
    /// The current clip allows hand IK / the state allows looking at the cursor.
    pub arm_ik: bool,
    pub look_ik: bool,
    pub arm_ik_time: f32,
    /// Hand IK weights: right, left.
    pub reach: [f32; 2],
    /// Smoothed reach target, desktop units, y up.
    pub reach_target: Vec2,
    /// Hearts: (age s, desktop position y up).
    pub hearts: Vec<(f32, Vec2)>,
    /// Set when the exit jump has finished.
    pub quit: bool,
}

impl Default for Mate {
    fn default() -> Self {
        Self {
            state: State::Stand,
            state_time: 0.0,
            facing: 0.0,
            facing_goal: 0.0,
            tilt: 0.0,
            vel: Vec2::ZERO,
            grab: Vec2::ZERO,
            grab_goal: Vec2::ZERO,
            unit: 1.0,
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
            clip_len: 0.0,
            sit_drop: 0.0,
            current: "",
            bubble_t: 0.0,
            place: PlaceType::None,
            spot: None,
            anchor: Vec2::new(0.5, 0.0),
            hop: None,
            hide: Hide::Out,
            hide_t: 0.0,
            hide_out: 0.5,
            idle_t: 0.0,
            react_left: 0.0,
            appear_from: Vec2::ZERO,
            appear_to: Vec2::ZERO,
            greeted: false,
            pats: 0,
            head_over: false,
            pat_quiet: 0.0,
            arm_ik: false,
            look_ik: false,
            arm_ik_time: 0.0,
            reach: [0.0; 2],
            reach_target: Vec2::ZERO,
            hearts: Vec::new(),
            quit: false,
        }
    }
}

pub fn lines(cat: &str) -> &'static [&'static str] {
    match cat {
        "greet" => &["Hi there! ♪", "Miku, ready to go~!", "Let's work hard today!"],
        "click" => &["Hehe, that tickles!", "Yes? ♪", "Need something?", "Leek break, maybe?", "Mi~ku mi~ku!"],
        "drag" => &["W-whoa!", "Put me down~!", "So high!"],
        "hair" => &["Not by the hair~!", "Ow, my twintails!"],
        "drop" => &["Safe landing!", "Ta-da!", "Phew~"],
        "sit" => &["I'll sit here for a bit~", "Nice view from up here!"],
        "pat" => &["Ehehe~ ♪", "That feels nice~", "More pats? ♪"],
        "hop" => &["Hop! ♪", "Coming over~"],
        "peek" => &["Peekaboo! ♪", "Found me~"],
        "dance" => &["Let's dance! ♪", "Music time!"],
        "bye" => &["See you later! ♪", "Bye-bye~"],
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

/// Frame-rate independent exponential approach: Desktop Mate's `LerpDeltaTime`,
/// `1 - (1 - dampen)^(dt·60)`.
fn damp(dampen: f32, dt: f32) -> f32 {
    (1.0 - (1.0 - dampen).powf(dt * 60.0)).clamp(0.0, 1.0)
}

/// The rectangle (y down) a spot refers to.
#[must_use]
pub fn spot_rect(spot: Spot, apps: &Apps, desk: &Desktop) -> Option<Rect> {
    match spot {
        Spot::Window(id) => apps.get(id).map(|w| w.rect),
        Spot::Taskbar(i) => {
            desk.displays.get(i).map(|d| Rect::new(d.work.min.x, d.work.max.y, d.work.max.x, d.rect.max.y.max(d.work.max.y)))
        }
        Spot::Edge(i) => desk.displays.get(i).map(|d| d.rect),
    }
}

/// The anchor point on a spot, desktop units, y up.
#[must_use]
pub fn spot_point(spot: Spot, anchor: Vec2, apps: &Apps, desk: &Desktop) -> Option<Vec2> {
    let r = spot_rect(spot, apps, desk)?;
    Some(Vec2::new(r.min.x + r.width() * anchor.x, -(r.min.y + r.height() * anchor.y)))
}

/// Everything a behaviour step may need to touch: the character (clips) and the lines
/// to say this frame.
pub struct Ctx<'a> {
    pub ch: &'a mut Character,
    pub say: &'a mut Vec<Say>,
}

/// Per-frame inputs of a behaviour step.
pub struct Senses {
    /// Global cursor, desktop units, y down.
    pub cursor: Option<Vec2>,
    pub body: Body,
    /// Hips height above the root (metres) in the current pose.
    pub hips_local_y: f32,
}

impl Mate {
    fn set_state(&mut self, s: State) {
        self.state = s;
        self.state_time = 0.0;
    }

    /// Start a clip (one of the clips with that name, at random).
    pub fn play(&mut self, cx: &mut Ctx<'_>, name: &'static str, once: bool, fade: f32) -> bool {
        if !cx.ch.has(name) {
            return false;
        }
        if self.current == name && !once {
            return true;
        }
        let Some(len) = cx.ch.play(name, once, fade) else { return false };
        self.current = name;
        self.clip_len = len;
        true
    }

    /// Play the first of `names` the character has.
    fn play_first(&mut self, cx: &mut Ctx<'_>, names: &[&'static str], once: bool, fade: f32) -> bool {
        names.iter().any(|&n| self.play(cx, n, once, fade))
    }

    fn dangle(&mut self, cx: &mut Ctx<'_>) {
        self.play_first(cx, &DANGLE, false, 0.3);
    }

    /// Sitting (or reacting while seated): the body is lowered onto the edge.
    #[must_use]
    pub fn seated(&self) -> bool {
        SEATED.contains(&self.current)
    }

    /// Start sitting: cross-fade into a seated loop, or play the sit-down clip.
    fn sit_clip(&mut self, cx: &mut Ctx<'_>) -> bool {
        if self.current == SIT {
            return true;
        }
        if self.sit_pose { self.play(cx, SIT, false, SIT_FADE) } else { self.play(cx, SIT, true, 0.5) }
    }

    pub fn say(cx: &mut Ctx<'_>, cat: &str) {
        let pool = lines(cat);
        let text = if pool.is_empty() { cat.to_owned() } else { pick(pool).to_owned() };
        cx.say.push(Say { cat: cat.to_owned(), text });
    }

    fn head_radius(&self) -> f32 {
        self.model_height * self.ppm * 0.1
    }

    // --- states ------------------------------------------------------------------------

    /// `AppearanceState`: jump in (onto the primary taskbar after launch, else back onto
    /// whatever she was on), greet, and after 3 s sit (on a spot) or stand.
    pub fn appear(&mut self, cx: &mut Ctx<'_>, startup: bool, apps: &Apps, desk: &Desktop) {
        if startup || !self.placed {
            self.spot = Some(Spot::Taskbar(0));
            self.anchor = Vec2::new(0.5, 0.0);
            self.placed = true;
        }
        if let Some(sp) = self.spot {
            self.p = spot_point(sp, self.anchor, apps, desk).unwrap_or(self.p);
        }
        self.appear_to = self.p;
        self.appear_from = self.p + Vec2::new(0.0, self.model_height * self.ppm * 1.4);
        self.greeted = false;
        self.set_state(State::Appearance);
        self.hop = None;
        self.press = None;
        self.arm_ik = false;
        self.look_ik = false;
        self.facing_goal = 0.0;
        self.dangle(cx);
        self.expr = expr(&[("happy", 0.8)]);
    }

    /// `StandState.OnEnter`: a random standing idle; hand IK as the clip allows; look at the cursor.
    pub fn stand(&mut self, cx: &mut Ctx<'_>) {
        self.set_state(State::Stand);
        self.place = PlaceType::None;
        self.spot = None;
        self.facing_goal = 0.0;
        self.play(cx, pick(&STAND_IDLES), false, 0.5);
        self.idle_t = 0.0;
        self.arm_ik = true;
        self.look_ik = true;
        self.expr = HashMap::new();
    }

    /// `SitState.OnEnter`: sit down on the edge (the sit clip holds its last frame).
    pub fn sit(&mut self, cx: &mut Ctx<'_>) {
        self.set_state(State::Sit);
        self.facing_goal = 0.0;
        if !self.sit_clip(cx) {
            self.play(cx, STAND_IDLES[0], false, 0.5);
        }
        self.idle_t = 0.0;
        self.arm_ik = true;
        self.look_ik = true;
        self.expr = expr(&[("relaxed", 0.6)]);
    }

    /// `PickedState`: a reaction (`clip`: a menu emote instead of a random one), then
    /// back to Sit/Stand with the hands allowed to reach for 10 s.
    pub fn picked(&mut self, cx: &mut Ctx<'_>, clip: Option<&'static str>) {
        let sitting = self.place == PlaceType::WindowTop && self.seated();
        self.set_state(State::Picked);
        self.arm_ik = false;
        self.look_ik = false;
        if sitting && clip.is_none() {
            // The seated reaction, or (models without one) just the face.
            self.react_left = if self.play(cx, "picked_sit", true, 0.5) { self.clip_len } else { SIT_REACTION };
            self.expr = expr(&[("happy", 0.9)]);
        } else if let Some(name) = clip {
            let dance = DANCES.contains(&name);
            let ok = self.play(cx, name, !dance, 0.5);
            self.react_left = if dance {
                12.0
            } else if ok {
                self.clip_len
            } else {
                2.0
            };
            self.expr = expr(&[("happy", if name == "flip" { 1.0 } else { 0.8 })]);
        } else {
            let ok = self.play_first(cx, &PICKED, true, 0.5);
            self.react_left = if ok { self.clip_len } else { 2.0 };
            self.expr = expr(&[("happy", 0.8)]);
        }
        if clip.is_none() {
            Self::say(cx, "click");
        } else if DANCES.contains(&clip.unwrap_or("")) {
            Self::say(cx, "dance");
        }
    }

    /// `StrokedState`: the pat reaction, then back to Sit/Stand.
    fn stroked(&mut self, cx: &mut Ctx<'_>) {
        let sitting = self.place == PlaceType::WindowTop && self.seated();
        self.set_state(State::Stroked);
        self.arm_ik = false;
        self.look_ik = false;
        let ok = if sitting { self.play(cx, "stroked_sit", true, 0.5) } else { self.play_first(cx, &STROKED, true, 0.5) };
        self.react_left = if ok { self.clip_len } else { SIT_REACTION };
        self.expr = expr(&[("happy", 1.0)]);
        Self::say(cx, "pat");
    }

    /// End of a Picked/Stroked reaction: back to where she was.
    fn settle(&mut self, cx: &mut Ctx<'_>) {
        if self.place == PlaceType::WindowTop {
            self.sit(cx);
        } else {
            self.stand(cx);
        }
        self.arm_ik_time = ARM_IK_TIME;
    }

    /// `DragedState.OnEnter`: grabbed by the head or the body; she hangs from the cursor at
    /// that height.
    pub fn start_drag(&mut self, cx: &mut Ctx<'_>, cursor: Vec2, body: &Body) {
        let c = Vec2::new(cursor.x, -cursor.y);
        let by_head = body.head.is_some_and(|h| c.distance(h) < self.head_radius() * 1.4);
        let h = self.model_height * self.ppm;
        self.grab_goal = Vec2::new(0.0, if by_head { h * 0.9 } else { h * 0.62 });
        // Start from the point actually grabbed (relative to her feet as drawn).
        self.grab = c - Vec2::new(self.p.x, self.p.y - self.sit_drop);
        self.set_state(State::Dragged);
        self.arm_ik = false;
        self.look_ik = false;
        self.hop = None;
        if self.place == PlaceType::None || !self.seated() {
            self.dangle(cx);
        }
        if by_head {
            self.expr = expr(&[("surprised", 0.6), ("angry", 0.4)]);
            Self::say(cx, "hair");
        } else {
            self.expr = expr(&[("surprised", 0.8)]);
            Self::say(cx, "drag");
        }
    }

    /// `DragedState.Drop`: decide what to do from where she was let go.
    pub fn drop_now(&mut self, cx: &mut Ctx<'_>) {
        self.pats = 0;
        self.tilt = 0.0;
        match self.place {
            PlaceType::None => {
                let thrown = self.vel * 0.35;
                self.fall(cx);
                self.vel = thrown;
            }
            PlaceType::WindowTop => {
                self.sit(cx);
                Self::say(cx, "sit");
            }
            PlaceType::LeftEdge | PlaceType::RightEdge => {
                self.set_state(State::SideHide);
                self.hide = Hide::Out;
                self.hide_t = 0.0;
                self.arm_ik = false;
                self.look_ik = true;
                self.play(cx, STAND_IDLES[0], false, 0.5);
                self.expr = expr(&[("happy", 0.4)]);
            }
        }
    }

    /// Fall from where she is (keeps `vel`).
    pub fn fall(&mut self, cx: &mut Ctx<'_>) {
        self.set_state(State::Fall);
        self.place = PlaceType::None;
        self.spot = None;
        self.hop = None;
        self.arm_ik = false;
        self.look_ik = false;
        self.dangle(cx);
        self.expr = expr(&[("surprised", 0.7)]);
    }

    /// `JumpWindowState`: jump out, land on the new window at the cursor, sit.
    fn start_hop(&mut self, cx: &mut Ctx<'_>, id: u64, anchor_x: f32) {
        self.hop = Some((Spot::Window(id), Vec2::new(anchor_x, 0.0), self.p));
        self.set_state(State::JumpWindow);
        self.arm_ik = false;
        self.look_ik = false;
        self.dangle(cx);
        self.expr = expr(&[("happy", 0.6)]);
        if rnd() < 0.5 {
            Self::say(cx, "hop");
        }
    }

    /// `ExitState`: jump out, then `quit` is set.
    pub fn exit(&mut self, cx: &mut Ctx<'_>) {
        self.set_state(State::Exit);
        self.appear_from = self.p;
        self.arm_ik = false;
        self.look_ik = false;
        self.dangle(cx);
        self.expr = expr(&[("happy", 0.7)]);
        Self::say(cx, "bye");
    }

    pub fn command(&mut self, cx: &mut Ctx<'_>, cmd: &Cmd) {
        if matches!(self.state, State::Ragdoll | State::Dragged | State::JumpWindow | State::Exit | State::Appearance) {
            return;
        }
        match cmd {
            Cmd::Wave => self.picked(cx, Some("wave")),
            Cmd::Dance => self.picked(cx, Some(pick(&DANCES))),
            Cmd::Bow => self.picked(cx, Some("bow")),
            Cmd::Flip => self.picked(cx, Some("flip")),
            Cmd::Sit => {
                if self.state == State::SideHide {
                    return;
                }
                self.place = PlaceType::WindowTop; // sit right where she is
                self.sit(cx);
                Self::say(cx, "sit");
            }
            _ => {}
        }
    }

    // --- per frame ---------------------------------------------------------------------

    /// `FoliowWindow`: stay on the anchor point of the spot. When the window cannot be sat
    /// on any more (closed, minimized, maximized) she falls off it (Desktop Mate moves her
    /// to the taskbar instead). Returns `false` if she fell.
    fn follow(&mut self, cx: &mut Ctx<'_>, apps: &Apps, desk: &Desktop) -> bool {
        let Some(sp) = self.spot else { return true };
        if let Spot::Window(id) = sp
            && apps.get(id).is_none_or(|w| w.maximized)
        {
            self.vel = Vec2::ZERO;
            self.fall(cx);
            return false;
        }
        if let Some(p) = spot_point(sp, self.anchor, apps, desk) {
            self.p = p;
        }
        true
    }

    /// `GetJumpToWindow`: the window to hop to — the one activated last, if it is not the
    /// one she sits on (and she sits on an app window, not a taskbar), it is not
    /// maximized, and the cursor is within its width over a visible part of its top edge.
    fn jump_target(&self, apps: &Apps, cursor: Option<Vec2>) -> Option<(u64, f32)> {
        let Some(Spot::Window(on)) = self.spot else { return None };
        let to = apps.changed?;
        let w = apps.get(to)?;
        let c = cursor?;
        if to == on || w.maximized || !apps.edge_visible(to, c.x) {
            return None;
        }
        let a = (c.x - w.rect.min.x) / w.rect.width();
        (0.0..=1.0).contains(&a).then_some((to, a))
    }

    /// One behaviour step.
    #[allow(clippy::too_many_lines)] // the state machine, one state per arm
    pub fn step(&mut self, cx: &mut Ctx<'_>, dt: f32, cfg: &Config, desk: &Desktop, apps: &Apps, s: &Senses) {
        self.state_time += dt;
        let size = size_units(cfg, desk);
        let c = s.cursor.map(|c| Vec2::new(c.x, -c.y));
        match self.state {
            State::Appearance => {
                // The spot may move while she jumps in.
                let landed = self.spot.and_then(|sp| spot_point(sp, self.anchor, apps, desk)).unwrap_or(self.appear_to);
                let f = (self.state_time / APPEAR_DROP).min(1.0);
                self.p = self.appear_from.lerp(landed, f * f);
                if f >= 1.0 && !self.greeted {
                    self.greeted = true;
                    self.play(cx, "wave", true, 0.2);
                    Self::say(cx, "greet");
                }
                if self.state_time >= APPEAR_TIME {
                    self.p = landed;
                    if self.spot.is_some() {
                        self.place = PlaceType::WindowTop;
                        self.sit(cx);
                    } else {
                        self.stand(cx);
                    }
                }
            }
            State::Stand => {
                // Standing in mid-air (a display changed, a reaction ended up there): fall.
                if self.p.y > desk.ground(desk.ground_display(self.p.x, -self.p.y)) + 2.0 {
                    self.vel = Vec2::ZERO;
                    return self.fall(cx);
                }
                self.pat(cx, dt, c, &s.body);
                self.idle_t += dt;
                if self.idle_t > IDLE_LOOP && self.state == State::Stand {
                    self.idle_t = 0.0;
                    self.play(cx, pick(&STAND_IDLES), false, 0.5);
                }
            }
            State::Sit => {
                if !self.follow(cx, apps, desk) {
                    return;
                }
                self.pat(cx, dt, c, &s.body);
                self.idle_t += dt;
                if self.sit_pose && self.idle_t > IDLE_LOOP && self.state == State::Sit && self.current == SIT {
                    // Another seated loop (`SitState` re-rolls its random sitting clip).
                    self.idle_t = 0.0;
                    if let Some(len) = cx.ch.play(SIT, false, SIT_FADE) {
                        self.clip_len = len;
                    }
                }
                if self.state == State::Sit
                    && cfg.windows
                    && let Some((id, a)) = self.jump_target(apps, c)
                {
                    self.start_hop(cx, id, a);
                }
            }
            State::Picked | State::Stroked => {
                if !self.follow(cx, apps, desk) {
                    return;
                }
                if self.state == State::Stroked {
                    self.pat(cx, dt, c, &s.body);
                }
                self.react_left -= dt;
                if self.react_left <= 0.0 {
                    self.settle(cx);
                } else if self.state == State::Picked
                    && self.place == PlaceType::WindowTop
                    && cfg.windows
                    && let Some((id, a)) = self.jump_target(apps, c)
                {
                    self.start_hop(cx, id, a);
                }
            }
            State::Dragged => self.drag(cx, dt, cfg, desk, apps, c, size),
            State::JumpWindow => {
                let Some((to, anchor, from)) = self.hop else { return self.stand(cx) };
                let Some(target) = spot_point(to, anchor, apps, desk) else {
                    // The window went away mid-jump: fall from where she is.
                    self.vel = Vec2::ZERO;
                    return self.fall(cx);
                };
                let f = (self.state_time / HOP_TIME).min(1.0);
                let ease = f * f * (3.0 - 2.0 * f);
                let arc = 4.0 * f * (1.0 - f) * (size * 0.35 + (target.y - from.y).max(0.0) * 0.5);
                self.p = from.lerp(target, ease) + Vec2::new(0.0, arc);
                self.facing_goal = (target.x - from.x).signum() * 0.9 * (1.0 - f);
                if f >= 1.0 {
                    self.spot = Some(to);
                    self.anchor = anchor;
                    self.place = PlaceType::WindowTop;
                    self.hop = None;
                    self.current = "";
                    self.sit(cx);
                }
            }
            State::SideHide => self.side_hide(cx, dt, desk, apps, c, size),
            State::Fall => self.falling(cx, dt, cfg, desk, apps, size),
            State::Exit => {
                let f = (self.state_time / EXIT_TIME).min(1.0);
                let crouch = if f < 0.25 { -f * 0.1 } else { (f - 0.25) * (f - 0.25) * 4.0 };
                self.p = self.appear_from + Vec2::new(0.0, crouch * size * 1.6);
                if f >= 1.0 {
                    self.quit = true;
                }
            }
            State::Ragdoll => {}
        }

        self.sit_drop = 0.0;
        if self.seated() && matches!(self.state, State::Sit | State::Picked | State::Stroked | State::Dragged) {
            let f = ((self.hips_rest - s.hips_local_y) / (self.hips_rest - self.hips_sit).max(0.05)).clamp(0.0, 1.0);
            self.sit_drop = f * (self.hips_sit - 0.06).max(0.0) * self.ppm;
        }
        self.reach(dt, c, &s.body);
        for h in &mut self.hearts {
            h.0 += dt;
        }
        self.hearts.retain(|h| h.0 < 1.4);
        self.facing += (self.facing_goal - self.facing) * (dt * 7.0).min(1.0);
        // Look at the cursor only while it is on the same display as her head.
        let same_display = match (s.cursor, s.body.head) {
            (Some(cur), Some(h)) => desk.at(cur).is_some() && desk.at(cur) == desk.at(Vec2::new(h.x, -h.y)),
            _ => false,
        };
        let want_look = self.look_ik && same_display;
        self.look_weight += (f32::from(u8::from(want_look)) - self.look_weight) * (dt * 4.0).min(1.0);
    }

    /// `DragedState.OnUpdate`: follow the cursor and preview where she would end up:
    /// latched onto a display's outer side edge, sitting on a window/taskbar top edge
    /// under her feet, or dangling free.
    #[allow(clippy::too_many_arguments)]
    fn drag(&mut self, cx: &mut Ctx<'_>, dt: f32, cfg: &Config, desk: &Desktop, apps: &Apps, c: Option<Vec2>, size: f32) {
        let Some(c) = c else { return };
        self.grab = self.grab.lerp(self.grab_goal, damp(GRAB_EASE, dt));
        let free = c - self.grab;
        let before = (self.place, self.spot);
        let (mut place, mut spot, mut anchor, mut p) = (PlaceType::None, None, self.anchor, free);

        // 1) A display's outer left/right edge.
        let di = desk.ground_display(free.x, -free.y);
        let d = desk.displays[di].rect;
        let reach = size * 0.15;
        for (left, edge) in [(true, d.min.x), (false, d.max.x)] {
            if (free.x - edge).abs() < reach && desk.outer_edge(di, left) {
                let top = -d.min.y - size;
                let y = free.y.clamp(-d.max.y, top.max(-d.max.y));
                place = if left { PlaceType::LeftEdge } else { PlaceType::RightEdge };
                spot = Some(Spot::Edge(di));
                anchor = Vec2::new(if left { 0.0 } else { 1.0 }, (-y - d.min.y) / d.height());
                p = Vec2::new(edge, y);
            }
        }
        // 2) A top edge under her feet: an app window's (front-most visible), or a taskbar's.
        if place == PlaceType::None {
            let tol = size * 0.1;
            let mut best: Option<(f32, Spot, Rect)> = None;
            let mut consider = |sp: Spot, r: Rect| {
                let top = -r.min.y;
                let dy = (free.y - top).abs();
                if free.x >= r.min.x && free.x <= r.max.x && dy < tol && best.is_none_or(|b| dy < b.0) {
                    best = Some((dy, sp, r));
                }
            };
            if cfg.windows {
                for w in &apps.list {
                    if !w.maximized && apps.edge_visible(w.id, free.x) {
                        consider(Spot::Window(w.id), w.rect);
                    }
                }
            }
            for i in 0..desk.displays.len() {
                if let Some(r) = spot_rect(Spot::Taskbar(i), apps, desk) {
                    consider(Spot::Taskbar(i), r);
                }
            }
            if let Some((_, sp, r)) = best {
                place = PlaceType::WindowTop;
                spot = Some(sp);
                anchor = Vec2::new((free.x - r.min.x) / r.width().max(1.0), 0.0);
                p = Vec2::new(free.x, -r.min.y);
            }
        }

        self.vel = (p - self.p) / dt.max(1e-3);
        self.p = p;
        self.place = place;
        self.spot = spot;
        self.anchor = anchor;
        if (place, spot) != before {
            match place {
                PlaceType::None => {
                    self.dangle(cx);
                }
                PlaceType::WindowTop => {
                    if !self.seated() {
                        self.sit_clip(cx);
                    }
                }
                PlaceType::LeftEdge | PlaceType::RightEdge => {
                    self.play(cx, STAND_IDLES[0], false, 0.5);
                }
            }
        }
        let sway = if place == PlaceType::None { (-self.vel.x * 0.0006).clamp(-0.5, 0.5) } else { 0.0 };
        self.tilt += (sway - self.tilt) * (dt * 6.0).min(1.0);
    }

    /// Gravity, walls and ceilings at the outer screen edges (bounce), and landing: on a
    /// window's top edge she falls through from above (she sits on it), else on the
    /// taskbar of the display below her (she stands).
    #[allow(clippy::too_many_arguments)]
    fn falling(&mut self, cx: &mut Ctx<'_>, dt: f32, cfg: &Config, desk: &Desktop, apps: &Apps, size: f32) {
        let prev = self.p.y;
        self.vel.y -= 9.8 * self.ppm * dt;
        self.vel.x *= 0.4f32.powf(dt);
        self.p += self.vel * dt;
        self.tilt *= 0.05f32.powf(dt);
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
        let mut window: Option<(u64, f32, Rect)> = None;
        if cfg.windows {
            for w in &apps.list {
                let top = -w.rect.min.y;
                let crossed = top <= prev + 0.5 && top >= self.p.y && top > ground;
                if crossed && !w.maximized && apps.edge_visible(w.id, self.p.x) && window.is_none_or(|(_, t, _)| top > t) {
                    window = Some((w.id, top, w.rect));
                }
            }
        }
        if let Some((id, top, r)) = window {
            self.p.y = top;
            self.vel = Vec2::ZERO;
            self.tilt = 0.0;
            self.place = PlaceType::WindowTop;
            self.spot = Some(Spot::Window(id));
            self.anchor = Vec2::new((self.p.x - r.min.x) / r.width().max(1.0), 0.0);
            self.sit(cx);
            Self::say(cx, "sit");
        } else if self.p.y <= ground {
            self.p.y = ground;
            self.vel = Vec2::ZERO;
            self.tilt = 0.0;
            self.stand(cx);
            self.expr = expr(&[("happy", 0.8)]);
            Self::say(cx, "drop");
        }
    }

    /// `SideHideState.OnUpdate`: peek out while the cursor is at her edge, duck back
    /// behind it once it leaves (each for at least 3 s).
    fn side_hide(&mut self, cx: &mut Ctx<'_>, dt: f32, desk: &Desktop, apps: &Apps, c: Option<Vec2>, size: f32) {
        self.follow(cx, apps, desk);
        let edge = self.p.x;
        let side = if self.place == PlaceType::LeftEdge { -1.0 } else { 1.0 };
        let on_display = |c: Vec2| desk.at(Vec2::new(c.x, -c.y)).is_some();
        let near = c.is_some_and(|c| on_display(c) && (c.x - edge).abs() < size * 0.12);
        self.hide_t -= dt;
        match self.hide {
            Hide::Hidden if near => {
                self.hide = Hide::Showing;
                self.hide_t = HIDE_TIME;
                self.play(cx, "wave", true, 0.5);
                self.expr = expr(&[("happy", 0.8)]);
                if rnd() < 0.5 {
                    Self::say(cx, "peek");
                }
            }
            Hide::Showing if self.hide_t <= 0.0 => {
                self.hide = Hide::Out;
                self.play(cx, STAND_IDLES[0], false, 0.5);
            }
            Hide::Out if !near => {
                self.hide = Hide::Hiding;
                self.hide_t = HIDE_TIME;
                self.expr = HashMap::new();
            }
            Hide::Hiding if self.hide_t <= 0.0 => self.hide = Hide::Hidden,
            _ => {}
        }
        // Fraction of her body width that shows past the edge.
        let goal = if matches!(self.hide, Hide::Out | Hide::Showing) { 0.75 } else { 0.2 };
        self.hide_out += (goal - self.hide_out) * (dt * 3.0).min(1.0);
        let w = size * 0.22;
        self.p.x = edge + side * (w - self.hide_out * 2.0 * w);
        self.facing_goal = -side * 0.9;
    }

    /// `UpdateNadeNade`: every 10th time the cursor moves onto or off her head, a heart
    /// and the Stroked reaction (and, leaving the head, 10 s of hand IK).
    fn pat(&mut self, cx: &mut Ctx<'_>, dt: f32, c: Option<Vec2>, body: &Body) {
        let r = self.head_radius();
        let over = match (c, body.head) {
            (Some(c), Some(h)) => self.press.is_none() && c.distance(h + Vec2::new(0.0, r * 0.4)) < r,
            _ => false,
        };
        // Desktop Mate never forgets old crossings; here they expire after 4 quiet seconds.
        self.pat_quiet -= dt;
        if self.pat_quiet <= 0.0 {
            self.pats = 0;
        }
        if over != self.head_over {
            self.pats += 1;
            self.pat_quiet = 4.0;
            if self.pats.is_multiple_of(10) {
                if let Some(h) = body.head {
                    self.hearts.push((0.0, h + Vec2::new(0.0, r * 1.2)));
                }
                if !over {
                    self.arm_ik_time = ARM_IK_TIME;
                }
                if self.state != State::Stroked {
                    self.stroked(cx);
                }
            }
        }
        self.head_over = over;
    }

    /// `UpdateArmIK`: a hand reaches for the cursor while it hovers over that hand, for
    /// up to 10 s after a click or pats. Weights blend in fast and out slowly.
    fn reach(&mut self, dt: f32, c: Option<Vec2>, body: &Body) {
        self.arm_ik_time -= dt;
        let r = self.model_height * self.ppm * 0.09;
        let near = |h: Option<Vec2>| matches!((c, h), (Some(c), Some(h)) if c.distance(h) < r);
        let (mut right, left) = (near(body.hands[0]), near(body.hands[1]));
        if left && right {
            right = false; // left wins
        }
        let allowed = self.arm_ik && self.arm_ik_time > 0.0;
        for (w, on) in self.reach.iter_mut().zip([right && allowed, left && allowed]) {
            let k = if on { damp(0.1, dt) } else { damp(0.025, dt) };
            *w += (f32::from(u8::from(on)) - *w) * k;
        }
        if let Some(c) = c {
            self.reach_target = self.reach_target.lerp(c, damp(0.05, dt));
        }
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

/// Movement (logical pixels) that turns a press into a drag; Desktop Mate's `IsPointsSame`
/// allows none at all, which makes clicking with a real mouse unreliable. Slightly above
/// Windows' default drag threshold (4 px), so a click with a shaky hand stays a click.
const DRAG_START: f32 = 8.0;
/// Per-frame (at 60 fps) easing of the grab point to where she hangs from the cursor.
const GRAB_EASE: f32 = 0.15;

/// What the left/right buttons do this frame (the middle button is `ragdoll::input`), the
/// part every Desktop Mate state shares: press on her records the click point, moving
/// with the button down drags her, releasing in place "picks" her (in Stand and Sit).
#[allow(clippy::too_many_arguments)]
pub fn mouse_input(
    cx: &mut Ctx<'_>,
    mate: &mut Mate,
    apps: &mut Apps,
    buttons: &Buttons,
    cursor: Option<Vec2>,
    body: &Body,
    hit: &HitState,
    open_menu: &mut bool,
) {
    let Some(c) = cursor else { return };
    if buttons.just_pressed(Button::Right) && hit.over_char {
        *open_menu = true;
    }
    let can_drag = matches!(
        mate.state,
        State::Appearance | State::Stand | State::Sit | State::Picked | State::Stroked | State::SideHide | State::Fall
    );
    if !can_drag && mate.state != State::Dragged {
        mate.press = None;
        return; // jumping, exiting, or limp (`ragdoll::input` owns the left button then)
    }
    if buttons.just_pressed(Button::Left) && hit.over_char {
        mate.press = Some(c);
    }
    if let Some(at) = mate.press
        && can_drag
        && c.distance(at) > DRAG_START * mate.unit
    {
        apps.changed = None; // Desktop Mate would hop straight back to it
        mate.start_drag(cx, c, body);
    }
    if buttons.just_released(Button::Left) && mate.press.take().is_some() {
        if mate.state == State::Dragged {
            mate.drop_now(cx);
        } else if matches!(mate.state, State::Stand | State::Sit) {
            mate.picked(cx, None);
        }
    }
}

/// After a model has loaded and been measured: jump in.
pub fn greet(cx: &mut Ctx<'_>, mate: &mut Mate, cfg: &Config, desk: &Desktop, apps: &Apps) {
    mate.model_height = cx.ch.height;
    mate.hips_rest = cx.ch.hips_rest;
    mate.ppm = size_units(cfg, desk) / mate.model_height;
    mate.current = "";
    let startup = !mate.placed;
    mate.appear(cx, startup, apps, desk);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damping_matches_desktop_mate_per_frame_at_60fps() {
        assert!((damp(0.05, 1.0 / 60.0) - 0.05).abs() < 1e-5);
        // Frame-rate independent: two half frames equal one frame.
        let half = damp(0.1, 1.0 / 120.0);
        assert!((1.0 - (1.0 - half) * (1.0 - half) - 0.1).abs() < 1e-5);
    }
}
