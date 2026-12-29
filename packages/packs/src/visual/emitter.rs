//! The sparks and the fog that the packs' items throw out.

use super::*;
use crate::prefab::Ctx;
use anyhow::{Context, bail, ensure};
use gearbox_gbx::reader::Reader;

/// Comes between the model of an emitter and its expressions.
const NO_NODE: u32 = u32::MAX;
/// The place, a drift, the strength and how often particles leave. The others are the same everywhere
/// but for the color, which only a skin changes.
const EXPRESSIONS: usize = 4;
/// The nozzles of all models face this way.
const AHEAD: [f32; 3] = [0.0, 0.0, 1.0];
const MODEL_FILE: &str = ".particlemodel.gbx";
const TEXTURE_FILE: &str = ".texture.gbx";
const PICTURE_FILE: &str = ".dds";
// The parts of a particle model.
const SPAWN: u32 = 0x090c5000;
const LIFE: u32 = 0x090c6000;
const MOTION: u32 = 0x090c6001;
const LOOK: u32 = 0x090c6002;

/// How bright and in which color particles are that a map's author chose a color for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Tint {
    /// From 0 to 1 around the color circle.
    pub hue: f32,
    pub lightness: f32,
}

/// `cos(time / slowness - delay)`, where the time is in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Pulse {
    pub slowness: f32,
    pub delay: f32,
}

impl Pulse {
    /// The share of the particles that leave at a time. None do while the wave is below zero.
    pub fn share(self, milliseconds: f32) -> f32 {
        (milliseconds / self.slowness - self.delay).cos().max(0.0)
    }
}

/// How the particles of an emitter leave, move and look. All lengths are in metres, and all spreads
/// are the distance from the least to the most.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Particles {
    pub per_second: f32,
    pub speed: f32,
    pub speed_spread: f32,
    /// How far they can stray from the emitter's direction, in degrees.
    pub cone: f32,
    /// They start in a ring around the direction, between these distances.
    pub ring: [f32; 2],
    /// And between these places along the direction.
    pub along: [f32; 2],
    pub life: f32,
    /// A share of the life.
    pub life_spread: f32,
    pub size: f32,
    /// A share of the size.
    pub size_spread: f32,
    /// How many times their size they are at the end.
    pub end_size: f32,
    pub gravity: f32,
    pub drag: f32,
    /// How many seconds of its way a particle covers as a streak.
    pub streak: f32,
    pub opacity: f32,
    /// The shares of the life in which they appear and vanish.
    pub fades: [f32; 2],
    /// The columns and rows of the pictures in the texture.
    pub grid: [u32; 2],
    /// Whether they shine. Others are lit like smoke.
    pub shines: bool,
    pub texture: TextureId,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Emitter {
    pub position: [f32; 3],
    /// Where the particles go.
    pub direction: [f32; 3],
    pub pulse: Option<Pulse>,
    /// Whether it only works while the podium shows the best of a match.
    pub for_ceremony: bool,
    pub particles: Particles,
}

impl Emitter {
    pub fn placed(&self, place: Transform) -> Self {
        let turned = |v: [f32; 3]| {
            std::array::from_fn(|row| (0..3).map(|column| place[row * 3 + column] * v[column]).sum())
        };
        Self { position: point(place, self.position), direction: turned(self.direction), ..self.clone() }
    }
}

/// The numbers in `float3(1,2,3)`. A single one stands for all three.
fn vector(expression: &str) -> Result<[f32; 3]> {
    let inside = expression
        .strip_prefix("float3(")
        .and_then(|rest| rest.strip_suffix(')'))
        .with_context(|| format!("vector {expression:?}"))?;
    let numbers = inside.split(',').map(|part| part.trim().parse()).collect::<Result<Vec<f32>, _>>()?;
    match numbers[..] {
        [all] => Ok([all; 3]),
        [x, y, z] => Ok([x, y, z]),
        _ => bail!("vector {expression:?}"),
    }
}

/// When particles leave, and whether only the ceremony of a podium lets them, which turns this dial up.
fn frequency(expression: &str) -> Result<(Option<Pulse>, bool)> {
    const CEREMONY: &str = "*Freq";
    match expression.strip_suffix(CEREMONY) {
        Some(expression) => Ok((pulse(expression)?, true)),
        None => Ok((pulse(expression)?, false)),
    }
}

fn pulse(expression: &str) -> Result<Option<Pulse>> {
    if expression == "1" {
        return Ok(None);
    }
    let wave = expression
        .strip_prefix("cos(Time/")
        .and_then(|rest| rest.strip_suffix(')'))
        .with_context(|| format!("frequency {expression:?}"))?;
    let (slowness, delay) = wave.split_once('-').unwrap_or((wave, "0"));
    Ok(Some(Pulse { slowness: slowness.parse()?, delay: delay.parse()? }))
}

