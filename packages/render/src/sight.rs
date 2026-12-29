//! How far each lamp of a map sees in every direction, so that its light ends at walls.

use gearbox_platform::thread;
use std::cell::Cell;

use gearbox_packs::visual::Lamp;
use glam::{Mat4, Vec2, Vec3};

use crate::lamps::FLOODLIGHT;
use crate::lamps::LampGrid;
use crate::lit_walls::LitWalls;
use crate::open_sky::OpenSky;
use crate::visual::{MatKind, MaterialData, MeshData, Placed};

/// The directions along each side of a lamp's square of them, for a floodlight and for any other.
const FINE: usize = 64;
const COARSE: usize = 32;
/// A lamp shines out of its own housing, which is within so many metres.
const HOUSING: f32 = 1.0;
const FLOODLIGHT_HOUSING: f32 = 3.0;
/// The most triangles in a box that isn't divided further.
const LEAF: usize = 4;

/// The distances in metres that a lamp sees, by direction. See `direction`.
#[derive(Clone, Debug, Default)]
pub struct Sight {
    pub side: usize,
    pub distances: Vec<f32>,
}

/// Where in the square a direction is, the other way around than `direction`.
pub(crate) fn place_of(along: Vec3) -> Vec2 {
    let around = along / along.abs().element_sum();
    let flat = Vec2::new(around.x, around.z);
    let folded =
        Vec2::new((1.0 - around.z.abs()).copysign(around.x), (1.0 - around.x.abs()).copysign(around.z));
    (if around.y >= 0.0 { flat } else { folded }) * 0.5 + 0.5
}

/// The direction at a place of the square, from 0 to 1. Its middle points up and its corners down.
/// `sight_direction` in the shader is the same.
pub(crate) fn direction(place: Vec2) -> Vec3 {
    let flat = place * 2.0 - 1.0;
    let up = 1.0 - flat.x.abs() - flat.y.abs();
    let below = (-up).max(0.0);
    Vec3::new(flat.x - below.copysign(flat.x), up, flat.y - below.copysign(flat.y)).normalize()
}

pub(crate) struct Ray {
    pub from: Vec3,
    pub along: Vec3,
    pub least: f32,
}

