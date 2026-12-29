//! The game's sounds, read from the installed packs. Which recording belongs to what, and how loud
//! it is, follows the game's files.

use gearbox_platform::thread;
use gearbox_platform::thread::JoinHandle;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result};
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_engine::{gameplay, surface};
use gearbox_packs::assets::Car;
use gearbox_packs::install::Game as Install;
use gearbox_packs::packs::PackSet;
use gearbox_packs::sound::{self, EngineSound, SpeedSound, WheelSounds};
use gearbox_packs::sound::{GroundHits, Shot, Spread};
use gearbox_render::frame::{Frame, Impact, Wheel};

use crate::events::Event;
use crate::mixer::{Clip, Loop, Mixer, QUICK};
use crate::music::{Music, Scene};
use crate::settings::{Settings, gain};
use crate::speakers::{self, Speakers};
use crate::theme::Medal;

const CAR: &str = "Vehicles\\Cars\\CommonMedia\\Audio";
const RACE: &str = "Menu\\Media\\audio\\Sound";
const MENU: &str = "Media\\Manialinks\\Nadeo\\CMGame\\Utils\\AudioManager";

/// Recordings of the car and the files that describe how they sound.
const CAR_SOUNDS: [(&str, &str); 21] = [
    ("BackFire", "BackFire.Sound"),
    ("Turbo", "Turbo.Sound"),
    ("SpecialBoost_Start", "SpecialBoost_Start.Sound"),
    ("SpecialBoost_Start_2", "SpecialBoost_Start_2.Sound"),
    ("SpecialBoost_Loop", "SpecialBoost_Loop.Sound"),
    ("SpecialBoost_Loop_2", "SpecialBoost_Loop_2.Sound"),
    ("BulletTime_Start", "BulletTime_Start.Sound"),
    ("BulletTime_Loop", "BulletTime_Loop.Sound"),
    ("BulletTime_End", "BulletTime_End.Sound"),
    ("NoGripStart", "NoGripStart.SoundMulti"),
    ("NoGripEnd1", "NoGripEnd.SoundMulti"),
    ("Block_Fragile_01", "Block_Fragile_01.Sound"),
    ("Block_Reset_02", "Block_Reset_02.Sound"),
    ("Block_Transfo", "Block_VehicleTransform.Sound"),
    ("BrakeLights", "BrakeLights.Sound"),
    ("BrakeSqueals", "BrakeSqueal.Sound"),
    ("IceFreezing", "IceFreezing.SoundMulti"),
    ("IceBreaking", "IceBreaking.SoundMulti"),
    (RUMBLE, "BodyVibrations.Sound"),
    (COASTING, "WaterWake.Sound"),
    ("Sparkles", "Sparkles.SoundMulti"),
];
const RUMBLE: &str = "BodyVibrations";
/// The game plays its wake when a car rolls with its engine off.
const COASTING: &str = "WaterWake";
const SPORT: &str = "Vehicles\\Cars\\CarSport\\Audio";
const ROAR: &str = "EngineSportRoar";

/// Sounds with several recordings, besides those of the grounds.
const SHOTS: [&str; 4] = ["GearChange", "BodyHit", "WheelsHit", "WheelsHitJump"];

const RACE_SOUNDS: [&str; 4] = ["Race1", "Race2", "Race3", "RaceGo"];
/// Crossing a checkpoint without a time to beat, faster than it and slower.
const CHECKPOINT_SOUNDS: [&str; 3] =
    ["RaceCheckPoint_Experimental", "RaceCheckPointAhead_Experimental", "RaceCheckPointLate_Experimental"];
const CHECKPOINTS: &str = "Media/Manialinks/Nadeo/TrackMania/Ingame/Sound";
const MENU_SOUNDS: [&str; 9] = [
    "Common\\MenuFocus_01",
    "Common\\MenuSelect_01",
    "Common\\MenuSelectBack_01",
    "Game\\medalsolo_intro",
    "Game\\medalsolo_outro",
    "Game\\medalsolo_bronze",
    "Game\\medalsolo_argent",
    "Game\\medalsolo_or",
    "Game\\medalsolo_auteur",
];
/// An engine's recordings, the speeds they were made at, and how the game mixes them.
struct Engine {
    /// The recordings of the exhaust, the engine and the body.
    layers: [Vec<(f32, Arc<Clip>)>; 3],
    sound: EngineSound,
}

const ENGINE_LAYERS: [&str; 3] = ["exhaust", "engine", "body"];
const SPORT_ENGINE: [u32; 9] = [3100, 3782, 4813, 5845, 6877, 7909, 8941, 9972, 11004];

/// The car's name, where its recordings are, and the engine speeds they were made at.
fn engine_files(car: Car) -> (&'static str, &'static str, &'static [u32]) {
    match car {
        Car::Sport => ("Sport", "Data\\EngineSport", &SPORT_ENGINE),
        Car::Snow => ("Snow", "EngineSnow", &[4440, 4920, 6840, 10080]),
        Car::Rally => ("Rally", "EngineRally", &[3120, 5100, 10440, 11040]),
        Car::Desert => ("Desert", "EngineDesert", &[3360, 4020, 7440, 10440]),
        older => engine_files(older.modern()),
    }
}

