//! The pictures and colors that a map's author chose for screens, lamps and flags.
//!
//! A sign is an image, a video, or an archive of layers that lie behind each
//! other. A second one can lie on top, such as an arrow.

use super::*;
use crate::packs::{zip_file, zip_names};
use anyhow::Context;
use gearbox_platform::fs;
use image::{Rgba, RgbaImage};
use std::io::Cursor;

/// Where a block's skin names the picture, and the one on top of it.
const PICTURE: usize = 1;
const ON_TOP: usize = 3;

/// What kind of picture a path names, which decides what it replaces.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// On a screen.
    Sign,
    /// The one color of a lamp.
    LampColor,
    /// Files that replace those with the same name in the materials.
    Files,
    /// Settings with the color of sparks.
    Sparks,
}

impl VisualCache {
    /// Show the pictures of a block's skin.
    pub(super) fn show_skin(&mut self, skin: &[String], instances: &mut [Instance]) {
        let path = |slot: usize| skin.get(slot).map(String::as_str);
        if let Some(picture) = path(PICTURE) {
            self.show_picture(picture, path(ON_TOP), instances);
        }
    }

    /// Show a picture that the map's author chose. The lamps beside it shine in its color.
    pub(super) fn show_picture(&mut self, path: &str, on_top: Option<&str>, instances: &mut [Instance]) {
        let Some(kind) = kind(path) else { return };
        if kind == Kind::Sparks {
            let tint = self.tint_of(path);
            instances.iter_mut().for_each(|instance| instance.tint = tint);
            return;
        }
        let picture = match kind {
            Kind::Files | Kind::Sparks => None,
            Kind::Sign | Kind::LampColor => {
                let on_top = on_top.filter(|path| self::kind(path) == Some(Kind::Sign));
                let Some(picture) = self.sign(path, on_top) else { return };
                Some(picture)
            }
        };
        // The one color of a lamp needs no glowing picture to replace: fog machines have none.
        let mut lamp_light = match (kind, picture) {
            (Kind::LampColor, Some(picture)) => self.average(picture),
            _ => None,
        };
        for instance in instances.iter_mut() {
            let submeshes: Vec<_> =
                self.meshes[instance.mesh_id].submeshes.iter().map(|s| s.material).collect();
            for original in submeshes {
                let shown = instance.material_overrides.get(&original).copied().unwrap_or(original);
                let changes = match picture {
                    Some(picture) => {
                        self.lit_picture(shown, kind).map(|place| (place, picture)).into_iter().collect()
                    }
                    None => self.files_of(path, shown),
                };
                if changes.is_empty() {
                    continue;
                }
                let light = self.light_of(shown, &changes);
                match kind {
                    // Gates have lamps besides those of their screens.
                    Kind::Sign => instance.light = light,
                    _ => lamp_light = lamp_light.or(light),
                }
                let material = self.with_pictures(shown, &changes);
                instance.material_overrides.insert(original, material);
            }
        }
        // The lamps can be in another part of the model than what glows.
        if lamp_light.is_some() {
            instances.iter_mut().for_each(|instance| instance.light = lamp_light);
        }
    }

    /// Where a material has the picture that a screen or a lamp shows.
    fn lit_picture(&self, shown: MaterialId, kind: Kind) -> Option<usize> {
        self.materials[shown].textures.iter().position(|binding| {
            let file = self.file_name(binding.texture);
            let is_wanted = match kind {
                Kind::Sign => is_screen(&file),
                _ => file.ends_with("_i.dds"),
            };
            binding.sampler.starts_with("MulInside") && is_wanted
        })
    }

    /// The files beside an archive that replace pictures of a material, if its color is among them.
    fn files_of(&mut self, archive: &str, shown: MaterialId) -> Vec<(usize, TextureId)> {
        let folder = archive.trim_end_matches(".zip");
        let names: Vec<_> =
            self.materials[shown].textures.iter().map(|binding| self.file_name(binding.texture)).collect();
        let found: Vec<_> = names
            .iter()
            .enumerate()
            .filter_map(|(place, name)| {
                // The pillars have newer pictures, which the skins do not know by name.
                let name = name.replace("itempillar2_", "itempillar_");
                Some((place, self.skin_file(&format!("{folder}\\{name}"))?))
            })
            .collect();
        let has_color = found
            .iter()
            .any(|&(place, _)| ["_d.dds", "_i.dds"].iter().any(|end| names[place].ends_with(end)));
        if has_color { found } else { Vec::new() }
    }

