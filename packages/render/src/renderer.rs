use gearbox_platform::time::Instant;
use std::sync::Arc;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use gearbox_packs::visual::{Laid, NightSky};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::corners::{CornerTargets, Corners, CornersJob, blank, no_corners};
use crate::exposure::MeterJob;
use crate::frame::Frame;
use crate::lamps::LampGrid;
use crate::lighting::Lighting;
use crate::lightmap::LightPictures;
use crate::mesh::{DrawList, Instance, LineSetId, LineVertex, Mesh, MeshId, Pass, TextureId, Vertex};
use crate::mood::{CASCADES, Cascade, FarShadows, Light, Uniform};
use crate::night::RawSkySprite;
use crate::open_sky::OpenSky;
use crate::rays::{self, Body, Rays, RaysJob};
use crate::sight::Sight;
use crate::trodden::Trodden;
use crate::visual::tex_data;

/// What the screens of the system take. Those of phones have red first.
pub const COLOR: wgpu::TextureFormat = if cfg!(target_os = "android") {
    wgpu::TextureFormat::Rgba8UnormSrgb
} else {
    wgpu::TextureFormat::Bgra8UnormSrgb
};
pub(crate) const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The samples of a pixel where edges are smooth.
const SAMPLES: u32 = 4;
/// How many pictures the scene's shader reads with rays.
const RAY_TEXTURES: u32 = 21;

#[derive(Clone)]
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: String,
    pub timestamps: bool,
    pub bc: bool,
    /// Whether it can trace rays.
    pub rays: bool,
}

impl Gpu {
    pub fn new(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Self> {
        pollster::block_on(Self::open(instance, surface))
    }

    /// Browsers answer later, so they can't be waited for as [`Gpu::new`] does.
    pub async fn open(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Self> {
        let options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            ..Default::default()
        };
        let adapter = instance.request_adapter(&options).await.context("no graphics adapter")?;
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let bc = adapter.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
        let mut required_features = wgpu::Features::empty();
        if timestamps {
            required_features |= wgpu::Features::TIMESTAMP_QUERY;
        }
        if bc {
            required_features |= wgpu::Features::TEXTURE_COMPRESSION_BC;
        }
        let most = adapter.limits();
        let rays = adapter.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
            && most.max_acceleration_structures_per_shader_stage >= 2
            && most.max_sampled_textures_per_shader_stage >= RAY_TEXTURES;
        let mut limits = wgpu::Limits {
            max_buffer_size: 1 << 30,
            max_storage_buffer_binding_size: most.max_storage_buffer_binding_size.min(1 << 30),
            // One more than what every device has to have. All that run the game have far more.
            max_sampled_textures_per_shader_stage: 17,
            ..wgpu::Limits::default()
        };
        if rays {
            required_features |= wgpu::Features::EXPERIMENTAL_RAY_QUERY;
            limits = limits.using_acceleration_structure_values(most.clone());
            limits.max_sampled_textures_per_shader_stage = RAY_TEXTURES;
            limits.max_texture_array_layers = most.max_texture_array_layers;
        }
        let wanted = wgpu::DeviceDescriptor {
            label: Some("gearbox"),
            required_features,
            required_limits: limits,
            // SAFETY: the rays are used as wgpu describes it: nothing is traced before it is built, and
            // every ray query is started before it is read.
            experimental_features: if rays {
                unsafe { wgpu::ExperimentalFeatures::enabled() }
            } else {
                wgpu::ExperimentalFeatures::disabled()
            },
            ..Default::default()
        };
        let (device, queue) = adapter.request_device(&wanted).await?;
        Ok(Self { device, queue, adapter: adapter.get_info().name, timestamps, bc, rays })
    }
}

/// How much work goes into the pictures. All of it, unless told otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    /// The share of the pixels along each side that are drawn, before the picture is made as large as it
    /// has to be.
    pub scale: f32,
    pub smooths_edges: bool,
    pub shades_corners: bool,
    pub grows_plants: bool,
    pub draws_clouds: bool,
}

impl Default for Quality {
    fn default() -> Self {
        Self { scale: 1.0, smooths_edges: true, shades_corners: true, grows_plants: true, draws_clouds: true }
    }
}

impl Quality {
    fn samples(self) -> u32 {
        if self.smooths_edges { SAMPLES } else { 1 }
    }

    /// The size to draw a picture of `size` in.
    fn drawn(self, size: [u32; 2]) -> [u32; 2] {
        size.map(|side| ((side as f32 * self.scale).round() as u32).max(1))
    }
}

pub struct View {
    pub view_proj: Mat4,
    pub eye: glam::DVec3,
    pub fog: [f32; 2],
    pub realistic: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    inverse_vp: [[f32; 4]; 4],
    eye: [f32; 4],
    light: [f32; 4],
    fog: [f32; 4],
    sky: [f32; 4],
    origin: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RawInstance {
    model: [[f32; 4]; 4],
    tint: [f32; 4],
    /// The corner and the size of its patch in the lightmap, or nothing, or [`LIT_BY_AIR`].
    light: [f32; 4],
}

/// Instead of a patch, for what moves.
const LIT_BY_AIR: [f32; 4] = [0.0, 0.0, -1.0, 0.0];

impl RawInstance {
    fn new(instance: &Instance, light: [f32; 4]) -> Self {
        Self { model: instance.transform.to_cols_array_2d(), tint: instance.tint, light }
    }
}

const INSTANCE: u64 = std::mem::size_of::<RawInstance>() as u64;

struct GpuMesh {
    vertices: Arc<wgpu::Buffer>,
    indices: Arc<wgpu::Buffer>,
    first: u32,
    count: u32,
}

struct DynBuf {
    buf: Option<wgpu::Buffer>,
    cap: u64,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl DynBuf {
    fn new(label: &'static str, usage: wgpu::BufferUsages) -> Self {
        Self { buf: None, cap: 0, usage: usage | wgpu::BufferUsages::COPY_DST, label }
    }
    fn reserve(&mut self, d: &wgpu::Device, len: u64) -> bool {
        if self.cap >= len && self.buf.is_some() {
            return false;
        }
        self.cap = len.next_power_of_two().max(4096);
        self.buf = Some(d.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size: self.cap,
            usage: self.usage,
            mapped_at_creation: false,
        }));
        true
    }
    fn upload(&mut self, d: &wgpu::Device, q: &wgpu::Queue, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let grew = self.reserve(d, bytes.len() as u64);
        q.write_buffer(self.buf.as_ref().unwrap(), 0, bytes);
        grew
    }
}

struct Targets {
    size: [u32; 2],
    /// What the scene is drawn on, with the samples of the quality.
    msaa: wgpu::TextureView,
    /// The whole picture, where it still has to be made larger or has only one sample.
    drawn: Option<Drawn>,
    depth: wgpu::TextureView,
    corners: CornerTargets,
    /// The picture before there is water in it.
    below_water: wgpu::TextureView,
}

/// A picture that is copied to where it has to be at the end.
#[derive(Clone)]
struct Drawn {
    picture: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

/// The roughness of the game's platforms, 0.63, for surfaces without a map of it.
const HALF_ROUGH: u8 = 161;

/// How what the scene's shader reads is laid out.
struct SceneLayouts<'a> {
    globals: &'a wgpu::BindGroupLayout,
    texture: &'a wgpu::BindGroupLayout,
    /// The same, for textures with layers.
    ground: &'a wgpu::BindGroupLayout,
    light: &'a wgpu::BindGroupLayout,
}

