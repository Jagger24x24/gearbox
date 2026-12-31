mod car;
mod clouds;
mod decode;
mod emitter;
pub mod gltf;
mod lamp;
mod live;
mod material;
mod mood;
mod night;
mod older_body;
mod pilot;
mod plants;
mod scene;
mod sign;
mod terrain;
mod texture;
mod tree_pose;
pub use crate::placement;

pub use car::{Bone, CarSkin, CarVisual, MovingPart, WheelPivot};
pub use clouds::{Cloud, CloudShade, Clouds, Glow, Puff};
pub use emitter::{Emitter, Particles, Pulse, Tint, read_particles};
pub use lamp::{Falloff, Lamp};
pub(crate) use mood::Tag;
pub(crate) use mood::linear;
pub use mood::{Fog, Mood, SURROUNDINGS, SunGlow, time_of_day};
pub use night::{NightSky, Star};
pub use pilot::{Build, JointPose, Pilot, PilotPart, Stance};
pub use plants::{Plant, Plants};
pub use scene::visual_scene;
pub use terrain::{Terrain, TerrainLayers};
pub use texture::{Texture, TextureData, write_full_width};

use crate::packs::PackSet;
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub type MeshId = usize;
pub type MaterialId = usize;
pub type TextureId = usize;
pub type Transform = [f32; 12];
pub const IDENTITY: Transform = [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.];

