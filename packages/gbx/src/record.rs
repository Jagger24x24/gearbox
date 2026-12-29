use std::f32::consts::PI;
use std::io::{Read, Write};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::reader::Reader;
use crate::replay::CLASS_ENT_RECORD_DATA;
use crate::writer::Writer;

pub const CLASS_VEHICLE_VIS: u32 = 0x0A01_8000;

#[derive(Debug, Clone, Serialize)]
pub struct RecordData {
    pub version: u32,
    pub start_ms: i32,
    pub end_ms: i32,
    pub descs: Vec<u32>,
    pub entities: Vec<Entity>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entity {
    pub class_id: u32,
    pub start_ms: i32,
    pub end_ms: i32,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sample {
    pub time_ms: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vehicle: Option<VehicleSample>,
    #[serde(skip)]
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub sequence: u8,
    pub position: [f32; 3],
    pub angle: u16,
    pub axis_heading: i16,
    pub axis_pitch: i16,
    pub speed: i16,
    pub velocity_heading: i8,
    pub velocity_pitch: i8,
}

impl Sample {
    pub fn motion(&self) -> Option<Motion> {
        motion(&self.raw)
    }
}

fn motion(d: &[u8]) -> Option<Motion> {
    let d = d.get(..69)?;
    let f = |i: usize| f32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    let i16_at = |i: usize| i16::from_le_bytes([d[i], d[i + 1]]);
    Some(Motion {
        sequence: d[43] >> 4,
        position: [f(47), f(51), f(55)],
        angle: u16::from_le_bytes([d[59], d[60]]),
        axis_heading: i16_at(61),
        axis_pitch: i16_at(63),
        speed: i16_at(65),
        velocity_heading: d[67] as i8,
        velocity_pitch: d[68] as i8,
    })
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VehicleSample {
    /// Counts the jumps so far, from 0 to 15 and around, as the car doesn't move through what lies between.
    pub sequence: u8,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub speed: f32,
    pub velocity: [f32; 3],
    pub side_speed: f32,
    pub steer: f32,
    pub gas: f32,
    pub brake: f32,
    pub rpm: u8,
    /// How far the wheels turned so far, in radians.
    pub wheel_rotation: [f32; 4],
    pub gear: u8,
    pub turbo_time: f32,
    pub is_turbo: bool,
    pub ground_contact: bool,
    pub top_contact: bool,
    pub wheel_materials: [u8; 4],
    pub wheel_damper: [f32; 4],
    pub wheel_contact: [bool; 4],
    pub wheel_slip: [bool; 4],
    pub wheel_icing: [f32; 4],
    pub wheel_dirt: [f32; 4],
    pub reactor_flags: u8,
    pub sim_time_coef: f32,
}

pub fn parse_node_chunks(r: &mut Reader) -> Result<RecordData> {
    let mut out = None;
    r.chunks("CPlugEntRecordData", |r, id, _| {
        if id != CLASS_ENT_RECORD_DATA {
            return Ok(false);
        }
        let version = r.u32()?;
        ensure!(version >= 5, "record data version {version} is pre-TM2020 and not supported");
        let uncompressed = r.len()?;
        let compressed = r.data()?;
        let mut payload = Vec::new();
        flate2::read::ZlibDecoder::new(compressed)
            .take(uncompressed as u64 + 1)
            .read_to_end(&mut payload)
            .context("zlib")?;
        ensure!(payload.len() == uncompressed, "zlib size mismatch");
        out = Some(parse_payload(&payload, version).context("record payload")?);
        Ok(true)
    })?;
    out.context("record data chunk missing")
}

fn parse_payload(buf: &[u8], version: u32) -> Result<RecordData> {
    let mut r = Reader::new(buf);
    let start_ms = r.i32()?;
    let end_ms = r.i32()?;

    let n = r.count(24)?;
    let mut descs = Vec::with_capacity(n);
    for _ in 0..n {
        descs.push(r.u32()?);
        r.i32()?;
        r.i32()?;
        r.i32()?;
        r.data()?;
        r.i32()?;
    }
    let notices = r.len()?;
    for _ in 0..notices {
        r.i32()?;
        r.i32()?;
        if version >= 4 {
            r.u32()?;
        }
    }

    let mut entities = Vec::new();
    let mut has_next = r.bool8()?;
    while has_next {
        let ty = r.len()?;
        let class_id = *descs.get(ty).context("entity type out of range")?;
        r.i32()?;
        let start_ms = r.i32()?;
        let end_ms = r.i32()?;
        if version >= 6 {
            r.i32()?;
        }
        let raw = if version < 11 { read_deltas(&mut r)? } else { read_columnar(&mut r)? };
        let samples = raw
            .into_iter()
            .map(|(time_ms, raw)| {
                let vehicle = (class_id == CLASS_VEHICLE_VIS).then(|| decode_vehicle(&raw)).flatten();
                Sample { time_ms, vehicle, raw }
            })
            .collect();
        entities.push(Entity { class_id, start_ms, end_ms, samples });

        has_next = r.bool8()?;
        if version >= 2 {
            while r.bool8()? {
                r.i32()?;
                r.i32()?;
                r.data()?;
            }
        }
    }
    Ok(RecordData { version, start_ms, end_ms, descs, entities })
}

fn read_deltas(r: &mut Reader) -> Result<Vec<(i32, Vec<u8>)>> {
    let mut out = Vec::new();
    while r.bool8()? {
        let t = r.i32()?;
        out.push((t, r.data()?.to_vec()));
    }
    Ok(out)
}

/// Cars at their times as the data of a node, which [`parse_node_chunks`] reads.
pub(crate) fn write_node_chunks(w: &mut Writer, end_ms: i32, cars: &[(i32, VehicleSample)]) -> Result<()> {
    const VERSION: u32 = 11;
    /// The size of a car in the game's memory and how many parts it notes down there.
    const CAR_DESCRIPTION: [i32; 3] = [872, 0, 33];
    const NOTED_PARTS: i32 = 25;
    const FIRST_ENTITY: i32 = 0x0200_0006;

    let mut payload = Writer::default();
    payload.i32(0);
    payload.i32(end_ms);
    payload.u32(1);
    payload.u32(CLASS_VEHICLE_VIS);
    CAR_DESCRIPTION.iter().for_each(|&part| payload.i32(part));
    payload.data(&[]);
    payload.i32(0);
    payload.i32(NOTED_PARTS);
    for part in 0..NOTED_PARTS {
        payload.i32(3);
        payload.i32(part);
        payload.u32(CLASS_VEHICLE_VIS);
    }

    payload.bytes(&[1]);
    [0, FIRST_ENTITY, 0, end_ms, 0].iter().for_each(|&part| payload.i32(part));
    write_columnar(&mut payload, cars);
    // No further entity, no events, and three empty lists.
    payload.bytes(&[0; 2 + 4]);

    let payload = payload.into_bytes();
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    packed.write_all(&payload)?;
    w.u32(CLASS_ENT_RECORD_DATA);
    w.u32(VERSION);
    w.u32(payload.len() as u32);
    w.data(&packed.finish()?);
    w.end_node();
    Ok(())
}

/// Each byte of all cars after another, as the difference to the car before.
fn write_columnar(w: &mut Writer, cars: &[(i32, VehicleSample)]) {
    w.u32(cars.len() as u32);
    if cars.is_empty() {
        return;
    }
    w.u32(CAR_BYTES as u32);
    let mut last_ms = 0;
    for (time_ms, _) in cars {
        w.i32(time_ms - last_ms);
        last_ms = *time_ms;
    }
    let encoded: Vec<_> = cars.iter().map(|(_, car)| car.encode()).collect();
    for column in 0..CAR_BYTES {
        let mut last = 0u8;
        for car in &encoded {
            w.bytes(&[car[column].wrapping_sub(last)]);
            last = car[column];
        }
    }
}

fn read_columnar(r: &mut Reader) -> Result<Vec<(i32, Vec<u8>)>> {
    let count = r.count(4)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let size = r.len()?;
    ensure!(size + 4 <= r.remaining() / count, "truncated sample columns");
    let mut time = 0i32;
    let mut out: Vec<(i32, Vec<u8>)> = Vec::with_capacity(count);
    for _ in 0..count {
        time = time.checked_add(r.i32()?).context("sample time overflow")?;
        out.push((time, vec![0; size]));
    }
    for col in 0..size {
        let slice = r.bytes(count)?;
        let mut acc = 0u8;
        for (row, d) in slice.iter().enumerate() {
            acc = acc.wrapping_add(*d);
            out[row].1[col] = acc;
        }
    }
    Ok(out)
}

/// How many bytes the game keeps of a car at each time.
const CAR_BYTES: usize = 116;
/// Nothing pushes or turns this way, in a byte from one side to the other.
const CENTER: u8 = 0x7f;
/// The usual values of the bytes whose meaning is unknown, and where they are.
const USUAL_BYTES: [(usize, u8); 11] = [
    (0, 0x45),
    (1, 0x17),
    (19, CENTER),
    (20, CENTER),
    (22, CENTER),
    (44, 0x33),
    (73, 0x10),
    (75, 0x01),
    (90, 0x50),
    (112, 0x06),
    (115, 0x02),
];
const TURBO: u8 = 0x80;

impl VehicleSample {
    /// The bytes that the game keeps of a car, the opposite of reading them.
    pub fn encode(&self) -> [u8; CAR_BYTES] {
        let unit = |share: f32| (share.clamp(0.0, 1.0) * 255.0).round() as u8;
        let signed = |share: f32| unit(share / 2.0 + 0.5);
        let part = |angle: f32, half_turn: f32, most: f32| (angle / half_turn * most).round();
        let mut bytes = [0; CAR_BYTES];
        USUAL_BYTES.iter().for_each(|&(at, usual)| bytes[at] = usual);
        let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);

        let side = ((f64::from(self.side_speed) / 2000.0 + 0.5) * 65536.0).clamp(0.0, 65535.0) as u16;
        put(2, &side.to_le_bytes());
        put(5, &[self.rpm]);
        for (wheel, turned) in self.wheel_rotation.iter().enumerate() {
            let turns = (turned / WHEEL_ROTATION_RANGE).rem_euclid(1.0);
            put(6 + 2 * wheel, &((turns * 65536.0) as u16).to_le_bytes());
        }
        put(14, &[signed(self.steer), unit(self.gas)]);
        put(18, &[unit(self.brake)]);
        put(21, &[unit(self.turbo_time)]);
        for wheel in 0..4 {
            put(23 + 2 * wheel, &[signed(self.wheel_damper[wheel] / 2.0), self.wheel_materials[wheel]]);
            put(81 + wheel, &[unit(self.wheel_icing[wheel])]);
            put(93 + 2 * wheel, &[unit(self.wheel_dirt[wheel])]);
        }
        put(31, &[0x03 | if self.is_turbo { TURBO } else { 0 }]);
        // Two bits for each wheel, the first wheel at the top of its byte.
        let wheels =
            std::array::from_fn(|i| u8::from(self.wheel_slip[i]) | u8::from(self.wheel_contact[i]) << 1);
        let [first, second, third, fourth]: [u8; 4] = wheels;
        put(32, &[first << 6, second | third << 2 | fourth << 4]);

        put(43, &[self.sequence << 4 | 0x03]);
        for (axis, place) in self.position.iter().enumerate() {
            put(47 + 4 * axis, &place.to_le_bytes());
        }
        // The same turn the other way round has an angle below half a turn.
        let [x, y, z, w] = self.rotation.map(|part| if self.rotation[3] < 0.0 { -part } else { part });
        let across = (x * x + y * y + z * z).sqrt();
        let half_angle = across.atan2(w);
        put(59, &(part(half_angle, PI, 65535.0) as u16).to_le_bytes());
        put(61, &(part(y.atan2(x), PI, 32767.0) as i16).to_le_bytes());
        put(63, &(part((z / across.max(f32::MIN_POSITIVE)).asin(), PI / 2.0, 32767.0) as i16).to_le_bytes());
        put(65, &((f64::from(self.speed).ln() * 1000.0).round() as i16).to_le_bytes());
        let [x, y, z] = self.velocity;
        let pitch = z.atan2(x.hypot(y));
        put(67, &[part(y.atan2(x), PI, 127.0) as i8 as u8, part(pitch, PI / 2.0, 127.0) as i8 as u8]);

        put(76, &[if self.top_contact { 0x20 } else { 0 }]);
        put(89, &[self.reactor_flags & !0x1 | u8::from(self.ground_contact)]);
        put(91, &[self.gear << 2 | 1]);
        put(102, &[unit(self.sim_time_coef)]);
        bytes
    }
}

/// How far a wheel turns until the game's number for it starts over: 256 full turns, in radians.
const WHEEL_ROTATION_RANGE: f32 = 256.0 * 2.0 * PI;

fn decode_vehicle(d: &[u8]) -> Option<VehicleSample> {
    if d.len() < 103 {
        return None;
    }
    let motion = motion(d)?;
    let u8_at = |i: usize| d[i];
    let unit = |b: u8| b as f32 / 255.0;
    let signed = |b: u8| (b as f32 / 255.0 - 0.5) * 2.0;

    let position = motion.position;
    let angle = motion.angle as f32 * PI / u16::MAX as f32;
    let axis_heading = motion.axis_heading as f32 * PI / i16::MAX as f32;
    let axis_pitch = motion.axis_pitch as f32 / i16::MAX as f32 * PI / 2.0;
    let speed = (motion.speed as f64 / 1000.0).exp() as f32;
    let vel_heading = motion.velocity_heading as f32 / i8::MAX as f32 * PI;
    let vel_pitch = motion.velocity_pitch as f32 / i8::MAX as f32 * PI / 2.0;
    let (sa, ca) = angle.sin_cos();
    let rotation = [
        sa * axis_pitch.cos() * axis_heading.cos(),
        sa * axis_pitch.cos() * axis_heading.sin(),
        sa * axis_pitch.sin(),
        ca,
    ];
    let velocity = [
        speed * vel_pitch.cos() * vel_heading.cos(),
        speed * vel_pitch.cos() * vel_heading.sin(),
        speed * vel_pitch.sin(),
    ];

    let slip1 = u8_at(32);
    let slip2 = u8_at(33);
    Some(VehicleSample {
        sequence: motion.sequence,
        position,
        rotation,
        speed,
        velocity,
        side_speed: ((u16::from_le_bytes([d[2], d[3]]) as f64 / 65536.0 - 0.5) * 2000.0) as f32,
        steer: signed(u8_at(14)),
        gas: unit(u8_at(15)) + unit(u8_at(18)),
        brake: unit(u8_at(18)),
        rpm: u8_at(5),
        wheel_rotation: [6, 8, 10, 12]
            .map(|i| f32::from(u16::from_le_bytes([d[i], d[i + 1]])) / 65536.0 * WHEEL_ROTATION_RANGE),
        gear: u8_at(91) >> 2,
        turbo_time: unit(u8_at(21)),
        is_turbo: u8_at(31) & TURBO != 0,
        ground_contact: u8_at(89) & 0x1 != 0,
        top_contact: u8_at(76) & 0x20 != 0,
        wheel_materials: [u8_at(24), u8_at(26), u8_at(28), u8_at(30)],
        wheel_damper: [23, 25, 27, 29].map(|i| signed(u8_at(i)) * 2.0),
        wheel_contact: [slip1 & 0x80 != 0, slip2 & 0x2 != 0, slip2 & 0x8 != 0, slip2 & 0x20 != 0],
        wheel_slip: [slip1 & 0x40 != 0, slip2 & 0x1 != 0, slip2 & 0x4 != 0, slip2 & 0x10 != 0],
        wheel_icing: [81, 82, 83, 84].map(|i| unit(u8_at(i))),
        wheel_dirt: [93, 95, 97, 99].map(|i| unit(u8_at(i))),
        reactor_flags: u8_at(89) & !0x1,
        sim_time_coef: unit(u8_at(102)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columnar_samples_reject_truncation_and_time_overflow() {
        for words in [[2, 1, 10, 20], [2, 0, i32::MAX, 1], [2, 0, i32::MIN, -1]] {
            let data: Vec<_> = words.into_iter().flat_map(i32::to_le_bytes).collect();
            assert!(read_columnar(&mut Reader::new(&data)).is_err());
        }
    }

    #[test]
    fn sample_bytes_wrap_but_timestamps_accumulate() {
        let mut data: Vec<_> = [2, 2, 10, 20].into_iter().flat_map(i32::to_le_bytes).collect();
        data.extend([255, 2, 3, 4]);
        assert_eq!(read_columnar(&mut Reader::new(&data)).unwrap(), [(10, vec![255, 3]), (30, vec![1, 7])]);
    }
}
