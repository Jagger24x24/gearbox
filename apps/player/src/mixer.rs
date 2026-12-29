//! Plays recordings on top of each other. It knows nothing of the game or the speakers.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use anyhow::{Context, Result, ensure};

/// A recording in one channel.
pub struct Clip {
    samples: Vec<i16>,
    rate: u32,
}

impl Clip {
    /// Read an Ogg Vorbis file, or a WAV file of whole numbers.
    pub fn read(file: &[u8]) -> Result<Self> {
        if file.starts_with(b"OggS") {
            return Self::read_ogg(file);
        }
        ensure!(file.starts_with(b"RIFF") && file.get(8..12) == Some(b"WAVE"), "not a WAV file");
        let mut format = None;
        let mut rest = &file[12..];
        while let Some((head, body)) = rest.split_first_chunk::<8>() {
            let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            let chunk = &body[..size.min(body.len())];
            match &head[..4] {
                b"fmt " => format = Some(Format::read(chunk)?),
                b"data" => return format.context("WAV data without a format")?.clip(chunk),
                _ => {}
            }
            rest = body.get(size + size % 2..).unwrap_or_default();
        }
        anyhow::bail!("WAV file without data")
    }

    fn read_ogg(file: &[u8]) -> Result<Self> {
        let mut reader = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(file))?;
        let (rate, channels) = (reader.ident_hdr.audio_sample_rate, reader.ident_hdr.audio_channels.max(1));
        let mut samples = Vec::new();
        while let Some(packet) = reader.read_dec_packet_itl()? {
            let mix = |frame: &[i16]| {
                (frame.iter().map(|&s| i32::from(s)).sum::<i32>() / i32::from(channels)) as i16
            };
            samples.extend(packet.chunks_exact(channels.into()).map(mix));
        }
        ensure!(!samples.is_empty(), "empty Ogg file");
        Ok(Self { samples, rate })
    }

    fn at(&self, place: f64) -> f32 {
        let index = place as usize;
        let sample = |index: usize| f32::from(self.samples[index % self.samples.len()]) / 32768.0;
        let part = (place - index as f64) as f32;
        sample(index) * (1.0 - part) + sample(index + 1) * part
    }
}

struct Format {
    channels: usize,
    rate: u32,
    /// Bytes of one sample.
    width: usize,
}

impl Format {
    fn read(chunk: &[u8]) -> Result<Self> {
        ensure!(chunk.len() >= 16, "short WAV format");
        let half = |at: usize| u16::from_le_bytes([chunk[at], chunk[at + 1]]);
        let (kind, channels, bits) = (half(0), half(2) as usize, half(14) as usize);
        let rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        ensure!(kind == 1 && matches!(bits, 16 | 24), "WAV format {kind} with {bits} bits");
        ensure!((1..=8).contains(&channels) && rate > 0, "{channels} channels at {rate} Hz");
        Ok(Self { channels, rate, width: bits / 8 })
    }

    fn clip(self, data: &[u8]) -> Result<Clip> {
        // The two highest bytes of a sample are its value in 16 bits.
        let sample =
            |bytes: &[u8]| i32::from(i16::from_le_bytes([bytes[self.width - 2], bytes[self.width - 1]]));
        let mix = |frame: &[u8]| {
            (frame.chunks_exact(self.width).map(sample).sum::<i32>() / self.channels as i32) as i16
        };
        let samples: Vec<i16> = data.chunks_exact(self.width * self.channels).map(mix).collect();
        ensure!(!samples.is_empty(), "empty WAV file");
        Ok(Clip { samples, rate: self.rate })
    }
}

/// A recording that plays for as long as it is asked for.
#[derive(Clone)]
pub struct Loop {
    /// What it belongs to. The same recording can play for several things at once.
    pub source: u32,
    pub clip: Arc<Clip>,
    pub volume: f32,
    pub pitch: f32,
    /// How long the volume and the pitch take for 98% of a change, in seconds.
    pub glides: [f32; 2],
    /// It plays from its start to its end and then waits in silence.
    pub plays_once: bool,
}

