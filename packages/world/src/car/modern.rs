//! Prepares the cars of the older games for the grounds and effects that came after them.

use anyhow::Result;
use gearbox_engine::{
    curve::{Curve, Key},
    surface,
    vehicle::{Car, Tuning, model::SurfaceMaterial},
};
use gearbox_packs::{
    car_model::{self, Aux},
    packs::PackSet,
};

/// How the 2020 cars take grass on the green ground, whatever the car.
const GREEN_SPEED_LIMIT: f32 = 0.8;
const GREEN_THRUST: f32 = 0.9;

/// Wood makes the 2020 cars steer more the faster they go, as they steer less by themselves then. The cars
/// that keep their steering would spin, so for them it is always this much.
const STEADY_WOOD_STEERING: f32 = 1.1;

/// Gives an older car a value for every ground of the 2020 game. Without one, it would drive on
/// ice, plastic and tarmac as if they were concrete.
pub(super) fn surfaces(packs: &PackSet, car: Car, own: &Aux) -> Result<Aux> {
    let modern = car_model::load(packs, car.modern().name())?;
    let modern = modern.auxiliary();
    let mut adapted = own.clone();
    if car.modern() != Car::Sport {
        adapted.materials.clone_from(&modern.materials);
        return Ok(adapted);
    }
    let rally = car_model::load(packs, Car::Rally.name())?;
    let rally = rally.auxiliary();
    // Those with the driving model of the Stadium car slide like it, the others more like the rally car.
    let is_stadium_like = drives_like_stadium(car);
    let nearest = if is_stadium_like { modern } else { rally };
    // A ground can be listed twice. The later one counts.
    let find =
        |list: &Aux, index: u8| list.materials.iter().rfind(|material| material.index == index).cloned();
    let icy = find(nearest, surface::ROAD_ICE);
    // The older cars can barely start on ice, as no track of theirs was made of it.
    let on_ice = |index: u8| {
        if is_stadium_like {
            return Some(SurfaceMaterial { index, ..icy.clone()? });
        }
        let (own, icy) = (find(own, surface::ICE)?, icy.as_ref()?);
        Some(SurfaceMaterial {
            thrust_scale: own.thrust_scale.max(icy.thrust_scale),
            brake_scale: own.brake_scale.max(icy.brake_scale),
            index,
            ..own
        })
    };
    let green = find(own, surface::GRASS).map(|grass| SurfaceMaterial {
        speed_limit_scale: GREEN_SPEED_LIMIT,
        thrust_scale: GREEN_THRUST,
        ..grass
    });
    let mut fill = |index: u8, material: Option<SurfaceMaterial>| {
        let missing = adapted.materials.iter().all(|known| known.index != index);
        if let Some(material) = material.filter(|_| missing) {
            adapted.materials.push(SurfaceMaterial { index, ..material });
        }
    };
    fill(surface::DIRT, find(own, surface::DIRT_ROAD));
    fill(surface::RUBBER, find(modern, surface::RUBBER));
    fill(surface::NO_GRIP, find(modern, surface::NO_GRIP));
    fill(surface::ROAD_ICE, on_ice(surface::ROAD_ICE));
    fill(surface::ROAD_SYNTHETIC, find(own, surface::CONCRETE));
    fill(surface::GREEN, green);
    fill(surface::PLASTIC, find(nearest, surface::PLASTIC));
    fill(surface::TARMAC, find(nearest, surface::TARMAC));
    let mut replace = |material: Option<SurfaceMaterial>| {
        let Some(material) = material else { return };
        adapted.materials.retain(|known| known.index != material.index);
        adapted.materials.push(material);
    };
    replace(on_ice(surface::ICE));
    // Wood was little more than another look of the road in the older games.
    replace(find(nearest, surface::WOOD).map(|wood| match car {
        Car::Bay | Car::Island | Car::Lagoon => {
            let steering_by_speed = Curve::new(0, vec![Key { x: 0.0, y: STEADY_WOOD_STEERING }]);
            SurfaceMaterial { steering_by_speed, ..wood }
        }
        _ => wood,
    }));
    // Water had no lasting effect in the older games, so their grounds never dried the tyres.
    for material in &mut adapted.materials {
        if let Some(known) = find(modern, material.index) {
            material.gripping = known.gripping;
            material.immersion_brake_drain = known.immersion_brake_drain;
        }
    }
    Ok(adapted)
}

/// Whether a car has the driving model of the Stadium car.
fn drives_like_stadium(car: Car) -> bool {
    matches!(car, Car::ClassicStadium | Car::Bay | Car::Coast | Car::Island)
}

