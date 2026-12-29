use gearbox_platform::time::Instant;
use gearbox_platform::{fs, thread};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use gearbox_packs::assets::Car;
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::{self as tv, CarSkin, TextureData, VisualCache};
use glam::{Mat4, Vec3};

use crate::bodywork::Joint;
use crate::effects::EffectsData;
use crate::lightmap::{self, LightPictures};
use crate::mesh::Vertex;
use crate::open_sky::OpenSky;
use crate::panels::{self, Crop, Lit, Panel, WHOLE};
use crate::pilot::{DriverLook, PilotData};
use crate::sight::{self, Sight};

pub struct TexData {
    pub width: u32,
    pub height: u32,
    pub format: wgpu::TextureFormat,
    /// Array layers, or zero for a plain texture.
    pub layers: u32,
    /// All levels of the first layer, then those of the next.
    pub mips: Vec<Vec<u8>>,
}

#[derive(Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub parts: Vec<(u32, u32, usize)>,
}

#[derive(Clone, Copy)]
pub struct Placed {
    pub mesh: usize,
    pub part: usize,
    pub material: usize,
    pub transform: Mat4,
    pub surroundings: bool,
    pub dynamic: bool,
    /// The number of its block or item, and of its mesh there. See [`tv::Instance::patch`].
    pub patch: Option<[u32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatKind {
    Opaque,
    /// The game's own materials for items that players make, in a color of their choice.
    Custom,
    Terrain,
    Projected,
    /// Ground under a partly transparent picture.
    Overlaid,
    Paint,
    /// Bodywork in the color the player picked.
    Recolored,
    /// A lit screen or lamp.
    Screen,
    /// Partly bare metal, by the alpha of its texture.
    Metal,
    Cutout,
    /// The grass of the stadium, which only shows up close.
    Blades,
    Plants,
    Decal,
    Glass,
    Water,
    Holo,
    Glow,
    Skip,
}

/// How rough a paint without a map of it is.
const PAINT_ROUGHNESS: u8 = 64;
/// From the middle of a wheel to where its flame leaves it.
const REACH_WITHOUT_DISC: f32 = 0.2;
/// Water without the look of an environment.
const PLAIN_WATER: [f32; 4] = [0.32, 0.42, 0.52, 0.72];

pub struct MaterialData {
    pub kind: MatKind,
    pub texture: Option<usize>,
    /// How rough it is in red, and how metallic in green.
    pub rough: Option<usize>,
    /// How far its bumps lean along the picture, and up it.
    pub bumps: Option<usize>,
    /// A picture that lies over the world and shades it, such as the stripes of mown grass.
    pub pattern: Option<(usize, tv::Laid)>,
    pub base: [f32; 4],
    pub gameplay: Option<u8>,
    /// A changing picture, and the texture of each of its cells.
    pub panel: Option<(Panel, Vec<usize>)>,
    /// The texture of a car's lamps, for [`crate::mesh::Pass::Lamps`].
    pub lamps: Option<usize>,
}

impl MaterialData {
    fn of_plants(picture: usize) -> Self {
        Self {
            kind: MatKind::Plants,
            texture: Some(picture),
            rough: None,
            bumps: None,
            pattern: None,
            base: [1.0; 4],
            gameplay: None,
            panel: None,
            lamps: None,
        }
    }
}

pub struct CarData {
    pub body: Vec<Placed>,
    pub wheels: Vec<WheelData>,
    /// The moving parts of the body, by the joint that moves each.
    pub moving: Vec<(usize, Vec<Placed>)>,
    pub joints: Vec<Joint>,
    /// Where the exhaust ends, in the car's frame.
    pub exhaust: Option<Vec3>,
    /// Where the driver sits.
    pub seat: Option<Mat4>,
    pub display: SpeedDisplay,
    pub cells: crate::bib::Cells,
}

pub struct WheelData {
    pub pivot: Vec3,
    pub hubs: Vec<Placed>,
    pub parts: Vec<Placed>,
    pub reactor: Option<ReactorData>,
}

pub struct ReactorData {
    pub pivot: Vec3,
    /// From the pivot to the disc's outer face.
    pub reach: f32,
    pub parts: Vec<Placed>,
}

pub struct VisualWorld {
    pub meshes: Vec<MeshData>,
    pub materials: Vec<MaterialData>,
    pub textures: Vec<Option<TexData>>,
    pub placed: Vec<Placed>,
    pub initial: Car,
    pub cars: HashMap<Car, CarData>,
    pub cam1: crate::camera::Cam1,
    pub mood: Option<tv::Mood>,
    /// The lamps that are on.
    pub lamps: Vec<tv::Lamp>,
    /// What each of them sees.
    pub sights: Vec<Sight>,
    pub open_sky: OpenSky,
    /// The light that the game computed, and where every mesh has its own.
    pub lightmap: Option<LightPictures>,
    pub light_places: HashMap<[u32; 2], [f32; 4]>,
    /// Sparks and fog.
    pub effects: EffectsData,
    /// Seated in the cars.
    pub driver: Option<PilotData>,
    /// The time of day at which cars have their headlights on.
    pub is_night: bool,
    /// The characters that are written on cars.
    pub characters: HashMap<char, TexData>,
    pub report: String,
}

pub fn mat4(t: &tv::Transform) -> Mat4 {
    Mat4::from_cols_array(&[
        t[0], t[3], t[6], 0.0, t[1], t[4], t[7], 0.0, t[2], t[5], t[8], 0.0, t[9], t[10], t[11], 1.0,
    ])
}

pub fn track_box(map: &gearbox_gbx::Map) -> Option<(Vec3, Vec3)> {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for b in &map.blocks {
        let p = match b.free {
            Some((pos, _)) => Vec3::from(pos),
            None => {
                Vec3::new(b.coord[0] as f32 * 32.0, b.coord[1] as f32 * 8.0 - 64.0, b.coord[2] as f32 * 32.0)
            }
        };
        lo = lo.min(p);
        hi = hi.max(p + Vec3::new(32.0, 8.0, 32.0));
    }
    for it in &map.items {
        lo = lo.min(Vec3::from(it.position));
        hi = hi.max(Vec3::from(it.position));
    }
    (lo.x <= hi.x).then(|| (lo - Vec3::new(48.0, 96.0, 48.0), hi + Vec3::new(48.0, 160.0, 48.0)))
}

/// What the player's choices change about the look of a track.
#[derive(Clone, Default)]
pub struct Look {
    pub skin: Option<Arc<CarSkin>>,
    pub driver: Option<DriverLook>,
    /// The car to start in, or nothing for the map's own.
    pub car: Option<Car>,
    /// Played from the page of the official campaigns, which puts the season's emblem on the road.
    pub in_campaign: bool,
    /// Gets the pictures of a map that are still missing, for the packs in this folder.
    pub fetch_pictures: Option<fn(&Path, &gearbox_gbx::Map)>,
}

pub fn load(packs: &Path, map: &Path, bc: bool, look: Look) -> Result<VisualWorld> {
    let t0 = Instant::now();
    let set = PackSet::open(packs)?;
    let assets = gearbox_packs::assets::Assets::from_packs(&set, &gearbox_packs::catalog::PAKS)?;
    let parsed =
        gearbox_gbx::Map::parse(&fs::read(map)?).with_context(|| format!("parsing {}", map.display()))?;
    if let Some(fetch) = look.fetch_pictures {
        fetch(packs, &parsed);
    }
    let track = track_box(&parsed);
    let cam1 = crate::camera::Cam1::load(&set).unwrap_or_else(|e| {
        gearbox_platform::log!("Cam 1 using default dimensions: {e:#}");
        crate::camera::Cam1::default()
    });
    let collection = parsed.decoration_collection.as_deref().or(parsed.collection.as_deref());
    let mood = gearbox_packs::packs::environment(collection)
        .context("unknown environment")
        .and_then(|environment| tv::Mood::load(&set, environment, tv::time_of_day(&parsed)))
        .inspect_err(|e| gearbox_platform::log!("Mood: {e:#}"))
        .ok();
    let driver = look.driver.map(|driver| {
        let packs = packs.to_path_buf();
        thread::spawn(move || driver.load(PackSet::open(&packs)?, tv::Stance::Seated, bc))
    });
    let mut cache = VisualCache::new(set);
    cache.wear(look.skin);
    let mut scene = tv::visual_scene(&parsed, &assets, &mut cache)?;
    let pictures = gearbox_packs::install::live_pictures(packs);
    cache.show_live(&parsed, &mut scene, &pictures, look.in_campaign);
    let own_car = || parsed.player_model.as_deref().and_then(Car::from_name);
    let initial = look.car.or_else(own_car).unwrap_or(Car::Sport);
    // Custom surfaces as well as gates can switch models. Keep the four rigs resident
    // so seeking across a switch never needs a disk read or a GPU upload.
    let is_night = tv::time_of_day(&parsed) == "Night";
    let lamps = lamps(&cache, &scene, is_night);
    let effects = EffectsData::new(&cache, &scene, &lamps, bc);
    let older = Some(initial).filter(|car| car.is_classic());
    let cars: Vec<Car> = Car::ALL.into_iter().chain(older).collect();
    let world = build(cache, &scene, track, initial, &cars, bc, t0);
    let driver = driver.and_then(|driver| driver.join().ok());
    let driver =
        driver.and_then(|driver| driver.inspect_err(|e| gearbox_platform::log!("Driver: {e:#}")).ok());
    let to_light = mood.as_ref().map_or(Vec3::Y, |mood| mood.to_light.into());
    let (sights, open_sky) =
        sight::look_around(&lamps, &world.meshes, &world.materials, &world.placed, track, to_light);
    let light = parsed.lightmap.as_ref();
    let lightmap = light.and_then(|light| {
        LightPictures::new(light).inspect_err(|e| gearbox_platform::log!("Lightmap: {e:#}")).ok()
    });
    let light_places = light.filter(|_| lightmap.is_some()).map(lightmap::places).unwrap_or_default();
    Ok(VisualWorld {
        cam1,
        mood,
        lamps,
        sights,
        open_sky,
        lightmap,
        light_places,
        effects,
        driver,
        is_night,
        ..world
    })
}

fn lamps(cache: &VisualCache, scene: &tv::Scene, is_night: bool) -> Vec<tv::Lamp> {
    let of_model = |instance: &tv::Instance| {
        let shine = move |lamp: &tv::Lamp| {
            let strength = lamp.color.into_iter().fold(0.0, f32::max);
            let color = instance.light.map_or(lamp.color, |light| light.map(|part| part * strength));
            tv::Lamp { color, ..lamp.placed(instance.transform) }
        };
        cache.meshes[instance.mesh_id].lamps.iter().map(shine).collect::<Vec<_>>()
    };
    scene
        .instances
        .iter()
        .flat_map(of_model)
        .filter(|lamp| lamp.reach > 0.0 && lamp.color != [0.0; 3] && (is_night || !lamp.night_only))
        .collect()
}

/// Only a car, for the menus.
pub fn load_car(packs: PackSet, car: Car, bc: bool, skin: Option<Arc<CarSkin>>) -> VisualWorld {
    let mut cache = VisualCache::new(packs);
    cache.wear(skin);
    build(cache, &tv::Scene::default(), None, car, &[car], bc, Instant::now())
}

fn build(
    mut cache: VisualCache,
    scene: &tv::Scene,
    track: Option<(Vec3, Vec3)>,
    initial: Car,
    cars: &[Car],
    bc: bool,
    t0: Instant,
) -> VisualWorld {
    let car_visuals: Vec<_> = cars
        .iter()
        .filter_map(|&car| match cache.car(car) {
            Ok(cv) => Some((car, cv)),
            Err(e) => {
                gearbox_platform::log!("Missing {} visual: {e:#}", car.name());
                None
            }
        })
        .collect();
    let recolored: std::collections::HashSet<usize> = car_visuals
        .iter()
        .filter(|(car, _)| *car != Car::Sport)
        .flat_map(|(_, visual)| &visual.instances)
        .flat_map(|instance| instance.material_overrides.values().copied())
        .collect();
    let primed: std::collections::HashSet<usize> = car_visuals
        .iter()
        .filter(|(car, _)| car.is_classic())
        .flat_map(|(_, visual)| &visual.instances)
        .flat_map(|instance| cache.meshes[instance.mesh_id].submeshes.iter().map(|part| part.material))
        .collect();
    let t_scene = t0.elapsed();

    let t1 = Instant::now();
    let mut meshes: Vec<MeshData> = cache.meshes.iter().map(mesh_data).collect();
    let mut materials: Vec<MaterialData> = cache
        .materials
        .iter()
        .map(|m| MaterialData {
            kind: MatKind::Opaque,
            texture: m.textures.iter().find(|b| b.role == tv::TextureRole::Albedo).map(|b| b.texture),
            rough: None,
            bumps: None,
            pattern: None,
            base: m.base_color.unwrap_or([1.0; 4]),
            gameplay: m.gameplay_id,
            panel: None,
            lamps: None,
        })
        .collect::<Vec<_>>();
    // Grass blades are lit like the ground they stand on, not like small walls.
    for mesh in &mut meshes {
        for &(first, count, _) in mesh.parts.iter().filter(|part| blades(&cache.materials[part.2]).is_some())
        {
            for &index in &mesh.indices[first as usize..(first + count) as usize] {
                mesh.vertices[index as usize].normal = [0, 127, 0, 127];
            }
        }
    }
    let n = cache.textures.len();
    let mut textures: Vec<Option<TexData>> = (0..n).map(|_| None).collect();
    // Items often repeat the same materials, so each result is made only once.
    let mut bakes: HashMap<Bake, usize> = HashMap::new();
    let mut baked = |textures: &mut Vec<Option<TexData>>, bake: Bake| {
        *bakes.entry(bake).or_insert_with(|| {
            textures.push(None);
            textures.len() - 1
        })
    };
    let mut cell_light = HashMap::new();
    for (i, m) in cache.materials.iter().enumerate() {
        let md = &mut materials[i];
        md.kind = classify(m, &cache.textures);
        md.texture = albedo(m, &cache.textures).map(|b| b.texture);
        if is_stadium_grass(&m.name) {
            md.base[3] = STADIUM_GRASS;
        }
        if md.kind == MatKind::Opaque && is_ice(m) {
            md.base[3] = ICE;
        }
        if let Some(blades) = blades(m) {
            md.kind = MatKind::Blades;
            md.rough = Some(baked(&mut textures, Bake::Numbers(blades.texture)));
        }
        // The game doubles these pictures, so their half gray changes nothing.
        let pattern = m.textures.iter().find(|b| matches!(b.sampler.as_str(), "GrassX2" | "PyX2"));
        md.pattern = pattern.and_then(|b| Some((baked(&mut textures, Bake::Pattern(b.texture)), b.laid?)));
        let emissive = m.textures.iter().find(|b| b.role == tv::TextureRole::Emissive).map(|b| b.texture);
        match md.kind {
            MatKind::Decal => {
                let opacity = m.textures.iter().find(|b| b.sampler.eq_ignore_ascii_case("TOpacity"));
                if let (Some(a), Some(o)) = (md.texture, opacity) {
                    md.texture = Some(baked(&mut textures, Bake::Opacity([a, o.texture])));
                }
            }
            // The skins of these cars are rough placeholders for the picked color.
            MatKind::Paint => {
                let map = car_map(m, "Skin_CoatR").or_else(|| car_map(m, "Skin_R"));
                let rough = map.and_then(|map| roughness(&cache.textures[map])).unwrap_or(PAINT_ROUGHNESS);
                md.base[3] = f32::from(rough) / 255.0;
                md.lamps = car_map(m, "Skin_I").map(|lamps| baked(&mut textures, Bake::Lamps(lamps)));
                if let Some(shade) = car_map(m, "Skin_AO").filter(|_| recolored.contains(&i)) {
                    md.kind = MatKind::Recolored;
                    md.texture = Some(baked(&mut textures, Bake::Shade(shade, rough)));
                }
                // The older cars come in gray, to be painted in the picked color.
                if let Some(primer) = md.texture.filter(|_| primed.contains(&i)) {
                    md.kind = MatKind::Recolored;
                    md.texture = Some(baked(&mut textures, Bake::Primer(primer, rough)));
                }
            }
            MatKind::Opaque => {
                if let Some(albedo) = md.texture.filter(|_| car_map(m, "Details_R").is_some()) {
                    let shade = car_map(m, "Details_AO");
                    md.kind = MatKind::Metal;
                    md.lamps = car_map(m, "Details_I").map(|lamps| baked(&mut textures, Bake::Lamps(lamps)));
                    md.texture = Some(baked(&mut textures, Bake::Details(albedo, shade)));
                }
            }
            MatKind::Water => {
                md.texture = waves(m).map(|b| baked(&mut textures, Bake::Numbers(b.texture)));
                md.base = PLAIN_WATER;
            }
            MatKind::Glass => {
                md.base = if car_map(m, "Glass_I").is_some() {
                    CAR_GLASS
                } else if file_name(&m.name) == "warpglass.material.gbx" {
                    [1.0, 1.0, 1.0, MILKY_GLASS]
                } else {
                    [0.7, 0.75, 0.8, 0.35]
                }
            }
            MatKind::Screen => {
                let mut frame = |crop: Crop| {
                    let source = LitSource::new(m, &cache.textures);
                    baked(&mut textures, Bake::Lit(source, crop.map(f32::to_bits)))
                };
                let panel = Panel::from_material(m.link.as_deref().unwrap_or(&m.name));
                let frames: Vec<usize> =
                    panel.map_or(vec![WHOLE], Panel::cells).into_iter().map(&mut frame).collect();
                md.texture = Some(frames[0]);
                md.base = [1.0, 1.0, 1.0, screen_light(m, &cache.textures, &mut cell_light)];
                md.panel = panel.map(|panel| (panel, frames));
            }
            MatKind::Holo => {
                md.texture = emissive;
                let key = std::iter::once(m.name.as_str())
                    .chain(m.textures.iter().map(|b| cache.textures[b.texture].name.as_str()))
                    .collect::<String>();
                let [r, g, b] = holo_rgb(&key);
                md.base = [r, g, b, 0.6];
            }
            MatKind::Glow => {
                md.texture = emissive;
                md.base = [1.0, 1.0, 1.0, 0.75];
            }
            _ => {}
        }
        if let Some(repeats) = custom_repeats(m).filter(|_| md.kind == MatKind::Custom) {
            // The game takes these colors as amounts of light. The shader expects them as on a screen.
            let [red, green, blue, _] = md.base.map(|part| part.powf(1.0 / 2.2));
            md.base = [red, green, blue, if is_ice(m) { -repeats } else { repeats }];
        }
        if matches!(
            md.kind,
            MatKind::Opaque | MatKind::Custom | MatKind::Decal | MatKind::Paint | MatKind::Metal
        ) {
            let mut map = |role| {
                let map = m.textures.iter().find(|b| b.role == role).map(|map| map.texture);
                // Tiny maps are the same everywhere.
                let is_even = |map: usize| cache.textures[map].width <= 16 && role == tv::TextureRole::Normal;
                map.filter(|&map| !is_even(map)).map(|map| baked(&mut textures, Bake::Numbers(map)))
            };
            md.rough = map(tv::TextureRole::Specular);
            md.bumps = map(tv::TextureRole::Normal);
            if md.kind == MatKind::Paint && md.rough.is_some() && car_map(m, "Skin_CoatR").is_none() {
                // Without a coat over it, the map says how rough each part is.
                md.base[3] = 0.0;
            }
        }
    }
    let mut colored = HashMap::new();
    for instance in &scene.instances {
        for submesh in &cache.meshes[instance.mesh_id].submeshes {
            let i = instance.material_overrides.get(&submesh.material).copied().unwrap_or(submesh.material);
            let Some(mask) = color_mask(&cache.materials[i], &cache.textures) else { continue };
            let Some(paint) = panels::paint(&cache.materials[i], instance.color) else { continue };
            if colored.contains_key(&(i, instance.color)) {
                continue;
            }
            let MaterialData { kind, texture, rough, bumps, pattern, base, gameplay, .. } = materials[i];
            let mut material = MaterialData {
                kind,
                texture,
                rough,
                bumps,
                pattern,
                base,
                gameplay,
                panel: None,
                lamps: None,
            };
            match (kind, texture) {
                // Lettering stays readable on the color under it.
                (MatKind::Decal, _) if file_name(&cache.textures[mask].name).starts_with("decalpaint") => {
                    let [red, green, blue] = paint;
                    material.base = [red, green, blue, base[3]];
                }
                (MatKind::Opaque | MatKind::Cutout | MatKind::Decal, Some(texture))
                    if texture < cache.textures.len() =>
                {
                    let bake = Bake::Recolor { texture, mask, paint: paint.map(f32::to_bits) };
                    material.texture = Some(baked(&mut textures, bake));
                }
                _ => continue,
            }
            colored.insert((i, instance.color), materials.len());
            materials.push(material);
        }
    }
    let pictures: BTreeSet<usize> = cache.plants.values().flatten().map(|plants| plants.picture).collect();
    let mut plant_materials = HashMap::new();
    for picture in pictures {
        plant_materials.insert(picture, materials.len());
        materials.push(MaterialData::of_plants(picture));
    }
    let used = materials.iter().flat_map(|material| {
        let cells = material.panel.iter().flat_map(|(_, cells)| cells.iter().copied());
        material.texture.into_iter().chain(cells)
    });
    // Not the many bumps and masks that nothing draws.
    let plain: HashSet<usize> = used.filter(|&texture| texture < n).collect();
    bakes.extend(plain.iter().map(|&texture| (Bake::Plain(texture), texture)));
    bake_all(bakes, &cache.textures, &mut textures, bc);
    for material in materials.iter_mut().filter(|material| matches!(material.kind, MatKind::Decal)) {
        if material.texture.is_some_and(|texture| texture >= n && textures[texture].is_none()) {
            material.kind = MatKind::Skip;
        }
    }
    add_ground(&cache, bc, &mut materials, &mut textures);
    let t_tex = t1.elapsed();

    let expand =
        |inst: &tv::Instance, extra: Mat4, surroundings: &dyn Fn(Mat4, usize) -> bool| -> Vec<Placed> {
            let tr = extra * mat4(&inst.transform);
            let m = &cache.meshes[inst.mesh_id];
            let sur = surroundings(tr, inst.mesh_id);
            m.submeshes
                .iter()
                .enumerate()
                .map(|(k, sm)| (k, inst.material_overrides.get(&sm.material).copied().unwrap_or(sm.material)))
                .map(|(k, material)| Placed {
                    mesh: inst.mesh_id,
                    part: k,
                    material: colored.get(&(material, inst.color)).copied().unwrap_or(material),
                    transform: tr,
                    surroundings: sur,
                    dynamic: inst.dynamic,
                    patch: inst.patch.filter(|_| {
                        !m.light_uvs.is_empty() && !is_stadium_grass(&cache.materials[material].name)
                    }),
                })
                .collect()
        };
    let centers: Vec<Vec3> = meshes
        .iter()
        .map(|m| {
            if m.vertices.is_empty() {
                return Vec3::ZERO;
            }
            let (lo, hi) =
                m.vertices.iter().fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), v| {
                    (lo.min(Vec3::from(v.pos)), hi.max(Vec3::from(v.pos)))
                });
            (lo + hi) * 0.5
        })
        .collect();
    let is_sur = |tr: Mat4, mesh: usize| match track {
        Some((lo, hi)) => {
            let c = tr.transform_point3(centers[mesh]);
            c.cmplt(lo).any() || c.cmpgt(hi).any()
        }
        None => false,
    };
    let mut placed = Vec::new();
    for inst in &scene.instances {
        placed.extend(expand(inst, Mat4::IDENTITY, &is_sur));
    }
    crate::plants::grow(&cache, &plant_materials, &mut meshes, &mut placed);
    let cars = car_visuals
        .into_iter()
        .map(|(car, cv)| {
            let on_wheel = |w: &tv::WheelPivot| {
                let reactor = w.reactor.iter().flat_map(|reactor| &reactor.instances);
                w.instances.iter().chain(&w.hubs).chain(reactor).copied().collect::<Vec<_>>()
            };
            let moving: std::collections::HashSet<usize> = cv
                .wheels
                .iter()
                .flat_map(on_wheel)
                .chain(cv.moving.iter().flat_map(|part| part.instances.iter().copied()))
                .collect();
            let none = |_: Mat4, _: usize| false;
            let body = cv
                .instances
                .iter()
                .enumerate()
                .filter(|(i, _)| !moving.contains(i))
                .flat_map(|(_, inst)| expand(inst, Mat4::IDENTITY, &none))
                .collect();
            let parts = |indices: &[usize]| {
                indices.iter().flat_map(|&i| expand(&cv.instances[i], Mat4::IDENTITY, &none)).collect()
            };
            let reach = |parts: &[Placed]| {
                let vertices = parts.iter().flat_map(|part| &meshes[part.mesh].vertices);
                let reach = vertices.map(|vertex| vertex.pos[0].abs()).fold(0.0, f32::max);
                // Skins of their own may have no disc, but their wheels still burn on the outside.
                if reach > 0.0 { reach } else { REACH_WITHOUT_DISC }
            };
            let place = |transform: &tv::Transform| mat4(transform).w_axis.truncate();
            let wheels = cv
                .wheels
                .iter()
                .map(|w| WheelData {
                    pivot: place(&w.transform),
                    hubs: parts(&w.hubs),
                    parts: parts(&w.instances),
                    reactor: w.reactor.as_ref().map(|r| {
                        let parts: Vec<Placed> = parts(&r.instances);
                        ReactorData { pivot: place(&r.transform), reach: reach(&parts), parts }
                    }),
                })
                .collect();
            let joints = cv.skeleton.iter().map(|bone| Joint {
                name: bone.name.clone(),
                parent: usize::try_from(bone.parent).ok(),
                rest: mat4(&bone.bind_transform),
            });
            let joints = joints.collect();
            let moving = cv.moving.iter().map(|part| (part.bone, parts(&part.instances))).collect();
            let exhaust = cv.skeleton.iter().find(|bone| bone.name == "Exhaust");
            let exhaust = exhaust.map(|bone| place(&bone.bind_transform));
            let seat = cv.skeleton.iter().find(|bone| bone.name.starts_with("PlayerSeat"));
            let seat = seat.map(|bone| mat4(&bone.bind_transform));
            let display = speed_display(&cv, &cache);
            let cells = crate::bib::cells(&cv, &cache);
            (car, CarData { body, wheels, moving, joints, exhaust, seat, display, cells })
        })
        .collect();
    let triangles: usize = placed.iter().map(|p| meshes[p.mesh].parts[p.part].1 as usize / 3).sum();
    let sur = placed.iter().filter(|p| p.surroundings).count();
    let report = format!(
        "visual: {} placements → {} instanced parts ({} surroundings), {} meshes, {} materials, {} textures ({} BC, {} failed, {} MB), {:.2}M triangles; scene {:.2?}, textures {:.2?}, {} diagnostics",
        scene.instances.len(),
        placed.len(),
        sur,
        meshes.len(),
        cache.materials.len(),
        plain.len(),
        textures.iter().flatten().filter(|t| t.format.is_compressed()).count(),
        plain.iter().filter(|&&texture| textures[texture].is_none()).count(),
        textures.iter().flatten().flat_map(|texture| &texture.mips).map(Vec::len).sum::<usize>() >> 20,
        triangles as f32 / 1e6,
        t_scene,
        t_tex,
        scene.diagnostics.len()
    );
    let (cam1, mood) = (crate::camera::Cam1::default(), None);
    let characters = crate::bib::pictures(&mut cache).unwrap_or_else(|error| {
        gearbox_platform::log!("characters on cars: {error:#}");
        HashMap::new()
    });
    VisualWorld {
        meshes,
        materials,
        textures,
        placed,
        initial,
        cars,
        cam1,
        mood,
        lamps: Vec::new(),
        sights: Vec::new(),
        effects: EffectsData::default(),
        open_sky: OpenSky::default(),
        lightmap: None,
        light_places: HashMap::new(),
        driver: None,
        is_night: false,
        characters,
        report,
    }
}

