//! Light and mirrors that are traced through the scene, for graphics cards that can. See rays.wgsl.
//!
//! What rays hit is described by copies of all vertices and indices in two buffers, and by small copies of
//! the pictures, as a ray can end anywhere.

#![expect(clippy::mutable_key_type, reason = "buffers and views are compared by which one they are")]

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4};
use wgpu::util::DeviceExt;

use crate::corners::Eye;
use crate::mesh::{Pass, Vertex};
use crate::renderer::{COLOR, Gpu};

/// The picture until the film brings it to the screen, with light above white.
pub(crate) const BRIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SUN: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const SMALL_PICTURE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// How wide the small pictures are, and in how many sizes they come.
const SMALL_SIDE: u32 = 256;
const SMALL_SIZES: u32 = 7;
const VERTEX: u64 = size_of::<Vertex>() as u64;
/// The most things that can move.
const MOVING: usize = 4096;
/// How many triangles are sorted at once.
const TRIANGLES_AT_ONCE: u32 = 2_000_000;
/// The group in which the scene's shader reads what is here.
pub(crate) const GROUP: u32 = 1;
const BLURS: usize = 3;
/// One pixel in this many is traced, both ways. As in rays.wgsl.
const TRACED_EVERY: u32 = 2;
const GLOWS: usize = 6;

/// `Thing` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Thing {
    vertices: u32,
    indices: u32,
    picture: u32,
    kind: u32,
    tint: [f32; 4],
    light: [f32; 4],
}

/// How the color of a thing is found.
#[derive(Clone, Copy)]
#[repr(u32)]
enum Kind {
    Plain,
    Terrain,
    Ground,
    Screen,
    Custom,
    Shiny,
}

impl Kind {
    fn of(pass: Pass) -> Self {
        match pass {
            Pass::Terrain => Self::Terrain,
            Pass::Projected | Pass::Overlaid => Self::Ground,
            Pass::Screen | Pass::Suit => Self::Screen,
            Pass::Custom => Self::Custom,
            Pass::Paint | Pass::Recolored | Pass::Metal => Self::Shiny,
            _ => Self::Plain,
        }
    }
}

/// `Rays` in the shaders.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    corner: [f32; 4],
    across: [f32; 4],
    down: [f32; 4],
    number: [f32; 4],
    before: [[f32; 4]; 4],
    moved: [f32; 4],
}

/// Something that rays can hit.
pub(crate) struct Body<'a> {
    pub vertices: &'a Arc<wgpu::Buffer>,
    pub indices: &'a Arc<wgpu::Buffer>,
    pub first: u32,
    pub count: u32,
    pub picture: &'a wgpu::TextureView,
    pub pass: Pass,
    pub model: Mat4,
    pub tint: [f32; 4],
    pub light: [f32; 4],
}

/// The triangles of a mesh, sorted for rays.
struct Solid {
    blas: wgpu::Blas,
    vertices: u32,
    indices: u32,
}

/// A buffer that grows when more is added to it.
struct Arena {
    buffer: wgpu::Buffer,
    used: u64,
}

impl Arena {
    fn new(d: &wgpu::Device, size: u64) -> Self {
        let buffer = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rays"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self { buffer, used: 0 }
    }

    /// Make room for `more`. Whatever was bound to the old buffer has to be bound again then.
    fn reserve(&mut self, d: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, more: u64) -> Result<bool> {
        let wanted = self.used + more;
        if wanted <= self.buffer.size() {
            return Ok(false);
        }
        let most = d.limits().max_storage_buffer_binding_size.min(d.limits().max_buffer_size);
        ensure!(wanted <= most, "the map is too large");
        let old = std::mem::replace(self, Self::new(d, (wanted + wanted / 4).min(most) & !3));
        if old.used > 0 {
            encoder.copy_buffer_to_buffer(&old.buffer, 0, &self.buffer, 0, old.used);
        }
        self.used = old.used;
        Ok(true)
    }

    fn add(&mut self, encoder: &mut wgpu::CommandEncoder, more: &wgpu::Buffer) -> u64 {
        let at = self.used;
        encoder.copy_buffer_to_buffer(more, 0, &self.buffer, at, more.size());
        self.used += more.size();
        at
    }
}