/// Lets a car with the driving model of the Stadium car steer while it slides on ice. These settings
/// only work while the tyres lose their grip.
fn sliding(modern: &Tuning, own: Tuning) -> Tuning {
    let modern = modern.clone();
    Tuning {
        effect_base_grip: modern.effect_base_grip,
        effect_minimum_grip: modern.effect_minimum_grip,
        effect_activation_speed: modern.effect_activation_speed,
        effect_rise_ms: modern.effect_rise_ms,
        effect_ground_fall_ms: modern.effect_ground_fall_ms,
        effect_air_fall_ms: modern.effect_air_fall_ms,
        effect_idle_fall_ms: modern.effect_idle_fall_ms,
        effect_coefficient_minimum: modern.effect_coefficient_minimum,
        drive_steering_degrees: modern.drive_steering_degrees,
        special_grip_blend_enabled: modern.special_grip_blend_enabled,
        special_grip_blend_ms: modern.special_grip_blend_ms,
        special_grip_transition_ms: modern.special_grip_transition_ms,
        grip_meter_recovery_ms: modern.grip_meter_recovery_ms,
        grip_meter_minimum: modern.grip_meter_minimum,
        special_grip_yaw_scale: modern.special_grip_yaw_scale,
        special_grip_steering_scale: modern.special_grip_steering_scale,
        special_grip_yaw_damping: modern.special_grip_yaw_damping,
        special_grip_lateral_scale: modern.special_grip_lateral_scale,
        material_slip: modern.material_slip,
        drive_lateral_friction: modern.drive_lateral_friction,
        drive_steering_drag: modern.drive_steering_drag,
        drive_yaw_by_speed: modern.drive_yaw_by_speed,
        drive_yaw_by_total_speed: modern.drive_yaw_by_total_speed,
        drive_yaw_by_alignment: modern.drive_yaw_by_alignment,
        drive_yaw_by_rate: modern.drive_yaw_by_rate,
        drive_thrust_by_forward_alignment: modern.drive_thrust_by_forward_alignment,
        drive_lateral_force_by_side_speed: modern.drive_lateral_force_by_side_speed,
        drive_longitudinal_drag: modern.drive_longitudinal_drag,
        drive_brake_by_speed: modern.drive_brake_by_speed,
        drive_transition_thrust: modern.drive_transition_thrust,
        drive_thrust_by_grip: modern.drive_thrust_by_grip,
        drive_thrust_by_side: modern.drive_thrust_by_side,
        drive_thrust_by_side_speed: modern.drive_thrust_by_side_speed,
        drive_thrust_by_slip: modern.drive_thrust_by_slip,
        ..own
    }
}

/// Adds the settings of the effects an older car has never met.
pub(super) fn effects(packs: &PackSet, car: Car, own: &mut Tuning) -> Result<()> {
    let modern = car_model::load(packs, car.modern().name())?;
    let decoded = gearbox_packs::tuning::decode(&packs.read_path(&modern.tuning_path)?)?;
    let modern = decoded.tunings[decoded.active].clone();
    let mut classic = std::mem::take(own);
    if drives_like_stadium(car) {
        classic = sliding(&modern, classic);
    }
    *own = Tuning {
        water_enabled: modern.water_enabled,
        water_righting_enabled: modern.water_righting_enabled,
        immersion_rise_ms: modern.immersion_rise_ms,
        buoyancy_fraction_power: modern.buoyancy_fraction_power,
        immersion_drain_by_speed: modern.immersion_drain_by_speed,
        water_lift_by_heading: modern.water_lift_by_heading,
        water_yaw_by_steering: modern.water_yaw_by_steering,
        water_angular_drag: modern.water_angular_drag,
        water_lift_by_speed: modern.water_lift_by_speed,
        water_lift_by_vertical_speed: modern.water_lift_by_vertical_speed,
        water_wheel_drag: modern.water_wheel_drag,
        water_lateral_force: modern.water_lateral_force,
        water_righting_by_tilt: modern.water_righting_by_tilt,
        water_exit_righting_by_rate: modern.water_exit_righting_by_rate,
        wet_grip: modern.wet_grip,
        wet_brake: modern.wet_brake,
        bumper_normal: modern.bumper_normal,
        slow_motion_duration_ms: modern.slow_motion_duration_ms,
        timed_turbo_period_ms: modern.timed_turbo_period_ms,
        turbo_boost_enabled: modern.turbo_boost_enabled,
        turbo_boost_duration_ms: modern.turbo_boost_duration_ms,
        special_material_enabled: modern.special_material_enabled,
        special_contact_depth_enabled: modern.special_contact_depth_enabled,
        special_contact_depth_by_speed: modern.special_contact_depth_by_speed,
        ..classic
    };
    Ok(())
}
