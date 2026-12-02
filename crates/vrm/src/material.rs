//! Materials: the glTF core material as three.js' `GLTFLoader` builds it, extended by
//! three-vrm's `MToonMaterialLoaderPlugin` (`VRMC_materials_mtoon`) and
//! `VRMMaterialsHDREmissiveMultiplierLoaderPlugin`.
//!
//! [`Material`] mirrors the uniforms of three-vrm's `MToonMaterial`; a renderer turns it
//! into GPU state. Colors are linear, like three.js' working color space.

use crate::gltf::{f32_array, f32_or, index};
use glam::{Mat3, Vec2, Vec3};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaMode {
    Opaque,
    Mask,
    Blend,
}

/// How a material is lit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shading {
    /// `MToonMaterial`.
    MToon,
    /// `KHR_materials_unlit` → `MeshBasicMaterial`.
    Unlit,
    /// Plain glTF PBR → `MeshStandardMaterial` (renderers may approximate it).
    Standard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineWidthMode {
    None,
    WorldCoordinates,
    ScreenCoordinates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wrap {
    Repeat,
    Clamp,
    Mirror,
}

/// A glTF sampler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sampler {
    pub wrap_s: Wrap,
    pub wrap_t: Wrap,
    pub mag_linear: bool,
    pub min_linear: bool,
    pub mipmaps: bool,
}

impl Default for Sampler {
    fn default() -> Self {
        Self { wrap_s: Wrap::Repeat, wrap_t: Wrap::Repeat, mag_linear: true, min_linear: true, mipmaps: true }
    }
}

/// `Texture.offset/repeat/rotation` (three.js) — the `KHR_texture_transform` state that
/// expression texture-transform binds animate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvTransform {
    pub offset: Vec2,
    pub repeat: Vec2,
    pub rotation: f32,
}

impl Default for UvTransform {
    fn default() -> Self {
        Self { offset: Vec2::ZERO, repeat: Vec2::ONE, rotation: 0.0 }
    }
}

impl UvTransform {
    /// `Matrix3.setUvTransform(offset, repeat, rotation, center = 0)`.
    #[must_use]
    pub fn matrix(&self) -> Mat3 {
        let (s, c) = self.rotation.sin_cos();
        let (sx, sy) = (self.repeat.x, self.repeat.y);
        // Column-major: columns are (sx*c, -sy*s, 0), (sx*s, sy*c, 0), (tx, ty, 1).
        Mat3::from_cols(Vec3::new(sx * c, -sy * s, 0.0), Vec3::new(sx * s, sy * c, 0.0), Vec3::new(self.offset.x, self.offset.y, 1.0))
    }
}

/// A texture used by a material slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureSlot {
    /// Index into [`crate::Model::images`].
    pub image: usize,
    pub sampler: Sampler,
    /// Color textures are sampled as sRGB, data textures as linear.
    pub srgb: bool,
    pub transform: UvTransform,
}

#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)] // the flags of three's `Material` / `MToonMaterial`
pub struct Material {
    pub name: String,
    /// The glTF material this was built from (`parser.associations`); `None` for the
    /// generated outline clone.
    pub source: Option<usize>,
    pub shading: Shading,
    pub alpha_mode: AlphaMode,
    pub alpha_test: f32,
    pub double_sided: bool,
    pub transparent: bool,
    pub depth_write: bool,
    pub is_outline: bool,
    pub v0_compat_shade: bool,

    pub color: Vec3,
    pub opacity: f32,
    pub map: Option<TextureSlot>,
    pub normal_map: Option<TextureSlot>,
    pub normal_scale: Vec2,
    pub emissive: Vec3,
    pub emissive_intensity: f32,
    pub emissive_map: Option<TextureSlot>,

    pub shade_color_factor: Vec3,
    pub shade_multiply_texture: Option<TextureSlot>,
    pub shading_shift_factor: f32,
    pub shading_shift_texture: Option<TextureSlot>,
    pub shading_shift_texture_scale: f32,
    pub shading_toony_factor: f32,
    pub gi_equalization_factor: f32,
    pub matcap_factor: Vec3,
    pub matcap_texture: Option<TextureSlot>,
    pub parametric_rim_color_factor: Vec3,
    pub rim_multiply_texture: Option<TextureSlot>,
    pub rim_lighting_mix_factor: f32,
    pub parametric_rim_fresnel_power_factor: f32,
    pub parametric_rim_lift_factor: f32,
    pub outline_width_mode: OutlineWidthMode,
    pub outline_width_factor: f32,
    pub outline_width_multiply_texture: Option<TextureSlot>,
    pub outline_color_factor: Vec3,
    pub outline_lighting_mix_factor: f32,
    pub uv_animation_mask_texture: Option<TextureSlot>,
    pub uv_animation_scroll_x_speed_factor: f32,
    pub uv_animation_scroll_y_speed_factor: f32,
    pub uv_animation_rotation_speed_factor: f32,
    pub uv_animation_scroll_x_offset: f32,
    pub uv_animation_scroll_y_offset: f32,
    pub uv_animation_rotation_phase: f32,

