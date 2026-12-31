//! Grows grass, bushes and stones on the ground of the vistas.
//!
//! A ground mesh gets its plants once, however often the track has it. Every plant is a flat picture that
//! the shader turns to the eye, so its four corners are at its foot and only know how far they are from it.

use std::collections::HashMap;

use gearbox_packs::visual::{self as tv, Plant, Plants, VisualCache};
use glam::{Vec2, Vec3};

use crate::mesh::Vertex;
use crate::sight::in_parallel;
use crate::visual::{MeshData, Placed};

/// The largest offset of a corner in metres. The shader knows it too.
const FARTHEST_CORNER: f32 = 16.0;
/// The metres along each side of the plants that are drawn together.
const PATCH: f32 = 16.0;
/// The squares along each side of a tile that its plants are sorted into.
const SQUARES: i32 = 32;
/// The upward part of the direction of the steepest ground that plants stand on.
const STEEPEST: f32 = 0.087;
/// Larger meshes are what surrounds a map, where nobody sees the plants.
const LARGEST_GROUND: f32 = 40_000.0;

type Place = (usize, usize, usize);

/// Add the plants on all placed ground, with the material of their picture from `materials`.
pub fn grow(
    cache: &VisualCache,
    materials: &HashMap<tv::TextureId, usize>,
    meshes: &mut Vec<MeshData>,
    placed: &mut Vec<Placed>,
) {
    if materials.is_empty() {
        return;
    }
    let sorted: HashMap<_, _> = cache
        .plants
        .iter()
        .map(|(&ground, sets)| (ground, sets.iter().map(Sorted::new).collect::<Vec<_>>()))
        .collect();
    let soil = |material: usize| Soil::of(cache, cache.materials.get(material)?);
    let has_plants = |part: &&Placed| soil(part.material).is_some();
    let mut grounds: Vec<Place> =
        placed.iter().filter(has_plants).map(|part| (part.mesh, part.part, part.material)).collect();
    grounds.sort_unstable();
    grounds.dedup();
    let grown = in_parallel(grounds.len(), |number| {
        let (mesh, part, material) = grounds[number];
        let ground = Ground { mesh: &cache.meshes[mesh], part, soil: soil(material).expect("only ground") };
        ground.grow(&sorted)
    });
    let mut patches: HashMap<Place, Vec<(usize, usize)>> = HashMap::new();
    for (ground, grown) in grounds.into_iter().zip(grown) {
        let patches = patches.entry(ground).or_default();
        for (picture, mut patch) in grown {
            let Some(&material) = materials.get(&picture) else { continue };
            patch.parts = vec![(0, patch.indices.len() as u32, material)];
            patches.push((meshes.len(), material));
            meshes.push(patch);
        }
    }
    let on = |part: &Placed| {
        let patches = patches.get(&(part.mesh, part.part, part.material)).into_iter().flatten();
        // Like the ground under them, which only has light of its own where it is of one material.
        let has_light = matches!(soil(part.material), Some(Soil::One(_)));
        let part = Placed { patch: part.patch.filter(|_| has_light), ..*part };
        patches.map(move |&(mesh, material)| Placed { mesh, part: 0, material, ..part })
    };
    let plants: Vec<Placed> = placed.iter().flat_map(on).collect();
    placed.extend(plants);
}

/// Plants by the square of the tile that they are in.
struct Sorted<'a> {
    plants: &'a Plants,
    squares: HashMap<[i32; 2], Vec<Plant>>,
}

impl<'a> Sorted<'a> {
    fn new(plants: &'a Plants) -> Self {
        let mut squares: HashMap<_, Vec<Plant>> = HashMap::new();
        for &plant in &plants.plants {
            let square = plant.at.map(|at| ((at.fract() + 1.0).fract() * SQUARES as f32) as i32);
            squares.entry(square).or_default().push(plant);
        }
        Self { plants, squares }
    }
}

/// What a part of the ground is made of.
#[derive(Clone, Copy)]
enum Soil<'a> {
    /// The picture of the only layer that shows from above.
    One(tv::TextureId),
    /// Every vertex has layers of its own.
    Mixed(&'a tv::Terrain),
}

impl<'a> Soil<'a> {
    fn of(cache: &VisualCache, material: &'a tv::Material) -> Option<Self> {
        let Some(terrain) = &material.terrain else {
            return cache.ground_layers.get(material.ground_layer.as_ref()?).copied().map(Self::One);
        };
        let Some(layers) = &terrain.layers else { return Some(Self::Mixed(terrain)) };
        terrain.textures.get(usize::from(layers.top)).copied().map(Self::One)
    }
}