/// The model's reference and the expressions of an emitter, if one is at `at`.
fn expressions(bytes: &[u8], at: usize) -> Option<(u32, [String; EXPRESSIONS])> {
    const FIRST: &[u8] = b"float3(";
    let mut r = Reader::new(bytes);
    r.skip(at).ok()?;
    let model = r.u32().ok()?;
    if r.u32().ok()? != NO_NODE || !bytes.get(r.pos() + 4..)?.starts_with(FIRST) {
        return None;
    }
    let texts: Vec<_> = (0..EXPRESSIONS).map(|_| r.string()).collect::<Result<_>>().ok()?;
    Some((model, texts.try_into().ok()?))
}

/// The values of a part of a particle model, after its version.
fn values(bytes: &[u8], part: u32) -> Result<Reader<'_>> {
    // The first chunk has the number of its class, which stands before it.
    let is_first = matches!(part, SPAWN | LIFE);
    let id = part.to_le_bytes();
    let wanted = if is_first { [id, id].concat() } else { id.to_vec() };
    let at = bytes.windows(wanted.len()).position(|part| part == wanted);
    let mut r = Reader::new(bytes);
    r.skip(at.with_context(|| format!("particles without {part:#x}"))? + wanted.len() + 4)?;
    Ok(r)
}

fn numbers<const N: usize>(r: &mut Reader<'_>) -> Result<[f32; N]> {
    let mut numbers = [0.0; N];
    for number in &mut numbers {
        *number = r.f32()?;
    }
    Ok(numbers)
}

/// What a particle model holds, for a texture that was read already.
fn particles(bytes: &[u8], texture: TextureId) -> Result<Particles> {
    let mut spawn = values(bytes, SPAWN)?;
    ensure!(spawn.u32()? >= 4, "old particles");
    spawn.skip(12)?;
    let per_second = spawn.f32()?;
    spawn.skip(24)?;
    let [speed, speed_spread, cone, _] = numbers(&mut spawn)?;
    spawn.u32()?;
    let [nearest, farthest, lowest, highest] = numbers(&mut spawn)?;
    let mut life = values(bytes, LIFE)?;
    let [seconds, life_spread, size, size_spread, _, _, end_size] = numbers(&mut life)?;
    let [gravity, drag] = numbers(&mut values(bytes, MOTION)?)?;
    let mut look = values(bytes, LOOK)?;
    let streak = look.f32()?;
    // A flag, the texture, and two values more.
    look.skip(16)?;
    let opacity = look.f32()?;
    look.skip(4)?;
    let grid = [look.u32()?, look.u32()?];
    look.skip(4)?;
    let fades = numbers(&mut look)?;
    look.skip(8)?;
    let shines = look.u32()? != 0;
    ensure!(grid.iter().all(|&side| (1..=64).contains(&side)), "pictures {grid:?}");
    ensure!(per_second > 0.0 && seconds > 0.0 && size > 0.0, "no particles");
    Ok(Particles {
        per_second,
        speed,
        speed_spread,
        cone,
        ring: [nearest, farthest],
        along: [lowest, highest],
        life: seconds,
        life_spread,
        size,
        size_spread,
        end_size,
        gravity,
        drag,
        streak,
        opacity,
        fades,
        grid,
        shines,
        texture,
    })
}

/// The models that a file is made of, one after the other.
fn layers(bytes: &[u8]) -> Vec<&[u8]> {
    let start = [SPAWN.to_le_bytes(), SPAWN.to_le_bytes()].concat();
    let starts: Vec<_> = (0..bytes.len()).filter(|&at| bytes[at..].starts_with(&start)).collect();
    let ends = starts.iter().skip(1).copied().chain([bytes.len()]);
    starts.iter().zip(ends).map(|(&start, end)| &bytes[start..end]).collect()
}

/// The number of the texture of a part, among the files that its model refers to.
fn texture_number(layer: &[u8]) -> Result<u32> {
    let mut look = values(layer, LOOK)?;
    look.skip(8)?;
    look.u32()
}

/// Everything that a particle model throws out at once, each with the path of its picture.
/// The particles' own [`Particles::texture`] is their place in this list.
pub fn read_particles(packs: &PackSet, path: &str) -> Result<Vec<(Particles, String)>> {
    let bytes = packs.read_path(path)?;
    let head = crate::unpack::parse_head(&bytes).with_context(|| format!("reading {path}"))??;
    let read = |(place, layer): (usize, &[u8])| {
        let texture = head.ref_path(path, texture_number(layer)?).context("particles without a texture")?;
        let picture = referenced(&packs.read_path(&texture)?, &texture, PICTURE_FILE)?;
        Ok((particles(layer, place)?, picture))
    };
    layers(&bytes).into_iter().enumerate().map(read).collect()
}

