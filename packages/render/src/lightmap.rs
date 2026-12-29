//! The light that the game computed for a map, on the surfaces that it did so for.

use std::collections::HashMap;

use anyhow::{Result, ensure};
use gearbox_gbx::map::Lightmap;
use image::ImageFormat;

use crate::air_light::AirGrid;

/// What a surface scatters of the light in the pictures. Fits the shade, the light of lamps and the sun on
/// the roads of three maps in the game.
pub const SCATTERED: f32 = 0.4;

/// The pictures of the light, all with the same size.
pub struct LightPictures {
    pub size: [u32; 2],
    /// Eight bits for red, green, blue and nothing in every texel, one picture after the other.
    pub texels: Vec<u8>,
    /// The light of the brightest texels.
    pub scales: [f32; 2],
    pub air: Option<AirGrid>,
}

impl LightPictures {
    pub const LAYERS: u32 = 2;

    pub fn new(light: &Lightmap) -> Result<Self> {
        let picture = |file: &[u8]| image::load_from_memory_with_format(file, ImageFormat::WebP);
        let [around, lamps] = &light.pictures;
        let (around, lamps) = (picture(around)?.into_rgba8(), picture(lamps)?.into_rgba8());
        ensure!(around.dimensions() == lamps.dimensions(), "pictures of different sizes");
        Ok(Self {
            size: around.dimensions().into(),
            texels: [around.into_raw(), lamps.into_raw()].concat(),
            scales: light.scales.map(|scale| scale * SCATTERED),
            air: light.air.as_ref().and_then(|air| AirGrid::new(air).ok()),
        })
    }
}

/// Where each mesh of each block or item is in the pictures: the corner, then the size, both from 0 to 1.
pub fn places(light: &Lightmap) -> HashMap<[u32; 2], [f32; 4]> {
    let part = |texels: u16, side: usize| f32::from(texels) / light.size[side] as f32;
    let has_light = light.patches.iter().filter(|patch| !patch.size.contains(&0));
    let place = |patch: &gearbox_gbx::map::Patch| {
        let ([x, y], [width, height]) = (patch.corner, patch.size);
        [part(x, 0), part(y, 1), part(width, 0), part(height, 1)]
    };
    has_light.map(|patch| ([patch.object, patch.mesh], place(patch))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_gbx::map::Patch;

    #[test]
    fn leaves_out_meshes_without_light() {
        let patch = |mesh, size| Patch { object: 3, mesh, corner: [512, 256], size };
        let light = Lightmap {
            size: [2048, 1024],
            patches: vec![patch(0, [1024, 512]), patch(1, [0, 0])],
            ..Lightmap::default()
        };
        assert_eq!(places(&light), HashMap::from([([3, 0], [0.25, 0.25, 0.5, 0.5])]));
    }
}
