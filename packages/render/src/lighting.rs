//! What the graphics card keeps for the light, the sky and the shadows.

use std::cell::Cell;

use anyhow::Result;
use gearbox_packs::visual::{Clouds, Mood, Texture};
use wgpu::util::DeviceExt;

use crate::air_light::AirGrid;
use crate::cloud_mirror::{self, CloudMirror};
use crate::clouds::{CloudField, RawPuff};
use crate::exposure::Meter;
use crate::lamps::LampGrid;
use crate::lightmap::LightPictures;
use crate::mood::{AirPlace, CASCADES, Light, SHADOW_SIZE, Uniform};
use crate::open_sky::OpenSky;
use crate::renderer::{DEPTH, Gpu};
use crate::visual::tex_data;

pub struct Lighting {
    pub light: Option<Light>,
    pub layout: wgpu::BindGroupLayout,
    pub uniform: wgpu::Buffer,
    pub bind: wgpu::BindGroup,
    /// One target for each cascade.
    pub shadow_maps: Vec<wgpu::TextureView>,
    pub meter: Meter,
    pub clouds: Option<CloudField>,
    pub puffs: wgpu::Buffer,
    /// What surfaces mirror of the clouds.
    mirrored: wgpu::Texture,
    /// Until it is drawn, which needs the place of the eye.
    mirror: Cell<Option<CloudMirror>>,
}

impl Lighting {
    /// Without a mood, which leaves the plain light of the editor.
    pub fn new(gpu: &Gpu) -> Self {
        let d = &gpu.device;
        let layout = layout(d);
        let uniform = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mood"),
            contents: bytemuck::bytes_of(&Uniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let blank = upload(gpu, wgpu::TextureFormat::Rgba8Unorm, [1, 1], &[&[0; 4]]);
        let (all, shadow_maps) = shadow_maps(d, 1);
        let lamps = lamp_buffers(d, &LampGrid::default());
        let meter = Meter::new(d);
        let puffs = puff_buffer(d, 1);
        let open = open_sky_textures(gpu, &OpenSky::default());
        let baked = [lightmap_texture(gpu, None), air_texture(gpu, None)];
        let mirrored = mirrored_clouds(d);
        let pictures = [&blank, &blank, &blank, &mirrored.create_view(&Default::default()), &blank];
        let bind = bind(d, &layout, &uniform, pictures, &open, &baked, &all, &lamps, &meter.exposure, &puffs);
        let mirror = Cell::new(None);
        Self { light: None, layout, uniform, bind, shadow_maps, meter, clouds: None, puffs, mirrored, mirror }
    }

    pub fn set(
        &mut self,
        gpu: &Gpu,
        mood: &Mood,
        lamps: &LampGrid,
        open_sky: &OpenSky,
        lightmap: Option<&LightPictures>,
    ) -> Result<()> {
        let sky = upload_texture(gpu, &mood.sky)?;
        let clouds = mood.clouds.as_ref().map(|clouds| upload_texture(gpu, &clouds.shapes)).transpose()?;
        let shade = mood.cloud_shade.as_ref().map(|shade| upload_numbers(gpu, &shade.pattern)).transpose()?;
        self.clouds = mood.clouds.as_ref().map(CloudField::new);
        self.puffs = puff_buffer(&gpu.device, self.clouds.as_ref().map_or(1, CloudField::count));
        self.mirrored = mirrored_clouds(&gpu.device);
        let mirror = |clouds: &Clouds| CloudMirror::new(&clouds.shapes, mood.to_light.into(), clouds.fog);
        self.mirror = Cell::new(mood.clouds.as_ref().map(mirror).transpose()?);
        let (all, shadow_maps) = shadow_maps(&gpu.device, SHADOW_SIZE);
        let air = lightmap.and_then(|light| light.air.as_ref());
        let mirrored = self.mirrored.create_view(&Default::default());
        let caustics = mood.water.as_ref().and_then(|water| water.caustics.as_ref());
        let caustics = caustics.map(|caustics| upload_numbers(gpu, &caustics.film)).transpose()?;
        let pictures = [
            &sky,
            clouds.as_ref().unwrap_or(&sky),
            shade.as_ref().unwrap_or(&sky),
            &mirrored,
            caustics.as_ref().unwrap_or(&sky),
        ];
        self.bind = bind(
            &gpu.device,
            &self.layout,
            &self.uniform,
            pictures,
            &open_sky_textures(gpu, open_sky),
            &[lightmap_texture(gpu, lightmap), air_texture(gpu, air)],
            &all,
            &lamp_buffers(&gpu.device, lamps),
            &self.meter.exposure,
            &self.puffs,
        );
        self.shadow_maps = shadow_maps;
        let mut light = Light::new(mood, lamps.area, open_sky);
        light.lightmap = lightmap.map(|light| light.scales).unwrap_or_default();
        light.air_light = air.map(AirPlace::new).unwrap_or_default();
        self.meter.restart(&gpu.queue, light.first_exposure);
        self.light = Some(light);
        Ok(())
    }

    /// Show the clouds in what mirrors them, as they are around the first place they are seen from. They
    /// move too slowly for anyone to notice that they stay there.
    pub fn mirror_clouds(&self, queue: &wgpu::Queue, puffs: &[RawPuff]) {
        let Some(mirror) = self.mirror.take() else { return };
        let picture = mirror.picture(puffs);
        let mut rest = picture.as_slice();
        for mip_level in 0..cloud_mirror::MIPS {
            let size = self.mirrored.size().mip_level_size(mip_level, wgpu::TextureDimension::D2);
            let (mip, after) = rest.split_at((size.width * size.height * 4) as usize);
            rest = after;
            let target = wgpu::TexelCopyTextureInfo { mip_level, ..self.mirrored.as_image_copy() };
            let layout = wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * 4),
                rows_per_image: None,
            };
            queue.write_texture(target, mip, layout, size);
        }
    }
}