    /// `mesh.renderOrder` contribution (`MToonMaterialLoaderPlugin._parseRenderOrder`).
    pub render_order: i32,
}

impl Default for Material {
    fn default() -> Self {
        // `MToonMaterial` uniform defaults, `MeshStandardMaterial` for the rest.
        Self {
            name: String::new(),
            source: None,
            shading: Shading::Standard,
            alpha_mode: AlphaMode::Opaque,
            alpha_test: 0.0,
            double_sided: false,
            transparent: false,
            depth_write: true,
            is_outline: false,
            v0_compat_shade: false,
            color: Vec3::ONE,
            opacity: 1.0,
            map: None,
            normal_map: None,
            normal_scale: Vec2::ONE,
            emissive: Vec3::ZERO,
            emissive_intensity: 1.0,
            emissive_map: None,
            shade_color_factor: Vec3::ZERO,
            shade_multiply_texture: None,
            shading_shift_factor: 0.0,
            shading_shift_texture: None,
            shading_shift_texture_scale: 1.0,
            shading_toony_factor: 0.9,
            gi_equalization_factor: 0.9,
            matcap_factor: Vec3::ONE,
            matcap_texture: None,
            parametric_rim_color_factor: Vec3::ZERO,
            rim_multiply_texture: None,
            rim_lighting_mix_factor: 1.0,
            parametric_rim_fresnel_power_factor: 5.0,
            parametric_rim_lift_factor: 0.0,
            outline_width_mode: OutlineWidthMode::None,
            outline_width_factor: 0.0,
            outline_width_multiply_texture: None,
            outline_color_factor: Vec3::ZERO,
            outline_lighting_mix_factor: 1.0,
            uv_animation_mask_texture: None,
            uv_animation_scroll_x_speed_factor: 0.0,
            uv_animation_scroll_y_speed_factor: 0.0,
            uv_animation_rotation_speed_factor: 0.0,
            uv_animation_scroll_x_offset: 0.0,
            uv_animation_scroll_y_offset: 0.0,
            uv_animation_rotation_phase: 0.0,
            render_order: 0,
        }
    }
}

impl Material {
    /// `MToonMaterial.update(delta)`: advance the UV animation.
    pub fn update(&mut self, delta: f32) {
        if self.shading == Shading::MToon {
            self.uv_animation_scroll_x_offset += delta * self.uv_animation_scroll_x_speed_factor;
            self.uv_animation_scroll_y_offset += delta * self.uv_animation_scroll_y_speed_factor;
            self.uv_animation_rotation_phase += delta * self.uv_animation_rotation_speed_factor;
        }
    }

    /// `_shouldGenerateOutline`.
    #[must_use]
    pub fn needs_outline(&self) -> bool {
        self.shading == Shading::MToon && self.outline_width_mode != OutlineWidthMode::None && self.outline_width_factor > 0.0
    }

    /// The outline clone (`isOutline = true`, `side = BackSide`).
    #[must_use]
    pub fn outline_clone(&self) -> Self {
        let mut m = self.clone();
        m.name = format!("{} (Outline)", self.name);
        m.source = None;
        m.is_outline = true;
        m
    }

    /// Every texture slot with a mutable reference (expression texture-transform binds
    /// apply to all of them that exist, like three-vrm's `_propertyNamesMap`).
    pub fn texture_slots_mut(&mut self) -> impl Iterator<Item = &mut TextureSlot> {
        [
            &mut self.map,
            &mut self.normal_map,
            &mut self.emissive_map,
            &mut self.shade_multiply_texture,
            &mut self.rim_multiply_texture,
            &mut self.outline_width_multiply_texture,
            &mut self.uv_animation_mask_texture,
        ]
        .into_iter()
        .filter_map(Option::as_mut)
    }
}

/// Reads glTF `textureInfo` objects into [`TextureSlot`]s.
pub struct TextureResolver<'a> {
    pub json: &'a Value,
}

