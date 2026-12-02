//! Port of three-vrm-core `humanoid/`: bone names, the raw rig and the normalized rig.
//!
//! The normalized rig (`VRMHumanoidRig`) is a parallel set of nodes whose rest pose is
//! identity rotations in a T-pose aligned with the model, so animations can be applied
//! uniformly; [`Humanoid::update`] copies it back onto the raw bones.

use crate::scene::{Node, NodeId, Scene};
use anyhow::{Result, bail};
use glam::{Quat, Vec3};
use serde_json::Value;
use std::collections::BTreeMap;

macro_rules! bones {
    ($($variant:ident = $name:literal, parent: $parent:expr;)*) => {
        /// `VRMHumanBoneName`, in `VRMHumanBoneList` order (parents before children).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum HumanBone { $($variant),* }

        impl HumanBone {
            pub const ALL: &'static [HumanBone] = &[$(HumanBone::$variant),*];

            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $(HumanBone::$variant => $name),* }
            }

            /// `VRMHumanBoneParentMap`.
            #[must_use]
            pub fn parent(self) -> Option<HumanBone> {
                match self { $(HumanBone::$variant => $parent),* }
            }

            #[must_use]
            pub fn from_name(name: &str) -> Option<HumanBone> {
                match name { $($name => Some(HumanBone::$variant),)* _ => None }
            }
        }
    };
}

use HumanBone as B;

bones! {
    Hips = "hips", parent: None;
    Spine = "spine", parent: Some(B::Hips);
    Chest = "chest", parent: Some(B::Spine);
    UpperChest = "upperChest", parent: Some(B::Chest);
    Neck = "neck", parent: Some(B::UpperChest);
    Head = "head", parent: Some(B::Neck);
    LeftEye = "leftEye", parent: Some(B::Head);
    RightEye = "rightEye", parent: Some(B::Head);
    Jaw = "jaw", parent: Some(B::Head);
    LeftUpperLeg = "leftUpperLeg", parent: Some(B::Hips);
    LeftLowerLeg = "leftLowerLeg", parent: Some(B::LeftUpperLeg);
    LeftFoot = "leftFoot", parent: Some(B::LeftLowerLeg);
    LeftToes = "leftToes", parent: Some(B::LeftFoot);
    RightUpperLeg = "rightUpperLeg", parent: Some(B::Hips);
    RightLowerLeg = "rightLowerLeg", parent: Some(B::RightUpperLeg);
    RightFoot = "rightFoot", parent: Some(B::RightLowerLeg);
    RightToes = "rightToes", parent: Some(B::RightFoot);
    LeftShoulder = "leftShoulder", parent: Some(B::UpperChest);
    LeftUpperArm = "leftUpperArm", parent: Some(B::LeftShoulder);
    LeftLowerArm = "leftLowerArm", parent: Some(B::LeftUpperArm);
    LeftHand = "leftHand", parent: Some(B::LeftLowerArm);
    RightShoulder = "rightShoulder", parent: Some(B::UpperChest);
    RightUpperArm = "rightUpperArm", parent: Some(B::RightShoulder);
    RightLowerArm = "rightLowerArm", parent: Some(B::RightUpperArm);
    RightHand = "rightHand", parent: Some(B::RightLowerArm);
    LeftThumbMetacarpal = "leftThumbMetacarpal", parent: Some(B::LeftHand);
    LeftThumbProximal = "leftThumbProximal", parent: Some(B::LeftThumbMetacarpal);
    LeftThumbDistal = "leftThumbDistal", parent: Some(B::LeftThumbProximal);
    LeftIndexProximal = "leftIndexProximal", parent: Some(B::LeftHand);
    LeftIndexIntermediate = "leftIndexIntermediate", parent: Some(B::LeftIndexProximal);
    LeftIndexDistal = "leftIndexDistal", parent: Some(B::LeftIndexIntermediate);
    LeftMiddleProximal = "leftMiddleProximal", parent: Some(B::LeftHand);
    LeftMiddleIntermediate = "leftMiddleIntermediate", parent: Some(B::LeftMiddleProximal);
    LeftMiddleDistal = "leftMiddleDistal", parent: Some(B::LeftMiddleIntermediate);
    LeftRingProximal = "leftRingProximal", parent: Some(B::LeftHand);
    LeftRingIntermediate = "leftRingIntermediate", parent: Some(B::LeftRingProximal);
    LeftRingDistal = "leftRingDistal", parent: Some(B::LeftRingIntermediate);
    LeftLittleProximal = "leftLittleProximal", parent: Some(B::LeftHand);
    LeftLittleIntermediate = "leftLittleIntermediate", parent: Some(B::LeftLittleProximal);
    LeftLittleDistal = "leftLittleDistal", parent: Some(B::LeftLittleIntermediate);
    RightThumbMetacarpal = "rightThumbMetacarpal", parent: Some(B::RightHand);
    RightThumbProximal = "rightThumbProximal", parent: Some(B::RightThumbMetacarpal);
    RightThumbDistal = "rightThumbDistal", parent: Some(B::RightThumbProximal);
    RightIndexProximal = "rightIndexProximal", parent: Some(B::RightHand);
    RightIndexIntermediate = "rightIndexIntermediate", parent: Some(B::RightIndexProximal);
    RightIndexDistal = "rightIndexDistal", parent: Some(B::RightIndexIntermediate);
    RightMiddleProximal = "rightMiddleProximal", parent: Some(B::RightHand);
    RightMiddleIntermediate = "rightMiddleIntermediate", parent: Some(B::RightMiddleProximal);
    RightMiddleDistal = "rightMiddleDistal", parent: Some(B::RightMiddleIntermediate);
    RightRingProximal = "rightRingProximal", parent: Some(B::RightHand);
    RightRingIntermediate = "rightRingIntermediate", parent: Some(B::RightRingProximal);
    RightRingDistal = "rightRingDistal", parent: Some(B::RightRingIntermediate);
    RightLittleProximal = "rightLittleProximal", parent: Some(B::RightHand);
    RightLittleIntermediate = "rightLittleIntermediate", parent: Some(B::RightLittleProximal);
    RightLittleDistal = "rightLittleDistal", parent: Some(B::RightLittleIntermediate);
}

