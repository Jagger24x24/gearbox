//! The spray and the bubbles around a car in water. What flies off, and when, comes from the effects
//! of the game's cars. The wake isn't drawn, as it bends the light behind it.

use anyhow::Result;
use gearbox_packs::packs::PackSet;
use gearbox_packs::visual::{Texture, read_particles};
use glam::{Vec2, Vec3};

use crate::effects::motion;
use crate::frame::{Frame, Wheel};
use crate::mesh::{DrawList, Instance, MeshId, Pass, TextureId};
use crate::models::{Nozzle, body_transform};
use crate::particles::{card, facing, upload};
use crate::renderer::Renderer;
use crate::visual::{TexData, rgba_mips, tex_data};

const FOLDER: &str = "Vehicles\\MotionParticleEmitterModel\\Water";

const MOST_PARTICLES: usize = 2500;
/// Bubbles leave the rest of the space to the spray.
const MOST_BUBBLES: usize = 800;
const SEED: u32 = 0x1234_5679;
/// Faster than this, in metres a second, a car that isn't falling hard bounces off the water.
const BOUNCE_SPEED: f32 = 30.0;
/// How long a splash or a bounce lasts, in seconds.
const SPLASH_SECONDS: f32 = 0.25;
/// A fall this fast makes the biggest splash.
const HARDEST_FALL: f32 = 50.0;
/// How far a reactor reaches.
const REACTOR_REACH: f32 = 4.0;
const REACTOR_IS_ON: f32 = 0.05;
/// The pictures are gray, but the sun makes drops white. Set by eye.
const BRIGHTNESS: f32 = 2.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Spray,
    Splash,
    BigSplash,
    ReactorSpray,
    SideSpray,
    SmallBubbles,
    Bubbles,
    ReactorBubbles,
}

impl Kind {
    const ALL: [Self; 8] = [
        Self::Spray,
        Self::Splash,
        Self::BigSplash,
        Self::ReactorSpray,
        Self::SideSpray,
        Self::SmallBubbles,
        Self::Bubbles,
        Self::ReactorBubbles,
    ];

    fn is_bubbles(self) -> bool {
        matches!(self, Self::SmallBubbles | Self::Bubbles | Self::ReactorBubbles)
    }

    fn file(self) -> &'static str {
        match self {
            Self::Spray => "WaterSpray",
            Self::Splash => "WaterSplash",
            Self::BigSplash => "WaterSplashBig",
            Self::ReactorSpray => "WaterSprayAndSteam",
            Self::SideSpray => "WaterSprayThin",
            Self::SmallBubbles => "UnderWaterBubbles_Small",
            Self::Bubbles => "UnderWaterBubbles_Medium",
            Self::ReactorBubbles => "UnderWaterBubbles_Spray",
        }
    }
}

type Model = gearbox_packs::visual::Particles;

/// One kind of particle with its picture, which isn't on the GPU yet.
struct Read {
    kind: Kind,
    model: Model,
    picture: usize,
}

/// The effects, read from the packs.
#[derive(Default)]
pub struct Sprays {
    layers: Vec<Read>,
    pictures: Vec<(String, TexData)>,
}

impl Sprays {
    /// Read what there is. Others aren't drawn.
    pub fn read(packs: &PackSet, bc: bool) -> Self {
        let mut sprays = Self::default();
        for kind in Kind::ALL {
            if let Err(error) = sprays.add(packs, kind, bc) {
                gearbox_platform::log!("{} particles: {error:#}", kind.file());
            }
        }
        sprays
    }

