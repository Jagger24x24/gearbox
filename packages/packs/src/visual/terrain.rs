//! The ground of the vistas.
//!
//! A vista keeps its ground textures in one texture array. A named material
//! picks its layers by name. A prefab mixes several of them in one mesh, whose
//! vertices only carry numbers local to that mesh. The collision shape below
//! names the material of every triangle, which tells what each number means.

use super::decode::{chunk, cursor};
use super::*;
use crate::prefab::{Ctx, NodeLink};
use crate::surface::{Surf, SurfMaterial, Surface};
use anyhow::{Context, ensure};
use glam::Vec3;

const CUSTOM_MATERIAL: u32 = 0x0903a000;
const SAMPLERS: u32 = 0x0903a013;
const LAYER_NAMES: u32 = 0x0903a015;
const COLOR_ARRAY: &str = "_d.texturearray.gbx";
const BROAD_ARRAY: &str = "_x2.texturearray.gbx";

/// Where a texture array is seen from the side and from above.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub struct TerrainLayers {
    pub side: u8,
    pub top: u8,
    /// One more than the layer that colors the ground over a wide area, or 0.
    pub broad: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Terrain {
    /// The wide layers, then the ground itself, in the order of the game's texture arrays.
    pub textures: Vec<TextureId>,
    /// The layers of a named material. Without them, the mesh has its own.
    pub layers: Option<TerrainLayers>,
}

#[derive(Default)]
struct TextureArray {
    names: Vec<String>,
    textures: Vec<TextureId>,
}

impl TextureArray {
    fn position(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|known| known.eq_ignore_ascii_case(name))
    }
}

struct GroundTriangle {
    corners: [Vec3; 3],
    layers: TerrainLayers,
}

impl VisualCache {
    /// Read the ground layers of the custom material at `start`, if it has any.
    pub(super) fn terrain(&mut self, ctx: &Ctx<'_>, start: usize) -> Result<Option<Terrain>> {
        let Some(path) = array_path(ctx, start, COLOR_ARRAY)? else { return Ok(None) };
        let array = self.texture_array(&path, "_D.dds")?;
        if let Err(error) = self.read_plants(&path, &array.names, &array.textures) {
            self.report("plants", &path, format!("{error:#}"));
        }
        for (name, &texture) in array.names.iter().zip(&array.textures) {
            self.ground_layers.insert(layer_key(&path, name), texture);
        }
        let broad = match array_path(ctx, start, BROAD_ARRAY)? {
            Some(path) => self.texture_array(&path, "_X2.dds")?,
            None => TextureArray::default(),
        };
        let layers = match layer_names(ctx, start)? {
            Some([side, top, wide]) => {
                let layer = |name: &str| {
                    let position =
                        array.position(name).with_context(|| format!("no layer {name:?} in {path}"));
                    position.map(|i| (broad.names.len() + i) as u8)
                };
                let broad = broad.position(&wide).map_or(0, |i| i as u8 + 1);
                Some(TerrainLayers { side: layer(&side)?, top: layer(&top)?, broad })
            }
            None => None,
        };
        Ok(Some(Terrain { textures: [broad.textures, array.textures].concat(), layers }))
    }

    /// The layer whose picture a material shows from above. Some materials name the layer of another region
    /// instead, but their pictures go by the right name.
    pub(super) fn ground_layer(&self, path: &str, material: &Material) -> Option<String> {
        let picture = |sampler| material.textures.iter().find(|binding| binding.sampler == sampler);
        let picture = picture("PyBaseColor").or_else(|| picture("PxzBaseColor"))?;
        let file = norm(&self.textures[picture.texture].name);
        let name = file.rsplit('\\').next()?.strip_suffix("_d.dds")?;
        Some(layer_key(path, name))
    }

    fn texture_array(&mut self, path: &str, ending: &str) -> Result<TextureArray> {
        let bytes = self.read(path)?;
        let head = crate::unpack::parse_head(&bytes).context("texture array header")??;
        let mut indices: Vec<u32> = head.ref_files.keys().copied().collect();
        indices.sort_unstable();
        let mut array = TextureArray::default();
        for image in indices.into_iter().filter_map(|i| head.ref_path(path, i)) {
            let file = image.rsplit('\\').next().unwrap_or(&image);
            // The array also refers to its source, which is not a layer.
            let Some(name) = file.strip_suffix(ending) else { continue };
            array.names.push(name.to_owned());
            array.textures.push(self.texture(&image)?);
        }
        ensure!(!array.textures.is_empty(), "empty texture array {path}");
        Ok(array)
    }

