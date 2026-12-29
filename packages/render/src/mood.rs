//! The light, the sky and the shadows of a map's time of day.

use crate::air_light::AirGrid;
use crate::exposure::ExposureCurve;
use crate::grid::Grid;
use crate::mesh::Shadows;
use crate::open_sky::OpenSky;
use bytemuck::{Pod, Zeroable};
use gearbox_packs::visual::{Fog, Glow, Mood, SURROUNDINGS, SunGlow};
use gearbox_packs::water::{GLOW_DEPTHS, WaterLook};
use glam::{Mat4, Vec3};

/// Shadow maps around the camera, from sharp and near to coarse and far.
pub const CASCADES: usize = 3;
const RADII: [f32; CASCADES] = [22.0, 110.0, 650.0];
pub const SHADOW_SIZE: u32 = 2048;
/// How far towards the light something may stand and still cast a shadow here.
const REACH: f32 = 1500.0;

/// How much of the light on the ground comes back from everything around, measured in the game on
/// maps of two environments.
const BOUNCED: Vec3 = Vec3::new(0.300, 0.335, 0.345);
/// A rising or setting sun is below this height, and lights flat ground as if it stood at the other
/// one, measured in the game.
const LOW_SUN: f32 = 0.2;
const HEIGHT_OF_LOW_SUN: f32 = 0.025;
/// It lights walls and clouds all the more, whose glow in its color fills the shadows. This is how much
/// of its light they give, and by how much the light of the air grows, in the same picture.
const GLOW_OF_LOW_SUN: f32 = 0.04;
const AIR_OF_LOW_SUN: f32 = 1.3;
/// How much of the light of the air the clouds show by day, and with a low sun, measured in pictures of
/// the game's stadium.
const AIR_ON_CLOUDS: f32 = 1.0;
const LOW_AIR_ON_CLOUDS: f32 = 0.75;
/// The average brightness of a picture against the light, before one was measured.
const AVERAGE_BRIGHTNESS: f32 = 0.25;

/// The numbers of a [`Mood`] that the shader needs.
#[derive(Clone, Debug)]
pub struct Light {
    pub to_light: Vec3,
    pub light: Vec3,
    pub ambient: Vec3,
    /// The exposure until the first picture is measured.
    pub first_exposure: f32,
    pub exposure: ExposureCurve,
    pub fog: Fog,
    pub sun_glow: SunGlow,
    pub whole_sphere: bool,
    /// See [`Mood::is_indoors`].
    pub is_indoors: bool,
    clouds: CloudLight,
    /// The area of the [`crate::lamps::LampGrid`].
    pub lamps: [f32; 4],
    /// Where the first point of the [`OpenSky`] is and the distance between two, then their numbers.
    open_sky: [[f32; 4]; 2],
    /// The same for the light of lamps.
    lit_walls: [[f32; 4]; 2],
    /// The scales of the lightmap's two pictures.
    pub lightmap: [f32; 2],
    pub air_light: AirPlace,
    shade: Shade,
    surroundings: [[f32; 4]; SURROUNDINGS],
    water: WaterLight,
}

/// The numbers of the clouds in the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct CloudLight {
    /// The colors of the sides away from the sun and towards it.
    dark: [f32; 4],
    bright: [f32; 4],
    sunny_side: [f32; 4],
    far_side: [f32; 4],
    fog: [f32; 4],
    /// The light of the air, then whether they are lit.
    sky: [f32; 4],
}

/// The numbers of a [`WaterLook`] in the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct WaterLight {
    /// Their speed, their size, how far they lean and how far they bend what is below.
    waves: [f32; 4],
    /// One part of the deepest water, the metres it counts as, whether the depths in the middle count more
    /// and whether light bends at the surface.
    depth: [f32; 4],
    /// What is left of the light after a metre, then how steep the picture of the waves is.
    clear: [f32; 4],
    /// The ways across the sunlight in which the pictures of the caustics lie, by their size. Then their
    /// strength and how often a second they start over.
    caustics: [[f32; 4]; 2],
    glow: [[f32; 4]; GLOW_DEPTHS],
}

/// The two ways across the sunlight, along which the pictures of the caustics lie.
fn across_light(to_light: Vec3) -> [Vec3; 2] {
    let side = Vec3::Y.cross(-to_light).normalize_or(Vec3::X);
    [side, -to_light.cross(side)]
}

