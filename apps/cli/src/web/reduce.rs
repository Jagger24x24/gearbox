//! Leaves out what the player never shows, such as the finest levels of textures.

use std::io::Write;
use std::process::{Command, Stdio};

use gearbox_packs::vertex::simplify;
use gearbox_packs::visual::{Texture, write_full_width};
use gearbox_packs::webm;
use image::imageops::{FilterType, resize};

/// The largest side of a picture of colors.
const LARGEST: u32 = 2048;
/// The same for the skins of countries, and for textures that no material has.
const LARGEST_SKIN: u32 = 1024;
/// The drivers in the colors of countries, who are small on the screen.
const LARGEST_PILOT: u32 = 512;
/// The banners of the ranks, which are many and large.
const LARGEST_RANK: u32 = 1024;
const LARGEST_UNUSED: u32 = 256;
/// Textures from this size on lose their finest level if it differs less than this from the next.
const LEAST_REDUCED: u32 = 512;
const FAINT: f64 = 9.0;
/// The largest side of a map of numbers, such as bumps. The player skips larger levels.
const LARGEST_NUMBERS: u32 = 1024;
const HEADER: usize = 128;
const HEADER_DX10: usize = HEADER + 20;

/// A file as the player needs it. `is_unused` tells that no material has this texture.
pub fn reduced(path: &str, mut bytes: Vec<u8>, is_unused: bool) -> Vec<u8> {
    let path = path.to_lowercase();
    if bytes.starts_with(b"GBX") {
        simplify(&mut bytes, false);
        return bytes;
    }
    let smaller = if is_unused {
        smaller_texture(&bytes, LARGEST_UNUSED)
    } else if path.contains("skins\\models\\characterpilot\\stadium_") {
        smaller_texture(&bytes, LARGEST_PILOT)
    } else if path.contains("\\menus\\pagematchmakingmain\\") {
        smaller_texture(&bytes, LARGEST_RANK)
    } else if path.contains("skins\\models\\") {
        without_faint_level(smaller_texture(&bytes, LARGEST_SKIN).unwrap_or_else(|| bytes.clone()))
    } else if path.contains("\\media\\texture\\") {
        without_faint_level(smaller_texture(&bytes, LARGEST).unwrap_or_else(|| bytes.clone()))
    } else if path.starts_with("skins/any/") && path.ends_with(".webm") {
        // A sign shows only one picture of its video.
        webm::still(&bytes)
    } else if path.starts_with("media\\musics\\") {
        smaller_music(&bytes)
    } else {
        None
    };
    smaller.unwrap_or(bytes)
}

/// Drop the finest level when the next one shows nearly the same.
fn without_faint_level(file: Vec<u8>) -> Option<Vec<u8>> {
    let side = |file: &[u8]| file.get(16..20)?.try_into().ok().map(u32::from_le_bytes);
    let half =
        side(&file).filter(|&side| side >= LEAST_REDUCED).and_then(|side| smaller_texture(&file, side / 2));
    match half {
        Some(half) if difference(&file, &half).is_some_and(|difference| difference < FAINT) => Some(half),
        _ => Some(file),
    }
}

/// How much two sizes of a texture differ on average, in steps of 255.
fn difference(file: &[u8], half: &[u8]) -> Option<f64> {
    let picture = |file: &[u8]| Texture::decode("", file.to_vec()).ok()?.rgba8().ok();
    let (fine, coarse) = (picture(file)?, picture(half)?);
    let coarse = resize(&coarse, fine.width(), fine.height(), FilterType::Triangle);
    let squares = fine.as_raw().iter().zip(coarse.as_raw()).map(|(&a, &b)| f64::from(a.abs_diff(b)).powi(2));
    // Most textures have three channels, and the fourth is the same everywhere.
    Some((squares.sum::<f64>() / f64::from(fine.width() * fine.height()) / 3.0).sqrt())
}

/// Music at half its size, if the ffmpeg program is there to encode it.
fn smaller_music(file: &[u8]) -> Option<Vec<u8>> {
    let arguments =
        ["-v", "error", "-i", "-", "-map", "0:a", "-c:a", "libvorbis", "-q:a", "2", "-f", "ogg", "-"];
    let mut ffmpeg =
        Command::new("ffmpeg").args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    let mut input = ffmpeg.stdin.take()?;
    let smaller = std::thread::scope(|scope| {
        // An early end of ffmpeg shows in its status.
        scope.spawn(move || _ = input.write_all(file));
        ffmpeg.wait_with_output()
    });
    smaller
        .ok()
        .filter(|output| output.status.success() && output.stdout.len() < file.len())
        .map(|o| o.stdout)
}