    /// Give the ground meshes of a static object the layers its collision shape names.
    pub(super) fn resolve_ground(&mut self, ctx: &Ctx<'_>, parts: &[Part], shape: &NodeLink<Surface>) {
        let unresolved: Vec<MeshId> =
            parts.iter().map(|part| part.mesh).filter(|&m| self.needs_layers(m)).collect();
        if unresolved.is_empty() {
            return;
        }
        let NodeLink::Inline(shape) = shape else {
            return self.report("terrain", ctx.path, "ground mesh without its own collision shape");
        };
        let ground = self.ground_triangles(ctx, shape);
        let layers = local_layers(unresolved.iter().map(|&m| &self.meshes[m]), &ground);
        if layers.is_empty() {
            self.report("terrain", ctx.path, "no collision triangle names a ground material");
        }
        for id in unresolved {
            let mesh = &mut self.meshes[id];
            let resolve = |local: u8| layers.get(&local).copied().unwrap_or_default();
            mesh.terrain_layers =
                mesh.joint_indices.iter().map(|&[a, b, c, _]| [a, b, c].map(resolve)).collect();
        }
    }

    fn needs_layers(&self, mesh: MeshId) -> bool {
        let mesh = &self.meshes[mesh];
        let per_vertex = |material: MaterialId| {
            self.materials[material].terrain.as_ref().is_some_and(|terrain| terrain.layers.is_none())
        };
        mesh.terrain_layers.is_empty()
            && !mesh.joint_indices.is_empty()
            && mesh.submeshes.iter().any(|submesh| per_vertex(submesh.material))
    }

    fn ground_triangles(&mut self, ctx: &Ctx<'_>, shape: &Surface) -> Vec<GroundTriangle> {
        let Some(Surf::Mesh { vertices, triangles, .. }) = shape.surf.as_ref().map(|node| &node.surf) else {
            return Vec::new();
        };
        let layers: Vec<Option<TerrainLayers>> = shape
            .materials
            .iter()
            .map(|material| {
                let SurfMaterial::Material(index) = material else { return None };
                let path = ctx.layout.head.ref_path(ctx.path, *index)?;
                let material = self.material_or_diagnostic(&path).ok()?;
                self.materials[material].terrain.as_ref()?.layers
            })
            .collect();
        triangles
            .iter()
            .filter_map(|triangle| {
                let layers = (*layers.get(usize::try_from(triangle.material).ok()?)?)?;
                let corner = |i: i32| vertices.get(i as usize).copied().map(Vec3::from);
                let [a, b, c] = triangle.v;
                Some(GroundTriangle { corners: [corner(a)?, corner(b)?, corner(c)?], layers })
            })
            .collect()
    }
}

/// Whether the material in a file names layers of the ground, such as that of penalty grass.
pub(super) fn names_layers(path: &str, bytes: &[u8]) -> Result<bool> {
    let layout = crate::nodes::layout(bytes)?;
    let ctx = Ctx { buf: bytes, layout: &layout, path };
    Ok(custom_materials(&ctx).into_iter().any(|start| matches!(layer_names(&ctx, start), Ok(Some(_)))))
}

/// A layer by its name and its region, whose folder the path starts with.
fn layer_key(path: &str, name: &str) -> String {
    let path = norm(path);
    let region = path.split('\\').next().unwrap_or_default();
    format!("{region}\\{}", name.to_ascii_lowercase())
}

/// The path of the texture array with this ending that a custom material samples.
fn array_path(ctx: &Ctx<'_>, start: usize, ending: &str) -> Result<Option<String>> {
    let Ok(at) = chunk(ctx, start, SAMPLERS) else { return Ok(None) };
    let mut r = cursor(ctx.buf, at)?;
    r.u32()?;
    for _ in 0..r.len()? {
        crate::crystal::id(&mut r)?;
        r.u32()?;
        let texture = ctx.noderef(&mut r, |c, r, _| c.skip_node(r))?;
        r.skip(8)?;
        if let NodeLink::External(path) = texture
            && norm(&path).ends_with(ending)
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The side, top and wide layer names, or nothing when the vertices choose.
fn layer_names(ctx: &Ctx<'_>, start: usize) -> Result<Option<[String; 3]>> {
    let mut r = cursor(ctx.buf, chunk(ctx, start, LAYER_NAMES)?)?;
    let version = r.u32()?;
    ensure!(version == 2, "terrain layer version {version}");
    let layers_per_vertex = r.u32()?;
    if layers_per_vertex != 0 {
        return Ok(None);
    }
    let names = [r.string()?, r.string()?, r.string()?];
    Ok(names[..2].iter().all(|name| !name.is_empty()).then_some(names))
}

/// Match every local number with the layers most of its area lies on.
fn local_layers<'a>(
    meshes: impl Iterator<Item = &'a Mesh>,
    ground: &[GroundTriangle],
) -> HashMap<u8, TerrainLayers> {
    let mut areas: HashMap<(u8, TerrainLayers), f32> = HashMap::new();
    for mesh in meshes {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners = triangle.map(|i| Vec3::from(mesh.positions[i as usize]));
            let center = (corners[0] + corners[1] + corners[2]) / 3.;
            let area = (corners[1] - corners[0]).cross(corners[2] - corners[0]).length();
            for (vertex, corner) in triangle.iter().zip(corners) {
                let local = main_layer(mesh, *vertex as usize);
                // Between two layers, ask next to the corner that is all this layer.
                let Some(layers) = nearest(ground, corner.lerp(center, 0.3)) else { continue };
                *areas.entry((local, layers)).or_default() += area;
            }
        }
    }
    let mut votes: Vec<_> = areas.into_iter().collect();
    votes.sort_by(|(a, area_a), (b, area_b)| {
        area_b
            .total_cmp(area_a)
            .then_with(|| (a.0, a.1.side, a.1.top, a.1.broad).cmp(&(b.0, b.1.side, b.1.top, b.1.broad)))
    });
    let mut found: HashMap<u8, TerrainLayers> = HashMap::new();
    for &((local, layers), _) in &votes {
        if !found.contains_key(&local) && !found.values().any(|&taken| taken == layers) {
            found.insert(local, layers);
        }
    }
    for ((local, layers), _) in votes {
        found.entry(local).or_insert(layers);
    }
    found
}

