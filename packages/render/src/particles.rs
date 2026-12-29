//! Flames, smoke and dirt around a driven car. The pictures come from the packs. How these particles
//! move, and how many leave the wheels, follows the game's own emitters.

use anyhow::Result;
use gearbox_engine::surface;
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::Texture;
use glam::{Mat4, Vec3};

use crate::frame::{Frame, Ground, Wheel};
use crate::mesh::{DrawList, Instance, Mesh, MeshId, Pass, TextureId, UNLIT, Vertex};
use crate::models::{Nozzle, VisualGpu, body_transform};
use crate::renderer::Renderer;
use crate::skids::{Skids, Track, Tracks};
use crate::visual::{TexData, tex_data};
use crate::water::{Sprays, Water, immersion};

const FOLDER: &str = "Vehicles\\Media\\Texture\\Image";
const MOST_PARTICLES: usize = 4000;
const FLAME_PICTURES_PER_SECOND: f32 = 30.0;
/// How high above the ground particles start.
const GROUND_GAP: f32 = 0.03;
/// The same scatter in every run keeps pictures comparable.
const SEED: u32 = 0x9E37_79B9;

/// A picture with a grid of flames or puffs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    Turbo,
    SuperTurbo,
    Nitro,
    Backfire,
    Glow,
    BurntSmoke,
    AsphaltSmoke,
    DirtSmoke,
    SandSmoke,
    SnowSmoke,
    DirtChunks,
    SandChunks,
    SnowChunks,
}

impl Sheet {
    const ALL: [Self; 13] = [
        Self::Turbo,
        Self::SuperTurbo,
        Self::Nitro,
        Self::Backfire,
        Self::Glow,
        Self::BurntSmoke,
        Self::AsphaltSmoke,
        Self::DirtSmoke,
        Self::SandSmoke,
        Self::SnowSmoke,
        Self::DirtChunks,
        Self::SandChunks,
        Self::SnowChunks,
    ];

    fn file(self) -> &'static str {
        match self {
            Self::Turbo => "AnimBoost_Turbo_D",
            Self::SuperTurbo => "AnimBoost_Turbo2_D",
            Self::Nitro => "AnimNitro_D",
            Self::Backfire => "AnimFire_D",
            Self::Glow => "Sparkle",
            Self::BurntSmoke => "SmokeWLightmap_D",
            Self::AsphaltSmoke => "AsphaltSmoke",
            Self::DirtSmoke => "DirtSmoke",
            Self::SandSmoke => "SandSmoke",
            Self::SnowSmoke => "SnowSmoke",
            Self::DirtChunks => "DirtGravels",
            Self::SandChunks => "Sand",
            Self::SnowChunks => "Snow",
        }
    }

    fn grid(self) -> Grid {
        match self {
            Self::Glow | Self::AsphaltSmoke => Grid::Single,
            _ if self.pass() == Pass::Flame => Grid::Flames,
            _ => Grid::Puffs,
        }
    }

    fn pass(self) -> Pass {
        match self {
            Self::Turbo | Self::SuperTurbo | Self::Nitro | Self::Backfire | Self::Glow => Pass::Flame,
            _ => Pass::Smoke,
        }
    }
}

/// A picture of what cars do to the ground. Regions have their own of some, in the colors of their
/// dirt and sand.
pub(crate) fn car_picture(packs: &PackSet, region: &str, name: &str) -> Result<Texture> {
    let own = format!("{region}\\Media\\Texture CarFx\\Image\\Car{name}.dds");
    if let Ok(bytes) = packs.read_path(&own) {
        return Texture::decode(&own, bytes);
    }
    let shared = format!("{FOLDER}\\{name}.dds");
    Texture::decode(&shared, packs.read_path(&shared)?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Grid {
    Single,
    Puffs,
    Flames,
}

impl Grid {
    const ALL: [Self; 3] = [Self::Single, Self::Puffs, Self::Flames];

    fn size(self) -> [usize; 2] {
        match self {
            Self::Single => [1, 1],
            Self::Puffs => [4, 4],
            Self::Flames => [16, 4],
        }
    }

    fn cells(self) -> usize {
        let [columns, rows] = self.size();
        columns * rows
    }
}

/// The pictures that the user can choose for themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Replaceable {
    AsphaltMarks,
    DirtMarks,
    GrassMarks,
    AsphaltSmoke,
    DirtSmoke,
}

/// The pictures, read but not on the GPU yet.
pub struct Sheets {
    pictures: Vec<(Sheet, TexData)>,
    lit_smoke: Option<TexData>,
    tracks: Tracks,
    sprays: Sprays,
}

impl Sheets {
    /// Read what there is for a region. Without a picture, its particles aren't drawn.
    pub fn read(packs: &PackSet, region: &str, bc: bool) -> Self {
        let read = |sheet: Sheet| -> Result<(Sheet, TexData)> {
            Ok((sheet, tex_data(&car_picture(packs, region, sheet.file())?, bc)?))
        };
        let report =
            |sheet| read(sheet).inspect_err(|e| gearbox_platform::log!("{sheet:?} particles: {e:#}")).ok();
        let pictures = Sheet::ALL.into_iter().filter_map(report).collect();
        let lit_smoke = car_picture(packs, region, LIT_SMOKE)
            .and_then(|picture| tex_data(&picture, bc))
            .inspect_err(|e| gearbox_platform::log!("light in smoke: {e:#}"))
            .ok()
            .map(|picture| TexData { format: picture.format.remove_srgb_suffix(), ..picture });
        Self { pictures, lit_smoke, tracks: Tracks::read(packs, region, bc), sprays: Sprays::read(packs, bc) }
    }

    pub fn len(&self) -> usize {
        self.pictures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pictures.is_empty()
    }
}

/// A usual value, and the farthest that a particle's own can be from it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spread(f32, f32);

/// How often a wheel throws one up.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spacing {
    Meters(f32),
    Seconds(f32),
}

