//! The bar over the top edge of the window, as in the game: the time, the settings, the volumes and the
//! window's own buttons. It only shows while the mouse is there.

use crate::hud::{Align, Color, Hud, Style};
use crate::screens::WHITE;
use crate::settings::Settings;
use crate::theme::{Art, BarIcon, Face};

const HEIGHT: f32 = 8.0;
/// How long the bar takes to come and go, in seconds.
const FADE: f32 = 0.15;
/// While driving, the bar goes once the mouse rests this long, like the cursor.
const REST: f32 = 3.0;

/// The parts of the bar lie on each other, each darker than the one before.
const SHADE: Color = [0, 0, 0, 97];
/// Where the darker parts start, from the right edge.
const TOOLS: f32 = 83.7;
const WINDOW_BUTTONS: f32 = 29.7;
const LEAN: f32 = 0.9;

const ICON: f32 = 6.0;
/// How wide an area belongs to a button.
const BUTTON: f32 = 8.0;
const HOVERED: Color = [140, 235, 190, 255];
const CLOCK: Style = Style::new(Face::Title, 2.9, WHITE).align(Align::Center);

/// The panel with the volumes, whose middle is under its button.
const PANEL: [f32; 2] = [56.0, 18.0];
const PANEL_SHADE: Color = [0, 0, 0, 200];
const ROW: f32 = 8.0;
const TRACK: f32 = 38.0;
const TRACK_HEIGHT: f32 = 1.0;
const TRACK_COLOR: Color = [255, 255, 255, 70];
const HANDLE: [f32; 2] = [1.5, 4.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Settings,
    Volumes,
    Minimize,
    FullScreen,
    Close,
}

impl Button {
    /// A browser keeps the buttons of its window to itself, and a phone has no windows.
    const ALL: &[Self] = if cfg!(target_arch = "wasm32") {
        &[Self::Settings, Self::Volumes, Self::FullScreen]
    } else if cfg!(target_os = "android") {
        &[Self::Settings, Self::Volumes]
    } else {
        &[Self::Settings, Self::Volumes, Self::Minimize, Self::FullScreen, Self::Close]
    };

    /// The distance of its middle from the right edge.
    fn distance(self) -> f32 {
        match self {
            Self::Settings => 44.1,
            Self::Volumes => 36.1,
            Self::Minimize => 23.4,
            Self::FullScreen => 14.0,
            Self::Close => 4.6,
        }
    }

