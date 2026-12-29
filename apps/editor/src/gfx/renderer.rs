use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use gearbox_render::renderer::{self as core, COLOR, Gpu, Job, View, record};

use super::compositor::{ImageReadback, Nv12Pass, SurfaceRing};
use super::mesh::DrawList;

const COLOR_RAW: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

pub fn metal_gpu() -> Result<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    Gpu::new(&instance, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Composite {
    Surface,
    Image,
}

pub enum Output {
    Surface(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
    Image(Arc<gpui::RenderImage>),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTimes {
    pub encode_us: f32,
    pub wait_us: f32,
    pub gpu_scene_us: Option<f32>,
    pub gpu_composite_us: Option<f32>,
    pub readback_us: f32,
    pub triangles: u64,
    pub skipped: bool,
    pub pending: bool,
}

struct Targets {
    size: [u32; 2],
    resolve: wgpu::Texture,
    resolve_view: wgpu::TextureView,
    resolve_raw: wgpu::TextureView,
}

struct Timestamps {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    period_ns: f32,
}

/// The shared scene renderer, composited into the GPUI window.
pub struct Renderer {
    scene: core::Renderer,
    targets: Option<Targets>,
    pub composite: Composite,
    ring: Option<SurfaceRing>,
    readback: Option<ImageReadback>,
    nv12: Nv12Pass,
    timestamps: Option<Timestamps>,
    pub pipelined: bool,
    seq: u64,
    done: Arc<std::sync::atomic::AtomicU64>,
    slot_seq: Vec<u64>,
    worker: Option<Worker>,
}

impl Deref for Renderer {
    type Target = core::Renderer;

    fn deref(&self) -> &core::Renderer {
        &self.scene
    }
}

impl DerefMut for Renderer {
    fn deref_mut(&mut self) -> &mut core::Renderer {
        &mut self.scene
    }
}

impl Renderer {
    pub fn new(gpu: Gpu, composite: Composite, sky: [u8; 3]) -> Self {
        let d = &gpu.device;
        let timestamps = gpu.timestamps.then(|| Timestamps {
            set: d.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 4,
            }),
            resolve: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ts resolve"),
                size: 32,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            read: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ts read"),
                size: 32,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            period_ns: gpu.queue.get_timestamp_period(),
        });
        Self {
            nv12: Nv12Pass::new(d),
            targets: None,
            composite,
            ring: None,
            readback: None,
            timestamps,
            pipelined: false,
            seq: 0,
            done: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            slot_seq: Vec::new(),
            worker: None,
            scene: core::Renderer::new(gpu, sky),
        }
    }

    pub fn latest(&mut self) -> (Option<Output>, bool) {
        self.progress();
        let pending = self.done.load(std::sync::atomic::Ordering::Acquire) < self.seq;
        (self.newest_done(), pending)
    }

    fn progress(&self) {
        let _ = self.gpu.device.poll(wgpu::PollType::Poll);
    }

    fn newest_done(&self) -> Option<Output> {
        let done = self.done.load(std::sync::atomic::Ordering::Acquire);
        let ring = self.ring.as_ref()?;
        let (i, _) = self
            .slot_seq
            .iter()
            .enumerate()
            .filter(|(_, s)| **s != 0 && **s <= done)
            .max_by_key(|(_, s)| **s)?;
        Some(Output::Surface(ring.slot(i).buffer.clone()))
    }

    fn ensure_targets(&mut self, size: [u32; 2]) -> Result<()> {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return Ok(());
        }
        let d = &self.scene.gpu.device;
        let resolve = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("resolve"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[COLOR_RAW],
            texture_binding_view_dimension: None,
        });
        self.targets = Some(Targets {
            size,
            resolve_view: resolve.create_view(&Default::default()),
            resolve_raw: resolve
                .create_view(&wgpu::TextureViewDescriptor { format: Some(COLOR_RAW), ..Default::default() }),
            resolve,
        });
        match self.composite {
            Composite::Surface => {
                d.poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let ring = SurfaceRing::new(d, size)?;
                self.slot_seq = vec![0; ring.len()];
                self.ring = Some(ring);
            }
            Composite::Image => self.readback = Some(ImageReadback::new(d, size)),
        }
        Ok(())
    }

    pub fn render(&mut self, size: [u32; 2], view: &View, draw: &DrawList) -> Result<(Output, FrameTimes)> {
        let t0 = Instant::now();
        let size = [size[0].clamp(2, 8192) & !1, size[1].clamp(2, 8192) & !1];
        self.sync_worker();
        self.ensure_targets(size)?;
        let mut times = FrameTimes::default();
        let pipelined = self.pipelined && self.composite == Composite::Surface;
        if pipelined {
            use std::sync::atomic::Ordering;
            self.progress();
            let done = self.done.load(Ordering::Acquire);
            if self.seq.saturating_sub(done) >= 2
                && let Some(out) = self.newest_done()
            {
                times.encode_us = t0.elapsed().as_secs_f32() * 1e6;
                times.skipped = true;
                times.pending = true;
                return Ok((out, times));
            }
        }
        let t = self.targets.as_ref().unwrap();
        let job = self.scene.prepare(size, view, draw, &t.resolve_view);
        times.triangles = job.triangles;
        if pipelined {
            let raw_view = t.resolve_raw.clone();
            let (i, slot) = self.ring.as_mut().unwrap().advance();
            let planes = (slot.y.clone(), slot.cbcr.clone());
            self.seq += 1;
            self.slot_seq[i] = self.seq;
            let seq = self.seq;
            self.worker().send(Submit { job, raw: raw_view, planes, seq });
            times.encode_us = t0.elapsed().as_secs_f32() * 1e6;
            let out = match self.newest_done() {
                Some(o) => o,
                None => {
                    let tw = Instant::now();
                    self.sync_worker();
                    self.gpu
                        .device
                        .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
                        .map_err(|e| anyhow::anyhow!("{e}"))?;
                    self.done.fetch_max(self.seq, std::sync::atomic::Ordering::AcqRel);
                    times.wait_us = tw.elapsed().as_secs_f32() * 1e6;
                    self.newest_done().context("no completed frame")?
                }
            };
            times.pending = self.done.load(std::sync::atomic::Ordering::Acquire) < self.seq;
            return Ok((out, times));
        }
        let (d, q) = (&self.scene.gpu.device, &self.scene.gpu.queue);
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        record(&mut enc, &job, self.timestamps.as_ref().map(|ts| &ts.set));
        let output_slot = match self.composite {
            Composite::Surface => {
                let (i, slot) = self.ring.as_mut().unwrap().advance();
                self.nv12.encode(
                    d,
                    &mut enc,
                    &t.resolve_raw,
                    (&slot.y, &slot.cbcr),
                    self.timestamps.as_ref().map(|ts| (&ts.set, 2)),
                );
                self.seq += 1;
                self.slot_seq[i] = self.seq;
                Some(slot.buffer.clone())
            }
            Composite::Image => {
                self.readback.as_ref().unwrap().encode(&mut enc, &t.resolve);
                None
            }
        };
        if let Some(ts) = self.timestamps.as_ref() {
            let n = if output_slot.is_some() { 4 } else { 2 };
            enc.resolve_query_set(&ts.set, 0..n, &ts.resolve, 0);
            enc.copy_buffer_to_buffer(&ts.resolve, 0, &ts.read, 0, 32);
        }
        q.submit(Some(enc.finish()));
        if let Some(ts) = self.timestamps.as_ref() {
            ts.read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        }
        times.encode_us = t0.elapsed().as_secs_f32() * 1e6;
        let tw = Instant::now();
        d.poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        times.wait_us = tw.elapsed().as_secs_f32() * 1e6;
        if let Some(ts) = self.timestamps.as_ref() {
            {
                let v = ts.read.slice(..).get_mapped_range().map_err(|e| anyhow::anyhow!("{e:?}"))?;
                let t: &[u64] = bytemuck::cast_slice(&v);
                let us = |a: u64, b: u64| b.saturating_sub(a) as f32 * ts.period_ns / 1000.0;
                times.gpu_scene_us = Some(us(t[0], t[1]));
                if output_slot.is_some() {
                    times.gpu_composite_us = Some(us(t[2], t[3]));
                }
            }
            ts.read.unmap();
        }
        let out = match output_slot {
            Some(b) => Output::Surface(b),
            None => {
                let tr = Instant::now();
                let img = self.readback.as_ref().unwrap().read(d)?;
                times.readback_us = tr.elapsed().as_secs_f32() * 1e6;
                Output::Image(img)
            }
        };
        Ok((out, times))
    }

    fn worker(&mut self) -> &Worker {
        if self.worker.is_none() {
            self.worker = Some(Worker::spawn(
                self.gpu.device.clone(),
                self.gpu.queue.clone(),
                self.nv12.clone(),
                self.done.clone(),
            ));
        }
        self.worker.as_ref().unwrap()
    }

    fn sync_worker(&mut self) {
        if let Some(w) = &self.worker {
            w.wait();
        }
    }
}

