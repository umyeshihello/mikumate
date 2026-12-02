//! Ragdoll mode: middle-click her and she goes limp.
//!
//! A small position-based (Verlet) simulation of 16 points at her joints, in global
//! desktop units with y up: a rigid torso (hips, chest, head, shoulders, hip joints) plus
//! two-segment arms and legs. It collides with the "rooms" of every display (work areas:
//! floor = taskbar/Dock, side walls and ceiling), so she bounces off the outer edges of
//! the desktop, steps between displays of different heights, and slides through where
//! displays touch. Left-drag grabs the nearest joint; letting go throws her.
//!
//! Posing: after the animation has run, each bone between the hips and the tracked
//! joints is rewritten so the skeleton follows the points. The torso turns as one rigid
//! frame; upper/lower arms and legs are swung (minimal rotation) to aim at their child
//! joint. Spring-bone hair runs after this, so it flops along. Middle-click again and
//! she blends back to her animation and gets up.

use crate::desktop::{Desktop, window_size};
use crate::mascot::{Ctx, CursorPos, HitState, Mate, Model, Say, State, size_units};
use bevy::app::AnimationSystems;
use bevy::prelude::*;
use bevy_vrm1::prelude::*;
use std::collections::HashMap;

const N: usize = 16;
const HIPS: usize = 0;
const CHEST: usize = 1;
const HEAD: usize = 2;
const L_SHOULDER: usize = 3;
const R_SHOULDER: usize = 4;
const L_HIP: usize = 5;
const R_HIP: usize = 6;
const L_ELBOW: usize = 7;
const L_HAND: usize = 8;
const R_ELBOW: usize = 9;
const R_HAND: usize = 10;
const L_KNEE: usize = 11;
const L_FOOT: usize = 12;
const R_KNEE: usize = 13;
const R_FOOT: usize = 14;
const HEAD_TOP: usize = 15;
const TORSO: [usize; 8] = [HIPS, CHEST, HEAD, L_SHOULDER, R_SHOULDER, L_HIP, R_HIP, HEAD_TOP];
const LIMBS: [(usize, usize); 8] = [
    (L_SHOULDER, L_ELBOW),
    (L_ELBOW, L_HAND),
    (R_SHOULDER, R_ELBOW),
    (R_ELBOW, R_HAND),
    (L_HIP, L_KNEE),
    (L_KNEE, L_FOOT),
    (R_HIP, R_KNEE),
    (R_KNEE, R_FOOT),
];
/// Simulation rate; each frame runs as many substeps as its real duration needs.
const RATE: f32 = 240.0;
/// Longer frames (hitches) are simulated as if they took this long.
const MAX_FRAME: f32 = 0.1;
const ITERATIONS: usize = 10;
const FADE_SECS: f32 = 0.45;

#[derive(Clone, Copy)]
struct Link {
    a: usize,
    b: usize,
    rest: f32,
    /// Only push apart (joint fold limits, legs not passing through each other).
    min_only: bool,
}

/// One rewritten bone: its parent (index into `bones`, or the fixed node above the hips)
/// and, for limb bones, the joint it sits at and the joint it aims at.
#[derive(Clone, Copy)]
struct Bone {
    entity: Entity,
    parent: Option<usize>,
    parent_world0: Quat,
    world0: Quat,
    aim: Option<(usize, usize)>,
}

#[derive(Resource, Default)]
pub struct Ragdoll {
    pub active: bool,
    /// 1 while active; eases to 0 after release so she blends back into her animation.
    pub fade: f32,
    pub grabbed: Option<usize>,
    vrm: Option<Entity>,
    ppm: f32,
    radius: f32,
    x: [Vec3; N],
    prev: [Vec3; N],
    x0: [Vec3; N],
    links: Vec<Link>,
    basis0: Mat3,
    bones: Vec<Bone>,
    hips_t0: Vec3,
    root0: Transform,
    /// Last applied ragdoll pose (bone locals, root), for blending out.
    pose: Vec<Quat>,
    root_pose: Transform,
    last_target: Option<Vec3>,
    still: f32,
}

