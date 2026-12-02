//! The loaded character: a [`vrm::Vrm`], its animation mixer with the bundled clips, and
//! per-frame posing (clips, head turn toward the cursor, eye look-at, expressions).
//!
//! Models load on a background thread (parsing and decoding textures takes a while);
//! the main thread picks the result up with [`Loader::poll`].

use crate::assets::ANIMS;
use glam::{EulerRot, Quat, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use vrm::scene::NodeId;
use vrm::{Clip, HumanBone, MetaVersion, Mixer, Vrm, VrmAnimation};

/// Every bundled clip, parsed once.
pub fn bundled_animations() -> Vec<(&'static str, VrmAnimation)> {
    ANIMS
        .iter()
        .filter_map(|(key, file, bytes)| match vrm::load_vrma(bytes) {
            Ok(mut a) if !a.is_empty() => Some((*key, a.remove(0))),
            Ok(_) => None,
            Err(e) => {
                log::error!("clip {file}: {e:#}");
                None
            }
        })
        .collect()
}

/// Head turn toward the cursor (what `bevy_vrm1`'s `BodyTracking` did: head only, with
/// yaw/pitch limits and exponential smoothing).
const HEAD_YAW_MAX: f32 = 40.0;
const HEAD_PITCH_MAX: f32 = 26.0;
const HEAD_SMOOTHING: f32 = 6.0;

pub struct Character {
    pub vrm: Vrm,
    pub mixer: Mixer,
    clips: HashMap<&'static str, usize>,
    pub title: String,
    /// Model height in metres (bind-pose bounding box, from the feet).
    pub height: f32,
    /// Hips height above the root at rest, metres.
    pub hips_rest: f32,
    /// Rotation that makes the model face +Z (`VRMUtils.rotateVRM0`).
    base: Quat,
    head_yaw: f32,
    head_pitch: f32,
    /// Weight of the head turn (0..1).
    pub head_weight: f32,
    /// World point the eyes and head look at.
    pub gaze: Option<Vec3>,
}

impl Character {
    fn new(mut vrm: Vrm, anims: &[(&'static str, VrmAnimation)], title: String) -> Self {
        let base = if vrm.meta_version == MetaVersion::V0 { Quat::from_rotation_y(std::f32::consts::PI) } else { Quat::IDENTITY };
        let root = vrm.root();
        vrm.model.scene.nodes[root].rotation = base;
        vrm.model.scene.update_world();
        let mut clips = HashMap::new();
        let mut mixer = Mixer::default();
        for (key, a) in anims {
            clips.insert(*key, mixer.clips.len());
            mixer.clips.push(Clip::new(a, &vrm));
        }
        let (height, hips_rest) = measure(&vrm);
        Self { vrm, mixer, clips, title, height, hips_rest, base, head_yaw: 0.0, head_pitch: 0.0, head_weight: 0.0, gaze: None }
    }

    #[must_use]
    pub fn has(&self, clip: &str) -> bool {
        self.clips.contains_key(clip)
    }

    #[must_use]
    pub fn duration(&self, clip: &str) -> Option<f32> {
        self.clips.get(clip).map(|&i| self.mixer.clips[i].duration)
    }

    /// Cross-fade to a clip.
    pub fn play(&mut self, clip: &str, once: bool, fade: f32) -> bool {
        let Some(&i) = self.clips.get(clip) else { return false };
        self.mixer.play(i, !once, fade);
        true
    }

    /// Play the current clip backwards from where it is at `speed` (standing up = the
    /// sit clip reversed, as the Electron build did with a negative `timeScale`).
    pub fn reverse_current(&mut self, speed: f32) {
        if let Some(a) = self.mixer.actions.last_mut() {
            a.speed = -speed;
        }
    }

    #[must_use]
    pub fn root(&self) -> NodeId {
        self.vrm.root()
    }

    /// Place the character: `pos` in metres, facing yaw and tilt (radians).
    pub fn set_transform(&mut self, pos: Vec3, rotation: Quat) {
        let root = self.root();
        let n = &mut self.vrm.model.scene.nodes[root];
        n.translation = pos;
        n.rotation = rotation * self.base;
    }

    #[must_use]
    pub fn raw_bone(&self, b: HumanBone) -> Option<NodeId> {
        self.vrm.humanoid.raw_node(b)
    }

    /// World position of a raw humanoid bone (as of the last world update).
    #[must_use]
    pub fn bone_world(&self, b: HumanBone) -> Option<Vec3> {
        self.raw_bone(b).map(|n| self.vrm.model.scene.world_position(n))
    }

    /// Set an expression by name, matching case-insensitively (some 0.x models name
    /// their custom groups "Surprised").
    pub fn set_expression(&mut self, name: &str, weight: f32) {
        let Some(em) = self.vrm.expressions.as_mut() else { return };
        if em.get(name).is_some() {
            em.set_value(name, weight);
        } else if let Some(n) = em.expressions.iter().find(|e| e.name.eq_ignore_ascii_case(name)).map(|e| e.name.clone()) {
            em.set_value(&n, weight);
        }
    }

    /// Run animation and physics for one frame. `after_humanoid` may override raw bones
    /// (ragdoll) after the animation and before constraints, look-at and spring bones.
    pub fn update(&mut self, dt: f32, after_humanoid: impl FnOnce(&mut vrm::scene::Scene)) {
        self.mixer.advance(dt);
        self.mixer.apply(&mut self.vrm);
        self.turn_head(dt);
        if let Some(la) = self.vrm.look_at.as_mut() {
            la.target = self.gaze;
        }
        self.vrm.humanoid.auto_update_human_bones = true;
        self.vrm.humanoid.update(&mut self.vrm.model.scene);
        after_humanoid(&mut self.vrm.model.scene);
        self.vrm.humanoid.auto_update_human_bones = false;
        self.vrm.update(dt);
        self.vrm.model.scene.update_world();
    }

    /// Turn the normalized head toward `gaze`, on top of the animation.
    fn turn_head(&mut self, dt: f32) {
        let h = &self.vrm.humanoid;
        let (Some(head), Some(gaze)) = (h.normalized_node(HumanBone::Head), self.gaze) else { return };
        let scene = &mut self.vrm.model.scene;
        scene.update_world_matrix(head, true, false);
        let root_rot = scene.world_rotation(self.vrm.model.root);
        // Character space: the root rotation without the 0.x base turn, facing +Z.
        let facing = root_rot * self.base.inverse();
        let to = facing.inverse() * (gaze - scene.world_position(head));
        let yaw = to.x.atan2(to.z).to_degrees().clamp(-HEAD_YAW_MAX, HEAD_YAW_MAX);
        let pitch = (-to.y).atan2(to.x.hypot(to.z)).to_degrees().clamp(-HEAD_PITCH_MAX, HEAD_PITCH_MAX);
        let k = 1.0 - (-HEAD_SMOOTHING * dt).exp();
        self.head_yaw += (yaw * self.head_weight - self.head_yaw) * k;
        self.head_pitch += (pitch * self.head_weight - self.head_pitch) * k;
        let q_char = Quat::from_euler(EulerRot::YXZ, self.head_yaw.to_radians(), self.head_pitch.to_radians(), 0.0);
        let q_root = self.base.inverse() * q_char * self.base;
        let parent_root = scene.nodes[head].parent.map_or(Quat::IDENTITY, |p| root_rot.inverse() * scene.world_rotation(p));
        let local = scene.nodes[head].rotation;
        scene.nodes[head].rotation = (parent_root.inverse() * q_root * parent_root * local).normalize();
    }

    /// Drop CPU copies of textures and geometry once they are on the GPU.
    pub fn release_cpu_data(&mut self) {
        self.vrm.model.release_images();
        self.vrm.model.release_meshes();
    }
}

/// Bind-pose height (like three's `Box3.setFromObject`, from the feet or the root) and
/// hips height above the root.
fn measure(vrm: &Vrm) -> (f32, f32) {
    let m = &vrm.model;
    let root_y = m.scene.world_position(m.root).y;
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for d in &m.draws {
        let w = m.scene.nodes[d.node].world;
        for p in &m.meshes[d.mesh].primitives[d.primitive].positions {
            let y = w.transform_point3(Vec3::from(*p)).y - root_y;
            lo = lo.min(y);
            hi = hi.max(y);
        }
    }
    let height = if hi < lo { 1.5 } else { (hi - lo.min(0.0)).max(0.5) };
    let hips = vrm.humanoid.raw_node(HumanBone::Hips).map_or(0.9, |n| m.scene.world_position(n).y - root_y);
    (height, hips)
}

/// Loads models off the main thread.
#[derive(Default)]
pub struct Loader {
    pending: Option<(PathBuf, Receiver<anyhow::Result<Character>>)>,
}

impl Loader {
    pub fn start(&mut self, path: &Path, anims: std::sync::Arc<Vec<(&'static str, VrmAnimation)>>) {
        let (tx, rx) = channel();
        let p = path.to_path_buf();
        std::thread::spawn(move || {
            let r = (|| {
                let bytes = std::fs::read(&p)?;
                let t = std::time::Instant::now();
                let vrm = Vrm::load(&bytes)?;
                let title = vrm
                    .meta
                    .as_ref()
                    .map(|m| m.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned()));
                log::info!(
                    "model {} ({title}), VRM {} parsed in {:.0} ms",
                    p.display(),
                    if vrm.meta_version == MetaVersion::V0 { "0.x" } else { "1.0" },
                    t.elapsed().as_secs_f64() * 1e3
                );
                Ok(Character::new(vrm, &anims, title))
            })();
            let _ = tx.send(r);
        });
        self.pending = Some((path.to_path_buf(), rx));
    }

    #[must_use]
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// A finished load, if any: (path, result).
    pub fn poll(&mut self) -> Option<(PathBuf, anyhow::Result<Character>)> {
        let (_, rx) = self.pending.as_ref()?;
        let r = rx.try_recv().ok()?;
        let (path, _) = self.pending.take()?;
        Some((path, r))
    }
}