struct Submit {
    job: Job,
    raw: wgpu::TextureView,
    planes: (wgpu::TextureView, wgpu::TextureView),
    seq: u64,
}

struct Worker {
    tx: std::sync::mpsc::Sender<Submit>,
    busy: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
}

impl Worker {
    fn spawn(
        d: wgpu::Device,
        q: wgpu::Queue,
        nv12: Nv12Pass,
        done: Arc<std::sync::atomic::AtomicU64>,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Submit>();
        let busy = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let state = busy.clone();
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                while let Ok(s) = rx.recv() {
                    let mut enc =
                        d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
                    record(&mut enc, &s.job, None);
                    nv12.encode(&d, &mut enc, &s.raw, (&s.planes.0, &s.planes.1), None);
                    q.submit(Some(enc.finish()));
                    let (done, seq) = (done.clone(), s.seq);
                    q.on_submitted_work_done(move || {
                        done.fetch_max(seq, std::sync::atomic::Ordering::AcqRel);
                    });
                    drop(s.job);
                    let (m, cv) = &*state;
                    *m.lock().unwrap() = false;
                    cv.notify_all();
                }
            })
            .expect("spawning the render thread");
        Self { tx, busy }
    }

    fn send(&self, s: Submit) {
        *self.busy.0.lock().unwrap() = true;
        let _ = self.tx.send(s);
    }

    fn wait(&self) {
        let (m, cv) = &*self.busy;
        drop(cv.wait_while(m.lock().unwrap(), |b| *b).unwrap());
    }
}
