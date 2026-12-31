//! The game's own page of settings, for the menus and for the pause of a race. Its script gets a tab with
//! what only Gearbox has, and loses what would do nothing here. What it shows and changes are the
//! [`Settings`] of the player.

use gearbox_menus::{Binding, Menus, Owner, Value};

use crate::controls::{self, Action, ControlSettings};
use crate::page_input;
use crate::settings::{RecordsVisibility, Settings};
use crate::wardrobe::COUNTRIES;

/// Where the game keeps the script.
pub const PATH: &str = "Libs/Nadeo/Trackmania/Components/Settings.Script.txt";

/// The game's settings that do something here, by the numbers that its script gives them.
#[rustfmt::skip]
const KEPT: [i32; 47] = [
    // The account, the trigram, the color, and what the menus show.
    101, 102, 103, 104, 105, 106, 108, 109, 111,
    // The display.
    201, 203, 212,
    // The sound with its volumes.
    301, 302, 304, 305, 306, 307, 309,
    // The controller and the bindings. The script needs the hidden choice of the car, which is 404.
    403, 404, 405, 406, 409, 410, 411, 413, 414, 415, 416, 417, 418,
    // The cameras, and what shows during a race.
    504, 505, 506, 507, 513, 516, 517, 518,
    // The credits, whether the intro is skipped, the state of the servers, and the pictures of signs.
    603, 605, 609, 610, 611, 616, 619,
];

/// The way that a setting is shown, by the numbers of the game's script.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Widget {
    Section = 1,
    List = 2,
    Text = 3,
    Check = 4,
}

/// A line of Gearbox's own tab.
struct Line {
    id: i32,
    widget: Widget,
    name: &'static str,
    about: &'static str,
    /// The variable that the page changes.
    field: &'static str,
    /// What a list has to choose from.
    choices: fn() -> Vec<String>,
}

const fn section(id: i32, name: &'static str) -> Line {
    Line { id, widget: Widget::Section, name, about: "", field: "", choices: Vec::new }
}

const fn check(id: i32, name: &'static str, field: &'static str, about: &'static str) -> Line {
    Line { id, widget: Widget::Check, name, about, field, choices: Vec::new }
}

/// The numbers in a range, as a list to choose from.
#[derive(Clone, Copy)]
struct Steps {
    range: [f32; 2],
    step: f32,
}

const RESOLUTIONS: Steps = Steps { range: Settings::RESOLUTIONS, step: Settings::RESOLUTION_STEP };
const FRAME_LIMITS: Steps = Steps { range: Settings::FRAME_LIMITS, step: Settings::FRAME_LIMIT_STEP };

impl Steps {
    fn all(self) -> impl Iterator<Item = f32> {
        let [least, most] = self.range;
        let last = ((most - least) / self.step).round() as u32;
        (0..=last).map(move |place| least + place as f32 * self.step)
    }

    /// The place of a number in the list.
    fn tell(self, number: f32) -> Value {
        let [least, most] = self.range;
        Value::Integer(((number.clamp(least, most) - least) / self.step).round() as i32)
    }

    fn hear(self, place: &Value) -> Option<f32> {
        self.all().nth(usize::try_from(place.integer().ok()?).ok()?)
    }
}

fn countries() -> Vec<String> {
    COUNTRIES.iter().map(|(_, name)| (*name).into()).collect()
}

fn resolutions() -> Vec<String> {
    RESOLUTIONS.all().map(|percent| format!("{percent} %")).collect()
}

fn frame_limits() -> Vec<String> {
    FRAME_LIMITS.all().map(|limit| if limit == 0.0 { "Off".into() } else { limit.to_string() }).collect()
}