/// The ways to draw the scene.
struct Pipelines {
    mesh: wgpu::RenderPipeline,
    paint: wgpu::RenderPipeline,
    recolored: wgpu::RenderPipeline,
    metal: wgpu::RenderPipeline,
    custom: wgpu::RenderPipeline,
    screen: wgpu::RenderPipeline,
    suit: wgpu::RenderPipeline,
    terrain: wgpu::RenderPipeline,
    projected: wgpu::RenderPipeline,
    overlaid: wgpu::RenderPipeline,
    daylight: wgpu::RenderPipeline,
    cloud: wgpu::RenderPipeline,
    sky_sprite: wgpu::RenderPipeline,
    cutout: wgpu::RenderPipeline,
    decal: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    holo: wgpu::RenderPipeline,
    glow: wgpu::RenderPipeline,
    water: wgpu::RenderPipeline,
    /// All that is in the water around the eye.
    under_water: wgpu::RenderPipeline,
    ghost_shape: wgpu::RenderPipeline,
    ghost: wgpu::RenderPipeline,
    floor: wgpu::RenderPipeline,
    smoke: wgpu::RenderPipeline,
    fog: wgpu::RenderPipeline,
    flame: wgpu::RenderPipeline,
    lamps: wgpu::RenderPipeline,
    blades: wgpu::RenderPipeline,
    plants: wgpu::RenderPipeline,
    overlay: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    overlay_lines: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    shadow_cutout: wgpu::RenderPipeline,
    depth: [wgpu::RenderPipeline; 4],
    /// Finds the light of what is in the picture with rays.
    trace: Option<wgpu::RenderPipeline>,
}

impl Pipelines {
    /// With `rays`, the light and the mirrors are traced with what is laid out there.
    fn new(
        d: &wgpu::Device,
        layouts: &SceneLayouts<'_>,
        rays: Option<&wgpu::BindGroupLayout>,
        samples: u32,
    ) -> Self {
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene"),
            source: wgpu::ShaderSource::Wgsl(shader_source(rays.is_some()).into()),
        });
        let color = if rays.is_some() { rays::BRIGHT } else { COLOR };
        let mesh_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh"),
            bind_group_layouts: &with_rays(
                [Some(layouts.globals), Some(layouts.texture), Some(layouts.light)],
                rays,
            ),
            immediate_size: 0,
        });
        let ground_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ground"),
            bind_group_layouts: &with_rays(
                [Some(layouts.globals), Some(layouts.ground), Some(layouts.light)],
                rays,
            ),
            immediate_size: 0,
        });
        let line_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lines"),
            bind_group_layouts: &with_rays([Some(layouts.globals), None, Some(layouts.light)], rays),
            immediate_size: 0,
        });
        let vattrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Snorm8x4, 2 => Unorm8x4, 3 => Float32x2, 4 => Unorm16x2];
        let lattrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];
        let mesh_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vattrs,
        })];
        let sky_sprite_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<RawSkySprite>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &RawSkySprite::ATTRIBUTES,
        })];
        let line_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &lattrs,
        })];
        let shadow_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow"),
            bind_group_layouts: &with_rays([Some(layouts.globals), Some(layouts.texture), None], rays),
            immediate_size: 0,
        });
        let shadow_pipeline = |fs_entry: Option<&str>| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_mesh"),
                    compilation_options: Default::default(),
                    buffers: &mesh_buffers,
                },
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 },
                }),
                multisample: Default::default(),
                fragment: fs_entry.map(|entry| wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (shadow, shadow_cutout) = (shadow_pipeline(None), shadow_pipeline(Some("fs_shadow_cutout")));
        let behind = wgpu::DepthBiasState { constant: -8, slope_scale: -2.0, clamp: 0.0 };
        let depth_pipeline = |vertex, fragment: Option<&str>, bias| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("depth"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &mesh_buffers,
                },
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: Default::default(),
                    bias,
                }),
                multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
                fragment: fragment.map(|entry| wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let depth = [
            depth_pipeline("vs_mesh", None, Default::default()),
            depth_pipeline("vs_mesh", Some("fs_shadow_cutout"), Default::default()),
            depth_pipeline("vs_mesh", None, behind),
            depth_pipeline("vs_terrain", None, behind),
        ];
        let pipeline_ex = |label: &str,
                           line: bool,
                           depth_write: bool,
                           depth_test: bool,
                           blend: wgpu::BlendState,
                           fs_entry: &str,
                           bias: wgpu::DepthBiasState| {
            let (layout, vs, fs, buffers, topology): (_, _, _, &[Option<wgpu::VertexBufferLayout>], _) =
                if fs_entry == "fs_cloud" {
                    (&line_layout, "vs_cloud", fs_entry, &[], wgpu::PrimitiveTopology::TriangleList)
                } else if fs_entry == "fs_sky_sprite" {
                    (
                        &mesh_layout,
                        "vs_sky_sprite",
                        fs_entry,
                        &sky_sprite_buffers,
                        wgpu::PrimitiveTopology::TriangleList,
                    )
                } else if matches!(fs_entry, "fs_sky" | "fs_under_water") {
                    (&line_layout, "vs_sky", fs_entry, &[], wgpu::PrimitiveTopology::TriangleList)
                } else if line {
                    (&line_layout, "vs_line", "fs_line", &line_buffers, wgpu::PrimitiveTopology::LineList)
                } else if fs_entry == "fs_smoke" {
                    (&mesh_layout, "vs_smoke", fs_entry, &mesh_buffers, wgpu::PrimitiveTopology::TriangleList)
                } else if fs_entry == "fs_plants" {
                    (
                        &mesh_layout,
                        "vs_plants",
                        fs_entry,
                        &mesh_buffers,
                        wgpu::PrimitiveTopology::TriangleList,
                    )
                } else if fs_entry == "fs_terrain" {
                    (
                        &ground_layout,
                        "vs_terrain",
                        fs_entry,
                        &mesh_buffers,
                        wgpu::PrimitiveTopology::TriangleList,
                    )
                } else if matches!(fs_entry, "fs_projected" | "fs_overlaid") {
                    (
                        &ground_layout,
                        "vs_mesh",
                        fs_entry,
                        &mesh_buffers,
                        wgpu::PrimitiveTopology::TriangleList,
                    )
                } else {
                    (&mesh_layout, "vs_mesh", fs_entry, &mesh_buffers, wgpu::PrimitiveTopology::TriangleList)
                };
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(if depth_test {
                        wgpu::CompareFunction::GreaterEqual
                    } else {
                        wgpu::CompareFunction::Always
                    }),
                    stencil: Default::default(),
                    bias,
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = |label: &str, line: bool, depth_write: bool, depth_test: bool, blend: bool| {
            pipeline_ex(
                label,
                line,
                depth_write,
                depth_test,
                if blend { wgpu::BlendState::ALPHA_BLENDING } else { wgpu::BlendState::REPLACE },
                "fs_mesh",
                Default::default(),
            )
        };
        let keep_below = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let invisible = wgpu::BlendState { color: keep_below, alpha: keep_below };
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        // A flame hides a part of what is behind it, so it also shows on bright ground.
        let burning = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let decal_bias = wgpu::DepthBiasState { constant: 8, slope_scale: 2.0, clamp: 0.0 };
        Self {
            cutout: pipeline_ex(
                "cutout",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_cutout",
                Default::default(),
            ),
            blades: pipeline_ex(
                "blades",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_blades",
                Default::default(),
            ),
            plants: pipeline_ex(
                "plants",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_plants",
                Default::default(),
            ),
            decal: pipeline_ex(
                "decal",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_mesh",
                decal_bias,
            ),
            holo: pipeline_ex("holo", false, false, true, additive, "fs_holo", Default::default()),
            glow: pipeline_ex("glow", false, false, true, additive, "fs_glow", Default::default()),
            water: pipeline_ex(
                "water",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_water",
                Default::default(),
            ),
            under_water: pipeline_ex(
                "under water",
                false,
                false,
                false,
                wgpu::BlendState::REPLACE,
                "fs_under_water",
                Default::default(),
            ),
            floor: pipeline_ex(
                "floor",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_floor",
                Default::default(),
            ),
            ghost_shape: pipeline_ex(
                "ghost shape",
                false,
                true,
                true,
                invisible,
                "fs_ghost",
                Default::default(),
            ),
            ghost: pipeline_ex(
                "ghost",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_ghost",
                Default::default(),
            ),
            smoke: pipeline_ex(
                "smoke",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_smoke",
                Default::default(),
            ),
            fog: pipeline_ex(
                "fog",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_fog",
                Default::default(),
            ),
            lamps: pipeline_ex("lamps", false, false, true, additive, "fs_lamps", decal_bias),
            flame: pipeline_ex("flame", false, false, true, burning, "fs_flame", Default::default()),
            mesh: pipeline("mesh", false, true, true, false),
            paint: pipeline_ex(
                "paint",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_paint",
                Default::default(),
            ),
            recolored: pipeline_ex(
                "recolored",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_recolored",
                Default::default(),
            ),
            metal: pipeline_ex(
                "metal",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_metal",
                Default::default(),
            ),
            custom: pipeline_ex(
                "custom",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_custom",
                Default::default(),
            ),
            screen: pipeline_ex(
                "screen",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_screen",
                Default::default(),
            ),
            suit: pipeline_ex(
                "suit",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_suit",
                Default::default(),
            ),
            terrain: pipeline_ex(
                "terrain",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_terrain",
                behind,
            ),
            projected: pipeline_ex(
                "projected",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_projected",
                behind,
            ),
            overlaid: pipeline_ex(
                "overlaid",
                false,
                true,
                true,
                wgpu::BlendState::REPLACE,
                "fs_overlaid",
                behind,
            ),
            daylight: pipeline_ex(
                "daylight",
                false,
                false,
                true,
                wgpu::BlendState::REPLACE,
                "fs_sky",
                Default::default(),
            ),
            sky_sprite: pipeline_ex(
                "sky sprite",
                false,
                false,
                true,
                wgpu::BlendState::REPLACE,
                "fs_sky_sprite",
                Default::default(),
            ),
            cloud: pipeline_ex(
                "cloud",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_cloud",
                Default::default(),
            ),
            glass: pipeline_ex(
                "glass",
                false,
                false,
                true,
                wgpu::BlendState::ALPHA_BLENDING,
                "fs_glass",
                Default::default(),
            ),
            overlay: pipeline("overlay", false, false, false, true),
            lines: pipeline("lines", true, true, true, true),
            overlay_lines: pipeline("overlay lines", true, false, false, true),
            shadow,
            shadow_cutout,
            depth,
            trace: rays.map(|_| {
                let entries = ("vs_trace", "fs_trace");
                rays::full_picture(d, Some(&mesh_layout), &shader, entries, &rays::traced_targets())
            }),
        }
    }
}

