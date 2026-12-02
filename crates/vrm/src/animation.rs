//! Port of `@pixiv/three-vrm-animation` (`VRMC_vrm_animation`, .vrma files):
//! `VRMAnimationLoaderPlugin`, `VRMAnimation` and `createVRMAnimationClip`, plus the parts
//! of three.js' `KeyframeTrack` / `AnimationMixer` needed to play the clips (sampling with
//! linear / step / cubic-spline interpolation and weighted cross-fading).

use crate::gltf::{Gltf, index};
use crate::humanoid::HumanBone;
use crate::model::{Interpolation, LoadOptions, Model, Track, TrackPath};
use crate::{MetaVersion, Vrm};
use anyhow::{Result, bail};
use glam::{Mat4, Quat, Vec3};
use std::collections::BTreeMap;

/// A keyframe track (three's `KeyframeTrack`): `times` and `stride`-sized `values`.
#[derive(Clone, Debug)]
pub struct Keyframes {
    pub times: Vec<f32>,
    pub values: Vec<f32>,
    pub stride: usize,
    pub interpolation: Interpolation,
}

impl Keyframes {
    fn from_track(t: &Track, stride: usize) -> Self {
        Self { times: t.times.clone(), values: t.values.clone(), stride, interpolation: t.interpolation }
    }

    /// Map every keyframe value (including cubic-spline tangents) through `f`.
    fn map_chunks(&mut self, f: impl Fn(&mut [f32])) {
        for c in self.values.chunks_exact_mut(self.stride) {
            f(c);
        }
    }

    /// The value at time `t` (clamped to the first / last key).
    #[must_use]
    pub fn sample(&self, t: f32) -> Vec<f32> {
        let n = self.times.len();
        let s = self.stride;
        let cubic = self.interpolation == Interpolation::CubicSpline;
        // Cubic-spline values are [in-tangent, value, out-tangent] per key.
        let value = |k: usize| if cubic { &self.values[(3 * k + 1) * s..(3 * k + 2) * s] } else { &self.values[k * s..(k + 1) * s] };
        if n == 0 || self.values.len() < n * s * if cubic { 3 } else { 1 } {
            return vec![0.0; s];
        }
        if t <= self.times[0] || n == 1 {
            return value(0).to_vec();
        }
        if t >= self.times[n - 1] {
            return value(n - 1).to_vec();
        }
        let k = self.times.partition_point(|&x| x <= t) - 1;
        let (t0, t1) = (self.times[k], self.times[k + 1]);
        let dt = t1 - t0;
        let u = if dt > 0.0 { (t - t0) / dt } else { 0.0 };
        match self.interpolation {
            Interpolation::Step => value(k).to_vec(),
            Interpolation::Linear => {
                let (a, b) = (value(k), value(k + 1));
                if s == 4 {
                    // QuaternionKeyframeTrack → slerp.
                    let qa = Quat::from_slice(a);
                    let qb = Quat::from_slice(b);
                    qa.slerp(qb, u).to_array().to_vec()
                } else {
                    a.iter().zip(b).map(|(x, y)| x + (y - x) * u).collect()
                }
            }
            Interpolation::CubicSpline => {
                // GLTFCubicSplineInterpolant (+ normalize for quaternions).
                let out_tangent = &self.values[(3 * k + 2) * s..(3 * k + 3) * s];
                let in_tangent = &self.values[(3 * (k + 1)) * s..(3 * (k + 1) + 1) * s];
                let (p0, p1) = (value(k), value(k + 1));
                let (u2, u3) = (u * u, u * u * u);
                let s2 = -2.0 * u3 + 3.0 * u2;
                let s3 = u3 - u2;
                let s0 = 1.0 - s2;
                let s1 = s3 - u2 + u;
                let mut r: Vec<f32> =
                    (0..s).map(|i| s0 * p0[i] + s1 * out_tangent[i] * dt + s2 * p1[i] + s3 * in_tangent[i] * dt).collect();
                if s == 4 {
                    r = Quat::from_slice(&r).normalize().to_array().to_vec();
                }
                r
            }
        }
    }
}

