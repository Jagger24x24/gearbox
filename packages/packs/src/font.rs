//! The game's bitmap fonts: large antialiased glyphs on a few texture pages.

use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use gearbox_gbx::reader::Reader;

const GLYPHS: u32 = 0x0904e009;
/// Sizes in the file count 64ths of a pixel.
const PIXEL: f32 = 64.;

/// Distances are in pixels of the page, from the pen position on the baseline, y up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// Left, top, right and bottom on the page, from 0 to 1 downwards.
    pub source: [f32; 4],
    pub advance: f32,
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
    pub top: f32,
    pub page: u16,
}

#[derive(Clone, Debug)]
pub struct Font {
    pub line_height: f32,
    pub glyphs: HashMap<char, Glyph>,
}

impl Font {
    /// Decode an unpacked `.Font.Gbx`.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let chunk = GLYPHS.to_le_bytes();
        let at = bytes.windows(4).position(|window| window == chunk).context("font without glyphs")?;
        let mut r = Reader::new(&bytes[at + 4..]);
        let version = r.u32()?;
        ensure!(version == 1, "font glyph version {version}");
        let line_height = r.u32()? as f32 / PIXEL;
        r.u32()?;
        let mut glyphs = HashMap::new();
        for _ in 0..r.len()? {
            let character = r.u32()?;
            let [left, top, right, bottom] = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
            let mut size = || -> Result<f32> { Ok(f32::from(r.u16()? as i16) / PIXEL) };
            let glyph = Glyph {
                source: [left, 1. - top, right, 1. - bottom],
                advance: size()?,
                left: size()?,
                right: size()?,
                bottom: size()?,
                top: size()?,
                page: r.u16()?,
            };
            if let Some(character) = char::from_u32(character) {
                glyphs.insert(character, glyph);
            }
        }
        ensure!(line_height > 0. && !glyphs.is_empty(), "empty font");
        Ok(Self { line_height, glyphs })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_records_become_page_areas_and_pixels() {
        let mut bytes = b"GBX".to_vec();
        for value in [GLYPHS, 1, 100 * 64, 80 * 64, 1, 'A' as u32] {
            bytes.extend(value.to_le_bytes());
        }
        for value in [0.25f32, 1., 0.5, 0.75] {
            bytes.extend(value.to_le_bytes());
        }
        for value in [40i16, -1, 41, -20, 80].map(|pixels| pixels * 64) {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(3u16.to_le_bytes());
        let font = Font::decode(&bytes).unwrap();
        assert_eq!(font.line_height, 100.);
        let expected = Glyph {
            source: [0.25, 0., 0.5, 0.25],
            advance: 40.,
            left: -1.,
            right: 41.,
            bottom: -20.,
            top: 80.,
            page: 3,
        };
        assert_eq!(font.glyphs[&'A'], expected);
    }
}
