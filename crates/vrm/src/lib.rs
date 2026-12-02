//! A renderer-agnostic Rust port of [@pixiv/three-vrm] and [@pixiv/three-vrm-animation].
//!
//! three-vrm is a set of `GLTFLoader` plugins plus a `VRM` object updated every frame. This
//! crate keeps that structure without three.js: [`gltf`] reads the file, [`model`] builds
//! the scene the way `GLTFLoader` does (an arena [`scene::Scene`] instead of `Object3D`),
//! and each three-vrm package has a module:
//!
//! - `three-vrm-core`: [`humanoid`], [`expressions`], [`look_at`], [`FirstPerson`], [`Meta`]
//! - `three-vrm-materials-mtoon` / `-hdr-emissive-multiplier`: [`material`]
//! - `three-vrm-materials-v0compat`: [`v0compat`]
//! - `three-vrm-springbone`: [`spring_bone`]
//! - `three-vrm-node-constraint`: [`constraint`]
//! - `three-vrm-animation`: [`animation`]
//!
//! A renderer reads [`Vrm::model`] (draw items, materials, images, skins) after
//! [`Vrm::update`] each frame.
//!
//! [@pixiv/three-vrm]: https://github.com/pixiv/three-vrm
//! [@pixiv/three-vrm-animation]: https://github.com/pixiv/three-vrm/tree/dev/packages/three-vrm-animation

pub mod animation;
pub mod constraint;
pub mod expressions;
pub mod gltf;
pub mod humanoid;
pub mod look_at;
pub mod material;
pub mod model;
pub mod scene;
pub mod spring_bone;
pub mod v0compat;

use anyhow::{Context, Result, anyhow};
use glam::{Mat4, Quat};
use serde_json::Value;

pub use animation::{Clip, Mixer, VrmAnimation, load_vrma};
pub use humanoid::{HumanBone, Humanoid};
pub use model::Model;

