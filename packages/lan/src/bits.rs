//! Numbers of any width, packed from the lowest bit on.

use anyhow::{Result, ensure};
use glam::{Quat, Vec3};
use half::f16;

/// How many steps of the short numbers in a rotation make one.
const TURN_STEPS: f32 = 722.663_15;
/// The space a car can be in, and with how many bits along each axis.
const SPACE: [(u32, f64, f64); 3] = [(25, -2000.0, 10000.0), (23, -1000.0, 3000.0), (25, -2000.0, 10000.0)];

pub struct Reader<'a> {
    data: &'a [u8],
    used: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, used: 0 }
    }

    pub fn number(&mut self, bits: u32) -> Result<u64> {
        ensure!(self.used + bits as usize <= self.data.len() * 8, "a stream of bits ends too early");
        let value = (0..bits).fold(0, |value, bit| {
            let at = self.used + bit as usize;
            value | u64::from(self.data[at / 8] >> (at % 8) & 1) << bit
        });
        self.used += bits as usize;
        Ok(value)
    }

    pub fn bit(&mut self) -> Result<bool> {
        Ok(self.number(1)? != 0)
    }

    pub fn signed(&mut self, bits: u32) -> Result<i64> {
        let unused = 64 - bits;
        Ok((self.number(bits)? << unused) as i64 >> unused)
    }

    /// A number between two others, in even steps.
    pub fn between(&mut self, bits: u32, low: f64, high: f64) -> Result<f32> {
        Ok((self.number(bits)? as f64 * (high - low) / steps(bits, low, high) + low) as f32)
    }

    /// A time, which is often near another one.
    pub fn time(&mut self, base: u32) -> Result<u32> {
        Ok(match self.number(2)? {
            0 => 0,
            1 => u32::MAX,
            2 => base.wrapping_add_signed(self.signed(10)? as i32),
            _ => self.number(32)? as u32,
        })
    }

    pub fn rotation(&mut self) -> Result<Quat> {
        let largest = self.number(2)? as usize;
        let is_negative = self.bit()?;
        // The real part comes first.
        let mut parts = [0.0; 4];
        for part in (0..4).filter(|&part| part != largest) {
            parts[part] = self.signed(10)? as f32 / TURN_STEPS;
        }
        let rest = 1.0 - parts.iter().map(|part| part * part).sum::<f32>();
        parts[largest] = rest.max(0.0).sqrt() * if is_negative { -1.0 } else { 1.0 };
        let [w, x, y, z] = parts;
        Ok(Quat::from_xyzw(x, y, z, w))
    }

    pub fn position(&mut self) -> Result<Vec3> {
        let mut place = [0.0; 3];
        for (axis, (bits, low, high)) in place.iter_mut().zip(SPACE) {
            *axis = self.between(bits, low, high)?;
        }
        Ok(place.into())
    }

    /// A direction, as what turns the up axis there, and a length.
    pub fn vector(&mut self) -> Result<Vec3> {
        if self.bit()? {
            return Ok(Vec3::ZERO);
        }
        let turn = self.rotation()?;
        Ok(turn * Vec3::Y * f16::from_bits(self.number(16)? as u16).to_f32())
    }
}

/// Into how many steps a range is cut. One around zero has a step at zero, for which it gives up one.
fn steps(bits: u32, low: f64, high: f64) -> f64 {
    let most = ((1u64 << bits) - 1) as f64;
    if low == -high { most - 1.0 } else { most }
}

#[derive(Default)]
pub struct Writer {
    data: Vec<u8>,
    used: usize,
}

impl Writer {
    pub fn number(&mut self, value: u64, bits: u32) -> &mut Self {
        for bit in 0..bits {
            if self.used.is_multiple_of(8) {
                self.data.push(0);
            }
            self.data[self.used / 8] |= ((value >> bit & 1) as u8) << (self.used % 8);
            self.used += 1;
        }
        self
    }

    pub fn bit(&mut self, value: bool) -> &mut Self {
        self.number(u64::from(value), 1)
    }

    pub fn between(&mut self, value: f32, bits: u32, low: f64, high: f64) -> &mut Self {
        let part = (f64::from(value).clamp(low, high) - low) / (high - low);
        self.number((part * steps(bits, low, high)).round() as u64, bits)
    }

    pub fn time(&mut self, time: u32, base: u32) -> &mut Self {
        let after = i64::from(time) - i64::from(base);
        match time {
            0 => self.number(0, 2),
            u32::MAX => self.number(1, 2),
            _ if (-512..512).contains(&after) => self.number(2, 2).number(after as u64, 10),
            _ => self.number(3, 2).number(u64::from(time), 32),
        }
    }

    pub fn rotation(&mut self, turn: Quat) -> &mut Self {
        let parts = [turn.w, turn.x, turn.y, turn.z];
        let largest = (0..4).max_by(|&a, &b| parts[a].abs().total_cmp(&parts[b].abs())).unwrap_or(0);
        self.number(largest as u64, 2).bit(parts[largest] < 0.0);
        for part in (0..4).filter(|&part| part != largest) {
            self.number((parts[part] * TURN_STEPS).round() as i64 as u64, 10);
        }
        self
    }

    pub fn position(&mut self, place: Vec3) -> &mut Self {
        for (axis, (bits, low, high)) in place.to_array().into_iter().zip(SPACE) {
            self.between(axis, bits, low, high);
        }
        self
    }

    pub fn vector(&mut self, vector: Vec3) -> &mut Self {
        let length = f16::from_f32(vector.length());
        if length == f16::ZERO {
            return self.bit(true);
        }
        let turn = Quat::from_rotation_arc(Vec3::Y, vector.normalize());
        self.bit(false).rotation(turn).number(u64::from(length.to_bits()), 16)
    }

    /// Everything so far, in whole words of four bytes.
    pub fn finish(mut self) -> Vec<u8> {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_again() {
        let turn = Quat::from_xyzw(0.1, -0.7, 0.3, 0.2).normalize();
        let (place, speed) = (Vec3::new(1200.5, 34.25, -7.125), Vec3::new(-3.0, 0.5, 80.0));
        let mut writer = Writer::default();
        writer.number(5, 3).between(0.25, 8, -1.0, 1.0).between(0.0, 4, -1.0, 1.0);
        writer.rotation(turn).position(place).vector(speed).vector(Vec3::ZERO);
        writer.time(990, 1000).time(9000, 1000).time(u32::MAX, 1000).time(0, 1000);
        let bytes = writer.finish();
        assert!(bytes.len().is_multiple_of(4));
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.number(3).unwrap(), 5);
        assert!((reader.between(8, -1.0, 1.0).unwrap() - 0.25).abs() < 0.005);
        assert_eq!(reader.between(4, -1.0, 1.0).unwrap(), 0.0);
        assert!(reader.rotation().unwrap().angle_between(turn) < 0.005);
        assert!(reader.position().unwrap().distance(place) < 0.001);
        assert!(reader.vector().unwrap().distance(speed) < 0.3);
        assert_eq!(reader.vector().unwrap(), Vec3::ZERO);
        let times: Vec<_> = (0..4).map(|_| reader.time(1000).unwrap()).collect();
        assert_eq!(times, [990, 9000, u32::MAX, 0]);
        assert!(reader.number(40).is_err());
    }
}