#[derive(Clone, Debug, Default, Serialize)]
pub struct Mesh {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<Vec<[f32; 2]>>,
    pub tangent_u: Vec<[f32; 3]>,
    pub tangent_v: Vec<[f32; 3]>,
    pub colors: Vec<Vec<[f32; 4]>>,
    pub joint_indices: Vec<[u8; 4]>,
    /// The shares of the first three joints. The fourth has the rest.
    pub blend_weights: Vec<[f32; 3]>,
    pub skin_bones: Vec<String>,
    /// The ground layers each vertex blends, weighted by its red, green and remaining color.
    pub terrain_layers: Vec<[TerrainLayers; 3]>,
    pub vegetation: Option<crate::veget::Params>,
    /// Where the light of each vertex is within the mesh's patch of the map's lightmap, from 0 to 1.
    pub light_uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub submeshes: Vec<Submesh>,
    /// The lamps of the model, on the first of its meshes.
    pub lamps: Vec<Lamp>,
    /// The sparks and the fog of an effect, which has no surface.
    pub emitters: Vec<Emitter>,
    pub lod: u32,
}
#[derive(Clone, Debug, Serialize)]
pub struct Submesh {
    pub first_index: u32,
    pub index_count: u32,
    pub material: MaterialId,
    pub lod_mask: u32,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Material {
    pub name: String,
    pub surface_id: Option<u8>,
    pub gameplay_id: Option<u8>,
    pub textures: Vec<TextureBinding>,
    pub terrain: Option<Terrain>,
    /// The layer of its region's ground that it looks like from above, if it has pictures of its own.
    pub ground_layer: Option<String>,
    pub base_color: Option<[f32; 4]>,
    /// The game's material that a custom one looks like.
    pub link: Option<String>,
    /// What white, green, blue, red and black look like on it, for maps that color it.
    pub paints: Option<[[f32; 3]; 5]>,
    /// How many times brighter than its picture its light is.
    pub light_scale: Option<f32>,
}
impl Material {
    /// Whether its pictures lie over the world instead of over each mesh. Those of some decals do too.
    fn is_ground(&self) -> bool {
        let has = |sampler| self.textures.iter().any(|binding| binding.sampler == sampler);
        self.terrain.is_some() || has("PxzBaseColor") && !has("TOpacity")
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct TextureBinding {
    pub sampler: String,
    pub role: TextureRole,
    pub texture: TextureId,
    pub bitmap_usage: Option<u8>,
    /// How it lies, where it is laid over the world.
    pub laid: Option<Laid>,
}
/// How a picture lies over the world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Laid {
    /// How often it repeats in a metre.
    pub repeats: f32,
    pub shift: [f32; 2],
    /// In degrees.
    pub turn: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TextureRole {
    Albedo,
    Normal,
    Specular,
    Emissive,
    Other,
}
#[derive(Clone, Debug, Serialize)]
pub struct Instance {
    pub name: String,
    pub mesh_id: MeshId,
    pub transform: Transform,
    pub material_overrides: BTreeMap<MaterialId, MaterialId>,
    /// Part of a dynamic object, which the physics may move.
    pub dynamic: bool,
    /// The color the map's author gave it.
    pub color: gearbox_gbx::map::MapColor,
    /// The color of its lamps at a strength of one, if a picture that the map's author chose sets it.
    pub light: Option<[f32; 3]>,
    /// The color of its sparks, if the map's author chose one.
    pub tint: Option<Tint>,
    /// The number of its block or item and of the mesh in it, as in [`gearbox_gbx::map::Patch`].
    pub patch: Option<[u32; 2]>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub feature: String,
    pub asset: String,
    pub message: String,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Scene {
    pub instances: Vec<Instance>,
    pub diagnostics: Vec<Diagnostic>,
    pub bounds_checks: Vec<BoundsCheck>,
    pub placements: usize,
    pub decoded_placements: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct BoundsCheck {
    pub block: String,
    pub visual: [[f32; 3]; 2],
    pub collision: [[f32; 3]; 2],
    pub overlap: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Part {
    pub mesh: MeshId,
    pub chain: Vec<crate::assets::Loc>,
    pub dynamic: bool,
    /// Which of the model's meshes it belongs to. Its parts have different materials. Trees and effects
    /// have none.
    pub number: Option<u32>,
}

/// Add the parts of the next entity of a model.
pub(crate) fn add_entity(model: &mut Vec<Part>, place: crate::assets::Loc, parts: Vec<Part>) {
    let first = model.iter().filter_map(|part| part.number).max().map_or(0, |last| last + 1);
    model.extend(parts.into_iter().map(|mut part| {
        part.chain.insert(0, place);
        Part { number: part.number.map(|number| first + number), ..part }
    }));
}

struct Decoded {
    result: std::result::Result<Vec<Part>, String>,
    diagnostics: Vec<Diagnostic>,
}
pub struct VisualCache {
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
    pub diagnostics: Vec<Diagnostic>,
    packs: PackSet,
    cars: HashMap<crate::assets::Car, CarVisual>,
    files: HashMap<String, Vec<u8>>,
    decoded: HashMap<String, Decoded>,
    material_ids: HashMap<String, MaterialId>,
    texture_ids: HashMap<String, TextureId>,
    /// What grows on the ground of a vista, by the picture of that ground.
    pub plants: HashMap<TextureId, Vec<Plants>>,
    /// The pictures of the layers of the ground, by their names.
    pub ground_layers: HashMap<String, TextureId>,
    embedded: HashMap<String, Vec<u8>>,
    embedded_models: HashMap<String, String>,
    /// What the stadium car wears instead of the default.
    skin: Option<Arc<CarSkin>>,
    /// The pictures of the map's screens that the game downloaded, by the paths in the map.
    downloads: HashMap<String, std::path::PathBuf>,
    /// The files that replace those of a material, or that they do not exist, by their paths.
    skin_files: HashMap<String, Option<TextureId>>,
    /// How bright pictures are on average in red, green and blue.
    averages: HashMap<TextureId, [f32; 3]>,
    /// The environment of the map, whose pictures replace those of the stadium.
    region: String,
    /// The palette of the map's colors, and its colors where a material has none of its own.
    palette: gearbox_gbx::map::ColorPalette,
    default_paints: Option<[[f32; 3]; 5]>,
}
impl VisualCache {
    pub fn new(packs: PackSet) -> Self {
        Self {
            packs,
            cars: HashMap::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            textures: Vec::new(),
            diagnostics: Vec::new(),
            files: HashMap::new(),
            decoded: HashMap::new(),
            material_ids: HashMap::new(),
            texture_ids: HashMap::new(),
            plants: HashMap::new(),
            ground_layers: HashMap::new(),
            embedded: HashMap::new(),
            embedded_models: HashMap::new(),
            skin: None,
            downloads: HashMap::new(),
            skin_files: HashMap::new(),
            averages: HashMap::new(),
            region: String::new(),
            palette: Default::default(),
            default_paints: None,
        }
    }
    /// Let the stadium car wear a player's skin.
    pub fn wear(&mut self, skin: Option<Arc<CarSkin>>) {
        self.skin = skin;
    }
    pub fn model(&mut self, path: &str, variant: usize) -> Result<Vec<Instance>> {
        Ok(self
            .file_parts(path, variant, 0)?
            .into_iter()
            .map(|p| Instance {
                name: path.into(),
                mesh_id: p.mesh,
                transform: transform(chain(&p.chain)),
                material_overrides: BTreeMap::new(),
                dynamic: p.dynamic,
                color: Default::default(),
                light: None,
                tint: None,
                patch: None,
            })
            .collect())
    }
    pub fn car(&mut self, car: crate::assets::Car) -> Result<CarVisual> {
        if let Some(visual) = self.cars.get(&car) {
            self.diagnostics.extend(visual.diagnostics.clone());
            return Ok(visual.clone());
        }
        let visual = car::load(self, car)?;
        self.cars.insert(car, visual.clone());
        Ok(visual)
    }
    /// Whether the player's skin has this file.
    fn is_worn(&self, path: &str) -> bool {
        self.skin.as_ref().is_some_and(|skin| skin.file(&norm(path)).is_some())
    }
    fn report(&mut self, feature: &str, asset: &str, message: impl ToString) {
        self.diagnostics.push(Diagnostic {
            feature: feature.into(),
            asset: asset.into(),
            message: message.to_string(),
        });
    }
    pub fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        let key = norm(path);
        if let Some(bytes) = self.files.get(&key) {
            return Ok(bytes.clone());
        }
        if let Some(bytes) = self.skin.as_ref().and_then(|skin| skin.file(&key)) {
            return Ok(bytes.to_vec());
        }
        let bytes = match self.embedded.get(&key) {
            Some(b) if b.starts_with(b"GBX") => crate::embedded::plain_gbx(b)?,
            Some(b) => b.clone(),
            None => self.packs.read_path(path)?,
        };
        self.files.insert(key, bytes.clone());
        Ok(bytes)
    }
}
fn norm(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}
pub(crate) fn transform(loc: crate::assets::Loc) -> Transform {
    let mut out = IDENTITY;
    let [x, y, z, w] = loc.rotation;
    out[..9].copy_from_slice(&crate::reader_math::quat_matrix([w, x, y, z]));
    out[9..].copy_from_slice(&loc.position);
    out
}
pub(crate) fn chain(chain: &[crate::assets::Loc]) -> crate::assets::Loc {
    let mut it = chain.iter().rev();
    let mut acc = it.next().copied().unwrap_or(crate::assets::Loc::IDENTITY);
    for parent in it {
        acc = scene::iso_loc(placement::compose(scene::loc_iso(*parent), scene::loc_iso(acc)));
    }
    acc
}
pub fn point(t: Transform, p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| (t[i * 3] * p[0] + t[i * 3 + 1] * p[1]) + t[i * 3 + 2] * p[2] + t[9 + i])
}
pub fn bounds(points: impl IntoIterator<Item = [f32; 3]>) -> Option<[[f32; 3]; 2]> {
    let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    let mut any = false;
    for p in points {
        any = true;
        for k in 0..3 {
            b[0][k] = b[0][k].min(p[k]);
            b[1][k] = b[1][k].max(p[k]);
        }
    }
    any.then_some(b)
}