impl WaterLight {
    fn new(look: &WaterLook, to_light: Vec3) -> Self {
        let caustics = look.caustics.as_ref().map_or(Default::default(), |caustics| {
            let [side, along] = across_light(to_light);
            [
                (side / caustics.size).extend(caustics.strength).into(),
                (along / caustics.size).extend(caustics.period_seconds.recip()).into(),
            ]
        });
        let flag = |on: bool| f32::from(u8::from(on));
        let [red, green, blue] = look.clear.per_metre;
        Self {
            waves: [look.speed, look.scale, look.lean, look.bend],
            depth: [
                look.deepest.recip(),
                look.clear.metres,
                flag(look.clear.is_curved),
                flag(look.is_refracted),
            ],
            clear: [red, green, blue, look.steepness],
            caustics,
            glow: look.glow,
        }
    }
}

/// The shade of the clouds on everything below them.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Shade {
    /// The light where it is darkest, then how often it repeats per metre.
    dark: [f32; 4],
    /// The light where it is brightest, then how much of its size it moves by per second.
    bright: [f32; 4],
}

impl Shade {
    fn new(mood: &Mood) -> Self {
        let Some(shade) = &mood.cloud_shade else {
            return Self { dark: [1.0, 1.0, 1.0, 0.0], bright: [1.0, 1.0, 1.0, 0.0] };
        };
        Self {
            dark: Vec3::from(shade.dark).extend(shade.size.recip()).into(),
            bright: Vec3::from(shade.bright).extend(shade.period.recip()).into(),
        }
    }
}

fn air_on_clouds(mood: &Mood) -> Vec3 {
    if mood.to_light[1] < LOW_SUN {
        return Vec3::from(mood.air) * LOW_AIR_ON_CLOUDS;
    }
    Vec3::from(mood.air) * AIR_ON_CLOUDS
}

impl CloudLight {
    fn new(mood: &Mood) -> Self {
        let Some(clouds) = &mood.clouds else { return Self::default() };
        let color = |color: [f32; 3]| Vec3::from(color).extend(0.0).into();
        let glow = |glow: Glow| [glow.back[0], glow.back[1], glow.front[0], glow.front[1]];
        Self {
            dark: color(clouds.dark),
            bright: color(clouds.bright),
            sunny_side: glow(clouds.sunny_side),
            far_side: glow(clouds.far_side),
            fog: Vec3::from(clouds.fog).extend(0.0).into(),
            sky: air_on_clouds(mood).extend(f32::from(u8::from(clouds.is_lit))).into(),
        }
    }
}

fn numbers(grid: &Grid) -> [[f32; 4]; 2] {
    [grid.corner.extend(grid.step).into(), grid.size.as_vec3().extend(0.0).into()]
}

impl Light {
    pub fn new(mood: &Mood, lamps: [f32; 4], open_sky: &OpenSky) -> Self {
        let (to_light, light, ambient) =
            (Vec3::from(mood.to_light), Vec3::from(mood.light), Vec3::from(mood.ambient));
        let ambient =
            if to_light.y < LOW_SUN { ambient * AIR_OF_LOW_SUN + light * GLOW_OF_LOW_SUN } else { ambient };
        let average = AVERAGE_BRIGHTNESS * luminance(ambient + light * to_light.y);
        Self {
            to_light,
            light,
            ambient,
            first_exposure: mood.exposure(average),
            exposure: ExposureCurve {
                keys: mood.key.clone(),
                limits: mood.stops.map(f32::exp2),
                half_time: mood.half_time,
            },
            fog: mood.fog,
            sun_glow: mood.sun_glow,
            whole_sphere: mood.whole_sphere,
            is_indoors: mood.is_indoors,
            clouds: CloudLight::new(mood),
            shade: Shade::new(mood),
            surroundings: mood.surroundings.map(|light| Vec3::from(light).extend(0.0).into()),
            water: mood.water.as_ref().map(|look| WaterLight::new(look, to_light)).unwrap_or_default(),
            lamps,
            open_sky: numbers(&open_sky.grid),
            lightmap: Default::default(),
            air_light: AirPlace::default(),
            lit_walls: numbers(&open_sky.lit_walls.grid),
        }
    }

    /// How much light of the sun flat ground gets.
    fn on_ground(&self) -> f32 {
        if self.to_light.y < LOW_SUN { HEIGHT_OF_LOW_SUN } else { self.to_light.y }
    }

    /// How much of the fog there is at the height of the eye.
    fn fog_at(&self, height: f32) -> f32 {
        let [[bottom, least], [top, most]] = self.fog.heights;
        least + (most - least) * ((height - bottom) / (top - bottom)).clamp(0.0, 1.0)
    }