/// The scene's shader, with rays or with what stands for them.
fn shader_source(with_rays: bool) -> String {
    let scene = include_str!("scene.wgsl");
    if with_rays {
        let scene = scene.replace("@group(1)", "@group(3)");
        return ["enable wgpu_ray_query;\n", &scene, include_str!("rays.wgsl")].concat();
    }
    [scene, include_str!("unrayed.wgsl")].concat()
}

/// The group in which the scene's shader reads textures.
const TEXTURES: u32 = 1;
/// The same with rays, which take the place before. Whatever changes makes wgpu bind the groups after it
/// again, and with every bind of the rays it goes through all meshes.
const TEXTURES_AFTER_RAYS: u32 = 3;

/// The groups that the scene's shader reads.
fn with_rays<'a>(
    [globals, texture, light]: [Option<&'a wgpu::BindGroupLayout>; 3],
    rays: Option<&'a wgpu::BindGroupLayout>,
) -> Vec<Option<&'a wgpu::BindGroupLayout>> {
    if rays.is_some() { vec![globals, rays, light, texture] } else { vec![globals, texture, light] }
}

/// What draws the scene with rays.
struct Traced {
    pipes: Pipelines,
    rays: Rays,
}

pub struct Renderer {
    pub gpu: Gpu,
    quality: Quality,
    /// Copies a picture to a larger one.
    grow: wgpu::RenderPipeline,
    pipes: Pipelines,
    traced: Option<Traced>,
    night: Option<Night>,
    globals: wgpu::Buffer,
    globals_layout: wgpu::BindGroupLayout,
    globals_bind: wgpu::BindGroup,
    /// The same, to draw only the depth with.
    depth_bind: wgpu::BindGroup,
    /// The same, with the picture below the water.
    water_bind: wgpu::BindGroup,
    corners: Corners,
    no_corners: wgpu::TextureView,
    nothing_below: wgpu::TextureView,
    store: DynBuf,
    ids: DynBuf,
    trodden: Trodden,
    statics: Vec<RawInstance>,
    static_keys: Vec<(Pass, MeshId, TextureId)>,
    tex_layout: wgpu::BindGroupLayout,
    array_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The surface of what has no map of it.
    half_rough: wgpu::TextureView,
    no_bumps: wgpu::TextureView,
    /// How the pattern lies on what has none: nowhere.
    no_pattern: wgpu::Buffer,
    textures: Vec<wgpu::BindGroup>,
    /// The picture of each of them.
    views: Vec<wgpu::TextureView>,
    meshes: Vec<Option<GpuMesh>>,
    line_sets: Vec<Option<(wgpu::Buffer, u32)>>,
    dyn_tris: DynBuf,
    dyn_glass: DynBuf,
    dyn_overlay: DynBuf,
    dyn_lines: DynBuf,
    dyn_overlay_lines: DynBuf,
    targets: Option<Targets>,
    pub sky: [u8; 3],
    /// Leave out the sky, for a picture to lay over another.
    pub transparent: bool,
    lighting: Lighting,
    cascade_globals: [wgpu::Buffer; CASCADES],
    cascade_binds: [wgpu::BindGroup; CASCADES],
    far_shadows: FarShadows,
    started: Instant,
    /// For how many seconds the wind blew the clouds before that.
    pub blown: f32,
    /// When the last picture was drawn.
    drawn: Option<Instant>,
}

