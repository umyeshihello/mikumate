//! Pixel-exact hit testing for click-through.
//!
//! The Electron build read the alpha of the rendered pixel under the cursor. Reading
//! back the whole window every frame would be far too slow, so the renderer draws only a
//! 64×64 px patch of the scene centred on the cursor into a tiny texture and reads it
//! back asynchronously (64 px × 4 bytes = one 256-byte aligned row, so the data needs no
//! unpadding). Opaque pixels near the centre mean "over the character".

use crate::desktop::Desktop;
use glam::Vec2;

pub const PATCH: u32 = 64;

/// Sample a small cross so thin hair strands are still grabbable.
#[must_use]
pub fn opaque_near_centre(patch: &[u8]) -> bool {
    let w = PATCH as usize;
    let c = w / 2;
    [(0isize, 0isize), (3, 0), (-3, 0), (0, 3), (0, -3)].iter().any(|&(dx, dy)| {
        let (Some(x), Some(y)) = (c.checked_add_signed(dx), c.checked_add_signed(dy)) else { return false };
        patch.get((y * w + x) * 4 + 3).is_some_and(|a| *a > 20)
    })
}

/// Over the character: the cursor is on a display and the patch is opaque at its centre.
#[must_use]
pub fn over_character(patch: &[u8], cursor: Option<Vec2>, desk: &Desktop) -> bool {
    cursor.is_some_and(|c| desk.at(c).is_some()) && opaque_near_centre(patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_cross_sampling() {
        let w = PATCH as usize;
        let mut p = vec![0u8; w * w * 4];
        assert!(!opaque_near_centre(&p));
        p[(w / 2 * w + w / 2 + 3) * 4 + 3] = 255;
        assert!(opaque_near_centre(&p));
        assert!(!opaque_near_centre(&[]));
    }
}
