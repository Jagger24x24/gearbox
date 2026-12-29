//! A small picture of all clouds around the eye, for the surfaces that mirror them.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use anyhow::Result;
use gearbox_packs::visual::Texture;
use glam::{Vec2, Vec3, Vec4};
use image::imageops::{self, FilterType};

use crate::clouds::RawPuff;

/// Once around along the width, and from the horizon to straight above along the height.
pub const SIZE: [u32; 2] = [512, 128];
pub const MIPS: u32 = 8;
/// The shapes stand in rows of this many.
const ROW: u32 = 4;
/// How many texels a shape has along each side. More would only be thinned out again.
const SHAPE: u32 = 64;

/// What the clouds look like, without their light. The shader adds that, as it does for the clouds
/// themselves. See `mirrored_clouds` there.
pub struct CloudMirror {
    /// How bright each texel of the shapes is, and how much it covers.
    shapes: Vec<Vec2>,
    to_light: Vec3,
    /// The distance and the power of the fog in front of them.
    fog: [f32; 2],
}

impl CloudMirror {
    pub fn new(shapes: &Texture, to_light: Vec3, [distance, power, _]: [f32; 3]) -> Result<Self> {
        let side = ROW * SHAPE;
        let shapes = imageops::resize(&shapes.rgba8()?, side, side, FilterType::Triangle);
        let texel = |[red, green, blue, cover]: [u8; 4]| {
            let bright = (f32::from(red) + f32::from(green) + f32::from(blue)) / (3.0 * 255.0);
            Vec2::new(bright.powf(2.2), f32::from(cover) / 255.0)
        };
        let shapes = shapes.pixels().map(|pixel| texel(pixel.0)).collect();
        Ok(Self { shapes, to_light, fog: [distance, power] })
    }

    /// All mips of the picture, one after the other. Each texel has the brightness, the share of the sunny
    /// side and that of the fog, all times the last part, which is how much of the sky they cover.
    pub fn picture(&self, farthest_first: &[RawPuff]) -> Vec<u8> {
        let [width, height] = SIZE.map(|side| side as usize);
        let mut texels = vec![Vec4::ZERO; width * height];
        for puff in farthest_first {
            self.add(puff, &mut texels);
        }
        let mut bytes = Vec::new();
        let (mut width, mut height) = (width, height);
        for _ in 0..MIPS {
            bytes
                .extend(texels.iter().flat_map(|texel| (*texel * 255.0).round().to_array().map(|v| v as u8)));
            texels = halved(&texels, width, height);
            (width, height) = ((width / 2).max(1), (height / 2).max(1));
        }
        bytes
    }

    fn add(&self, puff: &RawPuff, texels: &mut [Vec4]) {
        let [columns, rows] = SIZE.map(|side| side as i32);
        let position = Vec3::from(puff.position);
        let far = position.length();
        let away = position / far;
        let right = away.cross(Vec3::Y).normalize();
        let up = right.cross(away);
        let size = Vec2::new(puff.aspect, 1.0) * puff.height;
        // How far from its middle it can be seen.
        let radius = (size.length() / 2.0 / far).atan();
        let elevation = away.y.asin();
        let per_row = FRAC_PI_2 / rows as f32;
        let row = |angle: f32| (angle / per_row).floor() as i32;
        for y in row(elevation - radius).max(0)..=row(elevation + radius).min(rows - 1) {
            let height = (y as f32 + 0.5) * per_row;
            let per_column = TAU / columns as f32;
            // Close to straight above, a puff goes all the way around.
            let reach = (radius / height.cos().max(0.01)).min(PI);
            let middle = away.x.atan2(away.z) + PI;
            let first = ((middle - reach) / per_column).floor() as i32;
            let count = ((2.0 * reach / per_column).ceil() as i32 + 1).min(columns);
            for x in first..first + count {
                let around = (x as f32 + 0.5) * per_column - PI;
                let flat = height.cos();
                let ray = Vec3::new(flat * around.sin(), height.sin(), flat * around.cos());
                if let Some(seen) = self.seen(puff, ray, [away, right, up], far, size) {
                    let texel = &mut texels[(y * columns + x.rem_euclid(columns)) as usize];
                    *texel = seen + *texel * (1.0 - seen.w);
                }
            }
        }
    }

    /// What a ray from the eye meets of a puff, as a texel of the picture.
    fn seen(
        &self,
        puff: &RawPuff,
        ray: Vec3,
        [away, right, up]: [Vec3; 3],
        far: f32,
        size: Vec2,
    ) -> Option<Vec4> {
        let towards = ray.dot(away);
        if towards <= 0.0 {
            return None;
        }
        let place = ray * (far / towards);
        let at = Vec2::new(place.dot(right), -place.dot(up)) / size + 0.5;
        if at.min_element() < 0.0 || at.max_element() >= 1.0 {
            return None;
        }
        let shape = puff.shape as u32;
        let texel = (at * SHAPE as f32).as_uvec2() + SHAPE * glam::UVec2::new(shape % ROW, shape / ROW);
        let [bright, cover] = self.shapes[(texel.y * ROW * SHAPE + texel.x) as usize].to_array();
        let within = (place - Vec3::from(puff.center)) / Vec3::from(puff.reach);
        let sunny = (within.dot(self.to_light) * 0.5 + 0.5).clamp(0.0, 1.0);
        let [distance, power] = self.fog;
        let fog = (Vec2::new(place.x, place.z).length() / distance).clamp(0.0, 1.0).powf(power);
        Some(Vec4::new(bright, sunny, fog, 1.0) * cover)
    }
}

/// The next mip, half as large.
fn halved(texels: &[Vec4], width: usize, height: usize) -> Vec<Vec4> {
    let at = |x: usize, y: usize| texels[y.min(height - 1) * width + x.min(width - 1)];
    let mean = |x: usize, y: usize| (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1)) / 4.0;
    let (columns, rows) = ((width / 2).max(1), (height / 2).max(1));
    (0..rows).flat_map(|y| (0..columns).map(move |x| mean(2 * x, 2 * y))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_puff_is_where_it_is_seen() {
        let mirror = CloudMirror {
            shapes: vec![Vec2::ONE; (ROW * SHAPE * ROW * SHAPE) as usize],
            to_light: Vec3::Y,
            fog: [1000.0, 1.0],
        };
        // In the direction of the axis z, half way up, and as wide as high.
        let position = [0.0, 100.0, 100.0];
        let puff =
            RawPuff { position, height: 40.0, center: position, shape: 0.0, reach: [40.0; 3], aspect: 1.0 };
        let picture = mirror.picture(&[puff]);
        let texel = |x: usize, y: usize| &picture[(y * SIZE[0] as usize + x) * 4..][..4];
        // Bright and covered, about half sunny, and with about a tenth of the fog.
        assert_eq!(texel(256, 64), [255, 129, 25, 255]);
        assert_eq!(texel(0, 64), [0; 4]);
        assert_eq!(texel(256, 100), [0; 4]);
        let texels: u32 = (0..MIPS).map(|mip| (SIZE[0] >> mip) * (SIZE[1] >> mip)).sum();
        assert_eq!(picture.len(), texels as usize * 4);
    }
}