impl Renderer {
    pub fn new(gpu: Gpu, sky: [u8; 3]) -> Self {
        let d = &gpu.device;
        let globals_buffer = || {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("globals"),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let globals = globals_buffer();
        let cascade_globals = std::array::from_fn(|_| globals_buffer());
        let lighting = Lighting::new(&gpu);
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let globals_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1),
                storage(2),
                // Plants look there for their foot, and the stadium's grass for each of its pixels.
                wgpu::BindGroupLayoutEntry { visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ..storage(5) },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let mut store = DynBuf::new("instances", wgpu::BufferUsages::STORAGE);
        let mut ids = DynBuf::new("instance ids", wgpu::BufferUsages::STORAGE);
        store.reserve(d, 0);
        ids.reserve(d, 0);
        let trodden = Trodden::new(d);
        let no_corners = no_corners(d);
        let nothing_below = blank(d, COLOR);
        let globals_bind =
            bind_globals(d, &globals_layout, &globals, &store, &ids, &trodden, [&no_corners, &nothing_below]);
        let cascade_binds = cascade_globals.each_ref().map(|globals| {
            bind_globals(d, &globals_layout, globals, &store, &ids, &trodden, [&no_corners, &nothing_below])
        });
        let even = |label, texel: [u8; 4]| {
            let texture = wgpu::TextureDescriptor {
                label: Some(label),
                size: Default::default(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            };
            let order = wgpu::util::TextureDataOrder::LayerMajor;
            d.create_texture_with_data(&gpu.queue, &texture, order, &texel).create_view(&Default::default())
        };
        let half_rough = even("half rough", [HALF_ROUGH, 0, 0, 255]);
        let no_bumps = even("no bumps", [128, 128, 0, 255]);
        let picture = |binding, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let texture_layout = |view_dimension| {
            d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("texture"),
                entries: &[
                    picture(0, view_dimension),
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    picture(2, wgpu::TextureViewDimension::D2),
                    picture(3, wgpu::TextureViewDimension::D2),
                    picture(4, wgpu::TextureViewDimension::D2),
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            })
        };
        let tex_layout = texture_layout(wgpu::TextureViewDimension::D2);
        let array_layout = texture_layout(wgpu::TextureViewDimension::D2Array);
        let sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("texture"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let layouts = SceneLayouts {
            globals: &globals_layout,
            texture: &tex_layout,
            ground: &array_layout,
            light: &lighting.layout,
        };
        let quality = Quality::default();
        let pipes = Pipelines::new(d, &layouts, None, quality.samples());
        let mut r = Self {
            quality,
            grow: grow_pipeline(d),
            pipes,
            traced: None,
            night: None,
            globals,
            globals_layout,
            depth_bind: globals_bind.clone(),
            water_bind: globals_bind.clone(),
            globals_bind,
            corners: Corners::new(&gpu.device, quality.samples()),
            no_corners,
            nothing_below,
            store,
            ids,
            trodden,
            statics: Vec::new(),
            static_keys: Vec::new(),
            tex_layout,
            array_layout,
            sampler,
            textures: Vec::new(),
            views: Vec::new(),
            half_rough,
            no_bumps,
            no_pattern: gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("no pattern"),
                contents: &[0; 16],
                usage: wgpu::BufferUsages::UNIFORM,
            }),
            meshes: Vec::new(),
            line_sets: Vec::new(),
            dyn_tris: DynBuf::new("tris", wgpu::BufferUsages::VERTEX),
            dyn_glass: DynBuf::new("glass", wgpu::BufferUsages::VERTEX),
            dyn_overlay: DynBuf::new("overlay", wgpu::BufferUsages::VERTEX),
            dyn_lines: DynBuf::new("lines", wgpu::BufferUsages::VERTEX),
            dyn_overlay_lines: DynBuf::new("overlay lines", wgpu::BufferUsages::VERTEX),
            targets: None,
            sky,
            transparent: false,
            lighting,
            cascade_globals,
            cascade_binds,
            started: Instant::now(),
            blown: 0.0,
            far_shadows: FarShadows::default(),
            drawn: None,
            gpu,
        };
        r.add_texture(&[255; 4], 1, 1);
        r
    }

    /// Light the scene like `mood`, or keep the plain light if its pictures can't be used.
    pub fn set_mood(
        &mut self,
        mood: &gearbox_packs::visual::Mood,
        lamps: &[gearbox_packs::visual::Lamp],
        sights: &[Sight],
        open_sky: &OpenSky,
        lightmap: Option<&LightPictures>,
    ) -> Result<()> {
        self.far_shadows = FarShadows::default();
        self.lighting.set(&self.gpu, mood, &LampGrid::new(lamps, sights), open_sky, lightmap)?;
        self.rebind();
        self.night = mood.night.as_ref().map(|night| self.night(night, mood.to_light)).transpose()?;
        Ok(())
    }

    fn night(&mut self, night: &NightSky, to_moon: [f32; 3]) -> Result<Night> {
        let mut sprites = RawSkySprite::stars(night);
        let stars = sprites.len() as u32;
        sprites.push(RawSkySprite::moon(night, to_moon));
        let mut picture = |texture| -> Result<wgpu::BindGroup> {
            let data = tex_data(texture, self.gpu.bc)?;
            let mips: Vec<&[u8]> = data.mips.iter().map(Vec::as_slice).collect();
            let id = self.add_texture_layers(data.format, [data.width, data.height], 0, &mips);
            Ok(self.textures[id.0 as usize].clone())
        };
        let (star, moon) = (picture(&night.star)?, picture(&night.moon)?);
        let sprites = self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("stars and moon"),
            contents: bytemuck::cast_slice(&sprites),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Ok(Night { sprites, stars, star, moon })
    }

    pub fn light(&self) -> Option<&Light> {
        self.lighting.light.as_ref()
    }

    /// The views of the shadow maps for the next picture, and whether the far one has to be drawn again.
    pub fn cascades(&mut self, eye: Vec3, forward: Vec3) -> Option<([Cascade; CASCADES], bool)> {
        let [near, middle, far] = self.lighting.light.as_ref()?.cascades(eye, forward);
        let (far, redraws_far) = self.far_shadows.choose(far);
        Some(([near, middle, far], redraws_far))
    }

    pub fn add_mesh(&mut self, m: &Mesh) -> MeshId {
        self.add_mesh_parts(&m.vertices, &m.indices, &[(0, m.indices.len() as u32)])[0]
    }

    pub fn add_mesh_parts(
        &mut self,
        vertices: &[Vertex],
        indices: &[u32],
        parts: &[(u32, u32)],
    ) -> Vec<MeshId> {
        let d = &self.gpu.device;
        let for_rays = if self.gpu.rays {
            wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::BLAS_INPUT
        } else {
            wgpu::BufferUsages::empty()
        };
        let vb = Arc::new(d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST | for_rays,
        }));
        let ib = Arc::new(d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh indices"),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX | for_rays,
        }));
        parts
            .iter()
            .map(|&(first, count)| {
                self.insert_mesh(GpuMesh { vertices: vb.clone(), indices: ib.clone(), first, count })
            })
            .collect()
    }

    /// Move the vertices of a mesh, for the next picture.
    pub fn replace_vertices(&self, id: MeshId, vertices: &[Vertex]) {
        let Some(mesh) = &self.meshes[id.0 as usize] else { return };
        self.gpu.queue.write_buffer(&mesh.vertices, 0, bytemuck::cast_slice(vertices));
    }

    fn insert_mesh(&mut self, gm: GpuMesh) -> MeshId {
        match self.meshes.iter().position(Option::is_none) {
            Some(i) => {
                self.meshes[i] = Some(gm);
                MeshId(i as u32)
            }
            None => {
                self.meshes.push(Some(gm));
                MeshId(self.meshes.len() as u32 - 1)
            }
        }
    }

    /// Flatten the plants under a car, and on its way from where it was before.
    pub fn flatten_plants(&self, car: &Frame, before: Option<Vec3>) {
        self.trodden.flatten(&self.gpu.queue, car, before);
    }

    /// `lights` are their places in the lightmap, which are empty for those without one.
    pub fn set_statics(&mut self, items: &[Instance], lights: &[[f32; 4]]) {
        self.static_keys = items.iter().map(|i| (i.pass(), i.mesh, i.texture)).collect();
        self.statics = items.iter().zip(lights).map(|(item, &light)| RawInstance::new(item, light)).collect();
        self.store.reserve(&self.gpu.device, (self.statics.len() + 64) as u64 * INSTANCE);
        self.write_statics();
    }

    fn reserve_store(&mut self, extra: usize) {
        if self.store.reserve(&self.gpu.device, (self.statics.len() + extra) as u64 * INSTANCE) {
            self.write_statics();
        }
    }

    fn write_statics(&mut self) {
        if !self.statics.is_empty() {
            self.gpu.queue.write_buffer(
                self.store.buf.as_ref().unwrap(),
                0,
                bytemuck::cast_slice(&self.statics),
            );
        }
        self.rebind();
    }

    fn rebind(&mut self) {
        let nothing_below = &self.nothing_below;
        let bind = |globals, corners, below_water| {
            let pictures = [corners, below_water];
            bind_globals(
                &self.gpu.device,
                &self.globals_layout,
                globals,
                &self.store,
                &self.ids,
                &self.trodden,
                pictures,
            )
        };
        let targets = self.targets.as_ref().filter(|_| self.lighting.light.is_some());
        let corners = targets.map_or(&self.no_corners, |t| t.corners.light());
        let globals_bind = bind(&self.globals, corners, nothing_below);
        let water_bind = bind(&self.globals, corners, targets.map_or(nothing_below, |t| &t.below_water));
        let cascade_binds =
            self.cascade_globals.each_ref().map(|globals| bind(globals, &self.no_corners, nothing_below));
        // Nothing can read the corners while they are being found.
        self.depth_bind = bind(&self.globals, &self.no_corners, nothing_below);
        (self.globals_bind, self.water_bind, self.cascade_binds) = (globals_bind, water_bind, cascade_binds);
    }

    pub fn add_lines(&mut self, v: &[LineVertex]) -> Option<LineSetId> {
        if v.is_empty() {
            return None;
        }
        let buf = self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("line set"),
            contents: bytemuck::cast_slice(v),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let set = Some((buf, v.len() as u32));
        Some(match self.line_sets.iter().position(Option::is_none) {
            Some(i) => {
                self.line_sets[i] = set;
                LineSetId(i as u32)
            }
            None => {
                self.line_sets.push(set);
                LineSetId(self.line_sets.len() as u32 - 1)
            }
        })
    }

    pub fn remove_lines(&mut self, id: LineSetId) {
        if let Some(s) = self.line_sets.get_mut(id.0 as usize) {
            *s = None;
        }
    }

    pub fn remove_mesh(&mut self, id: MeshId) {
        if let Some(m) = self.meshes.get_mut(id.0 as usize) {
            *m = None;
        }
    }

    pub fn add_texture(&mut self, rgba: &[u8], w: u32, h: u32) -> TextureId {
        self.add_texture_layers(wgpu::TextureFormat::Rgba8UnormSrgb, [w, h], 0, &[rgba])
    }

    /// Add a plain texture, or one with `layers` for the ground passes.
    pub fn add_texture_layers(
        &mut self,
        format: wgpu::TextureFormat,
        [w, h]: [u32; 2],
        layers: u32,
        mips: &[&[u8]],
    ) -> TextureId {
        let depth_or_array_layers = layers.max(1);
        let d = &self.gpu.device;
        let data: Vec<u8> = mips.concat();
        let tex = d.create_texture_with_data(
            &self.gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("texture"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers },
                mip_level_count: mips.len() as u32 / depth_or_array_layers,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &data,
        );
        let (layout, dimension) = if layers == 0 {
            (&self.tex_layout, wgpu::TextureViewDimension::D2)
        } else {
            (&self.array_layout, wgpu::TextureViewDimension::D2Array)
        };
        let view = tex
            .create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension), ..Default::default() });
        let group = self.texture_group(layout, &view, [&self.half_rough, &self.no_bumps], None);
        self.textures.push(group);
        self.views.push(view);
        TextureId(self.textures.len() as u32 - 1)
    }

    /// Use a picture that something else draws, in place of `old` if there is one.
    pub fn add_picture(&mut self, picture: &wgpu::Texture, old: Option<TextureId>) -> TextureId {
        let view = picture.create_view(&Default::default());
        let group = self.texture_group(&self.tex_layout, &view, [&self.half_rough, &self.no_bumps], None);
        if let Some(id) = old {
            (self.textures[id.0 as usize], self.views[id.0 as usize]) = (group, view);
            return id;
        }
        self.textures.push(group);
        self.views.push(view);
        TextureId(self.textures.len() as u32 - 1)
    }

    /// The picture of `color` on a surface with maps of how rough and metallic it is, and of its bumps.
    pub fn add_surface(
        &mut self,
        color: TextureId,
        [rough, bumps]: [Option<TextureId>; 2],
        pattern: Option<(TextureId, Laid)>,
    ) -> TextureId {
        let view = |id: TextureId| &self.views[id.0 as usize];
        let maps = [rough.map_or(&self.half_rough, view), bumps.map_or(&self.no_bumps, view)];
        let color = view(color);
        let pattern = pattern.map(|(id, laid)| (view(id), laid));
        let group = self.texture_group(&self.tex_layout, color, maps, pattern);
        let color = color.clone();
        self.textures.push(group);
        self.views.push(color);
        TextureId(self.textures.len() as u32 - 1)
    }

    fn texture_group(
        &self,
        layout: &wgpu::BindGroupLayout,
        color: &wgpu::TextureView,
        [rough, bumps]: [&wgpu::TextureView; 2],
        pattern: Option<(&wgpu::TextureView, Laid)>,
    ) -> wgpu::BindGroup {
        let laid = pattern.map(|(_, laid)| {
            let (sin, cos) = laid.turn.to_radians().sin_cos();
            let [across, down] = laid.shift;
            let contents = [laid.repeats * cos, laid.repeats * sin, across, down];
            self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("pattern"),
                contents: bytemuck::cast_slice(&contents),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        });
        let laid = laid.as_ref().unwrap_or(&self.no_pattern);
        let pattern = pattern.map_or(&self.no_bumps, |(view, _)| view);
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("texture"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(color) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(rough) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(bumps) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(pattern) },
                wgpu::BindGroupEntry { binding: 5, resource: laid.as_entire_binding() },
            ],
        })
    }

    /// Trace the light and the mirrors with rays, among those of the statics whose numbers are given. A
    /// map can be too large for that.
    pub fn trace(&mut self, statics: &[u32]) -> Result<()> {
        self.stop_tracing();
        anyhow::ensure!(self.gpu.rays, "the graphics card can't trace rays");
        anyhow::ensure!(self.lighting.light.is_some() && !self.transparent, "the scene has no light");
        let layouts = self.layouts();
        let layout = rays::layout(&self.gpu.device);
        let mut pipes = Pipelines::new(&self.gpu.device, &layouts, Some(&layout), SAMPLES);
        let trace = pipes.trace.take().context("no pipeline for rays")?;
        let bodies: Vec<_> = statics
            .iter()
            .filter_map(|&number| {
                self.body(self.static_keys[number as usize], &self.statics[number as usize])
            })
            .collect();
        let rays = Rays::new(&self.gpu, layout, trace, &bodies)?;
        self.traced = Some(Traced { pipes, rays });
        self.targets = None;
        Ok(())
    }

    fn layouts(&self) -> SceneLayouts<'_> {
        SceneLayouts {
            globals: &self.globals_layout,
            texture: &self.tex_layout,
            ground: &self.array_layout,
            light: &self.lighting.layout,
        }
    }

    /// Put so much work into the next pictures. Rays need smooth edges and the corners.
    pub fn set_quality(&mut self, quality: Quality) {
        let is_traced = self.traced.is_some();
        let quality = Quality {
            smooths_edges: quality.smooths_edges || is_traced,
            shades_corners: quality.shades_corners || is_traced,
            ..quality
        };
        if self.quality == quality {
            return;
        }
        let samples = quality.samples();
        if self.quality.samples() != samples {
            self.pipes = Pipelines::new(&self.gpu.device, &self.layouts(), None, samples);
            self.corners = Corners::new(&self.gpu.device, samples);
        }
        self.quality = quality;
        self.targets = None;
    }

    pub fn stop_tracing(&mut self) {
        if self.traced.take().is_some() {
            self.targets = None;
        }
    }

    pub fn is_tracing(&self) -> bool {
        self.traced.is_some()
    }

    fn body(&self, (pass, mesh, texture): Key, instance: &RawInstance) -> Option<Body<'_>> {
        let mesh = self.meshes.get(mesh.0 as usize)?.as_ref()?;
        Some(Body {
            vertices: &mesh.vertices,
            indices: &mesh.indices,
            first: mesh.first,
            count: mesh.count,
            picture: self.views.get(texture.0 as usize).unwrap_or(&self.views[0]),
            pass,
            model: Mat4::from_cols_array_2d(&instance.model),
            tint: instance.tint,
            light: instance.light,
        })
    }

    /// Find the light in the next picture with rays, if they are used.
    fn trace_job(
        &mut self,
        size: [u32; 2],
        view: &View,
        draw: &DrawList,
        resolve: &wgpu::TextureView,
    ) -> Option<RaysJob> {
        let mut traced = self.traced.take()?;
        let moving: Vec<_> = draw
            .instances
            .iter()
            .filter(|item| item.pass().casts_shadow())
            .filter_map(|item| {
                self.body((item.pass(), item.mesh, item.texture), &RawInstance::new(item, LIT_BY_AIR))
            })
            .collect();
        let depth = self.targets.as_ref().expect("made before").corners.depth();
        match traced.rays.job(&self.gpu, &moving, view.view_proj, view.eye, size, depth, resolve) {
            Ok(job) => {
                self.traced = Some(traced);
                Some(job)
            }
            Err(error) => {
                gearbox_platform::log!("ray tracing: {error:#}");
                self.targets = None;
                self.ensure_targets(size);
                None
            }
        }
    }

    fn ensure_targets(&mut self, size: [u32; 2]) {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let samples = self.quality.samples();
        let target = |label, format, sample_count| {
            let copies = if samples == 1 && format != DEPTH {
                wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST
            } else {
                wgpu::TextureUsages::empty()
            };
            self.gpu
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | copies,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default())
        };
        let depth = target("depth", DEPTH, samples);
        let corners = self.corners.targets(&self.gpu.device, size, &depth);
        let color = if self.traced.is_some() { rays::BRIGHT } else { COLOR };
        let msaa = target("msaa", color, samples);
        let below_water = target("below water", color, 1);
        let picture = if samples == 1 {
            Some(msaa.clone())
        } else {
            (self.quality.scale < 1.0).then(|| target("drawn", COLOR, 1))
        };
        let drawn = picture.map(|picture| Drawn { bind: self.grow_bind(&picture), picture });
        self.targets = Some(Targets { size, msaa, drawn, depth, corners, below_water });
        self.rebind();
    }

    fn grow_bind(&self, picture: &wgpu::TextureView) -> wgpu::BindGroup {
        let smooth = self.gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("grow"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grow"),
            layout: &self.grow.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(picture) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&smooth) },
            ],
        })
    }

    /// Upload a frame's data. `resolve` is a [`COLOR`] target of exactly `size`.
    pub fn prepare(
        &mut self,
        size: [u32; 2],
        view: &View,
        draw: &DrawList,
        resolve: &wgpu::TextureView,
    ) -> Job {
        let size = self.quality.drawn(size);
        self.ensure_targets(size);
        let drawn = self.targets.as_ref().and_then(|targets| targets.drawn.clone());
        let whole = resolve;
        let resolve = drawn.as_ref().map_or(whole, |drawn| &drawn.picture);
        let rays = self.trace_job(size, view, draw, resolve);
        let q = &self.gpu.queue;
        let lin = |c: u8| (c as f32 / 255.0).powf(2.2);
        let g = Globals {
            view_proj: view.view_proj.to_cols_array_2d(),
            inverse_vp: view.view_proj.inverse().to_cols_array_2d(),
            eye: [0.0, 0.0, 0.0, 1.0],
            light: Vec3::new(0.38, 0.82, 0.30)
                .normalize()
                .extend(if view.realistic { 0.94 } else { 1.0 })
                .into(),
            fog: [view.fog[0], view.fog[1], 0.85, self.started.elapsed().as_secs_f32() % 3600.0],
            sky: if view.realistic {
                [0.69, 0.82, 0.96, 1.0]
            } else {
                [lin(self.sky[0]), lin(self.sky[1]), lin(self.sky[2]), 1.0]
            },
            origin: [
                view.eye.x as f32,
                view.eye.y as f32,
                view.eye.z as f32,
                draw.water_over_eye.map_or(0.0, |surface| surface - view.eye.y as f32),
            ],
        };
        q.write_buffer(&self.globals, 0, bytemuck::bytes_of(&g));
        let eye = view.eye.as_vec3();
        if let Some(light) = &self.lighting.light {
            let cascades = draw.shadows.as_ref().map(|shadows| &shadows.cascades);
            q.write_buffer(
                &self.lighting.uniform,
                0,
                bytemuck::bytes_of(&Uniform::new(light, cascades, eye)),
            );
        }
        for (cascade, buffer) in draw.shadows.iter().flat_map(|s| &s.cascades).zip(&self.cascade_globals) {
            let view_proj = (cascade.view_proj * Mat4::from_translation(eye)).to_cols_array_2d();
            q.write_buffer(buffer, 0, bytemuck::bytes_of(&Globals { view_proj, ..g }));
        }

        let mut order: Vec<&Instance> = draw
            .instances
            .iter()
            .filter(|i| self.meshes.get(i.mesh.0 as usize).is_some_and(Option::is_some))
            .collect();
        order.sort_by_key(|i| (i.pass(), i.mesh, i.texture));
        let base = self.statics.len() as u32;
        let mut raw: Vec<RawInstance> = order.iter().map(|item| RawInstance::new(item, LIT_BY_AIR)).collect();
        raw.push(RawInstance { model: Mat4::IDENTITY.to_cols_array_2d(), tint: [1.0; 4], light: [0.0; 4] });
        let mut ids: Vec<u32> = Vec::with_capacity(draw.statics.len() + raw.len());
        let groups = merge(&self.static_keys, &draw.statics, &order, base, &mut ids);
        let shadow_groups: Vec<_> = draw
            .shadows
            .iter()
            .flat_map(|shadows| &shadows.statics)
            .map(|statics| Some(merge(&self.static_keys, statics.as_ref()?, &order, base, &mut ids)))
            .collect();
        ids.push(base + raw.len() as u32 - 1);
        let identity = ids.len() as u32 - 1;
        self.reserve_store(raw.len());
        let (d, q) = (&self.gpu.device, &self.gpu.queue);
        q.write_buffer(self.store.buf.as_ref().unwrap(), base as u64 * INSTANCE, bytemuck::cast_slice(&raw));
        if self.ids.upload(d, q, bytemuck::cast_slice(&ids)) {
            self.rebind();
        }
        let (d, q) = (&self.gpu.device, &self.gpu.queue);
        self.dyn_tris.upload(d, q, bytemuck::cast_slice(&draw.tris));
        self.dyn_glass.upload(d, q, bytemuck::cast_slice(&draw.glass));
        self.dyn_overlay.upload(d, q, bytemuck::cast_slice(&draw.overlay));
        self.dyn_lines.upload(d, q, bytemuck::cast_slice(&draw.lines));
        self.dyn_overlay_lines.upload(d, q, bytemuck::cast_slice(&draw.overlay_lines));

        let pipes = self.traced.as_ref().map_or(&self.pipes, |traced| &traced.pipes);
        let mut draws: Vec<Draw> = Vec::with_capacity(groups.len() + 8);
        let mut tris = 0u64;
        let mut water = None;
        for &((kind, m, tex), k, e) in &groups {
            let Some(Some(gm)) = self.meshes.get(m.0 as usize) else { continue };
            if kind == Pass::Plants && !self.quality.grows_plants {
                continue;
            }
            if kind == Pass::Water || kind > Pass::Water && draw.water_over_eye.is_some() {
                water.get_or_insert(draws.len());
            }
            let pipe = match kind {
                Pass::Terrain => &pipes.terrain,
                Pass::Projected => &pipes.projected,
                Pass::Overlaid => &pipes.overlaid,
                Pass::Paint => &pipes.paint,
                Pass::Recolored => &pipes.recolored,
                Pass::Metal => &pipes.metal,
                Pass::Custom => &pipes.custom,
                Pass::Screen => &pipes.screen,
                Pass::Suit => &pipes.suit,
                Pass::Cutout => &pipes.cutout,
                Pass::Decal | Pass::GhostDecal => &pipes.decal,
                Pass::Glass => &pipes.glass,
                Pass::Water => &pipes.water,
                Pass::Holo => &pipes.holo,
                Pass::Glow => &pipes.glow,
                Pass::GhostShape => &pipes.ghost_shape,
                Pass::Ghost => &pipes.ghost,
                Pass::Floor => &pipes.floor,
                Pass::Smoke => &pipes.smoke,
                Pass::Fog => &pipes.fog,
                Pass::Flame => &pipes.flame,
                Pass::Lamps => &pipes.lamps,
                Pass::Blades => &pipes.blades,
                Pass::Plants => &pipes.plants,
                _ => &pipes.mesh,
            };
            draws.push(Draw::Indexed {
                pipe: pipe.clone(),
                tex: self.textures.get(tex.0 as usize).unwrap_or(&self.textures[0]).clone(),
                vb: gm.vertices.clone(),
                ib: gm.indices.clone(),
                idx: gm.first..gm.first + gm.count,
                inst: k..e,
            });
            tris += (gm.count / 3) as u64 * (e - k) as u64;
        }
        let shadows = shadow_groups
            .iter()
            .zip(self.lighting.shadow_maps.iter().zip(&self.cascade_binds))
            .filter_map(|(groups, (map, globals))| {
                let draws = groups.as_ref()?.iter().filter_map(|group| self.shadow_draw(group)).collect();
                Some(ShadowJob { map: map.clone(), globals: globals.clone(), draws })
            })
            .collect();
        let is_lit = self.lighting.light.is_some();
        if draw.water_over_eye.is_some() {
            water.get_or_insert(draws.len());
        }
        // The water needs the depth, even when nothing else needs the corners.
        let has_corners = is_lit && (self.quality.shades_corners || water.is_some());
        let depth_draws = groups.iter().filter(|_| has_corners).filter_map(|g| self.depth_draw(g)).collect();
        let blank = &self.textures[0];
        let imm = |draws: &mut Vec<Draw>, p: &wgpu::RenderPipeline, b: &DynBuf, n: usize, inst: bool| {
            if n > 0
                && let Some(buf) = &b.buf
            {
                draws.push(Draw::Plain {
                    pipe: p.clone(),
                    tex: inst.then(|| blank.clone()),
                    vb: buf.clone(),
                    n: n as u32,
                    inst: if inst { identity..identity + 1 } else { 0..1 },
                });
            }
        };
        imm(&mut draws, &pipes.mesh, &self.dyn_tris, draw.tris.len(), true);
        imm(&mut draws, &pipes.lines, &self.dyn_lines, draw.lines.len(), false);
        for id in &draw.line_sets {
            if let Some(Some((buf, n))) = self.line_sets.get(id.0 as usize) {
                draws.push(Draw::Plain {
                    pipe: pipes.lines.clone(),
                    tex: None,
                    vb: buf.clone(),
                    n: *n,
                    inst: 0..1,
                });
            }
        }
        imm(&mut draws, &pipes.glass, &self.dyn_glass, draw.glass.len(), true);
        imm(&mut draws, &pipes.overlay, &self.dyn_overlay, draw.overlay.len(), true);
        imm(&mut draws, &pipes.overlay_lines, &self.dyn_overlay_lines, draw.overlay_lines.len(), false);
        let triangles = tris + (draw.tris.len() + draw.glass.len() + draw.overlay.len()) as u64 / 3;
        let t = self.targets.as_ref().unwrap();
        let seconds = self.drawn.replace(Instant::now()).map_or(0.0, |before| before.elapsed().as_secs_f32());
        let meter = self.lighting.light.as_ref().filter(|_| !self.transparent).map(|light| {
            // A picture without samples doesn't need the ones it was made from.
            let (picture, samples) = match &t.drawn {
                Some(drawn) if rays.is_none() => (&drawn.picture, 1),
                _ => (&t.msaa, SAMPLES),
            };
            let (d, q) = (&self.gpu.device, &self.gpu.queue);
            self.lighting.meter.job(d, q, picture, samples, &light.exposure, seconds)
        });
        let samples = self.quality.samples();
        Job {
            depth_draws,
            depth_globals: self.depth_bind.clone(),
            corners: has_corners.then(|| {
                let shades = self.quality.shades_corners;
                self.corners.job(&self.gpu.queue, &t.corners, view.view_proj, shades)
            }),
            keeps_samples: samples == 1 || (meter.is_some() && (t.drawn.is_none() || rays.is_some())),
            msaa: t.msaa.clone(),
            resolve: (samples > 1).then(|| rays.as_ref().map_or(resolve, |rays| &rays.bright).clone()),
            growth: drawn.as_ref().map(|drawn| Growth {
                pipeline: self.grow.clone(),
                bind: drawn.bind.clone(),
                target: whole.clone(),
            }),
            rays,
            blank: blank.clone(),
            depth: t.depth.clone(),
            globals: if is_lit && !has_corners { &self.depth_bind } else { &self.globals_bind }.clone(),
            water: water.filter(|_| has_corners).map(|first| WaterJob {
                first,
                around_eye: draw.water_over_eye.map(|_| pipes.under_water.clone()),
                globals: self.water_bind.clone(),
                below: t.below_water.clone(),
            }),
            lighting: self.lighting.bind.clone(),
            shadows,
            daylight: (view.realistic && !self.transparent).then(|| pipes.daylight.clone()),
            night: self
                .night
                .clone()
                .filter(|_| view.realistic && !self.transparent)
                .map(|night| (pipes.sky_sprite.clone(), night)),
            clouds: self.clouds(view, eye),
            sky: wgpu::Color {
                r: lin(self.sky[0]) as f64,
                g: lin(self.sky[1]) as f64,
                b: lin(self.sky[2]) as f64,
                a: if self.transparent { 0.0 } else { 1.0 },
            },
            draws,
            meter,
            triangles,
        }
    }

    fn clouds(&self, view: &View, eye: Vec3) -> Option<(wgpu::RenderPipeline, u32)> {
        let clouds = self
            .lighting
            .clouds
            .as_ref()
            .filter(|_| view.realistic && !self.transparent && self.quality.draws_clouds)?;
        let puffs = clouds.puffs(self.blown + self.started.elapsed().as_secs_f32(), eye);
        self.gpu.queue.write_buffer(&self.lighting.puffs, 0, bytemuck::cast_slice(&puffs));
        self.lighting.mirror_clouds(&self.gpu.queue, &puffs);
        let pipes = self.traced.as_ref().map_or(&self.pipes, |traced| &traced.pipes);
        Some((pipes.cloud.clone(), puffs.len() as u32))
    }

    fn shadow_draw(&self, &((pass, mesh, texture), first, end): &(Key, u32, u32)) -> Option<Draw> {
        if !pass.casts_shadow() {
            return None;
        }
        let pipe = if pass == Pass::Cutout { &self.pipes.shadow_cutout } else { &self.pipes.shadow };
        self.plain_draw(pipe, &((pass, mesh, texture), first, end))
    }

    /// Only the depth of what hides everything behind it.
    fn depth_draw(&self, group: &(Key, u32, u32)) -> Option<Draw> {
        let [solid, cutout, ground, terrain] = &self.pipes.depth;
        let pipe = match group.0.0 {
            Pass::Cutout => cutout,
            Pass::Terrain => terrain,
            Pass::Projected | Pass::Overlaid => ground,
            Pass::Floor => solid,
            pass if pass.casts_shadow() => solid,
            _ => return None,
        };
        self.plain_draw(pipe, group)
    }

    /// Without the texture, unless it has holes.
    fn plain_draw(
        &self,
        pipe: &wgpu::RenderPipeline,
        &((pass, mesh, texture), first, end): &(Key, u32, u32),
    ) -> Option<Draw> {
        let mesh = self.meshes.get(mesh.0 as usize)?.as_ref()?;
        let texture = if pass == Pass::Cutout { texture.0 as usize } else { 0 };
        Some(Draw::Indexed {
            pipe: pipe.clone(),
            tex: self.textures.get(texture).unwrap_or(&self.textures[0]).clone(),
            vb: mesh.vertices.clone(),
            ib: mesh.indices.clone(),
            idx: mesh.first..mesh.first + mesh.count,
            inst: first..end,
        })
    }
}

