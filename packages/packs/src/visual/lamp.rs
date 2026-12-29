//! The lamps in the packs' models: what they shine on, and how strongly.

use super::*;
use crate::prefab::{Ctx, NodeLink};
use anyhow::{Context, bail};
use gearbox_gbx::reader::Reader;

const LIGHT_CLASS: u32 = 0x0901d000;
const LIGHT_FILE: &str = ".light.gbx";
// The chunks of a light with its color, its reach and its cone.
const COLOR: u32 = 0x0400100a;
const REACH: u32 = 0x04002009;
/// Begins with switches, and has eleven numbers between those and how the light weakens.
const BULB: u32 = 0x04002008;
const CONE: u32 = 0x0400b003;
/// The switch of floodlights, lamp posts and others that are off by day.
const NIGHT_ONLY: u32 = 2;
/// Comes before every light.
const FLAG: [u8; 4] = 1u32.to_le_bytes();
/// A flag, a reference and a place take at least this much.
const SHORTEST: usize = 56;

/// How a light gets weaker up to its reach. At the share `x` of the reach,
/// `1 / (a + b * x + c * x * x) + d` of it is left: all of it at the lamp, and nothing at the end.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Falloff(pub [f32; 4]);

impl Falloff {
    /// How fast the light weakens at the lamp, and how much it holds against that, as in the game.
    pub fn new(slope: f32, tension: f32) -> Self {
        let slope = slope.min(-1e-5);
        let least = (6.103_515_6e-5 / -slope).sqrt().max(4.887_581e-4) * 1.001;
        let a = ((1.0 - tension).clamp(0.05, 1.0).powi(4) / slope + 1.0).max(least);
        let b = -a * a * slope;
        Self([a, b, (a * a / (1.0 - a) - b).max(0.0), (a - 1.0) / a])
    }

