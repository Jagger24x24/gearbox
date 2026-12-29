//! The lamps of a map, sorted into squares of the ground so that every pixel only looks at the
//! few that matter there.

use bytemuck::{Pod, Zeroable};
use gearbox_packs::visual::{Falloff, Lamp};
use glam::{UVec2, Vec2, Vec3};

use crate::sight::{Sight, direction, place_of};

/// The least size of a square in metres, and the most squares along each side.
const SQUARE: f32 = 32.0;
const MOST_SQUARES: f32 = 128.0;
/// How many lamps light one square, at most: floodlights, and as many with a shorter reach. Lamps
/// high above a square would take the places of the floodlights otherwise.
const MOST_LAMPS: usize = 40;
/// The least reach of a floodlight in metres.
pub const FLOODLIGHT: f32 = 200.0;

/// The share of the light of a lamp that a white surface scatters towards the eye.
const SCATTERED: f32 = std::f32::consts::FRAC_1_PI;

/// A lamp as the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct Entry {
    /// Then the reach.
    position: [f32; 4],
    /// Then the cosine of the cone's edge.
    direction: [f32; 4],
    /// Then the cosine of its bright middle.
    color: [f32; 4],
    /// Where the distances it sees begin after the squares, and how many are along a side.
    sight: [u32; 4],
    /// See [`Falloff`].
    falloff: [f32; 4],
}

impl Entry {
    fn new(lamp: &Lamp, [first, side]: [u32; 2]) -> Self {
        let [inner, outer] = lamp.cone.map_or([-1.0, -2.0], |[inner, outer]| {
            // Some files have them the other way around.
            let cosine = |degrees: f32| (degrees.min(360.0).to_radians() / 2.0).cos();
            let edge = cosine(inner.max(outer));
            [cosine(inner.min(outer)).max(edge + 0.02), edge]
        });
        Self {
            position: Vec3::from(lamp.position).extend(lamp.reach).into(),
            direction: Vec3::from(lamp.direction).extend(outer).into(),
            color: Vec3::from(lamp.color).extend(inner).into(),
            sight: [first, side, 0, 0],
            falloff: lamp.falloff.0,
        }
    }
}

/// What the graphics card gets: the lamps, the first and the count of every square's lamps, and
/// after those the numbers of the lamps and how far they see.
#[derive(Debug, Default)]
pub struct LampGrid {
    lamps: Vec<Entry>,
    squares: Vec<u32>,
    /// The corner, the size of a square and the squares along each side. All zero without lamps.
    pub area: [f32; 4],
}

impl LampGrid {
    /// Lamps without a sight see through everything.
    pub fn new(lamps: &[Lamp], sights: &[Sight]) -> Self {
        if lamps.is_empty() {
            return Self::default();
        }
        let place = |lamp: &Lamp| Vec2::new(lamp.position[0], lamp.position[2]);
        let least = lamps.iter().map(place).fold(Vec2::MAX, Vec2::min) - SQUARE;
        let most = lamps.iter().map(place).fold(Vec2::MIN, Vec2::max) + SQUARE;
        let ground = lamps.iter().map(|lamp| lamp.position[1]).fold(f32::MAX, f32::min);
        let extent = (most - least).max_element();
        let size = (extent / MOST_SQUARES).max(SQUARE);
        let side = (extent / size).ceil().max(1.0) as usize;

        let mut near: Vec<Vec<(f32, u32)>> = vec![Vec::new(); side * side];
        for (number, lamp) in (0u32..).zip(lamps) {
            let from = place(lamp) - least;
            let square = |at: f32| ((at / size).max(0.0) as usize).min(side - 1);
            for row in square(from.y - lamp.reach)..=square(from.y + lamp.reach) {
                for column in square(from.x - lamp.reach)..=square(from.x + lamp.reach) {
                    let corner = Vec2::new(column as f32, row as f32) * size;
                    let nearest = least + from.clamp(corner, corner + size);
                    let light = strength(lamp, Vec3::new(nearest.x, ground, nearest.y));
                    if light > 0.0 {
                        near[row * side + column].push((light, number));
                    }
                }
            }
        }
        let mut squares = vec![0; near.len() * 2];
        for (index, mut lit) in near.into_iter().enumerate() {
            lit.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut places = [MOST_LAMPS; 2];
            lit.retain(|&(_, number)| {
                let is_floodlight = lamps[number as usize].reach >= FLOODLIGHT;
                let left = &mut places[usize::from(is_floodlight)];
                let is_kept = *left > 0;
                *left = left.saturating_sub(1);
                is_kept
            });
            squares[index * 2] = squares.len() as u32;
            squares[index * 2 + 1] = lit.len() as u32;
            squares.extend(lit.iter().map(|&(_, number)| number));
        }
        let entry = |(number, lamp): (usize, &Lamp)| {
            let Some(sight) = sights.get(number) else { return Entry::new(lamp, [0; 2]) };
            let first = squares.len() as u32;
            squares.extend(sight.distances.iter().map(|distance| distance.to_bits()));
            Entry::new(lamp, [first, sight.side as u32])
        };
        Self {
            lamps: lamps.iter().enumerate().map(entry).collect(),
            squares,
            area: [least.x, least.y, size, side as f32],
        }
    }

