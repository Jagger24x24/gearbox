//! The grass, bushes and stones that stand on the ground of the vistas.
//!
//! A layer of the ground can have a set of plants, which lie at fixed places of its picture. Every plant
//! names a sprite in the picture of its model, and always stands up from the ground.

use super::*;
use crate::crystal::id;
use anyhow::{Context, ensure};
use gearbox_gbx::reader::Reader;

const IMAGE_ARRAY: &str = ".imagearray.gbx";
const LAYERS: u32 = 0x0914c000;
const PLANT_SETS: u32 = 0x09078000;
const SPRITE_SIZE: u32 = 0x0901102a;
const SPRITES: u32 = 0x09011038;

/// The plants of a layer of the ground that share a picture.
#[derive(Clone, Debug)]
pub struct Plants {
    pub picture: TextureId,
    /// The metres of ground that the places of the plants repeat over.
    pub tile: f32,
    pub plants: Vec<Plant>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plant {
    /// Where it stands, as a share of the tile.
    pub at: [f32; 2],
    /// In metres.
    pub width: f32,
    pub height: f32,
    /// The left, top, right and bottom edges in the picture.
    pub sprite: [f32; 4],
    /// The share of its height that is in the ground.
    pub root: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sprite {
    edges: [f32; 4],
    /// How wide and high it is, as a share of its cell.
    size: [f32; 2],
    root: f32,
}

struct Atlas {
    picture: TextureId,
    /// How many times the size of a plant its sprite is.
    scale: f32,
    sprites: HashMap<String, Sprite>,
}

struct Place {
    model: usize,
    sprite: String,
    size: f32,
    at: [f32; 2],
}

/// The size of the picture of every layer from above in metres, by its name.
struct Layers {
    tiles: HashMap<String, f32>,
    plants_folder: String,
}

impl VisualCache {
    /// Read the plants of the layers of the texture array at `path`.
    pub(super) fn read_plants(&mut self, path: &str, names: &[String], textures: &[TextureId]) -> Result<()> {
        if textures.iter().all(|texture| self.plants.contains_key(texture)) {
            return Ok(());
        }
        // Even if something is missing, once is enough.
        for &texture in textures {
            self.plants.entry(texture).or_default();
        }
        let bytes = self.read(path)?;
        let head = crate::unpack::parse_head(&bytes).context("texture array header")??;
        let mut files = head.ref_files.keys().filter_map(|&index| head.ref_path(path, index));
        let Some(source) = files.find(|file| norm(file).ends_with(IMAGE_ARRAY)) else { return Ok(()) };
        let layers = Layers::read(&self.read(&source)?)?;
        for (name, &texture) in names.iter().zip(textures) {
            let path = format!("{}{name}.TextureDecals.Gbx", layers.plants_folder);
            let (Some(&tile), Ok(bytes)) = (layers.tiles.get(name), self.read(&path)) else { continue };
            let plants = self.plants_of(&path, &bytes, tile).with_context(|| path.clone())?;
            self.plants.insert(texture, plants);
        }
        Ok(())
    }

    fn plants_of(&mut self, path: &str, bytes: &[u8], tile: f32) -> Result<Vec<Plants>> {
        let head = crate::unpack::parse_head(bytes).context("plants header")??;
        let (models, places) = places(bytes)?;
        let mut found: BTreeMap<TextureId, Plants> = BTreeMap::new();
        for (number, model) in models.iter().enumerate() {
            let model = head.ref_path(path, *model).context("plant without a model")?;
            let atlas = self.atlas(&model).with_context(|| model.clone())?;
            let plants = places.iter().filter(|place| place.model == number).filter_map(|place| {
                let sprite = atlas.sprites.get(&place.sprite)?;
                let size = place.size * tile * atlas.scale;
                Some(Plant {
                    at: place.at,
                    width: size * sprite.size[0],
                    height: size * sprite.size[1],
                    sprite: sprite.edges,
                    root: sprite.root,
                })
            });
            let picture = atlas.picture;
            found
                .entry(picture)
                .or_insert_with(|| Plants { picture, tile, plants: Vec::new() })
                .plants
                .extend(plants);
        }
        Ok(found.into_values().filter(|plants| !plants.plants.is_empty()).collect())
    }

    /// The sprites in the picture of the model at `path`.
    fn atlas(&mut self, path: &str) -> Result<Atlas> {
        let texture = self.only_file(path, ".texture.gbx")?;
        let picture = self.only_file(&texture, ".dds")?;
        let picture = self.texture(&picture)?;
        let size = [self.textures[picture].width, self.textures[picture].height];
        let bytes = self.read(&texture)?;
        let scale = after(&bytes, SPRITE_SIZE)?;
        // The flags of the sprites come before their size.
        let scale = Reader::new(scale.get(11 * 4..).context("size of sprites")?).f32()?;
        Ok(Atlas { picture, scale, sprites: sprites(&bytes, size)? })
    }

    fn only_file(&mut self, path: &str, ending: &str) -> Result<String> {
        let bytes = self.read(path)?;
        let head = crate::unpack::parse_head(&bytes).context("header")??;
        let mut files = head.ref_files.keys().filter_map(|&index| head.ref_path(path, index));
        // The map editor shows icons of the models.
        files
            .find(|file| norm(file).ends_with(ending) && !norm(file).contains("\\icondecal"))
            .with_context(|| format!("no {ending} in {path}"))
    }
}

impl Layers {
    fn read(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader::new(after(bytes, LAYERS)?);
        let version = r.u32()?;
        ensure!(version == 7, "image array version {version}");
        r.string()?;
        let mut tiles = HashMap::new();
        for _ in 0..r.len()? {
            let name = r.string()?;
            // How the picture lies on slopes comes first.
            r.skip(4 * 4)?;
            tiles.insert(name, r.f32()?);
            r.skip(8 * 4 + 2 * 4)?;
        }
        r.skip(2 * 4)?;
        Ok(Self { tiles, plants_folder: r.string()? })
    }
}

/// What follows the first part with this number.
fn after(bytes: &[u8], part: u32) -> Result<&[u8]> {
    // The class of a file is the number of its first part, too.
    const CLASS_END: usize = 13;
    let bytes = if bytes.starts_with(b"GBX") { bytes.get(CLASS_END..).unwrap_or_default() } else { bytes };
    let at = bytes.windows(4).position(|window| window == part.to_le_bytes());
    at.map(|at| &bytes[at + 4..]).with_context(|| format!("no part {part:#x}"))
}

/// Reads names that are only written the first time.
#[derive(Default)]
struct Names(Vec<String>);

impl Names {
    fn read(&mut self, r: &mut Reader) -> Result<String> {
        let (number, new) = id(r)?;
        if let Some(name) = new {
            self.0.push(name);
        }
        let known = match number & 0x3fffffff {
            0 => self.0.len(),
            known => known as usize,
        };
        self.0.get(known.wrapping_sub(1)).cloned().context("unknown name")
    }
}

/// The numbers of the models' files, and where every plant stands.
fn places(bytes: &[u8]) -> Result<(Vec<u32>, Vec<Place>)> {
    let mut r = Reader::new(after(bytes, PLANT_SETS)?);
    let version = r.u32()?;
    ensure!(version == 4, "plants version {version}");
    r.u32()?;
    let models = (0..r.len()?).map(|_| r.u32()).collect::<Result<Vec<_>>>()?;
    let mut names = Names::default();
    let mut places = Vec::new();
    for _level in 0..r.len()? {
        for _set in 0..r.len()? {
            for _ in 0..r.len()? {
                let model = r.u32()? as usize;
                let sprite = names.read(&mut r)?;
                let size = r.f32()?;
                r.skip(3 * 4)?;
                let at = [r.f32()?, r.f32()?];
                // How it is turned. All of them stand upright.
                r.skip(9 * 4 + 4)?;
                places.push(Place { model, sprite, size, at });
            }
        }
    }
    Ok((models, places))
}

fn sprites(bytes: &[u8], [width, height]: [u32; 2]) -> Result<HashMap<String, Sprite>> {
    let mut r = Reader::new(after(bytes, SPRITES)?);
    r.u32()?;
    let version = r.u32()?;
    ensure!(version == 3, "sprites version {version}");
    r.skip(3 * 4)?;
    let mut names = Names::default();
    let mut sprites = HashMap::new();
    for _ in 0..r.len()? {
        let name = names.read(&mut r)?;
        names.read(&mut r)?;
        let mut number = || r.u32().map(|number| number as f32);
        let grid = [number()?, number()?];
        let [x, y, wide, high] = [number()?, number()?, number()?, number()?];
        r.f32()?;
        let root = r.f32()?;
        r.skip(2 * 4)?;
        // Counted from the bottom of the picture.
        let edges = [x / grid[0], 1.0 - (y + high) / grid[1], (x + wide) / grid[0], 1.0 - y / grid[1]];
        let size = [wide / grid[0] * width as f32 / height as f32, high / grid[1]];
        sprites.insert(name, Sprite { edges, size, root });
    }
    Ok(sprites)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(numbers: &[u32]) -> Vec<u8> {
        numbers.iter().flat_map(|number| number.to_le_bytes()).collect()
    }

    fn text(text: &str) -> Vec<u8> {
        [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
    }

    #[test]
    fn plants_name_their_sprite_once() {
        let float = f32::to_bits;
        let place = |x: f32| {
            let mut place = [0; 16];
            (place[0], place[4], place[5]) = (float(0.05), float(x), float(0.25));
            numbers(&place)
        };
        let bytes = [
            numbers(&[PLANT_SETS, 4, 10, 1, 7, 1, 1, 2, 0, 3, 0x4000_0000]),
            text("Grass-A"),
            place(0.5),
            numbers(&[0, 0x4000_0001]),
            place(0.75),
        ]
        .concat();
        let (models, places) = places(&bytes).unwrap();
        assert_eq!(models, [7]);
        let read: Vec<_> = places.iter().map(|p| (p.sprite.as_str(), p.size, p.at)).collect();
        assert_eq!(read, [("Grass-A", 0.05, [0.5, 0.25]), ("Grass-A", 0.05, [0.75, 0.25])]);
    }

    #[test]
    fn a_sprite_is_a_part_of_its_picture() {
        let float = f32::to_bits;
        let bytes = [
            numbers(&[SPRITES, 0, 3, 1, 2, 3, 1, 0x4000_0000]),
            text("Grass-A"),
            numbers(&[0x4000_0000]),
            text("Grass"),
            numbers(&[64, 64, 16, 32, 2, 4, float(0.5), float(0.1), float(1.0), 1]),
        ]
        .concat();
        let sprite = sprites(&bytes, [4096, 2048]).unwrap()["Grass-A"];
        let edges = [0.25, 28.0 / 64.0, 18.0 / 64.0, 0.5];
        assert_eq!(sprite, Sprite { edges, size: [0.0625, 0.0625], root: 0.1 });
    }
}