impl Loop {
    /// One that follows changes quickly.
    pub fn new(source: u32, clip: &Arc<Clip>, volume: f32, pitch: f32) -> Self {
        Self { source, clip: clip.clone(), volume, pitch, glides: [QUICK; 2], plays_once: false }
    }
}

/// Just slow enough not to click.
pub const QUICK: f32 = 0.12;

struct Voice {
    clip: Arc<Clip>,
    place: f64,
    volume: f32,
    pitch: f32,
    /// What a loop glides to. A voice without it plays once.
    goal: Option<Goal>,
}

struct Goal {
    source: u32,
    volume: f32,
    pitch: f32,
    glides: [f32; 2],
    plays_once: bool,
}

/// The part of the way that a glide goes in one sample, by the game's rule.
fn step(glide: f32, rate: u32) -> f32 {
    /// What is left of a change after the time of its glide.
    const REST: f32 = 0.02;
    1.0 - REST.powf(1.0 / (glide * rate as f32))
}

/// Decoded music: the samples of the left and the right side.
pub type Piece = Vec<[i16; 2]>;

/// Music in two channels that is decoded while it plays.
pub struct Track {
    pieces: Receiver<Piece>,
    piece: Piece,
    rate: u32,
    place: f64,
    volume: f32,
    /// It gets quieter until it is gone.
    fades: bool,
    has_ended: bool,
}

impl Track {
    /// How long one piece of music takes to give way to another, in seconds.
    const FADE: f32 = 0.5;

    pub fn new(pieces: Receiver<Piece>, rate: u32) -> Self {
        Self { pieces, piece: Vec::new(), rate, place: 0.0, volume: 1.0, fades: false, has_ended: false }
    }

    fn next(&mut self, rate: u32) -> [f32; 2] {
        while self.place as usize >= self.piece.len() {
            match self.pieces.try_recv() {
                Ok(piece) => {
                    self.place -= self.piece.len() as f64;
                    self.piece = piece;
                }
                // The decoder is late. Wait for it in silence.
                Err(TryRecvError::Empty) => return [0.0; 2],
                Err(TryRecvError::Disconnected) => {
                    self.has_ended = true;
                    return [0.0; 2];
                }
            }
        }
        let index = self.place as usize;
        let part = (self.place - index as f64) as f32;
        let [from, to] = [self.piece[index], *self.piece.get(index + 1).unwrap_or(&self.piece[index])];
        self.place += f64::from(self.rate) / f64::from(rate);
        if self.fades {
            self.volume = (self.volume - 1.0 / (Self::FADE * rate as f32)).max(0.0);
        }
        std::array::from_fn(|side| {
            let sample = f32::from(from[side]) * (1.0 - part) + f32::from(to[side]) * part;
            sample / 32768.0 * self.volume
        })
    }
}

#[derive(Default)]
pub struct Mixer {
    voices: Vec<Voice>,
    tracks: Vec<Track>,
    pub music_volume: f32,
    volume: f32,
    /// The volume of the whole mix.
    pub master: f32,
    /// Where in its recording the last loop started, from 0 to 1.
    start: f64,
}

impl Mixer {
    const SILENT: f32 = 0.001;
    const MOST_VOICES: usize = 48;

    pub fn play(&mut self, clip: &Arc<Clip>, volume: f32, pitch: f32) {
        if self.voices.len() < Self::MOST_VOICES {
            self.voices.push(Voice { clip: clip.clone(), place: 0.0, volume, pitch, goal: None });
        }
    }