    /// A picture in the game's skins, which can have another ending than the one it replaces.
    fn skin_file(&mut self, path: &str) -> Option<TextureId> {
        let key = norm(path);
        if let Some(&known) = self.skin_files.get(&key) {
            return known;
        }
        let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
        let texture = ["dds", "tga"].iter().find_map(|ending| {
            let path = format!("{stem}.{ending}");
            Texture::decode(&path, self.packs.read_skin(&path).ok()?).ok()
        });
        let texture = texture.map(|texture| self.add_texture(key.clone(), texture));
        self.skin_files.insert(key, texture);
        texture
    }

    /// The light of the changed pictures that glow, where the brightest part of the usual one is one.
    fn light_of(&mut self, shown: MaterialId, changes: &[(usize, TextureId)]) -> Option<[f32; 3]> {
        let glows = |binding: &TextureBinding| {
            binding.sampler.starts_with("MulInside") || binding.sampler == "SelfIllum"
        };
        let (usual, chosen) = changes.iter().find_map(|&(place, chosen)| {
            let binding = &self.materials[shown].textures[place];
            glows(binding).then_some((binding.texture, chosen))
        })?;
        let brightest = self.average(usual)?.into_iter().fold(0.0, f32::max);
        let chosen = self.average(chosen)?;
        (brightest > 0.0).then(|| chosen.map(|part| part / brightest))
    }

    /// How bright a picture is on average in red, green and blue.
    fn average(&mut self, texture: TextureId) -> Option<[f32; 3]> {
        if let Some(&known) = self.averages.get(&texture) {
            return Some(known);
        }
        let picture = self.textures[texture].rgba8().ok()?;
        let count = (picture.width() * picture.height()) as f32;
        let sum = picture.pixels().fold([0.0f32; 3], |sum, pixel| {
            std::array::from_fn(|i| sum[i] + (f32::from(pixel.0[i]) / 255.0).powf(2.2))
        });
        let average = sum.map(|part| part / count);
        self.averages.insert(texture, average);
        Some(average)
    }

    fn file_name(&self, texture: TextureId) -> String {
        let name = norm(&self.textures[texture].name);
        name.rsplit('\\').next().unwrap_or(&name).to_owned()
    }

    fn sign(&mut self, picture: &str, on_top: Option<&str>) -> Option<TextureId> {
        let key = norm(&format!("{picture}+{}", on_top.unwrap_or_default()));
        if let Some(&known) = self.texture_ids.get(&key) {
            return Some(known);
        }
        let texture = (|| {
            let mut sign = self.sign_picture(picture)?;
            if let Some(on_top) = on_top {
                let on_top = self.sign_overlay(on_top, sign.dimensions())?;
                image::imageops::overlay(&mut sign, &on_top, 0, 0);
            }
            let mut file = Cursor::new(Vec::new());
            sign.write_to(&mut file, image::ImageFormat::Png)?;
            Texture::decode(&key, file.into_inner())
        })();
        match texture {
            Ok(texture) => Some(self.add_texture(key, texture)),
            Err(e) => {
                self.report("sign", picture, format!("{e:#}"));
                None
            }
        }
    }

    fn sign_picture(&self, path: &str) -> Result<RgbaImage> {
        let bytes = match self.downloads.get(path) {
            Some(file) => fs::read(file)?,
            None => self.packs.read_skin(path)?,
        };
        match extension(path) {
            "zip" => layered(bytes),
            "webm" => crate::webm::first_picture(path, &bytes)?.rgba8(),
            _ => Texture::decode(path, bytes)?.rgba8(),
        }
    }

    /// A see-through video in one color, which its name tells.
    fn sign_overlay(&self, path: &str, (width, height): (u32, u32)) -> Result<RgbaImage> {
        let opacity = crate::webm::opacity(&self.packs.read_skin(path)?)?;
        let opacity = image::imageops::resize(&opacity, width, height, image::imageops::FilterType::Triangle);
        let [red, green, blue] = named_color(path);
        Ok(RgbaImage::from_fn(width, height, |x, y| Rgba([red, green, blue, opacity.get_pixel(x, y).0[0]])))
    }

