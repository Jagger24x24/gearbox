use anyhow::{Context, Result, bail, ensure};
use gearbox_gbx::reader::Reader;

pub(crate) const CLASS: u32 = 0x0905_6000;

// Stop before the stream reference. Visuals can follow shared streams.
pub(crate) fn header(r: &mut Reader) -> Result<usize> {
    ensure!(r.u32()? == CLASS, "vertex stream chunk");
    let version = r.u32()?;
    ensure!(matches!(version, 1 | 2), "vertex stream version {version}");
    let count = r.len()?;
    r.skip(4)?;
    Ok(count)
}

// Attributes are stored in separate arrays, in declaration order.
pub(crate) fn declarations(r: &mut Reader, count: usize) -> Result<Vec<(u32, u32, usize)>> {
    let mut fields = Vec::new();
    for _ in 0..r.len()? {
        let flags = r.u32()?;
        if r.u32()? & 0xffc != 0 {
            r.skip(4)?;
        }
        let (semantic, ty) = (flags & 511, flags >> 9 & 511);
        let size = match (semantic, ty) {
            (_, 1) => 8,
            (5 | 6, 2) | (_, 4 | 5 | 14) => 4,
            (_, 2) => 12,
            (_, 3) => 16,
            _ => bail!("vertex type {ty}, semantic {semantic}"),
        };
        fields.push((semantic, ty, count.checked_mul(size).context("vertex array too large")?));
    }
    r.bool32()?;
    Ok(fields)
}

/// The directions along a surface, which the player works out itself.
const TANGENTS: std::ops::RangeInclusive<u32> = 18..=21;

/// The places on a texture, up to eight pairs of numbers.
const TEXTURE_PLACES: std::ops::RangeInclusive<u32> = 10..=17;
/// The steps that they are rounded to: an eighth of a pixel of the largest textures.
const TEXTURE_STEPS: f32 = 16384.0;

const POSITION: u32 = 0;
/// The steps that positions are rounded to in each meter.
const POSITION_STEPS: f32 = 2048.0;

/// Make a file's meshes compress better: blank what nothing reads and round the places on textures.
/// Positions are only rounded if they are just for looks, for some give a shape to drive on.
pub fn simplify(file: &mut [u8], only_for_looks: bool) {
    let class = CLASS.to_le_bytes();
    let starts = file.windows(4).enumerate().filter(|(_, word)| *word == class);
    for start in starts.map(|(start, _)| start).collect::<Vec<_>>() {
        for (semantic, kind, part) in parts(&file[start..]).unwrap_or_default() {
            let part = &mut file[start + part.start..start + part.end];
            if TANGENTS.contains(&semantic) {
                part.fill(0);
            } else if TEXTURE_PLACES.contains(&semantic) && kind == 1 {
                part.as_chunks_mut().0.iter_mut().for_each(|number| round(number, TEXTURE_STEPS));
            } else if only_for_looks && (semantic, kind) == (POSITION, 2) {
                part.as_chunks_mut().0.iter_mut().for_each(|number| round(number, POSITION_STEPS));
            }
        }
    }
}

fn round(bytes: &mut [u8; 4], steps: f32) {
    let rounded = (f32::from_le_bytes(*bytes) * steps).round() / steps;
    if rounded.is_finite() {
        *bytes = rounded.to_le_bytes();
    }
}

/// The meaning and the type of each part of a stream of vertices, and where it is.
fn parts(data: &[u8]) -> Option<Vec<(u32, u32, std::ops::Range<usize>)>> {
    let end = crate::nodes::vertex_stream_end(data)?;
    let mut reader = Reader::new(data);
    let count = header(&mut reader).ok()?;
    reader.skip(4).ok()?;
    let fields = declarations(&mut reader, count).ok()?;
    let mut start = end - fields.iter().map(|(_, _, bytes)| bytes).sum::<usize>();
    let mut found = Vec::new();
    for (semantic, kind, bytes) in fields {
        found.push((semantic, kind, start..start + bytes));
        start += bytes;
    }
    Some(found)
}