/// `VRMAnimation`: a retargetable clip in the VRM humanoid's normalized space.
#[derive(Clone, Debug, Default)]
pub struct VrmAnimation {
    pub duration: f32,
    pub rest_hips_position: Vec3,
    pub translation: BTreeMap<HumanBone, Keyframes>,
    pub rotation: BTreeMap<HumanBone, Keyframes>,
    pub expression_preset: BTreeMap<String, Keyframes>,
    pub expression_custom: BTreeMap<String, Keyframes>,
    pub look_at: Option<Keyframes>,
}

/// `VRMAnimationLoaderPlugin`: parse every animation in a .vrma file.
#[allow(clippy::too_many_lines)] // mirrors the upstream plugin step by step
pub fn load_vrma(bytes: &[u8]) -> Result<Vec<VrmAnimation>> {
    let gltf = Gltf::from_slice(bytes)?;
    let json = &gltf.json;
    let used = json["extensionsUsed"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some("VRMC_vrm_animation")));
    let ext = &json["extensions"]["VRMC_vrm_animation"];
    if !used || !ext.is_object() {
        bail!("not a VRM animation (VRMC_vrm_animation is missing)");
    }
    match ext["specVersion"].as_str() {
        None => log::warn!("VRMAnimationLoaderPlugin: specVersion of the VRMA is not defined. Assuming the spec version is 1.0."),
        Some("1.0") => {}
        Some("1.0-draft") => log::warn!("VRMAnimationLoaderPlugin: Using a draft spec version: 1.0-draft."),
        Some(v) => bail!("VRMAnimationLoaderPlugin: Unknown VRMC_vrm_animation spec version: {v}"),
    }
    let model = Model::load(&gltf, LoadOptions { meshes: false, animations: true })?;
    let scene = &model.scene;

    // _createNodeMap
    let mut humanoid_index = BTreeMap::new();
    for (name, bone) in ext["humanoid"]["humanBones"].as_object().into_iter().flatten() {
        if let (Some(b), Some(n)) = (HumanBone::from_name(name), index(&bone["node"])) {
            humanoid_index.insert(n, b);
        }
    }
    let mut expression_index = BTreeMap::new();
    for kind in ["preset", "custom"] {
        for (name, e) in ext["expressions"][kind].as_object().into_iter().flatten() {
            if let Some(n) = index(&e["node"]) {
                expression_index.insert(n, (kind == "preset" && crate::expressions::PRESETS.contains(&name.as_str()), name.clone()));
            }
        }
    }
    let look_at_index = index(&ext["lookAt"]["node"]);

    // _createBoneWorldMatrixMap
    let mut world: BTreeMap<HumanBone, Mat4> = BTreeMap::new();
    let mut hips_parent = Mat4::IDENTITY;
    for (&n, &b) in &humanoid_index {
        if n < scene.nodes.len() {
            world.insert(b, scene.nodes[n].world);
            if b == HumanBone::Hips {
                hips_parent = scene.parent_world(n);
            }
        }
    }
    let rest_hips_position = world.get(&HumanBone::Hips).map_or(Vec3::ZERO, |m| m.w_axis.truncate());
    if rest_hips_position.y < 1e-3 {
        log::warn!("VRMAnimationLoaderPlugin: The loaded VRM Animation might violate the VRM T-pose (rest hips y is ~0 or below)");
    }
    let rot_of = |m: &Mat4| m.to_scale_rotation_translation().1;

    let mut out = Vec::new();
    for anim in &model.animations {
        let mut result = VrmAnimation { duration: anim.duration, rest_hips_position, ..VrmAnimation::default() };
        for track in &anim.tracks {
            if let Some(&bone) = humanoid_index.get(&track.node) {
                match track.path {
                    TrackPath::Translation if bone == HumanBone::Hips => {
                        let mut k = Keyframes::from_track(track, 3);
                        k.map_chunks(|v| {
                            let p = hips_parent.transform_point3(Vec3::from_slice(v));
                            v.copy_from_slice(&p.to_array());
                        });
                        result.translation.insert(bone, k);
                    }
                    TrackPath::Translation => {
                        log::warn!("The animation contains a translation track for {}, which is not permitted; ignoring", bone.name());
                    }
                    TrackPath::Rotation => {
                        let mut parent = bone.parent();
                        while let Some(p) = parent {
                            if world.contains_key(&p) {
                                break;
                            }
                            parent = p.parent();
                        }
                        let parent_rot = parent.map_or_else(|| rot_of(&hips_parent), |p| rot_of(&world[&p]));
                        let inv_rot = rot_of(&world[&bone]).inverse();
                        let mut k = Keyframes::from_track(track, 4);
                        k.map_chunks(|v| {
                            let q = parent_rot * Quat::from_slice(v) * inv_rot;
                            v.copy_from_slice(&q.to_array());
                        });
                        result.rotation.insert(bone, k);
                    }
                    _ => bail!("Invalid path for humanoid bone {}", bone.name()),
                }
                continue;
            }
            if let Some((preset, name)) = expression_index.get(&track.node) {
                if track.path != TrackPath::Translation {
                    bail!("Invalid path for expression {name}");
                }
                // The weight is the x of a translation track.
                let mut k = Keyframes::from_track(track, 3);
                k.values = k.values.as_chunks::<3>().0.iter().map(|c| c[0]).collect();
                k.stride = 1;
                if *preset {
                    result.expression_preset.insert(name.clone(), k);
                } else {
                    result.expression_custom.insert(name.clone(), k);
                }
                continue;
            }
            if Some(track.node) == look_at_index {
                if track.path != TrackPath::Rotation {
                    bail!("Invalid path for lookAt");
                }
                result.look_at = Some(Keyframes::from_track(track, 4));
            }
        }
        out.push(result);
    }
    Ok(out)
}

