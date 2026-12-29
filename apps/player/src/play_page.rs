//! The page behind the play button: everything there is to play, as big pictures.

use crate::controls::{Command, Device};
use crate::date::Date;
use crate::formatted;
use crate::hotseat_page::MatchKind;
use crate::hud::{Align, Color, Hud, Style, mix};
use crate::icons;
use crate::maps::Content;
use crate::online;
use crate::screens::{
    BUTTON_FADE_SECONDS, DARK, GREEN, SKEW, WHITE, bright_button, faded, menu_hints, secondary_button,
    world_map,
};
use crate::settings_page::tab_bar;
use crate::theme::{Art, Face, TileArt, TileLine, TileShade};

pub const TABS: [f32; 2] = [-122.6, 49.7];
pub const BACK: [f32; 2] = [-151.5, -73.0];
/// The color of the number on the track of the day.
pub const DAY_BLUE: Color = [0x14, 0x47, 0x6b, 255];
const DAY_BLUE_SELECTED: Color = [0x13, 0x51, 0x78, 255];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Solo,
    Live,
    Local,
    /// The page behind the create button, which has no other tabs.
    Create,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Solo, Self::Live, Self::Local];
    const TITLES: [&str; 3] = ["SOLO", "LIVE", "LOCAL"];

    /// The pictures of the tab and their middles.
    fn tiles(self) -> &'static [(TileArt, [f32; 2])] {
        match self {
            Self::Solo => &[
                (TileArt::WeeklyTracks, [-98.5, -7.7]),
                (TileArt::Campaign, [39.0, 16.85]),
                (TileArt::TrackOfTheDay, [-18.73, -32.5]),
                (TileArt::Library, [79.27, -32.5]),
            ],
            Self::Live => &[
                (TileArt::Arcade, [-98.5, -7.7]),
                (TileArt::Ranked, [-9.98, 17.1]),
                (TileArt::TrackOfTheDay, [-18.73, -32.5]),
                (TileArt::CupOfTheWeek, [88.02, 17.1]),
                (TileArt::Events, [79.27, -32.5]),
            ],
            Self::Local => &[
                (TileArt::HotSeat, [-99.0, -7.65]),
                (TileArt::SplitScreen, [-29.0, -7.65]),
                (TileArt::PlayTrack, [41.0, -7.65]),
                (TileArt::LocalNetwork, [108.5, 17.25]),
                (TileArt::AgainstReplay, [99.5, -32.22]),
            ],
            Self::Create => &[
                (TileArt::TrackEditor, [-44.98, 17.1]),
                (TileArt::Garage, [53.02, 17.1]),
                (TileArt::TrackReview, [-53.73, -32.5]),
                (TileArt::ReplayEditor, [44.27, -32.5]),
            ],
        }
    }
}

/// How the game draws a kind of button.
struct Shape {
    size: [f32; 2],
    shade: TileShade,
    /// How dark the shade is, plain and selected.
    shade_opacity: [f32; 2],
    line: TileLine,
    title_size: f32,
    /// Where the title starts, as shares of the size from the top left.
    title: [f32; 2],
    /// Where the line under it starts, from the middle.
    subtitle: [f32; 2],
}

fn shape(tab: Tab, tile: TileArt) -> Shape {
    let shade_opacity = if tab == Tab::Solo { [0.3, 0.15] } else { [0.6, 0.0] };
    let vertical = Shape {
        size: [83.5, 95.8],
        shade: if tab == Tab::Solo { TileShade::VerticalFull } else { TileShade::Vertical },
        shade_opacity,
        line: TileLine::Vertical,
        title_size: 7.75,
        title: [0.26, 0.063],
        subtitle: [-20.5, 30.8],
    };
    let wide = Shape {
        size: [102.6, 46.3],
        shade: if tab == Tab::Solo { TileShade::WideFull } else { TileShade::Wide },
        shade_opacity,
        line: TileLine::Wide,
        title_size: 5.0,
        title: [0.13, 0.13],
        subtitle: [-38.5, 6.9],
    };
    match tile {
        TileArt::WeeklyTracks | TileArt::Arcade => vertical,
        TileArt::HotSeat | TileArt::SplitScreen | TileArt::PlayTrack => Shape { title_size: 5.0, ..vertical },
        TileArt::LocalNetwork | TileArt::AgainstReplay => Shape {
            size: [61.4, 46.5],
            shade: TileShade::Track,
            line: TileLine::Square,
            title: [0.2, 0.063],
            ..wide
        },
        TileArt::Campaign => Shape {
            size: [200.2, 46.3],
            shade: TileShade::Campaign,
            line: TileLine::Campaign,
            title_size: 7.75,
            title: [0.0625, 0.12],
            subtitle: [-88.1, 6.0],
            ..wide
        },
        TileArt::TrackOfTheDay => Shape { shade: TileShade::WideFull, ..wide },
        _ => wide,
    }
}