impl TextureResolver<'_> {
    #[must_use]
    pub fn slot(&self, info: &Value, srgb: bool) -> Option<TextureSlot> {
        let tex = index(&info["index"])?;
        let t = &self.json["textures"][tex];
        let image = index(&t["source"])?;
        let sampler = index(&t["sampler"]).map_or_else(Sampler::default, |s| parse_sampler(&self.json["samplers"][s]));
        let mut transform = UvTransform::default();
        let tt = &info["extensions"]["KHR_texture_transform"];
        if tt.is_object() {
            if let Some([x, y]) = f32_array::<2>(&tt["offset"]) {
                transform.offset = Vec2::new(x, y);
            }
            if let Some([x, y]) = f32_array::<2>(&tt["scale"]) {
                transform.repeat = Vec2::new(x, y);
            }
            transform.rotation = f32_or(&tt["rotation"], 0.0);
        }
        Some(TextureSlot { image, sampler, srgb, transform })
    }
}

fn parse_sampler(s: &Value) -> Sampler {
    let wrap = |v: &Value| match v.as_u64() {
        Some(33071) => Wrap::Clamp,
        Some(33648) => Wrap::Mirror,
        _ => Wrap::Repeat,
    };
    let mag = s["magFilter"].as_u64();
    let min = s["minFilter"].as_u64();
    Sampler {
        wrap_s: wrap(&s["wrapS"]),
        wrap_t: wrap(&s["wrapT"]),
        mag_linear: mag != Some(9728),
        // NEAREST(9728), LINEAR(9729), *_MIPMAP_* (9984..9987); three defaults to trilinear.
        min_linear: !matches!(min, Some(9728 | 9984 | 9986)),
        mipmaps: !matches!(min, Some(9728 | 9729)),
    }
}

/// Build a material from its glTF definition (after the v0 compat rewrite).
#[must_use]
pub fn parse_material(json: &Value, material_index: usize) -> Material {
    let def = &json["materials"][material_index];
    let tex = TextureResolver { json };
    let mut m = Material { name: def["name"].as_str().unwrap_or_default().to_owned(), source: Some(material_index), ..Material::default() };
    let pbr = &def["pbrMetallicRoughness"];
    if let Some([r, g, b, a]) = f32_array::<4>(&pbr["baseColorFactor"]) {
        m.color = Vec3::new(r, g, b);
        m.opacity = a;
    }
    m.map = tex.slot(&pbr["baseColorTexture"], true);
    if def["normalTexture"].is_object() {
        m.normal_map = tex.slot(&def["normalTexture"], false);
        let s = f32_or(&def["normalTexture"]["scale"], 1.0);
        // GLTFLoader flips y for derivative tangents (no tangent attribute is used here).
        m.normal_scale = Vec2::new(s, -s);
    }
    if let Some([r, g, b]) = f32_array::<3>(&def["emissiveFactor"]) {
        m.emissive = Vec3::new(r, g, b);
    }
    m.emissive_map = tex.slot(&def["emissiveTexture"], true);
    m.alpha_mode = match def["alphaMode"].as_str() {
        Some("BLEND") => AlphaMode::Blend,
        Some("MASK") => AlphaMode::Mask,
        _ => AlphaMode::Opaque,
    };
    if m.alpha_mode == AlphaMode::Blend {
        m.transparent = true;
        m.depth_write = false;
    } else if m.alpha_mode == AlphaMode::Mask {
        m.alpha_test = f32_or(&def["alphaCutoff"], 0.5);
    }
    m.double_sided = def["doubleSided"].as_bool().unwrap_or(false);
    // KHR_materials_emissive_strength / VRMC_materials_hdr_emissiveMultiplier.
    m.emissive_intensity = f32_or(&def["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"], 1.0);
    let hdr = &def["extensions"]["VRMC_materials_hdr_emissiveMultiplier"]["emissiveMultiplier"];
    if hdr.is_number() {
        m.emissive_intensity = f32_or(hdr, 1.0);
    }

    let mtoon = &def["extensions"]["VRMC_materials_mtoon"];
    if mtoon.is_object() && matches!(mtoon["specVersion"].as_str(), Some("1.0" | "1.0-beta")) {
        m.shading = Shading::MToon;
        apply_mtoon(&mut m, mtoon, &tex);
    } else if def["extensions"]["KHR_materials_unlit"].is_object() {
        m.shading = Shading::Unlit;
    }
    m
}

