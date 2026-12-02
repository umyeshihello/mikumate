//! VRM 0.x → VRM 1.0 conversion, done on the raw GLB bytes before Bevy sees the file.
//!
//! `bevy_vrm1` only understands VRM 1.0, while most free models (`VRoid` exports, PMX
//! conversions) are still VRM 0.x. This module rewrites a 0.x file into an equivalent
//! 1.0 file in memory. The semantics follow `@pixiv/three-vrm`'s own 0.x import paths
//! (which the Electron build relied on) and `UniVRM`'s migration:
//!
//! * geometry: VRM 0.x models face −Z, VRM 1.0 models face +Z, so every node transform,
//!   vertex attribute, morph target and inverse bind matrix is rotated 180° about Y;
//! * values stored in Unity space by VRM 0.x (collider offsets, gravity, first person
//!   offset) are mapped to VRM 1.0 glTF space with `(-x, y, z)`;
//! * `blendShapeMaster` → `expressions`, `secondaryAnimation` → `VRMC_springBone`
//!   (branches become separate chains, leaves get the 7 cm virtual tail VRM 0.x runtimes
//!   use), `materialProperties` (`VRM/MToon`, `VRM/Unlit*`) → `VRMC_materials_mtoon`.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;
const FLOAT: u64 = 5126;

/// Result of inspecting a model file.
pub struct Converted {
    /// GLB bytes that `bevy_vrm1` can load.
    pub bytes: Vec<u8>,
    /// True when the input was VRM 0.x and has been rewritten.
    pub was_vrm0: bool,
    /// Model title from the meta block, for logging.
    pub title: String,
}

/// Convert a VRM 0.x file to VRM 1.0; VRM 1.0 input is passed through untouched.
///
/// # Errors
/// Fails when the bytes are not a GLB with a VRM extension, or when the 0.x data is
/// malformed (out-of-range accessors and similar).
pub fn convert(glb: &[u8]) -> Result<Converted> {
    let (mut gltf, mut bin) = read_glb(glb)?;
    let ext = gltf.get("extensions").cloned().unwrap_or(Value::Null);
    if let Some(v1) = ext.get("VRMC_vrm") {
        let title = v1["meta"]["name"].as_str().unwrap_or("").to_owned();
        if !slim_morphs(&mut gltf) {
            return Ok(Converted { bytes: glb.to_vec(), was_vrm0: false, title });
        }
        return Ok(Converted { bytes: write_glb(&gltf, &bin)?, was_vrm0: false, title });
    }
    let Some(v0) = ext.get("VRM").cloned() else {
        bail!("not a VRM file (no VRM or VRMC_vrm extension)");
    };
    let title = v0["meta"]["title"].as_str().unwrap_or("").to_owned();

    flip_geometry(&mut gltf, &mut bin)?;
    let tails = add_virtual_tails(&mut gltf, &v0);
    let vrmc_vrm = build_vrmc_vrm(&gltf, &v0);
    let spring = build_spring_bone(&gltf, &v0, &tails);
    convert_materials(&mut gltf, &v0);

    let root = gltf.as_object_mut().context("glTF root is not an object")?;
    let exts = root.entry("extensions").or_insert_with(|| json!({}));
    let exts = exts.as_object_mut().context("extensions is not an object")?;
    exts.remove("VRM");
    exts.insert("VRMC_vrm".into(), vrmc_vrm);
    exts.insert("VRMC_springBone".into(), spring);
    let used = root.entry("extensionsUsed").or_insert_with(|| json!([]));
    if let Some(used) = used.as_array_mut() {
        used.retain(|e| e != "VRM");
        for name in ["VRMC_vrm", "VRMC_springBone", "VRMC_materials_mtoon", "KHR_texture_transform"] {
            if !used.iter().any(|e| e == name) {
                used.push(json!(name));
            }
        }
    }
    slim_morphs(&mut gltf);
    Ok(Converted { bytes: write_glb(&gltf, &bin)?, was_vrm0: true, title })
}

// ---------------------------------------------------------------- morph pruning

/// Drop morph targets that no VRM expression references and renumber the binds.
///
/// Bevy uploads every morph target of every primitive (position, normal and tangent) into
/// one storage buffer, and it gives each primitive its own copy of a shared vertex set.
/// Face meshes with dozens of unused blend shapes (common in `VRoid` exports and PMX
/// conversions) push that buffer past the 128 MiB binding limit of `wgpu` on Metal and
/// many Vulkan drivers, and rendering fails. Only expression-bound targets can ever move,
/// so the rest are dead weight. Returns true when anything changed.
fn slim_morphs(gltf: &mut Value) -> bool {
    let node_mesh: Vec<Option<usize>> = gltf["nodes"].as_array().into_iter().flatten().map(|n| idx(&n["mesh"])).collect();
    let mut used: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    let exprs = &gltf["extensions"]["VRMC_vrm"]["expressions"];
    for group in ["preset", "custom"] {
        for e in exprs[group].as_object().into_iter().flat_map(|m| m.values()) {
            for b in e["morphTargetBinds"].as_array().into_iter().flatten() {
                if let (Some(Some(mesh)), Some(i)) = (idx(&b["node"]).and_then(|n| node_mesh.get(n).copied()), idx(&b["index"])) {
                    used.entry(mesh).or_default().insert(i);
                }
            }
        }
    }
    let mut remap: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
    let mut changed = false;
    for (mi, mesh) in gltf["meshes"].as_array_mut().into_iter().flatten().enumerate() {
        let count = mesh["primitives"][0]["targets"].as_array().map_or(0, Vec::len);
        if count == 0 {
            continue;
        }
        let keep: Vec<usize> = used.get(&mi).map(|s| s.iter().copied().filter(|i| *i < count).collect()).unwrap_or_default();
        if keep.len() == count {
            continue;
        }
        changed = true;
        remap.insert(mi, keep.iter().enumerate().map(|(new, old)| (*old, new)).collect());
        let select =
            |v: &Value| -> Option<Value> { v.as_array().map(|a| Value::Array(keep.iter().filter_map(|i| a.get(*i).cloned()).collect())) };
        for prim in mesh["primitives"].as_array_mut().into_iter().flatten() {
            let Some(o) = prim.as_object_mut() else { continue };
            match o.get("targets").and_then(select) {
                Some(t) if !keep.is_empty() => {
                    o.insert("targets".into(), t);
                }
                _ => {
                    o.remove("targets");
                }
            }
        }
        let Some(o) = mesh.as_object_mut() else { continue };
        if let Some(v) = o.get("weights").and_then(select) {
            o.insert("weights".into(), v);
        }
        if keep.is_empty() {
            o.remove("weights");
        }
        if let Some(names) = o.get("extras").map(|e| &e["targetNames"]).and_then(select)
            && let Some(extras) = o.get_mut("extras").and_then(Value::as_object_mut)
        {
            if keep.is_empty() {
                extras.remove("targetNames");
            } else {
                extras.insert("targetNames".into(), names);
            }
        }
    }
    if !changed {
        return false;
    }
    let exprs = &mut gltf["extensions"]["VRMC_vrm"]["expressions"];
    for group in ["preset", "custom"] {
        for e in exprs[group].as_object_mut().into_iter().flat_map(|m| m.values_mut()) {
            for b in e["morphTargetBinds"].as_array_mut().into_iter().flatten() {
                let mesh = idx(&b["node"]).and_then(|n| node_mesh.get(n).copied().flatten());
                if let (Some(map), Some(i)) = (mesh.and_then(|m| remap.get(&m)), idx(&b["index"]))
                    && let Some(new) = map.get(&i)
                {
                    b["index"] = json!(new);
                }
            }
        }
    }
    true
}