/// How the game mixes the engine of a car from the older games, and the folder of its recordings.
/// The others have their recordings in the archive of their body.
fn older_engine(car: Car) -> (&'static str, Option<&'static str>) {
    match car {
        Car::Canyon => ("Canyon", Some("CanyonEngine")),
        Car::Lagoon => ("Lagoon", Some("LagoonEngine")),
        Car::Valley => ("Valley", Some("ValleyEngine_2013_03_06")),
        Car::Traffic => ("Valley", None),
        Car::ClassicStadium => ("Stadium", Some("StadiumEngine_2013_02_25")),
        _ => ("Stadium", None),
    }
}

/// The engine speed and the layer of a recording such as `loop_4500Rpm_throttle_body.wav`.
/// Some were made with the throttle closed. The game of 2020 has none of those.
fn engine_recording(file: &str) -> Option<(f32, usize)> {
    let name = file.to_ascii_lowercase();
    let (name, _) = name.rsplit_once('.')?;
    let mut parts = name.strip_prefix("loop_")?.split('_');
    let speed = parts.next()?.strip_suffix("rpm")?.parse().ok()?;
    parts.next().filter(|pedal| pedal.starts_with("throttle"))?;
    let layer = parts.next()?;
    Some((speed, ENGINE_LAYERS.iter().position(|name| *name == layer)?))
}

fn is_installed(packs: &PackSet, car: Car) -> bool {
    packs.loose_file(&format!("Vehicles/Skins/{}.zip", car.name())).is_some()
}

impl Engine {
    fn older(packs: &PackSet, car: Car) -> Result<Self> {
        const SOUNDS: &str = "Vehicles\\Media\\Audio\\Sound";
        let (settings, folder) = older_engine(car);
        let sound = EngineSound::load(packs, &format!("{SOUNDS}\\{settings}CarEngine.SoundEngine.Gbx"))?;
        let mut layers: [Vec<(f32, Arc<Clip>)>; 3] = Default::default();
        let mut add = |name: &str, read: &mut dyn FnMut() -> Result<Vec<u8>>| -> Result<()> {
            if let Some((speed, layer)) = engine_recording(name) {
                layers[layer].push((speed, Arc::new(Clip::read(&read()?)?)));
            }
            Ok(())
        };
        if let Some(folder) = folder {
            for path in packs.loose_folder(&format!("{SOUNDS}\\WavData\\{folder}")) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                add(&name, &mut || Ok(gearbox_platform::fs::read(path)?))?;
            }
        } else {
            let path = format!("Vehicles/Skins/{}.zip", car.name());
            let path = packs.loose_file(&path).with_context(|| format!("{path} is not installed"))?;
            let mut archive = zip::ZipArchive::new(gearbox_platform::fs::File::open(path)?)?;
            for index in 0..archive.len() {
                let mut file = archive.by_index(index)?;
                let name = file.name()?.rsplit('/').next().unwrap_or_default().to_string();
                add(&name, &mut || {
                    let mut bytes = Vec::new();
                    std::io::Read::read_to_end(&mut file, &mut bytes)?;
                    Ok(bytes)
                })?;
            }
        }
        for layer in &mut layers {
            layer.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        anyhow::ensure!(layers.iter().any(|layer| !layer.is_empty()), "no engine recordings");
        Ok(Self { layers, sound })
    }

    fn read(packs: &PackSet, car: Car) -> Result<Self> {
        if car.is_classic() {
            return Self::older(packs, car);
        }
        let (name, folder, speeds) = engine_files(car);
        let audio = format!("Vehicles\\Cars\\Car{name}\\Audio");
        let sound = EngineSound::load(packs, &format!("{audio}\\Engine{name}.SoundEngine.Gbx"))?;
        let layer = |name: &str| -> Result<Vec<_>> {
            let path = |rpm: u32| format!("{audio}\\{folder}\\loop_{rpm}Rpm_throttle_{name}.wav");
            // Only the Stadium car has recordings of the exhaust and the body, and not at every speed.
            let recorded = speeds.iter().filter(|&&rpm| packs.find(&path(rpm)).is_some());
            recorded.map(|&rpm| Ok((rpm as f32, read_clip(packs, &path(rpm))?))).collect()
        };
        let [exhaust, engine, body] = ENGINE_LAYERS.map(layer);
        Ok(Self { layers: [exhaust?, engine?, body?], sound })
    }

    /// The recordings that are heard at an engine speed, with their volume and pitch.
    fn loops(&self, rpm: f32, gear: u32, throttle: f32, volume: f32) -> Vec<Loop> {
        let speeds = || self.layers.iter().flatten().map(|(speed, _)| *speed);
        let (slowest, fastest) = (speeds().fold(f32::MAX, f32::min), speeds().fold(0.0, f32::max));
        let rpm = self.sound.recorded_rpm(rpm, gear, slowest, fastest);
        let layer = |place: usize| {
            let recordings = &self.layers[place];
            let (Some(first), Some(last)) = (recordings.first(), recordings.last()) else {
                return Vec::new();
            };
            let rpm = rpm.clamp(first.0, last.0);
            let volume = volume * self.sound.shares(rpm, throttle)[place];
            mix(recordings, rpm)
                .map(|(clip, share, pitch)| Loop::new(source::ENGINE, clip, volume * share, pitch))
                .collect()
        };
        (0..self.layers.len()).flat_map(layer).collect()
    }
}

