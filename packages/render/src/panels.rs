//! Lit screens, their moving pictures, and the parts of blocks an author can color.

use anyhow::Result;
use gearbox_gbx::map::MapColor;
use gearbox_packs::visual::{Material, Texture};
use image::{Rgba, RgbaImage};

use crate::visual::{TexData, rgba_mips};

/// Between two numbers of the countdown.
const COUNT_MS: i32 = 500;
/// The unlit cells of a screen.
const DARK_CELLS: Rgba<u8> = Rgba([28, 28, 28, 255]);
/// Recolored textures are no larger than this.
const LARGEST: u32 = 2048;

/// A part of a picture: left, top, width and height, from 0 to 1.
pub type Crop = [f32; 4];
pub const WHOLE: Crop = [0.0, 0.0, 1.0, 1.0];

/// A screen that shows one cell of its picture at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    /// The wide screen over the start.
    Countdown,
    /// The screen on the narrower gates.
    ShortCountdown,
    /// The square screen on gates of 8 m.
    SquareCountdown,
    /// The lamps beside the start.
    StartLamp,
    /// One digit of the time on a gate: how long it lasts, and how many there are.
    Digit { lasts_ms: i32, count: i32 },
    /// The large screen of a podium, which shows the best of a match after it.
    Podium,
}

impl Panel {
    pub fn from_material(path: &str) -> Option<Self> {
        let path = path.to_ascii_lowercase();
        let name = path.rsplit(['\\', '/']).next()?.strip_suffix(".material.gbx")?;
        let digit = |lasts_ms, count| Some(Self::Digit { lasts_ms, count });
        match name {
            "racescreenstart" => return Some(Self::Countdown),
            "racescreenstartmed" => return Some(Self::ShortCountdown),
            "racescreenstartsmall8m" => return Some(Self::SquareCountdown),
            "racescreenstartsmall" => return Some(Self::StartLamp),
            "podiumscreen155" => return Some(Self::Podium),
            _ => {}
        }
        match name.strip_prefix("chrono")?.split_once('-')?.1 {
            "10-00-00" => digit(600_000, 10),
            "01-00-00" => digit(60_000, 10),
            "00-10-00" => digit(10_000, 6),
            "00-01-00" => digit(1_000, 10),
            "00-00-10" => digit(100, 10),
            "00-00-01" => digit(10, 10),
            "00-00-001" => digit(1, 10),
            _ => None,
        }
    }

    /// Where the cells are in the picture.
    pub fn cells(self) -> Vec<Crop> {
        match self {
            Self::Podium => vec![WHOLE],
            Self::Countdown => [6.0, 5.0, 4.0, 3.0].map(|row| [0.0, row / 8.0, 1.0, 1.0 / 8.0]).to_vec(),
            Self::ShortCountdown => [1.0, 2.0, 3.0, 4.0].map(|x| [x / 5.0, 0.25, 0.2, 1.0 / 8.0]).to_vec(),
            Self::SquareCountdown => {
                [1.0, 2.0, 3.0, 4.0].map(|x| [x / 12.0, 1.0 / 8.0, 1.0 / 12.0, 1.0 / 8.0]).to_vec()
            }
            Self::StartLamp => [1.0, 2.0, 3.0, 4.0].map(|x| [x / 16.0, 0.0, 1.0 / 16.0, 1.0 / 8.0]).to_vec(),
            Self::Digit { .. } => {
                (0..10u8).map(|d| [f32::from(d % 8) / 8.0, f32::from(d / 8) / 4.0, 1.0 / 8.0, 0.25]).collect()
            }
        }
    }

    /// The cell to show at a time of the race.
    pub fn cell(self, race_ms: i32) -> usize {
        match self {
            Self::Podium => 0,
            Self::Digit { lasts_ms, count } => (race_ms.max(0) / lasts_ms % count) as usize,
            _ if race_ms >= 0 => 3,
            _ => 3 - (race_ms.unsigned_abs().div_ceil(COUNT_MS as u32)).min(3) as usize,
        }
    }
}

/// What a lit surface is made of.
pub struct Lit<'a> {
    /// The picture, whose later layers are further back. Without one, the light is white.
    pub pictures: Vec<&'a Texture>,
    /// Where the light comes out. A screen of small cells has none.
    pub shape: Option<&'a Texture>,
    /// The surface without light, or dark cells.
    pub surface: Option<&'a Texture>,
}

impl Lit<'_> {
    /// The surface with its light over it. The alpha is whether a texel shines.
    pub fn texture(&self, crop: Crop) -> Result<TexData> {
        let mut layers = self.pictures.iter().rev().map(|picture| picture.rgba8());
        let mut picture = layers.next().transpose()?;
        for layer in layers {
            let back = picture.as_mut().expect("the first layer");
            let front = fitted(layer?, back.dimensions());
            image::imageops::overlay(back, &front, 0, 0);
        }
        let picture = picture.map(|picture| cropped(&picture, crop));
        let shape = self.shape.map(Texture::rgba8).transpose()?;
        let surface = self.surface.map(Texture::rgba8).transpose()?;
        let size =
            [&shape, &picture, &surface].into_iter().flatten().next().map_or((1, 1), RgbaImage::dimensions);
        let white = Rgba([255; 4]);
        let mut lit = RgbaImage::new(size.0, size.1);
        for (x, y, texel) in lit.enumerate_pixels_mut() {
            let at =
                |map: &Option<RgbaImage>, other| map.as_ref().map_or(other, |map| nearest(map, [x, y], size));
            let (picture, shape) = (at(&picture, white), at(&shape, white));
            let light: [f32; 3] =
                std::array::from_fn(|k| f32::from(picture.0[k]) * f32::from(shape.0[k]) / (255.0 * 255.0));
            *texel = shining(light, at(&surface, DARK_CELLS));
        }
        Ok(rgba_mips(lit))
    }
}

