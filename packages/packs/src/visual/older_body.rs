//! The bodies of the cars from the older games: each is an archive of a model and its pictures,
//! in one of two formats. Both name the car's parts the same way.

use super::car::{CarVisual, WheelPivot, main_joint, subset};
use super::*;
use crate::assets::Car;
use crate::nodes::NodeSpan;
use crate::prefab::Ctx;
use anyhow::{Context, ensure};
use gearbox_platform::fs;

const TREE: u32 = 0x0904_f000;
const TREE_NAME: u32 = 0x0904_f00d;
const TREE_PLACE: u32 = 0x0904_f01a;
const HAS_PLACE: u32 = 4;
const VISUAL: u32 = 0x0901_e000;
const NAME_VERSION: u32 = 3;

/// The models an archive can have, the finest first.
const MODELS: [&str; 4] =
    ["MainBodyVeryHigh.Solid.Gbx", "MainBodyHigh.Solid.Gbx", "MainBody.Solid.Gbx", "MainBody.Mesh.gbx"];

/// What a part of the car is painted with.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Paint {
    Skin,
    /// The rims are in the picture of the skin, but stay as they are when the car is painted.
    Rims,
    Details,
    Glass,
    Wheels,
    Pilot,
}

impl Paint {
    const ALL: [Self; 6] = [Self::Skin, Self::Rims, Self::Details, Self::Glass, Self::Wheels, Self::Pilot];

    fn name(self) -> &'static str {
        match self {
            // The renderer knows varnished paint by this name.
            Self::Skin => "_SkinDmg_Skin",
            Self::Rims => "_Rims",
            Self::Details => "_Details",
            Self::Glass => "_Glass",
            Self::Wheels => "_Wheels",
            Self::Pilot => "_Pilot",
        }
    }

    /// The picture of each role, by the names it goes by in the archives.
    fn pictures(self) -> &'static [(&'static str, TextureRole, &'static [&'static str])] {
        use TextureRole::{Albedo, Emissive, Normal, Other, Specular};
        match self {
            Self::Skin | Self::Rims => &[("Skin_B", Albedo, &["SkinDiffuse", "Diffuse"])],
            Self::Details => &[
                ("Details_B", Albedo, &["Details_B", "DetailsDiffuse", "Details"]),
                ("Details_N", Normal, &["Details_N"]),
                ("Details_R", Specular, &["Details_R"]),
                ("Details_I", Emissive, &["Details_I", "DetailsIllum"]),
                ("Details_AO", Other, &["Details_AO"]),
            ],
            Self::Glass => &[],
            Self::Wheels => &[
                ("Wheels_B", Albedo, &["Wheels_B", "WheelsDiffuse", "Wheels", "DetailsDiffuse"]),
                ("Wheels_N", Normal, &["Wheels_N"]),
                ("Wheels_R", Specular, &["Wheels_R"]),
                ("Wheels_AO", Other, &["Wheels_AO"]),
            ],
            Self::Pilot => &[("Pilot_B", Albedo, &["Pilot", "Diffuse"])],
        }
    }
}

/// A piece of the model, around the point it turns about.
struct Piece {
    bone: String,
    paint: Paint,
    place: Transform,
    mesh: Mesh,
}

