use crate::app::App;
use crate::mascot::{Button, Ctx, Mate, State, size_units};
use glam::Vec2;
use std::path::PathBuf;

pub struct Script {
    pub dir: PathBuf,
    step: usize,
    wait: f32,
    hit_body: bool,
    tries: u32,
}

impl Script {
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, step: 0, wait: 0.0, hit_body: false, tries: 0 }
    }

    fn snap(&self, app: &mut App, name: &str) {
        app.shot = Some(self.dir.join(format!("{name}.png")));
    }

    /// One step of the script, run each frame after the cursor poll and before input.
    #[allow(clippy::too_many_lines)] // one linear script, clearer kept in one place
    pub fn run(&mut self, app: &mut App, dt: f32) {
        let script = self;
        script.wait -= dt;
        if script.wait > 0.0 {
            return;
        }
        let elapsed = app.elapsed();
        let size = size_units(&app.cfg, &app.desk);
        let desk = app.desk.clone();
        let d0 = desk.primary().rect;
        let gy = -desk.ground(0); // ground of the primary display, y down
        let frame = app.frame;
        if script.step == 0 {
            app.cfg.walk = false;
            if app.ch.is_some() {
                script.step = 1;
                script.wait = 3.0;
            } else if !app.loader.busy() && elapsed > 3.0 {
                script.snap(app, "00-nomodel");
                script.step = 100;
                script.wait = 1.0;
            } else if elapsed > 90.0 {
                log::error!("model did not load");
                app.exit = Some(1);
            }
            return;
        }
        if script.step >= 100 {
            app.exit = Some(0);
            return;
        }
        let Some(ch) = app.ch.as_mut() else {
            app.exit = Some(1);
            return;
        };
        let mate = &mut app.mate;
        let rag = &mut app.rag;
        let cursor = &mut app.cursor;
        let hit = &app.hit;
        let buttons = &mut app.buttons;
        let mut shot: Option<&str> = None;
        let mut cx = Ctx { ch, say: &mut app.says };
        let next = match script.step {
            1 => {
                shot = Some("01-greet-wave");
                mate.go_idle(&mut cx);
                *cursor = Some(Vec2::new(mate.p.x - 300.0, gy - size * 1.1));
                2.0
            }
            2 => {
                shot = Some("02-idle-look-left");
                *cursor = Some(Vec2::new(mate.p.x, gy - size * 0.6));
                // Readback is asynchronous (a couple of frames; seconds on a software renderer).
                2.0
            }
            3 => {
                script.hit_body = hit.over_char;
                // Inside the window but off the character.
                *cursor = Some(frame.0.min + Vec2::splat(4.0));
                2.0
            }
            4 => {
                log::info!("hit over body: {}  hit empty space: {}", script.hit_body, hit.over_char);
                mate.play(&mut cx, "wave", true, 0.35);
                mate.state = State::Emote;
                2.2
            }
            5 => {
                shot = Some("02b-wave");
                mate.walk_target = d0.min.x + d0.width() * 0.35;
                mate.state = State::Walk;
                mate.play(&mut cx, "walk", false, 0.25);
                1.5
            }
            6 => {
                shot = Some("03-walk");
                mate.go_idle(&mut cx);
                0.5
            }
            7 => {
                mate.sit_down(&mut cx);
                6.0
            }
            8 => {
                shot = Some("04-sitting");
                mate.stand_up(&mut cx);
                2.5
            }
            9 => {
                shot = Some("04b-stood-up");
                mate.state = State::Held;
                mate.grab = Vec2::new(0.0, size * 0.8);
                mate.play(&mut cx, "bashful", false, 0.2);
                mate.expr = [("surprised", 0.8)].into_iter().collect();
                Mate::say(&mut cx, "drag");
                *cursor = Some(d0.min + d0.size() * Vec2::new(0.5, 0.3));
                1.0
            }
            10 => {
                shot = Some("05-held");
                mate.drop_now();
                mate.vel = Vec2::ZERO;
                1.5
            }
            11 => {
                shot = Some("06-landed");
                mate.emote(&mut cx, "samba", Some("dance"), [("happy", 0.8)].into_iter().collect());
                3.0
            }
            12 => {
                shot = Some("07-dance");
                log::info!("final state {:?} pos {:.0} {:.0}", mate.state, mate.p.x, mate.p.y);
                if desk.displays.len() < 2 {
                    script.step = 16; // skip the multi-display steps
                }
                1.5
            }
            // Multi-display: drag her onto the second display, drop, then let her walk back.
            13 => {
                let d1 = desk.displays[1].rect;
                mate.state = State::Held;
                mate.grab = Vec2::new(0.0, size * 0.8);
                mate.play(&mut cx, "bashful", false, 0.2);
                *cursor = Some(d1.min + d1.size() * Vec2::new(0.5, 0.4));
                2.0
            }
            14 => {
                shot = Some("08-held-on-display-2");
                mate.drop_now();
                mate.vel = Vec2::ZERO;
                3.0
            }
            15 => {
                shot = Some("09-landed-on-display-2");
                let on = desk.ground_display(mate.p.x, -mate.p.y);
                log::info!(
                    "after drop: display {} pos {:.0} {:.0} ground {:.0} window {:?}",
                    on + 1,
                    mate.p.x,
                    mate.p.y,
                    desk.ground(on),
                    frame.0
                );
                mate.go_idle(&mut cx);
                mate.walk_target = d0.min.x + d0.width() * 0.6;
                mate.state = State::Walk;
                mate.play(&mut cx, "walk", false, 0.25);
                12.0
            }
            16 => {
                shot = Some("10-walked-back");
                let on = desk.ground_display(mate.p.x, -mate.p.y);
                log::info!("after walk: display {} state {:?} pos {:.0} {:.0}", on + 1, mate.state, mate.p.x, mate.p.y);
                1.0
            }
            // Ragdoll: middle-click, collapse, dangle by a joint, fling into the wall, get up.
            17 => {
                mate.go_idle(&mut cx);
                *cursor = Some(Vec2::new(mate.p.x, -mate.p.y - size * 0.55));
                2.5
            }
            18 => {
                log::info!("ragdoll: over body before middle-click: {}", hit.over_char);
                buttons.press(Button::Middle);
                2.5
            }
            19 => {
                buttons.release(Button::Middle);
                shot = Some("11-ragdoll-collapsed");
                0.5
            }
            20 => {
                let b = rag.bbox();
                log::info!(
                    "ragdoll: active {} state {:?} hips {:.0} body {:.0}..{:.0} x {:.0}..{:.0} ground {:.0}",
                    rag.active,
                    mate.state,
                    rag.hips().y,
                    b.min.y,
                    b.max.y,
                    b.min.x,
                    b.max.x,
                    desk.ground(0)
                );
                // Grab near the top of the body and lift.
                rag.grab_at(Vec2::new(b.center().x, b.max.y));
                let lift = Vec2::new(b.center().x - 150.0, -(b.max.y + size * 0.9));
                *cursor = Some(lift);
                2.0
            }
            21 => {
                shot = Some("12-ragdoll-dangling");
                let b = rag.bbox();
                log::info!("ragdoll: dangling body {:.0}..{:.0}", b.min.y, b.max.y);
                // Fling right, hard.
                *cursor = cursor.map(|c| c + Vec2::new(size * 1.6, -size * 0.3));
                0.05
            }
            22 => {
                rag.grabbed = None;
                3.0
            }
            23 => {
                shot = Some("13-ragdoll-after-throw");
                let b = rag.bbox();
                let right = desk.displays.iter().map(|d| d.work.max.x).fold(f32::MIN, f32::max);
                log::info!(
                    "ragdoll: after throw body x {:.0}..{:.0} y {:.0}..{:.0} (desktop right edge {:.0})",
                    b.min.x,
                    b.max.x,
                    b.min.y,
                    b.max.y,
                    right
                );
                let h = rag.hips();
                *cursor = Some(Vec2::new(h.x, -h.y));
                2.5
            }
            24 => {
                // She may still be sliding: re-aim (hips, then the body's centre, since a
                // body lying edge-on can be thin at the hips) until the hit readback agrees.
                if !hit.over_char && script.tries < 6 {
                    script.tries += 1;
                    let h = if script.tries % 2 == 1 { rag.bbox().center() } else { rag.hips() };
                    *cursor = Some(Vec2::new(h.x, -h.y));
                    script.wait = 1.0;
                    return;
                }
                log::info!("ragdoll: over body before second middle-click: {} (re-aimed {}x)", hit.over_char, script.tries);
                buttons.press(Button::Middle);
                0.3
            }
            25 => {
                buttons.release(Button::Middle);
                shot = Some("14-getting-up");
                3.5
            }
            26 => {
                shot = Some("15-up-again");
                log::info!("ragdoll: after getting up: active {} state {:?} pos {:.0} {:.0}", rag.active, mate.state, mate.p.x, mate.p.y);
                1.0
            }
            // Walls without ragdoll: a hard throw to the left bounces off the desktop's edge.
            27 => {
                mate.go_idle(&mut cx);
                mate.state = State::Fall;
                mate.vel = Vec2::new(-30.0 * mate.ppm, 4.0 * mate.ppm);
                1.5
            }
            28 => {
                shot = Some("16-thrown-at-left-wall");
                let left = desk.displays.iter().map(|d| d.work.min.x).fold(f32::MAX, f32::min);
                log::info!("wall: after throw state {:?} x {:.0} (left edge {:.0}) vel {:.0}", mate.state, mate.p.x, left, mate.vel.x);
                1.0
            }
            _ => {
                app.exit = Some(0);
                return;
            }
        };
        if let Some(name) = shot {
            app.shot = Some(script.dir.join(format!("{name}.png")));
        }
        script.step += 1;
        script.wait = next;
    }
}