/// The opacity by which the shader knows the glass of the stadium's roofs.
const MILKY_GLASS: f32 = 2.0;

/// The opacity by which the shader knows the field of the stadium.
pub(crate) const STADIUM_GRASS: f32 = 2.0;

/// The field of the stadium stays dark at night in the game, though the lightmap has bright lamps on it.
fn is_stadium_grass(material: &str) -> bool {
    matches!(file_name(material).as_str(), "grass.material.gbx" | "grassfence.material.gbx")
}

/// The opacity by which the shader knows ice. Player-made ice has a negative number of repeats instead.
const ICE: f32 = 3.0;

/// Only the game's ice has a picture that lies under its surface.
fn is_ice(material: &tv::Material) -> bool {
    let path = material.link.as_deref().unwrap_or(&material.name);
    file_name(path) == "customice.material.gbx"
        || material.textures.iter().any(|b| b.sampler == "SubsurfaceBaseColor")
}

/// The picture that cuts the blades of the stadium's grass out of its color.
fn blades(material: &tv::Material) -> Option<&tv::TextureBinding> {
    material.textures.iter().find(|b| b.sampler == "FenceA")
}

/// The mark of the digits' segments. No gear has it, so only [`speed_display`] lights them.
const DIGIT_LAMP: i8 = 7;

