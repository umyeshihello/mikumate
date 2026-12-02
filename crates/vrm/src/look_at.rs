//! Port of three-vrm-core `lookAt/`: `VRMLookAt`, its bone / expression appliers and
//! range maps, plus the loader for `VRMC_vrm` (1.0) and `firstPerson` (0.x).

use crate::expressions::ExpressionManager;
use crate::gltf::{f32_array, f32_or};
use crate::humanoid::{HumanBone, Humanoid};
use crate::scene::Scene;
use glam::{EulerRot, Quat, Vec3};
use serde_json::Value;

const INPUT_MAX_VALUE_MINIMUM: f32 = 0.01;

/// `VRMLookAtRangeMap`.
#[derive(Clone, Copy, Debug)]
pub struct RangeMap {
    pub input_max_value: f32,
    pub output_scale: f32,
}

impl RangeMap {
    #[must_use]
    pub fn map(&self, src: f32) -> f32 {
        self.output_scale * (src / self.input_max_value).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RangeMaps {
    pub horizontal_inner: RangeMap,
    pub horizontal_outer: RangeMap,
    pub vertical_down: RangeMap,
    pub vertical_up: RangeMap,
}

#[derive(Clone, Debug)]
pub enum Applier {
    /// `VRMLookAtBoneApplier`.
    Bone {
        maps: RangeMaps,
        face_front: Vec3,
        rest_left: Quat,
        rest_right: Quat,
        rest_left_parent_world: Quat,
        rest_right_parent_world: Quat,
    },
    /// `VRMLookAtExpressionApplier`.
    Expression { maps: RangeMaps },
}

/// `calcAzimuthAltitude`.
fn azimuth_altitude(v: Vec3) -> (f32, f32) {
    (f32::atan2(-v.z, v.x), f32::atan2(v.y, (v.x * v.x + v.z * v.z).sqrt()))
}

/// `sanitizeAngle`.
fn sanitize_angle(a: f32) -> f32 {
    let turns = (a / 2.0 / std::f32::consts::PI).round();
    a - 2.0 * std::f32::consts::PI * turns
}

fn face_front_quat(face_front: Vec3) -> Quat {
    if face_front.distance_squared(Vec3::Z) < 0.01 {
        return Quat::IDENTITY;
    }
    let (az, alt) = azimuth_altitude(face_front);
    Quat::from_euler(EulerRot::YZX, 0.5 * std::f32::consts::PI + az, alt, 0.0)
}

impl Applier {
    /// `applyYawPitch` (degrees).
    pub fn apply(&self, yaw: f32, pitch: f32, scene: &mut Scene, humanoid: &Humanoid, expressions: Option<&mut ExpressionManager>) {
        match self {
            Self::Bone { maps, face_front, rest_left, rest_right, rest_left_parent_world, rest_right_parent_world } => {
                let ff = face_front_quat(*face_front);
                let eyes = [
                    (HumanBone::LeftEye, maps.horizontal_inner, maps.horizontal_outer, *rest_left, *rest_left_parent_world),
                    (HumanBone::RightEye, maps.horizontal_outer, maps.horizontal_inner, *rest_right, *rest_right_parent_world),
                ];
                for (bone, neg_yaw_map, pos_yaw_map, rest, parent_world) in eyes {
                    let (Some(raw), Some(norm)) = (humanoid.raw_node(bone), humanoid.normalized_node(bone)) else { continue };
                    let x = if pitch < 0.0 { -maps.vertical_down.map(-pitch) } else { maps.vertical_up.map(pitch) }.to_radians();
                    let y = if yaw < 0.0 { -neg_yaw_map.map(-yaw) } else { pos_yaw_map.map(yaw) }.to_radians();
                    let q = Quat::from_euler(EulerRot::YXZ, y, x, 0.0);
                    let nq = ff * q * ff.inverse();
                    scene.nodes[norm].rotation = nq;
                    scene.nodes[raw].rotation = parent_world.inverse() * nq * parent_world * rest;
                }
            }
            Self::Expression { maps } => {
                let Some(e) = expressions else { return };
                if pitch < 0.0 {
                    e.set_value("lookDown", 0.0);
                    e.set_value("lookUp", maps.vertical_up.map(-pitch));
                } else {
                    e.set_value("lookUp", 0.0);
                    e.set_value("lookDown", maps.vertical_down.map(pitch));
                }
                if yaw < 0.0 {
                    e.set_value("lookLeft", 0.0);
                    e.set_value("lookRight", maps.horizontal_outer.map(-yaw));
                } else {
                    e.set_value("lookRight", 0.0);
                    e.set_value("lookLeft", maps.horizontal_outer.map(yaw));
                }
            }
        }
    }
}

/// `VRMLookAt`.
#[derive(Clone, Debug)]
pub struct LookAt {
    pub offset_from_head_bone: Vec3,
    pub applier: Applier,
    pub auto_update: bool,
    /// World position to look at (`lookAt.target.getWorldPosition()`).
    pub target: Option<Vec3>,
    pub face_front: Vec3,
    yaw: f32,
    pitch: f32,
    needs_update: bool,
    rest_head_world_quat: Quat,
}

impl LookAt {
    #[must_use]
    pub fn new(scene: &Scene, humanoid: &Humanoid, applier: Applier) -> Self {
        let head = humanoid.raw_node(HumanBone::Head).expect("head is required");
        Self {
            offset_from_head_bone: Vec3::ZERO,
            applier,
            auto_update: true,
            target: None,
            face_front: Vec3::Z,
            yaw: 0.0,
            pitch: 0.0,
            needs_update: true,
            rest_head_world_quat: scene.world_rotation(head),
        }
    }

    #[must_use]
    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    #[must_use]
    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    pub fn set_yaw_pitch(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw;
        self.pitch = pitch;
        self.needs_update = true;
    }

    pub fn reset(&mut self) {
        self.set_yaw_pitch(0.0, 0.0);
    }

    /// `getLookAtWorldPosition`.
    #[must_use]
    pub fn world_position(&self, scene: &Scene, humanoid: &Humanoid) -> Vec3 {
        let head = humanoid.raw_node(HumanBone::Head).expect("head is required");
        scene.nodes[head].world.transform_point3(self.offset_from_head_bone)
    }

    /// `lookAt(position)`: compute yaw/pitch (degrees) toward a world position.
    pub fn look_at(&mut self, position: Vec3, scene: &Scene, humanoid: &Humanoid) {
        let head = humanoid.raw_node(HumanBone::Head).expect("head is required");
        let head_rot_diff_inv = self.rest_head_world_quat * scene.world_rotation(head).inverse();
        let head_pos = self.world_position(scene, humanoid);
        let dir = (head_rot_diff_inv * (position - head_pos)).normalize_or_zero();
        let (az_from, alt_from) = azimuth_altitude(self.face_front);
        let (az_to, alt_to) = azimuth_altitude(dir);
        self.yaw = sanitize_angle(az_to - az_from).to_degrees();
        self.pitch = sanitize_angle(alt_from - alt_to).to_degrees();
        self.needs_update = true;
    }

    /// `update(delta)`.
    pub fn update(&mut self, scene: &mut Scene, humanoid: &Humanoid, expressions: Option<&mut ExpressionManager>) {
        if let (Some(t), true) = (self.target, self.auto_update) {
            self.look_at(t, scene, humanoid);
        }
        if self.needs_update {
            self.needs_update = false;
            self.applier.apply(self.yaw, self.pitch, scene, humanoid, expressions);
        }
    }

    /// `VRMLookAtQuaternionProxy`: drive yaw/pitch from a quaternion (VRMA look-at tracks).
    pub fn set_from_quaternion(&mut self, q: Quat) {
        let (y, x, _) = q.to_euler(EulerRot::YXZ);
        self.set_yaw_pitch(y.to_degrees(), x.to_degrees());
    }
}

fn bone_applier(scene: &Scene, humanoid: &Humanoid, maps: RangeMaps, face_front: Vec3) -> Applier {
    let rest =
        |b| humanoid.raw_node(b).map_or((Quat::IDENTITY, Quat::IDENTITY), |n| (scene.nodes[n].rotation, scene.parent_world_rotation(n)));
    let (rest_left, rest_left_parent_world) = rest(HumanBone::LeftEye);
    let (rest_right, rest_right_parent_world) = rest(HumanBone::RightEye);
    Applier::Bone { maps, face_front, rest_left, rest_right, rest_left_parent_world, rest_right_parent_world }
}

/// `VRMLookAtLoaderPlugin`. World matrices must be current.
#[must_use]
pub fn load(json: &Value, scene: &Scene, humanoid: &Humanoid) -> Option<LookAt> {
    if crate::is_vrm1(json) {
        let s = &json["extensions"]["VRMC_vrm"]["lookAt"];
        if !s.is_object() {
            return None;
        }
        let expression = s["type"].as_str() == Some("expression");
        let default_scale = if expression { 1.0 } else { 10.0 };
        let map = |v: &Value| {
            let mut input = f32_or(&v["inputMaxValue"], 90.0);
            if input < INPUT_MAX_VALUE_MINIMUM {
                log::warn!("VRMLookAtLoaderPlugin: inputMaxValue of a range map is too small");
                input = INPUT_MAX_VALUE_MINIMUM;
            }
            RangeMap { input_max_value: input, output_scale: f32_or(&v["outputScale"], default_scale) }
        };
        let maps = RangeMaps {
            horizontal_inner: map(&s["rangeMapHorizontalInner"]),
            horizontal_outer: map(&s["rangeMapHorizontalOuter"]),
            vertical_down: map(&s["rangeMapVerticalDown"]),
            vertical_up: map(&s["rangeMapVerticalUp"]),
        };
        let applier = if expression { Applier::Expression { maps } } else { bone_applier(scene, humanoid, maps, Vec3::Z) };
        let mut look_at = LookAt::new(scene, humanoid, applier);
        look_at.offset_from_head_bone = f32_array::<3>(&s["offsetFromHeadBone"]).map_or(Vec3::new(0.0, 0.06, 0.0), Vec3::from);
        return Some(look_at);
    }
    let fp = &json["extensions"]["VRM"]["firstPerson"];
    if !fp.is_object() {
        return None;
    }
    let blend_shape = fp["lookAtTypeName"].as_str() == Some("BlendShape");
    let default_scale = if blend_shape { 1.0 } else { 10.0 };
    let map = |v: &Value| {
        let curve: Vec<f64> = v["curve"].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_f64).collect());
        if !curve.is_empty() && curve != [0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0] {
            log::warn!("Curves of LookAtDegreeMap defined in VRM 0.0 are not supported");
        }
        let mut x = f32_or(&v["xRange"], 90.0);
        if x < INPUT_MAX_VALUE_MINIMUM {
            x = INPUT_MAX_VALUE_MINIMUM;
        }
        RangeMap { input_max_value: x, output_scale: f32_or(&v["yRange"], default_scale) }
    };
    let maps = RangeMaps {
        horizontal_inner: map(&fp["lookAtHorizontalInner"]),
        horizontal_outer: map(&fp["lookAtHorizontalOuter"]),
        vertical_down: map(&fp["lookAtVerticalDown"]),
        vertical_up: map(&fp["lookAtVerticalUp"]),
    };
    let applier = if blend_shape { Applier::Expression { maps } } else { bone_applier(scene, humanoid, maps, Vec3::NEG_Z) };
    let mut look_at = LookAt::new(scene, humanoid, applier);
    let o = &fp["firstPersonBoneOffset"];
    look_at.offset_from_head_bone = if o.is_object() {
        Vec3::new(f32_or(&o["x"], 0.0), f32_or(&o["y"], 0.06), -f32_or(&o["z"], 0.0))
    } else {
        Vec3::new(0.0, 0.06, 0.0)
    };
    look_at.face_front = Vec3::NEG_Z;
    Some(look_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_and_range_maps() {
        let (az, alt) = azimuth_altitude(Vec3::Z);
        assert!((az + std::f32::consts::FRAC_PI_2).abs() < 1e-6 && alt.abs() < 1e-6);
        assert!((sanitize_angle(3.0 * std::f32::consts::PI).abs() - std::f32::consts::PI).abs() < 1e-5);
        let m = RangeMap { input_max_value: 90.0, output_scale: 10.0 };
        assert!((m.map(45.0) - 5.0).abs() < 1e-6 && (m.map(180.0) - 10.0).abs() < 1e-6);
    }
}
