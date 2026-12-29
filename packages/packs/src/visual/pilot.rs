//! The driver, next to the car in the game's menus and in its seat during a race: the mesh, its skin and its animation.

use anyhow::{Context, Result, ensure};
use gearbox_gbx::reader::Reader;

use super::decode::cursor;
use super::{Bone, IDENTITY, Mesh, Texture, VisualCache};
use crate::packs::PackSet;

const FOLDER: &str = "Skins/Models/CharacterPilot";
/// How the driver sits in the stadium car, then in the others. Both hold still.
const SEATED: [&str; 2] = ["Pilot01_CarSport_Next", "Pilot12_Snow"];

const SKELETON: u32 = 0x090b_a000;
const CLIP_DATA: u32 = 0x0913_2000;
const CLIP_JOINTS: u32 = 0x0913_3000;

/// The two bodies of the driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    A,
    B,
}

impl Build {
    fn folder(self) -> &'static str {
        match self {
            Self::A => "Male",
            Self::B => "Female",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stance {
    /// As in the menus, always moving a little.
    Standing,
    /// One frame for the stadium car and one for the others.
    Seated,
}

/// Where a joint is in the space of its parent.
#[derive(Clone, Copy, Debug)]
pub struct JointPose {
    /// A quaternion, with its real part last.
    pub rotation: [f32; 4],
    pub position: [f32; 3],
}

/// Part of the driver, in one material.
pub struct PilotPart {
    pub mesh: Mesh,
    pub color: Texture,
    /// How rough and how metallic it is.
    pub surface: Texture,
    pub shade: Texture,
    /// How far its bumps lean.
    pub bumps: Texture,
    /// Where it glows in the color of the driver's lights, in green.
    pub glow: Texture,
}

pub struct Pilot {
    pub parts: Vec<PilotPart>,
    pub skeleton: Vec<Bone>,
    /// The bones the animation moves.
    pub animated: Vec<usize>,
    /// For each moment, the pose of every animated bone.
    pub frames: Vec<Vec<JointPose>>,
}

impl Pilot {
    /// A driver in the suit of a country, by its Olympic code, or in the plain one.
    pub fn load(packs: PackSet, build: Build, country: Option<&str>, stance: Stance) -> Result<Self> {
        let folder = format!("{FOLDER}/Stadium/{}", build.folder());
        let animation = packs.read_path(&format!("{folder}/Player.Anim.Gbx"))?;
        let skeleton = read_skeleton(&animation)?;
        let animated = read_animated(&animation, skeleton.len())?;
        let clip = |name: &str| read_clip(&animation, name, animated.len());
        let frames = match stance {
            Stance::Standing => clip("Podium_ArmsCrossed")?,
            Stance::Seated => {
                let clips = [clip(SEATED[0])?, clip(SEATED[1])?];
                clips.into_iter().filter_map(|frames| frames.into_iter().next()).collect()
            }
        };
        let parts = read_parts(&mut VisualCache::new(packs), &folder, country)?;
        Ok(Self { parts, skeleton, animated, frames })
    }
}

/// Start reading behind the version of the first chunk with this number.
fn chunk_reader(file: &[u8], from: usize, chunk: u32, version: u32) -> Result<Reader<'_>> {
    let header = [chunk.to_le_bytes(), version.to_le_bytes()].concat();
    let start = find(&file[from..], &header).with_context(|| format!("driver chunk {chunk:#x}"))?;
    cursor(file, from + start + header.len())
}

fn find(file: &[u8], wanted: &[u8]) -> Option<usize> {
    file.windows(wanted.len()).position(|bytes| bytes == wanted)
}

fn read_skeleton(file: &[u8]) -> Result<Vec<Bone>> {
    let mut reader = chunk_reader(file, 0, SKELETON, 20)?;
    reader.u32()?;
    let count = reader.u16()?;
    (0..count)
        .map(|_| {
            let name = crate::crystal::id(&mut reader)?.1.context("driver bone name")?;
            let parent = reader.i16()?;
            let mut bind_transform = IDENTITY;
            for value in &mut bind_transform {
                *value = reader.f32()?;
            }
            Ok(Bone { name, parent, bind_transform })
        })
        .collect()
}

/// The bones that all clips of the body move, in the order of their poses.
fn read_animated(file: &[u8], bones: usize) -> Result<Vec<usize>> {
    let mut reader = chunk_reader(file, 0, CLIP_JOINTS, 4)?;
    reader.u32()?;
    let count = reader.len()?;
    reader.skip(count * 4)?;
    (0..count)
        .map(|_| {
            // The names count from one, and the first is the skeleton's own.
            let number = (reader.u32()? & 0x3fff_ffff) as usize;
            number.checked_sub(2).filter(|&bone| bone < bones).context("driver joint number")
        })
        .collect()
}

fn read_clip(file: &[u8], clip: &str, joints: usize) -> Result<Vec<Vec<JointPose>>> {
    const POSE_BYTES: usize = 28;
    let name = [&(clip.len() as u32).to_le_bytes(), clip.as_bytes()].concat();
    let start = find(file, &name).context("driver clip")?;
    let mut reader = chunk_reader(file, start, CLIP_DATA, 8)?;
    reader.skip(8)?;
    let frames = reader.len()?;
    reader.skip(12)?;
    ensure!(reader.len()? == frames * joints * POSE_BYTES, "driver clip size");
    let mut pose = || {
        // The file has the real part first.
        let real = reader.f32()?;
        let [x, y, z] = reader.vec3()?;
        let rotation = [x, y, z, real];
        Ok(JointPose { rotation, position: reader.vec3()? })
    };
    (0..frames).map(|_| (0..joints).map(|_| pose()).collect()).collect()
}

fn read_parts(cache: &mut VisualCache, folder: &str, country: Option<&str>) -> Result<Vec<PilotPart>> {
    let parts = cache.file_parts(&format!("{folder}/Player.Mesh.gbx"), 0, 0)?;
    parts.iter().map(|part| read_part(cache, cache.meshes[part.mesh].clone(), folder, country)).collect()
}

fn read_part(cache: &VisualCache, mesh: Mesh, body: &str, country: Option<&str>) -> Result<PilotPart> {
    let material = mesh.submeshes.first().context("driver material")?.material;
    let name = cache.materials[material].name.rsplit('_').next().unwrap_or_default().to_owned();
    let texture = |suffix: &str| {
        // Countries have their own colors, and both bodies their own creases.
        let country = country.map(|code| format!("{FOLDER}/Stadium_{code}/{name}_{suffix}.dds"));
        let own = [country, Some(format!("{body}/{name}_{suffix}.dds"))];
        let path = own
            .into_iter()
            .flatten()
            .find(|path| cache.packs.find(path).is_some())
            .unwrap_or_else(|| format!("{FOLDER}/Stadium/Common/{name}_{suffix}.dds"));
        Texture::decode(&path, cache.packs.read_path(&path)?)
    };
    let (color, surface, shade, glow) = (texture("B")?, texture("R")?, texture("AO")?, texture("E")?);
    let bumps = texture("N")?;
    Ok(PilotPart { mesh, color, surface, shade, bumps, glow })
}
