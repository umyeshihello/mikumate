//! Port of `@pixiv/three-vrm-materials-v0compat`: rewrites VRM 0.x `materialProperties`
//! into glTF materials with `VRMC_materials_mtoon` (1.0) before materials are built.

use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};

fn gamma_eotf(e: f64) -> f64 {
    e.powf(2.2)
}

fn vec(v: &Value, default: &[f64]) -> Vec<f64> {
    v.as_array().map_or_else(|| default.to_vec(), |a| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect())
}

fn float(props: &Value, key: &str) -> Option<f64> {
    props["floatProperties"][key].as_f64()
}

fn texture(props: &Value, key: &str) -> Option<u64> {
    props["textureProperties"][key].as_u64()
}

/// Rewrite `json.materials` in place. Returns whether anything was converted.
pub fn apply(json: &mut Value) -> bool {
    let props: Vec<Value> = match json["extensions"]["VRM"]["materialProperties"].as_array() {
        Some(a) => a.clone(),
        None => return false,
    };
    let queues = RenderQueueMap::new(&props);
    let mut changed = false;
    for (i, p) in props.iter().enumerate() {
        let Some(def) = json["materials"].get(i).cloned() else {
            log::warn!("VRMMaterialsV0CompatPlugin: materials[{i}] does not exist");
            continue;
        };
        let shader = p["shader"].as_str().unwrap_or_default();
        let new = if shader == "VRM/MToon" {
            parse_mtoon(p, &def, &queues)
        } else if shader.starts_with("VRM/Unlit") {
            parse_unlit(p, &def, &queues)
        } else {
            if shader != "VRM_USE_GLTFSHADER" {
                log::warn!("VRMMaterialsV0CompatPlugin: unknown shader {shader}");
            }
            continue;
        };
        json["materials"][i] = new;
        changed = true;
    }
    changed
}

fn texture_transform_ext(p: &Value) -> Value {
    let Some(t) = p["vectorProperties"]["_MainTex"].as_array() else { return json!({}) };
    let g = |i: usize, d: f64| t.get(i).and_then(Value::as_f64).unwrap_or(d);
    let offset_x = g(0, 0.0);
    let (scale_x, scale_y) = (g(2, 1.0), g(3, 1.0));
    let offset_y = 1.0 - scale_y - g(1, 0.0);
    json!({ "KHR_texture_transform": { "offset": [offset_x, offset_y], "scale": [scale_x, scale_y] } })
}

fn tex_info(index: Option<u64>, ext: &Value) -> Value {
    index.map_or(Value::Null, |i| json!({ "index": i, "extensions": ext }))
}