/// Four points of a line over a life from 0 to 1.
type Line = [[f32; 2]; 4];

/// How the particles of a wheel move and look, from the game's emitters.
#[derive(Debug, PartialEq)]
struct Style {
    sheet: Sheet,
    spacing: Spacing,
    /// How fast it leaves on its own, in any direction above the ground.
    burst: f32,
    life: Spread,
    size: Spread,
    /// How many times its size it is.
    growth: Line,
    /// How many times wider than high it is.
    widening: Line,
    /// Pulls it down below zero, and lifts it above.
    weight: Spread,
    friction: Spread,
    opacity: Spread,
    fading: Line,
    /// Each takes one shade of gray between two points of this line.
    shades: Line,
    /// Whether it plays its pictures and turns as it flies, instead of
    /// keeping one still. More intensity throws more of these, bigger and
    /// faster, and others bigger and denser.
    is_film: bool,
}

const EVEN: Line = [[0.0, 1.0], [0.3, 1.0], [0.6, 1.0], [1.0, 1.0]];
const LOOSE_GROWTH: Line = [[0.0, 0.5], [0.2, 0.8], [0.8, 1.6], [1.0, 2.0]];

const DIRT_SMOKE: Style = Style {
    sheet: Sheet::DirtSmoke,
    spacing: Spacing::Meters(0.4),
    burst: 0.0,
    life: Spread(0.5, 0.2),
    size: Spread(0.35, 0.4),
    growth: [[0.0, 0.5], [0.2, 1.0], [0.8, 2.0], [1.0, 2.0]],
    widening: EVEN,
    weight: Spread(5.0, 0.5),
    friction: Spread(5.0, 3.0),
    opacity: Spread(0.45, 0.4),
    fading: [[0.0, 1.0], [0.1, 0.9], [0.5, 0.4], [1.0, 0.0]],
    shades: [[0.0, 0.515], [0.25, 0.738], [0.8, 0.888], [1.0, 1.0]],
    is_film: false,
};
const SNOW_SMOKE: Style = Style {
    sheet: Sheet::SnowSmoke,
    spacing: Spacing::Meters(0.15),
    life: Spread(0.3, 0.2),
    size: Spread(0.7, 0.4),
    growth: LOOSE_GROWTH,
    ..DIRT_SMOKE
};
const SAND_SMOKE: Style = Style { sheet: Sheet::SandSmoke, size: Spread(1.5, 0.4), ..SNOW_SMOKE };
const DIRT_CHUNKS: Style = Style {
    sheet: Sheet::DirtChunks,
    life: Spread(0.4, 0.2),
    size: Spread(0.4, 0.35),
    growth: [[0.0, 0.8], [0.3, 1.0], [0.6, 1.0], [1.0, 1.2]],
    widening: [[0.0, 1.0], [0.2, 1.0], [0.5, 1.0], [1.0, 1.5]],
    weight: Spread(-8.0, 3.0),
    friction: Spread(4.0, 3.0),
    opacity: Spread(1.0, 0.0),
    fading: [[0.0, 0.5], [0.3, 1.0], [0.7, 1.0], [1.0, 0.0]],
    shades: [[0.0, 1.0], [0.3, 0.591], [0.6, 0.279], [1.0, 0.061]],
    ..DIRT_SMOKE
};
const SNOW_CHUNKS: Style = Style {
    sheet: Sheet::SnowChunks,
    spacing: Spacing::Meters(0.1),
    life: Spread(0.3, 0.2),
    size: Spread(0.3, 0.35),
    ..DIRT_CHUNKS
};
const SAND_CHUNKS: Style = Style {
    sheet: Sheet::SandChunks,
    spacing: Spacing::Meters(0.05),
    life: Spread(0.25, 0.2),
    size: Spread(0.1, 0.35),
    ..DIRT_CHUNKS
};
/// Bursts to its full size, then only fades.
const BURNT_SMOKE: Style = Style {
    sheet: Sheet::BurntSmoke,
    spacing: Spacing::Seconds(1.0 / 150.0),
    burst: 4.0,
    life: Spread(1.0, 0.0),
    size: Spread(0.4, 0.1),
    growth: [[0.0, 1.0], [0.2, 2.5], [0.4, 4.0], [1.0, 4.0]],
    widening: EVEN,
    weight: Spread(-5.0, 0.0),
    friction: Spread(1.0, 0.0),
    opacity: Spread(0.5, 0.0),
    fading: [[0.0, 0.0], [0.1, 1.0], [0.6, 1.0], [1.0, 0.0]],
    shades: EVEN,
    is_film: true,
};
const ICE_SMOKE: Style = Style {
    sheet: Sheet::AsphaltSmoke,
    spacing: Spacing::Meters(0.25),
    burst: 0.0,
    life: Spread(1.0, 1.0),
    size: Spread(0.7, 0.6),
    growth: [[0.0, 1.0], [0.3, 1.3], [0.6, 1.6], [1.0, 2.0]],
    weight: Spread(0.2, 0.2),
    friction: Spread(0.2, 0.2),
    opacity: Spread(0.1, 0.15),
    fading: [[0.0, 0.7], [0.2, 0.5], [0.9, 0.0], [1.0, 0.0]],
    is_film: false,
    ..BURNT_SMOKE
};