/// The gear from which a lamp of a car is on. UV channel 1 has a row of tiles for these lamps,
/// and the next row is for the digits of the speed.
fn gear_lamp([u, v]: [f32; 2]) -> Option<i8> {
    if (2.0..3.0).contains(&v) && (0.0..24.0).contains(&u) {
        return Some(DIGIT_LAMP);
    }
    let is_lamp = v > 1.0 && v < 2.0 && u > 0.0 && u < 5.0;
    is_lamp.then_some(u as i8 + 1)
}

/// The triangles of each segment of the speed's three digits, with the colors they light up in.
pub type SpeedDisplay = [Vec<([Vec3; 3], [u8; 4])>; 24];

// Each digit on the rear display occupies eight tiles in UV channel 1.
// Keep the actual curved surfaces so the digits follow the body on every car.
fn speed_display(cv: &tv::CarVisual, cache: &VisualCache) -> SpeedDisplay {
    let mut segments: SpeedDisplay = std::array::from_fn(|_| Vec::new());
    // Every skin lights them in its own color.
    let worn = cv.instances.iter().flat_map(|part| part.material_overrides.values());
    let lamps = worn.map(|&material| &cache.materials[material]).find_map(|m| car_map(m, "Details_I"));
    let lamps = lamps.and_then(|lamps| cache.textures[lamps].rgba8().ok());
    let color = |corners: [[f32; 2]; 3]| {
        let Some(lamps) = &lamps else { return [255; 4] };
        let middle = |axis: usize| corners.iter().map(|uv| uv[axis]).sum::<f32>() / 3.0;
        let pixel = |share: f32, size: u32| ((share.rem_euclid(1.0) * size as f32) as u32).min(size - 1);
        let at = [pixel(middle(0), lamps.width()), pixel(1.0 - middle(1), lamps.height())];
        let [red, green, blue, _] = lamps.get_pixel(at[0], at[1]).0;
        [red, green, blue, 255]
    };
    for inst in &cv.instances {
        let mesh = &cache.meshes[inst.mesh_id];
        let Some(uv) = mesh.uvs.get(1).filter(|uv| uv.len() == mesh.positions.len()) else { continue };
        for sm in &mesh.submeshes {
            if !cache.materials[sm.material].name.ends_with("Decal_Details") {
                continue;
            }
            let transform = mat4(&inst.transform);
            let first = sm.first_index as usize;
            for tri in mesh.indices[first..first + sm.index_count as usize].as_chunks::<3>().0 {
                let [u, v] = uv[tri[0] as usize];
                if (2.0..3.0).contains(&v) && (0.0..24.0).contains(&u) {
                    let corners = tri.map(|i| {
                        let p = Vec3::from(mesh.positions[i as usize]);
                        transform.transform_point3(p) - Vec3::Z * 0.002
                    });
                    let color = color(tri.map(|i| mesh.uvs[0].get(i as usize).copied().unwrap_or_default()));
                    segments[u as usize].push((corners, color));
                }
            }
        }
    }
    segments
}