    /// How much of its light the sky shows.
    fn sky_shown(&self) -> f32 {
        let is_night = luminance(self.light) < MOONLIGHT;
        if self.whole_sphere && is_night { NIGHT_SKY } else { 1.0 }
    }

    /// A sharp shadow map for a small scene without a far part.
    pub fn small_shadows(&self, center: Vec3, radius: f32) -> Shadows {
        let cascade = Cascade::new(self.to_light, center, radius);
        Shadows { cascades: [cascade; CASCADES], statics: [Some(Vec::new()), None, None] }
    }

    pub fn cascades(&self, eye: Vec3, forward: Vec3) -> [Cascade; CASCADES] {
        RADII.map(|radius| Cascade::new(self.to_light, eye + forward * radius * 0.7, radius))
    }
}

fn luminance(color: Vec3) -> f32 {
    color.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// Light weaker than this comes from the moon.
const MOONLIGHT: f32 = 0.2;
/// How much of the light in the stadium's night sky picture shows, as measured in the game.
const NIGHT_SKY: f32 = 0.04;

/// One shadow map's view of the world, along the light.
#[derive(Clone, Copy, Debug)]
pub struct Cascade {
    pub view_proj: Mat4,
    /// The size of its pixels in the world.
    pub texel: f32,
    center: Vec3,
}

impl Cascade {
    fn new(to_light: Vec3, center: Vec3, radius: f32) -> Self {
        let side = if to_light.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
        let turn = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, -to_light, side);
        let texel = 2.0 * radius / SHADOW_SIZE as f32;
        // Moving by whole pixels keeps the edges of the shadows still.
        let middle = center;
        let center = turn.transform_point3(center);
        let (x, y) = ((center.x / texel).round() * texel, (center.y / texel).round() * texel);
        let depth = -center.z;
        let area = glam::camera::rh::proj::directx::orthographic(
            x - radius,
            x + radius,
            y - radius,
            y + radius,
            depth - REACH,
            depth + REACH,
        );
        Self { view_proj: area * turn, texel, center: middle }
    }
}

/// The far shadow map takes the longest to draw and changes the least, so it serves for several pictures.
#[derive(Default)]
pub struct FarShadows {
    drawn: Option<Cascade>,
    /// How many pictures it served for.
    served: u32,
}

impl FarShadows {
    const MOST_SERVED: u32 = 8;
    /// How far the wanted view may be from the drawn one, in metres.
    const MOST_AWAY: f32 = 100.0;

    /// Which view to use, and whether its shadows have to be drawn.
    pub fn choose(&mut self, wanted: Cascade) -> (Cascade, bool) {
        let serves = |drawn: &Cascade| {
            self.served < Self::MOST_SERVED && drawn.center.distance(wanted.center) < Self::MOST_AWAY
        };
        if let Some(drawn) = self.drawn.filter(serves) {
            self.served += 1;
            return (drawn, false);
        }
        *self = Self { drawn: Some(wanted), served: 1 };
        (wanted, true)
    }
}

/// Where the grid of the light in the air is. See [`AirGrid`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct AirPlace {
    corner: [f32; 4],
    /// The metres between two points.
    step: [f32; 4],
    /// How many points there are, or none.
    size: [f32; 4],
    scales: [f32; 4],
}

impl AirPlace {
    pub fn new(grid: &AirGrid) -> Self {
        let [around, upward, lamps] = grid.scales;
        Self {
            corner: grid.corner.extend(0.0).into(),
            step: grid.step.extend(0.0).into(),
            size: grid.size.as_vec3().extend(0.0).into(),
            scales: [around, upward, lamps, 0.0],
        }
    }
}

/// `Mood` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Uniform {
    cascades: [[[f32; 4]; 4]; CASCADES],
    /// The pixel size of every cascade, and whether there are shadows.
    texels: [f32; 4],
    /// Then whether there is a mood at all.
    to_light: [f32; 4],
    light: [f32; 4],
    /// Then the light's compass direction.
    ambient: [f32; 4],
    /// The light from everything around, then whether the sky picture is a whole sphere.
    bounce: [f32; 4],
    /// The near and far ends, the power and the most of it.
    fog: [f32; 4],
    /// The density of the fog, how much of the sky it hides, how much less light flat ground gets than its
    /// angle to the sun says, then how much of its light the sky shows.
    more: [f32; 4],
    lamps: [f32; 4],
    /// Then the power of the disc of the sun.
    fog_color: [f32; 4],
    /// See [`SunGlow::air`].
    air: [[f32; 4]; 2],
    clouds: CloudLight,
    shade: Shade,
    open_sky: [[f32; 4]; 2],
    lit_walls: [[f32; 4]; 2],
    /// The scales of the lightmap's two pictures.
    lightmap: [f32; 4],
    air_light: AirPlace,
    /// See [`Mood::surroundings`].
    surroundings: [[f32; 4]; SURROUNDINGS],
    water: WaterLight,
}

