//! The clouds of the sky: ready-made models of puffs on a grid that drifts with the wind.

use super::Texture;
use super::mood::Tag;
use crate::packs::PackSet;
use anyhow::{Context, Result, ensure};

/// The models, in the order in which `Clouds.PlugClouds.Gbx` lays them out. There is no fifth one.
const MODELS: [u32; 16] = [1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17];
const PARAMETERS_START: u32 = 0x09182001;
const PARAMETERS_REST: u32 = 0x09182002;
const VISUAL: u32 = 0x0900600f;
const SPRITES: u32 = 0x0902c004;
const PERIOD: u32 = 0x0500b005;
const PLACEMENT: u32 = 0x0501500d;

/// One picture of a cloud, which always faces the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Puff {
    pub position: [f32; 3],
    pub height: f32,
    /// Which of the sixteen shapes it shows.
    pub shape: u32,
    /// Its width against its height.
    pub aspect: f32,
}

/// Puffs that rise and sink together.
#[derive(Clone, Debug, PartialEq)]
pub struct Cloud {
    /// The model that it belongs to, which is its place on the grid.
    pub model: usize,
    pub center: [f32; 3],
    /// Half of its size.
    pub reach: [f32; 3],
    pub puffs: Vec<Puff>,
}

/// How much sunlight one side of a cloud shows, from one angle between the view and the sun to another.
#[derive(Clone, Copy, Debug)]
pub struct Glow {
    pub back: [f32; 2],
    pub front: [f32; 2],
}

pub struct Clouds {
    /// Sixteen shapes in four rows.
    pub shapes: Texture,
    pub clouds: Vec<Cloud>,
    /// Where on the map the distances of `heights` start.
    pub middle: [f32; 2],
    /// The height of the clouds at some distances.
    pub heights: Vec<[f32; 2]>,
    /// In metres per second.
    pub speed: f32,
    /// Whether the sun and the sky light the clouds, instead of `dark` and `bright` being all their light.
    pub is_lit: bool,
    /// The colors of the sides away from the sun and towards it.
    pub dark: [f32; 3],
    pub bright: [f32; 3],
    /// The sunlight on the side towards the sun, then on the one away from it.
    pub sunny_side: Glow,
    pub far_side: Glow,
    /// The distance, the power and the most of the fog in front of them.
    pub fog: [f32; 3],
}

impl Clouds {
    /// `folder` is that of the mood with these `settings`.
    pub fn load(packs: &PackSet, folder: &str, settings: &str) -> Result<Self> {
        let read = |file: &str| packs.read_path(&format!("{folder}\\{file}"));
        let shapes = Texture::decode("SkyClouds.dds", read("SkyClouds.dds")?)?;
        let Parameters { middle, heights, speed, is_lit } =
            parameters(&read("SkyCloudsParams.FuncCloudsParam.Gbx")?)?;
        let mut clouds = Vec::new();
        for (model, number) in MODELS.iter().enumerate() {
            let path = format!("Clouds\\Media\\Solid\\Cloudy\\Cloudy{number:02}.Solid.Gbx");
            clouds.extend(puffs(&packs.read_path(&path)?, model).with_context(|| path)?);
        }
        let color = |name: &str| -> Result<[f32; 3]> {
            let tag = Tag::find(settings, "Clouds")?;
            let scale = tag.number(&format!("{name}X"))?;
            Ok(tag.hex(name)?.map(|channel| channel * scale))
        };
        let glow = |name: &str| -> Result<Glow> {
            let tag = Tag::find(settings, name)?;
            Ok(Glow {
                back: [tag.number("Back_Dot")?, tag.number("Back_Intens")?],
                front: [tag.number("Front_Dot")?, tag.number("Front_Intens")?],
            })
        };
        let (_, fog) = settings.split_once("<Fog ").context("mood without fog")?;
        let fog = Tag::find(fog, "Clouds")?;
        Ok(Self {
            shapes,
            clouds,
            middle,
            heights,
            speed,
            is_lit,
            dark: color("MinRgb")?,
            bright: color("MaxRgb")?,
            sunny_side: glow("LDirFront")?,
            far_side: glow("LDirBack")?,
            fog: [fog.number("DepthMax")?, fog.number("Exponant")?, fog.number("IntensMax")?],
        })
    }
}

/// The shade of clouds that drifts over the ground.
pub struct CloudShade {
    /// Half gray leaves the light as it is.
    pub pattern: Texture,
    /// The light where the pattern is black, and where it is white.
    pub dark: [f32; 3],
    pub bright: [f32; 3],
    /// Metres until the pattern repeats.
    pub size: f32,
    /// Seconds in which it moves by its size.
    pub period: f32,
}

impl CloudShade {
    /// `folder` is that of the mood with these `settings`.
    pub fn load(packs: &PackSet, folder: &str, settings: &str) -> Result<Self> {
        let read = |file: &str| packs.read_path(&format!("{folder}\\{file}"));
        let tag = Tag::find(settings, "CloudsX2")?;
        let light = |name: &str| -> Result<[f32; 3]> {
            let scale = 2.0 * tag.number(&format!("{name}X"))?;
            Ok(tag.hex(name)?.map(|channel| channel * scale))
        };
        let [size, period] = shade_movement(&read("Clouds.FuncShader.Gbx")?)?;
        Ok(Self {
            pattern: Texture::decode("Clouds.tga", read("Clouds.tga")?)?,
            dark: light("MinRgb")?,
            bright: light("MaxRgb")?,
            size,
            period,
        })
    }
}

