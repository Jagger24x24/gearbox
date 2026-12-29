//! The light and the sky of a map's environment at its time of day.

use super::{CloudShade, Clouds, NightSky, Texture};
use crate::packs::PackSet;
use crate::water::{Caustics, WaterLook};
use anyhow::{Context, Result};
use gearbox_gbx::map::Map;
use std::cmp::Ordering;

/// Part of the day's cycle between sunrise and sunset. In every environment of the packs, the sunrise
/// mood is just after the start, the sunset mood at the end and the day mood around the middle.
const DAYLIGHT: [f32; 2] = [0.5, 0.75];
/// Low suns keep this height, as they do in the packs' baked skies.
const LOWEST_LIGHT: f32 = 0.15;
/// Suns below this height are rising or setting.
const LOW_SUN: f32 = 0.2;

pub struct Mood {
    /// Towards the sun, or the moon at night.
    pub to_light: [f32; 3],
    pub light: [f32; 3],
    pub is_moonlit: bool,
    /// What the sky gives to surfaces that face up.
    pub ambient: [f32; 3],
    /// What the air gives to the clouds.
    pub air: [f32; 3],
    pub fog: Fog,
    pub sun_glow: SunGlow,
    /// How bright the picture should be for a scene's average light.
    pub key: Vec<[f32; 2]>,
    /// The least and most the picture may be brightened, in stops.
    pub stops: [f32; 2],
    /// Seconds until half of a change in brightness is made.
    pub half_time: f32,
    pub sky: Texture,
    /// Whether the sky picture goes all around, or stops at the horizon.
    pub whole_sphere: bool,
    /// Whether there is no sunlit ground around that passes light on.
    pub is_indoors: bool,
    /// The light that comes from the baked surroundings of the stadium, by height: the first from straight
    /// below, the last from straight above.
    pub surroundings: [[f32; 3]; SURROUNDINGS],
    pub clouds: Option<Clouds>,
    pub cloud_shade: Option<CloudShade>,
    pub water: Option<WaterLook>,
    /// Only while the moon shines.
    pub night: Option<NightSky>,
}

#[derive(Clone, Copy, Debug)]
pub struct Fog {
    pub color: [f32; 3],
    pub near: f32,
    pub far: f32,
    pub power: f32,
    pub most: f32,
    /// How fast it thickens per metre, besides the ramp.
    pub density: f32,
    /// Two heights of the eye, and how much of the fog there is at each.
    pub heights: [[f32; 2]; 2],
    /// How much of the sky and the clouds it hides, whatever their distance.
    pub over_sky: f32,
}

/// What the sun, or the moon, adds to the picture of the sky around itself.
#[derive(Clone, Copy, Debug)]
pub struct SunGlow {
    /// The higher, the smaller its disc.
    pub power: f32,
    /// The colors of the light in the air around it, then how fast each fades with the angle.
    pub air: [[f32; 4]; 2],
}

/// The number of heights in [`Mood::surroundings`].
pub const SURROUNDINGS: usize = 6;

/// The times that the game's editor sets for its moods. Day has one for each kind of environment.
const TIMES: [(f32, &str); 6] =
    [(0.1, "Night"), (0.306, "Sunrise"), (0.504, "Day"), (0.607, "Day"), (0.854, "Sunset"), (1.1, "Night")];

/// The mood nearest to the time the author set, or else the one in the decoration's name, such as
/// `48x48Screen155Sunset` or `SunsetScreen16x9`.
pub fn time_of_day(map: &Map) -> &'static str {
    let distance = |time: f32| map.day_time.map(|set| (set - time).abs());
    let nearest =
        TIMES.iter().min_by(|a, b| distance(a.0).partial_cmp(&distance(b.0)).unwrap_or(Ordering::Equal));
    if let (Some(_), Some((_, mood))) = (map.day_time, nearest) {
        return mood;
    }
    let name = map.decoration.as_deref().unwrap_or_default();
    ["Sunrise", "Sunset", "Night"].into_iter().find(|time| name.contains(time)).unwrap_or("Day")
}

