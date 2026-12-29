//! The light that the game's editor computed for a map, and keeps in it.

use std::io::Read;

use anyhow::{Context, Result, bail, ensure};

use crate::reader::Reader;

/// The layouts that are known here.
const VERSION: u32 = 10;
const CACHE_VERSION: u32 = 13;
const MAPPING_VERSION: u32 = 9;
const CACHE_CHUNK: u32 = 0x0602_201A;
const AIR_VERSION: u32 = 0x5B;
/// The numbers of the map's own objects start here if it also has patches on its decoration.
const FIRST_OBJECT: u32 = 0x4000;

/// Pictures of light in WebP, in which every lit mesh of the map has its own patch.
#[derive(Debug, Clone, Default)]
pub struct Lightmap {
    /// What arrives from the sky and from other surfaces, and what arrives straight from lamps.
    pub pictures: [Vec<u8>; 2],
    /// The light of the brightest texel of each of those.
    pub scales: [f32; 2],
    /// How many texels the patches are measured in, along both sides.
    pub size: [u32; 2],
    pub patches: Vec<Patch>,
    /// The number of the map's first block. The numbers below it are the blocks of its decoration.
    pub first_object: u32,
    pub air: Option<AirLight>,
}

/// The light in the air, for what moves: a grid of points, cut into blocks whose level layers are spread
/// over pictures in WebP.
#[derive(Debug, Clone, Default)]
pub struct AirLight {
    /// The mean light around, how open the sky is, how much more comes from above than from below, and the
    /// light of lamps.
    pub pictures: [Vec<u8>; 4],
    /// The brightest light in all of them but the second.
    pub scales: [f32; 3],
    pub blocks: Vec<AirBlock>,
    /// The corner in the pictures of each layer of each block, from the lowest up. Those that lie in the
    /// ground have none.
    pub layers: Vec<Option<[u32; 2]>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirBlock {
    pub low: [u32; 3],
    pub high: [u32; 3],
    /// How many metres lie between two points, and the place of the point zero.
    pub step: [f32; 3],
    pub start: [f32; 3],
}

impl AirBlock {
    pub fn size(&self) -> [u32; 3] {
        std::array::from_fn(|axis| self.high[axis] - self.low[axis])
    }
}

/// Where the light of one mesh is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patch {
    /// The number of its block or item: the map's blocks, then its baked blocks, then its items.
    pub object: u32,
    /// Which of the object's meshes it is.
    pub mesh: u32,
    pub corner: [u16; 2],
    pub size: [u16; 2],
}

/// `objects` is how many blocks and items the map has. Maps without light have nothing.
pub(super) fn read(r: &mut Reader, objects: usize) -> Result<Option<Lightmap>> {
    ensure!(!r.bool32()?, "unknown kind of lightmap");
    if !r.bool32()? {
        return Ok(None);
    }
    r.skip(8)?;
    let version = r.u32()?;
    ensure!(version == VERSION, "lightmap version {version}");
    let (mut pictures, mut air_pictures) = (Vec::new(), Vec::new());
    for _ in 0..r.count(12)? {
        pictures.push(r.data()?);
        // The same light for bumps.
        r.data()?;
        air_pictures.push(r.data()?);
    }
    let cache = unpacked(r)?;
    let mut cache = Reader::new(&cache);
    let (scales, size, patches) = cache_node(&mut cache)?;
    let air = air_pictures.first().and_then(|pictures| air(&mut cache, pictures).ok());
    // A third picture leaves out some of the lamps.
    let ([around, lamps, ..], [around_scale, lamps_scale, ..]) = (&pictures[..], &scales[..]) else {
        bail!("{} light pictures with {} scales", pictures.len(), scales.len());
    };

    let first_object =
        if patches.iter().any(|patch| patch.object as usize >= objects) { FIRST_OBJECT } else { 0 };
    Ok(Some(Lightmap {
        pictures: [around.to_vec(), lamps.to_vec()],
        scales: [*around_scale, *lamps_scale],
        size,
        patches,
        first_object,
        air,
    }))
}

fn unpacked(r: &mut Reader) -> Result<Vec<u8>> {
    let size = r.u32()? as usize;
    let packed = r.data()?;
    let mut bytes = Vec::new();
    flate2::read::ZlibDecoder::new(packed).take(size as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() == size, "{} unpacked bytes instead of {size}", bytes.len());
    Ok(bytes)
}

