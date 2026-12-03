//! Bundled assets are compiled into the executable: the release is a single
//! self-contained binary with no `assets/` folder to lose.

macro_rules! anim {
    ($key:literal, $file:literal) => {
        ($key, $file, include_bytes!(concat!("../assets/anims/", $file)) as &[u8])
    };
}

/// Behaviour name → bundled `.vrma` clip. A name can have several clips; one is picked
/// at random each time. `miku/` holds the Hatsune Miku pack; walking, dancing and the
/// flips are free clips from shapeweld.com (the pack has none).
///
/// The reaction clips keep the roles Desktop Mate gives them (its animator states:
/// `f1`/`g1` poked standing/sitting, `d3`/`e3` head-patted standing/sitting, `c1` held up).
pub const ANIMS: [(&str, &str, &[u8]); 24] = [
    anim!("idle", "miku/a1.vrma"),
    anim!("picked", "miku/f1.vrma"),
    anim!("picked_sit", "miku/g1.vrma"),
    anim!("stroked", "miku/d3.vrma"),
    anim!("stroked_sit", "miku/e3.vrma"),
    anim!("dangle", "miku/c1.vrma"),
    anim!("wave", "miku/c1.vrma"),
    anim!("catwalk", "miku/a4.vrma"),
    anim!("happy", "miku/a6.vrma"),
    anim!("bow", "miku/a8.vrma"),
    anim!("bashful", "miku/a2.vrma"),
    anim!("sit", "miku/b1.vrma"),
    anim!("sit", "miku/b3.vrma"),
    anim!("sit", "miku/b8.vrma"),
    anim!("sit", "miku/b10.vrma"),
    anim!("sit", "miku/b11.vrma"),
    anim!("sit", "miku/b12.vrma"),
    anim!("sit", "miku/b13.vrma"),
    anim!("walk", "Standard_Walk.vrma"),
    anim!("samba", "samba_dancing.vrma"),
    anim!("wavedance", "Male_WaveDance.vrma"),
    anim!("uprock", "Bboy_Uprock.vrma"),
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
    (rest > 0.1).then(|| (last_y / rest).clamp(0.05, 1.0))
}

/// The sit clip starts already seated (a seated loop rather than a sit-down motion).
#[must_use]
pub fn starts_seated(sit: &vrm::VrmAnimation) -> bool {
    let rest = sit.rest_hips_position.y;
    sit.translation.get(&vrm::HumanBone::Hips).and_then(|t| t.values.get(1)).is_some_and(|y| rest > 0.1 && *y / rest < 0.5)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sit_clip_lowers_hips() {
        let sit = super::ANIMS.iter().find(|a| a.0 == "sit").unwrap().2;
        let anim = vrm::load_vrma(sit).unwrap().remove(0);
        let r = super::sit_hips_ratio(&anim).expect("sit clip has a hips track");
        assert!((0.05..0.9).contains(&r), "ratio {r}");
        assert!(super::starts_seated(&anim));
    }
}