const LINES: [Line; 14] = [
    section(701, "Player"),
    Line {
        id: 702,
        widget: Widget::Text,
        name: "Name",
        about: "Who drives, as the records and the replays name them",
        field: "Gearbox_Name",
        choices: Vec::new,
    },
    Line {
        id: 703,
        widget: Widget::List,
        name: "Region",
        about: "The country of the flag and of the clothes",
        field: "Gearbox_Region",
        choices: countries,
    },
    section(711, "Graphics"),
    Line {
        id: 714,
        widget: Widget::List,
        name: "Render resolution",
        about: "How much of the screen's resolution the race is drawn in. Lower is faster",
        field: "Gearbox_Resolution",
        choices: resolutions,
    },
    Line {
        id: 715,
        widget: Widget::List,
        name: "Frame rate limit",
        about: "The most pictures in a second. Fewer keep the device cool",
        field: "Gearbox_FrameLimit",
        choices: frame_limits,
    },
    check(716, "Antialiasing", "Gearbox_SmoothEdges", "Smooth the edges of everything"),
    check(712, "Shadows", "Gearbox_Shadows", "Draw the shadows of the track and the cars"),
    check(
        717,
        "Ambient occlusion",
        "Gearbox_CornerShading",
        "Darken the corners that little light reaches. Slow on phones",
    ),
    check(718, "Plants", "Gearbox_Plants", "Draw the grass and the bushes around the track"),
    check(719, "Clouds", "Gearbox_Clouds", "Draw the clouds in the sky"),
    check(
        RAY_TRACING,
        "Ray tracing",
        "Gearbox_RayTracing",
        "Trace the light and the mirrors with rays. Looks best, and needs a fast graphics card",
    ),
    section(721, "Plugins"),
    check(722, "Openplanet plugins", "Gearbox_Plugins", "Run Openplanet and its plugins. F3 shows its menus"),
];

/// Only there where the graphics card can do it.
const RAY_TRACING: i32 = 713;

/// Add Gearbox's tab to the script, and take out what does nothing here. Without a place that this counts
/// on there is nothing, for another version of the game could have another script.
pub fn adapt(script: &str, can_trace_rays: bool) -> Option<String> {
    let lines: Vec<&Line> = LINES.iter().filter(|line| line.id != RAY_TRACING || can_trace_rays).collect();
    let mut script = Script(script.to_owned());

    script.add_after(
        "{{{dump(C_SettingCategory_System)}}} => _(\"|Settings|System\")",
        ",\n\t7 => \"Gearbox\"",
    )?;
    let entries: String = lines.iter().map(|line| entry(line)).collect();
    script.add_before("#Const {{{P}}}C_Settings [", "\n]\n", &entries)?;

    let own = lines.iter().map(|line| line.id);
    let kept: Vec<String> = KEPT.into_iter().chain(own).map(|id| id.to_string()).collect();
    let skips = format!("\n\t\tif (![{}].exists(Setting.Id)) continue;", kept.join(", "));
    script.add_after("foreach (Setting in _Settings) {", &skips)?;

    let loads: String = lines.iter().filter_map(|line| load(line)).collect();
    script.add_after("switch (UpdatedSetting.Id) {", &loads)?;
    let applies: String = lines.iter().filter_map(|line| apply(line)).collect();
    script.add_before(
        "{{{P}}}K_Setting {{{P}}}Private_ApplySetting(",
        "\n\t\tcase {{{P}}}C_SettingId_ProfileTrigram: {",
        &applies,
    )?;
    script
        .add_after("{{{P}}}G_State = {{{P}}}Private_Initialize({{{P}}}G_State, {{{P}}}C_Settings);", LISTS)?;
    Some(script.0)
}

/// The choices of the game that there are here.
const LISTS: &str = r#"
{{{P}}}SetSettingList({{{P}}}C_SettingId_VideoDisplayMode, {{{P}}}K_List {
	Labels = [_("|DisplayMode|Fullscreen"), _("|DisplayMode|Windowed")],
	ValuesDisplayMode = [CDisplaySettings::EDisplayMode::FullscreenExclusive, CDisplaySettings::EDisplayMode::Windowed]
});
{{{P}}}SetSettingList({{{P}}}C_SettingId_VideoDisplaySync, {{{P}}}K_List {
	CanLoop = True,
	Labels = ["Off", "On"],
	ValuesDisplaySync = [CDisplaySettings::EDisplaySync::None, CDisplaySettings::EDisplaySync::VBlank1]
});"#;

struct Script(String);

impl Script {
    fn add_after(&mut self, place: &str, text: &str) -> Option<()> {
        let at = self.0.find(place)? + place.len();
        self.0.insert_str(at, text);
        Some(())
    }