// ---------------------------------------------------------------- GLB container

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    let s = b.get(at..at + 4).context("truncated GLB")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn read_glb(glb: &[u8]) -> Result<(Value, Vec<u8>)> {
    ensure!(u32_at(glb, 0)? == GLB_MAGIC, "not a binary glTF (.vrm) file");
    ensure!(u32_at(glb, 4)? == 2, "unsupported glTF container version");
    let mut at = 12;
    let (mut json, mut bin) = (None, Vec::new());
    while at + 8 <= glb.len() {
        let len = u32_at(glb, at)? as usize;
        let kind = u32_at(glb, at + 4)?;
        let data = glb.get(at + 8..at + 8 + len).context("truncated GLB chunk")?;
        match kind {
            CHUNK_JSON => json = Some(serde_json::from_slice::<Value>(data)?),
            CHUNK_BIN => bin = data.to_vec(),
            _ => {}
        }
        at += 8 + len;
    }
    Ok((json.context("GLB has no JSON chunk")?, bin))
}

fn write_glb(gltf: &Value, bin: &[u8]) -> Result<Vec<u8>> {
    let mut js = serde_json::to_vec(gltf)?;
    while !js.len().is_multiple_of(4) {
        js.push(b' ');
    }
    let mut bn = bin.to_vec();
    while !bn.len().is_multiple_of(4) {
        bn.push(0);
    }
    let total = 12 + 8 + js.len() + if bn.is_empty() { 0 } else { 8 + bn.len() };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&u32::try_from(total)?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(js.len())?.to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&js);
    if !bn.is_empty() {
        out.extend_from_slice(&u32::try_from(bn.len())?.to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&bn);
    }
    Ok(out)
}

// ---------------------------------------------------------------- geometry flip

fn idx(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
}

/// Flip x and z (180° about Y) of every float vector in an accessor, plus its sparse part.
fn flip_accessor(gltf: &Value, bin: &mut [u8], accessor: usize, comps: usize, done: &mut HashSet<(usize, usize)>) -> Result<()> {
    let acc = &gltf["accessors"][accessor];
    ensure!(acc["componentType"].as_u64() == Some(FLOAT), "accessor {accessor} is not float");
    let count = idx(&acc["count"]).context("accessor without count")?;
    if let Some(view) = idx(&acc["bufferView"]) {
        let offset = idx(&acc["byteOffset"]).unwrap_or(0);
        flip_view(gltf, bin, view, offset, count, comps, done)?;
    }
    if let Some(sparse) = acc.get("sparse") {
        let n = idx(&sparse["count"]).context("sparse without count")?;
        let view = idx(&sparse["values"]["bufferView"]).context("sparse values without view")?;
        let offset = idx(&sparse["values"]["byteOffset"]).unwrap_or(0);
        flip_view(gltf, bin, view, offset, n, comps, done)?;
    }
    Ok(())
}

fn flip_view(
    gltf: &Value,
    bin: &mut [u8],
    view: usize,
    offset: usize,
    count: usize,
    comps: usize,
    done: &mut HashSet<(usize, usize)>,
) -> Result<()> {
    let bv = &gltf["bufferViews"][view];
    let start = idx(&bv["byteOffset"]).unwrap_or(0) + offset;
    if !done.insert((view, start)) {
        return Ok(()); // another accessor aliases the same bytes; never flip twice
    }
    let stride = idx(&bv["byteStride"]).unwrap_or(comps * 4);
    for i in 0..count {
        let at = start + i * stride;
        for c in [0usize, 2] {
            let p = at + c * 4;
            let s = bin.get_mut(p..p + 4).context("accessor runs past the binary chunk")?;
            let f = -f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
            s.copy_from_slice(&f.to_le_bytes());
        }
    }
    Ok(())
}

/// `R·M·R` with `R = diag(-1, 1, -1, 1)` on a column-major 4×4 matrix.
fn flip_matrix(m: &mut [f32]) {
    const S: [f32; 4] = [-1.0, 1.0, -1.0, 1.0];
    for col in 0..4 {
        for row in 0..4 {
            m[col * 4 + row] *= S[row] * S[col];
        }
    }
}