struct Ground<'a> {
    mesh: &'a tv::Mesh,
    part: usize,
    soil: Soil<'a>,
}

impl Ground<'_> {
    /// How much of the ground at a vertex is this.
    fn share(&self, vertex: usize, ground: tv::TextureId) -> f32 {
        let terrain = match self.soil {
            Soil::One(top) => return f32::from(u8::from(top == ground)),
            Soil::Mixed(terrain) => terrain,
        };
        let is_it = |layers: &tv::TerrainLayers| {
            terrain.textures.get(usize::from(layers.top)).is_some_and(|&top| top == ground)
        };
        let Some(layers) = self.mesh.terrain_layers.get(vertex) else { return 0.0 };
        let color = self.mesh.colors.first().and_then(|colors| colors.get(vertex));
        let [red, green] = color.map_or([1.0, 0.0], |&[red, green, ..]| [red, green]);
        let weights = [red, green, (1.0 - red - green).max(0.0)];
        layers.iter().zip(weights).filter(|(layers, _)| is_it(layers)).map(|(_, weight)| weight).sum()
    }

    fn grow(&self, sorted: &HashMap<tv::TextureId, Vec<Sorted<'_>>>) -> Vec<(tv::TextureId, MeshData)> {
        let part = &self.mesh.submeshes[self.part];
        let range = part.first_index as usize..(part.first_index + part.index_count) as usize;
        let triangles = self.mesh.indices[range].as_chunks::<3>().0;
        let area: f32 = triangles.iter().map(|triangle| flat_area(self.corners(triangle)).abs()).sum();
        if area > LARGEST_GROUND {
            return Vec::new();
        }
        let mut patches: HashMap<(tv::TextureId, [i32; 2]), MeshData> = HashMap::new();
        for (&ground, sets) in sorted {
            for triangle in triangles {
                let shares = triangle.map(|vertex| self.share(vertex as usize, ground));
                if shares.iter().sum::<f32>() <= 0.0 {
                    continue;
                }
                for set in sets {
                    self.grow_on(*triangle, shares, set, &mut patches);
                }
            }
        }
        let mut patches: Vec<_> = patches.into_iter().collect();
        patches.sort_unstable_by_key(|(place, _)| *place);
        patches.into_iter().map(|((picture, _), patch)| (picture, patch)).collect()
    }

    fn corners(&self, triangle: &[u32; 3]) -> [Vec3; 3] {
        triangle.map(|vertex| Vec3::from(self.mesh.positions[vertex as usize]))
    }

    fn grow_on(
        &self,
        triangle: [u32; 3],
        shares: [f32; 3],
        set: &Sorted<'_>,
        patches: &mut HashMap<(tv::TextureId, [i32; 2]), MeshData>,
    ) {
        let corners = self.corners(&triangle);
        let area = flat_area(corners);
        let across = (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize_or_zero();
        if across.y.abs() < STEEPEST {
            return;
        }
        let normals = triangle.map(|vertex| {
            self.mesh.normals.get(vertex as usize).map_or(across * across.y.signum(), |&n| Vec3::from(n))
        });
        let lights = triangle
            .map(|vertex| Vec2::from(self.mesh.light_uvs.get(vertex as usize).copied().unwrap_or_default()));
        let flat = corners.map(|corner| Vec2::new(corner.x, corner.z));
        let side = set.plants.tile / SQUARES as f32;
        let low = (flat[0].min(flat[1]).min(flat[2]) / side).floor().as_ivec2();
        let high = (flat[0].max(flat[1]).max(flat[2]) / side).floor().as_ivec2();
        for z in low.y..=high.y {
            for x in low.x..=high.x {
                let square = [x.rem_euclid(SQUARES), z.rem_euclid(SQUARES)];
                let tile = Vec2::new(x.div_euclid(SQUARES) as f32, z.div_euclid(SQUARES) as f32);
                for plant in set.squares.get(&square).into_iter().flatten() {
                    let at = (tile + Vec2::from(plant.at)) * set.plants.tile;
                    let part = |a: Vec2, b: Vec2| (a - at).perp_dot(b - at) / area;
                    let parts = [part(flat[1], flat[2]), part(flat[2], flat[0]), part(flat[0], flat[1])];
                    let chance = scattered(at);
                    let share: f32 = shares.iter().zip(parts).map(|(share, part)| share * part).sum();
                    if parts.iter().any(|&part| part < 0.0) || share <= chance {
                        continue;
                    }
                    let blend = |values: [Vec3; 3]| -> Vec3 {
                        values.into_iter().zip(parts).map(|(value, part)| value * part).sum()
                    };
                    let light: Vec2 = lights.into_iter().zip(parts).map(|(light, part)| light * part).sum();
                    let patch = (at / PATCH).floor().as_ivec2().to_array();
                    let mesh = patches.entry((set.plants.picture, patch)).or_default();
                    // Not the number that decided whether it grows, which is small near an edge.
                    let order = scattered(at + 0.5);
                    add(mesh, plant, blend(corners), blend(normals), light, order);
                }
            }
        }
    }
}