pub(super) fn load(cache: &mut VisualCache, car: Car) -> Result<CarVisual> {
    let begin = cache.diagnostics.len();
    let folder = format!("Skins/Models/{}", car.name());
    let files = unpack(cache, car, &folder)?;
    let has = |name: &str| files.iter().any(|file| file.eq_ignore_ascii_case(name));
    let model = MODELS.into_iter().find(|name| has(name)).context("the car's archive has no body")?;
    let path = format!("{folder}/{model}");
    let pieces = if model.ends_with(".Mesh.gbx") { skinned(cache, &path)? } else { solid(cache, &path)? };
    let materials: BTreeMap<Paint, MaterialId> =
        Paint::ALL.into_iter().map(|paint| (paint, material(cache, &folder, paint, &files))).collect();
    let mut wheels = wheels(cache, car, &pieces)?;
    let mut instances = Vec::new();
    for mut piece in pieces {
        let id = instances.len();
        let wheel = wheels.iter_mut().find(|wheel| piece.bone.starts_with(corner(&wheel.name)));
        match (wheel, piece.bone.get(2..)) {
            (Some(wheel), Some("Wheel" | "Cardan")) => wheel.instances.push(id),
            (Some(wheel), Some("Hub" | "Guard")) => wheel.hubs.push(id),
            _ => {}
        }
        piece.mesh.submeshes = vec![Submesh {
            first_index: 0,
            index_count: piece.mesh.indices.len() as u32,
            material: materials[&piece.paint],
            lod_mask: 1,
        }];
        let mesh_id = cache.meshes.len();
        cache.meshes.push(piece.mesh);
        instances.push(Instance {
            name: format!("{}/{}", car.name(), piece.bone),
            mesh_id,
            transform: piece.place,
            material_overrides: BTreeMap::new(),
            dynamic: false,
            color: Default::default(),
            light: None,
            tint: None,
            patch: None,
        });
    }
    Ok(CarVisual {
        car: car.name().into(),
        instances,
        wheels,
        moving: Vec::new(),
        skeleton: Vec::new(),
        diagnostics: cache.diagnostics[begin..].to_vec(),
    })
}

/// Puts the files of the car's archive where the cache looks for them. Returns their names.
fn unpack(cache: &mut VisualCache, car: Car, folder: &str) -> Result<Vec<String>> {
    let archive = format!("Vehicles/Skins/{}.zip", car.name());
    let archive = cache.packs.loose_file(&archive).with_context(|| format!("{archive} is not installed"))?;
    let mut archive = zip::ZipArchive::new(fs::File::open(archive)?)?;
    let mut names = Vec::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let name = file.name()?.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".dds") && !MODELS.iter().any(|model| model.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        if bytes.starts_with(b"GBX") {
            bytes = crate::embedded::plain_gbx(&bytes)?;
        }
        cache.files.insert(norm(&format!("{folder}/{name}")), bytes);
        names.push(name);
    }
    Ok(names)
}

fn material(cache: &mut VisualCache, folder: &str, paint: Paint, files: &[String]) -> MaterialId {
    let mut material = Material { name: paint.name().into(), ..Default::default() };
    for &(sampler, role, names) in paint.pictures() {
        let known = |name: &&&str| files.iter().any(|file| file.eq_ignore_ascii_case(&format!("{name}.dds")));
        let Some(name) = names.iter().find(known) else { continue };
        let path = format!("{folder}/{name}.dds");
        match cache.texture(&path) {
            Ok(texture) => material.textures.push(TextureBinding {
                sampler: sampler.into(),
                role,
                texture,
                bitmap_usage: None,
                laid: None,
            }),
            Err(error) => cache.report("car-texture", &path, format!("{error:#}")),
        }
    }
    cache.intern_material(format!("{folder}#{}", paint.name()), material)
}

/// The wheels in the order of the physics, where the body has them.
fn wheels(cache: &VisualCache, car: Car, pieces: &[Piece]) -> Result<Vec<WheelPivot>> {
    let model = crate::car_model::load(&cache.packs, car.name())?;
    let skeleton = model.collision.skeleton.as_ref().context("car skeleton absent")?;
    let wheel = |wheel: &crate::car_model::Wheel| {
        let bone =
            skeleton.names.iter().position(|name| name == &wheel.name).context("wheel pivot absent")?;
        let physics_transform = skeleton.transforms[bone].map(f32::from_bits);
        let drawn = format!("{}Wheel", corner(&wheel.name));
        let place = pieces.iter().find(|piece| piece.bone == drawn).map(|piece| piece.place);
        Ok(WheelPivot {
            name: wheel.name.clone(),
            transform: place.unwrap_or(physics_transform),
            steering: wheel.steering != 0,
            driven: wheel.driven != 0,
            instances: Vec::new(),
            hubs: Vec::new(),
            reactor: None,
            physics_transform,
        })
    };
    model.wheels.iter().map(wheel).collect()
}

/// Which corner of the car a wheel is at, such as `FL`.
fn corner(wheel: &str) -> &str {
    wheel.get(..2).unwrap_or(wheel)
}

