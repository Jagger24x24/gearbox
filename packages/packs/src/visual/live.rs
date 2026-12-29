//! The signs and the emblem that Nadeo's servers last sent the game: the track of the day on the
//! screens around a track, and the season on the road of its campaign.

use super::*;
use crate::install::{self, LivePicture};
use gearbox_gbx::Map;
use gearbox_platform::fs;
use std::path::{Path, PathBuf};

const SEASONS: [&str; 4] = ["Winter", "Spring", "Summer", "Fall"];
/// Emblems have this size, and signs of their shape another.
const EMBLEM_SIZE: [u32; 2] = [1024; 2];
/// The packs' own pictures, by the shape of the screen, and the place of the emblem.
const SCREENS: [(&str, u32); 3] = [("ad1x1screen.dds", 1), ("ad2x1screen.dds", 2), ("ad4x1screen.dds", 4)];
/// The sign over a start, a checkpoint and a finish.
const ARCH: (&str, u32) = ("racead6x1.dds", 4);
const EMBLEM: &str = "decalsponsor1x1biga_d.dds";

impl VisualCache {
    /// Replace the pictures of the packs with the ones the game would show on this map.
    /// Only tracks played as part of their campaign have the emblem of its season.
    pub fn show_live(&mut self, map: &Map, scene: &mut Scene, pictures: &[LivePicture], in_campaign: bool) {
        for (file, shape) in SCREENS {
            self.show_instead(file, newest_sign(pictures, shape));
        }
        keep_emblems(pictures, &install::data_dir().join("seasons"));
        if !in_campaign {
            return;
        }
        self.show_over_starts(scene, newest_sign(pictures, ARCH.1));
        let Some(season) = map.name.as_deref().and_then(campaign_season) else { return };
        let kept = kept_emblem(&install::data_dir().join("seasons"), season);
        self.show_instead(EMBLEM, emblem_of(pictures, season).or(kept.as_ref()));
    }

    fn show_instead(&mut self, file: &str, picture: Option<&LivePicture>) {
        let replaced = self.textures_of(file);
        if replaced.is_empty() {
            return;
        }
        let Some(texture) = picture.and_then(|picture| self.live_texture(file, picture)) else { return };
        for binding in self.materials.iter_mut().flat_map(|material| &mut material.textures) {
            if replaced.contains(&binding.texture) {
                binding.texture = texture;
            }
        }
    }

    /// Only starts show it. Checkpoints and finishes keep the picture of the packs.
    fn show_over_starts(&mut self, scene: &mut Scene, picture: Option<&LivePicture>) {
        let replaced = self.textures_of(ARCH.0);
        if replaced.is_empty() {
            return;
        }
        let Some(texture) = picture.and_then(|picture| self.live_texture(ARCH.0, picture)) else { return };
        for instance in scene.instances.iter_mut().filter(|instance| instance.name.contains("Start")) {
            let originals: Vec<_> =
                self.meshes[instance.mesh_id].submeshes.iter().map(|submesh| submesh.material).collect();
            for original in originals {
                let shown = instance.material_overrides.get(&original).copied().unwrap_or(original);
                let is_sign = |binding: &TextureBinding| replaced.contains(&binding.texture);
                if !self.materials[shown].textures.iter().any(is_sign) {
                    continue;
                }
                let mut material = self.materials[shown].clone();
                for binding in material.textures.iter_mut().filter(|binding| is_sign(binding)) {
                    binding.texture = texture;
                }
                let material = self.intern_material(format!("{}#start", material.name), material);
                instance.material_overrides.insert(original, material);
            }
        }
    }

    fn textures_of(&self, file: &str) -> Vec<TextureId> {
        let is_file = |texture: &Texture| norm(&texture.name).rsplit('\\').next() == Some(file);
        (0..self.textures.len()).filter(|&i| is_file(&self.textures[i])).collect()
    }

    fn live_texture(&mut self, file: &str, picture: &LivePicture) -> Option<TextureId> {
        let name = picture.file.display().to_string();
        let decoded = fs::read(&picture.file)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Texture::decode(&name, bytes));
        match decoded {
            Ok(texture) => Some(self.add_texture(name, texture)),
            Err(error) => {
                self.report("live sign", file, format!("{error:#}"));
                None
            }
        }
    }
}

