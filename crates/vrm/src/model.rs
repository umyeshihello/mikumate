//! The glTF scene as three.js' `GLTFLoader` builds it: node hierarchy, meshes split into
//! primitives ("three.js Mesh objects", here [`DrawItem`]s), skins, materials and
//! animation tracks.

use crate::gltf::{Gltf, f32_array, index};
use crate::material::{Material, parse_material};
use crate::scene::{Node, NodeId, Scene};
use anyhow::{Context, Result, anyhow};
use glam::{Mat4, Quat, Vec3};
use serde_json::Value;

/// A decoded RGBA8 image.
#[derive(Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct MorphTarget {
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
}

#[derive(Clone, Default)]
pub struct Primitive {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Option<Vec<[f32; 2]>>,
    pub colors: Option<Vec<[f32; 4]>>,
    pub joints: Option<Vec<[u16; 4]>>,
    pub weights: Option<Vec<[f32; 4]>>,
    pub indices: Option<Vec<u32>>,
    pub targets: Vec<MorphTarget>,
    pub material: Option<usize>,
    /// Only triangle lists are drawn.
    pub triangles: bool,
}

fn gather<T: Copy>(v: &mut Vec<T>, keep: &[u32]) {
    *v = keep.iter().map(|&i| v[i as usize]).collect();
}

impl Primitive {
    /// `VRMUtils.removeUnnecessaryVertices`: keep only the vertices the indices use
    /// (converted models often give every primitive the whole shared vertex buffer).
    pub fn remove_unnecessary_vertices(&mut self) {
        let Some(indices) = self.indices.as_mut() else { return };
        let n = self.positions.len();
        let mut remap = vec![u32::MAX; n];
        let mut keep: Vec<u32> = Vec::new();
        for i in indices.iter_mut() {
            let Some(r) = remap.get_mut(*i as usize) else { return };
            if *r == u32::MAX {
                *r = u32::try_from(keep.len()).unwrap_or(u32::MAX);
                keep.push(*i);
            }
            *i = *r;
        }
        if keep.len() == n {
            return;
        }
        gather(&mut self.positions, &keep);
        gather(&mut self.normals, &keep);
        for v in [self.uvs.as_mut()].into_iter().flatten() {
            gather(v, &keep);
        }
        if let Some(v) = self.colors.as_mut() {
            gather(v, &keep);
        }
        if let Some(v) = self.joints.as_mut() {
            gather(v, &keep);
        }
        if let Some(v) = self.weights.as_mut() {
            gather(v, &keep);
        }
        for t in &mut self.targets {
            gather(&mut t.positions, &keep);
            if let Some(v) = t.normals.as_mut() {
                gather(v, &keep);
            }
        }
    }

    /// Drop vertex data once a renderer has uploaded it (keeps the draw structure).
    pub fn release(&mut self) {
        *self = Self { material: self.material, triangles: self.triangles, ..Self::default() };
    }

    #[must_use]
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// Triangle vertex indices (generated for non-indexed geometry).
    #[must_use]
    pub fn triangle_indices(&self) -> Vec<u32> {
        #[allow(clippy::cast_possible_truncation)]
        self.indices.clone().unwrap_or_else(|| (0..self.positions.len() as u32).collect())
    }
}

#[derive(Clone, Default)]
pub struct Mesh {
    pub name: String,
    pub primitives: Vec<Primitive>,
    pub weights: Vec<f32>,
}

#[derive(Clone, Default)]
pub struct Skin {
    pub joints: Vec<NodeId>,
    pub inverse_bind_matrices: Vec<Mat4>,
}

