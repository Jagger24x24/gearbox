use crate::{nodes, packs::PackSet, unpack::GbxHead};
use anyhow::{Context, Result, ensure};
use gearbox_engine::{Curve, Key, vehicle::model::SurfaceMaterial};
use gearbox_gbx::reader::{FACADE, Reader};

/// The number that older files have for a list of surfaces.
const OLDER_MATERIALS: u32 = 0x51982080;

/// The car of Trackmania 2020 that is most like the ones from before it.
pub const NEWER_CAR: &str = "CarRally";

#[derive(Clone, Debug, PartialEq)]
pub struct Aux {
    pub wheel_impact_max: f32,
    pub wheel_impact_min: f32,
    pub body_impact_max: f32,
    pub body_impact_min: f32,
    pub curves: Vec<Curve>,
    pub groups: Vec<Vec<u32>>,
    pub times: [u32; 4],
    pub materials: Vec<SurfaceMaterial>,
}

fn head(b: &[u8]) -> Result<GbxHead> {
    crate::unpack::parse_head(b).context("truncated car asset")?
}
fn chunk(b: &[u8], class: u32, id: u32) -> Result<Reader<'_>> {
    let l = nodes::layout(b)?;
    ensure!(l.head.class_id == class, "wrong car auxiliary class");
    let matches: Vec<_> = b[l.head.body_start..]
        .windows(4)
        .enumerate()
        .filter(|(_, v)| *v == id.to_le_bytes())
        .map(|(i, _)| i + l.head.body_start)
        .filter(|&p| !l.nodes.iter().skip(1).any(|n| n.start <= p && n.end.is_some_and(|e| p < e)))
        .collect();
    ensure!(matches.len() == 1, "expected one car chunk {id:08x}, got {}", matches.len());
    let mut r = Reader::new(b);
    r.skip(matches[0] + 4)?;
    Ok(r)
}
fn curve(r: &mut Reader<'_>) -> Result<Curve> {
    ensure!(r.u32()? == 3, "car simple curve version");
    let n = r.u32()? as usize;
    ensure!(n < 65536, "car curve count");
    let flags = u32::from(r.u16()?);
    let keys = (0..n).map(|_| Ok(Key { x: r.f32()?, y: r.f32()? })).collect::<Result<_>>()?;
    Ok(Curve::new(flags, keys))
}

fn constant(value: f32) -> Curve {
    Curve::new(0, vec![Key { x: 0.0, y: value }])
}

pub fn selection(packs: &PackSet, car: &str) -> Result<(String, String)> {
    let own = format!("Vehicles/Items/Cars/{car}.Item.Gbx");
    let b = packs.read_path(&own)?;
    let l = nodes::layout(&b)?;
    let n = l.nodes.iter().find(|n| n.class_id == 0x2e01c000).context("VehicleStruct absent")?;
    selection_at(&crate::prefab::Ctx { buf: &b, layout: &l, path: &own }, n.start)
}

pub(crate) fn selection_at(ctx: &crate::prefab::Ctx<'_>, start: usize) -> Result<(String, String)> {
    let mut r = Reader::new(ctx.buf);
    r.skip(start)?;
    ensure!(r.u32()? == 0x2e01c000, "expected a VehicleStruct");
    let version = r.u32()?;
    ensure!(matches!(version, 0 | 3), "unsupported VehicleStruct version {version}");
    let model = r.u32()?;
    let visual = r.u32()?;
    if version == 3 {
        ensure!(
            r.u32()? == 0 && r.u32()? == 0 && r.u32()? == FACADE,
            "unsupported VehicleStruct extra objects"
        );
    }
    Ok((
        ctx.layout.head.ref_path(ctx.path, model).context("vehicle physics reference")?,
        ctx.layout.head.ref_path(ctx.path, visual).context("vehicle visual reference")?,
    ))
}

fn shared_path_of(packs: &PackSet, visual: &str) -> Result<String> {
    let b = packs.read_path(visual)?;
    let mut r = chunk(&b, 0x090e7000, 0x090e7000)?;
    r.skip(4)?;
    head(&b)?.ref_path(visual, r.u32()?).context("shared visual reference")
}

pub fn load(packs: &PackSet, visual: &str, paths: &[Option<String>; 2]) -> Result<Aux> {
    let b = packs.read_path(visual)?;
    let h = head(&b)?;
    let mut r = chunk(&b, 0x090e7000, 0x090e7000)?;
    let version = r.u32()?;
    ensure!(matches!(version, 9 | 18), "unsupported visual model version {version}");
    // The shared values of cars from before Trackmania 2020 lack its newer surfaces.
    let shared_path = if version == 18 {
        h.ref_path(visual, r.u32()?).context("shared visual reference")?
    } else {
        shared_path_of(packs, &selection(packs, NEWER_CAR)?.1)?
    };
    let mut r = chunk(&b, 0x090e7000, 0x090e7002)?;
    ensure!(r.u32()? == 5, "unsupported visual thresholds version");
    let wheel_impact_max = r.f32()?;
    let wheel_impact_min = r.f32()?;
    let body_impact_max = r.f32()?;
    let body_impact_min = r.f32()?;
    let b = packs.read_path(&shared_path)?;
    let mut r = chunk(&b, 0x090e8000, 0x090e8021)?;
    ensure!(r.u32()? == 5, "unsupported shared visual curves version");
    let mut curves = Vec::new();
    for _ in 0..4 {
        curves.push(curve(&mut r)?);
    }
    let mut r = chunk(&b, 0x090e8000, 0x090e8012)?;
    ensure!(r.u32()? == 10, "material group array version");
    let n = r.u32()?;
    ensure!(n < 256, "material group count");
    let mut groups = Vec::new();
    for _ in 0..n {
        r.u32()?;
        ensure!(r.u32()? == 0x090e9000 && r.u32()? == 0x090e9000, "material group class/chunk");
        let count = r.u32()?;
        ensure!(count < 256, "material group size");
        let mut ids = Vec::new();
        for _ in 0..count {
            ids.push(r.u32()?);
        }
        ensure!(r.u32()? == FACADE, "material group end");
        groups.push(ids);
    }
    let mut r = chunk(&b, 0x090e8000, 0x090e8023)?;
    ensure!(r.u32()? == 1, "visual impact timers version");
    r.u32()?;
    r.u32()?;
    let times = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
    let mut materials = Vec::new();
    for path in paths.iter().flatten() {
        materials.extend(read_materials(&packs.read_path(path)?)?);
    }
    Ok(Aux {
        wheel_impact_max,
        wheel_impact_min,
        body_impact_max,
        body_impact_min,
        curves,
        groups,
        times,
        materials,
    })
}

