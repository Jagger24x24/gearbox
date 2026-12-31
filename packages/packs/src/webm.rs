//! The pictures of a WebM video, such as the one behind the game's home screen.

use std::time::Duration;

use anyhow::{Context, Result};

use crate::visual::{Texture, TextureData};

const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;
const CLUSTER_TIME: u32 = 0xE7;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_ADDITIONS: u32 = 0x75A1;
const BLOCK_MORE: u32 = 0xA6;
const BLOCK_ADDITIONAL: u32 = 0xA5;
/// Follows the three bytes of a VP8 key frame's tag.
const KEY_FRAME: [u8; 3] = [0x9D, 0x01, 0x2A];

/// Decode the first key frame. Only VP8 videos work, whose key frames are WebP pictures.
pub fn first_picture(name: &str, video: &[u8]) -> Result<Texture> {
    let frame = first_key_frame(video).with_context(|| format!("{name}: no VP8 picture"))?;
    let size = |at: usize| u32::from(u16::from_le_bytes([frame[at], frame[at + 1]]) & 0x3FFF);
    let (width, height) = (size(6), size(8));
    Ok(Texture {
        name: name.into(),
        full_width: width,
        width,
        height,
        data: TextureData::Encoded { format: image::ImageFormat::WebP, file: webp(frame) },
    })
}

/// A picture of a video, still encoded, and when it is shown.
pub struct Frame {
    pub time: Duration,
    pub data: Vec<u8>,
}

/// All VP8 pictures in order, from the first key frame on.
pub fn frames(video: &[u8]) -> Vec<Frame> {
    let mut frames = Frames::default();
    frames.collect(video);
    frames.found
}

/// How long a video is. The last picture stays for as long as the others do on average.
pub fn length(frames: &[Frame]) -> Option<Duration> {
    let last = frames.last()?.time;
    Some(last + last / (frames.len() as u32 - 1).max(1))
}

#[derive(Default)]
struct Frames {
    /// The number of the track with the pictures, for there may be sound too.
    track: Option<u64>,
    cluster_milliseconds: i64,
    found: Vec<Frame>,
}

impl Frames {
    fn collect(&mut self, mut data: &[u8]) {
        while let Some((id, body, rest)) = element(data) {
            match id {
                SEGMENT | CLUSTER | BLOCK_GROUP => self.collect(body),
                CLUSTER_TIME => {
                    self.cluster_milliseconds =
                        body.iter().fold(0, |time, &byte| time << 8 | i64::from(byte));
                }
                BLOCK | SIMPLE_BLOCK => _ = self.add(body),
                _ => {}
            }
            data = rest;
        }
    }

    fn add(&mut self, block: &[u8]) -> Option<()> {
        let (track, length) = number(block, true)?;
        let time = i16::from_be_bytes(block.get(length..length + 2)?.try_into().ok()?);
        let data = block.get(length + 3..)?;
        if self.track.is_none() && is_key_frame(data) {
            self.track = Some(track);
        }
        if self.track == Some(track) {
            let milliseconds = (self.cluster_milliseconds + i64::from(time)).max(0) as u64;
            self.found.push(Frame { time: Duration::from_millis(milliseconds), data: data.to_vec() });
        }
        Some(())
    }
}

/// How opaque a video is where it is most visible: its transparency is a gray video beside it.
/// Only its key frames are read, so what fades in may be fainter than it gets. That is made up for.
pub fn opacity(video: &[u8]) -> Result<image::GrayImage> {
    let (_, mut picture) = most_visible(video)?;
    let most = u32::from(brightest(&picture).max(1));
    picture.pixels_mut().for_each(|pixel| pixel.0[0] = (u32::from(pixel.0[0]) * 255 / most) as u8);
    Ok(picture)
}

fn brightest(picture: &image::GrayImage) -> u8 {
    picture.pixels().map(|pixel| pixel.0[0]).max().unwrap_or(0)
}

/// The key frame of the transparency that shows most, and its picture.
fn most_visible(video: &[u8]) -> Result<(&[u8], image::GrayImage)> {
    let mut frames = Vec::new();
    collect_opacity(video, &mut frames);
    let pictures = frames.into_iter().map(|frame| {
        let picture = image::load_from_memory_with_format(&webp(frame), image::ImageFormat::WebP)?;
        Ok((frame, picture.to_luma8()))
    });
    let pictures = pictures.collect::<Result<Vec<_>>>()?;
    pictures.into_iter().max_by_key(|(_, picture)| brightest(picture)).context("the video is not transparent")
}

/// A video of only what [`first_picture`] and [`opacity`] read.
pub fn still(video: &[u8]) -> Option<Vec<u8>> {
    let element = |id: u32, body: &[u8]| {
        let id: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|&byte| byte == 0).collect();
        // The marker of a size that takes eight bytes.
        [&id[..], &(body.len() as u64 | 1 << 56).to_be_bytes(), body].concat()
    };
    // The number of the track, a time of zero and no flags.
    let mut group = element(BLOCK, &[&[0x81, 0, 0, 0], first_key_frame(video)?].concat());
    if let Ok((frame, _)) = most_visible(video) {
        let more = element(BLOCK_MORE, &element(BLOCK_ADDITIONAL, frame));
        group.extend(element(BLOCK_ADDITIONS, &more));
    }
    Some(element(SEGMENT, &element(CLUSTER, &element(BLOCK_GROUP, &group))))
}

