//! How loud and how high the game plays its recordings, read from the files that describe its sounds.

use anyhow::{Context, Result, ensure};
use gearbox_gbx::reader::{FACADE, Reader};

use crate::packs::PackSet;

const NONE: u32 = u32::MAX;
const OLDER_CURVE: u32 = 0x0500_2001;
/// The chunk of `CPlugSound` with its volume.
const VOLUME: u32 = 0x0901_A00E;
const SURFACES: u32 = 0x0905_E003;
const SKID_INTENSITY: u32 = 0x0918_5000;
const SURFACE: u32 = 0x0908_F000;
const BY_SPEED: u32 = 0x0908_E000;
const SPEED_CURVES: u32 = 0x0908_E003;
const ENGINE: u32 = 0x0902_9001;
const ENGINE_LAYERS: u32 = 0x0902_9003;
const SPREAD: u32 = 0x0906_4002;
const GROUND_HITS: u32 = 0x090B_7000;

const AUDIO: &str = "Vehicles\\Cars\\CommonMedia\\Audio";
/// How loud hits on the ground are, which the files of the grounds share.
const HIT_LOUDNESS: &str = "VolumeFromInputImpacts.FuncKeysReals.Gbx";
const WHEEL_SURFACES: &str = "Vehicles\\Cars\\CommonMedia\\Audio\\WheelSurface.SoundSurface.Gbx";

/// Goes through its points.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    points: Vec<[f32; 2]>,
    /// It keeps the height of each point until the next one.
    has_steps: bool,
    /// It leaves and reaches each point level.
    is_smooth: bool,
}

impl Curve {
    fn read(r: &mut Reader) -> Result<Self> {
        let (version, count) = (r.u32()?, r.len()?);
        if version == OLDER_CURVE {
            return Self::read_older(r, count);
        }
        ensure!(version == 3 && count > 0, "curve version {version} with {count} points");
        let style = r.u16()?;
        let points = (0..count).map(|_| Ok([r.f32()?, r.f32()?])).collect::<Result<_>>()?;
        Ok(Self { points, has_steps: style & 1 != 0, is_smooth: style & 2 != 0 })
    }

    /// Older files keep the places and the heights of the points apart, in chunks of their own.
    fn read_older(r: &mut Reader, count: usize) -> Result<Self> {
        let places = (0..count).map(|_| r.f32()).collect::<Result<Vec<_>>>()?;
        // An unused chunk, and the number of the next one.
        r.skip(12)?;
        ensure!(count > 0 && r.len()? == count, "a curve with places but no heights");
        let points = places.into_iter().map(|x| Ok([x, r.f32()?])).collect::<Result<_>>()?;
        // How it bends, which none of the cars use, and the end of the curve.
        while r.u32()? != FACADE {}
        Ok(Self { points, has_steps: false, is_smooth: false })
    }

    pub fn at(&self, x: f32) -> f32 {
        let after = self.points.partition_point(|point| point[0] <= x);
        let (Some(low), Some(high)) = (self.points.get(after.wrapping_sub(1)), self.points.get(after)) else {
            return self.points[after.min(self.points.len() - 1)][1];
        };
        if self.has_steps {
            return low[1];
        }
        let part = (x - low[0]) / (high[0] - low[0]);
        let part = if self.is_smooth { part * part * (3.0 - 2.0 * part) } else { part };
        low[1] + (high[1] - low[1]) * part
    }
}

/// What one ground does with a wheel that rolls or skids on it.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceSound {
    /// The recording's file name.
    pub recording: String,
    volume: [f32; 2],
    /// The km/h that the volume rises between.
    volume_speeds: [f32; 2],
    /// The km/h that it falls again between.
    fade_speeds: [f32; 2],
    pitch: [f32; 2],
    pitch_speeds: [f32; 2],
}