impl Mood {
    pub fn load(packs: &PackSet, environment: &str, time_of_day: &str) -> Result<Self> {
        // The two sizes of stadium share their skies.
        let whole_sphere = environment.starts_with("Stadium");
        let environment = if whole_sphere { "Stadium" } else { environment };
        let folder = format!("{environment}\\Media\\Moods\\{time_of_day}");
        let read = |file: &str| packs.read_path(&format!("{folder}\\{file}"));
        let texture = |file: &str| Texture::decode(file, read(file)?);
        let settings = String::from_utf8(read("Mood.MoodSetting.xml")?)?;
        // The stadium's floodlights only show in its baked surroundings.
        let (sky_light, surroundings) = if whole_sphere {
            let cube = texture("EnvCubicHdr.dds")?;
            (light_from_above(&cube)?, light_by_height(&cube)?)
        } else {
            Default::default()
        };
        let mut mood = Self::read(&settings, sky_light, texture("SkyColor.dds")?)?;
        mood.whole_sphere = whole_sphere;
        mood.surroundings = surroundings;
        mood.clouds = Clouds::load(packs, &folder, &settings)
            .inspect_err(|e| gearbox_platform::log!("Clouds: {e:#}"))
            .ok();
        mood.cloud_shade = CloudShade::load(packs, &folder, &settings)
            .inspect_err(|e| gearbox_platform::log!("The shade of the clouds: {e:#}"))
            .ok();
        mood.water = WaterLook::load(packs, environment)
            .inspect_err(|e| gearbox_platform::log!("The water: {e:#}"))
            .ok();
        if let Some(water) = &mut mood.water {
            water.caustics = Caustics::load(packs, &settings)
                .inspect_err(|e| gearbox_platform::log!("The light in the water: {e:#}"))
                .ok();
        }
        if mood.is_moonlit {
            mood.night = night_sky(packs, &folder, &settings)
                .inspect_err(|e| gearbox_platform::log!("The stars: {e:#}"))
                .ok();
        }
        Ok(mood)
    }

    fn read(settings: &str, sky_light: [f32; 3], sky: Texture) -> Result<Self> {
        let light = Tag::find(settings, "Light")?;
        let latitude = light.number("Latitude")?.to_radians();
        let time = light.number("DayTime01")?;
        let color = |tag: &str| Tag::find(settings, tag)?.color("HdrColor");
        let (sun, moon) = (color("LDirSun")?, color("LDirMoon")?);
        let brightest = |color: [f32; 3]| color.into_iter().fold(0.0, f32::max);
        let night = brightest(moon) > brightest(sun);
        let ambient = color("LAmbient")?;
        let to_light = light_direction(latitude, time, night);
        let fog = Tag::find(settings, "Fog")?;
        let height = Tag::find(settings, "Height")?;
        let air = |name: &str| -> Result<[f32; 4]> {
            let tag = Tag::find(settings, name)?;
            let scale = tag.number("Scale")?;
            let [red, green, blue] = tag.hex("Color")?.map(|channel| channel * scale);
            Ok([red, green, blue, tag.number("Power")?])
        };
        let exposure = Tag::find(settings, "AutoExp")?;
        let curve = settings.split_once("<AvgLumi_to_KeyValue>").context("no exposure curve")?.1;
        let curve = curve.split_once("</AvgLumi_to_KeyValue>").context("open exposure curve")?.0;
        let key = curve.lines().filter(|line| line.contains("<Key ")).map(|line| {
            let key = Tag::find(line, "Key")?;
            Ok([key.number("In")?, key.number("Out")?])
        });
        Ok(Self {
            to_light,
            light: if night { moon } else { sun },
            air: ambient,
            ambient: light_of_sky(ambient, sky_light, to_light[1]),
            fog: Fog {
                color: fog.hex("Color")?,
                near: fog.number("DepthMin")?,
                far: fog.number("DepthMax")?,
                power: fog.number("Exponant")?,
                most: fog.number("IntensMax")?,
                density: fog.number("ExpDensity")?,
                heights: [
                    [height.number("YBottom")?, height.number("MulBottom")?],
                    [height.number("YTop")?, height.number("MulTop")?],
                ],
                over_sky: Tag::find(settings, "SkyClouds")?.number("GlobalIntens")?,
            },
            sun_glow: SunGlow {
                // The moon has a picture instead of a disc.
                power: if night { 0.0 } else { Tag::find(settings, "HdrSun")?.number("Power")? },
                air: [air("Atmo1")?, air("Atmo2")?],
            },
            key: key.collect::<Result<_>>()?,
            stops: [exposure.number("MinExposure")?, exposure.number("MaxExposure")?],
            half_time: exposure.number("SecondsToMidFalloff")?,
            sky,
            whole_sphere: false,
            is_indoors: false,
            surroundings: Default::default(),
            clouds: None,
            cloud_shade: None,
            water: None,
            is_moonlit: night,
            night: None,
        })
    }