/// The recordings nearest to an engine speed, with their share of the volume and their pitch.
fn mix(recordings: &[(f32, Arc<Clip>)], rpm: f32) -> impl Iterator<Item = (&Arc<Clip>, f32, f32)> {
    const HEARD_AT_ONCE: usize = 3;
    /// What is left of a recording when it has to play at twice its speed.
    const FALLOFF: f32 = 1e-10;
    const PITCH: [f32; 2] = [0.6667, 1.5];
    let share = |(speed, clip)| {
        let pitch: f32 = (rpm + 1.0) / (speed + 1.0);
        (clip, FALLOFF.powf(pitch.max(1.0 / pitch) - 1.0), pitch)
    };
    let mut nearest: Vec<_> = recordings.iter().map(|(speed, clip)| share((speed, clip))).collect();
    nearest.sort_by(|a, b| b.1.total_cmp(&a.1));
    nearest.truncate(HEARD_AT_ONCE);
    // Together they are as loud as one.
    let power = nearest.iter().map(|(_, share, _)| share * share).sum::<f32>().sqrt();
    nearest
        .into_iter()
        .map(move |(clip, share, pitch)| (clip, share / power, pitch.clamp(PITCH[0], PITCH[1])))
}

fn read_clip(packs: &PackSet, path: &str) -> Result<Arc<Clip>> {
    Clip::read(&packs.read_path(path)?).map(Arc::new).with_context(|| path.to_string())
}

/// A recording and how the game plays it.
struct Recording {
    clip: Arc<Clip>,
    volume: f32,
    spread: Spread,
}

/// A sound and its recordings.
struct Shots {
    shot: Shot,
    clips: Vec<Arc<Clip>>,
    last: Option<usize>,
}

impl Shots {
    fn read(packs: &PackSet, name: &str) -> Result<Self> {
        let shot = Shot::load(packs, name)?;
        let clip = |name: &String| read_clip(packs, &format!("{CAR}\\Data\\{name}"));
        let clips = shot.recordings.iter().map(clip).collect::<Result<_>>()?;
        Ok(Self { shot, clips, last: None })
    }
}

/// What a car's ground sounds like when the body and when a wheel hits it.
struct Grounds {
    body: GroundHits,
    wheel: GroundHits,
}

impl Grounds {
    fn read(packs: &PackSet) -> Result<Self> {
        Ok(Self { body: GroundHits::load(packs, "Body")?, wheel: GroundHits::load(packs, "Wheel")? })
    }
}

/// All recordings, or those that could be read.
struct Bank {
    recordings: HashMap<&'static str, Recording>,
    /// What the scripts of the menus play, by the name of its file.
    menu: HashMap<String, Arc<Clip>>,
    engines: HashMap<Car, Engine>,
    wheels: Option<WheelSounds>,
    rumble: Option<SpeedSound>,
    coasting: Option<SpeedSound>,
    /// The recordings of wheels on the grounds, by file name.
    rolling: HashMap<String, Arc<Clip>>,
    shots: HashMap<String, Shots>,
    hits: Option<Grounds>,
}

impl Bank {
    fn read(packs: &PackSet) -> Self {
        fn known<T>(read: Result<T>) -> Option<T> {
            read.inspect_err(|e| gearbox_platform::log!("sounds: {e:#}")).ok()
        }
        let recording = |folder: &str, name: &'static str, settings: Result<(f32, Spread)>| {
            let clip = known(read_clip(packs, &format!("{folder}\\{name}.wav")))?;
            let (volume, spread) = known(settings)?;
            Some((name, Recording { clip, volume, spread }))
        };
        let volume = |path: String| -> Result<_> {
            let file = packs.read_path(&path)?;
            Ok((sound::volume(&file).context(path)?, Spread::read(&file)))
        };
        let car = CAR_SOUNDS.iter().filter_map(|&(name, settings)| {
            recording(&format!("{CAR}\\Data"), name, volume(format!("{CAR}\\{settings}.Gbx")))
        });
        let roar =
            recording(&format!("{SPORT}\\Data"), ROAR, volume(format!("{SPORT}\\{ROAR}.SoundMulti.Gbx")));
        let race = RACE_SOUNDS.iter().filter_map(|&name| {
            recording(&format!("{RACE}\\Wav"), name, volume(format!("{RACE}\\{name}.Sound.Gbx")))
        });
        // The game's menus play their recordings as they are.
        let menu = MENU_SOUNDS.iter().filter_map(|&name| recording(MENU, name, Ok((1.0, Spread::default()))));
        let mut archive = known(packs.archive("Maniaplanet_Extras.zip"));
        let checkpoints: Vec<_> = CHECKPOINT_SOUNDS
            .iter()
            .filter_map(|&name| {
                let file = archive.as_mut()?.read(&format!("{CHECKPOINTS}/{name}.wav"));
                let clip = Arc::new(known(file.and_then(|file: Vec<u8>| Clip::read(&file)))?);
                Some((name, Recording { clip, volume: 1.0, spread: Spread::default() }))
            })
            .collect();
        let wheels = known(WheelSounds::load(packs));
        let names: HashSet<String> =
            wheels.iter().flat_map(WheelSounds::recordings).map(str::to_string).collect();
        let ground =
            |name: String| Some((name.clone(), known(read_clip(packs, &format!("{CAR}\\Data\\{name}")))?));
        let hits = known(Grounds::read(packs));
        let shots: HashSet<&str> =
            hits.iter().flat_map(|hits| hits.body.sounds().chain(hits.wheel.sounds())).chain(SHOTS).collect();
        let shots = shots
            .into_iter()
            .filter_map(|name| Some((name.to_string(), known(Shots::read(packs, name))?)))
            .collect();
        Self {
            recordings: car.chain(roar).chain(race).chain(menu).chain(checkpoints).collect(),
            menu: menu_clips(packs),
            engines: Car::ALL
                .into_iter()
                .chain(Car::CLASSIC.into_iter().filter(|car| is_installed(packs, *car)))
                .filter_map(|car| Some((car, known(Engine::read(packs, car))?)))
                .collect(),
            rolling: names.into_iter().filter_map(ground).collect(),
            shots,
            hits,
            wheels,
            rumble: known(SpeedSound::load(packs, RUMBLE)),
            coasting: known(SpeedSound::load(packs, COASTING)),
        }
    }
}

