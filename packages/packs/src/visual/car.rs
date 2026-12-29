use super::*;
use crate::assets::Car;
use anyhow::Context;
use gearbox_platform::fs;
use serde::Serialize;
#[derive(Clone, Debug, Serialize)]
pub struct WheelPivot {
    pub name: String,
    pub transform: Transform,
    pub steering: bool,
    pub driven: bool,
    pub instances: Vec<usize>,
    /// Steer and travel with the wheel, without spinning with the tire.
    pub hubs: Vec<usize>,
    pub reactor: Option<Reactor>,
    pub physics_transform: Transform,
}
/// The disc in a wheel's rim. It hangs on the hub, so it never spins with the
/// tire, and leans up or down while a reactor boost is on.
#[derive(Clone, Debug, Serialize)]
pub struct Reactor {
    pub transform: Transform,
    pub instances: Vec<usize>,
}
/// A part of a car's body that moves with one of its bones.
#[derive(Clone, Debug, Serialize)]
pub struct MovingPart {
    /// Its place in [`CarVisual::skeleton`].
    pub bone: usize,
    pub instances: Vec<usize>,
}
/// The part of a car that a triangle moves with.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rig {
    Wheel(usize),
    Hub(usize),
    Reactor(usize),
    /// A bone of the body.
    Body(usize),
}
#[derive(Clone, Debug, Serialize)]
pub struct Bone {
    pub name: String,
    pub bind_transform: Transform,
    pub parent: i16,
}
#[derive(Clone, Debug, Serialize)]
pub struct CarVisual {
    pub car: String,
    pub instances: Vec<Instance>,
    pub wheels: Vec<WheelPivot>,
    pub moving: Vec<MovingPart>,
    pub skeleton: Vec<Bone>,
    pub diagnostics: Vec<Diagnostic>,
}
/// Where the files of a player's skin appear, next to the folders of the game's own.
const PLAYER_FOLDER: &str = "Player";
/// The files of a skin that a player chose, by their paths next to those of the packs.
#[derive(Debug, Default)]
pub struct CarSkin(HashMap<String, Vec<u8>>);
impl CarSkin {
    pub fn read(archive: &std::path::Path) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(fs::File::open(archive)?)?;
        let mut files = HashMap::new();
        for index in 0..archive.len() {
            let mut file = archive.by_index(index)?;
            if !file.is_file() {
                continue;
            }
            let path = file.name()?.replace('\\', "/").to_ascii_lowercase();
            let name = match path.rsplit('/').next().unwrap_or_default() {
                // What older skins call them.
                "skindiffuse.dds" => "skin_b.dds",
                "detailsdiffuse.dds" => "details_b.dds",
                name => name,
            };
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut file, &mut bytes)?;
            if bytes.starts_with(b"GBX") {
                bytes = crate::embedded::plain_gbx(&bytes)?;
            }
            files.insert(norm(&format!("Skins/Models/CarSport/{PLAYER_FOLDER}/{name}")), bytes);
        }
        Ok(Self(files))
    }
    /// The small picture in a skin's archive.
    pub fn icon(archive: &std::path::Path) -> Result<super::Texture> {
        let mut archive = zip::ZipArchive::new(fs::File::open(archive)?)?;
        let is_icon = |name: &String| {
            let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
            name.to_ascii_lowercase().starts_with("icon.")
        };
        let name = crate::packs::zip_names(&archive).find(is_icon).context("the skin has no icon")?;
        super::Texture::decode(&name, crate::packs::zip_file(&mut archive, &name)?)
    }
    /// The skin that the packs have for a country, by the code it goes by at the Olympics.
    pub fn of_country(packs: &crate::packs::PackSet, code: &str) -> Result<Self> {
        let file = |name: &str| {
            let picture = packs.read_path(&format!("Skins/Models/CarSport/Stadium_{code}/{name}"))?;
            Ok((norm(&format!("Skins/Models/CarSport/{PLAYER_FOLDER}/{name}")), picture))
        };
        ["Skin_B.dds", "Skin_R.dds"].into_iter().map(file).collect::<Result<_>>().map(Self)
    }
    pub(super) fn file(&self, key: &str) -> Option<&[u8]> {
        self.0.get(key).map(Vec::as_slice)
    }
}
pub(super) fn load(cache: &mut VisualCache, car: Car) -> Result<CarVisual> {
    if car.is_classic() {
        return super::older_body::load(cache, car);
    }
    let begin = cache.diagnostics.len();
    let model = crate::car_model::load(&cache.packs, car.name())?;
    let skel = model.collision.skeleton.as_ref().context("car skeleton absent")?;
    let mut wheels: Vec<WheelPivot> = model
        .wheels
        .iter()
        .map(|w| {
            let i = skel.names.iter().position(|n| n == &w.name).context("wheel pivot absent")?;
            Ok(WheelPivot {
                name: w.name.clone(),
                transform: skel.transforms[i].map(f32::from_bits),
                steering: w.steering != 0,
                driven: w.driven != 0,
                instances: Vec::new(),
                hubs: Vec::new(),
                reactor: None,
                physics_transform: skel.transforms[i].map(f32::from_bits),
            })
        })
        .collect::<Result<_>>()?;
    let folder = match car {
        Car::Sport => "Stadium/Standard",
        Car::Snow => "Snow",
        Car::Rally => "Rally",
        Car::Desert => "Desert",
        _ => anyhow::bail!("{} is not a car of this game", car.name()),
    };
    let mesh = |folder: &str| format!("Skins/Models/CarSport/{folder}/MainBody.Mesh.gbx");
    let own_mesh = Some(mesh(PLAYER_FOLDER)).filter(|path| car == Car::Sport && cache.is_worn(path));
    let own_parts = own_mesh.and_then(|path| {
        let parts = cache.file_parts(&path, 0, 0);
        parts.map_err(|error| cache.report("car-skin", &path, format!("{error:#}"))).ok()
    });
    let has_own_body = own_parts.is_some();
    let parts = match own_parts {
        Some(parts) => parts,
        None => cache.file_parts(&mesh(folder), 0, 0)?,
    };
    let texture_folder = if car == Car::Sport { "Stadium/Common" } else { folder };
    let skeleton_path = format!("Skins/Models/CarSport/{texture_folder}/MainBody.Skel.Gbx");
    let bytes = cache.read(&skeleton_path)?;
    let layout = crate::nodes::layout(&bytes)?;
    let mut reader = super::decode::cursor(&bytes, layout.head.body_start)?;
    anyhow::ensure!(reader.u32()? == 0x090ba000 && reader.u32()? == 20, "visual skeleton archive");
    reader.id()?;
    let mut skeleton = Vec::new();
    for _ in 0..reader.u16()? {
        let name = reader.id()?.context("visual bone name absent")?;
        let parent = reader.i16()?;
        let mut bind_transform = IDENTITY;
        for value in &mut bind_transform {
            *value = reader.f32()?;
        }
        skeleton.push(Bone { name, parent, bind_transform });
    }
    for wheel in &mut wheels {
        let prefix = wheel.name.strip_suffix("Surf").unwrap_or(&wheel.name);
        let visual_name = format!("{prefix}Wheel");
        let reactor_name = format!("{prefix}Reactor");
        wheel.transform = skeleton
            .iter()
            .find(|b| b.name == visual_name)
            .with_context(|| format!("visual wheel joint {visual_name} absent"))?
            .bind_transform;
        wheel.reactor = skeleton
            .iter()
            .find(|bone| bone.name == reactor_name)
            .map(|bone| Reactor { transform: bone.bind_transform, instances: Vec::new() });
    }
    if has_own_body {
        let meshes: Vec<&Mesh> = parts.iter().map(|part| &cache.meshes[part.mesh]).collect();
        wheels.iter_mut().for_each(|wheel| centre_on_body(wheel, &meshes));
    }
    let mut overrides = BTreeMap::new();
    for part in &parts {
        for s in cache.meshes[part.mesh].submeshes.clone() {
            let name = cache.materials[s.material].name.clone();
            let group = match name.rsplit('_').next().unwrap_or("").to_ascii_lowercase().as_str() {
                "skin" => "Skin",
                "details" => "Details",
                "wheels" => "Wheels",
                "glass" => "Glass",
                _ => continue,
            };
            let mut material = cache.materials[s.material].clone();
            for (suffix, role) in [
                ("B", TextureRole::Albedo),
                ("N", TextureRole::Normal),
                ("R", TextureRole::Specular),
                ("I", TextureRole::Emissive),
                ("AO", TextureRole::Other),
            ] {
                let file = format!("{group}_{suffix}.dds");
                let own = (car == Car::Sport).then_some(PLAYER_FOLDER);
                let folders = if suffix == "AO" && has_own_body {
                    // The default car's shade does not fit another body.
                    [own, None, None]
                } else {
                    [own, default_skin(car), Some(texture_folder)]
                };
                let Some(path) = folders
                    .into_iter()
                    .flatten()
                    .map(|folder| format!("Skins/Models/CarSport/{folder}/{file}"))
                    .find(|path| cache.is_worn(path) || cache.packs.find(path).is_some())
                else {
                    continue;
                };
                match cache.texture(&path) {
                    Ok(texture) => material.textures.push(TextureBinding {
                        sampler: format!("{group}_{suffix}"),
                        role,
                        texture,
                        bitmap_usage: None,
                        laid: None,
                    }),
                    Err(e) => cache.report("car-texture", &path, format!("{e:#}")),
                }
            }
            if let std::collections::btree_map::Entry::Vacant(e) = overrides.entry(s.material) {
                let id = cache.materials.len();
                cache.materials.push(material);
                e.insert(id);
            }
        }
    }
    let mut instances = Vec::new();
    let mut moving_parts = Vec::<MovingPart>::new();
    for part in parts {
        let mesh = cache.meshes[part.mesh].clone();
        // Resolve the bone table once per mesh, outside the triangle loop.
        let joints: Vec<_> = mesh
            .skin_bones
            .iter()
            .map(|name| {
                let wheel =
                    |prefix: &str| wheels.iter().position(|w| w.name.strip_suffix("Surf") == Some(prefix));
                let rigs: [(&str, fn(usize) -> Rig); 5] = [
                    ("Wheel", Rig::Wheel),
                    // The drive shaft's end turns with the wheel.
                    ("CardanA", Rig::Wheel),
                    ("Hub", Rig::Hub),
                    ("Guard", Rig::Hub),
                    ("Reactor", Rig::Reactor),
                ];
                let on_wheel =
                    rigs.into_iter().find_map(|(part, rig)| wheel(name.strip_suffix(part)?).map(rig));
                let on_body = || {
                    let bone = skeleton.iter().position(|bone| &bone.name == name)?;
                    moves_on_body(name).then_some(Rig::Body(bone))
                };
                on_wheel.or_else(on_body)
            })
            .collect();
        let mut moving = BTreeMap::<Rig, Vec<u32>>::new();
        let mut body = Vec::new();
        for tri in mesh.indices.as_chunks::<3>().0 {
            let rig = if mesh.joint_indices.len() == mesh.positions.len() {
                let rig = |index: u32| joints.get(main_joint(&mesh, index as usize)).copied().flatten();
                rig(tri[0]).filter(|&first| tri.iter().all(|&index| rig(index) == Some(first)))
            } else {
                None
            };
            if let Some(rig) = rig {
                moving.entry(rig).or_default().extend_from_slice(tri);
            } else {
                body.extend_from_slice(tri);
            }
        }
        if !body.is_empty() {
            let id = if moving.is_empty() {
                part.mesh
            } else {
                let id = cache.meshes.len();
                cache.meshes.push(subset(&mesh, &body, IDENTITY));
                id
            };
            instances.push(Instance {
                name: format!("{}/body/{}", car.name(), mesh.name),
                mesh_id: id,
                transform: transform(chain(&part.chain)),
                material_overrides: overrides.clone(),
                dynamic: false,
                color: Default::default(),
                light: None,
                tint: None,
                patch: None,
            });
        }
        for (rig, indices) in moving {
            let index = match rig {
                Rig::Wheel(index) | Rig::Hub(index) | Rig::Reactor(index) => index,
                Rig::Body(bone) => {
                    let id = cache.meshes.len();
                    cache.meshes.push(subset(&mesh, &indices, IDENTITY));
                    moving_parts.push(MovingPart { bone, instances: vec![instances.len()] });
                    instances.push(Instance {
                        name: format!("{}/{}", car.name(), skeleton[bone].name),
                        mesh_id: id,
                        transform: transform(chain(&part.chain)),
                        material_overrides: overrides.clone(),
                        dynamic: false,
                        color: Default::default(),
                        light: None,
                        tint: None,
                        patch: None,
                    });
                    continue;
                }
            };
            let wheel = &mut wheels[index];
            let name = wheel.name.clone();
            let (pivot, owned) = match (rig, &mut wheel.reactor) {
                (Rig::Reactor(_), Some(reactor)) => (reactor.transform, &mut reactor.instances),
                (Rig::Wheel(_), _) => (wheel.transform, &mut wheel.instances),
                _ => (wheel.transform, &mut wheel.hubs),
            };
            let inv = inverse(pivot);
            let id = cache.meshes.len();
            cache.meshes.push(subset(&mesh, &indices, inv));
            owned.push(instances.len());
            instances.push(Instance {
                name: format!("{}/{name}", car.name()),
                mesh_id: id,
                transform: pivot,
                material_overrides: overrides.clone(),
                dynamic: false,
                color: Default::default(),
                light: None,
                tint: None,
                patch: None,
            });
        }
    }
    for wheel in &wheels {
        if wheel.instances.is_empty() {
            cache.report("car-wheel", car.name(), format!("no rigid triangles assigned to {}", wheel.name));
        }
    }
    Ok(CarVisual {
        car: car.name().into(),
        instances,
        wheels,
        moving: moving_parts,
        skeleton,
        diagnostics: cache.diagnostics[begin..].to_vec(),
    })
}
/// Move a wheel's pivot to the middle of the wheel that a body of its own has, which may be elsewhere than
/// on the default car. The bones in such files don't help, as converted cars keep those of another car.
fn centre_on_body(wheel: &mut WheelPivot, meshes: &[&Mesh]) {
    let bone = wheel.name.replace("Surf", "Wheel");
    let points = meshes.iter().flat_map(|mesh| {
        let is_on_wheel = |vertex: usize| mesh.skin_bones.get(main_joint(mesh, vertex)) == Some(&bone);
        let rigged = mesh.joint_indices.len().min(mesh.positions.len());
        (0..rigged).filter(move |&vertex| is_on_wheel(vertex)).map(|vertex| mesh.positions[vertex])
    });
    let Some([low, high]) = super::bounds(points) else { return };
    for axis in 0..3 {
        let moved = (low[axis] + high[axis]) / 2.0 - wheel.transform[9 + axis];
        wheel.transform[9 + axis] += moved;
        if let Some(reactor) = &mut wheel.reactor {
            reactor.transform[9 + axis] += moved;
        }
    }
}
/// Whether a bone moves in a race. The door only does in the game's menus.
fn moves_on_body(bone: &str) -> bool {
    const MOVING: [&str; 8] =
        ["Spoiler", "AirBrake", "Wing", "Headguard", "SteeringWheel", "Arm", "Susp", "Cardan"];
    !bone.starts_with("Door") && MOVING.iter().any(|part| bone.contains(part))
}
/// The bone that moves a vertex the most. Wheels are rigid even where a skin has weights.
pub(super) fn main_joint(mesh: &Mesh, vertex: usize) -> usize {
    let joints = mesh.joint_indices[vertex];
    let Some(&[first, second, third]) = mesh.blend_weights.get(vertex) else {
        return usize::from(joints[0]);
    };
    let weights = [first, second, third, 1.0 - first - second - third];
    let heaviest = (0..4).max_by(|&a, &b| weights[a].total_cmp(&weights[b])).unwrap_or(0);
    usize::from(joints[heaviest])
}