    /// How much to brighten a scene whose average light is `luminance`.
    pub fn exposure(&self, luminance: f32) -> f32 {
        let after = self.key.iter().position(|key| key[0] >= luminance).unwrap_or(self.key.len());
        let wanted = match (after.checked_sub(1).map(|i| self.key[i]), self.key.get(after)) {
            (Some([x0, y0]), Some(&[x1, y1])) => y0 + (y1 - y0) * (luminance - x0) / (x1 - x0),
            (Some([_, y]), None) | (None, Some(&[_, y])) => y,
            (None, None) => luminance,
        };
        (wanted / luminance.max(1e-6)).clamp(self.stops[0].exp2(), self.stops[1].exp2())
    }
}

fn night_sky(packs: &PackSet, folder: &str, settings: &str) -> Result<NightSky> {
    let light = Tag::find(settings, "Light")?;
    let (latitude, time) = (light.number("Latitude")?.to_radians(), light.number("DayTime01")?);
    let moon_light = Tag::find(settings, "Atmo")?.number("MoonHdrScale")?;
    NightSky::load(packs, folder, moon_light, latitude, time)
}

/// The baked surroundings light a track where they are brighter than the air. A low sun reddens that picture, which must not color
/// the shadows, so then only its brightness counts.
fn light_of_sky(ambient: [f32; 3], sky: [f32; 3], sun_height: f32) -> [f32; 3] {
    if sun_height > LOW_SUN {
        return std::array::from_fn(|i| ambient[i].max(sky[i]));
    }
    let brightness = |light: [f32; 3]| light.iter().sum::<f32>();
    let gain = (brightness(sky) / brightness(ambient).max(1e-6)).max(1.0);
    ambient.map(|channel| channel * gain)
}

/// North is +Z and west is +X. The sun rises at the start of [`DAYLIGHT`] and sets at its end;
/// the moon crosses the same arc during the rest of the cycle.
fn light_direction(latitude: f32, time: f32, night: bool) -> [f32; 3] {
    let [rise, set] = DAYLIGHT;
    let crossed = if night {
        (time - set).rem_euclid(1.0) / (1.0 - (set - rise))
    } else {
        (time - rise) / (set - rise)
    };
    let lowest = (LOWEST_LIGHT / latitude.cos()).min(1.0).acos();
    let hour = ((crossed.clamp(0.0, 1.0) - 0.5) * std::f32::consts::PI).clamp(-lowest, lowest);
    [hour.sin(), latitude.cos() * hour.cos(), -latitude.sin() * hour.cos()]
}

/// The average of what the upper half of a cube map shines on the ground.
fn light_from_above(cube: &Texture) -> Result<[f32; 3]> {
    let pixels = cube_pixels(cube)?;
    Ok(average(pixels.iter().map(|pixel| (pixel.light, pixel.up.max(0.0) * pixel.size))))
}