    /// Replace the loops. Those that stay go on where they are, and the others fade.
    pub fn set_loops(&mut self, loops: &[Loop]) {
        for voice in &mut self.voices {
            if let Some(goal) = &mut voice.goal {
                goal.volume = 0.0;
            }
        }
        for Loop { source, clip, volume, pitch, glides, plays_once } in loops.iter().cloned() {
            let goal = Some(Goal { source, volume, pitch, glides, plays_once });
            let playing = self.voices.iter_mut().find(|voice| {
                voice.goal.as_ref().is_some_and(|goal| goal.source == source)
                    && Arc::ptr_eq(&voice.clip, &clip)
            });
            match playing {
                Some(voice) => voice.goal = goal,
                None if plays_once => {
                    self.voices.push(Voice { clip, place: 0.0, volume, pitch, goal });
                }
                None if volume > Self::SILENT => {
                    // The golden ratio spreads the starts, so that two of the same do not play as one.
                    self.start = (self.start + 0.618_034).fract();
                    let place = self.start * clip.samples.len() as f64;
                    self.voices.push(Voice { clip, place, volume: 0.0, pitch, goal });
                }
                None => {}
            }
        }
    }

    pub fn start_track(&mut self, track: Track) {
        self.tracks.push(track);
    }

    pub fn fade_tracks(&mut self) {
        self.tracks.iter_mut().for_each(|track| track.fades = true);
    }

    /// Mix the next moment into interleaved `channels` at `rate` Hz.
    pub fn fill(&mut self, out: &mut [f32], channels: usize, rate: u32) {
        let quick = step(QUICK, rate);
        let glides: Vec<_> = self
            .voices
            .iter()
            .map(|voice| {
                voice.goal.as_ref().map_or([0.0; 2], |goal| goal.glides.map(|glide| step(glide, rate)))
            })
            .collect();
        for frame in out.chunks_mut(channels) {
            self.volume += (self.master - self.volume) * quick;
            let sum: f32 =
                self.voices.iter_mut().zip(&glides).map(|(voice, glides)| voice.next(rate, *glides)).sum();
            let mut music = [0.0; 2];
            for track in &mut self.tracks {
                let sides = track.next(rate);
                (music[0], music[1]) = (music[0] + sides[0], music[1] + sides[1]);
            }
            let [left, right] = music.map(|side| side * self.music_volume);
            for (channel, out) in frame.iter_mut().enumerate() {
                let music = match channel {
                    _ if channels == 1 => (left + right) / 2.0,
                    0 => left,
                    1 => right,
                    _ => 0.0,
                };
                // Loud moments bend instead of cracking.
                *out = ((sum + music) * self.volume).tanh();
            }
        }
        self.tracks.retain(|track| !track.has_ended && track.volume > 0.0);
        self.voices.retain(|voice| match &voice.goal {
            Some(goal) => goal.volume > Self::SILENT || voice.volume > Self::SILENT,
            None => voice.place < voice.clip.samples.len() as f64,
        });
    }
}

