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

/// Head turn toward the cursor: head only, with yaw/pitch limits and exponential smoothing.
const HEAD_YAW_MAX: f32 = 40.0;
const HEAD_PITCH_MAX: f32 = 26.0;
const HEAD_SMOOTHING: f32 = 6.0;

pub struct Character {
    pub vrm: Vrm,
    pub mixer: Mixer,
    clips: HashMap<&'static str, Vec<usize>>,
    pub title: String,
    /// Model height in metres (bind-pose bounding box, from the feet).
    pub height: f32,
    /// Hips height above the root at rest, metres.
    pub hips_rest: f32,
    /// Rotation that makes the model face +Z (`VRMUtils.rotateVRM0`).
    base: Quat,
    head_yaw: f32,
    head_pitch: f32,
    /// Texture size cap this model was loaded with.
    pub texture_cap: u32,
    /// Weight of the head turn (0..1).
    pub head_weight: f32,
    /// World point the eyes and head look at.
    pub gaze: Option<Vec3>,
}

impl Character {
    fn new(mut vrm: Vrm, anims: &[(&'static str, VrmAnimation)], title: String, texture_cap: u32) -> Self {
        let base = if vrm.meta_version == MetaVersion::V0 { Quat::from_rotation_y(std::f32::consts::PI) } else { Quat::IDENTITY };
        let root = vrm.root();
        vrm.model.scene.nodes[root].rotation = base;
        vrm.model.scene.update_world();
        let mut clips = HashMap::new();
        let mut mixer = Mixer::default();
        for (key, a) in anims {
            clips.entry(*key).or_insert_with(Vec::new).push(mixer.clips.len());
            mixer.clips.push(Clip::new(a, &vrm));
        }
        let (height, hips_rest) = measure(&vrm);
        Self {
            vrm,
            mixer,
            clips,
            title,
            height,
            hips_rest,
            base,
            texture_cap,
            head_yaw: 0.0,
            head_pitch: 0.0,
            head_weight: 0.0,
            gaze: None,
        }
    }

    #[must_use]
    pub fn has(&self, clip: &str) -> bool {
        self.clips.contains_key(clip)
    }

    /// Duration of the most recently started clip.
    #[must_use]
    pub fn current_duration(&self) -> Option<f32> {
        self.mixer.actions.last().map(|a| self.mixer.clips[a.clip].duration)
    }

    /// Cross-fade to one of the clips named `clip` (picked at random); returns its duration.
    pub fn play(&mut self, clip: &str, once: bool, fade: f32) -> Option<f32> {
        let i = crate::mascot::pick(self.clips.get(clip)?.as_slice());
        self.mixer.play(i, !once, fade);
        Some(self.mixer.clips[i].duration)
    }

    /// Play the current clip backwards from where it is at `speed` (standing up = the
    /// sit clip reversed, as the Electron build did with a negative `timeScale`).
    pub fn reverse_current(&mut self, speed: f32) {
        if let Some(a) = self.mixer.current_mut() {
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

/// Rest-pose height from the feet (or the root) and hips height above the root.
///
/// Like three's `Box3.setFromObject`, skinned vertices are measured with the skeleton
/// applied (`SkinnedMesh.computeBoundingBox`): some exporters store the mesh in another
/// space (e.g. Z-up) and only the bones put it upright.
fn measure(vrm: &Vrm) -> (f32, f32) {
    let m = &vrm.model;
    let root_y = m.scene.world_position(m.root).y;
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for d in &m.draws {
        let p = &m.meshes[d.mesh].primitives[d.primitive];
        let skin = m.scene.nodes[d.node].skin.and_then(|s| m.skins.get(s)).filter(|_| p.joints.is_some() && p.weights.is_some());
        let palette: Option<Vec<glam::Mat4>> =
            skin.map(|s| s.joints.iter().zip(&s.inverse_bind_matrices).map(|(&j, ibm)| m.scene.nodes[j].world * *ibm * d.bind).collect());
        let node_world = m.scene.nodes[d.node].world;
        for (k, v) in p.positions.iter().enumerate() {
            let v = Vec3::from(*v);
            let w = match (&palette, &p.joints, &p.weights) {
                (Some(pal), Some(js), Some(ws)) => {
                    let (j, wt) = (js[k], ws[k]);
                    let mut acc = Vec3::ZERO;
                    for i in 0..4 {
                        if wt[i] > 0.0
                            && let Some(mat) = pal.get(usize::from(j[i]))
                        {
                            acc += mat.transform_point3(v) * wt[i];
                        }
                    }
                    acc
                }
                _ => node_world.transform_point3(v),
            };
            lo = lo.min(w.y - root_y);
            hi = hi.max(w.y - root_y);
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

/// Texture size cap for a character drawn `height_px` physical pixels tall: textures
/// are shown at a fraction of that (and without mipmaps, so larger ones only alias),
/// so keep about 2.5x her on-screen height, between 512 and 2048 px.
#[must_use]
pub fn texture_cap(height_px: f32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let want = (height_px * 2.5).max(1.0) as u32;
    want.next_power_of_two().clamp(512, 2048)
}

/// Shrink textures larger than `cap` (in place, keeping aspect ratio).
fn downscale_images(vrm: &mut Vrm, cap: u32) -> (usize, usize) {
    let (mut before, mut after) = (0usize, 0usize);
    for img in &mut vrm.model.images {
        before += img.rgba.len();
        let (w, h) = (img.width, img.height);
        if w.max(h) > cap && !img.rgba.is_empty() {
            let k = f64::from(cap) / f64::from(w.max(h));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (nw, nh) = (((f64::from(w) * k).round() as u32).max(1), ((f64::from(h) * k).round() as u32).max(1));
            if let Some(buf) = image::RgbaImage::from_raw(w, h, std::mem::take(&mut img.rgba)) {
                img.rgba = image::imageops::resize(&buf, nw, nh, image::imageops::FilterType::Triangle).into_raw();
                (img.width, img.height) = (nw, nh);
            }
        }
        after += img.rgba.len();
    }
    (before, after)
}

impl Loader {
    pub fn start(&mut self, path: &Path, anims: std::sync::Arc<Vec<(&'static str, VrmAnimation)>>, cap: u32) {
        let (tx, rx) = channel();
        let p = path.to_path_buf();
        std::thread::spawn(move || {
            let r = (|| {
                let bytes = std::fs::read(&p)?;
                let t = std::time::Instant::now();
                let mut vrm = Vrm::load(&bytes)?;
                drop(bytes);
                let (before, after) = downscale_images(&mut vrm, cap);
                let title = vrm
                    .meta
                    .as_ref()
                    .map(|m| m.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned()));
                log::info!(
                    "model {} ({title}), VRM {} loaded in {:.0} ms, textures {} -> {} MB (max {cap} px)",
                    p.display(),
                    if vrm.meta_version == MetaVersion::V0 { "0.x" } else { "1.0" },
                    t.elapsed().as_secs_f64() * 1e3,
                    before >> 20,
                    after >> 20
                );
                Ok(Character::new(vrm, &anims, title, cap))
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

#[cfg(test)]
mod tests {
    #[test]
    fn texture_cap_follows_on_screen_size() {
        assert_eq!(super::texture_cap(380.0), 1024);
        assert_eq!(super::texture_cap(760.0), 2048); // Medium on a 2x display
        assert_eq!(super::texture_cap(100.0), 512);
        assert_eq!(super::texture_cap(5000.0), 2048);
    }
}