/// The skin the game's menus give a player who has not chosen one.
fn default_skin(car: Car) -> Option<&'static str> {
    (car == Car::Sport).then_some("Stadium_World")
}
fn inverse(t: Transform) -> Transform {
    let mut out = IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            out[i * 3 + j] = t[j * 3 + i];
        }
    }
    for i in 0..3 {
        out[9 + i] = -(out[i * 3] * t[9] + out[i * 3 + 1] * t[10] + out[i * 3 + 2] * t[11]);
    }
    out
}
pub(super) fn subset(source: &Mesh, indices: &[u32], t: Transform) -> Mesh {
    let mut mesh = Mesh {
        name: source.name.clone(),
        uvs: vec![Vec::new(); source.uvs.len()],
        colors: vec![Vec::new(); source.colors.len()],
        ..Default::default()
    };
    let mut remap = HashMap::new();
    let rotate =
        |v: [f32; 3]| std::array::from_fn(|i| t[i * 3] * v[0] + t[i * 3 + 1] * v[1] + t[i * 3 + 2] * v[2]);
    for &index in indices {
        let mapped = *remap.entry(index).or_insert_with(|| {
            let i = index as usize;
            let mapped = mesh.positions.len() as u32;
            mesh.positions.push(point(t, source.positions[i]));
            if source.normals.len() == source.positions.len() {
                mesh.normals.push(rotate(source.normals[i]));
            }
            if source.tangent_u.len() == source.positions.len() {
                mesh.tangent_u.push(rotate(source.tangent_u[i]));
            }
            if source.tangent_v.len() == source.positions.len() {
                mesh.tangent_v.push(rotate(source.tangent_v[i]));
            }
            for (out, uv) in mesh.uvs.iter_mut().zip(&source.uvs) {
                if uv.len() == source.positions.len() {
                    out.push(uv[i]);
                }
            }
            for (out, color) in mesh.colors.iter_mut().zip(&source.colors) {
                if color.len() == source.positions.len() {
                    out.push(color[i]);
                }
            }
            mapped
        });
        mesh.indices.push(mapped);
    }
    mesh.submeshes = source
        .submeshes
        .iter()
        .map(|s| Submesh {
            first_index: 0,
            index_count: indices.len() as u32,
            material: s.material,
            lod_mask: s.lod_mask,
        })
        .collect();
    mesh
}