/// The pieces of a model that is a tree of named parts.
fn solid(cache: &mut VisualCache, path: &str) -> Result<Vec<Piece>> {
    let bytes = cache.read(path)?;
    let layout = crate::nodes::layout(&bytes)?;
    let ctx = Ctx { buf: &bytes, layout: &layout, path };
    let inside = |outer: &NodeSpan, inner: &NodeSpan| {
        outer.start < inner.start && inner.end.zip(outer.end).is_some_and(|(inner, outer)| inner < outer)
    };
    let trees: Vec<&NodeSpan> = layout.nodes.iter().filter(|node| node.class_id == TREE).collect();
    let parent = |node: &NodeSpan| trees.iter().rposition(|tree| inside(tree, node));
    let mut names = Vec::new();
    let mut places = vec![IDENTITY; trees.len()];
    let mut pieces = Vec::new();
    for (index, tree) in trees.iter().enumerate() {
        let end = tree.end.context("part without end")?;
        let nested = || layout.nodes.iter().filter(|node| inside(tree, node));
        let after = |class: Option<u32>| {
            let nodes = nested().filter(|node| class.is_none_or(|class| node.class_id == class));
            nodes.filter_map(|node| node.end).max().unwrap_or(tree.start)
        };
        let name = read_name(&bytes, chunk(&bytes, after(Some(TREE)), end, TREE_NAME)?, &mut names)?;
        let mut place = read_place(&bytes, chunk(&bytes, after(None), end, TREE_PLACE)?)?;
        if let Some(parent) = parent(tree) {
            place = joined(places[parent], place);
        }
        places[index] = place;
        let shape = nested().find(|node| node.class_id == VISUAL && parent(node) == Some(index));
        let (Some(shape), Some((paint, bone))) = (shape, name.as_deref().and_then(meaning)) else { continue };
        match super::decode::visual(&ctx, shape.start) {
            Ok(mesh) => pieces.push(Piece { bone: bone.into(), paint, place, mesh }),
            Err(error) => cache.report("car-part", path, format!("{bone}: {error:#}")),
        }
    }
    ensure!(!pieces.is_empty(), "no parts in {path}");
    Ok(pieces)
}

/// What a part's name says: the first letter is its paint, and the rest the bone it hangs on.
/// Parts without such a letter only mark where lights and smoke are.
fn meaning(name: &str) -> Option<(Paint, &str)> {
    let bone = name.get(1..).filter(|bone| bone.starts_with(|letter: char| letter.is_ascii_uppercase()))?;
    let paint = match name.as_bytes()[0] {
        b's' if bone.ends_with("Wheel") => Paint::Rims,
        b's' => Paint::Skin,
        b'd' => Paint::Details,
        b'g' => Paint::Glass,
        b'w' => Paint::Wheels,
        b'p' if bone.ends_with("Wheel") => Paint::Wheels,
        b'p' => Paint::Pilot,
        _ => return None,
    };
    Some((paint, bone))
}

fn chunk(bytes: &[u8], start: usize, end: usize, id: u32) -> Result<usize> {
    let place = bytes.get(start..end).and_then(|part| part.windows(4).position(|w| w == id.to_le_bytes()));
    Ok(start + place.with_context(|| format!("part without {id:#x}"))? + 4)
}

/// A name is written out once and later only by its number.
fn read_name(bytes: &[u8], at: usize, known: &mut Vec<String>) -> Result<Option<String>> {
    let mut reader = super::decode::cursor(bytes, at)?;
    let mut word = reader.u32()?;
    if word == NAME_VERSION {
        word = reader.u32()?;
    }
    if word == u32::MAX {
        return Ok(None);
    }
    let number = (word & 0x3fff_ffff) as usize;
    if number > 0 {
        return Ok(known.get(number - 1).cloned());
    }
    let length = reader.len()?;
    let name = String::from_utf8_lossy(reader.bytes(length)?).into_owned();
    known.push(name.clone());
    Ok(Some(name))
}

fn read_place(bytes: &[u8], at: usize) -> Result<Transform> {
    let mut reader = super::decode::cursor(bytes, at)?;
    let mut place = IDENTITY;
    if reader.u32()? & HAS_PLACE != 0 {
        for value in &mut place {
            *value = reader.f32()?;
        }
    }
    Ok(place)
}

fn joined(outer: Transform, inner: Transform) -> Transform {
    let mut out = IDENTITY;
    for row in 0..3 {
        for column in 0..3 {
            out[row * 3 + column] = (0..3).map(|k| outer[row * 3 + k] * inner[k * 3 + column]).sum();
        }
    }
    out[9..].copy_from_slice(&point(outer, [inner[9], inner[10], inner[11]]));
    out
}