fn layout(d: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let texture = |sample_type, view_dimension| wgpu::BindingType::Texture {
        sample_type,
        view_dimension,
        multisampled: false,
    };
    let picture =
        texture(wgpu::TextureSampleType::Float { filterable: true }, wgpu::TextureViewDimension::D2);
    let space = texture(wgpu::TextureSampleType::Float { filterable: true }, wgpu::TextureViewDimension::D3);
    let uniform = wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let storage = wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only: true },
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("mood"),
        entries: &[
            // The clouds find out in the vertex stage which side of them faces the sun.
            wgpu::BindGroupLayoutEntry {
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ..entry(0, uniform)
            },
            entry(1, picture),
            entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            entry(3, picture),
            entry(4, texture(wgpu::TextureSampleType::Depth, wgpu::TextureViewDimension::D2Array)),
            entry(5, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)),
            entry(6, storage),
            entry(7, storage),
            entry(8, storage),
            wgpu::BindGroupLayoutEntry { visibility: wgpu::ShaderStages::VERTEX, ..entry(9, storage) },
            entry(10, picture),
            entry(11, space),
            entry(12, space),
            entry(13, space),
            entry(
                14,
                texture(
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2Array,
                ),
            ),
            entry(15, space),
            entry(16, picture),
            entry(17, picture),
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn bind(
    d: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    [sky, clouds, cloud_shade, mirrored_clouds, caustics]: [&wgpu::TextureView; 5],
    [open_sky, sunlit, lit_walls]: &[wgpu::TextureView; 3],
    [lightmap, air]: &[wgpu::TextureView; 2],
    shadow_maps: &wgpu::TextureView,
    [lamps, squares]: &[wgpu::Buffer; 2],
    exposure: &wgpu::Buffer,
    puffs: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let smooth = wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    };
    let sky_sampler = d.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("sky"),
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..smooth
    });
    let shadow_sampler = d.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("shadow"),
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..smooth
    });
    let resources = [
        uniform.as_entire_binding(),
        wgpu::BindingResource::TextureView(sky),
        wgpu::BindingResource::Sampler(&sky_sampler),
        wgpu::BindingResource::TextureView(clouds),
        wgpu::BindingResource::TextureView(shadow_maps),
        wgpu::BindingResource::Sampler(&shadow_sampler),
        lamps.as_entire_binding(),
        squares.as_entire_binding(),
        exposure.as_entire_binding(),
        puffs.as_entire_binding(),
        wgpu::BindingResource::TextureView(cloud_shade),
        wgpu::BindingResource::TextureView(open_sky),
        wgpu::BindingResource::TextureView(sunlit),
        wgpu::BindingResource::TextureView(lit_walls),
        wgpu::BindingResource::TextureView(lightmap),
        wgpu::BindingResource::TextureView(air),
        wgpu::BindingResource::TextureView(mirrored_clouds),
        wgpu::BindingResource::TextureView(caustics),
    ];
    let entries: Vec<_> = (0u32..)
        .zip(resources)
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
        .collect();
    d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("mood"), layout, entries: &entries })
}