/// The height of the waves on water.
fn waves(m: &tv::Material) -> Option<&tv::TextureBinding> {
    let is_water = file_name(&m.name).starts_with("water.mat");
    m.textures.iter().find(|b| is_water && b.role == tv::TextureRole::Normal)
}

pub fn albedo<'a>(m: &'a tv::Material, textures: &[tv::Texture]) -> Option<&'a tv::TextureBinding> {
    let mask = |b: &tv::TextureBinding| {
        b.sampler.to_ascii_lowercase().contains("huemask")
            || textures[b.texture].name.to_ascii_lowercase().contains("huemask")
    };
    let mut it = m.textures.iter().filter(|b| b.role == tv::TextureRole::Albedo);
    it.clone().find(|b| !mask(b)).or_else(|| it.next())
}

/// How often the picture of a custom material repeats in a metre. Items have no layout for it.
fn custom_repeats(material: &tv::Material) -> Option<f32> {
    let path = material.link.as_deref().unwrap_or(&material.name).to_ascii_lowercase();
    let picture = material.textures.iter().find(|b| b.sampler == "PxzBaseColor")?;
    picture.laid.map(|laid| laid.repeats).filter(|_| path.contains("material_blockcustom"))
}

fn has_alpha(t: &tv::Texture) -> bool {
    use image_dds::ImageFormat as I;
    match &t.data {
        TextureData::Dds { format, .. } => !matches!(
            format,
            I::BC1RgbaUnorm
                | I::BC1RgbaUnormSrgb
                | I::BC4RUnorm
                | I::BC4RSnorm
                | I::BC5RgUnorm
                | I::BC5RgSnorm
                | I::BC6hRgbUfloat
                | I::BC6hRgbSfloat
        ),
        TextureData::Encoded { .. } => true,
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_ascii_lowercase()
}

pub fn classify(m: &tv::Material, textures: &[tv::Texture]) -> MatKind {
    let lname = m.name.to_ascii_lowercase();
    let base = file_name(&m.name);
    let albedo = albedo(m, textures);
    let albedo_file = albedo.map(|b| file_name(&textures[b.texture].name)).unwrap_or_default();
    let emissive = m.textures.iter().find(|b| b.role == tv::TextureRole::Emissive);
    let opacity = m.textures.iter().any(|b| b.sampler.eq_ignore_ascii_case("TOpacity"));
    if base.ends_with("_skin") && base.starts_with("_skindmg") {
        MatKind::Paint
    } else if lname.contains("invisible") {
        MatKind::Skip
    } else if lname.contains("triggerfx")
        || (albedo.is_none()
            && emissive.is_some_and(|e| file_name(&textures[e.texture].name).contains("triggerfx")))
    {
        MatKind::Holo
    } else if base.starts_with("decal") || albedo_file.starts_with("decal") {
        match albedo {
            Some(a) if opacity || has_alpha(&textures[a.texture]) => MatKind::Decal,
            _ => MatKind::Skip,
        }
    } else if base.starts_with("water.mat") && waves(m).is_some() {
        MatKind::Water
    } else if base.starts_with("water.mat")
        || lname.contains("glass")
        || m.textures.iter().any(|b| b.sampler == "Transmittance")
    {
        MatKind::Glass
    } else if LitSource::is_lit(m) {
        MatKind::Screen
    } else if albedo.is_none() && emissive.is_some() {
        MatKind::Glow
    } else if albedo.is_some_and(|a| a.sampler.ends_with("Op"))
        || (lname.contains("#tree-material") && albedo.is_some_and(|a| has_alpha(&textures[a.texture])))
    {
        MatKind::Cutout
    } else if custom_repeats(m).is_some() {
        MatKind::Custom
    } else {
        MatKind::Opaque
    }
}

fn holo_rgb(key: &str) -> [f32; 3] {
    let k = key.to_ascii_lowercase();
    if k.contains("checkpoint") {
        [0.40, 0.62, 0.92]
    } else if k.contains("finish") {
        [0.92, 0.42, 0.46]
    } else if k.contains("start") || k.contains("multilap") {
        [0.42, 0.82, 0.58]
    } else if k.contains("turbo") || k.contains("boost") {
        [0.92, 0.68, 0.38]
    } else if k.contains("reset") {
        [0.36, 0.80, 0.74]
    } else {
        [0.66, 0.58, 0.92]
    }
}

/// Give every ground material a texture array, shared where the layers are the same.
fn add_ground(
    cache: &VisualCache,
    bc: bool,
    materials: &mut [MaterialData],
    textures: &mut Vec<Option<TexData>>,
) {
    let mut arrays: HashMap<Vec<usize>, usize> = HashMap::new();
    for (material, data) in cache.materials.iter().zip(materials) {
        let overlaid = overlaid_layers(material, &cache.textures);
        let laid = laid_layers(material);
        let (kind, layers) = match (&material.terrain, overlaid) {
            (None, None) => match laid.map(|(_, layers)| layers.to_vec()).or_else(|| region_layers(material))
            {
                Some(layers) => (MatKind::Projected, layers),
                None => continue,
            },
            (None, Some(layers)) => (MatKind::Overlaid, layers),
            (Some(terrain), _) if terrain.layers.is_none() => (MatKind::Terrain, terrain.textures.clone()),
            (Some(terrain), _) => {
                let tv::TerrainLayers { side, top, broad } = terrain.layers.unwrap_or_default();
                let layers = [Some(side), Some(top), broad.checked_sub(1)];
                let texture = |layer: u8| terrain.textures[layer as usize];
                (MatKind::Projected, layers.into_iter().flatten().map(texture).collect())
            }
        };
        let array = *arrays.entry(layers).or_insert_with_key(|layers| {
            let sources: Vec<&tv::Texture> = layers.iter().map(|&i| &cache.textures[i]).collect();
            textures.push(
                ground_array(&sources, bc)
                    .inspect_err(|e| gearbox_platform::log!("Ground texture: {e:#}"))
                    .ok(),
            );
            textures.len() - 1
        });
        if textures[array].is_some() {
            data.kind = kind;
            data.texture = Some(array);
            if let Some((repeats, _)) = laid {
                data.base[3] = repeats * GROUND_TILE;
            }
            (data.rough, data.bumps, data.pattern) = (None, None, None);
        }
    }
}

/// The metres that a picture of the ground covers, where its material does not say.
const GROUND_TILE: f32 = 32.0;

/// How often the pictures of the bottom of a lake or a sea repeat over a metre of the world, then the one
/// for its sides and the one for its top.
fn laid_layers(material: &tv::Material) -> Option<(f32, [usize; 2])> {
    if material.name.to_ascii_lowercase().contains("material_blockcustom") {
        return None;
    }
    let find = |sampler: &str| material.textures.iter().find(|b| b.sampler == sampler);
    let (side, top) = (find("PxzBaseColor")?, find("PyBaseColor")?);
    Some((top.laid?.repeats, [side.texture, top.texture]))
}

/// The side, top and wide pictures of a slope's ground, then the one that lies over them.
fn overlaid_layers(material: &tv::Material, textures: &[tv::Texture]) -> Option<Vec<usize>> {
    let find = |sampler: &str| material.textures.iter().find(|b| b.sampler == sampler).map(|b| b.texture);
    let over = find("TBaseColor").filter(|&over| has_alpha(&textures[over]))?;
    if let Some(ground) = region_layers(material) {
        return Some(ground.into_iter().chain([over]).collect());
    }
    let top = find("PyBaseColor")?;
    let side = find("PxzBaseColor").unwrap_or(top);
    Some([Some(side), Some(top), find("PyX2"), Some(over)].into_iter().flatten().collect())
}

/// The side, top and wide pictures of a block in a region that shows the region's own ground, such as
/// penalty grass. Its material leaves open how the pictures lie, and may have one for all sides.
fn region_layers(material: &tv::Material) -> Option<Vec<usize>> {
    let find = |sampler: &str| material.textures.iter().find(|b| b.sampler == sampler);
    let side = find("PxzBaseColor").filter(|b| b.laid.is_none())?;
    let top = find("PyBaseColor").unwrap_or(side);
    Some(
        [Some(side.texture), Some(top.texture), find("PyX2").map(|b| b.texture)]
            .into_iter()
            .flatten()
            .collect(),
    )
}

/// Stack ground textures without their largest level, which no view needs.
fn ground_array(sources: &[&tv::Texture], bc: bool) -> Result<TexData> {
    const PLAIN_SIZE: u32 = 1024;
    let mut layers = thread::scope(|scope| {
        let layers: Vec<_> = sources.iter().map(|source| scope.spawn(move || tex_data(source, bc))).collect();
        layers
            .into_iter()
            .map(|layer| layer.join().expect("ground texture thread"))
            .collect::<Result<Vec<_>>>()
    })?;
    // The wide layers can be smaller than the others.
    let largest = sources.iter().map(|source| source.full_width).max().context("no ground layers")? / 2;
    for layer in layers.iter_mut().filter(|layer| layer.format.is_compressed()) {
        while layer.width > largest && layer.mips.len() > 1 {
            layer.mips.remove(0);
            (layer.width, layer.height) = (layer.width / 2, layer.height / 2);
        }
    }
    let first = &layers[0];
    let shape = (first.width, first.height, first.format, first.mips.len());
    let same = layers.iter().all(|l| (l.width, l.height, l.format, l.mips.len()) == shape);
    if !same || !first.format.is_compressed() {
        layers = sources
            .iter()
            .map(|source| {
                let filter = image::imageops::FilterType::Triangle;
                Ok(rgba_mips(image::imageops::resize(&source.rgba8()?, PLAIN_SIZE, PLAIN_SIZE, filter)))
            })
            .collect::<Result<_>>()?;
    }
    let (width, height, format) = (layers[0].width, layers[0].height, layers[0].format);
    let count = layers.len() as u32;
    Ok(TexData {
        width,
        height,
        format,
        layers: count,
        mips: layers.into_iter().flat_map(|l| l.mips).collect(),
    })
}

/// A ground vertex: its color weighs three layers, whose numbers fill the UV.
fn terrain_vertex(mut vertex: Vertex, color: Option<[f32; 4]>, layers: [tv::TerrainLayers; 3]) -> Vertex {
    let [red, green] = color.map_or([255, 0], |[red, green, ..]| [red, green].map(|c| (c * 255.0) as u8));
    vertex.color = [red, green, 255u8.saturating_sub(red).saturating_sub(green), 255];
    let pack =
        |[a, b, c]: [u8; 3], bits: u32| u32::from(a) + (u32::from(b) << bits) + (u32::from(c) << (2 * bits));
    let top = pack(layers.map(|l| l.top), 5) + (pack(layers.map(|l| l.broad), 3) << 15);
    vertex.uv = [pack(layers.map(|l| l.side), 5) as f32, top as f32];
    vertex
}

pub(crate) fn mesh_data(m: &tv::Mesh) -> MeshData {
    let uv = m.uvs.first();
    let colors = m.colors.first();
    let vertices = m
        .positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let n = m.normals.get(i).copied().map(Vec3::from).unwrap_or(Vec3::ZERO);
            let t = uv.and_then(|u| u.get(i)).copied().map_or([0.0; 2], |[u, v]| [u, 1.0 - v]);
            let gear_lamp = m.uvs.get(1).and_then(|uv| uv.get(i)).and_then(|&uv| gear_lamp(uv));
            let vertex = if n == Vec3::ZERO {
                Vertex { pos: *p, normal: crate::mesh::FLAT, color: [255; 4], uv: t, light: [0; 2] }
            } else {
                Vertex::smooth(Vec3::from(*p), n, [255; 4], t)
            };
            let vertex = gear_lamp.map_or(vertex, |gear| vertex.with_gear_lamp(gear));
            let vertex = m.light_uvs.get(i).map_or(vertex, |&uv| vertex.with_light_at(uv));
            match m.terrain_layers.get(i) {
                Some(&layers) => terrain_vertex(vertex, colors.and_then(|c| c.get(i)).copied(), layers),
                None => vertex,
            }
        })
        .collect();
    let parts = m.submeshes.iter().map(|s| (s.first_index, s.index_count, s.material)).collect();
    MeshData { vertices, indices: m.indices.clone(), parts }
}

