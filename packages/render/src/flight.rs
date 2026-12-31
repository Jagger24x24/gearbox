//! The flight of the camera before a race: the one of the map's author, or two looks at the car.

use std::f32::consts::PI;

use gearbox_gbx::map::media::{CameraFlight, CameraKey, CameraView, Curve};
use glam::{EulerRot, Mat3, Mat4, Vec3};

use crate::race_camera::Shot;

/// Position, pitch, yaw, roll and field of view.
type Values = [f32; 7];

pub struct Flight {
    takes: Vec<CameraFlight>,
    /// What the keys are relative to: the car, or the map.
    base: Mat4,
    seconds: f32,
}

impl Flight {
    /// The author's flight. Cameras that are fixed to a car have none to follow yet, and are left out.
    pub fn new(authored: &[CameraFlight], car: Mat4) -> Self {
        Self::authored(authored).unwrap_or_else(|| Self { takes: standard(), base: car, seconds: 0.0 })
    }

    /// The author's flight after a match, or a slow one past the front of the podium.
    pub fn around_podium(authored: &[CameraFlight], podium: Mat4) -> Self {
        Self::authored(authored).unwrap_or_else(|| Self { takes: past_podium(), base: podium, seconds: 0.0 })
    }

    /// Whether any of the takes stands on its own.
    pub fn has_free_camera(takes: &[CameraFlight]) -> bool {
        takes.iter().any(is_free)
    }

    fn authored(takes: &[CameraFlight]) -> Option<Self> {
        let takes: Vec<_> = takes.iter().filter(|take| is_free(take)).cloned().collect();
        (!takes.is_empty()).then_some(Self { takes, base: Mat4::IDENTITY, seconds: 0.0 })
    }

    pub fn advance(&mut self, seconds: f32) {
        self.seconds += seconds;
    }

    pub fn is_over(&self) -> bool {
        self.takes.iter().filter_map(|take| take.keys.last()).all(|key| key.time <= self.seconds)
    }

    pub fn shot(&self) -> Shot {
        let has_begun = |take: &&CameraFlight| take.keys[0].time <= self.seconds;
        let take = self.takes.iter().rfind(has_begun).unwrap_or(&self.takes[0]);
        shot_at(take, self.base, self.seconds)
    }
}

/// What a take shows, whose keys are relative to `base`.
pub fn shot_at(take: &CameraFlight, base: Mat4, seconds: f32) -> Shot {
    let [x, y, z, pitch, yaw, roll, fov] = values_at(take, seconds);
    // Its columns point to the left, up and ahead.
    let turn = Mat3::from_euler(EulerRot::YXZ, yaw, pitch, roll);
    Shot {
        eye: base.transform_point3(Vec3::new(x, y, z)),
        forward: base.transform_vector3(turn.z_axis),
        up: base.transform_vector3(turn.y_axis),
        fov,
    }
}

fn is_free(take: &CameraFlight) -> bool {
    !take.keys.is_empty() && take.keys.iter().all(|key| key.is_free)
}

fn values(view: &CameraView) -> Values {
    let ([x, y, z], [pitch, yaw, roll]) = (view.position, view.angles);
    [x, y, z, pitch, yaw, roll, view.fov]
}

/// Where a take is on its curve. Before the first and after the last key it stands still.
fn values_at(take: &CameraFlight, seconds: f32) -> Values {
    let keys = &take.keys;
    let next = keys.iter().position(|key| key.time > seconds).unwrap_or(keys.len());
    let (Some(before), Some(after)) = (next.checked_sub(1), keys.get(next)) else {
        return values(&keys[next.min(keys.len() - 1)].view);
    };
    let (from, to) = (values(&keys[before].view), values(&after.view));
    let lasts = after.time - keys[before].time;
    let part = (seconds - keys[before].time) / lasts;
    let (square, cube) = (part * part, part * part * part);
    let (leaves, arrives) = (slope(take, before, before, lasts), slope(take, next, before, lasts));
    std::array::from_fn(|i| {
        (2.0 * cube - 3.0 * square + 1.0) * from[i]
            + (cube - 2.0 * square + part) * leaves[i]
            + (3.0 * square - 2.0 * cube) * to[i]
            + (cube - square) * arrives[i]
    })
}

/// How fast the curve passes a key, for the time between key `before` and the next one.
fn slope(take: &CameraFlight, key: usize, before: usize, lasts: f32) -> Values {
    let keys = &take.keys;
    let has_both_sides = key > 0 && key + 1 < keys.len();
    let (from, to) = if has_both_sides { (key - 1, key + 1) } else { (before, before + 1) };
    let share = match take.curve {
        Curve::Even => 0.5,
        Curve::Timed => lasts / (keys[to].time - keys[from].time),
    };
    let (from, to) = (values(&keys[from].view), values(&keys[to].view));
    std::array::from_fn(|i| (to[i] - from[i]) * share)
}