/// The local number with the largest weight at a vertex.
fn main_layer(mesh: &Mesh, vertex: usize) -> u8 {
    let [first, second, third, _] = mesh.joint_indices[vertex];
    match mesh.colors.first().and_then(|colors| colors.get(vertex)) {
        Some([_, green, ..]) if *green > 0.5 => second,
        Some([red, ..]) if *red <= 0.5 => third,
        _ => first,
    }
}

fn nearest(ground: &[GroundTriangle], point: Vec3) -> Option<TerrainLayers> {
    let distance = |triangle: &GroundTriangle| closest_point(triangle.corners, point).distance_squared(point);
    ground
        .iter()
        .map(|triangle| (distance(triangle), triangle.layers))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, layers)| layers)
}

fn closest_point([a, b, c]: [Vec3; 3], point: Vec3) -> Vec3 {
    let normal = (b - a).cross(c - a);
    let inside = |from: Vec3, to: Vec3| (to - from).cross(point - from).dot(normal) >= 0.;
    if normal != Vec3::ZERO && inside(a, b) && inside(b, c) && inside(c, a) {
        return point - normal * ((point - a).dot(normal) / normal.length_squared());
    }
    let on_edge = |from: Vec3, to: Vec3| {
        let along = to - from;
        let length = along.length_squared().max(f32::MIN_POSITIVE);
        from + along * ((point - from).dot(along) / length).clamp(0., 1.)
    };
    [on_edge(a, b), on_edge(b, c), on_edge(c, a)]
        .into_iter()
        .min_by(|p, q| p.distance_squared(point).total_cmp(&q.distance_squared(point)))
        .unwrap_or(a)
}

/// The custom material nodes of a file.
pub(super) fn custom_materials(ctx: &Ctx<'_>) -> Vec<usize> {
    ctx.layout.nodes.iter().filter(|n| n.class_id == CUSTOM_MATERIAL).map(|n| n.start).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layers(side: u8, top: u8) -> TerrainLayers {
        TerrainLayers { side, top, broad: 0 }
    }

    fn square(x: f32, layers: TerrainLayers) -> [GroundTriangle; 2] {
        let [a, b, c, d] = [[x, 0., 0.], [x, 0., 8.], [x + 8., 0., 8.], [x + 8., 0., 0.]].map(Vec3::from);
        [[a, b, c], [a, c, d]].map(|corners| GroundTriangle { corners, layers })
    }

    #[test]
    fn vertex_numbers_take_the_layers_below_them() {
        let ground: Vec<_> =
            [square(0., layers(3, 5)), square(8., layers(1, 2))].into_iter().flatten().collect();
        let mesh = Mesh {
            positions: vec![
                [0., 0., 0.],
                [0., 0., 8.],
                [8., 0., 8.],
                [8., 0., 0.],
                [8., 0., 8.],
                [16., 0., 0.],
            ],
            joint_indices: vec![[1, 0, 0, 0], [1, 0, 0, 0], [1, 0, 0, 0], [0; 4], [0; 4], [0; 4]],
            indices: (0..6).collect(),
            ..Default::default()
        };
        let found = local_layers([&mesh].into_iter(), &ground);
        assert_eq!(found, HashMap::from([(1, layers(3, 5)), (0, layers(1, 2))]));
    }

    #[test]
    fn colors_choose_the_layer_of_a_blended_vertex() {
        let mesh = Mesh {
            joint_indices: vec![[4, 7, 9, 0]; 3],
            colors: vec![vec![[1., 0., 1., 1.], [0., 1., 1., 1.], [0., 0., 1., 1.]]],
            ..Default::default()
        };
        assert_eq!([0, 1, 2].map(|vertex| main_layer(&mesh, vertex)), [4, 7, 9]);
    }
}
