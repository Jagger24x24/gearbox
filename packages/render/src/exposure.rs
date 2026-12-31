//! The exposure, which follows how bright the picture is, as the eyes of the game do.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

const KEYS: usize = 16;

/// How a mood wants its pictures exposed.
#[derive(Clone, Debug, Default)]
pub struct ExposureCurve {
    /// Average light and the brightness to show it at.
    pub keys: Vec<[f32; 2]>,
    /// The least and the most exposure.
    pub limits: [f32; 2],
    /// Seconds until half of a change is made.
    pub half_time: f32,
}

/// `Curve` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    keys: [[f32; 4]; KEYS],
    limits: [f32; 4],
}

impl Uniform {
    fn new(curve: &ExposureCurve, seconds: f32) -> Self {
        let last = curve.keys.last().copied().unwrap_or([1.0, 1.0]);
        let share = 1.0 - (-seconds / curve.half_time.max(1e-3)).exp2();
        Self {
            keys: std::array::from_fn(|i| {
                let [light, brightness] = curve.keys.get(i).copied().unwrap_or(last);
                [light, brightness, 0.0, 0.0]
            }),
            limits: [curve.limits[0], curve.limits[1], share, 0.0],
        }
    }
}

pub struct Meter {
    /// For pictures with more than one sample in a pixel, and for those without.
    pipelines: [wgpu::ComputePipeline; 2],
    uniform: wgpu::Buffer,
    /// The exposure, which the scene's shader reads.
    pub exposure: wgpu::Buffer,
}

/// Measures one picture. See [`Meter::job`].
pub struct MeterJob {
    pipeline: wgpu::ComputePipeline,
    bind: wgpu::BindGroup,
}

impl Meter {
    pub fn new(d: &wgpu::Device) -> Self {
        let pipelines = shader_sources().map(|source| {
            let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("exposure"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("exposure"),
                layout: None,
                module: &shader,
                entry_point: Some("measure"),
                compilation_options: Default::default(),
                cache: None,
            })
        });
        let uniform = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("exposure curve"),
            size: std::mem::size_of::<Uniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let exposure = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("exposure"),
            contents: bytemuck::bytes_of(&[1.0f32, 0.0]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        Self { pipelines, uniform, exposure }
    }

    /// Start over with a guess, until the first picture is measured.
    pub fn restart(&self, q: &wgpu::Queue, guess: f32) {
        q.write_buffer(&self.exposure, 0, bytemuck::bytes_of(&[guess, 0.0]));
    }

    /// Measure `picture`, which has so many samples in each pixel and is drawn `seconds` after the one before.
    pub fn job(
        &self,
        d: &wgpu::Device,
        q: &wgpu::Queue,
        picture: &wgpu::TextureView,
        samples: u32,
        curve: &ExposureCurve,
        seconds: f32,
    ) -> MeterJob {
        q.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&Uniform::new(curve, seconds)));
        let pipeline = &self.pipelines[usize::from(samples == 1)];
        let resources = [
            wgpu::BindingResource::TextureView(picture),
            self.exposure.as_entire_binding(),
            self.uniform.as_entire_binding(),
        ];
        let entries: Vec<_> = (0u32..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("exposure"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        MeterJob { pipeline: pipeline.clone(), bind }
    }
}

/// The shader for pictures with more than one sample in a pixel, and for those without.
fn shader_sources() -> [String; 2] {
    let source = include_str!("exposure.wgsl");
    [source.into(), source.replace("texture_multisampled_2d", "texture_2d")]
}

impl MeterJob {
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("exposure"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_of_a_change_is_made_in_the_half_time() {
        let curve = ExposureCurve { keys: vec![[0.1, 0.1], [0.5, 0.4]], limits: [0.25, 1.0], half_time: 0.3 };
        let uniform = Uniform::new(&curve, 0.3);
        assert!((uniform.limits[2] - 0.5).abs() < 1e-6);
        assert_eq!(uniform.keys[1][..2], [0.5, 0.4]);
        assert_eq!(uniform.keys[15], uniform.keys[1]);
    }

    #[test]
    fn the_shader_is_valid() {
        use wgpu::naga::{front::wgsl, valid};
        for source in shader_sources() {
            let module = wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
            valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        }
    }
}
