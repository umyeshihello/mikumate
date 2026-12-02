//! Bundled assets live inside the executable and are served to Bevy through an
//! in-memory `mem://` asset source, together with the (converted) user model.
//! The release is a single self-contained binary: no `assets/` folder to lose.

use bevy::asset::io::AssetSourceBuilder;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::prelude::*;
use serde_json::Value;
use std::path::Path;

#[derive(Resource, Clone)]
pub struct MemDir(pub Dir);

/// Which behaviour clip a VRMA entity is.
#[derive(Component, Clone, Copy)]
pub struct AnimKey;

macro_rules! anim {
    ($key:literal, $file:literal) => {
        ($key, $file, include_bytes!(concat!("../assets/anims/", $file)) as &[u8])
    };
}

/// Behaviour name → bundled `.vrma` clip (free clips from shapeweld.com).
pub const ANIMS: [(&str, &str, &[u8]); 15] = [
    anim!("idle", "Male_Idle.vrma"),
    anim!("idle2", "Male_HappyIdle.vrma"),
    anim!("catwalk", "Catwalk_Idle.vrma"),
    anim!("walk", "Standard_Walk.vrma"),
    anim!("happy", "Happy.vrma"),
    anim!("wave", "Wave.vrma"),
    anim!("bow", "Bow.vrma"),
    anim!("sit", "Sit_Down.vrma"),
    anim!("bashful", "Bashful.vrma"),
    anim!("samba", "samba_dancing.vrma"),
    anim!("wavedance", "Male_WaveDance.vrma"),
    anim!("uprock", "Bboy_Uprock.vrma"),
    anim!("breakdance", "Male_Breakdance.vrma"),
    anim!("flip", "Backflip.vrma"),
    anim!("runflip", "Male_Run2Flip.vrma"),
];

pub const FONT: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub const ICON_PNG: &[u8] = include_bytes!("../assets/icons/icon.png");

/// Register the `mem://` source. Must run before `DefaultPlugins` (`AssetPlugin`).
pub fn register(app: &mut App) {
    let dir = Dir::default();
    for (_, file, bytes) in ANIMS {
        dir.insert_asset(&Path::new("anims").join(file), bytes.to_vec());
    }
    let reader_dir = dir.clone();
    app.register_asset_source("mem", AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: reader_dir.clone() })));
    app.insert_resource(MemDir(dir));
}

/// Hips height at the end of the sit clip as a fraction of its rest height.
///
/// Electron sampled the clip's last frame at load; reading the clip's hips track
/// directly gives the same number without a render-time round trip. VRMA retargeting
/// scales hips translation by the model/clip hips-height ratio, so the fraction carries
/// over to any model.
#[must_use]
pub fn sit_hips_ratio() -> Option<f32> {
    let bytes = ANIMS.iter().find(|a| a.0 == "sit")?.2;
    let (gltf, bin) = crate::vrm0::read_glb(bytes).ok()?;
    let idx = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok());
    let hips = idx(&gltf["extensions"]["VRMC_vrm_animation"]["humanoid"]["humanBones"]["hips"]["node"])?;
    // Rest height: sum of translations from the root down to the hips.
    let mut parent = std::collections::HashMap::new();
    for (i, n) in gltf["nodes"].as_array()?.iter().enumerate() {
        for c in n["children"].as_array().into_iter().flatten().filter_map(idx) {
            parent.insert(c, i);
        }
    }
    let (mut rest_y, mut cur) = (0.0f64, Some(hips));
    while let Some(n) = cur {
        rest_y += gltf["nodes"][n]["translation"][1].as_f64().unwrap_or(0.0);
        cur = parent.get(&n).copied();
    }
    let anim = &gltf["animations"][0];
    let channel =
        anim["channels"].as_array()?.iter().find(|c| idx(&c["target"]["node"]) == Some(hips) && c["target"]["path"] == "translation")?;
    let acc = &gltf["accessors"][idx(&anim["samplers"][idx(&channel["sampler"])?]["output"])?];
    let view = &gltf["bufferViews"][idx(&acc["bufferView"])?];
    let count = idx(&acc["count"])?;
    let stride = idx(&view["byteStride"]).unwrap_or(12);
    let at = idx(&view["byteOffset"]).unwrap_or(0) + idx(&acc["byteOffset"]).unwrap_or(0) + (count - 1) * stride + 4;
    let last_y = f32::from_le_bytes(bin.get(at..at + 4)?.try_into().ok()?);
    #[allow(clippy::cast_possible_truncation)]
    let rest = rest_y as f32;
    (rest > 0.1).then(|| (last_y / rest).clamp(0.2, 1.0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sit_clip_lowers_hips() {
        let r = super::sit_hips_ratio().expect("sit clip has a hips track");
        assert!((0.2..0.9).contains(&r), "ratio {r}");
    }
}