/// Clubs send pictures of the same size at any time, but the emblem comes when its season opens.
fn is_emblem(picture: &LivePicture) -> bool {
    const OPENING: u64 = 10 * 86_400;
    let opens_season = season_at(picture.sent) != season_at(picture.sent.saturating_sub(OPENING));
    picture.size == EMBLEM_SIZE && opens_season
}

/// The first emblem that was sent in a season.
fn emblem_of(pictures: &[LivePicture], season: u64) -> Option<&LivePicture> {
    let of_season = |p: &&LivePicture| is_emblem(p) && season_at(p.sent) == season;
    pictures.iter().filter(of_season).min_by_key(|picture| picture.sent)
}

fn emblem_file(folder: &Path, season: u64) -> PathBuf {
    folder.join(format!("{} {}.dds", SEASONS[(season % 4) as usize], season / 4))
}

fn kept_emblem(folder: &Path, season: u64) -> Option<LivePicture> {
    let file = emblem_file(folder, season);
    fs::is_file(&file).then_some(LivePicture { file, size: EMBLEM_SIZE, sent: 0 })
}

/// The game deletes old downloads, so keep an emblem of every season that comes by.
fn keep_emblems(pictures: &[LivePicture], folder: &Path) {
    for emblem in pictures.iter().filter(|picture| is_emblem(picture)) {
        let file = emblem_file(folder, season_at(emblem.sent));
        if fs::is_file(&file) {
            continue;
        }
        // Without a copy the packs' own picture shows once the game has deleted this one.
        let unfinished = file.with_extension("part");
        let _ = fs::create_dir_all(folder)
            .and_then(|()| fs::copy(&emblem.file, &unfinished))
            .and_then(|_| fs::rename(&unfinished, &file));
    }
}

/// The last sign that was sent whose width is `shape` times its height.
fn newest_sign(pictures: &[LivePicture], shape: u32) -> Option<&LivePicture> {
    let is_sign = |p: &&LivePicture| p.size != EMBLEM_SIZE && p.size[1] > 0 && p.size[0] == shape * p.size[1];
    pictures.iter().filter(is_sign).max_by_key(|picture| picture.sent)
}

/// The season of a campaign's track such as "Fall 2026 - 07", in quarters of a year.
fn campaign_season(name: &str) -> Option<u64> {
    let (campaign, _) = name.split_once(" - ")?;
    let (season, year) = campaign.split_once(' ')?;
    let quarter = SEASONS.iter().position(|&known| known == season)?;
    Some(year.parse::<u64>().ok()? * 4 + quarter as u64)
}

/// The season of a time in seconds since 1970. A picture may come some days before its season.
fn season_at(seconds: u64) -> u64 {
    const EARLY_DAYS: f64 = 5.0;
    let days = seconds as f64 / 86_400.0 + EARLY_DAYS;
    ((1970.0 + days / 365.2425) * 4.0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_emblem_outlives_the_download_of_the_game() {
        let folder = std::env::temp_dir().join(format!("gearbox-emblems-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let download = folder.join("download");
        std::fs::write(&download, "leaf").unwrap();
        let fall = LivePicture { file: download.clone(), size: EMBLEM_SIZE, sent: 1_790_861_144 };
        keep_emblems(&[fall], &folder);
        std::fs::remove_file(&download).unwrap();
        let kept = kept_emblem(&folder, 2026 * 4 + 3).unwrap();
        assert_eq!(std::fs::read(kept.file).unwrap(), b"leaf");
        assert!(kept_emblem(&folder, 2027 * 4).is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_picture_of_a_club_is_no_emblem() {
        let sent = |sent| LivePicture { file: PathBuf::new(), size: EMBLEM_SIZE, sent };
        assert!(is_emblem(&sent(1_790_861_144)));
        // The 17th of January 2024.
        assert!(!is_emblem(&sent(1_705_463_027)));
    }

    #[test]
    fn an_emblem_belongs_to_the_season_it_was_sent_in() {
        assert_eq!(campaign_season("Fall 2026 - 14"), Some(2026 * 4 + 3));
        assert_eq!(campaign_season("Fall snow - 14"), None);
        assert_eq!(campaign_season("Plastic Wiggles"), None);
        // The 1st of October 2026, and the 31st of December.
        assert_eq!(season_at(1_790_861_144), 2026 * 4 + 3);
        assert_eq!(season_at(1_798_700_000), 2027 * 4);
        // The 17th of January 2024.
        assert_eq!(season_at(1_705_463_027), 2024 * 4);
    }
}