/// The recordings that the menus name in their lists, by what the lists call them.
fn menu_clips(packs: &PackSet) -> HashMap<String, Arc<Clip>> {
    const LISTS: &str = "Media/Config/Nadeo/CMGame/Utils/AudioManager/Audio";
    let mut clips = HashMap::new();
    for kind in ["Common", "Menu", "Game"] {
        let list = packs.read_path(&format!("{LISTS}{kind}.json")).ok();
        let list = list.and_then(|list| serde_json::from_slice(&list).ok()).unwrap_or_default();
        for name in recorded(&list) {
            if let Ok(clip) = read_clip(packs, &format!("{MENU}\\{kind}\\{name}")) {
                clips.insert(name.into(), clip);
            }
        }
    }
    clips
}

/// Every file that a list of sounds names. Music is played by other means.
fn recorded(list: &serde_json::Value) -> Vec<&str> {
    use serde_json::Value;
    match list {
        Value::Array(sounds) => sounds.iter().flat_map(recorded).collect(),
        Value::Object(sound) if sound.get("IsMusic").is_some_and(|is| is == true) => Vec::new(),
        Value::Object(sound) => {
            let name = sound.get("FileName").and_then(Value::as_str);
            name.into_iter().chain(sound.values().flat_map(recorded)).collect()
        }
        _ => Vec::new(),
    }
}

/// Plays the sounds, or stays silent where there are no speakers.
pub struct Sound {
    mixer: Arc<Mutex<Mixer>>,
    /// Dropping it ends the sound.
    _stream: Option<Speakers>,
    reading: Option<JoinHandle<Bank>>,
    bank: Option<Bank>,
    ride: Ride,
    random: u32,
    effects_gain: f32,
    menu_gain: f32,
    music: Music,
    install: Install,
}

impl Sound {
    pub fn new(install: &Install) -> Self {
        let mixer = Arc::new(Mutex::new(Mixer::default()));
        // Tests run without filling the room.
        let stream = if cfg!(test) {
            None
        } else {
            speakers::open(mixer.clone()).inspect_err(|e| gearbox_platform::log!("sound: {e:#}")).ok()
        };
        let packs = install.open().inspect_err(|e| gearbox_platform::log!("sounds: {e:#}")).ok();
        let reading = packs.map(|packs| thread::spawn(move || Bank::read(&packs)));
        Self {
            mixer,
            _stream: stream,
            reading,
            bank: None,
            ride: Ride::default(),
            random: 1,
            effects_gain: 1.0,
            menu_gain: 1.0,
            music: Music::new(),
            install: install.clone(),
        }
    }

    pub fn follow_settings(&mut self, settings: &Settings, focused: bool) {
        let audible = settings.audio && (focused || !settings.mute_unfocused);
        self.mixer().master = if audible { gain(settings.master_volume) } else { 0.0 };
        self.mixer().music_volume = gain(settings.music_volume);
        (self.effects_gain, self.menu_gain) = (gain(settings.effects_volume), gain(settings.menu_volume));
    }

    /// Play the music of a scene until another one is asked for.
    pub fn play_music(&mut self, scene: Scene) {
        // Tests listen to the car alone.
        if !cfg!(test) {
            self.music.follow(scene, &self.install, &self.mixer);
        }
    }

    fn mixer(&self) -> MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bank(&mut self) -> Option<&Bank> {
        if self.reading.as_ref().is_some_and(JoinHandle::is_finished) {
            self.bank = self.reading.take().and_then(|reading| reading.join().ok());
        }
        self.bank.as_ref()
    }

    fn play(&mut self, name: &str, volume: f32) {
        self.play_at(name, volume * self.effects_gain);
    }

    fn play_in_menu(&mut self, name: &str) {
        self.play_at(name, 0.8 * self.menu_gain);
    }

    fn play_at(&mut self, name: &str, volume: f32) {
        let dice = self.dice();
        let Some(recording) = self.bank().and_then(|bank| bank.recordings.get(name)) else { return };
        let [pitch, change] = recording.spread.factors(dice);
        let (clip, volume) = (recording.clip.clone(), recording.volume * volume * change);
        self.mixer().play(&clip, volume, pitch);
    }

    /// Random numbers from 0 to 1.
    fn dice<const COUNT: usize>(&mut self) -> [f32; COUNT] {
        std::array::from_fn(|_| {
            // The minimal standard generator.
            self.random = (u64::from(self.random) * 48_271 % 0x7FFF_FFFF) as u32;
            self.random as f32 / 0x7FFF_FFFF as f32
        })
    }