    /// The same material with other pictures.
    fn with_pictures(&mut self, shown: MaterialId, changes: &[(usize, TextureId)]) -> MaterialId {
        let mut material = self.materials[shown].clone();
        let mut key = material.name.clone();
        for &(place, texture) in changes {
            material.textures[place].texture = texture;
            key.push_str(&format!("#{}", self.textures[texture].name));
        }
        self.intern_material(key, material)
    }
}

fn kind(path: &str) -> Option<Kind> {
    const KINDS: [(&str, Kind); 6] = [
        ("skins\\any\\advertisement", Kind::Sign),
        ("skins\\stadium\\lightcolors\\", Kind::LampColor),
        ("skins\\stadium\\lighttube\\", Kind::Files),
        ("skins\\stadium\\itemflag\\", Kind::Files),
        ("skins\\stadium\\itempillar\\", Kind::Files),
        ("skins\\stadium\\sparkler\\", Kind::Sparks),
    ];
    let path = norm(path);
    KINDS.iter().find(|(folder, _)| path.starts_with(folder)).map(|&(_, kind)| kind)
}

/// Whether a file is the usual picture of a screen: of a sign, of the arch over a gate, or of a stage's wall.
fn is_screen(file: &str) -> bool {
    (file.starts_with("ad") && file.contains("screen")) || matches!(file, "racead6x1.dds" | "show4x1.dds")
}

fn extension(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or_default()
}

/// Lay the pictures of an archive over each other. The first lies in front.
fn layered(archive: Vec<u8>) -> Result<RgbaImage> {
    let mut archive = zip::ZipArchive::new(Cursor::new(archive))?;
    let mut names: Vec<String> = zip_names(&archive).collect();
    names.retain(|name| name.to_ascii_lowercase().ends_with(".dds"));
    names.sort_unstable_by_key(|name| std::cmp::Reverse(name.to_ascii_lowercase()));
    let mut layers = names.iter().map(|name| Texture::decode(name, zip_file(&mut archive, name)?)?.rgba8());
    let mut sign = layers.next().context("no pictures")??;
    for layer in layers {
        image::imageops::overlay(&mut sign, &layer?, 0, 0);
    }
    Ok(sign)
}

/// The color in a name such as `Left+000A.webm`: a digit each for red, green and blue.
fn named_color(path: &str) -> [u8; 3] {
    let digits = path.rsplit_once('+').map_or("", |(_, code)| code).as_bytes();
    [0, 1, 2].map(|i| if digits.get(i) == Some(&b'0') { 0 } else { 255 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_name_their_color() {
        assert_eq!(named_color("Skins\\Any\\Advertisement2x1\\Bottom+000A.webm"), [0; 3]);
        assert_eq!(named_color("Skins\\Any\\Advertisement2x1\\Left+111A.webm"), [255; 3]);
        assert_eq!(named_color("Skins\\Any\\Advertisement2x1\\Reversible\\EffectLaser.webm"), [255; 3]);
    }

    #[test]
    fn signs_arches_and_stages_have_screens() {
        assert!(["ad2x1screen.dds", "racead6x1.dds", "show4x1.dds"].into_iter().all(is_screen));
        assert!(
            !["racescreenstart_i.dds", "trackborders_i.tga", "lightspot_i.dds"].into_iter().any(is_screen)
        );
    }

    #[test]
    fn the_folder_tells_what_a_picture_is_for() {
        assert_eq!(kind("Skins\\Any\\Advertisement2x1\\White.zip"), Some(Kind::Sign));
        assert_eq!(
            kind("Skins\\Any\\Advertisement4x1\\Reversible\\_i-imgur-com_NurewwL.jpeg"),
            Some(Kind::Sign)
        );
        assert_eq!(kind("Skins\\Stadium\\LightColors\\WhiteWarm.dds"), Some(Kind::LampColor));
        assert_eq!(kind("Skins\\Stadium\\LightTube\\Lime.zip"), Some(Kind::Files));
        assert_eq!(kind("PlatformDirt\\"), None);
    }
}