type TorsoBones<'a> =
    (&'a HipsBoneEntity, Option<&'a SpineBoneEntity>, Option<&'a ChestBoneEntity>, Option<&'a UpperChestBoneEntity>, &'a HeadBoneEntity);
type LimbBones<'a> = (
    &'a LeftUpperArmBoneEntity,
    &'a LeftLowerArmBoneEntity,
    &'a LeftHandBoneEntity,
    &'a RightUpperArmBoneEntity,
    &'a RightLowerArmBoneEntity,
    &'a RightHandBoneEntity,
    &'a LeftUpperLegBoneEntity,
    &'a LeftLowerLegBoneEntity,
    &'a LeftFootBoneEntity,
    &'a RightUpperLegBoneEntity,
    &'a RightLowerLegBoneEntity,
    &'a RightFootBoneEntity,
);

fn basis(x: &[Vec3; N]) -> Mat3 {
    let up = (x[CHEST] - x[HIPS]).normalize_or(Vec3::Y);
    let side = x[R_HIP] - x[L_HIP];
    let right = (side - up * side.dot(up)).normalize_or(Vec3::X);
    Mat3::from_cols(right, up, right.cross(up))
}

fn build_links(x: &[Vec3; N], ppm: f32) -> Vec<Link> {
    let mut links = Vec::new();
    for (i, &a) in TORSO.iter().enumerate() {
        for &b in &TORSO[i + 1..] {
            links.push(Link { a, b, rest: x[a].distance(x[b]), min_only: false });
        }
    }
    for (a, b) in LIMBS {
        links.push(Link { a, b, rest: x[a].distance(x[b]), min_only: false });
    }
    let arm = x[L_SHOULDER].distance(x[L_ELBOW]) + x[L_ELBOW].distance(x[L_HAND]);
    let leg = x[L_HIP].distance(x[L_KNEE]) + x[L_KNEE].distance(x[L_FOOT]);
    let gap = 0.12 * ppm;
    for (a, b, rest) in [
        (L_SHOULDER, L_HAND, arm * 0.3),
        (R_SHOULDER, R_HAND, arm * 0.3),
        (L_HIP, L_FOOT, leg * 0.45),
        (R_HIP, R_FOOT, leg * 0.45),
        (L_FOOT, R_FOOT, gap),
        (L_KNEE, R_KNEE, gap),
        (L_HAND, HIPS, gap),
        (R_HAND, HIPS, gap),
    ] {
        links.push(Link { a, b, rest, min_only: true });
    }

    links
}

