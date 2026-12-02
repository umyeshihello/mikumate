//! Port of `@pixiv/three-vrm-springbone`: joints, colliders (sphere / capsule / plane,
//! including `VRMC_springBone_extended_collider`), limits (`VRMC_springBone_limit`), the
//! dependency-sorted manager and the loader for `VRMC_springBone` (1.0) and
//! `secondaryAnimation` (0.x).

use crate::gltf::{f32_array, f32_or, index};
use crate::scene::{NodeId, Scene};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub enum ColliderShape {
    Sphere { offset: Vec3, radius: f32, inside: bool },
    Capsule { offset: Vec3, tail: Vec3, radius: f32, inside: bool },
    Plane { offset: Vec3, normal: Vec3 },
}

impl ColliderShape {
    fn offset(&self) -> Vec3 {
        match *self {
            Self::Sphere { offset, .. } | Self::Capsule { offset, .. } | Self::Plane { offset, .. } => offset,
        }
    }

    /// `calculateCollision`: signed distance; `dir` receives the push direction when < 0.
    fn collide(&self, collider: &Mat4, object: Vec3, object_radius: f32, dir: &mut Vec3) -> f32 {
        match *self {
            Self::Sphere { radius, inside, .. } => {
                *dir = object - collider.w_axis.truncate();
                let length = dir.length();
                let distance = if inside { radius - object_radius - length } else { length - object_radius - radius };
                if distance < 0.0 {
                    *dir /= length;
                    if inside {
                        *dir = -*dir;
                    }
                }
                distance
            }
            Self::Capsule { offset, tail, radius, inside } => {
                let head = collider.w_axis.truncate();
                let mut shaft = collider.transform_point3(tail - offset) - head;
                let len_sq = shaft.length_squared();
                *dir = object - head;
                let dot = shaft.dot(*dir);
                if dot <= 0.0 {
                } else if len_sq <= dot {
                    *dir -= shaft;
                } else {
                    shaft *= dot / len_sq;
                    *dir -= shaft;
                }
                let length = dir.length();
                let distance = if inside { radius - object_radius - length } else { length - object_radius - radius };
                if distance < 0.0 {
                    *dir /= length;
                    if inside {
                        *dir = -*dir;
                    }
                }
                distance
            }
            Self::Plane { normal, .. } => {
                let v = object - collider.w_axis.truncate();
                let n = (Mat3::from_mat4(*collider).inverse().transpose() * normal).normalize();
                let distance = v.dot(n) - object_radius;
                *dir = n;
                distance
            }
        }
    }
}

/// `VRMSpringBoneCollider`: a shape attached to a node.
#[derive(Clone, Copy, Debug)]
pub struct Collider {
    pub node: NodeId,
    pub shape: ColliderShape,
}

impl Collider {
    /// `colliderMatrix`: the node's world matrix with the shape offset applied to translation.
    fn matrix(&self, scene: &Scene) -> Mat4 {
        let mut m = scene.nodes[self.node].world;
        m.w_axis = m.transform_point3(self.shape.offset()).extend(1.0);
        m
    }
}

#[derive(Clone, Debug, Default)]
pub struct ColliderGroup {
    pub name: Option<String>,
    pub colliders: Vec<usize>,
}

#[derive(Clone, Copy, Debug)]
pub enum LimitKind {
    Cone { angle: f32 },
    Hinge { angle: f32 },
    Spherical { pitch: f32, yaw: f32 },
}

const SINGULARITY_EPSILON: f32 = 1.490_116_1e-8; // sqrt(Number.EPSILON), as in three-vrm (f64 EPSILON).

/// `VRMSpringBoneLimit*`.
#[derive(Clone, Copy, Debug)]
pub struct Limit {
    pub kind: LimitKind,
    pub rotation: Quat,
    total: Quat,
    total_inv: Quat,
}

impl Limit {
    #[must_use]
    pub fn new(kind: LimitKind, rotation: Quat) -> Self {
        let kind = match kind {
            LimitKind::Cone { angle } => LimitKind::Cone { angle: angle.clamp(0.0, std::f32::consts::PI) },
            LimitKind::Hinge { angle } => LimitKind::Hinge { angle: angle.clamp(0.0, std::f32::consts::PI) },
            LimitKind::Spherical { pitch, yaw } => {
                LimitKind::Spherical { pitch: pitch.clamp(0.0, std::f32::consts::PI), yaw: yaw.clamp(0.0, std::f32::consts::FRAC_PI_2) }
            }
        };
        Self { kind, rotation, total: Quat::IDENTITY, total_inv: Quat::IDENTITY }
    }