    /// The lamps of the square that a place is in.
    fn near(&self, at: Vec3) -> impl Iterator<Item = &Entry> {
        let [x, z, size, side] = self.area;
        let square = ((Vec2::new(at.x, at.z) - Vec2::new(x, z)) / size.max(1.0)).floor();
        let is_beside = square.min_element() < 0.0 || square.max_element() >= side;
        let numbers = if is_beside {
            &[]
        } else {
            let entry = (square.y * side + square.x) as usize * 2;
            let (first, count) = (self.squares[entry] as usize, self.squares[entry + 1] as usize);
            &self.squares[first..first + count]
        };
        numbers.iter().map(|&number| &self.lamps[number as usize])
    }

    /// Where the lamps are, and how far they reach.
    pub(crate) fn places(&self) -> impl Iterator<Item = (Vec3, f32)> {
        self.lamps.iter().map(|lamp| (place_of_lamp(lamp), lamp.position[3]))
    }

    /// Whether a lamp could light a place, if nothing were in the way.
    pub(crate) fn reaches(&self, at: Vec3) -> bool {
        self.near(at).any(|lamp| at.distance(place_of_lamp(lamp)) < lamp.position[3])
    }

    /// The light of the lamps on a white surface that faces `normal`, as `lamplight` in the shader.
    pub(crate) fn light_on(&self, at: Vec3, normal: Vec3) -> Vec3 {
        let light = |lamp: &Entry| {
            let away = at - place_of_lamp(lamp);
            let far = away.length().max(0.01);
            let facing = -away.dot(normal) / far;
            let share = far / lamp.position[3];
            if facing <= 0.0 || share >= 1.0 || !self.sees(lamp, away, normal) {
                return Vec3::ZERO;
            }
            let fade = Falloff(lamp.falloff).left(share);
            let [x, y, z, edge] = lamp.direction;
            let [red, green, blue, middle] = lamp.color;
            let inside = (away.dot(Vec3::new(x, y, z)) / far - edge) / (middle - edge);
            let inside = inside.clamp(0.0, 1.0);
            let cone = inside * inside * (3.0 - 2.0 * inside);
            Vec3::new(red, green, blue) * (fade * cone * facing * SCATTERED)
        };
        self.near(at).map(light).sum()
    }

    /// Whether a lamp sees a surface at `away` from it. See `arrives` in the shader.
    fn sees(&self, lamp: &Entry, away: Vec3, normal: Vec3) -> bool {
        let [first, side, ..] = lamp.sight;
        if side == 0 {
            return true;
        }
        let texel = (place_of(away) * side as f32).as_uvec2().min(UVec2::splat(side - 1));
        let toward = direction((texel.as_vec2() + 0.5) / side as f32).dot(normal);
        let (far, plane) = (away.length(), away.dot(normal));
        let wanted = if plane * toward > 0.0 { (plane / toward).min(far * 1.5) } else { far };
        let distance = f32::from_bits(self.squares[(first + texel.y * side + texel.x) as usize]);
        distance > wanted * 0.97 - 0.4
    }

    /// The two buffers, which may not be empty.
    pub fn bytes(&self) -> [Vec<u8>; 2] {
        if self.lamps.is_empty() {
            return [bytemuck::bytes_of(&Entry::default()).to_vec(), vec![0; 4]];
        }
        [bytemuck::cast_slice(&self.lamps).to_vec(), bytemuck::cast_slice(&self.squares).to_vec()]
    }
}