    fn add(&mut self, packs: &PackSet, kind: Kind, bc: bool) -> Result<()> {
        for (model, path) in read_particles(packs, &format!("{FOLDER}\\{}.ParticleModel.Gbx", kind.file()))? {
            let known = self.pictures.iter().position(|(known, _)| *known == path);
            let picture = match known {
                Some(picture) => picture,
                None => {
                    let picture = Texture::decode(&path, packs.read_path(&path)?)?;
                    let picture = if kind.is_bubbles() {
                        rgba_mips(bubbles(picture.rgba8()?))
                    } else {
                        tex_data(&picture, bc)?
                    };
                    self.pictures.push((path, picture));
                    self.pictures.len() - 1
                }
            };
            self.layers.push(Read { kind, model, picture });
        }
        Ok(())
    }
}

/// The pictures of bubbles tell which way their skin faces. Color them like glass: bright at the top
/// and around the edge, and clear in the middle.
fn bubbles(mut picture: image::RgbaImage) -> image::RgbaImage {
    const CLEAR: f32 = 0.12;
    for pixel in picture.pixels_mut() {
        let [right, up, _, shape] = pixel.0.map(|value| f32::from(value) / 255.0);
        let facing = Vec2::new(right, up);
        let edge = facing.length().min(1.0).powi(3);
        let shine = facing.y.clamp(0.0, 1.0);
        let light = 215.0 + 40.0 * shine;
        let seen = CLEAR + (1.0 - CLEAR) * edge.max(shine * shine);
        pixel.0 = [light * 0.9, light, light, shape * seen * 255.0].map(|value| value as u8);
    }
    picture
}

#[derive(Clone)]
struct Layer {
    kind: Kind,
    model: Model,
    texture: TextureId,
    /// A card for each picture in the texture.
    cells: Vec<MeshId>,
}

/// Something that throws out particles for now.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Source {
    kind: Kind,
    /// Tells apart sources of the same kind.
    place: usize,
    at: Vec3,
    towards: Vec3,
    velocity: Vec3,
    /// How many leave, as a share of the usual number.
    rate: f32,
    scale: f32,
    /// What it throws out only shows below this height.
    top: f32,
}

#[derive(Clone)]
struct Drop {
    layer: usize,
    cell: usize,
    start: Vec3,
    velocity: Vec3,
    age: f32,
    life: f32,
    size: f32,
    /// It only shows below this height.
    top: f32,
}

/// The car as it met the water.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    seconds_ago: f32,
    fall: f32,
    kind: Option<Kind>,
}

#[derive(Clone)]
pub struct Water {
    layers: Vec<Layer>,
    drops: Vec<Drop>,
    /// What each layer owes at each place.
    owed: Vec<[f32; 4]>,
    last: Option<Frame>,
    entry: Option<Entry>,
    /// Seconds since the wheels last turned.
    steered: f32,
    random: u32,
}

impl Water {
    pub fn new(renderer: &mut Renderer, sprays: &Sprays) -> Self {
        let textures: Vec<_> = sprays.pictures.iter().map(|(_, picture)| upload(renderer, picture)).collect();
        let layers = sprays.layers.iter().map(|read| Layer {
            kind: read.kind,
            model: read.model.clone(),
            texture: textures[read.picture],
            cells: {
                let grid = read.model.grid.map(|side| side as usize);
                (0..grid[0] * grid[1]).map(|cell| renderer.add_mesh(&card(grid, cell))).collect()
            },
        });
        Self::with_layers(layers.collect())
    }

    fn with_layers(layers: Vec<Layer>) -> Self {
        Self {
            owed: vec![[0.0; 4]; layers.len()],
            layers,
            drops: Vec::new(),
            last: None,
            entry: None,
            steered: f32::INFINITY,
            random: SEED,
        }
    }

    pub fn clear(&mut self) {
        self.drops.clear();
        self.last = None;
        self.entry = None;
        self.steered = f32::INFINITY;
    }

    pub fn update(&mut self, frame: &Frame, reactors: &[Nozzle], seconds: f32) {
        for drop in &mut self.drops {
            drop.age += seconds;
        }
        self.drops.retain(|drop| drop.age < drop.life);
        self.follow(frame, seconds);
        let sources = self.sources(frame, reactors);
        for source in &sources {
            self.throw(source, seconds);
        }
        self.last = Some(*frame);
    }

