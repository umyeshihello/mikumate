//! Port of three-vrm-core `expressions/`: `VRMExpression`, its binds and
//! `VRMExpressionManager`, plus the loader for `VRMC_vrm` (1.0) and `blendShapeMaster` (0.x).

use crate::gltf::{f32_array, f32_or, index};
use crate::material::{Material, Shading};
use crate::model::Model;
use glam::{Vec2, Vec3};
use serde_json::Value;
use std::collections::HashSet;

pub const PRESETS: &[&str] = &[
    "aa",
    "ih",
    "ou",
    "ee",
    "oh",
    "blink",
    "happy",
    "angry",
    "sad",
    "relaxed",
    "lookUp",
    "surprised",
    "lookDown",
    "lookLeft",
    "lookRight",
    "blinkLeft",
    "blinkRight",
    "neutral",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Override {
    None,
    Block,
    Blend,
}

impl Override {
    fn parse(v: &Value) -> Self {
        match v.as_str() {
            Some("block") => Self::Block,
            Some("blend") => Self::Blend,
            _ => Self::None,
        }
    }
}

/// `VRMExpressionMaterialColorType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorType {
    Color,
    EmissionColor,
    ShadeColor,
    MatcapColor,
    RimColor,
    OutlineColor,
}

impl ColorType {
    fn parse_v1(s: &str) -> Option<Self> {
        Some(match s {
            "color" => Self::Color,
            "emissionColor" => Self::EmissionColor,
            "shadeColor" => Self::ShadeColor,
            "matcapColor" => Self::MatcapColor,
            "rimColor" => Self::RimColor,
            "outlineColor" => Self::OutlineColor,
            _ => return None,
        })
    }

    /// `v0ExpressionMaterialColorMap`.
    fn parse_v0(s: &str) -> Option<Self> {
        Some(match s {
            "_Color" => Self::Color,
            "_EmissionColor" => Self::EmissionColor,
            "_ShadeColor" => Self::ShadeColor,
            "_RimColor" => Self::RimColor,
            "_OutlineColor" => Self::OutlineColor,
            _ => return None,
        })
    }

