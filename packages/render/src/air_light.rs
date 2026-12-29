//! The light in the air that the game computed for a map, for cars and whatever else moves.

use std::f32::consts::PI;

use anyhow::{Context, Result, ensure};
use gearbox_gbx::map::{AirBlock, AirLight};
use glam::{UVec3, Vec3};
use image::{ImageFormat, RgbaImage};

use crate::lightmap::SCATTERED;

/// How much more of this light cars scatter than the ground does of its own, as measured in the game.
const ON_CARS: f32 = 2.0;
/// Darker points lie in walls or in the ground.
const DARKEST: u8 = 8;
/// More metres than this between the ends of a map's grid are a mistake.
const LARGEST: f32 = 16384.0;

/// A grid of points with the mean light around, then the same grid with how much more of it comes from above
/// than from below, then with the light of lamps.
pub struct AirGrid {
    pub size: UVec3,
    /// The first point, and the metres between two.
    pub corner: Vec3,
    pub step: Vec3,
    /// Red, green, blue, and whether the point is in the open. The grids follow each other along z.
    pub texels: Vec<[u8; 4]>,
    /// The light of the brightest texels in each grid.
    pub scales: [f32; Self::GRIDS],
}

impl AirGrid {
    pub const GRIDS: usize = 3;

    pub fn new(air: &AirLight) -> Result<Self> {
        let picture = |file: &Vec<u8>| -> Result<RgbaImage> {
            Ok(image::load_from_memory_with_format(file, ImageFormat::WebP)?.into_rgba8())
        };
        let [around, open, upward, lamps] = air.pictures.each_ref().map(picture);
        let (open, pictures) = (open?, [around?, upward?, lamps?]);

        let step = air.blocks.first().context("no light in the air")?.step;
        ensure!(air.blocks.iter().all(|block| block.step == step), "uneven light in the air");
        let step = Vec3::from(step);
        ensure!(step.min_element() > 0.0, "points of light in one place");
        let ends = |block: &AirBlock| [place(block, block.low), place(block, block.high)];
        let corner = air.blocks.iter().map(|block| ends(block)[0]).fold(Vec3::INFINITY, Vec3::min);
        let end = air.blocks.iter().map(|block| ends(block)[1]).fold(Vec3::NEG_INFINITY, Vec3::max);
        ensure!((end - corner).max_element() < LARGEST, "light in the air over {:?} metres", end - corner);
        let size = ((end - corner) / step).round().as_uvec3();

        let grid = size.element_product() as usize;
        let mut texels = vec![[0; 4]; grid * Self::GRIDS];
        let layers =
            air.blocks.iter().flat_map(|block| (block.low[1]..block.high[1]).map(move |y| (block, y)));
        for ((block, y), layer) in layers.zip(&air.layers) {
            let Some([left, top]) = *layer else { continue };
            let first = ((place(block, [block.low[0], y, block.low[2]]) - corner) / step).round().as_uvec3();
            let [width, _, depth] = block.size();
            ensure!(
                left + width <= open.width() && top + depth <= open.height(),
                "a layer beside the picture"
            );
            for (x, z) in (0..depth).flat_map(|z| (0..width).map(move |x| (x, z))) {
                let color = |picture: &RgbaImage| picture.get_pixel(left + x, top + z).0;
                let is_open =
                    [color(&pictures[0]), color(&open)].iter().any(|c| c[..3].iter().any(|&c| c > DARKEST));
                // Blocks share the points at their edges.
                if !is_open {
                    continue;
                }
                let at = ((first.z + z) * size.y + first.y) * size.x + first.x + x;
                for (k, picture) in pictures.iter().enumerate() {
                    texels[at as usize + k * grid] = color(picture);
                }
            }
        }
        let [around, upward, lamps] = air.scales;
        // A side of a car gets on average a quarter of the light through a point, which the game keeps for
        // lamps divided by the whole sphere.
        let scales = [around, upward, lamps * PI].map(|scale| scale * SCATTERED * ON_CARS);
        Ok(Self { size, corner, step, texels, scales })
    }
}

fn place(block: &AirBlock, point: [u32; 3]) -> Vec3 {
    UVec3::from(point).as_vec3() * Vec3::from(block.step) + Vec3::from(block.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(color: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(4, 2, |x, y| image::Rgb(color(x, y)));
        let mut file = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut file, ImageFormat::WebP).unwrap();
        file.into_inner()
    }

    #[test]
    fn puts_the_layers_of_all_blocks_in_one_grid() {
        let block = |low, high, x| AirBlock { low, high, step: [16.0; 3], start: [x, 0.0, 0.0] };
        let air = AirLight {
            // The point at the end of the second layer is in a wall.
            pictures: [
                picture(|x, y| if (x, y) == (3, 1) { [0; 3] } else { [100 + x as u8, y as u8, 0] }),
                picture(|x, y| if (x, y) == (3, 1) { [0; 3] } else { [255; 3] }),
                picture(|_, _| [128; 3]),
                picture(|_, _| [7; 3]),
            ],
            scales: [2.0, 1.0, 1.0],
            blocks: vec![block([1, 0, 0], [3, 1, 2], 0.0), block([32, 0, 0], [34, 2, 2], -464.0)],
            layers: vec![Some([0, 0]), None, Some([2, 0])],
        };
        let grid = AirGrid::new(&air).unwrap();
        assert_eq!((grid.size, grid.corner), (UVec3::new(4, 2, 2), Vec3::new(16.0, 0.0, 0.0)));
        let around = |x: u32, y: u32, z: u32| grid.texels[((z * 2 + y) * 4 + x) as usize];
        assert_eq!(around(1, 0, 1), [101, 1, 0, 255]);
        assert_eq!(around(2, 1, 0), [102, 0, 0, 255]);
        assert_eq!([around(2, 0, 0), around(3, 1, 1)], [[0; 4]; 2]);
        assert_eq!(grid.texels[16 * 2 + 1], [7, 7, 7, 255]);
    }
}