/// The size in bytes of a block of 4×4 pixels, and the largest side worth keeping of `largest`.
fn block(code: &[u8], dxgi: u32, largest: u32) -> Option<(u32, u32)> {
    match (code, dxgi) {
        (b"DXT1", _) | (b"DX10", 70..=72) => Some((8, largest)),
        (b"DXT3" | b"DXT5", _) | (b"DX10", 73..=78 | 97..=99) => Some((16, largest)),
        (b"ATI1" | b"BC4U", _) | (b"DX10", 79..=81) => Some((8, largest.min(LARGEST_NUMBERS))),
        (b"ATI2" | b"BC5U", _) | (b"DX10", 82..=84) => Some((16, largest.min(LARGEST_NUMBERS))),
        _ => None,
    }
}

/// A compressed texture without its finest levels.
fn smaller_texture(file: &[u8], largest: u32) -> Option<Vec<u8>> {
    let number = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
    if !file.starts_with(b"DDS ") {
        return None;
    }
    let (height, width, mut levels) = (number(12)?, number(16)?, number(28)?);
    let is_new = file.get(84..88)? == b"DX10";
    let header = if is_new { HEADER_DX10 } else { HEADER };
    let (bytes, largest) = block(&file[84..88], if is_new { number(HEADER)? } else { 0 }, largest)?;
    let is_flat = number(112)? == 0 && (!is_new || number(HEADER + 12)? <= 1);
    let size = |width: u32, height: u32| (width.div_ceil(4) * height.div_ceil(4) * bytes) as usize;
    let (mut small_width, mut small_height, mut skipped) = (width, height, 0);
    while levels > 1 && small_width.max(small_height) > largest && small_width.min(small_height) > 4 {
        skipped += size(small_width, small_height);
        (small_width, small_height, levels) = (small_width / 2, small_height / 2, levels - 1);
    }
    if skipped == 0 || !is_flat {
        return None;
    }
    let mut smaller = file[..header].to_vec();
    smaller.extend(file.get(header + skipped..)?);
    for (at, value) in
        [(12, small_height), (16, small_width), (20, size(small_width, small_height) as u32), (28, levels)]
    {
        smaller[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    write_full_width(&mut smaller, width);
    Some(smaller)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(code: &[u8; 4], bytes: usize) -> Vec<u8> {
        let mut file = vec![0; HEADER];
        file[..4].copy_from_slice(b"DDS ");
        for (at, value) in [
            (4, 124u32),
            (8, 0xA_1007),
            (12, 4096),
            (16, 4096),
            (28, 13),
            (76, 32),
            (80, 4),
            (108, 0x40_1008),
        ] {
            file[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        file[84..88].copy_from_slice(code);
        for level in 0..13u32 {
            let blocks = (4096u32 >> level).div_ceil(4).pow(2) as usize;
            file.extend(std::iter::repeat_n(level as u8, blocks * bytes));
        }
        file
    }

    #[test]
    fn fine_levels_are_left_out_and_the_rest_stays() {
        for (code, bytes, side) in [(b"DXT1", 8, 2048), (b"ATI2", 16, 1024)] {
            let smaller = smaller_texture(&texture(code, bytes), LARGEST).unwrap();
            assert_eq!(smaller[HEADER], (4096u32 / side).ilog2() as u8);
            let texture = Texture::decode("A.dds", smaller).unwrap();
            assert_eq!((texture.width, texture.height, texture.full_width), (side, side, 4096));
        }
        let font = reduced("Media\\Fonts\\A.dds", texture(b"DXT1", 8), false);
        assert_eq!(Texture::decode("A.dds", font).unwrap().full_width, 4096);
    }

    #[test]
    fn a_level_that_adds_nothing_is_left_out_too() {
        let mut file = texture(b"DXT1", 8);
        file[HEADER..].fill(0);
        let plain = reduced("Stadium\\Media\\Texture\\A.dds", file.clone(), false);
        let sizes = |file| Texture::decode("A.dds", file).map(|texture| (texture.width, texture.full_width));
        assert_eq!(sizes(plain).unwrap(), (1024, 4096));
        // Black and white blocks in turn, which average to gray at the next level.
        let (white, black) = ([255, 255, 255, 255, 0, 0, 0, 0], [0; 8]);
        let finest = file[HEADER..].as_chunks_mut::<8>().0.iter_mut().take(1024 * 1024 + 512 * 512);
        finest.enumerate().for_each(|(number, block)| *block = if number % 2 == 0 { white } else { black });
        let detailed = reduced("Stadium\\Media\\Texture\\A.dds", file, false);
        assert_eq!(sizes(detailed).unwrap(), (2048, 4096));
    }
}
