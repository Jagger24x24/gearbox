//! Where cars drove over grass and other plants, which stay flat for as long as the map is open.
//!
//! The ground is a grid of small squares that repeats. Each one keeps how high the last car on it was, and
//! which repeat it was in. A plant is gone if a car drove over its foot.

use glam::{Mat4, Vec3};

use crate::frame::Frame;
use crate::models::body_transform;

/// Squares along each side of the grid. The shader knows both of these too.
const SQUARES: i32 = 2048;
const SQUARE: f32 = 0.25;
/// Heights are counted in these parts of a metre, from far below any map.
const HEIGHT_PARTS: f32 = 16.0;
const LOWEST: f32 = -2048.0;
/// A car that moves further at once was put there by a respawn.
const LONGEST_WAY: f32 = 12.0;
/// Steeper than this, a car has nothing under it.
const STEEPEST: f32 = 0.3;
/// How far the car's bottom reaches past the middle of its wheels.
const PAST_WHEELS: f32 = 0.2;

pub struct Trodden {
    pub squares: wgpu::Buffer,
}

/// Neighbors along x, from the first one's place in the grid.
#[derive(Debug, PartialEq)]
struct Row {
    first: usize,
    squares: Vec<u32>,
}

impl Trodden {
    pub fn new(device: &wgpu::Device) -> Self {
        let squares = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trodden"),
            size: (SQUARES * SQUARES) as u64 * size_of::<u32>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { squares }
    }

    /// Flatten what is under the car, and on its way from where it was.
    pub fn flatten(&self, queue: &wgpu::Queue, car: &Frame, before: Option<Vec3>) {
        for row in way(car, before).into_iter().flat_map(|place| rows(car, place)) {
            let offset = (row.first * size_of::<u32>()) as u64;
            queue.write_buffer(&self.squares, offset, bytemuck::cast_slice(&row.squares));
        }
    }
}

/// Places of the car less than its length apart.
fn way(car: &Frame, before: Option<Vec3>) -> Vec<Mat4> {
    let place = body_transform(car);
    let at = Vec3::from(car.position());
    let from = before.filter(|before| before.distance(at) < LONGEST_WAY).unwrap_or(at);
    let steps = from.distance(at).ceil().max(1.0) as usize;
    let step = |number: usize| {
        let back = (from - at) * (1.0 - number as f32 / steps as f32);
        Mat4::from_translation(back) * place
    };
    (1..=steps).map(step).collect()
}

/// The squares under the car.
fn rows(car: &Frame, place: Mat4) -> Vec<Row> {
    let [right, up, ahead] = [place.x_axis, place.y_axis, place.z_axis].map(|axis| axis.truncate());
    if up.y < STEEPEST {
        return Vec::new();
    }
    let wheels = car.wheels.map(|wheel| Vec3::from(wheel.position) - Vec3::Y * wheel.radius);
    let (low, high) =
        wheels.iter().fold((wheels[0], wheels[0]), |(low, high), &wheel| (low.min(wheel), high.max(wheel)));
    let middle = place.transform_point3((low + high) / 2.0);
    let half = (high - low) / 2.0 + PAST_WHEELS;
    let reach = right.abs() * half.x + ahead.abs() * half.z;
    let square = |along: f32| (along / SQUARE).floor() as i32;
    let row = |z: i32| {
        let mut row: Vec<(i32, u32)> = Vec::new();
        for x in square(middle.x - reach.x)..=square(middle.x + reach.x) {
            let aside = (x as f32 + 0.5) * SQUARE - middle.x;
            let along = (z as f32 + 0.5) * SQUARE - middle.z;
            let rise = -(up.x * aside + up.z * along) / up.y;
            let from_middle = Vec3::new(aside, rise, along);
            if from_middle.dot(right).abs() <= half.x && from_middle.dot(ahead).abs() <= half.z {
                row.push((x, packed([x, z], middle.y + rise)));
            }
        }
        // Where the grid repeats, a row goes on at its start.
        let parts =
            row.chunk_by(|(before, _), (after, _)| before.div_euclid(SQUARES) == after.div_euclid(SQUARES));
        let line = z.rem_euclid(SQUARES) * SQUARES;
        let part = |part: &[(i32, u32)]| Row {
            first: (line + part[0].0.rem_euclid(SQUARES)) as usize,
            squares: part.iter().map(|&(_, square)| square).collect(),
        };
        parts.map(part).collect::<Vec<_>>()
    };
    (square(middle.z - reach.z)..=square(middle.z + reach.z)).flat_map(row).collect()
}

/// The height in the upper half, then the repeat of the grid along x and z.
fn packed([x, z]: [i32; 2], height: f32) -> u32 {
    let repeat = |square: i32| (square.div_euclid(SQUARES) & 0xff) as u32;
    let height = ((height - LOWEST) * HEIGHT_PARTS).clamp(1.0, f32::from(u16::MAX)) as u32;
    height << 16 | repeat(x) << 8 | repeat(z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_packs::assets::Car;

    fn car(at: Vec3) -> Frame {
        let mut car = Frame::at_rest(Car::Sport);
        car.place(Mat4::from_translation(at));
        for (wheel, [x, z]) in car.wheels.iter_mut().zip([[0.9, 1.8], [-0.9, 1.8], [-0.9, -1.2], [0.9, -1.2]])
        {
            (wheel.position, wheel.radius) = ([x, 0.4, z], 0.4);
        }
        car
    }

    fn flat(rows: &[Row]) -> usize {
        rows.iter().map(|row| row.squares.len()).sum()
    }

    #[test]
    fn a_car_flattens_what_is_under_it() {
        let place = Vec3::new(100.0, 10.0, 50.0);
        let car = car(place);
        let rows = rows(&car, body_transform(&car));
        let area = flat(&rows) as f32 * SQUARE * SQUARE;
        assert!((area - 2.2 * 3.4).abs() < 1.5, "{area} square metres");
        let below = 200 * SQUARES as usize + 400;
        assert!(rows.iter().any(|row| (row.first..row.first + row.squares.len()).contains(&below)));
        assert!(rows.iter().flat_map(|row| &row.squares).all(|&square| square == packed([0, 0], 10.0)));
    }

    #[test]
    fn a_row_goes_on_where_the_grid_repeats() {
        let car = car(Vec3::new(SQUARES as f32 * SQUARE, 0.0, 50.0));
        let rows = rows(&car, body_transform(&car));
        assert!(rows.iter().all(|row| row.first % SQUARES as usize + row.squares.len() <= SQUARES as usize));
        assert!(
            rows.iter()
                .any(|row| row.first % SQUARES as usize == 0 && row.squares[0] == packed([SQUARES, 0], 0.0))
        );
    }

    #[test]
    fn a_fast_car_leaves_no_gap_and_a_respawn_no_line() {
        let car = car(Vec3::ZERO);
        assert_eq!(way(&car, Some(Vec3::new(0.0, 0.0, -5.0))).len(), 5);
        assert_eq!(way(&car, Some(Vec3::new(0.0, 0.0, -100.0))).len(), 1);
    }

    #[test]
    fn a_car_on_its_side_flattens_nothing() {
        let mut car = car(Vec3::ZERO);
        car.place(Mat4::from_rotation_z(1.5));
        assert!(rows(&car, body_transform(&car)).is_empty());
    }
}