    /// The color (and alpha) a type maps to on a material (`_propertyNameMapMap`).
    fn target(self, m: &mut Material) -> Option<(&mut Vec3, Option<&mut f32>)> {
        let mtoon = m.shading == Shading::MToon;
        match self {
            Self::Color => Some((&mut m.color, Some(&mut m.opacity))),
            Self::EmissionColor if m.shading != Shading::Unlit => Some((&mut m.emissive, None)),
            Self::ShadeColor if mtoon => Some((&mut m.shade_color_factor, None)),
            Self::MatcapColor if mtoon => Some((&mut m.matcap_factor, None)),
            Self::RimColor if mtoon => Some((&mut m.parametric_rim_color_factor, None)),
            Self::OutlineColor if mtoon => Some((&mut m.outline_color_factor, None)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Bind {
    /// `VRMExpressionMorphTargetBind`: draw items (primitives) and morph index.
    MorphTarget { draws: Vec<usize>, index: usize, weight: f32 },
    /// `VRMExpressionMaterialColorBind`.
    MaterialColor { material: usize, kind: ColorType, initial: Vec3, delta: Vec3, alpha: Option<(f32, f32)> },
    /// `VRMExpressionTextureTransformBind`: per texture slot initial offset/repeat and deltas.
    TextureTransform { material: usize, slots: Vec<(Vec2, Vec2, Vec2, Vec2)> },
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub name: String,
    pub weight: f32,
    pub is_binary: bool,
    pub override_blink: Override,
    pub override_look_at: Override,
    pub override_mouth: Override,
    pub binds: Vec<Bind>,
}

fn override_amount(o: Override, w: f32) -> f32 {
    match o {
        Override::Block => {
            if w > 0.0 {
                1.0
            } else {
                0.0
            }
        }
        Override::Blend => w,
        Override::None => 0.0,
    }
}

impl Expression {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            weight: 0.0,
            is_binary: false,
            override_blink: Override::None,
            override_look_at: Override::None,
            override_mouth: Override::None,
            binds: Vec::new(),
        }
    }

    #[must_use]
    pub fn output_weight(&self) -> f32 {
        if self.is_binary { if self.weight > 0.5 { 1.0 } else { 0.0 } } else { self.weight }
    }

    fn apply_weight(&self, multiplier: f32, model: &mut Model) {
        let mut w = self.output_weight() * multiplier;
        if self.is_binary && w < 1.0 {
            w = 0.0;
        }
        for bind in &self.binds {
            match bind {
                Bind::MorphTarget { draws, index, weight } => {
                    for &d in draws {
                        if let Some(x) = model.draws[d].morph_weights.get_mut(*index) {
                            *x += weight * w;
                        }
                    }
                }
                Bind::MaterialColor { material, kind, delta, alpha, .. } => {
                    if let Some((c, a)) = kind.target(&mut model.materials[*material]) {
                        *c += *delta * w;
                        if let (Some(a), Some((_, d))) = (a, alpha) {
                            *a += d * w;
                        }
                    }
                }
                Bind::TextureTransform { material, slots } => {
                    for (slot, (_, _, d_off, d_rep)) in model.materials[*material].texture_slots_mut().zip(slots) {
                        slot.transform.offset += *d_off * w;
                        slot.transform.repeat += *d_rep * w;
                    }
                }
            }
        }
    }

    fn clear_applied_weight(&self, model: &mut Model) {
        for bind in &self.binds {
            match bind {
                Bind::MorphTarget { draws, index, .. } => {
                    for &d in draws {
                        if let Some(x) = model.draws[d].morph_weights.get_mut(*index) {
                            *x = 0.0;
                        }
                    }
                }
                Bind::MaterialColor { material, kind, initial, alpha, .. } => {
                    if let Some((c, a)) = kind.target(&mut model.materials[*material]) {
                        *c = *initial;
                        if let (Some(a), Some((init, _))) = (a, alpha) {
                            *a = *init;
                        }
                    }
                }
                Bind::TextureTransform { material, slots } => {
                    for (slot, (off, rep, _, _)) in model.materials[*material].texture_slots_mut().zip(slots) {
                        slot.transform.offset = *off;
                        slot.transform.repeat = *rep;
                    }
                }
            }
        }
    }
}

/// `VRMExpressionManager`.
#[derive(Clone, Debug)]
pub struct ExpressionManager {
    pub expressions: Vec<Expression>,
    pub blink_expression_names: Vec<String>,
    pub look_at_expression_names: Vec<String>,
    pub mouth_expression_names: Vec<String>,
}

impl Default for ExpressionManager {
    fn default() -> Self {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect();
        Self {
            expressions: Vec::new(),
            blink_expression_names: s(&["blink", "blinkLeft", "blinkRight"]),
            look_at_expression_names: s(&["lookLeft", "lookRight", "lookUp", "lookDown"]),
            mouth_expression_names: s(&["aa", "ee", "ih", "oh", "ou"]),
        }
    }
}

impl ExpressionManager {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Expression> {
        self.expressions.iter().find(|e| e.name == name)
    }

    /// `getValue`.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<f32> {
        self.get(name).map(|e| e.weight)
    }

    /// `setValue` (saturated).
    pub fn set_value(&mut self, name: &str, weight: f32) {
        if let Some(e) = self.expressions.iter_mut().find(|e| e.name == name) {
            e.weight = weight.clamp(0.0, 1.0);
        }
    }

    /// `resetValues`.
    pub fn reset_values(&mut self) {
        for e in &mut self.expressions {
            e.weight = 0.0;
        }
    }

    /// `update`: clear and re-apply every bind with blink/lookAt/mouth overrides.
    pub fn update(&self, model: &mut Model) {
        let (mut blink, mut look_at, mut mouth) = (1.0f32, 1.0f32, 1.0f32);
        for e in &self.expressions {
            let w = e.output_weight();
            blink -= override_amount(e.override_blink, w);
            look_at -= override_amount(e.override_look_at, w);
            mouth -= override_amount(e.override_mouth, w);
        }
        let (blink, look_at, mouth) = (blink.max(0.0), look_at.max(0.0), mouth.max(0.0));
        for e in &self.expressions {
            e.clear_applied_weight(model);
        }
        for e in &self.expressions {
            let mut m = 1.0;
            if self.blink_expression_names.contains(&e.name) {
                m *= blink;
            }
            if self.look_at_expression_names.contains(&e.name) {
                m *= look_at;
            }
            if self.mouth_expression_names.contains(&e.name) {
                m *= mouth;
            }
            e.apply_weight(m, model);
        }
    }
}

fn color_bind(model: &Model, material: usize, kind: ColorType, target: [f32; 4]) -> Option<Bind> {
    let mut m = model.materials[material].clone();
    let Some((c, a)) = kind.target(&mut m) else {
        log::warn!("material color bind {kind:?} not supported by material {}", model.materials[material].name);
        return None;
    };
    let initial = *c;
    let delta = Vec3::new(target[0], target[1], target[2]) - initial;
    let alpha = a.map(|a| (*a, target[3] - *a));
    Some(Bind::MaterialColor { material, kind, initial, delta, alpha })
}

fn texture_bind(model: &Model, material: usize, scale: Vec2, offset: Vec2) -> Bind {
    let mut m = model.materials[material].clone();
    let slots = m
        .texture_slots_mut()
        .map(|s| (s.transform.offset, s.transform.repeat, offset - s.transform.offset, scale - s.transform.repeat))
        .collect();
    Bind::TextureTransform { material, slots }
}

/// `VRMExpressionLoaderPlugin`.
#[must_use]
pub fn load(json: &Value, model: &Model) -> Option<ExpressionManager> {
    if crate::is_vrm1(json) { load_v1(json, model) } else { load_v0(json, model) }
}

fn load_v1(json: &Value, model: &Model) -> Option<ExpressionManager> {
    let schema = &json["extensions"]["VRMC_vrm"]["expressions"];
    if !schema.is_object() {
        return None;
    }
    let mut defs: Vec<(String, &Value)> = Vec::new();
    for (name, e) in schema["preset"].as_object().into_iter().flatten() {
        if PRESETS.contains(&name.as_str()) {
            defs.push((name.clone(), e));
        } else {
            log::warn!("VRMExpressionLoaderPlugin: unknown preset name {name}");
        }
    }
    for (name, e) in schema["custom"].as_object().into_iter().flatten() {
        if PRESETS.contains(&name.as_str()) {
            log::warn!("VRMExpressionLoaderPlugin: custom expression cannot have preset name {name}");
        } else {
            defs.push((name.clone(), e));
        }
    }
    let mut manager = ExpressionManager::default();
    for (name, def) in defs {
        let mut e = Expression::new(name);
        e.is_binary = def["isBinary"].as_bool().unwrap_or(false);
        e.override_blink = Override::parse(&def["overrideBlink"]);
        e.override_look_at = Override::parse(&def["overrideLookAt"]);
        e.override_mouth = Override::parse(&def["overrideMouth"]);
        for b in def["morphTargetBinds"].as_array().into_iter().flatten() {
            let (Some(node), Some(idx)) = (index(&b["node"]), index(&b["index"])) else { continue };
            let draws = model.primitives_of_node(node);
            if !draws.iter().all(|&d| idx < model.draws[d].morph_weights.len()) {
                log::warn!("expression {} indexes morph #{idx} but it is not found", e.name);
                continue;
            }
            e.binds.push(Bind::MorphTarget { draws, index: idx, weight: f32_or(&b["weight"], 1.0) });
        }
        // V1 binds match materials by glTF index (the outline clone is not associated).
        for b in def["materialColorBinds"].as_array().into_iter().flatten() {
            let (Some(mat), Some(kind), Some(target)) =
                (index(&b["material"]), b["type"].as_str().and_then(ColorType::parse_v1), f32_array::<4>(&b["targetValue"]))
            else {
                continue;
            };
            for m in (0..model.materials.len()).filter(|&m| model.materials[m].source == Some(mat)) {
                e.binds.extend(color_bind(model, m, kind, target));
            }
        }
        for b in def["textureTransformBinds"].as_array().into_iter().flatten() {
            let Some(mat) = index(&b["material"]) else { continue };
            let offset = f32_array::<2>(&b["offset"]).map_or(Vec2::ZERO, Vec2::from);
            let scale = f32_array::<2>(&b["scale"]).map_or(Vec2::ONE, Vec2::from);
            for m in (0..model.materials.len()).filter(|&m| model.materials[m].source == Some(mat)) {
                e.binds.push(texture_bind(model, m, scale, offset));
            }
        }
        manager.expressions.push(e);
    }
    Some(manager)
}

/// `v0v1PresetNameMap`.
fn v0_preset(name: &str) -> Option<&'static str> {
    Some(match name {
        "a" => "aa",
        "e" => "ee",
        "i" => "ih",
        "o" => "oh",
        "u" => "ou",
        "blink" => "blink",
        "joy" => "happy",
        "angry" => "angry",
        "sorrow" => "sad",
        "fun" => "relaxed",
        "lookup" => "lookUp",
        "lookdown" => "lookDown",
        "lookleft" => "lookLeft",
        "lookright" => "lookRight",
        "blink_l" => "blinkLeft",
        "blink_r" => "blinkRight",
        "neutral" => "neutral",
        _ => return None,
    })
}