const BLOWN_DIRT: Style = Style {
    spacing: Spacing::Meters(0.3),
    life: Spread(0.4, 0.2),
    size: Spread(1.2, 0.3),
    growth: [[0.0, 0.3], [0.25, 1.0], [0.8, 1.2], [1.0, 1.5]],
    ..DIRT_SMOKE
};
const BLOWN_SNOW: Style = Style {
    sheet: Sheet::SnowSmoke,
    spacing: Spacing::Seconds(0.02),
    life: Spread(0.25, 0.2),
    growth: [[0.0, 0.3], [0.25, 1.0], [0.8, 1.0], [1.0, 1.0]],
    ..BLOWN_DIRT
};
const BLOWN_SAND: Style =
    Style { sheet: Sheet::SandSmoke, spacing: Spacing::Seconds(0.01), size: Spread(1.5, 0.3), ..BLOWN_SNOW };

/// The value of a line through these points at a part from 0 to 1.
fn on_line(line: &[[f32; 2]], part: f32) -> f32 {
    let between = line.windows(2).find(|ends| part <= ends[1][0]);
    let Some(&[[start, from], [end, to]]) = between.and_then(|ends| ends.first_chunk()) else {
        return line.last().map_or(1.0, |[_, last]| *last);
    };
    from + (to - from) * (part - start) / (end - start)
}

#[derive(Clone)]
struct Particle {
    style: &'static Style,
    cell: usize,
    at: Vec3,
    velocity: Vec3,
    weight: f32,
    friction: f32,
    age: f32,
    life: f32,
    size: f32,
    opacity: f32,
    shade: f32,
    /// In whole turns.
    turn: f32,
    turns_per_meter: f32,
}

impl Particle {
    /// Friction ends in a steady speed, at which it carries the weight.
    fn advance(&mut self, seconds: f32) {
        let steady = Vec3::Y * self.weight / self.friction;
        let kept = (-self.friction * seconds).exp();
        let excess = self.velocity - steady;
        self.at += steady * seconds + excess * (1.0 - kept) / self.friction;
        self.velocity = steady + excess * kept;
        self.turn += self.turns_per_meter * self.velocity.length() * seconds;
        self.age += seconds;
    }
}

/// What a wheel throws up from the ground.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Spray<'a> {
    styles: &'a [&'static Style],
    /// How much of the car's velocity the particles take along.
    follows: f32,
    /// And what they add to it: to the left, up and ahead.
    kick: Vec3,
    /// How likely it is that one leaves where it could.
    chance: f32,
    /// Smoke of slipping tires is stronger the more they slip.
    intensity: f32,
}

/// Smoke drifts back at this speed, in metres a second.
const DRIFT: Vec3 = Vec3::new(0.0, 0.0, -0.5);

/// What leaves a wheel of a car that moves so fast to the left, up and ahead. `burnt` is how much its
/// tire smokes.
fn spray(wheel: &Wheel, moves: Vec3, burns: bool, burnt: f32) -> Option<Spray<'static>> {
    /// From this speed on, squared, dirt always flies.
    const DIRTY_SPEED: f32 = 720.0;
    if !wheel.contact {
        return None;
    }
    let with_car = Spray { styles: &[], follows: 1.0, kick: Vec3::ZERO, chance: 1.0, intensity: 1.0 };
    match wheel.material {
        surface::DIRT | surface::DIRT_ROAD | surface::GRAVEL => {
            let [aside, ahead] = if burns { [0.6, 0.3] } else { [0.1, 0.1] };
            Some(Spray {
                styles: &[&DIRT_SMOKE, &DIRT_CHUNKS],
                kick: Vec3::new(aside * moves.x, 3.0, ahead * moves.z),
                chance: (moves.length_squared() / DIRTY_SPEED).min(1.0),
                ..with_car
            })
        }
        surface::SAND => Some(Spray { styles: &[&SAND_SMOKE, &SAND_CHUNKS], ..with_car }),
        surface::SNOW => Some(Spray { styles: &[&SNOW_SMOKE, &SNOW_CHUNKS], ..with_car }),
        surface::ICE | surface::ROAD_ICE => wheel.slipping.then_some(Spray {
            styles: &[&ICE_SMOKE],
            kick: DRIFT,
            intensity: wheel.slip,
            ..with_car
        }),
        // Grass only gets marks.
        surface::GRASS | surface::GREEN | surface::WET_GRASS => None,
        surface::WATER | surface::WET_ASPHALT | surface::WET_PAVEMENT => None,
        _ => (burnt > 0.0).then_some(Spray {
            styles: &[&BURNT_SMOKE],
            follows: 0.0,
            kick: Vec3::new(moves.x, 0.0, moves.z) * 0.5 + DRIFT,
            intensity: burnt,
            ..with_car
        }),
    }
}

/// What a reactor blows off this ground.
fn blown_dust(ground: &Ground) -> Option<&'static Style> {
    match ground.material {
        surface::DIRT | surface::DIRT_ROAD | surface::GRAVEL => Some(&BLOWN_DIRT),
        surface::SNOW => Some(&BLOWN_SNOW),
        surface::SAND => Some(&BLOWN_SAND),
        _ => None,
    }
}

