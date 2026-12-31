//! How much light reaches the corners in the picture, which the scene's shader reads.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec4Swizzles};

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// With the exact depth, from which the water finds how what is in it lies.
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;

/// `Eye` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Eye {
    pub corner: [f32; 4],
    pub across: [f32; 4],
    pub down: [f32; 4],
    depth: [f32; 4],
}

impl Eye {
    pub fn new(view_proj: Mat4) -> Self {
        let inverse = view_proj.inverse();
        // The point at a place in the picture, moved along its ray to depth 1.
        let at = |x: f32, y: f32| (inverse * glam::vec4(x, y, 0.5, 1.0)).xyz();
        let corner = at(-1.0, 1.0);
        Self {
            corner: corner.extend(0.0).into(),
            across: (at(1.0, 1.0) - corner).extend(0.0).into(),
            down: (at(-1.0, -1.0) - corner).extend(0.0).into(),
            depth: [inverse.z_axis.w, inverse.w_axis.w, 0.0, 0.0],
        }
    }
}

/// The steps from the depth of the picture to the light in its corners.
pub struct Corners {
    uniform: wgpu::Buffer,
    steps: [wgpu::RenderPipeline; 4],
    /// Only takes the depth along, as if all light reached every corner.
    open: wgpu::RenderPipeline,
}

/// The pictures of one size.
pub struct CornerTargets {
    binds: [wgpu::BindGroup; 4],
    open_bind: wgpu::BindGroup,
    targets: [wgpu::TextureView; 4],
}

#[derive(Clone)]
pub struct CornersJob {
    steps: Vec<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::TextureView)>,
}

impl Corners {
    /// For depths with so many samples in each pixel.
    pub fn new(d: &wgpu::Device, samples: u32) -> Self {
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("corners"),
            source: wgpu::ShaderSource::Wgsl(shader_source(samples).into()),
        });
        let step = |entry, format: wgpu::TextureFormat| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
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
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            uniform: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("corners"),
                size: size_of::<Eye>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            steps: [
                step("fs_depth", DEPTH),
                step("fs_corners", LIGHT),
                step("fs_blur_across", LIGHT),
                step("fs_blur_down", LIGHT),
            ],
            open: step("fs_open", LIGHT),
        }
    }

    pub fn targets(&self, d: &wgpu::Device, size: [u32; 2], depth: &wgpu::TextureView) -> CornerTargets {
        let targets = [DEPTH, LIGHT, LIGHT, LIGHT]
            .map(|format| target(d, size, format, wgpu::TextureUsages::RENDER_ATTACHMENT));
        let eye = wgpu::BindGroupEntry { binding: 0, resource: self.uniform.as_entire_binding() };
        let read = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let bind = |step: &wgpu::RenderPipeline, entries: &[wgpu::BindGroupEntry<'_>]| {
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("corners"),
                layout: &step.get_bind_group_layout(0),
                entries,
            })
        };
        let binds = [
            bind(&self.steps[0], &[eye.clone(), read(1, depth)]),
            bind(&self.steps[1], &[eye, read(2, &targets[0])]),
            bind(&self.steps[2], &[read(2, &targets[1])]),
            bind(&self.steps[3], &[read(2, &targets[2])]),
        ];
        let open_bind = bind(&self.open, &[read(2, &targets[0])]);
        CornerTargets { binds, open_bind, targets }
    }

    /// Find the corners of a picture, or only its depth unless it `shades` them. `view_proj` has the eye at
    /// the origin.
    pub fn job(&self, q: &wgpu::Queue, targets: &CornerTargets, view_proj: Mat4, shades: bool) -> CornersJob {
        q.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&Eye::new(view_proj)));
        let step = |i: usize| (self.steps[i].clone(), targets.binds[i].clone(), targets.targets[i].clone());
        if shades {
            return CornersJob { steps: (0..4).map(step).collect() };
        }
        let open = (self.open.clone(), targets.open_bind.clone(), targets.targets[3].clone());
        CornersJob { steps: vec![step(0), open] }
    }
}

impl CornerTargets {
    /// The depth of the picture, in metres.
    pub fn depth(&self) -> &wgpu::TextureView {
        &self.targets[0]
    }

    /// The share of the light, and the depth it is for.
    pub fn light(&self) -> &wgpu::TextureView {
        &self.targets[3]
    }
}

impl CornersJob {
    pub fn record(&self, enc: &mut wgpu::CommandEncoder) {
        for (pipeline, bind, target) in &self.steps {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("corners"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// The shader for depths with so many samples in each pixel.
fn shader_source(samples: u32) -> String {
    let source = include_str!("corners.wgsl");
    if samples > 1 {
        source.into()
    } else {
        source.replace("texture_depth_multisampled_2d", "texture_depth_2d")
    }
}

/// What stands for the light in corners where nobody looked for them: a depth where nothing is.
pub fn no_corners(d: &wgpu::Device) -> wgpu::TextureView {
    blank(d, LIGHT)
}

/// A black picture of one pixel, in place of one that is not there.
pub fn blank(d: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::TextureView {
    target(d, [1, 1], format, wgpu::TextureUsages::empty())
}

fn target(
    d: &wgpu::Device,
    [width, height]: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
    let texture = d.create_texture(&wgpu::TextureDescriptor {
        label: Some("corners"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;

    #[test]
    fn depth_and_place_come_back_from_the_picture() {
        let view =
            glam::camera::rh::view::look_to_mat4(Vec3::ZERO, Vec3::new(0.3, -0.2, 1.0).normalize(), Vec3::Y);
        let view_proj = glam::camera::rh::proj::directx::perspective_infinite_reverse(1.2, 1.7, 0.1) * view;
        let eye = Eye::new(view_proj);
        let point = Vec3::new(2.0, -3.0, 14.0);
        let clip = view_proj * point.extend(1.0);
        let depth = 1.0 / (eye.depth[0] * clip.z / clip.w + eye.depth[1]);
        assert!((depth - clip.w).abs() < 1e-3);
        let along = |way: [f32; 4]| glam::Vec4::from(way).xyz();
        let share = (clip.xy() / clip.w * glam::vec2(0.5, -0.5)) + 0.5;
        let ray = along(eye.corner) + share.x * along(eye.across) + share.y * along(eye.down);
        assert!((ray * depth - point).length() < 1e-2);
    }
}