impl Uniform {
    /// `eye` is where the shader's coordinates start.
    pub fn new(light: &Light, cascades: Option<&[Cascade; CASCADES]>, eye: Vec3) -> Self {
        let flag = |on: bool| f32::from(u8::from(on));
        let from_ground = (light.ambient + light.light * light.on_ground()) * BOUNCED;
        let bounce = if light.is_indoors { Vec3::ZERO } else { from_ground };
        let from_eye = Mat4::from_translation(eye);
        let [near, middle, far] = cascades.map_or([0.0; CASCADES], |c| c.map(|cascade| cascade.texel));
        Self {
            cascades: cascades.map_or(Default::default(), |cascades| {
                cascades.map(|cascade| (cascade.view_proj * from_eye).to_cols_array_2d())
            }),
            texels: [near, middle, far, flag(cascades.is_some())],
            to_light: light.to_light.extend(1.0).into(),
            light: light.light.extend(0.0).into(),
            ambient: light.ambient.extend(light.to_light.x.atan2(light.to_light.z)).into(),
            bounce: bounce.extend(flag(light.whole_sphere)).into(),
            fog: [light.fog.near, light.fog.far, light.fog.power, light.fog.most * light.fog_at(eye.y)],
            more: [
                light.fog.density,
                light.fog.over_sky,
                light.to_light.y - light.on_ground(),
                light.sky_shown(),
            ],
            lamps: light.lamps,
            fog_color: Vec3::from(light.fog.color).extend(light.sun_glow.power).into(),
            air: light.sun_glow.air,
            clouds: light.clouds,
            shade: light.shade,
            open_sky: light.open_sky,
            lit_walls: light.lit_walls,
            lightmap: [light.lightmap[0], light.lightmap[1], 0.0, 0.0],
            air_light: light.air_light,
            surroundings: light.surroundings,
            water: light.water,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caustics_fall_along_the_sunlight() {
        for to_light in [Vec3::new(0.4, 0.8, -0.3).normalize(), Vec3::Y] {
            let [side, along] = across_light(to_light);
            for way in [side, along] {
                assert!((way.length() - 1.0).abs() < 1e-6 && way.dot(to_light).abs() < 1e-6);
            }
            assert!(side.dot(along).abs() < 1e-6 && side.y == 0.0);
        }
    }

    #[test]
    fn a_cascade_holds_its_surroundings_and_moves_by_whole_pixels() {
        let to_light = Vec3::new(0.4, 0.8, -0.3).normalize();
        let center = Vec3::new(812.3, 40.0, 1204.7);
        let cascade = Cascade::new(to_light, center, 22.0);
        for offset in [Vec3::ZERO, Vec3::X * 20.0, Vec3::NEG_Z * 20.0, to_light * 900.0] {
            let place = cascade.view_proj.project_point3(center + offset);
            assert!(place.x.abs() < 1.0 && place.y.abs() < 1.0 && (0.0..1.0).contains(&place.z));
        }
        // Closer to the light is closer to the shadow map.
        let depth = |point| cascade.view_proj.project_point3(point).z;
        assert!(depth(center + to_light) < depth(center));
        let moved = Cascade::new(to_light, center + Vec3::X * 0.3, 22.0);
        let shift = (moved.view_proj.project_point3(center) - cascade.view_proj.project_point3(center))
            * SHADOW_SIZE as f32
            / 2.0;
        assert!((shift.x - shift.x.round()).abs() < 0.05 && (shift.y - shift.y.round()).abs() < 0.05);
    }

    #[test]
    fn far_shadows_serve_until_they_are_old_or_far_off() {
        let at = |x: f32| Cascade::new(Vec3::Y, Vec3::X * x, 650.0);
        let mut far = FarShadows::default();
        let drawn = (0..17).filter(|&picture| far.choose(at(picture as f32)).1).collect::<Vec<_>>();
        assert_eq!(drawn, [0, 8, 16]);
        assert!(!far.choose(at(20.0)).1);
        assert!(far.choose(at(500.0)).1);
    }
}