/// The pictures of one size.
struct Targets {
    size: [u32; 2],
    /// What is traced, with noise.
    raw: [wgpu::TextureView; 2],
    /// What was gathered over the last pictures, for even and odd ones.
    gathered: [[wgpu::TextureView; 2]; 2],
    blurred: [[wgpu::TextureView; 2]; 2],
    gather_binds: [wgpu::BindGroup; 2],
    /// Those of the first blur come first, for even and odd pictures.
    blur_binds: [wgpu::BindGroup; BLURS + 1],
    bright: wgpu::TextureView,
    glows: [wgpu::TextureView; GLOWS],
    /// Read the bright picture and then every glow, on the way down to the smallest and back up.
    glow_binds: [Vec<wgpu::BindGroup>; 2],
    finish_bind: wgpu::BindGroup,
}

/// How to draw a whole picture from others.
struct Steps {
    copy: wgpu::RenderPipeline,
    gather: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    bright: wgpu::RenderPipeline,
    smaller: wgpu::RenderPipeline,
    larger: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
}

pub(crate) struct Rays {
    pub layout: wgpu::BindGroupLayout,
    steps: Steps,
    trace: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    strides: [wgpu::Buffer; BLURS],
    vertices: Arena,
    indices: Arena,
    /// Where the buffers of meshes are in the arenas.
    copied: HashMap<wgpu::Buffer, u32>,
    solids: HashMap<(wgpu::Buffer, u32), Solid>,
    small: wgpu::Texture,
    pictures: HashMap<wgpu::TextureView, u32>,
    pictures_used: u32,
    fixed: wgpu::Tlas,
    fixed_things: wgpu::Buffer,
    moving: wgpu::Tlas,
    moving_things: wgpu::Buffer,
    targets: Option<Targets>,
    /// What the scene reads, and what the trace does, which can't read its own result.
    bind: Option<[wgpu::BindGroup; 2]>,
    nothing: [wgpu::TextureView; 2],
    number: u32,
    before: Option<(Mat4, DVec3)>,
}

/// The steps for one picture.
pub(crate) struct RaysJob {
    trace: (wgpu::RenderPipeline, wgpu::BindGroup, [wgpu::TextureView; 2]),
    /// To bind to the scene.
    pub scene: wgpu::BindGroup,
    even_out: Vec<(wgpu::RenderPipeline, wgpu::BindGroup, [wgpu::TextureView; 2])>,
    /// What the scene is drawn to.
    pub bright: wgpu::TextureView,
    glow: Vec<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::TextureView, bool)>,
}

/// Needed to build the pipelines that read what is traced.
pub(crate) fn layout(d: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::BindingType::{AccelerationStructure, Buffer, Sampler, Texture};
    let buffer = |ty| Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
    let storage = buffer(wgpu::BufferBindingType::Storage { read_only: true });
    let picture = |filterable, view_dimension| Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension,
        multisampled: false,
    };
    let flat = wgpu::TextureViewDimension::D2;
    let scene = AccelerationStructure { vertex_return: false };
    let types = [
        scene,
        scene,
        storage,
        storage,
        storage,
        storage,
        picture(true, wgpu::TextureViewDimension::D2Array),
        picture(false, flat),
        picture(false, flat),
        buffer(wgpu::BufferBindingType::Uniform),
        picture(false, flat),
        Sampler(wgpu::SamplerBindingType::Filtering),
    ];
    let entries: Vec<_> = (0u32..)
        .zip(types)
        .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        })
        .collect();
    d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("rays"), entries: &entries })
}

