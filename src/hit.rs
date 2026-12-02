//! Pixel-exact hit testing for click-through.
//!
//! The Electron build read the alpha of the rendered pixel under the cursor. Reading
//! back the whole window every frame would be far too slow, so a second camera renders
//! only a 64×64 px patch of the scene centred on the cursor into a tiny texture, which
//! is read back asynchronously (64 px × 4 bytes = one 256-byte aligned row, so the data
//! needs no unpadding). Opaque pixels near the centre mean "over the character".

use crate::mascot::{CursorPos, HitState, Mate, Screen};
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::prelude::*;
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{TextureFormat, TextureUsages};

const PATCH: u32 = 64;

#[derive(Component)]
pub struct HitCamera;

/// Latest alpha patch, row-major from the top-left.
#[derive(Resource, Default)]
pub struct HitPatch(pub Vec<u8>);

pub fn setup(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let mut image = Image::new_target_texture(PATCH, PATCH, TextureFormat::Rgba8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let handle = images.add(image);
    commands.spawn((
        HitCamera,
        Camera3d::default(),
        Camera { order: -1, clear_color: ClearColorConfig::Custom(Color::NONE), ..default() },
        RenderTarget::Image(handle.clone().into()),
        Msaa::Off,
        Projection::Orthographic(OrthographicProjection {
            near: -50.0,
            far: 50.0,
            scaling_mode: ScalingMode::Fixed { width: 0.3, height: 0.3 },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(0.0, 0.0, 10.0),
    ));
    commands.spawn(Readback::texture(handle)).observe(|trigger: On<ReadbackComplete>, mut patch: ResMut<HitPatch>| {
        patch.0.clone_from(&trigger.data);
    });
}

/// Centre the patch camera on the cursor (metres; one patch pixel = one screen pixel).
pub fn follow_cursor(
    mate: Res<Mate>,
    screen: Res<Screen>,
    cursor: Res<CursorPos>,
    mut q: Query<(&mut Transform, &mut Projection), With<HitCamera>>,
) {
    let Ok((mut t, mut proj)) = q.single_mut() else { return };
    let Some(c) = cursor.0 else { return };
    let ppm = mate.ppm;
    t.translation = Vec3::new(c.x / ppm, (screen.h - c.y) / ppm, 10.0);
    if let Projection::Orthographic(o) = proj.as_mut() {
        #[allow(clippy::cast_precision_loss)]
        let side = PATCH as f32 / ppm;
        set_fixed(o, side, side);
    }
}

/// Set a fixed orthographic size, touching the projection only when it changes.
pub fn set_fixed(o: &mut OrthographicProjection, width: f32, height: f32) {
    let same =
        matches!(o.scaling_mode, ScalingMode::Fixed { width: w, height: h } if (w - width).abs() < 1e-5 && (h - height).abs() < 1e-5);
    if !same {
        o.scaling_mode = ScalingMode::Fixed { width, height };
    }
}

/// Sample a small cross so thin hair strands are still grabbable.
#[must_use]
pub fn opaque_near_centre(patch: &[u8]) -> bool {
    let w = PATCH as usize;
    let c = w / 2;
    [(0i32, 0i32), (3, 0), (-3, 0), (0, 3), (0, -3)].iter().any(|&(dx, dy)| {
        let (Some(x), Some(y)) = (c.checked_add_signed(dx as isize), c.checked_add_signed(dy as isize)) else { return false };
        patch.get((y * w + x) * 4 + 3).is_some_and(|a| *a > 20)
    })
}

pub fn evaluate(patch: Res<HitPatch>, cursor: Res<CursorPos>, screen: Res<Screen>, mut hit: ResMut<HitState>) {
    let inside = cursor.0.is_some_and(|c| c.x >= 0.0 && c.y >= 0.0 && c.x < screen.w && c.y < screen.h);
    let over = inside && opaque_near_centre(&patch.0);
    if hit.over_char != over {
        hit.over_char = over;
    }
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