/// The size of the pattern in metres, and the seconds in which it moves by that.
fn shade_movement(file: &[u8]) -> Result<[f32; 2]> {
    let period = after(file, PERIOD).next().context("no period of the cloud shade")?;
    let placement = after(file, PLACEMENT).next().context("no size of the cloud shade")?;
    let (period, scale) = (f32_at(file, period)?, f32_at(file, placement + 16)?);
    ensure!(period > 0.0 && scale > 0.0, "cloud shade of scale {scale} and period {period}");
    Ok([scale.recip(), period])
}

fn u32_at(file: &[u8], at: usize) -> Result<u32> {
    let bytes = file.get(at..at + 4).context("cloud file truncated")?;
    Ok(u32::from_le_bytes(bytes.try_into()?))
}

fn f32_at(file: &[u8], at: usize) -> Result<f32> {
    Ok(f32::from_bits(u32_at(file, at)?))
}

/// The places right after every `chunk`.
fn after(file: &[u8], chunk: u32) -> impl Iterator<Item = usize> {
    let id = chunk.to_le_bytes();
    file.windows(4).enumerate().filter(move |(_, bytes)| *bytes == id).map(|(at, _)| at + 4)
}

struct Parameters {
    middle: [f32; 2],
    heights: Vec<[f32; 2]>,
    speed: f32,
    is_lit: bool,
}

fn parameters(file: &[u8]) -> Result<Parameters> {
    let start = after(file, PARAMETERS_START).next().context("no cloud heights")?;
    let rest = after(file, PARAMETERS_REST).next().context("no cloud speed")?;
    let count = u32_at(file, start)? as usize;
    ensure!(count < 16, "{count} cloud heights");
    let pair = |at: usize| -> Result<[f32; 2]> { Ok([f32_at(file, at)?, f32_at(file, at + 4)?]) };
    // After the version comes whether there is a middle.
    let middle = pair(rest + 8)?;
    let [near, _far] = pair(rest + 16)?;
    let mut heights = vec![[0.0, near]];
    for i in 0..count {
        heights.push(pair(start + 4 + 8 * i)?);
    }
    let (speed, is_lit) = (f32_at(file, rest + 24)?, u32_at(file, rest + 28)? == 0);
    Ok(Parameters { middle, heights, speed, is_lit })
}

/// The sprites of a model, by visual.
pub(super) fn puffs(file: &[u8], model: usize) -> Result<Vec<Cloud>> {
    let mut clouds = Vec::new();
    for visual in after(file, VISUAL) {
        let count = u32_at(file, visual + 12)? as usize;
        let sprites = after(&file[visual..], SPRITES).next().context("a cloud without puffs")? + visual;
        let point = |at: usize| -> Result<[f32; 3]> {
            Ok([f32_at(file, at)?, f32_at(file, at + 4)?, f32_at(file, at + 8)?])
        };
        let puffs = (0..count).map(|i| {
            let at = sprites + 24 * i;
            Ok(Puff {
                position: point(at)?,
                height: f32_at(file, at + 12)?,
                shape: u32_at(file, at + 16)?,
                aspect: f32_at(file, at + 20)?,
            })
        });
        clouds.push(Cloud {
            model,
            center: point(visual + 20)?,
            reach: point(visual + 32)?,
            puffs: puffs.collect::<Result<_>>()?,
        });
    }
    Ok(clouds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    #[test]
    fn heights_start_at_the_middle_of_the_map() {
        let f = f32::to_bits;
        let file = bytes(&[
            PARAMETERS_START,
            2,
            f(4000.0),
            f(3000.0),
            f(30000.0),
            f(4500.0),
            PARAMETERS_REST,
            0,
            1,
            f(1024.0),
            f(512.0),
            f(2500.0),
            f(3500.0),
            f(300.0),
            1,
        ]);
        let read = parameters(&file).unwrap();
        assert_eq!((read.middle, read.speed, read.is_lit), ([1024.0, 512.0], 300.0, false));
        assert_eq!(read.heights, [[0.0, 2500.0], [4000.0, 3000.0], [30000.0, 4500.0]]);
    }

    #[test]
    fn the_shade_has_a_size_and_a_period() {
        let f = f32::to_bits;
        let file = bytes(&[PERIOD, f(20.0), 0, PLACEMENT, 0, 0, f(1.0), 0, f(0.001), f(0.001), 0xfacade01]);
        let [size, period] = shade_movement(&file).unwrap();
        assert!((size - 1000.0).abs() < 0.01 && period == 20.0, "{size} m in {period} s");
    }

    #[test]
    fn a_cloud_lists_its_puffs() {
        let f = f32::to_bits;
        let mut words = vec![VISUAL, 6, 0, 0, 1, 0, f(1.0), f(2.0), f(3.0), f(9.0), f(8.0), f(7.0)];
        words.extend([SPRITES, f(5.0), f(6.0), f(7.0), f(800.0), 4, f(1.25)]);
        let clouds = puffs(&bytes(&words), 3).unwrap();
        let puff = Puff { position: [5.0, 6.0, 7.0], height: 800.0, shape: 4, aspect: 1.25 };
        assert_eq!(
            clouds,
            [Cloud { model: 3, center: [1.0, 2.0, 3.0], reach: [9.0, 8.0, 7.0], puffs: vec![puff] }]
        );
    }
}