impl Rays {
    /// Rays among the things that never move. `trace` is the scene's own pipeline for them.
    pub fn new(
        gpu: &Gpu,
        layout: wgpu::BindGroupLayout,
        trace: wgpu::RenderPipeline,
        bodies: &[Body<'_>],
    ) -> Result<Self> {
        let d = &gpu.device;
        let most = d.limits().max_tlas_instance_count as usize;
        ensure!(bodies.len() <= most && bodies.len() < 1 << 24, "the map has too many parts");
        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rays"),
            size: size_of::<Uniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let strides = std::array::from_fn(|step| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("blur"),
                contents: bytemuck::bytes_of(&[1i32 << step, 0, 0, 0]),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        });
        let sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rays"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let mut layers = 64;
        let pictures: std::collections::HashSet<_> = bodies.iter().map(|body| body.picture).collect();
        layers += pictures.iter().map(|view| layers_of(view)).sum::<u32>();
        let mut rays = Self {
            steps: Steps::new(d),
            layout,
            trace,
            sampler,
            uniform,
            strides,
            vertices: Arena::new(d, 1 << 20),
            indices: Arena::new(d, 1 << 20),
            copied: HashMap::new(),
            solids: HashMap::new(),
            small: d.create_texture(&wgpu::TextureDescriptor {
                label: Some("small pictures"),
                size: wgpu::Extent3d {
                    width: SMALL_SIDE,
                    height: SMALL_SIDE,
                    depth_or_array_layers: layers.min(d.limits().max_texture_array_layers),
                },
                mip_level_count: SMALL_SIZES,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SMALL_PICTURE,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            }),
            pictures: HashMap::new(),
            pictures_used: 0,
            fixed: top(d, bodies.len().max(1) as u32),
            fixed_things: things_buffer(d, bodies.len()),
            moving: top(d, MOVING as u32),
            moving_things: things_buffer(d, MOVING),
            targets: None,
            bind: None,
            nothing: [LIGHT, SUN].map(|format| crate::corners::blank(d, format)),
            number: 0,
            before: None,
        };
        let mut encoder = d.create_command_encoder(&Default::default());
        let (instances, things) = rays.add(gpu, &mut encoder, bodies)?;
        for (slot, instance) in
            rays.fixed.get_mut_slice(0..instances.len()).into_iter().flatten().zip(instances)
        {
            *slot = Some(instance);
        }
        gpu.queue.write_buffer(&rays.fixed_things, 0, bytemuck::cast_slice(&things));
        encoder.build_acceleration_structures([], [&rays.fixed, &rays.moving]);
        gpu.queue.submit([encoder.finish()]);
        Ok(rays)
    }

    /// Prepare what rays need to know of `bodies`.
    fn add(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        bodies: &[Body<'_>],
    ) -> Result<(Vec<wgpu::TlasInstance>, Vec<Thing>)> {
        let d = &gpu.device;
        self.copy_buffers(d, encoder, bodies)?;
        let mut unsorted = Vec::new();
        for body in bodies {
            let key = ((**body.vertices).clone(), body.first);
            // The first index tells apart the parts of one buffer.
            if self.solids.contains_key(&key) {
                continue;
            }
            let size = wgpu::BlasTriangleGeometrySizeDescriptor {
                vertex_format: wgpu::VertexFormat::Float32x3,
                vertex_count: (body.vertices.size() / VERTEX) as u32,
                index_format: Some(wgpu::IndexFormat::Uint32),
                index_count: Some(body.count),
                flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
            };
            let blas = d.create_blas(
                &wgpu::CreateBlasDescriptor {
                    label: Some("mesh"),
                    flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                    update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                },
                wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
            );
            let solid = Solid {
                blas: blas.clone(),
                vertices: self.copied[&**body.vertices],
                indices: self.copied[&**body.indices] + body.first,
            };
            self.solids.insert(key, solid);
            unsorted.push((blas, size, body));
        }
        sort(gpu, &unsorted);
        for body in bodies {
            self.picture(gpu, encoder, body.picture);
        }
        let described = bodies.iter().enumerate().map(|(number, body)| {
            let solid = &self.solids[&((**body.vertices).clone(), body.first)];
            let has_holes = body.pass == Pass::Cutout;
            let opaque = if has_holes {
                wgpu::AccelerationStructureInstanceFlags::FORCE_NO_OPAQUE
            } else {
                wgpu::AccelerationStructureInstanceFlags::FORCE_OPAQUE
            };
            let rows = body.model.transpose().to_cols_array();
            let transform = std::array::from_fn(|i| rows[i]);
            let instance = wgpu::TlasInstance::new(&solid.blas, transform, number as u32, 0xff, 0, opaque);
            let thing = Thing {
                vertices: solid.vertices,
                indices: solid.indices,
                picture: self.pictures.get(body.picture).copied().unwrap_or(0),
                kind: Kind::of(body.pass) as u32,
                tint: body.tint,
                light: body.light,
            };
            (instance, thing)
        });
        Ok(described.unzip())
    }

    fn copy_buffers(
        &mut self,
        d: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        bodies: &[Body<'_>],
    ) -> Result<()> {
        let mut new = HashMap::new();
        for body in bodies {
            for (buffer, is_index) in [(body.vertices, false), (body.indices, true)] {
                if !self.copied.contains_key(&**buffer) {
                    new.insert((**buffer).clone(), is_index);
                }
            }
        }
        if new.is_empty() {
            return Ok(());
        }
        let wanted =
            |kind| new.iter().filter(|(_, is_index)| **is_index == kind).map(|(b, _)| b.size()).sum();
        let grew = self.vertices.reserve(d, encoder, wanted(false))?;
        if self.indices.reserve(d, encoder, wanted(true))? || grew {
            self.bind = None;
        }
        for (buffer, is_index) in new {
            let (arena, size) = if is_index { (&mut self.indices, 4) } else { (&mut self.vertices, VERTEX) };
            let at = arena.add(encoder, &buffer) / size;
            self.copied.insert(buffer, at as u32);
        }
        Ok(())
    }

    /// Keep a small copy of a picture. When there is no more room, the first one stands for it.
    fn picture(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        if self.pictures.contains_key(view) {
            return;
        }
        let layers = layers_of(view);
        if self.pictures_used + layers > self.small.depth_or_array_layers() {
            self.pictures.insert(view.clone(), 0);
            return;
        }
        let first = self.pictures_used;
        self.pictures_used += layers;
        self.pictures.insert(view.clone(), first);
        for layer in 0..layers {
            let picture = view.texture().create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            });
            let bind = bind(&gpu.device, &self.steps.copy, &[texture(&picture), sampler(&self.sampler)]);
            for size in 0..SMALL_SIZES {
                let target = self.small.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: size,
                    mip_level_count: Some(1),
                    base_array_layer: first + layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                draw_all(encoder, &self.steps.copy, &bind, &[&target], false);
            }
        }
    }