/// Whether the document uses VRM 1.0 (`VRMC_vrm`).
#[must_use]
pub fn is_vrm1(json: &Value) -> bool {
    json["extensionsUsed"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some("VRMC_vrm")))
        && json["extensions"]["VRMC_vrm"].is_object()
        && matches!(json["extensions"]["VRMC_vrm"]["specVersion"].as_str(), Some("1.0" | "1.0-beta"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaVersion {
    V0,
    V1,
}

/// `VRMMeta` (the common fields of `VRM0Meta` and `VRM1Meta`; the rest is in `raw`).
#[derive(Clone, Debug)]
pub struct Meta {
    pub version: MetaVersion,
    pub name: String,
    pub authors: Vec<String>,
    pub model_version: Option<String>,
    pub raw: Value,
}

impl Meta {
    fn load(json: &Value) -> Option<Self> {
        if is_vrm1(json) {
            let m = &json["extensions"]["VRMC_vrm"]["meta"];
            if !m.is_object() {
                return None;
            }
            let lic = m["licenseUrl"].as_str().unwrap_or_default();
            if lic != "https://vrm.dev/licenses/1.0/" {
                // three-vrm throws here by default; a desktop mascot only displays the model.
                log::warn!("VRMMetaLoaderPlugin: The license url \"{lic}\" is not accepted by three-vrm's default options");
            }
            return Some(Self {
                version: MetaVersion::V1,
                name: m["name"].as_str().unwrap_or_default().to_owned(),
                authors: m["authors"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect(),
                model_version: m["version"].as_str().map(str::to_owned),
                raw: m.clone(),
            });
        }
        let m = &json["extensions"]["VRM"]["meta"];
        if !m.is_object() {
            return None;
        }
        Some(Self {
            version: MetaVersion::V0,
            name: m["title"].as_str().unwrap_or_default().to_owned(),
            authors: m["author"].as_str().map_or_else(Vec::new, |a| vec![a.to_owned()]),
            model_version: m["version"].as_str().map(str::to_owned),
            raw: m.clone(),
        })
    }
}

/// `VRMFirstPersonMeshAnnotationType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstPersonType {
    Auto,
    Both,
    ThirdPersonOnly,
    FirstPersonOnly,
}

/// `VRMFirstPerson`: per-node annotations. A third-person desktop renderer draws every
/// mesh except `FirstPersonOnly` ones.
#[derive(Clone, Debug, Default)]
pub struct FirstPerson {
    /// (glTF node, annotation) for every node that has a mesh.
    pub annotations: Vec<(usize, FirstPersonType)>,
}

impl FirstPerson {
    fn load(json: &Value, model: &Model) -> Option<Self> {
        let mesh_nodes = (0..json["nodes"].as_array().map_or(0, Vec::len)).filter(|&n| model.scene.nodes[n].mesh.is_some());
        if is_vrm1(json) {
            let fp = &json["extensions"]["VRMC_vrm"]["firstPerson"];
            let anns = fp["meshAnnotations"].as_array();
            let annotations = mesh_nodes
                .map(|n| {
                    let t = anns.and_then(|a| a.iter().find(|x| gltf::index(&x["node"]) == Some(n))).and_then(|a| a["type"].as_str());
                    let t = match t {
                        Some("firstPersonOnly") => FirstPersonType::FirstPersonOnly,
                        Some("thirdPersonOnly") => FirstPersonType::ThirdPersonOnly,
                        Some("both") => FirstPersonType::Both,
                        _ => FirstPersonType::Auto,
                    };
                    (n, t)
                })
                .collect();
            return Some(Self { annotations });
        }
        let fp = &json["extensions"]["VRM"]["firstPerson"];
        if !fp.is_object() {
            return None;
        }
        let anns = fp["meshAnnotations"].as_array();
        let annotations = mesh_nodes
            .map(|n| {
                let mesh = model.scene.nodes[n].mesh;
                let flag =
                    anns.and_then(|a| a.iter().find(|x| gltf::index(&x["mesh"]) == mesh)).and_then(|a| a["firstPersonFlag"].as_str());
                let t = match flag {
                    Some("FirstPersonOnly") => FirstPersonType::FirstPersonOnly,
                    Some("ThirdPersonOnly") => FirstPersonType::ThirdPersonOnly,
                    Some("Both") => FirstPersonType::Both,
                    _ => FirstPersonType::Auto,
                };
                (n, t)
            })
            .collect();
        Some(Self { annotations })
    }

    /// Whether a node is visible to a third-person camera.
    #[must_use]
    pub fn third_person_visible(&self, node: usize) -> bool {
        !self.annotations.iter().any(|&(n, t)| n == node && t == FirstPersonType::FirstPersonOnly)
    }
}

/// `VRM`: a loaded model and its runtime components.
pub struct Vrm {
    pub model: Model,
    pub meta_version: MetaVersion,
    pub meta: Option<Meta>,
    pub humanoid: Humanoid,
    pub expressions: Option<expressions::ExpressionManager>,
    pub look_at: Option<look_at::LookAt>,
    pub first_person: Option<FirstPerson>,
    pub spring_bones: Option<spring_bone::SpringBoneManager>,
    pub constraints: Option<constraint::ConstraintManager>,
}

impl Vrm {
    /// `GLTFLoader` + `VRMLoaderPlugin` (all sub-plugins) for a .vrm (0.x or 1.0) or .glb.
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let mut gltf = gltf::Gltf::from_slice(bytes).context("reading glTF")?;
        // VRMMaterialsV0CompatPlugin runs before materials are built.
        if !is_vrm1(&gltf.json) {
            v0compat::apply(&mut gltf.json);
        }
        let mut model = Model::load(&gltf, model::LoadOptions { meshes: true, animations: false })?;
        drop(gltf);
        let json = model.json.clone();
        let meta_version = if is_vrm1(&json) { MetaVersion::V1 } else { MetaVersion::V0 };
        let meta = Meta::load(&json);
        let bones = humanoid::read_bones(&json).ok_or_else(|| anyhow!("not a VRM: no humanoid"))?;
        model.scene.update_world();
        let humanoid = Humanoid::new(&mut model.scene, model.root, bones)?;
        let expressions = expressions::load(&json, &model);
        let look_at = look_at::load(&json, &model.scene, &humanoid);
        let first_person = FirstPerson::load(&json, &model);
        if let Some(fp) = &first_person {
            for d in &mut model.draws {
                d.visible = fp.third_person_visible(d.node);
            }
        }
        let spring_bones = spring_bone::load(&json, &mut model.scene);
        let constraints = constraint::load(&json, &model.scene)?;
        Ok(Self { model, meta_version, meta, humanoid, expressions, look_at, first_person, spring_bones, constraints })
    }

    /// `VRMUtils.rotateVRM0`: VRM 0.x models face -Z; turn them to face +Z like 1.0.
    pub fn rotate_vrm0(&mut self) {
        if self.meta_version == MetaVersion::V0 {
            // Like three-vrm, only the local rotation changes; world matrices follow on the
            // next update.
            self.model.scene.nodes[self.model.root].rotation = Quat::from_rotation_y(std::f32::consts::PI);
        }
    }

    /// The scene root (`vrm.scene`): move / scale the character through this node.
    #[must_use]
    pub fn root(&self) -> scene::NodeId {
        self.model.root
    }

    /// `VRM.update(delta)`.
    ///
    /// World matrices are refreshed exactly where three-vrm refreshes them (the humanoid
    /// rig, aim constraints and the spring-bone manager's ancestor pass), not globally:
    /// spring bones read their children's world matrices from the previous frame, as in
    /// three.js where they have `matrixAutoUpdate = false`. Call
    /// [`scene::Scene::update_world`] afterwards before rendering (three's
    /// `scene.updateMatrixWorld()` during `renderer.render`).
    pub fn update(&mut self, delta: f32) {
        let scene = &mut self.model.scene;
        self.humanoid.update(scene);
        if let Some(la) = &mut self.look_at {
            la.update(scene, &self.humanoid, self.expressions.as_mut());
        }
        if let Some(em) = &self.expressions {
            em.update(&mut self.model);
        }
        let scene = &mut self.model.scene;
        if let Some(Err(e)) = self.constraints.as_ref().map(|c| c.update(scene)) {
            log::warn!("{e:#}");
        }
        if let Some(sb) = &mut self.spring_bones {
            sb.update(delta, scene);
        }
        for m in &mut self.model.materials {
            m.update(delta);
        }
    }

    /// Skinning matrices for draw item `draw` (`bone.matrixWorld * boneInverse *
    /// bindMatrix`); a skinned vertex's world position is `Σ wᵢ · Mᵢ · p`.
    #[must_use]
    pub fn joint_matrices(&self, draw: usize) -> Vec<Mat4> {
        let m = &self.model;
        let d = &m.draws[draw];
        match m.scene.nodes[d.node].skin.and_then(|s| m.skins.get(s)) {
            Some(s) => s.joints.iter().zip(&s.inverse_bind_matrices).map(|(&j, ibm)| m.scene.nodes[j].world * *ibm * d.bind).collect(),
            None => vec![m.scene.nodes[d.node].world],
        }
    }
}
