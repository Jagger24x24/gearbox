use anyhow::{Context, Result, ensure};
use gearbox_gbx::reader::Reader;

use crate::embedded::plain_gbx;
use crate::packs::PackSet;
use crate::unpack::{self, GbxHead};
use crate::visual::{Tag, Texture, linear};

const ZONES: [&str; 3] = [".zoneflat.gbx", ".zonefrontier.gbx", ".zonetransition.gbx"];

#[derive(Clone, Debug)]
pub struct TerrainWater {
    pub blocks: Vec<String>,
    pub surface: f32,
    pub bottom: f32,
}

fn chunk(buf: &[u8], start: usize, id: u32) -> Result<Reader<'_>> {
    let at = buf[start..]
        .windows(4)
        .position(|bytes| bytes == id.to_le_bytes())
        .with_context(|| format!("missing water chunk {id:08x}"))?;
    let mut reader = Reader::new(buf);
    reader.skip(start + at + 4)?;
    Ok(reader)
}

fn identifier(reader: &mut Reader<'_>) -> Result<Option<String>> {
    let id = reader.u32()?;
    if id == u32::MAX {
        return Ok(None);
    }
    ensure!(matches!(id, 0x4000_0000 | 0x8000_0000), "unsupported water identifier {id:08x}");
    Ok(Some(reader.string()?))
}

/// The water of a collection, from its name on.
fn collection_water<'a>(bytes: &'a [u8], head: &GbxHead) -> Result<Reader<'a>> {
    let mut reader = chunk(bytes, head.body_start, 0x03033038)?;
    ensure!(reader.u32()? == 8, "unsupported collection water version");
    ensure!(reader.u32()? == u32::MAX, "collection water array not decoded");
    reader.u32()?;
    Ok(reader)
}

fn collection_path(environment: &str) -> String {
    format!("Collections\\{environment}.Collection.Gbx")
}

pub fn terrain(packs: &PackSet, environment: &str) -> Result<TerrainWater> {
    let path = collection_path(environment);
    let bytes = packs.read_path(&path)?;
    let head = unpack::parse_head(&bytes).context("collection header")??;
    let mut reader = collection_water(&bytes, &head)?;
    let name = identifier(&mut reader)?;
    let mut water = TerrainWater { blocks: Vec::new(), surface: reader.f32()?, bottom: reader.f32()? };
    for &index in head.ref_files.keys() {
        let Some(path) = head.ref_path(&path, index) else { continue };
        let lower = path.to_ascii_lowercase();
        if !ZONES.iter().any(|zone| lower.ends_with(zone)) {
            continue;
        }
        let bytes = packs.read_path(&path)?;
        let zone = unpack::parse_head(&bytes).context("terrain zone header")??;
        let mut reader = chunk(&bytes, zone.body_start, 0x0305c003)?;
        reader.u32()?;
        let block = reader.id()?.context("terrain zone name")?;
        reader.id()?;
        let water_at = chunk(&bytes, reader.pos(), 0x0305c00b)?.pos();
        reader.skip(water_at - reader.pos())?;
        if reader.id()? == name && name.is_some() {
            water.blocks.push(block);
        }
    }
    Ok(water)
}

/// The number of depths in [`WaterLook::glow`].
pub const GLOW_DEPTHS: usize = 16;

/// What the water of an environment looks like.
#[derive(Clone, Debug)]
pub struct WaterLook {
    /// Water with more metres than this to see through looks the same.
    pub deepest: f32,
    /// The share of the light that is left after a metre.
    pub clear: Clear,
    /// The light that the water itself adds and how much it hides of what is below, from the surface to
    /// [`WaterLook::deepest`].
    pub glow: [[f32; 4]; GLOW_DEPTHS],
    /// How much of the picture of the waves a second moves by, and how much of it a metre covers.
    pub speed: f32,
    pub scale: f32,
    /// How far the waves lean, and how far they bend what is seen through them.
    pub lean: f32,
    pub bend: f32,
    /// How steep the heights in the picture of the waves are.
    pub steepness: f32,
    /// Whether light takes the shorter way that it has after bending at the surface.
    pub is_refracted: bool,
    pub caustics: Option<Caustics>,
}

/// The net of light that waves throw on what is below them.
#[derive(Clone, Debug)]
pub struct Caustics {
    /// The pictures of a film, in four rows of four. Light goes with the square of them.
    pub film: Texture,
    pub strength: f32,
    /// How many metres a picture covers.
    pub size: f32,
    pub period_seconds: f32,
}

impl Caustics {
    /// From the settings of a mood.
    pub fn load(packs: &PackSet, settings: &str) -> Result<Self> {
        const FILM: &str = "Techno3\\Media\\Texture\\Image\\SeaCaustics.dds";
        let water = Tag::find(settings, "WaterFog")?;
        Ok(Self {
            film: Texture::decode("caustics", packs.read_path(FILM)?)?,
            strength: water.number("CausticIntens")?,
            size: water.number("CausticSize")?,
            period_seconds: water.number("CausticPeriodMs")? / 1000.0,
        })
    }
}

/// How water takes light away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clear {
    pub per_metre: [f32; 3],
    /// The metres that [`WaterLook::deepest`] counts as.
    pub metres: f32,
    /// Whether the depths in the middle count more.
    pub is_curved: bool,
}