/// `VRMRequiredHumanBoneName`.
pub const REQUIRED: &[HumanBone] = &[
    B::Hips,
    B::Spine,
    B::Head,
    B::LeftUpperLeg,
    B::LeftLowerLeg,
    B::LeftFoot,
    B::RightUpperLeg,
    B::RightLowerLeg,
    B::RightFoot,
    B::LeftUpperArm,
    B::LeftLowerArm,
    B::LeftHand,
    B::RightUpperArm,
    B::RightLowerArm,
    B::RightHand,
];

/// One bone's local pose (`VRMPoseTransform`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoseTransform {
    pub position: Vec3,
    pub rotation: Quat,
}

pub type Pose = BTreeMap<HumanBone, PoseTransform>;

/// `VRMRig`: humanoid bone → node, with the rest pose captured at construction.
#[derive(Clone, Debug, Default)]
pub struct Rig {
    pub bones: BTreeMap<HumanBone, NodeId>,
    pub rest_pose: Pose,
}

impl Rig {
    #[must_use]
    pub fn new(scene: &Scene, bones: BTreeMap<HumanBone, NodeId>) -> Self {
        let mut rig = Self { bones, rest_pose: Pose::new() };
        rig.rest_pose = rig.absolute_pose(scene);
        rig
    }

    #[must_use]
    pub fn node(&self, bone: HumanBone) -> Option<NodeId> {
        self.bones.get(&bone).copied()
    }

    /// `getAbsolutePose`: local transforms as they are.
    #[must_use]
    pub fn absolute_pose(&self, scene: &Scene) -> Pose {
        self.bones
            .iter()
            .map(|(&b, &n)| (b, PoseTransform { position: scene.nodes[n].translation, rotation: scene.nodes[n].rotation }))
            .collect()
    }