fn title(tile: TileArt) -> &'static str {
    match tile {
        TileArt::WeeklyTracks => "WEEKLY TRACKS",
        TileArt::Campaign => "CAMPAIGN",
        TileArt::TrackOfTheDay => "TRACK OF THE DAY",
        TileArt::Library => "LIBRARY",
        TileArt::Arcade => "ARCADE",
        TileArt::Ranked => "RANKED",
        TileArt::CupOfTheWeek => "CUP OF THE WEEK",
        TileArt::Events => "EVENTS",
        TileArt::HotSeat => "HOTSEAT",
        TileArt::SplitScreen => "SPLITSCREEN",
        TileArt::PlayTrack => "PLAY A TRACK",
        TileArt::LocalNetwork => "LOCAL NETWORK",
        TileArt::AgainstReplay => "AGAINST REPLAY",
        TileArt::TrackEditor => "TRACK EDITOR",
        TileArt::TrackReview => "TRACK REVIEW",
        TileArt::ReplayEditor => "REPLAY EDITOR",
        TileArt::Garage => "GARAGE",
    }
}

fn subtitle(tile: TileArt, today: Date) -> String {
    match tile {
        TileArt::Campaign => campaign(today).to_uppercase(),
        TileArt::TrackOfTheDay => format!("{} {}", today.month(), today.year).to_uppercase(),
        TileArt::Library => "CAMPAIGNS".into(),
        TileArt::Arcade => "ONLINE ROOMS".into(),
        TileArt::HotSeat => "UP TO 8 PLAYERS WITH ONLY 1 CONTROLLER".into(),
        TileArt::SplitScreen => "2 OR 4 PLAYERS".into(),
        TileArt::TrackReview => "TRY OUT OTHERS' CREATIONS".into(),
        _ => String::new(),
    }
}

