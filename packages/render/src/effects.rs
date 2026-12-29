//! The sparks and the fog of the track's items. Drag and gravity give the place of every particle
//! at any time, so none are kept.

use std::collections::BTreeMap;

use gearbox_packs::visual::{Emitter, Lamp, Scene, Tint, VisualCache};
use glam::{Mat4, Vec3, Vec4Swizzles};

use crate::mesh::{DrawList, Instance, MeshId, Pass, TextureId};
use crate::particles::{card, facing, upload};
use crate::renderer::Renderer;
use crate::visual::{TexData, rgba_mips, tex_data};

/// Emitters further away than this many metres are too small to matter.
const FARTHEST: f32 = 600.0;
/// Particles stay this close to their emitter.
const REACH: f32 = 20.0;
const MOST_PARTICLES: usize = 8000;
/// How strongly sparks shine, and how much one puff of fog hides. The game's values depend on parts
/// of its lighting that this renderer has not, so these are set by eye.
const SPARK_LIGHT: f32 = 1.6;
const FOG_OPACITY: f32 = 0.12;
/// Fog spreads the light of a lamp to all sides.
const SCATTERED: f32 = 0.12;
/// How many lamps light the fog of a machine.
const MOST_LAMPS: usize = 4;

/// An emitter on the track and the picture of its particles.
struct Placed {
    emitter: Emitter,
    tint: Option<Tint>,
    picture: usize,
    /// What shines on its fog.
    lamps: Vec<Lamp>,
}

/// The effects, read but not on the GPU yet.
#[derive(Default)]
pub struct EffectsData {
    placed: Vec<Placed>,
    pictures: Vec<TexData>,
}

impl EffectsData {
    pub fn new(cache: &VisualCache, scene: &Scene, lamps: &[Lamp], bc: bool) -> Self {
        let mut data = Self::default();
        // Every picture is kept once. Without its picture, an emitter is not drawn.
        let mut known: BTreeMap<_, Option<usize>> = BTreeMap::new();
        for instance in &scene.instances {
            for emitter in &cache.meshes[instance.mesh_id].emitters {
                let particles = &emitter.particles;
                let picture = *known.entry((particles.texture, particles.shines)).or_insert_with(|| {
                    let texture = &cache.textures[particles.texture];
                    let picture =
                        if particles.shines { spark_picture(texture) } else { tex_data(texture, bc) };
                    let picture = picture
                        .inspect_err(|e| gearbox_platform::log!("Effect {}: {e:#}", texture.name))
                        .ok()?;
                    data.pictures.push(picture);
                    Some(data.pictures.len() - 1)
                });
                let Some(picture) = picture else { continue };
                let emitter = emitter.placed(instance.transform);
                let lamps = if particles.shines { Vec::new() } else { lamps_near(&emitter, lamps) };
                data.placed.push(Placed { emitter, tint: instance.tint, picture, lamps });
            }
        }
        data
    }
}

fn lamps_near(emitter: &Emitter, lamps: &[Lamp]) -> Vec<Lamp> {
    let at = Vec3::from(emitter.position);
    let distance = |lamp: &Lamp| at.distance(lamp.position.into());
    let mut near: Vec<_> = lamps.iter().filter(|lamp| distance(lamp) < lamp.reach).copied().collect();
    near.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    near.truncate(MOST_LAMPS);
    near
}

/// What a lamp gives to fog, as the shader has it for surfaces.
fn light_on_fog(lamp: &Lamp, at: Vec3) -> Vec3 {
    let way = at - Vec3::from(lamp.position);
    let share = way.length() / lamp.reach;
    if share >= 1.0 {
        return Vec3::ZERO;
    }
    let fade = lamp.falloff.left(share);
    let beam = lamp.cone.map_or(1.0, |angles| {
        let [full, end] = angles.map(|angle| (angle.to_radians() * 0.5).cos());
        let towards = way.normalize_or(lamp.direction.into()).dot(lamp.direction.into());
        let part = ((towards - end) / (full - end).max(1e-3)).clamp(0.0, 1.0);
        part * part * (3.0 - 2.0 * part)
    });
    Vec3::from(lamp.color) * (fade * beam * SCATTERED)
}

/// Light is added by its color alone, so what is see-through must be black.
fn spark_picture(texture: &gearbox_packs::visual::Texture) -> anyhow::Result<TexData> {
    let mut picture = texture.rgba8()?;
    for pixel in picture.pixels_mut() {
        let [red, green, blue, opacity] = pixel.0;
        let shown = |part: u8| (u16::from(part) * u16::from(opacity) / 255) as u8;
        pixel.0 = [shown(red), shown(green), shown(blue), 255];
    }
    Ok(rgba_mips(picture))
}