fn place_of_lamp(lamp: &Entry) -> Vec3 {
    let [x, y, z, _] = lamp.position;
    Vec3::new(x, y, z)
}

/// How bright a lamp is on the ground, in the same way as `lamplight` in the shader. The height of
/// what it lights is not known, so only its distance over the ground counts, and what it points away
/// from stays with a little light.
fn strength(lamp: &Lamp, ground: Vec3) -> f32 {
    let away = ground - Vec3::from(lamp.position);
    let share = away.with_y(0.0).length() / lamp.reach;
    let facing = match lamp.cone {
        Some(_) => Vec3::from(lamp.direction).dot(away.normalize_or(Vec3::NEG_Y)).max(0.02),
        None => 1.0,
    };
    if share >= 1.0 {
        return 0.0;
    }
    lamp.color.into_iter().fold(0.0, f32::max) * lamp.falloff.left(share) * facing.sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(x: f32, z: f32, reach: f32) -> Lamp {
        let position = [x, 10.0, z];
        Lamp {
            position,
            direction: [0.0, -1.0, 0.0],
            color: [1.0; 3],
            reach,
            cone: Some([170.0, 90.0]),
            falloff: Falloff::new(-1.5, 0.3),
            night_only: false,
        }
    }

    fn lit(grid: &LampGrid, x: f32, z: f32) -> Vec<u32> {
        let [left, top, size, side] = grid.area;
        let square = ((z - top) / size) as usize * side as usize + ((x - left) / size) as usize;
        let [first, count] = [grid.squares[square * 2], grid.squares[square * 2 + 1]];
        grid.squares[first as usize..(first + count) as usize].to_vec()
    }

    #[test]
    fn a_surface_gets_light_from_the_side_of_the_lamp() {
        let grid = LampGrid::new(&[lamp(0.0, 0.0, 20.0)], &[]);
        let light = |normal| grid.light_on(Vec3::ZERO, normal).x;
        // Ten metres below a lamp that reaches twenty.
        let whole = Falloff::new(-1.5, 0.3).left(0.5);
        assert!((light(Vec3::Y) - whole * SCATTERED).abs() < 1e-4);
        assert_eq!(light(Vec3::NEG_Y), 0.0);
        assert!(grid.reaches(Vec3::ZERO) && !grid.reaches(Vec3::X * 25.0));
    }

    #[test]
    fn a_square_knows_the_lamps_that_reach_it() {
        let grid = LampGrid::new(
            &[lamp(250.0, 60.0, 40.0), lamp(500.0, 500.0, 40.0), lamp(250.0, 250.0, 900.0)],
            &[],
        );
        let sorted = |x, z| {
            let mut numbers = lit(&grid, x, z);
            numbers.sort_unstable();
            numbers
        };
        assert_eq!(sorted(250.0, 61.0), [0, 2]);
        assert_eq!(sorted(501.0, 499.0), [1, 2]);
        assert_eq!(lit(&grid, 250.0, 180.0), [2]);
        assert_eq!(LampGrid::new(&[], &[]).area, [0.0; 4]);
    }

    #[test]
    fn a_crowded_square_keeps_its_strongest_lamps() {
        let mut lamps = vec![lamp(0.0, 0.0, 30.0); MOST_LAMPS + 4];
        lamps[MOST_LAMPS + 3].color = [9.0; 3];
        let lit = lit(&LampGrid::new(&lamps, &[]), 0.0, 0.0);
        assert_eq!((lit.len(), lit[0]), (MOST_LAMPS, MOST_LAMPS as u32 + 3));
    }

    #[test]
    fn floodlights_keep_their_places_among_many_small_lamps() {
        let mut lamps = vec![lamp(0.0, 0.0, 56.0); MOST_LAMPS * 3];
        lamps.push(Lamp { direction: [-1.0, 0.0, 0.0], ..lamp(900.0, 0.0, 1200.0) });
        assert!(lit(&LampGrid::new(&lamps, &[]), 0.0, 0.0).contains(&(MOST_LAMPS as u32 * 3)));
    }

    #[test]
    fn the_cone_is_bright_in_the_middle_whatever_the_order() {
        let entry = Entry::new(&lamp(0.0, 0.0, 30.0), [0; 2]);
        assert!(entry.color[3] > entry.direction[3]);
    }
}