    /// Trace the next picture, with what moves in it. `view_proj` has the eye at the origin.
    pub fn job(
        &mut self,
        gpu: &Gpu,
        moving: &[Body<'_>],
        view_proj: Mat4,
        eye: DVec3,
        size: [u32; 2],
        depth: &wgpu::TextureView,
        resolve: &wgpu::TextureView,
    ) -> Result<RaysJob> {
        let moving = &moving[..moving.len().min(MOVING)];
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let (instances, things) = self.add(gpu, &mut encoder, moving)?;
        let mut instances = instances.into_iter();
        for slot in self.moving.get_mut_slice(0..MOVING).into_iter().flatten() {
            *slot = instances.next();
        }
        gpu.queue.write_buffer(&self.moving_things, 0, bytemuck::cast_slice(&things));
        encoder.build_acceleration_structures([], [&self.moving]);
        gpu.queue.submit([encoder.finish()]);

        if self.targets.as_ref().is_none_or(|targets| targets.size != size) {
            self.targets = Some(self.targets(&gpu.device, size));
            (self.bind, self.before) = (None, None);
        }
        let view = Eye::new(view_proj);
        // Before the first picture, everything looks from behind, where nothing was seen.
        let (before, eye_before) = self.before.replace((view_proj, eye)).unwrap_or((Mat4::ZERO, eye));
        self.number += 1;
        let uniform = Uniform {
            corner: view.corner,
            across: view.across,
            down: view.down,
            number: [(self.number % 4096) as f32, size[0] as f32, size[1] as f32, 0.0],
            before: before.to_cols_array_2d(),
            moved: (eye - eye_before).as_vec3().extend(0.0).into(),
        };
        gpu.queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let [scene, traces] = match self.bind.clone() {
            Some(bind) => bind,
            None => self.bind.insert(self.bind(&gpu.device, depth)).clone(),
        };
        let targets = self.targets.as_ref().expect("the targets above");
        let odd = (self.number % 2) as usize;
        let steps = &self.steps;
        let mut even_out =
            vec![(steps.gather.clone(), targets.gather_binds[odd].clone(), targets.gathered[odd].clone())];
        even_out.extend((0..BLURS).map(|step| {
            let bind = if step == 0 { odd } else { step + 1 };
            (steps.blur.clone(), targets.blur_binds[bind].clone(), targets.blurred[step % 2].clone())
        }));
        let mut glow =
            vec![(steps.bright.clone(), targets.glow_binds[0][0].clone(), targets.glows[0].clone(), false)];
        glow.extend((1..GLOWS).map(|k| {
            (steps.smaller.clone(), targets.glow_binds[0][k].clone(), targets.glows[k].clone(), false)
        }));
        glow.extend((1..GLOWS).rev().map(|k| {
            (steps.larger.clone(), targets.glow_binds[1][k].clone(), targets.glows[k - 1].clone(), true)
        }));
        glow.push((steps.finish.clone(), targets.finish_bind.clone(), resolve.clone(), false));
        Ok(RaysJob {
            trace: (self.trace.clone(), traces, targets.raw.clone()),
            scene,
            even_out,
            bright: targets.bright.clone(),
            glow,
        })
    }

    fn targets(&self, d: &wgpu::Device, size: [u32; 2]) -> Targets {
        let traced = size.map(|side| side.div_ceil(TRACED_EVERY));
        let pair = || [target(d, traced, LIGHT), target(d, traced, SUN)];
        let (raw, gathered, blurred) = (pair(), [pair(), pair()], [pair(), pair()]);
        let uniform = self.uniform.as_entire_binding();
        let gather_binds = std::array::from_fn(|odd| {
            let old = &gathered[1 - odd];
            let read = [&raw[0], &raw[1], &old[0], &old[1]].map(texture);
            let [light, sun, light_before, sun_before] = read;
            bind(d, &self.steps.gather, &[uniform.clone(), light, sun, light_before, sun_before])
        });
        let blur_binds = std::array::from_fn(|k| {
            let (read, step) = if k < 2 { (&gathered[k], 0) } else { (&blurred[k % 2], k - 1) };
            let entries = [
                (0, uniform.clone()),
                (1, texture(&read[0])),
                (2, texture(&read[1])),
                (5, self.strides[step].as_entire_binding()),
            ];
            bind_at(d, &self.steps.blur, &entries)
        });
        let bright = target(d, size, BRIGHT);
        let glows = std::array::from_fn(|k| target(d, size.map(|side| (side >> (k + 1)).max(1)), BRIGHT));
        let smooth = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glow"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let read = |step, view| bind(d, step, &[texture(view), sampler(&smooth)]);
        let down = glows.iter().take(GLOWS - 1).map(|glow| read(&self.steps.smaller, glow));
        let down = std::iter::once(read(&self.steps.bright, &bright)).chain(down).collect();
        let glow_binds = [down, glows.iter().map(|glow| read(&self.steps.larger, glow)).collect()];
        let finish_bind =
            bind(d, &self.steps.finish, &[texture(&bright), sampler(&smooth), texture(&glows[0])]);
        Targets {
            size,
            raw,
            gathered,
            blurred,
            gather_binds,
            blur_binds,
            bright,
            glows,
            glow_binds,
            finish_bind,
        }
    }

    fn bind(&self, d: &wgpu::Device, depth: &wgpu::TextureView) -> [wgpu::BindGroup; 2] {
        let targets = self.targets.as_ref().expect("made before");
        let small = self.small.create_view(&Default::default());
        [&targets.blurred[(BLURS - 1) % 2], &self.nothing].map(|[light, sun]| {
            let resources = [
                self.fixed.as_binding(),
                self.moving.as_binding(),
                self.fixed_things.as_entire_binding(),
                self.moving_things.as_entire_binding(),
                self.vertices.buffer.as_entire_binding(),
                self.indices.buffer.as_entire_binding(),
                texture(&small),
                texture(light),
                texture(sun),
                self.uniform.as_entire_binding(),
                texture(depth),
                sampler(&self.sampler),
            ];
            let entries: Vec<_> = (0u32..)
                .zip(resources)
                .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
                .collect();
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rays"),
                layout: &self.layout,
                entries: &entries,
            })
        })
    }
}

