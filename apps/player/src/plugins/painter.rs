//! Draws what plugins drew over the picture of the race.

use bytemuck::{Pod, Zeroable};
use gearbox_render::renderer::Gpu;
use wgpu::util::DeviceExt;

use crate::hud;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SAMPLES: u32 = 4;

pub const PICTURE: u32 = 0;
pub const LETTER: u32 = 1;
pub const GRADIENT: u32 = 2;

/// A plain white texture.
pub const WHITE: usize = 0;
/// The letters of the canvas.
pub const LETTERS: usize = 1;
/// The letters of the windows.
pub const WINDOWS: usize = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Vertex {
    /// In pixels.
    pub place: [f32; 2],
    pub at: [f32; 2],
    pub inner: [f32; 4],
    pub outer: [f32; 4],
    pub shape: [f32; 4],
    pub paint: u32,
}

/// Triangles that share a texture and the part of the screen they may cover.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Batch {
    texture: usize,
    clip: Option<[f32; 4]>,
    start: u32,
}

/// The triangles of a frame.
#[derive(Default)]
pub struct Drawing {
    pub vertices: Vec<Vertex>,
    indices: Vec<u32>,
    batches: Vec<Batch>,
}

impl Drawing {
    fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.batches.clear();
    }

    /// Add triangles. `clip` is left, top, right and bottom in pixels.
    pub fn add(
        &mut self,
        texture: usize,
        clip: Option<[f32; 4]>,
        vertices: impl IntoIterator<Item = Vertex>,
        indices: impl IntoIterator<Item = u32>,
    ) {
        let is_same = |batch: &Batch| batch.texture == texture && batch.clip == clip;
        if !self.batches.last().is_some_and(is_same) {
            self.batches.push(Batch { texture, clip, start: self.indices.len() as u32 });
        }
        let first = self.vertices.len() as u32;
        self.vertices.extend(vertices);
        self.indices.extend(indices.into_iter().map(|index| index + first));
    }
}

pub struct Painter {
    gpu: Gpu,
    pipeline: wgpu::RenderPipeline,
    whole: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    textures: Vec<(wgpu::Texture, wgpu::BindGroup)>,
    layer: Option<Layer>,
    pub drawing: Drawing,
}

/// Where the plugins' drawing gets its smooth edges.
struct Layer {
    size: [u32; 2],
    samples: wgpu::TextureView,
    result: wgpu::TextureView,
    group: wgpu::BindGroup,
}

impl Painter {
    pub fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("plugins.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("plugins"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Uint32
        ];
        let vertices = wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        };
        let pipeline = |vertex, fragment, format, count, buffers: &[_]| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("plugins"),
                bind_group_layouts: &[Some(&layout)],
                ..Default::default()
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("plugins"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    buffers,
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState { count, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let shapes = pipeline("vertex", "fragment", FORMAT, SAMPLES, &[Some(vertices)]);
        let whole = pipeline("whole_vertex", "whole_fragment", hud::FORMAT, 1, &[]);
        let mut painter = Self {
            gpu: gpu.clone(),
            pipeline: shapes,
            whole,
            layout,
            sampler,
            textures: Vec::new(),
            layer: None,
            drawing: Drawing::default(),
        };
        for _ in [WHITE, LETTERS, WINDOWS] {
            painter.add_texture([1, 1], &[255; 4]);
        }
        painter
    }

    fn texture(&self, [width, height]: [u32; 2], pixels: &[u8]) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = self.gpu.device.create_texture_with_data(
            &self.gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("plugins"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            pixels,
        );
        let group = self.group(&texture.create_view(&Default::default()));
        (texture, group)
    }

    fn group(&self, view: &wgpu::TextureView) -> wgpu::BindGroup {
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("plugins"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    pub fn add_texture(&mut self, size: [u32; 2], pixels: &[u8]) -> usize {
        self.textures.push(self.texture(size, pixels));
        self.textures.len() - 1
    }

    pub fn replace_texture(&mut self, texture: usize, size: [u32; 2], pixels: &[u8]) {
        self.textures[texture] = self.texture(size, pixels);
    }

    /// Lay the drawing over `target` and start a new one.
    pub fn draw(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::Texture) {
        if self.drawing.indices.is_empty() {
            return self.drawing.clear();
        }
        let size = [target.width(), target.height()];
        for vertex in &mut self.drawing.vertices {
            vertex.place = [vertex.place[0] / size[0] as f32, vertex.place[1] / size[1] as f32];
        }
        if self.layer.as_ref().is_none_or(|layer| layer.size != size) {
            self.layer = Some(self.make_layer(size));
        }
        let Some(layer) = &self.layer else { return };
        self.draw_shapes(encoder, layer);
        let format = wgpu::TextureViewDescriptor { format: Some(hud::FORMAT), ..Default::default() };
        let view = target.create_view(&format);
        let mut pass = begin(encoder, &view, None, wgpu::LoadOp::Load);
        pass.set_pipeline(&self.whole);
        pass.set_bind_group(0, &layer.group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        self.drawing.clear();
    }

    fn draw_shapes(&self, encoder: &mut wgpu::CommandEncoder, layer: &Layer) {
        let buffer = |contents, usage| {
            let descriptor = wgpu::util::BufferInitDescriptor { label: Some("plugins"), contents, usage };
            self.gpu.device.create_buffer_init(&descriptor)
        };
        let vertices = buffer(bytemuck::cast_slice(&self.drawing.vertices), wgpu::BufferUsages::VERTEX);
        let indices = buffer(bytemuck::cast_slice(&self.drawing.indices), wgpu::BufferUsages::INDEX);
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let mut pass = begin(encoder, &layer.samples, Some(&layer.result), clear);
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        let batches = &self.drawing.batches;
        let ends = batches.iter().skip(1).map(|batch| batch.start).chain([self.drawing.indices.len() as u32]);
        for (batch, end) in batches.iter().zip(ends) {
            let [width, height] = layer.size;
            let [left, top, right, bottom] = batch.clip.unwrap_or([0.0, 0.0, width as f32, height as f32]);
            let (left, right) = (left.max(0.0) as u32, (right.max(0.0).ceil() as u32).min(width));
            let (top, bottom) = (top.max(0.0) as u32, (bottom.max(0.0).ceil() as u32).min(height));
            if left >= right || top >= bottom {
                continue;
            }
            let texture = self.textures.get(batch.texture).unwrap_or(&self.textures[WHITE]);
            pass.set_scissor_rect(left, top, right - left, bottom - top);
            pass.set_bind_group(0, &texture.1, &[]);
            pass.draw_indexed(batch.start..end, 0, 0..1);
        }
    }

    fn make_layer(&self, size: [u32; 2]) -> Layer {
        let texture = |sample_count, usage| {
            self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("plugins' layer"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let samples = texture(SAMPLES, wgpu::TextureUsages::empty()).create_view(&Default::default());
        let result = texture(1, wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default());
        let group = self.group(&result);
        Layer { size, samples, result, group }
    }
}

fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    resolve_target: Option<&wgpu::TextureView>,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("plugins"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    })
}