/// The average light at each height of a cube map.
fn light_by_height(cube: &Texture) -> Result<[[f32; 3]; SURROUNDINGS]> {
    let pixels = cube_pixels(cube)?;
    let height =
        |pixel: &CubePixel| (((pixel.up + 1.0) / 2.0 * SURROUNDINGS as f32) as usize).min(SURROUNDINGS - 1);
    Ok(std::array::from_fn(|wanted| {
        let there = pixels.iter().filter(|pixel| height(pixel) == wanted);
        average(there.map(|pixel| (pixel.light, pixel.size)))
    }))
}

fn average(weighted: impl Iterator<Item = ([f32; 3], f32)>) -> [f32; 3] {
    let (mut sum, mut weights) = ([0.0; 3], 0.0);
    for (light, weight) in weighted {
        for (sum, channel) in sum.iter_mut().zip(light) {
            *sum += channel * weight;
        }
        weights += weight;
    }
    sum.map(|channel| channel / weights)
}

struct CubePixel {
    light: [f32; 3],
    /// How far up its direction points, from -1 to 1.
    up: f32,
    /// Its solid angle.
    size: f32,
}

fn cube_pixels(cube: &Texture) -> Result<Vec<CubePixel>> {
    const FACE: usize = 8;
    let (width, pixels) = cube.small_faces(FACE as u32)?;
    let width = width as usize;
    let pixel = |(i, &[red, green, blue, _]): (usize, &[f32; 4])| {
        let (face, row, column) = (i / (width * width), i / width % width, i % width);
        let side = |at: usize| (at as f32 + 0.5) / width as f32 * 2.0 - 1.0;
        let (u, v) = (side(column), side(row));
        let up = match face {
            2 => 1.0,
            3 => -1.0,
            _ => -v,
        };
        let length = (1.0 + u * u + v * v).sqrt();
        CubePixel { light: [red, green, blue], up: up / length, size: length.powi(-3) }
    };
    Ok(pixels.as_chunks::<4>().0.iter().enumerate().map(pixel).collect())
}

pub(crate) fn linear(screen: f32) -> f32 {
    if screen <= 0.04045 { screen / 12.92 } else { ((screen + 0.055) / 1.055).powf(2.4) }
}

/// One element of the settings, which never spreads its attributes over several lines.
pub(crate) struct Tag<'a>(&'a str);

impl<'a> Tag<'a> {
    pub fn find(settings: &'a str, name: &str) -> Result<Self> {
        let start = settings.find(&format!("<{name} ")).with_context(|| format!("mood without {name}"))?;
        Ok(Self(settings[start..].split('>').next().unwrap_or_default()))
    }