impl Ragdoll {
    /// Capture the current pose and go limp.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        vrm: Entity,
        mate: &Mate,
        torso: TorsoBones<'_>,
        limbs: LimbBones<'_>,
        transforms: &Query<(&Transform, &GlobalTransform, Option<&ChildOf>)>,
        desk: &Desktop,
        cfg_size: f32,
    ) -> bool {
        let (hips, spine, chest, upper_chest, head) = torso;
        let Some(chest) = upper_chest.map(|e| e.0).or(chest.map(|e| e.0)).or(spine.map(|e| e.0)) else { return false };
        let (lua, lla, lh, rua, rla, rh, lul, lll, lf, rul, rll, rf) = limbs;
        let ppm = mate.ppm;
        let joints: [Entity; 15] = [hips.0, chest, head.0, lua.0, rua.0, lul.0, rul.0, lla.0, lh.0, rla.0, rh.0, lll.0, lf.0, rll.0, rf.0];
        let mut x = [Vec3::ZERO; N];
        for (i, e) in joints.iter().enumerate() {
            let Ok((_, g, _)) = transforms.get(*e) else { return false };
            x[i] = g.translation() * ppm;
        }
        let up = (x[HEAD] - x[CHEST]).normalize_or(Vec3::Y);
        x[HEAD_TOP] = x[HEAD] + up * 0.17 * mate.model_height / 1.58 * ppm;

        // Rewritten bones: every ancestor of a tracked joint, from the hips down.
        let tracked = [chest, head.0, lua.0, lla.0, rua.0, rla.0, lul.0, lll.0, rul.0, rll.0];
        let aims: HashMap<Entity, (usize, usize)> = [
            (lua.0, (L_SHOULDER, L_ELBOW)),
            (lla.0, (L_ELBOW, L_HAND)),
            (rua.0, (R_SHOULDER, R_ELBOW)),
            (rla.0, (R_ELBOW, R_HAND)),
            (lul.0, (L_HIP, L_KNEE)),
            (lll.0, (L_KNEE, L_FOOT)),
            (rul.0, (R_HIP, R_KNEE)),
            (rll.0, (R_KNEE, R_FOOT)),
        ]
        .into_iter()
        .collect();
        let mut chain: Vec<(usize, Entity)> = Vec::new(); // (depth below hips, entity)
        for t in tracked {
            let mut path = vec![t];
            let mut e = t;
            while e != hips.0 {
                let Ok((_, _, Some(parent))) = transforms.get(e) else { return false };
                e = parent.parent();
                path.push(e);
            }
            let depth = path.len();
            for (k, e) in path.iter().enumerate() {
                if !chain.iter().any(|(_, c)| c == e) {
                    chain.push((depth - 1 - k, *e));
                }
            }
        }
        chain.sort_by_key(|(d, _)| *d);
        let mut bones: Vec<Bone> = Vec::with_capacity(chain.len());
        for (_, e) in &chain {
            let Ok((_, g, parent)) = transforms.get(*e) else { return false };
            let parent_e = parent.map(ChildOf::parent);
            let parent_idx = parent_e.and_then(|p| bones.iter().position(|b| b.entity == p));
            let parent_world0 = parent_e.and_then(|p| transforms.get(p).ok()).map_or(Quat::IDENTITY, |(_, pg, _)| pg.rotation());
            bones.push(Bone { entity: *e, parent: parent_idx, parent_world0, world0: g.rotation(), aim: aims.get(e).copied() });
        }
        let Ok((root_t, _, _)) = transforms.get(vrm) else { return false };
        let Ok((hips_t, _, _)) = transforms.get(hips.0) else { return false };

        let links = build_links(&x, ppm);

        // Keep the momentum she had (thrown/falling), plus a nudge so she crumples.
        let v = if matches!(mate.state, State::Held | State::Fall) { mate.vel.extend(0.0) } else { Vec3::ZERO };
        let h = 1.0 / RATE;
        let mut prev = x;
        for (i, p) in prev.iter_mut().enumerate() {
            let kick = if i == HEAD_TOP || i == HEAD { Vec3::new((rand::random::<f32>() - 0.5) * 1.2, 0.0, 0.3) * ppm } else { Vec3::ZERO };
            *p -= (v + kick) * h;
        }

        let n = bones.len();
        *self = Self {
            active: true,
            fade: 1.0,
            grabbed: None,
            vrm: Some(vrm),
            ppm,
            radius: (0.065 * ppm).min(cfg_size * 0.05).max(2.0 * desk.unit()),
            x,
            prev,
            x0: x,
            links,
            basis0: basis(&x),
            bones,
            hips_t0: hips_t.translation,
            root0: *root_t,
            pose: vec![Quat::IDENTITY; n],
            root_pose: *root_t,
            last_target: None,
            still: 0.0,
        };
        true
    }

    #[allow(clippy::many_single_char_names)]
    fn step(&mut self, dt: f32, desk: &Desktop, target: Option<Vec3>) -> f32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let substeps = ((dt * RATE).ceil() as usize).max(1);
        #[allow(clippy::cast_precision_loss)]
        let h = dt / substeps as f32;
        let g = Vec3::new(0.0, -9.8 * self.ppm, 0.0);
        let rooms = desk.rooms(self.radius, self.radius);
        let max_step = 40.0 * self.ppm * h;
        let z0 = self.x0[HIPS].z;
        let z_range = 0.15 * self.ppm;
        let mut impact = 0.0f32;
        let from = self.last_target.or(target);
        for s in 0..substeps {
            for i in 0..N {
                let v = ((self.x[i] - self.prev[i]) * 0.998).clamp_length_max(max_step);
                self.prev[i] = self.x[i];
                self.x[i] += v + g * h * h;
            }
            if let (Some(gi), Some(t), Some(f)) = (self.grabbed, target, from) {
                #[allow(clippy::cast_precision_loss)]
                let k = (s + 1) as f32 / substeps as f32;
                let p = f.lerp(t, k);
                self.x[gi] = Vec3::new(p.x, p.y, self.x[gi].z);
            }
            for _ in 0..ITERATIONS {
                for l in &self.links {
                    let d = self.x[l.b] - self.x[l.a];
                    let len = d.length();
                    if len < 1e-4 || (l.min_only && len >= l.rest) {
                        continue;
                    }
                    let wa = if Some(l.a) == self.grabbed { 0.0 } else { 1.0 };
                    let wb = if Some(l.b) == self.grabbed { 0.0 } else { 1.0 };
                    if wa + wb == 0.0 {
                        continue;
                    }
                    let corr = d * ((len - l.rest) / len / (wa + wb));
                    self.x[l.a] += corr * wa;
                    self.x[l.b] -= corr * wb;
                }
            }
            for i in 0..N {
                if Some(i) == self.grabbed {
                    continue;
                }
                let p = &mut self.x[i];
                p.z = p.z.clamp(z0 - z_range, z0 + z_range);
                if let Some(q) = Desktop::confine(&rooms, p.truncate()) {
                    let n = (q - p.truncate()).normalize_or_zero().extend(0.0);
                    *p = q.extend(p.z);
                    // Bounce a little, with friction along the wall/floor.
                    let v = self.x[i] - self.prev[i];
                    let vn = v.dot(n);
                    if vn < 0.0 {
                        impact = impact.max(-vn / h / self.ppm);
                        let tangent = v - n * vn;
                        let v_new = tangent * 0.82 - n * vn * 0.25;
                        self.prev[i] = self.x[i] - v_new;
                    }
                }
            }
        }
        self.last_target = target;
        impact
    }

    /// Grab the joint nearest `p` (desktop, y up).
    pub fn grab_at(&mut self, p: Vec2) {
        let i = self.nearest(p);
        self.grabbed = Some(i);
        self.last_target = Some(self.x[i]);
    }

    #[must_use]
    pub fn hips(&self) -> Vec2 {
        self.x[HIPS].truncate()
    }

    #[must_use]
    pub fn bbox(&self) -> Rect {
        let mut r = Rect::from_center_size(self.x[HIPS].truncate(), Vec2::ZERO);
        for p in &self.x {
            r = r.union_point(p.truncate());
        }
        r
    }

    fn nearest(&self, p: Vec2) -> usize {
        (0..N).min_by(|&a, &b| self.x[a].truncate().distance(p).total_cmp(&self.x[b].truncate().distance(p))).unwrap_or(HIPS)
    }

    /// Bone locals and root transform for the current simulation state.
    fn solve_pose(&mut self) {
        let q = Quat::from_mat3(&(basis(&self.x) * self.basis0.transpose())).normalize();
        let mut world: Vec<Quat> = Vec::with_capacity(self.bones.len());
        for (i, b) in self.bones.iter().enumerate() {
            let parent_new = b.parent.map_or(b.parent_world0, |p| world[p]);
            let w = if let Some((own, child)) = b.aim {
                let carry = parent_new * b.parent_world0.inverse();
                let predicted = carry * b.world0;
                let dir0 = (self.x0[child] - self.x0[own]).normalize_or(Vec3::Y);
                let d = (self.x[child] - self.x[own]).normalize_or(Vec3::Y);
                Quat::from_rotation_arc(carry * dir0, d) * predicted
            } else {
                q * b.world0
            };
            world.push(w.normalize());
            self.pose[i] = (parent_new.inverse() * w).normalize();
        }
        let mut root = self.root0;
        root.translation += (self.x[HIPS] - self.x0[HIPS]) / self.ppm;
        self.root_pose = root;
    }
}

