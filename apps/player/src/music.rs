//! The game's music: one piece after the other, decoded while it plays.

use gearbox_platform::thread;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Result, ensure};
use gearbox_packs::install::Game as Install;
use gearbox_packs::packs::PackSet;
use lewton::inside_ogg::OggStreamReader;

use crate::mixer::{Mixer, Piece, Track};

const FOLDER: &str = "Media\\Musics";
/// Pieces decoded ahead, about two seconds.
const AHEAD: usize = 100;

/// Where the player is, which decides what plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scene {
    Silence,
    Menu,
    /// One recording, by its path.
    Recording(String),
    Race {
        environment: &'static str,
        time_of_day: &'static str,
    },
}

impl Scene {
    fn pieces(&self, packs: &PackSet) -> Vec<String> {
        match self {
            Self::Silence => Vec::new(),
            Self::Menu => vec![format!("{FOLDER}\\Stadium\\Menu\\MainMenu-Menu.ogg")],
            Self::Recording(path) => vec![path.clone()],
            Self::Race { environment, time_of_day } => {
                let folder = format!("{FOLDER}\\{environment}\\Race\\").to_lowercase();
                let files = packs.paths().filter(|path| path.to_lowercase().starts_with(&folder));
                for_time(files.collect(), time_of_day)
            }
        }
    }
}

/// The pieces for a time of day. Their names tell, or else they fit any.
fn for_time(pieces: Vec<String>, time_of_day: &str) -> Vec<String> {
    let fitting: Vec<String> = pieces.iter().filter(|piece| piece.contains(time_of_day)).cloned().collect();
    if fitting.is_empty() { pieces } else { fitting }
}

pub struct Music {
    scene: Scene,
    /// Tells the thread that plays the scene to stop.
    stop: Arc<AtomicBool>,
}

impl Music {
    pub fn new() -> Self {
        Self { scene: Scene::Silence, stop: Arc::default() }
    }

    /// Change the music if the scene is another one.
    pub fn follow(&mut self, scene: Scene, install: &Install, mixer: &Arc<Mutex<Mixer>>) {
        if self.scene == scene {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        mixer.lock().unwrap_or_else(PoisonError::into_inner).fade_tracks();
        self.scene = scene.clone();
        if scene == Scene::Silence {
            return;
        }
        let (install, mixer, stop) = (install.clone(), mixer.clone(), self.stop.clone());
        thread::spawn(move || {
            if let Err(error) = play_scene(&scene, &install, &mixer, &stop) {
                gearbox_platform::log!("music: {error:#}");
            }
        });
    }
}

/// Play the pieces of a scene in turn until told to stop.
fn play_scene(scene: &Scene, install: &Install, mixer: &Mutex<Mixer>, stop: &AtomicBool) -> Result<()> {
    let packs = install.open()?;
    let pieces = scene.pieces(&packs);
    ensure!(!pieces.is_empty(), "nothing to play for {scene:?}");
    let now = gearbox_platform::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as usize;
    for piece in (0..).map(|turn| &pieces[(now + turn) % pieces.len()]) {
        let mut reader = open(packs.read_media(piece)?)?;
        let (sender, receiver) = sync_channel(AHEAD);
        let rate = reader.ident_hdr.audio_sample_rate;
        {
            let mut mixer = mixer.lock().unwrap_or_else(PoisonError::into_inner);
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            mixer.start_track(Track::new(receiver, rate));
        }
        if !decode(&mut reader, &sender, stop)? || matches!(scene, Scene::Recording(_)) {
            return Ok(());
        }
    }
    Ok(())
}

type Reader = OggStreamReader<std::io::Cursor<Vec<u8>>>;

fn open(file: Vec<u8>) -> Result<Reader> {
    let reader = OggStreamReader::new(std::io::Cursor::new(file))?;
    ensure!(reader.ident_hdr.audio_channels > 0, "music without channels");
    Ok(reader)
}

/// Send a piece to the mixer, which takes it as it plays. Returns whether to go on.
fn decode(reader: &mut Reader, sender: &SyncSender<Piece>, stop: &AtomicBool) -> Result<bool> {
    let channels = usize::from(reader.ident_hdr.audio_channels);
    while let Some(samples) = reader.read_dec_packet_itl()? {
        let sides = samples.chunks_exact(channels).map(|frame| [frame[0], frame[channels.min(2) - 1]]);
        if stop.load(Ordering::Relaxed) || sender.send(sides.collect()).is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Decode a whole piece at once.
#[cfg(test)]
fn decoded(file: Vec<u8>) -> Result<(u32, usize, i16)> {
    let mut reader = open(file)?;
    let (mut length, mut loudest) = (0, 0);
    while let Some(samples) = reader.read_dec_packet_itl()? {
        length += samples.len() / usize::from(reader.ident_hdr.audio_channels);
        loudest = samples.iter().map(|sample| sample.saturating_abs()).fold(loudest, i16::max);
    }
    Ok((reader.ident_hdr.audio_sample_rate, length, loudest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_of_day_chooses_the_pieces() {
        let pieces = ["1. Sunset&Day - A", "2. Day - B", "3. Night - C"].map(String::from).to_vec();
        assert_eq!(for_time(pieces.clone(), "Sunset"), pieces[..1]);
        assert_eq!(for_time(pieces.clone(), "Day"), pieces[..2]);
        assert_eq!(for_time(pieces.clone(), "Sunrise"), pieces);
    }

    #[test]
    #[ignore = "requires a local Trackmania installation"]
    fn every_scene_has_music_that_can_be_read() {
        let packs = Install::locate(None).unwrap().open().unwrap();
        let mut scenes = vec![Scene::Menu];
        for environment in ["Stadium", "RedIsland", "GreenCoast", "BlueBay", "WhiteShore"] {
            for time_of_day in ["Sunrise", "Day", "Sunset", "Night"] {
                scenes.push(Scene::Race { environment, time_of_day });
            }
        }
        for scene in scenes {
            let pieces = scene.pieces(&packs);
            assert!(!pieces.is_empty(), "{scene:?}");
            println!("{scene:?}: {pieces:?}");
        }
        let (rate, length, loudest) =
            decoded(packs.read_path(&Scene::Menu.pieces(&packs)[0]).unwrap()).unwrap();
        assert!(rate >= 44_100 && length > 60 * rate as usize && loudest > 8_000);
    }

    #[test]
    #[ignore = "requires a local Trackmania installation"]
    fn music_plays_through_the_mixer_and_stops() {
        const RATE: u32 = 48_000;
        let install = Install::locate(None).unwrap();
        let mut mixer = Mixer::default();
        mixer.master = 1.0;
        mixer.music_volume = 1.0;
        let mixer = Arc::new(Mutex::new(mixer));
        let mut music = Music::new();
        let listen = |seconds: usize| {
            let mut loudest = 0.0f32;
            for _ in 0..seconds * 50 {
                let mut heard = vec![0.0f32; RATE as usize / 50 * 2];
                mixer.lock().unwrap().fill(&mut heard, 2, RATE);
                loudest = heard.iter().fold(loudest, |loudest, sample| loudest.max(sample.abs()));
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            loudest
        };
        music.follow(Scene::Menu, &install, &mixer);
        assert!(listen(10) > 0.1, "the menu is silent");
        music.follow(Scene::Silence, &install, &mixer);
        listen(1);
        assert_eq!(listen(1), 0.0);
    }
}