    /// Play one recording of a sound: the one of this number, or what suits the strength of a hit.
    fn shoot(&mut self, name: &str, strength: f32, number: Option<usize>) {
        let ([die], dice) = (self.dice(), self.dice());
        self.bank();
        let Some(shots) = self.bank.as_mut().and_then(|bank| bank.shots.get_mut(name)) else { return };
        let chosen = number.unwrap_or_else(|| shots.shot.choose(strength, shots.last, die));
        shots.last = Some(chosen);
        let [pitch, change] = shots.shot.spread.factors(dice);
        let (clip, volume) = (shots.clips[chosen].clone(), shots.shot.volume(strength) * change);
        self.mixer().play(&clip, volume * self.effects_gain, pitch);
    }

    /// Something hard is heard on what it hits and on the car, but not under water.
    fn hit(&mut self, impact: Impact, frame: &Frame) {
        if is_under_water(frame) {
            return;
        }
        let name = match impact {
            Impact { by_body: true, .. } => "BodyHit",
            Impact { lands: true, .. } => "WheelsHitJump",
            _ => "WheelsHit",
        };
        self.shoot(name, impact.strength, None);
        let hits = self.bank().and_then(|bank| bank.hits.as_ref());
        let grounds = hits.map(|hits| if impact.by_body { &hits.body } else { &hits.wheel });
        if let Some(ground) = grounds.and_then(|grounds| grounds.sound(impact.material)).map(str::to_string) {
            self.shoot(&ground, impact.strength, None);
        }
    }

    /// Each gear has its place among the recordings.
    fn shift(&mut self, gear: u32) {
        const PLACES: [f32; 8] = [0.0, 0.0, 0.2, 0.2, 0.4, 0.6, 0.8, 1.0];
        let count = self.bank().and_then(|bank| bank.shots.get("GearChange")).map_or(0, |s| s.clips.len());
        let place = PLACES[(gear as usize).min(PLACES.len() - 1)];
        self.shoot("GearChange", 1.0, Some((place * count.saturating_sub(1) as f32).round() as usize));
    }

    pub fn menu_moves(&mut self) {
        self.play_in_menu("Common\\MenuFocus_01");
    }

    pub fn menu_selects(&mut self) {
        self.play_in_menu("Common\\MenuSelect_01");
    }

    pub fn menu_goes_back(&mut self) {
        self.play_in_menu("Common\\MenuSelectBack_01");
    }

    /// Play a sound that the scripts of the menus ask for by its address.
    pub fn menu_plays(&mut self, address: &str, decibels: f32) {
        let name = address.rsplit('/').next().unwrap_or_default();
        let Some(bank) = self.bank() else { return };
        // The pages of a race name some of the recordings of the race.
        let recording = name.trim_end_matches(".wav");
        if bank.recordings.contains_key(recording) {
            return self.play(recording, gain(decibels));
        }
        let Some(clip) = bank.menu.get(name).cloned() else {
            return gearbox_platform::log!("no menu sound {address}");
        };
        let volume = gain(decibels) * self.menu_gain;
        self.mixer().play(&clip, volume, 1.0);
    }

    /// Let everything that keeps sounding fade.
    pub fn hush(&mut self) {
        self.mixer().set_loops(&[]);
    }

    pub fn medal(&mut self, medal: Medal) {
        self.play_in_menu(match medal {
            Medal::Author => "Game\\medalsolo_auteur",
            Medal::Gold => "Game\\medalsolo_or",
            Medal::Silver => "Game\\medalsolo_argent",
            Medal::Bronze => "Game\\medalsolo_bronze",
        });
    }

    pub fn medal_arrives(&mut self) {
        self.play_in_menu("Game\\medalsolo_intro");
    }

    pub fn medal_leaves(&mut self) {
        self.play_in_menu("Game\\medalsolo_outro");
    }

    /// Cross a checkpoint, with the sign of the gap to the time to beat.
    pub fn checkpoint(&mut self, gap: Option<i64>) {
        let [plain, ahead, late] = CHECKPOINT_SOUNDS;
        self.play(
            match gap {
                Some(-1) => ahead,
                Some(1) => late,
                _ => plain,
            },
            1.0,
        );
    }

    /// The exhaust goes off after the driver lets go of the gas.
    pub fn backfire(&mut self) {
        self.play("BackFire", 1.0);
    }

    pub fn react(&mut self, event: Event, frame: &Frame) {
        match event {
            Event::Countdown(number) => self.play(&format!("Race{number}"), 1.0),
            Event::Go => self.play("RaceGo", 1.0),
            Event::Transformed(_) => self.play("Block_Transfo", 1.0),
            Event::Shifted => self.shift(frame.gear),
            Event::Braked => self.play("BrakeLights", 1.0),
            Event::PulledAway if frame.model == Car::Sport && !frame.has(ActiveEffects::ENGINE_OFF) => {
                self.play(ROAR, 1.0);
            }
            Event::Touched(gameplay::RESET) => self.play("Block_Reset_02", 1.0),
            Event::Hit(impact) => self.hit(impact, frame),
            Event::Gained(effects) => self.start_effects(effects, frame),
            Event::Lost(effects) => {
                if effects.0 & ActiveEffects::SLOW_MOTION.0 != 0 {
                    self.play("BulletTime_End", 1.0);
                }
                if effects.0 & ActiveEffects::NO_GRIP.0 != 0 {
                    self.play("NoGripEnd1", 1.0);
                }
            }
            _ => {}
        }
    }