    /// Add the text before the first `end` that comes after `start`.
    fn add_before(&mut self, start: &str, end: &str, text: &str) -> Option<()> {
        let start = self.0.find(start)?;
        let at = start + self.0[start..].find(end)?;
        self.0.insert_str(at, text);
        Some(())
    }
}

/// The line in the script's list of settings.
fn entry(line: &Line) -> String {
    let Line { id, name, about, .. } = line;
    let widget = line.widget as i32;
    let choices = match line.widget {
        Widget::List => {
            let labels: Vec<String> = (line.choices)().iter().map(|label| format!("\"{label}\"")).collect();
            format!(", List = {{{{{{P}}}}}}K_List {{ CanLoop = True, Labels = [{}] }}", labels.join(", "))
        }
        _ => String::new(),
    };
    format!(
        ",\n\t{{{{{{P}}}}}}K_Setting {{ Id = {id}, Category = 7, Name = \"{name}\", Type = {widget}, \
         InfoDescription = \"{about}\"{choices} }}"
    )
}

/// The part of the script's values that holds what a line shows.
fn value(line: &Line) -> Option<&'static str> {
    Some(match line.widget {
        Widget::Section => return None,
        Widget::List => "ValueInteger",
        Widget::Text => "ValueText",
        Widget::Check => "ValueBoolean",
    })
}

fn load(line: &Line) -> Option<String> {
    let (value, Line { id, field, .. }) = (value(line)?, line);
    Some(format!(
        "\n\t\t\tcase {id}: {{\n\t\t\t\tUpdatedSetting.Old.{value} = ParentApp.ManiaPlanet.{field};\n\
         \t\t\t\tUpdatedSetting.New.{value} = UpdatedSetting.Old.{value};\n\t\t\t}}"
    ))
}

fn apply(line: &Line) -> Option<String> {
    let (value, Line { id, field, .. }) = (value(line)?, line);
    Some(format!("\n\t\tcase {id}: {{\n\t\t\t_ManiaPlanet.{field} = Setting.New.{value};\n\t\t}}"))
}

/// A setting with its place in the scripts.
struct Link {
    owner: Owner,
    name: &'static str,
    tell: fn(&Settings) -> Value,
    hear: fn(&mut Settings, &Value),
}

/// A link to a setting that is on or off.
macro_rules! switch {
    ($owner:ident, $name:literal, $($field:tt)+) => {
        Link {
            owner: Owner::$owner,
            name: $name,
            tell: |settings| Value::Bool(settings.$($field)+),
            hear: |settings, value| settings.$($field)+ = value.is_true(),
        }
    };
}

/// A link to a setting that is a number.
macro_rules! number {
    ($owner:ident, $name:literal, $($field:tt)+) => {
        Link {
            owner: Owner::$owner,
            name: $name,
            tell: |settings| Value::Real(settings.$($field)+),
            hear: |settings, value| settings.$($field)+ = value.real().unwrap_or(settings.$($field)+),
        }
    };
}

/// A link to a number that the page shows as a list.
macro_rules! steps {
    ($name:literal, $steps:expr, $field:ident) => {
        Link {
            owner: Owner::Game,
            name: $name,
            tell: |settings| $steps.tell(settings.$field),
            hear: |settings, value| settings.$field = $steps.hear(value).unwrap_or(settings.$field),
        }
    };
}