/// One drawable primitive at a node (a three.js `Mesh`/`SkinnedMesh`).
#[derive(Clone)]
pub struct DrawItem {
    pub node: NodeId,
    pub mesh: usize,
    pub primitive: usize,
    /// Material indices drawn in order: the surface, then the `MToon` outline if any.
    pub materials: Vec<usize>,
    /// `mesh.morphTargetInfluences`.
    pub morph_weights: Vec<f32>,
    /// `mesh.renderOrder`.
    pub render_order: i32,
    pub visible: bool,
    /// `SkinnedMesh.bindMatrix`: the node's world matrix at load time (three binds
    /// skinned meshes to it; `joint.world * inverseBind * bind` skins a vertex).
    pub bind: Mat4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    Linear,
    Step,
    CubicSpline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackPath {
    Translation,
    Rotation,
    Scale,
    Weights,
}

/// One glTF animation channel with its sampler data.
#[derive(Clone)]
pub struct Track {
    pub node: NodeId,
    pub path: TrackPath,
    pub interpolation: Interpolation,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
}

#[derive(Clone)]
pub struct Animation {
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<Track>,
}

/// What to load besides the node hierarchy.
#[derive(Clone, Copy)]
pub struct LoadOptions {
    pub meshes: bool,
    pub animations: bool,
}

pub struct Model {
    pub json: Value,
    pub scene: Scene,
    /// The group holding the glTF scene's root nodes (`gltf.scene`).
    pub root: NodeId,
    pub meshes: Vec<Mesh>,
    pub skins: Vec<Skin>,
    pub materials: Vec<Material>,
    pub images: Vec<Image>,
    pub draws: Vec<DrawItem>,
    pub animations: Vec<Animation>,
}

fn chunks<const N: usize>(flat: &[f32]) -> Vec<[f32; N]> {
    flat.as_chunks::<N>()
        .0
        .iter()
        .map(|c| {
            let mut a = [0.0; N];
            a.copy_from_slice(c);
            a
        })
        .collect()
}

impl Model {
    /// Load the glTF scene. glTF node `i` becomes [`NodeId`] `i`.
    pub fn load(gltf: &Gltf, options: LoadOptions) -> Result<Self> {
        let json = gltf.json.clone();
        let mut scene = Scene::default();
        let nodes = json["nodes"].as_array().cloned().unwrap_or_default();
        for (i, def) in nodes.iter().enumerate() {
            let mut n = Node::new(def["name"].as_str().map_or_else(|| format!("node_{i}"), str::to_owned));
            if let Some(m) = f32_array::<16>(&def["matrix"]) {
                let (s, r, t) = Mat4::from_cols_array(&m).to_scale_rotation_translation();
                (n.scale, n.rotation, n.translation) = (s, r, t);
            } else {
                if let Some([x, y, z]) = f32_array::<3>(&def["translation"]) {
                    n.translation = Vec3::new(x, y, z);
                }
                if let Some([x, y, z, w]) = f32_array::<4>(&def["rotation"]) {
                    n.rotation = Quat::from_xyzw(x, y, z, w).normalize();
                }
                if let Some([x, y, z]) = f32_array::<3>(&def["scale"]) {
                    n.scale = Vec3::new(x, y, z);
                }
            }
            n.mesh = index(&def["mesh"]);
            n.skin = index(&def["skin"]);
            scene.add(n, None);
        }
        for (i, def) in nodes.iter().enumerate() {
            for c in def["children"].as_array().into_iter().flatten().filter_map(index) {
                if c < nodes.len() {
                    scene.attach(c, i);
                }
            }
        }
        let root = scene.add(Node::new("Scene"), None);
        let scene_index = index(&json["scene"]).unwrap_or(0);
        for r in json["scenes"][scene_index]["nodes"].as_array().into_iter().flatten().filter_map(index) {
            if r < nodes.len() {
                scene.attach(r, root);
            }
        }
        scene.update_world();

        let mut model = Self {
            json,
            scene,
            root,
            meshes: Vec::new(),
            skins: Vec::new(),
            materials: Vec::new(),
            images: Vec::new(),
            draws: Vec::new(),
            animations: Vec::new(),
        };
        if options.meshes {
            model.load_meshes(gltf)?;
        }
        if options.animations {
            model.load_animations(gltf)?;
        }
        Ok(model)
    }