    /// `getPose`: local transforms relative to the rest pose.
    #[must_use]
    pub fn pose(&self, scene: &Scene) -> Pose {
        self.bones
            .iter()
            .map(|(&b, &n)| {
                let rest = self.rest_pose.get(&b);
                let node = &scene.nodes[n];
                let position = node.translation - rest.map_or(Vec3::ZERO, |r| r.position);
                let rotation = node.rotation * rest.map_or(Quat::IDENTITY, |r| r.rotation.inverse());
                (b, PoseTransform { position, rotation })
            })
            .collect()
    }

    /// `setPose`: apply a pose relative to the rest pose.
    pub fn set_pose(&self, scene: &mut Scene, pose: &Pose) {
        for (b, state) in pose {
            let (Some(&n), Some(rest)) = (self.bones.get(b), self.rest_pose.get(b)) else { continue };
            scene.nodes[n].translation = state.position + rest.position;
            scene.nodes[n].rotation = state.rotation * rest.rotation;
        }
    }

    /// `resetPose`.
    pub fn reset_pose(&self, scene: &mut Scene) {
        for (b, rest) in &self.rest_pose {
            if let Some(&n) = self.bones.get(b) {
                scene.nodes[n].translation = rest.position;
                scene.nodes[n].rotation = rest.rotation;
            }
        }
    }
}

/// `VRMHumanoid` with its raw and normalized (`VRMHumanoidRig`) bones.
#[derive(Clone, Debug)]
pub struct Humanoid {
    pub auto_update_human_bones: bool,
    pub raw: Rig,
    pub normalized: Rig,
    /// `normalizedHumanBonesRoot`.
    pub normalized_root: NodeId,
    parent_world_rotations: BTreeMap<HumanBone, Quat>,
    bone_rotations: BTreeMap<HumanBone, Quat>,
}

impl Humanoid {
    /// Build the humanoid; the normalized rig is added under `scene_root`
    /// (`gltf.scene.add(humanoid.normalizedHumanBonesRoot)`). World matrices must be current.
    pub fn new(scene: &mut Scene, scene_root: NodeId, bones: BTreeMap<HumanBone, NodeId>) -> Result<Self> {
        let missing: Vec<&str> = REQUIRED.iter().filter(|b| !bones.contains_key(b)).map(|b| b.name()).collect();
        if !missing.is_empty() {
            bail!("VRMHumanoidLoaderPlugin: These humanoid bones are required but not exist: {}", missing.join(", "));
        }
        let raw = Rig::new(scene, bones);

        // VRMHumanoidRig._setupTransforms
        let mut world_positions = BTreeMap::new();
        let mut parent_world_rotations = BTreeMap::new();
        let mut bone_rotations = BTreeMap::new();
        for &b in HumanBone::ALL {
            if let Some(n) = raw.node(b) {
                scene.update_world_matrix(n, true, false);
                world_positions.insert(b, scene.world_position(n));
                bone_rotations.insert(b, scene.nodes[n].rotation);
                parent_world_rotations.insert(b, scene.parent_world_rotation(n));
            }
        }
        let root = scene.add(Node::new("VRMHumanoidRig"), Some(scene_root));
        let mut rig_bones = BTreeMap::new();
        for &b in HumanBone::ALL {
            let Some(n) = raw.node(b) else { continue };
            let mut parent_bone = b.parent();
            let mut parent_pos = None;
            while let Some(p) = parent_bone {
                if let Some(pos) = world_positions.get(&p) {
                    parent_pos = Some(*pos);
                    break;
                }
                parent_bone = p.parent();
            }
            let parent_node = parent_bone.and_then(|p| rig_bones.get(&p).copied()).unwrap_or(root);
            let mut node = Node::new(format!("Normalized_{}", scene.nodes[n].name));
            node.translation = world_positions[&b] - parent_pos.unwrap_or(Vec3::ZERO);
            let id = scene.add(node, Some(parent_node));
            rig_bones.insert(b, id);
        }
        scene.update_world_matrix(root, true, true);
        let normalized = Rig::new(scene, rig_bones);
        Ok(Self { auto_update_human_bones: true, raw, normalized, normalized_root: root, parent_world_rotations, bone_rotations })
    }