fn flip_geometry(gltf: &mut Value, bin: &mut [u8]) -> Result<()> {
    let mut done = HashSet::new();
    // Vertex attributes and morph targets.
    let mut work: Vec<(usize, usize)> = Vec::new();
    for mesh in gltf["meshes"].as_array().into_iter().flatten() {
        for prim in mesh["primitives"].as_array().into_iter().flatten() {
            let mut sets = vec![&prim["attributes"]];
            sets.extend(prim["targets"].as_array().into_iter().flatten());
            for set in sets {
                for (name, comps) in [("POSITION", 3), ("NORMAL", 3), ("TANGENT", 4)] {
                    if let Some(a) = idx(&set[name]) {
                        work.push((a, comps));
                    }
                }
            }
        }
    }
    let mut seen = HashSet::new();
    for (a, comps) in work {
        if seen.insert(a) {
            flip_accessor(gltf, bin, a, comps, &mut done)?;
        }
    }
    // POSITION bounds change with the flip.
    for &a in &seen {
        if let Some(acc) = gltf["accessors"].get_mut(a)
            && let (Some(min), Some(max)) = (acc["min"].as_array().cloned(), acc["max"].as_array().cloned())
            && min.len() == 3
            && max.len() == 3
        {
            let n = |v: &Value| -v.as_f64().unwrap_or(0.0);
            acc["min"] = json!([n(&max[0]), min[1], n(&max[2])]);
            acc["max"] = json!([n(&min[0]), max[1], n(&min[2])]);
        }
    }
    // Inverse bind matrices.
    let ibms: Vec<usize> = gltf["skins"].as_array().into_iter().flatten().filter_map(|s| idx(&s["inverseBindMatrices"])).collect();
    for a in ibms.into_iter().collect::<BTreeSet<_>>() {
        let acc = gltf["accessors"][a].clone();
        let count = idx(&acc["count"]).context("ibm accessor without count")?;
        let view = idx(&acc["bufferView"]).context("ibm accessor without view")?;
        let bv = &gltf["bufferViews"][view];
        let start = idx(&bv["byteOffset"]).unwrap_or(0) + idx(&acc["byteOffset"]).unwrap_or(0);
        if !done.insert((view, start)) {
            continue;
        }
        let stride = idx(&bv["byteStride"]).unwrap_or(64);
        for i in 0..count {
            let at = start + i * stride;
            let raw = bin.get_mut(at..at + 64).context("inverse bind matrices run past the binary chunk")?;
            let mut m: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
            flip_matrix(&mut m);
            for (dst, v) in raw.as_chunks_mut::<4>().0.iter_mut().zip(m) {
                dst.copy_from_slice(&v.to_le_bytes());
            }
        }
    }
    // Animations embedded in the model (rare in VRM, but keep them consistent).
    let mut anim_work = Vec::new();
    for anim in gltf["animations"].as_array().into_iter().flatten() {
        for ch in anim["channels"].as_array().into_iter().flatten() {
            let comps = match ch["target"]["path"].as_str() {
                Some("translation") => 3,
                Some("rotation") => 4,
                _ => continue,
            };
            if let Some(out) = idx(&ch["sampler"]).and_then(|s| idx(&anim["samplers"][s]["output"])) {
                anim_work.push((out, comps));
            }
        }
    }
    for (a, comps) in anim_work {
        if gltf["accessors"][a]["componentType"].as_u64() == Some(FLOAT) {
            flip_accessor(gltf, bin, a, comps, &mut done)?;
        }
    }
    // Node transforms.
    for node in gltf["nodes"].as_array_mut().into_iter().flatten() {
        if let Some(t) = node.get_mut("translation").and_then(Value::as_array_mut) {
            negate_xz(t);
        }
        if let Some(r) = node.get_mut("rotation").and_then(Value::as_array_mut) {
            negate_xz(r);
        }
        if let Some(m) = node.get_mut("matrix").and_then(Value::as_array_mut) {
            #[allow(clippy::cast_possible_truncation)]
            let mut f: Vec<f32> = m.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect();
            if f.len() == 16 {
                flip_matrix(&mut f);
                *m = f.into_iter().map(|v| json!(v)).collect();
            }
        }
    }
    Ok(())
}

fn negate_xz(v: &mut [Value]) {
    for i in [0, 2] {
        if let Some(x) = v.get(i).and_then(Value::as_f64) {
            v[i] = json!(-x);
        }
    }
}

// ---------------------------------------------------------------- helpers

fn num(v: &Value, default: f64) -> f64 {
    v.as_f64().unwrap_or(default)
}

/// A VRM 0.x Unity-space vector → VRM 1.0 glTF space.
fn unity_vec(v: &Value, default: [f64; 3]) -> Value {
    json!([-num(&v["x"], default[0]), num(&v["y"], default[1]), num(&v["z"], default[2])])
}

fn gamma_eotf(c: f64) -> f64 {
    if c < 0.040_45 { c * 0.077_399_380_8 } else { (c * 0.947_867_298_6 + 0.052_132_701_4).powf(2.4) }
}

fn nodes_using_mesh(gltf: &Value, mesh: usize) -> Vec<usize> {
    gltf["nodes"].as_array().into_iter().flatten().enumerate().filter(|(_, n)| idx(&n["mesh"]) == Some(mesh)).map(|(i, _)| i).collect()
}

// ---------------------------------------------------------------- VRMC_vrm

fn build_vrmc_vrm(gltf: &Value, v0: &Value) -> Value {
    json!({
        "specVersion": "1.0",
        "meta": build_meta(gltf, &v0["meta"]),
        "humanoid": { "humanBones": build_humanoid(&v0["humanoid"]) },
        "firstPerson": build_first_person(gltf, &v0["firstPerson"]),
        "lookAt": build_look_at(&v0["firstPerson"]),
        "expressions": build_expressions(gltf, &v0["blendShapeMaster"]),
    })
}