/// The color of the light where there is some, and of the surface elsewhere. The alpha says which.
fn shining(light: [f32; 3], surface: Rgba<u8>) -> Rgba<u8> {
    /// Weaker light than this fades into the surface.
    const FAINT: f32 = 0.15;
    let is_lit = (light.into_iter().fold(0.0, f32::max) / FAINT).min(1.0);
    let channel = |k: usize| {
        let below = f32::from(surface.0[k]);
        (below + (light[k] * 255.0 - below) * is_lit) as u8
    };
    Rgba([channel(0), channel(1), channel(2), (is_lit * 255.0) as u8])
}

/// The texture in another color, as much as the alpha of its mask says and as bright as its green.
pub fn recolored(texture: &Texture, mask: &Texture, paint: [f32; 3]) -> Result<TexData> {
    let (mut picture, mask) = (texture.rgba8()?, mask.rgba8()?);
    let shrink = (picture.width().max(picture.height()) / LARGEST).max(1);
    if shrink > 1 {
        picture = image::imageops::thumbnail(&picture, picture.width() / shrink, picture.height() / shrink);
    }
    let size = picture.dimensions();
    for (x, y, texel) in picture.enumerate_pixels_mut() {
        let [_, green, _, alpha] = nearest(&mask, [x, y], size).0.map(f32::from);
        let share = alpha / 255.0;
        for (channel, paint) in texel.0[..3].iter_mut().zip(paint) {
            *channel = (f32::from(*channel) * (1.0 - share) + paint * green * share) as u8;
        }
    }
    Ok(rgba_mips(picture))
}

/// What a map color looks like on a material, or None for the material's own color.
pub fn paint(material: &Material, color: MapColor) -> Option<[f32; 3]> {
    let [white, green, blue, red, black] = material.paints?;
    match color {
        MapColor::Default => None,
        MapColor::White => Some(white),
        MapColor::Green => Some(green),
        MapColor::Blue => Some(blue),
        MapColor::Red => Some(red),
        MapColor::Black => Some(black),
    }
}

fn nearest(map: &RgbaImage, [x, y]: [u32; 2], (width, height): (u32, u32)) -> Rgba<u8> {
    *map.get_pixel(x * map.width() / width, y * map.height() / height)
}

fn fitted(picture: RgbaImage, (width, height): (u32, u32)) -> RgbaImage {
    if picture.dimensions() == (width, height) {
        return picture;
    }
    image::imageops::resize(&picture, width, height, image::imageops::FilterType::Triangle)
}

fn cropped(picture: &RgbaImage, [left, top, width, height]: Crop) -> RgbaImage {
    let (across, down) = (picture.width() as f32, picture.height() as f32);
    let part = [left * across, top * down, width * across, height * down].map(|side| side.round() as u32);
    image::imageops::crop_imm(picture, part[0], part[1], part[2].max(1), part[3].max(1)).to_image()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_counts_down_and_gates_show_the_time() {
        let start = Panel::from_material("Stadium\\Media\\Material\\RaceScreenStart.Material.Gbx").unwrap();
        assert_eq!([-1500, -1000, -1, 0, 9000].map(|ms| start.cell(ms)), [0, 1, 2, 3, 3]);
        for ending in ["", "Med", "Small", "Small8m"] {
            let screen = Panel::from_material(&format!("RaceScreenStart{ending}.Material.Gbx")).unwrap();
            assert_eq!(screen.cells().len(), 4);
        }
        let digits = ["10-00-00", "01-00-00", "00-10-00", "00-01-00", "00-00-10", "00-00-01", "00-00-001"]
            .map(|place| {
                let name = format!("Stadium/Media/Material/ChronoFinish-{place}.Material.Gbx");
                Panel::from_material(&name).unwrap().cell(754_321)
            });
        assert_eq!(digits, [1, 2, 3, 4, 3, 2, 1]);
        assert_eq!(Panel::from_material("Stadium/Media/Material/ChronoFinish.Material.Gbx"), None);
    }

    #[test]
    fn dark_picture_texels_keep_the_surface_and_bright_ones_shine() {
        assert_eq!(shining([0.0; 3], DARK_CELLS).0, [28, 28, 28, 0]);
        assert_eq!(shining([1.0, 0.5, 0.0], DARK_CELLS).0, [255, 127, 0, 255]);
        // The shader takes the light from the color alone, so dim light must not be dimmed again.
        assert_eq!(shining([0.0, 0.4, 0.2], DARK_CELLS).0, [0, 102, 51, 255]);
    }
}