    /// Notice when the car meets the water and when it steers.
    fn follow(&mut self, frame: &Frame, seconds: f32) {
        self.steered += seconds;
        if let Some(entry) = &mut self.entry {
            entry.seconds_ago += seconds;
        }
        let Some(last) = self.last.filter(|last| frame.continuous_with(last)) else {
            self.entry = None;
            return;
        };
        if last.controls.steer != frame.controls.steer {
            self.steered = 0.0;
        }
        if is_in_water(frame) && !is_in_water(&last) {
            let velocity = Vec3::from(last.velocity());
            let speed = level(velocity).length();
            let kind = if last.is_grounded() {
                None
            } else if -velocity.y * 4.0 > speed || speed < BOUNCE_SPEED {
                Some(Kind::BigSplash)
            } else {
                Some(Kind::Splash)
            };
            self.entry = Some(Entry { seconds_ago: 0.0, fall: hardness(velocity.y), kind });
        }
    }

    fn sources(&self, frame: &Frame, reactors: &[Nozzle]) -> Vec<Source> {
        let Some(surface) = frame.water else { return Vec::new() };
        let mut sources = Vec::new();
        self.add_wheels(&mut sources, frame, surface);
        self.add_entry(&mut sources, frame, surface);
        self.add_bubbles(&mut sources, frame, surface);
        add_reactors(&mut sources, frame, reactors, surface);
        sources
    }

    fn add_wheels(&self, sources: &mut Vec<Source>, frame: &Frame, surface: f32) {
        let body = body_transform(frame);
        let velocity = Vec3::from(frame.velocity());
        let along = level(velocity);
        let speed = along.length() - 2.0;
        let rate = 0.5 + 2.5 * (speed / 100.0).clamp(0.0, 1.0) * (0.33 + 0.67 * frame.wetness);
        let scale = (speed / 50.0).clamp(0.0, 1.5);
        let splash = self.entry.filter(|entry| entry.lasts() && entry.kind == Some(Kind::BigSplash));
        let thrown = splash.map_or(along, |entry| along * 0.7 + Vec3::Y * 4.0 * entry.fall);
        let turning = 1.0 - (self.steered / 0.75).min(1.0);
        for (place, wheel) in frame.wheels.iter().enumerate() {
            let middle = body.transform_point3(wheel.position.into());
            let immersion = immersion(wheel, middle.y, surface);
            if immersion > 0.0 && immersion < 1.0 {
                sources.push(Source {
                    kind: Kind::Spray,
                    place,
                    at: middle + Vec3::Y * (middle.y - surface + 0.2),
                    towards: frame.axis(1).into(),
                    velocity: thrown,
                    rate,
                    scale,
                    top: f32::INFINITY,
                });
            }
            let is_front = wheel.position[2] > 0.0;
            if is_front && immersion > 0.5 && turning > 0.0 {
                let outwards = Vec3::from(frame.axis(0)) * wheel.position[0].signum();
                sources.push(Source {
                    kind: Kind::SideSpray,
                    place,
                    at: middle + outwards * 0.2,
                    towards: outwards,
                    velocity: along,
                    rate: turning * 3.0,
                    scale: 1.0 - self.steered / 1.5,
                    top: surface,
                });
            }
        }
    }