impl Ray {
    /// The same ray, where `way` leads. The direction keeps its new length, so that distances stay those
    /// of the map.
    fn seen_by(&self, way: &Mat4) -> Self {
        Self {
            from: way.transform_point3(self.from),
            along: way.transform_vector3(self.along),
            least: self.least,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub least: Vec3,
    pub most: Vec3,
}

impl Bounds {
    pub const EMPTY: Self = Self { least: Vec3::INFINITY, most: Vec3::NEG_INFINITY };

    pub fn with(self, point: Vec3) -> Self {
        Self { least: self.least.min(point), most: self.most.max(point) }
    }

    pub fn join(self, other: Self) -> Self {
        Self { least: self.least.min(other.least), most: self.most.max(other.most) }
    }

    pub fn meets(self, other: Self) -> bool {
        self.least.cmple(other.most).all() && other.least.cmple(self.most).all()
    }

    /// The part that is in both.
    pub fn common(self, other: Self) -> Self {
        Self { least: self.least.max(other.least), most: self.most.min(other.most) }
    }

    fn middle(self) -> Vec3 {
        (self.least + self.most) / 2.0
    }

    fn placed(self, place: &Mat4) -> Self {
        let corner = |i: usize| {
            let side =
                |bit: usize, axis: usize| if i & bit == 0 { self.least[axis] } else { self.most[axis] };
            place.transform_point3(Vec3::new(side(1, 0), side(2, 1), side(4, 2)))
        };
        (0..8).map(corner).fold(Self::EMPTY, Self::with)
    }

    fn is_hit(self, ray: &Ray, nearest: f32) -> bool {
        let (a, b) = ((self.least - ray.from) / ray.along, (self.most - ray.from) / ray.along);
        let (enters, leaves) = (a.min(b).max_element(), a.max(b).min_element());
        enters <= leaves && leaves >= ray.least && enters <= nearest
    }
}

/// A box around others. Without `inner` ones, `first` and `count` tell which things are in it.
struct Node {
    bounds: Bounds,
    inner: Option<[u32; 2]>,
    first: u32,
    count: u32,
}

/// More boxes than can wait to be looked at: each division halves what is left of fewer than 2^32 things.
const DEEPEST: usize = 34;

/// Boxes in boxes around things with a number.
#[derive(Default)]
struct Tree {
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl Tree {
    fn new(things: &[Bounds]) -> Self {
        let mut tree = Self { nodes: Vec::new(), order: (0..things.len() as u32).collect() };
        if !things.is_empty() {
            tree.divide(things, 0, things.len());
        }
        tree
    }

    fn divide(&mut self, things: &[Bounds], first: usize, end: usize) -> u32 {
        let part = &mut self.order[first..end];
        let bounds = part.iter().map(|&i| things[i as usize]).fold(Bounds::EMPTY, Bounds::join);
        let number = self.nodes.len();
        self.nodes.push(Node { bounds, inner: None, first: first as u32, count: (end - first) as u32 });
        if end - first > LEAF {
            let middles = part.iter().map(|&i| things[i as usize].middle()).fold(Bounds::EMPTY, Bounds::with);
            let axis = (middles.most - middles.least).max_position();
            let half = part.len() / 2;
            part.select_nth_unstable_by(half, |&a, &b| {
                things[a as usize].middle()[axis].total_cmp(&things[b as usize].middle()[axis])
            });
            let left = self.divide(things, first, first + half);
            let right = self.divide(things, first + half, end);
            self.nodes[number].inner = Some([left, right]);
        }
        number as u32
    }

    /// Ask every thing that the ray may meet before `nearest` for a nearer hit.
    fn follow(&self, ray: &Ray, mut nearest: f32, mut hit: impl FnMut(u32, f32) -> f32) -> f32 {
        // Every ray does this, so it must not ask for memory.
        let mut open = [0; DEEPEST];
        let mut count = usize::from(!self.nodes.is_empty());
        while count > 0 {
            count -= 1;
            let node = &self.nodes[open[count] as usize];
            if !node.bounds.is_hit(ray, nearest) {
                continue;
            }
            if let Some([one, other]) = node.inner {
                // The nearer one goes last, to be looked at first.
                let far = |number: u32| self.nodes[number as usize].bounds.middle().dot(ray.along);
                open[count..count + 2].copy_from_slice(&if far(one) < far(other) {
                    [other, one]
                } else {
                    [one, other]
                });
                count += 2;
                continue;
            }
            for &thing in &self.order[node.first as usize..(node.first + node.count) as usize] {
                nearest = hit(thing, nearest);
            }
        }
        nearest
    }
}

/// A part of a mesh.
#[derive(Default)]
struct Shape {
    triangles: Vec<[Vec3; 3]>,
    tree: Tree,
}

impl Shape {
    fn new(mesh: &MeshData, part: usize) -> Self {
        let (first, count, _) = mesh.parts[part];
        let corner = |&index: &u32| Vec3::from(mesh.vertices[index as usize].pos);
        let indices = &mesh.indices[first as usize..(first + count) as usize];
        let triangles: Vec<_> = indices.as_chunks::<3>().0.iter().map(|t| t.each_ref().map(corner)).collect();
        let bounds: Vec<_> =
            triangles.iter().map(|t| t.iter().copied().fold(Bounds::EMPTY, Bounds::with)).collect();
        Self { tree: Tree::new(&bounds), triangles }
    }

    fn hit(&self, ray: &Ray, nearest: f32, found: &Cell<Option<Side>>) -> f32 {
        self.tree.follow(ray, nearest, |triangle, nearest| {
            let hit = meets(&self.triangles[triangle as usize], ray);
            let Some((far, side)) = hit.filter(|&(far, _)| far >= ray.least && far < nearest) else {
                return nearest;
            };
            found.set(Some(side));
            far
        })
    }
}

/// What a ray meets.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Side {
    /// Points towards where the ray came from, with any length.
    pub normal: Vec3,
    pub is_back: bool,
}

/// How far along the ray a triangle is, and which side of it.
fn meets([a, b, c]: &[Vec3; 3], ray: &Ray) -> Option<(f32, Side)> {
    let (one, other) = (b - a, c - a);
    let across = ray.along.cross(other);
    let size = one.dot(across);
    if size == 0.0 {
        return None;
    }
    let from = ray.from - a;
    let u = from.dot(across) / size;
    let turned = from.cross(one);
    let v = ray.along.dot(turned) / size;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0).then(|| {
        let is_back = size < 0.0;
        let front = one.cross(other);
        (other.dot(turned) / size, Side { normal: if is_back { -front } else { front }, is_back })
    })
}

/// Everything on a map that stops light.
pub(crate) struct Obstacles {
    shapes: Vec<Shape>,
    /// The number of the shape, and the way from the map to it.
    placed: Vec<(usize, Mat4)>,
    /// Whether each is something built, not the ground.
    is_built: Vec<bool>,
    tree: Tree,
}

impl Obstacles {
    fn new(meshes: &[MeshData], materials: &[MaterialData], placed: &[Placed]) -> Self {
        let stops_light = |place: &&Placed| {
            let kind = materials[place.material].kind;
            !place.dynamic
                && matches!(
                    kind,
                    MatKind::Opaque | MatKind::Custom | MatKind::Terrain | MatKind::Overlaid | MatKind::Metal
                )
        };
        let mut numbers = std::collections::HashMap::new();
        let mut shapes: Vec<Shape> = Vec::new();
        let (mut ways, mut bounds, mut is_built) = (Vec::new(), Vec::new(), Vec::new());
        for place in placed.iter().filter(stops_light) {
            let number = *numbers.entry((place.mesh, place.part)).or_insert_with(|| {
                shapes.push(Shape::new(&meshes[place.mesh], place.part));
                shapes.len() - 1
            });
            let Some(outer) = shapes[number].tree.nodes.first() else { continue };
            bounds.push(outer.bounds.placed(&place.transform));
            ways.push((number, place.transform.inverse()));
            is_built.push(materials[place.material].kind != MatKind::Terrain);
        }
        Self { shapes, placed: ways, is_built, tree: Tree::new(&bounds) }
    }