/// Where the dust leaves the ground that a wheel's reactor blows at. The faster the car, the further
/// ahead.
fn dusty_spot(wheel: Vec3, ground: &Ground, velocity: Vec3) -> Option<Vec3> {
    const ABOVE_GROUND: f32 = 0.3;
    const STEEPEST: f32 = 1e-5;
    if ground.normal.y.abs() < STEEPEST {
        return None;
    }
    let level = Vec3::new(velocity.x, 0.0, velocity.z);
    let ahead = ground.below / 5.0 * (level.length() / 20.0).min(1.0) - 0.5;
    let over = wheel + level.normalize_or_zero() * ahead;
    let height = (over - ground.at).dot(ground.normal) / ground.normal.y;
    Some(over - Vec3::Y * (height - ABOVE_GROUND))
}

/// Something on the car that particles leave.
#[derive(Clone, Copy, Default)]
struct Source {
    /// The part of a particle that it still owes of its styles.
    owed: [f32; 2],
    /// Where it left the last ones.
    left: Option<Vec3>,
}

/// How much the tires smoke on hard ground. It takes a while in a burnout, or in a long fast slide.
#[derive(Clone, Default)]
struct BurntTires {
    burning: f32,
    slipping: [f32; 4],
}

impl BurntTires {
    /// The seconds until a burnout smokes the most.
    const BURNOUT: f32 = 10.0;
    /// And a slide at `SLIDE_SPEED`, in metres a second.
    const SLIDE: f32 = 6.0;
    const SLIDE_SPEED: f32 = 30.0;

    /// How much each tire smokes, when the car moves so fast to the left, up and ahead.
    fn update(&mut self, frame: &Frame, moves: Vec3, seconds: f32) -> [f32; 4] {
        self.burning = if frame.burning { self.burning + seconds } else { 0.0 };
        let burnout = smoldering(self.burning / Self::BURNOUT);
        // The more it goes sideways.
        let sideways = ((moves.normalize_or(Vec3::Z).x.abs() - 0.1) / 0.1).clamp(0.0, 1.0);
        std::array::from_fn(|index| {
            let wheel = &frame.wheels[index];
            let since = &mut self.slipping[index];
            *since = if wheel.slipping { *since + seconds } else { 0.0 };
            if !wheel.contact {
                return 0.0;
            }
            let [aside, _, ahead] = wheel.position;
            // In front, only the tire that trails does.
            let turns = if ahead < 0.0 {
                1.0
            } else if (aside < 0.0) != (moves.x < 0.0) {
                sideways
            } else {
                0.0
            };
            let slide = (*since / Self::SLIDE).min(1.0) * moves.length() / Self::SLIDE_SPEED;
            (burnout + 0.5 * turns * smoldering(slide)).min(1.0)
        })
    }
}

/// Nothing below 0.3, and from there ever faster up to 1.
fn smoldering(part: f32) -> f32 {
    const STARTS: f32 = 0.3;
    let part = ((part - STARTS) / (1.0 - STARTS)).clamp(0.0, 1.0);
    part.exp_m1() / 1f32.exp_m1()
}

/// Like its signs, a reactor boost burns green and a super one red.
fn reactor_flame(frame: &Frame) -> Option<FlameLook> {
    match frame.reactor_level() {
        0 => None,
        1 => Some((Sheet::Turbo, GREEN)),
        _ => Some((Sheet::SuperTurbo, UNTINTED)),
    }
}

/// The green of a reactor's signs, laid over the yellow flame. The packs have
/// no green one.
const GREEN: [f32; 3] = [0.4, 1.1, 0.15];
const UNTINTED: [f32; 3] = [1.0; 3];

/// A flame's picture and the color over it.
type FlameLook = (Sheet, [f32; 3]);

struct Flame {
    look: FlameLook,
    nozzle: Nozzle,
    /// Its width and length.
    size: [f32; 2],
    strength: f32,
    /// Whether light gathers at its start.
    glows: bool,
}

impl Flame {
    /// The strip of a reactor in the game's emitters.
    const REACTOR: [f32; 2] = [0.375, 0.45];
    /// The strip at the exhaust, which starts a little inside of it.
    const EXHAUST: [f32; 2] = [0.25, 0.3];
    const EXHAUST_DEPTH: f32 = 0.1;
    const EXHAUST_GLOW: f32 = 0.14;

    fn at_exhaust(sheet: Sheet, exhaust: Nozzle, strength: f32) -> Self {
        let at = exhaust.at - exhaust.towards * Self::EXHAUST_DEPTH;
        let nozzle = Nozzle { at, ..exhaust };
        Self { look: (sheet, UNTINTED), nozzle, size: Self::EXHAUST, strength, glows: true }
    }
}

/// The fire out of the exhaust when the driver lets go of the gas.
#[derive(Clone, Default)]
struct Backfire {
    /// How long the gas has been held, up to a second.
    held: f32,
    /// How long the fire still burns.
    left: f32,
}

impl Backfire {
    const BURNS: f32 = 0.1;
    const FULL: f32 = 0.999;
    const RELEASED: f32 = 0.99;

    /// Whether it goes off now.
    fn update(&mut self, gas: f32, seconds: f32) -> bool {
        self.left = (self.left - seconds).max(0.0);
        if gas >= Self::RELEASED {
            self.held = (self.held + gas * seconds).min(1.0);
            return false;
        }
        let goes_off = std::mem::take(&mut self.held) >= Self::FULL;
        if goes_off {
            self.left = Self::BURNS;
        }
        goes_off
    }
}

#[derive(Clone)]
pub struct Particles {
    /// The cells of each grid.
    cells: [Vec<MeshId>; 3],
    textures: Vec<(Sheet, TextureId)>,
    /// The pictures that the user chose instead.
    replaced: Vec<(Sheet, TextureId)>,
    live: Vec<Particle>,
    wheels: [Source; 4],
    reactors: [Source; 4],
    tires: BurntTires,
    turbo_strength: f32,
    backfire: Backfire,
    /// The last reactor boost's flame.
    reactor: FlameLook,
    skids: Skids,
    water: Water,
    clock: f32,
    random: u32,
}