/// Middle-click toggles; while limp, left-drag grabs the nearest joint.
#[allow(clippy::too_many_arguments)]
pub fn input(
    mut commands: Commands,
    buttons: Res<ButtonInput<MouseButton>>,
    hit: Res<HitState>,
    cursor: Res<CursorPos>,
    model: Res<Model>,
    desk: Res<Desktop>,
    cfg: Res<crate::config::Config>,
    mut mate: ResMut<Mate>,
    mut rag: ResMut<Ragdoll>,
    torso: Query<TorsoBones<'static>>,
    limbs: Query<LimbBones<'static>>,
    transforms: Query<(&Transform, &GlobalTransform, Option<&ChildOf>)>,
    durations: Query<&'static VrmaDuration>,
    mut say: MessageWriter<Say>,
) {
    let Some(vrm) = model.vrm.filter(|_| model.ready) else { return };
    if rag.active && (rag.vrm != Some(vrm) || (rag.ppm - mate.ppm).abs() > 1e-3) {
        // New model or new size: the captured skeleton no longer applies.
        *rag = Ragdoll::default();
        mate.state = State::Fall;
        return;
    }
    let mut cx = Ctx { commands: &mut commands, model: &model, durations: &durations, say: &mut say };
    if buttons.just_pressed(MouseButton::Middle) && hit.over_char {
        if rag.active {
            release(&mut rag, &mut mate, &desk, &mut cx);
        } else {
            enter(vrm, &mut rag, &mut mate, &torso, &limbs, &transforms, &desk, size_units(&cfg, &desk), &mut cx);
        }
        return;
    }
    if !rag.active {
        return;
    }
    if buttons.just_pressed(MouseButton::Left)
        && hit.over_char
        && let Some(c) = cursor.0
    {
        rag.grab_at(Vec2::new(c.x, -c.y));
        Mate::say(&mut cx, "drag");
    }
    if buttons.just_released(MouseButton::Left) {
        rag.grabbed = None;
    }
}

