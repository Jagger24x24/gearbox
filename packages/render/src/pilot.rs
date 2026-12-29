//! The driver: next to the car in the menus, posed again for every picture, and seated in a race.

use std::sync::Arc;

use anyhow::{Context, Result};
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::{Build, JointPose, Pilot, PilotPart, Stance};
use glam::{Mat4, Quat, Vec3};

use crate::mesh::{Instance, MeshId, Pass, TextureId, Vertex};
use crate::renderer::Renderer;
use crate::visual::{
    TexData, as_color, details_texture, is_metal, mat4, mesh_data, numbers_texture, rgba_mips,
};

const FRAMES_PER_SECOND: f32 = 30.0;

/// The joints and shares that move a vertex.
type Pull = ([usize; 4], [f32; 4]);

struct PartData {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    pulls: Vec<Pull>,
    texture: TexData,
    /// How rough it is, and its bumps.
    maps: [TexData; 2],
    pass: Pass,
}

/// What the driver looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct DriverLook {
    pub build: Build,
    /// The Olympic code of the country on the suit.
    pub country: Option<&'static str>,
    pub light: [f32; 3],
}

impl DriverLook {
    /// `compressed` is whether the graphics card reads pictures as the packs have them.
    pub fn load(&self, packs: PackSet, stance: Stance, compressed: bool) -> Result<PilotData> {
        PilotData::new(Pilot::load(packs, self.build, self.country, stance)?, self.light, compressed)
    }
}

/// Everything a driver needs, ready to upload.
pub struct PilotData {
    parts: Vec<PartData>,
    parents: Vec<Option<usize>>,
    /// Each bone at rest, in the space of its parent.
    rest: Vec<Mat4>,
    /// From the model's space to that of each bone at rest.
    to_bone: Vec<Mat4>,
    animated: Vec<usize>,
    frames: Vec<Vec<JointPose>>,
}

impl PilotData {
    /// `light` is the color of the driver's lights.
    pub fn new(pilot: Pilot, light: [f32; 3], compressed: bool) -> Result<Self> {
        let parents: Vec<_> = pilot.skeleton.iter().map(|bone| usize::try_from(bone.parent).ok()).collect();
        let places: Vec<Mat4> = pilot.skeleton.iter().map(|bone| mat4(&bone.bind_transform)).collect();
        let to_bone: Vec<Mat4> = places.iter().map(Mat4::inverse).collect();
        let rest = parents
            .iter()
            .zip(&places)
            .map(|(parent, &place)| parent.map_or(place, |parent| to_bone[parent] * place))
            .collect();
        let bone = |name: &String| pilot.skeleton.iter().position(|bone| bone.name == *name);
        let part = |part: &PilotPart| {
            let bones: Vec<usize> = part.mesh.skin_bones.iter().map(|name| bone(name).unwrap_or(0)).collect();
            let pull = |(joints, &[first, second, third]): (&[u8; 4], &[f32; 3])| {
                let joint = |&joint: &u8| bones.get(usize::from(joint)).copied().context("driver joint");
                let [a, b, c, d] = joints.each_ref().map(joint);
                Ok(([a?, b?, c?, d?], [first, second, third, 1.0 - first - second - third]))
            };
            let data = mesh_data(&part.mesh);
            let (texture, pass) = if is_metal(&part.surface) {
                (details_texture(&part.color, Some(&part.shade))?, Pass::Metal)
            } else {
                (rgba_mips(suit_texture(part, light)?), Pass::Suit)
            };
            Ok(PartData {
                vertices: data.vertices,
                indices: data.indices,
                pulls: part
                    .mesh
                    .joint_indices
                    .iter()
                    .zip(&part.mesh.blend_weights)
                    .map(pull)
                    .collect::<Result<_>>()?,
                texture,
                maps: [
                    numbers_texture(&part.surface, compressed)?,
                    numbers_texture(&part.bumps, compressed)?,
                ],
                pass,
            })
        };
        let parts = pilot.parts.iter().map(part).collect::<Result<_>>()?;
        Ok(Self { parts, parents, rest, to_bone, animated: pilot.animated, frames: pilot.frames })
    }

    /// How each bone moves the vertices around it at a time of the endless animation.
    fn bones(&self, seconds: f32) -> Vec<Mat4> {
        let time = (seconds * FRAMES_PER_SECOND).rem_euclid(self.frames.len() as f32);
        let (first, share) = (time as usize % self.frames.len(), time.fract());
        let next = (first + 1) % self.frames.len();
        let mut local = self.rest.clone();
        for ((&bone, from), to) in self.animated.iter().zip(&self.frames[first]).zip(&self.frames[next]) {
            let rotation = Quat::from_array(from.rotation).slerp(Quat::from_array(to.rotation), share);
            let position = Vec3::from(from.position).lerp(to.position.into(), share);
            local[bone] = Mat4::from_rotation_translation(rotation, position);
        }
        // A parent may come after its child in the file.
        let place = |bone: usize| {
            let mut place = local[bone];
            let mut above = self.parents[bone];
            while let Some(parent) = above {
                place = local[parent] * place;
                above = self.parents[parent];
            }
            place
        };
        (0..local.len()).map(|bone| place(bone) * self.to_bone[bone]).collect()
    }
}

