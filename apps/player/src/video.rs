//! The video behind the menus, decoded on a thread of its own.

use gearbox_platform::thread;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use gearbox_packs::webm::Frame;
use gearbox_render::renderer::Gpu;
use vp8_decoder::{Decoder, Picture};

/// How many pictures wait decoded, at 8 MB each.
const AHEAD: usize = 2;
/// The longest step of the video, for when the menus were away for a while.
const LONGEST_STEP: f32 = 0.1;

pub struct Video {
    pictures: Receiver<Decoded>,
    next: Option<Decoded>,
    time: Duration,
    texture: Option<wgpu::Texture>,
}

struct Decoded {
    time: Duration,
    size: [u32; 2],
    pixels: Vec<u8>,
}

impl Video {
    /// Play these pictures over and over.
    pub fn start(frames: Vec<Frame>) -> Self {
        let (send, pictures) = sync_channel(AHEAD);
        thread::spawn(move || decode(&frames, &send));
        Self { pictures, next: None, time: Duration::ZERO, texture: None }
    }

    /// Go on to the picture for now. A texture that wasn't used before goes to `show`.
    pub fn play(&mut self, gpu: &Gpu, seconds: f32, show: impl FnOnce(&wgpu::Texture)) {
        if let Some(picture) = self.advance(seconds) {
            self.show(gpu, show, &picture);
        }
    }

    /// The newest picture that is due.
    fn advance(&mut self, seconds: f32) -> Option<Decoded> {
        // Without a next picture the decoder is late, so the video waits for it.
        if self.next.is_some() {
            self.time += Duration::from_secs_f32(seconds.clamp(0.0, LONGEST_STEP));
        }
        let mut due = None;
        loop {
            self.next = self.next.take().or_else(|| self.pictures.try_recv().ok());
            let Some(picture) = self.next.take_if(|picture| picture.time <= self.time) else { return due };
            due = Some(picture);
        }
    }

    fn show(&mut self, gpu: &Gpu, show: impl FnOnce(&wgpu::Texture), picture: &Decoded) {
        let [width, height] = picture.size;
        let texture = self.texture.take_if(|texture| [texture.width(), texture.height()] == picture.size);
        let texture = texture.unwrap_or_else(|| {
            let texture = new_texture(gpu, picture.size);
            show(&texture);
            texture
        });
        gpu.queue.write_texture(
            texture.as_image_copy(),
            &picture.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            texture.size(),
        );
        self.texture = Some(texture);
    }
}

fn new_texture(gpu: &Gpu, [width, height]: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("video"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// Decode the video again and again, until nobody watches.
fn decode(frames: &[Frame], send: &SyncSender<Decoded>) {
    let Some(last) = frames.last() else { return };
    // The last picture stays for as long as the others do on average.
    let length = last.time + last.time / (frames.len() as u32 - 1).max(1);
    let mut start = Duration::ZERO;
    let mut works = true;
    while works && !length.is_zero() {
        works = false;
        let mut decoder = Decoder::new();
        for frame in frames {
            // A broken picture is skipped, up to the next key frame.
            let Ok(Some(picture)) = decoder.decode(&frame.data) else { continue };
            works = true;
            let decoded = Decoded {
                time: start + frame.time,
                size: [picture.width, picture.height],
                pixels: rgba(&picture),
            };
            if send.send(decoded).is_err() {
                return;
            }
        }
        start += length;
    }
}

/// Convert brightness and two color differences to red, green and blue, in 1/256ths. These are
/// the numbers of BT.601, the only color space of VP8.
fn rgba(picture: &Picture<'_>) -> Vec<u8> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let mut pixels = vec![255; width * height * 4];
    for (row, line) in pixels.chunks_exact_mut(width * 4).enumerate() {
        let luma = &picture.y[row * picture.y_stride..][..width];
        let chroma = row / 2 * picture.uv_stride;
        let (blue, red) = (&picture.u[chroma..], &picture.v[chroma..]);
        for (x, (pixel, &luma)) in line.as_chunks_mut::<4>().0.iter_mut().zip(luma).enumerate() {
            let y = 298 * (i32::from(luma) - 16) + 128;
            let (u, v) = (i32::from(blue[x / 2]) - 128, i32::from(red[x / 2]) - 128);
            pixel[0] = ((y + 409 * v) >> 8).clamp(0, 255) as u8;
            pixel[1] = ((y - 100 * u - 208 * v) >> 8).clamp(0, 255) as u8;
            pixel[2] = ((y + 516 * u) >> 8).clamp(0, 255) as u8;
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_come_out_of_brightness_and_differences() {
        let color = |y: u8, u: u8, v: u8| {
            let data = [y, y, y, y, u, v];
            rgba(&Picture::from_i420(&data, 2, 2).unwrap())[..4].to_vec()
        };
        assert_eq!(color(16, 128, 128), [0, 0, 0, 255]);
        assert_eq!(color(235, 128, 128), [255, 255, 255, 255]);
        let red = color(81, 90, 240);
        assert!(red[0] > 250 && red[1] < 5 && red[2] < 5, "{red:?}");
    }

    #[test]
    fn late_pictures_hold_the_video_and_due_ones_are_skipped() {
        let (send, pictures) = sync_channel(4);
        let mut video = Video { pictures, next: None, time: Duration::ZERO, texture: None };
        let picture = |milliseconds| Decoded {
            time: Duration::from_millis(milliseconds),
            size: [2; 2],
            pixels: Vec::new(),
        };
        assert!(video.advance(0.05).is_none());
        for time in [0, 17, 33, 50] {
            send.send(picture(time)).unwrap();
        }
        assert_eq!(video.advance(0.05).unwrap().time.as_millis(), 0);
        assert_eq!(video.advance(0.04).unwrap().time.as_millis(), 33);
        assert!(video.advance(0.001).is_none());
    }
}