/// The levels of a texture, ready to upload. Without `bc`, compressed textures are unpacked.
pub fn tex_data(t: &tv::Texture, bc: bool) -> Result<TexData> {
    if bc
        && let TextureData::Dds { format, mipmaps, layers: 1, depth: 1, blocks } = &t.data
        && let Some(f) = bc_format(*format)
    {
        let (bw, bh) = f.block_dimensions();
        let bytes = f.block_copy_size(None).context("block size")?;
        let mut mips = Vec::new();
        let mut off = 0usize;
        for level in 0..*mipmaps {
            let (w, h) = ((t.width >> level).max(1), (t.height >> level).max(1));
            let len = (w.div_ceil(bw) * h.div_ceil(bh) * bytes) as usize;
            if off + len > blocks.len() {
                break;
            }
            mips.push(blocks[off..off + len].to_vec());
            off += len;
        }
        let mut keep = 0;
        for level in 0..mips.len() as u32 {
            let (w, h) = ((t.width >> level).max(1), (t.height >> level).max(1));
            if level > 0 && (w % bw != 0 || h % bh != 0) {
                break;
            }
            keep += 1;
        }
        mips.truncate(keep.max(1));
        if t.width.is_multiple_of(bw) && t.height.is_multiple_of(bh) {
            return Ok(TexData { width: t.width, height: t.height, format: f, layers: 0, mips });
        }
    }
    Ok(rgba_mips(t.rgba8()?))
}