    fn icon(self, is_full_screen: bool) -> BarIcon {
        match self {
            Self::Settings => BarIcon::Settings,
            Self::Volumes => BarIcon::Volumes,
            Self::Minimize => BarIcon::Minimize,
            Self::FullScreen if is_full_screen => BarIcon::Restore,
            Self::FullScreen => BarIcon::Maximize,
            Self::Close => BarIcon::Close,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Volume {
    Music,
    All,
}

impl Volume {
    const ALL: [Self; 2] = [Self::Music, Self::All];

    fn of(self, settings: &mut Settings) -> &mut f32 {
        match self {
            Self::Music => &mut settings.music_volume,
            Self::All => &mut settings.master_volume,
        }
    }

    /// How far its slider is to the right, from 0 to 1.
    fn share(self, settings: &Settings) -> f32 {
        let [quietest, loudest] = Settings::DECIBELS;
        let decibels = match self {
            Self::Music => settings.music_volume,
            Self::All => settings.master_volume,
        };
        if settings.audio { ((decibels - quietest) / (loudest - quietest)).clamp(0.0, 1.0) } else { 0.0 }
    }

    fn set(self, settings: &mut Settings, share: f32) {
        let [quietest, loudest] = Settings::DECIBELS;
        settings.audio = true;
        *self.of(settings) = (quietest + (loudest - quietest) * share.clamp(0.0, 1.0)).round();
    }

    fn icon(self, share: f32) -> BarIcon {
        match self {
            Self::Music if share > 0.0 => BarIcon::Music,
            Self::Music => BarIcon::MusicOff,
            Self::All if share > 0.0 => BarIcon::Sound,
            Self::All => BarIcon::SoundOff,
        }
    }
}

/// What a click on the bar asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    OpenSettings,
    Minimize,
    ToggleFullScreen,
    Quit,
    /// A volume is different now.
    VolumeChanged,
    /// A volume stays as it is now.
    VolumeChosen,
}

/// Places are in screen units from the top right corner, to the left and down.
#[derive(Default)]
pub struct TitleBar {
    mouse: Option<[f32; 2]>,
    /// How long the mouse has rested, in seconds.
    rested: f32,
    shows_volumes: bool,
    /// The slider that follows the mouse.
    held: Option<Volume>,
}

impl TitleBar {
    /// Follow the mouse, or forget it when it left.
    pub fn move_mouse(&mut self, mouse: Option<[f32; 2]>, settings: &mut Settings) -> Outcome {
        (self.mouse, self.rested) = (mouse, 0.0);
        if !self.is_shown() {
            self.shows_volumes = false;
        }
        let (Some(volume), Some([left, _])) = (self.held, mouse) else { return Outcome::Nothing };
        volume.set(settings, share_at(left));
        Outcome::VolumeChanged
    }

    pub fn press(&mut self, settings: &mut Settings) -> Outcome {
        let Some(mouse) = self.mouse else { return Outcome::Nothing };
        self.rested = 0.0;
        if let Some(button) = button_at(mouse) {
            self.shows_volumes = button == Button::Volumes && !self.shows_volumes;
            return match button {
                Button::Settings => Outcome::OpenSettings,
                Button::Volumes => Outcome::Nothing,
                Button::Minimize => Outcome::Minimize,
                Button::FullScreen => Outcome::ToggleFullScreen,
                Button::Close => Outcome::Quit,
            };
        }
        if !self.is_over_panel() {
            return Outcome::Nothing;
        }
        let row = ((mouse[1] - HEIGHT - (PANEL[1] - 2.0 * ROW) / 2.0) / ROW).clamp(0.0, 1.0) as usize;
        let volume = Volume::ALL[row];
        if mouse[0] > track_start() + HANDLE[0] {
            // The picture turns the sound off and on.
            volume.set(settings, if volume.share(settings) > 0.0 { 0.0 } else { 1.0 });
            return Outcome::VolumeChosen;
        }
        self.held = Some(volume);
        volume.set(settings, share_at(mouse[0]));
        Outcome::VolumeChanged
    }

    pub fn release(&mut self) -> Outcome {
        if self.held.take().is_some() { Outcome::VolumeChosen } else { Outcome::Nothing }
    }

    /// Whether the mouse is over the bar and not over what is behind it.
    pub fn is_shown(&self) -> bool {
        let is_over_bar = self.mouse.is_some_and(|[_, down]| down < HEIGHT);
        is_over_bar || self.held.is_some() || self.is_over_panel()
    }

    fn is_over_panel(&self) -> bool {
        self.shows_volumes
            && self.mouse.is_some_and(|[left, down]| {
                (left - Button::Volumes.distance()).abs() < PANEL[0] / 2.0 && down < HEIGHT + PANEL[1]
            })
    }

    pub fn draw(&mut self, hud: &mut Hud, settings: &Settings, is_driving: bool, seconds: f32) {
        self.rested += seconds;
        if is_driving && self.rested > REST && self.held.is_none() {
            (self.mouse, self.shows_volumes) = (None, false);
        }
        hud.view_whole();
        let shown = hud.fade(("title bar", 0), self.is_shown(), FADE);
        if shown <= 0.0 {
            return;
        }
        let faded = |[red, green, blue, alpha]: Color| [red, green, blue, (f32::from(alpha) * shown) as u8];
        let [right, top] = hud.edges();
        let middle = top - HEIGHT / 2.0;
        hud.rect([-right, middle, 2.0 * right, HEIGHT], faded(SHADE));
        for start in [TOOLS, WINDOW_BUTTONS] {
            hud.leaning_rect([right - start, middle, start + LEAN, HEIGHT], LEAN, faded(SHADE));
        }
        hud.text(&local_time(), [0.0, middle], Style { italic: true, color: faded(WHITE), ..CLOCK });
        let hovered = self.mouse.and_then(button_at);
        for &button in Button::ALL {
            let color = if hovered == Some(button) { HOVERED } else { WHITE };
            let area = [right - button.distance() - ICON / 2.0, middle, ICON, ICON];
            hud.picture(Art::Bar(button.icon(settings.full_screen)), area, faded(color));
        }
        if self.shows_volumes {
            draw_volumes(hud, settings, faded);
        }
    }
}

fn draw_volumes(hud: &mut Hud, settings: &Settings, faded: impl Fn(Color) -> Color) {
    let [right, top] = hud.edges();
    let left = right - Button::Volumes.distance() - PANEL[0] / 2.0;
    let bottom_of_bar = top - HEIGHT;
    hud.rect([left, bottom_of_bar - PANEL[1] / 2.0, PANEL[0], PANEL[1]], faded(PANEL_SHADE));
    let start = right - track_start();
    for (row, volume) in Volume::ALL.into_iter().enumerate() {
        let middle = bottom_of_bar - PANEL[1] / 2.0 + (0.5 - row as f32) * ROW;
        let share = volume.share(settings);
        hud.picture(Art::Bar(volume.icon(share)), [left + 3.0, middle, ICON, ICON], faded(WHITE));
        hud.rect([start, middle, TRACK, TRACK_HEIGHT], faded(TRACK_COLOR));
        hud.rect([start, middle, TRACK * share, TRACK_HEIGHT], faded(HOVERED));
        hud.rect([start + TRACK * share - HANDLE[0] / 2.0, middle, HANDLE[0], HANDLE[1]], faded(WHITE));
    }
}

fn button_at([left, down]: [f32; 2]) -> Option<Button> {
    if down >= HEIGHT {
        return None;
    }
    Button::ALL.iter().copied().find(|button| (left - button.distance()).abs() < BUTTON / 2.0)
}

/// The left end of the sliders, from the right edge.
fn track_start() -> f32 {
    Button::Volumes.distance() - PANEL[0] / 2.0 + 4.0 + TRACK
}

fn share_at(left: f32) -> f32 {
    (track_start() - left) / TRACK
}

fn local_time() -> String {
    let [hours, minutes] = gearbox_platform::time_of_day();
    format!("{hours:02}:{minutes:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar_with_mouse(mouse: [f32; 2]) -> (TitleBar, Settings) {
        let (mut bar, mut settings) = (TitleBar::default(), Settings::default());
        bar.move_mouse(Some(mouse), &mut settings);
        (bar, settings)
    }

    #[test]
    fn the_bar_shows_only_at_the_top() {
        assert!(!TitleBar::default().is_shown());
        assert!(bar_with_mouse([150.0, 3.0]).0.is_shown());
        assert!(!bar_with_mouse([150.0, 9.0]).0.is_shown());
    }

    #[test]
    fn its_buttons_do_what_they_show() {
        for (left, wanted) in [
            (4.6, Outcome::Quit),
            (14.0, Outcome::ToggleFullScreen),
            (23.4, Outcome::Minimize),
            (44.1, Outcome::OpenSettings),
            (160.0, Outcome::Nothing),
        ] {
            let (mut bar, mut settings) = bar_with_mouse([left, 4.0]);
            assert_eq!(bar.press(&mut settings), wanted);
        }
    }

    #[test]
    fn a_volume_follows_the_mouse_until_it_is_released() {
        let (mut bar, mut settings) = bar_with_mouse([Button::Volumes.distance(), 4.0]);
        bar.press(&mut settings);
        let row = HEIGHT + PANEL[1] / 2.0 - ROW / 2.0;
        bar.move_mouse(Some([track_start() - TRACK / 2.0, row]), &mut settings);
        assert!(bar.is_shown());
        assert_eq!(bar.press(&mut settings), Outcome::VolumeChanged);
        assert_eq!(settings.music_volume, -20.0);
        // It also follows outside of the panel.
        bar.move_mouse(Some([0.0, 90.0]), &mut settings);
        assert_eq!(settings.music_volume, 0.0);
        assert_eq!(bar.release(), Outcome::VolumeChosen);
        bar.move_mouse(Some([0.0, 90.0]), &mut settings);
        assert!(!bar.is_shown());
    }
}
