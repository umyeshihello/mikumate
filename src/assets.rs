//! Bundled assets are compiled into the executable: the release is a single
//! self-contained binary with no `assets/` folder to lose.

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

/// Hips height at the end of the sit clip as a fraction of its rest height.
///
/// VRMA retargeting scales hips translation by the model/clip hips-height ratio, so the
/// fraction carries over to any model.
#[must_use]
pub fn sit_hips_ratio(sit: &vrm::VrmAnimation) -> Option<f32> {
    let track = sit.translation.get(&vrm::HumanBone::Hips)?;
    let last_y = *track.values.get(track.values.len().checked_sub(2)?)?;
    let rest = sit.rest_hips_position.y;
    (rest > 0.1).then(|| (last_y / rest).clamp(0.2, 1.0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sit_clip_lowers_hips() {
        let sit = super::ANIMS.iter().find(|a| a.0 == "sit").unwrap().2;
        let anim = vrm::load_vrma(sit).unwrap().remove(0);
        let r = super::sit_hips_ratio(&anim).expect("sit clip has a hips track");
        assert!((0.2..0.9).contains(&r), "ratio {r}");
    }
}