impl Voice {
    fn next(&mut self, rate: u32, glides: [f32; 2]) -> f32 {
        let length = self.clip.samples.len() as f64;
        let plays_once = self.goal.as_ref().is_none_or(|goal| goal.plays_once);
        if plays_once && self.place >= length - 1.0 {
            self.place = length;
            self.volume = self.goal.as_ref().map_or(0.0, |goal| goal.volume);
            return 0.0;
        }
        let sample = self.clip.at(self.place) * self.volume;
        self.place += f64::from(self.pitch) * f64::from(self.clip.rate) / f64::from(rate);
        if let Some(goal) = &self.goal {
            self.volume += (goal.volume - self.volume) * glides[0];
            self.pitch += (goal.pitch - self.pitch) * glides[1];
        }
        if !plays_once {
            self.place %= length;
        }
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 1000;

    fn wav(bits: u16, channels: u16, data: &[u8]) -> Vec<u8> {
        let mut file = b"RIFF\0\0\0\0WAVEJUNK\x03\0\0\0abc\0fmt \x10\0\0\0\x01\0".to_vec();
        file.extend(channels.to_le_bytes());
        file.extend(RATE.to_le_bytes());
        file.extend([0; 6]);
        file.extend(bits.to_le_bytes());
        file.extend(b"data");
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(data);
        file
    }

    fn steady(samples: usize) -> Arc<Clip> {
        Arc::new(Clip { samples: vec![16384; samples], rate: RATE })
    }

    #[test]
    fn recordings_of_both_widths_become_one_channel() {
        let stereo = Clip::read(&wav(16, 2, &[0, 0x40, 0, 0x20])).unwrap();
        assert_eq!(stereo.samples, [0x3000]);
        let deep = Clip::read(&wav(24, 1, &[9, 0, 0x40, 9, 0, 0xC0])).unwrap();
        assert_eq!(deep.samples, [0x4000, -0x4000]);
        assert!(Clip::read(&wav(8, 1, &[0])).is_err());
        assert!(Clip::read(b"RIFF").is_err());
    }

    #[test]
    fn music_keeps_its_sides_and_fades() {
        let (sender, pieces) = std::sync::mpsc::sync_channel(4);
        for _ in 0..3 {
            sender.send(vec![[16_384, -16_384]; 500]).unwrap();
        }
        drop(sender);
        let mut mixer = Mixer { master: 1.0, volume: 1.0, music_volume: 0.5, ..Mixer::default() };
        mixer.start_track(Track::new(pieces, RATE));
        let mut heard = vec![0.0f32; 400];
        mixer.fill(&mut heard, 2, RATE);
        let half = 0.25f32.tanh();
        assert!((heard[398] - half).abs() < 0.01 && (heard[399] + half).abs() < 0.01);
        mixer.fade_tracks();
        mixer.fill(&mut vec![0.0f32; 1200], 2, RATE);
        assert!(mixer.tracks.is_empty());
    }

    #[test]
    fn a_shot_ends_and_a_loop_goes_on_until_it_is_dropped() {
        let mut mixer = Mixer { master: 1.0, volume: 1.0, ..Mixer::default() };
        mixer.play(&steady(10), 1.0, 1.0);
        let mut out = [0.0_f32; 40];
        mixer.fill(&mut out, 2, RATE);
        assert!((out[0] - 0.5_f32.tanh()).abs() < 1e-3 && out[0] == out[1]);
        assert!(out[39] == 0.0 && mixer.voices.is_empty());

        let kept = Loop::new(0, &steady(10), 1.0, 1.0);
        mixer.set_loops(std::slice::from_ref(&kept));
        let mut out = [0.0_f32; 500];
        mixer.fill(&mut out, 1, RATE);
        assert!((out[499] - 0.5_f32.tanh()).abs() < 1e-3);
        mixer.set_loops(&[kept]);
        assert_eq!(mixer.voices.len(), 1);
        mixer.set_loops(&[]);
        mixer.fill(&mut out, 1, RATE);
        assert!(mixer.voices.is_empty() && out[499].abs() < 0.01);
    }

    #[test]
    fn a_glide_takes_its_time_and_sources_share_a_recording() {
        let clip = steady(10);
        let mut mixer = Mixer { master: 1.0, volume: 1.0, ..Mixer::default() };
        let slow = Loop { glides: [0.5; 2], ..Loop::new(1, &clip, 1.0, 1.0) };
        mixer.set_loops(&[slow.clone(), Loop { source: 2, ..slow }]);
        mixer.fill(&mut vec![0.0f32; 500], 1, RATE);
        assert_eq!(mixer.voices.len(), 2);
        assert!((mixer.voices[0].volume - 0.98).abs() < 1e-3);
    }

    #[test]
    fn a_loop_that_plays_once_waits_at_its_end() {
        let once = Loop { plays_once: true, ..Loop::new(1, &steady(10), 1.0, 1.0) };
        let mut mixer = Mixer { master: 1.0, volume: 1.0, ..Mixer::default() };
        let mut out = [0.0_f32; 40];
        for _ in 0..2 {
            mixer.set_loops(std::slice::from_ref(&once));
            mixer.fill(&mut out, 1, RATE);
        }
        assert!(mixer.voices.len() == 1 && out.iter().all(|sample| *sample == 0.0));
        mixer.set_loops(&[]);
        mixer.fill(&mut out, 1, RATE);
        assert!(mixer.voices.is_empty());
    }
}