fn read_materials(b: &[u8]) -> Result<Vec<SurfaceMaterial>> {
    let h = head(b)?;
    ensure!(h.class_id == 0x01026000, "not material RefBuffer");
    let mut r = Reader::new(b);
    r.skip(h.body_start)?;
    read_materials_body(&mut r)
}

pub(crate) fn read_materials_body(r: &mut Reader<'_>) -> Result<Vec<SurfaceMaterial>> {
    ensure!(
        r.u32()? == 0x01026000
            && matches!(r.u32()?, 0x090f1000 | OLDER_MATERIALS)
            && r.u32()? == 1
            && r.u32()? == 10,
        "material RefBuffer header"
    );
    let n = r.u32()?;
    ensure!(n < 256, "material count");
    (0..n).map(|_| material(r)).collect()
}

fn material(r: &mut Reader<'_>) -> Result<SurfaceMaterial> {
    r.u32()?;
    ensure!(r.u32()? == 0x090f1000, "material class");
    ensure!(r.u32()? == 0x090f100f, "material scalar chunk");
    let bump_speed_period = r.f32()?;
    let bump_amplitude_scale = r.f32()?;
    ensure!(r.u32()? == 0x090f1010, "material chunk");
    let version = r.u32()?;
    ensure!(matches!(version, 7 | 14 | 16), "unsupported material version {version}");
    let speed_limit_scale = r.f32()?;
    let grip_scale = r.f32()?;
    let thrust_scale = r.f32()?;
    let brake_scale = r.f32()?;
    let index = r.u8()?;
    let bump_scale = r.f32()?;
    let bump_limit = r.f32()?;
    let roughness_size = r.f32()?;
    let roughness_by_speed = r.f32()?;
    r.skip(8)?;
    let rolling_response = r.f32()?;
    let sliding_response = r.f32()?;
    let contact_response = r.f32()?;
    let bumps_enabled = r.u32()?;
    let bump_period_x = r.f32()?;
    let bump_period_z = r.f32()?;
    let lateral_thrust = r.f32()?;
    let lateral_drag = r.f32()?;
    let mut material = SurfaceMaterial {
        speed_limit_scale,
        thrust_scale,
        brake_scale,
        grip_scale,
        rolling_response,
        sliding_response,
        contact_response,
        lateral_drag,
        lateral_thrust,
        yaw_drag: 0.0,
        coast_drag_scale: 1.0,
        brakes_fade: 0,
        gripping: 0,
        immersion_brake_drain: 0.0,
        steering_rate: 1.0,
        steering_visual_rate: 0.0,
        pivot_enabled: 1,
        bump_scale,
        bump_limit,
        bumps_enabled,
        bump_period_x,
        bump_period_z,
        index,
        thrust_by_speed: constant(1.0),
        steering_angle_by_speed: Curve::new(0, vec![Key { x: 0.0, y: 40.0 }, Key { x: 200.0, y: 25.0 }]),
        steering_by_speed: constant(1.0),
        grip_by_immersion: constant(1.0),
        thrust_by_alignment: constant(0.0),
        dirty_thrust_by_wheels: constant(1.0),
        dirty_delay_by_wheels: constant(0.0),
        roughness_size,
        roughness_by_speed,
        bump_speed_period,
        bump_amplitude_scale,
    };
    if version > 7 {
        material.gripping = r.u32()?;
        material.thrust_by_speed = curve(r)?;
        material.steering_angle_by_speed = curve(r)?;
        material.steering_visual_rate = r.f32()?;
        material.steering_by_speed = curve(r)?;
        material.grip_by_immersion = curve(r)?;
        material.immersion_brake_drain = r.f32()?;
        material.steering_rate = r.f32()?;
        material.pivot_enabled = r.u32()?;
        material.thrust_by_alignment = curve(r)?;
        material.yaw_drag = r.f32()?;
    }
    if version == 16 {
        material.coast_drag_scale = r.f32()?;
        material.dirty_thrust_by_wheels = curve(r)?;
        material.dirty_delay_by_wheels = curve(r)?;
        material.brakes_fade = r.u32()?;
    }
    ensure!(r.u32()? == FACADE, "material end");
    Ok(material)
}