type Key = (Pass, MeshId, TextureId);

/// Merge the sorted statics and instances into runs of the same key, whose ids are added to `ids`.
fn merge(
    static_keys: &[Key],
    statics: &[u32],
    instances: &[&Instance],
    first_instance: u32,
    ids: &mut Vec<u32>,
) -> Vec<(Key, u32, u32)> {
    let mut groups: Vec<(Key, u32, u32)> = Vec::new();
    let (mut a, mut b) = (0, 0);
    loop {
        let ka = statics.get(a).and_then(|&s| static_keys.get(s as usize));
        let kb = instances.get(b).map(|i| (i.pass(), i.mesh, i.texture));
        let (key, id) = match (ka, kb) {
            (Some(x), Some(y)) if *x <= y => {
                a += 1;
                (*x, statics[a - 1])
            }
            (Some(x), None) => {
                a += 1;
                (*x, statics[a - 1])
            }
            (_, Some(y)) => {
                b += 1;
                (y, first_instance + b as u32 - 1)
            }
            (None, None) => break,
        };
        let at = ids.len() as u32;
        ids.push(id);
        match groups.last_mut() {
            Some(g) if g.0 == key => g.2 = at + 1,
            _ => groups.push((key, at, at + 1)),
        }
    }
    groups
}

enum Draw {
    Indexed {
        pipe: wgpu::RenderPipeline,
        tex: wgpu::BindGroup,
        vb: Arc<wgpu::Buffer>,
        ib: Arc<wgpu::Buffer>,
        idx: std::ops::Range<u32>,
        inst: std::ops::Range<u32>,
    },
    Plain {
        pipe: wgpu::RenderPipeline,
        tex: Option<wgpu::BindGroup>,
        vb: wgpu::Buffer,
        n: u32,
        inst: std::ops::Range<u32>,
    },
}

