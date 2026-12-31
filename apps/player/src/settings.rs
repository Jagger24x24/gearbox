use gearbox_platform::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use gearbox_render::renderer::Quality;

use crate::controls::ControlSettings;
use crate::wardrobe::country_code;

/// When the panel with the medals of the track shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordsVisibility {
    Hide,
    /// The author's time appears with the gold medal.
    #[default]
    Progressive,
    Always,
}

impl RecordsVisibility {
    pub const ALL: [Self; 3] = [Self::Hide, Self::Progressive, Self::Always];

    pub fn step(self, by: isize) -> Self {
        Self::ALL[(self as isize + by).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hide => "Hide",
            Self::Progressive => "Progressive",
            Self::Always => "Always",
        }
    }
}

/// What the stadium car wears.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkinChoice {
    /// The skin of the player's country.
    #[default]
    // Earlier versions could also wear what the last run in the game had.
    #[serde(alias = "LastRun")]
    Country,
    /// A file in the game's folder of skins, by its name.
    File(String),
}

/// The graphics chips of phones are slow for all the pixels on their screens, and get hot.
const IS_PHONE: bool = cfg!(target_os = "android");

/// What the player can change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Who plays. Empty until the player has told.
    pub name: String,
    /// The player's country, by the name the game gives it.
    pub region: String,
    /// Not kept, for the window starts small.
    #[serde(skip)]
    pub full_screen: bool,
    pub vertical_sync: bool,
    /// The most pictures in a second. Nothing limits them at 0.
    pub frame_limit: f32,
    /// How many percent of the window's pixels are drawn along each side of the scene.
    pub resolution: f32,
    pub smooth_edges: bool,
    pub shadows: bool,
    /// Darken the corners that light from around hardly reaches.
    pub corner_shading: bool,
    pub plants: bool,
    pub clouds: bool,
    /// Trace light and mirrors with rays, where the graphics card can.
    pub ray_tracing: bool,
    /// Whether the graphics card can do that.
    #[serde(skip)]
    pub can_trace_rays: bool,
    pub audio: bool,
    /// The volumes are in decibels.
    pub master_volume: f32,
    pub effects_volume: f32,
    pub music_volume: f32,
    pub menu_volume: f32,
    pub mute_unfocused: bool,
    /// Begin with the menus, without the game's warning, logos and film.
    pub skip_intro: bool,
    /// The loudness in quarters, as earlier versions kept it.
    #[serde(skip_serializing)]
    volume: Option<u8>,
    /// Whether the first press of cameras 1, 2 and 3 shows their alternative.
    pub alternate_cameras: [bool; 3],
    /// Name the effect of a special block.
    pub effect_messages: bool,
    pub checkpoint_counter: bool,
    pub records: RecordsVisibility,
    /// Whether the panel of records is folded out.
    pub records_open: bool,
    /// Drive against the best run.
    pub shows_ghost: bool,
    /// Whether the pictures of signs are downloaded from the sites that the map names.
    pub sign_pictures: bool,
    /// Whether Openplanet and its plugins run.
    pub plugins: bool,
    /// The color of the driver's lights and of the cars without a skin, in steps around the hues.
    pub car_color: u8,
    pub skin: SkinChoice,
    /// Whether the driver has the first of the two bodies.
    pub first_build: bool,
    /// Whether the driver wears the plain suit and not their country's.
    pub plain_suit: bool,
    /// The three characters on the back of the car. Empty until the player's name is known.
    pub trigram: String,
    pub controls: ControlSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            name: String::new(),
            region: String::new(),
            full_screen: false,
            vertical_sync: true,
            frame_limit: if IS_PHONE { 60.0 } else { 0.0 },
            resolution: if IS_PHONE { 50.0 } else { 100.0 },
            smooth_edges: true,
            shadows: true,
            corner_shading: !IS_PHONE,
            plants: true,
            clouds: true,
            ray_tracing: false,
            can_trace_rays: false,
            audio: true,
            master_volume: -5.0,
            effects_volume: 0.0,
            music_volume: 0.0,
            menu_volume: 0.0,
            mute_unfocused: true,
            // A browser would have to download the film first, and play it without its sound.
            skip_intro: cfg!(target_arch = "wasm32"),
            volume: None,
            alternate_cameras: [false; 3],
            effect_messages: true,
            checkpoint_counter: false,
            records: RecordsVisibility::default(),
            records_open: true,
            shows_ghost: true,
            sign_pictures: true,
            plugins: true,
            car_color: 0,
            skin: SkinChoice::default(),
            first_build: false,
            plain_suit: true,
            trigram: String::new(),
            controls: ControlSettings::default(),
        }
    }
}