/// What the game shows on maps without a flight: the car from behind its left side, then from its
/// nose. Its own file for this can't be read, so these are places the camera passed in the game.
fn standard() -> Vec<CameraFlight> {
    /// The seconds, then the place and the direction, both to the left of the car, up and ahead.
    type Seen = (f32, [f32; 3], [f32; 3]);
    const SIDE: [Seen; 3] = [
        (0.0, [3.223, 0.914, -2.016], [-0.831, -0.131, 0.541]),
        (1.09, [3.224, 1.116, -2.530], [-0.739, -0.196, 0.645]),
        (2.1, [3.151, 1.322, -2.999], [-0.640, -0.255, 0.725]),
    ];
    const NOSE: [Seen; 3] = [
        (2.1, [0.215, 1.618, 1.452], [-0.107, -0.437, -0.893]),
        (2.95, [0.137, 1.623, 1.239], [-0.058, -0.499, -0.865]),
        (4.2, [0.027, 1.629, 0.909], [0.009, -0.586, -0.810]),
    ];
    let key = |(time, position, [left, up, ahead]): Seen| CameraKey {
        time,
        // Counted from the back, for the second take looks there and must not turn the long way.
        view: CameraView { position, angles: [(-up).asin(), PI + (-left).atan2(-ahead), 0.0], fov: 40.0 },
        is_free: true,
        anchor: None,
    };
    [SIDE, NOSE].map(|seen| CameraFlight { curve: Curve::Timed, keys: seen.map(key).to_vec() }).to_vec()
}

/// The game's own file for this can't be read either. Everything on the podium stays in view.
fn past_podium() -> Vec<CameraFlight> {
    /// Between the drivers and the screen behind them.
    const MIDDLE: Vec3 = Vec3::new(0.0, 4.6, -1.5);
    let key = |(time, eye): (f32, [f32; 3])| {
        let ahead = (MIDDLE - Vec3::from(eye)).normalize();
        // Both ends look towards the back, so the yaw counts from there and never turns the long way.
        let angles = [(-ahead.y).asin(), PI + (-ahead.x).atan2(-ahead.z), 0.0];
        CameraKey { time, view: CameraView { position: eye, angles, fov: 45.0 }, is_free: true, anchor: None }
    };
    let keys = [(0.0, [-9.0, 2.6, 11.0]), (6.0, [0.0, 3.6, 13.5]), (12.0, [7.0, 4.4, 12.0])];
    vec![CameraFlight { curve: Curve::Even, keys: keys.map(key).to_vec() }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(curve: Curve, keys: &[(f32, [f32; 3], [f32; 3])]) -> CameraFlight {
        let key = |&(time, position, angles): &(f32, [f32; 3], [f32; 3])| CameraKey {
            time,
            view: CameraView { position, angles, fov: 60.0 },
            is_free: true,
            anchor: None,
        };
        CameraFlight { curve, keys: keys.iter().map(key).collect() }
    }

    /// Places that the game's camera passed on the maps with these keys.
    #[test]
    fn a_flight_passes_where_it_does_in_the_game() {
        let even = take(
            Curve::Even,
            &[
                (0.0, [1047.5444, 111.94995, 1075.9006], [0.232_710_75, -0.430_331_65, 0.0]),
                (2.8438692, [1055.5284, 117.52942, 1025.3953], [0.227_061_54, -1.047_763_7, 0.0]),
                (6.4068136, [938.8563, 106.51665, 995.0094], [0.116_354_98, -0.701_941_1, 0.0]),
            ],
        );
        let flight = Flight { takes: vec![even], base: Mat4::IDENTITY, seconds: 3.269 + 0.2 };
        assert!(flight.shot().eye.distance(Vec3::new(1040.98193, 116.44446, 1018.46759)) < 0.1);

        let timed = take(
            Curve::Timed,
            &[
                (0.0, [944.0985, 40.568283, 1912.2423], [-0.121_362_67, 2.661_191_7, 0.0]),
                (1.2882836, [911.694, 80.76215, 1939.7516], [0.091_535_02, 2.654_875_3, 0.055_699_322]),
                (5.0, [898.17163, 97.53498, 1951.2311], [0.180_376_78, 2.652_239_3, 0.078_942_54]),
            ],
        );
        let flight = Flight { takes: vec![timed], base: Mat4::IDENTITY, seconds: 3.018 };
        let shot = flight.shot();
        assert!(shot.forward.distance(Vec3::new(0.46395, -0.15032, -0.87301)) < 0.005);
        assert!(shot.up.distance(Vec3::new(0.13321, 0.98613, -0.09901)) < 0.005);
    }

    #[test]
    fn a_podium_stays_in_front_of_the_camera() {
        let podium = Mat4::from_translation(Vec3::new(500.0, 20.0, 700.0)) * Mat4::from_rotation_y(1.0);
        let mut flight = Flight::around_podium(&[], podium);
        while !flight.is_over() {
            let shot = flight.shot();
            let towards = podium.transform_point3(Vec3::new(0.0, 4.6, -1.5)) - shot.eye;
            assert!(towards.normalize().dot(shot.forward) > 0.99);
            flight.advance(0.5);
        }
    }

    #[test]
    fn a_map_without_a_flight_shows_the_car() {
        let car = Mat4::from_translation(Vec3::new(100.0, 10.0, 50.0));
        let mut flight = Flight::new(&[], car);
        assert!((flight.shot().eye.x - 103.223).abs() < 1e-3);
        assert!(!flight.is_over());
        flight.advance(2.2);
        for _ in 0..20 {
            assert!(flight.shot().forward.z < -0.8);
            flight.advance(0.1);
        }
        flight.advance(0.1);
        assert!(flight.is_over());
    }
}