impl PartData {
    fn posed(&self, bones: &[Mat4]) -> Vec<Vertex> {
        self.vertices.iter().zip(&self.pulls).map(|(vertex, pull)| posed(vertex, pull, bones)).collect()
    }

    fn add_mesh(&self, renderer: &mut Renderer, vertices: &[Vertex]) -> MeshId {
        renderer.add_mesh_parts(vertices, &self.indices, &[(0, self.indices.len() as u32)])[0]
    }

    fn add_texture(&self, renderer: &mut Renderer) -> TextureId {
        let mut add = |picture: &TexData| {
            let mips: Vec<&[u8]> = picture.mips.iter().map(Vec::as_slice).collect();
            renderer.add_texture_layers(
                picture.format,
                [picture.width, picture.height],
                picture.layers,
                &mips,
            )
        };
        let (color, maps) = (add(&self.texture), self.maps.each_ref().map(|map| Some(add(map))));
        renderer.add_surface(color, maps, None)
    }

    fn instance(&self, mesh: MeshId, texture: TextureId, transform: Mat4) -> Instance {
        Instance { mesh, texture, transform, tint: [1.0; 4], pass: self.pass }
    }
}

/// The driver as one unmoving model for each frame of the animation.
pub(crate) fn add_poses(renderer: &mut Renderer, data: &PilotData) -> Vec<Vec<Instance>> {
    let textures: Vec<_> = data.parts.iter().map(|part| part.add_texture(renderer)).collect();
    (0..data.frames.len())
        .map(|frame| {
            let bones = data.bones(frame as f32 / FRAMES_PER_SECOND);
            let model = |(part, &texture): (&PartData, &TextureId)| {
                let mesh = part.add_mesh(renderer, &part.posed(&bones));
                part.instance(mesh, texture, Mat4::IDENTITY)
            };
            data.parts.iter().zip(&textures).map(model).collect()
        })
        .collect()
}

fn posed(vertex: &Vertex, (joints, shares): &Pull, bones: &[Mat4]) -> Vertex {
    let bone = joints.iter().zip(shares).fold(Mat4::ZERO, |sum, (&joint, &share)| sum + bones[joint] * share);
    let [x, y, z, _] = vertex.normal.map(f32::from);
    let position = bone.transform_point3(vertex.pos.into());
    Vertex::smooth(position, bone.transform_vector3(Vec3::new(x, y, z)), vertex.color, vertex.uv)
}

/// The colors of a suit in their shade, with an alpha where it glows.
fn suit_texture(part: &PilotPart, light: [f32; 3]) -> Result<image::RgbaImage> {
    let (mut picture, shade, glow) = (part.color.rgba8()?, part.shade.rgba8()?, part.glow.rgba8()?);
    let (width, height) = picture.dimensions();
    let at = |map: &image::RgbaImage, x: u32, y: u32| {
        map.get_pixel(x * map.width() / width, y * map.height() / height).0
    };
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let dark = f32::from(as_color(at(&shade, x, y)[0])) / 255.0;
        let glow = at(&glow, x, y)[1];
        let share = f32::from(glow) / 255.0;
        for (channel, light) in pixel.0.iter_mut().zip(light) {
            let color = f32::from(*channel) * dark;
            *channel = (color + (light * 255.0 - color) * share) as u8;
        }
        pixel.0[3] = glow;
    }
    Ok(picture)
}

#[derive(Clone, Copy)]
struct PartGpu {
    mesh: MeshId,
    texture: TextureId,
}

pub struct PilotGpu {
    data: Arc<PilotData>,
    parts: Vec<PartGpu>,
}

impl PilotGpu {
    pub fn upload(renderer: &mut Renderer, data: PilotData) -> Self {
        let upload = |part: &PartData| PartGpu {
            mesh: part.add_mesh(renderer, &part.vertices),
            texture: part.add_texture(renderer),
        };
        let parts = data.parts.iter().map(upload).collect();
        Self { data: Arc::new(data), parts }
    }

    /// Someone in the same suit, who moves on their own.
    pub fn another(&self, renderer: &mut Renderer) -> Self {
        let copy = |(part, gpu): (&PartData, &PartGpu)| PartGpu {
            mesh: part.add_mesh(renderer, &part.vertices),
            ..*gpu
        };
        let parts = self.data.parts.iter().zip(&self.parts).map(copy).collect();
        Self { data: self.data.clone(), parts }
    }

    /// Pose the driver and queue the parts.
    pub fn draw(&self, renderer: &Renderer, instances: &mut Vec<Instance>, place: Mat4, seconds: f32) {
        let bones = self.data.bones(seconds);
        for (part, gpu) in self.data.parts.iter().zip(&self.parts) {
            renderer.replace_vertices(gpu.mesh, &part.posed(&bones));
            instances.push(part.instance(gpu.mesh, gpu.texture, place));
        }
    }
}