    fn load_meshes(&mut self, gltf: &Gltf) -> Result<()> {
        let json = &self.json;
        for i in 0..json["images"].as_array().map_or(0, Vec::len) {
            let image = match gltf.decode_image(i) {
                Ok((width, height, rgba)) => Image { width, height, rgba },
                Err(e) => {
                    log::warn!("image {i}: {e:#}; using a white placeholder");
                    Image { width: 1, height: 1, rgba: vec![255; 4] }
                }
            };
            self.images.push(image);
        }
        self.materials = (0..json["materials"].as_array().map_or(0, Vec::len)).map(|i| parse_material(json, i)).collect();
        for (mi, def) in json["meshes"].as_array().into_iter().flatten().enumerate() {
            let mut mesh = Mesh {
                name: def["name"].as_str().unwrap_or_default().to_owned(),
                weights: def["weights"].as_array().map_or_else(Vec::new, |w| w.iter().map(|x| crate::gltf::f32_or(x, 0.0)).collect()),
                primitives: Vec::new(),
            };
            for (pi, p) in def["primitives"].as_array().into_iter().flatten().enumerate() {
                mesh.primitives.push(read_primitive(gltf, p).with_context(|| format!("mesh {mi} primitive {pi}"))?);
            }
            self.meshes.push(mesh);
        }
        for def in json["skins"].as_array().into_iter().flatten() {
            let joints: Vec<NodeId> = def["joints"].as_array().into_iter().flatten().filter_map(index).collect();
            let ibm = match index(&def["inverseBindMatrices"]) {
                Some(a) => {
                    let (flat, _) = gltf.read_f32(a)?;
                    flat.as_chunks::<16>().0.iter().map(Mat4::from_cols_array).collect()
                }
                None => vec![Mat4::IDENTITY; joints.len()],
            };
            self.skins.push(Skin { joints, inverse_bind_matrices: ibm });
        }

        // Draw items in node order, with MToon render order and outline materials.
        let mut outline_of = vec![None; self.materials.len()];
        for node in 0..self.scene.nodes.len() {
            let Some(mesh) = self.scene.nodes[node].mesh.filter(|m| *m < self.meshes.len()) else { continue };
            for primitive in 0..self.meshes[mesh].primitives.len() {
                let p = &self.meshes[mesh].primitives[primitive];
                let mut materials = Vec::new();
                let mut render_order = 0;
                if let Some(mat) = p.material.filter(|m| *m < self.materials.len()) {
                    materials.push(mat);
                    if self.materials[mat].shading == crate::material::Shading::MToon {
                        render_order = self.materials[mat].render_order;
                        if self.materials[mat].needs_outline() {
                            let o = *outline_of[mat].get_or_insert_with(|| {
                                self.materials.push(self.materials[mat].outline_clone());
                                self.materials.len() - 1
                            });
                            materials.push(o);
                        }
                    }
                } else {
                    // three.js' default material.
                    self.materials.push(Material::default());
                    outline_of.push(None);
                    materials.push(self.materials.len() - 1);
                }
                let targets = p.targets.len();
                let mut morph_weights = self.meshes[mesh].weights.clone();
                morph_weights.resize(targets, 0.0);
                let bind = self.scene.nodes[node].world;
                self.draws.push(DrawItem { node, mesh, primitive, materials, morph_weights, render_order, visible: true, bind });
            }
        }
        Ok(())
    }

    fn load_animations(&mut self, gltf: &Gltf) -> Result<()> {
        for (ai, def) in self.json["animations"].as_array().into_iter().flatten().enumerate() {
            let mut anim = Animation { name: def["name"].as_str().unwrap_or_default().to_owned(), duration: 0.0, tracks: Vec::new() };
            for ch in def["channels"].as_array().into_iter().flatten() {
                let Some(node) = index(&ch["target"]["node"]) else { continue };
                let path = match ch["target"]["path"].as_str() {
                    Some("translation") => TrackPath::Translation,
                    Some("rotation") => TrackPath::Rotation,
                    Some("scale") => TrackPath::Scale,
                    Some("weights") => TrackPath::Weights,
                    _ => continue,
                };
                let s = &def["samplers"][index(&ch["sampler"]).ok_or_else(|| anyhow!("animation {ai}: channel without sampler"))?];
                let input = index(&s["input"]).ok_or_else(|| anyhow!("animation {ai}: sampler without input"))?;
                let output = index(&s["output"]).ok_or_else(|| anyhow!("animation {ai}: sampler without output"))?;
                let (times, _) = gltf.read_f32(input)?;
                let (values, _) = gltf.read_f32(output)?;
                let interpolation = match s["interpolation"].as_str() {
                    Some("STEP") => Interpolation::Step,
                    Some("CUBICSPLINE") => Interpolation::CubicSpline,
                    _ => Interpolation::Linear,
                };
                anim.duration = anim.duration.max(times.last().copied().unwrap_or(0.0));
                anim.tracks.push(Track { node, path, interpolation, times, values });
            }
            self.animations.push(anim);
        }
        Ok(())
    }

    /// Indices of the draw items of the mesh at glTF node `node`
    /// (`gltfExtractPrimitivesFromNode`).
    #[must_use]
    pub fn primitives_of_node(&self, node: NodeId) -> Vec<usize> {
        self.draws.iter().enumerate().filter(|(_, d)| d.node == node).map(|(i, _)| i).collect()
    }