/// Go limp (shared with the self-test).
#[allow(clippy::too_many_arguments)]
pub fn enter(
    vrm: Entity,
    rag: &mut Ragdoll,
    mate: &mut Mate,
    torso: &Query<TorsoBones<'static>>,
    limbs: &Query<LimbBones<'static>>,
    transforms: &Query<(&Transform, &GlobalTransform, Option<&ChildOf>)>,
    desk: &Desktop,
    size: f32,
    cx: &mut Ctx<'_, '_, '_, '_, '_, '_>,
) -> bool {
    let (Ok(t), Ok(l)) = (torso.get(vrm), limbs.get(vrm)) else {
        warn!("ragdoll: model is missing humanoid bones");
        return false;
    };
    if !rag.start(vrm, mate, t, l, transforms, desk, size) {
        warn!("ragdoll: could not capture the skeleton");
        return false;
    }
    mate.state = State::Ragdoll;
    mate.state_time = 0.0;
    mate.once_left = None;
    mate.dance_left = None;
    mate.press = None;
    mate.play(cx, "idle", false, 0.2);
    mate.expr = [("surprised", 1.0)].into_iter().collect();
    Mate::say(cx, "ragdoll");
    true
}

/// Get back up: blend to the animation, and fall or stand up from where the hips are.
pub fn release(rag: &mut Ragdoll, mate: &mut Mate, desk: &Desktop, cx: &mut Ctx<'_, '_, '_, '_, '_, '_>) {
    rag.active = false;
    rag.grabbed = None;
    let hips = rag.x[HIPS];
    mate.p = Vec2::new(hips.x, hips.y - mate.hips_rest * mate.ppm);
    mate.vel = Vec2::ZERO;
    mate.tilt = 0.0;
    mate.facing = 0.0;
    mate.facing_goal = 0.0;
    let gi = desk.ground_display(mate.p.x, -mate.p.y);
    let ground = desk.ground(gi);
    if mate.p.y > ground + 0.15 * mate.ppm {
        mate.state = State::Fall;
        mate.state_time = 0.0;
    } else {
        mate.p.y = ground;
        mate.stand_up(cx);
        mate.expr = [("happy", 0.6)].into_iter().collect();
        Mate::say(cx, "getup");
    }
}