    fn start_effects(&mut self, effects: ActiveEffects, frame: &Frame) {
        let on = |kinds: &[ActiveEffects]| kinds.iter().any(|kind| effects.0 & kind.0 != 0);
        let starts = [
            (on(&[ActiveEffects::REACTOR_UP, ActiveEffects::REACTOR_DOWN]), "SpecialBoost_Start"),
            (on(&[ActiveEffects::REACTOR_2_UP, ActiveEffects::REACTOR_2_DOWN]), "SpecialBoost_Start_2"),
            (on(&[ActiveEffects::SLOW_MOTION]), "BulletTime_Start"),
            (on(&[ActiveEffects::NO_GRIP]), "NoGripStart"),
            (on(&[ActiveEffects::FRAGILE]), "Block_Fragile_01"),
        ];
        // The countdown shows no effect being picked up.
        for (_, name) in starts.into_iter().filter(|(starts, _)| *starts && frame.race_ms >= 0) {
            self.play(name, 1.0);
        }
    }

    /// What the speakers would play next, in one channel.
    #[cfg(test)]
    pub fn listen(&self, samples: usize, rate: u32) -> Vec<f32> {
        let mut heard = vec![0.0; samples];
        self.mixer().fill(&mut heard, 1, rate);
        heard
    }

    /// Follow the car with everything that keeps sounding.
    pub fn follow(&mut self, frame: &Frame, seconds: f32) {
        let mut ride = std::mem::take(&mut self.ride);
        ride.advance(frame, seconds);
        let mut loops = self.bank().map(|bank| ride.loops(bank, frame)).unwrap_or_default();
        self.ride = ride;
        for playing in &mut loops {
            playing.volume *= self.effects_gain;
        }
        self.mixer().set_loops(&loops);
    }
}

fn is_under_water(frame: &Frame) -> bool {
    frame.wetness > 0.5
}

/// What a loop belongs to.
mod source {
    pub const ENGINE: u32 = 0;
    pub const FRONT_WHEELS: u32 = 1;
    pub const BODY: u32 = 3;
    pub const BRAKES: u32 = 4;
    pub const REACTOR: u32 = 5;
    pub const SUPER_REACTOR: u32 = 6;
    pub const SLOW_MOTION: u32 = 7;
    pub const ICE: u32 = 8;
    pub const COASTING: u32 = 9;
    pub const SCRAPING: u32 = 10;
    /// Each turbo is one of its own.
    pub const TURBO: u32 = 100;
}

const KMH: f32 = 3.6;

/// What the sounds of a drive remember.
#[derive(Default)]
struct Ride {
    clock: f32,
    throttle: f32,
    /// How loud the plain and the super reactor are, from 0 to 1.
    reactors: [f32; 2],
    turbo_spent: Option<f32>,
    turbos: u32,
    ice: f32,
    /// How fast the wheels freeze, or thaw when it is negative.
    freezing: f32,
    scraping: Scraping,
}

/// How long the car has scraped along something, in seconds.
#[derive(Default)]
struct Scraping {
    lasted: f32,
    paused: f32,
}

impl Scraping {
    fn advance(&mut self, scrapes: bool, seconds: f32) {
        /// A shorter pause doesn't end it.
        const PAUSE: f32 = 0.75;
        if !scrapes {
            self.paused += seconds;
            return;
        }
        self.lasted = if self.paused < PAUSE { self.lasted + seconds } else { 0.0 };
        self.paused = 0.0;
    }

    /// It gets louder the longer it lasts.
    fn volume(&self) -> f32 {
        const RISES: f32 = 1.25;
        const LOUDEST: f32 = 2.0;
        1.0 + (LOUDEST - 1.0) * (self.lasted / RISES).min(1.0)
    }
}

impl Ride {
    fn advance(&mut self, frame: &Frame, seconds: f32) {
        /// What is left of the last throttle after an update of the game.
        const THROTTLE_KEPT: f32 = 0.85;
        const UPDATES: f32 = 60.0;
        self.clock = (self.clock + seconds) % WOBBLE_SECONDS;
        let throttle = frame.controls.gas.clamp(0.0, 1.0) * if is_under_water(frame) { 0.1 } else { 1.0 };
        self.throttle += (throttle - self.throttle) * (1.0 - THROTTLE_KEPT.powf(seconds * UPDATES));

        for (level, volume) in (1..).zip(&mut self.reactors) {
            const APPEARS: f32 = 0.5;
            const LEAVES: f32 = 0.3;
            let change = if frame.reactor_level() == level { seconds / APPEARS } else { -seconds / LEAVES };
            *volume = (*volume + change).clamp(0.0, 1.0);
        }

        if let Some(spent) = frame.turbo_spent
            && self.turbo_spent.is_none_or(|last| spent < last)
        {
            self.turbos += 1;
        }
        self.turbo_spent = frame.turbo_spent;

        let ice = frame.wheels.iter().map(|wheel| wheel.ice).sum::<f32>() / frame.wheels.len() as f32;
        if seconds > 0.0 {
            self.freezing = (ice - self.ice) / seconds;
        }
        self.ice = ice;
        self.scraping.advance(frame.scrapes, seconds);
    }