pub fn rgba_mips(img: image::RgbaImage) -> TexData {
    let (w, h) = img.dimensions();
    let mut mips = vec![img.clone().into_raw()];
    let mut cur = img;
    while cur.width() > 1 || cur.height() > 1 {
        let (nw, nh) = ((cur.width() / 2).max(1), (cur.height() / 2).max(1));
        cur = image::imageops::resize(&cur, nw, nh, image::imageops::FilterType::Triangle);
        mips.push(cur.as_raw().clone());
    }
    TexData { width: w, height: h, format: wgpu::TextureFormat::Rgba8UnormSrgb, layers: 0, mips }
}

/// Tinted like the packs' `Glass_T`, which lets 40 % of the light through.
const CAR_GLASS: [f32; 4] = [0.02, 0.025, 0.03, 0.6];

/// One of the textures only cars have.
fn car_map(material: &tv::Material, sampler: &str) -> Option<usize> {
    material.textures.iter().find(|b| b.sampler == sampler).map(|b| b.texture)
}

/// Linear shares, stored for a texture that is read as a color.
pub(crate) fn as_color(share: u8) -> u8 {
    ((f32::from(share) / 255.0).powf(1.0 / 2.2) * 255.0).round() as u8
}

/// Make the textures and put them in their places, a few at a time to save memory.
fn bake_all(bakes: HashMap<Bake, usize>, source: &[tv::Texture], textures: &mut [Option<TexData>], bc: bool) {
    const WORKERS: usize = 8;
    let waiting = Mutex::new(bakes.into_iter());
    let next = || waiting.lock().unwrap().next();
    let work = || {
        std::iter::from_fn(next).map(|(bake, place)| (place, bake.run(source, bc).ok())).collect::<Vec<_>>()
    };
    thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS).map(|_| scope.spawn(work)).collect();
        for (place, texture) in workers.into_iter().filter_map(|worker| worker.join().ok()).flatten() {
            textures[place] = texture;
        }
    });
}

