use super::{Player, PlayerController};
use crate::{
    Quat, Vec3,
    math::{maxss, sincos},
    vehicle::Vehicle,
};

const INPUT_EPSILON: f32 = 0.00001;
const SEED_FRACTION: f32 = 1.1920929e-7;
const PERTURBATION_BIAS: f32 = 0.1;
const PERTURBATION_SCALE: f32 = 1.1;
const DISPLACEMENT_SCALE: f32 = 0.025;
const YAW_SCALE: f32 = 0.0015;
const MIN_SPEED_SQUARED: f32 = 1.0e-10;
const COUNT_FACTOR: u32 = 0xaa_aaaa;
const RANDOM_FRACTION: f32 = 9.313226e-10;
const SECOND_FORMULA_SPEED_SQUARED: f32 = 20.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputBits(pub u32);
impl InputBits {
    pub const REPLAY: Self = Self(2);
    pub fn packed(self, buttons: u32) -> u64 {
        let bits = self.0;
        let signed = (((bits << 21) as i32) >> 28) as u32;
        let low =
            bits & 16 | (signed & 15) << 27 | (buttons & 0x3f_ffff) << 5 | bits & 15 | (bits >> 5) << 31;
        let high = (((bits >> 12) & 1) * 2) | (bits >> 6) & 1;
        (high as u64) << 32 | low as u64
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InputState {
    pub bits: InputBits,
    pub axes: [f32; 4],
    pub shorts: [u16; 2],
    pub buttons: u32,
}
impl InputState {
    pub fn from_packed_bits(packed: u64) -> Self {
        let low = packed as u32;
        let bits = low & 31
            | (low >> 26) & 32
            | ((packed >> 32) as u32 & 1) << 6
            | (low >> 20) & 0x780
            | ((packed >> 33) as u32 & 1) << 12;
        Self { bits: InputBits(bits), buttons: (low >> 5) & 0x3f_ffff, ..Default::default() }
    }

    pub fn same(&self, other: &Self) -> bool {
        self.bits.packed(self.buttons) == other.bits.packed(other.buttons)
            && self.shorts == other.shorts
            && self.axes.iter().zip(other.axes).all(|(&left, right)| {
                let limit = maxss(1.0, maxss(left.abs(), right.abs())) * INPUT_EPSILON;
                limit >= (left - right).abs()
            })
    }
}

impl Player {
    pub fn input_history(&self) -> [InputState; 2] {
        [self.previous_input, self.current_input]
    }

    pub fn replay_inputs(&mut self, input: InputState, seed: u32) {
        self.replay_seed = seed;
        self.previous_input = self.current_input;
        self.current_input = input;
    }
}

/// How far to the side and by what angle the game nudges the car. Only the seed and the count decide it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Nudge {
    distance: f32,
    angle: f32,
}

impl Nudge {
    /// Runs recorded before the December 2026 game have seeds in this range, and keep the first formula.
    fn is_first_formula(seed: u32) -> bool {
        (1..=4).contains(&(seed >> 23))
    }

    fn new(seed: u32, count: u32, is_first: bool) -> Self {
        let mixed = count.wrapping_mul(COUNT_FACTOR) ^ seed;
        if is_first { Self::first_formula(mixed) } else { Self::second_formula(mixed) }
    }

    fn first_formula(seed: u32) -> Self {
        let sign = |bit: u32| if seed & (1u32 << bit) != 0 { 1.0 } else { -1.0 };
        let distance = ((((seed % 4999) as f32 / 4999.0 + (seed & 0x7f_ffff) as f32 * SEED_FRACTION) * 0.5
            + PERTURBATION_BIAS)
            * sign(12))
            / PERTURBATION_SCALE
            * DISPLACEMENT_SCALE;
        let angle = (((seed % 47777) as f32 / 47777.0 + PERTURBATION_BIAS) * sign(20)) / PERTURBATION_SCALE
            * YAW_SCALE;
        Self { distance, angle }
    }