    /// The air that the car takes down with it.
    fn add_bubbles(&self, sources: &mut Vec<Source>, frame: &Frame, surface: f32) {
        const AFTER_ENTRY_SECONDS: f32 = 0.75;
        let body = body_transform(frame);
        let velocity = Vec3::from(frame.velocity());
        let seconds_ago = self.entry.map_or(f32::INFINITY, |entry| entry.seconds_ago);
        let sinking = if frame.is_grounded() { 0.0 } else { (-velocity.y).clamp(0.0, 10.0) };
        let rate = sinking.max(f32::from(seconds_ago < AFTER_ENTRY_SECONDS));
        let bubbles = |kind, place, at, rate, scale| Source {
            kind,
            place,
            at,
            towards: Vec3::Y,
            velocity: velocity * Vec3::new(1.0, 0.2, 1.0),
            rate,
            scale,
            top: surface,
        };
        let mut under_water = 0.0;
        for (place, wheel) in frame.wheels.iter().enumerate() {
            let middle = body.transform_point3(wheel.position.into());
            let immersion = immersion(wheel, middle.y, surface);
            under_water += immersion / frame.wheels.len() as f32;
            let scale = 1.0 - seconds_ago / 2.0;
            if immersion >= 1.0 && rate > 0.0 && scale > 0.0 {
                sources.push(bubbles(Kind::SmallBubbles, place, middle, rate, scale));
            }
        }
        let rate = sinking * 0.5 * under_water;
        if rate > 0.0 {
            sources.push(bubbles(Kind::Bubbles, 0, frame.position().into(), rate, 1.0));
        }
    }

    fn add_entry(&self, sources: &mut Vec<Source>, frame: &Frame, surface: f32) {
        const BURST_SECONDS: f32 = 0.05;
        let Some(entry) = self.entry else { return };
        let position = Vec3::from(frame.position());
        let at = Vec3::new(position.x, surface + 0.1, position.z);
        let along = level(frame.velocity().into());
        let fall = entry.fall;
        let source = |place, kind, at, velocity, rate, scale| Source {
            kind,
            place,
            at,
            towards: Vec3::Y,
            velocity,
            rate,
            scale,
            top: f32::INFINITY,
        };
        match entry.kind {
            Some(kind @ Kind::BigSplash) if entry.seconds_ago < BURST_SECONDS * (1.0 + 3.0 * fall) => {
                let velocity = along * 0.4 + Vec3::Y * (20.0 * fall).max(3.0);
                let scale = (3.0 * fall).max(0.75);
                sources.push(source(0, kind, at, velocity, 1.0 - 0.5 * fall, scale));
            }
            Some(kind @ Kind::Splash) if entry.seconds_ago < BURST_SECONDS => {
                let forward = Vec3::from(frame.axis(2));
                for (place, ahead) in [-0.4, 1.2].into_iter().enumerate() {
                    sources.push(source(place, kind, at + forward * ahead, along, 1.0, 1.0));
                }
            }
            _ => {}
        }
    }

    fn throw(&mut self, source: &Source, seconds: f32) {
        for index in 0..self.layers.len() {
            let Layer { kind, model, .. } = &self.layers[index];
            if *kind != source.kind {
                continue;
            }
            let model = model.clone();
            let owed = &mut self.owed[index][source.place];
            *owed += model.per_second * source.rate * seconds;
            let count = owed.floor();
            *owed -= count;
            let most = if source.kind.is_bubbles() { MOST_BUBBLES } else { MOST_PARTICLES };
            let space = most.saturating_sub(self.drops.len());
            for _ in 0..(count as usize).min(space) {
                let drop = self.drop(index, &model, source, seconds);
                self.drops.push(drop);
            }
        }
    }