const LINKS: [Link; 35] = [
    switch!(Game, "SystemSettings_SkipIntro", skip_intro),
    Link {
        owner: Owner::Game,
        name: "Gearbox_Name",
        tell: |settings| settings.name.as_str().into(),
        hear: |settings, value| {
            let name = value.text();
            if !name.trim().is_empty() {
                settings.name = name.trim().into();
            }
        },
    },
    Link {
        owner: Owner::Game,
        name: "Gearbox_Region",
        tell: |settings| {
            let place = COUNTRIES.iter().position(|(_, name)| *name == settings.region);
            Value::Integer(place.unwrap_or_default() as i32)
        },
        hear: |settings, value| {
            let place = value.integer().ok().and_then(|place| usize::try_from(place).ok());
            if let Some((_, name)) = place.and_then(|place| COUNTRIES.get(place)) {
                settings.region = (*name).into();
            }
        },
    },
    steps!("Gearbox_Resolution", RESOLUTIONS, resolution),
    steps!("Gearbox_FrameLimit", FRAME_LIMITS, frame_limit),
    switch!(Game, "Gearbox_SmoothEdges", smooth_edges),
    switch!(Game, "Gearbox_Shadows", shadows),
    switch!(Game, "Gearbox_CornerShading", corner_shading),
    switch!(Game, "Gearbox_Plants", plants),
    switch!(Game, "Gearbox_Clouds", clouds),
    switch!(Game, "Gearbox_RayTracing", ray_tracing),
    switch!(Game, "Gearbox_Plugins", plugins),
    Link {
        owner: Owner::Profile,
        name: "User_Trigram",
        tell: |settings| settings.trigram.as_str().into(),
        hear: |settings, value| settings.trigram = value.text().to_string(),
    },
    Link {
        owner: Owner::Profile,
        name: "User_LightTrailHue",
        tell: |settings| Value::Real(settings.hue()),
        hear: |settings, value| {
            let steps = value.real().unwrap_or_default() * f32::from(Settings::COLORS);
            settings.car_color = steps.round() as u8 % Settings::COLORS;
        },
    },
    Link {
        owner: Owner::Display,
        name: "DisplayMode",
        tell: |settings| {
            let mode = if settings.full_screen { "FullscreenExclusive" } else { "Windowed" };
            Value::enumeration(&format!("EDisplayMode::{mode}"))
        },
        hear: |settings, value| settings.full_screen = &*value.text() != "Windowed",
    },
    Link {
        owner: Owner::Display,
        name: "DisplaySync",
        tell: |settings| {
            let sync = if settings.vertical_sync { "VBlank1" } else { "None" };
            Value::enumeration(&format!("EDisplaySync::{sync}"))
        },
        hear: |settings, value| settings.vertical_sync = &*value.text() != "None",
    },
    switch!(Game, "AudioSettings_EnableAudio", audio),
    number!(Game, "AudioSettings_MasterSoundVolume", master_volume),
    number!(Game, "AudioSettings_MasterMusicVolume", music_volume),
    number!(Game, "AudioSettings_SoundVolume_Scene", effects_volume),
    number!(Game, "AudioSettings_SoundVolume_Ui", menu_volume),
    switch!(Game, "AudioSettings_MuteWhenAppUnfocused", mute_unfocused),
    number!(Vehicle, "AnalogSensitivity", controls.sensitivity),
    number!(Vehicle, "AnalogDeadZone", controls.dead_zone),
    switch!(Vehicle, "InvertSteer", controls.invert_stick),
    switch!(Vehicle, "AccelIsToggleMode", controls.toggle_accelerate),
    switch!(Vehicle, "BrakeIsToggleMode", controls.toggle_brake),
    switch!(Profile, "Interface_UseAlternateCam1", alternate_cameras[0]),
    switch!(Profile, "Interface_UseAlternateCam2", alternate_cameras[1]),
    switch!(Profile, "Interface_UseOldInternalCam", alternate_cameras[2]),
    switch!(Profile, "Interface_ShowSpecialsFeedback", effect_messages),
    Link {
        owner: Owner::Profile,
        name: "Interface_DisplayRecords",
        tell: |settings| Value::enumeration(&format!("EDisplayRecords::{}", settings.records.name())),
        hear: |settings, value| {
            let records = RecordsVisibility::ALL.into_iter().find(|records| records.name() == &*value.text());
            settings.records = records.unwrap_or(settings.records);
        },
    },
    switch!(Memory, "Trackmania_UserStore_DisplayCheckpointCounter", checkpoint_counter),
    switch!(Game, "Network_EnableMapSkinLocators", sign_pictures),
    // Whether the player can hide the chat is nothing that Gearbox keeps.
    Link {
        owner: Owner::Profile,
        name: "Interface_AllowChatHiding",
        tell: |_| Value::Bool(true),
        hear: |_, _| {},
    },
];

/// What the scripts of some pages know about the settings.
#[derive(Default)]
pub struct Known(Option<Settings>);

impl Known {
    /// Tell the scripts about the settings, if they don't know them yet.
    pub fn tell(&mut self, pages: &mut Menus, settings: &Settings) {
        if self.0.as_ref() == Some(settings) {
            return;
        }
        for link in LINKS {
            pages.set_option(link.owner, link.name, (link.tell)(settings));
        }
        pages.set_bindings(bindings(&settings.controls));
        self.0 = Some(settings.clone());
    }