/// What the tracks of the current campaign are called.
fn campaign(today: Date) -> String {
    format!("{} {}", today.season(), today.year)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Leave,
    /// Browse all tracks, or all replays to race against.
    Browse(Content),
    /// Prepare a match with one controller for everybody.
    Match(MatchKind),
    Campaign,
    Garage,
    /// Find others on this network.
    Network,
    /// Tell why it can't be played here.
    Notice([&'static str; 2]),
}

pub const NO_CAMPAIGN: [&str; 2] =
    ["The packs of your game have no campaign.", "Tracks you download appear under LOCAL."];

pub const NO_NETWORK: [&str; 2] = ["A browser can't join servers.", "The desktop version of Gearbox can."];

pub struct PlayPage {
    tab: Tab,
    /// The number of a picture, or how many there are for the back button.
    selected: usize,
}

impl PlayPage {
    const FIRST_TAB: usize = 100;

    /// Start with the pictures that work without a server.
    pub fn new() -> Self {
        let mut page = Self { tab: Tab::Local, selected: 0 };
        page.open(Tab::Local);
        page
    }

    /// The page of everything to create, at the one that works without the game.
    pub fn create() -> Self {
        let mut page = Self { tab: Tab::Create, selected: 0 };
        page.open(Tab::Create);
        page
    }

    fn open(&mut self, tab: Tab) {
        self.tab = tab;
        let is_track = |(tile, _): &(TileArt, _)| matches!(tile, TileArt::PlayTrack | TileArt::Garage);
        self.selected = tab.tiles().iter().position(is_track).unwrap_or(0);
    }

    fn turn(&mut self, by: isize) {
        if self.tab == Tab::Create {
            return;
        }
        let index = Tab::ALL.iter().position(|&tab| tab == self.tab).unwrap_or_default();
        self.open(Tab::ALL[(index as isize + by).rem_euclid(Tab::ALL.len() as isize) as usize]);
    }

    /// Go to the nearest button in a direction.
    fn step(&mut self, [right, up]: [f32; 2]) {
        let back = [BACK[0] + 15.0, BACK[1]];
        let places: Vec<[f32; 2]> = self.tab.tiles().iter().map(|&(_, place)| place).chain([back]).collect();
        let from = places[self.selected];
        let distance = |&(_, to): &(usize, &[f32; 2])| {
            let [x, y] = [to[0] - from[0], to[1] - from[1]];
            let (along, aside) = (x * right + y * up, (x * up - y * right).abs());
            // Of two pictures almost as near, the upper one comes first, like in the game.
            // Pictures beside each other don't count as above each other, and the other way round.
            (along > 1.0 && along > aside * 0.3).then_some(along + 2.0 * aside - y * 0.25)
        };
        let nearest = places
            .iter()
            .enumerate()
            .filter_map(|place| Some((place.0, distance(&place)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((place, _)) = nearest {
            self.selected = place;
        }
    }

    pub fn command(&mut self, command: Command) -> Outcome {
        match command {
            Command::Left => self.step([-1.0, 0.0]),
            Command::Right => self.step([1.0, 0.0]),
            Command::Up => self.step([0.0, 1.0]),
            Command::Down => self.step([0.0, -1.0]),
            Command::PageUp => self.turn(-1),
            Command::PageDown => self.turn(1),
            Command::Back => return Outcome::Leave,
            Command::Select => return self.press(),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn point(&mut self, entry: usize) {
        if entry <= self.tab.tiles().len() {
            self.selected = entry;
        }
    }

    pub fn click(&mut self, entry: usize) -> Outcome {
        if let Some(&tab) = entry.checked_sub(Self::FIRST_TAB).and_then(|tab| Tab::ALL.get(tab)) {
            self.open(tab);
            return Outcome::Stay;
        }
        self.point(entry);
        self.press()
    }

    fn press(&self) -> Outcome {
        let Some(&(tile, _)) = self.tab.tiles().get(self.selected) else { return Outcome::Leave };
        Outcome::Notice(match tile {
            TileArt::PlayTrack => return Outcome::Browse(Content::Tracks),
            TileArt::AgainstReplay => return Outcome::Browse(Content::Replays),
            TileArt::Campaign => return Outcome::Campaign,
            // The game's own menus show these. This page is only there when they don't run.
            TileArt::Library
            | TileArt::WeeklyTracks
            | TileArt::TrackOfTheDay
            | TileArt::Events
            | TileArt::Arcade
            | TileArt::Ranked
            | TileArt::CupOfTheWeek => ["This comes from Nadeo's servers.", "The game's menus didn't start."],
            TileArt::HotSeat => return Outcome::Match(MatchKind::Hotseat),
            TileArt::SplitScreen => return Outcome::Match(MatchKind::Splitscreen),
            TileArt::Garage => return Outcome::Garage,
            TileArt::TrackEditor => {
                ["The track editor is part of Trackmania.", "Maps you save there appear under PLAY."]
            }
            TileArt::ReplayEditor => ["The replay editor is part of Trackmania.", "Open it to make videos."],
            TileArt::LocalNetwork if online::IS_POSSIBLE => return Outcome::Network,
            TileArt::LocalNetwork => NO_NETWORK,
            TileArt::TrackReview => ["Reviews are sent to Nadeo's servers.", "Open Trackmania to give them."],
        })
    }
}

pub fn draw(hud: &mut Hud, page: &PlayPage, device: Device) {
    world_map(hud);
    let tab = Tab::ALL.iter().position(|&tab| tab == page.tab);
    let title = tab.map_or("CREATE", |tab| Tab::TITLES[tab]);
    for (index, &(tile, place)) in page.tab.tiles().iter().enumerate() {
        let selected = index == page.selected;
        let share = hud.fade((title, index), selected, BUTTON_FADE_SECONDS);
        let area = draw_tile(hud, page.tab, tile, place, share);
        hud.hot(area, index);
    }
    if let Some(tab) = tab {
        tab_bar(hud, TABS, &Tab::TITLES, tab, device, |tab| PlayPage::FIRST_TAB + tab);
    }
    let back = page.tab.tiles().len();
    page_back_button(hud, page.selected == back, back);
    menu_hints(hud, device);
}

fn draw_tile(hud: &mut Hud, tab: Tab, tile: TileArt, [x, y]: [f32; 2], share: f32) -> [f32; 4] {
    let shape = shape(tab, tile);
    let [width, height] = shape.size;
    let (left, top) = (x - width / 2.0, y + height / 2.0);
    let area = [left, y, width, height];
    hud.picture(Art::Tile(tile), area, WHITE);
    let [plain, selected] = shape.shade_opacity;
    let shade = plain + (selected - plain) * share;
    hud.picture(Art::TileShade(shape.shade), area, faded(DARK, shade));
    hud.picture(Art::TileLine(shape.line), area, faded(GREEN, share));

    let today = Date::today();
    let color = faded(WHITE, 0.8 + 0.2 * share);
    let style = Style::new(Face::Title, shape.title_size, color).italic();
    let name: Vec<_> = title(tile).chars().map(|letter| (letter, color)).collect();
    let line_height = shape.title_size + 2.0;
    let first = top - shape.title[1] * height - line_height / 2.0;
    // Only the largest titles have room for a second line.
    let is_tall = tile == TileArt::WeeklyTracks;
    let lines = if is_tall { formatted::lines(hud, &name, width * 0.6, style) } else { vec![name] };
    for (row, line) in lines.iter().enumerate() {
        let below = row as f32 * line_height;
        let at = [left + shape.title[0] * width - below * SKEW, first - below];
        formatted::draw(hud, line, at, width * 0.7, style);
    }
    let label = Style::new(Face::Label, if tile == TileArt::Campaign { 3.5 } else { 2.5 }, color).italic();
    let at = [x + shape.subtitle[0], y + shape.subtitle[1]];
    let info: Vec<_> = subtitle(tile, today).chars().map(|letter| (letter, color)).collect();
    for (row, line) in formatted::lines(hud, &info, width * 0.63, label).iter().enumerate() {
        let below = row as f32 * (label.size + 2.0);
        formatted::draw(hud, line, [at[0] - below * SKEW, at[1] - below], width * 0.63, label);
    }
    if tile == TileArt::TrackOfTheDay {
        let number =
            Style::new(Face::Title, 5.0, mix(DAY_BLUE, DAY_BLUE_SELECTED, share)).align(Align::Center);
        hud.text(&today.day.to_string(), [x + width * 0.215, y - height * 0.135], number);
    }
    area
}

/// The button that leads back, with the controller's button for it on its left.
pub fn back_button(hud: &mut Hud, title: &str, at: [f32; 2], device: Device, selected: bool, entry: usize) {
    let share = hud.fade(("back", 0), selected, BUTTON_FADE_SECONDS);
    let area = secondary_button(hud, title, at, share);
    hud.hot(area, entry);
    back_press(hud, at, device);
}

/// The brighter button that leads back from the pages that are as large as the picture.
pub fn page_back_button(hud: &mut Hud, selected: bool, entry: usize) {
    let share = hud.fade(("back", 0), selected, BUTTON_FADE_SECONDS);
    let area = bright_button(hud, "BACK", BACK, share);
    hud.hot(area, entry);
}

/// The controller's button that leads back, to the left of the one on the screen.
pub fn back_press(hud: &mut Hud, at: [f32; 2], device: Device) {
    if device != Device::Keyboard {
        let left = [at[0] - icons::HINT - 1.0, at[1]];
        icons::draw(hud, device.press(Command::Back), device, left, icons::HINT, faded(DARK, 0.6));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_picture_in_a_direction_is_next() {
        let mut page = PlayPage::new();
        assert_eq!(page.command(Command::Select), Outcome::Browse(Content::Tracks));
        page.command(Command::Right);
        assert_eq!(page.tab.tiles()[page.selected].0, TileArt::LocalNetwork);
        page.command(Command::Down);
        assert_eq!(page.tab.tiles()[page.selected].0, TileArt::AgainstReplay);
        for _ in 0..3 {
            page.command(Command::Left);
        }
        assert_eq!(page.tab.tiles()[page.selected].0, TileArt::HotSeat);
        page.command(Command::Down);
        assert_eq!(page.command(Command::Select), Outcome::Leave);
        page.command(Command::Up);
        assert_eq!(page.selected, 0);
    }

    #[test]
    fn every_picture_can_be_reached() {
        for tab in Tab::ALL.into_iter().chain([Tab::Create]) {
            let mut page = PlayPage { tab, selected: 0 };
            let mut reached = std::collections::HashSet::from([0]);
            let mut open = vec![0];
            while let Some(from) = open.pop() {
                for command in [Command::Left, Command::Right, Command::Up, Command::Down] {
                    page.selected = from;
                    page.command(command);
                    if reached.insert(page.selected) {
                        open.push(page.selected);
                    }
                }
            }
            assert_eq!(reached.len(), tab.tiles().len() + 1, "{tab:?}");
        }
    }

    #[test]
    fn tabs_turn_in_a_circle() {
        let mut page = PlayPage::new();
        page.command(Command::PageDown);
        assert_eq!(page.tab, Tab::Solo);
        page.click(PlayPage::FIRST_TAB + 1);
        assert_eq!(page.tab, Tab::Live);
        assert!(matches!(page.command(Command::Select), Outcome::Notice(_)));
    }
}