impl RaysJob {
    /// Trace the light of what is in the picture. The groups are those of the scene.
    pub fn record(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        [globals, texture, lighting]: [&wgpu::BindGroup; 3],
    ) {
        let (pipeline, bind, targets) = &self.trace;
        let mut pass = begin(encoder, &[&targets[0], &targets[1]], false);
        pass.set_pipeline(pipeline);
        for (group, bind) in (0u32..).zip([globals, bind, lighting, texture]) {
            pass.set_bind_group(group, bind, &[]);
        }
        pass.draw(0..3, 0..1);
        drop(pass);
        for (pipeline, bind, [light, sun]) in &self.even_out {
            draw_all(encoder, pipeline, bind, &[light, sun], false);
        }
    }

    /// Bring the bright picture to the screen.
    pub fn finish(&self, encoder: &mut wgpu::CommandEncoder) {
        for (pipeline, bind, target, is_added) in &self.glow {
            draw_all(encoder, pipeline, bind, &[target], *is_added);
        }
    }
}

impl Steps {
    fn new(d: &wgpu::Device) -> Self {
        let copy = d.create_shader_module(wgpu::include_wgsl!("rays_blit.wgsl"));
        let denoise = d.create_shader_module(wgpu::include_wgsl!("denoise.wgsl"));
        let glow = d.create_shader_module(wgpu::include_wgsl!("glow.wgsl"));
        let bright: wgpu::ColorTargetState = BRIGHT.into();
        let added = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let add = wgpu::BlendState { color: added, alpha: added };
        let light = [LIGHT.into(), SUN.into()];
        Self {
            copy: step(d, &copy, "fs_copy", &[SMALL_PICTURE.into()]),
            gather: step(d, &denoise, "fs_gather", &light),
            blur: step(d, &denoise, "fs_blur", &light),
            bright: step(d, &glow, "fs_bright", std::slice::from_ref(&bright)),
            smaller: step(d, &glow, "fs_smaller", std::slice::from_ref(&bright)),
            larger: step(
                d,
                &glow,
                "fs_larger",
                &[wgpu::ColorTargetState { blend: Some(add), ..bright.clone() }],
            ),
            finish: step(d, &glow, "fs_finish", &[COLOR.into()]),
        }
    }
}