    /// Show `work` the triangles of everything built, on the map, from all processors.
    pub fn each_built_triangle(&self, work: impl Fn([Vec3; 3]) + Sync) {
        in_parallel(self.placed.len(), |number| {
            if !self.is_built[number] {
                return;
            }
            let (shape, way) = &self.placed[number];
            let place = way.inverse();
            for triangle in &self.shapes[*shape].triangles {
                work(triangle.map(|corner| place.transform_point3(corner)));
            }
        });
    }

    fn distance(&self, ray: &Ray, most: f32) -> f32 {
        self.look(ray, most).0
    }

    /// Whether anything is in the way of a ray, up to `most`.
    pub fn is_blocked(&self, ray: &Ray, most: f32) -> bool {
        // Nothing is nearer than the end of the search.
        const END: f32 = f32::NEG_INFINITY;
        let nearest = self.tree.follow(ray, most, |number, _| {
            let (shape, way) = &self.placed[number as usize];
            let local = ray.seen_by(way);
            let shape = &self.shapes[*shape];
            shape.tree.follow(&local, most, |triangle, nearest| {
                let hit = meets(&shape.triangles[triangle as usize], &local);
                if hit.is_some_and(|(far, _)| far >= ray.least && far < most) { END } else { nearest }
            })
        });
        nearest == END
    }