    fn loops(&self, bank: &Bank, frame: &Frame) -> Vec<Loop> {
        let mut loops = self.engine(bank, frame);
        if let Some(wheels) = &bank.wheels {
            for axle in 0..2 {
                self.add_axle(&mut loops, wheels, &bank.rolling, frame, axle);
            }
        }
        let by_speed = |source: u32, name: &str, sound: &Option<SpeedSound>, kmh: f32| {
            let (sound, recording) = (sound.as_ref()?, bank.recordings.get(name)?);
            Some(Loop::new(source, &recording.clip, sound.volume(kmh), sound.pitch(kmh)))
        };
        loops.extend(by_speed(source::BODY, RUMBLE, &bank.rumble, frame.speed_kmh()));
        if frame.has(ActiveEffects::ENGINE_OFF) {
            let coasting = by_speed(source::COASTING, COASTING, &bank.coasting, frame.forward_kmh().abs());
            loops.extend(coasting.map(|coasting| Loop { glides: [COASTING_GLIDE, QUICK], ..coasting }));
        }
        let playing = |source: u32, name: &str, volume: f32| {
            let recording = bank.recordings.get(name).filter(|_| volume > 0.0)?;
            Some(Loop::new(source, &recording.clip, recording.volume * volume, 1.0))
        };
        let on = |is_on: bool| if is_on { 1.0 } else { 0.0 };
        loops.extend(playing(source::BRAKES, "BrakeSqueals", on(squeals(frame, self.ice))));
        loops.extend(playing(source::REACTOR, "SpecialBoost_Loop", self.reactors[0]));
        loops.extend(playing(source::SUPER_REACTOR, "SpecialBoost_Loop_2", self.reactors[1]));
        let scraping = if frame.scrapes { self.scraping.volume() } else { 0.0 };
        loops.extend(playing(source::SCRAPING, "Sparkles", scraping));
        let is_slow = frame.has(ActiveEffects::SLOW_MOTION);
        loops.extend(playing(source::SLOW_MOTION, "BulletTime_Loop", on(is_slow)));
        if let Some(spent) = self.turbo_spent {
            let turbo = playing(source::TURBO + self.turbos, "Turbo", 1.0 - 0.5 * spent * spent);
            loops.extend(turbo.map(|turbo| Loop { plays_once: true, ..turbo }));
        }
        /// The change in a second from which ice is heard.
        const HEARD: f32 = 0.001;
        let name = if self.freezing > 0.0 { "IceFreezing" } else { "IceBreaking" };
        let ice = playing(source::ICE, name, on(self.freezing.abs() > HEARD));
        loops.extend(ice.map(|ice| Loop { glides: [SLOW; 2], ..ice }));
        loops
    }

    fn engine(&self, bank: &Bank, frame: &Frame) -> Vec<Loop> {
        let runs = !frame.has(ActiveEffects::ENGINE_OFF);
        let Some(engine) = bank.engines.get(&frame.model).filter(|_| runs) else { return Vec::new() };
        // The game counts the revolutions down in reverse.
        let rpm = if frame.gear > 0 { frame.rpm } else { -frame.rpm };
        let volume = engine.sound.volume(frame.speed_kmh(), rpm, self.throttle, frame.gear);
        engine.loops(frame.rpm, frame.gear, self.throttle, volume)
    }

    /// The sounds of two wheels on what they roll and skid on.
    fn add_axle(
        &self,
        loops: &mut Vec<Loop>,
        wheels: &WheelSounds,
        clips: &HashMap<String, Arc<Clip>>,
        frame: &Frame,
        axle: usize,
    ) {
        /// How much the pitch and the volume wander, each axle on its own.
        const WOBBLE: f32 = 0.15;
        const PITCH_GLIDE: f32 = 0.2;
        let (own, other) = (&frame.wheels[axle * 2..][..2], &frame.wheels[(1 - axle) * 2..][..2]);
        let Some(ground) = own.iter().find(|wheel| wheel.contact) else { return };
        let turn = self.clock / WOBBLE_SECONDS * std::f32::consts::TAU;
        let wobble = 1.0 + WOBBLE * if axle == 0 { turn.sin() } else { turn.cos() };
        // The game takes the ground of one axle and the speeds of the other.
        let AxleSpeeds { material, rolling, skidding, slip } = match is_under_water(frame) {
            true => AxleSpeeds::in_water(frame),
            false => AxleSpeeds::on_ground(frame, other, ground.material),
        };
        let sounds =
            [(&wheels.rolling, rolling, 1.0), (&wheels.skidding, skidding, wheels.intensity.at(slip))];
        for (sounds, kmh, share) in sounds {
            let sound = sounds.get(usize::from(material)).and_then(Option::as_ref);
            let Some((sound, clip)) = sound.and_then(|s| Some((s, clips.get(&s.recording)?))) else {
                continue;
            };
            let volume = wheels.volume * sound.volume(kmh) * share * wobble;
            let source = source::FRONT_WHEELS + axle as u32;
            let glides = [SLOW, PITCH_GLIDE];
            loops.push(Loop { glides, ..Loop::new(source, clip, volume, sound.pitch(kmh) * wobble) });
        }
    }
}

const WOBBLE_SECONDS: f32 = 10.0;
/// How long the volume of a wheel or of ice takes to change.
const SLOW: f32 = 0.5;
const COASTING_GLIDE: f32 = 0.3;

/// How fast two wheels roll and skid, in km/h, and how much they slip.
#[derive(Clone, Copy, Debug, PartialEq)]
struct AxleSpeeds {
    material: u8,
    rolling: f32,
    skidding: f32,
    slip: f32,
}

