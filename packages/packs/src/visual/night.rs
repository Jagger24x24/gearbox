//! The stars and the moon.

use super::Texture;
use super::clouds::puffs;
use crate::packs::PackSet;
use anyhow::{Context, Result};
use std::f32::consts::{FRAC_PI_2, TAU};

/// The model of the sky, whose last sprites are the stars. Its pole is up.
const SKY: &str = "Sky\\Media\\Solid\\SkyDomeDouble.Solid.Gbx";
const STAR: &str = "Techno3\\Media\\Texture\\Image\\Star.dds";
/// `Tech3/Stars` in the game draws a star of size one this wide at a distance of one.
const STAR_WIDTH: f32 = 0.01;
/// How much of the picture's light that shader shows.
const STAR_LIGHT: f32 = 0.25;
/// `FlareAngularSizeMoon` in `DayTime.MotionManagerWeathers.Gbx`.
const MOON_DEGREES: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Star {
    pub direction: [f32; 3],
    /// Its width at a distance of one.
    pub width: f32,
}

#[derive(Clone)]
pub struct NightSky {
    pub stars: Vec<Star>,
    pub star: Texture,
    pub star_light: f32,
    pub moon: Texture,
    pub moon_width: f32,
    pub moon_light: f32,
}

impl NightSky {
    /// `folder` has the pictures of the mood. The latitude is in radians, the time from 0 to 1.
    pub fn load(packs: &PackSet, folder: &str, moon_light: f32, latitude: f32, time: f32) -> Result<Self> {
        let sprites = puffs(&packs.read_path(SKY)?, 0)?.pop().context("a sky without stars")?.puffs;
        let stars = sprites.iter().map(|sprite| Star {
            direction: turned(sprite.position, latitude, time),
            width: STAR_WIDTH * sprite.height.max(0.0).sqrt(),
        });
        Ok(Self {
            stars: stars.filter(|star| star.direction[1] > 0.0).collect(),
            star: Texture::decode("Star.dds", packs.read_path(STAR)?)?,
            star_light: STAR_LIGHT,
            moon: Texture::decode("Moon.tga", packs.read_path(&format!("{folder}\\Moon.tga"))?)?,
            moon_width: 2.0 * (MOON_DEGREES.to_radians() / 2.0).tan(),
            moon_light,
        })
    }
}

/// The direction of a star at this time. The sky turns around the pole, which stands as high in the north
/// (+Z) as the latitude says, and the stars go to the west (+X).
fn turned([x, y, z]: [f32; 3], latitude: f32, time: f32) -> [f32; 3] {
    let far = (x * x + y * y + z * z).sqrt().max(1e-6);
    let (sin, cos) = (-time * TAU).sin_cos();
    let (x, y, z) = ((x * cos + z * sin) / far, y / far, (z * cos - x * sin) / far);
    let (sin, cos) = (FRAC_PI_2 - latitude).sin_cos();
    [x, y * cos - z * sin, y * sin + z * cos]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn the_pole_stays_in_the_north() {
        let latitude = 20f32.to_radians();
        let pole = [0.0, latitude.sin(), latitude.cos()];
        assert!(is_near(turned([0.0, 50000.0, 0.0], latitude, 0.1), pole));
        assert!(is_near(turned([0.0, 50000.0, 0.0], latitude, 0.7), pole));
    }

    #[test]
    fn stars_go_west_above_the_south() {
        let south = |time: f32| turned([0.0, 0.0, -1.0], 0.0, time);
        assert!(is_near(south(0.0), [0.0, 1.0, 0.0]));
        assert!(south(0.05)[0] > 0.0 && south(0.05)[1] > 0.0);
    }
}