fn build_meta(gltf: &Value, m: &Value) -> Value {
    let s = |k: &str| m[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let author = s("author").unwrap_or_else(|| "unknown".into());
    let thumb = idx(&m["texture"]).and_then(|t| idx(&gltf["textures"][t]["source"]));
    let avatar = match m["allowedUserName"].as_str() {
        Some("Everyone") => "everyone",
        _ => "onlyAuthor",
    };
    let allow = |k: &str| m[k].as_str() == Some("Allow");
    let mut meta = json!({
        "name": s("title").unwrap_or_else(|| "VRM model".into()),
        "version": s("version").unwrap_or_default(),
        "authors": [author],
        "licenseUrl": "https://vrm.dev/licenses/1.0/",
        "avatarPermission": avatar,
        "allowExcessivelyViolentUsage": allow("violentUssageName"),
        "allowExcessivelySexualUsage": allow("sexualUssageName"),
        "commercialUsage": if allow("commercialUssageName") { "personalProfit" } else { "personalNonProfit" },
        "allowPoliticalOrReligiousUsage": false,
        "allowAntisocialOrHateUsage": false,
        "creditNotation": "required",
        "allowRedistribution": false,
        "modification": "prohibited",
    });
    if let Some(r) = s("reference") {
        meta["references"] = json!([r]);
    }
    if let Some(c) = s("contactInformation") {
        meta["contactInformation"] = json!(c);
    }
    if let Some(u) = s("otherLicenseUrl") {
        meta["otherLicenseUrl"] = json!(u);
    }
    if let Some(t) = thumb {
        meta["thumbnailImage"] = json!(t);
    }
    meta
}

fn build_humanoid(h: &Value) -> Value {
    let mut bones = Map::new();
    for b in h["humanBones"].as_array().into_iter().flatten() {
        let (Some(name), Some(node)) = (b["bone"].as_str(), idx(&b["node"])) else { continue };
        let name = match name {
            "leftThumbProximal" => "leftThumbMetacarpal",
            "leftThumbIntermediate" => "leftThumbProximal",
            "rightThumbProximal" => "rightThumbMetacarpal",
            "rightThumbIntermediate" => "rightThumbProximal",
            other => other,
        };
        bones.entry(name).or_insert_with(|| json!({ "node": node }));
    }
    Value::Object(bones)
}

fn build_first_person(gltf: &Value, fp: &Value) -> Value {
    let mut out = Vec::new();
    for a in fp["meshAnnotations"].as_array().into_iter().flatten() {
        let Some(mesh) = idx(&a["mesh"]) else { continue };
        let kind = match a["firstPersonFlag"].as_str() {
            Some("FirstPersonOnly") => "firstPersonOnly",
            Some("ThirdPersonOnly") => "thirdPersonOnly",
            Some("Both") => "both",
            _ => "auto",
        };
        for node in nodes_using_mesh(gltf, mesh) {
            out.push(json!({ "node": node, "type": kind }));
        }
    }
    json!({ "meshAnnotations": out })
}

fn build_look_at(fp: &Value) -> Value {
    let blend = fp["lookAtTypeName"].as_str() == Some("BlendShape");
    let default_scale = if blend { 1.0 } else { 10.0 };
    let map = |m: &Value| json!({ "inputMaxValue": num(&m["xRange"], 90.0).max(1e-3), "outputScale": num(&m["yRange"], default_scale) });
    let offset = if fp.get("firstPersonBoneOffset").is_some_and(Value::is_object) {
        unity_vec(&fp["firstPersonBoneOffset"], [0.0, 0.06, 0.0])
    } else {
        json!([0.0, 0.06, 0.0])
    };
    json!({
        "type": if blend { "expression" } else { "bone" },
        "offsetFromHeadBone": offset,
        "rangeMapHorizontalInner": map(&fp["lookAtHorizontalInner"]),
        "rangeMapHorizontalOuter": map(&fp["lookAtHorizontalOuter"]),
        "rangeMapVerticalDown": map(&fp["lookAtVerticalDown"]),
        "rangeMapVerticalUp": map(&fp["lookAtVerticalUp"]),
    })
}

fn preset_v1(name: &str) -> Option<&'static str> {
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

fn build_expressions(gltf: &Value, master: &Value) -> Value {
    let material_index: HashMap<&str, usize> =
        gltf["materials"].as_array().into_iter().flatten().enumerate().filter_map(|(i, m)| m["name"].as_str().map(|n| (n, i))).collect();
    let (mut preset, mut custom) = (Map::new(), Map::new());
    for g in master["blendShapeGroups"].as_array().into_iter().flatten() {
        let v1 = g["presetName"].as_str().and_then(preset_v1);
        let Some(name) = v1.map(str::to_owned).or_else(|| g["name"].as_str().map(str::to_owned)) else { continue };
        let mut morphs = Vec::new();
        for b in g["binds"].as_array().into_iter().flatten() {
            let (Some(mesh), Some(index)) = (idx(&b["mesh"]), idx(&b["index"])) else { continue };
            for node in nodes_using_mesh(gltf, mesh) {
                morphs.push(json!({ "node": node, "index": index, "weight": 0.01 * num(&b["weight"], 100.0) }));
            }
        }
        let (mut colors, mut uvs) = (Vec::new(), Vec::new());
        for mv in g["materialValues"].as_array().into_iter().flatten() {
            let (Some(mat), Some(prop), Some(t)) = (mv["materialName"].as_str(), mv["propertyName"].as_str(), mv["targetValue"].as_array())
            else {
                continue;
            };
            let Some(&material) = material_index.get(mat) else { continue };
            let tv = |i: usize, d: f64| t.get(i).and_then(Value::as_f64).unwrap_or(d);
            if prop == "_MainTex_ST" {
                let (sx, sy, ox, oy) = (tv(0, 1.0), tv(1, 1.0), tv(2, 0.0), tv(3, 0.0));
                uvs.push(json!({ "material": material, "scale": [sx, sy], "offset": [ox, 1.0 - oy - sy] }));
                continue;
            }
            let kind = match prop {
                "_Color" => "color",
                "_EmissionColor" => "emissionColor",
                "_ShadeColor" => "shadeColor",
                "_RimColor" => "rimColor",
                "_OutlineColor" => "outlineColor",
                _ => continue,
            };
            colors.push(json!({ "material": material, "type": kind, "targetValue": [tv(0, 0.0), tv(1, 0.0), tv(2, 0.0), tv(3, 1.0)] }));
        }
        let e = json!({
            "isBinary": g["isBinary"].as_bool().unwrap_or(false),
            "morphTargetBinds": morphs,
            "materialColorBinds": colors,
            "textureTransformBinds": uvs,
            "overrideBlink": "none",
            "overrideLookAt": "none",
            "overrideMouth": "none",
        });
        let target = if v1.is_some() { &mut preset } else { &mut custom };
        target.entry(name).or_insert(e);
    }
    json!({ "preset": preset, "custom": custom })
}

// ---------------------------------------------------------------- spring bones

/// Append a 7 cm virtual tail under every leaf of every spring tree, like VRM 0.x
/// runtimes do implicitly. Returns leaf node → tail node.
fn add_virtual_tails(gltf: &mut Value, v0: &Value) -> HashMap<usize, usize> {
    let mut leaves = BTreeSet::new();
    for g in v0["secondaryAnimation"]["boneGroups"].as_array().into_iter().flatten() {
        for root in g["bones"].as_array().into_iter().flatten().filter_map(idx) {
            let mut stack = vec![root];
            while let Some(n) = stack.pop() {
                let kids = children(gltf, n);
                if kids.is_empty() {
                    leaves.insert(n);
                }
                stack.extend(kids);
            }
        }
    }
    let mut tails = HashMap::new();
    let Some(nodes) = gltf.get_mut("nodes").and_then(Value::as_array_mut) else { return tails };
    for leaf in leaves {
        let Some(node) = nodes.get(leaf) else { continue };
        let t = node["translation"].as_array().map_or([0.0, 0.0, 0.0], |t| [num(&t[0], 0.0), num(&t[1], 0.0), num(&t[2], 0.0)]);
        let len = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
        let dir = if len > 1e-6 { [t[0] / len, t[1] / len, t[2] / len] } else { [0.0, -1.0, 0.0] };
        let name = format!("{}_end", node["name"].as_str().unwrap_or("spring"));
        let tail = nodes.len();
        nodes.push(json!({ "name": name, "translation": [dir[0] * 0.07, dir[1] * 0.07, dir[2] * 0.07] }));
        let node = &mut nodes[leaf];
        if !node["children"].is_array() {
            node["children"] = json!([]);
        }
        if let Some(c) = node["children"].as_array_mut() {
            c.push(json!(tail));
        }
        tails.insert(leaf, tail);
    }
    tails
}

fn children(gltf: &Value, node: usize) -> Vec<usize> {
    gltf["nodes"][node]["children"].as_array().into_iter().flatten().filter_map(idx).collect()
}

fn build_spring_bone(gltf: &Value, v0: &Value, tails: &HashMap<usize, usize>) -> Value {
    let sa = &v0["secondaryAnimation"];
    let mut colliders = Vec::new();
    let mut groups = Vec::new();
    for g in sa["colliderGroups"].as_array().into_iter().flatten() {
        let node = idx(&g["node"]).unwrap_or(0);
        let mut members = Vec::new();
        for c in g["colliders"].as_array().into_iter().flatten() {
            members.push(colliders.len());
            colliders.push(json!({
                "node": node,
                "shape": { "sphere": { "offset": unity_vec(&c["offset"], [0.0; 3]), "radius": num(&c["radius"], 0.0) } },
            }));
        }
        groups.push(json!({ "colliders": members }));
    }
    let mut springs = Vec::new();
    for (gi, g) in sa["boneGroups"].as_array().into_iter().flatten().enumerate() {
        let gravity = if g["gravityDir"].is_object() { unity_vec(&g["gravityDir"], [0.0, -1.0, 0.0]) } else { json!([0.0, -1.0, 0.0]) };
        let joint = |node: usize| {
            json!({
                "node": node,
                "hitRadius": num(&g["hitRadius"], 0.02),
                "stiffness": num(&g["stiffiness"], 1.0),
                "gravityPower": num(&g["gravityPower"], 0.0),
                "gravityDir": gravity,
                "dragForce": num(&g["dragForce"], 0.4),
            })
        };
        let cg: Vec<usize> = g["colliderGroups"].as_array().into_iter().flatten().filter_map(idx).filter(|i| *i < groups.len()).collect();
        let center = idx(&g["center"]);
        let name = g["comment"].as_str().map_or_else(|| format!("spring{gi}"), str::to_owned);
        // Each root starts a chain; at a branch, the first child continues the chain
        // and every other child starts a new one.
        let mut starts: Vec<usize> = g["bones"].as_array().into_iter().flatten().filter_map(idx).collect();
        while let Some(start) = starts.pop() {
            let mut chain = vec![start];
            let mut cur = start;
            loop {
                let kids = children(gltf, cur);
                if let Some(&tail) = tails.get(&cur) {
                    chain.push(tail);
                    break;
                }
                let Some((&first, rest)) = kids.split_first() else { break };
                starts.extend(rest);
                chain.push(first);
                cur = first;
            }
            if chain.len() < 2 {
                continue;
            }
            let mut s = json!({ "name": name, "joints": chain.into_iter().map(joint).collect::<Vec<_>>(), "colliderGroups": cg });
            if let Some(c) = center {
                s["center"] = json!(c);
            }
            springs.push(s);
        }
    }
    json!({ "specVersion": "1.0", "colliders": colliders, "colliderGroups": groups, "springs": springs })
}

// ---------------------------------------------------------------- materials

fn convert_materials(gltf: &mut Value, v0: &Value) {
    let Some(props) = v0["materialProperties"].as_array() else { return };
    let queues = RenderQueues::new(props);
    let Some(mats) = gltf.get_mut("materials").and_then(Value::as_array_mut) else { return };
    for (i, p) in props.iter().enumerate() {
        let Some(m) = mats.get_mut(i) else { continue };
        let shader = p["shader"].as_str().unwrap_or("");
        if shader == "VRM/MToon" {
            mtoon(m, p, &queues);
        } else if shader.starts_with("VRM/Unlit") {
            unlit(m, p, &queues);
        }
    }
}

struct RenderQueues {
    transparent: HashMap<i64, i64>,
    transparent_zwrite: HashMap<i64, i64>,
}

fn transparency(p: &Value) -> (bool, bool) {
    let shader = p["shader"].as_str().unwrap_or("");
    let unlit_zw = shader == "VRM/UnlitTransparentZWrite";
    let transparent = p["keywordMap"].get("_ALPHABLEND_ON").is_some() || shader == "VRM/UnlitTransparent" || unlit_zw;
    let zwrite = p["floatProperties"]["_ZWrite"].as_f64() == Some(1.0) || unlit_zw;
    (transparent, zwrite)
}

impl RenderQueues {
    fn new(props: &[Value]) -> Self {
        let (mut t, mut tz) = (BTreeSet::new(), BTreeSet::new());
        for p in props {
            let (transparent, zwrite) = transparency(p);
            if let (true, Some(q)) = (transparent, p["renderQueue"].as_i64()) {
                if zwrite {
                    tz.insert(q)
                } else {
                    t.insert(q)
                };
            }
        }
        let n = i64::try_from(t.len()).unwrap_or(i64::MAX);
        let transparent = t.into_iter().zip(0i64..).map(|(q, i)| (q, (i - n + 1).clamp(-9, 0))).collect();
        let transparent_zwrite = tz.into_iter().zip(0i64..).map(|(q, i)| (q, i.clamp(0, 9))).collect();
        Self { transparent, transparent_zwrite }
    }

    fn offset(&self, p: &Value) -> i64 {
        let (transparent, zwrite) = transparency(p);
        let Some(q) = p["renderQueue"].as_i64().filter(|_| transparent) else { return 0 };
        let map = if zwrite { &self.transparent_zwrite } else { &self.transparent };
        map.get(&q).copied().unwrap_or(0)
    }
}

fn tex(p: &Value, key: &str, transform: &Value) -> Option<Value> {
    let i = idx(&p["textureProperties"][key])?;
    let mut t = json!({ "index": i });
    if !transform.is_null() {
        t["extensions"] = json!({ "KHR_texture_transform": transform });
    }
    Some(t)
}

fn texture_transform(p: &Value) -> Value {
    let Some(t) = p["vectorProperties"]["_MainTex"].as_array() else { return Value::Null };
    let g = |i: usize, d: f64| t.get(i).and_then(Value::as_f64).unwrap_or(d);
    let (ox, oy, sx, sy) = (g(0, 0.0), g(1, 0.0), g(2, 1.0), g(3, 1.0));
    json!({ "offset": [ox, 1.0 - sy - oy], "scale": [sx, sy] })
}

fn color(p: &Value, key: &str, default: &[f64], alpha_linear: bool) -> Vec<f64> {
    let v: Vec<f64> =
        p["vectorProperties"][key].as_array().map_or_else(|| default.to_vec(), |a| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect());
    v.into_iter().enumerate().map(|(i, c)| if alpha_linear && i == 3 { c } else { gamma_eotf(c) }).collect()
}

fn set_opt(o: &mut Value, k: &str, v: Option<Value>) {
    if let Some(v) = v {
        o[k] = v;
    }
}

fn mtoon(m: &mut Value, p: &Value, queues: &RenderQueues) {
    let f = |k: &str, d: f64| num(&p["floatProperties"][k], d);
    let kw = |k: &str| p["keywordMap"][k].as_bool().unwrap_or(false);
    let (is_transparent, cutoff) = (kw("_ALPHABLEND_ON"), kw("_ALPHATEST_ON"));
    let tt = texture_transform(p);
    let base = color(p, "_Color", &[1.0, 1.0, 1.0, 1.0], true);
    let mut shift = f("_ShadeShift", 0.0);
    let mut toony = f("_ShadeToony", 0.9);
    toony += (1.0 - toony) * (0.5 + 0.5 * shift);
    shift = -shift - (1.0 - toony);
    let gi = f("_IndirectLightIntensity", 0.1);
    let outline_mode = match f("_OutlineWidthMode", 0.0).round() {
        x if (x - 1.0).abs() < f64::EPSILON => "worldCoordinates",
        x if (x - 2.0).abs() < f64::EPSILON => "screenCoordinates",
        _ => "none",
    };
    let outline_lighting = if (f("_OutlineColorMode", 0.0) - 1.0).abs() < f64::EPSILON { f("_OutlineLightingMix", 1.0) } else { 0.0 };
    let mut ext = json!({
        "specVersion": "1.0",
        "transparentWithZWrite": is_transparent && (f("_ZWrite", 0.0) - 1.0).abs() < f64::EPSILON,
        "renderQueueOffsetNumber": queues.offset(p),
        "shadeColorFactor": &color(p, "_ShadeColor", &[0.97, 0.81, 0.86, 1.0], false)[..3],
        "shadingShiftFactor": shift,
        "shadingToonyFactor": toony,
        "giEqualizationFactor": 1.0 - gi,
        "rimLightingMixFactor": f("_RimLightingMix", 0.0),
        "parametricRimColorFactor": &color(p, "_RimColor", &[0.0, 0.0, 0.0, 1.0], false)[..3],
        "parametricRimFresnelPowerFactor": f("_RimFresnelPower", 1.0),
        "parametricRimLiftFactor": f("_RimLift", 0.0),
        "outlineWidthMode": outline_mode,
        "outlineWidthFactor": 0.01 * f("_OutlineWidth", 0.0),
        "outlineColorFactor": &color(p, "_OutlineColor", &[0.0, 0.0, 0.0], false)[..3],
        "outlineLightingMixFactor": outline_lighting,
        "uvAnimationScrollXSpeedFactor": f("_UvAnimScrollX", 0.0),
        "uvAnimationScrollYSpeedFactor": -f("_UvAnimScrollY", 0.0),
        "uvAnimationRotationSpeedFactor": f("_UvAnimRotation", 0.0),
    });
    set_opt(&mut ext, "shadeMultiplyTexture", tex(p, "_ShadeTexture", &tt));
    if let Some(i) = idx(&p["textureProperties"]["_SphereAdd"]) {
        ext["matcapTexture"] = json!({ "index": i });
        ext["matcapFactor"] = json!([1.0, 1.0, 1.0]);
    }
    set_opt(&mut ext, "rimMultiplyTexture", tex(p, "_RimTexture", &tt));
    set_opt(&mut ext, "outlineWidthMultiplyTexture", tex(p, "_OutlineWidthTexture", &tt));
    set_opt(&mut ext, "uvAnimationMaskTexture", tex(p, "_UvAnimMaskTexture", &tt));

    let mut pbr = json!({ "baseColorFactor": base, "metallicFactor": 0.0, "roughnessFactor": 1.0 });
    set_opt(&mut pbr, "baseColorTexture", tex(p, "_MainTex", &tt));
    m["pbrMetallicRoughness"] = pbr;
    if let Some(mut n) = tex(p, "_BumpMap", &tt) {
        n["scale"] = json!(f("_BumpScale", 1.0));
        m["normalTexture"] = n;
    } else if let Some(o) = m.as_object_mut() {
        o.remove("normalTexture");
    }
    m["emissiveFactor"] = json!(&color(p, "_EmissionColor", &[0.0, 0.0, 0.0, 1.0], false)[..3]);
    if let Some(e) = tex(p, "_EmissionMap", &tt) {
        m["emissiveTexture"] = e;
    }
    m["alphaMode"] = json!(if is_transparent {
        "BLEND"
    } else if cutoff {
        "MASK"
    } else {
        "OPAQUE"
    });
    if cutoff {
        m["alphaCutoff"] = json!(f("_Cutoff", 0.5));
    }
    m["doubleSided"] = json!(f("_CullMode", 2.0) == 0.0);
    m["extensions"] = json!({ "VRMC_materials_mtoon": ext });
}

fn unlit(m: &mut Value, p: &Value, queues: &RenderQueues) {
    let shader = p["shader"].as_str().unwrap_or("");
    let zw = shader == "VRM/UnlitTransparentZWrite";
    let transparent = shader == "VRM/UnlitTransparent" || zw;
    let cutoff = shader == "VRM/UnlitCutout";
    let tt = texture_transform(p);
    let base = color(p, "_Color", &[1.0, 1.0, 1.0, 1.0], false);
    let base_tex = tex(p, "_MainTex", &tt);
    let mut ext = json!({
        "specVersion": "1.0",
        "transparentWithZWrite": zw,
        "renderQueueOffsetNumber": queues.offset(p),
        "shadeColorFactor": &base[..3],
    });
    set_opt(&mut ext, "shadeMultiplyTexture", base_tex.clone());
    let mut pbr = json!({ "baseColorFactor": base, "metallicFactor": 0.0, "roughnessFactor": 1.0 });
    set_opt(&mut pbr, "baseColorTexture", base_tex);
    m["pbrMetallicRoughness"] = pbr;
    m["alphaMode"] = json!(if transparent {
        "BLEND"
    } else if cutoff {
        "MASK"
    } else {
        "OPAQUE"
    });
    if cutoff {
        m["alphaCutoff"] = json!(num(&p["floatProperties"]["_Cutoff"], 0.5));
    }
    m["extensions"] = json!({ "VRMC_materials_mtoon": ext });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-triangle VRM 0.x with a node, a spring tree and an `MToon` material.
    fn tiny_vrm0() -> Vec<u8> {
        let mut bin = Vec::new();
        for v in [1.0f32, 2.0, 3.0, -1.0, 0.0, 4.0, 0.5, 1.0, -2.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let gltf = json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": 36 }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-1.0, 0.0, -2.0], "max": [1.0, 2.0, 4.0] }],
            "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "material": 0 }] }],
            "materials": [{ "name": "skin" }],
            "nodes": [
                { "name": "hips", "translation": [0.1, 1.0, 0.2], "rotation": [0.1, 0.2, 0.3, 0.9], "children": [1, 2] },
                { "name": "hair", "translation": [0.0, -0.1, 0.05], "children": [3, 4] },
                { "name": "body", "mesh": 0 },
                { "name": "hairA", "translation": [0.0, -0.1, 0.0] },
                { "name": "hairB", "translation": [0.0, -0.1, 0.0] }
            ],
            "scenes": [{ "nodes": [0] }],
            "extensionsUsed": ["VRM"],
            "extensions": { "VRM": {
                "meta": { "title": "Tiny", "author": "me", "allowedUserName": "Everyone" },
                "humanoid": { "humanBones": [{ "bone": "hips", "node": 0 }, { "bone": "leftThumbProximal", "node": 1 }] },
                "firstPerson": { "firstPersonBoneOffset": { "x": 0.01, "y": 0.06, "z": 0.02 }, "lookAtTypeName": "Bone",
                                 "meshAnnotations": [{ "mesh": 0, "firstPersonFlag": "Both" }] },
                "blendShapeMaster": { "blendShapeGroups": [
                    { "presetName": "joy", "name": "Joy", "binds": [{ "mesh": 0, "index": 2, "weight": 50 }] },
                    { "presetName": "unknown", "name": "Wink" }
                ] },
                "secondaryAnimation": {
                    "colliderGroups": [{ "node": 0, "colliders": [{ "offset": { "x": 0.1, "y": 0.2, "z": 0.3 }, "radius": 0.05 }] }],
                    "boneGroups": [{ "bones": [1], "stiffiness": 0.7, "gravityPower": 0.1, "colliderGroups": [0], "center": -1 }]
                },
                "materialProperties": [{ "shader": "VRM/MToon", "renderQueue": 2000,
                    "floatProperties": { "_ShadeToony": 0.9, "_OutlineWidthMode": 1, "_OutlineWidth": 0.2 },
                    "vectorProperties": { "_Color": [1.0, 0.5, 0.25, 1.0] }, "textureProperties": {}, "keywordMap": {} }]
            } }
        });
        write_glb(&gltf, &bin).unwrap()
    }

    #[test]
    fn converts_vrm0_to_vrm1() {
        let out = convert(&tiny_vrm0()).unwrap();
        assert!(out.was_vrm0);
        assert_eq!(out.title, "Tiny");
        let (g, bin) = read_glb(&out.bytes).unwrap();
        let f = |i: usize| f32::from_le_bytes(bin[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([f(0), f(1), f(2)], [-1.0, 2.0, -3.0], "vertices rotate 180° about Y");
        assert_eq!(g["accessors"][0]["min"], json!([-1.0, 0.0, -4.0]));
        assert_eq!(g["accessors"][0]["max"], json!([1.0, 2.0, 2.0]));
        assert_eq!(g["nodes"][0]["translation"], json!([-0.1, 1.0, -0.2]));
        assert_eq!(g["nodes"][0]["rotation"], json!([-0.1, 0.2, -0.3, 0.9]));

        let vrm = &g["extensions"]["VRMC_vrm"];
        assert!(g["extensions"].get("VRM").is_none());
        assert_eq!(vrm["humanoid"]["humanBones"]["leftThumbMetacarpal"]["node"], 1);
        assert_eq!(vrm["expressions"]["preset"]["happy"]["morphTargetBinds"][0], json!({ "node": 2, "index": 2, "weight": 0.5 }));
        assert!(vrm["expressions"]["custom"]["Wink"].is_object());
        assert_eq!(vrm["lookAt"]["offsetFromHeadBone"], json!([-0.01, 0.06, 0.02]));
        assert_eq!(vrm["firstPerson"]["meshAnnotations"][0], json!({ "node": 2, "type": "both" }));

        let sb = &g["extensions"]["VRMC_springBone"];
        assert_eq!(sb["colliders"][0]["shape"]["sphere"]["offset"], json!([-0.1, 0.2, 0.3]));
        let springs = sb["springs"].as_array().unwrap();
        assert_eq!(springs.len(), 2, "a branch splits into two chains");
        let mut lens: Vec<usize> = springs.iter().map(|s| s["joints"].as_array().unwrap().len()).collect();
        lens.sort_unstable();
        assert_eq!(lens, [2, 3], "hair → hairA → tail, and the side branch hairB → tail");
        for s in springs {
            let joints = s["joints"].as_array().unwrap();
            let tail = idx(&joints.last().unwrap()["node"]).unwrap();
            assert!(g["nodes"][tail]["name"].as_str().unwrap().ends_with("_end"));
            assert!(s.get("center").is_none(), "center -1 means none");
        }

        let mt = &g["materials"][0];
        assert_eq!(mt["extensions"]["VRMC_materials_mtoon"]["outlineWidthMode"], "worldCoordinates");
        assert!((mt["pbrMetallicRoughness"]["baseColorFactor"][1].as_f64().unwrap() - gamma_eotf(0.5)).abs() < 1e-9);
        assert!(g["extensionsUsed"].as_array().unwrap().iter().all(|e| e != "VRM"));
    }

    #[test]
    fn prunes_unused_morph_targets() {
        let mut g = json!({
            "meshes": [{ "primitives": [{ "targets": [{"POSITION": 1}, {"POSITION": 2}, {"POSITION": 3}] },
                                         { "targets": [{"POSITION": 4}, {"POSITION": 5}, {"POSITION": 6}] }],
                         "weights": [0.0, 0.1, 0.2], "extras": { "targetNames": ["a", "b", "c"] } },
                       { "primitives": [{ "targets": [{"POSITION": 7}] }] }],
            "nodes": [{ "mesh": 0 }, { "mesh": 1 }],
            "extensions": { "VRMC_vrm": { "expressions": { "preset": { "happy": { "morphTargetBinds": [{ "node": 0, "index": 2, "weight": 1.0 }] } } } } }
        });
        assert!(slim_morphs(&mut g));
        assert_eq!(g["meshes"][0]["primitives"][1]["targets"], json!([{"POSITION": 6}]));
        assert_eq!(g["meshes"][0]["weights"], json!([0.2]));
        assert_eq!(g["meshes"][0]["extras"]["targetNames"], json!(["c"]));
        assert!(g["meshes"][1]["primitives"][0].get("targets").is_none(), "unbound targets are dropped");
        assert_eq!(g["extensions"]["VRMC_vrm"]["expressions"]["preset"]["happy"]["morphTargetBinds"][0]["index"], 0);
        assert!(!slim_morphs(&mut g), "second pass is a no-op");
    }

    #[test]
    fn passes_vrm1_through() {
        let gltf = json!({ "asset": { "version": "2.0" }, "extensions": { "VRMC_vrm": { "meta": { "name": "One" } } } });
        let glb = write_glb(&gltf, &[]).unwrap();
        let out = convert(&glb).unwrap();
        assert!(!out.was_vrm0);
        assert_eq!(out.bytes, glb);
    }

    #[test]
    fn rejects_non_vrm() {
        assert!(convert(b"not a glb").is_err());
        let glb = write_glb(&json!({ "asset": { "version": "2.0" } }), &[]).unwrap();
        assert!(convert(&glb).is_err());
    }
}