    #[must_use]
    pub fn raw_node(&self, bone: HumanBone) -> Option<NodeId> {
        self.raw.node(bone)
    }

    #[must_use]
    pub fn normalized_node(&self, bone: HumanBone) -> Option<NodeId> {
        self.normalized.node(bone)
    }

    /// `VRMHumanoid.update` → `VRMHumanoidRig.update`: copy the normalized pose onto the raw bones.
    pub fn update(&self, scene: &mut Scene) {
        if !self.auto_update_human_bones {
            return;
        }
        for &b in HumanBone::ALL {
            let Some(raw) = self.raw.node(b) else { continue };
            let rig = self.normalized.node(b).expect("normalized bone exists for every raw bone");
            let pw = self.parent_world_rotations[&b];
            scene.nodes[raw].rotation = pw.inverse() * scene.nodes[rig].rotation * pw * self.bone_rotations[&b];
            if b == B::Hips {
                scene.update_world_matrix(rig, true, false);
                let world_pos = scene.world_position(rig);
                if let Some(parent) = scene.nodes[raw].parent {
                    scene.update_world_matrix(parent, true, false);
                    scene.nodes[raw].translation = scene.nodes[parent].world.inverse().transform_point3(world_pos);
                }
            }
        }
    }
}

/// VRM 0.x / 1.0-beta thumb bone names → 1.0 names.
fn thumb(name: &str) -> &str {
    match name {
        "leftThumbProximal" => "leftThumbMetacarpal",
        "leftThumbIntermediate" => "leftThumbProximal",
        "rightThumbProximal" => "rightThumbMetacarpal",
        "rightThumbIntermediate" => "rightThumbProximal",
        other => other,
    }
}

/// `VRMHumanoidLoaderPlugin`: read the humanoid bone map from `VRMC_vrm` (1.0) or `VRM` (0.x).
#[must_use]
pub fn read_bones(json: &Value) -> Option<BTreeMap<HumanBone, NodeId>> {
    let node_count = json["nodes"].as_array().map_or(0, Vec::len);
    let mut out = BTreeMap::new();
    let v1 = &json["extensions"]["VRMC_vrm"];
    if crate::is_vrm1(json) {
        let bones = v1["humanoid"]["humanBones"].as_object()?;
        let previous_thumb_names = bones.contains_key("leftThumbIntermediate") || bones.contains_key("rightThumbIntermediate");
        for (name, def) in bones {
            let name = if previous_thumb_names { thumb(name) } else { name.as_str() };
            let (Some(bone), Some(node)) = (HumanBone::from_name(name), crate::gltf::index(&def["node"])) else { continue };
            if node < node_count {
                out.insert(bone, node);
            } else {
                log::warn!("humanoid bone {name} refers to missing node {node}");
            }
        }
        return Some(out);
    }
    let v0 = json["extensions"]["VRM"]["humanoid"]["humanBones"].as_array()?;
    for def in v0 {
        let (Some(name), Some(node)) = (def["bone"].as_str(), def["node"].as_i64()) else { continue };
        let Some(bone) = HumanBone::from_name(thumb(name)) else { continue };
        let Ok(node) = usize::try_from(node) else {
            log::warn!("humanoid bone {name} has a negative node index, ignoring");
            continue;
        };
        if node >= node_count || out.contains_key(&bone) {
            continue;
        }
        out.insert(bone, node);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_list_is_parent_first() {
        for (i, b) in HumanBone::ALL.iter().enumerate() {
            if let Some(p) = b.parent() {
                assert!(HumanBone::ALL.iter().position(|x| *x == p).unwrap() < i, "{b:?}");
            }
            assert_eq!(HumanBone::from_name(b.name()), Some(*b));
        }
        assert_eq!(HumanBone::ALL.len(), 55);
    }
}