/// The picture of burnt smoke lit from four sides, each in a channel.
const LIT_SMOKE: &str = "SmokeWLightmap_LM";

/// Put a picture on the GPU.
pub fn upload(renderer: &mut Renderer, picture: &TexData) -> TextureId {
    let mips: Vec<&[u8]> = picture.mips.iter().map(Vec::as_slice).collect();
    let size = [picture.width, picture.height];
    renderer.add_texture_layers(picture.format, size, picture.layers, &mips)
}

impl Particles {
    pub fn new(renderer: &mut Renderer, sheets: &Sheets) -> Self {
        let cells = Grid::ALL
            .map(|grid| (0..grid.cells()).map(|cell| renderer.add_mesh(&card(grid.size(), cell))).collect());
        let lit_smoke = sheets.lit_smoke.as_ref().map(|picture| upload(renderer, picture));
        let upload = |(sheet, picture): &(Sheet, TexData)| {
            let texture = upload(renderer, picture);
            let is_lit = *sheet == Sheet::BurntSmoke && lit_smoke.is_some();
            (*sheet, if is_lit { renderer.add_surface(texture, [lit_smoke, None], None) } else { texture })
        };
        Self {
            cells,
            textures: sheets.pictures.iter().map(upload).collect(),
            replaced: Vec::new(),
            live: Vec::new(),
            wheels: Default::default(),
            reactors: Default::default(),
            tires: BurntTires::default(),
            turbo_strength: 0.0,
            backfire: Backfire::default(),
            reactor: (Sheet::Turbo, GREEN),
            skids: Skids::new(renderer, &sheets.tracks),
            water: Water::new(renderer, &sheets.sprays),
            clock: 0.0,
            random: SEED,
        }
    }

    /// The same pictures for another car.
    pub fn another(&self) -> Self {
        let mut other = self.clone();
        other.clear();
        other.skids.clear();
        other
    }

    /// Use these pictures from now on, and the game's own for the others.
    pub fn replace(&mut self, pictures: &[(Replaceable, TextureId)]) {
        let mut tracks = Vec::new();
        self.replaced.clear();
        for (place, texture) in pictures {
            match place {
                Replaceable::AsphaltMarks => tracks.push((Track::Asphalt, *texture)),
                Replaceable::DirtMarks => tracks.push((Track::Dirt, *texture)),
                Replaceable::GrassMarks => tracks.push((Track::Grass, *texture)),
                Replaceable::AsphaltSmoke => self.replaced.push((Sheet::AsphaltSmoke, *texture)),
                Replaceable::DirtSmoke => self.replaced.push((Sheet::DirtSmoke, *texture)),
            }
        }
        self.skids.replace(tracks);
    }

    /// Wipe the marks of the tires off the ground.
    pub fn wipe(&mut self) {
        self.skids.clear();
    }

    pub fn clear(&mut self) {
        self.live.clear();
        self.wheels = Default::default();
        self.reactors = Default::default();
        self.tires = BurntTires::default();
        self.water.clear();
        self.turbo_strength = 0.0;
        self.backfire = Backfire::default();
    }

    /// The seconds that the particles have been moving for.
    pub fn clock(&self) -> f32 {
        self.clock
    }