    /// The settings as the player changed them on the page. Nothing if they are the same as before.
    pub fn hear(&self, pages: &Menus) -> Option<Settings> {
        let before = self.0.as_ref()?;
        let mut settings = before.clone();
        for link in LINKS {
            (link.hear)(&mut settings, &pages.option(link.owner, link.name));
        }
        (settings != *before).then_some(settings)
    }
}

fn bindings(controls: &ControlSettings) -> Vec<Binding> {
    let binding = |action: Action| Binding {
        action: script_name(action),
        title: action.title(),
        keys: controls.keys.of(action).iter().map(|&key| controls::key_name(key)).collect(),
        buttons: controls.buttons.of(action).iter().map(|&button| page_input::button_name(button)).collect(),
    };
    Action::ALL.map(binding).into()
}

/// What the game's scripts call an action. They ask for some of them.
fn script_name(action: Action) -> &'static str {
    match action {
        Action::Accelerate => "Accelerate",
        Action::Brake => "Brake",
        Action::SteerLeft => "SteerLeft",
        Action::SteerRight => "SteerRight",
        Action::Respawn => "Respawn",
        Action::GiveUp => "GiveUp",
        Action::Camera1 => "Camera1",
        Action::Camera2 => "Camera2",
        Action::Camera3 => "Camera3",
        Action::NextCamera => "CameraNext",
        Action::ShowScores => "ScoresHideShow",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The places of the game's script that count, in their order.
    const SCRIPT: &str = r#"
	{{{dump(C_SettingCategory_System)}}} => _("|Settings|System")
]
#Const {{{P}}}C_Settings [
	Last
]
{{{P}}}K_Setting {{{P}}}Private_ApplySetting(CManiaPlanet _ManiaPlanet) {
		case {{{P}}}C_SettingId_ProfileTrigram: {
		switch (UpdatedSetting.Id) {
	foreach (Setting in _Settings) {
{{{P}}}G_State = {{{P}}}Private_Initialize({{{P}}}G_State, {{{P}}}C_Settings);
"#;

    #[test]
    fn the_script_gets_a_tab() {
        let script = adapt(SCRIPT, true).unwrap();
        assert!(script.contains("7 => \"Gearbox\""));
        assert!(script.contains("Last,\n\t{{{P}}}K_Setting { Id = 701, Category = 7, Name = \"Player\""));
        assert!(script.contains("\"France\", \"Gabon\""));
        assert!(script.contains("\"25 %\", \"30 %\""));
        assert!(script.contains("\"Off\", \"30\", \"60\""));
        assert!(script.contains("UpdatedSetting.Old.ValueText = ParentApp.ManiaPlanet.Gearbox_Name;"));
        let applies = script.find("_ManiaPlanet.Gearbox_Shadows = Setting.New.ValueBoolean;").unwrap();
        assert!(applies < script.find("case {{{P}}}C_SettingId_ProfileTrigram").unwrap());
        assert!(!adapt(SCRIPT, false).unwrap().contains("Ray tracing"));
    }

    #[test]
    fn another_script_stays_as_it_is() {
        assert!(adapt("main() {}", true).is_none());
    }

    #[test]
    fn everything_that_is_told_is_heard_again() {
        let mut changed: Settings = serde_json::from_value(serde_json::json!({
            "name": "Somebody", "region": "France", "trigram": "ABC", "car_color": 17,
            "vertical_sync": false, "shadows": false, "ray_tracing": true, "plugins": false,
            "audio": false, "master_volume": -12.0, "menu_volume": -3.0, "sign_pictures": false,
            "alternate_cameras": [true, false, true], "effect_messages": false,
            "checkpoint_counter": true, "records": "Always", "resolution": 65.0, "frame_limit": 90.0,
            "smooth_edges": false, "corner_shading": false, "plants": false, "clouds": false,
        }))
        .unwrap();
        changed.full_screen = true;
        let mut heard = Settings::default();
        for link in LINKS {
            (link.hear)(&mut heard, &(link.tell)(&changed));
        }
        assert_eq!(heard, changed);
    }
}