/// Run the simulation and keep the window around her.
pub fn simulate(
    time: Res<Time>,
    desk: Res<Desktop>,
    cfg: Res<crate::config::Config>,
    cursor: Res<CursorPos>,
    mut rag: ResMut<Ragdoll>,
    mut mate: ResMut<Mate>,
) {
    let dt = time.delta_secs().min(MAX_FRAME);
    if !rag.active {
        if rag.fade > 0.0 {
            rag.fade = (rag.fade - dt / FADE_SECS).max(0.0);
        }
        return;
    }
    let target = rag.grabbed.and(cursor.0).map(|c| Vec3::new(c.x, -c.y, 0.0));
    let impact = rag.step(dt, &desk, target);
    if impact > 2.5 {
        mate.expr = [("surprised", 1.0)].into_iter().collect();
        mate.state_time = 0.0;
    }
    // Resting for a while: dazed.
    let speed = (0..N).map(|i| rag.x[i].distance(rag.prev[i])).fold(0.0, f32::max) * RATE / rag.ppm;
    rag.still = if speed < 0.3 { rag.still + dt } else { 0.0 };
    if rag.still > 1.2 && rag.grabbed.is_none() {
        mate.expr = [("relaxed", 0.8), ("sad", 0.3)].into_iter().collect();
    }
    rag.solve_pose();
    // Window placement: `frame_for` puts the feet 15% above the window bottom, so pick
    // `p` such that the window is centred on her body.
    let size = window_size(size_units(&cfg, &desk), desk.unit());
    let c = rag.bbox().center();
    mate.p = Vec2::new(c.x, c.y - 0.35 * size.y);
    mate.vel = Vec2::ZERO;
}

/// Write the pose after the animation, before VRM constraints, look-at and spring bones.
pub fn apply_pose(rag: Res<Ragdoll>, model: Res<Model>, mut transforms: Query<&mut Transform, Without<crate::mascot::MainCamera>>) {
    if rag.fade <= 0.0 || rag.vrm != model.vrm || rag.bones.is_empty() {
        return;
    }
    let f = rag.fade;
    let ease = f * f * (3.0 - 2.0 * f);
    for (b, q) in rag.bones.iter().zip(&rag.pose) {
        if let Ok(mut t) = transforms.get_mut(b.entity) {
            t.rotation = if rag.active { *q } else { t.rotation.slerp(*q, ease) };
        }
    }
    if let Some(hips) = rag.bones.first()
        && let Ok(mut t) = transforms.get_mut(hips.entity)
    {
        t.translation = t.translation.lerp(rag.hips_t0, ease);
    }
    if let Some(vrm) = rag.vrm
        && let Ok(mut t) = transforms.get_mut(vrm)
    {
        t.translation = t.translation.lerp(rag.root_pose.translation, ease);
        t.rotation = t.rotation.slerp(rag.root_pose.rotation, ease);
    }
}

pub struct RagdollPlugin;

impl Plugin for RagdollPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Ragdoll>().add_systems(PostUpdate, apply_pose.after(AnimationSystems).before(VrmSystemSets::Constraints));
    }
}

/// While limp, the window must stay hit-testable when she is grabbed.
#[must_use]
pub fn holding(rag: &Ragdoll) -> bool {
    rag.active && rag.grabbed.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_have_walls_and_open_seams() {
        use crate::platform::Display;
        let d = |x: f32, y: f32, w: f32, h: f32| Display {
            rect: Rect::new(x, y, x + w, y + h),
            work: Rect::new(x, y, x + w, y + h - 40.0),
            ui_scale: 1.0,
            scale_factor: 1.0,
        };
        let desk = Desktop { displays: vec![d(0.0, 0.0, 1920.0, 1080.0), d(1920.0, 200.0, 1280.0, 1024.0)] };
        let rooms = desk.rooms(10.0, 10.0);
        // Floor of display 1 (taskbar top at y=1040 → -1040 y up, plus radius).
        let q = Desktop::confine(&rooms, Vec2::new(500.0, -1100.0)).unwrap();
        assert!((q.y + 1030.0).abs() < 1e-3);
        // Outer left wall.
        let q = Desktop::confine(&rooms, Vec2::new(-50.0, -500.0)).unwrap();
        assert!((q.x - 10.0).abs() < 1e-3);
        // Outer right wall of display 2.
        let q = Desktop::confine(&rooms, Vec2::new(3300.0, -600.0)).unwrap();
        assert!((q.x - 3190.0).abs() < 1e-3);
        // The seam between the two displays is open (no wall at x=1920 where they overlap).
        assert!(Desktop::confine(&rooms, Vec2::new(1920.0, -600.0)).is_none());
        assert!(Desktop::confine(&rooms, Vec2::new(1915.0, -600.0)).is_none());
        // Above display 2's top edge, next to display 1: a ceiling step.
        let q = Desktop::confine(&rooms, Vec2::new(2100.0, -150.0)).unwrap();
        assert!((q.y + 210.0).abs() < 1e-3, "{q:?}");
    }
}