    fn drop(&mut self, layer: usize, model: &Model, source: &Source, seconds: f32) -> Drop {
        let (side, ahead) = source.towards.any_orthonormal_pair();
        let around = |turn: f32| side * turn.cos() + ahead * turn.sin();
        let tilt = self.between([model.cone.to_radians().cos(), 1.0]);
        let turn = self.between([0.0, std::f32::consts::TAU]);
        let heading = source.towards * tilt + around(turn) * (1.0 - tilt * tilt).max(0.0).sqrt();
        let speed = model.speed + model.speed_spread * self.between([-0.5, 0.5]);
        let [nearest, farthest] = model.ring;
        let out = self.between([nearest * nearest, farthest * farthest]).sqrt();
        let turn = self.between([0.0, std::f32::consts::TAU]);
        let from = around(turn) * out + source.towards * self.between(model.along);
        let cells = model.grid[0] * model.grid[1];
        Drop {
            layer,
            cell: self.between([0.0, cells as f32]) as usize % cells as usize,
            start: source.at + from * source.scale,
            velocity: source.velocity + heading * speed * source.scale,
            // Spread this frame's drops over the time since the last one.
            age: self.between([0.0, seconds]),
            life: model.life * (1.0 + model.life_spread * self.between([-0.5, 0.5])),
            size: model.size * (1.0 + model.size_spread * self.between([-0.5, 0.5])) * source.scale,
            top: source.top,
        }
    }

    fn between(&mut self, [low, high]: [f32; 2]) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        low + (high - low) * (self.random as f32 / u32::MAX as f32)
    }

    pub fn draw(&self, list: &mut DrawList, eye: Vec3) {
        for drop in &self.drops {
            let Layer { kind, model, texture, cells } = &self.layers[drop.layer];
            let bright = if kind.is_bubbles() { 1.0 } else { BRIGHTNESS };
            let part = drop.age / drop.life;
            let [appears, vanishes] = model.fades;
            let shown = (part / appears.max(1e-3)).min((1.0 - part) / vanishes.max(1e-3)).min(1.0);
            let (moved, _) = motion(drop.velocity, model.gravity, model.drag, drop.age);
            let at = drop.start + moved;
            // The surface hides what is under it.
            if at.y > drop.top || eye.y > drop.top {
                continue;
            }
            let size = drop.size * (1.0 + (model.end_size - 1.0) * part);
            list.instances.push(Instance {
                mesh: cells[drop.cell],
                texture: *texture,
                transform: facing(at, eye, size),
                tint: [bright, bright, bright, model.opacity * shown],
                pass: Pass::Smoke,
            });
        }
    }
}

impl Entry {
    fn lasts(&self) -> bool {
        self.seconds_ago < SPLASH_SECONDS
    }
}

fn add_reactors(sources: &mut Vec<Source>, frame: &Frame, reactors: &[Nozzle], surface: f32) {
    if frame.reactor_power() <= REACTOR_IS_ON {
        return;
    }
    let body = body_transform(frame);
    for (place, nozzle) in reactors.iter().enumerate() {
        let from = body.transform_point3(nozzle.at);
        let towards = body.transform_vector3(nozzle.towards);
        let height = from.y - surface;
        if height < 0.0 {
            sources.push(Source {
                kind: Kind::ReactorBubbles,
                place,
                at: from + towards * 0.3,
                towards,
                velocity: level(frame.velocity().into()),
                rate: 5.0,
                scale: 1.5,
                top: surface,
            });
        }
        // One that blows up only stirs the water from right at its surface.
        let reaches = height > -0.5 && (towards.y < 0.0 || height < 0.5);
        if !reaches || towards.y == 0.0 {
            continue;
        }
        let way = towards * (-height / towards.y);
        let rate = 1.0 - way.length() / REACTOR_REACH;
        if rate <= 0.0 {
            continue;
        }
        sources.push(Source {
            kind: Kind::ReactorSpray,
            place,
            at: from + way,
            towards: Vec3::Y,
            velocity: frame.velocity().into(),
            rate,
            scale: if frame.reactor_level() == 2 { 1.0 } else { 0.5 },
            top: f32::INFINITY,
        });
    }
}

fn level(velocity: Vec3) -> Vec3 {
    Vec3::new(velocity.x, 0.0, velocity.z)
}

/// How hard a fall is, from 0 to 1.
fn hardness(rise: f32) -> f32 {
    (-rise / HARDEST_FALL).clamp(0.0, 1.0)
}