fn cache_node(r: &mut Reader) -> Result<(Vec<f32>, [u32; 2], Vec<Patch>)> {
    let mut found = None;
    r.chunks("CHmsLightMapCache", |r, id, _| {
        if id == CACHE_CHUNK {
            found = Some(cache(r)?);
        }
        Ok(id == CACHE_CHUNK)
    })?;
    found.context("no patches")
}

fn cache(r: &mut Reader) -> Result<(Vec<f32>, [u32; 2], Vec<Patch>)> {
    let version = r.u32()?;
    ensure!(version == CACHE_VERSION, "light cache version {version}");
    for _ in 0..r.count(20)? {
        r.skip(20)?;
    }
    // How finely the light was computed.
    r.skip(36)?;
    let scales = (0..r.count(66)?).map(|_| scale(r)).collect::<Result<_>>()?;
    r.skip(8)?;
    let (size, patches) = mapping(r)?;
    Ok((scales, size, patches))
}

/// The scale of a picture.
fn scale(r: &mut Reader) -> Result<f32> {
    // The time of the day, and the brightest light that the mood allows.
    r.skip(16)?;
    let scale = r.f32()?;
    // How strong the sky was, the light in the shade, the kind of lamps, and the scales for bumps.
    r.skip(46)?;
    Ok(scale)
}

/// What follows the node.
fn air(r: &mut Reader, pictures: &[u8]) -> Result<AirLight> {
    let version = r.u32()?;
    ensure!(version == AIR_VERSION, "air light version {version}");
    // The sizes of the largest pictures, and how the light was computed.
    r.skip(36)?;
    let (mut scales, mut ends) = ([0.0; 3], [0; 3]);
    for (scale, end) in scales.iter_mut().zip(&mut ends) {
        (*scale, *end) = (r.f32()?, r.u32()? as usize);
    }
    let [first, second, third] = ends;
    let part = |range| pictures.get(range).map(<[u8]>::to_vec).context("short air pictures");
    let pictures =
        [part(0..first)?, part(first..second)?, part(second..third)?, part(third..pictures.len())?];
    // The size of the grid of blocks.
    r.skip(12)?;
    let blocks = (0..r.count(60)?).map(|_| air_block(r)).collect::<Result<Vec<_>>>()?;
    let count = r.count(8)?;
    ensure!(
        count == blocks.iter().map(|block| block.size()[1] as usize).sum(),
        "{count} layers of air light"
    );
    let mut layer = || {
        let corner = [r.u32()?, r.u32()?];
        Ok((corner[0] != u32::MAX).then_some(corner))
    };
    let layers = (0..count).map(|_| layer()).collect::<Result<_>>()?;
    Ok(AirLight { pictures, scales, blocks, layers })
}

fn air_block(r: &mut Reader) -> Result<AirBlock> {
    // Its corner in the grid of blocks.
    r.skip(12)?;
    let mut whole = || Ok::<_, anyhow::Error>([r.u32()?, r.u32()?, r.u32()?]);
    let (low, high) = (whole()?, whole()?);
    let mut metres = || Ok::<_, anyhow::Error>([r.f32()?, r.f32()?, r.f32()?]);
    let (step, start) = (metres()?, metres()?);
    ensure!((0..3).all(|axis| low[axis] <= high[axis] && high[axis] < 1 << 12), "odd block of air light");
    Ok(AirBlock { low, high, step, start })
}

fn mapping(r: &mut Reader) -> Result<([u32; 2], Vec<Patch>)> {
    let version = r.u32()?;
    ensure!(version == MAPPING_VERSION, "light mapping version {version}");
    r.skip(4)?;
    let size = [r.u32()?, r.u32()?];
    ensure!(!size.contains(&0), "empty light mapping");
    // The box around everything.
    r.skip(28)?;
    let count = r.u32()? as usize;
    unpacked(r)?;
    let [names, corners, sizes] = [table(r, count, 8)?, table(r, count, 4)?, table(r, count, 4)?];
    let short = |bytes: &[u8], at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let pair = |table: &[u8], row: usize| [short(table, row * 4), short(table, row * 4 + 2)];
    let word = |at: usize| u32::from_le_bytes([names[at], names[at + 1], names[at + 2], names[at + 3]]);
    let patches = (0..count).map(|row| Patch {
        // The two lowest bits are something else, and always zero.
        object: word(row * 8 + 4) >> 2,
        mesh: word(row * 8),
        corner: pair(&corners, row),
        size: pair(&sizes, row),
    });
    Ok((size, patches.collect()))
}