    pub fn left(self, share: f32) -> f32 {
        let Self([a, b, c, d]) = self;
        if share >= 1.0 { 0.0 } else { (1.0 / (a + b * share + c * share * share) + d).max(0.0) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Lamp {
    pub position: [f32; 3],
    /// Where a spot points.
    pub direction: [f32; 3],
    /// The color times the strength.
    pub color: [f32; 3],
    /// The light ends this many metres away.
    pub reach: f32,
    /// Where a spot is brightest and where it ends, in degrees from side to side.
    pub cone: Option<[f32; 2]>,
    pub falloff: Falloff,
    /// Whether it is off by day.
    pub night_only: bool,
}

impl Lamp {
    pub fn placed(self, place: Transform) -> Self {
        let turned = |v: [f32; 3]| {
            std::array::from_fn(|row| (0..3).map(|column| place[row * 3 + column] * v[column]).sum())
        };
        Self { position: point(place, self.position), direction: turned(self.direction), ..self }
    }
}

/// What a light file or an embedded light holds.
fn light(bytes: &[u8]) -> Result<Lamp> {
    let values = |id: u32, skipped: usize| -> Result<Reader<'_>> {
        let at = bytes.windows(4).position(|part| part == id.to_le_bytes());
        let mut r = Reader::new(bytes);
        r.skip(at.with_context(|| format!("light without chunk {id:#x}"))? + 4 + skipped)?;
        Ok(r)
    };
    let mut r = values(COLOR, 4)?;
    let color = [r.f32()?, r.f32()?, r.f32()?].map(|part| part.powf(2.2));
    r.u32()?;
    let strength = r.f32()? * r.f32()?;
    let reach = values(REACH, 0)?.f32()?;
    let mut bulb = values(BULB, 0)?;
    let night_only = bulb.u32()? & NIGHT_ONLY != 0;
    bulb.skip(44)?;
    let falloff = Falloff::new(bulb.f32()?, bulb.f32()?);
    let cone = values(CONE, 8).ok().map(|mut r| Ok::<_, anyhow::Error>([r.f32()?, r.f32()?])).transpose()?;
    Ok(Lamp {
        position: [0.0; 3],
        direction: [0.0, 0.0, 1.0],
        color: color.map(|part| part * strength),
        reach,
        cone,
        falloff,
        night_only,
    })
}

fn is_turn(place: &Transform) -> bool {
    let unit = |row: &[f32; 3]| (row.iter().map(|v| v * v).sum::<f32>() - 1.0).abs() < 1e-3;
    place[..9].as_chunks().0.iter().all(unit) && place.iter().all(|v| v.is_finite())
}

/// The light and its place, if they are at `at`: a flag, the light and a transform.
fn placed_light(ctx: &Ctx<'_>, at: usize) -> Result<(NodeLink<usize>, Transform)> {
    let mut r = decode::cursor(ctx.buf, at + FLAG.len())?;
    let light = ctx.noderef(&mut r, |c, r, class| {
        if class != LIGHT_CLASS {
            bail!("no light");
        }
        let start = r.pos();
        c.skip_node(r)?;
        Ok(start)
    })?;
    let mut place = IDENTITY;
    for value in &mut place {
        *value = r.f32()?;
    }
    if !is_turn(&place) {
        bail!("no place");
    }
    Ok((light, place))
}

impl VisualCache {
    /// The lamps at the end of a model, between `from` and `end`. What comes before them depends
    /// on the model's version, so this looks for them instead of reading all of it.
    pub(super) fn lamps(&mut self, ctx: &Ctx<'_>, from: usize, end: usize) -> Vec<Lamp> {
        let mut lamps = Vec::new();
        for at in (from..end.saturating_sub(SHORTEST)).filter(|&at| ctx.buf[at..].starts_with(&FLAG)) {
            let Ok((link, place)) = placed_light(ctx, at) else { continue };
            let found = match link {
                NodeLink::External(path) if norm(&path).ends_with(LIGHT_FILE) => {
                    self.read(&path).and_then(|bytes| light(&bytes))
                }
                NodeLink::Inline(start) => light(&ctx.buf[start..end]),
                NodeLink::Earlier(index) => {
                    let Some(node) = ctx.layout.nodes.iter().find(|node| node.index == index) else {
                        continue;
                    };
                    if node.class_id != LIGHT_CLASS {
                        continue;
                    }
                    light(&ctx.buf[node.start..node.end.unwrap_or(end)])
                }
                _ => continue,
            };
            match found {
                Ok(lamp) => lamps.push(lamp.placed(place)),
                Err(error) => self.report("lamp", ctx.path, format!("{error:#}")),
            }
        }
        lamps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: u32, values: &[f32]) -> Vec<u8> {
        let values = values.iter().flat_map(|value| value.to_le_bytes());
        id.to_le_bytes().into_iter().chain(values).collect()
    }

    #[test]
    fn a_light_weakens_from_all_of_it_to_nothing() {
        for (slope, tension, half) in [(-1.5, 0.3, 0.263), (-0.8, 0.7, 0.029), (-1.24, 0.206, 0.374)] {
            let falloff = Falloff::new(slope, tension);
            assert!((falloff.left(0.0) - 1.0).abs() < 1e-3 && falloff.left(0.999) < 5e-3);
            assert!((falloff.left(0.5) - half).abs() < 1e-3, "{}", falloff.left(0.5));
        }
    }

    #[test]
    fn a_light_has_its_color_reach_and_cone() {
        let mut bytes = chunk(COLOR, &[0.0, 1.0, 0.0, 0.0, 0.0, 3.0, 2.0]);
        bytes.extend(chunk(REACH, &[56.0]));
        let mut bulb = [0.0; 14];
        (bulb[12], bulb[13]) = (-1.5, 0.3);
        let torch = light(&[bytes.clone(), chunk(BULB, &bulb)].concat()).unwrap();
        assert_eq!((torch.cone, torch.falloff, torch.night_only), (None, Falloff::new(-1.5, 0.3), false));
        bulb[0] = f32::from_bits(0x12);
        bytes.extend(chunk(BULB, &bulb));
        bytes.extend(chunk(CONE, &[0.0, 0.0, 20.0, 90.0]));
        let lamp = light(&bytes).unwrap();
        assert_eq!((lamp.color, lamp.reach), ([6.0, 0.0, 0.0], 56.0));
        assert!(lamp.night_only);
        assert_eq!(lamp.cone, Some([20.0, 90.0]));
        // Turned so that its front points up.
        let up = lamp.placed([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 5.0, 6.0, 7.0]);
        assert_eq!((up.position, up.direction), ([5.0, 6.0, 7.0], [0.0, 1.0, 0.0]));
        assert!(light(b"nothing").is_err());
    }
}