    /// A number from -1 to 1.
    fn scatter(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    /// Move on with the car, whose reactors blow from these nozzles. Tells whether the exhaust
    /// backfires now.
    pub fn update(&mut self, frame: &Frame, reactors: &[Nozzle], seconds: f32) -> bool {
        const TURBO_RISE: f32 = 8.0;
        const TURBO_FALL: f32 = 5.0;
        self.clock += seconds;
        self.skids.update(frame, seconds);
        self.water.update(frame, reactors, seconds);
        self.live.iter_mut().for_each(|particle| particle.advance(seconds));
        self.live.retain(|particle| particle.age < particle.life);
        self.reactor = reactor_flame(frame).unwrap_or(self.reactor);
        let change = if frame.has_turbo() { TURBO_RISE } else { -TURBO_FALL };
        self.turbo_strength = (self.turbo_strength + change * seconds).clamp(0.0, 1.0);
        let velocity = Vec3::from(frame.velocity());
        let moves = Vec3::from_array([0, 1, 2].map(|axis| velocity.dot(frame.axis(axis).into())));
        let burnt = self.tires.update(frame, moves, seconds);
        for (index, burnt) in burnt.into_iter().enumerate() {
            self.throw_up(frame, index, moves, burnt, seconds);
        }
        self.blow_dust(frame, seconds);
        self.backfire.update(frame.controls.gas, seconds)
    }

    fn throw_up(&mut self, frame: &Frame, index: usize, moves: Vec3, burnt: f32, seconds: f32) {
        /// Nothing flies from wheels that are wetter.
        const WET: f32 = 0.5;
        let wheel = &frame.wheels[index];
        let middle = body_transform(frame).transform_point3(wheel.position.into());
        let is_dry = frame.wetness <= WET
            && frame.water.is_none_or(|surface| immersion(wheel, middle.y, surface) <= 0.0);
        let Some(spray) = spray(wheel, moves, frame.burning, burnt).filter(|_| is_dry) else {
            self.wheels[index].left = None;
            return;
        };
        let to = middle - Vec3::from(frame.axis(1)) * (wheel.radius - GROUND_GAP);
        self.wheels[index] = self.leave(self.wheels[index], &spray, to, frame, seconds);
    }

    /// Up reactors stir the ground below the car.
    fn blow_dust(&mut self, frame: &Frame, seconds: f32) {
        /// How far beside a wheel its reactor is.
        const BESIDE: f32 = 0.75;
        /// The most that dust flies aside, in metres a second.
        const ASIDE: f32 = 3.0;
        const RISE: f32 = 0.25;
        let ground = frame.ground.filter(|_| frame.blows_dust);
        let Some((ground, style)) = ground.and_then(|ground| Some((ground, blown_dust(&ground)?))) else {
            self.reactors = Default::default();
            return;
        };
        let body = body_transform(frame);
        let velocity = Vec3::from(frame.velocity());
        let speed = velocity.x.hypot(velocity.z);
        for (index, wheel) in frame.wheels.iter().enumerate() {
            let outwards = Vec3::X * wheel.position[0].signum();
            let reactor = body.transform_point3(Vec3::from(wheel.position) + outwards * BESIDE);
            let Some(to) = dusty_spot(reactor, &ground, velocity) else { continue };
            let spray = Spray {
                styles: &[style],
                follows: 0.25,
                kick: outwards * ASIDE * (self.scatter() * 0.5 + 0.5) + Vec3::Y * RISE,
                chance: 1.0,
                intensity: 1.0 + (ground.below / 3.0).min(1.0) + (speed / 40.0).min(1.0),
            };
            self.reactors[index] = self.leave(self.reactors[index], &spray, to, frame, seconds);
        }
    }

    /// Leave particles on the way of a source to where it is now.
    fn leave(&mut self, source: Source, spray: &Spray, to: Vec3, frame: &Frame, seconds: f32) -> Source {
        /// One that moves further at once was put there by a respawn.
        const LONGEST_WAY: f32 = 4.0;
        let from = source.left.filter(|from| from.distance(to) < LONGEST_WAY).unwrap_or(to);
        let mut next = Source { left: Some(to), ..source };
        for (owed, style) in next.owed.iter_mut().zip(spray.styles) {
            let due = match style.spacing {
                Spacing::Meters(meters) => from.distance(to) / meters,
                Spacing::Seconds(period) if style.is_film => seconds / period * spray.intensity,
                Spacing::Seconds(period) => seconds / period,
            };
            let before = *owed;
            *owed = (before + due).fract();
            for place in 1..=(before + due) as usize {
                let is_thrown = self.scatter() * 0.5 + 0.5 < spray.chance;
                if is_thrown && self.live.len() < MOST_PARTICLES {
                    let at = from.lerp(to, (place as f32 - before) / due);
                    let particle = self.throw(style, spray, at, frame);
                    self.live.push(particle);
                }
            }
        }
        next
    }

    fn throw(&mut self, style: &'static Style, spray: &Spray, at: Vec3, frame: &Frame) -> Particle {
        /// Neither may be zero.
        const LEAST: f32 = 0.01;
        /// The most a film turns either way, in turns a metre.
        const TURNING: f32 = 0.2;
        let axes = [0, 1, 2].map(|axis| Vec3::from(frame.axis(axis)));
        let kick: Vec3 = axes.into_iter().zip(spray.kick.to_array()).map(|(axis, speed)| axis * speed).sum();
        let rise = self.scatter().abs();
        let (sideways, ahead) = (self.scatter() * std::f32::consts::PI).sin_cos();
        let flat = (axes[0] * sideways + axes[2] * ahead) * (1.0 - rise * rise).sqrt();
        let burst = (axes[1] * rise + flat) * style.burst;
        let (motion, density) = if style.is_film { (spray.intensity, 1.0) } else { (1.0, spray.intensity) };
        let (turn, turning) = if style.is_film { (self.scatter(), self.scatter()) } else { (0.0, 0.0) };
        let mut own = |Spread(usual, spread): Spread| usual + spread * self.scatter();
        Particle {
            style,
            at,
            velocity: Vec3::from(frame.velocity()) * spray.follows + kick + burst * motion,
            weight: own(style.weight) * motion,
            friction: own(style.friction).max(LEAST),
            age: 0.0,
            life: own(style.life).max(LEAST),
            size: own(style.size).max(0.0) * spray.intensity,
            opacity: own(style.opacity) * density,
            shade: on_line(&style.shades, own(Spread(0.5, 0.5))),
            cell: self.pick(style.sheet),
            turn,
            turns_per_meter: turning * TURNING,
        }
    }

    fn pick(&mut self, sheet: Sheet) -> usize {
        let cells = sheet.grid().cells();
        ((self.scatter() * 0.5 + 0.5) * cells as f32) as usize % cells
    }

    pub fn draw(&self, list: &mut DrawList, car: &VisualGpu, frame: &Frame, eye: Vec3) {
        self.skids.draw(list);
        self.water.draw(list, eye);
        for particle in &self.live {
            let style = particle.style;
            let part = particle.age / particle.life;
            let height = particle.size * on_line(&style.growth, part);
            let mut place = facing(particle.at, eye, height);
            place.x_axis *= on_line(&style.widening, part);
            place *= turned(particle.turn);
            let opacity = (particle.opacity * on_line(&style.fading, part)).clamp(0.0, 1.0);
            let shade = particle.shade;
            let mut show = |sheet, cell, opacity| {
                self.tinted_card(list, sheet, cell, place, [shade, shade, shade, opacity]);
            };
            if !style.is_film {
                show(style.sheet, particle.cell, opacity);
            } else if self.has_replaced(Sheet::AsphaltSmoke) {
                // The user's own picture of it doesn't move.
                show(Sheet::AsphaltSmoke, 0, opacity);
            } else {
                let last = style.sheet.grid().cells() - 1;
                let picture = part * (last + 1) as f32;
                let cell = (picture as usize).min(last);
                show(style.sheet, cell, opacity * (1.0 - picture.fract()));
                show(style.sheet, (cell + 1).min(last), opacity * picture.fract());
            }
        }
        let body = body_transform(frame);
        for (index, flame) in self.flames(car, frame).iter().enumerate() {
            let start = body.transform_point3(flame.nozzle.at);
            let towards = body.transform_vector3(flame.nozzle.towards);
            // Neighbours shouldn't flicker as one.
            let cell = (self.clock * FLAME_PICTURES_PER_SECOND) as usize + index * 17;
            let (sheet, [red, green, blue]) = flame.look;
            let cell = cell % sheet.grid().cells();
            let [width, length] = flame.size;
            let place = along(start, towards, eye, [width, length * flame.strength]);
            self.tinted_card(list, sheet, cell, place, [red, green, blue, flame.strength]);
            if flame.glows {
                let mouth = start + towards * Flame::EXHAUST_DEPTH;
                let glow = facing(mouth, eye, Flame::EXHAUST_GLOW);
                self.tinted_card(list, Sheet::Glow, 0, glow, glow_tint(sheet, flame.strength));
            }
        }
    }

    fn flames(&self, car: &VisualGpu, frame: &Frame) -> Vec<Flame> {
        const VISIBLE: f32 = 0.05;
        let mut flames = Vec::new();
        let boost = frame.reactor_power();
        if boost > VISIBLE {
            flames.extend(car.reactors(frame).into_iter().map(|nozzle| Flame {
                look: self.reactor,
                nozzle,
                size: Flame::REACTOR,
                strength: boost,
                glows: false,
            }));
        }
        let Some(exhaust) = car.exhaust(frame) else { return flames };
        if self.turbo_strength > VISIBLE {
            flames.push(Flame::at_exhaust(Sheet::Nitro, exhaust, self.turbo_strength));
        }
        if self.backfire.left > 0.0 {
            flames.push(Flame::at_exhaust(Sheet::Backfire, exhaust, 1.0));
        }
        flames
    }

    fn has_replaced(&self, sheet: Sheet) -> bool {
        self.replaced.iter().any(|(kind, _)| *kind == sheet)
    }

    fn tinted_card(&self, list: &mut DrawList, sheet: Sheet, cell: usize, transform: Mat4, tint: [f32; 4]) {
        let mut textures = self.replaced.iter().chain(&self.textures);
        let Some(&(_, texture)) = textures.find(|(kind, _)| *kind == sheet) else { return };
        let mesh = self.cells[sheet.grid() as usize][cell];
        list.instances.push(Instance { mesh, texture, transform, tint, pass: sheet.pass() });
    }
}

/// The round glow in the exhaust takes its flame's color.
fn glow_tint(flame: Sheet, strength: f32) -> [f32; 4] {
    let [red, green, blue] = if flame == Sheet::Nitro { [0.2, 0.8, 2.5] } else { [2.0, 1.0, 0.3] };
    [red, green, blue, strength]
}

/// A picture's cell on a card one unit wide and high, standing on its origin.
pub(crate) fn card([columns, rows]: [usize; 2], cell: usize) -> Mesh {
    const INSET: f32 = 0.02;
    let (column, row) = ((cell % columns) as f32, (cell / columns) as f32);
    let corner = |x: f32, y: f32| {
        let inside = |part: f32| part.clamp(INSET, 1.0 - INSET);
        Vertex {
            pos: [x - 0.5, y, 0.0],
            normal: UNLIT,
            color: [255; 4],
            uv: [(column + inside(x)) / columns as f32, (row + inside(1.0 - y)) / rows as f32],
            light: [0; 2],
        }
    };
    Mesh {
        vertices: vec![corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)],
        indices: vec![0, 1, 2, 0, 2, 3],
    }
}