/// How much of a wheel is under water, from 0 to 1.
pub(crate) fn immersion(wheel: &Wheel, height: f32, surface: f32) -> f32 {
    if wheel.radius <= 0.0 {
        return 0.0;
    }
    ((surface - height) / wheel.radius + 0.5).clamp(0.0, 1.0)
}

fn is_in_water(frame: &Frame) -> bool {
    let Some(surface) = frame.water else { return false };
    let body = body_transform(frame);
    frame
        .wheels
        .iter()
        .any(|wheel| immersion(wheel, body.transform_point3(wheel.position.into()).y, surface) > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::still;

    /// A car over water at height 0, moving this fast forwards and upwards.
    fn car(height: f32, speed: f32, rise: f32) -> Frame {
        let wheel = |x, z| Wheel { radius: 0.36, position: [x, 0.0, z], ..Wheel::default() };
        let mut frame = Frame {
            water: Some(0.0),
            wheels: [wheel(0.8, 1.7), wheel(-0.8, 1.7), wheel(0.8, -1.2), wheel(-0.8, -1.2)],
            ..still()
        };
        frame.body[10] = height;
        frame.body[16..19].copy_from_slice(&[0.0, rise, speed]);
        frame
    }

    fn kinds(water: &Water, frame: &Frame) -> Vec<Kind> {
        let mut kinds: Vec<_> = water.sources(frame, &[]).iter().map(|source| source.kind).collect();
        kinds.dedup();
        kinds
    }

    fn enters(speed: f32, rise: f32) -> Vec<Kind> {
        let mut water = Water::with_layers(Vec::new());
        water.update(&car(1.0, speed, rise), &[], 0.01);
        let wet = car(0.0, speed, rise);
        water.follow(&wet, 0.01);
        kinds(&water, &wet)
    }

    #[test]
    fn a_fall_splashes_and_a_fast_car_bounces() {
        assert_eq!(enters(10.0, -5.0), [Kind::Spray, Kind::BigSplash, Kind::Bubbles]);
        assert_eq!(enters(60.0, -30.0), [Kind::Spray, Kind::BigSplash, Kind::Bubbles]);
        assert_eq!(enters(60.0, -5.0), [Kind::Spray, Kind::Splash, Kind::Bubbles]);
    }

    #[test]
    fn only_wheels_at_the_surface_spray() {
        let water = Water::with_layers(Vec::new());
        assert_eq!(kinds(&water, &car(0.0, 20.0, 0.0)), [Kind::Spray]);
        assert!(kinds(&water, &car(1.0, 20.0, 0.0)).is_empty());
        assert!(kinds(&water, &car(-1.0, 20.0, 0.0)).is_empty());
        assert!(kinds(&water, &Frame { water: None, ..car(0.0, 20.0, 0.0) }).is_empty());
    }

    #[test]
    fn a_sinking_car_leaves_bubbles_until_it_lands() {
        let water = Water::with_layers(Vec::new());
        let mut frame = car(-3.0, 20.0, -5.0);
        assert_eq!(kinds(&water, &frame), [Kind::Bubbles]);
        frame.wheels[0].contact = true;
        assert!(kinds(&water, &frame).is_empty());
    }

    #[test]
    fn a_reactor_sprays_where_it_blows_on_the_water() {
        let mut frame = car(2.0, 0.0, 0.0);
        frame.reactor_lean.roll = 10.0;
        let nozzle = |y| Nozzle { at: Vec3::ZERO, towards: Vec3::new(0.0, y, 0.0) };
        let blown = |frame: &Frame, y| {
            let mut sources = Vec::new();
            add_reactors(&mut sources, frame, &[nozzle(y)], 0.0);
            sources
        };
        let [source] = blown(&frame, -1.0)[..] else { panic!("one spray") };
        assert_eq!((source.at, source.rate), (Vec3::ZERO, 0.5));
        assert!(blown(&frame, 1.0).is_empty());
        frame.body[10] = 5.0;
        assert!(blown(&frame, -1.0).is_empty());
    }
}
