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
use vrm::scene::{NodeId, Scene};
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
    skirt: Option<Skirt>,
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
        let skirt = Skirt::new(&vrm);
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
            skirt,
        }
    }

    #[must_use]
    pub fn has(&self, clip: &str) -> bool {
        self.clips.contains_key(clip)
    }

    /// Cross-fade to one of the clips named `clip` (picked at random); returns its duration.
    pub fn play(&mut self, clip: &str, once: bool, fade: f32) -> Option<f32> {
        let i = crate::mascot::pick(self.clips.get(clip)?.as_slice());
        self.mixer.play(i, !once, fade);
        Some(self.mixer.clips[i].duration)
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
    pub fn update(&mut self, dt: f32, after_humanoid: impl FnOnce(&mut Scene)) {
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
        let scene = &mut self.vrm.model.scene;
        scene.update_world();
        if let Some(skirt) = &self.skirt {
            skirt.update(scene);
        }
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

    /// Raw upper arm, lower arm and hand of one side, for [`reach`].
    #[must_use]
    pub fn arm_chain(&self, left: bool) -> Option<[NodeId; 3]> {
        let b = if left {
            [HumanBone::LeftUpperArm, HumanBone::LeftLowerArm, HumanBone::LeftHand]
        } else {
            [HumanBone::RightUpperArm, HumanBone::RightLowerArm, HumanBone::RightHand]
        };
        Some([self.raw_bone(b[0])?, self.raw_bone(b[1])?, self.raw_bone(b[2])?])
    }

    /// Drop CPU copies of textures and geometry once they are on the GPU.
    pub fn release_cpu_data(&mut self) {
        self.vrm.model.release_images();
        self.vrm.model.release_meshes();
    }
}

/// Miku's skirt has radial bone chains under the waist. The VRM export has no
/// cloth simulation for them, so lift each panel over the thighs as they bend.
struct Skirt {
    root: NodeId,
    legs: [[NodeId; 2]; 2],
    panels: Vec<(NodeId, Quat, Vec3)>,
}

impl Skirt {
    fn new(vrm: &Vrm) -> Option<Self> {
        use HumanBone::{LeftLowerLeg, LeftUpperLeg, RightLowerLeg, RightUpperLeg};
        let scene = &vrm.model.scene;
        let root = scene.nodes.iter().position(|node| node.name == "Skirt_Root")?;
        let bone = |b| vrm.humanoid.raw_node(b);
        let legs = [[bone(LeftUpperLeg)?, bone(LeftLowerLeg)?], [bone(RightUpperLeg)?, bone(RightLowerLeg)?]];
        let panels: Vec<_> = scene.nodes[root]
            .children
            .iter()
            .filter_map(|&id| {
                let node = &scene.nodes[id];
                let radial = Vec3::new(node.translation.x, 0.0, node.translation.z).try_normalize()?;
                node.name.starts_with("Acs_Skirt_").then_some((id, node.rotation, radial))
            })
            .collect();
        if panels.is_empty()
            || vrm.spring_bones.as_ref().is_some_and(|springs| {
                let skirt_nodes = scene.subtree(root);
                springs.joints.iter().any(|joint| skirt_nodes.contains(&joint.bone))
            })
        {
            return None;
        }
        Some(Self { root, legs, panels })
    }

    fn update(&self, scene: &mut Scene) {
        let to_skirt = scene.nodes[self.root].world.inverse();
        let legs = self.legs.map(|[thigh, knee]| {
            let thigh = to_skirt.transform_point3(scene.world_position(thigh));
            let knee = to_skirt.transform_point3(scene.world_position(knee));
            let upper_leg = knee - thigh;
            let bend = upper_leg.x.hypot(upper_leg.z).atan2(-upper_leg.y);
            // The waistband starts above the hips, so keep some downward drape
            // even when the thighs are horizontal.
            let lift = (bend - 32.0_f32.to_radians()).clamp(0.0, 70.0_f32.to_radians());
            let under_hem = thigh.lerp(knee, 0.45);
            let direction = Vec3::new(under_hem.x, 0.0, under_hem.z).normalize_or_zero();
            (direction, lift)
        });
        for &(id, rest, radial) in &self.panels {
            let lift = legs.iter().fold(0.0_f32, |lift, &(direction, angle)| {
                let t = (radial.dot(direction) / 0.75).clamp(0.0, 1.0);
                lift.max(angle * t * t * (3.0 - 2.0 * t))
            });
            scene.nodes[id].rotation = Quat::from_axis_angle(radial.cross(Vec3::Y), lift) * rest;
        }
        scene.update_world_matrix(self.root, false, true);
    }
}

/// Two-bone IK: swing the arm `[upper, lower, hand]` so the hand reaches `target` (world),
/// blended over the animated pose by `weight` (Desktop Mate's `ArmIK` hand-follows-cursor).
///
/// The elbow keeps its current bend plane: first the elbow angle is set so the
/// shoulder–hand distance matches the target's (law of cosines), then the whole arm is
/// turned at the shoulder to point the hand at the target.
pub fn reach(scene: &mut Scene, [a, b, c]: [NodeId; 3], target: Vec3, weight: f32) {
    if weight <= 1e-3 {
        return;
    }
    scene.update_world_matrix(a, true, true);
    let (pa, pb, pc) = (scene.world_position(a), scene.world_position(b), scene.world_position(c));
    let (lab, lcb) = ((pb - pa).length(), (pc - pb).length());
    if lab < 1e-4 || lcb < 1e-4 {
        return;
    }
    let (la0, lb0) = (scene.nodes[a].rotation, scene.nodes[b].rotation);
    let lat = (target - pa).length().clamp(0.01, (lab + lcb) * 0.999);
    let angle = |u: Vec3, v: Vec3| u.normalize_or_zero().dot(v.normalize_or_zero()).clamp(-1.0, 1.0).acos();
    let (ac, ab) = (pc - pa, pb - pa);
    let mut axis = ac.cross(ab);
    if axis.length_squared() < 1e-10 {
        axis = ac.any_orthonormal_vector(); // straight arm: any bend plane
    }
    let axis = axis.normalize();
    let shoulder_now = angle(ac, ab);
    let elbow_now = angle(pa - pb, pc - pb);
    let shoulder_want = ((lcb * lcb - lab * lab - lat * lat) / (-2.0 * lab * lat)).clamp(-1.0, 1.0).acos();
    let elbow_want = ((lat * lat - lab * lab - lcb * lcb) / (-2.0 * lab * lcb)).clamp(-1.0, 1.0).acos();
    let r0 = Quat::from_axis_angle(axis, shoulder_want - shoulder_now);
    let r1 = Quat::from_axis_angle(axis, elbow_want - elbow_now);
    // Bend (both rotations share the axis, so their order does not matter).
    let (qa, qb) = (scene.world_rotation(a), scene.world_rotation(b));
    scene.nodes[a].rotation = (scene.parent_world_rotation(a).inverse() * r0 * qa).normalize();
    scene.update_world_matrix(a, false, true);
    scene.nodes[b].rotation = (scene.parent_world_rotation(b).inverse() * r0 * r1 * qb).normalize();
    scene.update_world_matrix(b, false, true);
    // Aim.
    let (from, to) = ((scene.world_position(c) - pa).normalize_or_zero(), (target - pa).normalize_or_zero());
    if from != Vec3::ZERO && to != Vec3::ZERO {
        let qa = scene.world_rotation(a);
        scene.nodes[a].rotation = (scene.parent_world_rotation(a).inverse() * Quat::from_rotation_arc(from, to) * qa).normalize();
    }
    // Blend over the animated pose.
    let w = weight.min(1.0);
    scene.nodes[a].rotation = la0.slerp(scene.nodes[a].rotation, w);
    scene.nodes[b].rotation = lb0.slerp(scene.nodes[b].rotation, w);
    scene.update_world_matrix(a, false, true);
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
    use glam::{Quat, Vec3};
    use vrm::scene::{Node, Scene};

    #[test]
    fn skirt_follows_bent_thighs_and_returns_to_rest() {
        let mut scene = Scene::default();
        let hips = scene.add(Node::new("hips"), None);
        scene.nodes[hips].rotation = Quat::from_rotation_y(1.0);
        let root = scene.add(Node::new("skirt"), Some(hips));
        let front = scene.add(Node::new("front panel"), Some(root));
        let back = scene.add(Node::new("back panel"), Some(root));
        scene.nodes[front].translation = 0.1 * Vec3::Z;
        scene.nodes[back].translation = -0.1 * Vec3::Z;
        let rest = Quat::from_rotation_x(-0.2);
        scene.nodes[front].rotation = rest;
        let hem = scene.add(Node::new("front hem"), Some(front));
        scene.nodes[hem].translation = -0.18 * Vec3::Y;
        let legs = [-0.08, 0.08].map(|x| {
            let thigh = scene.add(Node::new("thigh"), Some(hips));
            scene.nodes[thigh].translation = Vec3::new(x, -0.1, 0.0);
            let knee = scene.add(Node::new("knee"), Some(thigh));
            scene.nodes[knee].translation = -0.36 * Vec3::Y;
            [thigh, knee]
        });
        let skirt = super::Skirt { root, legs, panels: vec![(front, rest, Vec3::Z), (back, Quat::IDENTITY, Vec3::NEG_Z)] };
        scene.update_world();
        let standing = scene.world_position(hem);

        for [thigh, _] in legs {
            scene.nodes[thigh].rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        }
        scene.update_world();
        skirt.update(&mut scene);
        assert!(scene.world_position(hem).y > standing.y + 0.08);
        assert!(scene.nodes[back].rotation.abs_diff_eq(Quat::IDENTITY, 1e-6));

        for [thigh, _] in legs {
            scene.nodes[thigh].rotation = Quat::IDENTITY;
        }
        scene.update_world();
        skirt.update(&mut scene);
        assert!(scene.world_position(hem).abs_diff_eq(standing, 1e-6));
    }

    #[test]
    fn two_bone_ik_reaches_the_target_and_blends() {
        // Shoulder at the origin, a slightly bent arm hanging down: 0.3 m upper arm, 0.3 m forearm.
        let build = || {
            let mut scene = Scene::default();
            let a = scene.add(Node::new("upper"), None);
            let mut lower = Node::new("lower");
            lower.translation = Vec3::new(0.0, -0.3, 0.0);
            let b = scene.add(lower, Some(a));
            let mut hand = Node::new("hand");
            hand.translation = Vec3::new(0.02, -0.3, 0.05);
            let c = scene.add(hand, Some(b));
            scene.update_world();
            (scene, [a, b, c])
        };
        let target = Vec3::new(0.25, -0.2, 0.3);
        let (mut scene, chain) = build();
        super::reach(&mut scene, chain, target, 1.0);
        scene.update_world();
        assert!(scene.world_position(chain[2]).distance(target) < 1e-3, "hand at {}", scene.world_position(chain[2]));
        // Out of reach: the arm points at it, fully stretched.
        let (mut scene, chain) = build();
        let far = Vec3::new(2.0, 0.0, 0.0);
        super::reach(&mut scene, chain, far, 1.0);
        scene.update_world();
        let hand = scene.world_position(chain[2]);
        assert!(hand.normalize().dot(far.normalize()) > 0.999 && hand.length() > 0.59, "hand at {hand}");
        // Zero weight leaves the animated pose alone.
        let (mut scene, chain) = build();
        let before = scene.world_position(chain[2]);
        super::reach(&mut scene, chain, target, 0.0);
        scene.update_world();
        assert!(scene.world_position(chain[2]).distance(before) < 1e-6);
    }

    #[test]
    fn texture_cap_follows_on_screen_size() {
        assert_eq!(super::texture_cap(380.0), 1024);
        assert_eq!(super::texture_cap(760.0), 2048); // Medium on a 2x display
        assert_eq!(super::texture_cap(100.0), 512);
        assert_eq!(super::texture_cap(5000.0), 2048);
    }
}