impl Settings {
    pub const COLORS: u8 = 24;
    /// The quietest and loudest volume.
    pub const DECIBELS: [f32; 2] = [-40.0, 0.0];
    pub const RESOLUTIONS: [f32; 2] = [25.0, 100.0];
    pub const RESOLUTION_STEP: f32 = 5.0;
    pub const FRAME_LIMITS: [f32; 2] = [0.0, 240.0];
    pub const FRAME_LIMIT_STEP: f32 = 30.0;

    /// How much work the renderer puts into its pictures.
    pub fn quality(&self) -> Quality {
        let [least, most] = Self::RESOLUTIONS;
        Quality {
            scale: self.resolution.clamp(least, most) / 100.0,
            smooths_edges: self.smooth_edges,
            shades_corners: self.corner_shading,
            grows_plants: self.plants,
            draws_clouds: self.clouds,
        }
    }

    /// How long a picture lasts at least, where something limits them.
    pub fn least_frame_seconds(&self) -> Option<f32> {
        (self.frame_limit >= 1.0).then(|| 1.0 / self.frame_limit)
    }

    pub fn hue(&self) -> f32 {
        f32::from(self.car_color % Self::COLORS) / f32::from(Self::COLORS)
    }

    /// The settings of the last time, or the usual ones.
    pub fn load() -> Self {
        let text = file().and_then(|file| fs::read_to_string(file).ok()).unwrap_or_else(|| "{}".into());
        Self::read(&text).unwrap_or_else(|error| {
            gearbox_platform::log!("settings: {error:#}");
            Self::default()
        })
    }

    /// Whether the player still has to say who they are.
    pub fn is_new(&self) -> bool {
        self.name.trim().is_empty() || country_code(&self.region).is_none()
    }

    fn read(text: &str) -> Result<Self> {
        let mut settings: Self = serde_json::from_str(text)?;
        settings.controls.keys.add_new_actions();
        settings.controls.buttons.add_new_actions();
        if let Some(quarters) = settings.volume.take() {
            settings.audio = quarters > 0;
            let loudness = f32::from(quarters.clamp(1, 4)) / 4.0;
            settings.master_volume = (40.0 * loudness.log10()).round();
        }
        Ok(settings)
    }

    pub fn save(&self) -> Result<()> {
        let file = file().context("no configuration folder on this system")?;
        fs::create_dir_all(file.parent().context("no folder")?)?;
        fs::write(&file, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("writing {}", file.display()))
    }
}

/// How much a volume in decibels multiplies a sound by.
pub fn gain(decibels: f32) -> f32 {
    // The lowest volume is off.
    if decibels <= Settings::DECIBELS[0] {
        return 0.0;
    }
    10_f32.powf(decibels / 20.0)
}

fn file() -> Option<PathBuf> {
    Some(gearbox_platform::dirs::config_dir()?.join("gearbox").join("player.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::Action;

    #[test]
    fn settings_survive_a_restart() {
        let mut settings = Settings { car_color: 7, menu_volume: -12.0, ..Default::default() };
        settings.controls.keys.bind(Action::Brake, winit::keyboard::KeyCode::Space);
        settings.controls.buttons.bind(Action::Camera1, gilrs::Button::Select);
        let kept = serde_json::to_string(&settings).unwrap();
        assert_eq!(Settings::read(&kept).unwrap(), settings);
        assert_eq!(Settings::read("{}").unwrap(), Settings::default());
    }

    #[test]
    fn the_settings_of_earlier_versions_still_count() {
        let settings = Settings::read(r#"{"shadows": false, "volume": 2, "car_color": 20}"#).unwrap();
        assert_eq!((settings.shadows, settings.car_color, settings.audio), (false, 20, true));
        assert_eq!(Settings::read(r#"{"skin": "LastRun"}"#).unwrap().skin, SkinChoice::Country);
        assert!(settings.is_new());
        assert_eq!(settings.master_volume, -12.0);
        assert!(!Settings::read(r#"{"volume": 0}"#).unwrap().audio);
    }
}
