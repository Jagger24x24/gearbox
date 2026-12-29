//! What the graphics card needs to draw the stars and the moon.

use bytemuck::{Pod, Zeroable};
use gearbox_packs::visual::NightSky;

/// The input of `vs_sky_sprite` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct RawSkySprite {
    direction: [f32; 3],
    /// At a distance of one.
    width: f32,
    light: f32,
}

impl RawSkySprite {
    pub const ATTRIBUTES: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32];

    pub fn stars(night: &NightSky) -> Vec<Self> {
        let sprite = |star: &gearbox_packs::visual::Star| Self {
            direction: star.direction,
            width: star.width,
            light: night.star_light,
        };
        night.stars.iter().map(sprite).collect()
    }

    pub fn moon(night: &NightSky, direction: [f32; 3]) -> Self {
        Self { direction, width: night.moon_width, light: night.moon_light }
    }
}