/// A texture to put together from others, by their numbers. The other numbers are the bits of
/// their values, so that equal ones can be found.
#[derive(PartialEq, Eq, Hash)]
enum Bake {
    /// A picture as it is.
    Plain(usize),
    /// A map of plain numbers, such as how rough a surface is.
    Numbers(usize),
    /// The same, in its full size.
    Pattern(usize),
    /// A picture and what shows how opaque it is.
    Opacity([usize; 2]),
    /// The shade of a surface and how rough all of it is.
    Shade(usize, u8),
    /// The gray of an unpainted car, as the shade of its paint.
    Primer(usize, u8),
    /// The details of a car and the shade in their corners.
    Details(usize, Option<usize>),
    Lamps(usize),
    Lit(LitSource, [u32; 4]),
    Recolor {
        texture: usize,
        mask: usize,
        paint: [u32; 3],
    },
}

/// The textures of a lit material, by their numbers.
#[derive(Clone, PartialEq, Eq, Hash)]
struct LitSource {
    pictures: Vec<usize>,
    shape: Option<usize>,
    surface: Option<usize>,
}

impl LitSource {
    fn is_picture(sampler: &str) -> bool {
        sampler.starts_with("MulInside") && !sampler.contains("Foreground")
    }

    /// Whether a surface has a light of its own. The strips on the track's borders are off by day.
    fn is_lit(material: &tv::Material) -> bool {
        let has = |sampler: &str| material.textures.iter().any(|b| b.sampler == sampler);
        let surface = has("BaseColor") || has("BaseColorOp");
        let light =
            has("SelfIllum") || has("SI") || material.textures.iter().any(|b| Self::is_picture(&b.sampler));
        surface && light && !has("SI_HueMask")
    }

    fn new(material: &tv::Material, textures: &[tv::Texture]) -> Self {
        let is_cells = |texture: &usize| is_light_cells(&textures[*texture]);
        let find = |wanted: &dyn Fn(&str) -> bool| {
            material.textures.iter().filter(|b| wanted(&b.sampler)).map(|b| b.texture).collect::<Vec<_>>()
        };
        let one = |sampler: &str| find(&|name| name == sampler).first().copied();
        Self {
            pictures: find(&|name| name == "SelfIllum" || Self::is_picture(name)),
            shape: one("SI").filter(|texture| !is_cells(texture)),
            surface: one("BaseColorOp").or_else(|| one("BaseColor")).filter(|texture| !is_cells(texture)),
        }
    }
}

/// The game repeats these small cells all over a screen, too fine to see from the track.
fn is_light_cells(texture: &tv::Texture) -> bool {
    file_name(&texture.name).starts_with("lightcells")
}

/// How bright the game develops the white of a lit picture, whatever the light around it. `cell_light`
/// remembers the average light of the cells of screens.
fn screen_light(
    material: &tv::Material,
    textures: &[tv::Texture],
    cell_light: &mut HashMap<usize, f32>,
) -> f32 {
    /// Fitted to the game.
    const SHOWN: f32 = 0.65;
    const WITHOUT_SCALE: f32 = 1.75;
    let Some(scale) = material.light_scale else { return WITHOUT_SCALE };
    let cells = material.textures.iter().find(|b| b.sampler == "SI" && is_light_cells(&textures[b.texture]));
    let share = cells.map_or(1.0, |cells| {
        *cell_light.entry(cells.texture).or_insert_with(|| average_light(&textures[cells.texture]))
    });
    SHOWN * scale * share
}

fn average_light(texture: &tv::Texture) -> f32 {
    let Ok(picture) = texture.rgba8() else { return 1.0 };
    let light = |pixel: &image::Rgba<u8>| (f32::from(pixel.0[1]) / 255.0).powf(2.2);
    let few = picture.pixels().step_by(7);
    few.clone().map(light).sum::<f32>() / few.count() as f32
}

/// The texture that shows in green what the map's author can color.
fn color_mask(material: &tv::Material, textures: &[tv::Texture]) -> Option<usize> {
    let is_mask = |texture: &usize| file_name(&textures[*texture].name).contains("_d_huemask.");
    material.textures.iter().map(|b| b.texture).find(is_mask)
}

impl Bake {
    fn run(self, textures: &[tv::Texture], bc: bool) -> Result<TexData> {
        match self {
            Self::Plain(picture) => tex_data(&textures[picture], bc),
            Self::Numbers(map) => numbers_texture(&textures[map], bc),
            Self::Pattern(map) => {
                let data = tex_data(&textures[map], bc)?;
                Ok(TexData { format: data.format.remove_srgb_suffix(), ..data })
            }
            Self::Opacity([albedo, opacity]) => combine_opacity(&textures[albedo], &textures[opacity]),
            Self::Shade(shade, rough) => shade_texture(&textures[shade], rough, 1.0),
            Self::Primer(gray, rough) => {
                shade_texture(&textures[gray], rough, 255.0 / brightness(&textures[gray])?)
            }
            Self::Details(albedo, shade) => {
                details_texture(&textures[albedo], shade.map(|shade| &textures[shade]))
            }
            Self::Lamps(lamps) => lamps_texture(&textures[lamps]),
            Self::Lit(LitSource { pictures, shape, surface }, crop) => Lit {
                pictures: pictures.iter().map(|&picture| &textures[picture]).collect(),
                shape: shape.map(|shape| &textures[shape]),
                surface: surface.map(|surface| &textures[surface]),
            }
            .texture(crop.map(f32::from_bits)),
            Self::Recolor { texture, mask, paint } => {
                panels::recolored(&textures[texture], &textures[mask], paint.map(f32::from_bits))
            }
        }
    }
}