struct ShadowJob {
    map: wgpu::TextureView,
    globals: wgpu::BindGroup,
    draws: Vec<Draw>,
}

pub struct Job {
    /// What to draw the depth of before finding its corners.
    depth_draws: Vec<Draw>,
    depth_globals: wgpu::BindGroup,
    corners: Option<CornersJob>,
    msaa: wgpu::TextureView,
    /// Whether anything reads them after the last pass.
    keeps_samples: bool,
    /// The picture of all samples together, unless there is only one.
    resolve: Option<wgpu::TextureView>,
    growth: Option<Growth>,
    rays: Option<RaysJob>,
    /// A texture, where it does not matter which.
    blank: wgpu::BindGroup,
    depth: wgpu::TextureView,
    globals: wgpu::BindGroup,
    water: Option<WaterJob>,
    lighting: wgpu::BindGroup,
    shadows: Vec<ShadowJob>,
    sky: wgpu::Color,
    daylight: Option<wgpu::RenderPipeline>,
    night: Option<(wgpu::RenderPipeline, Night)>,
    /// With the number of puffs.
    clouds: Option<(wgpu::RenderPipeline, u32)>,
    draws: Vec<Draw>,
    meter: Option<MeterJob>,
    pub triangles: u64,
}

/// Copies the picture to where it has to be.
struct Growth {
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    target: wgpu::TextureView,
}