/// `MToonMaterialLoaderPlugin._extendMaterialParams` + `_parseRenderOrder`.
fn apply_mtoon(m: &mut Material, e: &Value, tex: &TextureResolver<'_>) {
    let num = |key: &str, target: &mut f32| {
        if e[key].is_number() {
            *target = f32_or(&e[key], *target);
        }
    };
    let color = |key: &str, target: &mut Vec3| {
        if let Some([r, g, b]) = f32_array::<3>(&e[key]) {
            *target = Vec3::new(r, g, b);
        }
    };
    let transparent_with_zwrite = e["transparentWithZWrite"].as_bool().unwrap_or(false);
    if transparent_with_zwrite {
        m.depth_write = true;
    }
    color("shadeColorFactor", &mut m.shade_color_factor);
    m.shade_multiply_texture = tex.slot(&e["shadeMultiplyTexture"], true);
    num("shadingShiftFactor", &mut m.shading_shift_factor);
    m.shading_shift_texture = tex.slot(&e["shadingShiftTexture"], true);
    num_at(&e["shadingShiftTexture"]["scale"], &mut m.shading_shift_texture_scale);
    num("shadingToonyFactor", &mut m.shading_toony_factor);
    num("giEqualizationFactor", &mut m.gi_equalization_factor);
    color("matcapFactor", &mut m.matcap_factor);
    m.matcap_texture = tex.slot(&e["matcapTexture"], true);
    color("parametricRimColorFactor", &mut m.parametric_rim_color_factor);
    m.rim_multiply_texture = tex.slot(&e["rimMultiplyTexture"], true);
    num("rimLightingMixFactor", &mut m.rim_lighting_mix_factor);
    num("parametricRimFresnelPowerFactor", &mut m.parametric_rim_fresnel_power_factor);
    num("parametricRimLiftFactor", &mut m.parametric_rim_lift_factor);
    m.outline_width_mode = match e["outlineWidthMode"].as_str() {
        Some("worldCoordinates") => OutlineWidthMode::WorldCoordinates,
        Some("screenCoordinates") => OutlineWidthMode::ScreenCoordinates,
        _ => OutlineWidthMode::None,
    };
    num("outlineWidthFactor", &mut m.outline_width_factor);
    m.outline_width_multiply_texture = tex.slot(&e["outlineWidthMultiplyTexture"], false);
    color("outlineColorFactor", &mut m.outline_color_factor);
    num("outlineLightingMixFactor", &mut m.outline_lighting_mix_factor);
    m.uv_animation_mask_texture = tex.slot(&e["uvAnimationMaskTexture"], false);
    num("uvAnimationScrollXSpeedFactor", &mut m.uv_animation_scroll_x_speed_factor);
    num("uvAnimationScrollYSpeedFactor", &mut m.uv_animation_scroll_y_speed_factor);
    num("uvAnimationRotationSpeedFactor", &mut m.uv_animation_rotation_speed_factor);
    #[allow(clippy::cast_possible_truncation)]
    let offset = e["renderQueueOffsetNumber"].as_i64().unwrap_or(0) as i32;
    m.render_order = if transparent_with_zwrite { 0 } else { 19 } + offset;
}

fn num_at(v: &Value, target: &mut f32) {
    if v.is_number() {
        *target = f32_or(v, *target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mtoon_parameters_and_render_order() {
        let doc = json!({
            "images": [{}], "textures": [{ "source": 0, "sampler": 0 }],
            "samplers": [{ "magFilter": 9728, "minFilter": 9729, "wrapS": 33071 }],
            "materials": [{
                "name": "Face",
                "alphaMode": "BLEND",
                "pbrMetallicRoughness": { "baseColorFactor": [1, 0.5, 0.25, 0.75], "baseColorTexture": { "index": 0,
                    "extensions": { "KHR_texture_transform": { "offset": [0.1, 0.2], "scale": [2, 3] } } } },
                "extensions": { "VRMC_materials_mtoon": {
                    "specVersion": "1.0", "transparentWithZWrite": false, "renderQueueOffsetNumber": -2,
                    "shadeColorFactor": [0.2, 0.3, 0.4], "outlineWidthMode": "worldCoordinates", "outlineWidthFactor": 0.01,
                    "shadingShiftTexture": { "index": 0, "scale": 0.5 } } }
            }]
        });
        let m = parse_material(&doc, 0);
        assert_eq!(m.shading, Shading::MToon);
        assert!(m.transparent && !m.depth_write);
        assert_eq!(m.render_order, 17);
        assert!((m.opacity - 0.75).abs() < 1e-6);
        let map = m.map.unwrap();
        assert_eq!(map.sampler.wrap_s, Wrap::Clamp);
        assert!(!map.sampler.mag_linear && !map.sampler.mipmaps);
        assert!(map.srgb);
        assert!((m.shading_shift_texture_scale - 0.5).abs() < 1e-6);
        assert!(m.needs_outline());
        let o = m.outline_clone();
        assert!(o.is_outline && o.source.is_none() && o.name == "Face (Outline)");
        // offset (0.1,0.2) scale (2,3): uv (1,1) -> (2.1, 3.2)
        let p = map.transform.matrix() * Vec3::new(1.0, 1.0, 1.0);
        assert!((p.x - 2.1).abs() < 1e-5 && (p.y - 3.2).abs() < 1e-5);
    }
}
