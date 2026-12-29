//! The pictures of tire marks and smoke that a plugin puts in place of the game's.

use gearbox_platform::fs;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use gearbox_packs::visual::Texture;
use gearbox_render::particles::Replaceable;
use gearbox_render::visual::{TexData, tex_data};

/// The class of the game's files, which a script gets from `Fids`.
pub const FILE: &str = "CSystemFidFile";
/// The class of what is in a picture's file.
pub const PICTURE: &str = "CPlugFileDds";

/// A file of the game, or one of the user's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GameFile {
    Own(String),
    User(PathBuf),
}

/// What is drawn from one of the game's pictures. All environments share one here.
fn use_of(own: &str) -> Option<Replaceable> {
    Some(match own.rsplit('/').next()? {
        "CarAsphaltMarks.dds" => Replaceable::AsphaltMarks,
        "CarDirtMarks.dds" => Replaceable::DirtMarks,
        "CarGrassMarks.dds" => Replaceable::GrassMarks,
        "AsphaltSmoke.dds" => Replaceable::AsphaltSmoke,
        "CarDirtSmoke.dds" => Replaceable::DirtSmoke,
        _ => return None,
    })
}

#[derive(Default)]
pub struct Pictures {
    chosen: BTreeMap<Replaceable, PathBuf>,
    /// Goes up with every change.
    pub version: u64,
}

impl Pictures {
    /// Put a picture in the place of one of the game's, or put the game's own back.
    pub fn replace(&mut self, own: &str, by: &GameFile) {
        // Dirt on the cars isn't drawn, so its masks have nothing to change.
        let Some(place) = use_of(own) else { return };
        let before = match by {
            GameFile::Own(_) => self.chosen.remove(&place),
            GameFile::User(file) => self.chosen.insert(place, file.clone()),
        };
        let is_same = before.as_deref() == self.chosen.get(&place).map(PathBuf::as_path);
        self.version += u64::from(!is_same);
    }

    /// Everything that was replaced, ready for the GPU.
    pub fn read(&self, compressed: bool) -> Vec<(Replaceable, TexData)> {
        let read = |file: &Path| -> Result<TexData> {
            let picture = Texture::decode(&file.to_string_lossy(), fs::read(file)?)?;
            tex_data(&picture, compressed).with_context(|| file.display().to_string())
        };
        self.chosen
            .iter()
            .filter_map(|(place, file)| match read(file) {
                Ok(picture) => Some((*place, picture)),
                Err(error) => {
                    gearbox_platform::log!("{place:?}: {error:#}");
                    None
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_replaced_and_put_back() {
        let own = "GameData/RedIsland/Media/Texture CarFx/Image/CarDirtMarks.dds";
        let mut pictures = Pictures::default();
        pictures.replace(own, &GameFile::User("a.dds".into()));
        pictures.replace(own, &GameFile::User("a.dds".into()));
        assert_eq!((pictures.version, pictures.chosen.len()), (1, 1));
        pictures.replace(own, &GameFile::Own(own.into()));
        assert_eq!((pictures.version, pictures.chosen.len()), (2, 0));
        pictures.replace("GameData/Skins/Skin_DirtMask.dds", &GameFile::User("a.dds".into()));
        assert_eq!(pictures.version, 2);
    }
}