    fn value(&self, name: &str) -> Result<&'a str> {
        let (_, rest) =
            self.0.split_once(&format!(" {name}=\"")).with_context(|| format!("mood without {name}"))?;
        rest.split('"').next().context("open attribute")
    }

    pub fn number(&self, name: &str) -> Result<f32> {
        Ok(self.value(name)?.parse()?)
    }

    fn color(&self, name: &str) -> Result<[f32; 3]> {
        let channels: Vec<f32> =
            self.value(name)?.split_whitespace().map(str::parse).collect::<Result<_, _>>()?;
        channels.try_into().map_err(|_| anyhow::anyhow!("mood color {name}"))
    }

    /// The light of a screen color such as `ffb398`. An empty one is black.
    pub fn hex(&self, name: &str) -> Result<[f32; 3]> {
        let text = self.value(name)?;
        let color = if text.is_empty() { 0 } else { u32::from_str_radix(text, 16)? };
        Ok([16, 8, 0].map(|shift| linear((color >> shift & 0xff) as f32 / 255.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::TextureData;

    const SETTINGS: &str = r#"<Mood>
	<Light EnableStars="0" Latitude="45" DayTime01="0.75">
		<LAmbient HdrColor="0.5 0.6 0.8"/>
		<LDirSun HdrColor="2.5 2 1.5"/>
		<LDirMoon HdrColor="0 0 0"/>
	</Light>
	<Fog Version="1" DepthMin="2" DepthMax="12000" Exponant="0.9" IntensMin="0" IntensMax="0.07" ExpDensity="3.9e-05" Diffuse_sRGB="697c8e" Color="ff0000">
		<Height YBottom="-200" YTop="500" MulBottom="1" MulTop="0.8"/>
		<SkyClouds GlobalIntens="0.4"/>
	</Fog>
	<HdrSun Power="500000">
		<Atmo1 Power="20" Color="0000ff" Scale="2"/>
		<Atmo2 Power="3" Color="ffffff" Scale="0.5"/>
	</HdrSun>
	<AutoExp MinExposure="-2" MaxExposure="0" SecondsToMidFalloff="0.3">
		<AvgLumi_to_KeyValue>
			<Key In="0.1" Out="0.05"/>
			<Key In="0.5" Out="0.45"/>
		</AvgLumi_to_KeyValue>
	</AutoExp>
</Mood>"#;

    #[test]
    fn a_mood_reads_its_light_fog_and_exposure() {
        let file = TextureData::Encoded { format: image::ImageFormat::Png, file: Vec::new() };
        let sky = Texture { name: String::new(), width: 1, full_width: 1, height: 1, data: file };
        let mood = Mood::read(SETTINGS, [0.1, 0.7, 0.1], sky).unwrap();
        assert_eq!(mood.light, [2.5, 2.0, 1.5]);
        assert_eq!(mood.ambient, [0.5, 0.6, 0.8]);
        assert_eq!((mood.fog.far, mood.fog.most, mood.fog.color), (12000.0, 0.07, [1.0, 0.0, 0.0]));
        assert_eq!((mood.fog.heights, mood.fog.over_sky), ([[-200.0, 1.0], [500.0, 0.8]], 0.4));
        assert_eq!(mood.sun_glow.air, [[0.0, 0.0, 2.0, 20.0], [0.5, 0.5, 0.5, 3.0]]);
        assert!((mood.exposure(0.3) - 0.25 / 0.3).abs() < 1e-5);
        assert_eq!(mood.exposure(10.0), 0.25);
    }

    #[test]
    fn a_low_sun_does_not_color_the_shadows() {
        let (ambient, sky) = ([0.5, 0.5, 1.0], [2.0, 1.0, 1.0]);
        assert_eq!(light_of_sky(ambient, sky, 0.7), [2.0, 1.0, 1.0]);
        assert_eq!(light_of_sky(ambient, sky, 0.1), [1.0, 1.0, 2.0]);
    }

    #[test]
    fn the_sun_goes_from_east_to_west_and_the_moon_follows() {
        let latitude = 0.8;
        assert!(light_direction(latitude, 0.51, false)[0] < -0.9);
        assert!(light_direction(latitude, 0.75, false)[0] > 0.9);
        let noon = light_direction(latitude, 0.625, false);
        assert!(noon[0].abs() < 1e-5 && noon[1] > 0.6 && noon[2] < 0.0);
        assert!(light_direction(latitude, 0.125, true)[1] > 0.6);
        assert!((noon.map(|side| side * side).iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn decorations_name_their_time_of_day() {
        let of = |decoration: Option<&str>, day_time| {
            time_of_day(&Map { decoration: decoration.map(Into::into), day_time, ..Default::default() })
        };
        assert_eq!(of(Some("48x48Screen155Sunset"), None), "Sunset");
        assert_eq!(of(Some("SunsetScreen16x9"), None), "Sunset");
        assert_eq!(of(Some("Base64x64Day"), None), "Day");
        assert_eq!(of(None, None), "Day");
        // The author's time comes first.
        assert_eq!(of(Some("Sunrise64"), Some(0.854)), "Sunset");
        assert_eq!(of(Some("Day"), Some(0.1)), "Night");
        assert_eq!(of(Some("Day"), Some(0.99)), "Night");
    }
}