/// A column of the table of patches.
fn table(r: &mut Reader, rows: usize, row_bytes: usize) -> Result<Vec<u8>> {
    let bytes = unpacked(r)?;
    ensure!(rows.checked_mul(row_bytes) == Some(bytes.len()), "short light table");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn packed(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        encoder.write_all(bytes).unwrap();
        let packed = encoder.finish().unwrap();
        [words(&[bytes.len() as u32]), data(&packed)].concat()
    }

    fn data(bytes: &[u8]) -> Vec<u8> {
        [words(&[bytes.len() as u32]), bytes.to_vec()].concat()
    }

    fn frame(scale: f32) -> Vec<u8> {
        let mut bytes = vec![0; 66];
        bytes[16..20].copy_from_slice(&scale.to_le_bytes());
        bytes
    }

    fn chunk(objects: [u32; 2]) -> Vec<u8> {
        let cache = [
            words(&[CACHE_VERSION, 1, 0, 0, 0, 0, 0]),
            vec![0; 36],
            words(&[2]),
            frame(3.5),
            frame(1.5),
            vec![0; 8],
            words(&[MAPPING_VERSION, 1, 2048, 1024]),
            vec![0; 28],
            words(&[2]),
            packed(&[0; 8]),
            packed(&words(&[0, objects[0] << 2, 7, objects[1] << 2])),
            packed(&words(&[1 | 3 << 16, 5 | 7 << 16])),
            packed(&words(&[2 | 4 << 16, 6 | 8 << 16])),
        ]
        .concat();
        let skippable = u32::from_le_bytes(*b"PIKS");
        let ends = [2.0f32.to_bits(), 1, 3.0f32.to_bits(), 3, 4.0f32.to_bits(), 6];
        let metres = [16.0f32, 16.0, 16.0, -312.0, -70.0, -8.0].map(f32::to_bits);
        let block = [words(&[0, 0, 0, 1, 2, 3, 5, 4, 9]), words(&metres)].concat();
        let air = [
            words(&[AIR_VERSION]),
            vec![0; 36],
            words(&ends),
            words(&[128, 112, 32, 1]),
            block,
            words(&[2, u32::MAX, u32::MAX, 7, 8]),
        ];
        let node = [words(&[CACHE_CHUNK, skippable]), data(&cache), words(&[0xFACA_DE01]), air.concat()];
        let pictures = [&b"around"[..], b"bumps", b"abbcccdd", b"lamps", b"", b""];
        [words(&[0, 1, 0, 0, VERSION, 2]), pictures.map(data).concat(), packed(&node.concat())].concat()
    }

    #[test]
    fn finds_the_patch_of_each_mesh() {
        let bytes = chunk([0, 4]);
        let light = read(&mut Reader::new(&bytes), 5).unwrap().unwrap();
        assert_eq!(light.pictures, [b"around".to_vec(), b"lamps".to_vec()]);
        assert_eq!(light.scales, [3.5, 1.5]);
        assert_eq!(light.size, [2048, 1024]);
        assert_eq!(light.first_object, 0);
        assert_eq!(light.patches[1], Patch { object: 4, mesh: 7, corner: [5, 7], size: [6, 8] });
    }

    #[test]
    fn finds_the_light_in_the_air() {
        let bytes = chunk([0, 4]);
        let air = read(&mut Reader::new(&bytes), 5).unwrap().unwrap().air.unwrap();
        assert_eq!(air.pictures, [b"a".to_vec(), b"bb".to_vec(), b"ccc".to_vec(), b"dd".to_vec()]);
        assert_eq!(air.scales, [2.0, 3.0, 4.0]);
        assert_eq!((air.blocks[0].size(), air.blocks[0].start), ([4, 2, 6], [-312.0, -70.0, -8.0]));
        assert_eq!(air.layers, [None, Some([7, 8])]);
    }

    #[test]
    fn numbers_the_decoration_first() {
        let bytes = chunk([3, FIRST_OBJECT + 2]);
        let light = read(&mut Reader::new(&bytes), 5).unwrap().unwrap();
        assert_eq!(light.first_object, FIRST_OBJECT);
        assert_eq!(light.patches.iter().map(|patch| patch.object).collect::<Vec<_>>(), [3, FIRST_OBJECT + 2]);
    }
}
