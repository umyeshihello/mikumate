//! Scripted self-test (`MIKU_TEST=<dir>`): drives the Desktop Mate behaviours with a fake
//! cursor, buttons and app windows, logs what happened and saves a screenshot per step.

use crate::app::App;
use crate::geom::Rect;
use crate::mascot::{Body, Button, Cmd, Ctx, Hide, PlaceType, Spot, State, size_units};
use glam::Vec2;
use std::path::PathBuf;
use vrm::HumanBone;

pub struct Script {
    pub dir: PathBuf,
    step: usize,
    wait: f32,
    hit_body: bool,
    tries: u32,
}

/// Fake app windows on the primary display: A (left, behind) and B (right, in front).
fn fake_windows(d: Rect, shift: Vec2) -> [(u64, Rect); 2] {
    let at = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::new(d.min.x + d.width() * x0, d.min.y + d.height() * y0, d.min.x + d.width() * x1, d.min.y + d.height() * y1)
    };
    let a = at(0.08, 0.45, 0.45, 0.85);
    let a = Rect::from_corners(a.min + shift, a.max + shift);
    [(2, at(0.55, 0.35, 0.92, 0.75)), (1, a)]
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
        let frame = app.frame;
        if script.step == 0 {
            if app.ch.is_some() {
                script.step = 1;
                script.wait = 0.35;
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
        let ppm = app.mate.ppm;
        let at = |b| ch.bone_world(b).map(|v| Vec2::new(v.x, v.y) * ppm);
        let body = Body { head: at(HumanBone::Head), hands: [at(HumanBone::RightHand), at(HumanBone::LeftHand)] };
        // Desktop (y down) position of a body point.
        let down = |v: Vec2| Vec2::new(v.x, -v.y);
        let mate = &mut app.mate;
        let apps = &mut app.apps;
        let rag = &mut app.rag;
        let cursor = &mut app.cursor;
        let hit = &app.hit;
        let buttons = &mut app.buttons;
        let mut shot: Option<&str> = None;
        let mut cx = Ctx { ch, say: &mut app.says };
        // Her body's middle (lowered below the edge while sitting), y down.
        let centre = down(mate.p + Vec2::new(0.0, size * 0.5 - mate.sit_drop));
        // Slow (software) renderers run the behaviour on capped frame time, so steps that
        // depend on her reaching a state wait for it (up to ~20 s) rather than a fixed time.
        let waiting = |ready: bool, tries: &mut u32| {
            if ready || *tries >= 40 {
                *tries = 0;
                false
            } else {
                *tries += 1;
                true
            }
        };
        let next = match script.step {
            1 => {
                shot = Some("01-jumping-in");
                *cursor = Some(centre + Vec2::new(-size, -size * 0.2));
                0.5
            }
            2 if mate.state == State::Appearance => {
                script.wait = 0.5; // frame time is capped at 50 ms: slow renderers take longer
                return;
            }
            2 => {
                shot = Some("02-sitting-on-taskbar");
                log::info!(
                    "after appearance: state {:?} place {:?} spot {:?} p {:.0} {:.0}",
                    mate.state,
                    mate.place,
                    mate.spot,
                    mate.p.x,
                    mate.p.y
                );
                *cursor = Some(centre);
                2.0
            }
            3 => {
                script.hit_body = hit.over_char;
                *cursor = Some(frame.min + Vec2::splat(4.0)); // inside the window, off her
                2.0
            }
            4 => {
                log::info!("hit over body: {}  hit empty space: {}", script.hit_body, hit.over_char);
                *cursor = Some(centre);
                2.0
            }
            // A click: press and release in place over her.
            5 => {
                buttons.press(Button::Left);
                0.05
            }
            6 if script.tries == 0 => {
                log::info!("click: pressed on her: {}", mate.press.is_some());
                buttons.release(Button::Left);
                script.tries = 1;
                script.wait = 0.6;
                return;
            }
            6 => {
                script.tries = 0;
                shot = Some("03-picked-while-sitting");
                log::info!("click while sitting: state {:?}", mate.state);
                4.0
            }
            // Windows: drag her over window A's top edge, drop, ride it, hop to B.
            7 => {
                apps.set(fake_windows(d0, Vec2::ZERO).to_vec(), Some(1), &desk);
                *cursor = Some(centre);
                mate.start_drag(&mut cx, centre, &body);
                0.1
            }
            8 => {
                let a = apps.get(1).map_or(d0, |w| w.rect);
                // Above window A, out of snapping range: let go and she falls onto it.
                *cursor = Some(Vec2::new(a.center().x, a.min.y - mate.grab_goal.y - size * 0.6));
                1.5
            }
            9 => {
                shot = Some("04-dragged-above-window");
                log::info!("drag preview: place {:?} spot {:?}", mate.place, mate.spot);
                mate.drop_now(&mut cx);
                *cursor = Some(d0.center());
                3.5
            }
            10 if waiting(mate.state != State::Fall, &mut script.tries) => {
                script.wait = 0.2;
                return;
            }
            10 => {
                shot = Some("05-fell-onto-window");
                log::info!("dropped: state {:?} spot {:?} p {:.0} {:.0}", mate.state, mate.spot, mate.p.x, mate.p.y);
                apps.set(fake_windows(d0, Vec2::new(120.0, -80.0)).to_vec(), Some(1), &desk);
                1.0
            }
            11 => {
                shot = Some("06-rode-window");
                let a = apps.get(1).map_or(d0, |w| w.rect);
                log::info!("window moved: feet {:.0} {:.0}, window top-left {:.0} {:.0}", mate.p.x, -mate.p.y, a.min.x, a.min.y);
                // Activate B with the cursor over it.
                let b = apps.get(2).map_or(d0, |w| w.rect);
                *cursor = Some(Vec2::new(b.min.x + b.width() * 0.3, b.min.y + 40.0));
                apps.set(fake_windows(d0, Vec2::new(120.0, -80.0)).to_vec(), Some(2), &desk);
                0.5
            }
            12 => {
                shot = Some("07-hopping");
                2.5
            }
            13 if waiting(mate.state != State::JumpWindow, &mut script.tries) => {
                script.wait = 0.5;
                return;
            }
            13 => {
                shot = Some("08-hopped");
                log::info!("hop: state {:?} spot {:?}", mate.state, mate.spot);
                script.tries = 0;
                0.5
            }
            // Head pats: ten crossings of the head.
            14 => {
                let Some(h) = body.head else { return };
                if script.tries < 10 {
                    let off = if script.tries.is_multiple_of(2) { Vec2::ZERO } else { Vec2::new(size * 0.4, 0.0) };
                    *cursor = Some(down(h + Vec2::new(0.0, mate.model_height * ppm * 0.04)) + off);
                    script.tries += 1;
                    script.wait = 0.15;
                    return;
                }
                shot = Some("09-patted");
                log::info!(
                    "pats: count {} state {:?} hearts {} arm_ik_time {:.1}",
                    mate.pats,
                    mate.state,
                    mate.hearts.len(),
                    mate.arm_ik_time
                );
                3.0
            }
            15 if waiting(mate.state == State::Sit, &mut script.tries) => {
                script.wait = 0.5;
                return;
            }
            15 => {
                // The hand reaches for the cursor hovering over it.
                if let Some(hand) = body.hands[0] {
                    *cursor = Some(down(hand));
                }
                mate.arm_ik_time = 10.0;
                2.0
            }
            16 => {
                shot = Some("10-reaching");
                log::info!("reach: state {:?} weights {:.2} {:.2}", mate.state, mate.reach[0], mate.reach[1]);
                *cursor = Some(centre);
                mate.start_drag(&mut cx, centre, &body);
                0.1
            }
            // Edge: drag her to the outer right edge of the rightmost display, drop, hide, peek.
            17 => {
                let (i, d) = desk
                    .displays
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.rect.max.x.total_cmp(&b.1.rect.max.x))
                    .map_or((0, d0), |(i, d)| (i, d.rect));
                log::info!("edge: rightmost display {} outer {}", i + 1, desk.outer_edge(i, false));
                *cursor = Some(Vec2::new(d.max.x - 2.0, d.center().y - mate.grab_goal.y + size * 0.5));
                1.0
            }
            18 => {
                log::info!("edge preview: place {:?}", mate.place);
                mate.drop_now(&mut cx);
                *cursor = Some(d0.center());
                4.5
            }
            19 if waiting(mate.hide == Hide::Hidden, &mut script.tries) => {
                script.wait = 0.5;
                return;
            }
            19 => {
                shot = Some("11-hidden-at-edge");
                log::info!("side hide: state {:?} phase {:?} feet x {:.0}", mate.state, mate.hide, mate.p.x);
                if let Some(Spot::Edge(i)) = mate.spot {
                    let d = desk.displays[i].rect;
                    *cursor = Some(Vec2::new(d.max.x - 3.0, d.center().y));
                }
                1.5
            }
            20 if waiting(mate.hide == Hide::Showing && mate.state_time > 0.0, &mut script.tries) => {
                script.wait = 0.5;
                return;
            }
            20 => {
                shot = Some("12-peeking");
                log::info!("side hide: phase {:?} feet x {:.0} (peek {})", mate.hide, mate.p.x, mate.hide == Hide::Showing);
                // Onto window B again, then maximize it.
                let b = apps.get(2).map_or(d0, |w| w.rect);
                let at = down(mate.p + Vec2::new(0.0, size * 0.55));
                mate.start_drag(&mut cx, at, &body);
                *cursor = Some(Vec2::new(b.center().x, b.min.y - mate.grab_goal.y));
                1.0
            }
            21 => {
                mate.drop_now(&mut cx);
                log::info!("on B: state {:?} spot {:?}", mate.state, mate.spot);
                let work = desk.primary().work;
                apps.set(vec![(2, work)], Some(2), &desk);
                1.5
            }
            22 if waiting(mate.state != State::Fall, &mut script.tries) => {
                script.wait = 0.5;
                return;
            }
            22 => {
                shot = Some("13-maximized-fell-to-taskbar");
                let ground = desk.ground(desk.ground_display(mate.p.x, -mate.p.y));
                log::info!("maximized: state {:?} spot {:?} p {:.0} {:.0} (ground {ground:.0})", mate.state, mate.spot, mate.p.x, mate.p.y);
                apps.set(Vec::new(), None, &desk);
                if desk.displays.len() < 2 {
                    script.step = 24;
                }
                0.5
            }
            // Multi-display: drag her onto display 2 and let go in mid-air: she stands there.
            23 => {
                let d1 = desk.displays[1].rect;
                mate.start_drag(&mut cx, centre, &body);
                *cursor = Some(d1.min + d1.size() * Vec2::new(0.5, 0.4));
                1.5
            }
            24 if mate.state == State::Dragged => {
                mate.drop_now(&mut cx);
                script.wait = 0.3;
                return;
            }
            24 if waiting(mate.state != State::Fall, &mut script.tries) => {
                script.wait = 0.5;
                return;
            }
            24 => {
                shot = Some("14-fell-onto-display-2");
                let on = desk.ground_display(mate.p.x, -mate.p.y);
                log::info!("display 2: state {:?} on display {} y {:.0} ground {:.0}", mate.state, on + 1, mate.p.y, desk.ground(on));
                1.0
            }
            // Ragdoll: middle-click, collapse, dangle by a joint, fling, get up.
            25 => {
                mate.stand(&mut cx);
                *cursor = Some(centre);
                2.5
            }
            26 => {
                log::info!("ragdoll: over body before middle-click: {}", hit.over_char);
                buttons.press(Button::Middle);
                2.5
            }
            27 => {
                buttons.release(Button::Middle);
                shot = Some("15-ragdoll-collapsed");
                0.5
            }
            28 => {
                let b = rag.bbox();
                log::info!(
                    "ragdoll: active {} state {:?} hips {:.0} body {:.0}..{:.0}",
                    rag.active,
                    mate.state,
                    rag.hips().y,
                    b.min.y,
                    b.max.y
                );
                rag.grab_at(Vec2::new(b.center().x, b.max.y));
                *cursor = Some(Vec2::new(b.center().x - 150.0, -(b.max.y + size * 0.9)));
                2.0
            }
            29 => {
                shot = Some("16-ragdoll-dangling");
                *cursor = cursor.map(|c| c + Vec2::new(size * 1.6, -size * 0.3));
                0.05
            }
            30 => {
                rag.grabbed = None;
                3.0
            }
            31 => {
                let h = rag.hips();
                if !hit.over_char && script.tries < 16 {
                    script.tries += 1;
                    let p = if script.tries % 2 == 1 { rag.bbox().center() } else { h };
                    *cursor = Some(Vec2::new(p.x, -p.y));
                    script.wait = 1.0;
                    return;
                }
                log::info!("ragdoll: over body before second middle-click: {}", hit.over_char);
                buttons.press(Button::Middle);
                0.3
            }
            32 => {
                buttons.release(Button::Middle);
                2.0
            }
            33 => {
                shot = Some("17-up-again");
                log::info!("ragdoll: after getting up: active {} state {:?} place {:?}", rag.active, mate.state, mate.place);
                app.cmds.push(Cmd::Quit);
                0.45
            }
            34 => {
                shot = Some("18-jumping-out");
                log::info!("exit: state {:?}", mate.state);
                5.0 // `tick` exits once the jump is done
            }
            _ => {
                log::error!("exit jump did not quit");
                app.exit = Some(1);
                return;
            }
        };
        if mate.place == PlaceType::None && mate.state == State::Sit {
            log::warn!("sitting without a place");
        }
        if let Some(name) = shot {
            app.shot = Some(script.dir.join(format!("{name}.png")));
        }
        script.step += 1;
        script.wait = next;
    }
}