impl SurfaceSound {
    fn read(r: &mut Reader, recordings: &[(u32, String)]) -> Result<Option<Self>> {
        if r.u32()? == NONE {
            return Ok(None);
        }
        ensure!(r.u32()? == SURFACE && r.u32()? == SURFACE, "not a surface sound");
        let index = r.u32()?;
        let recording = recordings.iter().find(|(known, _)| *known == index).context("unknown recording")?;
        let mut pair = || -> Result<[f32; 2]> { Ok([r.f32()?, r.f32()?]) };
        let (volume, volume_speeds, fade_speeds) = (pair()?, pair()?, pair()?);
        let (pitch, pitch_speeds) = (pair()?, pair()?);
        ensure!(r.u32()? == FACADE, "surface sound without an end");
        Ok(Some(Self {
            recording: recording.1.clone(),
            volume,
            volume_speeds,
            fade_speeds,
            pitch,
            pitch_speeds,
        }))
    }

    pub fn volume(&self, kmh: f32) -> f32 {
        if kmh > self.fade_speeds[0] {
            let [quiet, loud] = self.volume;
            return between([loud, quiet], self.fade_speeds, kmh);
        }
        between(self.volume, self.volume_speeds, kmh)
    }

    pub fn pitch(&self, kmh: f32) -> f32 {
        between(self.pitch, self.pitch_speeds, kmh)
    }
}

fn between(values: [f32; 2], speeds: [f32; 2], kmh: f32) -> f32 {
    let part = ((kmh - speeds[0]) / (speeds[1] - speeds[0]).max(f32::EPSILON)).clamp(0.0, 1.0);
    values[0] + (values[1] - values[0]) * part
}

#[derive(Clone, Debug, PartialEq)]
pub struct WheelSounds {
    pub volume: f32,
    /// By the number of the surface.
    pub rolling: Vec<Option<SurfaceSound>>,
    pub skidding: Vec<Option<SurfaceSound>>,
    /// The volume of a skid by how much the wheels slip.
    pub intensity: Curve,
}

impl WheelSounds {
    pub fn load(packs: &PackSet) -> Result<Self> {
        Self::read(&packs.read_path(WHEEL_SURFACES)?).context(WHEEL_SURFACES)
    }

    fn read(file: &[u8]) -> Result<Self> {
        let recordings = recordings(file);
        let mut r = after_chunk(file, SURFACES)?;
        r.skip(8)?;
        let mut sounds: (Vec<_>, Vec<_>) = Default::default();
        for _ in 0..r.len()? {
            sounds.0.push(SurfaceSound::read(&mut r, &recordings)?);
            sounds.1.push(SurfaceSound::read(&mut r, &recordings)?);
        }
        let mut r = after_chunk(file, SKID_INTENSITY)?;
        r.skip(4)?;
        let intensity = Curve::read(&mut r)?;
        Ok(Self { volume: volume(file)?, rolling: sounds.0, skidding: sounds.1, intensity })
    }

    /// Every recording that a ground uses, some of them more than once.
    pub fn recordings(&self) -> impl Iterator<Item = &str> {
        self.rolling.iter().chain(&self.skidding).flatten().map(|sound| sound.recording.as_str())
    }
}

/// One of the places that an engine's sound comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineLayer {
    volume: f32,
    by_rpm: Curve,
    by_throttle: Curve,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EngineSound {
    volume: f32,
    by_speed: Curve,
    by_rpm: Curve,
    by_throttle: Curve,
    by_gear: Curve,
    /// The highest engine speed of the car.
    top_rpm: f32,
    /// How much of its speed the engine seems to have in each gear.
    rpm_by_gear: Curve,
    /// The exhaust, the engine and the body.
    layers: [EngineLayer; 3],
}

impl EngineSound {
    pub fn load(packs: &PackSet, path: &str) -> Result<Self> {
        Self::read(&packs.read_path(path)?).with_context(|| path.to_string())
    }