/// The file with this ending that another one refers to.
fn referenced(bytes: &[u8], path: &str, ending: &str) -> Result<String> {
    let head = crate::unpack::parse_head(bytes).with_context(|| format!("reading {path}"))??;
    let files = head.ref_files.keys().filter_map(|&index| head.ref_path(path, index));
    files
        .into_iter()
        .find(|file| norm(file).ends_with(ending))
        .with_context(|| format!("no {ending} in {path}"))
}

impl VisualCache {
    /// The emitters of an effect, on a mesh of their own.
    pub(super) fn effect(&mut self, ctx: &Ctx<'_>, start: usize) -> Vec<Part> {
        let mut emitters = Vec::new();
        for at in start..ctx.buf.len() {
            let Some((model, expressions)) = expressions(ctx.buf, at) else { continue };
            let Some(path) = ctx.layout.head.ref_path(ctx.path, model) else { continue };
            if !norm(&path).ends_with(MODEL_FILE) {
                continue;
            }
            match self.emitter(&path, &expressions) {
                Ok(emitter) => emitters.push(emitter),
                Err(error) => self.report("effect", &path, format!("{error:#}")),
            }
        }
        if emitters.is_empty() {
            return Vec::new();
        }
        self.meshes.push(Mesh { name: ctx.path.into(), emitters, ..Mesh::default() });
        vec![Part { mesh: self.meshes.len() - 1, chain: Vec::new(), dynamic: false, number: None }]
    }

    fn emitter(&mut self, path: &str, expressions: &[String; EXPRESSIONS]) -> Result<Emitter> {
        let [offset, _, _, leaving] = expressions;
        let position = vector(offset)?;
        let bytes = self.read(path)?;
        let texture = referenced(&bytes, path, TEXTURE_FILE)?;
        let picture = referenced(&self.read(&texture)?, &texture, PICTURE_FILE)?;
        let texture = self.texture(&picture)?;
        let (pulse, for_ceremony) = frequency(leaving)?;
        Ok(Emitter {
            position,
            direction: AHEAD,
            pulse,
            for_ceremony,
            particles: particles(&bytes, texture)?,
        })
    }

    /// The color in the settings of a sparkler's skin.
    pub(super) fn tint_of(&self, archive: &str) -> Option<Tint> {
        let folder = archive.trim_end_matches(".zip");
        let settings = self.packs.read_skin(&format!("{folder}\\Skin.json")).ok()?;
        tint(&settings)
    }
}

/// The files look like JSON, but have `=` before some values.
fn tint(settings: &[u8]) -> Option<Tint> {
    const USUAL_LIGHTNESS: f32 = 0.5;
    let settings = String::from_utf8_lossy(settings);
    let number = |name: &str| -> Option<f32> {
        let (_, rest) = settings.split_once(name)?;
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | ':' | '='));
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    let lightness = number("EmitterHueLightness").unwrap_or(USUAL_LIGHTNESS);
    Some(Tint { hue: number("EmitterLinearHue01")?, lightness })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_become_places_and_pulses() {
        assert_eq!(vector("float3(0,0,5)").unwrap(), [0.0, 0.0, 5.0]);
        assert_eq!(vector("float3(0)").unwrap(), [0.0; 3]);
        assert!(vector("Position").is_err());
        assert_eq!(pulse("1").unwrap(), None);
        let wave = pulse("cos(Time/500-0.5)").unwrap().unwrap();
        assert_eq!(wave, Pulse { slowness: 500.0, delay: 0.5 });
        assert!((wave.share(250.0) - 1.0).abs() < 1e-6);
        assert_eq!(wave.share(250.0 + 500.0 * std::f32::consts::PI), 0.0);
        assert!(pulse("Speed").is_err());
        assert_eq!(frequency("cos(Time/500-0.5)*Freq").unwrap(), (Some(wave), true));
        assert_eq!(frequency("1").unwrap(), (None, false));
    }

    #[test]
    fn a_sparkler_takes_the_color_of_its_skin() {
        let aqua = tint(b"{ FxSystem = {\r\n\tEmitterLinearHue01 = 0.500\r\n} }").unwrap();
        assert_eq!(aqua, Tint { hue: 0.5, lightness: 0.5 });
        let white = tint(br#"{"EmitterLinearHue01": 0, "EmitterHueLightness": 1.0}"#).unwrap();
        assert_eq!(white.lightness, 1.0);
        assert_eq!(tint(b"{}"), None);
    }
}