/// Twice the area as seen from above, which is negative for one of both directions.
fn flat_area([a, b, c]: [Vec3; 3]) -> f32 {
    let flat = |v: Vec3| Vec2::new(v.x, v.z);
    (flat(b) - flat(a)).perp_dot(flat(c) - flat(a))
}

/// A number from 0 to 1 that looks random, and is the same for the same place.
fn scattered(at: Vec2) -> f32 {
    ((at.x * 12.9898 + at.y * 78.233).sin() * 43_758.547).rem_euclid(1.0)
}

/// Four corners at the foot of a plant. With distance, those with the highest `order` go first.
fn add(mesh: &mut MeshData, plant: &Plant, foot: Vec3, normal: Vec3, light: Vec2, order: f32) {
    let first = mesh.vertices.len() as u32;
    let [left, top, right, bottom] = plant.sprite;
    let (low, high) = (-plant.root * plant.height, (1.0 - plant.root) * plant.height);
    let half = plant.width / 2.0;
    for (corner, uv) in [
        ([-half, high], [left, top]),
        ([half, high], [right, top]),
        ([half, low], [right, bottom]),
        ([-half, low], [left, bottom]),
    ] {
        let mut vertex = Vertex::smooth(foot, normal, packed(corner), uv).with_light_at(light.into());
        vertex.normal[3] = (order * 127.0) as i8;
        mesh.vertices.push(vertex);
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
}

/// Two offsets of 16 bits each in the place of a color.
fn packed(corner: [f32; 2]) -> [u8; 4] {
    let part = |offset: f32| {
        let share = (offset / FARTHEST_CORNER * 0.5 + 0.5).clamp(0.0, 1.0);
        ((share * f32::from(u16::MAX)).round() as u16).to_be_bytes()
    };
    let ([a, b], [c, d]) = (part(corner[0]), part(corner[1]));
    [a, b, c, d]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> tv::Mesh {
        tv::Mesh {
            positions: vec![[0.0, 1.0, 0.0], [0.0, 1.0, 32.0], [32.0, 1.0, 32.0], [32.0, 1.0, 0.0]],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![tv::Submesh { first_index: 0, index_count: 6, material: 0, lod_mask: 1 }],
            ..Default::default()
        }
    }

    #[test]
    fn a_field_has_every_plant_of_each_tile_once() {
        let plant = |x: f32| Plant { at: [x, 0.3], width: 1.0, height: 2.0, sprite: [0.0; 4], root: 0.1 };
        let plants = Plants { picture: 5, tile: 16.0, plants: vec![plant(0.1), plant(0.6)] };
        let sorted = HashMap::from([(3, vec![Sorted::new(&plants)])]);
        let mesh = field();
        let grown = Ground { mesh: &mesh, part: 0, soil: Soil::One(3) }.grow(&sorted);
        assert_eq!(grown.len(), 4, "one patch for each 16 m");
        assert!(grown.iter().all(|(picture, patch)| *picture == 5 && patch.vertices.len() == 8));
        assert!(grown.iter().flat_map(|(_, patch)| &patch.vertices).all(|vertex| vertex.pos[1] == 1.0));
        assert!(Ground { mesh: &mesh, part: 0, soil: Soil::One(2) }.grow(&sorted).is_empty());
    }

    #[test]
    fn a_corner_keeps_its_offset() {
        let [a, b, c, d] = packed([-1.25, 3.5]).map(f32::from);
        let offset = |high: f32, low: f32| ((high * 256.0 + low) / 65_535.0 * 2.0 - 1.0) * FARTHEST_CORNER;
        assert!((offset(a, b) + 1.25).abs() < 0.001 && (offset(c, d) - 3.5).abs() < 0.001);
    }
}