    fn read(file: &[u8]) -> Result<Self> {
        let mut r = after_chunk(file, ENGINE)?;
        r.skip(4)?;
        let top_rpm = r.f32()?;
        let mut curve = || Curve::read(&mut r);
        let [by_speed, _by_distance, by_rpm, by_throttle] = [curve()?, curve()?, curve()?, curve()?];
        let shares = [[curve()?, curve()?], [curve()?, curve()?], [curve()?, curve()?]];
        // Whether it evens the volumes out is only on for the Canyon car, and makes little difference.
        let (stays_in_range, _evens_volumes, bend) = (r.u32()?, r.u32()?, r.f32()?);
        ensure!((stays_in_range, bend) == (1, 1.0), "an engine of another kind");
        let (by_gear, rpm_by_gear) = (Curve::read(&mut r)?, Curve::read(&mut r)?);

        let mut r = after_chunk(file, ENGINE_LAYERS)?;
        r.skip(4)?;
        let mut layers = Vec::new();
        for (place, [by_rpm, by_throttle]) in shares.into_iter().enumerate() {
            let volume = r.f32()?;
            // Its size, place and direction.
            r.skip(28)?;
            let (beside, _angle) = (r.f32()?, r.f32()?);
            // The engine points ahead, and the player listens from behind.
            let volume = if place == 1 { volume * beside } else { volume };
            layers.push(EngineLayer { volume, by_rpm, by_throttle });
        }
        let layers = layers.try_into().ok().context("an engine has three layers")?;
        Ok(Self {
            volume: volume(file)?,
            by_speed,
            by_rpm,
            by_throttle,
            by_gear,
            top_rpm,
            rpm_by_gear,
            layers,
        })
    }

    /// The volume of the whole engine.
    pub fn volume(&self, kmh: f32, rpm: f32, throttle: f32, gear: u32) -> f32 {
        self.volume
            * self.by_speed.at(kmh)
            * self.by_rpm.at(rpm)
            * self.by_throttle.at(throttle)
            * self.by_gear.at(gear as f32)
    }

    /// The speed of an engine among recordings from `slowest` to `fastest`.
    pub fn recorded_rpm(&self, rpm: f32, gear: u32, slowest: f32, fastest: f32) -> f32 {
        const RANGE: [f32; 2] = [2000.0, 10_000.0];
        let rpm = rpm.abs() / self.top_rpm * RANGE[1] * self.rpm_by_gear.at(gear as f32);
        between([slowest, fastest], RANGE, rpm)
    }

    /// The shares of the exhaust, the engine and the body at a speed among the recordings.
    pub fn shares(&self, rpm: f32, throttle: f32) -> [f32; 3] {
        self.layers.each_ref().map(|l| l.volume * l.by_rpm.at(rpm) * l.by_throttle.at(throttle))
    }
}

/// A sound that follows the speed of the car, such as the rumble of its body.
#[derive(Clone, Debug, PartialEq)]
pub struct SpeedSound {
    volume: f32,
    by_speed: Curve,
    sound: SurfaceSound,
}

impl SpeedSound {
    pub fn load(packs: &PackSet, name: &str) -> Result<Self> {
        let path = format!("{AUDIO}\\{name}.Sound.Gbx");
        Self::read(&packs.read_path(&path)?).context(path)
    }

    fn read(file: &[u8]) -> Result<Self> {
        // The file starts with its class, which has the number of this chunk.
        const CLASS_ENDS: usize = 13;
        let mut r = after_chunk(file.get(CLASS_ENDS..).context("short file")?, BY_SPEED)?;
        r.skip(4)?;
        let sound = SurfaceSound::read(&mut r, &recordings(file))?.context("no recording")?;
        let mut r = after_chunk(file, SPEED_CURVES)?;
        // The highest engine speed.
        r.skip(4)?;
        Ok(Self { volume: volume(file)?, by_speed: Curve::read(&mut r)?, sound })
    }

    pub fn volume(&self, kmh: f32) -> f32 {
        self.volume * self.by_speed.at(kmh) * self.sound.volume(kmh)
    }

    pub fn pitch(&self, kmh: f32) -> f32 {
        self.sound.pitch(kmh)
    }
}

/// How much a sound differs each time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spread {
    lower: f32,
    higher: f32,
    volume: f32,
}

impl Spread {
    /// The spread in a sound's file, or none.
    pub fn read(file: &[u8]) -> Self {
        let read = || -> Result<Self> {
            let mut r = after_chunk(file, SPREAD)?;
            r.skip(4)?;
            let (lower, higher) = (r.f32()?, r.f32()?);
            r.skip(8)?;
            Ok(Self { lower, higher, volume: r.f32()? })
        };
        read().unwrap_or_default()
    }