/// `createVRMAnimationClip`: an animation bound to one VRM (retargeted, 0.x flipped).
#[derive(Clone, Debug, Default)]
pub struct Clip {
    pub duration: f32,
    pub hips_translation: Option<Keyframes>,
    pub rotation: BTreeMap<HumanBone, Keyframes>,
    pub expressions: BTreeMap<String, Keyframes>,
    pub look_at: Option<Keyframes>,
}

impl Clip {
    #[must_use]
    pub fn new(anim: &VrmAnimation, vrm: &Vrm) -> Self {
        let v0 = vrm.meta_version == MetaVersion::V0;
        let h = &vrm.humanoid;
        let mut clip = Self { duration: anim.duration, ..Self::default() };
        for (&bone, k) in &anim.rotation {
            if h.normalized_node(bone).is_some() {
                let mut k = k.clone();
                if v0 {
                    k.map_chunks(|q| {
                        q[0] = -q[0];
                        q[2] = -q[2];
                    });
                }
                clip.rotation.insert(bone, k);
            }
        }
        if let (Some(k), Some(_)) = (anim.translation.get(&HumanBone::Hips), h.normalized_node(HumanBone::Hips)) {
            let humanoid_y = h.normalized.rest_pose.get(&HumanBone::Hips).map_or(0.0, |p| p.position.y);
            let scale = humanoid_y / anim.rest_hips_position.y;
            let mut k = k.clone();
            k.map_chunks(|v| {
                for (i, x) in v.iter_mut().enumerate() {
                    *x *= if v0 && i != 1 { -scale } else { scale };
                }
            });
            clip.hips_translation = Some(k);
        }
        if let Some(em) = &vrm.expressions {
            for (name, k) in anim.expression_preset.iter().chain(&anim.expression_custom) {
                if em.get(name).is_some() {
                    clip.expressions.insert(name.clone(), k.clone());
                }
            }
        }
        if vrm.look_at.is_some() {
            clip.look_at.clone_from(&anim.look_at);
        }
        clip
    }

    /// Sample the clip into a normalized-rig pose, expression weights and look-at rotation.
    #[must_use]
    pub fn sample(&self, t: f32) -> Sample {
        let mut s = Sample::default();
        for (&bone, k) in &self.rotation {
            s.rotations.insert(bone, Quat::from_slice(&k.sample(t)));
        }
        s.hips = self.hips_translation.as_ref().map(|k| Vec3::from_slice(&k.sample(t)));
        for (name, k) in &self.expressions {
            s.expressions.insert(name.clone(), k.sample(t)[0]);
        }
        s.look_at = self.look_at.as_ref().map(|k| Quat::from_slice(&k.sample(t)));
        s
    }
}