impl AxleSpeeds {
    fn on_ground(frame: &Frame, wheels: &[Wheel], material: u8) -> Self {
        const SIDEWAYS: f32 = 2.5;
        /// The slip of wheels that spin in place.
        const BURNOUT: f32 = 2.0;
        let mean = |value: fn(&Wheel) -> f32| {
            wheels.iter().filter(|wheel| wheel.contact).map(value).sum::<f32>() / wheels.len() as f32
        };
        let speed = mean(|wheel| wheel.radius * wheel.turns).abs();
        let slip = if frame.burning { BURNOUT } else { mean(|wheel| wheel.slip) };
        let sideways = frame.sideways_speed().abs() * slip.max(1.0) * SIDEWAYS;
        Self { material, rolling: speed * KMH, skidding: (sideways + speed * slip) * KMH, slip }
    }

    fn in_water(frame: &Frame) -> Self {
        const TURNING: f32 = 1.5;
        let turning = glam::Vec3::from(frame.angular_velocity()).dot(frame.axis(1).into()).abs();
        let skidding = (frame.speed() + TURNING * turning) * KMH;
        Self { material: surface::WATER, rolling: frame.speed_kmh(), skidding, slip: 1.0 }
    }
}

/// Brakes squeal on wheels that turn, unless they are icy or wet.
fn squeals(frame: &Frame, ice: f32) -> bool {
    let turns = frame.wheels.iter().any(|wheel| wheel.turns != 0.0);
    frame.brakes && turns && ice < 0.5 && !is_under_water(frame) && frame.is_grounded() && !frame.held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_turbo_starts_its_sound_anew_and_reactors_fade() {
        let (mut ride, mut frame) = (Ride::default(), Frame::at_rest(Car::Sport));
        for spent in [None, Some(0.0), Some(0.5), Some(0.1), None] {
            frame.turbo_spent = spent;
            ride.advance(&frame, 0.01);
        }
        assert_eq!(ride.turbos, 2);
        frame.effects = ActiveEffects::REACTOR_UP.0;
        ride.advance(&frame, 0.25);
        assert_eq!(ride.reactors, [0.5, 0.0]);
        frame.effects = 0;
        ride.advance(&frame, 1.0);
        assert_eq!(ride.reactors, [0.0, 0.0]);
    }

    #[test]
    fn scraping_gets_louder_until_a_long_pause() {
        let mut scraping = Scraping::default();
        scraping.advance(true, 1.25);
        assert_eq!(scraping.volume(), 2.0);
        scraping.advance(false, 0.5);
        scraping.advance(true, 0.01);
        assert_eq!(scraping.volume(), 2.0);
        scraping.advance(false, 0.8);
        scraping.advance(true, 0.01);
        assert_eq!(scraping.volume(), 1.0);
    }

    #[test]
    fn a_burnout_skids_and_plain_rolling_does_not() {
        let mut frame = Frame::at_rest(Car::Sport);
        for wheel in &mut frame.wheels {
            (wheel.contact, wheel.radius, wheel.turns) = (true, 0.5, 20.0);
        }
        let speeds = |frame: &Frame| AxleSpeeds::on_ground(frame, &frame.wheels[..2], surface::ASPHALT);
        assert_eq!((speeds(&frame).rolling, speeds(&frame).skidding), (36.0, 0.0));
        frame.burning = true;
        assert_eq!((speeds(&frame).skidding, speeds(&frame).slip), (72.0, 2.0));
    }

    #[test]
    fn older_recordings_say_their_speed_and_layer() {
        assert_eq!(engine_recording("loop_1487Rpm_throttlee_body.ogg"), Some((1487.0, 2)));
        assert_eq!(engine_recording("loop_1000rpm_throttle_engine.ogg"), Some((1000.0, 1)));
        assert_eq!(engine_recording("loop_3900Rpm_release_exhaust.wav"), None);
        assert_eq!(engine_recording("horn.wav"), None);
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn every_recording_is_in_the_packs() {
        let packs = Install::locate(None).unwrap().open().unwrap();
        let bank = Bank::read(&packs);
        assert_eq!(
            bank.recordings.len(),
            CAR_SOUNDS.len() + 1 + RACE_SOUNDS.len() + CHECKPOINT_SOUNDS.len() + MENU_SOUNDS.len()
        );
        assert!(["MenuFocus_03.wav", "ArrowSelect_03.wav"].iter().all(|name| bank.menu.contains_key(*name)));
        let wheels = bank.wheels.as_ref().unwrap();
        assert!(wheels.recordings().all(|name| bank.rolling.contains_key(name)));
        let hits = bank.hits.as_ref().unwrap();
        assert!(
            hits.body.sounds().chain(hits.wheel.sounds()).chain(SHOTS).all(|n| bank.shots.contains_key(n))
        );
        let older = Car::CLASSIC.into_iter().filter(|car| is_installed(&packs, *car));
        assert_eq!(bank.engines.len(), Car::ALL.len() + older.count());
        let engine = &bank.engines[&Car::Sport];
        assert_eq!(engine.layers.each_ref().map(Vec::len), [8, 9, 8]);
        assert_eq!(engine.sound.recorded_rpm(11_000.0, 5, 3100.0, 11_004.0), 11_004.0);
        assert_eq!(engine.sound.recorded_rpm(0.0, 1, 3100.0, 11_004.0), 3100.0);
        for rpm in [3100.0, 4300.0, 11_004.0] {
            let heard: Vec<_> = mix(&engine.layers[1], rpm).collect();
            let power: f32 = heard.iter().map(|(_, share, _)| share * share).sum();
            assert!(heard.len() == 3 && (power - 1.0).abs() < 1e-3);
        }
        let (_, share, pitch) = mix(&engine.layers[1], 4813.0).next().unwrap();
        assert!(share > 0.99 && pitch == 1.0);
    }
}
