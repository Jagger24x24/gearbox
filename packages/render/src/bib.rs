//! The letters and the number on the back of a car, and the digits of its dashboard.

use std::collections::HashMap;

use anyhow::{Context, Result};
use gearbox_packs::font::{Font, Glyph};
use gearbox_packs::visual::{CarVisual, Texture, VisualCache, point};
use glam::{Vec2, Vec3};
use image::RgbaImage;
use image::imageops::{self, FilterType};

use crate::mesh::{Mesh, UNLIT, Vertex};
use crate::visual::TexData;

const FONT: &str = "Media\\Fonts\\GameFontSemiBold";
const CHARACTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!?#$%&*+-=./";
/// The size of a character's picture in pixels, and how much of it a zero fills, across and up.
const PICTURE: u32 = 64;
const FILLED: [f32; 2] = [0.97, 1.0];

/// What is written on a car.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bib {
    pub trigram: String,
    pub number: String,
    /// The color of the letters, or nothing for white.
    pub color: Option<[f32; 3]>,
}

impl Bib {
    pub const LETTERS: usize = 3;

    /// Up to three letters in upper case, as the game keeps them.
    pub fn trigram(text: &str) -> String {
        text.trim().chars().take(Self::LETTERS).flat_map(char::to_uppercase).take(Self::LETTERS).collect()
    }

    /// The character of each cell on the back: two for the number, then three for the letters.
    pub(crate) fn characters(&self) -> Vec<char> {
        format!("{:>2.2}{:^3.3}", self.number, self.trigram).chars().collect()
    }
}

/// The places for single characters on a car: its back, then its dashboard.
pub const BACK: usize = 5;
pub const DASHBOARD: usize = 3;
pub type Cells = [Mesh; BACK + DASHBOARD];

/// How bright characters are, as measured in the game. They shine by themselves, so the light does not matter.
const ON_BACK: u8 = 250;
const ON_DASHBOARD: u8 = 153;

/// Read the cells from the second texture layout of a car, where every character is one unit wide.
pub(crate) fn cells(car: &CarVisual, cache: &VisualCache) -> Cells {
    let mut cells = Cells::default();
    for instance in &car.instances {
        let mesh = &cache.meshes[instance.mesh_id];
        let Some(uvs) = mesh.uvs.get(1).filter(|uvs| uvs.len() == mesh.positions.len()) else { continue };
        for part in &mesh.submeshes {
            let name = &cache.materials[part.material].name;
            let (first_cell, count, brightness) = if name.ends_with("Decal_Glass") {
                (BACK, DASHBOARD, ON_DASHBOARD)
            } else if name.ends_with("Decal_Details") || name.ends_with("Decal_Skin") {
                (0, BACK, ON_BACK)
            } else {
                continue;
            };
            let color = [brightness, brightness, brightness, 255];
            let first = part.first_index as usize;
            for triangle in mesh.indices[first..first + part.index_count as usize].as_chunks::<3>().0 {
                let corners = triangle.map(|index| {
                    let index = index as usize;
                    let up = mesh.normals.get(index).map_or(Vec3::Y, |&normal| Vec3::from(normal));
                    let place = Vec3::from(point(instance.transform, mesh.positions[index]));
                    Corner { place, up, at: uvs[index].into() }
                });
                for column in 0..count {
                    let corners = in_cell(&corners, column as f32);
                    let cell = &mut cells[first_cell + column];
                    let first = cell.vertices.len() as u32;
                    cell.vertices.extend(corners.iter().map(|corner| {
                        let at = [corner.at.x - column as f32, 1.0 - corner.at.y];
                        let vertex = Vertex::smooth(corner.place, corner.up, color, at);
                        Vertex { normal: UNLIT, ..vertex }
                    }));
                    let fan = 1..(corners.len() as u32).saturating_sub(1);
                    cell.indices.extend(fan.flat_map(|corner| [first, first + corner, first + corner + 1]));
                }
            }
        }
    }
    cells
}

#[derive(Clone, Copy)]
struct Corner {
    place: Vec3,
    up: Vec3,
    /// Where it is in the layout of cells.
    at: Vec2,
}

/// Cut away what lies outside of a cell. The rows above the first belong to lamps.
fn in_cell(triangle: &[Corner], column: f32) -> Vec<Corner> {
    let edges: [fn(Vec2) -> f32; 4] = [|at| at.x, |at| 1.0 - at.x, |at| at.y, |at| 1.0 - at.y];
    edges.into_iter().fold(triangle.to_vec(), |corners, edge| {
        let inside = |corner: &Corner| edge(corner.at - Vec2::X * column);
        let mut kept = Vec::with_capacity(corners.len() + 1);
        for (index, &corner) in corners.iter().enumerate() {
            let next = corners[(index + 1) % corners.len()];
            let (here, there) = (inside(&corner), inside(&next));
            if here >= 0.0 {
                kept.push(corner);
            }
            if (here >= 0.0) != (there >= 0.0) {
                let share = here / (here - there);
                kept.push(Corner {
                    place: corner.place.lerp(next.place, share),
                    up: corner.up.lerp(next.up, share),
                    at: corner.at.lerp(next.at, share),
                });
            }
        }
        kept
    })
}