    /// Release CPU-side image data once a renderer has uploaded it.
    pub fn release_images(&mut self) {
        for img in &mut self.images {
            img.rgba = Vec::new();
        }
    }

    /// Release CPU-side vertex data once a renderer has uploaded it.
    pub fn release_meshes(&mut self) {
        for m in &mut self.meshes {
            m.primitives.iter_mut().for_each(Primitive::release);
        }
    }
}

fn read_primitive(gltf: &Gltf, p: &Value) -> Result<Primitive> {
    let attr = &p["attributes"];
    let pos = index(&attr["POSITION"]).ok_or_else(|| anyhow!("primitive without POSITION"))?;
    let mut prim = Primitive {
        positions: chunks::<3>(&gltf.read_f32(pos)?.0),
        material: index(&p["material"]),
        triangles: p["mode"].as_u64().unwrap_or(4) == 4,
        ..Primitive::default()
    };
    if let Some(a) = index(&p["indices"]) {
        prim.indices = Some(gltf.read_u32(a)?.0);
    }
    prim.normals = match index(&attr["NORMAL"]) {
        Some(a) => chunks::<3>(&gltf.read_f32(a)?.0),
        None => compute_normals(&prim.positions, &prim.triangle_indices()),
    };
    if let Some(a) = index(&attr["TEXCOORD_0"]) {
        prim.uvs = Some(chunks::<2>(&gltf.read_f32(a)?.0));
    }
    if let Some(a) = index(&attr["COLOR_0"]) {
        let (flat, comps) = gltf.read_f32(a)?;
        prim.colors =
            Some(if comps == 3 { chunks::<3>(&flat).into_iter().map(|[r, g, b]| [r, g, b, 1.0]).collect() } else { chunks::<4>(&flat) });
    }
    if let (Some(j), Some(w)) = (index(&attr["JOINTS_0"]), index(&attr["WEIGHTS_0"])) {
        let (joints, _) = gltf.read_u32(j)?;
        #[allow(clippy::cast_possible_truncation)]
        let joints: Vec<[u16; 4]> = joints.as_chunks::<4>().0.iter().map(|c| c.map(|j| j as u16)).collect();
        // `SkinnedMesh.normalizeSkinWeights()`.
        let weights = chunks::<4>(&gltf.read_f32(w)?.0)
            .into_iter()
            .map(|w| {
                let sum: f32 = w.iter().sum();
                if sum > 0.0 { w.map(|x| x / sum) } else { [1.0, 0.0, 0.0, 0.0] }
            })
            .collect();
        prim.joints = Some(joints);
        prim.weights = Some(weights);
    }
    for t in p["targets"].as_array().into_iter().flatten() {
        let n = prim.positions.len();
        let positions = match index(&t["POSITION"]) {
            Some(a) => chunks::<3>(&gltf.read_f32(a)?.0),
            None => vec![[0.0; 3]; n],
        };
        let normals = match index(&t["NORMAL"]) {
            Some(a) => Some(chunks::<3>(&gltf.read_f32(a)?.0)),
            None => None,
        };
        prim.targets.push(MorphTarget { positions, normals });
    }
    prim.remove_unnecessary_vertices();
    Ok(prim)
}

/// Smooth vertex normals for geometry that has none.
fn compute_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut n = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        if a.max(b).max(c) >= positions.len() {
            continue;
        }
        let (pa, pb, pc) = (Vec3::from(positions[a]), Vec3::from(positions[b]), Vec3::from(positions[c]));
        let f = (pb - pa).cross(pc - pa);
        n[a] += f;
        n[b] += f;
        n[c] += f;
    }
    n.into_iter().map(|v| v.normalize_or(Vec3::Y).to_array()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_vertices_the_indices_do_not_use() {
        let mut p = Primitive {
            positions: vec![[0.0; 3], [1.0; 3], [2.0; 3], [3.0; 3]],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            indices: Some(vec![3, 1, 3]),
            targets: vec![MorphTarget { positions: vec![[0.0; 3], [10.0; 3], [20.0; 3], [30.0; 3]], normals: None }],
            triangles: true,
            ..Primitive::default()
        };
        p.remove_unnecessary_vertices();
        assert_eq!(p.positions, vec![[3.0; 3], [1.0; 3]]);
        assert_eq!(p.indices, Some(vec![0, 1, 0]));
        assert_eq!(p.targets[0].positions, vec![[30.0; 3], [10.0; 3]]);
    }
}