fn step(
    d: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    entry: &str,
    targets: &[wgpu::ColorTargetState],
) -> wgpu::RenderPipeline {
    let targets: Vec<_> = targets.iter().cloned().map(Some).collect();
    full_picture(d, None, shader, ("vs_all", entry), &targets)
}

/// A pipeline that draws the whole picture at once.
pub(crate) fn full_picture(
    d: &wgpu::Device,
    layout: Option<&wgpu::PipelineLayout>,
    shader: &wgpu::ShaderModule,
    (vertex, fragment): (&str, &str),
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The formats that the trace in the scene's shader writes.
pub(crate) fn traced_targets() -> [Option<wgpu::ColorTargetState>; 2] {
    [Some(LIGHT.into()), Some(SUN.into())]
}

/// Sort the triangles of new meshes, not all at once, as each needs space to work in.
fn sort(gpu: &Gpu, meshes: &[(wgpu::Blas, wgpu::BlasTriangleGeometrySizeDescriptor, &Body<'_>)]) {
    let mut rest = meshes;
    while !rest.is_empty() {
        let mut triangles = 0;
        let count = rest
            .iter()
            .take_while(|(_, _, body)| {
                let fits = triangles < TRIANGLES_AT_ONCE;
                triangles += body.count / 3;
                fits
            })
            .count();
        let (now, later) = rest.split_at(count);
        rest = later;
        let entries: Vec<_> = now
            .iter()
            .map(|(blas, size, body)| wgpu::BlasBuildEntry {
                blas,
                geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                    size,
                    vertex_buffer: body.vertices,
                    first_vertex: 0,
                    vertex_stride: VERTEX,
                    index_buffer: Some(body.indices),
                    first_index: Some(body.first),
                    transform_buffer: None,
                    transform_buffer_offset: None,
                }]),
            })
            .collect();
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.build_acceleration_structures(&entries, []);
        gpu.queue.submit([encoder.finish()]);
    }
}

fn top(d: &wgpu::Device, max_instances: u32) -> wgpu::Tlas {
    d.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("scene"),
        max_instances,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    })
}

fn things_buffer(d: &wgpu::Device, count: usize) -> wgpu::Buffer {
    d.create_buffer(&wgpu::BufferDescriptor {
        label: Some("things"),
        size: (count.max(1) * size_of::<Thing>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn layers_of(view: &wgpu::TextureView) -> u32 {
    view.texture().depth_or_array_layers()
}

fn texture(view: &wgpu::TextureView) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::TextureView(view)
}

fn sampler(sampler: &wgpu::Sampler) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::Sampler(sampler)
}

fn bind(
    d: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = (0u32..).zip(resources.iter().cloned()).collect();
    bind_at(d, pipeline, &entries)
}

fn bind_at(
    d: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    resources: &[(u32, wgpu::BindingResource<'_>)],
) -> wgpu::BindGroup {
    let entries: Vec<_> = resources
        .iter()
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding: *binding, resource: resource.clone() })
        .collect();
    d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("step"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

fn target(d: &wgpu::Device, [width, height]: [u32; 2], format: wgpu::TextureFormat) -> wgpu::TextureView {
    d.create_texture(&wgpu::TextureDescriptor {
        label: Some("traced"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
    .create_view(&Default::default())
}

fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    targets: &[&wgpu::TextureView],
    keeps: bool,
) -> wgpu::RenderPass<'a> {
    let load = if keeps { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::BLACK) };
    let attachments: Vec<_> = targets
        .iter()
        .map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })
        })
        .collect();
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("rays"),
        color_attachments: &attachments,
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn draw_all(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    bind: &wgpu::BindGroup,
    targets: &[&wgpu::TextureView],
    keeps: bool,
) {
    let mut pass = begin(encoder, targets, keeps);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.draw(0..3, 0..1);
}