/// Draw every character once, white and as large as its cell.
pub(crate) fn pictures(cache: &mut VisualCache) -> Result<HashMap<char, TexData>> {
    let font = Font::decode(&cache.read(&format!("{FONT}.Font.Gbx"))?)?;
    let file = format!("{FONT}_Textures\\GameFontSemiBold_00.dds");
    let page = Texture::decode(&file, cache.read(&file)?)?.rgba8()?;
    let zero = font.glyphs.get(&'0').context("font without digits")?;
    let scale = [
        FILLED[0] * PICTURE as f32 / (zero.right - zero.left),
        FILLED[1] * PICTURE as f32 / (zero.top - zero.bottom),
    ];
    let on_page = |character: &char| Some((*character, font.glyphs.get(character).filter(|g| g.page == 0)?));
    let glyphs: Vec<_> = CHARACTERS.chars().filter_map(|character| on_page(&character)).collect();
    Ok(glyphs.into_iter().map(|(character, glyph)| (character, picture(&page, glyph, zero, scale))).collect())
}

fn picture(page: &RgbaImage, glyph: &Glyph, zero: &Glyph, [across, up]: [f32; 2]) -> TexData {
    let most = PICTURE as f32;
    let [left, top, right, bottom] = glyph.source;
    let [page_width, page_height] = [page.width() as f32, page.height() as f32];
    let source = imageops::crop_imm(
        page,
        (left * page_width) as u32,
        (top * page_height) as u32,
        ((right - left) * page_width).max(1.0) as u32,
        ((bottom - top) * page_height).max(1.0) as u32,
    )
    .to_image();
    let width = ((glyph.right - glyph.left) * across).clamp(1.0, most - 2.0);
    let height = ((glyph.top - glyph.bottom) * up).clamp(1.0, most - 2.0);
    let letter = imageops::resize(&source, width as u32, height as u32, FilterType::Triangle);
    let x = (most - width) / 2.0;
    let y = most * (1.0 + FILLED[1]) / 2.0 - (glyph.top - zero.bottom) * up;
    let mut picture = RgbaImage::from_pixel(PICTURE, PICTURE, image::Rgba([255, 255, 255, 0]));
    for (column, row, pixel) in letter.enumerate_pixels() {
        let place = (x as u32 + column, y.max(0.0) as u32 + row);
        if let Some(to) = picture.get_pixel_mut_checked(place.0, place.1) {
            to[3] = pixel[0];
        }
    }
    let mut mips = vec![picture.clone().into_raw()];
    let mut size = PICTURE / 2;
    while size > 0 {
        mips.push(imageops::resize(&picture, size, size, FilterType::Triangle).into_raw());
        size /= 2;
    }
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    TexData { width: PICTURE, height: PICTURE, format, layers: 0, mips }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cell_has_its_character() {
        let bib =
            |trigram: &str, number: &str| Bib { trigram: trigram.into(), number: number.into(), color: None };
        assert_eq!(bib("ANA", "01").characters(), ['0', '1', 'A', 'N', 'A']);
        assert_eq!(bib("PB", "").characters(), [' ', ' ', 'P', 'B', ' ']);
        assert_eq!(Bib::trigram(" ana.b"), "ANA");
        assert_eq!(Bib::trigram("ßß"), "SSS");
    }

    #[test]
    fn a_triangle_is_cut_at_the_edges_of_its_cell() {
        let corner = |x, y| Corner { place: Vec3::new(x, y, 0.0), up: Vec3::Y, at: Vec2::new(x, y) };
        let across = [corner(0.0, 0.5), corner(2.0, 0.0), corner(2.0, 1.0)];
        for column in [0.0, 1.0] {
            let kept = in_cell(&across, column);
            assert!(kept.len() >= 3);
            assert!(kept.iter().all(|kept| (column..=column + 1.0).contains(&kept.place.x)));
        }
        let lamp = [corner(0.0, 1.1), corner(1.0, 1.1), corner(0.0, 2.0)];
        assert!(in_cell(&lamp, 0.0).is_empty());
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn every_car_has_all_its_cells() {
        let packs = gearbox_packs::install::Game::locate(None).unwrap().open().unwrap();
        let mut cache = VisualCache::new(packs);
        assert_eq!(pictures(&mut cache).unwrap().len(), CHARACTERS.len());
        for car in gearbox_packs::assets::Car::ALL {
            let visual = cache.car(car).unwrap();
            let empty = cells(&visual, &cache).iter().filter(|cell| cell.indices.is_empty()).count();
            assert_eq!(empty, 0, "{car:?}");
        }
    }
}