    /// The factors of the pitch and the volume for a throw of six dice, each from 0 to 1.
    pub fn factors(&self, dice: [f32; 6]) -> [f32; 2] {
        let [a, b, c, d, e, f] = dice;
        [spread(self.lower, self.higher, [a, b, c]), spread(self.volume, self.volume, [d, e, f])]
    }
}

fn spread(lower: f32, higher: f32, dice: [f32; 3]) -> f32 {
    let change: f32 = dice.iter().map(|die| (lower + higher) * die - lower).sum();
    if change >= 0.0 { 1.0 + change } else { 1.0 / (1.0 - change) }
}

/// A sound with several recordings, of which the game plays one.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// Their file names.
    pub recordings: Vec<String>,
    pub spread: Spread,
    volume: f32,
    /// How loud it is by the strength of the hit.
    loudness: Option<Curve>,
    /// Light hits have other recordings than hard ones.
    goes_by_strength: bool,
}

impl Shot {
    pub fn load(packs: &PackSet, name: &str) -> Result<Self> {
        let path = format!("{AUDIO}\\{name}.Sound.Gbx");
        let read = || {
            let file = packs.read_path(&path)?;
            let shared = file.windows(HIT_LOUDNESS.len()).any(|name| name == HIT_LOUDNESS.as_bytes());
            let loudness = match shared {
                true => Some(loudness(&packs.read_path(&format!("{AUDIO}\\{HIT_LOUDNESS}"))?)?),
                false => loudness(&file).ok(),
            };
            Self::read(&file, loudness)
        };
        read().context(path)
    }

    fn read(file: &[u8], loudness: Option<Curve>) -> Result<Self> {
        const BY_STRENGTH: u32 = 3;
        let recordings: Vec<_> = recordings(file).into_iter().map(|(_, name)| name).collect();
        ensure!(!recordings.is_empty(), "no recordings");
        // How to choose is the last number before the end.
        let choice = file.len().checked_sub(8).context("short file")?;
        let goes_by_strength = Reader::new(&file[choice..]).u32()? == BY_STRENGTH;
        Ok(Self { recordings, spread: Spread::read(file), volume: volume(file)?, loudness, goes_by_strength })
    }

    pub fn volume(&self, strength: f32) -> f32 {
        /// How much quieter than the loudest the lightest hit is.
        const RANGE_DB: f32 = 60.0;
        let below = self.loudness.as_ref().map_or(0.0, |curve| 1.0 - curve.at(strength));
        self.volume * 10f32.powf(-RANGE_DB / 20.0 * below)
    }

    /// Choose a recording with a die from 0 to 1, and not the last one again if there is a choice.
    pub fn choose(&self, strength: f32, last: Option<usize>, die: f32) -> usize {
        const SHARPNESS: f32 = 50.0;
        let count = self.recordings.len();
        let place = strength * (count + 1) as f32;
        let weight = |index: usize| match self.goes_by_strength {
            true => 1.0 / (1.0 + SHARPNESS * (place - (index + 1) as f32).abs()),
            false if count > 1 && last == Some(index) => 0.0,
            false => 1.0,
        };
        let mut left = die * (0..count).map(weight).sum::<f32>();
        let chosen = (0..count).find(|&index| {
            left -= weight(index);
            left < 0.0
        });
        chosen.unwrap_or(count - 1)
    }
}

fn loudness(file: &[u8]) -> Result<Curve> {
    let at = file.windows(4).rposition(|bytes| bytes == SKID_INTENSITY.to_le_bytes());
    let mut r = Reader::new(&file[at.context("no loudness")? + 4..]);
    r.skip(4)?;
    Curve::read(&mut r)
}

/// Which sound a hit makes on each ground, by the ground's number.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundHits {
    sounds: Vec<Option<String>>,
    /// The number of the ground that stands in for those without a sound.
    default: usize,
}

impl GroundHits {
    /// `part` is what hits the ground, `Body` or `Wheel`.
    pub fn load(packs: &PackSet, part: &str) -> Result<Self> {
        let path = format!("Vehicles\\Cars\\CommonMedia\\{part}.ParticleMaterialImpactModel.Gbx");
        Self::read(&packs.read_path(&path)?).context(path)
    }

