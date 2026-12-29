//! The light of lamps that goes on from wall to wall, in a grid of points beside what they shine on.

use glam::Vec3;

use crate::grid::Grid;
use crate::lamps::LampGrid;
use crate::open_sky::{DIRECTIONS, all_around, is_outside};
use crate::sight::{Bounds, Obstacles, Ray, in_parallel};

/// The least distance between two points in metres, and the most points in the grid and beside walls.
/// The grid is finer than that of the sky, as rooms are small.
const STEP: f32 = 4.0;
const MOST_ALONG: u32 = 1024;
const MOST_COUNT: usize = 12_000_000;
const MOST_POINTS: usize = 120_000;
/// How often light goes on, and the share of it that a wall passes on.
const TIMES: usize = 4;
const PASSED_ON: f32 = 0.5;
/// How far light goes in metres.
const REACH: f32 = 100.0;
/// How far in front of a wall to ask for the light on it, in metres.
const AWAY: f32 = 0.05;

#[derive(Debug, Default)]
pub struct LitWalls {
    pub grid: Grid,
    /// The light that arrives at every point. Empty without lamps.
    pub points: Vec<[f32; 3]>,
}

/// What a point sees in one direction: the light of lamps there, and the point beside it.
struct Wall {
    lit: Vec3,
    point: Option<u32>,
}

impl LitWalls {
    pub(crate) fn new(obstacles: &Obstacles, lamps: &LampGrid) -> Self {
        let Some(area) = lamps.reach() else { return Self::default() };
        let grid = Grid::around(area, STEP, MOST_ALONG).with_most_count(area, MOST_COUNT);
        let (grid, near) = grid.with_most(area, MOST_POINTS, |grid| {
            let mut near = grid.near_surfaces(obstacles, area);
            near.retain(|&index| lamps.reaches(grid.position(index)));
            near
        });
        let directions = all_around();
        let walls = in_parallel(near.len(), |i| walls_around(obstacles, lamps, &grid, near[i], &directions));
        let mut points = vec![Vec3::ZERO; grid.count()];
        for _ in 0..TIMES {
            let light = in_parallel(near.len(), |i| {
                let walls = walls[i].as_ref()?;
                let passed_on =
                    |wall: &Wall| wall.lit + wall.point.map_or(Vec3::ZERO, |at| points[at as usize]);
                Some(walls.iter().map(passed_on).sum::<Vec3>() * PASSED_ON / DIRECTIONS as f32)
            });
            near.iter().zip(&light).for_each(|(&index, light)| points[index] = light.unwrap_or_default());
            fill(&grid, &near, &light, &mut points);
        }
        Self { grid, points: points.into_iter().map(Vec3::into).collect() }
    }
}

/// What a point sees around it, or nothing inside of something.
fn walls_around(
    obstacles: &Obstacles,
    lamps: &LampGrid,
    grid: &Grid,
    index: usize,
    directions: &[Vec3],
) -> Option<Vec<Wall>> {
    let from = grid.position(index);
    let mut backs = 0;
    let mut walls = Vec::new();
    for &along in directions {
        let (far, Some(side)) = obstacles.look(&Ray { from, along, least: 0.0 }, REACH) else { continue };
        backs += usize::from(side.is_back);
        let (at, normal) = (from + along * (far - AWAY), side.normal.normalize_or_zero());
        let point = grid.nearest(at + normal * grid.step).map(|point| point as u32);
        walls.push(Wall { lit: lamps.light_on(at, normal), point });
    }
    is_outside(backs).then_some(walls)
}

/// Points inside of something take the light beside them, or walls would look dark along it.
fn fill(grid: &Grid, near: &[usize], light: &[Option<Vec3>], points: &mut [Vec3]) {
    for (&index, _) in near.iter().zip(light).filter(|(_, light)| light.is_none()) {
        let lit = grid.beside(index).map(|other| points[other]).filter(|&light| light != Vec3::ZERO);
        let (sum, count) = lit.fold((Vec3::ZERO, 0.0), |(sum, count), light| (sum + light, count + 1.0));
        points[index] = sum / f32::max(count, 1.0);
    }
}

impl LampGrid {
    /// Everything the lamps could light, or nothing without lamps.
    fn reach(&self) -> Option<Bounds> {
        let around = |(at, far): (Vec3, f32)| Bounds { least: at - far, most: at + far };
        self.places().map(around).reduce(Bounds::join)
    }
}