impl WaterLook {
    pub fn load(packs: &PackSet, environment: &str) -> Result<Self> {
        let path = collection_path(environment);
        let bytes = packs.read_path(&path)?;
        let head = unpack::parse_head(&bytes).context("collection header")??;
        let mut reader = collection_water(&bytes, &head)?;
        identifier(&mut reader)?;
        // The heights of the surface and of the floor.
        reader.skip(8)?;
        let deepest = reader.f32()?;
        let mut file = || -> Result<Vec<u8>> {
            let index = reader.u32()?;
            packs.read_path(&head.ref_path(&path, index).context("a picture of the water")?)
        };
        let [glow, clear, waves] = [file()?, file()?, file()?];
        Ok(Self {
            deepest,
            clear: Clear::read(&plain_gbx(&clear)?)?,
            glow: glow_by_depth(&Texture::decode("water", glow)?.rgba8()?),
            speed: reader.f32()?,
            scale: reader.f32()?,
            lean: reader.f32()?,
            bend: reader.f32()?,
            is_refracted: reader.u32()? != 0,
            steepness: steepness(&plain_gbx(&waves)?)?,
            caustics: None,
        })
    }
}

impl Clear {
    /// The recipe of a picture that the game makes itself.
    fn read(bytes: &[u8]) -> Result<Self> {
        const TRANSMITTANCE: u32 = 51;
        let head = unpack::parse_head(bytes).context("header of the water's recipe")??;
        let mut reader = Reader::new(bytes);
        reader.skip(head.body_start)?;
        ensure!(
            matches!(reader.u32()?, 0x8000_0005 | 0x8000_0006),
            "unsupported version of the water's recipe"
        );
        ensure!(reader.u32()? == TRANSMITTANCE, "the water's recipe makes another picture");
        let whole_numbers = (0..reader.u32()?).map(|_| reader.u32()).collect::<Result<Vec<_>, _>>()?;
        let colors = reader.u32()? as usize;
        reader.skip(colors * 16)?;
        ensure!(reader.u32()? >= 4, "the water's recipe is too short");
        Ok(Self {
            per_metre: [reader.f32()?, reader.f32()?, reader.f32()?],
            metres: reader.f32()?,
            is_curved: whole_numbers.get(1).is_none_or(|&curved| curved != 0),
        })
    }
}

/// The long side of the picture goes from the surface down, the short one through the day. The day
/// changes next to nothing.
fn glow_by_depth(picture: &image::RgbaImage) -> [[f32; 4]; GLOW_DEPTHS] {
    let (width, height) = picture.dimensions();
    std::array::from_fn(|depth| {
        let along = |side: u32| depth as u32 * (side - 1) / (GLOW_DEPTHS as u32 - 1);
        let at = if width > height { (along(width), height / 2) } else { (width / 2, along(height)) };
        let [red, green, blue, hides] = picture[at].0.map(|channel| f32::from(channel) / 255.0);
        let [red, green, blue] = [red, green, blue].map(|channel| linear(channel) * hides);
        [red, green, blue, hides]
    })
}

fn steepness(texture: &[u8]) -> Result<f32> {
    let head = unpack::parse_head(texture).context("header of the waves")??;
    let mut reader = chunk(texture, head.body_start, 0x0901_1030)?;
    ensure!(reader.u32()? == 5, "unsupported version of the waves");
    // Flags.
    reader.skip(20)?;
    reader.f32()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glow_goes_down_the_long_side_of_the_picture() {
        let shallow = image::Rgba([255, 0, 0, 0]);
        let deep = image::Rgba([0, 0, 255, 255]);
        let wide = image::RgbaImage::from_fn(256, 32, |x, _| if x < 128 { shallow } else { deep });
        let tall = image::RgbaImage::from_fn(32, 256, |_, y| if y < 128 { shallow } else { deep });
        for picture in [wide, tall] {
            let glow = glow_by_depth(&picture);
            assert_eq!(glow[0], [0.0; 4]);
            assert_eq!(glow[GLOW_DEPTHS - 1], [0.0, 0.0, 1.0, 1.0]);
        }
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn every_environment_has_its_own_water() {
        let packs = crate::install::Game::locate(None).unwrap().open().unwrap();
        let depths = ["Stadium", "BlueBay", "GreenCoast", "RedIsland", "WhiteShore"].map(|environment| {
            let look = WaterLook::load(&packs, environment).unwrap();
            assert!(look.clear.per_metre.iter().all(|share| (0.0..1.0).contains(share)));
            assert!((0.001..0.1).contains(&look.scale) && look.steepness > 0.0);
            let settings = format!("{environment}\\Media\\Moods\\Day\\Mood.MoodSetting.xml");
            let settings = String::from_utf8(packs.read_path(&settings).unwrap()).unwrap();
            let caustics = Caustics::load(&packs, &settings).unwrap();
            assert_eq!([caustics.strength, caustics.size, caustics.period_seconds], [10.0, 3.0, 2.5]);
            look.deepest
        });
        assert_eq!(depths, [50.0, 3.5, 5.0, 6.0, 6.0]);
    }
}