    /// How far a ray goes, up to `most`, and what it meets there.
    pub fn look(&self, ray: &Ray, most: f32) -> (f32, Option<Side>) {
        let found = Cell::new(None);
        let far = self.tree.follow(ray, most, |number, nearest| {
            let (shape, way) = &self.placed[number as usize];
            let local = ray.seen_by(way);
            let inner = Cell::new(None);
            let far = self.shapes[*shape].hit(&local, nearest, &inner);
            if let Some(side) = inner.get() {
                let normal = way.transpose().transform_vector3(side.normal);
                found.set(Some(Side { normal, ..side }));
            }
            far
        });
        (far, found.get())
    }

    fn seen_from(&self, lamp: &Lamp) -> Sight {
        let is_floodlight = lamp.reach >= FLOODLIGHT;
        let (side, least) = if is_floodlight { (FINE, FLOODLIGHT_HOUSING) } else { (COARSE, HOUSING) };
        let see = |i: usize| {
            let place = (Vec2::new((i % side) as f32, (i / side) as f32) + 0.5) / side as f32;
            let ray = Ray { from: lamp.position.into(), along: direction(place), least };
            self.distance(&ray, lamp.reach)
        };
        Sight { side, distances: (0..side * side).map(see).collect() }
    }
}

/// What each of the lamps sees, and how much light there is from around everywhere on the track.
pub fn look_around(
    lamps: &[Lamp],
    meshes: &[MeshData],
    materials: &[MaterialData],
    placed: &[Placed],
    track: Option<(Vec3, Vec3)>,
    to_light: Vec3,
) -> (Vec<Sight>, OpenSky) {
    let obstacles = Obstacles::new(meshes, materials, placed);
    let sights = in_parallel(lamps.len(), |number| obstacles.seen_from(&lamps[number]));
    let grid = LampGrid::new(lamps, &sights);
    let open_sky = OpenSky::new(&obstacles, track, to_light);
    (sights, OpenSky { lit_walls: LitWalls::new(&obstacles, &grid), ..open_sky })
}

/// The results of `work` for the numbers below `count`, from all processors.
pub(crate) fn in_parallel<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    const AT_ONCE: usize = 64;
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let next = std::sync::atomic::AtomicUsize::new(0);
    // Few numbers are lamps, which each take long.
    let at_once = (count / (threads * 8)).clamp(1, AT_ONCE);
    let run = || {
        let mut done = Vec::new();
        loop {
            let first = next.fetch_add(at_once, std::sync::atomic::Ordering::Relaxed);
            if first >= count {
                return done;
            }
            done.push((first, (first..(first + at_once).min(count)).map(&work).collect::<Vec<_>>()));
        }
    };
    let mut parts: Vec<_> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
        workers.into_iter().flat_map(|worker| worker.join().expect("a look around the map")).collect()
    });
    parts.sort_unstable_by_key(|(first, _)| *first);
    parts.into_iter().flat_map(|(_, results)| results).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(x: f32) -> Shape {
        let corner = |y: f32, z: f32| Vec3::new(x, y, z);
        let triangles = vec![
            [corner(-50.0, -50.0), corner(50.0, -50.0), corner(50.0, 50.0)],
            [corner(-50.0, -50.0), corner(50.0, 50.0), corner(-50.0, 50.0)],
        ];
        let bounds: Vec<_> =
            triangles.iter().map(|t| t.iter().copied().fold(Bounds::EMPTY, Bounds::with)).collect();
        Shape { tree: Tree::new(&bounds), triangles }
    }

    #[test]
    fn a_lamp_sees_to_the_nearest_wall_but_not_its_own_housing() {
        let place = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            glam::Quat::IDENTITY,
            Vec3::new(10.0, 0.0, 0.0),
        );
        // At 0.5, 10 and 20 metres.
        let placed = [Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)), place, {
            Mat4::from_translation(Vec3::new(20.0, 0.0, 0.0))
        }];
        let shape = wall(0.0);
        let bounds: Vec<_> = placed.iter().map(|p| shape.tree.nodes[0].bounds.placed(p)).collect();
        let obstacles = Obstacles {
            shapes: vec![shape],
            placed: placed.iter().map(|p| (0, p.inverse())).collect(),
            is_built: vec![true; placed.len()],
            tree: Tree::new(&bounds),
        };
        let ray = |along| Ray { from: Vec3::ZERO, along, least: HOUSING };
        assert!((obstacles.distance(&ray(Vec3::X), 100.0) - 10.0).abs() < 1e-3);
        assert_eq!(obstacles.distance(&ray(Vec3::NEG_X), 100.0), 100.0);
    }

    #[test]
    fn a_wall_passes_the_light_of_a_lamp_on_to_its_own_side() {
        let shape = wall(0.0);
        let obstacles = Obstacles {
            placed: vec![(0, Mat4::IDENTITY)],
            is_built: vec![true],
            tree: Tree::new(&[shape.tree.nodes[0].bounds]),
            shapes: vec![shape],
        };
        let lamp = Lamp {
            position: [8.0, 0.0, 0.0],
            direction: [0.0, -1.0, 0.0],
            color: [1.0; 3],
            reach: 30.0,
            cone: None,
            falloff: gearbox_packs::visual::Falloff::new(-1.5, 0.3),
            night_only: false,
        };
        let sights = [obstacles.seen_from(&lamp)];
        let lit = LitWalls::new(&obstacles, &LampGrid::new(&[lamp], &sights));
        let light = |x: f32| lit.points[lit.grid.nearest(Vec3::X * x).unwrap()][0];
        assert!(light(6.0) > 0.01, "beside the lamp: {}", light(6.0));
        assert!(light(-6.0) < light(6.0) / 10.0, "behind the wall: {}", light(-6.0));
    }

    #[test]
    fn a_direction_is_found_again_in_the_square() {
        for i in 0..64 {
            let place = (Vec2::new((i % 8) as f32, (i / 8) as f32) + 0.5) / 8.0;
            assert!(place_of(direction(place)).distance(place) < 1e-3, "{place}");
        }
    }

    #[test]
    fn the_sky_is_hidden_under_a_roof_but_not_over_it() {
        let shape = wall(0.0);
        // Its front faces up, 20 metres above the ground.
        let turn = glam::Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2);
        let mut place = Mat4::from_rotation_translation(turn, Vec3::Y * 20.0);
        let front = |place: &Mat4| {
            let [a, b, c] = shape.triangles[0].map(|corner| place.transform_point3(corner));
            (b - a).cross(c - a).y
        };
        if front(&place) < 0.0 {
            place *= Mat4::from_rotation_y(std::f32::consts::PI);
        }
        let bounds = shape.tree.nodes[0].bounds.placed(&place);
        let obstacles = Obstacles {
            placed: vec![(0, place.inverse())],
            is_built: vec![true],
            tree: Tree::new(&[bounds]),
            shapes: vec![shape],
        };
        let track = Some((Vec3::new(-8.0, 0.0, -8.0), Vec3::new(8.0, 40.0, 8.0)));
        let sky = OpenSky::new(&obstacles, track, Vec3::Y);
        let from_sky = |height: f32| sky.points[sky.grid.nearest(Vec3::Y * height).unwrap()][0][3];
        assert!(from_sky(24.0) > 120, "over the roof");
        assert!(from_sky(16.0) < 40, "under the roof");
    }

    #[test]
    fn the_square_of_directions_goes_all_around() {
        assert!(direction(Vec2::splat(0.5)).distance(Vec3::Y) < 1e-6);
        assert!(direction(Vec2::splat(1.0)).distance(Vec3::NEG_Y) < 1e-6);
        assert!(direction(Vec2::new(1.0, 0.5)).distance(Vec3::X) < 1e-6);
        assert!(direction(Vec2::new(0.5, 0.0)).distance(Vec3::NEG_Z) < 1e-6);
    }
}