fn with_base(def: &Value, fields: Map<String, Value>) -> Value {
    let mut out = def.as_object().cloned().unwrap_or_default();
    for (k, v) in fields {
        if v.is_null() {
            out.remove(&k);
        } else {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

fn parse_mtoon(p: &Value, def: &Value, queues: &RenderQueueMap) -> Value {
    let is_transparent = p["keywordMap"]["_ALPHABLEND_ON"].as_bool().unwrap_or(false);
    let enabled_zwrite = float(p, "_ZWrite").is_some_and(|z| (z - 1.0).abs() < f64::EPSILON);
    let transparent_with_zwrite = enabled_zwrite && is_transparent;
    let queue_offset = queues.offset(p);
    let is_cutoff = p["keywordMap"]["_ALPHATEST_ON"].as_bool().unwrap_or(false);
    let alpha_mode = if is_transparent {
        "BLEND"
    } else if is_cutoff {
        "MASK"
    } else {
        "OPAQUE"
    };
    let alpha_cutoff = is_cutoff.then(|| float(p, "_Cutoff").unwrap_or(0.5));
    let double_sided = float(p, "_CullMode").unwrap_or(2.0) == 0.0;
    let tt = texture_transform_ext(p);

    let base_color: Vec<f64> = vec(&p["vectorProperties"]["_Color"], &[1.0, 1.0, 1.0, 1.0])
        .into_iter()
        .enumerate()
        .map(|(i, v)| if i == 3 { v } else { gamma_eotf(v) })
        .collect();
    let normal_texture = texture(p, "_BumpMap")
        .map_or(Value::Null, |i| json!({ "index": i, "scale": float(p, "_BumpScale").unwrap_or(1.0), "extensions": tt }));
    let emissive: Vec<f64> = vec(&p["vectorProperties"]["_EmissionColor"], &[0.0, 0.0, 0.0, 1.0]).into_iter().map(gamma_eotf).collect();
    let shade: Vec<f64> = vec(&p["vectorProperties"]["_ShadeColor"], &[0.97, 0.81, 0.86, 1.0]).into_iter().map(gamma_eotf).collect();

    let mut shift = float(p, "_ShadeShift").unwrap_or(0.0);
    let mut toony = float(p, "_ShadeToony").unwrap_or(0.9);
    toony = toony + (1.0 - toony) * (0.5 + 0.5 * shift); // MathUtils.lerp(toony, 1, 0.5 + 0.5 shift)
    shift = -shift - (1.0 - toony);
    let gi_intensity = float(p, "_IndirectLightIntensity").unwrap_or(0.1);
    let gi_equalization = if gi_intensity == 0.0 { Value::Null } else { json!(1.0 - gi_intensity) };

    let matcap = texture(p, "_SphereAdd");
    let rim: Vec<f64> = vec(&p["vectorProperties"]["_RimColor"], &[0.0, 0.0, 0.0, 1.0]).into_iter().map(gamma_eotf).collect();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let width_mode = ["none", "worldCoordinates", "screenCoordinates"]
        .get(float(p, "_OutlineWidthMode").unwrap_or(0.0) as usize)
        .copied()
        .unwrap_or("none");
    let outline_color: Vec<f64> = vec(&p["vectorProperties"]["_OutlineColor"], &[0.0, 0.0, 0.0]).into_iter().map(gamma_eotf).collect();
    let outline_color_mode = float(p, "_OutlineColorMode").unwrap_or(0.0);
    let outline_mix = if (outline_color_mode - 1.0).abs() < f64::EPSILON { float(p, "_OutlineLightingMix").unwrap_or(1.0) } else { 0.0 };

    let mut mtoon = Map::new();
    let mut put = |k: &str, v: Value| {
        if !v.is_null() {
            mtoon.insert(k.to_owned(), v);
        }
    };
    put("specVersion", json!("1.0"));
    put("transparentWithZWrite", json!(transparent_with_zwrite));
    put("renderQueueOffsetNumber", json!(queue_offset));
    put("shadeColorFactor", json!(shade));
    put("shadeMultiplyTexture", tex_info(texture(p, "_ShadeTexture"), &tt));
    put("shadingShiftFactor", json!(shift));
    put("shadingToonyFactor", json!(toony));
    put("giEqualizationFactor", gi_equalization);
    put("matcapFactor", matcap.map_or(Value::Null, |_| json!([1.0, 1.0, 1.0])));
    put("matcapTexture", matcap.map_or(Value::Null, |i| json!({ "index": i })));
    put("rimLightingMixFactor", json!(float(p, "_RimLightingMix").unwrap_or(0.0)));
    put("rimMultiplyTexture", tex_info(texture(p, "_RimTexture"), &tt));
    put("parametricRimColorFactor", json!(rim));
    put("parametricRimFresnelPowerFactor", json!(float(p, "_RimFresnelPower").unwrap_or(1.0)));
    put("parametricRimLiftFactor", json!(float(p, "_RimLift").unwrap_or(0.0)));
    put("outlineWidthMode", json!(width_mode));
    put("outlineWidthFactor", json!(0.01 * float(p, "_OutlineWidth").unwrap_or(0.0)));
    put("outlineWidthMultiplyTexture", tex_info(texture(p, "_OutlineWidthTexture"), &tt));
    put("outlineColorFactor", json!(outline_color));
    put("outlineLightingMixFactor", json!(outline_mix));
    put("uvAnimationMaskTexture", tex_info(texture(p, "_UvAnimMaskTexture"), &tt));
    put("uvAnimationScrollXSpeedFactor", json!(float(p, "_UvAnimScrollX").unwrap_or(0.0)));
    put("uvAnimationScrollYSpeedFactor", json!(-float(p, "_UvAnimScrollY").unwrap_or(0.0)));
    put("uvAnimationRotationSpeedFactor", json!(float(p, "_UvAnimRotation").unwrap_or(0.0)));

    let mut fields = Map::new();
    fields.insert(
        "pbrMetallicRoughness".into(),
        json!({ "baseColorFactor": base_color, "baseColorTexture": tex_info(texture(p, "_MainTex"), &tt) }),
    );
    fields.insert("normalTexture".into(), normal_texture);
    fields.insert("emissiveTexture".into(), tex_info(texture(p, "_EmissionMap"), &tt));
    fields.insert("emissiveFactor".into(), json!(emissive));
    fields.insert("alphaMode".into(), json!(alpha_mode));
    fields.insert("alphaCutoff".into(), alpha_cutoff.map_or(Value::Null, |c| json!(c)));
    fields.insert("doubleSided".into(), json!(double_sided));
    fields.insert("extensions".into(), json!({ "VRMC_materials_mtoon": Value::Object(mtoon) }));
    with_base(def, fields)
}

fn parse_unlit(p: &Value, def: &Value, queues: &RenderQueueMap) -> Value {
    let shader = p["shader"].as_str().unwrap_or_default();
    let zwrite = shader == "VRM/UnlitTransparentZWrite";
    let transparent = shader == "VRM/UnlitTransparent" || zwrite;
    let cutoff = shader == "VRM/UnlitCutout";
    let alpha_mode = if transparent {
        "BLEND"
    } else if cutoff {
        "MASK"
    } else {
        "OPAQUE"
    };
    let tt = texture_transform_ext(p);
    let base_color: Vec<f64> = vec(&p["vectorProperties"]["_Color"], &[1.0, 1.0, 1.0, 1.0]).into_iter().map(gamma_eotf).collect();
    let base_tex = tex_info(texture(p, "_MainTex"), &tt);
    let mut fields = Map::new();
    fields.insert("pbrMetallicRoughness".into(), json!({ "baseColorFactor": base_color, "baseColorTexture": base_tex }));
    fields.insert("alphaMode".into(), json!(alpha_mode));
    fields.insert("alphaCutoff".into(), if cutoff { json!(float(p, "_Cutoff").unwrap_or(0.5)) } else { Value::Null });
    let mut mtoon = json!({
        "specVersion": "1.0",
        "transparentWithZWrite": zwrite,
        "renderQueueOffsetNumber": queues.offset(p),
        "shadeColorFactor": base_color,
    });
    if !base_tex.is_null() {
        mtoon["shadeMultiplyTexture"] = base_tex;
    }
    fields.insert("extensions".into(), json!({ "VRMC_materials_mtoon": mtoon }));
    with_base(def, fields)
}

/// `_populateRenderQueueMap` / `_v0ParseRenderQueue`.
struct RenderQueueMap {
    transparent: HashMap<i64, i64>,
    transparent_zwrite: HashMap<i64, i64>,
}

fn queue_kind(p: &Value) -> (bool, bool) {
    let shader = p["shader"].as_str().unwrap_or_default();
    let zwrite_shader = shader == "VRM/UnlitTransparentZWrite";
    let transparent = !p["keywordMap"]["_ALPHABLEND_ON"].is_null() || shader == "VRM/UnlitTransparent" || zwrite_shader;
    let zwrite = float(p, "_ZWrite").is_some_and(|z| (z - 1.0).abs() < f64::EPSILON) || zwrite_shader;
    (transparent, zwrite)
}

impl RenderQueueMap {
    fn new(props: &[Value]) -> Self {
        let (mut t, mut tz) = (BTreeSet::new(), BTreeSet::new());
        for p in props {
            let (transparent, zwrite) = queue_kind(p);
            if let (true, Some(q)) = (transparent, p["renderQueue"].as_i64()) {
                if zwrite {
                    tz.insert(q)
                } else {
                    t.insert(q)
                };
            }
        }
        // JS sorts numbers as strings ([].sort()); render queues are 4-digit so order matches.
        let n = t.len();
        // offset = clamp(i - n + 1, -9, 0) and clamp(i, 0, 9); counts are tiny.
        let transparent = t.iter().enumerate().map(|(i, &q)| (q, -i64::try_from((n - 1 - i).min(9)).unwrap_or(9))).collect();
        let transparent_zwrite = tz.iter().enumerate().map(|(i, &q)| (q, i64::try_from(i.min(9)).unwrap_or(9))).collect();
        Self { transparent, transparent_zwrite }
    }

    fn offset(&self, p: &Value) -> i64 {
        let (transparent, zwrite) = queue_kind(p);
        if !transparent {
            return 0;
        }
        let Some(q) = p["renderQueue"].as_i64() else { return 0 };
        let map = if zwrite { &self.transparent_zwrite } else { &self.transparent };
        map.get(&q).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_v0_mtoon_like_three_vrm() {
        let mut doc = json!({
            "materials": [{ "name": "Hair" }, { "name": "Eye" }],
            "extensions": { "VRM": { "materialProperties": [
                { "shader": "VRM/MToon", "renderQueue": 3000,
                  "keywordMap": { "_ALPHABLEND_ON": true },
                  "floatProperties": { "_ZWrite": 1, "_ShadeShift": 0.0, "_ShadeToony": 0.9, "_OutlineWidthMode": 1, "_OutlineWidth": 0.2, "_CullMode": 0 },
                  "vectorProperties": { "_Color": [0.5, 0.5, 0.5, 0.8], "_MainTex": [0, 0, 1, 1] },
                  "textureProperties": { "_MainTex": 3 } },
                { "shader": "VRM/UnlitCutout", "floatProperties": { "_Cutoff": 0.3 }, "textureProperties": { "_MainTex": 1 } }
            ] } }
        });
        assert!(apply(&mut doc));
        let hair = &doc["materials"][0];
        assert_eq!(hair["alphaMode"], "BLEND");
        assert_eq!(hair["doubleSided"], true);
        let m = &hair["extensions"]["VRMC_materials_mtoon"];
        assert_eq!(m["transparentWithZWrite"], true);
        assert_eq!(m["outlineWidthMode"], "worldCoordinates");
        assert!((m["outlineWidthFactor"].as_f64().unwrap() - 0.002).abs() < 1e-9);
        // toony = lerp(0.9, 1, 0.5) = 0.95; shift = -0 - 0.05
        assert!((m["shadingToonyFactor"].as_f64().unwrap() - 0.95).abs() < 1e-9);
        assert!((m["shadingShiftFactor"].as_f64().unwrap() + 0.05).abs() < 1e-9);
        let c = hair["pbrMetallicRoughness"]["baseColorFactor"].as_array().unwrap();
        assert!((c[0].as_f64().unwrap() - 0.5f64.powf(2.2)).abs() < 1e-9 && (c[3].as_f64().unwrap() - 0.8).abs() < 1e-9);
        assert_eq!(hair["pbrMetallicRoughness"]["baseColorTexture"]["index"], 3);
        let eye = &doc["materials"][1];
        assert_eq!(eye["alphaMode"], "MASK");
        assert!((eye["alphaCutoff"].as_f64().unwrap() - 0.3).abs() < 1e-9);
        assert_eq!(eye["extensions"]["VRMC_materials_mtoon"]["shadeMultiplyTexture"]["index"], 1);
    }
}
