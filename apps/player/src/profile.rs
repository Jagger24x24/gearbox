//! What the drivers of runs look like.

use gearbox_platform::fs;
use std::path::{Path, PathBuf};

use gearbox_gbx::replay::Ghost;
use gearbox_packs::install::{self, Game as Install};
use sha2::{Digest, Sha256};

/// The hue of a color, from 0 to 1. Grays have none.
pub fn hue([red, green, blue]: [f32; 3]) -> Option<f32> {
    let most = red.max(green).max(blue);
    let range = most - red.min(green).min(blue);
    if range <= 0.0 {
        return None;
    }
    let sixths = match most {
        _ if most == red => (green - blue) / range,
        _ if most == green => 2.0 + (blue - red) / range,
        _ => 4.0 + (red - green) / range,
    };
    Some((sixths / 6.0).rem_euclid(1.0))
}

/// The file of the skin in a run. The player's own files come before the copies that the game uploads
/// and downloads, as those lack the body. A file that changed since the run is better than none.
pub fn skin_file(install: &Install, ghost: &Ghost) -> Option<PathBuf> {
    let maps = install::maps_dirs(Some(install));
    let own = |path: &str| {
        let path = path.replace('\\', "/");
        let mut files = maps.iter().filter_map(|maps| Some(maps.parent()?.join(&path)));
        files.find(|file| fs::is_file(file))
    };
    let same = |(path, checksum): &(String, Option<[u8; 32]>)| {
        let checksum = checksum.as_ref()?;
        own(path).filter(|file| has_checksum(file, checksum)).or_else(|| install::download(install, checksum))
    };
    ghost.skins.iter().find_map(same).or_else(|| ghost.skins.iter().find_map(|(path, _)| own(path)))
}

fn has_checksum(file: &Path, checksum: &[u8; 32]) -> bool {
    fs::read(file).is_ok_and(|bytes| Sha256::digest(bytes)[..] == checksum[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_has_the_hue_it_was_made_from() {
        for hue_before in [0.0, 0.2, 0.45, 0.75, 0.9] {
            let found = hue(gearbox_render::paint::rgb(hue_before)).unwrap();
            assert!((found - hue_before).abs() < 1e-4, "{found} for {hue_before}");
        }
        assert_eq!(hue([0.5; 3]), None);
    }
}