/// The pieces of a model whose vertices name the bone they hang on.
fn skinned(cache: &mut VisualCache, path: &str) -> Result<Vec<Piece>> {
    let mut pieces = Vec::new();
    for part in cache.file_parts(path, 0, 0)? {
        let mesh = cache.meshes[part.mesh].clone();
        for submesh in &mesh.submeshes {
            let name = cache.materials[submesh.material].name.to_ascii_lowercase();
            let paint = match name.rsplit('_').next().unwrap_or_default() {
                _ if name.contains("glass") => Paint::Glass,
                "skin" => Paint::Skin,
                "wheels" => Paint::Wheels,
                _ => Paint::Details,
            };
            let first = submesh.first_index as usize;
            let indices = mesh.indices.get(first..first + submesh.index_count as usize).context("submesh")?;
            let mut bones = BTreeMap::<&str, Vec<u32>>::new();
            for triangle in indices.as_chunks::<3>().0 {
                let vertex = triangle[0] as usize;
                let is_rigged = vertex < mesh.joint_indices.len();
                let bone = is_rigged.then(|| mesh.skin_bones.get(main_joint(&mesh, vertex))).flatten();
                bones.entry(bone.map_or("Body", String::as_str)).or_default().extend_from_slice(triangle);
            }
            for (bone, indices) in bones {
                let is_rim = paint == Paint::Skin && bone.ends_with("Wheel");
                let paint = if is_rim { Paint::Rims } else { paint };
                let mesh = subset(&mesh, &indices, IDENTITY);
                pieces.push(Piece { bone: bone.into(), paint, place: IDENTITY, mesh });
            }
        }
    }
    ensure!(!pieces.is_empty(), "no parts in {path}");
    for corner in ["FL", "FR", "RL", "RR"] {
        turn_about_wheel(&mut pieces, corner);
    }
    Ok(pieces)
}

/// Lets all pieces at a corner of the car turn about the middle of its wheel.
fn turn_about_wheel(pieces: &mut [Piece], corner: &str) {
    let wheel = format!("{corner}Wheel");
    let of_wheel = pieces.iter().filter(|piece| piece.bone == wheel);
    let positions = of_wheel.flat_map(|piece| piece.mesh.positions.iter().copied());
    let Some([low, high]) = bounds(positions) else { return };
    let middle: [f32; 3] = std::array::from_fn(|axis| (low[axis] + high[axis]) / 2.0);
    for piece in pieces.iter_mut().filter(|piece| piece.bone.starts_with(corner)) {
        piece.place[9..].copy_from_slice(&middle);
        for position in &mut piece.mesh.positions {
            (0..3).for_each(|axis| position[axis] -= middle[axis]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_the_paint_and_the_bone() {
        let read = |name| meaning(name).map(|(paint, bone)| (paint.name(), bone.to_string()));
        assert_eq!(read("sHood"), Some(("_SkinDmg_Skin", "Hood".into())));
        assert_eq!(read("sFLWheel"), Some(("_Rims", "FLWheel".into())));
        assert_eq!(read("pRRWheel"), Some(("_Wheels", "RRWheel".into())));
        assert_eq!(read("pBody"), Some(("_Pilot", "Body".into())));
        assert_eq!(read("FakeShad"), None);
        assert_eq!(read("RRLight"), None);
    }

    #[test]
    fn names_are_written_once() {
        let mut file = vec![3, 0, 0, 0, 0, 0, 0, 0x40, 5, 0, 0, 0];
        file.extend(b"sBody");
        let again = file.len();
        file.extend(0x4000_0001_u32.to_le_bytes());
        let mut known = Vec::new();
        assert_eq!(read_name(&file, 0, &mut known).unwrap().as_deref(), Some("sBody"));
        assert_eq!(read_name(&file, again, &mut known).unwrap().as_deref(), Some("sBody"));
    }

    #[test]
    fn places_add_up() {
        let moved = |x: f32| {
            let mut place = IDENTITY;
            place[9] = x;
            place
        };
        assert_eq!(joined(moved(1.0), moved(2.0)), moved(3.0));
    }
}