/// One sampled frame of a [`Clip`].
#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub rotations: BTreeMap<HumanBone, Quat>,
    pub hips: Option<Vec3>,
    pub expressions: BTreeMap<String, f32>,
    pub look_at: Option<Quat>,
}

/// A playing clip in the [`Mixer`] (three's `AnimationAction`).
#[derive(Clone, Debug)]
pub struct Action {
    pub clip: usize,
    pub time: f32,
    pub looping: bool,
    pub speed: f32,
    pub weight: f32,
    fade_from: f32,
    fade_to: f32,
    fade_time: f32,
    fade_duration: f32,
}

impl Action {
    #[must_use]
    pub fn finished(&self, clips: &[Clip]) -> bool {
        !self.looping && if self.speed < 0.0 { self.time <= 0.0 } else { self.time >= clips[self.clip].duration }
    }
}

/// A small `AnimationMixer`: cross-fades between clips and writes the blended pose into
/// the normalized humanoid rig (absolute local rotations, like three's mixer binding to
/// `Normalized_*.quaternion`).
#[derive(Clone, Debug, Default)]
pub struct Mixer {
    pub clips: Vec<Clip>,
    pub actions: Vec<Action>,
}

impl Mixer {
    /// Play `clip`, fading every other action out over `fade` seconds.
    pub fn play(&mut self, clip: usize, looping: bool, fade: f32) {
        for a in &mut self.actions {
            a.fade_from = a.weight;
            a.fade_to = 0.0;
            a.fade_time = 0.0;
            a.fade_duration = fade;
        }
        let start = if fade > 0.0 && !self.actions.is_empty() { 0.0 } else { 1.0 };
        if fade <= 0.0 {
            self.actions.clear();
        }
        self.actions.push(Action {
            clip,
            time: 0.0,
            looping,
            speed: 1.0,
            weight: start,
            fade_from: start,
            fade_to: 1.0,
            fade_time: 0.0,
            fade_duration: fade,
        });
    }

    /// The most recently started action.
    #[must_use]
    pub fn current(&self) -> Option<&Action> {
        self.actions.last()
    }

    pub fn current_mut(&mut self) -> Option<&mut Action> {
        self.actions.last_mut()
    }

    pub fn advance(&mut self, delta: f32) {
        for a in &mut self.actions {
            let d = self.clips[a.clip].duration;
            a.time += delta * a.speed;
            if a.looping && d > 0.0 {
                a.time = a.time.rem_euclid(d);
            } else {
                a.time = a.time.clamp(0.0, d);
            }
            if a.fade_duration > 0.0 {
                a.fade_time = (a.fade_time + delta).min(a.fade_duration);
                let u = a.fade_time / a.fade_duration;
                a.weight = a.fade_from + (a.fade_to - a.fade_from) * u;
            } else {
                a.weight = a.fade_to;
            }
        }
        let n = self.actions.len();
        let mut i = 0;
        self.actions.retain(|a| {
            i += 1;
            i == n || a.weight > 0.0 || a.fade_to > 0.0
        });
    }

