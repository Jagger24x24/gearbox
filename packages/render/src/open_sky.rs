//! How much light places on a track get from the sky and from sunlit surfaces, in a grid of points. The
//! game keeps the same in its light maps, so that it is darker under roofs and brighter beside walls.

use std::array;

use glam::Vec3;

use crate::grid::Grid;
use crate::lit_walls::LitWalls;
use crate::sight::{Bounds, Obstacles, Ray, in_parallel};

/// The least distance between two points in metres, the most points that look at the sky and the most
/// along each side.
const STEP: f32 = 4.0;
const MOST_POINTS: usize = 150_000;
const MOST_ALONG: u32 = 512;
/// The directions every point looks in, and how far.
pub(crate) const DIRECTIONS: usize = 32;
const REACH: f32 = 150.0;
/// How far in front of a surface to look for the sun from there, in metres.
const AWAY: f32 = 0.05;
/// A point that sees more than this share of backs is inside of something.
const MOST_BACKS: f32 = 0.75;
/// A point under the whole sky, with nothing around.
const OPEN: Point = [[128, 255, 128, 128], [128, 128, 128, 0]];
/// How far around the blocks of the track there are points, in metres.
const BESIDE_TRACK: f32 = 40.0;

/// An even light from every direction gives a surface with the normal `n` as much as
/// `even + toward.dot(n)`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Around {
    toward: Vec3,
    even: f32,
}

impl Around {
    fn add(&mut self, along: Vec3, light: f32) {
        self.toward += along * 2.0 * light;
        self.even += light;
    }

    fn bytes(self, directions: usize) -> [u8; 4] {
        let byte = |share: f32| (share.clamp(0.0, 1.0) * 255.0).round() as u8;
        let [x, y, z] = (self.toward / directions as f32 * 0.5 + 0.5).to_array().map(byte);
        [x, y, z, byte(self.even / directions as f32)]
    }
}

/// The light at a point, in the way of `Around::bytes`: from the sky, and from sunlit surfaces.
type Point = [[u8; 4]; 2];

#[derive(Debug, Default)]
pub struct OpenSky {
    pub grid: Grid,
    /// Along x first, then y, then z.
    pub points: Vec<Point>,
    pub lit_walls: LitWalls,
}

impl OpenSky {
    pub(crate) fn new(obstacles: &Obstacles, track: Option<(Vec3, Vec3)>, to_light: Vec3) -> Self {
        let Some((least, most)) = track else { return Self::default() };
        // The stadium around it is far larger, and has no use for so many points.
        let area = Bounds { least: least - BESIDE_TRACK, most: most + BESIDE_TRACK };
        let grid = Grid::around(area, STEP, MOST_ALONG);
        let (grid, near) = grid.with_most(area, MOST_POINTS, |grid| grid.near_surfaces(obstacles, area));
        let mut sky = Self { grid, ..Self::default() };
        sky.look(obstacles, to_light, &near);
        sky
    }

    fn look(&mut self, obstacles: &Obstacles, to_light: Vec3, near: &[usize]) {
        let directions = all_around();
        let seen = in_parallel(near.len(), |i| {
            let from = self.grid.position(near[i]);
            light_at(obstacles, from, &directions, to_light)
        });
        self.points = vec![OPEN; self.grid.count()];
        let mut inside = Vec::new();
        for (&index, seen) in near.iter().zip(seen) {
            match seen {
                Some(seen) => self.points[index] = seen,
                None => inside.push(index),
            }
        }
        self.fill(inside);
    }

    /// Points inside of something take what those beside them see, or walls would look dark along it.
    fn fill(&mut self, mut inside: Vec<usize>) {
        let mut is_inside = vec![false; self.points.len()];
        inside.iter().for_each(|&index| is_inside[index] = true);
        while !inside.is_empty() {
            let found: Vec<_> =
                inside.iter().filter_map(|&index| Some((index, self.beside(index, &is_inside)?))).collect();
            if found.is_empty() {
                return;
            }
            for (index, seen) in found {
                self.points[index] = seen;
                is_inside[index] = false;
            }
            inside.retain(|&index| is_inside[index]);
        }
    }

    fn beside(&self, index: usize, is_inside: &[bool]) -> Option<Point> {
        let (mut sum, mut count) = ([[0u32; 4]; 2], 0);
        for other in self.grid.beside(index) {
            if !is_inside[other] {
                let point = &self.points[other];
                sum = array::from_fn(|i| array::from_fn(|k| sum[i][k] + u32::from(point[i][k])));
                count += 1;
            }
        }
        (count > 0).then(|| sum.map(|part| part.map(|total| (total / count) as u8)))
    }
}

/// Directions spread evenly over everything.
pub(crate) fn all_around() -> [Vec3; DIRECTIONS] {
    let turn = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    array::from_fn(|i| {
        let up = 1.0 - (i as f32 + 0.5) * 2.0 / DIRECTIONS as f32;
        let flat = (1.0 - up * up).sqrt();
        let (sin, cos) = (turn * i as f32).sin_cos();
        Vec3::new(flat * cos, up, flat * sin)
    })
}

/// Whether a point that sees so many backs is outside of everything.
pub(crate) fn is_outside(backs: usize) -> bool {
    backs as f32 <= MOST_BACKS * DIRECTIONS as f32
}

/// What arrives at a point from the sky and from sunlit surfaces, or nothing inside of something.
fn light_at(obstacles: &Obstacles, from: Vec3, directions: &[Vec3], to_light: Vec3) -> Option<Point> {
    let [mut sky, mut sunlit] = [Around::default(); 2];
    let mut backs = 0;
    for &along in directions {
        let (far, side) = obstacles.look(&Ray { from, along, least: 0.0 }, REACH);
        let Some(side) = side else {
            match along.y > 0.0 {
                true => sky.add(along, 1.0),
                // The ground far below.
                false => sunlit.add(along, to_light.y.max(0.0)),
            }
            continue;
        };
        backs += usize::from(side.is_back);
        let facing = side.normal.normalize_or_zero().dot(to_light);
        if facing <= 0.0 {
            continue;
        }
        let there = Ray { from: from + along * (far - AWAY), along: to_light, least: 0.0 };
        if !obstacles.is_blocked(&there, REACH) {
            sunlit.add(along, facing);
        }
    }
    is_outside(backs).then(|| [sky, sunlit].map(|light| light.bytes(directions.len())))
}