/// A card around `at` that faces the eye.
pub(crate) fn facing(at: Vec3, eye: Vec3, size: f32) -> Mat4 {
    let towards = (eye - at).normalize_or(Vec3::Z);
    let side = Vec3::Y.cross(towards).normalize_or(Vec3::X);
    let up = towards.cross(side);
    let origin = at - up * size * 0.5;
    Mat4::from_cols(
        (side * size).extend(0.0),
        (up * size).extend(0.0),
        towards.extend(0.0),
        origin.extend(1.0),
    )
}

/// Turns a card around its middle.
fn turned(turns: f32) -> Mat4 {
    let middle = Vec3::Y * 0.5;
    Mat4::from_translation(middle)
        * Mat4::from_rotation_z(turns * std::f32::consts::TAU)
        * Mat4::from_translation(-middle)
}

/// A card from `start` along a flame, turned around it to face the eye.
fn along(start: Vec3, towards: Vec3, eye: Vec3, [width, length]: [f32; 2]) -> Mat4 {
    let side = towards.cross(eye - start).try_normalize().unwrap_or_else(|| towards.any_orthonormal_vector());
    Mat4::from_cols(
        (side * width).extend(0.0),
        (towards * length).extend(0.0),
        side.cross(towards).extend(0.0),
        start.extend(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_ground_always_flies_and_hard_ground_only_smokes_from_burnt_tires() {
        let on = |material| Wheel { contact: true, slip: 1.0, material, ..Wheel::default() };
        let kind =
            |wheel: Wheel, burnt| spray(&wheel, Vec3::Z * 20.0, false, burnt).map(|it| it.styles[0].sheet);
        assert_eq!(kind(on(surface::DIRT), 0.0), Some(Sheet::DirtSmoke));
        assert_eq!(kind(on(surface::ASPHALT), 0.0), None);
        assert_eq!(kind(on(surface::ASPHALT), 0.5), Some(Sheet::BurntSmoke));
        assert_eq!(kind(on(surface::GRASS), 1.0), None);
        assert_eq!(kind(on(surface::ICE), 1.0), None);
        assert_eq!(kind(Wheel { slipping: true, ..on(surface::ICE) }, 0.0), Some(Sheet::AsphaltSmoke));
        assert_eq!(kind(Wheel { contact: false, ..on(surface::DIRT) }, 0.0), None);
        let chance = |speed| spray(&on(surface::DIRT), Vec3::Z * speed, false, 0.0).unwrap().chance;
        assert_eq!((chance(0.0), chance(12.0), chance(50.0)), (0.0, 0.2, 1.0));
    }

    #[test]
    fn dust_leaves_the_ground_ahead_of_a_fast_car_and_none_leaves_a_road() {
        let ground = Ground { at: Vec3::Y * 2.0, normal: Vec3::Y, below: 5.0, material: surface::DIRT };
        let spot = |speed| dusty_spot(Vec3::Y * 7.0, &ground, Vec3::Z * speed).unwrap();
        assert!(spot(40.0).abs_diff_eq(Vec3::new(0.0, 2.3, 0.5), 1e-5));
        assert!(spot(0.0).abs_diff_eq(Vec3::new(0.0, 2.3, 0.0), 1e-5));
        assert_eq!(blown_dust(&ground).map(|style| style.sheet), Some(Sheet::DirtSmoke));
        assert!(blown_dust(&Ground { material: surface::ASPHALT, ..ground }).is_none());
    }

    #[test]
    fn a_burnout_smokes_after_three_seconds_and_most_after_ten() {
        let mut frame = crate::frame::still();
        frame.burning = true;
        frame.wheels.iter_mut().for_each(|wheel| wheel.contact = true);
        let after = |seconds| BurntTires::default().update(&frame, Vec3::ZERO, seconds)[0];
        assert_eq!((after(2.9), after(10.0), after(20.0)), (0.0, 1.0, 1.0));
        assert!(after(5.0) > 0.0 && after(5.0) < after(7.0));
    }

    #[test]
    fn burnt_smoke_bursts_to_its_full_size_and_turns_around_its_middle() {
        assert_eq!([0.0, 0.4, 0.9].map(|part| on_line(&BURNT_SMOKE.growth, part)), [1.0, 4.0, 4.0]);
        let middle = Vec3::Y * 0.5;
        assert!(turned(0.3).transform_point3(middle).abs_diff_eq(middle, 1e-6));
        assert!(turned(0.5).transform_point3(Vec3::ZERO).abs_diff_eq(Vec3::Y, 1e-6));
    }

    #[test]
    fn friction_leaves_a_particle_at_the_speed_that_carries_its_weight() {
        let particle = |steps: usize| {
            let mut particle = Particle {
                style: &DIRT_SMOKE,
                cell: 0,
                at: Vec3::ZERO,
                velocity: Vec3::X * 20.0,
                weight: 5.0,
                friction: 5.0,
                age: 0.0,
                life: 1.0,
                size: 1.0,
                opacity: 1.0,
                shade: 1.0,
                turn: 0.0,
                turns_per_meter: 0.0,
            };
            (0..steps).for_each(|_| particle.advance(4.0 / steps as f32));
            particle
        };
        let (once, often) = (particle(1), particle(100));
        assert!(once.velocity.abs_diff_eq(Vec3::Y, 1e-3) && once.at.abs_diff_eq(often.at, 1e-3));
    }

    #[test]
    fn a_flame_stands_on_its_nozzle_and_shows_its_side_to_the_eye() {
        let eye = Vec3::new(0.0, 0.0, 10.0);
        let place = along(Vec3::ZERO, Vec3::NEG_Y, eye, [0.5, 2.0]);
        assert!(place.transform_point3(Vec3::Y).abs_diff_eq(Vec3::NEG_Y * 2.0, 1e-5));
        assert!(place.x_axis.truncate().dot(eye).abs() < 1e-5);
        let middle = facing(Vec3::X, eye, 3.0).transform_point3(Vec3::Y * 0.5);
        assert!(middle.abs_diff_eq(Vec3::X, 1e-5));
    }

    #[test]
    fn only_a_second_of_full_gas_backfires_and_only_once() {
        const TICK: f32 = 0.01;
        let release_after = |ticks: usize| {
            let mut backfire = Backfire::default();
            assert!(!(0..ticks).any(|_| backfire.update(1.0, TICK)));
            (backfire.update(0.0, TICK), backfire.update(0.0, TICK), backfire.left > 0.0)
        };
        assert_eq!(release_after(50), (false, false, false));
        assert_eq!(release_after(110), (true, false, true));
    }

    #[test]
    fn particles_grow_along_their_line() {
        let sizes = [0.0, 0.1, 0.5, 0.9, 1.0].map(|part| on_line(&DIRT_SMOKE.growth, part));
        for (size, expected) in sizes.into_iter().zip([0.5, 0.75, 1.5, 2.0, 2.0]) {
            assert!((size - expected).abs() < 1e-5, "{size} {expected}");
        }
    }
}