    /// Blend all actions into one sample. Rotations are blended by accumulated slerp,
    /// translations / weights linearly; bones missing from a clip keep the rest pose.
    #[must_use]
    pub fn sample(&self) -> Sample {
        let mut out = Sample::default();
        let mut total = 0.0f32;
        let mut hips = Vec3::ZERO;
        let mut hips_w = 0.0f32;
        let mut look_w = 0.0f32;
        for a in &self.actions {
            if a.weight <= 0.0 {
                continue;
            }
            let s = self.clips[a.clip].sample(a.time);
            total += a.weight;
            let u = a.weight / total;
            for (&b, &q) in &s.rotations {
                let cur = out.rotations.get(&b).copied().unwrap_or(Quat::IDENTITY);
                out.rotations.insert(b, cur.slerp(q, u));
            }
            for (b, cur) in &mut out.rotations {
                if !s.rotations.contains_key(b) {
                    *cur = cur.slerp(Quat::IDENTITY, u);
                }
            }
            if let Some(h) = s.hips {
                hips += h * a.weight;
                hips_w += a.weight;
            }
            for (name, w) in &s.expressions {
                *out.expressions.entry(name.clone()).or_default() += w * a.weight;
            }
            if let Some(q) = s.look_at {
                look_w += a.weight;
                let cur = out.look_at.unwrap_or(Quat::IDENTITY);
                out.look_at = Some(cur.slerp(q, a.weight / look_w));
            }
        }
        if hips_w > 0.0 {
            out.hips = Some(hips / hips_w);
        }
        out
    }

    /// Sample and apply to the VRM's normalized rig, expressions and look-at.
    pub fn apply(&self, vrm: &mut Vrm) {
        let s = self.sample();
        let h = &vrm.humanoid;
        // Clip rotations are absolute local rotations of the normalized bones (identity rest).
        for (&b, &q) in &s.rotations {
            if let Some(n) = h.normalized_node(b) {
                vrm.model.scene.nodes[n].rotation = q;
            }
        }
        if let (Some(p), Some(n)) = (s.hips, h.normalized_node(HumanBone::Hips)) {
            vrm.model.scene.nodes[n].translation = p;
        }
        if let Some(em) = &mut vrm.expressions {
            for (name, w) in &s.expressions {
                em.set_value(name, *w);
            }
        }
        if let (Some(q), Some(la)) = (s.look_at, &mut vrm.look_at) {
            la.set_from_quaternion(q);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframe_sampling() {
        let k = Keyframes { times: vec![0.0, 1.0], values: vec![0.0, 10.0], stride: 1, interpolation: Interpolation::Linear };
        assert!((k.sample(0.25)[0] - 2.5).abs() < 1e-6);
        assert!((k.sample(-1.0)[0]).abs() < 1e-6 && (k.sample(5.0)[0] - 10.0).abs() < 1e-6);
        let s = Keyframes { interpolation: Interpolation::Step, ..k.clone() };
        assert!((s.sample(0.9)[0]).abs() < 1e-6);
        let q1 = Quat::from_rotation_y(1.0);
        let qk = Keyframes {
            times: vec![0.0, 1.0],
            values: [Quat::IDENTITY.to_array(), q1.to_array()].concat(),
            stride: 4,
            interpolation: Interpolation::Linear,
        };
        let mid = Quat::from_slice(&qk.sample(0.5));
        assert!(mid.angle_between(Quat::from_rotation_y(0.5)) < 1e-5);
        // Cubic spline with zero tangents is a smoothstep between keys.
        let c = Keyframes {
            times: vec![0.0, 1.0],
            values: vec![0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            stride: 1,
            interpolation: Interpolation::CubicSpline,
        };
        assert!((c.sample(0.5)[0] - 0.5).abs() < 1e-6 && (c.sample(0.25)[0] - 0.156_25).abs() < 1e-6);
    }

    #[test]
    fn mixer_crossfades() {
        let mk = |q: Quat| Clip {
            duration: 1.0,
            rotation: [(
                HumanBone::Head,
                Keyframes { times: vec![0.0], values: q.to_array().to_vec(), stride: 4, interpolation: Interpolation::Linear },
            )]
            .into(),
            ..Clip::default()
        };
        let mut m = Mixer { clips: vec![mk(Quat::IDENTITY), mk(Quat::from_rotation_y(1.0))], actions: vec![] };
        m.play(0, true, 0.0);
        m.play(1, true, 1.0);
        m.advance(0.5);
        let q = m.sample().rotations[&HumanBone::Head];
        assert!(q.angle_between(Quat::from_rotation_y(0.5)) < 1e-4, "{q}");
        m.advance(0.6);
        assert_eq!(m.actions.len(), 1);
        assert!(m.sample().rotations[&HumanBone::Head].angle_between(Quat::from_rotation_y(1.0)) < 1e-4);
    }
}