    fn read(file: &[u8]) -> Result<Self> {
        let names = references(file, ".Sound.gbx");
        let at = file.windows(4).rposition(|bytes| bytes == GROUND_HITS.to_le_bytes());
        let mut r = Reader::new(&file[at.context("no grounds")? + 4..]);
        r.skip(8)?;
        let mut known: Vec<(u32, Option<String>)> = Vec::new();
        let mut sounds = Vec::new();
        for _ in 0..r.len()? {
            let node = r.u32()?;
            let seen = known.iter().find(|(number, _)| *number == node);
            let sound = match seen {
                _ if node == NONE => None,
                Some((_, sound)) => sound.clone(),
                None => {
                    r.skip(12)?;
                    let sound = r.u32()?;
                    let sound = names.iter().find(|(number, _)| *number == sound);
                    while r.u32()? != FACADE {}
                    let sound = sound.map(|(_, name)| name.trim_end_matches(".Sound.gbx").to_string());
                    known.push((node, sound.clone()));
                    sound
                }
            };
            sounds.push(sound);
        }
        Ok(Self { sounds, default: r.u32()? as usize })
    }

    /// The name of the ground's sound.
    pub fn sound(&self, material: u8) -> Option<&str> {
        let sound = |ground: usize| self.sounds.get(ground)?.as_deref();
        sound(usize::from(material)).or_else(|| sound(self.default))
    }

    pub fn sounds(&self) -> impl Iterator<Item = &str> {
        self.sounds.iter().flatten().map(String::as_str)
    }
}

/// How loud the game plays a recording.
pub fn volume(file: &[u8]) -> Result<f32> {
    let mut r = after_chunk(file, VOLUME)?;
    r.skip(8)?;
    let volume = r.f32()?;
    ensure!((0.0..=16.0).contains(&volume), "a volume of {volume}");
    Ok(volume)
}

/// These files are small and their chunks have no sizes, so look for the chunk's number.
fn after_chunk(file: &[u8], chunk: u32) -> Result<Reader<'_>> {
    let at = file.windows(4).position(|bytes| bytes == chunk.to_le_bytes());
    Ok(Reader::new(&file[at.with_context(|| format!("no chunk {chunk:08X}"))? + 4..]))
}

/// The recordings among a file's references, by the number that the rest of the file calls them.
fn recordings(file: &[u8]) -> Vec<(u32, String)> {
    references(file, ".wav")
}