fn load_v0(json: &Value, model: &Model) -> Option<ExpressionManager> {
    let master = &json["extensions"]["VRM"]["blendShapeMaster"];
    if !master.is_object() {
        return None;
    }
    let mut manager = ExpressionManager::default();
    let mut seen = HashSet::new();
    for group in master["blendShapeGroups"].as_array().into_iter().flatten() {
        let preset = group["presetName"].as_str().and_then(v0_preset);
        let Some(name) = preset.map(str::to_owned).or_else(|| group["name"].as_str().map(str::to_owned)) else {
            log::warn!("VRMExpressionLoaderPlugin: an expression has no name, ignoring");
            continue;
        };
        if !seen.insert(name.clone()) {
            log::warn!("VRMExpressionLoaderPlugin: duplicated expression {name}, ignoring");
            continue;
        }
        let mut e = Expression::new(name);
        e.is_binary = group["isBinary"].as_bool().unwrap_or(false);
        for b in group["binds"].as_array().into_iter().flatten() {
            let (Some(mesh), Some(idx)) = (index(&b["mesh"]), index(&b["index"])) else { continue };
            let nodes: Vec<usize> = (0..model.scene.nodes.len()).filter(|&n| model.scene.nodes[n].mesh == Some(mesh)).collect();
            for node in nodes {
                let draws = model.primitives_of_node(node);
                if !draws.iter().all(|&d| idx < model.draws[d].morph_weights.len()) {
                    log::warn!("expression {} indexes morph #{idx} but it is not found", e.name);
                    continue;
                }
                // Weights are 0..100 in VRM 0.x.
                e.binds.push(Bind::MorphTarget { draws, index: idx, weight: 0.01 * f32_or(&b["weight"], 100.0) });
            }
        }
        for mv in group["materialValues"].as_array().into_iter().flatten() {
            let (Some(mat_name), Some(prop), Some(target)) =
                (mv["materialName"].as_str(), mv["propertyName"].as_str(), mv["targetValue"].as_array())
            else {
                continue;
            };
            let t: Vec<f32> = target.iter().map(|x| f32_or(x, 0.0)).collect();
            let outline_name = format!("{mat_name} (Outline)");
            let mats: Vec<usize> = (0..model.materials.len())
                .filter(|&m| model.materials[m].name == mat_name || model.materials[m].name == outline_name)
                .collect();
            for m in mats {
                if prop == "_MainTex_ST" {
                    let g = |i: usize| t.get(i).copied().unwrap_or(0.0);
                    let scale = Vec2::new(g(0), g(1));
                    let offset = Vec2::new(g(2), 1.0 - g(3) - scale.y);
                    e.binds.push(texture_bind(model, m, scale, offset));
                } else if let Some(kind) = ColorType::parse_v0(prop) {
                    let g = |i: usize, d: f32| t.get(i).copied().unwrap_or(d);
                    e.binds.extend(color_bind(model, m, kind, [g(0, 0.0), g(1, 0.0), g(2, 0.0), g(3, 1.0)]));
                } else {
                    log::warn!("{prop} is not supported");
                }
            }
        }
        manager.expressions.push(e);
    }
    Some(manager)
}