/// The lamps of a car, whose alpha tells their kind. See [`crate::car_lights`].
fn lamps_texture(lamps: &tv::Texture) -> Result<TexData> {
    const WIDTH: u32 = 1024;
    let mut picture = lamps.rgba8()?;
    if picture.width() > WIDTH {
        let height = picture.height() * WIDTH / picture.width();
        picture = image::imageops::resize(&picture, WIDTH, height, image::imageops::FilterType::Triangle);
    }
    Ok(rgba_mips(picture))
}

/// How rough most of a surface is. The unused parts of the map are black, but a map that is all black
/// means a smooth one. As in the game nothing is perfectly smooth, and 0 stands for no coat at all.
fn roughness(map: &tv::Texture) -> Option<u8> {
    const SMOOTHEST: u64 = 3;
    let picture = map.rgba8().ok()?;
    let used = picture.pixels().step_by(7).map(|pixel| u64::from(pixel.0[0])).filter(|&rough| rough > 8);
    let (sum, count) = used.fold((0, 0), |(sum, count), rough| (sum + rough, count + 1));
    Some(sum.checked_div(count).unwrap_or(SMOOTHEST) as u8)
}

/// A map of plain numbers, without the levels that are too fine to notice.
pub(crate) fn numbers_texture(map: &tv::Texture, bc: bool) -> Result<TexData> {
    const SIZE: u32 = 1024;
    let mut data = tex_data(map, bc)?;
    // These are plain numbers, not colors.
    data.format = data.format.remove_srgb_suffix();
    while data.width.max(data.height) > SIZE && data.mips.len() > 1 {
        data.mips.remove(0);
        (data.width, data.height) = ((data.width / 2).max(1), (data.height / 2).max(1));
    }
    if is_metal(map) || data.format.is_compressed() {
        return Ok(data);
    }
    // Unpacked maps of one channel repeat it in all of them.
    for pixel in data.mips.iter_mut().flat_map(|mip| mip.as_chunks_mut::<4>().0) {
        pixel[1] = 0;
    }
    Ok(data)
}

/// How bright the body of an unpainted car is: all but its brightest tenth is darker.
fn brightness(picture: &tv::Texture) -> Result<f32> {
    let mut grays: Vec<u8> = picture.rgba8()?.pixels().map(|pixel| pixel.0[0]).collect();
    let place = grays.len() * 9 / 10;
    let (_, gray, _) = grays.select_nth_unstable(place);
    Ok(f32::from((*gray).max(1)))
}

/// The shade in the corners of the bodywork, in gray, with `rough` as the alpha.
fn shade_texture(shade: &tv::Texture, rough: u8, gain: f32) -> Result<TexData> {
    let mut picture = shade.rgba8()?;
    for pixel in picture.pixels_mut() {
        let gray = as_color((f32::from(pixel.0[0]) * gain).min(255.0) as u8);
        pixel.0 = [gray, gray, gray, rough];
    }
    Ok(rgba_mips(picture))
}

/// Whether a map also says how metallic a surface is. With one channel it only says how rough.
pub(crate) fn is_metal(map: &tv::Texture) -> bool {
    !matches!(&map.data, TextureData::Dds { format: image_dds::ImageFormat::BC4RUnorm, .. })
}

/// The colors of a car's details, with the shade in their corners as the alpha.
pub(crate) fn details_texture(albedo: &tv::Texture, shade: Option<&tv::Texture>) -> Result<TexData> {
    let mut picture = albedo.rgba8()?;
    let shade = shade.map(tv::Texture::rgba8).transpose()?;
    let (width, height) = picture.dimensions();
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        pixel.0[3] = shade.as_ref().map_or(255, |shade| {
            shade.get_pixel(x * shade.width() / width, y * shade.height() / height).0[0]
        });
    }
    Ok(rgba_mips(picture))
}

fn combine_opacity(albedo: &tv::Texture, opacity: &tv::Texture) -> Result<TexData> {
    let mut a = albedo.rgba8()?;
    let mut o = opacity.rgba8()?;
    if o.dimensions() != a.dimensions() {
        o = image::imageops::resize(&o, a.width(), a.height(), image::imageops::FilterType::Triangle);
    }
    for (p, q) in a.pixels_mut().zip(o.pixels()) {
        p.0[3] = q.0[0];
    }
    Ok(rgba_mips(a))
}

fn bc_format(f: image_dds::ImageFormat) -> Option<wgpu::TextureFormat> {
    use image_dds::ImageFormat as I;
    use wgpu::TextureFormat as W;
    Some(match f {
        I::BC1RgbaUnorm => W::Bc1RgbaUnormSrgb,
        I::BC1RgbaUnormSrgb => W::Bc1RgbaUnormSrgb,
        I::BC2RgbaUnorm => W::Bc2RgbaUnormSrgb,
        I::BC2RgbaUnormSrgb => W::Bc2RgbaUnormSrgb,
        I::BC3RgbaUnorm => W::Bc3RgbaUnormSrgb,
        I::BC3RgbaUnormSrgb => W::Bc3RgbaUnormSrgb,
        I::BC4RUnorm => W::Bc4RUnorm,
        I::BC4RSnorm => W::Bc4RSnorm,
        I::BC5RgUnorm => W::Bc5RgUnorm,
        I::BC5RgSnorm => W::Bc5RgSnorm,
        I::BC6hRgbUfloat => W::Bc6hRgbUfloat,
        I::BC6hRgbSfloat => W::Bc6hRgbFloat,
        I::BC7RgbaUnorm => W::Bc7RgbaUnormSrgb,
        I::BC7RgbaUnormSrgb => W::Bc7RgbaUnormSrgb,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_fallback(m: &tv::Material, kind: MatKind, textures: &[tv::Texture]) -> bool {
        matches!(kind, MatKind::Opaque | MatKind::Cutout)
            && albedo(m, textures).is_none()
            && m.base_color.is_none()
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn digits_light_up_in_the_color_of_the_skin() {
        let packs = gearbox_packs::install::Game::locate(None).unwrap().open().unwrap();
        let mut cache = VisualCache::new(packs);
        for car in Car::ALL {
            let visual = cache.car(car).unwrap();
            let display = speed_display(&visual, &cache);
            let brightest = display.iter().flatten().map(|(_, color)| color[0]).max().unwrap();
            // White is what digits without a color get.
            assert!((100..255).contains(&brightest), "{car:?}: {brightest}");
        }
    }

    #[test]
    #[ignore = "requires GBX_TEST_DATA with the 179381 No Grip Dirt map and local game packs"]
    fn gates_have_no_opaque_placeholders() {
        let data = std::env::var_os("GBX_TEST_DATA").expect("GBX_TEST_DATA");
        let game = gearbox_packs::install::Game::locate(None).unwrap();
        let map = Path::new(&data).join("tmx/effects/179381_No_Grip_Dirt.Map.Gbx");
        let set = game.open().unwrap();
        let assets =
            gearbox_packs::assets::Assets::from_catalog(gearbox_packs::catalog::cached(&set).unwrap());
        let parsed = gearbox_gbx::Map::parse(&std::fs::read(&map).unwrap()).unwrap();
        let mut cache = VisualCache::new(set);
        let scene = tv::visual_scene(&parsed, &assets, &mut cache).unwrap();
        let mut holo = 0;
        for inst in scene.instances.iter().filter(|i| i.name.starts_with("Gate")) {
            for sm in &cache.meshes[inst.mesh_id].submeshes {
                let m = &cache.materials
                    [inst.material_overrides.get(&sm.material).copied().unwrap_or(sm.material)];
                let kind = classify(m, &cache.textures);
                assert!(
                    !is_fallback(m, kind, &cache.textures),
                    "{} draws {} as an opaque placeholder",
                    inst.name,
                    m.name
                );
                if m.name.contains("RaceTriggerFXCheckpoint") {
                    assert_eq!(kind, MatKind::Holo, "{}", m.name);
                    holo += 1;
                }
            }
        }
        assert!(holo > 0, "no checkpoint hologram on the map");
    }
}
