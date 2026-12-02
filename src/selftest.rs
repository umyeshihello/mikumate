//! Scripted self-test (`MIKU_TEST=<dir>`): drives every state, saves a screenshot per
//! state, checks pixel hit testing, then quits. Same script as the Electron build.

use crate::config::Config;
use crate::desktop::{Desktop, Frame};
use crate::mascot::{Ctx, CursorPos, HitState, Mate, Model, Say, State, size_units};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy_vrm1::prelude::VrmaDuration;
use std::path::PathBuf;

#[derive(Resource)]
pub struct Script {
    pub dir: PathBuf,
    step: usize,
    wait: f32,
    hit_body: bool,
}

impl Script {
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, step: 0, wait: 0.0, hit_body: false }
    }
}

fn snap(commands: &mut Commands, dir: &std::path::Path, name: &str) {
    let _ = std::fs::create_dir_all(dir);
    commands.spawn(Screenshot::primary_window()).observe(save_to_disk(dir.join(format!("{name}.png"))));
}

#[allow(clippy::too_many_lines)] // one linear script, clearer kept in one place
pub fn run(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut script: ResMut<Script>,
    mut mate: ResMut<Mate>,
    model: Res<Model>,
    mut cfg: ResMut<Config>,
    desk: Res<Desktop>,
    frame: Res<Frame>,
    mut cursor: ResMut<CursorPos>,
    hit: Res<HitState>,
    durations: Query<&'static VrmaDuration>,
    mut say: MessageWriter<Say>,
    mut exit: MessageWriter<AppExit>,
) {
    script.wait -= time.delta_secs();
    if script.wait > 0.0 {
        return;
    }
    let elapsed = time.elapsed_secs();
    let dir = script.dir.clone();
    let size = size_units(&cfg, &desk);
    let d0 = desk.primary().rect;
    let gy = -desk.ground(0); // ground of the primary display, y down
    let mut cx = Ctx { commands: &mut commands, model: &model, durations: &durations, say: &mut say };
    let next = match script.step {
        0 => {
            cfg.walk = false;
            if model.ready {
                // Bevy compiles render pipelines on first use; give the first frames time.
                3.0
            } else if model.vrm.is_none() && elapsed > 3.0 {
                snap(cx.commands, &dir, "00-nomodel");
                script.step = 100;
                return script.wait = 1.0;
            } else if elapsed > 90.0 {
                error!("model did not load");
                exit.write(AppExit::error());
                return;
            } else {
                return; // wait for the model
            }
        }
        1 => {
            snap(cx.commands, &dir, "01-greet-wave");
            mate.go_idle(&mut cx);
            cursor.0 = Some(Vec2::new(mate.p.x - 300.0, gy - size * 1.1));
            2.0
        }
        2 => {
            snap(cx.commands, &dir, "02-idle-look-left");
            cursor.0 = Some(Vec2::new(mate.p.x, gy - size * 0.6));
            // Readback is asynchronous (a couple of frames; seconds on a software renderer).
            2.0
        }
        3 => {
            script.hit_body = hit.over_char;
            // Inside the window but off the character.
            cursor.0 = Some(frame.0.min + Vec2::splat(4.0));
            2.0
        }
        4 => {
            info!("hit over body: {}  hit empty space: {}", script.hit_body, hit.over_char);
            mate.play(&mut cx, "wave", true, 0.35);
            mate.state = State::Emote;
            2.2
        }
        5 => {
            snap(cx.commands, &dir, "02b-wave");
            mate.walk_target = d0.min.x + d0.width() * 0.35;
            mate.state = State::Walk;
            mate.play(&mut cx, "walk", false, 0.25);
            1.5
        }
        6 => {
            snap(cx.commands, &dir, "03-walk");
            mate.go_idle(&mut cx);
            0.5
        }
        7 => {
            mate.sit_down(&mut cx);
            6.0
        }
        8 => {
            snap(cx.commands, &dir, "04-sitting");
            mate.stand_up(&mut cx);
            2.5
        }
        9 => {
            snap(cx.commands, &dir, "04b-stood-up");
            mate.state = State::Held;
            mate.grab = Vec2::new(0.0, size * 0.8);
            mate.play(&mut cx, "bashful", false, 0.2);
            mate.expr = [("surprised", 0.8)].into_iter().collect();
            Mate::say(&mut cx, "drag");
            cursor.0 = Some(d0.min + d0.size() * Vec2::new(0.5, 0.3));
            1.0
        }
        10 => {
            snap(cx.commands, &dir, "05-held");
            mate.drop_now();
            mate.vel = Vec2::ZERO;
            1.5
        }
        11 => {
            snap(cx.commands, &dir, "06-landed");
            mate.emote(&mut cx, "samba", Some("dance"), [("happy", 0.8)].into_iter().collect());
            3.0
        }
        12 => {
            snap(cx.commands, &dir, "07-dance");
            info!("final state {:?} pos {:.0} {:.0}", mate.state, mate.p.x, mate.p.y);
            if desk.displays.len() < 2 {
                script.step = 99;
            }
            1.5
        }
        // Multi-display: drag her onto the second display, drop, then let her walk back.
        13 => {
            let d1 = desk.displays[1].rect;
            mate.state = State::Held;
            mate.grab = Vec2::new(0.0, size * 0.8);
            mate.play(&mut cx, "bashful", false, 0.2);
            cursor.0 = Some(d1.min + d1.size() * Vec2::new(0.5, 0.4));
            2.0
        }
        14 => {
            snap(cx.commands, &dir, "08-held-on-display-2");
            mate.drop_now();
            mate.vel = Vec2::ZERO;
            3.0
        }
        15 => {
            snap(cx.commands, &dir, "09-landed-on-display-2");
            let on = desk.ground_display(mate.p.x, -mate.p.y);
            info!("after drop: display {} pos {:.0} {:.0} ground {:.0} window {:?}", on + 1, mate.p.x, mate.p.y, desk.ground(on), frame.0);
            mate.go_idle(&mut cx);
            mate.walk_target = d0.min.x + d0.width() * 0.6;
            mate.state = State::Walk;
            mate.play(&mut cx, "walk", false, 0.25);
            12.0
        }
        16 => {
            snap(cx.commands, &dir, "10-walked-back");
            let on = desk.ground_display(mate.p.x, -mate.p.y);
            info!("after walk: display {} state {:?} pos {:.0} {:.0}", on + 1, mate.state, mate.p.x, mate.p.y);
            1.0
        }
        _ => {
            exit.write(AppExit::Success);
            return;
        }
    };
    script.step += 1;
    script.wait = next;
}