    fn second_formula(seed: u32) -> Self {
        let mut random = Random(seed);
        let [a, b, c, d] = std::array::from_fn(|_| random.below(1 << 15));
        let fraction = |high: u32, low: u32| (high << 15 ^ low) as f32 * RANDOM_FRACTION;
        let distance = (f64::from(fraction(a, c)) * 0.025 + 0.0025) as f32;
        let angle = (f64::from(fraction(b, d)) * 0.0015 + 0.00015) as f32;
        Self { distance: random.sign() * distance, angle: random.sign() * angle }
    }
}

struct Random(u32);
impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = 0x3039u32.wrapping_sub(self.0.wrapping_mul(0x3e39_b193)) & 0x7fff_ffff;
        ((self.0 >> 16) * limit) >> 15
    }

    fn sign(&mut self) -> f32 {
        if self.below(100) & 1 == 0 { 1.0 } else { -1.0 }
    }
}

fn can_adjust(vehicle: &Vehicle, is_first: bool, speed_squared: f32) -> bool {
    if is_first {
        return speed_squared.sqrt() > 1.0 && vehicle.any_wheel_contact();
    }
    speed_squared > SECOND_FORMULA_SPEED_SQUARED && (vehicle.any_wheel_contact() || vehicle.level() != 0)
}

pub fn start_adjustment(
    player: &Player,
    vehicle: &mut Vehicle,
    controller: &mut PlayerController,
) -> Option<u32> {
    let speed = vehicle.vel;
    let squared = speed.x * speed.x + speed.y * speed.y + speed.z * speed.z;
    let is_first = player.is_older_game || Nudge::is_first_formula(player.replay_seed);
    if !can_adjust(vehicle, is_first, squared) {
        return None;
    }
    let count = controller.start_adjustments;
    controller.start_adjustments = (count.wrapping_add(1) ^ count) & 3 ^ count;
    if player.replay_seed == 0 {
        todo!("unseeded start adjustment");
    }
    let Nudge { distance, angle } = Nudge::new(player.replay_seed, u32::from(count & 3), is_first);
    let Quat { w, x, y, z } = vehicle.quat;
    let right_w = (z * 0.0 - x * 0.0) + w;
    let right_x = (x - y * 0.0) + w * 0.0;
    let right_y = (y * 0.0 - z) + w * 0.0;
    let right = Vec3::new(
        (z * right_y - right_x * x) * 2.0 + 1.0,
        (right_x * y - right_w * z) * 2.0 + 0.0,
        (right_w * x - y * right_y) * 2.0 + 0.0,
    );
    vehicle.quat = rotate_y(vehicle.quat, angle);
    let speed = if squared > MIN_SPEED_SQUARED && f32::MAX > squared {
        speed * (1.0 / squared.sqrt())
    } else {
        speed
    };
    let delta = Vec3::new(
        speed.z * right.x - speed.y * right.z,
        speed.x * right.z - speed.z * right.y,
        speed.y * right.y - speed.x * right.x,
    );
    vehicle.pos = Vec3::new(
        delta.x * distance + vehicle.pos.x,
        delta.y * distance + vehicle.pos.y,
        delta.z * distance + vehicle.pos.z,
    );
    Some(player.replay_seed)
}

pub fn rotate_y(quat: Quat, angle: f32) -> Quat {
    let (sine, cosine) = sincos(angle * 0.5);
    let Quat { w, x, y, z } = quat;
    Quat::new(
        w * cosine - ((sine * y + x * 0.0) + 0.0 * z),
        ((x * cosine + w * 0.0) + z * sine) - y * 0.0,
        ((y * cosine + w * sine) + x * 0.0) - z * 0.0,
        ((z * cosine + w * 0.0) + y * 0.0) - x * sine,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_of_the_december_2026_game_are_nudged_by_its_new_formula() {
        // The seed of a run that only ends at its recorded time with this formula.
        let nudge = Nudge::new(-1690524296i32 as u32, 1, false);
        assert!(
            (nudge.distance - 0.003697942).abs() < 1e-6 && (nudge.angle - -0.00034704155).abs() < 1e-7,
            "{nudge:?}"
        );
    }

    #[test]
    fn older_runs_keep_the_first_formula() {
        let seeds = [0, 1, 4, 5].map(|high: u32| high << 23 | 12345);
        assert_eq!(seeds.map(Nudge::is_first_formula), [false, true, true, false]);
        assert_eq!(Nudge::new(seeds[1], 0, true), Nudge::first_formula(seeds[1]));
    }
}