    fn precalc(&mut self, world_initial_rotation: Quat, bone_axis: Vec3) {
        let axis_q = if bone_axis == Vec3::NEG_Y {
            Quat::from_axis_angle(Vec3::X, std::f32::consts::PI)
        } else {
            Quat::from_rotation_arc(Vec3::Y, bone_axis)
        };
        self.total = world_initial_rotation * axis_q * self.rotation;
        self.total_inv = self.total.inverse();
    }

    fn apply(&self, tail_dir: &mut Vec3) {
        let mut d = self.total_inv * *tail_dir;
        match self.kind {
            LimitKind::Cone { angle } => {
                let cos = angle.cos();
                if d.y < cos {
                    let h = 1.0 - d.y * d.y;
                    if h < SINGULARITY_EPSILON {
                        d.x = 0.0;
                        d.z = (1.0 - cos * cos).sqrt();
                    } else {
                        let s = ((1.0 - cos * cos) / h).sqrt();
                        d.x *= s;
                        d.z *= s;
                    }
                    d.y = cos;
                }
            }
            LimitKind::Hinge { angle } => {
                let proj = d.y * d.y + d.z * d.z;
                if proj < SINGULARITY_EPSILON {
                    d = Vec3::Y;
                } else {
                    if d.x != 0.0 {
                        let s = 1.0 / proj.sqrt();
                        d = Vec3::new(0.0, d.y * s, d.z * s);
                    }
                    let cos = angle.cos();
                    if d.y < cos {
                        let sin = (1.0 - cos * cos).sqrt();
                        let z_sign = if d.z < 0.0 { -1.0 } else { 1.0 };
                        d.y = cos;
                        d.z = sin * z_sign;
                    }
                }
            }
            LimitKind::Spherical { pitch: max_pitch, yaw: max_yaw } => {
                let mut pitch = if d.y < -1.0 + SINGULARITY_EPSILON {
                    std::f32::consts::PI
                } else if d.x.abs() > 1.0 - SINGULARITY_EPSILON {
                    0.0
                } else {
                    d.z.atan2(d.y)
                };
                let mut yaw = d.x.clamp(-1.0, 1.0).asin();
                if pitch.abs() > max_pitch {
                    pitch = max_pitch * pitch.signum();
                }
                if yaw.abs() > max_yaw {
                    yaw = max_yaw * yaw.signum();
                }
                let (sy, cy) = yaw.sin_cos();
                d = Vec3::new(sy, cy * pitch.cos(), cy * pitch.sin());
            }
        }
        *tail_dir = self.total * d;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct JointSettings {
    pub hit_radius: f32,
    pub stiffness: f32,
    pub gravity_power: f32,
    pub gravity_dir: Vec3,
    pub drag_force: f32,
}

impl Default for JointSettings {
    fn default() -> Self {
        Self { hit_radius: 0.0, stiffness: 1.0, gravity_power: 0.0, gravity_dir: Vec3::NEG_Y, drag_force: 0.4 }
    }
}

/// `VRMSpringBoneJoint`.
#[derive(Clone, Debug)]
pub struct Joint {
    pub bone: NodeId,
    pub child: Option<NodeId>,
    pub settings: JointSettings,
    pub limit: Option<Limit>,
    pub collider_groups: Vec<usize>,
    pub center: Option<NodeId>,
    current_tail: Vec3,
    prev_tail: Vec3,
    bone_axis: Vec3,
    world_bone_length: f32,
    initial_local_matrix: Mat4,
    initial_local_rotation: Quat,
    initial_local_child_position: Vec3,
}

impl Joint {
    #[must_use]
    pub fn new(bone: NodeId, child: Option<NodeId>, settings: JointSettings, collider_groups: Vec<usize>) -> Self {
        Self {
            bone,
            child,
            settings,
            limit: None,
            collider_groups,
            center: None,
            current_tail: Vec3::ZERO,
            prev_tail: Vec3::ZERO,
            bone_axis: Vec3::ZERO,
            world_bone_length: 0.0,
            initial_local_matrix: Mat4::IDENTITY,
            initial_local_rotation: Quat::IDENTITY,
            initial_local_child_position: Vec3::ZERO,
        }
    }

    /// The simulated tail position (`_currentTail`, in center space).
    #[must_use]
    pub fn tail(&self) -> Vec3 {
        self.current_tail
    }

    fn center_to_world(&self, scene: &Scene) -> Mat4 {
        self.center.map_or(Mat4::IDENTITY, |c| scene.nodes[c].world)
    }

    fn world_to_center(&self, scene: &Scene) -> Mat4 {
        self.center.map_or(Mat4::IDENTITY, |c| scene.nodes[c].world.inverse())
    }

    fn set_init_state(&mut self, scene: &Scene) {
        let bone = &scene.nodes[self.bone];
        self.initial_local_matrix = bone.local();
        self.initial_local_rotation = bone.rotation;
        self.initial_local_child_position = match self.child {
            Some(c) => scene.nodes[c].translation,
            None => bone.translation.normalize_or_zero() * 0.07,
        };
        self.current_tail = self.world_to_center(scene).transform_point3(bone.world.transform_point3(self.initial_local_child_position));
        self.prev_tail = self.current_tail;
        self.bone_axis = self.initial_local_child_position.normalize_or_zero();
    }

    fn reset(&mut self, scene: &mut Scene) {
        scene.nodes[self.bone].rotation = self.initial_local_rotation;
        let world = scene.parent_world(self.bone) * scene.nodes[self.bone].local();
        scene.nodes[self.bone].world = world;
        self.current_tail = self.world_to_center(scene).transform_point3(world.transform_point3(self.initial_local_child_position));
        self.prev_tail = self.current_tail;
    }

    fn update(&mut self, delta: f32, scene: &mut Scene, colliders: &[Collider], groups: &[ColliderGroup]) {
        if delta <= 0.0 {
            return;
        }
        // _calcWorldSpaceBoneLength
        let bone_world = scene.nodes[self.bone].world;
        let head = bone_world.w_axis.truncate();
        let tail_world = match self.child {
            Some(c) => scene.nodes[c].world.w_axis.truncate(),
            None => bone_world.transform_point3(self.initial_local_child_position),
        };
        self.world_bone_length = (head - tail_world).length();

        let parent_world = scene.parent_world(self.bone);
        let initial_world = parent_world * self.initial_local_matrix;
        let initial_world_inv = initial_world.inverse();
        let world_position = head;
        if let Some(limit) = &mut self.limit {
            let parent_rot = scene.nodes[self.bone].parent.map_or(Quat::IDENTITY, |p| scene.world_rotation(p));
            limit.precalc((parent_rot * self.initial_local_rotation).normalize(), self.bone_axis);
        }
        let world_bone_axis = initial_world.transform_vector3(self.bone_axis).normalize_or_zero();
        let inertia = (self.current_tail - self.prev_tail) * (1.0 - self.settings.drag_force);
        let mut next_tail = self.center_to_world(scene).transform_point3(self.current_tail + inertia)
            + world_bone_axis * (self.settings.stiffness * delta)
            + self.settings.gravity_dir * (self.settings.gravity_power * delta);
        let mut dir = (next_tail - world_position).normalize_or_zero();
        if let Some(l) = &self.limit {
            l.apply(&mut dir);
        }
        next_tail = dir * self.world_bone_length + world_position;

        // _collision
        let mut push = Vec3::ZERO;
        for &g in &self.collider_groups {
            for &c in &groups[g].colliders {
                let collider = &colliders[c];
                let m = collider.matrix(scene);
                let dist = collider.shape.collide(&m, next_tail, self.settings.hit_radius, &mut push);
                if dist < 0.0 {
                    next_tail += push * -dist;
                    let mut d = (next_tail - world_position).normalize_or_zero();
                    if let Some(l) = &self.limit {
                        l.apply(&mut d);
                    }
                    next_tail = d * self.world_bone_length + world_position;
                }
            }
        }

        self.prev_tail = self.current_tail;
        self.current_tail = self.world_to_center(scene).transform_point3(next_tail);
        let to = initial_world_inv.transform_point3(next_tail).normalize_or_zero();
        let rot = self.initial_local_rotation * Quat::from_rotation_arc(self.bone_axis, to);
        scene.nodes[self.bone].rotation = rot;
        scene.nodes[self.bone].world = parent_world * scene.nodes[self.bone].local();
    }
}

/// `VRMSpringBoneManager`.
#[derive(Clone, Debug, Default)]
pub struct SpringBoneManager {
    pub joints: Vec<Joint>,
    pub colliders: Vec<Collider>,
    pub collider_groups: Vec<ColliderGroup>,
    sorted: Vec<usize>,
    ancestors: Vec<NodeId>,
    sorted_dirty: bool,
}

impl SpringBoneManager {
    pub fn add_joint(&mut self, joint: Joint) {
        self.joints.push(joint);
        self.sorted_dirty = true;
    }

    fn joints_by_bone(&self) -> HashMap<NodeId, Vec<usize>> {
        let mut map: HashMap<NodeId, Vec<usize>> = HashMap::new();
        for (i, j) in self.joints.iter().enumerate() {
            map.entry(j.bone).or_default().push(i);
        }
        map
    }

    /// `_sortJoints`: order joints so ancestors (and collider owners) update first.
    fn sort(&mut self, scene: &Scene) {
        if !self.sorted_dirty {
            return;
        }
        let by_bone = self.joints_by_bone();
        let mut order = Vec::new();
        let mut tried = HashSet::new();
        let mut done = HashSet::new();
        let mut ancestors = HashSet::new();
        let mut warned = false;
        for i in 0..self.joints.len() {
            self.insert_sorted(i, scene, &by_bone, &mut tried, &mut done, &mut order, &mut ancestors, &mut warned);
        }
        self.sorted = order;
        let anc: Vec<NodeId> = ancestors.into_iter().collect();
        self.ancestors.clear();
        if let Some(lca) = scene.lowest_common_ancestor(&anc) {
            self.ancestors.push(lca);
            let mut stack: Vec<NodeId> = scene.nodes[lca].children.iter().rev().copied().collect();
            while let Some(n) = stack.pop() {
                if by_bone.get(&n).is_some_and(|v| !v.is_empty()) {
                    continue;
                }
                self.ancestors.push(n);
                stack.extend(scene.nodes[n].children.iter().rev().copied());
            }
        }
        self.sorted_dirty = false;
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_sorted(
        &self,
        i: usize,
        scene: &Scene,
        by_bone: &HashMap<NodeId, Vec<usize>>,
        tried: &mut HashSet<usize>,
        done: &mut HashSet<usize>,
        order: &mut Vec<usize>,
        ancestors: &mut HashSet<NodeId>,
        warned: &mut bool,
    ) {
        if done.contains(&i) {
            return;
        }
        if !tried.insert(i) {
            if !*warned {
                log::warn!("VRMSpringBoneManager: Circular dependency detected");
                *warned = true;
            }
            return;
        }
        // dependencies: the bone's parent and every collider node.
        let j = &self.joints[i];
        let mut deps: Vec<NodeId> = Vec::new();
        if let Some(p) = scene.nodes[j.bone].parent {
            deps.push(p);
        }
        for &g in &j.collider_groups {
            deps.extend(self.collider_groups[g].colliders.iter().map(|&c| self.colliders[c].node));
        }
        for dep in deps {
            let mut encountered = false;
            let mut ancestor = None;
            for a in scene.ancestors_from_root(dep) {
                if let Some(js) = by_bone.get(&a) {
                    for &k in js {
                        encountered = true;
                        self.insert_sorted(k, scene, by_bone, tried, done, order, ancestors, warned);
                    }
                } else if !encountered {
                    ancestor = Some(a);
                }
            }
            if let Some(a) = ancestor {
                ancestors.insert(a);
            }
        }
        order.push(i);
        done.insert(i);
    }

    /// `setInitState`.
    pub fn set_init_state(&mut self, scene: &mut Scene) {
        self.sort(scene);
        for k in 0..self.sorted.len() {
            let i = self.sorted[k];
            let bone = self.joints[i].bone;
            scene.nodes[bone].world = scene.parent_world(bone) * scene.nodes[bone].local();
            self.joints[i].set_init_state(scene);
        }
    }

    /// `reset`.
    pub fn reset(&mut self, scene: &mut Scene) {
        self.sort(scene);
        for k in 0..self.sorted.len() {
            let i = self.sorted[k];
            let bone = self.joints[i].bone;
            scene.nodes[bone].world = scene.parent_world(bone) * scene.nodes[bone].local();
            self.joints[i].reset(scene);
        }
    }

    /// `update(delta)`.
    pub fn update(&mut self, delta: f32, scene: &mut Scene) {
        self.sort(scene);
        for (k, &a) in self.ancestors.iter().enumerate() {
            scene.update_world_matrix(a, k == 0, false);
        }
        let by_bone = self.joints_by_bone();
        for k in 0..self.sorted.len() {
            let i = self.sorted[k];
            let bone = self.joints[i].bone;
            scene.nodes[bone].world = scene.parent_world(bone) * scene.nodes[bone].local();
            let (colliders, groups) = (&self.colliders, &self.collider_groups);
            self.joints[i].update(delta, scene, colliders, groups);
            // traverseChildrenUntilConditionMet(bone, _relevantChildrenUpdated)
            let mut stack: Vec<NodeId> = scene.nodes[bone].children.clone();
            while let Some(n) = stack.pop() {
                if by_bone.get(&n).is_some_and(|v| !v.is_empty()) {
                    continue;
                }
                scene.nodes[n].world = scene.parent_world(n) * scene.nodes[n].local();
                stack.extend(scene.nodes[n].children.iter().copied());
            }
        }
    }
}

fn vec3(v: &Value, default: Vec3) -> Vec3 {
    f32_array::<3>(v).map_or(default, Vec3::from)
}

/// `VRMSpringBoneLoaderPlugin`. World matrices must be current.
#[must_use]
#[allow(clippy::too_many_lines)] // mirrors the upstream plugin (v1 and v0 importers)
pub fn load(json: &Value, scene: &mut Scene) -> Option<SpringBoneManager> {
    let used = |name: &str| json["extensionsUsed"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(name)));
    let node_count = json["nodes"].as_array().map_or(0, Vec::len);
    let mut m = SpringBoneManager::default();
    let ext = &json["extensions"]["VRMC_springBone"];
    if used("VRMC_springBone") && ext.is_object() {
        if !matches!(ext["specVersion"].as_str(), Some("1.0" | "1.0-beta")) {
            log::warn!("VRMSpringBoneLoaderPlugin: unknown VRMC_springBone specVersion");
            return None;
        }
        let mut collider_index = Vec::new();
        for c in ext["colliders"].as_array().into_iter().flatten() {
            let Some(node) = index(&c["node"]).filter(|n| *n < node_count) else {
                collider_index.push(None);
                continue;
            };
            let mut shape = None;
            let ex = &c["extensions"]["VRMC_springBone_extended_collider"];
            if ex.is_object() && ex["specVersion"].as_str() == Some("1.0") {
                let s = &ex["shape"];
                shape = if s["sphere"].is_object() {
                    Some(ColliderShape::Sphere {
                        offset: vec3(&s["sphere"]["offset"], Vec3::ZERO),
                        radius: f32_or(&s["sphere"]["radius"], 0.0),
                        inside: s["sphere"]["inside"].as_bool().unwrap_or(false),
                    })
                } else if s["capsule"].is_object() {
                    Some(ColliderShape::Capsule {
                        offset: vec3(&s["capsule"]["offset"], Vec3::ZERO),
                        tail: vec3(&s["capsule"]["tail"], Vec3::ZERO),
                        radius: f32_or(&s["capsule"]["radius"], 0.0),
                        inside: s["capsule"]["inside"].as_bool().unwrap_or(false),
                    })
                } else if s["plane"].is_object() {
                    Some(ColliderShape::Plane {
                        offset: vec3(&s["plane"]["offset"], Vec3::ZERO),
                        normal: vec3(&s["plane"]["normal"], Vec3::Z),
                    })
                } else {
                    None
                };
            }
            let s = &c["shape"];
            if shape.is_none() {
                shape = if s["sphere"].is_object() {
                    Some(ColliderShape::Sphere {
                        offset: vec3(&s["sphere"]["offset"], Vec3::ZERO),
                        radius: f32_or(&s["sphere"]["radius"], 0.0),
                        inside: false,
                    })
                } else if s["capsule"].is_object() {
                    Some(ColliderShape::Capsule {
                        offset: vec3(&s["capsule"]["offset"], Vec3::ZERO),
                        tail: vec3(&s["capsule"]["tail"], Vec3::ZERO),
                        radius: f32_or(&s["capsule"]["radius"], 0.0),
                        inside: false,
                    })
                } else {
                    None
                };
            }
            if let Some(shape) = shape {
                m.colliders.push(Collider { node, shape });
                collider_index.push(Some(m.colliders.len() - 1));
            } else {
                log::warn!("VRMSpringBoneLoaderPlugin: a collider has no valid shape");
                collider_index.push(None);
            }
        }
        for g in ext["colliderGroups"].as_array().into_iter().flatten() {
            let colliders = g["colliders"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(index)
                .filter_map(|i| collider_index.get(i).copied().flatten())
                .collect();
            m.collider_groups.push(ColliderGroup { name: g["name"].as_str().map(str::to_owned), colliders });
        }
        for spring in ext["springs"].as_array().into_iter().flatten() {
            let groups: Vec<usize> = spring["colliderGroups"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(index)
                .filter(|g| *g < m.collider_groups.len())
                .collect();
            let center = index(&spring["center"]).filter(|n| *n < node_count);
            let joints: Vec<&Value> = spring["joints"].as_array().into_iter().flatten().collect();
            for pair in joints.windows(2) {
                let (prev, cur) = (pair[0], pair[1]);
                let (Some(bone), Some(child)) =
                    (index(&prev["node"]).filter(|n| *n < node_count), index(&cur["node"]).filter(|n| *n < node_count))
                else {
                    continue;
                };
                let d = JointSettings::default();
                let settings = JointSettings {
                    hit_radius: f32_or(&prev["hitRadius"], d.hit_radius),
                    stiffness: f32_or(&prev["stiffness"], d.stiffness),
                    gravity_power: f32_or(&prev["gravityPower"], d.gravity_power),
                    gravity_dir: vec3(&prev["gravityDir"], d.gravity_dir),
                    drag_force: f32_or(&prev["dragForce"], d.drag_force),
                };
                let mut joint = Joint::new(bone, Some(child), settings, groups.clone());
                joint.center = center;
                joint.limit = parse_limit(&prev["extensions"]["VRMC_springBone_limit"]);
                m.add_joint(joint);
            }
        }
        m.set_init_state(scene);
        return Some(m);
    }

    let sa = &json["extensions"]["VRM"]["secondaryAnimation"];
    if !used("VRM") || !sa["boneGroups"].is_array() {
        return None;
    }
    for g in sa["colliderGroups"].as_array().into_iter().flatten() {
        let Some(node) = index(&g["node"]).filter(|n| *n < node_count) else {
            m.collider_groups.push(ColliderGroup::default());
            continue;
        };
        let mut group = ColliderGroup::default();
        for c in g["colliders"].as_array().into_iter().flatten() {
            let o = &c["offset"];
            // z is opposite in VRM 0.0.
            let offset = Vec3::new(f32_or(&o["x"], 0.0), f32_or(&o["y"], 0.0), -f32_or(&o["z"], 0.0));
            m.colliders.push(Collider { node, shape: ColliderShape::Sphere { offset, radius: f32_or(&c["radius"], 0.0), inside: false } });
            group.colliders.push(m.colliders.len() - 1);
        }
        m.collider_groups.push(group);
    }
    for bg in sa["boneGroups"].as_array().into_iter().flatten() {
        let g = &bg["gravityDir"];
        let gravity_dir =
            if g.is_object() { Vec3::new(f32_or(&g["x"], 0.0), f32_or(&g["y"], 0.0), f32_or(&g["z"], 0.0)) } else { Vec3::NEG_Y };
        let d = JointSettings::default();
        let settings = JointSettings {
            hit_radius: f32_or(&bg["hitRadius"], d.hit_radius),
            drag_force: f32_or(&bg["dragForce"], d.drag_force),
            gravity_power: f32_or(&bg["gravityPower"], d.gravity_power),
            stiffness: f32_or(&bg["stiffiness"], d.stiffness),
            gravity_dir,
        };
        let center = index(&bg["center"]).filter(|n| *n < node_count);
        let groups: Vec<usize> =
            bg["colliderGroups"].as_array().into_iter().flatten().filter_map(index).filter(|g| *g < m.collider_groups.len()).collect();
        for root in bg["bones"].as_array().into_iter().flatten().filter_map(index).filter(|n| *n < node_count) {
            for node in scene.subtree(root) {
                let child = scene.nodes[node].children.first().copied();
                let mut joint = Joint::new(node, child, settings, groups.clone());
                joint.center = center;
                m.add_joint(joint);
            }
        }
    }
    scene.update_world();
    m.set_init_state(scene);
    Some(m)
}

fn parse_limit(v: &Value) -> Option<Limit> {
    if !v.is_object() || !matches!(v["specVersion"].as_str(), Some("1.0" | "1.0-draft")) {
        return None;
    }
    let l = &v["limit"];
    let rot = |x: &Value| f32_array::<4>(&x["rotation"]).map_or(Quat::IDENTITY, |[a, b, c, d]| Quat::from_xyzw(a, b, c, d));
    if l["cone"].is_object() {
        Some(Limit::new(LimitKind::Cone { angle: f32_or(&l["cone"]["angle"], std::f32::consts::PI) }, rot(&l["cone"])))
    } else if l["hinge"].is_object() {
        Some(Limit::new(LimitKind::Hinge { angle: f32_or(&l["hinge"]["angle"], std::f32::consts::PI) }, rot(&l["hinge"])))
    } else if l["spherical"].is_object() {
        let s = &l["spherical"];
        Some(Limit::new(
            LimitKind::Spherical { pitch: f32_or(&s["pitch"], std::f32::consts::PI), yaw: f32_or(&s["yaw"], std::f32::consts::FRAC_PI_2) },
            rot(s),
        ))
    } else {
        log::warn!("VRMSpringBoneLoaderPlugin: unknown limit type");
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Node;

    /// A 2-joint chain pointing +X with gravity: the tail falls towards -Y over time, keeps
    /// its length, and a sphere collider below stops it.
    #[test]
    fn chain_falls_with_gravity_and_collides() {
        let mut scene = Scene::default();
        let root = scene.add(Node::new("root"), None);
        let mut b = Node::new("bone");
        b.translation = Vec3::ZERO;
        let bone = scene.add(b, Some(root));
        let mut t = Node::new("tail");
        t.translation = Vec3::new(1.0, 0.0, 0.0);
        let tail = scene.add(t, Some(bone));
        scene.update_world();
        let mut m = SpringBoneManager::default();
        let settings = JointSettings { stiffness: 0.0, gravity_power: 1.0, drag_force: 0.5, ..JointSettings::default() };
        m.add_joint(Joint::new(bone, Some(tail), settings, vec![]));
        m.set_init_state(&mut scene);
        for _ in 0..200 {
            m.update(1.0 / 60.0, &mut scene);
        }
        let p = scene.nodes[tail].world.w_axis.truncate();
        // three-vrm does not refresh the child's world matrix after rotating the bone
        // (it is a joint); recompute it here.
        let p2 = scene.nodes[bone].world.transform_point3(scene.nodes[tail].translation);
        assert!((p2.length() - 1.0).abs() < 1e-3, "length kept: {p2}");
        assert!(p2.y < -0.9, "fell: {p2} (stale child world {p})");

        // Now with a sphere blocking straight down.
        let mut scene2 = scene.clone();
        let col_node = scene2.add(Node::new("col"), Some(root));
        scene2.nodes[col_node].translation = Vec3::new(0.0, -1.0, 0.0);
        scene2.update_world();
        let mut m2 = SpringBoneManager::default();
        m2.colliders.push(Collider { node: col_node, shape: ColliderShape::Sphere { offset: Vec3::ZERO, radius: 0.5, inside: false } });
        m2.collider_groups.push(ColliderGroup { name: None, colliders: vec![0] });
        scene2.nodes[bone].rotation = Quat::IDENTITY;
        scene2.update_world();
        m2.add_joint(Joint::new(bone, Some(tail), settings, vec![0]));
        m2.set_init_state(&mut scene2);
        for _ in 0..200 {
            m2.update(1.0 / 60.0, &mut scene2);
        }
        let p3 = scene2.nodes[bone].world.transform_point3(scene2.nodes[tail].translation);
        assert!(p3.distance(Vec3::new(0.0, -1.0, 0.0)) >= 0.5 - 1e-3, "outside the sphere: {p3}");
    }

    #[test]
    fn cone_limit_clamps_direction() {
        let mut l = Limit::new(LimitKind::Cone { angle: 0.5 }, Quat::IDENTITY);
        l.precalc(Quat::IDENTITY, Vec3::Y);
        let mut d = Vec3::X;
        l.apply(&mut d);
        assert!((d.y - 0.5f32.cos()).abs() < 1e-5 && (d.length() - 1.0).abs() < 1e-5);
    }
}