fn references(file: &[u8], ending: &str) -> Vec<(u32, String)> {
    let name = |at: usize| {
        let mut r = Reader::new(&file[at..]);
        let name = r.string().ok().filter(|name| name.len() < 64 && name.ends_with(ending))?;
        Some((r.u32().ok()?, name))
    };
    (0..file.len()).filter_map(name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::Game as Install;

    #[test]
    fn curves_join_their_points_and_stay_level_outside() {
        let points = vec![[1.0, 0.0], [3.0, 1.0], [4.0, 0.5]];
        let curve = Curve { points, has_steps: false, is_smooth: false };
        let heights = [0.0, 1.0, 2.0, 3.0, 3.5, 9.0].map(|x| curve.at(x));
        assert_eq!(heights, [0.0, 0.0, 0.5, 1.0, 0.75, 0.5]);
        assert_eq!(between([0.5, 1.5], [10.0, 20.0], 15.0), 1.0);
        let steps = Curve { has_steps: true, ..curve.clone() };
        assert_eq!([1.0, 2.9, 3.5].map(|x| steps.at(x)), [0.0, 0.0, 1.0]);
        let smooth = Curve { is_smooth: true, ..curve };
        assert_eq!([1.5, 2.0].map(|x| smooth.at(x)), [0.156_25, 0.5]);
    }

    fn shot(goes_by_strength: bool) -> Shot {
        let points = vec![[0.0, 0.0], [1.0, 1.0]];
        Shot {
            recordings: ["a", "b", "c", "d"].map(str::to_string).to_vec(),
            spread: Spread { lower: 0.1, higher: 0.2, volume: 0.1 },
            volume: 0.5,
            loudness: Some(Curve { points, has_steps: false, is_smooth: false }),
            goes_by_strength,
        }
    }

    #[test]
    fn harder_hits_are_louder_and_have_recordings_of_their_own() {
        let hit = shot(true);
        assert_eq!(hit.volume(1.0), 0.5);
        assert!((hit.volume(2.0 / 3.0) - 0.05).abs() < 1e-5);
        assert_eq!([0.2, 0.4, 0.8].map(|strength| hit.choose(strength, None, 0.5)), [0, 1, 3]);
        let any = shot(false);
        assert_eq!([0.0, 0.3, 0.6, 0.99].map(|die| any.choose(1.0, Some(0), die)), [1, 1, 2, 3]);
    }

    #[test]
    fn a_spread_changes_the_pitch_and_the_volume_a_little() {
        let spread = shot(true).spread;
        assert_eq!(Spread::default().factors([0.9; 6]), [1.0, 1.0]);
        let [high, loud] = spread.factors([1.0; 6]);
        let [low, quiet] = spread.factors([0.0; 6]);
        assert!((high - 1.6).abs() < 1e-5 && (loud - 1.3).abs() < 1e-5);
        assert!((low - 1.0 / 1.3).abs() < 1e-5 && (quiet - 1.0 / 1.3).abs() < 1e-5);
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn every_ground_has_a_hit_sound() {
        let packs = Install::locate(None).unwrap().open().unwrap();
        for part in ["Body", "Wheel"] {
            let hits = GroundHits::load(&packs, part).unwrap();
            let expected = [
                (gearbox_engine::surface::GRASS, "TextureHitGrass"),
                (gearbox_engine::surface::ICE, "TextureHitIce"),
                (gearbox_engine::surface::WOOD, "TextureHitWood"),
                (gearbox_engine::surface::CONCRETE, "TextureHitConcrete"),
                (gearbox_engine::surface::ASPHALT, "TextureHitConcrete"),
            ];
            for (ground, sound) in expected {
                assert_eq!(hits.sound(ground), Some(sound), "{part} {ground}");
            }
            for name in hits.sounds() {
                Shot::load(&packs, name).unwrap();
            }
        }
        let body = Shot::load(&packs, "BodyHit").unwrap();
        assert!(body.goes_by_strength && body.recordings.len() == 10);
        assert_eq!(body.loudness.as_ref().unwrap().at(0.0), 0.55);
        assert!(body.volume(1.0) > 0.39 && body.volume(0.2) < 0.1);
        let wheels = Shot::load(&packs, "WheelsHit").unwrap();
        assert!(!wheels.goes_by_strength && wheels.volume(0.2) < wheels.volume(1.0) / 3.0);
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn icy_roads_skid_without_the_whistle_of_ice() {
        let packs = Install::locate(None).unwrap().open().unwrap();
        let wheels = WheelSounds::load(&packs).unwrap();
        let skid = |surface: u8| wheels.skidding[surface as usize].as_ref().unwrap().recording.as_str();
        assert_eq!(skid(gearbox_engine::surface::ICE), "SkidsOnIce.wav");
        assert_eq!(skid(gearbox_engine::surface::ROAD_ICE), "SkidsOnWood.wav");
        assert_eq!(wheels.intensity.at(1.0), 1.0);
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn the_body_rumbles_louder_with_speed_and_not_at_rest() {
        let packs = Install::locate(None).unwrap().open().unwrap();
        let body = SpeedSound::load(&packs, "BodyVibrations").unwrap();
        let volumes = [0.0, 50.0, 325.0, 600.0].map(|kmh| body.volume(kmh));
        let expected = [0.0, 0.0, 0.25, 0.5];
        assert!(volumes.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6), "{volumes:?}");
    }

    #[test]
    #[ignore = "requires local game packs"]
    fn coasting_gets_louder_and_higher_with_speed() {
        let packs = Install::locate(None).unwrap().open().unwrap();
        let coasting = SpeedSound::load(&packs, "WaterWake").unwrap();
        assert_eq!(coasting.volume(3.0), 0.0);
        let loudness = coasting.volume(150.0) / coasting.volume(60.0);
        assert!((loudness - 1.5).abs() < 1e-5, "{loudness}");
        assert_eq!([15.0, 70.0].map(|kmh| coasting.pitch(kmh)), [0.4, 1.5]);
    }
}