struct Fountain {
    emitter: Emitter,
    light: Vec3,
    lamps: Vec<Lamp>,
    texture: TextureId,
    cells: Vec<MeshId>,
}

/// The effects of a track, ready to be drawn.
pub struct Effects {
    fountains: Vec<Fountain>,
}

impl Effects {
    pub fn upload(renderer: &mut Renderer, data: &EffectsData) -> Self {
        let textures: Vec<_> = data.pictures.iter().map(|picture| upload(renderer, picture)).collect();
        let mut grids: BTreeMap<[u32; 2], Vec<MeshId>> = BTreeMap::new();
        let fountain = |placed: &Placed| {
            let grid = placed.emitter.particles.grid;
            let cells = grids.entry(grid).or_insert_with(|| {
                let sides = grid.map(|side| side as usize);
                (0..sides[0] * sides[1]).map(|cell| renderer.add_mesh(&card(sides, cell))).collect()
            });
            Fountain {
                emitter: placed.emitter.clone(),
                light: placed.tint.map_or(Vec3::ONE, color),
                lamps: placed.lamps.clone(),
                texture: textures[placed.picture],
                cells: cells.clone(),
            }
        };
        Self { fountains: data.placed.iter().map(fountain).collect() }
    }

    /// Draw the nearest effects in view, `seconds` after they began. Those of a podium need its ceremony.
    pub fn draw(&self, list: &mut DrawList, seconds: f32, view_proj: &Mat4, eye: Vec3, is_ceremony: bool) {
        let mut near: Vec<_> = self
            .fountains
            .iter()
            .enumerate()
            .filter(|(_, fountain)| is_ceremony || !fountain.emitter.for_ceremony)
            .map(|(number, fountain)| (eye.distance(fountain.emitter.position.into()), number, fountain))
            .filter(|(distance, _, fountain)| {
                *distance < FARTHEST && is_in_view(view_proj, fountain.emitter.position.into())
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let first = list.instances.len();
        for (_, number, fountain) in near {
            if list.instances.len() - first > MOST_PARTICLES {
                return;
            }
            fountain.draw(list, number as u32, seconds, eye);
        }
    }
}

fn is_in_view(view_proj: &Mat4, at: Vec3) -> bool {
    let clip = *view_proj * at.extend(1.0);
    // A margin that is as wide in the picture as what the emitter reaches, or wider.
    let margin = clip.w.max(0.0) + 3.0 * REACH;
    clip.w > -REACH && clip.xy().abs().max_element() < margin
}

/// The full color of a hue at a lightness.
fn color(tint: Tint) -> Vec3 {
    let part = |shift: f32| ((tint.hue + shift).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0;
    let full = Vec3::new(part(0.0), part(2.0 / 3.0), part(1.0 / 3.0)).clamp(Vec3::ZERO, Vec3::ONE);
    let strength = 1.0 - (2.0 * tint.lightness - 1.0).abs();
    let shown = (full - 0.5) * strength + tint.lightness;
    shown.clamp(Vec3::ZERO, Vec3::ONE).powf(2.2)
}

/// The same scatter for the same particle at any time.
struct Scatter(u32);

impl Scatter {
    fn new(emitter: u32, particle: u32) -> Self {
        Self(emitter.wrapping_mul(0x9E37_79B9) ^ particle.wrapping_mul(0x85EB_CA6B))
    }

    /// A number from 0 to 1.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 16)).wrapping_mul(0x21F0_AAAD);
        mixed = (mixed ^ (mixed >> 15)).wrapping_mul(0x735A_2D97);
        (mixed ^ (mixed >> 15)) as f32 / u32::MAX as f32
    }

    /// A number around `middle`, where `spread` is from the least to the most.
    fn around(&mut self, middle: f32, spread: f32) -> f32 {
        middle + (self.next() - 0.5) * spread
    }

    fn between(&mut self, [low, high]: [f32; 2]) -> f32 {
        low + (high - low) * self.next()
    }
}

/// How far a particle moved after `seconds`, and its velocity by then.
pub(crate) fn motion(start: Vec3, gravity: f32, drag: f32, seconds: f32) -> (Vec3, Vec3) {
    let fall = Vec3::Y * gravity;
    if drag <= 0.0 {
        return (start * seconds + fall * (0.5 * seconds * seconds), start + fall * seconds);
    }
    // It nears the speed at which drag and gravity are even.
    let (even, kept) = (fall / drag, (-drag * seconds).exp());
    ((start - even) * ((1.0 - kept) / drag) + even * seconds, even + (start - even) * kept)
}

impl Fountain {
    fn draw(&self, list: &mut DrawList, number: u32, seconds: f32, eye: Vec3) {
        let particles = &self.emitter.particles;
        let direction = Vec3::from(self.emitter.direction).normalize_or(Vec3::Y);
        let (side, other) = direction.any_orthonormal_pair();
        let around = |angle: f32| side * angle.cos() + other * angle.sin();
        let longest = particles.life * (1.0 + 0.5 * particles.life_spread);
        let newest = (seconds * particles.per_second).floor() as i64;
        let oldest = ((seconds - longest) * particles.per_second).ceil() as i64;
        for particle in oldest..=newest {
            let left_at = particle as f32 / particles.per_second;
            let mut scatter = Scatter::new(number, particle as u32);
            let share = self.emitter.pulse.map_or(1.0, |pulse| pulse.share(left_at * 1000.0));
            let age = seconds - left_at;
            let life = particles.life * scatter.around(1.0, particles.life_spread);
            if scatter.next() >= share || age >= life {
                continue;
            }
            // Even over the part of a sphere that the cone covers.
            let tilt = scatter.between([particles.cone.to_radians().cos(), 1.0]);
            let turn = scatter.next() * std::f32::consts::TAU;
            let heading = direction * tilt + around(turn) * (1.0 - tilt * tilt).max(0.0).sqrt();
            let start = heading * scatter.around(particles.speed, particles.speed_spread);
            let [nearest, farthest] = particles.ring;
            let out = scatter.between([nearest * nearest, farthest * farthest]).sqrt();
            let from = Vec3::from(self.emitter.position)
                + around(scatter.next() * std::f32::consts::TAU) * out
                + direction * scatter.between(particles.along);
            let (moved, velocity) = motion(start, particles.gravity, particles.drag, age);
            let part = age / life;
            let grown = 1.0 + (particles.end_size - 1.0) * part;
            let size = particles.size * scatter.around(1.0, particles.size_spread) * grown;
            let cell = (scatter.next() * self.cells.len() as f32) as usize % self.cells.len();
            // Appear and vanish softly.
            let shown = (part * 10.0).min(1.0) * (4.0 * (1.0 - part)).min(1.0);
            let (pass, tint) = if particles.shines {
                (Pass::Flame, (self.light * SPARK_LIGHT).extend(shown))
            } else {
                let light: Vec3 = self.lamps.iter().map(|lamp| light_on_fog(lamp, from + moved)).sum();
                (Pass::Fog, light.extend(shown * FOG_OPACITY))
            };
            list.instances.push(Instance {
                mesh: self.cells[cell],
                texture: self.texture,
                transform: place(from + moved, velocity * particles.streak, eye, size),
                tint: tint.into(),
                pass,
            });
        }
    }
}

/// A card that faces the eye, drawn out along `streak` if that is longer than it is wide.
fn place(at: Vec3, streak: Vec3, eye: Vec3, size: f32) -> Mat4 {
    let length = streak.length();
    if length <= size {
        return facing(at, eye, size);
    }
    let along = streak / length;
    let side = along.cross(eye - at).try_normalize().unwrap_or_else(|| along.any_orthonormal_vector());
    Mat4::from_cols(
        (side * size).extend(0.0),
        streak.extend(0.0),
        side.cross(along).extend(0.0),
        (at - streak * 0.5).extend(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_spark_peaks_at_eight_metres() {
        let heights = (0..200).map(|step| motion(Vec3::Y * 25.0, -10.0, 2.0, step as f32 * 0.01).0.y);
        let peak = heights.fold(0.0, f32::max);
        assert!((peak - 8.0).abs() < 0.2, "{peak}");
    }

    #[test]
    fn fog_reaches_what_its_drag_lets_it() {
        let (moved, velocity) = motion(Vec3::Y * 8.0, 0.0, 0.5, 60.0);
        assert!((moved.y - 16.0).abs() < 1e-3 && velocity.y < 1e-3);
        assert_eq!(motion(Vec3::X, 0.0, 0.0, 2.0), (Vec3::X * 2.0, Vec3::X));
    }

    #[test]
    fn hues_go_around_the_color_circle() {
        let of = |hue, lightness| color(Tint { hue, lightness });
        assert!(of(0.0, 0.5).abs_diff_eq(Vec3::X, 1e-4));
        assert!(of(0.5, 0.5).abs_diff_eq(Vec3::new(0.0, 1.0, 1.0), 1e-4));
        assert!(of(0.3, 1.0).abs_diff_eq(Vec3::ONE, 1e-4));
    }
}