/// Without clouds in it yet.
fn mirrored_clouds(d: &wgpu::Device) -> wgpu::Texture {
    let [width, height] = cloud_mirror::SIZE;
    d.create_texture(&wgpu::TextureDescriptor {
        label: Some("mirrored clouds"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: cloud_mirror::MIPS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn puff_buffer(d: &wgpu::Device, count: usize) -> wgpu::Buffer {
    d.create_buffer(&wgpu::BufferDescriptor {
        label: Some("puffs"),
        size: (count.max(1) * size_of::<RawPuff>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn lamp_buffers(d: &wgpu::Device, lamps: &LampGrid) -> [wgpu::Buffer; 2] {
    lamps.bytes().map(|contents| {
        d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lamps"),
            contents: &contents,
            usage: wgpu::BufferUsages::STORAGE,
        })
    })
}

/// The view that reads all shadow maps, and one to draw each.
fn shadow_maps(d: &wgpu::Device, side: u32) -> (wgpu::TextureView, Vec<wgpu::TextureView>) {
    let texture = d.create_texture(&wgpu::TextureDescriptor {
        label: Some("shadow maps"),
        size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: CASCADES as u32 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let layers = (0..CASCADES as u32).map(|layer| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        })
    });
    (texture.create_view(&Default::default()), layers.collect())
}

/// A color as `Rgb9e5Ufloat`: nine bits for each part, and the exponent they share.
fn shared_exponent(color: [f32; 3]) -> [u8; 4] {
    let most = color.into_iter().fold(0.0, f32::max).clamp(1e-4, 60000.0);
    let exponent = most.log2().floor() as i32 + 1;
    let part = |light: f32| (light / 2f32.powi(exponent - 9)).round().clamp(0.0, 511.0) as u32;
    let [red, green, blue] = color.map(part);
    (red | green << 9 | blue << 18 | ((exponent + 15) as u32) << 27).to_le_bytes()
}

/// The light from the sky, from sunlit surfaces, and from what lamps shine on.
fn open_sky_textures(gpu: &Gpu, sky: &OpenSky) -> [wgpu::TextureView; 3] {
    let shares = |part: usize| sky.points.iter().map(|point| point[part]).collect();
    let lit = sky.lit_walls.points.iter().map(|&light| shared_exponent(light)).collect();
    [
        (sky.grid, shares(0), wgpu::TextureFormat::Rgba8Unorm),
        (sky.grid, shares(1), wgpu::TextureFormat::Rgba8Unorm),
        (sky.lit_walls.grid, lit, wgpu::TextureFormat::Rgb9e5Ufloat),
    ]
    .map(|(grid, mut points, format): (_, Vec<[u8; 4]>, _)| {
        let size = grid.size.max(glam::UVec3::ONE);
        points.resize(size.element_product() as usize, [0; 4]);
        space_texture(gpu, size, format, points.as_flattened())
    })
}

fn air_texture(gpu: &Gpu, grid: Option<&AirGrid>) -> wgpu::TextureView {
    let size =
        grid.map_or(glam::UVec3::ONE, |grid| grid.size * glam::UVec3::new(1, 1, AirGrid::GRIDS as u32));
    let texels = grid.map_or(&[[0; 4]][..], |grid| &grid.texels);
    space_texture(gpu, size, wgpu::TextureFormat::Rgba8Unorm, texels.as_flattened())
}

fn space_texture(
    gpu: &Gpu,
    size: glam::UVec3,
    format: wgpu::TextureFormat,
    texels: &[u8],
) -> wgpu::TextureView {
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("light in space"),
            size: wgpu::Extent3d { width: size.x, height: size.y, depth_or_array_layers: size.z },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        texels,
    );
    texture.create_view(&Default::default())
}

fn lightmap_texture(gpu: &Gpu, light: Option<&LightPictures>) -> wgpu::TextureView {
    let [width, height] = light.map_or([1; 2], |light| light.size);
    let dark = [0; 4 * LightPictures::LAYERS as usize];
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("lightmap"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: LightPictures::LAYERS },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        light.map_or(&dark, |light| &light.texels),
    );
    texture.create_view(&Default::default())
}

/// A picture of plain numbers instead of colors.
fn upload_numbers(gpu: &Gpu, texture: &Texture) -> Result<wgpu::TextureView> {
    let data = tex_data(texture, gpu.bc)?;
    let mips: Vec<&[u8]> = data.mips.iter().map(Vec::as_slice).collect();
    Ok(upload(gpu, data.format.remove_srgb_suffix(), [data.width, data.height], &mips))
}

fn upload_texture(gpu: &Gpu, texture: &Texture) -> Result<wgpu::TextureView> {
    let data = tex_data(texture, gpu.bc)?;
    let mips: Vec<&[u8]> = data.mips.iter().map(Vec::as_slice).collect();
    Ok(upload(gpu, data.format, [data.width, data.height], &mips))
}

fn upload(
    gpu: &Gpu,
    format: wgpu::TextureFormat,
    [width, height]: [u32; 2],
    mips: &[&[u8]],
) -> wgpu::TextureView {
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("sky"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &mips.concat(),
    );
    texture.create_view(&Default::default())
}