/// Water reads the picture of everything drawn before it.
struct WaterJob {
    /// The first of the draws that has water.
    first: usize,
    around_eye: Option<wgpu::RenderPipeline>,
    globals: wgpu::BindGroup,
    below: wgpu::TextureView,
}

/// The stars and, after them, the moon.
#[derive(Clone)]
struct Night {
    sprites: wgpu::Buffer,
    stars: u32,
    star: wgpu::BindGroup,
    moon: wgpu::BindGroup,
}

pub fn record(enc: &mut wgpu::CommandEncoder, job: &Job, timestamps: Option<&wgpu::QuerySet>) {
    for shadow in &job.shadows {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &shadow.map,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &shadow.globals, &[]);
        play(&mut pass, &shadow.draws, TEXTURES);
    }
    if let Some(corners) = &job.corners {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &job.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &job.depth_globals, &[]);
        play(&mut pass, &job.depth_draws, TEXTURES);
        drop(pass);
        corners.record(enc);
    }
    if let Some(rays) = &job.rays {
        rays.record(enc, [&job.depth_globals, &job.blank, &job.lighting]);
    }
    let textures = if job.rays.is_some() { TEXTURES_AFTER_RAYS } else { TEXTURES };
    let last = if job.keeps_samples { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard };
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("scene"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &job.msaa,
            depth_slice: None,
            resolve_target: job
                .resolve
                .as_ref()
                .map(|resolve| job.water.as_ref().map_or(resolve, |water| &water.below)),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(job.sky),
                store: if job.water.is_some() { wgpu::StoreOp::Store } else { last },
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &job.depth,
            depth_ops: Some(wgpu::Operations {
                load: if job.corners.is_some() { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(0.0) },
                store: if job.water.is_some() { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard },
            }),
            stencil_ops: None,
        }),
        timestamp_writes: timestamps.map(|set| wgpu::RenderPassTimestampWrites {
            query_set: set,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: job.water.is_none().then_some(1),
        }),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_bind_group(0, &job.globals, &[]);
    pass.set_bind_group(2, &job.lighting, &[]);
    if let Some(rays) = &job.rays {
        pass.set_bind_group(rays::GROUP, &rays.scene, &[]);
    }
    if let Some(sky) = &job.daylight {
        pass.set_pipeline(sky);
        pass.draw(0..3, 0..1);
    }
    if let Some((pipeline, night)) = &job.night {
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, night.sprites.slice(..));
        pass.set_bind_group(textures, &night.star, &[]);
        pass.draw(0..6, 0..night.stars);
        pass.set_bind_group(textures, &night.moon, &[]);
        pass.draw(0..6, night.stars..night.stars + 1);
    }
    if let Some((cloud, puffs)) = &job.clouds {
        pass.set_pipeline(cloud);
        pass.draw(0..6, 0..*puffs);
    }
    let (dry, wet) = job.draws.split_at(job.water.as_ref().map_or(job.draws.len(), |water| water.first));
    play(&mut pass, dry, textures);
    drop(pass);
    if let Some(water) = &job.water {
        if job.resolve.is_none() {
            let (from, to) = (job.msaa.texture(), water.below.texture());
            enc.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), from.size());
        }
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("water"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &job.msaa,
                depth_slice: None,
                resolve_target: job.resolve.as_ref(),
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: last },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &job.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: timestamps.map(|set| wgpu::RenderPassTimestampWrites {
                query_set: set,
                beginning_of_pass_write_index: None,
                end_of_pass_write_index: Some(1),
            }),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &water.globals, &[]);
        pass.set_bind_group(2, &job.lighting, &[]);
        if let Some(rays) = &job.rays {
            pass.set_bind_group(rays::GROUP, &rays.scene, &[]);
        }
        if let Some(around_eye) = &water.around_eye {
            pass.set_pipeline(around_eye);
            pass.draw(0..3, 0..1);
        }
        play(&mut pass, wet, textures);
    }
    if let Some(rays) = &job.rays {
        rays.finish(enc);
    }
    if let Some(meter) = &job.meter {
        meter.record(enc);
    }
    if let Some(growth) = &job.growth {
        growth.record(enc);
    }
}