fn collect_opacity<'a>(mut data: &'a [u8], frames: &mut Vec<&'a [u8]>) {
    while let Some((id, body, rest)) = element(data) {
        match id {
            SEGMENT | CLUSTER | BLOCK_GROUP | BLOCK_ADDITIONS | BLOCK_MORE => collect_opacity(body, frames),
            BLOCK_ADDITIONAL if is_key_frame(body) => frames.push(body),
            _ => {}
        }
        data = rest;
    }
}

fn webp(frame: &[u8]) -> Vec<u8> {
    let padding = frame.len() % 2;
    let mut file = b"RIFF".to_vec();
    file.extend((12 + frame.len() as u32 + padding as u32).to_le_bytes());
    file.extend(b"WEBPVP8 ");
    file.extend((frame.len() as u32).to_le_bytes());
    file.extend(frame);
    file.resize(file.len() + padding, 0);
    file
}

fn first_key_frame(mut data: &[u8]) -> Option<&[u8]> {
    while let Some((id, body, rest)) = element(data) {
        let found = match id {
            SEGMENT | CLUSTER | BLOCK_GROUP => first_key_frame(body),
            BLOCK | SIMPLE_BLOCK => key_frame(body),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
        data = rest;
    }
    None
}

/// A block starts with its track's number, a time of two bytes and flags.
fn key_frame(block: &[u8]) -> Option<&[u8]> {
    let (_, length) = number(block, true)?;
    let frame = block.get(length + 3..)?;
    is_key_frame(frame).then_some(frame)
}

fn is_key_frame(frame: &[u8]) -> bool {
    frame.len() > 10 && frame[3..6] == KEY_FRAME
}

/// The next element's id and content, and what follows it.
fn element(data: &[u8]) -> Option<(u32, &[u8], &[u8])> {
    let (id, id_length) = number(data, false)?;
    let (size, size_length) = number(&data[id_length..], true)?;
    let body = &data[id_length + size_length..];
    // Live recordings leave the size open, with all its bits set.
    let open = size == (1 << (7 * size_length)) - 1;
    let end = if open { body.len() } else { body.len().min(usize::try_from(size).ok()?) };
    Some((u32::try_from(id).ok()?, &body[..end], &body[end..]))
}

/// A number whose leading zero bits tell its length in bytes.
fn number(data: &[u8], drop_marker: bool) -> Option<(u64, usize)> {
    let first = *data.first()?;
    let length = first.leading_zeros() as usize + 1;
    let bytes = data.get(..length)?;
    let value = bytes.iter().fold(0, |value, &byte| value << 8 | u64::from(byte));
    Some((if drop_marker { value & !(1 << (7 * length)) } else { value }, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized(id: &[u8], body: &[u8]) -> Vec<u8> {
        [id, &[0x40, body.len() as u8], body].concat()
    }

    #[test]
    fn the_first_vp8_key_frame_becomes_a_webp_file() {
        let mut frame = vec![0x10, 0, 0, 0x9D, 0x01, 0x2A, 0x80, 0x07, 0x38, 0x04];
        frame.extend([7; 5]);
        let block = |payload: &[u8]| sized(&[0xA3], &[&[0x81, 0, 0, 0x80], payload].concat());
        let cluster = [block(&[1; 20]), block(&frame)].concat();
        // The segment's size is open.
        let video = [
            sized(&[0x1A, 0x45, 0xDF, 0xA3], &[0; 4]),
            vec![0x18, 0x53, 0x80, 0x67, 0xFF],
            sized(&[0x1F, 0x43, 0xB6, 0x75], &cluster),
        ]
        .concat();
        let picture = first_picture("menu", &video).unwrap();
        assert_eq!((picture.width, picture.height), (1920, 1080));
        let TextureData::Encoded { file, .. } = picture.data else { panic!("not a file") };
        assert_eq!(file.len() % 2, 0);
        assert_eq!(&file[20..35], frame);
        assert!(first_picture("menu", &video[..20]).is_err());
    }

    #[test]
    fn the_frames_of_the_picture_track_keep_their_times() {
        let key = [0x10, 0, 0, 0x9D, 0x01, 0x2A, 0x80, 0x07, 0x38, 0x04, 7];
        let block = |track: u8, time: u8, payload: &[u8]| {
            sized(&[0xA3], &[&[0x80 | track, 0, time, 0], payload].concat())
        };
        let cluster = [
            sized(&[0xE7], &[1, 0]),
            block(2, 0, &[9; 4]),
            block(1, 0, &key),
            block(2, 5, &[9; 4]),
            block(1, 17, &[3; 4]),
        ]
        .concat();
        let frames = frames(&sized(&[0x1F, 0x43, 0xB6, 0x75], &cluster));
        let times: Vec<_> = frames.iter().map(|frame| frame.time.as_millis()).collect();
        assert_eq!(times, [256, 273]);
        assert_eq!(frames[1].data, [3; 4]);
    }
}