impl Growth {
    fn record(&self, enc: &mut wgpu::CommandEncoder) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grow"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn grow_pipeline(d: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = d.create_shader_module(wgpu::include_wgsl!("rays_blit.wgsl"));
    d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("grow"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_all"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_copy"),
            compilation_options: Default::default(),
            targets: &[Some(COLOR.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn play(pass: &mut wgpu::RenderPass<'_>, draws: &[Draw], textures: u32) {
    for d in draws {
        match d {
            Draw::Indexed { pipe, tex, vb, ib, idx, inst } => {
                pass.set_pipeline(pipe);
                pass.set_bind_group(textures, tex, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
            Draw::Plain { pipe, tex, vb, n, inst } => {
                pass.set_pipeline(pipe);
                if let Some(t) = tex {
                    pass.set_bind_group(textures, t, &[]);
                }
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..*n, inst.clone());
            }
        }
    }
}

fn bind_globals(
    d: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    store: &DynBuf,
    ids: &DynBuf,
    trodden: &Trodden,
    [corners, below_water]: [&wgpu::TextureView; 2],
) -> wgpu::BindGroup {
    d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("globals"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: store.buf.as_ref().unwrap().as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: ids.buf.as_ref().unwrap().as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(corners) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(below_water) },
            wgpu::BindGroupEntry { binding: 5, resource: trodden.squares.as_entire_binding() },
        ],
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shader_is_valid() {
        use wgpu::naga::{front::wgsl, valid};
        let others = ["denoise.wgsl", "glow.wgsl", "rays_blit.wgsl"].map(|file| {
            std::fs::read_to_string(format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()
        });
        for source in [super::shader_source(false), super::shader_source(true)].iter().chain(&others) {
            let options = wgsl::Options { capabilities: valid::Capabilities::all(), ..wgsl::Options::new() };
            let module = wgsl::Frontend::new_with_options(options)
                .parse(source)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
            valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        }
    }
}
